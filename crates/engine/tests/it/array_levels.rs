//! Levels, level spacing and row elevation stack array items in Z, whether the array is
//! associative or made of separate copies, and EXPLODE keeps that height.

use cadcraft_engine::Session;
use cadcraft_engine::doc::EntityKind;
use serde_json::{Value, json};

/// A 10 × 10 × 5 box standing on z = 0.
fn prism(s: &mut Session) -> Value {
    s.execute("solid.box", &json!({"origin": [0, 0, 0], "size": [10, 10, 5]})).unwrap()["handle"].clone()
}

/// The bottom of every solid in model space, lowest first.
fn bottoms(s: &Session) -> Vec<f64> {
    let mut z: Vec<f64> =
        s.doc().unwrap().model.iter().filter_map(|e| if let EntityKind::Solid3d(so) = &e.kind { Some(so.bbox.min.z) } else { None }).collect();
    z.sort_by(f64::total_cmp);
    z
}

fn levels(count: u32, spacing: f64) -> Vec<f64> {
    (0..count).map(|i| f64::from(i) * spacing).collect()
}

fn close(got: &[f64], want: &[f64]) {
    assert_eq!(got.len(), want.len(), "{got:?}");
    assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6), "{got:?} != {want:?}");
}

#[test]
fn separate_rectangular_copies_stack_by_level() {
    let mut s = Session::new();
    let h = prism(&mut s);
    let r = s.execute("arrayrect", &json!({"handles": [h], "rows": 1, "cols": 1, "levels": 28, "levelSpacing": 20, "associative": false})).unwrap();
    assert_eq!(r["created"], 27);
    close(&bottoms(&s), &levels(28, 20.0));
}

#[test]
fn separate_polar_copies_stack_by_level() {
    let mut s = Session::new();
    let h = prism(&mut s);
    let r = s
        .execute("arraypolar", &json!({"handles": [h], "center": [100, 0], "count": 60, "levels": 5, "levelSpacing": 70, "associative": false}))
        .unwrap();
    assert_eq!(r["created"], 299);
    let want: Vec<f64> = levels(5, 70.0).into_iter().flat_map(|z| std::iter::repeat_n(z, 60)).collect();
    close(&bottoms(&s), &want);
}

#[test]
fn separate_copies_rise_with_each_row() {
    let mut s = Session::new();
    let h = prism(&mut s);
    s.execute("arrayrect", &json!({"handles": [h], "rows": 3, "cols": 1, "rowSpacing": 20, "rowElevation": 7, "associative": false})).unwrap();
    close(&bottoms(&s), &[0.0, 7.0, 14.0]);

    let mut s = Session::new();
    let h = prism(&mut s);
    s.execute(
        "arraypolar",
        &json!({"handles": [h], "center": [100, 0], "count": 1, "rows": 3, "rowSpacing": 20, "rowElevation": 7, "associative": false}),
    )
    .unwrap();
    close(&bottoms(&s), &[0.0, 7.0, 14.0]);
}

#[test]
fn an_exploded_associative_array_keeps_its_levels() {
    for (command, extra) in [("arrayrect", json!({"rows": 1, "cols": 1})), ("arraypolar", json!({"center": [100, 0], "count": 1}))] {
        let mut s = Session::new();
        let h = prism(&mut s);
        let mut p = json!({"handles": [h], "levels": 28, "levelSpacing": 20, "associative": true});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let r = s.execute(command, &p).unwrap();
        s.execute("explode", &json!({"handles": [r["handle"]]})).unwrap();
        close(&bottoms(&s), &levels(28, 20.0));
    }
}

/// Typed prompts take the levels too, with ASsociative = No.
#[test]
fn typed_levels_make_separate_copies_too() {
    let mut s = Session::new();
    s.execute("setvar", &json!({"name": "ARRAYASSOCIATIVITY", "value": 0})).unwrap();
    prism(&mut s);
    for t in ["arrayrect", "l", "", "cou", "1", "1", "l", "3", "7", "x"] {
        s.cmdline(t).unwrap();
    }
    assert!(s.current_prompt().is_none(), "{}", s.prompt_text());
    close(&bottoms(&s), &[0.0, 7.0, 14.0]);
}

/// An array moved up takes its height along when exploded.
#[test]
fn an_exploded_array_keeps_the_height_it_was_moved_to() {
    let mut s = Session::new();
    let h = prism(&mut s);
    let r = s.execute("arrayrect", &json!({"handles": [h], "rows": 1, "cols": 1, "levels": 2, "levelSpacing": 20})).unwrap();
    s.execute("move", &json!({"handles": [r["handle"]], "delta": [0, 0, 100]})).unwrap();
    s.execute("explode", &json!({"handles": [r["handle"]]})).unwrap();
    close(&bottoms(&s), &[100.0, 120.0]);
}

/// EXPLODE of an ordinary block reference keeps its height as well.
#[test]
fn an_exploded_block_keeps_its_height() {
    let mut s = Session::new();
    let h = prism(&mut s);
    s.execute("block", &json!({"name": "P", "base": [0, 0], "handles": [h]})).unwrap();
    let r = s.execute("insert", &json!({"name": "P", "at": [50, 0]})).unwrap();
    s.execute("move", &json!({"handles": [r["handle"]], "delta": [0, 0, 40]})).unwrap();
    s.execute("explode", &json!({"handles": [r["handle"]]})).unwrap();
    assert!(bottoms(&s).contains(&40.0), "{:?}", bottoms(&s));
}

/// A negative X scale mirrors in plan; it does not turn the block upside down.
#[test]
fn a_mirrored_insert_stays_upright() {
    let mut s = Session::new();
    let h = prism(&mut s);
    s.execute("block", &json!({"name": "P", "base": [0, 0], "handles": [h]})).unwrap();
    let r = s.execute("insert", &json!({"name": "P", "at": [50, 0], "scale": [-2, 2]})).unwrap();
    let d = s.doc().unwrap();
    let handle = cadcraft_engine::doc::Handle(u64::from_str_radix(r["handle"].as_str().unwrap(), 16).unwrap());
    let Some(EntityKind::Insert(i)) = d.entity(handle).map(|e| &e.kind) else { panic!("no insert") };
    assert_eq!((i.scale.x, i.scale.y, i.scale.z), (-2.0, 2.0, 2.0));
}
