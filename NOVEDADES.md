# Novedades de axialCAD

Cambios en `main` respecto a la última versión publicada, [Drawing Preview 2](https://github.com/zorupo748/axialCAD/releases/tag/v0.12.0-drawing-preview.2) (3 de diciembre de 2026, commit `c42c281`).

Todavía no hay un paquete descargable con estos cambios: para probarlos hay que [compilar desde el código](#cómo-probarlo). El detalle técnico está en [CHANGELOG.md](CHANGELOG.md).

## Qué traía Drawing Preview 2

- Paquete RPM para Fedora, instalable junto a la versión habitual.
- `LENGTHEN` y `LINE Continue` a lo largo de la dirección 3D de la línea.
- Elipses completas en el plano activo, y referencias de intersección y perpendicular en 3D.
- El commit de compilación, visible en **Acerca de**.

Todo eso sigue disponible en `main`.

## Novedades

### Interfaz

- **Espacios de trabajo 2D y 3D.** Cada uno tiene su propia cinta y recuerda sus paneles y su estilo visual.
- **Navegador de objetos.** Agrupa por tipo, por capa o en carpetas propias. Permite renombrar, ocultar, localizar y seleccionar. Los nombres y las carpetas se guardan en el DXF o DWG.
- **Historial de operaciones.** Una barra inferior muestra cada operación con sus medidas y permite ir al estado anterior o posterior.
- **Página de inicio.** Catálogo de dibujos con favoritos, carpetas virtuales y búsqueda.
- **ViewCube.** La miniatura muestra la geometría real de los sólidos, no su caja envolvente.

### Sólidos 3D

- `ROTATE`, `SCALE` y `MIRROR` funcionan con sólidos.
- Las uniones, restas e intersecciones son más fiables en caras curvas, tangentes o coincidentes.
- **Open CASCADE (OCCT) es ahora el núcleo de sólidos** en el escritorio, y los paquetes de Linux lo incluyen. Se ejecuta en un proceso aparte: si falla o no responde, axialCAD muestra el error y el dibujo se conserva. La versión web sigue con Truck.
- Las restas admiten varias herramientas a la vez y respetan las capas bloqueadas.

- En vistas 3D, los sólidos se seleccionan donde se ven. Con un estilo sombreado basta con pulsar sobre una cara.
- Los sólidos cortados o unidos con esferas ya se pueden girar, escalar y reflejar.

### Dibujo en 3D

- Las herramientas de dibujo y edición conservan la altura y respetan los UCS inclinados.
- Las guías de seguimiento parten del punto 3D real, a cualquier altura.
- Las intersecciones entre líneas, círculos, arcos y elipses se calculan en 3D.
- Las splines conservan sus coordenadas XYZ al dibujarlas, guardarlas y abrirlas.
- Las elipses inclinadas se ven y se editan en su plano. Ahora también admiten `ROTATE`, `SCALE`, `MIRROR`, `ARRAY` y `ALIGN`.
- Los círculos, arcos y polilíneas inclinados se mueven, giran, escalan y reflejan sin aplanarse. `ROTATE` y `MIRROR` siguen el UCS activo.

### Archivos

- Los diálogos de abrir y guardar no bloquean la ventana.
- Al abrir un archivo, axialCAD avisa de las entidades que no admite. Al guardar en DXF se conservan; en DWG se avisa de que se pierden.
- Los sólidos con un historial muy largo ya no lo pierden al guardar en DXF, y los arcos y textos inclinados ya no se guardan planos.
- Si falta la plantilla configurada, se muestra un error en vez de usar otra sin avisar.

### MCP y agentes

- Panel de conexión con tutorial de siete pasos.
- Las credenciales OAuth se conservan al reiniciar o actualizar.
- `mcp-gateway` admite `--session-timeout`, y las sesiones con una petición en curso no caducan.

## Implementado de forma parcial

- **OCCT:** incluido solo en los paquetes de Linux. En Windows y macOS hay que compilar el componente aparte.
- **Párrafos, cotas y bloques:** no se pueden girar ni reflejar fuera del plano XY; axialCAD lo indica con un error.
- **Splines no planas:** se dibujan, seleccionan, mueven y guardan. `TRIM`, `EXTEND`, `OFFSET`, `FILLET` y `SPLINEDIT`, entre otras, las rechazan con un mensaje.
- **Conexión OAuth externa:** falta validarla con un cliente real. La vía comprobada es el MCP local.

## Pendiente

- Publicar un paquete con estos cambios.
- La versión web, que usa Truck, falla al restar una pieza contenida por completo en otra y en algunos taladros que cruzan el eje de una cara curva.
- `SCALE` por puntos en un UCS inclinado mide la distancia en el plano XY.
- Validar y empaquetar para Windows y macOS.
- Cámara en perspectiva: la vista 3D es ortográfica.

## Comprobaciones

En Linux x86_64, el 26 de diciembre de 2026:

- `cargo xtask ci` completo con OCCT: 3.801 pruebas pasadas, 0 fallidas y 13 ignoradas, además de la comprobación de WebAssembly.
- Con el paquete `.tar.gz` recién creado, sin OCCT instalado en el sistema: una placa con cuatro taladros y una torreta con hueco esférico, girada y escalada, vista en alambre y sombreada, seleccionada con un clic y guardada en DXF. Al detener el proceso de OCCT a mitad, el siguiente comando lo reinició y el dibujo siguió intacto.

No es una validación exhaustiva de todas las herramientas.

## Cómo probarlo

Necesitas Rust 1.95 o posterior.

```sh
git clone https://github.com/zorupo748/axialCAD
cd axialCAD
OCCT_ROOT=/usr geom/occt-helper/build.sh   # núcleo de sólidos, una sola vez
cargo run --release -p cadcraft -- --sample
```

El núcleo necesita un compilador de C++ y Open CASCADE 7.9.3 con sus cabeceras. Cambia `/usr` si lo tienes en otra ruta. Si tu distribución no lo trae, `geom/occt-helper/build-occt.sh RUTA` lo compila en esa carpeta. Sin él, axialCAD funciona, pero los comandos de sólidos avisan de que falta.
