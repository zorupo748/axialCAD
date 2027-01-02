//! Programmatic control of the running app (agents, tests, MCP).
//!
//! Methods (JSON lines over the host's transport, `{"id", "method", "params"}`):
//! - `engine.execute {command, params}`: run any command with JSON parameters (no dialogs)
//! - `cmdline.input {text}`: type a line at the command line (exactly like a user, incl. prompts)
//! - `cmdline.script {text}`: run a multi-line script (spaces separate inputs, as in .scr files)
//! - `cmdline.key {key}`: Enter / Escape at the command line
//! - `cmdline.state`: current prompt, keywords, history tail
//! - `engine.commands`: every command with menu path, aliases, params and enablement
//! - `drawing.inspect {entities?, limit?}`: drawing summary and entities (verifies agent work)
//! - `ui.inspect`: UI state, canvas rect, view, performance
//! - `ui.elements {label?, role?, focused?}`: observed visible controls and actual egui focus
//! - `ui.menu.list`: the menu tree; `ui.menu.invoke {command}`: like choosing a menu item
//! - `ui.pointer {x, y, space?: "world"|"screen", button?: left|right, action?: click|move}`
//! - `ui.click {x, y, shift?, ctrl?}`, `ui.move {x, y}`: real egui pointer input in screen points
//! - `ui.key {key, cmd?, shift?, alt?}`, `ui.text {text}`: synthetic keyboard input
//! - `ui.set {...UiState fields}`, `ui.resize {width, height}`
//! - `ui.screenshot {path?}`: PNG of the window; `ui.render {path?, width?, height?, fit?}`: headless
//!   render of the drawing (no window needed; fits the drawing unless `fit` is false; replies `pngBase64`)
//! - `app.open {path}`, `app.save {path?}`, `app.quit`
//! - `control.methods`: this list, with params and a description; `ping`: replies `"pong"`

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use cadcraft_engine::Input;
use cadcraft_geom::Vec2;
use serde_json::{Value, json};

use crate::CadApp;

pub type ControlResponse = Value;
pub type ControlWake = Arc<dyn Fn() + Send + Sync>;

/// Why a screenshot has no picture to send.
const NO_FRAME: &str = "no frame was presented (screen locked or window hidden); use ui.render";

/// The reply to a screenshot, answered once: by the frame, or by whoever notices first that none
/// is coming.
#[derive(Clone)]
pub(crate) struct ShotReply(Arc<std::sync::Mutex<Option<Sender<ControlResponse>>>>);

impl ShotReply {
    pub(crate) fn new(reply: Sender<ControlResponse>) -> Self {
        Self(Arc::new(std::sync::Mutex::new(Some(reply))))
    }

    pub(crate) fn send(&self, v: ControlResponse) {
        if let Ok(mut slot) = self.0.lock()
            && let Some(reply) = slot.take()
        {
            let _ = reply.send(v);
        }
    }

    pub(crate) fn refuse(&self) {
        self.send(serde_json::json!({"ok": false, "error": NO_FRAME}));
    }

    pub(crate) fn waiting(&self) -> bool {
        self.0.lock().is_ok_and(|slot| slot.is_some())
    }

    /// Refuse the screenshot from outside the UI thread if its frame never comes: a hidden window
    /// gets no passes in which to notice its own deadline. `painted` counts the passes that draw.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn watch(&self, painted: Arc<std::sync::atomic::AtomicU64>) {
        /// A window that has hardly drawn for this long is not drawing.
        const NO_PASS: Duration = Duration::from_millis(2500);
        /// A hidden window can still draw once, woken by the request; a visible one with a
        /// screenshot queued draws many times.
        const FEW: u64 = 3;
        /// The most a drawing window may take over the shot.
        const LIMIT: Duration = Duration::from_millis(8000);
        let reply = self.clone();
        let before = painted.load(Ordering::Acquire);
        // Without the thread, the UI's own deadline still applies.
        let _ = std::thread::Builder::new().name("screenshot-deadline".into()).spawn(move || {
            std::thread::sleep(NO_PASS);
            if painted.load(Ordering::Acquire).saturating_sub(before) >= FEW {
                std::thread::sleep(LIMIT.saturating_sub(NO_PASS));
            }
            reply.refuse();
        });
    }
}

pub struct ControlRequest {
    pub method: String,
    pub params: Value,
    pub reply: Sender<ControlResponse>,
    state: Arc<AtomicU8>,
    permission: Option<Arc<std::sync::atomic::AtomicBool>>,
    #[cfg(not(target_arch = "wasm32"))]
    queued_at: std::time::Instant,
}

/// [`ControlRequest`] states, shared by the app and the transport waiting for the reply.
const QUEUED: u8 = 0;
const STARTED: u8 = 1;
const CANCELLED: u8 = 2;

impl ControlRequest {
    pub fn new(method: impl Into<String>, params: Value) -> (Self, PendingReply) {
        let (tx, rx) = std::sync::mpsc::channel();
        let state = Arc::new(AtomicU8::new(QUEUED));
        (
            Self {
                method: method.into(),
                params,
                reply: tx,
                state: state.clone(),
                permission: None,
                #[cfg(not(target_arch = "wasm32"))]
                queued_at: std::time::Instant::now(),
            },
            PendingReply { rx, state },
        )
    }

    /// Tie an enqueued request to a revocable transport authorization.
    pub fn with_permission(mut self, permission: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.permission = Some(permission);
        self
    }

    /// Mark the request as started. False when the transport already gave up on it
    /// ([`PendingReply::wait`] timed out): the app must then skip it, since the client was told it
    /// did not run and may send it again.
    pub fn begin(&self) -> bool {
        if self.permission.as_ref().is_some_and(|permission| !permission.load(Ordering::Acquire)) {
            let _ = self.reply.send(json!({"ok": false, "error": "MCP access revoked", "state": "not-run"}));
            return false;
        }
        let started = self.state.compare_exchange(QUEUED, STARTED, Ordering::AcqRel, Ordering::Acquire).is_ok();
        #[cfg(not(target_arch = "wasm32"))]
        log::trace!("control {:?} left queue after {:?} (started: {started})", self.method, self.queued_at.elapsed());
        started
    }
}

/// The transport's side of a [`ControlRequest`]: waits for the reply.
pub struct PendingReply {
    rx: Receiver<ControlResponse>,
    state: Arc<AtomicU8>,
}

impl PendingReply {
    /// The reply, or after `timeout` an error that says whether the request can still have
    /// changed anything:
    /// - `{"ok": false, "error": "timeout", "state": "not-run"}`: the app had not started it, and
    ///   now never will. Sending it again is safe.
    /// - `{"ok": false, "error": "timeout", "state": "may-have-run"}`: the app had started it, so
    ///   it may still finish and change the drawing (its late reply is discarded). Inspect before
    ///   sending it again.
    pub fn wait(self, timeout: Duration) -> ControlResponse {
        self.wait_or_keep(timeout).0
    }

    /// [`PendingReply::wait`], handing the reply's channel back when the request may still
    /// finish, so its outcome can be asked for later with [`PendingReply::late`].
    pub fn wait_or_keep(self, timeout: Duration) -> (ControlResponse, Option<Self>) {
        if let Ok(r) = self.rx.recv_timeout(timeout) {
            return (r, None);
        }
        if self.state.compare_exchange(QUEUED, CANCELLED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            return (json!({"ok": false, "error": "timeout", "state": "not-run"}), None);
        }
        // Started: a reply that arrived just now still counts.
        match self.rx.try_recv() {
            Ok(r) => (r, None),
            Err(_) => (json!({"ok": false, "error": "timeout", "state": "may-have-run"}), Some(self)),
        }
    }

    /// The reply of a request that outlived its wait: `None` while it is still running.
    pub fn late(&self) -> Option<ControlResponse> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(json!({"ok": false, "error": "the application dropped the request"})),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct SolidJob {
    result: Receiver<cadcraft_engine::Result<cadcraft_engine::cmd::solids::SolidCommit>>,
    reply: Option<Sender<ControlResponse>>,
    cancelled: bool,
    /// Stops the calculation itself (its kernel helper is killed).
    cancel: Arc<std::sync::atomic::AtomicBool>,
    started: std::time::Instant,
}

/// Measurements that may run at once, apart from the one boolean.
#[cfg(not(target_arch = "wasm32"))]
const MAX_METRICS_JOBS: usize = 4;

/// A `query.metrics` being calculated. Asking again for the same solid waits for this one.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct MetricsJob {
    recipe: cadcraft_engine::doc::Recipe,
    result: Receiver<cadcraft_engine::Result<cadcraft_engine::cmd::solids::SolidMetrics>>,
    waiting: Vec<(cadcraft_engine::doc::Handle, Sender<ControlResponse>)>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    started: std::time::Instant,
}

#[cfg(not(target_arch = "wasm32"))]
fn start_metrics(app: &mut CadApp, wake: &ControlWake, pending: cadcraft_engine::cmd::solids::PendingMetrics, reply: Sender<ControlResponse>) {
    let cadcraft_engine::cmd::solids::PendingMetrics { handle, recipe } = pending;
    if let Some(job) = app.metrics_jobs.iter_mut().find(|job| job.recipe == recipe) {
        job.waiting.push((handle, reply));
        return;
    }
    if app.metrics_jobs.len() >= MAX_METRICS_JOBS {
        send_solid_reply(app, &reply, Err(format!("busy: {MAX_METRICS_JOBS} measurements are already running")));
        return;
    }
    let (tx, result) = std::sync::mpsc::channel();
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (kernel_cancel, wake, measured) = (Arc::clone(&cancel), Arc::clone(wake), recipe.clone());
    let spawned = std::thread::Builder::new().name("cadcraft-metrics".into()).spawn(move || {
        let work = || cadcraft_engine::brep::kernel::isolated(kernel_cancel, || cadcraft_engine::cmd::solids::calculate_metrics(&measured));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
            .unwrap_or_else(|_| Err(cadcraft_engine::EngineError::Internal("query.metrics".into(), "solid calculation panicked".into())));
        let _ = tx.send(result);
        wake();
    });
    match spawned {
        Ok(_) => app.metrics_jobs.push(MetricsJob { recipe, result, waiting: vec![(handle, reply)], cancel, started: std::time::Instant::now() }),
        Err(error) => send_solid_reply(app, &reply, Err(error.to_string())),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn start_solid(app: &mut CadApp, wake: &ControlWake, req: &ControlRequest) -> bool {
    if !matches!(req.method.as_str(), "engine.execute" | "command") {
        return false;
    }
    let Some(command) = req.params.get("command").and_then(Value::as_str).or_else(|| req.params.get("id").and_then(Value::as_str)) else {
        return false;
    };
    let params = req.params.get("params").unwrap_or(&Value::Null);
    match cadcraft_engine::cmd::solids::pending_metrics(&app.session, command, params) {
        Ok(Some(pending)) => {
            start_metrics(app, wake, pending, req.reply.clone());
            return true;
        }
        Ok(None) => {}
        Err(error) => {
            send_solid_reply(app, &req.reply, Err(error.to_string()));
            return true;
        }
    }
    let work = match cadcraft_engine::cmd::solids::background_work(&app.session, command, params) {
        Ok(Some(work)) => work,
        Ok(None) => return false,
        Err(error) => {
            send_solid_reply(app, &req.reply, Err(error.to_string()));
            return true;
        }
    };
    let reply = req.reply.clone();
    if let Err(error) = spawn_solid(app, Arc::clone(wake), command, work, Some(reply.clone())) {
        send_solid_reply(app, &reply, Err(error));
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_solid(
    app: &mut CadApp,
    wake: ControlWake,
    command: &str,
    work: cadcraft_engine::cmd::solids::SolidWork,
    reply: Option<Sender<ControlResponse>>,
) -> Result<(), String> {
    if app.control_solid.is_some() {
        return Err("busy: a solid calculation is already running".into());
    }
    let (tx, result) = std::sync::mpsc::channel();
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let kernel_cancel = Arc::clone(&cancel);
    let command = command.to_owned();
    std::thread::Builder::new()
        .name("cadcraft-solid".into())
        .spawn(move || {
            let work = || cadcraft_engine::brep::kernel::isolated(kernel_cancel, work);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                .unwrap_or_else(|_| Err(cadcraft_engine::EngineError::Internal(command, "solid calculation panicked".into())));
            let _ = tx.send(result);
            wake();
        })
        .map_err(|error| error.to_string())?;
    app.control_solid = Some(SolidJob { result, reply, cancelled: false, cancel, started: std::time::Instant::now() });
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
impl CadApp {
    pub(crate) fn start_desktop_solid(&mut self, ctx: &egui::Context) {
        let Some(work) = self.session.take_desktop_solid() else { return };
        let ctx = ctx.clone();
        let wake = Arc::new(move || ctx.request_repaint_of(egui::ViewportId::ROOT));
        if let Err(error) = spawn_solid(self, wake, "solid boolean", work, None) {
            self.session.echo(error);
        }
    }

    /// Stop the running calculation and discard whatever it returns.
    pub(crate) fn cancel_solid(&mut self) {
        for mut job in std::mem::take(&mut self.metrics_jobs) {
            job.cancel.store(true, Ordering::Release);
            for (_, reply) in job.waiting.drain(..) {
                send_solid_reply(self, &reply, Err("cancelled in the window".into()));
            }
        }
        let Some(mut job) = self.control_solid.take() else { return };
        if !job.cancelled {
            job.cancelled = true;
            job.cancel.store(true, Ordering::Release);
            self.session.echo("*Cancel*");
            if let Some(reply) = job.reply.take() {
                send_solid_reply(self, &reply, Err("cancelled in the window; the drawing is unchanged".into()));
            }
        }
        self.control_solid = Some(job);
    }

    /// The progress box of a running calculation, with its Cancel button.
    pub(crate) fn show_solid_progress(&mut self, ctx: &egui::Context) {
        let boolean = self.control_solid.as_ref().filter(|job| !job.cancelled).map(|job| job.started);
        let Some(started) = boolean.into_iter().chain(self.metrics_jobs.iter().map(|job| job.started)).min() else { return };
        let seconds = started.elapsed().as_secs();
        // A short calculation needs no box.
        if started.elapsed() < Duration::from_millis(400) {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let mut cancel = false;
        egui::Area::new(egui::Id::new("solid-progress")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_BOTTOM, [0.0, -96.0]).show(
            ctx,
            |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!("{} {seconds} s", crate::i18n::t("Calculating solids…")));
                        cancel = ui.button(crate::i18n::t("Cancel")).clicked();
                    });
                });
            },
        );
        ctx.request_repaint_after(Duration::from_millis(250));
        if cancel {
            self.cancel_solid();
        }
    }

    /// Store and send the measurements that have finished.
    fn finish_metrics(&mut self) {
        for mut job in std::mem::take(&mut self.metrics_jobs) {
            let result = match job.result.try_recv() {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("solid calculation stopped without a result".into()),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.metrics_jobs.push(job);
                    continue;
                }
            };
            // Kept whether or not anyone still waits: the next one to ask gets it at once.
            if let Ok(metrics) = &result {
                cadcraft_engine::cmd::solids::remember_metrics(&mut self.session, job.recipe.clone(), *metrics);
            }
            for (handle, reply) in job.waiting.drain(..) {
                send_solid_reply(self, &reply, result.clone().map(|metrics| metrics.reply(handle)));
            }
        }
    }

    pub(crate) fn finish_solid(&mut self, cancel_desktop: bool) {
        self.finish_metrics();
        if cancel_desktop && self.control_solid.as_ref().is_some_and(|job| job.reply.is_none()) {
            self.cancel_solid();
        }
        let Some(job) = self.control_solid.take() else { return };
        let ready = match job.result.try_recv() {
            Ok(result) => Some(result),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.control_solid = Some(job);
                return;
            }
        };
        if job.cancelled {
            return;
        }
        let result = match ready {
            Some(result) => result.and_then(|commit| commit(&mut self.session)).map_err(|error| error.to_string()),
            None => Err("solid calculation stopped without a result".into()),
        };
        if let Some(reply) = job.reply {
            send_solid_reply(self, &reply, result);
        } else {
            match result {
                Ok(_) => self.session.echo("Solid boolean complete."),
                Err(error) => self.session.echo(error),
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn send_solid_reply(app: &mut CadApp, reply: &Sender<ControlResponse>, result: Result<Value, String>) {
    if let Err(error) = &result {
        app.session.echo(error.clone());
    }
    if let Outcome::Done(value) = wrap(result) {
        let _ = reply.send(value);
    }
}

pub enum Outcome {
    Done(Value),
    Screenshot { path: Option<String> },
}

#[derive(Clone)]
struct Widget {
    id: egui::Id,
    label: String,
    role: &'static str,
    rect: [f32; 4],
    enabled: bool,
    visible: bool,
    selected: Option<bool>,
}

fn widgets_id() -> egui::Id {
    egui::Id::new("cadcraft-observed-widgets")
}

pub(crate) fn begin_frame(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<Vec<Widget>>(widgets_id()));
}

/// Observe a real response. This never assigns focus or changes input routing.
pub(crate) fn record_widget(ui: &egui::Ui, response: &egui::Response, label: &str, role: &'static str, selected: Option<bool>) {
    if !response.rect.is_finite() || !response.rect.is_positive() {
        return;
    }
    let widget = Widget {
        id: response.id,
        label: label.chars().take(512).collect(),
        role,
        rect: [response.rect.left(), response.rect.top(), response.rect.width(), response.rect.height()],
        enabled: response.enabled(),
        visible: ui.is_rect_visible(response.rect),
        selected,
    };
    ui.ctx().data_mut(|data| {
        let widgets = data.get_temp_mut_or_default::<Vec<Widget>>(widgets_id());
        if let Some(previous) = widgets.iter_mut().find(|previous| previous.id == widget.id) {
            *previous = widget;
        } else if widgets.len() < 2048 {
            widgets.push(widget);
        }
    });
}

fn widgets(ctx: &egui::Context) -> Vec<Widget> {
    ctx.data_mut(|data| data.get_temp::<Vec<Widget>>(widgets_id()).unwrap_or_default())
}

fn widget_json(widget: &Widget, focused: Option<egui::Id>) -> Value {
    json!({
        "id": format!("{:016x}", widget.id.value()), "label": widget.label, "role": widget.role,
        "rect": widget.rect, "enabled": widget.enabled, "visible": widget.visible,
        "selected": widget.selected, "focused": focused == Some(widget.id),
    })
}

fn focus_json(ctx: &egui::Context) -> Value {
    let focused = ctx.memory(|memory| memory.focused());
    let observed = widgets(ctx);
    let widget = observed.iter().find(|widget| focused == Some(widget.id));
    json!({
        "id": focused.map(|id| format!("{:016x}", id.value())),
        "label": widget.map(|widget| &widget.label),
        "role": widget.map(|widget| widget.role),
        "keyboardInput": ctx.egui_wants_keyboard_input(),
    })
}

fn elements(ctx: &egui::Context, params: &Value) -> Value {
    let focused = ctx.memory(|memory| memory.focused());
    Value::Array(
        widgets(ctx)
            .iter()
            .filter(|widget| {
                params.get("label").and_then(Value::as_str).is_none_or(|label| widget.label == label)
                    && params.get("role").and_then(Value::as_str).is_none_or(|role| widget.role == role)
                    && params.get("focused").and_then(Value::as_bool).is_none_or(|value| value == (focused == Some(widget.id)))
            })
            .map(|widget| widget_json(widget, focused))
            .collect(),
    )
}

fn ok(v: Value) -> Outcome {
    Outcome::Done(json!({"ok": true, "result": v}))
}
fn err(e: impl std::fmt::Display) -> Outcome {
    Outcome::Done(json!({"ok": false, "error": e.to_string()}))
}
fn wrap(r: Result<Value, String>) -> Outcome {
    match r {
        Ok(v) => ok(v),
        Err(e) => err(e),
    }
}

/// What `control.methods` replies: method, params, description. Keep in step with `handle` and the
/// table in `docs/control-protocol.md` (`tests/it/control_methods.rs` checks the table).
const METHODS: &[(&str, &str, &str)] = &[
    ("cmdline.input", "{text}", "Type a line at the command line exactly like a user (commands, prompts, keywords; empty = Enter)."),
    ("cmdline.script", "{text}", "Run a multi-line script, like a .scr file."),
    ("cmdline.key", "{key: \"enter\"|\"escape\"}", "Press Enter or Escape at the command line."),
    ("cmdline.state", "", "Current prompt, keywords, accepted input kinds and history tail."),
    ("engine.execute", "{command, params}", "Run any command with JSON parameters. Never opens a dialog."),
    ("engine.commands", "", "Every command: id, label, menu path, shortcut, aliases, params doc, enabled."),
    (
        "drawing.inspect",
        "{entities?, offset?, limit?, geometry?, includeMesh?}",
        "Drawing summary and objects (handle, type, layer, color, bbox), paged.",
    ),
    ("ui.inspect", "", "UI state, canvas rect, view, cursor and snap, performance, keyboard focus."),
    (
        "ui.cameraBench",
        "{motion: orbit|pan|zoom, frames?, noFaces?, noEdges?, noSilhouettes?, halfResolution?}",
        "Move the camera one step per frame and time it; the report is in ui.inspect perf.cameraBench.",
    ),
    ("ui.elements", "{label?, role?, focused?}", "Observed visible controls with their egui id, rectangle, state and focus."),
    ("ui.menu.list", "", "The menu tree."),
    ("ui.menu.invoke", "{command}", "Invoke a menu item like a click (interactive)."),
    ("ui.pointer", "{x, y, space?, button?, action?}", "Click or move in the drawing area (world coordinates by default). Right button = Enter."),
    ("ui.click", "{x, y, button?, shift?, ctrl?}", "Real egui click in screen points."),
    ("ui.move", "{x, y}", "Real egui pointer move in screen points."),
    ("ui.drag", "{x, y, to: [x, y], button?}", "Real press, move and release."),
    ("ui.key", "{key, cmd?, shift?, alt?}", "Synthetic key press."),
    ("ui.text", "{text}", "Synthetic text input."),
    ("ui.set", "UiState fields", "Change UI state: palettes, toolbars, command line, theme…"),
    ("ui.resize", "{width, height}", "Resize the window."),
    ("ui.focus", "", "Activate the native window."),
    ("ui.screenshot", "{path?}", "PNG of the window (needs a presented frame)."),
    ("ui.render", "{path?, width?, height?, fit?}", "Headless render of the drawing; replies pngBase64."),
    ("app.open", "{path}", "Open a drawing."),
    ("app.save", "{path?}", "Save the drawing (Save As with a path)."),
    ("app.quit", "", "Quit without the unsaved-changes prompt."),
    ("control.methods", "", "This list."),
    ("ping", "", "Replies \"pong\"."),
];

fn methods_json() -> Value {
    METHODS.iter().map(|(method, params, description)| json!({"method": method, "params": params, "description": description})).collect()
}

pub fn all_commands(app: &CadApp) -> Value {
    let mut v: Vec<Value> = cadcraft_engine::command_specs().iter().map(|c| serde_json::to_value(c.info(&app.session)).unwrap_or_default()).collect();
    for (id, label, menu, sc) in crate::menus::UI_COMMANDS {
        v.push(json!({"id": id, "label": label, "menu": menu, "shortcut": sc, "enabled": true, "ui": true}));
    }
    Value::Array(v)
}

fn menu_json(e: &crate::menus::Entry) -> Value {
    match e {
        crate::menus::Entry::Item { label, id, shortcut, enabled } => {
            json!({"label": label, "command": id, "shortcut": shortcut, "enabled": enabled})
        }
        crate::menus::Entry::Sub { label, children } => json!({"label": label, "children": children.iter().map(menu_json).collect::<Vec<_>>()}),
    }
}

pub fn cmdline_state(app: &CadApp) -> Value {
    let p = app.session.current_prompt();
    json!({
        "prompt": app.session.prompt_text(),
        "running": app.session.running.as_ref().map(|r| r.id.clone()),
        "keywords": p.as_ref().map(|p| p.keywords.clone()).unwrap_or_default(),
        "accept": p.as_ref().map(|p| p.accept),
        "buffer": app.cmd.buffer,
        "history": app.session.log.iter().rev().take(20).rev().cloned().collect::<Vec<_>>(),
        "historyExpanded": app.cmd.expanded,
    })
}

pub fn inspect(app: &CadApp, ctx: &egui::Context) -> Value {
    let r = ctx.content_rect();
    let view = app.session.state().map(|s| s.view()).ok();
    json!({
        "ui": serde_json::to_value(&app.ui).unwrap_or_default(),
        "theme": if app.shown_theme() == egui::Theme::Light { "light" } else { "dark" },
        "animations": app.shows_animations(),
        "focus": focus_json(ctx),
        "canvasRect": app.canvas.rect.map(|c| json!([c.left(), c.top(), c.width(), c.height()])),
        "window": [r.width(), r.height()],
        "view": view.map(|v| json!({"center": [v.center.x, v.center.y], "height": v.height})),
        "cursor": app.canvas.cursor.map(|c| [c.x, c.y]),
        "snap": app.canvas.snap.map(|s| json!({"point": [s.point.x, s.point.y], "mode": s.name})),
        "session": app.session.summary(),
        "kernel": cadcraft_engine::brep::kernel::backend_status(),
        // Which build is open: the version does not change between packages, the commit does.
        "build": {"version": env!("CARGO_PKG_VERSION"), "commit": option_env!("CADCRAFT_BUILD_SHA")},
        "closePrompt": app.close_prompt(),
        "perf": perf_json(app),
    })
}

fn perf_json(app: &CadApp) -> Value {
    let mut perf = app.perf.inspect();
    let (adapter, backend) = app.canvas.adapter.as_ref().map_or((None, None), |(a, b)| (Some(a), Some(b)));
    let now = json!({"frameMs": app.frame_ms, "buildMs": app.canvas.build_ms, "drawMs": app.canvas.draw_ms, "meshMs": app.canvas.mesh_ms, "building": app.canvas.building(), "renderer": if app.canvas.gpu.is_some() { "gpu" } else { "cpu" }, "prims": app.canvas.list.as_ref().map(|l| l.prims.len()),
        "adapter": adapter, "backend": backend,
        "triangles": app.canvas.mesh3d_counts.0, "lines": app.canvas.mesh3d_counts.1, "solids": app.canvas.mesh3d_counts.2,
        "drawnTriangles": app.canvas.mesh3d_drawn.0, "drawnLines": app.canvas.mesh3d_drawn.1,
        "meshRebuilds": app.canvas.mesh3d_rebuilds});
    if let (Some(all), Value::Object(now)) = (perf.as_object_mut(), now) {
        all.extend(now);
    }
    perf
}

fn key_from(name: &str) -> Option<egui::Key> {
    egui::Key::from_name(name).or(match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => Some(egui::Key::Enter),
        "esc" | "escape" => Some(egui::Key::Escape),
        "delete" => Some(egui::Key::Delete),
        "backspace" => Some(egui::Key::Backspace),
        "space" => Some(egui::Key::Space),
        "tab" => Some(egui::Key::Tab),
        _ => None,
    })
}

/// Cap for hostile JSON numbers before they are cast to `egui` `f32` screen coordinates:
/// far below `f32::MAX` (~3.4e38) so the `as f32` cast stays finite, and far beyond any
/// real viewport, so it never rejects a legitimate screen coordinate.
const COORD_CAP: f64 = 1.0e6;

/// Validate a JSON `f64` that is cast to an `egui` `f32` coordinate: it must be finite
/// and within [`COORD_CAP`] (a finite `f64` like `1e300` would otherwise become
/// `f32::INFINITY` in the cast).
fn coord_f32(v: f64) -> Option<f32> {
    (v.is_finite() && v.abs() <= COORD_CAP).then_some(v as f32)
}

/// The `ui.resize` inner size: finite dimensions clamped to the same 16..8192 range as
/// `ui.render`, so hostile dimensions cannot overflow the `as f32` cast.
fn resize_size(w: f64, h: f64) -> Option<egui::Vec2> {
    if !w.is_finite() || !h.is_finite() {
        return None;
    }
    Some(egui::vec2(w.clamp(16.0, 8192.0) as f32, h.clamp(16.0, 8192.0) as f32))
}

pub fn handle(app: &mut CadApp, ctx: &egui::Context, req: &ControlRequest) -> Outcome {
    let p = &req.params;
    let s = |k: &str| p.get(k).and_then(Value::as_str);
    let f = |k: &str| p.get(k).and_then(Value::as_f64);
    match req.method.as_str() {
        "engine.execute" | "command" => {
            let Some(id) = s("command").or(s("id")) else { return err("missing `command`") };
            let params = p.get("params").cloned().unwrap_or(json!({}));
            let params = if params.is_null() { json!({}) } else { params };
            if let Err(error) = app.session.refuse_external_write(id) {
                return err(error);
            }
            // A change now would make the running calculation discard its result.
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(job) = app.control_solid.as_ref().filter(|job| !job.cancelled)
                && app.session.writes(id)
            {
                return err(format!(
                    "busy: a solid calculation has been running for {} s; wait for it or cancel it in the window. Nothing was changed",
                    job.started.elapsed().as_secs()
                ));
            }
            wrap(app.run(id, params))
        }
        "ui.menu.invoke" => {
            let Some(id) = s("command").or(s("id")) else { return err("missing `command`") };
            crate::menus::activate(app, id);
            ok(cmdline_state(app))
        }
        "cmdline.input" => {
            let text = s("text").unwrap_or("");
            let before = app.session.log.len();
            let error = app.cmdline(text);
            let out: Vec<String> = app.session.log.iter().skip(before).cloned().collect();
            let mut st = cmdline_state(app);
            if let Some(o) = st.as_object_mut() {
                o.insert("output".into(), json!(out));
                if let Some(e) = error {
                    o.insert("error".into(), json!(e));
                }
            }
            ok(st)
        }
        "cmdline.script" => {
            let before = app.session.log.len();
            let r = app.session.script(s("text").unwrap_or("")).map_err(|e| e.to_string());
            let out: Vec<String> = app.session.log.iter().skip(before).cloned().collect();
            match r {
                Ok(()) => ok(json!({"output": out, "state": cmdline_state(app)})),
                Err(e) => err(e),
            }
        }
        "cmdline.key" => {
            let before = app.session.log.len();
            let error = match s("key").unwrap_or("enter").to_ascii_lowercase().as_str() {
                "escape" | "esc" => {
                    app.session.cancel();
                    None
                }
                // As pressing Enter in the command line: a refused Enter is echoed to the history.
                _ => app.session.input(Input::Enter).err().map(|e| e.to_string()),
            };
            if let Some(e) = &error {
                app.session.echo(e.clone());
            }
            let out: Vec<String> = app.session.log.iter().skip(before).cloned().collect();
            let mut st = cmdline_state(app);
            if let Some(o) = st.as_object_mut() {
                o.insert("output".into(), json!(out));
                if let Some(e) = error {
                    o.insert("error".into(), json!(e));
                }
            }
            ok(st)
        }
        "cmdline.state" => ok(cmdline_state(app)),
        "engine.commands" => ok(all_commands(app)),
        "drawing.inspect" | "document.inspect" => wrap(app.session.execute("drawing.inspect", p).map_err(|e| e.to_string())),
        "ui.inspect" => ok(inspect(app, ctx)),
        "ui.cameraBench" => {
            let Some(motion) = s("motion").and_then(crate::perf::Motion::parse) else { return err("motion must be orbit, pan or zoom") };
            let frames = f("frames").unwrap_or(360.0).clamp(2.0, 3600.0) as u32;
            let off = |key: &str| p.get(key).and_then(Value::as_bool).unwrap_or(false);
            let debug = crate::gpu::PassDebug {
                no_faces: off("noFaces"),
                no_edges: off("noEdges"),
                no_silhouettes: off("noSilhouettes"),
                half_resolution: off("halfResolution"),
            };
            app.perf.start(motion, frames, &app.session, app.canvas.mesh3d_rebuilds, debug);
            ctx.request_repaint();
            ok(Value::Null)
        }
        "ui.elements" => ok(elements(ctx, p)),
        "ui.focus" => {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ok(Value::Null)
        }
        "ui.menu.list" => ok(Value::Array(
            crate::menus::tree(app).iter().map(|(m, es)| json!({"label": m, "children": es.iter().map(menu_json).collect::<Vec<_>>()})).collect(),
        )),
        "ui.pointer" => {
            let (Some(x), Some(y)) = (f("x"), f("y")) else { return err("missing x/y") };
            let world = s("space").unwrap_or("world") == "world";
            if !x.is_finite() || !y.is_finite() {
                return err("x/y must be finite");
            }
            // Screen coordinates are cast to `f32` for the egui events below; guard the
            // cast against hostile finite `f64` values (e.g. `1e300` -> `f32::INFINITY`).
            // World coordinates stay `f64` end to end, so they only need the finiteness check.
            let screen_pos = if world {
                None
            } else {
                match (coord_f32(x), coord_f32(y)) {
                    (Some(sx), Some(sy)) => Some(egui::pos2(sx, sy)),
                    _ => return err("x/y out of range"),
                }
            };
            let action = s("action").unwrap_or("click");
            let is_auto_oblique_line = app.session.running.as_ref().is_some_and(|r| r.id == "line")
                && !app.session.drawing_plane_is_manual()
                && !app.session.drawing_plane_offset_is_manual()
                && app.session.camera().principal_drawing_plane().is_none();
            let plane = if is_auto_oblique_line { cadcraft_geom::DrawingPlane::XY } else { app.session.drawing_plane() };
            let wp3 = if world {
                cadcraft_geom::Vec3::new(x, y, f("z").unwrap_or(0.0))
            } else {
                let Some(xf) = app.canvas.xf else { return err("canvas transform is unavailable") };
                let offset = if is_auto_oblique_line {
                    0.0
                } else {
                    app.session
                        .current_prompt()
                        .and_then(|p| p.base3)
                        .map(|base| app.session.drawing_plane_offset_for(Some(base)))
                        .unwrap_or_else(|| app.session.drawing_plane_offset_for(None))
                };
                let Some(sp) = screen_pos else { return err("x/y out of range") };
                let Some(point) = xf.to_world3_with_offset(sp, plane, offset) else {
                    return err("pointer ray is parallel to the active drawing plane");
                };
                point
            };
            let wp = wp3.xy();
            let cursor = if app.session.running.as_ref().is_some_and(|r| r.id == "line") { plane.coordinates(wp3) } else { wp };
            app.session.cursor = cursor;
            app.session.cursor3 = wp3;
            app.session.cursor_deferred = None;
            app.canvas.cursor = Some(cursor);
            app.canvas.cursor3 = Some(wp3);
            if action == "move" {
                // In screen space `xf` was already checked above; in world space the
                // engine's projection can still overflow to infinity, so only finite
                // points move the synthetic cursor.
                let sp =
                    if world { app.canvas.xf.map(|xf| xf.to_screen3(wp3)).filter(|sp| sp.x.is_finite() && sp.y.is_finite()) } else { screen_pos };
                if let Some(sp) = sp {
                    app.synthetic.push(egui::Event::PointerMoved(sp));
                }
                return ok(json!({"world": [wp3.x, wp3.y, wp3.z]}));
            }
            let r = match s("button").unwrap_or("left") {
                "right" => app.session.input(Input::Enter),
                _ if app.session.prompting() => app.session.input(Input::Point3(wp3)),
                _ => app.session.idle_click(wp, p.get("shift").and_then(Value::as_bool).unwrap_or(false)),
            };
            match r {
                Ok(()) => ok(json!({"world": [wp3.x, wp3.y, wp3.z], "state": cmdline_state(app)})),
                Err(e) => err(e),
            }
        }
        "ui.move" | "ui.click" => {
            let (Some(x), Some(y)) = (f("x"), f("y")) else { return err("missing x/y") };
            // Hostile-input guard: the coordinates are cast to `f32` below, and a finite
            // `f64` like `1e300` would overflow the cast to `f32::INFINITY`.
            let (Some(sx), Some(sy)) = (coord_f32(x), coord_f32(y)) else { return err("x/y out of range") };
            let pos = egui::pos2(sx, sy);
            app.synthetic.push(egui::Event::PointerMoved(pos));
            if req.method == "ui.click" {
                let button = match s("button") {
                    Some("right") => egui::PointerButton::Secondary,
                    Some("middle") => egui::PointerButton::Middle,
                    _ => egui::PointerButton::Primary,
                };
                let b = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);
                let modifiers = egui::Modifiers { shift: b("shift"), ctrl: b("ctrl"), ..Default::default() };
                app.synthetic.push(egui::Event::PointerButton { pos, button, pressed: true, modifiers });
                app.synthetic.push(egui::Event::PointerButton { pos, button, pressed: false, modifiers });
                if modifiers.any() {
                    app.synthetic.push(egui::Event::PointerMoved(pos));
                }
            }
            ok(Value::Null)
        }
        // Press at (x, y), move in steps to `to`, release there: a real drag through egui.
        "ui.drag" => {
            let (Some(x), Some(y)) = (f("x"), f("y")) else { return err("missing x/y") };
            let to = p.get("to").and_then(Value::as_array);
            let (Some(tx), Some(ty)) = (to.and_then(|a| a.first()).and_then(Value::as_f64), to.and_then(|a| a.get(1)).and_then(Value::as_f64)) else {
                return err("missing to: [x, y]");
            };
            let button = match s("button") {
                Some("right") => egui::PointerButton::Secondary,
                Some("middle") => egui::PointerButton::Middle,
                _ => egui::PointerButton::Primary,
            };
            let modifiers = egui::Modifiers::default();
            // Hostile-input guard: same `f64` -> `f32` overflow risk as `ui.click`.
            let (Some(sx), Some(sy)) = (coord_f32(x), coord_f32(y)) else { return err("x/y out of range") };
            let (Some(stx), Some(sty)) = (coord_f32(tx), coord_f32(ty)) else { return err("to: [x, y] out of range") };
            let from = egui::pos2(sx, sy);
            let to = egui::pos2(stx, sty);
            app.synthetic.push(egui::Event::PointerMoved(from));
            app.synthetic.push(egui::Event::PointerButton { pos: from, button, pressed: true, modifiers });
            for i in 1..=8 {
                app.synthetic.push(egui::Event::PointerMoved(from + (to - from) * (i as f32 / 8.0)));
            }
            app.synthetic.push(egui::Event::PointerButton { pos: to, button, pressed: false, modifiers });
            ok(Value::Null)
        }
        "ui.key" => {
            let Some(key) = s("key").and_then(key_from) else { return err("unknown key") };
            let b = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);
            let modifiers = egui::Modifiers {
                alt: b("alt"),
                shift: b("shift"),
                command: b("cmd"),
                mac_cmd: b("cmd") && cfg!(target_os = "macos"),
                ctrl: b("ctrl") || (b("cmd") && !cfg!(target_os = "macos")),
            };
            app.synthetic.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
            app.synthetic.push(egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers });
            ok(Value::Null)
        }
        "ui.text" => {
            app.synthetic.push(egui::Event::Text(s("text").unwrap_or("").to_string()));
            ok(Value::Null)
        }
        "ui.set" => {
            let mut cur = serde_json::to_value(&app.ui).unwrap_or(json!({}));
            if let (Some(o), Some(src)) = (cur.as_object_mut(), p.as_object()) {
                for (k, v) in src {
                    o.insert(k.clone(), v.clone());
                }
            }
            match serde_json::from_value::<crate::UiState>(cur) {
                Ok(u) => {
                    if let Err(error) = u.docking.validate() {
                        return err(error);
                    }
                    app.ui = u;
                    ok(serde_json::to_value(&app.ui).unwrap_or_default())
                }
                Err(e) => err(e),
            }
        }
        "ui.resize" => {
            let (Some(w), Some(h)) = (f("width"), f("height")) else { return err("missing width/height") };
            // Like `ui.render`: finite dimensions clamped to 16..8192, so hostile values
            // (e.g. `1e300`, which would overflow the `as f32` cast to infinity) cannot
            // reach the viewport command.
            let Some(size) = resize_size(w, h) else { return err("width/height must be finite") };
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            ok(Value::Null)
        }
        "ui.screenshot" => Outcome::Screenshot { path: s("path").map(str::to_string) },
        "ui.render" => {
            let w = f("width").unwrap_or(1600.0).clamp(16.0, 8192.0) as u32;
            let h = f("height").unwrap_or(1000.0).clamp(16.0, 8192.0) as u32;
            let Ok(st) = app.session.state() else { return err("no drawing") };
            // `window`: just that area, at the size given or matching its shape.
            let window = render_window(p);
            let fit = p.get("fit").and_then(Value::as_bool).unwrap_or(true);
            // Drawings with solids get a render of the real tessellated geometry (BUG-007):
            // from the camera when fitted to everything, from above when a window of the
            // drawing or the current plan view was asked for (their flat pipeline draws only
            // boxes).
            let camera = app.session.camera();
            let framed = window.is_some() || !fit;
            let spatial = crate::render3d::has_solids(&st.doc)
                && (!framed || (matches!(st.space, cadcraft_doc::Space::Model) && (window.is_some() || camera.is_plan())));
            let opts = cadcraft_render::Options {
                view: window,
                transparency: app.session.settings.transparency_display,
                skip_solids: spatial,
                ..Default::default()
            };
            let list = cadcraft_render::build(&st.doc, &st.space, &opts);
            let v = st.view();
            let view = match &window {
                Some(win) => cadcraft_render::raster::View::of_window(win, f("width").map(|x| x as u32), f("height").map(|x| x as u32)),
                None => render_view(&list.bounds, v.center, v.height, fit, w, h),
            };
            let (w, h) = (view.width, view.height);
            let png = if spatial {
                let camera = if framed { cadcraft_geom::OrbitCamera::plan(cadcraft_geom::Vec3::ZERO, 1.0) } else { camera };
                let mode = crate::canvas::visual_3d_mode(&app.session.settings.vscurrent);
                crate::render3d::render_spatial(&st.doc, &list, &camera, mode, w, h, framed.then_some(view)).and_then(|pm| pm.encode_png().ok())
            } else {
                cadcraft_render::raster::render_png(&list, &view, &cadcraft_render::raster::RasterOptions::default())
            };
            let Some(png) = png else { return err("render failed") };
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(path) = s("path") {
                if let Err(e) = std::fs::write(path, &png) {
                    return err(e);
                }
                return ok(render_reply(&png, w, h, Some(path)));
            }
            ok(render_reply(&png, w, h, None))
        }
        "app.open" => {
            let Some(path) = s("path") else { return err("missing path") };
            wrap(app.run("open", json!({"path": path})))
        }
        "app.save" => wrap(app.run(if s("path").is_some() { "saveas" } else { "qsave" }, p.clone())),
        "app.quit" => {
            // Programmatic calls never open dialogs: quit without the unsaved-changes prompt.
            app.quit_confirmed = true;
            app.quit_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ok(Value::Null)
        }
        "control.methods" => ok(methods_json()),
        "ping" => ok(json!("pong")),
        other => err(format!("unknown method `{other}`; `control.methods` lists them (docs/control-protocol.md)")),
    }
}

/// The `window` of a `ui.render` request: two finite corners [[x0, y0], [x1, y1]] around an area
/// (`None` when absent or unusable).
pub fn render_window(p: &Value) -> Option<cadcraft_geom::Bounds2> {
    let a = p.get("window")?.as_array().filter(|a| a.len() == 2)?;
    let pt = |v: &Value| -> Option<cadcraft_geom::Vec2> {
        let c = v.as_array().filter(|c| c.len() == 2)?;
        let (x, y) = (c[0].as_f64()?, c[1].as_f64()?);
        (x.is_finite() && y.is_finite()).then(|| cadcraft_geom::Vec2::new(x, y))
    };
    let b = cadcraft_geom::Bounds2::new(pt(&a[0])?, pt(&a[1])?);
    (b.width() > 0.0 && b.height() > 0.0).then_some(b)
}

/// The raster view for `ui.render`: fitted to the drawing's bounds, or the current screen view.
fn render_view(bounds: &cadcraft_geom::Bounds2, center: Vec2, height: f64, fit: bool, w: u32, h: u32) -> cadcraft_render::raster::View {
    if fit {
        cadcraft_render::raster::View::fit(bounds, w, h, 0.05)
    } else {
        cadcraft_render::raster::View { center, scale: f64::from(h) / height.max(1e-12), width: w, height: h }
    }
}

/// The `ui.render` reply, matching the headless backend (`pngBase64`, `width`, `height`), plus `bytes` and `path`.
fn render_reply(png: &[u8], w: u32, h: u32, path: Option<&str>) -> Value {
    let mut v = json!({"pngBase64": cadcraft_engine::cmd::file::base64_encode(png), "width": w, "height": h, "bytes": png.len()});
    if let (Some(path), Some(o)) = (path, v.as_object_mut()) {
        o.insert("path".to_string(), json!(path));
    }
    v
}

/// Save a screenshot PNG.
pub fn save_screenshot(image: &egui::ColorImage, path: Option<&str>) -> Value {
    let [w, h] = image.size;
    let mut buf = Vec::with_capacity(w * h * 4);
    for c in &image.pixels {
        buf.extend_from_slice(&c.to_array());
    }
    let Some(img) = image::RgbaImage::from_raw(w as u32, h as u32, buf) else { return json!({"ok": false, "error": "bad image"}) };
    let mut png_bytes = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut png_bytes);
    if let Err(e) = img.write_to(&mut cursor, image::ImageFormat::Png) {
        return json!({"ok": false, "error": e.to_string()});
    }
    let b64 = cadcraft_engine::cmd::file::base64_encode(&png_bytes);
    if let Some(path) = path {
        match std::fs::write(path, &png_bytes) {
            Ok(()) => json!({"ok": true, "result": {"path": path, "width": w, "height": h, "pngBase64": b64}}),
            Err(e) => json!({"ok": false, "error": e.to_string()}),
        }
    } else {
        json!({"ok": true, "result": {"width": w, "height": h, "pngBase64": b64}})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn cancelled_desktop_job_keeps_worker_slot_and_discards_late_result() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let (send, result) = std::sync::mpsc::channel();
        app.control_solid = Some(SolidJob { result, reply: None, cancelled: false, cancel: Default::default(), started: std::time::Instant::now() });

        app.finish_solid(true);
        assert!(app.control_solid.as_ref().is_some_and(|job| job.cancelled));
        assert!(send.send(Ok(Box::new(|_| panic!("a cancelled result must not apply")))).is_ok());
        app.finish_solid(false);
        assert!(app.control_solid.is_none());
        assert_eq!(app.session.doc().unwrap().entity_count(), 0);
    }

    /// A plate and `holes` cylinders through it; the handles of both.
    #[cfg(not(target_arch = "wasm32"))]
    fn drilled_plate(app: &mut CadApp, holes: usize) -> (Value, Vec<Value>) {
        let plate = app.run("solid.box", json!({"origin": [0, 0, 0], "size": [800, 400, 20]})).unwrap()["handle"].clone();
        let tools = (0..holes)
            .map(|i| {
                let center = [20 + 40 * (i % 20), 40 + 80 * (i / 20)];
                let params = json!({"center": [center[0], center[1], -10], "radius": 12, "height": 40});
                app.run("solid.cylinder", params).unwrap()["handle"].clone()
            })
            .collect();
        (plate, tools)
    }

    /// `subtract {from, remove}` froze the window: it ran on the UI thread, tool by tool.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_large_subtract_runs_in_the_background_and_reads_still_answer() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let ctx = egui::Context::default();
        let wake: ControlWake = Arc::new(|| {});
        let (plate, tools) = drilled_plate(&mut app, 60);
        let (req, pending) = ControlRequest::new("engine.execute", json!({"command": "subtract", "params": {"from": [plate], "remove": tools}}));
        assert!(req.begin());
        assert!(start_solid(&mut app, &wake, &req), "subtract is background work");
        assert!(app.control_solid.is_some());

        let asked = std::time::Instant::now();
        let (inspect, _p) = ControlRequest::new("ui.inspect", json!({}));
        assert!(matches!(handle(&mut app, &ctx, &inspect), Outcome::Done(v) if v["ok"] == true));
        assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
        let (write, _p) = ControlRequest::new("engine.execute", json!({"command": "circle", "params": {"center": [0, 0], "radius": 1}}));
        assert!(matches!(handle(&mut app, &ctx, &write), Outcome::Done(v) if v["error"].as_str().is_some_and(|e| e.starts_with("busy"))));

        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while app.control_solid.is_some() && std::time::Instant::now() < deadline {
            app.finish_solid(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        let reply = pending.wait(Duration::from_secs(1));
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(app.session.doc().unwrap().entity_count(), 1);
        app.run("undo", json!({"count": 1})).unwrap();
        assert_eq!(app.session.doc().unwrap().entity_count(), 61, "one undo step");
    }

    /// A hidden window gets no more UI passes after the request: the screenshot must still be
    /// answered, and soon.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_screenshot_without_frames_is_refused_quickly() {
        let (tx, rx) = std::sync::mpsc::channel();
        let wake: ControlWake = Arc::new(|| {});
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default()).with_control(rx, wake);
        let (req, pending) = ControlRequest::new("ui.screenshot", json!({}));
        tx.send(req).unwrap();
        app.drain_control(&egui::Context::default());
        let reply = pending.wait(Duration::from_secs(5));
        assert!(reply["error"].as_str().is_some_and(|e| e.contains("no frame was presented")), "{reply}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn one_stray_pass_does_not_hold_a_screenshot() {
        let (tx, rx) = std::sync::mpsc::channel();
        let painted = Arc::new(std::sync::atomic::AtomicU64::new(0));
        ShotReply::new(tx).watch(painted.clone());
        painted.fetch_add(1, Ordering::AcqRel);
        let reply = rx.recv_timeout(Duration::from_secs(5)).expect("refused without waiting for the long limit");
        assert_eq!(reply["ok"], false);
    }

    /// `ui.render` of a window shows the solids in it, not their bounding boxes.
    #[test]
    fn a_windowed_render_shades_the_solids() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        app.run("solid.box", json!({"origin": [0, 0, 0], "size": [40, 40, 5]})).unwrap();
        let path = std::env::temp_dir().join(format!("axialcad-window-render-{}.png", std::process::id()));
        for params in [json!({"window": [[0, 0], [40, 40]], "width": 100}), json!({"fit": false, "width": 100, "height": 100})] {
            let mut params = params;
            params["path"] = json!(path);
            if params["fit"] == false {
                app.run("zoom", json!({"mode": "window", "p1": [0, 0], "p2": [40, 40]})).unwrap();
            }
            let (req, _pending) = ControlRequest::new("ui.render", params.clone());
            let Outcome::Done(reply) = handle(&mut app, &egui::Context::default(), &req) else { panic!("no reply") };
            assert_eq!(reply["ok"], true, "{reply}");
            let pixmap = tiny_skia::Pixmap::decode_png(&std::fs::read(&path).unwrap()).unwrap();
            // Well inside the top face, away from every edge.
            let p = pixmap.pixel(pixmap.width() / 3, pixmap.height() / 2).unwrap();
            assert_ne!((p.red(), p.green(), p.blue()), (33, 40, 48), "{params}: background inside the box");
        }
        let _ = std::fs::remove_file(path);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn cancelling_a_calculation_answers_and_leaves_the_drawing_alone() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let wake: ControlWake = Arc::new(|| {});
        let (plate, tools) = drilled_plate(&mut app, 200);
        let (req, pending) = ControlRequest::new("engine.execute", json!({"command": "subtract", "params": {"from": [plate], "remove": tools}}));
        assert!(req.begin());
        assert!(start_solid(&mut app, &wake, &req));
        app.cancel_solid();
        let reply = pending.wait(Duration::from_secs(1));
        assert!(reply["error"].as_str().is_some_and(|e| e.contains("cancelled")), "{reply}");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while app.control_solid.is_some() && std::time::Instant::now() < deadline {
            app.finish_solid(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.control_solid.is_none(), "the helper was stopped");
        assert_eq!(app.session.doc().unwrap().entity_count(), 201);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn measurements_run_apart_are_shared_and_kept() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let wake: ControlWake = Arc::new(|| {});
        // Two compound solids whose measurements are not at hand: moving changes their recipes.
        let solids: Vec<Value> = [0, 200]
            .map(|x| {
                let a = app.run("solid.box", json!({"origin": [x, 0, 0], "size": [20, 6, 6]})).unwrap()["handle"].clone();
                let b = app.run("solid.box", json!({"origin": [x + 6, -6, 0], "size": [6, 20, 6]})).unwrap()["handle"].clone();
                let joined = app.run("union", json!({"handles": [a, b]})).unwrap()["handle"].clone();
                app.run("solid.translate", json!({"handle": joined, "delta": [0, 50, 0]})).unwrap();
                joined
            })
            .to_vec();
        let ask = |app: &mut CadApp, solid: &Value| {
            let (req, pending) = ControlRequest::new("engine.execute", json!({"command": "query.metrics", "params": {"handle": solid}}));
            assert!(req.begin());
            assert!(start_solid(app, &wake, &req));
            pending
        };
        let first = ask(&mut app, &solids[0]);
        let again = ask(&mut app, &solids[0]);
        let other = ask(&mut app, &solids[1]);
        assert_eq!(app.metrics_jobs.len(), 2, "the repeated question waits for the first");
        assert!(app.control_solid.is_none(), "measuring does not make writes busy");
        app.run("circle", json!({"center": [0, 0], "radius": 1})).unwrap();
        // Nobody waits for this one any more; it is kept all the same.
        drop(other);

        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !app.metrics_jobs.is_empty() && std::time::Instant::now() < deadline {
            app.finish_solid(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        for pending in [first, again] {
            let reply = pending.wait(Duration::from_secs(1));
            assert!((reply["result"]["volume"].as_f64().unwrap() - (1440.0 - 216.0)).abs() < 1e-6, "{reply}");
        }
        for solid in &solids {
            let params = json!({"handle": solid});
            assert!(cadcraft_engine::cmd::solids::pending_metrics(&app.session, "query.metrics", &params).unwrap().is_none());
        }
    }

    #[test]
    fn render_view_fit_finds_offscreen_drawing() {
        let far = cadcraft_geom::Bounds2::new(Vec2::new(9000.0, 9000.0), Vec2::new(9100.0, 9050.0));
        let fitted = render_view(&far, Vec2::ZERO, 100.0, true, 800, 500);
        assert_eq!(fitted.center, far.center());
        let kept = render_view(&far, Vec2::ZERO, 100.0, false, 800, 500);
        assert_eq!(kept.center, Vec2::ZERO);
        assert!((kept.scale - 5.0).abs() < 1e-9);
    }

    #[test]
    fn timed_out_request_that_never_started_is_skipped() {
        let (req, pending) = ControlRequest::new("engine.execute", json!({}));
        let r = pending.wait(Duration::from_millis(1));
        assert_eq!(r, json!({"ok": false, "error": "timeout", "state": "not-run"}));
        // The app reaches the request after the timeout: it must not run it.
        assert!(!req.begin());
    }

    #[test]
    fn timed_out_request_already_running_may_have_run() {
        let (req, pending) = ControlRequest::new("engine.execute", json!({}));
        assert!(req.begin());
        let r = pending.wait(Duration::from_millis(1));
        assert_eq!(r, json!({"ok": false, "error": "timeout", "state": "may-have-run"}));
        // The late result goes nowhere (the receiver is gone); sending it doesn't fail the app.
        assert!(req.reply.send(json!({"ok": true})).is_err());
    }

    #[test]
    fn reply_in_time_is_returned() {
        let (req, pending) = ControlRequest::new("engine.execute", json!({}));
        let app = std::thread::spawn(move || {
            assert!(req.begin());
            let _ = req.reply.send(json!({"ok": true, "result": 1}));
        });
        assert_eq!(pending.wait(Duration::from_secs(30)), json!({"ok": true, "result": 1}));
        let _ = app.join();
    }

    #[test]
    fn reply_sent_right_at_the_timeout_still_counts() {
        let (req, pending) = ControlRequest::new("engine.execute", json!({}));
        assert!(req.begin());
        let _ = req.reply.send(json!({"ok": true}));
        assert_eq!(pending.wait(Duration::ZERO), json!({"ok": true}));
    }

    #[test]
    fn render_reply_has_base64_width_height_and_keeps_old_keys() {
        let r = render_reply(b"abc", 7, 5, Some("x.png"));
        assert_eq!(r["pngBase64"], "YWJj");
        assert_eq!(r["width"], 7);
        assert_eq!(r["height"], 5);
        assert_eq!(r["bytes"], 3);
        assert_eq!(r["path"], "x.png");
        assert!(render_reply(b"abc", 7, 5, None).get("path").is_none());
    }

    #[test]
    fn coord_f32_rejects_hostile_coordinates() {
        assert_eq!(coord_f32(0.0), Some(0.0));
        assert_eq!(coord_f32(1520.5), Some(1520.5));
        assert_eq!(coord_f32(-40.0), Some(-40.0));
        // Finite in `f64` but overflows the `as f32` cast to infinity:
        assert_eq!(coord_f32(1e300), None);
        assert_eq!(coord_f32(-1e300), None);
        assert_eq!(coord_f32(f64::NAN), None);
        assert_eq!(coord_f32(f64::INFINITY), None);
        assert_eq!(coord_f32(f64::NEG_INFINITY), None);
    }

    #[test]
    fn resize_size_clamps_hostile_dimensions_like_ui_render() {
        assert_eq!(resize_size(800.0, 600.0), Some(egui::vec2(800.0, 600.0)));
        // Hostile dimensions are clamped to the `ui.render` range, not cast to infinity:
        assert_eq!(resize_size(1e300, -5.0), Some(egui::vec2(8192.0, 16.0)));
        assert_eq!(resize_size(f64::NAN, 100.0), None);
        assert_eq!(resize_size(100.0, f64::INFINITY), None);
    }

    #[test]
    fn ui_click_rejects_hostile_coordinates_without_queuing_events() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let ctx = egui::Context::default();
        let (req, _pending) = ControlRequest::new("ui.click", json!({ "x": 1e300, "y": 10.0 }));
        let Outcome::Done(reply) = handle(&mut app, &ctx, &req) else { panic!("expected a done outcome") };
        assert_eq!(reply["ok"], false);
        assert!(app.synthetic.is_empty(), "hostile coordinates must not queue egui events");
    }

    #[test]
    fn ui_drag_rejects_hostile_target_coordinates() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let ctx = egui::Context::default();
        let (req, _pending) = ControlRequest::new("ui.drag", json!({ "x": 10.0, "y": 10.0, "to": [1e300, 20.0] }));
        let Outcome::Done(reply) = handle(&mut app, &ctx, &req) else { panic!("expected a done outcome") };
        assert_eq!(reply["ok"], false);
        assert!(app.synthetic.is_empty());
    }

    #[test]
    fn ui_pointer_rejects_hostile_screen_coordinates() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let ctx = egui::Context::default();
        let (req, _pending) = ControlRequest::new("ui.pointer", json!({ "x": 1e300, "y": 10.0, "space": "screen" }));
        let Outcome::Done(reply) = handle(&mut app, &ctx, &req) else { panic!("expected a done outcome") };
        assert_eq!(reply["ok"], false);
        assert!(app.synthetic.is_empty());
    }

    #[test]
    fn ui_resize_clamps_hostile_dimensions() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let ctx = egui::Context::default();
        let (req, _pending) = ControlRequest::new("ui.resize", json!({ "width": 1e300, "height": -5.0 }));
        let Outcome::Done(reply) = handle(&mut app, &ctx, &req) else { panic!("expected a done outcome") };
        assert_eq!(reply["ok"], true);
    }
}
