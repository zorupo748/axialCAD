//! Phase 3 UI: the bottom operation-history bar of the 3D modeling workspace, driven with real
//! keyboard and pointer events (kittest), not just direct engine calls. Includes the regression
//! tests for the independent audit: document isolation of the open details, live details that
//! follow undo/redo and redo-branch truncation, and file-loaded vs session operations.

use cadcraft_doc::{Common, Drawing, EntityKind, HistoryRecord, Line, Space};
use cadcraft_engine::Session;
use cadcraft_engine::geom::Vec3;
use cadcraft_ui_egui::{CadApp, Services, control, history_bar};
use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::{Queryable, by};
use serde_json::json;

fn make_harness(app: CadApp) -> Harness<'static, CadApp> {
    let mut h = Harness::builder().with_size(vec2(1280.0, 760.0)).build_ui_state(
        |ui, app: &mut CadApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(3);
    h
}

/// A session with two recorded operations, in the 3D modeling workspace.
fn app_3d() -> CadApp {
    let mut s = Session::new();
    s.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).unwrap();
    s.execute("circle", &json!({ "center": [20.0, 0.0], "radius": 3.0 })).unwrap();
    let mut app = CadApp::new(s, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();
    app
}

/// Two documents whose entities share the same handles, in the 3D modeling workspace.
fn app_two_docs() -> CadApp {
    let mut s = Session::empty();
    for name in ["A", "B"] {
        let mut d = Drawing::new_metric();
        d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::X })).unwrap();
        s.open_drawing(d, name, None);
    }
    s.active = 0;
    s.execute("circle", &json!({ "center": [5.0, 5.0], "radius": 2.0 })).unwrap();
    let mut app = CadApp::new(s, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();
    app
}

#[test]
fn the_bar_belongs_to_the_modeling_workspace_only() {
    let mut h = make_harness(app_3d());
    assert!(h.query_by_label("History (2)").is_some(), "the bar lists the two recorded operations");
    assert!(h.query_by_label("1 Line").is_some(), "each operation is a chip");
    assert!(h.query_by_label("2 Circle").is_some());

    // The 2D drafting workspace keeps its layout: no history bar, no object browser.
    h.state_mut().run("ui.workspace.drafting", json!({})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_label("History (2)").is_none(), "the 2D workspace reserves no space for the bar");
    assert!(!h.state().ui.show_model_browser);

    // Back to 3D: the bar returns with the same operations.
    h.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_label("History (2)").is_some());
}

#[test]
fn clicking_a_chip_opens_details_and_locates_the_affected_entities() {
    let mut h = make_harness(app_3d());
    // A camera zoomed far out: locating must frame the line.
    h.state_mut().session.execute("view.set", &json!({ "center": [500.0, 500.0], "height": 2000.0 })).unwrap();
    h.run_steps(2);

    // Opening the dropdown must not move the camera or modify the geometry.
    let revision_before = h.state().session.docs[h.state().session.active].revision;
    let camera_before = h.state().session.camera().height;
    // Real pointer click on the first chip.
    h.get_by_label("1 Line").click();
    h.run_steps(3);
    assert_eq!(h.state().session.docs[h.state().session.active].revision, revision_before, "opening never touches the drawing");
    assert_eq!(h.state().session.camera().height, camera_before, "opening never moves the camera");
    let sel = h.state().history_ui.selected.expect("the chip opens its details");
    let entry = h.state().history_ui.selected_entry().expect("the details resolve the entry").clone();
    assert_eq!(entry.cmd, "line");
    assert_eq!(entry.affected.len(), 1);
    assert_eq!(sel.seq, entry.seq);
    assert!(h.query_by_label("#1 Line").is_some(), "the dropdown is shown, anchored to the chip");

    // Locate frames the still-existing entity.
    h.get_by_label("Locate").click();
    h.run_steps(3);
    assert!(h.state().session.camera().height < 100.0, "locate framed the line: height {}", h.state().session.camera().height);

    // Select selects exactly the affected entities that still exist.
    h.get_by_label("Select").click();
    h.run_steps(3);
    assert_eq!(h.state().session.selection().len(), 1);

    // Pressing the open chip again closes its dropdown.
    h.get_by_label("1 Line").click();
    h.run_steps(2);
    assert!(h.state().history_ui.selected.is_none());
    assert!(h.query_by_label("#1 Line").is_none(), "the dropdown is gone");
}

#[test]
fn locate_skips_entities_that_no_longer_exist() {
    let mut h = make_harness(app_3d());
    let line = h.state().session.doc().unwrap().model.iter().next().unwrap().handle;
    h.get_by_label("1 Line").click();
    h.run_steps(2);
    // Erase the line while its details are open: locating must not fail or select ghosts.
    h.state_mut().session.execute("erase", &json!({ "handles": [line.hex()] })).unwrap();
    h.run_steps(2);
    h.get_by_label("Locate").click();
    h.run_steps(2);
    h.get_by_label("Select").click();
    h.run_steps(2);
    assert!(h.state().session.selection().is_empty(), "erased entities are skipped");
}

#[test]
fn undo_marks_the_chip_and_new_operations_truncate_the_redo_branch() {
    let mut h = make_harness(app_3d());
    h.state_mut().session.undo().unwrap().unwrap();
    h.run_steps(2);
    // The chip stays (with its undone mark), the count is unchanged.
    assert!(h.query_by_label("History (2)").is_some());
    assert!(h.state().session.history().unwrap().entries().last().unwrap().undone);

    // A new operation after the undo replaces the redo branch.
    h.state_mut().session.execute("solid.box", &json!({ "size": [2.0, 2.0, 2.0] })).unwrap();
    h.run_steps(2);
    let cmds: Vec<String> = h.state().session.history().unwrap().entries().iter().map(|e| e.cmd.clone()).collect();
    assert_eq!(cmds, vec!["line", "solid.box"]);
    assert!(h.query_by_label("History (2)").is_some());
}

#[test]
fn the_bar_hides_and_its_choice_persists() {
    let mut h = make_harness(app_3d());
    h.state_mut().run("ui.toggle.historybar", json!({})).unwrap();
    h.run_steps(2);
    assert!(!h.state().ui.show_history_bar);
    assert!(h.query_by_label("History (2)").is_none(), "the hidden bar takes no space");

    // The choice is part of the persisted interface state.
    let saved = serde_json::to_value(&h.state().ui).unwrap();
    let mut app = app_3d();
    app.ui = serde_json::from_value(saved).unwrap();
    let mut h2 = make_harness(app);
    h2.run_steps(2);
    assert!(!h2.state().ui.show_history_bar, "the hidden bar stays hidden after a restart");
    assert!(h2.query_by_label("History (2)").is_none());

    // The View menu command brings it back.
    h2.state_mut().run("ui.toggle.historybar", json!({})).unwrap();
    h2.run_steps(2);
    assert!(h2.state().ui.show_history_bar);
    assert!(h2.query_by_label("History (2)").is_some());
}

#[test]
fn mcp_operations_are_recorded_and_failed_ones_are_not() {
    let mut h = make_harness(app_3d());
    let line = h.state().session.doc().unwrap().model.iter().next().unwrap().handle;

    // An operation that arrives through the control channel (MCP) is recorded like any other.
    let (req, _rx) = control::ControlRequest::new(
        "engine.execute",
        json!({ "command": "properties.set", "params": { "handles": [line.hex()], "name": "ViaMCP" } }),
    );
    let _ = control::handle(h.state_mut(), &egui::Context::default(), &req);
    h.run_steps(3);
    assert!(h.query_by_label("History (3)").is_some(), "the MCP operation added a chip");
    assert!(h.query_by_label("3 Set Properties").is_some());

    // A failed operation adds no chip.
    let (req, _rx) = control::ControlRequest::new("engine.execute", json!({ "command": "circle", "params": { "center": [0, 0], "radius": -1 } }));
    let _ = control::handle(h.state_mut(), &egui::Context::default(), &req);
    h.run_steps(3);
    assert!(h.query_by_label("History (3)").is_some(), "the failed operation added no chip");
}

// ---- Audit regressions ----

/// P0: details opened in document A must never act on document B, even with colliding handles.
#[test]
fn details_are_cancelled_when_switching_documents_with_colliding_handles() {
    let mut h = make_harness(app_two_docs());
    let uid_a = h.state().session.docs[0].uid;
    let uid_b = h.state().session.docs[1].uid;
    assert_ne!(uid_a, uid_b);
    // Both documents' lines share the same handle.
    let ha = h.state().session.docs[0].doc.model.iter().next().unwrap().handle;
    let hb = h.state().session.docs[1].doc.model.iter().next().unwrap().handle;
    assert_eq!(ha, hb, "the two documents collide on handles");

    // Real click on A's operation chip: details open, tied to A.
    h.get_by_label("1 Circle").click();
    h.run_steps(3);
    let sel = h.state().history_ui.selected.expect("details open in A");
    assert_eq!(sel.doc_uid, uid_a);
    assert!(h.query_by_label("#1 Circle").is_some(), "the dropdown is open in A");

    // Switch to document B (real click on its file tab when queryable, else the state change).
    let switched = if let Some(tab) = h.query_by_label("B") {
        tab.click();
        true
    } else {
        h.state_mut().session.active = 1;
        false
    };
    h.run_steps(3);
    assert_eq!(h.state().session.active, 1, "document B is active (tab click: {switched})");

    // The details are cancelled: no window, no selection, and B was never touched.
    assert!(h.state().history_ui.selected.is_none(), "switching documents cancels the details");
    assert!(h.query_by_label("#1 Circle").is_none(), "no dropdown without its document");
    assert!(h.state().session.selection().is_empty());
    let cam_b = h.state().session.camera().height;
    h.run_steps(2);
    assert_eq!(h.state().session.camera().height, cam_b, "B's camera untouched");

    // Second protection: even a forged stale selection cannot act on B.
    let forged = history_bar::HistorySelection { doc_uid: uid_a, seq: sel.seq };
    assert!(!history_bar::run_action(h.state_mut(), forged, history_bar::HistoryAction::Locate));
    assert!(!history_bar::run_action(h.state_mut(), forged, history_bar::HistoryAction::Select));
    assert!(h.state().session.selection().is_empty(), "B's selection untouched");
    assert_eq!(h.state().session.camera().height, cam_b, "B's camera still untouched");

    // Back to A: the details do not resurrect on their own.
    h.state_mut().session.active = 0;
    h.run_steps(3);
    assert!(h.state().history_ui.selected.is_none());
    assert!(h.query_by_label("#1 Circle").is_none(), "no dropdown without its document");
}

/// P0: closing the document that owns the details cancels them too.
#[test]
fn details_are_cancelled_when_their_document_closes() {
    let mut h = make_harness(app_two_docs());
    h.get_by_label("1 Circle").click();
    h.run_steps(3);
    assert!(h.state().history_ui.selected.is_some());
    // Close document A (the active one): B becomes active with a different uid.
    h.state_mut().session.execute("close", &json!({ "index": 0 })).unwrap();
    h.run_steps(3);
    assert!(h.state().history_ui.selected.is_none(), "closing the owner document cancels the details");
    assert!(h.query_by_label("#1 Circle").is_none(), "no dropdown without its document");
}

/// P1: the details follow undo/redo live instead of showing a static copy.
#[test]
fn details_follow_undo_and_redo_live() {
    let mut h = make_harness(app_3d());
    // Open the details of the last operation.
    h.get_by_label("2 Circle").click();
    h.run_steps(3);
    assert!(h.query_by_label("applied").is_some(), "the dropdown header shows the live state");

    // Undo: the same operation's details immediately show the undone state.
    h.state_mut().session.undo().unwrap().unwrap();
    h.run_steps(3);
    assert!(h.state().history_ui.selected.is_some(), "the details stay open on the same operation");
    assert!(h.query_by_label("undone").is_some(), "the dropdown reflects the undo immediately");
    assert!(h.query_by_label("applied").is_none());

    // Redo: back to applied.
    h.state_mut().session.redo().unwrap().unwrap();
    h.run_steps(3);
    assert!(h.query_by_label("applied").is_some(), "the dropdown reflects the redo immediately");
}

/// P1: when redo-branch truncation removes the operation, its details close; sequence numbers
/// never associate the wrong operation afterwards.
#[test]
fn details_close_when_truncation_removes_the_operation() {
    let mut h = make_harness(app_3d());
    h.get_by_label("2 Circle").click();
    h.run_steps(3);
    assert!(h.state().history_ui.selected.is_some());

    // Undo the circle, then a new operation truncates it away.
    h.state_mut().session.undo().unwrap().unwrap();
    h.run_steps(2);
    h.state_mut().session.execute("solid.box", &json!({ "size": [2.0, 2.0, 2.0] })).unwrap();
    h.run_steps(3);
    assert!(h.state().history_ui.selected.is_none(), "the truncated operation's details close");
    assert!(h.query_by_label("#1 Circle").is_none(), "no dropdown without its document");

    // Sequence numbers were not reused: the new operation is #3 and the surviving #1 still
    // resolves to the line, not to anything else.
    let seqs: Vec<u64> = h.state().session.history().unwrap().entries().iter().map(|e| e.seq).collect();
    assert_eq!(seqs, vec![1, 3]);
    h.get_by_label("1 Line").click();
    h.run_steps(3);
    let entry = h.state().history_ui.selected_entry().expect("op 1 still resolves").clone();
    assert_eq!((entry.seq, entry.cmd.as_str()), (1, "line"), "no wrong association after truncation");
    h.get_by_label("3 Box").click();
    h.run_steps(3);
    let entry = h.state().history_ui.selected_entry().expect("op 3 resolves").clone();
    assert_eq!((entry.seq, entry.cmd.as_str()), (3, "solid.box"));
}

/// P1: the details say clearly whether an operation was loaded from the file (no undo snapshot
/// in this session) or performed in this session.
#[test]
fn details_distinguish_file_loaded_from_session_operations() {
    // A drawing that carries a persisted history, as a reopened file would.
    let mut d = Drawing::new_metric();
    d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::X })).unwrap();
    d.history_log = vec![
        HistoryRecord {
            seq: 1,
            cmd: "line".into(),
            summary: "Line".into(),
            affected: vec![],
            undone: false,
            ui_only: false,
            failed: false,
            details: None,
        },
        HistoryRecord {
            seq: 2,
            cmd: "circle".into(),
            summary: "Circle".into(),
            affected: vec![],
            undone: false,
            ui_only: false,
            failed: false,
            details: None,
        },
    ];
    let mut s = Session::empty();
    s.open_drawing(d, "reopened", None);
    // A new operation in this session continues the sequence.
    s.execute("solid.box", &json!({ "size": [2.0, 2.0, 2.0] })).unwrap();
    let mut app = CadApp::new(s, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();
    let mut h = make_harness(app);

    // File-loaded operation: consultable, but clearly without a session snapshot.
    h.get_by_label("1 Line").click();
    h.run_steps(3);
    assert!(h.query_by_label("Loaded from file — no undo snapshot in this session").is_some());
    assert!(h.query_by_label("Session operation — undo/redo available").is_none());
    h.get_by_label("1 Line").click();
    h.run_steps(2);

    // Session operation: no file warning, and the state navigation is offered with its count.
    h.get_by_label("3 Box").click();
    h.run_steps(3);
    assert!(h.query_by_label("Loaded from file — no undo snapshot in this session").is_none());
    assert!(h.query_by_label("Previous state (1)").is_some(), "session operations offer real navigation");
}

#[test]
fn long_histories_stay_light_and_virtualized() {
    let mut report = String::new();
    for n in [10usize, 400, 10_000] {
        let app = if n <= 400 {
            let mut s = Session::new();
            for i in 0..n {
                let x = (i % 50) as f64 * 5.0;
                s.execute("line", &json!({ "points": [[x, 0.0], [x + 1.0, 1.0]] })).unwrap();
            }
            let mut app = CadApp::new(s, Services::default());
            app.run("ui.workspace.modeling3d", json!({})).unwrap();
            app
        } else {
            // 10,000 operations seeded as a persisted log (executing them one by one would be
            // quadratic); the bar must stay light with them all the same.
            let mut d = Drawing::new_metric();
            d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::X })).unwrap();
            d.history_log = (1..=n as u64)
                .map(|seq| HistoryRecord {
                    seq,
                    cmd: "line".into(),
                    summary: "Line".into(),
                    affected: vec![],
                    undone: false,
                    ui_only: false,
                    failed: false,
                    details: None,
                })
                .collect();
            let mut s = Session::empty();
            s.open_drawing(d, "large", None);
            let mut app = CadApp::new(s, Services::default());
            app.run("ui.workspace.modeling3d", json!({})).unwrap();
            app
        };
        let mut h = make_harness(app);
        let t0 = std::time::Instant::now();
        for i in 0..60 {
            h.event(egui::Event::PointerMoved(egui::pos2(700.0 + (i % 40) as f32, 400.0)));
            h.run_steps(1);
        }
        let us = t0.elapsed().as_micros() / 60;
        report.push_str(&format!("{n} operations: {us} us/frame\n"));
        assert!(us < 20_000, "{n} operations: {us} us/frame is too slow");
        // The details of an operation deep in the log still resolve (one scan per change).
        if n == 10_000 {
            let uid = h.state().session.docs[h.state().session.active].uid;
            h.state_mut().history_ui.selected = Some(history_bar::HistorySelection { doc_uid: uid, seq: 9_999 });
            h.run_steps(2);
            let t1 = std::time::Instant::now();
            h.run_steps(30);
            let us_details = t1.elapsed().as_micros() / 30;
            report.push_str(&format!("{n} operations with details open: {us_details} us/frame\n"));
            assert!(h.state().history_ui.selected_entry().is_some(), "the deep operation resolves");
            assert!(us_details < 20_000, "details open: {us_details} us/frame is too slow");
        }
    }
    std::fs::write("/tmp/history-bar-cost.txt", report).unwrap();
}

// ---- Compact family-coloured chips redesign ----

/// The header summarizes the selected operation (sequence, full name, live state) and follows
/// undo/redo like the anchored dropdown does.
#[test]
fn the_header_summarizes_the_selected_operation() {
    let mut h = make_harness(app_3d());
    assert!(h.query_by_label("#2 Circle — applied").is_none(), "no selection, no summary");

    h.get_by_label("2 Circle").click();
    h.run_steps(3);
    assert!(h.query_by_label("#2 Circle — applied").is_some(), "the header summarizes the selection");

    // The summary follows undo/redo live.
    h.state_mut().session.undo().unwrap().unwrap();
    h.run_steps(3);
    assert!(h.query_by_label("#2 Circle — undone").is_some(), "the header reflects the undo");
    assert!(h.query_by_label("#2 Circle — applied").is_none());
    h.state_mut().session.redo().unwrap().unwrap();
    h.run_steps(3);
    assert!(h.query_by_label("#2 Circle — applied").is_some(), "the header reflects the redo");

    // Closing the dropdown (pressing the open chip again) removes the summary.
    h.get_by_label("2 Circle").click();
    h.run_steps(2);
    assert!(h.query_by_label("#2 Circle — applied").is_none());
}

/// Compact chips: many more operations are laid out at once than the old 140 pt chips allowed,
/// and the operations outside the scroll viewport stay virtualized (never laid out).
#[test]
fn compact_chips_fit_more_operations_and_keep_virtualization() {
    let mut s = Session::new();
    for i in 0..24 {
        let x = (i % 12) as f64 * 5.0;
        s.execute("line", &json!({ "points": [[x, 0.0], [x + 1.0, 1.0]] })).unwrap();
    }
    let mut app = CadApp::new(s, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();
    let h = make_harness(app);

    // The view sticks to the end: the newest operations are laid out...
    assert!(h.query_by_label("24 Line").is_some());
    let visible = (1..=24).filter(|n| h.query_by_label(&format!("{n} Line")).is_some()).count();
    // ...many more than the old 140 pt chips fit at this width (about 8)...
    assert!(visible >= 12, "only {visible} chips laid out; the compact chips must fit many more");
    // ...and the operations scrolled out of the viewport are not laid out at all (virtualization kept).
    assert!(h.query_by_label("1 Line").is_none(), "off-screen chips stay virtualized");
}

/// Auto-follow: while the user is at the end of the history, new operations scroll into view.
#[test]
fn new_operations_keep_following_the_end() {
    let mut h = make_harness(app_3d());
    assert!(h.query_by_label("2 Circle").is_some());
    // Grow the log one operation at a time, as a working session does.
    for i in 0..30 {
        let x = (i % 12) as f64 * 5.0;
        h.state_mut().session.execute("line", &json!({ "points": [[x, 0.0], [x + 1.0, 1.0]] })).unwrap();
        h.run_steps(1);
    }
    h.run_steps(2);
    assert!(h.query_by_label("32 Line").is_some(), "the newest operation scrolled into view");
    assert!(h.query_by_label("1 Line").is_none(), "the followed view left the oldest operations behind");
}

// ---- Visual refinement: header alignment, brief names ----

/// The header reserves only what its content needs: with no selection the first chip starts
/// right after the counter (the old fixed 35% header left a ~240 pt empty stretch), and the
/// chips grow rightwards at a fixed stride.
#[test]
fn the_first_chip_starts_right_after_the_counter() {
    let h = make_harness(app_3d());
    let header_r = h.get_by_label("History (2)").rect();
    let chip1 = h.get_by_label("1 Line").rect();
    let chip2 = h.get_by_label("2 Circle").rect();

    assert!(chip1.left() >= header_r.right() - 1.0, "the first chip never overlaps the counter");
    let gap = chip1.left() - header_r.right();
    assert!(gap < 24.0, "gap of {gap} pt: the first chip must start right after the counter, not after a reserved stretch");
    assert!(chip1.left() < 200.0, "first chip at {} pt: no wide reserved header space", chip1.left());

    // Chips grow rightwards at the fixed virtualization stride.
    let stride = cadcraft_ui_egui::history_chips::stride();
    assert!((chip2.left() - chip1.left() - stride).abs() < 1.5, "chips tile rightwards at the fixed stride");
}

/// With many operations the chips tile the scroll area rightwards at the fixed stride, the
/// newest stays in view (auto-follow) and the oldest stay virtualized.
#[test]
fn many_operations_tile_rightwards_and_keep_the_end_in_view() {
    let mut s = Session::new();
    for i in 0..40 {
        let x = (i % 12) as f64 * 5.0;
        s.execute("line", &json!({ "points": [[x, 0.0], [x + 1.0, 1.0]] })).unwrap();
    }
    let mut app = CadApp::new(s, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();
    let h = make_harness(app);

    assert!(h.query_by_label("40 Line").is_some(), "the newest operation is in view");
    assert!(h.query_by_label("1 Line").is_none(), "the oldest operations stay virtualized");

    // The laid-out chips tile rightwards at the fixed stride without gaps or overlaps.
    let stride = cadcraft_ui_egui::history_chips::stride();
    let mut xs: Vec<f32> = (1..=40).filter_map(|n| h.query_by_label(&format!("{n} Line")).map(|nd| nd.rect().left())).collect();
    xs.sort_by(|a, b| a.total_cmp(b));
    assert!(xs.len() >= 8, "only {} chips laid out", xs.len());
    for w in xs.windows(2) {
        assert!((w[1] - w[0] - stride).abs() < 1.5, "chips at {} and {} do not tile at the stride {stride}", w[0], w[1]);
    }
    // No laid-out chip hides under the header (at most one partially scrolled chip at the left edge).
    let header_r = h.get_by_label("History (40)").rect();
    let under_header = xs.iter().filter(|x| **x < header_r.right() - 1.0).count();
    assert!(under_header <= 1, "{under_header} chips hide under the header");
}

/// Brief names ellipsize only when the translated name genuinely exceeds the chip width:
/// the standard operations fit in full, in English and in Spanish, measured with real fonts.
#[test]
fn brief_names_ellipsize_only_when_they_genuinely_exceed_the_chip() {
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput::default());
    let mut out = ctx.end_pass();
    out.textures_delta.clear();
    let painter = egui::Painter::new(ctx, egui::LayerId::background(), egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(10_000.0, 10_000.0)));
    let font = egui::FontId::proportional(cadcraft_ui_egui::history_chips::NAME_FONT);
    let max_w = cadcraft_ui_egui::history_chips::CHIP_W - 8.0;
    let width = |s: &str| painter.layout_no_wrap(s.to_owned(), font.clone(), egui::Color32::WHITE).size().x;

    for lang in ["en", "es"] {
        cadcraft_ui_egui::i18n::with_language(lang, || {
            for summary in [
                "Line",
                "Circle",
                "Move",
                "Copy",
                "Erase",
                "Grip Move",
                "Grip Stretch",
                "Grip Rotate",
                "Grip Scale",
                "Grip Mirror",
                "Grip Edit",
                "Delete",
                "New Layer",
                "Extrude",
                "Union",
                "Subtract",
                "Intersect",
                "Box",
                "Cylinder",
            ] {
                let translated = cadcraft_ui_egui::i18n::t(summary);
                let name = cadcraft_ui_egui::history_bar::ellipsize_to_width(width, translated, max_w);
                assert!(!name.ends_with('…'), "{lang} {summary:?}: {name:?} is ellipsized at {max_w} pt (full width {:.1} pt)", width(translated));
            }
        });
    }
    // A genuinely long name still ellipsizes; the tooltip and details carry the full text.
    let long = cadcraft_ui_egui::history_bar::ellipsize_to_width(width, "Editar con pinzamientos antiguos", max_w);
    assert!(long.ends_with('…'), "a name that truly exceeds the chip must ellipsize");
}

#[test]
fn the_bar_undo_redo_buttons_drive_the_real_stacks() {
    let mut h = make_harness(app_3d());
    // The bar's own buttons, with accessible labels distinct from the toolbar's.
    assert!(h.query_by_label("History Undo").is_some());
    assert!(h.query_by_label("History Redo").is_some());
    let entities = |h: &Harness<'static, CadApp>| h.state().session.doc().unwrap().model.iter().count();
    assert_eq!(entities(&h), 2);

    // Undo from the bar: the engine's real stack moves, the circle disappears, the chip stays.
    h.get_by_label("History Undo").click();
    h.run_steps(3);
    assert_eq!(entities(&h), 1, "undo removed the circle");
    assert!(h.state().session.history().unwrap().entries().last().unwrap().undone);
    assert_eq!(h.state().session.redo_depth(), 1);
    assert!(h.query_by_label("History (2)").is_some(), "the undone chip stays consultable");

    // Redo from the bar restores the geometry through the real redo stack.
    h.get_by_label("History Redo").click();
    h.run_steps(3);
    assert_eq!(entities(&h), 2, "redo restored the circle");
    assert_eq!(h.state().session.redo_depth(), 0);
    assert!(!h.state().session.history().unwrap().entries().last().unwrap().undone);
}

#[test]
fn details_navigation_moves_the_real_stacks_and_counts_honestly() {
    let mut h = make_harness(app_3d());
    h.get_by_label("1 Line").click();
    h.run_steps(3);
    // Going back before the line would undo both operations; the window says how many.
    assert!(h.query_by_label("Previous state (2)").is_some(), "the honest count is shown inline");
    h.get_by_label("Previous state (2)").click();
    h.run_steps(3);
    {
        let s = &h.state().session;
        assert_eq!(s.undo_depth(), 0, "both operations were undone through the real stack");
        assert_eq!(s.redo_depth(), 2);
        assert_eq!(s.doc().unwrap().model.iter().count(), 0, "the drawing is back to empty");
    }
    // Forward to the state after the line: only the line comes back.
    assert!(h.query_by_label("Next state (1)").is_some());
    h.get_by_label("Next state (1)").click();
    h.run_steps(3);
    {
        let s = &h.state().session;
        assert_eq!(s.doc().unwrap().model.iter().count(), 1, "only the line is back");
        let entries = s.history().unwrap().entries();
        assert!(!entries[0].undone, "the line is applied again");
        assert!(entries[1].undone, "the circle stays undone");
    }
}

#[test]
fn file_loaded_operations_refuse_navigation_honestly() {
    // A reopened drawing: its operations have no snapshot in this session.
    let mut d = Drawing::new_metric();
    d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::X })).unwrap();
    d.history_log = vec![
        HistoryRecord {
            seq: 1,
            cmd: "line".into(),
            summary: "Line".into(),
            affected: vec![],
            undone: false,
            ui_only: false,
            failed: false,
            details: None,
        },
        HistoryRecord {
            seq: 2,
            cmd: "circle".into(),
            summary: "Circle".into(),
            affected: vec![],
            undone: false,
            ui_only: false,
            failed: false,
            details: None,
        },
    ];
    let mut s = Session::empty();
    s.open_drawing(d, "reopened", None);
    s.execute("solid.box", &json!({ "size": [2.0, 2.0, 2.0] })).unwrap();
    let mut app = CadApp::new(s, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();
    let mut h = make_harness(app);

    // File-loaded operation: consultable, but navigation before it is honestly unavailable.
    h.get_by_label("1 Line").click();
    h.run_steps(3);
    assert!(h.query_by_label("Loaded from file — no undo snapshot in this session").is_some());
    assert!(h.query_by_label("Previous state (3)").is_none(), "no misleading count for a file operation");
    let before = (h.state().session.undo_depth(), h.state().session.doc().unwrap().model.iter().count());
    h.get_by_label("Previous state").click();
    h.run_steps(3);
    let after = (h.state().session.undo_depth(), h.state().session.doc().unwrap().model.iter().count());
    assert_eq!(before, after, "a disabled navigation never touches the real stacks");
    h.get_by_label("1 Line").click();
    h.run_steps(2);

    // A session operation after the file block navigates normally up to the file boundary.
    h.get_by_label("3 Box").click();
    h.run_steps(3);
    assert!(h.query_by_label("Previous state (1)").is_some());
    h.get_by_label("Previous state (1)").click();
    h.run_steps(3);
    assert_eq!(h.state().session.doc().unwrap().model.iter().count(), 1, "only the session box was undone");
    assert_eq!(h.state().session.redo_depth(), 1);
}

#[test]
fn structured_details_render_the_real_geometry() {
    let mut h = make_harness(app_3d());
    // The line was really created from (0,0) to (10,0): its details are backed by the execution.
    h.get_by_label("1 Line").click();
    h.run_steps(3);
    assert!(h.query_by_label("Start point").is_some());
    assert!(h.query_by_label("End point").is_some());
    assert!(h.query_by_label("Length").is_some());
    assert!(h.query_all(by().label("(0.000, 0.000, 0.000)")).next().is_some(), "the real start point");
    assert!(h.query_all(by().label("(10.000, 0.000, 0.000)")).next().is_some(), "the real end point");
    assert!(h.query_all(by().label("10.000")).next().is_some(), "the derived length");
    // Handles use the object browser's own format, with the real stable handle.
    let handle = h.state().session.history().unwrap().entries()[0].affected[0];
    let label = format!("Line (#{})", handle.0);
    assert!(h.query_all(by().label(label.as_str())).next().is_some(), "browser-format handle {label}");
    h.get_by_label("1 Line").click();
    h.run_steps(2);

    // The circle's details: center, radius and plane normal.
    h.get_by_label("2 Circle").click();
    h.run_steps(3);
    assert!(h.query_by_label("Center").is_some());
    assert!(h.query_by_label("Radius").is_some());
    assert!(h.query_all(by().label("3.000")).next().is_some(), "the real radius");
    assert!(h.query_all(by().label("(20.000, 0.000, 0.000)")).next().is_some(), "the real center");
}

// ---- Anchored dropdown refinement ----

/// Pressing another chip moves the single open dropdown to that operation.
#[test]
fn clicking_another_chip_switches_the_dropdown() {
    let mut h = make_harness(app_3d());
    h.get_by_label("1 Line").click();
    h.run_steps(3);
    assert!(h.query_by_label("#1 Line").is_some());
    assert!(h.query_by_label("#2 Circle").is_none());

    // Only one dropdown is open at a time: pressing the other chip switches it.
    h.get_by_label("2 Circle").click();
    h.run_steps(3);
    assert!(h.query_by_label("#1 Line").is_none(), "the previous dropdown closed");
    assert!(h.query_by_label("#2 Circle").is_some(), "the dropdown moved to the new chip");
    let sel = h.state().history_ui.selected.expect("still exactly one selection");
    assert_eq!(sel.seq, 2);
}

/// Escape closes the dropdown.
#[test]
fn escape_closes_the_dropdown() {
    let mut h = make_harness(app_3d());
    h.get_by_label("1 Line").click();
    h.run_steps(3);
    assert!(h.query_by_label("#1 Line").is_some());
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.state().history_ui.selected.is_none(), "Escape closes the dropdown");
    assert!(h.query_by_label("#1 Line").is_none());
}

/// A click outside the dropdown and its chip closes it.
#[test]
fn click_outside_closes_the_dropdown() {
    let mut h = make_harness(app_3d());
    h.get_by_label("1 Line").click();
    h.run_steps(3);
    assert!(h.query_by_label("#1 Line").is_some());
    // A real click on the bar's counter label: outside the dropdown and outside the chip.
    h.get_by_label("History (2)").click();
    h.run_steps(3);
    assert!(h.state().history_ui.selected.is_none(), "the outside click closed the dropdown");
    assert!(h.query_by_label("#1 Line").is_none());
}

/// Clicks inside the dropdown are absorbed by it: they never reach the canvas, never move the
/// camera and never touch the geometry, and the dropdown stays open.
#[test]
fn clicking_inside_the_dropdown_does_not_reach_the_canvas() {
    let mut h = make_harness(app_3d());
    h.get_by_label("1 Line").click();
    h.run_steps(3);
    assert!(h.query_by_label("#1 Line").is_some());
    let revision = h.state().session.docs[h.state().session.active].revision;
    let camera = h.state().session.camera().height;
    let selection = h.state().session.selection().len();
    // A real click on the dropdown's header label: inside the dropdown, on no button.
    h.get_by_label("#1 Line").click();
    h.run_steps(3);
    assert_eq!(h.state().session.docs[h.state().session.active].revision, revision, "the drawing is untouched");
    assert_eq!(h.state().session.camera().height, camera, "the camera did not move");
    assert_eq!(h.state().session.selection().len(), selection, "the selection is untouched");
    assert!(h.state().history_ui.selected.is_some(), "the dropdown stays open");
    assert!(h.query_by_label("#1 Line").is_some());
}

/// The dropdown opens upward, directly above its chip, horizontally tied to it, and stays
/// inside the window even for a chip at the right edge (horizontal clamping).
#[test]
fn dropdown_opens_above_the_chip_and_stays_on_screen() {
    let mut h = make_harness(app_3d());
    h.get_by_label("2 Circle").click();
    h.run_steps(4);
    let chip = h.get_by_label("2 Circle").rect();
    let header = h.get_by_label("#2 Circle").rect();
    let select = h.get_by_label("Select").rect();
    assert!(header.bottom() <= chip.top() + 1.0, "the dropdown is above the chip: header {header:?} chip {chip:?}");
    assert!(select.bottom() <= chip.top() + 1.0, "even its lowest row stays above the chip: {select:?} vs {chip:?}");
    assert!(header.center().x > chip.left() - 160.0 && header.center().x < chip.right() + 160.0, "horizontally tied to the chip");
    let size = h.input().screen_rect.map(|r| r.size()).unwrap_or(egui::vec2(1280.0, 760.0));
    for r in [header, select] {
        assert!(r.min.x >= 0.0 && r.max.x <= size.x && r.min.y >= 0.0 && r.max.y <= size.y, "inside the window: {r:?} vs {size:?}");
    }
}

/// Horizontal clamping: with the view stuck to the end, the last chip sits at the right edge
/// and its dropdown must still fit inside the window.
#[test]
fn dropdown_clamps_to_the_window_at_the_right_edge() {
    let mut s = Session::new();
    for i in 0..24 {
        let x = (i % 12) as f64 * 5.0;
        s.execute("line", &json!({ "points": [[x, 0.0], [x + 1.0, 1.0]] })).unwrap();
    }
    let mut app = CadApp::new(s, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();
    let mut h = make_harness(app);
    // The view sticks to the end: the last chip is visible at the right edge.
    h.get_by_label("24 Line").click();
    h.run_steps(4);
    let size = h.input().screen_rect.map(|r| r.size()).unwrap_or(egui::vec2(1280.0, 760.0));
    for label in ["#24 Line", "Select", "Locate"] {
        let r = h.get_by_label(label).rect();
        assert!(r.min.x >= 0.0 && r.max.x <= size.x, "{label} clamped inside the window: {r:?} vs {size:?}");
        assert!(r.min.y >= 0.0 && r.max.y <= size.y, "{label} inside vertically: {r:?}");
    }
    assert!(h.state().history_ui.selected.is_some(), "the dropdown is open");
}
