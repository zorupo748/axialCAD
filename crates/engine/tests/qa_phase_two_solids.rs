use cadcraft_engine::Session;
use serde_json::json;

#[test]
fn analytical_curved_primitives_and_sphere_stl() {
    let mut session = Session::new();
    for axis in [[0, 0, 1], [1, 0, 0]] {
        let c = session.execute("solid.cylinder", &json!({"radius":10, "height":20, "axis":axis})).unwrap();
        let metrics = session.execute("query.metrics", &json!({"handle":c["handle"]})).unwrap();
        assert!((metrics["volume"].as_f64().unwrap() - 2000.0 * std::f64::consts::PI).abs() < 1e-10);
    }
    let sphere = session.execute("solid.sphere", &json!({"radius":10})).unwrap();
    let translated = session.execute("solid.translate", &json!({"handle":sphere["handle"], "delta":[20,0,0]})).unwrap();
    assert!((translated["bbox"]["min"][0].as_f64().unwrap() - 10.0).abs() < 1e-10);
    let params = json!({"handle":sphere["handle"]});
    let metrics = session.execute("query.metrics", &params).unwrap();
    assert!((metrics["volume"].as_f64().unwrap() - 4000.0 * std::f64::consts::PI / 3.0).abs() < 1e-10);
    assert!((metrics["surfaceArea"].as_f64().unwrap() - 400.0 * std::f64::consts::PI).abs() < 1e-10);
    let output = std::env::temp_dir().join(format!("axialcad-qa-sphere-{}.stl", std::process::id()));
    let stl = session.execute("export.stl", &json!({"handles":[sphere["handle"]], "unit":"mm", "path":output})).unwrap();
    let bytes = std::fs::read(&output).unwrap();
    std::fs::remove_file(output).unwrap();
    assert_eq!(bytes.len(), 84 + 50 * stl["triangles_count"].as_u64().unwrap() as usize);
    assert_eq!(stl["topology"]["open_edges"], 0, "{stl}");
    assert_eq!(stl["topology"]["non_manifold_edges"], 0);
    assert_eq!(stl["topology"]["consistent_orientation"], true);
    assert!((stl["volume_mm3"].as_f64().unwrap() / metrics["volume"].as_f64().unwrap() - 1.0).abs() < 0.02);
    let dxf = cadcraft_io::write(session.doc().unwrap(), "sphere.dxf").unwrap();
    let reopened = cadcraft_io::read(&dxf, "sphere.dxf").unwrap();
    session.open_drawing(reopened, "Sphere", None);
    assert_eq!(session.execute("query.metrics", &params).unwrap(), metrics);
}

#[test]
fn coplanar_adjacent_and_disjoint_cuboids() {
    for (x, union, intersection, difference) in [
        (10, 6000.0, Some(2000.0), Some(2000.0)),
        (20, 8000.0, None, Some(4000.0)),
        (30, 8000.0, None, Some(4000.0)),
        (0, 4000.0, Some(4000.0), None),
    ] {
        for (command, expected) in [("solid.union", Some(union)), ("solid.intersect", intersection), ("solid.subtract", difference)] {
            let mut session = Session::new();
            let a = session.execute("solid.box", &json!({"size":[20,20,10]})).unwrap();
            let b = session.execute("solid.box", &json!({"size":[20,20,10],"origin":[x,0,0]})).unwrap();
            let result = session.execute(command, &json!({"target":a["handle"],"tool":b["handle"]}));
            if let Some(expected) = expected {
                let solid = result.unwrap();
                let metrics = session.execute("query.metrics", &json!({"handle":solid["handle"]})).unwrap();
                assert!((metrics["volume"].as_f64().unwrap() - expected).abs() < 1e-8, "{command} {x}: {metrics}");
            } else {
                assert!(result.unwrap_err().to_string().contains("empty solid"));
                assert_eq!(session.doc().unwrap().entity_count(), 2);
            }
        }
    }
}

#[test]
fn coplanar_staggered_union_and_enclosed_cut_preserve_topology() {
    for (command, origin, size, volume) in [("solid.union", [10, 10, 0], [20, 20, 10], 7000.0), ("solid.subtract", [5, 5, 2], [10, 10, 6], 3400.0)] {
        let mut session = Session::new();
        let a = session.execute("solid.box", &json!({"size":[20,20,10]})).unwrap();
        let b = session.execute("solid.box", &json!({"size":size,"origin":origin})).unwrap();
        let solid = session.execute(command, &json!({"target":a["handle"],"tool":b["handle"]})).unwrap();
        let metrics = session.execute("query.metrics", &json!({"handle":solid["handle"]})).unwrap();
        assert!((metrics["volume"].as_f64().unwrap() - volume).abs() < 1e-8, "{metrics}");
        let output = std::env::temp_dir().join(format!("axialcad-qa-{command}-{}.stl", std::process::id()));
        let stl = session.execute("export.stl", &json!({"handles":[solid["handle"]],"unit":"mm","path":output})).unwrap();
        std::fs::remove_file(output).unwrap();
        assert_eq!(stl["topology"]["open_edges"], 0);
        assert_eq!(stl["topology"]["non_manifold_edges"], 0);
    }
}

#[test]
fn coplanar_through_bore_command_has_one_undo_step_and_printable_stl() {
    let mut session = Session::new();
    let stock = session.execute("solid.box", &json!({"size":[60,40,5]})).unwrap();
    let tool = session.execute("solid.cylinder", &json!({"center":[30,20,0],"radius":5,"height":5})).unwrap();
    let part = session.execute("solid.subtract", &json!({"target":stock["handle"],"tool":tool["handle"],"delete_operands":true})).unwrap();
    let metrics = session.execute("query.metrics", &json!({"handle":part["handle"]})).unwrap();
    let volume = 12000.0 - 125.0 * std::f64::consts::PI;
    assert!((metrics["volume"].as_f64().unwrap() - volume).abs() < 3.0);
    assert_eq!(session.doc().unwrap().entity_count(), 1);
    session.execute("undo", &json!({})).unwrap();
    assert_eq!(session.doc().unwrap().entity_count(), 2);
    session.execute("redo", &json!({})).unwrap();
    assert_eq!(session.doc().unwrap().entity_count(), 1);
    let stl_path = std::env::temp_dir().join(format!("axialcad-qa-coplanar-bore-{}.stl", std::process::id()));
    let output = session.execute("export.stl", &json!({"handles":[part["handle"]], "unit":"mm", "path":stl_path})).unwrap();
    std::fs::remove_file(stl_path).unwrap();
    assert_eq!(output["topology"]["open_edges"], 0);
    assert_eq!(output["topology"]["non_manifold_edges"], 0);
    assert_eq!(output["topology"]["consistent_orientation"], true);
}
