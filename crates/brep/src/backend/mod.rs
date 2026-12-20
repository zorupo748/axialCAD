//! Backend-independent geometric kernel interface.
//!
//! All solid-kernel access goes through [`KernelBackend`]. Two backends
//! exist during the migration (see `docs/adr/0002-occt-kernel.md`):
//!
//! - [`TruckBackend`] — wraps the existing [`crate::BrepSolid`] (Truck kernel,
//!   reference and fallback during the migration).
//! - [`ipc::OcctProcessBackend`] — client of the isolated OCCT helper process
//!   (`geom/occt-helper/`), native targets only, zero `unsafe`.
//!
//! Selection happens at the call site (environment `AXIALCAD_KERNEL`, default
//! `truck`). **Never silently substitute a failed OCCT operation with Truck**:
//! backend errors are returned to the caller and logged.

#[cfg(not(target_arch = "wasm32"))]
pub mod ipc;
mod truck;

#[cfg(not(target_arch = "wasm32"))]
pub use ipc::OcctProcessBackend;
pub use truck::TruckBackend;

use crate::error::BrepError;

/// Opaque handle to a solid evaluated by a backend. Only meaningful within
/// the backend that produced it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KernelHandle(pub u64);

/// Spatial transformation applied to a solid (produces a new handle).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Transform {
    /// Translation by `delta`.
    Translate([f64; 3]),
    /// Rotation about `axis` through `origin`, `angle_deg` in degrees.
    Rotate { origin: [f64; 3], axis: [f64; 3], angle_deg: f64 },
    /// Uniform positive scale about `origin`.
    Scale { origin: [f64; 3], factor: f64 },
    /// Mirror across the plane through `origin` with `normal`.
    Mirror { origin: [f64; 3], normal: [f64; 3] },
}

/// Topological counts of an evaluated solid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KernelCounts {
    /// B-rep faces.
    pub faces: u64,
    /// Shells (a solid with an internal cavity has 2).
    pub shells: u64,
    /// Solids in the result (a boolean can yield a compound).
    pub solids: u64,
}

/// Tessellated mesh for visualization and export.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KernelMesh {
    /// Vertex positions (f32, rendering precision).
    pub positions: Vec<[f32; 3]>,
    /// Triangle indices into `positions`.
    pub indices: Vec<[u32; 3]>,
}

impl KernelMesh {
    /// Number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.indices.len()
    }

    /// Signed volume via the divergence theorem (mesh approximation).
    pub fn signed_volume(&self) -> f64 {
        let mut vol = 0.0;
        for tri in &self.indices {
            let a = self.positions[tri[0] as usize];
            let b = self.positions[tri[1] as usize];
            let c = self.positions[tri[2] as usize];
            vol += (a[0] as f64 * (b[1] as f64 * c[2] as f64 - b[2] as f64 * c[1] as f64)
                - a[1] as f64 * (b[0] as f64 * c[2] as f64 - b[2] as f64 * c[0] as f64)
                + a[2] as f64 * (b[0] as f64 * c[1] as f64 - b[1] as f64 * c[0] as f64))
                / 6.0;
        }
        vol
    }
}

/// Backend-independent geometric kernel interface (phase 1 of the OCCT
/// migration; see `docs/adr/0002-occt-kernel.md`).
///
/// Handles are backend-local. Every method returns [`BrepError`] on failure;
/// backends must never panic on hostile input.
pub trait KernelBackend {
    /// Human-readable backend name (for logs and error reports).
    fn name(&self) -> &'static str;

    /// Axis-aligned box from `origin` with `size`.
    fn make_box(&mut self, origin: [f64; 3], size: [f64; 3]) -> Result<KernelHandle, BrepError>;

    /// Cylinder with base center `center`, direction `axis`, `radius`, `height`.
    fn make_cylinder(&mut self, center: [f64; 3], axis: [f64; 3], radius: f64, height: f64) -> Result<KernelHandle, BrepError>;

    /// Sphere at `center` with `radius`.
    fn make_sphere(&mut self, center: [f64; 3], radius: f64) -> Result<KernelHandle, BrepError>;

    /// Extrude a closed planar polygon `profile` (XY at `base_z`) along `direction`.
    fn extrude(&mut self, profile: &[[f64; 2]], base_z: f64, direction: [f64; 3]) -> Result<KernelHandle, BrepError>;

    /// Boolean operation: `op` ∈ {union, difference (a − b), intersection}.
    fn boolean(&mut self, op: crate::BooleanKind, a: KernelHandle, b: KernelHandle) -> Result<KernelHandle, BrepError>;

    /// Apply a spatial transformation, producing a new handle.
    fn transform(&mut self, handle: KernelHandle, xform: Transform) -> Result<KernelHandle, BrepError>;

    /// Volume of the solid.
    fn volume(&mut self, handle: KernelHandle) -> Result<f64, BrepError>;

    /// Surface area of the solid.
    fn surface_area(&mut self, handle: KernelHandle) -> Result<f64, BrepError>;

    /// Axis-aligned bounding box `(min, max)`.
    fn bounds(&mut self, handle: KernelHandle) -> Result<([f64; 3], [f64; 3]), BrepError>;

    /// Topological validity according to the backend's own checker.
    fn is_valid(&mut self, handle: KernelHandle) -> Result<bool, BrepError>;

    /// Face/shell/solid counts.
    fn counts(&mut self, handle: KernelHandle) -> Result<KernelCounts, BrepError>;

    /// Merge coplanar same-domain faces, producing a new handle.
    /// Backends without this operation return an error (never a silent no-op).
    fn unify_same_domain(&mut self, handle: KernelHandle) -> Result<KernelHandle, BrepError>;

    /// Tessellate with the given chordal `deflection`.
    fn mesh(&mut self, handle: KernelHandle, deflection: f64) -> Result<KernelMesh, BrepError>;

    /// Binary STL bytes of the tessellated solid.
    fn export_stl(&mut self, handle: KernelHandle, deflection: f64) -> Result<Vec<u8>, BrepError>;

    /// Serialize the evaluated B-rep to an opaque payload (backend-specific
    /// format; persistence layers must tag it with the backend name).
    fn serialize(&mut self, handle: KernelHandle) -> Result<Vec<u8>, BrepError>;

    /// Restore a solid from a payload produced by [`KernelBackend::serialize`]
    /// of the same backend.
    fn deserialize(&mut self, payload: &[u8]) -> Result<KernelHandle, BrepError>;

    /// Release a handle (the solid may be freed by the backend).
    fn release(&mut self, handle: KernelHandle) -> Result<(), BrepError>;
}

/// Validate that a point triple is finite (hostile-input guard shared by
/// backends).
pub(crate) fn finite3(v: [f64; 3]) -> Result<[f64; 3], BrepError> {
    if v.iter().all(|c| c.is_finite()) { Ok(v) } else { Err(BrepError::InvalidGeometry(format!("non-finite coordinate in {v:?}"))) }
}

/// Validate a positive finite scalar.
pub(crate) fn positive_finite(v: f64, what: &str) -> Result<f64, BrepError> {
    if v.is_finite() && v > 0.0 { Ok(v) } else { Err(BrepError::InvalidGeometry(format!("{what} must be positive and finite, got {v}"))) }
}
