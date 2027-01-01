//! A command left open in the window must not swallow what other callers do meanwhile.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cadcraft_engine::Session;
use serde_json::json;

fn count(s: &Session) -> usize {
    s.doc().unwrap().entity_count()
}

fn line(s: &mut Session, y: f64) {
    s.execute("line", &json!({"points": [[0, y], [10, y]]})).unwrap();
}

#[test]
fn one_undo_after_an_open_command_reverts_one_operation() {
    let mut s = Session::new();
    line(&mut s, 0.0);
    s.start("circle").unwrap();
    line(&mut s, 1.0);
    line(&mut s, 2.0);
    s.cancel();
    assert_eq!(count(&s), 3);
    let depth = s.undo_depth();
    assert_eq!(depth, 3, "cancelling a command that drew nothing must add no step");
    s.execute("undo", &json!({"count": 1})).unwrap();
    assert_eq!(count(&s), 2);
}

#[test]
fn a_command_that_finishes_after_outside_writes_undoes_only_its_own_work() {
    let mut s = Session::new();
    s.start("circle").unwrap();
    s.execute_external("line", &json!({"points": [[0, 1], [10, 1]]})).unwrap();
    s.cmdline("0,0").unwrap();
    s.cmdline("5").unwrap();
    assert_eq!(count(&s), 2, "the circle was drawn");
    s.execute("undo", &json!({"count": 1})).unwrap();
    assert_eq!(count(&s), 1, "only the circle goes");
    s.execute("undo", &json!({"count": 1})).unwrap();
    assert_eq!(count(&s), 0);
}

#[test]
fn outside_undo_under_an_open_command_is_not_undone_again_by_it() {
    let mut s = Session::new();
    line(&mut s, 0.0);
    line(&mut s, 1.0);
    s.start("circle").unwrap();
    s.execute_external("undo", &json!({"count": 1})).unwrap();
    s.cancel();
    assert_eq!((count(&s), s.undo_depth()), (1, 1));
}

#[test]
fn outside_writes_are_refused_while_a_command_has_unfinished_changes() {
    let mut s = Session::new();
    s.start("line").unwrap();
    s.cmdline("0,0").unwrap();
    s.cmdline("10,0").unwrap();
    assert_eq!(count(&s), 1);
    let refused = s.execute_external("line", &json!({"points": [[0, 5], [10, 5]]})).unwrap_err().to_string();
    assert!(refused.contains("LINE is active"), "{refused}");
    assert!(s.execute_external("undo", &json!({"count": 1})).is_err());
    assert_eq!(count(&s), 1, "nothing was changed");
    s.cancel();
    s.execute_external("line", &json!({"points": [[0, 5], [10, 5]]})).unwrap();
    assert_eq!((count(&s), s.undo_depth()), (2, 2));
}
