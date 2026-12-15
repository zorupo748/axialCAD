//! Analytical precision & validation tests for ELLIPSE and SPLINE:
//! bounds, window/crossing/cursor selection, OSNAP (END, MID, CEN, QUA, INT),
//! and DXF/DWG roundtrip.

use cadcraft_doc::{EntityKind, Space, entity_bounds};
use cadcraft_engine::select;
use cadcraft_engine::snap::{self, mode};
use cadcraft_engine::Session;
use cadcraft_geom::{Bounds2, Vec2, Vec3};
use serde_json::json;

fn snap_at(s: &Session, p: Vec2, modes: u32) -> Option<(Vec2, u32)> {
    snap::osnap(s.doc().unwrap(), &Space::Model, p + Vec2::new(0.02, -0.015), 0.25, modes, None, false)
        .map(|h| (h.point, h.mode))
}

#[test]
fn ellipse_rotated_bounds_analytical_oracle() {
    let mut s = Session::new();
    let cx = 3.0_f64;
    let cy = -2.0_f64;
    let a = 5.0_f64;
    let ratio = 0.4_f64;
    let b = a * ratio;
    let phi = 0.6_f64; // ~34.4 deg
    let major = Vec2::new(a * phi.cos(), a * phi.sin());

    s.execute(
        "ellipse",
        &json!({
            "center": [cx, cy],
            "major": [major.x, major.y],
            "ratio": ratio
        }),
    )
    .unwrap();

    let d = s.doc().unwrap();
    let ent = d.model.iter().last().unwrap();
    let bounds = entity_bounds(d, ent, 0);

    // Analytical tight bounding box of a rotated ellipse:
    // half_x = sqrt((a*cos(phi))^2 + (b*sin(phi))^2)
    // half_y = sqrt((a*sin(phi))^2 + (b*cos(phi))^2)
    let half_x = ((a * phi.cos()).powi(2) + (b * phi.sin()).powi(2)).sqrt();
    let half_y = ((a * phi.sin()).powi(2) + (b * phi.cos()).powi(2)).sqrt();

    assert!((bounds.min.x - (cx - half_x)).abs() < 1e-9, "min.x: {} vs {}", bounds.min.x, cx - half_x);
    assert!((bounds.max.x - (cx + half_x)).abs() < 1e-9, "max.x: {} vs {}", bounds.max.x, cx + half_x);
    assert!((bounds.min.y - (cy - half_y)).abs() < 1e-9, "min.y: {} vs {}", bounds.min.y, cy - half_y);
    assert!((bounds.max.y - (cy + half_y)).abs() < 1e-9, "max.y: {} vs {}", bounds.max.y, cy + half_y);
}

#[test]
fn ellipse_selection_window_crossing_and_cursor() {
    let mut s = Session::new();
    let cx = 3.0_f64;
    let cy = -2.0_f64;
    let a = 5.0_f64;
    let ratio = 0.4_f64;
    let b = a * ratio;
    let phi = 0.6_f64;
    let major = Vec2::new(a * phi.cos(), a * phi.sin());

    s.execute(
        "ellipse",
        &json!({
            "center": [cx, cy],
            "major": [major.x, major.y],
            "ratio": ratio
        }),
    )
    .unwrap();

    let d = s.doc().unwrap();
    let ent = d.model.iter().last().unwrap();
    let half_x = ((a * phi.cos()).powi(2) + (b * phi.sin()).powi(2)).sqrt();
    let half_y = ((a * phi.sin()).powi(2) + (b * phi.cos()).powi(2)).sqrt();

    // Tightly enclosing window selects it.
    let tight = Bounds2::new(
        Vec2::new(cx - half_x - 0.01, cy - half_y - 0.01),
        Vec2::new(cx + half_x + 0.01, cy + half_y + 0.01),
    );
    assert_eq!(select::select_window(d, &Space::Model, tight, false).len(), 1);

    // Clipping right edge by 0.05 fails Window, succeeds Crossing.
    let clipped = Bounds2::new(
        Vec2::new(cx - half_x - 0.01, cy - half_y - 0.01),
        Vec2::new(cx + half_x - 0.05, cy + half_y + 0.01),
    );
    assert_eq!(select::select_window(d, &Space::Model, clipped, false).len(), 0);
    assert_eq!(select::select_window(d, &Space::Model, clipped, true).len(), 1);

    // Cursor pick on analytical curve point P(t)
    let t = 1.1_f64;
    let minor = major.perp() * ratio;
    let pt = Vec2::new(cx, cy) + major * t.cos() + minor * t.sin();
    let dist = select::entity_distance(d, ent, pt, 1e-4);
    assert!(dist < 1e-3, "expected curve hit, got dist={dist}");

    // Center is not on the curve
    let center_dist = select::entity_distance(d, ent, Vec2::new(cx, cy), 1e-4);
    assert!(center_dist > 1.5, "center should not hit curve, got dist={center_dist}");
}

#[test]
fn ellipse_osnap_center_quadrants_endpoints_and_intersection() {
    let mut s = Session::new();
    // Full rotated ellipse
    let cx = 2.0_f64;
    let cy = 1.0_f64;
    let major = Vec2::new(4.0, 3.0); // a = 5
    let ratio = 0.5_f64;
    let minor = major.perp() * ratio;

    s.execute(
        "ellipse",
        &json!({
            "center": [cx, cy],
            "major": [major.x, major.y],
            "ratio": ratio
        }),
    )
    .unwrap();

    // Center snap
    let (cen, k) = snap_at(&s, Vec2::new(cx, cy), mode::CEN).expect("CEN snap");
    assert_eq!(k, mode::CEN);
    assert!(cen.near(Vec2::new(cx, cy), 1e-9));

    // All 4 quadrants on full ellipse
    let center = Vec2::new(cx, cy);
    for q in [center + major, center - major, center + minor, center - minor] {
        let (pt, k) = snap_at(&s, q, mode::QUA).expect("QUA snap");
        assert_eq!(k, mode::QUA);
        assert!(pt.near(q, 1e-9), "expected {q:?}, got {pt:?}");
    }

    // Two intersecting axis-aligned ellipses: (x/4)^2 + (y/2)^2 = 1 and (x/2)^2 + (y/4)^2 = 1
    // Intersect at (±4/sqrt(5), ±4/sqrt(5))
    let mut s2 = Session::new();
    s2.execute("ellipse", &json!({ "center": [0.0, 0.0], "major": [4.0, 0.0], "ratio": 0.5 })).unwrap();
    s2.execute("ellipse", &json!({ "center": [0.0, 0.0], "major": [0.0, 4.0], "ratio": 0.5 })).unwrap();
    let ix = 4.0 / 5.0_f64.sqrt();
    let (int_pt, k) = snap_at(&s2, Vec2::new(ix, ix), mode::INT).expect("INT snap");
    assert_eq!(k, mode::INT);
    assert!(int_pt.near(Vec2::new(ix, ix), 1e-2), "expected ({ix}, {ix}), got {int_pt:?}");
}

#[test]
fn spline_analytical_bounds_selection_osnap_and_intersection() {
    let mut s = Session::new();
    // Cubic Bezier: P0=(0,0), P1=(0,4), P2=(4,4), P3=(4,0)
    // y(t) = 12*t*(1-t), max at t=0.5 is y=3.0 (control polygon reaches y=4.0).
    // x(t) = 12*(1-t)*t^2 + 4*t^3, monotonic on [0,1] from 0 to 4.
    s.execute(
        "spline",
        &json!({
            "control": [[0.0, 0.0], [0.0, 4.0], [4.0, 4.0], [4.0, 0.0]],
            "degree": 3
        }),
    )
    .unwrap();

    let d = s.doc().unwrap();
    let ent = d.model.iter().last().unwrap();
    let bounds = entity_bounds(d, ent, 0);

    // Bounds must be tight around y=3.0, NOT y=4.0
    assert!((bounds.min.x - 0.0).abs() < 1e-6);
    assert!((bounds.max.x - 4.0).abs() < 1e-6);
    assert!((bounds.min.y - 0.0).abs() < 1e-6);
    assert!(bounds.max.y >= 3.0 - 1e-3 && bounds.max.y <= 3.05, "expected tight max.y ~3.0, got {}", bounds.max.y);

    // Window selection: [0,4] x [0, 3.06] encloses the curve even though control points are at y=4
    let tight = Bounds2::new(Vec2::new(-0.01, -0.01), Vec2::new(4.01, 3.06));
    assert_eq!(select::select_window(d, &Space::Model, tight, false).len(), 1);

    // Clipping y=2.9 fails Window, succeeds Crossing
    let clipped = Bounds2::new(Vec2::new(-0.01, -0.01), Vec2::new(4.01, 2.9));
    assert_eq!(select::select_window(d, &Space::Model, clipped, false).len(), 0);
    assert_eq!(select::select_window(d, &Space::Model, clipped, true).len(), 1);

    // Cursor pick at apex (2.0, 3.0) hits, at control point (2.0, 4.0) misses
    assert!(select::entity_distance(d, ent, Vec2::new(2.0, 3.0), 1e-4) < 1e-3);
    assert!(select::entity_distance(d, ent, Vec2::new(2.0, 4.0), 1e-4) > 0.9);

    // OSNAP: END at (0,0) and (4,0), MID at (2.0, 3.0)
    let (e0, k0) = snap_at(&s, Vec2::new(0.0, 0.0), mode::END).expect("END 0");
    assert_eq!(k0, mode::END);
    assert!(e0.near(Vec2::ZERO, 1e-9));

    let (e1, k1) = snap_at(&s, Vec2::new(4.0, 0.0), mode::END).expect("END 1");
    assert_eq!(k1, mode::END);
    assert!(e1.near(Vec2::new(4.0, 0.0), 1e-9));

    let (mid, km) = snap_at(&s, Vec2::new(2.0, 3.0), mode::MID).expect("MID");
    assert_eq!(km, mode::MID);
    assert!(mid.near(Vec2::new(2.0, 3.0), 1e-4), "expected (2,3), got {mid:?}");

    // Intersection with horizontal line y = 2.25 -> t = 0.25 -> x = 0.625
    s.execute("line", &json!({ "points": [[0.0, 2.25], [4.0, 2.25]] })).unwrap();
    let (int_pt, ki) = snap_at(&s, Vec2::new(0.625, 2.25), mode::INT).expect("INT");
    assert_eq!(ki, mode::INT);
    assert!(int_pt.near(Vec2::new(0.625, 2.25), 1e-3), "expected (0.625, 2.25), got {int_pt:?}");
}

#[test]
fn ellipse_and_spline_dxf_dwg_roundtrip() {
    let mut s = Session::new();
    s.execute(
        "ellipse",
        &json!({
            "center": [1.5, -2.5],
            "major": [4.0, 3.0],
            "ratio": 0.6,
            "start_angle": 15.0,
            "end_angle": 210.0
        }),
    )
    .unwrap();
    s.execute(
        "spline",
        &json!({
            "control": [[0.0, 0.0], [1.0, 3.0], [3.0, 3.0], [4.0, 0.0]],
            "degree": 3
        }),
    )
    .unwrap();

    let d = s.doc().unwrap();

    // DXF roundtrip
    let dxf_bytes = cadcraft_io::write(d, "model.dxf").unwrap();
    let dxf_doc = cadcraft_io::read(&dxf_bytes, "model.dxf").unwrap();
    let mut has_ellipse = false;
    let mut has_spline = false;
    for ent in dxf_doc.model.iter() {
        match &ent.kind {
            EntityKind::Ellipse(e) => {
                has_ellipse = true;
                assert!(e.center.near(Vec3::new(1.5, -2.5, 0.0), 1e-6));
                assert!(e.major.near(Vec3::new(4.0, 3.0, 0.0), 1e-6));
                assert!((e.ratio - 0.6).abs() < 1e-6);
            }
            EntityKind::Spline(sp) => {
                has_spline = true;
                assert_eq!(sp.degree, 3);
                assert_eq!(sp.control.len(), 4);
                assert!(sp.eval(0.5).near(Vec2::new(2.0, 2.25), 1e-6));
            }
            _ => {}
        }
    }
    assert!(has_ellipse && has_spline);

    // DWG roundtrip
    let dwg_bytes = cadcraft_io::write(d, "model.dwg").unwrap();
    let dwg_doc = cadcraft_io::read(&dwg_bytes, "model.dwg").unwrap();
    let mut dwg_ellipse = false;
    let mut dwg_spline = false;
    for ent in dwg_doc.model.iter() {
        match &ent.kind {
            EntityKind::Ellipse(e) => {
                dwg_ellipse = true;
                assert!(e.center.near(Vec3::new(1.5, -2.5, 0.0), 1e-6));
                assert!(e.major.near(Vec3::new(4.0, 3.0, 0.0), 1e-6));
                assert!((e.ratio - 0.6).abs() < 1e-6);
            }
            EntityKind::Spline(sp) => {
                dwg_spline = true;
                assert_eq!(sp.degree, 3);
                assert_eq!(sp.control.len(), 4);
            }
            _ => {}
        }
    }
    assert!(dwg_ellipse && dwg_spline);
}
