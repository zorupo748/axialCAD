//! Comprehensive regression tests for drawing aids (OSNAP) at non-zero Z.

use cadcraft_engine::Session;
use cadcraft_engine::doc::{Arc, Circle, Drawing, EntityKind, Line, LwPolyline, Point, Polyline3d, Space};
use cadcraft_engine::geom::{PolyVertex, Vec2, Vec3};
use cadcraft_engine::snap::mode;
use cadcraft_ui_egui::{CadApp, Services};
use egui::{Event, Key, Modifiers, Pos2, vec2};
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

fn add_line(session: &mut Session, a: Vec3, b: Vec3) {
    session.add_entity(EntityKind::Line(Line { a, b })).unwrap();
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

#[test]
fn top_view_line_end_and_mid_preserve_nonzero_z() {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "top_z_nonzero", None);
    add_line(&mut session, Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0));
    add_line(&mut session, Vec3::new(0.0, 10.0, 5.0), Vec3::new(10.0, 10.0, 5.0));
    add_line(&mut session, Vec3::new(0.0, 20.0, -5.0), Vec3::new(10.0, 20.0, -5.0));
    add_line(&mut session, Vec3::new(20.0, 0.0, 5.0), Vec3::new(30.0, 0.0, -5.0));

    session.settings.osmode = mode::END | mode::MID;
    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    let _ = h.state_mut().session.zoom_about(0.6, Vec2::new(15.0, 10.0));
    h.run_steps(3);
    assert!(h.state().session.camera().is_plan(), "default view must be Top/Plan");

    h.state_mut().session.cmdline("line").unwrap();
    h.run_steps(2);

    let xf = h.state().canvas.xf.expect("xf");
    let p_end_z5 = Vec3::new(0.0, 10.0, 5.0);
    let screen_end_z5 = xf.to_screen3(p_end_z5);
    h.event(Event::PointerMoved(screen_end_z5));
    h.run_steps(2);

    let hit1 = h.state().canvas.snap.expect("END snap must hit at Z=5 in Top view");
    assert_eq!(hit1.mode, mode::END);
    assert_eq!(hit1.point3, Some(p_end_z5), "END snap in Top view must preserve Z=5");
    assert_eq!(h.state().canvas.cursor3, Some(p_end_z5), "cursor3 must preserve Z=5");
    assert!(xf.to_screen3(hit1.point3.unwrap()).distance(screen_end_z5) < 1e-3);

    click_at(&mut h, screen_end_z5);

    let p_mid_z_neg5 = Vec3::new(5.0, 20.0, -5.0);
    let screen_mid_z_neg5 = xf.to_screen3(p_mid_z_neg5);
    h.event(Event::PointerMoved(screen_mid_z_neg5));
    h.run_steps(2);

    let hit2 = h.state().canvas.snap.expect("MID snap must hit at Z=-5 in Top view");
    assert_eq!(hit2.mode, mode::MID);
    assert_eq!(hit2.point3, Some(p_mid_z_neg5), "MID snap in Top view must preserve Z=-5");
    assert_eq!(h.state().canvas.cursor3, Some(p_mid_z_neg5), "cursor3 must preserve Z=-5");

    click_at(&mut h, screen_mid_z_neg5);
    finish_enter(&mut h);

    let lines = model_lines(&h);
    assert_eq!(lines.len(), 5);
    let created = &lines[4];
    assert!(created.a.near(p_end_z5, 1e-6), "expected start {:?}, got {:?}", p_end_z5, created.a);
    assert!(created.b.near(p_mid_z_neg5, 1e-6), "expected end {:?}, got {:?}", p_mid_z_neg5, created.b);
}

#[test]
fn orbited_view_line_end_and_mid_preserve_nonzero_z() {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "orbit_z_nonzero", None);
    session.execute("view.swiso", &json!({})).unwrap();
    add_line(&mut session, Vec3::new(0.0, 0.0, 5.0), Vec3::new(10.0, 0.0, 5.0));
    add_line(&mut session, Vec3::new(0.0, 10.0, -5.0), Vec3::new(10.0, 10.0, 15.0));

    session.settings.osmode = mode::END | mode::MID;
    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    let _ = h.state_mut().session.zoom_about(0.5, Vec2::new(5.0, 5.0));
    h.run_steps(3);
    assert!(!h.state().session.camera().is_plan());

    h.state_mut().session.cmdline("line").unwrap();
    h.run_steps(2);

    let xf = h.state().canvas.xf.expect("xf");
    let p_end_z5 = Vec3::new(10.0, 0.0, 5.0);
    let screen1 = xf.to_screen3(p_end_z5);
    h.event(Event::PointerMoved(screen1));
    h.run_steps(2);

    let hit1 = h.state().canvas.snap.expect("END snap in orbited view");
    assert_eq!(hit1.point3, Some(p_end_z5));
    assert_eq!(h.state().canvas.cursor3, Some(p_end_z5));
    click_at(&mut h, screen1);

    let p_mid_sloped = Vec3::new(5.0, 10.0, 5.0);
    let screen2 = xf.to_screen3(p_mid_sloped);
    h.event(Event::PointerMoved(screen2));
    h.run_steps(2);

    let hit2 = h.state().canvas.snap.expect("MID snap on sloped line in orbited view");
    assert_eq!(hit2.point3, Some(p_mid_sloped));
    assert_eq!(h.state().canvas.cursor3, Some(p_mid_sloped));
    click_at(&mut h, screen2);
    finish_enter(&mut h);

    let lines = model_lines(&h);
    assert_eq!(lines.len(), 3);
    assert!(lines[2].a.near(p_end_z5, 1e-6));
    assert!(lines[2].b.near(p_mid_sloped, 1e-6));
}

#[test]
fn top_view_tab_cycles_overlapping_endpoints_at_different_z() {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "tab_cycle_z", None);
    let p_z0 = Vec3::new(0.0, 0.0, 0.0);
    let p_z5 = Vec3::new(0.0, 0.0, 5.0);
    add_line(&mut session, p_z0, Vec3::new(10.0, 0.0, 0.0));
    add_line(&mut session, p_z5, Vec3::new(10.0, 5.0, 5.0));

    session.settings.osmode = mode::END;
    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    let _ = h.state_mut().session.zoom_about(0.5, Vec2::ZERO);
    h.run_steps(3);

    h.state_mut().session.cmdline("line").unwrap();
    h.run_steps(2);

    let xf = h.state().canvas.xf.expect("xf");
    let pos = xf.to_screen3(p_z0);
    h.event(Event::PointerMoved(pos));
    h.run_steps(2);

    let first = h.state().canvas.snap.expect("initial snap").point3.expect("point3");
    h.state_mut().canvas.snap_tab = true;
    h.run_steps(2);
    let second = h.state().canvas.snap.expect("cycled snap").point3.expect("point3");
    assert_ne!(first, second, "Tab must cycle between Z=0 and Z=5 overlapping endpoints in Top view");
    assert!((first == p_z0 && second == p_z5) || (first == p_z5 && second == p_z0));
}

#[test]
fn circle_arc_point_and_polylines_preserve_nonzero_z_in_top_and_orbit() {
    for is_orbit in [false, true] {
        let mut session = Session::empty();
        session.open_drawing(Drawing::new_metric(), "entities_z", None);
        if is_orbit {
            session.execute("view.swiso", &json!({})).unwrap();
        }
        let circle_center = Vec3::new(0.0, 0.0, 5.0);
        let circle_qua = Vec3::new(4.0, 0.0, 5.0);
        session.add_entity(EntityKind::Circle(Circle { center: circle_center, radius: 4.0 })).unwrap();

        let arc_center = Vec3::new(15.0, 0.0, -5.0);
        session.add_entity(EntityKind::Arc(Arc { center: arc_center, radius: 3.0, start: 0.0, end: 1.5 })).unwrap();

        let node_pt = Vec3::new(25.0, 0.0, 7.5);
        session.add_entity(EntityKind::Point(Point { p: node_pt, angle: 0.0 })).unwrap();

        let poly3d_pt = Vec3::new(35.0, 0.0, -3.5);
        session.add_entity(EntityKind::Polyline3d(Polyline3d { points: vec![poly3d_pt, Vec3::new(40.0, 5.0, 4.5)], closed: false })).unwrap();

        let lw_elev = LwPolyline {
            vertices: vec![PolyVertex::new(Vec2::new(45.0, 0.0)), PolyVertex::new(Vec2::new(50.0, 0.0))],
            closed: false,
            const_width: 0.0,
            elevation: 6.0,
            plinegen: false,
        };
        session.add_entity(EntityKind::LwPolyline(lw_elev)).unwrap();

        session.settings.osmode = mode::END | mode::CEN | mode::NOD | mode::QUA;
        let mut app = CadApp::new(session, Services::default());
        app.canvas.zoom_pending = false;
        let mut h = make_harness(app);
        h.state_mut().session.zoom_extents().unwrap();
        let _ = h.state_mut().session.zoom_about(0.5, Vec2::new(25.0, 0.0));
        h.run_steps(3);

        h.state_mut().session.cmdline("line").unwrap();
        h.run_steps(2);
        let xf = h.state().canvas.xf.expect("xf");

        for expected in [circle_center, circle_qua, arc_center, node_pt, poly3d_pt, Vec3::new(45.0, 0.0, 6.0)] {
            let pos = xf.to_screen3(expected);
            h.event(Event::PointerMoved(pos));
            h.run_steps(2);
            let hit = h.state().canvas.snap.unwrap_or_else(|| panic!("expected snap at {expected:?} (orbit={is_orbit})"));
            let p3 = hit.point3.expect("point3");
            assert!(p3.near(expected, 1e-6), "expected {expected:?}, got {p3:?} (orbit={is_orbit})");
            assert!(h.state().canvas.cursor3.unwrap().near(expected, 1e-6));
        }
    }
}

#[test]
fn top_view_ortho_does_not_flatten_nonzero_z_osnap() {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "ortho_osnap_z", None);
    let target = Vec3::new(12.0, 7.0, 5.0);
    add_line(&mut session, target, Vec3::new(20.0, 7.0, 5.0));
    session.settings.osmode = mode::END;
    session.settings.orthomode = true;

    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    let _ = h.state_mut().session.zoom_about(0.4, Vec2::new(16.0, 7.0));
    h.run_steps(3);

    h.state_mut().session.cmdline("line 0,0,0").unwrap();
    h.run_steps(2);
    let xf = h.state().canvas.xf.expect("xf");
    let pos = xf.to_screen3(target);
    assert!(xf.rect.contains(pos), "target {pos:?} must be inside {:?}", xf.rect);
    h.event(Event::PointerMoved(pos));
    h.run_steps(2);
    assert_eq!(h.state().canvas.snap.expect("snap").point3, Some(target));
    click_at(&mut h, pos);
    finish_enter(&mut h);

    let lines = model_lines(&h);
    assert_eq!(lines.len(), 2);
    assert!(lines[1].b.near(target, 1e-6), "OSNAP with ORTHO on must preserve Z=5, got {:?}", lines[1].b);
}

#[test]
fn move_and_3dpoly_preserve_nonzero_z_in_top_view() {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "move_3dpoly_z", None);
    let src = Vec3::new(0.0, 0.0, 5.0);
    let dst = Vec3::new(10.0, 0.0, 12.0);
    add_line(&mut session, src, Vec3::new(0.0, 5.0, 5.0));
    add_line(&mut session, dst, Vec3::new(10.0, 5.0, 12.0));
    session.settings.osmode = mode::END;

    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    let _ = h.state_mut().session.zoom_about(0.5, Vec2::new(5.0, 2.5));
    h.run_steps(3);

    h.state_mut().session.cmdline("3dpoly").unwrap();
    h.run_steps(2);
    let xf = h.state().canvas.xf.expect("xf");
    click_at(&mut h, xf.to_screen3(src));
    click_at(&mut h, xf.to_screen3(dst));
    finish_enter(&mut h);

    let doc = h.state().session.doc().unwrap();
    let poly = doc
        .space(&Space::Model)
        .unwrap()
        .iter()
        .find_map(|e| match &e.kind {
            EntityKind::Polyline3d(p) => Some(p.clone()),
            _ => None,
        })
        .expect("3DPOLY created");
    assert_eq!(poly.points.len(), 2);
    assert!(poly.points[0].near(src, 1e-6));
    assert!(poly.points[1].near(dst, 1e-6));
}

#[test]
fn z0_oneshot_option_still_rejects_elevated_snaps_in_top_view() {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "z0_option_top", None);
    let elevated = Vec3::new(10.0, 0.0, 5.0);
    add_line(&mut session, elevated, Vec3::new(20.0, 0.0, 5.0));
    session.settings.osmode = mode::END;

    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    let _ = h.state_mut().session.zoom_about(0.5, Vec2::new(10.0, 0.0));
    h.run_steps(3);

    h.state_mut().session.cmdline("line 0,0,0").unwrap();
    h.run_steps(2);
    h.state_mut().session.cmdline("Z=0").unwrap();
    h.run_steps(2);
    assert!(h.state().session.current_prompt().unwrap().global_xy_zero);

    let xf = h.state().canvas.xf.expect("xf");
    h.event(Event::PointerMoved(xf.to_screen3(elevated)));
    h.run_steps(2);
    assert!(h.state().canvas.snap.is_none(), "Z=0 mode must still reject elevated endpoints in Top view");
}

#[test]
fn translated_and_inclined_ucs_preserve_wcs_z_in_top_and_orbit() {
    for is_orbit in [false, true] {
        let mut session = Session::empty();
        session.open_drawing(Drawing::new_metric(), "ucs_z", None);
        if is_orbit {
            session.execute("view.swiso", &json!({})).unwrap();
        }
        session
            .execute(
                "ucs.3point",
                &json!({
                    "origin": [0.0, 0.0, 5.0],
                    "x_axis": [10.0, 0.0, 5.0],
                    "y_pt": [0.0, 10.0, 15.0],
                }),
            )
            .unwrap();
        let a = Vec3::new(2.0, 4.0, 12.0);
        let b = Vec3::new(14.0, 8.0, -4.0);
        add_line(&mut session, a, Vec3::new(0.0, 0.0, 0.0));
        add_line(&mut session, b, Vec3::new(20.0, 0.0, 0.0));

        session.settings.osmode = mode::END;
        let mut app = CadApp::new(session, Services::default());
        app.canvas.zoom_pending = false;
        let mut h = make_harness(app);
        h.state_mut().session.zoom_extents().unwrap();
        let _ = h.state_mut().session.zoom_about(0.6, Vec2::new(8.0, 6.0));
        h.run_steps(3);

        h.state_mut().session.cmdline("line").unwrap();
        h.run_steps(2);
        let xf = h.state().canvas.xf.expect("xf");
        click_at(&mut h, xf.to_screen3(a));
        click_at(&mut h, xf.to_screen3(b));
        finish_enter(&mut h);

        let lines = model_lines(&h);
        assert_eq!(lines.len(), 3);
        assert!(lines[2].a.near(a, 1e-6), "orbit={is_orbit} start {:?}", lines[2].a);
        assert!(lines[2].b.near(b, 1e-6), "orbit={is_orbit} end {:?}", lines[2].b);
    }
}

#[test]
fn free_cursor_without_snap_stays_on_work_plane_in_top_and_orbit() {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "free_cursor_policy", None);
    add_line(&mut session, Vec3::new(0.0, 0.0, 5.0), Vec3::new(10.0, 0.0, 5.0));
    session.settings.osmode = 0;

    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    let _ = h.state_mut().session.zoom_about(0.5, Vec2::ZERO);
    h.run_steps(3);

    h.state_mut().session.cmdline("line").unwrap();
    h.run_steps(2);
    let xf = h.state().canvas.xf.expect("xf");
    let pos = xf.rect.center();
    assert!(xf.rect.contains(pos));
    h.event(Event::PointerMoved(pos));
    h.run_steps(2);

    assert!(h.state().canvas.snap.is_none());
    let c3 = h.state().canvas.cursor3.expect("cursor3");
    assert!(c3.z.abs() < 1e-6, "free cursor in World XY must stay at Z=0, got {:?}", c3);
}

#[test]
fn id_and_dist_elevated_points_diagnostic() {
    for is_orbit in [false, true] {
        let mut session = Session::empty();
        session.open_drawing(Drawing::new_metric(), "id_dist_z", None);
        if is_orbit {
            session.execute("view.swiso", &json!({})).unwrap();
        }
        let p_a = Vec3::new(0.0, 0.0, 5.0);
        let p_b = Vec3::new(0.0, 0.0, -5.0);
        // Overlapping Z=0 line at (0,0,0) -> (10,0,0) and elevated Z=5 line at (0,0,5) -> (10,10,5)
        add_line(&mut session, Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0));
        add_line(&mut session, p_a, Vec3::new(10.0, 10.0, 5.0));
        add_line(&mut session, p_b, Vec3::new(10.0, -10.0, -5.0));
        session.settings.osmode = mode::END;

        let mut app = CadApp::new(session, Services::default());
        app.canvas.zoom_pending = false;
        let mut h = make_harness(app);
        h.state_mut().session.zoom_extents().unwrap();
        let _ = h.state_mut().session.zoom_about(0.5, Vec2::ZERO);
        h.run_steps(3);

        let xf = h.state().canvas.xf.expect("xf");

        // Test ID on elevated endpoint p_a = (0, 0, 5)
        h.state_mut().session.log.clear();
        h.state_mut().session.cmdline("id").unwrap();
        h.run_steps(2);
        let pos_a = xf.to_screen3(p_a);
        h.event(Event::PointerMoved(pos_a));
        h.run_steps(2);
        let snap_a = h.state().canvas.snap.expect("ID snap");
        // If Top view picked Z=0 first, Tab to Z=5
        if snap_a.point3 != Some(p_a) {
            h.state_mut().canvas.snap_tab = true;
            h.run_steps(2);
        }
        let snap_a = h.state().canvas.snap.expect("ID snap at p_a");
        assert_eq!(snap_a.point3, Some(p_a), "canvas snap must be p_a (orbit={is_orbit})");
        click_at(&mut h, pos_a);
        let id_log = h.state().session.log.join("\n");
        eprintln!("ID (orbit={is_orbit}) log:\n{id_log}");

        // Test DIST from p_a (0,0,5) to p_b (0,0,-5) -> true 3D distance = 10.0
        h.state_mut().session.log.clear();
        h.state_mut().session.cmdline("dist").unwrap();
        h.run_steps(2);
        h.event(Event::PointerMoved(pos_a));
        h.run_steps(2);
        if h.state().canvas.snap.expect("DIST snap1").point3 != Some(p_a) {
            h.state_mut().canvas.snap_tab = true;
            h.run_steps(2);
        }
        click_at(&mut h, pos_a);

        let pos_b = xf.to_screen3(p_b);
        h.event(Event::PointerMoved(pos_b));
        h.run_steps(2);
        for _ in 0..3 {
            if h.state().canvas.snap.expect("DIST snap2").point3 == Some(p_b) {
                break;
            }
            h.state_mut().canvas.snap_tab = true;
            h.run_steps(2);
        }
        assert_eq!(h.state().canvas.snap.expect("DIST snap2").point3, Some(p_b));
        click_at(&mut h, pos_b);
        let dist_log = h.state().session.log.join("\n");
        eprintln!("DIST (orbit={is_orbit}) log:\n{dist_log}");

        assert!(id_log.contains("Z = 5.0000"), "ID must report Z=5.0000 (orbit={is_orbit}), got: {id_log}");
        assert!(dist_log.contains("Distance = 10.0000"), "DIST must report 10.0000 (orbit={is_orbit}), got: {dist_log}");
        assert!(dist_log.contains("Delta Z = -10.0000"), "DIST must report Delta Z = -10.0000 (orbit={is_orbit}), got: {dist_log}");
    }
}

#[test]
fn id_and_dist_2d_explicit_3d_multiple_points_and_inclined_ucs() {
    let mut s = Session::empty();
    s.open_drawing(Drawing::new_metric(), "id_dist_modes", None);
    add_line(&mut s, Vec3::new(0.0, 0.0, 4.0), Vec3::new(10.0, 0.0, 4.0));

    // 1. 2D Input::Point fallback (z_at)
    s.log.clear();
    s.cmdline("id").unwrap();
    s.input(cadcraft_engine::Input::Point(Vec2::new(5.0, 0.0))).unwrap();
    let log_2d = s.log.join("\n");
    assert!(log_2d.contains("X = 5.0000") && log_2d.contains("Z = 4.0000"), "2D fallback ID: {log_2d}");

    // 2. Explicit 3D coordinates via cmdline
    s.log.clear();
    s.cmdline("id 1,2,3").unwrap();
    let log_id3 = s.log.join("\n");
    assert!(log_id3.contains("X = 1.0000") && log_id3.contains("Y = 2.0000") && log_id3.contains("Z = 3.0000"), "explicit ID: {log_id3}");

    s.log.clear();
    s.cmdline("dist 0,0,5 0,0,-5").unwrap();
    let log_dist3 = s.log.join("\n");
    assert!(log_dist3.contains("Distance = 10.0000") && log_dist3.contains("Delta Z = -10.0000"), "explicit DIST: {log_dist3}");

    // 3. DIST Multiple points in 3D: (0,0,0) -> (0,0,5) [len 5] -> (3,4,5) [len 5] => total 10.0
    s.log.clear();
    s.cmdline("dist").unwrap();
    s.input(cadcraft_engine::Input::Point3(Vec3::new(0.0, 0.0, 0.0))).unwrap();
    s.input(cadcraft_engine::Input::Keyword("Multiple points".into())).unwrap();
    s.input(cadcraft_engine::Input::Point3(Vec3::new(0.0, 0.0, 5.0))).unwrap();
    s.input(cadcraft_engine::Input::Point3(Vec3::new(3.0, 4.0, 5.0))).unwrap();
    s.input(cadcraft_engine::Input::Enter).unwrap();
    let log_multi = s.log.join("\n");
    assert!(log_multi.contains("Distance = 10.0000"), "Multiple points 3D DIST: {log_multi}");

    // 4. Translated/inclined UCS: typed 0,0,0 in UCS converts to WCS origin (0,0,5) once (no double transform).
    s.execute(
        "ucs.3point",
        &json!({
            "origin": [0.0, 0.0, 5.0],
            "x_axis": [10.0, 0.0, 5.0],
            "y_pt": [0.0, 10.0, 15.0],
        }),
    )
    .unwrap();
    s.log.clear();
    s.cmdline("id 0,0,0").unwrap();
    let log_ucs_id = s.log.join("\n");
    assert!(log_ucs_id.contains("X = 0.0000") && log_ucs_id.contains("Y = 0.0000") && log_ucs_id.contains("Z = 5.0000"), "UCS ID: {log_ucs_id}");

    s.log.clear();
    s.cmdline("dist *0,0,5 *0,0,15").unwrap();
    let log_ucs_dist = s.log.join("\n");
    assert!(log_ucs_dist.contains("Distance = 10.0000") && log_ucs_dist.contains("Delta Z = 10.0000"), "UCS DIST: {log_ucs_dist}");
}

#[test]
fn pu_alias_resolves_to_point_and_preserves_purge_and_existing_aliases() {
    let mut s = Session::empty();
    s.open_drawing(Drawing::new_metric(), "pu_alias_test", None);

    assert_eq!(cadcraft_engine::cmd::resolve_alias("pu"), "point");
    assert_eq!(cadcraft_engine::cmd::resolve_alias("PU"), "point");
    assert_eq!(cadcraft_engine::cmd::resolve_alias("Pu"), "point");
    assert_eq!(cadcraft_engine::cmd::resolve_alias("punto"), "point");
    assert_eq!(cadcraft_engine::cmd::resolve_alias("po"), "point");
    assert_eq!(cadcraft_engine::cmd::resolve_alias("point"), "point");
    assert_eq!(cadcraft_engine::cmd::resolve_alias("purge"), "purge");
    assert_eq!(cadcraft_engine::cmd::resolve_alias("-purge"), "purge");

    s.cmdline("pu 3,4,5").unwrap();
    s.cmdline("PUNTO 6,7").unwrap();
    let doc = s.doc().unwrap();
    let pts: Vec<_> = doc
        .space(&Space::Model)
        .unwrap()
        .iter()
        .filter_map(|e| match &e.kind {
            EntityKind::Point(p) => Some(p.p),
            _ => None,
        })
        .collect();
    assert_eq!(pts.len(), 2);
    assert!(pts[0].near(Vec3::new(3.0, 4.0, 0.0), 1e-6) || pts[0].near(Vec3::new(3.0, 4.0, 5.0), 1e-6));
    assert!(pts[1].near(Vec3::new(6.0, 7.0, 0.0), 1e-6));
}

#[test]
fn pu_cursor_click_on_elevated_endpoint_creates_3d_point() {
    for is_orbit in [false, true] {
        let mut session = Session::empty();
        session.open_drawing(Drawing::new_metric(), "pu_click_z", None);
        if is_orbit {
            session.execute("view.swiso", &json!({})).unwrap();
        }
        let target = if is_orbit { Vec3::new(0.0, 20.0, -5.0) } else { Vec3::new(0.0, 10.0, 5.0) };
        add_line(&mut session, target, Vec3::new(10.0, target.y, target.z));
        session.settings.osmode = mode::END;

        let mut app = CadApp::new(session, Services::default());
        app.canvas.zoom_pending = false;
        let mut h = make_harness(app);
        h.state_mut().session.zoom_extents().unwrap();
        let _ = h.state_mut().session.zoom_about(0.5, Vec2::new(5.0, target.y));
        h.run_steps(3);

        h.state_mut().session.cmdline("pu").unwrap();
        h.run_steps(2);
        let xf = h.state().canvas.xf.expect("xf");
        let pos = xf.to_screen3(target);
        assert!(xf.rect.contains(pos));
        h.event(Event::PointerMoved(pos));
        h.run_steps(2);

        let hit = h.state().canvas.snap.expect("END snap for PU");
        assert_eq!(hit.point3, Some(target));
        assert_eq!(h.state().canvas.cursor3, Some(target));

        click_at(&mut h, pos);

        let doc = h.state().session.doc().unwrap();
        let pts: Vec<_> = doc
            .space(&Space::Model)
            .unwrap()
            .iter()
            .filter_map(|e| match &e.kind {
                EntityKind::Point(p) => Some(p.p),
                _ => None,
            })
            .collect();
        assert_eq!(pts.len(), 1, "PU click must create 1 Point (orbit={is_orbit})");
        assert!(pts[0].near(target, 1e-6), "PU Point must preserve exact XYZ {target:?}, got {:?} (orbit={is_orbit})", pts[0]);
    }
}

#[test]
fn bloque_a_arc_ellipse_ray_face3d_ins_gcen_and_nested_insert_preserve_3d() {
    use cadcraft_engine::doc::{Block, Ellipse, Face3d, Insert, MText, RayLine};
    use std::f64::consts::PI;

    for is_orbit in [false, true] {
        let mut session = Session::empty();
        session.open_drawing(Drawing::new_metric(), "bloque_a_z", None);
        if is_orbit {
            session.execute("view.swiso", &json!({})).unwrap();
        }

        // 1. Arc at Z=5: END at (4,0,5) & (0,4,5), MID at 45 deg, QUA at (4,0,5) & (0,4,5)
        let arc_c = Vec3::new(0.0, 0.0, 5.0);
        session.add_entity(EntityKind::Arc(Arc { center: arc_c, radius: 4.0, start: 0.0, end: PI / 2.0 })).unwrap();
        let arc_end1 = Vec3::new(4.0, 0.0, 5.0);
        let arc_mid = Vec3::new(4.0 * (PI / 4.0).cos(), 4.0 * (PI / 4.0).sin(), 5.0);

        // 2. Ellipse at Z=-4 (0..1.5*PI so QUA at PI/2 does not coincide with MID)
        let el_c = Vec3::new(15.0, 0.0, -4.0);
        session
            .add_entity(EntityKind::Ellipse(Ellipse { center: el_c, major: Vec3::new(4.0, 0.0, 0.0), ratio: 0.5, start: 0.0, end: 1.5 * PI }))
            .unwrap();
        let el_qua_top = Vec3::new(15.0, 2.0, -4.0);
        let el_end_bottom = Vec3::new(15.0, -2.0, -4.0);

        // 3. Closed LwPolyline at Z=6 -> GCEN at (25, 2, 6)
        let lw_rect = LwPolyline {
            vertices: vec![
                PolyVertex::new(Vec2::new(23.0, 0.0)),
                PolyVertex::new(Vec2::new(27.0, 0.0)),
                PolyVertex::new(Vec2::new(27.0, 4.0)),
                PolyVertex::new(Vec2::new(23.0, 4.0)),
            ],
            closed: true,
            const_width: 0.0,
            elevation: 6.0,
            plinegen: false,
        };
        session.add_entity(EntityKind::LwPolyline(lw_rect)).unwrap();
        let lw_gcen = Vec3::new(25.0, 2.0, 6.0);

        // 4. MText at Z=7 -> INS
        let mtext_ins = Vec3::new(35.0, 0.0, 7.0);
        session
            .add_entity(EntityKind::MText(MText {
                insert: mtext_ins,
                height: 1.0,
                width: 0.0,
                attach: 1,
                contents: "Z7".into(),
                rotation: 0.0,
                style: "Standard".into(),
                line_spacing: 1.0,
                line_spacing_exact: false,
                columns: None,
            }))
            .unwrap();

        // 5. Face3d with varying Z -> END and edge MID
        let f_c0 = Vec3::new(40.0, 0.0, 2.0);
        let f_c1 = Vec3::new(44.0, 0.0, 6.0);
        session
            .add_entity(EntityKind::Face3d(Face3d { corners: [f_c0, f_c1, Vec3::new(44.0, 4.0, 6.0), Vec3::new(40.0, 4.0, 2.0)], hidden_edges: 0 }))
            .unwrap();
        let f_mid01 = Vec3::new(42.0, 0.0, 4.0);

        // 6. Ray at Z=3 -> END
        let ray_base = Vec3::new(50.0, 0.0, 3.0);
        session.add_entity(EntityKind::Ray(RayLine { base: ray_base, dir: Vec3::new(1.0, 0.0, 0.0) })).unwrap();

        // 7. Nested Insert: inner block has line (1,0,1)->(2,0,1), outer insert at (60,0,5) with scale.z=2 => (61,0,7)->(62,0,7)
        {
            let doc = session.doc_mut().unwrap();
            let h_line = doc.new_handle();
            let mut blk = Block::new("INNER_Z");
            blk.entities
                .push(cadcraft_engine::doc::Entity::new(h_line, EntityKind::Line(Line { a: Vec3::new(1.0, 0.0, 1.0), b: Vec3::new(2.0, 0.0, 1.0) })));
            doc.blocks.insert("INNER_Z".into(), std::sync::Arc::new(blk));
        }
        let ins_pt = Vec3::new(60.0, 0.0, 5.0);
        session
            .add_entity(EntityKind::Insert(Insert {
                block: "INNER_Z".into(),
                insert: ins_pt,
                scale: Vec3::new(1.0, 1.0, 2.0),
                rotation: 0.0,
                attribs: Vec::new(),
                cols: 1,
                rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
            }))
            .unwrap();
        let ins_geom_end = Vec3::new(62.0, 0.0, 7.0);

        session.settings.osmode = mode::END | mode::MID | mode::CEN | mode::QUA | mode::INS | mode::GCEN;
        let mut app = CadApp::new(session, Services::default());
        app.canvas.zoom_pending = false;
        let mut h = make_harness(app);
        h.state_mut().session.zoom_extents().unwrap();
        let _ = h.state_mut().session.zoom_about(0.5, Vec2::new(30.0, 2.0));
        h.run_steps(3);

        h.state_mut().session.cmdline("line").unwrap();
        h.run_steps(2);
        let xf = h.state().canvas.xf.expect("xf");

        let checks = [
            (arc_end1, mode::END, "Arc END"),
            (arc_mid, mode::MID, "Arc MID"),
            (el_c, mode::CEN, "Ellipse CEN"),
            (el_qua_top, mode::QUA, "Ellipse QUA"),
            (el_end_bottom, mode::END, "Ellipse END"),
            (lw_gcen, mode::GCEN, "LwPolyline GCEN"),
            (mtext_ins, mode::INS, "MText INS"),
            (f_mid01, mode::MID, "Face3d edge MID"),
            (ray_base, mode::END, "Ray END"),
            (ins_pt, mode::INS, "Insert INS"),
            (ins_geom_end, mode::END, "Insert internal END"),
        ];
        for (expected, expected_mode, label) in checks {
            let pos = xf.to_screen3(expected);
            h.event(Event::PointerMoved(pos));
            h.run_steps(2);
            let hit = h.state().canvas.snap.unwrap_or_else(|| panic!("{label} missing snap (orbit={is_orbit})"));
            assert_eq!(hit.mode, expected_mode, "{label} mode mismatch (orbit={is_orbit})");
            let p3 = hit.point3.expect("point3");
            assert!(p3.near(expected, 1e-4), "{label}: expected {expected:?}, got {p3:?} (orbit={is_orbit})");
        }
    }
}

#[test]
fn bloque_b_int_real_vs_skew_app_tab_and_nea_3d() {
    for is_orbit in [false, true] {
        let mut session = Session::empty();
        session.open_drawing(Drawing::new_metric(), "bloque_b_z", None);
        if is_orbit {
            session.execute("view.swiso", &json!({})).unwrap();
        }
        // 1. Real 3D intersection at (5, 5, 5)
        add_line(&mut session, Vec3::new(0.0, 5.0, 5.0), Vec3::new(10.0, 5.0, 5.0));
        add_line(&mut session, Vec3::new(5.0, 0.0, 2.0), Vec3::new(5.0, 10.0, 8.0));

        // 2. Skew lines crossing in Top view at (5, 15) at Z=5 and Z=-5
        add_line(&mut session, Vec3::new(0.0, 15.0, 5.0), Vec3::new(10.0, 15.0, 5.0));
        add_line(&mut session, Vec3::new(5.0, 10.0, -5.0), Vec3::new(5.0, 20.0, -5.0));

        // 3. Sloped line for NEA 3D: (0, 30, 0) -> (10, 30, 10)
        add_line(&mut session, Vec3::new(0.0, 30.0, 0.0), Vec3::new(10.0, 30.0, 10.0));

        let mut app = CadApp::new(session, Services::default());
        app.canvas.zoom_pending = false;
        let mut h = make_harness(app);
        h.state_mut().session.zoom_extents().unwrap();
        let _ = h.state_mut().session.zoom_about(0.6, Vec2::new(5.0, 15.0));
        h.run_steps(3);

        h.state_mut().session.cmdline("line").unwrap();
        h.run_steps(2);
        let xf = h.state().canvas.xf.expect("xf");

        // Real 3D INT
        h.state_mut().session.settings.osmode = mode::INT;
        let real_int = Vec3::new(5.0, 5.0, 5.0);
        h.event(Event::PointerMoved(xf.to_screen3(real_int)));
        h.run_steps(2);
        let hit_int = h.state().canvas.snap.expect("real 3D INT");
        assert_eq!(hit_int.mode, mode::INT);
        assert!(hit_int.point3.unwrap().near(real_int, 1e-4), "real INT={:?} (orbit={is_orbit})", hit_int.point3);

        // Skew crossing: INT must return None!
        let skew_top = xf.to_screen3(Vec3::new(5.0, 15.0, 5.0));
        h.event(Event::PointerMoved(skew_top));
        h.run_steps(2);
        assert!(h.state().canvas.snap.is_none(), "skew crossing must NOT produce false INT (orbit={is_orbit})");

        // Skew crossing with APP (only in Top view where they project to the same screen point)
        if !is_orbit {
            h.state_mut().session.settings.osmode = mode::APP;
            h.event(Event::PointerMoved(skew_top));
            h.run_steps(2);
            let app1 = h.state().canvas.snap.expect("APP candidate 1");
            assert_eq!(app1.mode, mode::APP);
            assert!(app1.point3.unwrap().near(Vec3::new(5.0, 15.0, 5.0), 1e-4));

            h.state_mut().canvas.snap_tab = true;
            h.run_steps(2);
            let app2 = h.state().canvas.snap.expect("APP candidate 2 via Tab");
            assert_eq!(app2.mode, mode::APP);
            assert!(app2.point3.unwrap().near(Vec3::new(5.0, 15.0, -5.0), 1e-4));
        }

        // NEA 3D on sloped line at (3, 30, 3)
        h.state_mut().session.settings.osmode = mode::NEA;
        let nea_target = Vec3::new(3.0, 30.0, 3.0);
        h.event(Event::PointerMoved(xf.to_screen3(nea_target)));
        h.run_steps(2);
        let hit_nea = h.state().canvas.snap.expect("NEA 3D");
        assert_eq!(hit_nea.mode, mode::NEA);
        let p_nea = hit_nea.point3.unwrap();
        assert!(p_nea.near(nea_target, 1e-3), "NEA 3D expected {nea_target:?}, got {p_nea:?} (orbit={is_orbit})");
    }
}

#[test]
fn bloque_c_per_3d_and_tan_strict_coplanar_rules() {
    for is_orbit in [false, true] {
        let mut session = Session::empty();
        session.open_drawing(Drawing::new_metric(), "bloque_c_z", None);
        if is_orbit {
            session.execute("view.swiso", &json!({})).unwrap();
        }
        add_line(&mut session, Vec3::new(0.0, 10.0, 5.0), Vec3::new(10.0, 10.0, 5.0));
        session.add_entity(EntityKind::Circle(Circle { center: Vec3::new(20.0, 0.0, 5.0), radius: 4.0 })).unwrap();

        let mut app = CadApp::new(session, Services::default());
        app.canvas.zoom_pending = false;
        let mut h = make_harness(app);
        h.state_mut().session.zoom_extents().unwrap();
        let _ = h.state_mut().session.zoom_about(0.5, Vec2::new(12.0, 5.0));
        h.run_steps(3);
        let xf = h.state().canvas.xf.expect("xf");

        // 1. PER 3D to segment at Z=5 from non-coplanar base (4, 0, -2) -> (4, 10, 5)
        h.state_mut().session.settings.osmode = mode::PER;
        h.state_mut().session.cmdline("line 4,0,-2").unwrap();
        h.run_steps(2);
        let per_seg = Vec3::new(4.0, 10.0, 5.0);
        h.event(Event::PointerMoved(xf.to_screen3(per_seg)));
        h.run_steps(2);
        let hit_per = h.state().canvas.snap.expect("PER 3D on segment");
        assert_eq!(hit_per.mode, mode::PER);
        assert!(hit_per.point3.unwrap().near(per_seg, 1e-4), "PER seg={:?} (orbit={is_orbit})", hit_per.point3);

        // 2. PER 3D to Circle at Z=5 from non-coplanar base (20, -10, -3) -> (20, -4, 5)
        h.state_mut().session.cmdline("\x1b").ok();
        h.state_mut().session.cancel();
        h.state_mut().session.cmdline("line 20,-10,-3").unwrap();
        h.run_steps(2);
        let per_circle = Vec3::new(20.0, -4.0, 5.0);
        h.event(Event::PointerMoved(xf.to_screen3(per_circle)));
        h.run_steps(2);
        let hit_per_c = h.state().canvas.snap.expect("PER 3D on circle");
        assert_eq!(hit_per_c.mode, mode::PER);
        assert!(hit_per_c.point3.unwrap().near(per_circle, 1e-4));

        // 3. Degenerate PER on circle normal axis (20, 0, 10) -> None (no arbitrary choice)
        h.state_mut().session.cancel();
        h.state_mut().session.cmdline("line 20,0,10").unwrap();
        h.run_steps(2);
        h.event(Event::PointerMoved(xf.to_screen3(per_circle)));
        h.run_steps(2);
        assert!(h.state().canvas.snap.is_none(), "degenerate circle axis PER must return None (orbit={is_orbit})");

        // 4. TAN non-coplanar base (20, -8, 0) to Circle at Z=5 -> None!
        h.state_mut().session.settings.osmode = mode::TAN;
        h.state_mut().session.cancel();
        h.state_mut().session.cmdline("line 20,-8,0").unwrap();
        h.run_steps(2);
        // Exact 2D tangent point of (20,-8) on circle (20,0,r=4) is at y = 4^2/8 = 2? No, y = -2, x = 20 + sqrt(12)
        let tan_guess = Vec3::new(20.0 + 12.0f64.sqrt(), -2.0, 5.0);
        h.event(Event::PointerMoved(xf.to_screen3(tan_guess)));
        h.run_steps(2);
        assert!(h.state().canvas.snap.is_none(), "non-coplanar TAN must return None (orbit={is_orbit})");

        // 5. TAN coplanar base (20, -8, 5) to Circle at Z=5 -> exact tangent point at Z=5!
        h.state_mut().session.cancel();
        h.state_mut().session.cmdline("line 20,-8,5").unwrap();
        h.run_steps(2);
        h.event(Event::PointerMoved(xf.to_screen3(tan_guess)));
        h.run_steps(2);
        let hit_tan = h.state().canvas.snap.expect("coplanar TAN on circle");
        assert_eq!(hit_tan.mode, mode::TAN);
        assert!(hit_tan.point3.unwrap().near(tan_guess, 1e-4), "TAN={:?} (orbit={is_orbit})", hit_tan.point3);
    }
}

#[test]
fn bloque_d_ext_3d_par_3d_polar_and_otrack_ucs_plane() {
    // 1. EXT 3D along sloped line (0,0,0) -> (10,0,5): prolongation at (14,0,7)
    {
        let mut session = Session::empty();
        session.open_drawing(Drawing::new_metric(), "bloque_d_ext", None);
        session.execute("view.swiso", &json!({})).unwrap();
        add_line(&mut session, Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 5.0));
        session.settings.osmode = mode::END | mode::EXT;

        let mut app = CadApp::new(session, Services::default());
        app.canvas.zoom_pending = false;
        let mut h = make_harness(app);
        h.state_mut().session.zoom_extents().unwrap();
        let _ = h.state_mut().session.zoom_about(0.5, Vec2::new(7.0, 0.0));
        h.run_steps(3);

        h.state_mut().session.cmdline("line").unwrap();
        h.run_steps(2);
        let xf = h.state().canvas.xf.expect("xf");

        // Acquire endpoint (10,0,5) directly into tracking (deterministic without waiting real-time dwell)
        let end3 = Vec3::new(10.0, 0.0, 5.0);
        h.state_mut().session.tracking.acquired.push(cadcraft_engine::snap::tracking::Acquired::Point {
            at: end3.xy(),
            at3: Some(end3),
            name: "Endpoint",
            ext: None,
        });

        let ext_target = Vec3::new(14.0, 0.0, 7.0);
        h.event(Event::PointerMoved(xf.to_screen3(ext_target)));
        h.run_steps(2);
        let c3 = h.state().canvas.cursor3.expect("EXT 3D cursor3");
        assert!(c3.near(ext_target, 1e-3), "EXT 3D expected {ext_target:?}, got {c3:?}");
    }

    // 2. PAR 3D through base3=(2,2,10) parallel to (0,10,0)->(10,10,5): point (6,2,12)
    {
        let mut session = Session::empty();
        session.open_drawing(Drawing::new_metric(), "bloque_d_par", None);
        session.execute("view.swiso", &json!({})).unwrap();
        add_line(&mut session, Vec3::new(0.0, 10.0, 0.0), Vec3::new(10.0, 10.0, 5.0));
        session.settings.osmode = mode::PAR;

        let mut app = CadApp::new(session, Services::default());
        app.canvas.zoom_pending = false;
        let mut h = make_harness(app);
        h.state_mut().session.zoom_extents().unwrap();
        let _ = h.state_mut().session.zoom_about(0.5, Vec2::new(5.0, 5.0));
        h.run_steps(3);

        h.state_mut().session.cmdline("line 2,2,10").unwrap();
        h.run_steps(2);
        let dir3 = Vec3::new(10.0, 0.0, 5.0).normalized();
        h.state_mut().session.tracking.acquired.push(cadcraft_engine::snap::tracking::Acquired::Parallel {
            dir: dir3.xy(),
            at: Vec2::new(5.0, 10.0),
            at3: Some(dir3),
        });

        let xf = h.state().canvas.xf.expect("xf");
        let par_target = Vec3::new(6.0, 2.0, 12.0);
        h.event(Event::PointerMoved(xf.to_screen3(par_target)));
        h.run_steps(2);
        let c3 = h.state().canvas.cursor3.expect("PAR 3D cursor3");
        assert!(c3.near(par_target, 1e-3), "PAR 3D expected {par_target:?}, got {c3:?}");
    }

    // 3. POLAR in World UCS (preserves base3.z=5) vs Inclined UCS (follows UCS plane, not constant global Z)
    {
        let mut session = Session::empty();
        session.open_drawing(Drawing::new_metric(), "bloque_d_polar_ucs", None);
        session
            .execute(
                "ucs.3point",
                &json!({
                    "origin": [0.0, 0.0, 5.0],
                    "x_axis": [10.0, 0.0, 5.0],
                    "y_pt": [0.0, 10.0, 15.0],
                }),
            )
            .unwrap();
        session.settings.polarmode = true;
        session.settings.osmode = 0;

        let mut app = CadApp::new(session, Services::default());
        app.canvas.zoom_pending = false;
        let mut h = make_harness(app);
        let _ = h.state_mut().session.zoom_about(0.2, Vec2::new(0.0, 5.0));
        h.run_steps(3);

        h.state_mut().session.cmdline("line 0,0,0").unwrap();
        h.run_steps(2);
        let xf = h.state().canvas.xf.expect("xf");
        // In inclined UCS (45 deg around X), local (0, 5, 0) is WCS (0, 5/sqrt(2), 5 + 5/sqrt(2)).
        let ucs = h.state().session.ucs();
        let expected_wcs = ucs.to_world(Vec3::new(0.0, 5.0, 0.0));
        h.event(Event::PointerMoved(xf.to_screen3(expected_wcs)));
        h.run_steps(2);
        let c3 = h.state().canvas.cursor3.expect("POLAR inclined UCS cursor3");
        assert!(c3.near(expected_wcs, 1e-3), "POLAR in inclined UCS must follow UCS plane {expected_wcs:?}, got {c3:?}");
        assert!((c3.z - 5.0).abs() > 1.0, "POLAR in inclined UCS must NOT project to constant global Z=5");
    }
}

#[test]
fn bloque_a_and_d_remaining_entity_matrix() {
    use cadcraft_engine::doc::{Block, DimKind, Dimension, Ellipse, Face3d, Insert, Solid};
    use cadcraft_engine::geom::{FitOptions, Spline};
    use std::f64::consts::PI;

    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "matrix_complete", None);
    session.execute("view.swiso", &json!({})).unwrap();

    // 1. Arc with QUA at Z=5 (0..1.5*PI so QUA at PI/2 does not coincide with MID at 3*PI/4)
    session.add_entity(EntityKind::Arc(Arc { center: Vec3::new(0.0, 0.0, 5.0), radius: 4.0, start: 0.0, end: 1.5 * PI })).unwrap();
    let arc_qua_top = Vec3::new(0.0, 4.0, 5.0);

    // 2. Ellipse END and MID at Z=-4 (0..PI, center (15,0,-4), major (4,0,0), ratio 0.5)
    session
        .add_entity(EntityKind::Ellipse(Ellipse {
            center: Vec3::new(15.0, 0.0, -4.0),
            major: Vec3::new(4.0, 0.0, 0.0),
            ratio: 0.5,
            start: 0.0,
            end: PI,
        }))
        .unwrap();
    let el_end0 = Vec3::new(19.0, 0.0, -4.0);
    let el_mid = Vec3::new(15.0, 2.0, -4.0);

    // 3. LwPolyline MID at Z=6 and Polyline3d MID from (30,0,2) to (34,0,6) -> (32,0,4)
    session
        .add_entity(EntityKind::LwPolyline(LwPolyline {
            vertices: vec![PolyVertex::new(Vec2::new(22.0, 0.0)), PolyVertex::new(Vec2::new(26.0, 0.0))],
            closed: false,
            const_width: 0.0,
            elevation: 6.0,
            plinegen: false,
        }))
        .unwrap();
    let lw_mid = Vec3::new(24.0, 0.0, 6.0);
    session
        .add_entity(EntityKind::Polyline3d(Polyline3d { points: vec![Vec3::new(30.0, 0.0, 2.0), Vec3::new(34.0, 0.0, 6.0)], closed: false }))
        .unwrap();
    let p3d_mid = Vec3::new(32.0, 0.0, 4.0);

    // 4. Open Spline END & MID, Closed Spline GCEN (at Z=0)
    let open_sp = Spline {
        degree: 1,
        closed: false,
        knots: vec![0.0, 0.0, 1.0, 1.0],
        control: vec![Vec3::new(36.0, 0.0, 0.0), Vec3::new(40.0, 0.0, 0.0)],
        weights: Vec::new(),
        fit: Vec::new(),
        fit_opts: FitOptions::default(),
        elevation: 0.0,
    };
    session.add_entity(EntityKind::Spline(open_sp)).unwrap();
    let sp_end = Vec3::new(36.0, 0.0, 0.0);
    let sp_mid = Vec3::new(38.0, 0.0, 0.0);

    let closed_sp = Spline {
        degree: 1,
        closed: true,
        knots: vec![0.0, 0.0, 1.0, 2.0, 3.0, 4.0, 4.0],
        control: vec![
            Vec3::new(42.0, 0.0, 0.0),
            Vec3::new(46.0, 0.0, 0.0),
            Vec3::new(46.0, 4.0, 0.0),
            Vec3::new(42.0, 4.0, 0.0),
            Vec3::new(42.0, 0.0, 0.0),
        ],
        weights: Vec::new(),
        fit: Vec::new(),
        fit_opts: FitOptions::default(),
        elevation: 0.0,
    };
    session.add_entity(EntityKind::Spline(closed_sp)).unwrap();
    let sp_gcen = Vec3::new(44.0, 2.0, 0.0);

    // 5. Solid END at Z=7, Face3d END at Z=8
    let solid_c0 = Vec3::new(50.0, 0.0, 7.0);
    session
        .add_entity(EntityKind::Solid(Solid { corners: [solid_c0, Vec3::new(52.0, 0.0, 7.0), Vec3::new(50.0, 2.0, 7.0), Vec3::new(52.0, 2.0, 7.0)] }))
        .unwrap();
    let face_c0 = Vec3::new(56.0, 0.0, 8.0);
    session
        .add_entity(EntityKind::Face3d(Face3d {
            corners: [face_c0, Vec3::new(58.0, 0.0, 8.0), Vec3::new(58.0, 2.0, 8.0), Vec3::new(56.0, 2.0, 8.0)],
            hidden_edges: 0,
        }))
        .unwrap();

    // 6. Dimension NOD at Z=9
    let dim_p13 = Vec3::new(62.0, 0.0, 9.0);
    session
        .add_entity(EntityKind::Dimension(Dimension {
            kind: DimKind::Linear { rotation: 0.0 },
            defpt: Vec3::new(62.0, 4.0, 9.0),
            text_mid: Vec3::new(64.0, 4.0, 9.0),
            p13: dim_p13,
            p14: Vec3::new(66.0, 0.0, 9.0),
            p15: Vec3::ZERO,
            p16: Vec3::ZERO,
            text: String::new(),
            style: "Standard".into(),
            measurement: 4.0,
            text_rotation: 0.0,
            user_text_pos: false,
            block: None,
            overrides: Default::default(),
            assoc: Vec::new(),
            marks: Default::default(),
        }))
        .unwrap();

    // 7. 2-level nested Insert with translation + rotation + scale.z=2
    // Leaf line (0,0,1) -> (2,0,1); Mid block at (1,0,2) with scale.z=1; Outer block at (70,0,5) with rot=PI/2, scale.z=2 -> leaf end (70,2,11)
    {
        let doc = session.doc_mut().unwrap();
        let h_l = doc.new_handle();
        let mut leaf = Block::new("LEAF_B");
        leaf.entities
            .push(cadcraft_engine::doc::Entity::new(h_l, EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 1.0), b: Vec3::new(2.0, 0.0, 1.0) })));
        doc.blocks.insert("LEAF_B".into(), std::sync::Arc::new(leaf));

        let h_i = doc.new_handle();
        let mut mid = Block::new("MID_B");
        mid.entities.push(cadcraft_engine::doc::Entity::new(
            h_i,
            EntityKind::Insert(Insert {
                block: "LEAF_B".into(),
                insert: Vec3::new(1.0, 0.0, 2.0),
                scale: Vec3::new(1.0, 1.0, 1.0),
                rotation: 0.0,
                attribs: Vec::new(),
                cols: 1,
                rows: 1,
                col_spacing: 0.0,
                row_spacing: 0.0,
            }),
        ));
        doc.blocks.insert("MID_B".into(), std::sync::Arc::new(mid));
    }
    session
        .add_entity(EntityKind::Insert(Insert {
            block: "MID_B".into(),
            insert: Vec3::new(70.0, 0.0, 5.0),
            scale: Vec3::new(1.0, 1.0, 2.0),
            rotation: PI / 2.0,
            attribs: Vec::new(),
            cols: 1,
            rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
        }))
        .unwrap();
    let nested_leaf_end = Vec3::new(70.0, 3.0, 11.0);

    session.settings.osmode = mode::END | mode::MID | mode::CEN | mode::NOD | mode::QUA | mode::GCEN | mode::INS;
    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    let _ = h.state_mut().session.zoom_about(0.5, Vec2::new(35.0, 2.0));
    h.run_steps(3);

    h.state_mut().session.cmdline("line").unwrap();
    h.run_steps(2);
    let xf = h.state().canvas.xf.expect("xf");

    let cases = [
        (arc_qua_top, mode::QUA, "Arc QUA"),
        (el_end0, mode::END, "Ellipse END"),
        (el_mid, mode::MID, "Ellipse MID"),
        (lw_mid, mode::MID, "LwPolyline MID"),
        (p3d_mid, mode::MID, "Polyline3d MID"),
        (sp_end, mode::END, "Spline END"),
        (sp_mid, mode::MID, "Spline MID"),
        (sp_gcen, mode::GCEN, "Spline GCEN"),
        (solid_c0, mode::END, "Solid END"),
        (face_c0, mode::END, "Face3d END"),
        (nested_leaf_end, mode::END, "2-level nested Insert END"),
    ];
    for (expected, expected_mode, label) in cases {
        let pos = xf.to_screen3(expected);
        h.event(Event::PointerMoved(pos));
        h.run_steps(2);
        let hit = h.state().canvas.snap.unwrap_or_else(|| panic!("{label} missing snap"));
        assert_eq!(hit.mode, expected_mode, "{label} mode mismatch");
        assert!(hit.point3.unwrap().near(expected, 1e-3), "{label}: expected {expected:?}, got {:?}", hit.point3);
    }

    // Dimension NOD at Z=9 (tested with NOD active so extension-line END at the same point doesn't shadow NOD)
    h.state_mut().session.settings.osmode = mode::NOD;
    h.event(Event::PointerMoved(xf.to_screen3(dim_p13)));
    h.run_steps(2);
    let hit_dim = h.state().canvas.snap.expect("Dimension NOD");
    assert_eq!(hit_dim.mode, mode::NOD);
    assert!(hit_dim.point3.unwrap().near(dim_p13, 1e-3));

    // 8. OTRACK from elevated acquired point (0, 0, 5) along +X -> (5, 0, 5)
    h.state_mut().session.settings.osmode = 0;
    h.state_mut().session.settings.otrack = true;
    h.state_mut().session.tracking.acquired.push(cadcraft_engine::snap::tracking::Acquired::Point {
        at: Vec2::new(0.0, 0.0),
        at3: Some(Vec3::new(0.0, 0.0, 5.0)),
        name: "Endpoint",
        ext: None,
    });
    let otrack_target = Vec3::new(5.0, 0.0, 5.0);
    h.event(Event::PointerMoved(xf.to_screen3(otrack_target)));
    h.run_steps(2);
    let c3 = h.state().canvas.cursor3.expect("OTRACK cursor3");
    assert!(c3.near(otrack_target, 1e-3), "OTRACK expected {otrack_target:?}, got {c3:?}");
}

#[test]
fn bloque_c_deferred_per_and_tan_3d_and_curves() {
    use cadcraft_engine::doc::{Common, Ellipse};
    use cadcraft_engine::geom::Spline;

    for is_orbit in [false, true] {
        let mut session = Session::new();
        session.settings.osmode = mode::TAN;
        // Coplanar elevated circles at Z=5 and Z=-5
        session.add_entity(EntityKind::Circle(Circle { center: Vec3::new(0.0, 0.0, 5.0), radius: 5.0 })).unwrap();
        session.add_entity(EntityKind::Circle(Circle { center: Vec3::new(25.0, 0.0, 5.0), radius: 3.0 })).unwrap();
        session.add_entity(EntityKind::Circle(Circle { center: Vec3::new(0.0, 0.0, -5.0), radius: 5.0 })).unwrap();
        // Elevated lines at Z=5 and Z=0 (separate XY so Z=5 doesn't shadow Z=0 in Top view)
        add_line(&mut session, Vec3::new(20.0, 0.0, 5.0), Vec3::new(25.0, 0.0, 5.0));
        add_line(&mut session, Vec3::new(20.0, -10.0, 0.0), Vec3::new(25.0, -10.0, 0.0));
        add_line(&mut session, Vec3::new(0.0, 15.0, 5.0), Vec3::new(10.0, 15.0, 5.0));
        // Elevated Ellipse at Z=5 (open arc 0..PI)
        session
            .add_entity(EntityKind::Ellipse(Ellipse {
                center: Vec3::new(50.0, 0.0, 5.0),
                major: Vec3::new(6.0, 0.0, 0.0),
                ratio: 0.5,
                start: 0.0,
                end: std::f64::consts::PI,
            }))
            .unwrap();
        // LwPolyline with curved bulge=1.0 segment at elevation Z=6 (semicircle from (70,0,6) to (76,0,6) curving down)
        session
            .add_entity(EntityKind::LwPolyline(LwPolyline {
                vertices: vec![PolyVertex::with_bulge(Vec2::new(70.0, 0.0), 1.0), PolyVertex::new(Vec2::new(76.0, 0.0))],
                closed: false,
                const_width: 0.0,
                elevation: 6.0,
                plinegen: false,
            }))
            .unwrap();
        // Planar Spline at Z=0
        let sp = Spline::from_control(vec![Vec2::new(90.0, 0.0), Vec2::new(94.0, 6.0), Vec2::new(98.0, 0.0)], 2);
        let _ = session.doc_mut().unwrap().add(&Space::Model, Common::default(), EntityKind::Spline(sp));

        if is_orbit {
            session.execute("view.swiso", &json!({})).unwrap();
        }
        let mut app = CadApp::new(session, Services::default());
        app.canvas.zoom_pending = false;
        let mut h = make_harness(app);
        h.state_mut().session.zoom_extents().unwrap();
        let _ = h.state_mut().session.zoom_about(0.5, Vec2::new(40.0, 5.0));
        h.run_steps(3);
        let xf = h.state().canvas.xf.expect("xf");

        // 1. Deferred TAN on Circle at Z=5 -> second point snapped to (20,0,5)
        h.state_mut().session.settings.osmode = mode::TAN | mode::END;
        h.state_mut().session.cmdline("line").unwrap();
        h.run_steps(2);
        let pick1 = Vec3::new(0.0, 5.0, 5.0);
        h.event(Event::PointerMoved(xf.to_screen3(pick1)));
        h.run_steps(2);
        let hit1 = h.state().canvas.snap.expect("deferred TAN hit");
        assert_eq!(hit1.mode, mode::TAN);
        assert!(hit1.deferred.and_then(|d| d.curve3d).is_some(), "expected 3D deferred curve");
        click_at(&mut h, xf.to_screen3(pick1));

        h.state_mut().session.settings.osmode = mode::END;
        let pick2 = Vec3::new(20.0, 0.0, 5.0);
        h.event(Event::PointerMoved(xf.to_screen3(pick2)));
        h.run_steps(2);
        click_at(&mut h, xf.to_screen3(pick2));
        finish_enter(&mut h);
        let ln = model_lines(&h).pop().expect("created deferred TAN line");
        assert!((ln.a.z - 5.0).abs() < 1e-4 && (ln.b.z - 5.0).abs() < 1e-4, "deferred TAN must stay at Z=5: {ln:?}");
        assert!((ln.a.xy().len() - 5.0).abs() < 1e-4, "tangent point must lie on circle r=5: {ln:?}");
        assert!(ln.b.near(pick2, 1e-4));

        // 2. Deferred TAN on Circle at Z=5 -> non-coplanar second point at (20,-10,0) must fail (no flattening)
        let count_before = model_lines(&h).len();
        h.state_mut().session.settings.osmode = mode::TAN;
        h.state_mut().session.cmdline("line").unwrap();
        h.run_steps(2);
        click_at(&mut h, xf.to_screen3(pick1));
        h.state_mut().session.settings.osmode = mode::END;
        click_at(&mut h, xf.to_screen3(Vec3::new(20.0, -10.0, 0.0)));
        h.event(Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);
        assert_eq!(model_lines(&h).len(), count_before, "non-coplanar deferred TAN must not create a flattened line");

        // 3. Deferred TAN -> Deferred TAN on two coplanar circles at Z=5 (belt tangent)
        h.state_mut().session.settings.osmode = mode::TAN;
        h.state_mut().session.cmdline("line").unwrap();
        h.run_steps(2);
        click_at(&mut h, xf.to_screen3(Vec3::new(0.0, 5.0, 5.0)));
        click_at(&mut h, xf.to_screen3(Vec3::new(25.0, 3.0, 5.0)));
        finish_enter(&mut h);
        let belt = model_lines(&h).pop().expect("belt tangent at Z=5");
        assert!((belt.a.z - 5.0).abs() < 1e-4 && (belt.b.z - 5.0).abs() < 1e-4, "belt tangent must be at Z=5: {belt:?}");
        assert!((belt.a.xy().len() - 5.0).abs() < 1e-4);
        assert!(((belt.b.xy() - Vec2::new(25.0, 0.0)).len() - 3.0).abs() < 1e-4);

        // 4. Deferred TAN -> Deferred TAN on non-coplanar circles (Z=5 vs Z=-5) must NOT create a line
        let count_before = model_lines(&h).len();
        h.state_mut().session.settings.osmode = mode::TAN;
        h.state_mut().session.cmdline("line").unwrap();
        h.run_steps(2);
        click_at(&mut h, xf.to_screen3(Vec3::new(0.0, 5.0, 5.0)));
        click_at(&mut h, xf.to_screen3(Vec3::new(0.0, 5.0, -5.0)));
        h.event(Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);
        assert_eq!(model_lines(&h).len(), count_before, "non-coplanar belt TAN must not create a line");

        // 5. Deferred PER on Line at Z=5 -> second point at Z=0 creates true 3D perpendicular (a.z=5, b.z=0)
        h.state_mut().session.settings.osmode = mode::PER;
        h.state_mut().session.cmdline("line").unwrap();
        h.run_steps(2);
        click_at(&mut h, xf.to_screen3(Vec3::new(5.0, 15.0, 5.0)));
        h.state_mut().session.settings.osmode = mode::END;
        let end_z0 = Vec3::new(20.0, -10.0, 0.0);
        click_at(&mut h, xf.to_screen3(end_z0));
        finish_enter(&mut h);
        let per3d = model_lines(&h).pop().expect("3D deferred PER line");
        assert!(per3d.a.near(Vec3::new(20.0, 15.0, 5.0), 1e-3), "deferred PER foot={:?}", per3d.a);
        assert!(per3d.b.near(end_z0, 1e-3));

        // 6. Ellipse at Z=5: PER from Z=0 succeeds; TAN coplanar (Z=5) succeeds; TAN non-coplanar (Z=0) -> None
        h.state_mut().session.settings.osmode = mode::PER;
        h.state_mut().session.cmdline("line 50,10,0").unwrap();
        h.run_steps(2);
        h.event(Event::PointerMoved(xf.to_screen3(Vec3::new(50.0, 3.0, 5.0))));
        h.run_steps(2);
        let hit_el_per = h.state().canvas.snap.expect("Ellipse 3D PER");
        assert_eq!(hit_el_per.mode, mode::PER);
        assert!(hit_el_per.point3.unwrap().near(Vec3::new(50.0, 3.0, 5.0), 1e-3));
        h.event(Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);

        h.state_mut().session.settings.osmode = mode::TAN;
        h.state_mut().session.cmdline("line 60,0,0").unwrap();
        h.run_steps(2);
        h.event(Event::PointerMoved(xf.to_screen3(Vec3::new(53.6, 2.4, 5.0))));
        h.run_steps(2);
        assert!(h.state().canvas.snap.is_none(), "non-coplanar Ellipse TAN must be None (orbit={is_orbit})");
        h.event(Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);

        h.state_mut().session.cmdline("line 60,0,5").unwrap();
        h.run_steps(2);
        h.event(Event::PointerMoved(xf.to_screen3(Vec3::new(53.6, 2.4, 5.0))));
        h.run_steps(2);
        let hit_el_tan = h.state().canvas.snap.expect("coplanar Ellipse TAN");
        assert_eq!(hit_el_tan.mode, mode::TAN);
        assert!((hit_el_tan.point3.unwrap().z - 5.0).abs() < 1e-4);
        h.event(Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);

        // 7. LwPolyline curved segment (bulge=1.0) at Z=6: MID, CEN, TAN (coplanar Z=6 vs Z=0)
        h.state_mut().session.settings.osmode = mode::MID | mode::CEN;
        h.state_mut().session.cmdline("line").unwrap();
        h.run_steps(2);
        let bulge_mid = Vec3::new(73.0, -3.0, 6.0);
        h.event(Event::PointerMoved(xf.to_screen3(bulge_mid)));
        h.run_steps(2);
        let hit_bulge_mid = h.state().canvas.snap.expect("LwPolyline bulge MID");
        assert_eq!(hit_bulge_mid.mode, mode::MID);
        assert!(hit_bulge_mid.point3.unwrap().near(bulge_mid, 1e-3));
        let bulge_cen = Vec3::new(73.0, 0.0, 6.0);
        h.event(Event::PointerMoved(xf.to_screen3(bulge_cen)));
        h.run_steps(2);
        let hit_bulge_cen = h.state().canvas.snap.expect("LwPolyline bulge CEN");
        assert_eq!(hit_bulge_cen.mode, mode::CEN);
        assert!(hit_bulge_cen.point3.unwrap().near(bulge_cen, 1e-3));
        h.event(Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);

        h.state_mut().session.settings.osmode = mode::TAN;
        h.state_mut().session.cmdline("line 80,-3,6").unwrap();
        h.run_steps(2);
        h.event(Event::PointerMoved(xf.to_screen3(Vec3::new(73.0, -3.0, 6.0))));
        h.run_steps(2);
        let hit_bulge_tan = h.state().canvas.snap.expect("coplanar LwPolyline bulge TAN");
        assert_eq!(hit_bulge_tan.mode, mode::TAN);
        assert!((hit_bulge_tan.point3.unwrap().z - 6.0).abs() < 1e-4);
        h.event(Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);

        // 8. Spline at Z=0: PER from Z=5 succeeds; TAN from Z=5 (non-coplanar) -> None; TAN from Z=0 -> Some
        h.state_mut().session.settings.osmode = mode::PER;
        h.state_mut().session.cmdline("line 94,10,5").unwrap();
        h.run_steps(2);
        h.event(Event::PointerMoved(xf.to_screen3(Vec3::new(94.0, 3.0, 0.0))));
        h.run_steps(2);
        let hit_sp_per = h.state().canvas.snap.expect("Spline PER from Z=5");
        assert_eq!(hit_sp_per.mode, mode::PER);
        assert!(hit_sp_per.point3.unwrap().near(Vec3::new(94.0, 3.0, 0.0), 1e-2));
        h.event(Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);

        h.state_mut().session.settings.osmode = mode::TAN;
        h.state_mut().session.cmdline("line 85,4,5").unwrap();
        h.run_steps(2);
        h.event(Event::PointerMoved(xf.to_screen3(Vec3::new(94.0, 3.0, 0.0))));
        h.run_steps(2);
        assert!(h.state().canvas.snap.is_none(), "non-coplanar Spline TAN must be None");
        h.event(Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);

        h.state_mut().session.cmdline("line 85,4,0").unwrap();
        h.run_steps(2);
        h.event(Event::PointerMoved(xf.to_screen3(Vec3::new(94.0, 3.0, 0.0))));
        h.run_steps(2);
        let hit_sp_tan = h.state().canvas.snap.expect("coplanar Spline TAN");
        assert_eq!(hit_sp_tan.mode, mode::TAN);
    }
}

#[test]
fn bloque_c_inclined_ucs_deferred_tan() {
    let mut session = Session::new();
    // Inclined UCS: origin (0,0,5), rotated 30 deg around X
    session.cmdline("ucs o 0,0,5").unwrap();
    session.cmdline("ucs x 30").unwrap();
    // Draw Circle and Line in that inclined UCS plane
    session.cmdline("circle 0,0 5").unwrap();
    session.cmdline("line 20,0 25,0 ").unwrap();
    session.execute("view.swiso", &json!({})).unwrap();
    let ucs = session.ucs();

    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let mut h = make_harness(app);
    h.state_mut().session.zoom_extents().unwrap();
    let _ = h.state_mut().session.zoom_about(0.5, Vec2::new(5.0, 0.0));
    h.run_steps(3);
    let xf = h.state().canvas.xf.expect("xf");

    h.state_mut().session.settings.osmode = mode::TAN;
    h.state_mut().session.cmdline("line").unwrap();
    h.run_steps(2);
    let pick_circle = ucs.to_world(Vec3::new(0.0, 5.0, 0.0));
    click_at(&mut h, xf.to_screen3(pick_circle));

    h.state_mut().session.settings.osmode = mode::END;
    let pick_end = ucs.to_world(Vec3::new(20.0, 0.0, 0.0));
    click_at(&mut h, xf.to_screen3(pick_end));
    finish_enter(&mut h);

    let ln = model_lines(&h).pop().expect("inclined UCS deferred TAN line");
    let a_local = ucs.to_local(ln.a);
    let b_local = ucs.to_local(ln.b);
    assert!(a_local.z.abs() < 1e-4 && b_local.z.abs() < 1e-4, "must lie in inclined UCS plane: {a_local:?} -> {b_local:?}");
    assert!((a_local.xy().len() - 5.0).abs() < 1e-4);
    assert!(b_local.near(Vec3::new(20.0, 0.0, 0.0), 1e-4));
}
