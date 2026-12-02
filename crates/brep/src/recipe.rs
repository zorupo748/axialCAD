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
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

pub use cadcraft_doc::solid3d::{BooleanKind, FeatureNode, FeatureOp, Recipe, SOLID3D_SCHEMA_VERSION, Solid3d, Solid3dStatus};

const RECIPE_CACHE_CAPACITY: usize = 16;

static BOOLEAN_KERNEL_EVALS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Operation-scoped pinned B-Rep solids precomputed by a background worker for the current
    /// UI-thread commit. Checked before the bounded global LRU so committing 17+ solids or
    /// surviving concurrent LRU eviction never falls back to cold `truck_shapeops` on the GUI thread.
    static PINNED_RECIPES: RefCell<Option<HashMap<String, BrepSolid>>> = const { RefCell::new(None) };
    /// Per-thread count of cold `truck_shapeops` boolean kernel evaluations on the current thread.
    static THREAD_BOOLEAN_KERNEL_EVALS: Cell<u64> = const { Cell::new(0) };
}

fn pinned_get(key: &str) -> Option<BrepSolid> {
    PINNED_RECIPES.with(|cell| cell.borrow().as_ref().and_then(|map| map.get(key).cloned()))
}

struct PinnedGuard {
    prev: Option<HashMap<String, BrepSolid>>,
}

impl Drop for PinnedGuard {
    fn drop(&mut self) {
        PINNED_RECIPES.with(|cell| {
            *cell.borrow_mut() = self.prev.take();
        });
    }
}

fn recipe_cache() -> &'static Mutex<VecDeque<(String, BrepSolid)>> {
    static CACHE: OnceLock<Mutex<VecDeque<(String, BrepSolid)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(RECIPE_CACHE_CAPACITY)))
}

fn cache_contains(key: &str) -> bool {
    if pinned_get(key).is_some() {
        return true;
    }
    let Ok(guard) = recipe_cache().lock() else { return false };
    guard.iter().any(|(k, _)| k == key)
}

fn cache_get(key: &str) -> Option<BrepSolid> {
    if let Some(pinned) = pinned_get(key) {
        return Some(pinned);
    }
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

fn evaluate_recipe_inner(
    recipe: &Recipe,
    cancel: Option<&AtomicBool>,
    mut collect_pinned: Option<&mut HashMap<String, BrepSolid>>,
) -> Result<BrepSolid, BrepError> {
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
    // When collecting pinned solids for a subsequent transform append, always walk every feature
    // so every boolean prefix (including earlier prefixes when a later boolean is warm) is pinned.
    if collect_pinned.is_none()
        && let Some(ref k) = full_key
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
                    if let Some(map) = collect_pinned.as_deref_mut() {
                        map.insert(pk.clone(), cached.clone());
                    }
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
                    BOOLEAN_KERNEL_EVALS.fetch_add(1, Ordering::Relaxed);
                    THREAD_BOOLEAN_KERNEL_EVALS.with(|c| c.set(c.get().wrapping_add(1)));
                    let solid = match kind {
                        BooleanKind::Union => target.union(tool)?,
                        BooleanKind::Difference => target.subtract(tool, SubtractOptions::default())?,
                        BooleanKind::Intersection => target.intersect(tool)?,
                    };
                    if is_cancelled(cancel) {
                        return Err(BrepError::Cancelled);
                    }
                    if let Some(pk) = prefix_key {
                        if let Some(map) = collect_pinned.as_deref_mut() {
                            map.insert(pk.clone(), solid.clone());
                        }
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
                if let Some(map) = collect_pinned {
                    map.insert(k.clone(), solid.clone());
                }
                cache_put(k, solid.clone());
            }
            Ok(solid)
        }
        None => Err(BrepError::InvalidGeometry("empty recipe cannot be evaluated".into())),
    }
}

impl EvaluateRecipe for Recipe {
    fn evaluate(&self) -> Result<BrepSolid, BrepError> {
        evaluate_recipe_inner(self, None, None)
    }
}

impl BrepSolid {
    /// Evaluate a parametric recipe from scratch into an evaluated 3D B-Rep solid.
    pub fn evaluate_recipe(recipe: &Recipe) -> Result<BrepSolid, BrepError> {
        evaluate_recipe_inner(recipe, None, None)
    }

    /// Evaluate a parametric recipe, checking `cancel` cooperatively between feature steps.
    ///
    /// Note: individual kernel calls inside `truck_shapeops` do not expose cooperative
    /// interruption hooks; if `cancel` is set while a boolean kernel call is already running,
    /// that call completes and its result is discarded without populating the LRU cache.
    pub fn evaluate_recipe_cancellable(recipe: &Recipe, cancel: &AtomicBool) -> Result<BrepSolid, BrepError> {
        evaluate_recipe_inner(recipe, Some(cancel), None)
    }

    /// Evaluate a parametric recipe cooperatively and record every evaluated boolean prefix and
    /// full recipe solid into `pinned`, so a subsequent UI-thread commit can bind them with
    /// [`Self::with_pinned_recipes`] independently of global LRU capacity or eviction.
    pub fn evaluate_recipe_cancellable_pinned(
        recipe: &Recipe,
        cancel: &AtomicBool,
        pinned: &mut HashMap<String, BrepSolid>,
    ) -> Result<BrepSolid, BrepError> {
        evaluate_recipe_inner(recipe, Some(cancel), Some(pinned))
    }

    /// Run `f` with `pinned` bound on the current thread (merged on top of any outer pinned map)
    /// so `evaluate_recipe` resolves any precomputed boolean prefix or full recipe in O(1) without
    /// touching `truck_shapeops`, regardless of global LRU capacity or concurrent eviction.
    pub fn with_pinned_recipes<R>(pinned: HashMap<String, BrepSolid>, f: impl FnOnce() -> R) -> R {
        if pinned.is_empty() {
            return f();
        }
        let prev = PINNED_RECIPES.with(|cell| {
            let mut slot = cell.borrow_mut();
            let prev = slot.take();
            let mut merged = prev.clone().unwrap_or_default();
            merged.extend(pinned);
            *slot = Some(merged);
            prev
        });
        let _guard = PinnedGuard { prev };
        f()
    }

    /// Atomically verify under the global LRU mutex that every required boolean key for `recipes`
    /// is currently cached (in the thread-local pinned map or the global LRU) and capture owned
    /// clones into a single map.
    ///
    /// - When `for_append` is `false` (evaluating `recipes` as-is: booleans, `query.metrics`,
    ///   `export.stl`), a recipe is warm if either its full key OR every boolean prefix is cached.
    /// - When `for_append` is `true` (appending a transform onto `recipes`), every boolean prefix
    ///   of every recipe must be cached (because appending a transform invalidates the full key).
    ///
    /// Returns `Some(pinned)` iff EVERY required key is captured atomically (closing the
    /// check-then-acquire concurrent eviction window); returns `None` if ANY key is missing.
    pub fn try_pin_all_boolean_prefixes(recipes: &[Recipe], for_append: bool) -> Option<HashMap<String, BrepSolid>> {
        // Pre-serialize keys before acquiring the LRU mutex.
        let mut plan: Vec<(Option<String>, Vec<String>)> = Vec::with_capacity(recipes.len());
        for recipe in recipes {
            let mut prefixes = Vec::new();
            for (idx, feature) in recipe.features.iter().enumerate() {
                if matches!(feature.op, FeatureOp::Boolean { .. }) {
                    let pk = recipe.features.get(..=idx).and_then(|prefix| serde_json::to_string(prefix).ok())?;
                    prefixes.push(pk);
                }
            }
            if prefixes.is_empty() {
                continue;
            }
            let full_key = if !for_append { Some(serde_json::to_string(&recipe.features).ok()?) } else { None };
            plan.push((full_key, prefixes));
        }
        if plan.is_empty() {
            return Some(HashMap::new());
        }
        let guard = recipe_cache().lock().ok()?;
        let mut out = HashMap::new();
        let lookup = |k: &str| -> Option<BrepSolid> {
            if let Some(s) = pinned_get(k) {
                return Some(s);
            }
            guard.iter().find(|(ck, _)| ck == k).map(|(_, s)| s.clone())
        };
        for (full_key, prefixes) in plan {
            if let Some(fk) = full_key
                && let Some(solid) = lookup(&fk)
            {
                out.insert(fk, solid);
                for pk in prefixes {
                    if !out.contains_key(&pk)
                        && let Some(ps) = lookup(&pk)
                    {
                        out.insert(pk, ps);
                    }
                }
                continue;
            }
            for pk in prefixes {
                if out.contains_key(&pk) {
                    continue;
                }
                let solid = lookup(&pk)?;
                out.insert(pk, solid);
            }
        }
        Some(out)
    }

    /// Snapshot all currently-cached boolean prefixes (and full keys) for `recipes` from the
    /// thread-local pinned map and global LRU under a single mutex acquisition so a synchronous
    /// multi-solid transform cannot self-evict operand B's cached prefix while inserting operand A's
    /// transformed key.
    pub fn pin_cached_boolean_prefixes(recipes: &[Recipe]) -> HashMap<String, BrepSolid> {
        let mut keys = Vec::new();
        for recipe in recipes {
            let mut has_boolean = false;
            for (idx, feature) in recipe.features.iter().enumerate() {
                if matches!(feature.op, FeatureOp::Boolean { .. }) {
                    has_boolean = true;
                    if let Some(pk) = recipe.features.get(..=idx).and_then(|prefix| serde_json::to_string(prefix).ok()) {
                        keys.push(pk);
                    }
                }
            }
            if has_boolean && let Ok(fk) = serde_json::to_string(&recipe.features) {
                keys.push(fk);
            }
        }
        if keys.is_empty() {
            return HashMap::new();
        }
        let Ok(guard) = recipe_cache().lock() else {
            return HashMap::new();
        };
        let mut out = HashMap::new();
        for k in keys {
            if out.contains_key(&k) {
                continue;
            }
            if let Some(solid) = pinned_get(&k).or_else(|| guard.iter().find(|(ck, _)| ck == &k).map(|(_, s)| s.clone())) {
                out.insert(k, solid);
            }
        }
        out
    }

    /// Run `f` with all currently-cached boolean prefixes of `recipes` pinned on this thread.
    pub fn with_cached_boolean_prefixes_pinned<R>(recipes: &[Recipe], f: impl FnOnce() -> R) -> R {
        if recipes.is_empty() {
            return f();
        }
        let pinned = Self::pin_cached_boolean_prefixes(recipes);
        if pinned.is_empty() { f() } else { Self::with_pinned_recipes(pinned, f) }
    }

    /// Returns `true` when evaluating `recipe` as-is requires at least one cold boolean kernel
    /// evaluation (full recipe key missing and at least one boolean prefix missing).
    pub fn recipe_has_cold_boolean(recipe: &Recipe) -> bool {
        if !recipe.features.iter().any(|f| matches!(f.op, FeatureOp::Boolean { .. })) {
            return false;
        }
        if let Ok(full_key) = serde_json::to_string(&recipe.features)
            && cache_contains(&full_key)
        {
            return false;
        }
        Self::recipe_has_cold_boolean_for_append(recipe)
    }

    /// Returns `true` when appending a new transform feature onto `recipe` will require at least
    /// one cold boolean kernel evaluation. Unlike [`Self::recipe_has_cold_boolean`], this ignores
    /// whether the *current* full key is warm, because appending a transform creates a new full
    /// key and re-evaluates from cached boolean prefixes.
    pub fn recipe_has_cold_boolean_for_append(recipe: &Recipe) -> bool {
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

    /// Total number of `truck_shapeops` boolean kernel evaluations executed in this process
    /// (cache misses only). Useful for deterministic tests asserting 0 GUI-thread kernel runs.
    pub fn boolean_kernel_eval_count() -> u64 {
        BOOLEAN_KERNEL_EVALS.load(Ordering::Relaxed)
    }

    /// Number of cold `truck_shapeops` boolean kernel evaluations executed on the calling thread.
    pub fn thread_boolean_kernel_eval_count() -> u64 {
        THREAD_BOOLEAN_KERNEL_EVALS.with(Cell::get)
    }

    /// Clear the process-wide evaluated boolean recipe LRU cache.
    pub fn clear_recipe_cache() {
        if let Ok(mut guard) = recipe_cache().lock() {
            guard.clear();
        }
    }

    /// Evaluate a 3D solid entity into an evaluated 3D B-Rep solid.
    pub fn evaluate_solid(solid: &Solid3d) -> Result<BrepSolid, BrepError> {
        evaluate_recipe_inner(&solid.recipe, None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_subtract_recipe(seed: f64) -> Recipe {
        let ox = seed * 100.0;
        let mut r = Recipe::new();
        r.add_feature(1, FeatureOp::Box { origin: Vec3::new(ox, 0.0, 0.0), size: Vec3::new(10.0, 10.0, 10.0) });
        r.add_feature(2, FeatureOp::Box { origin: Vec3::new(ox + 5.0, -1.0, -1.0), size: Vec3::new(10.0, 12.0, 12.0) });
        r.add_feature(3, FeatureOp::Boolean { kind: BooleanKind::Difference, target_id: 1, tool_id: 2, oversized: false });
        r
    }

    #[test]
    fn recipe_has_cold_boolean_tracks_cache_and_append_prefix_eviction() {
        let mut prim = Recipe::new();
        prim.add_feature(1, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(5.0, 5.0, 5.0) });
        assert!(!BrepSolid::recipe_has_cold_boolean(&prim));
        assert!(!BrepSolid::recipe_has_cold_boolean_for_append(&prim));

        let recipe = box_subtract_recipe(101.0);
        assert!(BrepSolid::recipe_has_cold_boolean(&recipe));

        let mut pinned = HashMap::new();
        let eval = BrepSolid::evaluate_recipe_cancellable_pinned(&recipe, &AtomicBool::new(false), &mut pinned);
        assert!(eval.is_ok());
        assert!(!BrepSolid::recipe_has_cold_boolean(&recipe));
        assert!(!BrepSolid::recipe_has_cold_boolean_for_append(&recipe));

        // Even if the global LRU is completely evicted, pinned recipes guarantee 0 kernel runs.
        BrepSolid::clear_recipe_cache();
        assert!(BrepSolid::recipe_has_cold_boolean_for_append(&recipe));
        let mut transformed = recipe.clone();
        transformed.add_feature(4, FeatureOp::Translation { target_id: 3, delta: Vec3::new(2.0, 0.0, 0.0) });
        let before = BrepSolid::thread_boolean_kernel_eval_count();
        let res = BrepSolid::with_pinned_recipes(pinned, || BrepSolid::evaluate_recipe(&transformed));
        assert!(res.is_ok());
        assert_eq!(BrepSolid::thread_boolean_kernel_eval_count(), before, "pinned boolean prefix must avoid kernel eval");
    }

    #[test]
    fn evaluate_recipe_cancellable_stops_before_boolean_without_populating_cache() {
        let recipe = box_subtract_recipe(102.0);
        let cancel = AtomicBool::new(true);
        let before = BrepSolid::thread_boolean_kernel_eval_count();
        let res = BrepSolid::evaluate_recipe_cancellable(&recipe, &cancel);
        assert!(matches!(res, Err(BrepError::Cancelled)));
        assert_eq!(BrepSolid::thread_boolean_kernel_eval_count(), before);
        assert!(BrepSolid::recipe_has_cold_boolean(&recipe));
    }
}
