//! Visual checks of the compact, family-coloured operation history bar: chips with the icon
//! above the brief name, family tints (drawing, edit, solids, booleans, organization), the
//! undone/failed/selected states, the header summary of the selected operation, and the details
//! window. Saves PNGs under /tmp for inspection at several sizes and scale factors.

use cadcraft_doc::{Common, Drawing, EntityKind, HistoryRecord, Line, Space};
use cadcraft_engine::Session;
use cadcraft_engine::geom::Vec3;
use cadcraft_ui_egui::{CadApp, Services, history_bar::HistorySelection};
use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

fn harness(app: CadApp, size: egui::Vec2, scale: f32) -> Harness<'static, CadApp> {
    let mut h = Harness::builder().wgpu().with_size(size).with_pixels_per_point(scale).build_ui_state(
        |ui, a: &mut CadApp| {
            a.logic(ui.ctx());
            a.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h
}

/// A persisted history record, as a reopened file would carry.
fn rec(seq: u64, cmd: &str, summary: &str, undone: bool, failed: bool, ui_only: bool) -> HistoryRecord {
    HistoryRecord { seq, cmd: cmd.into(), summary: summary.into(), affected: vec![], undone, ui_only, failed, details: None }
}

/// Select an operation directly (its chip may be outside the laid-out viewport at small sizes).
fn select(h: &mut Harness<'static, CadApp>, seq: u64) {
    let uid = h.state().session.docs[h.state().session.active].uid;
    h.state_mut().history_ui.selected = Some(HistorySelection { doc_uid: uid, seq });
}

/// Real executed commands across families, an undone operation, and the selected operation's
/// ring, header summary and anchored dropdown. Saves `/tmp/history-bar.png`.
#[test]
fn history_bar_visual() {
    let mut s = Session::new();
    s.execute("line", &json!({ "points": [[0.0, 0.0], [30.0, 0.0]] })).unwrap();
    s.execute("circle", &json!({ "center": [15.0, 10.0], "radius": 6.0 })).unwrap();
    let line = s.doc().unwrap().model.iter().next().unwrap().handle;
    s.execute("move", &json!({ "handles": [line.hex()], "delta": [2.0, 3.0] })).unwrap();
    s.execute("solid.box", &json!({ "size": [14.0, 8.0, 6.0] })).unwrap();
    s.execute("properties.set", &json!({ "handles": [line.hex()], "name": "Eje longitudinal" })).unwrap();
    s.execute("sphere", &json!({ "center": [40.0, 0.0, 0.0], "radius": 5.0 })).unwrap();
    s.undo().unwrap().unwrap(); // the sphere shows as undone
    let mut app = CadApp::new(s, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();

    let mut h = harness(app, vec2(1280., 760.), 1.0);
    // Open the dropdown of the rename operation with a real click: selected ring, header
    // summary and anchored dropdown all show together.
    h.get_by_label("5 Set Properties").click();
    h.run_steps(3);
    h.render().unwrap().save("/tmp/history-bar.png").unwrap();
}

/// Every chip family and state from a persisted log: drawing, edit, solid, boolean, organize,
/// a UI marker, an undone operation and a failed one. Saves `/tmp/history-bar-families.png`.
#[test]
fn history_bar_families_visual() {
    let mut d = Drawing::new_metric();
    d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::X })).unwrap();
    d.history_log = vec![
        rec(1, "line", "Line", false, false, false),
        rec(2, "move", "Move", false, false, false),
        rec(3, "solid.box", "Box", false, false, false),
        rec(4, "union", "Union", false, false, false),
        rec(5, "properties.set", "Set Properties", false, false, false),
        rec(6, "workspace.switch", "Switch workspace to 3D Modeling", false, false, true),
        rec(7, "sphere", "Sphere", true, false, false),
        rec(8, "extrude", "Extrude", false, true, false),
    ];
    let mut s = Session::empty();
    s.open_drawing(d, "families", None);
    let mut app = CadApp::new(s, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();

    let mut h = harness(app, vec2(1280., 760.), 1.0);
    h.render().unwrap().save("/tmp/history-bar-families.png").unwrap();
}

/// The same families in the light interface theme: the family tints and state cues must stay
/// legible on the light chrome. Saves `/tmp/history-bar-light.png`.
#[test]
fn history_bar_light_theme_visual() {
    let mut d = Drawing::new_metric();
    d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::X })).unwrap();
    d.history_log = vec![
        rec(1, "line", "Line", false, false, false),
        rec(2, "move", "Move", false, false, false),
        rec(3, "solid.box", "Box", false, false, false),
        rec(4, "union", "Union", false, false, false),
        rec(5, "properties.set", "Set Properties", false, false, false),
        rec(6, "sphere", "Sphere", true, false, false),
        rec(7, "extrude", "Extrude", false, true, false),
    ];
    let mut s = Session::empty();
    s.open_drawing(d, "light", None);
    let mut app = CadApp::new(s, Services::default());
    app.ui.theme = cadcraft_ui_egui::theme::ThemePref::Light;
    app.run("ui.workspace.modeling3d", json!({})).unwrap();

    let mut h = harness(app, vec2(1280., 760.), 1.0);
    select(&mut h, 5);
    h.run_steps(3);
    h.render().unwrap().save("/tmp/history-bar-light.png").unwrap();
}

/// Narrow window with many operations: the horizontal scrollbar appears and must not clip the
/// chips. Saves `/tmp/history-bar-narrow.png`.
#[test]
fn history_bar_narrow_visual() {
    let mut s = Session::new();
    for i in 0..30 {
        let x = (i % 10) as f64 * 8.0;
        s.execute("line", &json!({ "points": [[x, 0.0], [x + 4.0, 4.0]] })).unwrap();
    }
    let mut app = CadApp::new(s, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();
    let mut h = harness(app, vec2(760., 500.), 1.0);
    h.render().unwrap().save("/tmp/history-bar-narrow.png").unwrap();
}

/// Small resolution and a raised interface scale factor: the compact chips, the header summary,
/// the selected ring and the scroll bar must stay legible and unclipped. Saves
/// `/tmp/history-bar-small.png` and `/tmp/history-bar-scale.png`.
#[test]
fn history_bar_small_and_scaled_visual() {
    for (name, scale) in [("small", 1.0_f32), ("scale", 1.5_f32)] {
        let mut s = Session::new();
        for i in 0..12 {
            let x = (i % 6) as f64 * 8.0;
            s.execute("line", &json!({ "points": [[x, 0.0], [x + 4.0, 4.0]] })).unwrap();
        }
        s.execute("solid.box", &json!({ "size": [4.0, 4.0, 4.0] })).unwrap();
        let mut app = CadApp::new(s, Services::default());
        app.run("ui.workspace.modeling3d", json!({})).unwrap();

        let mut h = harness(app, vec2(1024., 600.), scale);
        // The view sticks to the end, so the newest operation's chip is inside the laid-out
        // viewport at both scales.
        select(&mut h, 13);
        h.run_steps(3);
        h.render().unwrap().save(format!("/tmp/history-bar-{name}.png")).unwrap();
    }
}

/// The interactive timeline (Fase 4): the bar's own real undo/redo buttons in the header, the
/// current-point rule at the applied/undone boundary, the semantic grip classification (a
/// quadrant drag records "Change radius" with its own icon) and the distinct 3D primitive
/// icons. The anchored dropdown of the radius change shows its structured details and the
/// previous/next state navigation. Saves `/tmp/history-bar-timeline.png`.
#[test]
fn history_bar_timeline_visual() {
    let mut s = Session::new();
    s.execute("line", &json!({ "points": [[0.0, 0.0], [30.0, 0.0]] })).unwrap();
    s.execute("circle", &json!({ "center": [15.0, 10.0], "radius": 6.0 })).unwrap();
    let circle = s.doc().unwrap().model.iter().nth(1).unwrap().handle;
    // A real quadrant-grip drag: the history records a radius change, not a generic stretch.
    s.start_grip_edit(&[(circle, 1)]).unwrap();
    s.input(cadcraft_engine::Input::Point(cadcraft_engine::geom::Vec2::new(25.0, 10.0))).unwrap();
    s.execute("solid.box", &json!({ "size": [10.0, 6.0, 4.0] })).unwrap();
    s.execute("cylinder", &json!({ "radius": 4.0, "height": 12.0 })).unwrap();
    s.execute("sphere", &json!({ "center": [40.0, 0.0, 0.0], "radius": 5.0 })).unwrap();
    s.undo().unwrap().unwrap(); // sphere undone
    s.undo().unwrap().unwrap(); // cylinder undone: the current-point rule sits before it
    let mut app = CadApp::new(s, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();

    let mut h = harness(app, vec2(1280., 760.), 1.0);
    // The radius change's dropdown: structured rows and the state navigation buttons.
    h.get_by_label("3 Change radius").click();
    h.run_steps(3);
    h.render().unwrap().save("/tmp/history-bar-timeline.png").unwrap();

    // The same state at 2x, to inspect the current-point rule and the chip icons closely.
    let mut s2 = Session::new();
    s2.execute("line", &json!({ "points": [[0.0, 0.0], [30.0, 0.0]] })).unwrap();
    s2.execute("circle", &json!({ "center": [15.0, 10.0], "radius": 6.0 })).unwrap();
    let circle2 = s2.doc().unwrap().model.iter().nth(1).unwrap().handle;
    s2.start_grip_edit(&[(circle2, 1)]).unwrap();
    s2.input(cadcraft_engine::Input::Point(cadcraft_engine::geom::Vec2::new(25.0, 10.0))).unwrap();
    s2.execute("solid.box", &json!({ "size": [10.0, 6.0, 4.0] })).unwrap();
    s2.execute("cylinder", &json!({ "radius": 4.0, "height": 12.0 })).unwrap();
    s2.execute("sphere", &json!({ "center": [40.0, 0.0, 0.0], "radius": 5.0 })).unwrap();
    s2.undo().unwrap().unwrap();
    s2.undo().unwrap().unwrap();
    let mut app2 = CadApp::new(s2, Services::default());
    app2.run("ui.workspace.modeling3d", json!({})).unwrap();
    let mut h2 = harness(app2, vec2(1280., 760.), 2.0);
    h2.run_steps(2);
    h2.get_by_label("3 Change radius").click();
    h2.run_steps(4);
    h2.render().unwrap().save("/tmp/history-bar-timeline-2x.png").unwrap();
}
