//! axialCAD desktop app.
//!
//! Usage: `axialcad [--control <port>] [--sample] [files…]`
//!
//! `--control <port>` (or `CADCRAFT_CONTROL_PORT`) starts a localhost JSON-lines control server:
//! `{"id":1,"method":"cmdline.input","params":{"text":"circle 0,0 5"}}` → `{"id":1,"ok":true,…}`.
//! See `cadcraft_ui_egui::control` for the methods.
//!
//! `CADCRAFT_VSYNC=1` presents with vsync on Linux/BSD, where the default is the low-latency
//! present mode (`CADCRAFT_VSYNC=0` selects that elsewhere); see `cadcraft_ui_egui::gpu::surface_config`.
//!
//! `log` records go to standard error and `<settings dir>/logs/cadcraft.log` (`RUST_LOG` sets the
//! levels); see [`logging`] and [`config_dir`].
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod control_server;
mod desktop_theme;
#[cfg(any(target_os = "windows", test))]
mod graphics;
mod logging;
mod mcp_credentials;
mod mcp_oauth_bridge;
mod mcp_panel;
mod mcp_state;
mod mcp_tunnel;
mod mcp_tutorial;
#[cfg(target_os = "macos")]
mod native_menu;
mod spacemouse;
mod system_animations;
mod workspace;

use cadcraft_engine::Session;
use cadcraft_ui_egui::{CadApp, Services, i18n};

struct App {
    cad: CadApp,
    mcp: mcp_panel::Panel,
    spacemouse: spacemouse::SpaceMouse,
    /// The desktop's light/dark choice where winit reports none (Linux, the BSDs).
    desktop_theme: desktop_theme::DesktopTheme,
    /// Whether the OS shows animations, for the System choice of View ▸ Accessibility ▸ Animation Effects.
    system_animations: system_animations::SystemAnimations,
    workspace: workspace::Workspace,
    workspace_error: Option<String>,
    #[cfg(target_os = "macos")]
    native_menu: Option<native_menu::NativeMenu>,
}

impl App {
    fn persist_workspace(&mut self, final_attempt: bool) {
        let result = if final_attempt { self.workspace.save_on_exit(&self.cad.ui) } else { self.workspace.save_if_changed(&self.cad.ui) };
        if let Err(error) = result {
            if self.workspace_error.as_ref() != Some(&error) {
                eprintln!("axialCAD workspace: {error}");
                self.cad.set_status(format!("Workspace could not be saved: {error}"));
                self.workspace_error = Some(error);
            }
        } else {
            self.workspace_error = None;
        }
    }
}

/// View ▸ Theme ▸ System resolves against `raw.system_theme`, which winit leaves empty on Linux
/// and the BSDs: the desktop's answer, where it gives one, stands in for it.
fn follow_desktop(raw: &mut egui::RawInput, desktop: Option<egui::Theme>) {
    if desktop.is_some() {
        raw.system_theme = desktop;
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        #[cfg(target_os = "macos")]
        {
            if self.native_menu.is_none() && std::env::var_os("CADCRAFT_NO_NATIVE_MENU").is_none() {
                self.native_menu = Some(native_menu::NativeMenu::install(&mut self.cad));
            }
            if let Some(m) = &mut self.native_menu {
                m.poll(&mut self.cad, ctx);
            }
        }
        self.cad.system_animations = self.system_animations.current();
        self.cad.logic(ctx);
        if let Some(after) = self.mcp.poll(frame.storage_mut()) {
            ctx.request_repaint_after(after);
        }
        self.spacemouse.poll(&mut self.cad, ctx);
        self.persist_workspace(false);
        if std::mem::take(&mut self.cad.quit_requested) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        follow_desktop(raw, self.desktop_theme.current());
        self.cad.raw_input_hook(raw);
        cadcraft_ui_egui::cmdline::capture_tab(ctx, raw);
    }
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.cad.ui(ui);
        i18n::with_language(self.cad.language(), || self.mcp.show(&mut self.cad, ui.ctx(), frame.storage_mut()));
        self.persist_workspace(false);
        cadcraft_ui_egui::debug_cursor::trace_frame_end(ui.ctx());
    }
    /// A normal exit: the workspace is saved, and this run's autosave files are not needed (a
    /// crash leaves them for recovery).
    fn on_exit(&mut self) {
        self.persist_workspace(true);
        self.mcp.stop();
        self.cad.shutdown_autosave();
    }
    /// Preferences (the interface theme) survive restarts; window and egui state are not kept.
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.mcp.save(storage);
        storage.set_string(cadcraft_ui_egui::options::PROFILE_KEY, self.cad.profile_json());
        storage.set_string(cadcraft_ui_egui::PREFS_KEY, self.cad.prefs_json());
        storage.set_string(cadcraft_ui_egui::autosave::PREFS_KEY, cadcraft_ui_egui::autosave::prefs_json());
    }
    fn persist_egui_memory(&self) -> bool {
        false
    }
}

/// File format hooks for the engine (it stays I/O-agnostic).
pub fn install_io() {
    cadcraft_engine::cmd::file::set_io(cadcraft_engine::cmd::file::IoHooks {
        read: |b, name| cadcraft_io::read(b, name).map_err(|e| e.to_string()),
        write: |d, name| cadcraft_io::write(d, name).map_err(|e| e.to_string()),
        plot: Some(|d, space, opts| cadcraft_io::plotter::plot(d, space, opts).map_err(|e| e.to_string())),
    });
    cadcraft_engine::cmd::file::set_write_as(|d, name, o| {
        cadcraft_io::write_with(d, name, &cadcraft_io::SaveOptions { version: o.version, binary: o.binary }).map_err(|e| e.to_string())
    });
    cadcraft_engine::cmd::file::set_write_logged(|d, log, name, o| {
        cadcraft_io::write_logged(d, log, name, &cadcraft_io::SaveOptions { version: o.version, binary: o.binary }).map_err(|e| e.to_string())
    });
    // AutoLISP's entget, entmake and entmod see entities as DXF groups.
    cadcraft_engine::cmd::file::set_entity_codec(cadcraft_engine::cmd::file::EntityCodec {
        groups: cadcraft_io::entity_groups,
        entity: cadcraft_io::entity_from_groups,
    });
}

fn run_rfd_dialog(spec: cadcraft_ui_egui::FileDialogSpec) -> Option<String> {
    use cadcraft_ui_egui::FileDialogKind;
    let dir = spec.dir.as_deref().filter(|d| !d.is_empty() && std::path::Path::new(d).is_dir());
    match spec.kind {
        FileDialogKind::Open => {
            let mut dialog = rfd::FileDialog::new()
                .add_filter(i18n::t("Drawings (DWG, DXF)"), &["dwg", "dxf", "dwt"])
                .add_filter(i18n::t("SVG drawings (SVG, SVGZ)"), &["svg", "svgz"])
                .add_filter(i18n::t("All files"), &["*"]);
            if let Some(d) = dir {
                dialog = dialog.set_directory(d);
            }
            dialog.pick_file().map(|p| p.to_string_lossy().to_string())
        }
        FileDialogKind::Save => {
            let mut dialog = rfd::FileDialog::new().set_file_name(&spec.name);
            if let Some(d) = dir {
                dialog = dialog.set_directory(d);
            }
            filters_for_save(&spec.name)
                .iter()
                .fold(dialog, |d, (label, ext)| d.add_filter(i18n::t(label), &[*ext]))
                .save_file()
                .map(|p| p.to_string_lossy().to_string())
        }
        FileDialogKind::Template => {
            let mut dialog = rfd::FileDialog::new()
                .add_filter(i18n::t("Drawing Templates (DWT, DXF, DWG)"), &["dwt", "dxf", "dwg"])
                .add_filter(i18n::t("All files"), &["*"]);
            if let Some(d) = dir {
                dialog = dialog.set_directory(d);
            }
            dialog.pick_file().map(|p| p.to_string_lossy().to_string())
        }
        FileDialogKind::Folder => {
            let mut dialog = rfd::FileDialog::new();
            if let Some(d) = dir {
                dialog = dialog.set_directory(d);
            }
            dialog.pick_folder().map(|p| p.to_string_lossy().to_string())
        }
        FileDialogKind::Lisp => {
            let mut dialog = rfd::FileDialog::new().add_filter(i18n::t("AutoLISP (LSP)"), &["lsp"]).add_filter(i18n::t("All files"), &["*"]);
            if let Some(d) = dir {
                dialog = dialog.set_directory(d);
            }
            dialog.pick_file().map(|p| p.to_string_lossy().to_string())
        }
        FileDialogKind::Script => {
            let mut dialog = rfd::FileDialog::new().add_filter(i18n::t("Script Files (SCR)"), &["scr"]).add_filter(i18n::t("All files"), &["*"]);
            if let Some(d) = dir {
                dialog = dialog.set_directory(d);
            }
            dialog.pick_file().map(|p| p.to_string_lossy().to_string())
        }
    }
}

/// Start a program the user chose to print with. Arguments go to it as they are: no shell reads
/// them, so a file name can't run anything.
fn launch_program(argv: &[String]) -> Result<(), String> {
    use std::process::Stdio;
    let (program, args) = argv.split_first().ok_or("no program")?;
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    // Collect it when it ends; without the thread it only lingers until axialCAD closes.
    let _ = std::thread::Builder::new().name("slicer".into()).spawn(move || child.wait());
    Ok(())
}

fn services() -> Services {
    Services {
        pick_async: Some(Box::new(|spec, tx| {
            std::thread::spawn(move || {
                let res = run_rfd_dialog(spec);
                let _ = tx.send(res);
            });
        })),
        pick_open: Some(Box::new(|dir: Option<&str>| {
            let mut dialog = rfd::FileDialog::new()
                .add_filter(i18n::t("Drawings (DWG, DXF)"), &["dwg", "dxf", "dwt"])
                .add_filter(i18n::t("SVG drawings (SVG, SVGZ)"), &["svg", "svgz"])
                .add_filter(i18n::t("All files"), &["*"]);
            if let Some(d) = dir.filter(|d| std::path::Path::new(d).is_dir()) {
                dialog = dialog.set_directory(d);
            }
            dialog.pick_file().map(|p| p.to_string_lossy().to_string())
        })),
        pick_save: Some(Box::new(|name: &str, dir: Option<&str>| {
            let mut dialog = rfd::FileDialog::new().set_file_name(name);
            if let Some(d) = dir.filter(|d| std::path::Path::new(d).is_dir()) {
                dialog = dialog.set_directory(d);
            }
            filters_for_save(name)
                .iter()
                .fold(dialog, |d, (label, ext)| d.add_filter(i18n::t(label), &[*ext]))
                .save_file()
                .map(|p| p.to_string_lossy().to_string())
        })),
        pick_template: Some(Box::new(|dir: Option<&str>| {
            let mut dialog = rfd::FileDialog::new()
                .add_filter(i18n::t("Drawing Templates (DWT, DXF, DWG)"), &["dwt", "dxf", "dwg"])
                .add_filter(i18n::t("All files"), &["*"]);
            if let Some(d) = dir.filter(|d| std::path::Path::new(d).is_dir()) {
                dialog = dialog.set_directory(d);
            }
            dialog.pick_file().map(|p| p.to_string_lossy().to_string())
        })),
        pick_folder: Some(Box::new(|dir: Option<&str>| {
            let mut dialog = rfd::FileDialog::new();
            if let Some(d) = dir.filter(|d| std::path::Path::new(d).is_dir()) {
                dialog = dialog.set_directory(d);
            }
            dialog.pick_folder().map(|p| p.to_string_lossy().to_string())
        })),
        // APPLOAD: AutoLISP routines only, starting where the last one was loaded from.
        pick_lisp: Some(Box::new(|dir: &str| {
            let dialog = rfd::FileDialog::new().add_filter(i18n::t("AutoLISP (LSP)"), &["lsp"]).add_filter(i18n::t("All files"), &["*"]);
            let dialog = if dir.is_empty() || !std::path::Path::new(dir).is_dir() { dialog } else { dialog.set_directory(dir) };
            dialog.pick_file().map(|p| p.to_string_lossy().to_string())
        })),
        // SCRIPT: script files only, starting where the last one was loaded from.
        pick_script: Some(Box::new(|dir: &str| {
            let dialog = rfd::FileDialog::new().add_filter(i18n::t("Script Files (SCR)"), &["scr"]).add_filter(i18n::t("All files"), &["*"]);
            let dialog = if dir.is_empty() || !std::path::Path::new(dir).is_dir() { dialog } else { dialog.set_directory(dir) };
            dialog.pick_file().map(|p| p.to_string_lossy().to_string())
        })),
        trash_file: Some(Box::new(desktop_trash_file)),
        launch: Some(Box::new(launch_program)),
        no_file_system: false,
    }
}

/// Escape a value for an AppleScript string literal: backslash first, then the double
/// quote. Escaping only the quote lets a path containing `\"` terminate the literal
/// early and inject AppleScript into the `osascript -e` call.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // used only on macOS; tested everywhere
fn applescript_string_literal(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn desktop_trash_file(path: &str) -> Result<(), String> {
    let p = std::path::Path::new(path);
    if !p.exists() {
        return Err("File does not exist".into());
    }
    #[cfg(target_os = "windows")]
    {
        let status = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!(
                "Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile('{}', 'OnlyErrorDialogs', 'SendToRecycleBin')",
                path.replace('\'', "''")
            ))
            .status()
            .map_err(|e| format!("Failed to execute Recycle Bin command: {e}"))?;
        if status.success() && !p.exists() {
            return Ok(());
        }
        return Err("Recycle Bin operation failed".into());
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!("tell application \"Finder\" to delete POSIX file \"{}\"", applescript_string_literal(path));
        let status =
            std::process::Command::new("osascript").arg("-e").arg(&script).status().map_err(|e| format!("Failed to execute trash command: {e}"))?;
        if status.success() && !p.exists() {
            return Ok(());
        }
        return Err("Move to Trash failed".into());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(status) = std::process::Command::new("gio").arg("trash").arg(path).status()
            && status.success()
            && !p.exists()
        {
            return Ok(());
        }
        if let Ok(status) = std::process::Command::new("trash-put").arg(path).status()
            && status.success()
            && !p.exists()
        {
            return Ok(());
        }
        if let Some(home) = std::env::var_os("HOME") {
            let trash_dir = std::path::PathBuf::from(home).join(".local/share/Trash");
            let files_dir = trash_dir.join("files");
            let info_dir = trash_dir.join("info");
            if std::fs::create_dir_all(&files_dir).is_ok() && std::fs::create_dir_all(&info_dir).is_ok() {
                let fname = p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
                let dest = files_dir.join(format!("{}_{}", chrono::Utc::now().timestamp(), fname));
                let info_file = info_dir.join(format!("{}.trashinfo", dest.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
                let info_content = format!(
                    "[Trash Info]\nPath={}\nDeletionDate={}\n",
                    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).display(),
                    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S")
                );
                if std::fs::write(&info_file, info_content).is_ok() {
                    if std::fs::rename(p, &dest).is_ok() {
                        return Ok(());
                    } else {
                        let _ = std::fs::remove_file(info_file);
                    }
                }
            }
        }
        Err("No system trash facility available".into())
    }
}

/// File types for the Save dialog, the suggested name's type first: Windows adds the first
/// filter's extension, and macOS accepts only listed extensions, replacing any other with the
/// first one. DWG must be listed for a `.dwg` name to survive, and a drawing opened from DWG
/// then defaults to DWG; other names keep DXF first.
fn filters_for_save(name: &str) -> [(&'static str, &'static str); 7] {
    let mut filters = [
        ("Drawing (DXF)", "dxf"),
        ("Drawing (DWG)", "dwg"),
        ("Drawing Template (DWT)", "dwt"),
        ("SVG", "svg"),
        ("PNG", "png"),
        ("PDF", "pdf"),
        ("STL", "stl"),
    ];
    let lower = name.to_ascii_lowercase();
    filters.sort_by_key(|(_, ext)| !lower.ends_with(&format!(".{ext}")));
    filters
}

fn has_any_entry(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir).map(|mut it| it.next().is_some()).unwrap_or(false)
}

/// Check whether `dir` contains recognizable existing configuration/state.
///
/// For legacy roots (`is_legacy = true`), a non-empty `logs/` directory indicates that
/// historical CADCraft runs took place. For the primary root (`is_legacy = false`),
/// startup artifacts such as log files or empty `support`/`autosave` folders created
/// during early boot must NOT be counted as existing user configuration, so that they
/// never hide valid legacy configuration.
pub(crate) fn has_existing_config(dir: &std::path::Path, is_legacy: bool) -> bool {
    if !dir.is_dir() {
        return false;
    }
    if dir.join("workspace.json").is_file() {
        return true;
    }
    if dir.join("support").is_dir() && has_any_entry(&dir.join("support")) {
        return true;
    }
    if dir.join("plotters").is_dir() && has_any_entry(&dir.join("plotters")) {
        return true;
    }
    if dir.join("autosave").is_dir() && has_any_entry(&dir.join("autosave")) {
        return true;
    }
    if is_legacy {
        let logs = dir.join(logging::LOG_DIR);
        if logs.is_dir() && has_any_entry(&logs) {
            return true;
        }
    }
    false
}

/// The per-user settings directory (it holds `logs/` and `autosave/`):
/// `AXIALCAD_CONFIG_DIR` if set, else `CADCRAFT_CONFIG_DIR` if set, else
/// the platform settings directory with fallback to legacy configuration if present.
pub(crate) fn config_dir() -> Option<std::path::PathBuf> {
    config_dir_from_env(std::env::consts::OS, |k| std::env::var_os(k))
}

#[cfg(test)]
pub(crate) fn config_dir_from(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<std::path::PathBuf> {
    config_dir_from_env(std::env::consts::OS, var)
}

/// [`config_dir`] with the platform and environment passed in (`var` looks a variable up).
/// An empty variable counts as unset, so a blank value never means the working directory.
pub(crate) fn config_dir_from_env(platform: &str, var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<std::path::PathBuf> {
    let set = |k: &str| var(k).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    // Explicit environment variables take precedence over default paths.
    if let Some(dir) = set("AXIALCAD_CONFIG_DIR") {
        return Some(dir);
    }
    if platform == "linux" && var("AXIALCAD_PREVIEW").as_deref() == Some(std::ffi::OsStr::new("1")) {
        let base = set("XDG_CONFIG_HOME").filter(|p| p.is_absolute()).or_else(|| set("HOME").map(|h| h.join(".config")))?;
        return Some(base.join("axialcad-preview"));
    }
    if let Some(dir) = set("CADCRAFT_CONFIG_DIR") {
        return Some(dir);
    }
    let (primary, legacy) = match platform {
        "macos" => {
            let home = set("HOME")?;
            (home.join("Library/Application Support/axialCAD"), home.join("Library/Application Support/CADCraft"))
        }
        "windows" => {
            let appdata = set("APPDATA")?;
            (appdata.join("axialCAD"), appdata.join("CADCraft"))
        }
        _ => {
            // The XDG spec ignores a relative XDG_CONFIG_HOME.
            let base = set("XDG_CONFIG_HOME").filter(|p| p.is_absolute()).or_else(|| set("HOME").map(|h| h.join(".config")))?;
            (base.join("axialcad"), base.join("cadcraft"))
        }
    };

    // If recognizable configuration exists in legacy and primary has no user configuration,
    // use legacy (no automatic migration). Clean installs use primary.
    if has_existing_config(&legacy, true) && !has_existing_config(&primary, false) { Some(legacy) } else { Some(primary) }
}

const APP_ID: &str = "ai.storyteller.cadcraft";
const PREVIEW_APP_ID: &str = "org.axialcad.Preview";

/// Stencil bits of the window's render pass (see `NativeOptions::stencil_buffer`).
const STENCIL_BITS: u8 = 8;

#[cfg(target_os = "macos")]
const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/app-icon/cadcraft-macos-512.png");
#[cfg(not(target_os = "macos"))]
const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/app-icon/cadcraft-256.png");

fn app_icon() -> Option<egui::IconData> {
    eframe::icon_data::from_png_bytes(APP_ICON_PNG).map_err(|e| log::warn!("app icon: {e}")).ok()
}

fn version_string() -> String {
    let sha = option_env!("CADCRAFT_BUILD_SHA").unwrap_or("dev");
    format!("axialCAD {} ({sha})", env!("CARGO_PKG_VERSION"))
}

/// The control port from `--control <port>`, `AXIALCAD_CONTROL_PORT`, or `CADCRAFT_CONTROL_PORT` (`source`);
/// a value that is not a port is logged and ignored instead of silently starting no control channel.
fn control_port_from(source: &str, value: Option<String>) -> Option<u16> {
    let value = value?;
    let port = value.trim().parse().ok();
    if port.is_none() {
        log::warn!("{source}: {value:?} is not a port number; the control channel is off");
    }
    port
}

/// `--control` followed by `value`: a bare `--control` (last argument) keeps the port already
/// read from environment (`current`) instead of turning the control channel off.
fn control_flag(current: Option<u16>, value: Option<String>) -> Option<u16> {
    if value.is_some() {
        return control_port_from("--control", value);
    }
    match current {
        Some(port) => log::warn!("--control: no port given; using environment control port ({port})"),
        None => log::warn!("--control: no port given; the control channel is off"),
    }
    current
}

fn initial_control_port() -> Option<u16> {
    if let Some(val) = std::env::var_os("AXIALCAD_CONTROL_PORT").filter(|v| !v.is_empty()) {
        control_port_from("AXIALCAD_CONTROL_PORT", Some(val.to_string_lossy().into_owned()))
    } else if let Some(val) = std::env::var_os("CADCRAFT_CONTROL_PORT").filter(|v| !v.is_empty()) {
        control_port_from("CADCRAFT_CONTROL_PORT", Some(val.to_string_lossy().into_owned()))
    } else {
        None
    }
}

fn main() -> eframe::Result {
    // First, so every start-up record is captured; see `logging`.
    let logger = logging::install();
    let mut control_port = initial_control_port();
    let mut files = Vec::new();
    let mut sample = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--control" => control_port = control_flag(control_port, args.next()),
            "--sample" => sample = true,
            "--version" | "-V" => {
                println!("{}", version_string());
                return Ok(());
            }
            _ => files.push(a),
        }
    }
    // The log file lives under the settings directory; opened after the arguments, so `--version`
    // leaves no file behind. Records logged until now are written to it first.
    if let Some(logger) = logger {
        match config_dir().map(|d| logger.attach_dir(&d.join(logging::LOG_DIR))) {
            Some(Ok(path)) => log::info!("{} ({} {}), log file {}", version_string(), std::env::consts::OS, std::env::consts::ARCH, path.display()),
            Some(Err(e)) => log::warn!("no log file: {e}"),
            None => {
                logger.stderr_only();
                log::warn!("no log file: no settings directory (set CADCRAFT_CONFIG_DIR)");
            }
        }
    }
    install_io();
    let surface = cadcraft_ui_egui::gpu::surface_config(std::env::var("CADCRAFT_VSYNC").ok().as_deref(), cfg!(all(unix, not(target_os = "macos"))));
    let preview = cfg!(target_os = "linux") && std::env::var("AXIALCAD_PREVIEW").as_deref() == Ok("1");
    let (app_id, app_name) = if preview { (PREVIEW_APP_ID, "axialCAD Preview") } else { (APP_ID, "axialCAD") };
    let mut options = eframe::NativeOptions {
        // The crosshair is drawn by the app: present without a queue on Linux/BSD, where X11
        // swapchains hold two frames back under vsync (`CADCRAFT_VSYNC=1` restores vsync).
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration::default().with_surface_config(surface),
        viewport: egui::ViewportBuilder::default()
            .with_title(app_name)
            .with_inner_size([1600.0, 1000.0])
            .with_min_inner_size([900.0, 560.0])
            .with_drag_and_drop(true)
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            .with_app_id(app_id),
        // Channel-scoped instances (experimental launcher, test profiles) keep
        // their eframe storage in the channel state dir: stable across
        // worktree, version and kernel backend changes, and isolated between
        // instances. The academic install (default channel) gets `None` and
        // keeps eframe's default per-app-id storage untouched. Never override
        // XDG_DATA_HOME for this: the OAuth bridge sidecar and the FastMCP
        // client store inherit the process environment and must keep seeing
        // the user's real data home.
        persistence_path: mcp_state::eframe_storage_path(),
        persist_window: false,
        // A stencil buffer clips the contents of clipped layout viewports on the GPU;
        // a 24-bit depth buffer enables hardware depth testing for 3D geometry.
        stencil_buffer: STENCIL_BITS,
        depth_buffer: 24,
        ..Default::default()
    };
    if let Some(icon) = app_icon() {
        options.viewport = options.viewport.with_icon(icon);
    }
    // Before eframe creates the wgpu instance: default Windows to DirectX 12 with FXC (see graphics.rs).
    #[cfg(target_os = "windows")]
    graphics::configure(&mut options, eframe::wgpu::Backends::from_env(), eframe::wgpu::Dx12Compiler::from_env());
    // Command previews (COPY, MOVE...) of large selections are tessellated by egui, whose index
    // buffer outgrew wgpu's default 256 MiB cap; the validation error is fatal. Ask for what the
    // adapter actually supports.
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup {
        let base = std::sync::Arc::clone(&create.device_descriptor);
        create.device_descriptor = std::sync::Arc::new(move |adapter| {
            let mut d = base(adapter);
            // GPU time of the 3D pass for `ui_inspect.perf`, where the adapter can measure it.
            d.required_features |=
                adapter.features() & (eframe::wgpu::Features::TIMESTAMP_QUERY | eframe::wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES);
            d.required_limits.max_buffer_size = d.required_limits.max_buffer_size.max(adapter.limits().max_buffer_size);
            d
        });
    }
    // Run through XWayland/X11 only when forced via CADCRAFT_X11=1 or on a pure X11 session
    // where WAYLAND_DISPLAY is not set. When WAYLAND_DISPLAY is present, run native Wayland
    // to preserve pointer gestures (zwp_pointer_gestures_v1), smooth trackpad scrolling and
    // native surface integration.
    #[cfg(all(unix, not(target_os = "macos")))]
    if std::env::var_os("CADCRAFT_X11").is_some()
        || (std::env::var_os("DISPLAY").is_some() && std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("CADCRAFT_WAYLAND").is_none())
    {
        options.event_loop_builder = Some(Box::new(|b| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            b.with_x11();
        }));
    }
    eframe::run_native(
        app_name,
        options,
        Box::new(move |cc| {
            let mut app = CadApp::new(Session::empty(), services());
            app.product_name = app_name;
            let (workspace, restored, workspace_error) = workspace::Workspace::load();
            if let Some(ui) = restored {
                app.ui = ui;
            }
            if let Some(error) = &workspace_error {
                eprintln!("axialCAD workspace: {error}");
                app.set_status(error);
            }
            app.system_languages = std::env::var("CADCRAFT_LOCALE").map(|s| vec![s]).unwrap_or_else(|_| sys_locale::get_locales().collect());
            // The user profile (Options): drafting settings, selection sizes, drawing-area colours.
            if let Some(profile) = cc.storage.and_then(|s| s.get_string(cadcraft_ui_egui::options::PROFILE_KEY)) {
                app.load_profile(&profile);
            } else {
                app.session.settings.orthomode = true;
            }
            if let Some(prefs) = cc.storage.and_then(|s| s.get_string(cadcraft_ui_egui::PREFS_KEY)) {
                app.load_prefs(&prefs);
            }
            if let Some(prefs) = cc.storage.and_then(|s| s.get_string(cadcraft_ui_egui::autosave::PREFS_KEY)) {
                cadcraft_ui_egui::autosave::load_prefs(&prefs);
            }
            // Autosave files (SAVEFILEPATH) default to `<settings dir>/autosave`.
            if let Some(dir) = config_dir() {
                app.enable_autosave(&dir.join("autosave"));
                // Startup LISP (acad.lsp, acaddoc.lsp) is read from `<settings>/support`; the
                // folder is made so it is there to put them in.
                let support = dir.join("support");
                if let Err(e) = std::fs::create_dir_all(&support) {
                    log::warn!("no LISP support folder {}: {e}", support.display());
                }
                app.session.set_lisp_support_dir(Some(support));
            }
            app.integrated_titlebar = cfg!(target_os = "macos");
            if surface.present_mode == eframe::wgpu::PresentMode::AutoNoVsync {
                app.frame_cap = Some(cadcraft_ui_egui::gpu::FrameCap::new(240));
            }
            if let Some(rs) = &cc.wgpu_render_state {
                app.set_wgpu(rs, eframe::egui_wgpu::depth_format_from_bits(24, STENCIL_BITS));
            }
            let (tx, rx) = std::sync::mpsc::sync_channel(64);
            let wake = control_wake(cc);
            if let Some(port) = control_port {
                control_server::start(port, wake.clone(), tx.clone());
            }
            app = app.with_control(rx, wake.clone());
            apply_startup(&mut app, sample, control_port, &files);
            let mcp = mcp_panel::Panel::load(cc.storage, tx, wake);
            let ctx = cc.egui_ctx.clone();
            let desktop_theme = desktop_theme::DesktopTheme::start(move || ctx.request_repaint());
            let ctx = cc.egui_ctx.clone();
            let system_animations = system_animations::SystemAnimations::start(move || ctx.request_repaint());
            Ok(Box::new(App {
                desktop_theme,
                system_animations,
                cad: app,
                mcp,
                spacemouse: spacemouse::SpaceMouse::start(cc.egui_ctx.clone()),
                workspace,
                workspace_error,
                #[cfg(target_os = "macos")]
                native_menu: None,
            }))
        }),
    )
}

fn control_wake(cc: &eframe::CreationContext<'_>) -> cadcraft_ui_egui::control::ControlWake {
    let ctx = cc.egui_ctx.clone();
    #[cfg(all(unix, not(target_os = "macos")))]
    let window = cc.winit_window().map(std::sync::Arc::downgrade);
    std::sync::Arc::new(move || {
        // Wayland may withhold frame callbacks for an idle/occluded surface. Dispatch
        // control work even when ordinary repaints are waiting for the compositor.
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(window) = window.as_ref().and_then(std::sync::Weak::upgrade) {
            use winit::platform::wayland::WindowExtWayland;
            if window.request_redraw_without_frame_callback() {
                return;
            }
        }
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    })
}

/// Apply startup file opening and initial drawing creation according to CLI options.
pub(crate) fn apply_startup(app: &mut CadApp, sample: bool, control_port: Option<u16>, files: &[String]) {
    if sample {
        let _ = app.run("ui.sample", serde_json::json!({}));
    }
    app.open_paths(files);
    if should_create_initial_drawing(
        sample,
        control_port.is_some(),
        files,
        !app.session.docs.is_empty(),
        app.opening.busy(),
        app.ui.startup_create_drawing,
    ) {
        let template = cadcraft_engine::cmd::file::qnew_template();
        let mut created = false;
        if !template.is_empty() {
            match app.session.execute("new", &serde_json::json!({ "template": template })) {
                Ok(_) => created = true,
                Err(e) => {
                    log::warn!("Plantilla predeterminada {template}: {e}");
                    app.set_status(format!("Plantilla predeterminada no disponible: {e}"));
                }
            }
        }
        if !created {
            // In the units the profile asks for (MEASUREINIT, restored above).
            let metric = app.session.settings.measureinit;
            app.session.new_drawing(metric);
        }
    }
}

/// Whether startup should create a new drawing instead of showing the Start page.
pub(crate) fn should_create_initial_drawing(
    sample: bool,
    has_control: bool,
    files: &[String],
    has_docs: bool,
    is_opening: bool,
    startup_create_drawing: bool,
) -> bool {
    if sample || has_docs || is_opening {
        return false;
    }
    if files.iter().any(|f| !cadcraft_ui_egui::is_lisp_file(f)) {
        return false;
    }
    if has_control || startup_create_drawing {
        return true;
    }
    files.iter().any(|f| cadcraft_ui_egui::is_lisp_file(f))
}

#[cfg(test)]
mod tests {
    use super::{
        apply_startup, config_dir_from, control_flag, control_port_from, filters_for_save, follow_desktop, should_create_initial_drawing,
        version_string,
    };
    use cadcraft_engine::Session;
    use cadcraft_ui_egui::{CadApp, Services};
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |k| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| OsString::from(v))
    }

    #[test]
    fn preview_profile_does_not_inherit_the_legacy_override() {
        let path = super::config_dir_from_env("linux", |key| match key {
            "AXIALCAD_PREVIEW" => Some("1".into()),
            "XDG_CONFIG_HOME" => Some("/profiles".into()),
            "CADCRAFT_CONFIG_DIR" => Some("/legacy".into()),
            _ => None,
        });
        assert_eq!(path, Some(std::path::PathBuf::from("/profiles/axialcad-preview")));
    }

    #[test]
    fn save_dialog_offers_dwg_with_the_drawing_format_first() {
        let first = |name: &str| filters_for_save(name)[0].1;
        assert_eq!(first("Waco Winnelson Floorplan.dwg"), "dwg");
        assert_eq!(first("FLOORPLAN.DWG"), "dwg");
        // New drawings and DXF files keep DXF first.
        assert_eq!(first("Drawing1.dxf"), "dxf");
        assert_eq!(first("Drawing1"), "dxf");
        assert_eq!(first("plan.pdf"), "pdf");
        assert_eq!(first("office.dwt"), "dwt");
        for name in ["a.dwg", "b.dxf", "c"] {
            let exts: Vec<_> = filters_for_save(name).iter().map(|(_, e)| *e).collect();
            assert!(exts.contains(&"dwg") && exts.contains(&"dxf"), "{name}");
        }
    }

    #[test]
    fn control_port_values_that_are_not_ports_are_ignored() {
        assert_eq!(control_port_from("--control", Some("7979".into())), Some(7979));
        assert_eq!(control_port_from("--control", Some(" 7979 ".into())), Some(7979));
        assert_eq!(control_port_from("--control", None), None);
        for bad in ["", "abc", "-1", "65536", "99999999999999999999", "\u{0}"] {
            assert_eq!(control_port_from("--control", Some(bad.into())), None, "{bad:?}");
        }
    }

    #[test]
    fn control_without_a_port_keeps_the_environment_port() {
        // `CADCRAFT_CONTROL_PORT=47321 cadcraft --control` (#844)
        assert_eq!(control_flag(Some(47321), None), Some(47321));
        assert_eq!(control_flag(None, None), None);
        // A port given on the command line still wins over the variable.
        assert_eq!(control_flag(Some(47321), Some("7979".into())), Some(7979));
        assert_eq!(control_flag(Some(47321), Some("abc".into())), None);
    }

    #[test]
    fn the_override_variable_wins_and_empty_values_are_unset() {
        // AXIALCAD_CONFIG_DIR has precedence over CADCRAFT_CONFIG_DIR
        let both = [("AXIALCAD_CONFIG_DIR", "/tmp/ax"), ("CADCRAFT_CONFIG_DIR", "/tmp/cc"), ("HOME", "/home/u")];
        assert_eq!(config_dir_from(env(&both)), Some(PathBuf::from("/tmp/ax")));

        // CADCRAFT_CONFIG_DIR stands in when AXIALCAD_CONFIG_DIR is absent
        let legacy = [("CADCRAFT_CONFIG_DIR", "/tmp/cc"), ("HOME", "/home/u")];
        assert_eq!(config_dir_from(env(&legacy)), Some(PathBuf::from("/tmp/cc")));

        // Empty override variables are unset (fall back to default or None)
        let empty = [("AXIALCAD_CONFIG_DIR", ""), ("CADCRAFT_CONFIG_DIR", ""), ("HOME", ""), ("XDG_CONFIG_HOME", ""), ("APPDATA", "")];
        assert_eq!(config_dir_from(env(&empty)), None, "no usable variable means no directory, not the working directory");
        assert_eq!(config_dir_from(env(&[])), None);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_and_bsd_follow_xdg_config_home() {
        // In a clean environment (no existing directories), default path is ~/.config/axialcad
        let non_existent_base = format!("/tmp/nonexistent-test-{}", std::process::id());
        let xdg = format!("{non_existent_base}/x");
        let home = format!("{non_existent_base}/u");
        assert_eq!(config_dir_from(env(&[("XDG_CONFIG_HOME", &xdg), ("HOME", &home)])), Some(PathBuf::from(format!("{xdg}/axialcad"))));
        assert_eq!(config_dir_from(env(&[("HOME", &home)])), Some(PathBuf::from(format!("{home}/.config/axialcad"))));
        // The XDG spec says a relative XDG_CONFIG_HOME is ignored.
        assert_eq!(config_dir_from(env(&[("XDG_CONFIG_HOME", "rel"), ("HOME", &home)])), Some(PathBuf::from(format!("{home}/.config/axialcad"))));
    }

    #[test]
    fn config_dir_detects_existing_legacy_directory_and_falls_back() {
        let base = std::env::temp_dir().join(format!("ax-test-fallback-{}", std::process::id()));
        let legacy = base.join("cadcraft");
        let primary = base.join("axialcad");
        let _ = std::fs::create_dir_all(&legacy);
        let _ = std::fs::write(legacy.join("workspace.json"), b"{}");

        let vars = [("XDG_CONFIG_HOME", base.to_str().unwrap()), ("HOME", "/tmp")];
        // With legacy having workspace.json and primary not existing, fallback selects legacy
        assert_eq!(config_dir_from(env(&vars)), Some(legacy.clone()));

        // If primary is created but EMPTY, fallback STILL selects legacy
        let _ = std::fs::create_dir_all(&primary);
        assert_eq!(config_dir_from(env(&vars)), Some(legacy.clone()));

        // If primary receives actual config, primary takes precedence
        let _ = std::fs::write(primary.join("workspace.json"), b"{}");
        assert_eq!(config_dir_from(env(&vars)), Some(primary));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn startup_artifacts_in_primary_do_not_hide_legacy_config_across_runs() {
        let base = std::env::temp_dir().join(format!("ax-test-artifacts-{}", std::process::id()));
        let legacy = base.join("cadcraft");
        let primary = base.join("axialcad");
        let _ = std::fs::create_dir_all(&legacy);
        let _ = std::fs::write(legacy.join("workspace.json"), b"{}");

        let vars = [("XDG_CONFIG_HOME", base.to_str().unwrap()), ("HOME", "/tmp")];

        // 1. Initial state: primary does not exist, legacy has workspace.json
        assert_eq!(config_dir_from(env(&vars)), Some(legacy.clone()));

        // 2. Simulate early boot artifacts created in primary (empty support dir, logs folder, log file)
        let _ = std::fs::create_dir_all(primary.join("support"));
        let _ = std::fs::create_dir_all(primary.join("autosave"));
        let _ = std::fs::create_dir_all(primary.join("plotters"));
        let _ = std::fs::create_dir_all(primary.join("logs"));
        let _ = std::fs::write(primary.join("logs").join("cadcraft.log"), b"startup log line\n");

        // First run with startup artifacts in primary MUST STILL select legacy
        assert_eq!(config_dir_from(env(&vars)), Some(legacy.clone()));

        // Second startup (segundo arranque) MUST STILL select legacy
        assert_eq!(config_dir_from(env(&vars)), Some(legacy.clone()));

        // 3. Only when user creates actual configuration in primary does primary take precedence
        let _ = std::fs::write(primary.join("workspace.json"), b"{}");
        assert_eq!(config_dir_from(env(&vars)), Some(primary));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn legacy_recognized_via_logs_when_workspace_not_customized() {
        let base = std::env::temp_dir().join(format!("ax-test-legacy-logs-{}", std::process::id()));
        let legacy = base.join("cadcraft");
        let primary = base.join("axialcad");
        let _ = std::fs::create_dir_all(legacy.join("logs"));
        let _ = std::fs::write(legacy.join("logs").join("cadcraft.log"), b"previous run\n");

        let vars = [("XDG_CONFIG_HOME", base.to_str().unwrap()), ("HOME", "/tmp")];
        // Legacy with historical log files is recognized
        assert_eq!(config_dir_from(env(&vars)), Some(legacy.clone()));

        // Empty logs in primary do not override
        let _ = std::fs::create_dir_all(primary.join("logs"));
        assert_eq!(config_dir_from(env(&vars)), Some(legacy.clone()));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_uses_application_support() {
        let home = format!("/tmp/nonexistent-mac-{}", std::process::id());
        assert_eq!(config_dir_from(env(&[("HOME", &home)])), Some(PathBuf::from(format!("{home}/Library/Application Support/axialCAD"))));
    }

    #[cfg(windows)]
    #[test]
    fn windows_uses_appdata() {
        let appdata = format!("C:\\nonexistent-win-{}", std::process::id());
        assert_eq!(config_dir_from(env(&[("APPDATA", &appdata)])), Some(PathBuf::from(format!("{appdata}\\axialCAD"))));
    }

    /// View ▸ Theme ▸ System on Linux: winit reports no theme, so the desktop's answer stands in;
    /// without one (or where winit answers and the desktop doesn't) the input is left alone.
    #[test]
    fn the_desktop_answers_for_the_system_theme() {
        let mut raw = egui::RawInput::default();
        follow_desktop(&mut raw, Some(egui::Theme::Light));
        assert_eq!(raw.system_theme, Some(egui::Theme::Light));
        let mut raw = egui::RawInput { system_theme: Some(egui::Theme::Dark), ..Default::default() };
        follow_desktop(&mut raw, None);
        assert_eq!(raw.system_theme, Some(egui::Theme::Dark));
        let mut raw = egui::RawInput::default();
        follow_desktop(&mut raw, None);
        assert_eq!(raw.system_theme, None);
    }

    #[test]
    fn startup_without_arguments_shows_start_page_and_does_not_create_drawing() {
        assert!(!should_create_initial_drawing(false, false, &[], false, false, false));
        assert!(should_create_initial_drawing(false, false, &[], false, false, true));
    }

    #[test]
    fn passing_drawing_files_does_not_create_empty_drawing_while_reading() {
        assert!(!should_create_initial_drawing(false, false, &["plan.dwg".into()], false, true, false));
        assert!(!should_create_initial_drawing(false, false, &["plan.dxf".into()], false, true, false));
        assert!(!should_create_initial_drawing(false, false, &["template.dwt".into()], false, true, false));
        assert!(!should_create_initial_drawing(false, false, &["plan.dwg".into()], false, false, false));
        assert!(!should_create_initial_drawing(false, false, &["plan.dwg".into()], false, false, true));
    }

    #[test]
    fn sample_flag_does_not_create_duplicate_empty_drawing() {
        assert!(!should_create_initial_drawing(true, false, &[], true, false, false));
        assert!(!should_create_initial_drawing(true, false, &[], false, false, false));
        assert!(!should_create_initial_drawing(true, false, &[], false, false, true));
    }

    #[test]
    fn control_automation_maintains_initial_drawing_when_no_files_given() {
        assert!(should_create_initial_drawing(false, true, &[], false, false, false));
        assert!(!should_create_initial_drawing(false, true, &["plan.dwg".into()], false, true, false));
    }

    #[test]
    fn failed_file_open_does_not_leave_spurious_drawing_from_startup() {
        assert!(!should_create_initial_drawing(false, false, &["missing.dwg".into()], false, true, false));
        assert!(!should_create_initial_drawing(false, false, &["missing.dwg".into()], false, false, false));
        assert!(!should_create_initial_drawing(false, false, &["missing.dwg".into()], false, false, true));
    }

    #[test]
    fn lisp_files_create_initial_drawing_if_no_drawings_specified() {
        assert!(should_create_initial_drawing(false, false, &["script.lsp".into()], false, false, false));
        assert!(!should_create_initial_drawing(false, false, &["plan.dwg".into(), "script.lsp".into()], false, true, false));
    }

    #[test]
    fn apply_startup_mixed_lisp_and_drawing_does_not_create_spurious_drawing() {
        let dir = std::env::temp_dir().join(format!("cadcraft-main-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let script = dir.join("run.lsp");
        std::fs::write(&script, b"(princ)").unwrap();

        let mut app = CadApp::new(Session::empty(), Services::default());
        let files = vec![script.to_string_lossy().to_string(), "plan.dwg".to_string()];
        apply_startup(&mut app, false, None, &files);
        assert!(app.session.docs.is_empty(), "drawing is still reading in background, no spurious Drawing1");
        assert!(app.opening.busy(), "drawing background read is in progress");
        assert_eq!(app.pending_lisp.len(), 1, "lisp is queued pending the drawing");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_startup_drawing_and_lisp_order_does_not_matter() {
        let dir = std::env::temp_dir().join(format!("cadcraft-main-test2-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let script = dir.join("run2.lsp");
        std::fs::write(&script, b"(princ)").unwrap();

        let mut app = CadApp::new(Session::empty(), Services::default());
        let files = vec!["plan.dwg".to_string(), script.to_string_lossy().to_string()];
        apply_startup(&mut app, false, None, &files);
        assert!(app.session.docs.is_empty());
        assert!(app.opening.busy());
        assert_eq!(app.pending_lisp.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_string_uses_axialcad_brand_and_preserves_version_and_sha() {
        let sha = option_env!("CADCRAFT_BUILD_SHA").unwrap_or("dev");
        assert_eq!(version_string(), format!("axialCAD {} ({sha})", env!("CARGO_PKG_VERSION")));
    }

    /// Regression: a file name containing a backslash followed by a quote must not be
    /// able to break out of the AppleScript string literal built for `osascript -e`
    /// (AppleScript injection in `desktop_trash_file`).
    #[test]
    fn applescript_literals_escape_backslash_before_quote() {
        assert_eq!(super::applescript_string_literal("plain.dwg"), "plain.dwg");
        assert_eq!(super::applescript_string_literal("a\"b"), "a\\\"b");
        assert_eq!(super::applescript_string_literal("a\\b"), "a\\\\b");
        // The injection attempt: backslash + quote must stay inside the literal.
        assert_eq!(super::applescript_string_literal("a\\\"b"), "a\\\\\\\"b");
        assert_eq!(super::applescript_string_literal("\\"), "\\\\");
        assert_eq!(super::applescript_string_literal("\""), "\\\"");
    }
}
