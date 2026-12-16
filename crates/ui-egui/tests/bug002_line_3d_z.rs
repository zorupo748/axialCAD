//! Regression tests for BUG-002: LINE preserving Z coordinates across
//! typed coordinates, OSNAP on elevated endpoints, tilted UCS, and multi-segment sequences.

use cadcraft_engine::{
    Input, Session,
    doc::EntityKind,
    geom::{UcsFrame, Vec3},
};

fn last_line(s: &Session) -> (Vec3, Vec3) {
    let ent = s.doc().unwrap().model.iter().last().expect("expected line");
    let EntityKind::Line(l) = &ent.kind else { panic!("expected Line") };
    (l.a, l.b)
}

#[test]
fn bug002_line_3d_all_8_cases() {
    let mut s = Session::new();

    // 1. (0,0,0) -> (100,0,50)
    s.cmdline("LINE 0,0,0 100,0,50 ").unwrap();
    let (a, b) = last_line(&s);
    assert!(a.near(Vec3::new(0.0, 0.0, 0.0), 1e-6), "case 1 a={a:?}");
    assert!(b.near(Vec3::new(100.0, 0.0, 50.0), 1e-6), "case 1 b={b:?}");

    // 2. (0,0,50) -> (100,0,0)
    s.cmdline("LINE 0,0,50 100,0,0 ").unwrap();
    let (a, b) = last_line(&s);
    assert!(a.near(Vec3::new(0.0, 0.0, 50.0), 1e-6), "case 2 a={a:?}");
    assert!(b.near(Vec3::new(100.0, 0.0, 0.0), 1e-6), "case 2 b={b:?}");

    // 3. (0,0,0) -> (0,0,100)
    s.cmdline("LINE 0,0,0 0,0,100 ").unwrap();
    let (a, b) = last_line(&s);
    assert!(a.near(Vec3::new(0.0, 0.0, 0.0), 1e-6), "case 3 a={a:?}");
    assert!(b.near(Vec3::new(0.0, 0.0, 100.0), 1e-6), "case 3 b={b:?}");

    // 4. Two nonzero-Z points: (10,20,30) -> (40,50,80)
    s.cmdline("LINE 10,20,30 40,50,80 ").unwrap();
    let (a, b) = last_line(&s);
    assert!(a.near(Vec3::new(10.0, 20.0, 30.0), 1e-6), "case 4 a={a:?}");
    assert!(b.near(Vec3::new(40.0, 50.0, 80.0), 1e-6), "case 4 b={b:?}");

    // 5. Interactive Input::Point3 (simulating OSNAP onto elevated endpoint) from Z=0 to Z=50
    s.start("line").unwrap();
    s.input(Input::Point3(Vec3::new(0.0, 0.0, 0.0))).unwrap();
    s.input(Input::Point3(Vec3::new(100.0, 0.0, 50.0))).unwrap();
    s.input(Input::Enter).unwrap();
    let (a, b) = last_line(&s);
    assert!(a.near(Vec3::new(0.0, 0.0, 0.0), 1e-6), "case 5 a={a:?}");
    assert!(b.near(Vec3::new(100.0, 0.0, 50.0), 1e-6), "case 5 b={b:?}");

    // 6. Relative 3D coordinates: @10,20,30
    s.cmdline("LINE 5,5,5 @10,20,30 ").unwrap();
    let (a, b) = last_line(&s);
    assert!(a.near(Vec3::new(5.0, 5.0, 5.0), 1e-6), "case 6 a={a:?}");
    assert!(b.near(Vec3::new(15.0, 25.0, 35.0), 1e-6), "case 6 b={b:?}");

    // 7. Tilted UCS
    let z = Vec3::new(0.0, -1.0, 1.0).normalized();
    let x = Vec3::X;
    let y = z.cross(x).normalized();
    s.set_ucs(UcsFrame::new(Vec3::new(0.0, 0.0, 10.0), x, y, z)).unwrap();
    s.cmdline("LINE 0,0,0 10,0,20 ").unwrap();
    let (a, b) = last_line(&s);
    let exp_a = s.ucs().to_world(Vec3::new(0.0, 0.0, 0.0));
    let exp_b = s.ucs().to_world(Vec3::new(10.0, 0.0, 20.0));
    assert!(a.near(exp_a, 1e-6), "case 7 a={a:?} vs {exp_a:?}");
    assert!(b.near(exp_b, 1e-6), "case 7 b={b:?} vs {exp_b:?}");

    // 8. Multi-segment LINE at different heights
    s.set_ucs(UcsFrame::world()).unwrap();
    s.cmdline("LINE 0,0,0 10,0,20 10,10,40 0,10,0 ").unwrap();
    let (a, b) = last_line(&s);
    assert!(a.near(Vec3::new(10.0, 10.0, 40.0), 1e-6), "case 8 a={a:?}");
    assert!(b.near(Vec3::new(0.0, 10.0, 0.0), 1e-6), "case 8 b={b:?}");
}
