//! Exports for 3D printing: STL and 3MF from several solids, on the command path.

use std::io::Read;

use cadcraft_engine::Session;
use serde_json::{Value, json};

fn cube(s: &mut Session, origin: [f64; 3], size: f64) -> String {
    let r = s.execute("solid.box", &json!({"origin": origin, "size": [size, size, size]})).unwrap();
    r["handle"].as_str().unwrap().to_string()
}

fn session() -> Session {
    let mut s = Session::new();
    s.execute("setvar", &json!({"name": "INSUNITS", "value": 4})).unwrap();
    s
}

/// The report of an export that writes nothing.
fn dry(s: &mut Session, command: &str, handles: &[&str], extra: Value) -> Result<Value, String> {
    let mut p = json!({"handles": handles, "dry_run": true});
    p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    s.execute(command, &p).map_err(|e| e.to_string())
}

fn near(a: &Value, b: f64) -> bool {
    (a.as_f64().unwrap() - b).abs() <= b.abs() * 1e-6 + 1e-6
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("cadcraft-print3d-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn separate_solids_export_without_asking() {
    let mut s = session();
    let (a, b) = (cube(&mut s, [0.0; 3], 10.0), cube(&mut s, [20.0, 0.0, 0.0], 10.0));
    let r = dry(&mut s, "export.stl", &[&a, &b], json!({})).unwrap();
    assert_eq!(r["triangles_count"], 24);
    assert!(near(&r["volume_mm3"], 2000.0), "{r}");
    assert!(r.get("contacts").is_none(), "{r}");
}

#[test]
fn solids_that_share_a_face_ask_and_every_answer_works() {
    let mut s = session();
    let (a, b) = (cube(&mut s, [0.0; 3], 10.0), cube(&mut s, [10.0, 0.0, 0.0], 10.0));
    let err = dry(&mut s, "export.stl", &[&a, &b], json!({})).unwrap_err();
    assert!(err.contains("touch") && err.contains("merge") && err.contains(&a) && err.contains(&b), "{err}");
    for mode in ["merge", "together", "separate"] {
        let r = dry(&mut s, "export.stl", &[&a, &b], json!({"mode": mode})).unwrap();
        assert!(near(&r["volume_mm3"], 2000.0), "{mode}: {r}");
        assert_eq!(r["contacts"][0]["kind"], "touch", "{mode}: {r}");
        assert_eq!(r.get("warning").is_some(), mode == "together", "{mode}: {r}");
    }
}

#[test]
fn solids_that_share_an_edge_export_apart_and_say_why_they_cannot_merge() {
    let mut s = session();
    let (a, b) = (cube(&mut s, [0.0; 3], 10.0), cube(&mut s, [10.0, 10.0, 0.0], 10.0));
    assert!(dry(&mut s, "export.stl", &[&a, &b], json!({})).unwrap_err().contains("touch"));
    for mode in ["together", "separate"] {
        let r = dry(&mut s, "export.stl", &[&a, &b], json!({"mode": mode})).unwrap();
        assert_eq!(r["triangles_count"], 24, "{mode}");
    }
    let err = dry(&mut s, "export.stl", &[&a, &b], json!({"mode": "merge"})).unwrap_err();
    assert!(err.contains("edge") && err.contains("separate"), "{err}");
}

#[test]
fn overlapping_solids_are_never_silent_and_count_shared_volume_once() {
    let mut s = session();
    let (a, b) = (cube(&mut s, [0.0; 3], 10.0), cube(&mut s, [5.0, 5.0, 5.0], 10.0));
    assert!(dry(&mut s, "export.stl", &[&a, &b], json!({})).unwrap_err().contains("overlap"));
    for mode in ["merge", "together"] {
        let r = dry(&mut s, "export.3mf", &[&a, &b], json!({"mode": mode})).unwrap();
        assert!(near(&r["volume_mm3"], 1875.0), "{mode}: {r}");
    }
}

#[test]
fn dropping_to_the_bed_moves_the_file_and_not_the_drawing() {
    let mut s = session();
    let a = cube(&mut s, [500.0, 500.0, -50.0], 10.0);
    let before = s.doc().unwrap().clone();
    let r = dry(&mut s, "export.stl", &[&a], json!({})).unwrap();
    assert!(near(&r["bbox_mm"]["min"][0], 500.0) && near(&r["bbox_mm"]["min"][2], 0.0), "{r}");
    assert!(near(&r["raised_mm"], 50.0), "{r}");
    let r = dry(&mut s, "export.stl", &[&a], json!({"drop_to_bed": false})).unwrap();
    assert!(near(&r["bbox_mm"]["min"][2], -50.0), "{r}");
    assert_eq!(s.doc().unwrap(), &before);
}

/// Vertices and items of a 3MF package, read with code that did not write it.
fn read_3mf(path: &std::path::Path) -> (String, usize, Vec<[f64; 3]>) {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut xml = String::new();
    archive.by_name("3D/3dmodel.model").unwrap().read_to_string(&mut xml).unwrap();
    let objects = xml.matches("<object ").count();
    let items = xml
        .split("<item ")
        .skip(1)
        .map(|item| {
            let transform = item.split("transform=\"").nth(1).unwrap().split('"').next().unwrap();
            let v: Vec<f64> = transform.split(' ').map(|n| n.parse().unwrap()).collect();
            [v[9], v[10], v[11]]
        })
        .collect();
    (xml, objects, items)
}

#[test]
fn equal_parts_are_one_object_placed_several_times() {
    let mut s = session();
    let a = cube(&mut s, [0.0; 3], 10.0);
    let b = cube(&mut s, [20.0, 0.0, 0.0], 10.0);
    let c = cube(&mut s, [40.0, 0.0, 0.0], 12.0);
    let dir = temp_dir("copies");
    let path = dir.join("parts.3mf");
    s.execute("export.3mf", &json!({"handles": [a, b, c], "path": path.to_str().unwrap()})).unwrap();
    let (xml, objects, items) = read_3mf(&path);
    assert_eq!(objects, 2, "{xml}");
    assert_eq!(items.len(), 3);
    assert!(items.contains(&[20.0, 0.0, 0.0]) && items.contains(&[40.0, 0.0, 0.0]), "{items:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Twelve copies from a rectangular array are one mesh: the mesher cuts a curved surface
/// differently depending on where it is, so they are recognised before meshing.
#[test]
fn copies_of_a_curved_solid_share_one_mesh() {
    let mut s = session();
    let h = s.execute("solid.cylinder", &json!({"center": [1.7, 2.3, 0], "radius": 3, "height": 10})).unwrap()["handle"].clone();
    let r =
        s.execute("arrayrect", &json!({"handles": [h], "rows": 3, "cols": 4, "rowSpacing": 12.3, "colSpacing": 11.7, "associative": false})).unwrap();
    let mut handles = vec![h];
    handles.extend(r["handles"].as_array().unwrap().iter().cloned());
    // One more, drawn on its own elsewhere.
    handles.push(s.execute("solid.cylinder", &json!({"center": [200, 0, 5], "radius": 3, "height": 10})).unwrap()["handle"].clone());
    let dir = temp_dir("array");
    let path = dir.join("array.3mf");
    s.execute("export.3mf", &json!({"handles": handles, "path": path.to_str().unwrap()})).unwrap();
    let (_, objects, items) = read_3mf(&path);
    assert_eq!((objects, items.len()), (1, 13));
    std::fs::remove_dir_all(dir).unwrap();
}

/// Kept apart but together in the file, solids that meet are one mesh: PrusaSlicer 2.7.2 opens
/// 3MF components as loose objects and moves them apart.
#[test]
fn two_touching_cubes_are_one_mesh_and_one_item() {
    let mut s = session();
    let a = cube(&mut s, [0.0; 3], 10.0);
    let b = cube(&mut s, [10.0, 0.0, 0.0], 10.0);
    let dir = temp_dir("touching");
    let path = dir.join("touching.3mf");
    s.execute("export.3mf", &json!({"handles": [a, b], "path": path.to_str().unwrap(), "mode": "together"})).unwrap();
    let (xml, objects, items) = read_3mf(&path);
    assert_eq!((objects, items.len()), (1, 1), "{xml}");
    assert_eq!(xml.matches("<triangle ").count(), 24, "{xml}");
    assert_eq!(xml.matches("<vertex ").count(), 16, "the solids share no vertex: {xml}");
    assert!(!xml.contains("<component"), "{xml}");
    assert!(xml.contains("name=\"Assembly "), "{xml}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A group has a color only when all its solids have that one.
#[test]
fn a_group_of_solids_has_a_color_only_when_they_agree() {
    let dir = temp_dir("colors");
    for (second, colored) in [("1", true), ("3", false)] {
        let mut s = session();
        s.execute("setvar", &json!({"name": "CECOLOR", "value": "1"})).unwrap();
        let a = cube(&mut s, [0.0; 3], 10.0);
        s.execute("setvar", &json!({"name": "CECOLOR", "value": second})).unwrap();
        let b = cube(&mut s, [5.0, 5.0, 5.0], 10.0);
        let alone = cube(&mut s, [100.0, 0.0, 0.0], 10.0);
        let path = dir.join(format!("colors{second}.3mf"));
        let r = s.execute("export.3mf", &json!({"handles": [a, b, alone], "path": path.to_str().unwrap(), "mode": "together"})).unwrap();
        let warning = r["warning"].as_str().unwrap();
        assert!(warning.contains("safe choice") && !warning.contains("crash"), "{r}");
        let (xml, objects, items) = read_3mf(&path);
        assert_eq!((objects, items.len()), (2, 2), "{xml}");
        let group = xml.split("<object ").find(|o| o.contains("name=\"Assembly ")).unwrap();
        assert_eq!(group.split('>').next().unwrap().contains("pid="), colored, "{xml}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_preview_runs_apart_from_the_session_and_can_be_cancelled() {
    use std::sync::atomic::AtomicBool;

    use cadcraft_engine::cmd::solids::print_work;
    let mut s = session();
    cube(&mut s, [0.0; 3], 10.0);
    cube(&mut s, [10.0, 0.0, 0.0], 10.0);
    let params = json!({"all": true, "mode": "merge"});
    let cancelled = print_work(&s, &params, false).unwrap()(&AtomicBool::new(true));
    assert!(cancelled.err().unwrap().to_string().contains("cancelled"));

    let work = print_work(&s, &params, false).unwrap();
    let preview = std::thread::spawn(move || work(&AtomicBool::new(false))).join().unwrap().unwrap();
    assert_eq!(preview.report["mode"], "merge");
    assert_eq!(preview.report["solids_count"], 2);
    let dir = temp_dir("preview");
    let path = dir.join("merged.3mf");
    assert_eq!(preview.write(path.to_str().unwrap()).unwrap(), vec![path.to_str().unwrap().to_string()]);
    assert_eq!(std::fs::metadata(&path).unwrap().len(), preview.report["bytes"].as_u64().unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn inches_and_centimetres_arrive_in_millimetres() {
    for (insunits, side, mm) in [(1, 2.0, 50.8), (5, 2.0, 20.0)] {
        let mut s = Session::new();
        s.execute("setvar", &json!({"name": "INSUNITS", "value": insunits})).unwrap();
        let a = cube(&mut s, [side, 0.0, 0.0], side);
        let dir = temp_dir(&format!("units-{insunits}"));
        let path = dir.join("part.3mf");
        let r = s.execute("export.3mf", &json!({"handles": [a], "path": path.to_str().unwrap()})).unwrap();
        for axis in 0..3 {
            assert!(near(&r["size_mm"][axis], mm), "{r}");
        }
        let (xml, _, items) = read_3mf(&path);
        assert!(xml.contains("unit=\"millimeter\""), "{xml}");
        assert!((items[0][0] - mm).abs() < 1e-9, "{items:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// A plate with holes of 3, 5 and 8 mm: closed at every quality, and rounder when finer.
#[test]
fn a_drilled_plate_is_closed_and_its_small_holes_are_round() {
    let mut s = session();
    let mut plate = s.execute("solid.box", &json!({"origin": [0, 0, 0], "size": [40, 20, 5]})).unwrap()["handle"].as_str().unwrap().to_string();
    for (x, diameter) in [(8.0, 3.0), (18.0, 5.0), (30.0, 8.0)] {
        let hole = s.execute("solid.cylinder", &json!({"center": [x, 10.0, -1.0], "radius": diameter / 2.0, "height": 7.0})).unwrap();
        plate = s.execute("subtract", &json!({"from": [plate], "remove": [hole["handle"]]})).unwrap()["handle"].as_str().unwrap().to_string();
    }
    let holes: f64 = [1.5_f64, 2.5, 4.0].iter().map(|r| std::f64::consts::PI * r * r * 5.0).sum();
    let exact = 40.0 * 20.0 * 5.0 - holes;
    let mut last = 0;
    for quality in ["draft", "normal", "fine"] {
        let r = dry(&mut s, "export.stl", &[&plate], json!({"quality": quality})).unwrap();
        let triangles = r["triangles_count"].as_u64().unwrap();
        assert!(triangles > last, "{quality}: {triangles} after {last}");
        last = triangles;
        let error = (r["volume_mm3"].as_f64().unwrap() - exact).abs() / exact;
        assert!(error < 0.01, "{quality}: volume error {error}");
    }
}

#[test]
fn separate_writes_one_file_each_and_never_over_another() {
    let mut s = session();
    let (a, b) = (cube(&mut s, [0.0; 3], 10.0), cube(&mut s, [10.0, 0.0, 0.0], 10.0));
    let dir = temp_dir("separate");
    let taken = dir.join(format!("part-{a}.stl"));
    std::fs::write(&taken, b"mine").unwrap();
    let r = s.execute("export.stl", &json!({"handles": [a, b], "path": dir.join("part.stl").to_str().unwrap(), "mode": "separate"})).unwrap();
    let files: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert_eq!(files.len(), 2, "{r}");
    assert!(files[0].ends_with(&format!("part-{a}-2.stl")) && files[1].ends_with(&format!("part-{b}.stl")), "{files:?}");
    assert_eq!(std::fs::read(taken).unwrap(), b"mine");
    assert!(!dir.join("part.stl").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

/// The findings of a check as `(severity, code, handles)`.
fn findings(report: &Value) -> Vec<(String, String, Vec<String>)> {
    let text = |v: &Value| v.as_str().unwrap().to_string();
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (text(&f["severity"]), text(&f["code"]), f["handles"].as_array().unwrap().iter().map(text).collect()))
        .collect()
}

#[test]
fn a_good_solid_passes_the_check_without_a_printer() {
    let mut s = session();
    cube(&mut s, [0.0; 3], 20.0);
    let r = s.execute("printcheck", &json!({})).unwrap();
    assert!(findings(&r).is_empty(), "{r}");
    assert_eq!(r["blocks"], false);
    assert!(near(&r["size_mm"][0], 20.0), "{r}");
}

#[test]
fn the_check_names_solids_that_touch_or_overlap() {
    let mut s = session();
    let a = cube(&mut s, [0.0; 3], 20.0);
    let b = cube(&mut s, [20.0, 0.0, 0.0], 20.0);
    let c = cube(&mut s, [30.0, 0.0, 0.0], 20.0);
    let r = s.execute("printcheck", &json!({})).unwrap();
    let found = findings(&r);
    assert!(found.contains(&("warning".into(), "touch".into(), vec![a, b.clone()])), "{r}");
    assert!(found.contains(&("warning".into(), "overlap".into(), vec![b, c])), "{r}");
    assert_eq!(r["blocks"], false);
}

#[test]
fn the_check_compares_each_part_and_the_whole_with_the_printer() {
    let mut s = session();
    let bed = json!({"width": 100, "depth": 50, "height": 60});
    // Fits only turned a quarter round.
    let turned = s.execute("solid.box", &json!({"size": [40, 90, 10]})).unwrap();
    let turned = turned["handle"].as_str().unwrap().to_string();
    let r = s.execute("printcheck", &json!({"handles": [turned], "printer": bed})).unwrap();
    assert!(findings(&r).is_empty(), "{r}");

    let tall = cube(&mut s, [500.0, 0.0, 0.0], 70.0);
    let r = s.execute("printcheck", &json!({"handles": [tall], "printer": bed})).unwrap();
    assert_eq!(findings(&r), vec![("warning".to_string(), "too_big".to_string(), vec![tall.clone()])], "{r}");

    let (a, b) = (cube(&mut s, [0.0, 0.0, 100.0], 30.0), cube(&mut s, [200.0, 0.0, 100.0], 30.0));
    let r = s.execute("printcheck", &json!({"handles": [a, b], "printer": bed})).unwrap();
    assert_eq!(findings(&r), vec![("warning".to_string(), "all_too_big".to_string(), vec![])], "{r}");
}

#[test]
fn the_check_doubts_missing_units_and_unlikely_sizes() {
    let mut s = session();
    let small = cube(&mut s, [0.0; 3], 2.0);
    let r = s.execute("printcheck", &json!({"handles": [small]})).unwrap();
    assert_eq!(findings(&r)[0].1, "suspicious_size", "{r}");
    s.execute("setvar", &json!({"name": "INSUNITS", "value": 6})).unwrap();
    let large = cube(&mut s, [10.0, 0.0, 0.0], 20.0);
    let r = s.execute("printcheck", &json!({"handles": [large]})).unwrap();
    assert_eq!(findings(&r)[0].1, "suspicious_size", "{r}");
    assert!(near(&r["size_mm"][0], 20_000.0), "{r}");
    s.execute("setvar", &json!({"name": "INSUNITS", "value": 0})).unwrap();
    let r = s.execute("printcheck", &json!({"handles": [large]})).unwrap();
    assert_eq!(findings(&r)[0].1, "no_units", "{r}");
    assert!(near(&r["size_mm"][0], 20.0), "{r}");
}

#[test]
fn the_printer_is_kept_and_bad_sizes_are_refused() {
    let mut s = session();
    let r = s.execute("printer", &json!({"name": "shop", "width": 220, "depth": 220, "height": 250, "nozzle": 0.4})).unwrap();
    assert_eq!(r["printer"]["height"], 250.0);
    for bad in [json!({"width": -1, "depth": 1, "height": 1}), json!({"width": "big"}), json!({"width": 1e300, "depth": 1, "height": 1})] {
        assert!(s.execute("printer", &bad).is_err(), "{bad}");
        assert!(s.execute("printcheck", &json!({"printer": bad})).is_err(), "{bad}");
    }
    assert_eq!(s.execute("printer", &json!({})).unwrap()["printer"]["width"], 220.0);
    let cube = cube(&mut s, [0.0; 3], 240.0);
    let r = s.execute("printcheck", &json!({})).unwrap();
    assert_eq!(findings(&r), vec![("warning".to_string(), "too_big".to_string(), vec![cube])], "{r}");
    assert!(findings(&s.execute("printcheck", &json!({"printer": null})).unwrap()).is_empty());
    assert!(s.execute("printer", &json!({"clear": true})).unwrap()["printer"].is_null());
}

#[test]
fn checking_changes_nothing() {
    let mut s = session();
    cube(&mut s, [0.0; 3], 20.0);
    let revision = s.state().unwrap().revision;
    s.execute("printcheck", &json!({})).unwrap();
    s.execute("printer", &json!({"width": 200, "depth": 200, "height": 200})).unwrap();
    assert_eq!(s.state().unwrap().revision, revision);
}

#[test]
fn a_broken_solid_blocks_printing_and_the_rest_is_still_checked() {
    use cadcraft_engine::doc::{EntityKind, Handle, Recipe};
    let mut s = session();
    let (good, broken) = (cube(&mut s, [0.0; 3], 20.0), cube(&mut s, [50.0, 0.0, 0.0], 20.0));
    let handle = Handle(u64::from_str_radix(&broken, 16).unwrap());
    // As a damaged file could leave it: a solid with no recipe that can be built.
    let space = cadcraft_engine::doc::Space::Model;
    let doc = std::sync::Arc::make_mut(&mut s.state_mut().unwrap().doc);
    let changed = doc.space_mut(&space).unwrap().modify(handle, |e| {
        if let EntityKind::Solid3d(solid) = &mut e.kind {
            solid.recipe = Recipe::new();
        }
    });
    assert!(changed);
    let r = s.execute("printcheck", &json!({})).unwrap();
    assert_eq!(r["blocks"], true, "{r}");
    assert_eq!(findings(&r), vec![("blocks".to_string(), "invalid_solid".to_string(), vec![broken])], "{r}");
    assert!(near(&r["size_mm"][0], 20.0), "{good}: {r}");
}
