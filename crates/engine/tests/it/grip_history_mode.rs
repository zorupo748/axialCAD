//! Grip editing records the operation actually executed: the interactive session runs as the
//! mode's own `grip.*` command, so the history log names Grip Move / Grip Stretch / … instead
//! of a generic "grip" (visual refinement of the operation-history chips).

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
fn grip_edit_records_the_mode_actually_executed() {
    let mut s = Session::new();
    let h = handle(s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap());

    // The session starts as the mode's own command, not a generic "grip".
    s.start_grip_edit(&[(h, 1)]).unwrap();
    assert_eq!(s.running.as_ref().map(|r| r.id.as_str()), Some("grip.stretch"));

    // Enter cycles STRETCH -> MOVE and the running id follows the mode.
    s.input(Input::Enter).unwrap();
    assert_eq!(s.running.as_ref().map(|r| r.id.as_str()), Some("grip.move"));

    // Finishing records the operation actually executed.
    s.input(Input::Point(Vec2::new(20.0, 5.0))).unwrap();
    assert!(s.running.is_none());
    assert_eq!(last_entry(&s), ("grip move".to_string(), "Grip Move".to_string()));
}

#[test]
fn grip_stretch_without_cycling_records_grip_stretch() {
    let mut s = Session::new();
    let h = handle(s.execute("line", &json!({ "points": [[0, 0], [10, 0]] })).unwrap());
    s.start_grip_edit(&[(h, 1)]).unwrap();
    s.input(Input::Point(Vec2::new(14.0, 0.0))).unwrap();
    assert!(s.running.is_none());
    assert_eq!(last_entry(&s), ("grip stretch".to_string(), "Grip Stretch".to_string()));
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
