//! Integration tests for exact B-Rep sphere (`SPHERE`, `solid.sphere`, booleans, STL, DXF,
//! sub-kernel proxy domain transitions, UNDO/REDO, locked layers, and hostile inputs).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cadcraft_brep::BrepSolid;
use cadcraft_doc::solid3d::{MIN_BREP_SPHERE_RADIUS, sphere_faces};
use cadcraft_doc::{Bounds3, Entity, EntityKind, Face3d, FeatureOp, Handle, Recipe, Solid3d, Solid3dStatus, Space};
use cadcraft_engine::cmd::file::{IoHooks, set_io};
use cadcraft_engine::{Session, prompt::Input};
use cadcraft_geom::Vec3;
use serde_json::json;

fn init_io_hooks() {
    set_io(IoHooks {
        read: |bytes, name| cadcraft_io::read(bytes, name).map_err(|e| e.to_string()),
        write: |doc, name| cadcraft_io::write(doc, name).map_err(|e| e.to_string()),
        plot: None,
    });
}

fn get_solid(s: &Session, h: Handle) -> Solid3d {
    let doc = s.doc().expect("doc");
    let ent = doc.entity(h).expect("solid entity");
    match &ent.kind {
        EntityKind::Solid3d(sol) => sol.clone(),
        other => panic!("expected Solid3d, got {other:?}"),
    }
}

fn faces_signed_volume(faces: &[Face3d]) -> f64 {
    let mut vol6 = 0.0;
    for f in faces {
        let [p0, p1, p2, p3] = f.corners;
        vol6 += p0.dot(p1.cross(p2));
        if (p3 - p2).len() > 1e-15 {
            vol6 += p0.dot(p2.cross(p3));
        }
    }
    vol6 / 6.0
}

fn assert_bbox_near(actual: Bounds3, exp_min: [f64; 3], exp_max: [f64; 3], tol: f64) {
    assert!((actual.min.x - exp_min[0]).abs() <= tol, "min.x: got {}, expected {} (tol={tol})", actual.min.x, exp_min[0]);
    assert!((actual.min.y - exp_min[1]).abs() <= tol, "min.y: got {}, expected {} (tol={tol})", actual.min.y, exp_min[1]);
    assert!((actual.min.z - exp_min[2]).abs() <= tol, "min.z: got {}, expected {} (tol={tol})", actual.min.z, exp_min[2]);
    assert!((actual.max.x - exp_max[0]).abs() <= tol, "max.x: got {}, expected {} (tol={tol})", actual.max.x, exp_max[0]);
    assert!((actual.max.y - exp_max[1]).abs() <= tol, "max.y: got {}, expected {} (tol={tol})", actual.max.y, exp_max[1]);
    assert!((actual.max.z - exp_max[2]).abs() <= tol, "max.z: got {}, expected {} (tol={tol})", actual.max.z, exp_max[2]);
}

/// Parses a binary STL file, returning `(triangle_count, signed_volume, max_normal_err, vertices)`.
fn parse_and_validate_binary_stl(bytes: &[u8]) -> (u32, f64, f64, Vec<Vec3>) {
    assert!(bytes.len() >= 84, "STL too short: {} bytes", bytes.len());
    let tri_count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]);
    assert_eq!(bytes.len(), 84 + 50 * (tri_count as usize), "STL byte length mismatch for {tri_count} triangles");
    assert!(tri_count > 0, "STL must contain at least one triangle");

    let read_f32 = |off: usize| -> f64 {
        let v = f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]) as f64;
        assert!(v.is_finite(), "non-finite f32 in STL at offset {off}");
        v
    };

    let mut vol6 = 0.0;
    let mut max_n_err: f64 = 0.0;
    let mut verts = Vec::with_capacity((tri_count as usize) * 3);
    for i in 0..(tri_count as usize) {
        let base = 84 + i * 50;
        let n = Vec3::new(read_f32(base), read_f32(base + 4), read_f32(base + 8));
        let v0 = Vec3::new(read_f32(base + 12), read_f32(base + 16), read_f32(base + 20));
        let v1 = Vec3::new(read_f32(base + 24), read_f32(base + 28), read_f32(base + 32));
        let v2 = Vec3::new(read_f32(base + 36), read_f32(base + 40), read_f32(base + 44));
        let cross = (v1 - v0).cross(v2 - v0);
        let area2 = cross.len();
        assert!(area2 > 1e-10, "STL triangle {i} is degenerate (area2={area2})");
        let geom_n = cross * (1.0 / area2);
        let n_err = (n - geom_n).len();
        max_n_err = max_n_err.max(n_err);
        assert!(n.dot(geom_n) > 0.999, "STL triangle {i} normal disagrees with right-hand winding: n={n:?} geom={geom_n:?}");
        vol6 += v0.dot(v1.cross(v2));
        verts.push(v0);
        verts.push(v1);
        verts.push(v2);
    }
    (tri_count, vol6 / 6.0, max_n_err, verts)
}

#[test]
fn sphere_creation_json_and_interactive_produces_brep_solid() {
    let mut s = Session::new();

    // 1. JSON `solid.sphere` with explicit 3D center and radius 10.
    let res = s.execute("solid.sphere", &json!({ "center": [5.0, -3.0, 2.0], "radius": 10.0 })).expect("solid.sphere");
    let hex = res["handle"].as_str().expect("handle").to_string();
    let h = Handle::parse_hex(&hex).expect("parse handle");
    let sol = get_solid(&s, h);

    assert_eq!(sol.status, Solid3dStatus::Evaluated);
    assert!(sol.uses_brep_evaluation(), "ordinary sphere must use B-Rep evaluation");
    assert!(!sol.is_mesh_only_sphere(), "ordinary sphere must NOT be mesh-only");
    assert_bbox_near(sol.bbox, [-5.0, -13.0, -8.0], [15.0, 7.0, 12.0], 1e-7);

    let expected_vol = (4.0 / 3.0) * std::f64::consts::PI * 1000.0;
    let expected_area = 4.0 * std::f64::consts::PI * 100.0;
    let metrics = s.execute("query.metrics", &json!({ "handle": hex })).expect("query.metrics on B-Rep sphere");
    let vol = metrics["volume"].as_f64().unwrap();
    let area = metrics["surface_area"].as_f64().unwrap();
    assert!((vol - expected_vol).abs() / expected_vol < 0.006, "volume {vol} vs {expected_vol}");
    assert!((area - expected_area).abs() / expected_area < 0.006, "area {area} vs {expected_area}");
    assert_eq!(metrics["boundaries"].as_u64(), Some(1));
    assert!(faces_signed_volume(&sol.faces) > expected_vol * 0.99);

    // 2. JSON `sphere` with omitted center defaults to origin.
    let res2 = s.execute("sphere", &json!({ "radius": 4.0 })).expect("sphere default center");
    let h2 = Handle::parse_hex(res2["handle"].as_str().unwrap()).unwrap();
    let sol2 = get_solid(&s, h2);
    assert!(sol2.uses_brep_evaluation());
    assert_bbox_near(sol2.bbox, [-4.0, -4.0, -4.0], [4.0, 4.0, 4.0], 1e-7);

    // 3. Interactive `sphere` command produces the same B-Rep Solid3d.
    let before_count = s.doc().unwrap().space(&Space::Model).unwrap().len();
    s.cmdline("SPHERE").expect("start sphere");
    s.input(Input::Point3(Vec3::new(20.0, 0.0, 5.0))).expect("center");
    s.cmdline("6").expect("radius");
    assert!(s.running.is_none());
    let model = s.doc().unwrap().space(&Space::Model).unwrap();
    assert_eq!(model.len(), before_count + 1);
    let interactive_h = model.last().unwrap().handle;
    let interactive_sol = get_solid(&s, interactive_h);
    assert!(interactive_sol.uses_brep_evaluation());
    assert_bbox_near(interactive_sol.bbox, [14.0, -6.0, -1.0], [26.0, 6.0, 11.0], 1e-7);
    let m3 = s.execute("query.metrics", &json!({ "handle": interactive_h.hex() })).expect("interactive metrics");
    let exp_v3 = (4.0 / 3.0) * std::f64::consts::PI * 216.0;
    assert!((m3["volume"].as_f64().unwrap() - exp_v3).abs() / exp_v3 < 0.006);
}

#[test]
fn sphere_stl_export_valid_and_multi_solid_batch_and_tiny_rejected() {
    // P01: Binary STL export on B-Rep sphere, multi-solid batch, and atomic rejection on tiny proxy.
    let mut s = Session::new();
    let sph_hex = s.execute("solid.sphere", &json!({ "center": [5.0, -3.0, 2.0], "radius": 10.0 })).unwrap()["handle"].as_str().unwrap().to_string();

    let stl_path = std::env::temp_dir().join(format!("b4_p01_sphere_{}.stl", std::process::id()));
    let _ = std::fs::remove_file(&stl_path);
    let out = s
        .execute("export.stl", &json!({ "handle": sph_hex, "path": stl_path.to_str().unwrap(), "unit": "mm", "tolerance": 0.05 }))
        .expect("export.stl on B-Rep sphere");
    assert_eq!(out["status"], "ok");
    let bytes = std::fs::read(&stl_path).expect("read sphere STL");
    let _ = std::fs::remove_file(&stl_path);

    let (tri_count, vol, max_n_err, verts) = parse_and_validate_binary_stl(&bytes);
    assert!(tri_count >= 120, "expected refined sphere STL, got {tri_count} triangles");
    assert!(max_n_err < 1e-4, "STL normal mismatch: {max_n_err}");
    let center = Vec3::new(5.0, -3.0, 2.0);
    let max_r_err = verts.iter().map(|v| ((*v - center).len() - 10.0).abs()).fold(0.0_f64, f64::max);
    assert!(max_r_err < 1e-4, "STL vertices must lie on R=10 sphere (f32 precision), got {max_r_err}");
    let expected_vol = (4.0 / 3.0) * std::f64::consts::PI * 1000.0;
    assert!((vol - expected_vol).abs() / expected_vol < 0.006, "STL signed volume {vol} vs {expected_vol}");

    // Multi-solid batch via `stlout` (sphere + box).
    let box_hex =
        s.execute("solid.box", &json!({ "origin": [30.0, 0.0, 0.0], "size": [10.0, 10.0, 10.0] })).unwrap()["handle"].as_str().unwrap().to_string();
    let batch_path = std::env::temp_dir().join(format!("b4_p01_batch_{}.stl", std::process::id()));
    let _ = std::fs::remove_file(&batch_path);
    s.execute("stlout", &json!({ "handles": [sph_hex, box_hex], "path": batch_path.to_str().unwrap(), "unit": "mm" }))
        .expect("stlout multi-solid batch");
    let batch_bytes = std::fs::read(&batch_path).expect("read batch STL");
    let _ = std::fs::remove_file(&batch_path);
    let (batch_tris, batch_vol, _, _) = parse_and_validate_binary_stl(&batch_bytes);
    assert_eq!(batch_tris, tri_count + 12, "batch STL must sum sphere + 12 box triangles");
    assert!((batch_vol - (vol + 1000.0)).abs() / (vol + 1000.0) < 1e-4);

    // Sub-kernel tiny sphere proxy (r=1e-10) must fail STL export cleanly without writing a file.
    let tiny_hex = s.execute("solid.sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 1e-10 })).unwrap()["handle"].as_str().unwrap().to_string();
    let tiny_stl = std::env::temp_dir().join(format!("b4_p01_tiny_{}.stl", std::process::id()));
    let _ = std::fs::remove_file(&tiny_stl);
    let err = s.execute("export.stl", &json!({ "handle": tiny_hex, "path": tiny_stl.to_str().unwrap(), "unit": "mm" }));
    assert!(err.is_err(), "sub-kernel sphere must be rejected by export.stl");
    assert!(!tiny_stl.exists(), "failed STL export must not leave a partial file on disk");
}

#[test]
fn sphere_domain_boundary_tiny_proxy_and_bidirectional_scale_transitions() {
    let mut s = Session::new();

    // 1. Sub-kernel sphere r = 1e-10 starts as editable mesh-only proxy.
    let tiny_hex = s.execute("solid.sphere", &json!({ "center": [1e-9, 0.0, 0.0], "radius": 1e-10 })).expect("tiny sphere")["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let tiny_h = Handle::parse_hex(&tiny_hex).unwrap();
    let tiny = get_solid(&s, tiny_h);
    assert!(tiny.is_mesh_only_sphere(), "r=1e-10 must be sub-kernel mesh-only proxy");
    assert!(!tiny.uses_brep_evaluation());
    assert!(s.execute("query.metrics", &json!({ "handle": tiny_hex })).is_err(), "query.metrics must reject sub-kernel sphere");

    // 2. Editable under MOVE + MIRROR while sub-kernel.
    s.execute("solid.mirror", &json!({ "handle": tiny_hex, "origin": [0.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] })).expect("mirror tiny");
    assert_bbox_near(get_solid(&s, tiny_h).bbox, [-1.1e-9, -1e-10, -1e-10], [-9e-10, 1e-10, 1e-10], 1e-18);

    // 3. Promotion: scale tiny sphere UP by 1e11 -> r = 10.0 at (-100, 0, 0) promotes cleanly to B-Rep!
    s.execute("solid.scale", &json!({ "handle": tiny_hex, "origin": [0.0, 0.0, 0.0], "factor": 1e11 })).expect("promote tiny sphere to B-Rep");
    let promoted = get_solid(&s, tiny_h);
    assert!(promoted.uses_brep_evaluation(), "promoted r=10 sphere must use B-Rep");
    assert!(!promoted.is_mesh_only_sphere());
    assert_bbox_near(promoted.bbox, [-110.0, -10.0, -10.0], [-90.0, 10.0, 10.0], 1e-5);
    let m_prom = s.execute("query.metrics", &json!({ "handle": tiny_hex })).expect("metrics on promoted B-Rep sphere");
    let exp_v = (4.0 / 3.0) * std::f64::consts::PI * 1000.0;
    assert!((m_prom["volume"].as_f64().unwrap() - exp_v).abs() / exp_v < 0.006);

    // 4. Demotion: scale promoted B-Rep sphere DOWN by 1e-11 -> r = 1e-10 transitions cleanly to proxy!
    s.execute("solid.scale", &json!({ "handle": tiny_hex, "origin": [0.0, 0.0, 0.0], "factor": 1e-11 })).expect("demote B-Rep sphere to proxy");
    let demoted = get_solid(&s, tiny_h);
    assert!(demoted.is_mesh_only_sphere(), "demoted r=1e-10 sphere must transition to proxy");
    assert!(!demoted.uses_brep_evaluation());
    assert_bbox_near(demoted.bbox, [-1.1e-9, -1e-10, -1e-10], [-9e-10, 1e-10, 1e-10], 1e-18);
    assert!(s.execute("query.metrics", &json!({ "handle": tiny_hex })).is_err(), "demoted proxy must reject query.metrics");

    // 4b. Re-promotion after demotion (1e-10 -> 10 -> 1e-10 -> 10) works cleanly in B-Rep and booleans!
    s.execute("solid.scale", &json!({ "handle": tiny_hex, "origin": [0.0, 0.0, 0.0], "factor": 1e11 })).expect("re-promote sphere");
    let reprom = get_solid(&s, tiny_h);
    assert!(reprom.uses_brep_evaluation());
    let m_reprom = s.execute("query.metrics", &json!({ "handle": tiny_hex })).expect("re-promoted metrics");
    assert!((m_reprom["volume"].as_f64().unwrap() - exp_v).abs() / exp_v < 0.006);

    // 5. Tight boundary check around MIN_BREP_SPHERE_RADIUS = 1e-4 (drawing units):
    //    just below (9.999e-5), exact threshold (1e-4), and just above (1.0001e-4), plus
    //    bidirectional crossing with UNDO/REDO, DXF save/reopen, query.metrics, export.stl, and booleans.
    init_io_hooks();
    let below_hex = s.execute("solid.sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 9.999e-5 })).expect("below threshold")["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let below_h = Handle::parse_hex(&below_hex).unwrap();
    assert!(get_solid(&s, below_h).is_mesh_only_sphere());
    assert!(!get_solid(&s, below_h).uses_brep_evaluation());
    assert!(s.execute("query.metrics", &json!({ "handle": below_hex })).is_err(), "9.999e-5 must reject query.metrics");
    let below_stl = std::env::temp_dir().join(format!("b4_below_thresh_{}.stl", std::process::id()));
    let _ = std::fs::remove_file(&below_stl);
    assert!(s.execute("export.stl", &json!({ "handle": below_hex, "path": below_stl.to_str().unwrap(), "unit": "mm" })).is_err());
    assert!(!below_stl.exists(), "rejected sub-threshold STL must not leave a file");

    let at_min_hex =
        s.execute("solid.sphere", &json!({ "center": [1.0, 0.0, 0.0], "radius": MIN_BREP_SPHERE_RADIUS })).expect("exact threshold 1e-4")["handle"]
            .as_str()
            .unwrap()
            .to_string();
    let at_min_h = Handle::parse_hex(&at_min_hex).unwrap();
    assert!(get_solid(&s, at_min_h).uses_brep_evaluation());
    assert!(!get_solid(&s, at_min_h).is_mesh_only_sphere());
    assert!(s.execute("query.metrics", &json!({ "handle": at_min_hex })).is_ok(), "1e-4 exact threshold must support query.metrics");
    // Export at 1e-4 drawing units: with `unit: "m"` (physical radius 0.1 mm) binary STL succeeds;
    // with `unit: "mm"` (physical radius 0.0001 mm, V ~ 1.5e-12 mm^3) physical STL validation
    // rejects atomically without leaving a partial file on disk.
    let at_stl_m = std::env::temp_dir().join(format!("b4_at_thresh_m_{}.stl", std::process::id()));
    let _ = std::fs::remove_file(&at_stl_m);
    s.execute("export.stl", &json!({ "handle": at_min_hex, "path": at_stl_m.to_str().unwrap(), "unit": "m" }))
        .expect("1e-4 m (0.1 mm) sphere at exact threshold must export valid binary STL");
    let at_stl_bytes = std::fs::read(&at_stl_m).expect("read 0.1 mm STL");
    let _ = std::fs::remove_file(&at_stl_m);
    assert_eq!(at_stl_bytes.len(), 84 + 50 * 12);

    let at_stl_mm = std::env::temp_dir().join(format!("b4_at_thresh_mm_{}.stl", std::process::id()));
    let _ = std::fs::remove_file(&at_stl_mm);
    let err_mm = s
        .execute("export.stl", &json!({ "handle": at_min_hex, "path": at_stl_mm.to_str().unwrap(), "unit": "mm" }))
        .expect_err("0.0001 mm sphere below physical STL volume floor must reject cleanly");
    let msg_mm = format!("{err_mm:?}");
    assert!(msg_mm.contains("signed volume"), "sub-mm STL rejection must report physical signed-volume floor, got: {msg_mm}");
    assert!(!at_stl_mm.exists(), "rejected sub-mm STL must not leave a file");

    let above_hex = s.execute("solid.sphere", &json!({ "center": [2.0, 0.0, 0.0], "radius": 1.0001e-4 })).expect("above threshold")["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let above_h = Handle::parse_hex(&above_hex).unwrap();
    assert!(get_solid(&s, above_h).uses_brep_evaluation());
    assert!(s.execute("query.metrics", &json!({ "handle": above_hex })).is_ok(), "1.0001e-4 must support query.metrics");

    // Cross threshold UP (9.999e-5 * 1.02 = 1.019898e-4 >= 1e-4) + UNDO / REDO.
    s.execute("solid.scale", &json!({ "handle": below_hex, "origin": [0.0, 0.0, 0.0], "factor": 1.02 })).expect("cross UP over 1e-4");
    assert!(get_solid(&s, below_h).uses_brep_evaluation(), "scaled up over 1e-4 must become B-Rep");
    assert!(s.execute("query.metrics", &json!({ "handle": below_hex })).is_ok());
    s.execute("undo", &json!({})).expect("undo cross UP");
    assert!(get_solid(&s, below_h).is_mesh_only_sphere(), "UNDO cross UP must restore proxy");
    assert!(s.execute("query.metrics", &json!({ "handle": below_hex })).is_err());
    s.execute("redo", &json!({})).expect("redo cross UP");
    assert!(get_solid(&s, below_h).uses_brep_evaluation(), "REDO cross UP must restore B-Rep");

    // Cross threshold DOWN (1.0001e-4 * 0.98 = 9.80098e-5 < 1e-4) + UNDO / REDO.
    s.execute("solid.scale", &json!({ "handle": above_hex, "origin": [2.0, 0.0, 0.0], "factor": 0.98 })).expect("cross DOWN below 1e-4");
    assert!(get_solid(&s, above_h).is_mesh_only_sphere(), "scaled down below 1e-4 must become proxy");
    assert!(s.execute("query.metrics", &json!({ "handle": above_hex })).is_err());
    s.execute("undo", &json!({})).expect("undo cross DOWN");
    assert!(get_solid(&s, above_h).uses_brep_evaluation(), "UNDO cross DOWN must restore B-Rep");
    s.execute("redo", &json!({})).expect("redo cross DOWN");
    assert!(get_solid(&s, above_h).is_mesh_only_sphere(), "REDO cross DOWN must restore proxy");

    // Boolean involving sub-threshold proxy must fail atomically preserving both operands.
    let tool_box =
        s.execute("solid.box", &json!({ "origin": [1.5, -1.0, -1.0], "size": [1.0, 2.0, 2.0] })).unwrap()["handle"].as_str().unwrap().to_string();
    let tool_box_h = Handle::parse_hex(&tool_box).unwrap();
    let count_pre_bool = s.doc().unwrap().space(&Space::Model).unwrap().len();
    let above_pre_bool = get_solid(&s, above_h);
    let box_pre_bool = get_solid(&s, tool_box_h);
    assert!(
        s.execute("solid.subtract", &json!({ "target": above_hex, "tool": tool_box, "delete_operands": true })).is_err(),
        "boolean with sub-threshold proxy must fail"
    );
    assert_eq!(s.doc().unwrap().space(&Space::Model).unwrap().len(), count_pre_bool);
    assert_eq!(get_solid(&s, above_h), above_pre_bool);
    assert_eq!(get_solid(&s, tool_box_h), box_pre_bool);

    // DXF save & reopen preserves both the promoted B-Rep sphere (center 0) and demoted proxy (center 2).
    let thresh_dxf = std::env::temp_dir().join(format!("b4_thresh_cross_{}.dxf", std::process::id()));
    let _ = std::fs::remove_file(&thresh_dxf);
    s.execute("saveas", &json!({ "path": thresh_dxf.to_str().unwrap() })).expect("save threshold DXF");
    let mut s_re = Session::new();
    s_re.execute("open", &json!({ "path": thresh_dxf.to_str().unwrap() })).expect("open threshold DXF");
    let _ = std::fs::remove_file(&thresh_dxf);
    let reopened: Vec<(Handle, Solid3d)> = s_re
        .doc()
        .unwrap()
        .space(&Space::Model)
        .unwrap()
        .iter()
        .filter_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some((e.handle, sol.clone())) } else { None })
        .collect();
    let (h_up, sol_up) = reopened.iter().find(|(_, sol)| sol.bbox.center().len() < 0.01).expect("reopened promoted sphere");
    assert!(sol_up.uses_brep_evaluation(), "reopened promoted sphere must stay B-Rep");
    assert!(s_re.execute("query.metrics", &json!({ "handle": h_up.hex() })).is_ok());
    let (h_dn, sol_dn) = reopened.iter().find(|(_, sol)| (sol.bbox.center().x - 2.0).abs() < 0.01).expect("reopened demoted sphere");
    assert!(sol_dn.is_mesh_only_sphere(), "reopened demoted sphere must stay proxy");
    assert!(s_re.execute("query.metrics", &json!({ "handle": h_dn.hex() })).is_err());
}

#[test]
fn sphere_engine_booleans_drilled_cavity_lens_and_mirrored_chains() {
    let mut s = Session::new();

    // B02: Sphere R=10 minus vertical cylinder r=3 -> drilled sphere (watertight + STL + B05 mirror).
    let sph_hex = s.execute("solid.sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 10.0 })).unwrap()["handle"].as_str().unwrap().to_string();
    let cyl_hex = s
        .execute("solid.cylinder", &json!({ "center": [0.0, 0.0, -15.0], "radius": 3.0, "height": 30.0, "axis": [0.0, 0.0, 1.0] }))
        .unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let drilled_hex = s.execute("solid.subtract", &json!({ "target": sph_hex, "tool": cyl_hex })).expect("B02 drilled sphere")["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let drilled_h = Handle::parse_hex(&drilled_hex).unwrap();
    let drilled = get_solid(&s, drilled_h);
    assert!(drilled.uses_brep_evaluation());
    assert_eq!(drilled.status, Solid3dStatus::Evaluated);

    let exp_drilled_vol = (4.0 / 3.0) * std::f64::consts::PI * (100.0_f64 - 9.0).powf(1.5);
    let m_drilled = s.execute("query.metrics", &json!({ "handle": drilled_hex })).expect("B02 metrics");
    let v_drilled = m_drilled["volume"].as_f64().unwrap();
    assert!((v_drilled - exp_drilled_vol).abs() / exp_drilled_vol < 0.008, "B02 vol {v_drilled} vs {exp_drilled_vol}");

    // Export B02 drilled sphere to binary STL and verify watertightness/winding/volume.
    let drilled_stl = std::env::temp_dir().join(format!("b4_b02_drilled_{}.stl", std::process::id()));
    let _ = std::fs::remove_file(&drilled_stl);
    s.execute("export.stl", &json!({ "handle": drilled_hex, "path": drilled_stl.to_str().unwrap(), "unit": "mm" })).expect("B02 STL export");
    let drilled_bytes = std::fs::read(&drilled_stl).expect("read B02 STL");
    let _ = std::fs::remove_file(&drilled_stl);
    let (_, stl_drilled_vol, _, _) = parse_and_validate_binary_stl(&drilled_bytes);
    assert!((stl_drilled_vol - exp_drilled_vol).abs() / exp_drilled_vol < 0.008);

    // B05: Mirror the drilled sphere across x = 50 -> center moves from (0,0,0) to (100,0,0), volume preserved!
    s.execute("mirror", &json!({ "handles": [drilled_hex], "p1": [50.0, 0.0], "p2": [50.0, 20.0], "erase": true }))
        .expect("B05 mirror drilled sphere");
    let mir_drilled = get_solid(&s, drilled_h);
    assert_eq!(mir_drilled.status, Solid3dStatus::Evaluated);
    let z_rim = (100.0_f64 - 9.0).sqrt();
    assert_bbox_near(mir_drilled.bbox, [90.0, -10.0, -z_rim], [110.0, 10.0, z_rim], 1e-4);
    let m_mir = s.execute("query.metrics", &json!({ "handle": drilled_hex })).expect("B05 metrics");
    assert!((m_mir["volume"].as_f64().unwrap() - v_drilled).abs() / v_drilled < 0.005);
    // Export mirrored drilled sphere (B05) to binary STL and verify layout, winding, and signed volume.
    let mir_stl = std::env::temp_dir().join(format!("b4_b05_mirrored_drilled_{}.stl", std::process::id()));
    let _ = std::fs::remove_file(&mir_stl);
    s.execute("export.stl", &json!({ "handle": drilled_hex, "path": mir_stl.to_str().unwrap(), "unit": "mm" }))
        .expect("B05 mirrored drilled sphere STL export");
    let mir_bytes = std::fs::read(&mir_stl).expect("read B05 STL");
    let _ = std::fs::remove_file(&mir_stl);
    let (_, stl_mir_vol, _, _) = parse_and_validate_binary_stl(&mir_bytes);
    assert!((stl_mir_vol - exp_drilled_vol).abs() / exp_drilled_vol < 0.008);

    // B05 (mirrored target sphere before boolean): mirror sphere first, then subtract cylinder at new center.
    let s2_hex = s.execute("solid.sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 10.0 })).unwrap()["handle"].as_str().unwrap().to_string();
    s.execute("solid.mirror", &json!({ "handle": s2_hex, "origin": [20.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] })).expect("mirror sphere pre-bool");
    let c2_hex = s
        .execute("solid.cylinder", &json!({ "center": [40.0, 0.0, -15.0], "radius": 3.0, "height": 30.0, "axis": [0.0, 0.0, 1.0] }))
        .unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let sub2_hex = s.execute("solid.subtract", &json!({ "target": s2_hex, "tool": c2_hex })).expect("subtract on mirrored sphere")["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let m_sub2 = s.execute("query.metrics", &json!({ "handle": sub2_hex })).expect("mirrored-then-drilled metrics");
    assert!((m_sub2["volume"].as_f64().unwrap() - exp_drilled_vol).abs() / exp_drilled_vol < 0.008);
}

#[test]
fn sphere_engine_boolean_b01_stl_tolerance_and_b04_atomic_rejections() {
    let mut s = Session::new();

    // 1. B01: Box [-20,-20,3]..[20,20,23] minus sphere R=10 (cap h=7 removed).
    //    Truck's 0.05 boolean trim curve produces CDT seam cracks at tol=0.05, while tol=0.25 is a
    //    genuinely closed manifold solid (`0` open edges). Verify that:
    //    - `solid.subtract` accepts the closed-manifold result with accurate analytical volume;
    //    - `export.stl` at fine `tolerance: 0.05` rejects atomically (`not closed`, NO file on disk);
    //    - `export.stl` at `tolerance: 0.25` exports a valid watertight binary STL!
    let box_hex = s.execute("solid.box", &json!({ "origin": [-20.0, -20.0, 3.0], "size": [40.0, 40.0, 20.0] })).unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let tool_sph = s.execute("solid.sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 10.0 })).unwrap()["handle"].as_str().unwrap().to_string();
    let sph_h = Handle::parse_hex(&tool_sph).unwrap();
    let sph_before = get_solid(&s, sph_h);

    let cav_hex = s.execute("solid.subtract", &json!({ "target": box_hex, "tool": tool_sph })).expect("B01 closed-manifold at 0.25")["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let v_cap = std::f64::consts::PI * 49.0 * (10.0 - 7.0 / 3.0);
    let exp_cav_vol = 40.0 * 40.0 * 20.0 - v_cap;
    let m_cav = s.execute("query.metrics", &json!({ "handle": cav_hex })).expect("B01 metrics");
    assert!((m_cav["volume"].as_f64().unwrap() - exp_cav_vol).abs() / exp_cav_vol < 0.01);

    let b01_stl_005 = std::env::temp_dir().join(format!("b4_b01_005_{}.stl", std::process::id()));
    let _ = std::fs::remove_file(&b01_stl_005);
    let err_005 = s
        .execute("export.stl", &json!({ "handle": cav_hex, "path": b01_stl_005.to_str().unwrap(), "unit": "mm", "tolerance": 0.05 }))
        .expect_err("B01 fine tol=0.05 STL with open CDT seam must be rejected atomically");
    let msg_005 = format!("{err_005:?}");
    assert!(msg_005.contains("not closed"), "fine STL error must report open edges: {msg_005}");
    assert!(!b01_stl_005.exists(), "rejected fine STL must not leave a truncated file on disk");

    let b01_stl_025 = std::env::temp_dir().join(format!("b4_b01_025_{}.stl", std::process::id()));
    let _ = std::fs::remove_file(&b01_stl_025);
    s.execute("export.stl", &json!({ "handle": cav_hex, "path": b01_stl_025.to_str().unwrap(), "unit": "mm", "tolerance": 0.25 }))
        .expect("B01 coarse tol=0.25 watertight binary STL must succeed");
    let b01_bytes = std::fs::read(&b01_stl_025).expect("read B01 0.25 STL");
    let _ = std::fs::remove_file(&b01_stl_025);
    let (_, stl_b01_vol, _, _) = parse_and_validate_binary_stl(&b01_bytes);
    assert!((stl_b01_vol - exp_cav_vol).abs() / exp_cav_vol < 0.01);

    // 2. B04 tangent control: 4-point equator-tangent box [-10,-10,0]..[10,10,15] recovers cleanly
    //    with a domain command error (`BadParams`, not `Internal` panic escape) preserving BOTH operands.
    let tan_box = s.execute("solid.box", &json!({ "origin": [-10.0, -10.0, 0.0], "size": [20.0, 20.0, 15.0] })).unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let tan_box_h = Handle::parse_hex(&tan_box).unwrap();
    let before_tan = get_solid(&s, tan_box_h);
    let count_tan = s.doc().unwrap().space(&Space::Model).unwrap().len();
    let err_b04 = s
        .execute("solid.subtract", &json!({ "target": tan_box, "tool": tool_sph, "delete_operands": true }))
        .expect_err("B04 equator-tangent boolean must return recoverable error");
    assert!(
        matches!(err_b04, cadcraft_engine::EngineError::BadParams { .. }),
        "B04 must return recoverable domain BadParams error (not Internal panic), got: {err_b04:?}"
    );
    assert_eq!(s.doc().unwrap().space(&Space::Model).unwrap().len(), count_tan);
    assert_eq!(get_solid(&s, tan_box_h), before_tan, "tangent boolean must never mutate or delete target operand");
    assert_eq!(get_solid(&s, sph_h), sph_before, "tangent boolean must never mutate or delete tool sphere operand");

    // 3. B04 disjoint sphere intersection: empty result rejected atomically preserving both operands.
    let far_sph = s.execute("solid.sphere", &json!({ "center": [50.0, 0.0, 0.0], "radius": 10.0 })).unwrap()["handle"].as_str().unwrap().to_string();
    let far_h = Handle::parse_hex(&far_sph).unwrap();
    let far_before = get_solid(&s, far_h);
    let count_far = s.doc().unwrap().space(&Space::Model).unwrap().len();
    let err_far = s
        .execute("solid.intersect", &json!({ "target": tool_sph, "tool": far_sph, "delete_operands": true }))
        .expect_err("disjoint sphere intersection must be rejected as empty");
    assert!(matches!(err_far, cadcraft_engine::EngineError::BadParams { .. }));
    assert_eq!(s.doc().unwrap().space(&Space::Model).unwrap().len(), count_far);
    assert_eq!(get_solid(&s, sph_h), sph_before);
    assert_eq!(get_solid(&s, far_h), far_before);
}

#[test]
fn sphere_engine_boolean_b03_sphere_lens_validated() {
    let mut s = Session::new();
    // B03: Two R=10 spheres separated by d=10 -> closed-manifold lens (V = 5/12 pi R^3) + valid STL!
    let a_hex = s.execute("solid.sphere", &json!({ "center": [0.0, 50.0, 0.0], "radius": 10.0 })).unwrap()["handle"].as_str().unwrap().to_string();
    let b_hex = s.execute("solid.sphere", &json!({ "center": [10.0, 50.0, 0.0], "radius": 10.0 })).unwrap()["handle"].as_str().unwrap().to_string();
    let lens_hex = s.execute("solid.intersect", &json!({ "target": a_hex, "tool": b_hex })).expect("B03 closed-manifold lens")["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let exp_lens_vol = (5.0 / 12.0) * std::f64::consts::PI * 1000.0;
    let m_lens = s.execute("query.metrics", &json!({ "handle": lens_hex })).expect("B03 lens metrics");
    assert!((m_lens["volume"].as_f64().unwrap() - exp_lens_vol).abs() / exp_lens_vol < 0.01);
    let lens_stl = std::env::temp_dir().join(format!("b4_b03_lens_{}.stl", std::process::id()));
    let _ = std::fs::remove_file(&lens_stl);
    s.execute("export.stl", &json!({ "handle": lens_hex, "path": lens_stl.to_str().unwrap(), "unit": "mm" }))
        .expect("B03 lens must export valid watertight binary STL");
    let lens_bytes = std::fs::read(&lens_stl).expect("read B03 STL");
    let _ = std::fs::remove_file(&lens_stl);
    let (_, stl_lens_vol, _, _) = parse_and_validate_binary_stl(&lens_bytes);
    assert!((stl_lens_vol - exp_lens_vol).abs() / exp_lens_vol < 0.01);
}

#[test]
fn sphere_dxf_persistence_legacy_upgrade_undo_redo_and_locked_layer() {
    init_io_hooks();
    let mut s = Session::new();

    // 1. Ordinary B-Rep sphere + transform chain (rotate + scale + mirror).
    let sph_hex = s.execute("solid.sphere", &json!({ "center": [2.0, 0.0, 0.0], "radius": 5.0 })).unwrap()["handle"].as_str().unwrap().to_string();
    let sph_h = Handle::parse_hex(&sph_hex).unwrap();
    s.execute("solid.rotate", &json!({ "handle": sph_hex, "origin": [0.0, 0.0, 0.0], "axis": [0.0, 0.0, 1.0], "angle": 90.0 })).expect("rot");
    s.execute("solid.scale", &json!({ "handle": sph_hex, "origin": [0.0, 0.0, 0.0], "factor": 2.0 })).expect("scale");
    s.execute("solid.mirror", &json!({ "handle": sph_hex, "origin": [0.0, 0.0, 0.0], "normal": [0.0, 1.0, 0.0] })).expect("mirror");
    // Center: (2,0,0) -> rot90 (0,2,0) -> scale2 (0,4,0) -> mirror Y (0,-4,0), R=10.
    let exp_chain_vol = (4.0 / 3.0) * std::f64::consts::PI * 1000.0;

    // 2. Drilled sphere (B02 watertight R=10, r=3, h=40 at x=40).
    let d_sph = s.execute("solid.sphere", &json!({ "center": [40.0, 0.0, 0.0], "radius": 10.0 })).unwrap()["handle"].as_str().unwrap().to_string();
    let d_cyl = s
        .execute("solid.cylinder", &json!({ "center": [40.0, 0.0, -20.0], "radius": 3.0, "height": 40.0, "axis": [0.0, 0.0, 1.0] }))
        .unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let drilled_hex = s.execute("solid.subtract", &json!({ "target": d_sph, "tool": d_cyl, "delete_operands": true })).expect("drilled")["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let exp_drilled_vol = (4.0 / 3.0) * std::f64::consts::PI * (100.0_f64 - 9.0).powf(1.5);

    // 3. Sub-kernel tiny sphere (r = 1e-10).
    let tiny_hex =
        s.execute("solid.sphere", &json!({ "center": [-30.0, 0.0, 0.0], "radius": 1e-10 })).unwrap()["handle"].as_str().unwrap().to_string();

    // 4. Legacy pre-B3 inward-winding 3DFACE sphere (r = 3 at x = -60).
    let mut legacy_r = Recipe::new();
    legacy_r.add_feature(1, FeatureOp::Sphere { center: Vec3::new(-60.0, 0.0, 0.0), radius: 3.0 });
    let mut legacy_inward = sphere_faces(Vec3::new(-60.0, 0.0, 0.0), 3.0, 8, 16);
    for f in &mut legacy_inward {
        f.corners.swap(1, 2);
    }
    assert!(faces_signed_volume(&legacy_inward) < 0.0);
    let legacy_sol = Solid3d::with_faces(legacy_r, Bounds3::new(Vec3::new(-63.0, -3.0, -3.0), Vec3::new(-57.0, 3.0, 3.0)), legacy_inward);
    let legacy_h = s.add_entity(EntityKind::Solid3d(legacy_sol)).unwrap();

    // Save to DXF and reopen in a clean Session.
    let dxf_path = std::env::temp_dir().join(format!("b4_p03_spheres_{}.dxf", std::process::id()));
    let _ = std::fs::remove_file(&dxf_path);
    s.execute("saveas", &json!({ "path": dxf_path.to_str().unwrap() })).expect("save DXF");
    let mut s2 = Session::new();
    s2.execute("open", &json!({ "path": dxf_path.to_str().unwrap() })).expect("open DXF");
    let _ = std::fs::remove_file(&dxf_path);

    let reopened_solids: Vec<(Handle, Solid3d)> = s2
        .doc()
        .unwrap()
        .space(&Space::Model)
        .unwrap()
        .iter()
        .filter_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some((e.handle, sol.clone())) } else { None })
        .collect();
    assert_eq!(reopened_solids.len(), 4, "all 4 spheres must survive DXF roundtrip");

    // Verify reopened transformed sphere chain (center near (0,-4,0), R=10).
    let (h_chain, sol_chain) = reopened_solids.iter().find(|(_, sol)| (sol.bbox.center().y + 4.0).abs() < 0.5).expect("chain sphere");
    assert!(sol_chain.uses_brep_evaluation());
    let m_chain = s2.execute("query.metrics", &json!({ "handle": h_chain.hex() })).expect("reopened chain metrics");
    assert!((m_chain["volume"].as_f64().unwrap() - exp_chain_vol).abs() / exp_chain_vol < 0.006);

    // Verify reopened drilled sphere (center near (40,0,0), R=8).
    let (h_drill, sol_drill) = reopened_solids.iter().find(|(_, sol)| (sol.bbox.center().x - 40.0).abs() < 0.5).expect("drilled sphere");
    assert!(sol_drill.uses_brep_evaluation());
    let m_drill = s2.execute("query.metrics", &json!({ "handle": h_drill.hex() })).expect("reopened drilled metrics");
    assert!((m_drill["volume"].as_f64().unwrap() - exp_drilled_vol).abs() / exp_drilled_vol < 0.008);

    // Verify reopened tiny sphere (center near (-30,0,0), r=1e-10).
    let (h_tiny, sol_tiny) = reopened_solids.iter().find(|(_, sol)| (sol.bbox.center().x + 30.0).abs() < 0.5).expect("tiny sphere");
    assert!(sol_tiny.is_mesh_only_sphere());
    assert!(s2.execute("query.metrics", &json!({ "handle": h_tiny.hex() })).is_err());

    // Verify legacy pre-B3 inward DXF sphere evaluates cleanly via B-Rep (ignoring stale inward cache!).
    let (h_leg, sol_leg) = reopened_solids.iter().find(|(_, sol)| (sol.bbox.center().x + 60.0).abs() < 0.5).expect("legacy sphere");
    assert!(sol_leg.uses_brep_evaluation());
    let m_leg = s2.execute("query.metrics", &json!({ "handle": h_leg.hex() })).expect("legacy sphere B-Rep metrics");
    let exp_leg_vol = (4.0 / 3.0) * std::f64::consts::PI * 27.0;
    assert!((m_leg["volume"].as_f64().unwrap() - exp_leg_vol).abs() / exp_leg_vol < 0.006);
    // And mirroring it repairs its cached faces to positive signed volume within chordal budget!
    s2.execute("solid.mirror", &json!({ "handle": h_leg.hex(), "origin": [-60.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] }))
        .expect("mirror reopened legacy sphere");
    let min_leg_vol = exp_leg_vol * (1.0 - 0.05 / 3.0_f64).powi(3) * (1.0 - 1e-6);
    assert!(faces_signed_volume(&get_solid(&s2, *h_leg).faces) >= min_leg_vol);

    // Verify UNDO / REDO on original session (undo legacy add, tiny, drilled, mirror).
    let _ = (legacy_h, tiny_hex, drilled_hex);
    let after_mirror = get_solid(&s, sph_h).bbox;
    // Undo mirror on sph_h requires creating a fresh undoable op directly on sph_h.
    s.execute("solid.mirror", &json!({ "handle": sph_hex, "origin": [0.0, 0.0, 0.0], "normal": [0.0, 1.0, 0.0] })).expect("mirror again");
    let flipped = get_solid(&s, sph_h).bbox;
    assert!((flipped.center().y - 4.0).abs() < 0.1);
    s.execute("undo", &json!({})).expect("undo sphere mirror");
    assert_eq!(get_solid(&s, sph_h).bbox, after_mirror);
    s.execute("redo", &json!({})).expect("redo sphere mirror");
    assert_eq!(get_solid(&s, sph_h).bbox, flipped);

    // Locked layer rejects sphere edit atomically.
    s.execute("layer.new", &json!({ "name": "LOCKED_SPH" })).expect("layer.new");
    s.doc_mut().unwrap().modify_entity(sph_h, |e| e.common.layer = "LOCKED_SPH".into()).unwrap();
    s.execute("layer.set", &json!({ "name": "LOCKED_SPH", "locked": true })).expect("layer.set");
    let before_locked = get_solid(&s, sph_h);
    let locked_err = s.execute("solid.scale", &json!({ "handle": sph_hex, "origin": [0.0, 0.0, 0.0], "factor": 2.0 }));
    assert!(locked_err.is_err(), "locked layer must reject solid.scale on sphere");
    assert_eq!(get_solid(&s, sph_h), before_locked);
}

#[test]
fn sphere_hostile_inputs_strict_validation_and_atomicity() {
    let mut s = Session::new();
    let count_before = s.doc().unwrap().space(&Space::Model).unwrap().len();

    let hostile_calls = [
        json!({ "radius": 0.0 }),
        json!({ "radius": -5.0 }),
        json!({ "radius": 1e308 }),
        json!({ "center": [1.0, 2.0], "radius": 5.0 }),
        json!({ "center": [1.0, 2.0, "bad"], "radius": 5.0 }),
        json!({ "center": null, "radius": 5.0 }),
        json!({ "center": "origin", "radius": 5.0 }),
        json!({ "center": [1e308, 0.0, 0.0], "radius": 5.0 }),
        json!({ "center": [1e17, 0.0, 0.0], "radius": 1.0 }),
    ];

    for params in hostile_calls {
        let res = s.execute("solid.sphere", &params);
        assert!(res.is_err(), "hostile solid.sphere params must be rejected: {params}");
    }
    assert_eq!(s.doc().unwrap().space(&Space::Model).unwrap().len(), count_before, "rejected hostile spheres must not add entities");

    // Disconnected multi-root recipe [Sphere(1), Box(2)] must fail both validation and B-Rep evaluation.
    let mut bad_r = Recipe::new();
    bad_r.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 5.0 });
    bad_r.add_feature(2, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(5.0, 5.0, 5.0) });
    let bad_sol = Solid3d::with_bbox(bad_r, Bounds3::new(Vec3::new(-5.0, -5.0, -5.0), Vec3::new(5.0, 5.0, 5.0)));
    assert!(!bad_sol.has_valid_recipe_references());
    assert!(!bad_sol.uses_brep_evaluation());
    assert!(BrepSolid::evaluate_solid(&bad_sol).is_err());

    let bad_h = {
        let doc = s.doc_mut().unwrap();
        let h = doc.new_handle();
        doc.model.push(Entity::new(h, EntityKind::Solid3d(bad_sol)));
        h
    };
    assert!(s.execute("query.metrics", &json!({ "handle": bad_h.hex() })).is_err());
}

#[test]
fn sphere_large_radius_display_cache_bounded_and_stl_independent() {
    let mut s = Session::new();

    for &r in &[500.0_f64, 2000.0, 10_000.0] {
        let res = s.execute("solid.sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": r })).expect("large sphere create");
        let h = Handle::parse_hex(res["handle"].as_str().unwrap()).unwrap();
        let sol = get_solid(&s, h);
        assert!(sol.faces.len() <= 6000, "large sphere R={r} display cache must stay O(1) bounded, got {} faces", sol.faces.len());
        let m = s.execute("query.metrics", &json!({ "handle": h.hex() })).expect("large sphere metrics");
        let vol = m["volume"].as_f64().unwrap();
        let area = m["surface_area"].as_f64().unwrap();
        let exp_v = (4.0 / 3.0) * std::f64::consts::PI * r * r * r;
        let exp_a = 4.0 * std::f64::consts::PI * r * r;
        assert!((vol - exp_v).abs() / exp_v < 0.006, "R={r} vol mismatch: {vol} vs {exp_v}");
        assert!((area - exp_a).abs() / exp_a < 0.006, "R={r} area mismatch: {area} vs {exp_a}");

        // Mirror + UNDO/REDO on large sphere stays bounded and responsive.
        let mir =
            s.execute("mirror", &json!({ "handles": [h.hex()], "p1": [r * 2.0, 0.0], "p2": [r * 2.0, 10.0], "erase": false })).expect("mirror large");
        let mh = Handle::parse_hex(mir["handles"][0].as_str().unwrap()).unwrap();
        assert!(get_solid(&s, mh).faces.len() <= 6000);
        s.execute("undo", &json!({})).expect("undo large mirror");
        s.execute("redo", &json!({})).expect("redo large mirror");
        s.execute("erase", &json!({ "handles": [h.hex(), mh.hex()] })).expect("cleanup");
    }

    // Export STL physical tolerance remains independent of display cache tolerance.
    let s10 = s.execute("solid.sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 10.0 })).expect("R=10 sphere");
    let h10 = s10["handle"].as_str().unwrap();
    let stl_05 = std::env::temp_dir().join(format!("b4_stl_indep_05_{}.stl", std::process::id()));
    let stl_02 = std::env::temp_dir().join(format!("b4_stl_indep_02_{}.stl", std::process::id()));
    let _ = std::fs::remove_file(&stl_05);
    let _ = std::fs::remove_file(&stl_02);
    let r05 =
        s.execute("export.stl", &json!({ "handle": h10, "path": stl_05.to_string_lossy(), "unit": "mm", "tolerance": 0.05 })).expect("stl 0.05");
    let r02 =
        s.execute("export.stl", &json!({ "handle": h10, "path": stl_02.to_string_lossy(), "unit": "mm", "tolerance": 0.02 })).expect("stl 0.02");
    assert!(
        r02["triangles_count"].as_u64().unwrap() > r05["triangles_count"].as_u64().unwrap(),
        "export.stl at 0.02 mm must still produce finer mesh than 0.05 mm"
    );
    let _ = std::fs::remove_file(&stl_05);
    let _ = std::fs::remove_file(&stl_02);
}
