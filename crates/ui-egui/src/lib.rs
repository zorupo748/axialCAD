//! The CADCraft egui front end.
//!
//! A thin shell over [`cadcraft_engine::Session`]: panels read engine state and act through
//! commands (`app.run(id, params)`) or the command line (`app.cmdline(text)`). Nothing here owns
//! drawing data. The layout follows the familiar CAD desktop: title and tool bar, file tabs,
//! The drawing area with its command line, Layers and Properties on the
//! right, layout tabs and drafting toggles in the status bar.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod aliasdlg;
pub mod animation;
pub mod autosave;
pub mod bedit;
pub mod browser;
pub mod canvas;
pub mod catalog;
pub mod chrome;
pub mod clipboard;
pub mod closing;
pub mod cmdline;
pub mod context_menu;
pub mod control;
pub mod credits;
pub mod debug_cursor;
pub mod dialogs;
pub mod docking;
pub mod hatchdlg;
pub mod history_bar;
pub mod history_chips;
mod mtext_editor;
mod print3d;
mod print_send;
mod slicers;
pub mod spacemouse;
pub mod start_catalog;
mod text_editor;
// The External References palette.
pub mod xrefs;

pub mod dyngrips;
pub mod dyninput;
pub mod gpu;
pub mod grip_dyn;
pub mod i18n;
pub mod icons;
pub mod layers;
pub mod managers;
pub mod menus;
pub mod opening;
pub mod options;
pub mod palettes;
pub mod parametric;
pub mod perf;
pub mod plotstyles;
pub mod quick;
pub mod render3d;
pub mod ribbon;
pub mod shortcut_menus;
pub mod theme;
pub mod thumbnails;
pub mod viewcube;
pub mod viewcube_model;
pub mod vpscale;

pub mod exchange;

use std::sync::mpsc::Receiver;

use cadcraft_engine::Session;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use control::{ControlRequest, ControlResponse, PendingReply};

/// The host storage key for [`CadApp::prefs_json`].
pub const PREFS_KEY: &str = "cadcraft.prefs";

/// How many recently opened drawings are kept (AutoCAD's default for its file history).
pub const RECENT_FILES: usize = 9;

/// Persisted UI state (serde, so automation can read and set it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceMode {
    #[default]
    Drafting2D,
    Modeling3D,
    ElectricalReserved,
}

impl WorkspaceMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Drafting2D => "Dibujo 2D",
            Self::Modeling3D => "Modelado 3D",
            Self::ElectricalReserved => "Electrical (próximamente)",
        }
    }

    /// The stable preference string persisted by [`CadApp::prefs_json`].
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Drafting2D => "drafting2d",
            Self::Modeling3D => "modeling3d",
            Self::ElectricalReserved => "electrical",
        }
    }

    /// Parse a persisted preference; `None` for unknown or malformed values (the caller keeps the
    /// default). Accepts the serde variant spellings too.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().trim_matches('"').to_ascii_lowercase().as_str() {
            "drafting2d" | "drafting" | "2d" => Some(Self::Drafting2D),
            "modeling3d" | "modeling" | "3d" => Some(Self::Modeling3D),
            "electrical" | "electricalreserved" => Some(Self::ElectricalReserved),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UiState {
    pub workspace_mode: WorkspaceMode,
    /// The ribbon tab to return to when the 2D drafting workspace is re-entered.
    #[serde(skip)]
    pub last_tab_drafting: String,
    /// The ribbon tab to return to when the 3D modeling workspace is re-entered.
    #[serde(skip)]
    pub last_tab_modeling: String,
    /// Visual style remembered for the 2D drafting workspace.
    #[serde(default = "default_visual_style_drafting")]
    pub visual_style_drafting: String,
    /// Visual style remembered for the 3D modeling workspace.
    #[serde(default = "default_visual_style_modeling")]
    pub visual_style_modeling: String,
    #[serde(default = "default_true")]
    pub show_history_bar: bool,
    pub docking: docking::Workspace,

    pub interface_language: i18n::Preference,
    pub show_ribbon: bool,
    pub ribbon_tab: String,
    pub ribbon_collapsed: bool,
    pub show_model_browser: bool,
    /// The Model Browser tree configuration (expanded sections), persisted with the workspace.
    #[serde(default)]
    pub model_browser: browser::BrowserState,
    /// The Model Browser panel width the user chose (0: the default).
    #[serde(default)]
    pub model_browser_width: f32,
    /// The user closed the browser in the modeling workspace; entering 3D modeling then keeps it
    /// closed (the flag clears when the browser is opened again).
    #[serde(default)]
    pub model_browser_hidden_by_user: bool,
    /// The user closed the operation-history bar in the modeling workspace; entering 3D modeling
    /// then keeps it closed (the flag clears when the bar is opened again).
    #[serde(default)]
    pub history_bar_hidden_by_user: bool,
    pub show_palettes: bool,
    pub show_toolbar: bool,
    pub show_file_tabs: bool,
    pub show_status_bar: bool,
    pub show_command_line: bool,
    pub show_viewcube: bool,
    pub show_viewcube_model: bool,
    pub show_ucs_icon: bool,
    pub show_layer_list: bool,
    /// Keep the system cursor visible over the drawing area (a small crosshair at the centre of the
    /// drawn one) instead of hiding it. Screen magnifiers (Windows Magnifier "follow the mouse
    /// pointer"), screen readers, recorders and remote desktops track the system cursor and lose it
    /// when it is hidden. Off by default; `CADCRAFT_SYSTEM_CURSOR=1` turns it on at startup.
    pub system_cursor: bool,
    pub properties_all: bool,
    /// Show an in-window menu bar (platforms without a native menu bar, or on request).
    pub in_window_menu: bool,
    pub start_tab: bool,
    pub dialog: Option<String>,
    pub history_lines: usize,
    /// Interface theme: "system" (follow the OS light/dark appearance), "light" or "dark".
    pub theme: theme::ThemePref,
    /// Animation effects (dialog and menu fades, smoothed scrolling): "system" (follow the OS
    /// setting), "on" or "off".
    pub animations: animation::AnimationPref,
    /// The format Save As suggests for a drawing that has no file yet: "dxf" or "dwg".
    pub save_format: SaveFormat,
    /// The version Save As writes for a drawing that has no file yet ("2000" … "2018"); a
    /// drawing opened from a file keeps that file's version.
    pub save_version: String,
    /// Drawings opened from a path, newest first (File ▸ Open Recent and the Start page).
    pub recent_files: Vec<String>,
    /// Files pinned to the top of the Start page / recents.
    #[serde(default)]
    pub pinned_files: Vec<String>,
    /// Whether the Start page displays drawings as a card grid (true) or list (false).
    #[serde(default = "default_true")]
    pub start_grid_view: bool,
    /// Search filter text for recent files on the Start page.
    #[serde(default)]
    pub start_search: String,
    /// The folder the last APPLOAD file came from: the next pick starts there.
    pub last_lisp_dir: Option<String>,
    /// The folder the last SCRIPT file came from: the next pick starts there.
    pub last_script_dir: Option<String>,
    /// Default folder proposed when saving new drawings.
    #[serde(default)]
    pub default_drawings_dir: Option<String>,
    /// Personal templates folder for template pickers and default template selection.
    #[serde(default)]
    pub default_templates_dir: Option<String>,
    /// Whether CADCraft creates an initial drawing from template at startup without explicit files.
    #[serde(default)]
    pub startup_create_drawing: bool,
    /// A drawing file pending confirmation or warning to move to trash from the Start page.
    #[serde(skip)]
    pub pending_trash: Option<PendingTrash>,
    /// Persistent virtual folder catalog for Start page drawings.
    #[serde(default)]
    pub catalog: catalog::ModelCatalog,
    /// Active filter view on the Start page (`All`, `Favorites`, `Unfiled`).
    #[serde(skip)]
    pub catalog_view: catalog::CatalogView,
    /// Selected catalog entry IDs on the Start page for multi-select actions.
    #[serde(skip)]
    pub selected_model_ids: Vec<String>,
    /// Catalog entry IDs currently being dragged to a folder on the Start page.
    #[serde(skip)]
    pub dragging_models: Vec<String>,
    /// Active create/edit folder modal state on the Start page.
    #[serde(skip)]
    pub folder_dialog: Option<catalog::FolderDialogState>,
}

/// A drawing file pending confirmation or warning to move to trash from the Start page.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingTrash {
    pub path: String,
    pub filename: String,
    pub is_open_in_cadcraft: bool,
    pub error: Option<String>,
}

fn default_true() -> bool {
    true
}

fn default_visual_style_drafting() -> String {
    "2dWireframe".into()
}

fn default_visual_style_modeling() -> String {
    "Shaded with Edges".into()
}

/// A DXF/DWG file version (2000 … 2018).
pub use cadcraft_engine::cmd::file::Version as SaveVersion;

/// The default save format for new drawings, like AutoCAD's Options > Open and Save > "Save as".
/// A drawing opened from a file keeps that file's format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SaveFormat {
    Dxf,
    /// Default save format for new drawings.
    #[default]
    Dwg,
}

impl SaveFormat {
    pub const ALL: [SaveFormat; 2] = [SaveFormat::Dxf, SaveFormat::Dwg];

    /// The file extension, which is also the saved name ("dxf" or "dwg").
    pub fn as_str(self) -> &'static str {
        match self {
            SaveFormat::Dxf => "dxf",
            SaveFormat::Dwg => "dwg",
        }
    }

    pub fn parse(s: &str) -> Option<SaveFormat> {
        SaveFormat::ALL.into_iter().find(|f| f.as_str().eq_ignore_ascii_case(s.trim().trim_start_matches('.')))
    }

    /// The name Save As suggests: a title that already has an extension (a drawing opened from a
    /// file) keeps it; an untitled drawing gets this format's extension.
    pub fn suggested_name(self, title: Option<&str>) -> String {
        match title.map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) if std::path::Path::new(t).extension().is_some() => t.to_owned(),
            Some(t) => format!("{t}.{}", self.as_str()),
            None => format!("Drawing.{}", self.as_str()),
        }
    }
}

impl Default for UiState {
    fn default() -> Self {
        let docking = docking::Workspace::default();
        UiState {
            docking,

            interface_language: i18n::Preference::default(),
            show_ribbon: true,
            ribbon_tab: "Home".into(),
            ribbon_collapsed: false,
            workspace_mode: WorkspaceMode::default(),
            last_tab_drafting: "Home".into(),
            last_tab_modeling: "Modeling3D".into(),
            visual_style_drafting: default_visual_style_drafting(),
            visual_style_modeling: default_visual_style_modeling(),
            show_history_bar: true,
            show_model_browser: false,
            model_browser: browser::BrowserState::default(),
            model_browser_width: 0.0,
            model_browser_hidden_by_user: false,
            history_bar_hidden_by_user: false,
            show_palettes: false,
            show_toolbar: true,
            show_file_tabs: true,
            show_status_bar: true,
            show_command_line: true,
            show_viewcube: true,
            show_viewcube_model: true,
            show_ucs_icon: true,
            show_layer_list: false,
            system_cursor: std::env::var("CADCRAFT_SYSTEM_CURSOR").is_ok_and(|v| !matches!(v.trim(), "" | "0" | "false" | "off")),
            properties_all: true,
            in_window_menu: false,
            start_tab: false,
            dialog: None,
            history_lines: 3,
            theme: theme::ThemePref::default(),
            animations: animation::AnimationPref::default(),
            save_format: SaveFormat::default(),
            save_version: SaveVersion::default().year().to_string(),
            recent_files: Vec::new(),
            pinned_files: Vec::new(),
            start_grid_view: true,
            start_search: String::new(),
            last_lisp_dir: None,
            last_script_dir: None,
            default_drawings_dir: None,
            default_templates_dir: None,
            startup_create_drawing: false,
            pending_trash: None,
            catalog: catalog::ModelCatalog::default(),
            catalog_view: catalog::CatalogView::default(),
            selected_model_ids: Vec::new(),
            dragging_models: Vec::new(),
            folder_dialog: None,
        }
    }
}

/// Kind of native file/folder dialog to open asynchronously.
#[derive(Clone, Debug)]
pub enum FileDialogKind {
    Open,
    Save,
    Template,
    Folder,
    Lisp,
    Script,
}

/// Request parameters for an asynchronous native file/folder dialog.
#[derive(Clone, Debug)]
pub struct FileDialogSpec {
    pub kind: FileDialogKind,
    pub name: String,
    pub dir: Option<String>,
}

/// Host services (file pickers, clipboard) injected by the app so this crate stays portable.
#[derive(Default)]
pub struct Services {
    pub pick_async: Option<Box<dyn Fn(FileDialogSpec, std::sync::mpsc::Sender<Option<String>>)>>,
    pub pick_open: Option<Box<dyn Fn(Option<&str>) -> Option<String>>>,
    pub pick_save: Option<Box<dyn Fn(&str, Option<&str>) -> Option<String>>>,
    pub pick_template: Option<Box<dyn Fn(Option<&str>) -> Option<String>>>,
    pub pick_folder: Option<Box<dyn Fn(Option<&str>) -> Option<String>>>,
    /// Pick a `.lsp` file for APPLOAD, starting in the given folder (empty for the default one).
    /// `None` where there is no native file dialog: the desktop without one asks for the name,
    /// and the web (no file system) says to drop the file (`no_file_system`).
    pub pick_lisp: Option<Box<dyn Fn(&str) -> Option<String>>>,
    /// Pick a `.scr` file for SCRIPT, starting in the given folder (empty for default).
    pub pick_script: Option<Box<dyn Fn(&str) -> Option<String>>>,
    /// Moves a file to the system trash. Returns Ok(()) on success, or Err(message) on failure.
    /// `None` when the platform or host has no trash facility (e.g. web).
    pub trash_file: Option<Box<dyn Fn(&str) -> Result<(), String>>>,
    /// The host has no file system to read a path from (the browser): a dropped file's contents
    /// are what it loads, and APPLOAD says so instead of asking for a name it cannot read.
    pub no_file_system: bool,
    /// Starts a program with its arguments, without a shell and without waiting for it.
    /// `None` where programs can't be started (the web).
    pub launch: Option<Box<dyn Fn(&[String]) -> Result<(), String>>>,
}

pub struct CadApp {
    pub system_languages: Vec<String>,
    /// Whether the operating system shows animations, as the host reads it; `None` when the OS
    /// states nothing or the host cannot ask ([`animation`]).
    pub system_animations: Option<bool>,
    pub session: Session,
    pub ui: UiState,
    /// The interface's own preferences from the Options dialog ([`options`]).
    pub options: options::UiOptions,
    pub services: Services,
    pub canvas: canvas::CanvasState,
    pub browser: browser::BrowserRuntime,
    /// The operation history bar's open details (runtime only).
    pub history_ui: history_bar::HistoryUi,
    /// Desktop HID status and navigation preferences; the web host supplies no HID backend.
    pub spacemouse: spacemouse::State,
    pub cmd: cmdline::CmdLine,
    pub status: Option<(String, f64)>,
    /// Drawings being read on worker threads ([`opening`]).
    pub opening: opening::Opening,
    /// LISP routines queued to run once drawing files finish opening.
    pub pending_lisp: Vec<(String, String)>,
    /// Whether any drawing finished opening successfully while LISP routines were pending.
    pub opened_while_pending: bool,
    pub integrated_titlebar: bool,
    pub product_name: &'static str,
    control_rx: Option<(Receiver<ControlRequest>, control::ControlWake)>,
    #[cfg(not(target_arch = "wasm32"))]
    control_solid: Option<control::SolidJob>,
    #[cfg(not(target_arch = "wasm32"))]
    metrics_jobs: Vec<control::MetricsJob>,
    pending_shots: Vec<(u64, Option<String>, control::ShotReply, f64)>,
    /// Passes that drew the window, for the screenshot deadline.
    painted: std::sync::Arc<std::sync::atomic::AtomicU64>,
    queued_shots: Vec<(u64, f64, u32)>,
    shot_token: u64,
    pub synthetic: Vec<egui::Event>,
    /// Caps the frame rate when presenting without vsync (see [`gpu::FrameCap`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub frame_cap: Option<gpu::FrameCap>,
    /// Language whose interface fonts are installed (`None` until the first frame).
    fonts_language: Option<&'static str>,
    /// The theme last installed into egui (`None` until the first frame).
    shown_theme: Option<egui::Theme>,
    pending_picker: Option<(std::sync::mpsc::Receiver<Option<String>>, Box<dyn FnOnce(&mut CadApp, Option<String>)>)>,
    /// The Export for 3D Printing dialog, while open.
    print3d: Option<print3d::State>,
    /// Where "Print in 3D" sends the file, kept in the profile.
    print_target: print_send::Target,
    /// Whether the last applied theme was handed to egui as the System preference.
    shown_follows_system: bool,
    /// Whether egui was last told to animate (`None` until the first frame).
    shown_animations: Option<bool>,
    /// The interface scale last handed to egui (`None` until the first frame).
    shown_interface_scale: Option<f32>,
    pub frame_ms: f64,
    /// Real frame intervals and GPU figures (`ui_inspect.perf`).
    pub perf: perf::Perf,
    pub quit_requested: bool,
    /// The app may close although drawings have unsaved changes (they were dealt with, or the
    /// quit came from the control channel, which never asks).
    pub quit_confirmed: bool,
    /// A close request waiting for "Save changes?" answers ([`closing`]).
    pub closing: Option<closing::Closing>,
    /// Autosave (desktop; `None` until [`Self::enable_autosave`]).
    pub autosave: Option<cadcraft_engine::autosave::Autosaver>,
    /// Drawing Recovery: autosave files a crashed app left behind.
    pub recovery: autosave::Recovery,
    /// GPU errors and device loss reported by wgpu ([`gpu::GpuFaults`]).
    pub gpu_faults: std::sync::Arc<gpu::GpuFaults>,
    /// The notice shown after one (see [`autosave::gpu_notice`]).
    pub gpu_notice: Option<autosave::GpuNotice>,
    /// The Command Aliases dialog while open ([`aliasdlg`]).
    pub alias_dlg: Option<aliasdlg::AliasDlgState>,
    /// The Hatch and Gradient dialog while open or picking ([`hatchdlg`]).
    pub hatch_dlg: Option<hatchdlg::HatchDlgState>,
    /// The Edit Block Definition dialog ([`bedit`]).
    pub bedit: bedit::State,
    /// Runtime layout and horizontal scroll state of the bottom status bar ([`chrome`]).
    pub status_bar: chrome::StatusBarState,
    pub thumbnail_textures: std::collections::HashMap<String, egui::TextureHandle>,
}

impl CadApp {
    pub fn new(mut session: Session, services: Services) -> Self {
        session.is_interactive_ui = true;
        CadApp {
            system_languages: Vec::new(),
            system_animations: None,
            session,
            ui: UiState::default(),
            options: options::UiOptions::default(),
            services,
            canvas: canvas::CanvasState::default(),
            spacemouse: spacemouse::State::default(),
            cmd: cmdline::CmdLine::default(),
            status: None,
            opening: opening::Opening::default(),
            pending_lisp: Vec::new(),
            opened_while_pending: false,
            integrated_titlebar: false,
            product_name: "axialCAD",
            control_rx: None,
            #[cfg(not(target_arch = "wasm32"))]
            control_solid: None,
            #[cfg(not(target_arch = "wasm32"))]
            metrics_jobs: Vec::new(),
            pending_shots: Vec::new(),
            painted: Default::default(),
            queued_shots: Vec::new(),
            shot_token: 0,
            synthetic: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            frame_cap: None,
            fonts_language: None,
            shown_theme: None,
            pending_picker: None,
            print3d: None,
            print_target: print_send::Target::default(),
            shown_follows_system: false,
            shown_animations: None,
            shown_interface_scale: None,
            frame_ms: 0.0,
            perf: Default::default(),
            quit_requested: false,
            quit_confirmed: false,
            closing: None,
            autosave: None,
            recovery: autosave::Recovery::default(),
            gpu_faults: std::sync::Arc::default(),
            gpu_notice: None,
            alias_dlg: None,
            hatch_dlg: None,
            bedit: bedit::State::default(),
            status_bar: chrome::StatusBarState::default(),
            thumbnail_textures: std::collections::HashMap::new(),
            browser: browser::BrowserRuntime::default(),
            history_ui: history_bar::HistoryUi::default(),
        }
    }

    /// The interface language shown: the chosen one, or English when this computer has no font
    /// for it (Chinese or Korean without a suitable font would be boxes).
    pub fn language(&self) -> &'static str {
        let l = self.ui.interface_language.resolve(&self.system_languages);
        if theme::can_show(l) { l } else { "en" }
    }

    /// Draw the canvas on the GPU with the app's wgpu render state (eframe's
    /// `CreationContext::wgpu_render_state`). Without it the canvas draws on the CPU. `stencil`:
    /// the format of the render pass's stencil buffer when the app asked for one (eframe
    /// `NativeOptions::stencil_buffer`); clipped viewports are clipped with it.
    pub fn set_wgpu(&mut self, rs: &egui_wgpu::RenderState, stencil: Option<egui_wgpu::wgpu::TextureFormat>) {
        self.canvas.gpu = Some(gpu::install(rs, &self.gpu_faults, stencil));
        self.canvas.gpu_device = Some(rs.device.clone());
        let info = rs.adapter.get_info();
        self.canvas.adapter = Some((info.name, format!("{:?}", info.backend)));
    }

    pub fn with_control(mut self, rx: Receiver<ControlRequest>, wake: control::ControlWake) -> Self {
        self.control_rx = Some((rx, wake));
        self
    }

    /// Run a command programmatically (or a UI command).
    pub fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
        if let Some(r) = menus::run_ui_command(self, id, &params) {
            return r;
        }
        let r = self.session.execute(id, &params).map_err(|e| e.to_string());
        if let Ok(v) = &r {
            if id == "qsave" || id == "saveas" || id == "save" {
                let doc_and_path = self.session.state().ok().and_then(|st| st.path.clone().map(|p| (st.doc.clone(), st.view(), p)));
                if let Some((doc, view, p)) = doc_and_path {
                    self.remember_recent(p.clone());
                    crate::thumbnails::update_thumbnail(&doc, Some(view), &p);
                    self.invalidate_thumbnail(&p);
                }
            }
            if let Some(m) = v.get("message").and_then(Value::as_str) {
                for l in m.lines() {
                    self.session.echo(l.to_string());
                }
            }
        }
        if let Err(e) = &r {
            self.session.echo(e.clone());
        }
        r
    }

    /// Start a command as if typed (interactive when it has prompts).
    pub fn start(&mut self, name: &str) {
        if menus::run_ui_command(self, name, &Value::Null).is_some() {
            return;
        }
        if let Err(e) = self.session.start(name) {
            self.session.echo(e.to_string());
        }
    }

    /// Switch the active workspace. Purely visual: the document, entities, layers, selection, UCS,
    /// camera, undo/redo history and the command line are untouched. Each workspace remembers the
    /// ribbon tab it last showed, so repeated switching restores each space's context.
    pub fn set_workspace_mode(&mut self, mode: WorkspaceMode) {
        if self.ui.workspace_mode == mode {
            return;
        }
        match self.ui.workspace_mode {
            WorkspaceMode::Modeling3D => {
                self.ui.last_tab_modeling = self.ui.ribbon_tab.clone();
                self.ui.visual_style_modeling = self.session.settings.vscurrent.clone();
            }
            _ => {
                self.ui.last_tab_drafting = self.ui.ribbon_tab.clone();
                self.ui.visual_style_drafting = self.session.settings.vscurrent.clone();
            }
        }
        let restore = match mode {
            WorkspaceMode::Modeling3D => self.ui.last_tab_modeling.clone(),
            _ => self.ui.last_tab_drafting.clone(),
        };
        if ribbon::tab_visible_in_workspace(&restore, mode) {
            self.ui.ribbon_tab = restore;
        }
        let restore_vs = match mode {
            WorkspaceMode::Modeling3D => self.ui.visual_style_modeling.clone(),
            _ => self.ui.visual_style_drafting.clone(),
        };
        if !restore_vs.trim().is_empty() {
            self.session.settings.vscurrent = restore_vs;
        }
        self.ui.workspace_mode = mode;
        // Entering 3D modeling opens the object browser and the operation-history bar unless the
        // user closed them before (persisted `modelBrowserHiddenByUser` /
        // `historyBarHiddenByUser`); entering 2D drafting closes both: they belong to the
        // modeling space and must never shrink the drafting area. Each hidden flag only clears
        // when its panel is opened again.
        match mode {
            WorkspaceMode::Modeling3D => {
                self.ui.show_model_browser = !self.ui.model_browser_hidden_by_user;
                if self.ui.show_model_browser {
                    self.ui.model_browser_hidden_by_user = false;
                }
                self.ui.show_history_bar = !self.ui.history_bar_hidden_by_user;
                if self.ui.show_history_bar {
                    self.ui.history_bar_hidden_by_user = false;
                }
            }
            _ => {
                self.ui.show_model_browser = false;
                self.ui.show_history_bar = false;
            }
        }
    }

    /// Submit a line of command-line text. A refused line is echoed to the history; the error is
    /// also returned.
    pub fn cmdline(&mut self, text: &str) -> Option<String> {
        if self.session.in_script {
            return None;
        }
        if self.canvas.parallel_plane_warning
            && self.canvas.cursor.is_none()
            && self.session.current_prompt().is_some_and(|prompt| prompt.accept.point)
            && !text.contains([',', '<'])
            && cadcraft_engine::units::parse_distance(text).is_some()
        {
            let error = crate::tl!("A valid cursor position is required for direct distance input.");
            self.session.echo(error);
            return Some(error.to_string());
        }
        if !self.session.prompting() {
            let first = text.split_whitespace().next().unwrap_or("");
            // `cmd {json}` is a programmatic call: the engine runs it with those parameters.
            let json_form = text.trim_start().get(first.len()..).is_some_and(|rest| rest.trim_start().starts_with('{'));
            if !first.is_empty() && !json_form && menus::run_ui_command(self, &first.to_ascii_lowercase(), &Value::Null).is_some() {
                return None;
            }
        }
        let err = self.session.cmdline(text).err();
        if let Some(e) = err {
            let msg = e.to_string();
            self.session.echo(msg.clone());
            return Some(msg);
        }
        let first_word = text.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
        if first_word == "qsave" || first_word == "saveas" || first_word == "save" {
            let doc_and_path = if let Ok(st) = self.session.state()
                && let Some(p) = &st.path
                && !st.is_dirty()
            {
                Some((st.doc.clone(), st.view(), p.clone()))
            } else {
                None
            };
            if let Some((doc, view, p)) = doc_and_path {
                self.remember_recent(p.clone());
                crate::thumbnails::update_thumbnail(&doc, Some(view), &p);
                self.invalidate_thumbnail(&p);
            }
        }
        None
    }

    pub(crate) fn confirm_desktop_command(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        let result = self.session.desktop_confirm(self.control_solid.is_some());
        #[cfg(target_arch = "wasm32")]
        let result = self.session.input(cadcraft_engine::Input::Enter);
        if let Err(error) = result {
            self.session.echo(error.to_string());
        }
    }

    /// The theme the interface shows now (the choice resolved against the OS appearance).
    pub fn shown_theme(&self) -> egui::Theme {
        self.shown_theme.unwrap_or_else(|| self.ui.theme.resolve(None))
    }

    /// Whether the interface shows animation effects now (the choice resolved against the OS
    /// setting).
    pub fn shows_animations(&self) -> bool {
        self.ui.animations.resolve(self.system_animations)
    }

    /// Preferences kept across restarts, as JSON for the host's storage ([`PREFS_KEY`]).
    pub fn prefs_json(&self) -> String {
        let mut prefs = json!({
            "theme": self.ui.theme.as_str(),
            "animations": self.ui.animations.as_str(),
            "interfaceLanguage": self.ui.interface_language.code(),
            "saveFormat": self.ui.save_format.as_str(),
            "saveVersion": self.ui.save_version,
            "workspaceMode": self.ui.workspace_mode.as_str(),
        });
        if self.spacemouse.settings != spacemouse::Settings::default() {
            prefs["spacemouse"] = json!(self.spacemouse.settings);
        }
        let qnew = cadcraft_engine::cmd::file::qnew_template();
        if !qnew.is_empty() {
            prefs["defaultTemplate"] = json!(qnew);
        }
        if !self.ui.recent_files.is_empty() {
            prefs["recentFiles"] = json!(self.ui.recent_files);
        }
        if !self.ui.pinned_files.is_empty() {
            prefs["pinnedFiles"] = json!(self.ui.pinned_files);
        }
        if !self.ui.catalog.is_empty() {
            prefs["modelCatalog"] = self.ui.catalog.to_json_value();
        }
        if !self.ui.start_grid_view {
            prefs["startGridView"] = json!(false);
        }
        if let Some(dir) = &self.ui.last_lisp_dir {
            prefs["lispDir"] = json!(dir);
        }
        if let Some(dir) = &self.ui.default_drawings_dir {
            prefs["drawingsDir"] = json!(dir);
        }
        if let Some(dir) = &self.ui.default_templates_dir {
            prefs["templatesDir"] = json!(dir);
        }
        if !self.ui.show_ribbon {
            prefs["showRibbon"] = json!(false);
        }
        if self.ui.ribbon_tab != "Home" {
            prefs["ribbonTab"] = json!(self.ui.ribbon_tab);
        }
        if self.ui.ribbon_collapsed {
            prefs["ribbonCollapsed"] = json!(true);
        }
        if self.ui.model_browser_hidden_by_user {
            prefs["modelBrowserHiddenByUser"] = json!(true);
        }
        if self.ui.history_bar_hidden_by_user {
            prefs["historyBarHiddenByUser"] = json!(true);
        }
        if self.ui.startup_create_drawing {
            prefs["startupCreateDrawing"] = json!(true);
        }
        prefs.to_string()
    }

    /// Restore preferences saved by [`Self::prefs_json`]; unknown or malformed values are ignored.
    pub fn load_prefs(&mut self, json: &str) {
        let Ok(v) = serde_json::from_str::<Value>(json) else { return };
        if let Some(prefs) = v.get("spacemouse") {
            let _ = self.spacemouse.load_settings(prefs);
        }
        if let Some(t) = v.get("theme").and_then(Value::as_str).and_then(theme::ThemePref::parse) {
            self.ui.theme = t;
        }
        if let Some(a) = v.get("animations").and_then(Value::as_str).and_then(animation::AnimationPref::parse) {
            self.ui.animations = a;
        }
        if let Some(l) = v.get("interfaceLanguage").and_then(Value::as_str).and_then(i18n::Preference::parse) {
            self.ui.interface_language = l;
        }
        if let Some(f) = v.get("saveFormat").and_then(Value::as_str).and_then(SaveFormat::parse) {
            self.ui.save_format = f;
        }
        if let Some(v) = v.get("saveVersion").and_then(Value::as_str).and_then(SaveVersion::parse) {
            self.ui.save_version = v.year().to_string();
        }
        if let Some(tmpl) = v.get("defaultTemplate").and_then(Value::as_str) {
            cadcraft_engine::cmd::file::set_qnew_template(tmpl);
        }
        if let Some(files) = v.get("recentFiles").and_then(Value::as_array) {
            self.ui.recent_files = files.iter().filter_map(Value::as_str).filter(|p| !p.is_empty()).take(RECENT_FILES).map(str::to_string).collect();
        }
        if let Some(pinned) = v.get("pinnedFiles").and_then(Value::as_array) {
            self.ui.pinned_files = pinned.iter().filter_map(Value::as_str).filter(|p| !p.is_empty()).map(str::to_string).collect();
        }
        if let Some(cat) = v.get("modelCatalog") {
            self.ui.catalog = catalog::ModelCatalog::from_json_value(cat);
        }
        self.ui.catalog.seed_from_legacy(&self.ui.pinned_files, &self.ui.recent_files);
        if let Some(grid) = v.get("startGridView").and_then(Value::as_bool) {
            self.ui.start_grid_view = grid;
        }
        if let Some(dir) = v.get("lispDir").and_then(Value::as_str).filter(|d| !d.is_empty()) {
            self.ui.last_lisp_dir = Some(dir.to_string());
        }
        if let Some(dir) = v.get("drawingsDir").and_then(Value::as_str).filter(|d| !d.is_empty()) {
            self.ui.default_drawings_dir = Some(dir.to_string());
        }
        if let Some(dir) = v.get("templatesDir").and_then(Value::as_str).filter(|d| !d.is_empty()) {
            self.ui.default_templates_dir = Some(dir.to_string());
        }
        if let Some(vs) = v.get("visualStyleDrafting").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
            self.ui.visual_style_drafting = vs.to_string();
            if self.ui.workspace_mode != WorkspaceMode::Modeling3D {
                self.session.settings.vscurrent = vs.to_string();
            }
        }
        if let Some(vs) = v.get("visualStyleModeling").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
            self.ui.visual_style_modeling = vs.to_string();
            if self.ui.workspace_mode == WorkspaceMode::Modeling3D {
                self.session.settings.vscurrent = vs.to_string();
            }
        }
        if let Some(r) = v.get("showRibbon").and_then(Value::as_bool) {
            self.ui.show_ribbon = r;
        }
        if let Some(t) = v.get("ribbonTab").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            self.ui.ribbon_tab = t.to_string();
        }
        if let Some(c) = v.get("ribbonCollapsed").and_then(Value::as_bool) {
            self.ui.ribbon_collapsed = c;
        }
        if let Some(s) = v.get("startupCreateDrawing").and_then(Value::as_bool) {
            self.ui.startup_create_drawing = s;
        }
        // Panel visibility choices, read before the workspace mode is applied below: entering
        // the modeling workspace derives each panel's visibility from these flags.
        if let Some(h) = v.get("modelBrowserHiddenByUser").and_then(Value::as_bool) {
            self.ui.model_browser_hidden_by_user = h;
        }
        if let Some(h) = v.get("historyBarHiddenByUser").and_then(Value::as_bool) {
            self.ui.history_bar_hidden_by_user = h;
        }
        // The reserved Electrical workspace never comes back as the active one: it is not
        // selectable yet, so a stale or hand-edited preference falls back to 2D drafting.
        if let Some(m) = v.get("workspaceMode").and_then(Value::as_str).and_then(WorkspaceMode::parse)
            && m != WorkspaceMode::ElectricalReserved
        {
            self.set_workspace_mode(m);
        }
    }

    pub fn set_status(&mut self, s: impl Into<String>) {
        self.status = Some((s.into(), now_ms()));
    }

    /// Open the drawing at `path`. Natively the file is read on a worker thread while an
    /// "Opening ..." card shows ([`opening`]); [`Self::finish_opening`] adds it when ready. On the
    /// web it opens at once.
    pub fn open_path(&mut self, path: &str) {
        // A script file (.scr): loaded as SCRIPT loads it.
        if is_script_file(path) {
            self.load_script(path);
            return;
        }
        // A LISP file (dropped on the window): loaded as APPLOAD loads it.
        if is_lisp_file(path) {
            match cadcraft_engine::lisp::builtins::read_text_file(path) {
                Some(text) => self.load_lisp(path, &text),
                None => self.open_failed(format!("APPLOAD: can't read {path}")),
            }
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.opening.start(path);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let r = self.run("open", json!({ "path": path }));
            self.opened(r);
        }
    }

    /// Open one or more files. When drawings and LISP files are opened together, drawings
    /// start opening first so LISP routines do not create a blank drawing and run safely once
    /// a drawing is open.
    pub fn open_paths(&mut self, paths: &[impl AsRef<str>]) {
        let (scripts, other): (Vec<_>, Vec<_>) = paths.iter().partition(|p| is_script_file(p.as_ref()));
        let (lisp, drawings): (Vec<_>, Vec<_>) = other.into_iter().partition(|p| is_lisp_file(p.as_ref()));
        for d in drawings {
            self.open_path(d.as_ref());
        }
        for l in lisp {
            self.open_path(l.as_ref());
        }
        for s in scripts {
            self.open_path(s.as_ref());
        }
    }

    /// Add the files whose background read has finished; report the ones that failed as a failed
    /// OPEN is reported. Called every frame.
    pub fn finish_opening(&mut self) {
        for (_, outcome) in self.opening.poll() {
            let r = match outcome {
                Ok(f) => self.session.finish_open(f).map_err(|e| e.to_string()),
                Err(e) => Err(e),
            };
            if r.is_ok() && !self.pending_lisp.is_empty() {
                self.opened_while_pending = true;
            }
            if let Err(e) = &r {
                self.session.echo(e.clone());
            }
            self.opened(r);
        }
        self.drain_pending_lisp();
    }

    /// Execute or report LISP files that were queued while drawings were opening in the background.
    fn drain_pending_lisp(&mut self) {
        if self.pending_lisp.is_empty() {
            self.opened_while_pending = false;
            return;
        }
        if self.opening.busy() {
            return;
        }
        let pending = std::mem::take(&mut self.pending_lisp);
        if self.opened_while_pending && !self.session.docs.is_empty() {
            self.opened_while_pending = false;
            for (name, text) in pending {
                if let Err(e) = self.session.lisp_load(&name, &text, false) {
                    self.session.echo(e.to_string());
                }
            }
        } else {
            self.opened_while_pending = false;
            for (name, _) in pending {
                let msg = format!("APPLOAD: {name} could not be loaded because no drawing was opened");
                self.session.echo(msg.clone());
                self.set_status(msg);
            }
        }
    }

    /// Load a LISP file: its routine runs and may wait for the user (APPLOAD typed or from the
    /// menu runs this way too).
    fn load_lisp(&mut self, name: &str, text: &str) {
        if self.opening.busy() {
            self.pending_lisp.push((name.to_string(), text.to_string()));
            return;
        }
        if self.session.docs.is_empty() {
            let metric = self.session.settings.measureinit;
            self.session.new_drawing(metric);
            self.ui.start_tab = false;
        }
        if let Err(e) = self.session.lisp_load(name, text, false) {
            self.session.echo(e.to_string());
        }
    }

    /// Whether a script is currently running.
    pub fn is_running_script(&self) -> bool {
        self.session.in_script
    }

    /// Readout for the active script for the status bar.
    pub fn script_status(&self) -> Option<String> {
        self.session.script_runner.as_ref().map(|r| {
            let cur = (r.index + 1).min(r.lines.len());
            let total = r.lines.len();
            format!("Running script: {} (line {cur}/{total})... Press Esc to cancel", r.name)
        })
    }

    /// Load and start executing a script file (.scr).
    pub fn load_script(&mut self, path: &str) {
        if self.session.in_script {
            let msg = "A script is already running; nested scripts are not supported.";
            self.session.echo(msg.to_string());
            self.set_status(msg);
            return;
        }
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                let msg = format!("SCRIPT: cannot read file '{path}': {e}");
                self.session.echo(msg.clone());
                self.set_status(msg);
                return;
            }
        };
        let text = match cadcraft_engine::cmd::file::decode_script_bytes(&bytes) {
            Ok(t) => t,
            Err(e) => {
                let msg = format!("SCRIPT: '{path}': {e}");
                self.session.echo(msg.clone());
                self.set_status(msg);
                return;
            }
        };
        if self.session.running.is_some() {
            self.session.cancel();
        }
        self.cmd.buffer.clear();
        self.cmd.dyn_active_field = None;
        if let Err(e) = self.session.start_script_file(path, &text) {
            let msg = format!("SCRIPT: {e}");
            self.session.echo(msg.clone());
            self.set_status(msg);
        }
    }

    /// Cancel the active script execution.
    pub fn cancel_active_script(&mut self) {
        if let Some(cadcraft_engine::ScriptStep::Cancelled { line, total }) = self.session.cancel_script() {
            let msg = format!("Script cancelled by user at line {line}/{total} (partial changes may have been applied)");
            self.session.echo(msg.clone());
            self.set_status(msg);
        }
    }

    /// The largest file [`Self::open_bytes`] opens. A drawing opened from its contents (the
    /// browser, where files have no path) is held in memory several times over while it is decoded,
    /// so it is capped below the DWG reader's own limit instead of running out of memory.
    pub const MAX_OPEN_BYTES: u64 = 256 << 20;

    /// Why a `len`-byte file called `name` is too large for [`Self::open_bytes`], if it is.
    pub fn open_size_error(name: &str, len: u64) -> Option<String> {
        (len > Self::MAX_OPEN_BYTES).then(|| {
            format!(
                "Open: {name} is {:.1} MB, larger than the {} MB axialCAD opens in the browser",
                len as f64 / 1048576.0,
                Self::MAX_OPEN_BYTES >> 20
            )
        })
    }

    /// Open a drawing from its contents where there is no path to open (on the web: the file
    /// picker, a dropped file). Runs OPEN with `{data, name}` as [`Self::open_path`] runs it with
    /// `{path}`; failures show on the command line and in the status bar.
    pub fn open_bytes(&mut self, name: &str, bytes: &[u8]) {
        if let Some(e) = Self::open_size_error(name, bytes.len() as u64) {
            return self.open_failed(e);
        }
        if is_lisp_file(name) {
            return self.load_lisp(name, &String::from_utf8_lossy(bytes));
        }
        let data = cadcraft_engine::cmd::file::base64_encode(bytes);
        let r = self.run("open", json!({ "data": data, "name": name }));
        self.opened(r);
    }

    /// Report a file that could not be opened before OPEN ran (unreadable, too large) as a failed
    /// OPEN is reported: on the command line and in the status bar.
    pub fn open_failed(&mut self, e: impl Into<String>) {
        let e = e.into();
        self.session.echo(e.clone());
        self.set_status(e);
    }

    fn opened(&mut self, r: Result<Value, String>) {
        match r {
            Err(e) => self.set_status(e),
            Ok(v) => {
                self.ui.start_tab = false;
                self.canvas.zoom_pending = true;
                let doc_idx = v.get("index").and_then(Value::as_u64).and_then(|i| usize::try_from(i).ok());
                let saved_path = if let Some(i) = doc_idx
                    && let Some(d) = self.session.docs.get(i)
                    && let Some(p) = &d.path
                {
                    crate::thumbnails::update_thumbnail(d.drawing(), Some(d.view()), p);
                    Some(p.clone())
                } else {
                    None
                };
                if let Some(path) = saved_path {
                    self.remember_recent(path.clone());
                    self.invalidate_thumbnail(&path);
                }
                // A partial read (DWG records left out) shows in the status bar too, not only on
                // the command line.
                if let Some(w) = v.get("warnings").and_then(Value::as_array).and_then(|w| w.first()).and_then(Value::as_str) {
                    self.set_status(w.to_string());
                }
                // A dynamic block's own drawing: ask whether to open it in the Block Editor.
                if self.session.state().is_ok_and(|st| cadcraft_engine::blockedit::has_authoring_elements(&st.doc)) {
                    self.ui.dialog = Some("authoring".into());
                }
            }
        }
    }

    /// Put `path` first in File ▸ Open Recent and on the Start page, and register it in the catalog.
    pub fn remember_recent(&mut self, path: String) {
        self.ui.catalog.ensure_entry(&path);
        let recent = &mut self.ui.recent_files;
        recent.retain(|p| *p != path);
        recent.insert(0, path);
        recent.truncate(RECENT_FILES);
    }

    /// Remove `path` from recents, pinned files, and the Start page catalog (never deletes from disk).
    pub fn forget_recent(&mut self, path: &str) {
        self.ui.recent_files.retain(|p| p != path && !crate::thumbnails::is_same_file(p, path));
        self.ui.pinned_files.retain(|p| p != path && !crate::thumbnails::is_same_file(p, path));
        self.ui.catalog.remove_by_path(path);
        self.ui.selected_model_ids.retain(|id| self.ui.catalog.entry_by_id(id).is_some());
        self.thumbnail_textures.retain(|p, _| p != path && !crate::thumbnails::is_same_file(p, path));
    }

    /// Add `path` explicitly to the Start page catalog (into `folder_id` or Unfiled) without opening it.
    pub fn catalog_add_drawing(&mut self, path: &str, folder_id: Option<&str>) -> String {
        self.ui.catalog.add_to_folder(path, folder_id)
    }

    /// Remove `entry_ids` from the Start page catalog (and recents/pinned), never deleting files from disk.
    pub fn catalog_remove_entries(&mut self, entry_ids: &[String]) {
        let removed_paths = self.ui.catalog.remove_entries(entry_ids);
        for path in &removed_paths {
            self.ui.recent_files.retain(|p| p != path && !crate::thumbnails::is_same_file(p, path));
            self.ui.pinned_files.retain(|p| p != path && !crate::thumbnails::is_same_file(p, path));
            self.thumbnail_textures.retain(|p, _| p != path && !crate::thumbnails::is_same_file(p, path));
        }
        self.ui.selected_model_ids.retain(|id| !entry_ids.contains(id));
    }

    /// Relocate a missing catalog entry to `new_path`, preserving its stable ID, folder, and favorite state.
    pub fn catalog_relocate_entry(&mut self, entry_id: &str, new_path: &str) -> bool {
        let Some(old_path) = self.ui.catalog.relocate_entry(entry_id, new_path) else {
            return false;
        };
        let new_str = new_path.trim().to_string();
        for p in &mut self.ui.pinned_files {
            if *p == old_path || crate::thumbnails::is_same_file(p, &old_path) {
                *p = new_str.clone();
            }
        }
        // Deduplicate pinned_files while preserving order.
        let mut seen_pin = std::collections::HashSet::new();
        self.ui.pinned_files.retain(|p| seen_pin.insert(p.clone()));

        for p in &mut self.ui.recent_files {
            if *p == old_path || crate::thumbnails::is_same_file(p, &old_path) {
                *p = new_str.clone();
            }
        }
        let mut seen_rec = std::collections::HashSet::new();
        self.ui.recent_files.retain(|p| seen_rec.insert(p.clone()));

        self.thumbnail_textures.remove(&old_path);
        self.thumbnail_textures.remove(&new_str);
        true
    }

    /// Invalidate in-memory texture handle for `path` after thumbnail PNG update.
    pub fn invalidate_thumbnail(&mut self, path: &str) {
        self.thumbnail_textures.remove(path);
    }

    /// Prune in-memory texture cache to prevent unbounded growth.
    pub fn prune_thumbnail_textures(&mut self) {
        const MAX_TEXTURES: usize = 32;
        if self.thumbnail_textures.len() > MAX_TEXTURES {
            self.thumbnail_textures
                .retain(|p, _| self.ui.pinned_files.contains(p) || self.ui.recent_files.contains(p) || self.ui.catalog.entry_by_path(p).is_some());
        }
    }

    /// Toggle pin state for `path`.
    pub fn toggle_pinned(&mut self, path: &str) {
        if let Some(pos) = self.ui.pinned_files.iter().position(|p| p == path) {
            self.ui.pinned_files.remove(pos);
        } else {
            self.ui.pinned_files.push(path.to_string());
        }
    }

    /// Per-frame logic before layout.
    pub fn logic(&mut self, ctx: &egui::Context) {
        // A long LISP routine runs a slice per frame, so the window stays live (and Esc stops it).
        self.session.lisp_tick();
        if self.session.lisp_busy() {
            ctx.request_repaint();
        }
        // An active script runs a bounded slice per frame, so the window stays live (and Esc stops it).
        if self.session.in_script {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.cancel_active_script();
                ctx.request_repaint();
            } else {
                let t0 = std::time::Instant::now();
                let max_lines_per_frame = 25;
                let mut lines_executed = 0;
                while self.session.in_script && lines_executed < max_lines_per_frame && t0.elapsed() < std::time::Duration::from_millis(5) {
                    lines_executed += 1;
                    let file_name = self.session.script_runner.as_ref().map(|r| r.name.clone()).unwrap_or_else(|| "<script>".into());
                    match self.session.step_script() {
                        cadcraft_engine::ScriptStep::Progress { .. } => {
                            if self.session.lisp_running() {
                                break;
                            }
                        }
                        cadcraft_engine::ScriptStep::Done { total } => {
                            let msg = format!("Script '{file_name}' completed successfully ({total} lines).");
                            self.session.echo(msg.clone());
                            self.set_status(msg);
                            break;
                        }
                        cadcraft_engine::ScriptStep::EofPending { line, total: _, command } => {
                            let msg = format!(
                                "Script '{file_name}' ended at EOF with command '{command}' awaiting input at line {line} (partial changes may have been applied)"
                            );
                            self.session.echo(msg.clone());
                            self.set_status(msg);
                            break;
                        }
                        cadcraft_engine::ScriptStep::Error { line, total: _, line_text, error } => {
                            let msg =
                                format!("Script '{file_name}' error at line {line}: '{line_text}' — {error} (partial changes may have been applied)");
                            self.session.echo(msg.clone());
                            self.set_status(msg);
                            break;
                        }
                        cadcraft_engine::ScriptStep::Cancelled { line, total } => {
                            let msg = format!("Script '{file_name}' cancelled at line {line}/{total} (partial changes may have been applied)");
                            self.session.echo(msg.clone());
                            self.set_status(msg);
                            break;
                        }
                    }
                }
                if self.session.in_script {
                    ctx.request_repaint();
                }
            }
        }
        // Closing the window (title bar, File ▸ Exit, Cmd+Q) releases any active cursor capture
        // and with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested()) {
            canvas::release_virtual_nav_mode(ctx, &mut self.canvas, true);
            if self.request_quit() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        let language = self.language();
        if self.fonts_language != Some(language) {
            theme::install_fonts(ctx, language);
            self.fonts_language = Some(language);
        }
        // Resolved every frame, so a System choice follows the OS appearance live (winit and the
        // browser report changes as input); the saved choice itself never changes here.
        let shown = self.ui.theme.resolve(ctx.system_theme());
        theme::set_active(shown);
        theme::set_canvas(self.options.canvas());
        let follows_system = self.ui.theme == theme::ThemePref::System;
        if self.shown_theme != Some(shown) || self.shown_follows_system != follows_system {
            theme::apply(ctx, shown, follows_system);
            self.shown_theme = Some(shown);
            self.shown_follows_system = follows_system;
        }
        // Resolved every frame too, so a System choice follows the OS setting live.
        let animate = self.shows_animations();
        if self.shown_animations != Some(animate) {
            animation::apply(ctx, animate);
            self.shown_animations = Some(animate);
        }
        if !animate {
            animation::unsmooth_scroll(ctx);
        }
        // Applied only when the saved scale changes, so egui's own keyboard zoom keeps working
        // within a session (and is never saved).
        let scale = self.options.interface_scale;
        if self.shown_interface_scale != Some(scale) {
            ctx.set_zoom_factor(scale);
            self.shown_interface_scale = Some(scale);
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.finish_solid(ctx.input(|input| input.key_pressed(egui::Key::Escape)));
        self.drain_control(ctx);
        self.finish_opening();
        self.opening.show(ctx);
        if !self.synthetic.is_empty() {
            ctx.request_repaint();
        }
        self.collect_screenshots(ctx);
        self.issue_screenshots(ctx);
        self.gpu_fault_tick(ctx);
        managers::plot_window_resume(self, ctx);
        hatchdlg::resume(self);
        exchange::resume_save_picker(self);
        self.autosave_tick(ctx);
        menus::shortcuts(self, ctx);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dropped: Vec<String> = ctx
                .input(|i| i.raw.dropped_files.clone())
                .into_iter()
                .filter_map(|f| {
                    let p = f.path().to_string_lossy().to_string();
                    if p.is_empty() { None } else { Some(p) }
                })
                .collect();
            if !dropped.is_empty() {
                self.open_paths(&dropped);
            }
        }
    }

    /// Wait for the frame cap (if any), then inject synthetic events (one pointer event per frame).
    pub fn raw_input_hook(&mut self, raw: &mut egui::RawInput) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(cap) = &mut self.frame_cap {
            cap.wait();
        }
        if self.synthetic.is_empty() {
            return;
        }
        let n = match self.synthetic.first() {
            Some(egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. }) => 1,
            _ => self.synthetic.iter().position(|e| matches!(e, egui::Event::Key { pressed: false, .. })).map_or(self.synthetic.len(), |i| i + 1),
        };
        if let Some(egui::Event::PointerMoved(p) | egui::Event::PointerButton { pos: p, .. }) = self.synthetic.first() {
            raw.events.push(egui::Event::PointerMoved(*p));
        }
        // A synthetic click holds its Shift/Ctrl (Shift+click a grip); the next move lets go.
        match self.synthetic.first() {
            Some(egui::Event::PointerButton { modifiers, .. }) => raw.events.push(egui::Event::ModifiersChanged(*modifiers)),
            Some(egui::Event::PointerMoved(_)) => raw.events.push(egui::Event::ModifiersChanged(egui::Modifiers::default())),
            _ => {}
        }
        let n = n.min(self.synthetic.len());
        raw.events.extend(self.synthetic.drain(..n));
    }

    /// Lay out the whole window.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.painted.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.perf.frame(&self.canvas.gpu_stats, self.frame_ms);
        if self.perf.advance(&mut self.session, self.canvas.mesh3d_rebuilds) {
            ui.ctx().request_repaint();
        }
        self.canvas.pass_debug = self.perf.debug();
        i18n::with_language(self.language(), || self.draw(ui));
        self.perf.set_continuous(ui.ctx().has_requested_repaint());
    }

    /// Open a native file/folder dialog without blocking the UI event loop when `services.pick_async` is set.
    /// Falls back to synchronous `services.pick_*` in headless tests.
    pub(crate) fn pick_file_async(&mut self, spec: FileDialogSpec, on_done: impl FnOnce(&mut CadApp, Option<String>) + 'static) {
        if self.pending_picker.is_some() {
            self.set_status("A file dialog is already open.");
            return;
        }
        if let Some(spawn_fn) = self.services.pick_async.as_ref() {
            let (tx, rx) = std::sync::mpsc::channel();
            spawn_fn(spec, tx);
            self.pending_picker = Some((rx, Box::new(on_done)));
            return;
        }
        let res = match spec.kind {
            FileDialogKind::Open => self.services.pick_open.as_ref().and_then(|f| f(spec.dir.as_deref())),
            FileDialogKind::Save => self.services.pick_save.as_ref().and_then(|f| f(&spec.name, spec.dir.as_deref())),
            FileDialogKind::Template => self
                .services
                .pick_template
                .as_ref()
                .and_then(|f| f(spec.dir.as_deref()))
                .or_else(|| self.services.pick_open.as_ref().and_then(|f| f(spec.dir.as_deref()))),
            FileDialogKind::Folder => self.services.pick_folder.as_ref().and_then(|f| f(spec.dir.as_deref())),
            FileDialogKind::Lisp => self.services.pick_lisp.as_ref().and_then(|f| f(spec.dir.as_deref().unwrap_or(""))),
            FileDialogKind::Script => self.services.pick_script.as_ref().and_then(|f| f(spec.dir.as_deref().unwrap_or(""))),
        };
        on_done(self, res);
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        if let Some((rx, cb)) = self.pending_picker.take() {
            match rx.try_recv() {
                Ok(res) => cb(self, res),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.pending_picker = Some((rx, cb));
                }
                // The dialog could not be shown: the same as cancelling it.
                Err(std::sync::mpsc::TryRecvError::Disconnected) => cb(self, None),
            }
        }
        let t0 = now_ms();
        control::begin_frame(ui.ctx());
        let t = theme::Tokens::get();
        chrome::title_and_toolbar(self, ui);
        if self.ui.in_window_menu {
            menus::menu_bar(self, ui);
        }
        let has_doc = !self.session.docs.is_empty() && !self.ui.start_tab;
        if self.ui.show_ribbon && has_doc {
            ribbon::show(self, ui);
        }
        if self.ui.show_status_bar {
            chrome::status_bar(self, ui);
        }
        if self.ui.show_file_tabs {
            chrome::file_tabs(self, ui);
        }
        // The object browser and the operation-history bar belong to the 3D modeling workspace;
        // the 2D drafting space keeps its own layout untouched. Each panel follows its own
        // visibility flag, so hiding one never hides the other.
        if has_doc && self.ui.workspace_mode == WorkspaceMode::Modeling3D {
            if self.ui.show_history_bar {
                history_bar::show(self, ui);
            }
            if self.ui.show_model_browser {
                browser::show(self, ui);
            }
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |ui| {
            if has_doc {
                docking::show(self, ui);
            } else {
                canvas::release_virtual_nav_mode(ui.ctx(), &mut self.canvas, true);
                chrome::start_page(self, ui);
            }
        });
        dialogs::show(self, ui.ctx());
        palettes::patterns::prompt_picker(self, ui.ctx());
        closing::prompt(self, ui.ctx());
        autosave::show(self, ui.ctx());
        autosave::gpu_notice(self, ui.ctx());
        if self.canvas.virtual_nav.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::CursorVisible(false));
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.start_desktop_solid(ui.ctx());
            self.show_solid_progress(ui.ctx());
        }
        self.frame_ms = now_ms() - t0;
    }

    fn drain_control(&mut self, ctx: &egui::Context) {
        let Some((rx, wake)) = self.control_rx.take() else { return };
        #[cfg(not(target_arch = "wasm32"))]
        let started = std::time::Instant::now();
        const MAX_REQUESTS_PER_FRAME: usize = 16;
        for index in 0..MAX_REQUESTS_PER_FRAME {
            #[cfg(not(target_arch = "wasm32"))]
            if index != 0 && started.elapsed() >= std::time::Duration::from_millis(4) {
                wake();
                break;
            }
            let Ok(req) = rx.try_recv() else { break };
            if index + 1 == MAX_REQUESTS_PER_FRAME {
                wake();
            }
            // Timed out while queued: the client was told it did not run (#345).
            if !req.begin() {
                continue;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if control::start_solid(self, &wake, &req) {
                continue;
            }
            let reply = req.reply.clone();
            match control::handle(self, ctx, &req) {
                control::Outcome::Done(v) => {
                    let _ = reply.send(v);
                }
                control::Outcome::Screenshot { path } => {
                    self.shot_token += 1;
                    let token = self.shot_token;
                    self.queued_shots.push((token, now_ms() + 120.0, 0));
                    let reply = control::ShotReply::new(reply);
                    #[cfg(not(target_arch = "wasm32"))]
                    reply.watch(self.painted.clone());
                    self.pending_shots.push((token, path, reply, now_ms() + 8000.0));
                }
            }
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        self.control_rx = Some((rx, wake));
    }

    fn issue_screenshots(&mut self, ctx: &egui::Context) {
        let now = now_ms();
        // Wait for a background rebuild for the current view, so the shot shows the drawing at
        // that view, but not past the reply's deadline.
        let building = self.canvas.building();
        self.queued_shots.retain_mut(|(token, at, frames)| {
            *frames += 1;
            if now >= *at && *frames >= 3 && (!building || now >= *at + SHOT_REBUILD_WAIT_MS) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(*token)));
                false
            } else {
                true
            }
        });
        if !self.queued_shots.is_empty() || !self.pending_shots.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }

    fn collect_screenshots(&mut self, ctx: &egui::Context) {
        if self.pending_shots.is_empty() {
            return;
        }
        let events: Vec<_> = ctx.input(|i| {
            i.raw
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Screenshot { user_data, image, .. } => {
                        let token = user_data.data.as_ref().and_then(|d| d.downcast_ref::<u64>()).copied()?;
                        Some((token, image.clone()))
                    }
                    _ => None,
                })
                .collect()
        });
        for (token, image) in events {
            if let Some(i) = self.pending_shots.iter().position(|(t, ..)| *t == token) {
                let (_, path, reply, _) = self.pending_shots.remove(i);
                if reply.waiting() {
                    reply.send(control::save_screenshot(&image, path.as_deref()));
                }
            }
        }
        let now = now_ms();
        self.pending_shots.retain(|(_, _, reply, deadline)| {
            if now >= *deadline {
                reply.refuse();
            }
            reply.waiting()
        });
        // Shots that were refused need not be asked of the window any more.
        let pending = &self.pending_shots;
        self.queued_shots.retain(|(token, ..)| pending.iter().any(|(t, ..)| t == token));
    }
}

/// How long a control-channel screenshot waits for a background rebuild before it is taken
/// anyway (the reply itself times out after 8 s).
const SHOT_REBUILD_WAIT_MS: f64 = 6000.0;

pub fn now_ms() -> f64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
    }
    #[cfg(target_arch = "wasm32")]
    {
        0.0
    }
}

/// A LISP source file, by its name.
pub fn is_lisp_file(name: &str) -> bool {
    std::path::Path::new(name).extension().is_some_and(|e| e.eq_ignore_ascii_case("lsp"))
}

/// A script (.scr) file, by its name.
pub fn is_script_file(name: &str) -> bool {
    std::path::Path::new(name).extension().is_some_and(|e| e.eq_ignore_ascii_case("scr"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use theme::{ThemePref, Tokens};

    fn app() -> CadApp {
        CadApp::new(Session::empty(), Services::default())
    }

    /// One frame of `logic` with the OS reporting `system` as its appearance.
    fn frame(app: &mut CadApp, ctx: &egui::Context, system: Option<egui::Theme>) {
        let raw = egui::RawInput { system_theme: system, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| app.logic(ui.ctx()));
        out.textures_delta.clear();
    }

    #[test]
    fn workspace_mode_persists_across_restart() {
        let mut a = app();
        assert_eq!(a.ui.workspace_mode, WorkspaceMode::Drafting2D, "2D drafting is the default workspace");
        let v = a.run("ui.workspace.modeling3d", json!({})).expect("the switch command runs");
        assert_eq!(v.get("workspace").and_then(|w| w.as_str()).and_then(WorkspaceMode::parse), Some(WorkspaceMode::Modeling3D));
        assert_eq!(a.ui.workspace_mode, WorkspaceMode::Modeling3D);
        // Saved by the host storage and restored on the next run.
        let saved = a.prefs_json();
        assert!(saved.contains(r#""workspaceMode":"modeling3d""#), "the preference is persisted: {saved}");
        let mut b = app();
        b.load_prefs(&saved);
        assert_eq!(b.ui.workspace_mode, WorkspaceMode::Modeling3D, "the workspace survives a restart");
        // The reserved Electrical workspace never comes back as the active one.
        let mut c = app();
        c.load_prefs(r#"{ "workspaceMode": "electrical" }"#);
        assert_eq!(c.ui.workspace_mode, WorkspaceMode::Drafting2D);
        // Unknown or malformed values are ignored.
        let mut d = app();
        d.load_prefs(r#"{ "workspaceMode": "sepia" }"#);
        d.load_prefs("not json");
        assert_eq!(d.ui.workspace_mode, WorkspaceMode::Drafting2D);
    }

    #[test]
    fn workspace_switch_rejects_the_reserved_electrical_space() {
        let mut a = app();
        assert!(a.run("ui.workspace.switch", json!({ "mode": "electrical" })).is_err());
        assert_eq!(a.ui.workspace_mode, WorkspaceMode::Drafting2D, "Electrical never activates");
        // Hidden everywhere in the interface: no menu entry, no selectable UI command.
        assert!(!crate::menus::is_ui_command("ui.workspace.electrical"), "no Electrical menu entry exists");
    }

    #[test]
    fn workspace_switch_keeps_each_space_visual_style_and_respects_manual_choice() {
        let mut a = app();
        assert_eq!(a.session.settings.vscurrent, "2dWireframe");

        // Entering 3D Modeling defaults to Shaded with Edges without touching camera.
        let dir_before = a.session.camera().view_dir();
        a.set_workspace_mode(WorkspaceMode::Modeling3D);
        assert_eq!(a.session.settings.vscurrent, "Shaded with Edges");
        assert_eq!(a.session.camera().view_dir(), dir_before);

        // User manually picks Conceptual in 3D Modeling and X-Ray in 2D Drafting.
        a.session.settings.vscurrent = "Conceptual".into();
        a.set_workspace_mode(WorkspaceMode::Drafting2D);
        assert_eq!(a.session.settings.vscurrent, "2dWireframe");

        a.session.settings.vscurrent = "X-Ray".into();
        a.set_workspace_mode(WorkspaceMode::Modeling3D);
        assert_eq!(a.session.settings.vscurrent, "Conceptual");

        // Switching back to 2D Drafting restores X-Ray (does not overwrite manual choice).
        a.set_workspace_mode(WorkspaceMode::Drafting2D);
        assert_eq!(a.session.settings.vscurrent, "X-Ray");

        // Persistence round-trip preserves both workspace visual styles.
        let saved = serde_json::to_string(&a.ui).unwrap();
        let mut b = app();
        b.load_prefs(&saved);
        assert_eq!(b.ui.visual_style_drafting, "X-Ray");
        assert_eq!(b.ui.visual_style_modeling, "Conceptual");
    }

    #[test]
    fn workspace_switch_keeps_each_space_last_ribbon_tab() {
        let mut a = app();
        a.ui.ribbon_tab = "Annotate".into();
        a.set_workspace_mode(WorkspaceMode::Modeling3D);
        assert_eq!(a.ui.ribbon_tab, "Modeling3D", "entering 3D modeling shows its tab");
        a.ui.ribbon_tab = "View".into();
        a.set_workspace_mode(WorkspaceMode::Drafting2D);
        assert_eq!(a.ui.ribbon_tab, "Annotate", "back to drafting: the drafting tab is restored");
        a.set_workspace_mode(WorkspaceMode::Modeling3D);
        assert_eq!(a.ui.ribbon_tab, "View", "back to modeling: the modeling tab is restored");
        // Repeated switching of the same mode is a no-op.
        a.set_workspace_mode(WorkspaceMode::Modeling3D);
        assert_eq!(a.ui.ribbon_tab, "View");
    }

    #[test]
    fn theme_choice_persists_and_drives_tokens() {
        let mut a = app();
        assert_eq!(a.ui.theme, ThemePref::Dark, "default keeps today's look");
        assert!(a.run("ui.theme", json!({ "theme": "Purple" })).is_err());
        assert_eq!(a.run("ui.theme", json!({ "theme": "light" })).ok(), Some(json!({ "theme": "light", "shown": "light" })));
        // Saved and restored by the host.
        let mut b = app();
        b.load_prefs(&a.prefs_json());
        assert_eq!(b.ui.theme, ThemePref::Light);
        b.load_prefs("not json");
        b.load_prefs(r#"{"theme": "sepia"}"#);
        assert_eq!(b.ui.theme, ThemePref::Light, "bad prefs are ignored");
        // A fixed choice ignores the OS; the tokens and egui follow the choice.
        let ctx = egui::Context::default();
        frame(&mut b, &ctx, Some(egui::Theme::Dark));
        assert_eq!(Tokens::get(), Tokens::LIGHT);
        assert_eq!(ctx.theme(), egui::Theme::Light);
        // The menu items reach the same setting; so does `ui.set` (the UiState JSON).
        b.start("ui.theme.dark");
        frame(&mut b, &ctx, Some(egui::Theme::Light));
        assert_eq!(Tokens::get(), Tokens::DARK);
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        let ui: UiState = serde_json::from_value(json!({ "theme": "system" })).unwrap_or_default();
        assert_eq!(ui.theme, ThemePref::System);
    }

    #[test]
    fn system_theme_follows_the_os_live_and_stays_saved_as_system() {
        let mut a = app();
        a.start("ui.theme.system");
        let ctx = egui::Context::default();
        frame(&mut a, &ctx, Some(egui::Theme::Light));
        assert_eq!(Tokens::get(), Tokens::LIGHT);
        assert_eq!(ctx.theme(), egui::Theme::Light);
        frame(&mut a, &ctx, Some(egui::Theme::Dark));
        assert_eq!(Tokens::get(), Tokens::DARK);
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        frame(&mut a, &ctx, None);
        assert_eq!(Tokens::get(), Tokens::of(theme::SYSTEM_FALLBACK), "no OS appearance: the documented fallback");
        assert_eq!(a.ui.theme, ThemePref::System);
        assert_eq!(
            a.prefs_json(),
            r#"{"animations":"system","interfaceLanguage":"auto","saveFormat":"dwg","saveVersion":"2018","theme":"system","workspaceMode":"drafting2d"}"#
        );
    }

    #[test]
    fn system_theme_keeps_egui_on_the_system_preference() {
        let mut a = app();
        a.start("ui.theme.system");
        let ctx = egui::Context::default();
        frame(&mut a, &ctx, Some(egui::Theme::Light));
        // A concrete Light would pin the native window appearance and hide later OS changes.
        assert_eq!(ctx.options(|o| o.theme_preference), egui::ThemePreference::System);
        a.start("ui.theme.dark");
        frame(&mut a, &ctx, Some(egui::Theme::Light));
        assert_eq!(ctx.options(|o| o.theme_preference), egui::ThemePreference::Dark);
        a.start("ui.theme.system");
        frame(&mut a, &ctx, Some(egui::Theme::Light));
        assert_eq!(ctx.options(|o| o.theme_preference), egui::ThemePreference::System);
    }

    #[test]
    fn default_save_format_persists_and_names_new_drawings() {
        let mut a = app();
        assert_eq!(a.ui.save_format, SaveFormat::Dwg, "default is DWG for new drawings");
        assert!(a.run("ui.saveformat", json!({ "format": "pdf" })).is_err());
        assert_eq!(a.run("ui.saveformat", json!({ "format": "DXF" })).ok(), Some(json!({ "saveFormat": "dxf" })));
        assert_eq!(a.run("ui.saveformat", json!({})).ok(), Some(json!({ "saveFormat": "dxf" })), "no format: report it");
        // Saved and restored by the host; bad values are ignored.
        let mut b = app();
        b.load_prefs(&a.prefs_json());
        assert_eq!(b.ui.save_format, SaveFormat::Dxf);
        b.load_prefs(r#"{"saveFormat": "svg"}"#);
        assert_eq!(b.ui.save_format, SaveFormat::Dxf);
        // The menu items reach the same setting, and resetting the palettes keeps it.
        b.start("ui.saveformat.dwg");
        assert_eq!(b.ui.save_format, SaveFormat::Dwg);
        b.start("ui.saveformat.dxf");
        b.start("ui.resetpalettes");
        assert_eq!(b.ui.save_format, SaveFormat::Dxf);
        b.start("ui.saveformat.dwg");
        assert_eq!(b.ui.save_format, SaveFormat::Dwg);
        // Untitled drawings get the format's extension; files keep their own.
        assert_eq!(SaveFormat::Dwg.suggested_name(Some("Drawing1")), "Drawing1.dwg");
        assert_eq!(SaveFormat::Dxf.suggested_name(Some("Drawing1")), "Drawing1.dxf");
        assert_eq!(SaveFormat::Dwg.suggested_name(Some("Floorplan.dxf")), "Floorplan.dxf");
        assert_eq!(SaveFormat::Dxf.suggested_name(Some("Floorplan.DWG")), "Floorplan.DWG");
        assert_eq!(SaveFormat::Dwg.suggested_name(None), "Drawing.dwg");
        assert_eq!(SaveFormat::Dwg.suggested_name(Some("  ")), "Drawing.dwg");
        let ui: UiState = serde_json::from_value(json!({ "saveFormat": "dwg" })).unwrap_or_default();
        assert_eq!(ui.save_format, SaveFormat::Dwg);
    }
}
