//! Regression tests for uniform positive 3D scaling of planar entities via the `SCALE` command.
//!
//! These tests guard the fix for the reported bug where `SCALE` scaled X/Y but left Z (heights)
//! unchanged. A 3D scale must move every coordinate by `q = base + factor * (p - base)`, including Z,
//! so a base rectangle of 430x300 at Z=0 scaled by 1.1 becomes 473x330 and walls at Z=200 / Z=260
//! become Z=220 / Z=286, with shared endpoints still coinciding.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cadcraft_doc::{EntityKind, Handle};
use cadcraft_engine::Session;
use cadcraft_geom::Vec3;
use serde_json::json;

fn line_pts(s: &Session, h: &Handle) -> (Vec3, Vec3) {
    match &s.doc().unwrap().entity(*h).unwrap().kind {
        EntityKind::Line(l) => (l.a, l.b),
        other => panic!("expected a line, got {other:?}"),
    }
}

#[test]
fn scale_3d_line_scales_z_about_base() {
    // A spatial line at Z=10, scaled by 2 about base (0,0,0): Z doubles too.
    let mut s = Session::new();
    let l = s.execute("line", &json!({ "points": [[0.0, 0.0, 10.0], [10.0, 0.0, 10.0]] })).unwrap();
    let h = Handle::parse_hex(l["handles"][0].as_str().unwrap()).unwrap();

    s.execute("scale", &json!({ "handles": [h.hex()], "base": [0.0, 0.0, 0.0], "factor": 2.0 })).unwrap();

    let (a, b) = line_pts(&s, &h);
    assert!(a.near(Vec3::new(0.0, 0.0, 20.0), 1e-9), "a={a:?}");
    assert!(b.near(Vec3::new(20.0, 0.0, 20.0), 1e-9), "b={b:?}");
}

#[test]
fn scale_3d_base_with_nonzero_z_scales_z_correctly() {
    // A line lying in Z=0 scaled by 2 about base P=(4,2,10): each point moves away from P, so
    // Z goes 0 -> 10 + 2*(0-10) = -10 (not left at 0 as the old 2D path did).
    let mut s = Session::new();
    let l = s.execute("line", &json!({ "points": [[5.0, 3.0, 0.0], [7.0, 3.0, 0.0]] })).unwrap();
    let h = Handle::parse_hex(l["handles"][0].as_str().unwrap()).unwrap();

    s.execute("scale", &json!({ "handles": [h.hex()], "base": [4.0, 2.0, 10.0], "factor": 2.0 })).unwrap();

    let (a, b) = line_pts(&s, &h);
    assert!(a.near(Vec3::new(6.0, 4.0, -10.0), 1e-9), "a={a:?}");
    assert!(b.near(Vec3::new(10.0, 4.0, -10.0), 1e-9), "b={b:?}");
}

#[test]
fn scale_2d_preserves_z_zero_no_regression() {
    // Existing 2D behaviour must not regress: base Z=0 and geometry in Z=0 stay in Z=0.
    let mut s = Session::new();
    let l = s.execute("line", &json!({ "points": [[1.0, 2.0, 0.0], [4.0, 6.0, 0.0]] })).unwrap();
    let h = Handle::parse_hex(l["handles"][0].as_str().unwrap()).unwrap();

    s.execute("scale", &json!({ "handles": [h.hex()], "base": [0.0, 0.0, 0.0], "factor": 3.0 })).unwrap();

    let (a, b) = line_pts(&s, &h);
    assert!(a.near(Vec3::new(3.0, 6.0, 0.0), 1e-9), "a={a:?}");
    assert!(b.near(Vec3::new(12.0, 18.0, 0.0), 1e-9), "b={b:?}");
}

#[test]
fn scale_3d_copy_true_leaves_original_intact() {
    // copy=true must not move the original; the copy is the scaled 3D object.
    let mut s = Session::new();
    let l = s.execute("line", &json!({ "points": [[0.0, 0.0, 10.0], [5.0, 0.0, 10.0]] })).unwrap();
    let h = Handle::parse_hex(l["handles"][0].as_str().unwrap()).unwrap();
    let (oa, ob) = line_pts(&s, &h);

    let copy_res = s.execute("scale", &json!({ "handles": [h.hex()], "base": [0.0, 0.0, 10.0], "factor": 2.0, "copy": true })).unwrap();
    let copy_handles = copy_res["handles"].as_array().unwrap();
    assert_eq!(copy_handles.len(), 1);
    let ch = Handle::parse_hex(copy_handles[0].as_str().unwrap()).unwrap();

    // Original untouched.
    let (a, b) = line_pts(&s, &h);
    assert!(a.near(oa, 1e-9) && b.near(ob, 1e-9));
    // Copy scaled about base (0,0,10): a=(0,0,10) fixed, b=(5,0,10)->(10,0,10).
    let (ca, cb) = line_pts(&s, &ch);
    assert!(ca.near(Vec3::new(0.0, 0.0, 10.0), 1e-9), "ca={ca:?}");
    assert!(cb.near(Vec3::new(10.0, 0.0, 10.0), 1e-9), "cb={cb:?}");
}

#[test]
fn scale_3d_undo_redo_restores_and_reapplies() {
    // Undo restores the pre-scale geometry; redo re-applies the 3D scale.
    let mut s = Session::new();
    let l = s.execute("line", &json!({ "points": [[0.0, 0.0, 10.0], [10.0, 0.0, 10.0]] })).unwrap();
    let h = Handle::parse_hex(l["handles"][0].as_str().unwrap()).unwrap();

    s.execute("scale", &json!({ "handles": [h.hex()], "base": [0.0, 0.0, 0.0], "factor": 2.0 })).unwrap();
    let (a, b) = line_pts(&s, &h);
    assert!(a.near(Vec3::new(0.0, 0.0, 20.0), 1e-9), "a={a:?}");
    assert!(b.near(Vec3::new(20.0, 0.0, 20.0), 1e-9), "b={b:?}");

    s.execute("undo", &json!({})).unwrap();
    let (a, b) = line_pts(&s, &h);
    assert!(a.near(Vec3::new(0.0, 0.0, 10.0), 1e-9), "a={a:?}");
    assert!(b.near(Vec3::new(10.0, 0.0, 10.0), 1e-9), "b={b:?}");

    s.execute("redo", &json!({})).unwrap();
    let (a, b) = line_pts(&s, &h);
    assert!(a.near(Vec3::new(0.0, 0.0, 20.0), 1e-9), "a={a:?}");
    assert!(b.near(Vec3::new(20.0, 0.0, 20.0), 1e-9), "b={b:?}");
}

#[test]
fn scale_3d_shared_endpoints_keep_coinciding() {
    // Two lines sharing an endpoint (like a wall meeting a ridge). Scaling both about the same
    // base keeps the shared endpoint coincident, so the geometry stays watertight.
    let mut s = Session::new();
    let l1 = s.execute("line", &json!({ "points": [[0.0, 0.0, 0.0], [10.0, 0.0, 20.0]] })).unwrap();
    let l2 = s.execute("line", &json!({ "points": [[10.0, 0.0, 20.0], [20.0, 0.0, 0.0]] })).unwrap();
    let h1 = Handle::parse_hex(l1["handles"][0].as_str().unwrap()).unwrap();
    let h2 = Handle::parse_hex(l2["handles"][0].as_str().unwrap()).unwrap();

    s.execute("scale", &json!({ "handles": [h1.hex(), h2.hex()], "base": [0.0, 0.0, 0.0], "factor": 1.1 })).unwrap();

    let (_, b1) = line_pts(&s, &h1);
    let (a2, _) = line_pts(&s, &h2);
    // Shared endpoint (10,0,20) -> 1.1*(10,0,20) = (11,0,22) for both lines.
    assert!(b1.near(Vec3::new(11.0, 0.0, 22.0), 1e-9), "b1={b1:?}");
    assert!(a2.near(Vec3::new(11.0, 0.0, 22.0), 1e-9), "a2={a2:?}");
    // Both ends of each line match the transformed shared point.
    let (a1, _) = line_pts(&s, &h1);
    let (_, b2) = line_pts(&s, &h2);
    assert!(a1.near(Vec3::new(0.0, 0.0, 0.0), 1e-9));
    assert!(b2.near(Vec3::new(22.0, 0.0, 0.0), 1e-9));
}
