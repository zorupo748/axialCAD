# ADR 0002 — Kernel geométrico: migración progresiva de Truck a Open CASCADE (OCCT)

- Estado: **Aceptado** (aprobado por el propietario del proyecto, 2026-12-20).
- Actualización 2026-12-26 (decisión del propietario): **OCCT es el núcleo definitivo
  de la aplicación de escritorio** y el que se usa por defecto. Ver
  [Paso definitivo a OCCT](#paso-definitivo-a-occt-2026-12-26); donde este documento
  dice «durante la migración», manda esa sección.
- Fecha: 2026-12-20.
- Contexto: evaluación comparativa medida en `experimental/occt-evaluation`
  (`docs/occt-evaluation-report.md` en esa rama): OCCT 7.9.3 resultó técnicamente
  superior (10/10 casos válidos a precisión de máquina, 22–400× más rápido en
  booleanas curvas) frente a Truck @ a1b197c (5 operaciones fallidas, incluidos
  2 panic internos del kernel, error sistemática de volumen en curvas).
- Decisión: migración **progresiva** a OCCT 7.9.3 como kernel geométrico, con
  Truck conservado temporalmente como referencia y respaldo.

## Reglas del proyecto modificadas (autorizado por el propietario)

Ver `AGENTS.md` (ramas de integración OCCT): se permite OCCT como dependencia
externa **LGPL-2.1 con excepción** confinada al componente geométrico aislado;
se permite C++ e interoperabilidad **solo dentro de ese componente**; `unsafe`
sigue prohibido en todo crate Rust; WASM sigue siendo un objetivo; el resto de
restricciones (clean-room, assets, atribuciones) sigue intacto.

## Arquitectura elegida: proceso ayudante independiente (IPC), no FFI en-proceso

Se evaluaron las dos opciones con mediciones en este equipo:

| Criterio | FFI en-proceso (cdylib) | Proceso ayudante (IPC JSON-lines) |
|---|---|---|
| Seguridad ante crash del kernel | **Un segfault de OCCT mata la app** y pierde el trabajo sin guardar; `catch_unwind` no captura segfaults | **El crash mata solo al ayudante**; la app detecta EOF, informa del error y puede reintentar/rearrancar; el dibujo (proceso Rust) sobrevive |
| `unsafe` en Rust | Necesario (declares `extern "C"`, punteros) | **Cero `unsafe`** — solo `std::process` y pipes |
| Rendimiento medido | booleanas 2,1–3,7 ms; ops pequeñas ~0,05 ms | booleanas 6,2–7,0 ms (**+2–4 ms/op**); ops pequeñas 0,2–0,8 ms; arranque en frío ~15 ms (una vez por sesión) |
| Cumplimiento LGPL | Enlazado dinámico dentro del binario: separación más débil | **Componente sustituible/reconstruible por el usuario** (binario ayudante intercambiable) — la lectura más limpia de la licencia |
| Mantenibilidad | Frontera C++/Rust dentro del proceso, difícil de depurar | Protocolo JSON-lines legible y logueable, igual que el canal de control y MCP del proyecto; el ayudante se reconstruye solo con `build.sh` |
| WASM | Imposible (C++ nativo en el proceso) | El ayudante es nativo-only; el build web **mantiene Truck** hasta decidir la historia WASM (opencascade.js existe como sidecar JS, pendiente de decisión) |

**Decisión: proceso ayudante independiente.** La regla «never crash» (un crash
pierde el trabajo del usuario) **predomina sobre** el coste de +2–4 ms por
booleana, despreciable frente a la mejora de 22–400× sobre Truck y frente a
operaciones interactivas. Además es la única opción que mantiene **cero
`unsafe` en Rust** y la separación de componente que exige la LGPL.

## Interfaz independiente del backend

Todo acceso al kernel pasa por el trait `KernelBackend` (`crates/brep`):

- `TruckBackend` — envuelve `BrepSolid` existente (referencia y respaldo).
- `OcctProcessBackend` — cliente IPC del ayudante `geom/occt-helper/`
  (protocolo: `geom/occt-helper/PROTOCOL.md`).

Selección de backend: variable de entorno `AXIALCAD_KERNEL=truck|occt`
(defecto `truck` durante la migración). **Prohibido el fallback silencioso**:
si una operación OCCT falla, se devuelve el error y se registra; nunca se
sustituye por Truck sin informe visible.

## Fases

- **Fase 1** (esta ADR la inicia): primitivas, unión/sustracción/intersección,
  extrusión, transformaciones, volumen/área/límites, teselación, STL — a través
  de `KernelBackend`, con las 10 baterías de la evaluación como tests de paridad
  en ambos backends.
- **Fase 2**: integración completa con historial y Undo/Redo, persistencia
  DXF/DWG (recetas JSON ya agnósticas; snapshots B-rep por backend con guarda
  de revisión), reconstrucción de sólidos existentes desde recetas, MCP,
  compatibilidad web/WASM.

## Paso definitivo a OCCT (2026-12-26)

- **Escritorio: OCCT**, sin variables de entorno. **Web (WASM): Truck**, porque el
  ayudante es un proceso nativo.
- `AXIALCAD_KERNEL=truck` queda como opción explícita para diagnosticar y comparar.
  Nunca se activa sola: si el ayudante falta o falla, la operación 3D devuelve un error
  que lo dice, el dibujo queda intacto y la siguiente operación lo intenta de nuevo.
- El ayudante se busca en `AXIALCAD_OCCT_HELPER`, junto al ejecutable
  (`../libexec/axialcad/occt/`), en el árbol de desarrollo y en `PATH`. Los paquetes de
  Linux lo incluyen con sus bibliotecas y licencias.
- El límite es por petición al ayudante, no por comando (un comando son muchas): 120 s, o
  900 s en el ayudante propio de un cálculo en segundo plano, que se puede cancelar
  (`AXIALCAD_OCCT_TIMEOUT` fija ambos). Al superarlo se mata al ayudante y se devuelve un
  error, en vez de congelar la aplicación. Enviar la petición también cuenta.
- Un resultado que OCCT marca como inválido o sin volumen se rechaza, no se guarda.
- `cargo xtask test` compila el ayudante si hace falta. Sin OCCT instalado prueba con
  Truck y lo avisa; en GitHub (`AXIALCAD_REQUIRE_OCCT=1`) es un fallo.
- Pendiente: paquetes de Windows y macOS con OCCT.

## Licencias y distribución

- Código axialCAD: MIT/Apache-2.0 (sin cambios).
- OCCT 7.9.3: LGPL-2.1 con excepción — `geom/occt-helper/LICENSE-OCCT.txt`,
  fila en `ATTRIBUTION.md`, mención en la ventana Acerca de y en `README.md`.
- Acceso a las fuentes correspondientes a la versión distribuida: puntero a
  https://dev.opencascade.org/ (release 7.9.3) en `geom/occt-helper/README.md`.
- Parches propios a OCCT, si los hubiera: bajo LGPL. Preferencia: no modificar
  OCCT internamente (el ayudante envuelve la API pública).
- Distribución: el ayudante se entrega como binario separado junto a sus
  bibliotecas OCCT compartidas; el usuario puede sustituirlo/reconstruirlo.

## Consecuencias

- Nueva dependencia de build: OCCT 7.9.3 (headers + libs) para compilar el
  ayudante; el resto del workspace Rust compila sin ella.
- `cargo xtask ci` debe seguir pasando sin OCCT instalado (las pruebas
  corren entonces con Truck, con un aviso visible).
- El binario del ayudante no se commitea; se compila con `geom/occt-helper/build.sh`.
