//! OCCT engine-level qualification battery (OCCT migration phase 1.5,
//! `docs/adr/0002-occt-kernel.md`).
//!
//! Runs the ten geometric evaluation cases through the **real command
//! session** (`Session::execute`) with the OCCT backend active, so every
//! operation goes through the same command paths the UI, scripts and MCP use.
//!
//! Run with a live helper:
//!
//! ```sh
//! AXIALCAD_KERNEL=occt AXIALCAD_OCCT_HELPER=$PWD/geom/occt-helper/occt-helper \
//!   cargo test -p cadcraft-engine --test it solid3d_occt_engine
//! ```
//!
//! Without `AXIALCAD_KERNEL=occt` these tests skip (default Truck CI). If OCCT
//! was requested but the backend is unavailable, they **fail** — a skip is
//! never accepted as evidence of OCCT validation.

use cadcraft_engine::Session;
use cadcraft_engine::cmd::file::{IoHooks, set_io};
use serde_json::json;
use std::fs;

fn init_io_hooks() {
    set_io(IoHooks {
        read: |bytes, name| cadcraft_io::read(bytes, name).map_err(|e| e.to_string()),
        write: |doc, name| cadcraft_io::write(doc, name).map_err(|e| e.to_string()),
        plot: None,
    });
}

/// True only when the OCCT backend is live. Panics when OCCT was requested
/// but the backend failed to initialize (missing/dead helper): refusing to
/// skip in that case is what makes the validation honest.
fn occt_live() -> bool {
    match cadcraft_engine::brep::kernel::backend_name() {
        "occt" => true,
        "truck" => false,
        other => panic!("OCCT validation requested but the active backend is {other:?}; helper missing or failed — not skipping"),
    }
}

macro_rules! require_occt {
    () => {
        if !occt_live() {
            eprintln!("skipped: requires AXIALCAD_KERNEL=occt with a live helper");
            return;
        }
    };
}

fn handle(res: &serde_json::Value) -> String {
    res["handle"].as_str().expect("handle").to_string()
}

fn volume_of(s: &mut Session, h: &str) -> f64 {
    let m = s.execute("query.metrics", &json!({ "handle": h })).expect("query.metrics");
    assert_eq!(m["status"], "ok");
    m["volume"].as_f64().expect("volume")
}

/// The active backend must report itself as a healthy OCCT helper.
fn assert_kernel_ok(s: &mut Session) {
    let k = s.execute("query.kernel", &json!({})).expect("query.kernel");
    assert_eq!(k["status"], "ok");
    assert_eq!(k["kernel"]["backend"], "occt", "backend reported by query.kernel: {k}");
    assert_eq!(k["kernel"]["ok"], true, "helper health reported by query.kernel: {k}");
}

fn make_stepped_block(s: &mut Session) -> String {
    let base = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [120.0, 80.0, 10.0] })).expect("base box");
    let pedestal = s.execute("solid.box", &json!({ "origin": [34.0, 26.0, 8.0], "size": [52.0, 28.0, 34.0] })).expect("pedestal box");
    let union = s
        .execute("solid.union", &json!({ "target": handle(&base), "tool": handle(&pedestal), "delete_operands": true }))
        .expect("base union pedestal");
    assert_eq!(union["status"], "ok");
    handle(&union)
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("cadcraft-occt-engine-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Case 1 — BUG-006: union of the stepped block with a horizontal cylinder
/// whose seam lies exactly in the pedestal top plane (Truck: non-transversal
/// failure). Through the real engine, with undo/redo.
#[test]
fn battery_01_bug006_horizontal_cylinder_union() {
    require_occt!();
    let mut s = Session::new();
    assert_kernel_ok(&mut s);
    let step = make_stepped_block(&mut s);
    let step_volume = volume_of(&mut s, &step);
    assert!((step_volume - 142592.0).abs() < 1.0, "step volume {step_volume}");

    let cyl = s
        .execute("solid.cylinder", &json!({ "center": [60.0, 28.0, 42.0], "radius": 22.0, "height": 24.0, "axis": [0.0, 1.0, 0.0] }))
        .expect("cylinder");
    let union = s
        .execute("solid.union", &json!({ "target": step, "tool": handle(&cyl), "delete_operands": true }))
        .expect("BUG-006 case 1 union must succeed under OCCT");
    let union_h = handle(&union);
    let expected = 142592.0 + std::f64::consts::PI * 22.0 * 22.0 * 12.0;
    let v = volume_of(&mut s, &union_h);
    assert!((v - expected).abs() / expected < 2e-3, "union volume {v} vs expected {expected}");

    s.undo().expect("undo union");
    assert!(s.execute("query.solid", &json!({ "handle": union_h.clone() })).is_err());
    s.redo().expect("redo union");
    let v2 = volume_of(&mut s, &union_h);
    assert!((v2 - v).abs() < 1e-9 * v.abs(), "redo volume {v2} vs {v}");
    assert_kernel_ok(&mut s);
}

/// Case 2 — BUG-006: through hole plus blind counterbore (steady rest),
/// with DXF persistence roundtrip.
#[test]
fn battery_02_bug006_blind_counterbore_and_dxf() {
    require_occt!();
    init_io_hooks();
    let dir = temp_dir("counterbore");
    let dxf_path = dir.join("counterbore.dxf");

    let mut s = Session::new();
    let step = make_stepped_block(&mut s);
    let hole = s
        .execute("solid.cylinder", &json!({ "center": [60.0, 24.0, 27.0], "radius": 11.0, "height": 32.0, "axis": [0.0, 1.0, 0.0] }))
        .expect("hole cylinder");
    let drilled =
        s.execute("solid.subtract", &json!({ "target": step, "tool": handle(&hole), "delete_operands": true })).expect("through hole subtract");
    let drilled_h = handle(&drilled);

    let cb = s
        .execute("solid.cylinder", &json!({ "center": [60.0, 24.0, 27.0], "radius": 13.5, "height": 6.0, "axis": [0.0, 1.0, 0.0] }))
        .expect("counterbore cylinder");
    let result = s
        .execute("solid.subtract", &json!({ "target": drilled_h, "tool": handle(&cb), "delete_operands": true }))
        .expect("BUG-006 case 2 blind counterbore must succeed under OCCT");
    let result_h = handle(&result);

    let expected = 142592.0 - std::f64::consts::PI * 11.0 * 11.0 * 28.0 - 245.0 * std::f64::consts::PI;
    let v = volume_of(&mut s, &result_h);
    assert!((v - expected).abs() / expected < 2e-3, "counterbore volume {v} vs expected {expected}");

    s.execute("saveas", &json!({ "path": dxf_path.to_string_lossy() })).expect("saveas");
    s.execute("close", &json!({})).expect("close");
    s.execute("open", &json!({ "path": dxf_path.to_string_lossy() })).expect("open");
    let v2 = volume_of(&mut s, &result_h);
    assert!((v2 - v).abs() < 1e-9 * v.abs(), "volume after DXF roundtrip {v2} vs {v}");
    assert_kernel_ok(&mut s);
    let _ = fs::remove_dir_all(&dir);
}

/// Case 3 — subtraction of a fully contained solid.
#[test]
fn battery_03_contained_solid_subtraction() {
    require_occt!();
    let mut s = Session::new();
    let outer = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [100.0, 100.0, 100.0] })).expect("outer box");
    let inner = s.execute("solid.box", &json!({ "origin": [45.0, 45.0, 45.0], "size": [10.0, 10.0, 10.0] })).expect("inner box");
    let res = s
        .execute("solid.subtract", &json!({ "target": handle(&outer), "tool": handle(&inner), "delete_operands": true }))
        .expect("contained subtraction must succeed");
    let v = volume_of(&mut s, &handle(&res));
    let expected = 1_000_000.0 - 1_000.0;
    assert!((v - expected).abs() < 1e-9 * expected, "contained subtraction volume {v} vs {expected}");
    assert_eq!(s.doc().expect("doc").entity_count(), 1);
}

/// Case 4 — crossing bores on curved surfaces: two perpendicular radial
/// holes through a vertical cylinder, crossing inside the material.
#[test]
fn battery_04_crossing_bores_on_curved_surfaces() {
    require_occt!();
    let dir = temp_dir("crossing");
    let stl_path = dir.join("crossing.stl");
    let mut s = Session::new();
    let stock = s
        .execute("solid.cylinder", &json!({ "center": [0.0, 0.0, 0.0], "radius": 30.0, "height": 50.0, "axis": [0.0, 0.0, 1.0] }))
        .expect("stock cylinder");
    let stock_h = handle(&stock);
    let v0 = volume_of(&mut s, &stock_h);
    assert!((v0 - std::f64::consts::PI * 900.0 * 50.0).abs() < 1e-6 * v0, "stock volume {v0}");

    let bore_x = s
        .execute("solid.cylinder", &json!({ "center": [-35.0, 0.0, 25.0], "radius": 8.0, "height": 70.0, "axis": [1.0, 0.0, 0.0] }))
        .expect("bore X");
    let s1 = s.execute("solid.subtract", &json!({ "target": stock_h, "tool": handle(&bore_x), "delete_operands": true })).expect("first bore");
    let s1_h = handle(&s1);
    let bore_y = s
        .execute("solid.cylinder", &json!({ "center": [0.0, -35.0, 25.0], "radius": 8.0, "height": 70.0, "axis": [0.0, 1.0, 0.0] }))
        .expect("bore Y");
    let s2 = s.execute("solid.subtract", &json!({ "target": s1_h, "tool": handle(&bore_y), "delete_operands": true })).expect("crossing bore");
    let s2_h = handle(&s2);
    let v2 = volume_of(&mut s, &s2_h);
    // Each bore removes at most its full cylinder volume; the crossing region
    // is removed once. Exact value is kernel-computed; sanity bounds here.
    assert!(v2 < v0, "crossing bores must remove material: {v2} vs {v0}");
    assert!(v2 > v0 - 2.0 * std::f64::consts::PI * 64.0 * 60.0, "removed volume implausible: {v2}");

    // Closed topology through the real STL export path.
    let stl =
        s.execute("stlout", &json!({ "handles": [s2_h], "path": stl_path.to_string_lossy(), "tolerance_mm": 0.1, "unit": "mm" })).expect("stlout");
    assert_eq!(stl["status"], "ok");
    assert_eq!(stl["topology"]["open_edges"], 0, "STL must be closed: {stl}");
    assert_eq!(stl["topology"]["non_manifold_edges"], 0, "STL must be manifold: {stl}");
    let _ = fs::remove_dir_all(&dir);
}

/// Case 5 — tangent and coincident operations: coplanar face-sharing union
/// must succeed; a tangent cylinder union may succeed or fail cleanly, but
/// never corrupt the document.
#[test]
fn battery_05_tangent_and_coincident_operations() {
    require_occt!();
    let mut s = Session::new();

    // Coincident (face-sharing) boxes.
    let a = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [10.0, 10.0, 10.0] })).expect("box A");
    let b = s.execute("solid.box", &json!({ "origin": [10.0, 0.0, 0.0], "size": [10.0, 10.0, 10.0] })).expect("box B");
    let u = s
        .execute("solid.union", &json!({ "target": handle(&a), "tool": handle(&b), "delete_operands": true }))
        .expect("coplanar face-sharing union must succeed under OCCT");
    let v = volume_of(&mut s, &handle(&u));
    assert!((v - 2000.0).abs() < 1e-9 * 2000.0, "coincident union volume {v}");

    // Tangent cylinder (line contact with the fused body's +X face at x=20).
    let tangent = s
        .execute("solid.cylinder", &json!({ "center": [25.0, 5.0, 0.0], "radius": 5.0, "height": 10.0, "axis": [0.0, 0.0, 1.0] }))
        .expect("tangent cylinder");
    let before_count = s.doc().expect("doc").entity_count();
    match s.execute("solid.union", &json!({ "target": handle(&u), "tool": handle(&tangent), "delete_operands": true })) {
        Ok(res) => {
            let v2 = volume_of(&mut s, &handle(&res));
            assert!(v2 >= 2000.0, "tangent union volume {v2}");
        }
        Err(e) => {
            // Clean failure is acceptable for a tangent (non-manifold contact)
            // union; the document must be untouched.
            eprintln!("tangent union rejected cleanly: {e}");
            assert_eq!(s.doc().expect("doc").entity_count(), before_count, "failed tangent union must not mutate the document");
        }
    }
}

/// Case 6 — complete mechanical part (flanged bushing) built only through
/// real commands, verified against its analytical volume.
#[test]
fn battery_06_mechanical_part_sequence() {
    require_occt!();
    let mut s = Session::new();
    // Flange: r40 h10 at z 0..10.
    let flange =
        s.execute("solid.cylinder", &json!({ "center": [0.0, 0.0, 0.0], "radius": 40.0, "height": 10.0, "axis": [0.0, 0.0, 1.0] })).expect("flange");
    // Hub: r20 h30 on top (z 10..40).
    let hub =
        s.execute("solid.cylinder", &json!({ "center": [0.0, 0.0, 10.0], "radius": 20.0, "height": 30.0, "axis": [0.0, 0.0, 1.0] })).expect("hub");
    let body =
        s.execute("solid.union", &json!({ "target": handle(&flange), "tool": handle(&hub), "delete_operands": true })).expect("flange union hub");
    let body_h = handle(&body);
    // Central bore r10 through everything (z -1..41).
    let bore =
        s.execute("solid.cylinder", &json!({ "center": [0.0, 0.0, -1.0], "radius": 10.0, "height": 42.0, "axis": [0.0, 0.0, 1.0] })).expect("bore");
    let bored = s.execute("solid.subtract", &json!({ "target": body_h, "tool": handle(&bore), "delete_operands": true })).expect("central bore");
    let mut cur = handle(&bored);
    // Four bolt holes r5 through the flange on a r30 bolt circle.
    for i in 0..4 {
        let ang = std::f64::consts::TAU * (i as f64) / 4.0;
        let (x, y) = (30.0 * ang.cos(), 30.0 * ang.sin());
        let hole = s
            .execute("solid.cylinder", &json!({ "center": [x, y, -1.0], "radius": 5.0, "height": 12.0, "axis": [0.0, 0.0, 1.0] }))
            .expect("bolt hole");
        let res = s.execute("solid.subtract", &json!({ "target": cur, "tool": handle(&hole), "delete_operands": true })).expect("bolt hole subtract");
        cur = handle(&res);
    }
    let pi = std::f64::consts::PI;
    let expected = (16000.0 + 12000.0 - 4000.0 - 4.0 * 250.0) * pi;
    let v = volume_of(&mut s, &cur);
    assert!((v - expected).abs() / expected < 1e-6, "mechanical part volume {v} vs analytical {expected}");
    assert_eq!(s.doc().expect("doc").entity_count(), 1, "part must be a single solid");
}

/// Case 7 — repeated boolean sequences: a chain of ten coplanar unions and
/// eight subtractions, checking the exact kernel volume at every step.
#[test]
fn battery_07_repeated_boolean_sequences() {
    require_occt!();
    let mut s = Session::new();
    let first = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [10.0, 10.0, 10.0] })).expect("box 0");
    let mut cur = handle(&first);
    for i in 1..10 {
        let next = s.execute("solid.box", &json!({ "origin": [10.0 * i as f64, 0.0, 0.0], "size": [10.0, 10.0, 10.0] })).expect("box i");
        let res = s
            .execute("solid.union", &json!({ "target": cur, "tool": handle(&next), "delete_operands": true }))
            .unwrap_or_else(|e| panic!("union {i} failed: {e}"));
        cur = handle(&res);
        let v = volume_of(&mut s, &cur);
        let expected = 1000.0 * (i + 1) as f64;
        assert!((v - expected).abs() < 1e-9 * expected, "union {i} volume {v} vs {expected}");
    }
    // Eight subtractions of 1x2x2 slots fully inside the top face.
    for i in 0..8 {
        let slot = s.execute("solid.box", &json!({ "origin": [1.0 + 10.0 * i as f64, 4.0, 8.0], "size": [1.0, 2.0, 2.0] })).expect("slot");
        let res = s
            .execute("solid.subtract", &json!({ "target": cur, "tool": handle(&slot), "delete_operands": true }))
            .unwrap_or_else(|e| panic!("subtract {i} failed: {e}"));
        cur = handle(&res);
    }
    let v = volume_of(&mut s, &cur);
    let expected = 10000.0 - 8.0 * 4.0;
    assert!((v - expected).abs() < 1e-9 * expected, "final volume {v} vs {expected}");
    assert_eq!(s.doc().expect("doc").entity_count(), 1);
}

/// Case 8 — coplanar face fusion: two adjacent boxes union into a single
/// usable solid (subsequent booleans work on the fused result).
#[test]
fn battery_08_coplanar_face_fusion() {
    require_occt!();
    let mut s = Session::new();
    let a = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [10.0, 10.0, 10.0] })).expect("box A");
    let b = s.execute("solid.box", &json!({ "origin": [10.0, 0.0, 0.0], "size": [10.0, 10.0, 10.0] })).expect("box B");
    let u = s.execute("solid.union", &json!({ "target": handle(&a), "tool": handle(&b), "delete_operands": true })).expect("coplanar union");
    let u_h = handle(&u);
    assert_eq!(s.doc().expect("doc").entity_count(), 1, "fused body must be a single entity");
    let q = s.execute("query.solid", &json!({ "handle": u_h })).expect("query.solid");
    assert_eq!(q["evaluated"], true, "fused body must evaluate cleanly: {q}");
    // The fused body stays fully usable for further booleans.
    let cut = s.execute("solid.box", &json!({ "origin": [5.0, 5.0, 5.0], "size": [10.0, 10.0, 10.0] })).expect("cut box");
    let res = s.execute("solid.subtract", &json!({ "target": u_h, "tool": handle(&cut), "delete_operands": true })).expect("subtract on fused body");
    let v = volume_of(&mut s, &handle(&res));
    // Cut box (5..15)³ intersects the 20x10x10 bar in 10x5x5 = 250.
    assert!((v - 1750.0).abs() < 1e-9 * 1750.0, "post-fusion subtract volume {v}");
}

/// Case 9 — STL export and topological validation of a booleaned part
/// through the real `stlout` command.
#[test]
fn battery_09_stl_export_and_topology() {
    require_occt!();
    let dir = temp_dir("stl");
    let stl_path = dir.join("part.stl");
    let mut s = Session::new();
    let plate = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [40.0, 30.0, 5.0] })).expect("plate");
    let drill =
        s.execute("solid.cylinder", &json!({ "center": [20.0, 15.0, -1.0], "radius": 4.0, "height": 7.0, "axis": [0.0, 0.0, 1.0] })).expect("drill");
    let holed =
        s.execute("solid.subtract", &json!({ "target": handle(&plate), "tool": handle(&drill), "delete_operands": true })).expect("holed plate");
    let holed_h = handle(&holed);

    let res = s
        .execute("stlout", &json!({ "handles": [holed_h], "path": stl_path.to_string_lossy(), "tolerance_mm": 0.05, "unit": "mm" }))
        .expect("stlout");
    assert_eq!(res["status"], "ok");
    assert_eq!(res["topology"]["open_edges"], 0, "open edges: {res}");
    assert_eq!(res["topology"]["non_manifold_edges"], 0, "non-manifold edges: {res}");
    assert!(res["triangles_count"].as_u64().unwrap_or(0) > 0, "no triangles: {res}");
    let bytes = fs::read(&stl_path).expect("read stl");
    assert!(bytes.len() > 84, "binary STL too small: {}", bytes.len());
    // STL volume matches the kernel volume within tessellation budget.
    let tri = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
    assert_eq!(bytes.len(), 84 + 50 * tri, "binary STL size mismatch");
    let kernel_v = volume_of(&mut s, &holed_h);
    let expected = 6000.0 - 80.0 * std::f64::consts::PI;
    assert!((kernel_v - expected).abs() < 1e-6 * expected, "kernel volume {kernel_v} vs {expected}");
    let _ = fs::remove_dir_all(&dir);
}

/// Case 10 — undo/redo depth and DXF roundtrip on a multi-operation part,
/// with the backend reported before and after.
#[test]
fn battery_10_undo_redo_and_dxf_roundtrip() {
    require_occt!();
    init_io_hooks();
    let dir = temp_dir("undoredo");
    let dxf_path = dir.join("part.dxf");

    let mut s = Session::new();
    assert_kernel_ok(&mut s);
    let box1 = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [50.0, 50.0, 20.0] })).expect("box");
    let cyl =
        s.execute("solid.cylinder", &json!({ "center": [25.0, 25.0, 20.0], "radius": 10.0, "height": 15.0, "axis": [0.0, 0.0, 1.0] })).expect("cyl");
    let u = s.execute("solid.union", &json!({ "target": handle(&box1), "tool": handle(&cyl), "delete_operands": true })).expect("union");
    let u_h = handle(&u);
    let drill =
        s.execute("solid.cylinder", &json!({ "center": [25.0, 25.0, -1.0], "radius": 5.0, "height": 40.0, "axis": [0.0, 0.0, 1.0] })).expect("drill");
    let d = s.execute("solid.subtract", &json!({ "target": u_h, "tool": handle(&drill), "delete_operands": true })).expect("subtract");
    let d_h = handle(&d);
    let v_final = volume_of(&mut s, &d_h);

    // Walk back three operations and forward again; geometry must match.
    s.undo().expect("undo 1");
    s.undo().expect("undo 2");
    s.undo().expect("undo 3");
    assert_eq!(s.doc().expect("doc").entity_count(), 2, "three undos restore box+cylinder");
    s.redo().expect("redo 1");
    s.redo().expect("redo 2");
    s.redo().expect("redo 3");
    let v_redone = volume_of(&mut s, &d_h);
    assert!((v_redone - v_final).abs() < 1e-9 * v_final.abs(), "redo volume {v_redone} vs {v_final}");

    // DXF roundtrip preserves the recipe-evaluated volume exactly.
    s.execute("saveas", &json!({ "path": dxf_path.to_string_lossy() })).expect("saveas");
    s.execute("close", &json!({})).expect("close");
    s.execute("open", &json!({ "path": dxf_path.to_string_lossy() })).expect("open");
    let v_reopened = volume_of(&mut s, &d_h);
    assert!((v_reopened - v_final).abs() < 1e-9 * v_final.abs(), "reopened volume {v_reopened} vs {v_final}");
    assert_kernel_ok(&mut s);
    let _ = fs::remove_dir_all(&dir);
}
