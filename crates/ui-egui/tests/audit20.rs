use cadcraft_doc::Handle;
use cadcraft_engine::Session;
use cadcraft_engine::doc::{Common, Drawing, EntityKind, Line, Space};
use cadcraft_engine::geom::Vec3;
use cadcraft_ui_egui::{CadApp, Services, browser};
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

use cadcraft_ui_egui::control;
use egui_kittest::kittest::Queryable;
fn tree() -> Harness<'static, CadApp> {
    let mut app = app_mixed();
    app.run("ui.workspace.modeling3d", json!({})).unwrap();
    make_harness(app)
}
#[test]
fn replace_slot() {
    let mut a = app_mixed();
    let mut s = Session::empty();
    for n in ["Alpha", "Beta"] {
        let mut d = Drawing::new_metric();
        let c = Common { name: Some(n.into()), ..Default::default() };
        d.add(&Space::Model, c, EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::X })).unwrap();
        s.open_drawing(d, n, None);
    }
    s.active = 0;
    a.session = s;
    a.run("ui.workspace.modeling3d", json!({})).unwrap();
    let mut h = make_harness(a);
    assert_eq!(entity_rows(&h)[0].1, "Alpha");
    h.state_mut().session.execute("close", &json!({"index":0})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().session.doc().unwrap().model.iter().next().unwrap().common.name.as_deref(), Some("Beta"));
    assert_eq!(entity_rows(&h)[0].1, "Beta");
}
#[test]
fn click_and_control() {
    let mut h = tree();
    let id = first_line_handle(h.state());
    let label = entity_rows(&h).into_iter().find(|r| r.0 == id).unwrap().1;
    h.get_by_label(&label).click();
    h.run_steps(4);
    assert_eq!(h.state().session.selection(), vec![id]);
    let (req, _rx) =
        control::ControlRequest::new("engine.execute", json!({"command":"properties.set","params":{"handles":[id.hex()],"name":"ViaMCP"}}));
    let _ = control::handle(h.state_mut(), &egui::Context::default(), &req);
    h.run_steps(3);
    assert!(entity_rows(&h).iter().any(|r| r.0 == id && r.1 == "ViaMCP" && r.2));
}
#[test]
fn rename_multi() {
    rename_case(true)
}
#[test]
fn rename_single() {
    rename_case(false)
}
fn rename_case(multi: bool) {
    let mut h = tree();
    let id = first_line_handle(h.state());
    let other = solid_handle(h.state());
    h.state_mut().session.set_selection(if multi { vec![id, other] } else { vec![id] });
    h.run_steps(3);
    let label = entity_rows(&h).into_iter().find(|r| r.0 == id).unwrap().1;
    h.get_by_label(&label).click_secondary();
    h.run_steps(3);
    assert_eq!(h.state().browser.renaming, Some(id));
    let rect = h.get_by_label(&label).rect();
    h.hover_at(rect.center());
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: rect.center(), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
        h.run_steps(1);
    }
    h.event(egui::Event::Text("XYZ".into()));
    h.run_steps(2);
    assert!(h.state().browser.rename_buffer.contains("XYZ"));
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(h.state().session.doc().unwrap().entity(other).unwrap().common.name.is_none());
    assert!(
        h.state().session.doc().unwrap().entity(id).unwrap().common.name.as_deref().is_some_and(|s| s.contains("XYZ")),
        "name={:?} buffer={:?}",
        h.state().session.doc().unwrap().entity(id).unwrap().common.name,
        h.state().browser.rename_buffer
    );
    assert!(entity_rows(&h).iter().any(|r| r.0 == id && r.1.contains("XYZ")));
}
#[test]
fn hidden() {
    let mut h = tree();
    let id = first_line_handle(h.state());
    let s = &mut h.state_mut().session;
    let p = Vec3::new(20., 0., 0.);
    let check = |s: &Session| {
        let d = s.doc().unwrap();
        let cam = s.camera();
        (
            cadcraft_render::build(d, &Space::Model, &Default::default()).prims.iter().any(|e| e.handle == id),
            s.pick_candidates(Vec3::new(19., 0., 0.).xy()).contains(&id),
            cadcraft_engine::snap::snap_3d_endpoints(d, &Space::Model, &cam, cam.project_point(p), 0.01, 1, 0).is_some(),
        )
    };
    assert_eq!(check(s), (true, true, true));
    s.execute("properties.set", &json!({"handles":[id.hex()],"visible":false})).unwrap();
    assert_eq!(check(s), (false, false, false));
}
#[test]
fn visual() {
    let mut a = app_mixed();
    let id = first_line_handle(&a);
    a.run("ui.workspace.modeling3d", json!({})).unwrap();
    a.session.execute("properties.set", &json!({"handles":[id.hex()],"name":"Soporte longitudinal de la estructura superior 02"})).unwrap();
    let mut h = Harness::builder().wgpu().with_size(vec2(1280., 760.)).build_ui_state(
        |ui, a: &mut CadApp| {
            a.logic(ui.ctx());
            a.ui(ui);
        },
        a,
    );
    h.run_steps(4);
    h.render().unwrap().save("/tmp/audit20.png").unwrap();
}
#[test]
fn lifecycle() {
    let mut h = tree();
    let original = first_line_handle(h.state());
    h.state_mut().session.execute("line", &json!({"points":[[12,3],[30,4]]})).unwrap();
    h.run_steps(2);
    let rows = entity_rows(&h);
    assert_eq!(rows.len(), 4);
    let id = h.state().session.doc().unwrap().model.iter().last().unwrap().handle;
    assert_ne!(id, original);
    for (cmd, params, exists) in [
        ("properties.set", json!({"handles":[id.hex()],"name":"New"}), true),
        ("erase", json!({"handles":[id.hex()]}), false),
        ("undo", json!({}), true),
        ("redo", json!({}), false),
    ] {
        let s = &mut h.state_mut().session;
        match cmd {
            "undo" => {
                s.undo().unwrap();
            }
            "redo" => {
                s.redo().unwrap();
            }
            _ => {
                s.execute(cmd, &params).unwrap();
            }
        }
        h.run_steps(2);
        assert!(entity_rows(&h).iter().any(|r| r.0 == original));
        assert_eq!(entity_rows(&h).iter().any(|r| r.0 == id && r.1 == "New"), exists, "{cmd}");
    }
}
#[test]
fn cross_document_rename() {
    let mut h = tree();
    let id = first_line_handle(h.state());
    h.state_mut().session.execute("properties.set", &json!({"handles":[id.hex()],"name":"A only"})).unwrap();
    h.run_steps(3);
    let label = entity_rows(&h).into_iter().find(|r| r.0 == id).unwrap().1;
    h.get_by_label(&label).click_secondary();
    h.run_steps(2);
    assert_eq!(h.state().browser.renaming, Some(id));
    let d = app_mixed().session.doc().unwrap().clone();
    h.state_mut().session.open_drawing(d, "B", None);
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().session.doc().unwrap().entity(id).unwrap().common.name, None);
}
#[test]
fn drafting() {
    let mut h = tree();
    h.state_mut().run("ui.workspace.drafting", json!({})).unwrap();
    h.run_steps(3);
    let n = h.state().browser.rebuilds;
    h.state_mut().session.set_selection(vec![first_line_handle(&app_mixed())]);
    h.run_steps(4);
    assert!(!h.state().ui.show_model_browser);
    assert_eq!(n, h.state().browser.rebuilds);
}
#[test]
fn from_canvas() {
    let mut h = tree();
    let id = first_line_handle(h.state());
    let p = h.state().canvas.xf.unwrap().to_screen3(Vec3::new(18., 0., 0.));
    h.hover_at(p);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
        h.run_steps(2);
    }
    assert!(entity_rows(&h).iter().any(|r| r.0 == id && r.2));
}
#[test]
fn idle_cost() {
    let mut report = String::new();
    for n in [1200, 24000] {
        let mut d = Drawing::new_metric();
        for i in 0..n {
            let a = Vec3::new(i as f64, 0., 0.);
            d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a, b: a + Vec3::Y })).unwrap();
        }
        let mut s = Session::empty();
        s.open_drawing(d, "large", None);
        let mut a = CadApp::new(s, Services::default());
        a.ui.show_model_browser = true;
        let mut h = Harness::builder().with_size(vec2(1280., 760.)).build_ui_state(|ui, a: &mut CadApp| browser::show(a, ui), a);
        h.run_steps(5);
        let t = std::time::Instant::now();
        h.run_steps(100);
        let us = t.elapsed().as_micros() / 100;
        report.push_str(&format!("{n} entities: {us} us/frame; rebuilds={}\n", h.state().browser.rebuilds));
        assert_eq!(h.state().browser.rebuilds, 1);
    }
    std::fs::write("/tmp/audit20-cost.txt", report).unwrap();
}
#[test]
fn visibility_click() {
    let mut h = tree();
    let id = first_line_handle(h.state());
    let label = entity_rows(&h).into_iter().find(|r| r.0 == id).unwrap().1;
    let rect = h.get_by_label(&label).rect();
    let pos = egui::pos2(rect.right() - 27., rect.center().y);
    h.hover_at(pos);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
        h.run_steps(2);
    }
    assert!(!h.state().session.doc().unwrap().entity(id).unwrap().common.visible);
    assert!(entity_rows(&h).iter().any(|r| r.0 == id && !r.3));
}
