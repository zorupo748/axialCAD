# Estado de axialCAD

Revisión documental: 7 de diciembre de 2026.

axialCAD está en desarrollo. Este documento separa disponibilidad, evidencia de pruebas y limitaciones. No certifica equivalencia con AutoCAD o Fusion ni que todas las herramientas hayan sido probadas manualmente.

## Versión de referencia

- Última publicación por fecha comprobada: [v0.12.0-drawing-preview.2](https://github.com/zorupo748/axialCAD/releases/tag/v0.12.0-drawing-preview.2), prerelease del 3 de diciembre de 2026, código `c42c2819fbbeaffa300f1aee17a9c0cad3fa714f`.
- `main` consultado: `dee7a464348ae046e14d013f0eaf386f8716c251`. No equivale al binario publicado.
- Una comprobación local no convierte un cambio en función publicada. El número interno `0.12.0` no basta para identificar funciones: consulta tag y SHA.

## Cómo interpretar los estados

| Estado | Significado |
|---|---|
| Publicado y comprobado en un escenario | Hay una entrega y evidencia del escenario indicado, no garantía para todos los equipos o documentos. |
| Documentado en la entrega | El README del tag describe la función; no implica una prueba manual individual en esta revisión. |
| Parcial o limitado | Las restricciones conocidas forman parte del estado de la función. |
| En desarrollo, no publicado | No debe esperarse al descargar la última preview. |
| No acreditado | Esta revisión no tiene evidencia suficiente para declarar disponible o ausente. |

## Última preview: novedades y pruebas registradas

### Distribución Fedora

La preview.2 añade un RPM x86_64 `axialcad-preview`, lanzador, identidad de ventana `org.axialcad.Preview` y registro como opción para DXF/DWG. Sus notas indican un perfil separado en `~/.config/axialcad-preview` en la configuración habitual de Fedora.

Las notas registran en Fedora 45 instalación y actualización con GNOME Software, arranque desde icono y favorito, reapertura de un DWG desde Archivos y conservación del dibujo y perfil tras desinstalar. Esto no valida todas las herramientas CAD ni la fidelidad de todos los DWG.

El gate registrado para su SHA tiene 3130 pruebas aprobadas, 8 omitidas y WASM aprobado. El recuento no mide un porcentaje de producto terminado.

### Dibujo conservado desde drawing-preview.1

Las notas de preview.2 indican que conserva las funciones de la preview portátil:

- `LENGTHEN`: longitudes espaciales con Delta y Total.
- `LINE Continue`: segmento independiente sobre la dirección espacial de una línea.
- `LINE`: intersección real 3D, intersección aparente y perpendicular espacial, con el alcance descrito en la release anterior.
- `ELLIPSE`: creación por extremos o Center; conservación del plano en grips/DXF y orientación en MOVE/COPY. ROTATE, MIRROR y SCALE se admiten para normal WCS +Z. Los arcos elípticos conservan el flujo anterior.

El problema reportado de aceleración de zoom con rueda no se reprodujo en las pruebas aisladas citadas; no se presenta como resuelto. Las ayudas de paralela y seguimiento clásico conservan alcance planar.

## Funciones documentadas en el tag publicado

Fuente: [README de drawing-preview.2](https://github.com/zorupo748/axialCAD/blob/v0.12.0-drawing-preview.2/README.md). Inventario documental, no certificación exhaustiva.

| Área | Funciones descritas | Límite |
|---|---|---|
| Dibujo y edición 2D | Líneas, polilíneas, círculos, arcos, elipses, splines; mover, copiar, girar, escalar, recortar, extender, offset, FILLET y CHAMFER | No atribuir a los comandos 2D capacidades de redondeo o chaflán de sólidos 3D. |
| Precisión e interacción | Comandos, alias, coordenadas relativas/polares, snaps, orto, seguimiento polar, selección y grips | Límites por comando y geometría; no es paridad completa con AutoCAD. |
| Organización y anotación | Capas, propiedades, cotas, TEXT/MTEXT, tablas, sombreados y bloques | Opciones avanzadas requieren comprobación específica. |
| Presentaciones | Espacio papel, ventanas gráficas, PDF y exportación SVG/PNG | No implica compatibilidad completa con controladores y ajustes de impresión. |
| Restricciones | Restricciones geométricas/dimensionales y parámetros con expresiones | No equivale a historial paramétrico 3D tipo Fusion. |
| Automatización | CLI, MCP por stdio y puente a la aplicación con `--control` | No demuestra conexión automática de una IA remota. |
| Idiomas | 15 idiomas de interfaz, incluido español | No garantiza traducción de todos los diagnósticos o respuestas MCP. |

## Archivos: precauciones

- El README del tag documenta lectura DXF R12–2018 y escritura R2000; DWG mediante acadrust y escritura R2000. No se promete fidelidad universal.
- La documentación detallada de formatos y carencias contiene diferencias respecto al resumen del README. No se ha reconciliado toda esa documentación en esta revisión.
- No sobrescribas el único original de un dibujo importante: prueba apertura, guardado y reapertura sobre una copia y revisa el resultado en el programa de destino.
- Las fuentes SHX no se leen directamente según el README del tag; las sustituciones pueden cambiar aspecto y métricas.

## MCP: disponibilidad y límites

| Capa | Estado |
|---|---|
| MCP por CLI y canal de control | Documentados en el tag publicado. |
| Panel HTTP MCP nativo, permisos y packs revisados | Presentes en código posterior al tag: ver [fase tres](docs/qa-phase-three-mcp.md). No atribuirlos automáticamente a preview.2. |
| Parche local de fiabilidad r2 | No publicado. Pruebas automatizadas y comprobaciones manuales locales comunicadas por el mantenedor; no están en la descarga publicada. |
| IA externa contra el HTTP nativo con r2 | Pendiente de demostrar extremo a extremo. |
| Túnel OpenAI y Secret Service reales con r2 | No validados en esa prueba. |

La documentación de fase tres indica que los packs no equivalen a migrar todas las herramientas compuestas del puente antiguo. Los permisos locales son compartidos, no independientes por cliente. El prototipo de túnel no debe presentarse como OAuth remoto interoperable ni conexión de producción verificada.

## 3D y dirección AutoCAD–Fusion

Combinar dibujo CAD y modelado paramétrico 3D es una dirección de producto, no una declaración de equivalencia actual.

Esta revisión no ha auditado operación por operación el código 3D del tag. Vaciado de sólidos, redondeos/chaflanes 3D robustos, booleanas encadenadas, revolución e historial editable quedan como no acreditados en esta revisión, no como una lista de ausencias demostradas.

Evaluar otro núcleo geométrico es una propuesta de investigación, no una migración implementada o aprobada. No se promete SolidCore como parte de una release.

## Plataformas

- Fedora/Linux x86_64: distribución y escenarios de escritorio documentados; falta cobertura amplia de equipos, controladores y uso prolongado.
- Windows y macOS: arquitectura contemplada, sin validación y distribución acreditadas aquí.
- WebAssembly: pasar compilación o tests no demuestra una aplicación web completa validada en navegadores.
- Versiones anteriores ya publicaron AppImage y tarball; consulta los activos de cada release. No se debe deducir su ausencia de un README desactualizado.

## Qué falta comprobar o completar

1. Validación manual sistemática por comando, con plataforma, tag/SHA y escenario reproducible.
2. Fidelidad de archivos reales y revisión en aplicaciones de destino.
3. Recorrido externo MCP nativo: autenticación, consulta de lectura y desconexiones.
4. Integración y publicación de mejoras locales tras su validación correspondiente.
5. Inventario 3D verificable y batería geométrica antes de anunciar modelado avanzado robusto.
6. Reconciliar documentación antigua o contradictoria; no reutilizar porcentajes de paridad o estimaciones antiguas como certificación actual.

## Comunicar un fallo

Incluye tag/SHA de Ayuda → Acerca de axialCAD, sistema y sesión gráfica, pasos mínimos, resultado esperado/obtenido y un dibujo despersonalizado si es necesario. Revisa los logs y nunca adjuntes claves MCP, tokens o credenciales.

## Fuentes

- [Release drawing-preview.2](https://github.com/zorupo748/axialCAD/releases/tag/v0.12.0-drawing-preview.2).
- [Release drawing-preview.1](https://github.com/zorupo748/axialCAD/releases/tag/v0.12.0-drawing-preview.1).
- [README del tag](https://github.com/zorupo748/axialCAD/blob/v0.12.0-drawing-preview.2/README.md).
- [Carencias históricas del tag, no inventario exhaustivo actualizado](https://github.com/zorupo748/axialCAD/blob/v0.12.0-drawing-preview.2/docs/gaps.md).
- [Estado MCP en el main consultado](https://github.com/zorupo748/axialCAD/blob/dee7a464348ae046e14d013f0eaf386f8716c251/docs/qa-phase-three-mcp.md).
- Las comprobaciones locales r2 fueron comunicadas por el mantenedor; no se publican rutas privadas, logs locales ni credenciales.

## Mantenimiento

Cada cambio de estado debe indicar versión/commit, evidencia y límites. No promover una función a publicada por existir en main, pasar tests o aparecer en un menú. No prometer fechas sin compromiso explícito.
