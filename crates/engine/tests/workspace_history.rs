use cadcraft_engine::history::OperationHistory;
use cadcraft_engine::Session;
use serde_json::json;

#[test]
fn twelve_step_simplicity_workflow() {
    let mut s = Session::new();
    assert!(s.history().is_some_and(|h| h.is_empty()));

    // 1-2: Empty drawing -> Line
    s.execute("line", &json!({"points": [[0.0, 0.0], [10.0, 0.0]]})).unwrap();

    // 3: Circle
    s.execute("circle", &json!({"center": [5.0, 5.0], "radius": 3.0})).unwrap();

    // 4: Sphere
    s.execute("sphere", &json!({"center": [0.0, 0.0, 0.0], "radius": 4.0})).unwrap();

    // 5: Second solid (sphere at offset)
    s.execute("sphere", &json!({"center": [12.0, 2.0, 2.0], "radius": 2.0})).unwrap();

    // 6: Profile (rectangle)
    s.execute("rectang", &json!({"p1": [20.0, 0.0], "p2": [24.0, 4.0]})).unwrap();
    let profile_handle = s.doc().unwrap().model.iter().last().unwrap().handle.0;

    // 7: Extrude profile
    s.execute("extrude", &json!({"handles": [profile_handle], "height": 5.0})).unwrap();

    // 8: Boolean union on two solids (sphere + box)
    let solid_handles: Vec<u64> = s
        .doc()
        .unwrap()
        .model
        .iter()
        .filter(|e| matches!(e.kind, cadcraft_doc::EntityKind::Solid3d(_)))
        .take(2)
        .map(|e| e.handle.0)
        .collect();
    assert_eq!(solid_handles.len(), 2);
    s.execute("union", &json!({"handles": solid_handles})).unwrap();

    // 9: Draw again
    s.execute("line", &json!({"points": [[0.0, 10.0], [10.0, 10.0]]})).unwrap();

    let h = s.history().unwrap();
    assert_eq!(h.len(), 8);
    assert_eq!(h.undoable_count(), 8);
    assert_eq!(h.redoable_count(), 0);
    assert!(h.entries().iter().all(|e| !e.undone && !e.is_ui_only));
    assert!(h.entries().iter().all(|e| !e.affected.is_empty()));

    // 10: Undo
    s.undo().unwrap().unwrap();
    let h = s.history().unwrap();
    assert_eq!(h.undoable_count(), 7);
    assert_eq!(h.redoable_count(), 1);
    assert!(h.entries().last().unwrap().undone);

    // 11: Redo
    s.redo().unwrap().unwrap();
    let h = s.history().unwrap();
    assert_eq!(h.undoable_count(), 8);
    assert_eq!(h.redoable_count(), 0);
    assert!(!h.entries().last().unwrap().undone);

    // 12: Inspect history sequence numbers
    let seqs: Vec<u64> = h.entries().iter().map(|e| e.seq).collect();
    assert_eq!(seqs, vec![1, 2, 3, 4, 5, 6, 7, 8]);
}

#[test]
fn workspace_switch_and_undo_redo_preserve_shared_state() {
    let mut s = Session::new();

    // Create geometry
    s.execute("line", &json!({"points": [[0.0, 0.0], [5.0, 0.0]]})).unwrap();
    let line_handle = s.doc().unwrap().model.iter().next().unwrap().handle;

    // Create a layer
    s.doc_mut().unwrap().layers.push(cadcraft_doc::Layer::new("Walls"));
    assert!(s.doc().unwrap().layers.iter().any(|l| l.name == "Walls"));

    // Set a non-world UCS
    let custom_ucs = cadcraft_geom::UcsFrame::from_3_points(
        cadcraft_geom::Vec3::new(10.0, 0.0, 0.0),
        cadcraft_geom::Vec3::new(11.0, 0.0, 0.0),
        cadcraft_geom::Vec3::new(10.0, 1.0, 0.0),
    )
    .unwrap();
    s.state_mut().unwrap().ucs = custom_ucs;

    // Select the line
    s.state_mut().unwrap().selection = vec![line_handle];

    // Switch workspace (UI-only marker)
    s.record_ui_marker("workspace.switch", "Switch workspace to 3D Modeling");
    s.execute("circle", &json!({"center": [2.0, 2.0], "radius": 1.0})).unwrap();
    s.record_ui_marker("workspace.switch", "Switch workspace to Drafting & Annotation");

    // Undo the circle; workspace markers, layer, UCS, and line remain intact
    s.undo().unwrap().unwrap();

    let st = s.state().unwrap();
    assert!(st.doc.model.get(line_handle).is_some());
    assert!(st.doc.layers.iter().any(|l| l.name == "Walls"));
    assert_eq!(st.ucs, custom_ucs);
    assert_eq!(st.history.entries().iter().filter(|e| e.is_ui_only).count(), 2);
    assert_eq!(st.history.redoable_count(), 1);

    // Redo restores the circle
    s.redo().unwrap().unwrap();
    assert_eq!(s.history().unwrap().redoable_count(), 0);
}

#[test]
fn thousands_of_entries_o1_append_and_filter() {
    let mut h = OperationHistory::new();
    for i in 0..5000 {
        h.push("line", format!("Line {i}"), Vec::new(), false);
    }
    assert_eq!(h.len(), 5000);
    assert_eq!(h.entries().len(), 5000);
    assert_eq!(h.active_entries().count(), 5000);

    h.mark_last_undone();
    assert_eq!(h.undoable_count(), 4999);
    assert_eq!(h.redoable_count(), 1);

    // New edit truncates the undone tail
    h.push("circle", "Circle", Vec::new(), false);
    assert_eq!(h.len(), 5000);
    assert_eq!(h.redoable_count(), 0);
}
