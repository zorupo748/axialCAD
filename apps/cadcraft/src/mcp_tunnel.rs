//! Supervise the optional OpenAI Secure MCP Tunnel client.
use std::collections::VecDeque;
use std::io::{BufRead, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RELEASES_URL: &str = "https://github.com/openai/tunnel-client/releases/latest";
const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);
const READY_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) struct TunnelProcess {
    child: Child,
    config_path: PathBuf,
    health_port: u16,
    started: Instant,
    last_probe: Instant,
    ready: bool,
    diagnostics: Arc<Mutex<VecDeque<String>>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum State {
    Starting,
    Ready,
    Delayed(String),
    Stopped(String),
}

impl TunnelProcess {
    pub(crate) fn start(tunnel_id: &str, api_key: &str, mcp_port: u16, pairing: &str) -> Result<Self, String> {
        if !valid_tunnel_id(tunnel_id) {
            return Err("Enter a valid OpenAI tunnel ID.".into());
        }
        if api_key.is_empty() || api_key.len() > 4096 || api_key.chars().any(char::is_control) {
            return Err("The OpenAI runtime key is empty or invalid.".into());
        }
        if pairing.len() != 64 || !pairing.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("The local MCP pairing key is invalid.".into());
        }

        let binary =
            find_tunnel_client().ok_or_else(|| format!("OpenAI tunnel-client is not installed. Download the official release: {RELEASES_URL}"))?;
        let directory =
            crate::config_dir().ok_or_else(|| "axialCAD cannot determine a private configuration directory.".to_string())?.join("mcp-tunnel");
        std::fs::create_dir_all(&directory).map_err(|_| "Cannot create the MCP tunnel configuration directory.".to_string())?;
        let health_port = TcpListener::bind(("127.0.0.1", 0))
            .and_then(|listener| listener.local_addr())
            .map_err(|_| "Cannot allocate a local tunnel health port.".to_string())?
            .port();
        let config_path = create_config(&directory, tunnel_id, mcp_port, health_port)?;
        let authorization = format!("Bearer {pairing}");
        let mut child = match Command::new(binary)
            .args(["run", "--config"])
            .arg(&config_path)
            .env("CONTROL_PLANE_API_KEY", api_key)
            .env("AXIALCAD_TUNNEL_AUTHORIZATION", &authorization)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_file(config_path);
                return Err(format!("Could not start OpenAI tunnel-client: {error}"));
            }
        };
        let diagnostics = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(stderr) = child.stderr.take() {
            let sink = Arc::clone(&diagnostics);
            let secrets = [api_key.to_owned(), authorization];
            let _ = std::thread::Builder::new().name("cadcraft-mcp-tunnel-log".into()).spawn(move || collect_diagnostics(stderr, &sink, &secrets));
        }
        Ok(Self { child, config_path, health_port, started: Instant::now(), last_probe: Instant::now(), ready: false, diagnostics })
    }

    pub(crate) fn poll(&mut self) -> State {
        match self.child.try_wait() {
            Ok(Some(status)) => {
                let detail = self.last_diagnostic().unwrap_or_else(|| {
                    status.code().map_or_else(
                        || "The tunnel client exited unexpectedly.".to_string(),
                        |code| format!("The tunnel client exited with status {code}."),
                    )
                });
                return State::Stopped(detail);
            }
            Err(error) => return State::Stopped(format!("Cannot inspect the tunnel client: {error}")),
            Ok(None) => {}
        }
        if !self.ready && self.last_probe.elapsed() >= Duration::from_secs(2) {
            self.last_probe = Instant::now();
            self.ready = probe_ready(self.health_port);
        }
        if self.ready {
            State::Ready
        } else if self.started.elapsed() >= READY_TIMEOUT {
            State::Delayed(self.last_diagnostic().unwrap_or_else(|| "The tunnel client is running but has not reported ready.".into()))
        } else {
            State::Starting
        }
    }

    fn last_diagnostic(&self) -> Option<String> {
        self.diagnostics.lock().ok()?.back().cloned()
    }
}

impl Drop for TunnelProcess {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let _ = std::fs::remove_file(&self.config_path);
    }
}

pub(crate) fn release_url() -> &'static str {
    RELEASES_URL
}

pub(crate) fn valid_tunnel_id(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("tunnel_") else {
        return false;
    };
    let id = rest.rsplit_once('_').map_or(rest, |(prefix, suffix)| if suffix.len() == 32 { suffix } else { prefix });
    id.len() == 32
        && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && (rest == id
            || rest.strip_suffix(id).is_some_and(|prefix| {
                prefix.strip_suffix('_').is_some_and(|p| p.len() == 4 && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
            }))
}

fn find_tunnel_client() -> Option<PathBuf> {
    let executable = if cfg!(windows) { "tunnel-client.exe" } else { "tunnel-client" };
    let mut candidates: Vec<PathBuf> = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).map(|directory| directory.join(executable)).collect::<Vec<_>>())
        .collect();
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join(".local/bin").join(executable));
    }
    if let Some(config) = crate::config_dir() {
        candidates.push(config.join("tools").join(executable));
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn create_config(directory: &std::path::Path, tunnel_id: &str, mcp_port: u16, health_port: u16) -> Result<PathBuf, String> {
    use std::fs::OpenOptions;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    let config = format!(
        "config_version: 1\n\
         control_plane:\n\
         \x20 tunnel_id: {tunnel_id}\n\
         \x20 api_key: env:CONTROL_PLANE_API_KEY\n\
         mcp:\n\
         \x20 server_urls:\n\
         \x20   - channel: main\n\
         \x20     url: http://127.0.0.1:{mcp_port}/mcp\n\
         \x20 extra_headers:\n\
         \x20   Authorization: env:AXIALCAD_TUNNEL_AUTHORIZATION\n\
         \x20 startup_wait_timeout: 60s\n\
         health:\n\
         \x20 listen_addr: 127.0.0.1:{health_port}\n"
    );
    for _ in 0..16 {
        let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("runtime-{}-{nonce}.yaml", std::process::id()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                if file.write_all(config.as_bytes()).and_then(|()| file.sync_all()).is_err() {
                    let _ = std::fs::remove_file(&path);
                    return Err("Cannot write the temporary MCP tunnel configuration.".into());
                }
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err("Cannot create the temporary MCP tunnel configuration.".into()),
        }
    }
    Err("Cannot allocate a temporary MCP tunnel configuration.".into())
}

fn collect_diagnostics(stderr: impl Read, sink: &Mutex<VecDeque<String>>, secrets: &[String]) {
    let mut reader = std::io::BufReader::new(stderr);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&line).trim().to_string();
        if text.is_empty() {
            continue;
        }
        let lower = text.to_ascii_lowercase();
        let sensitive = secrets.iter().any(|secret| !secret.is_empty() && text.contains(secret))
            || ["authorization", "bearer ", "api_key", "access_token", "refresh_token"].iter().any(|needle| lower.contains(needle));
        let safe = if sensitive { "Sensitive tunnel diagnostic omitted.".to_string() } else { text.chars().take(512).collect() };
        if let Ok(mut entries) = sink.lock() {
            if entries.len() == 64 {
                entries.pop_front();
            }
            entries.push_back(safe);
        }
    }
}

fn probe_ready(port: u16) -> bool {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, HEALTH_TIMEOUT) else {
        return false;
    };
    if stream.set_read_timeout(Some(HEALTH_TIMEOUT)).is_err() || stream.set_write_timeout(Some(HEALTH_TIMEOUT)).is_err() {
        return false;
    }
    if write!(stream, "GET /readyz HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n").is_err() {
        return false;
    }
    let mut response = String::new();
    std::io::BufReader::new(stream).take(4096).read_to_string(&mut response).is_ok()
        && response.lines().next().is_some_and(|line| line.starts_with("HTTP/1.1 200 "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_openai_tunnel_id_shapes() {
        assert!(valid_tunnel_id("tunnel_0123456789abcdef0123456789abcdef"));
        assert!(valid_tunnel_id("tunnel_ab12_0123456789abcdef0123456789abcdef"));
        assert!(!valid_tunnel_id("tunnel_0123456789abcdef0123456789abcde"));
        assert!(!valid_tunnel_id("tunnel_abcd_0123456789abcdef0123456789abcdef_extra"));
        assert!(!valid_tunnel_id("https://example.test/tunnel"));
    }

    #[test]
    fn generated_profile_contains_only_secret_references() {
        let directory = std::env::temp_dir().join(format!("axialcad-mcp-tunnel-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = create_config(&directory, "tunnel_0123456789abcdef0123456789abcdef", 7978, 32001).unwrap();
        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(contents.contains("api_key: env:CONTROL_PLANE_API_KEY"));
        assert!(contents.contains("Authorization: env:AXIALCAD_TUNNEL_AUTHORIZATION"));
        assert!(!contents.contains("runtime-secret"));
        assert!(!contents.contains("pairing-secret"));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
}
