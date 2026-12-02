//! Asynchronous B-Rep preparation, pure off-thread execution, and atomic UI-thread commit.
//!
//! This module owns the `Send` job descriptions and outcomes so the UI layer (`crates/ui-egui`)
//! can execute heavy cold B-Rep evaluations (such as a first NURBS boolean in `truck_shapeops`,
//! cold `query.metrics`, cold `export.stl`/`stlout`, or transforms on reopened cold boolean
//! solids) off the GUI thread without `unsafe` or shared mutable access to `Drawing` or `Session`.
//!
//! Operation-scoped pinned `BrepSolid` maps are returned directly from the worker to the UI-thread
//! commit so committing 17+ solids, mixed warm/cold selections, or surviving global LRU eviction
//! never falls back to cold `truck_shapeops` evaluation on the GUI thread.
//!
//! Thread spawning lives exclusively in the UI layer (`#[cfg(not(target_arch = "wasm32"))]`);
//! this module stays portable across native and `wasm32`.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cadcraft_brep::{BrepError, BrepSolid, TriangleMesh};
use cadcraft_doc::{BooleanKind, Bounds3, Drawing, EntityKind, Handle, Recipe, Solid3d, Space};
use cadcraft_geom::{Mat3, Vec2, Vec3};
use serde_json::{Value, json};

use crate::cmd::{self, bad};
use crate::{EngineError, Result, Session};

/// Document and session context snapshot captured when a background B-Rep job starts.
///
/// Checked on the UI thread before committing any result so edits, undo/redo, tab switches
/// (including away-and-back round-trips), Block Editor transitions, space/viewport switches
/// (`MSPACE`/`PSPACE`/layout tabs), or document closure discard stale results cleanly without
/// mutating the drawing. View-only camera operations (orbit/pan/zoom/`view.*`) leave
/// `doc_mutation_gen` and `context_gen` unchanged so the user can freely inspect while waiting.
#[derive(Clone, Debug)]
pub struct OriginDoc {
    pub uid: u64,
    pub doc: Arc<Drawing>,
    pub doc_mutation_gen: u64,
    pub block_edit: bool,
    pub space: Space,
    pub mspace: Option<Handle>,
    pub context_gen: u64,
}

impl OriginDoc {
    /// Capture the active document and context identity, if a document is open.
    pub fn capture(session: &Session) -> Option<Self> {
        let st = session.state().ok()?;
        Some(OriginDoc {
            uid: st.uid,
            doc: st.doc.clone(),
            doc_mutation_gen: st.doc_mutation_gen,
            block_edit: st.block_edit.is_some(),
            space: st.space.clone(),
            mspace: st.mspace,
            context_gen: session.context_gen,
        })
    }

    /// Verify that the active document and context are still identical to when the job started.
    pub fn verify(&self, session: &Session) -> std::result::Result<(), &'static str> {
        let Ok(st) = session.state() else {
            return Err("origin document was closed");
        };
        if !session.docs.iter().any(|d| d.uid == self.uid) {
            return Err("origin document was closed");
        }
        if st.uid != self.uid {
            return Err("active document tab changed");
        }
        if session.context_gen != self.context_gen {
            return Err("document or space context changed during B-Rep computation");
        }
        if st.space != self.space || st.mspace != self.mspace {
            return Err("active model/paper space changed during B-Rep computation");
        }
        if st.block_edit.is_some() != self.block_edit {
            return Err("block editor state changed");
        }
        if !Arc::ptr_eq(&st.doc, &self.doc) || st.doc_mutation_gen != self.doc_mutation_gen {
            return Err("document was modified during B-Rep computation");
        }
        Ok(())
    }
}

/// An area whose vertices STRETCH moves: a window's box, or a closed polygon.
#[derive(Clone, Debug)]
pub enum StretchArea {
    Box(cadcraft_geom::Bounds2),
    Polygon(Vec<Vec2>),
}

impl StretchArea {
    pub(crate) fn contains(&self, p: Vec2) -> bool {
        match self {
            StretchArea::Box(bx) => bx.contains(p),
            StretchArea::Polygon(poly) => cadcraft_geom::point_in_polygon(poly, p),
        }
    }
}

/// Original interactive transaction snapshot carried across one or more deferred cold steps
/// of `COPY` or `MOCORO` so the entire interaction commits as a single atomic undo step.
#[derive(Clone, Debug)]
pub struct ContinuationTx {
    pub before_doc: Arc<Drawing>,
    pub before_sel: Vec<Handle>,
    pub provisional_history: Option<crate::HistoryBackup>,
    /// Undo/redo/control state observed immediately after yielding the deferred step.
    /// If any interleaved `UNDO` / `REDO` / `UNDO Control` / `UNDO Mark` / `UNDO Begin/End` /
    /// `UNDO Auto` command mutates history while the worker is in flight, the stale continuation
    /// is discarded so interleaved history changes are never reverted.
    pub post_yield_history_gen: u64,
    pub post_yield_undo_ctl: crate::undoctl::UndoCtl,
    pub post_yield_undo_len: usize,
    pub post_yield_redo_len: usize,
}

/// Optional interactive prompt continuation installed ONLY after a deferred transform commits
/// successfully on the UI thread (never on cancel, error, or stale discard).
#[derive(Clone, Debug)]
pub enum InteractiveContinuation {
    /// Resume interactive `COPY` at "Specify second point or [Exit]" with the same objects and base.
    Copy { objs: Vec<Handle>, base: Vec3, tx: Option<Box<ContinuationTx>> },
    /// Resume interactive `MOCORO` at its Options prompt with updated base and internal undo history.
    Mocoro { objs: Vec<Handle>, base_before: Vec2, next_base: Vec2, history: Vec<(Arc<Drawing>, Vec2)>, tx: Option<Box<ContinuationTx>> },
}

impl InteractiveContinuation {
    pub(crate) fn set_tx(&mut self, value: ContinuationTx) {
        match self {
            InteractiveContinuation::Copy { tx, .. } | InteractiveContinuation::Mocoro { tx, .. } => *tx = Some(Box::new(value)),
        }
    }

    pub(crate) fn tx(&self) -> Option<&ContinuationTx> {
        match self {
            InteractiveContinuation::Copy { tx, .. } | InteractiveContinuation::Mocoro { tx, .. } => tx.as_deref(),
        }
    }
}

/// Top-level interactive entity transform deferred until cold boolean recipes are precomputed
/// and pinned off-thread.
#[derive(Clone, Debug)]
pub enum DeferredTransform {
    Matrix2d { handles: Vec<Handle>, matrix: Mat3, copy: bool },
    MatrixBatch { handles: Vec<Handle>, matrices: Vec<Mat3>, copy: bool },
    Rotate3d { handles: Vec<Handle>, pivot: Vec3, axis: Vec3, angle_rad: f64, copy: bool },
    Scale3d { handles: Vec<Handle>, base: Vec3, factor: f64, copy: bool },
    Mirror3d { handles: Vec<Handle>, a: Vec2, b: Vec2, normal: Vec3, copy: bool },
    Stretch { whole: Vec<Handle>, partial: Vec<Handle>, windows: Vec<StretchArea>, delta: Vec2 },
}

/// Owned, `Send` specification of a cold B-Rep job to run on a worker thread.
#[derive(Clone, Debug)]
pub enum BrepJobSpec {
    /// Single-pair boolean (`solid.union`, `solid.subtract`, `solid.intersect`).
    BooleanPair { cmd: &'static str, label: &'static str, target: Handle, tool: Handle, delete_operands: bool, combined_recipe: Recipe },
    /// Multi-solid boolean (`union`, `subtract`, `intersect` — both JSON and interactive).
    BooleanMulti {
        cmd: &'static str,
        label: &'static str,
        recipes: Vec<Recipe>,
        delete_handles: Vec<Handle>,
        multi_result: bool,
        clear_selection: bool,
    },
    /// `query.metrics` on a solid whose boolean recipe is cold.
    QueryMetrics { handle: Handle, recipe: Recipe },
    /// `export.stl`, `stlout`, or `export` (`format = "stl"`) containing at least one cold boolean solid.
    ExportStl {
        cmd: &'static str,
        solids: Vec<(Handle, Recipe)>,
        unit_code: i64,
        unit_name: &'static str,
        mm_per_unit: f64,
        save_in_doc: bool,
        model_tol: f64,
        path: Option<String>,
        skipped_non_solids: usize,
        is_export_cmd: bool,
        echo_summary: bool,
    },
    /// Evaluate and pin all boolean prefixes of target solids off-thread, then execute a
    /// programmatic command atomically on the UI thread with the pinned solids bound.
    PrewarmThenExecute { cmd: String, label: String, recipes: Vec<Recipe>, params: Value },
    /// Evaluate and pin all boolean prefixes of target solids off-thread, then commit an
    /// interactive top-level transform atomically on the UI thread using its canonical command id
    /// (preserving REFEDIT, 1 undo step, and optional prompt continuation on success).
    PrewarmThenTransform {
        cmd: &'static str,
        label: &'static str,
        recipes: Vec<Recipe>,
        transform: DeferredTransform,
        continuation: Option<InteractiveContinuation>,
    },
}

impl BrepJobSpec {
    /// Human-readable operation label shown in the progress indicator and undo history.
    pub fn label(&self) -> &str {
        match self {
            BrepJobSpec::BooleanPair { label, .. } | BrepJobSpec::BooleanMulti { label, .. } | BrepJobSpec::PrewarmThenTransform { label, .. } => {
                label
            }
            BrepJobSpec::QueryMetrics { .. } => "Query Metrics",
            BrepJobSpec::ExportStl { .. } => "STL Export",
            BrepJobSpec::PrewarmThenExecute { label, .. } => label,
        }
    }

    /// Canonical command id reported to `ui.inspect` and diagnostics.
    pub fn command_id(&self) -> &str {
        match self {
            BrepJobSpec::BooleanPair { cmd, .. }
            | BrepJobSpec::BooleanMulti { cmd, .. }
            | BrepJobSpec::ExportStl { cmd, .. }
            | BrepJobSpec::PrewarmThenTransform { cmd, .. } => cmd,
            BrepJobSpec::QueryMetrics { .. } => "query.metrics",
            BrepJobSpec::PrewarmThenExecute { cmd, .. } => cmd,
        }
    }
}

/// Owned, `Send` result produced by the worker thread and handed back to the UI thread.
#[derive(Debug)]
pub enum BrepJobOutcome {
    BooleanPair {
        cmd: &'static str,
        label: &'static str,
        target: Handle,
        tool: Handle,
        delete_operands: bool,
        solid: Solid3d,
    },
    BooleanMulti {
        cmd: &'static str,
        label: &'static str,
        solids: Vec<Solid3d>,
        delete_handles: Vec<Handle>,
        multi_result: bool,
        clear_selection: bool,
    },
    QueryMetrics {
        handle: Handle,
        volume: f64,
        surface_area: f64,
        bbox: Bounds3,
        boundaries: usize,
    },
    ExportStl {
        cmd: &'static str,
        bytes: Vec<u8>,
        meta: Value,
        unit_code: i64,
        unit_name: &'static str,
        save_in_doc: bool,
        path: Option<String>,
        solids_count: usize,
        is_export_cmd: bool,
        echo_summary: bool,
    },
    PrewarmThenExecute {
        cmd: String,
        params: Value,
        pinned: HashMap<String, BrepSolid>,
    },
    PrewarmThenTransform {
        cmd: &'static str,
        label: &'static str,
        transform: DeferredTransform,
        pinned: HashMap<String, BrepSolid>,
        continuation: Option<InteractiveContinuation>,
    },
}

/// Worker error outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrepJobError {
    /// Cooperatively cancelled between stages or discarded upon completion.
    Cancelled,
    /// Geometry, validation, or internal worker failure.
    Failed(String),
}

pub type BrepJobResult = std::result::Result<BrepJobOutcome, BrepJobError>;

/// Clear the process-wide evaluated B-Rep boolean recipe LRU cache.
pub fn clear_recipe_cache() {
    BrepSolid::clear_recipe_cache();
}

/// Total number of `truck_shapeops` boolean kernel evaluations executed in this process
/// (cache misses only). Exposed for deterministic verification of zero GUI-thread kernel runs.
pub fn boolean_kernel_eval_count() -> u64 {
    BrepSolid::boolean_kernel_eval_count()
}

/// Number of cold `truck_shapeops` boolean kernel evaluations executed on the calling thread.
pub fn thread_boolean_kernel_eval_count() -> u64 {
    BrepSolid::thread_boolean_kernel_eval_count()
}

/// Collect all unique boolean-containing recipes among `handles` in `doc` (used to pin warm
/// prefixes during synchronous multi-solid transforms so a full 16-entry LRU cannot self-evict).
pub(crate) fn collect_all_boolean_recipes(doc: &Drawing, handles: &[Handle], include_locked: bool) -> Vec<Recipe> {
    let mut seen_keys: Vec<String> = Vec::new();
    let mut recipes = Vec::new();
    for &h in handles {
        let Some(ent) = doc.entity(h) else { continue };
        if !include_locked && doc.layer(&ent.common.layer).is_some_and(|l| l.locked) {
            continue;
        }
        let EntityKind::Solid3d(solid) = &ent.kind else { continue };
        if !solid.uses_brep_evaluation() || !solid.recipe.features.iter().any(|f| matches!(f.op, cadcraft_doc::FeatureOp::Boolean { .. })) {
            continue;
        }
        let key = serde_json::to_string(&solid.recipe.features).unwrap_or_default();
        if !seen_keys.contains(&key) {
            seen_keys.push(key);
            recipes.push(solid.recipe.clone());
        }
    }
    recipes
}

/// Opaque set of pre-captured B-Rep solids pinned on the current thread so synchronous warm
/// execution cannot lose a cached boolean prefix to concurrent background-worker LRU eviction.
#[derive(Default, Debug)]
pub struct PinnedRecipes(pub(crate) HashMap<String, BrepSolid>);

impl PinnedRecipes {
    pub(crate) fn new(map: HashMap<String, BrepSolid>) -> Self {
        Self(map)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Execute `f` with `pinned` bound on the current thread so `evaluate_recipe` resolves any
/// atomically captured boolean prefix or full key in O(1) without touching `truck_shapeops`.
pub fn with_pinned_recipes<R>(pinned: PinnedRecipes, f: impl FnOnce() -> R) -> R {
    BrepSolid::with_pinned_recipes(pinned.0, f)
}

/// Outcome of preflighting a programmatic command under the global B-Rep LRU mutex.
#[derive(Debug)]
pub enum PreparedCommand {
    /// At least one required boolean key is cold: run this job off the GUI thread.
    Defer(BrepJobSpec),
    /// All required boolean keys were atomically verified and captured under the LRU mutex:
    /// run synchronously inside [`with_pinned_recipes`].
    RunPinned(PinnedRecipes),
}

/// Atomically verify and capture all boolean prefixes of `handles` under the global LRU mutex.
///
/// - `Ok(pinned)`: every boolean prefix is currently warm and captured in `pinned`; run the
///   synchronous transform inside `BrepSolid::with_pinned_recipes(pinned, || ...)` with zero
///   eviction window.
/// - `Err(all_recipes)`: at least one prefix is cold; returns ALL boolean recipes of `handles`
///   (both warm and cold) so the background worker pins the entire selection.
pub(crate) fn try_pin_or_collect_cold_for_append(
    doc: &Drawing,
    handles: &[Handle],
    include_locked: bool,
) -> std::result::Result<HashMap<String, BrepSolid>, Vec<Recipe>> {
    let all = collect_all_boolean_recipes(doc, handles, include_locked);
    if all.is_empty() {
        return Ok(HashMap::new());
    }
    match BrepSolid::try_pin_all_boolean_prefixes(&all, true) {
        Some(pinned) => Ok(pinned),
        None => Err(all),
    }
}

/// Resolve an input command id or alias to its canonical command id.
fn canonical_command_id(id: &str) -> String {
    let lower = id.trim_start_matches(['_', '.']).to_ascii_lowercase();
    if cmd::find_command(&lower).is_some() { lower } else { cmd::resolve_alias(&lower) }
}

/// Inspect a programmatic command (`id`, `params`) under the global B-Rep LRU mutex and either:
/// - return [`PreparedCommand::Defer`] with a validated `Send` [`BrepJobSpec`] to run off-thread, or
/// - return [`PreparedCommand::RunPinned`] with all required boolean prefixes atomically pinned.
///
/// Wrapped in `catch_unwind` so a bug in preflight never crashes the application.
pub fn try_prepare_or_pin_command(session: &Session, id: &str, params: &Value) -> Result<PreparedCommand> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| try_prepare_command_inner(session, id, params))) {
        Ok(res) => res,
        Err(payload) => {
            let msg = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            Err(EngineError::Internal(id.to_string(), msg))
        }
    }
}

/// Convenience wrapper returning only the deferred [`BrepJobSpec`], if any.
pub fn try_prepare_command(session: &Session, id: &str, params: &Value) -> Result<Option<BrepJobSpec>> {
    match try_prepare_or_pin_command(session, id, params)? {
        PreparedCommand::Defer(spec) => Ok(Some(spec)),
        PreparedCommand::RunPinned(_) => Ok(None),
    }
}

fn try_prepare_command_inner(session: &Session, id: &str, params: &Value) -> Result<PreparedCommand> {
    let real_id = canonical_command_id(id);
    let Some(spec) = cmd::find_command(&real_id) else {
        return Ok(PreparedCommand::RunPinned(PinnedRecipes::default()));
    };
    // Let disabled/bedit-refused commands fail immediately on the synchronous path.
    (spec.enabled)(session).map_err(|m| EngineError::Disabled(spec.id.into(), m))?;
    if let Some(why) = cmd::blocks::bedit::refused_in_editor(session, spec.id) {
        return Err(EngineError::Disabled(spec.id.into(), why));
    }

    match spec.id {
        "solid.union" => cmd::solids::prepare_boolean_pair_job(session, params, "solid.union", "Union", BooleanKind::Union),
        "solid.subtract" => cmd::solids::prepare_boolean_pair_job(session, params, "solid.subtract", "Subtract", BooleanKind::Difference),
        "solid.intersect" => cmd::solids::prepare_boolean_pair_job(session, params, "solid.intersect", "Intersect", BooleanKind::Intersection),
        "union" => cmd::inquiry::regions::prepare_union_or_intersect_job(session, params, BooleanKind::Union),
        "intersect" => cmd::inquiry::regions::prepare_union_or_intersect_job(session, params, BooleanKind::Intersection),
        "subtract" => cmd::inquiry::regions::prepare_subtract_job(session, params),
        "query.metrics" => cmd::solids::prepare_query_metrics_job(session, params),
        "export.stl" => cmd::solids::prepare_stl_job(session, params, "export.stl", false, false),
        "stlout" => cmd::solids::prepare_stl_job(session, params, "stlout", true, false),
        "export" => {
            let path = params.get("path").and_then(Value::as_str);
            let format = match params.get("format").and_then(Value::as_str) {
                Some(f) => f.trim().trim_start_matches('.').to_ascii_lowercase(),
                None => path.and_then(|p| std::path::Path::new(p).extension()).map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default(),
            };
            if format != "stl" {
                return Ok(PreparedCommand::RunPinned(PinnedRecipes::default()));
            }
            cmd::solids::prepare_stl_job(session, params, "export", true, true)
        }
        "solid.translate" | "solid.rotate" | "solid.scale" | "solid.mirror" => {
            let Some(handle) = params.get("handle").and_then(cmd::solids::parse_handle) else {
                return Ok(PreparedCommand::RunPinned(PinnedRecipes::default()));
            };
            let Ok(doc) = session.doc() else {
                return Ok(PreparedCommand::RunPinned(PinnedRecipes::default()));
            };
            let copy = spec.id == "solid.mirror" && params.get("copy").and_then(Value::as_bool) == Some(true);
            match try_pin_or_collect_cold_for_append(doc, &[handle], copy) {
                Ok(pinned) => Ok(PreparedCommand::RunPinned(PinnedRecipes::new(pinned))),
                Err(recipes) => Ok(PreparedCommand::Defer(BrepJobSpec::PrewarmThenExecute {
                    cmd: spec.id.to_string(),
                    label: spec.label.to_string(),
                    recipes,
                    params: params.clone(),
                })),
            }
        }
        "move" | "copy" | "rotate" | "scale" | "mirror" | "align" | "mocoro" | "array" | "arrayrect" | "arraypolar" | "arraypath" => {
            // Reuse the exact `targets()` resolver so `handle`, `handles`, `handles: null`,
            // implicit selection, and malformed array errors match synchronous execution 1:1.
            let handles = cmd::targets(session, params)?;
            let doc = session.doc()?;
            let include_locked = match spec.id {
                "copy" | "array" | "arrayrect" | "arraypolar" | "arraypath" => true,
                "mirror" => !params.get("erase").and_then(Value::as_bool).unwrap_or(false),
                "rotate" | "scale" => params.get("copy").and_then(Value::as_bool).unwrap_or(false),
                // MOCORO JSON ops are single-key objects: `{"copy": [x, y]}`.
                "mocoro" => params
                    .get("ops")
                    .and_then(Value::as_array)
                    .is_some_and(|ops| ops.iter().any(|op| op.as_object().is_some_and(|m| m.contains_key("copy")))),
                _ => false,
            };
            match try_pin_or_collect_cold_for_append(doc, &handles, include_locked) {
                Ok(pinned) => Ok(PreparedCommand::RunPinned(PinnedRecipes::new(pinned))),
                Err(recipes) => {
                    // Freeze the resolved handle list into an object (even when input was `Value::Null`
                    // or a scalar with implicit selection) and strip singular `handle` so changing
                    // selection during computation cannot redirect the commit to other solids.
                    let mut frozen_params = if params.is_object() { params.clone() } else { json!({}) };
                    if let Some(obj) = frozen_params.as_object_mut() {
                        obj.remove("handle");
                        obj.insert("handles".into(), json!(handles.iter().map(|h| h.hex()).collect::<Vec<_>>()));
                    }
                    Ok(PreparedCommand::Defer(BrepJobSpec::PrewarmThenExecute {
                        cmd: spec.id.to_string(),
                        label: spec.label.to_string(),
                        recipes,
                        params: frozen_params,
                    }))
                }
            }
        }
        "stretch" => {
            // Only the `fence` branch of STRETCH moves solids whole via `transform_entities`
            // (`window` and `polygon` branches only move vertices via `stretch_entity`).
            let Some(handles) = cmd::modify::stretch_fence_handles(session, params)? else {
                return Ok(PreparedCommand::RunPinned(PinnedRecipes::default()));
            };
            let doc = session.doc()?;
            match try_pin_or_collect_cold_for_append(doc, &handles, false) {
                Ok(pinned) => Ok(PreparedCommand::RunPinned(PinnedRecipes::new(pinned))),
                Err(recipes) => Ok(PreparedCommand::Defer(BrepJobSpec::PrewarmThenExecute {
                    cmd: spec.id.to_string(),
                    label: spec.label.to_string(),
                    recipes,
                    params: params.clone(),
                })),
            }
        }
        _ => Ok(PreparedCommand::RunPinned(PinnedRecipes::default())),
    }
}

fn check_cancelled(cancel: &AtomicBool) -> std::result::Result<(), BrepJobError> {
    if cancel.load(Ordering::Acquire) { Err(BrepJobError::Cancelled) } else { Ok(()) }
}

fn map_brep_err(cmd: &str, prefix: &str, err: BrepError) -> BrepJobError {
    match err {
        BrepError::Cancelled => BrepJobError::Cancelled,
        other => BrepJobError::Failed(bad(cmd, format!("{prefix}: {other}")).to_string()),
    }
}

/// Evaluate and strictly validate a single boolean solid recipe into a closed-manifold `Solid3d`.
/// Shared by both the off-thread worker and the synchronous/warm multi-solid boolean path so
/// hot and cold semantics never diverge.
pub(crate) fn evaluate_boolean_solid(cmd: &'static str, recipe: Recipe, cancel: Option<&AtomicBool>) -> std::result::Result<Solid3d, BrepJobError> {
    if let Some(c) = cancel {
        check_cancelled(c)?;
    }
    let evaluated = match cancel {
        Some(c) => BrepSolid::evaluate_recipe_cancellable(&recipe, c),
        None => BrepSolid::evaluate_recipe(&recipe),
    }
    .map_err(|e| map_brep_err(cmd, "boolean evaluation failed", e))?;
    if let Some(c) = cancel {
        check_cancelled(c)?;
    }
    if evaluated.is_empty() {
        return Err(BrepJobError::Failed(bad(cmd, "boolean operation produced an empty solid (no common volume)").to_string()));
    }
    let mesh =
        cmd::solids::triangulate_closed_manifold_cancellable(&evaluated, cmd, "boolean result (operands preserved)", cancel).map_err(
            |e| match e {
                EngineError::Other(m) if m == "operation cancelled" => BrepJobError::Cancelled,
                other => BrepJobError::Failed(other.to_string()),
            },
        )?;
    if let Some(c) = cancel {
        check_cancelled(c)?;
    }
    let bbox = mesh.bounding_box();
    let span = bbox.size();
    if !bbox.is_finite() || !span.is_finite() || span.x <= 0.0 || span.y <= 0.0 || span.z <= 0.0 {
        return Err(BrepJobError::Failed(bad(cmd, "boolean operation produced invalid or degenerate bounds").to_string()));
    }
    let faces = mesh.to_face3d_mesh();
    if faces.is_empty() {
        return Err(BrepJobError::Failed(bad(cmd, "boolean operation produced an empty mesh").to_string()));
    }
    Ok(Solid3d::with_faces(recipe, bbox, faces))
}

/// Execute a [`BrepJobSpec`] completely off the GUI thread using only owned `Send` data.
///
/// Catches any panic inside the geometry kernel and converts it into [`BrepJobError::Failed`]
/// so a worker panic never crashes the application.
pub fn execute_job(spec: BrepJobSpec, cancel: Arc<AtomicBool>) -> BrepJobResult {
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || execute_job_inner(spec, &cancel)));
    match run {
        Ok(res) => res,
        Err(payload) => {
            let msg = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unexpected panic".into());
            Err(BrepJobError::Failed(format!("internal error in B-Rep worker (the drawing was kept as it was): {msg}")))
        }
    }
}

fn execute_job_inner(spec: BrepJobSpec, cancel: &AtomicBool) -> BrepJobResult {
    check_cancelled(cancel)?;
    match spec {
        BrepJobSpec::BooleanPair { cmd, label, target, tool, delete_operands, combined_recipe } => {
            let solid = evaluate_boolean_solid(cmd, combined_recipe, Some(cancel))?;
            check_cancelled(cancel)?;
            Ok(BrepJobOutcome::BooleanPair { cmd, label, target, tool, delete_operands, solid })
        }
        BrepJobSpec::BooleanMulti { cmd, label, recipes, delete_handles, multi_result, clear_selection } => {
            let mut solids = Vec::with_capacity(recipes.len());
            for recipe in recipes {
                solids.push(evaluate_boolean_solid(cmd, recipe, Some(cancel))?);
            }
            check_cancelled(cancel)?;
            Ok(BrepJobOutcome::BooleanMulti { cmd, label, solids, delete_handles, multi_result, clear_selection })
        }
        BrepJobSpec::QueryMetrics { handle, recipe } => {
            let evaluated =
                BrepSolid::evaluate_recipe_cancellable(&recipe, cancel).map_err(|e| map_brep_err("query.metrics", "failed to evaluate solid", e))?;
            check_cancelled(cancel)?;
            let (volume, surface_area, bbox) = evaluated.metrics().map_err(|e| map_brep_err("query.metrics", "failed metrics calculation", e))?;
            let boundaries = evaluated.boundaries_count();
            check_cancelled(cancel)?;
            Ok(BrepJobOutcome::QueryMetrics { handle, volume, surface_area, bbox, boundaries })
        }
        BrepJobSpec::ExportStl {
            cmd,
            solids,
            unit_code,
            unit_name,
            mm_per_unit,
            save_in_doc,
            model_tol,
            path,
            skipped_non_solids,
            is_export_cmd,
            echo_summary,
        } => {
            let mut combined_mesh = TriangleMesh::default();
            let mut solids_count: usize = 0;
            for (h, recipe) in solids {
                check_cancelled(cancel)?;
                let evaluated = BrepSolid::evaluate_recipe_cancellable(&recipe, cancel)
                    .map_err(|e| map_brep_err(cmd, &format!("solid {} evaluation failed", h.hex()), e))?;
                check_cancelled(cancel)?;
                let raw_mesh = evaluated
                    .triangulate(model_tol)
                    .map_err(|e| BrepJobError::Failed(bad(cmd, format!("solid {} triangulation failed: {e}", h.hex())).to_string()))?;
                check_cancelled(cancel)?;
                let mm_mesh = raw_mesh
                    .scaled(mm_per_unit)
                    .map_err(|e| BrepJobError::Failed(bad(cmd, format!("solid {} scaling failed: {e}", h.hex())).to_string()))?;
                mm_mesh
                    .validate_for_stl(cmd::solids::STL_TOPOLOGY_MERGE_TOL_MM)
                    .map_err(|e| BrepJobError::Failed(bad(cmd, format!("solid {} STL mesh invalid: {e}", h.hex())).to_string()))?;

                let base_vertex = combined_mesh.positions.len();
                combined_mesh.positions.extend(mm_mesh.positions);
                combined_mesh.normals.extend(mm_mesh.normals);
                for tri in mm_mesh.triangles {
                    combined_mesh.triangles.push([
                        tri[0].saturating_add(base_vertex),
                        tri[1].saturating_add(base_vertex),
                        tri[2].saturating_add(base_vertex),
                    ]);
                }
                solids_count = solids_count.saturating_add(1);
            }
            check_cancelled(cancel)?;
            let report = combined_mesh
                .validate_for_stl(cmd::solids::STL_TOPOLOGY_MERGE_TOL_MM)
                .map_err(|e| BrepJobError::Failed(bad(cmd, format!("combined STL mesh invalid: {e}")).to_string()))?;
            let bbox_mm = combined_mesh.bounding_box();
            check_cancelled(cancel)?;
            let bytes = combined_mesh
                .to_stl_binary_bytes()
                .map_err(|e| BrepJobError::Failed(bad(cmd, format!("failed serializing binary STL: {e}")).to_string()))?;
            check_cancelled(cancel)?;
            let meta = json!({
                "status": "ok",
                "solids_count": solids_count,
                "triangles_count": report.triangle_count,
                "unit": unit_name,
                "insunits": unit_code,
                "mm_per_unit": mm_per_unit,
                "model_tolerance": model_tol,
                "volume_mm3": report.signed_volume,
                "skipped_non_solids": skipped_non_solids,
                "unit_saved": save_in_doc,
                "bbox_mm": {
                    "min": [bbox_mm.min.x, bbox_mm.min.y, bbox_mm.min.z],
                    "max": [bbox_mm.max.x, bbox_mm.max.y, bbox_mm.max.z]
                },
                "topology": {
                    "open_edges": report.open_edges,
                    "non_manifold_edges": report.non_manifold_edges,
                    "degenerate_faces": report.degenerate_faces,
                    "consistent_orientation": report.consistent_orientation
                }
            });
            Ok(BrepJobOutcome::ExportStl { cmd, bytes, meta, unit_code, unit_name, save_in_doc, path, solids_count, is_export_cmd, echo_summary })
        }
        BrepJobSpec::PrewarmThenExecute { cmd, recipes, params, .. } => {
            let mut pinned = HashMap::new();
            for recipe in recipes {
                check_cancelled(cancel)?;
                let _ = BrepSolid::evaluate_recipe_cancellable_pinned(&recipe, cancel, &mut pinned)
                    .map_err(|e| map_brep_err(&cmd, "failed to evaluate solid", e))?;
            }
            check_cancelled(cancel)?;
            Ok(BrepJobOutcome::PrewarmThenExecute { cmd, params, pinned })
        }
        BrepJobSpec::PrewarmThenTransform { cmd, label, recipes, transform, continuation } => {
            let mut pinned = HashMap::new();
            for recipe in recipes {
                check_cancelled(cancel)?;
                let _ = BrepSolid::evaluate_recipe_cancellable_pinned(&recipe, cancel, &mut pinned)
                    .map_err(|e| map_brep_err(cmd, "failed to evaluate solid", e))?;
            }
            check_cancelled(cancel)?;
            Ok(BrepJobOutcome::PrewarmThenTransform { cmd, label, transform, pinned, continuation })
        }
    }
}

/// RAII guard that ensures `Session::executing_deferred_commit` is always cleared on exit.
struct CommitGuard<'a>(&'a mut Session);

impl Drop for CommitGuard<'_> {
    fn drop(&mut self) {
        self.0.executing_deferred_commit = false;
    }
}

/// Commit a finished [`BrepJobResult`] atomically on the UI thread.
///
/// Guarantees:
/// - Cancelled, failed, or stale results perform zero document mutations, zero undo entries,
///   and zero disk writes.
/// - Valid mutating results commit as exactly **1 atomic undo/redo step**, with pinned precomputed
///   B-Rep solids bound so no cold `truck_shapeops` evaluation can occur on the GUI thread.
/// - Protected by `catch_unwind` restoring the origin drawing on any escaped panic.
pub fn commit_job(session: &mut Session, origin: &OriginDoc, result: BrepJobResult) -> std::result::Result<Value, String> {
    let before = session.capture_history_backup().ok();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| commit_job_inner(session, origin, result))) {
        Ok(res) => res,
        Err(payload) => {
            if let Some(backup) = before {
                session.restore_full_history(backup);
            }
            let msg = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            Err(format!("internal error committing B-Rep result (the drawing was kept as it was): {msg}"))
        }
    }
}

fn commit_job_inner(session: &mut Session, origin: &OriginDoc, result: BrepJobResult) -> std::result::Result<Value, String> {
    let outcome = match result {
        Ok(o) => o,
        Err(BrepJobError::Cancelled) => return Err("B-Rep operation cancelled.".into()),
        Err(BrepJobError::Failed(e)) => return Err(e),
    };
    if let Err(reason) = origin.verify(session) {
        return Err(format!("B-Rep result discarded: {reason}."));
    }

    match outcome {
        BrepJobOutcome::BooleanPair { cmd, label, target, tool, delete_operands, solid } => {
            let bbox = solid.bbox;
            let (before_doc, before_sel, uid) =
                session.state().map_err(|e| e.to_string()).map(|st| (st.doc.clone(), st.selection.clone(), st.uid))?;

            let handle = match session.add_entity(EntityKind::Solid3d(solid)) {
                Ok(h) => h,
                Err(e) => {
                    session.restore_doc_snapshot(uid, before_doc, before_sel);
                    return Err(e.to_string());
                }
            };
            if delete_operands {
                let rm_target = session.doc_mut().ok().and_then(|d| d.remove_entity(target));
                let rm_tool = session.doc_mut().ok().and_then(|d| d.remove_entity(tool));
                if rm_target.is_none() || rm_tool.is_none() {
                    session.restore_doc_snapshot(uid, before_doc, before_sel);
                    return Err(bad(cmd, "failed to remove operand entities cleanly; document restored").to_string());
                }
            }
            if let Err(e) = session.finish_atomic_commit(cmd, label, before_doc, before_sel, uid) {
                return Err(e.to_string());
            }

            let mut resp = json!({
                "status": "ok",
                "handle": handle.hex(),
                "bbox": cmd::solids::bbox_to_json(&bbox),
                "target": target.hex(),
                "tool": tool.hex(),
            });
            if delete_operands {
                resp["deleted"] = json!([target.hex(), tool.hex()]);
            }
            Ok(resp)
        }
        BrepJobOutcome::BooleanMulti { cmd, label, solids, delete_handles, multi_result, clear_selection } => {
            let (before_doc, before_sel, uid) =
                session.state().map_err(|e| e.to_string()).map(|st| (st.doc.clone(), st.selection.clone(), st.uid))?;

            let mut handles = Vec::with_capacity(solids.len());
            for solid in solids {
                match session.add_entity(EntityKind::Solid3d(solid)) {
                    Ok(h) => handles.push(h.hex()),
                    Err(e) => {
                        session.restore_doc_snapshot(uid, before_doc, before_sel);
                        return Err(e.to_string());
                    }
                }
            }
            for h in &delete_handles {
                let removed = session.doc_mut().ok().and_then(|d| d.remove_entity(*h));
                if removed.is_none() {
                    session.restore_doc_snapshot(uid, before_doc, before_sel);
                    return Err(bad(cmd, "failed to remove operand entities cleanly; document restored").to_string());
                }
            }
            if clear_selection {
                session.set_selection(Vec::new());
            } else if let Ok(st) = session.state_mut() {
                st.selection.retain(|h| !delete_handles.contains(h));
            }
            if let Err(e) = session.finish_atomic_commit(cmd, label, before_doc, before_sel, uid) {
                return Err(e.to_string());
            }

            let first = handles.first().cloned().unwrap_or_default();
            if multi_result {
                Ok(json!({ "handle": first, "handles": handles, "message": "" }))
            } else {
                Ok(json!({ "handle": first, "message": "" }))
            }
        }
        BrepJobOutcome::QueryMetrics { handle, volume, surface_area, bbox, boundaries } => {
            let msg =
                format!("Solid {} metrics — Volume: {:.4}, Surface Area: {:.4}, Boundaries: {}", handle.hex(), volume, surface_area, boundaries);
            Ok(json!({
                "status": "ok",
                "handle": handle.hex(),
                "volume": volume,
                "surface_area": surface_area,
                "bbox": cmd::solids::bbox_to_json(&bbox),
                "boundaries": boundaries,
                "message": msg
            }))
        }
        BrepJobOutcome::ExportStl { cmd, bytes, mut meta, unit_code, unit_name, save_in_doc, path, solids_count, is_export_cmd, echo_summary } => {
            if save_in_doc && session.doc().is_err() {
                return Err("no active document".into());
            }
            if let Some(ref p) = path {
                cmd::exchange::write_file(cmd, p, &bytes).map_err(|e| e.to_string())?;
            }
            if save_in_doc {
                session.doc_mut().map_err(|e| e.to_string())?.header.set_i64("INSUNITS", unit_code);
            }
            if let Some(m) = meta.as_object_mut() {
                m.insert("bytes".into(), json!(bytes.len()));
                if is_export_cmd {
                    m.insert("format".into(), json!("stl"));
                }
                if let Some(ref p) = path {
                    m.insert("path".into(), json!(p));
                    if is_export_cmd {
                        m.insert("message".into(), json!(format!("Exported STL in millimeters to {p}")));
                    }
                } else {
                    m.insert("data".into(), json!(cmd::file::base64_encode(&bytes)));
                }
            }
            if echo_summary && let Some(ref p) = path {
                let tris = meta["triangles_count"].as_u64().unwrap_or(0);
                session.echo(format!("Exported {solids_count} solid(s) ({tris} triangles) in millimeters (source: {unit_name}) to {p}"));
            }
            Ok(meta)
        }
        BrepJobOutcome::PrewarmThenExecute { cmd, params, pinned } => {
            let backup = session.capture_history_backup().map_err(|e| e.to_string())?;
            session.executing_deferred_commit = true;
            let guard = CommitGuard(session);
            let res = BrepSolid::with_pinned_recipes(pinned, || guard.0.execute(&cmd, &params));
            match res {
                Ok(v) => Ok(v),
                Err(e) => {
                    // Restore document, selection, undo stack, redo stack, and undo marks/group
                    // verbatim so late errors never lose prior history (including Control::One
                    // and full-capacity undo stacks).
                    guard.0.restore_full_history(backup);
                    Err(e.to_string())
                }
            }
        }
        BrepJobOutcome::PrewarmThenTransform { cmd, label, transform, pinned, continuation } => {
            if let Some(ref cont) = continuation {
                if session.running.is_some() || session.suspended.is_some() {
                    return Err("another interactive command is active; discarded stale B-Rep continuation".into());
                }
                if let Some(tx) = cont.tx()
                    && let Ok(st) = session.state()
                    && (st.history_gen != tx.post_yield_history_gen
                        || st.undo_ctl != tx.post_yield_undo_ctl
                        || st.undo.len() != tx.post_yield_undo_len
                        || st.redo.len() != tx.post_yield_redo_len)
                {
                    return Err("undo history or control changed during B-Rep computation; discarded stale continuation".into());
                }
            }
            let (before_doc, before_sel, uid) =
                session.state().map_err(|e| e.to_string()).map(|st| (st.doc.clone(), st.selection.clone(), st.uid))?;
            session.executing_deferred_commit = true;
            let guard = CommitGuard(session);
            let res: Result<Vec<Handle>> = BrepSolid::with_pinned_recipes(pinned, || match transform {
                DeferredTransform::Matrix2d { handles, matrix, copy } => cmd::modify::transform_entities(guard.0, &handles, &matrix, copy),
                DeferredTransform::MatrixBatch { handles, matrices, copy } => {
                    let mut out = Vec::new();
                    for m in &matrices {
                        out.extend(cmd::modify::transform_entities(guard.0, &handles, m, copy)?);
                    }
                    Ok(out)
                }
                DeferredTransform::Rotate3d { handles, pivot, axis, angle_rad, copy } => {
                    cmd::modify::rotate_entities_3d(guard.0, &handles, pivot, axis, angle_rad, copy)
                }
                DeferredTransform::Scale3d { handles, base, factor, copy } => cmd::modify::scale_entities_3d(guard.0, &handles, base, factor, copy),
                DeferredTransform::Mirror3d { handles, a, b, normal, copy } => cmd::modify::mirror_entities_3d(guard.0, &handles, a, b, normal, copy),
                DeferredTransform::Stretch { whole, partial, windows, delta } => {
                    let moved = cmd::modify::transform_entities(guard.0, &whole, &Mat3::translate(delta), false)?;
                    let doc = guard.0.doc_mut()?;
                    for h in &partial {
                        let locked = doc.entity(*h).and_then(|e| doc.layer(&e.common.layer)).is_some_and(|l| l.locked);
                        if !locked {
                            doc.modify_entity(*h, |e| cmd::modify::stretch_entity(e, &windows, delta))?;
                        }
                    }
                    Ok(moved)
                }
            });
            let out_handles = match res {
                Ok(hs) => hs,
                Err(e) => {
                    guard.0.restore_doc_snapshot(uid, before_doc, before_sel);
                    return Err(e.to_string());
                }
            };
            if let Some(cont) = continuation {
                let step_before_for_hist = before_doc.clone();
                let (cont_id, machine, tx) = match cont {
                    InteractiveContinuation::Copy { objs, base, tx } => ("copy", cmd::modify::resume_copy_machine(objs, base), tx),
                    InteractiveContinuation::Mocoro { objs, base_before, next_base, mut history, tx } => {
                        if history.len() >= 1000 {
                            history.remove(0);
                        }
                        history.push((step_before_for_hist, base_before));
                        ("mocoro", cmd::modify2::mocoro::resume_mocoro_machine(objs, next_base, history), tx)
                    }
                };
                if let Err(e) = guard.0.finish_continuation_step(cont_id, before_doc, before_sel, tx.map(|b| *b), uid, machine) {
                    return Err(e.to_string());
                }
            } else {
                guard.0.set_selection(Vec::new());
                if let Err(e) = guard.0.finish_atomic_commit(cmd, label, before_doc, before_sel, uid) {
                    return Err(e.to_string());
                }
            }
            Ok(json!({ "status": "ok", "handles": out_handles.iter().map(|h| h.hex()).collect::<Vec<_>>() }))
        }
    }
}
