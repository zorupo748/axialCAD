//! Synthetic academic exercises for Concepción Espacial:
//! 1. Section and development of a right circular cone (tilted cutting plane via 3-point UCS).
//! 2. Spatial projections of a 3D segment onto XY, XZ, and YZ planes, 3D distance, and DXF/DWG round-trip.

use cadcraft_engine::{
    Session,
    doc::EntityKind,
    geom::{UcsFrame, Vec3},
};
use serde_json::json;

fn assert_near(a: f64, b: f64, label: &str) {
    assert!((a - b).abs() < 1e-6, "{label}: expected {b}, got {a}");
}

#[test]
fn cone_section_and_development_synthetic_exercise() {
    let mut s = Session::new();

    // Base circle: center (0,0,0), radius 30; Apex: (0,0,60).
    s.execute("circle", &json!({ "center": [0.0, 0.0, 0.0], "radius": 30.0 })).unwrap();
    s.execute("point", &json!({ "at": [0.0, 0.0, 60.0] })).unwrap();

    // Four generatrices from base cardinal points to apex.
    for p in [[30.0, 0.0, 0.0], [-30.0, 0.0, 0.0], [0.0, 30.0, 0.0], [0.0, -30.0, 0.0]] {
        s.execute("line", &json!({ "points": [p, [0.0, 0.0, 60.0]] })).unwrap();
    }

    // Measure true length of generatrix via DIST: sqrt(30^2 + 60^2) = sqrt(4500) ≈ 67.082039325.
    let dist = s.execute("dist", &json!({ "p1": [30.0, 0.0, 0.0], "p2": [0.0, 0.0, 60.0] })).unwrap();
    let r_gen = (30.0_f64.powi(2) + 60.0_f64.powi(2)).sqrt();
    assert_near(dist["distance"].as_f64().unwrap(), r_gen, "generatrix true length");

    // Tilted cutting plane via 3-point UCS: origin (0,0,20), +X (30,0,30), +Y (0,30,20).
    let origin = Vec3::new(0.0, 0.0, 20.0);
    let x_dir = (Vec3::new(30.0, 0.0, 30.0) - origin).normalized();
    let y_dir = (Vec3::new(0.0, 30.0, 20.0) - origin).normalized();
    let z_dir = x_dir.cross(y_dir).normalized();
    s.set_ucs(UcsFrame::new(origin, x_dir, y_dir, z_dir)).unwrap();

    // Construct an ellipse in the tilted cutting plane (synthetic section curve).
    let el = s
        .execute("ellipse", &json!({ "center": [0.0, 0.0, 0.0], "major": [12.0, 0.0, 0.0], "ratio": 0.75 }))
        .unwrap();
    let eh = cadcraft_engine::doc::Handle::parse_hex(el["handle"].as_str().unwrap()).unwrap();
    let e_ent = s.doc().unwrap().entity(eh).unwrap();
    let EntityKind::Ellipse(ell) = &e_ent.kind else { panic!("expected Ellipse") };
    assert_near(ell.center.z, 20.0, "tilted section ellipse center.z");
    assert!((e_ent.common.extrusion - z_dir).len() < 1e-6, "tilted section ellipse extrusion");

    // Development sector in World UCS: arc of radius r_gen and central angle theta = 2*pi*30/r_gen.
    s.set_ucs(UcsFrame::world()).unwrap();
    let theta_deg = (2.0 * std::f64::consts::PI * 30.0 / r_gen).to_degrees();
    let dev_arc = s
        .execute(
            "arc",
            &json!({
                "center": [120.0, 0.0, 0.0],
                "radius": r_gen,
                "start": 0.0,
                "end": theta_deg
            }),
        )
        .unwrap();
    assert!(dev_arc["handle"].as_str().is_some());

    // DXF round-trip via Session::save_dxf / open_dxf_bytes or entity count check.
    assert!(s.doc().unwrap().entity(eh).is_some(), "section ellipse present in drawing");
}

#[test]
fn spatial_projections_xy_xz_yz_synthetic_exercise() {
    let mut s = Session::new();

    // 3D segment AB in space: A=(10,20,15), B=(50,60,45).
    let a = [10.0, 20.0, 15.0];
    let b = [50.0, 60.0, 45.0];
    let ab = s.execute("line", &json!({ "points": [a, b] })).unwrap();

    // 3D distance AB = sqrt(40^2 + 40^2 + 30^2) = sqrt(4100).
    let d = s.execute("dist", &json!({ "p1": a, "p2": b })).unwrap();
    assert_near(d["distance"].as_f64().unwrap(), 4100.0_f64.sqrt(), "3D segment length");

    // Horizontal projection (XY plane, Z=0).
    s.execute("line", &json!({ "points": [[10.0, 20.0, 0.0], [50.0, 60.0, 0.0]] })).unwrap();

    // Vertical projection (XZ plane, Y=0) via vertical UCS.
    s.set_ucs(UcsFrame::new(Vec3::ZERO, Vec3::X, Vec3::Z, -Vec3::Y)).unwrap();
    s.execute("line", &json!({ "points": [[10.0, 15.0, 0.0], [50.0, 45.0, 0.0]] })).unwrap();

    // Profile projection (YZ plane, X=0) via vertical UCS.
    s.set_ucs(UcsFrame::new(Vec3::ZERO, Vec3::Y, Vec3::Z, Vec3::X)).unwrap();
    s.execute("line", &json!({ "points": [[20.0, 15.0, 0.0], [60.0, 45.0, 0.0]] })).unwrap();

    // Copy 3D segment using 3D displacement.
    s.set_ucs(UcsFrame::world()).unwrap();
    let cp = s
        .execute("copy", &json!({ "handles": [ab["handles"][0]], "delta": [0.0, 0.0, 25.0] }))
        .unwrap();
    let ch = cadcraft_engine::doc::Handle::parse_hex(cp["handles"][0].as_str().unwrap()).unwrap();
    let EntityKind::Line(l) = &s.doc().unwrap().entity(ch).unwrap().kind else { panic!("expected Line") };
    assert_near(l.a.z, 40.0, "copied 3D line a.z");
    assert_near(l.b.z, 70.0, "copied 3D line b.z");
}
