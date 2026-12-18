//! The 3D Model Browser (object tree) for the Modeling3D workspace: real document entities with
//! stable handles, bidirectional selection sync, rename, visibility, locate/zoom, revision-based
//! row cache and UNDO/REDO coherence.

use cadcraft_doc::Handle;
use cadcraft_engine::Session;
use cadcraft_engine::doc::{Common, Drawing, EntityKind, Line, Space};
use cadcraft_engine::geom::Vec3;
use cadcraft_ui_egui::{CadApp, Services, browser};
use egui::{Pos2, vec2};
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

/// A drawing with one solid and two 2D lines.
fn app_mixed() -> CadApp {
    let mut d = Drawing::new_metric();
    d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(20.0, 0.0, 0.0) })).unwrap();
    d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(0.0, 10.0, 0.0) })).unwrap();
    let mut session = Session::empty();
    session.open_drawing(d, "tree_test", None);
    let mut app = CadApp::new(session, Services::default());
    app.session.execute("solid.box", &json!({ "size": [14.0, 8.0, 6.0] })).unwrap();
    app
}

fn solid_handle(app: &CadApp) -> Handle {
    app.session.doc().unwrap().model.iter().find(|e| matches!(e.kind, EntityKind::Solid3d(_))).map(|e| e.handle).unwrap()
}

fn first_line_handle(app: &CadApp) -> Handle {
    app.session.doc().unwrap().model.iter().find(|e| matches!(e.kind, EntityKind::Line(_))).map(|e| e.handle).unwrap()
}

fn entity_rows(h: &Harness<'static, CadApp>) -> Vec<(Handle, String, bool, bool)> {
    let cache = &h.state().browser.cache;
    let Some((_, rows)) = cache else { return Vec::new() };
    rows.iter()
        .filter_map(|r| match r {
            browser::BrowserRow::EntityItem { handle, label, selected, visible, .. } => Some((*handle, label.clone(), *selected, *visible)),
            _ => None,
        })
        .collect()
}

#[test]
fn entering_3d_modeling_opens_the_tree_with_real_objects() {
    let mut h = make_harness(app_mixed());
    assert!(!h.state().ui.show_model_browser, "the 2D drafting workspace never shows the tree");
    h.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h.run_steps(3);
    assert!(h.state().ui.show_model_browser, "the object tree opens with the 3D modeling workspace");
    let rows = entity_rows(&h);
    assert_eq!(rows.len(), 3, "the tree lists exactly the document's objects");
    let labels: Vec<&str> = rows.iter().map(|(_, l, _, _)| l.as_str()).collect();
    assert!(labels.iter().any(|l| l.starts_with("3D Solid")), "solids are listed: {labels:?}");
    assert!(labels.iter().any(|l| l.starts_with("Line")), "2D geometry is listed: {labels:?}");
    // Leaving to 2D closes the tree and its area returns to the drawing.
    h.state_mut().run("ui.workspace.drafting", json!({})).unwrap();
    h.run_steps(2);
    assert!(!h.state().ui.show_model_browser);
}

#[test]
fn tree_selection_synchronizes_with_the_drawing() {
    let mut h = make_harness(app_mixed());
    h.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h.run_steps(3);

    // Drawing → tree: selecting in the drawing marks the row selected.
    let solid = solid_handle(h.state());
    h.state_mut().session.set_selection(vec![solid]);
    h.run_steps(2);
    let rows = entity_rows(&h);
    assert!(rows.iter().any(|(handle, _, selected, _)| *handle == solid && *selected), "the solid's row is selected: {rows:?}");
    let line = first_line_handle(h.state());
    assert!(!rows.iter().any(|(handle, _, selected, _)| *handle == line && *selected));

    // Tree → drawing: the row's click handler selects in the session (with grips cleared cleanly).
    let mut selection = h.state().session.selection();
    browser::apply_entity_click(&mut selection, line, false);
    h.state_mut().session.set_selection(selection);
    h.run_steps(2);
    assert_eq!(h.state().session.selection(), vec![line], "the tree click selected the line in the drawing");
    let rows = entity_rows(&h);
    assert!(rows.iter().any(|(handle, _, selected, _)| *handle == line && *selected), "the line's row is selected");
    assert!(!rows.iter().any(|(handle, _, selected, _)| *handle == solid && *selected), "the solid's row is deselected");
}

#[test]
fn rename_updates_the_tree_and_follows_undo_redo() {
    let mut h = make_harness(app_mixed());
    h.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h.run_steps(2);
    let solid = solid_handle(h.state());

    h.state_mut().run("properties.set", json!({ "handles": [solid.hex()], "name": "Caja base" })).unwrap();
    h.run_steps(2);
    let rows = entity_rows(&h);
    assert!(rows.iter().any(|(_, l, _, _)| l == "Caja base"), "the tree shows the new name: {rows:?}");

    // UNDO restores the old identity, REDO brings the name back: the name is document state.
    h.state_mut().session.undo().unwrap();
    h.run_steps(2);
    let rows = entity_rows(&h);
    assert!(rows.iter().any(|(_, l, _, _)| l.starts_with("3D Solid (#")), "undo restored the generated label: {rows:?}");
    h.state_mut().session.redo().unwrap();
    h.run_steps(2);
    let rows = entity_rows(&h);
    assert!(rows.iter().any(|(_, l, _, _)| l == "Caja base"), "redo brought the name back: {rows:?}");
}

#[test]
fn visibility_toggle_keeps_the_tree_and_the_drawing_in_step() {
    let mut h = make_harness(app_mixed());
    h.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h.run_steps(2);
    let solid = solid_handle(h.state());

    h.state_mut().run("properties.set", json!({ "handles": [solid.hex()], "visible": false })).unwrap();
    h.run_steps(2);
    let rows = entity_rows(&h);
    assert!(rows.iter().any(|(handle, _, _, visible)| *handle == solid && !*visible), "the row marks the solid hidden: {rows:?}");
    let stored = h.state().session.doc().unwrap().model.iter().find(|e| e.handle == solid).unwrap().common.visible;
    assert!(!stored, "the entity itself is hidden");

    // And the tree follows an undo of the visibility change too.
    h.state_mut().session.undo().unwrap();
    h.run_steps(2);
    let rows = entity_rows(&h);
    assert!(rows.iter().any(|(handle, _, _, visible)| *handle == solid && *visible), "undo restored visibility: {rows:?}");
}

#[test]
fn locate_frames_the_selected_object() {
    let mut h = make_harness(app_mixed());
    h.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h.run_steps(2);
    let solid = solid_handle(h.state());
    // A camera zoomed far out: locating the solid must frame it.
    h.state_mut().session.execute("view.set", &json!({ "center": [500.0, 500.0], "height": 2000.0 })).unwrap();
    h.run_steps(2);
    h.state_mut().run("zoom.object", json!({ "handles": [solid.hex()] })).unwrap();
    h.run_steps(2);
    let camera = h.state().session.camera();
    assert!(camera.height < 100.0, "zoom.object framed the solid: height {}", camera.height);
}

#[test]
fn tree_updates_only_when_the_document_changes() {
    let mut h = make_harness(app_mixed());
    h.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h.run_steps(3);
    let baseline = h.state().browser.rebuilds;
    assert!(baseline >= 1);

    // Idle frames (mouse moves, redraws): no rebuilds.
    for _ in 0..10 {
        h.event(egui::Event::PointerMoved(Pos2::new(700.0, 400.0)));
        h.run_steps(1);
    }
    assert_eq!(h.state().browser.rebuilds, baseline, "idle frames must not rebuild the tree");

    // Creating an object rebuilds once (revision bump).
    h.state_mut().session.execute("sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 3.0 })).unwrap();
    h.run_steps(2);
    let after_create = h.state().browser.rebuilds;
    assert_eq!(after_create, baseline + 1, "a document change rebuilds exactly once");
    h.run_steps(5);
    assert_eq!(h.state().browser.rebuilds, after_create, "and no further rebuilds");
    assert_eq!(entity_rows(&h).len(), 4, "the new sphere is listed");

    // Erasing rebuilds and drops the row; undo restores both.
    let sphere = h
        .state()
        .session
        .doc()
        .unwrap()
        .model
        .iter()
        .find(|e| matches!(e.kind, EntityKind::Solid3d(_)) && e.common.name.is_none())
        .map(|e| e.handle)
        .unwrap();
    h.state_mut().run("erase", json!({ "handles": [sphere.hex()] })).unwrap();
    h.run_steps(2);
    assert_eq!(entity_rows(&h).len(), 3, "the erased object left the tree");
    h.state_mut().session.undo().unwrap();
    h.run_steps(2);
    assert_eq!(entity_rows(&h).len(), 4, "undo restored the object in the tree");
}

#[test]
fn tree_panel_config_persists() {
    let mut h = make_harness(app_mixed());
    h.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h.run_steps(2);
    // Collapse a section, resize the panel, hide via the toggle command.
    h.state_mut().ui.model_browser.solids_expanded = false;
    h.state_mut().ui.model_browser_width = 300.0;
    h.state_mut().run("ui.toggle.modelbrowser", json!({})).unwrap();
    h.run_steps(1);
    assert!(!h.state().ui.show_model_browser);

    // A fresh app restoring the saved host workspace state: the user explicitly hid the tree
    // with the toggle, so re-entering modeling keeps it hidden; the rest of the config returns.
    let saved = serde_json::to_value(&h.state().ui).unwrap();
    let mut app = app_mixed();
    let restored: cadcraft_ui_egui::UiState = serde_json::from_value(saved).unwrap();
    app.ui = restored;
    app.session.execute("view.swiso", &json!({})).unwrap();
    let mut h2 = make_harness(app);
    h2.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h2.run_steps(2);
    assert!(!h2.state().ui.show_model_browser, "re-entering modeling respects the user's explicit hide");
    assert_eq!(h2.state().ui.model_browser_width, 300.0, "the chosen width persists");
    assert!(!h2.state().ui.model_browser.solids_expanded, "the collapsed section persists");
    // Opening it again clears the hidden-by-user flag.
    h2.state_mut().run("ui.toggle.modelbrowser", json!({})).unwrap();
    h2.run_steps(2);
    assert!(h2.state().ui.show_model_browser);
    h2.state_mut().run("ui.workspace.drafting", json!({})).unwrap();
    h2.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h2.run_steps(2);
    assert!(h2.state().ui.show_model_browser, "the tree reopens after switching back once opened again");
    let rows = entity_rows(&h2);
    assert!(!rows.iter().any(|(_, l, _, _)| l.starts_with("Box ")), "collapsed sections hide their rows");
    // The expanded sections are still there.
    assert!(rows.iter().any(|(_, l, _, _)| l.starts_with("Line")), "expanded sections keep their rows");
}

#[test]
fn browser_frames_stay_light_with_a_large_document() {
    // 1,200 entities + the tree open: the cached rows keep the frame cost flat.
    let mut d = Drawing::new_metric();
    for i in 0..1200 {
        let x = (i % 40) as f64 * 10.0;
        let y = (i / 40) as f64 * 10.0;
        d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::new(x, y, 0.0), b: Vec3::new(x + 5.0, y + 5.0, 0.0) })).unwrap();
    }
    let mut session = Session::empty();
    session.open_drawing(d, "big_tree_test", None);
    let mut app = CadApp::new(session, Services::default());
    app.session.execute("solid.box", &json!({ "size": [14.0, 8.0, 6.0] })).unwrap();
    let mut h = make_harness(app);
    h.state_mut().run("ui.workspace.modeling3d", json!({})).unwrap();
    h.run_steps(2);

    let t0 = std::time::Instant::now();
    for i in 0..120 {
        h.event(egui::Event::PointerMoved(Pos2::new(700.0 + (i % 40) as f32, 400.0 + (i % 30) as f32)));
        h.run_steps(1);
    }
    let with_tree = t0.elapsed();
    assert_eq!(h.state().browser.rebuilds, 1, "120 mouse frames: only the initial rebuild, no per-frame rebuilds");
    println!("BROWSER-FRAMES 120 frames with 1201 entities + tree open: {with_tree:?}");
    assert!(with_tree.as_secs_f64() < 10.0, "the tree must stay light with big documents");
}
