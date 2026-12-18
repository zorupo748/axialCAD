//! Visual check of the 3D Model Browser states: custom names, a hidden entity, and the
//! workspace's 3D Modeling top bar. Saves `/tmp/browser-states.png`.

use cadcraft_doc::{Common, Drawing, EntityKind, Line, Space};
use cadcraft_engine::Session;
use cadcraft_engine::geom::Vec3;
use cadcraft_ui_egui::{CadApp, Services};
use egui::vec2;
use egui_kittest::Harness;
use serde_json::json;

#[test]
fn browser_states_visual() {
    let mut d = Drawing::new_metric();
    d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(20.0, 0.0, 0.0) })).unwrap();
    d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(0.0, 10.0, 0.0) })).unwrap();
    let mut session = Session::empty();
    session.open_drawing(d, "soporte-3d", None);
    let mut app = CadApp::new(session, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();
    let line = app.session.doc().unwrap().model.iter().find(|e| matches!(e.kind, EntityKind::Line(_))).map(|e| e.handle).unwrap();
    app.session.execute("properties.set", &json!({ "handles": [line.hex()], "name": "Eje longitudinal" })).unwrap();
    app.session.execute("solid.box", &json!({ "size": [14.0, 8.0, 6.0] })).unwrap();
    let solid = app.session.doc().unwrap().model.iter().find(|e| matches!(e.kind, cadcraft_doc::EntityKind::Solid3d(_))).map(|e| e.handle).unwrap();
    app.session.execute("properties.set", &json!({ "handles": [solid.hex()], "name": "Caja base" })).unwrap();
    // Hide the second line by its own property: the eye must show it off without touching the layer.
    let other =
        app.session.doc().unwrap().model.iter().find(|e| matches!(e.kind, EntityKind::Line(_)) && e.handle != line).map(|e| e.handle).unwrap();
    app.session.execute("properties.set", &json!({ "handles": [other.hex()], "visible": false })).unwrap();

    let mut h = Harness::builder().wgpu().with_size(vec2(1280., 760.)).build_ui_state(
        |ui, a: &mut CadApp| {
            a.logic(ui.ctx());
            a.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h.render().unwrap().save("/tmp/browser-states.png").unwrap();
}
