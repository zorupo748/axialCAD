use cadcraft_doc::{EntityKind, Handle};
use cadcraft_engine::Session;
use cadcraft_geom::{UcsFrame, Vec2, Vec3};
use serde_json::json;

const TOL: f64 = 1e-6;

fn handle_of(v: &serde_json::Value) -> Handle {
    let hex = v["handle"]
        .as_str()
        .or_else(|| v["handles"].as_array().and_then(|a| a.first()).and_then(|x| x.as_str()))
        .unwrap_or_else(|| panic!("expected handle or handles in {v}"));
    Handle::parse_hex(hex).expect("valid handle")
}

fn plane_frames() -> Vec<(&'static str, UcsFrame)> {
    let tx = Vec3::new(1.0, 2.0, 1.0).normalized();
    let ty_raw = Vec3::new(-1.0, 1.0, 0.5);
    let tz = tx.cross(ty_raw).normalized();
    let ty = tz.cross(tx).normalized();

    vec![
        ("wcs_xy_z0", UcsFrame::world()),
        (
            "xy_z50",
            UcsFrame {
                origin: Vec3::new(0.0, 0.0, 50.0),
                x_axis: Vec3::X,
                y_axis: Vec3::Y,
                z_axis: Vec3::Z,
            },
        ),
        (
            "xz_plane",
            UcsFrame {
                origin: Vec3::ZERO,
                x_axis: Vec3::X,
                y_axis: Vec3::Z,
                z_axis: -Vec3::Y,
            },
        ),
        (
            "yz_plane",
            UcsFrame {
                origin: Vec3::ZERO,
                x_axis: Vec3::Y,
                y_axis: Vec3::Z,
                z_axis: Vec3::X,
            },
        ),
        (
            "tilted_displaced",
            UcsFrame {
                origin: Vec3::new(12.5, -7.25, 33.0),
                x_axis: tx,
                y_axis: ty,
                z_axis: tz,
            },
        ),
        (
            "negative_elevation",
            UcsFrame {
                origin: Vec3::new(0.0, 0.0, -42.5),
                x_axis: Vec3::X,
                y_axis: Vec3::Y,
                z_axis: Vec3::Z,
            },
        ),
    ]
}

fn draw_line_ucs(s: &mut Session, a: Vec2, b: Vec2) -> Handle {
    let res = s
        .execute(
            "line",
            &json!({ "points": [[a.x, a.y], [b.x, b.y]] }),
        )
        .expect("draw line");
    handle_of(&res)
}

fn dist_point_to_line_3d(p: Vec3, a: Vec3, b: Vec3) -> f64 {
    let ab = b - a;
    let ap = p - a;
    ap.cross(ab).len() / ab.len()
}

fn assert_circle_oracle(
    s: &Session,
    h: Handle,
    ucs: &UcsFrame,
    expected_local_center: Vec2,
    expected_radius: f64,
    tangent_lines_ucs: &[(Vec2, Vec2)],
    label: &str,
) {
    let e = s.doc().unwrap().entity(h).expect("circle entity");
    let EntityKind::Circle(ref c) = e.kind else {
        panic!("{label}: expected Circle");
    };

    let expected_center = ucs.to_world2(expected_local_center);
    assert!(
        c.center.near(expected_center, TOL),
        "{label}: center mismatch: got {:?}, expected {:?}",
        c.center,
        expected_center
    );
    assert!(
        (c.radius - expected_radius).abs() < TOL,
        "{label}: radius mismatch: got {}, expected {}",
        c.radius,
        expected_radius
    );
    assert!(
        e.common.extrusion.dot(ucs.z_axis).abs() > 1.0 - TOL,
        "{label}: extrusion {:?} not aligned with UCS z_axis {:?}",
        e.common.extrusion,
        ucs.z_axis
    );
    let plane_offset = (c.center - ucs.origin).dot(ucs.z_axis).abs();
    assert!(
        plane_offset < TOL,
        "{label}: circle center not coplanar with UCS (offset {plane_offset})"
    );

    for (i, (la, lb)) in tangent_lines_ucs.iter().enumerate() {
        let wa = ucs.to_world2(*la);
        let wb = ucs.to_world2(*lb);
        let d = dist_point_to_line_3d(c.center, wa, wb);
        assert!(
            (d - expected_radius).abs() < TOL,
            "{label}: tangency distance to line {i} is {d}, expected {expected_radius}"
        );
    }
}

#[test]
fn ttr_spatial_analytical_oracles_across_frames() {
    for (name, ucs) in plane_frames() {
        let mut s = Session::new();
        s.set_ucs(ucs).unwrap();

        let l1 = draw_line_ucs(&mut s, Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0));
        let l2 = draw_line_ucs(&mut s, Vec2::new(0.0, 0.0), Vec2::new(0.0, 10.0));

        let res = s
            .execute(
                "circle.ttr",
                &json!({
                    "h1": format!("{:X}", l1.0),
                    "p1": [2.0, 0.0],
                    "h2": format!("{:X}", l2.0),
                    "p2": [0.0, 2.0],
                    "radius": 2.0
                }),
            )
            .unwrap_or_else(|e| panic!("ttr {name} failed: {e}"));

        assert_circle_oracle(
            &s,
            handle_of(&res),
            &ucs,
            Vec2::new(2.0, 2.0),
            2.0,
            &[
                (Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0)),
                (Vec2::new(0.0, 0.0), Vec2::new(0.0, 10.0)),
            ],
            name,
        );
    }
}

#[test]
fn ttt_spatial_analytical_oracles_across_frames() {
    for (name, ucs) in plane_frames() {
        let mut s = Session::new();
        s.set_ucs(ucs).unwrap();

        // Right triangle (0,0), (6,0), (0,8) -> inscribed circle center (2,2), r=2.
        let l1 = draw_line_ucs(&mut s, Vec2::new(0.0, 0.0), Vec2::new(6.0, 0.0));
        let l2 = draw_line_ucs(&mut s, Vec2::new(6.0, 0.0), Vec2::new(0.0, 8.0));
        let l3 = draw_line_ucs(&mut s, Vec2::new(0.0, 8.0), Vec2::new(0.0, 0.0));

        let res = s
            .execute(
                "circle.ttt",
                &json!({
                    "h1": format!("{:X}", l1.0),
                    "p1": [2.0, 0.0],
                    "h2": format!("{:X}", l2.0),
                    "p2": [3.0, 4.0],
                    "h3": format!("{:X}", l3.0),
                    "p3": [0.0, 2.0]
                }),
            )
            .unwrap_or_else(|e| panic!("ttt {name} failed: {e}"));

        assert_circle_oracle(
            &s,
            handle_of(&res),
            &ucs,
            Vec2::new(2.0, 2.0),
            2.0,
            &[
                (Vec2::new(0.0, 0.0), Vec2::new(6.0, 0.0)),
                (Vec2::new(6.0, 0.0), Vec2::new(0.0, 8.0)),
                (Vec2::new(0.0, 8.0), Vec2::new(0.0, 0.0)),
            ],
            name,
        );
    }
}

#[test]
fn ttr_dxf_dwg_round_trip_and_undo_redo() {
    let (_, ucs) = plane_frames().into_iter().find(|(n, _)| *n == "tilted_displaced").unwrap();
    let mut s = Session::new();
    s.set_ucs(ucs).unwrap();

    let l1 = draw_line_ucs(&mut s, Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0));
    let l2 = draw_line_ucs(&mut s, Vec2::new(0.0, 0.0), Vec2::new(0.0, 10.0));

    let res = s
        .execute(
            "circle.ttr",
            &json!({
                "h1": format!("{:X}", l1.0),
                "p1": [2.0, 0.0],
                "h2": format!("{:X}", l2.0),
                "p2": [0.0, 2.0],
                "radius": 2.0
            }),
        )
        .expect("ttr tilted_displaced");
    let h = handle_of(&res);

    let expected_center = ucs.to_world2(Vec2::new(2.0, 2.0));

    for ext in ["test.dxf", "test.dwg"] {
        let bytes = cadcraft_io::write(s.doc().unwrap(), ext).expect("write");
        let reloaded = cadcraft_io::read(&bytes, ext).expect("read");
        let e = reloaded.entity(h).expect("reloaded circle");
        let EntityKind::Circle(ref c) = e.kind else {
            panic!("expected Circle after {ext} round-trip");
        };
        assert!(c.center.near(expected_center, TOL), "{ext}: center mismatch");
        assert!((c.radius - 2.0).abs() < TOL, "{ext}: radius mismatch");
        assert!(
            e.common.extrusion.dot(ucs.z_axis).abs() > 1.0 - TOL,
            "{ext}: extrusion mismatch"
        );
    }

    s.execute("undo", &json!({})).expect("undo");
    assert!(s.doc().unwrap().entity(h).is_none(), "circle should be removed after undo");

    s.execute("redo", &json!({})).expect("redo");
    assert!(s.doc().unwrap().entity(h).is_some(), "circle should be restored after redo");
}

#[test]
fn ttr_rejects_non_coplanar_and_impossible_tangency() {
    // Non-coplanar lines: one at Z=0, one at Z=10.
    let mut s = Session::new();
    let l1 = draw_line_ucs(&mut s, Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0));
    s.set_ucs(UcsFrame {
        origin: Vec3::new(0.0, 0.0, 10.0),
        x_axis: Vec3::X,
        y_axis: Vec3::Y,
        z_axis: Vec3::Z,
    })
    .unwrap();
    let l2 = draw_line_ucs(&mut s, Vec2::new(0.0, 0.0), Vec2::new(0.0, 10.0));

    let non_coplanar = s.execute(
        "circle.ttr",
        &json!({
            "h1": format!("{:X}", l1.0),
            "p1": [2.0, 0.0],
            "h2": format!("{:X}", l2.0),
            "p2": [0.0, 2.0],
            "radius": 2.0
        }),
    );
    assert!(non_coplanar.is_err(), "non-coplanar TTR must be rejected");

    // Impossible tangency: two parallel lines at distance 10 with radius 2.
    let mut s2 = Session::new();
    let p1 = draw_line_ucs(&mut s2, Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0));
    let p2 = draw_line_ucs(&mut s2, Vec2::new(0.0, 10.0), Vec2::new(10.0, 10.0));
    let impossible = s2.execute(
        "circle.ttr",
        &json!({
            "h1": format!("{:X}", p1.0),
            "p1": [5.0, 0.0],
            "h2": format!("{:X}", p2.0),
            "p2": [5.0, 10.0],
            "radius": 2.0
        }),
    );
    assert!(impossible.is_err(), "impossible TTR must be rejected");
}
