//! Acceptance tests for BUG-004 (Task 2 — 3D Intersections & OSNAP).
//!
//! Covers:
//! 1. Exact Drawing6 two-circle 3D intersection with reproducible mouse events (`PointerMoved` + `PointerButton`)
//!    and `OSMODE = 5231`, drawing a `LINE` between both intersections and verifying exact XYZ coordinates.
//! 2. False positives: skew 3D lines and non-intersecting 3D arcs/circles must NOT snap to `INT`.
//! 3. `APPARENT INTERSECTION` (`APP`) on skew 3D lines.
//! 4. Different UCS (SCP) preserving exact WCS XYZ intersection coordinates.
//! 5. Performance on large drawings (2,000+ entities).

use std::time::Instant;

use cadcraft_engine::Session;
use cadcraft_engine::doc::{Arc, Circle, Drawing, EntityKind, Line, Space};
use cadcraft_engine::geom::{Vec2, Vec3};
use cadcraft_engine::snap::mode;
use cadcraft_ui_egui::{CadApp, Services};
use egui::{Event, Key, Modifiers, Pos2, vec2};
use egui_kittest::Harness;
use serde_json::json;

const EPS: f64 = 1e-6;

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

fn click_at(h: &mut Harness<'static, CadApp>, pos: Pos2) {
    h.event(Event::PointerMoved(pos));
    h.run_steps(2);
    h.event(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.event(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

fn finish_enter(h: &mut Harness<'static, CadApp>) {
    h.event(Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

fn model_lines(h: &Harness<'static, CadApp>) -> Vec<Line> {
    let doc = h.state().session.doc().unwrap();
    doc.space(&Space::Model)
        .unwrap()
        .iter()
        .filter_map(|e| match &e.kind {
            EntityKind::Line(l) => Some(l.clone()),
            _ => None,
        })
        .collect()
}

fn assert_vec3_near(actual: Vec3, expected: Vec3, tol: f64, label: &str) {
    let d = actual.dist(expected);
    assert!(
        d <= tol,
        "{label}: expected ({:.9}, {:.9}, {:.9}), got ({:.9}, {:.9}, {:.9}) (dist={:.3e})",
        expected.x,
        expected.y,
        expected.z,
        actual.x,
        actual.y,
        actual.z,
        d
    );
}

fn add_drawing6_circles(session: &mut Session) {
    // Circle A: center (100, 100, 156.06601717798213), radius 106.06601717798213, normal (0, 0, 1)
    session
        .add_entity_with_extrusion(
            EntityKind::Circle(Circle { center: Vec3::new(100.0, 100.0, 156.06601717798213), radius: 106.06601717798213 }),
            Vec3::new(0.0, 0.0, 1.0),
        )
        .unwrap();

    // Circle B: center (175, 100, 50), radius 129.9038105676658, normal (-1, 0, 0)
    session
        .add_entity_with_extrusion(
            EntityKind::Circle(Circle { center: Vec3::new(175.0, 100.0, 50.0), radius: 129.9038105676658 }),
            Vec3::new(-1.0, 0.0, 0.0),
        )
        .unwrap();
}

#[test]
fn drawing6_circle_intersections_mouse_line_osmode_5231() {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "drawing6_int", None);
    add_drawing6_circles(&mut session);

    // OSMODE = 5231 (includes INT)
    session.settings.osmode = 5231;
    assert_ne!(session.settings.osmode & mode::INT, 0);

    session.execute("view.swiso", &json!({})).unwrap();
    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);

    h.state_mut().session.zoom_extents().unwrap();
    h.run_steps(3);

    let p1 = Vec3::new(175.0, 25.0, 156.06601717798213);
    let p2 = Vec3::new(175.0, 175.0, 156.06601717798213);

    // Start LINE command
    h.state_mut().session.cmdline("line").unwrap();
    h.run_steps(2);

    let xf = h.state().canvas.xf.expect("canvas transform must be available");
    let s1 = xf.to_screen3(p1);
    let s2 = xf.to_screen3(p2);

    // Hover over intersection 1
    h.event(Event::PointerMoved(s1));
    h.run_steps(2);
    let hit1 = h.state().canvas.snap.expect("must snap to intersection 1");
    assert_eq!(hit1.mode, mode::INT, "expected INT snap at intersection 1");
    assert_vec3_near(hit1.point3.expect("hit1 point3"), p1, EPS, "Drawing6 intersection 1");

    // Click intersection 1
    click_at(&mut h, s1);

    // Hover over intersection 2
    h.event(Event::PointerMoved(s2));
    h.run_steps(2);
    let hit2 = h.state().canvas.snap.expect("must snap to intersection 2");
    assert_eq!(hit2.mode, mode::INT, "expected INT snap at intersection 2");
    assert_vec3_near(hit2.point3.expect("hit2 point3"), p2, EPS, "Drawing6 intersection 2");

    // Click intersection 2 and finish LINE
    click_at(&mut h, s2);
    finish_enter(&mut h);

    let lines = model_lines(&h);
    assert_eq!(lines.len(), 1, "expected 1 line drawn between intersections");
    assert_vec3_near(lines[0].a, p1, EPS, "Line start XYZ");
    assert_vec3_near(lines[0].b, p2, EPS, "Line end XYZ");
}

#[test]
fn skew_lines_and_non_intersecting_arcs_do_not_false_positive_int() {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "skew_false_pos", None);

    // Skew lines crossing in XY projection at (5, 5), at Z=0 and Z=10
    session.add_entity(EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(10.0, 10.0, 0.0) })).unwrap();
    session.add_entity(EntityKind::Line(Line { a: Vec3::new(0.0, 10.0, 10.0), b: Vec3::new(10.0, 0.0, 10.0) })).unwrap();

    // Non-intersecting 3D arcs crossing in XY projection near (25, 5), at Z=0 and Z=10
    session.add_entity(EntityKind::Arc(Arc { center: Vec3::new(25.0, 0.0, 0.0), radius: 5.0, start: 0.0, end: std::f64::consts::PI })).unwrap();
    session
        .add_entity(EntityKind::Arc(Arc {
            center: Vec3::new(25.0, 10.0, 10.0),
            radius: 5.0,
            start: std::f64::consts::PI,
            end: std::f64::consts::TAU,
        }))
        .unwrap();

    session.settings.osmode = mode::INT;
    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    let _ = h.state_mut().session.zoom_about(0.7, Vec2::new(12.5, 5.0));
    h.run_steps(3);

    h.state_mut().session.cmdline("line").unwrap();
    h.run_steps(2);

    let xf = h.state().canvas.xf.expect("xf");

    // Hover over skew lines apparent crossing (5, 5, 0)
    let s_lines = xf.to_screen3(Vec3::new(5.0, 5.0, 0.0));
    h.event(Event::PointerMoved(s_lines));
    h.run_steps(2);
    if let Some(hit) = h.state().canvas.snap {
        assert_ne!(hit.mode, mode::INT, "skew 3D lines must NOT snap to INT");
    }

    // Hover over non-intersecting arcs apparent crossing (25, 5, 0)
    let s_arcs = xf.to_screen3(Vec3::new(25.0, 5.0, 0.0));
    h.event(Event::PointerMoved(s_arcs));
    h.run_steps(2);
    if let Some(hit) = h.state().canvas.snap {
        assert_ne!(hit.mode, mode::INT, "non-intersecting 3D arcs must NOT snap to INT");
    }
}

#[test]
fn apparent_intersection_snaps_on_skew_lines() {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "app_int_skew", None);

    session.add_entity(EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(10.0, 10.0, 0.0) })).unwrap();
    session.add_entity(EntityKind::Line(Line { a: Vec3::new(0.0, 10.0, 10.0), b: Vec3::new(10.0, 0.0, 10.0) })).unwrap();

    session.settings.osmode = mode::APP;
    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    let _ = h.state_mut().session.zoom_about(0.7, Vec2::new(5.0, 5.0));
    h.run_steps(3);

    h.state_mut().session.cmdline("line").unwrap();
    h.run_steps(2);

    let xf = h.state().canvas.xf.expect("xf");
    let s_cross = xf.to_screen3(Vec3::new(5.0, 5.0, 0.0));
    h.event(Event::PointerMoved(s_cross));
    h.run_steps(2);

    let hit = h.state().canvas.snap.expect("APPARENT INTERSECTION must snap on skew lines");
    assert_eq!(hit.mode, mode::APP);
}

#[test]
fn drawing6_intersections_with_custom_ucs_preserve_wcs_xyz() {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "drawing6_ucs", None);
    add_drawing6_circles(&mut session);

    session.execute("view.swiso", &json!({})).unwrap();
    // Set a translated and rotated UCS
    session
        .execute(
            "ucs.3point",
            &json!({
                "origin": [50.0, 50.0, 20.0],
                "x_axis": [50.0, 60.0, 20.0],
                "y_pt": [40.0, 50.0, 20.0],
            }),
        )
        .unwrap();
    session.settings.osmode = 5231;

    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    h.run_steps(3);

    let p1 = Vec3::new(175.0, 25.0, 156.06601717798213);
    h.state_mut().session.cmdline("line").unwrap();
    h.run_steps(2);

    let xf = h.state().canvas.xf.expect("xf");
    let s1 = xf.to_screen3(p1);
    h.event(Event::PointerMoved(s1));
    h.run_steps(2);

    let hit = h.state().canvas.snap.expect("must snap to Drawing6 intersection under custom UCS");
    assert_eq!(hit.mode, mode::INT);
    assert_vec3_near(hit.point3.expect("hit point3"), p1, EPS, "Drawing6 intersection under custom UCS");
}

#[test]
fn large_drawing_intersection_snap_performance() {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "large_perf", None);
    add_drawing6_circles(&mut session);

    // Add 2,000 background entities
    for i in 0..1000 {
        let offset = (i as f64) * 0.5;
        session
            .add_entity(EntityKind::Line(Line { a: Vec3::new(-500.0 + offset, -500.0, 0.0), b: Vec3::new(-500.0 + offset, -400.0, 0.0) }))
            .unwrap();
        session.add_entity(EntityKind::Circle(Circle { center: Vec3::new(500.0 + offset, 500.0, 0.0), radius: 2.0 })).unwrap();
    }

    session.execute("view.swiso", &json!({})).unwrap();
    session.settings.osmode = 5231;
    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    h.run_steps(3);

    let p1 = Vec3::new(175.0, 25.0, 156.06601717798213);
    h.state_mut().session.cmdline("line").unwrap();
    h.run_steps(2);

    let xf = h.state().canvas.xf.expect("xf");
    let s1 = xf.to_screen3(p1);

    let t0 = Instant::now();
    h.event(Event::PointerMoved(s1));
    h.run_steps(2);
    let elapsed = t0.elapsed();

    let hit = h.state().canvas.snap.expect("must snap to Drawing6 intersection in large drawing");
    assert_eq!(hit.mode, mode::INT);
    assert_vec3_near(hit.point3.expect("hit point3"), p1, EPS, "Drawing6 intersection in large drawing");
    assert!(elapsed.as_millis() < 2000, "snap evaluation on 2,002-entity drawing took too long: {:?}", elapsed);
}
