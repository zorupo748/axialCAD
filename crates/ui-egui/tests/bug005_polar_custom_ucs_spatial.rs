//! BUG-005 directed checks, point 3: POLAR angles with a custom UCS during SPATIAL prompts
//! (grip editing), where the tracker works in the world-XY frame.
//!
//! Known limitation under quantification (code evidence):
//! * For spatial prompts the canvas feeds the engine tracker the WORLD-XY projection of the
//!   cursor (`raw2 = p.xy()`, crates/ui-egui/src/canvas.rs:3221 and 3228) and the world-XY
//!   projection of the 3D base (`Prompt::base3` sets `base = p.xy()`,
//!   crates/engine/src/prompt.rs:139-142), with `TrackFrame::WorldXy`
//!   (crates/ui-egui/src/canvas.rs:3240-3241). The tracker therefore measures polar angles in
//!   world XY, never in the UCS plane, unlike non-spatial prompts with a custom UCS, which
//!   track in UCS-local coordinates (`ucs.to_local(p).xy()`, canvas.rs:3221) with
//!   `TrackFrame::Ucs` (canvas.rs:3242-3243).
//! * When a polar path engages, the resolved 3D cursor keeps the anchor's elevation:
//!   `Vec3::new(eff.x, eff.y, a3.z)` (canvas.rs:3560-3561), and the guide is painted through
//!   the same anchor along the world-XY direction (`TrackFrame::WorldXy::dir3`,
//!   canvas.rs:200) — so cursor, guide and stored point agree WITHIN the world-XY frame.
//!
//! The tests quantify, with real mouse events: (a) whether polar tracking engages at all when
//! the drag runs along a UCS axis that the world-XY frame collapses (vertical UCS, drag along
//! UCS +Y = world +Z); (b) what happens when a small world-XY drift lets a world-frame polar
//! ray engage during that same drag; (c) the angle-frame deviation for a UCS rotated about Z.

use cadcraft_engine::Session;
use cadcraft_engine::doc::{Drawing, EntityKind, Line};
use cadcraft_engine::geom::Vec3;
use cadcraft_engine::snap::tracking::PathKind;
use cadcraft_ui_egui::canvas::tracking_guide_polylines;
use cadcraft_ui_egui::{CadApp, Services};
use egui::{Event, Modifiers, PointerButton, Pos2, vec2};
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

fn click(h: &mut Harness<'static, CadApp>, pos: Pos2) {
    move_to(h, pos);
    press(h, pos);
    release(h, pos);
}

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

fn polar_track_engaged(h: &Harness<'static, CadApp>) -> bool {
    h.state().canvas.track.as_ref().is_some_and(|tr| tr.paths.iter().any(|p| p.kind == PathKind::Polar))
}

/// A line from (0,0,z) to (10,0,z), selected, plus a second line along Y for non-degenerate
/// extents; the given preset view; only polar tracking on (no object snaps, ortho, OTRACK,
/// grid snap or soft axis tracking, so any constraint comes from the mode under test).
fn app_with_elevated_line(z: f64, view: &str) -> (Harness<'static, CadApp>, cadcraft_engine::doc::Handle) {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "bug005 ucs polar", None);
    let handle = session.add_entity(EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, z), b: Vec3::new(10.0, 0.0, z) })).unwrap();
    session.add_entity(EntityKind::Line(Line { a: Vec3::new(20.0, 0.0, 0.0), b: Vec3::new(20.0, 10.0, 0.0) })).unwrap();
    session.set_selection(vec![handle]);
    session.execute(view, &json!({})).unwrap();
    session.execute("zoom.out", &json!({})).unwrap();
    session.execute("zoom.out", &json!({})).unwrap();
    session.settings.osmode = 0;
    session.settings.orthomode = false;
    session.settings.polarmode = true;
    session.settings.otrack = false;
    session.settings.snapmode = false;
    session.settings.axistrack = false;
    (make_harness(CadApp::new(session, Services::default())), handle)
}

/// Grab grip 0 of the selected line with a real mouse press.
fn grab_grip(h: &mut Harness<'static, CadApp>, base3: Vec3) {
    let xf = h.state().canvas.xf.unwrap();
    click(h, xf.to_screen3(base3));
    assert_eq!(
        h.state().session.running.as_ref().map(|r| r.id.as_str()),
        Some("grip.stretch"),
        "clicking a grip of the selected line must start grip editing"
    );
}

/// A vertical UCS: its XY plane is the world XZ plane (UCS +X = world +X, UCS +Y = world +Z,
/// UCS normal = world -Y). Seen face-on in the front view (screen right = world +X, screen
/// up = world +Z).
fn set_vertical_ucs(h: &mut Harness<'static, CadApp>) {
    h.state_mut().session.execute("ucs", &json!({ "origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "y_pt": [0.0, 0.0, 1.0] })).unwrap();
    h.run_steps(2);
    let ucs = h.state().session.ucs();
    assert!(ucs.x_axis.near(Vec3::new(1.0, 0.0, 0.0), 1e-9) && ucs.y_axis.near(Vec3::new(0.0, 0.0, 1.0), 1e-9), "vertical UCS expected, got {ucs:?}");
}

#[test]
fn vertical_ucs_drag_along_ucs_y_collapses_in_the_world_xy_tracker() {
    // Front view, vertical UCS, grip STRETCH dragged along UCS +Y (= world +Z, straight up on
    // screen). The world-XY tracker frame collapses the Z motion: the cursor's world-XY
    // projection does not move, so NO polar path can engage (every path's foot sits at the
    // base and is excluded by the "not right at the point the path comes from" guard,
    // crates/engine/src/snap/tracking.rs:519-521).
    let (mut h, handle) = app_with_elevated_line(5.0, "view.front");
    set_vertical_ucs(&mut h);
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    grab_grip(&mut h, base3);
    // Drag straight up on screen: world +Z = UCS +Y, 4 units.
    let xf = h.state().canvas.xf.unwrap();
    let target3 = base3 + Vec3::new(0.0, 0.0, 4.0);
    move_to(&mut h, xf.to_screen3(target3));
    h.run_steps(2);
    assert!(!polar_track_engaged(&h), "polar tracking must NOT engage along UCS +Y (world +Z): the world-XY tracker frame collapses the motion");
    // The free drag still resolves correctly ON the UCS plane (Priority 6 free unprojection,
    // canvas.rs:3652-3666): the 3D cursor follows the pointer.
    let app = h.state();
    let cursor3 = app.canvas.cursor3.expect("a 3D cursor must be resolved during the drag");
    assert!((cursor3 - target3).len() < 0.05, "the free drag must follow the pointer on the vertical UCS plane, got {cursor3:?} vs {target3:?}");
    assert!(cursor3.y.abs() < 1e-6, "the cursor must stay on the UCS plane (world y = 0), got {cursor3:?}");
    // Coherence of the stored point with the 3D cursor (within the world-XY frame the 2D
    // readout is degenerate — it shows the base's xy — but the stored 3D point is the cursor).
    let cursor2 = app.session.cursor;
    eprintln!("vertical UCS drag along UCS+Y: 2D readout {cursor2:?} (world-XY frame), 3D cursor {cursor3:?}");
    let xf = app.canvas.xf.unwrap();
    click(&mut h, xf.to_screen3(cursor3));
    let doc = h.state().session.doc().unwrap();
    let Some(EntityKind::Line(line)) = doc.entity(handle).map(|e| &e.kind) else {
        panic!("the stretched entity must still be a line");
    };
    assert!((line.a - cursor3).len() < 1e-4, "the stored point must equal the 3D cursor, got {:?} vs {cursor3:?}", line.a);
}

#[test]
fn vertical_ucs_world_xy_drift_engages_a_world_frame_ray_and_pins_z() {
    // Same drag as the previous test but with a small world-X drift larger than the tracking
    // tolerance. The world-XY tracker then sees a +X motion and engages the world-frame 0°
    // polar ray; the resolved cursor keeps the base's elevation
    // (`Vec3::new(eff.x, eff.y, a3.z)`, canvas.rs:3560-3561), so the Z motion of the drag is
    // dropped even though the pointer moves along world +Z. Cursor, guide and stored point
    // remain mutually coherent WITHIN the world-XY frame — the deviation is the frame itself.
    let (mut h, handle) = app_with_elevated_line(5.0, "view.front");
    set_vertical_ucs(&mut h);
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    grab_grip(&mut h, base3);
    let xf = h.state().canvas.xf.unwrap();
    let tol = 6.0 / xf.scale;
    let drift = (3.0 * tol).max(0.5);
    // Pointer at world (drift, 0, 9): 4 units up along Z (UCS +Y) plus a small X drift.
    let pointer3 = base3 + Vec3::new(drift, 0.0, 4.0);
    move_to(&mut h, xf.to_screen3(pointer3));
    h.run_steps(2);
    assert!(polar_track_engaged(&h), "the world-X drift beyond tol must engage the world-frame 0° polar ray (drift {drift:.3} vs tol {tol:.3})");
    let app = h.state();
    let cursor3 = app.canvas.cursor3.expect("a 3D cursor while tracking");
    // The cursor is pinned at the base elevation: the drag's Z motion is dropped.
    assert!(
        (cursor3.z - base3.z).abs() < 1e-6,
        "the world-frame polar ray pins the cursor at the base elevation: got {cursor3:?}, pointer was at {pointer3:?}"
    );
    assert!((cursor3.x - drift).abs() < 1e-4 && cursor3.y.abs() < 1e-9, "the cursor must sit on the world +X ray, got {cursor3:?}");
    eprintln!(
        "vertical UCS drag along UCS+Y with X drift {drift:.3}: pointer z = {:.3}, resolved cursor z = {:.3} (Z motion dropped: {:.3})",
        pointer3.z,
        cursor3.z,
        pointer3.z - cursor3.z
    );
    // Within the world-XY frame everything agrees: the painted guide passes through the base
    // and the cursor sits on it.
    let xf = app.canvas.xf.unwrap();
    let polys = tracking_guide_polylines(app, &xf, 1000.0);
    assert!(!polys.is_empty(), "a polar guide must be painted while tracking");
    for poly in &polys {
        let d = dist_to_polyline(xf.to_screen3(base3), poly);
        assert!(d < 2.0, "the guide must pass through the base point ({d:.1} pt)");
        let d = dist_to_polyline(xf.to_screen3(cursor3), poly);
        assert!(d < 2.0, "cursor and guide must agree within the world-XY frame ({d:.1} pt)");
    }
    // The stored point is the pinned cursor (coherent storage of the world-frame point).
    click(&mut h, xf.to_screen3(cursor3));
    let doc = h.state().session.doc().unwrap();
    let Some(EntityKind::Line(line)) = doc.entity(handle).map(|e| &e.kind) else {
        panic!("the stretched entity must still be a line");
    };
    assert!((line.a - cursor3).len() < 1e-4, "the stored point must equal the pinned cursor, got {:?} vs {cursor3:?}", line.a);
}

#[test]
fn rotated_ucs_polar_angles_are_measured_in_world_xy_not_in_the_ucs_plane() {
    // Top view, UCS rotated 30° about Z (UCS +X = world 30°). Grip STRETCH dragged along
    // UCS +X: AutoCAD measures polar angles in the UCS plane and would engage its 0° ray;
    // axialCAD's world-XY tracker measures 30° and, with the default POLARANG 90°, engages
    // nothing. Conversely, dragging along world +X engages the world 0° ray, a direction that
    // in the UCS frame is -30° — where no UCS-frame polar ray exists.
    let (mut h, _handle) = app_with_elevated_line(5.0, "view.top");
    let rot = 30.0f64.to_radians();
    h.state_mut()
        .session
        .execute("ucs", &json!({ "origin": [0.0, 0.0, 0.0], "x_axis": [rot.cos(), rot.sin(), 0.0], "y_pt": [-rot.sin(), rot.cos(), 0.0] }))
        .unwrap();
    h.run_steps(2);
    let base3 = Vec3::new(0.0, 0.0, 5.0);
    grab_grip(&mut h, base3);
    // (a) Drag along UCS +X (world 30°), 8 units.
    let ucs_x = Vec3::new(rot.cos(), rot.sin(), 0.0);
    let target_a = base3 + ucs_x * 8.0;
    let xf = h.state().canvas.xf.unwrap();
    let tol = 6.0 / xf.scale;
    let miss_px = 8.0 * rot.sin() * xf.scale; // perpendicular distance to the world 0° ray, in points
    assert!(miss_px > 4.0 * 6.0, "the drag must stay far outside the tracking tolerance ({miss_px:.1} pt vs 6 pt)");
    move_to(&mut h, xf.to_screen3(target_a));
    h.run_steps(2);
    assert!(
        !polar_track_engaged(&h),
        "dragging along UCS +X (world 30°) must not engage any world-frame polar ray with POLARANG 90° (miss {miss_px:.1} pt, tol {tol:.3} units)"
    );
    // The free drag still follows the pointer on the (horizontal) UCS plane.
    let cursor3 = h.state().canvas.cursor3.expect("a 3D cursor during the free drag");
    assert!((cursor3 - target_a).len() < 0.05, "the free drag must follow the pointer, got {cursor3:?} vs {target_a:?}");
    // (b) Now drag along world +X: the world-frame 0° ray engages.
    let target_b = base3 + Vec3::new(4.0, 0.0, 0.0);
    let xf = h.state().canvas.xf.unwrap();
    move_to(&mut h, xf.to_screen3(target_b));
    h.run_steps(2);
    assert!(polar_track_engaged(&h), "dragging along world +X must engage the world-frame 0° polar ray");
    let app = h.state();
    let cursor3 = app.canvas.cursor3.expect("a 3D cursor while tracking");
    assert!(
        cursor3.y.abs() < 1e-9 && (cursor3.z - 5.0).abs() < 1e-9,
        "the cursor must sit on the world +X ray at the base elevation, got {cursor3:?}"
    );
    // The tracked direction in the UCS frame is -30°: 30° away from every UCS-frame polar ray
    // (UCS 0°/90°/180°/270° = world 30°/120°/210°/300°). That is the quantified frame deviation.
    let ucs = app.session.ucs();
    let local = ucs.to_local(cursor3 - base3).xy();
    let ucs_angle = local.angle().to_degrees();
    eprintln!("rotated UCS (30°): world-frame drag along +X tracks at world 0° = UCS frame {ucs_angle:.1}°");
    // `angle()` is normalized to [0, 360): -30° reads as 330°.
    let deviation = (ucs_angle + 30.0 + 180.0).rem_euclid(360.0) - 180.0;
    assert!(deviation.abs() < 0.5, "the tracked direction must be -30° in the UCS frame, got {ucs_angle:.1}°");
    // Within the world-XY frame, cursor and guide agree.
    let xf = app.canvas.xf.unwrap();
    for poly in tracking_guide_polylines(app, &xf, 1000.0) {
        let d = dist_to_polyline(xf.to_screen3(cursor3), &poly);
        assert!(d < 2.0, "cursor and guide must agree within the world-XY frame ({d:.1} pt)");
    }
}
