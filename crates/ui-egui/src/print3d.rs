//! The "Export for 3D Printing" dialog: format and options, what will be written, then the file.
//! Everything it shows and writes comes from the `3mfout` and `stlout` commands.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};

use cadcraft_engine::cmd::solids::{self, PrintPreview};
use egui::vec2;
use serde_json::{Value, json};

use crate::{CadApp, tf, tl};

/// The dialog while it is open.
#[derive(Default)]
pub(crate) struct State {
    form: Form,
    /// The calculation under way, if any.
    running: Option<Running>,
    /// The last finished one, with what it was asked.
    done: Option<(String, Done)>,
    send: crate::print_send::Send,
}

#[derive(Clone, Default)]
struct Form {
    stl: bool,
    quality: usize,
    /// What to do with solids that meet: merge, separate, together.
    mode: usize,
    keep_height: bool,
    /// For a drawing without units: an index into [`UNITS`].
    unit: usize,
}

/// What was worked out for one set of options.
#[derive(Clone)]
struct Done {
    /// The findings of `printcheck`, when printing.
    check: Option<Arc<Value>>,
    preview: Result<Arc<PrintPreview>, String>,
}

/// A preview on its own thread. Dropping it stops the calculation.
struct Running {
    key: String,
    result: Receiver<Done>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

const QUALITIES: [(&str, &str); 3] = [("draft", "Draft"), ("normal", "Normal"), ("fine", "Fine")];
const MODES: [(&str, &str); 3] = [("merge", "Merge into one solid"), ("separate", "One file for each"), ("together", "Keep as they are")];
const UNITS: [(&str, &str); 5] = [("mm", "Millimeters"), ("cm", "Centimeters"), ("m", "Meters"), ("in", "Inches"), ("ft", "Feet")];

impl Form {
    /// The command's parameters; `mode` counts only if some solids meet.
    fn params(&self, ask_unit: bool) -> Value {
        let mut p = json!({
            "all": true,
            "quality": QUALITIES.get(self.quality).map_or("normal", |q| q.0),
            "mode": MODES.get(self.mode).map_or("merge", |m| m.0),
            "drop_to_bed": !self.keep_height,
        });
        if ask_unit && let Some(o) = p.as_object_mut() {
            o.insert("unit".into(), json!(UNITS.get(self.unit).map_or("mm", |u| u.0)));
        }
        p
    }
}

/// Start calculating what `form` would write, off the UI thread.
fn start(app: &CadApp, ctx: &egui::Context, key: String, form: &Form, ask_unit: bool, check: bool) -> Result<Running, String> {
    let params = form.params(ask_unit);
    let work = solids::print_work(&app.session, &params, form.stl).map_err(|e| e.to_string())?;
    let check = match check {
        // Every solid, as the preview writes, read in the same unit.
        true => Some(solids::check_work(&app.session, &json!({ "unit": params["unit"] })).map_err(|e| e.to_string())?),
        false => None,
    };
    let (tx, result) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let ctx = ctx.clone();
    let run = move || {
        let calculate = || {
            let check = check.and_then(|c| c(&flag).ok()).map(Arc::new);
            Done { check, preview: work(&flag).map(Arc::new).map_err(|e| e.to_string()) }
        };
        #[cfg(not(target_arch = "wasm32"))]
        let calculate = || cadcraft_engine::brep::kernel::isolated(Arc::clone(&flag), calculate);
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(calculate))
            .unwrap_or_else(|_| Done { check: None, preview: Err("the calculation failed".to_string()) });
        let _ = tx.send(done);
        ctx.request_repaint();
    };
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::Builder::new().name("print-preview".into()).spawn(run).map_err(|e| e.to_string())?;
    // The web has no threads to give it.
    #[cfg(target_arch = "wasm32")]
    run();
    Ok(Running { key, result, cancel })
}

impl State {
    /// Keep the preview up to date with `key`: take a finished one, start what is missing.
    fn update(&mut self, app: &CadApp, ctx: &egui::Context, key: &str, ask_unit: bool, check: bool) {
        if let Some(running) = &self.running {
            match running.result.try_recv() {
                Ok(result) => {
                    self.done = Some((running.key.clone(), result));
                    self.running = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.done = Some((running.key.clone(), Done { check: None, preview: Err("the calculation failed".into()) }));
                    self.running = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let current = self.done.as_ref().is_some_and(|(k, _)| k == key);
        if current || self.running.as_ref().is_some_and(|r| r.key == key) {
            return;
        }
        // Whatever ran for other options is stopped as it is replaced.
        match start(app, ctx, key.to_string(), &self.form, ask_unit, check) {
            Ok(running) => self.running = Some(running),
            Err(message) => {
                self.running = None;
                self.done = Some((key.to_string(), Done { check: None, preview: Err(message) }));
            }
        }
    }

    /// The preview of what is asked now, if it is ready.
    fn ready(&self, key: &str) -> Option<&Done> {
        self.done.as_ref().filter(|(k, _)| k == key).map(|(_, r)| r)
    }
}

fn summary(ui: &mut egui::Ui, r: &Value) {
    let size: Vec<String> =
        r["size_mm"].as_array().map(|a| a.iter().filter_map(Value::as_f64).map(|v| format!("{v:.1}")).collect()).unwrap_or_default();
    ui.label(tf!("{count} solid(s), {triangles} triangles", count = r["solids_count"], triangles = r["triangles_count"]));
    ui.label(tf!("Size: {size} mm", size = size.join(" × ")));
    if let Some(volume) = r["volume_mm3"].as_f64() {
        ui.label(tf!("Volume: {volume} cm³", volume = format!("{:.2}", volume / 1000.0)));
    }
    if let Some(bytes) = r["bytes"].as_u64() {
        ui.label(tf!("File size: {size} KB", size = bytes.div_ceil(1024)));
    }
}

/// "Export for 3D Printing", or with `printing` "Print in 3D", which checks the solids first and
/// hands the file to a slicer.
pub(crate) fn dialog(app: &mut CadApp, ctx: &egui::Context, open: &mut bool, printing: bool) {
    let mut state = app.print3d.take().unwrap_or_else(|| State { form: Form { quality: 1, ..Form::default() }, ..State::default() });
    let ask_unit = app.session.doc().is_ok_and(|d| cadcraft_engine::units::insunits_info(d.header.i64("INSUNITS", 0)).is_none());
    // Calculate again only when the options, the drawing or the selection change.
    let drawing = app.session.state().map(|s| format!("{} {} {:p}", s.uid, s.revision, Arc::as_ptr(&s.doc))).unwrap_or_default();
    // One file goes to a slicer: parts kept apart are objects inside it.
    if printing && MODES.get(state.form.mode).is_some_and(|m| m.0 == "separate") {
        state.form.mode = 0;
    }
    let key = format!("{printing}{}{}{drawing}{:?}", state.form.stl, state.form.params(ask_unit), app.session.settings.printer);
    state.update(app, ctx, &key, ask_unit, printing);
    let (mut export, mut cancel) = (false, false);
    let done = state.ready(&key).cloned();
    let ready = done.as_ref().map(|d| d.preview.clone());
    let check = done.and_then(|d| d.check).filter(|_| printing);
    let blocked = check.as_ref().is_some_and(|c| c["blocks"] == true);
    let warned = check.as_ref().and_then(|c| c["findings"].as_array()).is_some_and(|f| !f.is_empty());
    let form = &mut state.form;
    let sending = &mut state.send;
    let title = if printing { tl!("Print in 3D") } else { tl!("Export for 3D Printing") };
    egui::Window::new(title).id(egui::Id::new("print3d")).open(open).resizable(false).collapsible(false).show(ctx, |ui| {
        egui::Grid::new("print3d_options").num_columns(2).spacing(vec2(12.0, 6.0)).show(ui, |ui| {
            ui.label(tl!("Format"));
            ui.horizontal(|ui| {
                ui.radio_value(&mut form.stl, false, tl!("3MF (recommended)"));
                ui.radio_value(&mut form.stl, true, "STL");
            });
            ui.end_row();
            ui.label(tl!("Quality"));
            egui::ComboBox::from_id_salt("print3d_quality")
                .selected_text(crate::i18n::t(QUALITIES.get(form.quality).map_or("Normal", |q| q.1)))
                .show_ui(ui, |ui| {
                    for (i, (_, label)) in QUALITIES.iter().enumerate() {
                        ui.selectable_value(&mut form.quality, i, crate::i18n::t(label));
                    }
                });
            ui.end_row();
            if ask_unit {
                ui.label(tl!("Drawing units"));
                egui::ComboBox::from_id_salt("print3d_unit")
                    .selected_text(crate::i18n::t(UNITS.get(form.unit).map_or("Millimeters", |u| u.1)))
                    .show_ui(ui, |ui| {
                        for (i, (_, label)) in UNITS.iter().enumerate() {
                            ui.selectable_value(&mut form.unit, i, crate::i18n::t(label));
                        }
                    });
                ui.end_row();
            }
        });
        let mut drop = !form.keep_height;
        ui.checkbox(&mut drop, tl!("Drop to the build plate"));
        form.keep_height = !drop;
        ui.separator();
        let mut modes = |ui: &mut egui::Ui| {
            for (i, (_, label)) in MODES.iter().enumerate().filter(|(_, m)| !printing || m.0 != "separate") {
                ui.radio_value(&mut form.mode, i, crate::i18n::t(label));
            }
        };
        match &ready {
            Some(Ok(preview)) => {
                let contacts = preview.report["contacts"].as_array();
                if let Some(contacts) = contacts {
                    ui.label(tl!("Some solids touch or overlap."));
                    modes(ui);
                    if preview.report["mode"] == "together" && contacts.iter().any(|c| c["kind"] == "overlap") {
                        ui.colored_label(ui.visuals().warn_fg_color, tl!("Some solids overlap. Merging them is the safe choice."));
                    }
                    ui.separator();
                }
                summary(ui, &preview.report);
            }
            Some(Err(message)) => {
                ui.colored_label(ui.visuals().error_fg_color, message);
                // Another choice may work: solids meeting along an edge can't be merged.
                modes(ui);
            }
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tl!("Calculating..."));
                });
            }
        }
        if let Some(check) = &check {
            ui.separator();
            crate::print_send::findings(app, ui, check);
        }
        if printing {
            ui.separator();
            crate::print_send::settings(app, ui, sending, form.stl);
        }
        ui.separator();
        ui.horizontal(|ui| {
            let sends = printing && app.services.launch.is_some();
            let label = match sends {
                true if warned => tl!("Print anyway"),
                true => tl!("Print"),
                false => tl!("Export..."),
            };
            let enabled = matches!(ready, Some(Ok(_))) && !blocked && (!sends || crate::print_send::ready(app, sending, form.stl));
            export = ui.add_enabled(enabled, egui::Button::new(label)).clicked();
            cancel = ui.button(tl!("Cancel")).clicked();
        });
    });
    if export && let Some(Ok(preview)) = &ready {
        if printing && app.services.launch.is_some() {
            crate::print_send::send(app, ctx, preview, &state.send);
        } else {
            save(app, Arc::clone(preview), state.form.stl);
        }
    }
    if export || cancel || !*open {
        // Dropping the state stops a calculation still running.
        *open = false;
    } else {
        app.print3d = Some(state);
    }
}

/// Ask for the file, then save what the dialog showed.
fn save(app: &mut CadApp, preview: Arc<PrintPreview>, stl: bool) {
    let extension = if stl { "stl" } else { "3mf" };
    let title = app.session.state().map(|s| s.title.clone()).unwrap_or_default();
    let stem = std::path::Path::new(&title).file_stem().map(|s| s.to_string_lossy().to_string()).filter(|s| !s.is_empty());
    let name = format!("{}.{extension}", stem.unwrap_or_else(|| "Drawing".into()));
    app.pick_file_async(crate::FileDialogSpec { kind: crate::FileDialogKind::Save, name, dir: None }, move |app, picked| {
        let Some(mut path) = picked.filter(|p| !p.trim().is_empty()) else { return };
        if std::path::Path::new(&path).extension().is_none() {
            path = format!("{path}.{extension}");
        }
        let message = match preview.write(&path) {
            Ok(files) => files.iter().map(|f| tf!("Exported {path}", path = f)).collect::<Vec<_>>().join("\n"),
            Err(e) => e.to_string(),
        };
        app.session.echo(message);
    });
}
