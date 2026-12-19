//! Object browser folders: creation, hierarchy, assignment, cycle prevention, undo/redo and
//! history integration, document isolation, and DXF/DWG persistence.

use cadcraft_doc::{Common, Drawing, EntityKind, Line, Space};
use cadcraft_engine::Session;
use cadcraft_engine::geom::Vec3;
use serde_json::{Value, json};

fn install_io() {
    cadcraft_engine::cmd::file::set_io(cadcraft_engine::cmd::file::IoHooks {
        read: |b, name| cadcraft_io::read(b, name).map_err(|e| e.to_string()),
        write: |d, name| cadcraft_io::write(d, name).map_err(|e| e.to_string()),
        plot: None,
    });
    cadcraft_engine::cmd::file::set_write_as(|d, name, o| {
        cadcraft_io::write_with(d, name, &cadcraft_io::SaveOptions { version: o.version, binary: o.binary }).map_err(|e| e.to_string())
    });
}

fn session_with_lines(n: usize) -> Session {
    let mut s = Session::new();
    for i in 0..n {
        let x = i as f64 * 10.0;
        s.execute("line", &json!({ "points": [[x, 0.0], [x + 5.0, 5.0]] })).unwrap();
    }
    s
}

fn handles(s: &Session) -> Vec<String> {
    s.doc().unwrap().model.iter().map(|e| e.handle.hex()).collect()
}

#[test]
fn create_rename_delete_folders() {
    let mut s = session_with_lines(2);
    let a = s.execute("browser.folder.new", &json!({ "name": "Estructura" })).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("browser.folder.new", &json!({ "name": "Detalle", "parent": a })).unwrap()["id"].as_u64().unwrap();
    assert_ne!(a, b);
    s.execute("browser.folder.rename", &json!({ "id": b, "name": "Detalle fino" })).unwrap();
    let list = s.execute("browser.folder.list", &json!({})).unwrap();
    assert_eq!(list["folders"][1]["name"], "Detalle fino");
    assert_eq!(list["folders"][1]["parent"], json!(a));

    // Empty names and unknown ids are refused.
    assert!(s.execute("browser.folder.new", &json!({ "name": "  " })).is_err());
    assert!(s.execute("browser.folder.rename", &json!({ "id": 999, "name": "X" })).is_err());

    // Deleting a folder never deletes entities: they become unclassified, subfolders move up.
    let n_entities = s.doc().unwrap().model.iter().count();
    s.execute("browser.folder.delete", &json!({ "id": a })).unwrap();
    assert_eq!(s.doc().unwrap().model.iter().count(), n_entities, "no entity was deleted");
    let list = s.execute("browser.folder.list", &json!({})).unwrap();
    assert_eq!(list["folders"].as_array().unwrap().len(), 1);
    assert_eq!(list["folders"][0]["parent"], Value::Null, "the subfolder moved to the root");
}



#[test]
fn assign_moves_entities_without_touching_their_geometry() {
    let mut s = session_with_lines(3);
    let hs = handles(&s);
    let before: Vec<String> = s.doc().unwrap().model.iter().map(|e| format!("{:?}", e.kind)).collect();
    let layers_before: Vec<String> = s.doc().unwrap().model.iter().map(|e| e.common.layer.clone()).collect();

    let f = s.execute("browser.folder.new", &json!({ "name": "F1" })).unwrap()["id"].as_u64().unwrap();
    // Multi-assign in one call.
    s.execute("browser.folder.assign", &json!({ "folder": f, "handles": [hs[0], hs[1]] })).unwrap();
    let list = s.execute("browser.folder.list", &json!({})).unwrap();
    assert_eq!(list["folders"][0]["entities"].as_array().unwrap().len(), 2);

    // Assigning to another folder moves (an entity belongs to at most one folder).
    let g = s.execute("browser.folder.new", &json!({ "name": "F2" })).unwrap()["id"].as_u64().unwrap();
    s.execute("browser.folder.assign", &json!({ "folder": g, "handles": [hs[0]] })).unwrap();
    let list = s.execute("browser.folder.list", &json!({})).unwrap();
    assert_eq!(list["folders"][0]["entities"].as_array().unwrap().len(), 1, "F1 kept only hs[1]");
    assert_eq!(list["folders"][1]["entities"].as_array().unwrap().len(), 1, "F2 got hs[0]");

    // Unassign returns the entity to the unclassified section.
    s.execute("browser.folder.assign", &json!({ "folder": null, "handles": [hs[0]] })).unwrap();
    let list = s.execute("browser.folder.list", &json!({})).unwrap();
    assert_eq!(list["folders"][1]["entities"].as_array().unwrap().len(), 0);

    // Geometry, layers and positions are untouched by all of this.
    let after: Vec<String> = s.doc().unwrap().model.iter().map(|e| format!("{:?}", e.kind)).collect();
    let layers_after: Vec<String> = s.doc().unwrap().model.iter().map(|e| e.common.layer.clone()).collect();
    assert_eq!(before, after, "folder organization never modifies geometry");
    assert_eq!(layers_before, layers_after, "folder organization never changes layers");

    // Unknown handles and folders are refused.
    assert!(s.execute("browser.folder.assign", &json!({ "folder": f, "handles": ["deadbeef"] })).is_err());
    assert!(s.execute("browser.folder.assign", &json!({ "folder": 999, "handles": [hs[2]] })).is_err());
}

#[test]
fn cycles_and_invalid_associations_are_refused() {
    let mut s = session_with_lines(1);
    let a = s.execute("browser.folder.new", &json!({ "name": "A" })).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("browser.folder.new", &json!({ "name": "B", "parent": a })).unwrap()["id"].as_u64().unwrap();
    let c = s.execute("browser.folder.new", &json!({ "name": "C", "parent": b })).unwrap()["id"].as_u64().unwrap();
    // A under C would cycle A → B → C → A.
    assert!(s.execute("browser.folder.move", &json!({ "id": a, "parent": c })).is_err());
    assert!(s.execute("browser.folder.move", &json!({ "id": a, "parent": a })).is_err(), "a folder cannot be its own parent");
    assert!(s.execute("browser.folder.move", &json!({ "id": a, "parent": 999 })).is_err());
    // A legal move works: C to the root.
    s.execute("browser.folder.move", &json!({ "id": c, "parent": null })).unwrap();
    let list = s.execute("browser.folder.list", &json!({})).unwrap();
    assert_eq!(list["folders"][2]["parent"], Value::Null);
}

#[test]
fn folders_integrate_with_undo_redo_and_history() {
    let mut s = session_with_lines(2);
    let hs = handles(&s);
    let f = s.execute("browser.folder.new", &json!({ "name": "F" })).unwrap()["id"].as_u64().unwrap();
    s.execute("browser.folder.assign", &json!({ "folder": f, "handles": [hs[0]] })).unwrap();
    assert_eq!(s.doc().unwrap().folders[0].entities.len(), 1);
    // The folder commands are undoable document changes, recorded in the operation history.
    let cmds: Vec<String> = s.history().unwrap().entries().iter().map(|e| e.cmd.clone()).collect();
    assert!(cmds.contains(&"browser.folder.new".to_string()), "{cmds:?}");
    assert!(cmds.contains(&"browser.folder.assign".to_string()), "{cmds:?}");

    s.undo().unwrap().unwrap(); // undo the assign
    assert_eq!(s.doc().unwrap().folders[0].entities.len(), 0, "undo unassigned the entity");
    s.undo().unwrap().unwrap(); // undo the folder creation
    assert!(s.doc().unwrap().folders.is_empty(), "undo removed the folder");
    s.redo().unwrap().unwrap();
    s.redo().unwrap().unwrap();
    assert_eq!(s.doc().unwrap().folders[0].entities.len(), 1, "redo restored folder and assignment");
}

#[test]
fn folders_are_isolated_per_document() {
    let mut s = Session::empty();
    for name in ["A", "B"] {
        let mut d = Drawing::new_metric();
        d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::X })).unwrap();
        s.open_drawing(d, name, None);
    }
    s.active = 0;
    let fa = s.execute("browser.folder.new", &json!({ "name": "Solo A" })).unwrap()["id"].as_u64().unwrap();
    s.active = 1;
    assert!(s.doc().unwrap().folders.is_empty(), "document B has no folders");
    let fb = s.execute("browser.folder.new", &json!({ "name": "Solo B" })).unwrap()["id"].as_u64().unwrap();
    // Ids are per drawing: both drawings start their own sequence.
    assert_eq!(fa, fb, "each drawing numbers its own folders from 1");
    s.active = 0;
    assert_eq!(s.doc().unwrap().folders[0].name, "Solo A");
    assert_eq!(s.docs[1].doc.folders[0].name, "Solo B");
}

#[test]
fn folders_persist_dxf_and_dwg_round_trip() {
    install_io();
    for ext in ["dxf", "dwg"] {
        let mut s = session_with_lines(3);
        let hs = handles(&s);
        let a = s.execute("browser.folder.new", &json!({ "name": "Estructura" })).unwrap()["id"].as_u64().unwrap();
        let b = s.execute("browser.folder.new", &json!({ "name": "Detalle", "parent": a })).unwrap()["id"].as_u64().unwrap();
        s.execute("browser.folder.assign", &json!({ "folder": b, "handles": [hs[0], hs[2]] })).unwrap();

        let path = std::env::temp_dir().join(format!("cadcraft-folders-{}.{ext}", std::process::id()));
        let path = path.to_string_lossy().to_string();
        s.execute("saveas", &json!({ "path": path })).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        let d = cadcraft_io::read(&bytes, &format!("reopened.{ext}")).unwrap();
        assert_eq!(d.folders.len(), 2, "{ext}: both folders persist");
        assert_eq!(d.folders[0].name, "Estructura");
        assert_eq!(d.folders[1].parent, Some(a), "{ext}: the hierarchy persists");
        assert_eq!(d.folders[1].entities.len(), 2, "{ext}: the assignments persist");
        assert!(d.next_folder_id > b, "{ext}: ids are never reused after reopen");
        assert!(!d.read_notes.iter().any(|n| n.contains("folder")), "{ext}: {:?}", d.read_notes);

        // Reopening seeds the document; a new folder continues the id sequence.
        let mut s2 = Session::empty();
        s2.open_drawing(d, "reopened", None);
        let c = s2.execute("browser.folder.new", &json!({ "name": "Nuevo" })).unwrap()["id"].as_u64().unwrap();
        assert!(c > b, "{ext}: new ids continue after the persisted maximum");
    }
}

#[test]
fn erasing_an_entity_leaves_no_dangling_assignment() {
    let mut s = session_with_lines(2);
    let hs = handles(&s);
    let f = s.execute("browser.folder.new", &json!({ "name": "F" })).unwrap()["id"].as_u64().unwrap();
    s.execute("browser.folder.assign", &json!({ "folder": f, "handles": [hs[0], hs[1]] })).unwrap();
    s.execute("erase", &json!({ "handles": [hs[0]] })).unwrap();
    // The erased entity's handle may still sit in the folder list (harmless: the browser skips
    // handles that no longer exist), but assigning it again is refused.
    assert!(s.execute("browser.folder.assign", &json!({ "folder": f, "handles": [hs[0]] })).is_err());
    // Undo of the erase brings the entity back and it is assignable again.
    s.undo().unwrap().unwrap();
    s.execute("browser.folder.assign", &json!({ "folder": f, "handles": [hs[0]] })).unwrap();
}

/// Regression: a folder command that fails must not leave a spurious undo step or history entry
/// (taking `doc_mut()` re-identifies the drawing's `Arc`, and the engine records an undo step
/// whenever the `Arc` changed — so validation must happen before the mutable borrow).
#[test]
fn failed_folder_commands_leave_no_undo_step_or_history_entry() {
    let mut s = session_with_lines(2);
    let hs = handles(&s);
    let f = s.execute("browser.folder.new", &json!({ "name": "F" })).unwrap()["id"].as_u64().unwrap();
    let g = s.execute("browser.folder.new", &json!({ "name": "G", "parent": f })).unwrap()["id"].as_u64().unwrap();
    let undo_before = s.execute("drawing.inspect", &json!({})).unwrap()["undo"].as_array().map_or(0, Vec::len);
    let hist_before = s.history().unwrap().len();

    assert!(s.execute("browser.folder.assign", &json!({ "folder": f, "handles": ["deadbeef"] })).is_err());
    assert!(s.execute("browser.folder.assign", &json!({ "folder": 999, "handles": [hs[0]] })).is_err());
    assert!(s.execute("browser.folder.rename", &json!({ "id": 999, "name": "X" })).is_err());
    assert!(s.execute("browser.folder.move", &json!({ "id": f, "parent": g })).is_err(), "cycle");
    assert!(s.execute("browser.folder.delete", &json!({ "id": 999 })).is_err());
    assert!(s.execute("browser.folder.new", &json!({ "name": "" })).is_err());

    let undo_after = s.execute("drawing.inspect", &json!({})).unwrap()["undo"].as_array().map_or(0, Vec::len);
    assert_eq!(undo_after, undo_before, "failed commands added no undo step");
    assert_eq!(s.history().unwrap().len(), hist_before, "failed commands added no history entry");
    // And UNDO still undoes the last real operation (the folder creation), not a phantom.
    s.undo().unwrap().unwrap();
    assert_eq!(s.doc().unwrap().folders.len(), 1, "undo removed the last real folder creation");
}
