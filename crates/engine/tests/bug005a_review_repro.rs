//! Review reproduction for BUG-005-a (independent review, diff 3751989..a9a3682).
//!
//! The fix routes every spatial grip MOVE through `translate_entities_3d`
//! (crates/engine/src/cmd/griphot.rs, `edit`), which applies `EntityKind::translate_3d`
//! (crates/doc/src/entity.rs:1269). That function adds `delta.z` only for the entity kinds
//! listed in its match; kinds that carry a Z field but are missing from the list fall into
//! `_ => {}` and silently keep their old elevation while the rest of the selection moves.
//! `Hatch` has an `elevation` field (like `LwPolyline`, which IS listed) and is NOT listed.
//!
//! Scenario: a line and a solid hatch, both selected, grip-MOVE with a destination that
//! changes Z. The line takes the full rigid 3D delta; the hatch moves in XY only and keeps
//! elevation 0 — a silent, non-rigid partial move of a mixed selection.

use cadcraft_doc::{EntityKind, Hatch, HatchLoop, Line};
use cadcraft_engine::geom::{PolyVertex, Vec2, Vec3};
use cadcraft_engine::{Input, Session};

fn solid_hatch(elevation: f64) -> EntityKind {
    let corner = |x: f64, y: f64| PolyVertex { p: Vec2::new(x, y), ..PolyVertex::default() };
    EntityKind::Hatch(Hatch {
        pattern: "SOLID".into(),
        solid: true,
        loops: vec![HatchLoop {
            vertices: vec![corner(0.0, 0.0), corner(5.0, 0.0), corner(5.0, 5.0), corner(0.0, 5.0)],
            outer: true,
            sources: Vec::new(),
        }],
        scale: 1.0,
        angle: 0.0,
        associative: false,
        style: 0,
        elevation,
        gradient: None,
        origin: Vec2::ZERO,
        background: None,
        pattern_lines: Vec::new(),
    })
}

#[test]
fn spatial_grip_move_applies_the_same_z_delta_to_a_hatch() {
    let mut s = Session::new();
    let line = s
        .add_entity(EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(10.0, 0.0, 0.0) }))
        .unwrap();
    let hatch = s.add_entity(solid_hatch(0.0)).unwrap();
    s.set_selection(vec![line, hatch]);
    s.start_grip_edit(&[(line, 0)]).unwrap();
    s.input(Input::Enter).unwrap(); // STRETCH -> MOVE
    let to = Vec3::new(4.0, 3.0, 7.0);
    s.input(Input::Point3(to)).unwrap();

    let doc = s.doc().unwrap();
    let EntityKind::Line(l) = &doc.entity(line).unwrap().kind else { panic!("line expected") };
    assert!(l.a.near(to, 1e-9), "the line must take the full 3D delta: {:?}", l.a);

    let EntityKind::Hatch(h) = &doc.entity(hatch).unwrap().kind else { panic!("hatch expected") };
    assert!(
        (h.elevation - 7.0).abs() < 1e-9,
        "BUG-005-a review: the hatch must take the same rigid Z delta as the rest of the selection (elevation must be 7.0, got {})",
        h.elevation
    );
}
