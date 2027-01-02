//! Backend registry and backend-aware recipe evaluation (OCCT migration,
//! `docs/adr/0002-occt-kernel.md`).
//!
//! Desktop builds use OCCT (the isolated helper process) and the web build
//! uses Truck, which is all it can run. The environment variable
//! `AXIALCAD_KERNEL` (`occt` or `truck`) overrides that once per process, and
//! the backend can be overridden programmatically with
//! [`force_backend`] (tests, launchers). The OCCT backend is a **single
//! persistent helper process** per application run — never one process per
//! operation.
//!
//! Rules enforced here (project AGENTS.md):
//! - **No silent fallback**: if the OCCT helper fails to start or dies, every
//!   operation returns a clear error; the backend never switches to Truck
//!   implicitly. Recovery starts the *same* OCCT backend again on the next
//!   operation (recipes re-evaluate from scratch, so no document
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
    /// Built-in pure-Rust Truck kernel (default of the web build).
    Truck,
    /// Open CASCADE via the isolated helper process (native only, default).
    Occt,
}

/// Kernel used when `AXIALCAD_KERNEL` does not name one.
pub const DEFAULT_BACKEND: BackendKind = if cfg!(target_arch = "wasm32") { BackendKind::Truck } else { BackendKind::Occt };

enum Holder {
    Truck(TruckBackend),
    #[cfg(not(target_arch = "wasm32"))]
    Occt(crate::backend::OcctProcessBackend),
    /// The OCCT helper is not running. Every operation tries to start it once
    /// more and reports the error if it cannot. Never falls back to another
    /// backend silently.
    Unavailable(String),
    /// `AXIALCAD_KERNEL` names no known kernel; every operation says so until
    /// [`reset_backend`] or [`force_backend`] is called.
    Misconfigured(String),
}

static HOLDER: OnceLock<Mutex<Holder>> = OnceLock::new();

/// Which backend is in use, without waiting for a calculation that holds it.
fn configured_kind() -> &'static str {
    match holder().try_lock().as_deref() {
        Ok(Holder::Truck(_)) => "truck",
        #[cfg(not(target_arch = "wasm32"))]
        Ok(Holder::Occt(_)) => "occt",
        Ok(_) => "unavailable",
        Err(_) if std::env::var("AXIALCAD_KERNEL").is_ok_and(|k| k == "truck") => "truck",
        Err(_) => "occt",
    }
}

fn init_from_env() -> Holder {
    match std::env::var("AXIALCAD_KERNEL").unwrap_or_default().as_str() {
        "" => new_holder(DEFAULT_BACKEND),
        "truck" => new_holder(BackendKind::Truck),
        "occt" => new_holder(BackendKind::Occt),
        other => Holder::Misconfigured(format!("unknown AXIALCAD_KERNEL value '{other}' (expected 'occt' or 'truck')")),
    }
}

fn new_holder(kind: BackendKind) -> Holder {
    match kind {
        BackendKind::Truck => Holder::Truck(TruckBackend::new()),
        BackendKind::Occt => spawn_occt(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_occt() -> Holder {
    match crate::backend::OcctProcessBackend::spawn() {
        Ok(client) => Holder::Occt(client),
        Err(e) => Holder::Unavailable(format!(
            "the 3D kernel (Open CASCADE helper) is not available: {e}. Reinstall axialCAD, or build the helper with geom/occt-helper/build.sh and set AXIALCAD_OCCT_HELPER to its path"
        )),
    }
}

#[cfg(target_arch = "wasm32")]
fn spawn_occt() -> Holder {
    Holder::Unavailable("the OCCT backend is not available on wasm32; set AXIALCAD_KERNEL=truck (web builds keep the Truck kernel)".into())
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
            Holder::Unavailable(_) | Holder::Misconfigured(_) => "unavailable",
        },
        Err(_) => "unavailable",
    }
}

/// Replace the active backend (tests and launchers). Re-initializes the
/// holder; for `Occt` this spawns a fresh helper process. On failure the
/// holder records the error and every operation reports it (no fallback).
pub fn force_backend(kind: BackendKind) -> Result<(), BrepError> {
    let new_holder = new_holder(kind);
    let failed = match &new_holder {
        Holder::Unavailable(e) | Holder::Misconfigured(e) => Some(e.clone()),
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
    // Asked for by status reports on the UI thread: never wait for a calculation to end, but
    // answer with what was last seen.
    static LAST: Mutex<Option<serde_json::Value>> = Mutex::new(None);
    let lock = match holder().try_lock() {
        Ok(guard) => Ok(guard),
        Err(std::sync::TryLockError::WouldBlock) => {
            let last = LAST.lock().ok().and_then(|last| last.clone());
            return last.unwrap_or_else(|| serde_json::json!({ "backend": configured_kind(), "ok": true, "busy": true }));
        }
        Err(std::sync::TryLockError::Poisoned(_)) => Err(()),
    };
    let status = match lock {
        Ok(mut guard) => match &mut *guard {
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
                "version": client.occt_version(),
                "path": client.program().to_string_lossy(),
            }),
            Holder::Unavailable(e) | Holder::Misconfigured(e) => serde_json::json!({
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
    };
    if let Ok(mut last) = LAST.lock() {
        *last = Some(status.clone());
    }
    status
}

/// Run a closure with the active backend. A helper that died or never started
/// is started again first; the operation during which it dies still returns
/// its error (no silent retry, no fallback).
pub fn with_backend<R>(f: impl FnOnce(&mut dyn KernelBackend) -> Result<R, BrepError>) -> Result<R, BrepError> {
    // A thread inside [`isolated`] has a helper of its own.
    #[cfg(not(target_arch = "wasm32"))]
    if OWN.with(|own| own.borrow().is_some()) {
        return OWN.with(|own| match own.try_borrow_mut() {
            Ok(mut own) => match own.as_mut() {
                Some(client) => f(client),
                None => Err(BrepError::Backend("kernel helper of this calculation is gone".into())),
            },
            Err(_) => Err(BrepError::Backend("kernel helper of this calculation is already in use".into())),
        });
    }
    let mut guard = holder().lock().map_err(|_| BrepError::Backend("kernel backend lock poisoned".into()))?;
    let restart = match &mut *guard {
        #[cfg(not(target_arch = "wasm32"))]
        Holder::Occt(client) => client.is_dead(),
        Holder::Unavailable(_) => true,
        _ => false,
    };
    if restart {
        *guard = spawn_occt();
    }
    match &mut *guard {
        Holder::Truck(b) => f(b),
        #[cfg(not(target_arch = "wasm32"))]
        Holder::Occt(client) => {
            let result = f(client);
            if client.is_dead() {
                eprintln!("axialCAD kernel: OCCT helper terminated; it starts again on the next operation (document intact)");
            }
            result
        }
        Holder::Unavailable(e) | Holder::Misconfigured(e) => Err(BrepError::Backend(e.clone())),
    }
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static OWN: std::cell::RefCell<Option<crate::backend::OcctProcessBackend>> = const { std::cell::RefCell::new(None) };
}

/// Run a long calculation with a kernel helper of its own on this thread, so that nothing else
/// waits for it. Setting `cancel` kills that helper, which ends the calculation with an error.
/// With a backend other than OCCT, or when no helper starts, `f` uses the shared backend.
#[cfg(not(target_arch = "wasm32"))]
pub fn isolated<R>(cancel: std::sync::Arc<std::sync::atomic::AtomicBool>, f: impl FnOnce() -> R) -> R {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            OWN.with(|own| {
                if let Ok(mut own) = own.try_borrow_mut() {
                    *own = None;
                }
            });
        }
    }
    let shared_is_occt = configured_kind() == "occt";
    let client = shared_is_occt.then(crate::backend::OcctProcessBackend::spawn_for_background).and_then(Result::ok);
    let _clear = Clear;
    if let Some(mut client) = client {
        client.cancel_with(cancel);
        OWN.with(|own| *own.borrow_mut() = Some(client));
    }
    f()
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

    /// [`Self::mesh`] with an angular deflection as well (radians), for printing.
    pub fn mesh_with(&self, tol: f64, angle: f64) -> Result<TriangleMesh, BrepError> {
        match &self.repr {
            Repr::Truck(solid) => solid.triangulate(tol),
            #[cfg(not(target_arch = "wasm32"))]
            Repr::Occt(payload) => with_backend(|b| {
                let h = b.deserialize(payload)?;
                let result = b.mesh_with_angle(h, tol, angle);
                let _ = b.release(h);
                result
            })
            .map(|m| kernel_mesh_to_triangle_mesh(&m)),
        }
    }

    /// Tessellate for display: like [`Self::mesh`], with `tol` loosened on very
    /// large solids. A fixed 0.05 chord on a sphere a kilometre wide would ask
    /// for many millions of triangles that no screen can show.
    pub fn display_mesh(&self, tol: f64) -> Result<TriangleMesh, BrepError> {
        self.mesh(tol.max(self.bbox.size().len() * MAX_DISPLAY_DETAIL))
    }

    /// Faces to draw at `tol` (see [`Self::display_mesh`]). A failure is an
    /// error, not an empty list: a solid without faces would be in the drawing
    /// but invisible.
    pub fn faces(&self, tol: f64) -> Result<Vec<Face3d>, BrepError> {
        let faces = self.display_mesh(tol)?.to_face3d_mesh();
        if faces.is_empty() { Err(BrepError::InvalidGeometry("the solid could not be tessellated for display".into())) } else { Ok(faces) }
    }
}

/// Distance under which OCCT takes two points for the same one (`Precision::Confusion`).
#[cfg(not(target_arch = "wasm32"))]
const OCCT_PRECISION: f64 = 1e-7;

/// Finest display chord error, as a fraction of the solid's diagonal.
const MAX_DISPLAY_DETAIL: f64 = 1e-4;

/// Evaluate a recipe with the active backend.
///
/// The dispatch decision is taken inside [`with_backend`], while the registry
/// lock is held for the whole evaluation: a concurrent [`force_backend`] can
/// no longer swap the backend between the decision and its use (TOCTOU), so a
/// result is never labeled with a backend that did not produce it. A holder
/// without a kernel must report its recorded error through [`with_backend`] —
/// it must never silently evaluate with Truck (project rule: no silent
/// fallback).
pub fn evaluate(recipe: &Recipe) -> Result<EvaluatedSolid, BrepError> {
    with_backend(|b| if b.name() == "truck" { evaluate_truck(recipe) } else { evaluate_occt(b, recipe) })
}

fn evaluate_truck(recipe: &Recipe) -> Result<EvaluatedSolid, BrepError> {
    // Existing Truck path, unchanged (keeps the coplanar through-bore fast
    // path and all BUG-006 fixes in vendor/truck).
    let solid = recipe.evaluate()?;
    let bbox = solid.try_bounding_box()?;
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

/// Evaluate the recipe through an already-dispatched backend (`b`): the
/// caller (`evaluate`) holds the registry lock via [`with_backend`], so `b` is
/// guaranteed to be the backend that was selected for this evaluation.
#[cfg(not(target_arch = "wasm32"))]
fn evaluate_occt(b: &mut dyn KernelBackend, recipe: &Recipe) -> Result<EvaluatedSolid, BrepError> {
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
        // OCCT builds a shape even from a self-intersecting profile or a
        // direction lying in the profile's plane. Such a result has no
        // inside, so it must not reach the drawing as a solid.
        let valid = b.is_valid(final_handle)?;
        if !valid && (0..3).all(|i| max[i] - min[i] < 10.0 * OCCT_PRECISION) {
            return Err(BrepError::InvalidGeometry(format!("the solid is smaller than the kernel can represent ({OCCT_PRECISION:e} units)")));
        }
        if !valid {
            return Err(BrepError::InvalidGeometry("the result is not a valid solid (self-intersecting or open boundary)".into()));
        }
        let volume = b.volume(final_handle)?;
        if !(volume.is_finite() && volume > 0.0) {
            return Err(BrepError::InvalidGeometry(format!("the result encloses no volume ({volume})")));
        }
        let surface_area = b.surface_area(final_handle)?;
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
}

#[cfg(target_arch = "wasm32")]
fn evaluate_occt(_b: &mut dyn KernelBackend, _recipe: &Recipe) -> Result<EvaluatedSolid, BrepError> {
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
    // A union or difference whose only use is to be the target of the next one of its kind is
    // not computed: its tools wait for the end of the chain and go in one operation.
    let mut uses: HashMap<u64, usize> = HashMap::new();
    let mut chained: HashMap<u64, BooleanKind> = HashMap::new();
    for feature in &recipe.features {
        match &feature.op {
            FeatureOp::Translation { target_id, .. }
            | FeatureOp::Rotation { target_id, .. }
            | FeatureOp::Scale { target_id, .. }
            | FeatureOp::Mirror { target_id, .. } => *uses.entry(*target_id).or_default() += 1,
            FeatureOp::Boolean { kind, target_id, tool_id, .. } => {
                *uses.entry(*target_id).or_default() += 1;
                *uses.entry(*tool_id).or_default() += 1;
                if !matches!(kind, BooleanKind::Intersection) {
                    chained.insert(*target_id, *kind);
                }
            }
            _ => {}
        }
    }
    // Per deferred feature: the solid the chain starts from and the tools so far.
    let mut pending: HashMap<u64, (KernelHandle, Vec<KernelHandle>)> = HashMap::new();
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
                    let (base, mut tools) = match pending.remove(target_id) {
                        Some(chain) => chain,
                        None => (get(target_id, "boolean target")?, Vec::new()),
                    };
                    tools.push(get(tool_id, "boolean tool")?);
                    let continues = uses.get(&feature.id) == Some(&1) && chained.get(&feature.id) == Some(kind);
                    if continues {
                        pending.insert(feature.id, (base, tools));
                        continue;
                    }
                    b.boolean_many(*kind, base, &tools)?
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

/// How two solids sit against each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contact {
    Apart,
    /// They share a face, an edge or a point, and no volume.
    Touching,
    /// They share volume.
    Overlapping,
}

/// How `a` and `b` meet; `gap` is the distance under which they count as touching.
///
/// Boxes are compared first, so solids far apart cost nothing.
pub fn contact(a: &EvaluatedSolid, b: &EvaluatedSolid, gap: f64) -> Result<Contact, BrepError> {
    let (x, y) = (&a.bbox, &b.bbox);
    let clear = |d: f64| d > gap;
    if clear(x.min.x - y.max.x)
        || clear(y.min.x - x.max.x)
        || clear(x.min.y - y.max.y)
        || clear(y.min.y - x.max.y)
        || clear(x.min.z - y.max.z)
        || clear(y.min.z - x.max.z)
    {
        return Ok(Contact::Apart);
    }
    match (&a.repr, &b.repr) {
        (Repr::Truck(p), Repr::Truck(q)) => {
            // This kernel can't measure distances, so solids whose boxes meet and that share no
            // volume count as touching: a warning too many rather than one too few.
            let shared = p.intersect(q).is_ok_and(|s| s.volume().is_ok_and(|v| v > gap * gap * gap));
            Ok(if shared { Contact::Overlapping } else { Contact::Touching })
        }
        #[cfg(not(target_arch = "wasm32"))]
        (Repr::Occt(p), Repr::Occt(q)) => with_backend(|k| {
            let (first, second) = (k.deserialize(p)?, k.deserialize(q)?);
            let result = (|| {
                let common = k.boolean(BooleanKind::Intersection, first, second)?;
                let shared = match k.counts(common) {
                    Ok(c) if c.solids > 0 => k.volume(common),
                    Ok(_) => Ok(0.0),
                    Err(e) => Err(e),
                };
                let _ = k.release(common);
                // A sliver under a billionth of the smaller solid is the kernel's rounding.
                if shared? > a.volume.min(b.volume) * 1e-9 {
                    return Ok(Contact::Overlapping);
                }
                Ok(if k.distance(first, second)? <= gap { Contact::Touching } else { Contact::Apart })
            })();
            let _ = k.release(first);
            let _ = k.release(second);
            result
        }),
        #[cfg(not(target_arch = "wasm32"))]
        _ => Err(BrepError::Backend("the solids were evaluated by different kernels".into())),
    }
}

/// The boolean union of `solids`: its mesh at `tol` and `angle`, and its volume.
pub fn union_mesh(solids: &[&EvaluatedSolid], tol: f64, angle: f64) -> Result<(TriangleMesh, f64), BrepError> {
    let Some((first, rest)) = solids.split_first() else { return Err(BrepError::InvalidGeometry("nothing to unite".into())) };
    match &first.repr {
        Repr::Truck(start) => {
            let mut all = start.clone();
            for solid in rest {
                #[allow(irrefutable_let_patterns)]
                let Repr::Truck(next) = &solid.repr else {
                    return Err(BrepError::Backend("the solids were evaluated by different kernels".into()));
                };
                all = all.union(next)?;
            }
            Ok((all.triangulate(tol)?, all.volume()?))
        }
        #[cfg(not(target_arch = "wasm32"))]
        Repr::Occt(_) => with_backend(|k| {
            let mut handles = Vec::with_capacity(solids.len());
            let result = (|| {
                for solid in solids {
                    let Repr::Occt(payload) = &solid.repr else {
                        return Err(BrepError::Backend("the solids were evaluated by different kernels".into()));
                    };
                    handles.push(k.deserialize(payload)?);
                }
                let Some((&start, tools)) = handles.split_first() else {
                    return Err(BrepError::InvalidGeometry("nothing to unite".into()));
                };
                let all = if tools.is_empty() { start } else { k.boolean_many(BooleanKind::Union, start, tools)? };
                let result = k.mesh_with_angle(all, tol, angle).and_then(|m| Ok((kernel_mesh_to_triangle_mesh(&m), k.volume(all)?)));
                if all != start {
                    let _ = k.release(all);
                }
                result
            })();
            for h in handles {
                let _ = k.release(h);
            }
            result
        }),
    }
}

/// Convert a backend-agnostic [`crate::backend::KernelMesh`] into the
/// engine's [`TriangleMesh`] currency type (f64 positions, computed normals).
pub fn kernel_mesh_to_triangle_mesh(m: &crate::backend::KernelMesh) -> TriangleMesh {
    let positions: Vec<Vec3> = m.positions.iter().map(|p| Vec3::new(p[0], p[1], p[2])).collect();
    let mut triangles = Vec::with_capacity(m.indices.len());
    let mut normals = Vec::with_capacity(m.indices.len());
    for t in &m.indices {
        let t = t.map(|i| i as usize);
        let [Some(a), Some(b), Some(c)] = t.map(|i| positions.get(i).copied()) else { continue };
        // OCCT meshes a pole (of a sphere, a cone's tip) as an edge of no length: the triangle on
        // it joins two copies of the same point and covers nothing.
        // "The same" is up to the rounding of the coordinates, not to the other edges: a plate can
        // be a trillion times longer than it is thick.
        let rounding = 1e-15 * [a, b, c].iter().flat_map(|p| [p.x.abs(), p.y.abs(), p.z.abs()]).fold(0.0, f64::max);
        if [(b - a).len(), (c - b).len(), (a - c).len()].iter().any(|e| *e <= rounding) {
            continue;
        }
        let n = (b - a).cross(c - a);
        let len = n.len();
        triangles.push(t);
        normals.push(if len > 0.0 { n / len } else { Vec3::ZERO });
    }
    TriangleMesh { positions, triangles, normals }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Regression test for the TOCTOU between the dispatch decision in
    /// [`evaluate`] and the backend that actually evaluates the recipe: the
    /// decision is taken inside [`with_backend`], while the registry lock is
    /// held, so a concurrent registry swap can never label a result with a
    /// backend that did not produce it.
    ///
    /// A churn thread swaps the registry directly between `Truck` and
    /// `Misconfigured` (no helper process is spawned, so the churn stays
    /// cheap). With the old two-lock dispatch, an evaluation that read
    /// `Misconfigured` could reach `with_backend` after the swap to `Truck`
    /// and return a result labeled `"occt"` built by the Truck backend. With
    /// the fix no OCCT holder is ever installed, so every successful
    /// evaluation is labeled `"truck"`.
    #[test]
    fn evaluate_dispatch_is_atomic_with_registry_swaps() {
        let mut recipe = Recipe::new();
        recipe.add_feature(1, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 10.0, 10.0) });

        // Pre-initialize the registry without reading the environment (which
        // would spawn the OCCT helper), and leave it in a sane state after.
        let registry = HOLDER.get_or_init(|| Mutex::new(Holder::Truck(TruckBackend::new())));
        if let Ok(mut guard) = registry.lock() {
            *guard = Holder::Truck(TruckBackend::new());
        }

        let stop = Arc::new(AtomicBool::new(false));
        let churn = {
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    if let Ok(mut guard) = registry.lock() {
                        *guard = Holder::Truck(TruckBackend::new());
                        *guard = Holder::Misconfigured("test churn".into());
                    }
                }
            })
        };

        for _ in 0..200 {
            if let Ok(eval) = evaluate(&recipe) {
                assert_eq!(eval.backend, "truck", "evaluate() labeled a result with a backend that did not produce it (TOCTOU)");
            }
        }

        stop.store(true, Ordering::Relaxed);
        let _ = churn.join();
        if let Ok(mut guard) = registry.lock() {
            *guard = Holder::Truck(TruckBackend::new());
        }
    }
}
