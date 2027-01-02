//! The "Export for 3D Printing" dialog: format and options, what will be written, then the file.
//! Everything it shows and writes comes from the `3mfout` and `stlout` commands.

use egui::vec2;
use serde_json::{Value, json};

use crate::{CadApp, tf, tl};

#[derive(Clone, Default)]
struct Form {
    stl: bool,
    quality: usize,
    /// What to do with solids that meet: merge, separate, together.
    mode: usize,
    keep_height: bool,
    /// For a drawing without units: an index into [`UNITS`].
    unit: usize,
    /// The parameters last previewed, and what came back.
    preview: Option<(String, Result<Preview, String>)>,
}

#[derive(Clone)]
struct Preview {
    /// Whether some solids touch or overlap.
    meet: bool,
    report: Value,
}

const QUALITIES: [(&str, &str); 3] = [("draft", "Draft"), ("normal", "Normal"), ("fine", "Fine")];
const MODES: [(&str, &str); 3] = [("merge", "Merge into one solid"), ("separate", "One file for each"), ("together", "Keep as they are")];
const UNITS: [(&str, &str); 5] = [("mm", "Millimeters"), ("cm", "Centimeters"), ("m", "Meters"), ("in", "Inches"), ("ft", "Feet")];

impl Form {
    fn command(&self) -> &'static str {
        if self.stl { "stlout" } else { "3mfout" }
    }

    fn extension(&self) -> &'static str {
        if self.stl { "stl" } else { "3mf" }
    }

    fn params(&self, mode: &str, ask_unit: bool) -> Value {
        let mut p = json!({
            "all": true,
            "quality": QUALITIES.get(self.quality).map_or("normal", |q| q.0),
            "mode": mode,
            "drop_to_bed": !self.keep_height,
        });
        if ask_unit && let Some(o) = p.as_object_mut() {
            o.insert("unit".into(), json!(UNITS.get(self.unit).map_or("mm", |u| u.0)));
        }
        p
    }

    fn chosen_mode(&self) -> &'static str {
        MODES.get(self.mode).map_or("merge", |m| m.0)
    }

    /// Mesh the solids without writing: first as they are, to learn whether any meet, then as
    /// chosen if that differs.
    fn preview(&self, app: &mut CadApp, ask_unit: bool) -> Result<Preview, String> {
        let mut run = |mode: &str| {
            let mut p = self.params(mode, ask_unit);
            if let Some(o) = p.as_object_mut() {
                o.insert("dry_run".into(), json!(true));
            }
            app.session.execute(self.command(), &p).map_err(|e| e.to_string())
        };
        let as_they_are = run("together")?;
        let meet = as_they_are.get("contacts").is_some();
        let report = if meet && self.chosen_mode() != "together" { run(self.chosen_mode())? } else { as_they_are };
        Ok(Preview { meet, report })
    }
}

fn summary(ui: &mut egui::Ui, preview: &Preview) {
    let r = &preview.report;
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

pub(crate) fn dialog(app: &mut CadApp, ctx: &egui::Context, open: &mut bool) {
    let id = egui::Id::new("print3d_form");
    let mut form = ctx.data_mut(|d| d.get_temp::<Form>(id)).unwrap_or_else(|| Form { quality: 1, ..Form::default() });
    let ask_unit = app.session.doc().is_ok_and(|d| cadcraft_engine::units::insunits_info(d.header.i64("INSUNITS", 0)).is_none());
    // Preview again only when the options, the drawing or the selection change.
    let drawing = app.session.state().map(|s| format!("{:p}", std::sync::Arc::as_ptr(&s.doc))).unwrap_or_default();
    let key = format!("{}{}{}{drawing}{:?}", form.command(), form.params(form.chosen_mode(), ask_unit), ask_unit, app.session.selection());
    if form.preview.as_ref().is_none_or(|(k, _)| *k != key) {
        let result = form.preview(app, ask_unit);
        form.preview = Some((key, result));
    }
    let (mut export, mut cancel) = (false, false);
    egui::Window::new(tl!("Export for 3D Printing")).id(egui::Id::new("print3d")).open(open).resizable(false).collapsible(false).show(ctx, |ui| {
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
        match form.preview.as_ref().map(|(_, r)| r) {
            Some(Ok(preview)) => {
                if preview.meet {
                    ui.label(tl!("Some solids touch or overlap."));
                    for (i, (_, label)) in MODES.iter().enumerate() {
                        ui.radio_value(&mut form.mode, i, crate::i18n::t(label));
                    }
                    ui.separator();
                }
                summary(ui, preview);
            }
            Some(Err(message)) => {
                ui.colored_label(ui.visuals().error_fg_color, message);
                // Another choice may work: solids meeting along an edge can't be merged.
                for (i, (_, label)) in MODES.iter().enumerate() {
                    ui.radio_value(&mut form.mode, i, crate::i18n::t(label));
                }
            }
            None => {}
        }
        ui.separator();
        ui.horizontal(|ui| {
            let ready = form.preview.as_ref().is_some_and(|(_, r)| r.is_ok());
            export = ui.add_enabled(ready, egui::Button::new(tl!("Export..."))).clicked();
            cancel = ui.button(tl!("Cancel")).clicked();
        });
    });
    if export {
        save(app, &form, ask_unit);
    }
    if export || cancel || !*open {
        ctx.data_mut(|d| d.remove::<Form>(id));
        *open = false;
    } else {
        ctx.data_mut(|d| d.insert_temp(id, form));
    }
}

/// Ask for the file, then write it with the options shown.
fn save(app: &mut CadApp, form: &Form, ask_unit: bool) {
    let (command, extension) = (form.command(), form.extension());
    let meet = form.preview.as_ref().is_some_and(|(_, r)| r.as_ref().is_ok_and(|p| p.meet));
    let mut params = form.params(if meet { form.chosen_mode() } else { "together" }, ask_unit);
    let title = app.session.state().map(|s| s.title.clone()).unwrap_or_default();
    let stem = std::path::Path::new(&title).file_stem().map(|s| s.to_string_lossy().to_string()).filter(|s| !s.is_empty());
    let name = format!("{}.{extension}", stem.unwrap_or_else(|| "Drawing".into()));
    app.pick_file_async(crate::FileDialogSpec { kind: crate::FileDialogKind::Save, name, dir: None }, move |app, picked| {
        let Some(mut path) = picked.filter(|p| !p.trim().is_empty()) else { return };
        if std::path::Path::new(&path).extension().is_none() {
            path = format!("{path}.{extension}");
        }
        if let Some(o) = params.as_object_mut() {
            o.insert("path".into(), json!(path));
        }
        let message = match app.session.execute(command, &params) {
            Ok(r) => match r["files"].as_array() {
                Some(files) => files.iter().filter_map(Value::as_str).map(|f| tf!("Exported {path}", path = f)).collect::<Vec<_>>().join("\n"),
                None => tf!("Exported {path}", path = path),
            },
            Err(e) => e.to_string(),
        };
        app.session.echo(message);
    });
}
