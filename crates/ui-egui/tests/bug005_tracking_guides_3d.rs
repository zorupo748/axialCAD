//! BUG-005 regression tests: axis tracking guides (POLAR / OTRACK) during grip editing must be
//! built from the real 3D base point of the operation and the spatial direction of the axis,
//! not projected onto the Z=0 floor.
//!
//! Every test drives the app with real mouse events (pointer moves and button presses through
//! the egui kittest harness), exactly like a user grabbing a grip and dragging it.
//!
//! The guides are observed through `canvas::tracking_guide_polylines`, the same function the
//! paint code (`draw_tracking`) uses, so the tests see exactly what the user sees.

use cadcraft_engine::Session;
use cadcraft_engine::doc::{Drawing, EntityKind, Line};
use cadcraft_engine::geom::{Vec2, Vec3};
use cadcraft_engine::snap::mode;
use cadcraft_engine::snap::tracking::PathKind;
use cadcraft_ui_egui::canvas::tracking_guide_polylines;
use cadcraft_ui_egui::{CadApp, Services};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, vec2};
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

fn move_to(h: &mut Harness<'static, CadApp>, pos: Pos2) {
    h.event(Event::PointerMoved(pos));
    h.run_steps(2);
}

fn press(h: &mut Harness<'static, CadApp>, pos: Pos2) {
    h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

fn release(h: &mut Harness<'static, CadApp>, pos: Pos2) {
    h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

/// A full real mouse click: move, press, release.
fn click(h: &mut Harness<'static, CadApp>, pos: Pos2) {
    move_to(h, pos);
    press(h, pos);
    release(h, pos);
}

/// Distance in points from `p` to the polyline `poly`.
fn dist_to_polyline(p: Pos2, poly: &[Pos2]) -> f32 {
    poly.windows(2).map(|w| dist_to_segment(p, w[0], w[1])).fold(f32::INFINITY, f32::min)
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 <= 1e-12 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// A line from (0,0,z) to (10,0,z), selected, in the given view, with only polar tracking on
/// (no object snaps, no ortho, no OTRACK acquisition), so any tracking guide comes from the
/// mode under test alone. A second line along Y gives every preset view (including the lateral
/// one, where the first line is seen end-on) non-degenerate extents to zoom to.
fn app_with_elevated_line(z: f64, view: &str) -> (Harness<'static, CadApp>, cadcraft_engine::doc::Handle) {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "bug005", None);
    let handle = session.add_entity(EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, z), b: Vec3::new(10.0, 0.0, z) })).unwrap();
    // A second line along Y, away from the first line's grips, so every preset view (including
    // the lateral one, where the first line is seen end-on) has non-degenerate extents to zoom
    // to without overlapping the grab point.
    session.add_entity(EntityKind::Line(Line { a: Vec3::new(20.0, 0.0, 0.0), b: Vec3::new(20.0, 10.0, 0.0) })).unwrap();
    session.set_selection(vec![handle]);
    session.execute(view, &json!({})).unwrap();
    // Margin so every grab and drag target stays inside the canvas rect in all views.
    session.execute("zoom.out", &json!({})).unwrap();
    session.execute("zoom.out", &json!({})).unwrap();
    session.settings.osmode = 0;
    session.settings.orthomode = false;
    session.settings.polarmode = true;
    session.settings.otrack = false;
    (make_harness(CadApp::new(session, Services::default())), handle)
}

/// Grab grip 0 of the selected line with a real mouse press and drag along the +X polar ray
/// through the grip, at the grip's own elevation. Returns (harness, base3, track engaged).
fn grab_grip_and_track_x(h: &mut Harness<'static, CadApp>, base3: Vec3) {
    let xf = h.state().canvas.xf.unwrap();
    let grip_screen = xf.to_screen3(base3);
    click(h, grip_screen);
    assert_eq!(
        h.state().session.running.as_ref().map(|r| r.id.as_str()),
        Some("grip.stretch"),
        "clicking a grip of the selected line must start grip editing"
    );
    // Drag along +X, at the base's elevation: the polar ray through the real 3D base point.
    let xf = h.state().canvas.xf.unwrap();
    move_to(h, xf.to_screen3(base3 + Vec3::new(4.0, 0.0, 0.0)));
    h.run_steps(2);
}

fn polar_track_engaged(h: &Harness<'static, CadApp>) -> bool {
    h.state().canvas.track.as_ref().is_some_and(|tr| tr.paths.iter().any(|p| p.kind == PathKind::Polar))
}

/// BUG-005 core assertion: every painted tracking guide must pass through the screen position
/// of the real 3D base point being manipulated (within a couple of points), in any 3D view.
fn assert_guides_pass_through_base(h: &Harness<'static, CadApp>, base3: Vec3) {
    let app = h.state();
    let xf = app.canvas.xf.unwrap();
    let base_screen = xf.to_screen3(base3);
    let polys = tracking_guide_polylines(app, &xf, 1000.0);
    assert!(!polys.is_empty(), "a polar guide must be painted while tracking");
    for poly in &polys {
        let d = dist_to_polyline(base_screen, poly);
        assert!(
            d < 2.0,
            "BUG-005: tracking guide does not pass through the manipulated base point {base3:?} \
             (screen distance {d:.1} pt; the guide is drawn on the Z=0 floor instead)"
        );
    }
}

#[test]
fn bug005_polar_guide_passes_through_elevated_grip_base_swiso() {
    let (mut h, _handle) = app_with_elevated_line(5.0, "view.swiso");
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    grab_grip_and_track_x(&mut h, base3);
    assert!(polar_track_engaged(&h), "polar tracking must engage along +X from the elevated base");
    assert_guides_pass_through_base(&h, base3);
}

#[test]
fn bug005_polar_guide_passes_through_elevated_grip_base_front() {
    let (mut h, _handle) = app_with_elevated_line(5.0, "view.front");
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    grab_grip_and_track_x(&mut h, base3);
    assert!(polar_track_engaged(&h), "polar tracking must engage along +X from the elevated base");
    assert_guides_pass_through_base(&h, base3);
}

#[test]
fn bug005_polar_guide_passes_through_negative_elevation_grip_base() {
    let (mut h, _handle) = app_with_elevated_line(-5.0, "view.swiso");
    let base3 = Vec3::new(0.0, 0.0, -5.0);
    grab_grip_and_track_x(&mut h, base3);
    assert!(polar_track_engaged(&h), "polar tracking must engage along +X from the elevated base");
    assert_guides_pass_through_base(&h, base3);
}

#[test]
fn bug005_polar_guide_at_zero_elevation_still_passes_through_base() {
    // Guard: at Z=0 the floor projection coincides with the base, before and after the fix.
    let (mut h, _handle) = app_with_elevated_line(0.0, "view.swiso");
    let base3 = Vec3::new(0.0, 0.0, 0.0);
    grab_grip_and_track_x(&mut h, base3);
    assert!(polar_track_engaged(&h), "polar tracking must engage along +X from the base");
    assert_guides_pass_through_base(&h, base3);
}

#[test]
fn bug005_stored_stretch_point_keeps_the_base_elevation_world_ucs() {
    // Coherence guard: the stored coordinates must match the guide and the cursor. With the
    // world UCS the resolution already kept the base elevation; the fix must not regress it.
    let (mut h, handle) = app_with_elevated_line(5.0, "view.swiso");
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    grab_grip_and_track_x(&mut h, base3);
    assert!(polar_track_engaged(&h), "polar tracking must engage along +X from the elevated base");
    let xf = h.state().canvas.xf.unwrap();
    let target = xf.to_screen3(base3 + Vec3::new(4.0, 0.0, 0.0));
    click(&mut h, target);
    let doc = h.state().session.doc().unwrap();
    let Some(EntityKind::Line(line)) = doc.entity(handle).map(|e| &e.kind) else {
        panic!("the stretched entity must still be a line");
    };
    assert!(
        (line.a - Vec3::new(4.0, 0.0, 5.0)).len() < 1e-4,
        "the stretched grip must land on the polar ray at the base elevation, got {:?}",
        line.a
    );
}

#[test]
fn bug005_cursor_and_guide_agree_on_screen() {
    // The resolved 3D cursor must sit on the painted guide: what the user sees under the
    // cursor is what gets stored.
    let (mut h, _handle) = app_with_elevated_line(5.0, "view.swiso");
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    grab_grip_and_track_x(&mut h, base3);
    assert!(polar_track_engaged(&h), "polar tracking must engage along +X from the elevated base");
    let app = h.state();
    let xf = app.canvas.xf.unwrap();
    let Some(cursor3) = app.canvas.cursor3 else { panic!("a 3D cursor must be resolved while tracking") };
    let cursor_screen = xf.to_screen3(cursor3);
    let polys = tracking_guide_polylines(app, &xf, 1000.0);
    for poly in &polys {
        let d = dist_to_polyline(cursor_screen, poly);
        assert!(d < 2.0, "BUG-005: cursor and guide disagree on screen ({d:.1} pt apart)");
    }
    // And the cursor keeps the base elevation on the world UCS polar ray.
    assert!((cursor3.z - 5.0).abs() < 1e-4, "cursor must stay at the base elevation, got {cursor3:?}");
    let _ = Vec2::ZERO; // keep the import used on all configurations
}

#[test]
fn bug005_polar_guide_y_axis_passes_through_base() {
    let (mut h, _handle) = app_with_elevated_line(5.0, "view.swiso");
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    let xf = h.state().canvas.xf.unwrap();
    click(&mut h, xf.to_screen3(base3));
    assert_eq!(h.state().session.running.as_ref().map(|r| r.id.as_str()), Some("grip.stretch"));
    // Drag along +Y (the 90° polar ray) at the base's elevation.
    let xf = h.state().canvas.xf.unwrap();
    move_to(&mut h, xf.to_screen3(base3 + Vec3::new(0.0, 4.0, 0.0)));
    h.run_steps(2);
    assert!(polar_track_engaged(&h), "polar tracking must engage along +Y from the elevated base");
    assert_guides_pass_through_base(&h, base3);
}

#[test]
fn bug005_polar_guide_passes_through_base_top_view() {
    let (mut h, _handle) = app_with_elevated_line(5.0, "view.top");
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    grab_grip_and_track_x(&mut h, base3);
    assert!(polar_track_engaged(&h), "polar tracking must engage in the top view");
    assert_guides_pass_through_base(&h, base3);
}

#[test]
fn bug005_polar_guide_left_view_with_vertical_ucs() {
    // Lateral view with a vertical UCS (its XY plane is the wall seen face-on): the guide must
    // pass through the real 3D base point and stay coherent with the cursor.
    let (mut h, _handle) = app_with_elevated_line(5.0, "view.left");
    h.state_mut().session.execute("ucs", &json!({ "origin": [0.0, 0.0, 0.0], "x_axis": [0.0, 1.0, 0.0], "y_pt": [0.0, 0.0, 1.0] })).unwrap();
    h.run_steps(2);
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    let xf = h.state().canvas.xf.unwrap();
    click(&mut h, xf.to_screen3(base3));
    assert_eq!(h.state().session.running.as_ref().map(|r| r.id.as_str()), Some("grip.stretch"));
    // Drag along the UCS +X axis (world +Y), face-on in this view.
    let xf = h.state().canvas.xf.unwrap();
    move_to(&mut h, xf.to_screen3(base3 + Vec3::new(0.0, 4.0, 0.0)));
    h.run_steps(2);
    assert!(polar_track_engaged(&h), "polar tracking must engage along the vertical UCS X axis");
    assert_guides_pass_through_base(&h, base3);
    let app = h.state();
    let xf = app.canvas.xf.unwrap();
    let cursor3 = app.canvas.cursor3.expect("3D cursor while tracking");
    for poly in tracking_guide_polylines(app, &xf, 1000.0) {
        let d = dist_to_polyline(xf.to_screen3(cursor3), &poly);
        assert!(d < 2.0, "BUG-005: cursor and guide disagree in the lateral view ({d:.1} pt)");
    }
}

#[test]
fn bug005_polar_guide_passes_through_base_orbited_view() {
    // A freely orbited view (VPOINT with a custom direction), not a preset.
    let (mut h, _handle) = app_with_elevated_line(5.0, "view.swiso");
    h.state_mut().session.execute("vpoint", &json!({ "direction": [1.0, -1.0, 0.6] })).unwrap();
    h.run_steps(3);
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    grab_grip_and_track_x(&mut h, base3);
    assert!(polar_track_engaged(&h), "polar tracking must engage in the orbited view");
    assert_guides_pass_through_base(&h, base3);
}

#[test]
fn bug005_move_mode_guide_and_stored_translation() {
    // Grip MOVE mode (Enter cycles STRETCH -> MOVE): guide through the base, and the stored
    // translation keeps the elevation.
    let (mut h, handle) = app_with_elevated_line(5.0, "view.swiso");
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    let xf = h.state().canvas.xf.unwrap();
    click(&mut h, xf.to_screen3(base3));
    assert_eq!(h.state().session.running.as_ref().map(|r| r.id.as_str()), Some("grip.stretch"));
    // Cycle to MOVE mode with a real Enter key press.
    h.event(Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    h.event(Event::Key { key: Key::Enter, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    let xf = h.state().canvas.xf.unwrap();
    move_to(&mut h, xf.to_screen3(base3 + Vec3::new(4.0, 0.0, 0.0)));
    h.run_steps(2);
    assert!(polar_track_engaged(&h), "polar tracking must engage in MOVE mode");
    assert_guides_pass_through_base(&h, base3);
    let xf = h.state().canvas.xf.unwrap();
    click(&mut h, xf.to_screen3(base3 + Vec3::new(4.0, 0.0, 0.0)));
    let doc = h.state().session.doc().unwrap();
    let Some(EntityKind::Line(line)) = doc.entity(handle).map(|e| &e.kind) else {
        panic!("the moved entity must still be a line");
    };
    assert!((line.a - Vec3::new(4.0, 0.0, 5.0)).len() < 1e-4, "MOVE must translate a, got {:?}", line.a);
    assert!((line.b - Vec3::new(14.0, 0.0, 5.0)).len() < 1e-4, "MOVE must translate b, got {:?}", line.b);
}

#[test]
fn bug005_ortho_3d_axis_guide_through_base_x_and_z() {
    // ORTHO in a 3D view constrains to the spatial UCS axes through the real 3D base point.
    let (mut h, _handle) = app_with_elevated_line(5.0, "view.swiso");
    h.state_mut().session.settings.orthomode = true;
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    let xf = h.state().canvas.xf.unwrap();
    click(&mut h, xf.to_screen3(base3));
    assert_eq!(h.state().session.running.as_ref().map(|r| r.id.as_str()), Some("grip.stretch"));
    // Drag along +X: the X axis guide.
    let xf = h.state().canvas.xf.unwrap();
    move_to(&mut h, xf.to_screen3(base3 + Vec3::new(4.0, 0.0, 0.0)));
    h.run_steps(2);
    let app = h.state();
    assert_eq!(app.canvas.active_axis_3d, Some(cadcraft_engine::geom::Axis3D::X), "ORTHO must lock the X axis");
    let cursor3 = app.canvas.cursor3.expect("3D cursor under ORTHO");
    let d = cursor3 - base3;
    assert!(d.cross(Vec3::new(1.0, 0.0, 0.0)).len() < 1e-4, "cursor must lie on the X axis through the base, got {cursor3:?}");
    // Drag straight up on screen: the Z axis guide through the base.
    let xf = h.state().canvas.xf.unwrap();
    move_to(&mut h, xf.to_screen3(base3 + Vec3::new(0.0, 0.0, 4.0)));
    h.run_steps(2);
    let app = h.state();
    assert_eq!(app.canvas.active_axis_3d, Some(cadcraft_engine::geom::Axis3D::Z), "ORTHO must lock the Z axis");
    let cursor3 = app.canvas.cursor3.expect("3D cursor under ORTHO");
    let d = cursor3 - base3;
    assert!(d.cross(Vec3::new(0.0, 0.0, 1.0)).len() < 1e-4, "cursor must lie on the Z axis through the base, got {cursor3:?}");
}

#[test]
fn bug005_axtrack_soft_axis_guide_during_grip_edit() {
    // AXISTRACK (soft spatial axis tracking) during grip STRETCH: the axis guide runs through
    // the real 3D base point (Priority 5 extended to grip editing with this fix).
    let (mut h, _handle) = app_with_elevated_line(5.0, "view.swiso");
    {
        let s = &mut h.state_mut().session;
        s.settings.polarmode = false; // let the soft axis tracker engage instead of polar
        s.settings.axistrack = true;
    }
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    let xf = h.state().canvas.xf.unwrap();
    click(&mut h, xf.to_screen3(base3));
    assert_eq!(h.state().session.running.as_ref().map(|r| r.id.as_str()), Some("grip.stretch"));
    let xf = h.state().canvas.xf.unwrap();
    move_to(&mut h, xf.to_screen3(base3 + Vec3::new(4.0, 0.0, 0.0)));
    h.run_steps(2);
    let app = h.state();
    assert_eq!(app.canvas.active_axis_3d, Some(cadcraft_engine::geom::Axis3D::X), "AXISTRACK must lock the X axis during grip edit");
    let cursor3 = app.canvas.cursor3.expect("3D cursor under AXISTRACK");
    let d = cursor3 - base3;
    assert!(d.cross(Vec3::new(1.0, 0.0, 0.0)).len() < 1e-4, "cursor must lie on the X axis through the base, got {cursor3:?}");
}

#[test]
fn bug005_undo_redo_roundtrip_after_tracked_stretch() {
    // Undo/Redo coherence: the tracked stretch is a single undoable operation.
    let (mut h, handle) = app_with_elevated_line(5.0, "view.swiso");
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    grab_grip_and_track_x(&mut h, base3);
    assert!(polar_track_engaged(&h));
    let xf = h.state().canvas.xf.unwrap();
    click(&mut h, xf.to_screen3(base3 + Vec3::new(4.0, 0.0, 0.0)));
    let line_a = |h: &Harness<'static, CadApp>| {
        let doc = h.state().session.doc().unwrap();
        match doc.entity(handle).map(|e| &e.kind) {
            Some(EntityKind::Line(l)) => l.a,
            other => panic!("expected a line, got {other:?}"),
        }
    };
    assert!((line_a(&h) - Vec3::new(4.0, 0.0, 5.0)).len() < 1e-4, "stretch must land on the ray");
    h.state_mut().session.execute("undo", &json!({})).unwrap();
    assert!((line_a(&h) - base3).len() < 1e-4, "undo must restore the original grip point");
    h.state_mut().session.execute("redo", &json!({})).unwrap();
    assert!((line_a(&h) - Vec3::new(4.0, 0.0, 5.0)).len() < 1e-4, "redo must reapply the stretch");
}

#[test]
fn bug005_otrack_alignment_guide_passes_through_acquired_3d_point() {
    // OTRACK: shift-hover acquires the far endpoint (10,0,5); the alignment guide from it must
    // pass through that real 3D point, not its Z=0 projection.
    let (mut h, _handle) = app_with_elevated_line(5.0, "view.swiso");
    {
        let s = &mut h.state_mut().session;
        s.settings.polarmode = false; // isolate OTRACK alignment paths
        s.settings.otrack = true;
        s.settings.osmode = mode::END; // 3D endpoint snap feeds the acquisition
        s.settings.polar_flags |= 8; // POLARMODE bit 3: Shift-to-acquire
    }
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    let acquired3 = Vec3::new(10.0, 0.0, 5.0);
    let xf = h.state().canvas.xf.unwrap();
    click(&mut h, xf.to_screen3(base3));
    assert_eq!(h.state().session.running.as_ref().map(|r| r.id.as_str()), Some("grip.stretch"));
    // Hold Shift and hover the far endpoint to acquire it at once.
    h.event(Event::ModifiersChanged(Modifiers::SHIFT));
    let xf = h.state().canvas.xf.unwrap();
    let acq_screen = xf.to_screen3(acquired3);
    h.event(Event::PointerMoved(acq_screen));
    h.run_steps(2);
    h.event(Event::PointerMoved(acq_screen));
    h.run_steps(2);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(1);
    assert!(!h.state().session.tracking.acquired.is_empty(), "shift-hover must acquire the endpoint for OTRACK");
    // Drag along the horizontal alignment path through the acquired point, past the line end.
    let xf = h.state().canvas.xf.unwrap();
    let target = xf.to_screen3(Vec3::new(14.0, 0.0, 5.0));
    h.event(Event::PointerMoved(target));
    h.run_steps(3);
    let app = h.state();
    let engaged = app.canvas.track.as_ref().is_some_and(|tr| tr.paths.iter().any(|p| p.kind == PathKind::Alignment));
    assert!(engaged, "OTRACK alignment path must engage from the acquired endpoint");
    // The guide must pass through the acquired 3D point...
    let xf = app.canvas.xf.unwrap();
    let acq_screen = xf.to_screen3(acquired3);
    for poly in tracking_guide_polylines(app, &xf, 1000.0) {
        let d = dist_to_polyline(acq_screen, &poly);
        assert!(d < 2.0, "BUG-005: alignment guide misses the acquired 3D point ({d:.1} pt)");
    }
    // ...and the cursor must sit on it.
    let cursor3 = app.canvas.cursor3.expect("3D cursor while tracking");
    for poly in tracking_guide_polylines(app, &xf, 1000.0) {
        let d = dist_to_polyline(xf.to_screen3(cursor3), &poly);
        assert!(d < 2.0, "BUG-005: cursor and alignment guide disagree ({d:.1} pt)");
    }
}

#[test]
fn bug005_polar_guide_with_offset_custom_ucs() {
    // SCP personalizado desplazado (origen elevado, ejes alineados al mundo): the guide must
    // still pass through the real 3D base point and stay coherent with the cursor.
    let (mut h, _handle) = app_with_elevated_line(5.0, "view.swiso");
    h.state_mut().session.execute("ucs", &json!({ "origin": [0.0, 0.0, 5.0] })).unwrap();
    h.run_steps(2);
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    grab_grip_and_track_x(&mut h, base3);
    assert!(polar_track_engaged(&h), "polar tracking must engage with the offset UCS");
    assert_guides_pass_through_base(&h, base3);
    let app = h.state();
    let xf = app.canvas.xf.unwrap();
    let cursor3 = app.canvas.cursor3.expect("3D cursor while tracking");
    let polys = tracking_guide_polylines(app, &xf, 1000.0);
    for poly in &polys {
        let d = dist_to_polyline(xf.to_screen3(cursor3), poly);
        assert!(d < 2.0, "BUG-005: cursor and guide disagree with the offset UCS ({d:.1} pt)");
    }
}

#[test]
fn bug005a_move_preview_and_stored_keep_the_z_delta() {
    // BUG-005-a UI coherence: during a grip MOVE dragged along Z (ORTHO 3D), the rubber-band
    // preview and the stored geometry must both keep the Z displacement, at positive and
    // negative base elevations.
    for z in [5.0, -5.0] {
        let (mut h, handle) = app_with_elevated_line(z, "view.swiso");
        h.state_mut().session.settings.orthomode = true;
        let base3 = Vec3::new(0.0, 0.0, z);
        let xf = h.state().canvas.xf.unwrap();
        click(&mut h, xf.to_screen3(base3));
        assert_eq!(h.state().session.running.as_ref().map(|r| r.id.as_str()), Some("grip.stretch"), "z={z}");
        // Cycle STRETCH -> MOVE with a real Enter key press.
        h.event(Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);
        h.event(Event::Key { key: Key::Enter, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);
        // Drag straight up on screen: ORTHO locks the Z axis through the real 3D base.
        let xf = h.state().canvas.xf.unwrap();
        move_to(&mut h, xf.to_screen3(base3 + Vec3::new(0.0, 0.0, 3.0)));
        h.run_steps(2);
        let (cursor2, cursor3) = {
            let app = h.state();
            assert_eq!(app.canvas.active_axis_3d, Some(cadcraft_engine::geom::Axis3D::Z), "z={z}: ORTHO must lock Z");
            let cursor3 = app.canvas.cursor3.expect("3D cursor under ORTHO Z");
            assert!(cursor3.z > z + 1.0, "z={z}: cursor must rise along Z, got {cursor3:?}");
            (app.session.cursor, cursor3)
        };
        // The rubber-band preview must already show the Z displacement.
        {
            let app = h.state();
            let preview = app.session.preview(cursor2);
            let shown = preview.iter().any(|e| match &e.kind {
                EntityKind::Line(l) => (l.a - cursor3).len() < 0.05 || (l.b - cursor3).len() < 0.05,
                _ => false,
            });
            assert!(shown, "z={z}: preview must show the grip at the 3D cursor {cursor3:?}");
        }
        // Click: the stored geometry keeps the same rigid 3D delta.
        let xf = h.state().canvas.xf.unwrap();
        click(&mut h, xf.to_screen3(cursor3));
        let doc = h.state().session.doc().unwrap();
        let Some(EntityKind::Line(line)) = doc.entity(handle).map(|e| &e.kind) else {
            panic!("z={z}: the moved entity must still be a line");
        };
        let delta = cursor3 - base3;
        assert!((line.a - cursor3).len() < 1e-4, "z={z}: stored move must land on the 3D cursor: {:?} vs {cursor3:?}", line.a);
        assert!((line.b - (Vec3::new(10.0, 0.0, z) + delta)).len() < 1e-4, "z={z}: stored move must apply the rigid 3D delta to b: {:?}", line.b);
    }
}
