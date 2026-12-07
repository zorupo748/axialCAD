//! Supervise the optional OpenAI Secure MCP Tunnel client.
use std::collections::VecDeque;
use std::io::{BufRead, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cadcraft_ui_egui::control::ControlWake;

const RELEASES_URL: &str = "https://github.com/openai/tunnel-client/releases/latest";
const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);
const READY_TIMEOUT: Duration = Duration::from_secs(60);
const STARTUP_PROBE_INTERVAL: Duration = Duration::from_secs(2);
const REVALIDATE_INTERVAL: Duration = Duration::from_secs(15);
const UNHEALTHY_RECHECK_INTERVAL: Duration = Duration::from_secs(5);
const PENDING_PROBE_BACKUP_INTERVAL: Duration = Duration::from_secs(3);
const MAX_DIAGNOSTIC_LINE_BYTES: usize = 4096;

static NEXT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

type ProbeSpawner = Arc<dyn Fn(u64, u16, Arc<AtomicBool>, Sender<ProbeOutcome>, ControlWake) -> bool + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProbeOutcome {
    pub(crate) instance_id: u64,
    pub(crate) ready: bool,
}

enum ProcessHandle {
    Child {
        child: Child,
        config_path: PathBuf,
    },
    #[cfg(test)]
    Fake(Arc<Mutex<FakeChildState>>),
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct FakeChildState {
    pub(crate) exit: Option<Result<Option<i32>, String>>,
    pub(crate) killed: bool,
}

impl ProcessHandle {
    fn try_wait(&mut self) -> Result<Option<Option<i32>>, String> {
        match self {
            Self::Child { child, .. } => match child.try_wait() {
                Ok(Some(status)) => Ok(Some(status.code())),
                Ok(None) => Ok(None),
                Err(error) => Err(format!("Cannot inspect the tunnel client: {error}")),
            },
            #[cfg(test)]
            Self::Fake(state) => match state.lock() {
                Ok(guard) => match &guard.exit {
                    Some(Ok(code)) => Ok(Some(*code)),
                    Some(Err(error)) => Err(error.clone()),
                    None => Ok(None),
                },
                Err(_) => Err("Cannot inspect the tunnel client.".into()),
            },
        }
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        match self {
            Self::Child { child, config_path } => {
                if child.try_wait().ok().flatten().is_none() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                let _ = std::fs::remove_file(config_path);
            }
            #[cfg(test)]
            Self::Fake(state) => {
                if let Ok(mut guard) = state.lock() {
                    guard.killed = true;
                }
            }
        }
    }
}

pub(crate) struct TunnelProcess {
    instance_id: u64,
    process: ProcessHandle,
    health_port: u16,
    started: Instant,
    next_probe_at: Instant,
    ever_ready: bool,
    currently_ready: bool,
    pending_probe: Option<Receiver<ProbeOutcome>>,
    cancelled: Arc<AtomicBool>,
    wake: ControlWake,
    probe_spawner: ProbeSpawner,
    diagnostics: Arc<Mutex<VecDeque<String>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum State {
    Starting,
    LocalReady,
    Delayed(String),
    Unhealthy(String),
    Stopped(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PollResult {
    pub(crate) state: State,
    pub(crate) next_wake: Option<Duration>,
}

impl TunnelProcess {
    pub(crate) fn start(tunnel_id: &str, api_key: &str, mcp_port: u16, pairing: &str, wake: ControlWake) -> Result<Self, String> {
        if !valid_tunnel_id(tunnel_id) {
            return Err("Enter a valid OpenAI tunnel ID.".into());
        }
        if api_key.is_empty() || api_key.len() > crate::mcp_credentials::MAX_SECRET_BYTES || api_key.chars().any(char::is_control) {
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
            let secrets = [api_key.to_owned(), pairing.to_owned(), authorization];
            let wake_on_exit = Arc::clone(&wake);
            let _ = std::thread::Builder::new()
                .name("cadcraft-mcp-tunnel-log".into())
                .spawn(move || collect_diagnostics(stderr, &sink, &secrets, wake_on_exit));
        }
        let now = Instant::now();
        Ok(Self {
            instance_id: NEXT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed),
            process: ProcessHandle::Child { child, config_path },
            health_port,
            started: now,
            next_probe_at: now + STARTUP_PROBE_INTERVAL,
            ever_ready: false,
            currently_ready: false,
            pending_probe: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            wake,
            probe_spawner: Arc::new(spawn_health_probe),
            diagnostics,
        })
    }

    #[cfg(test)]
    pub(crate) fn with_harness(now: Instant, child_state: Arc<Mutex<FakeChildState>>, wake: ControlWake, probe_spawner: ProbeSpawner) -> Self {
        Self {
            instance_id: NEXT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed),
            process: ProcessHandle::Fake(child_state),
            health_port: 0,
            started: now,
            next_probe_at: now + STARTUP_PROBE_INTERVAL,
            ever_ready: false,
            currently_ready: false,
            pending_probe: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            wake,
            probe_spawner,
            diagnostics: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    #[cfg(test)]
    pub(crate) fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub(crate) fn poll_at(&mut self, now: Instant) -> PollResult {
        match self.process.try_wait() {
            Ok(Some(code)) => {
                self.cancelled.store(true, Ordering::Release);
                self.pending_probe = None;
                let detail = self.last_diagnostic().unwrap_or_else(|| {
                    code.map_or_else(
                        || "The tunnel client exited unexpectedly.".to_string(),
                        |code| format!("The tunnel client exited with status {code}."),
                    )
                });
                return PollResult { state: State::Stopped(detail), next_wake: None };
            }
            Err(error) => {
                self.cancelled.store(true, Ordering::Release);
                self.pending_probe = None;
                return PollResult { state: State::Stopped(error), next_wake: None };
            }
            Ok(None) => {}
        }

        if let Some(rx) = &self.pending_probe {
            match rx.try_recv() {
                Ok(outcome) => {
                    self.pending_probe = None;
                    if outcome.instance_id == self.instance_id {
                        if outcome.ready {
                            self.ever_ready = true;
                            self.currently_ready = true;
                            self.next_probe_at = now + REVALIDATE_INTERVAL;
                        } else {
                            self.currently_ready = false;
                            let interval = if self.ever_ready { UNHEALTHY_RECHECK_INTERVAL } else { STARTUP_PROBE_INTERVAL };
                            self.next_probe_at = now + interval;
                        }
                    } else {
                        // Discard stale outcome from another tunnel instance and schedule a fresh probe.
                        let interval = if self.ever_ready && self.currently_ready {
                            REVALIDATE_INTERVAL
                        } else if self.ever_ready {
                            UNHEALTHY_RECHECK_INTERVAL
                        } else {
                            STARTUP_PROBE_INTERVAL
                        };
                        self.next_probe_at = now + interval;
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.pending_probe = None;
                    self.currently_ready = false;
                    let interval = if self.ever_ready { UNHEALTHY_RECHECK_INTERVAL } else { STARTUP_PROBE_INTERVAL };
                    self.next_probe_at = now + interval;
                }
            }
        }

        if self.pending_probe.is_none() && now >= self.next_probe_at {
            let (tx, rx) = mpsc::channel();
            let launched = (self.probe_spawner)(self.instance_id, self.health_port, Arc::clone(&self.cancelled), tx, Arc::clone(&self.wake));
            if launched {
                self.pending_probe = Some(rx);
            } else {
                self.currently_ready = false;
                let interval = if self.ever_ready { UNHEALTHY_RECHECK_INTERVAL } else { STARTUP_PROBE_INTERVAL };
                self.next_probe_at = now + interval;
            }
        }

        let state = if self.currently_ready {
            State::LocalReady
        } else if self.ever_ready {
            State::Unhealthy(self.last_diagnostic().unwrap_or_else(|| "Tunnel process is running, but local readiness (/readyz) failed.".into()))
        } else if now.saturating_duration_since(self.started) >= READY_TIMEOUT {
            State::Delayed(
                self.last_diagnostic().unwrap_or_else(|| "Tunnel process is running, but local readiness (/readyz) has not succeeded yet.".into()),
            )
        } else {
            State::Starting
        };

        let next_wake = if self.pending_probe.is_some() {
            let backup = PENDING_PROBE_BACKUP_INTERVAL;
            if !self.ever_ready {
                let deadline = self.started + READY_TIMEOUT;
                if deadline > now { Some(backup.min(deadline.saturating_duration_since(now).max(Duration::from_millis(50)))) } else { Some(backup) }
            } else {
                Some(backup)
            }
        } else {
            Some(self.next_probe_at.saturating_duration_since(now).max(Duration::from_millis(50)))
        };

        PollResult { state, next_wake }
    }

    fn last_diagnostic(&self) -> Option<String> {
        self.diagnostics.lock().ok()?.back().cloned()
    }
}

impl Drop for TunnelProcess {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.pending_probe = None;
    }
}

fn spawn_health_probe(instance_id: u64, health_port: u16, cancelled: Arc<AtomicBool>, tx: Sender<ProbeOutcome>, wake: ControlWake) -> bool {
    std::thread::Builder::new()
        .name("cadcraft-mcp-tunnel-probe".into())
        .spawn(move || {
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let ready = probe_ready(health_port);
            if !cancelled.load(Ordering::Acquire) {
                let _ = tx.send(ProbeOutcome { instance_id, ready });
                wake();
            }
        })
        .is_ok()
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

fn collect_diagnostics(stderr: impl Read, sink: &Mutex<VecDeque<String>>, secrets: &[String], wake: ControlWake) {
    let mut reader = std::io::BufReader::new(stderr);
    let mut line = Vec::new();
    loop {
        line.clear();
        let mut truncated = false;
        let mut eof = false;
        loop {
            match reader.fill_buf() {
                Ok([]) => {
                    eof = true;
                    break;
                }
                Ok(buf) => {
                    let newline = buf.iter().position(|&b| b == b'\n');
                    let take_len = newline.map_or(buf.len(), |pos| pos + 1);
                    if line.len() < MAX_DIAGNOSTIC_LINE_BYTES {
                        let keep = take_len.min(MAX_DIAGNOSTIC_LINE_BYTES - line.len());
                        line.extend_from_slice(&buf[..keep]);
                        if keep < take_len {
                            truncated = true;
                        }
                    } else {
                        truncated = true;
                    }
                    reader.consume(take_len);
                    if newline.is_some() {
                        break;
                    }
                }
                Err(_) => {
                    eof = true;
                    break;
                }
            }
        }
        if eof && line.is_empty() {
            break;
        }
        if truncated {
            if let Ok(mut entries) = sink.lock() {
                if entries.len() == 64 {
                    entries.pop_front();
                }
                entries.push_back("Overlong tunnel diagnostic omitted.".to_string());
            }
        } else {
            let text = String::from_utf8_lossy(&line).trim().to_string();
            if !text.is_empty() {
                let lower = text.to_ascii_lowercase();
                let sensitive = secrets.iter().any(|secret| !secret.is_empty() && text.contains(secret))
                    || ["authorization", "bearer ", "api_key", "access_token", "refresh_token", "control_plane_api_key"]
                        .iter()
                        .any(|needle| lower.contains(needle));
                let safe = if sensitive { "Sensitive tunnel diagnostic omitted.".to_string() } else { text.chars().take(512).collect() };
                if let Ok(mut entries) = sink.lock() {
                    if entries.len() == 64 {
                        entries.pop_front();
                    }
                    entries.push_back(safe);
                }
            }
        }
        if eof {
            break;
        }
    }
    wake();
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
        && response.lines().next().is_some_and(|line| line.starts_with("HTTP/1.1 200 ") || line.starts_with("HTTP/1.0 200 "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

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

    #[test]
    fn transitions_starting_to_local_ready_to_unhealthy_and_stopped() {
        let child = Arc::new(Mutex::new(FakeChildState::default()));
        let results = Arc::new(Mutex::new(VecDeque::from([true, false])));
        let launches = Arc::new(AtomicUsize::new(0));
        let spawner_results = Arc::clone(&results);
        let spawner_launches = Arc::clone(&launches);
        let spawner: ProbeSpawner = Arc::new(move |instance_id, _port, _cancelled, tx, _wake| {
            spawner_launches.fetch_add(1, Ordering::SeqCst);
            let ready = spawner_results.lock().unwrap().pop_front().unwrap_or(false);
            let _ = tx.send(ProbeOutcome { instance_id, ready });
            true
        });

        let t0 = Instant::now();
        let mut tunnel = TunnelProcess::with_harness(t0, Arc::clone(&child), Arc::new(|| {}), spawner);
        assert_eq!(tunnel.poll_at(t0).state, State::Starting);
        assert_eq!(launches.load(Ordering::SeqCst), 0);

        // First probe launches at t0 + STARTUP_PROBE_INTERVAL; result consumed on next poll.
        assert_eq!(tunnel.poll_at(t0 + STARTUP_PROBE_INTERVAL).state, State::Starting);
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        let ready = tunnel.poll_at(t0 + STARTUP_PROBE_INTERVAL);
        assert_eq!(ready.state, State::LocalReady);
        assert_eq!(ready.next_wake, Some(REVALIDATE_INTERVAL));

        // Revalidation runs after REVALIDATE_INTERVAL and detects readiness loss while process lives.
        let t_recheck = t0 + STARTUP_PROBE_INTERVAL + REVALIDATE_INTERVAL;
        assert_eq!(tunnel.poll_at(t_recheck).state, State::LocalReady);
        assert_eq!(launches.load(Ordering::SeqCst), 2);
        let unhealthy = tunnel.poll_at(t_recheck);
        assert!(matches!(unhealthy.state, State::Unhealthy(_)));
        assert_eq!(unhealthy.next_wake, Some(UNHEALTHY_RECHECK_INTERVAL));

        // Process exit transitions cleanly to Stopped.
        child.lock().unwrap().exit = Some(Ok(Some(2)));
        let stopped = tunnel.poll_at(t_recheck + Duration::from_secs(1));
        assert_eq!(stopped.state, State::Stopped("The tunnel client exited with status 2.".into()));
        assert_eq!(stopped.next_wake, None);
    }

    #[test]
    fn slow_probe_never_blocks_poll_and_limits_to_one_in_flight_probe() {
        let child = Arc::new(Mutex::new(FakeChildState::default()));
        let launches = Arc::new(AtomicUsize::new(0));
        let (release_tx, release_rx) = mpsc::channel::<bool>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let started_tx = Arc::new(Mutex::new(started_tx));
        let spawner_launches = Arc::clone(&launches);

        let spawner: ProbeSpawner = Arc::new(move |instance_id, _port, _cancelled, tx, wake| {
            spawner_launches.fetch_add(1, Ordering::SeqCst);
            let rx = Arc::clone(&release_rx);
            let started = Arc::clone(&started_tx);
            std::thread::spawn(move || {
                let _ = started.lock().unwrap().send(());
                if let Ok(ready) = rx.lock().unwrap().recv() {
                    let _ = tx.send(ProbeOutcome { instance_id, ready });
                    wake();
                }
            });
            true
        });

        let (done_tx, done_rx) = mpsc::channel::<()>();
        let done_tx = Mutex::new(done_tx);
        let wake: ControlWake = Arc::new(move || {
            if let Ok(guard) = done_tx.lock() {
                let _ = guard.send(());
            }
        });

        let t0 = Instant::now();
        let mut tunnel = TunnelProcess::with_harness(t0, child, wake, spawner);
        let t1 = t0 + STARTUP_PROBE_INTERVAL;

        // Launch probe on background thread; poll_at returns immediately while probe is blocked.
        let poll1 = tunnel.poll_at(t1);
        assert_eq!(poll1.state, State::Starting);
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        // Repeated polls over advancing time MUST NOT spawn a second concurrent probe.
        assert_eq!(tunnel.poll_at(t1 + Duration::from_secs(5)).state, State::Starting);
        assert_eq!(tunnel.poll_at(t1 + Duration::from_secs(20)).state, State::Starting);
        assert_eq!(launches.load(Ordering::SeqCst), 1);

        // Release blocked probe, wait deterministically for wake, and verify next poll consumes it.
        release_tx.send(true).unwrap();
        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(tunnel.poll_at(t1 + Duration::from_secs(21)).state, State::LocalReady);
        assert_eq!(launches.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn discards_stale_probe_outcome_from_other_instance_or_after_stop() {
        let child1 = Arc::new(Mutex::new(FakeChildState::default()));
        let captured_sender: Arc<Mutex<Option<(u64, Sender<ProbeOutcome>, Arc<AtomicBool>)>>> = Arc::new(Mutex::new(None));
        let cap1 = Arc::clone(&captured_sender);
        let spawner1: ProbeSpawner = Arc::new(move |instance_id, _port, cancelled, tx, _wake| {
            *cap1.lock().unwrap() = Some((instance_id, tx, cancelled));
            true
        });

        let t0 = Instant::now();
        let mut tunnel1 = TunnelProcess::with_harness(t0, Arc::clone(&child1), Arc::new(|| {}), spawner1);
        let id1 = tunnel1.instance_id();
        assert_eq!(tunnel1.poll_at(t0 + STARTUP_PROBE_INTERVAL).state, State::Starting);

        // Stop/drop tunnel1: its cancelled flag flips and its probe channel closes.
        drop(tunnel1);
        let (old_id, old_tx, old_cancelled) = captured_sender.lock().unwrap().take().unwrap();
        assert_eq!(old_id, id1);
        assert!(old_cancelled.load(Ordering::Acquire));
        assert!(child1.lock().unwrap().killed);
        assert!(old_tx.send(ProbeOutcome { instance_id: old_id, ready: true }).is_err());

        // Start a replacement tunnel2 and feed it a mismatched outcome carrying old_id.
        let child2 = Arc::new(Mutex::new(FakeChildState::default()));
        let spawner2: ProbeSpawner = Arc::new(move |_instance_id, _port, _cancelled, tx, _wake| {
            let _ = tx.send(ProbeOutcome { instance_id: old_id, ready: true });
            true
        });
        let mut tunnel2 = TunnelProcess::with_harness(t0, child2, Arc::new(|| {}), spawner2);
        assert_ne!(tunnel2.instance_id(), old_id);
        assert_eq!(tunnel2.poll_at(t0 + STARTUP_PROBE_INTERVAL).state, State::Starting);
        assert_eq!(tunnel2.poll_at(t0 + STARTUP_PROBE_INTERVAL).state, State::Starting);
    }

    #[test]
    fn disconnected_pending_probe_clears_slot_and_recovers_on_retry() {
        let child = Arc::new(Mutex::new(FakeChildState::default()));
        let launches = Arc::new(AtomicUsize::new(0));
        let spawner_launches = Arc::clone(&launches);
        let spawner: ProbeSpawner = Arc::new(move |instance_id, _port, _cancelled, tx, _wake| {
            let attempt = spawner_launches.fetch_add(1, Ordering::SeqCst) + 1;
            if attempt == 1 {
                // First probe drops sender without sending (simulates crashed/disconnected worker).
                drop(tx);
            } else {
                let _ = tx.send(ProbeOutcome { instance_id, ready: true });
            }
            true
        });

        let t0 = Instant::now();
        let mut tunnel = TunnelProcess::with_harness(t0, child, Arc::new(|| {}), spawner);
        let t1 = t0 + STARTUP_PROBE_INTERVAL;

        // First probe launches and disconnects immediately; next poll clears pending_probe and schedules retry.
        assert_eq!(tunnel.poll_at(t1).state, State::Starting);
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        let after_disconnect = tunnel.poll_at(t1);
        assert_eq!(after_disconnect.state, State::Starting);
        assert_eq!(after_disconnect.next_wake, Some(STARTUP_PROBE_INTERVAL));

        // Advancing to the retry slot launches probe #2 and transitions to LocalReady.
        let t2 = t1 + STARTUP_PROBE_INTERVAL;
        assert_eq!(tunnel.poll_at(t2).state, State::Starting);
        assert_eq!(launches.load(Ordering::SeqCst), 2);
        let recovered = tunnel.poll_at(t2);
        assert_eq!(recovered.state, State::LocalReady);
        assert_eq!(recovered.next_wake, Some(REVALIDATE_INTERVAL));
    }

    #[test]
    fn backup_next_wake_recovers_disconnected_probe_after_ready_without_worker_wake() {
        let child = Arc::new(Mutex::new(FakeChildState::default()));
        let launches = Arc::new(AtomicUsize::new(0));
        let wakes = Arc::new(AtomicUsize::new(0));
        let spawner_launches = Arc::clone(&launches);

        // Probe #1 succeeds (enters LocalReady / ever_ready = true),
        // probe #2 drops sender without calling wake() (simulates silent worker crash),
        // probe #3 succeeds without calling wake() either — every step is driven strictly by next_wake.
        let spawner: ProbeSpawner = Arc::new(move |instance_id, _port, _cancelled, tx, _wake| {
            let attempt = spawner_launches.fetch_add(1, Ordering::SeqCst) + 1;
            match attempt {
                1 | 3 => {
                    let _ = tx.send(ProbeOutcome { instance_id, ready: true });
                }
                _ => drop(tx),
            }
            true
        });

        let wake_counter = Arc::clone(&wakes);
        let wake: ControlWake = Arc::new(move || {
            wake_counter.fetch_add(1, Ordering::SeqCst);
        });

        let mut now = Instant::now();
        let mut tunnel = TunnelProcess::with_harness(now, child, wake, spawner);

        // Advance using ONLY next_wake until LocalReady is reached.
        let initial = tunnel.poll_at(now);
        assert_eq!(initial.state, State::Starting);
        now += initial.next_wake.unwrap();

        let launched1 = tunnel.poll_at(now);
        assert_eq!(launched1.state, State::Starting);
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert_eq!(launched1.next_wake, Some(PENDING_PROBE_BACKUP_INTERVAL));
        now += launched1.next_wake.unwrap();

        let ready = tunnel.poll_at(now);
        assert_eq!(ready.state, State::LocalReady);
        assert_eq!(ready.next_wake, Some(REVALIDATE_INTERVAL));

        // Revalidation probe #2 launches after REVALIDATE_INTERVAL and silently disconnects without calling wake().
        now += ready.next_wake.unwrap();
        let launched2 = tunnel.poll_at(now);
        assert_eq!(launched2.state, State::LocalReady);
        assert_eq!(launches.load(Ordering::SeqCst), 2);
        assert_eq!(
            launched2.next_wake,
            Some(PENDING_PROBE_BACKUP_INTERVAL),
            "ever_ready must still schedule spaced backup wake while probe is pending"
        );

        // Stepping by backup next_wake consumes Disconnected without spawning a concurrent probe.
        now += launched2.next_wake.unwrap();
        let after_disconnect = tunnel.poll_at(now);
        assert!(matches!(after_disconnect.state, State::Unhealthy(_)));
        assert_eq!(launches.load(Ordering::SeqCst), 2);
        assert_eq!(after_disconnect.next_wake, Some(UNHEALTHY_RECHECK_INTERVAL));

        // Stepping by UNHEALTHY_RECHECK_INTERVAL launches probe #3, then backup wake consumes LocalReady.
        now += after_disconnect.next_wake.unwrap();
        let launched3 = tunnel.poll_at(now);
        assert_eq!(launches.load(Ordering::SeqCst), 3);
        assert_eq!(launched3.next_wake, Some(PENDING_PROBE_BACKUP_INTERVAL));

        now += launched3.next_wake.unwrap();
        let recovered = tunnel.poll_at(now);
        assert_eq!(recovered.state, State::LocalReady);
        assert_eq!(recovered.next_wake, Some(REVALIDATE_INTERVAL));
        assert_eq!(wakes.load(Ordering::SeqCst), 0, "recovery must not depend on worker wake");
    }

    #[test]
    fn collect_diagnostics_omits_overlong_lines_crossing_limit_and_pairing_tokens() {
        let pairing = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let long_secret_head = "SECRET_HEAD_MARKER_";
        let long_secret_tail = "_SECRET_TAIL_MARKER";
        let long_secret = format!("{long_secret_head}{}{long_secret_tail}", "s".repeat(1200 - long_secret_head.len() - long_secret_tail.len()));
        let secrets = [long_secret.clone(), pairing.to_owned(), format!("Bearer {pairing}")];

        // Line 1: overlong line whose secret starts before MAX_DIAGNOSTIC_LINE_BYTES and crosses the cap.
        let prefix = "p".repeat(MAX_DIAGNOSTIC_LINE_BYTES - 60);
        let overlong_line = format!("{prefix}{long_secret}\n");
        // Line 2: short line containing the bare 64-hex pairing token without any "Bearer" keyword.
        let pairing_line = format!("upstream rejected credential {pairing} on loopback\n");
        // Line 3: safe diagnostic line that should pass through.
        let safe_line = "local health listener bound\n";

        let input = format!("{overlong_line}{pairing_line}{safe_line}");
        let sink = Mutex::new(VecDeque::new());
        let woke = Arc::new(AtomicBool::new(false));
        let woke_flag = Arc::clone(&woke);
        let wake: ControlWake = Arc::new(move || woke_flag.store(true, Ordering::SeqCst));

        collect_diagnostics(input.as_bytes(), &sink, &secrets, wake);

        assert!(woke.load(Ordering::SeqCst));
        let entries: Vec<String> = sink.lock().unwrap().iter().cloned().collect();
        assert_eq!(
            entries,
            vec![
                "Overlong tunnel diagnostic omitted.".to_string(),
                "Sensitive tunnel diagnostic omitted.".to_string(),
                "local health listener bound".to_string(),
            ]
        );
        for entry in &entries {
            assert!(!entry.contains(long_secret_head), "truncated line leaked secret prefix: {entry}");
            assert!(!entry.contains(long_secret_tail), "truncated line leaked secret suffix: {entry}");
            assert!(!entry.contains(pairing), "diagnostic leaked pairing token: {entry}");
        }
    }
}
