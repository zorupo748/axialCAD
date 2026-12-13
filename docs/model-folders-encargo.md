# Encargo: Carpetas virtuales para el listado de modelos (página de Inicio)

- **Estado:** Implementado y verificado con tests unitarios, de integración, `clippy`, `layers` y `wasm` (aceptación visual pendiente).
- **Ámbito:** Independiente de MCP, persistencia de credenciales y tutorial interactivo.

## 1. Situación actual comprobada en el código

- El botón de favoritos (`★` / `☆`) se encuentra en la **página de Inicio** (`crates/ui-egui/src/chrome.rs`, `start_page`), en la sección **Dibujos recientes** (*Recent Drawings*).
  - **Qué hace:** añade o quita la ruta del archivo en `app.ui.pinned_files` (persistido en `prefs_json` bajo `"pinnedFiles"`), resalta la tarjeta/fila con borde de acento y evita que el dibujo desaparezca cuando se supera el límite de `RECENT_FILES = 9`.
  - **Orden vs. filtro:** cambia el **orden** (los fijados aparecen primero, deduplicados) pero **no filtra** por favoritos.
  - **Origen:** añadido en los commits de personalización del repositorio (`fbbc6b6` y `0d0f73c`), no procedente de la base original.
- La pestaña llamada literalmente **Modelos** (*Models*) en **Acerca de axialCAD** (`crates/ui-egui/src/dialogs.rs` + `credits.rs`) es únicamente la tabla estática de créditos de modelos de IA compilada en el binario.
- El listado real de dibujos/modelos del usuario es el catálogo de **Dibujos recientes** de la página de Inicio (`recent_files` + `pinned_files`), que referencia archivos `.dwg`/`.dxf` externos, no entidades internas de un único documento.

## 2. Alcance inicial acordado

- Carpetas virtuales (no directorios del sistema ni grupos geométricos):
  - Crear carpeta con nombre y color.
  - Renombrar y cambiar color.
  - Plegar / desplegar.
  - Mover modelos mediante menú contextual.
  - Arrastrar y soltar con destino claramente indicado.
  - Selección múltiple para mover varios modelos.
  - Quitar un modelo de una carpeta sin borrarlo (pasa a **Sin carpeta**).
  - Eliminar carpeta conservando sus modelos en **Sin carpeta**.
  - Vistas **Todos**, **Favoritos** y **Sin carpeta**.
  - Buscar en todos los modelos y mostrar su carpeta en los resultados.
- Reglas de esta primera versión:
  - Un modelo pertenece como máximo a una carpeta.
  - Favoritos (`pinned_files`) sigue siendo una marca independiente.
  - Sin subcarpetas.
  - El color de carpeta no modifica los colores del dibujo.

## 3. Persistencia propuesta

- Dado que el listado organiza una **biblioteca/catálogo de archivos de dibujo** a nivel de aplicación (no elementos dentro de un único `.dwg`/`.dxf`), la organización se guardará en las **preferencias persistentes de la aplicación** (`CadApp::prefs_json` / `load_prefs`, clave `PREFS_KEY`), junto a `recentFiles` y `pinnedFiles`, manteniendo compatibilidad con configuraciones antiguas.
- **Identificadores estables:** cada entrada de modelo tendrá un ID estable interno asociado a su ruta normalizada para que renombrar un modelo dentro de la app (o actualizar su ruta) conserve su carpeta y estado de favorito sin depender solo del nombre mostrado.
- Pruebas previstas con documentos ficticios (sin tocar dibujos personales): crear, mover, renombrar, eliminar carpeta conservando modelos, selección múltiple, búsqueda y guardar/reabrir.
