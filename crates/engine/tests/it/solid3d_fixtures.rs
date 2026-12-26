use cadcraft_doc::{Bounds3, EntityKind, FeatureOp, Handle, Recipe, Solid3d};
use cadcraft_engine::Session;
use cadcraft_geom::Vec3;
use serde_json::json;

/// True when the process-wide kernel backend is OCCT (the desktop default).
/// Tests that encode Truck-specific limits, defects or mesh-proxy
/// representation branch on this: under OCCT the same operations must succeed
/// with exact kernel metrics instead.
pub(super) fn occt_active() -> bool {
    cadcraft_engine::brep::kernel::backend_name() == "occt"
}

pub(super) fn legacy_tiny_sphere(session: &mut Session) -> Handle {
    let center = Vec3::new(1e-9, 0.0, 0.0);
    let radius = 1e-10;
    let extent = Vec3::new(radius, radius, radius);
    let error = session.execute("solid.sphere", &json!({"center": [center.x, center.y, center.z], "radius": radius})).unwrap_err();
    let expected = if occt_active() { "smaller than the kernel can represent" } else { "outside the kernel precision range" };
    assert!(error.to_string().contains(expected), "{error}");

    let mut recipe = Recipe::new();
    recipe.add_feature(1, FeatureOp::Sphere { center, radius });
    let faces = cadcraft_doc::solid3d::sphere_faces(center, radius, 16, 32);
    let solid = Solid3d::with_faces(recipe, Bounds3::new(center - extent, center + extent), faces);
    session.add_entity(EntityKind::Solid3d(solid)).expect("insert legacy sphere")
}
