//! BUG-006 engine-level regressions: curved-surface booleans through the real
//! command session, with undo/redo and DXF persistence roundtrip.
//!
//! Geometry mirrors the MCP-reported failures: a stepped block (base + pedestal)
//! unioned with a horizontal cylinder whose seam lies exactly in the pedestal
//! top plane, then a blind counterbore subtracted from the drilled front face.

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

fn handle(res: &serde_json::Value) -> String {
    res["handle"].as_str().expect("handle").to_string()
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

fn volume_of(s: &mut Session, h: &str) -> f64 {
    let m = s.execute("query.metrics", &json!({ "handle": h })).expect("query.metrics");
    assert_eq!(m["status"], "ok");
    m["volume"].as_f64().expect("volume")
}

#[test]
fn test_bug006_curved_union_undo_redo() {
    let mut s = Session::new();
    let step = make_stepped_block(&mut s);
    let step_volume = volume_of(&mut s, &step);
    assert!((step_volume - 142592.0).abs() < 1.0, "step volume {step_volume}");

    // Horizontal cylinder, axis +Y, seam exactly in the cutting plane z=42.
    let cyl = s
        .execute("solid.cylinder", &json!({ "center": [60.0, 28.0, 42.0], "radius": 22.0, "height": 24.0, "axis": [0.0, 1.0, 0.0] }))
        .expect("cylinder");
    let union = s
        .execute("solid.union", &json!({ "target": step, "tool": handle(&cyl), "delete_operands": true }))
        .expect("BUG-006 case 1 union command must succeed");
    assert_eq!(union["status"], "ok", "union failed: {union}");
    let union_h = handle(&union);
    let expected = 142592.0 + std::f64::consts::PI * 22.0 * 22.0 * 12.0;
    let v = volume_of(&mut s, &union_h);
    assert!((v - expected).abs() / expected < 2e-3, "union volume {v} vs {expected}");

    // Undo removes the union; redo restores it with the same volume.
    s.undo().expect("undo union");
    assert!(s.execute("query.solid", &json!({ "handle": union_h.clone() })).is_err());
    s.redo().expect("redo union");
    assert!(s.execute("query.solid", &json!({ "handle": union_h.clone() })).is_ok());
    let v2 = volume_of(&mut s, &union_h);
    assert!((v2 - v).abs() < 1e-6 * v.abs(), "redo volume {v2} vs {v}");
}

#[test]
fn test_bug006_counterbore_dxf_roundtrip() {
    init_io_hooks();
    let temp_dir = std::env::temp_dir().join(format!("cadcraft-bug006-{}", std::process::id()));
    fs::create_dir_all(&temp_dir).expect("create temp dir");
    let dxf_path = temp_dir.join("counterbore.dxf");

    let mut s = Session::new();
    let step = make_stepped_block(&mut s);

    // Through hole r=11 along Y.
    let hole = s
        .execute("solid.cylinder", &json!({ "center": [60.0, 24.0, 27.0], "radius": 11.0, "height": 32.0, "axis": [0.0, 1.0, 0.0] }))
        .expect("hole cylinder");
    let drilled =
        s.execute("solid.subtract", &json!({ "target": step, "tool": handle(&hole), "delete_operands": true })).expect("through hole subtract");
    assert_eq!(drilled["status"], "ok");
    let drilled_h = handle(&drilled);

    // Blind counterbore r=13.5, 4 deep from face Y=26.
    let cb = s
        .execute("solid.cylinder", &json!({ "center": [60.0, 24.0, 27.0], "radius": 13.5, "height": 6.0, "axis": [0.0, 1.0, 0.0] }))
        .expect("counterbore cylinder");
    let result = s
        .execute("solid.subtract", &json!({ "target": drilled_h, "tool": handle(&cb), "delete_operands": true }))
        .expect("BUG-006 case 2 counterbore command must succeed");
    assert_eq!(result["status"], "ok", "counterbore failed: {result}");
    let result_h = handle(&result);

    let expected = 142592.0 - std::f64::consts::PI * 11.0 * 11.0 * 28.0 - 245.0 * std::f64::consts::PI;
    let v = volume_of(&mut s, &result_h);
    assert!((v - expected).abs() / expected < 2e-3, "counterbore volume {v} vs {expected}");

    // DXF persistence roundtrip.
    s.execute("saveas", &json!({ "path": dxf_path.to_string_lossy() })).expect("saveas");
    assert!(dxf_path.exists());
    s.execute("close", &json!({})).expect("close");
    s.execute("open", &json!({ "path": dxf_path.to_string_lossy() })).expect("open");
    let q = s.execute("query.solid", &json!({ "handle": result_h.clone() })).expect("query.solid after reopen");
    assert_eq!(q["status"], "ok");
    let v2 = volume_of(&mut s, &result_h);
    assert!((v2 - v).abs() < 2e-3 * v.abs(), "volume after DXF roundtrip {v2} vs {v}");

    let _ = fs::remove_dir_all(&temp_dir);
}
