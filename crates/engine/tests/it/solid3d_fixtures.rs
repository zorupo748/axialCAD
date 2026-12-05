use cadcraft_doc::{Bounds3, EntityKind, FeatureOp, Handle, Recipe, Solid3d};
use cadcraft_engine::Session;
use cadcraft_geom::Vec3;
use serde_json::json;

pub(super) fn legacy_tiny_sphere(session: &mut Session) -> Handle {
    let center = Vec3::new(1e-9, 0.0, 0.0);
    let radius = 1e-10;
    let extent = Vec3::new(radius, radius, radius);
    let error = session.execute("solid.sphere", &json!({"center": [center.x, center.y, center.z], "radius": radius})).unwrap_err();
    assert!(error.to_string().contains("outside the kernel precision range"), "{error}");

    let mut recipe = Recipe::new();
    recipe.add_feature(1, FeatureOp::Sphere { center, radius });
    let faces = cadcraft_doc::solid3d::sphere_faces(center, radius, 16, 32);
    let solid = Solid3d::with_faces(recipe, Bounds3::new(center - extent, center + extent), faces);
    session.add_entity(EntityKind::Solid3d(solid)).expect("insert legacy sphere")
}
