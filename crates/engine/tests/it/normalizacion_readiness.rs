//! Normalización (engineering drawing standards) readiness audit:
//! 1. Layers & properties (creation, colors, Continuous/DASHED/CENTER linetypes, LTSCALE,
//!    lineweights, BYLAYER/BYBLOCK, visibility/lock/freeze).
//! 2. Dimensioning (DIMLINEAR, DIMALIGNED, DIMRADIUS, DIMDIAMETER, DIMANGULAR, DIMARC,
//!    DIMCONTINUE, DIMBASELINE, dimstyles/dimvars, exact geometric values).
//! 3. HATCH, TEXT, LAYOUT, MVIEW (Viewports), and PDF export with lineweights.
//! 4. Full DXF & DWG round-trip of a real dimensioned engineering part.

use cadcraft_engine::Session;
use cadcraft_engine::doc::color::Color;
use cadcraft_engine::doc::{EntityKind, Handle, Lineweight};
use cadcraft_engine::render::dimension_in;
use serde_json::json;

fn last_handle(s: &Session) -> String {
    s.doc().unwrap().model.last().unwrap().handle.hex()
}

fn dim_value(s: &Session, h: &str) -> String {
    let d = s.doc().unwrap();
    let ent = d.entity(Handle::parse_hex(h).unwrap()).unwrap();
    match &ent.kind {
        EntityKind::Dimension(dm) => dimension_in(d, dm).value,
        other => panic!("expected Dimension, got {other:?}"),
    }
}

#[test]
fn normalizacion_layers_and_properties() {
    let mut s = Session::new();
    let _ = s.new_drawing(false);

    // Load standard engineering linetypes (DASHED, CENTER) if not already loaded.

    // Create standard Normalización layers:
    // CONTORNOS (white/7, Continuous, 0.50mm)
    // OCULTAS   (green/3, DASHED, 0.25mm)
    // EJES      (red/1, CENTER, 0.18mm)
    // COTAS     (yellow/2, Continuous, 0.18mm)
    s.script("-layer\nn\nCONTORNOS\n\n").unwrap();
    s.script("-layer\nn\nOCULTAS\n\n").unwrap();
    s.script("-layer\nn\nEJES\n\n").unwrap();
    s.script("-layer\nn\nCOTAS\n\n").unwrap();
    {
        let d = s.doc_mut().unwrap();
        d.layer_mut("CONTORNOS").unwrap().lineweight = Lineweight::from_dxf(50);
        let ocultas = d.layer_mut("OCULTAS").unwrap();
        ocultas.color = Color::Index(3);
        ocultas.linetype = "DASHED".to_string();
        ocultas.lineweight = Lineweight::from_dxf(25);
        let ejes = d.layer_mut("EJES").unwrap();
        ejes.color = Color::Index(1);
        ejes.linetype = "CENTER".to_string();
        ejes.lineweight = Lineweight::from_dxf(18);
        d.layer_mut("COTAS").unwrap().lineweight = Lineweight::from_dxf(18);
    }

    // LTSCALE
    s.execute("ltscale", &json!({ "scale": 0.5 })).unwrap();

    // Visibility, lock, freeze
    s.script("-layer\noff\nOCULTAS\n\n").unwrap();
    s.script("-layer\nlo\nEJES\n\n").unwrap();
    s.script("-layer\nf\nCOTAS\n\n").unwrap();

    {
        let d = s.doc().unwrap();
        let cont = d.layer("CONTORNOS").unwrap();
        assert_eq!(cont.color, Color::Index(7));
        assert_eq!(cont.lineweight, Lineweight::from_dxf(50));

        let ocultas = d.layer("OCULTAS").unwrap();
        assert_eq!(ocultas.color, Color::Index(3));
        assert!(ocultas.linetype.eq_ignore_ascii_case("DASHED"));
        assert_eq!(ocultas.lineweight, Lineweight::from_dxf(25));
        assert!(!ocultas.on);

        let ejes = d.layer("EJES").unwrap();
        assert_eq!(ejes.color, Color::Index(1));
        assert!(ejes.linetype.eq_ignore_ascii_case("CENTER"));
        assert_eq!(ejes.lineweight, Lineweight::from_dxf(18));
        assert!(ejes.locked);

        let cotas = d.layer("COTAS").unwrap();
        assert!(cotas.frozen);
    }

    // Restore visibility/unlock/thaw
    s.script("-layer\non\nOCULTAS\n\n").unwrap();
    s.script("-layer\nu\nEJES\n\n").unwrap();
    s.script("-layer\nt\nCOTAS\n\n").unwrap();

    // BYLAYER / BYBLOCK defaults on a new entity
    s.script("-layer\ns\nCONTORNOS\n\n").unwrap();
    s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap();
    let l = last_handle(&s);
    let d = s.doc().unwrap();
    let ent = d.entity(Handle::parse_hex(&l).unwrap()).unwrap();
    assert_eq!(ent.common.layer, "CONTORNOS");
    assert_eq!(ent.common.color, Color::ByLayer);
    assert_eq!(ent.common.lineweight, Lineweight::ByLayer);
}

#[test]
fn normalizacion_dimensioning_suite() {
    let mut s = Session::new();
    let _ = s.new_drawing(false);

    // Base geometry: 100x60 plate with a 20x0 chamfer-like angled edge and a R15 circle + arc.
    s.execute("line", &json!({ "points": [[0, 0], [100, 0]] })).unwrap();
    s.execute("line", &json!({ "points": [[0, 0], [30, 40]] })).unwrap();
    s.execute("circle", &json!({ "center": [50, 30], "radius": 15 })).unwrap();
    let circ = last_handle(&s);
    s.execute("arc", &json!({ "center": [80, 30], "radius": 10, "start": 0, "end": 90 })).unwrap();
    let arc_h = last_handle(&s);

    // DIMLINEAR (horizontal = 100.0000, vertical = 60.0000)
    s.execute("dimlinear", &json!({ "p1": [0, 0], "p2": [100, 0], "at": [50, -10] })).unwrap();
    let d_lin_h = last_handle(&s);
    s.execute("dimlinear", &json!({ "p1": [100, 0], "p2": [100, 60], "at": [110, 30] })).unwrap();
    let d_lin_v = last_handle(&s);
    assert_eq!(dim_value(&s, &d_lin_h), "100.0000");
    assert_eq!(dim_value(&s, &d_lin_v), "60.0000");

    // DIMALIGNED (3-4-5 triangle -> 50.0000)
    s.execute("dimaligned", &json!({ "p1": [0, 0], "p2": [30, 40], "at": [10, 25] })).unwrap();
    let d_aln = last_handle(&s);
    assert_eq!(dim_value(&s, &d_aln), "50.0000");

    // DIMRADIUS (R15) & DIMDIAMETER (Ø30)
    s.execute("dimradius", &json!({ "handle": circ })).unwrap();
    let d_rad = last_handle(&s);
    s.execute("dimdiameter", &json!({ "handle": circ })).unwrap();
    let d_dia = last_handle(&s);
    assert!(dim_value(&s, &d_rad).contains("15.0000"), "got {}", dim_value(&s, &d_rad));
    assert!(dim_value(&s, &d_dia).contains("30.0000"), "got {}", dim_value(&s, &d_dia));

    // DIMANGULAR
    s.execute("dimangular", &json!({ "vertex": [0, 0], "p1": [100, 0], "p2": [30, 40], "at": [20, 10] })).unwrap();
    let d_ang = last_handle(&s);
    let ang_val = dim_value(&s, &d_ang);
    assert!(ang_val.contains("53"), "expected ~53 deg, got {ang_val}");

    // DIMARC (quarter circle of R10 -> 5*pi ≈ 15.7080)
    s.execute("dimarc", &json!({ "handle": arc_h, "at": [92, 42] })).unwrap();
    let d_arc = last_handle(&s);
    let arc_val = dim_value(&s, &d_arc);
    assert!(arc_val.contains("15.708"), "expected ~15.708, got {arc_val}");

    // DIMCONTINUE & DIMBASELINE from a linear dimension
    s.execute("dimlinear", &json!({ "p1": [0, 0], "p2": [25, 0], "at": [12.5, -20] })).unwrap();
    let d_base = last_handle(&s);
    s.execute("dimbaseline", &json!({ "base": d_base, "points": [[60, 0]] })).unwrap();
    let d_bl = last_handle(&s);
    assert_eq!(dim_value(&s, &d_bl), "60.0000");
    s.execute("dimcontinue", &json!({ "base": d_base, "points": [[90, 0]] })).unwrap();
    let d_cont = last_handle(&s);
    assert_eq!(dim_value(&s, &d_cont), "30.0000");
}

#[test]
fn normalizacion_part_roundtrip_and_pdf() {
    let mut s = Session::new();
    let _ = s.new_drawing(false);

    // 1. Layers
    s.script("-layer\nn\nCONTORNOS\n\n").unwrap();
    s.script("-layer\nn\nOCULTAS\n\n").unwrap();
    s.script("-layer\nn\nEJES\n\n").unwrap();
    s.script("-layer\nn\nCOTAS\n\n").unwrap();
    {
        let d = s.doc_mut().unwrap();
        d.layer_mut("CONTORNOS").unwrap().lineweight = Lineweight::from_dxf(50);
        let ocultas = d.layer_mut("OCULTAS").unwrap();
        ocultas.color = Color::Index(3);
        ocultas.linetype = "DASHED".to_string();
        ocultas.lineweight = Lineweight::from_dxf(25);
        let ejes = d.layer_mut("EJES").unwrap();
        ejes.color = Color::Index(1);
        ejes.linetype = "CENTER".to_string();
        ejes.lineweight = Lineweight::from_dxf(18);
        d.layer_mut("COTAS").unwrap().lineweight = Lineweight::from_dxf(18);
    }

    s.script("-layer\nn\nRAYADO\nc\n8\nRAYADO\n\n").unwrap();
    s.script("-layer\nn\nTEXTOS\nc\n7\nTEXTOS\n\n").unwrap();

    // 2. Outer contour (100x60) on CONTORNOS
    s.script("-layer\ns\nCONTORNOS\n\n").unwrap();
    s.execute("rectang", &json!({ "p1": [0, 0], "p2": [100, 60] })).unwrap();
    let boundary = last_handle(&s);
    s.execute("circle", &json!({ "center": [50, 30], "radius": 12 })).unwrap();
    let hole = last_handle(&s);

    // 3. Hidden line on OCULTAS & centerlines on EJES
    s.script("-layer\ns\nOCULTAS\n\n").unwrap();
    s.execute("line", &json!({ "points": [[20, 0], [20, 60]] })).unwrap();

    s.script("-layer\ns\nEJES\n\n").unwrap();
    s.execute("line", &json!({ "points": [[34, 30], [66, 30]] })).unwrap();
    s.execute("line", &json!({ "points": [[50, 14], [50, 46]] })).unwrap();

    // 4. HATCH on RAYADO
    s.script("-layer\ns\nRAYADO\n\n").unwrap();
    s.execute("hatch", &json!({ "handles": [boundary], "pattern": "ANSI31", "scale": 1.0, "angle": 45.0 })).unwrap();

    // 5. TEXT on TEXTOS
    s.script("-layer\ns\nTEXTOS\n\n").unwrap();
    s.execute("text", &json!({ "at": [5, -28], "height": 3.5, "text": "PLACA BASE - ESCALA 1:1" })).unwrap();

    // 6. Dimensions on COTAS
    s.script("-layer\ns\nCOTAS\n\n").unwrap();
    s.execute("dimlinear", &json!({ "p1": [0, 0], "p2": [100, 0], "at": [50, -12] })).unwrap();
    let d_w = last_handle(&s);
    s.execute("dimlinear", &json!({ "p1": [100, 0], "p2": [100, 60], "at": [112, 30] })).unwrap();
    let d_h = last_handle(&s);
    s.execute("dimaligned", &json!({ "p1": [0, 0], "p2": [30, 40], "at": [10, 25] })).unwrap();
    let d_diag = last_handle(&s);
    s.execute("dimradius", &json!({ "handle": hole })).unwrap();
    let d_r = last_handle(&s);
    s.execute("dimdiameter", &json!({ "handle": hole })).unwrap();
    let d_d = last_handle(&s);

    assert_eq!(dim_value(&s, &d_w), "100.0000");
    assert_eq!(dim_value(&s, &d_h), "60.0000");
    assert_eq!(dim_value(&s, &d_diag), "50.0000");
    assert!(dim_value(&s, &d_r).contains("12.0000"));
    assert!(dim_value(&s, &d_d).contains("24.0000"));

    // 7. Layout + MVIEW (Viewport)
    s.script("layout\nn\nA4-PLAN\n").unwrap();
    s.execute("mview", &json!({ "layout": "A4-PLAN", "p1": [10, 10], "p2": [200, 140] })).unwrap();

    let doc = s.doc().unwrap();
    let orig_model_count = doc.model.len();
    assert!(orig_model_count >= 11, "expected at least 11 model entities, got {orig_model_count}");

    // 8. PDF export with lineweights
    let pdf_bytes = cadcraft_io::write(doc, "normalizacion_part.pdf").unwrap();
    assert!(pdf_bytes.starts_with(b"%PDF-"), "expected PDF header");
    assert!(pdf_bytes.len() > 500, "expected non-trivial PDF output");

    // 9. DXF round-trip
    let dxf_bytes = cadcraft_io::write(doc, "normalizacion_part.dxf").unwrap();
    let dxf_doc = cadcraft_io::read(&dxf_bytes, "normalizacion_part.dxf").unwrap();
    assert_eq!(dxf_doc.model.len(), orig_model_count, "DXF round-trip entity count mismatch");
    assert!(dxf_doc.layer("CONTORNOS").is_some());
    assert!(dxf_doc.layer("OCULTAS").is_some());
    assert!(dxf_doc.layer("EJES").is_some());
    assert!(dxf_doc.layer("COTAS").is_some());

    // 10. DWG round-trip
    let dwg_bytes = cadcraft_io::write(doc, "normalizacion_part.dwg").unwrap();
    let dwg_doc = cadcraft_io::read(&dwg_bytes, "normalizacion_part.dwg").unwrap();
    assert_eq!(dwg_doc.model.len(), orig_model_count, "DWG round-trip entity count mismatch");
    assert!(dwg_doc.layer("CONTORNOS").is_some());
    assert!(dwg_doc.layer("OCULTAS").is_some());
    assert!(dwg_doc.layer("EJES").is_some());
    assert!(dwg_doc.layer("COTAS").is_some());
}

#[test]
fn normalizacion_alzado_planta_perfil_seccion_pdf() {
    let mut s = Session::new();
    let _ = s.new_drawing(false);

    // Standard Normalización layers with ISO lineweights and linetypes
    for name in ["CONTORNOS", "OCULTAS", "EJES", "COTAS", "RAYADO", "TEXTOS"] {
        s.script(&format!("-layer\nn\n{name}\n\n")).unwrap();
    }
    {
        let d = s.doc_mut().unwrap();
        d.layer_mut("CONTORNOS").unwrap().lineweight = Lineweight::from_dxf(50);
        let ocultas = d.layer_mut("OCULTAS").unwrap();
        ocultas.color = Color::Index(3);
        ocultas.linetype = "DASHED".to_string();
        ocultas.lineweight = Lineweight::from_dxf(25);
        let ejes = d.layer_mut("EJES").unwrap();
        ejes.color = Color::Index(1);
        ejes.linetype = "CENTER".to_string();
        ejes.lineweight = Lineweight::from_dxf(18);
        d.layer_mut("COTAS").unwrap().lineweight = Lineweight::from_dxf(18);
        d.layer_mut("RAYADO").unwrap().lineweight = Lineweight::from_dxf(18);
        d.layer_mut("TEXTOS").unwrap().lineweight = Lineweight::from_dxf(25);
    }
    s.execute("ltscale", &json!({ "scale": 0.5 })).unwrap();

    // 1. ALZADO (Front view at origin 0,0, size 80x50)
    s.script("-layer\ns\nCONTORNOS\n\n").unwrap();
    s.execute("rectang", &json!({ "p1": [0, 0], "p2": [80, 50] })).unwrap();
    s.script("-layer\ns\nOCULTAS\n\n").unwrap();
    s.execute("line", &json!({ "points": [[25, 0], [25, 50]] })).unwrap();
    s.execute("line", &json!({ "points": [[55, 0], [55, 50]] })).unwrap();
    s.script("-layer\ns\nEJES\n\n").unwrap();
    s.execute("line", &json!({ "points": [[40, -5], [40, 55]] })).unwrap();

    // 2. PLANTA (Top view below Alzado at y=-80..-30)
    s.script("-layer\ns\nCONTORNOS\n\n").unwrap();
    s.execute("rectang", &json!({ "p1": [0, -80], "p2": [80, -30] })).unwrap();
    s.execute("circle", &json!({ "center": [40, -55], "radius": 15 })).unwrap();
    let hole_planta = last_handle(&s);
    s.script("-layer\ns\nEJES\n\n").unwrap();
    s.execute("line", &json!({ "points": [[20, -55], [60, -55]] })).unwrap();
    s.execute("line", &json!({ "points": [[40, -75], [40, -35]] })).unwrap();

    // 3. PERFIL (Side view to the right of Alzado at x=110..160)
    s.script("-layer\ns\nCONTORNOS\n\n").unwrap();
    s.execute("rectang", &json!({ "p1": [110, 0], "p2": [160, 50] })).unwrap();
    s.script("-layer\ns\nOCULTAS\n\n").unwrap();
    s.execute("line", &json!({ "points": [[120, 0], [120, 50]] })).unwrap();
    s.execute("line", &json!({ "points": [[150, 0], [150, 50]] })).unwrap();

    // 4. SECCIÓN A-A (Section view at x=190..270 with ANSI31 hatch)
    s.script("-layer\ns\nCONTORNOS\n\n").unwrap();
    s.execute("rectang", &json!({ "p1": [190, 0], "p2": [270, 50] })).unwrap();
    let sec_boundary = last_handle(&s);
    s.script("-layer\ns\nRAYADO\n\n").unwrap();
    s.execute("hatch", &json!({ "handles": [sec_boundary], "pattern": "ANSI31", "scale": 1.0, "angle": 45.0 })).unwrap();

    // 5. Graphical dimensioning & labels
    s.script("-layer\ns\nCOTAS\n\n").unwrap();
    s.execute("dimlinear", &json!({ "p1": [0, 0], "p2": [80, 0], "at": [40, -12] })).unwrap();
    assert_eq!(dim_value(&s, &last_handle(&s)), "80.0000");
    s.execute("dimdiameter", &json!({ "handle": hole_planta })).unwrap();
    assert!(dim_value(&s, &last_handle(&s)).contains("30.0000"));

    s.script("-layer\ns\nTEXTOS\n\n").unwrap();
    s.execute("text", &json!({ "at": [25, 58], "height": 4.0, "text": "ALZADO" })).unwrap();
    s.execute("text", &json!({ "at": [25, -90], "height": 4.0, "text": "PLANTA" })).unwrap();
    s.execute("text", &json!({ "at": [120, 58], "height": 4.0, "text": "PERFIL" })).unwrap();
    s.execute("text", &json!({ "at": [205, 58], "height": 4.0, "text": "SECCION A-A" })).unwrap();

    // 6. Layout + Viewport with scale
    s.script("layout\nn\nA3-VISTAS\n").unwrap();
    s.execute("mview", &json!({ "layout": "A3-VISTAS", "p1": [10, 10], "p2": [400, 280], "scale": 0.5 })).unwrap();

    // 7. Export Model to PDF and verify
    let doc = s.doc().unwrap();
    let pdf_bytes = cadcraft_io::write(doc, "normalizacion_vistas.pdf").unwrap();
    assert!(pdf_bytes.starts_with(b"%PDF-"), "expected PDF header");
    assert!(pdf_bytes.len() > 1000, "expected non-trivial PDF output, got {} bytes", pdf_bytes.len());
    let pdf_str = String::from_utf8_lossy(&pdf_bytes);
    assert!(pdf_str.contains("%%EOF"), "expected PDF EOF marker");

    // 8. Export A3-VISTAS layout at 1:2 (scale 0.5) via `cadcraft_io::pdf::pdf`
    let layout_bytes = cadcraft_io::pdf::pdf(
        doc,
        &cadcraft_engine::doc::Space::Paper("A3-VISTAS".into()),
        &cadcraft_io::pdf::PdfOptions { scale: Some(0.5), ..Default::default() },
    )
    .unwrap();
    assert!(layout_bytes.starts_with(b"%PDF-"), "expected A3-VISTAS PDF header");
    assert!(layout_bytes.len() > 1000, "expected non-trivial A3-VISTAS PDF output, got {} bytes", layout_bytes.len());
}
