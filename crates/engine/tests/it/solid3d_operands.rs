//! Operands of the solid commands, and solids whose recipe is long or not fully understood.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cadcraft_doc::{Bounds3, EntityKind, Handle, Solid3d, Solid3dStatus};
use cadcraft_engine::Session;
use cadcraft_geom::Vec3;
use serde_json::{Value, json};

fn solid(s: &mut Session, command: &str, params: Value) -> String {
    s.execute(command, &params).unwrap_or_else(|e| panic!("{command} {params}: {e}"))["handle"].as_str().unwrap().to_string()
}

fn cube(s: &mut Session, origin: [f64; 3], size: [f64; 3]) -> String {
    solid(s, "solid.box", json!({ "origin": origin, "size": size }))
}

fn volume(s: &mut Session, h: &str) -> f64 {
    s.execute("query.metrics", &json!({ "handle": h })).unwrap()["volume"].as_f64().unwrap()
}

fn get(s: &Session, h: &str) -> Solid3d {
    let EntityKind::Solid3d(solid) = &s.doc().unwrap().entity(Handle::parse_hex(h).unwrap()).unwrap().kind else { panic!("not a solid") };
    solid.clone()
}

fn on_occt() -> bool {
    cadcraft_engine::brep::kernel::backend_name() == "occt"
}

#[test]
fn subtract_removes_every_tool_and_undoes_in_one_step() {
    let mut s = Session::new();
    let plate = cube(&mut s, [0.0, 0.0, 0.0], [10.0, 10.0, 1.0]);
    let a = cube(&mut s, [1.0, 1.0, -1.0], [2.0, 2.0, 3.0]);
    let b = cube(&mut s, [6.0, 6.0, -1.0], [3.0, 3.0, 3.0]);
    let before = s.doc().unwrap().entity_count();
    let cut = solid(&mut s, "solid.subtract", json!({ "target": plate, "tools": [a, b], "delete_operands": true }));
    assert!((volume(&mut s, &cut) - 87.0).abs() < 1e-6, "{}", volume(&mut s, &cut));
    assert_eq!(s.doc().unwrap().entity_count(), before - 2);
    s.undo().unwrap();
    assert_eq!(s.doc().unwrap().entity_count(), before);

    let e = s.execute("solid.subtract", &json!({ "target": plate, "tools": [a, a] })).unwrap_err().to_string();
    assert!(e.contains("distinct"), "{e}");
}

#[test]
fn operands_on_a_locked_layer_are_not_deleted() {
    let mut s = Session::new();
    let target = cube(&mut s, [0.0; 3], [4.0; 3]);
    let tool = cube(&mut s, [1.0, 1.0, -1.0], [1.0, 1.0, 9.0]);
    s.execute("circle", &json!({ "center": [20, 0], "radius": 2 })).unwrap();
    let profile = s.doc().unwrap().model.iter().last().unwrap().handle;
    for h in [Handle::parse_hex(&tool).unwrap(), profile] {
        s.doc_mut().unwrap().modify_entity(h, |e| e.common.layer = "KEEP".into()).unwrap();
    }
    s.execute("layer.new", &json!({ "name": "KEEP" })).unwrap();
    s.execute("layer.set", &json!({ "name": "KEEP", "locked": true })).unwrap();
    let count = s.doc().unwrap().entity_count();
    let e = s.execute("solid.subtract", &json!({ "target": target, "tool": tool, "delete_operands": true })).unwrap_err().to_string();
    assert!(e.contains("locked"), "{e}");
    let e = s.execute("extrude", &json!({ "profile": profile.hex(), "height": 3, "delete_profile": true })).unwrap_err().to_string();
    assert!(e.contains("locked"), "{e}");
    assert_eq!(s.doc().unwrap().entity_count(), count);
    // Keeping them, both work.
    solid(&mut s, "solid.subtract", json!({ "target": target, "tool": tool }));
}

/// Truck could not cut with a sphere, and the transforms still refused any solid made with one.
#[test]
fn a_solid_cut_with_a_sphere_can_be_transformed() {
    if !on_occt() {
        return;
    }
    let mut s = Session::new();
    let block = cube(&mut s, [0.0; 3], [10.0; 3]);
    let ball = solid(&mut s, "solid.sphere", json!({ "center": [10, 10, 10], "radius": 3 }));
    let h = solid(&mut s, "solid.subtract", json!({ "target": block, "tool": ball, "delete_operands": true }));
    let expected = 1000.0 - 4.5 * std::f64::consts::PI;
    assert!((volume(&mut s, &h) - expected).abs() < 1e-6);
    s.execute("move", &json!({ "handles": [h], "from": [0, 0, 0], "to": [5, 0, 0] })).unwrap();
    s.execute("rotate", &json!({ "handles": [h], "base": [5, 0], "angle": 90 })).unwrap();
    s.execute("mirror", &json!({ "handles": [h], "p1": [5, 0], "p2": [5, 1], "erase": true })).unwrap();
    s.execute("scale", &json!({ "handles": [h], "base": [5, 0, 0], "factor": 2 })).unwrap();
    assert!((volume(&mut s, &h) - 8.0 * expected).abs() < 1e-5, "{}", volume(&mut s, &h));
    let bbox = get(&s, &h).bbox;
    assert!(bbox.min.near(Vec3::new(5.0, 0.0, 0.0), 1e-6) && bbox.max.near(Vec3::new(25.0, 20.0, 20.0), 1e-6), "{bbox:?}");
}

#[test]
fn a_profile_that_crosses_itself_is_refused() {
    let mut s = Session::new();
    s.execute("pline", &json!({ "vertices": [[0, 0], [4, 4], [4, 0], [0, 4]], "closed": true })).unwrap();
    let h = s.doc().unwrap().model.iter().last().unwrap().handle;
    let count = s.doc().unwrap().entity_count();
    assert!(s.execute("solid.extrude", &json!({ "profile": h.hex(), "height": 3 })).is_err());
    assert_eq!(s.doc().unwrap().entity_count(), count);
}

/// The display tolerance follows the size of the solid, so a big one is not cut into millions of
/// triangles nor a small one into a handful.
#[test]
fn display_meshes_have_a_size_that_does_not_depend_on_the_scale() {
    if !on_occt() {
        return;
    }
    let mut s = Session::new();
    let mut counts = Vec::new();
    for radius in [0.01, 1.0, 1e6] {
        let h = solid(&mut s, "solid.sphere", json!({ "center": [0, 0, 0], "radius": radius }));
        counts.push(get(&s, &h).faces.len());
    }
    assert!(counts.iter().all(|n| (100..100_000).contains(n)), "{counts:?}");
}

#[test]
fn a_solid_far_from_the_origin_keeps_its_shape() {
    // Truck refuses it: its caps are not flat to its tolerance there.
    if !on_occt() {
        return;
    }
    let mut s = Session::new();
    let far = 4_474_000.0;
    let h = solid(&mut s, "solid.cylinder", json!({ "center": [far, far, 0], "radius": 0.05, "height": 1 }));
    let mesh = get(&s, &h);
    let center = Vec3::new(far, far, 0.0);
    for f in &mesh.faces {
        for c in f.corners {
            let r = (c - center).xy().len();
            assert!(r < 1e-9 || (r - 0.05).abs() < 1e-6, "corner {c:?} is {r} from the axis");
        }
    }
}

#[test]
fn long_and_future_recipes_survive_dxf_and_dwg() {
    let mut s = Session::new();
    let first = cube(&mut s, [0.0; 3], [2.0; 3]);
    let second = cube(&mut s, [5.0, 0.0, 0.0], [2.0; 3]);
    let third = cube(&mut s, [9.0, 0.0, 0.0], [2.0; 3]);
    let set = |s: &mut Session, h: &str, solid: Solid3d| {
        s.doc_mut().unwrap().modify_entity(Handle::parse_hex(h).unwrap(), |e| e.kind = EntityKind::Solid3d(solid.clone())).unwrap();
    };
    // A long history: far more than one entity's XDATA holds.
    let mut long = get(&s, &first);
    let mut feature = long.recipe.features[0].clone();
    for id in 2..1200 {
        feature.id = id;
        long.recipe.features.push(feature.clone());
    }
    assert!(serde_json::to_string(&long.recipe).unwrap().len() > 40_000);
    set(&mut s, &first, long.clone());
    // One written by a later version, with an operation this one doesn't know.
    let future = r#"{"features":[{"id":1,"op":{"Loft":{"sections":[1,2,3],"name":"ñ → ü"}}}]}"#.to_string();
    let faces = get(&s, &second).faces;
    let bbox = Bounds3 { min: Vec3::new(5.0, 0.0, 0.0), max: Vec3::new(7.0, 2.0, 2.0) };
    set(&mut s, &second, Solid3d::from_saved(99, future.clone(), bbox, Solid3dStatus::Evaluated, faces));
    // One that has no mesh.
    let mut bare = get(&s, &third);
    bare.faces.clear();
    set(&mut s, &third, bare.clone());

    for name in ["a.dxf", "a.dwg"] {
        let mut doc = s.doc().unwrap().clone();
        // Twice: what was not understood must survive being saved again.
        for _ in 0..2 {
            doc = cadcraft_io::read(&cadcraft_io::write(&doc, name).unwrap(), name).unwrap();
        }
        let solids: Vec<&Solid3d> =
            doc.model.iter().filter_map(|e| if let EntityKind::Solid3d(solid) = &e.kind { Some(solid) } else { None }).collect();
        assert_eq!(solids.len(), 3, "{name}");
        assert_eq!(solids[0].recipe, long.recipe, "{name}");
        assert_eq!(solids[1].unread_recipe.as_deref(), Some(future.as_str()), "{name}");
        assert_eq!(solids[1].schema_version, 99, "{name}");
        assert_eq!(solids[2].recipe, bare.recipe, "{name}");
    }
}
