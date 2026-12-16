# Auditoría Consolidada de Preparación Académica — axialCAD

**Fecha:** 2026-12-15  
**Rama:** `integration/pre-omarchy-consolidation`  
**Commit base:** `dedea538e18b558246e66f0175453c6f255616a0`  
**Agentes participantes:**
- **Antigravity:** Geometría espacial y líneas (`LINE`, `PLINE`, `3DPOLY`, `POINT`, `XLINE`, `RAY`) — [academic-antigravity.md](file:///home/zorupo/Documentos/axialCAD/docs/audits/academic-antigravity.md)
- **Codex:** Curvas y circunferencias (`CIRCLE`, `ARC`, `ELLIPSE`, `SPLINE`) — [academic-codex.md](file:///home/zorupo/Documentos/axialCAD/docs/audits/academic-codex.md)
- **OpenCode:** Entidades planares y sistemas compartidos de precisión (`RECTANG`, `POLYGON`, OSNAP, entrada dinámica, proyección del cursor, SCP/UCS, Polar, ORTO) — [academic-opencode.md](file:///home/zorupo/Documentos/axialCAD/docs/audits/academic-opencode.md)

---

## 1. Matriz de comandos y variantes

| Comando | Ruta Interactiva | Ruta JSON / MCP | SCP / Elevación | Gravedad máx. |
|---|---|---|---|---|
| `LINE` | Espacial 3D (`Point3`, `base3`) | Espacial 3D (`points3_param`) | WCS directo | OK |
| `3DPOLY` | Espacial 3D (`Point3`, `base3`) | Espacial 3D (`point3_value`) | WCS directo | OK |
| `RECTANG` | Conserva Z de `p1` y proyecta cursor (`base3`) | Conserva Z de `p1`, respeta `elevation=0` | Falla en SCP personalizado (`shifted_ucs` requiere `spatial`) y Polar/ORTHO (`raw2`) | **P1** |
| `POINT` | `Point3` OK; `Point` usa `v3(p)` (`Z=0`) | Pierde Z (`point_param` + `v3(q)`) | No usa `ucs.to_world2` en `Point` | **P0** |
| `RAY` | Ignora `Point3`, solo `Vec2` | Pierde Z (`point_req` + `v3`) | Sin soporte 3D/SCP | **P0** |
| `XLINE` | Ignora `Point3`, solo `Vec2` | Pierde Z (`point_param`) | Sin soporte 3D/SCP | **P0** |
| `PLINE` | Planar 2D (`LwPolyline` `elevation=0`) | `vertex_value` solo `Vec2`, sin `elevation` | Sin soporte SCP/elevación | **P0** |
| `POLYGON` | Ignora `Point3` | Pierde Z, sin `ucs` ni extrusión | Sin soporte SCP/elevación | **P0** |
| `CIRCLE` (Center) | Conserva Z en `Center+R` | `point3_param("center")` OK | `to_world` OK | OK (variante centro) |
| `CIRCLE` (2P/3P/TTR/TTT) | Doble transformación UCS en `process_point`; `preview` mezcla WCS/UCS | `2P/3P` pierden Z y hacen doble transformación `to_world2` | Roto en SCP y 3D | **P0** |
| `ARC` (todas variantes) | Rechaza `Point3`, ignora SCP | Pierde Z (`point_param`), ignora SCP | Roto en SCP y 3D | **P0** |
| `ELLIPSE` (todas) | Ignora `Point3`, ignora SCP | Pierde Z (`point_param`), ignora SCP | Roto en SCP y 3D | **P0** |
| `SPLINE` (Fit/CV) | Ignora `Point3`, ignora SCP | Pierde Z (`points_param`), ignora SCP | Roto en SCP y 3D | **P0** |

---

## 2. Causas raíz compartidas (Revisión cruzada)

1. **Pérdida sistemática de Z en helpers JSON (`point_param` / `points_param` / `vertex_value`)**:
   - `POINT`, `RAY`, `XLINE`, `PLINE`, `POLYGON`, `CIRCLE` (2P/3P), `ARC`, `ELLIPSE` y `SPLINE` leen puntos 2D (`Vec2`) en lugar de `Vec3` (`point3_param` / `points3_param`), descartando la coordenada Z.
2. **Comandos interactivos que ignoran `Input::Point3` (`_ => Ok(Step::Continue)`)**:
   - `RAY`, `XLINE`, `POLYGON`, `ARC`, `ELLIPSE` y `SPLINE` no manejan `Input::Point3(p3)` o solo almacenan `Vec2`.
3. **Proyección compartida en `canvas.rs` (`shifted_ucs` y `raw2`)**:
   - `shifted_ucs` (`crates/ui-egui/src/canvas.rs:3054-3065`) está condicionado a `spatial && !is_world_ucs`, impidiendo que comandos planares con `prompt_base3` (como `RECTANG`) proyecten sobre el plano elevado de un SCP personalizado.
   - `raw2` (`crates/ui-egui/src/canvas.rs:3072-3080`, `3235`) usa `raw_world` (`Z = 0`) cuando `spatial == false && line_prompt == false`, desalineando Polar Tracking y ORTO en vistas 3D para comandos planares elevados.

---

## 3. Orden recomendado de implementación (Siguiente fase)

1. **Fase 1 — Infraestructura compartida de proyección (`canvas.rs`)**:
   - Corregir `shifted_ucs` y `raw2` para respetar `prompt_base3` en comandos planares elevados (beneficia a `RECTANG` y a todos los comandos planares que adopten `base3`).
2. **Fase 2 — Entidades espaciales simples (`POINT`, `RAY`, `XLINE`)**:
   - Migrar `run_point`, `run_ray`, `RayM`, `run_xline2` y `XlineM2` a `Vec3` / `point3_param` / `Input::Point3` / `base3`.
3. **Fase 3 — `CIRCLE` y `ARC`**:
   - Corregir la doble transformación UCS en `CIRCLE` 2P/3P y el bloqueo de 3 puntos colineales en `CircleM`.
   - Añadir soporte de plano SCP + elevación de primer punto (`base3` + `add_entity_with_extrusion`) en `ARC`.
4. **Fase 4 — `POLYGON`, `PLINE`, `ELLIPSE` y `SPLINE`**:
   - Unificar soporte `Input::Point3`, transformación UCS, `elevation` del primer punto (en planares) y `Vec3` completo en `SPLINE`.

---

## 4. Limitaciones de la auditoría
- La auditoría se ha realizado mediante inspección directa del código fuente, revisión cruzada entre los tres agentes y las pruebas ya ejecutadas en `cadcraft-engine` y `cadcraft-ui-egui` (incluyendo las 8 pruebas de `rectang_elevation` y `test_rectang_elevated_preview_and_commit_follow_cursor_in_isometric_view`).
- No se han modificado todavía los comandos defectuosos (`CIRCLE`, `ARC`, `POLYGON`, `PLINE`, `POINT`, `RAY`, `XLINE`, `ELLIPSE`, `SPLINE`) ni la instancia instalada en `~/.local`.
