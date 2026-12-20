//! Helper-crash resilience for the OCCT backend (migration phase 1.5,
//! `docs/adr/0002-occt-kernel.md`).
//!
//! Killing the OCCT helper process mid-session must:
//! - fail the in-flight operation with a clear error (never a silent
//!   fallback to Truck),
//! - leave the modified (dirty) document completely intact,
//! - keep the session usable, and
//! - recover on a **respawned OCCT helper** for the next operation.
//!
//! This is a standalone test binary (its own process) because the kernel
//! backend registry is process-global.
//!
//! Run with a live helper:
//!
//! ```sh
//! AXIALCAD_KERNEL=occt AXIALCAD_OCCT_HELPER=$PWD/geom/occt-helper/occt-helper \
//!   cargo test -p cadcraft-engine --test occt_helper_death
//! ```
//!
//! Without `AXIALCAD_KERNEL=occt` the test skips (default Truck CI). If OCCT
//! was requested but the backend is unavailable, it **fails** — a skip is
//! never accepted as evidence.

use cadcraft_engine::Session;
use serde_json::json;

fn occt_live() -> bool {
    match cadcraft_engine::brep::kernel::backend_name() {
        "occt" => true,
        "truck" => false,
        other => panic!("OCCT validation requested but the active backend is {other:?}; helper missing or failed — not skipping"),
    }
}

fn handle(res: &serde_json::Value) -> String {
    res["handle"].as_str().expect("handle").to_string()
}

#[test]
fn helper_death_preserves_dirty_document_and_recovers_on_occt() {
    if !occt_live() {
        eprintln!("skipped: requires AXIALCAD_KERNEL=occt with a live helper");
        return;
    }
    let mut s = Session::new();

    // Dirty document: two unsaved solids plus a completed boolean.
    let base = s.execute("solid.box", &json!({ "origin": [0.0, 0.0, 0.0], "size": [40.0, 30.0, 5.0] })).expect("base box");
    let base_h = handle(&base);
    let drill =
        s.execute("solid.cylinder", &json!({ "center": [20.0, 15.0, -1.0], "radius": 4.0, "height": 7.0, "axis": [0.0, 0.0, 1.0] })).expect("drill");
    let drill_h = handle(&drill);
    let holed = s.execute("solid.subtract", &json!({ "target": base_h, "tool": drill_h, "delete_operands": true })).expect("initial subtract");
    let holed_h = handle(&holed);
    assert!(s.state().expect("state").is_dirty(), "document must be dirty (unsaved changes)");
    let count_before = s.doc().expect("doc").entity_count();
    let metrics_before = s.execute("query.metrics", &json!({ "handle": holed_h })).expect("metrics before");
    let volume_before = metrics_before["volume"].as_f64().expect("volume");
    let bbox_before = s.execute("query.solid", &json!({ "handle": holed_h })).expect("query before")["bbox"].clone();

    // Simulate the kernel crashing mid-session.
    assert!(cadcraft_engine::brep::kernel::debug_kill_occt_helper(), "active backend must be a live OCCT helper");

    // The in-flight operation fails with a clear error — no silent Truck
    // fallback, no panic, no document loss.
    let extra = s.execute("solid.box", &json!({ "origin": [100.0, 0.0, 0.0], "size": [5.0, 5.0, 5.0] }));
    let err = extra.expect_err("operation on a dead helper must fail");
    let msg = err.to_string();
    assert!(
        msg.contains("helper") || msg.contains("occt") || msg.contains("OCCT") || msg.contains("stdin") || msg.contains("pipe"),
        "error must explain the helper failure, got: {msg}"
    );

    // Document completely intact: same entities, same geometry, still dirty.
    assert_eq!(s.doc().expect("doc").entity_count(), count_before, "entity count changed after helper death");
    assert!(s.state().expect("state").is_dirty(), "dirty state lost after helper death");
    let bbox_after = s.execute("query.solid", &json!({ "handle": holed_h })).expect("query after")["bbox"].clone();
    assert_eq!(bbox_after, bbox_before, "stored geometry changed after helper death");

    // Recovery: the next operation respawns the SAME OCCT backend (never
    // Truck) and succeeds.
    let k = s.execute("query.kernel", &json!({})).expect("query.kernel after death");
    assert_eq!(k["kernel"]["backend"], "occt", "backend after recovery must still be occt: {k}");
    let recovered = s.execute("solid.box", &json!({ "origin": [100.0, 0.0, 0.0], "size": [5.0, 5.0, 5.0] })).expect("operation after respawn");
    assert_eq!(recovered["status"], "ok");

    // The recovered backend computes correct geometry on the surviving document.
    let metrics_after = s.execute("query.metrics", &json!({ "handle": holed_h })).expect("metrics after recovery");
    let volume_after = metrics_after["volume"].as_f64().expect("volume");
    assert!(
        (volume_after - volume_before).abs() < 1e-9 * volume_before.abs(),
        "volume changed across helper death: {volume_before} -> {volume_after}"
    );

    // A fresh boolean through the respawned helper works end to end.
    let tool =
        s.execute("solid.cylinder", &json!({ "center": [5.0, 5.0, -1.0], "radius": 2.0, "height": 8.0, "axis": [0.0, 0.0, 1.0] })).expect("tool");
    let again = s
        .execute("solid.subtract", &json!({ "target": holed_h, "tool": handle(&tool), "delete_operands": true }))
        .expect("boolean through respawned helper");
    assert_eq!(again["status"], "ok");
    let k2 = s.execute("query.kernel", &json!({})).expect("query.kernel final");
    assert_eq!(k2["kernel"]["backend"], "occt");
    assert_eq!(k2["kernel"]["ok"], true, "respawned helper must be healthy: {k2}");

    // Undo still works across the crash boundary.
    s.undo().expect("undo after recovery");
    s.redo().expect("redo after recovery");
}
