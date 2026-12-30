//! Truck backend: wraps the existing [`BrepSolid`] kernel.
//!
//! Reference and fallback backend during the OCCT migration. Handle store is
//! a simple indexed slab; [`KernelBackend::release`] frees the slot.

use cadcraft_geom::Vec3;

use crate::BooleanKind;
use crate::backend::{KernelBackend, KernelCounts, KernelHandle, KernelMesh, Transform, finite3, positive_finite};
use crate::error::BrepError;
use crate::solid::BrepSolid;

/// Truck-kernel backend over [`BrepSolid`].
#[derive(Default)]
pub struct TruckBackend {
    solids: Vec<Option<BrepSolid>>,
    /// Released slot indices available for reuse (free-list, mirror of the C++
    /// helper's `g_free`): a long session does not grow the slab monotonically.
    free: Vec<u64>,
}

impl TruckBackend {
    /// New empty backend.
    pub fn new() -> Self {
        Self::default()
    }

    fn put(&mut self, solid: BrepSolid) -> KernelHandle {
        match self.free.pop() {
            Some(slot) => {
                self.solids[slot as usize] = Some(solid);
                KernelHandle(slot)
            }
            None => {
                self.solids.push(Some(solid));
                KernelHandle((self.solids.len() - 1) as u64)
            }
        }
    }

    fn get(&self, handle: KernelHandle) -> Result<&BrepSolid, BrepError> {
        self.solids.get(handle.0 as usize).and_then(|s| s.as_ref()).ok_or_else(|| BrepError::Backend(format!("truck: bad handle {}", handle.0)))
    }

    fn vec3(v: [f64; 3]) -> Vec3 {
        Vec3::new(v[0], v[1], v[2])
    }
}

impl KernelBackend for TruckBackend {
    fn name(&self) -> &'static str {
        "truck"
    }

    fn make_box(&mut self, origin: [f64; 3], size: [f64; 3]) -> Result<KernelHandle, BrepError> {
        let origin = finite3(origin)?;
        let size = finite3(size)?;
        for c in size {
            positive_finite(c, "box size component")?;
        }
        let solid = BrepSolid::box_dimensions(Self::vec3(origin), Self::vec3(size))?;
        Ok(self.put(solid))
    }

    fn make_cylinder(&mut self, center: [f64; 3], axis: [f64; 3], radius: f64, height: f64) -> Result<KernelHandle, BrepError> {
        let center = finite3(center)?;
        let axis = finite3(axis)?;
        let radius = positive_finite(radius, "cylinder radius")?;
        let height = positive_finite(height, "cylinder height")?;
        let solid = BrepSolid::cylinder(Self::vec3(center), radius, height, Self::vec3(axis))?;
        Ok(self.put(solid))
    }

    fn make_sphere(&mut self, center: [f64; 3], radius: f64) -> Result<KernelHandle, BrepError> {
        let center = finite3(center)?;
        let radius = positive_finite(radius, "sphere radius")?;
        let solid = BrepSolid::sphere(Self::vec3(center), radius)?;
        Ok(self.put(solid))
    }

    fn extrude(&mut self, profile: &[[f64; 3]], direction: [f64; 3]) -> Result<KernelHandle, BrepError> {
        if profile.len() < 3 {
            return Err(BrepError::InvalidGeometry("extrude profile needs >= 3 points".into()));
        }
        let direction = finite3(direction)?;
        let mut points = Vec::with_capacity(profile.len());
        for p in profile {
            let p = finite3(*p)?;
            points.push(Vec3::new(p[0], p[1], p[2]));
        }
        let solid = BrepSolid::extrude(&points, Self::vec3(direction))?;
        Ok(self.put(solid))
    }

    fn boolean(&mut self, op: BooleanKind, a: KernelHandle, b: KernelHandle) -> Result<KernelHandle, BrepError> {
        let (sa, sb) = (self.get(a)?, self.get(b)?);
        let result = match op {
            BooleanKind::Union => sa.union(sb)?,
            BooleanKind::Difference => sa.subtract(sb, crate::SubtractOptions::default())?,
            BooleanKind::Intersection => sa.intersect(sb)?,
        };
        Ok(self.put(result))
    }

    fn transform(&mut self, handle: KernelHandle, xform: Transform) -> Result<KernelHandle, BrepError> {
        let solid = self.get(handle)?;
        let result = match xform {
            Transform::Translate(delta) => solid.translate(Self::vec3(finite3(delta)?))?,
            Transform::Rotate { origin, axis, angle_deg } => {
                if !angle_deg.is_finite() {
                    return Err(BrepError::InvalidGeometry("rotate angle must be finite".into()));
                }
                solid.rotate(Self::vec3(finite3(origin)?), Self::vec3(finite3(axis)?), angle_deg.to_radians())?
            }
            Transform::Scale { origin, factor } => solid.scale(Self::vec3(finite3(origin)?), positive_finite(factor, "scale factor")?)?,
            Transform::Mirror { origin, normal } => solid.mirror(Self::vec3(finite3(origin)?), Self::vec3(finite3(normal)?))?,
        };
        Ok(self.put(result))
    }

    fn volume(&mut self, handle: KernelHandle) -> Result<f64, BrepError> {
        self.get(handle)?.volume()
    }

    fn surface_area(&mut self, handle: KernelHandle) -> Result<f64, BrepError> {
        self.get(handle)?.surface_area()
    }

    fn bounds(&mut self, handle: KernelHandle) -> Result<([f64; 3], [f64; 3]), BrepError> {
        let b = self.get(handle)?.try_bounding_box()?;
        Ok(([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]))
    }

    fn is_valid(&mut self, handle: KernelHandle) -> Result<bool, BrepError> {
        // Truck exposes validity through its mesh topology report.
        let mesh = self.get(handle)?.triangulate(0.1)?;
        let report = mesh.analyze_topology(1e-6);
        Ok(report.open_edges == 0
            && report.non_manifold_edges == 0
            && report.degenerate_faces == 0
            && report.consistent_orientation
            && report.all_finite)
    }

    fn counts(&mut self, handle: KernelHandle) -> Result<KernelCounts, BrepError> {
        // Truck's public API exposes shells (boundaries) but not face counts.
        let shells = self.get(handle)?.boundaries_count() as u64;
        let solids = if self.get(handle)?.is_empty() { 0 } else { 1 };
        Ok(KernelCounts { faces: 0, shells, solids })
    }

    fn unify_same_domain(&mut self, handle: KernelHandle) -> Result<KernelHandle, BrepError> {
        let _ = self.get(handle)?;
        Err(BrepError::Backend("truck: unify_same_domain is not available in the Truck backend".into()))
    }

    fn mesh(&mut self, handle: KernelHandle, deflection: f64) -> Result<KernelMesh, BrepError> {
        let deflection = positive_finite(deflection, "mesh deflection")?;
        let mesh = self.get(handle)?.triangulate(deflection)?;
        let mut positions = Vec::with_capacity(mesh.positions.len());
        for p in &mesh.positions {
            positions.push([p.x, p.y, p.z]);
        }
        let mut indices = Vec::with_capacity(mesh.triangles.len());
        for t in &mesh.triangles {
            indices.push([t[0] as u32, t[1] as u32, t[2] as u32]);
        }
        Ok(KernelMesh { positions, indices })
    }

    fn export_stl(&mut self, handle: KernelHandle, deflection: f64) -> Result<Vec<u8>, BrepError> {
        let deflection = positive_finite(deflection, "stl deflection")?;
        let mesh = self.get(handle)?.triangulate(deflection)?;
        mesh.to_stl_binary_bytes()
    }

    fn serialize(&mut self, handle: KernelHandle) -> Result<Vec<u8>, BrepError> {
        Ok(self.get(handle)?.to_snapshot()?.payload)
    }

    fn deserialize(&mut self, payload: &[u8]) -> Result<KernelHandle, BrepError> {
        let snapshot = crate::BrepSnapshot::new(payload.to_vec());
        snapshot.validate_compatibility()?;
        let solid = BrepSolid::from_snapshot(&snapshot)?;
        Ok(self.put(solid))
    }

    fn release(&mut self, handle: KernelHandle) -> Result<(), BrepError> {
        let slot = self.solids.get_mut(handle.0 as usize).ok_or_else(|| BrepError::Backend(format!("truck: bad handle {}", handle.0)))?;
        if slot.is_none() {
            // Double release: pushing the slot into the free-list twice would
            // hand the same slot to two live handles.
            return Err(BrepError::Backend(format!("truck: handle {} already released", handle.0)));
        }
        *slot = None;
        self.free.push(handle.0);
        Ok(())
    }
}
