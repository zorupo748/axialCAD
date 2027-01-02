#![allow(clippy::unwrap_used)]
use cadcraft_engine::Session;
use serde_json::json;
#[test]
fn probe() {
    let mut s = Session::new();
    let h = s.execute("solid.box", &json!({"origin": [0, 0, 0], "size": [10, 10, 5]})).unwrap()["handle"].clone();
    let r = s.execute("arrayrect", &json!({"handles": [h], "rows": 7, "cols": 7, "rowSpacing": 20, "colSpacing": 20})).unwrap();
    println!("{r}");
    let i = s.execute("drawing.inspect", &json!({})).unwrap();
    println!("extents {} counts {}", i["extents"], i["counts"]);
    let w = s.execute("select", &json!({"window": [[-1, -1], [200, 200]]}));
    println!("select {w:?}");
}
