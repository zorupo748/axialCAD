//! Region booleans (UNION, SUBTRACT, INTERSECT) and MASSPROP.
//!
//! The booleans handle regions whose boundaries don't cross or touch: each loop then lies wholly
//! inside or outside the other region, and the result keeps the loops that bound it (union: the
//! loops outside the other region; subtract: the first region's loops outside the second and the
//! second's inside the first; intersect: the loops inside the other region). Overlapping
//! boundaries need curve splitting and report "not available yet".

use cadcraft_doc::{EntityKind, Handle, HatchLoop, MAX_REGION_LOOPS, Region};
use cadcraft_geom::{Line, Vec2, line_line, point_in_polygon};
use serde_json::{Value, json};

use super::super::machines::{SelOutcome, SelectPhase, SelectRun};
use super::super::*;
use super::SelfCheck;
use crate::{EngineError, Input, Interactive, Prompt, Result, Session, Step};

/// UNION, SUBTRACT and INTERSECT combine solids or regions, MASSPROP measures regions.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("union", "Union", run_union)
            .menu(&["Modify", "Solid Editing", "Union"])
            .alias(&["uni"])
            .params("{handles?} (solids or regions)")
            .interactive(|_| Ok(Box::new(SelectRun::new("union", "UNION")))),
        CommandSpec::new("subtract", "Subtract", run_subtract)
            .menu(&["Modify", "Solid Editing", "Subtract"])
            .alias(&["su"])
            .params("{from: [handles], remove: [handles]} (solids or regions)")
            .interactive(|_| Ok(Box::new(SubtractM::default()))),
        CommandSpec::new("intersect", "Intersect", run_intersect)
            .menu(&["Modify", "Solid Editing", "Intersect"])
            .alias(&["in"])
            .params("{handles?} (solids or regions)")
            .interactive(|_| Ok(Box::new(SelectRun::new("intersect", "INTERSECT")))),
        CommandSpec::new("massprop", "Region/Mass Properties", run_massprop)
            .menu(&["Tools", "Inquiry", "Region/Mass Properties"])
            .params("{handles?} (regions) → properties of each, plus `selfCheck` (found/analyzed/skipped with reasons, caps, implausible values)")
            .noundo()
            .interactive(|_| Ok(Box::new(SelectRun::new("massprop", "MASSPROP")))),
    ]
}

fn other(m: impl Into<String>) -> EngineError {
    EngineError::Other(m.into())
}

/// Most segment pairs compared when checking two regions for crossing boundaries.
const MAX_PAIRS: usize = 50_000_000;

/// The regions among `hs` (others are left alone).
fn regions(s: &Session, hs: &[Handle]) -> Result<Vec<(Handle, Region)>> {
    let d = s.doc()?;
    Ok(hs
        .iter()
        .filter_map(|h| match &d.entity(*h)?.kind {
            EntityKind::Region(r) => Some((*h, r.clone())),
            _ => None,
        })
        .collect())
}

/// Each loop of a region as points, with a chord tolerance for both regions' size.
fn tess(r: &Region, tol: f64) -> Vec<Vec<Vec2>> {
    r.tessellate(tol)
}

/// A point on a loop's boundary (its first edge's middle).
fn probe(l: &[Vec2]) -> Option<Vec2> {
    let n = l.len();
    (0..n).find_map(|i| {
        let (a, b) = (*l.get(i)?, *l.get((i + 1) % n)?);
        (a.dist(b) > 1e-12).then(|| (a + b) * 0.5)
    })
}

/// Whether two sets of loops have boundaries that cross, touch or overlap.
fn boundaries_meet(a: &[Vec<Vec2>], b: &[Vec<Vec2>], tol: f64) -> Result<bool> {
    let edges = |ls: &[Vec<Vec2>]| -> Vec<Line> {
        ls.iter().flat_map(|l| (0..l.len()).filter_map(move |i| Some(Line::new(*l.get(i)?, *l.get((i + 1) % l.len())?)))).collect()
    };
    let (ea, eb) = (edges(a), edges(b));
    if ea.len().saturating_mul(eb.len()) > MAX_PAIRS {
        return Err(other("These regions are too complex to combine."));
    }
    for x in &ea {
        for y in &eb {
            if line_line(x, y).is_some() || x.dist(y.a) < tol || y.dist(x.a) < tol {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Inside the area of loops `ls` (odd parity).
fn inside(ls: &[Vec<Vec2>], p: Vec2) -> bool {
    ls.iter().filter(|l| point_in_polygon(l, p)).count() % 2 == 1
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Union,
    Subtract,
    Intersect,
}

/// `a` op `b` for regions whose boundaries don't meet; `None` when they do (overlapping
/// regions are not available yet).
fn combine(a: &Region, b: &Region, op: Op) -> Result<Option<Region>> {
    let size = a.bounds().union(&b.bounds());
    let tol = ((size.width() + size.height()) * 1e-6).max(1e-12);
    let (ta, tb) = (tess(a, tol), tess(b, tol));
    if boundaries_meet(&ta, &tb, tol * 10.0)? {
        return Ok(None);
    }
    let keep = |loops: &[HatchLoop], pts: &[Vec<Vec2>], other: &[Vec<Vec2>], want_inside: bool| -> Vec<HatchLoop> {
        loops.iter().zip(pts).filter(|(_, p)| probe(p).is_some_and(|q| inside(other, q) == want_inside)).map(|(l, _)| l.clone()).collect()
    };
    let mut loops = match op {
        Op::Union => [keep(&a.loops, &ta, &tb, false), keep(&b.loops, &tb, &ta, false)].concat(),
        Op::Subtract => [keep(&a.loops, &ta, &tb, false), keep(&b.loops, &tb, &ta, true)].concat(),
        Op::Intersect => [keep(&a.loops, &ta, &tb, true), keep(&b.loops, &tb, &ta, true)].concat(),
    };
    if loops.len() > MAX_REGION_LOOPS {
        return Err(other("Too many loops."));
    }
    loops.retain(|l| l.vertices.len() >= 2);
    let mut r = Region { loops };
    r.renest();
    Ok(Some(r))
}

const OVERLAP: &str = "Combining regions whose boundaries overlap is not available yet.";

/// Replace the first region with `r` (or erase it when empty) and erase the others.
fn apply(s: &mut Session, keep: Handle, r: Region, erase: &[Handle]) -> Result<()> {
    let d = s.doc_mut()?;
    for h in erase.iter().filter(|h| **h != keep) {
        d.remove_entity(*h);
    }
    if r.loops.is_empty() {
        d.remove_entity(keep);
    } else {
        d.modify_entity(keep, |e| e.kind = EntityKind::Region(r))?;
    }
    Ok(())
}

fn classify_operands(s: &Session, hs: &[Handle]) -> Result<(Vec<Handle>, Vec<Handle>)> {
    let d = s.doc()?;
    let mut reg_handles = Vec::new();
    let mut sol_handles = Vec::new();
    for h in hs {
        if let Some(ent) = d.entity(*h) {
            match &ent.kind {
                EntityKind::Region(_) => reg_handles.push(*h),
                EntityKind::Solid3d(_) => sol_handles.push(*h),
                _ => {}
            }
        }
    }
    Ok((reg_handles, sol_handles))
}

struct BooleanMultiPlan {
    cmd: &'static str,
    label: &'static str,
    recipes: Vec<cadcraft_doc::Recipe>,
    delete_handles: Vec<Handle>,
    multi_result: bool,
}

impl BooleanMultiPlan {
    fn into_job_spec(self, clear_selection: bool) -> crate::brep_async::BrepJobSpec {
        crate::brep_async::BrepJobSpec::BooleanMulti {
            cmd: self.cmd,
            label: self.label,
            recipes: self.recipes,
            delete_handles: self.delete_handles,
            multi_result: self.multi_result,
            clear_selection,
        }
    }
}

fn build_fold_solids_plan(s: &Session, solids: &[Handle], op: Op) -> Result<BooleanMultiPlan> {
    if solids.len() < 2 {
        return Err(other("Select at least two solids to combine."));
    }
    let (cmd, label, kind) = match op {
        Op::Union => ("union", "Union", cadcraft_doc::BooleanKind::Union),
        Op::Subtract => ("subtract", "Subtract", cadcraft_doc::BooleanKind::Difference),
        Op::Intersect => ("intersect", "Intersect", cadcraft_doc::BooleanKind::Intersection),
    };
    let doc = s.doc()?;
    let mut unique: Vec<Handle> = Vec::new();
    for &h in solids {
        if !unique.contains(&h) {
            unique.push(h);
        }
    }
    let Some((&h0, rest)) = unique.split_first() else {
        return Err(other("Select at least two solids to combine."));
    };
    if rest.is_empty() {
        return Err(other("Select at least two distinct solids to combine."));
    }
    let mut acc_recipe = match doc.entity(h0).map(|e| &e.kind) {
        Some(EntityKind::Solid3d(sol)) => sol.recipe.clone(),
        _ => return Err(other("Select at least two solids to combine.")),
    };
    for &tool_h in rest {
        let tool_recipe = match doc.entity(tool_h).map(|e| &e.kind) {
            Some(EntityKind::Solid3d(sol)) => &sol.recipe,
            _ => return Err(other("Select at least two solids to combine.")),
        };
        acc_recipe = super::super::solids::merge_recipes_for_boolean(cmd, &acc_recipe, tool_recipe, kind, false)?;
    }
    Ok(BooleanMultiPlan { cmd, label, recipes: vec![acc_recipe], delete_handles: unique, multi_result: false })
}

fn build_subtract_solids_plan(s: &Session, from_sol: &[Handle], rem_sol: &[Handle]) -> Result<BooleanMultiPlan> {
    if from_sol.is_empty() {
        return Err(other("Select solids to subtract from."));
    }
    if rem_sol.is_empty() {
        return Err(other("Select solids to subtract."));
    }
    // Deduplicate target and tool sets preserving order (matching UNION/INTERSECT deduplication).
    let mut unique_from: Vec<Handle> = Vec::new();
    for &h in from_sol {
        if !unique_from.contains(&h) {
            unique_from.push(h);
        }
    }
    let mut unique_rem: Vec<Handle> = Vec::new();
    for &h in rem_sol {
        if !unique_rem.contains(&h) {
            unique_rem.push(h);
        }
    }
    let doc = s.doc()?;
    let mut recipes = Vec::with_capacity(unique_from.len());
    let mut delete_handles = Vec::new();
    for &target in &unique_from {
        if !delete_handles.contains(&target) {
            delete_handles.push(target);
        }
        let mut acc_recipe = match doc.entity(target).map(|e| &e.kind) {
            Some(EntityKind::Solid3d(sol)) => sol.recipe.clone(),
            _ => return Err(other("Select solids to subtract from.")),
        };
        for &tool in &unique_rem {
            if target == tool {
                return Err(other("A solid can't be subtracted from itself."));
            }
            if !delete_handles.contains(&tool) {
                delete_handles.push(tool);
            }
            let tool_recipe = match doc.entity(tool).map(|e| &e.kind) {
                Some(EntityKind::Solid3d(sol)) => &sol.recipe,
                _ => return Err(other("Select solids to subtract.")),
            };
            acc_recipe =
                super::super::solids::merge_recipes_for_boolean("subtract", &acc_recipe, tool_recipe, cadcraft_doc::BooleanKind::Difference, false)?;
        }
        recipes.push(acc_recipe);
    }
    Ok(BooleanMultiPlan { cmd: "subtract", label: "Subtract", recipes, delete_handles, multi_result: true })
}

/// Evaluate and apply a [`BooleanMultiPlan`] synchronously in a single atomic drawing transaction
/// (zero nested `Session::execute` calls, identical validation & multi-target semantics to the
/// off-thread path).
fn execute_boolean_multi_sync(s: &mut Session, plan: BooleanMultiPlan) -> Result<Value> {
    let mut solids = Vec::with_capacity(plan.recipes.len());
    for recipe in plan.recipes {
        let solid = crate::brep_async::evaluate_boolean_solid(plan.cmd, recipe, None).map_err(|e| match e {
            crate::brep_async::BrepJobError::Cancelled => other("operation cancelled"),
            crate::brep_async::BrepJobError::Failed(msg) => other(msg),
        })?;
        solids.push(solid);
    }
    let (doc_backup, sel_backup) = {
        let st = s.state()?;
        (st.doc.clone(), st.selection.clone())
    };
    let mut handles = Vec::with_capacity(solids.len());
    for solid in solids {
        match s.add_entity(EntityKind::Solid3d(solid)) {
            Ok(h) => handles.push(h.hex()),
            Err(e) => {
                s.restore_exact_doc_snapshot(doc_backup, sel_backup);
                return Err(e);
            }
        }
    }
    for h in &plan.delete_handles {
        if s.doc_mut()?.remove_entity(*h).is_none() {
            s.restore_exact_doc_snapshot(doc_backup, sel_backup);
            return Err(other("failed to remove operand entities cleanly; document restored"));
        }
    }
    let first = handles.first().cloned().unwrap_or_default();
    if plan.multi_result { Ok(json!({ "handle": first, "handles": handles, "message": "" })) } else { Ok(json!({ "handle": first, "message": "" })) }
}

pub(crate) fn prepare_union_or_intersect_job(s: &Session, p: &Value, kind: cadcraft_doc::BooleanKind) -> Result<crate::brep_async::PreparedCommand> {
    let hs = targets(s, p)?;
    let (reg_handles, sol_handles) = classify_operands(s, &hs)?;
    if !reg_handles.is_empty() && !sol_handles.is_empty() {
        return Err(other("Cannot combine solids with regions."));
    }
    if sol_handles.is_empty() {
        return Ok(crate::brep_async::PreparedCommand::RunPinned(crate::brep_async::PinnedRecipes::default()));
    }
    let op = match kind {
        cadcraft_doc::BooleanKind::Union => Op::Union,
        cadcraft_doc::BooleanKind::Difference => Op::Subtract,
        cadcraft_doc::BooleanKind::Intersection => Op::Intersect,
    };
    let plan = build_fold_solids_plan(s, &sol_handles, op)?;
    if let Some(pinned) = cadcraft_brep::BrepSolid::try_pin_all_boolean_prefixes(&plan.recipes, false) {
        return Ok(crate::brep_async::PreparedCommand::RunPinned(crate::brep_async::PinnedRecipes::new(pinned)));
    }
    Ok(crate::brep_async::PreparedCommand::Defer(plan.into_job_spec(false)))
}

pub(crate) fn prepare_subtract_job(s: &Session, p: &Value) -> Result<crate::brep_async::PreparedCommand> {
    let (from, remove) = (handles(p, "from")?, handles(p, "remove")?);
    let (from_reg, from_sol) = classify_operands(s, &from)?;
    let (rem_reg, rem_sol) = classify_operands(s, &remove)?;
    if (!from_sol.is_empty() || !rem_sol.is_empty()) && (!from_reg.is_empty() || !rem_reg.is_empty()) {
        return Err(other("Cannot combine solids with regions."));
    }
    if from_sol.is_empty() && rem_sol.is_empty() {
        return Ok(crate::brep_async::PreparedCommand::RunPinned(crate::brep_async::PinnedRecipes::default()));
    }
    let plan = build_subtract_solids_plan(s, &from_sol, &rem_sol)?;
    if let Some(pinned) = cadcraft_brep::BrepSolid::try_pin_all_boolean_prefixes(&plan.recipes, false) {
        return Ok(crate::brep_async::PreparedCommand::RunPinned(crate::brep_async::PinnedRecipes::new(pinned)));
    }
    Ok(crate::brep_async::PreparedCommand::Defer(plan.into_job_spec(false)))
}

fn fold_solids(s: &mut Session, solids: &[Handle], op: Op) -> Result<Value> {
    let plan = build_fold_solids_plan(s, solids, op)?;
    if s.should_defer_cold_brep() {
        match cadcraft_brep::BrepSolid::try_pin_all_boolean_prefixes(&plan.recipes, false) {
            Some(pinned) => return cadcraft_brep::BrepSolid::with_pinned_recipes(pinned, || execute_boolean_multi_sync(s, plan)),
            None => {
                s.pending_brep_job = Some(plan.into_job_spec(true));
                return Ok(json!({ "status": "pending", "deferred": true, "message": "" }));
            }
        }
    }
    execute_boolean_multi_sync(s, plan)
}

fn fold(s: &mut Session, hs: &[Handle], op: Op) -> Result<Value> {
    let (reg_handles, sol_handles) = classify_operands(s, hs)?;
    if !reg_handles.is_empty() && !sol_handles.is_empty() {
        return Err(other("Cannot combine solids with regions."));
    }
    if !sol_handles.is_empty() {
        return fold_solids(s, &sol_handles, op);
    }
    let rs = regions(s, hs)?;
    let Some(((h0, first), rest)) = rs.split_first() else { return Err(other("Select at least one region.")) };
    let mut acc = first.clone();
    for (_, r) in rest {
        acc = combine(&acc, r, op)?.ok_or_else(|| other(OVERLAP))?;
    }
    let all: Vec<Handle> = rs.iter().map(|(h, _)| *h).collect();
    let empty = acc.loops.is_empty();
    apply(s, *h0, acc, &all)?;
    Ok(
        json!({ "handle": if empty { Value::Null } else { json!(h0.hex()) }, "message": if empty { "The result is empty: the regions were erased." } else { "" } }),
    )
}

fn run_union(s: &mut Session, p: &Value) -> Result<Value> {
    let hs = targets(s, p)?;
    fold(s, &hs, Op::Union)
}

fn run_intersect(s: &mut Session, p: &Value) -> Result<Value> {
    let hs = targets(s, p)?;
    fold(s, &hs, Op::Intersect)
}

fn handles(p: &Value, key: &str) -> Result<Vec<Handle>> {
    let a = p.get(key).and_then(Value::as_array).ok_or_else(|| bad("subtract", format!("`{key}` (array of handles) is required")))?;
    a.iter().map(|v| super::super::curves::handle_value(v).ok_or_else(|| bad("subtract", format!("`{key}`: {v} is not a handle")))).collect()
}

fn subtract(s: &mut Session, from: &[Handle], remove: &[Handle]) -> Result<Value> {
    let (from_reg, from_sol) = classify_operands(s, from)?;
    let (rem_reg, rem_sol) = classify_operands(s, remove)?;

    if (!from_sol.is_empty() || !rem_sol.is_empty()) && (!from_reg.is_empty() || !rem_reg.is_empty()) {
        return Err(other("Cannot combine solids with regions."));
    }

    if !from_sol.is_empty() || !rem_sol.is_empty() {
        let plan = build_subtract_solids_plan(s, &from_sol, &rem_sol)?;
        if s.should_defer_cold_brep() {
            match cadcraft_brep::BrepSolid::try_pin_all_boolean_prefixes(&plan.recipes, false) {
                Some(pinned) => return cadcraft_brep::BrepSolid::with_pinned_recipes(pinned, || execute_boolean_multi_sync(s, plan)),
                None => {
                    s.pending_brep_job = Some(plan.into_job_spec(true));
                    return Ok(json!({ "status": "pending", "deferred": true, "message": "" }));
                }
            }
        }
        return execute_boolean_multi_sync(s, plan);
    }

    let (a, b) = (regions(s, from)?, regions(s, remove)?);
    let Some(((h0, first), rest)) = a.split_first() else { return Err(other("Select regions to subtract from.")) };
    let mut acc = first.clone();
    for (_, r) in rest {
        acc = combine(&acc, r, Op::Union)?.ok_or_else(|| other(OVERLAP))?;
    }
    for (h, r) in &b {
        if a.iter().any(|(x, _)| x == h) {
            return Err(other("A region can't be subtracted from itself."));
        }
        acc = combine(&acc, r, Op::Subtract)?.ok_or_else(|| other(OVERLAP))?;
    }
    let all: Vec<Handle> = a.iter().chain(&b).map(|(h, _)| *h).collect();
    let empty = acc.loops.is_empty();
    apply(s, *h0, acc, &all)?;
    Ok(
        json!({ "handle": if empty { Value::Null } else { json!(h0.hex()) }, "message": if empty { "The result is empty: the regions were erased." } else { "" } }),
    )
}

fn run_subtract(s: &mut Session, p: &Value) -> Result<Value> {
    let (from, remove) = (handles(p, "from")?, handles(p, "remove")?);
    subtract(s, &from, &remove)
}

#[derive(Default)]
struct SubtractM {
    sel: SelectPhase,
    from: Option<Vec<Handle>>,
}

impl Interactive for SubtractM {
    fn name(&self) -> &'static str {
        "SUBTRACT"
    }
    /// Tell the user what to select first: the solids or regions to subtract from.
    fn begin(&mut self, s: &mut Session) -> Result<Step> {
        s.echo("Select solids or regions to subtract from ..");
        Ok(Step::Continue)
    }
    /// Prompt for the current selection phase (solids or regions to subtract from, then solids or regions to remove).
    fn prompt(&self, _s: &Session) -> Prompt {
        self.sel.prompt()
    }
    /// The first selection is the objects to subtract from; the second is subtracted from them.
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        match self.sel.feed(s, &i)? {
            SelOutcome::More => Ok(Step::Continue),
            SelOutcome::Empty => Ok(Step::Done),
            SelOutcome::Done(hs) => match self.from.take() {
                None => {
                    self.from = Some(hs);
                    self.sel = SelectPhase::default();
                    s.set_selection(Vec::new());
                    s.echo("Select solids or regions to subtract ..");
                    Ok(Step::Continue)
                }
                Some(from) => {
                    let r = subtract(s, &from, &hs)?;
                    if let Some(m) = r.get("message").and_then(Value::as_str).filter(|m| !m.is_empty()) {
                        s.echo(m.to_string());
                    }
                    s.set_selection(Vec::new());
                    Ok(Step::Done)
                }
            },
        }
    }
}

/// MASSPROP: area, perimeter, bounding box, centroid, moments of inertia and principal directions
/// for each selected region, plus a self-check of what was measured, skipped and found
/// implausible.
fn run_massprop(s: &mut Session, p: &Value) -> Result<Value> {
    let hs = targets(s, p)?;
    let rs = regions(s, &hs)?;
    if rs.is_empty() {
        return Err(other("Select one or more regions."));
    }
    let mut check = SelfCheck::new();
    let d = s.doc()?;
    let extents = d.extents(&s.space());
    // No visible extents means no bound to compare an area against (`implausible` skips an
    // infinite bound).
    let extents_area = if extents.is_empty() { f64::INFINITY } else { extents.width() * extents.height() };
    for h in &hs {
        check.found(1);
        match d.entity(*h).map(|e| &e.kind) {
            Some(EntityKind::Region(_)) => check.analyzed(1),
            Some(kind) => check.skip(kind.type_name(), "not a region", 1),
            None => check.skip("Missing", "no such object", 1),
        }
    }
    let f = |v: f64| super::fmt_d(s, v);
    let mut out = Vec::new();
    let mut lines = Vec::new();
    for (h, r) in &rs {
        let m = r.props();
        let c = m.centroid;
        let diagonal = if m.bounds.is_empty() { 0.0 } else { m.bounds.min.dist(m.bounds.max) };
        check.implausible(*h, "Region", "perimeter", m.perimeter, diagonal * 10.0, "perimeter is more than 10 x the bounding-box diagonal");
        check.implausible(*h, "Region", "area", m.area, extents_area, "area is larger than the drawing extents");
        // Moments about the centroid, and the principal moments and directions.
        let [ixc, iyc, ixyc] = m.centroid_moments;
        let mid = (ixc + iyc) / 2.0;
        let rad = (((ixc - iyc) / 2.0).powi(2) + ixyc * ixyc).sqrt();
        let (i1, i2) = (mid - rad, mid + rad);
        let ang = 0.5 * (-2.0 * ixyc).atan2(ixc - iyc);
        let gyr = |i: f64| if m.area > 0.0 { (i / m.area).abs().sqrt() } else { 0.0 };
        out.push(json!({
            "handle": h.hex(), "area": m.area, "perimeter": m.perimeter,
            "boundingBox": [[m.bounds.min.x, m.bounds.min.y], [m.bounds.max.x, m.bounds.max.y]],
            "centroid": [c.x, c.y], "momentsOfInertia": [m.ixx, m.iyy], "productOfInertia": m.ixy,
            "radiiOfGyration": [gyr(m.ixx), gyr(m.iyy)], "principalMoments": [i1, i2],
            "principalDirections": [[ang.cos(), ang.sin()], [-ang.sin(), ang.cos()]],
        }));
        lines.push(format!(
            "----------------   REGIONS   ----------------\nArea:                    {}\nPerimeter:               {}\nBounding box:         X: {}  --  {}\n                      Y: {}  --  {}\nCentroid:             X: {}\n                      Y: {}\nMoments of inertia:   X: {}\n                      Y: {}\nProduct of inertia:  XY: {}\nRadii of gyration:    X: {}\n                      Y: {}\nPrincipal moments and X-Y directions about centroid:\n                      I: {} along [{:.4} {:.4}]\n                      J: {} along [{:.4} {:.4}]",
            f(m.area),
            f(m.perimeter),
            f(m.bounds.min.x),
            f(m.bounds.max.x),
            f(m.bounds.min.y),
            f(m.bounds.max.y),
            f(c.x),
            f(c.y),
            f(m.ixx),
            f(m.iyy),
            f(m.ixy),
            f(gyr(m.ixx)),
            f(gyr(m.iyy)),
            f(i1),
            ang.cos(),
            ang.sin(),
            f(i2),
            -ang.sin(),
            ang.cos(),
        ));
    }
    Ok(json!({ "regions": out, "selfCheck": check.to_json(), "message": lines.join("\n") }))
}
