//! Regression tests for RECTANG spatial elevation preservation.

use cadcraft_doc::{EntityKind, Handle};
use cadcraft_engine::{
    Input, Session,
    geom::{Vec2, Vec3},
};
use serde_json::json;

fn last_lwpoly(s: &Session) -> &cadcraft_doc::LwPolyline {
    let ent = s.doc().unwrap().model.iter().last().expect("at least one entity");
    match &ent.kind {
        EntityKind::LwPolyline(pl) => pl,
        other => panic!("expected LwPolyline, got {other:?}"),
    }
}

#[test]
fn json_rectang_preserves_p1_z_when_elevation_omitted() {
    let mut s = Session::new();
    let res = s.execute("rectang", &json!({ "p1": [400.0, 125.0, 100.0], "p2": [450.0, 175.0, 100.0] })).unwrap();
    let h = Handle::parse_hex(res["handle"].as_str().unwrap()).unwrap();
    let EntityKind::LwPolyline(pl) = &s.doc().unwrap().entity(h).unwrap().kind else {
        panic!("expected LwPolyline");
    };
    assert!((pl.elevation - 100.0).abs() < 1e-9);
}

#[test]
fn json_rectang_respects_explicit_zero_elevation() {
    let mut s = Session::new();
    let res = s.execute("rectang", &json!({ "p1": [470.0, 125.0, 100.0], "p2": [520.0, 175.0, 100.0], "elevation": 0.0 })).unwrap();
    let h = Handle::parse_hex(res["handle"].as_str().unwrap()).unwrap();
    let EntityKind::LwPolyline(pl) = &s.doc().unwrap().entity(h).unwrap().kind else {
        panic!("expected LwPolyline");
    };
    assert!((pl.elevation - 0.0).abs() < 1e-9);
}

#[test]
fn json_rectang_2d_defaults_to_zero_and_negative_z_works() {
    let mut s = Session::new();
    s.execute("rectang", &json!({ "p1": [0.0, 0.0], "p2": [10.0, 10.0] })).unwrap();
    assert!((last_lwpoly(&s).elevation - 0.0).abs() < 1e-9);

    s.execute("rectang", &json!({ "p1": [0.0, 0.0, -25.0], "p2": [10.0, 10.0, -25.0] })).unwrap();
    assert!((last_lwpoly(&s).elevation - (-25.0)).abs() < 1e-9);
}

#[test]
fn json_rectang_different_p2_z_stays_planar_at_p1_z() {
    let mut s = Session::new();
    s.execute("rectang", &json!({ "p1": [0.0, 0.0, 50.0], "p2": [10.0, 10.0, 120.0] })).unwrap();
    assert!((last_lwpoly(&s).elevation - 50.0).abs() < 1e-9);
}

#[test]
fn interactive_rectang_point3_preserves_elevation_in_preview_and_commit() {
    let mut s = Session::new();
    s.start("rectang").unwrap();
    s.input(Input::Point3(Vec3::new(400.0, 125.0, 100.0))).unwrap();

    let preview = s.preview(Vec2::new(450.0, 175.0));
    assert_eq!(preview.len(), 1);
    let EntityKind::LwPolyline(prev_pl) = &preview[0].kind else {
        panic!("expected LwPolyline preview");
    };
    assert!((prev_pl.elevation - 100.0).abs() < 1e-9);

    s.input(Input::Point3(Vec3::new(450.0, 175.0, 200.0))).unwrap();
    assert!((last_lwpoly(&s).elevation - 100.0).abs() < 1e-9);
}

#[test]
fn interactive_rectang_explicit_elevation_zero_overrides_point3_z() {
    let mut s = Session::new();
    s.cmdline("rectang Elevation 0").unwrap();
    s.input(Input::Point3(Vec3::new(0.0, 0.0, 100.0))).unwrap();
    s.input(Input::Point3(Vec3::new(10.0, 10.0, 100.0))).unwrap();
    assert!((last_lwpoly(&s).elevation - 0.0).abs() < 1e-9);
}

#[test]
fn interactive_rectang_variants_preserve_elevation() {
    // Center + Fillet + Chamfer + Rotation + Dimensions
    let mut s = Session::new();
    s.cmdline("rectang Fillet 1 CEnter").unwrap();
    s.input(Input::Point3(Vec3::new(10.0, 10.0, 42.0))).unwrap();
    s.cmdline("Dimensions 20 10").unwrap();
    s.input(Input::Point(Vec2::new(25.0, 20.0))).unwrap();
    assert!((last_lwpoly(&s).elevation - 42.0).abs() < 1e-9);

    // Area
    s.cmdline("rectang Chamfer 1 1").unwrap();
    s.input(Input::Point3(Vec3::new(0.0, 0.0, -15.0))).unwrap();
    s.cmdline("Area 50 Length 10").unwrap();
    assert!((last_lwpoly(&s).elevation - (-15.0)).abs() < 1e-9);

    // Rotation
    s.start("rectang").unwrap();
    s.input(Input::Point3(Vec3::new(0.0, 0.0, 33.0))).unwrap();
    s.cmdline("Rotation 30").unwrap();
    s.input(Input::Point(Vec2::new(10.0, 10.0))).unwrap();
    assert!((last_lwpoly(&s).elevation - 33.0).abs() < 1e-9);
}

#[test]
fn displaced_and_rotated_ucs_rectang_preserves_local_z() {
    let mut s = Session::new();
    // Displace UCS origin to (10, 20, 30) and rotate 45 deg around Z
    let a = std::f64::consts::FRAC_PI_4;
    let x_axis = Vec3::new(a.cos(), a.sin(), 0.0);
    let y_axis = Vec3::new(-a.sin(), a.cos(), 0.0);
    s.set_ucs(cadcraft_geom::UcsFrame::new(Vec3::new(10.0, 20.0, 30.0), x_axis, y_axis, Vec3::Z)).unwrap();

    s.execute("rectang", &json!({ "p1": [0.0, 0.0, 15.0], "p2": [10.0, 5.0, 15.0] })).unwrap();
    // Since UCS Z is still +Z, OCS elevation equals 30 + 15 = 45.
    assert!((last_lwpoly(&s).elevation - 45.0).abs() < 1e-9);
}

#[test]
fn interactive_rectang_rotation_subprompts_set_base3_when_elevated() {
    let mut s = Session::new();
    s.start("rectang").unwrap();
    s.input(Input::Point3(Vec3::new(10.0, 20.0, 50.0))).unwrap();
    s.cmdline("Rotation").unwrap();
    let pr = s.current_prompt().expect("rotation prompt");
    assert_eq!(pr.base3, Some(Vec3::new(10.0, 20.0, 50.0)));

    s.cmdline("Pick").unwrap();
    s.input(Input::Point3(Vec3::new(15.0, 20.0, 50.0))).unwrap();
    let pr2 = s.current_prompt().expect("rotpick2 prompt");
    assert_eq!(pr2.base3, Some(Vec3::new(15.0, 20.0, 50.0)));
}

#[test]
fn line_and_3dpoly_preserve_3d_coordinates_without_regression() {
    let mut s = Session::new();
    s.execute("line", &json!({ "points": [[0.0, 0.0, 0.0], [0.0, 0.0, 100.0]] })).unwrap();
    let ent = s.doc().unwrap().model.iter().last().unwrap();
    let EntityKind::Line(l) = &ent.kind else { panic!("expected Line") };
    assert!((l.b - Vec3::new(0.0, 0.0, 100.0)).len() < 1e-9);

    s.execute("3dpoly", &json!({ "points": [[0.0, 0.0, 10.0], [10.0, 0.0, 20.0], [10.0, 10.0, 30.0]] })).unwrap();
    let ent2 = s.doc().unwrap().model.iter().last().unwrap();
    let EntityKind::Polyline3d(p3) = &ent2.kind else { panic!("expected Polyline3d") };
    assert_eq!(p3.points.len(), 3);
    assert!((p3.points[2] - Vec3::new(10.0, 10.0, 30.0)).len() < 1e-9);
}
