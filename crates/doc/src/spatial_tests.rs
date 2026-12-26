//! Transforms of objects drawn in inclined planes: every kind is checked against its own points
//! moved one by one in space, in all the planes and with all the transforms.

use super::*;
use cadcraft_geom::{Mat3, Mat4, PolyVertex, Vec2, Vec3};

/// Points on the object, in order: the start, the inside and the end of what it draws.
fn points(e: &Entity) -> Vec<Vec3> {
    let n = e.common.extrusion;
    match &e.kind {
        EntityKind::Circle(c) => {
            // A circle has no start: its centre, its axis and its radius say it all.
            vec![c.center, c.center + n * c.radius]
        }
        EntityKind::Arc(a) => a.sample_points_3d(n, 9),
        EntityKind::Ellipse(el) => el.sample_points_3d(n, 9),
        EntityKind::LwPolyline(p) => {
            let mut out = Vec::new();
            let count = p.vertices.len();
            for (i, v) in p.vertices.iter().enumerate() {
                out.push(Mat4::ocs_to_wcs(n, v.p.to3(p.elevation)));
                let next = p.vertices[(i + 1) % count].p;
                // The middle of the segment: `bulge` half chords to the right of the chord.
                let half = (next - v.p) * 0.5;
                let mid = v.p + half + Vec2::new(half.y, -half.x) * v.bulge;
                out.push(Mat4::ocs_to_wcs(n, mid.to3(p.elevation)));
            }
            out
        }
        EntityKind::Text(t) => {
            let (x, y, _) = Mat4::ocs_basis(n);
            let run = x * t.rotation.cos() + y * t.rotation.sin();
            vec![t.insert, t.insert + run * t.height, t.insert + n.cross(run) * t.height]
        }
        other => panic!("not in the zoo: {other:?}"),
    }
}

fn zoo(normal: Vec3) -> Vec<Entity> {
    let (x, y, _) = Mat4::ocs_basis(normal);
    let center = Vec3::new(3.0, -2.0, 5.0);
    let vertex = |x: f64, y: f64, bulge: f64| PolyVertex { p: Vec2::new(x, y), bulge, ..Default::default() };
    let pline = LwPolyline {
        vertices: vec![vertex(0.0, 0.0, 0.5), vertex(4.0, 1.0, 0.0), vertex(3.0, 6.0, -0.3)],
        elevation: 2.5,
        closed: true,
        const_width: 0.0,
        plinegen: false,
    };
    let kinds = [
        EntityKind::Circle(Circle { center, radius: 2.0 }),
        EntityKind::Arc(Arc { center, radius: 2.0, start: 0.3, end: 2.0 }),
        EntityKind::Ellipse(Ellipse { center, major: x * 3.0 + y, ratio: 0.4, start: 0.2, end: 2.5 }),
        EntityKind::LwPolyline(pline),
    ];
    kinds
        .into_iter()
        .map(|kind| {
            let mut e = Entity::new(Handle(1), kind);
            e.common.extrusion = normal;
            e
        })
        .collect()
}

fn planes() -> Vec<Vec3> {
    [Vec3::Z, -Vec3::Z, Vec3::X, -Vec3::Y, Vec3::new(1.0, 2.0, 3.0), Vec3::new(-0.2, 0.3, -1.0), Vec3::new(0.0, 0.01, 1.0)]
        .into_iter()
        .map(|n| n.normalized())
        .collect()
}

#[test]
fn text_turns_with_its_plane() {
    for normal in planes().into_iter().filter(|n| !n.near(-Vec3::Z, 1e-9)) {
        let text = Text {
            insert: Vec3::new(1.0, 2.0, 3.0),
            align_pt: None,
            height: 2.0,
            value: "A".into(),
            rotation: 0.4,
            width_factor: 1.0,
            oblique: 0.0,
            style: "Standard".into(),
            halign: HAlign::Left,
            valign: VAlign::Baseline,
        };
        let mut before = Entity::new(Handle(1), EntityKind::Text(text));
        before.common.extrusion = normal;
        let turn = Similarity::rotation(Vec3::ZERO, Vec3::X, 0.7);
        let mut after = before.clone();
        assert!(after.kind.transform_spatial(&mut after.common.extrusion, &turn));
        check("rotation", &before, &after, |p| turn.point(p));
        assert!(!after.kind.transform_spatial(&mut after.common.extrusion, &Similarity::reflection(Vec3::ZERO, Vec3::X)));
    }
}

/// Same points in the same order, or in the opposite one: turned over, an arc is described from
/// its other end.
fn assert_same(what: &str, got: &[Vec3], want: &[Vec3]) {
    let near = |a: &[Vec3], b: &[Vec3]| a.len() == b.len() && a.iter().zip(b).all(|(p, q)| p.near(*q, 1e-9));
    let reversed: Vec<Vec3> = want.iter().rev().copied().collect();
    assert!(near(got, want) || near(got, &reversed), "{what}:\n got {got:?}\nwant {want:?}");
}

fn check(what: &str, before: &Entity, after: &Entity, map: impl Fn(Vec3) -> Vec3) {
    let what = format!("{what} of {:?} in plane {:?}", before.kind, before.common.extrusion);
    if let (EntityKind::Circle(b), EntityKind::Circle(a)) = (&before.kind, &after.kind) {
        let n = before.common.extrusion;
        assert!(a.center.near(map(b.center), 1e-9), "{what}: centre {:?}", a.center);
        let axis = map(b.center + n * b.radius) - map(b.center);
        assert!((a.radius - axis.len()).abs() < 1e-9, "{what}: radius {}", a.radius);
        assert!(after.common.extrusion.cross(axis).len() < 1e-9 * axis.len().max(1.0), "{what}: axis {:?}", after.common.extrusion);
        return;
    }
    let want: Vec<Vec3> = points(before).into_iter().map(map).collect();
    assert_same(&what, &points(after), &want);
}

#[test]
fn spatial_transforms_carry_every_point() {
    let pivot = Vec3::new(1.0, 2.0, 7.0);
    let axes = [Vec3::X, Vec3::Z, Vec3::new(1.0, -1.0, 2.0).normalized()];
    for before in planes().into_iter().flat_map(zoo) {
        for axis in axes {
            let turn = Similarity::rotation(pivot, axis, 0.7);
            // Rodrigues' formula, written out again on purpose.
            let map = |p: Vec3| {
                let v = p - pivot;
                pivot + v * 0.7_f64.cos() + axis.cross(v) * 0.7_f64.sin() + axis * (axis.dot(v) * (1.0 - 0.7_f64.cos()))
            };
            let mut after = before.clone();
            assert!(after.kind.transform_spatial(&mut after.common.extrusion, &turn));
            check("rotation", &before, &after, map);

            let mirror = Similarity::reflection(pivot, axis);
            let mut after = before.clone();
            assert!(after.kind.transform_spatial(&mut after.common.extrusion, &mirror));
            check("reflection", &before, &after, |p| p - axis * (2.0 * (p - pivot).dot(axis)));
        }
    }
}

#[test]
fn half_turns_out_of_xy_come_back_to_the_default_plane() {
    for before in zoo(Vec3::Z) {
        let mut after = before.clone();
        assert!(after.kind.transform_spatial(&mut after.common.extrusion, &Similarity::rotation(Vec3::ZERO, Vec3::X, std::f64::consts::PI)));
        check("half turn", &before, &after, |p| Vec3::new(p.x, -p.y, -p.z));
        if !matches!(after.kind, EntityKind::Ellipse(_)) {
            assert_eq!(after.common.extrusion, Vec3::Z, "{:?}", before.kind);
        }
    }
}

#[test]
fn planar_transforms_move_and_scale_keep_inclined_shapes() {
    for before in planes().into_iter().filter(|n| !n.near(Vec3::Z, 1e-9)).flat_map(zoo) {
        let m = Mat3::scale_about(Vec2::ZERO, 2.0).then(Mat3::rotate_about(Vec2::new(1.0, 1.0), 0.6)).then(Mat3::translate(Vec2::new(5.0, -1.0)));
        let mut after = before.clone();
        after.transform_at(&m, 3.0);
        // About elevation 3, twice as high.
        let planar = |p: Vec3| m.apply(p.xy()).to3(3.0 + (p.z - 3.0) * 2.0);
        if before.kind.lies_off_xy(before.common.extrusion) {
            check("planar", &before, &after, planar);
        }

        let mirror = Mat3 { a: -1.0, b: 0.0, c: 0.0, d: 1.0, e: 8.0, f: 0.0 };
        let mut after = before.clone();
        after.transform(&mirror);
        if before.kind.lies_off_xy(before.common.extrusion) {
            check("planar mirror", &before, &after, |p| Vec3::new(8.0 - p.x, p.y, p.z));
        }

        let delta = Vec3::new(1.0, 2.0, -4.0);
        let mut after = before.clone();
        after.kind.translate_3d(delta, before.common.extrusion);
        check("move", &before, &after, |p| p + delta);

        let base = Vec3::new(1.0, 1.0, 9.0);
        let mut after = before.clone();
        after.kind.scale_3d(base, 3.0, before.common.extrusion);
        check("scale", &before, &after, |p| base + (p - base) * 3.0);
    }
}

#[test]
fn uneven_transforms_are_not_similarities() {
    assert!(Similarity::planar(&Mat3 { a: 2.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 }, 0.0).is_none());
    assert!(Similarity::planar(&Mat3 { a: 1.0, b: 0.0, c: 0.5, d: 1.0, e: 0.0, f: 0.0 }, 0.0).is_none());
    assert!(Similarity::planar(&Mat3 { a: 0.0, b: 0.0, c: 0.0, d: 0.0, e: 0.0, f: 0.0 }, 0.0).is_none());
    assert!(Similarity::planar(&Mat3 { a: f64::NAN, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 }, 0.0).is_none());
}
