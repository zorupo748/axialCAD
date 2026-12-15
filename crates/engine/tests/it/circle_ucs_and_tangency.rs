use cadcraft_doc::{EntityKind, Handle};
use cadcraft_engine::{Input, Session};
use cadcraft_geom::{UcsFrame, Vec2, Vec3};
use serde_json::json;

fn tilted_ucs() -> UcsFrame {
    // Origin at (10, 20, 30), X along +Y, Y along +Z, Z along +X (right-handed).
    UcsFrame { origin: Vec3::new(10.0, 20.0, 30.0), x_axis: Vec3::Y, y_axis: Vec3::Z, z_axis: Vec3::X }
}

fn handle_of(v: &serde_json::Value) -> Handle {
    Handle::parse_hex(v["handle"].as_str().expect("handle hex")).expect("valid handle")
}

#[test]
fn run_circle_2p_and_3p_respect_ucs_without_double_transform() {
    let mut s = Session::new();
    let ucs = tilted_ucs();
    s.set_ucs(ucs).unwrap();

    // 2P in UCS: (0,0) to (10,0) -> center (5,0) in UCS -> (10, 25, 30) in WCS, radius 5.
    let res = s.execute("circle", &json!({ "p1": [0.0, 0.0], "p2": [10.0, 0.0] })).expect("circle 2p");
    let e2 = s.doc().unwrap().entity(handle_of(&res)).unwrap();
    assert!(e2.common.extrusion.near(ucs.z_axis, 1e-9));
    let EntityKind::Circle(ref c2) = e2.kind else {
        panic!("expected Circle");
    };
    assert!(c2.center.near(ucs.to_world2(Vec2::new(5.0, 0.0)), 1e-9));
    assert!((c2.radius - 5.0).abs() < 1e-9);

    // 3P in UCS: (0,0), (6,0), (0,8) -> center (3,4) in UCS -> (10, 23, 34) in WCS, radius 5.
    let res3 = s.execute("circle", &json!({ "p1": [0.0, 0.0], "p2": [6.0, 0.0], "p3": [0.0, 8.0] })).expect("circle 3p");
    let e3 = s.doc().unwrap().entity(handle_of(&res3)).unwrap();
    assert!(e3.common.extrusion.near(ucs.z_axis, 1e-9));
    let EntityKind::Circle(ref c3) = e3.kind else {
        panic!("expected Circle");
    };
    assert!(c3.center.near(ucs.to_world2(Vec2::new(3.0, 4.0)), 1e-9));
    assert!((c3.radius - 5.0).abs() < 1e-9);
}

#[test]
fn run_circle_variants_preserve_ucs_orientation_and_elevation() {
    let mut s = Session::new();
    let ucs = tilted_ucs();
    s.set_ucs(ucs).unwrap();

    let res = s.execute("circle.2p", &json!({ "p1": [0.0, 3.0], "p2": [4.0, 3.0] })).expect("circle.2p");
    let e = s.doc().unwrap().entity(handle_of(&res)).unwrap();
    assert!(e.common.extrusion.near(ucs.z_axis, 1e-9));
    let EntityKind::Circle(ref c) = e.kind else {
        panic!("expected Circle");
    };
    assert!(c.center.near(ucs.to_world2(Vec2::new(2.0, 3.0)), 1e-9));
    assert!((c.radius - 2.0).abs() < 1e-9);
}

#[test]
fn interactive_circle_2p_3p_and_collinear_recovery_in_ucs() {
    let mut s = Session::new();
    let ucs = tilted_ucs();
    s.set_ucs(ucs).unwrap();

    // 3P interactive with collinearity recovery
    s.start("circle").expect("start circle");
    s.input(Input::Keyword("3P".into())).unwrap();
    s.input(Input::Point(Vec2::new(0.0, 0.0))).unwrap();
    s.input(Input::Point(Vec2::new(4.0, 0.0))).unwrap();

    // Preview should be in WCS, not mixing WCS and UCS.
    let prev = s.preview(Vec2::new(0.0, 3.0));
    assert_eq!(prev.len(), 1);
    let EntityKind::Circle(ref pc) = prev[0].kind else {
        panic!("expected preview Circle");
    };
    assert!(pc.center.near(ucs.to_world2(Vec2::new(2.0, 1.5)), 1e-9));
    assert!((pc.radius - 2.5).abs() < 1e-9);

    // Collinear 3rd point does not cancel or stall; valid 3rd point succeeds.
    let _ = s.input(Input::Point(Vec2::new(8.0, 0.0)));
    assert!(s.is_command_active());
    s.input(Input::Point(Vec2::new(0.0, 3.0))).unwrap();
    assert!(!s.is_command_active());

    s.execute("ai_selall", &json!({})).unwrap();
    let h = *s.selection().last().unwrap();
    let last = s.doc().unwrap().entity(h).unwrap();
    assert!(last.common.extrusion.near(ucs.z_axis, 1e-9));
    let EntityKind::Circle(ref c) = last.kind else {
        panic!("expected Circle");
    };
    assert!(c.center.near(ucs.to_world2(Vec2::new(2.0, 1.5)), 1e-9));
    assert!((c.radius - 2.5).abs() < 1e-9);
}

#[test]
fn ttr_and_ttt_preserve_ucs_orientation_and_elevation() {
    let mut s = Session::new();
    let ucs = tilted_ucs();
    s.set_ucs(ucs).unwrap();

    let l1 = s.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).unwrap();
    let l2 = s.execute("line", &json!({ "points": [[0.0, 0.0], [0.0, 10.0]] })).unwrap();
    let l3 = s.execute("line", &json!({ "points": [[4.0, 0.0], [4.0, 10.0]] })).unwrap();

    let l1_h = Handle::parse_hex(l1["handles"][0].as_str().unwrap()).unwrap();
    let l2_h = Handle::parse_hex(l2["handles"][0].as_str().unwrap()).unwrap();
    let l3_h = Handle::parse_hex(l3["handles"][0].as_str().unwrap()).unwrap();

    let ttr = s
        .execute(
            "circle.ttr",
            &json!({
                "h1": l1_h.0, "p1": [2.0, 0.0],
                "h2": l2_h.0, "p2": [0.0, 2.0],
                "radius": 2.0
            }),
        )
        .expect("circle.ttr");
    let ettr = s.doc().unwrap().entity(handle_of(&ttr)).unwrap();
    assert!(ettr.common.extrusion.near(ucs.z_axis, 1e-9));
    let EntityKind::Circle(ref cttr) = ettr.kind else {
        panic!("expected Circle");
    };
    assert!(cttr.center.near(ucs.to_world2(Vec2::new(2.0, 2.0)), 1e-9));
    assert!((cttr.radius - 2.0).abs() < 1e-9);

    let ttt = s
        .execute(
            "circle.ttt",
            &json!({
                "h1": l1_h.0, "p1": [2.0, 0.0],
                "h2": l2_h.0, "p2": [0.0, 2.0],
                "h3": l3_h.0, "p3": [4.0, 2.0]
            }),
        )
        .expect("circle.ttt");
    let ettt = s.doc().unwrap().entity(handle_of(&ttt)).unwrap();
    assert!(ettt.common.extrusion.near(ucs.z_axis, 1e-9));
    let EntityKind::Circle(ref cttt) = ettt.kind else {
        panic!("expected Circle");
    };
    assert!(cttt.center.near(ucs.to_world2(Vec2::new(2.0, 2.0)), 1e-9));
    assert!((cttt.radius - 2.0).abs() < 1e-9);
}

#[test]
fn circle_variants_preserve_z_and_reject_negative_diameter() {
    let mut s = Session::new();

    // A: circle.cd preserves Z
    let res = s.execute("circle.cd", &json!({ "center": [10.0, 20.0, 30.0], "diameter": 12.0 })).expect("circle.cd");
    let e = s.doc().unwrap().entity(handle_of(&res)).unwrap();
    let EntityKind::Circle(ref c) = e.kind else {
        panic!("expected Circle");
    };
    assert!(c.center.near(Vec3::new(10.0, 20.0, 30.0), 1e-9));
    assert!((c.radius - 6.0).abs() < 1e-9);

    // B: circle.cd rejects negative diameter
    assert!(s.execute("circle.cd", &json!({ "center": [0.0, 0.0, 0.0], "diameter": -20.0 })).is_err());
    assert!(s.execute("circle.cd", &json!({ "center": [0.0, 0.0, 0.0], "diameter": 0.0 })).is_err());
}

#[test]
fn circle_2p_rejects_non_coplanar_3d_points() {
    let mut s = Session::new();
    let err = s.execute("circle", &json!({ "p1": [260.0, 60.0, 30.0], "p2": [280.0, 60.0, 40.0] }));
    assert!(err.is_err(), "2P with distinct Z in active UCS should be rejected");
}

#[test]
fn circle_3p_with_distinct_z_computes_true_3d_circle() {
    let mut s = Session::new();
    let p1 = Vec3::new(300.0, 100.0, 20.0);
    let p2 = Vec3::new(310.0, 100.0, 30.0);
    let p3 = Vec3::new(300.0, 110.0, 40.0);

    let res =
        s.execute("circle.3p", &json!({ "p1": [300.0, 100.0, 20.0], "p2": [310.0, 100.0, 30.0], "p3": [300.0, 110.0, 40.0] })).expect("circle.3p 3D");
    let e = s.doc().unwrap().entity(handle_of(&res)).unwrap();
    let EntityKind::Circle(ref c) = e.kind else {
        panic!("expected Circle");
    };

    // Circle must pass through all 3 3D points
    assert!((c.center.dist(p1) - c.radius).abs() < 1e-9);
    assert!((c.center.dist(p2) - c.radius).abs() < 1e-9);
    assert!((c.center.dist(p3) - c.radius).abs() < 1e-9);

    // Normal must be perpendicular to the plane of the 3 points
    assert!((p2 - p1).dot(e.common.extrusion).abs() < 1e-9);
    assert!((p3 - p1).dot(e.common.extrusion).abs() < 1e-9);
    assert!((c.center - p1).dot(e.common.extrusion).abs() < 1e-9);
}

#[test]
fn point_2d_respects_custom_ucs() {
    let mut s = Session::new();
    let ucs = tilted_ucs();
    s.set_ucs(ucs).unwrap();

    let res = s.execute("point", &json!({ "at": [5.0, 7.0] })).expect("point 2d");
    let h = Handle::parse_hex(res["handles"][0].as_str().unwrap()).unwrap();
    let e = s.doc().unwrap().entity(h).unwrap();
    let EntityKind::Point(ref pt) = e.kind else {
        panic!("expected Point");
    };
    assert!(pt.p.near(ucs.to_world2(Vec2::new(5.0, 7.0)), 1e-9));
}
