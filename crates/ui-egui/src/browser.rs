//! Collapsible, virtualized Model Browser (`Navegador`) side panel.
//!
//! Displays the active document hierarchy (Document, Origin, UCS/Planes, 2D Geometry,
//! Profiles, Solids/Bodies, and Sketches when present) using `egui::ScrollArea::show_rows`
//! so drawings with 1,000+ entities render with zero lag, and syncs selection with
//! `Session::selection`.

use std::collections::HashSet;

use cadcraft_doc::{Drawing, EntityKind, Handle};
use egui::{Rect, Sense, pos2, vec2};
use serde::{Deserialize, Serialize};

use crate::CadApp;
use crate::icons::{self, Icon};
use crate::theme::Tokens;

const ROW_HEIGHT: f32 = 20.0;
const PANEL_DEFAULT_WIDTH: f32 = 230.0;
const PANEL_MIN_WIDTH: f32 = 160.0;
const PANEL_MAX_WIDTH: f32 = 360.0;

/// Collapsible sections in the Model Browser tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BrowserSection {
    Document,
    Origin,
    UcsPlanes,
    Geometry2D,
    Profiles,
    SolidsBodies,
    Sketches,
}

/// Persistent expanded-state for the Model Browser tree, stored in `UiState` (host workspace
/// file) so the tree's configuration survives restarts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BrowserState {
    #[serde(default = "default_true")]
    pub doc_expanded: bool,
    #[serde(default)]
    pub origin_expanded: bool,
    #[serde(default)]
    pub ucs_expanded: bool,
    #[serde(default = "default_true")]
    pub geom2d_expanded: bool,
    #[serde(default = "default_true")]
    pub profiles_expanded: bool,
    #[serde(default = "default_true")]
    pub solids_expanded: bool,
    #[serde(default = "default_true")]
    pub sketches_expanded: bool,
}

fn default_true() -> bool {
    true
}

impl Default for BrowserState {
    fn default() -> Self {
        Self {
            doc_expanded: true,
            origin_expanded: false,
            ucs_expanded: false,
            geom2d_expanded: true,
            profiles_expanded: true,
            solids_expanded: true,
            sketches_expanded: true,
        }
    }
}

impl BrowserState {
    pub fn is_expanded(&self, section: BrowserSection) -> bool {
        match section {
            BrowserSection::Document => self.doc_expanded,
            BrowserSection::Origin => self.origin_expanded,
            BrowserSection::UcsPlanes => self.ucs_expanded,
            BrowserSection::Geometry2D => self.geom2d_expanded,
            BrowserSection::Profiles => self.profiles_expanded,
            BrowserSection::SolidsBodies => self.solids_expanded,
            BrowserSection::Sketches => self.sketches_expanded,
        }
    }

    pub fn toggle(&mut self, section: BrowserSection) {
        match section {
            BrowserSection::Document => self.doc_expanded = !self.doc_expanded,
            BrowserSection::Origin => self.origin_expanded = !self.origin_expanded,
            BrowserSection::UcsPlanes => self.ucs_expanded = !self.ucs_expanded,
            BrowserSection::Geometry2D => self.geom2d_expanded = !self.geom2d_expanded,
            BrowserSection::Profiles => self.profiles_expanded = !self.profiles_expanded,
            BrowserSection::SolidsBodies => self.solids_expanded = !self.solids_expanded,
            BrowserSection::Sketches => self.sketches_expanded = !self.sketches_expanded,
        }
    }
}

/// A single flattened row in the virtualized Model Browser list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowserRow {
    SectionHeader { section: BrowserSection, label: String, count: Option<usize>, expanded: bool, depth: u8 },
    StaticItem { label: String, depth: u8 },
    EntityItem { handle: Handle, label: String, selected: bool, visible: bool, depth: u8 },
}

/// What invalidates the browser's cached row list: the document revision (any create, modify,
/// erase, undo or redo bumps it), the selection (its marker is part of the rows), the expanded
/// sections, and the document name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowCacheKey {
    pub revision: u64,
    pub selection: Vec<Handle>,
    pub expanded: u8,
    pub doc_name: String,
}

/// Runtime (non-persisted) browser state: the row cache and the entity being renamed inline.
#[derive(Clone, Debug, Default)]
pub struct BrowserRuntime {
    pub cache: Option<(RowCacheKey, Vec<BrowserRow>)>,
    /// The entity being renamed; its row shows an inline text edit with `rename_buffer`.
    pub renaming: Option<Handle>,
    pub rename_buffer: String,
    /// How many times the row list has been rebuilt (test instrumentation: the count must not
    /// grow while only the mouse moves).
    pub rebuilds: u64,
}

/// Future phase (documented extension point, not implemented yet): a bottom pane listing every
/// operation of the session, backed by the engine's `history::OperationHistory` entries. It will
/// reuse this module's pattern — rows rebuilt only when a revision changes, never per frame.
pub fn expanded_bits(state: &BrowserState) -> u8 {
    (u8::from(state.doc_expanded) << 6)
        | (u8::from(state.origin_expanded) << 5)
        | (u8::from(state.ucs_expanded) << 4)
        | (u8::from(state.geom2d_expanded) << 3)
        | (u8::from(state.profiles_expanded) << 2)
        | (u8::from(state.solids_expanded) << 1)
        | u8::from(state.sketches_expanded)
}

/// The display name of an entity: the user's object name when set, else the type with the stable
/// handle (`Line (#1a)`). Handles are the stable identifiers shared by the tree, the drawing and
/// the undo/redo history.
pub fn entity_label(entity: &cadcraft_doc::Entity) -> String {
    match &entity.common.name {
        Some(name) if !name.is_empty() => name.clone(),
        _ => format!("{} (#{})", entity.kind.type_name(), entity.handle.0),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntityCategory {
    Geometry2D,
    Profile,
    SolidBody,
    Sketch,
}

fn classify_entity(kind: &EntityKind) -> EntityCategory {
    match kind {
        EntityKind::Solid3d(_) | EntityKind::Face3d(_) | EntityKind::Polyline3d(_) | EntityKind::Helix(_) => EntityCategory::SolidBody,
        EntityKind::Region(_) => EntityCategory::Profile,
        EntityKind::Insert(_) => EntityCategory::Sketch,
        _ => EntityCategory::Geometry2D,
    }
}

/// Build the flattened list of visible rows for virtualized rendering.
pub fn build_rows(doc: &Drawing, doc_name: &str, selection: &[Handle], state: &BrowserState) -> Vec<BrowserRow> {
    let selected_set: HashSet<Handle> = selection.iter().copied().collect();

    let mut geom2d = Vec::new();
    let mut profiles = Vec::new();
    let mut solids = Vec::new();
    let mut sketches = Vec::new();

    for entity in doc.model.iter() {
        let row = BrowserRow::EntityItem {
            handle: entity.handle,
            label: entity_label(entity),
            selected: selected_set.contains(&entity.handle),
            visible: entity.common.visible,
            depth: 2,
        };
        match classify_entity(&entity.kind) {
            EntityCategory::Geometry2D => geom2d.push(row),
            EntityCategory::Profile => profiles.push(row),
            EntityCategory::SolidBody => solids.push(row),
            EntityCategory::Sketch => sketches.push(row),
        }
    }

    let mut rows = Vec::with_capacity(16 + geom2d.len() + profiles.len() + solids.len() + sketches.len());
    rows.push(BrowserRow::SectionHeader {
        section: BrowserSection::Document,
        label: doc_name.to_string(),
        count: None,
        expanded: state.doc_expanded,
        depth: 0,
    });

    if !state.doc_expanded {
        return rows;
    }

    // Origin
    rows.push(BrowserRow::SectionHeader {
        section: BrowserSection::Origin,
        label: "Origin".to_string(),
        count: None,
        expanded: state.origin_expanded,
        depth: 1,
    });
    if state.origin_expanded {
        for axis in ["X Axis", "Y Axis", "Z Axis"] {
            rows.push(BrowserRow::StaticItem { label: axis.to_string(), depth: 2 });
        }
    }

    // UCS / Planes
    rows.push(BrowserRow::SectionHeader {
        section: BrowserSection::UcsPlanes,
        label: "UCS / Planes".to_string(),
        count: None,
        expanded: state.ucs_expanded,
        depth: 1,
    });
    if state.ucs_expanded {
        for plane in ["XY Plane", "XZ Plane", "YZ Plane"] {
            rows.push(BrowserRow::StaticItem { label: plane.to_string(), depth: 2 });
        }
    }

    // 2D Geometry
    rows.push(BrowserRow::SectionHeader {
        section: BrowserSection::Geometry2D,
        label: "2D Geometry".to_string(),
        count: Some(geom2d.len()),
        expanded: state.geom2d_expanded,
        depth: 1,
    });
    if state.geom2d_expanded {
        rows.extend(geom2d);
    }

    // Profiles (when present)
    if !profiles.is_empty() {
        rows.push(BrowserRow::SectionHeader {
            section: BrowserSection::Profiles,
            label: "Profiles".to_string(),
            count: Some(profiles.len()),
            expanded: state.profiles_expanded,
            depth: 1,
        });
        if state.profiles_expanded {
            rows.extend(profiles);
        }
    }

    // Solids / Bodies (when present)
    if !solids.is_empty() {
        rows.push(BrowserRow::SectionHeader {
            section: BrowserSection::SolidsBodies,
            label: "Solids / Bodies".to_string(),
            count: Some(solids.len()),
            expanded: state.solids_expanded,
            depth: 1,
        });
        if state.solids_expanded {
            rows.extend(solids);
        }
    }

    // Sketches (when present)
    if !sketches.is_empty() {
        rows.push(BrowserRow::SectionHeader {
            section: BrowserSection::Sketches,
            label: "Sketches".to_string(),
            count: Some(sketches.len()),
            expanded: state.sketches_expanded,
            depth: 1,
        });
        if state.sketches_expanded {
            rows.extend(sketches);
        }
    }

    rows
}

/// Apply a click on an entity row to `Session::selection`.
pub fn apply_entity_click(selection: &mut Vec<Handle>, handle: Handle, multi_select: bool) {
    if multi_select {
        if let Some(pos) = selection.iter().position(|&h| h == handle) {
            selection.remove(pos);
        } else {
            selection.push(handle);
        }
    } else {
        selection.clear();
        selection.push(handle);
    }
}

/// Render the collapsible Model Browser side panel. The row list is cached against the document
/// revision ([`RowCacheKey`]) and rebuilt only when the document, the selection, the expanded
/// sections or the document name change — never per frame.
pub fn show(app: &mut CadApp, ui: &mut egui::Ui) {
    if !app.ui.show_model_browser {
        return;
    }

    let t = Tokens::get();
    let response = egui::Panel::left("cc_model_browser")
        .resizable(true)
        .default_size(if app.ui.model_browser_width > 0.0 { app.ui.model_browser_width } else { PANEL_DEFAULT_WIDTH })
        .size_range(PANEL_MIN_WIDTH..=PANEL_MAX_WIDTH)
        .frame(egui::Frame::NONE.fill(t.panel).inner_margin(egui::Margin::symmetric(6, 6)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(crate::tl!("Navegador")).strong().color(t.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text("Hide Model Browser").clicked() {
                        // Persist the user's choice: entering the modeling workspace later keeps
                        // it closed until it is opened again (View ▸ 3D Object Browser).
                        app.ui.show_model_browser = false;
                        app.ui.model_browser_hidden_by_user = true;
                    }
                });
            });
            ui.separator();

            let Some(doc_state) = app.session.docs.get(app.session.active) else { return };
            let doc_name = format!("Drawing {}", app.session.active + 1);
            // Cached rows: rebuilt only when the document revision, the selection, the expanded
            // sections or the document name change (see `RowCacheKey`).
            let key = RowCacheKey {
                revision: doc_state.revision,
                selection: doc_state.selection.clone(),
                expanded: expanded_bits(&app.ui.model_browser),
                doc_name: doc_name.clone(),
            };
            if app.browser.cache.as_ref().is_none_or(|(cached, _)| *cached != key) {
                let rows = build_rows(doc_state.drawing(), &doc_name, &doc_state.selection, &app.ui.model_browser);
                app.browser.rebuilds += 1;
                app.browser.cache = Some((key, rows));
            }
            let Some((_, rows)) = app.browser.cache.as_ref() else { return };
            let total_rows = rows.len();
            // Borrow split: the panel closure below mutates app (selection, browser state), so
            // take a copy of the cached rows to render from.
            let rows = rows.clone();

            let mut toggle_section: Option<BrowserSection> = None;
            let mut clicked_entity: Option<(Handle, bool)> = None;
            let mut locate_entity: Option<Handle> = None;
            let mut toggle_visible: Option<(Handle, bool)> = None;
            let mut start_rename: Option<Handle> = None;
            let enter_pressed = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::Enter, pressed: true, .. })));
            let multi_select = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);

            egui::ScrollArea::vertical().id_salt("cc_model_browser_scroll").auto_shrink([false, false]).show_rows(
                ui,
                ROW_HEIGHT,
                total_rows,
                |ui, row_range| {
                    for idx in row_range {
                        let Some(row) = rows.get(idx) else { continue };
                        let indent = match row {
                            BrowserRow::SectionHeader { depth, .. } | BrowserRow::StaticItem { depth, .. } | BrowserRow::EntityItem { depth, .. } => {
                                f32::from(*depth) * 12.0
                            }
                        };

                        let desired = vec2(ui.available_width().max(120.0), ROW_HEIGHT);
                        let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
                        let is_selected = matches!(row, BrowserRow::EntityItem { selected: true, .. });

                        if is_selected {
                            ui.painter().rect_filled(rect, 3.0, t.accent.gamma_multiply(0.28));
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 3.0, t.control_hover.gamma_multiply(0.45));
                        }

                        let text_pos = egui::pos2(rect.left() + 4.0 + indent, rect.center().y);
                        match row {
                            BrowserRow::SectionHeader { section, label, count, expanded, .. } => {
                                let arrow = if *expanded { "▾" } else { "▸" };
                                let text = match count {
                                    Some(n) => format!("{arrow} {label} ({n})"),
                                    None => format!("{arrow} {label}"),
                                };
                                ui.painter().text(text_pos, egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(12.0), t.text);
                                if resp.clicked() {
                                    toggle_section = Some(*section);
                                }
                            }
                            BrowserRow::StaticItem { label, .. } => {
                                ui.painter().text(text_pos, egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(11.5), t.text_dim);
                            }
                            BrowserRow::EntityItem { handle, label, selected, visible, .. } => {
                                // Accessible label: screen readers and tests find rows by name.
                                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, *selected, label.clone()));
                                if app.browser.renaming == Some(*handle) {
                                    // Inline rename: the buffered text commits on Enter, Esc cancels.
                                    let edit = ui.put(
                                        rect,
                                        egui::TextEdit::singleline(&mut app.browser.rename_buffer)
                                            .desired_width(rect.width() - 12.0)
                                            .font(egui::FontId::proportional(11.5)),
                                    );
                                    if edit.lost_focus() || resp.clicked() && !edit.has_focus() {
                                        app.browser.renaming = None;
                                    }
                                } else {
                                    ui.painter().text(
                                        text_pos,
                                        egui::Align2::LEFT_CENTER,
                                        label,
                                        egui::FontId::proportional(11.5),
                                        if *selected {
                                            t.text
                                        } else if *visible {
                                            t.text_dim
                                        } else {
                                            t.text_dim.gamma_multiply(0.55)
                                        },
                                    );
                                    if resp.clicked() {
                                        clicked_entity = Some((*handle, multi_select));
                                    }
                                    if resp.double_clicked() {
                                        locate_entity = Some(*handle);
                                    }
                                    if resp.secondary_clicked() {
                                        start_rename = Some(*handle);
                                    }
                                    // Visibility eye (right edge) and rename pencil next to it.
                                    let eye = Rect::from_min_size(pos2(rect.right() - 34.0, rect.center().y - 7.0), vec2(14.0, 14.0));
                                    let eye_resp = ui.interact(eye, ui.id().with(("browser_eye", *handle)), Sense::click());
                                    icons::paint(ui.painter(), eye, if *visible { Icon::Bulb } else { Icon::BulbOff }, false);
                                    eye_resp
                                        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Visibility toggle".to_string()));
                                    if eye_resp.clicked() {
                                        toggle_visible = Some((*handle, !*visible));
                                    }
                                    let pen = Rect::from_min_size(pos2(rect.right() - 18.0, rect.center().y - 7.0), vec2(14.0, 14.0));
                                    let pen_resp = ui.interact(pen, ui.id().with(("browser_rename", *handle)), Sense::click());
                                    icons::paint(ui.painter(), pen, Icon::Text, false);
                                    pen_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Rename".to_string()));
                                    if pen_resp.clicked() {
                                        start_rename = Some(*handle);
                                    }
                                }
                            }
                        }
                    }
                },
            );

            if let Some(section) = toggle_section {
                app.ui.model_browser.toggle(section);
            }
            if let Some((handle, multi)) = clicked_entity {
                let mut selection = app.session.selection();
                apply_entity_click(&mut selection, handle, multi);
                app.session.set_selection(selection);
            }
            if let Some(handle) = locate_entity {
                let _ = app.run("zoom.object", serde_json::json!({ "handles": [handle.hex()] }));
            }
            if let Some((handle, visible)) = toggle_visible {
                let _ = app.run("properties.set", serde_json::json!({ "handles": [handle.hex()], "visible": visible }));
            }
            if let Some(handle) = start_rename {
                if app.browser.renaming == Some(handle) {
                    // Right-click on a renaming row: commit what is in the buffer.
                    let name = app.browser.rename_buffer.trim().to_string();
                    let _ = app.run("properties.set", serde_json::json!({ "handles": [handle.hex()], "name": name }));
                    app.browser.renaming = None;
                } else {
                    app.browser.rename_buffer =
                        app.session.doc().ok().and_then(|d| d.model.iter().find(|e| e.handle == handle)).map(|e| entity_label(e)).unwrap_or_default();
                    app.browser.renaming = Some(handle);
                }
            }
            if enter_pressed && let Some(handle) = app.browser.renaming {
                let name = app.browser.rename_buffer.trim().to_string();
                let _ = app.run("properties.set", serde_json::json!({ "handles": [handle.hex()], "name": name }));
                app.browser.renaming = None;
            }
        });
    // Persist the panel width the user chose (the panel state itself lives only in egui memory).
    let width = response.response.rect.width();
    if (app.ui.model_browser_width - width).abs() > 0.5 {
        app.ui.model_browser_width = width;
    }
}
