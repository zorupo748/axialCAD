//! Explicit object handles must exist, and non-associative arrays must identify their copies.

use std::sync::Arc;

use cadcraft_engine::Session;
use cadcraft_engine::doc::{Block, Entity, EntityKind, Handle};
use cadcraft_engine::geom::Vec3;
use serde_json::json;

fn circle(s: &mut Session) -> String {
    s.execute("circle", &json!({"center": [0, 0], "radius": 1})).unwrap()["handle"].as_str().unwrap().to_string()
}

fn model_handles(s: &Session) -> Vec<String> {
    s.doc().unwrap().model.iter().map(|e| e.handle.hex()).collect()
}

fn new_model_handles(s: &Session, before: &[String]) -> Vec<String> {
    model_handles(s).into_iter().filter(|h| !before.contains(h)).collect()
}

#[test]
fn missing_handles_are_named_and_change_nothing() {
    let mut s = Session::new();
    let h = circle(&mut s);
    let before = s.doc().unwrap().clone();
    let cases = [
        ("union", json!({"handles": [h.clone(), "FFFF"]})),
        ("intersect", json!({"handles": [h.clone(), "FFFF"]})),
        ("subtract", json!({"from": [h.clone()], "remove": ["FFFF"]})),
        ("erase", json!({"handles": [h.clone(), "FFFF"]})),
        ("arrayrect", json!({"handles": [h.clone(), "FFFF"], "rows": 2, "cols": 2, "associative": false})),
        ("arraypolar", json!({"handles": [h.clone(), "FFFF"], "center": [0, 0], "count": 3, "associative": false})),
        ("move", json!({"handles": [h.clone(), "FFFF"], "delta": [5, 5]})),
        ("move", json!({"handle": "FFFF", "delta": [5, 5]})),
    ];
    for (cmd, p) in cases {
        let err = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(err.contains("FFFF"), "{cmd} did not name the missing handle: {err}");
        assert_eq!(s.doc().unwrap(), &before, "{cmd} changed the drawing");
    }
}

#[test]
fn missing_handle_error_lists_ten_and_the_remainder() {
    let mut s = Session::new();
    circle(&mut s);
    let missing: Vec<String> = (0..12).map(|i| format!("F{i:03X}")).collect();
    let err = s.execute("erase", &json!({"handles": missing})).unwrap_err().to_string();
    for i in 0..10 {
        assert!(err.contains(&format!("F{i:03X}")), "missing F{i:03X} from: {err}");
    }
    assert!(err.contains("2 more"), "{err}");
    assert!(!err.contains("F00A") && !err.contains("F00B"), "{err}");
}

#[test]
fn subtract_names_missing_handles_from_both_operand_lists() {
    let mut s = Session::new();
    let h = circle(&mut s);
    let before = s.doc().unwrap().clone();
    let err = s.execute("subtract", &json!({"from": [h, "FFFE"], "remove": ["FFFF", "FFFD"]})).unwrap_err().to_string();
    for missing in ["FFFE", "FFFF", "FFFD"] {
        assert!(err.contains(missing), "{missing} missing from: {err}");
    }
    assert_eq!(s.doc().unwrap(), &before);
}

#[test]
fn selection_fallback_is_not_revalidated() {
    let mut s = Session::new();
    let h = circle(&mut s);
    s.set_selection(vec![Handle(0xFFFF)]);
    let before = s.doc().unwrap().clone();
    let r = s.execute("erase", &json!({})).unwrap();
    assert_eq!(r["erased"], 0);
    assert_eq!(s.doc().unwrap(), &before);

    s.set_selection(vec![Handle::parse_hex(&h).unwrap()]);
    let r = s.execute("erase", &json!({"handles": null})).unwrap();
    assert_eq!(r["erased"], 1);
}

#[test]
fn block_definition_handles_are_refused_and_paper_handles_are_not() {
    let mut s = Session::new();
    let h = circle(&mut s);
    let made = s.execute("block", &json!({"name": "B", "base": [0, 0], "handles": [h], "keep": "convert"})).unwrap();
    let insert = made["insert"].as_str().unwrap().to_string();
    let raw = s.doc().unwrap().block("B").unwrap().entities.iter().next().unwrap().handle;
    let err = s.execute("move", &json!({"handle": raw.hex(), "delta": [1, 1]})).unwrap_err().to_string();
    assert!(err.contains(&raw.hex()), "{err}");

    // A block reference and an object in another layout remain valid targets.
    let r = s.execute("move", &json!({"handle": insert, "delta": [1, 1]})).unwrap();
    assert_eq!(r["moved"], 1);
    s.execute("layout.set", &json!({"name": "Layout1"})).unwrap();
    let paper = s.execute("line", &json!({"points": [[0, 0], [1, 1]]})).unwrap()["handles"][0].clone();
    s.execute("layout.set", &json!({"name": "Model"})).unwrap();
    let r = s.execute("move", &json!({"handle": paper, "delta": [1, 1]})).unwrap();
    assert_eq!(r["moved"], 1);
}

#[test]
fn small_non_associative_arrays_return_exactly_the_new_handles() {
    for (cmd, extra) in
        [("arrayrect", json!({"rows": 2, "cols": 3, "rowSpacing": 4, "colSpacing": 2})), ("arraypolar", json!({"center": [10, 0], "count": 4}))]
    {
        let mut s = Session::new();
        let source = circle(&mut s);
        let before = model_handles(&s);
        let mut p = json!({"handles": [source], "associative": false});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let r = s.execute(cmd, &p).unwrap();
        let created = r["created"].as_u64().unwrap() as usize;
        let listed: Vec<String> = r["handles"].as_array().unwrap().iter().map(|h| h.as_str().unwrap().to_string()).collect();
        assert_eq!(listed.len(), created, "{cmd}: {r}");
        assert_eq!(listed, new_model_handles(&s, &before), "{cmd}: {r}");
        assert!(r.get("handleRange").is_none(), "{cmd}: {r}");
        assert!(r.get("truncated").is_none(), "{cmd}: {r}");
    }
}

#[test]
fn large_consecutive_array_returns_a_handle_range() {
    let mut s = Session::new();
    let source = circle(&mut s);
    let before = model_handles(&s);
    let r = s.execute("arrayrect", &json!({"handles": [source], "rows": 1, "cols": 202, "associative": false})).unwrap();
    assert_eq!(r["created"], 201);
    assert!(r.get("handles").is_none(), "{r}");
    assert!(r.get("truncated").is_none(), "{r}");
    let range = r["handleRange"].as_object().unwrap();
    let first = Handle::parse_hex(range["first"].as_str().unwrap()).unwrap();
    let last = Handle::parse_hex(range["last"].as_str().unwrap()).unwrap();
    let created = new_model_handles(&s, &before);
    assert_eq!(created.len(), 201);
    assert_eq!(first, Handle::parse_hex(created.first().unwrap()).unwrap());
    assert_eq!(last, Handle::parse_hex(created.last().unwrap()).unwrap());
    let numeric: Vec<u64> = created.iter().map(|h| Handle::parse_hex(h).unwrap().0).collect();
    assert!(numeric.windows(2).all(|w| w[0].checked_add(1) == Some(w[1])));
}

fn add_handle_gaps(s: &mut Session) {
    let d = s.doc_mut().unwrap();
    let seed = d.handseed;
    let mut b = Block::new("Handle gaps");
    for offset in [0u64, 2, 4] {
        b.entities.push(Entity::new(
            Handle(seed.saturating_add(offset)),
            EntityKind::Circle(cadcraft_engine::doc::Circle { center: Vec3::ZERO, radius: 1.0 }),
        ));
    }
    d.blocks.insert("Handle gaps".into(), Arc::new(b));
}

#[test]
fn large_non_consecutive_array_returns_200_handles_and_truncated() {
    let mut s = Session::new();
    let source = circle(&mut s);
    add_handle_gaps(&mut s);
    let before = model_handles(&s);
    let r = s.execute("arraypolar", &json!({"handles": [source], "center": [0, 0], "count": 202, "associative": false})).unwrap();
    assert_eq!(r["created"], 201);
    assert!(r.get("handleRange").is_none(), "{r}");
    assert_eq!(r["truncated"], true, "{r}");
    let listed: Vec<String> = r["handles"].as_array().unwrap().iter().map(|h| h.as_str().unwrap().to_string()).collect();
    assert_eq!(listed.len(), 200, "{r}");
    let created = new_model_handles(&s, &before);
    assert_eq!(created.len(), 201);
    assert_eq!(listed, created.iter().take(200).cloned().collect::<Vec<_>>());
    let numeric: Vec<u64> = created.iter().map(|h| Handle::parse_hex(h).unwrap().0).collect();
    assert!(numeric.windows(2).any(|w| w[0].checked_add(1) != Some(w[1])), "fixture did not create gaps");
}
