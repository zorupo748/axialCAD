//! Phase 3 UI: the bottom operation-history bar of the 3D modeling workspace, driven with real
//! keyboard and pointer events (kittest), not just direct engine calls.

use cadcraft_engine::Session;
use cadcraft_ui_egui::{CadApp, Services, control};
use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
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

    // Real pointer click on the first chip.
    h.get_by_label("1 Line").click();
    h.run_steps(3);
    let sel = h.state().history_ui.selected.clone().expect("the chip opens its details");
    assert_eq!(sel.cmd, "line");
    assert_eq!(sel.affected.len(), 1);
    assert!(h.query_by_label("Operation Details").is_some(), "the details window is shown");

    // Locate frames the still-existing entity.
    h.get_by_label("Locate").click();
    h.run_steps(3);
    assert!(h.state().session.camera().height < 100.0, "locate framed the line: height {}", h.state().session.camera().height);

    // Select selects exactly the affected entities that still exist.
    h.get_by_label("Select").click();
    h.run_steps(3);
    assert_eq!(h.state().session.selection().len(), 1);

    // Close dismisses the details.
    h.get_by_label("Close").click();
    h.run_steps(2);
    assert!(h.state().history_ui.selected.is_none());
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

#[test]
fn long_histories_stay_light_and_virtualized() {
    let mut report = String::new();
    for n in [10usize, 400] {
        let mut s = Session::new();
        for i in 0..n {
            let x = (i % 50) as f64 * 5.0;
            s.execute("line", &json!({ "points": [[x, 0.0], [x + 1.0, 1.0]] })).unwrap();
        }
        let mut app = CadApp::new(s, Services::default());
        app.run("ui.workspace.modeling3d", json!({})).unwrap();
        let mut h = make_harness(app);
        let t0 = std::time::Instant::now();
        for i in 0..60 {
            h.event(egui::Event::PointerMoved(egui::pos2(700.0 + (i % 40) as f32, 400.0)));
            h.run_steps(1);
        }
        let us = t0.elapsed().as_micros() / 60;
        report.push_str(&format!("{n} operations: {us} us/frame\n"));
        assert!(us < 20_000, "{n} operations: {us} us/frame is too slow");
    }
    std::fs::write("/tmp/history-bar-cost.txt", report).unwrap();
}
