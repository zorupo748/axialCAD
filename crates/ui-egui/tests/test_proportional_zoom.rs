use cadcraft_doc::Drawing;
use cadcraft_engine::Session;
use cadcraft_geom::{Vec2, Vec3};
use cadcraft_ui_egui::{CadApp, Services};
use egui::{Event, Modifiers, MouseWheelUnit, Pos2, Rect, TouchPhase, vec2};
use serde_json::json;

fn create_test_app() -> (CadApp, egui::Context) {
    let mut session = Session::empty();
    let mut doc = Drawing::new_metric();
    doc.add(
        &cadcraft_doc::Space::Model,
        cadcraft_doc::Common::default(),
        cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(100.0, 100.0, 0.0) }),
    )
    .unwrap();
    session.open_drawing(doc, "ProportionalZoomTest", None);
    session.viewport_px = (1200.0, 800.0);
    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    let ctx = egui::Context::default();
    (app, ctx)
}

fn run_frame(app: &mut CadApp, ctx: &egui::Context, events: Vec<Event>) {
    let screen_rect = Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0));
    let mut viewports = egui::ViewportIdMap::default();
    viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
    let raw = egui::RawInput { screen_rect: Some(screen_rect), focused: true, viewports, events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
}

#[test]
fn test_extreme_zoom_out_and_zoom_in_is_multiplicative() {
    let (mut app, ctx) = create_test_app();
    run_frame(&mut app, &ctx, vec![Event::PointerMoved(egui::pos2(600.0, 400.0))]);
    let center = app.canvas.rect.expect("canvas rect").center();

    let initial_height = app.session.camera().height;
    assert!(initial_height > 0.0);

    // Zoom way out with 60 mouse wheel notches
    for _ in 0..60 {
        run_frame(
            &mut app,
            &ctx,
            vec![
                Event::PointerMoved(center),
                Event::MouseWheel { unit: MouseWheelUnit::Line, delta: vec2(0.0, -1.0), modifiers: Modifiers::default(), phase: TouchPhase::Move },
            ],
        );
    }

    let zoomed_out_height = app.session.camera().height;
    assert!(zoomed_out_height > initial_height * 100.0, "should be zoomed way out");

    // Zoom back in 1 notch: must be strictly proportional to current height, not a fixed/runaway step
    run_frame(
        &mut app,
        &ctx,
        vec![
            Event::PointerMoved(center),
            Event::MouseWheel { unit: MouseWheelUnit::Line, delta: vec2(0.0, 1.0), modifiers: Modifiers::default(), phase: TouchPhase::Move },
        ],
    );

    let after_one_in = app.session.camera().height;
    let ratio = zoomed_out_height / after_one_in;
    let expected_factor = app.session.wheel_zoom_factor(f64::from(ctx.options(|o| o.input_options.line_scroll_speed)));
    assert!((ratio - expected_factor).abs() < 1e-6, "one zoom-in notch after extreme zoom-out must scale by {expected_factor}, got {ratio}");

    // Zoom in the remaining 59 notches: should return to initial_height
    for _ in 0..59 {
        run_frame(
            &mut app,
            &ctx,
            vec![
                Event::PointerMoved(center),
                Event::MouseWheel { unit: MouseWheelUnit::Line, delta: vec2(0.0, 1.0), modifiers: Modifiers::default(), phase: TouchPhase::Move },
            ],
        );
    }

    let final_height = app.session.camera().height;
    assert!(
        (final_height - initial_height).abs() / initial_height < 1e-6,
        "exact inverse zoom-out/zoom-in should restore initial height {initial_height}, got {final_height}"
    );
}

#[test]
fn test_zoom_factor_acceptance_2d_3d_scales_and_speeds() {
    use cadcraft_geom::OrbitCamera;
    use std::f64::consts::{FRAC_PI_4, FRAC_PI_6};

    let cases: &[(&str, f64, bool, MouseWheelUnit, f32)] = &[
        ("2D_scale_0.01_line_1", 0.01, false, MouseWheelUnit::Line, 1.0),
        ("2D_scale_100_line_1", 100.0, false, MouseWheelUnit::Line, 1.0),
        ("2D_scale_100000_line_1", 100_000.0, false, MouseWheelUnit::Line, 1.0),
        ("3D_iso_scale_100_line_1", 100.0, true, MouseWheelUnit::Line, 1.0),
        ("3D_iso_scale_100000_line_3", 100_000.0, true, MouseWheelUnit::Line, 3.0),
        ("2D_scale_100_line_0.5", 100.0, false, MouseWheelUnit::Line, 0.5),
        ("3D_iso_scale_100_line_2", 100.0, true, MouseWheelUnit::Line, 2.0),
    ];

    for &(label, doc_scale, is_3d, unit, step_dy) in cases {
        let mut session = Session::empty();
        let mut doc = Drawing::new_metric();
        doc.add(
            &cadcraft_doc::Space::Model,
            cadcraft_doc::Common::default(),
            cadcraft_doc::EntityKind::Line(cadcraft_doc::Line {
                a: Vec3::new(0.0, 0.0, 0.0),
                b: Vec3::new(doc_scale, doc_scale, if is_3d { doc_scale * 0.5 } else { 0.0 }),
            }),
        )
        .unwrap();
        session.open_drawing(doc, label, None);
        session.viewport_px = (1200.0, 800.0);
        if is_3d {
            session.set_camera(OrbitCamera {
                target: Vec3::new(doc_scale * 0.5, doc_scale * 0.5, 0.0),
                azimuth: -3.0 * FRAC_PI_4,
                elevation: FRAC_PI_6,
                height: doc_scale * 1.5,
            });
        } else {
            let mut cam = session.camera();
            cam.height = doc_scale * 1.5;
            session.set_camera(cam);
        }

        let mut app = CadApp::new(session, Services::default());
        app.canvas.zoom_pending = false;
        let ctx = egui::Context::default();

        run_frame(&mut app, &ctx, vec![Event::PointerMoved(egui::pos2(600.0, 400.0))]);
        let center = app.canvas.rect.expect("canvas rect").center();

        let line_speed = ctx.options(|o| o.input_options.line_scroll_speed);
        let wheel_pts = match unit {
            MouseWheelUnit::Line => step_dy * line_speed,
            MouseWheelUnit::Point => step_dy,
            MouseWheelUnit::Page => step_dy * 800.0,
        };
        let expected_factor = app.session.wheel_zoom_factor(f64::from(wheel_pts));

        // 1. Measure effective factor BEFORE zooming out
        let h_before_0 = app.session.camera().height;
        run_frame(
            &mut app,
            &ctx,
            vec![
                Event::PointerMoved(center),
                Event::MouseWheel { unit, delta: vec2(0.0, step_dy), modifiers: Modifiers::default(), phase: TouchPhase::Move },
            ],
        );
        let h_after_0 = app.session.camera().height;
        let ratio_before = h_before_0 / h_after_0;

        // 2. Zoom way out (50 steps)
        for _ in 0..50 {
            run_frame(
                &mut app,
                &ctx,
                vec![
                    Event::PointerMoved(center),
                    Event::MouseWheel { unit, delta: vec2(0.0, -step_dy), modifiers: Modifiers::default(), phase: TouchPhase::Move },
                ],
            );
        }

        // 3. Measure effective factor AFTER zooming way out
        let h_before_1 = app.session.camera().height;
        run_frame(
            &mut app,
            &ctx,
            vec![
                Event::PointerMoved(center),
                Event::MouseWheel { unit, delta: vec2(0.0, step_dy), modifiers: Modifiers::default(), phase: TouchPhase::Move },
            ],
        );
        let h_after_1 = app.session.camera().height;
        let ratio_after = h_before_1 / h_after_1;

        eprintln!(
            "[ZOOM_ACCEPT] {label}: expected={expected_factor:.6} | before: {h_before_0:.4e} -> {h_after_0:.4e} (ratio={ratio_before:.6}) | after: {h_before_1:.4e} -> {h_after_1:.4e} (ratio={ratio_after:.6})"
        );

        assert!(
            (ratio_before - expected_factor).abs() < 1e-6,
            "{label}: ratio_before {ratio_before} != expected {expected_factor}"
        );
        assert!(
            (ratio_after - expected_factor).abs() < 1e-6,
            "{label}: ratio_after {ratio_after} != expected {expected_factor}"
        );
    }
}

#[test]
fn test_zoomfactor_scales_wheel_step_proportionally() {
    let mut s = Session::empty();
    s.open_drawing(Drawing::new_metric(), "zf_test", None);

    s.execute("setvar", &json!({ "name": "ZOOMFACTOR", "value": 60 })).unwrap();
    let f60 = s.wheel_zoom_factor(40.0);
    let f60_inv = s.wheel_zoom_factor(-40.0);
    assert!((f60 * f60_inv - 1.0).abs() < 1e-12, "wheel_zoom_factor must be exact inverse");

    s.execute("setvar", &json!({ "name": "ZOOMFACTOR", "value": 100 })).unwrap();
    let f100 = s.wheel_zoom_factor(40.0);
    assert!(f100 > f60, "ZOOMFACTOR=100 should zoom more per step than ZOOMFACTOR=60");

    s.execute("setvar", &json!({ "name": "ZOOMFACTOR", "value": 3 })).unwrap();
    let f3 = s.wheel_zoom_factor(40.0);
    assert!(f3 < f60 && f3 > 1.0, "ZOOMFACTOR=3 should zoom less per step than ZOOMFACTOR=60");

    // Non-finite delta safety
    assert_eq!(s.wheel_zoom_factor(f64::NAN), 1.0);
    assert_eq!(s.wheel_zoom_factor(f64::INFINITY), 1.0);
}

#[test]
fn test_zoom_cursor_preservation_2d_iso_and_orbited() {
    for mode in ["2d", "swiso", "orbited"] {
        let mut s = Session::empty();
        s.open_drawing(Drawing::new_metric(), mode, None);
        s.viewport_px = (1200.0, 800.0);

        match mode {
            "2d" => {}
            "swiso" => {
                s.execute("view.swiso", &json!({})).unwrap();
            }
            "orbited" => {
                s.execute("view.swiso", &json!({})).unwrap();
                s.begin_orbit();
                s.orbit_step(45.0, -30.0).unwrap();
            }
            _ => unreachable!(),
        }

        let target_pt = Vec3::new(35.0, -20.0, 12.0);
        let rect_w = 1200.0;
        let rect_h = 800.0;

        let cam0 = s.camera();
        let scale0 = rect_h / cam0.height;
        let q0 = cam0.project_point(target_pt);
        let screen0 = (rect_w / 2.0 + q0.x * scale0, rect_h / 2.0 - q0.y * scale0);

        // Zoom out 10x, then zoom in 10x
        s.zoom_about_camera(0.1, q0).unwrap();
        let cam_out = s.camera();
        let scale_out = rect_h / cam_out.height;
        let q_out = cam_out.project_point(target_pt);
        let screen_out = (rect_w / 2.0 + q_out.x * scale_out, rect_h / 2.0 - q_out.y * scale_out);
        let drift_out = ((screen_out.0 - screen0.0).powi(2) + (screen_out.1 - screen0.1).powi(2)).sqrt();
        assert!(drift_out < 1e-4, "{mode}: drift after 10x zoom-out was {drift_out} px");

        s.zoom_about_camera(10.0, q_out).unwrap();
        let cam_in = s.camera();
        let scale_in = rect_h / cam_in.height;
        let q_in = cam_in.project_point(target_pt);
        let screen_in = (rect_w / 2.0 + q_in.x * scale_in, rect_h / 2.0 - q_in.y * scale_in);
        let drift_in = ((screen_in.0 - screen0.0).powi(2) + (screen_in.1 - screen0.1).powi(2)).sqrt();
        assert!(drift_in < 1e-4, "{mode}: drift after 10x zoom-in was {drift_in} px");
        assert!((cam_in.height - cam0.height).abs() / cam0.height < 1e-9, "{mode}: height not restored");
    }
}

#[test]
fn test_zoom_numerical_safety_at_extreme_clamps() {
    let mut s = Session::empty();
    s.open_drawing(Drawing::new_metric(), "clamp_test", None);

    // Extreme zoom-out hits 1e12 clamp without NaN/Inf
    s.zoom_about_camera(1e-30, Vec2::new(10.0, 20.0)).unwrap();
    let h_max = s.camera().height;
    assert!(h_max.is_finite() && (h_max - 1e12).abs() < 1e-3);

    // Zooming in from clamp is still proportional
    s.zoom_about_camera(2.0, Vec2::new(10.0, 20.0)).unwrap();
    let h_after = s.camera().height;
    assert!((h_after - 5e11).abs() < 1.0);

    // Extreme zoom-in hits 1e-9 clamp without NaN/Inf
    s.zoom_about_camera(1e30, Vec2::new(10.0, 20.0)).unwrap();
    let h_min = s.camera().height;
    assert!(h_min.is_finite() && (h_min - 1e-9).abs() < 1e-18);

    // Invalid inputs are safely ignored
    s.zoom_about_camera(f64::NAN, Vec2::ZERO).unwrap();
    s.zoom_about_camera(-1.0, Vec2::ZERO).unwrap();
    s.zoom_about_camera(0.0, Vec2::ZERO).unwrap();
    s.zoom_about_camera(2.0, Vec2::new(f64::NAN, 0.0)).unwrap();
    assert_eq!(s.camera().height, h_min);
}
