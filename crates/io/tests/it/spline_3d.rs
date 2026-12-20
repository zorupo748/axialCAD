//! Spatial (3D) SPLINEs keep the z of their control points, fit points and end tangents through
//! a DXF round-trip: before the 3D model they were flattened to z = 0 on read and on write
//! (BUG-008). The oracles are the file's own group values.

use cadcraft_doc::{Common, Drawing, EntityKind, Space};
use cadcraft_geom::{FitOptions, Spline, Vec3};

fn roundtrip(sp: &Spline) -> Spline {
    let mut d = Drawing::new_metric();
    d.add(&Space::Model, Common::default(), EntityKind::Spline(sp.clone())).unwrap();
    let bytes = cadcraft_io::write(&d, "a.dxf").unwrap();
    let back = cadcraft_io::read(&bytes, "a.dxf").unwrap();
    let Some(EntityKind::Spline(r)) = back.model.iter().map(|e| e.kind.clone()).next() else { panic!("no spline") };
    r
}

/// A spatial spline built from 3D control points keeps every coordinate exactly.
#[test]
fn spatial_control_points_survive_the_roundtrip() {
    let control = vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 5.0), Vec3::new(20.0, 10.0, 5.0), Vec3::new(30.0, 10.0, -5.0)];
    let sp = Spline::from_control(control.clone(), 3);
    assert!(!sp.is_planar());
    let r = roundtrip(&sp);
    assert_eq!(r.control, control, "control points keep their z");
    assert_eq!(r.degree, sp.degree);
    assert_eq!(r.knots, sp.knots);
    // The 2D projection is untouched.
    for i in 0..=20 {
        let t = i as f64 / 20.0;
        assert_eq!(r.eval(t), sp.eval(t));
    }
}

/// Fit points and end tangents keep their z too, and the fit data still rebuilds the curve.
#[test]
fn spatial_fit_data_survives_the_roundtrip() {
    let fit =
        [Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 5.0), Vec3::new(20.0, 10.0, 5.0), Vec3::new(30.0, 10.0, 0.0), Vec3::new(40.0, 0.0, -5.0)];
    let opts = FitOptions { start_tangent: Some(Vec3::new(0.0, 1.0, 0.5)), end_tangent: Some(Vec3::new(1.0, 0.0, -0.25)), ..FitOptions::default() };
    let sp = Spline::fit_with(&fit, false, opts);
    let r = roundtrip(&sp);
    assert_eq!(r.fit, fit, "fit points keep their z");
    assert_eq!(r.fit_opts.start_tangent, sp.fit_opts.start_tangent, "start tangent keeps its z");
    assert_eq!(r.fit_opts.end_tangent, sp.fit_opts.end_tangent, "end tangent keeps its z");
    // The curve still passes through the 3D fit points, at their chord-length parameters
    // (the default parametrisation; independent oracle computed here).
    let mut u = vec![0.0; fit.len()];
    for i in 1..fit.len() {
        u[i] = u[i - 1] + fit[i - 1].dist(fit[i]);
    }
    let total = *u.last().unwrap();
    for x in u.iter_mut() {
        *x /= total;
    }
    for (q, t) in fit.iter().zip(&u) {
        assert!(r.eval3(*t).near(*q, 1e-6), "fit point {q:?} at {t}: {:?}", r.eval3(*t));
    }
}

/// Reading a DXF that carries group 30 on the control points keeps those elevations.
#[test]
fn reading_a_spatial_spline_keeps_group_30() {
    let dxf = "0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nSPLINE\r\n8\r\n0\r\n100\r\nAcDbSpline\r\n70\r\n8\r\n71\r\n3\r\n72\r\n8\r\n73\r\n4\r\n74\r\n0\r\n40\r\n0.0\r\n40\r\n0.0\r\n40\r\n0.0\r\n40\r\n0.0\r\n40\r\n1.0\r\n40\r\n1.0\r\n40\r\n1.0\r\n40\r\n1.0\r\n10\r\n0.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n10\r\n10.0\r\n20\r\n0.0\r\n30\r\n5.0\r\n10\r\n20.0\r\n20\r\n0.0\r\n30\r\n5.0\r\n10\r\n30.0\r\n20\r\n0.0\r\n30\r\n0.0\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n";
    let d = cadcraft_io::read(dxf.as_bytes(), "b.dxf").unwrap();
    let Some(EntityKind::Spline(sp)) = d.model.iter().map(|e| e.kind.clone()).next() else { panic!("no spline") };
    assert!(sp.is_valid());
    assert!(!sp.is_planar());
    assert_eq!(sp.control[1].z, 5.0, "group 30 of control point 1");
    assert_eq!(sp.control[2].z, 5.0, "group 30 of control point 2");
    // And the round-trip writes them back.
    let r = roundtrip(&sp);
    assert_eq!(r.control[1].z, 5.0);
    assert_eq!(r.control[2].z, 5.0);
}
