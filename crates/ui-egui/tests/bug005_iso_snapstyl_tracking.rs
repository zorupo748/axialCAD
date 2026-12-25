//! BUG-005 directed checks, point 2: SNAPSTYL 1 (isometric snap style) and its interaction
//! with the polar / tracking guides.
//!
//! Mechanical facts under test (all driven with real mouse events through the egui kittest
//! harness, LINE command, top/plan view, world UCS):
//!
//! * ORTHO with `isodraft` constrains to the current isoplane's axes
//!   (`snap::iso::constrain` / `ortho`, crates/engine/src/snap/iso.rs:130-160, applied in
//!   `Session::snap_cursor` at crates/engine/src/snap/tracking.rs:897-900) — the
//!   AutoCAD-documented isometric behaviour.
//! * With SNAPMODE on, the isometric lattice snap runs BEFORE the tracker
//!   (`snap::iso::grid_snap` at crates/engine/src/snap/tracking.rs:877), and a tracking hit
//!   then overrides the lattice point (the tracker returns the point ON the path,
//!   crates/engine/src/snap/tracking.rs:878-891): the resolved cursor can leave the iso
//!   lattice onto a polar ray.
//! * The polar angles themselves ignore the isoplane: `TrackConfig::relative_to` builds them
//!   from POLARANG / ANGBASE only (crates/engine/src/snap/tracking.rs:276-293, 309-327); the
//!   isoplane axes (30°/90°/150°) only reach ortho, the lattice and the grid. Whether
//!   AutoCAD also swings polar tracking to the isoplane axes under SNAPSTYL 1 could not be
//!   verified black-box in this audit; the test quantifies what axialCAD does.

use cadcraft_engine::Session;
use cadcraft_engine::doc::{Drawing, EntityKind, Line};
use cadcraft_engine::geom::{Vec2, Vec3};
use cadcraft_engine::snap::iso::IsoPlane;
use cadcraft_engine::snap::tracking::PathKind;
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

/// Top (plan) view over a small working set, world UCS, no object snaps, no OTRACK
/// acquisition, no soft axis tracking: only the mode under test can move the cursor.
/// A line along Y gives the view non-degenerate extents.
fn iso_app() -> Harness<'static, CadApp> {
    let mut session = Session::empty();
    session.open_drawing(Drawing::new_metric(), "bug005 iso", None);
    session.add_entity(EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(10.0, 0.0, 0.0) })).unwrap();
    session.add_entity(EntityKind::Line(Line { a: Vec3::new(20.0, 0.0, 0.0), b: Vec3::new(20.0, 10.0, 0.0) })).unwrap();
    session.execute("view.set", &json!({"center": [8.0, 3.0], "height": 24.0})).unwrap();
    session.settings.osmode = 0;
    session.settings.otrack = false;
    session.settings.axistrack = false;
    session.settings.snapmode = false;
    session.settings.orthomode = false;
    session.settings.polarmode = true;
    session.settings.isodraft = true;
    session.settings.isoplane = IsoPlane::Top; // axes 30° and 150°
    make_harness(CadApp::new(session, Services::default()))
}

/// Start LINE and place the first point on the world origin (a lattice point of every
/// isoplane, so grid snap cannot move it). Returns the resolved 3D base and 2D base (the
/// screen round-trip goes through f32 point coordinates, hence the tolerances below).
fn line_from_origin(h: &mut Harness<'static, CadApp>) -> (Vec3, Vec2) {
    h.state_mut().cmdline("line");
    h.run_steps(2);
    assert_eq!(h.state().session.running.as_ref().map(|r| r.id.as_str()), Some("line"));
    let xf = h.state().canvas.xf.unwrap();
    click(h, xf.to_screen3(Vec3::new(0.0, 0.0, 0.0)));
    let prompt = h.state().session.current_prompt().expect("LINE continuation prompt");
    let base3 = prompt.base3.expect("LINE continuation 3D base");
    let base2 = prompt.base.expect("LINE continuation 2D base");
    assert!((base3 - Vec3::new(0.0, 0.0, 0.0)).len() < 1e-3, "the first LINE point must land on the origin, got {base3:?}");
    (base3, base2)
}

/// The 2D cursor the session resolved (world XY in this plan view).
fn cursor2(h: &Harness<'static, CadApp>) -> Vec2 {
    h.state().session.cursor
}

/// Set the drawing's SNAPUNIT header var: the engine reads the snap spacing from the drawing
/// header (`Session::drafting_settings`, crates/engine/src/lib.rs:1164-1175), not from the
/// session settings snapshot.
fn set_snap_unit(h: &mut Harness<'static, CadApp>, d: f64) {
    h.state_mut().session.doc_mut().unwrap().header.set("SNAPUNIT", cadcraft_engine::doc::HVal::Point(Vec3::new(d, d, 0.0)));
}
/// Whether `p` is a point of the isometric lattice of spacing `d` through the origin
/// (Top/Left/Right planes share the lattice `i·(d cos30, d sin30) + j·(0, d)`).
fn on_iso_lattice(p: Vec2, d: f64) -> bool {
    const COS30: f64 = 0.866_025_403_784_438_6;
    let i = p.x / (d * COS30);
    let j = (p.y - i * d * 0.5) / d;
    (i - i.round()).abs() < 1e-6 && (j - j.round()).abs() < 1e-6
}

#[test]
fn iso_ortho_follows_the_isoplane_axes() {
    // ORTHO with SNAPSTYL 1 constrains the cursor to the current isoplane's axes (Top: 30° and
    // 150°), not to world X/Y. Drag towards world 40°: the nearest Top-plane axis is 30°.
    let mut h = iso_app();
    {
        let s = &mut h.state_mut().session;
        s.settings.orthomode = true;
        s.settings.polarmode = false; // ortho on also turns polar tracking off (tracking.rs:290)
    }
    line_from_origin(&mut h);
    let ang = 40.0f64.to_radians();
    let raw = Vec2::new(5.0 * ang.cos(), 5.0 * ang.sin());
    let xf = h.state().canvas.xf.unwrap();
    move_to(&mut h, xf.to_screen3(raw.to3(0.0)));
    h.run_steps(2);
    let c = cursor2(&h);
    let base2 = h.state().session.current_prompt().and_then(|p| p.base).expect("LINE 2D base");
    let dir = (c - base2).normalized();
    let expected = Vec2::from_angle(30.0f64.to_radians());
    assert!(
        dir.dot(expected) > 0.9999,
        "iso ORTHO must constrain to the isoplane 30° axis, got cursor {c:?} (direction {dir:?} from base {base2:?})"
    );
    // And not to a world axis.
    assert!(dir.dot(Vec2::X).abs() < 0.99, "iso ORTHO must not constrain to world X, got {c:?}");
}

#[test]
fn iso_lattice_snap_runs_before_tracking_and_tracking_overrides_it() {
    // With SNAPMODE + SNAPSTYL 1 on, the cursor first snaps to the isometric lattice
    // (tracking.rs:877) and the tracker then tests the LATTICE point against the polar paths.
    // When a lattice point lies within the tracking tolerance of a polar ray but off it, the
    // resolved cursor leaves the lattice and lands ON the ray (tracking.rs:878-891).
    let mut h = iso_app();
    let xf0 = h.state().canvas.xf.unwrap();
    let tol = 6.0 / xf0.scale; // the tracker's tolerance in world units (canvas.rs:2900)
    // Lattice spacing d = tol: Top-plane lattice rows sit every d/2 = tol/2 in Y, so the row
    // at y = d/2 is inside the tolerance of the +X polar ray but off it.
    let d = tol;
    set_snap_unit(&mut h, d);
    h.state_mut().session.settings.snapmode = true;
    line_from_origin(&mut h);
    // A lattice point on the y = d/2 row, far enough from the base (i = 11, j = -5):
    // L = 11·(d cos30, d/2) - 5·(0, d) = (9.526·d, 0.5·d).
    const COS30: f64 = 0.866_025_403_784_438_6;
    let lattice = Vec2::new(11.0 * d * COS30, 11.0 * d * 0.5 - 5.0 * d);
    assert!(on_iso_lattice(lattice, d), "the drag target must be an iso lattice point");
    assert!(lattice.y > 0.0 && lattice.y < tol, "the lattice point must sit inside tol of the +X ray but off it");
    let xf = h.state().canvas.xf.unwrap();
    move_to(&mut h, xf.to_screen3(lattice.to3(0.0)));
    h.run_steps(2);
    // The tracker engaged the +X polar ray from the lattice point...
    let engaged = h.state().canvas.track.as_ref().is_some_and(|tr| tr.paths.iter().any(|p| p.kind == PathKind::Polar));
    assert!(engaged, "polar tracking must engage from the iso lattice point near the +X ray");
    // ...and the resolved cursor left the lattice and landed ON the ray.
    let c = cursor2(&h);
    assert!(c.y.abs() < 1e-6, "the tracked cursor must lie on the +X polar ray, got {c:?}");
    assert!((c.x - lattice.x).abs() < 1e-6, "the tracked cursor keeps the lattice point's X, got {c:?} vs {lattice:?}");
    assert!(!on_iso_lattice(c, d), "the tracked cursor must be OFF the iso lattice (tracking overrode the lattice snap), got {c:?}");
}

#[test]
fn iso_lattice_snap_holds_when_no_tracking_path_is_near() {
    // Control for the previous test: with polar tracking off, the same lattice point resolves
    // exactly to itself — the lattice snap is what holds the cursor, not the tracker.
    let mut h = iso_app();
    let xf0 = h.state().canvas.xf.unwrap();
    let tol = 6.0 / xf0.scale;
    let d = tol;
    {
        let s = &mut h.state_mut().session;
        s.settings.snapmode = true;
        s.settings.polarmode = false;
    }
    set_snap_unit(&mut h, d);
    line_from_origin(&mut h);
    const COS30: f64 = 0.866_025_403_784_438_6;
    let lattice = Vec2::new(11.0 * d * COS30, 11.0 * d * 0.5 - 5.0 * d);
    let xf = h.state().canvas.xf.unwrap();
    move_to(&mut h, xf.to_screen3(lattice.to3(0.0)));
    h.run_steps(2);
    assert!(h.state().canvas.track.is_none(), "no tracking path may engage with polar tracking off");
    let c = cursor2(&h);
    assert!((c - lattice).len() < 1e-6, "with no path near, the cursor must stay on the iso lattice point {lattice:?}, got {c:?}");
}

#[test]
fn iso_polar_angles_ignore_the_isoplane() {
    // The polar paths follow POLARANG / ANGBASE (default 90° → 0°/90°/180°/270°), not the
    // isoplane axes. Dragging along the Top isoplane's 30° axis (an iso axis) engages NO polar
    // path: the perpendicular distance to the nearest world polar ray grows as sin(30°)·t.
    let mut h = iso_app();
    let (_, base2) = line_from_origin(&mut h);
    let t = 4.0;
    let raw = base2 + Vec2::from_angle(30.0f64.to_radians()) * t; // along the Top isoplane X axis
    let xf = h.state().canvas.xf.unwrap();
    let tol = 6.0 / xf.scale;
    // Perpendicular distance from the drag to the nearest world polar ray (the 0° ray): t·sin30°.
    let miss = (raw - base2).y.abs();
    assert!(miss > 4.0 * tol, "the drag must stay far outside the tracking tolerance ({miss:.3} vs tol {tol:.3})");
    move_to(&mut h, xf.to_screen3(raw.to3(0.0)));
    h.run_steps(2);
    assert!(
        h.state().canvas.track.is_none(),
        "no polar path may engage along the isoplane 30° axis with POLARANG 90° (polar angles ignore the isoplane); cursor {:?}",
        cursor2(&h)
    );
    // The cursor follows the raw drag (free point), it is not constrained to any iso axis.
    let c = cursor2(&h);
    assert!((c - raw).len() < 1e-3, "with no path near, the cursor must follow the raw drag {raw:?}, got {c:?}");
    // Quantify the frame deviation: the tracker measures the drag at 30° in the world frame
    // while its isoplane-frame angle is 0° — a 30° deviation, equal to the isoplane rotation.
    let world_angle = (c - base2).angle().to_degrees();
    assert!((world_angle - 30.0).abs() < 0.1, "the tracker measures the drag at {world_angle:.2}° in the world frame, not at the isoplane-frame 0°");
}
