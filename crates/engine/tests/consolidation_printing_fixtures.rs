use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use cadcraft_engine::Session;
use serde_json::json;

const TOLERANCE: f64 = 1.0e-2;
const VOLUME_TOLERANCE: f64 = 10.0;

#[derive(Debug)]
struct StlReport {
    min: [f64; 3],
    max: [f64; 3],
    signed_volume: f64,
}

struct FixtureArtifacts {
    dir: PathBuf,
    retained: bool,
}

impl FixtureArtifacts {
    fn new(test_name: &str) -> Self {
        let output = std::env::var_os("AXIALCAD_STL_FIXTURE_DIR").map(PathBuf::from);
        let retained = output.is_some();
        let root = output.unwrap_or_else(std::env::temp_dir);
        fs::create_dir_all(&root).expect("fixture output root");
        let timestamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("valid system time").as_nanos();
        let dir = root.join(format!("cadcraft-stl-{}-{timestamp}-{test_name}", std::process::id()));
        fs::create_dir(&dir).expect("new fixture directory");
        Self { dir, retained }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.stl"))
    }
}

impl Drop for FixtureArtifacts {
    fn drop(&mut self) {
        if !self.retained {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

fn export_stl(
    session: &mut Session,
    handle: &str,
    name: &str,
    artifacts: &FixtureArtifacts,
    tolerance: f64,
    expected_volume: f64,
    expected_bounds: ([f64; 3], [f64; 3]),
) -> StlReport {
    let path = artifacts.path(name);

    let res = session
        .execute(
            "export.stl",
            &json!({
                "handles": [handle],
                "unit": "mm",
                "path": path.to_string_lossy(),
                "tolerance_mm": tolerance,
                // These fixtures check where the solid ends up in the drawing's own frame.
                "drop_to_bed": false
            }),
        )
        .unwrap_or_else(|error| panic!("{name}: STL export failed: {error}"));
    assert_eq!(res["status"], "ok", "{name}: {res}");
    assert_eq!(res["topology"]["open_edges"], 0, "{name}: {res}");
    assert_eq!(res["topology"]["non_manifold_edges"], 0, "{name}: {res}");
    assert_eq!(res["topology"]["consistent_orientation"], true, "{name}: {res}");

    let bytes = fs::read(&path).unwrap_or_else(|error| panic!("{name}: read STL: {error}"));
    let report = validate_binary_stl(&bytes);
    for axis in 0..3 {
        assert!(
            (report.min[axis] - expected_bounds.0[axis]).abs() < TOLERANCE,
            "{name}: min[{axis}]={} expected={}",
            report.min[axis],
            expected_bounds.0[axis]
        );
        assert!(
            (report.max[axis] - expected_bounds.1[axis]).abs() < TOLERANCE,
            "{name}: max[{axis}]={} expected={}",
            report.max[axis],
            expected_bounds.1[axis]
        );
    }
    assert!((report.signed_volume - expected_volume).abs() < VOLUME_TOLERANCE, "{name}: volume={} expected={expected_volume}", report.signed_volume);
    report
}

fn read_vec3(chunk: &[u8]) -> [f64; 3] {
    [
        f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as f64,
        f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]) as f64,
        f32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]) as f64,
    ]
}

fn quantize(vertex: [f64; 3]) -> [i64; 3] {
    [(vertex[0] * 100_000.0).round() as i64, (vertex[1] * 100_000.0).round() as i64, (vertex[2] * 100_000.0).round() as i64]
}

fn validate_binary_stl(bytes: &[u8]) -> StlReport {
    assert!(bytes.len() >= 84, "STL header is too short");
    let triangle_count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
    assert_eq!(bytes.len(), 84 + triangle_count * 50, "invalid binary STL size");
    assert!(triangle_count > 0, "STL contains no triangles");

    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    let mut signed_volume6 = 0.0;
    let mut undirected_edges: HashMap<([i64; 3], [i64; 3]), usize> = HashMap::new();
    let mut directed_edges: HashMap<([i64; 3], [i64; 3]), usize> = HashMap::new();

    for index in 0..triangle_count {
        let record = &bytes[84 + index * 50..84 + (index + 1) * 50];
        let normal = read_vec3(&record[0..12]);
        let vertices = [read_vec3(&record[12..24]), read_vec3(&record[24..36]), read_vec3(&record[36..48])];

        assert!(normal.iter().all(|value| value.is_finite()));
        for vertex in vertices {
            assert!(vertex.iter().all(|value| value.is_finite()), "non-finite vertex");
            for axis in 0..3 {
                min[axis] = min[axis].min(vertex[axis]);
                max[axis] = max[axis].max(vertex[axis]);
            }
        }

        let ab = [vertices[1][0] - vertices[0][0], vertices[1][1] - vertices[0][1], vertices[1][2] - vertices[0][2]];
        let ac = [vertices[2][0] - vertices[0][0], vertices[2][1] - vertices[0][1], vertices[2][2] - vertices[0][2]];
        let cross = [ab[1] * ac[2] - ab[2] * ac[1], ab[2] * ac[0] - ab[0] * ac[2], ab[0] * ac[1] - ab[1] * ac[0]];
        let area2 = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
        assert!(area2 > 1.0e-10, "degenerate triangle #{index}");
        let normal_dot = (cross[0] * normal[0] + cross[1] * normal[1] + cross[2] * normal[2]) / area2;
        assert!(normal_dot > 0.99, "normal mismatch on triangle #{index}");

        let p = vertices[0];
        let q = vertices[1];
        let r = vertices[2];
        signed_volume6 += p[0] * (q[1] * r[2] - q[2] * r[1]) - p[1] * (q[0] * r[2] - q[2] * r[0]) + p[2] * (q[0] * r[1] - q[1] * r[0]);

        let qvertices = [quantize(vertices[0]), quantize(vertices[1]), quantize(vertices[2])];
        for edge_index in 0..3 {
            let a = qvertices[edge_index];
            let b = qvertices[(edge_index + 1) % 3];
            *directed_edges.entry((a, b)).or_insert(0) += 1;
            let key = if a <= b { (a, b) } else { (b, a) };
            *undirected_edges.entry(key).or_insert(0) += 1;
        }
    }

    let mut open_edges = 0;
    let mut non_manifold_edges = 0;
    for count in undirected_edges.values() {
        if *count == 1 {
            open_edges += 1;
        } else if *count > 2 {
            non_manifold_edges += *count - 2;
        }
    }
    for (&(a, b), &forward) in &directed_edges {
        let reverse = *directed_edges.get(&(b, a)).unwrap_or(&0);
        if reverse == 0 && forward > 0 {
            open_edges += 1;
        }
    }
    assert_eq!(open_edges, 0, "STL has open edges");
    assert_eq!(non_manifold_edges, 0, "STL has non-manifold edges");

    StlReport { min, max, signed_volume: signed_volume6 / 6.0 }
}

fn metrics(session: &mut Session, handle: &str) -> serde_json::Value {
    session.execute("query.metrics", &json!({"handle": handle})).unwrap()
}

#[test]
fn calibration_box_fixture() {
    let artifacts = FixtureArtifacts::new("calibration-box");
    let mut session = Session::new();
    let result = session.execute("solid.box", &json!({"size":[40,30,5],"origin":[0,0,0]})).unwrap();
    let handle = result["handle"].as_str().unwrap();
    assert!((metrics(&mut session, handle)["volume"].as_f64().unwrap() - 6000.0).abs() < 0.1);
    let report = export_stl(&mut session, handle, "calibration-box", &artifacts, 0.05, 6000.0, ([0.0, 0.0, 0.0], [40.0, 30.0, 5.0]));
    assert!(report.signed_volume > 0.0);
}

#[test]
fn through_hole_plate_fixture() {
    let artifacts = FixtureArtifacts::new("through-hole-plate");
    let mut session = Session::new();
    let plate = session.execute("solid.box", &json!({"size":[40,30,5],"origin":[0,0,0]})).unwrap();
    let cutter = session.execute("solid.cylinder", &json!({"center":[20,15,-1],"radius":4,"height":7})).unwrap();
    let result = session.execute("solid.subtract", &json!({"target":plate["handle"],"tool":cutter["handle"]})).unwrap();
    let handle = result["handle"].as_str().unwrap();
    let expected = 40.0 * 30.0 * 5.0 - std::f64::consts::PI * 16.0 * 5.0;
    assert!((metrics(&mut session, handle)["volume"].as_f64().unwrap() - expected).abs() < 15.0);
    let report = export_stl(&mut session, handle, "through-hole-plate", &artifacts, 0.25, expected, ([0.0, 0.0, 0.0], [40.0, 30.0, 5.0]));
    assert!(report.signed_volume > 0.0);
}

#[test]
fn mechanical_bracket_fixture() {
    let artifacts = FixtureArtifacts::new("mechanical-bracket");
    let mut session = Session::new();
    let base = session.execute("solid.box", &json!({"size":[40,30,5],"origin":[0,0,0]})).unwrap();
    let web = session.execute("solid.box", &json!({"size":[5,30,25],"origin":[0,0,5]})).unwrap();
    let bracket = session.execute("solid.union", &json!({"target":base["handle"],"tool":web["handle"]})).unwrap();
    let cutter = session.execute("solid.cylinder", &json!({"center":[20,15,-1],"radius":4,"height":7})).unwrap();
    let result = session.execute("solid.subtract", &json!({"target":bracket["handle"],"tool":cutter["handle"]})).unwrap();
    let handle = result["handle"].as_str().unwrap();
    let expected = 6000.0 + 3750.0 - std::f64::consts::PI * 16.0 * 5.0;
    assert!((metrics(&mut session, handle)["volume"].as_f64().unwrap() - expected).abs() < 20.0);
    let report = export_stl(&mut session, handle, "mechanical-bracket", &artifacts, 0.25, expected, ([0.0, 0.0, 0.0], [40.0, 30.0, 30.0]));
    assert!(report.signed_volume > 0.0);
}

#[test]
fn cavity_part_fixture() {
    let artifacts = FixtureArtifacts::new("cavity-part");
    let mut session = Session::new();
    let shell = session.execute("solid.box", &json!({"size":[40,30,10],"origin":[0,0,0]})).unwrap();
    let cavity = session.execute("solid.box", &json!({"size":[20,15,6],"origin":[10,7.5,4]})).unwrap();
    let result = session.execute("solid.subtract", &json!({"target":shell["handle"],"tool":cavity["handle"]})).unwrap();
    let handle = result["handle"].as_str().unwrap();
    let expected = 40.0 * 30.0 * 10.0 - 20.0 * 15.0 * 6.0;
    assert!((metrics(&mut session, handle)["volume"].as_f64().unwrap() - expected).abs() < 15.0);
    let report = export_stl(&mut session, handle, "cavity-part", &artifacts, 0.25, expected, ([0.0, 0.0, 0.0], [40.0, 30.0, 10.0]));
    assert!(report.signed_volume > 0.0);
}

#[test]
fn multi_boolean_fixture() {
    let artifacts = FixtureArtifacts::new("multi-boolean");
    let mut session = Session::new();
    let a = session.execute("solid.box", &json!({"size":[20,20,10],"origin":[0,0,0]})).unwrap();
    let b = session.execute("solid.box", &json!({"size":[20,20,10],"origin":[10,10,0]})).unwrap();
    let union = session.execute("solid.union", &json!({"target":a["handle"],"tool":b["handle"]})).unwrap();
    let handle = union["handle"].as_str().unwrap();
    let expected = 7000.0;
    assert!((metrics(&mut session, handle)["volume"].as_f64().unwrap() - expected).abs() < 25.0);
    let report = export_stl(&mut session, handle, "multi-boolean-union", &artifacts, 0.25, expected, ([0.0, 0.0, 0.0], [30.0, 30.0, 10.0]));
    assert!(report.signed_volume > 0.0);

    let extra = session.execute("solid.box", &json!({"size":[10,10,10],"origin":[40,0,0]})).unwrap();
    let combined = session.execute("solid.union", &json!({"target":handle,"tool":extra["handle"]})).unwrap();
    let combined_handle = combined["handle"].as_str().unwrap();
    let combined_expected = 8000.0;
    assert!((metrics(&mut session, combined_handle)["volume"].as_f64().unwrap() - combined_expected).abs() < 25.0);
    let combined_report = export_stl(
        &mut session,
        combined_handle,
        "multi-boolean-two-unions",
        &artifacts,
        0.25,
        combined_expected,
        ([0.0, 0.0, 0.0], [50.0, 30.0, 10.0]),
    );
    assert!(combined_report.signed_volume > 0.0);
}

#[test]
fn transformed_solid_fixture() {
    let artifacts = FixtureArtifacts::new("transformed-solid");
    let mut session = Session::new();
    let box_result = session.execute("solid.box", &json!({"size":[20,10,5],"origin":[0,0,0]})).unwrap();
    let handle = box_result["handle"].as_str().unwrap();
    let translated = session.execute("solid.translate", &json!({"handle":handle,"delta":[100,-20,30]})).unwrap();
    let handle = translated["handle"].as_str().unwrap();
    assert!((metrics(&mut session, handle)["volume"].as_f64().unwrap() - 1000.0).abs() < 0.1);
    let report = export_stl(&mut session, handle, "transformed-solid", &artifacts, 0.05, 1000.0, ([100.0, -20.0, 30.0], [120.0, -10.0, 35.0]));
    assert!(report.signed_volume > 0.0);
    let rotated = session.execute("solid.rotate", &json!({"handle":handle,"axis":[0,0,1],"angle":90})).unwrap();
    let scaled = session.execute("solid.scale", &json!({"handle":rotated["handle"],"factor":2})).unwrap();
    let mirrored = session.execute("solid.mirror", &json!({"handle":scaled["handle"],"origin":[0,0,0],"normal":[1,0,0]})).unwrap();
    let transformed = mirrored["handle"].as_str().unwrap();
    let report =
        export_stl(&mut session, transformed, "transformed-solid-chain", &artifacts, 0.05, 8000.0, ([-40.0, 200.0, 60.0], [-20.0, 240.0, 70.0]));
    assert!(report.signed_volume > 0.0);
}
