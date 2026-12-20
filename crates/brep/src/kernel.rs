//! Backend registry and backend-aware recipe evaluation (OCCT migration,
//! `docs/adr/0002-occt-kernel.md`).
//!
//! The active backend is selected once per process by the environment
//! variable `AXIALCAD_KERNEL` (`truck` default, `occt` for the OCCT helper
//! process) and can be overridden programmatically with
//! [`force_backend`] (tests, launchers). The OCCT backend is a **single
//! persistent helper process** per application run — never one process per
//! operation.
//!
//! Rules enforced here (project AGENTS.md):
//! - **No silent fallback**: if the OCCT helper fails to start or dies, every
//!   operation returns a clear error; the backend never switches to Truck
//!   implicitly. Recovery from a dead helper respawns the *same* OCCT backend
//!   on the next operation (recipes re-evaluate from scratch, so no document
//!   data is lost).
//! - Documents store recipes, not B-reps: [`EvaluatedSolid`] keeps only a
//!   serialized payload for the OCCT path, and helper handles are released
//!   immediately after each use.

#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use cadcraft_doc::Face3d;
use cadcraft_doc::solid3d::Bounds3;
use cadcraft_geom::Vec3;

#[cfg(not(target_arch = "wasm32"))]
use crate::BooleanKind;
use crate::backend::{KernelBackend, KernelCounts, TruckBackend};
#[cfg(not(target_arch = "wasm32"))]
use crate::backend::{KernelHandle, Transform};
use crate::error::BrepError;
use crate::mesh::TriangleMesh;
#[cfg(not(target_arch = "wasm32"))]
use crate::recipe::FeatureOp;
use crate::recipe::{EvaluateRecipe, Recipe};
use crate::solid::BrepSolid;

/// Available kernel backends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    /// Built-in pure-Rust Truck kernel (default, reference during migration).
    Truck,
    /// Open CASCADE 7.9.3 via the isolated helper process (native only).
    Occt,
}

enum Holder {
    Truck(TruckBackend),
    #[cfg(not(target_arch = "wasm32"))]
    Occt(crate::backend::OcctProcessBackend),
    /// Backend initialization failed; every operation reports this error
    /// until [`reset_backend`] or [`force_backend`] is called. Never falls
    /// back to another backend silently.
    Failed(String),
}

static HOLDER: OnceLock<Mutex<Holder>> = OnceLock::new();

fn init_from_env() -> Holder {
    let kind = std::env::var("AXIALCAD_KERNEL").unwrap_or_else(|_| "truck".to_string());
    match kind.as_str() {
        "truck" => Holder::Truck(TruckBackend::new()),
        "occt" => spawn_occt(),
        other => Holder::Failed(format!("unknown AXIALCAD_KERNEL value '{other}' (expected 'truck' or 'occt')")),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_occt() -> Holder {
    match crate::backend::OcctProcessBackend::spawn() {
        Ok(client) => Holder::Occt(client),
        Err(e) => Holder::Failed(format!(
            "OCCT helper unavailable: {e}. Set AXIALCAD_OCCT_HELPER to the helper binary path (see geom/occt-helper/README.md)."
        )),
    }
}

#[cfg(target_arch = "wasm32")]
fn spawn_occt() -> Holder {
    Holder::Failed("the OCCT backend is not available on wasm32; set AXIALCAD_KERNEL=truck (web builds keep the Truck kernel)".into())
}

fn holder() -> &'static Mutex<Holder> {
    HOLDER.get_or_init(|| Mutex::new(init_from_env()))
}

/// Name of the active backend ("truck", "occt" or "unavailable").
pub fn backend_name() -> &'static str {
    match holder().lock() {
        Ok(guard) => match &*guard {
            Holder::Truck(_) => "truck",
            #[cfg(not(target_arch = "wasm32"))]
            Holder::Occt(_) => "occt",
            Holder::Failed(_) => "unavailable",
        },
        Err(_) => "unavailable",
    }
}

/// Replace the active backend (tests and launchers). Re-initializes the
/// holder; for `Occt` this spawns a fresh helper process. On failure the
/// holder records the error and every operation reports it (no fallback).
pub fn force_backend(kind: BackendKind) -> Result<(), BrepError> {
    let new_holder = match kind {
        BackendKind::Truck => Holder::Truck(TruckBackend::new()),
        BackendKind::Occt => spawn_occt(),
    };
    let failed = match &new_holder {
        Holder::Failed(e) => Some(e.clone()),
        _ => None,
    };
    match holder().lock() {
        Ok(mut guard) => *guard = new_holder,
        Err(_) => return Err(BrepError::Backend("kernel backend lock poisoned".into())),
    }
    match failed {
        Some(e) => Err(BrepError::Backend(e)),
        None => Ok(()),
    }
}

/// Re-initialize the backend from the environment (e.g. after fixing the
/// helper setup). Existing documents are unaffected: they store recipes.
pub fn reset_backend() {
    if let Ok(mut guard) = holder().lock() {
        *guard = init_from_env();
    }
}

/// Test hook: kill the OCCT helper process to simulate a kernel crash.
/// Returns `false` when the active backend is not a live OCCT helper.
/// The in-flight operation fails with a transport error; the registry
/// respawns the same OCCT backend on the next operation (never Truck).
#[doc(hidden)]
pub fn debug_kill_occt_helper() -> bool {
    match holder().lock() {
        Ok(mut guard) => match &mut *guard {
            #[cfg(not(target_arch = "wasm32"))]
            Holder::Occt(client) => {
                client.kill();
                true
            }
            _ => false,
        },
        Err(_) => false,
    }
}

/// Diagnostic snapshot of the active backend, for `query.kernel`, the UI
/// status bar and MCP inspection. Never falls back: a failed helper reports
/// `ok: false` with its error.
pub fn backend_status() -> serde_json::Value {
    match holder().lock() {
        Ok(guard) => match &*guard {
            Holder::Truck(_) => serde_json::json!({
                "backend": "truck",
                "helper": "in-process",
                "ok": true,
            }),
            #[cfg(not(target_arch = "wasm32"))]
            Holder::Occt(client) => serde_json::json!({
                "backend": "occt",
                "helper": if client.is_dead() { "dead" } else { "running" },
                "ok": !client.is_dead(),
            }),
            Holder::Failed(e) => serde_json::json!({
                "backend": "unavailable",
                "ok": false,
                "error": e,
            }),
        },
        Err(_) => serde_json::json!({
            "backend": "unavailable",
            "ok": false,
            "error": "kernel backend lock poisoned",
        }),
    }
}

/// Run a closure with the active backend. If the OCCT helper died, the dead
/// client is dropped and a fresh helper is spawned for the *next* call; the
/// in-flight operation still returns its error (no silent retry, no fallback).
pub fn with_backend<R>(f: impl FnOnce(&mut dyn KernelBackend) -> Result<R, BrepError>) -> Result<R, BrepError> {
    let mut guard = holder().lock().map_err(|_| BrepError::Backend("kernel backend lock poisoned".into()))?;
    match &mut *guard {
        Holder::Truck(b) => f(b),
        #[cfg(not(target_arch = "wasm32"))]
        Holder::Occt(client) => {
            let result = f(client);
            if client.is_dead() {
                // Helper died mid-operation: drop it and respawn the same
                // backend for the next operation. The current operation
                // still returns its error; the document (recipes) is intact.
                eprintln!("axialCAD kernel: OCCT helper terminated; respawning on next operation (document intact)");
                *client = match crate::backend::OcctProcessBackend::spawn() {
                    Ok(fresh) => fresh,
                    Err(e) => {
                        *guard = Holder::Failed(format!("OCCT helper respawn failed: {e}"));
                        return result;
                    }
                };
            }
            result
        }
        Holder::Failed(e) => Err(BrepError::Backend(e.clone())),
    }
}

/// Result of evaluating a recipe with the active backend.
///
/// The evaluated B-rep itself is never stored in the document (recipes are
/// the durable format); this struct carries the derived data commands need
/// plus an opaque representation for on-demand meshing.
pub struct EvaluatedSolid {
    /// Axis-aligned bounding box.
    pub bbox: Bounds3,
    /// Shell count (boundaries) of the evaluated solid.
    pub boundaries: u64,
    /// Topological validity according to the backend's checker.
    pub valid: bool,
    /// Face/shell/solid counts (faces is 0 on Truck: its public API does not
    /// expose face counts).
    pub counts: KernelCounts,
    /// Name of the backend that produced this evaluation.
    pub backend: &'static str,
    /// Kernel-reported volume (NaN if unavailable).
    pub volume: f64,
    /// Kernel-reported surface area (NaN if unavailable).
    pub surface_area: f64,
    repr: Repr,
}

enum Repr {
    Truck(BrepSolid),
    #[cfg(not(target_arch = "wasm32"))]
    Occt(Vec<u8>),
}

impl EvaluatedSolid {
    /// Whether the evaluation produced no solid volume.
    pub fn is_empty(&self) -> bool {
        self.counts.solids == 0
    }

    /// Tessellate at `tol` (chordal deflection) through the owning backend.
    pub fn mesh(&self, tol: f64) -> Result<TriangleMesh, BrepError> {
        match &self.repr {
            Repr::Truck(solid) => solid.triangulate(tol),
            #[cfg(not(target_arch = "wasm32"))]
            Repr::Occt(payload) => with_backend(|b| {
                let h = b.deserialize(payload)?;
                let result = b.mesh(h, tol);
                let _ = b.release(h);
                result
            })
            .map(|m| kernel_mesh_to_triangle_mesh(&m)),
        }
    }

    /// Render-cache faces at `tol`; empty when tessellation fails (matches the
    /// historical `unwrap_or_default` behaviour of the command paths).
    pub fn faces(&self, tol: f64) -> Vec<Face3d> {
        self.mesh(tol).map(|m| m.to_face3d_mesh()).unwrap_or_default()
    }
}

/// Evaluate a recipe with the active backend.
///
/// Dispatch is decided by the holder itself, not by [`backend_name`]:
/// a `Failed` holder must report its recorded error through
/// [`with_backend`] — it must never silently evaluate with Truck
/// (project rule: no silent fallback).
pub fn evaluate(recipe: &Recipe) -> Result<EvaluatedSolid, BrepError> {
    let is_truck = match holder().lock() {
        Ok(guard) => matches!(&*guard, Holder::Truck(_)),
        // Poisoned lock: let with_backend report the error.
        Err(_) => false,
    };
    if is_truck { evaluate_truck(recipe) } else { evaluate_occt(recipe) }
}

fn evaluate_truck(recipe: &Recipe) -> Result<EvaluatedSolid, BrepError> {
    // Existing Truck path, unchanged (keeps the coplanar through-bore fast
    // path and all BUG-006 fixes in vendor/truck).
    let solid = recipe.evaluate()?;
    let bbox = solid.bounding_box();
    let boundaries = solid.boundaries_count() as u64;
    let is_empty = solid.is_empty();
    let valid = match solid.triangulate(0.1) {
        Ok(mesh) => {
            let report = mesh.analyze_topology(1e-6);
            report.open_edges == 0
                && report.non_manifold_edges == 0
                && report.degenerate_faces == 0
                && report.consistent_orientation
                && report.all_finite
        }
        Err(_) => false,
    };
    let volume = solid.volume().unwrap_or(f64::NAN);
    let surface_area = solid.surface_area().unwrap_or(f64::NAN);
    Ok(EvaluatedSolid {
        bbox,
        boundaries,
        valid,
        counts: KernelCounts { faces: 0, shells: boundaries, solids: if is_empty { 0 } else { 1 } },
        backend: "truck",
        volume,
        surface_area,
        repr: Repr::Truck(solid),
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn evaluate_occt(recipe: &Recipe) -> Result<EvaluatedSolid, BrepError> {
    with_backend(|b| {
        let (final_handle, all_handles) = evaluate_recipe_on(b, recipe)?;
        let result = (|| {
            let counts = b.counts(final_handle)?;
            if counts.solids == 0 {
                // Empty result (e.g. disjoint intersection): report it as an
                // empty evaluation so the engine rejects it with its own
                // "empty solid" error instead of a helper "empty bounds"
                // failure. No bounds/volume queries on a void shape.
                return Ok(EvaluatedSolid {
                    bbox: Bounds3::EMPTY,
                    boundaries: counts.shells,
                    valid: true,
                    counts,
                    backend: "occt",
                    volume: 0.0,
                    surface_area: 0.0,
                    repr: Repr::Occt(Vec::new()),
                });
            }
            let (min, max) = b.bounds(final_handle)?;
            let volume = b.volume(final_handle).unwrap_or(f64::NAN);
            let surface_area = b.surface_area(final_handle).unwrap_or(f64::NAN);
            let valid = b.is_valid(final_handle).unwrap_or(false);
            let payload = b.serialize(final_handle)?;
            Ok(EvaluatedSolid {
                bbox: Bounds3::new(Vec3::new(min[0], min[1], min[2]), Vec3::new(max[0], max[1], max[2])),
                boundaries: counts.shells,
                valid,
                counts,
                backend: "occt",
                volume,
                surface_area,
                repr: Repr::Occt(payload),
            })
        })();
        for h in all_handles {
            let _ = b.release(h);
        }
        result
    })
}

#[cfg(target_arch = "wasm32")]
fn evaluate_occt(_recipe: &Recipe) -> Result<EvaluatedSolid, BrepError> {
    Err(BrepError::Backend("the OCCT backend is not available on wasm32".into()))
}

/// Walk a recipe's features through a backend, returning the final handle and
/// every handle created (caller releases them). Feature semantics mirror
/// `Recipe::evaluate` minus the Truck-specific coplanar through-bore fast
/// path (OCCT handles through-bores natively).
#[cfg(not(target_arch = "wasm32"))]
fn evaluate_recipe_on(b: &mut dyn KernelBackend, recipe: &Recipe) -> Result<(KernelHandle, Vec<KernelHandle>), BrepError> {
    let mut solids: HashMap<u64, KernelHandle> = HashMap::new();
    let mut all: Vec<KernelHandle> = Vec::new();
    let mut walk = || -> Result<KernelHandle, BrepError> {
        let mut last_id: Option<u64> = None;
        for feature in &recipe.features {
            let get = |id: &u64, what: &str| -> Result<KernelHandle, BrepError> {
                solids.get(id).copied().ok_or_else(|| BrepError::InvalidGeometry(format!("recipe reference {what} feature id {id} not found")))
            };
            let h = match &feature.op {
                FeatureOp::Box { origin, size } => b.make_box([origin.x, origin.y, origin.z], [size.x, size.y, size.z])?,
                FeatureOp::Cylinder { center, radius, height, axis } => {
                    b.make_cylinder([center.x, center.y, center.z], [axis.x, axis.y, axis.z], *radius, *height)?
                }
                FeatureOp::Sphere { center, radius } => b.make_sphere([center.x, center.y, center.z], *radius)?,
                FeatureOp::Extrusion { profile, direction } => {
                    let pts: Vec<[f64; 3]> = profile.iter().map(|p| [p.x, p.y, p.z]).collect();
                    b.extrude(&pts, [direction.x, direction.y, direction.z])?
                }
                FeatureOp::Translation { target_id, delta } => {
                    let t = get(target_id, "translation target")?;
                    b.transform(t, Transform::Translate([delta.x, delta.y, delta.z]))?
                }
                FeatureOp::Rotation { target_id, origin, axis, angle } => {
                    let t = get(target_id, "rotation target")?;
                    b.transform(
                        t,
                        Transform::Rotate { origin: [origin.x, origin.y, origin.z], axis: [axis.x, axis.y, axis.z], angle_deg: angle.to_degrees() },
                    )?
                }
                FeatureOp::Scale { target_id, origin, factor } => {
                    let t = get(target_id, "scale target")?;
                    b.transform(t, Transform::Scale { origin: [origin.x, origin.y, origin.z], factor: *factor })?
                }
                FeatureOp::Mirror { target_id, origin, normal } => {
                    let t = get(target_id, "mirror target")?;
                    b.transform(t, Transform::Mirror { origin: [origin.x, origin.y, origin.z], normal: [normal.x, normal.y, normal.z] })?
                }
                FeatureOp::Boolean { kind, target_id, tool_id, .. } => {
                    let target = get(target_id, "boolean target")?;
                    let tool = get(tool_id, "boolean tool")?;
                    let kind = match kind {
                        BooleanKind::Union => BooleanKind::Union,
                        BooleanKind::Difference => BooleanKind::Difference,
                        BooleanKind::Intersection => BooleanKind::Intersection,
                    };
                    b.boolean(kind, target, tool)?
                }
            };
            all.push(h);
            solids.insert(feature.id, h);
            last_id = Some(feature.id);
        }
        let id = last_id.ok_or_else(|| BrepError::InvalidGeometry("empty recipe cannot be evaluated".into()))?;
        solids.get(&id).copied().ok_or_else(|| BrepError::InvalidGeometry("recipe final feature not found".into()))
    };
    match walk() {
        Ok(h) => Ok((h, all)),
        Err(e) => {
            for h in all {
                let _ = b.release(h);
            }
            Err(e)
        }
    }
}

/// Convert a backend-agnostic [`crate::backend::KernelMesh`] into the
/// engine's [`TriangleMesh`] currency type (f64 positions, computed normals).
pub fn kernel_mesh_to_triangle_mesh(m: &crate::backend::KernelMesh) -> TriangleMesh {
    let mut positions = Vec::with_capacity(m.positions.len());
    for p in &m.positions {
        positions.push(Vec3::new(p[0] as f64, p[1] as f64, p[2] as f64));
    }
    let mut triangles = Vec::with_capacity(m.indices.len());
    let mut normals = Vec::with_capacity(m.indices.len());
    for t in &m.indices {
        triangles.push([t[0] as usize, t[1] as usize, t[2] as usize]);
        let a = m.positions[t[0] as usize];
        let b = m.positions[t[1] as usize];
        let c = m.positions[t[2] as usize];
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let mut n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len > 0.0 {
            n[0] /= len;
            n[1] /= len;
            n[2] /= len;
        }
        normals.push(Vec3::new(n[0] as f64, n[1] as f64, n[2] as f64));
    }
    TriangleMesh { positions, triangles, normals }
}
