# Changelog axialCAD

## [Unreleased]

### Corregido

- El comando `SCALE` aplica ahora una escala uniforme en X, Y y Z
  respecto al punto base. Antes, las alturas Z podían permanecer
  sin escalar. La corrección también se aplica al cálculo de la
  vista previa interactiva.

### Verificación y limitaciones

- Aceptación geométrica mediante MCP completada para un caso 3D,
  incluida la comprobación de deshacer y rehacer.
- Comprobación visual de la vista previa interactiva pendiente.
- No se ha ejecutado la CI completa ni todas las suites del proyecto.

Los detalles de las pruebas y las propuestas de seguimiento se
recogen en [la nota técnica de aceptación](docs/qa-scale-3d.md).
