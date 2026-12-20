use cadcraft_doc::{EntityKind, Handle};
use cadcraft_engine::Session;
use serde_json::json;

fn h_of(v: &serde_json::Value, key: &str) -> Handle {
    Handle::parse_hex(v[key].as_str().unwrap()).unwrap()
}

#[test]
fn offset_preserves_z_elevation() {
    let mut s = Session::new();
    let lr = s.execute("line", &json!({ "points": [[10.0, 100.0, 30.0], [50.0, 100.0, 30.0]] })).unwrap();
    let lh = lr["handles"][0].as_str().unwrap();
    let or = s.execute("offset", &json!({ "handle": lh, "distance": 5.0, "side": [30.0, 110.0, 30.0] })).unwrap();
    let e = s.doc().unwrap().entity(h_of(&or, "handle")).unwrap();
    let EntityKind::Line(l) = &e.kind else { panic!("expected Line") };
    assert!((l.a.z - 30.0).abs() < 1e-9 && (l.b.z - 30.0).abs() < 1e-9);
}

#[test]
fn fillet_and_chamfer_preserve_z_elevation() {
    let mut s = Session::new();
    let l1 = s.execute("line", &json!({ "points": [[180.0, 100.0, 30.0], [210.0, 100.0, 30.0]] })).unwrap();
    let l2 = s.execute("line", &json!({ "points": [[210.0, 100.0, 30.0], [210.0, 130.0, 30.0]] })).unwrap();
    let h1 = l1["handles"][0].as_str().unwrap();
    let h2 = l2["handles"][0].as_str().unwrap();
    let fr = s.execute("fillet", &json!({ "h1": h1, "h2": h2, "radius": 5.0 })).unwrap();
    let ah = h_of(&fr, "arc");
    let EntityKind::Arc(a) = &s.doc().unwrap().entity(ah).unwrap().kind else { panic!("expected Arc") };
    assert!((a.center.z - 30.0).abs() < 1e-9);
    let EntityKind::Line(l1_after) = &s.doc().unwrap().entity(Handle::parse_hex(h1).unwrap()).unwrap().kind else { panic!() };
    assert!((l1_after.a.z - 30.0).abs() < 1e-9 && (l1_after.b.z - 30.0).abs() < 1e-9);

    let c1 = s.execute("line", &json!({ "points": [[240.0, 100.0, 30.0], [270.0, 100.0, 30.0]] })).unwrap();
    let c2 = s.execute("line", &json!({ "points": [[270.0, 100.0, 30.0], [270.0, 130.0, 30.0]] })).unwrap();
    let ch1 = c1["handles"][0].as_str().unwrap();
    let ch2 = c2["handles"][0].as_str().unwrap();
    let cr = s.execute("chamfer", &json!({ "h1": ch1, "h2": ch2, "d1": 5.0, "d2": 5.0 })).unwrap();
    let lh = h_of(&cr, "line");
    let EntityKind::Line(cl) = &s.doc().unwrap().entity(lh).unwrap().kind else { panic!("expected Line") };
    assert!((cl.a.z - 30.0).abs() < 1e-9 && (cl.b.z - 30.0).abs() < 1e-9);
}

#[test]
fn join_and_explode_preserve_z_elevation() {
    let mut s = Session::new();
    let j1 = s.execute("line", &json!({ "points": [[10.0, 160.0, 40.0], [30.0, 160.0, 40.0]] })).unwrap();
    let j2 = s.execute("line", &json!({ "points": [[30.0, 160.0, 40.0], [50.0, 160.0, 40.0]] })).unwrap();
    let jr = s.execute("join", &json!({ "handles": [j1["handles"][0], j2["handles"][0]] })).unwrap();
    let jh = h_of(&jr, "handle");
    let EntityKind::LwPolyline(pl) = &s.doc().unwrap().entity(jh).unwrap().kind else { panic!("expected LwPolyline") };
    assert!((pl.elevation - 40.0).abs() < 1e-9);

    let rr = s.execute("rectang", &json!({ "p1": [250.0, 200.0, 60.0], "p2": [280.0, 220.0, 60.0] })).unwrap();
    let er = s.execute("explode", &json!({ "handle": rr["handle"] })).unwrap();
    for h_val in er["handles"].as_array().unwrap() {
        let h = Handle::parse_hex(h_val.as_str().unwrap()).unwrap();
        let EntityKind::Line(l) = &s.doc().unwrap().entity(h).unwrap().kind else { panic!("expected Line") };
        assert!((l.a.z - 60.0).abs() < 1e-9 && (l.b.z - 60.0).abs() < 1e-9);
    }
}

#[test]
fn splinedit_rejects_a_spatial_spline_and_keeps_its_data() {
    // The spline.cv command stores its 3D control points (z = 30 here). SPLINEDIT is a planar
    // only command: it must reject the spatial spline explicitly instead of editing a projected
    // copy, and leave the original data untouched.
    let mut s = Session::new();
    let sr = s
        .execute(
            "spline.cv",
            &json!({ "control": [[400.0, 250.0, 30.0], [410.0, 270.0, 30.0], [430.0, 270.0, 30.0], [440.0, 250.0, 30.0]], "degree": 3 }),
        )
        .unwrap();
    let sh = sr["handle"].as_str().unwrap();
    let err = s.execute("splinedit", &json!({ "handle": sh, "option": "close" })).unwrap_err();
    assert!(err.to_string().contains("spatial"), "{err}");
    let EntityKind::Spline(sp) = &s.doc().unwrap().entity(Handle::parse_hex(sh).unwrap()).unwrap().kind else { panic!("expected Spline") };
    assert!(!sp.closed, "the rejected edit changed nothing");
    assert!(sp.control.iter().all(|c| (c.z - 30.0).abs() < 1e-9), "the z data is intact: {:?}", sp.control);
}
