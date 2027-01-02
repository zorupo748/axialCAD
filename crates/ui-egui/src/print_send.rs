//! "Print in 3D": what the check found, the user's printer, and handing the file to a slicer.
//!
//! Where the file goes is chosen in this dialog only. No command sets it, so a script or an agent
//! can't make axialCAD run a program, and nothing runs without the button being pressed.

use std::path::PathBuf;
use std::sync::Arc;

use cadcraft_engine::cmd::Printer;
use cadcraft_engine::cmd::solids::PrintPreview;
use egui::vec2;
use serde_json::{Value, json};

use crate::CadApp;
use crate::slicers::{command, desktop};
use crate::{tf, tl};

/// The longest command line, address or application id kept.
const MAX_SETTING: usize = 4096;
/// The folder, under the drawings folder, that holds what was sent to print.
const FOLDER: &str = "3D prints";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    App,
    Command,
    Web,
}

/// Where the print file is sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Target {
    kind: Kind,
    app: String,
    command: String,
    url: String,
}

impl Target {
    pub(crate) fn to_json(&self) -> Value {
        let kind = match self.kind {
            Kind::App => "app",
            Kind::Command => "command",
            Kind::Web => "web",
        };
        json!({ "kind": kind, "app": self.app, "command": self.command, "url": self.url })
    }

    pub(crate) fn from_json(v: &Value) -> Target {
        let text = |key: &str| v.get(key).and_then(Value::as_str).filter(|s| s.len() <= MAX_SETTING).unwrap_or_default().to_string();
        let kind = match v.get("kind").and_then(Value::as_str) {
            Some("command") => Kind::Command,
            Some("web") => Kind::Web,
            _ => Kind::App,
        };
        Target { kind, app: text("app"), command: text("command"), url: text("url") }
    }
}

/// What the dialog keeps while it is open.
#[derive(Default)]
pub(crate) struct Send {
    /// Installed applications that open a print file, read once.
    apps: Option<Vec<desktop::App>>,
    printer: Option<PrinterFields>,
}

/// The printer as typed; zero is a size not given yet.
#[derive(Clone, Default, PartialEq)]
struct PrinterFields {
    name: String,
    width: f64,
    depth: f64,
    height: f64,
    nozzle: f64,
}

impl PrinterFields {
    fn of(printer: Option<&Printer>) -> Self {
        printer.map_or_else(Self::default, |p| PrinterFields {
            name: p.name.clone(),
            width: p.width,
            depth: p.depth,
            height: p.height,
            nozzle: p.nozzle.unwrap_or(0.0),
        })
    }

    /// The `printer` command that keeps these fields.
    fn params(&self) -> Value {
        if self.width > 0.0 && self.depth > 0.0 && self.height > 0.0 {
            let nozzle = (self.nozzle > 0.0).then_some(self.nozzle);
            json!({ "name": self.name, "width": self.width, "depth": self.depth, "height": self.height, "nozzle": nozzle })
        } else {
            json!({ "clear": true })
        }
    }
}

/// One finding of `printcheck` in the user's language.
fn describe(finding: &Value) -> String {
    let id = |i: usize| finding["handles"].get(i).and_then(Value::as_str).unwrap_or_default().to_string();
    let size = || {
        let parts: Vec<String> =
            finding["size_mm"].as_array().map(|a| a.iter().filter_map(Value::as_f64).map(|v| format!("{v:.1}")).collect()).unwrap_or_default();
        parts.join(" × ")
    };
    match finding["code"].as_str().unwrap_or_default() {
        "no_units" => tl!("The drawing has no units: check what 1 unit is.").to_string(),
        "invalid_solid" => tf!("Solid {id} is not a valid solid.", id = id(0)),
        "open_mesh" => tf!("Solid {id} is not closed or faces the wrong way.", id = id(0)),
        "no_volume" => tf!("Solid {id} has no volume.", id = id(0)),
        "touch" => tf!("Solids {a} and {b} touch.", a = id(0), b = id(1)),
        "overlap" => tf!("Solids {a} and {b} overlap.", a = id(0), b = id(1)),
        "too_big" => tf!("Solid {id} ({size} mm) is larger than the printer.", id = id(0), size = size()),
        "all_too_big" => tf!("All together ({size} mm) the solids are larger than the printer.", size = size()),
        "suspicious_size" => tf!("The model is {size} mm. Check the drawing units.", size = size()),
        _ => finding["message"].as_str().unwrap_or_default().to_string(),
    }
}

/// The findings of a check; clicking one selects its solids and frames them.
pub(crate) fn findings(app: &mut CadApp, ui: &mut egui::Ui, report: &Value) {
    let Some(list) = report["findings"].as_array() else { return };
    if list.is_empty() {
        ui.label(tl!("No problems found."));
        return;
    }
    let mut show = None;
    egui::ScrollArea::vertical().id_salt("print_findings").max_height(130.0).show(ui, |ui| {
        for finding in list {
            let color = if finding["severity"] == "blocks" { ui.visuals().error_fg_color } else { ui.visuals().warn_fg_color };
            let text = egui::RichText::new(describe(finding)).color(color);
            let handles = finding["handles"].as_array().filter(|h| !h.is_empty());
            match handles {
                Some(handles) => {
                    if ui.link(text).on_hover_text(tl!("Show it in the drawing")).clicked() {
                        show = Some(handles.clone());
                    }
                }
                None => {
                    ui.label(text);
                }
            }
        }
    });
    let shown: u64 = list.len() as u64;
    let all: u64 = report["counts"].as_object().map(|c| c.values().filter_map(Value::as_u64).sum()).unwrap_or(shown);
    if all > shown {
        ui.label(tf!("{count} more not listed.", count = all.saturating_sub(shown)));
    }
    if let Some(handles) = show {
        // Errors are echoed by `run`.
        if app.run("select", json!({ "handles": handles })).is_ok() {
            let _ = app.run("zoom.object", json!({}));
        }
    }
}

/// The printer fields and where to send the file.
pub(crate) fn settings(app: &mut CadApp, ui: &mut egui::Ui, send: &mut Send, stl: bool) {
    let saved = PrinterFields::of(app.session.settings.printer.as_ref());
    let fields = send.printer.get_or_insert_with(|| saved.clone());
    let before = fields.clone();
    ui.collapsing(tl!("Printer"), |ui| {
        egui::Grid::new("printer_fields").num_columns(2).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
            ui.label(tl!("Name"));
            ui.add(egui::TextEdit::singleline(&mut fields.name).char_limit(80).desired_width(180.0));
            ui.end_row();
            for (label, value) in [
                (tl!("Width"), &mut fields.width),
                (tl!("Depth"), &mut fields.depth),
                (tl!("Height"), &mut fields.height),
                (tl!("Nozzle"), &mut fields.nozzle),
            ] {
                ui.label(label);
                ui.add(egui::DragValue::new(value).range(0.0..=100_000.0).speed(1.0).suffix(" mm"));
                ui.end_row();
            }
        });
        ui.label(tl!("Optional: without it, sizes are not compared."));
    });
    if *fields != before {
        let params = fields.params();
        // A size half typed clears a printer that was never complete, which changes nothing.
        let _ = app.run("printer", params);
    }

    if app.services.launch.is_none() {
        return;
    }
    ui.separator();
    ui.label(tl!("Send to"));
    let target = &mut app.print_target;
    ui.horizontal(|ui| {
        ui.radio_value(&mut target.kind, Kind::App, tl!("Installed application"));
        ui.radio_value(&mut target.kind, Kind::Command, tl!("Command"));
        ui.radio_value(&mut target.kind, Kind::Web, tl!("Web slicer"));
    });
    match target.kind {
        Kind::App => {
            let apps = send.apps.get_or_insert_with(|| desktop::installed(&desktop::data_dirs(|k| std::env::var(k).ok())));
            let usable = |a: &&desktop::App| if stl { a.opens_stl } else { a.opens_3mf };
            let chosen = apps.iter().filter(usable).find(|a| a.id == target.app);
            if !apps.iter().any(|a| usable(&a)) {
                ui.label(tl!("No installed application opens this format."));
                return;
            }
            egui::ComboBox::from_id_salt("print_app")
                .width(260.0)
                .selected_text(chosen.map_or_else(|| tl!("Choose...").to_string(), |a| a.name.clone()))
                .show_ui(ui, |ui| {
                    for a in apps.iter().filter(usable) {
                        ui.selectable_value(&mut target.app, a.id.clone(), &a.name);
                    }
                });
        }
        Kind::Command => {
            let hint = "slicer {file}";
            ui.add(egui::TextEdit::singleline(&mut target.command).char_limit(MAX_SETTING).hint_text(hint).desired_width(320.0));
            ui.label(tl!("{file} is the print file. The command runs without a shell."));
        }
        Kind::Web => {
            ui.add(egui::TextEdit::singleline(&mut target.url).char_limit(MAX_SETTING).hint_text("https://").desired_width(320.0));
            ui.label(tl!("The file is saved and the page opened: drag the file into it. Nothing is uploaded."));
        }
    }
}

/// Whether the address is one a browser should be given.
fn web_address(url: &str) -> Option<&str> {
    let url = url.trim();
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    (!rest.is_empty() && !url.chars().any(char::is_whitespace)).then_some(url)
}

/// Whether the button can do anything with what is chosen.
pub(crate) fn ready(app: &CadApp, send: &Send, stl: bool) -> bool {
    let target = &app.print_target;
    match target.kind {
        Kind::App => send.apps.as_ref().is_some_and(|apps| apps.iter().any(|a| a.id == target.app && if stl { a.opens_stl } else { a.opens_3mf })),
        Kind::Command => command::custom_argv(&target.command, "file").is_ok(),
        Kind::Web => web_address(&target.url).is_some(),
    }
}

/// A folder other programs can read: sandboxed ones (Flatpak) don't see the system's `/tmp`.
fn folder(app: &CadApp) -> Result<PathBuf, String> {
    let drawing = app.session.state().ok().and_then(|s| s.path.clone());
    let drawing = drawing.as_deref().and_then(|p| std::path::Path::new(p).parent()).map(PathBuf::from);
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let base = [app.ui.default_drawings_dir.as_ref().map(PathBuf::from), drawing, home]
        .into_iter()
        .flatten()
        .find(|d| d.is_absolute() && d.is_dir() && !d.starts_with("/tmp"))
        .ok_or_else(|| tl!("There is no folder to save the print file in.").to_string())?;
    let folder = base.join(FOLDER);
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    Ok(folder)
}

/// The program that shows a folder in the file manager.
fn file_manager() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    }
}

/// Save what the dialog showed and hand it to the chosen destination.
pub(crate) fn send(app: &mut CadApp, ctx: &egui::Context, preview: &Arc<PrintPreview>, send: &Send) {
    if let Err(message) = try_send(app, ctx, preview, send) {
        app.session.echo(message);
    }
}

fn try_send(app: &mut CadApp, ctx: &egui::Context, preview: &Arc<PrintPreview>, send: &Send) -> Result<(), String> {
    let folder = folder(app)?;
    let title = app.session.state().map(|s| s.title.clone()).unwrap_or_default();
    let stem = std::path::Path::new(&title).file_stem().map(|s| s.to_string_lossy().to_string()).filter(|s| !s.is_empty());
    let file = preview.write_new(&folder, &stem.unwrap_or_else(|| "Drawing".into())).map_err(|e| e.to_string())?;
    app.session.echo(tf!("Exported {path}", path = file));
    let target = app.print_target.clone();
    let argv = match target.kind {
        Kind::App => send.apps.as_ref().and_then(|apps| apps.iter().find(|a| a.id == target.app)).map(|a| a.argv(&file)),
        Kind::Command => Some(command::custom_argv(&target.command, &file).map_err(|e| e.to_string())?),
        Kind::Web => {
            let url = web_address(&target.url).ok_or_else(|| tl!("The address must start with https:// or http://").to_string())?;
            ctx.open_url(egui::OpenUrl::new_tab(url));
            Some(vec![file_manager().to_string(), folder.to_string_lossy().to_string()])
        }
    };
    let argv = argv.ok_or_else(|| tl!("Choose where to send the file.").to_string())?;
    let launch = app.services.launch.as_ref().ok_or_else(|| tl!("This build can't start other programs.").to_string())?;
    launch(&argv).map_err(|e| tf!("Could not start {program}: {error}", program = argv.first().cloned().unwrap_or_default(), error = e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_target_survives_the_profile_and_ignores_rubbish() {
        let target = Target { kind: Kind::Command, app: "a.desktop".into(), command: "slicer {file}".into(), url: "http://pi.local".into() };
        assert_eq!(Target::from_json(&target.to_json()), target);
        assert_eq!(Target::from_json(&json!({ "kind": 3, "command": "x".repeat(MAX_SETTING + 1) })), Target::default());
    }

    /// The printer and the destination come back after a restart, and no command sets the latter.
    #[test]
    fn the_profile_keeps_printer_and_destination() {
        let new = || CadApp::new(cadcraft_engine::Session::empty(), crate::Services::default());
        let mut app = new();
        assert!(app.run("printer", json!({ "width": 220, "depth": 220, "height": 250 })).is_ok());
        app.print_target = Target { kind: Kind::Web, url: "http://pi.local".into(), ..Target::default() };
        let saved = app.profile_json();
        let mut next = new();
        next.load_profile(&saved);
        assert_eq!(next.session.settings.printer, app.session.settings.printer);
        assert_eq!(next.print_target, app.print_target);
    }

    #[test]
    fn only_web_addresses_are_opened() {
        assert_eq!(web_address(" https://slicer.example/app "), Some("https://slicer.example/app"));
        for bad in ["", "https://", "file:///etc/passwd", "javascript:alert(1)", "https://a b"] {
            assert_eq!(web_address(bad), None, "{bad}");
        }
    }
}
