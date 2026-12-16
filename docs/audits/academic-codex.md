# Academic-Readiness Audit — Curves (`CIRCLE`, `ARC`, `ELLIPSE`, `SPLINE`)

- **Auditor:** Codex
- **Branch:** `integration/pre-omarchy-consolidation`
- **Commit:** `dedea538e18b558246e66f0175453c6f255616a0`
- **Scope:** `CIRCLE` (center+radius, diameter, 2P, 3P, TTR, TTT), `ARC` (3P, Start-Center-End, Center-Radius-Start-End, `arc.*` variants, `arc.continue`), `ELLIPSE` (full, axis, arc), `SPLINE` (Fit, CV) across both interactive (`Interactive`) and JSON/MCP (`run_*`) paths.

---

## Summary of Findings

| Severity | Count | Summary |
|---|---:|---|
| **P0** | 4 | UCS/3D coordinate loss, double-transformation in `CIRCLE` 2P/3P, and `Input::Point3` rejection/drop in `ARC`, `ELLIPSE`, `SPLINE` |
| **P1** | 2 | `CIRCLE` variants (`run_circle_variant`, TTR/TTT) ignore UCS/Z; `CircleM` 3P collinearity hangs interactive state |

---

## P0 Findings

### P0-1: `CIRCLE` 2P and 3P double-transform UCS coordinates and drop Z
- **Files:**
  - `crates/engine/src/cmd/draw.rs:175-188` (`run_circle`)
  - `crates/engine/src/cmd/draw.rs:1004-1011` (`CircleM::process_point`)
  - `crates/engine/src/cmd/draw.rs:1121-1125` (`CircleM::preview`)
- **Root Cause:**
  1. In `run_circle`, `p1`, `p2`, `p3` are parsed with `point_param` (dropping Z). Each point is transformed to WCS via `ucs.to_world2(a)`, then `.xy()` discards Z and takes WCS XY. `Circle::from_2_points` / `Circle::from_3_points` computes `ci.center` in WCS XY, and then `ucs.to_world2(ci.center)` applies the UCS transform a **second** time.
  2. In `CircleM::process_point`, `self.pts` stores WCS `Vec3` points, but modes `1` (3P) and `2` (2P) pass `self.pts[i].xy()` (WCS XY) into `Circle::from_3_points` / `Circle::from_2_points` and then call `s.ucs().to_world2(c.center)` (double-transforming).
  3. In `CircleM::preview`, `self.pts[0].xy()` (WCS XY) is mixed with `c: Vec2` (UCS XY) and returned as `circle(ci.center, ci.radius)` at Z=0.
- **Reproduction:** Set a displaced or rotated UCS (e.g. origin `(10, 20, 5)`), then run `CIRCLE` with `2P` or `3P` (either interactively or via `engine.execute`).
- **Expected:** Circle is constructed in the active UCS plane (or plane of the 3 points) and its center is transformed once to WCS with the UCS extrusion.
- **Actual:** Center is double-transformed by `ucs.to_world2(...)` and Z is lost.

### P0-2: `ARC` (`run_arc`, `SeqM`, `arc.*`, `arc.continue`) ignores UCS, drops Z, and rejects `Input::Point3`
- **Files:**
  - `crates/engine/src/cmd/draw.rs:200-220` (`run_arc`)
  - `crates/engine/src/cmd/draw2.rs:332-428` (`SeqM` — interactive `ARC` and `arc.*` variants)
  - `crates/engine/src/cmd/draw2.rs:439-482` (`arc_from_params`, `run_arc_variant`, `run_arc_continue`)
  - `crates/engine/src/cmd/draw2.rs:489-527` (`ArcContinueM`)
- **Root Cause:**
  - `run_arc`, `arc_from_params`, `run_arc_variant`, and `run_arc_continue` all use `point_param` / `point_req` (2D `Vec2`), never consult `s.ucs()`, and call `s.add_entity(arc(&a))` which places the arc at WCS Z=0 with extrusion `(0, 0, 1)`.
  - `SeqM::input` only matches `(Input::Point(q), _)` and returns `Err(other("Point or value required."))` when `Input::Point3` is received.
  - `ArcContinueM::input` only matches `Input::Point(e)` and returns `Err(other("Point required."))` for `Input::Point3`.
- **Reproduction:** Activate a non-world UCS (e.g. elevated Z=10 or rotated), then run `ARC` or `arc.continue`.
- **Expected:** Arcs are created in the active UCS plane with proper elevation and extrusion, and `Input::Point3` is accepted.
- **Actual:** Arcs are placed on WCS Z=0; `Input::Point3` fails with an error.

### P0-3: `ELLIPSE` (`run_ellipse`, `EllipseM`, `run_ellipse_axis`, `run_ellipse_arc`) ignores UCS, drops Z, and silently ignores `Input::Point3`
- **Files:**
  - `crates/engine/src/cmd/draw.rs:251-264` (`run_ellipse`)
  - `crates/engine/src/cmd/draw.rs:1324-1455` (`EllipseM`)
  - `crates/engine/src/cmd/draw2.rs:717-744` (`run_ellipse_axis`, `run_ellipse_arc`)
- **Root Cause:**
  - `run_ellipse`, `run_ellipse_axis`, and `run_ellipse_arc` use 2D `point_req` / `point_param`, convert via `v3(...)` (Z=0), and never use `s.ucs()` or `add_entity_with_extrusion`.
  - `EllipseM::input` only matches `Input::Point(p)` and silently falls through `_ => {}` on `Input::Point3`.
- **Reproduction:** Activate a non-world UCS or send `Input::Point3` to `EllipseM`.
- **Expected:** Ellipse is placed in the active UCS plane with proper elevation/extrusion; `Input::Point3` is accepted.
- **Actual:** Ellipse is placed at WCS Z=0; `Input::Point3` is silently ignored.

### P0-4: `SPLINE` (`run_spline`, `SplineM`, `run_spline_cv`, `SplineCvM`) ignores UCS, drops Z, and silently ignores `Input::Point3`
- **Files:**
  - `crates/engine/src/cmd/draw.rs:288-308` (`run_spline`)
  - `crates/engine/src/cmd/draw.rs:1552-1675` (`SplineM`)
  - `crates/engine/src/cmd/draw2.rs:2250-2310` (`run_spline_cv`, `SplineCvM`)
- **Root Cause:**
  - `run_spline` and `run_spline_cv` use `points_param` (2D `Vec2`), ignoring Z and `s.ucs()`.
  - `SplineM::input` and `SplineCvM::input` only match `Input::Point(p)` and silently fall through `_ => Ok(Step::Continue)` on `Input::Point3`.
- **Reproduction:** Activate a non-world UCS or send `Input::Point3` to `SplineM` / `SplineCvM`.
- **Expected:** Spline points are transformed from UCS to WCS (or 3D points preserved); `Input::Point3` is accepted.
- **Actual:** Spline is placed at WCS Z=0; `Input::Point3` is silently ignored.

---

## P1 Findings

### P1-1: `CIRCLE` variants (`run_circle_variant`, `run_circle_ttr`, `run_circle_ttt`, `TanCircleM`) ignore UCS and drop Z
- **Files:**
  - `crates/engine/src/cmd/draw2.rs:529-546` (`run_circle_variant`)
  - `crates/engine/src/cmd/draw2.rs:561-582` (`run_circle_ttr`, `run_circle_ttt`)
  - `crates/engine/src/cmd/draw2.rs:585-625` (`TanCircleM`)
- **Root Cause:** All three JSON handlers use `point_param` / `point_req` (2D) and `s.add_entity(circle(...))` without `s.ucs()` or `add_entity_with_extrusion`. `TanCircleM::input` explicitly drops Z via `Input::Point3(p3) => Some(p3.xy())`.

### P1-2: `CircleM` 3P interactive mode stalls on collinear points
- **File:** `crates/engine/src/cmd/draw.rs:1004-1007` (`CircleM::process_point`)
- **Root Cause:** When `self.mode == 1` (3P) and `self.pts.len() == 3`, if `Circle::from_3_points(...)` returns `None` (collinear points), `done` is `None` and `process_point` returns `Ok(Step::Continue)` with 3 points still in `self.pts`. Subsequent points push `self.pts.len()` to 4+, which never matches `self.pts.len() == 3`, leaving the command stuck.
- **Expected:** Pop the 3rd point (or reset) and return an error `"Points are collinear."` so the user can re-pick.
