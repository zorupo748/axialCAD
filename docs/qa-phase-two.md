# axialCAD · Segunda fase de QA

La primera fase se mantiene como línea base de rendimiento. La auditoría comunicó 414 comandos ejecutados de 416 accesibles mediante el puente instalado. Ese porcentaje mide la ejecución del catálogo de ese puente.

## Estado por incidencia

| Incidencia | Estado y evidencia |
|---|---|
| QA-004 · Volumen de cilindros | El cálculo medía la malla, cuya aproximación se conserva para STL. Las recetas de cilindro y sus traslaciones usan volumen, área y envolvente analíticos. La prueba comprueba `6.283,185307 mm³` con los ejes horizontal y vertical. |
| QA-007 · Primer punto lento | La demora de 1.847 ms no se reprodujo. El primer punto del ensayo HTTP tardó 80,81 ms y las 100 escrituras de la regresión Wayland tuvieron un p95 de 5,78 ms. |
| QA-008 · Círculo TTR | Dos líneas ortogonales y dos puntos de referencia eligen el centro en el cuadrante esperado. Radio inválido o ausencia de solución producen errores descriptivos. El error interno original no se reprodujo. |
| QA-009 · Colores ACI | El motor leía solo cadenas y adoptaba los colores por defecto para los números. El degradado usa el analizador de propiedades y la prueba comprueba los ACI 1 y 5 almacenados. |
| QA-010 · MOCORO | `move` y `copy` aceptan destinos absolutos. `move` adelanta la base. Se aclaró el catálogo y se probó la cadena completa lejos del origen, con originales y copia comprobados por coordenadas. |
| QA-011 · MCP nativo | El menú de escritorio permite activar, arrancar con la app, iniciar, detener, reiniciar, revocar, cambiar puerto y permisos, consultar herramientas y probar la conexión local. El emparejamiento temporal vive en memoria. Linux puede recordar la clave mediante Secret Service si está disponible. Quedan pendientes el OAuth remoto integrado, el alta guiada de proveedores, los permisos por cliente y la migración de las 56 herramientas al catálogo nativo. |
| QA-012 · Tablas | Se retiraba cualquier espacio o coma. El analizador admite punto decimal, exponente y porcentaje, con separadores de miles solo en grupos de tres dígitos. Los textos ambiguos como `10 3` y `10,3` permanecen texto en las fórmulas. No se infiere la convención regional a partir de una celda. |
| QA-013 · TEXTTOFRONT | El motor acepta `objects: "all"`. El catálogo nativo deja que el motor valide el selector. El validador genérico del puente Python instalado sigue limitado a identificadores en ese campo. |
| QA-014 · MLEDIT | El contrato nativo conserva `tool` como enumeración del motor. El puente Python instalado sigue interpretando ese campo como un identificador hexadecimal. |
| QA-015 · Esferas | El evaluador incorpora seis parches NURBS racionales con aristas compartidas. Se comprueba volumen `4.188,790205 mm³`, área, traslación, reapertura DXF y STL cerrado con orientación consistente. Rotación y escalado generales del sólido quedan fuera de esta fase. |
| QA-016 · Coplanaridad | Las cajas alineadas se resuelven por sus planos exactos. La retícula tiene hasta 27 celdas y genera únicamente caras de frontera. Se comprueban cajas superpuestas, con cara común, separadas, idénticas, unión coplanar escalonada y sustracción interior. Las caras se comparten por arista y la construcción valida la variedad de las envolventes. |
| QA-017 · Measurement | La consulta serializaba el campo persistido; el renderizador mide con los puntos de definición. `properties`, `drawing.inspect` y `entities` devuelven esa medida sin alterar los datos del fichero. Las medidas angulares se expresan en radianes y las longitudes en unidades del dibujo. |
| QA-018 · DIMOVERRIDE | `precision`, `decimals` y `DIMDEC` resuelven al mismo campo. El alias de API se mantiene fuera de la tabla de variables DXF. |
| QA-019 · Estados de capa | Guardar, renombrar, restaurar y borrar comparten la búsqueda por nombre. Se conserva la coincidencia exacta para dibujos antiguos con estados que solo difieren en mayúsculas y se rechaza una coincidencia ambigua. El fallo con nombre idéntico tras el cambio no se reprodujo en el motor local anterior. |
| QA-020 · ZOOM.WINDOW | La variante JSON usaba el modo predeterminado de ZOOM. Ahora fuerza el modo ventana. La prueba enfrenta el resultado con `zoom {mode:"window"}` en un dibujo cuyas extensiones están fuera de la ventana. |
| QA-021 · Estilos visuales | El catálogo ofrece 2D Wireframe, Conceptual, Shaded, Shaded with Edges y Shades of Gray. Wireframe sigue siendo un alias de 2D Wireframe. Los identificadores `shaded_with_edges` y `shades_of_gray` se aceptan. Hidden, Realistic, Sketchy y X-ray devuelven un error explícito. |
| QA-022 · Vistas guardadas | El puente Python excluye `delete` explícitamente. La política nativa con permiso de escritura permite borrar por un único nombre literal. Rechaza comodines y listas. |
| QA-023 · Visibilidad anotativa | El dibujo ya guardaba ANNOALLVISIBLE en la cabecera. La inspección serializaba un valor obsoleto del perfil. Ahora informa del estado del dibujo, que es el que lee el renderizador. |

En una booleana de cajas, una intersección sin volumen produce un resultado vacío en el kernel y el comando devuelve un error sin tocar los operandos. Una unión de cajas separadas conserva dos envolventes. Un contacto por arista o vértice se rechaza cuando produciría una unión no manifold. Las booleanas curvas conservan el evaluador general y pueden rechazar contactos no transversales. Una intersección transversal esfera–caja devolvió una envolvente y 1.470,64 mm³ frente a 1.474,45 mm³ analíticos. El ensayo aislado de desarrollo tardó cerca de 80 s bajo carga de compilación, por encima del plazo de control. La implementación no desplaza operandos.

## Código y arquitectura

- Motor 2D y consulta en `crates/engine/src/cmd/`, preferencias de dibujo en `crates/engine/src/lib.rs` y alias dimensionales en `crates/doc/src/tables.rs`.
- Modelado en `crates/brep/src/{solid,recipe,sphere,box_boolean}.rs` y métricas en `crates/engine/src/cmd/solids.rs`. El cálculo booleano de la ruta MCP conserva el trabajador introducido en QA-001 a QA-006.
- Transporte HTTP local en `crates/mcp/src/gateway/native.rs`, política de comandos en `crates/mcp/src/local_policy.rs` y ciclo de vida, preferencias, interfaz y Secret Service en `apps/cadcraft/src/mcp_panel.rs`, `mcp_credentials.rs` y `main.rs`. El transporte antiguo y el nuevo comparten la cola de control. El nuevo no necesita otro proceso MCP ni un socket TCP de control.
- Pruebas específicas en `crates/engine/tests/qa_phase_two*.rs` y con el fixture dinámico Door en `crates/engine/tests/it/dynamic_grips.rs`. Las pruebas del transporte cubren autenticación, Host, puertos ocupados, revocación y reutilización del puerto. Las de la política comprueban permisos, rechazo de archivos y ejecución única de escrituras.

El transporte nativo es Streamable HTTP local sin sesión de red. El motor conserva el estado del documento. Los comandos permitidos se enumeran explícitamente y las descripciones se leen del registro. La lista se amplía con revisión de efectos, archivos y parámetros. El puente de auditoría tiene una superficie distinta y conserva su protocolo y configuración.

## Auditoría local pendiente

El [inventario de QA local](qa-command-inventory.md) identifica las 151 exclusiones del puente. La consulta autenticada al catálogo remoto anterior al despliegue devolvió 567 entradas y confirmó los 151 identificadores. Los 84 comandos de motor se cruzaron con el registro del CLI. Las otras 67 entradas son de GUI. Los casos con archivos, scripts, portapapeles o diálogos requieren perfiles aislados y fixtures propios. Este inventario no certifica que los 151 comandos hayan pasado pruebas de ejecución.

Los tests del repositorio ya incluyen `blocks.reference.set` y `blocks.reference.grip` sobre el bloque sintético dinámico Door. La prueba nueva conserva el cambio de anchura al rehacer y al reabrir el DXF. Estos comandos siguen sujetos a las políticas del cliente MCP desde el que se quieran probar.

## Trabajo de render separado

Definir primero un canal de profundidad para Hidden. Para Shaded y Shaded with Edges, compartir material, normales y clasificación topológica de aristas entre los backends. Validar grises, transparencia de X-ray y estilos conceptuales con dibujos sintéticos y capturas propias en perspectiva y ortográfica. Añadir Realistic y Sketchy tras establecer iluminación y estabilidad visual. Publicar cada estilo en el catálogo cuando se pueda renderizar y persistir de forma coherente.

## Uso y migración

Seguir [MCP de escritorio](native-mcp.md) para el arranque desde el menú gráfico. Desde la instalación remota actual se conserva el puente OAuth y el puerto de control local solo mientras se necesite esa compatibilidad. Un cliente local puede migrar al servidor integrado. El camino de ChatGPT en la nube sigue requiriendo HTTPS público y OAuth externamente gestionado.

## Verificación de escritorio y transporte

Se lanzó un perfil X11 desechable mediante un archivo `.desktop` con `Terminal=false`. Se usó un proveedor simulado de Secret Service para el arranque con credencial recordada. El servidor apareció en loopback sin `--control` y la comprobación gráfica autenticada consultó el dibujo activo. Desde el panel se comprobó la revocación, el rechazo de la clave anterior, el cierre y reapertura de la aplicación y la desactivación mientras el dibujo seguía abierto. La clave sintética no aparecía en el log. El proveedor real de Secret Service y el empaquetado para cada distribución requieren pruebas en sus plataformas.

| Carga HTTP nativa en Xvfb y llvmpipe durante la compilación | Muestras | p95 |
|---|---:|---:|
| Consultas autenticadas | 1.000 | 125,96 ms |
| Escrituras de puntos | 100 | 143,45 ms |
| Consultas concurrentes desde cuatro clientes | 200 | 134,88 ms |

En esta carga el primer punto tardó 80,81 ms. Hubo cero timeouts. El conteo del dibujo verificó una sola entidad por escritura y el reenvío del mismo identificador se rechazó. El servidor contestó con 401 ante ausencia de credencial o credencial inválida. El renderizado por software y la compilación simultánea superaron el objetivo de p95 de 100 ms en este entorno.

## Regresión de QA-001 a QA-006 en Wayland

La aplicación release se ejecutó en un perfil desechable y pasó `apps/cadcraft/tests/control_load.rs` sin timeouts. Para repetir el ensayo, iniciar el binario con `--control 17990` y ejecutar `AXIAL_QA_PORT=17990 cargo test -p cadcraft --test control_load -- --ignored --nocapture` desde el mismo usuario y directorio de runtime.

| Prueba | Muestras | p95 |
|---|---:|---:|
| Lecturas TCP autenticadas consecutivas | 1.000 | 4,51 ms |
| Escrituras de puntos | 100 | 5,78 ms |
| Alternancia de lecturas y escrituras | 100 | 7,60 ms |
| Ráfagas de cuatro conexiones con cámara activa | 200 | 8,35 ms |
| Conexiones nuevas | 40 | 5,31 ms |
| Cambios de cámara durante la sustracción | 123 | 0,85 ms |
| Consultas repetidas de métricas | 10 | 4,30 ms |

La booleana caja–cilindro de QA-001 a QA-006 tardó 6,30 s y la primera consulta de métricas, 0,44 ms. También se comprobaron el volumen, Undo/Redo y el recuento de entidades después de descartar la respuesta de una escritura. En desarrollo, bajo carga de compilación, la misma sustracción tardó 31,36 s con 579 actualizaciones de cámara y p95 de 9,32 ms.

El proxy FastMCP local, conectado al mismo binario release por el CLI, registró p95 de 10,13 ms en 1.000 lecturas y 36,04 ms en 100 escrituras con proceso CLI nuevo.

Se verificó en el MCP nativo `mledit` con `tool:"av"` sobre una multilínea, `texttofront` con `objects:"all"` y la eliminación de una vista guardada por nombre literal. El puente OAuth de producción respondió a una consulta autenticada del catálogo anterior al despliegue. El flujo nativo remoto y el estado de la migración se detallan en [QA de fase tres MCP](qa-phase-three-mcp.md).

La verificación del árbol publicado con `cargo xtask ci` pasó las siete etapas. Nextest ejecutó 3.149 pruebas con cero fallos y nueve omitidas.
