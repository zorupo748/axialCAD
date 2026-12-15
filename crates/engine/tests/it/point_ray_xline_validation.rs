use cadcraft_doc::{EntityKind, RayLine, Space};
use cadcraft_engine::{
    Session,
    snap::{self, mode},
};
use cadcraft_geom::{UcsFrame, Vec2, Vec3};
use serde_json::json;

fn approx_v3(a: Vec3, b: Vec3) -> bool {
    (a - b).len() < 1e-6
}

fn rotated_elevated_ucs() -> UcsFrame {
    let origin = Vec3::new(10.0, -20.0, 30.0);
    let x_axis = Vec3::new(1.0, 1.0, 0.0).normalized();
    let y_axis = Vec3::new(-1.0, 1.0, 1.0).normalized();
    let z_axis = x_axis.cross(y_axis).normalized();
    UcsFrame::new(origin, x_axis, y_axis, z_axis)
}

fn entities_of_doc(doc: &cadcraft_doc::Drawing) -> Vec<EntityKind> {
    doc.model.iter().map(|e| e.kind.clone()).collect()
}

fn entities_of(s: &Session) -> Vec<EntityKind> {
    entities_of_doc(s.doc().unwrap())
}

#[test]
fn point_positive_negative_xyz_and_multiple() {
    let mut s = Session::new();
    s.execute("point", &json!({ "at": [1.5, -2.5, 3.25] })).unwrap();
    s.execute("point", &json!({ "points": [[-4.0, 5.0, -6.5], [0.0, 0.0, 0.0]] })).unwrap();

    let ents = entities_of(&s);
    assert_eq!(ents.len(), 3);
    assert!(matches!(&ents[0], EntityKind::Point(p) if approx_v3(p.p, Vec3::new(1.5, -2.5, 3.25))));
    assert!(matches!(&ents[1], EntityKind::Point(p) if approx_v3(p.p, Vec3::new(-4.0, 5.0, -6.5))));
    assert!(matches!(&ents[2], EntityKind::Point(p) if approx_v3(p.p, Vec3::ZERO)));
}

#[test]
fn ray_and_xline_vertical_inclined_and_degenerate() {
    let mut s = Session::new();

    // Vertical & inclined RAY
    s.execute("ray", &json!({ "base": [1.0, -2.0, 5.0], "through": [1.0, -2.0, -5.0] })).unwrap();
    s.execute("ray", &json!({ "base": [0.0, 0.0, 0.0], "through": [1.0, 2.0, 2.0] })).unwrap();
    // Degenerate RAY
    assert!(s.execute("ray", &json!({ "base": [1.0, 2.0, 3.0], "through": [1.0, 2.0, 3.0] })).is_err());

    // Vertical & inclined XLINE
    s.execute("xline", &json!({ "base": [-1.0, 2.0, 3.0], "through": [-1.0, 2.0, 10.0] })).unwrap();
    s.execute("xline", &json!({ "base": [0.0, 0.0, 1.0], "through": [3.0, 0.0, 5.0] })).unwrap();
    // Degenerate XLINE
    assert!(s.execute("xline", &json!({ "base": [1.0, 2.0, 3.0], "through": [1.0, 2.0, 3.0] })).is_err());

    let ents = entities_of(&s);
    assert_eq!(ents.len(), 4);
    assert!(
        matches!(&ents[0], EntityKind::Ray(RayLine { base, dir }) if approx_v3(*base, Vec3::new(1.0, -2.0, 5.0)) && approx_v3(*dir, Vec3::new(0.0, 0.0, -1.0)))
    );
    assert!(matches!(&ents[1], EntityKind::Ray(RayLine { dir, .. }) if approx_v3(*dir, Vec3::new(1.0, 2.0, 2.0).normalized())));
    assert!(matches!(&ents[2], EntityKind::XLine(RayLine { dir, .. }) if approx_v3(*dir, Vec3::Z)));
    assert!(matches!(&ents[3], EntityKind::XLine(RayLine { dir, .. }) if approx_v3(*dir, Vec3::new(0.6, 0.0, 0.8))));
}

#[test]
fn xline_variants_hor_ver_ang_bisect_offset() {
    let mut s = Session::new();
    s.execute("xline", &json!({ "base": [1.0, 2.0, 3.0], "hor": true })).unwrap();
    s.execute("xline", &json!({ "base": [1.0, 2.0, 3.0], "ver": true })).unwrap();
    s.execute("xline", &json!({ "base": [1.0, 2.0, 3.0], "angle": 45.0 })).unwrap();
    s.execute("xline", &json!({ "vertex": [0.0, 0.0], "start": [1.0, 0.0], "end": [0.0, 1.0] })).unwrap();
    // Degenerate bisect
    assert!(s.execute("xline", &json!({ "vertex": [0.0, 0.0], "start": [0.0, 0.0], "end": [1.0, 0.0] })).is_err());

    let l = s.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).unwrap()["handles"][0].as_str().unwrap().to_string();
    s.execute("xline", &json!({ "handle": l, "distance": 3.0, "side": [5.0, 2.0] })).unwrap();
    s.execute("xline", &json!({ "handle": l, "through": [4.0, -5.0] })).unwrap();

    let ents = entities_of(&s);
    assert_eq!(ents.len(), 7); // 6 xlines + 1 line
}

#[test]
fn arbitrary_ucs_interactive_and_absolute_relative_input() {
    let mut s = Session::new();
    let ucs = rotated_elevated_ucs();
    s.set_ucs(ucs).unwrap();

    // Interactive POINT with absolute 3D in UCS
    s.start("point.multiple").unwrap();
    s.cmdline("1,2,3").unwrap();
    s.cmdline("3,2,3").unwrap();
    s.cmdline("").unwrap();

    // Interactive RAY in UCS
    s.start("ray").unwrap();
    s.cmdline("0,0").unwrap();
    s.cmdline("0,0,5").unwrap();
    s.cmdline("").unwrap();

    // Interactive XLINE in UCS
    s.start("xline").unwrap();
    s.cmdline("1,1").unwrap();
    s.cmdline("4,5,0").unwrap();
    s.cmdline("").unwrap();

    let ents = entities_of(&s);
    assert_eq!(ents.len(), 4);

    let p0 = ucs.to_world(Vec3::new(1.0, 2.0, 3.0));
    let p1 = ucs.to_world(Vec3::new(3.0, 2.0, 3.0));
    assert!(matches!(&ents[0], EntityKind::Point(p) if approx_v3(p.p, p0)));
    match &ents[1] {
        EntityKind::Point(p) => assert!(approx_v3(p.p, p1), "got {:?}, expected {:?}", p.p, p1),
        other => panic!("expected Point, got {other:?}"),
    }

    let r_base = ucs.to_world(Vec3::ZERO);
    let r_through = ucs.to_world(Vec3::new(0.0, 0.0, 5.0));
    assert!(matches!(&ents[2], EntityKind::Ray(r) if approx_v3(r.base, r_base) && approx_v3(r.dir, (r_through - r_base).normalized())));

    let x_base = ucs.to_world(Vec3::new(1.0, 1.0, 0.0));
    let x_through = ucs.to_world(Vec3::new(4.0, 5.0, 0.0));
    assert!(matches!(&ents[3], EntityKind::XLine(x) if approx_v3(x.base, x_base) && approx_v3(x.dir, (x_through - x_base).normalized())));
}

#[test]
fn preview_matches_commit_for_ray_and_xline() {
    let mut s = Session::new();
    let ucs = rotated_elevated_ucs();
    s.set_ucs(ucs).unwrap();

    // RAY preview vs commit
    s.start("ray").unwrap();
    s.cmdline("0,0").unwrap();
    let prev_ray = s.preview(Vec2::new(3.0, 4.0));
    assert_eq!(prev_ray.len(), 1);
    s.cmdline("3,4").unwrap();
    s.cmdline("").unwrap();

    // XLINE preview vs commit
    s.start("xline").unwrap();
    s.cmdline("1,2").unwrap();
    let prev_xl = s.preview(Vec2::new(5.0, 2.0));
    assert_eq!(prev_xl.len(), 1);
    s.cmdline("5,2").unwrap();
    s.cmdline("").unwrap();

    let ents = entities_of(&s);
    assert_eq!(ents.len(), 2);
    match (&prev_ray[0].kind, &ents[0]) {
        (EntityKind::Ray(a), EntityKind::Ray(b)) => {
            assert!(approx_v3(a.base, b.base) && approx_v3(a.dir, b.dir));
        }
        _ => panic!("expected Ray"),
    }
    match (&prev_xl[0].kind, &ents[1]) {
        (EntityKind::XLine(a), EntityKind::XLine(b)) => {
            assert!(approx_v3(a.base, b.base) && approx_v3(a.dir, b.dir));
        }
        _ => panic!("expected XLine"),
    }
}

#[test]
fn spatial_osnap_on_point_ray_xline() {
    let mut s = Session::new();
    s.execute("point", &json!({ "at": [2.0, 3.0, 4.0] })).unwrap();
    s.execute("ray", &json!({ "base": [0.0, 0.0, 5.0], "through": [1.0, 0.0, 5.0] })).unwrap();
    s.execute("xline", &json!({ "base": [0.0, 4.0, -2.0], "through": [0.0, 4.0, 8.0] })).unwrap();

    let doc = s.doc().unwrap();
    let modes = mode::NOD | mode::END | mode::NEA;

    let hit_pt = snap::osnap(doc, &Space::Model, Vec2::new(2.05, 3.05), 1.0, modes, None, false).unwrap();
    assert!((hit_pt.point - Vec2::new(2.0, 3.0)).len() < 1e-6);

    let hit_ray = snap::osnap(doc, &Space::Model, Vec2::new(0.05, 0.05), 1.0, modes, None, false).unwrap();
    assert!((hit_ray.point - Vec2::new(0.0, 0.0)).len() < 1e-6);

    let hit_xl = snap::osnap(doc, &Space::Model, Vec2::new(0.05, 4.05), 1.0, modes, None, false).unwrap();
    assert!((hit_xl.point - Vec2::new(0.0, 4.0)).len() < 1e-6);
}

#[test]
fn undo_redo_and_interactive_vs_json_equivalence() {
    let mut s_json = Session::new();
    s_json.execute("point", &json!({ "at": [1.0, 2.0, 3.0] })).unwrap();
    s_json.execute("ray", &json!({ "base": [0.0, 0.0, 1.0], "through": [1.0, 0.0, 1.0] })).unwrap();
    s_json.execute("xline", &json!({ "base": [0.0, 1.0, 0.0], "through": [0.0, 1.0, 2.0] })).unwrap();

    let mut s_int = Session::new();
    s_int.start("point").unwrap();
    s_int.cmdline("1,2,3").unwrap();
    s_int.start("ray").unwrap();
    s_int.cmdline("0,0,1").unwrap();
    s_int.cmdline("1,0,1").unwrap();
    s_int.cmdline("").unwrap();
    s_int.start("xline").unwrap();
    s_int.cmdline("0,1,0").unwrap();
    s_int.cmdline("0,1,2").unwrap();
    s_int.cmdline("").unwrap();

    assert_eq!(entities_of(&s_json).len(), 3);
    assert_eq!(entities_of(&s_int).len(), 3);
    for (a, b) in entities_of(&s_json).iter().zip(entities_of(&s_int).iter()) {
        match (a, b) {
            (EntityKind::Point(pa), EntityKind::Point(pb)) => assert!(approx_v3(pa.p, pb.p)),
            (EntityKind::Ray(ra), EntityKind::Ray(rb)) => {
                assert!(approx_v3(ra.base, rb.base) && approx_v3(ra.dir, rb.dir));
            }
            (EntityKind::XLine(xa), EntityKind::XLine(xb)) => {
                assert!(approx_v3(xa.base, xb.base) && approx_v3(xa.dir, xb.dir));
            }
            _ => panic!("mismatched entity kinds"),
        }
    }

    // Undo / Redo
    s_int.execute("undo", &json!({})).unwrap();
    assert_eq!(entities_of(&s_int).len(), 2);
    s_int.execute("redo", &json!({})).unwrap();
    assert_eq!(entities_of(&s_int).len(), 3);
}

#[test]
fn dxf_and_dwg_round_trip_point_ray_xline() {
    let mut s = Session::new();
    s.execute("point", &json!({ "at": [-1.5, 2.5, -3.5] })).unwrap();
    s.execute("ray", &json!({ "base": [1.0, -2.0, 3.0], "through": [1.0, -2.0, 9.0] })).unwrap();
    s.execute("xline", &json!({ "base": [4.0, 5.0, -6.0], "through": [7.0, 5.0, -2.0] })).unwrap();

    let doc = s.doc().unwrap();

    // DXF round-trip
    let dxf_bytes = cadcraft_io::write(doc, "model.dxf").unwrap();
    let dxf_doc = cadcraft_io::read(&dxf_bytes, "model.dxf").unwrap();
    let dxf_ents = entities_of_doc(&dxf_doc);
    assert_eq!(dxf_ents.len(), 3);
    assert!(matches!(&dxf_ents[0], EntityKind::Point(p) if approx_v3(p.p, Vec3::new(-1.5, 2.5, -3.5))));
    assert!(matches!(&dxf_ents[1], EntityKind::Ray(r) if approx_v3(r.base, Vec3::new(1.0, -2.0, 3.0)) && approx_v3(r.dir, Vec3::Z)));
    assert!(
        matches!(&dxf_ents[2], EntityKind::XLine(x) if approx_v3(x.base, Vec3::new(4.0, 5.0, -6.0)) && approx_v3(x.dir, Vec3::new(0.6, 0.0, 0.8)))
    );

    // DWG round-trip
    let dwg_bytes = cadcraft_io::write(doc, "model.dwg").unwrap();
    let dwg_doc = cadcraft_io::read(&dwg_bytes, "model.dwg").unwrap();
    let dwg_ents = entities_of_doc(&dwg_doc);
    assert_eq!(dwg_ents.len(), 3);
    assert!(matches!(&dwg_ents[0], EntityKind::Point(p) if approx_v3(p.p, Vec3::new(-1.5, 2.5, -3.5))));
    assert!(matches!(&dwg_ents[1], EntityKind::Ray(r) if approx_v3(r.base, Vec3::new(1.0, -2.0, 3.0)) && approx_v3(r.dir, Vec3::Z)));
    assert!(
        matches!(&dwg_ents[2], EntityKind::XLine(x) if approx_v3(x.base, Vec3::new(4.0, 5.0, -6.0)) && approx_v3(x.dir, Vec3::new(0.6, 0.0, 0.8)))
    );
}
