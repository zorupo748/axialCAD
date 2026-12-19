//! Grip editing records the operation actually executed, classified by the real geometric
//! action and the grip mode (Fase 4 semantics): a rigid translation records as a Move whatever
//! the mode was called (a circle dragged by its center grip, a line dragged by its middle
//! grip), a quadrant drag records as a radius change, and a vertex/endpoint drag under the
//! default stretch mode records as a Stretch.

use cadcraft_engine::Input;
use cadcraft_engine::Session;
use cadcraft_engine::doc::Handle;
use cadcraft_engine::geom::Vec2;
use serde_json::json;

fn handle(r: serde_json::Value) -> Handle {
    Handle::parse_hex(r.get("handle").unwrap_or(&r["handles"][0]).as_str().unwrap()).unwrap()
}

fn last_entry(s: &Session) -> (String, String) {
    let e = s.history().and_then(|h| h.entries().last()).expect("a recorded operation");
    (e.cmd.clone(), e.summary.clone())
}

#[test]
fn grip_move_mode_translating_a_line_records_a_move() {
    let mut s = Session::new();
    let h = handle(s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap());

    // The session starts as the mode's own command, not a generic "grip".
    s.start_grip_edit(&[(h, 1)]).unwrap();
    assert_eq!(s.running.as_ref().map(|r| r.id.as_str()), Some("grip.stretch"));

    // Enter cycles STRETCH -> MOVE and the running id follows the mode.
    s.input(Input::Enter).unwrap();
    assert_eq!(s.running.as_ref().map(|r| r.id.as_str()), Some("grip.move"));

    // Dragging the middle grip translates the whole line: the history records the displacement
    // actually executed, not the internal mode name.
    s.input(Input::Point(Vec2::new(20.0, 5.0))).unwrap();
    assert!(s.running.is_none());
    assert_eq!(last_entry(&s), ("move".to_string(), "Move".to_string()));
}

#[test]
fn stretch_mode_on_the_middle_grip_records_a_move() {
    // The middle grip of a line moves the whole line, even under the default stretch mode.
    let mut s = Session::new();
    let h = handle(s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap());
    s.start_grip_edit(&[(h, 1)]).unwrap();
    s.input(Input::Point(Vec2::new(14.0, 0.0))).unwrap();
    assert!(s.running.is_none());
    assert_eq!(last_entry(&s), ("move".to_string(), "Move".to_string()));
}

#[test]
fn stretch_mode_on_an_endpoint_records_a_stretch() {
    // Dragging an endpoint off the line's direction is a vertex modification.
    let mut s = Session::new();
    let h = handle(s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap());
    s.start_grip_edit(&[(h, 0)]).unwrap();
    s.input(Input::Point(Vec2::new(-2.0, 3.0))).unwrap();
    assert!(s.running.is_none());
    assert_eq!(last_entry(&s), ("grip.stretch".to_string(), "Stretch".to_string()));
}

#[test]
fn circle_center_grip_drag_records_a_move() {
    // The user's report: dragging a circle by its center grip is a displacement, not a stretch.
    let mut s = Session::new();
    let h = handle(s.execute("circle", &json!({ "center": [5, 5], "radius": 3 })).unwrap());
    s.start_grip_edit(&[(h, 0)]).unwrap();
    s.input(Input::Point(Vec2::new(8.0, 7.0))).unwrap();
    assert!(s.running.is_none());
    assert_eq!(last_entry(&s), ("move".to_string(), "Move".to_string()));
}

#[test]
fn circle_quadrant_grip_drag_records_a_radius_change() {
    // Dragging a quadrant grip changes the radius with the center unchanged.
    let mut s = Session::new();
    let h = handle(s.execute("circle", &json!({ "center": [5, 5], "radius": 3 })).unwrap());
    s.start_grip_edit(&[(h, 1)]).unwrap();
    s.input(Input::Point(Vec2::new(10.0, 5.0))).unwrap();
    assert!(s.running.is_none());
    assert_eq!(last_entry(&s), ("grip.radius".to_string(), "Change radius".to_string()));
}

#[test]
fn cycling_through_all_modes_records_the_final_one() {
    let mut s = Session::new();
    let h = handle(s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap());
    s.start_grip_edit(&[(h, 1)]).unwrap();
    // STRETCH -> MOVE -> ROTATE -> SCALE -> MIRROR.
    for expected in ["grip.move", "grip.rotate", "grip.scale", "grip.mirror"] {
        s.input(Input::Enter).unwrap();
        assert_eq!(s.running.as_ref().map(|r| r.id.as_str()), Some(expected));
    }
    s.input(Input::Cancel).unwrap();
    assert!(s.running.is_none());
}
