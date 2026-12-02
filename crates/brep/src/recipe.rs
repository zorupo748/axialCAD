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
use std::collections::HashMap;

pub use cadcraft_doc::solid3d::{BooleanKind, FeatureNode, FeatureOp, Recipe, SOLID3D_SCHEMA_VERSION, Solid3d, Solid3dStatus};

/// Trait to evaluate a parametric recipe into a concrete `BrepSolid`.
pub trait EvaluateRecipe {
    /// Evaluate the parametric recipe from scratch into an evaluated 3D B-Rep solid.
    fn evaluate(&self) -> Result<BrepSolid, BrepError>;
}

impl EvaluateRecipe for Recipe {
    fn evaluate(&self) -> Result<BrepSolid, BrepError> {
        if self.features.is_empty() {
            return Err(BrepError::InvalidGeometry("empty recipe cannot be evaluated".into()));
        }
        if !Solid3d::new(self.clone()).has_valid_recipe_references() {
            return Err(BrepError::InvalidGeometry("recipe contains invalid, duplicate, or disconnected feature references".into()));
        }

        let mut solids: HashMap<u64, BrepSolid> = HashMap::new();
        // Exact analytic `(center, radius)` for pure sphere nodes (both B-Rep and sub-kernel).
        let mut sphere_params: HashMap<u64, (Vec3, f64)> = HashMap::new();
        // Pure sphere nodes whose current radius is strictly below `MIN_BREP_SPHERE_RADIUS`.
        let mut subkernel_spheres: HashMap<u64, (Vec3, f64)> = HashMap::new();
        let mut last_id = None;

        for feature in &self.features {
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
                    solids.insert(feature.id, solid);
                }
                FeatureOp::Translation { target_id, delta } => {
                    if let Some(&(c, r)) = subkernel_spheres.get(target_id) {
                        if !delta.is_finite() {
                            return Err(BrepError::InvalidGeometry("translation delta must be finite".into()));
                        }
                        let next_c = c + *delta;
                        if !sphere_params_conditioned(next_c, r) {
                            return Err(BrepError::InvalidGeometry("translated sphere exceeds representable floating-point precision".into()));
                        }
                        sphere_params.insert(feature.id, (next_c, r));
                        subkernel_spheres.insert(feature.id, (next_c, r));
                    } else {
                        let target = solids
                            .get(target_id)
                            .ok_or_else(|| BrepError::InvalidGeometry(format!("translation target feature id {target_id} not found")))?;
                        let solid = target.translate(*delta)?;
                        solids.insert(feature.id, solid);
                        if let Some(&(c, r)) = sphere_params.get(target_id) {
                            let next_c = c + *delta;
                            if sphere_params_conditioned(next_c, r) {
                                sphere_params.insert(feature.id, (next_c, r));
                            }
                        }
                    }
                }
                FeatureOp::Rotation { target_id, origin, axis, angle } => {
                    if let Some(&(c, r)) = subkernel_spheres.get(target_id) {
                        if !origin.is_finite() || !axis.is_finite() || !angle.is_finite() {
                            return Err(BrepError::InvalidGeometry("rotation parameters must be finite".into()));
                        }
                        let axis_len = axis.len();
                        if !axis_len.is_finite() || axis_len <= 1e-12 {
                            return Err(BrepError::InvalidGeometry("rotation axis must be non-zero".into()));
                        }
                        let unit_axis = *axis * (1.0 / axis_len);
                        let eff = normalize_rotation_angle(*angle);
                        let next_c = rotate_point_around_axis(c, *origin, unit_axis, eff);
                        if !sphere_params_conditioned(next_c, r) {
                            return Err(BrepError::InvalidGeometry("rotated sphere exceeds representable floating-point precision".into()));
                        }
                        sphere_params.insert(feature.id, (next_c, r));
                        subkernel_spheres.insert(feature.id, (next_c, r));
                    } else {
                        let target = solids
                            .get(target_id)
                            .ok_or_else(|| BrepError::InvalidGeometry(format!("rotation target feature id {target_id} not found")))?;
                        let solid = target.rotate(*origin, *axis, *angle)?;
                        solids.insert(feature.id, solid);
                        if let Some(&(c, r)) = sphere_params.get(target_id) {
                            let axis_len = axis.len();
                            if axis_len.is_finite() && axis_len > 1e-12 {
                                let unit_axis = *axis * (1.0 / axis_len);
                                let next_c = rotate_point_around_axis(c, *origin, unit_axis, normalize_rotation_angle(*angle));
                                if sphere_params_conditioned(next_c, r) {
                                    sphere_params.insert(feature.id, (next_c, r));
                                }
                            }
                        }
                    }
                }
                FeatureOp::Scale { target_id, origin, factor } => {
                    if !origin.is_finite() || !factor.is_finite() || *factor <= 0.0 {
                        return Err(BrepError::InvalidGeometry("scale origin must be finite and factor strictly positive".into()));
                    }
                    if let Some(&(c, r)) = sphere_params.get(target_id) {
                        let next_c = scale_point_about(c, *origin, *factor);
                        let next_r = r * *factor;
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
                        let target = solids
                            .get(target_id)
                            .ok_or_else(|| BrepError::InvalidGeometry(format!("scale target feature id {target_id} not found")))?;
                        solids.insert(feature.id, target.scale(*origin, *factor)?);
                    }
                }
                FeatureOp::Mirror { target_id, origin, normal } => {
                    if let Some(&(c, r)) = subkernel_spheres.get(target_id) {
                        if !origin.is_finite() {
                            return Err(BrepError::InvalidGeometry("mirror origin must be finite".into()));
                        }
                        let unit_n =
                            normalize_mirror_normal(*normal).ok_or_else(|| BrepError::InvalidGeometry("mirror normal must be non-zero".into()))?;
                        let next_c = reflect_point_across_plane(c, *origin, unit_n);
                        if !sphere_params_conditioned(next_c, r) {
                            return Err(BrepError::InvalidGeometry("mirrored sphere exceeds representable floating-point precision".into()));
                        }
                        sphere_params.insert(feature.id, (next_c, r));
                        subkernel_spheres.insert(feature.id, (next_c, r));
                    } else {
                        let target = solids
                            .get(target_id)
                            .ok_or_else(|| BrepError::InvalidGeometry(format!("mirror target feature id {target_id} not found")))?;
                        let solid = target.mirror(*origin, *normal)?;
                        solids.insert(feature.id, solid);
                        if let Some(&(c, r)) = sphere_params.get(target_id)
                            && let Some(unit_n) = normalize_mirror_normal(*normal)
                        {
                            let next_c = reflect_point_across_plane(c, *origin, unit_n);
                            if sphere_params_conditioned(next_c, r) {
                                sphere_params.insert(feature.id, (next_c, r));
                            }
                        }
                    }
                }
            }
            last_id = Some(feature.id);
        }

        if let Some(&(_, r)) = last_id.and_then(|id| subkernel_spheres.get(&id)) {
            return Err(BrepError::InvalidGeometry(format!("sphere radius {r} is below B-Rep kernel minimum {MIN_BREP_SPHERE_RADIUS}")));
        }

        match last_id.and_then(|id| solids.remove(&id)) {
            Some(solid) => Ok(solid),
            None => Err(BrepError::InvalidGeometry("empty recipe cannot be evaluated".into())),
        }
    }
}

impl BrepSolid {
    /// Evaluate a parametric recipe from scratch into an evaluated 3D B-Rep solid.
    pub fn evaluate_recipe(recipe: &Recipe) -> Result<BrepSolid, BrepError> {
        recipe.evaluate()
    }

    /// Evaluate a 3D solid entity into an evaluated 3D B-Rep solid.
    pub fn evaluate_solid(solid: &Solid3d) -> Result<BrepSolid, BrepError> {
        solid.recipe.evaluate()
    }
}
