//! Supervised local OAuth bridge process (127.0.0.1:8081 -> local loopback MCP).
use std::collections::VecDeque;
use std::io::{BufRead, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cadcraft_ui_egui::control::ControlWake;
use serde_json::{Value, json};

pub(crate) const DEFAULT_BRIDGE_PORT: u16 = 8081;
pub(crate) const DEFAULT_PUBLIC_URL: &str = "https://fedora.tail451a97.ts.net";
pub(crate) const DEFAULT_ALLOWED_USER: &str = "zorupo748";

const WELL_KNOWN_PATH: &str = "/.well-known/oauth-authorization-server";
const INSTANCE_HEADER: &str = "x-axialcad-bridge-instance";
const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);
const READY_TIMEOUT: Duration = Duration::from_secs(30);
const STARTUP_PROBE_INTERVAL: Duration = Duration::from_secs(2);
const REVALIDATE_INTERVAL: Duration = Duration::from_secs(15);
const UNHEALTHY_RECHECK_INTERVAL: Duration = Duration::from_secs(5);
const PENDING_PROBE_BACKUP_INTERVAL: Duration = Duration::from_secs(3);
const MAX_DIAGNOSTIC_LINE_BYTES: usize = 4096;
const MAX_RESPONSE_BYTES: u64 = 16 * 1024;
const RUST_REAP_GRACE: Duration = Duration::from_millis(1200);
const RUST_REAP_STEP: Duration = Duration::from_millis(25);
#[cfg(unix)]
const MAX_SYMLINK_HOPS: usize = 16;

static NEXT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

const BRIDGE_SCRIPT: &str = r#"import base64
import json
import os
import secrets
import select
import signal
import socket
import sys
import threading
import time


def _close_inherited_fds():
    try:
        fds = [int(name) for name in os.listdir("/proc/self/fd") if name.isdigit()]
    except OSError:
        try:
            import resource
            limit = min(resource.getrlimit(resource.RLIMIT_NOFILE)[0], 4096)
        except Exception:
            limit = 1024
        fds = list(range(3, limit))
    for fd in fds:
        if fd >= 3:
            try:
                os.close(fd)
            except OSError:
                pass


_close_inherited_fds()

for _env_key in list(os.environ):
    if _env_key.startswith(("GITHUB_", "OAUTH_", "FASTMCP_SERVER_", "AXIALCAD_", "CONTROL_PLANE_")):
        os.environ.pop(_env_key, None)

_ready, _, _ = select.select([sys.stdin.buffer], [], [], 5.0)
if not _ready:
    sys.stderr.write("Timed out waiting for OAuth bridge configuration.\n")
    sys.exit(2)

_raw_boot = sys.stdin.buffer.readline(16385)
if not _raw_boot or len(_raw_boot) > 16384 or not _raw_boot.endswith(b"\n"):
    sys.stderr.write("Invalid OAuth bridge boot configuration.\n")
    sys.exit(2)

try:
    _cfg = json.loads(_raw_boot.decode("utf-8"))
finally:
    del _raw_boot

_eof_seen = threading.Event()


def _watch_stdin_eof():
    try:
        while True:
            chunk = sys.stdin.buffer.read(1)
            if chunk == b"":
                break
    except Exception:
        pass
    _eof_seen.set()
    try:
        os.kill(os.getpid(), signal.SIGTERM)
    except Exception:
        pass
    deadline = time.monotonic() + 0.8
    while time.monotonic() < deadline:
        time.sleep(0.05)
    os._exit(0)


signal.signal(signal.SIGTERM, lambda *_: None)
threading.Thread(target=_watch_stdin_eof, name="axialcad-stdin-sentinel", daemon=True).start()

import importlib.metadata as _md
import inspect
import logging

# Enforce the exact Python package versions verified in the local virtual environment.
_VERIFIED_PACKAGES = {
    "fastmcp": "4.2.6",
    "mcp": "2.3.0",
    "uvicorn": "0.55.0",
    "httpx2": "2.17.1",
    "starlette": "1.10.0",
    "cryptography": "51.0.0",
    "py-key-value-aio": "0.5.0",
}

for _pkg, _expected in _VERIFIED_PACKAGES.items():
    try:
        _actual = _md.version(_pkg)
    except _md.PackageNotFoundError:
        sys.stderr.write(f"Required OAuth bridge package '{_pkg}' (verified {_expected}) is missing.\n")
        sys.exit(2)
    if _actual != _expected:
        sys.stderr.write(f"Unsupported OAuth bridge package version for '{_pkg}': found {_actual}, verified {_expected}.\n")
        sys.exit(2)

from starlette.middleware import Middleware
from fastmcp.client.transports import StreamableHttpTransport
from fastmcp.server import create_proxy
from fastmcp.server.auth import OAuthProxy
from fastmcp.server.auth.providers.github import GitHubTokenVerifier
from fastmcp.server.providers.proxy import ProxyClient

if "forward_incoming_headers" not in inspect.signature(ProxyClient.__init__).parameters:
    sys.stderr.write("Unsupported ProxyClient API in fastmcp.\n")
    sys.exit(2)

logging.getLogger("httpx").setLevel(logging.WARNING)
logging.getLogger("httpcore").setLevel(logging.WARNING)
logging.getLogger("uvicorn.access").setLevel(logging.WARNING)


class _InstanceHeaderMiddleware:
    def __init__(self, app, header_value: str):
        self.app = app
        self.header_value = header_value.encode("ascii")

    async def __call__(self, scope, receive, send):
        if scope["type"] != "http":
            await self.app(scope, receive, send)
            return

        async def send_wrapper(message):
            if message["type"] == "http.response.start":
                headers = list(message.get("headers", []))
                headers.append((b"x-axialcad-bridge-instance", self.header_value))
                message = {**message, "headers": headers}
            await send(message)

        await self.app(scope, receive, send_wrapper)


_allowed_user = _cfg["allowed_user"]
_public_url = _cfg["public_url"]

# Persistent JWT signing key. FastMCP used to derive this key from the upstream
# client secret on every boot; any secret change produced a new key, a new
# encrypted client-store fingerprint and orphaned the ChatGPT client
# registration (forced re-registration). The key is now generated once, stored
# privately next to this state directory and reused across restarts, binary
# updates and worktree changes. On the first run after the fix, the legacy
# secret-derived key is adopted so the existing client store keeps working.
_jwt_key = None
_state_dir = _cfg.get("oauth_state_dir") or ""
if _state_dir:
    _key_file = os.path.join(_state_dir, "signing-key")
    try:
        with open(_key_file, "r", encoding="ascii") as _f:
            _stored_key = _f.read().strip()
        if len(base64.b64decode(_stored_key, altchars=b"-_", validate=True)) >= 32:
            _jwt_key = _stored_key.encode("ascii")
    except (OSError, ValueError, UnicodeError):
        _jwt_key = None
    if _jwt_key is None:
        from fastmcp.server.auth.jwt_issuer import derive_jwt_key

        if _cfg.get("adopt_legacy_key"):
            # One-time adoption: reproduce exactly the key FastMCP derived from
            # the upstream secret, so the existing encrypted client store (same
            # fingerprint directory) and the registrations inside it keep working.
            _jwt_key = derive_jwt_key(
                high_entropy_material=_cfg["github_client_secret"],
                salt="fastmcp-jwt-signing-key",
            )
        else:
            _jwt_key = base64.urlsafe_b64encode(secrets.token_bytes(32))
        try:
            os.makedirs(_state_dir, mode=0o700, exist_ok=True)
            _tmp_key_file = "%s.tmp.%d" % (_key_file, os.getpid())
            with open(_tmp_key_file, "w", encoding="ascii") as _f:
                _f.write(_jwt_key.decode("ascii"))
            os.chmod(_tmp_key_file, 0o600)
            os.replace(_tmp_key_file, _key_file)
        except OSError:
            pass
    del _key_file
if _jwt_key is None:
    # No persistent state directory available: ephemeral key for this run only.
    _jwt_key = base64.urlsafe_b64encode(secrets.token_bytes(32))


class _PrivateGitHubVerifier(GitHubTokenVerifier):
    async def verify_token(self, token: str):
        result = await super().verify_token(token)
        if result is None:
            return None
        if result.claims.get("login") != _allowed_user:
            return None
        return result


_auth = OAuthProxy(
    upstream_authorization_endpoint="https://github.com/login/oauth/authorize",
    upstream_token_endpoint="https://github.com/login/oauth/access_token",
    upstream_client_id=_cfg["github_client_id"],
    upstream_client_secret=_cfg["github_client_secret"],
    token_verifier=_PrivateGitHubVerifier(required_scopes=["read:user"]),
    base_url=_public_url,
    jwt_signing_key=_jwt_key,
    allowed_client_redirect_uris=[
        "https://chatgpt.com/connector_platform_oauth_redirect",
        "https://chatgpt.com/connector/oauth/*",
        "https://www.perplexity.ai/rest/connections/oauth_callback",
        "https://callback.mistral.ai/v1/integrations_auth/oauth2_callback",
        "https://claude.ai/api/mcp/auth_callback",
        # Added by the user in the MCP panel (validated by axialCAD).
        *_cfg.get("extra_redirect_uris", []),
    ],
)

_transport = StreamableHttpTransport(
    url=_cfg["mcp_url"],
    headers={"Authorization": f"Bearer {_cfg['pairing_token']}"},
)
_backend = ProxyClient(_transport, forward_incoming_headers=False, mode="legacy")
_mcp = create_proxy(_backend, name="axialCAD", auth=_auth, mode="legacy")

_listen_host = _cfg["listen_host"]
_listen_port = int(_cfg["listen_port"])

if _eof_seen.is_set():
    sys.exit(0)

_sock = None
for _attempt in range(6):
    _candidate = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    _candidate.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    try:
        _candidate.bind((_listen_host, _listen_port))
        _candidate.listen(128)
        _sock = _candidate
        break
    except OSError as _exc:
        _candidate.close()
        if _attempt < 5 and not _eof_seen.is_set():
            time.sleep(0.15)
        else:
            sys.stderr.write(f"Port {_listen_host}:{_listen_port} is already in use: {_exc}\n")
            sys.exit(3)

if _eof_seen.is_set():
    if _sock is not None:
        _sock.close()
    sys.exit(0)

try:
    _mcp.run(
        transport="http",
        show_banner=False,
        host=_listen_host,
        port=_listen_port,
        json_response=True,
        stateless_http=True,
        sockets=[_sock],
        middleware=[Middleware(_InstanceHeaderMiddleware, header_value=_cfg["instance_nonce"])],
        uvicorn_config={"timeout_graceful_shutdown": 1, "access_log": False, "log_level": "warning"},
    )
finally:
    if _sock is not None:
        try:
            _sock.close()
        except OSError:
            pass
"#;

pub(crate) struct BridgeConfig {
    pub(crate) mcp_port: u16,
    pub(crate) pairing_token: String,
    pub(crate) listen_port: u16,
    pub(crate) public_url: String,
    pub(crate) allowed_user: String,
    pub(crate) client_id: String,
    pub(crate) client_secret: String,
    /// Directory holding the persistent JWT signing key (`signing-key` inside).
    /// Empty means ephemeral (no persistence across restarts).
    pub(crate) oauth_state_dir: String,
    /// Adopt the legacy secret-derived signing key on first run so the existing
    /// encrypted FastMCP client store (and its client registrations) keep working.
    pub(crate) adopt_legacy_key: bool,
    /// Callback addresses of other AI clients the user allowed (see [`parse_redirect_uri`]).
    pub(crate) extra_redirect_uris: Vec<String>,
}

/// The most callback addresses the user can add.
pub(crate) const MAX_EXTRA_REDIRECTS: usize = 32;

/// The callback address in what the user pasted: the address itself, or the whole error a client
/// shows when it is refused (`… Redirect URI 'https://…' does not match …`). Authorization codes
/// are sent to this address, so only an exact one is taken: https (http only on this computer),
/// with a path, and none of the characters the bridge would read as wildcards.
pub(crate) fn parse_redirect_uri(input: &str) -> Option<String> {
    let input = input.trim();
    let uri = match input.split_once("Redirect URI '") {
        Some((_, rest)) => rest.split_once('\'')?.0,
        None => input,
    };
    if uri.len() > 512 || !uri.chars().all(|c| c.is_ascii_graphic() && !"*?[]#\\\"'<>".contains(c)) {
        return None;
    }
    let (secure, rest) = match uri.strip_prefix("https://") {
        Some(rest) => (true, rest),
        None => (false, uri.strip_prefix("http://")?),
    };
    let (authority, path) = rest.split_once('/')?;
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    let local = host == "localhost" || host == "127.0.0.1";
    let named = !host.is_empty() && host.split('.').all(|label| !label.is_empty() && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    let port_ok = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|p| p != 0));
    let path_ok =
        !path.is_empty() && path.split('/').all(|s| !matches!(s.to_ascii_lowercase().as_str(), "." | ".." | "%2e" | "%2e%2e" | ".%2e" | "%2e."));
    let host_ok = local || (secure && named && host.contains('.'));
    (host_ok && port_ok && path_ok).then(|| uri.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProbeHealth {
    Ready,
    NotReady,
    ForeignProcess,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProbeOutcome {
    pub(crate) instance_id: u64,
    pub(crate) health: ProbeHealth,
}

type ProbeSpawner = Arc<dyn Fn(u64, u16, String, String, Arc<AtomicBool>, Sender<ProbeOutcome>, ControlWake) -> bool + Send + Sync>;

enum ProcessHandle {
    Child {
        child: Option<Child>,
        stdin_sentinel: Option<ChildStdin>,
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
            Self::Child { child, .. } => {
                let Some(child) = child.as_mut() else {
                    return Ok(Some(None));
                };
                match child.try_wait() {
                    Ok(Some(status)) => Ok(Some(status.code())),
                    Ok(None) => Ok(None),
                    Err(error) => Err(format!("Cannot inspect the OAuth bridge process: {error}")),
                }
            }
            #[cfg(test)]
            Self::Fake(state) => match state.lock() {
                Ok(guard) => match &guard.exit {
                    Some(Ok(code)) => Ok(Some(*code)),
                    Some(Err(error)) => Err(error.clone()),
                    None => Ok(None),
                },
                Err(_) => Err("Cannot inspect the OAuth bridge process.".into()),
            },
        }
    }
}

/// Close the sentinel pipe first and harvest the child process off the UI thread.
impl Drop for ProcessHandle {
    fn drop(&mut self) {
        match self {
            Self::Child { child, stdin_sentinel } => {
                drop(stdin_sentinel.take());
                let Some(mut child) = child.take() else {
                    return;
                };
                if child.try_wait().ok().flatten().is_some() {
                    return;
                }
                if std::thread::Builder::new().name("cadcraft-mcp-oauth-reap".into()).spawn(move || reap_child(child)).is_err() {
                    // Never block the UI thread if reaper spawning fails; still terminate best-effort.
                    log::warn!("Cannot spawn OAuth bridge reaper thread; sending immediate kill.");
                }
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

fn reap_child(mut child: Child) {
    let deadline = Instant::now() + RUST_REAP_GRACE;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => {
                if Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(RUST_REAP_STEP);
            }
            Err(error) => {
                log::warn!("OAuth bridge exit check failed during shutdown: {error}");
                break;
            }
        }
    }
    if let Err(error) = child.kill()
        && error.kind() != ErrorKind::InvalidInput
    {
        log::warn!("OAuth bridge kill failed during shutdown: {error}");
    }
    if let Err(error) = child.wait()
        && error.kind() != ErrorKind::InvalidInput
    {
        log::warn!("OAuth bridge reap wait failed during shutdown: {error}");
    }
}

pub(crate) struct OAuthBridgeProcess {
    instance_id: u64,
    instance_nonce: String,
    listen_port: u16,
    public_url: String,
    process: ProcessHandle,
    started: Instant,
    next_probe_at: Instant,
    ever_ready: bool,
    currently_ready: bool,
    foreign_process: bool,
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
    PortConflict(String),
    Stopped(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PollResult {
    pub(crate) state: State,
    pub(crate) next_wake: Option<Duration>,
}

impl OAuthBridgeProcess {
    pub(crate) fn start(config: BridgeConfig, wake: ControlWake) -> Result<Self, String> {
        let python = default_venv_python().ok_or_else(|| "axialCAD could not locate the local MCP Python environment.".to_string())?;
        Self::start_with(config, &python, BRIDGE_SCRIPT, None, wake)
    }

    pub(crate) fn start_with(
        config: BridgeConfig,
        python_path: &Path,
        script: &str,
        extra_env: Option<(&str, &str)>,
        wake: ControlWake,
    ) -> Result<Self, String> {
        validate_config(&config)?;
        let validated_python = validate_venv_python(python_path)?;
        let instance_nonce = cadcraft_mcp::control_token::random_id().map_err(|_| "Cannot allocate OAuth bridge instance token.".to_string())?;
        let boot_line = json!({
            "mcp_url": format!("http://127.0.0.1:{}/mcp", config.mcp_port),
            "listen_host": "127.0.0.1",
            "listen_port": config.listen_port,
            "public_url": config.public_url,
            "allowed_user": config.allowed_user,
            "github_client_id": config.client_id,
            "github_client_secret": config.client_secret,
            "pairing_token": config.pairing_token,
            "instance_nonce": instance_nonce,
            "oauth_state_dir": config.oauth_state_dir,
            "adopt_legacy_key": config.adopt_legacy_key,
            "extra_redirect_uris": config.extra_redirect_uris,
        })
        .to_string();

        let mut command = build_python_command(&validated_python, script);
        if let Some((key, value)) = extra_env {
            command.env(key, value);
        }
        let mut child = command.spawn().map_err(|error| format!("Could not start the local OAuth bridge process: {error}"))?;
        let Some(mut stdin) = child.stdin.take() else {
            terminate_failed_boot(&mut child);
            return Err("Could not open the OAuth bridge control pipe.".into());
        };
        if writeln!(stdin, "{boot_line}").and_then(|()| stdin.flush()).is_err() {
            drop(stdin);
            terminate_failed_boot(&mut child);
            return Err("Could not deliver OAuth bridge configuration over stdin.".into());
        }

        let diagnostics = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(stderr) = child.stderr.take() {
            let sink = Arc::clone(&diagnostics);
            let secrets = [config.client_secret.clone(), config.pairing_token.clone(), format!("Bearer {}", config.pairing_token)];
            let wake_on_exit = Arc::clone(&wake);
            let _ = std::thread::Builder::new()
                .name("cadcraft-mcp-oauth-log".into())
                .spawn(move || collect_diagnostics(stderr, &sink, &secrets, wake_on_exit));
        }

        let now = Instant::now();
        Ok(Self {
            instance_id: NEXT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed),
            instance_nonce,
            listen_port: config.listen_port,
            public_url: config.public_url,
            process: ProcessHandle::Child { child: Some(child), stdin_sentinel: Some(stdin) },
            started: now,
            next_probe_at: now + STARTUP_PROBE_INTERVAL,
            ever_ready: false,
            currently_ready: false,
            foreign_process: false,
            pending_probe: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            wake,
            probe_spawner: Arc::new(spawn_health_probe),
            diagnostics,
        })
    }

    #[cfg(test)]
    pub(crate) fn with_harness(
        now: Instant,
        port: u16,
        child_state: Arc<Mutex<FakeChildState>>,
        wake: ControlWake,
        probe_spawner: ProbeSpawner,
    ) -> Self {
        Self {
            instance_id: NEXT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed),
            instance_nonce: "test-nonce-000000000000000000000000".into(),
            listen_port: port,
            public_url: DEFAULT_PUBLIC_URL.into(),
            process: ProcessHandle::Fake(child_state),
            started: now,
            next_probe_at: now + STARTUP_PROBE_INTERVAL,
            ever_ready: false,
            currently_ready: false,
            foreign_process: false,
            pending_probe: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            wake,
            probe_spawner,
            diagnostics: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    #[cfg(test)]
    pub(crate) fn has_stdin_sentinel(&self) -> bool {
        matches!(&self.process, ProcessHandle::Child { stdin_sentinel: Some(_), .. })
    }

    pub(crate) fn poll_at(&mut self, now: Instant) -> PollResult {
        match self.process.try_wait() {
            Ok(Some(code)) => {
                self.cancelled.store(true, Ordering::Release);
                self.pending_probe = None;
                let detail = self.last_diagnostic().unwrap_or_else(|| {
                    code.map_or_else(
                        || "The OAuth bridge exited unexpectedly.".to_string(),
                        |code| format!("The OAuth bridge exited with status {code}."),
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
                        match outcome.health {
                            ProbeHealth::Ready => {
                                self.ever_ready = true;
                                self.currently_ready = true;
                                self.foreign_process = false;
                                self.next_probe_at = now + REVALIDATE_INTERVAL;
                            }
                            ProbeHealth::ForeignProcess => {
                                self.currently_ready = false;
                                self.foreign_process = true;
                                self.next_probe_at = now + UNHEALTHY_RECHECK_INTERVAL;
                            }
                            ProbeHealth::NotReady => {
                                self.currently_ready = false;
                                self.foreign_process = false;
                                self.next_probe_at = now + self.recheck_interval();
                            }
                        }
                    } else {
                        self.next_probe_at = now + self.recheck_interval();
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.pending_probe = None;
                    self.currently_ready = false;
                    self.foreign_process = false;
                    self.next_probe_at = now + self.recheck_interval();
                }
            }
        }

        if self.pending_probe.is_none() && now >= self.next_probe_at {
            let (tx, rx) = mpsc::channel();
            let launched = (self.probe_spawner)(
                self.instance_id,
                self.listen_port,
                self.public_url.clone(),
                self.instance_nonce.clone(),
                Arc::clone(&self.cancelled),
                tx,
                Arc::clone(&self.wake),
            );
            if launched {
                self.pending_probe = Some(rx);
            } else {
                self.currently_ready = false;
                self.next_probe_at = now + self.recheck_interval();
            }
        }

        let state = if self.foreign_process {
            State::PortConflict(format!("Port 127.0.0.1:{} is responding for another process.", self.listen_port))
        } else if self.currently_ready {
            State::LocalReady
        } else if self.ever_ready {
            State::Unhealthy(
                self.last_diagnostic()
                    .unwrap_or_else(|| format!("OAuth bridge is running, but local readiness on 127.0.0.1:{} failed.", self.listen_port)),
            )
        } else if now.saturating_duration_since(self.started) >= READY_TIMEOUT {
            State::Delayed(
                self.last_diagnostic()
                    .unwrap_or_else(|| format!("OAuth bridge is running, but 127.0.0.1:{} did not become ready yet.", self.listen_port)),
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

    fn recheck_interval(&self) -> Duration {
        if self.currently_ready {
            REVALIDATE_INTERVAL
        } else if self.ever_ready || self.foreign_process {
            UNHEALTHY_RECHECK_INTERVAL
        } else {
            STARTUP_PROBE_INTERVAL
        }
    }

    fn last_diagnostic(&self) -> Option<String> {
        self.diagnostics.lock().ok()?.back().cloned()
    }
}

impl Drop for OAuthBridgeProcess {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.pending_probe = None;
    }
}

fn terminate_failed_boot(child: &mut Child) {
    if let Err(error) = child.kill()
        && error.kind() != ErrorKind::InvalidInput
    {
        log::warn!("Failed to kill OAuth bridge after boot pipe failure: {error}");
    }
    if let Err(error) = child.wait()
        && error.kind() != ErrorKind::InvalidInput
    {
        log::warn!("Failed to reap OAuth bridge after boot pipe failure: {error}");
    }
}

pub(crate) fn valid_public_url(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 256
        && trimmed.starts_with("https://")
        && trimmed.len() > "https://".len()
        && !trimmed.chars().any(|ch| ch.is_whitespace() || ch.is_control())
}

pub(crate) fn valid_allowed_user(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn validate_config(config: &BridgeConfig) -> Result<(), String> {
    if config.mcp_port == 0 {
        return Err("The local MCP server port is unavailable.".into());
    }
    if config.listen_port == 0 {
        return Err("Enter a valid OAuth bridge port (1–65535).".into());
    }
    if config.pairing_token.len() != 64 || !config.pairing_token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("The local MCP pairing key is invalid.".into());
    }
    if !valid_public_url(&config.public_url) {
        return Err("Enter a valid HTTPS public URL for the OAuth bridge.".into());
    }
    if !valid_allowed_user(&config.allowed_user) {
        return Err("Enter a valid GitHub login for OAuth access.".into());
    }
    let client_id = config.client_id.trim();
    if client_id.is_empty() || client_id.len() > 512 || client_id.chars().any(char::is_control) {
        return Err("Enter the GitHub OAuth client ID.".into());
    }
    if config.client_secret.is_empty()
        || config.client_secret.len() > crate::mcp_credentials::MAX_SECRET_BYTES
        || config.client_secret.chars().any(char::is_control)
    {
        return Err("Enter the GitHub OAuth client secret or save it in Secret Service.".into());
    }
    if config.extra_redirect_uris.len() > MAX_EXTRA_REDIRECTS
        || config.extra_redirect_uris.iter().any(|uri| parse_redirect_uri(uri).as_ref() != Some(uri))
    {
        return Err("An allowed callback address is not valid.".into());
    }
    if !config.oauth_state_dir.is_empty()
        && (config.oauth_state_dir.len() > 1024
            || !Path::new(&config.oauth_state_dir).is_absolute()
            || config.oauth_state_dir.chars().any(char::is_control))
    {
        return Err("The OAuth state directory must be an absolute path.".into());
    }
    Ok(())
}

pub(crate) fn default_venv_python() -> Option<PathBuf> {
    let executable = if cfg!(windows) { "python.exe" } else { "python" };
    let home = std::env::var_os("HOME").filter(|value| !value.is_empty()).map(PathBuf::from)?;
    Some(home.join(".local/opt/axialcad-mcp/.venv/bin").join(executable))
}

pub(crate) fn build_python_command(python_path: &Path, script: &str) -> Command {
    let mut command = Command::new(python_path);
    command.args(["-I", "-c", script]);
    for env_key in [
        "GITHUB_CLIENT_ID",
        "GITHUB_CLIENT_SECRET",
        "FASTMCP_SERVER_AUTH_GITHUB_CLIENT_ID",
        "FASTMCP_SERVER_AUTH_GITHUB_CLIENT_SECRET",
        "CONTROL_PLANE_API_KEY",
        "AXIALCAD_TUNNEL_AUTHORIZATION",
        "AXIALCAD_PAIRING_TOKEN_FILE",
        "OAUTH_CLIENT_ID",
        "OAUTH_CLIENT_SECRET",
        "PYTHONPATH",
        "PYTHONHOME",
        "PYTHONSTARTUP",
        "PYTHONUSERBASE",
    ] {
        command.env_remove(env_key);
    }
    command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    command
}

#[cfg(unix)]
fn current_uid() -> Result<u32, String> {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Uid:")
                && let Some(uid) = rest.split_whitespace().next().and_then(|s| s.parse::<u32>().ok())
            {
                return Ok(uid);
            }
        }
    }
    let output = Command::new("id").arg("-u").output().map_err(|_| "Cannot determine the current user ID.".to_string())?;
    if !output.status.success() {
        return Err("Cannot determine the current user ID.".into());
    }
    String::from_utf8_lossy(&output.stdout).trim().parse::<u32>().map_err(|_| "Cannot parse the current user ID.".into())
}

#[cfg(unix)]
fn check_trusted_dir_or_file(path: &Path, expect_dir: bool, uid: u32, label: &str) -> Result<std::fs::Metadata, String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let meta = std::fs::symlink_metadata(path).map_err(|_| format!("{label} is missing or unreadable: {}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!("{label} must not be a symlink: {}", path.display()));
    }
    if expect_dir && !meta.is_dir() {
        return Err(format!("{label} must be a directory: {}", path.display()));
    }
    if !expect_dir && !meta.is_file() {
        return Err(format!("{label} must be a regular file: {}", path.display()));
    }
    let owner = meta.uid();
    if owner != uid && owner != 0 {
        return Err(format!("{label} has an untrusted owner: {}", path.display()));
    }
    if (meta.permissions().mode() & 0o022) != 0 {
        return Err(format!("{label} must not be writable by group or others: {}", path.display()));
    }
    Ok(meta)
}

#[cfg(unix)]
fn check_venv_site_packages(lib_dir: &Path, uid: u32) -> Result<(), String> {
    if !lib_dir.exists() {
        return Ok(());
    }
    check_trusted_dir_or_file(lib_dir, true, uid, "Virtual environment lib directory")?;
    let entries = std::fs::read_dir(lib_dir).map_err(|_| "Cannot inspect virtual environment packages directory.".to_string())?;
    for entry in entries {
        let entry = entry.map_err(|_| "Cannot read virtual environment packages entry.".to_string())?;
        let path = entry.path();
        if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("python")) {
            let meta = std::fs::symlink_metadata(&path).map_err(|_| "Cannot inspect Python library directory.".to_string())?;
            if meta.is_dir() {
                check_trusted_dir_or_file(&path, true, uid, "Virtual environment Python directory")?;
                let site = path.join("site-packages");
                if site.exists() {
                    check_trusted_dir_or_file(&site, true, uid, "Virtual environment site-packages directory")?;
                }
            }
        }
    }
    Ok(())
}

/// Validates that the `.venv` directory layout, symlink hops, and resolved Python
/// interpreter belong either to the current user or `root` and are never writable
/// by group or others.
pub(crate) fn validate_venv_python(python_path: &Path) -> Result<PathBuf, String> {
    if !python_path.is_absolute() {
        return Err("The OAuth bridge Python path must be absolute.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let uid = current_uid()?;
        let bin_dir = python_path.parent().ok_or("Invalid OAuth bridge Python directory.")?;
        let venv_root = bin_dir.parent().ok_or("Invalid OAuth bridge virtual environment root.")?;
        check_trusted_dir_or_file(venv_root, true, uid, "OAuth bridge virtual environment")?;
        check_trusted_dir_or_file(bin_dir, true, uid, "OAuth bridge bin directory")?;
        check_trusted_dir_or_file(&venv_root.join("pyvenv.cfg"), false, uid, "Virtual environment pyvenv.cfg")?;
        check_venv_site_packages(&venv_root.join("lib"), uid)?;

        let mut cursor = python_path.to_path_buf();
        for _ in 0..MAX_SYMLINK_HOPS {
            let meta = std::fs::symlink_metadata(&cursor).map_err(|_| format!("Python interpreter is missing: {}", cursor.display()))?;
            let owner = meta.uid();
            if owner != uid && owner != 0 {
                return Err(format!("Python interpreter has an untrusted owner: {}", cursor.display()));
            }
            if !meta.file_type().is_symlink() {
                break;
            }
            let target = std::fs::read_link(&cursor).map_err(|_| format!("Cannot resolve Python symlink: {}", cursor.display()))?;
            cursor = if target.is_absolute() { target } else { cursor.parent().unwrap_or_else(|| Path::new("/")).join(target) };
        }

        let canonical = std::fs::canonicalize(python_path).map_err(|_| "Cannot resolve the OAuth bridge Python interpreter.".to_string())?;
        let canonical_parent = canonical.parent().ok_or("Resolved Python interpreter has no parent directory.")?;
        check_trusted_dir_or_file(canonical_parent, true, uid, "System Python directory")?;
        let target_meta = check_trusted_dir_or_file(&canonical, false, uid, "Resolved Python interpreter")?;
        if (target_meta.permissions().mode() & 0o111) == 0 {
            return Err(format!("Resolved Python interpreter is not executable: {}", canonical.display()));
        }
        Ok(python_path.to_path_buf())
    }
    #[cfg(not(unix))]
    {
        let bin_dir = python_path.parent().ok_or("Invalid OAuth bridge Python directory.")?;
        let venv_root = bin_dir.parent().ok_or("Invalid OAuth bridge virtual environment root.")?;
        if !venv_root.join("pyvenv.cfg").is_file() || !python_path.is_file() {
            return Err("The OAuth bridge Python virtual environment is incomplete.".into());
        }
        Ok(python_path.to_path_buf())
    }
}

fn spawn_health_probe(
    instance_id: u64,
    listen_port: u16,
    public_url: String,
    instance_nonce: String,
    cancelled: Arc<AtomicBool>,
    tx: Sender<ProbeOutcome>,
    wake: ControlWake,
) -> bool {
    std::thread::Builder::new()
        .name("cadcraft-mcp-oauth-probe".into())
        .spawn(move || {
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let health = probe_ready(listen_port, &public_url, &instance_nonce);
            if !cancelled.load(Ordering::Acquire) {
                let _ = tx.send(ProbeOutcome { instance_id, health });
                wake();
            }
        })
        .is_ok()
}

pub(crate) fn probe_ready(port: u16, expected_issuer: &str, expected_nonce: &str) -> ProbeHealth {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&address, HEALTH_TIMEOUT) else {
        eprintln!("DBG connect failed");
        return ProbeHealth::NotReady;
    };
    if stream.set_read_timeout(Some(HEALTH_TIMEOUT)).is_err() || stream.set_write_timeout(Some(HEALTH_TIMEOUT)).is_err() {
        eprintln!("DBG set timeout failed");
        return ProbeHealth::NotReady;
    }
    if write!(stream, "GET {WELL_KNOWN_PATH} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n").is_err() {
        eprintln!("DBG write failed");
        return ProbeHealth::NotReady;
    }
    let mut response = Vec::new();
    if std::io::BufReader::new(stream).take(MAX_RESPONSE_BYTES).read_to_end(&mut response).is_err() {
        eprintln!("DBG read failed");
        return ProbeHealth::NotReady;
    }
    let Some(split) = response.windows(4).position(|window| window == b"\r\n\r\n") else {
        eprintln!("DBG no header split");
        return ProbeHealth::NotReady;
    };
    let (raw_head, raw_body) = response.split_at(split);
    let Ok(head) = std::str::from_utf8(raw_head) else {
        return ProbeHealth::NotReady;
    };
    let mut lines = head.lines();
    let Some(status) = lines.next() else {
        return ProbeHealth::NotReady;
    };
    if !(status.starts_with("HTTP/1.1 200 ") || status.starts_with("HTTP/1.0 200 ")) {
        return ProbeHealth::NotReady;
    }
    let header_nonce = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim().eq_ignore_ascii_case(INSTANCE_HEADER).then(|| value.trim())
    });
    if header_nonce != Some(expected_nonce) {
        return ProbeHealth::ForeignProcess;
    }
    let Ok(metadata) = serde_json::from_slice::<Value>(&raw_body[4..]) else {
        return ProbeHealth::NotReady;
    };
    let issuer_matches =
        metadata.get("issuer").and_then(Value::as_str).is_some_and(|issuer| issuer.trim_end_matches('/') == expected_issuer.trim_end_matches('/'));
    if issuer_matches { ProbeHealth::Ready } else { ProbeHealth::NotReady }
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
                entries.push_back("Overlong OAuth bridge diagnostic omitted.".to_string());
            }
        } else {
            let text = String::from_utf8_lossy(&line).trim().to_string();
            if !text.is_empty() {
                let lower = text.to_ascii_lowercase();
                let sensitive = secrets.iter().any(|secret| !secret.is_empty() && text.contains(secret))
                    || [
                        "authorization",
                        "bearer ",
                        "client_secret",
                        "github_client_secret",
                        "access_token",
                        "refresh_token",
                        "pairing_token",
                        "jwt_signing_key",
                        "signing_key",
                        "signing-key",
                    ]
                    .iter()
                    .any(|needle| lower.contains(needle));
                let safe = if sensitive { "Sensitive OAuth bridge diagnostic omitted.".to_string() } else { text.chars().take(512).collect() };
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;

    fn reserve_free_port() -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        port
    }

    fn test_system_python() -> PathBuf {
        // The BSDs install it in /usr/local, at times under its versioned name only.
        let versioned = (9..30).rev().map(|minor| format!("/usr/local/bin/python3.{minor}"));
        ["/usr/bin/python3", "/usr/bin/python", "/bin/python3", "/usr/local/bin/python3"]
            .into_iter()
            .map(String::from)
            .chain(versioned)
            .map(PathBuf::from)
            .find(|p| p.is_file())
            .expect("python3")
    }

    #[cfg(unix)]
    fn make_test_venv(tag: &str) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::{PermissionsExt, symlink};
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!("axialcad-oauth-venv-{tag}-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        let site = root.join("lib/python3.15/site-packages");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&site).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&site, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(root.join("pyvenv.cfg"), format!("home = {}\n", test_system_python().parent().unwrap().display())).unwrap();
        std::fs::set_permissions(root.join("pyvenv.cfg"), std::fs::Permissions::from_mode(0o644)).unwrap();
        let py_link = bin.join("python");
        symlink(test_system_python(), &py_link).unwrap();
        (root, py_link)
    }

    #[cfg(unix)]
    fn wait_pid_dead(pid: u32, timeout: Duration) -> bool {
        let proc_dir = PathBuf::from(format!("/proc/{pid}"));
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if !proc_dir.exists() {
                return true;
            }
            if let Ok(stat) = std::fs::read_to_string(proc_dir.join("stat"))
                && let Some(rparen) = stat.rfind(')')
                && stat[rparen + 2..].starts_with('Z')
            {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[cfg(unix)]
    #[test]
    fn a_pasted_callback_address_or_error_message_is_understood() {
        let claude = "https://claude.ai/api/mcp/auth_callback";
        let error = format!("{{\"error\":\"invalid_request\",\"error_description\":\"Redirect URI '{claude}' does not match allowed patterns.\"}}");
        for ok in [claude, &error, "  https://example.com:8443/cb  ", "http://localhost:3000/callback", "http://127.0.0.1/cb"] {
            assert!(super::parse_redirect_uri(ok).is_some(), "{ok}");
        }
        assert_eq!(super::parse_redirect_uri(&error).as_deref(), Some(claude));
        for bad in [
            "",
            "claude.ai",
            "https://claude.ai",
            "https://claude.ai/",
            "http://example.com/cb",
            "ftp://example.com/cb",
            "javascript:alert(1)",
            "https://*.example.com/cb",
            "https://example.com/*",
            "https://example.com/c?",
            "https://example.com/[a]",
            "https://user@example.com/cb",
            "https://localhost@evil.com/cb",
            "https://example.com/a/../cb",
            "https://example.com/%2E%2E/cb",
            "https://example.com/cb#x",
            "https://example.com/cb\\x",
            "https://example.com/a b",
            "https://example..com/cb",
            "https://example.com:0/cb",
            "Redirect URI 'https://unterminated",
        ] {
            assert_eq!(super::parse_redirect_uri(bad), None, "{bad}");
        }
        assert_eq!(super::parse_redirect_uri(&format!("https://example.com/{}", "a".repeat(600))), None);
    }

    #[test]
    fn the_bridge_accepts_the_callbacks_of_the_supported_web_clients() {
        for callback in [
            "https://chatgpt.com/connector_platform_oauth_redirect",
            "https://www.perplexity.ai/rest/connections/oauth_callback",
            "https://callback.mistral.ai/v1/integrations_auth/oauth2_callback",
            "https://claude.ai/api/mcp/auth_callback",
        ] {
            assert!(super::BRIDGE_SCRIPT.contains(&format!("\"{callback}\",")), "{callback}");
        }
    }

    #[test]
    fn permission_policy_accepts_root_or_user_and_rejects_group_or_other_writable() {
        use std::os::unix::fs::PermissionsExt;

        let (root, py_link) = make_test_venv("perms");
        assert!(validate_venv_python(&py_link).is_ok());

        // Group-writable site-packages must be rejected.
        let site = root.join("lib/python3.15/site-packages");
        std::fs::set_permissions(&site, std::fs::Permissions::from_mode(0o775)).unwrap();
        assert!(validate_venv_python(&py_link).unwrap_err().contains("not be writable"));
        std::fs::set_permissions(&site, std::fs::Permissions::from_mode(0o755)).unwrap();

        // World-writable pyvenv.cfg must be rejected.
        std::fs::set_permissions(root.join("pyvenv.cfg"), std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(validate_venv_python(&py_link).unwrap_err().contains("not be writable"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn stdin_sentinel_kept_alive_and_normal_stop_reaps_child_without_blocking() {
        let (root, py_link) = make_test_venv("stop");
        let port = reserve_free_port();
        let pid_file = root.join("child.pid");

        let synthetic_script = r#"
import http.server, json, os, signal, sys, threading, time
raw = sys.stdin.buffer.readline(16385)
cfg = json.loads(raw.decode("utf-8"))
with open(os.environ["AXIALCAD_TEST_PID_FILE"], "w") as f:
    f.write(str(os.getpid()))
def sentinel():
    while sys.stdin.buffer.read(1) != b"":
        pass
    os._exit(0)
threading.Thread(target=sentinel, daemon=True).start()
class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = json.dumps({"issuer": cfg["public_url"]}).encode("utf-8")
        self.send_response(200)
        self.send_header("x-axialcad-bridge-instance", cfg["instance_nonce"])
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *args):
        pass
srv = http.server.ThreadingHTTPServer(("127.0.0.1", int(cfg["listen_port"])), Handler)
srv.serve_forever()
"#;

        let config = BridgeConfig {
            mcp_port: 17978,
            pairing_token: "a".repeat(64),
            listen_port: port,
            public_url: DEFAULT_PUBLIC_URL.into(),
            allowed_user: DEFAULT_ALLOWED_USER.into(),
            client_id: "synthetic-client-id".into(),
            client_secret: "synthetic-client-secret".into(),
            oauth_state_dir: String::new(),
            adopt_legacy_key: false,
            extra_redirect_uris: Vec::new(),
        };

        let mut bridge = OAuthBridgeProcess::start_with(
            config,
            &py_link,
            synthetic_script,
            Some(("AXIALCAD_TEST_PID_FILE", pid_file.to_str().unwrap())),
            Arc::new(|| {}),
        )
        .unwrap();
        assert!(bridge.has_stdin_sentinel(), "stdin sentinel must stay open after sending JSON");

        // Wait until child writes its pid and binds HTTP server, then verify LocalReady via poll_at.
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !pid_file.is_file() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let child_pid: u32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();

        let t0 = Instant::now();
        let mut ready = false;
        let poll_deadline = Instant::now() + Duration::from_secs(4);
        let mut cursor = t0 + STARTUP_PROBE_INTERVAL;
        while Instant::now() < poll_deadline {
            let res = bridge.poll_at(cursor);
            if res.state == State::LocalReady {
                ready = true;
                break;
            }
            cursor += Duration::from_millis(50);
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(ready, "expected LocalReady from matching instance nonce");

        // Dropping bridge must return immediately without blocking UI thread, close stdin, and reap child.
        let drop_start = Instant::now();
        drop(bridge);
        assert!(drop_start.elapsed() < Duration::from_millis(200), "Drop must never block UI thread");

        // Wait for background reaper to finish; port must be reusable cleanly.
        assert!(wait_pid_dead(child_pid, Duration::from_secs(3)), "child must exit on stdin EOF");
        let rebind_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < rebind_deadline && TcpListener::bind(("127.0.0.1", port)).is_err() {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok(), "bridge port must be released after stop");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn abrupt_parent_death_eof_terminates_child_and_releases_port() {
        let root = std::env::temp_dir().join(format!("axialcad-oauth-parent-death-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let info_file = root.join("grandchild.json");
        let port = reserve_free_port();

        let grandchild_code = r#"
import json, os, socket, sys, threading, time
port = int(sys.argv[1])
sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
sock.bind(("127.0.0.1", port))
sock.listen(4)
def sentinel():
    while sys.stdin.buffer.read(1) != b"":
        pass
    sock.close()
    os._exit(0)
threading.Thread(target=sentinel, daemon=True).start()
sys.stdout.write(json.dumps({"pid": os.getpid()}) + "\n")
sys.stdout.flush()
time.sleep(30)
"#;
        let sim_parent_code = r#"
import json, os, subprocess, sys, time
py, child_code, port, info_file = sys.argv[1:5]
proc = subprocess.Popen([py, "-I", "-c", child_code, port], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
line = proc.stdout.readline().decode("utf-8").strip()
data = json.loads(line)
with open(info_file, "w") as f:
    f.write(json.dumps({"grandchild_pid": data["pid"]}))
# Keep stdin open without closing cleanly; await external SIGKILL on sim_parent.
time.sleep(30)
"#;

        let py = test_system_python();
        let mut sim_parent = Command::new(&py)
            .args(["-I", "-c", sim_parent_code, py.to_str().unwrap(), grandchild_code, &port.to_string(), info_file.to_str().unwrap()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !info_file.is_file() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let info: Value = serde_json::from_str(&std::fs::read_to_string(&info_file).unwrap()).unwrap();
        let grandchild_pid = info["grandchild_pid"].as_u64().unwrap() as u32;
        assert!(TcpListener::bind(("127.0.0.1", port)).is_err(), "grandchild should hold the port while sim_parent lives");

        // Kill simulated parent abruptly (SIGKILL): kernel closes grandchild's stdin pipe -> grandchild exits on EOF.
        sim_parent.kill().unwrap();
        sim_parent.wait().unwrap();

        assert!(wait_pid_dead(grandchild_pid, Duration::from_secs(3)), "grandchild must exit on stdin EOF after SIGKILL of parent");
        let rebind_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < rebind_deadline && TcpListener::bind(("127.0.0.1", port)).is_err() {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok(), "port must be released after grandchild exits");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn child_does_not_inherit_native_listener_socket_and_ignores_oauth_env() {
        let (root, py_link) = make_test_venv("fds-env");

        // Verify Command::env_remove clears sensitive OAuth & FastMCP env keys.
        let cmd = build_python_command(&py_link, "pass");
        let removed: Vec<&str> = cmd.get_envs().filter(|(_, v)| v.is_none()).filter_map(|(k, _)| k.to_str()).collect();
        for expected_removed in [
            "GITHUB_CLIENT_ID",
            "GITHUB_CLIENT_SECRET",
            "FASTMCP_SERVER_AUTH_GITHUB_CLIENT_ID",
            "FASTMCP_SERVER_AUTH_GITHUB_CLIENT_SECRET",
            "AXIALCAD_PAIRING_TOKEN_FILE",
            "PYTHONPATH",
        ] {
            assert!(removed.contains(&expected_removed), "{expected_removed} must be explicitly removed");
        }

        // Start a real NativeGateway on loopback while launching a synthetic bridge child,
        // drop NativeGateway in parent while child still runs, and confirm parent can rebind immediately.
        let dispatch: Arc<dyn Fn(Value) -> Option<Value> + Send + Sync> = Arc::new(|r| Some(json!({"jsonrpc":"2.0","id":r["id"],"result":{}})));
        let gateway = cadcraft_mcp::gateway::NativeGateway::start(0, Arc::clone(&dispatch)).unwrap();
        let native_port = gateway.port();
        let native_token = gateway.token().to_string();
        let bridge_port = reserve_free_port();
        let fds_report = root.join("fds.json");

        let check_script = r#"
import json, os, stat, sys, threading, time
raw = sys.stdin.buffer.readline(16385)
_ = json.loads(raw.decode("utf-8"))
for _fd in [int(x) for x in os.listdir("/proc/self/fd") if x.isdigit()]:
    if _fd >= 3:
        try:
            os.close(_fd)
        except OSError:
            pass
open_socks = []
for _fd in [int(x) for x in os.listdir("/proc/self/fd") if x.isdigit()]:
    if _fd >= 3:
        try:
            if stat.S_ISSOCK(os.fstat(_fd).st_mode):
                open_socks.append(_fd)
        except OSError:
            pass
with open(os.environ["AXIALCAD_TEST_FD_REPORT"], "w") as f:
    f.write(json.dumps({"open_socks": open_socks, "has_gh_secret": "GITHUB_CLIENT_SECRET" in os.environ}))
while sys.stdin.buffer.read(1) != b"":
    pass
"#;

        let config = BridgeConfig {
            mcp_port: native_port,
            pairing_token: native_token,
            listen_port: bridge_port,
            public_url: DEFAULT_PUBLIC_URL.into(),
            allowed_user: DEFAULT_ALLOWED_USER.into(),
            client_id: "synthetic-client-id".into(),
            client_secret: "synthetic-client-secret".into(),
            oauth_state_dir: String::new(),
            adopt_legacy_key: false,
            extra_redirect_uris: Vec::new(),
        };
        let bridge = OAuthBridgeProcess::start_with(
            config,
            &py_link,
            check_script,
            Some(("AXIALCAD_TEST_FD_REPORT", fds_report.to_str().unwrap())),
            Arc::new(|| {}),
        )
        .unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !fds_report.is_file() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let report: Value = serde_json::from_str(&std::fs::read_to_string(&fds_report).unwrap()).unwrap();
        assert_eq!(report["open_socks"], json!([]), "child must have zero inherited sockets open");
        assert_eq!(report["has_gh_secret"], json!(false), "child env must not contain GITHUB_CLIENT_SECRET");

        // Drop NativeGateway while bridge is STILL running: parent must be able to rebind native_port immediately!
        drop(gateway);
        let rebound = cadcraft_mcp::gateway::NativeGateway::start(native_port, dispatch);
        assert!(rebound.is_ok(), "child must never retain parent's native MCP listener FD");
        drop(rebound);
        drop(bridge);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn probe_requires_matching_instance_nonce_and_detects_foreign_process_on_port() {
        let srv = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = srv.local_addr().unwrap().port();
        let srv_handle = std::thread::spawn(move || {
            for idx in 0..3 {
                let (mut stream, _) = srv.accept().unwrap();
                let mut buf = [0u8; 1024];
                let mut request = Vec::new();
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = stream.read(&mut buf).unwrap();
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buf[..read]);
                }
                let body = r#"{"issuer":"https://fedora.tail451a97.ts.net/"}"#;
                let resp = match idx {
                    0 => format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()),
                    1 => format!(
                        "HTTP/1.1 200 OK\r\nX-AxialCAD-Bridge-Instance: wrong-nonce\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    ),
                    _ => format!(
                        "HTTP/1.1 200 OK\r\nX-AxialCAD-Bridge-Instance: expected-nonce\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    ),
                };
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        assert_eq!(probe_ready(port, DEFAULT_PUBLIC_URL, "expected-nonce"), ProbeHealth::ForeignProcess);
        assert_eq!(probe_ready(port, DEFAULT_PUBLIC_URL, "expected-nonce"), ProbeHealth::ForeignProcess);
        assert_eq!(probe_ready(port, DEFAULT_PUBLIC_URL, "expected-nonce"), ProbeHealth::Ready);
        srv_handle.join().unwrap();

        // When PollResult receives ForeignProcess, OAuthBridgeProcess surfaces PortConflict instead of LocalReady.
        let child = Arc::new(Mutex::new(FakeChildState::default()));
        let spawner: ProbeSpawner = Arc::new(|instance_id, _port, _url, _nonce, _cancelled, tx, _wake| {
            let _ = tx.send(ProbeOutcome { instance_id, health: ProbeHealth::ForeignProcess });
            true
        });
        let t0 = Instant::now();
        let mut bridge = OAuthBridgeProcess::with_harness(t0, port, child, Arc::new(|| {}), spawner);
        assert_eq!(bridge.poll_at(t0 + STARTUP_PROBE_INTERVAL).state, State::Starting);
        let conflict = bridge.poll_at(t0 + STARTUP_PROBE_INTERVAL);
        assert!(matches!(conflict.state, State::PortConflict(_)));
    }

    #[test]
    fn backup_next_wake_recovers_disconnected_probe_and_redacts_overlong_or_secret_diagnostics() {
        let child = Arc::new(Mutex::new(FakeChildState::default()));
        let launches = Arc::new(AtomicUsize::new(0));
        let wakes = Arc::new(AtomicUsize::new(0));
        let spawner_launches = Arc::clone(&launches);

        let spawner: ProbeSpawner = Arc::new(move |instance_id, _port, _url, _nonce, _cancelled, tx, _wake| {
            let attempt = spawner_launches.fetch_add(1, Ordering::SeqCst) + 1;
            match attempt {
                1 | 3 => {
                    let _ = tx.send(ProbeOutcome { instance_id, health: ProbeHealth::Ready });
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
        let mut bridge = OAuthBridgeProcess::with_harness(now, DEFAULT_BRIDGE_PORT, child, wake, spawner);
        let initial = bridge.poll_at(now);
        assert_eq!(initial.state, State::Starting);
        now += initial.next_wake.unwrap();

        let launched1 = bridge.poll_at(now);
        assert_eq!(launched1.next_wake, Some(PENDING_PROBE_BACKUP_INTERVAL));
        now += launched1.next_wake.unwrap();

        let ready = bridge.poll_at(now);
        assert_eq!(ready.state, State::LocalReady);
        assert_eq!(ready.next_wake, Some(REVALIDATE_INTERVAL));

        now += ready.next_wake.unwrap();
        let launched2 = bridge.poll_at(now);
        assert_eq!(launched2.next_wake, Some(PENDING_PROBE_BACKUP_INTERVAL));

        now += launched2.next_wake.unwrap();
        let unhealthy = bridge.poll_at(now);
        assert!(matches!(unhealthy.state, State::Unhealthy(_)));
        assert_eq!(unhealthy.next_wake, Some(UNHEALTHY_RECHECK_INTERVAL));

        now += unhealthy.next_wake.unwrap();
        let launched3 = bridge.poll_at(now);
        assert_eq!(launched3.next_wake, Some(PENDING_PROBE_BACKUP_INTERVAL));
        now += launched3.next_wake.unwrap();
        let recovered = bridge.poll_at(now);
        assert_eq!(recovered.state, State::LocalReady);
        assert_eq!(wakes.load(Ordering::SeqCst), 0);

        let pairing = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let secret = "GITHUB_SECRET_MARKER_VALUE";
        let secrets = [secret.to_string(), pairing.to_string(), format!("Bearer {pairing}")];
        let overlong = format!("{}{secret}\n", "x".repeat(MAX_DIAGNOSTIC_LINE_BYTES - 10));
        let input = format!("{overlong}failed auth for {pairing}\nrefreshing jwt_signing_key material\noauth bridge listening\n");
        let sink = Mutex::new(VecDeque::new());
        collect_diagnostics(input.as_bytes(), &sink, &secrets, Arc::new(|| {}));
        let entries: Vec<String> = sink.lock().unwrap().iter().cloned().collect();
        assert_eq!(
            entries,
            vec![
                "Overlong OAuth bridge diagnostic omitted.".to_string(),
                "Sensitive OAuth bridge diagnostic omitted.".to_string(),
                "Sensitive OAuth bridge diagnostic omitted.".to_string(),
                "oauth bridge listening".to_string(),
            ]
        );
    }

    #[test]
    fn validate_config_rejects_relative_or_hostile_oauth_state_dir() {
        let base = || BridgeConfig {
            mcp_port: 17978,
            pairing_token: "a".repeat(64),
            listen_port: 8081,
            public_url: DEFAULT_PUBLIC_URL.into(),
            allowed_user: DEFAULT_ALLOWED_USER.into(),
            client_id: "synthetic-client-id".into(),
            client_secret: "synthetic-client-secret".into(),
            oauth_state_dir: String::new(),
            adopt_legacy_key: false,
            extra_redirect_uris: Vec::new(),
        };
        // Empty (ephemeral) is accepted.
        assert!(validate_config(&base()).is_ok());
        // Absolute path is accepted.
        let mut config = base();
        config.oauth_state_dir = "/tmp/axialcad-oauth-state".into();
        assert!(validate_config(&config).is_ok());
        // Relative paths are rejected (the key file must not depend on the cwd,
        // which changes between versions and worktrees).
        let mut config = base();
        config.oauth_state_dir = "relative/path".into();
        assert!(validate_config(&config).unwrap_err().contains("absolute"));
        let mut config = base();
        config.oauth_state_dir = "./state".into();
        assert!(validate_config(&config).unwrap_err().contains("absolute"));
    }

    #[test]
    fn bridge_script_persists_signing_key_and_adopts_legacy_derivation() {
        // The signing key must be passed explicitly so FastMCP stops deriving it
        // from the upstream secret on every boot.
        assert!(BRIDGE_SCRIPT.contains("jwt_signing_key=_jwt_key"));
        // One-time adoption reprodues the legacy secret-derived key so the existing
        // encrypted client store (and its registrations) keep working.
        assert!(BRIDGE_SCRIPT.contains("salt=\"fastmcp-jwt-signing-key\""));
        assert!(BRIDGE_SCRIPT.contains("adopt_legacy_key"));
        // Persisted privately and atomically: 0600 file, tmp + rename.
        assert!(BRIDGE_SCRIPT.contains("os.chmod(_tmp_key_file, 0o600)"));
        assert!(BRIDGE_SCRIPT.contains("os.replace(_tmp_key_file, _key_file)"));
        assert!(BRIDGE_SCRIPT.contains("\"signing-key\""));
        // Fresh keys are urlsafe-base64 bytes so FastMCP's storage-key derivation
        // (which calls .decode() on the key) never fails.
        assert!(BRIDGE_SCRIPT.contains("base64.urlsafe_b64encode(secrets.token_bytes(32))"));
    }

    #[cfg(unix)]
    #[test]
    fn boot_config_carries_oauth_state_dir_and_adoption_flag() {
        let (root, py_link) = make_test_venv("boot-state");
        let port = reserve_free_port();
        let report_file = root.join("boot.json");
        let synthetic_script = format!(
            r#"
import json, sys
cfg = json.loads(sys.stdin.buffer.readline(16385).decode("utf-8"))
with open({report:?}, "w") as f:
    json.dump({{"oauth_state_dir": cfg.get("oauth_state_dir"), "adopt_legacy_key": cfg.get("adopt_legacy_key")}}, f)
while sys.stdin.buffer.read(1) != b"":
    pass
"#,
            report = report_file.to_str().unwrap()
        );
        let config = BridgeConfig {
            mcp_port: 17978,
            pairing_token: "a".repeat(64),
            listen_port: port,
            public_url: DEFAULT_PUBLIC_URL.into(),
            allowed_user: DEFAULT_ALLOWED_USER.into(),
            client_id: "synthetic-client-id".into(),
            client_secret: "synthetic-client-secret".into(),
            oauth_state_dir: "/tmp/axialcad-oauth-state".into(),
            adopt_legacy_key: true,
            extra_redirect_uris: Vec::new(),
        };
        let bridge = OAuthBridgeProcess::start_with(config, &py_link, &synthetic_script, None, Arc::new(|| {})).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !report_file.is_file() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let report: Value = serde_json::from_str(&std::fs::read_to_string(&report_file).unwrap()).unwrap();
        assert_eq!(report["oauth_state_dir"], json!("/tmp/axialcad-oauth-state"));
        assert_eq!(report["adopt_legacy_key"], json!(true));
        drop(bridge);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
