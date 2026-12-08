# Changelog axialCAD

## [Unreleased]

### Añadido

- Transformaciones de sólidos 3D: rotación, escalado uniforme positivo y espejado plano.
- Métricas analíticas para sólidos transformados y mejoras de visualización 3D con sombreados y profundidad.
- Supervisión de un proceso local de puente OAuth para MCP.

### Cambiado

- Mejoras en operaciones booleanas de sólidos, incluidos orificios pasantes coplanares y conservación del historial cuando una operación falla.
- Validación reforzada de sólidos, transformaciones y mallas.
- Mejoras de fiabilidad en el arranque y las pruebas del puente MCP.

### Corregido

- El comando `SCALE` aplica ahora una escala uniforme en X, Y y Z respecto al punto base. Antes, las alturas Z podían permanecer sin escalar. La corrección también se aplica al cálculo de la vista previa interactiva.
- Eliminado un auxiliar de pruebas sin uso que bloqueaba Clippy.

### Verificación y limitaciones

- Según el informe del agente, la CI completa superó sus siete etapas, con 3273 pruebas satisfactorias, sobre el código posteriormente recogido en el commit `cbdbd3d`.
- Aceptación geométrica MCP completada para el caso de la tienda sobre el binario de aceptación anterior, incluido deshacer y rehacer.
- Aceptación manual de la candidata actual pendiente.
- Comprobación visual interactiva de `SCALE` pendiente.
- Detectada una colisión de puerto cuando `--control` y el panel MCP intentan utilizar el mismo puerto; corrección pendiente.
- Propuesta una mejora del procedimiento de sustitución del binario de aceptación para comprobar antes los procesos activos.

Los detalles y el alcance de las verificaciones se recogen en [la nota técnica de aceptación](docs/qa-scale-3d.md).