# Changelog axialCAD

## [Unreleased]

### Añadido

- Transformaciones de sólidos 3D: rotación, escalado uniforme positivo y espejado plano.
- Métricas para sólidos transformados, mejoras de visualización 3D con sombreado y profundidad, orificios pasantes coplanares y mayor seguridad transaccional en operaciones booleanas.
- Supervisión de un proceso local de puente OAuth para MCP y panel MCP unificado.
- Tutorial MCP opcional de siete pasos, con clave de emparejamiento oculta por defecto y preferencias persistentes.
- Catálogo persistente de dibujos con carpetas virtuales, vistas de favoritos y sin carpeta, búsqueda, selección múltiple y arrastrar y soltar.
- Captura y seguimiento 3D ampliados para objetos con coordenada Z distinta de cero, conservando XYZ en las capturas NOD y los comandos ID/DIST.
- Pestaña «Modelado 3D» en la cinta para las primitivas, extrusiones, barridos y operaciones booleanas; se retira «Conjuntos de herramientas» y sus controles laterales.

### Cambiado

- Mejoras en la validación de sólidos, transformaciones, mallas y el arranque/pruebas del puente MCP.
- La escala uniforme 3D se aplica en X, Y y Z respecto al punto base, también durante la vista previa interactiva.
- Se conserva el acceso a las herramientas de modelado desde la cinta sin depender del panel heredado.

### Corregido

- El símbolo de Point mantiene su centro en la proyección de su XYZ; el círculo y la cruz conservan la orientación visual especificada en la representación 3D.
- El comando `SCALE` aplica la escala en Z; la corrección también se refleja en la vista previa.
- Eliminado un auxiliar de pruebas sin uso que bloqueaba Clippy.

### Verificación y límites conocidos

- Según los registros guardados de la candidata previa, `fmt`, Clippy, `layers`, `assets` y `wasm` terminaron correctamente; las pruebas integrales registraron fallos pendientes en consultas geométricas y proyección de puntos. Se volverán a ejecutar para esta consolidación y se informará su resultado por separado.
- La aceptación visual del Point y la sesión OAuth externa requieren verificación interactiva; no se consideran demostradas por estas pruebas automatizadas.
- `INT` 3D cubre intersecciones segmento-segmento; las intersecciones 3D curva-curva siguen limitadas. `Spline` sigue siendo planar en `cadcraft_geom`.
