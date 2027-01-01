//! Repeatable timings of large solid booleans (the P0 stress case).
//!
//! `cargo test --release -p cadcraft-engine --test boolean_bench -- --ignored --nocapture`
//! `AXIALCAD_BENCH_HOLES=72,200,500` and `AXIALCAD_BENCH_OTHERS=0,7400` choose the cases.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cadcraft_engine::Session;
use serde_json::{Value, json};
use std::time::Instant;

fn list(var: &str, default: &str) -> Vec<usize> {
    std::env::var(var).unwrap_or_else(|_| default.into()).split(',').filter_map(|v| v.trim().parse().ok()).collect()
}

/// A 800 × 800 × 20 plate, `holes` through cylinders on a grid, and `others` unrelated solids.
fn drawing(holes: usize, others: usize) -> (Session, String, Vec<Value>) {
    let mut s = Session::new();
    if others > 0 {
        let seed = s.execute("solid.box", &json!({"origin": [2000, 0, 0], "size": [5, 5, 5]})).unwrap();
        let rows = others.div_ceil(100);
        let made = s
            .execute(
                "arrayrect",
                &json!({"handles": [seed["handle"]], "rows": rows, "cols": 100, "rowSpacing": 10, "colSpacing": 10, "associative": false}),
            )
            .unwrap();
        println!("filler: {made}");
    }
    let plate = s.execute("solid.box", &json!({"origin": [0, 0, 0], "size": [800, 800, 20]})).unwrap()["handle"].as_str().unwrap().to_string();
    let columns = 20;
    let rows = holes.div_ceil(columns).max(1);
    let (dx, dy) = (40.0, (800.0 / rows as f64).min(80.0));
    let radius = (dy * 0.4).min(12.0);
    let tools = (0..holes)
        .map(|i| {
            let center = [20.0 + dx * (i % columns) as f64, dy / 2.0 + dy * (i / columns) as f64, -10.0];
            s.execute("solid.cylinder", &json!({"center": center, "radius": radius, "height": 40, "axis": [0, 0, 1]})).unwrap()["handle"].clone()
        })
        .collect();
    (s, plate, tools)
}

#[test]
#[ignore = "benchmark: run in release with --ignored --nocapture"]
fn large_subtract() {
    for others in list("AXIALCAD_BENCH_OTHERS", "0,7400") {
        for holes in list("AXIALCAD_BENCH_HOLES", "72,200") {
            let (mut s, plate, tools) = drawing(holes, others);
            let total = s.doc().unwrap().entity_count();
            let start = Instant::now();
            let result = s.execute("subtract", &json!({"from": [plate], "remove": tools}));
            let took = start.elapsed().as_secs_f64();
            match result {
                Ok(r) => {
                    let v = s.execute("query.metrics", &json!({"handle": r["handle"]})).unwrap()["volume"].as_f64().unwrap();
                    println!("holes={holes} others={others} entities={total} subtract={took:.2}s volume={v:.2}");
                }
                Err(e) => println!("holes={holes} others={others} subtract failed after {took:.2}s: {e}"),
            }
        }
    }
}

fn volume(s: &mut Session, handle: &Value) -> f64 {
    s.execute("query.metrics", &json!({"handle": handle})).unwrap()["volume"].as_f64().unwrap()
}

/// All tools go into one operation; the result is that of taking them one by one.
#[test]
fn many_tools_in_one_operation_give_the_expected_volume() {
    let (mut s, plate, tools) = drawing(12, 0);
    let result = s.execute("subtract", &json!({"from": [plate], "remove": tools})).unwrap();
    // 12 holes in one row of the grid: radius 12, through a 20 thick plate.
    let expected = 800.0 * 800.0 * 20.0 - 12.0 * std::f64::consts::PI * 144.0 * 20.0;
    assert!((volume(&mut s, &result["handle"]) - expected).abs() < 1.0);
    assert_eq!(s.doc().unwrap().entity_count(), 1);
    assert_eq!(s.undo_depth(), 14, "one step for the whole subtraction");
}

#[test]
fn one_tool_is_subtracted_from_every_target() {
    let mut s = Session::new();
    let mut make = |x: f64, size: [f64; 3]| s.execute("solid.box", &json!({"origin": [x, 0, 0], "size": size})).unwrap()["handle"].clone();
    let (a, b) = (make(0.0, [10.0, 10.0, 10.0]), make(20.0, [10.0, 10.0, 10.0]));
    let tool = make(5.0, [20.0, 10.0, 10.0]);
    let result = s.execute("subtract", &json!({"from": [a, b], "remove": [tool]})).unwrap();
    assert_eq!(s.doc().unwrap().entity_count(), 2);
    for handle in result["handles"].as_array().unwrap().clone() {
        assert!((volume(&mut s, &handle) - 500.0).abs() < 1e-6);
    }
}

/// The union itself measured its result: asking for it must not evaluate it all again.
#[test]
fn metrics_of_a_large_boolean_are_kept_with_it() {
    let mut s = Session::new();
    let mut bars = Vec::new();
    for i in 0..6 {
        let at = 10 * i;
        for params in [json!({"origin": [0, at, 0], "size": [60, 6, 6]}), json!({"origin": [at, 0, 0], "size": [6, 60, 6]})] {
            bars.push(s.execute("solid.box", &params).unwrap()["handle"].clone());
        }
    }
    let result = s.execute("union", &json!({"handles": bars})).unwrap();
    let query = json!({"handle": result["handle"]});
    assert!(cadcraft_engine::cmd::solids::pending_metrics(&s, "query.metrics", &query).unwrap().is_none(), "the result was thrown away");
    let expected = 12.0 * 60.0 * 36.0 - 36.0 * 216.0;
    assert!((volume(&mut s, &result["handle"]) - expected).abs() < 1e-6);
}
