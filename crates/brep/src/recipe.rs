//! Parametric recipe / construction history contract.
//!
//! Separates the editable parametric intent (the recipe) from the evaluated
//! B-Rep solid and derived tessellations.

use crate::error::BrepError;
use crate::solid::{BrepSolid, SubtractOptions};
use cadcraft_doc::solid3d::{
    MIN_BREP_SPHERE_RADIUS, normalize_mirror_normal, normalize_rotation_angle, reflect_point_across_plane, rotate_point_around_axis,
    scale_point_about, sphere_params_conditioned,
};
use cadcraft_geom::Vec3;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

pub use cadcraft_doc::solid3d::{BooleanKind, FeatureNode, FeatureOp, Recipe, SOLID3D_SCHEMA_VERSION, Solid3d, Solid3dStatus};

const RECIPE_CACHE_CAPACITY: usize = 16;

fn recipe_cache() -> &'static Mutex<VecDeque<(String, BrepSolid)>> {
    static CACHE: OnceLock<Mutex<VecDeque<(String, BrepSolid)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(RECIPE_CACHE_CAPACITY)))
}

fn cache_contains(key: &str) -> bool {
    let Ok(guard) = recipe_cache().lock() else { return false };
    guard.iter().any(|(k, _)| k == key)
}

fn cache_get(key: &str) -> Option<BrepSolid> {
    let mut guard = recipe_cache().lock().ok()?;
    let pos = guard.iter().position(|(k, _)| k == key)?;
    let entry = guard.remove(pos)?;
    let solid = entry.1.clone();
    guard.push_back(entry);
    Some(solid)
}

fn cache_put(key: String, solid: BrepSolid) {
    let Ok(mut guard) = recipe_cache().lock() else { return };
    if let Some(pos) = guard.iter().position(|(k, _)| k == &key) {
        guard.remove(pos);
    } else if guard.len() >= RECIPE_CACHE_CAPACITY {
        guard.pop_front();
    }
    guard.push_back((key, solid));
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
}

/// Trait to evaluate a parametric recipe into a concrete `BrepSolid`.
pub trait EvaluateRecipe {
    /// Evaluate the parametric recipe from scratch into an evaluated 3D B-Rep solid.
    fn evaluate(&self) -> Result<BrepSolid, BrepError>;
}

fn evaluate_recipe_inner(recipe: &Recipe, cancel: Option<&AtomicBool>) -> Result<BrepSolid, BrepError> {
    if is_cancelled(cancel) {
        return Err(BrepError::Cancelled);
    }
    if recipe.features.is_empty() {
        return Err(BrepError::InvalidGeometry("empty recipe cannot be evaluated".into()));
    }
    if !Solid3d::new(recipe.clone()).has_valid_recipe_references() {
        return Err(BrepError::InvalidGeometry("recipe contains invalid, duplicate, or disconnected feature references".into()));
    }

    let has_boolean = recipe.features.iter().any(|f| matches!(f.op, FeatureOp::Boolean { .. }));
    let full_key = if has_boolean { serde_json::to_string(&recipe.features).ok() } else { None };
    if let Some(ref k) = full_key
        && let Some(cached) = cache_get(k)
    {
        return Ok(cached);
    }

    let mut solids: HashMap<u64, BrepSolid> = HashMap::new();
    // Exact analytic `(center, radius)` for pure sphere nodes (both B-Rep and sub-kernel).
    let mut sphere_params: HashMap<u64, (Vec3, f64)> = HashMap::new();
    // Pure sphere nodes whose current radius is strictly below `MIN_BREP_SPHERE_RADIUS`.
    let mut subkernel_spheres: HashMap<u64, (Vec3, f64)> = HashMap::new();
    let mut last_id = None;

    for (idx, feature) in recipe.features.iter().enumerate() {
        if is_cancelled(cancel) {
            return Err(BrepError::Cancelled);
        }
        match &feature.op {
            FeatureOp::Box { origin, size } => {
                solids.insert(feature.id, BrepSolid::box_dimensions(*origin, *size)?);
            }
            FeatureOp::Cylinder { center, radius, height, axis } => {
                solids.insert(feature.id, BrepSolid::cylinder(*center, *radius, *height, *axis)?);
            }
            FeatureOp::Sphere { center, radius } => {
                if !sphere_params_conditioned(*center, *radius) {
                    return Err(BrepError::InvalidGeometry(format!(
                        "sphere center {center:?} and radius {radius} exceed representable floating-point precision"
                    )));
                }
                sphere_params.insert(feature.id, (*center, *radius));
                if *radius < MIN_BREP_SPHERE_RADIUS {
                    subkernel_spheres.insert(feature.id, (*center, *radius));
                } else {
                    solids.insert(feature.id, BrepSolid::sphere(*center, *radius)?);
                }
            }
            FeatureOp::Extrusion { profile, direction } => {
                solids.insert(feature.id, BrepSolid::extrude(profile, *direction)?);
            }
            FeatureOp::Boolean { kind, target_id, tool_id, .. } => {
                if let Some(&(_, r)) = subkernel_spheres.get(target_id).or_else(|| subkernel_spheres.get(tool_id)) {
                    return Err(BrepError::InvalidGeometry(format!("sphere radius {r} is below B-Rep kernel minimum {MIN_BREP_SPHERE_RADIUS}")));
                }
                let prefix_key = recipe.features.get(..=idx).and_then(|prefix| serde_json::to_string(prefix).ok());
                if let Some(ref pk) = prefix_key
                    && let Some(cached) = cache_get(pk)
                {
                    solids.insert(feature.id, cached);
                } else {
                    if is_cancelled(cancel) {
                        return Err(BrepError::Cancelled);
                    }
                    let target = solids
                        .get(target_id)
                        .ok_or_else(|| BrepError::InvalidGeometry(format!("boolean target feature id {target_id} not found")))?;
                    let tool =
                        solids.get(tool_id).ok_or_else(|| BrepError::InvalidGeometry(format!("boolean tool feature id {tool_id} not found")))?;
                    let solid = match kind {
                        BooleanKind::Union => target.union(tool)?,
                        BooleanKind::Difference => target.subtract(tool, SubtractOptions::default())?,
                        BooleanKind::Intersection => target.intersect(tool)?,
                    };
                    if is_cancelled(cancel) {
                        return Err(BrepError::Cancelled);
                    }
                    if let Some(pk) = prefix_key {
                        cache_put(pk, solid.clone());
                    }
                    solids.insert(feature.id, solid);
                }
            }
            FeatureOp::Translation { target_id, delta } => {
                if let Some(&(c, r)) = sphere_params.get(target_id) {
                    if !delta.is_finite() {
                        return Err(BrepError::InvalidGeometry("translation delta must be finite".into()));
                    }
                    let next_c = c + *delta;
                    if !sphere_params_conditioned(next_c, r) {
                        return Err(BrepError::InvalidGeometry("translated sphere exceeds representable floating-point precision".into()));
                    }
                    if subkernel_spheres.contains_key(target_id) {
                        subkernel_spheres.insert(feature.id, (next_c, r));
                    } else {
                        let target = solids
                            .get(target_id)
                            .ok_or_else(|| BrepError::InvalidGeometry(format!("translation target feature id {target_id} not found")))?;
                        solids.insert(feature.id, target.translate(*delta)?);
                    }
                    sphere_params.insert(feature.id, (next_c, r));
                } else {
                    let target = solids
                        .get(target_id)
                        .ok_or_else(|| BrepError::InvalidGeometry(format!("translation target feature id {target_id} not found")))?;
                    solids.insert(feature.id, target.translate(*delta)?);
                }
            }
            FeatureOp::Rotation { target_id, origin, axis, angle } => {
                if let Some(&(c, r)) = sphere_params.get(target_id) {
                    if !origin.is_finite() || !axis.is_finite() || !angle.is_finite() {
                        return Err(BrepError::InvalidGeometry("rotation parameters must be finite".into()));
                    }
                    let axis_len = axis.len();
                    if !axis_len.is_finite() || axis_len <= 1e-12 {
                        return Err(BrepError::InvalidGeometry("rotation axis must be non-zero".into()));
                    }
                    let unit_axis = *axis * (1.0 / axis_len);
                    let eff = normalize_rotation_angle(*angle);
                    let next_c = if eff.abs() <= 1e-15 { c } else { rotate_point_around_axis(c, *origin, unit_axis, eff) };
                    if !sphere_params_conditioned(next_c, r) {
                        return Err(BrepError::InvalidGeometry("rotated sphere exceeds representable floating-point precision".into()));
                    }
                    if subkernel_spheres.contains_key(target_id) {
                        subkernel_spheres.insert(feature.id, (next_c, r));
                    } else {
                        let target = solids
                            .get(target_id)
                            .ok_or_else(|| BrepError::InvalidGeometry(format!("rotation target feature id {target_id} not found")))?;
                        solids.insert(feature.id, target.rotate(*origin, *axis, *angle)?);
                    }
                    sphere_params.insert(feature.id, (next_c, r));
                } else {
                    let target = solids
                        .get(target_id)
                        .ok_or_else(|| BrepError::InvalidGeometry(format!("rotation target feature id {target_id} not found")))?;
                    solids.insert(feature.id, target.rotate(*origin, *axis, *angle)?);
                }
            }
            FeatureOp::Scale { target_id, origin, factor } => {
                if !origin.is_finite() || !factor.is_finite() || *factor <= 0.0 {
                    return Err(BrepError::InvalidGeometry("scale origin must be finite and factor strictly positive".into()));
                }
                if let Some(&(c, r)) = sphere_params.get(target_id) {
                    let (next_c, next_r) =
                        if (*factor - 1.0).abs() <= 1e-15 { (c, r) } else { (scale_point_about(c, *origin, *factor), r * *factor) };
                    if !sphere_params_conditioned(next_c, next_r) {
                        return Err(BrepError::InvalidGeometry("scaled sphere exceeds representable floating-point precision".into()));
                    }
                    sphere_params.insert(feature.id, (next_c, next_r));
                    if next_r < MIN_BREP_SPHERE_RADIUS {
                        subkernel_spheres.insert(feature.id, (next_c, next_r));
                    } else if subkernel_spheres.contains_key(target_id) {
                        // Promote sub-kernel sphere into an exact B-Rep NURBS sphere.
                        solids.insert(feature.id, BrepSolid::sphere(next_c, next_r)?);
                    } else {
                        let target = solids
                            .get(target_id)
                            .ok_or_else(|| BrepError::InvalidGeometry(format!("scale target feature id {target_id} not found")))?;
                        solids.insert(feature.id, target.scale(*origin, *factor)?);
                    }
                } else {
                    let target =
                        solids.get(target_id).ok_or_else(|| BrepError::InvalidGeometry(format!("scale target feature id {target_id} not found")))?;
                    solids.insert(feature.id, target.scale(*origin, *factor)?);
                }
            }
            FeatureOp::Mirror { target_id, origin, normal } => {
                if let Some(&(c, r)) = sphere_params.get(target_id) {
                    if !origin.is_finite() {
                        return Err(BrepError::InvalidGeometry("mirror origin must be finite".into()));
                    }
                    let unit_n =
                        normalize_mirror_normal(*normal).ok_or_else(|| BrepError::InvalidGeometry("mirror normal must be non-zero".into()))?;
                    let next_c = reflect_point_across_plane(c, *origin, unit_n);
                    if !sphere_params_conditioned(next_c, r) {
                        return Err(BrepError::InvalidGeometry("mirrored sphere exceeds representable floating-point precision".into()));
                    }
                    if subkernel_spheres.contains_key(target_id) {
                        subkernel_spheres.insert(feature.id, (next_c, r));
                    } else {
                        let target = solids
                            .get(target_id)
                            .ok_or_else(|| BrepError::InvalidGeometry(format!("mirror target feature id {target_id} not found")))?;
                        solids.insert(feature.id, target.mirror(*origin, *normal)?);
                    }
                    sphere_params.insert(feature.id, (next_c, r));
                } else {
                    let target =
                        solids.get(target_id).ok_or_else(|| BrepError::InvalidGeometry(format!("mirror target feature id {target_id} not found")))?;
                    solids.insert(feature.id, target.mirror(*origin, *normal)?);
                }
            }
        }
        last_id = Some(feature.id);
    }

    if is_cancelled(cancel) {
        return Err(BrepError::Cancelled);
    }

    if let Some(&(_, r)) = last_id.and_then(|id| subkernel_spheres.get(&id)) {
        return Err(BrepError::InvalidGeometry(format!("sphere radius {r} is below B-Rep kernel minimum {MIN_BREP_SPHERE_RADIUS}")));
    }

    match last_id.and_then(|id| solids.remove(&id)) {
        Some(solid) => {
            if let Some(k) = full_key {
                cache_put(k, solid.clone());
            }
            Ok(solid)
        }
        None => Err(BrepError::InvalidGeometry("empty recipe cannot be evaluated".into())),
    }
}

impl EvaluateRecipe for Recipe {
    fn evaluate(&self) -> Result<BrepSolid, BrepError> {
        evaluate_recipe_inner(self, None)
    }
}

impl BrepSolid {
    /// Evaluate a parametric recipe from scratch into an evaluated 3D B-Rep solid.
    pub fn evaluate_recipe(recipe: &Recipe) -> Result<BrepSolid, BrepError> {
        evaluate_recipe_inner(recipe, None)
    }

    /// Evaluate a parametric recipe, checking `cancel` cooperatively between feature steps.
    ///
    /// Note: individual kernel calls inside `truck_shapeops` do not expose cooperative
    /// interruption hooks; if `cancel` is set while a boolean kernel call is already running,
    /// that call completes and its result is discarded without populating the LRU cache.
    pub fn evaluate_recipe_cancellable(recipe: &Recipe, cancel: &AtomicBool) -> Result<BrepSolid, BrepError> {
        evaluate_recipe_inner(recipe, Some(cancel))
    }

    /// Returns `true` when `recipe` contains at least one boolean feature whose full recipe or
    /// boolean prefix is not currently cached in the process-wide LRU cache.
    pub fn recipe_has_cold_boolean(recipe: &Recipe) -> bool {
        if !recipe.features.iter().any(|f| matches!(f.op, FeatureOp::Boolean { .. })) {
            return false;
        }
        if let Ok(full_key) = serde_json::to_string(&recipe.features)
            && cache_contains(&full_key)
        {
            return false;
        }
        for (idx, feature) in recipe.features.iter().enumerate() {
            if matches!(feature.op, FeatureOp::Boolean { .. }) {
                let cached = recipe.features.get(..=idx).and_then(|prefix| serde_json::to_string(prefix).ok()).is_some_and(|pk| cache_contains(&pk));
                if !cached {
                    return true;
                }
            }
        }
        false
    }

    /// Clear the process-wide evaluated boolean recipe LRU cache.
    pub fn clear_recipe_cache() {
        if let Ok(mut guard) = recipe_cache().lock() {
            guard.clear();
        }
    }

    /// Evaluate a 3D solid entity into an evaluated 3D B-Rep solid.
    pub fn evaluate_solid(solid: &Solid3d) -> Result<BrepSolid, BrepError> {
        evaluate_recipe_inner(&solid.recipe, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_subtract_recipe() -> Recipe {
        let mut r = Recipe::new();
        r.add_feature(1, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 10.0, 10.0) });
        r.add_feature(2, FeatureOp::Box { origin: Vec3::new(5.0, -1.0, -1.0), size: Vec3::new(10.0, 12.0, 12.0) });
        r.add_feature(3, FeatureOp::Boolean { kind: BooleanKind::Difference, target_id: 1, tool_id: 2, oversized: false });
        r
    }

    #[test]
    fn recipe_has_cold_boolean_tracks_cache_state() {
        let mut prim = Recipe::new();
        prim.add_feature(1, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(5.0, 5.0, 5.0) });
        assert!(!BrepSolid::recipe_has_cold_boolean(&prim));

        BrepSolid::clear_recipe_cache();
        let recipe = box_subtract_recipe();
        assert!(BrepSolid::recipe_has_cold_boolean(&recipe));

        let eval = BrepSolid::evaluate_recipe(&recipe);
        assert!(eval.is_ok());
        assert!(!BrepSolid::recipe_has_cold_boolean(&recipe));

        // A rigid transform appended after a cached boolean prefix reuses the warm prefix.
        let mut transformed = recipe.clone();
        transformed.add_feature(4, FeatureOp::Translation { target_id: 3, delta: Vec3::new(2.0, 0.0, 0.0) });
        assert!(!BrepSolid::recipe_has_cold_boolean(&transformed));

        BrepSolid::clear_recipe_cache();
        assert!(BrepSolid::recipe_has_cold_boolean(&recipe));
        assert!(BrepSolid::recipe_has_cold_boolean(&transformed));
    }

    #[test]
    fn evaluate_recipe_cancellable_stops_before_boolean_without_populating_cache() {
        BrepSolid::clear_recipe_cache();
        let recipe = box_subtract_recipe();
        let cancel = AtomicBool::new(true);
        let res = BrepSolid::evaluate_recipe_cancellable(&recipe, &cancel);
        assert!(matches!(res, Err(BrepError::Cancelled)));
        assert!(BrepSolid::recipe_has_cold_boolean(&recipe));
    }
}
