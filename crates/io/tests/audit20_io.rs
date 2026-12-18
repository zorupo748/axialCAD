use cadcraft_doc::{Common, Drawing, EntityKind, Line, Space};
use cadcraft_geom::Vec3;
fn cycle(ext: &str) {
    let mut d = Drawing::new_metric();
    let c = Common { name: Some("Pieza".into()), visible: false, ..Default::default() };
    let id = d.add(&Space::Model, c, EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::X })).unwrap();
    let bytes = cadcraft_io::write(&d, ext).unwrap();
    drop(d);
    let d = cadcraft_io::read(&bytes, ext).unwrap();
    let e = &d.model.iter().next().unwrap();
    assert_eq!((e.handle, e.common.visible, e.common.name.as_deref()), (id, false, Some("Pieza")));
}
#[test]
fn dxf() {
    cycle("modelo.dxf")
}
#[test]
fn dwg() {
    cycle("modelo.dwg")
}
