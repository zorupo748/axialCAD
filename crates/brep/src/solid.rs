//! Evaluated B-Rep solid model with strict error handling and panicking protection.

use std::fs::File;
use std::io::Write;
use std::path::Path;

use cadcraft_geom::Vec3;
use std::collections::HashMap;
use truck_meshalgo::prelude::*;
use truck_modeling::cgmath::{Matrix4, Point3, Rad, Vector3, Vector4};
use truck_modeling::{
    BSplineCurve, BSplineSurface, Curve, Edge, Face, KnotVec, NurbsCurve, NurbsSurface, Shell, Solid, Surface, Vertex, Wire, builder,
};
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
}

impl BrepSolid {
    /// Create a box (cuboid) from an origin corner and extent vector.
    pub fn box_dimensions(origin: Vec3, size: Vec3) -> Result<Self, BrepError> {
        if !origin.is_finite() || !size.is_finite() {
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
            Ok(solid) => Ok(BrepSolid { inner: solid }),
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
            Ok(BrepSolid { inner: solid })
        }));

        match res {
            Ok(r) => r,
            Err(_) => Err(BrepError::KernelPanic("panic while constructing cylinder".into())),
        }
    }

    /// Create an exact B-Rep sphere solid from `center` and `radius`.
    ///
    /// Constructed as a singularity-free 6-face rational bi-quartic NURBS cubed-sphere (Cobb 1988
    /// exact algebraic tiling: 8 vertices, 12 shared exact great-circle NURBS arcs, 6 congruent
    /// `Surface::NurbsSurface` patches, zero polar singularities, and exact `|P(u,v) - center| = radius`
    /// everywhere to floating-point precision).
    pub fn sphere(center: Vec3, radius: f64) -> Result<Self, BrepError> {
        if !center.is_finite() || !radius.is_finite() {
            return Err(BrepError::InvalidGeometry("sphere center and radius must be finite".into()));
        }
        if radius <= 0.0 {
            return Err(BrepError::InvalidGeometry(format!("sphere radius must be strictly positive, got {radius}")));
        }
        let min_r = cadcraft_doc::solid3d::MIN_BREP_SPHERE_RADIUS;
        if radius < min_r {
            return Err(BrepError::InvalidGeometry(format!("sphere radius {radius} is below B-Rep kernel minimum {min_r}")));
        }
        if !cadcraft_doc::solid3d::sphere_params_conditioned(center, radius) {
            return Err(BrepError::InvalidGeometry(format!(
                "sphere center {center:?} and radius {radius} exceed representable floating-point precision"
            )));
        }

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build_exact_nurbs_cubed_sphere(center, radius)));
        match res {
            Ok(r) => r,
            Err(_) => Err(BrepError::KernelPanic("panic while constructing B-Rep sphere".into())),
        }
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
            Ok(BrepSolid { inner: solid })
        }));

        match res {
            Ok(r) => r,
            Err(_) => Err(BrepError::KernelPanic("panic while extruding profile".into())),
        }
    }

    /// Compute the boolean union of two solids.
    pub fn union(&self, other: &BrepSolid) -> Result<BrepSolid, BrepError> {
        let tolerance = 0.05;
        let self_clone = self.inner.clone();
        let other_clone = other.inner.clone();

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| truck_shapeops::or(&self_clone, &other_clone, tolerance)));

        match res {
            Ok(Some(solid)) => Ok(BrepSolid { inner: solid }),
            Ok(None) => Err(BrepError::NonTransversalIntersection("boolean union failed: faces are coincident, tangent, or non-transversal".into())),
            Err(_) => Err(BrepError::KernelPanic("panic in boolean union".into())),
        }
    }

    /// Compute the boolean difference (self minus tool).
    pub fn subtract(&self, tool: &BrepSolid, options: SubtractOptions) -> Result<BrepSolid, BrepError> {
        let tol = if options.tolerance.is_finite() && options.tolerance > 1e-9 { options.tolerance } else { 0.05 };

        let self_clone = self.inner.clone();
        let mut tool_clone = tool.inner.clone();

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tool_clone.not();
            truck_shapeops::and(&self_clone, &tool_clone, tol)
        }));

        match res {
            Ok(Some(solid)) => Ok(BrepSolid { inner: solid }),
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
        let tolerance = 0.05;
        let self_clone = self.inner.clone();
        let other_clone = other.inner.clone();

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| truck_shapeops::and(&self_clone, &other_clone, tolerance)));

        match res {
            Ok(Some(solid)) => Ok(BrepSolid { inner: solid }),
            Ok(None) => {
                Err(BrepError::NonTransversalIntersection("boolean intersection failed: faces are coincident, tangent, or non-transversal".into()))
            }
            Err(_) => Err(BrepError::KernelPanic("panic in boolean intersection".into())),
        }
    }

    /// Translate the solid rigidly by a 3D displacement vector without topology reconstruction.
    pub fn translate(&self, delta: Vec3) -> Result<BrepSolid, BrepError> {
        if !delta.is_finite() {
            return Err(BrepError::InvalidGeometry("translation vector must be finite".into()));
        }

        let self_clone = self.inner.clone();
        let res =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| builder::translated(&self_clone, Vector3::new(delta.x, delta.y, delta.z))));

        match res {
            Ok(solid) => Ok(BrepSolid { inner: solid }),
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
            return Ok(BrepSolid { inner: self.inner.clone() });
        }

        let u = axis * (1.0 / axis_len);
        let self_clone = self.inner.clone();
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            builder::rotated(&self_clone, Point3::new(origin.x, origin.y, origin.z), Vector3::new(u.x, u.y, u.z), Rad(eff_angle))
        }));

        match res {
            Ok(solid) => Ok(BrepSolid { inner: solid }),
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
            return Ok(BrepSolid { inner: self.inner.clone() });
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
        Ok(BrepSolid { inner: solid })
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

        Ok(BrepSolid { inner: solid })
    }

    /// Number of connected shell boundaries in the B-Rep solid.
    pub fn boundaries_count(&self) -> usize {
        self.inner.boundaries().len()
    }

    /// Whether the B-Rep solid has zero boundary shells (empty solid).
    pub fn is_empty(&self) -> bool {
        self.inner.boundaries().is_empty()
    }

    /// Rotation-, translation-, and axial-length-invariant characteristic radius of curvature
    /// of curved B-Rep faces in model units, computed without triangulating the solid.
    ///
    /// Samples strictly interior isolines (`t in {0.15, 0.5, 0.85}`) of each non-planar face
    /// under `catch_unwind` and estimates the circumradius of genuinely curved triples `(A, M, B)`
    /// (ignoring straight/collinear generatrices such as cylinder axes). Returns `0.0` for purely
    /// planar solids or if no finite curved sample is available.
    pub fn curved_characteristic_scale(&self) -> f64 {
        let lerp_finite = |a: f64, b: f64, t: f64| -> Option<f64> {
            let v = a * (1.0 - t) + b * t;
            if v.is_finite() { Some(v) } else { None }
        };
        let bound_val = |b: std::ops::Bound<f64>| match b {
            std::ops::Bound::Included(x) | std::ops::Bound::Excluded(x) if x.is_finite() => Some(x),
            _ => None,
        };
        let circumradius = |a: Vec3, m: Vec3, b: Vec3| -> Option<f64> {
            let ab = (b - a).len();
            let am = (m - a).len();
            let mb = (b - m).len();
            let area2 = (m - a).cross(b - a).len();
            if !ab.is_finite() || !am.is_finite() || !mb.is_finite() || !area2.is_finite() {
                return None;
            }
            // Collinear/straight isolines (e.g. cylinder axial direction) have ~0 area: skip.
            let denom = 2.0 * area2;
            let ref_area = ab * am.max(mb);
            if ref_area <= 0.0 || !ref_area.is_finite() || area2 <= ref_area * 1e-6 || denom <= 0.0 {
                return None;
            }
            let r = (ab * am * mb) / denom;
            if r.is_finite() && r > 0.0 { Some(r) } else { None }
        };

        let probe = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut max_radius = 0.0_f64;
            let ts = [0.15_f64, 0.5, 0.85];
            for shell in self.inner.boundaries() {
                for face in shell.face_iter() {
                    let surf = face.oriented_surface();
                    if matches!(surf, Surface::Plane(_)) {
                        continue;
                    }
                    let (u_range, v_range) = surf.parameter_range();
                    let (Some(u0), Some(u1), Some(v0), Some(v1)) =
                        (bound_val(u_range.0), bound_val(u_range.1), bound_val(v_range.0), bound_val(v_range.1))
                    else {
                        continue;
                    };
                    let mut grid = [[Option::<Vec3>::None; 3]; 3];
                    let mut sample_box = Bounds3::EMPTY;
                    for (iu, &tu) in ts.iter().enumerate() {
                        let Some(u) = lerp_finite(u0, u1, tu) else { continue };
                        for (iv, &tv) in ts.iter().enumerate() {
                            let Some(v) = lerp_finite(v0, v1, tv) else { continue };
                            let p = surf.subs(u, v);
                            if p.x.is_finite() && p.y.is_finite() && p.z.is_finite() {
                                let v3 = Vec3::new(p.x, p.y, p.z);
                                grid[iu][iv] = Some(v3);
                                sample_box.add_point(v3);
                            }
                        }
                    }
                    let face_diag = if !sample_box.is_empty() && sample_box.is_finite() {
                        let d = sample_box.size().len();
                        if d.is_finite() && d > 0.0 { d } else { 0.0 }
                    } else {
                        0.0
                    };
                    if face_diag <= 0.0 {
                        continue;
                    }
                    let mut face_max_r = 0.0_f64;
                    for iv in 0..3 {
                        if let (Some(a), Some(m), Some(b)) = (grid[0][iv], grid[1][iv], grid[2][iv])
                            && let Some(r) = circumradius(a, m, b)
                        {
                            let capped = r.min(face_diag);
                            if capped > face_max_r {
                                face_max_r = capped;
                            }
                        }
                    }
                    for row in &grid {
                        if let (Some(a), Some(m), Some(b)) = (row[0], row[1], row[2])
                            && let Some(r) = circumradius(a, m, b)
                        {
                            let capped = r.min(face_diag);
                            if capped > face_max_r {
                                face_max_r = capped;
                            }
                        }
                    }
                    if face_max_r.is_finite() && face_max_r > max_radius {
                        max_radius = face_max_r;
                    }
                }
            }
            max_radius
        }));

        match probe {
            Ok(r) if r.is_finite() && r > 0.0 => r,
            _ => 0.0,
        }
    }

    /// Scale-relative chordal tolerance for display / DXF cache meshes (`Solid3d::faces`).
    ///
    /// Keeps small/medium solids (`R <= 10`, at any orientation) and planar solids at exact `0.05`
    /// model units while preventing O(R) triangle and memory explosion on large curved B-Rep solids
    /// (`R >= 50..1e6`). Boolean modeling tolerances and export paths (`export_stl_binary` /
    /// `export.stl`) ignore this and honor their own explicit tolerances.
    pub fn display_tolerance(&self) -> f64 {
        let rel = self.curved_characteristic_scale() * 0.005;
        if rel.is_finite() && rel > 0.05 * (1.0 + 1e-9) { rel } else { 0.05 }
    }

    fn metrics_mesh(&self) -> Result<TriangleMesh, BrepError> {
        let scale = self.curved_characteristic_scale();
        // Preserve exact 0.02 chordal accuracy up to R=50 (including B2 oblique cylinder contracts)
        // while keeping large curved solids (R=500..1e6) O(1) bounded in time and memory.
        let base = {
            let rel = scale * 0.0004;
            if rel.is_finite() && rel > 0.02 * (1.0 + 1e-9) { rel } else { 0.02 }
        };
        let t1 = base;
        let t2 = (base * 5.0).max(0.1);
        let t3 = (base * 12.5).max(0.25);
        self.triangulate(t1).or_else(|_| self.triangulate(t2)).or_else(|_| self.triangulate(t3))
    }

    /// Compute the 3D bounding box by triangulating with a scale-bounded coarse tolerance.
    pub fn bounding_box(&self) -> Bounds3 {
        let rel = self.curved_characteristic_scale() * 0.004;
        let tol = if rel.is_finite() && rel > 0.1 * (1.0 + 1e-9) { rel } else { 0.1 };
        match self.triangulate(tol) {
            Ok(mesh) => mesh.bounding_box(),
            Err(_) => Bounds3::EMPTY,
        }
    }

    /// Compute `(volume, surface_area, bounding_box)` from a single fine scale-bounded tessellation.
    pub fn metrics(&self) -> Result<(f64, f64, Bounds3), BrepError> {
        let mesh = self.metrics_mesh()?;
        Ok((mesh.signed_volume().abs(), mesh.surface_area(), mesh.bounding_box()))
    }

    /// Compute volume by fine scale-bounded tessellation divergence theorem.
    pub fn volume(&self) -> Result<f64, BrepError> {
        let mesh = self.metrics_mesh()?;
        Ok(mesh.signed_volume().abs())
    }

    /// Compute total surface area by summing triangle areas of a fine scale-bounded tessellation.
    pub fn surface_area(&self) -> Result<f64, BrepError> {
        let mesh = self.metrics_mesh()?;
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

        // Re-center far-from-origin (georeferenced) solids near the origin before kernel
        // tessellation so rational NURBS derivatives and parameter searches stay well-conditioned
        // against truck's absolute tolerance, then shift the resulting vertices back.
        let origin_shift = self
            .inner
            .boundaries()
            .first()
            .and_then(|sh| sh.vertex_iter().next())
            .map(|v| v.point())
            .filter(|pt| pt.x.is_finite() && pt.y.is_finite() && pt.z.is_finite() && pt.x.abs().max(pt.y.abs()).max(pt.z.abs()) > 1e5)
            .map(|pt| Vector3::new(pt.x, pt.y, pt.z));

        let self_clone = self.inner.clone();
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let working = match origin_shift {
                Some(shift) => builder::translated(&self_clone, -shift),
                None => self_clone,
            };
            let poly_solid = working.triangulation(tolerance);
            poly_solid.to_polygon()
        }));

        let polymesh = match res {
            Ok(m) => m,
            Err(_) => {
                return Err(BrepError::NumericalConvergenceFailed("kernel panicked during surface discretization".into()));
            }
        };

        let local_positions: Vec<Vec3> = polymesh.positions().iter().map(|p| Vec3::new(p.x, p.y, p.z)).collect();

        let mut triangles = Vec::new();
        let mut normals = Vec::new();

        for face in polymesh.faces().face_iter() {
            if face.len() == 3 {
                let (i0, i1, i2) = (face[0].pos, face[1].pos, face[2].pos);
                triangles.push([i0, i1, i2]);
                let p0 = if let Some(p) = local_positions.get(i0) { p } else { Vec3::ZERO };
                let p1 = if let Some(p) = local_positions.get(i1) { p } else { Vec3::ZERO };
                let p2 = if let Some(p) = local_positions.get(i2) { p } else { Vec3::ZERO };
                let n = (p1 - p0).cross(p2 - p0).normalized();
                normals.push(n);
            } else if face.len() == 4 {
                let (i0, i1, i2, i3) = (face[0].pos, face[1].pos, face[2].pos, face[3].pos);
                triangles.push([i0, i1, i2]);
                triangles.push([i0, i2, i3]);
                let p0 = if let Some(p) = local_positions.get(i0) { p } else { Vec3::ZERO };
                let p1 = if let Some(p) = local_positions.get(i1) { p } else { Vec3::ZERO };
                let p2 = if let Some(p) = local_positions.get(i2) { p } else { Vec3::ZERO };
                let p3 = if let Some(p) = local_positions.get(i3) { p } else { Vec3::ZERO };
                let n1 = (p1 - p0).cross(p2 - p0).normalized();
                let n2 = (p2 - p0).cross(p3 - p0).normalized();
                normals.push(n1);
                normals.push(n2);
            }
        }

        if triangles.is_empty() {
            return Err(BrepError::NumericalConvergenceFailed("surface discretization produced no triangles".into()));
        }

        let positions = match origin_shift {
            Some(shift) => {
                let s = Vec3::new(shift.x, shift.y, shift.z);
                local_positions.into_iter().map(|p| p + s).collect()
            }
            None => local_positions,
        };

        Ok(TriangleMesh { positions, triangles, normals })
    }

    /// Export the solid to binary STL file (serializing in memory before opening the output path
    /// so a tessellation or serialization error never leaves a truncated file on disk).
    pub fn export_stl_binary(&self, path: &Path, tolerance: f64) -> Result<(), BrepError> {
        let mesh = self.triangulate(tolerance)?;
        let bytes = mesh.to_stl_binary_bytes()?;
        let mut file = File::create(path).map_err(|e| BrepError::IoError(e.to_string()))?;
        file.write_all(&bytes).map_err(|e| BrepError::IoError(e.to_string()))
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
        Ok(BrepSolid { inner })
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

/// Exact 5×5 homogeneous rational Bézier control net for the `+Z` sixth of the unit sphere
/// (`X² + Y² + Z² == W²` identically over `[0, 1]²`, with exact great-circle boundary arcs `X = ±Z`
/// and `Y = ±Z`, strictly positive weights `W >= 0.88`, and zero singularities).
fn unit_sphere_plus_z_control_net() -> [[Vector4<f64>; 5]; 5] {
    let s2 = std::f64::consts::SQRT_2;
    let a = s2 - 1.0;
    let coef_b = 2.0 * (2.0 - s2) * (-s2) - 6.0 * (s2 - 1.0);
    let disc = (coef_b * coef_b - 4.0 * (s2 - 1.0) * (s2 - 1.0)).max(0.0);
    let b = (coef_b + disc.sqrt()) * 0.5;
    let f = (1.0 - s2) * b;

    let eval_uv = |u: f64, v: f64| -> Vector4<f64> {
        let p = u * (a + b * v * v);
        let q = v * (a + b * u * u);
        let r = 1.0 + f * u * u * v * v;
        Vector4::new(2.0 * p * r, 2.0 * q * r, r * r - p * p - q * q, r * r + p * p + q * q)
    };

    // Invert the 5×5 quartic Bernstein evaluation matrix at uniform nodes [0, 1/4, 1/2, 3/4, 1].
    let nodes = [0.0, 0.25, 0.5, 0.75, 1.0];
    let mut aug = [[0.0_f64; 10]; 5];
    for (i, &s) in nodes.iter().enumerate() {
        let r = 1.0 - s;
        aug[i][0] = r * r * r * r;
        aug[i][1] = 4.0 * s * r * r * r;
        aug[i][2] = 6.0 * s * s * r * r;
        aug[i][3] = 4.0 * s * s * s * r;
        aug[i][4] = s * s * s * s;
        aug[i][5 + i] = 1.0;
    }
    for col in 0..5 {
        let mut piv = col;
        for row in (col + 1)..5 {
            if aug[row][col].abs() > aug[piv][col].abs() {
                piv = row;
            }
        }
        aug.swap(col, piv);
        let diag = aug[col][col];
        for elem in &mut aug[col] {
            *elem /= diag;
        }
        for row in 0..5 {
            if row != col {
                let factor = aug[row][col];
                for c in 0..10 {
                    aug[row][c] -= factor * aug[col][c];
                }
            }
        }
    }

    let mut samples = [[Vector4::new(0.0, 0.0, 0.0, 0.0); 5]; 5];
    for i in 0..5 {
        for j in 0..5 {
            samples[i][j] = eval_uv(2.0 * nodes[i] - 1.0, 2.0 * nodes[j] - 1.0);
        }
    }

    let mut ctrl = [[Vector4::new(0.0, 0.0, 0.0, 0.0); 5]; 5];
    for i in 0..5 {
        for j in 0..5 {
            let mut acc = Vector4::new(0.0, 0.0, 0.0, 0.0);
            for ii in 0..5 {
                let mi = aug[i][5 + ii];
                for jj in 0..5 {
                    let mj = aug[j][5 + jj];
                    acc += samples[ii][jj] * (mi * mj);
                }
            }
            ctrl[i][j] = acc;
        }
    }
    ctrl
}

fn build_exact_nurbs_cubed_sphere(center: Vec3, radius: f64) -> Result<BrepSolid, BrepError> {
    let base_net = unit_sphere_plus_z_control_net();
    let knot = KnotVec::bezier_knot(4);

    let map_pt = |h: Vector4<f64>, ex: Vector3<f64>, ey: Vector3<f64>, ez: Vector3<f64>| -> Result<Vector4<f64>, BrepError> {
        let p = ex * h.x + ey * h.y + ez * h.z;
        let w = h.w;
        let out = Vector4::new(center.x * w + radius * p.x, center.y * w + radius * p.y, center.z * w + radius * p.z, w);
        if !out.x.is_finite() || !out.y.is_finite() || !out.z.is_finite() || !out.w.is_finite() || out.w <= 0.0 {
            return Err(BrepError::InvalidGeometry("sphere NURBS control point overflowed finite f64 range".into()));
        }
        Ok(out)
    };

    let inv_s3 = radius / 3.0_f64.sqrt();
    let mut verts: Vec<Vertex> = Vec::with_capacity(8);
    for idx in 0..8usize {
        let sx = if idx & 1 != 0 { 1.0 } else { -1.0 };
        let sy = if idx & 2 != 0 { 1.0 } else { -1.0 };
        let sz = if idx & 4 != 0 { 1.0 } else { -1.0 };
        let pt = Point3::new(center.x + sx * inv_s3, center.y + sy * inv_s3, center.z + sz * inv_s3);
        if !pt.x.is_finite() || !pt.y.is_finite() || !pt.z.is_finite() {
            return Err(BrepError::InvalidGeometry("sphere corner vertex overflowed finite f64 range".into()));
        }
        verts.push(Vertex::new(pt));
    }

    let mut edge_map: HashMap<(usize, usize), Edge> = HashMap::with_capacity(12);
    let mut get_or_make_edge = |a: usize, b: usize| -> Result<Edge, BrepError> {
        if let Some(e) = edge_map.get(&(a, b)) {
            return Ok(e.clone());
        }
        if let Some(e) = edge_map.get(&(b, a)) {
            return Ok(e.inverse());
        }
        let coords = |idx: usize| -> [f64; 3] {
            [if idx & 1 != 0 { 1.0 } else { -1.0 }, if idx & 2 != 0 { 1.0 } else { -1.0 }, if idx & 4 != 0 { 1.0 } else { -1.0 }]
        };
        let ca = coords(a);
        let cb = coords(b);
        let axes = [Vector3::unit_x(), Vector3::unit_y(), Vector3::unit_z()];
        let Some(diff_axis) = (0..3).find(|&k| ca[k] != cb[k]) else {
            return Err(BrepError::InvalidGeometry("degenerate sphere cube edge".into()));
        };
        let (other0, other1) = match diff_axis {
            0 => (1, 2),
            1 => (0, 2),
            _ => (0, 1),
        };
        let ex = axes[diff_axis] * ((cb[diff_axis] - ca[diff_axis]) * 0.5);
        let ey = axes[other0] * (-ca[other0]);
        let ez = axes[other1] * ca[other1];
        let mut pts = Vec::with_capacity(5);
        for row in &base_net {
            pts.push(map_pt(row[0], ex, ey, ez)?);
        }
        let curve = Curve::NurbsCurve(NurbsCurve::new(BSplineCurve::new(knot.clone(), pts)));
        let (Some(va), Some(vb)) = (verts.get(a), verts.get(b)) else {
            return Err(BrepError::InvalidGeometry("invalid sphere vertex index".into()));
        };
        let edge = Edge::try_new(va, vb, curve).map_err(|e| BrepError::InvalidGeometry(format!("failed to construct sphere edge: {e:?}")))?;
        edge_map.insert((a, b), edge.clone());
        Ok(edge)
    };

    // 6 cube faces with right-handed outward frame (ex, ey, ez = ex × ey).
    type SphereFaceFrame = (Vector3<f64>, Vector3<f64>, Vector3<f64>, [usize; 4]);
    let face_frames: [SphereFaceFrame; 6] = [
        (Vector3::unit_x(), Vector3::unit_y(), Vector3::unit_z(), [4, 5, 7, 6]),
        (-Vector3::unit_x(), Vector3::unit_y(), -Vector3::unit_z(), [1, 0, 2, 3]),
        (Vector3::unit_y(), Vector3::unit_z(), Vector3::unit_x(), [1, 3, 7, 5]),
        (-Vector3::unit_y(), Vector3::unit_z(), -Vector3::unit_x(), [2, 0, 4, 6]),
        (-Vector3::unit_x(), Vector3::unit_z(), Vector3::unit_y(), [3, 2, 6, 7]),
        (Vector3::unit_x(), Vector3::unit_z(), -Vector3::unit_y(), [0, 1, 5, 4]),
    ];

    let mut faces = Vec::with_capacity(6);
    for (ex, ey, ez, c) in face_frames {
        let e0 = get_or_make_edge(c[0], c[1])?;
        let e1 = get_or_make_edge(c[1], c[2])?;
        let e2 = get_or_make_edge(c[2], c[3])?;
        let e3 = get_or_make_edge(c[3], c[0])?;
        let wire = Wire::from_iter([e0, e1, e2, e3]);
        let mut ctrl = Vec::with_capacity(5);
        for row in &base_net {
            let mut ctrl_row = Vec::with_capacity(5);
            for &h in row {
                ctrl_row.push(map_pt(h, ex, ey, ez)?);
            }
            ctrl.push(ctrl_row);
        }
        let surf = Surface::NurbsSurface(NurbsSurface::new(BSplineSurface::new((knot.clone(), knot.clone()), ctrl)));
        let face = Face::try_new(vec![wire], surf).map_err(|e| BrepError::InvalidGeometry(format!("failed to construct sphere face: {e:?}")))?;
        faces.push(face);
    }

    let shell = Shell::from(faces);
    let solid = Solid::try_new(vec![shell]).map_err(|e| BrepError::InvalidGeometry(format!("sphere shell is not closed and oriented: {e:?}")))?;
    Ok(BrepSolid { inner: solid })
}
