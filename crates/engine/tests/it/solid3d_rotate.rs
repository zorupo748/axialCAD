//! Integration tests for 3D solid rotation (`ROTATE` and `solid.rotate`):
//! real B-Rep geometry rotation, visible mesh coherence, selection picking,
//! pivot/axis semantics, undo/redo, DXF persistence, booleans after rotation,
//! and invalid-input rejection.

use cadcraft_brep::BrepSolid;
use cadcraft_doc::solid3d::{FeatureOp, Solid3d, Solid3dStatus};
use cadcraft_doc::{Bounds3, EntityKind, Handle, Space};
use cadcraft_engine::Session;
use cadcraft_engine::cmd::file::{IoHooks, set_io};
use cadcraft_geom::{Mat3, Vec2};
use serde_json::json;

fn init_io_hooks() {
    set_io(IoHooks {
        read: |bytes, name| cadcraft_io::read(bytes, name).map_err(|e| e.to_string()),
        write: |doc, name| cadcraft_io::write(doc, name).map_err(|e| e.to_string()),
        plot: None,
    });
}

fn assert_bbox_near(actual: Bounds3, min: [f64; 3], max: [f64; 3], tol: f64) {
    assert!((actual.min.x - min[0]).abs() <= tol, "min.x: got {}, expected {} (tol {tol})", actual.min.x, min[0]);
    assert!((actual.min.y - min[1]).abs() <= tol, "min.y: got {}, expected {} (tol {tol})", actual.min.y, min[1]);
    assert!((actual.min.z - min[2]).abs() <= tol, "min.z: got {}, expected {} (tol {tol})", actual.min.z, min[2]);
    assert!((actual.max.x - max[0]).abs() <= tol, "max.x: got {}, expected {} (tol {tol})", actual.max.x, max[0]);
    assert!((actual.max.y - max[1]).abs() <= tol, "max.y: got {}, expected {} (tol {tol})", actual.max.y, max[1]);
    assert!((actual.max.z - max[2]).abs() <= tol, "max.z: got {}, expected {} (tol {tol})", actual.max.z, max[2]);
}

fn faces_bounds(solid: &Solid3d) -> Bounds3 {
    let mut b = Bounds3::EMPTY;
    for face in &solid.faces {
        for c in &face.corners {
            b.add_point(*c);
        }
    }
    b
}

fn get_solid(s: &Session, handle: Handle) -> Solid3d {
    let doc = s.doc().expect("doc");
    let ent = doc.entity(handle).expect("solid entity");
    let EntityKind::Solid3d(solid) = &ent.kind else {
        panic!("expected Solid3d for handle {}", handle.hex());
    };
    solid.clone()
}

#[test]
fn rotate_command_rotates_solid3d_geometry_mesh_and_bbox() {
    let mut s = Session::new();
    let res = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [100.0, 40.0, 20.0] })).expect("create box");
    let handle_hex = res["handle"].as_str().expect("handle str").to_string();
    let handle = Handle::parse_hex(&handle_hex).expect("valid handle");

    s.execute("rotate", &json!({ "handles": [handle_hex], "base": [0.0, 0.0], "angle": 90.0 })).expect("rotate box");

    let solid = get_solid(&s, handle);
    assert_eq!(solid.status, Solid3dStatus::Evaluated);
    assert!(solid.recipe.features.iter().any(|f| matches!(f.op, FeatureOp::Rotation { .. })));

    // Expected box [0..100, 0..40, 0..20] rotated +90 deg around Z at (0,0) -> [-40..0, 0..100, 0..20].
    assert_bbox_near(solid.bbox, [-40.0, 0.0, 0.0], [0.0, 100.0, 20.0], 0.15);

    // Re-evaluating the parametric recipe from scratch must produce the rotated B-Rep solid.
    let eval = BrepSolid::evaluate_solid(&solid).expect("rotated recipe must evaluate");
    assert_bbox_near(eval.bounding_box(), [-40.0, 0.0, 0.0], [0.0, 100.0, 20.0], 0.15);
    let vol = eval.volume().expect("volume");
    assert!((vol - 80_000.0).abs() < 1.0, "volume must be preserved, got {vol}");

    // Visible faces must match the rotated solid bounds.
    assert!(!solid.faces.is_empty(), "visible mesh faces must be populated");
    assert_bbox_near(faces_bounds(&solid), [-40.0, 0.0, 0.0], [0.0, 100.0, 20.0], 0.15);
}

#[test]
fn rotate_about_non_origin_pivot_and_45_deg_bounds() {
    let mut s = Session::new();
    let res = s.execute("solid.box", &json!({ "origin": [10.0, 20.0, 0.0], "size": [100.0, 40.0, 20.0] })).expect("create box");
    let handle_hex = res["handle"].as_str().expect("handle str").to_string();
    let handle = Handle::parse_hex(&handle_hex).expect("valid handle");

    // Rotate +45 deg around pivot (10, 20):
    // Local corners (0,0), (100,0), (100,40), (0,40):
    // x' = 10 + x*c - y*s -> min = 10 - 40*s, max = 10 + 100*c
    // y' = 20 + x*s + y*c -> min = 20, max = 20 + 140*s
    let c = std::f64::consts::FRAC_1_SQRT_2;
    s.execute("rotate", &json!({ "handles": [handle_hex], "base": [10.0, 20.0], "angle": 45.0 })).expect("rotate 45");
    let solid = get_solid(&s, handle);
    assert_bbox_near(solid.bbox, [10.0 - 40.0 * c, 20.0, 0.0], [10.0 + 100.0 * c, 20.0 + 140.0 * c, 20.0], 0.2);
    assert_bbox_near(faces_bounds(&solid), [10.0 - 40.0 * c, 20.0, 0.0], [10.0 + 100.0 * c, 20.0 + 140.0 * c, 20.0], 0.2);

    // Rotate another -45 deg around the same pivot -> returns to original bounds [10..110, 20..60, 0..20].
    s.execute("rotate", &json!({ "handles": [handle_hex], "base": [10.0, 20.0], "angle": -45.0 })).expect("rotate -45");
    let back = get_solid(&s, handle);
    assert_bbox_near(back.bbox, [10.0, 20.0, 0.0], [110.0, 60.0, 20.0], 0.2);
    let eval = BrepSolid::evaluate_solid(&back).expect("eval");
    assert!((eval.volume().expect("vol") - 80_000.0).abs() < 1.0);
}

#[test]
fn interactive_rotate_copy_and_selection_pick_coherence() {
    let mut s = Session::new();
    let res = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [100.0, 20.0, 10.0] })).expect("box");
    let orig_hex = res["handle"].as_str().expect("handle").to_string();
    let orig_h = Handle::parse_hex(&orig_hex).expect("handle");

    // Rotate with Copy=true by 90 deg around (0,0) via JSON ROTATE.
    let copy_res = s.execute("rotate", &json!({ "handles": [orig_hex], "base": [0.0, 0.0], "angle": 90.0, "copy": true })).expect("rotate copy");
    let copy_hex = copy_res["handles"][0].as_str().expect("copy handle").to_string();
    let copy_h = Handle::parse_hex(&copy_hex).expect("copy handle");
    assert_ne!(orig_h, copy_h);

    let orig = get_solid(&s, orig_h);
    let copied = get_solid(&s, copy_h);
    assert_bbox_near(orig.bbox, [0.0, 0.0, 0.0], [100.0, 20.0, 10.0], 0.15);
    assert_bbox_near(copied.bbox, [-20.0, 0.0, 0.0], [0.0, 100.0, 10.0], 0.15);

    // Selection pick on the rotated copy's perimeter hits `copy_h` (not `orig_h`),
    // and picking on the original's perimeter hits `orig_h`.
    let doc = s.doc().expect("doc");
    let hit_copy = cadcraft_engine::select::pick(doc, &Space::Model, Vec2::new(-20.0, 60.0), 2.0);
    assert_eq!(hit_copy, Some(copy_h), "picking along rotated solid edge must select the rotated copy");
    let hit_orig = cadcraft_engine::select::pick(doc, &Space::Model, Vec2::new(60.0, 0.0), 2.0);
    assert_eq!(hit_orig, Some(orig_h), "picking along original solid edge must select the original");

    // Interactive ROTATE via cmdline on `orig_h` (select via handle -> ROTATE -> base 0,0 -> 180).
    s.set_selection(vec![orig_h]);
    s.cmdline("ROTATE").expect("start rotate");
    s.cmdline("0,0").expect("base");
    s.cmdline("180").expect("angle");
    assert!(s.running.is_none(), "interactive ROTATE must finish");
    let rotated_orig = get_solid(&s, orig_h);
    assert_bbox_near(rotated_orig.bbox, [-100.0, -20.0, 0.0], [0.0, 0.0, 10.0], 0.15);
}

#[test]
fn solid_rotate_3d_arbitrary_axis_and_cylinder() {
    let mut s = Session::new();
    // Create a Z-aligned cylinder at (0,0,0), r=10, h=50 -> bbox [-10..10, -10..10, 0..50].
    let res =
        s.execute("solid.cylinder", &json!({ "center": [0.0, 0.0, 0.0], "radius": 10.0, "height": 50.0, "axis": [0.0, 0.0, 1.0] })).expect("cyl");
    let cyl_hex = res["handle"].as_str().expect("handle").to_string();
    let cyl_h = Handle::parse_hex(&cyl_hex).expect("handle");

    // Rotate +90 deg around Y axis at origin -> +Z maps to +X, so bbox becomes [0..50, -10..10, -10..10].
    s.execute("solid.rotate", &json!({ "handle": cyl_hex, "origin": [0.0, 0.0, 0.0], "axis": [0.0, 1.0, 0.0], "angle": 90.0 }))
        .expect("solid.rotate");

    let solid = get_solid(&s, cyl_h);
    assert_eq!(solid.status, Solid3dStatus::Evaluated);
    assert_bbox_near(solid.bbox, [0.0, -10.0, -10.0], [50.0, 10.0, 10.0], 0.6);
    assert_bbox_near(faces_bounds(&solid), [0.0, -10.0, -10.0], [50.0, 10.0, 10.0], 0.6);

    let eval = BrepSolid::evaluate_solid(&solid).expect("eval rotated cyl");
    let expected_vol = std::f64::consts::PI * 10.0 * 10.0 * 50.0;
    let actual_vol = eval.volume().expect("vol");
    assert!((actual_vol - expected_vol).abs() / expected_vol < 0.01, "expected vol ~{expected_vol}, got {actual_vol}");
}

#[test]
fn boolean_subtract_after_rotating_solid() {
    let mut s = Session::new();
    // 60 x 40 x 10 plate centered at origin: [-30..30, -20..20, 0..10].
    let plate_res = s.execute("solid.box", &json!({ "origin": [-30.0, -20.0, 0.0], "size": [60.0, 40.0, 10.0] })).expect("plate");
    let plate_hex = plate_res["handle"].as_str().expect("plate handle").to_string();

    // Rotate plate 45 deg around Z at origin.
    s.execute("rotate", &json!({ "handles": [plate_hex], "base": [0.0, 0.0], "angle": 45.0 })).expect("rotate plate");

    // Oversized vertical cylinder r=6 through origin.
    let cyl_res =
        s.execute("solid.cylinder", &json!({ "center": [0.0, 0.0, -5.0], "radius": 6.0, "height": 20.0, "axis": [0.0, 0.0, 1.0] })).expect("cyl");
    let cyl_hex = cyl_res["handle"].as_str().expect("cyl handle").to_string();

    // Subtract cylinder from rotated plate.
    let sub_res = s.execute("solid.subtract", &json!({ "target": plate_hex, "tool": cyl_hex, "delete_operands": true })).expect("subtract");
    let sub_h = Handle::parse_hex(sub_res["handle"].as_str().expect("sub handle")).expect("handle");

    let solid = get_solid(&s, sub_h);
    assert_eq!(solid.status, Solid3dStatus::Evaluated);
    let eval = BrepSolid::evaluate_solid(&solid).expect("eval subtracted rotated plate");
    let expected_vol = 60.0 * 40.0 * 10.0 - std::f64::consts::PI * 36.0 * 10.0;
    let vol = eval.volume().expect("vol");
    assert!((vol - expected_vol).abs() < 40.0, "expected vol ~{expected_vol}, got {vol}");
    // Rotated plate half-extent along X and Y is (30 + 20) / sqrt(2) = 35.355.
    let half = 50.0 * std::f64::consts::FRAC_1_SQRT_2;
    assert_bbox_near(solid.bbox, [-half, -half, 0.0], [half, half, 10.0], 0.25);
}

#[test]
fn rotate_solid_undo_redo_restores_geometry_recipe_and_faces() {
    let mut s = Session::new();
    let res = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [80.0, 30.0, 15.0] })).expect("box");
    let hex = res["handle"].as_str().expect("handle").to_string();
    let h = Handle::parse_hex(&hex).expect("handle");

    let before = get_solid(&s, h);
    s.execute("rotate", &json!({ "handles": [hex], "base": [0.0, 0.0], "angle": 90.0 })).expect("rotate");
    let after = get_solid(&s, h);
    assert_bbox_near(after.bbox, [-30.0, 0.0, 0.0], [0.0, 80.0, 15.0], 0.15);
    assert_eq!(after.recipe.features.len(), before.recipe.features.len() + 1);

    // Undo restores exact original bbox, recipe, faces, and B-Rep evaluation.
    s.execute("undo", &json!({})).expect("undo");
    let undone = get_solid(&s, h);
    assert_eq!(undone.recipe, before.recipe);
    assert_bbox_near(undone.bbox, [0.0, 0.0, 0.0], [80.0, 30.0, 15.0], 0.15);
    assert_bbox_near(faces_bounds(&undone), [0.0, 0.0, 0.0], [80.0, 30.0, 15.0], 0.15);
    assert_bbox_near(BrepSolid::evaluate_solid(&undone).expect("eval undone").bounding_box(), [0.0, 0.0, 0.0], [80.0, 30.0, 15.0], 0.15);

    // Redo restores rotated bbox, recipe, faces, and B-Rep evaluation.
    s.execute("redo", &json!({})).expect("redo");
    let redone = get_solid(&s, h);
    assert_eq!(redone.recipe, after.recipe);
    assert_bbox_near(redone.bbox, [-30.0, 0.0, 0.0], [0.0, 80.0, 15.0], 0.15);
    assert_bbox_near(faces_bounds(&redone), [-30.0, 0.0, 0.0], [0.0, 80.0, 15.0], 0.15);
    assert_bbox_near(BrepSolid::evaluate_solid(&redone).expect("eval redone").bounding_box(), [-30.0, 0.0, 0.0], [0.0, 80.0, 15.0], 0.15);
}

#[test]
fn rotated_solid_dxf_save_and_reopen_roundtrip() {
    init_io_hooks();
    let mut s = Session::new();
    let res = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [100.0, 40.0, 20.0] })).expect("box");
    let hex = res["handle"].as_str().expect("handle").to_string();
    s.execute("solid.rotate", &json!({ "handle": hex, "origin": [0.0, 0.0, 0.0], "axis": [0.0, 0.0, 1.0], "angle": 90.0 })).expect("rotate");

    let tmp_path = std::env::temp_dir().join(format!("cadcraft-b1-rot-roundtrip-{}.dxf", std::process::id()));
    s.execute("saveas", &json!({ "path": tmp_path.to_string_lossy() })).expect("saveas");
    s.execute("close", &json!({})).expect("close");
    s.execute("open", &json!({ "path": tmp_path.to_string_lossy() })).expect("open");
    let _ = std::fs::remove_file(&tmp_path);

    let doc = s.doc().expect("reopened doc");
    assert_eq!(doc.model.len(), 1, "reopened DXF must contain 1 Solid3d entity");
    let ent = doc.model.iter().next().expect("entity");
    let EntityKind::Solid3d(reopened) = &ent.kind else {
        panic!("expected Solid3d after DXF reopen");
    };
    assert!(reopened.recipe.features.iter().any(|f| matches!(f.op, FeatureOp::Rotation { .. })), "Rotation op must persist in DXF recipe");
    assert_bbox_near(reopened.bbox, [-40.0, 0.0, 0.0], [0.0, 100.0, 20.0], 0.15);
    assert_bbox_near(faces_bounds(reopened), [-40.0, 0.0, 0.0], [0.0, 100.0, 20.0], 0.15);

    let eval = BrepSolid::evaluate_solid(reopened).expect("reopened rotated recipe must evaluate");
    assert_bbox_near(eval.bounding_box(), [-40.0, 0.0, 0.0], [0.0, 100.0, 20.0], 0.15);
    assert!((eval.volume().expect("vol") - 80_000.0).abs() < 1.0);
}

#[test]
fn rotate_sphere_solid_preserves_evaluated_status_and_bounds() {
    let mut s = Session::new();
    let res = s.execute("solid.sphere", &json!({ "center": [20.0, 0.0, 0.0], "radius": 5.0 })).expect("sphere");
    let hex = res["handle"].as_str().expect("handle").to_string();
    let h = Handle::parse_hex(&hex).expect("handle");

    s.execute("rotate", &json!({ "handles": [hex], "base": [0.0, 0.0], "angle": 90.0 })).expect("rotate sphere");
    let solid = get_solid(&s, h);
    assert_eq!(solid.status, Solid3dStatus::Evaluated);
    // Center (20,0,0) rotated +90 deg around Z at (0,0) -> (0,20,0), radius 5.
    assert_bbox_near(solid.bbox, [-5.0, 15.0, -5.0], [5.0, 25.0, 5.0], 0.25);
}

#[test]
fn rotate_invalid_inputs_rejected_without_corrupting_solid() {
    let mut s = Session::new();
    let res = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [50.0, 30.0, 10.0] })).expect("box");
    let hex = res["handle"].as_str().expect("handle").to_string();
    let h = Handle::parse_hex(&hex).expect("handle");
    let orig = get_solid(&s, h);

    // Zero axis must be rejected.
    assert!(s.execute("solid.rotate", &json!({ "handle": hex, "axis": [0.0, 0.0, 0.0], "angle": 45.0 })).is_err());
    // Non-numeric / missing angle must be rejected.
    assert!(s.execute("solid.rotate", &json!({ "handle": hex, "angle": "bad" })).is_err());
    // Non-existent handle must be rejected.
    assert!(s.execute("solid.rotate", &json!({ "handle": "deadbeef", "angle": 45.0 })).is_err());
    // Non-solid handle must be rejected.
    let line_res = s.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).expect("line");
    let line_hex = line_res["handles"][0].as_str().expect("line handle");
    assert!(s.execute("solid.rotate", &json!({ "handle": line_hex, "angle": 45.0 })).is_err());

    // Original solid must remain completely untouched after all rejected calls.
    assert_eq!(get_solid(&s, h), orig);
}

#[test]
fn scale_and_mirror_do_not_silently_translate_solid3d() {
    let mut s = Session::new();
    let res = s.execute("solid.box", &json!({ "origin": [10.0, 10.0, 0.0], "size": [20.0, 10.0, 5.0] })).expect("box");
    let hex = res["handle"].as_str().expect("handle").to_string();
    let h = Handle::parse_hex(&hex).expect("handle");
    let orig = get_solid(&s, h);

    // Uniform positive Mat3::scale_about scales Solid3d cleanly about (50,50,0) instead of translating it;
    // Mirror, shear, and non-uniform scale must leave Solid3d completely untouched.
    let mut k_scale = EntityKind::Solid3d(orig.clone());
    k_scale.transform(&Mat3::scale_about(Vec2::new(50.0, 50.0), 2.0), cadcraft_geom::Vec3::Z);
    let EntityKind::Solid3d(scaled_sol) = k_scale else { panic!("expected Solid3d") };
    assert_bbox_near(scaled_sol.bbox, [-30.0, -30.0, 0.0], [10.0, -10.0, 10.0], 1e-6);

    let mut k_mirror = EntityKind::Solid3d(orig.clone());
    k_mirror.transform(&Mat3::mirror(Vec2::new(50.0, 0.0), Vec2::new(50.0, 100.0)), cadcraft_geom::Vec3::Z);
    assert_eq!(k_mirror, EntityKind::Solid3d(orig.clone()));

    // Non-rigid matrices with det == +1 (shear and non-uniform diag(2, 0.5)) must also be rejected.
    let shear = Mat3 { a: 1.0, b: 2.0, c: 0.0, d: 1.0, e: 15.0, f: -5.0 };
    let mut k_shear = EntityKind::Solid3d(orig.clone());
    k_shear.transform(&shear, cadcraft_geom::Vec3::Z);
    assert_eq!(k_shear, EntityKind::Solid3d(orig.clone()), "det=1 shear must not partially mutate Solid3d");

    let non_uniform = Mat3 { a: 2.0, b: 0.0, c: 0.0, d: 0.5, e: 10.0, f: 20.0 };
    let mut k_non_uniform = EntityKind::Solid3d(orig.clone());
    k_non_uniform.transform(&non_uniform, cadcraft_geom::Vec3::Z);
    assert_eq!(k_non_uniform, EntityKind::Solid3d(orig), "det=1 non-uniform scale must not mutate Solid3d");
}

#[test]
fn sphere_overflow_pivot_rejected_atomically() {
    let mut s = Session::new();
    let res = s.execute("solid.sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 5.0 })).expect("sphere");
    let hex = res["handle"].as_str().expect("handle").to_string();
    let h = Handle::parse_hex(&hex).expect("handle");
    let orig = get_solid(&s, h);

    let err = s.execute("solid.rotate", &json!({ "handle": hex, "origin": [1e308, 0.0, 0.0], "axis": [0.0, 0.0, 1.0], "angle": 180.0 }));
    assert!(err.is_err(), "180-deg sphere rotation around 1e308 pivot overflows to inf and must be rejected");
    let after = get_solid(&s, h);
    assert_eq!(after, orig, "failed sphere rotation must leave original solid untouched");
    assert!(after.bbox.is_finite());
    assert!(after.faces.iter().all(|f| f.corners.iter().all(|c| c.is_finite())));
}

#[test]
fn empty_and_dangling_recipes_rejected_atomically_in_multi_selection() {
    use cadcraft_doc::solid3d::Recipe;

    let mut s = Session::new();
    let box_res = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [40.0, 20.0, 10.0] })).expect("box");
    let box_hex = box_res["handle"].as_str().expect("box handle").to_string();
    let box_h = Handle::parse_hex(&box_hex).expect("box handle");
    let orig_box = get_solid(&s, box_h);

    // Inject an empty-recipe solid and a dangling-target solid.
    let empty_h = s.add_entity(EntityKind::Solid3d(Solid3d::new(Recipe::new()))).expect("add empty solid");
    let mut dangling = Recipe::new();
    dangling.add_feature(2, FeatureOp::Translation { target_id: 99, delta: cadcraft_geom::Vec3::new(1.0, 0.0, 0.0) });
    let dangling_h = s.add_entity(EntityKind::Solid3d(Solid3d::new(dangling))).expect("add dangling solid");

    // Multi-selection containing valid box + empty solid must fail atomically without rotating the box.
    assert!(s.execute("rotate", &json!({ "handles": [box_hex, empty_h.hex()], "base": [0.0, 0.0], "angle": 90.0 })).is_err());
    assert_eq!(get_solid(&s, box_h), orig_box, "atomic failure must not mutate valid solid in multi-selection");
    assert!(get_solid(&s, empty_h).recipe.features.is_empty());

    // Dangling recipe solid must also be rejected.
    assert!(s.execute("solid.rotate", &json!({ "handle": dangling_h.hex(), "angle": 45.0 })).is_err());
    assert_eq!(get_solid(&s, dangling_h).recipe.features.len(), 1);
}

#[test]
fn locked_layer_blocks_in_place_rotate_but_allows_copy() {
    let mut s = Session::new();
    let res = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [60.0, 20.0, 10.0] })).expect("box");
    let hex = res["handle"].as_str().expect("handle").to_string();
    let h = Handle::parse_hex(&hex).expect("handle");
    let orig = get_solid(&s, h);

    s.execute("layer.set", &json!({ "name": "0", "locked": true })).expect("lock layer 0");

    // solid.rotate rejects locked layer.
    assert!(s.execute("solid.rotate", &json!({ "handle": hex, "angle": 90.0 })).is_err());
    assert_eq!(get_solid(&s, h), orig);

    // ROTATE in-place skips locked layer cleanly.
    s.execute("rotate", &json!({ "handles": [hex], "base": [0.0, 0.0], "angle": 90.0 })).expect("rotate locked");
    assert_eq!(get_solid(&s, h), orig);

    // ROTATE with copy: true creates a rotated copy while leaving locked original untouched.
    let copy_res = s.execute("rotate", &json!({ "handles": [hex], "base": [0.0, 0.0], "angle": 90.0, "copy": true })).expect("rotate copy locked");
    let copy_h = Handle::parse_hex(copy_res["handles"][0].as_str().expect("copy handle")).expect("copy handle");
    assert_eq!(get_solid(&s, h), orig);
    assert_bbox_near(get_solid(&s, copy_h).bbox, [-20.0, 0.0, 0.0], [0.0, 60.0, 10.0], 0.15);
}

#[test]
fn interactive_rotate_copy_and_reference_with_tilted_ucs() {
    use cadcraft_geom::{UcsFrame, Vec3};

    let mut s = Session::new();
    let res = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [10.0, 40.0, 20.0] })).expect("box");
    let h = Handle::parse_hex(res["handle"].as_str().expect("handle")).expect("handle");

    // Tilted UCS whose normal (Z axis) is WCS +X (X_ucs = +Y, Y_ucs = +Z, Z_ucs = +X).
    s.set_ucs(UcsFrame::new(Vec3::ZERO, Vec3::Y, Vec3::Z, Vec3::X)).expect("set tilted UCS");

    // Interactive ROTATE with Copy by +90 deg around UCS normal (+X) at origin:
    // +Y -> +Z, +Z -> -Y, so [0..10, 0..40, 0..20] becomes [0..10, -20..0, 0..40].
    s.set_selection(vec![h]);
    s.cmdline("ROTATE").expect("start rotate");
    s.cmdline("0,0,0").expect("base");
    s.cmdline("Copy").expect("copy kw");
    s.cmdline("90").expect("angle 90");
    assert!(s.running.is_none());

    let doc = s.doc().expect("doc");
    assert_eq!(doc.model.len(), 2, "Copy must create a second Solid3d");
    let copy_h = doc.model.handles().into_iter().find(|&id| id != h).expect("copy handle");
    assert_bbox_near(get_solid(&s, h).bbox, [0.0, 0.0, 0.0], [10.0, 40.0, 20.0], 0.15);
    assert_bbox_near(get_solid(&s, copy_h).bbox, [0.0, -20.0, 0.0], [10.0, 0.0, 40.0], 0.15);

    // Interactive ROTATE Reference (0 -> 90) on original under the same tilted UCS.
    s.set_selection(vec![h]);
    s.cmdline("ROTATE").expect("start rotate ref");
    s.cmdline("0,0,0").expect("base");
    s.cmdline("Reference").expect("ref kw");
    s.cmdline("0").expect("ref angle");
    s.cmdline("90").expect("new angle");
    assert!(s.running.is_none());
    assert_bbox_near(get_solid(&s, h).bbox, [0.0, -20.0, 0.0], [10.0, 0.0, 40.0], 0.15);
    let eval = BrepSolid::evaluate_solid(&get_solid(&s, h)).expect("eval tilted rotated solid");
    assert!((eval.volume().expect("vol") - 8000.0).abs() < 1.0);
}

#[test]
fn mocoro_and_align_rotate_solid_through_unified_validated_path() {
    let mut s = Session::new();
    let res = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [40.0, 20.0, 10.0] })).expect("box");
    let hex = res["handle"].as_str().expect("handle").to_string();
    let h = Handle::parse_hex(&hex).expect("handle");

    // ALIGN: translate (0,0)->(100,50) and rotate +90 deg so (40,0)->(100,90).
    // Expected bbox: [80..100, 50..90, 0..10].
    s.execute(
        "align",
        &json!({
            "handles": [hex],
            "s1": [0.0, 0.0],
            "d1": [100.0, 50.0],
            "s2": [40.0, 0.0],
            "d2": [100.0, 90.0],
            "scale": false
        }),
    )
    .expect("align solid");

    let aligned = get_solid(&s, h);
    assert_bbox_near(aligned.bbox, [80.0, 50.0, 0.0], [100.0, 90.0, 10.0], 0.2);
    let eval = BrepSolid::evaluate_solid(&aligned).expect("eval aligned solid");
    assert_bbox_near(eval.bounding_box(), [80.0, 50.0, 0.0], [100.0, 90.0, 10.0], 0.2);
    assert!((eval.volume().expect("vol") - 8000.0).abs() < 1.0);

    // MOCORO: -90 deg rotation back to horizontal at [100..140, 50..70, 0..10].
    s.execute(
        "mocoro",
        &json!({
            "handles": [hex],
            "base": [100.0, 50.0],
            "ops": [{ "rotate": -90.0 }]
        }),
    )
    .expect("mocoro rotate");
    let mocoro_solid = get_solid(&s, h);
    assert_bbox_near(mocoro_solid.bbox, [100.0, 50.0, 0.0], [140.0, 70.0, 10.0], 0.2);
    let eval2 = BrepSolid::evaluate_solid(&mocoro_solid).expect("eval mocoro solid");
    assert_bbox_near(eval2.bounding_box(), [100.0, 50.0, 0.0], [140.0, 70.0, 10.0], 0.2);

    // MOCORO with far pivot and very small angle (5e-10 rad at distance 1e12 -> ~500 units shift in +Y):
    // verifies tiny rotations are not dropped by a 1e-9 angle cutoff.
    let small_deg = 5e-10_f64.to_degrees();
    s.execute(
        "mocoro",
        &json!({
            "handles": [hex],
            "base": [-1e12, 50.0],
            "ops": [{ "rotate": small_deg }]
        }),
    )
    .expect("mocoro far-pivot small angle");
    let shifted = get_solid(&s, h);
    assert!(
        (shifted.bbox.min.y - 550.0).abs() < 1.0 && (shifted.bbox.max.y - 570.0).abs() < 1.0,
        "far-pivot 5e-10 rad rotation must shift Y by ~500, got bbox={:?}",
        shifted.bbox
    );
}

#[test]
fn boolean_subtract_with_rotated_tool_preserves_volume_and_closed_mesh() {
    let mut s = Session::new();
    // 40 x 40 x 40 cube centered at origin: [-20..20]^3.
    let cube_res = s.execute("solid.box", &json!({ "origin": [-20.0, -20.0, -20.0], "size": [40.0, 40.0, 40.0] })).expect("cube");
    let cube_hex = cube_res["handle"].as_str().expect("cube handle").to_string();

    // Vertical cylinder centered along Z from -30..30, r=6, then rotated 90 deg around Y -> aligned along X!
    let cyl_res =
        s.execute("solid.cylinder", &json!({ "center": [0.0, 0.0, -30.0], "radius": 6.0, "height": 60.0, "axis": [0.0, 0.0, 1.0] })).expect("cyl");
    let cyl_hex = cyl_res["handle"].as_str().expect("cyl handle").to_string();
    s.execute("solid.rotate", &json!({ "handle": cyl_hex, "origin": [0.0, 0.0, 0.0], "axis": [0.0, 1.0, 0.0], "angle": 90.0 })).expect("rotate tool");

    // Subtract the rotated tool from the unrotated cube (tests tool_map FeatureOp::Rotation remapping).
    let sub_res = s.execute("solid.subtract", &json!({ "target": cube_hex, "tool": cyl_hex, "delete_operands": true })).expect("subtract");
    let sub_h = Handle::parse_hex(sub_res["handle"].as_str().expect("sub handle")).expect("sub handle");
    let solid = get_solid(&s, sub_h);
    let eval = BrepSolid::evaluate_solid(&solid).expect("eval boolean with rotated tool");
    let expected_vol = 40.0 * 40.0 * 40.0 - std::f64::consts::PI * 36.0 * 40.0;
    let vol = eval.volume().expect("vol");
    assert!((vol - expected_vol).abs() < 60.0, "expected vol ~{expected_vol}, got {vol}");

    let mesh = eval.triangulate(0.05).expect("triangulate");
    let stl_report = mesh.validate_for_stl(1e-5).expect("STL manifold validation");
    assert_eq!(stl_report.open_edges, 0);
    assert_eq!(stl_report.non_manifold_edges, 0);
    assert!(stl_report.consistent_orientation);
}

#[test]
fn oblique_rotated_cylinder_dxf_roundtrip_and_preview_coherence() {
    init_io_hooks();
    let mut s = Session::new();
    let res =
        s.execute("solid.cylinder", &json!({ "center": [0.0, 0.0, 0.0], "radius": 10.0, "height": 40.0, "axis": [0.0, 0.0, 1.0] })).expect("cyl");
    let hex = res["handle"].as_str().expect("handle").to_string();
    let h = Handle::parse_hex(&hex).expect("handle");

    // Rotate 45 deg around Y axis -> oblique cylinder in XZ plane.
    s.execute("solid.rotate", &json!({ "handle": hex, "origin": [0.0, 0.0, 0.0], "axis": [0.0, 1.0, 0.0], "angle": 45.0 })).expect("rotate 45 Y");
    let live = get_solid(&s, h);

    // Save to DXF and reopen: unified face-derived bbox must match identically on reload.
    let tmp_path = std::env::temp_dir().join(format!("cadcraft-b1-oblique-cyl-{}.dxf", std::process::id()));
    s.execute("saveas", &json!({ "path": tmp_path.to_string_lossy() })).expect("saveas");
    s.execute("close", &json!({})).expect("close");
    s.execute("open", &json!({ "path": tmp_path.to_string_lossy() })).expect("open");
    let _ = std::fs::remove_file(&tmp_path);

    let doc = s.doc().expect("doc");
    assert_eq!(doc.model.len(), 1);
    let reopened_h = doc.model.handles()[0];
    let reopened = get_solid(&s, reopened_h);
    assert_bbox_near(reopened.bbox, [live.bbox.min.x, live.bbox.min.y, live.bbox.min.z], [live.bbox.max.x, live.bbox.max.y, live.bbox.max.z], 1e-4);

    // Verify interactive ROTATE preview matches confirmed rotation bounds and selection pick.
    s.set_selection(vec![reopened_h]);
    s.cmdline("ROTATE").expect("start rotate");
    s.cmdline("0,0").expect("base");
    let preview_entities = s.preview(Vec2::new(0.0, 100.0));
    let preview_solid = preview_entities
        .iter()
        .find_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some(sol) } else { None })
        .expect("ROTATE preview must include rotated Solid3d");
    let preview_bbox = preview_solid.bbox;
    s.cmdline("90").expect("confirm 90 deg");
    assert!(s.running.is_none());

    let confirmed = get_solid(&s, reopened_h);
    assert_bbox_near(
        confirmed.bbox,
        [preview_bbox.min.x, preview_bbox.min.y, preview_bbox.min.z],
        [preview_bbox.max.x, preview_bbox.max.y, preview_bbox.max.z],
        0.3,
    );
    let pick_pt = Vec2::new(confirmed.bbox.min.x, confirmed.bbox.center().y);
    let doc = s.doc().expect("doc");
    assert_eq!(cadcraft_engine::select::pick(doc, &Space::Model, pick_pt, 2.0), Some(reopened_h));
}

#[test]
fn sphere_and_box_far_pivot_finite_collapse_rejected_atomically() {
    let mut s = Session::new();
    let sph_res = s.execute("solid.sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 5.0 })).expect("sphere");
    let sph_hex = sph_res["handle"].as_str().expect("handle").to_string();
    let sph_h = Handle::parse_hex(&sph_hex).expect("handle");
    let sph_before = get_solid(&s, sph_h);

    // Pivot at [1e17, 0, 0], axis Z, 180 deg collapses radius-5 sphere corners in f64 to finite X=2e17.
    let err = s.execute("solid.rotate", &json!({ "handle": sph_hex, "origin": [1e17, 0.0, 0.0], "axis": [0.0, 0.0, 1.0], "angle": 180.0 }));
    assert!(err.is_err(), "1e17 pivot finite collapse on sphere must be rejected");
    assert_eq!(get_solid(&s, sph_h), sph_before, "collapsed sphere rotation must leave entity intact");

    // Same finite collapse check for a B-Rep box.
    let box_res = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [10.0, 10.0, 10.0] })).expect("box");
    let box_hex = box_res["handle"].as_str().expect("handle").to_string();
    let box_h = Handle::parse_hex(&box_hex).expect("handle");
    let box_before = get_solid(&s, box_h);

    let err_box = s.execute("solid.rotate", &json!({ "handle": box_hex, "origin": [1e17, 0.0, 0.0], "axis": [0.0, 0.0, 1.0], "angle": 180.0 }));
    assert!(err_box.is_err(), "1e17 pivot finite collapse on B-Rep box must be rejected");
    assert_eq!(get_solid(&s, box_h), box_before, "collapsed B-Rep rotation must leave entity intact");
}

#[test]
fn hybrid_sphere_recipe_duplicate_ids_and_max_id_rejected() {
    use cadcraft_doc::{Bounds3, Entity, FeatureOp, Recipe, Solid3d};
    use cadcraft_geom::Vec3;

    let mut s = Session::new();

    // 1. Invalid hybrid recipe: Sphere id 1 followed by Box id 2 (must NOT pass as mesh-only sphere).
    let sph_seed = s.execute("solid.sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 5.0 })).expect("seed sphere");
    let sph_seed_h = Handle::parse_hex(sph_seed["handle"].as_str().expect("handle")).expect("handle");
    let sphere_faces = get_solid(&s, sph_seed_h).faces;
    let mut hybrid_recipe = Recipe::new();
    hybrid_recipe.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 5.0 });
    hybrid_recipe.add_feature(2, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 10.0, 10.0) });
    let hybrid_solid = Solid3d::with_faces(hybrid_recipe, Bounds3 { min: Vec3::new(-5.0, -5.0, -5.0), max: Vec3::new(5.0, 5.0, 5.0) }, sphere_faces);
    assert!(!hybrid_solid.is_mesh_only_sphere(), "hybrid Sphere+Box must not be classified as mesh-only sphere");
    let hybrid_h = {
        let doc = s.doc_mut().expect("doc");
        let h = doc.new_handle();
        doc.model.push(Entity::new(h, EntityKind::Solid3d(hybrid_solid.clone())));
        h
    };
    let res = s.execute("solid.rotate", &json!({ "handle": hybrid_h.hex(), "origin": [0.0, 0.0, 0.0], "axis": [0.0, 0.0, 1.0], "angle": 90.0 }));
    assert!(res.is_err(), "hybrid Sphere+Box recipe must fail validation");
    assert_eq!(get_solid(&s, hybrid_h), hybrid_solid);

    // 2. Duplicate feature IDs must be rejected.
    let mut dup_recipe = Recipe::new();
    dup_recipe.add_feature(1, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 10.0, 10.0) });
    dup_recipe.add_feature(1, FeatureOp::Translation { target_id: 1, delta: Vec3::new(5.0, 0.0, 0.0) });
    let dup_solid = Solid3d::with_bbox(dup_recipe, Bounds3 { min: Vec3::ZERO, max: Vec3::new(10.0, 10.0, 10.0) });
    assert!(!dup_solid.has_valid_recipe_references(), "duplicate feature IDs must be rejected");
    let dup_h = {
        let doc = s.doc_mut().expect("doc");
        let h = doc.new_handle();
        doc.model.push(Entity::new(h, EntityKind::Solid3d(dup_solid.clone())));
        h
    };
    let res_dup = s.execute("solid.rotate", &json!({ "handle": dup_h.hex(), "origin": [0.0, 0.0, 0.0], "axis": [0.0, 0.0, 1.0], "angle": 90.0 }));
    assert!(res_dup.is_err(), "duplicate feature IDs must fail solid.rotate");
    assert_eq!(get_solid(&s, dup_h), dup_solid);

    // 3. u64::MAX feature ID must not saturate into a duplicate ID.
    let mut max_recipe = Recipe::new();
    max_recipe.add_feature(u64::MAX, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 10.0, 10.0) });
    let mut max_solid = Solid3d::with_bbox(max_recipe, Bounds3 { min: Vec3::ZERO, max: Vec3::new(10.0, 10.0, 10.0) });
    assert!(!max_solid.rotate(Vec3::ZERO, Vec3::Z, std::f64::consts::FRAC_PI_2));
    assert!(!max_solid.try_translate(Vec3::new(1.0, 0.0, 0.0)));
    assert_eq!(max_solid.recipe.features.len(), 1);
}

#[test]
fn tilted_ucs_mixed_selection_rejected_and_point_pick_preview_coherent() {
    use cadcraft_engine::prompt::Input;
    use cadcraft_geom::{UcsFrame, Vec3};

    let mut s = Session::new();
    // Box [10..20, 0..30, 0..10] and a coincident +Y line from (10,0,0) to (10,30,0).
    let box_res = s.execute("solid.box", &json!({ "origin": [10.0, 0.0, 0.0], "size": [10.0, 30.0, 10.0] })).expect("box");
    let box_h = Handle::parse_hex(box_res["handle"].as_str().expect("box handle")).expect("box handle");
    let line_res = s.execute("line", &json!({ "points": [[10.0, 0.0], [10.0, 30.0]] })).expect("line");
    let line_h = Handle::parse_hex(line_res["handles"][0].as_str().expect("line handle")).expect("line handle");

    // Non-origin tilted UCS: origin=(10,0,0), X_ucs=+Y, Y_ucs=+Z, Z_ucs=+X.
    let pivot = Vec3::new(10.0, 0.0, 0.0);
    s.set_ucs(UcsFrame::new(pivot, Vec3::Y, Vec3::Z, Vec3::X)).expect("set tilted UCS");

    let box_before = get_solid(&s, box_h);
    let line_before = s.doc().expect("doc").entity(line_h).expect("line").kind.clone();

    // 1. Mixed selection (Solid3d + Line) under tilted UCS: empty preview and atomic rejection on point pick.
    s.set_selection(vec![box_h, line_h]);
    s.cmdline("ROTATE").expect("start rotate mixed");
    s.input(Input::Point3(pivot)).expect("base point");
    let target3 = Vec3::new(10.0, 0.0, 20.0); // +Y_ucs -> +90 deg around +X
    s.cursor = Vec2::new(10.0, 0.0);
    s.cursor3 = target3;
    s.cursor3_valid = true;
    s.cursor3_base = Some(pivot);
    assert!(s.preview(s.cursor).is_empty(), "tilted-UCS mixed selection must not render split-axis preview");
    s.input(Input::Point3(target3)).expect("interactive feed reports error without panicking");
    assert!(s.running.is_some(), "tilted-UCS mixed selection must not commit or finish ROTATE");
    assert!(
        s.log.last().is_some_and(|m| m.contains("cannot mix 3D solids")),
        "expected mixed-selection rejection in command log, got {:?}",
        s.log.last()
    );
    s.cancel();
    assert_eq!(get_solid(&s, box_h), box_before, "solid must remain intact after mixed-selection rejection");
    assert_eq!(s.doc().expect("doc").entity(line_h).expect("line").kind, line_before, "line must remain intact after mixed-selection rejection");

    // 2. Pure Solid3d selection under non-origin tilted UCS: preview and point-pick confirmation agree.
    s.set_selection(vec![box_h]);
    s.cmdline("ROTATE").expect("start rotate pure solid");
    s.input(Input::Point3(pivot)).expect("base point");
    s.cursor = Vec2::new(10.0, 0.0);
    s.cursor3 = target3;
    s.cursor3_valid = true;
    s.cursor3_base = Some(pivot);

    let preview_entities = s.preview(s.cursor);
    let preview_solid = preview_entities
        .iter()
        .find_map(|e| if let EntityKind::Solid3d(sol) = &e.kind { Some(sol) } else { None })
        .expect("tilted-UCS ROTATE preview must contain Solid3d");
    let preview_bbox = preview_solid.bbox;
    assert_bbox_near(preview_bbox, [10.0, -10.0, 0.0], [20.0, 0.0, 30.0], 0.25);

    s.input(Input::Point3(target3)).expect("confirm by point pick");
    assert!(s.running.is_none());
    let confirmed = get_solid(&s, box_h);
    assert_bbox_near(confirmed.bbox, [10.0, -10.0, 0.0], [20.0, 0.0, 30.0], 0.15);
    assert_bbox_near(
        confirmed.bbox,
        [preview_bbox.min.x, preview_bbox.min.y, preview_bbox.min.z],
        [preview_bbox.max.x, preview_bbox.max.y, preview_bbox.max.z],
        0.3,
    );
}

#[test]
fn solid_translate_overflow_and_collapse_rejected_atomically() {
    let mut s = Session::new();
    let res = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [10.0, 10.0, 10.0] })).expect("box");
    let hex = res["handle"].as_str().expect("handle").to_string();
    let h = Handle::parse_hex(&hex).expect("handle");
    let before = get_solid(&s, h);

    let err_ovf = s.execute("solid.translate", &json!({ "handle": hex, "delta": [1e308, 0.0, 0.0] }));
    assert!(err_ovf.is_err(), "overflowing solid.translate must return an error");
    assert_eq!(get_solid(&s, h), before, "overflowing solid.translate must leave entity intact");

    let err_col = s.execute("solid.translate", &json!({ "handle": hex, "delta": [1e17, 0.0, 0.0] }));
    assert!(err_col.is_err(), "precision-collapsing solid.translate must return an error");
    assert_eq!(get_solid(&s, h), before, "collapsing solid.translate must leave entity intact");
}

#[test]
fn small_valid_sphere_rotates_cleanly_while_far_pivot_collapses() {
    let mut s = Session::new();
    // Legacy mesh sphere (radius 1e-10, below the B-Rep precision limit) centered at (1e-9, 0, 0).
    let sph_h = super::solid3d_fixtures::legacy_tiny_sphere(&mut s);
    let sph_hex = sph_h.hex();

    if super::solid3d_fixtures::occt_active() {
        // Under OCCT the tiny sphere is a real (sub-precision) B-rep: the
        // rotation may succeed or fail cleanly at this scale, but it must
        // never panic or leave a partially mutated entity.
        let before = get_solid(&s, sph_h);
        match s.execute("solid.rotate", &json!({ "handle": sph_hex, "origin": [0.0, 0.0, 0.0], "axis": [0.0, 0.0, 1.0], "angle": 90.0 })) {
            Ok(_) => {
                let rotated = get_solid(&s, sph_h);
                assert!(rotated.bbox.is_finite(), "rotated tiny sphere bbox must be finite");
            }
            Err(_) => {
                assert_eq!(get_solid(&s, sph_h), before, "failed tiny rotation must leave the entity intact");
            }
        }
        return;
    }

    // Valid 90 deg rotation around origin Z axis must succeed and preserve radius 1e-10 at (0, 1e-9, 0).
    s.execute("solid.rotate", &json!({ "handle": sph_hex, "origin": [0.0, 0.0, 0.0], "axis": [0.0, 0.0, 1.0], "angle": 90.0 }))
        .expect("small valid sphere rotation must succeed");
    let rotated = get_solid(&s, sph_h);
    assert_eq!(rotated.status, cadcraft_doc::Solid3dStatus::Evaluated);
    let c = rotated.bbox.center();
    let sz = rotated.bbox.size();
    assert!(c.x.abs() < 1e-12 && (c.y - 1e-9).abs() < 1e-12 && c.z.abs() < 1e-12, "unexpected small sphere center: {c:?}");
    assert!((sz.x - 2e-10).abs() < 1e-12 && (sz.y - 2e-10).abs() < 1e-12 && (sz.z - 2e-10).abs() < 1e-12, "unexpected small sphere size: {sz:?}");
}

#[test]
fn planar_only_rotate_by_point_under_tilted_ucs_preserves_wcs_xy_semantics() {
    use cadcraft_engine::prompt::Input;
    use cadcraft_geom::{UcsFrame, Vec3};

    let mut s = Session::new();
    // Line along WCS +X from (0,0) to (10,0).
    let line_res = s.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).expect("line");
    let line_h = Handle::parse_hex(line_res["handles"][0].as_str().expect("line handle")).expect("line handle");

    // Tilted UCS whose normal is WCS +X (X_ucs=+Y, Y_ucs=+Z, Z_ucs=+X).
    s.set_ucs(UcsFrame::new(Vec3::ZERO, Vec3::Y, Vec3::Z, Vec3::X)).expect("set tilted UCS");

    // Interactive ROTATE of planar-only line by cursor point (0, 10) -> +90 deg in WCS XY!
    // (In UCS local, (0,10,0) is +X_ucs = 0 deg, so using UCS angle with WCS Mat3 would wrongly give 0 deg.)
    s.set_selection(vec![line_h]);
    s.cmdline("ROTATE").expect("start rotate planar");
    s.input(Input::Point3(Vec3::ZERO)).expect("base");
    let preview = s.preview(Vec2::new(0.0, 10.0));
    let prev_line = preview
        .iter()
        .find_map(|e| if let EntityKind::Line(l) = &e.kind { Some(l.clone()) } else { None })
        .expect("planar preview must include rotated line");
    assert!(prev_line.b.x.abs() < 1e-6 && (prev_line.b.y - 10.0).abs() < 1e-6, "planar preview must rotate to (0,10), got {:?}", prev_line.b);

    s.input(Input::Point3(Vec3::new(0.0, 10.0, 0.0))).expect("confirm planar point pick");
    assert!(s.running.is_none());
    let EntityKind::Line(confirmed) = &s.doc().expect("doc").entity(line_h).expect("line").kind else {
        panic!("expected Line");
    };
    assert!(confirmed.b.x.abs() < 1e-6 && (confirmed.b.y - 10.0).abs() < 1e-6, "planar commit must rotate to (0,10), got {:?}", confirmed.b);
}
