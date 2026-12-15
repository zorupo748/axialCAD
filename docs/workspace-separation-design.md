# Diseño técnico: Separación de espacios de trabajo (`Dibujo 2D`, `Modelado 3D`, `Electrical`)

## 1. Principio arquitectónico
- **Documento y motor compartidos:** El cambio de espacio de trabajo es estrictamente una vista de interfaz (`crates/ui-egui`). `cadcraft_doc::Drawing`, `cadcraft_engine::Session` y la pila `Undo`/`Redo` permanecen intactos y compartidos entre espacios de trabajo, sin conversiones de entidades ni pérdida de historial.

## 2. Estado y preferencias (`crates/ui-egui`)
- Añadir `WorkspaceMode { Drafting2D, Modeling3D, ElectricalReserved }` en `UiState` (`crates/ui-egui/src/ui_state.rs`), con `Drafting2D` como valor por defecto.
- Persistir `workspace_mode` en `CadApp::prefs_json` (`crates/ui-egui/src/options/mod.rs`), independiente del archivo `.dxf`/`.dwg` y del estado de `docking::Workspace` (paneles).

## 3. Selector de espacio de trabajo (`chrome.rs` y `menus.rs`)
- Conectar el botón existente `(Icon::Workspace, false, "ui.noop", "Workspace Switching")` en `crates/ui-egui/src/chrome.rs:475` a un comando UI `ui.workspace.switch` en `crates/ui-egui/src/menus.rs`:
  - **Dibujo 2D** (`Drafting2D`): activo.
  - **Modelado 3D** (`Modeling3D`): activo.
  - **Electrical** (`ElectricalReserved`): reservado (deshabilitado en el menú con etiqueta de futuro desarrollo).

## 4. Filtrado de Ribbon y paneles (`ribbon.rs` y `docking.rs`)
- **`Drafting2D`:** Muestra pestañas `Home`, `Insert`, `Annotate`, `Parametric`, `View`, `Manage`, `Output`. Oculta pestañas exclusivas de modelado 3D (`Solid`, `Surface`, `Mesh`).
- **`Modeling3D`:** Añade `Solid`, `Surface`, `Mesh` y controles de vista 3D/SCP espacial.
- **`docking.rs`:** Cada `WorkspaceMode` puede recordar su última disposición de paneles (`Layers`, `Properties`) sin alterar el documento ni los comandos registrados en `crates/engine`.
