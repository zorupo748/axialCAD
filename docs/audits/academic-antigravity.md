# Auditoría Académica — Antigravity (Geometría Espacial y Líneas)

**Rama:** `integration/pre-omarchy-consolidation`  
**Commit base:** `dedea538e18b558246e66f0175453c6f255616a0`  
**Alcance:** `LINE`, `PLINE`, `3DPOLY`, `POINT`, `XLINE`, `RAY`

---

## Resumen ejecutivo

- **`LINE` y `3DPOLY`** son verdaderamente espaciales (conservan `Vec3` en WCS, soportan `Input::Point3`, `base3` para proyección del cursor y `Undo`/`Close`).
- **`POINT`** conserva `Z` en la ruta interactiva (`Input::Point3`), pero **pierde `Z` en la ruta JSON/MCP (`run_point`)**.
- **`RAY` y `XLINE`** son estrictamente 2D en ambas rutas: pierden `Z` en JSON/MCP (`point_req`/`point_param` + `v3(...)`) e ignoran `Input::Point3` en modo interactivo.
- **`PLINE`** es planar 2D (`LwPolyline` con `elevation = 0.0`): en JSON/MCP (`run_pline`) usa `vertex_value` (solo `Vec2`) sin `elevation` ni transformación UCS.

---

## Hallazgos clasificados

### P0 — Pérdida de coordenadas Z / errores geométricos
1. **`POINT` JSON/MCP (`run_point` en `crates/engine/src/cmd/draw.rs:266-276`)**
   - **Causa raíz:** Usa `point_param(p, "at")` y `points_param(p, "points")` (solo `Vec2`) y construye `Point { p: v3(q), angle: 0.0 }` con `z = 0.0`.
   - **Reproducción:** `engine.execute("point", {"at": [10, 20, 50]})` crea un punto en `(10, 20, 0)`.
   - **Corrección propuesta:** Usar `point3_param` / `points3_param`.

2. **`RAY` JSON/MCP (`run_ray` en `crates/engine/src/cmd/draw.rs:278-286`) e interactivo (`RayM` en `draw.rs:1494-1532`)**
   - **Causa raíz:** `run_ray` usa `point_req` (solo `Vec2`) y `v3(b)`/`v3(dir)` con `z = 0.0`. `RayM` almacena `base: Option<Vec2>` y no implementa `Input::Point3(p3)`.
   - **Reproducción:** `engine.execute("ray", {"base": [0, 0, 100], "through": [0, 0, 200]})` falla con `"through point equals base"` al proyectar ambos a `(0, 0)`.
   - **Corrección propuesta:** Migrar `run_ray` a `point3_req` y `RayM` a `Vec3` con `Input::Point3` y `base3`.

3. **`XLINE` JSON/MCP (`run_xline2` en `crates/engine/src/cmd/draw2.rs:1382-1412`) e interactivo (`XlineM2` en `draw2.rs:1429-1510`)**
   - **Causa raíz:** `run_xline2` usa `point_param` (solo `Vec2`) y `XlineM2` almacena `base: Option<Vec2>` sin soporte para `Input::Point3`.
   - **Reproducción:** No permite construir líneas auxiliares verticales ni en planos `Z != 0` en 3D.

4. **`PLINE` JSON/MCP (`run_pline` en `crates/engine/src/cmd/draw.rs:143-159`)**
   - **Causa raíz:** `vertex_value` (`draw.rs:135-141`) solo lee `Vec2` y `run_pline` no acepta `elevation` ni toma `Z` del primer vértice ni transforma por `s.ucs()`.

### P1 — Interacción y coherencia espacial
5. **`POINT` interactivo con `Input::Point(p)` (`PointM` en `crates/engine/src/cmd/draw.rs:1482-1485`)**
   - **Causa raíz:** `Input::Point(p)` usa `v3(p)` (`z = 0.0`) en lugar de `s.ucs().to_world2(p)`. En SCP desplazados o inclinados, un punto 2D cae en WCS `Z = 0`.
