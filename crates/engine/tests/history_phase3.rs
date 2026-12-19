//! Phase 3: the operation history records real document operations, keeps undo/redo coherence,
//! never presents failed or cancelled operations as successful, stays independent per document,
//! and persists with the drawing (DXF and DWG) without inventing history for foreign files.

use cadcraft_engine::Session;
use cadcraft_engine::history::OperationHistory;
use serde_json::json;

/// Install the file-format hooks the host app installs, so save/open run in tests.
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

fn cmds(s: &Session) -> Vec<String> {
    s.history().map(|h| h.entries().iter().map(|e| e.cmd.clone()).collect()).unwrap_or_default()
}

#[test]
fn real_operations_are_recorded_with_affected_entities() {
    let mut s = Session::new();
    s.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).unwrap();
    s.execute("circle", &json!({ "center": [5.0, 5.0], "radius": 3.0 })).unwrap();
    s.execute("solid.box", &json!({ "size": [4.0, 4.0, 4.0] })).unwrap();
    let h = s.history().unwrap();
    assert_eq!(cmds(&s), vec!["line", "circle", "solid.box"]);
    assert!(h.entries().iter().all(|e| !e.affected.is_empty() && !e.undone && !e.failed && !e.is_ui_only));
    assert_eq!(h.entries().iter().map(|e| e.seq).collect::<Vec<_>>(), vec![1, 2, 3]);
    // Property changes (rename, visibility) are operations too.
    let line = s.doc().unwrap().model.iter().next().unwrap().handle;
    s.execute("properties.set", &json!({ "handles": [line.hex()], "name": "Eje", "visible": false })).unwrap();
    let h = s.history().unwrap();
    assert_eq!(h.entries().last().unwrap().cmd, "properties.set");
    assert!(h.entries().last().unwrap().affected.contains(&line));
}

#[test]
fn failed_and_cancelled_operations_are_never_recorded_as_successful() {
    let mut s = Session::new();
    s.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).unwrap();
    let circle = s.execute("circle", &json!({ "center": [0.0, 0.0], "radius": 1.0 })).unwrap()["handle"].as_str().unwrap().to_string();
    let before = s.history().unwrap().len();

    // Invalid parameters: the command errors before touching the drawing.
    assert!(s.execute("circle", &json!({ "center": [0.0, 0.0], "radius": -3.0 })).is_err());
    // Unknown command.
    assert!(s.execute("nosuchcommand", &json!({})).is_err());
    // Malformed params.
    assert!(s.execute("line", &json!({ "points": "not-an-array" })).is_err());
    // A transform whose result overflows is refused and the drawing restored.
    let huge = [1e308, 1e308];
    s.execute("move", &json!({ "handles": [circle], "delta": huge })).unwrap();
    let before_refused = s.history().unwrap().len();
    let err = s.execute("move", &json!({ "handles": [circle], "delta": huge })).expect_err("the second overflowing move must fail");
    assert!(err.to_string().contains("too large"), "{err}");

    let h = s.history().unwrap();
    assert_eq!(h.len(), before_refused, "a refused operation adds no history entry: {:?}", cmds(&s));
    assert_eq!(h.len(), before + 1, "only the successful far move was recorded");
    assert!(h.entries().iter().all(|e| !e.failed), "no entry may pose as a failed success");
    // The drawing kept exactly what the successful operations built.
    assert_eq!(s.doc().unwrap().model.iter().count(), 2);
}

#[test]
fn undo_redo_and_a_new_operation_after_undo_stay_coherent() {
    let mut s = Session::new();
    s.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).unwrap();
    s.execute("circle", &json!({ "center": [5.0, 5.0], "radius": 3.0 })).unwrap();
    s.execute("solid.box", &json!({ "size": [4.0, 4.0, 4.0] })).unwrap();

    s.undo().unwrap().unwrap();
    let h = s.history().unwrap();
    assert!(h.entries().last().unwrap().undone, "undo marks the entry undone");
    assert_eq!(h.redoable_count(), 1);

    s.redo().unwrap().unwrap();
    assert!(!s.history().unwrap().entries().last().unwrap().undone, "redo reactivates the entry");

    // A new operation after an undo truncates the redo branch instead of branching it.
    s.undo().unwrap().unwrap();
    s.execute("sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 2.0 })).unwrap();
    let h = s.history().unwrap();
    assert_eq!(cmds(&s), vec!["line", "circle", "sphere"]);
    assert_eq!(h.entries().iter().map(|e| e.seq).collect::<Vec<_>>(), vec![1, 2, 4], "sequence numbers stay stable and monotonic");
    assert_eq!(h.redoable_count(), 0, "the abandoned redo branch is gone");
    assert!(h.entries().iter().all(|e| !e.undone));

    // Multiple undos mark entries in order; redos restore them in order.
    s.undo().unwrap().unwrap();
    s.undo().unwrap().unwrap();
    let h = s.history().unwrap();
    assert_eq!(h.undoable_count(), 1);
    assert_eq!(h.redoable_count(), 2);
    s.redo().unwrap().unwrap();
    s.redo().unwrap().unwrap();
    assert_eq!(s.history().unwrap().undoable_count(), 3);
    assert_eq!(s.history().unwrap().redoable_count(), 0);
}

#[test]
fn two_documents_with_matching_handles_and_revisions_keep_independent_histories() {
    let mut s = Session::empty();
    for name in ["A", "B"] {
        let mut d = cadcraft_doc::Drawing::new_metric();
        d.add(
            &cadcraft_doc::Space::Model,
            cadcraft_doc::Common::default(),
            cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: cadcraft_geom::Vec3::ZERO, b: cadcraft_geom::Vec3::X }),
        )
        .unwrap();
        s.open_drawing(d, name, None);
    }
    // Both documents start with the same handle and the same revision.
    let ha = s.docs[0].doc.model.iter().next().unwrap().handle;
    let hb = s.docs[1].doc.model.iter().next().unwrap().handle;
    assert_eq!(ha, hb);
    assert_eq!(s.docs[0].revision, s.docs[1].revision);

    s.active = 0;
    s.execute("circle", &json!({ "center": [1.0, 1.0], "radius": 2.0 })).unwrap();
    s.active = 1;
    s.execute("solid.box", &json!({ "size": [3.0, 3.0, 3.0] })).unwrap();
    s.active = 0;
    s.execute("erase", &json!({ "handles": [ha.hex()] })).unwrap();

    let a: Vec<String> = s.docs[0].history.entries().iter().map(|e| e.cmd.clone()).collect();
    let b: Vec<String> = s.docs[1].history.entries().iter().map(|e| e.cmd.clone()).collect();
    assert_eq!(a, vec!["circle", "erase"], "document A has only its own operations");
    assert_eq!(b, vec!["solid.box"], "document B has only its own operations");
    // Undo in A does not touch B's log.
    s.undo().unwrap().unwrap();
    assert!(s.docs[0].history.entries().last().unwrap().undone);
    assert!(s.docs[1].history.entries().iter().all(|e| !e.undone));
}

#[test]
fn history_persists_across_save_and_reopen_dxf_and_dwg() {
    install_io();
    for ext in ["dxf", "dwg"] {
        let mut s = Session::new();
        s.execute("line", &json!({ "points": [[0.0, 0.0], [10.0, 0.0]] })).unwrap();
        s.execute("circle", &json!({ "center": [5.0, 5.0], "radius": 3.0 })).unwrap();
        let line = s.doc().unwrap().model.iter().next().unwrap().handle;
        s.execute("properties.set", &json!({ "handles": [line.hex()], "name": "Eje principal" })).unwrap();
        s.execute("solid.box", &json!({ "size": [4.0, 4.0, 4.0] })).unwrap();
        s.undo().unwrap().unwrap(); // one entry undone: the flag must survive the round-trip

        let path = std::env::temp_dir().join(format!("cadcraft-history-phase3-{}.{ext}", std::process::id()));
        let path = path.to_string_lossy().to_string();
        s.execute("saveas", &json!({ "path": path })).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        // The file carries the log...
        let d = cadcraft_io::read(&bytes, &format!("reopened.{ext}")).unwrap();
        assert_eq!(d.history_log.len(), 4, "{ext}: the saved file carries the four entries");
        assert!(d.history_log.iter().any(|e| e.undone), "{ext}: the undone flag survives");
        assert!(d.history_log.iter().any(|e| e.summary.contains("Eje") || e.cmd == "properties.set"));

        // ...and opening it seeds the session history, continuing the sequence numbers.
        let mut s2 = Session::empty();
        s2.open_drawing(d, "reopened", None);
        assert_eq!(cmds(&s2), vec!["line", "circle", "properties.set", "solid.box"], "{ext}");
        assert!(s2.history().unwrap().entries().iter().any(|e| e.undone), "{ext}: undone state restored");
        // Only the log is persisted, never geometry snapshots: the undone entry is shown as
        // undone, but there is nothing to redo into (documented limitation of this phase).
        assert!(s2.redo().unwrap().is_none(), "{ext}: no redo without persisted snapshots");
        // A new operation continues the persisted sequence and truncates the abandoned branch.
        s2.execute("sphere", &json!({ "center": [0.0, 0.0, 0.0], "radius": 1.0 })).unwrap();
        let seqs: Vec<u64> = s2.history().unwrap().entries().iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![1, 2, 3, 5], "{ext}: new operations continue the persisted sequence");
    }
}

#[test]
fn foreign_drawings_get_no_invented_history() {
    install_io();
    // A drawing built outside any session (as another program's file would be read): no log.
    let mut d = cadcraft_doc::Drawing::new_metric();
    d.add(
        &cadcraft_doc::Space::Model,
        cadcraft_doc::Common::default(),
        cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: cadcraft_geom::Vec3::ZERO, b: cadcraft_geom::Vec3::X }),
    )
    .unwrap();
    let bytes = cadcraft_io::write(&d, "foreign.dxf").unwrap();
    let d = cadcraft_io::read(&bytes, "foreign.dxf").unwrap();
    assert!(d.history_log.is_empty());
    let mut s = Session::empty();
    s.open_drawing(d, "foreign", None);
    assert!(s.history().unwrap().is_empty(), "no operations are invented for an imported drawing");
}

#[test]
fn records_round_trip_preserves_every_field() {
    let mut h = OperationHistory::new();
    h.push("line", "Line", vec![cadcraft_doc::Handle(0x100)], false, false, None);
    h.push("properties.set", "Properties", vec![cadcraft_doc::Handle(0x101)], false, true, None);
    h.push("ui.workspace", "Workspace", vec![], true, false, None);
    h.mark_last_undone();
    let records = h.records();
    let h2 = OperationHistory::from_records(&records);
    assert_eq!(h.entries(), h2.entries(), "every field survives the file representation");
    // Sequence numbers continue after the imported maximum.
    let seq = h2.clone().push("circle", "Circle", vec![], false, false, None);
    assert_eq!(seq, 4);
}
