//! Bounded background execution for cold B-Rep operations (`MAX_ACTIVE_BREP_JOBS = 1`).
//!
//! Follows the same non-blocking worker pattern as [`crate::opening`], without `unsafe` or
//! shared mutable document access:
//! - The GUI thread clones only `Send` inputs ([`BrepJobSpec`]) and captures the active document's
//!   identity ([`OriginDoc`]).
//! - One bounded native worker thread evaluates the cold B-Rep recipe / tessellation / STL bytes.
//! - Between stages, cancellation is cooperative via `Arc<AtomicBool>`. Inside an individual
//!   `truck_shapeops` call (which has no interruption hook), cancellation honestly marks the job
//!   as *cancelling / discarding result* and keeps the single worker slot reserved until the
//!   thread finishes so repeated clicks cannot accumulate parallel workers.
//! - Results are applied atomically on the GUI thread only when the job was not cancelled and the
//!   origin document/tab is unchanged (`OriginDoc::verify`), producing 1 atomic undo/redo step.
//! - On `wasm32` (no standard threads), operations run synchronously.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::Sender;

#[cfg(not(target_arch = "wasm32"))]
use cadcraft_engine::brep_async::{BrepJobResult, BrepJobSpec, OriginDoc};
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use serde_json::json;

#[cfg(not(target_arch = "wasm32"))]
use crate::control::ControlResponse;
#[cfg(not(target_arch = "wasm32"))]
use crate::theme::Tokens;

/// Strict upper bound on concurrent background B-Rep workers.
pub const MAX_ACTIVE_BREP_JOBS: usize = 1;

/// Honest cancellation semantics reported to UI inspection and diagnostics.
pub const CANCEL_SEMANTICS: &str = "cooperative-between-stages-discard-in-kernel";

/// Pluggable worker execution function (defaults to `cadcraft_engine::brep_async::execute_job`;
/// tests inject a deterministic controllable worker).
#[cfg(not(target_arch = "wasm32"))]
pub type WorkerRunner = Arc<dyn Fn(BrepJobSpec, Arc<AtomicBool>) -> BrepJobResult + Send + Sync>;

/// A completed background B-Rep job delivered back to the UI thread for atomic commit or discard.
#[cfg(not(target_arch = "wasm32"))]
pub struct FinishedBrepJob {
    pub id: u64,
    pub label: String,
    pub command: String,
    pub origin: OriginDoc,
    pub cancelling: bool,
    pub result: BrepJobResult,
    pub control_reply: Option<Sender<ControlResponse>>,
}

#[cfg(not(target_arch = "wasm32"))]
struct ActiveJob {
    id: u64,
    label: String,
    command: String,
    origin: OriginDoc,
    started: std::time::Instant,
    cancel: Arc<AtomicBool>,
    cancelling: bool,
    rx: std::sync::mpsc::Receiver<BrepJobResult>,
    control_reply: Option<Sender<ControlResponse>>,
}

/// Manages at most one active background B-Rep job.
pub struct BrepJobs {
    #[cfg(not(target_arch = "wasm32"))]
    active: Option<ActiveJob>,
    #[cfg(not(target_arch = "wasm32"))]
    next_id: u64,
    #[cfg(not(target_arch = "wasm32"))]
    closing: bool,
    #[cfg(not(target_arch = "wasm32"))]
    runner: WorkerRunner,
}

impl Default for BrepJobs {
    fn default() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            active: None,
            #[cfg(not(target_arch = "wasm32"))]
            next_id: 1,
            #[cfg(not(target_arch = "wasm32"))]
            closing: false,
            #[cfg(not(target_arch = "wasm32"))]
            runner: Arc::new(cadcraft_engine::brep_async::execute_job),
        }
    }
}

impl Drop for BrepJobs {
    fn drop(&mut self) {
        self.cancel_for_shutdown();
    }
}

impl BrepJobs {
    /// Replace the worker runner with a deterministic mock in tests.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub fn set_worker(&mut self, runner: WorkerRunner) {
        self.runner = runner;
    }

    /// Whether confirmed application shutdown has begun (no further jobs may start or commit).
    pub fn is_closing(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.closing
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    /// Whether a background B-Rep worker is currently active (including while cancelling/draining).
    pub fn busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.active.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    /// Structured status exposed through `ui.inspect` (`brepJob` field).
    pub fn inspect_json(&self) -> Value {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(job) = &self.active else {
                return Value::Null;
            };
            json!({
                "id": job.id,
                "label": job.label,
                "command": job.command,
                "state": if job.cancelling { "cancelling" } else { "running" },
                "cancelling": job.cancelling,
                "cancelSemantics": CANCEL_SEMANTICS,
                "elapsedSec": job.started.elapsed().as_secs_f64(),
                "docUid": job.origin.uid,
                "activeWorkers": 1,
                "maxWorkers": MAX_ACTIVE_BREP_JOBS,
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            Value::Null
        }
    }

    /// Launch `spec` on the single bounded native worker thread.
    ///
    /// Rejects duplicate launches whenever a worker is already active (even if cancelling).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start(&mut self, spec: BrepJobSpec, origin: OriginDoc, control_reply: Option<Sender<ControlResponse>>) -> Result<u64, String> {
        if self.closing {
            return Err("cannot start B-Rep operation: application is closing".into());
        }
        if let Some(current) = &self.active {
            let why = if current.cancelling {
                format!(
                    "busy: previous B-Rep operation ({}) is still cancelling/discarding in the geometry kernel; wait for it to finish",
                    current.label
                )
            } else {
                format!("busy: a B-Rep operation ({}) is already running; wait for it to finish or cancel it first", current.label)
            };
            return Err(why);
        }

        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let label = spec.label().to_string();
        let command = spec.command_id().to_string();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let runner = Arc::clone(&self.runner);
        let (tx, rx) = std::sync::mpsc::channel();

        let spawned = std::thread::Builder::new().name(format!("cadcraft-brep-{id}")).spawn(move || {
            let outcome = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || runner(spec, cancel_worker))) {
                Ok(res) => res,
                Err(payload) => {
                    let msg = payload
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "unexpected panic".into());
                    Err(cadcraft_engine::brep_async::BrepJobError::Failed(format!(
                        "internal error in B-Rep worker (the drawing was kept as it was): {msg}"
                    )))
                }
            };
            let _ = tx.send(outcome);
        });

        if let Err(e) = spawned {
            return Err(format!("could not start B-Rep worker thread for {label}: {e}"));
        }

        self.active =
            Some(ActiveJob { id, label, command, origin, started: std::time::Instant::now(), cancel, cancelling: false, rx, control_reply });
        Ok(id)
    }

    /// Request honest cancellation of the active job.
    ///
    /// - Sets the cooperative `AtomicBool` so upcoming stages abort immediately.
    /// - If the worker is already inside a single `truck_shapeops` call, marks the job as
    ///   `cancelling` so its eventual result is discarded with zero mutations and keeps the
    ///   worker slot reserved until the thread exits.
    /// - Immediately notifies any waiting control-channel caller that the operation was cancelled.
    pub fn request_cancel(&mut self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(job) = &mut self.active else {
                return false;
            };
            job.cancel.store(true, Ordering::Release);
            job.cancelling = true;
            if let Some(reply) = job.control_reply.take() {
                let _ = reply.send(json!({
                    "ok": false,
                    "error": format!("B-Rep operation ({}) cancelled (result will be discarded when kernel finishes).", job.label),
                    "cancelled": true
                }));
            }
            true
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    /// Permanently close admission and mark any active job cancelled during application shutdown
    /// so no late file write, launch, or commit can occur, and immediately unblock any waiting
    /// control-channel caller without hanging exit.
    pub fn cancel_for_shutdown(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.closing = true;
            let Some(job) = &mut self.active else {
                return;
            };
            job.cancel.store(true, Ordering::Release);
            job.cancelling = true;
            if let Some(reply) = job.control_reply.take() {
                let _ = reply.send(json!({
                    "ok": false,
                    "error": format!("B-Rep operation ({}) cancelled: application closing.", job.label),
                    "cancelled": true
                }));
            }
        }
    }

    /// Non-blocking poll called once per UI frame. Returns `Some(FinishedBrepJob)` once the
    /// worker thread has produced its result (or died unexpectedly), freeing the worker slot.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn poll(&mut self) -> Option<FinishedBrepJob> {
        let ready = match self.active.as_ref()?.rx.try_recv() {
            Ok(res) => Some(res),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err(cadcraft_engine::brep_async::BrepJobError::Failed(
                "B-Rep worker exited unexpectedly without returning a result (the drawing was kept as it was)".into(),
            ))),
        }?;
        let job = self.active.take()?;
        Some(FinishedBrepJob {
            id: job.id,
            label: job.label,
            command: job.command,
            origin: job.origin,
            cancelling: job.cancelling || self.closing,
            result: ready,
            control_reply: job.control_reply,
        })
    }

    /// Paint the non-modal foreground status card while a B-Rep worker is running.
    ///
    /// Shows operation name, spinner, honest elapsed time (no fake percentage), and an explicit
    /// "Cancel (discard)" action. Keeps requesting repaints every 50 ms so the UI remains live.
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some((label, secs, cancelling)) = self.active.as_ref().map(|j| (j.label.clone(), j.started.elapsed().as_secs_f64(), j.cancelling))
            else {
                return false;
            };
            let t = Tokens::get();
            let mut clicked_cancel = false;
            egui::Area::new(egui::Id::new("cc_brep_job"))
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 96.0))
                .interactable(true)
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(t.panel)
                        .stroke(egui::Stroke::new(1.0, t.accent))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(16, 10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().color(t.accent));
                                let text = if cancelling {
                                    format!("Cancelling B-Rep: {label} — discarding result when kernel finishes... {secs:.1} s")
                                } else {
                                    format!("Computing B-Rep: {label}... {secs:.1} s")
                                };
                                ui.label(egui::RichText::new(text).color(t.text));
                                ui.add_space(8.0);
                                let btn_label = if cancelling { "Cancelling..." } else { "Cancel (discard)" };
                                let btn = ui.add_enabled(!cancelling, egui::Button::new(btn_label));
                                crate::control::record_widget(ui, &btn, btn_label, "button", None);
                                if btn.clicked() {
                                    clicked_cancel = true;
                                }
                            });
                        });
                });
            if clicked_cancel {
                self.request_cancel();
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
            clicked_cancel
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ctx;
            false
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Barrier, Mutex};
    use std::time::{Duration, Instant};

    use cadcraft_doc::{EntityKind, Handle, Recipe, Solid3d};
    use cadcraft_engine::Session;
    use cadcraft_engine::brep_async::{BrepJobError, BrepJobOutcome, BrepJobSpec, execute_job};
    use serde_json::json;

    use super::*;
    use crate::{CadApp, ControlRequest, Services};

    static CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn lock_cache() -> std::sync::MutexGuard<'static, ()> {
        CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn make_app_with_two_boxes(seed: f64) -> (CadApp, String, String) {
        let mut app = CadApp::new(Session::new(), Services::default());
        let ox = seed * 100.0;
        let b1 = app
            .session
            .execute("solid.box", &json!({"origin": [ox, 0.0, 0.0], "size": [10.0, 10.0, 10.0]}))
            .ok()
            .and_then(|v| v["handle"].as_str().map(str::to_string))
            .unwrap_or_default();
        let b2 = app
            .session
            .execute("solid.box", &json!({"origin": [ox + 5.0, -1.0, -1.0], "size": [10.0, 12.0, 12.0]}))
            .ok()
            .and_then(|v| v["handle"].as_str().map(str::to_string))
            .unwrap_or_default();
        assert!(!b1.is_empty() && !b2.is_empty());
        (app, b1, b2)
    }

    fn pump_frame(app: &mut CadApp, ctx: &egui::Context) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.logic(ui.ctx());
        });
        out.textures_delta.clear();
    }

    fn wait_until_idle(app: &mut CadApp, ctx: &egui::Context) {
        let t = Instant::now();
        while app.brep_jobs.busy() && t.elapsed() < Duration::from_secs(5) {
            pump_frame(app, ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        pump_frame(app, ctx);
        assert!(!app.brep_jobs.busy(), "B-Rep worker did not finish within timeout");
    }

    fn synthetic_solid_outcome(spec: &BrepJobSpec) -> BrepJobOutcome {
        match spec {
            BrepJobSpec::BooleanPair { cmd, label, target, tool, delete_operands, combined_recipe } => {
                let faces = cadcraft_doc::solid3d::sphere_faces(cadcraft_geom::Vec3::new(2.5, 5.0, 5.0), 2.5, 8, 12);
                let bbox = cadcraft_doc::Bounds3::new(cadcraft_geom::Vec3::ZERO, cadcraft_geom::Vec3::new(5.0, 10.0, 10.0));
                BrepJobOutcome::BooleanPair {
                    cmd,
                    label,
                    target: *target,
                    tool: *tool,
                    delete_operands: *delete_operands,
                    solid: Solid3d::with_faces(combined_recipe.clone(), bbox, faces),
                }
            }
            other => {
                let _ = other;
                let faces = cadcraft_doc::solid3d::sphere_faces(cadcraft_geom::Vec3::ZERO, 1.0, 8, 12);
                let bbox = cadcraft_doc::Bounds3::new(cadcraft_geom::Vec3::new(-1.0, -1.0, -1.0), cadcraft_geom::Vec3::new(1.0, 1.0, 1.0));
                BrepJobOutcome::BooleanPair {
                    cmd: "solid.subtract",
                    label: "Subtract",
                    target: Handle(1),
                    tool: Handle(2),
                    delete_operands: false,
                    solid: Solid3d::with_faces(Recipe::new(), bbox, faces),
                }
            }
        }
    }

    #[test]
    fn cold_boolean_runs_off_gui_thread_commits_single_undo_step_and_allows_view_changes() {
        let _cache_guard = lock_cache();
        let (mut app, b1, b2) = make_app_with_two_boxes(1.0);
        let ctx = egui::Context::default();
        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let started = Arc::new(Barrier::new(2));
        let started_w = Arc::clone(&started);

        app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
            started_w.wait();
            if let Ok(rx) = release_rx.lock() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
            Ok(synthetic_solid_outcome(&spec))
        }));

        let before_count = app.session.doc().map(|d| d.entity_count()).unwrap_or(0);
        let before_undo = app.session.state().map(|st| st.undo.len()).unwrap_or(0);

        let r = app.run("solid.subtract", json!({"target": b1, "tool": b2, "delete_operands": true}));
        assert!(r.is_ok());
        assert_eq!(r.as_ref().ok().and_then(|v| v["deferred"].as_bool()), Some(true));
        started.wait();

        // While worker is blocked, GUI pumps smoothly and view commands (touch) work without invalidating origin.
        for _ in 0..5 {
            pump_frame(&mut app, &ctx);
            let inspect = crate::control::inspect(&app, &ctx);
            assert_eq!(inspect["brepJob"]["state"], "running");
            assert_eq!(inspect["brepJob"]["activeWorkers"], 1);
            assert_eq!(inspect["brepJob"]["maxWorkers"], 1);
            assert_eq!(inspect["brepJob"]["cancelSemantics"], CANCEL_SEMANTICS);
        }
        assert!(app.run("view.neiso", json!({})).is_ok());
        assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), before_count, "no mutation before worker finishes");

        // Release worker -> commits atomically as 1 undo step.
        let _ = release_tx.send(());
        wait_until_idle(&mut app, &ctx);

        assert_eq!(crate::control::inspect(&app, &ctx)["brepJob"], Value::Null);
        assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), before_count - 1);
        assert_eq!(app.session.state().map(|st| st.undo.len()).unwrap_or(0), before_undo + 1);

        // Single undo restores both original operands; single redo restores the boolean solid.
        assert!(app.session.undo().ok().flatten().is_some());
        assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), before_count);
        assert!(app.session.redo().ok().flatten().is_some());
        assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), before_count - 1);
    }

    #[test]
    fn duplicate_launch_rejected_while_running_and_while_cancelling() {
        let (mut app, b1, b2) = make_app_with_two_boxes(2.0);
        let ctx = egui::Context::default();
        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let spawn_count = Arc::new(AtomicUsize::new(0));
        let spawn_w = Arc::clone(&spawn_count);

        app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
            spawn_w.fetch_add(1, Ordering::SeqCst);
            if let Ok(rx) = release_rx.lock() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
            Ok(synthetic_solid_outcome(&spec))
        }));

        assert!(app.run("solid.subtract", json!({"target": b1, "tool": b2})).is_ok());
        assert!(app.brep_jobs.busy());

        // Second launch while running must fail cleanly and NOT spawn another worker.
        let dup = app.run("solid.subtract", json!({"target": b1, "tool": b2}));
        assert!(dup.is_err());
        assert!(dup.err().unwrap_or_default().contains("busy"));

        // Request cancel: slot stays reserved until worker exits, so another launch is still rejected.
        assert!(app.brep_jobs.request_cancel());
        assert_eq!(crate::control::inspect(&app, &ctx)["brepJob"]["state"], "cancelling");
        let dup_while_cancelling = app.run("solid.subtract", json!({"target": b1, "tool": b2}));
        assert!(dup_while_cancelling.is_err());
        assert!(dup_while_cancelling.err().unwrap_or_default().contains("cancelling"));

        let _ = release_tx.send(());
        wait_until_idle(&mut app, &ctx);
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1, "exactly one worker was ever spawned");
    }

    #[test]
    fn in_flight_cancel_discards_result_with_zero_mutation_and_notifies_control_immediately() {
        let (mut app, b1, b2) = make_app_with_two_boxes(3.0);
        let ctx = egui::Context::default();
        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let started = Arc::new(Barrier::new(2));
        let started_w = Arc::clone(&started);

        app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
            started_w.wait();
            if let Ok(rx) = release_rx.lock() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
            // Simulate a kernel call that ignored cancel mid-call and returned a valid solid.
            Ok(synthetic_solid_outcome(&spec))
        }));

        let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
        app = app.with_control(ctrl_rx);
        let before_count = app.session.doc().map(|d| d.entity_count()).unwrap_or(0);
        let before_undo = app.session.state().map(|st| st.undo.len()).unwrap_or(0);

        let (req, pending_sub) = ControlRequest::new("engine.execute", json!({"command": "solid.subtract", "params": {"target": b1, "tool": b2}}));
        let _ = ctrl_tx.send(req);
        pump_frame(&mut app, &ctx);
        started.wait();

        // Issue brep.cancel over control channel while subtract is blocked.
        let (cancel_req, pending_cancel) = ControlRequest::new("brep.cancel", json!({}));
        let _ = ctrl_tx.send(cancel_req);
        pump_frame(&mut app, &ctx);

        let cancel_resp = pending_cancel.wait(Duration::from_secs(2));
        assert_eq!(cancel_resp["ok"], true);
        assert_eq!(cancel_resp["result"]["cancelled"], true);
        assert_eq!(cancel_resp["result"]["job"]["state"], "cancelling");

        // Subtract caller is notified immediately of cancellation without waiting for kernel exit.
        let sub_resp = pending_sub.wait(Duration::from_secs(2));
        assert_eq!(sub_resp["ok"], false);
        assert_eq!(sub_resp["cancelled"], true);

        // Now kernel finishes with Ok(solid); UI must discard it with 0 doc mutation and 0 undo steps.
        let _ = release_tx.send(());
        wait_until_idle(&mut app, &ctx);

        assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), before_count);
        assert_eq!(app.session.state().map(|st| st.undo.len()).unwrap_or(0), before_undo);
    }

    #[test]
    fn stale_result_discarded_when_doc_modified_switched_or_closed() {
        // Case 1: document modified while worker in flight.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(4.0);
            let ctx = egui::Context::default();
            let (release_tx, release_rx) = channel::<()>();
            let release_rx = Arc::new(Mutex::new(release_rx));
            app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
                if let Ok(rx) = release_rx.lock() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(synthetic_solid_outcome(&spec))
            }));
            assert!(app.run("solid.subtract", json!({"target": b1, "tool": b2})).is_ok());
            // User edits drawing during computation.
            assert!(app.run("line", json!({"points": [[0, 0], [10, 0]]})).is_ok());
            let count_after_line = app.session.doc().map(|d| d.entity_count()).unwrap_or(0);
            let _ = release_tx.send(());
            wait_until_idle(&mut app, &ctx);
            assert_eq!(
                app.session.doc().map(|d| d.entity_count()).unwrap_or(0),
                count_after_line,
                "stale boolean must not be applied after user edited drawing"
            );
        }

        // Case 2: user switches to another document tab while worker in flight.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(5.0);
            let ctx = egui::Context::default();
            let (release_tx, release_rx) = channel::<()>();
            let release_rx = Arc::new(Mutex::new(release_rx));
            app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
                if let Ok(rx) = release_rx.lock() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(synthetic_solid_outcome(&spec))
            }));
            let doc0_before = app.session.docs[0].doc.entity_count();
            assert!(app.run("solid.subtract", json!({"target": b1, "tool": b2})).is_ok());
            app.session.new_drawing(true);
            let doc1_before = app.session.docs[1].doc.entity_count();
            let _ = release_tx.send(());
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.docs[0].doc.entity_count(), doc0_before);
            assert_eq!(app.session.docs[1].doc.entity_count(), doc1_before);
        }

        // Case 3: origin document closed while worker in flight.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(6.0);
            let ctx = egui::Context::default();
            let (release_tx, release_rx) = channel::<()>();
            let release_rx = Arc::new(Mutex::new(release_rx));
            app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
                if let Ok(rx) = release_rx.lock() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(synthetic_solid_outcome(&spec))
            }));
            assert!(app.run("solid.subtract", json!({"target": b1, "tool": b2})).is_ok());
            app.session.docs.clear();
            let _ = release_tx.send(());
            wait_until_idle(&mut app, &ctx);
            assert!(app.session.docs.is_empty());
        }
    }

    #[test]
    fn worker_error_and_panic_recover_cleanly_without_mutation() {
        // Explicit failure
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(7.0);
            let ctx = egui::Context::default();
            app.brep_jobs.set_worker(Arc::new(|_spec, _cancel| Err(BrepJobError::Failed("synthetic failure".into()))));
            let before = app.session.doc().map(|d| d.entity_count()).unwrap_or(0);
            assert!(app.run("solid.subtract", json!({"target": b1, "tool": b2})).is_ok());
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), before);
            assert!(app.status.as_ref().is_some_and(|(m, _)| m.contains("synthetic failure")));
        }

        // Panic inside worker closure is caught and never crashes the app
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(8.0);
            let ctx = egui::Context::default();
            app.brep_jobs.set_worker(Arc::new(|_spec, _cancel| {
                let _ = execute_job;
                #[allow(clippy::panic)]
                {
                    panic!("simulated worker panic");
                }
            }));
            let before = app.session.doc().map(|d| d.entity_count()).unwrap_or(0);
            assert!(app.run("solid.subtract", json!({"target": b1, "tool": b2})).is_ok());
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), before);
            assert!(app.status.as_ref().is_some_and(|(m, _)| m.contains("simulated worker panic")));
        }
    }

    #[test]
    fn cancelled_stl_export_leaves_zero_partial_files_on_disk() {
        let _cache_guard = lock_cache();
        let (mut app, b1, b2) = make_app_with_two_boxes(9.0);
        let ctx = egui::Context::default();
        let _ = app.session.execute("units", &json!({"insunits": 4}));
        app.session.defer_cold_brep = false;
        let sub = app
            .session
            .execute("solid.subtract", &json!({"target": b1, "tool": b2}))
            .ok()
            .and_then(|v| v["handle"].as_str().map(str::to_string))
            .unwrap_or_default();
        app.session.defer_cold_brep = true;
        assert!(!sub.is_empty());

        // Clear LRU cache so the solid's boolean recipe is cold again (as after DXF reopen).
        cadcraft_engine::brep_async::clear_recipe_cache();

        let out_path = std::env::temp_dir().join(format!("cadcraft-cancelled-stl-{}.stl", std::process::id()));
        let _ = std::fs::remove_file(&out_path);

        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let path_for_worker = out_path.to_string_lossy().to_string();
        app.brep_jobs.set_worker(Arc::new(move |_spec, _cancel| {
            if let Ok(rx) = release_rx.lock() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
            Ok(BrepJobOutcome::ExportStl {
                cmd: "export.stl",
                bytes: vec![0u8; 84],
                meta: json!({"status": "ok", "triangles_count": 0}),
                unit_code: 4,
                unit_name: "Millimeters",
                save_in_doc: false,
                path: Some(path_for_worker.clone()),
                solids_count: 1,
                is_export_cmd: false,
                echo_summary: false,
            })
        }));

        let r = app.run("export.stl", json!({"handle": sub, "path": out_path.to_string_lossy(), "unit": "mm"}));
        assert!(r.is_ok());
        assert!(app.brep_jobs.busy());
        assert!(app.brep_jobs.request_cancel());
        let _ = release_tx.send(());
        wait_until_idle(&mut app, &ctx);

        assert!(!out_path.exists(), "cancelled STL export must not create any file on disk");
    }

    #[test]
    fn control_channel_defers_reply_while_answering_concurrent_inspect_and_quit_cancels_cleanly() {
        let (mut app, b1, b2) = make_app_with_two_boxes(10.0);
        let ctx = egui::Context::default();
        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let started = Arc::new(Barrier::new(2));
        let started_w = Arc::clone(&started);

        app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
            started_w.wait();
            if let Ok(rx) = release_rx.lock() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
            Ok(synthetic_solid_outcome(&spec))
        }));

        let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
        app = app.with_control(ctrl_rx);

        let (sub_req, pending_sub) =
            ControlRequest::new("engine.execute", json!({"command": "solid.subtract", "params": {"target": b1, "tool": b2}}));
        let _ = ctrl_tx.send(sub_req);
        pump_frame(&mut app, &ctx);
        started.wait();

        // Concurrent ping & ui.inspect reply immediately while subtract is still blocked.
        let (ping_req, pending_ping) = ControlRequest::new("ping", json!({}));
        let (insp_req, pending_insp) = ControlRequest::new("ui.inspect", json!({}));
        let _ = ctrl_tx.send(ping_req);
        let _ = ctrl_tx.send(insp_req);
        pump_frame(&mut app, &ctx);

        assert_eq!(pending_ping.wait(Duration::from_secs(2))["result"], "pong");
        let insp = pending_insp.wait(Duration::from_secs(2));
        assert_eq!(insp["result"]["brepJob"]["state"], "running");

        // Release worker -> deferred subtract reply arrives with valid handle.
        let _ = release_tx.send(());
        wait_until_idle(&mut app, &ctx);
        let sub_resp = pending_sub.wait(Duration::from_secs(2));
        assert_eq!(sub_resp["ok"], true);
        assert!(sub_resp["result"]["handle"].as_str().is_some());

        // Shutdown during active job cancels cleanly without hanging.
        let (rel2_tx, rel2_rx) = channel::<()>();
        let rel2_rx = Arc::new(Mutex::new(rel2_rx));
        let cancel_observed = Arc::new(AtomicBool::new(false));
        let cancel_obs_w = Arc::clone(&cancel_observed);
        app.brep_jobs.set_worker(Arc::new(move |spec, cancel| {
            if let Ok(rx) = rel2_rx.lock() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
            cancel_obs_w.store(cancel.load(Ordering::Acquire), Ordering::Release);
            Ok(synthetic_solid_outcome(&spec))
        }));
        let (sub2_req, pending_sub2) =
            ControlRequest::new("engine.execute", json!({"command": "solid.subtract", "params": {"target": b1, "tool": b2}}));
        let _ = ctrl_tx.send(sub2_req);
        pump_frame(&mut app, &ctx);
        assert!(app.brep_jobs.busy());

        let (quit_req, pending_quit) = ControlRequest::new("app.quit", json!({}));
        let _ = ctrl_tx.send(quit_req);
        pump_frame(&mut app, &ctx);
        assert_eq!(pending_quit.wait(Duration::from_secs(2))["ok"], true);
        assert!(app.quit_requested);

        // Waiting control request unblocked immediately on shutdown.
        let sub2_resp = pending_sub2.wait(Duration::from_secs(2));
        assert_eq!(sub2_resp["ok"], false);
        assert_eq!(sub2_resp["cancelled"], true);

        let _ = rel2_tx.send(());
        wait_until_idle(&mut app, &ctx);
        assert!(cancel_observed.load(Ordering::Acquire));

        let _ = EntityKind::Solid3d;
    }

    #[test]
    fn cold_metrics_and_mirror_after_reopen_run_off_gui_thread() {
        let _cache_guard = lock_cache();
        let (mut app, b1, b2) = make_app_with_two_boxes(11.0);
        let ctx = egui::Context::default();
        // Produce a real box-box boolean solid synchronously for setup (fast ~5ms).
        app.session.defer_cold_brep = false;
        let sub = app
            .session
            .execute("solid.subtract", &json!({"target": b1, "tool": b2, "delete_operands": true}))
            .ok()
            .and_then(|v| v["handle"].as_str().map(str::to_string))
            .unwrap_or_default();
        app.session.defer_cold_brep = true;
        assert!(!sub.is_empty());

        // Wrap the real execute_job with an invocation counter so the assertion is timing-independent.
        let worker_runs = Arc::new(AtomicUsize::new(0));
        let worker_runs_w = Arc::clone(&worker_runs);
        app.brep_jobs.set_worker(Arc::new(move |spec, cancel| {
            worker_runs_w.fetch_add(1, Ordering::SeqCst);
            execute_job(spec, cancel)
        }));

        // Simulate fresh-process reopen: empty the recipe LRU cache.
        cadcraft_engine::brep_async::clear_recipe_cache();

        // Cold query.metrics runs off-thread and replies over control channel with exact volume.
        let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
        app = app.with_control(ctrl_rx);
        let (m_req, m_pending) = ControlRequest::new("engine.execute", json!({"command": "query.metrics", "params": {"handle": sub}}));
        let _ = ctrl_tx.send(m_req);
        pump_frame(&mut app, &ctx);
        wait_until_idle(&mut app, &ctx);
        let m_resp = m_pending.wait(Duration::from_secs(5));
        assert_eq!(m_resp["ok"], true, "cold query.metrics should succeed: {m_resp}");
        assert_eq!(worker_runs.load(Ordering::SeqCst), 1, "cold query.metrics must execute on worker thread");
        let vol = m_resp["result"]["volume"].as_f64().unwrap_or(0.0);
        assert!((vol - 500.0).abs() < 1.0, "expected box-half volume ~500, got {vol}");

        // Clear cache again and verify cold solid.mirror runs off-thread and commits 1 undo step.
        cadcraft_engine::brep_async::clear_recipe_cache();
        let undo_before = app.session.state().map(|st| st.undo.len()).unwrap_or(0);
        let (mir_req, mir_pending) = ControlRequest::new(
            "engine.execute",
            json!({"command": "solid.mirror", "params": {"handle": sub, "origin": [0, 0, 0], "normal": [1, 0, 0], "copy": true}}),
        );
        let _ = ctrl_tx.send(mir_req);
        pump_frame(&mut app, &ctx);
        wait_until_idle(&mut app, &ctx);
        let mir_resp = mir_pending.wait(Duration::from_secs(5));
        assert_eq!(mir_resp["ok"], true, "cold solid.mirror should succeed: {mir_resp}");
        assert_eq!(worker_runs.load(Ordering::SeqCst), 2, "cold solid.mirror must execute on worker thread");
        assert_eq!(app.session.state().map(|st| st.undo.len()).unwrap_or(0), undo_before + 1);
    }

    #[test]
    fn interactive_subtract_defers_cold_boolean_off_gui_thread() {
        let _cache_guard = lock_cache();
        let (mut app, b1, b2) = make_app_with_two_boxes(12.0);
        let ctx = egui::Context::default();
        cadcraft_engine::brep_async::clear_recipe_cache();
        let h1 = Handle::parse_hex(&b1).unwrap_or(Handle(0));
        let h2 = Handle::parse_hex(&b2).unwrap_or(Handle(0));

        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let started = Arc::new(Barrier::new(2));
        let started_w = Arc::clone(&started);
        app.brep_jobs.set_worker(Arc::new(move |spec, cancel| {
            started_w.wait();
            if let Ok(rx) = release_rx.lock() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
            execute_job(spec, cancel)
        }));

        let undo_before = app.session.state().map(|st| st.undo.len()).unwrap_or(0);
        app.start("subtract");
        let _ = app.session.input(cadcraft_engine::Input::Pick(vec![h1]));
        let _ = app.session.input(cadcraft_engine::Input::Enter);
        let _ = app.session.input(cadcraft_engine::Input::Pick(vec![h2]));
        let _ = app.session.input(cadcraft_engine::Input::Enter);
        app.launch_pending_brep_job();

        assert!(app.brep_jobs.busy(), "interactive SUBTRACT must defer cold solid boolean off-thread");
        started.wait();
        let _ = release_tx.send(());
        wait_until_idle(&mut app, &ctx);

        assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 1);
        assert_eq!(app.session.state().map(|st| st.undo.len()).unwrap_or(0), undo_before + 1);
    }

    #[test]
    fn seventeen_cold_boolean_solids_commit_with_zero_gui_kernel_evals() {
        let _cache_guard = lock_cache();
        // Regression for Blocker #1: > 16 distinct cold boolean solids exceed the global LRU
        // capacity (16), so committing must use operation-scoped pinned B-Rep solids with 0
        // truck_shapeops calls on the GUI thread.
        let mut app = CadApp::new(Session::new(), Services::default());
        let ctx = egui::Context::default();
        app.session.defer_cold_brep = false;
        let mut solid_handles = Vec::with_capacity(17);
        for i in 0..17 {
            let ox = 2000.0 + (i as f64) * 50.0;
            let b1 = app
                .session
                .execute("solid.box", &json!({"origin": [ox, 0.0, 0.0], "size": [10.0, 10.0, 10.0]}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            let b2 = app
                .session
                .execute("solid.box", &json!({"origin": [ox + 5.0, -1.0, -1.0], "size": [10.0, 12.0, 12.0]}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            let sub = app
                .session
                .execute("solid.subtract", &json!({"target": b1, "tool": b2, "delete_operands": true}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            assert!(!sub.is_empty());
            solid_handles.push(sub);
        }
        app.session.defer_cold_brep = true;
        cadcraft_engine::brep_async::clear_recipe_cache();

        let worker_done = Arc::new(AtomicBool::new(false));
        let worker_done_w = Arc::clone(&worker_done);
        app.brep_jobs.set_worker(Arc::new(move |spec, cancel| {
            let res = execute_job(spec, cancel);
            // Clear the global LRU right after the worker finishes to prove commit relies on
            // pinned solids, not the 16-entry LRU cache!
            cadcraft_engine::brep_async::clear_recipe_cache();
            worker_done_w.store(true, Ordering::Release);
            res
        }));

        let gui_evals_before = cadcraft_engine::brep_async::thread_boolean_kernel_eval_count();
        let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
        app = app.with_control(ctrl_rx);
        let (req, pending) =
            ControlRequest::new("engine.execute", json!({"command": "move", "params": {"handles": solid_handles, "delta": [5.0, 0.0]}}));
        let _ = ctrl_tx.send(req);
        pump_frame(&mut app, &ctx);
        wait_until_idle(&mut app, &ctx);

        assert!(worker_done.load(Ordering::Acquire));
        let resp = pending.wait(Duration::from_secs(5));
        assert_eq!(resp["ok"], true, "move of 17 cold solids failed: {resp}");
        assert_eq!(resp["result"]["moved"], 17);
        assert_eq!(
            cadcraft_engine::brep_async::thread_boolean_kernel_eval_count(),
            gui_evals_before,
            "GUI-thread commit must perform 0 cold truck_shapeops evaluations even for 17 solids with empty LRU"
        );
    }

    #[test]
    fn compound_copy_with_singular_handle_and_count_runs_as_single_atomic_job() {
        let _cache_guard = lock_cache();
        // Regression for Blockers #2 & #3: COPY with singular `handle`, empty selection, and
        // `count: 2` must be intercepted by preflight, run off-thread, commit all copies in
        // 1 undo step, and run 0 cold kernel evals on the GUI thread.
        let (mut app, b1, b2) = make_app_with_two_boxes(31.0);
        let ctx = egui::Context::default();
        app.session.defer_cold_brep = false;
        let sub = app
            .session
            .execute("solid.subtract", &json!({"target": b1, "tool": b2, "delete_operands": true}))
            .ok()
            .and_then(|v| v["handle"].as_str().map(str::to_string))
            .unwrap_or_default();
        app.session.set_selection(Vec::new());
        app.session.defer_cold_brep = true;
        cadcraft_engine::brep_async::clear_recipe_cache();

        let worker_runs = Arc::new(AtomicUsize::new(0));
        let worker_runs_w = Arc::clone(&worker_runs);
        app.brep_jobs.set_worker(Arc::new(move |spec, cancel| {
            worker_runs_w.fetch_add(1, Ordering::SeqCst);
            let res = execute_job(spec, cancel);
            cadcraft_engine::brep_async::clear_recipe_cache();
            res
        }));

        let gui_evals_before = cadcraft_engine::brep_async::thread_boolean_kernel_eval_count();
        let undo_before = app.session.state().map(|st| st.undo.len()).unwrap_or(0);
        let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
        app = app.with_control(ctrl_rx);
        let (req, pending) =
            ControlRequest::new("engine.execute", json!({"command": "copy", "params": {"handle": sub, "delta": [20.0, 0.0], "count": 2}}));
        let _ = ctrl_tx.send(req);
        pump_frame(&mut app, &ctx);
        wait_until_idle(&mut app, &ctx);

        let resp = pending.wait(Duration::from_secs(5));
        assert_eq!(resp["ok"], true, "compound copy failed: {resp}");
        assert_eq!(resp["result"]["handles"].as_array().map(Vec::len), Some(2));
        assert_eq!(worker_runs.load(Ordering::SeqCst), 1);
        assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 3);
        assert_eq!(app.session.state().map(|st| st.undo.len()).unwrap_or(0), undo_before + 1);
        assert_eq!(
            cadcraft_engine::brep_async::thread_boolean_kernel_eval_count(),
            gui_evals_before,
            "GUI-thread commit of compound copy must do 0 cold kernel evals"
        );
    }

    #[test]
    fn multi_target_subtract_matches_between_cold_and_warm_paths_with_single_undo() {
        let _cache_guard = lock_cache();
        // Regression for Blocker #5: subtracting 1 tool from 2 targets works identically whether
        // cold (off-thread) or warm (sync) with exactly 1 undo step and no double-delete failure.
        for warm in [false, true] {
            let mut app = CadApp::new(Session::new(), Services::default());
            let ctx = egui::Context::default();
            let base = if warm { 4100.0 } else { 4200.0 };
            let t1 = app
                .session
                .execute("solid.box", &json!({"origin": [base, 0.0, 0.0], "size": [10.0, 10.0, 10.0]}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            let t2 = app
                .session
                .execute("solid.box", &json!({"origin": [base + 12.0, 0.0, 0.0], "size": [10.0, 10.0, 10.0]}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            let tool = app
                .session
                .execute("solid.box", &json!({"origin": [base + 5.0, -1.0, -1.0], "size": [12.0, 12.0, 12.0]}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();

            if warm {
                app.session.defer_cold_brep = false;
            }
            let undo_before = app.session.state().map(|st| st.undo.len()).unwrap_or(0);
            let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
            app = app.with_control(ctrl_rx);
            let (req, pending) =
                ControlRequest::new("engine.execute", json!({"command": "subtract", "params": {"from": [t1, t2], "remove": [tool]}}));
            let _ = ctrl_tx.send(req);
            pump_frame(&mut app, &ctx);
            wait_until_idle(&mut app, &ctx);

            let resp = pending.wait(Duration::from_secs(5));
            assert_eq!(resp["ok"], true, "subtract (warm={warm}) failed: {resp}");
            assert_eq!(resp["result"]["handles"].as_array().map(Vec::len), Some(2));
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 2);
            assert_eq!(app.session.state().map(|st| st.undo.len()).unwrap_or(0), undo_before + 1);
            assert!(app.session.undo().ok().flatten().is_some());
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 3);
        }
    }

    #[test]
    fn context_round_trips_and_quit_gate_block_stale_or_post_quit_work() {
        // Regression for Blocker #6 (tab round-trip, edit->undo round-trip, layout switch)
        // and Blocker #8 (queued request after app.quit in same frame is rejected).
        // 1) Tab switch away AND back before worker completes still invalidates OriginDoc.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(51.0);
            let ctx = egui::Context::default();
            let (release_tx, release_rx) = channel::<()>();
            let release_rx = Arc::new(Mutex::new(release_rx));
            app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
                if let Ok(rx) = release_rx.lock() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(synthetic_solid_outcome(&spec))
            }));
            let before = app.session.docs[0].doc.entity_count();
            assert!(app.run("solid.subtract", json!({"target": b1, "tool": b2})).is_ok());
            app.session.new_drawing(true);
            assert!(app.run("document.switch", json!({"index": 0})).is_ok());
            let _ = release_tx.send(());
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.docs[0].doc.entity_count(), before, "switching away and back to tab 0 must discard stale B-Rep result");
        }

        // 2) Edit + undo back to original Arc still invalidates via doc_mutation_gen.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(52.0);
            let ctx = egui::Context::default();
            let (release_tx, release_rx) = channel::<()>();
            let release_rx = Arc::new(Mutex::new(release_rx));
            app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
                if let Ok(rx) = release_rx.lock() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(synthetic_solid_outcome(&spec))
            }));
            let before = app.session.doc().map(|d| d.entity_count()).unwrap_or(0);
            assert!(app.run("solid.subtract", json!({"target": b1, "tool": b2})).is_ok());
            assert!(app.run("line", json!({"points": [[0, 0], [5, 0]]})).is_ok());
            assert!(app.session.undo().ok().flatten().is_some());
            let _ = release_tx.send(());
            wait_until_idle(&mut app, &ctx);
            assert_eq!(
                app.session.doc().map(|d| d.entity_count()).unwrap_or(0),
                before,
                "edit+undo restoring original Arc must still discard stale B-Rep result"
            );
        }

        // 3) app.quit followed by queued solid.subtract in the SAME frame rejects the new job.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(53.0);
            let ctx = egui::Context::default();
            let spawn_count = Arc::new(AtomicUsize::new(0));
            let spawn_w = Arc::clone(&spawn_count);
            app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
                spawn_w.fetch_add(1, Ordering::SeqCst);
                Ok(synthetic_solid_outcome(&spec))
            }));
            let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
            app = app.with_control(ctrl_rx);
            let (q_req, q_pending) = ControlRequest::new("app.quit", json!({}));
            let (s_req, s_pending) =
                ControlRequest::new("engine.execute", json!({"command": "solid.subtract", "params": {"target": b1, "tool": b2}}));
            let _ = ctrl_tx.send(q_req);
            let _ = ctrl_tx.send(s_req);
            pump_frame(&mut app, &ctx);

            assert_eq!(q_pending.wait(Duration::from_secs(2))["ok"], true);
            let s_resp = s_pending.wait(Duration::from_secs(2));
            assert_eq!(s_resp["ok"], false, "request queued after app.quit must be rejected");
            assert_eq!(spawn_count.load(Ordering::SeqCst), 0, "no worker may spawn after shutdown starts");
        }
    }

    #[test]
    fn cancelled_stl_export_preserves_existing_file_and_insunits() {
        let _cache_guard = lock_cache();
        // Regression for STL cancel boundary: existing file bytes and INSUNITS stay untouched.
        let (mut app, b1, b2) = make_app_with_two_boxes(61.0);
        let ctx = egui::Context::default();
        let _ = app.session.execute("units", &json!({"insunits": 0}));
        app.session.defer_cold_brep = false;
        let sub = app
            .session
            .execute("solid.subtract", &json!({"target": b1, "tool": b2}))
            .ok()
            .and_then(|v| v["handle"].as_str().map(str::to_string))
            .unwrap_or_default();
        app.session.defer_cold_brep = true;
        cadcraft_engine::brep_async::clear_recipe_cache();

        let out_path = std::env::temp_dir().join(format!("cadcraft-existing-stl-{}.stl", std::process::id()));
        let sentinel = b"PREVIOUS_VALID_STL_BYTES";
        assert!(std::fs::write(&out_path, sentinel).is_ok());

        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let path_for_worker = out_path.to_string_lossy().to_string();
        app.brep_jobs.set_worker(Arc::new(move |_spec, _cancel| {
            if let Ok(rx) = release_rx.lock() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
            Ok(BrepJobOutcome::ExportStl {
                cmd: "export.stl",
                bytes: vec![99u8; 84],
                meta: json!({"status": "ok", "triangles_count": 0}),
                unit_code: 4,
                unit_name: "Millimeters",
                save_in_doc: true,
                path: Some(path_for_worker.clone()),
                solids_count: 1,
                is_export_cmd: false,
                echo_summary: false,
            })
        }));

        assert!(app.run("export.stl", json!({"handle": sub, "path": out_path.to_string_lossy(), "unit": "mm", "save_units": true})).is_ok());
        assert!(app.brep_jobs.request_cancel());
        let _ = release_tx.send(());
        wait_until_idle(&mut app, &ctx);

        assert_eq!(std::fs::read(&out_path).ok().as_deref(), Some(sentinel.as_slice()));
        assert_eq!(app.session.doc().map(|d| d.header.i64("INSUNITS", 0)).unwrap_or(-1), 0);
        let _ = std::fs::remove_file(&out_path);
    }

    #[test]
    fn warm_full_key_with_evicted_prefix_still_defers_mirror_off_gui_thread() {
        let _cache_guard = lock_cache();
        // Regression for Blocker #1b: when a transformed boolean solid has its full key warm
        // in the LRU while its boolean prefix was evicted, appending a new transform (`solid.mirror`)
        // must still detect the cold prefix, compute & pin off-thread, and run 0 GUI kernel evals.
        let (mut app, b1, b2) = make_app_with_two_boxes(71.0);
        let ctx = egui::Context::default();
        cadcraft_engine::brep_async::clear_recipe_cache();
        app.session.defer_cold_brep = false;
        let sub = app
            .session
            .execute("solid.subtract", &json!({"target": b1, "tool": b2, "delete_operands": true}))
            .ok()
            .and_then(|v| v["handle"].as_str().map(str::to_string))
            .unwrap_or_default();
        assert!(app.session.execute("solid.translate", &json!({"handle": sub, "delta": [1.0, 0.0, 0.0]})).is_ok());

        // Evict the older boolean prefix while keeping the newer transformed full key warm by
        // evaluating 15 distinct filler booleans (LRU capacity = 16: prefix evicted, full key stays!).
        for i in 0..15 {
            let ox = 7200.0 + (i as f64) * 40.0;
            let f1 = app
                .session
                .execute("solid.box", &json!({"origin": [ox, 0.0, 0.0], "size": [10.0, 10.0, 10.0]}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            let f2 = app
                .session
                .execute("solid.box", &json!({"origin": [ox + 5.0, -1.0, -1.0], "size": [10.0, 12.0, 12.0]}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            let _ = app.session.execute("solid.subtract", &json!({"target": f1, "tool": f2, "delete_operands": true}));
        }
        app.session.defer_cold_brep = true;

        let worker_runs = Arc::new(AtomicUsize::new(0));
        let worker_runs_w = Arc::clone(&worker_runs);
        app.brep_jobs.set_worker(Arc::new(move |spec, cancel| {
            worker_runs_w.fetch_add(1, Ordering::SeqCst);
            execute_job(spec, cancel)
        }));

        let gui_evals_before = cadcraft_engine::brep_async::thread_boolean_kernel_eval_count();
        let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
        app = app.with_control(ctrl_rx);
        let (req, pending) = ControlRequest::new(
            "engine.execute",
            json!({"command": "solid.mirror", "params": {"handle": sub, "origin": [0, 0, 0], "normal": [1, 0, 0], "copy": true}}),
        );
        let _ = ctrl_tx.send(req);
        pump_frame(&mut app, &ctx);
        wait_until_idle(&mut app, &ctx);

        let resp = pending.wait(Duration::from_secs(5));
        assert_eq!(resp["ok"], true, "solid.mirror after prefix eviction failed: {resp}");
        assert_eq!(worker_runs.load(Ordering::SeqCst), 1, "must defer off-thread when boolean prefix is evicted");
        assert_eq!(
            cadcraft_engine::brep_async::thread_boolean_kernel_eval_count(),
            gui_evals_before,
            "GUI thread must run 0 truck_shapeops evals on mirror commit"
        );
    }

    #[test]
    fn mixed_warm_cold_two_prefix_and_full_lru_transforms_do_zero_gui_kernel_evals() {
        let _cache_guard = lock_cache();
        // Regressions for R2/R3 #1:
        // (a) Mixed warm+cold selection (A warm, B cold) pins BOTH so clearing LRU after worker
        //     still performs 0 GUI kernel evals.
        {
            let mut app = CadApp::new(Session::new(), Services::default());
            let ctx = egui::Context::default();
            app.session.defer_cold_brep = false;
            let make_sub = |s: &mut Session, ox: f64| -> String {
                let a = s
                    .execute("solid.box", &json!({"origin": [ox, 0.0, 0.0], "size": [10.0, 10.0, 10.0]}))
                    .ok()
                    .and_then(|v| v["handle"].as_str().map(str::to_string))
                    .unwrap_or_default();
                let b = s
                    .execute("solid.box", &json!({"origin": [ox + 5.0, -1.0, -1.0], "size": [10.0, 12.0, 12.0]}))
                    .ok()
                    .and_then(|v| v["handle"].as_str().map(str::to_string))
                    .unwrap_or_default();
                s.execute("solid.subtract", &json!({"target": a, "tool": b, "delete_operands": true}))
                    .ok()
                    .and_then(|v| v["handle"].as_str().map(str::to_string))
                    .unwrap_or_default()
            };
            let cold_h = make_sub(&mut app.session, 8100.0);
            cadcraft_engine::brep_async::clear_recipe_cache();
            let warm_h = make_sub(&mut app.session, 8200.0);
            app.session.defer_cold_brep = true;

            app.brep_jobs.set_worker(Arc::new(|spec, cancel| {
                let res = execute_job(spec, cancel);
                cadcraft_engine::brep_async::clear_recipe_cache();
                res
            }));
            let gui_before = cadcraft_engine::brep_async::thread_boolean_kernel_eval_count();
            let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
            app = app.with_control(ctrl_rx);
            let (req, pending) =
                ControlRequest::new("engine.execute", json!({"command": "move", "params": {"handles": [warm_h, cold_h], "delta": [3.0, 0.0]}}));
            let _ = ctrl_tx.send(req);
            pump_frame(&mut app, &ctx);
            wait_until_idle(&mut app, &ctx);
            assert_eq!(pending.wait(Duration::from_secs(5))["ok"], true);
            assert_eq!(
                cadcraft_engine::brep_async::thread_boolean_kernel_eval_count(),
                gui_before,
                "mixed warm+cold selection must do 0 GUI kernel evals"
            );
        }

        // (b) Two-boolean-prefix solid whose 2nd boolean is warm while 1st prefix was evicted.
        {
            let mut app = CadApp::new(Session::new(), Services::default());
            let ctx = egui::Context::default();
            app.session.defer_cold_brep = false;
            let b1 = app
                .session
                .execute("solid.box", &json!({"origin": [8300.0, 0.0, 0.0], "size": [20.0, 10.0, 10.0]}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            let b2 = app
                .session
                .execute("solid.box", &json!({"origin": [8305.0, 5.0, -1.0], "size": [4.0, 6.0, 12.0]}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            let b3 = app
                .session
                .execute("solid.box", &json!({"origin": [8312.0, 5.0, -1.0], "size": [4.0, 6.0, 12.0]}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            let s1 = app
                .session
                .execute("solid.subtract", &json!({"target": b1, "tool": b2, "delete_operands": true}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            let s2 = app
                .session
                .execute("solid.subtract", &json!({"target": s1, "tool": b3, "delete_operands": true}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            // Evict the 1st boolean prefix while keeping the 2nd boolean key warm (15 fillers).
            for i in 0..15 {
                let ox = 8400.0 + (i as f64) * 30.0;
                let f1 = app
                    .session
                    .execute("solid.box", &json!({"origin": [ox, 0.0, 0.0], "size": [10.0, 10.0, 10.0]}))
                    .ok()
                    .and_then(|v| v["handle"].as_str().map(str::to_string))
                    .unwrap_or_default();
                let f2 = app
                    .session
                    .execute("solid.box", &json!({"origin": [ox + 5.0, -1.0, -1.0], "size": [10.0, 12.0, 12.0]}))
                    .ok()
                    .and_then(|v| v["handle"].as_str().map(str::to_string))
                    .unwrap_or_default();
                let _ = app.session.execute("solid.subtract", &json!({"target": f1, "tool": f2, "delete_operands": true}));
            }
            app.session.defer_cold_brep = true;
            let gui_before = cadcraft_engine::brep_async::thread_boolean_kernel_eval_count();
            let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
            app = app.with_control(ctrl_rx);
            let (req, pending) =
                ControlRequest::new("engine.execute", json!({"command": "solid.translate", "params": {"handle": s2, "delta": [1.0, 0.0, 0.0]}}));
            let _ = ctrl_tx.send(req);
            pump_frame(&mut app, &ctx);
            wait_until_idle(&mut app, &ctx);
            assert_eq!(pending.wait(Duration::from_secs(5))["ok"], true);
            assert_eq!(
                cadcraft_engine::brep_async::thread_boolean_kernel_eval_count(),
                gui_before,
                "two-prefix boolean solid with evicted first prefix must do 0 GUI kernel evals"
            );
        }

        // (c) Full 16-entry LRU with A and B both warm (B oldest) must not self-evict B during MOVE.
        {
            let mut app = CadApp::new(Session::new(), Services::default());
            app.session.defer_cold_brep = false;
            let make_sub = |s: &mut Session, ox: f64| -> String {
                let a = s
                    .execute("solid.box", &json!({"origin": [ox, 0.0, 0.0], "size": [10.0, 10.0, 10.0]}))
                    .ok()
                    .and_then(|v| v["handle"].as_str().map(str::to_string))
                    .unwrap_or_default();
                let b = s
                    .execute("solid.box", &json!({"origin": [ox + 5.0, -1.0, -1.0], "size": [10.0, 12.0, 12.0]}))
                    .ok()
                    .and_then(|v| v["handle"].as_str().map(str::to_string))
                    .unwrap_or_default();
                s.execute("solid.subtract", &json!({"target": a, "tool": b, "delete_operands": true}))
                    .ok()
                    .and_then(|v| v["handle"].as_str().map(str::to_string))
                    .unwrap_or_default()
            };
            cadcraft_engine::brep_async::clear_recipe_cache();
            let oldest_b = make_sub(&mut app.session, 8900.0);
            let target_a = make_sub(&mut app.session, 8950.0);
            for i in 0..14 {
                let _ = make_sub(&mut app.session, 9000.0 + (i as f64) * 30.0);
            }
            let a_h = Handle::parse_hex(&target_a).unwrap_or(Handle(0));
            let b_h = Handle::parse_hex(&oldest_b).unwrap_or(Handle(0));
            let bbox_min_x = |s: &Session, h: Handle| -> f64 {
                match s.doc().ok().and_then(|d| d.entity(h)).map(|e| &e.kind) {
                    Some(EntityKind::Solid3d(sol)) => sol.bbox.min.x,
                    _ => f64::NAN,
                }
            };
            let a_x0 = bbox_min_x(&app.session, a_h);
            let b_x0 = bbox_min_x(&app.session, b_h);
            app.session.defer_cold_brep = true;
            let gui_before = cadcraft_engine::brep_async::thread_boolean_kernel_eval_count();
            let res = app.run("move", json!({"handles": [target_a, oldest_b], "delta": [2.0, 0.0]}));
            assert!(res.is_ok(), "hot move failed: {res:?}");
            assert_eq!(
                res.as_ref().ok().and_then(|v| v["deferred"].as_bool()),
                None,
                "warm full-LRU move must finish synchronously without deferring"
            );
            assert!(app.brep_jobs.active.is_none() && app.session.pending_brep_job.is_none());
            assert!((bbox_min_x(&app.session, a_h) - (a_x0 + 2.0)).abs() < 1e-6, "target_a must move by +2");
            assert!((bbox_min_x(&app.session, b_h) - (b_x0 + 2.0)).abs() < 1e-6, "oldest_b must move by +2");
            assert_eq!(
                cadcraft_engine::brep_async::thread_boolean_kernel_eval_count(),
                gui_before,
                "hot multi-solid move with full 16-entry LRU must pin prefixes and do 0 GUI kernel evals"
            );

            // (d) R3 #1: Atomic capture under LRU mutex survives full global LRU eviction between
            //     preflight and execution with 0 GUI kernel evals.
            app.session.defer_cold_brep = false;
            let warm_d = make_sub(&mut app.session, 9800.0);
            let d_h = Handle::parse_hex(&warm_d).unwrap_or(Handle(0));
            let d_x0 = bbox_min_x(&app.session, d_h);
            app.session.defer_cold_brep = true;
            let params = json!({"handles": [warm_d], "delta": [3.0, 0.0]});
            let prep = cadcraft_engine::brep_async::try_prepare_or_pin_command(&app.session, "move", &params);
            let pinned = match prep {
                Ok(cadcraft_engine::brep_async::PreparedCommand::RunPinned(p)) => p,
                other => panic!("expected RunPinned for warm solid, got {other:?}"),
            };
            // Simulate a concurrent worker wiping the entire global LRU right before execution!
            cadcraft_engine::brep_async::clear_recipe_cache();
            let gui_before_evict = cadcraft_engine::brep_async::thread_boolean_kernel_eval_count();
            let exec_res = cadcraft_engine::brep_async::with_pinned_recipes(pinned, || app.session.execute("move", &params));
            assert!(exec_res.is_ok(), "pinned execution after concurrent eviction failed: {exec_res:?}");
            assert!((bbox_min_x(&app.session, d_h) - (d_x0 + 3.0)).abs() < 1e-6, "warm_d must move by +3");
            assert_eq!(
                cadcraft_engine::brep_async::thread_boolean_kernel_eval_count(),
                gui_before_evict,
                "atomic pin must survive concurrent LRU eviction with 0 GUI kernel evals"
            );
        }
    }

    #[test]
    fn compound_late_failure_rolls_back_atomically_and_mocoro_locked_copy_and_continuations_work() {
        let _cache_guard = lock_cache();
        // (a) R2 #2 & R3 #2: MOCORO JSON late failure preserves exact doc Arc, undo/redo contents,
        //     marks, `UNDO Control One`, and full-capacity `MAX_UNDO` stack on both cold and hot paths.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(95.0);
            let ctx = egui::Context::default();
            app.session.defer_cold_brep = false;
            let sub = app
                .session
                .execute("solid.subtract", &json!({"target": b1, "tool": b2, "delete_operands": true}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            // Seed a prior undo step, a redo entry, and an UNDO Mark.
            assert!(app.session.execute("line", &json!({"points": [[0, 0], [1, 0]]})).is_ok());
            assert!(app.session.execute("line", &json!({"points": [[0, 1], [1, 1]]})).is_ok());
            assert!(app.session.execute("undo", &json!({"count": 1})).is_ok());
            assert!(app.session.execute("undo", &json!({"mode": "mark"})).is_ok());
            assert!(app.session.state().map(|st| !st.undo.is_empty() && !st.redo.is_empty()).unwrap_or(false));

            // (a1) Cold path late error restores exact doc, undo, redo, and marks.
            app.session.defer_cold_brep = true;
            cadcraft_engine::brep_async::clear_recipe_cache();
            let snap_before = app
                .session
                .state()
                .ok()
                .map(|st| (st.doc.clone(), st.undo.len(), st.undo.last().map(|u| u.doc.clone()), st.redo.len(), st.undo_ctl.marks.clone()));
            let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
            app = app.with_control(ctrl_rx);
            let bad_mocoro = json!({
                "handles": [sub],
                "base": [0, 0],
                "ops": [{"move": [1, 0]}, {"move": [1e100, 0]}]
            });
            let (req, pending) = ControlRequest::new("engine.execute", json!({"command": "mocoro", "params": bad_mocoro}));
            let _ = ctrl_tx.send(req);
            pump_frame(&mut app, &ctx);
            wait_until_idle(&mut app, &ctx);
            let resp = pending.wait(Duration::from_secs(5));
            assert_eq!(resp["ok"], false, "overflowing second mocoro op must fail");
            let st = app.session.state().ok();
            let (d0, ulen0, ulast0, rlen0, marks0) = snap_before.unwrap_or_else(|| panic!("state missing"));
            assert!(st.is_some_and(|s| {
                Arc::ptr_eq(&s.doc, &d0)
                    && s.undo.len() == ulen0
                    && s.undo.last().zip(ulast0.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(&a.doc, b))
                    && s.redo.len() == rlen0
                    && s.undo_ctl.marks == marks0
            }));

            // (a2) Hot path late error (cache is now warm!) also leaves 0 spurious undo entries,
            //      preserves redo, and preserves `doc_mutation_gen`.
            let gen_before_hot = app.session.state().map(|s| s.doc_mutation_gen).unwrap_or(0);
            let hot_err = app.session.execute("mocoro", &bad_mocoro);
            assert!(hot_err.is_err(), "hot overflowing mocoro must fail");
            let st2 = app.session.state().ok();
            assert!(st2.is_some_and(|s| {
                Arc::ptr_eq(&s.doc, &d0)
                    && s.undo.len() == ulen0
                    && s.redo.len() == rlen0
                    && s.undo_ctl.marks == marks0
                    && s.doc_mutation_gen == gen_before_hot
            }));

            // (a3) `UNDO Control One`: prior undo entry must survive late failure (both hot & cold).
            assert!(app.session.execute("undo", &json!({"mode": "control", "control": "one"})).is_ok());
            assert!(app.session.execute("line", &json!({"points": [[2, 0], [3, 0]]})).is_ok());
            let prior_one_doc = app.session.state().ok().and_then(|s| s.undo.first().map(|u| u.doc.clone()));
            let cur_one_doc = app.session.state().ok().map(|s| s.doc.clone());
            assert!(app.session.execute("mocoro", &bad_mocoro).is_err());
            assert!(app.session.state().is_ok_and(|s| {
                s.undo.len() == 1
                    && prior_one_doc.as_ref().is_some_and(|p| Arc::ptr_eq(&s.undo[0].doc, p))
                    && cur_one_doc.as_ref().is_some_and(|c| Arc::ptr_eq(&s.doc, c))
            }));

            // (a4) Full-capacity `MAX_UNDO` stack with mark & group: oldest entry & marks must not shift.
            assert!(app.session.execute("undo", &json!({"mode": "control", "control": "all"})).is_ok());
            if let Ok(st_mut) = app.session.state_mut() {
                let fill_doc = st_mut.doc.clone();
                st_mut.undo.clear();
                for i in 0..cadcraft_engine::undoctl::MAX_UNDO {
                    st_mut.undo.push(cadcraft_engine::Snapshot { label: format!("step-{i}"), doc: fill_doc.clone(), selection: Vec::new() });
                }
                st_mut.undo_ctl.marks = vec![10, 500];
                st_mut.undo_ctl.group = Some(100);
            }
            cadcraft_engine::brep_async::clear_recipe_cache();
            let (req_full, pend_full) = ControlRequest::new("engine.execute", json!({"command": "mocoro", "params": bad_mocoro}));
            let _ = ctrl_tx.send(req_full);
            pump_frame(&mut app, &ctx);
            wait_until_idle(&mut app, &ctx);
            assert_eq!(pend_full.wait(Duration::from_secs(5))["ok"], false);
            assert!(app.session.state().is_ok_and(|s| {
                s.undo.len() == cadcraft_engine::undoctl::MAX_UNDO
                    && s.undo.first().is_some_and(|u| u.label == "step-0")
                    && s.undo_ctl.marks == vec![10, 500]
                    && s.undo_ctl.group == Some(100)
            }));
        }

        // (b) R2 #3: MOCORO `{"copy": [10, 0]}` on a cold solid on a locked layer defers off-thread.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(96.0);
            let ctx = egui::Context::default();
            app.session.defer_cold_brep = false;
            let sub = app
                .session
                .execute("solid.subtract", &json!({"target": b1, "tool": b2, "delete_operands": true}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            let _ = app.session.execute("layer", &json!({"action": "lock", "name": "0"}));
            app.session.defer_cold_brep = true;
            cadcraft_engine::brep_async::clear_recipe_cache();

            let worker_runs = Arc::new(AtomicUsize::new(0));
            let worker_runs_w = Arc::clone(&worker_runs);
            app.brep_jobs.set_worker(Arc::new(move |spec, cancel| {
                worker_runs_w.fetch_add(1, Ordering::SeqCst);
                execute_job(spec, cancel)
            }));
            let gui_before = cadcraft_engine::brep_async::thread_boolean_kernel_eval_count();
            let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
            app = app.with_control(ctrl_rx);
            let (req, pending) = ControlRequest::new(
                "engine.execute",
                json!({"command": "mocoro", "params": {"handles": [sub], "base": [0, 0], "ops": [{"copy": [20, 0]}]}}),
            );
            let _ = ctrl_tx.send(req);
            pump_frame(&mut app, &ctx);
            wait_until_idle(&mut app, &ctx);
            let resp = pending.wait(Duration::from_secs(5));
            assert_eq!(resp["ok"], true, "locked-layer mocoro copy failed: {resp}");
            assert_eq!(worker_runs.load(Ordering::SeqCst), 1);
            assert_eq!(cadcraft_engine::brep_async::thread_boolean_kernel_eval_count(), gui_before);
        }

        // (c) R2 #4 & R3 #4: Interactive COPY and MOCORO preserve a single undo transaction and
        //     never overwrite an interactive prompt started while computing.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(97.0);
            let ctx = egui::Context::default();
            app.session.defer_cold_brep = false;
            let sub = app
                .session
                .execute("solid.subtract", &json!({"target": b1, "tool": b2, "delete_operands": true}))
                .ok()
                .and_then(|v| v["handle"].as_str().map(str::to_string))
                .unwrap_or_default();
            let sub_h = Handle::parse_hex(&sub).unwrap_or(Handle(0));
            app.session.defer_cold_brep = true;
            cadcraft_engine::brep_async::clear_recipe_cache();

            // (c1) 2-step interactive COPY (copy #1 cold -> copy #2 warm -> Enter) records 1 single undo step.
            let undo_before_copy = app.session.state().map(|s| s.undo.len()).unwrap_or(0);
            app.start("copy");
            let _ = app.session.input(cadcraft_engine::Input::Pick(vec![sub_h]));
            let _ = app.session.input(cadcraft_engine::Input::Enter);
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(0.0, 0.0)));
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(25.0, 0.0)));
            let _ = app.launch_pending_brep_job();
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 2);
            assert_eq!(app.session.running.as_ref().map(|r| r.id.as_str()), Some("copy"), "COPY must resume prompt");
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(50.0, 0.0)));
            let _ = app.session.input(cadcraft_engine::Input::Enter);
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 3);
            assert_eq!(app.session.state().map(|s| s.undo.len()).unwrap_or(999), undo_before_copy + 1, "2-step COPY must record 1 undo step");
            assert!(app.session.execute("undo", &json!({"count": 1})).is_ok());
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 1, "single global UNDO must revert both copies");

            // (c1b) R4 #4: Two consecutive COLD COPY steps (cold #1 -> clear LRU -> cold #2 -> Enter)
            //       preserve the original transaction snapshot and record 1 single undo step.
            cadcraft_engine::brep_async::clear_recipe_cache();
            let doc_before_cc = app.session.state().ok().map(|s| s.doc.clone());
            let undo_before_cc = app.session.state().map(|s| s.undo.len()).unwrap_or(0);
            app.start("copy");
            let _ = app.session.input(cadcraft_engine::Input::Pick(vec![sub_h]));
            let _ = app.session.input(cadcraft_engine::Input::Enter);
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(0.0, 0.0)));
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(20.0, 0.0)));
            assert!(app.launch_pending_brep_job().is_some(), "COPY step #1 must defer cold");
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 2);
            assert_eq!(app.session.running.as_ref().map(|r| r.id.as_str()), Some("copy"));
            // Evict LRU before step #2 so step #2 is also deferred cold!
            cadcraft_engine::brep_async::clear_recipe_cache();
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(40.0, 0.0)));
            assert!(app.launch_pending_brep_job().is_some(), "COPY step #2 must defer cold");
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 3);
            assert_eq!(app.session.running.as_ref().map(|r| r.id.as_str()), Some("copy"));
            let _ = app.session.input(cadcraft_engine::Input::Enter);
            assert_eq!(
                app.session.state().map(|s| s.undo.len()).unwrap_or(999),
                undo_before_cc + 1,
                "cold -> cold COPY must record exactly 1 global undo step"
            );
            assert!(app.session.execute("undo", &json!({"count": 1})).is_ok());
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 1, "single UNDO must revert both cold copies");
            assert!(
                doc_before_cc.as_ref().is_some_and(|d| app.session.state().is_ok_and(|s| Arc::ptr_eq(&s.doc, d))),
                "single UNDO after cold->cold COPY must restore original Drawing Arc"
            );

            // (c2) Interactive MOCORO: cold Move #1 -> clear LRU -> cold Move #2 -> internal Undo x2
            //      -> eXit leaves 0 global undo entries and restores original geometry.
            let x_of = |s: &Session, h: Handle| -> f64 {
                match s.doc().ok().and_then(|d| d.entity(h)).map(|e| &e.kind) {
                    Some(EntityKind::Solid3d(sol)) => sol.bbox.min.x,
                    _ => f64::NAN,
                }
            };
            let orig_x = x_of(&app.session, sub_h);
            let undo_before_mocoro = app.session.state().map(|s| s.undo.len()).unwrap_or(0);
            cadcraft_engine::brep_async::clear_recipe_cache();
            app.start("mocoro");
            let _ = app.session.input(cadcraft_engine::Input::Pick(vec![sub_h]));
            let _ = app.session.input(cadcraft_engine::Input::Enter);
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(0.0, 0.0)));
            let _ = app.session.input(cadcraft_engine::Input::Keyword("Move".into()));
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(5.0, 0.0)));
            assert!(app.launch_pending_brep_job().is_some());
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.running.as_ref().map(|r| r.id.as_str()), Some("mocoro"), "MOCORO must resume prompt");
            assert!((x_of(&app.session, sub_h) - (orig_x + 5.0)).abs() < 1e-6, "cold MOCORO Move #1 must apply");
            // Second consecutive cold Move after evicting LRU!
            cadcraft_engine::brep_async::clear_recipe_cache();
            let _ = app.session.input(cadcraft_engine::Input::Keyword("Move".into()));
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(12.0, 0.0)));
            assert!(app.launch_pending_brep_job().is_some(), "MOCORO Move #2 must defer cold");
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.running.as_ref().map(|r| r.id.as_str()), Some("mocoro"));
            assert!((x_of(&app.session, sub_h) - (orig_x + 12.0)).abs() < 1e-6, "cold MOCORO Move #2 must apply");
            let _ = app.session.input(cadcraft_engine::Input::Keyword("Undo".into()));
            assert!((x_of(&app.session, sub_h) - (orig_x + 5.0)).abs() < 1e-6, "internal Undo #1 must restore Move #1");
            let _ = app.session.input(cadcraft_engine::Input::Keyword("Undo".into()));
            assert!((x_of(&app.session, sub_h) - orig_x).abs() < 1e-6, "internal Undo #2 must restore original geometry");
            let _ = app.session.input(cadcraft_engine::Input::Keyword("eXit".into()));
            assert!(app.session.running.is_none());
            assert_eq!(
                app.session.state().map(|s| s.undo.len()).unwrap_or(999),
                undo_before_mocoro,
                "cold -> cold MOCORO followed by 2 internal Undos + eXit must push 0 global undo steps"
            );

            // (c3) Starting LINE while cold COPY is running must NOT be overwritten by COPY continuation.
            cadcraft_engine::brep_async::clear_recipe_cache();
            let (release_tx, release_rx) = channel::<()>();
            let release_rx = Arc::new(Mutex::new(release_rx));
            app.brep_jobs.set_worker(Arc::new(move |spec, cancel| {
                if let Ok(rx) = release_rx.lock() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                execute_job(spec, cancel)
            }));
            app.start("copy");
            let _ = app.session.input(cadcraft_engine::Input::Pick(vec![sub_h]));
            let _ = app.session.input(cadcraft_engine::Input::Enter);
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(0.0, 0.0)));
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(15.0, 0.0)));
            assert!(app.launch_pending_brep_job().is_some());
            app.start("line");
            assert_eq!(app.session.running.as_ref().map(|r| r.id.as_str()), Some("line"));
            let _ = release_tx.send(());
            wait_until_idle(&mut app, &ctx);
            assert_eq!(
                app.session.running.as_ref().map(|r| r.id.as_str()),
                Some("line"),
                "deferred COPY continuation must never overwrite an active LINE prompt"
            );
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 1, "stale COPY must not mutate drawing while LINE is active");
            app.session.cancel();
            app.session.set_selection(Vec::new());

            // (c4) R5 #4: Interleaved `UNDO Control None` over the control channel while a 2nd cold
            //      COPY step is in flight must NOT be reverted by restoring provisional history.
            app.brep_jobs.set_worker(Arc::new(execute_job));
            cadcraft_engine::brep_async::clear_recipe_cache();
            app.start("copy");
            let _ = app.session.input(cadcraft_engine::Input::Pick(vec![sub_h]));
            let _ = app.session.input(cadcraft_engine::Input::Enter);
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(0.0, 0.0)));
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(15.0, 0.0)));
            assert!(app.launch_pending_brep_job().is_some(), "COPY step #1 must defer cold");
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 2);
            assert_eq!(app.session.running.as_ref().map(|r| r.id.as_str()), Some("copy"));

            // Hold step #2 worker while sending `UNDO Control None` over the control channel.
            let (rel2_tx, rel2_rx) = channel::<()>();
            let rel2_rx = Arc::new(Mutex::new(rel2_rx));
            let started2 = Arc::new(Barrier::new(2));
            let started2_w = Arc::clone(&started2);
            app.brep_jobs.set_worker(Arc::new(move |spec, cancel| {
                started2_w.wait();
                if let Ok(rx) = rel2_rx.lock() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                execute_job(spec, cancel)
            }));
            cadcraft_engine::brep_async::clear_recipe_cache();
            let _ = app.session.input(cadcraft_engine::Input::Point(cadcraft_geom::Vec2::new(30.0, 0.0)));
            assert!(app.launch_pending_brep_job().is_some(), "COPY step #2 must defer cold");
            started2.wait();

            let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
            app = app.with_control(ctrl_rx);
            let (undo_req, undo_pend) =
                ControlRequest::new("engine.execute", json!({"command": "undo", "params": {"mode": "control", "control": "none"}}));
            let _ = ctrl_tx.send(undo_req);
            pump_frame(&mut app, &ctx);
            let undo_resp = undo_pend.wait(Duration::from_secs(2));
            assert_eq!(undo_resp["ok"], true, "interleaved UNDO Control None must succeed: {undo_resp}");
            assert!(
                app.session
                    .state()
                    .is_ok_and(|s| { s.undo_ctl.control == cadcraft_engine::undoctl::Control::None && s.undo.is_empty() && s.redo.is_empty() })
            );

            let _ = rel2_tx.send(());
            wait_until_idle(&mut app, &ctx);
            assert!(
                app.session
                    .state()
                    .is_ok_and(|s| { s.undo_ctl.control == cadcraft_engine::undoctl::Control::None && s.undo.is_empty() && s.redo.is_empty() }),
                "stale COPY step #2 must not revert interleaved UNDO Control None or restore cleared history"
            );
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), 2, "stale COPY step #2 must be discarded without mutating doc");
            assert!(app.session.running.is_none(), "stale COPY step #2 must not reinstall prompt");
        }
    }

    #[test]
    fn implicit_null_params_freeze_selection_and_control_reports_only_own_job() {
        let _cache_guard = lock_cache();
        // R2 #3 (Value::Null freezes selection) & R2/R3 #7 (cmdline.input & ui.menu.invoke job reporting).
        let (mut app, b1, b2) = make_app_with_two_boxes(98.0);
        let ctx = egui::Context::default();
        app.session.defer_cold_brep = false;
        let sub = app
            .session
            .execute("solid.subtract", &json!({"target": b1, "tool": b2, "delete_operands": true}))
            .ok()
            .and_then(|v| v["handle"].as_str().map(str::to_string))
            .unwrap_or_default();
        let sub_h = Handle::parse_hex(&sub).unwrap_or(Handle(0));
        let other_box = app
            .session
            .execute("solid.box", &json!({"origin": [500.0, 0.0, 0.0], "size": [2.0, 2.0, 2.0]}))
            .ok()
            .and_then(|v| v["handle"].as_str().map(str::to_string))
            .unwrap_or_default();
        let other_h = Handle::parse_hex(&other_box).unwrap_or(Handle(0));
        app.session.defer_cold_brep = true;
        cadcraft_engine::brep_async::clear_recipe_cache();

        let (release_tx, release_rx) = channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let started = Arc::new(Barrier::new(2));
        let started_w = Arc::clone(&started);
        app.brep_jobs.set_worker(Arc::new(move |spec, cancel| {
            started_w.wait();
            if let Ok(rx) = release_rx.lock() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
            execute_job(spec, cancel)
        }));

        // Launch arrayrect with Value::Null and implicit selection = [sub_h].
        app.session.set_selection(vec![sub_h]);
        let r = app.run("arrayrect", Value::Null);
        assert!(r.is_ok());
        assert_eq!(r.as_ref().ok().and_then(|v| v["deferred"].as_bool()), Some(true));
        started.wait();

        // While worker is running, send unrelated cmdline.input AND ui.menu.invoke (must NOT falsely attach brepJob!).
        let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
        app = app.with_control(ctrl_rx);
        let (cmd_req, cmd_pending) = ControlRequest::new("cmdline.input", json!({"text": ""}));
        let _ = ctrl_tx.send(cmd_req);
        pump_frame(&mut app, &ctx);
        let cmd_resp = cmd_pending.wait(Duration::from_secs(2));
        assert_eq!(cmd_resp["ok"], true, "cmdline.input must succeed: {cmd_resp}");
        assert!(cmd_resp["result"].is_object());
        assert!(
            cmd_resp["result"].get("brepJob").is_none(),
            "cmdline.input that did not launch a job must not attach an unrelated active brepJob: {cmd_resp}"
        );
        let (menu_req, menu_pending) = ControlRequest::new("ui.menu.invoke", json!({"command": "view.neiso"}));
        let _ = ctrl_tx.send(menu_req);
        pump_frame(&mut app, &ctx);
        let menu_resp = menu_pending.wait(Duration::from_secs(2));
        assert_eq!(menu_resp["ok"], true, "ui.menu.invoke must succeed: {menu_resp}");
        assert!(menu_resp["result"].is_object());
        assert!(
            menu_resp["result"].get("brepJob").is_none(),
            "ui.menu.invoke that did not launch a job must not attach an unrelated active brepJob: {menu_resp}"
        );

        // Change selection while worker runs; commit must still act on frozen `sub_h`, not `other_h`.
        app.session.set_selection(vec![other_h]);
        let _ = release_tx.send(());
        wait_until_idle(&mut app, &ctx);
        assert!(app.session.doc().ok().and_then(|d| d.entity(sub_h)).is_none(), "frozen sub_h must have been arrayed");
        assert!(
            matches!(app.session.doc().ok().and_then(|d| d.entity(other_h)).map(|e| &e.kind), Some(EntityKind::Solid3d(_))),
            "reselected other_h must remain untouched"
        );
    }

    #[test]
    fn bedit_and_layout_space_transitions_discard_stale_result() {
        // R2/R3/R4 #6: direct tests for layout switch, BEDIT round-trip, MSPACE/PSPACE, and unlocked
        // viewport camera edit — verifying state transitions, persisted viewport camera mutation,
        // and the exact newly-appended `B-Rep result discarded:` diagnostic line + cause.
        let has_new_discard_with = |app: &CadApp, log_start: usize, cause_substr: &str| -> bool {
            app.session.log.iter().skip(log_start).any(|l| l.contains("B-Rep result discarded:") && l.to_ascii_lowercase().contains(cause_substr))
        };

        // 1) Layout switch (Model -> Layout1) discards stale result.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(99.0);
            let ctx = egui::Context::default();
            let (release_tx, release_rx) = channel::<()>();
            let release_rx = Arc::new(Mutex::new(release_rx));
            app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
                if let Ok(rx) = release_rx.lock() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(synthetic_solid_outcome(&spec))
            }));
            let before = app.session.doc().map(|d| d.entity_count()).unwrap_or(0);
            assert!(app.run("solid.subtract", json!({"target": b1, "tool": b2})).is_ok());
            assert!(app.run("layout.set", json!({"name": "Layout1"})).is_ok());
            assert_eq!(app.session.state().map(|s| s.space.clone()).ok(), Some(cadcraft_doc::Space::Paper("Layout1".into())));
            let log_start = app.session.log.len();
            let _ = release_tx.send(());
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), before);
            assert!(
                has_new_discard_with(&app, log_start, "context changed"),
                "layout switch must log exact discard cause: {:?}",
                &app.session.log[log_start..]
            );
        }

        // 2) BEDIT enter + BCLOSE without saving discards stale result even though Arc returns.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(100.0);
            let ctx = egui::Context::default();
            let ln = app
                .session
                .execute("line", &json!({"points": [[0, 0], [5, 0]]}))
                .ok()
                .and_then(|v| v["handles"].as_array().and_then(|a| a.first()).and_then(Value::as_str).map(str::to_string))
                .unwrap_or_default();
            assert!(!ln.is_empty());
            assert!(app.session.execute("block", &json!({"name": "TestBlk", "base": [0, 0], "handles": [ln]})).is_ok());

            let (release_tx, release_rx) = channel::<()>();
            let release_rx = Arc::new(Mutex::new(release_rx));
            app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
                if let Ok(rx) = release_rx.lock() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(synthetic_solid_outcome(&spec))
            }));
            let before = app.session.doc().map(|d| d.entity_count()).unwrap_or(0);
            assert!(app.run("solid.subtract", json!({"target": b1, "tool": b2})).is_ok());
            assert!(app.run("bedit", json!({"name": "TestBlk"})).is_ok());
            assert!(app.session.state().is_ok_and(|s| s.block_edit.is_some()));
            assert!(app.run("bclose", json!({"save": false})).is_ok());
            assert!(app.session.state().is_ok_and(|s| s.block_edit.is_none()));
            let log_start = app.session.log.len();
            let _ = release_tx.send(());
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), before);
            assert!(
                has_new_discard_with(&app, log_start, "modified"),
                "BEDIT round-trip must log exact discard cause: {:?}",
                &app.session.log[log_start..]
            );
        }

        // 3) MSPACE -> PSPACE transition inside Layout1 viewport discards stale result.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(101.0);
            let ctx = egui::Context::default();
            assert!(app.run("layout.set", json!({"name": "Layout1"})).is_ok());
            assert!(app.run("mview", json!({"p1": [0, 0], "p2": [100, 100]})).is_ok());
            assert!(app.run("mspace", json!({})).is_ok());
            assert!(app.session.state().is_ok_and(|s| s.mspace.is_some()));

            let (release_tx, release_rx) = channel::<()>();
            let release_rx = Arc::new(Mutex::new(release_rx));
            app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
                if let Ok(rx) = release_rx.lock() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(synthetic_solid_outcome(&spec))
            }));
            let before = app.session.doc().map(|d| d.entity_count()).unwrap_or(0);
            assert!(app.run("solid.subtract", json!({"target": b1, "tool": b2})).is_ok());
            assert!(app.run("pspace", json!({})).is_ok());
            assert!(app.session.state().is_ok_and(|s| s.mspace.is_none()));
            let log_start = app.session.log.len();
            let _ = release_tx.send(());
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), before);
            assert!(
                has_new_discard_with(&app, log_start, "context changed"),
                "MSPACE->PSPACE must log exact discard cause: {:?}",
                &app.session.log[log_start..]
            );
        }

        // 4) Unlocked viewport camera change (`store_view` via `view.set` in MSPACE) mutates the
        //    persisted Viewport entity inside Drawing and discards a stale B-Rep job.
        {
            let (mut app, b1, b2) = make_app_with_two_boxes(102.0);
            let ctx = egui::Context::default();
            assert!(app.run("layout.set", json!({"name": "Layout1"})).is_ok());
            assert!(app.run("mview", json!({"p1": [0, 0], "p2": [100, 100]})).is_ok());
            assert!(app.run("mspace", json!({})).is_ok());
            let vp_handle = app.session.state().ok().and_then(|s| s.mspace).unwrap_or(Handle(0));
            let vp_cam = |s: &Session, h: Handle| -> Option<(cadcraft_geom::Vec2, f64)> {
                match s.doc().ok().and_then(|d| d.entity(h)).map(|e| &e.kind) {
                    Some(EntityKind::Viewport(vp)) => Some((vp.view_center, vp.view_height)),
                    _ => None,
                }
            };
            let cam_before = vp_cam(&app.session, vp_handle);

            let (release_tx, release_rx) = channel::<()>();
            let release_rx = Arc::new(Mutex::new(release_rx));
            app.brep_jobs.set_worker(Arc::new(move |spec, _cancel| {
                if let Ok(rx) = release_rx.lock() {
                    let _ = rx.recv_timeout(Duration::from_secs(5));
                }
                Ok(synthetic_solid_outcome(&spec))
            }));
            let before = app.session.doc().map(|d| d.entity_count()).unwrap_or(0);
            assert!(app.run("solid.subtract", json!({"target": b1, "tool": b2})).is_ok());
            assert!(app.run("view.set", json!({"center": [10.0, 20.0], "height": 50.0})).is_ok());
            let cam_after = vp_cam(&app.session, vp_handle);
            assert!(
                cam_before.is_some() && cam_after.is_some() && cam_after != cam_before,
                "unlocked viewport view.set must persist new camera into Drawing: before={cam_before:?} after={cam_after:?}"
            );
            let log_start = app.session.log.len();
            let _ = release_tx.send(());
            wait_until_idle(&mut app, &ctx);
            assert_eq!(app.session.doc().map(|d| d.entity_count()).unwrap_or(0), before);
            assert!(
                has_new_discard_with(&app, log_start, "modified"),
                "unlocked viewport camera mutation must log exact discard cause: {:?}",
                &app.session.log[log_start..]
            );
        }
    }
}
