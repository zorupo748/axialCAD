use cadcraft_doc::EntityKind;
use cadcraft_engine::{Input, Session};
use cadcraft_geom::{TAU, UcsFrame, Vec3};
use serde_json::json;

fn set_ucs_xz(s: &mut Session) {
    s.set_ucs(UcsFrame::new(Vec3::ZERO, Vec3::X, Vec3::Z, -Vec3::Y)).unwrap();
}

fn set_ucs_yz(s: &mut Session) {
    s.set_ucs(UcsFrame::new(Vec3::ZERO, Vec3::Y, Vec3::Z, Vec3::X)).unwrap();
}

fn set_ucs_tilted(s: &mut Session) {
    let x = Vec3::new(3.0_f64.sqrt() / 2.0, 0.5, 0.0).normalized();
    let z = Vec3::new(0.0, -1.0, 1.0).normalized();
    let y = z.cross(x).normalized();
    s.set_ucs(UcsFrame::new(Vec3::new(5.0, -3.0, 2.0), x, y, z)).unwrap();
}

fn assert_vec3_near(a: Vec3, b: Vec3, msg: &str) {
    assert!((a - b).len() < 1e-6, "{msg}: expected {b:?}, got {a:?}");
}

fn last_ellipse(s: &Session) -> (cadcraft_doc::Ellipse, Vec3) {
    let e = s.doc().unwrap().model.iter().last().unwrap();
    let EntityKind::Ellipse(el) = &e.kind else { panic!("expected Ellipse, got {:?}", e.kind) };
    (el.clone(), e.common.extrusion)
}

#[test]
fn ellipse_json_elevated_xy_xz_yz_and_tilted_ucs() {
    let mut s = Session::new();

    // Elevated XY
    s.execute("ellipse", &json!({ "center": [1.0, 2.0, 7.0], "major": [4.0, 0.0, 0.0], "ratio": 0.5 })).unwrap();
    let (el, ext) = last_ellipse(&s);
    assert_vec3_near(ext, Vec3::Z, "elevated XY extrusion");
    assert_vec3_near(el.center, Vec3::new(1.0, 2.0, 7.0), "elevated XY center");
    assert_vec3_near(el.major, Vec3::new(4.0, 0.0, 0.0), "elevated XY major");
    assert!((el.ratio - 0.5).abs() < 1e-9);

    // XZ plane
    set_ucs_xz(&mut s);
    let ucs_xz = s.ucs();
    s.execute("ellipse", &json!({ "center": [2.0, 3.0, 4.0], "major": [5.0, 0.0, 0.0], "ratio": 0.6 })).unwrap();
    let (el, ext) = last_ellipse(&s);
    assert_vec3_near(ext, ucs_xz.z_axis, "XZ extrusion");
    assert_vec3_near(el.center, ucs_xz.to_world(Vec3::new(2.0, 3.0, 4.0)), "XZ center");
    assert_vec3_near(el.major, ucs_xz.x_axis * 5.0, "XZ major");
    assert!((el.ratio - 0.6).abs() < 1e-9);

    // YZ plane
    set_ucs_yz(&mut s);
    let ucs_yz = s.ucs();
    s.execute("ellipse", &json!({ "center": [1.0, -2.0, 3.0], "major": [0.0, 6.0, 0.0], "ratio": 0.25 })).unwrap();
    let (el, ext) = last_ellipse(&s);
    assert_vec3_near(ext, ucs_yz.z_axis, "YZ extrusion");
    assert_vec3_near(el.center, ucs_yz.to_world(Vec3::new(1.0, -2.0, 3.0)), "YZ center");
    assert_vec3_near(el.major, ucs_yz.y_axis * 6.0, "YZ major");
    assert!((el.ratio - 0.25).abs() < 1e-9);

    // Tilted UCS
    set_ucs_tilted(&mut s);
    let ucs_t = s.ucs();
    s.execute("ellipse", &json!({ "center": [3.0, 4.0, -1.0], "major": [3.0, 4.0, 0.0], "ratio": 0.8 })).unwrap();
    let (el, ext) = last_ellipse(&s);
    assert_vec3_near(ext, ucs_t.z_axis, "tilted extrusion");
    assert_vec3_near(el.center, ucs_t.to_world(Vec3::new(3.0, 4.0, -1.0)), "tilted center");
    assert_vec3_near(el.major, ucs_t.x_axis * 3.0 + ucs_t.y_axis * 4.0, "tilted major");
    assert!((el.ratio - 0.8).abs() < 1e-9);
}

#[test]
fn ellipse_axis_and_arc_ucs_3d() {
    let mut s = Session::new();
    set_ucs_tilted(&mut s);
    let ucs = s.ucs();

    s.execute(
        "ellipse.axis",
        &json!({ "p1": [-4.0, 0.0, 2.5], "p2": [4.0, 0.0, 2.5], "p3": [0.0, 2.0, 2.5] }),
    )
    .unwrap();
    let (el, ext) = last_ellipse(&s);
    assert_vec3_near(ext, ucs.z_axis, "ellipse.axis tilted extrusion");
    assert_vec3_near(el.center, ucs.to_world(Vec3::new(0.0, 0.0, 2.5)), "ellipse.axis center");
    assert_vec3_near(el.major, ucs.x_axis * 4.0, "ellipse.axis major");
    assert!((el.ratio - 0.5).abs() < 1e-9);

    s.execute(
        "ellipse.arc",
        &json!({ "center": [1.0, 1.0, 3.0], "major": [5.0, 0.0, 0.0], "ratio": 0.4, "start": 0.0, "end": 90.0 }),
    )
    .unwrap();
    let (el, ext) = last_ellipse(&s);
    assert_vec3_near(ext, ucs.z_axis, "ellipse.arc tilted extrusion");
    assert_vec3_near(el.center, ucs.to_world(Vec3::new(1.0, 1.0, 3.0)), "ellipse.arc center");
    assert_vec3_near(el.major, ucs.x_axis * 5.0, "ellipse.arc major");
    assert!((el.ratio - 0.4).abs() < 1e-9);
    assert!(el.start.abs() < 1e-9);
    assert!((el.end - TAU / 4.0).abs() < 1e-6);
}

#[test]
fn ellipse_interactive_point3_base3_and_isocircle() {
    let mut s = Session::new();
    set_ucs_tilted(&mut s);
    let ucs = s.ucs();

    s.start("ellipse").unwrap();
    let p1_wcs = ucs.to_world(Vec3::new(-3.0, 0.0, 4.0));
    let p2_wcs = ucs.to_world(Vec3::new(3.0, 0.0, 4.0));
    let p3_wcs = ucs.to_world(Vec3::new(0.0, 1.5, 4.0));
    s.input(Input::Point3(p1_wcs)).unwrap();
    let prompt = s.prompting().unwrap();
    assert_vec3_near(prompt.base3.unwrap(), p1_wcs, "prompt base3");
    s.input(Input::Point3(p2_wcs)).unwrap();
    s.input(Input::Point3(p3_wcs)).unwrap();

    let (el, ext) = last_ellipse(&s);
    assert_vec3_near(ext, ucs.z_axis, "interactive tilted extrusion");
    assert_vec3_near(el.center, ucs.to_world(Vec3::new(0.0, 0.0, 4.0)), "interactive center");
    assert_vec3_near(el.major, ucs.x_axis * 3.0, "interactive major");
    assert!((el.ratio - 0.5).abs() < 1e-9);

    // Isocircle in tilted UCS
    s.execute("ellipse", &json!({ "isocircle": { "center": [2.0, 2.0, 1.0], "radius": 5.0, "plane": "top" } })).unwrap();
    let (el, ext) = last_ellipse(&s);
    assert_vec3_near(ext, ucs.z_axis, "isocircle tilted extrusion");
    assert_vec3_near(el.center, ucs.to_world(Vec3::new(2.0, 2.0, 1.0)), "isocircle center");
}

#[test]
fn ellipse_rejects_degenerate_and_non_coplanar() {
    let mut s = Session::new();
    // Non-coplanar major axis
    assert!(s.execute("ellipse", &json!({ "center": [0.0, 0.0, 0.0], "major": [4.0, 0.0, 1.0], "ratio": 0.5 })).is_err());
    // Degenerate ratio / major
    assert!(s.execute("ellipse", &json!({ "center": [0.0, 0.0, 0.0], "major": [0.0, 0.0, 0.0], "ratio": 0.5 })).is_err());
    assert!(s.execute("ellipse", &json!({ "center": [0.0, 0.0, 0.0], "major": [4.0, 0.0, 0.0], "ratio": 0.0 })).is_err());
    // Non-coplanar axis endpoints
    assert!(s.execute("ellipse.axis", &json!({ "p1": [0.0, 0.0, 0.0], "p2": [4.0, 0.0, 1.0], "distance": 2.0 })).is_err());
    // Non-coplanar third point
    assert!(s.execute("ellipse.axis", &json!({ "p1": [0.0, 0.0, 0.0], "p2": [4.0, 0.0, 0.0], "p3": [2.0, 2.0, 1.0] })).is_err());
}

#[test]
fn ellipse_3d_dxf_dwg_roundtrip_and_undo_redo() {
    let mut s = Session::new();
    set_ucs_tilted(&mut s);
    let ucs = s.ucs();

    s.execute("ellipse", &json!({ "center": [1.0, 2.0, 3.0], "major": [4.0, 0.0, 0.0], "ratio": 0.5 })).unwrap();
    let (orig_el, orig_ext) = last_ellipse(&s);

    // Undo / Redo
    s.execute("undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().model.len(), 0);
    s.execute("redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().model.len(), 1);
    let (restored_el, restored_ext) = last_ellipse(&s);
    assert_eq!(restored_el, orig_el);
    assert_vec3_near(restored_ext, ucs.z_axis, "redo extrusion");

    // DXF roundtrip
    let dxf = cadcraft_io::write_dxf(s.doc().unwrap());
    let doc_dxf = cadcraft_io::read_dxf(dxf.as_bytes()).unwrap();
    let dxf_ent = doc_dxf.model.iter().next().unwrap();
    let EntityKind::Ellipse(dxf_el) = &dxf_ent.kind else { panic!("expected Ellipse after DXF roundtrip") };
    assert_vec3_near(dxf_el.center, orig_el.center, "DXF center");
    assert_vec3_near(dxf_el.major, orig_el.major, "DXF major");
    assert!((dxf_el.ratio - orig_el.ratio).abs() < 1e-6);
    assert_vec3_near(dxf_ent.common.extrusion, orig_ext, "DXF extrusion");
}
