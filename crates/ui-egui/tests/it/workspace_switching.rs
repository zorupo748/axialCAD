//! Workspace separation (phase 1): switching between 2D Drafting and 3D Modeling is purely
//! visual — the document, entities, layers, selection, UCS, camera and undo/redo are shared and
//! untouched — and both spaces keep direct drawing working (LINE draws, SPHERE places a sphere).

use cadcraft_doc::Handle;
use cadcraft_engine::Input;
use cadcraft_engine::Session;
use cadcraft_engine::doc::{Common, Drawing, EntityKind, Line, Space};
use cadcraft_engine::geom::Vec3;
use cadcraft_ui_egui::{CadApp, Services, WorkspaceMode};
use egui::vec2;
use egui_kittest::Harness;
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

fn app_with_line() -> CadApp {
    let mut d = Drawing::new_metric();
    d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(20.0, 0.0, 0.0) })).unwrap();
    let mut session = Session::empty();
    session.open_drawing(d, "workspace_test", None);
    CadApp::new(session, Services::default())
}

/// The workspace reported by a UI-command result, parsed back from its JSON serialization.
fn reported_workspace(v: &serde_json::Value) -> WorkspaceMode {
    v.get("workspace").and_then(|w| w.as_str()).and_then(WorkspaceMode::parse).unwrap_or(WorkspaceMode::Drafting2D)
}

#[test]
fn switching_workspaces_repeatedly_never_touches_the_session() {
    let mut app = app_with_line();
    // A non-trivial session state: selection, camera, UCS, undo history.
    let line_handle: Handle = app.session.doc().unwrap().model.iter().next().map(|e| e.handle).unwrap();
    app.session.set_selection(vec![line_handle]);
    app.session.execute("view.swiso", &json!({})).unwrap();
    let camera_before = app.session.camera();
    let ucs_before = app.session.ucs();
    let undo_before = app.session.state().unwrap().history.undoable_count();

    let mut h = make_harness(app);
    for _ in 0..3 {
        let v = h.state_mut().run("ui.workspace.modeling3d", json!({})).expect("the switch command runs");
        assert_eq!(reported_workspace(&v), WorkspaceMode::Modeling3D);
        h.run_steps(2);
        let s = h.state();
        assert_eq!(s.ui.workspace_mode, WorkspaceMode::Modeling3D);
        // Shared state: document, entities, layers, selection, UCS, camera, undo/redo.
        assert_eq!(s.session.doc().unwrap().model.iter().count(), 1, "the document is untouched");
        assert_eq!(s.session.selection(), vec![line_handle], "the selection survives");
        assert_eq!(s.session.ucs(), ucs_before, "the UCS survives");
        assert_eq!(s.session.state().unwrap().history.undoable_count(), undo_before, "the undo history survives");
        let camera = s.session.camera();
        assert_eq!(
            (camera.azimuth, camera.elevation, camera.height, camera.target),
            (camera_before.azimuth, camera_before.elevation, camera_before.height, camera_before.target),
            "the camera survives"
        );

        let v = h.state_mut().run("ui.workspace.drafting", json!({})).expect("the switch command runs");
        assert_eq!(reported_workspace(&v), WorkspaceMode::Drafting2D);
        h.run_steps(2);
        let s = h.state();
        assert_eq!(s.ui.workspace_mode, WorkspaceMode::Drafting2D);
        assert_eq!(s.session.selection(), vec![line_handle]);
        assert_eq!(s.session.state().unwrap().history.undoable_count(), undo_before);
    }
    // The command line still works after all the switching.
    h.state_mut().session.cmdline("line").unwrap();
    assert!(h.state().session.running.as_ref().is_some_and(|r| r.id == "line"), "keyboard commands work after switching");
}

#[test]
fn direct_drawing_works_in_both_workspaces() {
    // 2D drafting: LINE draws directly.
    let mut h = make_harness(app_with_line());
    h.state_mut().session.cmdline("line").unwrap();
    h.state_mut().session.input(Input::Point3(Vec3::new(0.0, 5.0, 0.0))).unwrap();
    h.state_mut().session.input(Input::Point3(Vec3::new(10.0, 5.0, 0.0))).unwrap();
    h.state_mut().session.input(Input::Enter).unwrap();
    assert!(h.state().session.running.is_none(), "LINE ended");
    let lines_2d = h.state().session.doc().unwrap().model.iter().filter(|e| matches!(e.kind, EntityKind::Line(_))).count();
    assert_eq!(lines_2d, 2, "LINE drew a second line in the 2D workspace");

    // 3D modeling: SPHERE places a sphere directly, no sketch or plane step.
    h.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h.run_steps(2);
    h.state_mut().session.cmdline("sphere").unwrap();
    assert!(h.state().session.running.as_ref().is_some_and(|r| r.id == "sphere"), "SPHERE starts directly in the 3D workspace");
    h.state_mut().session.input(Input::Point3(Vec3::new(0.0, 0.0, 0.0))).unwrap();
    h.state_mut().session.input(Input::Text("5".into())).unwrap();
    let spheres = h.state().session.doc().unwrap().model.iter().filter(|e| matches!(e.kind, EntityKind::Solid3d(_))).count();
    assert_eq!(spheres, 1, "the sphere was placed");
    // The earlier line is still there: both spaces share the document.
    let lines_3d = h.state().session.doc().unwrap().model.iter().filter(|e| matches!(e.kind, EntityKind::Line(_))).count();
    assert_eq!(lines_3d, 2);
}

#[test]
fn the_json_switch_command_serves_the_control_channel() {
    let mut h = make_harness(app_with_line());
    let v = h.state_mut().run("ui.workspace.switch", json!({ "mode": "3d" })).expect("programmatic switch");
    assert_eq!(reported_workspace(&v), WorkspaceMode::Modeling3D);
    assert!(
        h.state_mut().run("ui.workspace.switch", json!({ "mode": "electrical" })).is_err(),
        "the reserved workspace refuses programmatically too"
    );
    assert_eq!(h.state().ui.workspace_mode, WorkspaceMode::Modeling3D);
    let v = h.state_mut().run("ui.workspace.cycle", json!({})).expect("cycle");
    assert_eq!(reported_workspace(&v), WorkspaceMode::Drafting2D);
}

#[test]
fn workspace_frames_stay_light() {
    // The workspace switch itself is a preference change; per frame the only new work is the tab
    // filter (a handful of integer comparisons) and, in 3D, one accent underline. The smoke test
    // guards against accidental per-frame work (rebuilds, reallocations) creeping in.
    let mut h = make_harness(app_with_line());
    let t0 = std::time::Instant::now();
    for _ in 0..120 {
        h.run_steps(1);
    }
    let drafting = t0.elapsed();
    h.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    let t1 = std::time::Instant::now();
    for _ in 0..120 {
        h.run_steps(1);
    }
    let modeling = t1.elapsed();
    assert!(drafting.as_secs_f64() < 5.0 && modeling.as_secs_f64() < 5.0, "120 frames took drafting={drafting:?} modeling={modeling:?}");
    println!("FRAMES drafting={drafting:?} modeling={modeling:?}");
}

#[test]
fn workspace_top_bar_adapts_to_the_active_space() {
    // A drawing with 2D and 3D content, seen from an isometric view: the same document in both
    // spaces. With CRAFT_UI_VISUAL_DIR set the frames are saved as PNGs for visual inspection.
    let mut app = app_with_line();
    app.session.execute("solid.box", &json!({ "size": [14.0, 8.0, 6.0] })).unwrap();
    app.session.execute("view.swiso", &json!({})).unwrap();
    let mut h = make_harness(app);
    if let Ok(dir) = std::env::var("CRAFT_UI_VISUAL_DIR") {
        std::fs::create_dir_all(&dir).unwrap();
        h.render().unwrap().save(format!("{dir}/workspace-2d-drafting.png")).unwrap();
    }
    h.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().ui.workspace_mode, WorkspaceMode::Modeling3D);
    if let Ok(dir) = std::env::var("CRAFT_UI_VISUAL_DIR") {
        h.render().unwrap().save(format!("{dir}/workspace-3d-modeling.png")).unwrap();
    }
    // Both workspaces still show the same drawing: the switch never touches the document.
    assert_eq!(h.state().session.doc().unwrap().model.iter().count(), 2);
}
