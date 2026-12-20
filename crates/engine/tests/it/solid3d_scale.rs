//! Integration tests for uniform positive 3D solid scaling (`SCALE`, `solid.scale`, `MOCORO`, `ALIGN`).
//!
//! Covers geometric oracles (dimensions × s, surface area × s², volume × s³), non-origin 3D base
//! points, interactive Reference/Copy/preview/pick, UNDO/REDO, DXF roundtrip, boolean remapping on
//! both target and tool plus scaling already-booleaned bodies, spheres (ordinary and radius 1e-10),
//! locked layers, mixed selections, and hostile/edge inputs.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cadcraft_brep::BrepSolid;
use cadcraft_doc::{Bounds3, Entity, EntityKind, FeatureOp, Handle, Recipe, Solid3d, Solid3dStatus, Space};
use cadcraft_engine::cmd::file::{IoHooks, set_io};
use cadcraft_engine::{Session, prompt::Input};
use cadcraft_geom::{Mat3, Vec2, Vec3};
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

fn face_bbox_of(sol: &Solid3d) -> Bounds3 {
    let mut bb = Bounds3::EMPTY;
    for f in &sol.faces {
        for c in &f.corners {
            assert!(c.is_finite(), "non-finite face corner: {c:?}");
            bb.add_point(*c);
        }
    }
    bb
}

fn faces_surface_area(sol: &Solid3d) -> f64 {
    let mut area = 0.0;
    for f in &sol.faces {
        let [p0, p1, p2, p3] = f.corners;
        area += 0.5 * (p1 - p0).cross(p2 - p0).len();
        if (p3 - p2).len() > 1e-15 {
            area += 0.5 * (p2 - p0).cross(p3 - p0).len();
        }
    }
    area
}

fn assert_bbox_near(actual: Bounds3, exp_min: [f64; 3], exp_max: [f64; 3], tol: f64) {
    assert!((actual.min.x - exp_min[0]).abs() <= tol, "min.x: got {}, expected {} (tol={tol})", actual.min.x, exp_min[0]);
    assert!((actual.min.y - exp_min[1]).abs() <= tol, "min.y: got {}, expected {} (tol={tol})", actual.min.y, exp_min[1]);
    assert!((actual.min.z - exp_min[2]).abs() <= tol, "min.z: got {}, expected {} (tol={tol})", actual.min.z, exp_min[2]);
    assert!((actual.max.x - exp_max[0]).abs() <= tol, "max.x: got {}, expected {} (tol={tol})", actual.max.x, exp_max[0]);
    assert!((actual.max.y - exp_max[1]).abs() <= tol, "max.y: got {}, expected {} (tol={tol})", actual.max.y, exp_max[1]);
    assert!((actual.max.z - exp_max[2]).abs() <= tol, "max.z: got {}, expected {} (tol={tol})", actual.max.z, exp_max[2]);
}

/// Asymmetric reference box B: (2,4,6) -> (10,10,10), size (8,6,4), A=208, V=192.
fn create_box_b(s: &mut Session) -> (String, Handle) {
    let res = s.execute("solid.box", &json!({ "origin": [2.0, 4.0, 6.0], "size": [8.0, 6.0, 4.0] })).expect("create box B");
    let hex = res["handle"].as_str().expect("handle").to_string();
    let h = Handle::parse_hex(&hex).expect("parse handle");
    (hex, h)
}

#[test]
fn scale_command_scales_solid3d_geometry_mesh_and_bbox() {
    // C01 + C02 + C03: SCALE JSON 2D base [0,0], 3D base P=(4,2,10), and solid.scale s=0.5.
    let mut s = Session::new();
    let (hex1, h1) = create_box_b(&mut s);

    // C01: SCALE JSON with 2D base [0, 0] -> defaults z=0, bbox (4,8,12) to (20,20,20), A=832, V=1536.
    s.execute("scale", &json!({ "handles": [hex1], "base": [0.0, 0.0], "factor": 2.0 })).expect("C01 scale");
    let sol1 = get_solid(&s, h1);
    assert_eq!(sol1.status, Solid3dStatus::Evaluated);
    assert_bbox_near(sol1.bbox, [4.0, 8.0, 12.0], [20.0, 20.0, 20.0], 1e-7);
    assert_eq!(sol1.bbox, face_bbox_of(&sol1), "entity bbox must equal persisted face bbox");
    let metrics1 = s.execute("query.metrics", &json!({ "handle": hex1 })).expect("metrics1");
    assert!((metrics1["volume"].as_f64().unwrap() - 1536.0).abs() <= 1e-8 * 1536.0);
    assert!((metrics1["surface_area"].as_f64().unwrap() - 832.0).abs() <= 1e-8 * 832.0);

    // C02: SCALE JSON with 3D base P=(4,2,10), s=2 -> bbox (0,6,2) to (16,18,10), z=10 fixed.
    let (hex2, h2) = create_box_b(&mut s);
    s.execute("scale", &json!({ "handles": [hex2], "base": [4.0, 2.0, 10.0], "factor": 2.0 })).expect("C02 scale 3D base");
    let sol2 = get_solid(&s, h2);
    assert_bbox_near(sol2.bbox, [0.0, 6.0, 2.0], [16.0, 18.0, 10.0], 1e-7);
    assert!(matches!(
        sol2.recipe.features.last().map(|f| &f.op),
        Some(FeatureOp::Scale { target_id: 1, origin, factor })
            if origin.near(Vec3::new(4.0, 2.0, 10.0), 1e-12) && (*factor - 2.0).abs() < 1e-12
    ));
    let eval2 = BrepSolid::evaluate_solid(&sol2).expect("eval C02");
    assert!((eval2.volume().unwrap() - 1536.0).abs() <= 1e-8 * 1536.0);
    assert!((eval2.surface_area().unwrap() - 832.0).abs() <= 1e-8 * 832.0);

    // C03: solid.scale with 3D origin P=(4,2,10), s=0.5 -> bbox (3,3,8) to (7,6,10), A=52, V=24.
    let (hex3, h3) = create_box_b(&mut s);
    let resp3 = s.execute("solid.scale", &json!({ "handle": hex3, "origin": [4.0, 2.0, 10.0], "factor": 0.5 })).expect("C03 solid.scale");
    assert_eq!(resp3["status"], "ok");
    let sol3 = get_solid(&s, h3);
    assert_bbox_near(sol3.bbox, [3.0, 3.0, 8.0], [7.0, 6.0, 10.0], 1e-7);
    assert_eq!(sol3.bbox, face_bbox_of(&sol3));
    let metrics3 = s.execute("query.metrics", &json!({ "handle": hex3 })).expect("metrics3");
    assert!((metrics3["volume"].as_f64().unwrap() - 24.0).abs() <= 1e-8 * 24.0);
    assert!((metrics3["surface_area"].as_f64().unwrap() - 52.0).abs() <= 1e-8 * 52.0);
}

#[test]
fn interactive_scale_3d_base_reference_copy_preview_and_pick() {
    // C04, C05, C06: interactive SCALE with 3D base P=(4,2,10), Reference + Copy, preview + point pick + select pick.
    let pivot = Vec3::new(4.0, 2.0, 10.0);

    // C04: typed factor 2 with Input::Point3(P) preserves P.z = 10.
    let mut s = Session::new();
    let (_hex, h) = create_box_b(&mut s);
    s.set_selection(vec![h]);
    s.cmdline("SCALE").expect("start scale");
    s.input(Input::Point3(pivot)).expect("3D base");
    s.cmdline("2").expect("factor 2");
    assert!(s.running.is_none());
    assert_bbox_near(get_solid(&s, h).bbox, [0.0, 6.0, 2.0], [16.0, 18.0, 10.0], 1e-7);

    // C05a: SCALE Reference (numeric 8 -> 4) with Copy -> original intact, copy has C03 bbox.
    let mut s = Session::new();
    let (_hex, h) = create_box_b(&mut s);
    let orig = get_solid(&s, h);
    s.set_selection(vec![h]);
    s.cmdline("SCALE").expect("start scale");
    s.input(Input::Point3(pivot)).expect("base P");
    s.cmdline("Copy").expect("copy kw");
    s.cmdline("Reference").expect("ref kw");
    s.cmdline("8").expect("ref len 8");
    s.cmdline("4").expect("new len 4");
    assert!(s.running.is_none());
    let doc = s.doc().expect("doc");
    assert_eq!(doc.model.len(), 2);
    let copy_h = doc.model.handles().into_iter().find(|&id| id != h).expect("copy handle");
    assert_eq!(get_solid(&s, h), orig, "original must remain intact under Copy");
    assert_bbox_near(get_solid(&s, copy_h).bbox, [3.0, 3.0, 8.0], [7.0, 6.0, 10.0], 1e-7);

    // C05b: SCALE Reference by two points (4,2,10)->(12,2,10) (len 8) and new point (8,2,10) (len 4) -> factor 0.5, NOT 4!
    // Also verify Reference preview matches confirmed result.
    let mut s = Session::new();
    let (_hex, h) = create_box_b(&mut s);
    s.set_selection(vec![h]);
    s.cmdline("SCALE").expect("start scale");
    s.input(Input::Point3(pivot)).expect("base P");
    s.cmdline("Reference").expect("ref kw");
    s.input(Input::Point3(Vec3::new(4.0, 2.0, 10.0))).expect("ref p1");
    s.input(Input::Point3(Vec3::new(12.0, 2.0, 10.0))).expect("ref p2");
    let ref_preview = s.preview(Vec2::new(8.0, 2.0));
    let ref_prev_sol = ref_preview
        .iter()
        .find_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some(sol) } else { None })
        .expect("Reference preview must include scaled Solid3d");
    assert_bbox_near(ref_prev_sol.bbox, [3.0, 3.0, 8.0], [7.0, 6.0, 10.0], 1e-7);
    s.input(Input::Point3(Vec3::new(8.0, 2.0, 10.0))).expect("new point");
    assert!(s.running.is_none());
    assert_bbox_near(get_solid(&s, h).bbox, [3.0, 3.0, 8.0], [7.0, 6.0, 10.0], 1e-7);

    // C06: SCALE by point (6,2,10) -> dist 2 from P=(4,2,10) -> preview matches G02, commit matches G02, pick updated!
    let mut s = Session::new();
    let (_hex, h) = create_box_b(&mut s);
    let orig = get_solid(&s, h);
    s.set_selection(vec![h]);
    s.cmdline("SCALE").expect("start scale");
    s.input(Input::Point3(pivot)).expect("base P");
    let preview = s.preview(Vec2::new(6.0, 2.0));
    let prev_sol = preview
        .iter()
        .find_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some(sol) } else { None })
        .expect("SCALE preview must include scaled Solid3d");
    assert_bbox_near(prev_sol.bbox, [0.0, 6.0, 2.0], [16.0, 18.0, 10.0], 1e-7);
    assert_eq!(get_solid(&s, h), orig, "preview must not mutate document");
    s.input(Input::Point3(Vec3::new(6.0, 2.0, 10.0))).expect("confirm by point");
    assert!(s.running.is_none());
    assert_bbox_near(get_solid(&s, h).bbox, [0.0, 6.0, 2.0], [16.0, 18.0, 10.0], 1e-7);

    let doc = s.doc().expect("doc");
    assert_eq!(cadcraft_engine::select::pick(doc, &Space::Model, Vec2::new(0.0, 14.0), 0.1), Some(h));
    assert_eq!(cadcraft_engine::select::pick(doc, &Space::Model, Vec2::new(10.0, 5.0), 0.1), None);
}

#[test]
fn mocoro_and_align_scale_solid3d_with_exact_geometry() {
    // C07: MOCORO JSON with base=(4,2), ops=[{scale: 2.0}] on box B -> base (4,2,0), bbox (0,6,12)..(16,18,20).
    let mut s = Session::new();
    let (hex, h) = create_box_b(&mut s);
    s.execute("mocoro", &json!({ "handles": [hex], "base": [4.0, 2.0], "ops": [{ "scale": 2.0 }] })).expect("mocoro scale");
    let sol = get_solid(&s, h);
    assert_bbox_near(sol.bbox, [0.0, 6.0, 12.0], [16.0, 18.0, 20.0], 1e-6);
    let eval = BrepSolid::evaluate_solid(&sol).expect("eval mocoro scaled");
    assert!((eval.volume().unwrap() - 1536.0).abs() <= 1e-7 * 1536.0);
    assert!((eval.surface_area().unwrap() - 832.0).abs() <= 1e-7 * 832.0);

    // C08: ALIGN JSON with scale=true on 40×20×10 box at origin:
    // s1=(0,0), s2=(40,0), d1=(100,50), d2=(100,130) -> p' = (100,50,0) + 2 * Rz(pi/2) * p
    // -> bbox (60,50,0) to (100,130,20), V=64000, A=11200.
    let mut s = Session::new();
    let res = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [40.0, 20.0, 10.0] })).expect("box");
    let hex_a = res["handle"].as_str().expect("handle").to_string();
    let h_a = Handle::parse_hex(&hex_a).expect("handle");
    s.execute(
        "align",
        &json!({
            "handles": [hex_a],
            "s1": [0.0, 0.0],
            "d1": [100.0, 50.0],
            "s2": [40.0, 0.0],
            "d2": [100.0, 130.0],
            "scale": true
        }),
    )
    .expect("align scale");
    let aligned = get_solid(&s, h_a);
    assert_bbox_near(aligned.bbox, [60.0, 50.0, 0.0], [100.0, 130.0, 20.0], 1e-6);
    let eval_a = BrepSolid::evaluate_solid(&aligned).expect("eval aligned");
    assert!((eval_a.volume().unwrap() - 64_000.0).abs() <= 1e-7 * 64_000.0);
    assert!((eval_a.surface_area().unwrap() - 11_200.0).abs() <= 1e-7 * 11_200.0);
}

#[test]
fn undo_redo_and_dxf_roundtrip_preserve_scaled_solids() {
    // C09: UNDO/REDO full entity + recipe + Copy handle verification.
    let mut s = Session::new();
    let (hex, h) = create_box_b(&mut s);
    let orig = get_solid(&s, h);

    s.execute("scale", &json!({ "handles": [hex], "base": [4.0, 2.0, 10.0], "factor": 2.0 })).expect("scale");
    let scaled = get_solid(&s, h);
    assert_bbox_near(scaled.bbox, [0.0, 6.0, 2.0], [16.0, 18.0, 10.0], 1e-7);

    s.execute("undo", &json!({})).expect("undo");
    assert_eq!(get_solid(&s, h), orig, "UNDO must restore exact Solid3d recipe, faces, and bbox");

    s.execute("redo", &json!({})).expect("redo");
    assert_eq!(get_solid(&s, h), scaled, "REDO must restore exact scaled Solid3d");

    // Copy variant UNDO/REDO: copy handle disappears on UNDO and returns on REDO.
    let copy_res = s.execute("scale", &json!({ "handles": [hex], "base": [4.0, 2.0, 10.0], "factor": 0.5, "copy": true })).expect("scale copy");
    let copy_h = Handle::parse_hex(copy_res["handles"][0].as_str().unwrap()).unwrap();
    let copy_sol = get_solid(&s, copy_h);
    assert_eq!(s.doc().unwrap().model.len(), 2);
    s.execute("undo", &json!({})).expect("undo copy");
    assert_eq!(s.doc().unwrap().model.len(), 1);
    assert!(s.doc().unwrap().entity(copy_h).is_none());
    s.execute("redo", &json!({})).expect("redo copy");
    assert_eq!(s.doc().unwrap().model.len(), 2);
    assert_eq!(get_solid(&s, copy_h), copy_sol);

    // C10a: DXF save/reopen roundtrip for planar scaled box (1e-7 tolerance).
    init_io_hooks();
    let mut s_box = Session::new();
    let (bhex, bh) = create_box_b(&mut s_box);
    s_box.execute("solid.scale", &json!({ "handle": bhex, "origin": [4.0, 2.0, 10.0], "factor": 2.0 })).expect("scale box");
    let live_box = get_solid(&s_box, bh);
    let tmp_box = std::env::temp_dir().join(format!("cadcraft-b2-scaled-box-{}.dxf", std::process::id()));
    s_box.execute("saveas", &json!({ "path": tmp_box.to_string_lossy() })).expect("saveas box");
    s_box.execute("close", &json!({})).expect("close box");
    s_box.execute("open", &json!({ "path": tmp_box.to_string_lossy() })).expect("open box");
    let _ = std::fs::remove_file(&tmp_box);
    let reopened_bh = s_box.doc().unwrap().model.handles()[0];
    let reopened_box = get_solid(&s_box, reopened_bh);
    assert_eq!(reopened_box.recipe, live_box.recipe);
    assert_bbox_near(reopened_box.bbox, [0.0, 6.0, 2.0], [16.0, 18.0, 10.0], 1e-7);
    let eval_b = BrepSolid::evaluate_solid(&reopened_box).expect("re-eval box after DXF");
    assert!((eval_b.volume().unwrap() - 1536.0).abs() <= 1e-8 * 1536.0);

    // C10b: DXF save/reopen roundtrip for curved oblique cylinder G04 (s=2.5).
    let mut s_cyl = Session::new();
    let cyl_res = s_cyl
        .execute("solid.cylinder", &json!({ "center": [3.0, -2.0, 5.0], "radius": 10.0, "height": 17.0, "axis": [1.0, 2.0, 2.0] }))
        .expect("oblique cyl");
    let chex = cyl_res["handle"].as_str().unwrap().to_string();
    let ch = Handle::parse_hex(&chex).unwrap();
    s_cyl.execute("solid.scale", &json!({ "handle": chex, "origin": [2.0, 1.0, 7.0], "factor": 2.5 })).expect("scale G04");
    let live_cyl = get_solid(&s_cyl, ch);
    let tmp_cyl = std::env::temp_dir().join(format!("cadcraft-b2-scaled-cyl-{}.dxf", std::process::id()));
    s_cyl.execute("saveas", &json!({ "path": tmp_cyl.to_string_lossy() })).expect("saveas cyl");
    s_cyl.execute("close", &json!({})).expect("close cyl");
    s_cyl.execute("open", &json!({ "path": tmp_cyl.to_string_lossy() })).expect("open cyl");
    let _ = std::fs::remove_file(&tmp_cyl);
    let reopened_ch = s_cyl.doc().unwrap().model.handles()[0];
    let reopened_cyl = get_solid(&s_cyl, reopened_ch);
    assert_eq!(reopened_cyl.recipe, live_cyl.recipe);
    assert_bbox_near(
        reopened_cyl.bbox,
        [live_cyl.bbox.min.x, live_cyl.bbox.min.y, live_cyl.bbox.min.z],
        [live_cyl.bbox.max.x, live_cyl.bbox.max.y, live_cyl.bbox.max.z],
        1e-5,
    );
    let eval_c = BrepSolid::evaluate_solid(&reopened_cyl).expect("re-eval cyl after DXF");
    let exp_vol = std::f64::consts::PI * 25.0 * 25.0 * 42.5;
    let vol_budget = exp_vol * (1.0 - (1.0 - 0.02 / 25.0_f64).powi(2)) + 1e-8 * exp_vol;
    assert!((eval_c.volume().unwrap() - exp_vol).abs() <= vol_budget);
}

#[test]
fn sphere_ordinary_and_tiny_scale_preserve_evaluated_geometry() {
    // C11: sphere center (2,4,6), r=3, solid.scale origin P=(4,2,10), s=2 -> center (0,6,2), r'=6, area ratio 4.
    let mut s = Session::new();
    let res = s.execute("solid.sphere", &json!({ "center": [2.0, 4.0, 6.0], "radius": 3.0 })).expect("sphere");
    let hex = res["handle"].as_str().unwrap().to_string();
    let h = Handle::parse_hex(&hex).unwrap();

    if super::solid3d_fixtures::occt_active() {
        // Under OCCT the sphere is a real B-rep: the scale command re-evaluates
        // through the OCCT kernel (it would fail loudly otherwise) and keeps
        // exact kernel bounds; verify the scale ratios through query.metrics
        // (analytical fast path for simple primitives) instead of the Truck
        // mesh-proxy representation assertions below.
        let m_before = s.execute("query.metrics", &json!({ "handle": hex })).expect("metrics before");
        let v0 = m_before["volume"].as_f64().unwrap();
        let a0 = m_before["surfaceArea"].as_f64().unwrap();
        s.execute("solid.scale", &json!({ "handle": hex, "origin": [4.0, 2.0, 10.0], "factor": 2.0 })).expect("scale sphere");
        let scaled = get_solid(&s, h);
        assert_eq!(scaled.status, Solid3dStatus::Evaluated);
        assert!(!scaled.faces.is_empty());
        assert_bbox_near(scaled.bbox, [-6.0, 0.0, -4.0], [6.0, 12.0, 8.0], 1e-6);
        let m_after = s.execute("query.metrics", &json!({ "handle": hex })).expect("metrics after");
        let v1 = m_after["volume"].as_f64().unwrap();
        let a1 = m_after["surfaceArea"].as_f64().unwrap();
        assert!((v1 / v0 - 8.0).abs() <= 1e-9 * 8.0, "kernel volume ratio must be 8, got {}", v1 / v0);
        assert!((a1 / a0 - 4.0).abs() <= 1e-9 * 4.0, "kernel area ratio must be 4, got {}", a1 / a0);

        // C12 under OCCT: sub-precision geometry (r=1e-10, below OCCT's own
        // confusion tolerance) may succeed or fail cleanly; either way the
        // document must stay consistent (no panic, no partial mutation).
        let tiny_h = super::solid3d_fixtures::legacy_tiny_sphere(&mut s);
        let tiny_hex = tiny_h.hex();
        let before = get_solid(&s, tiny_h);
        match s.execute("solid.scale", &json!({ "handle": tiny_hex, "origin": [0.0, 0.0, 0.0], "factor": 0.4 })) {
            Ok(_) => {
                let tiny = get_solid(&s, tiny_h);
                assert!(tiny.bbox.is_finite(), "scaled tiny sphere bbox must be finite");
                assert!(!tiny.faces.is_empty() || tiny.status != Solid3dStatus::Evaluated);
            }
            Err(_) => {
                assert_eq!(get_solid(&s, tiny_h), before, "failed tiny scale must leave the entity intact");
            }
        }
        return;
    }

    let area_before = faces_surface_area(&get_solid(&s, h));

    s.execute("solid.scale", &json!({ "handle": hex, "origin": [4.0, 2.0, 10.0], "factor": 2.0 })).expect("scale sphere");
    let scaled = get_solid(&s, h);
    assert_eq!(scaled.status, Solid3dStatus::Evaluated);
    assert!(scaled.is_mesh_only_sphere());
    assert!(!scaled.faces.is_empty());
    let exp_center = Vec3::new(0.0, 6.0, 2.0);
    for f in &scaled.faces {
        for c in &f.corners {
            let d = (*c - exp_center).len();
            assert!((d - 6.0).abs() <= 1e-8 * 6.0, "sphere vertex radius mismatch: {d}");
        }
    }
    assert_bbox_near(scaled.bbox, [-6.0, 0.0, -4.0], [6.0, 12.0, 8.0], 1e-7);
    let area_after = faces_surface_area(&scaled);
    assert!((area_after / area_before - 4.0).abs() <= 1e-8 * 4.0, "sphere proxy area ratio must be 4, got {}", area_after / area_before);

    // C12: tiny valid sphere center (1e-9,0,0), r=1e-10, s=0.4 about origin -> center (4e-10,0,0), r'=4e-11.
    let tiny_h = super::solid3d_fixtures::legacy_tiny_sphere(&mut s);
    let tiny_hex = tiny_h.hex();
    s.execute("solid.scale", &json!({ "handle": tiny_hex, "origin": [0.0, 0.0, 0.0], "factor": 0.4 })).expect("scale tiny sphere");
    let tiny = get_solid(&s, tiny_h);
    assert_eq!(tiny.status, Solid3dStatus::Evaluated);
    assert!(tiny.is_mesh_only_sphere());
    let tiny_center = Vec3::new(4e-10, 0.0, 0.0);
    for f in &tiny.faces {
        for c in &f.corners {
            assert!(c.is_finite());
            let d = (*c - tiny_center).len();
            assert!((d - 4e-11).abs() <= 1e-8 * 4e-11, "tiny sphere vertex radius mismatch: {d}");
        }
    }
    let sz = tiny.bbox.size();
    assert!((sz.x - 8e-11).abs() <= 1e-17 && (sz.y - 8e-11).abs() <= 1e-17 && (sz.z - 8e-11).abs() <= 1e-17);
}

#[test]
fn locked_layer_and_mixed_selection_scale_semantics() {
    // C13: locked layer blocks SCALE in place & errors on solid.scale, allows SCALE Copy.
    let mut s = Session::new();
    let (hex, h) = create_box_b(&mut s);
    let orig = get_solid(&s, h);
    s.execute("layer.set", &json!({ "name": "0", "locked": true })).expect("lock layer 0");

    let in_place = s.execute("scale", &json!({ "handles": [hex], "base": [4.0, 2.0, 10.0], "factor": 2.0 })).expect("scale locked in place");
    assert_eq!(in_place["handles"].as_array().unwrap().len(), 0);
    assert_eq!(get_solid(&s, h), orig);

    assert!(s.execute("solid.scale", &json!({ "handle": hex, "origin": [4.0, 2.0, 10.0], "factor": 2.0 })).is_err());
    assert_eq!(get_solid(&s, h), orig);

    let copy_res =
        s.execute("scale", &json!({ "handles": [hex], "base": [4.0, 2.0, 10.0], "factor": 2.0, "copy": true })).expect("scale copy locked");
    let copy_h = Handle::parse_hex(copy_res["handles"][0].as_str().unwrap()).unwrap();
    assert_eq!(get_solid(&s, h), orig);
    assert_bbox_near(get_solid(&s, copy_h).bbox, [0.0, 6.0, 2.0], [16.0, 18.0, 10.0], 1e-7);

    // C14: mixed selection box B + planar line (5,3,0)->(7,3,0) with P=(4,2,10), s=2, preview + commit + single UNDO.
    let mut s = Session::new();
    let (_bhex, bh) = create_box_b(&mut s);
    let lres = s.execute("line", &json!({ "points": [[5.0, 3.0], [7.0, 3.0]] })).expect("line");
    let lh = Handle::parse_hex(lres["handles"][0].as_str().unwrap()).unwrap();
    let orig_box = get_solid(&s, bh);
    let orig_line = s.doc().unwrap().entity(lh).unwrap().kind.clone();

    s.set_selection(vec![bh, lh]);
    s.cmdline("SCALE").expect("start scale mixed");
    s.input(Input::Point3(Vec3::new(4.0, 2.0, 10.0))).expect("base P");
    let preview = s.preview(Vec2::new(6.0, 2.0));
    let p_box = preview.iter().find_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some(sol) } else { None }).expect("preview box");
    let p_line = preview.iter().find_map(|e| if let EntityKind::Line(l) = &e.kind { Some(l) } else { None }).expect("preview line");
    assert_bbox_near(p_box.bbox, [0.0, 6.0, 2.0], [16.0, 18.0, 10.0], 1e-7);
    assert!(p_line.a.near(Vec3::new(6.0, 4.0, -10.0), 1e-7) && p_line.b.near(Vec3::new(10.0, 4.0, -10.0), 1e-7));

    s.input(Input::Point3(Vec3::new(6.0, 2.0, 10.0))).expect("confirm mixed");
    assert!(s.running.is_none());
    assert_bbox_near(get_solid(&s, bh).bbox, [0.0, 6.0, 2.0], [16.0, 18.0, 10.0], 1e-7);
    let EntityKind::Line(confirmed_l) = &s.doc().unwrap().entity(lh).unwrap().kind else { panic!("expected Line") };
    assert!(confirmed_l.a.near(Vec3::new(6.0, 4.0, -10.0), 1e-7) && confirmed_l.b.near(Vec3::new(10.0, 4.0, -10.0), 1e-7));

    // Single UNDO restores both solid and line.
    s.execute("undo", &json!({})).expect("single undo");
    assert_eq!(get_solid(&s, bh), orig_box);
    assert_eq!(s.doc().unwrap().entity(lh).unwrap().kind, orig_line);
}

#[test]
fn boolean_subtract_with_scaled_target() {
    // B01: scaled target (50×50×25 * 2 = 100×100×50) subtracted by drill r=10, Z -5..55.
    let mut s = Session::new();
    let stock_hex =
        s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [50.0, 50.0, 25.0] })).unwrap()["handle"].as_str().unwrap().to_string();
    s.execute("solid.scale", &json!({ "handle": stock_hex, "origin": [0.0, 0.0, 0.0], "factor": 2.0 })).expect("scale target");
    let drill_hex = s
        .execute("solid.cylinder", &json!({ "center": [50.0, 50.0, -5.0], "radius": 10.0, "height": 60.0, "axis": [0.0, 0.0, 1.0] }))
        .unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let b01_res = s.execute("solid.subtract", &json!({ "target": stock_hex, "tool": drill_hex, "delete_operands": true })).expect("B01 subtract");
    let b01_h = Handle::parse_hex(b01_res["handle"].as_str().unwrap()).unwrap();
    let b01 = get_solid(&s, b01_h);
    assert!(
        b01.recipe.features.iter().any(|f| matches!(f.op, FeatureOp::Scale { target_id: 1, factor, .. } if (factor - 2.0).abs() < 1e-12)),
        "B01 must remap target Scale feature cleanly: {:?}",
        b01.recipe
    );
    let eval1 = BrepSolid::evaluate_solid(&b01).expect("eval B01");
    assert_eq!(eval1.boundaries_count(), 1);
    let mesh1 = eval1.triangulate(0.05).expect("mesh B01");
    let exp_vol = 500_000.0 - 5_000.0 * std::f64::consts::PI;
    let exp_area = 40_000.0 + 800.0 * std::f64::consts::PI;
    let vol_budget = (5_000.0 * std::f64::consts::PI) * (1.0 - (1.0 - 0.05 / 10.0_f64).powi(2)) + 1e-8 * exp_vol;
    let area_budget = (2.0 * 0.05 / 10.0) * (1_000.0 * std::f64::consts::PI + 200.0 * std::f64::consts::PI) + 1e-7 * exp_area;
    assert!((mesh1.signed_volume() - exp_vol).abs() <= vol_budget, "B01 vol {}", mesh1.signed_volume());
    assert!((mesh1.surface_area() - exp_area).abs() <= area_budget, "B01 area {}", mesh1.surface_area());
    let stl1 = mesh1.validate_for_stl(1e-5).expect("STL B01");
    assert_eq!(stl1.open_edges, 0);
    assert_eq!(stl1.non_manifold_edges, 0);
    assert!(stl1.consistent_orientation);
}

#[test]
fn boolean_subtract_with_scaled_tool_and_scaled_boolean_body() {
    // B02: scaled tool (base (25,25,-2.5), r=5, h=30 scaled by 2 from origin) subtracted from 100×100×50 stock.
    let exp_vol = 500_000.0 - 5_000.0 * std::f64::consts::PI;
    let exp_area = 40_000.0 + 800.0 * std::f64::consts::PI;
    let vol_budget = (5_000.0 * std::f64::consts::PI) * (1.0 - (1.0 - 0.05 / 10.0_f64).powi(2)) + 1e-8 * exp_vol;
    let area_budget = (2.0 * 0.05 / 10.0) * (1_000.0 * std::f64::consts::PI + 200.0 * std::f64::consts::PI) + 1e-7 * exp_area;

    let mut s = Session::new();
    let stock2 =
        s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [100.0, 100.0, 50.0] })).unwrap()["handle"].as_str().unwrap().to_string();
    let tool2 = s
        .execute("solid.cylinder", &json!({ "center": [25.0, 25.0, -2.5], "radius": 5.0, "height": 30.0, "axis": [0.0, 0.0, 1.0] }))
        .unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    s.execute("solid.scale", &json!({ "handle": tool2, "origin": [0.0, 0.0, 0.0], "factor": 2.0 })).expect("scale tool");
    let b02_res = s.execute("solid.subtract", &json!({ "target": stock2, "tool": tool2, "delete_operands": true })).expect("B02 subtract");
    let b02_h = Handle::parse_hex(b02_res["handle"].as_str().unwrap()).unwrap();
    let b02 = get_solid(&s, b02_h);
    assert!(
        b02.recipe
            .features
            .iter()
            .any(|f| f.id == 3 && matches!(f.op, FeatureOp::Scale { target_id: 2, factor, .. } if (factor - 2.0).abs() < 1e-12)),
        "B02 must remap tool Scale feature cleanly: {:?}",
        b02.recipe
    );
    let eval2 = BrepSolid::evaluate_solid(&b02).expect("eval B02");
    let mesh2 = eval2.triangulate(0.05).expect("mesh B02");
    assert!((mesh2.signed_volume() - exp_vol).abs() <= vol_budget);
    assert!((mesh2.surface_area() - exp_area).abs() <= area_budget);
    let stl2 = mesh2.validate_for_stl(1e-5).expect("STL B02");
    assert_eq!(stl2.open_edges, 0);
    assert_eq!(stl2.non_manifold_edges, 0);
    assert!(stl2.consistent_orientation);

    // B03: scale an ALREADY-BOOLEANED body (K14) by s=0.5 around P=(4,2,10) -> transforms intersection curves!
    let b02_hex = b02_h.hex();
    s.execute("solid.scale", &json!({ "handle": b02_hex, "origin": [4.0, 2.0, 10.0], "factor": 0.5 })).expect("B03 scale boolean body");
    let b03 = get_solid(&s, b02_h);
    assert_bbox_near(b03.bbox, [2.0, 1.0, 5.0], [52.0, 51.0, 30.0], 1e-6);
    let eval3 = BrepSolid::evaluate_solid(&b03).expect("eval B03");
    let mesh3 = eval3.triangulate(0.05).expect("mesh B03");
    let exp_vol3 = exp_vol / 8.0;
    let exp_area3 = exp_area / 4.0;
    let vol_budget3 = (5_000.0 * std::f64::consts::PI / 8.0) * (1.0 - (1.0 - 0.05 / 5.0_f64).powi(2)) + 1e-8 * exp_vol3;
    let area_budget3 = (2.0 * 0.05 / 5.0) * ((1_000.0 + 200.0) * std::f64::consts::PI / 4.0) + 1e-7 * exp_area3;
    assert!((mesh3.signed_volume() - exp_vol3).abs() <= vol_budget3, "B03 vol {}", mesh3.signed_volume());
    assert!((mesh3.surface_area() - exp_area3).abs() <= area_budget3, "B03 area {}", mesh3.surface_area());
    let stl3 = mesh3.validate_for_stl(1e-5).expect("STL B03");
    assert_eq!(stl3.open_edges, 0);
    assert_eq!(stl3.non_manifold_edges, 0);
    assert!(stl3.consistent_orientation);
}

#[test]
fn boolean_subtract_coplanar_scaled_tool_preserves_operands() {
    // B04: known coplanar boundary (scaled tool Z 0..50 exact coplanar) fails cleanly and preserves BOTH operands.
    let mut s = Session::new();
    let stock4 =
        s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [100.0, 100.0, 50.0] })).unwrap()["handle"].as_str().unwrap().to_string();
    let tool4 = s.execute("solid.cylinder", &json!({ "center": [25.0, 25.0, 0.0], "radius": 5.0, "height": 25.0, "axis": [0.0, 0.0, 1.0] })).unwrap()
        ["handle"]
        .as_str()
        .unwrap()
        .to_string();
    s.execute("solid.scale", &json!({ "handle": tool4, "origin": [0.0, 0.0, 0.0], "factor": 2.0 })).expect("scale coplanar tool");
    if super::solid3d_fixtures::occt_active() {
        // OCCT resolves the exact coplanar through-cut (Truck failed it
        // cleanly): success with the exact kernel volume, operands replaced.
        let res = s
            .execute("solid.subtract", &json!({ "target": stock4, "tool": tool4, "delete_operands": true }))
            .expect("OCCT coplanar subtraction succeeds");
        let m = s.execute("query.metrics", &json!({ "handle": res["handle"].as_str().unwrap() })).expect("metrics");
        let expected = 100.0 * 100.0 * 50.0 - std::f64::consts::PI * 10.0 * 10.0 * 50.0;
        let volume = m["volume"].as_f64().expect("volume");
        assert!((volume - expected).abs() <= 1e-9 * expected, "kernel volume {volume} vs expected {expected}");
        assert_eq!(s.doc().unwrap().model.len(), 1, "B04 operands replaced by the result under OCCT");
        return;
    }
    let err4 = s.execute("solid.subtract", &json!({ "target": stock4, "tool": tool4, "delete_operands": true }));
    assert!(err4.is_err(), "B04 exact coplanar boolean must fail cleanly");
    assert_eq!(s.doc().unwrap().model.len(), 2, "B04 must keep both operands intact on failure");
}

#[test]
fn hostile_inputs_overflow_collapse_nonuniform_and_atomicity() {
    let mut s = Session::new();
    let (hex, h) = create_box_b(&mut s);
    let orig = get_solid(&s, h);

    // H01: 0, -1, null, non-numeric, and malformed 3rd coordinate [4, 2, "bad"].
    assert!(s.execute("scale", &json!({ "handles": [hex], "base": [0.0, 0.0], "factor": 0.0 })).is_err());
    assert!(s.execute("scale", &json!({ "handles": [hex], "base": [0.0, 0.0], "factor": -1.0 })).is_err());
    assert!(s.execute("scale", &json!({ "handles": [hex], "base": [4.0, 2.0, "bad"], "factor": 2.0 })).is_err());
    assert!(s.execute("solid.scale", &json!({ "handle": hex, "origin": [4.0, 2.0, "bad"], "factor": 2.0 })).is_err());
    assert!(s.execute("solid.scale", &json!({ "handle": hex, "origin": [0.0, 0.0, 0.0], "factor": -2.0 })).is_err());
    assert!(s.execute("solid.scale", &json!({ "handle": hex, "origin": [0.0, 0.0, 0.0], "factor": null })).is_err());
    assert_eq!(get_solid(&s, h), orig);

    // H02: overflow factor 1e308 and huge origin 1e308 with s=4 and s=2.
    assert!(s.execute("solid.scale", &json!({ "handle": hex, "origin": [0.0, 0.0, 0.0], "factor": 1e308 })).is_err());
    assert!(s.execute("solid.scale", &json!({ "handle": hex, "origin": [1e308, 0.0, 0.0], "factor": 4.0 })).is_err());
    assert!(s.execute("solid.scale", &json!({ "handle": hex, "origin": [1e308, 0.0, 0.0], "factor": 2.0 })).is_err());
    assert_eq!(get_solid(&s, h), orig);

    // H03: underflow 1e-308 and far-pivot precision collapse [1e17, 0, 0] with s=2 and s=0.5.
    assert!(s.execute("solid.scale", &json!({ "handle": hex, "origin": [4.0, 2.0, 10.0], "factor": 1e-308 })).is_err());
    assert!(s.execute("solid.scale", &json!({ "handle": hex, "origin": [1e17, 0.0, 0.0], "factor": 2.0 })).is_err());
    assert!(s.execute("solid.scale", &json!({ "handle": hex, "origin": [1e17, 0.0, 0.0], "factor": 0.5 })).is_err());
    assert_eq!(get_solid(&s, h), orig);

    // H04: non-uniform diag(2,0.5), shear det=1, reflection diag(-1,1), all with t != 0 -> Solid3d untouched.
    for m in [
        Mat3 { a: 1.0, b: 2.0, c: 0.0, d: 1.0, e: 15.0, f: -5.0 },
        Mat3 { a: 2.0, b: 0.0, c: 0.0, d: 0.5, e: 10.0, f: 20.0 },
        Mat3 { a: -1.0, b: 0.0, c: 0.0, d: 1.0, e: 50.0, f: -10.0 },
    ] {
        let mut k = EntityKind::Solid3d(orig.clone());
        k.transform(&m, cadcraft_geom::Vec3::Z);
        assert_eq!(k, EntityKind::Solid3d(orig.clone()), "non-similarity Mat3 must leave Solid3d untouched");
    }

    // H05 + H06: empty, dangling, duplicate ID, u64::MAX (non-identity rejected, identity on invalid rejected),
    // and multi-selection atomicity (valid planar + valid solid + invalid solid -> none mutated!).
    let mut s2 = Session::new();
    let (_vhex, vh) = create_box_b(&mut s2);
    let lres = s2.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).unwrap();
    let lh = Handle::parse_hex(lres["handles"][0].as_str().unwrap()).unwrap();
    let v_orig = get_solid(&s2, vh);
    let l_orig = s2.doc().unwrap().entity(lh).unwrap().kind.clone();

    let empty_solid = Solid3d::new(Recipe::new());
    let mut dangling_r = Recipe::new();
    dangling_r.add_feature(2, FeatureOp::Scale { target_id: 99, origin: Vec3::ZERO, factor: 2.0 });
    let dangling_solid = Solid3d::with_bbox(dangling_r, Bounds3 { min: Vec3::ZERO, max: Vec3::new(10.0, 10.0, 10.0) });
    let mut dup_r = Recipe::new();
    dup_r.add_feature(1, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 10.0, 10.0) });
    dup_r.add_feature(1, FeatureOp::Scale { target_id: 1, origin: Vec3::ZERO, factor: 2.0 });
    let dup_solid = Solid3d::with_bbox(dup_r, Bounds3 { min: Vec3::ZERO, max: Vec3::new(10.0, 10.0, 10.0) });

    // Identity s=1.0 must NOT pass on invalid recipe.
    let mut bad_clone = dangling_solid.clone();
    assert!(!bad_clone.scale(Vec3::ZERO, 1.0));
    assert_eq!(bad_clone, dangling_solid);

    // u64::MAX: non-identity must fail without overflowing ID; identity on valid recipe does not consume ID.
    let mut max_r = Recipe::new();
    max_r.add_feature(u64::MAX, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 10.0, 10.0) });
    let mut max_solid = Solid3d::with_bbox(max_r, Bounds3 { min: Vec3::ZERO, max: Vec3::new(10.0, 10.0, 10.0) });
    assert!(!max_solid.scale(Vec3::ZERO, 2.0));
    assert_eq!(max_solid.recipe.features.len(), 1);
    assert!(max_solid.scale(Vec3::ZERO, 1.0));
    assert_eq!(max_solid.recipe.features.len(), 1);

    for bad_sol in [empty_solid, dangling_solid, dup_solid] {
        let bh = {
            let doc = s2.doc_mut().unwrap();
            let h = doc.new_handle();
            doc.model.push(Entity::new(h, EntityKind::Solid3d(bad_sol.clone())));
            h
        };
        let count_before = s2.doc().unwrap().model.len();
        let err_in_place = s2.execute("scale", &json!({ "handles": [lh.hex(), vh.hex(), bh.hex()], "base": [0.0, 0.0], "factor": 2.0 }));
        assert!(err_in_place.is_err(), "multi-selection with invalid solid must fail atomically");
        assert_eq!(get_solid(&s2, vh), v_orig);
        assert_eq!(s2.doc().unwrap().entity(lh).unwrap().kind, l_orig);
        assert_eq!(get_solid(&s2, bh), bad_sol);
        assert_eq!(s2.doc().unwrap().model.len(), count_before);

        let err_copy = s2.execute("scale", &json!({ "handles": [lh.hex(), vh.hex(), bh.hex()], "base": [0.0, 0.0], "factor": 2.0, "copy": true }));
        assert!(err_copy.is_err(), "multi-selection Copy with invalid solid must fail atomically");
        assert_eq!(s2.doc().unwrap().model.len(), count_before, "no partial copy created on failure");
    }

    // H07: non-existent / non-solid handle on solid.scale, and interactive SCALE point right on base.
    assert!(s2.execute("solid.scale", &json!({ "handle": "deadbeef", "factor": 2.0 })).is_err());
    assert!(s2.execute("solid.scale", &json!({ "handle": lh.hex(), "factor": 2.0 })).is_err());

    let prev_factor = s2.last_used.scale_factor;
    s2.set_selection(vec![vh]);
    s2.cmdline("SCALE").expect("start scale");
    s2.input(Input::Point3(Vec3::new(4.0, 2.0, 10.0))).expect("base");
    assert!(s2.preview(Vec2::new(4.0, 2.0)).is_empty(), "preview on exact base point must be empty");
    s2.input(Input::Point3(Vec3::new(4.0, 2.0, 10.0))).expect("click on exact base re-prompts");
    assert!(s2.running.is_some(), "SCALE clicking exact base point must report error and stay open");
    assert_eq!(s2.last_used.scale_factor, prev_factor, "last_used.scale_factor must not change on rejected input");
    s2.cancel();
    assert_eq!(get_solid(&s2, vh), v_orig);
}

#[test]
fn exploratory_small_cylinder_scale_is_atomic_and_valid() {
    // Exploratory case from plan: cylinder r=10 scaled by 0.002 -> r'=0.02 (at tessellation tol limit).
    let mut s = Session::new();
    let res =
        s.execute("solid.cylinder", &json!({ "center": [0.0, 0.0, 0.0], "radius": 10.0, "height": 20.0, "axis": [0.0, 0.0, 1.0] })).expect("cyl");
    let hex = res["handle"].as_str().unwrap().to_string();
    let h = Handle::parse_hex(&hex).unwrap();
    let before = get_solid(&s, h);

    match s.execute("solid.scale", &json!({ "handle": hex, "origin": [0.0, 0.0, 0.0], "factor": 0.002 })) {
        Ok(_) => {
            let scaled = get_solid(&s, h);
            assert_eq!(scaled.status, Solid3dStatus::Evaluated);
            assert!(!scaled.faces.is_empty());
            let eval = BrepSolid::evaluate_solid(&scaled).expect("eval small cyl");
            let mesh = eval.triangulate(0.05).expect("mesh small cyl");
            assert!(mesh.signed_volume() > 0.0);
            let stl = mesh.validate_for_stl(1e-5).expect("small cyl STL closedness");
            assert_eq!(stl.open_edges, 0);
            assert_eq!(stl.non_manifold_edges, 0);
            assert!(stl.consistent_orientation);
        }
        Err(_) => {
            assert_eq!(get_solid(&s, h), before, "if kernel rejects r'=0.02, entity must remain intact");
        }
    }
}

#[test]
fn mocoro_and_scale_hostile_1e308_mixed_selection_rejected_atomically() {
    // Reproduces blocking finding: box + line (0,0)->(10,0) with MOCORO/SCALE factor 1e308 or
    // far pivot 1e17 must return Err and leave BOTH box and line untouched (no infinite line).
    let mut s = Session::new();
    let (bhex, bh) = create_box_b(&mut s);
    let lres = s.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).expect("line");
    let lhex = lres["handles"][0].as_str().unwrap().to_string();
    let lh = Handle::parse_hex(&lhex).unwrap();
    let box_before = get_solid(&s, bh);
    let line_before = s.doc().unwrap().entity(lh).unwrap().kind.clone();

    let err_mocoro = s.execute("mocoro", &json!({ "handles": [bhex, lhex], "base": [0.0, 0.0], "ops": [{ "scale": 1e308 }] }));
    assert!(err_mocoro.is_err(), "MOCORO with factor 1e308 on mixed selection must fail atomically");
    assert_eq!(get_solid(&s, bh), box_before);
    assert_eq!(s.doc().unwrap().entity(lh).unwrap().kind, line_before);

    let err_mocoro_far = s.execute("mocoro", &json!({ "handles": [bhex, lhex], "base": [1e17, 0.0], "ops": [{ "scale": 2.0 }] }));
    assert!(err_mocoro_far.is_err(), "MOCORO with far pivot 1e17 on mixed selection must fail atomically");
    assert_eq!(get_solid(&s, bh), box_before);
    assert_eq!(s.doc().unwrap().entity(lh).unwrap().kind, line_before);

    let err_scale = s.execute("scale", &json!({ "handles": [lhex, bhex], "base": [0.0, 0.0], "factor": 1e308 }));
    assert!(err_scale.is_err(), "SCALE with factor 1e308 on mixed selection must fail atomically");
    assert_eq!(get_solid(&s, bh), box_before);
    assert_eq!(s.doc().unwrap().entity(lh).unwrap().kind, line_before);
}

#[test]
fn preview_returns_empty_on_invalid_recipe_or_extreme_pivot_and_strict_origin_len() {
    // 1. Mixed selection with healthy line + invalid solid must NOT render partial preview.
    let mut s = Session::new();
    let lres = s.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).expect("line");
    let lh = Handle::parse_hex(lres["handles"][0].as_str().unwrap()).unwrap();
    let bad_h = {
        let doc = s.doc_mut().unwrap();
        let h = doc.new_handle();
        doc.model.push(Entity::new(h, EntityKind::Solid3d(Solid3d::new(Recipe::new()))));
        h
    };
    s.set_selection(vec![lh, bad_h]);
    s.cmdline("SCALE").expect("start scale");
    s.input(Input::Point3(Vec3::ZERO)).expect("base");
    assert!(s.preview(Vec2::new(2.0, 0.0)).is_empty(), "preview must be empty when any selected Solid3d is invalid");
    s.cancel();

    // 2. Hybrid Sphere+Box with valid sphere faces mixed with a valid box must NOT render partial preview or commit.
    let (bhex, bh) = create_box_b(&mut s);
    let box_before = get_solid(&s, bh);
    let line_before = s.doc().unwrap().entity(lh).unwrap().kind.clone();
    let sph_seed = s.execute("solid.sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 5.0 })).expect("seed sphere");
    let sph_faces = get_solid(&s, Handle::parse_hex(sph_seed["handle"].as_str().unwrap()).unwrap()).faces;
    let mut hybrid_r = Recipe::new();
    hybrid_r.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 5.0 });
    hybrid_r.add_feature(2, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 10.0, 10.0) });
    let hybrid_solid = Solid3d::with_faces(hybrid_r, Bounds3 { min: Vec3::new(-5.0, -5.0, -5.0), max: Vec3::new(5.0, 5.0, 5.0) }, sph_faces);
    let hybrid_h = {
        let doc = s.doc_mut().unwrap();
        let h = doc.new_handle();
        doc.model.push(Entity::new(h, EntityKind::Solid3d(hybrid_solid.clone())));
        h
    };
    s.set_selection(vec![bh, hybrid_h]);
    s.cmdline("SCALE").expect("start scale hybrid");
    s.input(Input::Point3(Vec3::ZERO)).expect("base");
    assert!(s.preview(Vec2::new(2.0, 0.0)).is_empty(), "preview must be empty when selection contains hybrid Sphere+Box");
    s.cmdline("2").expect("confirm hybrid reports error");
    assert!(s.running.is_some(), "hybrid Sphere+Box must not commit");
    s.cancel();
    assert_eq!(get_solid(&s, bh), box_before);
    assert_eq!(get_solid(&s, hybrid_h), hybrid_solid);

    // 3. Healthy solid + line with extreme 1e17 pivot and representable delta +32 (distance=32 > 0 in f64)
    // must suppress preview AND reject commit by precision conditioning without mutating entities.
    s.set_selection(vec![lh, bh]);
    s.cmdline("SCALE").expect("start scale extreme");
    s.input(Input::Point3(Vec3::new(1e17, 0.0, 0.0))).expect("extreme pivot");
    let far_cursor = Vec2::new(1e17 + 32.0, 0.0);
    assert!((Vec2::new(1e17, 0.0).dist(far_cursor) - 32.0).abs() < 1e-6, "cursor delta must be representable in f64");
    assert!(s.preview(far_cursor).is_empty(), "preview must be empty when Solid3d::scale rejects extreme pivot");
    s.input(Input::Point3(Vec3::new(1e17 + 32.0, 0.0, 0.0))).expect("confirm extreme reports error");
    assert!(s.running.is_some(), "extreme pivot precision collapse must not commit");
    s.cancel();
    assert_eq!(get_solid(&s, bh), box_before);
    assert_eq!(s.doc().unwrap().entity(lh).unwrap().kind, line_before);

    // 4. solid.scale rejects origin arrays with >3 elements ([0, 0, 0, 99]).
    assert!(
        s.execute("solid.scale", &json!({ "handle": bhex, "origin": [0.0, 0.0, 0.0, 99.0], "factor": 2.0 })).is_err(),
        "solid.scale must reject 4-element origin arrays"
    );
}
