//! Desktop lifecycle and pairing for the loopback MCP endpoint.
use std::collections::HashSet;
use std::io::{BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cadcraft_mcp::{Backend, Server, gateway::NativeGateway, local_policy};
use cadcraft_ui_egui::control::{ControlRequest, ControlWake};
use cadcraft_ui_egui::{tf, tl};
use serde_json::{Value, json};

use crate::mcp_credentials::{self, Action};

const SETTINGS: &str = "axialcad-native-mcp";
const DEFAULT_PORT: u16 = 7978;
const TOOLS: &[&str] = &["execute", "inspect_drawing", "list_commands", "query_entities", "find_text"];

pub(crate) struct Panel {
    enabled: bool,
    autostart: bool,
    edit: bool,
    port: u16,
    guide: bool,
    remember: bool,
    secret_service: bool,
    profile: String,
    credential_job: Option<(CredentialJob, Receiver<CredentialResult>)>,
    gateway: Option<NativeGateway>,
    permission: Arc<AtomicBool>,
    backend: LocalBackend,
    notice: String,
    check: Option<Receiver<Result<(), String>>>,
}

type CredentialResult = Result<Option<String>, String>;

#[derive(Clone, Copy)]
enum CredentialJob {
    Load,
    Store,
    Clear,
}

impl Panel {
    pub(crate) fn load(storage: Option<&dyn eframe::Storage>, tx: SyncSender<ControlRequest>, wake: ControlWake) -> Self {
        let config: Value = storage.and_then(|s| s.get_string(SETTINGS)).and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default();
        let flag = |name| config.get(name).and_then(Value::as_bool).unwrap_or(false);
        let permission = Arc::new(AtomicBool::new(false));
        let backend = LocalBackend { tx, wake, edit: false, permission: Arc::clone(&permission) };
        let mut panel = Self {
            enabled: flag("enabled"),
            autostart: flag("autostart"),
            edit: flag("edit"),
            port: config.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).unwrap_or(DEFAULT_PORT),
            guide: false,
            remember: flag("remember"),
            secret_service: mcp_credentials::available(),
            profile: crate::config_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            credential_job: None,
            gateway: None,
            permission,
            backend,
            notice: String::new(),
            check: None,
        };
        if panel.enabled && panel.autostart {
            panel.start();
        }
        panel
    }

    pub(crate) fn save(&self, storage: &mut dyn eframe::Storage) {
        storage.set_string(
            SETTINGS,
            json!({"enabled":self.enabled,"autostart":self.autostart,"edit":self.edit,"port":self.port,"remember":self.remember}).to_string(),
        );
    }

    fn start(&mut self) {
        if !self.enabled || self.gateway.as_ref().is_some_and(NativeGateway::is_running) {
            return;
        }
        if self.remember {
            self.credential(CredentialJob::Load, Action::Lookup);
        } else {
            self.bind(None);
        }
    }

    fn bind(&mut self, token: Option<String>) {
        self.stop();
        let permission = Arc::new(AtomicBool::new(true));
        let backend = LocalBackend { edit: self.edit, permission: Arc::clone(&permission), ..self.backend.clone() };
        let operations = Mutex::new(HashSet::new());
        match NativeGateway::start_paired(self.port, token, Arc::new(move |message| dispatch(&backend, &operations, message))) {
            Ok(gateway) => {
                self.permission = permission;
                self.gateway = Some(gateway);
                self.notice.clear();
            }
            Err(error) => {
                self.notice = error;
            }
        }
    }

    pub(crate) fn stop(&mut self) {
        self.permission.store(false, Ordering::Release);
        self.gateway = None;
        self.check = None;
    }

    fn credential(&mut self, kind: CredentialJob, action: Action) {
        if self.credential_job.is_some() {
            return;
        }
        if !self.secret_service || self.profile.is_empty() {
            self.notice = "Secret Service is unavailable. Use a temporary pairing.".into();
            return;
        }
        let profile = self.profile.clone();
        let wake = Arc::clone(&self.backend.wake);
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new().name("cadcraft-mcp-credentials".into()).spawn(move || {
            let _ = tx.send(mcp_credentials::run(action, &profile));
            wake();
        }) {
            Ok(_) => self.credential_job = Some((kind, rx)),
            Err(error) => self.notice = error.to_string(),
        }
    }

    pub(crate) fn poll(&mut self, storage: Option<&mut (dyn eframe::Storage + 'static)>) {
        let Some((kind, rx)) = &self.credential_job else { return };
        let Ok(result) = rx.try_recv() else { return };
        let kind = *kind;
        self.credential_job = None;
        match (kind, result) {
            (CredentialJob::Load, Ok(Some(token))) if self.enabled && self.remember => self.bind(Some(token)),
            (CredentialJob::Store, Ok(_)) => {
                self.remember = true;
                self.notice = "Pairing saved in Secret Service.".into();
            }
            (CredentialJob::Clear, Ok(_)) => {
                self.remember = false;
                self.notice = "Saved pairing removed.".into();
            }
            (_, Err(error)) => self.notice = error,
            _ => {}
        }
        if let Some(storage) = storage {
            self.save(storage);
            storage.flush();
        }
    }

    fn verify(&mut self, ctx: &egui::Context) {
        let Some(gateway) = &self.gateway else { return };
        let port = gateway.port();
        let token = gateway.token().to_string();
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new().name("cadcraft-mcp-check".into()).spawn(move || {
            let _ = tx.send(probe(port, &token));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }) {
            Ok(_) => self.check = Some(rx),
            Err(error) => self.notice = error.to_string(),
        }
    }

    pub(crate) fn show(&mut self, app: &mut cadcraft_ui_egui::CadApp, ctx: &egui::Context, storage: Option<&mut (dyn eframe::Storage + 'static)>) {
        if app.ui.dialog.as_deref() != Some("mcp") {
            return;
        }
        if let Some(result) = self.check.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.check = None;
            self.notice = result.err().unwrap_or_else(|| "El servidor HTTP y la autenticación responden correctamente.".into());
        }
        let before = (self.enabled, self.autostart, self.edit, self.port, self.remember);
        let mut open = true;
        egui::Window::new("MCP").open(&mut open).default_width(430.0).show(ctx, |ui| {
            if ui.checkbox(&mut self.enabled, tl!("Enable local MCP")).changed() && !self.enabled {
                self.stop();
            }
            ui.add_enabled_ui(self.enabled, |ui| {
                ui.checkbox(&mut self.autostart, tl!("Start with axialCAD"));
                let running = self.gateway.as_ref().is_some_and(NativeGateway::is_running);
                ui.horizontal(|ui| {
                    ui.label(tl!("Port"));
                    ui.add_enabled(!running, egui::DragValue::new(&mut self.port).range(0..=u16::MAX));
                    ui.label(tl!("0 = automatic"));
                });
                if ui.checkbox(&mut self.edit, tl!("Allow drawing edits")).changed() && running {
                    self.stop();
                    self.start();
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(!running && self.credential_job.is_none(), egui::Button::new(tl!("Start"))).clicked() {
                        self.start();
                    }
                    if ui.add_enabled(running, egui::Button::new(tl!("Stop"))).clicked() {
                        self.stop();
                    }
                    if ui.add_enabled(running && self.credential_job.is_none(), egui::Button::new(tl!("Restart"))).clicked() {
                        self.stop();
                        self.start();
                    }
                    if ui.add_enabled((running || self.remember) && self.credential_job.is_none(), egui::Button::new(tl!("Revoke pairing"))).clicked() {
                        self.stop();
                        if self.remember {
                            self.remember = false;
                            self.credential(CredentialJob::Clear, Action::Clear);
                        }
                        self.notice = "La clave anterior ya no permite acceder al servidor activo.".into();
                    }
                });
            });
            if let Some(gateway) = &self.gateway {
                let url = format!("http://127.0.0.1:{}/mcp", gateway.port());
                ui.label(if gateway.is_running() { tl!("Local server running") } else { tl!("The server has stopped") });
                ui.label(tf!("Active requests · {count}", count = gateway.active_requests()));
                ui.monospace(&url);
                let mut verify = false;
                ui.horizontal(|ui| {
                    if ui.button(tl!("Copy URL")).clicked() {
                        ctx.copy_text(url);
                    }
                    if ui.button(tl!("Copy pairing key")).clicked() {
                        ctx.copy_text(gateway.token().to_string());
                    }
                    if ui.add_enabled(self.check.is_none(), egui::Button::new(tl!("Test connection"))).clicked() {
                        verify = true;
                    }
                });
                if verify {
                    self.verify(ctx);
                }
            }
            if !self.remember && self.secret_service && self.credential_job.is_none()
                && let Some(gateway) = &self.gateway
                && ui.button(tl!("Save pairing in Secret Service")).clicked()
            {
                self.credential(CredentialJob::Store, Action::Store(gateway.token().to_string()));
            }
            if self.remember {
                ui.label(tl!("Pairing is stored in Secret Service."));
            }
            if !self.notice.is_empty() {
                ui.label(&self.notice);
            }
            ui.collapsing(tl!("Tools and commands"), |ui| {
                ui.label(TOOLS.join(", "));
                for (id, _, _) in local_policy::COMMANDS.iter().filter(|(id, _, _)| local_policy::allowed(self.edit, id)) {
                    ui.monospace(*id);
                }
            });
            if ui.button(if self.guide { tl!("Close setup guide") } else { tl!("Setup guide") }).clicked() {
                self.guide = !self.guide;
            }
            if self.guide {
                ui.label(tl!("MCP lets a compatible client inspect the drawing. Enable editing only for clients you trust."));
                ui.label(tl!("Enable the local server and select Start. In your client, choose Streamable HTTP, paste the URL and set Authorization: Bearer with the copied key."));
                ui.label(tl!("Select Test connection. Revoke pairing stops the server and invalidates the key. To keep the pairing across restarts, save the key in Secret Service when available."));
                ui.label(tl!("Cloud services need an HTTPS endpoint with remote authentication. This server listens on this computer only."));
            }
        });
        if !open {
            app.ui.dialog = None;
        }
        if before != (self.enabled, self.autostart, self.edit, self.port, self.remember)
            && let Some(storage) = storage
        {
            self.save(storage);
            storage.flush();
        }
    }
}

#[derive(Clone)]
struct LocalBackend {
    tx: SyncSender<ControlRequest>,
    wake: ControlWake,
    edit: bool,
    permission: Arc<AtomicBool>,
}

impl Backend for LocalBackend {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if !self.permission.load(Ordering::Acquire) {
            return Err("MCP access revoked".into());
        }
        match method {
            "drawing.inspect" | "engine.commands" => {}
            "engine.execute" => {
                let command = params.get("command").and_then(Value::as_str).ok_or("Missing command")?;
                if !matches!(command, "entities" | "texts") {
                    local_policy::validate(self.edit, command, &params["params"])?;
                }
            }
            _ => return Err("Method is outside the desktop MCP policy".into()),
        }
        let (request, pending) = ControlRequest::new(method, params);
        self.tx.try_send(request.with_permission(Arc::clone(&self.permission))).map_err(|_| "Desktop control queue unavailable")?;
        (self.wake)();
        let reply = pending.wait(Duration::from_secs(60));
        if reply["ok"] != true {
            return Err(format!("{} ({})", reply["error"].as_str().unwrap_or("Control request failed"), reply["state"].as_str().unwrap_or("error")));
        }
        let mut result = reply["result"].clone();
        if method == "engine.commands"
            && let Some(commands) = result.as_array_mut()
        {
            commands.retain(|c| c["id"].as_str().is_some_and(|id| local_policy::allowed(self.edit, id)));
        }
        Ok(result)
    }

    fn has_ui(&self) -> bool {
        false
    }
    fn describe(&self) -> String {
        "Built-in desktop loopback".into()
    }
}

fn dispatch(backend: &LocalBackend, operations: &Mutex<HashSet<String>>, message: Value) -> Option<Value> {
    let invalid = |error| Some(json!({"jsonrpc":"2.0","id": message["id"], "error":{"code":-32602,"message":error}}));
    if message["method"] == "tools/call" {
        let tool = message["params"]["name"].as_str().unwrap_or_default();
        if !TOOLS.contains(&tool) {
            return invalid("Tool is outside the desktop MCP policy");
        }
        if tool == "execute" {
            let args = &message["params"]["arguments"];
            let command = args["command"].as_str().unwrap_or_default();
            if let Err(error) = local_policy::validate(backend.edit, command, &args["params"]) {
                return invalid(error);
            }
            if !local_policy::allowed(false, command) {
                let nonce = args["operationId"].as_str().filter(|value| {
                    (16..=64).contains(&value.len()) && value.bytes().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
                });
                let Some(nonce) = nonce else {
                    return invalid("Writes require a unique operationId (16–64 letters, digits, hyphens or underscores)");
                };
                let Ok(mut seen) = operations.lock() else { return invalid("Operation history unavailable") };
                if seen.len() >= 4096 || !seen.insert(nonce.to_owned()) {
                    return invalid("Operation already submitted or operation history is full");
                }
            }
        }
    }
    let listing = message["method"] == "tools/list";
    let mut reply = Server::new(Box::new(backend.clone())).handle(message)?;
    if listing && let Some(tools) = reply["result"]["tools"].as_array_mut() {
        tools.retain(|tool| tool["name"].as_str().is_some_and(|name| TOOLS.contains(&name)));
        if let Some(execute) = tools.iter_mut().find(|t| t["name"] == "execute") {
            let commands = local_policy::COMMANDS.iter().filter_map(|(id, _, _)| local_policy::allowed(backend.edit, id).then_some(*id));
            execute["description"] = json!("Execute an admitted axialCAD command. Commands that edit the drawing require a unique operationId.");
            execute["inputSchema"]["properties"]["command"]["enum"] = json!(commands.collect::<Vec<_>>());
            execute["inputSchema"]["properties"]["operationId"] = json!({"type":"string","minLength":16,"maxLength":64});
        }
    }
    Some(reply)
}

fn probe(port: u16, token: &str) -> Result<(), String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let timeout = Duration::from_secs(2);
    let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(timeout)).and_then(|()| stream.set_write_timeout(Some(timeout))).map_err(|e| e.to_string())?;
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"inspect_drawing","arguments":{"entities":false}}}"#;
    write!(
        stream,
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .map_err(|e| e.to_string())?;
    let mut response = Vec::new();
    BufReader::new(stream).take(1024 * 1024).read_to_end(&mut response).map_err(|e| e.to_string())?;
    let (_, body) = response.split_at(response.windows(4).position(|w| w == b"\r\n\r\n").ok_or("Respuesta HTTP incompleta.")? + 4);
    let response: Value = serde_json::from_slice(body).map_err(|_| "Respuesta MCP no válida.")?;
    if response["result"].is_object() && response["result"]["isError"] != true {
        Ok(())
    } else {
        Err("El servidor respondió, pero no pudo consultar el dibujo activo.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn execute(command: &str, params: Value) -> Value {
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
            "name":"execute","arguments":{"command":command,"params":params,"operationId":"unique-operation-1"}
        }})
    }

    #[derive(Default)]
    struct Storage(Option<String>);
    impl eframe::Storage for Storage {
        fn get_string(&self, _: &str) -> Option<String> {
            self.0.clone()
        }
        fn set_string(&mut self, _: &str, value: String) {
            self.0 = Some(value);
        }
        fn remove_string(&mut self, _: &str) {
            self.0 = None;
        }
        fn flush(&mut self) {}
    }

    #[test]
    fn disabled_default_and_autostart_releases_port_without_persisting_secret() {
        let (tx, _rx) = mpsc::sync_channel(4);
        let wake: ControlWake = Arc::new(|| {});
        let mut storage = Storage::default();
        assert!(Panel::load(Some(&storage), tx.clone(), Arc::clone(&wake)).gateway.is_none());
        storage.0 = Some(json!({"enabled":true, "autostart":true, "port":0}).to_string());
        let mut panel = Panel::load(Some(&storage), tx.clone(), Arc::clone(&wake));
        let gateway = panel.gateway.as_ref().unwrap();
        let port = gateway.port();
        let token = gateway.token().to_string();
        panel.save(&mut storage);
        assert!(!storage.0.as_ref().unwrap().contains(&token));
        panel.stop();
        assert!(!panel.permission.load(Ordering::Acquire));
        assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_ok());
        let reopened = Panel::load(Some(&storage), tx, wake);
        assert_ne!(reopened.gateway.as_ref().unwrap().token(), token);
    }

    #[test]
    fn local_permissions_and_single_submission() {
        let (tx, rx) = mpsc::sync_channel(4);
        let backend = LocalBackend { tx, wake: Arc::new(|| {}), edit: false, permission: Arc::new(AtomicBool::new(true)) };
        let operations = Mutex::new(HashSet::new());
        let point = execute("point", json!({"at":[0,0]}));
        assert!(dispatch(&backend, &operations, point.clone()).unwrap()["error"].is_object());
        let backend = LocalBackend { edit: true, ..backend };
        for request in [
            execute("open", json!({"path":"some.dxf"})),
            execute("point", json!({"at":[0,0],"path":"some.dxf"})),
            execute("view", json!({"option":"delete","name":"*"})),
        ] {
            assert!(dispatch(&backend, &operations, request).unwrap()["error"].is_object());
        }
        let worker = std::thread::spawn(move || {
            let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(req.begin());
            assert_eq!(req.params["command"], "point");
            req.reply.send(json!({"ok":true,"result":{}})).unwrap();
            assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        });
        assert!(dispatch(&backend, &operations, point.clone()).unwrap()["result"].is_object());
        assert!(dispatch(&backend, &operations, point).unwrap()["error"].is_object());
        worker.join().unwrap();
    }
}
