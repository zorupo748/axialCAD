//! OCCT migration phase 2 — helper death followed by persistence
//! (`docs/adr/0002-occt-kernel.md`, Fase 2; objective 5).
//!
//! Killing the OCCT helper mid-session must not corrupt or lose work, and the
//! document must still persist and re-open with identical geometry after the
//! helper has died and respawned:
//! - the in-flight operation fails with a clear error (never a silent Truck
//!   fallback),
//! - the dirty document stays completely intact,
//! - the next operation respawns the same OCCT backend,
//! - save -> close -> open after the crash restores identical metrics and
//!   the identical serialized recipe.
//!
//! Standalone test binary (its own process) because the kernel backend
//! registry is process-global and this test kills the helper.
//!
//! Run with a live helper:
//!
//! ```sh
//! AXIALCAD_KERNEL=occt AXIALCAD_OCCT_HELPER=$PWD/geom/occt-helper/occt-helper \
//!   cargo test --release -p cadcraft-engine --test occt_phase2_death_persistence
//! ```
//!
//! Without `AXIALCAD_KERNEL=occt` the test skips (default Truck CI). If OCCT
//! was requested but the backend is unavailable, it **fails** — a skip is
//! never accepted as evidence.

use cadcraft_doc::EntityKind;
use cadcraft_engine::Session;
use cadcraft_engine::cmd::file::{IoHooks, set_io};
use serde_json::json;

fn init_io_hooks() {
    set_io(IoHooks {
        read: |bytes, name| cadcraft_io::read(bytes, name).map_err(|e| e.to_string()),
        write: |doc, name| cadcraft_io::write(doc, name).map_err(|e| e.to_string()),
        plot: None,
    });
}

fn handle(res: &serde_json::Value) -> String {
    res["handle"].as_str().expect("handle").to_string()
}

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

#[test]
fn helper_death_then_save_close_open_preserves_geometry() {
    match cadcraft_engine::brep::kernel::backend_name() {
        "occt" => {}
        "truck" => {
            eprintln!("skipped: requires AXIALCAD_KERNEL=occt with a live helper");
            return;
        }
        other => panic!("OCCT validation requested but the active backend is {other:?}; helper missing or failed — not skipping"),
    }
    init_io_hooks();
    let dir = std::env::temp_dir().join(format!("cadcraft-occt-phase2-death-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let dxf_path = dir.join("part.dxf");

    let mut s = Session::new();

    // Complex part: stepped block with through hole and counterbore.
    let base = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [120.0, 80.0, 10.0] })).expect("base box");
    let pedestal = s.execute("solid.box", &json!({ "origin": [34.0, 26.0, 8.0], "size": [52.0, 28.0, 34.0] })).expect("pedestal box");
    let union = s.execute("solid.union", &json!({ "target": handle(&base), "tool": handle(&pedestal), "delete_operands": true })).expect("union");
    let hole =
        s.execute("solid.cylinder", &json!({ "center": [60.0, 24.0, 27.0], "radius": 11.0, "height": 32.0, "axis": [0.0, 1.0, 0.0] })).expect("hole");
    let drilled = s.execute("solid.subtract", &json!({ "target": handle(&union), "tool": handle(&hole), "delete_operands": true })).expect("drill");
    let h = handle(&drilled);

    let m_before = s.execute("query.metrics", &json!({ "handle": h })).expect("metrics before");
    let v_before = m_before["volume"].as_f64().expect("volume");
    let count_before = s.doc().expect("doc").entity_count();
    let recipes_before = recipes_json(&s);
    assert!(s.state().expect("state").is_dirty(), "document must be dirty before the crash");

    // Kernel dies mid-session.
    assert!(cadcraft_engine::brep::kernel::debug_kill_occt_helper(), "active backend must be a live OCCT helper");

    // The in-flight operation fails clearly; no silent fallback, no panic.
    let extra = s.execute("solid.box", &json!({ "origin": [100.0, 0.0, 0.0], "size": [5.0, 5.0, 5.0] }));
    let err = extra.expect_err("operation on a dead helper must fail");
    let msg = err.to_string();
    assert!(
        msg.contains("helper") || msg.contains("occt") || msg.contains("OCCT") || msg.contains("stdin") || msg.contains("pipe"),
        "error must explain the helper failure, got: {msg}"
    );

    // Document completely intact after the death.
    assert_eq!(s.doc().expect("doc").entity_count(), count_before, "entity count changed after helper death");
    assert!(s.state().expect("state").is_dirty(), "dirty state lost after helper death");

    // Next operation respawns the same OCCT backend (never Truck).
    let recovered = s.execute("solid.box", &json!({ "origin": [100.0, 0.0, 0.0], "size": [5.0, 5.0, 5.0] }));
    let recovered = match recovered {
        Ok(r) => r,
        Err(e) => panic!("respawned operation must succeed, got: {e}"),
    };
    assert_eq!(recovered["status"], "ok");
    let k = s.execute("query.kernel", &json!({})).expect("query.kernel");
    assert_eq!(k["kernel"]["backend"], "occt", "backend after recovery must still be occt: {k}");

    // Remove the probe box again so the persisted document is exactly the
    // pre-crash part, then persist and re-open.
    s.undo().expect("undo probe box");
    assert_eq!(s.doc().expect("doc").entity_count(), count_before, "undo must restore the pre-crash entity count");

    s.execute("saveas", &json!({ "path": dxf_path.to_string_lossy() })).expect("saveas after helper death");
    s.execute("close", &json!({})).expect("close");
    s.execute("open", &json!({ "path": dxf_path.to_string_lossy() })).expect("open");

    let m_after = s.execute("query.metrics", &json!({ "handle": h })).expect("metrics after reopen");
    let v_after = m_after["volume"].as_f64().expect("volume");
    assert!((v_after - v_before).abs() < 1e-9 * v_before.abs(), "volume changed across helper death + persistence: {v_before} -> {v_after}");
    assert_eq!(m_after["bbox"], m_before["bbox"], "bbox changed across helper death + persistence");
    assert_eq!(recipes_json(&s), recipes_before, "recipe changed across helper death + persistence");
    let k2 = s.execute("query.kernel", &json!({})).expect("query.kernel final");
    assert_eq!(k2["kernel"]["backend"], "occt");
    assert_eq!(k2["kernel"]["ok"], true, "respawned helper must be healthy: {k2}");

    let _ = std::fs::remove_dir_all(&dir);
}
