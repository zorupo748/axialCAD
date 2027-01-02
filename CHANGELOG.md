# Changelog axialCAD

## [0.13.0-preview.2] — sin publicar

Todo lo desarrollado desde `v0.12.0-preview.2`, incluido lo publicado en Drawing Preview 1 y 2. Resumen respecto a la última versión publicada: [NOVEDADES.md](NOVEDADES.md).

### Añadido

- **Imprimir en 3D** (menú Archivo): comprueba los sólidos, exporta y abre el archivo con una aplicación instalada, una orden propia (sin intérprete de comandos) o un laminador web (nada se sube). Los avisos se pulsan para ver la pieza. Impresora opcional (nombre, medidas y boquilla).
- Comandos `printcheck` (también por MCP) y `printer`: malla cerrada, volumen, contactos y solapes, tamaño frente a la impresora y unidades sospechosas.
- MCP: desde el menú se pueden permitir otras IAs pegando su dirección de retorno o el error que muestran al conectar.
- **Workspaces 2D/3D**: workspaces «2D Drafting» y «3D Modeling» con cinta propia por workspace, selector en la barra de estado (`ui.workspace.switch/cycle`) y estilos visuales por workspace (2D Wireframe, Shaded, Shaded with Edges) persistidos por workspace; el espacio 2D queda libre de paneles 3D.
- **Modelado de sólidos 3D**: kernel B-Rep con primitivas (caja, cilindro, esfera), extrusión de perfiles, booleanas UNION/SUSTRAER/INTERSECAR, transformaciones de sólidos (trasladar, rotar, escalar uniforme positivo, espejar plano), métricas analíticas (volumen, caja envolvente) y exportación STL.
- **Navegador de objetos (Model Browser)**: panel plegable y virtualizado con organización híbrida por tipo, por capa y carpetas personalizadas; renombrado, visibilidad, localizar y seleccionar; nombres y carpetas persistidos en DXF/DWG mediante xdata CADCRAFT.
- **Historial de operaciones interactivo**: barra inferior virtualizada con chips compactos coloreados por familia (dibujo, edición, sólidos, booleanas, organización; fallidas y deshechas distinguibles); desplegable anclado al chip con parámetros geométricos reales y acciones Estado anterior/Estado posterior/Localizar/Seleccionar sobre el Undo/Redo real del motor, con preservación y aviso de pérdida de la rama de redo; clasificación semántica de ediciones por pinzamiento según la acción geométrica ejecutada (traslación rígida → Desplazar, edición de radio → Cambiar radio, vértices → Estirar).
- **Persistencia de credenciales OAuth/MCP** entre versiones, worktrees y reinicios: registro de cliente, secretos y claves de firma en almacenamiento persistente por canal (perfil Secret Service `axialcad-mcp:<canal>` y `$XDG_DATA_HOME/axialcad-mcp/<canal>/oauth/`, directorio 0700, archivos 0600, escritura atómica); migración desde el namespace legacy sin destruirlo; aislamiento por `AXIALCAD_MCP_CHANNEL`.
- **Catálogo persistente de dibujos** en la página de inicio con carpetas virtuales, favoritos, búsqueda, selección múltiple y arrastrar y soltar; tutorial MCP opcional de siete pasos.
- **Captura y seguimiento 3D ampliados**: coordenadas XYZ conservadas en capturas y comandos ID/DIST/POINT con Z distinta de cero, bajo UCS mundo o personalizado.
- Supervisión de un proceso local de puente OAuth para MCP y panel MCP unificado; packs de comandos revisados del MCP nativo.
- **Kernel OCCT 7.9.3**, en un proceso aislado y predeterminado en el escritorio; los paquetes de Linux lo incluyen. `query.kernel` indica el activo, su versión y su ruta. La web usa Truck, y `AXIALCAD_KERNEL=truck` lo fuerza en el escritorio ([ADR 0002](docs/adr/0002-occt-kernel.md)).
- `mcp-gateway --session-timeout`; las sesiones con peticiones en curso no caducan.
- `LENGTHEN` y `LINE Continue` sobre la dirección espacial de la línea, commit de compilación en Acerca de y paquete Preview para Fedora (ya publicados en Drawing Preview 1 y 2).

### Cambiado

- Cámara 3D: girar, desplazar y hacer zoom ya no reconstruye ni vuelve a subir los sólidos; las siluetas se calculan en la GPU, editar un sólido rehace solo su grupo y seleccionar no rehace nada. `ui_inspect` informa del tiempo real entre fotogramas y de GPU, y hay un banco repetible (`scripts/camera-bench.py`).
- La escala uniforme 3D se aplica en X, Y y Z respecto al punto base, también durante la vista previa interactiva.
- Las herramientas de modelado se acceden desde la cinta del workspace sin depender del panel heredado; se retira «Conjuntos de herramientas».
- Diálogos nativos de archivos/carpetas asíncronos, fuera del hilo de UI (BUG-001).

### Añadido

- Exportar para impresión 3D: 3MF (recomendado) y STL en milímetros, calidades Borrador, Normal y Fina, «Apoyar en la cama», triángulos y medidas antes de guardar, y las herramientas MCP `export_3mf` y `export_stl` con las mismas opciones.

### Corregido

- `ZOOM Objeto` en una vista 3D encuadra los objetos como los ve la cámara; antes usaba su posición en planta.
- Un dibujo de más de 512 MiB (unos 6.000 cilindros) se guardaba y luego no se podía abrir. El tope de apertura depende ahora de la memoria del equipo (1 de cada 16 bytes, entre 512 MiB y 2 GiB) y guardar avisa si el archivo no se va a poder reabrir. El formato de guardado no cambia.
- Con miles de sólidos la gráfica dibuja bastante menos: lo que se ve pequeño va con menos triángulos y aristas (con un error menor de medio píxel) y lo que queda fuera de la vista no se dibuja. De cerca no cambia nada.
- Girar, desplazar y hacer zoom ya no cuentan como cambios del dibujo, así que no recalculan la escena 3D, la extensión ni la lista 2D en cada fotograma, y mover la vista no descarta un cálculo de sólidos en curso.
- 3MF: las piezas que se tocan o se solapan y se dejan como están forman una sola malla, así que el laminador no las separa; las copias de una pieza curva comparten una sola malla; y el diálogo calcula en segundo plano, con Cancelar.
- Dos piezas que se tocan ya no se rechazan al exportar STL, y dos que se solapan ya no se exportan en silencio ni suman dos veces el volumen compartido: la exportación pregunta si unir, separar o dejar como están.
- La exportación STL sin sobrescribir funciona en memorias USB y tarjetas SD (FAT32, exFAT) y en carpetas sin enlaces duros; por MCP, si el nombre elegido aparece antes de escribir, se usa el siguiente.
- Los comandos rechazan handles inexistentes indicando cuáles faltan, y las matrices no asociativas devuelven los handles de las copias creadas (con rango o lista truncada cuando procede).
- En dibujos con miles de sólidos, la malla 3D y el modelo del ViewCube se construyen en segundo plano: se acaban los tirones de un segundo tras editar u orbitar.
- `ui.render` de una ventana (o con `fit: false`) sombrea los sólidos en vez de dibujar sus cajas.
- Una captura sin fotograma (ventana oculta o pantalla bloqueada) se rechaza en unos 2,5 s en vez de agotar el tiempo del cliente.
- Las lecturas (`entities`, `drawing.inspect`, `properties`, `texts`, `list`) ya no envían mallas ni respuestas de megabytes: por defecto `entities` y `drawing.inspect` dan handle, tipo, capa, color y `bbox`; la geometría se pide con `geometry: true` y la malla de un sólido con `includeMesh: true`. Cada respuesta se limita a 64 KB y continúa con `offset` = `nextOffset`.
- Los sólidos dentro de bloques y matrices asociativas (también anidados) se dibujan, se renderizan, se pueden señalar y cuentan en la extensión 3D.
- `INSERT` con escala X negativa ya no pone boca abajo los objetos 3D del bloque.
- Los niveles, la separación entre niveles y la elevación por fila de `ARRAYRECT` y `ARRAYPOLAR` apilan en Z también en las matrices no asociativas, y `EXPLODE` de una matriz asociativa o de un bloque conserva su altura.
- Una resta, unión o intersección con muchos sólidos ya no bloquea la ventana: se calcula en segundo plano, en una sola operación, con indicador y botón para cancelar (200 taladros pasan de minutos a unos 3 s).
- Con un comando abierto en la ventana, un `undo` ya no revierte de golpe todo lo hecho después de abrirlo.
- MCP: `operation_status` dice cómo acabó una operación que superó el tiempo de espera.
- El kernel ya no se queda esperando para siempre a un proceso auxiliar colgado, y los cálculos en segundo plano tienen hasta 900 s por paso (antes 120).
- Las métricas de un sólido complejo se guardan (las de una booleana, al hacerla) y una consulta larga no impide las demás.
- MCP: `execute` admite `operation.status`, para clientes con la lista de herramientas antigua.
- MCP: se puede conectar Claude (web); el puente OAuth rechazaba su dirección de retorno.
- El botón **Box** del espacio 3D no hacía nada: ahora pide las dos esquinas y la altura, y también se puede escribir `BOX`.
- El botón de simetría del espacio 3D usa `MIRROR` en vez de dar un error.
- DWG: guardar conserva `DIMCLAYER`, `HATCHCLAYER` y `PROJMODE`.
- DWG dañado: si se corrompía el nombre del espacio modelo, el dibujo se abría vacío y sin aviso; ahora se recuperan los objetos.
- DXF binario: los números infinitos o no válidos se leen como 0, igual que en el DXF de texto.
- Vista 3D: las caras sombreadas ya no parecen translúcidas. El contorno del sólido bajo el cursor queda oculto tras las caras que lo tapan, y un objeto muy lejano ya no estropea la profundidad de los visibles.
- Vista 3D: los sólidos en coordenadas muy grandes (UTM) dejan de deformarse.
- `HATCH` y `BOUNDARY` encuentran el contorno aunque haya un objeto suelto muy lejos, y una diagonal larga en un dibujo grande ya no da un área incorrecta.
- Guardar en DWG conserva la capa y el tipo de línea actuales, y la escala y justificación de multilínea.
- Elipses inclinadas: dibujo, grips, `MOVE`, `ROTATE`, `SCALE`, `MIRROR`, `ARRAY` y `ALIGN` conservan su plano.
- Transformaciones 3D: círculos, arcos y polilíneas en planos inclinados, rayos y líneas auxiliares se mueven, giran, escalan y reflejan en el espacio en vez de aplanarse. `ROTATE` y `MIRROR` usan siempre el eje Z y la elevación del UCS activo. El texto de una línea también se gira con su plano. Párrafos, cotas y bloques, que solo existen paralelos a XY, dan un error claro si se intenta sacarlos de ese plano.
- `MIRROR` de texto multilínea, cotas lineales y sombreados; `ALIGN` y grips con el punto base a otra altura; `COPY`, `MOVE` y las transformaciones rechazan resultados con coordenadas infinitas.
- DXF: las recetas de sólidos de más de 16 KB ya no se pierden al guardar, los sólidos sin malla conservan la suya, y las recetas de una versión futura se devuelven intactas. Los arcos en planos inclinados se guardaban planos, y los textos inclinados se leían en otro sitio y se guardaban planos.
- La pasarela MCP cierra la sesión si su proceso deja de responder, en vez de esperar para siempre.
- Sólidos: `tools` admite varias herramientas (antes solo restaba la primera), las capas bloqueadas protegen los operandos, y las mallas conservan la precisión lejos del origen.
- Selección en vistas 3D: el clic, la ventana de selección y el resaltado encuentran los sólidos y las caras 3D donde se ven (antes, su silueta aplastada en Z = 0). Con un estilo sombreado basta con pulsar sobre una cara.
- Los sólidos combinados con esferas ya se pueden girar, escalar y reflejar, y la caja envolvente de una esfera transformada es exacta.
- El diálogo de guardar de `STLOUT` ya no congela la ventana.
- Un ayudante de OCCT que no responde ya no congela la aplicación.
- `ELLIPSE` respeta la elevación manual con coordenadas escritas sin Z.
- La selección de arcos en 3D usa el espacio activo y el recorrido real del arco.
- **BUG-008**: splines con XYZ real, polilíneas OCS/WCS coherentes y aviso de entidades no admitidas al abrir.
- **BUG-007**: el ViewCube y el render de MCP muestran la geometría real de los sólidos.
- **BUG-006**: booleanas con superficies curvas robustas — uniones con costuras coincidentes, ajuste de curvas por longitud de arco, huecos anidados y costura de shells. La unión base+pedestal+cilindro horizontal que fallaba con «non-transversal intersection» ahora devuelve volumen 160831 (teórico 160838,37; error 0,005 %); el alojamiento ciego (counterbore) 131196,76 (teórico 131195,58).
- **BUG-005**: las guías de seguimiento (OTRACK, PAR, EXT, POLAR) se construyen desde el punto base 3D real a cualquier altura (positiva, negativa, UCS vertical/inclinado/desplazado) en lugar de proyectarse sobre Z=0; el MOVE por pinzamiento conserva las tres componentes del desplazamiento (BUG-005-a); cursor, guía, vista previa, entrada dinámica y coordenadas almacenadas coherentes.
- **BUG-004**: intersecciones OSNAP 3D analíticas para círculos, arcos, elipses y líneas.
- **BUG-003**: las vistas previas usan el color efectivo de capa/entidad y el tinte de ejes UCS.
- Preservación de elevación Z en LINE, PLINE, CIRCLE, ARC, ELLIPSE, SPLINE, POLYGON, POINT, RAY, XLINE y en MOVE, COPY, ROTATE, SCALE, MIRROR, STRETCH, OFFSET, FILLET, CHAMFER, JOIN, EXPLODE, TRIM y EXTEND; TRIM/EXTEND espacial con PROJMODE.
- El comando `SCALE` aplica la escala en Z; el símbolo de Point mantiene su centro en la proyección de su XYZ.
- i18n: el título del panel «Model Browser» y la ayuda táctil del canvas usan claves fuente en inglés (antes se mostraban en español en todos los idiomas); el texto español original se conserva en el catálogo `es`.
- Correcciones de `development/next` integradas (plantillas sin fallback silencioso, `pack_workspace`, umbral ORTHO en cenit con histéresis, elipses especulares DXF/DWG, entre otras).

### Verificación y límites conocidos

- CI completa ejecutada sobre el SHA consolidado (resultado en el informe de preparación de release).
- Limitaciones preexistentes de booleanas (fallan también en la base, cubiertas por tests `#[ignore]` documentados): sustraer una herramienta totalmente contenida devuelve vacío; un taladro cuyo eje corta el eje de una cara curva previa puede seguir dando «non-transversal».
- Rendimiento de booleanas: sólidos de entrada fragmentados en muchas facetas coplanares → coste O(caras₀×caras₁); un counterbore tarda ~3 s. Pendiente fusionar facetas coplanares en el fast-path de caja.
- El aislamiento de perfil vía `CADCRAFT_CONFIG_DIR` es parcial: el almacenamiento de eframe (preferencias, archivos recientes, catálogo) vive en el directorio de datos XDG y no se redirige con esa variable.
- Los chips del historial elipsan etiquetas largas («Union Soli…»); el nombre completo está en el tooltip y el desplegable.
- `INT` 3D cubre intersecciones segmento-segmento; las intersecciones 3D curva-curva siguen limitadas. Las operaciones planas rechazan las splines no planas. La cámara de órbita es ortográfica.
- El túnel OAuth externo es un prototipo opt-in no verificado; el MCP local es la vía validada. La sesión OAuth externa real requiere verificación interactiva.
- Windows y macOS: arquitectura implementada, empaquetado y validación de ejecución pendientes; solo Linux (x86_64) está validado.
