//! BOX typed or clicked: two corners and a height.
use cadcraft_engine::Session;

fn boxes(script: &[&str]) -> Vec<[f64; 6]> {
    let mut s = Session::new();
    for line in script {
        s.cmdline(line).unwrap();
    }
    assert!(s.current_prompt().is_none(), "BOX is still waiting for input");
    let space = s.space();
    let doc = s.doc().unwrap();
    doc.space(&space)
        .unwrap()
        .iter()
        .filter_map(|e| match &e.kind {
            cadcraft_doc::EntityKind::Solid3d(solid) => {
                let (a, b) = (solid.bbox.min, solid.bbox.max);
                Some([a.x, a.y, a.z, b.x, b.y, b.z])
            }
            _ => None,
        })
        .collect()
}

fn close(a: &[f64; 6], b: [f64; 6]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
}

#[test]
fn box_takes_two_corners_and_a_height() {
    let got = boxes(&["BOX", "0,0", "4,3", "2"]);
    assert_eq!(got.len(), 1);
    assert!(close(&got[0], [0.0, 0.0, 0.0, 4.0, 3.0, 2.0]), "{got:?}");
}

#[test]
fn box_corners_in_any_order_and_a_negative_height() {
    let got = boxes(&["BOX", "4,3", "0,0", "-2"]);
    assert!(close(&got[0], [0.0, 0.0, -2.0, 4.0, 3.0, 0.0]), "{got:?}");
}

#[test]
fn box_rejects_a_flat_base() {
    let mut s = Session::new();
    s.cmdline("BOX").unwrap();
    s.cmdline("0,0").unwrap();
    // Two corners on one line: refused, and BOX keeps asking for the opposite corner.
    let _ = s.cmdline("4,0");
    assert!(s.current_prompt().is_some_and(|p| p.message.contains("opposite corner")));
    s.cmdline("4,3").unwrap();
    assert!(s.current_prompt().is_some_and(|p| p.message.contains("height")));
}
