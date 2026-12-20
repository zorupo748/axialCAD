//! BUG-005 spatial oracles, engine level.
//!
//! BUG-005: during a grip edit (STRETCH/MOVE) whose base grip sits at a non-zero elevation,
//! the polar / axis tracking guides are drawn on the ground plane (Z=0) instead of passing
//! through the point being manipulated, and under a custom (vertical/inclined) UCS the tracked
//! point itself resolves off the plane through the base.
//!
//! This file codifies the engine-side contracts the fix must preserve (they pass against the
//! current code and must keep passing) plus the mathematical building blocks a correct fix
//! needs (UCS-plane polar rays through a real 3D base). The behavioural oracles that fail
//! against the current code live in `crates/ui-egui/tests/bug005_spatial_tracking_oracles.rs`
//! because the defective resolution/rendering happens in the UI layer.
//!
//! Run: `cargo test -p cadcraft-engine --test bug005_spatial_oracles`

use cadcraft_doc::{EntityKind, Line};
use cadcraft_engine::geom::{Spline as GSpline, UcsFrame, Vec2, Vec3};
use cadcraft_engine::{Input, Session};

fn line_at(z: f64) -> (Session, cadcraft_doc::Handle) {
    let mut s = Session::new();
    let h = s.add_entity(EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, z), b: Vec3::new(10.0, 0.0, z) })).unwrap();
    (s, h)
}

fn stored_line(s: &Session, h: cadcraft_doc::Handle) -> Line {
    let EntityKind::Line(l) = &s.doc().unwrap().entity(h).unwrap().kind else { panic!("expected a line") };
    l.clone()
}

/// The grip STRETCH/MOVE prompt must publish the real 3D base (the hot grip's position),
/// at any elevation, so the UI can build the guides through it.
#[test]
fn grip_prompt_publishes_the_real_3d_base_at_any_elevation() {
    for z in [0.0, 30.0, -15.0] {
        let (mut s, h) = line_at(z);
        let base = Vec3::new(0.0, 0.0, z);
        s.start_grip_edit(&[(h, 0)]).unwrap();
        let prompt = s.current_prompt().unwrap();
        assert!(prompt.spatial_point, "z={z}: grip prompt must be spatial");
        assert_eq!(prompt.base3, Some(base), "z={z}: base3 must be the grip's 3D position");
        assert_eq!(prompt.base, Some(base.xy()), "z={z}: the 2D base is the base's XY");
        // MOVE mode keeps the same 3D base.
        s.input(Input::Enter).unwrap();
        let prompt = s.current_prompt().unwrap();
        assert_eq!(prompt.base3, Some(base), "z={z}: MOVE must keep the 3D base");
        assert!(prompt.message.contains("MOVE"), "z={z}: {}", prompt.message);
    }
}

/// STRETCH applies the full 3D delta of a Point3 destination: the hot endpoint lands exactly
/// on the destination, at any base elevation (0, positive, negative).
#[test]
fn grip_stretch_applies_the_full_3d_delta() {
    for z in [0.0, 30.0, -15.0] {
        let (mut s, h) = line_at(z);
        s.start_grip_edit(&[(h, 0)]).unwrap();
        let to = Vec3::new(4.0, 3.0, z + 7.0);
        s.input(Input::Point3(to)).unwrap();
        let l = stored_line(&s, h);
        assert!(l.a.near(to, 1e-9), "z={z}: hot endpoint must land on the 3D destination: {:?}", l.a);
        assert!(l.b.near(Vec3::new(10.0, 0.0, z), 1e-9), "z={z}: the other endpoint must not move: {:?}", l.b);
    }
}

/// A planar (2D) destination keeps the base elevation (the UI lifts it onto the base plane).
#[test]
fn grip_stretch_with_a_planar_destination_keeps_the_base_elevation() {
    for z in [0.0, 30.0, -15.0] {
        let (mut s, h) = line_at(z);
        s.start_grip_edit(&[(h, 0)]).unwrap();
        s.input(Input::Point(Vec2::new(4.0, 3.0))).unwrap();
        let l = stored_line(&s, h);
        assert!((l.a.z - z).abs() < 1e-9, "z={z}: planar stretch must keep the elevation: {:?}", l.a);
        assert!(l.a.xy().near(Vec2::new(4.0, 3.0), 1e-9), "z={z}: {:?}", l.a);
    }
}

/// The whole grip edit is one undo step: undo restores the original 3D geometry, redo
/// reapplies it exactly.
#[test]
fn grip_edit_undo_redo_round_trip_preserves_3d_geometry() {
    for z in [0.0, 30.0, -15.0] {
        let (mut s, h) = line_at(z);
        let before = stored_line(&s, h);
        s.start_grip_edit(&[(h, 0)]).unwrap();
        let to = Vec3::new(4.0, 3.0, z);
        s.input(Input::Point3(to)).unwrap();
        let after = stored_line(&s, h);
        assert!(after.a.near(to, 1e-9), "z={z}");
        s.undo().unwrap();
        assert_eq!(stored_line(&s, h), before, "z={z}: undo must restore the original line");
        s.redo().unwrap();
        assert_eq!(stored_line(&s, h), after, "z={z}: redo must reapply the edit");
    }
}

/// MOVE by grip translates every target by the same delta; with a destination at the base
/// elevation the translated copy keeps each endpoint's elevation.
#[test]
fn grip_move_at_constant_elevation_translates_without_changing_z() {
    for z in [0.0, 30.0, -15.0] {
        let (mut s, h) = line_at(z);
        s.start_grip_edit(&[(h, 0)]).unwrap();
        s.input(Input::Enter).unwrap(); // STRETCH -> MOVE
        let to = Vec3::new(4.0, 3.0, z);
        s.input(Input::Point3(to)).unwrap();
        let l = stored_line(&s, h);
        let delta = to - Vec3::new(0.0, 0.0, z);
        assert!(l.a.near(to, 1e-9), "z={z}: {:?}", l.a);
        assert!(l.b.near(Vec3::new(10.0, 0.0, z) + delta, 1e-9), "z={z}: {:?}", l.b);
        assert!((l.a.z - z).abs() < 1e-9 && (l.b.z - z).abs() < 1e-9, "z={z}: elevations kept: {l:?}");
    }
}

/// ADJACENT FINDING (BUG-005-a, may be by design — coordinator decides): a grip MOVE whose
/// Point3 destination changes Z drops the Z component unless the point arrives as a spatial
/// END-snap override (griphot.rs `edit`: only `input_is_spatial_end_override` takes the
/// `translate_entities_3d` branch; otherwise the planar `mode_matrix` is applied).
/// Oracle: the move must apply the full 3D delta like STRETCH does.
#[test]
// BUG-005-a oracle (was ignored; activated for the fix): grip MOVE must apply the full 3D delta
fn grip_move_should_apply_the_full_3d_delta() {
    for z in [0.0, 30.0, -15.0] {
        let (mut s, h) = line_at(z);
        s.start_grip_edit(&[(h, 0)]).unwrap();
        s.input(Input::Enter).unwrap(); // STRETCH -> MOVE
        let to = Vec3::new(4.0, 3.0, z + 7.0);
        s.input(Input::Point3(to)).unwrap();
        let l = stored_line(&s, h);
        assert!(l.a.near(to, 1e-9), "z={z}: MOVE must land on the 3D destination: {:?}", l.a);
        // Rigid MOVE: every point takes the same delta (4, 3, 7), so b = (10,0,z) + delta.
        // (The original oracle expected (10,0,z+7) here, which no rigid translation satisfies.)
        assert!(l.b.near(Vec3::new(14.0, 3.0, z + 7.0), 1e-9), "z={z}: rigid delta must apply to b too: {:?}", l.b);
    }
}

/// Building block for the fix: a polar ray at angle `a` from a real 3D base `base` in the
/// active UCS plane is `base + (cos a * x_axis + sin a * y_axis) * t` — it passes through the
/// base and follows the spatial direction of the UCS axis, for world, vertical, inclined and
/// displaced UCS frames. The guide and the tracked point must both be built from this ray.
#[test]
fn polar_ray_in_the_ucs_plane_through_the_3d_base() {
    let frames = [
        ("world", UcsFrame::world()),
        (
            "vertical (UCS XY = world XZ)",
            UcsFrame { origin: Vec3::new(0.0, 0.0, 0.0), x_axis: Vec3::X, y_axis: Vec3::Z, z_axis: Vec3::new(0.0, -1.0, 0.0) },
        ),
        (
            "inclined 45deg",
            UcsFrame {
                origin: Vec3::new(0.0, 0.0, 10.0),
                x_axis: Vec3::X,
                y_axis: Vec3::new(0.0, 0.5_f64.sqrt(), 0.5_f64.sqrt()),
                z_axis: Vec3::new(0.0, -0.5_f64.sqrt(), 0.5_f64.sqrt()),
            },
        ),
        ("displaced", UcsFrame { origin: Vec3::new(3.0, -2.0, 7.0), ..UcsFrame::world() }),
    ];
    for (name, ucs) in frames {
        for z in [0.0, 30.0, -15.0] {
            let base = Vec3::new(1.0, 2.0, z);
            for (angle, axis) in [(0.0, ucs.x_axis), (std::f64::consts::FRAC_PI_2, ucs.y_axis)] {
                let dir = ucs.x_axis * angle.cos() + ucs.y_axis * angle.sin();
                let t = 5.0;
                let point = base + dir * t;
                // The ray passes through the real 3D base…
                assert!(point.near(base + axis * t, 1e-9), "{name} z={z} angle={angle}");
                // …and stays in the UCS plane through the base (constant local z).
                let local_base = ucs.to_local(base);
                let local_point = ucs.to_local(point);
                assert!((local_point.z - local_base.z).abs() < 1e-9, "{name} z={z}: ray leaves the base plane");
                // Round trip: local polar coordinates in the plane through the base map back to the
                // same world point (to_world2 alone would drop the base's local z).
                let local2 = Vec2::new(local_base.x + t * angle.cos(), local_base.y + t * angle.sin());
                let round = ucs.to_world(Vec3::new(local2.x, local2.y, local_base.z));
                assert!(round.near(point, 1e-9), "{name} z={z}: round trip");
            }
        }
    }
}

/// Building block for the fix: the world UCS frame is the identity, so a world-XY polar ray
/// from an elevated base lifted by the base's Z is the correct 3D ray (this is why the world
/// UCS case only shows the rendering half of BUG-005).
#[test]
fn world_ucs_lift_by_base_z_is_the_identity_on_xy() {
    let ucs = UcsFrame::world();
    let base = Vec3::new(1.0, 2.0, 30.0);
    let local = ucs.to_local(base);
    assert_eq!(local, base, "world UCS to_local is the identity");
    let eff = Vec2::new(5.0, 2.0);
    let lifted = ucs.to_world(Vec3::new(eff.x, eff.y, local.z));
    assert_eq!(lifted, Vec3::new(5.0, 2.0, 30.0));
}

/// BUG-005-a regression: a NEGATIVE Z delta is kept as well (base elevations positive and
/// negative), so the fix is not a one-direction patch.
#[test]
fn grip_move_should_apply_a_negative_z_delta() {
    for z in [30.0, -15.0] {
        let (mut s, h) = line_at(z);
        s.start_grip_edit(&[(h, 0)]).unwrap();
        s.input(Input::Enter).unwrap(); // STRETCH -> MOVE
        let to = Vec3::new(4.0, 3.0, z - 7.0);
        s.input(Input::Point3(to)).unwrap();
        let l = stored_line(&s, h);
        assert!(l.a.near(to, 1e-9), "z={z}: MOVE must land on the 3D destination: {:?}", l.a);
        assert!(l.b.near(Vec3::new(14.0, 3.0, z - 7.0), 1e-9), "z={z}: rigid delta must apply to b too: {:?}", l.b);
    }
}

/// BUG-005-a regression: the full 3D delta is kept under custom UCS frames (vertical,
/// inclined 45 degrees, displaced). The stored geometry is world-space, so the frame must
/// not alter the applied delta.
#[test]
fn grip_move_3d_delta_under_custom_ucs() {
    let half = 0.5_f64.sqrt();
    let frames = [
        ("vertical", UcsFrame { origin: Vec3::new(0.0, 0.0, 0.0), x_axis: Vec3::X, y_axis: Vec3::Z, z_axis: Vec3::new(0.0, -1.0, 0.0) }),
        (
            "inclined 45deg",
            UcsFrame { origin: Vec3::new(0.0, 0.0, 10.0), x_axis: Vec3::X, y_axis: Vec3::new(0.0, half, half), z_axis: Vec3::new(0.0, -half, half) },
        ),
        ("displaced", UcsFrame { origin: Vec3::new(3.0, -2.0, 7.0), ..UcsFrame::world() }),
    ];
    for (name, ucs) in frames {
        for z in [30.0, -15.0] {
            let (mut s, h) = line_at(z);
            s.set_ucs(ucs).unwrap();
            s.start_grip_edit(&[(h, 0)]).unwrap();
            s.input(Input::Enter).unwrap(); // STRETCH -> MOVE
            let to = Vec3::new(4.0, 3.0, z + 7.0);
            s.input(Input::Point3(to)).unwrap();
            let l = stored_line(&s, h);
            assert!(l.a.near(to, 1e-9), "{name} z={z}: MOVE must land on the 3D destination: {:?}", l.a);
            assert!(l.b.near(Vec3::new(14.0, 3.0, z + 7.0), 1e-9), "{name} z={z}: {:?}", l.b);
        }
    }
}

/// BUG-005-a regression: the 3D delta applies to EVERY selected object (multiple selection),
/// not only to the object owning the hot grip.
#[test]
fn grip_move_3d_delta_applies_to_the_whole_selection() {
    let (mut s, h) = line_at(5.0);
    let h2 = s.add_entity(EntityKind::Line(Line { a: Vec3::new(0.0, 5.0, 5.0), b: Vec3::new(10.0, 5.0, 5.0) })).unwrap();
    s.set_selection(vec![h, h2]);
    s.start_grip_edit(&[(h, 0)]).unwrap();
    s.input(Input::Enter).unwrap(); // STRETCH -> MOVE
    let to = Vec3::new(4.0, 3.0, 12.0);
    s.input(Input::Point3(to)).unwrap();
    let delta = to - Vec3::new(0.0, 0.0, 5.0);
    let l1 = stored_line(&s, h);
    let l2 = stored_line(&s, h2);
    assert!(l1.a.near(to, 1e-9), "hot object must land on the destination: {:?}", l1.a);
    assert!(l2.a.near(Vec3::new(0.0, 5.0, 5.0) + delta, 1e-9), "second selected object must take the same 3D delta: {:?}", l2.a);
    assert!(l2.b.near(Vec3::new(10.0, 5.0, 5.0) + delta, 1e-9), "second selected object must take the same 3D delta: {:?}", l2.b);
}

/// BUG-005-a regression: undo/redo round-trip of a 3D grip MOVE at a negative elevation.
#[test]
fn grip_move_3d_delta_undo_redo() {
    let (mut s, h) = line_at(-15.0);
    let before = stored_line(&s, h);
    s.start_grip_edit(&[(h, 0)]).unwrap();
    s.input(Input::Enter).unwrap(); // STRETCH -> MOVE
    let to = Vec3::new(4.0, 3.0, -8.0);
    s.input(Input::Point3(to)).unwrap();
    let after = stored_line(&s, h);
    assert!(after.a.near(to, 1e-9), "MOVE must land on the 3D destination: {:?}", after.a);
    s.undo().unwrap();
    assert_eq!(stored_line(&s, h), before, "undo must restore the original line");
    s.redo().unwrap();
    assert_eq!(stored_line(&s, h), after, "redo must reapply the 3D move");
}

/// BUG-005-a guard: an explicitly PLANAR destination (2D input) keeps the elevation
/// unchanged — the fix must not turn 2D operations into 3D ones.
#[test]
fn grip_move_planar_input_keeps_the_elevation() {
    for z in [30.0, -15.0] {
        let (mut s, h) = line_at(z);
        s.start_grip_edit(&[(h, 0)]).unwrap();
        s.input(Input::Enter).unwrap(); // STRETCH -> MOVE
        s.input(Input::Point(Vec2::new(4.0, 3.0))).unwrap();
        let l = stored_line(&s, h);
        assert!(l.a.near(Vec3::new(4.0, 3.0, z), 1e-9), "z={z}: planar input must keep Z: {:?}", l.a);
        assert!(l.b.near(Vec3::new(14.0, 3.0, z), 1e-9), "z={z}: planar input must keep Z: {:?}", l.b);
    }
}

/// BUG-005-a regression (review finding): the TYPED path — coordinates typed at the command
/// line set input_is_explicit/input_has_explicit_z (lib.rs cmdline parsing). Typed WITH their
/// Z component the move is spatial and keeps all three components.
#[test]
fn grip_move_typed_input_with_z_keeps_the_3d_delta() {
    let (mut s, h) = line_at(0.0);
    s.start_grip_edit(&[(h, 0)]).unwrap();
    s.input(Input::Enter).unwrap(); // STRETCH -> MOVE
    s.cmdline("4,3,7").unwrap();
    let l = stored_line(&s, h);
    assert!(l.a.near(Vec3::new(4.0, 3.0, 7.0), 1e-9), "typed 3D destination must be honored: {:?}", l.a);
    assert!(l.b.near(Vec3::new(14.0, 3.0, 7.0), 1e-9), "rigid delta on b: {:?}", l.b);
}

/// BUG-005-a guard (review finding): typed coordinates WITHOUT a Z component are explicitly
/// planar — the elevation is kept, the fix must not spatialize 2D typing.
#[test]
fn grip_move_typed_input_without_z_stays_planar() {
    for z in [30.0, -15.0] {
        let (mut s, h) = line_at(z);
        s.start_grip_edit(&[(h, 0)]).unwrap();
        s.input(Input::Enter).unwrap(); // STRETCH -> MOVE
        s.cmdline("4,3").unwrap();
        let l = stored_line(&s, h);
        assert!(l.a.near(Vec3::new(4.0, 3.0, z), 1e-9), "z={z}: typed 2D must keep Z: {:?}", l.a);
        assert!(l.b.near(Vec3::new(14.0, 3.0, z), 1e-9), "z={z}: typed 2D must keep Z: {:?}", l.b);
    }
}

/// BUG-005-a review finding (major): translate_3d's catch-all skipped Z-carrying fields.
/// Hatch is covered by the review repro test; a Spline carries its elevations in its control
/// and fit points, and must take the same rigid 3D delta in a mixed selection.
#[test]
fn grip_move_spatial_applies_the_z_delta_to_a_spline() {
    let (mut s, h) = line_at(0.0);
    let mut sp = GSpline::from_control(vec![Vec2::new(0.0, 5.0), Vec2::new(5.0, 5.0), Vec2::new(10.0, 5.0)], 2);
    // The spline sits at z = 2: its control points carry the elevation.
    sp.control.iter_mut().for_each(|p| p.z = 2.0);
    let hs = s.add_entity(EntityKind::Spline(sp)).unwrap();
    s.set_selection(vec![h, hs]);
    s.start_grip_edit(&[(h, 0)]).unwrap();
    s.input(Input::Enter).unwrap(); // STRETCH -> MOVE
    let to = Vec3::new(4.0, 3.0, 7.0);
    s.input(Input::Point3(to)).unwrap();
    let doc = s.doc().unwrap();
    let EntityKind::Spline(sp) = &doc.entity(hs).unwrap().kind else { panic!("spline expected") };
    // Every point takes the full delta exactly once: xy by (4, 3), z by 7 (2 + 7 = 9).
    assert!(sp.control[0].near(Vec3::new(4.0, 8.0, 9.0), 1e-9), "spline points must take the rigid 3D delta once, got {:?}", sp.control);
    assert!(sp.control.iter().all(|p| (p.z - 9.0).abs() < 1e-9), "z delta: {:?}", sp.control);
    let l = stored_line(&s, h);
    assert!(l.a.near(to, 1e-9), "line must take the full 3D delta: {:?}", l.a);
}

/// Declared behavior (review minor): STRETCH with typed coordinates WITH their Z component
/// keeps the Z delta too (same root cause as BUG-005-a; previously the typed Z was dropped).
#[test]
fn grip_stretch_typed_input_with_z_keeps_the_3d_delta() {
    let (mut s, h) = line_at(0.0);
    s.start_grip_edit(&[(h, 0)]).unwrap();
    s.cmdline("4,3,7").unwrap();
    let l = stored_line(&s, h);
    assert!(l.a.near(Vec3::new(4.0, 3.0, 7.0), 1e-9), "typed 3D stretch must honor Z: {:?}", l.a);
    assert!(l.b.near(Vec3::new(10.0, 0.0, 0.0), 1e-9), "the far endpoint must not move: {:?}", l.b);
}
