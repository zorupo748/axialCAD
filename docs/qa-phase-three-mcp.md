# axialCAD · QA de fase tres MCP

**Estado: parcial; QA-011 y el criterio de aceptación de fase tres no están completos.** Esta nota describe el código preparado en esta rama, no una publicación ni una conexión de ChatGPT verificada.

## Arquitectura

El MCP local reutiliza el servidor Streamable HTTP nativo en `127.0.0.1`, la cola de control de la aplicación y el documento activo. La política revisada se encuentra en `crates/mcp/src/command_policy.json`; sus 416 entradas se comprueban contra el registro de comandos del motor. El MCP no crea una instancia separada del motor. Se añadió un supervisor opcional para el cliente OpenAI Secure MCP Tunnel, que reenvía al listener local sin publicar directamente el puerto MCP ni el socket TCP de control.

La ruta del túnel es específica de OpenAI y no implementa un servidor OAuth MCP. Tailscale Funnel, proxies HTTPS genéricos, Protected Resource Metadata, OAuth Authorization Server Metadata, Dynamic Client Registration, PKCE y credenciales/permisos por cliente siguen pendientes.

## Cambios locales de esta rama

- `apps/cadcraft/src/mcp_tunnel.rs`: proceso opcional de túnel, configuración temporal con referencias a secretos, sondeo de disponibilidad y cierre del proceso propiedad de la aplicación.
- `apps/cadcraft/src/mcp_panel.rs`: permisos de edición y operaciones destructivas, selección de carpeta para STL, herramientas de los packs, operación de exportación segura y controles básicos del túnel.
- `apps/cadcraft/src/main.rs`: registro del módulo del túnel.
- `crates/mcp/src/local_policy.rs` y `crates/mcp/src/command_policy.json`: contratos por comando, acceso explícito y verificación de presencia en el registro del motor.
- `crates/mcp/src/control_token.rs`: generación pública de identificadores aleatorios de 256 bits para nombres de salida.
- `crates/ui-egui/src/i18n/es.tsv`: cadenas españolas del panel.
- `docs/native-mcp.md`, `README.md` y este informe: instrucciones y limitaciones.

No se han modificado el puente Python del usuario, sus credenciales, su entorno virtual, Tailscale Funnel ni el conector existente de ChatGPT.

## Funcionalidad preparada

- MCP local desactivado por defecto, con emparejamiento loopback, almacenamiento opcional en Secret Service, arranque automático, comprobación local y revocación.
- Permisos globales de solo lectura por defecto, edición opcional y un interruptor separado para comandos destructivos. No son permisos individuales por cliente.
- `pack_catalog` y ocho herramientas `pack_*`, con 416 contratos revisados y compatibilidad explícita con `TEXTTOFRONT objects: "all"`, `MLEDIT tool: "av"` y eliminación de vistas por nombre literal.
- Exportación STL mediante una herramienta dedicada, disponible tras seleccionar una carpeta existente y habilitar edición. El nombre se valida y se genera dentro de esa carpeta; el comando `export.stl` no se expone directamente en los packs.
- Supervisor opcional del túnel OpenAI. Su clave de ejecución no se guarda en las preferencias públicas; Secret Service es opcional, de modo que sin él la clave solo sirve durante esa sesión.

La superficie del MCP de escritorio llega a 18 herramientas en su configuración más amplia: herramientas estándar de inspección/renderizado, ocho packs, `pack_catalog` y `export_stl`. **No son una migración completa de las 56 herramientas** del puente: las operaciones compuestas específicas de `modeling.py`, `qa_tools.py` y `advanced_tools.py` no se han migrado todas. Los 416 comandos disponibles mediante packs no equivalen a esas 56 herramientas.

## Modelo de seguridad y limitaciones

El listener continúa ligado a loopback. El transporte existente autentica con una clave compartida, valida Host y Origin cuando se envían, limita el cuerpo HTTP y el número de conexiones. Las escrituras requieren `operationId`, con deduplicación en memoria durante la vida del servidor. La configuración de permisos también es compartida por todos los clientes; no hay lista de clientes, concesiones independientes, expiración ni revocación individual.

Los contratos filtran comandos y parámetros, y los comandos nuevos no se admiten automáticamente. La interfaz impide rutas arbitrarias en renderizado y limita la exportación STL a la carpeta seleccionada. No hay revisión automatizada de seguridad para todas las 416 operaciones ni protección persistente contra la reutilización de un `operationId` después de reiniciar axialCAD.

El túnel aún no se ha probado con el binario oficial ni con una cuenta real de OpenAI. No se verificaron la compatibilidad exacta del formato de configuración, la propagación de Host/Origin, el alta del conector de ChatGPT, la pérdida y recuperación de Internet ni el reinicio automático tras un cierre inesperado del proceso. Un cliente hijo huérfano después de un fallo abrupto de axialCAD tampoco se ha probado. El túnel requiere instalación y configuración externa y no sustituye OAuth para un endpoint HTTPS público.

## Pruebas y rendimiento

Verificaciones realizadas en este árbol:

- `cargo check -p cadcraft`: correcto.
- `cargo test -p cadcraft --bin cadcraft mcp_panel`: correcto; incluye permisos, deduplicación local, confinamiento de la carpeta STL y generación de la ruta MCP.
- `cargo test -p cadcraft-mcp local_policy`: correcto; incluye el conteo de 416 reglas, los permisos y las regresiones QA-013, QA-014 y QA-022.
- `cargo xtask ci`: correcto; las siete etapas reportaron éxito (fmt, clippy, tests, i18n, assets, layers y wasm).
- `git diff --check`: correcto.

No se hicieron pruebas en una instalación Linux limpia, lanzador gráfico Fedora, Secret Service real, cliente MCP externo o ChatGPT. Tampoco se realizaron mediciones de rendimiento de fase tres ni la regresión geométrica completa de la solicitud mediante el MCP de escritorio. No se afirma que la conexión remota funcione.

## Configuración y migración sin riesgo

Para probar localmente: abrir **Tools → MCP…**, activar el servidor, elegir permisos mínimos, iniciar y configurar un cliente local con la URL loopback y `Authorization: Bearer <clave>`. Guardar el emparejamiento en Secret Service solo si el almacén está disponible. Para STL, elegir además la carpeta de salida.

Mantener el puente Python y el conector de ChatGPT actuales. Probar primero la conexión nativa local con un dibujo desechable. El túnel OpenAI es solo una prueba separada y requiere su propia configuración/clave; no reutiliza la URL OAuth del puente. Si falla, detener la conexión nueva y volver al puente anterior. No revocar sus credenciales ni desinstalarlo.

## No completado y publicación

Pendiente: OAuth MCP remoto interoperable, proveedores Tailscale Funnel y proxy HTTPS, permisos por cliente, migración de las 56 herramientas, pruebas reales del túnel y ChatGPT, ciclo de vida probado tras fallos, validación de instalación/autostart en Fedora, suite completa, mediciones, procedimiento de migración validado y pruebas independientes de aceptación.

El avance parcial está en el commit `3612e5c` (`feat: extend native MCP with reviewed command packs`). No representa la finalización de la fase ni una aceptación de QA-011. El escenario «Fedora sin terminal → ChatGPT → crear/consultar/exportar STL» **no está verificado ni debe darse por aceptado**.
