use cadcraft_doc::{EntityKind, FeatureOp, Handle};
use cadcraft_engine::Session;
use serde_json::json;

#[test]
fn box_metrics_are_exact_and_distinguish_analytical_source() {
    let mut session = Session::new();
    let box3d = session.execute("solid.box", &json!({"origin":[0,0,0],"size":[40,30,5]})).unwrap();
    let metrics = session.execute("query.metrics", &json!({"handle":box3d["handle"]})).unwrap();

    assert_eq!(metrics["volume"].as_f64().unwrap(), 6000.0);
    assert_eq!(metrics["surfaceArea"].as_f64().unwrap(), 3100.0);
    assert_eq!(metrics["volumeMethod"], "analytical");
    assert_eq!(metrics["surfaceAreaMethod"], "analytical");
}

#[test]
fn translated_box_metrics_remain_exact() {
    let mut session = Session::new();
    let box3d = session.execute("solid.box", &json!({"origin":[1,2,3],"size":[40,30,5]})).unwrap();
    let translated = session.execute("solid.translate", &json!({"handle":box3d["handle"],"delta":[10,20,30]})).unwrap();
    let handle = translated["handle"].as_str().unwrap();
    let metrics = session.execute("query.metrics", &json!({"handle":handle})).unwrap();

    assert_eq!(metrics["volume"].as_f64().unwrap(), 6000.0);
    assert_eq!(metrics["surfaceArea"].as_f64().unwrap(), 3100.0);
    assert_eq!(metrics["bbox"]["min"], json!([11.0, 22.0, 33.0]));
    assert_eq!(metrics["bbox"]["max"], json!([51.0, 52.0, 38.0]));
}

#[test]
fn curved_primitive_metrics_are_analytical() {
    let mut session = Session::new();
    let cylinder = session.execute("solid.cylinder", &json!({"center":[0,0,0],"radius":10,"height":20,"axis":[0,0,1]})).unwrap();
    let cylinder_metrics = session.execute("query.metrics", &json!({"handle":cylinder["handle"]})).unwrap();
    let cylinder_volume = 2000.0 * std::f64::consts::PI;
    let cylinder_area = 600.0 * std::f64::consts::PI;
    assert!((cylinder_metrics["volume"].as_f64().unwrap() - cylinder_volume).abs() < 1e-10);
    assert!((cylinder_metrics["surfaceArea"].as_f64().unwrap() - cylinder_area).abs() < 1e-10);
    assert_eq!(cylinder_metrics["volumeMethod"], "analytical");
    assert_eq!(cylinder_metrics["surfaceAreaMethod"], "analytical");

    let sphere = session.execute("solid.sphere", &json!({"center":[0,0,0],"radius":10})).unwrap();
    let sphere_metrics = session.execute("query.metrics", &json!({"handle":sphere["handle"]})).unwrap();
    let sphere_volume = 4000.0 * std::f64::consts::PI / 3.0;
    let sphere_area = 400.0 * std::f64::consts::PI;
    assert!((sphere_metrics["volume"].as_f64().unwrap() - sphere_volume).abs() < 1e-10);
    assert!((sphere_metrics["surfaceArea"].as_f64().unwrap() - sphere_area).abs() < 1e-10);
}

#[test]
fn boolean_metrics_use_tessellated_mesh_values() {
    let mut session = Session::new();
    let box3d = session.execute("solid.box", &json!({"size":[40,30,5]})).unwrap();
    let cylinder = session.execute("solid.cylinder", &json!({"center":[20,15,-1],"radius":4,"height":7,"axis":[0,0,1]})).unwrap();
    let holed = session.execute("solid.subtract", &json!({"target":box3d["handle"],"tool":cylinder["handle"]})).unwrap();
    let metrics = session.execute("query.metrics", &json!({"handle":holed["handle"]})).unwrap();

    let expected_volume = 6000.0 - 80.0 * std::f64::consts::PI;
    let expected_area = 3100.0 + 8.0 * std::f64::consts::PI;
    if super::solid3d_fixtures::occt_active() {
        // Under OCCT the metrics come from the exact B-rep, not a tessellation.
        assert!((metrics["volume"].as_f64().unwrap() - expected_volume).abs() < 1e-6 * expected_volume);
        assert!((metrics["surfaceArea"].as_f64().unwrap() - expected_area).abs() < 1e-6 * expected_area);
        assert_eq!(metrics["volumeMethod"], "kernel");
        assert_eq!(metrics["surfaceAreaMethod"], "kernel");
        return;
    }
    assert!((metrics["volume"].as_f64().unwrap() - expected_volume).abs() < 5.0);
    assert!((metrics["surfaceArea"].as_f64().unwrap() - expected_area).abs() / expected_area < 0.01);
    assert_eq!(metrics["volumeMethod"], "mesh");
    assert_eq!(metrics["surfaceAreaMethod"], "mesh");
}

#[test]
fn box_metrics_follow_rotation_mirror_and_uniform_scale() {
    let mut session = Session::new();
    let solid = session.execute("solid.box", &json!({"size":[2,3,4]})).unwrap();
    let handle = solid["handle"].as_str().unwrap();

    session.execute("solid.rotate", &json!({"handle":handle,"axis":[0,0,1],"angle":90})).unwrap();
    let rotated = session.execute("query.metrics", &json!({"handle":handle})).unwrap();
    assert_eq!(rotated["volume"], 24.0);
    assert_eq!(rotated["surfaceArea"], 52.0);
    assert_eq!(rotated["surface_area"], rotated["surfaceArea"]);
    assert_bounds_close(&rotated, [-3.0, 0.0, 0.0], [0.0, 2.0, 4.0]);

    session.execute("solid.mirror", &json!({"handle":handle,"origin":[0,0,0],"normal":[1,0,0]})).unwrap();
    let mirrored = session.execute("query.metrics", &json!({"handle":handle})).unwrap();
    assert_eq!(mirrored["volume"], 24.0);
    assert_eq!(mirrored["surfaceArea"], 52.0);
    assert_bounds_close(&mirrored, [0.0, 0.0, 0.0], [3.0, 2.0, 4.0]);

    session.execute("solid.scale", &json!({"handle":handle,"origin":[0,0,0],"factor":2})).unwrap();
    let scaled = session.execute("query.metrics", &json!({"handle":handle})).unwrap();
    assert_eq!(scaled["volume"], 192.0);
    assert_eq!(scaled["surfaceArea"], 208.0);
    assert_eq!(scaled["volumeMethod"], "analytical");
    assert_eq!(scaled["surfaceAreaMethod"], "analytical");
    assert_bounds_close(&scaled, [0.0, 0.0, 0.0], [6.0, 4.0, 8.0]);
}

#[test]
fn cylinder_metrics_follow_rotation_mirror_and_uniform_scale() {
    let mut session = Session::new();
    let solid = session.execute("solid.cylinder", &json!({"center":[0,0,0],"radius":2,"height":5,"axis":[0,0,1]})).unwrap();
    let handle = solid["handle"].as_str().unwrap();

    session.execute("solid.rotate", &json!({"handle":handle,"axis":[0,1,0],"angle":90})).unwrap();
    session.execute("solid.mirror", &json!({"handle":handle,"origin":[0,0,0],"normal":[1,0,0]})).unwrap();
    session.execute("solid.scale", &json!({"handle":handle,"origin":[0,0,0],"factor":2})).unwrap();
    let metrics = session.execute("query.metrics", &json!({"handle":handle})).unwrap();
    assert!((metrics["volume"].as_f64().unwrap() - 160.0 * std::f64::consts::PI).abs() < 1e-10);
    assert!((metrics["surfaceArea"].as_f64().unwrap() - 112.0 * std::f64::consts::PI).abs() < 1e-10);
    assert_bounds_close(&metrics, [-10.0, -4.0, -4.0], [0.0, 4.0, 4.0]);
}

#[test]
fn sphere_metrics_follow_rotation_mirror_and_uniform_scale() {
    let mut session = Session::new();
    let solid = session.execute("solid.sphere", &json!({"center":[1,2,3],"radius":2})).unwrap();
    let handle = solid["handle"].as_str().unwrap();

    session.execute("solid.rotate", &json!({"handle":handle,"axis":[0,0,1],"angle":90})).unwrap();
    session.execute("solid.mirror", &json!({"handle":handle,"origin":[0,0,0],"normal":[1,0,0]})).unwrap();
    session.execute("solid.scale", &json!({"handle":handle,"origin":[0,0,0],"factor":2})).unwrap();
    let metrics = session.execute("query.metrics", &json!({"handle":handle})).unwrap();
    let radius: f64 = 4.0;
    assert!((metrics["volume"].as_f64().unwrap() - 4.0 * std::f64::consts::PI * radius.powi(3) / 3.0).abs() < 1e-10);
    assert!((metrics["surfaceArea"].as_f64().unwrap() - 4.0 * std::f64::consts::PI * radius.powi(2)).abs() < 1e-10);
    assert_bounds_close(&metrics, [0.0, -2.0, 2.0], [8.0, 6.0, 10.0]);
}

fn assert_bounds_close(metrics: &serde_json::Value, min: [f64; 3], max: [f64; 3]) {
    for (actual, expected) in metrics["bbox"]["min"].as_array().unwrap().iter().zip(min) {
        assert!((actual.as_f64().unwrap() - expected).abs() < 1e-9, "{metrics}");
    }
    for (actual, expected) in metrics["bbox"]["max"].as_array().unwrap().iter().zip(max) {
        assert!((actual.as_f64().unwrap() - expected).abs() < 1e-9, "{metrics}");
    }
}

#[test]
fn primitive_positions_reject_invalid_values_without_changing_the_drawing_or_history() {
    let mut session = Session::new();
    let first = session.execute("solid.box", &json!({"size": [2, 4, 6]})).unwrap();
    let selected = Handle::parse_hex(first["handle"].as_str().unwrap()).unwrap();
    session.execute("solid.box", &json!({"origin": [10, 0, 0], "size": [2, 4, 6]})).unwrap();
    session.undo().unwrap();
    assert!(session.doc().unwrap().entity(selected).is_some());
    session.set_selection(vec![selected]);
    let before = session.state().unwrap().clone();
    assert_eq!(before.selection, vec![selected]);
    assert!(!before.undo.is_empty() && !before.redo.is_empty());

    for (command, field, params) in [("solid.box", "origin", json!({"size": [2, 4, 6]})), ("solid.sphere", "center", json!({"radius": 2}))] {
        for invalid in [json!(null), json!([1, 2]), json!(["10 mm", 2, 3]), json!({"x": 1, "z": 3})] {
            let mut params = params.clone();
            params[field] = invalid;
            let error = session.execute(command, &params).unwrap_err();
            assert!(
                matches!(error, cadcraft_engine::EngineError::BadParams { ref cmd, ref msg } if cmd == command && msg.contains(field)),
                "{error}"
            );

            let after = session.state().unwrap();
            assert!(std::sync::Arc::ptr_eq(&before.doc, &after.doc));
            assert_eq!(before.revision, after.revision);
            assert_eq!(before.selection, after.selection);
            for (previous, current) in [(&before.undo, &after.undo), (&before.redo, &after.redo)] {
                assert_eq!(previous.len(), current.len());
                for (previous, current) in previous.iter().zip(current) {
                    assert!(std::sync::Arc::ptr_eq(&previous.doc, &current.doc));
                    assert_eq!(previous.label, current.label);
                    assert_eq!(previous.selection, current.selection);
                }
            }
        }
    }
}

#[test]
fn primitive_positions_accept_omission_arrays_and_coordinate_objects() {
    for position in [None, Some(json!([10, -20, 30])), Some(json!({"x": 10, "y": -20, "z": 30}))] {
        let mut session = Session::new();
        let [x, y, z] = if position.is_some() { [10.0, -20.0, 30.0] } else { [0.0, 0.0, 0.0] };
        let mut box_params = json!({"size": [2, 4, 6]});
        let mut sphere_params = json!({"radius": 2});
        if let Some(position) = position {
            box_params["origin"] = position.clone();
            sphere_params["center"] = position;
        }

        let box3d = session.execute("solid.box", &box_params).unwrap();
        assert_eq!(box3d["bbox"], json!({"min": [x, y, z], "max": [x + 2.0, y + 4.0, z + 6.0]}));
        let sphere = session.execute("solid.sphere", &sphere_params).unwrap();
        assert_eq!(sphere["bbox"], json!({"min": [x - 2.0, y - 2.0, z - 2.0], "max": [x + 2.0, y + 2.0, z + 2.0]}));
    }
}

#[test]
fn legacy_sphere_commands_preserve_center_defaults() {
    for command in ["sphere", "sph"] {
        for (params, [x, y, z]) in [
            (json!({"radius": 2}), [0.0, 0.0, 0.0]),
            (json!({"radius": 2, "center": [10, -20, 30]}), [10.0, -20.0, 30.0]),
            (json!({"radius": 2, "center": null}), [0.0, 0.0, 0.0]),
        ] {
            let mut session = Session::new();
            let aliases = session.execute("aliasedit", &json!({})).unwrap();
            assert_eq!(aliases["aliases"], json!({}));

            let before_count = session.doc().unwrap().entity_count();
            let reply = session.execute(command, &params).unwrap();
            assert_eq!(reply["bbox"], json!({"min": [x - 2.0, y - 2.0, z - 2.0], "max": [x + 2.0, y + 2.0, z + 2.0]}));

            let handle = Handle::parse_hex(reply["handle"].as_str().unwrap()).unwrap();
            let doc = session.doc().unwrap();
            assert_eq!(doc.entity_count(), before_count + 1);
            let EntityKind::Solid3d(solid) = &doc.entity(handle).unwrap().kind else {
                panic!("{command} did not create a solid");
            };
            assert_eq!(solid.recipe.features.len(), 1);
            let FeatureOp::Sphere { center, radius } = solid.recipe.features[0].op else {
                panic!("{command} did not create a sphere");
            };
            assert_eq!([center.x, center.y, center.z], [x, y, z]);
            assert_eq!(radius, 2.0);
        }
    }
}
