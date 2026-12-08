# axialCAD · Nota técnica: corrección scale_3d (comando SCALE)

**Alcance:** evidencia de pruebas automatizadas comunicadas por el agente y de aceptación geométrica mediante MCP para el caso de la tienda.

**Commit asociado a la corrección:** `2551c67`
(`fix(scale): apply uniform 3D scale including Z in SCALE command`).

**Contexto:** las pruebas y la compilación del binario de aceptación se realizaron antes del commit, sobre un árbol de trabajo que también contenía cambios MCP ajenos. Esos cambios no forman parte del commit de la corrección.

Las comprobaciones se comunicaron antes del commit `2551c67`. Según el informe del agente, ese commit recoge los cambios de scale_3d comprobados. El árbol de trabajo también contenía cambios MCP ajenos que no se incluyeron en el commit. No se repitieron las pruebas después del commit.

## 1. Corrección

El comando `SCALE` usaba una matriz afín 2D (`Mat3::scale_about(base.xy(), factor)`) que ignoraba la coordenada Z. Se añade `EntityKind::scale_3d(origin, factor)` en `crates/doc/src/entity.rs` implementando `q = base + factor * (p - base)` en las tres coordenadas. Se usa tanto en la ejecución del comando (`scale_entities_3d` en `crates/engine/src/cmd/modify.rs`) como en el cálculo del preview interactivo (`SelectThen::preview`). Los sólidos (`Solid3d`) conservan su transformación receta-específica (`Solid3d::scale`) y no pasan por la matriz 2D. `LwPolyline` y `Hatch` ajustan su `elevation` una sola vez.

Archivos del commit (5, exclusivamente scale_3d):
- `crates/doc/src/entity.rs` (+120)
- `crates/engine/src/cmd/modify.rs` (+11/−3)
- `crates/engine/tests/it/scale_3d.rs` (+131, nuevo)
- `crates/engine/tests/it/main.rs` (+1, registro `mod scale_3d;`)
- `crates/engine/tests/it/solid3d_scale.rs` (+2/−2, test preexistente ajustado a comportamiento 3D correcto)

## 2. Resultados automatizados comunicados por el agente

Los resultados que siguen son **resultados de pruebas automatizadas comunicadas por el agente**, no hechos verificados independientemente. Se ejecutaron sobre el árbol de trabajo local (rama `integration/mcp-unified`) antes del commit `2551c67`, con la corrección de `scale_3d` aplicada en el working tree.

| Comando | Resultado comunicado por el agente |
|---------|-----------------------------------|
| `cargo check -p cadcraft-doc -p cadcraft-engine` | 0 errores (solo warnings de manifiesto preexistentes) |
| Comprobación de formato | El agente comunicó una comprobación de formato satisfactoria sobre los cinco archivos; no se dispone en esta nota de la invocación exacta recuperada del registro. |
| `cargo test -p cadcraft-engine --test it scale_3d` | 7 passed, 0 failed |
| `cargo test -p cadcraft-engine --test it solid3d_scale` | 13 passed, 0 failed |

### Aclaración: el filtro `scale_3d` ejecutó 7 pruebas, no 6

El archivo nuevo `crates/engine/tests/it/scale_3d.rs` contiene **6** pruebas. El filtro posicional `cargo test` matchea por substring, por lo que también ejecutó `solid3d_scale::interactive_scale_3d_base_reference_copy_preview_and_pick` (su nombre contiene `scale_3d`). Total: 6 + 1 = **7 pruebas**.

Listado de las 7:
1. `scale_3d::scale_3d_line_scales_z_about_base`
2. `scale_3d::scale_3d_base_with_nonzero_z_scales_z_correctly`
3. `scale_3d::scale_2d_preserves_z_zero_no_regression`
4. `scale_3d::scale_3d_copy_true_leaves_original_intact`
5. `scale_3d::scale_3d_undo_redo_restores_and_reapplies`
6. `scale_3d::scale_3d_shared_endpoints_keep_coinciding`
7. `solid3d_scale::interactive_scale_3d_base_reference_copy_preview_and_pick` (matchea por substring)

## 3. Binario de aceptación

El binario de aceptación (hash `e1b525b14235dafdd22068a3fb96123f59593e8d8f3b8d1ba7b25b3c510a856c`) se compiló desde el árbol de trabajo anterior al commit `2551c67`, con la corrección de `scale_3d` ya aplicada. **No** se compiló desde el commit `2551c67`.

### Coordenadas verificadas en aceptación MCP (caso tienda)

| Elemento | Original | Tras SCALE ×1,1 |
|----------|----------|-----------------|
| Base (ancho × alto) | 430 × 300 | 473 × 330 |
| Paredes laterales (Z) | 200 | ≈220 |
| Cumbrera (Z) | 260 | ≈286 |
| Identificadores | 14 | 14 (mismos) |
| Extremos compartidos | coinciden | coinciden |
| DWG | — | no guardado |

Deshacer recuperó las coordenadas originales; rehacer recuperó el resultado escalado.

## 4. Alcance de esta evidencia y distinciones

Esta evidencia tiene alcance limitado al binario de aceptación, al perfil de aceptación y al caso probado (tienda). No es aceptación de todos los tipos de entidad ni de la vista previa interactiva.

- **Aceptación geométrica MCP completada para la tienda:** se verificó mediante lectura de geometría a través del puente MCP, incluida la comprobación de deshacer y rehacer.
- **Comprobación visual interactiva pendiente:** no se ha declarado superada la comprobación visual interactiva (arrastrar durante `SCALE` y confirmar en pantalla).
- **CI completa y otras suites no ejecutadas:** `cargo xtask ci` completo (etapas wasm, assets, layers) y tests de otras crates (`geom`, `brep`, `dxf`, `io`, …) quedan pendientes.

## 5. Incidencias únicamente como propuestas

Las siguientes se registran como propuestas independientes; no se presentan como creadas ni se les asigna versión de resolución:

1. Colisión de puerto entre `--control` y el servidor del panel MCP.
2. Comprobación de procesos antes de reemplazar el binario de aceptación.

## 6. Exclusiones de alcance

- Esta evidencia no cubre todos los tipos de entidad ni acredita la comprobación visual interactiva.
- Los cambios MCP ajenos quedan fuera del commit de scale_3d.
- Esta documentación no asigna una versión final ni acredita una publicación en GitHub.

## Validación automatizada de la candidata de integración

- Commit base: b70274d.
- Corrección adicional: eliminación del getter de pruebas instance_id sin uso, posteriormente recogida en cbdbd3d.
- La CI se ejecutó antes de crear cbdbd3d, sobre b70274d más ese parche local. No se ejecutó originalmente sobre un checkout del commit cbdbd3d ya creado.
- Según el registro y el informe del agente, `cargo xtask ci` terminó con código 0 y superó fmt, clippy, test, i18n, assets, layers y wasm.
- La etapa nextest comunicó 3273 pruebas satisfactorias.
- Los filtros `scale_3d` y `solid3d_scale` habían comunicado, respectivamente, 7 y 13 pruebas satisfactorias. No son 20 pruebas distintas: ambos filtros comparten una prueba.
- Conserva las variables de entorno y la referencia local al log.
- La aceptación geométrica MCP de la tienda corresponde al binario/perfil anterior, compilado desde el árbol de trabajo que también contenía cambios MCP locales.
- Esa aceptación no acredita por sí sola el funcionamiento MCP de la candidata limpia.
- La aceptación manual de la candidata y la comprobación visual interactiva de SCALE siguen pendientes.
- Las propuestas de puerto y sustitución del binario siguen sin incidencia creada ni versión de resolución comprometida.
