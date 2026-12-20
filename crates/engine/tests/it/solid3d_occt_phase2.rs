//! OCCT migration phase 2 — directed persistence and export verification
//! (`docs/adr/0002-occt-kernel.md`, Fase 2).
//!
//! Independent geometric oracles, not the application's self-report:
//! - The STL checks parse the binary STL bytes themselves: watertightness
//!   (every edge shared by exactly two triangles), orientation (each shared
//!   edge traversed in opposite directions; positive signed volume) and
//!   point-membership ray casting against analytic expectations.
//! - Persistence checks compare kernel metrics and the serialized recipe
//!   across repeated save/close/open cycles (DXF and DWG) to detect silent
//!   geometry degradation.
//!
//! Run with a live helper:
//!
//! ```sh
//! AXIALCAD_KERNEL=occt AXIALCAD_OCCT_HELPER=$PWD/geom/occt-helper/occt-helper \
//!   cargo test --release -p cadcraft-engine --test it solid3d_occt_phase2
//! ```
//!
//! Without `AXIALCAD_KERNEL=occt` these tests skip (default Truck CI). If OCCT
//! was requested but the backend is unavailable, they **fail** — a skip is
//! never accepted as evidence of OCCT validation.
//!
//! No existing test or acceptance criterion is modified by this file; the only
//! change to pre-existing code is the module registration in `it/main.rs`.

use cadcraft_doc::EntityKind;
use cadcraft_engine::Session;
use cadcraft_engine::cmd::file::{IoHooks, set_io};
use serde_json::json;
use std::collections::BTreeMap;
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

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("cadcraft-occt-phase2-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn metrics_of(s: &mut Session, h: &str) -> serde_json::Value {
    let m = s.execute("query.metrics", &json!({ "handle": h })).expect("query.metrics");
    assert_eq!(m["status"], "ok");
    m
}

fn volume_of(s: &mut Session, h: &str) -> f64 {
    metrics_of(s, h)["volume"].as_f64().expect("volume")
}

/// Serialized recipes of every Solid3d entity in the document, sorted, so
/// persistence can be compared exactly without depending on handle order.
fn recipes_json(s: &Session) -> String {
    let doc = s.doc().expect("doc");
    let mut out: Vec<String> = doc
        .model
        .iter()
        .filter_map(|e| match &e.kind {
            EntityKind::Solid3d(solid) => Some(serde_json::to_string(&solid.recipe).expect("recipe json")),
            _ => None,
        })
        .collect();
    out.sort();
    out.join("\n---\n")
}

/// Stepped block (base 120x80x10 + pedestal 52x28x34 at (34,26,8)) with a
/// through hole r=11 along +Y at (x=60, z=27), y in [24,56], and a blind
/// counterbore r=13.5, y in [24,30]. Analytic volume: 142592 - 3633*pi.
fn make_drilled_part(s: &mut Session) -> String {
    let base = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [120.0, 80.0, 10.0] })).expect("base box");
    let pedestal = s.execute("solid.box", &json!({ "origin": [34.0, 26.0, 8.0], "size": [52.0, 28.0, 34.0] })).expect("pedestal box");
    let union = s
        .execute("solid.union", &json!({ "target": handle(&base), "tool": handle(&pedestal), "delete_operands": true }))
        .expect("base union pedestal");
    let step = handle(&union);

    let hole = s
        .execute("solid.cylinder", &json!({ "center": [60.0, 24.0, 27.0], "radius": 11.0, "height": 32.0, "axis": [0.0, 1.0, 0.0] }))
        .expect("hole cylinder");
    let drilled = s.execute("solid.subtract", &json!({ "target": step, "tool": handle(&hole), "delete_operands": true })).expect("through hole");
    let drilled_h = handle(&drilled);

    let cb = s
        .execute("solid.cylinder", &json!({ "center": [60.0, 24.0, 27.0], "radius": 13.5, "height": 6.0, "axis": [0.0, 1.0, 0.0] }))
        .expect("counterbore cylinder");
    let result = s.execute("solid.subtract", &json!({ "target": drilled_h, "tool": handle(&cb), "delete_operands": true })).expect("counterbore");
    handle(&result)
}

fn analytic_volume() -> f64 {
    142592.0 - 3633.0 * std::f64::consts::PI
}

// ---------------------------------------------------------------------------
// Independent binary-STL oracle
// ---------------------------------------------------------------------------

type V3 = [f64; 3];

struct Tri {
    v: [V3; 3],
}

fn parse_binary_stl(bytes: &[u8]) -> Vec<Tri> {
    assert!(bytes.len() >= 84, "STL too small");
    let n = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
    assert_eq!(bytes.len(), 84 + 50 * n, "binary STL size mismatch");
    let mut tris = Vec::with_capacity(n);
    for i in 0..n {
        let base = 84 + 50 * i;
        let mut f = [0.0f32; 12];
        for (k, slot) in f.iter_mut().enumerate() {
            let off = base + 4 * k;
            *slot = f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
        }
        let v: Vec<V3> = (0..3)
            .map(|k| {
                let o = 3 + 3 * k; // skip the stored normal; vertices start at float 3
                [f[o] as f64, f[o + 1] as f64, f[o + 2] as f64]
            })
            .collect();
        tris.push(Tri { v: [v[0], v[1], v[2]] });
    }
    tris
}

fn vkey(v: &V3) -> (u32, u32, u32) {
    // Exact f32 bit patterns: a watertight mesh shares bit-identical vertices.
    ((v[0] as f32).to_bits(), (v[1] as f32).to_bits(), (v[2] as f32).to_bits())
}

/// Watertightness + consistent orientation, computed from the raw triangles.
fn assert_watertight_oriented(tris: &[Tri]) {
    let mut undirected: BTreeMap<(VKey, VKey), usize> = BTreeMap::new();
    let mut directed: BTreeMap<(VKey, VKey), usize> = BTreeMap::new();
    for t in tris {
        let keys: Vec<VKey> = t.v.iter().map(vkey).collect();
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            let (x, y) = (keys[a], keys[b]);
            assert_ne!(x, y, "degenerate triangle edge");
            *undirected.entry(if x < y { (x, y) } else { (y, x) }).or_insert(0) += 1;
            *directed.entry((x, y)).or_insert(0) += 1;
        }
    }
    for (edge, count) in &undirected {
        assert_eq!(*count, 2, "edge {edge:?} is shared by {count} triangles (must be 2: watertight)");
    }
    for ((a, b), count) in &directed {
        let back = directed.get(&(*b, *a)).copied().unwrap_or(0);
        assert_eq!(*count, back, "edge {a:?}->{b:?} appears {count} times but reversed {back}: inconsistent orientation");
        assert_eq!(*count, 1, "directed edge {a:?}->{b:?} appears {count} times");
    }
}

type VKey = (u32, u32, u32);

fn signed_volume(tris: &[Tri]) -> f64 {
    let mut vol = 0.0;
    for t in tris {
        let (a, b, c) = (t.v[0], t.v[1], t.v[2]);
        let cross = [b[1] * c[2] - b[2] * c[1], b[2] * c[0] - b[0] * c[2], b[0] * c[1] - b[1] * c[0]];
        vol += (a[0] * cross[0] + a[1] * cross[1] + a[2] * cross[2]) / 6.0;
    }
    vol
}

/// Möller–Trumbore ray/triangle intersection count; odd parity = inside.
fn ray_hits(tris: &[Tri], origin: V3, dir: V3) -> usize {
    let mut hits = 0;
    for t in tris {
        let (v0, v1, v2) = (t.v[0], t.v[1], t.v[2]);
        let e1 = [v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2]];
        let e2 = [v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2]];
        let p = [dir[1] * e2[2] - dir[2] * e2[1], dir[2] * e2[0] - dir[0] * e2[2], dir[0] * e2[1] - dir[1] * e2[0]];
        let det = e1[0] * p[0] + e1[1] * p[1] + e1[2] * p[2];
        if det.abs() < 1e-12 {
            continue;
        }
        let inv = 1.0 / det;
        let tv = [origin[0] - v0[0], origin[1] - v0[1], origin[2] - v0[2]];
        let u = (tv[0] * p[0] + tv[1] * p[1] + tv[2] * p[2]) * inv;
        if !(0.0..=1.0).contains(&u) {
            continue;
        }
        let q = [tv[1] * e1[2] - tv[2] * e1[1], tv[2] * e1[0] - tv[0] * e1[2], tv[0] * e1[1] - tv[1] * e1[0]];
        let v = (dir[0] * q[0] + dir[1] * q[1] + dir[2] * q[2]) * inv;
        if v < 0.0 || u + v > 1.0 {
            continue;
        }
        let tt = (e2[0] * q[0] + e2[1] * q[1] + e2[2] * q[2]) * inv;
        if tt > 1e-9 {
            hits += 1;
        }
    }
    hits
}

fn point_inside(tris: &[Tri], p: V3) -> bool {
    // Three non-degenerate directions must agree; agreement itself is a
    // robustness check against rays grazing edges.
    let dirs: [V3; 3] = [[1.0, 0.371, 0.209], [0.283, 1.0, 0.517], [0.731, 0.193, 1.0]];
    let parities: Vec<bool> = dirs.iter().map(|d| ray_hits(tris, p, *d) % 2 == 1).collect();
    assert!(parities.iter().all(|x| *x == parities[0]), "ray-cast parity disagreement at {p:?}");
    parities[0]
}

// ---------------------------------------------------------------------------
// Phase 2 tests
// ---------------------------------------------------------------------------

/// Objective 4 — real STL export verified with oracles independent of the
/// application: watertightness, orientation, analytic volume and
/// point-membership precision around the bores.
#[test]
fn phase2_stl_independent_geometric_oracles() {
    require_occt!();
    let dir = temp_dir("stl-oracle");
    let stl_path = dir.join("drilled.stl");

    let mut s = Session::new();
    let part = make_drilled_part(&mut s);
    let kernel_v = volume_of(&mut s, &part);
    let expected = analytic_volume();
    assert!((kernel_v - expected).abs() / expected < 1e-6, "kernel volume {kernel_v} vs analytic {expected}");

    let res =
        s.execute("stlout", &json!({ "handles": [part], "path": stl_path.to_string_lossy(), "tolerance_mm": 0.05, "unit": "mm" })).expect("stlout");
    assert_eq!(res["status"], "ok");

    let bytes = fs::read(&stl_path).expect("read stl");
    let tris = parse_binary_stl(&bytes);
    assert!(tris.len() > 100, "expected a tessellated curved part, got {} triangles", tris.len());

    // Watertight + consistently oriented, computed from raw triangles.
    assert_watertight_oriented(&tris);

    // Orientation: outward normals give a positive signed volume close to
    // the analytic volume (tessellation chordal error budget: 1%).
    let mesh_v = signed_volume(&tris);
    assert!(mesh_v > 0.0, "signed volume must be positive (outward orientation), got {mesh_v}");
    assert!(
        (mesh_v - expected).abs() / expected < 0.01,
        "STL signed volume {mesh_v} vs analytic {expected} (rel err {:.4}%)",
        100.0 * (mesh_v - expected).abs() / expected
    );
    // And consistent with the kernel volume within the same budget.
    assert!((mesh_v - kernel_v).abs() / kernel_v < 0.01, "STL volume {mesh_v} vs kernel {kernel_v}");

    // Precision / membership: ray-cast point classification against the
    // analytic definition of the part. Sample points sit >= 0.5 mm from any
    // analytic boundary, far beyond the 0.05 mm tessellation tolerance.
    let cases: [(V3, bool); 9] = [
        ([60.0, 40.0, 27.0], false), // on the through-hole axis -> hole
        ([60.0, 40.0, 40.0], true),  // d=13 > r=11, past counterbore -> material
        ([60.0, 27.0, 27.0], false), // inside counterbore -> void
        ([60.0, 27.0, 39.5], false), // d=12.5 < r=13.5 in counterbore zone -> void
        ([60.0, 27.0, 41.0], true),  // d=14 > r=13.5 -> material
        ([10.0, 10.0, 5.0], true),   // inside base plate
        ([130.0, 10.0, 5.0], false), // outside the bounding box
        ([60.0, 20.0, 27.0], false), // below pedestal, outside base z-range -> void
        ([60.0, 55.0, 27.0], false), // past pedestal top face in Y -> void
    ];
    for (p, expected_inside) in cases {
        assert_eq!(point_inside(&tris, p), expected_inside, "point-membership mismatch at {p:?}: expected inside={expected_inside}");
    }

    let _ = fs::remove_dir_all(&dir);
}

/// Objectives 1 and 7 — persistence without silent degradation: three
/// save/close/open cycles per format (DXF and DWG). Kernel metrics and the
/// serialized recipe must survive every cycle unchanged.
#[test]
fn phase2_persistence_no_silent_degradation() {
    require_occt!();
    init_io_hooks();
    let dir = temp_dir("cycles");

    let mut s = Session::new();
    let part = make_drilled_part(&mut s);
    let reference = metrics_of(&mut s, &part);
    let ref_volume = reference["volume"].as_f64().expect("volume");
    let ref_area = reference["surfaceArea"].as_f64().expect("surfaceArea");
    let ref_recipes = recipes_json(&s);

    for ext in ["dxf", "dwg"] {
        let path = dir.join(format!("part.{ext}"));
        for cycle in 1..=3 {
            s.execute("saveas", &json!({ "path": path.to_string_lossy() })).expect("saveas");
            s.execute("close", &json!({})).expect("close");
            s.execute("open", &json!({ "path": path.to_string_lossy() })).expect("open");

            let m = metrics_of(&mut s, &part);
            let v = m["volume"].as_f64().expect("volume");
            let a = m["surfaceArea"].as_f64().expect("surfaceArea");
            assert!((v - ref_volume).abs() <= 1e-9 * ref_volume.abs(), "{ext} cycle {cycle}: volume degraded {ref_volume} -> {v}");
            assert!((a - ref_area).abs() <= 1e-9 * ref_area.abs(), "{ext} cycle {cycle}: surface area degraded {ref_area} -> {a}");
            assert_eq!(m["bbox"], reference["bbox"], "{ext} cycle {cycle}: bbox changed");
            assert_eq!(m["boundaries"], reference["boundaries"], "{ext} cycle {cycle}: boundary count changed");
            assert_eq!(recipes_json(&s), ref_recipes, "{ext} cycle {cycle}: persisted recipe changed");
        }
    }

    let _ = fs::remove_dir_all(&dir);
}

/// Objective 3 — reconstruction from recipes, transformations and operation
/// history: a scaled/rotated/translated solid must re-evaluate identically
/// after a save/close/open cycle, and undo/redo must keep working across the
/// save boundary within the session.
#[test]
fn phase2_recipe_transforms_and_history() {
    require_occt!();
    init_io_hooks();
    let dir = temp_dir("recipe");
    let dxf_path = dir.join("transformed.dxf");

    let mut s = Session::new();
    let b = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [10.0, 10.0, 10.0] })).expect("box");
    let t = s.execute("solid.translate", &json!({ "handle": handle(&b), "delta": [5.0, 0.0, 0.0] })).expect("translate");
    let r = s
        .execute("solid.rotate", &json!({ "handle": handle(&t), "origin": [0.0, 0.0, 0.0], "axis": [0.0, 0.0, 1.0], "angle": 90.0 }))
        .expect("rotate");
    let sc = s.execute("solid.scale", &json!({ "handle": handle(&r), "origin": [0.0, 0.0, 0.0], "factor": 2.0 })).expect("scale");
    let h = handle(&sc);

    // Uniform scale by 2 multiplies volume by 8: 1000 -> 8000.
    let v_before = volume_of(&mut s, &h);
    assert!((v_before - 8000.0).abs() < 1e-6, "scaled volume {v_before}");
    let m_before = metrics_of(&mut s, &h);
    let recipes_before = recipes_json(&s);

    // History across the save boundary: undo/redo still reproduce geometry.
    s.execute("saveas", &json!({ "path": dxf_path.to_string_lossy() })).expect("saveas");
    s.undo().expect("undo scale");
    s.undo().expect("undo rotate");
    s.undo().expect("undo translate");
    s.redo().expect("redo translate");
    s.redo().expect("redo rotate");
    s.redo().expect("redo scale");
    let v_redone = volume_of(&mut s, &h);
    assert!((v_redone - v_before).abs() < 1e-9 * v_before.abs(), "redo volume {v_redone} vs {v_before}");

    // Reconstruction from the persisted recipe after close/open.
    s.execute("close", &json!({})).expect("close");
    s.execute("open", &json!({ "path": dxf_path.to_string_lossy() })).expect("open");
    let m_after = metrics_of(&mut s, &h);
    assert_eq!(recipes_json(&s), recipes_before, "recipe changed across save/close/open");
    let v_after = m_after["volume"].as_f64().expect("volume");
    assert!((v_after - v_before).abs() < 1e-9 * v_before.abs(), "reopened volume {v_after} vs {v_before}");
    assert_eq!(m_after["bbox"], m_before["bbox"], "bbox changed across save/close/open");

    let _ = fs::remove_dir_all(&dir);
}
