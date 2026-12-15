use cadcraft_doc::EntityKind;
use cadcraft_engine::{Input, Session};
use cadcraft_geom::Vec3;
use serde_json::json;

fn only_arc(s: &Session) -> (cadcraft_doc::Arc, Vec3) {
    let d = s.doc().unwrap();
    let es: Vec<_> = d.model.iter().collect();
    assert_eq!(es.len(), 1, "expected 1 entity, got {}", es.len());
    match &es[0].kind {
        EntityKind::Arc(a) => (a.clone(), es[0].common.extrusion),
        other => panic!("expected EntityKind::Arc, got {other:?}"),
    }
}

fn assert_vec3_near(a: Vec3, b: Vec3, tol: f64) {
    assert!(a.dist(b) <= tol, "expected {a:?} near {b:?} (dist = {})", a.dist(b));
}

#[test]
fn arc_elevated_xy_and_non_coplanar_rejected() {
    let mut s = Session::new();
    s.execute("arc", &json!({"start": [5, 0, 7], "center": [0, 0, 7], "end": [0, 5, 7]})).unwrap();
    let (a, ext) = only_arc(&s);
    assert_vec3_near(a.center, Vec3::new(0.0, 0.0, 7.0), 1e-9);
    assert!((a.radius - 5.0).abs() < 1e-9);
    assert_vec3_near(ext, Vec3::Z, 1e-9);
    let pts = a.sample_points_3d(ext, 16);
    assert_vec3_near(pts[0], Vec3::new(5.0, 0.0, 7.0), 1e-9);
    assert_vec3_near(*pts.last().unwrap(), Vec3::new(0.0, 5.0, 7.0), 1e-9);

    // Non-coplanar start/center/end must be rejected, not silently projected to 2D.
    let err = s.execute("arc", &json!({"start": [5, 0, 7], "center": [0, 0, 7], "end": [0, 5, 9]})).unwrap_err();
    assert!(err.to_string().contains("coplanar"));
}

#[test]
fn arc_xz_and_yz_ucs_planes() {
    // XZ plane: UCS X = +X, Y = +Z, Z = -Y
    let mut s = Session::new();
    s.set_ucs(cadcraft_geom::UcsFrame::new(Vec3::new(0.0, 10.0, 0.0), Vec3::X, Vec3::Z, -Vec3::Y)).unwrap();
    s.execute("arc.sca", &json!({"start": [4, 0, 0], "center": [0, 0, 0], "angle": 90.0})).unwrap();
    let (a, ext) = only_arc(&s);
    assert_vec3_near(a.center, Vec3::new(0.0, 10.0, 0.0), 1e-9);
    assert!((a.radius - 4.0).abs() < 1e-9);
    assert_vec3_near(ext, -Vec3::Y, 1e-9);
    let pts = a.sample_points_3d(ext, 16);
    assert_vec3_near(pts[0], Vec3::new(4.0, 10.0, 0.0), 1e-9);
    assert_vec3_near(*pts.last().unwrap(), Vec3::new(0.0, 10.0, 4.0), 1e-9);

    // YZ plane: UCS X = +Y, Y = +Z, Z = +X
    let mut s2 = Session::new();
    s2.set_ucs(cadcraft_geom::UcsFrame::new(Vec3::new(3.0, 0.0, 0.0), Vec3::Y, Vec3::Z, Vec3::X)).unwrap();
    s2.execute("arc", &json!({"center": [0, 0, 0], "radius": 2.0, "start": 0.0, "end": 180.0})).unwrap();
    let (a2, ext2) = only_arc(&s2);
    assert_vec3_near(a2.center, Vec3::new(3.0, 0.0, 0.0), 1e-9);
    assert_vec3_near(ext2, Vec3::X, 1e-9);
    let pts2 = a2.sample_points_3d(ext2, 16);
    assert_vec3_near(pts2[0], Vec3::new(3.0, 2.0, 0.0), 1e-9);
    assert_vec3_near(*pts2.last().unwrap(), Vec3::new(3.0, -2.0, 0.0), 1e-9);
}

#[test]
fn arc_3p_spatial_tilted_plane_interactive_and_json() {
    let p1 = Vec3::new(1.0, 0.0, 0.0);
    let p2 = Vec3::new(0.0, 1.0, 1.0);
    let p3 = Vec3::new(-1.0, 0.0, 2.0);

    // Interactive SeqM with Input::Point3
    let mut s = Session::new();
    s.start("arc").unwrap();
    s.input(Input::Point3(p1)).unwrap();
    s.input(Input::Point3(p2)).unwrap();
    s.input(Input::Point3(p3)).unwrap();
    let (a, ext) = only_arc(&s);
    let pts = a.sample_points_3d(ext, 32);
    assert_vec3_near(pts[0], p1, 1e-9);
    assert_vec3_near(*pts.last().unwrap(), p3, 1e-9);
    // Midpoint p2 must lie on the circle
    assert!((p2.dist(a.center) - a.radius).abs() < 1e-9);

    // JSON run_arc with 3D p1, p2, p3
    let mut s2 = Session::new();
    s2.execute("arc", &json!({"p1": [1, 0, 0], "p2": [0, 1, 1], "p3": [-1, 0, 2]})).unwrap();
    let (a2, ext2) = only_arc(&s2);
    assert_vec3_near(a2.center, a.center, 1e-9);
    assert!((a2.radius - a.radius).abs() < 1e-9);
    assert_vec3_near(ext2, ext, 1e-9);
}

#[test]
fn arc_continue_in_ucs_and_dxf_undo_redo() {
    let mut s = Session::new();
    s.set_ucs(cadcraft_geom::UcsFrame::new(Vec3::new(0.0, 0.0, 5.0), Vec3::X, Vec3::Z, -Vec3::Y)).unwrap();
    s.execute("line", &json!({"points": [[0, 0, 0], [4, 0, 0]]})).unwrap();
    s.execute("arc.continue", &json!({"end": [6, 2, 0]})).unwrap();

    let (_a_center, _a_radius, _a_ext) = {
        let d = s.doc().unwrap();
        assert_eq!(d.model.len(), 2);
        let arc_ent = d.model.iter().nth(1).unwrap();
        let EntityKind::Arc(a) = &arc_ent.kind else { panic!("expected Arc") };
        let pts = a.sample_points_3d(arc_ent.common.extrusion, 16);
        assert_vec3_near(pts[0], Vec3::new(4.0, 0.0, 5.0), 1e-6);
        assert_vec3_near(*pts.last().unwrap(), Vec3::new(6.0, 0.0, 7.0), 1e-6);
        (a.center, a.radius, arc_ent.common.extrusion)
    };

    // Undo / Redo
    s.execute("undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().model.len(), 1);
    s.execute("redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().model.len(), 2);

    // DXF round-trip on elevated XY arc
    let mut s_dxf = Session::new();
    s_dxf.execute("arc", &json!({"start": [5, 0, 7], "center": [0, 0, 7], "end": [0, 5, 7]})).unwrap();
    let dxf = cadcraft_io::write_dxf(s_dxf.doc().unwrap());
    let loaded_dxf = cadcraft_io::read_dxf(dxf.as_bytes()).unwrap();
    let loaded_arc = loaded_dxf.model.iter().next().unwrap();
    let EntityKind::Arc(la) = &loaded_arc.kind else { panic!("expected Arc after DXF round-trip") };
    assert_vec3_near(la.center, Vec3::new(0.0, 0.0, 7.0), 1e-6);
    assert!((la.radius - 5.0).abs() < 1e-6);
    assert_vec3_near(loaded_arc.common.extrusion, Vec3::Z, 1e-6);
}
