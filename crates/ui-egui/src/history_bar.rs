//! Virtualized bottom operation-history bar for the 3D modeling workspace.
//!
//! Connected to the session's real [`OperationHistory`](cadcraft_engine::history::OperationHistory):
//! every chip is a recorded document operation (creation, solids, booleans, transforms, property
//! and layer changes, renames, visibility), never a decorative list rebuilt from the entities.
//! The bar renders only the chips inside the scroll viewport, so its per-frame cost is
//! proportional to what is visible, not to the number of recorded operations. Clicking a chip
//! opens its details and can locate or select the affected entities that still exist.

use cadcraft_engine::history::HistoryEntry;

use crate::{
    CadApp,
    icons::{self, Icon},
    theme::{self, Tokens},
};

const CHIP_H: f32 = 22.0;
const CHIP_GAP: f32 = 4.0;
const BAR_H: f32 = 30.0;

/// Runtime (non-persisted) state of the history bar: the entry whose details are open. A copy is
/// kept so the details popup never scans the whole log on a frame.
#[derive(Clone, Debug, Default)]
pub struct HistoryUi {
    pub selected: Option<HistoryEntry>,
}

/// The icon of an operation, mirroring the ribbon's choices for the same commands.
fn icon_for(cmd: &str) -> Icon {
    match cmd {
        "line" => Icon::Line,
        "polyline" | "pline" => Icon::Polyline,
        "circle" => Icon::Circle,
        "arc" => Icon::Arc,
        "rectang" => Icon::Rectangle,
        "polygon" => Icon::Polygon,
        "ellipse" => Icon::Ellipse,
        "spline" => Icon::Spline,
        "hatch" | "gradient" => Icon::Hatch,
        "region" | "boundary" => Icon::Region,
        "text" | "dtext" => Icon::Text,
        "mtext" => Icon::MText,
        "move" => Icon::Move,
        "copy" => Icon::Copy,
        "rotate" => Icon::Rotate,
        "scale" => Icon::Scale,
        "mirror" => Icon::Mirror,
        "offset" => Icon::Offset,
        "trim" => Icon::Trim,
        "extend" => Icon::Extend,
        "fillet" => Icon::Fillet,
        "chamfer" => Icon::Chamfer,
        "explode" => Icon::Explode,
        "erase" => Icon::Erase,
        "stretch" => Icon::Stretch,
        "break" => Icon::Break,
        "join" => Icon::Join,
        "insert" => Icon::Insert,
        "block" => Icon::BlockCreate,
        "layer" => Icon::Layers,
        "properties" | "properties.set" | "chprop" | "matchprop" => Icon::Properties,
        "zoom" | "zoom.object" | "zoom.extents" => Icon::ZoomExtents,
        "pan" => Icon::Pan,
        // Solids, primitives, extrusions, revolutions and booleans share the ribbon's 3D icon.
        c if c.starts_with("solid.")
            || matches!(
                c,
                "box"
                    | "sphere"
                    | "cylinder"
                    | "cone"
                    | "wedge"
                    | "torus"
                    | "extrude"
                    | "revolve"
                    | "union"
                    | "subtract"
                    | "intersect"
                    | "sweep"
                    | "loft"
                    | "presspull"
            ) =>
        {
            Icon::Blocks
        }
        c if c.starts_with("ui.") || c.starts_with("workspace") => Icon::Workspace,
        _ => Icon::Plus,
    }
}

/// The chip's brief name: the operation's label in the active interface language.
fn brief_name(entry: &HistoryEntry) -> String {
    let translated = crate::i18n::t(&entry.summary);
    let mut chars = translated.chars();
    let head: String = chars.by_ref().take(21).collect();
    if chars.next().is_some() { format!("{head}…") } else { head }
}

/// Draw the operation history bar when `app.ui.show_history_bar` is enabled. The caller gates it
/// to the 3D modeling workspace: the 2D drafting space never reserves this space.
pub fn show(app: &mut CadApp, ui: &mut egui::Ui) {
    if !app.ui.show_history_bar {
        return;
    }
    let t = Tokens::get();
    let count = app.session.history().map_or(0, |h| h.len());

    let mut open_details: Option<HistoryEntry> = None;
    let mut hide = false;

    egui::Panel::bottom("cc_history_bar")
        .resizable(false)
        .exact_size(BAR_H)
        .frame(egui::Frame::new().fill(t.panel).stroke(egui::Stroke::new(1.0, t.border)).inner_margin(egui::Margin::symmetric(6, 3)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("{} ({count})", crate::tl!("History"))).font(theme::small()).color(t.text.gamma_multiply(0.6)));
                ui.separator();
                if count == 0 {
                    ui.label(egui::RichText::new(crate::tl!("No operations yet")).font(theme::small()).color(t.text.gamma_multiply(0.6)));
                } else {
                    // Fixed-stride chips keep the virtualization arithmetic exact: only the chips
                    // inside the viewport are laid out and painted, whatever the log's length.
                    let stride = chip_width() + CHIP_GAP;
                    egui::ScrollArea::horizontal().id_salt("cc_history_scroll").auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
                        ui.set_width((count as f32) * stride);
                        let first = ((viewport.min.x / stride).floor().max(0.0) as usize).min(count);
                        let last = ((viewport.max.x / stride).ceil().max(0.0) as usize + 1).min(count);
                        let top = ui.min_rect().top();
                        let left = ui.min_rect().left();
                        for idx in first..last {
                            // One entry at a time: the borrow of the session log ends before any
                            // mutation below, and only visible entries are ever cloned.
                            let Some(entry) = app.session.history().and_then(|h| h.entries().get(idx)).cloned() else { continue };
                            let x = left + (idx as f32) * stride;
                            let rect = egui::Rect::from_min_size(egui::pos2(x, top), egui::vec2(chip_width(), CHIP_H));
                            let resp = ui.interact(rect, ui.id().with(("history_chip", entry.seq)), egui::Sense::click());
                            // Failed operations are never presented as successful: a distinct
                            // warm color marks them, undone ones stay dimmed.
                            let fail_fg = egui::Color32::from_rgb(0xe0, 0x6c, 0x60);
                            let (bg, fg) = if entry.failed {
                                (t.control, fail_fg)
                            } else if entry.undone {
                                (t.control, t.text.gamma_multiply(0.5))
                            } else if entry.is_ui_only {
                                (t.control, t.text)
                            } else {
                                (t.tab_active, t.text)
                            };
                            ui.painter().rect(rect, 3.0, bg, egui::Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
                            let icon_rect = egui::Rect::from_min_size(egui::pos2(rect.left() + 3.0, rect.center().y - 7.0), egui::vec2(14.0, 14.0));
                            icons::paint(ui.painter(), icon_rect, icon_for(&entry.cmd), entry.undone || entry.failed);
                            let name = brief_name(&entry);
                            let text_pos = egui::pos2(icon_rect.right() + 3.0, rect.center().y);
                            ui.painter().text(text_pos, egui::Align2::LEFT_CENTER, &name, egui::FontId::proportional(11.0), fg);
                            if entry.undone {
                                // Struck through: this operation has been undone.
                                let w = ui.painter().layout_no_wrap(name, egui::FontId::proportional(11.0), fg).size().x;
                                let y = rect.center().y;
                                ui.painter().hline(text_pos.x..=(text_pos.x + w.min(rect.right() - text_pos.x - 3.0)), y, egui::Stroke::new(1.0, fg));
                            }
                            let state = if entry.failed {
                                crate::tl!("failed")
                            } else if entry.undone {
                                crate::tl!("undone")
                            } else {
                                crate::tl!("applied")
                            };
                            if resp.clicked() {
                                open_details = Some(entry.clone());
                            }
                            resp.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{} {}", entry.seq, entry.summary))
                            });
                            resp.on_hover_text(format!("#{} {} — {}", entry.seq, entry.summary, state));
                        }
                    });
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text(crate::tl!("Hide Operation History")).clicked() {
                        hide = true;
                    }
                });
            });
        });

    if hide {
        app.ui.show_history_bar = false;
        app.history_ui.selected = None;
    }
    if let Some(entry) = open_details {
        app.history_ui.selected = Some(entry);
    }

    // The details of the selected operation, with locate/select of the affected entities that
    // still exist in the document.
    let Some(sel) = app.history_ui.selected.clone() else { return };
    let mut close = false;
    let mut locate: Option<Vec<String>> = None;
    let mut select: Option<Vec<cadcraft_doc::Handle>> = None;
    egui::Window::new(crate::tl!("Operation Details"))
        .id(egui::Id::new("cc_history_details"))
        .collapsible(false)
        .resizable(false)
        .default_pos(egui::pos2(620.0, 500.0))
        .show(ui.ctx(), |ui| {
            ui.label(egui::RichText::new(format!("#{} {}", sel.seq, crate::i18n::t(&sel.summary))).strong());
            ui.label(format!("{}: {}", crate::tl!("Command"), sel.cmd));
            let state = if sel.failed {
                crate::tl!("failed")
            } else if sel.undone {
                crate::tl!("undone")
            } else {
                crate::tl!("applied")
            };
            ui.label(format!("{}: {}", crate::tl!("State"), state));
            ui.label(format!("{}: {}", crate::tl!("Affected entities"), sel.affected.len()));
            let shown = sel.affected.iter().take(8).map(|h| h.hex()).collect::<Vec<_>>().join(", ");
            if !shown.is_empty() {
                ui.label(shown);
            }
            ui.horizontal(|ui| {
                if ui.button(crate::tl!("Locate")).clicked() {
                    locate = Some(sel.affected.iter().map(|h| h.hex()).collect());
                }
                if ui.button(crate::tl!("Select")).clicked() {
                    select = Some(sel.affected.clone());
                }
                if ui.button(crate::tl!("Close")).clicked() {
                    close = true;
                }
            });
        });
    if close {
        app.history_ui.selected = None;
        return;
    }
    // Only entities that still exist can be located or selected; the rest are skipped.
    let existing: Vec<cadcraft_doc::Handle> =
        app.session.doc().map(|d| sel.affected.iter().copied().filter(|h| d.model.get(*h).is_some()).collect()).unwrap_or_default();
    if locate.is_some() && !existing.is_empty() {
        let handles: Vec<String> = existing.iter().map(|h| h.hex()).collect();
        let _ = app.run("zoom.object", serde_json::json!({ "handles": handles }));
    }
    if select.is_some() {
        app.session.set_selection(existing);
    }
}

/// The chip width: icon, brief name and padding at a fixed stride for exact virtualization.
fn chip_width() -> f32 {
    140.0
}
