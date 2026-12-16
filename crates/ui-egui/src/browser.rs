//! Collapsible, virtualized Model Browser (`Navegador`) side panel.
//!
//! Displays the active document hierarchy (Document, Origin, UCS/Planes, 2D Geometry,
//! Profiles, Solids/Bodies, and Sketches when present) using `egui::ScrollArea::show_rows`
//! so drawings with 1,000+ entities render with zero lag, and syncs selection with
//! `Session::selection`.

use std::collections::HashSet;

use cadcraft_doc::{Drawing, EntityKind, Handle};
use egui::{Sense, vec2};

use crate::CadApp;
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

/// Persistent UI state for the Model Browser panel.
#[derive(Clone, Debug)]
pub struct BrowserState {
    pub doc_expanded: bool,
    pub origin_expanded: bool,
    pub ucs_expanded: bool,
    pub geom2d_expanded: bool,
    pub profiles_expanded: bool,
    pub solids_expanded: bool,
    pub sketches_expanded: bool,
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
    EntityItem { handle: Handle, label: String, selected: bool, depth: u8 },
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
            label: format!("{} (#{})", entity.kind.type_name(), entity.handle.0),
            selected: selected_set.contains(&entity.handle),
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

/// Render the collapsible Model Browser side panel.
pub fn show(app: &mut CadApp, ui: &mut egui::Ui) {
    if !app.ui.show_model_browser {
        return;
    }

    let t = Tokens::get();
    egui::Panel::left("cc_model_browser")
        .resizable(true)
        .default_size(PANEL_DEFAULT_WIDTH)
        .size_range(PANEL_MIN_WIDTH..=PANEL_MAX_WIDTH)
        .frame(egui::Frame::NONE.fill(t.panel).inner_margin(egui::Margin::symmetric(6, 6)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Navegador").strong().color(t.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text("Hide Model Browser").clicked() {
                        app.ui.show_model_browser = false;
                    }
                });
            });
            ui.separator();

            let Some(doc_state) = app.session.docs.get(app.session.active) else { return };
            let doc_name = format!("Drawing {}", app.session.active + 1);
            let rows = build_rows(doc_state.drawing(), &doc_name, &doc_state.selection, &app.browser);
            let total_rows = rows.len();

            let mut toggle_section: Option<BrowserSection> = None;
            let mut clicked_entity: Option<(Handle, bool)> = None;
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
                            BrowserRow::EntityItem { handle, label, selected, .. } => {
                                ui.painter().text(
                                    text_pos,
                                    egui::Align2::LEFT_CENTER,
                                    label,
                                    egui::FontId::proportional(11.5),
                                    if *selected { t.text } else { t.text_dim },
                                );
                                if resp.clicked() {
                                    clicked_entity = Some((*handle, multi_select));
                                }
                            }
                        }
                    }
                },
            );

            if let Some(section) = toggle_section {
                app.browser.toggle(section);
            }
            if let Some((handle, multi)) = clicked_entity
                && let Some(doc_state) = app.session.docs.get_mut(app.session.active)
            {
                apply_entity_click(&mut doc_state.selection, handle, multi);
            }
        });
}
