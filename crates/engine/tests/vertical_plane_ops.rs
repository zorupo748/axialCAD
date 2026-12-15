use cadcraft_doc::{EntityKind, Handle};
use cadcraft_engine::Session;
use cadcraft_geom::{UcsFrame, Vec3};
use serde_json::json;

fn approx3(a: Vec3, b: Vec3) -> bool {
    (a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6 && (a.z - b.z).abs() < 1e-6
}

fn setup_vertical_ucs() -> Session {
    let mut s = Session::new();
    let ucs = UcsFrame {
        origin: Vec3::new(500.0, 0.0, 0.0),
        x_axis: Vec3::new(0.0, 0.0, -1.0),
        y_axis: Vec3::new(0.0, 1.0, 0.0),
        z_axis: Vec3::new(1.0, 0.0, 0.0),
    };
    s.set_ucs(ucs).unwrap();
    s
}

fn first_handle(v: &serde_json::Value) -> Handle {
    let s = v["handle"]
        .as_str()
        .or_else(|| v["arc"].as_str())
        .or_else(|| v["chamfer"].as_str())
        .or_else(|| v["line"].as_str())
        .or_else(|| v["handles"].get(0).and_then(|x| x.as_str()))
        .unwrap_or_else(|| panic!("no handle in {v}"));
    Handle::parse_hex(s).unwrap()
}

fn line_pts(s: &Session, h: Handle) -> (Vec3, Vec3) {
    let e = s.doc().unwrap().entity(h).unwrap();
    match &e.kind {
        EntityKind::Line(l) => (l.a, l.b),
        other => panic!("expected Line, got {other:?}"),
    }
}

#[test]
fn offset_vertical_ucs() {
    let mut s = setup_vertical_ucs();
    let res = s.execute("line", &json!({ "points": [[10, 20, 5], [50, 20, 5]] })).unwrap();
    let h = first_handle(&res);
    let (a, b) = line_pts(&s, h);
    assert!(approx3(a, Vec3::new(505.0, 20.0, -10.0)));
    assert!(approx3(b, Vec3::new(505.0, 20.0, -50.0)));

    let off = s.execute("offset", &json!({ "handle": h.hex(), "distance": 5.0, "side": [30, 30, 5] })).unwrap();
    let oh = Handle::parse_hex(off["handle"].as_str().unwrap()).unwrap();
    let (oa, ob) = line_pts(&s, oh);
    assert!(approx3(oa, Vec3::new(505.0, 25.0, -10.0)), "got oa={oa:?}");
    assert!(approx3(ob, Vec3::new(505.0, 25.0, -50.0)), "got ob={ob:?}");
}

#[test]
fn fillet_vertical_ucs() {
    let mut s = setup_vertical_ucs();
    let r1 = s.execute("line", &json!({ "points": [[100, 20, 5], [130, 20, 5]] })).unwrap();
    let r2 = s.execute("line", &json!({ "points": [[130, 20, 5], [130, 50, 5]] })).unwrap();
    let h1 = first_handle(&r1);
    let h2 = first_handle(&r2);

    let fil = s.execute("fillet", &json!({ "h1": h1.hex(), "p1": [120, 20, 5], "h2": h2.hex(), "p2": [130, 40, 5], "radius": 5.0 })).unwrap();
    let arc_h = first_handle(&fil);

    let (a1, b1) = line_pts(&s, h1);
    assert!(approx3(a1, Vec3::new(505.0, 20.0, -100.0)));
    assert!(approx3(b1, Vec3::new(505.0, 20.0, -125.0)), "got b1={b1:?}");

    let (a2, b2) = line_pts(&s, h2);
    assert!(approx3(a2, Vec3::new(505.0, 50.0, -130.0)));
    assert!(approx3(b2, Vec3::new(505.0, 25.0, -130.0)), "got b2={b2:?}");

    let arc_ent = s.doc().unwrap().entity(arc_h).unwrap();
    match &arc_ent.kind {
        EntityKind::Arc(a) => {
            assert!(approx3(a.center, Vec3::new(505.0, 25.0, -125.0)), "got center={:?}", a.center);
            assert!((a.radius - 5.0).abs() < 1e-6);
        }
        other => panic!("expected Arc, got {other:?}"),
    }
}

#[test]
fn chamfer_vertical_ucs() {
    let mut s = setup_vertical_ucs();
    let r1 = s.execute("line", &json!({ "points": [[100, 20, 5], [130, 20, 5]] })).unwrap();
    let r2 = s.execute("line", &json!({ "points": [[130, 20, 5], [130, 50, 5]] })).unwrap();
    let h1 = first_handle(&r1);
    let h2 = first_handle(&r2);

    let ch = s.execute("chamfer", &json!({ "h1": h1.hex(), "p1": [120, 20, 5], "h2": h2.hex(), "p2": [130, 40, 5], "d1": 5.0, "d2": 5.0 })).unwrap();
    let ch_h = first_handle(&ch);
    let (ca, cb) = line_pts(&s, ch_h);
    assert!(approx3(ca, Vec3::new(505.0, 20.0, -125.0)), "got ca={ca:?}");
    assert!(approx3(cb, Vec3::new(505.0, 25.0, -130.0)), "got cb={cb:?}");
}

#[test]
fn join_vertical_ucs() {
    let mut s = setup_vertical_ucs();
    let r1 = s.execute("line", &json!({ "points": [[10, 20, 5], [30, 20, 5]] })).unwrap();
    let r2 = s.execute("line", &json!({ "points": [[30, 20, 5], [30, 40, 5]] })).unwrap();
    let h1 = first_handle(&r1).hex();
    let h2 = first_handle(&r2).hex();

    let j = s.execute("join", &json!({ "handles": [h1, h2] })).unwrap();
    let jh = Handle::parse_hex(j["handle"].as_str().unwrap()).unwrap();
    let ent = s.doc().unwrap().entity(jh).unwrap();
    assert!(matches!(ent.kind, EntityKind::LwPolyline(_)));
}

#[test]
fn trim_and_extend_vertical_ucs() {
    let mut s = setup_vertical_ucs();
    let r1 = s.execute("line", &json!({ "points": [[10, 20, 5], [50, 20, 5]] })).unwrap();
    let r_cut = s.execute("line", &json!({ "points": [[30, 10, 5], [30, 30, 5]] })).unwrap();
    let h1 = first_handle(&r1);
    let h_cut = first_handle(&r_cut);

    let tr = s.execute("trim", &json!({ "handle": h1.hex(), "pick": [15, 20, 5], "edges": [h_cut.hex()] })).unwrap();
    let h_tr = first_handle(&tr);
    let (ta, tb) = line_pts(&s, h_tr);
    assert!(approx3(ta, Vec3::new(505.0, 20.0, -30.0)), "got ta={ta:?}, tb={tb:?}");
    assert!(approx3(tb, Vec3::new(505.0, 20.0, -50.0)), "got tb={tb:?}");

    let r_cut2 = s.execute("line", &json!({ "points": [[10, 10, 5], [10, 30, 5]] })).unwrap();
    let h_cut2 = first_handle(&r_cut2);
    s.execute("extend", &json!({ "handle": h_tr.hex(), "pick": [32, 20, 5], "edges": [h_cut2.hex()] })).unwrap();
    let (ea, eb) = line_pts(&s, h_tr);
    assert!(approx3(ea, Vec3::new(505.0, 20.0, -10.0)), "got ea={ea:?}");
    assert!(approx3(eb, Vec3::new(505.0, 20.0, -50.0)), "got eb={eb:?}");
}

#[test]
fn rotate_scale_mirror_vertical_ucs() {
    let mut s = setup_vertical_ucs();
    let r = s.execute("line", &json!({ "points": [[0, 0, 5], [10, 0, 5]] })).unwrap();
    let h = first_handle(&r);

    // Rotate 90 deg around UCS origin (0,0,0) -> WCS (500,0,0) along ucs.z_axis (1,0,0)
    s.execute("rotate", &json!({ "handles": [h.hex()], "base": [0, 0, 5], "angle": 90.0 })).unwrap();
    let (ra, rb) = line_pts(&s, h);
    assert!(approx3(ra, Vec3::new(505.0, 0.0, 0.0)), "got ra={ra:?}");
    assert!(approx3(rb, Vec3::new(505.0, 10.0, 0.0)), "got rb={rb:?}");

    // Scale 2x around [0, 0, 5]
    s.execute("scale", &json!({ "handles": [h.hex()], "base": [0, 0, 5], "factor": 2.0 })).unwrap();
    let (sa, sb) = line_pts(&s, h);
    assert!(approx3(sa, Vec3::new(505.0, 0.0, 0.0)));
    assert!(approx3(sb, Vec3::new(505.0, 20.0, 0.0)), "got sb={sb:?}");

    // Mirror across UCS Y-axis: p1=[0,0,5], p2=[0,10,5]
    s.execute("mirror", &json!({ "handles": [h.hex()], "p1": [0, 0, 5], "p2": [0, 10, 5], "erase": true })).unwrap();
    let (ma, mb) = line_pts(&s, h);
    assert!(approx3(ma, Vec3::new(505.0, 0.0, 0.0)));
    assert!(approx3(mb, Vec3::new(505.0, 20.0, 0.0)), "got mb={mb:?}");
}
