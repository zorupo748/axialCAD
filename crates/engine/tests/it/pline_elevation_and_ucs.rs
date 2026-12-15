use cadcraft_doc::{EntityKind, Handle};
use cadcraft_engine::{Input, Session, geom::Vec3};
use serde_json::json;

fn handle_of(v: &serde_json::Value) -> Handle {
    Handle::parse_hex(v["handle"].as_str().unwrap()).unwrap()
}

#[test]
fn json_pline_preserves_elevation_and_rejects_non_coplanar() {
    let mut s = Session::new();
    let res = s
        .execute(
            "pline",
            &json!({
                "vertices": [[0.0, 0.0, 50.0], [10.0, 0.0, 50.0], [10.0, 5.0, 50.0]],
                "closed": true
            }),
        )
        .unwrap();
    let e = s.doc().unwrap().entity(handle_of(&res)).unwrap();
    let EntityKind::LwPolyline(pl) = &e.kind else { panic!("expected LwPolyline") };
    assert!((pl.elevation - 50.0).abs() < 1e-9);
    assert!(pl.closed);

    let err = s.execute("pline", &json!({ "vertices": [[0.0, 0.0, 50.0], [10.0, 0.0, 70.0]] })).unwrap_err();
    assert!(err.to_string().contains("coplanar"));
}

#[test]
fn interactive_pline_point3_preserves_elevation_sets_base3_and_rejects_non_coplanar() {
    let mut s = Session::new();
    s.start("pline").unwrap();
    s.input(Input::Point3(Vec3::new(10.0, 20.0, 100.0))).unwrap();
    assert_eq!(s.current_prompt().unwrap().base3, Some(Vec3::new(10.0, 20.0, 100.0)));

    s.input(Input::Point3(Vec3::new(20.0, 20.0, 125.0))).unwrap();
    assert!(s.log.iter().any(|l| l.contains("coplanar")), "expected coplanar error in log: {:?}", s.log);

    s.input(Input::Point3(Vec3::new(20.0, 20.0, 100.0))).unwrap();
    s.input(Input::Point3(Vec3::new(20.0, 30.0, 100.0))).unwrap();
    s.input(Input::Keyword("Close".into())).unwrap();

    let ent = s.doc().unwrap().model.iter().last().unwrap();
    let EntityKind::LwPolyline(pl) = &ent.kind else { panic!("expected LwPolyline") };
    assert!((pl.elevation - 100.0).abs() < 1e-9);
    assert!(pl.closed);
    assert_eq!(pl.vertices.len(), 3);
}

#[test]
fn pline_tilted_ucs_dxf_dwg_roundtrip_and_undo_redo() {
    let mut s = Session::new();
    let ucs = cadcraft_geom::UcsFrame::new(Vec3::new(10.0, 20.0, 30.0), Vec3::Y, Vec3::Z, Vec3::X);
    s.set_ucs(ucs).unwrap();

    let res = s
        .execute(
            "pline",
            &json!({
                "vertices": [[0.0, 0.0], [10.0, 0.0], [10.0, 5.0], [0.0, 5.0]],
                "closed": true
            }),
        )
        .unwrap();
    let h = handle_of(&res);
    let e = s.doc().unwrap().entity(h).unwrap();
    assert!(e.common.extrusion.near(ucs.z_axis, 1e-9));

    let dxf = cadcraft_io::write(s.doc().unwrap(), "pline.dxf").unwrap();
    let dxf_doc = cadcraft_io::read(&dxf, "pline.dxf").unwrap();
    assert_eq!(dxf_doc.model.len(), 1);
    assert!(dxf_doc.model.iter().next().unwrap().common.extrusion.near(ucs.z_axis, 1e-6));

    let dwg = cadcraft_io::write(s.doc().unwrap(), "pline.dwg").unwrap();
    let dwg_doc = cadcraft_io::read(&dwg, "pline.dwg").unwrap();
    assert_eq!(dwg_doc.model.len(), 1);
    assert!(dwg_doc.model.iter().next().unwrap().common.extrusion.near(ucs.z_axis, 1e-6));

    s.execute("undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().model.len(), 0);
    s.execute("redo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().model.len(), 1);
}
