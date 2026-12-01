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

    // Direct EntityKind::transform with Scale or Mirror must not silently corrupt the solid by translating origin.
    let mut k_scale = EntityKind::Solid3d(orig.clone());
    k_scale.transform(&Mat3::scale_about(Vec2::new(50.0, 50.0), 2.0));
    assert_eq!(k_scale, EntityKind::Solid3d(orig.clone()));

    let mut k_mirror = EntityKind::Solid3d(orig.clone());
    k_mirror.transform(&Mat3::mirror(Vec2::new(50.0, 0.0), Vec2::new(50.0, 100.0)));
    assert_eq!(k_mirror, EntityKind::Solid3d(orig));
}
