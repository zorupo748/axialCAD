//! Modify commands on objects that don't lie in world XY, or whose base point has a height: they
//! move as rigid bodies in space, or the command says why it can't and changes nothing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cadcraft_doc::{EntityKind, Handle};
use cadcraft_engine::{Session, prompt::Input};
use cadcraft_geom::{UcsFrame, Vec3};
use serde_json::{Value, json};

/// The XZ plane as UCS: its Z axis is world -Y (UCS, X, 90).
fn ucs_x90(s: &mut Session) {
    s.set_ucs(UcsFrame::new(Vec3::ZERO, Vec3::X, Vec3::Z, -Vec3::Y)).unwrap();
}

fn run(s: &mut Session, command: &str, params: Value) -> Value {
    s.execute(command, &params).unwrap_or_else(|e| panic!("{command} {params}: {e}"))
}

fn last(s: &Session) -> (Handle, EntityKind, Vec3) {
    let e = s.doc().unwrap().model.iter().last().unwrap();
    (e.handle, e.kind.clone(), e.common.extrusion)
}

fn near(got: Vec3, want: Vec3) {
    assert!(got.near(want, 1e-9), "got {got:?}, want {want:?}");
}

fn pline(s: &Session) -> Vec<Vec3> {
    let (_, kind, normal) = last(s);
    let EntityKind::LwPolyline(p) = kind else { panic!("expected a polyline, got {kind:?}") };
    p.vertices_3d(normal)
}

/// A closed 4 x 2 rectangle standing in the XZ plane, at world y = -1.
fn standing_rectangle(s: &mut Session) -> Handle {
    ucs_x90(s);
    run(s, "pline", json!({ "vertices": [[0, 0, 1], [4, 0, 1], [4, 2, 1], [0, 2, 1]], "closed": true }));
    s.set_ucs(UcsFrame::default()).unwrap();
    let got = pline(s);
    near(got[0], Vec3::new(0.0, -1.0, 0.0));
    near(got[2], Vec3::new(4.0, -1.0, 2.0));
    last(s).0
}

#[test]
fn a_standing_polyline_moves_turns_scales_and_mirrors_in_space() {
    let mut s = Session::new();
    let h = standing_rectangle(&mut s).hex();
    run(&mut s, "move", json!({ "handles": [h], "delta": [1, 2, 3] }));
    near(pline(&s)[2], Vec3::new(5.0, 1.0, 5.0));
    run(&mut s, "rotate", json!({ "handles": [h], "base": [0, 0], "angle": 90 }));
    near(pline(&s)[2], Vec3::new(-1.0, 5.0, 5.0));
    run(&mut s, "scale", json!({ "handles": [h], "base": [0, 0, 1], "factor": 2 }));
    near(pline(&s)[2], Vec3::new(-2.0, 10.0, 9.0));
    run(&mut s, "mirror", json!({ "handles": [h], "p1": [0, 0], "p2": [0, 1], "erase": true }));
    near(pline(&s)[2], Vec3::new(2.0, 10.0, 9.0));
    for _ in 0..4 {
        s.undo().unwrap();
    }
    near(pline(&s)[2], Vec3::new(4.0, -1.0, 2.0));
}

#[test]
fn array_align_and_grips_keep_a_standing_polyline_standing() {
    let mut s = Session::new();
    let h = standing_rectangle(&mut s).hex();
    run(&mut s, "arraypolar", json!({ "handles": [h], "center": [0, 0], "count": 4, "associative": false }));
    let turned = pline(&s);
    // Every copy is still a vertical 4 x 2 rectangle.
    assert!(((turned[1] - turned[0]).len() - 4.0).abs() < 1e-9 && (turned[1] - turned[0]).z.abs() < 1e-9, "{turned:?}");
    near(turned[3] - turned[0], Vec3::new(0.0, 0.0, 2.0));

    let mut s = Session::new();
    let h = standing_rectangle(&mut s).hex();
    // Source points on the bottom edge; the destination runs along Y, twice as long, at z = 100.
    run(&mut s, "align", json!({ "handles": [h], "s1": [0, -1, 0], "d1": [10, 0, 100], "s2": [4, -1, 0], "d2": [10, 8, 100], "scale": true }));
    let got = pline(&s);
    near(got[0], Vec3::new(10.0, 0.0, 100.0));
    near(got[1], Vec3::new(10.0, 8.0, 100.0));
    near(got[2], Vec3::new(10.0, 8.0, 104.0));

    let mut s = Session::new();
    let h = standing_rectangle(&mut s).hex();
    run(&mut s, "grip.rotate", json!({ "handles": [h], "base": [0, 0], "angle": 90 }));
    near(pline(&s)[2], Vec3::new(1.0, 4.0, 2.0));
}

#[test]
fn align_scales_flat_objects_and_solids_about_the_same_height() {
    let mut s = Session::new();
    run(&mut s, "line", json!({ "points": [[0, 0, 100], [2, 0, 101]] }));
    let line = last(&s).0.hex();
    let solid = run(&mut s, "solid.box", json!({ "origin": [0, 0, 100], "size": [2, 2, 1] }))["handle"].as_str().unwrap().to_string();
    run(
        &mut s,
        "align",
        json!({ "handles": [line, solid], "s1": [0, 0, 100], "d1": [0, 0, 100], "s2": [1, 0, 100], "d2": [3, 0, 100], "scale": true }),
    );
    let doc = s.doc().unwrap();
    let EntityKind::Line(l) = &doc.entity(Handle::parse_hex(&line).unwrap()).unwrap().kind else { panic!() };
    near(l.a, Vec3::new(0.0, 0.0, 100.0));
    near(l.b, Vec3::new(6.0, 0.0, 103.0));
    let EntityKind::Solid3d(b) = &doc.entity(Handle::parse_hex(&solid).unwrap()).unwrap().kind else { panic!() };
    near(b.bbox.min, Vec3::new(0.0, 0.0, 100.0));
    near(b.bbox.max, Vec3::new(6.0, 6.0, 103.0));
}

#[test]
fn interactive_align_takes_the_height_of_its_points() {
    let mut s = Session::new();
    run(&mut s, "line", json!({ "points": [[0, 0, 5], [2, 0, 5]] }));
    let h = last(&s).0;
    s.set_selection(vec![h]);
    s.start("align").unwrap();
    for p in [Vec3::new(0.0, 0.0, 5.0), Vec3::new(1.0, 1.0, 20.0)] {
        s.input(Input::Point3(p)).unwrap();
    }
    s.input(Input::Enter).unwrap();
    let (_, EntityKind::Line(l), _) = last(&s) else { panic!() };
    near(l.a, Vec3::new(1.0, 1.0, 20.0));
}

#[test]
fn rotate_turns_circles_and_arcs_out_of_their_plane() {
    let mut s = Session::new();
    run(&mut s, "circle", json!({ "center": [5, 0, 0], "radius": 2 }));
    let h = last(&s).0.hex();
    ucs_x90(&mut s);
    // About world -Y through the origin.
    run(&mut s, "rotate", json!({ "handles": [h], "base": [0, 0, 0], "angle": 90 }));
    let (_, EntityKind::Circle(c), normal) = last(&s) else { panic!() };
    near(c.center, Vec3::new(0.0, 0.0, 5.0));
    assert!(normal.cross(Vec3::X).len() < 1e-9, "the circle now faces world X, not {normal:?}");
}

#[test]
fn mirror_uses_the_line_drawn_in_the_current_ucs() {
    let mut s = Session::new();
    run(&mut s, "line", json!({ "points": [[0, 0, 3], [2, 1, 3]] }));
    let h = last(&s).0;
    ucs_x90(&mut s);
    // The line z = 5 of the XZ plane: z = 3 goes to z = 7.
    run(&mut s, "mirror", json!({ "handles": [h.hex()], "p1": [0, 5], "p2": [1, 5], "erase": true }));
    let (_, EntityKind::Line(l), _) = last(&s) else { panic!() };
    near(l.b, Vec3::new(2.0, 1.0, 7.0));

    // Picked on screen, the same.
    s.set_selection(vec![h]);
    s.start("mirror").unwrap();
    s.input(Input::Point3(Vec3::new(0.0, 0.0, 5.0))).unwrap();
    s.input(Input::Point3(Vec3::new(1.0, 0.0, 5.0))).unwrap();
    s.input(Input::Text("Y".into())).unwrap();
    let (_, EntityKind::Line(l), _) = last(&s) else { panic!() };
    near(l.b, Vec3::new(2.0, 1.0, 3.0));
}

#[test]
fn paragraphs_refuse_to_leave_world_xy_and_nothing_changes() {
    let mut s = Session::new();
    run(&mut s, "line", json!({ "points": [[0, 0], [2, 1]] }));
    let line = last(&s).0;
    run(&mut s, "mtext", json!({ "at": [1, 1], "height": 2, "text": "A" }));
    let text = last(&s).0;
    let before = format!("{:?}", s.doc().unwrap().model);
    ucs_x90(&mut s);
    let e = s.execute("rotate", &json!({ "handles": [line.hex(), text.hex()], "base": [0, 0], "angle": 30 })).unwrap_err().to_string();
    assert!(e.contains("parallel to world XY"), "{e}");
    let e = s.execute("mirror", &json!({ "handles": [line.hex(), text.hex()], "p1": [0, 5], "p2": [1, 5] })).unwrap_err().to_string();
    assert!(e.contains("parallel to world XY"), "{e}");
    assert_eq!(format!("{:?}", s.doc().unwrap().model), before);
}

#[test]
fn a_vertical_ray_stays_vertical() {
    let mut s = Session::new();
    run(&mut s, "line", json!({ "points": [[0, 0], [1, 0]] }));
    let h = last(&s).0;
    let ray = EntityKind::Ray(cadcraft_doc::RayLine { base: Vec3::new(1.0, 0.0, 2.0), dir: Vec3::Z });
    s.doc_mut().unwrap().modify_entity(h, |e| e.kind = ray.clone()).unwrap();
    for (command, params) in [
        ("move", json!({ "delta": [1, 1, 1] })),
        ("rotate", json!({ "base": [0, 0], "angle": 45 })),
        ("scale", json!({ "base": [0, 0], "factor": 3 })),
        ("mirror", json!({ "p1": [0, 0], "p2": [0, 1], "erase": true })),
        ("grip.rotate", json!({ "base": [0, 0], "angle": 45 })),
    ] {
        let mut params = params;
        params["handles"] = json!([h.hex()]);
        run(&mut s, command, params);
        let (_, EntityKind::Ray(r), _) = last(&s) else { panic!() };
        near(r.dir, Vec3::Z);
    }
}

#[test]
fn moves_that_overflow_are_refused() {
    let mut s = Session::new();
    run(&mut s, "line", json!({ "points": [[1e308, 0], [0, 0]] }));
    let h = last(&s).0.hex();
    let before = s.doc().unwrap().entity_count();
    for (command, params) in [("move", json!({ "delta": [1.5e308, 0] })), ("copy", json!({ "delta": [-1e308, 0], "count": 3 }))] {
        let mut params = params;
        params["handles"] = json!([h]);
        let e = s.execute(command, &params).unwrap_err().to_string();
        assert!(e.contains("too large"), "{command}: {e}");
    }
    assert_eq!(s.doc().unwrap().entity_count(), before);
    let (_, EntityKind::Line(l), _) = last(&s) else { panic!() };
    assert_eq!(l.a.x, 1e308);
}

#[test]
fn stretch_moves_the_corners_of_a_standing_polyline_it_catches() {
    let mut s = Session::new();
    let h = standing_rectangle(&mut s).hex();
    // The window catches the two corners at x = 4.
    run(&mut s, "stretch", json!({ "handles": [h], "window": [[3, -2], [5, 0]], "delta": [2, 0, 1] }));
    let got = pline(&s);
    near(got[0], Vec3::new(0.0, -1.0, 0.0));
    near(got[1], Vec3::new(6.0, -1.0, 1.0));
    near(got[2], Vec3::new(6.0, -1.0, 3.0));
}
