//! Visual check of the phase-3 operation history bar: chips with icons and translated names, an
//! undone operation, and the details window of a selected operation. Saves `/tmp/history-bar.png`.

use cadcraft_engine::Session;
use cadcraft_ui_egui::{CadApp, Services};
use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;

#[test]
fn history_bar_visual() {
    let mut s = Session::new();
    s.execute("line", &json!({ "points": [[0.0, 0.0], [30.0, 0.0]] })).unwrap();
    s.execute("circle", &json!({ "center": [15.0, 10.0], "radius": 6.0 })).unwrap();
    s.execute("solid.box", &json!({ "size": [14.0, 8.0, 6.0] })).unwrap();
    let line = s.doc().unwrap().model.iter().next().unwrap().handle;
    s.execute("properties.set", &json!({ "handles": [line.hex()], "name": "Eje longitudinal" })).unwrap();
    s.execute("sphere", &json!({ "center": [40.0, 0.0, 0.0], "radius": 5.0 })).unwrap();
    s.undo().unwrap().unwrap(); // the sphere shows as undone
    let mut app = CadApp::new(s, Services::default());
    app.run("ui.workspace.modeling3d", json!({})).unwrap();

    let mut h = Harness::builder().wgpu().with_size(vec2(1280., 760.)).build_ui_state(
        |ui, a: &mut CadApp| {
            a.logic(ui.ctx());
            a.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    // Open the details of the rename operation with a real click.
    h.get_by_label("4 Set Properties").click();
    h.run_steps(3);
    h.render().unwrap().save("/tmp/history-bar.png").unwrap();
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
    let mut h = Harness::builder().wgpu().with_size(vec2(760., 500.)).build_ui_state(
        |ui, a: &mut CadApp| {
            a.logic(ui.ctx());
            a.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h.render().unwrap().save("/tmp/history-bar-narrow.png").unwrap();
}
