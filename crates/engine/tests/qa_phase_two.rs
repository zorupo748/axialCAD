use cadcraft_engine::Session;
use serde_json::json;

#[test]
fn view_window_uses_corners_and_reports_supported_visual_styles() {
    let mut session = Session::new();
    session.execute("line", &json!({"points": [[100, 100], [200, 200]]})).unwrap();
    let points = json!({"p1": [0, 0], "p2": [20, 20]});
    let specific = session.execute("zoom.window", &points).unwrap();
    let general = session.execute("zoom", &json!({"mode": "window", "p1": points["p1"], "p2": points["p2"]})).unwrap();
    assert_eq!(specific, general);
    assert_eq!(session.execute("view.get", &json!({})).unwrap()["height"], 20.0);
    for (alias, canonical) in [("shaded", "Shaded"), ("shaded_with_edges", "Shaded with Edges"), ("shades_of_gray", "Shades of Gray")] {
        assert_eq!(session.execute("vscurrent", &json!({"style":alias})).unwrap()["style"], canonical);
    }
    for style in ["hidden", "realistic", "sketchy", "xray"] {
        assert!(session.execute("vscurrent", &json!({"style":style})).unwrap_err().to_string().contains("not supported yet"));
    }
}

#[test]
fn renamed_layer_state_can_be_restored_and_deleted_case_insensitively() {
    let mut session = Session::new();
    session.execute("layerstate.save", &json!({"name":"QA_STATE"})).unwrap();
    session.execute("layerstate.rename", &json!({"from":"qa_state", "to":"Qa_Renamed"})).unwrap();
    session.execute("layerstate.restore", &json!({"name":" QA_RENAMED "})).unwrap();
    session.execute("layerstate.delete", &json!({"name":"qa_renamed"})).unwrap();
    assert_eq!(session.execute("layerstate.list", &json!({})).unwrap()["states"], json!([]));
}

#[test]
fn measurement_and_precision_are_available_through_properties() {
    let mut session = Session::new();
    session.execute("dimlinear", &json!({"p1":[5, 5], "p2":[15, 5], "at":[5, 8]})).unwrap();
    let result = session.execute("drawing.inspect", &json!({"geometry": true})).unwrap();
    let dim = &result["entities"][0];
    assert_eq!(dim["geometry"]["measurement"], 10.0, "{dim}");
    let handles = json!([dim["handle"]]);
    session.execute("dimoverride", &json!({"handles":handles, "precision":3})).unwrap();
    let props = session.execute("properties", &json!({"handles":handles})).unwrap();
    assert_eq!(props["objects"][0]["geometry"]["overrides"]["decimals"], 3);
    assert_eq!(props["objects"][0]["geometry"]["measurement"], 10.0);
}

#[test]
fn numeric_aci_gradient_and_annotation_visibility_are_reported() {
    let mut session = Session::new();
    session.execute("rectang", &json!({"p1":[0,0], "p2":[20,20]})).unwrap();
    session.execute("gradient", &json!({"points":[[5,5]],"color1":1,"color2":5})).unwrap();
    let inspected = session.execute("drawing.inspect", &json!({"geometry": true})).unwrap();
    let hatch = &inspected["entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| !e["geometry"]["gradient"].is_null())
        .unwrap_or_else(|| panic!("{inspected}"))["geometry"]["gradient"];
    assert_eq!(hatch["color1"], json!({"kind":"index","value":1}), "{hatch}");
    assert_eq!(hatch["color2"], json!({"kind":"index","value":5}), "{hatch}");
    session.execute("annovisible.current", &json!({})).unwrap();
    assert_eq!(session.summary()["settings"]["annoallvisible"], false);
}

#[test]
fn chained_mocoro_uses_absolute_destinations_with_a_distant_base() {
    let mut session = Session::new();
    session.execute("line", &json!({"points":[[300,150],[310,150]]})).unwrap();
    let drawing = session.execute("drawing.inspect", &json!({"geometry": true})).unwrap();
    session
        .execute(
            "mocoro",
            &json!({
                "handles":[drawing["entities"][0]["handle"]],
                "base":[300,150],
                "ops":[{"move":[300,160]}, {"rotate":90}, {"scale":2}, {"copy":[320,160]}]
            }),
        )
        .unwrap();
    let drawing = session.execute("drawing.inspect", &json!({"geometry": true})).unwrap();
    let lines = drawing["entities"].as_array().unwrap();
    for (line, x) in lines.iter().zip([300.0, 320.0]) {
        for (key, y) in [("a", 160.0), ("b", 180.0)] {
            let pt = &line["geometry"][key];
            assert!((pt["x"].as_f64().unwrap() - x).abs() < 1e-10, "{line}");
            assert!((pt["y"].as_f64().unwrap() - y).abs() < 1e-10, "{line}");
        }
    }
    assert_eq!(lines.len(), 2);
}

#[test]
fn tangent_circle_uses_picks_and_rejects_an_invalid_radius() {
    let mut session = Session::new();
    let x = session.execute("line", &json!({"points":[[-10,0],[10,0]]})).unwrap();
    let y = session.execute("line", &json!({"points":[[0,-10],[0,10]]})).unwrap();
    let mut p = json!({"h1":x["handles"][0], "p1":[5,0], "h2":y["handles"][0], "p2":[0,5],"radius":2});
    session.execute("circle.ttr", &p).unwrap();
    let result = session.execute("drawing.inspect", &json!({"geometry": true})).unwrap();
    let circle = &result["entities"][2]["geometry"];
    assert_eq!(circle["center"]["x"], 2.0, "{circle}");
    assert_eq!(circle["center"]["y"], 2.0, "{circle}");
    p["radius"] = json!(-2);
    assert!(session.execute("circle.ttr", &p).unwrap_err().to_string().contains("must be positive"));
}

#[test]
fn radial_measurement_updates_with_associated_geometry() {
    let mut session = Session::new();
    let circle = session.execute("circle", &json!({"center":[0,0],"radius":10})).unwrap()["handle"].clone();
    let dim = session.execute("dimradius", &json!({"handle":circle,"at":[20,0]})).unwrap()["handle"].clone();
    session.execute("dimreassociate", &json!({"handles":[dim]})).unwrap();
    session.execute("properties.set", &json!({"handles":[circle],"radius":15})).unwrap();
    let props = session.execute("properties", &json!({"handles":[dim]})).unwrap();
    assert_eq!(props["objects"][0]["geometry"]["measurement"], 15.0, "{props}");
}
