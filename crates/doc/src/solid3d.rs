//! Persistent 3D solid entity schema and parametric recipe contract.
//!
//! # Schema & Persistence Contract
//!
//! - **Schema Version**: Current persistent schema version is `SOLID3D_SCHEMA_VERSION = 1`.
//! - **Primitives & Operations**:
//!   - `Box { origin: Vec3, size: Vec3 }`: axis-aligned prismatic cuboid.
//!   - `Cylinder { center: Vec3, radius: f64, height: f64, axis: Vec3 }`: cylindrical solid.
//!   - `Extrusion { profile: Vec<Vec3>, direction: Vec3 }`: closed planar polygon swept linearly.
//!   - `Boolean { kind: BooleanKind, target_id: u64, tool_id: u64, oversized: bool }`: boolean operation.
//!   - `Translation { target_id: u64, delta: Vec3 }`: rigid translation of an antecedent solid.
//!   - `Rotation { target_id: u64, origin: Vec3, axis: Vec3, angle: f64 }`: rigid rotation (radians) of an antecedent solid around an axis through `origin`.
//!   - `Scale { target_id: u64, origin: Vec3, factor: f64 }`: uniform positive scaling of an antecedent solid about `origin`.
//!   - `Mirror { target_id: u64, origin: Vec3, normal: Vec3 }`: planar reflection of an antecedent solid across the plane `(origin, normal)`.
//! - **Cross-Operation References**:
//!   Each feature node carries a monotonically assigned `id: u64`. Operations that transform or
//!   combine features reference preceding features via `target_id` and `tool_id`.
//! - **Reconstruction**:
//!   Parametric evaluation executes the sequence in topological order (or sequential list order
//!   maintaining antecedent dependencies). An evaluated B-Rep solid is reconstructed at each step.
//! - **Evolution & Deprecation / Unsupported Versions**:
//!   If a file contains an unsupported schema version (`schema_version > SOLID3D_SCHEMA_VERSION`)
//!   or an unrecognized operation tag, the document preserves the raw structure and flags
//!   the entity status as `Solid3dStatus::Failed("unsupported schema version or operation")`
//!   instead of failing deserialization or panicking.

use cadcraft_geom::Vec3;
use serde::{Deserialize, Serialize};

/// Current persistent schema version for 3D solids.
pub const SOLID3D_SCHEMA_VERSION: u32 = 1;

/// Minimum sphere radius (in drawing units) evaluated through the B-Rep NURBS kernel (`100×` above
/// the kernel's `1e-6` geometric coincidence tolerance to prevent NURBS corner/edge collapse).
/// This is an axialCAD sphere-domain policy rather than a universal kernel tolerance: spheres
/// strictly smaller than this threshold (e.g. `r = 1e-10`) remain editable as outward-oriented mesh
/// proxies while returning an explicit typed error from B-Rep-only operations (`query.metrics`,
/// booleans, STL, STEP).
pub const MIN_BREP_SPHERE_RADIUS: f64 = 1e-4;

/// Type of boolean combination between 3D solids.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BooleanKind {
    /// Additive union of solid volumes.
    Union,
    /// Subtraction of tool solid volume from target solid volume.
    Difference,
    /// Intersection retaining only the shared solid volume.
    Intersection,
}

/// A 3D parametric feature or construction operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum FeatureOp {
    /// Prismatic rectangular cuboid.
    Box {
        /// Lower origin corner (x, y, z).
        origin: Vec3,
        /// Size extents along (dx, dy, dz).
        size: Vec3,
    },
    /// Cylindrical primitive.
    Cylinder {
        /// Center of the base face.
        center: Vec3,
        /// Radius of the circular cross-section.
        radius: f64,
        /// Extrusion height along axis.
        height: f64,
        /// Extrusion axis vector.
        axis: Vec3,
    },
    /// Spherical primitive.
    Sphere {
        /// Center of the sphere.
        center: Vec3,
        /// Radius of the sphere.
        radius: f64,
    },
    /// Linear sweep of a closed 2D/3D polygon.
    Extrusion {
        /// Closed boundary vertex sequence.
        profile: Vec<Vec3>,
        /// Extrusion direction and length vector.
        direction: Vec3,
    },
    /// Boolean combination of two antecedent features.
    Boolean {
        /// Kind of boolean combination.
        kind: BooleanKind,
        /// Identifier of the target solid.
        target_id: u64,
        /// Identifier of the tool solid.
        tool_id: u64,
        /// Whether tool oversizing was applied to prevent coplanar facet failures.
        oversized: bool,
    },
    /// Rigid body translation of an antecedent feature.
    Translation {
        /// Identifier of the target solid.
        target_id: u64,
        /// Displacement vector.
        delta: Vec3,
    },
    /// Rigid body rotation of an antecedent feature around a 3D axis through `origin`.
    Rotation {
        /// Identifier of the target solid.
        target_id: u64,
        /// Pivot point on the rotation axis (WCS).
        origin: Vec3,
        /// Rotation axis direction vector (unit vector).
        axis: Vec3,
        /// Rotation angle in radians (right-hand rule around `axis`).
        angle: f64,
    },
    /// Uniform positive scaling of an antecedent feature about a 3D base point `origin`.
    Scale {
        /// Identifier of the target solid.
        target_id: u64,
        /// Fixed base point of the uniform scaling (WCS).
        origin: Vec3,
        /// Strictly positive finite uniform scale factor.
        factor: f64,
    },
    /// Planar reflection (mirror) of an antecedent feature across the 3D plane passing through
    /// `origin` with unit normal `normal`.
    Mirror {
        /// Identifier of the target solid.
        target_id: u64,
        /// Reference point on the mirror plane (WCS).
        origin: Vec3,
        /// Plane normal vector (stored normalized to unit length).
        normal: Vec3,
    },
}

/// A node in the parametric feature tree.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeatureNode {
    /// Unique feature identifier within the recipe.
    pub id: u64,
    /// Operation definition.
    pub op: FeatureOp,
}

/// Parametric recipe representing the construction history of a 3D model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Recipe {
    /// Ordered sequence of feature operations.
    pub features: Vec<FeatureNode>,
}

impl Recipe {
    /// Create an empty recipe.
    pub fn new() -> Self {
        Recipe { features: Vec::new() }
    }

    /// Append a feature to the recipe.
    pub fn add_feature(&mut self, id: u64, op: FeatureOp) {
        self.features.push(FeatureNode { id, op });
    }

    /// Returns the maximum feature ID present, or 0 if empty.
    pub fn max_id(&self) -> u64 {
        self.features.iter().map(|f| f.id).max().unwrap_or(0)
    }

    /// Allocates the next sequential feature ID.
    pub fn next_id(&self) -> u64 {
        self.max_id().saturating_add(1)
    }

    /// Allocates the next strictly greater feature ID, or `None` on `u64::MAX` overflow.
    pub fn checked_next_id(&self) -> Option<u64> {
        self.max_id().checked_add(1)
    }
}

/// 3D axis-aligned bounding box.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bounds3 {
    /// Minimum corner (x, y, z).
    pub min: Vec3,
    /// Maximum corner (x, y, z).
    pub max: Vec3,
}

impl Default for Bounds3 {
    fn default() -> Self {
        Bounds3::EMPTY
    }
}

impl Bounds3 {
    /// An empty bounding box where `min > max`.
    pub const EMPTY: Bounds3 = Bounds3 {
        min: Vec3 { x: f64::INFINITY, y: f64::INFINITY, z: f64::INFINITY },
        max: Vec3 { x: f64::NEG_INFINITY, y: f64::NEG_INFINITY, z: f64::NEG_INFINITY },
    };

    /// Create from two opposite corners.
    pub fn new(a: Vec3, b: Vec3) -> Self {
        Bounds3 { min: Vec3::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z)), max: Vec3::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z)) }
    }

    /// True if the bounding box has non-negative volume.
    pub fn is_empty(&self) -> bool {
        !(self.min.x <= self.max.x && self.min.y <= self.max.y && self.min.z <= self.max.z)
    }

    /// True if the bounding box is non-empty and all six bounds are finite.
    pub fn is_finite(&self) -> bool {
        !self.is_empty() && self.min.is_finite() && self.max.is_finite()
    }

    /// Add a point to the bounding box.
    pub fn add_point(&mut self, p: Vec3) {
        if p.is_finite() {
            self.min.x = self.min.x.min(p.x);
            self.min.y = self.min.y.min(p.y);
            self.min.z = self.min.z.min(p.z);
            self.max.x = self.max.x.max(p.x);
            self.max.y = self.max.y.max(p.y);
            self.max.z = self.max.z.max(p.z);
        }
    }

    /// Union with another bounding box.
    pub fn union(&self, other: &Bounds3) -> Bounds3 {
        if self.is_empty() {
            *other
        } else if other.is_empty() {
            *self
        } else {
            Bounds3 {
                min: Vec3::new(self.min.x.min(other.min.x), self.min.y.min(other.min.y), self.min.z.min(other.min.z)),
                max: Vec3::new(self.max.x.max(other.max.x), self.max.y.max(other.max.y), self.max.z.max(other.max.z)),
            }
        }
    }

    /// Size extents (dx, dy, dz).
    pub fn size(&self) -> Vec3 {
        if self.is_empty() { Vec3::ZERO } else { self.max - self.min }
    }

    /// Center of the bounding box.
    pub fn center(&self) -> Vec3 {
        if self.is_empty() { Vec3::ZERO } else { (self.min + self.max) * 0.5 }
    }

    /// Eight corners of the 3D bounding box.
    pub fn corners(&self) -> [Vec3; 8] {
        [
            Vec3::new(self.min.x, self.min.y, self.min.z),
            Vec3::new(self.max.x, self.min.y, self.min.z),
            Vec3::new(self.min.x, self.max.y, self.min.z),
            Vec3::new(self.max.x, self.max.y, self.min.z),
            Vec3::new(self.min.x, self.min.y, self.max.z),
            Vec3::new(self.max.x, self.min.y, self.max.z),
            Vec3::new(self.min.x, self.max.y, self.max.z),
            Vec3::new(self.max.x, self.max.y, self.max.z),
        ]
    }
}

/// Evaluation and validity state of a 3D solid entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Solid3dStatus {
    /// Evaluated successfully and geometric representation is up to date.
    Evaluated,
    /// Pending evaluation (e.g. freshly deserialized or deferred).
    Pending,
    /// Evaluation failed with structured error reason.
    Failed(String),
}

/// Persistent 3D solid entity stored in the drawing database.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Solid3d {
    /// Persistence schema version.
    pub schema_version: u32,
    /// Parametric recipe / construction history.
    pub recipe: Recipe,
    /// 3D Axis-aligned bounding box.
    pub bbox: Bounds3,
    /// Current geometric evaluation status.
    pub status: Solid3dStatus,
    /// Cached 3DFACE triangulated mesh representation for standard rendering and DXF export.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faces: Vec<crate::Face3d>,
}

impl Solid3d {
    /// Create a new 3D solid entity from a parametric recipe.
    pub fn new(recipe: Recipe) -> Self {
        Solid3d { schema_version: SOLID3D_SCHEMA_VERSION, recipe, bbox: Bounds3::EMPTY, status: Solid3dStatus::Pending, faces: Vec::new() }
    }

    /// Create with an evaluated bounding box.
    pub fn with_bbox(recipe: Recipe, bbox: Bounds3) -> Self {
        Solid3d { schema_version: SOLID3D_SCHEMA_VERSION, recipe, bbox, status: Solid3dStatus::Evaluated, faces: Vec::new() }
    }

    /// Create with an evaluated bounding box and pre-computed mesh faces.
    pub fn with_faces(recipe: Recipe, bbox: Bounds3, faces: Vec<crate::Face3d>) -> Self {
        Solid3d { schema_version: SOLID3D_SCHEMA_VERSION, recipe, bbox, status: Solid3dStatus::Evaluated, faces }
    }

    /// Append a translation operation to the solid recipe and update the bounding box and faces.
    pub fn translate(&mut self, delta: Vec3) {
        let _ = self.try_translate(delta);
    }

    /// Append a translation operation to the solid recipe and update the bounding box and faces
    /// atomically. Returns `false` without mutating the solid if the recipe is invalid, `delta`
    /// is non-finite, feature IDs overflow, or any face collapses/overflows in floating point.
    pub fn try_translate(&mut self, delta: Vec3) -> bool {
        if !delta.is_finite() || !self.has_evaluable_recipe() {
            return false;
        }
        if delta.x == 0.0 && delta.y == 0.0 && delta.z == 0.0 {
            return true;
        }
        let Some(last_id) = self.recipe.features.last().map(|f| f.id) else {
            return false;
        };
        let Some(next_id) = self.recipe.checked_next_id() else {
            return false;
        };
        let mut next_faces = self.faces.clone();
        let mut next_bbox = Bounds3::EMPTY;
        if !next_faces.is_empty() {
            for (orig_f, f) in self.faces.iter().zip(next_faces.iter_mut()) {
                for corner in &mut f.corners {
                    let moved = *corner + delta;
                    if !moved.is_finite() {
                        return false;
                    }
                    *corner = moved;
                    next_bbox.add_point(moved);
                }
                if !face_edges_rigidly_preserved(orig_f, f) {
                    return false;
                }
            }
            if !next_bbox.is_finite() || !bounds_non_collapsed(&self.bbox, &next_bbox) {
                return false;
            }
        } else if !self.bbox.is_empty() {
            let min = self.bbox.min + delta;
            let max = self.bbox.max + delta;
            if !min.is_finite() || !max.is_finite() {
                return false;
            }
            next_bbox = Bounds3 { min, max };
            if !bounds_non_collapsed(&self.bbox, &next_bbox) {
                return false;
            }
        }
        self.recipe.add_feature(next_id, FeatureOp::Translation { target_id: last_id, delta });
        self.faces = next_faces;
        if !next_bbox.is_empty() {
            self.bbox = next_bbox;
        }
        true
    }

    /// Whether the recipe is non-empty, has strictly unique feature IDs, every antecedent feature
    /// reference points to an earlier feature ID, every feature is reachable from the final
    /// feature (no disconnected multi-root graphs), and primitive parameters are valid.
    pub fn has_valid_recipe_references(&self) -> bool {
        if self.recipe.features.is_empty() {
            return false;
        }
        let mut seen = std::collections::HashSet::with_capacity(self.recipe.features.len());
        let mut deps: std::collections::HashMap<u64, (Option<u64>, Option<u64>)> =
            std::collections::HashMap::with_capacity(self.recipe.features.len());
        for node in &self.recipe.features {
            let (valid, d1, d2) = match &node.op {
                FeatureOp::Box { .. } | FeatureOp::Cylinder { .. } | FeatureOp::Extrusion { .. } => (true, None, None),
                FeatureOp::Sphere { center, radius } => (center.is_finite() && radius.is_finite() && *radius > 0.0, None, None),
                FeatureOp::Translation { target_id, .. } | FeatureOp::Rotation { target_id, .. } => {
                    (seen.contains(target_id), Some(*target_id), None)
                }
                FeatureOp::Scale { target_id, origin, factor } => {
                    (seen.contains(target_id) && origin.is_finite() && factor.is_finite() && *factor > 0.0, Some(*target_id), None)
                }
                FeatureOp::Mirror { target_id, origin, normal } => {
                    (seen.contains(target_id) && origin.is_finite() && normalize_mirror_normal(*normal).is_some(), Some(*target_id), None)
                }
                FeatureOp::Boolean { target_id, tool_id, .. } => {
                    (seen.contains(target_id) && seen.contains(tool_id), Some(*target_id), Some(*tool_id))
                }
            };
            if !valid || !seen.insert(node.id) {
                return false;
            }
            deps.insert(node.id, (d1, d2));
        }

        // Verify all nodes are reachable from the final feature (rejects disconnected hybrid graphs
        // such as `[Sphere(1), Box(2)]` while allowing connected booleans `[Sphere(1), Box(2), Boolean(3)]`).
        let Some(last_id) = self.recipe.features.last().map(|f| f.id) else {
            return false;
        };
        let mut reachable = std::collections::HashSet::with_capacity(self.recipe.features.len());
        let mut stack = vec![last_id];
        while let Some(id) = stack.pop() {
            if reachable.insert(id)
                && let Some(&(d1, d2)) = deps.get(&id)
            {
                if let Some(a) = d1 {
                    stack.push(a);
                }
                if let Some(b) = d2 {
                    stack.push(b);
                }
            }
        }
        reachable.len() == self.recipe.features.len()
    }

    /// Whether this solid's recipe is a pure sphere transform chain (`Sphere` followed strictly by
    /// `Translation` / `Rotation` / `Scale` / `Mirror` targeting the preceding feature).
    pub fn is_sphere_transform_chain(&self) -> bool {
        if !self.has_valid_recipe_references() {
            return false;
        }
        let Some(first) = self.recipe.features.first() else {
            return false;
        };
        let FeatureOp::Sphere { center, radius } = first.op else {
            return false;
        };
        if !center.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return false;
        }
        let mut prev_id = first.id;
        for node in self.recipe.features.iter().skip(1) {
            match node.op {
                FeatureOp::Translation { target_id, .. } | FeatureOp::Rotation { target_id, .. } if target_id == prev_id => {
                    prev_id = node.id;
                }
                FeatureOp::Scale { target_id, origin, factor }
                    if target_id == prev_id && origin.is_finite() && factor.is_finite() && factor > 0.0 =>
                {
                    prev_id = node.id;
                }
                FeatureOp::Mirror { target_id, origin, normal }
                    if target_id == prev_id && origin.is_finite() && normalize_mirror_normal(normal).is_some() =>
                {
                    prev_id = node.id;
                }
                _ => return false,
            }
        }
        true
    }

    /// Whether this solid is a sub-kernel mesh-only sphere proxy (a pure sphere transform chain
    /// whose final evaluated radius is strictly smaller than [`MIN_BREP_SPHERE_RADIUS`]).
    /// Ordinary spheres (`radius >= MIN_BREP_SPHERE_RADIUS`) are evaluated through the exact B-Rep
    /// NURBS kernel instead.
    pub fn is_mesh_only_sphere(&self) -> bool {
        self.evaluated_sphere_params().is_some_and(|(_, radius)| radius < MIN_BREP_SPHERE_RADIUS)
    }

    /// Whether this solid's recipe is evaluated through the B-Rep kernel (including ordinary B-Rep
    /// spheres with `radius >= MIN_BREP_SPHERE_RADIUS` and booleans involving spheres).
    pub fn uses_brep_evaluation(&self) -> bool {
        if !self.has_valid_recipe_references() {
            return false;
        }
        if self.is_sphere_transform_chain() {
            return self.evaluated_sphere_params().is_some_and(|(_, radius)| radius >= MIN_BREP_SPHERE_RADIUS);
        }
        true
    }

    /// Whether this solid's recipe is supported by either B-Rep kernel evaluation or the
    /// sub-kernel sphere proxy pipeline.
    pub fn has_evaluable_recipe(&self) -> bool {
        self.uses_brep_evaluation() || self.is_mesh_only_sphere()
    }

    /// Append a rigid rotation around `(origin, axis)` by `angle` radians (right-hand rule)
    /// and update the cached mesh faces and bounding box atomically.
    ///
    /// Returns `false` without mutating the solid if the recipe is empty/invalid, if `origin`,
    /// `axis`, or `angle` is non-finite, if `axis` is degenerate, if feature IDs overflow, or if
    /// any rotated coordinate overflows or collapses due to floating-point precision loss.
    pub fn rotate(&mut self, origin: Vec3, axis: Vec3, angle: f64) -> bool {
        if !self.has_evaluable_recipe() {
            return false;
        }
        if !origin.is_finite() || !axis.is_finite() || !angle.is_finite() {
            return false;
        }
        let axis_len = axis.len();
        if !axis_len.is_finite() || axis_len <= 1e-12 {
            return false;
        }
        let eff_angle = normalize_rotation_angle(angle);
        if eff_angle.abs() <= 1e-15 {
            return true;
        }
        let Some(last_id) = self.recipe.features.last().map(|f| f.id) else {
            return false;
        };
        let Some(next_id) = self.recipe.checked_next_id() else {
            return false;
        };
        let unit_axis = axis * (1.0 / axis_len);

        let mut next_faces = self.faces.clone();
        let mut next_bbox = Bounds3::EMPTY;
        if !next_faces.is_empty() {
            for (orig_f, f) in self.faces.iter().zip(next_faces.iter_mut()) {
                for corner in &mut f.corners {
                    let rotated = rotate_point_around_axis(*corner, origin, unit_axis, eff_angle);
                    if !rotated.is_finite() {
                        return false;
                    }
                    *corner = rotated;
                    next_bbox.add_point(rotated);
                }
                if !face_edges_rigidly_preserved(orig_f, f) {
                    return false;
                }
            }
            if !next_bbox.is_finite() || !bounds_non_collapsed(&self.bbox, &next_bbox) {
                return false;
            }
        } else if !self.bbox.is_empty() {
            for corner in self.bbox.corners() {
                let rotated = rotate_point_around_axis(corner, origin, unit_axis, eff_angle);
                if !rotated.is_finite() {
                    return false;
                }
                next_bbox.add_point(rotated);
            }
            if !next_bbox.is_finite() || !bounds_non_collapsed(&self.bbox, &next_bbox) {
                return false;
            }
        }

        self.recipe.add_feature(next_id, FeatureOp::Rotation { target_id: last_id, origin, axis: unit_axis, angle: eff_angle });
        self.faces = next_faces;
        if !next_bbox.is_empty() {
            self.bbox = next_bbox;
        }
        true
    }

    /// Append a uniform positive scale about `origin` by `factor` (`q = origin + factor * (p - origin)`)
    /// and update the cached mesh faces and bounding box atomically.
    ///
    /// Returns `false` without mutating the solid if the recipe is empty/invalid, if `origin` or
    /// `factor` is non-finite, if `factor <= 0.0`, if feature IDs overflow, or if any scaled
    /// coordinate overflows, underflows, or collapses due to floating-point precision loss.
    pub fn scale(&mut self, origin: Vec3, factor: f64) -> bool {
        if !self.has_evaluable_recipe() {
            return false;
        }
        if !origin.is_finite() || !factor.is_finite() || factor <= 0.0 {
            return false;
        }
        if (factor - 1.0).abs() <= 1e-15 {
            return true;
        }
        let Some(last_id) = self.recipe.features.last().map(|f| f.id) else {
            return false;
        };
        let Some(next_id) = self.recipe.checked_next_id() else {
            return false;
        };

        let mut next_faces = self.faces.clone();
        let mut next_bbox = Bounds3::EMPTY;
        if !next_faces.is_empty() {
            let mut orig_face_bbox = Bounds3::EMPTY;
            for (orig_f, f) in self.faces.iter().zip(next_faces.iter_mut()) {
                for orig_c in &orig_f.corners {
                    orig_face_bbox.add_point(*orig_c);
                }
                for corner in &mut f.corners {
                    let scaled = scale_point_about(*corner, origin, factor);
                    if !scaled.is_finite() {
                        return false;
                    }
                    *corner = scaled;
                    next_bbox.add_point(scaled);
                }
                if !face_edges_scaled_proportionally(orig_f, f, factor) {
                    return false;
                }
            }
            if !next_bbox.is_finite() || !bounds_scaled_non_collapsed(&orig_face_bbox, &next_bbox, factor) {
                return false;
            }
        } else if !self.bbox.is_empty() {
            let min = scale_point_about(self.bbox.min, origin, factor);
            let max = scale_point_about(self.bbox.max, origin, factor);
            if !min.is_finite() || !max.is_finite() {
                return false;
            }
            next_bbox = Bounds3 { min, max };
            if !bounds_scaled_non_collapsed(&self.bbox, &next_bbox, factor) {
                return false;
            }
        }

        self.recipe.add_feature(next_id, FeatureOp::Scale { target_id: last_id, origin, factor });
        self.faces = next_faces;
        if !next_bbox.is_empty() {
            self.bbox = next_bbox;
        }
        true
    }

    /// Append a 3D planar reflection across the plane `(origin, normal)` and update the cached
    /// mesh faces (reversing face winding and remapping hidden-edge flags so outward orientation is
    /// preserved) and bounding box atomically.
    ///
    /// Returns `false` without mutating the solid if the recipe is empty/invalid, if `origin` or
    /// `normal` is non-finite or zero, if feature IDs overflow, or if any reflected coordinate
    /// overflows or collapses due to floating-point precision loss.
    pub fn mirror(&mut self, origin: Vec3, normal: Vec3) -> bool {
        if !self.has_evaluable_recipe() {
            return false;
        }
        if !origin.is_finite() {
            return false;
        }
        let Some(unit_normal) = normalize_mirror_normal(normal) else {
            return false;
        };
        let Some(last_id) = self.recipe.features.last().map(|f| f.id) else {
            return false;
        };
        let Some(next_id) = self.recipe.checked_next_id() else {
            return false;
        };

        // For pure sphere transform chains, evaluate the analytic recipe sphere parameters first so
        // preview and sub-kernel proxies repair legacy inward caches, mismatched-radius caches, and
        // incomplete face stubs cleanly while still enforcing ULP conditioning on the destination.
        if self.is_sphere_transform_chain() {
            let Some((orig_center, radius)) = self.evaluated_sphere_params() else {
                return false;
            };
            let new_center = reflect_point_across_plane(orig_center, origin, unit_normal);
            if !sphere_params_conditioned(new_center, radius) {
                return false;
            }
            let mut next_faces = Vec::with_capacity(self.faces.len());
            let mut kept_cache = !self.faces.is_empty();
            if kept_cache {
                for orig_f in &self.faces {
                    if let Some(reflected) = reflect_face3d(orig_f, origin, unit_normal) {
                        next_faces.push(reflected);
                    } else {
                        kept_cache = false;
                        break;
                    }
                }
            }
            if !kept_cache || !faces_are_outward_sphere(&next_faces, new_center, radius) {
                next_faces = sphere_faces(new_center, radius, 16, 32);
            }
            let mut next_bbox = Bounds3::EMPTY;
            for f in &next_faces {
                for c in &f.corners {
                    if !c.is_finite() {
                        return false;
                    }
                    next_bbox.add_point(*c);
                }
            }
            let span = next_bbox.size();
            if !next_bbox.is_finite() || !span.is_finite() || span.x <= 0.0 || span.y <= 0.0 || span.z <= 0.0 {
                return false;
            }
            self.recipe.add_feature(next_id, FeatureOp::Mirror { target_id: last_id, origin, normal: unit_normal });
            self.faces = next_faces;
            self.bbox = next_bbox;
            return true;
        }

        let mut next_faces = Vec::with_capacity(self.faces.len());
        let mut next_bbox = Bounds3::EMPTY;
        if !self.faces.is_empty() {
            let mut orig_face_bbox = Bounds3::EMPTY;
            for orig_f in &self.faces {
                for orig_c in &orig_f.corners {
                    orig_face_bbox.add_point(*orig_c);
                }
                let Some(reflected) = reflect_face3d(orig_f, origin, unit_normal) else {
                    return false;
                };
                for c in &reflected.corners {
                    next_bbox.add_point(*c);
                }
                next_faces.push(reflected);
            }
            if !next_bbox.is_finite() || !bounds_rigid_conditioned(&orig_face_bbox, &next_bbox) {
                return false;
            }
        } else if !self.bbox.is_empty() {
            for corner in self.bbox.corners() {
                let reflected = reflect_point_across_plane(corner, origin, unit_normal);
                if !reflected.is_finite() {
                    return false;
                }
                next_bbox.add_point(reflected);
            }
            if !next_bbox.is_finite() || !bounds_rigid_conditioned(&self.bbox, &next_bbox) {
                return false;
            }
        }

        self.recipe.add_feature(next_id, FeatureOp::Mirror { target_id: last_id, origin, normal: unit_normal });
        self.faces = next_faces;
        if !next_bbox.is_empty() {
            self.bbox = next_bbox;
        }
        true
    }

    /// If this solid is a pure sphere transform chain (`Sphere` followed strictly by
    /// `Translation` / `Rotation` / `Scale` / `Mirror`), analytically evaluate its current
    /// `(center, radius)` in WCS. Returns `None` for non-sphere recipes or on overflow/collapse.
    pub fn evaluated_sphere_params(&self) -> Option<(Vec3, f64)> {
        if !self.is_sphere_transform_chain() {
            return None;
        }
        let FeatureOp::Sphere { mut center, mut radius } = self.recipe.features.first()?.op else {
            return None;
        };
        if !sphere_params_conditioned(center, radius) {
            return None;
        }
        for node in self.recipe.features.iter().skip(1) {
            match node.op {
                FeatureOp::Translation { delta, .. } => {
                    if !delta.is_finite() {
                        return None;
                    }
                    center = center + delta;
                }
                FeatureOp::Rotation { origin, axis, angle, .. } => {
                    let axis_len = axis.len();
                    if !origin.is_finite() || !axis.is_finite() || !angle.is_finite() || !axis_len.is_finite() || axis_len <= 1e-12 {
                        return None;
                    }
                    let eff = normalize_rotation_angle(angle);
                    if eff.abs() > 1e-15 {
                        let unit_axis = axis * (1.0 / axis_len);
                        center = rotate_point_around_axis(center, origin, unit_axis, eff);
                    }
                }
                FeatureOp::Scale { origin, factor, .. } => {
                    if !origin.is_finite() || !factor.is_finite() || factor <= 0.0 {
                        return None;
                    }
                    if (factor - 1.0).abs() > 1e-15 {
                        center = scale_point_about(center, origin, factor);
                        radius *= factor;
                    }
                }
                FeatureOp::Mirror { origin, normal, .. } => {
                    let unit_normal = normalize_mirror_normal(normal)?;
                    if !origin.is_finite() {
                        return None;
                    }
                    center = reflect_point_across_plane(center, origin, unit_normal);
                }
                _ => return None,
            }
            if !sphere_params_conditioned(center, radius) {
                return None;
            }
        }
        Some((center, radius))
    }
}

/// Whether sphere `(center, radius)` is finite, strictly positive, and retains sufficient `f64`
/// ULP precision along every coordinate axis relative to the sphere's diameter `2 * radius`.
pub fn sphere_params_conditioned(center: Vec3, radius: f64) -> bool {
    if !center.is_finite() || !radius.is_finite() || radius < f64::MIN_POSITIVE {
        return false;
    }
    let diameter = 2.0 * radius;
    if !diameter.is_finite() || diameter < f64::MIN_POSITIVE {
        return false;
    }
    for coord in [center.x, center.y, center.z] {
        let max_mag = (coord.abs() + radius).max(coord.abs());
        if !max_mag.is_finite() || max_mag * f64::EPSILON > diameter * 1e-3 {
            return false;
        }
    }
    true
}

/// Verify that `faces` forms a valid, closed, manifold, outward-oriented sphere proxy matching
/// the exact recipe `(center, radius)` (rejecting legacy inward caches, degenerate polar quads,
/// mismatched-radius caches, and incomplete face subsets). All checks run in scale-invariant
/// normalized unit-sphere coordinates `(p - center) / radius` so tiny radii (e.g. `1e-10`) never
/// underflow.
pub fn faces_are_outward_sphere(faces: &[crate::Face3d], center: Vec3, radius: f64) -> bool {
    if faces.len() < 4 || !sphere_params_conditioned(center, radius) {
        return false;
    }
    let inv_r = 1.0 / radius;
    if !inv_r.is_finite() {
        return false;
    }

    let mut vertex_lut: std::collections::HashMap<(i64, i64, i64), usize> = std::collections::HashMap::new();
    let mut edge_counts: std::collections::HashMap<(usize, usize), usize> = std::collections::HashMap::new();
    let mut directed_edges: std::collections::HashSet<(usize, usize)> = std::collections::HashSet::new();
    let mut unit_vol = 0.0_f64;

    let quant = |u: Vec3| -> (i64, i64, i64) { ((u.x * 1e6).round() as i64, (u.y * 1e6).round() as i64, (u.z * 1e6).round() as i64) };
    let tri_signed_vol =
        |a: Vec3, b: Vec3, c: Vec3| -> f64 { (a.x * (b.y * c.z - b.z * c.y) - a.y * (b.x * c.z - b.z * c.x) + a.z * (b.x * c.y - b.y * c.x)) / 6.0 };

    for f in faces {
        let mut u = [Vec3::ZERO; 4];
        for (k, &p) in f.corners.iter().enumerate() {
            if !p.is_finite() {
                return false;
            }
            let q = (p - center) * inv_r;
            let r_norm = q.len();
            if !q.is_finite() || !r_norm.is_finite() || (r_norm - 1.0).abs() > 1e-3 {
                return false;
            }
            u[k] = q;
        }
        let [q0, q1, q2, q3] = u;
        if (q1 - q0).len() <= 1e-6 || (q2 - q1).len() <= 1e-6 || (q0 - q3).len() <= 1e-6 {
            return false;
        }
        let cross1 = (q1 - q0).cross(q2 - q0);
        let c1 = (q0 + q1 + q2) * (1.0 / 3.0);
        if !cross1.is_finite() || cross1.len() <= 1e-12 || cross1.dot(c1) <= 0.0 {
            return false;
        }
        unit_vol += tri_signed_vol(q0, q1, q2);

        let is_triangle = f.corners[2] == f.corners[3] || (q3 - q2).len() <= 1e-6;
        if !is_triangle {
            if (q0 - q2).len() <= 1e-6 {
                return false;
            }
            let cross2 = (q2 - q0).cross(q3 - q0);
            let c2 = (q0 + q2 + q3) * (1.0 / 3.0);
            if !cross2.is_finite() || cross2.len() <= 1e-12 || cross2.dot(c2) <= 0.0 {
                return false;
            }
            unit_vol += tri_signed_vol(q0, q2, q3);
        }

        let count = if is_triangle { 3 } else { 4 };
        let mut ids = [0usize; 4];
        for k in 0..count {
            let key = quant(u[k]);
            let next_id = vertex_lut.len();
            ids[k] = *vertex_lut.entry(key).or_insert(next_id);
        }
        for k in 0..count {
            let a = ids[k];
            let b = ids[(k + 1) % count];
            if a == b {
                return false;
            }
            let canon = if a < b { (a, b) } else { (b, a) };
            *edge_counts.entry(canon).or_insert(0) += 1;
            if !directed_edges.insert((a, b)) {
                return false;
            }
        }
    }

    if edge_counts.is_empty() || edge_counts.values().any(|&cnt| cnt != 2) {
        return false;
    }

    let unit_sphere_vol = (4.0 / 3.0) * std::f64::consts::PI;
    unit_vol.is_finite() && unit_vol >= unit_sphere_vol * 0.5 && unit_vol <= unit_sphere_vol * 1.05
}

/// Normalize a 3D mirror plane normal robustly across the full finite `f64` range (including very
/// large normals such as `(1e308, 0, 0)` and subnormal vectors where naive `normal.len()` would
/// overflow to `Inf` or underflow to `0.0`). Returns `None` for zero or non-finite normals.
pub fn normalize_mirror_normal(normal: Vec3) -> Option<Vec3> {
    if !normal.is_finite() {
        return None;
    }
    let max_abs = normal.x.abs().max(normal.y.abs()).max(normal.z.abs());
    if !max_abs.is_finite() || max_abs == 0.0 {
        return None;
    }
    let scaled = Vec3::new(normal.x / max_abs, normal.y / max_abs, normal.z / max_abs);
    let len = scaled.len();
    if !len.is_finite() || len == 0.0 {
        return None;
    }
    let unit = Vec3::new(scaled.x / len, scaled.y / len, scaled.z / len);
    (unit.is_finite() && (unit.len() - 1.0).abs() <= 1e-12).then_some(unit)
}

/// Reflect 3D point `p` across the plane passing through `origin` with unit normal `unit_normal`.
#[inline]
pub fn reflect_point_across_plane(p: Vec3, origin: Vec3, unit_normal: Vec3) -> Vec3 {
    let d = p - origin;
    let signed_dist = d.dot(unit_normal);
    p - unit_normal * (2.0 * signed_dist)
}

/// Reverse the corner winding of a `Face3d` in place while remapping `hidden_edges` so the exact
/// same physical edges remain hidden:
/// - Triangle `[a, b, c, c]` becomes `[a, c, b, b]` (edges: `0: a-b <-> 2: b-a`, `1: b-c` kept).
/// - Quad `[a, b, c, d]` becomes `[a, d, c, b]` (edges: `0 <-> 3`, `1 <-> 2`).
pub fn reverse_face3d_winding(f: &mut crate::Face3d) {
    let [a, b, c, d] = f.corners;
    let mut face_scale = 0.0_f64;
    for (p, q) in [(a, b), (b, c), (c, d), (d, a), (a, c), (b, d)] {
        let len = (p - q).len();
        if len.is_finite() && len > face_scale {
            face_scale = len;
        }
    }
    let is_triangle = c == d || (face_scale > 0.0 && (c - d).len() <= face_scale * 1e-12);
    let h = f.hidden_edges;
    let high_bits = h & !0x0F;
    if is_triangle {
        f.corners = [a, c, b, b];
        let e_ab = (h & 1) != 0;
        let e_bc = (h & 2) != 0;
        let e_ca = (h & (4 | 8)) != 0;
        let mut nh = high_bits;
        if e_ca {
            nh |= 1;
        }
        if e_bc {
            nh |= 2;
        }
        if e_ab {
            nh |= 4 | 8;
        }
        f.hidden_edges = nh;
    } else {
        f.corners = [a, d, c, b];
        let mut nh = high_bits;
        if (h & 8) != 0 {
            nh |= 1;
        }
        if (h & 4) != 0 {
            nh |= 2;
        }
        if (h & 2) != 0 {
            nh |= 4;
        }
        if (h & 1) != 0 {
            nh |= 8;
        }
        f.hidden_edges = nh;
    }
}

/// Reflect a `Face3d` across `(origin, unit_normal)`, verifying finiteness, rigid edge
/// preservation, and directional ULP conditioning before reversing its corner winding and
/// remapping `hidden_edges`.
pub fn reflect_face3d(orig: &crate::Face3d, origin: Vec3, unit_normal: Vec3) -> Option<crate::Face3d> {
    let mut reflected_same_order = orig.clone();
    for corner in &mut reflected_same_order.corners {
        let q = reflect_point_across_plane(*corner, origin, unit_normal);
        if !q.is_finite() {
            return None;
        }
        *corner = q;
    }
    if !face_edges_rigidly_preserved_conditioned(orig, &reflected_same_order) {
        return None;
    }
    reverse_face3d_winding(&mut reflected_same_order);
    Some(reflected_same_order)
}

/// Check that the directional `f64` ULP rounding error projected onto the edge `p -> q` does not
/// exceed `expected_len * 1e-3`. Unlike a global cross-axis bound, this allows exact reflections
/// of long thin plates (e.g. `1e12 × 100 × 0.01` across `x = 0`) while still rejecting reflections
/// that mix large coordinates into a thin dimension or place an edge at a far plane (e.g. `1e17`).
pub fn edge_ulp_conditioned(p: Vec3, q: Vec3, expected_len: f64) -> bool {
    if !p.is_finite() || !q.is_finite() || !expected_len.is_finite() || expected_len < f64::MIN_POSITIVE {
        return false;
    }
    let delta = q - p;
    let len = delta.len();
    if !len.is_finite() || len < f64::MIN_POSITIVE {
        return false;
    }
    let ux = (delta.x / len).abs();
    let uy = (delta.y / len).abs();
    let uz = (delta.z / len).abs();
    let mx = p.x.abs().max(q.x.abs());
    let my = p.y.abs().max(q.y.abs());
    let mz = p.z.abs().max(q.z.abs());
    let dir_ulp = (ux * mx + uy * my + uz * mz) * f64::EPSILON;
    dir_ulp.is_finite() && dir_ulp <= expected_len * 1e-3
}

/// Verify rigid edge preservation and per-edge directional ULP conditioning for a reflected face.
fn face_edges_rigidly_preserved_conditioned(orig: &crate::Face3d, moved: &crate::Face3d) -> bool {
    const PAIRS: [(usize, usize); 6] = [(0, 1), (1, 2), (2, 3), (3, 0), (0, 2), (1, 3)];
    let mut face_scale = 0.0_f64;
    for (i, j) in PAIRS {
        let d0 = (orig.corners[i] - orig.corners[j]).len();
        if d0.is_finite() && d0 > face_scale {
            face_scale = d0;
        }
    }
    let min_edge = face_scale * 1e-15;
    for (i, j) in PAIRS {
        let d0 = (orig.corners[i] - orig.corners[j]).len();
        let d1 = (moved.corners[i] - moved.corners[j]).len();
        if !d1.is_finite() {
            return false;
        }
        if d0 > min_edge && d0 >= f64::MIN_POSITIVE && ((d1 - d0).abs() > d0 * 1e-3 || !edge_ulp_conditioned(moved.corners[i], moved.corners[j], d0))
        {
            return false;
        }
    }
    true
}

/// Uniformly scale point `p` about `origin` by strictly positive `factor`.
#[inline]
pub fn scale_point_about(p: Vec3, origin: Vec3, factor: f64) -> Vec3 {
    origin + (p - origin) * factor
}

/// Verify that a rigid transform preserved every non-degenerate edge length of `orig` in `moved`
/// without floating-point precision collapse (e.g. far pivot at 1e17 collapsing a small solid),
/// while remaining scale-invariant for valid tiny solids (e.g. radius 1e-10).
fn face_edges_rigidly_preserved(orig: &crate::Face3d, moved: &crate::Face3d) -> bool {
    face_edges_scaled_proportionally(orig, moved, 1.0)
}

/// Verify that a uniform positive scaling by `factor` preserved every non-degenerate edge length
/// of `orig` scaled by `factor` in `moved`, rejecting overflow, underflow, and far-pivot collapse
/// while remaining scale-invariant for valid tiny solids.
fn face_edges_scaled_proportionally(orig: &crate::Face3d, moved: &crate::Face3d, factor: f64) -> bool {
    const PAIRS: [(usize, usize); 6] = [(0, 1), (1, 2), (2, 3), (3, 0), (0, 2), (1, 3)];
    let mut face_scale = 0.0_f64;
    for (i, j) in PAIRS {
        let d0 = (orig.corners[i] - orig.corners[j]).len();
        if d0.is_finite() && d0 > face_scale {
            face_scale = d0;
        }
    }
    let min_edge = face_scale * 1e-9;
    for (i, j) in PAIRS {
        let d0 = (orig.corners[i] - orig.corners[j]).len();
        let d1 = (moved.corners[i] - moved.corners[j]).len();
        if !d1.is_finite() {
            return false;
        }
        if d0 > min_edge {
            let expected = d0 * factor;
            if !expected.is_finite() || expected <= 0.0 || (d1 - expected).abs() > expected * 1e-3 {
                return false;
            }
        }
    }
    true
}

/// Verify that uniform positive scaling by `factor` scaled each positive AABB extent cleanly
/// without overflowing, underflowing, or collapsing to zero.
fn bounds_scaled_non_collapsed(orig: &Bounds3, next: &Bounds3, factor: f64) -> bool {
    if orig.is_empty() {
        return next.is_finite();
    }
    let s0 = orig.size();
    let s1 = next.size();
    if !s1.is_finite() {
        return false;
    }
    let max_coord_mag =
        next.min.x.abs().max(next.min.y.abs()).max(next.min.z.abs()).max(next.max.x.abs()).max(next.max.y.abs()).max(next.max.z.abs());
    for (a, b) in [(s0.x, s1.x), (s0.y, s1.y), (s0.z, s1.z)] {
        if a > 0.0 {
            let expected = a * factor;
            if !expected.is_finite() || expected < f64::MIN_POSITIVE || !b.is_finite() || b < f64::MIN_POSITIVE {
                return false;
            }
            if (b - expected).abs() > expected * 1e-2 || max_coord_mag * f64::EPSILON > expected * 1e-3 {
                return false;
            }
        }
    }
    true
}

/// Verify that a 3D solid with positive dimensions before a rigid transform did not collapse to a
/// zero-thickness plane or point after the transform, remaining scale-invariant for valid tiny solids.
fn bounds_non_collapsed(orig: &Bounds3, next: &Bounds3) -> bool {
    if orig.is_empty() {
        return next.is_finite();
    }
    let s0 = orig.size();
    let s1 = next.size();
    if !s1.is_finite() {
        return false;
    }
    let orig_min_span = s0.x.min(s0.y).min(s0.z);
    if orig_min_span > 0.0 {
        let next_min_span = s1.x.min(s1.y).min(s1.z);
        if !next_min_span.is_finite() || next_min_span <= 0.0 {
            return false;
        }
    }
    let orig_max_span = s0.x.max(s0.y).max(s0.z);
    if orig_max_span > 0.0 {
        let next_max_span = s1.x.max(s1.y).max(s1.z);
        // Under any 3D rigid transform, AABB max extent is at least orig_max_span / sqrt(3) (~0.577).
        if !next_max_span.is_finite() || next_max_span < orig_max_span * 0.25 {
            return false;
        }
    }
    true
}

/// Verify that a rigid transform preserved non-collapsed bounds AND that each positive output axis
/// extent retains enough `f64` ULP resolution relative to its own destination coordinate magnitude
/// (per-component conditioning so exact reflections of thin plates along an orthogonal axis pass).
fn bounds_rigid_conditioned(orig: &Bounds3, next: &Bounds3) -> bool {
    if !bounds_non_collapsed(orig, next) {
        return false;
    }
    if orig.is_empty() {
        return true;
    }
    let s1 = next.size();
    let per_axis = [
        (s1.x, next.min.x.abs().max(next.max.x.abs())),
        (s1.y, next.min.y.abs().max(next.max.y.abs())),
        (s1.z, next.min.z.abs().max(next.max.z.abs())),
    ];
    for (span, max_mag) in per_axis {
        if span > 0.0 && (!max_mag.is_finite() || max_mag * f64::EPSILON > span * 1e-3) {
            return false;
        }
    }
    true
}

/// Normalize a rotation angle (radians) modulo 2π into `(-π, π]`.
pub fn normalize_rotation_angle(angle: f64) -> f64 {
    let rem = angle.rem_euclid(std::f64::consts::TAU);
    if rem > std::f64::consts::PI { rem - std::f64::consts::TAU } else { rem }
}

/// Rotate point `p` around a unit axis passing through `origin` by `angle` radians (Rodrigues' formula).
pub fn rotate_point_around_axis(p: Vec3, origin: Vec3, unit_axis: Vec3, angle: f64) -> Vec3 {
    let v = p - origin;
    let (sin_a, cos_a) = angle.sin_cos();
    let k_cross_v = unit_axis.cross(v);
    let k_dot_v = unit_axis.dot(v);
    origin + v * cos_a + k_cross_v * sin_a + unit_axis * (k_dot_v * (1.0 - cos_a))
}

/// Generates a discrete tessellated mesh of outward-oriented quad and polar-triangle `Face3d`s
/// representing a sphere.
///
/// Discretization uses a standard UV-sphere subdivision with `lat_segments` latitude rows
/// and `lon_segments` longitude columns. Polar caps use standard 3DFACE triangle convention
/// (`corners[2] == corners[3]`) so every face has strictly positive area and outward normal.
pub fn sphere_faces(center: Vec3, radius: f64, lat_segments: usize, lon_segments: usize) -> Vec<crate::Face3d> {
    let mut faces = Vec::new();
    let lat_n = lat_segments.max(4);
    let lon_n = lon_segments.max(8);
    let north = center + Vec3::new(0.0, 0.0, radius);
    let south = center + Vec3::new(0.0, 0.0, -radius);
    for i in 0..lat_n {
        let theta0 = std::f64::consts::PI * (i as f64) / (lat_n as f64);
        let theta1 = std::f64::consts::PI * ((i + 1) as f64) / (lat_n as f64);
        let (sin_t0, cos_t0) = (theta0.sin(), theta0.cos());
        let (sin_t1, cos_t1) = (theta1.sin(), theta1.cos());
        for j in 0..lon_n {
            let next_j = (j + 1) % lon_n;
            let phi0 = std::f64::consts::TAU * (j as f64) / (lon_n as f64);
            let phi1 = std::f64::consts::TAU * (next_j as f64) / (lon_n as f64);
            let (sin_p0, cos_p0) = (phi0.sin(), phi0.cos());
            let (sin_p1, cos_p1) = (phi1.sin(), phi1.cos());

            if i == 0 {
                let p10 = center + Vec3::new(radius * sin_t1 * cos_p0, radius * sin_t1 * sin_p0, radius * cos_t1);
                let p11 = center + Vec3::new(radius * sin_t1 * cos_p1, radius * sin_t1 * sin_p1, radius * cos_t1);
                faces.push(crate::Face3d { corners: [north, p10, p11, p11], hidden_edges: 0 });
            } else if i + 1 == lat_n {
                let p00 = center + Vec3::new(radius * sin_t0 * cos_p0, radius * sin_t0 * sin_p0, radius * cos_t0);
                let p01 = center + Vec3::new(radius * sin_t0 * cos_p1, radius * sin_t0 * sin_p1, radius * cos_t0);
                faces.push(crate::Face3d { corners: [p00, south, p01, p01], hidden_edges: 0 });
            } else {
                let p00 = center + Vec3::new(radius * sin_t0 * cos_p0, radius * sin_t0 * sin_p0, radius * cos_t0);
                let p01 = center + Vec3::new(radius * sin_t0 * cos_p1, radius * sin_t0 * sin_p1, radius * cos_t0);
                let p11 = center + Vec3::new(radius * sin_t1 * cos_p1, radius * sin_t1 * sin_p1, radius * cos_t1);
                let p10 = center + Vec3::new(radius * sin_t1 * cos_p0, radius * sin_t1 * sin_p0, radius * cos_t1);
                faces.push(crate::Face3d { corners: [p00, p10, p11, p01], hidden_edges: 0 });
            }
        }
    }
    faces
}

/// Generates a discrete tessellated mesh of quad and triangle `Face3d`s representing a cylinder.
pub fn cylinder_faces(center: Vec3, radius: f64, height: f64, axis: Vec3, segments: usize) -> Vec<crate::Face3d> {
    let mut faces = Vec::new();
    let n = segments.max(8);
    let axis_unit = if axis.len() > 1e-9 { axis.normalized() } else { Vec3::Z };
    let u = if axis_unit.z.abs() < 0.9 { axis_unit.cross(Vec3::Z).normalized() } else { axis_unit.cross(Vec3::X).normalized() };
    let v = axis_unit.cross(u).normalized();
    let top_center = center + axis_unit * height;

    let mut circle_bottom = Vec::with_capacity(n);
    let mut circle_top = Vec::with_capacity(n);

    for i in 0..n {
        let angle = (i as f64) * std::f64::consts::TAU / (n as f64);
        let radial = (u * angle.cos() + v * angle.sin()) * radius;
        circle_bottom.push(center + radial);
        circle_top.push(top_center + radial);
    }

    // Lateral quad faces
    for i in 0..n {
        let next = (i + 1) % n;
        let p00 = circle_bottom[i];
        let p01 = circle_bottom[next];
        let p11 = circle_top[next];
        let p10 = circle_top[i];
        faces.push(crate::Face3d { corners: [p00, p01, p11, p10], hidden_edges: 0 });
    }

    // Bottom cap fan (outward normal = -axis_unit)
    for i in 0..n {
        let next = (i + 1) % n;
        faces.push(crate::Face3d { corners: [center, circle_bottom[next], circle_bottom[i], circle_bottom[i]], hidden_edges: 0 });
    }

    // Top cap fan (outward normal = +axis_unit)
    for i in 0..n {
        let next = (i + 1) % n;
        faces.push(crate::Face3d { corners: [top_center, circle_top[i], circle_top[next], circle_top[next]], hidden_edges: 0 });
    }

    faces
}
