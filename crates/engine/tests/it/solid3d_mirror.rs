//! Integration tests for 3D solid mirroring (`MIRROR`, `solid.mirror`, and `Face3d` winding).
//!
//! Covers geometric & orientation oracles (box, chiral L-extrusion, oblique 3D planes, oblique
//! cylinders, spheres ordinary & radius 1e-10, `Face3d` triangle/quad winding + `hidden_edges`),
//! boolean remapping on both target & tool plus mirroring previously booleaned bodies, interactive
//! preview (during mirror-line drag AND `ask_erase`), `No`/`Enter`/`Yes` defaults, pick, mixed
//! selections + `MIRRTEXT`, locked layers, `UNDO`/`REDO`, DXF round-trip, and hostile/atomicity.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cadcraft_brep::BrepSolid;
use cadcraft_doc::{Bounds3, Entity, EntityKind, Face3d, FeatureOp, Handle, Recipe, Solid3d, Solid3dStatus, Space};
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

fn faces_signed_volume(faces: &[Face3d]) -> f64 {
    let Some(first_f) = faces.first() else { return 0.0 };
    let origin_ref = first_f.corners[0];
    let tri_vol = |a: Vec3, b: Vec3, c: Vec3| -> f64 {
        let p0 = a - origin_ref;
        let p1 = b - origin_ref;
        let p2 = c - origin_ref;
        let det = p0.x * (p1.y * p2.z - p1.z * p2.y) - p0.y * (p1.x * p2.z - p1.z * p2.x) + p0.z * (p1.x * p2.y - p1.y * p2.x);
        det / 6.0
    };
    let mut total = 0.0;
    for f in faces {
        let [p0, p1, p2, p3] = f.corners;
        total += tri_vol(p0, p1, p2);
        let scale = (p1 - p0).len().max((p2 - p0).len()).max((p3 - p0).len());
        if (p3 - p2).len() > scale * 1e-12 {
            total += tri_vol(p0, p2, p3);
        }
    }
    total
}

fn faces_surface_area(faces: &[Face3d]) -> f64 {
    let mut total = 0.0;
    for f in faces {
        let [p0, p1, p2, p3] = f.corners;
        total += 0.5 * (p1 - p0).cross(p2 - p0).len();
        let scale = (p1 - p0).len().max((p2 - p0).len()).max((p3 - p0).len());
        if (p3 - p2).len() > scale * 1e-12 {
            total += 0.5 * (p2 - p0).cross(p3 - p0).len();
        }
    }
    total
}

fn assert_bbox_near(actual: Bounds3, exp_min: [f64; 3], exp_max: [f64; 3], tol: f64) {
    assert!((actual.min.x - exp_min[0]).abs() <= tol, "min.x: got {}, expected {} (tol={tol})", actual.min.x, exp_min[0]);
    assert!((actual.min.y - exp_min[1]).abs() <= tol, "min.y: got {}, expected {} (tol={tol})", actual.min.y, exp_min[1]);
    assert!((actual.min.z - exp_min[2]).abs() <= tol, "min.z: got {}, expected {} (tol={tol})", actual.min.z, exp_min[2]);
    assert!((actual.max.x - exp_max[0]).abs() <= tol, "max.x: got {}, expected {} (tol={tol})", actual.max.x, exp_max[0]);
    assert!((actual.max.y - exp_max[1]).abs() <= tol, "max.y: got {}, expected {} (tol={tol})", actual.max.y, exp_max[1]);
    assert!((actual.max.z - exp_max[2]).abs() <= tol, "max.z: got {}, expected {} (tol={tol})", actual.max.z, exp_max[2]);
}

/// Asymmetric L-extrusion (G02): ring (0,0),(8,0),(8,2),(3,2),(3,6),(0,6) extruded +4 in Z (A=168, V=112).
fn create_chiral_l(s: &mut Session) -> (String, Handle) {
    let poly = s
        .execute("pline", &json!({ "points": [[0.0, 0.0], [8.0, 0.0], [8.0, 2.0], [3.0, 2.0], [3.0, 6.0], [0.0, 6.0]], "closed": true }))
        .expect("L profile");
    let poly_hex = poly["handle"].as_str().expect("poly handle").to_string();
    let res = s.execute("extrude", &json!({ "profile": poly_hex, "height": 4.0, "delete_profile": true })).expect("extrude L");
    let hex = res["handle"].as_str().expect("solid handle").to_string();
    let h = Handle::parse_hex(&hex).expect("parse handle");
    (hex, h)
}

/// Reference box B (G01/G04): (2,4,6) -> (10,10,10), size (8,6,4), A=208, V=192.
fn create_box_b(s: &mut Session) -> (String, Handle) {
    let res = s.execute("solid.box", &json!({ "origin": [2.0, 4.0, 6.0], "size": [8.0, 6.0, 4.0] })).expect("create box B");
    let hex = res["handle"].as_str().expect("handle").to_string();
    let h = Handle::parse_hex(&hex).expect("parse handle");
    (hex, h)
}

/// Verify a vertical through-hole drilled in a 100×100×50 box: cap coverage, hole wall normals,
/// closed manifold, STL validity, and chordal volume/area budgets.
fn assert_drilled_block_hole(solid: &Solid3d, exp_x: (f64, f64), hole_xy: Vec2, solid_xy: Vec2) {
    let eval = BrepSolid::evaluate_solid(solid).expect("eval drilled solid");
    assert_eq!(eval.boundaries_count(), 1, "drilled solid must have 1 connected shell");
    let t = 0.05;
    let r = 10.0;
    let h = 50.0;
    let mesh = eval.triangulate(t).expect("triangulate drilled");
    mesh.validate_closed_manifold().expect("drilled closed manifold");
    mesh.validate_for_stl(1e-5).expect("drilled stl");

    let bb = mesh.bounding_box();
    assert!((bb.min.x - exp_x.0).abs() < 1e-6 && (bb.max.x - exp_x.1).abs() < 1e-6, "drilled bbox X: {bb:?}");
    assert!((bb.min.y - 0.0).abs() < 1e-6 && (bb.max.y - 100.0).abs() < 1e-6);
    assert!((bb.min.z - 0.0).abs() < 1e-6 && (bb.max.z - 50.0).abs() < 1e-6);

    let v_hole = std::f64::consts::PI * r * r * h;
    let v_exact = 500_000.0 - v_hole;
    let a_curved = 2.0 * std::f64::consts::PI * r * h;
    let a_caps_removed = 2.0 * std::f64::consts::PI * r * r;
    let a_exact = 40_000.0 + a_curved - a_caps_removed;
    let v_tol = v_hole * (1.0 - (1.0 - t / r).powi(2)) + 1e-6 * v_exact;
    let a_tol = (a_curved + a_caps_removed) * (2.0 * t / r) + 1e-6 * a_exact;
    assert!((mesh.signed_volume() - v_exact).abs() <= v_tol, "vol {} vs {v_exact} (tol {v_tol})", mesh.signed_volume());
    assert!((mesh.surface_area() - a_exact).abs() <= a_tol, "area {} vs {a_exact} (tol {a_tol})", mesh.surface_area());

    let point_in_tri_xy = |p: Vec2, a: Vec2, b: Vec2, c: Vec2| -> bool {
        let s1 = (b - a).cross(p - a);
        let s2 = (c - b).cross(p - b);
        let s3 = (a - c).cross(p - c);
        (s1 >= -1e-9 && s2 >= -1e-9 && s3 >= -1e-9) || (s1 <= 1e-9 && s2 <= 1e-9 && s3 <= 1e-9)
    };

    let (mut hole_wall_tris, mut top_covers_solid, mut bot_covers_solid) = (0usize, false, false);
    for (idx, tri) in mesh.triangles.iter().enumerate() {
        let p0 = mesh.positions[tri[0]];
        let p1 = mesh.positions[tri[1]];
        let p2 = mesh.positions[tri[2]];
        let n = (p1 - p0).cross(p2 - p0).normalized();
        assert!(mesh.normals[idx].dot(n) > 0.999999);
        let c = (p0 + p1 + p2) * (1.0 / 3.0);

        // Top / bottom cap coverage: MUST NOT cover hole_xy, MUST cover solid_xy.
        if (p0.z - 50.0).abs() < 1e-4 && (p1.z - 50.0).abs() < 1e-4 && (p2.z - 50.0).abs() < 1e-4 {
            assert!(!point_in_tri_xy(hole_xy, p0.xy(), p1.xy(), p2.xy()), "top cap must not cover hole axis {hole_xy:?}");
            if point_in_tri_xy(solid_xy, p0.xy(), p1.xy(), p2.xy()) {
                top_covers_solid = true;
            }
            assert!(n.z > 0.999, "top cap normal must point +Z");
        } else if p0.z.abs() < 1e-4 && p1.z.abs() < 1e-4 && p2.z.abs() < 1e-4 {
            assert!(!point_in_tri_xy(hole_xy, p0.xy(), p1.xy(), p2.xy()), "bottom cap must not cover hole axis {hole_xy:?}");
            if point_in_tri_xy(solid_xy, p0.xy(), p1.xy(), p2.xy()) {
                bot_covers_solid = true;
            }
            assert!(n.z < -0.999, "bottom cap normal must point -Z");
        } else {
            let radial_xy = Vec2::new(c.x - hole_xy.x, c.y - hole_xy.y);
            let dist_to_axis = radial_xy.len();
            if (dist_to_axis - r).abs() < 0.5 && c.z > 1.0 && c.z < 49.0 {
                hole_wall_tris += 1;
                let to_axis = Vec3::new(-radial_xy.x, -radial_xy.y, 0.0).normalized();
                assert!(n.dot(to_axis) > 0.95, "hole wall tri {idx} normal {n:?} must point toward hole axis {to_axis:?}");
            }
        }
    }
    assert!(hole_wall_tris > 0, "expected cylindrical hole wall triangles around {hole_xy:?}");
    assert!(top_covers_solid && bot_covers_solid, "expected solid caps covering non-drilled point {solid_xy:?}");
}

#[test]
fn mirror_command_mirrors_solid3d_geometry_mesh_and_bbox() {
    // C01 + G02 + G03 + tilted-UCS contract.
    let mut s = Session::new();
    let (l_hex, l_h) = create_chiral_l(&mut s);
    let orig_snapshot = get_solid(&s, l_h);

    // C01 default (erase omitted -> copy): original stays intact, new handle holds reflected L across x=6.
    let res = s.execute("mirror", &json!({ "handles": [l_hex], "p1": [6.0, 0.0], "p2": [6.0, 10.0] })).expect("mirror copy");
    let copy_hex = res["handles"][0].as_str().expect("copy handle").to_string();
    let copy_h = Handle::parse_hex(&copy_hex).expect("parse copy handle");
    assert_ne!(copy_h, l_h, "default MIRROR must create a copy handle");
    assert_eq!(get_solid(&s, l_h), orig_snapshot, "original solid must be completely untouched");

    let mirrored = get_solid(&s, copy_h);
    assert_eq!(mirrored.status, Solid3dStatus::Evaluated);
    assert_bbox_near(mirrored.bbox, [4.0, 0.0, 0.0], [12.0, 6.0, 4.0], 1e-7);
    assert_eq!(mirrored.bbox, face_bbox_of(&mirrored));
    assert!((faces_signed_volume(&mirrored.faces) - 112.0).abs() <= 1e-6 * 112.0);
    assert!(matches!(
        mirrored.recipe.features.last().map(|f| &f.op),
        Some(FeatureOp::Mirror { target_id: 1, origin, normal })
            if origin.near(Vec3::new(6.0, 0.0, 0.0), 1e-12) && normal.x.abs() > 0.999999 && normal.y.abs() < 1e-12 && normal.z.abs() < 1e-12
    ));
    let m_metrics = s.execute("query.metrics", &json!({ "handle": copy_hex })).expect("metrics");
    assert!((m_metrics["volume"].as_f64().unwrap() - 112.0).abs() <= 1e-8 * 112.0);
    assert!((m_metrics["surface_area"].as_f64().unwrap() - 168.0).abs() <= 1e-8 * 168.0);

    // C01 erase:true on fresh L -> edits original handle in place without creating extra entities.
    let (l2_hex, l2_h) = create_chiral_l(&mut s);
    let count_before = s.doc().unwrap().space(&Space::Model).unwrap().len();
    let res_e = s.execute("mirror", &json!({ "handles": [l2_hex], "p1": [6.0, 0.0], "p2": [6.0, 10.0], "erase": true })).expect("mirror erase");
    assert_eq!(res_e["handles"][0].as_str().unwrap(), l2_hex);
    assert_eq!(s.doc().unwrap().space(&Space::Model).unwrap().len(), count_before, "erase:true must not create a copy");
    let edited = get_solid(&s, l2_h);
    assert_bbox_near(edited.bbox, [4.0, 0.0, 0.0], [12.0, 6.0, 4.0], 1e-7);
    assert!((faces_signed_volume(&edited.faces) - 112.0).abs() <= 1e-6 * 112.0);

    // G03: oblique XY line y = x + 1 via (0,1)->(3,4) and swapped (3,4)->(0,1), plus double mirror involution.
    let (l3_hex, l3_h) = create_chiral_l(&mut s);
    let r_a = s.execute("mirror", &json!({ "handles": [l3_hex], "p1": [0.0, 1.0], "p2": [3.0, 4.0] })).expect("G03 a");
    let r_b = s.execute("mirror", &json!({ "handles": [l3_hex], "p1": [3.0, 4.0], "p2": [0.0, 1.0] })).expect("G03 b");
    let ha = Handle::parse_hex(r_a["handles"][0].as_str().unwrap()).unwrap();
    let hb = Handle::parse_hex(r_b["handles"][0].as_str().unwrap()).unwrap();
    for h in [ha, hb] {
        let sol = get_solid(&s, h);
        assert_bbox_near(sol.bbox, [-1.0, 1.0, 0.0], [5.0, 9.0, 4.0], 1e-7);
        assert!((faces_signed_volume(&sol.faces) - 112.0).abs() <= 1e-6 * 112.0);
        let met = s.execute("query.metrics", &json!({ "handle": h.hex() })).unwrap();
        assert!((met["volume"].as_f64().unwrap() - 112.0).abs() <= 1e-8 * 112.0);
        assert!((met["surface_area"].as_f64().unwrap() - 168.0).abs() <= 1e-8 * 168.0);
    }
    // Involution on ha restores original L bbox (0,0,0)..(8,6,4).
    s.execute("mirror", &json!({ "handles": [ha.hex()], "p1": [0.0, 1.0], "p2": [3.0, 4.0], "erase": true })).expect("G03 involution");
    assert_bbox_near(get_solid(&s, ha).bbox, [0.0, 0.0, 0.0], [8.0, 6.0, 4.0], 1e-7);
    let _ = l3_h;

    // Tilted UCS contract: traditional MIRROR still uses WCS vertical plane through p1.xy -> p2.xy (Z unchanged).
    s.execute("ucs", &json!({ "action": "x", "angle": 30.0 })).expect("tilt UCS");
    let (l4_hex, _) = create_chiral_l(&mut s);
    let r_ucs = s.execute("mirror", &json!({ "handles": [l4_hex], "p1": [6.0, 0.0], "p2": [6.0, 10.0] })).expect("mirror under tilted UCS");
    let h_ucs = Handle::parse_hex(r_ucs["handles"][0].as_str().unwrap()).unwrap();
    assert_bbox_near(get_solid(&s, h_ucs).bbox, [4.0, 0.0, 0.0], [12.0, 6.0, 4.0], 1e-7);
}

#[test]
fn interactive_mirror_preview_ask_erase_defaults_and_pick() {
    // C02: interactive MIRROR on L-extrusion across x=6: preview during drag & ask_erase, No / Enter / Yes, and pick.
    for mode in ["No", "Enter", "Yes"] {
        let mut s = Session::new();
        let (_, l_h) = create_chiral_l(&mut s);
        let orig_before = get_solid(&s, l_h);
        s.set_selection(vec![l_h]);
        s.start("mirror").expect("start MIRROR");

        let count_before = s.doc().unwrap().space(&Space::Model).unwrap().len();
        s.input(Input::Point(Vec2::new(6.0, 0.0))).expect("first point");

        // Coincident cursor must return empty preview.
        assert!(s.preview(Vec2::new(6.0, 0.0)).is_empty(), "coincident cursor preview must be empty");

        // Preview during mirror-line drag matches reflected bbox & outward orientation without mutating doc.
        let drag_prev = s.preview(Vec2::new(6.0, 10.0));
        let drag_solid = drag_prev.iter().find_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some(sol) } else { None }).expect("preview solid");
        assert_bbox_near(drag_solid.bbox, [4.0, 0.0, 0.0], [12.0, 6.0, 4.0], 1e-7);
        assert!((faces_signed_volume(&drag_solid.faces) - 112.0).abs() <= 1e-6 * 112.0, "preview faces must have outward winding");
        assert_eq!(s.doc().unwrap().space(&Space::Model).unwrap().len(), count_before, "preview must not add entities");

        // Enter second point -> transitions to ask_erase; preview MUST stay visible!
        s.input(Input::Point(Vec2::new(6.0, 10.0))).expect("second point");
        let ask_prev = s.preview(Vec2::new(99.0, 99.0));
        let ask_solid =
            ask_prev.iter().find_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some(sol) } else { None }).expect("ask_erase preview solid");
        assert_bbox_near(ask_solid.bbox, [4.0, 0.0, 0.0], [12.0, 6.0, 4.0], 1e-7);
        assert!((faces_signed_volume(&ask_solid.faces) - 112.0).abs() <= 1e-6 * 112.0);

        match mode {
            "No" => s.input(Input::Keyword("No".into())).expect("No"),
            "Enter" => s.input(Input::Enter).expect("Enter default No"),
            "Yes" => s.input(Input::Keyword("Yes".into())).expect("Yes"),
            _ => unreachable!(),
        }
        assert!(!s.prompting(), "MIRROR should complete after {mode}");

        let doc = s.doc().unwrap();
        let solids: Vec<&Entity> =
            doc.space(&Space::Model).unwrap().iter().filter(|e| matches!(e.kind, EntityKind::Solid3d(_))).map(|e| e.as_ref()).collect();
        if mode == "Yes" {
            assert_eq!(solids.len(), 1, "Yes must erase source (edit in place)");
            assert_eq!(solids[0].handle, l_h);
            assert_bbox_near(get_solid(&s, l_h).bbox, [4.0, 0.0, 0.0], [12.0, 6.0, 4.0], 1e-7);
            // Pick at (12, 4) finds reflected L; pick at (0, 4) finds nothing.
            let pick_new = cadcraft_engine::select::pick(doc, &Space::Model, Vec2::new(12.0, 4.0), 0.5);
            let pick_old = cadcraft_engine::select::pick(doc, &Space::Model, Vec2::new(0.0, 4.0), 0.5);
            assert_eq!(pick_new, Some(l_h), "pick at (12,4) must hit mirrored L");
            assert_eq!(pick_old, None, "pick at (0,4) must miss after source erased");
        } else {
            assert_eq!(solids.len(), 2, "{mode} must preserve original and create copy");
            assert_eq!(get_solid(&s, l_h), orig_before);
            let copy_h = solids.iter().find(|e| e.handle != l_h).expect("copy").handle;
            assert_bbox_near(get_solid(&s, copy_h).bbox, [4.0, 0.0, 0.0], [12.0, 6.0, 4.0], 1e-7);
            let pick_new = cadcraft_engine::select::pick(doc, &Space::Model, Vec2::new(12.0, 4.0), 0.5);
            let pick_old = cadcraft_engine::select::pick(doc, &Space::Model, Vec2::new(0.0, 4.0), 0.5);
            assert_eq!(pick_new, Some(copy_h), "pick at (12,4) must hit mirrored copy ({mode})");
            assert_eq!(pick_old, Some(l_h), "pick at (0,4) must hit preserved original ({mode})");
        }
    }
}

#[test]
fn solid_mirror_command_oblique_plane_three_points_and_cylinder() {
    // C03 + G04 + G05.
    let mut s = Session::new();
    let o = Vec3::new(4.0, 2.0, 10.0);
    let n = Vec3::new(1.0, 2.0, 2.0);
    let reflect_g04 = |p: Vec3| -> Vec3 {
        let d = p - o;
        p - n * (2.0 * d.dot(n) / 9.0)
    };
    let mut exp_bb = Bounds3::EMPTY;
    for &x in &[2.0, 10.0] {
        for &y in &[4.0, 10.0] {
            for &z in &[6.0, 10.0] {
                exp_bb.add_point(reflect_g04(Vec3::new(x, y, z)));
            }
        }
    }

    // Origin + normal, negated normal, shifted origin in plane, and 3 non-collinear points (two orders).
    let plane_payloads = [
        json!({ "origin": [4.0, 2.0, 10.0], "normal": [1.0, 2.0, 2.0] }),
        json!({ "origin": [4.0, 2.0, 10.0], "normal": [-1.0, -2.0, -2.0] }),
        json!({ "origin": [6.0, 1.0, 10.0], "normal": [3.0, 6.0, 6.0] }),
        json!({ "p1": [4.0, 2.0, 10.0], "p2": [6.0, 1.0, 10.0], "p3": [6.0, 2.0, 9.0] }),
        json!({ "p1": [6.0, 2.0, 9.0], "p2": [4.0, 2.0, 10.0], "p3": [6.0, 1.0, 10.0] }),
    ];
    for mut payload in plane_payloads {
        let (hex, h) = create_box_b(&mut s);
        payload["handle"] = json!(hex);
        let resp = s.execute("solid.mirror", &payload).expect("solid.mirror G04");
        assert_eq!(resp["status"], "ok");
        assert_eq!(resp["handle"].as_str().unwrap(), hex);
        let sol = get_solid(&s, h);
        assert_bbox_near(sol.bbox, [exp_bb.min.x, exp_bb.min.y, exp_bb.min.z], [exp_bb.max.x, exp_bb.max.y, exp_bb.max.z], 1e-7);
        assert!((faces_signed_volume(&sol.faces) - 192.0).abs() <= 1e-6 * 192.0);
        let met = s.execute("query.metrics", &json!({ "handle": hex })).unwrap();
        assert!((met["volume"].as_f64().unwrap() - 192.0).abs() <= 1e-8 * 192.0);
        assert!((met["surface_area"].as_f64().unwrap() - 208.0).abs() <= 1e-8 * 208.0);
    }

    // Default origin omitted -> defaults to [0,0,0].
    let (hex_def, h_def) = create_box_b(&mut s);
    s.execute("solid.mirror", &json!({ "handle": hex_def, "normal": [1.0, 0.0, 0.0] })).expect("default origin");
    assert_bbox_near(get_solid(&s, h_def).bbox, [-10.0, 4.0, 6.0], [-2.0, 10.0, 10.0], 1e-7);

    // Optional copy:true creates a new handle leaving source untouched.
    let (hex_src, h_src) = create_box_b(&mut s);
    let src_before = get_solid(&s, h_src);
    let copy_resp = s
        .execute("solid.mirror", &json!({ "handle": hex_src, "origin": [12.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0], "copy": true }))
        .expect("solid.mirror copy");
    let copy_h = Handle::parse_hex(copy_resp["handle"].as_str().unwrap()).unwrap();
    assert_ne!(copy_h, h_src);
    assert_eq!(get_solid(&s, h_src), src_before);
    assert_bbox_near(get_solid(&s, copy_h).bbox, [14.0, 4.0, 6.0], [22.0, 10.0, 10.0], 1e-7);

    // Schema validation errors: mixed schemas, null origin, collinear 3-points, wrong array length.
    for bad_payload in [
        json!({ "handle": hex_src, "origin": [0.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0], "p1": [0.0, 0.0, 0.0], "p2": [1.0, 0.0, 0.0], "p3": [0.0, 1.0, 0.0] }),
        json!({ "handle": hex_src, "origin": null, "normal": [1.0, 0.0, 0.0] }),
        json!({ "handle": hex_src, "origin": [1.0, 2.0], "normal": [1.0, 0.0, 0.0] }),
        json!({ "handle": hex_src, "normal": [1.0, 0.0, 0.0, 0.0] }),
        json!({ "handle": hex_src, "normal": [1.0, 0.0, "bad"] }),
        json!({ "handle": hex_src, "p1": [0.0, 0.0, 0.0], "p2": [1.0, 1.0, 1.0], "p3": [2.0, 2.0, 2.0] }),
        json!({ "handle": hex_src, "p1": [0.0, 0.0, 0.0], "p2": [0.0, 0.0, 0.0], "p3": [0.0, 1.0, 0.0] }),
    ] {
        assert!(s.execute("solid.mirror", &bad_payload).is_err(), "payload {bad_payload} must fail");
    }
    assert_eq!(get_solid(&s, h_src), src_before);

    // G05: oblique cylinder via solid.mirror.
    let cyl_res = s
        .execute("solid.cylinder", &json!({ "center": [3.0, -2.0, 5.0], "radius": 10.0, "height": 17.0, "axis": [1.0, 2.0, 2.0] }))
        .expect("create G05 cyl");
    let cyl_hex = cyl_res["handle"].as_str().unwrap().to_string();
    s.execute("solid.mirror", &json!({ "handle": cyl_hex, "origin": [2.0, 1.0, 7.0], "normal": [2.0, -1.0, 2.0] })).expect("mirror G05 cyl");
    let cyl_met = s.execute("query.metrics", &json!({ "handle": cyl_hex })).expect("G05 metrics");
    let v_exact = std::f64::consts::PI * 1700.0;
    let a_exact = std::f64::consts::PI * 540.0;
    let t: f64 = 0.02;
    let r: f64 = 10.0;
    assert!((cyl_met["volume"].as_f64().unwrap() - v_exact).abs() <= v_exact * (1.0 - (1.0 - t / r).powi(2)) + 1e-6 * v_exact);
    assert!((cyl_met["surface_area"].as_f64().unwrap() - a_exact).abs() <= a_exact * (2.0 * t / r) + 1e-6 * a_exact);
}

#[test]
fn mirror_sphere_ordinary_tiny_and_face3d_hidden_edges() {
    // G06 + G07.
    init_io_hooks();
    let mut s = Session::new();

    if super::solid3d_fixtures::occt_active() {
        // G06a under OCCT: the sphere is a real B-rep; mirroring re-evaluates
        // through the OCCT kernel and keeps exact bounds. Volume/area are
        // compared through query.metrics instead of the Truck mesh-proxy face
        // integrals. G06b (sub-precision sphere) and the legacy inward-winding
        // mesh repair below are Truck-era representation concerns.
        let sph_res = s.execute("solid.sphere", &json!({ "center": [2.0, 4.0, 6.0], "radius": 3.0 })).expect("ordinary sphere");
        let sph_hex = sph_res["handle"].as_str().unwrap().to_string();
        let sph_h = Handle::parse_hex(&sph_hex).unwrap();
        let m0 = s.execute("query.metrics", &json!({ "handle": sph_hex })).expect("metrics before");
        s.execute("solid.mirror", &json!({ "handle": sph_hex, "origin": [12.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] })).expect("mirror sphere");
        let mir_sph = get_solid(&s, sph_h);
        assert_eq!(mir_sph.status, Solid3dStatus::Evaluated);
        assert!(!mir_sph.faces.is_empty());
        assert_bbox_near(mir_sph.bbox, [19.0, 1.0, 3.0], [25.0, 7.0, 9.0], 1e-6);
        let new_center = Vec3::new(22.0, 4.0, 6.0);
        for (idx, f) in mir_sph.faces.iter().enumerate() {
            let [p0, p1, p2, p3] = f.corners;
            let cross1 = (p1 - p0).cross(p2 - p0);
            assert!(cross1.len() > 1e-9, "sphere face {idx} must have strictly positive area");
            let c1 = (p0 + p1 + p2) * (1.0 / 3.0);
            assert!(cross1.dot(c1 - new_center) > 0.0, "sphere face {idx} tri1 normal points inward");
            if (p3 - p2).len() > 1e-12 {
                let cross2 = (p2 - p0).cross(p3 - p0);
                let c2 = (p0 + p2 + p3) * (1.0 / 3.0);
                assert!(cross2.dot(c2 - new_center) > 0.0, "sphere face {idx} tri2 normal points inward");
            }
        }
        let m1 = s.execute("query.metrics", &json!({ "handle": sph_hex })).expect("metrics after");
        let v0 = m0["volume"].as_f64().unwrap();
        let v1 = m1["volume"].as_f64().unwrap();
        let a0 = m0["surfaceArea"].as_f64().unwrap();
        let a1 = m1["surfaceArea"].as_f64().unwrap();
        assert!((v1 - v0).abs() <= 1e-9 * v0, "mirror must preserve volume: {v0} -> {v1}");
        assert!((a1 - a0).abs() <= 1e-9 * a0, "mirror must preserve area: {a0} -> {a1}");
        // Involution restores (2,4,6).
        s.execute("solid.mirror", &json!({ "handle": sph_hex, "origin": [12.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] }))
            .expect("double mirror sphere");
        assert_bbox_near(get_solid(&s, sph_h).bbox, [-1.0, 1.0, 3.0], [5.0, 7.0, 9.0], 1e-6);
        return;
    }

    // G06a: ordinary sphere center (2,4,6), r=3 across x=12 -> center (22,4,6), outward faces, positive signed volume.
    let sph_res = s.execute("solid.sphere", &json!({ "center": [2.0, 4.0, 6.0], "radius": 3.0 })).expect("ordinary sphere");
    let sph_hex = sph_res["handle"].as_str().unwrap().to_string();
    let sph_h = Handle::parse_hex(&sph_hex).unwrap();
    let ref_sphere = get_solid(&s, sph_h);
    let ref_vol = faces_signed_volume(&ref_sphere.faces);
    let ref_area = faces_surface_area(&ref_sphere.faces);
    assert!(ref_vol > 0.0, "repaired base sphere must have positive signed volume, got {ref_vol}");

    s.execute("solid.mirror", &json!({ "handle": sph_hex, "origin": [12.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] })).expect("mirror sphere");
    let mir_sph = get_solid(&s, sph_h);
    assert_eq!(mir_sph.status, Solid3dStatus::Evaluated);
    assert_bbox_near(mir_sph.bbox, [19.0, 1.0, 3.0], [25.0, 7.0, 9.0], 1e-7);
    let new_center = Vec3::new(22.0, 4.0, 6.0);
    for (idx, f) in mir_sph.faces.iter().enumerate() {
        let [p0, p1, p2, p3] = f.corners;
        let cross1 = (p1 - p0).cross(p2 - p0);
        assert!(cross1.len() > 1e-9, "sphere face {idx} must have strictly positive area");
        let c1 = (p0 + p1 + p2) * (1.0 / 3.0);
        assert!(cross1.dot(c1 - new_center) > 0.0, "sphere face {idx} tri1 normal points inward");
        if (p3 - p2).len() > 1e-12 {
            let cross2 = (p2 - p0).cross(p3 - p0);
            assert!(cross2.len() > 1e-9);
            let c2 = (p0 + p2 + p3) * (1.0 / 3.0);
            assert!(cross2.dot(c2 - new_center) > 0.0, "sphere face {idx} tri2 normal points inward");
        }
    }
    assert!((faces_signed_volume(&mir_sph.faces) - ref_vol).abs() <= 1e-9 * ref_vol);
    assert!((faces_surface_area(&mir_sph.faces) - ref_area).abs() <= 1e-9 * ref_area);

    // Involution on ordinary sphere restores (2,4,6).
    s.execute("solid.mirror", &json!({ "handle": sph_hex, "origin": [12.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] })).expect("double mirror sphere");
    assert_bbox_near(get_solid(&s, sph_h).bbox, [-1.0, 1.0, 3.0], [5.0, 7.0, 9.0], 1e-7);

    // G06b: tiny sphere center (1e-9, 0, 0), r=1e-10 across x=2e-10 -> center (-6e-10, 0, 0).
    let tiny_h = super::solid3d_fixtures::legacy_tiny_sphere(&mut s);
    let tiny_hex = tiny_h.hex();
    s.execute("solid.mirror", &json!({ "handle": tiny_hex, "origin": [2e-10, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] })).expect("mirror tiny sphere");
    let mir_tiny = get_solid(&s, tiny_h);
    assert_eq!(mir_tiny.status, Solid3dStatus::Evaluated);
    let tiny_center = Vec3::new(-6e-10, 0.0, 0.0);
    assert_bbox_near(mir_tiny.bbox, [-7e-10, -1e-10, -1e-10], [-5e-10, 1e-10, 1e-10], 1e-18);
    for (idx, f) in mir_tiny.faces.iter().enumerate() {
        let [p0, p1, p2, _] = f.corners;
        let cross = (p1 - p0).cross(p2 - p0);
        let c = (p0 + p1 + p2) * (1.0 / 3.0);
        assert!(cross.dot(c - tiny_center) > 0.0, "tiny sphere face {idx} must point outward");
    }
    s.execute("solid.mirror", &json!({ "handle": tiny_hex, "origin": [2e-10, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] })).expect("tiny involution");
    assert_bbox_near(get_solid(&s, tiny_h).bbox, [9e-10, -1e-10, -1e-10], [1.1e-9, 1e-10, 1e-10], 1e-18);

    // Legacy sphere cache compatibility: old-style inward quad faces [p00, p01, p11, p10] with
    // degenerate poles are repaired to outward winding + triangulated poles across MIRROR, solid.mirror,
    // and DXF round-trip.
    let mut legacy_r = Recipe::new();
    legacy_r.add_feature(1, FeatureOp::Sphere { center: Vec3::new(2.0, 0.0, 0.0), radius: 1.0 });
    let mut legacy_faces = Vec::new();
    for i in 0..8 {
        let t0 = std::f64::consts::PI * (i as f64) / 8.0;
        let t1 = std::f64::consts::PI * ((i + 1) as f64) / 8.0;
        for j in 0..16 {
            let p0 = std::f64::consts::TAU * (j as f64) / 16.0;
            let p1 = std::f64::consts::TAU * ((j + 1) as f64) / 16.0;
            let pt = |t: f64, p: f64| Vec3::new(2.0 + t.sin() * p.cos(), t.sin() * p.sin(), t.cos());
            legacy_faces.push(Face3d { corners: [pt(t0, p0), pt(t0, p1), pt(t1, p1), pt(t1, p0)], hidden_edges: 0 });
        }
    }
    assert!(faces_signed_volume(&legacy_faces) < 0.0, "legacy fixture must start with inward winding");
    let legacy_sol = Solid3d::with_faces(legacy_r, Bounds3::new(Vec3::new(1.0, -1.0, -1.0), Vec3::new(3.0, 1.0, 1.0)), legacy_faces);
    let legacy_h = s.add_entity(EntityKind::Solid3d(legacy_sol)).unwrap();
    s.execute("mirror", &json!({ "handles": [legacy_h.hex()], "p1": [5.0, 0.0], "p2": [5.0, 10.0], "erase": true }))
        .expect("MIRROR on legacy sphere must succeed and repair winding");
    let repaired = get_solid(&s, legacy_h);
    let rep_center = Vec3::new(8.0, 0.0, 0.0);
    assert_eq!(repaired.status, Solid3dStatus::Evaluated);
    assert_bbox_near(repaired.bbox, [7.0, -1.0, -1.0], [9.0, 1.0, 1.0], 1e-7);
    assert!(faces_signed_volume(&repaired.faces) > 0.0, "repaired legacy sphere must have positive signed volume");
    assert!(
        cadcraft_doc::solid3d::faces_are_outward_sphere(&repaired.faces, rep_center, 1.0),
        "every face of repaired legacy sphere (including poles) must be non-degenerate and outward"
    );
    // DXF round-trip of repaired legacy sphere keeps positive signed volume & outward radial normals.
    let leg_dxf = std::env::temp_dir().join(format!("b3_legacy_sphere_{}.dxf", std::process::id()));
    s.execute("saveas", &json!({ "path": leg_dxf.to_str().unwrap() })).expect("save legacy sphere");
    let mut s_leg = Session::new();
    s_leg.execute("open", &json!({ "path": leg_dxf.to_str().unwrap() })).expect("open legacy sphere");
    let _ = std::fs::remove_file(&leg_dxf);
    let reopened_leg = s_leg
        .doc()
        .unwrap()
        .space(&Space::Model)
        .unwrap()
        .iter()
        .find_map(|e| {
            if let EntityKind::Solid3d(sol) = &e.kind
                && sol.bbox.min.x > 6.5
                && sol.bbox.max.x < 9.5
            {
                Some(sol.clone())
            } else {
                None
            }
        })
        .expect("reopened repaired legacy sphere");
    assert!(faces_signed_volume(&reopened_leg.faces) > 0.0, "reopened legacy sphere must keep positive volume");
    assert!(cadcraft_doc::solid3d::faces_are_outward_sphere(&reopened_leg.faces, rep_center, 1.0));

    // Regression (Codex ronda 2 finding 2a): sphere recipe radius 3 carrying a complete outward cache
    // of mismatched radius 1 MUST be repaired to radius 3 instead of staying Evaluated at radius 1.
    let mut mismatch_r = Recipe::new();
    mismatch_r.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 3.0 });
    let wrong_r1_faces = cadcraft_doc::solid3d::sphere_faces(Vec3::ZERO, 1.0, 16, 32);
    let mismatch_sol = Solid3d::with_faces(mismatch_r, Bounds3::new(Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)), wrong_r1_faces);
    let mismatch_h = s.add_entity(EntityKind::Solid3d(mismatch_sol)).unwrap();
    s.execute("mirror", &json!({ "handles": [mismatch_h.hex()], "p1": [0.0, 0.0], "p2": [0.0, 10.0], "erase": true }))
        .expect("MIRROR on mismatched-radius sphere cache must repair to recipe radius 3");
    let fixed_r3 = get_solid(&s, mismatch_h);
    assert_eq!(fixed_r3.status, Solid3dStatus::Evaluated);
    assert_bbox_near(fixed_r3.bbox, [-3.0, -3.0, -3.0], [3.0, 3.0, 3.0], 1e-7);
    assert!(cadcraft_doc::solid3d::faces_are_outward_sphere(&fixed_r3.faces, Vec3::ZERO, 3.0));
    let expected_r3_vol = (4.0 / 3.0) * std::f64::consts::PI * 27.0;
    assert!(faces_signed_volume(&fixed_r3.faces) > expected_r3_vol * 0.9, "repaired sphere must match radius-3 volume");

    // Regression (Codex ronda 2 finding 2b): incomplete 4-face outward sphere stub spanning all 3
    // axes MUST be detected as non-closed and repaired to a complete closed radius-3 sphere proxy.
    let mut stub_r = Recipe::new();
    stub_r.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 3.0 });
    let full_r3 = cadcraft_doc::solid3d::sphere_faces(Vec3::ZERO, 3.0, 16, 32);
    // Pick 4 widely separated faces spanning +/- X, Y, Z so bbox has positive 3D extents yet mesh is open.
    let stub_faces = vec![full_r3[0].clone(), full_r3[128].clone(), full_r3[256].clone(), full_r3[511].clone()];
    assert!(!cadcraft_doc::solid3d::faces_are_outward_sphere(&stub_faces, Vec3::ZERO, 3.0), "4-face stub must fail outward sphere check");
    let stub_sol = Solid3d::with_faces(stub_r, Bounds3::new(Vec3::new(-3.0, -3.0, -3.0), Vec3::new(3.0, 3.0, 3.0)), stub_faces);
    let stub_h = s.add_entity(EntityKind::Solid3d(stub_sol)).unwrap();
    s.execute("solid.mirror", &json!({ "handle": stub_h.hex(), "origin": [0.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] }))
        .expect("solid.mirror on incomplete sphere stub must repair to complete closed proxy");
    let fixed_stub = get_solid(&s, stub_h);
    assert_eq!(fixed_stub.status, Solid3dStatus::Evaluated);
    assert_bbox_near(fixed_stub.bbox, [-3.0, -3.0, -3.0], [3.0, 3.0, 3.0], 1e-7);
    assert!(cadcraft_doc::solid3d::faces_are_outward_sphere(&fixed_stub.faces, Vec3::ZERO, 3.0));
    assert!(faces_signed_volume(&fixed_stub.faces) > expected_r3_vol * 0.9);

    // G07: Face3d triangle [a,b,c,c] and asymmetric quad [a,b,c,d] with distinct hidden_edges, preview, and DXF round-trip.
    let a = Vec3::new(1.0, 0.0, 2.0);
    let b = Vec3::new(4.0, 0.0, 2.0);
    let c = Vec3::new(2.0, 5.0, 2.0);
    let tri_orig = Face3d { corners: [a, b, c, c], hidden_edges: 1 }; // edge 0 (a-b) hidden
    let tri_h = s.add_entity(EntityKind::Face3d(tri_orig.clone())).unwrap();

    let qa = Vec3::new(1.0, 0.0, 3.0);
    let qb = Vec3::new(5.0, 0.0, 3.0);
    let qc = Vec3::new(6.0, 3.0, 3.0);
    let qd = Vec3::new(0.0, 4.0, 3.0);
    let quad_orig = Face3d { corners: [qa, qb, qc, qd], hidden_edges: 1 | 4 }; // edges 0 (qa-qb) and 2 (qc-qd) hidden
    let quad_h = s.add_entity(EntityKind::Face3d(quad_orig.clone())).unwrap();

    // Mirror across x = 0 (y-axis): normal of XY face (0,0,+1) must STAY (0,0,+1)!
    let r_f = s.execute("mirror", &json!({ "handles": [tri_h.hex(), quad_h.hex()], "p1": [0.0, 0.0], "p2": [0.0, 10.0] })).expect("mirror Face3d");
    let m_tri_h = Handle::parse_hex(r_f["handles"][0].as_str().unwrap()).unwrap();
    let m_quad_h = Handle::parse_hex(r_f["handles"][1].as_str().unwrap()).unwrap();

    let EntityKind::Face3d(m_tri) = &s.doc().unwrap().entity(m_tri_h).unwrap().kind else { panic!("tri") };
    let n_tri_orig = (b - a).cross(c - a).normalized();
    let n_tri_mir = (m_tri.corners[1] - m_tri.corners[0]).cross(m_tri.corners[2] - m_tri.corners[0]).normalized();
    assert!(n_tri_orig.z > 0.999 && n_tri_mir.z > 0.999, "reflected triangle cross must keep +Z outward normal");
    assert_eq!(m_tri.corners[2], m_tri.corners[3], "triangle convention corners[2]==corners[3] preserved");
    // Reflected physical edge (a'-b') is now closing edge (2->0 and 3->0): bit 2 (4) and bit 3 (8) set, bits 0 & 1 clear.
    assert_eq!(m_tri.hidden_edges & 0x07, 4, "hidden edge a'-b' must map to triangle edge 2");
    assert!((m_tri.corners[0] - Vec3::new(-1.0, 0.0, 2.0)).len() < 1e-9);
    assert!((m_tri.corners[1] - Vec3::new(-2.0, 5.0, 2.0)).len() < 1e-9);
    assert!((m_tri.corners[2] - Vec3::new(-4.0, 0.0, 2.0)).len() < 1e-9);

    let EntityKind::Face3d(m_quad) = &s.doc().unwrap().entity(m_quad_h).unwrap().kind else { panic!("quad") };
    let n_quad_mir = (m_quad.corners[1] - m_quad.corners[0]).cross(m_quad.corners[2] - m_quad.corners[0]).normalized();
    assert!(n_quad_mir.z > 0.999, "reflected quad cross must keep +Z outward normal");
    // Quad [qa', qd', qc', qb']: old edge 0 (qa-qb) -> new edge 3 (bit 8); old edge 2 (qc-qd) -> new edge 1 (bit 2).
    assert_eq!(m_quad.hidden_edges, 2 | 8, "quad hidden edges must remap 0->3 and 2->1");
    assert!((m_quad.corners[0] - Vec3::new(-1.0, 0.0, 3.0)).len() < 1e-9);
    assert!((m_quad.corners[1] - Vec3::new(0.0, 4.0, 3.0)).len() < 1e-9);
    assert!((m_quad.corners[2] - Vec3::new(-6.0, 3.0, 3.0)).len() < 1e-9);
    assert!((m_quad.corners[3] - Vec3::new(-5.0, 0.0, 3.0)).len() < 1e-9);

    // DXF round-trip preserves mirrored Face3d corners and hidden_edges.
    let dxf_path = std::env::temp_dir().join(format!("b3_g07_face3d_{}.dxf", std::process::id()));
    s.execute("saveas", &json!({ "path": dxf_path.to_str().unwrap() })).expect("save G07");
    let mut s2 = Session::new();
    s2.execute("open", &json!({ "path": dxf_path.to_str().unwrap() })).expect("open G07");
    let _ = std::fs::remove_file(&dxf_path);
    let reopened_faces: Vec<&Face3d> = s2
        .doc()
        .unwrap()
        .space(&Space::Model)
        .unwrap()
        .iter()
        .filter_map(|e| if let EntityKind::Face3d(f) = &e.kind { Some(f) } else { None })
        .collect();
    assert!(reopened_faces.iter().any(|f| f.hidden_edges == (2 | 8) && (f.corners[2] - Vec3::new(-6.0, 3.0, 3.0)).len() < 1e-6));
    assert!(reopened_faces.iter().any(|f| (f.hidden_edges & 0x07) == 4 && (f.corners[2] - Vec3::new(-4.0, 0.0, 2.0)).len() < 1e-6));
}

#[test]
fn mirror_boolean_b01_mirrored_target() {
    // B01: stock [0..100] mirrored across x=70 -> [40..140], subtract fixed drill at (110, 40).
    let mut s = Session::new();
    let stock_hex =
        s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [100.0, 100.0, 50.0] })).unwrap()["handle"].as_str().unwrap().to_string();
    s.execute("mirror", &json!({ "handles": [stock_hex], "p1": [70.0, 0.0], "p2": [70.0, 100.0], "erase": true })).expect("mirror stock");
    let drill_hex = s
        .execute("solid.cylinder", &json!({ "center": [110.0, 40.0, -5.0], "radius": 10.0, "height": 60.0, "axis": [0.0, 0.0, 1.0] }))
        .unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let sub_hex = s.execute("solid.subtract", &json!({ "target": stock_hex, "tool": drill_hex })).expect("B01 subtract")["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let sub_h = Handle::parse_hex(&sub_hex).unwrap();
    let sub_sol = get_solid(&s, sub_h);
    assert!(
        sub_sol.recipe.features.iter().any(|f| f.id == 2 && matches!(f.op, FeatureOp::Mirror { target_id: 1, .. })),
        "target_map must remap Mirror target_id to stock primitive id 1: {:?}",
        sub_sol.recipe.features
    );
    assert_drilled_block_hole(&sub_sol, (40.0, 140.0), Vec2::new(110.0, 40.0), Vec2::new(70.0, 40.0));
}

#[test]
fn mirror_boolean_b02_mirrored_tool() {
    // B02: stock [0..100], drill at (25, 40) mirrored across x=50 -> (75, 40), subtract mirrored drill.
    let mut s = Session::new();
    let stock_hex =
        s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [100.0, 100.0, 50.0] })).unwrap()["handle"].as_str().unwrap().to_string();
    let drill_hex = s
        .execute("solid.cylinder", &json!({ "center": [25.0, 40.0, -5.0], "radius": 10.0, "height": 60.0, "axis": [0.0, 0.0, 1.0] }))
        .unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    s.execute("mirror", &json!({ "handles": [drill_hex], "p1": [50.0, 0.0], "p2": [50.0, 100.0], "erase": true })).expect("mirror drill");
    let sub_hex = s.execute("solid.subtract", &json!({ "target": stock_hex, "tool": drill_hex })).expect("B02 subtract")["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let sub_h = Handle::parse_hex(&sub_hex).unwrap();
    let sub_sol = get_solid(&s, sub_h);
    assert!(
        sub_sol.recipe.features.iter().any(|f| f.id == 3 && matches!(f.op, FeatureOp::Mirror { target_id: 2, .. })),
        "tool_map must remap Mirror target_id to cylinder primitive id 2 (node id 3): {:?}",
        sub_sol.recipe.features
    );
    // Hole must be at (75, 40) and solid cap must cover original drill spot (25, 40).
    assert_drilled_block_hole(&sub_sol, (0.0, 100.0), Vec2::new(75.0, 40.0), Vec2::new(25.0, 40.0));
}

#[test]
fn mirror_boolean_b03_mirror_already_booleaned_body_and_dxf() {
    // B03: drill off-center hole at (25, 40), THEN mirror the booleaned body across x=50 -> hole moves to (75, 40).
    init_io_hooks();
    let mut s = Session::new();
    let stock_hex =
        s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [100.0, 100.0, 50.0] })).unwrap()["handle"].as_str().unwrap().to_string();
    let drill_hex = s
        .execute("solid.cylinder", &json!({ "center": [25.0, 40.0, -5.0], "radius": 10.0, "height": 60.0, "axis": [0.0, 0.0, 1.0] }))
        .unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let sub_hex =
        s.execute("solid.subtract", &json!({ "target": stock_hex, "tool": drill_hex, "delete_operands": true })).expect("initial drill")["handle"]
            .as_str()
            .unwrap()
            .to_string();
    let sub_h = Handle::parse_hex(&sub_hex).unwrap();

    s.execute("mirror", &json!({ "handles": [sub_hex], "p1": [50.0, 0.0], "p2": [50.0, 100.0], "erase": true })).expect("B03 mirror drilled body");
    let mir_sol = get_solid(&s, sub_h);
    assert_drilled_block_hole(&mir_sol, (0.0, 100.0), Vec2::new(75.0, 40.0), Vec2::new(25.0, 40.0));

    // Snapshot & DXF round-trip preserve IntersectionCurves and hole location (75, 40).
    let dxf_path = std::env::temp_dir().join(format!("b3_b03_drilled_{}.dxf", std::process::id()));
    s.execute("saveas", &json!({ "path": dxf_path.to_str().unwrap() })).expect("save B03");
    let mut s2 = Session::new();
    s2.execute("open", &json!({ "path": dxf_path.to_str().unwrap() })).expect("open B03");
    let _ = std::fs::remove_file(&dxf_path);
    let reopened_sol = s2
        .doc()
        .unwrap()
        .space(&Space::Model)
        .unwrap()
        .iter()
        .find_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some(sol.clone()) } else { None })
        .expect("reopened B03 solid");
    assert_drilled_block_hole(&reopened_sol, (0.0, 100.0), Vec2::new(75.0, 40.0), Vec2::new(25.0, 40.0));

    // Subsequent boolean on the mirrored drilled body: strictly transversal boss on X=[80..120], Y=[5..25], Z=[10..40]
    // (disjoint from the hole at (75,40) r=10 and non-coplanar with all outer stock faces).
    let boss_hex =
        s.execute("solid.box", &json!({ "origin": [80.0, 5.0, 10.0], "size": [40.0, 20.0, 30.0] })).unwrap()["handle"].as_str().unwrap().to_string();
    let u_hex = s.execute("solid.union", &json!({ "target": sub_hex, "tool": boss_hex })).expect("union after B03 mirror")["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let u_eval = BrepSolid::evaluate_solid(&get_solid(&s, Handle::parse_hex(&u_hex).unwrap())).expect("eval union");
    let u_mesh = u_eval.triangulate(0.05).expect("union mesh");
    u_mesh.validate_closed_manifold().expect("union after B03 closed manifold");
    let exp_u_vol = 500_000.0 - std::f64::consts::PI * 100.0 * 50.0 + 12_000.0; // outside overlap 20*20*30 = 12000
    assert!((u_mesh.signed_volume() - exp_u_vol).abs() <= 0.01 * exp_u_vol);
}

#[test]
fn mirror_mixed_selection_mirrtext_locked_layers_undo_redo_and_dxf() {
    // C04 + C05 + C06.
    init_io_hooks();
    let mut s = Session::new();

    // C04: mixed selection L + line (1,1,0)->(3,2,0) + text "ABC" (MIRRTEXT=0) via G03 (y = x + 1).
    let (l_hex, l_h) = create_chiral_l(&mut s);
    let line_hex = s.execute("line", &json!({ "points": [[1.0, 1.0], [3.0, 2.0]] })).unwrap()["handles"][0].as_str().unwrap().to_string();
    let txt_hex = s.execute("text", &json!({ "at": [2.0, 2.0], "height": 1.0, "text": "ABC", "rotation": 0.0 })).unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let line_h = Handle::parse_hex(&line_hex).unwrap();
    let txt_h = Handle::parse_hex(&txt_hex).unwrap();

    let mix_res =
        s.execute("mirror", &json!({ "handles": [l_hex, line_hex, txt_hex], "p1": [0.0, 1.0], "p2": [3.0, 4.0] })).expect("C04 mixed mirror");
    let mh_l = Handle::parse_hex(mix_res["handles"][0].as_str().unwrap()).unwrap();
    let mh_line = Handle::parse_hex(mix_res["handles"][1].as_str().unwrap()).unwrap();
    let mh_txt = Handle::parse_hex(mix_res["handles"][2].as_str().unwrap()).unwrap();

    assert_bbox_near(get_solid(&s, mh_l).bbox, [-1.0, 1.0, 0.0], [5.0, 9.0, 4.0], 1e-7);
    let EntityKind::Line(ml) = &s.doc().unwrap().entity(mh_line).unwrap().kind else { panic!("line") };
    assert!((ml.a - Vec3::new(0.0, 2.0, 0.0)).len() < 1e-9 && (ml.b - Vec3::new(1.0, 4.0, 0.0)).len() < 1e-9, "mirrored line: {ml:?}");
    let EntityKind::Text(mt) = &s.doc().unwrap().entity(mh_txt).unwrap().kind else { panic!("text") };
    assert!(mt.rotation.abs() < 1e-9, "MIRRTEXT=0 keeps readable text rotation");

    // Pure planar selection still gets GPU drag path (SelectThen::drag returns Some).
    s.set_selection(vec![line_h, txt_h]);
    s.start("mirror").unwrap();
    s.input(Input::Point(Vec2::new(0.0, 1.0))).unwrap();
    assert!(s.drag(Vec2::new(3.0, 4.0)).is_some(), "pure planar MIRROR must keep GPU drag path");
    s.cancel();

    // C06a: UNDO/REDO on copy mode (mix_res) and in-place mode (erase:true).
    s.execute("undo", &json!({})).expect("undo copy mirror");
    assert!(s.doc().unwrap().entity(mh_l).is_none(), "undo must remove mirrored copy");
    assert!(s.doc().unwrap().entity(l_h).is_some());
    s.execute("redo", &json!({})).expect("redo copy mirror");
    assert_bbox_near(get_solid(&s, mh_l).bbox, [-1.0, 1.0, 0.0], [5.0, 9.0, 4.0], 1e-7);

    let l_before_inplace = get_solid(&s, l_h);
    s.execute("mirror", &json!({ "handles": [l_hex], "p1": [6.0, 0.0], "p2": [6.0, 10.0], "erase": true })).expect("in-place mirror");
    let l_after_inplace = get_solid(&s, l_h);
    assert_bbox_near(l_after_inplace.bbox, [4.0, 0.0, 0.0], [12.0, 6.0, 4.0], 1e-7);
    s.execute("undo", &json!({})).expect("undo in-place");
    assert_eq!(get_solid(&s, l_h), l_before_inplace);
    s.execute("redo", &json!({})).expect("redo in-place");
    assert_eq!(get_solid(&s, l_h), l_after_inplace);

    // C05: Locked layer behavior.
    s.execute("layer.new", &json!({ "name": "LOCKED_S" })).unwrap();
    let (locked_hex, locked_h) = create_box_b(&mut s);
    s.doc_mut().unwrap().modify_entity(locked_h, |e| e.common.layer = "LOCKED_S".into()).unwrap();
    s.execute("layer.set", &json!({ "name": "LOCKED_S", "locked": true })).unwrap();
    let locked_orig = get_solid(&s, locked_h);
    let (free_hex, free_h) = create_box_b(&mut s);

    // MIRROR Copy (erase:false) copies locked + unlocked, originals untouched.
    let copy_lock = s.execute("mirror", &json!({ "handles": [locked_hex, free_hex], "p1": [12.0, 0.0], "p2": [12.0, 10.0] })).expect("copy locked");
    assert_eq!(copy_lock["handles"].as_array().unwrap().len(), 2);
    assert_eq!(get_solid(&s, locked_h), locked_orig);
    let locked_copy_h = Handle::parse_hex(copy_lock["handles"][0].as_str().unwrap()).unwrap();
    assert_bbox_near(get_solid(&s, locked_copy_h).bbox, [14.0, 4.0, 6.0], [22.0, 10.0, 10.0], 1e-7);

    // Interactive MIRROR preview includes locked solid (default Copy policy).
    s.set_selection(vec![locked_h]);
    s.start("mirror").unwrap();
    s.input(Input::Point(Vec2::new(12.0, 0.0))).unwrap();
    let lock_prev = s.preview(Vec2::new(12.0, 10.0));
    let lock_prev_sol = lock_prev.iter().find_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some(sol) } else { None }).expect("locked preview");
    assert_bbox_near(lock_prev_sol.bbox, [14.0, 4.0, 6.0], [22.0, 10.0, 10.0], 1e-7);
    s.cancel();

    // MIRROR erase:true skips locked solid and edits unlocked solid.
    let erase_lock = s
        .execute("mirror", &json!({ "handles": [locked_hex, free_hex], "p1": [12.0, 0.0], "p2": [12.0, 10.0], "erase": true }))
        .expect("erase locked");
    assert_eq!(erase_lock["handles"].as_array().unwrap().len(), 1);
    assert_eq!(get_solid(&s, locked_h), locked_orig, "locked solid must be skipped on erase:true");
    assert_bbox_near(get_solid(&s, free_h).bbox, [14.0, 4.0, 6.0], [22.0, 10.0, 10.0], 1e-7);

    // solid.mirror (in-place) returns explicit error on locked layer.
    assert!(s.execute("solid.mirror", &json!({ "handle": locked_hex, "origin": [12.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] })).is_err());
    assert_eq!(get_solid(&s, locked_h), locked_orig);

    // C06b: DXF persistence round-trip for mirrored L, oblique mirrored cylinder, and mirrored sphere + pick.
    let mut sd = Session::new();
    let (dl_hex, _) = create_chiral_l(&mut sd);
    sd.execute("mirror", &json!({ "handles": [dl_hex], "p1": [6.0, 0.0], "p2": [6.0, 10.0], "erase": true })).unwrap();
    let dcyl_hex = sd
        .execute("solid.cylinder", &json!({ "center": [3.0, -2.0, 5.0], "radius": 10.0, "height": 17.0, "axis": [1.0, 2.0, 2.0] }))
        .unwrap()["handle"]
        .as_str()
        .unwrap()
        .to_string();
    sd.execute("solid.mirror", &json!({ "handle": dcyl_hex, "origin": [2.0, 1.0, 7.0], "normal": [2.0, -1.0, 2.0] })).unwrap();
    let dsph_hex = sd.execute("solid.sphere", &json!({ "center": [2.0, 4.0, 6.0], "radius": 3.0 })).unwrap()["handle"].as_str().unwrap().to_string();
    sd.execute("solid.mirror", &json!({ "handle": dsph_hex, "origin": [12.0, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] })).unwrap();

    let dxf_path = std::env::temp_dir().join(format!("b3_c06_roundtrip_{}.dxf", std::process::id()));
    sd.execute("saveas", &json!({ "path": dxf_path.to_str().unwrap() })).expect("save C06");
    let mut sr = Session::new();
    sr.execute("open", &json!({ "path": dxf_path.to_str().unwrap() })).expect("open C06");
    let _ = std::fs::remove_file(&dxf_path);

    let reopened: Vec<(Handle, Solid3d)> = sr
        .doc()
        .unwrap()
        .space(&Space::Model)
        .unwrap()
        .iter()
        .filter_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some((e.handle, sol.clone())) } else { None })
        .collect();
    assert_eq!(reopened.len(), 3, "expected L, cylinder, and sphere after DXF reopen");

    // Check L reopened: FeatureOp::Mirror, bbox, B-Rep re-eval, and pick.
    let (rl_h, rl) =
        reopened.iter().find(|(_, s)| s.recipe.features.iter().any(|f| matches!(f.op, FeatureOp::Extrusion { .. }))).expect("reopened L");
    assert!(rl.recipe.features.iter().any(|f| matches!(f.op, FeatureOp::Mirror { target_id: 1, .. })));
    assert_bbox_near(rl.bbox, [4.0, 0.0, 0.0], [12.0, 6.0, 4.0], 1e-6);
    let rl_eval = BrepSolid::evaluate_solid(rl).expect("re-eval reopened L");
    let rl_mesh = rl_eval.triangulate(0.05).unwrap();
    rl_mesh.validate_closed_manifold().unwrap();
    assert!((rl_mesh.signed_volume() - 112.0).abs() <= 1e-6 * 112.0);
    assert_eq!(cadcraft_engine::select::pick(sr.doc().unwrap(), &Space::Model, Vec2::new(12.0, 4.0), 0.5), Some(*rl_h));

    // Check cylinder reopened: FeatureOp::Mirror + B-Rep re-eval.
    let (_, rcyl) =
        reopened.iter().find(|(_, s)| s.recipe.features.iter().any(|f| matches!(f.op, FeatureOp::Cylinder { .. }))).expect("reopened cyl");
    assert!(rcyl.recipe.features.iter().any(|f| matches!(f.op, FeatureOp::Mirror { target_id: 1, .. })));
    let rcyl_mesh = BrepSolid::evaluate_solid(rcyl).expect("re-eval reopened cyl").triangulate(0.02).unwrap();
    rcyl_mesh.validate_closed_manifold().unwrap();
    assert!(rcyl_mesh.signed_volume() > 0.0);

    // Check sphere reopened: FeatureOp::Mirror, outward winding preserved, bbox (19..25, 1..7, 3..9).
    let (_, rsph) =
        reopened.iter().find(|(_, s)| s.recipe.features.iter().any(|f| matches!(f.op, FeatureOp::Sphere { .. }))).expect("reopened sphere");
    assert!(rsph.recipe.features.iter().any(|f| matches!(f.op, FeatureOp::Mirror { target_id: 1, .. })));
    assert_bbox_near(rsph.bbox, [19.0, 1.0, 3.0], [25.0, 7.0, 9.0], 1e-6);
    assert!(faces_signed_volume(&rsph.faces) > 0.0, "reopened mirrored sphere must keep outward winding");
}

#[test]
fn mirror_hostile_inputs_atomicity_and_b2_h04_control() {
    let mut s = Session::new();
    let (box_hex, box_h) = create_box_b(&mut s);
    let (line_hex, line_h) = {
        let r = s.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).unwrap();
        let hex = r["handles"][0].as_str().unwrap().to_string();
        let h = Handle::parse_hex(&hex).unwrap();
        (hex, h)
    };
    let (sph_hex, sph_h) = {
        let r = s.execute("solid.sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 5.0 })).unwrap();
        let hex = r["handle"].as_str().unwrap().to_string();
        let h = Handle::parse_hex(&hex).unwrap();
        (hex, h)
    };

    let snapshot_doc = |s: &Session| -> (usize, Solid3d, EntityKind, Solid3d) {
        let doc = s.doc().unwrap();
        (doc.space(&Space::Model).unwrap().len(), get_solid(s, box_h), doc.entity(line_h).unwrap().kind.clone(), get_solid(s, sph_h))
    };
    let before = snapshot_doc(&s);

    // Coincident points, overflowing difference, malformed arrays/strings, far overflow x=1e308, precision collapse x=1e17
    // on both solo and mixed selection [valid_line, box] in BOTH Copy (erase:false) and erase:true modes!
    let bad_mirror_calls = [
        json!({ "handles": [line_hex, box_hex], "p1": [5.0, 5.0], "p2": [5.0, 5.0] }),
        json!({ "handles": [line_hex, box_hex], "p1": [-1e308, 0.0], "p2": [1e308, 0.0] }),
        json!({ "handles": [line_hex, box_hex], "p1": [0.0, 0.0, "bad"], "p2": [0.0, 10.0] }),
        json!({ "handles": [line_hex, box_hex], "p1": [0.0, 0.0, 0.0, 0.0], "p2": [0.0, 10.0] }),
        json!({ "handles": [line_hex, box_hex], "p1": [1e308, 0.0], "p2": [1e308, 10.0] }),
        json!({ "handles": [line_hex, box_hex], "p1": [1e308, 0.0], "p2": [1e308, 10.0], "erase": true }),
        json!({ "handles": [line_hex, box_hex], "p1": [1e17, 0.0], "p2": [1e17, 10.0] }),
        json!({ "handles": [line_hex, box_hex], "p1": [1e17, 0.0], "p2": [1e17, 10.0], "erase": true }),
        json!({ "handles": [line_hex, sph_hex], "p1": [1e17, 0.0], "p2": [1e17, 10.0] }),
    ];
    for payload in bad_mirror_calls {
        assert!(s.execute("mirror", &payload).is_err(), "hostile MIRROR {payload} must fail");
        assert_eq!(snapshot_doc(&s), before, "hostile MIRROR {payload} must leave entire drawing atomically untouched");
    }

    // Hostile solid.mirror: missing handle, non-solid handle, zero normal, far plane x=1e308, x=1e17.
    for payload in [
        json!({ "handle": "deadbeef", "normal": [1.0, 0.0, 0.0] }),
        json!({ "handle": line_hex, "normal": [1.0, 0.0, 0.0] }),
        json!({ "handle": box_hex, "normal": [0.0, 0.0, 0.0] }),
        json!({ "handle": box_hex, "origin": [1e308, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] }),
        json!({ "handle": box_hex, "origin": [1e17, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] }),
        json!({ "handle": sph_hex, "origin": [1e17, 0.0, 0.0], "normal": [1.0, 0.0, 0.0] }),
    ] {
        assert!(s.execute("solid.mirror", &payload).is_err(), "hostile solid.mirror {payload} must fail");
        assert_eq!(snapshot_doc(&s), before, "hostile solid.mirror must leave drawing untouched");
    }

    // Finite huge normal [1e308, 0, 0] is robustly normalized and succeeds cleanly!
    let huge_n_res = s
        .execute("solid.mirror", &json!({ "handle": box_hex, "origin": [6.0, 0.0, 0.0], "normal": [1e308, 0.0, 0.0], "copy": true }))
        .expect("huge finite normal must normalize cleanly");
    let huge_h = Handle::parse_hex(huge_n_res["handle"].as_str().unwrap()).unwrap();
    assert_bbox_near(get_solid(&s, huge_h).bbox, [2.0, 4.0, 6.0], [10.0, 10.0, 10.0], 1e-7);

    // Interactive coincident second point & precision-collapse error keep original intact, echo error, and preview empty.
    let count_pre_inter = s.doc().unwrap().space(&Space::Model).unwrap().len();
    s.set_selection(vec![line_h, box_h]);
    s.start("mirror").unwrap();
    s.input(Input::Point(Vec2::new(1e17, 0.0))).unwrap();
    // Coincident second point keeps prompting without transitioning to ask_erase.
    s.input(Input::Point(Vec2::new(1e17, 0.0))).unwrap();
    assert!(s.prompting());
    assert!(s.preview(Vec2::new(1e17, 10.0)).is_empty(), "invalid mixed selection at x=1e17 must produce empty preview");
    s.input(Input::Point(Vec2::new(1e17, 10.0))).unwrap();
    s.input(Input::Keyword("No".into())).unwrap();
    assert!(s.prompting(), "interactive commit error at x=1e17 must reject instead of completing");
    assert_eq!(s.doc().unwrap().space(&Space::Model).unwrap().len(), count_pre_inter, "interactive error must not add copies");
    s.cancel();
    assert_eq!(get_solid(&s, box_h), before.1);
    assert_eq!(s.doc().unwrap().entity(line_h).unwrap().kind, before.2);

    // Corrupt recipes (empty, dangling Mirror antecedent, duplicate IDs, hybrid Sphere+Box, u64::MAX):
    // reject both solo AND as 2nd object in multi-selection, and return empty preview!
    let mut empty_sol = Solid3d::new(Recipe::new());
    assert!(!empty_sol.mirror(Vec3::ZERO, Vec3::X));

    let mut dangling_r = Recipe::new();
    dangling_r.add_feature(1, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 10.0, 10.0) });
    dangling_r.add_feature(2, FeatureOp::Mirror { target_id: 99, origin: Vec3::ZERO, normal: Vec3::X });
    let mut dup_r = Recipe::new();
    dup_r.add_feature(1, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 10.0, 10.0) });
    dup_r.add_feature(1, FeatureOp::Mirror { target_id: 1, origin: Vec3::ZERO, normal: Vec3::X });
    let mut hybrid_r = Recipe::new();
    hybrid_r.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 5.0 });
    hybrid_r.add_feature(2, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 10.0, 10.0) });
    let mut max_r = Recipe::new();
    max_r.add_feature(u64::MAX, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 10.0, 10.0) });

    let seed_faces = get_solid(&s, box_h).faces;
    for bad_r in [Recipe::new(), dangling_r, dup_r, hybrid_r, max_r] {
        let mut bad_sol = Solid3d::with_faces(bad_r, Bounds3::new(Vec3::ZERO, Vec3::new(10.0, 10.0, 10.0)), seed_faces.clone());
        let bad_orig = bad_sol.clone();
        assert!(!bad_sol.mirror(Vec3::new(6.0, 0.0, 0.0), Vec3::X), "corrupt recipe must fail Solid3d::mirror");
        assert_eq!(bad_sol, bad_orig);

        let bad_h = s.add_entity(EntityKind::Solid3d(bad_sol)).unwrap();
        let count_pre = s.doc().unwrap().space(&Space::Model).unwrap().len();
        assert!(s.execute("mirror", &json!({ "handles": [box_hex, bad_h.hex()], "p1": [12.0, 0.0], "p2": [12.0, 10.0] })).is_err());
        assert_eq!(s.doc().unwrap().space(&Space::Model).unwrap().len(), count_pre, "atomic failure when 2nd candidate has corrupt recipe");

        // Preview of mixed [valid_box, corrupt_solid] must be empty (no partial preview).
        s.set_selection(vec![box_h, bad_h]);
        s.start("mirror").unwrap();
        s.input(Input::Point(Vec2::new(12.0, 0.0))).unwrap();
        assert!(s.preview(Vec2::new(12.0, 10.0)).is_empty(), "corrupt solid in selection must suppress partial preview");
        s.cancel();
    }

    // B2 H04 control: EntityKind::transform on Solid3d still rejects det<0 (Mat3::mirror), shear, and non-uniform scale,
    // while positive uniform similarity still works.
    let mut sol_kind = EntityKind::Solid3d(get_solid(&s, box_h));
    let sol_kind_orig = sol_kind.clone();
    sol_kind.transform(&Mat3::mirror(Vec2::new(12.0, 0.0), Vec2::new(12.0, 10.0)), cadcraft_geom::Vec3::Z);
    assert_eq!(sol_kind, sol_kind_orig, "EntityKind::transform must NOT silently reflect Solid3d (H04 policy)");
    sol_kind.transform(&Mat3 { a: 1.0, b: 0.0, c: 0.5, d: 1.0, e: 0.0, f: 0.0 }, cadcraft_geom::Vec3::Z); // shear
    assert_eq!(sol_kind, sol_kind_orig, "EntityKind::transform must reject shear on Solid3d");
    sol_kind.transform(&Mat3 { a: 2.0, b: 0.0, c: 0.0, d: 3.0, e: 0.0, f: 0.0 }, cadcraft_geom::Vec3::Z); // non-uniform scale
    assert_eq!(sol_kind, sol_kind_orig, "EntityKind::transform must reject non-uniform scale on Solid3d");
    sol_kind.transform(&Mat3::translate(Vec2::new(5.0, 0.0)), cadcraft_geom::Vec3::Z);
    assert_ne!(sol_kind, sol_kind_orig, "positive similarity translation still works on EntityKind::transform");

    // Regression (Codex review finding 1): short mirror line p1=(0,0) -> p2=(0, 1e-10) and long line
    // p1=(0,0) -> p2=(0, 1e100) must apply the EXACT SAME reflection to both Solid3d AND planar Line
    // across copy, in-place (erase:true), and interactive preview!
    for p2_y in [1e-10, 1e100] {
        let mut sm = Session::new();
        let (b_hex, b_h) = create_box_b(&mut sm); // X=[2..10]
        let ln_hex = sm.execute("line", &json!({ "points": [[2.0, 1.0], [5.0, 1.0]] })).unwrap()["handles"][0].as_str().unwrap().to_string();
        let ln_h = Handle::parse_hex(&ln_hex).unwrap();

        // Preview reflects BOTH box and line identically.
        sm.set_selection(vec![b_h, ln_h]);
        sm.start("mirror").unwrap();
        sm.input(Input::Point(Vec2::new(0.0, 0.0))).unwrap();
        let prev = sm.preview(Vec2::new(0.0, p2_y));
        let prev_box = prev.iter().find_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some(sol) } else { None }).expect("preview box");
        let prev_line = prev
            .iter()
            .find_map(|e| {
                if let EntityKind::Line(l) = &e.kind
                    && (l.a.y - 1.0).abs() < 1e-6
                {
                    Some(l)
                } else {
                    None
                }
            })
            .expect("preview line");
        assert_bbox_near(prev_box.bbox, [-10.0, 4.0, 6.0], [-2.0, 10.0, 10.0], 1e-7);
        assert!((prev_line.a.x + 2.0).abs() < 1e-7 && (prev_line.b.x + 5.0).abs() < 1e-7, "preview line must mirror to [-2,-5], got {prev_line:?}");
        sm.cancel();

        // Copy mode reflects BOTH box and line.
        let r_copy = sm.execute("mirror", &json!({ "handles": [b_hex, ln_hex], "p1": [0.0, 0.0], "p2": [0.0, p2_y] })).expect("mixed copy");
        let c_box_h = Handle::parse_hex(r_copy["handles"][0].as_str().unwrap()).unwrap();
        let c_ln_h = Handle::parse_hex(r_copy["handles"][1].as_str().unwrap()).unwrap();
        assert_bbox_near(get_solid(&sm, c_box_h).bbox, [-10.0, 4.0, 6.0], [-2.0, 10.0, 10.0], 1e-7);
        let EntityKind::Line(cl) = &sm.doc().unwrap().entity(c_ln_h).unwrap().kind else { panic!("line") };
        assert!((cl.a.x + 2.0).abs() < 1e-7 && (cl.b.x + 5.0).abs() < 1e-7, "copied line must mirror to [-2,-5], got {cl:?}");

        // Erase:true (in-place) reflects BOTH box and line.
        sm.execute("mirror", &json!({ "handles": [b_hex, ln_hex], "p1": [0.0, 0.0], "p2": [0.0, p2_y], "erase": true })).expect("mixed erase");
        assert_bbox_near(get_solid(&sm, b_h).bbox, [-10.0, 4.0, 6.0], [-2.0, 10.0, 10.0], 1e-7);
        let EntityKind::Line(el) = &sm.doc().unwrap().entity(ln_h).unwrap().kind else { panic!("line") };
        assert!((el.a.x + 2.0).abs() < 1e-7 && (el.b.x + 5.0).abs() < 1e-7, "edited line must mirror to [-2,-5], got {el:?}");
    }

    // Regression (Codex review finding 3): long thin plate (1e12 × 100 × 0.01) mirrored across x = 0
    // succeeds via both MIRROR and solid.mirror with Z=0.01 intact, while far plane z=1e14 fails atomically.
    let mut sp = Session::new();
    let plate_hex = sp.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [1e12, 100.0, 0.01] })).expect("create thin plate")["handle"]
        .as_str()
        .unwrap()
        .to_string();
    let plate_h = Handle::parse_hex(&plate_hex).unwrap();
    sp.execute("mirror", &json!({ "handles": [plate_hex], "p1": [0.0, 0.0], "p2": [0.0, 100.0], "erase": true }))
        .expect("exact x=0 mirror of thin 1e12×100×0.01 plate must succeed");
    let mirrored_plate = get_solid(&sp, plate_h);
    assert_bbox_near(mirrored_plate.bbox, [-1e12, 0.0, 0.0], [0.0, 100.0, 0.01], 1e-3);
    assert!((mirrored_plate.bbox.max.z - 0.01).abs() < 1e-12 && mirrored_plate.bbox.min.z.abs() < 1e-12);
    assert!(sp.execute("solid.mirror", &json!({ "handle": plate_hex, "origin": [0.0, 0.0, 1e14], "normal": [0.0, 0.0, 1.0] })).is_err());
    assert_eq!(get_solid(&sp, plate_h), mirrored_plate, "rejected far-Z mirror must leave plate untouched");
}
