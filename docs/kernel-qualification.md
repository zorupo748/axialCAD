# Cualificación del kernel de sólidos

Base **a88327d2150f28e5994076e5ece6662895f4a51d**. Se evaluó el árbol vendorizado de truck que selecciona el parche del workspace. La dependencia y los snapshots declaran la revisión `78d699b0792b39e27c2bf073b682986701644e91`. Los resultados corresponden al árbol de axialCAD de esta base. [Plan maestro, Bloque B punto 8](https://github.com/zorupo748/axialCAD/issues/12)

La matriz de **56 casos** registró **30 (a)** operaciones soportadas que cumplen todos los invariantes, **3 (b)** operaciones soportadas con defecto reproducido, **4 (c)** capacidades ausentes y **19 (d)** entradas inválidas rechazadas con el error esperado.

| Medida | Cálculo | Resultado | Umbral |
| --- | --- | --- | --- |
| Alcance implementado | (a + d) / (a + b + d) = 49 / 52 | **94,23 %** | ≥95 %, incumplido |
| Matriz total | (a + d) / (a + b + c + d) = 49 / 56 | **87,50 %** | ≥95 %, incumplido |

El umbral no autoriza aceptar defectos críticos. La intersección contenida y la composición con un sólido vacío producen pánicos internos capturados. Una diferencia pasante exacta tampoco genera la geometría solicitada. La recomendación es conservar truck de forma provisional detrás de la fachada y posponer su aprobación como kernel de producción para booleanas generales.

## Contrato de la base

| Fuente | Comportamiento constatado en el código |
| --- | --- |
| [solid.rs](../crates/brep/src/solid.rs) | Caja por barridos lineales, cilindro por cuatro segmentos de barrido circular y un barrido axial, extrusión lineal de un polígono simple de un solo contorno. El vector del cilindro se normaliza. Para extrusión, se comprueban finitud, planitud, área, simplicidad y componente fuera del plano. La lista se cierra del último vértice al primero. La única transformación expuesta del cuerpo es la traslación rígida. |
| [solid.rs](../crates/brep/src/solid.rs), [error.rs](../crates/brep/src/error.rs) | Unión llama a `truck_shapeops::or`, intersección a `and` y la diferencia a `and` con herramienta invertida. `None` se traduce a `NonTransversalIntersection`, categoría de error que agrupa coincidencias, tangencias y otros fallos sin diagnóstico independiente de la causa. Hay guardas de pánico alrededor de la construcción, booleanas, traslación, teselación y generación de STEP. La interpretación de snapshots usa Serde y errores de parseo. |
| [bounds.rs](../crates/brep/src/bounds.rs), [solid.rs](../crates/brep/src/solid.rs) | La caja viene de teselar a 0,1. Un fallo devuelve el centinela `Bounds3::EMPTY`. El volumen es el valor absoluto de la integral triangular orientada, con teselación a 0,02 y reintentos a 0,1 y 0,25. La finitud y exactitud geométrica de estas métricas se verifican en la matriz. |
| [mesh.rs](../crates/brep/src/mesh.rs) | Malla por posiciones, índices y normales de cara. Las comprobaciones de STL incluyen finitud, valencias de arista, degeneración y orientación, volumen positivo y rango de f32. El diagnóstico usa cuantización espacial. La comprobación de autointersecciones queda fuera de su contrato. El exportador directo del sólido llama al escritor binario después de triangular. El comando de motor usa su propio flujo de validación. |
| [snapshot.rs](../crates/brep/src/snapshot.rs), [recipe.rs](../crates/brep/src/recipe.rs) | Snapshot con formato 1, revisión exacta y payload JSON específico de truck. La evaluación secuencial de la receta conserva los resultados por ID, resuelve antecedentes y devuelve el último nodo. `oversized` es un dato de la receta. El evaluador delega la diferencia con opciones por defecto y el usuario debe proporcionar la geometría extendida para el caso pasante. |
| [solid3d.rs](../crates/doc/src/solid3d.rs), [entity.rs](../crates/doc/src/entity.rs) | La entidad persistida lleva versión, receta, bbox, estado y caras 3DFACE. Una traslación actualiza receta y cachés. El brazo `Solid3d` de la transformación genérica 2D usa únicamente el desplazamiento del origen. Una rotación sobre el origen produce desplazamiento nulo. Esa ruta queda fuera de la batería de ejecución de esta fase. |
| [Comandos del motor](../crates/engine/src/cmd/solids.rs) | Hay comandos para caja, cilindro, esfera, extrusión cerrada, traslación, métricas, booleanas y STL. La esfera del motor usa una malla. La extracción de perfiles rechaza polilíneas 2D y 3D abiertas. `solid.translate` actualiza la receta y la evalúa para renovar las caras. Si la evaluación falla, registra el estado `Failed` en la entidad. `query.metrics` evalúa de nuevo la receta. Las booleanas remapean IDs al combinar recetas y rechazan resultados vacíos antes de añadir la entidad. La exportación STEP de la matriz se invoca desde la fachada B-Rep. |
| [DESIGN.md](../crates/brep/DESIGN.md), [tests.rs](../crates/brep/src/tests.rs) | El diseño describe la arquitectura prevista y la degradación segura del documento, incluido un snapshot opcional dentro de la entidad. Ese campo falta en el registro actual. La batería previa cubre, entre otros, corte pasante con sobrepaso, rechazo coplanar, traslación del corte, STL y ausencia de IDs duplicados en STEP. Esta cualificación añade oráculos analíticos y de topología. |

## Criterios de medida

**G** aplica al sólido no vacío. Comprueba número de cáscaras, finitud de bbox y volumen, límites mínimo y máximo en los seis extremos, y volumen contra el oráculo. **M** aplica a la malla. Comprueba índices, finitud, normales unitarias coherentes con el producto vectorial, recuento acotado y consistente, extremos de caja, área, volumen firmado positivo, cero aristas abiertas o no manifold, cero caras degeneradas y orientación consistente. La unión de vértices para topología usa una rejilla de 10⁻⁵ unidades, por debajo de los espesores y discrepancias medidos.

Para geometría plana se admite 10⁻⁷ unidades en cada extremo de caja y 10⁻⁸ relativos en las integrales. Los cuatro cilindros usan radio 10. En la caja de un cilindro se admite el presupuesto cordal `t` de la teselación que la genera. Los extremos de caja del bloque taladrado conservan el presupuesto de cara plana. Las integrales curvas tienen una cota cordal de volumen `Vc·[1 − (1 − t/r)²]` para el cilindro inscrito, donde `Vc` es el volumen del cilindro macizo o de la porción extraída. El presupuesto de área curva es `2t/r` por el área circular y lateral implicada. El volumen del bloque completo aporta solo el margen numérico de 10⁻⁸ relativo. La malla ordinaria se evalúa con `t = 0,02`; la comparación de refinamiento usa `0,01` y `0,5`. El vacío se comprueba por cero cáscaras, malla vacía, volumen cero y el centinela de caja documentado con infinitos.

Las medidas de área y volumen usan como referencia fórmulas analíticas. En los cilindros oblicuos, el radio proyectado sobre la coordenada `i` es `r·sqrt(1 − uᵢ²)`, con `u` el eje unitario. En los prismas, el volumen es el área del perfil por la componente normal del barrido. Las dos cajas de la intersección parcial tienen dimensiones 10 × 9 × 8 y orígenes (0,0,0) y (6,5,4). El stock de los cortes mide 100 × 100 × 50, con broca de radio 10 centrada en (50,50) en XY. Todas las magnitudes están en unidades de modelo, interpretadas como mm en los ejemplos.

## Matriz

| ID | Cat. | Operación | Comprobaciones | Oráculo matemático | Contrato del código | Observado | Modo |
| --- | --- | --- | --- | --- | --- | --- | --- |
| K01 | (a) | Caja desplazada | G+M | V = 480 y A = 392. Caja (−3,2,4) a (9,10,9) | Origen más dimensiones positivas | Cumple | Ejecutable |
| K02 | (a) | Cubo de 0,1 | G+M | V = 0,001 y A = 0,06. Caja de lado 0,1 | Barrido lineal | Cumple | Ejecutable |
| K03 | (a) | Caja de 1000 × 500 × 250 | G+M | V = 125 000 000 y A = 1 750 000. Caja (−100,50,20) a (900,550,270) | Barrido lineal | Cumple | Ejecutable |
| K04 | (a) | Placa de 0,025 | G+M | V = 2 y A = 160,9. Caja (0,0,0) a (10,8,0,025) | Dimensiones positivas. Malla a tolerancia absoluta | Cumple | Ejecutable |
| K05 | (a) | Cilindro con eje X no unitario | G+M | Base (3,−2,5), V = 1700π y A = 540π. Caja por radio proyectado | Barrido circular y eje unitario | Cumple | Ejecutable |
| K06 | (a) | Cilindro con eje −Y | G+M | Base (3,−2,5), V = 1700π y A = 540π. Caja por radio proyectado | Barrido circular y eje unitario | Cumple | Ejecutable |
| K07 | (a) | Cilindro con eje Z | G+M | Base (3,−2,5), V = 1700π y A = 540π. Caja por radio proyectado | Barrido circular y eje unitario | Cumple | Ejecutable |
| K08 | (a) | Cilindro con eje oblicuo (1,2,2) | G+M | Base (3,−2,5), V = 1700π y A = 540π. Caja por radio proyectado | Barrido circular y eje unitario | Cumple | Ejecutable |
| K09 | (a) | Extrusión rectangular | G+M | V = 480 y A = 392. Caja (0,0,0) a (12,8,5) | Cierre implícito y barrido | Cumple | Ejecutable |
| K10 | (a) | Extrusión trapezoidal | G+M | V = 78 y A = 118. Caja (0,0,0) a (8,4,3) | Contorno poligonal simple | Cumple | Ejecutable |
| K11 | (a) | Extrusión cóncava en L | G+M | V = 112 y A = 168. Caja (0,0,0) a (8,6,4) | Contorno simple cóncavo | Cumple | Ejecutable |
| K12 | (a) | Extrusión oblicua descendente | G+M | V = 480 y A = 192 + 24√41 + 16√34. Caja (0,−4,−5) a (15,8,0) | Reordena el perfil según el producto normal | Cumple | Ejecutable |
| K13 | (a) | Unión con solape transversal | G+M | V = 2·720 − 4³ = 1376 y A = 872. Caja (0,0,0) a (16,14,12) | OR transversal con tol. 0,05 | Cumple | Ejecutable |
| K14 | (a) | Diferencia pasante con sobrepaso | G+M | V = 500 000 − 5000π y A = 40 000 + 800π. Caja del stock | AND con herramienta invertida. Broca Z −5 a 55 | Cumple | Ejecutable |
| K15 | (a) | Diferencia ciega | G+M | V = 500 000 − 2000π y A = 40 000 + 400π. Caja del stock | Herramienta invertida. Broca Z 30 a 55 | Cumple | Ejecutable |
| K16 | (a) | Intersección parcial | G+M | Caja (6,5,4) a (10,9,8), V = 64 y A = 96 | AND transversal con tol. 0,05 | Cumple | Ejecutable |
| K17 | (b) | Intersección estrictamente contenida | Resultado tipado | Caja (2,2,2) a (5,6,7), V = 60 y A = 94 | AND con tol. 0,05 y captura de pánico | KernelPanic en la construcción del sólido | Ejecutable |
| K18 | (b) | Sustracción pasante exacta coplanar | Resultado tipado | Misma geometría que K14 con broca Z 0 a 50 | La fachada documenta el rechazo coplanar y el sobrepaso | NonTransversalIntersection | Ejecutable |
| K19 | (a) | Intersección con contacto puntual | Cáscaras, caja, malla y V | Contacto en (10,9,8). Volumen regularizado cero | El B-Rep puede representar el sólido vacío | Vacío exacto | Ejecutable |
| K20 | (a) | Intersección disjunta | Cáscaras, caja, malla y V | Sin intersección. Volumen cero | El B-Rep puede representar el sólido vacío | Vacío exacto | Ejecutable |
| K21 | (a) | Traslación de un bloque | G+M | Caja (25,−15,10) a (35,−6,18). V = 720 y A = 484 | Traslación rígida sin reconstrucción topológica | Cumple | Ejecutable |
| K22 | (a) | Traslaciones encadenadas sobre un corte | G+M | Caja de K14 movida (18,−11,15). V y A de K14 | Traslación rígida de curvas de intersección | Cumple | Ejecutable |
| K23 | (a) | Diferencia después de trasladar ambos operandos | G+M | Caja de K14 movida (25,−15,10). V y A de K14 | Traslación seguida de AND con herramienta invertida | Cumple | Ejecutable |
| K24 | (a) | Intersección de láminas con solape fino | G+M | Caja (1,1,0,08) a (2,2,0,1). V = 0,02 y A = 2,08 | AND con tol. 0,05 pese a espesor 0,02 | Cumple | Ejecutable |
| K25 | (a) | Receta de cinco pasos | G+M y resolución secuencial de IDs | Stock, traslación, broca, corte, traslación inversa. Resultado de K14 | Resultado del último nodo con referencias previas | Cumple | Ejecutable |
| K26 | (a) | Snapshot de un cuerpo taladrado | Versión, revisión, payload, G+M tras recarga | Geometría de K14 | V1 con revisión de kernel exacta | Cumple | Ejecutable |
| K27 | (a) | Refinamiento de cilindro | G+M, más caras y menor error al refinar | V = 1700π. La malla a 0,01 mejora sobre 0,5 | Tolerancia cordal positiva desde 0,01 | Cumple | Ejecutable |
| K28 | (a) | 3DFACE y abertura del agujero | G+M, conteo de caras, esquinas y dos coronas | Geometría de K14. Ambas bocas contienen el eje en su vacío | Conversión de triángulos con cuarta esquina repetida | Cumple | Ejecutable |
| K29 | (a) | STL binario | G+M tras decodificar, cabecera, N y atributos | 12 triángulos y 684 bytes. V = 500 000 y A = 40 000 | Escritor binario, 80 + 4 + 50·N bytes | Cumple | Ejecutable |
| K30 | (a) | STEP de un taladro | G+M del sólido origen, parser y tabla de referencias | Un B-Rep manifold serializado con IDs únicos y referencias resueltas | Exportación ISO 10303-21 de sólido comprimido | Cumple | Ejecutable |
| K31 | (d) | Caja con dimensión cero | Error tipado | Espesor nulo | Exige dimensiones positivas | InvalidGeometry, dimensión 0 | Ejecutable |
| K32 | (d) | Caja con dimensión negativa | Error tipado | Dimensión −1 | Exige dimensiones positivas | InvalidGeometry, dimensión −1 | Ejecutable |
| K33 | (d) | Caja con origen NaN | Error tipado | Coordenada indefinida | Exige finitud | InvalidGeometry, origen y tamaño | Ejecutable |
| K34 | (d) | Cilindro con altura infinita | Error tipado | Altura no finita | Exige finitud | InvalidGeometry, parámetros | Ejecutable |
| K35 | (d) | Cilindro con radio cero | Error tipado | Área de base cero | Exige radio positivo | InvalidGeometry, radio | Ejecutable |
| K36 | (d) | Cilindro con altura negativa | Error tipado | Altura −2 | Exige altura positiva | InvalidGeometry, altura | Ejecutable |
| K37 | (d) | Cilindro con eje cero | Error tipado | Eje sin dirección | Exige norma positiva | InvalidGeometry, eje | Ejecutable |
| K38 | (d) | Extrusión con dos vértices | Error tipado | Imposible delimitar un área | Exige al menos tres vértices | InvalidGeometry, cardinalidad | Ejecutable |
| K39 | (d) | Extrusión de tres puntos colineales | Error tipado | Área y normal nulas | Comprueba el normal de Newell | InvalidGeometry, perfil degenerado | Ejecutable |
| K40 | (d) | Extrusión con dirección cero | Error tipado | Volumen nulo | Exige dirección finita y no nula | InvalidGeometry, dirección | Ejecutable |
| K41 | (d) | Extrusión con dirección coplanar | Error tipado | Volumen nulo con dirección X | Exige componente normal | InvalidGeometry, dirección coplanar | Ejecutable |
| K42 | (d) | Receta vacía | Error tipado | No hay nodo de salida | Exige un resultado final | InvalidGeometry, receta vacía | Ejecutable |
| K43 | (d) | Booleano con target_id inexistente | Error tipado | Falta nodo 9 como destino | Resuelve antecedentes ya calculados | InvalidGeometry, target 9 | Ejecutable |
| K44 | (d) | Booleano con tool_id inexistente | Error tipado | Falta nodo 9 como herramienta | Resuelve antecedentes ya calculados | InvalidGeometry, tool 9 | Ejecutable |
| K45 | (d) | Teselación a tolerancia cero | Error tipado | Tolerancia inválida | Exige valor positivo | InvalidGeometry, tolerancia 0 | Ejecutable |
| K46 | (d) | Teselación a tolerancia NaN | Error tipado | Tolerancia inválida | Exige valor finito | InvalidGeometry, tolerancia NaN | Ejecutable |
| K47 | (d) | Teselación a 0,005 | Error tipado | Fuera del dominio permitido [0,01,∞) | Guarda previa a truck | NumericalConvergenceFailed | Ejecutable |
| K48 | (d) | Snapshot de versión 2 | Error tipado | Incompatible con V1 | Valida la versión antes de deserializar | UnsupportedKernelVersion, 1 frente a 2 | Ejecutable |
| K49 | (c) | Esfera B-Rep | Resultado tipado del evaluador | Una esfera de radio 3 tendría V = 36π | El comando del motor dispone de proxy de malla | InvalidGeometry con mensaje de representación por malla | Ejecutable |
| K50 | (c) | Perfil explícitamente abierto en la fachada B-Rep | Auditoría de fuente | Una cadena abierta carece de región interior | La lista B-Rep cierra implícitamente. El motor comprueba closed | Entrada abierta sin representación como tal en la fachada | Fuente ejecutable y revisión manual del motor |
| K51 | (c) | Rotar, escalar y reflejar B-Rep | Auditoría de fuente | Rotación y reflexión conservan el volumen. La escala lo cambia por el determinante absoluto | Sin métodos y nodos de receta correspondientes en esta base | API ausente | Fuente ejecutable |
| K52 | (c) | Revolución, redondeo, chaflán y vaciado | Auditoría de fuente | Requieren generar o reconstruir superficies y aristas | Sin API de fachada o nodo de receta para esas operaciones | API ausente | Fuente ejecutable |
| K53 | (a) | Unión disjunta | G+M y dos cáscaras | V = 720 + 24 = 744 y A = 536. Caja (0,0,0) a (202,203,204) | OR y separación por componentes | Cumple | Ejecutable |
| K54 | (d) | Extrusión con vértice final repetido | Error tipado | El cierre implícito añade una arista de longitud cero | El perfil debe ser simple y sin vértices duplicados | InvalidGeometry, arista 0–4 | Ejecutable |
| K55 | (a) | Traslación a coordenadas grandes | G+M | Traslación (10⁶,−2·10⁶,3·10⁶). V = 720 y A = 484 | Traslación rígida. Volumen mediante determinantes | Cumple | Ejecutable |
| K56 | (b) | Intersección encadenada con resultado vacío | Resultado tipado | (A ∩ disjunto) ∩ A es vacío | La fachada captura el pánico de la operación upstream | KernelPanic por cáscara inicial ausente | Ejecutable |

## Evidencia y decisión

1. **K17. Intersección estrictamente contenida.** Crear A en (0,0,0) con tamaño (10,9,8) y B en (2,2,2) con tamaño (3,4,5). `A.intersect(&B)` debería devolver B con volumen 60 y una cáscara cerrada. La topología vendorizada dispara `This shell is not oriented and closed.` al construir el resultado. La fachada devuelve `Err(KernelPanic("panic in boolean intersection"))`. La prueba fija esa firma. Este ejemplo se reproduce con separación positiva entre todas las caras de A y B y no permite atribuir el fallo a coplanaridad. Falta aislar qué caras selecciona el clasificador de truck.
2. **K18. Sustracción pasante exacta.** Restar al stock el cilindro centrado en (50,50,0), radio 10, altura 50 y eje Z. Se obtiene `NonTransversalIntersection`, tal como documenta la fachada para tapas coplanares. La sustracción regularizada de estos operandos sólidos válidos tiene un resultado definido de volumen `500 000 − 5000π`. Por ello cuenta como limitación funcional (b), aunque el error sea recuperable. K14 obtiene ese resultado extendiendo el cilindro de Z −5 a 55. El campo `oversized` de la receta no extiende por sí solo la herramienta.
3. **K56. Intersección con el vacío obtenido en K20.** Intersectar la caja A de K17 con una caja de tamaño (2,3,4) en (200,200,200), y volver a intersectar el resultado con A. La primera llamada devuelve un sólido vacío válido. La segunda alcanza `iter0.next().unwrap()` en [el algoritmo vendorizado de intersección](../vendor/truck/truck-shapeops/src/transversal/integrate/mod.rs) y produce `Err(KernelPanic("panic in boolean intersection"))`. El resultado matemático sigue siendo el vacío. La ruta de motor rechaza el vacío antes de insertarlo en el documento, mientras que la API de B-Rep y el evaluador de recetas pueden recibirlo desde un nodo previo.
4. **Tolerancias y escala.** Unión e intersección usan 0,05 absoluto. Diferencia admite un valor configurable y sustituye los valores no finitos o ≤10⁻⁹ por 0,05. La planitud de la extrusión usa 10⁻⁴. La cota absoluta de 0,01 para teselación se aplica incluso a una caja plana (K47). K02–K04 y K24 pasan el oráculo, incluido el solape de espesor 0,02. Esos ejemplos no demuestran independencia de escala. En truck, la booleana tesela las cáscaras con el mismo parámetro que se usa al dividir caras. Cualquier política relativa debe comprobar ambas etapas mediante geometrías semejantes a distintas escalas.
5. **Transformaciones.** K21–K23, K25 y K55 cumplen bbox, volumen orientado, área y cierre para sus desplazamientos. K23 hace la booleana después de mover ambos operandos. K22 mueve el resultado de una booleana y K25 combina ambas rutas en una receta. Rotación, escala y reflexión siguen en (c). La revisión de `EntityKind::Solid3d` explica el caso visible de rotar sobre el origen sin actualizar la geometría. La matriz tampoco acredita una booleana posterior a esas transformaciones.

### Límites de la verificación

Los casos geométricos, de archivos y de errores invocan la fachada Rust. K50–K52 son comprobaciones de presencia o ausencia en el código fuente incluidas en la ejecución. El rechazo de una entidad abierta en el motor y la degradación de las transformaciones genéricas 2D se inspeccionaron manualmente. El caso K49 sí ejecuta el evaluador. Quedan fuera las pruebas de comandos y persistencia de dibujos completos, los lectores STEP de terceros y la validación del esquema AP203/214, la impresión real, las autointersecciones de malla, los ensayos de rendimiento y la validación de otras plataformas. La lectura STEP dentro de la batería usa el parser incluido en la dependencia e inspección de identificadores y referencias.

### Decisión propuesta

Mantener la revisión vendorizada para las operaciones cualificadas y conservar la receta neutral como fuente de verdad. Antes de aprobar booleanas de uso general, exigir resultados geométricos correctos para el vacío y los cuerpos contenidos, una política explícita para contactos coplanares y una cualificación multiescala con los mismos oráculos. Corregir el vacío en la fachada o en la capa vendorizada y reproducir la selección de caras de K17 antes de decidir dónde resolver la contención. Validar de nuevo las booleanas al incorporar rotación, escala y simetría. Si subsisten fallos críticos tras estas correcciones, utilizar la misma matriz como comparación de kernels candidatos.

## Reproducción

```sh
CARGO_TARGET_DIR=/tmp/target-b1-codex cargo test -p cadcraft-brep --test kernel_qualification -- --nocapture
CARGO_TARGET_DIR=/tmp/target-b1-codex cargo clippy -p cadcraft-brep --all-targets -- -D warnings
cargo fmt --check
```

El ejecutable presenta cada ID, su categoría y la firma de las comprobaciones que fallan. Reproduce los defectos mediante aserciones del resultado observado. Una discrepancia con esa firma obliga a revisar el caso y su clasificación.
