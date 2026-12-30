//! Evaluated B-Rep solid model with strict error handling and panicking protection.

use std::fs::File;
use std::io::Write;
use std::path::Path;

use cadcraft_geom::Vec3;
use truck_meshalgo::prelude::*;
use truck_modeling::cgmath::{Matrix4, Point3, Rad, Vector3, Vector4};
use truck_modeling::{Face, Wire, builder};
use truck_stepio::out::{StepDesign, StepDisplay, StepHeaderDescriptor, StepModel};

use crate::bounds::Bounds3;
use crate::error::BrepError;
use crate::mesh::TriangleMesh;
use crate::snapshot::BrepSnapshot;

/// Minimum safe chordal tolerance for meshing to prevent numerical divergence
/// in the Newton-Raphson intersection curve solver.
pub const MIN_SAFE_MESH_TOLERANCE: f64 = 0.01;

/// Options for boolean subtraction operations.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubtractOptions {
    /// Desired tolerance for boolean surface intersection.
    pub tolerance: f64,
}

impl Default for SubtractOptions {
    fn default() -> Self {
        SubtractOptions { tolerance: 0.05 }
    }
}

/// An evaluated 3D B-Rep solid body.
///
/// Encapsulates exact boundary representation (NURBS and analytical surfaces)
/// behind a pure CADCraft interface, completely hiding internal kernel types.
#[derive(Clone, Debug)]
pub struct BrepSolid {
    pub(crate) inner: truck_modeling::Solid,
    pub(crate) box_bounds: Option<Bounds3>,
}

impl BrepSolid {
    /// Create a box (cuboid) from an origin corner and extent vector.
    pub fn box_dimensions(origin: Vec3, size: Vec3) -> Result<Self, BrepError> {
        if !origin.is_finite() || !size.is_finite() || !(origin + size).is_finite() {
            return Err(BrepError::InvalidGeometry("origin and size must be finite".into()));
        }
        if size.x <= 1e-9 || size.y <= 1e-9 || size.z <= 1e-9 {
            return Err(BrepError::InvalidGeometry(format!(
                "box dimensions must be strictly positive, got size=({}, {}, {})",
                size.x, size.y, size.z
            )));
        }

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let v = builder::vertex(Point3::new(origin.x, origin.y, origin.z));
            let e = builder::tsweep(&v, Vector3::new(size.x, 0.0, 0.0));
            let f = builder::tsweep(&e, Vector3::new(0.0, size.y, 0.0));
            builder::tsweep(&f, Vector3::new(0.0, 0.0, size.z))
        }));

        match res {
            Ok(solid) => Ok(BrepSolid { inner: solid, box_bounds: Some(Bounds3::new(origin, origin + size)) }),
            Err(_) => Err(BrepError::KernelPanic("panic while constructing box".into())),
        }
    }

    /// Create a cylinder given center of base, radius, height, and axis vector.
    pub fn cylinder(center: Vec3, radius: f64, height: f64, axis: Vec3) -> Result<Self, BrepError> {
        if !center.is_finite() || !axis.is_finite() || !radius.is_finite() || !height.is_finite() {
            return Err(BrepError::InvalidGeometry("cylinder parameters must be finite".into()));
        }
        if radius <= 1e-9 {
            return Err(BrepError::InvalidGeometry(format!("radius must be positive, got {radius}")));
        }
        if height <= 1e-9 {
            return Err(BrepError::InvalidGeometry(format!("height must be positive, got {height}")));
        }
        if axis.len() <= 1e-9 {
            return Err(BrepError::InvalidGeometry("cylinder axis vector must be non-zero".into()));
        }

        let axis_unit = axis.normalized();
        // Compute an arbitrary orthogonal vector for the base radius vertex
        let perp = if axis_unit.z.abs() < 0.9 {
            axis_unit.cross(Vec3::new(0.0, 0.0, 1.0)).normalized()
        } else {
            axis_unit.cross(Vec3::new(1.0, 0.0, 0.0)).normalized()
        };

        let p_start = center + perp * radius;
        let p_center = center;
        let sweep_vec = axis_unit * height;

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let v = builder::vertex(Point3::new(p_start.x, p_start.y, p_start.z));
            let circle_wire = builder::rsweep(
                &v,
                Point3::new(p_center.x, p_center.y, p_center.z),
                Vector3::new(axis_unit.x, axis_unit.y, axis_unit.z),
                Rad(std::f64::consts::TAU),
                4,
            );
            let cap =
                builder::try_attach_plane(&[circle_wire]).map_err(|e| BrepError::InvalidGeometry(format!("failed to attach cylinder cap: {e:?}")))?;
            let solid = builder::tsweep(&cap, Vector3::new(sweep_vec.x, sweep_vec.y, sweep_vec.z));
            Ok(BrepSolid { inner: solid, box_bounds: None })
        }));

        match res {
            Ok(r) => r,
            Err(_) => Err(BrepError::KernelPanic("panic while constructing cylinder".into())),
        }
    }

    /// Rebuild an axis-aligned box with an exact circular hole when a cylindrical
    /// cutter covers its full thickness and meets at least one cap exactly.
    pub(crate) fn coplanar_through_bore(&self, center: Vec3, radius: f64, height: f64, direction: Vec3) -> Option<Result<Self, BrepError>> {
        let bounds = self.box_bounds?;
        let x = Vec3::new(1.0, 0.0, 0.0);
        let y = Vec3::new(0.0, 1.0, 0.0);
        let z = Vec3::new(0.0, 0.0, 1.0);
        let (u, v, axis) = match (direction.x != 0.0, direction.y != 0.0, direction.z != 0.0) {
            (true, false, false) => (y, z, x),
            (false, true, false) => (z, x, y),
            (false, false, true) => (x, y, z),
            _ => return None,
        };
        let start = center.dot(axis);
        let end = start + direction.dot(axis).signum() * height;
        let lo = bounds.min.dot(axis);
        let hi = bounds.max.dot(axis);
        let (tool_lo, tool_hi) = (start.min(end), start.max(end));
        if tool_lo > lo || tool_hi < hi || (tool_lo != lo && tool_hi != hi) {
            return None;
        }
        let interior = |basis: Vec3| {
            let lower = bounds.min.dot(basis);
            let upper = bounds.max.dot(basis);
            let at = center.dot(basis);
            let guard = truck_modeling::TOLERANCE.max(64.0 * f64::EPSILON * lower.abs().max(upper.abs()));
            at - lower - radius > guard && upper - at - radius > guard
        };
        if !interior(u) || !interior(v) {
            return None;
        }

        let du = u * bounds.size().dot(u);
        let dv = v * bounds.size().dot(v);
        let hole_center = center + axis * (lo - start);
        let point = |p: Vec3| Point3::new(p.x, p.y, p.z);
        let vector = |p: Vec3| Vector3::new(p.x, p.y, p.z);
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let origin = bounds.min;
            let [a, b, c, d] = [origin, origin + du, origin + du + dv, origin + dv].map(|p| builder::vertex(point(p)));
            let outer = Wire::from_iter([builder::line(&a, &b), builder::line(&b, &c), builder::line(&c, &d), builder::line(&d, &a)]);
            let edge_point = builder::vertex(point(hole_center + u * radius));
            let hole = builder::rsweep(&edge_point, point(hole_center), vector(axis), Rad(std::f64::consts::TAU), 4);
            let section: Face = builder::try_attach_plane(&[outer, hole.inverse()])
                .map_err(|error| BrepError::InvalidGeometry(format!("invalid through-bore section: {error:?}")))?;
            Ok(Self { inner: builder::tsweep(&section, vector(axis * (hi - lo))), box_bounds: None })
        }));
        Some(built.map_err(|_| BrepError::KernelPanic("panic while constructing the exact through bore".into())).and_then(|result| result))
    }

    /// Construct a sphere with six rational surface patches.
    pub fn sphere(center: Vec3, radius: f64) -> Result<Self, BrepError> {
        if !center.is_finite()
            || !radius.is_finite()
            || radius <= 1e-9
            || [center.x, center.y, center.z].iter().any(|c| {
                let extent = c.abs() + radius;
                !extent.is_finite() || extent * f64::EPSILON > radius * 1e-3
            })
        {
            return Err(BrepError::InvalidGeometry("sphere radius or location is outside the kernel precision range".into()));
        }
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::sphere::build_exact_nurbs_cubed_sphere(center, radius)))
            .map_err(|_| BrepError::KernelPanic("panic while constructing B-Rep sphere".into()))?
    }

    /// Extrude a closed 3D polygon profile along a direction vector.
    pub fn extrude(points: &[Vec3], direction: Vec3) -> Result<Self, BrepError> {
        if points.len() < 3 {
            return Err(BrepError::InvalidGeometry(format!("extrusion profile requires at least 3 vertices, got {}", points.len())));
        }
        if !direction.is_finite() || direction.len() <= 1e-9 {
            return Err(BrepError::InvalidGeometry("extrusion direction must be non-zero and finite".into()));
        }
        for (i, p) in points.iter().enumerate() {
            if !p.is_finite() {
                return Err(BrepError::InvalidGeometry(format!("vertex {i} is not finite: {p:?}")));
            }
        }

        // 1. Compute Newell's polygon normal
        let n = points.len();
        let mut normal = Vec3::ZERO;
        for i in 0..n {
            let p0 = match points.get(i) {
                Some(p) => *p,
                None => continue,
            };
            let p1 = match points.get((i.saturating_add(1)) % n) {
                Some(p) => *p,
                None => continue,
            };
            normal.x += (p0.y - p1.y) * (p0.z + p1.z);
            normal.y += (p0.z - p1.z) * (p0.x + p1.x);
            normal.z += (p0.x - p1.x) * (p0.y + p1.y);
        }
        let normal_len = normal.len();
        if normal_len <= 1e-9 {
            return Err(BrepError::InvalidGeometry("extrusion profile has degenerate zero area or collinear vertices".into()));
        }
        let unit_normal = normal.normalized();

        // 2. Verify all vertices are coplanar with the polygon plane
        let p_base = match points.first() {
            Some(p) => *p,
            None => return Err(BrepError::InvalidGeometry("empty profile".into())),
        };
        for (i, p) in points.iter().enumerate() {
            let dist = (*p - p_base).dot(unit_normal).abs();
            if dist > 1e-4 {
                return Err(BrepError::InvalidGeometry(format!("vertex {i} is not coplanar with profile plane: distance {dist} exceeds tolerance")));
            }
        }

        // 3. Verify extrusion direction is not coplanar with the profile plane (which would collapse volume to zero)
        if unit_normal.dot(direction).abs() <= 1e-9 * direction.len() {
            return Err(BrepError::InvalidGeometry(
                "extrusion direction cannot be coplanar with profile plane (would create zero-volume solid)".into(),
            ));
        }

        // 4. Project into 2D plane and validate that the polygon is simple (no self-intersections or pinch points)
        let perp = if unit_normal.z.abs() < 0.9 {
            unit_normal.cross(Vec3::new(0.0, 0.0, 1.0)).normalized()
        } else {
            unit_normal.cross(Vec3::new(1.0, 0.0, 0.0)).normalized()
        };
        let u = perp;
        let v = unit_normal.cross(u);
        let pts2d: Vec<cadcraft_geom::Vec2> = points.iter().map(|p| cadcraft_geom::Vec2::new(p.dot(u), p.dot(v))).collect();

        if let Err(err_msg) = cadcraft_geom::validate_simple_polygon(&pts2d) {
            return Err(BrepError::InvalidGeometry(format!("extrusion profile self-intersects: {err_msg}")));
        }

        // Ensure base profile winding points along extrusion direction so `tsweep` produces outward normals.
        let mut ordered_pts = points.to_vec();
        if unit_normal.dot(direction) < 0.0 {
            ordered_pts.reverse();
        }

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let vertices: Vec<_> = ordered_pts.iter().map(|p| builder::vertex(Point3::new(p.x, p.y, p.z))).collect();

            let mut edges = Vec::with_capacity(vertices.len());
            for i in 0..vertices.len() {
                let next_idx = (i + 1) % vertices.len();
                edges.push(builder::line(&vertices[i], &vertices[next_idx]));
            }

            let wire = Wire::from_iter(edges);
            let face: Face =
                builder::try_attach_plane(&[wire]).map_err(|e| BrepError::InvalidGeometry(format!("profile is not planar or valid: {e:?}")))?;

            let solid = builder::tsweep(&face, Vector3::new(direction.x, direction.y, direction.z));
            Ok(BrepSolid { inner: solid, box_bounds: None })
        }));

        match res {
            Ok(r) => r,
            Err(_) => Err(BrepError::KernelPanic("panic while extruding profile".into())),
        }
    }

    /// Handle cuboid booleans with exact box coordinates whenever the result is
    /// itself a cuboid, empty, unchanged, or two separated shells.
    fn box_boolean(&self, tool: &Self, kind: cadcraft_doc::BooleanKind) -> Option<Result<Self, BrepError>> {
        use cadcraft_doc::BooleanKind::{Difference, Intersection, Union};
        let (a, b) = (self.box_bounds?, tool.box_bounds?);
        let a_min = [a.min.x, a.min.y, a.min.z];
        let a_max = [a.max.x, a.max.y, a.max.z];
        let b_min = [b.min.x, b.min.y, b.min.z];
        let b_max = [b.max.x, b.max.y, b.max.z];
        let low: [f64; 3] = std::array::from_fn(|i| a_min[i].max(b_min[i]));
        let high: [f64; 3] = std::array::from_fn(|i| a_max[i].min(b_max[i]));
        let cuboid = |lo: [f64; 3], hi: [f64; 3]| {
            let origin = Vec3::new(lo[0], lo[1], lo[2]);
            Self::box_dimensions(origin, Vec3::new(hi[0], hi[1], hi[2]) - origin)
        };
        let empty = || {
            truck_modeling::Solid::try_new(Vec::new())
                .map(|inner| Self { inner, box_bounds: None })
                .map_err(|e| BrepError::InvalidGeometry(format!("empty solid representation failed: {e:?}")))
        };
        let positive_overlap = (0..3).all(|i| low[i] < high[i]);
        if kind == Intersection {
            return Some(if positive_overlap { cuboid(low, high) } else { empty() });
        }
        let a_contains_b = low == b_min && high == b_max;
        let b_contains_a = low == a_min && high == a_max;
        let shared_cross_section = (0..3).find(|&axis| (0..3).filter(|&i| i != axis).all(|i| a_min[i] == b_min[i] && a_max[i] == b_max[i]));
        if kind == Difference {
            if !positive_overlap {
                return Some(Ok(self.clone()));
            }
            if b_contains_a {
                return Some(empty());
            }
            let Some(axis) = (0..3).find(|&axis| (0..3).filter(|&i| i != axis).all(|i| low[i] == a_min[i] && high[i] == a_max[i])) else {
                return Some(crate::box_boolean::evaluate(a, b, kind));
            };
            if low[axis] == a_min[axis] {
                let mut min = a_min;
                min[axis] = high[axis];
                return Some(cuboid(min, a_max));
            }
            if high[axis] == a_max[axis] {
                let mut max = a_max;
                max[axis] = low[axis];
                return Some(cuboid(a_min, max));
            }
            return Some(cuboid(a_min, std::array::from_fn(|i| if i == axis { low[i] } else { a_max[i] })).and_then(|left| {
                cuboid(std::array::from_fn(|i| if i == axis { high[i] } else { a_min[i] }), a_max).and_then(|right| left.separate_shells(&right))
            }));
        }
        if kind == Union && a_contains_b {
            return Some(Ok(self.clone()));
        }
        if kind == Union && b_contains_a {
            return Some(Ok(tool.clone()));
        }
        if (0..3).any(|i| low[i] > high[i]) {
            return Some(self.separate_shells(tool));
        }
        if shared_cross_section.is_some() {
            return Some(cuboid(std::array::from_fn(|i| a_min[i].min(b_min[i])), std::array::from_fn(|i| a_max[i].max(b_max[i]))));
        }
        if (0..3).filter(|&i| low[i] == high[i]).count() > 1 {
            return Some(Err(BrepError::NonTransversalIntersection(
                "cuboids touching only at an edge or vertex do not form one manifold body".into(),
            )));
        }
        Some(crate::box_boolean::evaluate(a, b, kind))
    }

    fn separate_shells(&self, other: &Self) -> Result<Self, BrepError> {
        let shells = self.inner.boundaries().iter().chain(other.inner.boundaries()).cloned().collect();
        let inner = truck_modeling::Solid::try_new(shells).map_err(|e| BrepError::InvalidGeometry(format!("invalid disjoint shells: {e:?}")))?;
        Ok(Self { inner, box_bounds: None })
    }

    /// Compute the boolean union of two solids.
    pub fn union(&self, other: &BrepSolid) -> Result<BrepSolid, BrepError> {
        if self.is_empty() {
            return Ok(other.clone());
        }
        if other.is_empty() {
            return Ok(self.clone());
        }
        if let Some(result) = self.box_boolean(other, cadcraft_doc::BooleanKind::Union) {
            return result;
        }
        let tolerance = 0.05;
        let self_clone = self.inner.clone();
        let other_clone = other.inner.clone();

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| truck_shapeops::or(&self_clone, &other_clone, tolerance)));

        match res {
            Ok(Some(solid)) => Ok(BrepSolid { inner: solid, box_bounds: None }),
            Ok(None) => Err(BrepError::NonTransversalIntersection("boolean union failed: faces are coincident, tangent, or non-transversal".into())),
            Err(_) => Err(BrepError::KernelPanic("panic in boolean union".into())),
        }
    }

    /// Compute the boolean difference (self minus tool).
    pub fn subtract(&self, tool: &BrepSolid, options: SubtractOptions) -> Result<BrepSolid, BrepError> {
        if self.is_empty() || tool.is_empty() {
            return Ok(self.clone());
        }
        if let Some(result) = self.box_boolean(tool, cadcraft_doc::BooleanKind::Difference) {
            return result;
        }
        let tol = if options.tolerance.is_finite() && options.tolerance > 1e-9 { options.tolerance } else { 0.05 };

        let self_clone = self.inner.clone();
        let mut tool_clone = tool.inner.clone();

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tool_clone.not();
            truck_shapeops::and(&self_clone, &tool_clone, tol)
        }));

        match res {
            Ok(Some(solid)) => Ok(BrepSolid { inner: solid, box_bounds: None }),
            Ok(None) => Err(BrepError::NonTransversalIntersection(
                "boolean difference failed: tool and target have coplanar or non-transversal faces. \
                 Ensure cutting tools extend through boundaries (through-cut tool oversizing)."
                    .into(),
            )),
            Err(_) => Err(BrepError::KernelPanic("panic in boolean difference".into())),
        }
    }

    /// Compute the boolean intersection of two solids.
    pub fn intersect(&self, other: &BrepSolid) -> Result<BrepSolid, BrepError> {
        if self.is_empty() {
            return Ok(self.clone());
        }
        if other.is_empty() {
            return Ok(other.clone());
        }
        if let Some(result) = self.box_boolean(other, cadcraft_doc::BooleanKind::Intersection) {
            return result;
        }
        let tolerance = 0.05;
        let self_clone = self.inner.clone();
        let other_clone = other.inner.clone();

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| truck_shapeops::and(&self_clone, &other_clone, tolerance)));

        match res {
            Ok(Some(solid)) => Ok(BrepSolid { inner: solid, box_bounds: None }),
            Ok(None) => {
                Err(BrepError::NonTransversalIntersection("boolean intersection failed: faces are coincident, tangent, or non-transversal".into()))
            }
            Err(_) => Err(BrepError::KernelPanic("panic in boolean intersection".into())),
        }
    }

    /// Translate the solid rigidly by a 3D displacement vector without topology reconstruction.
    pub fn translate(&self, delta: Vec3) -> Result<BrepSolid, BrepError> {
        if !delta.is_finite() || self.box_bounds.is_some_and(|b| !(b.min + delta).is_finite() || !(b.max + delta).is_finite()) {
            return Err(BrepError::InvalidGeometry("translation exceeds finite coordinate range".into()));
        }

        let self_clone = self.inner.clone();
        let res =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| builder::translated(&self_clone, Vector3::new(delta.x, delta.y, delta.z))));

        match res {
            Ok(solid) => Ok(BrepSolid { inner: solid, box_bounds: self.box_bounds.map(|b| Bounds3::new(b.min + delta, b.max + delta)) }),
            Err(_) => Err(BrepError::KernelPanic("panic during rigid translation".into())),
        }
    }

    /// Rotate the solid rigidly around an arbitrary 3D axis passing through `origin` by `angle_rad`
    /// radians (right-hand rule), without topology reconstruction.
    pub fn rotate(&self, origin: Vec3, axis: Vec3, angle_rad: f64) -> Result<BrepSolid, BrepError> {
        if !origin.is_finite() || !axis.is_finite() || !angle_rad.is_finite() {
            return Err(BrepError::InvalidGeometry("rotation origin, axis, and angle must be finite".into()));
        }
        let axis_len = axis.len();
        if !axis_len.is_finite() || axis_len <= 1e-12 {
            return Err(BrepError::InvalidGeometry("rotation axis must be non-zero".into()));
        }
        let eff_angle = cadcraft_doc::solid3d::normalize_rotation_angle(angle_rad);
        if eff_angle.abs() <= 1e-15 {
            return Ok(self.clone());
        }

        let u = axis * (1.0 / axis_len);
        let self_clone = self.inner.clone();
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            builder::rotated(&self_clone, Point3::new(origin.x, origin.y, origin.z), Vector3::new(u.x, u.y, u.z), Rad(eff_angle))
        }));

        match res {
            Ok(solid) => Ok(BrepSolid { inner: solid, box_bounds: None }),
            Err(_) => Err(BrepError::KernelPanic("panic during rigid rotation".into())),
        }
    }

    /// Uniformly scale the solid about `origin` by a strictly positive finite factor
    /// (`q = origin + factor * (p - origin)`), without topology reconstruction.
    pub fn scale(&self, origin: Vec3, factor: f64) -> Result<BrepSolid, BrepError> {
        if !origin.is_finite() || !factor.is_finite() || factor <= 0.0 {
            return Err(BrepError::InvalidGeometry("scale origin must be finite and scale factor must be strictly positive and finite".into()));
        }
        if (factor - 1.0).abs() <= 1e-15 {
            return Ok(self.clone());
        }

        let self_clone = self.inner.clone();
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            builder::scaled(&self_clone, Point3::new(origin.x, origin.y, origin.z), Vector3::new(factor, factor, factor))
        }));

        let solid = match res {
            Ok(solid) => solid,
            Err(_) => return Err(BrepError::KernelPanic("panic during uniform scaling".into())),
        };

        validate_scaled_brep_vertices(&self.inner, &solid, factor)?;
        let box_bounds = self.box_bounds.and_then(|bounds| {
            let min = origin + (bounds.min - origin) * factor;
            let max = origin + (bounds.max - origin) * factor;
            (min.is_finite() && max.is_finite()).then(|| Bounds3::new(min, max))
        });
        Ok(BrepSolid { inner: solid, box_bounds })
    }

    /// Mirror (reflect) the solid across the 3D plane passing through `origin` with non-zero finite
    /// normal `normal` (`p' = p - 2 * dot(p - origin, n) * n`), inverting face orientations once
    /// after applying the Householder reflection (`det = -1`) so both surface normals and
    /// triangulated winding point outward (`signed_volume > 0`).
    pub fn mirror(&self, origin: Vec3, normal: Vec3) -> Result<BrepSolid, BrepError> {
        if !origin.is_finite() {
            return Err(BrepError::InvalidGeometry("mirror plane origin must be finite".into()));
        }
        let unit = cadcraft_doc::solid3d::normalize_mirror_normal(normal)
            .ok_or_else(|| BrepError::InvalidGeometry("mirror plane normal must be finite and non-zero".into()))?;

        // Householder reflection: H = I - 2 n n^T, translation t = (2 * dot(origin, n)) * n.
        let d = origin.dot(unit);
        let two_d = 2.0 * d;
        let tx = two_d * unit.x;
        let ty = two_d * unit.y;
        let tz = two_d * unit.z;
        if !tx.is_finite() || !ty.is_finite() || !tz.is_finite() {
            return Err(BrepError::InvalidGeometry("mirror plane offset overflowed finite f64 range".into()));
        }

        let h00 = 1.0 - 2.0 * unit.x * unit.x;
        let h01 = -2.0 * unit.x * unit.y;
        let h02 = -2.0 * unit.x * unit.z;
        let h11 = 1.0 - 2.0 * unit.y * unit.y;
        let h12 = -2.0 * unit.y * unit.z;
        let h22 = 1.0 - 2.0 * unit.z * unit.z;
        let mat = Matrix4::from_cols(
            Vector4::new(h00, h01, h02, 0.0),
            Vector4::new(h01, h11, h12, 0.0),
            Vector4::new(h02, h12, h22, 0.0),
            Vector4::new(tx, ty, tz, 1.0),
        );

        let self_clone = self.inner.clone();
        let transformed = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| builder::transformed(&self_clone, mat))) {
            Ok(solid) => solid,
            Err(_) => return Err(BrepError::KernelPanic("panic during planar mirror reflection".into())),
        };

        validate_mirrored_brep_vertices(&self.inner, &transformed, origin, unit)?;

        // A reflection has det = -1, which negates both parametric cross products and
        // Processor::normal; inverting every face orientation once restores outward normals
        // and positive triangle winding across planar, curved, and trimmed surfaces.
        let solid = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let mut s = transformed;
            s.not();
            s
        })) {
            Ok(solid) => solid,
            Err(_) => return Err(BrepError::KernelPanic("panic while restoring orientation after mirror reflection".into())),
        };

        Ok(BrepSolid { inner: solid, box_bounds: None })
    }

    /// Number of connected shell boundaries in the B-Rep solid.
    pub fn boundaries_count(&self) -> usize {
        self.inner.boundaries().len()
    }

    /// Whether the B-Rep solid has zero boundary shells (empty solid).
    pub fn is_empty(&self) -> bool {
        self.inner.boundaries().is_empty()
    }

    /// Compute the 3D bounding box by triangulating with a coarse tolerance.
    ///
    /// Infallible compatibility shim: on tessellation failure it returns
    /// [`Bounds3::EMPTY`], which downstream code cannot distinguish from a
    /// genuinely empty solid (this used to surface as a confusing `tol=inf`
    /// error downstream). New code must prefer [`Self::try_bounding_box`],
    /// which propagates the failure as an error.
    pub fn bounding_box(&self) -> Bounds3 {
        self.try_bounding_box().unwrap_or(Bounds3::EMPTY)
    }

    /// Compute the 3D bounding box by triangulating with a coarse tolerance,
    /// propagating tessellation failures instead of masking them as
    /// [`Bounds3::EMPTY`].
    pub fn try_bounding_box(&self) -> Result<Bounds3, BrepError> {
        if let Some(bounds) = self.box_bounds {
            return Ok(bounds);
        }
        let mesh = self.triangulate(0.1)?;
        Ok(mesh.bounding_box())
    }

    /// Compute volume by fine tessellation divergence theorem.
    pub fn volume(&self) -> Result<f64, BrepError> {
        let mesh = self.triangulate(0.02).or_else(|_| self.triangulate(0.1)).or_else(|_| self.triangulate(0.25))?;
        Ok(mesh.signed_volume().abs())
    }

    /// Compute total surface area by summing triangle areas of a fine tessellation.
    pub fn surface_area(&self) -> Result<f64, BrepError> {
        let mesh = self.triangulate(0.02).or_else(|_| self.triangulate(0.1)).or_else(|_| self.triangulate(0.25))?;
        Ok(mesh.surface_area())
    }

    /// Generate a 3DFACE triangulated mesh approximation for standard DXF export.
    pub fn to_face3d_mesh(&self, tolerance: f64) -> Result<Vec<cadcraft_doc::Face3d>, BrepError> {
        let mesh = self.triangulate(tolerance)?;
        Ok(mesh.to_face3d_mesh())
    }

    /// Generate a triangle mesh approximation with the specified chordal tolerance.
    pub fn triangulate(&self, tolerance: f64) -> Result<TriangleMesh, BrepError> {
        if !tolerance.is_finite() || tolerance <= 0.0 {
            return Err(BrepError::InvalidGeometry(format!("meshing tolerance must be positive and finite, got {tolerance}")));
        }

        // Controlled protection against Newton convergence divergence in upstream intersection curves
        if tolerance < MIN_SAFE_MESH_TOLERANCE {
            return Err(BrepError::NumericalConvergenceFailed(format!(
                "tolerance {tolerance} is finer than safe limit {MIN_SAFE_MESH_TOLERANCE}; \
                 kernel intersection solver may fail to converge"
            )));
        }

        let self_clone = self.inner.clone();
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let poly_solid = self_clone.triangulation(tolerance);
            poly_solid.to_polygon()
        }));

        let polymesh = match res {
            Ok(m) => m,
            Err(_) => {
                return Err(BrepError::NumericalConvergenceFailed("kernel panicked during surface discretization".into()));
            }
        };

        let positions: Vec<Vec3> = polymesh.positions().iter().map(|p| Vec3::new(p.x, p.y, p.z)).collect();

        let mut triangles = Vec::new();
        let mut normals = Vec::new();

        for face in polymesh.faces().face_iter() {
            if face.len() == 3 {
                let (i0, i1, i2) = (face[0].pos, face[1].pos, face[2].pos);
                triangles.push([i0, i1, i2]);
                let p0 = if let Some(p) = positions.get(i0) { p } else { Vec3::ZERO };
                let p1 = if let Some(p) = positions.get(i1) { p } else { Vec3::ZERO };
                let p2 = if let Some(p) = positions.get(i2) { p } else { Vec3::ZERO };
                let n = (p1 - p0).cross(p2 - p0).normalized();
                normals.push(n);
            } else if face.len() == 4 {
                let (i0, i1, i2, i3) = (face[0].pos, face[1].pos, face[2].pos, face[3].pos);
                triangles.push([i0, i1, i2]);
                triangles.push([i0, i2, i3]);
                let p0 = if let Some(p) = positions.get(i0) { p } else { Vec3::ZERO };
                let p1 = if let Some(p) = positions.get(i1) { p } else { Vec3::ZERO };
                let p2 = if let Some(p) = positions.get(i2) { p } else { Vec3::ZERO };
                let p3 = if let Some(p) = positions.get(i3) { p } else { Vec3::ZERO };
                let n1 = (p1 - p0).cross(p2 - p0).normalized();
                let n2 = (p2 - p0).cross(p3 - p0).normalized();
                normals.push(n1);
                normals.push(n2);
            }
        }

        Ok(TriangleMesh { positions, triangles, normals })
    }

    /// Export the solid to binary STL file.
    pub fn export_stl_binary(&self, path: &Path, tolerance: f64) -> Result<(), BrepError> {
        let mesh = self.triangulate(tolerance)?;
        let mut file = File::create(path).map_err(|e| BrepError::IoError(e.to_string()))?;
        mesh.write_stl_binary(&mut file)
    }

    /// Export the solid to standard ISO 10303-21 STEP format.
    pub fn export_step(&self, path: &Path) -> Result<(), BrepError> {
        let self_clone = self.inner.clone();
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let compressed = self_clone.compress();
            let model = StepModel::from(&compressed);
            let repr = StepDesign::from_model(model);
            let display = StepDisplay::new(StepHeaderDescriptor { organization_system: "CADCraft B-Rep".to_string(), ..Default::default() }, repr);
            display.to_string()
        }));

        let step_text = match res {
            Ok(s) => s,
            Err(_) => return Err(BrepError::StepExportError("panic during STEP model serialization".into())),
        };

        let mut file = File::create(path).map_err(|e| BrepError::IoError(e.to_string()))?;
        file.write_all(step_text.as_bytes()).map_err(|e| BrepError::IoError(e.to_string()))?;
        file.flush().map_err(|e| BrepError::IoError(e.to_string()))?;

        Ok(())
    }

    /// Serialize this B-Rep solid into a versioned snapshot.
    pub fn to_snapshot(&self) -> Result<BrepSnapshot, BrepError> {
        let payload = serde_json::to_vec(&self.inner).map_err(|e| BrepError::SerializationError(format!("JSON serialization failed: {e}")))?;
        Ok(BrepSnapshot::new(payload))
    }

    /// Reconstruct a B-Rep solid from a versioned snapshot.
    pub fn from_snapshot(snapshot: &BrepSnapshot) -> Result<Self, BrepError> {
        snapshot.validate_compatibility()?;
        let inner: truck_modeling::Solid =
            serde_json::from_slice(&snapshot.payload).map_err(|e| BrepError::SerializationError(format!("JSON deserialization failed: {e}")))?;
        Ok(BrepSolid { inner, box_bounds: None })
    }
}

/// Verify that `scaled` preserved finite coordinates, positive representable spans, and proportional
/// vertex-to-vertex distances relative to `orig` without overflow, subnormal underflow, or far-pivot
/// floating-point precision collapse.
fn validate_scaled_brep_vertices(orig: &truck_modeling::Solid, scaled: &truck_modeling::Solid, factor: f64) -> Result<(), BrepError> {
    let mut orig_pts = Vec::new();
    let mut orig_bb = Bounds3::EMPTY;
    for v in orig.vertex_iter() {
        let p = v.point();
        let pt = Vec3::new(p.x, p.y, p.z);
        if !pt.is_finite() {
            return Err(BrepError::InvalidGeometry("source B-Rep solid contains non-finite vertices".into()));
        }
        orig_bb.add_point(pt);
        orig_pts.push(pt);
    }

    let mut scaled_pts = Vec::with_capacity(orig_pts.len());
    let mut scaled_bb = Bounds3::EMPTY;
    for v in scaled.vertex_iter() {
        let p = v.point();
        let pt = Vec3::new(p.x, p.y, p.z);
        if !pt.is_finite() {
            return Err(BrepError::InvalidGeometry("scaled B-Rep solid overflowed to non-finite coordinates".into()));
        }
        scaled_bb.add_point(pt);
        scaled_pts.push(pt);
    }

    if orig_pts.len() != scaled_pts.len() {
        return Err(BrepError::InvalidGeometry("scaled B-Rep solid vertex count changed unexpectedly".into()));
    }
    if orig_pts.is_empty() {
        return Ok(());
    }

    let s0 = orig_bb.size();
    let s1 = scaled_bb.size();
    if !s1.is_finite() {
        return Err(BrepError::InvalidGeometry("scaled B-Rep solid bounding box overflowed".into()));
    }
    let max_coord_mag = scaled_bb
        .min
        .x
        .abs()
        .max(scaled_bb.min.y.abs())
        .max(scaled_bb.min.z.abs())
        .max(scaled_bb.max.x.abs())
        .max(scaled_bb.max.y.abs())
        .max(scaled_bb.max.z.abs());
    for (a, b) in [(s0.x, s1.x), (s0.y, s1.y), (s0.z, s1.z)] {
        if a > 0.0 {
            let expected = a * factor;
            if !expected.is_finite() || expected < f64::MIN_POSITIVE || !b.is_finite() || b < f64::MIN_POSITIVE {
                return Err(BrepError::InvalidGeometry("scaled B-Rep solid underflowed or collapsed to degenerate bounds".into()));
            }
            if (b - expected).abs() > expected * 1e-2 || max_coord_mag * f64::EPSILON > expected * 1e-3 {
                return Err(BrepError::InvalidGeometry("scaled B-Rep solid lost geometric precision".into()));
            }
        }
    }
    if s0.x > 0.0 && s0.y > 0.0 && s0.z > 0.0 {
        let vol_proxy = s1.x * s1.y * s1.z;
        let expected_vol_proxy = (s0.x * factor) * (s0.y * factor) * (s0.z * factor);
        if !vol_proxy.is_finite() || vol_proxy < f64::MIN_POSITIVE || !expected_vol_proxy.is_finite() || expected_vol_proxy < f64::MIN_POSITIVE {
            return Err(BrepError::InvalidGeometry("scaled B-Rep solid volume underflowed or overflowed representable f64 range".into()));
        }
    }

    let ref0 = orig_pts[0];
    let ref1 = scaled_pts[0];
    let orig_scale = s0.x.max(s0.y).max(s0.z);
    let min_dist = orig_scale * 1e-9;
    for (&p0, &p1) in orig_pts.iter().zip(scaled_pts.iter()).skip(1) {
        let d0 = (p0 - ref0).len();
        if d0 > min_dist {
            let d1 = (p1 - ref1).len();
            let expected = d0 * factor;
            if !d1.is_finite() || !expected.is_finite() || expected < f64::MIN_POSITIVE || (d1 - expected).abs() > expected * 1e-3 {
                return Err(BrepError::InvalidGeometry("scaled B-Rep solid vertex distances collapsed or lost precision".into()));
            }
        }
    }

    Ok(())
}

/// Verify that `mirrored` preserved finite coordinates, exact rigid vertex reflections,
/// non-collapsed bounds, ULP conditioning, and pairwise vertex distances relative to `orig`.
fn validate_mirrored_brep_vertices(
    orig: &truck_modeling::Solid,
    mirrored: &truck_modeling::Solid,
    origin: Vec3,
    unit_normal: Vec3,
) -> Result<(), BrepError> {
    let mut orig_pts = Vec::new();
    let mut orig_bb = Bounds3::EMPTY;
    for v in orig.vertex_iter() {
        let p = v.point();
        let pt = Vec3::new(p.x, p.y, p.z);
        if !pt.is_finite() {
            return Err(BrepError::InvalidGeometry("source B-Rep solid contains non-finite vertices".into()));
        }
        orig_bb.add_point(pt);
        orig_pts.push(pt);
    }

    let mut mirrored_pts = Vec::with_capacity(orig_pts.len());
    let mut mirrored_bb = Bounds3::EMPTY;
    for v in mirrored.vertex_iter() {
        let p = v.point();
        let pt = Vec3::new(p.x, p.y, p.z);
        if !pt.is_finite() {
            return Err(BrepError::InvalidGeometry("mirrored B-Rep solid overflowed to non-finite coordinates".into()));
        }
        mirrored_bb.add_point(pt);
        mirrored_pts.push(pt);
    }

    if orig_pts.len() != mirrored_pts.len() {
        return Err(BrepError::InvalidGeometry("mirrored B-Rep solid vertex count changed unexpectedly".into()));
    }
    if orig_pts.is_empty() {
        return Ok(());
    }

    let s0 = orig_bb.size();
    let s1 = mirrored_bb.size();
    if !s1.is_finite() {
        return Err(BrepError::InvalidGeometry("mirrored B-Rep solid bounding box overflowed".into()));
    }
    let orig_min_span = s0.x.min(s0.y).min(s0.z);
    let orig_max_span = s0.x.max(s0.y).max(s0.z);
    let max_x = mirrored_bb.min.x.abs().max(mirrored_bb.max.x.abs());
    let max_y = mirrored_bb.min.y.abs().max(mirrored_bb.max.y.abs());
    let max_z = mirrored_bb.min.z.abs().max(mirrored_bb.max.z.abs());
    let max_coord_mag = max_x.max(max_y).max(max_z);
    if orig_min_span > 0.0 {
        let next_min_span = s1.x.min(s1.y).min(s1.z);
        if !next_min_span.is_finite() || next_min_span < f64::MIN_POSITIVE {
            return Err(BrepError::InvalidGeometry("mirrored B-Rep solid collapsed to degenerate bounds".into()));
        }
    }
    for (span, max_mag) in [(s1.x, max_x), (s1.y, max_y), (s1.z, max_z)] {
        if span > 0.0 && (!max_mag.is_finite() || max_mag * f64::EPSILON > span * 1e-3) {
            return Err(BrepError::InvalidGeometry("mirrored B-Rep solid lost floating-point precision".into()));
        }
    }
    if orig_max_span > 0.0 {
        let next_max_span = s1.x.max(s1.y).max(s1.z);
        if !next_max_span.is_finite() || next_max_span < orig_max_span * 0.25 {
            return Err(BrepError::InvalidGeometry("mirrored B-Rep solid extent collapsed unexpectedly".into()));
        }
    }
    if s0.x > 0.0 && s0.y > 0.0 && s0.z > 0.0 {
        let vol_proxy = s1.x * s1.y * s1.z;
        if !vol_proxy.is_finite() || vol_proxy < f64::MIN_POSITIVE {
            return Err(BrepError::InvalidGeometry("mirrored B-Rep solid volume proxy overflowed or underflowed".into()));
        }
    }

    // Verify per-edge length preservation and directional ULP conditioning across every non-closed
    // B-Rep edge (catches thin-dimension precision loss even when cross-axis bounds stay large).
    for (e0, e1) in orig.edge_iter().zip(mirrored.edge_iter()) {
        let a0 = e0.front().point();
        let b0 = e0.back().point();
        let p0_a = Vec3::new(a0.x, a0.y, a0.z);
        let p0_b = Vec3::new(b0.x, b0.y, b0.z);
        let d0 = (p0_b - p0_a).len();
        if d0 >= f64::MIN_POSITIVE {
            let a1 = e1.front().point();
            let b1 = e1.back().point();
            let p1_a = Vec3::new(a1.x, a1.y, a1.z);
            let p1_b = Vec3::new(b1.x, b1.y, b1.z);
            let d1 = (p1_b - p1_a).len();
            if !d1.is_finite() || (d1 - d0).abs() > d0 * 1e-3 || !cadcraft_doc::solid3d::edge_ulp_conditioned(p1_a, p1_b, d0) {
                return Err(BrepError::InvalidGeometry("mirrored B-Rep edge lost precision or collapsed".into()));
            }
        }
    }

    let ref0 = orig_pts[0];
    let ref1 = mirrored_pts[0];
    let min_dist = orig_max_span * 1e-9;
    let pos_tol = (orig_max_span.max(max_coord_mag) * 1e-9).max(f64::MIN_POSITIVE);
    for (&p0, &p1) in orig_pts.iter().zip(mirrored_pts.iter()) {
        let expected = cadcraft_doc::solid3d::reflect_point_across_plane(p0, origin, unit_normal);
        if !expected.is_finite() || (p1 - expected).len() > pos_tol {
            return Err(BrepError::InvalidGeometry("mirrored B-Rep vertex deviated from plane reflection".into()));
        }
        let d0 = (p0 - ref0).len();
        if d0 > min_dist {
            let d1 = (p1 - ref1).len();
            if !d1.is_finite() || (d1 - d0).abs() > d0 * 1e-3 {
                return Err(BrepError::InvalidGeometry("mirrored B-Rep solid vertex distances collapsed or lost precision".into()));
            }
        }
    }

    Ok(())
}
