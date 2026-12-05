# Consolidación de axialCAD

Rama de integración `integration/consolidation`. Base de referencia `dee7a464348ae046e14d013f0eaf386f8716c251`. Informe en curso.

## Geometría

La auditoría de Copilot en Orca comprobó que `integration/all-in-one` ya es ancestro de la base. Rotación, escala, simetría, esfera B-Rep y operaciones asíncronas forman una cadena de ramas sobre una base anterior. La integración debe conservar las correcciones posteriores del motor y del MCP nativo.

La matriz original de 56 casos se ejecutó sobre la base con `cargo test -j 2 -p cadcraft-brep --test kernel_qualification -- --nocapture`. K17 y K49 discreparon de los oráculos históricos. En la base, la intersección contenida devuelve el cuerpo interior y la receta de esfera sí evalúa el B-Rep. K18 reprodujo el rechazo de la sustracción con los extremos del cilindro coplanares con las tapas de la caja. K56 reprodujo el pánico de Truck al reutilizar el resultado vacío de una intersección.

La prueba enfocada de identidades de la unión, intersección y diferencia con operandos vacíos pasó en el árbol de integración. La misma compilación superó las 31 pruebas unitarias de B-Rep. La matriz del árbol integrado pasó con 34 casos válidos, 1 defecto conocido, 2 no disponibles y 19 rechazos esperados. La integración geométrica quedó en `18d9131`, con las siete etapas de CI aprobadas y 3208 pruebas ejecutadas.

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
| --- | ---: | ---: | ---: | ---: | ---: |
| `new_drawing_to_first_stroke` | 4,870 | 2,973 | 6,563 | 3,220 |
| `synthetic_200k_build` | 241,460 | 131,000 | 276,420 | 142,980 |
| `display_list_200k_zoom_extents` | 199,320 | 83,730 | 268,610 | 91,970 |
| `select_200k_first_pick_and_index` | 219,190 | 125,930 | 331,540 | 127,600 |
| `dxf_read_200k` | 2580,670 | 1408,460 | 2889,670 | 1441,780 |
| `solid_extrude_25mm` | 7,011 | 5,044 | 10,019 | 6,089 |
| `solid_cylinder_r15_h40` | 7,184 | 6,752 | 14,193 | 7,265 |
| `solid_extrude_rotate_45deg` | 4,822 | 6,262 | 7,516 | 6,877 |

La tabla compara la base `dee7a46` con el punto de control geométrico `18d9131`. Los 20 escenarios medidos terminaron correctamente. La extrusión seguida de rotación aumentó 1,44 ms en la mediana (+29,9 %). Las ejecuciones fueron consecutivas y la carga del equipo difirió, por lo que las variaciones son indicativas. El benchmark no mide frames GPU, interacción con el puntero o latencia por MCP. La comparación final tras incorporar los demás bloques queda pendiente.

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
