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
- **Núcleo Open CASCADE (OCCT) opcional.** Se ejecuta en un proceso aparte: si falla, axialCAD muestra el error y el dibujo se conserva. El núcleo por defecto sigue siendo Truck.

### Dibujo en 3D

- Las herramientas de dibujo y edición conservan la altura y respetan los UCS inclinados.
- Las guías de seguimiento parten del punto 3D real, a cualquier altura.
- Las intersecciones entre líneas, círculos, arcos y elipses se calculan en 3D.
- Las splines conservan sus coordenadas XYZ al dibujarlas, guardarlas y abrirlas.
- Las elipses inclinadas se ven y se editan en su plano. Ahora también admiten `ROTATE`, `SCALE` y `MIRROR`.

### Archivos

- Los diálogos de abrir y guardar no bloquean la ventana.
- Al abrir un archivo, axialCAD avisa de las entidades que no admite. Al guardar en DXF se conservan; en DWG se avisa de que se pierden.
- Si falta la plantilla configurada, se muestra un error en vez de usar otra sin avisar.

### MCP y agentes

- Panel de conexión con tutorial de siete pasos.
- Las credenciales OAuth se conservan al reiniciar o actualizar.
- `mcp-gateway` admite `--session-timeout`, y las sesiones con una petición en curso no caducan.

## Implementado de forma parcial

- **OCCT:** solo de escritorio, y hay que compilar el componente aparte. Los paquetes aún no lo incluyen.
- **Splines no planas:** se dibujan, seleccionan, mueven y guardan. `TRIM`, `EXTEND`, `OFFSET`, `FILLET` y `SPLINEDIT`, entre otras, las rechazan con un mensaje.
- **Elipses inclinadas:** `ARRAY`, `ALIGN` y el giro, la escala y la simetría con grips las rechazan.
- **Conexión OAuth externa:** falta validarla con un cliente real. La vía comprobada es el MCP local.

## Pendiente

- Publicar un paquete con estos cambios.
- Con Truck fallan dos casos conocidos: restar una pieza contenida por completo en otra, y algunos taladros que cruzan el eje de una cara curva.
- Validar y empaquetar para Windows y macOS.
- Cámara en perspectiva: la vista 3D es ortográfica.

## Comprobaciones

En Linux x86_64, el 25 de diciembre de 2026:

- `cargo xtask ci` completo: 3.770 pruebas pasadas, 0 fallidas y 13 ignoradas, además de la comprobación de WebAssembly.
- Con OCCT y con Truck, en el ejecutable release: dibujar, restar un cilindro de una caja, crear una elipse inclinada, guardar en DXF, deshacer y rehacer.

No es una validación exhaustiva de todas las herramientas.

## Cómo probarlo

Necesitas Rust 1.95 o posterior.

```sh
git clone https://github.com/zorupo748/axialCAD
cd axialCAD
cargo run --release -p cadcraft -- --sample
```

Para usar OCCT necesitas también un compilador de C++ y Open CASCADE 7.9.3 con sus cabeceras. Cambia `/usr` si lo tienes en otra ruta:

```sh
OCCT_ROOT=/usr geom/occt-helper/build.sh
AXIALCAD_KERNEL=occt AXIALCAD_OCCT_HELPER="$PWD/geom/occt-helper/occt-helper" \
  cargo run --release -p cadcraft -- --sample
```
