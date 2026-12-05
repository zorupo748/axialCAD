# Consolidación de axialCAD

Rama de integración `integration/consolidation`. Base de referencia `dee7a464348ae046e14d013f0eaf386f8716c251`. La verificación final superó las siete etapas de `cargo xtask ci`, con 3233 pruebas ejecutadas y nueve omitidas. La matriz final cubre 57 casos, con 35 resultados válidos, un defecto conocido, dos funciones no disponibles y 19 rechazos esperados.

## Integración y responsables

| Aporte | Responsable | Integración |
| --- | --- | --- |
| Auditoría de ramas, cualificación del kernel y revisión de K18 | Copilot CLI mediante Orca | Se conservó la matriz y se actualizaron sus oráculos con resultados de la rama integrada. |
| Transformaciones y geometría | Codex | `feat/solid-mirror` integró también sus ancestros `feat/solid-rotate` y `feat/solid-scale` en `18d9131`. Se conservó la esfera B-Rep de main y se verificó K49. |
| Métricas | Copilot CLI, revisión de Codex | `417e91b` integra las métricas analíticas y la procedencia. |
| Gráficos | OpenCode mediante Orca, revisión de Codex | `5a4c930` integra tres estilos, la etiqueta y sus capturas. |
| STL, benchmarks y regresión local | Copilot CLI mediante Orca, revisión de Codex | `e577999` restaura el arnés de `feat/b1-perf-baseline` y añade los fixtures de impresión. |
| Historial paramétrico y ejecución asíncrona | Codex, auditoría y prueba de escritorio de Copilot CLI | Diseño de edición de receta y adaptación del trabajador para comandos de escritorio de dos operandos. |

`integration/all-in-one` ya formaba parte de la base. El trabajo de `feat/solid-sphere-brep`, `feat/b4-async-brep`, `feat/kernel-qualification` y `feat/b1-perf-baseline` se revisó por separado. Se incorporaron el arnés de cualificación, el benchmark y el alcance de ejecución asíncrona descrito abajo.

## Geometría

La auditoría de Copilot en Orca comprobó que `integration/all-in-one` ya es ancestro de la base. Rotación, escala, simetría, esfera B-Rep y operaciones asíncronas forman una cadena de ramas sobre una base anterior. La integración debe conservar las correcciones posteriores del motor y del MCP nativo.

La matriz original de 56 casos se ejecutó sobre la base con `cargo test -j 2 -p cadcraft-brep --test kernel_qualification -- --nocapture`. K17 y K49 discreparon de los oráculos históricos. En la base, la intersección contenida devuelve el cuerpo interior y la receta de esfera sí evalúa el B-Rep. K18 reprodujo el rechazo de la sustracción con las tapas del cilindro coplanares con la caja. La evaluación de recetas puede construir un perfil perforado y barrerlo cuando el cilindro axial cubre todo el espesor, una tapa coincide exactamente y existe separación lateral suficiente. El caso de corte ciego coplanar se conserva en la matriz como K57. La especialización utiliza las dimensiones originales y deja los demás casos a la ruta general. K56 reprodujo el pánico de Truck al reutilizar el resultado vacío de una intersección.

La prueba enfocada de identidades de la unión, intersección y diferencia con operandos vacíos pasó en el árbol de integración. La misma compilación superó las 31 pruebas unitarias de B-Rep. La matriz del árbol integrado pasó con 34 casos válidos, 1 defecto conocido, 2 no disponibles y 19 rechazos esperados. La integración geométrica quedó en `18d9131`, con las siete etapas de CI aprobadas y 3208 pruebas ejecutadas.

## Ejecución asíncrona de escritorio

La auditoría de la rama histórica `feat/b4-async-brep` detectó conflictos con las correcciones posteriores y eliminaciones de funciones del MCP nativo. La integración usa el trabajador actual del servidor de control en lugar de sustituirlo.

La confirmación de escritorio de `UNION`, `SUBTRACT` e `INTERSECT` para un par de sólidos prepara la receta y comparte el único trabajador nativo con el canal de control. El resultado se aplica en el hilo del documento mediante la transacción existente. Escape descarta el resultado de escritorio y el puesto de trabajo permanece ocupado hasta que termina el cálculo de Truck. Una revisión de dibujo obsoleta o un comando interactivo que haya empezado durante el cálculo impide la publicación del resultado. Los estados de respuesta del servidor conservan su semántica.

Este alcance cubre las confirmaciones interactivas con Enter y clic derecho. La selección previa que finaliza al iniciar el comando, las operaciones con más operandos, las transformaciones y la exportación STL quedan fuera de este paso. Los scripts, LISP, el motor headless y WASM mantienen sus rutas sincrónicas.

Copilot verificó el cambio en una compilación *release* de `5a4c930` con el diff asíncrono aplicado, bajo Xvfb y llvmpipe. Con dos operandos, Escape llegó 38,854 ms después del Enter final y el dibujo conservó dos sólidos 37,96 s después. La ejecución sin cancelar tardó 18,083 s, dejó un sólido de 11 607,902380 mm³ y Undo/Redo restauró los recuentos 2/1. Las 60 consultas de control concurrentes tuvieron un p95 de 20,586 ms y cero timeouts. Se usaron eventos X11 sintéticos y una configuración aislada. Una invocación exploratoria con `--help` abrió el programa con el perfil predeterminado. El agente retiró el log, la configuración transitoria de túnel y el token generados por esa invocación. La prueba registrada se ejecutó después con rutas XDG separadas.

## Métricas

Copilot integró métricas analíticas de cajas, cilindros y esferas y sus cadenas de traslación, rotación, escala uniforme y simetría. Una caja de 40 × 30 × 5 mm devuelve 6000 mm³ y 3100 mm². Las pruebas verifican la invariancia bajo transformaciones rígidas, el escalado cuadrático del área y cúbico del volumen, y los límites analíticos del resultado.

`query.metrics` incluye `volumeMethod` y `surfaceAreaMethod`. Los valores `analytical` identifican métricas analíticas y `mesh` identifica cálculos derivados de la teselación. Los resultados booleanos reutilizan el trabajador y la caché existentes. Se conservan `surfaceArea` y `surface_area` como alias.

## Estilos visuales

OpenCode comprobó `Shaded`, `Shaded with Edges` y `Shades of Gray` en la rama de trabajo del visor. Pasaron 55 pruebas de renderizado, una prueba de alias y las comprobaciones de compilación del motor y la interfaz. Se capturaron cinco estilos en planta y dos orientaciones isométricas sobre la placa perforada, con wgpu GL y Mesa llvmpipe bajo Xvfb. La instancia aislada devolvió un único sólido de 11 607,902398 mm³. La revisión de la imagen con aristas muestra el agujero pasante, la oclusión de sus paredes y los contornos sin diagonales de triangulación visibles. Perspectiva, selección y paridad GPU/CPU quedan pendientes.

La etiqueta del visor ahora se deriva de la vista y del estilo activo. `Hidden` requiere verificar la oclusión con el fondo real del visor.

[Shaded](images/consolidation-shaded.png) · [Shaded with Edges](images/consolidation-shaded-edges.png) · [Shades of Gray](images/consolidation-gray.png)


## Rendimiento de referencia

Se midió un binario `cadcraft-cli` compilado con `cargo build --release -p cadcraft-cli`, con dos calentamientos y siete repeticiones. El p95 se calculó por rango más próximo. Los datos de la tabla proceden del arnés público ejecutado con el binario de referencia, cuyo SHA-256 es `93b12dee61f72657efe9e70712e1e5da040db37464d87fb1481a8a19c87abafc`. En el JSON, el campo de commit identifica el árbol que ejecutó el arnés. Los tiempos de proceso incluyen el arranque en las filas correspondientes.

| Escenario | Mediana antes, ms | Mediana después, ms | p95 antes, ms | p95 después, ms |
| --- | ---: | ---: | ---: | ---: |
| `new_drawing_to_first_stroke` | 4,870 | 3,192 | 6,563 | 3,411 |
| `synthetic_200k_build` | 241,460 | 143,280 | 276,420 | 156,840 |
| `display_list_200k_zoom_extents` | 199,320 | 83,870 | 268,610 | 93,870 |
| `select_200k_first_pick_and_index` | 219,190 | 127,280 | 331,540 | 142,220 |
| `dxf_read_200k` | 2580,670 | 1441,110 | 2889,670 | 1450,980 |
| `solid_extrude_25mm` | 7,011 | 4,331 | 10,019 | 4,974 |
| `solid_cylinder_r15_h40` | 7,184 | 6,241 | 14,193 | 6,640 |
| `solid_extrude_rotate_45deg` | 4,822 | 5,815 | 7,516 | 6,889 |

La tabla compara la base `dee7a46` con `5a4c930` usando el mismo arnés. Los 20 escenarios medidos terminaron correctamente. El SHA-256 del binario de `5a4c930` es `77c5e764de0221d34a62113aec8d753a553f3d210dd9f4fc75431fd6990add33`. Los resultados de la extrusión seguida de rotación variaron entre repeticiones y puntos de control. En `18d9131`, su mediana aumentó 1,44 ms con respecto a la base emparejada. Las ejecuciones fueron secuenciales y la carga del equipo difirió, por lo que las variaciones son indicativas. El benchmark no mide frames GPU, interacción con el puntero o latencia por MCP. Tampoco incluye los cambios posteriores de K18 y la confirmación asíncrona de escritorio.

Para repetir la medición con un binario de versión conocida:

```sh
cargo xtask bench --cli /ruta/a/cadcraft-cli --warmup 2 --reps 7 --out /ruta/a/resultado.json
```

## Regresión de control local QA-001 a QA-006

Copilot ejecutó 50 pruebas nativas sobre `18d9131` y la prueba de carga en una instancia *release* aislada bajo Xvfb y Mesa llvmpipe. Los percentiles corresponden al control TCP autenticado en loopback con renderizado por software.

| Operación | Muestras | p95, ms |
| --- | ---: | ---: |
| Lecturas `view.get` | 1000 | 30,901 |
| Escrituras de puntos | 100 | 31,314 |
| Lectura y escritura alternadas | 100 | 33,601 |
| Ráfaga autenticada con cuatro clientes | 200 | 65,119 |
| Lectura tras abrir una conexión autenticada | 40 | 38,074 |
| Cambios de cámara durante la sustracción | 139 | 24,505 |
| Métricas en caché | 10 | 35,324 |

La prueba terminó sin timeouts ni cierres inesperados. La booleana tardó 8,976 s. También pasaron el oráculo de volumen, la restauración con Undo/Redo, la cancelación en cola y la comprobación de efecto único tras descartar la respuesta de una escritura. Las pruebas nativas cubrieron 13 casos del servidor de control, 17 del gateway MCP, 16 del motor de booleanas y 4 del cliente CLI.

Con una instancia aislada y autenticada en el puerto indicado:

```sh
AXIAL_QA_PORT=17992 cargo test --release -p cadcraft --test control_load -- --ignored --nocapture
```

La prueba de carga no ejercitó el túnel remoto, el puente Python ni el movimiento físico del puntero. Los resultados no constituyen una medida del escritorio con GPU acelerada.

## Impresión 3D

Copilot ejecutó seis fixtures sobre la base. Los seis también pasaron sobre el árbol integrado, incluida una cadena de traslación, rotación, escala y simetría. Los seis superaron las comprobaciones automatizadas de dimensiones, volumen, orientación, degeneración y aristas abiertas o no manifold. La comprobación de autointersecciones queda pendiente. El fixture de operaciones encadenadas verifica dos uniones con una envolvente de 50 × 30 × 10 mm y un volumen de 8000 mm³.

Para repetir la suite y conservar los STL en un directorio de trabajo elegido:

```sh
AXIALCAD_STL_FIXTURE_DIR=/ruta/a/resultados cargo test -p cadcraft-engine --test consolidation_printing_fixtures
```

OrcaSlicer 2.5.3 inspeccionó la caja de calibración de 40 × 30 × 5 mm y reconoció sus 12 triángulos. Los intentos de laminado con el perfil predeterminado y perfiles temporales no produjeron G-code válido. El perfil activo del usuario permaneció intacto.

## Historial paramétrico

El [diseño del historial](parametric-history-design.md) conserva la receta neutral como fuente de verdad y describe validación, invalidación de dependencias, regeneración y publicación atómica en el documento.

## Antes de integrar en main

- Repetir el perfil de carga del control local sobre una compilación del SHA final y verificar los clientes remotos de referencia si están configurados. Usar una segunda instancia con su configuración y sus credenciales aisladas.
- Completar la prueba visual en un escritorio con GPU. La validación pendiente incluye perspectiva, selección y hover, y comparación con el rasterizador CPU. Mantener `Hidden` fuera del catálogo hasta verificar su tratamiento del fondo.
- Validar el laminado con un perfil funcional de OrcaSlicer y comprobar autointersecciones con un verificador independiente. Los resultados STL actuales cubren la topología de los fixtures sintéticos.
- Conservar los errores explícitos del kernel para configuraciones fuera del alcance cualificado. K57 es el caso reproducible de corte ciego coplanar.

## Siguiente fase

Ampliar la ejecución en segundo plano a booleanas de varios operandos, transformaciones frías y exportación STL. Incorporar pruebas de revisión de documento y cancelación que cubran también cambios de documento de ida y vuelta durante un cálculo. En el motor geométrico, ampliar la matriz de casos coplanares y tangenciales con oráculos por familia de sólidos. Después, implementar la edición atómica de un nodo de receta con el contrato del diseño paramétrico.
