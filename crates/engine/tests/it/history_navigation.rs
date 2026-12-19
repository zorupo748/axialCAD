//! Fase 4, tarea 1: interactive navigation of the operation history (`Session::goto_operation`)
//! over the real undo/redo stacks: going back and forward restores the geometry, the redo branch
//! survives navigation and is honestly discarded by a new operation, file-loaded operations (which
//! have no snapshot in the session) block navigation without panicking, navigation is isolated per
//! document, grip edits record structured `OpDetails`, and those details survive the DXF round-trip.

use cadcraft_engine::doc::{Common, Drawing, EntityKind, Handle, HistoryRecord, Line, OpDetails, Space};
use cadcraft_engine::geom::{Vec2, Vec3};
use cadcraft_engine::{Input, Session};
use serde_json::json;

fn handle(r: serde_json::Value) -> Handle {
    Handle::parse_hex(r.get("handle").unwrap_or(&r["handles"][0]).as_str().unwrap()).unwrap()
}

fn entity_count(s: &Session) -> usize {
    s.doc().unwrap().entity_count()
}

fn line_ends(s: &Session, h: Handle) -> (Vec3, Vec3) {
    let e = s.doc().unwrap().model.get(h).expect("the line exists");
    let EntityKind::Line(l) = &e.kind else { panic!("expected a line, got {:?}", e.kind.type_name()) };
    (l.a, l.b)
}

fn circle_geom(s: &Session, h: Handle) -> (Vec3, f64) {
    let e = s.doc().unwrap().model.get(h).expect("the circle exists");
    let EntityKind::Circle(c) = &e.kind else { panic!("expected a circle, got {:?}", e.kind.type_name()) };
    (c.center, c.radius)
}

/// The seq of the last entry recorded for `cmd`.
fn seq_of(s: &Session, cmd: &str) -> u64 {
    s.history().unwrap().entries().iter().rev().find(|e| e.cmd == cmd).unwrap_or_else(|| panic!("no entry for {cmd}")).seq
}

fn seqs(s: &Session) -> Vec<u64> {
    s.history().unwrap().entries().iter().map(|e| e.seq).collect()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * (1.0 + a.abs().max(b.abs()))
}

fn vec_near(a: Vec3, b: Vec3) -> bool {
    near(a.x, b.x) && near(a.y, b.y) && near(a.z, b.z)
}

/// A file-loaded history record, as an old file (or another program) would carry it.
fn file_record(seq: u64, cmd: &str, affected: Vec<Handle>) -> HistoryRecord {
    HistoryRecord { seq, cmd: cmd.into(), summary: cmd.into(), affected, undone: false, ui_only: false, failed: false, details: None }
}

/// Install the real file-format hooks, as the host app does, so save/open run in tests.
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

#[test]
fn goto_back_and_forward_restores_geometry() {
    let mut s = Session::new();
    let line = handle(s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap());
    let circle = handle(s.execute("circle", &json!({ "center": [5, 5], "radius": 3 })).unwrap());
    s.execute("move", &json!({ "handles": [line.hex()], "delta": [5, 5] })).unwrap();
    let move_seq = seq_of(&s, "move");
    assert!(vec_near(line_ends(&s, line).0, Vec3::new(5.0, 5.0, 0.0)));
    assert!(vec_near(line_ends(&s, line).1, Vec3::new(15.0, 5.0, 0.0)));

    // Back to the state just before the move: one real undo step.
    let steps = s.goto_operation(move_seq, true).unwrap();
    assert_eq!(steps, 1, "one undo step back over the move");
    assert!(vec_near(line_ends(&s, line).0, Vec3::new(0.0, 0.0, 0.0)), "the line is back where it was");
    assert!(vec_near(line_ends(&s, line).1, Vec3::new(10.0, 0.0, 0.0)));
    assert!(vec_near(circle_geom(&s, circle).0, Vec3::new(5.0, 5.0, 0.0)), "the circle was never touched");
    assert!(near(circle_geom(&s, circle).1, 3.0));
    {
        let h = s.history().unwrap();
        let e = h.entries().iter().find(|e| e.seq == move_seq).unwrap();
        assert!(e.undone, "the move entry is marked undone");
        assert!(h.entries().iter().filter(|e| e.seq < move_seq).all(|e| !e.undone), "earlier entries stay active");
        assert_eq!(h.redoable_count(), 1);
    }
    assert_eq!(s.redo_depth(), 1, "the undone move sits on the real redo stack");
    assert_eq!(s.undo_depth(), 2);

    // Forward to the state just after the move: one real redo step, geometry restored.
    let steps = s.goto_operation(move_seq, false).unwrap();
    assert_eq!(steps, 1, "one redo step forward over the move");
    assert!(vec_near(line_ends(&s, line).0, Vec3::new(5.0, 5.0, 0.0)));
    assert!(vec_near(line_ends(&s, line).1, Vec3::new(15.0, 5.0, 0.0)));
    assert_eq!(s.redo_depth(), 0);
    assert_eq!(s.undo_depth(), 3);
    assert!(!s.history().unwrap().entries().iter().find(|e| e.seq == move_seq).unwrap().undone);
}

#[test]
fn navigating_back_preserves_the_redo_branch() {
    let mut s = Session::new();
    handle(s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap());
    let circle = handle(s.execute("circle", &json!({ "center": [5, 5], "radius": 3 })).unwrap());
    handle(s.execute("line", &json!({ "points": [[0, 10], [10, 10]] })).unwrap());
    let circle_seq = seq_of(&s, "circle");
    assert_eq!(entity_count(&s), 3);

    // Back to just before the circle: two real undos, and the redo branch stays alive.
    let steps = s.goto_operation(circle_seq, true).unwrap();
    assert_eq!(steps, 2);
    assert_eq!(entity_count(&s), 1, "only the first line remains");
    assert_eq!(s.redo_depth(), 2, "both undone operations are redoable");
    assert_eq!(s.undo_depth(), 1);
    {
        let h = s.history().unwrap();
        assert_eq!(h.redoable_count(), 2);
        assert!(h.entries().iter().filter(|e| e.seq >= circle_seq).all(|e| e.undone));
        assert!(!h.entries().iter().find(|e| e.seq < circle_seq).unwrap().undone);
    }

    // The branch is real: plain redo walks it forward again, restoring the geometry.
    s.redo().unwrap().expect("the circle redos");
    assert_eq!(entity_count(&s), 2);
    assert_eq!(s.redo_depth(), 1);
    assert!(s.doc().unwrap().model.get(circle).is_some());
    s.redo().unwrap().expect("the second line redos");
    assert_eq!(entity_count(&s), 3);
    assert_eq!(s.redo_depth(), 0);
    assert!(s.history().unwrap().entries().iter().all(|e| !e.undone));
    assert!(vec_near(circle_geom(&s, circle).0, Vec3::new(5.0, 5.0, 0.0)));
}

#[test]
fn new_operation_from_an_earlier_point_discards_the_redo_branch() {
    let mut s = Session::new();
    handle(s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap());
    handle(s.execute("circle", &json!({ "center": [5, 5], "radius": 3 })).unwrap());
    handle(s.execute("line", &json!({ "points": [[0, 20], [10, 20]] })).unwrap());
    let abandoned_seq = s.history().unwrap().entries().last().unwrap().seq;

    // Navigate back one operation; the redo branch holds one step.
    let steps = s.goto_operation(abandoned_seq, true).unwrap();
    assert_eq!(steps, 1);
    assert_eq!(s.redo_depth(), 1);
    assert_eq!(entity_count(&s), 2);

    // A new operation from this earlier point discards the branch, and says so honestly.
    let new_line = handle(s.execute("line", &json!({ "points": [[20, 20], [30, 30]] })).unwrap());
    assert_eq!(s.redo_depth(), 0, "the redo stack was cleared by the new operation");
    assert!(
        s.log.iter().any(|l| l.contains("Redo branch discarded: 1 operation(s) can no longer be redone.")),
        "the command line warns about the lost branch: {:?}",
        s.log
    );
    {
        let h = s.history().unwrap();
        assert_eq!(seqs(&s), vec![1, 2, 4], "the abandoned entry is truncated and its seq is never reused");
        assert_eq!(h.redoable_count(), 0);
        let last = h.entries().last().unwrap();
        assert_eq!(last.cmd, "line");
        assert!(!last.undone);
        assert!(last.affected.contains(&new_line));
    }
    assert_eq!(entity_count(&s), 3, "the new line replaced the abandoned one");
    assert!(s.doc().unwrap().model.get(new_line).is_some());
}

#[test]
fn file_loaded_operations_block_navigation_honestly() {
    // A drawing that carries two file-loaded operations (seq 1 and 2) plus their geometry.
    let mut d = Drawing::new_metric();
    let file_line = d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::new(10.0, 0.0, 0.0) })).unwrap();
    d.history_log = vec![file_record(1, "line", vec![file_line]), file_record(2, "circle", vec![])];
    let mut s = Session::empty();
    s.open_drawing(d, "with-history.dxf", None);
    assert_eq!(s.state().unwrap().history_file_seq_max, 2);
    assert_eq!(s.undo_depth(), 0, "file-loaded operations have no snapshot in this session");
    assert_eq!(seqs(&s), vec![1, 2]);

    // Two session operations continue the persisted sequence.
    let l = handle(s.execute("line", &json!({ "points": [[0, 10], [10, 10]] })).unwrap());
    let c = handle(s.execute("circle", &json!({ "center": [20, 20], "radius": 2 })).unwrap());
    assert_eq!(seqs(&s), vec![1, 2, 3, 4]);
    assert_eq!(entity_count(&s), 3);

    // Navigation towards a state before the file block stops honestly at the file limit: the
    // session operations are undone, the file-loaded ones are never marked undone, no panic.
    let steps = s.goto_operation(2, true).unwrap();
    assert_eq!(steps, 2, "only the two session operations can be undone");
    assert_eq!(entity_count(&s), 1, "back at the file-loaded geometry");
    assert!(vec_near(line_ends(&s, file_line).0, Vec3::ZERO));
    assert!(vec_near(line_ends(&s, file_line).1, Vec3::new(10.0, 0.0, 0.0)));
    {
        let h = s.history().unwrap();
        assert!(h.entries().iter().filter(|e| e.seq <= 2).all(|e| !e.undone), "file entries stay active: {:?}", h.entries());
        assert!(h.entries().iter().filter(|e| e.seq > 2).all(|e| e.undone));
    }
    assert_eq!(s.redo_depth(), 2);

    // Targeting a state inside the file block is refused with zero steps, honestly.
    let steps = s.goto_operation(1, false).unwrap();
    assert_eq!(steps, 0, "no snapshot exists for file-loaded operations");
    assert_eq!(entity_count(&s), 1);
    assert!(s.history().unwrap().entries().iter().filter(|e| e.seq <= 2).all(|e| !e.undone));

    // The session operations after the file block can be redone again...
    let steps = s.goto_operation(4, false).unwrap();
    assert_eq!(steps, 2);
    assert_eq!(entity_count(&s), 3);
    assert_eq!(s.redo_depth(), 0);
    assert!(s.doc().unwrap().model.get(l).is_some());
    assert!(s.doc().unwrap().model.get(c).is_some());

    // ...and undone again down to the file limit (the state just after file op 2 = the opened file).
    let steps = s.goto_operation(2, false).unwrap();
    assert_eq!(steps, 2);
    assert_eq!(entity_count(&s), 1);
    assert!(s.history().unwrap().entries().iter().filter(|e| e.seq <= 2).all(|e| !e.undone));
}

#[test]
fn navigation_is_isolated_per_document() {
    let mut s = Session::new();
    let l1 = handle(s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap());
    // A second document with its own operation.
    s.execute("new", &json!({ "metric": true })).unwrap();
    assert_eq!(s.state().unwrap().title, "Drawing2");
    let c2 = handle(s.execute("circle", &json!({ "center": [5, 5], "radius": 3 })).unwrap());
    let circle_seq = seq_of(&s, "circle");

    // Navigate back in the active document (Drawing2).
    let steps = s.goto_operation(circle_seq, true).unwrap();
    assert_eq!(steps, 1);
    assert_eq!(entity_count(&s), 0);
    assert_eq!(s.redo_depth(), 1);

    // The other document is untouched: same geometry, same history, same stacks.
    s.execute("document.switch", &json!({ "index": 0 })).unwrap();
    assert_eq!(entity_count(&s), 1);
    assert!(vec_near(line_ends(&s, l1).1, Vec3::new(10.0, 0.0, 0.0)));
    assert_eq!(s.redo_depth(), 0);
    assert_eq!(s.undo_depth(), 1);
    {
        let h = s.history().unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h.entries()[0].cmd, "line");
        assert!(!h.entries()[0].undone);
    }

    // Drawing2 kept its own navigated state while it was in the background.
    s.execute("document.switch", &json!({ "index": 1 })).unwrap();
    assert_eq!(entity_count(&s), 0);
    assert_eq!(s.redo_depth(), 1);
    assert!(s.history().unwrap().entries().iter().find(|e| e.seq == circle_seq).unwrap().undone);

    // Redoing in Drawing2 does not leak into Drawing1 either.
    s.redo().unwrap().expect("the circle redos in Drawing2");
    assert_eq!(entity_count(&s), 1);
    assert!(s.doc().unwrap().model.get(c2).is_some());
    s.execute("document.switch", &json!({ "index": 0 })).unwrap();
    assert_eq!(entity_count(&s), 1);
    assert_eq!(s.history().unwrap().len(), 1);
    assert_eq!(s.redo_depth(), 0);
}

#[test]
fn grip_center_drag_records_move_details() {
    // (a) Dragging a circle by its center grip: the details are the real displacement.
    let mut s = Session::new();
    let h = handle(s.execute("circle", &json!({ "center": [5, 5], "radius": 3 })).unwrap());
    s.start_grip_edit(&[(h, 0)]).unwrap();
    s.input(Input::Point(Vec2::new(8.0, 7.0))).unwrap();
    assert!(s.running.is_none());
    let e = s.history().unwrap().entries().last().unwrap();
    match &e.details {
        Some(OpDetails::Move { vector, point_before, point_after }) => {
            assert!(vec_near(*vector, Vec3::new(3.0, 2.0, 0.0)), "vector: {vector:?}");
            assert!(vec_near(*point_before, Vec3::new(5.0, 5.0, 0.0)), "point_before: {point_before:?}");
            assert!(vec_near(*point_after, Vec3::new(8.0, 7.0, 0.0)), "point_after: {point_after:?}");
        }
        other => panic!("expected Move details, got {other:?}"),
    }
    assert!(vec_near(circle_geom(&s, h).0, Vec3::new(8.0, 7.0, 0.0)));
}

#[test]
fn grip_quadrant_drag_records_radius_details() {
    // (b) Dragging a quadrant grip: the details are the real before/after radius.
    let mut s = Session::new();
    let h = handle(s.execute("circle", &json!({ "center": [5, 5], "radius": 3 })).unwrap());
    s.start_grip_edit(&[(h, 1)]).unwrap();
    s.input(Input::Point(Vec2::new(10.0, 5.0))).unwrap();
    assert!(s.running.is_none());
    let e = s.history().unwrap().entries().last().unwrap();
    match &e.details {
        Some(OpDetails::Radius { handle, center, before, after }) => {
            assert_eq!(*handle, h);
            assert!(vec_near(*center, Vec3::new(5.0, 5.0, 0.0)), "center: {center:?}");
            assert!(near(*before, 3.0), "before: {before}");
            assert!(near(*after, 5.0), "after: {after}");
        }
        other => panic!("expected Radius details, got {other:?}"),
    }
    let (center, radius) = circle_geom(&s, h);
    assert!(vec_near(center, Vec3::new(5.0, 5.0, 0.0)), "the center did not move");
    assert!(near(radius, 5.0));
}

#[test]
fn grip_endpoint_drag_records_stretch_details() {
    // (c) Dragging a line endpoint off the line's direction: the details are the real point changes.
    let mut s = Session::new();
    let h = handle(s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap());
    s.start_grip_edit(&[(h, 0)]).unwrap();
    s.input(Input::Point(Vec2::new(-2.0, 3.0))).unwrap();
    assert!(s.running.is_none());
    let e = s.history().unwrap().entries().last().unwrap();
    match &e.details {
        Some(OpDetails::Stretch { points }) => {
            assert!(
                points.iter().any(|p| p.handle == h && vec_near(p.before, Vec3::ZERO) && vec_near(p.after, Vec3::new(-2.0, 3.0, 0.0))),
                "the dragged endpoint is recorded with its before/after: {points:?}"
            );
        }
        other => panic!("expected Stretch details, got {other:?}"),
    }
    let (a, b) = line_ends(&s, h);
    assert!(vec_near(a, Vec3::new(-2.0, 3.0, 0.0)));
    assert!(vec_near(b, Vec3::new(10.0, 0.0, 0.0)), "the far endpoint did not move");
}

#[test]
fn details_survive_dxf_roundtrip() {
    install_io();
    let mut s = Session::new();
    let line = handle(s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap());
    let circle = handle(s.execute("circle", &json!({ "center": [5, 5], "radius": 3 })).unwrap());
    // A grip edit whose details are a structured Move, next to the creation details.
    s.start_grip_edit(&[(circle, 0)]).unwrap();
    s.input(Input::Point(Vec2::new(8.0, 7.0))).unwrap();

    let expected: Vec<Option<OpDetails>> = s.history().unwrap().entries().iter().map(|e| e.details.clone()).collect();
    assert!(expected.iter().all(|d| d.is_some()), "the session captured details for every entry: {expected:?}");

    let path = std::env::temp_dir().join(format!("cadcraft-history-nav-{}.dxf", std::process::id()));
    let path = path.to_string_lossy().to_string();
    s.execute("saveas", &json!({ "path": path })).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_file(&path);

    // The file carries the details in the CADCRAFT_HISTORY XRECORD...
    let d = cadcraft_io::read(&bytes, "reopened.dxf").unwrap();
    let file_details: Vec<Option<OpDetails>> = d.history_log.iter().map(|r| r.details.clone()).collect();
    assert_eq!(file_details, expected, "every entry keeps its structured details through the DXF round-trip");

    // ...and opening it seeds the session history with the same details and geometry.
    let mut s2 = Session::empty();
    s2.open_drawing(d, "reopened", None);
    let reopened: Vec<Option<OpDetails>> = s2.history().unwrap().entries().iter().map(|e| e.details.clone()).collect();
    assert_eq!(reopened, expected);
    assert!(s2.doc().unwrap().model.get(line).is_some());
    assert!(vec_near(circle_geom(&s2, circle).0, Vec3::new(8.0, 7.0, 0.0)));
}

#[test]
fn history_without_details_loads_with_none() {
    install_io();
    // An old file: records carried no structured details back then; nothing may be invented.
    let mut d = Drawing::new_metric();
    let h = d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::X })).unwrap();
    d.history_log = vec![file_record(1, "line", vec![h]), file_record(2, "circle", vec![])];
    let bytes = cadcraft_io::write(&d, "old.dxf").unwrap();
    let d = cadcraft_io::read(&bytes, "old.dxf").unwrap();
    assert_eq!(d.history_log.len(), 2);
    assert!(d.history_log.iter().all(|r| r.details.is_none()), "the old records load without details");

    let mut s = Session::empty();
    s.open_drawing(d, "old", None);
    assert!(s.history().unwrap().entries().iter().all(|e| e.details.is_none()), "no details are invented on open");
    // New operations in this session do capture details, continuing the old sequence.
    s.execute("circle", &json!({ "center": [1, 1], "radius": 2 })).unwrap();
    let entries = s.history().unwrap().entries();
    assert_eq!(entries.last().unwrap().seq, 3);
    assert!(entries.last().unwrap().details.is_some());
    assert!(entries.iter().take(2).all(|e| e.details.is_none()));
}
