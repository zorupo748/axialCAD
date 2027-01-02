//! Read-only commands answer with summaries and a bounded size: no meshes unless asked, and pages
//! to walk large drawings.

use cadcraft_engine::Session;
use serde_json::{Value, json};

/// Room for the items of a page plus the drawing's own summary.
const MOST: usize = 96 * 1024;

fn size(v: &Value) -> usize {
    v.to_string().len()
}

fn cylinder(s: &mut Session) -> String {
    s.execute("solid.cylinder", &json!({"center": [0, 0, 0], "radius": 10, "height": 5})).unwrap()["handle"].as_str().unwrap().into()
}

/// `n` lines, each with a long enough record to add up.
fn lines(s: &mut Session, n: usize) {
    // One zigzag of n segments is much quicker than n commands.
    let points: Vec<Value> = (0..=n).map(|i| json!([if i % 2 == 0 { 0.5 } else { 10.25 }, i])).collect();
    s.execute("line", &json!({ "points": points })).unwrap();
}

#[test]
fn a_solid_is_summarised_unless_its_mesh_is_asked_for() {
    let mut s = Session::new();
    let h = cylinder(&mut s);
    for (command, params) in [("entities", json!({})), ("drawing.inspect", json!({})), ("properties", json!({"handles": [h]}))] {
        let r = s.execute(command, &params).unwrap();
        assert!(size(&r) < 4096, "{command}: {} bytes", size(&r));
        assert!(!r.to_string().contains("corners"), "{command} sent the mesh");
    }
    let r = s.execute("entities", &json!({})).unwrap();
    let e = &r["entities"][0];
    assert_eq!(e["handle"], json!(h));
    assert_eq!(e["type"], "3D Solid");
    assert_eq!(e["bbox"][1][2], 5.0);
    assert!(e.get("geometry").is_none(), "{e}");
    let full = s.execute("entities", &json!({"includeMesh": true})).unwrap();
    assert!(full.to_string().contains("corners"));
    assert!(s.execute("properties", &json!({"handles": [h], "includeMesh": true})).unwrap().to_string().contains("corners"));
}

#[test]
fn flat_geometry_comes_when_asked() {
    let mut s = Session::new();
    lines(&mut s, 1);
    let r = s.execute("entities", &json!({})).unwrap();
    assert!(r["entities"][0].get("geometry").is_none());
    let r = s.execute("entities", &json!({"geometry": true})).unwrap();
    assert_eq!(r["entities"][0]["geometry"]["a"]["x"], 0.5);
}

#[test]
fn ten_thousand_objects_come_in_pages_that_fit() {
    let mut s = Session::new();
    lines(&mut s, 10_000);
    let all: Vec<String> = s.doc().unwrap().model.iter().map(|e| e.handle.hex()).collect();
    for command in ["entities", "drawing.inspect", "properties"] {
        let mut params = json!({"limit": 1_000_000, "handles": all});
        let mut seen = 0;
        for _ in 0..1000 {
            let r = s.execute(command, &params).unwrap();
            assert!(size(&r) <= MOST, "{command}: {} bytes", size(&r));
            let page = r[if command == "properties" { "objects" } else { "entities" }].as_array().unwrap().len();
            assert!(page > 0, "{command}: empty page");
            seen += page;
            let Some(next) = r["nextOffset"].as_u64() else { break };
            assert_eq!(next as usize, seen, "{command}");
            params["offset"] = json!(next);
        }
        assert_eq!(seen, 10_000, "{command}");
    }
    s.execute("selectall", &json!({})).unwrap();
    let r = s.execute("drawing.inspect", &json!({"entities": false})).unwrap();
    assert!(size(&r) <= MOST, "{} bytes", size(&r));
    assert_eq!(r["selectionCount"], 10_000);
    assert!(r.get("entities").is_none());
    let r = s.execute("list", &json!({"handles": all})).unwrap();
    assert!(size(&r) <= MOST, "list: {} bytes", size(&r));
    assert!(r["message"].as_str().unwrap().contains("more objects"));
}
