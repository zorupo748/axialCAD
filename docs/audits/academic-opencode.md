# Academic-Readiness Audit — OpenCode (Planar & Precision Systems)

- **Branch:** `integration/pre-omarchy-consolidation`
- **Commit:** `dedea538e18b558246e66f0175453c6f255616a0`
- **Scope:** `RECTANG` (verifying `ae39f48` & `dedea538`), `POLYGON`, and shared precision systems (OSNAP, Dynamic Input, Cursor Projection, UCS/SCP, Polar Tracking, ORTHO, WCS/UCS/OCS transformations).

---

## Executive Summary

1. **`RECTANG` (`ae39f48`, `dedea538`)**: The World-UCS elevation preservation and second-corner cursor projection fixes are solid for World UCS free-plane unprojection. However, two shared precision mechanisms in `crates/ui-egui/src/canvas.rs` still break `RECTANG` (and other 2D commands) under **custom/tilted UCS** or **Polar Tracking / ORTHO in 3D views**.
2. **`POLYGON`**: `PolygonM` (`crates/engine/src/cmd/draw.rs`) does **not** handle `Input::Point3` at all, silently ignoring 3D/OSNAP-resolved points from the canvas, and lacks UCS/elevation/extrusion support in both `run_polygon` and `PolygonM`.

---

## Findings

### [P0] `POLYGON` silently ignores `Input::Point3` and drops UCS/elevation/extrusion

- **Files:**
  - `crates/engine/src/cmd/draw.rs:222-249` (`run_polygon`)
  - `crates/engine/src/cmd/draw.rs:1157-1258` (`PolygonM`)
- **Reproduction:**
  1. Start `POLYGON` interactively in any view where the canvas sends `Input::Point3` (e.g., 3D/isometric view or OSNAP 3D hit).
  2. Enter number of sides (e.g., `6`).
  3. Click a center point or edge endpoint on the canvas.
- **Expected:** `PolygonM` accepts the 3D point, projects it into the active UCS, preserves its Z elevation (if not explicitly overridden), and commits/previews an `LwPolyline` with the UCS normal (`add_entity_with_extrusion`) and OCS elevation.
- **Actual:**
  - In `PolygonM::input` (`crates/engine/src/cmd/draw.rs:1203, 1217, 1228`), only `Input::Point(p)` is matched. `Input::Point3(_)` falls into `_ => {}` (or is skipped in `if let Input::Point(p) = i`) and is **silently ignored**.
  - Neither `PolygonM` nor `run_polygon` transforms points through `s.ucs()` or calls `s.add_entity_with_extrusion(k, normal)`, and `PolygonM::preview` returns `Vec<EntityKind>` (WCS XY at `Z = 0`) rather than `preview_objects` with UCS extrusion/elevation.
- **Root Cause:** `PolygonM` was never updated for the `Input::Point3` / `UcsFrame` / `add_entity_with_extrusion` pipeline.

---

### [P1] Custom UCS (`!is_world_ucs`) ignores `prompt_base3` elevation for 2D commands (`spatial == false`)

- **File:** `crates/ui-egui/src/canvas.rs:3054-3065`
- **Reproduction:**
  1. Define and activate a custom UCS (e.g., rotated or translated).
  2. Switch to a 3D/isometric view.
  3. Run `RECTANG`, pick a first corner with non-zero UCS Z (e.g., via OSNAP onto an elevated entity at `Z = 100`).
  4. Move the cursor to pick the second corner.
- **Expected:** Because `RectM2::prompt` sets `prompt_base3 = s.ucs().to_world(Vec3::new(p.x, p.y, self.elevation))`, the second-corner cursor ray should unproject onto the UCS plane shifted to `Z = self.elevation`.
- **Actual:** Line `3054` gates `shifted_ucs` on `if spatial && !is_world_ucs && !app.session.drawing_plane_offset_is_manual()`. Since `RECTANG` has `spatial == false`, `shifted_ucs` is `None`. Line `3063` (`cam.unproject_to_ucs(q, &shifted_ucs.unwrap_or(ucs))`) projects onto `ucs` at `Z = 0`, causing a preview-vs-cursor discrepancy in custom UCS.
- **Root Cause:** `shifted_ucs` unnecessarily requires `spatial == true` instead of checking `prompt_base3.is_some()`.

---

### [P1] Polar Tracking / 2D OSNAP / ORTHO in 3D views use `raw_world` (`Z = 0`) instead of `pp` (`continuation_offset`) for non-`LINE` 2D commands

- **File:** `crates/ui-egui/src/canvas.rs:3072-3080`, `3235`
- **Reproduction:**
  1. Switch to a 3D/isometric view (World UCS) with Polar Tracking enabled.
  2. Run `RECTANG`, pick first corner at `Z = 100`.
  3. Move cursor to trigger Polar Tracking or 2D snap/tracking.
- **Expected:** `raw2` passed to `effective_point(app, raw2, ...)` at line `3235` should be `pp.map_or(raw_world, |p| plane.coordinates(p))` (the cursor projected onto the elevated `continuation_offset` plane at `Z = 100`).
- **Actual:** At lines `3072-3078`, `r2` only uses `pp` when `spatial` or `line_prompt` is true; otherwise it falls back to `raw_world` (`xf.to_world(hp)` at `Z = 0`). Thus `effective_point` evaluates Polar Tracking / OTRACK / 2D snap against `Z = 0` rather than `Z = 100`, causing angular/spatial snap errors when `Z != 0` in 3D views.
- **Root Cause:** `r2` calculation at `3072-3078` does not account for non-`LINE` commands that have `prompt_base3` (elevated `continuation_offset`).

---

### [P2] `RECTANG` rotation sub-prompts (`RAsk::Rotation`, `RAsk::RotPick2`) omit `base3`

- **File:** `crates/engine/src/cmd/draw2.rs:1793-1798`
- **Reproduction:**
  1. In a 3D/isometric view, run `RECTANG`, pick first corner at `Z = 100`.
  2. Type `R` (`Rotation`) or `P` (`Pick points`) and pick points on screen.
- **Expected:** `RAsk::Rotation` and `RAsk::RotPick2(b)` should carry `base3` at `self.elevation` so cursor projection stays on the `Z = 100` plane.
- **Actual:** `RAsk::Rotation` calls `.base_opt(self.first)` and `RAsk::RotPick2(b)` calls `.base(b)` without `.base3(...)`.
- **Root Cause:** `dedea538` added `.base3(...)` only to the main second-corner prompt (`draw2.rs:1808`), not to the rotation sub-prompts.

---

### [P3] `RectM2::prompt` skips `base3` when `self.elevation.abs() <= 1e-12`

- **File:** `crates/engine/src/cmd/draw2.rs:1808`
- **Note:** When `self.elevation == 0.0` in a custom UCS, `base3` is omitted. While `ucs` at `z = 0` coincides with `ucs.origin`, passing `base3` unconditionally when `self.first` is `Some(p)` (i.e. `pr.base3(s.ucs().to_world(Vec3::new(p.x, p.y, self.elevation)))`) would make the elevated/UCS projection path uniform.

---

## Verification Notes

- Inspected commits `ae39f48` and `dedea538` directly via `git show`.
- `cargo test -p cadcraft-engine rectang_elevation` was launched (targeted test, no full-workspace build).
