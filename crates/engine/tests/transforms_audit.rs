use std::f64::consts::{FRAC_PI_2, PI};

use cadcraft_doc::{Arc, Circle, Entity, EntityKind, Handle, Line, LwPolyline};
use cadcraft_engine::Session;
use cadcraft_geom::{PolyVertex, Spline, Vec2, Vec3};
use serde_json::json;

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn approx2(a: Vec2, b: Vec2) -> bool {
    approx(a.x, b.x) && approx(a.y, b.y)
}

fn approx3(a: Vec3, b: Vec3) -> bool {
    approx(a.x, b.x) && approx(a.y, b.y) && approx(a.z, b.z)
}

struct Fixtures {
    line: Handle,
    circle: Handle,
    arc: Handle,
    pline: Handle,
    ellipse: Handle,
    spline: Handle,
}

impl Fixtures {
    fn all(&self) -> Vec<String> {
        vec![self.line.hex(), self.circle.hex(), self.arc.hex(), self.pline.hex(), self.ellipse.hex(), self.spline.hex()]
    }
}

fn setup_fixtures() -> (Session, Fixtures) {
    let mut s = Session::new();
    let space = s.space();
    let doc = s.doc_mut().unwrap();

    let h_line = doc.new_handle();
    let line = Entity::new(h_line, EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 5.0), b: Vec3::new(4.0, 0.0, 5.0) }));

    let h_circle = doc.new_handle();
    let circle = Entity::new(h_circle, EntityKind::Circle(Circle { center: Vec3::new(2.0, 2.0, 5.0), radius: 3.0 }));

    let h_arc = doc.new_handle();
    let arc = Entity::new(h_arc, EntityKind::Arc(Arc { center: Vec3::new(5.0, 1.0, 5.0), radius: 2.0, start: 0.0, end: FRAC_PI_2 }));

    let h_pline = doc.new_handle();
    let pline = Entity::new(
        h_pline,
        EntityKind::LwPolyline(LwPolyline {
            vertices: vec![
                PolyVertex { p: Vec2::new(0.0, 0.0), bulge: 0.5, start_width: 0.2, end_width: 0.4 },
                PolyVertex { p: Vec2::new(4.0, 0.0), bulge: 0.0, start_width: 0.4, end_width: 0.2 },
                PolyVertex { p: Vec2::new(4.0, 2.0), bulge: -0.25, start_width: 0.2, end_width: 0.2 },
            ],
            closed: true,
            const_width: 0.5,
            elevation: 5.0,
            plinegen: false,
        }),
    );

    let h_ellipse = doc.new_handle();
    let ellipse = Entity::new(
        h_ellipse,
        EntityKind::Ellipse(cadcraft_doc::Ellipse {
            center: Vec3::new(1.0, 3.0, 5.0),
            major: Vec3::new(4.0, 0.0, 0.0),
            ratio: 0.5,
            start: 0.0,
            end: PI,
        }),
    );

    let h_spline = doc.new_handle();
    let mut sp = Spline::from_control(vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 2.0), Vec2::new(3.0, 2.0), Vec2::new(4.0, 0.0)], 3);
    sp.weights = vec![1.0, 1.5, 1.5, 1.0];
    sp.closed = true;
    let spline = Entity::new(h_spline, EntityKind::Spline(sp));

    let st = doc.space_mut(&space).unwrap();
    st.push(line);
    st.push(circle);
    st.push(arc);
    st.push(pline);
    st.push(ellipse);
    st.push(spline);

    (s, Fixtures { line: h_line, circle: h_circle, arc: h_arc, pline: h_pline, ellipse: h_ellipse, spline: h_spline })
}

#[test]
fn move_and_copy_preserve_all_entity_properties() {
    let (mut s, f) = setup_fixtures();
    s.execute("move", &json!({ "handles": f.all(), "delta": [10.0, -5.0] })).unwrap();

    let doc = s.doc().unwrap();
    match &doc.entity(f.line).unwrap().kind {
        EntityKind::Line(l) => {
            assert!(approx3(l.a, Vec3::new(10.0, -5.0, 5.0)));
            assert!(approx3(l.b, Vec3::new(14.0, -5.0, 5.0)));
        }
        _ => panic!("expected line"),
    }
    match &doc.entity(f.circle).unwrap().kind {
        EntityKind::Circle(c) => {
            assert!(approx3(c.center, Vec3::new(12.0, -3.0, 5.0)));
            assert!(approx(c.radius, 3.0));
        }
        _ => panic!("expected circle"),
    }
    match &doc.entity(f.arc).unwrap().kind {
        EntityKind::Arc(a) => {
            assert!(approx3(a.center, Vec3::new(15.0, -4.0, 5.0)));
            assert!(approx(a.radius, 2.0));
            assert!(approx(a.start, 0.0));
            assert!(approx(a.end, FRAC_PI_2));
        }
        _ => panic!("expected arc"),
    }
    match &doc.entity(f.pline).unwrap().kind {
        EntityKind::LwPolyline(p) => {
            assert!(approx2(p.vertices[0].p, Vec2::new(10.0, -5.0)));
            assert!(approx(p.vertices[0].bulge, 0.5));
            assert!(approx(p.vertices[0].start_width, 0.2));
            assert!(approx(p.vertices[0].end_width, 0.4));
            assert!(approx(p.const_width, 0.5));
            assert!(approx(p.elevation, 5.0));
            assert!(p.closed);
        }
        _ => panic!("expected pline"),
    }
    match &doc.entity(f.ellipse).unwrap().kind {
        EntityKind::Ellipse(e) => {
            assert!(approx3(e.center, Vec3::new(11.0, -2.0, 5.0)));
            assert!(approx3(e.major, Vec3::new(4.0, 0.0, 0.0)));
            assert!(approx(e.ratio, 0.5));
            assert!(approx(e.start, 0.0));
            assert!(approx(e.end, PI));
        }
        _ => panic!("expected ellipse"),
    }
    match &doc.entity(f.spline).unwrap().kind {
        EntityKind::Spline(sp) => {
            assert!(approx2(sp.control[0].xy(), Vec2::new(10.0, -5.0)));
            assert!(approx2(sp.control[3].xy(), Vec2::new(14.0, -5.0)));
            assert_eq!(sp.weights, vec![1.0, 1.5, 1.5, 1.0]);
            assert!(sp.closed);
        }
        _ => panic!("expected spline"),
    }

    // COPY
    let res = s.execute("copy", &json!({ "handles": f.all(), "delta": [1.0, 2.0] })).unwrap();
    assert_eq!(res["handles"].as_array().unwrap().len(), 6);
}

#[test]
fn rotate_preserves_all_entity_properties() {
    let (mut s, f) = setup_fixtures();
    s.execute("rotate", &json!({ "handles": f.all(), "base": [0.0, 0.0], "angle": 90.0 })).unwrap();

    let doc = s.doc().unwrap();
    match &doc.entity(f.line).unwrap().kind {
        EntityKind::Line(l) => {
            assert!(approx3(l.a, Vec3::new(0.0, 0.0, 5.0)));
            assert!(approx3(l.b, Vec3::new(0.0, 4.0, 5.0)));
        }
        _ => panic!("expected line"),
    }
    match &doc.entity(f.circle).unwrap().kind {
        EntityKind::Circle(c) => {
            assert!(approx3(c.center, Vec3::new(-2.0, 2.0, 5.0)));
            assert!(approx(c.radius, 3.0));
        }
        _ => panic!("expected circle"),
    }
    match &doc.entity(f.arc).unwrap().kind {
        EntityKind::Arc(a) => {
            assert!(approx3(a.center, Vec3::new(-1.0, 5.0, 5.0)));
            assert!(approx(a.radius, 2.0));
            assert!(approx(a.start, FRAC_PI_2));
            assert!(approx(a.end, PI));
        }
        _ => panic!("expected arc"),
    }
    match &doc.entity(f.pline).unwrap().kind {
        EntityKind::LwPolyline(p) => {
            assert!(approx2(p.vertices[1].p, Vec2::new(0.0, 4.0)));
            assert!(approx(p.vertices[0].bulge, 0.5));
            assert!(approx(p.const_width, 0.5));
            assert!(approx(p.elevation, 5.0));
            assert!(p.closed);
        }
        _ => panic!("expected pline"),
    }
    match &doc.entity(f.ellipse).unwrap().kind {
        EntityKind::Ellipse(e) => {
            assert!(approx3(e.center, Vec3::new(-3.0, 1.0, 5.0)));
            assert!(approx3(e.major, Vec3::new(0.0, 4.0, 0.0)));
            assert!(approx(e.ratio, 0.5));
        }
        _ => panic!("expected ellipse"),
    }
    match &doc.entity(f.spline).unwrap().kind {
        EntityKind::Spline(sp) => {
            assert!(approx2(sp.control[3].xy(), Vec2::new(0.0, 4.0)));
            assert!(sp.closed);
        }
        _ => panic!("expected spline"),
    }
}

#[test]
fn scale_preserves_and_scales_all_entity_properties() {
    let (mut s, f) = setup_fixtures();
    s.execute("scale", &json!({ "handles": f.all(), "base": [0.0, 0.0, 1.0], "factor": 2.0 })).unwrap();

    let doc = s.doc().unwrap();
    match &doc.entity(f.line).unwrap().kind {
        EntityKind::Line(l) => {
            assert!(approx3(l.a, Vec3::new(0.0, 0.0, 9.0)));
            assert!(approx3(l.b, Vec3::new(8.0, 0.0, 9.0)));
        }
        _ => panic!("expected line"),
    }
    match &doc.entity(f.circle).unwrap().kind {
        EntityKind::Circle(c) => {
            assert!(approx3(c.center, Vec3::new(4.0, 4.0, 9.0)));
            assert!(approx(c.radius, 6.0));
        }
        _ => panic!("expected circle"),
    }
    match &doc.entity(f.pline).unwrap().kind {
        EntityKind::LwPolyline(p) => {
            assert!(approx2(p.vertices[1].p, Vec2::new(8.0, 0.0)));
            assert!(approx(p.vertices[0].bulge, 0.5));
            assert!(approx(p.vertices[0].start_width, 0.4));
            assert!(approx(p.vertices[0].end_width, 0.8));
            assert!(approx(p.const_width, 1.0));
            assert!(approx(p.elevation, 9.0));
            assert!(p.closed);
        }
        _ => panic!("expected pline"),
    }
    match &doc.entity(f.ellipse).unwrap().kind {
        EntityKind::Ellipse(e) => {
            assert!(approx3(e.center, Vec3::new(2.0, 6.0, 9.0)));
            assert!(approx3(e.major, Vec3::new(8.0, 0.0, 0.0)));
            assert!(approx(e.ratio, 0.5));
        }
        _ => panic!("expected ellipse"),
    }
    match &doc.entity(f.spline).unwrap().kind {
        EntityKind::Spline(sp) => {
            assert!(approx2(sp.control[3].xy(), Vec2::new(8.0, 0.0)));
            assert!(sp.closed);
        }
        _ => panic!("expected spline"),
    }
}

#[test]
fn mirror_preserves_and_flips_all_entity_properties() {
    let (mut s, f) = setup_fixtures();
    s.execute("mirror", &json!({ "handles": f.all(), "p1": [0.0, 0.0], "p2": [0.0, 10.0], "erase": true })).unwrap();

    let doc = s.doc().unwrap();
    match &doc.entity(f.line).unwrap().kind {
        EntityKind::Line(l) => {
            assert!(approx3(l.b, Vec3::new(-4.0, 0.0, 5.0)));
        }
        _ => panic!("expected line"),
    }
    match &doc.entity(f.arc).unwrap().kind {
        EntityKind::Arc(a) => {
            assert!(approx3(a.center, Vec3::new(-5.0, 1.0, 5.0)));
            assert!(approx(a.radius, 2.0));
            // Mirrored across Y axis: [0, pi/2] becomes [pi/2, pi]
            assert!(approx(a.start, FRAC_PI_2));
            assert!(approx(a.end, PI));
        }
        _ => panic!("expected arc"),
    }
    match &doc.entity(f.pline).unwrap().kind {
        EntityKind::LwPolyline(p) => {
            assert!(approx2(p.vertices[1].p, Vec2::new(-4.0, 0.0)));
            assert!(approx(p.vertices[0].bulge, -0.5));
            assert!(approx(p.vertices[2].bulge, 0.25));
            assert!(approx(p.const_width, 0.5));
            assert!(approx(p.elevation, 5.0));
            assert!(p.closed);
        }
        _ => panic!("expected pline"),
    }
    match &doc.entity(f.ellipse).unwrap().kind {
        EntityKind::Ellipse(e) => {
            assert!(approx3(e.center, Vec3::new(-1.0, 3.0, 5.0)));
            assert!(approx3(e.major, Vec3::new(-4.0, 0.0, 0.0)));
            assert!(approx(e.ratio, 0.5));
        }
        _ => panic!("expected ellipse"),
    }
    match &doc.entity(f.spline).unwrap().kind {
        EntityKind::Spline(sp) => {
            assert!(approx2(sp.control[3].xy(), Vec2::new(-4.0, 0.0)));
            assert!(sp.closed);
        }
        _ => panic!("expected spline"),
    }
}

#[test]
fn align_with_scale_and_undo_redo_dxf_roundtrip() {
    let (mut s, f) = setup_fixtures();
    s.execute(
        "align",
        &json!({
            "handles": f.all(),
            "s1": [0.0, 0.0],
            "d1": [10.0, 10.0],
            "s2": [4.0, 0.0],
            "d2": [10.0, 18.0],
            "scale": true
        }),
    )
    .unwrap();

    match &s.doc().unwrap().entity(f.line).unwrap().kind {
        EntityKind::Line(l) => {
            // Scaled in space, like SCALE: the height doubles too.
            assert!(approx3(l.a, Vec3::new(10.0, 10.0, 10.0)));
            assert!(approx3(l.b, Vec3::new(10.0, 18.0, 10.0)));
        }
        _ => panic!("expected line"),
    }
    match &s.doc().unwrap().entity(f.circle).unwrap().kind {
        EntityKind::Circle(c) => {
            assert!(approx(c.radius, 6.0));
        }
        _ => panic!("expected circle"),
    }

    // Undo / Redo
    assert!(s.undo().unwrap().is_some());
    match &s.doc().unwrap().entity(f.line).unwrap().kind {
        EntityKind::Line(l) => {
            assert!(approx3(l.a, Vec3::new(0.0, 0.0, 5.0)));
            assert!(approx3(l.b, Vec3::new(4.0, 0.0, 5.0)));
        }
        _ => panic!("expected line"),
    }
    assert!(s.redo().unwrap().is_some());
    match &s.doc().unwrap().entity(f.line).unwrap().kind {
        EntityKind::Line(l) => {
            // Scaled in space, like SCALE: the height doubles too.
            assert!(approx3(l.a, Vec3::new(10.0, 10.0, 10.0)));
            assert!(approx3(l.b, Vec3::new(10.0, 18.0, 10.0)));
        }
        _ => panic!("expected line"),
    }

    // DXF round-trip
    let dxf = cadcraft_io::write_dxf(s.doc().unwrap());
    let loaded = cadcraft_io::read_dxf(dxf.as_bytes()).unwrap();
    assert!(loaded.entity(f.line).is_some());
    assert!(loaded.entity(f.circle).is_some());
    assert!(loaded.entity(f.arc).is_some());
    assert!(loaded.entity(f.pline).is_some());
    assert!(loaded.entity(f.ellipse).is_some());
    assert!(loaded.entity(f.spline).is_some());
}

#[test]
fn stretch_preserves_elevation_bulge_and_widths() {
    let (mut s, f) = setup_fixtures();
    s.execute(
        "stretch",
        &json!({
            "window": [[3.0, -1.0], [5.0, 3.0]],
            "delta": [5.0, 0.0]
        }),
    )
    .unwrap();

    let doc = s.doc().unwrap();
    match &doc.entity(f.line).unwrap().kind {
        EntityKind::Line(l) => {
            assert!(approx3(l.a, Vec3::new(0.0, 0.0, 5.0)));
            assert!(approx3(l.b, Vec3::new(9.0, 0.0, 5.0)));
        }
        _ => panic!("expected line"),
    }
    match &doc.entity(f.pline).unwrap().kind {
        EntityKind::LwPolyline(p) => {
            assert!(approx2(p.vertices[0].p, Vec2::new(0.0, 0.0)));
            assert!(approx2(p.vertices[1].p, Vec2::new(9.0, 0.0)));
            assert!(approx2(p.vertices[2].p, Vec2::new(9.0, 2.0)));
            assert!(approx(p.vertices[0].bulge, 0.5));
            assert!(approx(p.const_width, 0.5));
            assert!(approx(p.elevation, 5.0));
            assert!(p.closed);
        }
        _ => panic!("expected pline"),
    }
}

#[test]
fn arbitrary_ucs_move_does_not_double_transform() {
    let (mut s, f) = setup_fixtures();
    s.cmdline("ucs").unwrap();
    s.cmdline("10,20,5").unwrap();
    s.cmdline("10,21,5").unwrap();
    s.cmdline("9,20,5").unwrap();

    // Interactive cmdline move: displacement in UCS (1, 0) = WCS (0, 1)
    s.set_selection(vec![f.line]);
    s.cmdline("move").unwrap();
    s.cmdline("0,0").unwrap();
    s.cmdline("1,0").unwrap();

    match &s.doc().unwrap().entity(f.line).unwrap().kind {
        EntityKind::Line(l) => {
            assert!(approx3(l.a, Vec3::new(0.0, 1.0, 5.0)), "l.a = {:?}, ucs = {:?}", l.a, s.ucs());
            assert!(approx3(l.b, Vec3::new(4.0, 1.0, 5.0)), "l.b = {:?}", l.b);
        }
        _ => panic!("expected line"),
    }
}

#[test]
fn mcp_repro_move_3d_delta_preserves_z() {
    let mut s = Session::new();
    let res = s.execute("line", &json!({ "points": [[20.0, 20.0, 40.0], [50.0, 20.0, 60.0]] })).unwrap();
    let h = Handle::parse_hex(res["handles"][0].as_str().unwrap()).unwrap();
    s.execute("move", &json!({ "handles": [h.hex()], "delta": [10.0, 15.0, 20.0] })).unwrap();
    match &s.doc().unwrap().entity(h).unwrap().kind {
        EntityKind::Line(l) => {
            assert!(approx3(l.a, Vec3::new(30.0, 35.0, 60.0)), "l.a = {:?}", l.a);
            assert!(approx3(l.b, Vec3::new(60.0, 35.0, 80.0)), "l.b = {:?}", l.b);
        }
        _ => panic!("expected line"),
    }
}

#[test]
fn mcp_repro_copy_3d_delta_preserves_z() {
    let mut s = Session::new();
    let res = s.execute("line", &json!({ "points": [[20.0, 20.0, 40.0], [50.0, 20.0, 60.0]] })).unwrap();
    let h = Handle::parse_hex(res["handles"][0].as_str().unwrap()).unwrap();
    let cp = s.execute("copy", &json!({ "handles": [h.hex()], "delta": [0.0, 0.0, 30.0] })).unwrap();
    let h_copy = Handle::parse_hex(cp["handles"][0].as_str().unwrap()).unwrap();
    match &s.doc().unwrap().entity(h_copy).unwrap().kind {
        EntityKind::Line(l) => {
            assert!(approx3(l.a, Vec3::new(20.0, 20.0, 70.0)), "l.a = {:?}", l.a);
            assert!(approx3(l.b, Vec3::new(50.0, 20.0, 90.0)), "l.b = {:?}", l.b);
        }
        _ => panic!("expected line"),
    }
}

#[test]
fn mcp_repro_align_3d_preserves_z() {
    let mut s = Session::new();
    let res = s.execute("line", &json!({ "points": [[20.0, 250.0, 40.0], [50.0, 250.0, 40.0]] })).unwrap();
    let h = Handle::parse_hex(res["handles"][0].as_str().unwrap()).unwrap();
    s.execute(
        "align",
        &json!({
            "handles": [h.hex()],
            "s1": [20.0, 250.0, 40.0],
            "d1": [20.0, 260.0, 70.0]
        }),
    )
    .unwrap();
    match &s.doc().unwrap().entity(h).unwrap().kind {
        EntityKind::Line(l) => {
            assert!(approx3(l.a, Vec3::new(20.0, 260.0, 70.0)), "l.a = {:?}", l.a);
            assert!(approx3(l.b, Vec3::new(50.0, 260.0, 70.0)), "l.b = {:?}", l.b);
        }
        _ => panic!("expected line"),
    }
}

#[test]
fn mcp_repro_stretch_3d_delta_preserves_z() {
    let mut s = Session::new();
    let res = s.execute("line", &json!({ "points": [[80.0, 250.0, 40.0], [110.0, 250.0, 40.0]] })).unwrap();
    let h = Handle::parse_hex(res["handles"][0].as_str().unwrap()).unwrap();
    s.execute(
        "stretch",
        &json!({
            "window": [[105.0, 245.0], [115.0, 255.0]],
            "delta": [10.0, 5.0, 20.0]
        }),
    )
    .unwrap();
    match &s.doc().unwrap().entity(h).unwrap().kind {
        EntityKind::Line(l) => {
            assert!(approx3(l.a, Vec3::new(80.0, 250.0, 40.0)), "l.a = {:?}", l.a);
            assert!(approx3(l.b, Vec3::new(120.0, 255.0, 60.0)), "l.b = {:?}", l.b);
        }
        _ => panic!("expected line"),
    }
}
