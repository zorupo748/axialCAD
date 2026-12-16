//! The Options dialog. It reads the engine's settings and the interface state, and changes them
//! only through the OPTIONS JSON form (`app.run("options", …)`), so the dialog, scripts and the
//! control channel share one path. Changes apply at once.
//!
//! The open tab is part of the dialog name (`"options:selection"`), so `ui.set` can show any tab.

use egui::{Color32, RichText, Sense, Stroke, vec2};
use serde_json::{Map, Value, json};

use crate::CadApp;
use crate::animation::AnimationPref;
use crate::theme::{ThemePref, Tokens};

/// The tabs: (id in the dialog name, label).
pub(super) const TABS: [(&str, &str); 6] = [
    ("display", "Display"),
    ("files", "Open and Save"),
    ("drafting", "Drafting"),
    ("selection", "Selection"),
    ("preferences", "User Preferences"),
    ("profiles", "Profiles"),
];

const WIDTH: f32 = 580.0;
const MIN_TAB_HEIGHT: f32 = 200.0;
const SNAPSHOT_OPTIONS: &str = "cc_options_snapshot";

/// Show the Options dialog (`name` is `"options"` or `"options:<tab>"`).
pub fn dialog(app: &mut CadApp, ctx: &egui::Context, name: &str, open: &mut bool) {
    let tab = name.strip_prefix("options:").and_then(|t| TABS.iter().find(|(id, _)| *id == t)).map_or("display", |(id, _)| *id);
    let snapshot_id = egui::Id::new(SNAPSHOT_OPTIONS);
    let snapshot = ctx.data(|d| d.get_temp::<Value>(snapshot_id)).unwrap_or_else(|| {
        let s = super::report(app);
        ctx.data_mut(|d| d.insert_temp(snapshot_id, s.clone()));
        s
    });
    let mut changes = Map::new();
    let mut next_tab = None;
    let mut start = None;
    let mut cancel = false;
    let mut ok = false;
    let mut apply = false;
    let center = ctx.content_rect().center();
    egui::Window::new(crate::tl!("Options"))
        .id(egui::Id::new("cc_options"))
        .open(open)
        .resizable(false)
        .collapsible(false)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(center)
        .show(ctx, |ui| {
            ui.set_width(WIDTH);
            ui.horizontal_wrapped(|ui| {
                for (id, label) in TABS {
                    if ui.selectable_label(tab == id, crate::i18n::t(label)).clicked() {
                        next_tab = Some(id);
                    }
                }
            });
            ui.separator();
            ui.add_space(4.0);
            let top = ui.cursor().top();
            match tab {
                "files" => files(app, ui, &mut changes),
                "drafting" => drafting(app, ui, &mut changes, &mut start),
                "selection" => selection(app, ui, &mut changes),
                "preferences" => preferences(app, ui, &mut changes),
                "profiles" => profiles(app, ui, &mut changes),
                _ => display(app, ui, &mut changes),
            }
            // The same height on every tab, so switching tabs doesn't move the buttons.
            ui.add_space((MIN_TAB_HEIGHT - (ui.cursor().top() - top)).max(8.0));
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(crate::tl!("Apply")).clicked() {
                        apply = true;
                    }
                    if ui.button(crate::tl!("Cancel")).clicked() {
                        cancel = true;
                    }
                    if ui.button(crate::tl!("OK")).clicked() {
                        ok = true;
                    }
                });
            });
        });
    if !changes.is_empty() {
        let _ = app.run("options", Value::Object(changes));
    }
    if cancel {
        let _ = app.run("options", snapshot);
        ctx.data_mut(|d| d.remove::<Value>(snapshot_id));
        *open = false;
    } else if ok {
        ctx.data_mut(|d| d.remove::<Value>(snapshot_id));
        *open = false;
    } else if apply {
        let updated = super::report(app);
        ctx.data_mut(|d| d.insert_temp(snapshot_id, updated));
    } else if !*open {
        let _ = app.run("options", snapshot);
        ctx.data_mut(|d| d.remove::<Value>(snapshot_id));
    }
    if let Some(t) = next_tab {
        app.ui.dialog = Some(format!("options:{t}"));
    }
    if let Some(id) = start {
        app.start(id);
    }
}

fn grid(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id).num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, add);
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(Tokens::get().text_dim));
}

fn theme_label(t: ThemePref) -> &'static str {
    match t {
        ThemePref::System => crate::tl!("Use System Setting"),
        ThemePref::Light => crate::tl!("Light"),
        ThemePref::Dark => crate::tl!("Dark"),
    }
}

fn animations_label(a: AnimationPref) -> &'static str {
    match a {
        AnimationPref::System => crate::tl!("Use System Setting"),
        AnimationPref::On => crate::tl!("On"),
        AnimationPref::Off => crate::tl!("Off"),
    }
}

/// A colour button, its hex value and a Default button; a change goes into `changes` under `key`.
fn color_row(ui: &mut egui::Ui, current: Option<Color32>, default: Color32, key: &str, changes: &mut Map<String, Value>) {
    ui.horizontal(|ui| {
        let shown = current.unwrap_or(default);
        let mut rgb = [shown.r(), shown.g(), shown.b()];
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            changes.insert(key.into(), json!(super::hex(Color32::from_rgb(rgb[0], rgb[1], rgb[2]))));
        }
        ui.monospace(super::hex(shown));
        if ui.add_enabled(current.is_some(), egui::Button::new(crate::tl!("Default"))).clicked() {
            changes.insert(key.into(), Value::Null);
        }
    });
}

/// A square of `side` points in `color` on the drawing-area background (marker and pickbox
/// previews).
fn preview_square(ui: &mut egui::Ui, side: f32, color: Color32) {
    let t = Tokens::get();
    let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 3.0, t.canvas);
    let side = side.clamp(1.0, 32.0);
    p.rect_stroke(egui::Rect::from_center_size(rect.center(), vec2(side, side)), 0.0, Stroke::new(2.0, color), egui::StrokeKind::Middle);
}

fn display(app: &CadApp, ui: &mut egui::Ui, changes: &mut Map<String, Value>) {
    grid(ui, "options_display", |ui| {
        ui.label(crate::tl!("Interface theme"));
        let mut theme = app.ui.theme;
        egui::ComboBox::from_id_salt("options_theme").selected_text(theme_label(theme)).show_ui(ui, |ui| {
            for t in ThemePref::ALL {
                ui.selectable_value(&mut theme, t, theme_label(t));
            }
        });
        if theme != app.ui.theme {
            changes.insert("theme".into(), json!(theme.as_str()));
        }
        ui.end_row();

        ui.label(crate::tl!("Animation effects"));
        let mut animations = app.ui.animations;
        egui::ComboBox::from_id_salt("options_animations").selected_text(animations_label(animations)).show_ui(ui, |ui| {
            for a in AnimationPref::ALL {
                ui.selectable_value(&mut animations, a, animations_label(a));
            }
        });
        if animations != app.ui.animations {
            changes.insert("animations".into(), json!(animations.as_str()));
        }
        ui.end_row();

        ui.label(crate::tl!("Interface scale"));
        let scale = app.options.interface_scale;
        let percent = |s: f32| format!("{} %", (s * 100.0).round());
        egui::ComboBox::from_id_salt("options_interface_scale").selected_text(percent(scale)).show_ui(ui, |ui| {
            for n in [75u16, 100, 125, 150, 175, 200, 250, 300] {
                let s = f32::from(n) / 100.0;
                if ui.selectable_label((scale - s).abs() < 1e-4, format!("{n} %")).clicked() && (scale - s).abs() >= 1e-4 {
                    changes.insert("interfaceScale".into(), json!(s));
                }
            }
        });
        ui.end_row();

        ui.label(crate::tl!("Model background"));
        color_row(ui, app.options.model_background, Tokens::DARK.canvas, "modelBackground", changes);
        ui.end_row();

        ui.label(crate::tl!("Layout paper"));
        color_row(ui, app.options.paper_background, Tokens::DARK.paper, "paperBackground", changes);
        ui.end_row();

        ui.label(crate::tl!("Crosshair size"));
        let mut size = app.session.settings.cursorsize;
        if ui.add(egui::Slider::new(&mut size, 1.0..=100.0).integer().suffix(" %")).changed() {
            changes.insert("CURSORSIZE".into(), json!(size));
        }
        ui.end_row();

        ui.label(crate::tl!("Command line history"));
        let mut lines = app.ui.history_lines;
        if ui.add(egui::DragValue::new(&mut lines).range(0..=crate::cmdline::MAX_LINES)).changed() {
            changes.insert("historyLines".into(), json!(lines));
        }
        ui.end_row();
    });
    ui.add_space(6.0);
    let mut system_cursor = app.ui.system_cursor;
    if ui.checkbox(&mut system_cursor, crate::tl!("Keep the system cursor visible over the drawing area")).changed() {
        changes.insert("systemCursor".into(), json!(system_cursor));
    }
    hint(ui, crate::tl!("Screen magnifiers, screen readers and recorders follow the system cursor."));
}

fn files(app: &mut CadApp, ui: &mut egui::Ui, changes: &mut Map<String, Value>) {
    grid(ui, "options_files", |ui| {
        let current_format = changes.get("saveFormat").and_then(Value::as_str).and_then(crate::SaveFormat::parse).unwrap_or(app.ui.save_format);
        ui.label(crate::tl!("Save new drawings as"));
        ui.horizontal(|ui| {
            for f in crate::SaveFormat::ALL {
                let label = match f {
                    crate::SaveFormat::Dxf => crate::tl!("DXF"),
                    crate::SaveFormat::Dwg => crate::tl!("DWG"),
                };
                if ui.radio(current_format == f, label).clicked() && current_format != f {
                    changes.insert("saveFormat".into(), json!(f.as_str()));
                }
            }
        });
        ui.end_row();

        ui.label(crate::tl!("Default save version"));
        let current_version = changes
            .get("saveVersion")
            .and_then(Value::as_str)
            .and_then(crate::SaveVersion::parse)
            .unwrap_or_else(|| crate::SaveVersion::parse(&app.ui.save_version).unwrap_or_default());
        let mut version = current_version;
        egui::ComboBox::from_id_salt("options_save_version").selected_text(version.year()).show_ui(ui, |ui| {
            for v in crate::SaveVersion::ALL {
                ui.selectable_value(&mut version, v, v.year());
            }
        });
        if version != current_version {
            changes.insert("saveVersion".into(), json!(version.year()));
        }
        ui.end_row();

        ui.label(crate::tl!("Units of new drawings"));
        ui.horizontal(|ui| {
            let metric = changes.get("MEASUREINIT").and_then(Value::as_i64).map(|n| n != 0).unwrap_or(app.session.settings.measureinit);
            if ui.radio(!metric, crate::tl!("Imperial (inches)")).clicked() && metric {
                changes.insert("MEASUREINIT".into(), json!(0));
            }
            if ui.radio(metric, crate::tl!("Metric (millimetres)")).clicked() && !metric {
                changes.insert("MEASUREINIT".into(), json!(1));
            }
        });
        ui.end_row();

        ui.label(crate::tl!("Automatic save every"));
        let mut minutes = changes.get("SAVETIME").and_then(Value::as_u64).map(|n| n as u32).unwrap_or_else(cadcraft_engine::autosave::savetime);
        let max = cadcraft_engine::autosave::MAX_SAVETIME;
        if ui.add(egui::DragValue::new(&mut minutes).range(0..=max).suffix(format!(" {}", crate::tl!("min")))).changed() {
            changes.insert("SAVETIME".into(), json!(minutes));
        }
        ui.end_row();

        ui.label(crate::tl!("Automatic save file location"));
        // Edited as text; the folder changes when the field loses focus.
        let id = egui::Id::new("cc_options_savefilepath");
        let current_savepath =
            changes.get("SAVEFILEPATH").and_then(Value::as_str).map(ToString::to_string).unwrap_or_else(cadcraft_engine::autosave::savefilepath);
        let mut path = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| current_savepath.clone());
        let r = ui.add(egui::TextEdit::singleline(&mut path).desired_width(330.0));
        if r.changed() {
            ui.data_mut(|d| d.insert_temp(id, path.clone()));
        }
        if r.lost_focus() {
            ui.data_mut(|d| d.remove::<String>(id));
            if path.trim() != current_savepath {
                changes.insert("SAVEFILEPATH".into(), json!(path.trim()));
            }
        }
        ui.end_row();

        ui.label(crate::tl!("Default drawings folder"));
        let drawings_dir = match changes.get("drawingsDir") {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Null) => None,
            _ => app.ui.default_drawings_dir.clone(),
        };
        ui.horizontal(|ui| {
            let label = drawings_dir.as_deref().unwrap_or(crate::tl!("(Default)"));
            ui.label(RichText::new(label).monospace());
            if drawings_dir.as_ref().is_some_and(|d| !std::path::Path::new(d).is_dir()) {
                ui.label(RichText::new(format!("⚠️ {}", crate::tl!("Folder not found or not accessible"))).small().color(Tokens::get().text_faint));
            }
            if ui.button(crate::tl!("Browse...")).clicked() {
                app.pick_file_async(
                    crate::FileDialogSpec { kind: crate::FileDialogKind::Folder, name: String::new(), dir: drawings_dir.clone() },
                    |app, picked| {
                        if let Some(dir) = picked {
                            let _ = app.run("options", json!({ "drawingsDir": dir }));
                        }
                    },
                );
            }
            if drawings_dir.is_some() && ui.button(crate::tl!("Clear")).clicked() {
                changes.insert("drawingsDir".into(), Value::Null);
            }
        });
        ui.end_row();

        ui.label(crate::tl!("Personal templates folder"));
        let templates_dir = match changes.get("templatesDir") {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Null) => None,
            _ => app.ui.default_templates_dir.clone(),
        };
        ui.horizontal(|ui| {
            let label = templates_dir.as_deref().unwrap_or(crate::tl!("(Default)"));
            ui.label(RichText::new(label).monospace());
            if templates_dir.as_ref().is_some_and(|d| !std::path::Path::new(d).is_dir()) {
                ui.label(RichText::new(format!("⚠️ {}", crate::tl!("Folder not found or not accessible"))).small().color(Tokens::get().text_faint));
            }
            if ui.button(crate::tl!("Browse...")).clicked() {
                app.pick_file_async(
                    crate::FileDialogSpec { kind: crate::FileDialogKind::Folder, name: String::new(), dir: templates_dir.clone() },
                    |app, picked| {
                        if let Some(dir) = picked {
                            let _ = app.run("options", json!({ "templatesDir": dir }));
                        }
                    },
                );
            }
            if templates_dir.is_some() && ui.button(crate::tl!("Clear")).clicked() {
                changes.insert("templatesDir".into(), Value::Null);
            }
        });
        ui.end_row();

        ui.label(crate::tl!("Default template for new drawings"));
        let template = match changes.get("QNEWTEMPLATE") {
            Some(Value::String(s)) => s.clone(),
            _ => cadcraft_engine::cmd::file::qnew_template(),
        };
        ui.horizontal(|ui| {
            let label = if template.is_empty() { format!("({})", crate::tl!("None")) } else { template.clone() };
            ui.label(RichText::new(label).monospace());
            if !template.is_empty() && !std::path::Path::new(&template).is_file() {
                ui.label(RichText::new(format!("⚠️ {}", crate::tl!("File not found or not accessible"))).small().color(Tokens::get().text_faint));
            }
            if ui.button(crate::tl!("Browse...")).clicked() {
                app.pick_file_async(
                    crate::FileDialogSpec { kind: crate::FileDialogKind::Template, name: String::new(), dir: templates_dir.clone() },
                    |app, picked| {
                        if let Some(p) = picked {
                            let _ = app.run("options", json!({ "QNEWTEMPLATE": p }));
                        }
                    },
                );
            }
            if !template.is_empty() && ui.button(crate::tl!("Clear")).clicked() {
                changes.insert("QNEWTEMPLATE".into(), json!(""));
            }
        });
        ui.end_row();
    });
    ui.add_space(6.0);
    let mut startup_create = changes.get("startupCreateDrawing").and_then(Value::as_bool).unwrap_or(app.ui.startup_create_drawing);
    if ui.checkbox(&mut startup_create, crate::tl!("Create a drawing at startup")).changed() {
        changes.insert("startupCreateDrawing".into(), json!(startup_create));
    }
    hint(ui, crate::tl!("New and the first drawing at startup use these units unless a default template is set (QNEWTEMPLATE)."));
    hint(ui, crate::tl!("A drawing opened from a file keeps that file's format."));
    hint(ui, crate::tl!("Drawings with no file yet are saved in the default version. 0 minutes turns automatic save off."));
}

fn drafting(app: &CadApp, ui: &mut egui::Ui, changes: &mut Map<String, Value>, start: &mut Option<&'static str>) {
    let t = Tokens::get();
    grid(ui, "options_drafting", |ui| {
        ui.label(crate::tl!("Object snap marker size"));
        ui.horizontal(|ui| {
            let mut size = app.options.snap_marker_size;
            if ui.add(egui::Slider::new(&mut size, super::SNAP_MARKER_SIZES).integer()).changed() {
                changes.insert("snapMarkerSize".into(), json!(size));
            }
            preview_square(ui, size, t.snap);
        });
        ui.end_row();

        ui.label(crate::tl!("Object snap aperture"));
        ui.horizontal(|ui| {
            let mut aperture = app.session.settings.aperture;
            if ui.add(egui::Slider::new(&mut aperture, 1.0..=50.0).integer().suffix(" px")).changed() {
                changes.insert("APERTURE".into(), json!(aperture));
            }
            preview_square(ui, aperture as f32, t.crosshair);
        });
        ui.end_row();
    });
    hint(ui, crate::tl!("The aperture is how near the cursor must come to a point for an object snap to find it."));
    ui.add_space(8.0);
    let mut z_zero_helper = app.options.z_zero_drop_helper;
    if ui.checkbox(&mut z_zero_helper, crate::tl!("Show vertical drop helper to Z=0")).changed() {
        changes.insert("zZeroDropHelper".into(), json!(z_zero_helper));
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(crate::tl!("Snap, grid, polar tracking and Dynamic Input:"));
        if ui.button(crate::tl!("Drafting Settings...")).clicked() {
            *start = Some("dsettings");
        }
    });
}

fn selection(app: &CadApp, ui: &mut egui::Ui, changes: &mut Map<String, Value>) {
    let t = Tokens::get();
    let st = &app.session.settings;
    let mut effects = ui.ctx().data(|d| d.get_temp::<bool>(egui::Id::new(VISUAL_EFFECTS)).unwrap_or(false));
    ui.columns(2, |cols| {
        let [left, right] = cols else { return };
        // Left: how objects are picked.
        heading(left, crate::tl!("Pickbox size"));
        left.horizontal(|ui| {
            let mut pickbox = st.pickbox;
            if ui.add(egui::Slider::new(&mut pickbox, 0.0..=50.0).integer().suffix(" px")).changed() {
                changes.insert("PICKBOX".into(), json!(pickbox));
            }
            preview_square(ui, (pickbox * 3.0) as f32, t.crosshair);
        });
        left.add_space(8.0);
        heading(left, crate::tl!("Selection modes"));
        let mut pickfirst = st.pickfirst;
        if left.checkbox(&mut pickfirst, crate::tl!("Select objects first, then choose a command")).changed() {
            changes.insert("PICKFIRST".into(), json!(i32::from(pickfirst)));
        }
        let mut shift_adds = !st.pickadd;
        if left.checkbox(&mut shift_adds, crate::tl!("Hold Shift to add to the selection")).changed() {
            changes.insert("PICKADD".into(), json!(i32::from(!shift_adds)));
        }
        let mut grouping = st.pickstyle & 1 != 0;
        let mut two_clicks = !st.pickdrag;
        if left
            .checkbox(&mut two_clicks, crate::tl!("Select using two clicks only"))
            .on_hover_text(crate::tl!("Define each corner of the selection window with a separate click."))
            .changed()
        {
            changes.insert("PICKDRAG".into(), json!(if two_clicks { 0 } else { 2 }));
        }
        if left.checkbox(&mut grouping, crate::tl!("Object grouping")).changed() {
            changes.insert("PICKSTYLE".into(), json!((st.pickstyle & !1) | u8::from(grouping)));
        }
        let mut qp = st.qpmode;
        if left.checkbox(&mut qp, crate::tl!("Show Quick Properties for selected objects")).changed() {
            changes.insert("QPMODE".into(), json!(i32::from(qp)));
        }
        left.add_space(4.0);
        left.label(crate::tl!("Selection effect color"));
        color_row(left, app.options.selection_color, crate::theme::Tokens::of(crate::theme::active()).selection, "selectionColor", changes);

        // Right: grips and the preview under the cursor.
        heading(right, crate::tl!("Grip size"));
        right.horizontal(|ui| {
            let mut grip = st.gripsize;
            if ui.add(egui::Slider::new(&mut grip, 1.0..=20.0).integer().suffix(" px")).changed() {
                changes.insert("GRIPSIZE".into(), json!(grip));
            }
            preview_square(ui, (grip * 2.0) as f32, t.grip);
        });
        right.add_space(8.0);
        heading(right, crate::tl!("Grips"));
        let mut grips = st.grips > 0;
        if right.checkbox(&mut grips, crate::tl!("Show grips")).changed() {
            changes.insert("GRIPS".into(), json!(u8::from(grips)));
        }
        right.horizontal(|ui| {
            let mut limit = st.gripobjlimit;
            if ui.add_enabled(st.grips > 0, egui::DragValue::new(&mut limit).range(0..=32_767)).changed() {
                changes.insert("GRIPOBJLIMIT".into(), json!(limit));
            }
            ui.label(crate::tl!("Object selection limit for display of grips"));
        });
        right.add_space(8.0);
        heading(right, crate::tl!("Preview"));
        right.label(crate::tl!("Selection preview"));
        let (mut asking, mut idle) = (st.selectionpreview & 2 != 0, st.selectionpreview & 1 != 0);
        let a = right.checkbox(&mut asking, crate::tl!("When a command is active")).changed();
        let b = right.checkbox(&mut idle, crate::tl!("When no command is active")).changed();
        if a || b {
            changes.insert("SELECTIONPREVIEW".into(), json!(u8::from(idle) | (u8::from(asking) << 1)));
        }
        if right.button(crate::tl!("Visual Effect Settings...")).clicked() {
            effects = true;
        }
    });
    if effects {
        visual_effects(ui.ctx(), st, &mut effects, changes);
    }
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(VISUAL_EFFECTS), effects));
}

/// Whether the Visual Effect Settings window is open (egui temp data).
const VISUAL_EFFECTS: &str = "cc_options_visual_effects";

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).strong());
}

/// Visual Effect Settings: the selection area (window and crossing fills) and the objects the
/// cursor never highlights (PREVIEWFILTER). Changes apply at once, as on the Options tabs.
fn visual_effects(ctx: &egui::Context, st: &cadcraft_engine::Settings, open: &mut bool, changes: &mut Map<String, Value>) {
    let mut close = false;
    egui::Window::new(crate::tl!("Visual Effect Settings"))
        .id(egui::Id::new("cc_visual_effects"))
        .open(open)
        .resizable(false)
        .collapsible(false)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| {
            ui.columns(2, |cols| {
                let [left, right] = cols else { return };
                heading(left, crate::tl!("Selection Area Effect"));
                let mut area = st.selectionarea;
                if left.checkbox(&mut area, crate::tl!("Indicate selection area")).changed() {
                    changes.insert("SELECTIONAREA".into(), json!(i32::from(area)));
                }
                left.add_enabled_ui(st.selectionarea, |ui| {
                    ui.label(crate::tl!("Window selection color:"));
                    aci_row(ui, st.windowareacolor, "WINDOWAREACOLOR", changes);
                    ui.label(crate::tl!("Crossing selection color:"));
                    aci_row(ui, st.crossingareacolor, "CROSSINGAREACOLOR", changes);
                    ui.label(crate::tl!("Selection area opacity:"));
                    let mut opacity = st.selectionareaopacity;
                    if ui.add(egui::Slider::new(&mut opacity, 0..=100)).changed() {
                        changes.insert("SELECTIONAREAOPACITY".into(), json!(opacity));
                    }
                });

                heading(right, crate::tl!("Selection Preview Filter"));
                right.label(crate::tl!("Exclude:"));
                for (bit, label) in [
                    (1u8, crate::tl!("Objects on locked layers")),
                    (2, crate::tl!("Xrefs")),
                    (4, crate::tl!("Tables")),
                    (32, crate::tl!("Groups")),
                    (8, crate::tl!("Multiline text")),
                    (16, crate::tl!("Hatches")),
                ] {
                    let mut on = st.previewfilter & bit != 0;
                    if right.checkbox(&mut on, label).changed() {
                        changes.insert("PREVIEWFILTER".into(), json!(if on { st.previewfilter | bit } else { st.previewfilter & !bit }));
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(crate::tl!("Close")).clicked() {
                        close = true;
                    }
                });
            });
        });
    if close {
        *open = false;
    }
}

/// A colour by its index (ACI 1-255): a swatch and the number; a change goes into `changes`.
fn aci_row(ui: &mut egui::Ui, current: u8, key: &str, changes: &mut Map<String, Value>) {
    ui.horizontal(|ui| {
        let c = cadcraft_color::aci_rgb(current);
        let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
        ui.painter().rect_filled(r, 2.0, Color32::from_rgb(c.0, c.1, c.2));
        let mut v = current;
        if ui.add(egui::DragValue::new(&mut v).range(1..=255).prefix(format!("{} ", crate::tl!("Color")))).changed() {
            changes.insert(key.into(), json!(v));
        }
    });
}

fn preferences(app: &CadApp, ui: &mut egui::Ui, changes: &mut Map<String, Value>) {
    grid(ui, "options_preferences", |ui| {
        ui.label(crate::tl!("Interface language"));
        let mut lang = app.ui.interface_language;
        egui::ComboBox::from_id_salt("options_language").selected_text(lang.name()).show_ui(ui, |ui| {
            for p in crate::i18n::Preference::for_picker() {
                ui.selectable_value(&mut lang, p, p.name());
            }
        });
        if lang != app.ui.interface_language {
            changes.insert("interfaceLanguage".into(), json!(lang.code()));
        }
        ui.end_row();

        ui.label(crate::tl!("Largest array"));
        let mut max = app.session.settings.maxarray;
        if ui.add(egui::DragValue::new(&mut max).range(100..=10_000_000).speed(1000.0).suffix(format!(" {}", crate::tl!("objects")))).changed() {
            changes.insert("MAXARRAY".into(), json!(max));
        }
        ui.end_row();

        ui.label(crate::tl!("Navigation device"));
        let current_device = changes.get("navDevice").and_then(Value::as_str).and_then(super::NavDevice::parse).unwrap_or(app.options.nav_device);
        ui.horizontal(|ui| {
            for dev in super::NavDevice::ALL {
                let label = match dev {
                    super::NavDevice::Auto => crate::tl!("Auto"),
                    super::NavDevice::Trackpad => crate::tl!("Trackpad"),
                    super::NavDevice::Mouse => crate::tl!("Mouse"),
                };
                if ui.radio(current_device == dev, label).clicked() && current_device != dev {
                    changes.insert("navDevice".into(), json!(dev.as_str()));
                }
            }
        });
        ui.end_row();
    });
    hint(ui, crate::tl!("An array that would create more objects than this is refused."));
    ui.add_space(6.0);
    let mut timed = app.options.time_sensitive_right_click;
    if ui.checkbox(&mut timed, crate::tl!("Time-sensitive right-click: a quick click is Enter, holding opens the menu")).changed() {
        changes.insert("timeSensitiveRightClick".into(), json!(timed));
    }
    hint(ui, crate::tl!("Turned off, a right-click while a command runs always opens the shortcut menu."));
}

fn profiles(app: &CadApp, ui: &mut egui::Ui, changes: &mut Map<String, Value>) {
    ui.label(crate::tl!(
        "axialCAD keeps these preferences, object snap modes and drafting toggles for your user account and restores them when it starts."
    ));
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.button(crate::tl!("Reset to Defaults")).clicked() {
            changes.insert("reset".into(), json!(true));
        }
        if ui.button(crate::tl!("Copy as JSON")).clicked() {
            ui.ctx().copy_text(serde_json::to_string_pretty(&super::report(app)).unwrap_or_default());
        }
    });
    hint(ui, crate::tl!("Reset keeps the interface language."));
}
