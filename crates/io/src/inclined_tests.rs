//! Arcs and text in inclined planes through DXF: the file stores them in the plane's own axes.

use cadcraft_doc::{Arc, Drawing, Entity, EntityKind, HAlign, Handle, Text, VAlign};
use cadcraft_geom::Vec3;

#[test]
fn arcs_in_any_plane_round_trip() {
    let planes = [Vec3::Z, Vec3::X, -Vec3::Y, Vec3::new(1.0, 2.0, 3.0), Vec3::new(0.3, -0.2, -1.0), -Vec3::Z];
    for normal in planes.map(|n| n.normalized()) {
        let mut d = Drawing::new_metric();
        let mut e = Entity::new(Handle(0x100), EntityKind::Arc(Arc { center: Vec3::new(3.0, -2.0, 5.0), radius: 2.0, start: 0.3, end: 2.0 }));
        e.common.extrusion = normal;
        let points = |e: &Entity| {
            let EntityKind::Arc(a) = &e.kind else { panic!("not an arc: {:?}", e.kind) };
            a.sample_points_3d(e.common.extrusion, 9)
        };
        let want = points(&e);
        d.model.push(e);
        for name in ["a.dxf", "a.dwg"] {
            let read = crate::read(&crate::write(&d, name).unwrap(), name).unwrap();
            let got = points(read.model.iter().next().unwrap());
            let same = |want: &[Vec3]| got.len() == want.len() && got.iter().zip(want).all(|(p, q)| p.near(*q, 1e-9));
            let reversed: Vec<Vec3> = want.iter().rev().copied().collect();
            assert!(same(&want) || same(&reversed), "{name}, plane {normal:?}:\n got {got:?}\nwant {want:?}");
        }
    }
}

#[test]
fn text_in_an_inclined_plane_round_trips() {
    for normal in [Vec3::X, -Vec3::Y, Vec3::new(1.0, 2.0, 3.0), Vec3::new(0.3, -0.2, -1.0)].map(|n| n.normalized()) {
        for halign in [HAlign::Left, HAlign::Center] {
            let point = Vec3::new(3.0, -2.0, 5.0);
            let text = Text {
                insert: point,
                align_pt: (halign == HAlign::Center).then_some(point),
                height: 2.0,
                value: "A".into(),
                rotation: 0.4,
                width_factor: 1.0,
                oblique: 0.0,
                style: "Standard".into(),
                halign,
                valign: VAlign::Baseline,
            };
            let mut d = Drawing::new_metric();
            let mut e = Entity::new(Handle(0x100), EntityKind::Text(text));
            e.common.extrusion = normal;
            d.model.push(e);
            let read = crate::read(&crate::write(&d, "a.dxf").unwrap(), "a.dxf").unwrap();
            let e = read.model.iter().next().unwrap();
            let EntityKind::Text(t) = &e.kind else { panic!("not a text: {:?}", e.kind) };
            assert!(e.common.extrusion.near(normal, 1e-9), "{:?}", e.common.extrusion);
            assert!(t.align_pt.unwrap_or(t.insert).near(point, 1e-9), "plane {normal:?}: {t:?}");
            assert!((t.rotation - 0.4).abs() < 1e-9);
        }
    }
}

/// Text drawn from below (a mirrored DXF text) is turned into readable text seen from above, and
/// then it must not claim to be seen from below too: a 3D view would mirror it again.
#[test]
fn text_drawn_from_below_is_read_in_the_default_plane() {
    let dxf = "0\nSECTION\n2\nENTITIES\n0\nTEXT\n8\n0\n10\n10.0\n20\n1.0\n40\n2.0\n1\nHi\n210\n0.0\n220\n0.0\n230\n-1.0\n0\nENDSEC\n0\nEOF\n";
    let d = crate::read(dxf.as_bytes(), "a.dxf").unwrap();
    let e = d.model.iter().next().unwrap();
    let EntityKind::Text(t) = &e.kind else { panic!("not a text: {:?}", e.kind) };
    assert_eq!(e.common.extrusion, Vec3::Z);
    assert_eq!((t.insert.x, t.halign), (-10.0, HAlign::Right));
}
