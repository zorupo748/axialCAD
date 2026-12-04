//! Loopback Streamable HTTP with per-run pairing and in-process requests.
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};

use super::{read_http_request, status_reason, validate_request, write_http_response};

const MAX_CONNECTIONS: usize = 8;
type Dispatch = dyn Fn(Value) -> Option<Value> + Send + Sync;

pub struct NativeGateway {
    port: u16,
    token: Arc<String>,
    active: Arc<AtomicUsize>,
    enabled: Arc<AtomicBool>,
    listener: Option<JoinHandle<()>>,
}

impl NativeGateway {
    pub fn start(port: u16, dispatch: Arc<Dispatch>) -> Result<Self, String> {
        Self::start_paired(port, None, dispatch)
    }

    pub fn start_paired(port: u16, pairing: Option<String>, dispatch: Arc<Dispatch>) -> Result<Self, String> {
        let token = match pairing {
            Some(token) if token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()) => token,
            Some(_) => return Err("Stored MCP credential is invalid".into()),
            None => crate::control_token::random_hex().map_err(|e| e.to_string())?,
        };
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("Cannot listen on 127.0.0.1:{port}: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = Arc::new(token);
        let enabled = Arc::new(AtomicBool::new(true));
        let active = Arc::new(AtomicUsize::new(0));
        let gateway_token = Arc::clone(&token);
        let running = Arc::clone(&enabled);
        let connections = Arc::clone(&active);
        let worker = thread::Builder::new()
            .name("cadcraft-mcp-http".into())
            .spawn(move || {
                while running.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((socket, _)) => {
                            let slot = Slot(Arc::clone(&connections));
                            if connections.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                                continue;
                            }
                            let token = Arc::clone(&gateway_token);
                            let enabled = Arc::clone(&running);
                            let dispatch = Arc::clone(&dispatch);
                            let _ = thread::Builder::new().name("cadcraft-mcp-request".into()).spawn(move || {
                                let _slot = slot;
                                serve(socket, port, &token, &enabled, &*dispatch);
                            });
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => thread::park_timeout(Duration::from_millis(5)),
                        Err(_) => break,
                    }
                }
                running.store(false, Ordering::Release);
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { port, token, active, enabled, listener: Some(worker) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn token(&self) -> &str {
        &self.token
    }
    pub fn active_requests(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }
    pub fn is_running(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }
}

impl Drop for NativeGateway {
    fn drop(&mut self) {
        self.enabled.store(false, Ordering::Release);
        if let Some(worker) = self.listener.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

struct Slot(Arc<AtomicUsize>);
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn serve(mut stream: TcpStream, port: u16, token: &str, enabled: &AtomicBool, dispatch: &Dispatch) {
    if stream.set_write_timeout(Some(Duration::from_secs(3))).is_err() {
        return;
    }
    let request = match read_http_request(&mut stream) {
        Ok(request) => request,
        Err((code, message)) => {
            write_http_response(
                &mut stream,
                code,
                status_reason(code),
                &[("Content-Type", "application/json")],
                json!({"error":message}).to_string().as_bytes(),
            );
            return;
        }
    };
    if !enabled.load(Ordering::Acquire) || !validate_request(&mut stream, &request, port, &[], token) {
        return;
    }
    if request.method != "POST" {
        write_http_response(&mut stream, 405, "Method Not Allowed", &[("Allow", "POST")], b"");
        return;
    }
    let Ok(Value::Object(message)) = serde_json::from_slice::<Value>(&request.body) else {
        write_http_response(&mut stream, 400, "Bad Request", &[], b"");
        return;
    };
    if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        write_http_response(&mut stream, 400, "Bad Request", &[], b"");
        return;
    }
    if !enabled.load(Ordering::Acquire) {
        return;
    }
    match dispatch(Value::Object(message)) {
        Some(reply) => write_http_response(&mut stream, 200, "OK", &[("Content-Type", "application/json")], reply.to_string().as_bytes()),
        None => write_http_response(&mut stream, 202, "Accepted", &[], b""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn request(port: u16, token: &str, host: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        write!(stream, "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}", body.len())
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn checks_auth_releases_port_and_rotates_pairing_on_restart() {
        let dispatch: Arc<Dispatch> = Arc::new(|r| Some(json!({"jsonrpc":"2.0","id":r["id"],"result":{}})));
        let gateway = NativeGateway::start(0, Arc::clone(&dispatch)).unwrap();
        let port = gateway.port();
        let token = gateway.token().to_string();
        assert!(request(port, "bad", "localhost").starts_with("HTTP/1.1 401 "));
        assert!(request(port, &token, "remote.example").starts_with("HTTP/1.1 403 "));
        assert!(request(port, &token, "localhost").starts_with("HTTP/1.1 200 "));
        assert!(NativeGateway::start(port, Arc::clone(&dispatch)).is_err());
        drop(gateway);
        let restarted = NativeGateway::start(port, dispatch).unwrap();
        assert!(request(port, &token, "localhost").starts_with("HTTP/1.1 401 "));
        assert!(request(port, restarted.token(), "localhost").starts_with("HTTP/1.1 200 "));
    }
}
