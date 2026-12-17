//! Integration tests for BUG-004 Task 1:
//! Default template parity between GUI and MCP `new_drawing` (`new`),
//! preserving GRIDMODE=0, PDMODE=35 (cross+circle), PDSIZE, custom layers,
//! units, dimstyles, and layouts, without silent fallback on missing templates.

use cadcraft_engine::{Session, cmd::file};
use serde_json::json;

#[test]
fn mcp_new_respects_default_template_gridmode_pdmode_layers_and_no_silent_fallback() {
    let dir = std::env::temp_dir().join(format!("axialcad_tmpl_test_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let tmpl_path = dir.join("academic_test.dxf");

    // 1. Build a template with GRIDMODE=0, PDMODE=35 (cross+circle), PDSIZE=2.5,
    //    custom layer, units (mm), and a layout.
    let mut s_tmpl = Session::new();
    s_tmpl.execute("setvar", &json!({ "name": "GRIDMODE", "value": 0 })).unwrap();
    s_tmpl.execute("setvar", &json!({ "name": "PDMODE", "value": 35 })).unwrap();
    s_tmpl.execute("setvar", &json!({ "name": "PDSIZE", "value": 2.5 })).unwrap();
    s_tmpl.execute("setvar", &json!({ "name": "INSUNITS", "value": 4 })).unwrap();
    s_tmpl.script("-layer\nm\nEJES_TMPL\nc\n1\n\n\n").unwrap();
    s_tmpl.script("layout\nn\nA4_TMPL\n").unwrap();
    let dxf_bytes = cadcraft_io::write(s_tmpl.doc().unwrap(), "academic_test.dxf").unwrap();
    std::fs::write(&tmpl_path, &dxf_bytes).unwrap();

    file::set_io(file::IoHooks {
        read: |b, n| cadcraft_io::read(b, n).map_err(|e| e.to_string()),
        write: |d, n| cadcraft_io::write(d, n).map_err(|e| e.to_string()),
        plot: None,
    });

    // 2. Configure qnew_template (same global hook used by GUI preferences).
    let prev = file::qnew_template();
    file::set_qnew_template(&tmpl_path.to_string_lossy());

    // 3. Call `new` with `{}` (exact MCP `new_drawing` call) and verify parity.
    let mut s = Session::new();
    s.execute("new", &json!({})).unwrap();
    assert!(!s.settings.gridmode, "GRIDMODE should be 0 (off) from template");
    assert_eq!(s.execute("getvar", &json!({ "name": "PDMODE" })).unwrap()["value"], 35, "PDMODE should be 35 (cross+circle)");
    let pdsize = s.execute("getvar", &json!({ "name": "PDSIZE" })).unwrap()["value"].as_f64().unwrap_or(0.0);
    assert!((pdsize - 2.5).abs() < 1e-6, "PDSIZE should be 2.5");
    assert_eq!(s.execute("getvar", &json!({ "name": "INSUNITS" })).unwrap()["value"], 4, "INSUNITS should be 4 (mm)");
    assert!(s.doc().unwrap().layers.iter().any(|l| l.name == "EJES_TMPL"), "custom layer EJES_TMPL preserved");
    assert!(s.doc().unwrap().layouts.iter().any(|l| l.name == "A4_TMPL"), "layout A4_TMPL preserved");

    // 4. Create a point and verify DXF round-trip preserves PDMODE/PDSIZE/GRIDMODE.
    s.execute("point", &json!({ "at": [10.0, 20.0, 0.0] })).unwrap();
    let saved = cadcraft_io::write(s.doc().unwrap(), "saved_from_tmpl.dxf").unwrap();
    let reopened = cadcraft_io::read(&saved, "saved_from_tmpl.dxf").unwrap();
    assert_eq!(reopened.header.i64("$PDMODE", -1), 35);
    assert_eq!(reopened.header.grid_mode(), Some(false));

    // 5. Missing template must return an explicit error (never silently substitute a blank doc).
    let bad = s.execute("new", &json!({ "template": "/nonexistent/missing_template.dwt" }));
    assert!(bad.is_err(), "missing template must error explicitly");

    file::set_qnew_template(&prev);
    let _ = std::fs::remove_dir_all(&dir);
}
