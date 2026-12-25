# Evaluación de kernel geométrico: Truck vs Open CASCADE (OCCT)

Rama: `experimental/occt-evaluation` (base `a1b197c`).
Fecha: 2026-12-20. Autor: evaluación encargada por el propietario del proyecto.
Naturaleza: **prueba de concepto externa al repositorio** — todo el código de la
evaluación (wrapper C++, harness Rust, resultados) vive en el sandbox
`/home/zorupo/Documentos/occt-sandbox/`, fuera de axialCAD. No se ha modificado
la candidata de lanzamiento ni ningún código de producción. La autorización
excepcional de OCCT/C++/FFI aplica solo a esta evaluación; las restricciones de
AGENTS.md siguen vigentes para producción.

## 1. Método y reproducibilidad

- **Truck**: `crates/brep` de axialCAD @ `a1b197c` (incluye todas las correcciones
  BUG-006 en `vendor/truck`, rev upstream `78d699b` + parches axialCAD), usado
  mediante dependencia de ruta con la misma sección `[patch]` que el workspace.
- **OCCT**: 7.9.3 (paquete Arch `opencascade-1:7.9.3-4`, extraído en el sandbox
  sin instalar en el sistema) mediante un wrapper C++ mínimo con API C
  (`wrapper/occt_wrap.cpp`, ~260 líneas: primitivas box/cylinder, fuse/cut/common,
  volumen, BRepCheck, conteos, UnifySameDomain, export STL propio).
- **Harness**: `harness/src/main.rs` — mismo geometry código para ambos backends,
  oráculos analíticos independientes calculados desde primeros principios.
- **Tolerancias**: Truck `SubtractOptions::default()` (tolerancia 0.05, la de
  producción); OCCT defaults (Precision::Confusion 1e-7); mallado 0.1 en ambos.
- **Mediciones**: 10 ejecuciones por caso y backend (determinismo: volúmenes
  bitwise idénticos), mediana de tiempos de pared, pico RSS por `VmHWM` de
  `/proc/self/status` en proceso fresco por caso. Mismo equipo, misma sesión.
- **Reproducir**: `cd /home/zorupo/Documentos/occt-sandbox && ./wrapper/build.sh`,
  `cd harness && RUSTFLAGS="-L ../wrapper" cargo build --release`,
  `cd .. && RUNS=10 ./run_all.sh`. Resultados crudos en `results/*.jsonl`,
  resumen en `results/summary.json`.

## 2. Resultados medidos (10 ejecuciones por celda)

| Caso | Truck ok | Truck err.rel | Truck t.med | OCCT ok | OCCT err.rel | OCCT t.med | RSS Truck/OCCT |
|---|---|---|---|---|---|---|---|
| 1 Unión cilindro horizontal + pedestal (BUG-006) | 10/10 | 4,6e-05 | 255 ms | 10/10 | **0 (exacto)** | **12 ms** | 17,5 / 20,1 MB |
| 2 Taladro pasante + alojamiento ciego (BUG-006) | 10/10 | 1,4e-04 | **6174 ms** | 10/10 | **2e-16** | **16 ms** | 17,1 / 20,2 MB |
| 3 Sustracción caja contenida (planar) | 10/10 | 3,5e-16 | 4 ms | 10/10 | 3,5e-16 | 4 ms | 14,9 / 18,7 MB |
| 3b Sustracción **cilindro** contenido | **0/10 (panic)** | – | 16 ms | 10/10 | **2e-16** | 3 ms | 15,4 / 18,6 MB |
| 4 Taladros cruzados (oráculo Steinmetz) | **0/10 (non-transversal)** | – | 5437 ms | 10/10 | **5e-13** | **19 ms** | 17,2 / 20,8 MB |
| 5a Caras coincidentes (fuse) | 10/10 | 1e-16 | (parte de 186 ms) | 10/10 | 0 | (parte de 20 ms) | – |
| 5b Cilindros coaxiales coincidentes (fuse) | **falla** | – | – | 10/10 | **0 (exacto)** | – | – |
| 5c Corte con cilindro inscrito (tangente) | **falla (non-transversal)** | – | – | 10/10 | **0 (exacto)** | – | – |
| 6 Pieza mecánica completa (secuencia MCP) | 10/10 | sin oráculo* | **6852 ms** | 10/10 | sin oráculo* | **22 ms** | 19,8 / 20,3 MB |
| 7 Secuencia de 20 booleanas repetidas | **0/10 (panic en union)** | – | 1422 ms | 10/10 | **1e-16** | **155 ms** | 15,4 / 21,4 MB |
| 8 Fusión de caras coplanares | 10/10 | 0 | **1,1 ms** | 10/10 | 0 | 5,4 ms | 14,3 / 20,4 MB |
| 9 Export STL + validación topológica | 10/10 | 4,6e-05 | 265 ms | 10/10 | **0** | 15 ms | 17,4 / 22,0 MB |

\* Caso 6 no tiene oráculo cerrado (el taladro intersecta el cilindro horizontal);
se comparan kernels entre sí: Truck 149435,76 vs OCCT 149424,96 (Δ 10,8 = 7e-5
relativo). Dado que OCCT clavó todos los oráculos analíticos a precisión de
máquina y Truck muestra error sistemático por exceso en casos curvos, la
inferencia (etiquetada como tal) es que OCCT está más cerca del valor real.

**Determinismo**: ambos kernels deterministas — volúmenes bitwise idénticos en las
10 ejecuciones de todos los casos exitosos. Los fallos de Truck también son
deterministas (mismo error en las 10 corridas).

**Validez topológica**: todos los resultados exitosos de ambos kernels pasan su
validador (Truck: informe de topología de malla — 0 aristas abiertas, 0 no
manifold, orientación consistente; OCCT: BRepCheck_Analyzer). STL exportados por
ambos: estanco (0 aristas abiertas, 0 no manifold) en los dos.

**Mallado (caso 9)**: con tolerancia nominal 0.1 en ambos, OCCT genera 160
triángulos vs 988 de Truck (6× más eficiente; volumen de malla coherente con la
desviación cordal en ambos: OCCT 160809 vs B-rep 160838; Truck 160791 vs 160831).

**Caso 8 (caras coplanares)**: la unión de dos medias cajas deja 10 caras en OCCT
(cresta conservada por defecto) pero `ShapeUpgrade_UnifySameDomain` la reduce a
6 exactas; el fast-path de cajas de Truck produce directamente la malla limpia
(12 triángulos = 6 caras) en 1,1 ms, pero su API pública no expone operación de
unificación ni conteo de caras B-rep.

**Memoria**: pico RSS comparable; OCCT +3–5 MB (bibliotecas compartidas cargadas).

**Dependencias**: OCCT modelado = **29 MB de .so** (13 toolkits TK*) más
dependencias transitivas; paquete completo 72 MB de libs + 44 MB de headers.
Truck = 3,5 MB de fuente vendorizada que se compila estáticamente dentro del
binario (el harness completo con Truck pesa 3,0 MB).

## 3. Bloque 1 — Superioridad técnica

**OCCT es claramente superior en robustez, precisión y rendimiento** en esta
batería:

1. **Robustez**: OCCT resolvió 10/10 casos con resultados válidos; Truck falló
   4 configuraciones (3b, 4, 5b, 5c, 7 — cinco operaciones concretas), incluidas
   **dos panic internos del kernel** (3b: `panic in boolean difference`;
   7: `panic in boolean union`) que solo contiene el guard `catch_unwind` de
   axialCAD. Un kernel que hace panic con geometría válida es inaceptable para
   producción a largo plazo.
2. **Precisión**: OCCT clonó todos los oráculos analíticos a precisión de
   máquina (0 a 5e-13). Truck tiene error sistemático por exceso en casos curvos
   (4,6e-5 y 1,4e-4 relativos; en valores absolutos, ~7,4 y ~18,2 unidades
   cúbicas de material de menos eliminada de la esperada).
3. **Rendimiento**: OCCT es 22–400× más rápido en booleanas curvas
   (caso 2: 16 ms vs 6174 ms; caso 6: 22 ms vs 6852 ms). Esto explica
   directamente los «>20 s» que el usuario observó en sesiones MCP reales.
   Truck solo gana en operaciones planares triviales (fast-path de cajas,
   caso 8: 1,1 ms vs 5,4 ms).
4. **Capacidades**: unificación de caras del mismo dominio (`UnifySameDomain`),
   manejo nativo de cavidades internas (caso 3b: 2 shells correctos), tangentes
   y coaxiales sin errores non-transversal.
5. **Mallado**: 6× menos triángulos a tolerancia nominal equivalente.

Matiz honesto: Truck supera a OCCT en el fast-path planar de cajas y en tamaño
de dependencia (3,5 MB de fuente frente a 29 MB de binarios compartidos), y sus
fallos son deterministas y contenibles.

## 4. Bloque 2 — Viabilidad de integración

1. **Licencia (bloqueante según las reglas actuales del proyecto)**: OCCT es
   LGPL-2.1 con excepción (o comercial de pago). AGENTS.md prohíbe explícitamente
   enlazar código LGPL y nombra OpenCASCADE por nombre. axialCAD es MIT/Apache-2.0
   y se compromete clean-room con sus usuarios. Enlazar OCCT (incluso dinámico)
   impone obligaciones LGPL (posibilidad de reemplazo del componente, oferta de
   fuente) incompatibles con la política actual. La licencia comercial de Open
   Cascade SAS elimina la obligación LGPL pero introduce coste y dependencia de
   un proveedor.
2. **Seguridad/Rust (bloqueante según reglas actuales)**: `unsafe_code = "forbid"`
   en todos los crates de producción. Cualquier FFI a OCCT requiere `unsafe`.
   La evaluación muestra que el wrapper mínimo es pequeño y aislatable en un
   crate propio, pero eximirlo rompería una regla «never-crash» no negociable.
3. **WASM (bloqueante según reglas actuales)**: el proyecto garantiza
   `cargo xtask wasm`. OCCT es C++ sin ruta Rust→WASM. Existen ports WASM
   maduros vía Emscripten — **taucad/opencascade.js** (OCCT 8, builds
   single/multi-thread, ESM + TypeScript) y **andymai/occt-wasm** (OCCT 8.0.1,
   ~4 MB brotli, API TypeScript limpia, Web Workers) — pero integran OCCT como
   **sidecar JS/WASM**, no como crate Rust: romperían la arquitectura
   «Rust only, nada de JS/TS escrito a mano» y el build wasm actual. WASM no es
   «imposible», es «posible solo con una arquitectura web diferente y una
   excepción a la regla Rust-only».
4. **Persistencia y recetas (favorable)**: los sólidos se persisten en DXF/DWG
   como **recetas JSON paramétricas** (FeatureOp: Box/Cylinder/Sphere/Extrusion/
   Boolean) en xdata CADCRAFT — formato agnóstico al kernel. Los snapshots B-rep
   evaluados llevan guarda `kernel_revision` y se invalidan al cambiar de kernel,
   pero se re-derivan de las recetas. Una migración **no perdería documentos
   existentes**: re-evaluar recetas con el nuevo kernel reconstruye los sólidos.
5. **Undo/Redo, historial y MCP (favorable)**: el Undo/Redo es copy-on-write a
   nivel de documento (store de entidades), agnóstico al kernel; el historial
   registra comandos y detalles geométricos derivados; MCP llega por los comandos
   `solid.*` del engine. El acoplamiento real con el kernel está confinado a
   **`crates/brep`** (solo `engine` —13 sitios— e `io` —1— lo usan directamente;
   ui-egui/mcp/doc/render no). La interfaz a migrar es la de `BrepSolid`
   (~20 métodos: constructores, booleanas, transformaciones, volumen/área,
   triangulate, bounding_box, to_face3d_mesh) más `EvaluateRecipe` y el
   fast-path `coplanar_through_bore` (que OCCT haría innecesario).
6. **Empaquetado Linux/AppImage (desfavorable)**: añadiría ~29 MB de
   bibliotecas compartidas + dependencias transitivas (freetype, fontconfig,
   libGL, tcl/tk, vtk en el paquete completo) al tar.gz/AppImage, con
   obligaciones de redistribución LGPL de esos .so. Truck no añade nada
   (enlazado estático).
7. **Mantenimiento (desfavorable)**: introduciría una toolchain C++ (wrapper
   propio que mantener ante cada versión de OCCT), bindings Rust inmaduros
   (opencascade-sys 0.3, occt-rs «early development» — la interfaz mínima se
   tuvo que construir desde cero en esta evaluación) y un kernel de millones de
   líneas que el proyecto no podría auditar ni parchar (hoy axialCAD parcha
   vendor/truck directamente, como hizo en BUG-006).

## 5. Si se quisiera migrar: qué restricciones habría que modificar

| Restricción actual | Cambio necesario | Consecuencia |
|---|---|---|
| Clean-room: prohibido enlazar LGPL (OCCT nombrado) | Aceptar obligaciones LGPL 2.1 (enlazado dinámico + oferta de fuente + reemplazabilidad) o comprar licencia comercial | Cambia la promesa de licenciamiento MIT/Apache puro del proyecto; coste comercial o carga de cumplimiento |
| `unsafe_code = "forbid"` | Eximir un crate FFI dedicado (wrapper C aislado) | Primera grieta en la regla «never crash»; exige disciplina de FFI y tests de frontera |
| «Never break wasm» + Rust-only | Aceptar sidecar JS/WASM (opencascade.js/occt-wasm) para el build web, o renunciar al kernel OCCT en web | Arquitectura web de dos kernels o pérdida de paridad web |
| Rust puro | Toolchain C++ permanente en build y CI | Complejidad de build, CI y distribución |

## 6. Coste estimado de migración (si algún día se aprobara)

- Crate FFI + wrapper C++ hasta paridad funcional con `BrepSolid` (transformaciones,
  extrusión de perfiles arbitrarios, mallado controlable, STEP, healing): **3–6 meses-persona**.
- Re-validación de toda la batería geométrica (3666 tests, muchos sensibles a
  tolerancias) + oráculos nuevos: **1–2 meses-persona**.
- Build/packaging/wasm/CI: **2–4 semanas**.
- **Total: ~6–12 meses-persona**, más mantenimiento permanente de la frontera C++.
- Alternativa comparison: corregir los defectos concretos de Truck identificados
  aquí (5 operaciones fallidas, todas reproducibles y acotadas en código
  vendorizado que el proyecto ya parcha — BUG-006 resolvió 3 causas raíz en ~1 día):
  **estimación 2–6 semanas-persona**.

## 7. Recomendación concluyente

**Conservar Truck como kernel de producción; no migrar a OCCT ahora.**

Fundamento: la superioridad técnica de OCCT es real y medida (bloque 1), pero la
migración es inviable bajo las restricciones que el propietario ha confirmado
que siguen vigentes (licencia LGPL frente a clean-room MIT/Apache, prohibición de
unsafe, garantía WASM, Rust puro) y costaría 6–12 meses-persona más una
dependencia C++ permanente. La brecha técnica no justifica romper esas reglas.

Acción recomendada en su lugar (cierra la mayor parte de la brecha sin cambios de
reglas): **corregir en vendor/truck los cinco defectos medidos** — (1) panic en
sustracción de cilindro contenido, (2) panic en unión dentro de secuencias
repetidas, (3) non-transversal en taladros cruzados, (4) fallo en fuse de
cilindros coaxiales, (5) non-transversal en corte tangente — más el error
sistemático de volumen en booleanas curvas (casos 1/2/6). Son defectos acotados,
reproducibles con los oráculos de este informe y en código que el proyecto ya
mantiene con parches propios. Si tras esos arreglos la brecha de rendimiento
(22–400×) siguiera siendo inaceptable, la evaluación queda como línea base
documentada para reabrir la decisión de OCCT con las restricciones relajadas.

## 8. Limitaciones de esta evaluación

- Batería acotada a primitivas box/cylinder y booleanas (la superficie real de
  `BrepSolid` incluye esfera, extrusión de perfiles, transformaciones, STEP);
  no se midió importación/exportación STEP ni healing avanzado.
- Un solo equipo, una sola versión de cada kernel, tolerancias por defecto de
  cada uno (no idénticas entre kernels: 0.05 Truck vs 1e-7 OCCT — se documentan
  para interpretación justa).
- Caso 6 sin oráculo analítico cerrado (comparación cruzada entre kernels).
- Memoria medida como pico RSS de proceso completo (incluye runtime y libs
  cargadas), no asignación del kernel aislada.
