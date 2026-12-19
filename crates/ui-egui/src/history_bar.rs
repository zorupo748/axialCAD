//! Virtualized bottom operation-history bar for the 3D modeling workspace.
//!
//! Connected to the session's real [`OperationHistory`](cadcraft_engine::history::OperationHistory):
//! every chip is a recorded document operation (creation, solids, booleans, transforms, property
//! and layer changes, renames, visibility), never a decorative list rebuilt from the entities.
//! The bar renders only the chips inside the scroll viewport, so its per-frame cost is
//! proportional to what is visible, not to the number of recorded operations.
//!
//! The chips are compact tiles — the operation's icon above its brief name — coloured by
//! command family ([`history_chips`]): drawing, edit, solids, booleans, organization, with
//! undone, failed and selected states clearly distinguished by shape cues as well as colour.
//! The full details remain available on hover (tooltip), in the details window of the selected
//! operation, and as a summary of the selected operation in the bar's header.
//!
//! The open details are tied to the document they were opened in ([`HistorySelection::doc_uid`],
//! the stable `DocState::uid`): switching or closing the document cancels them, and executing
//! Locate/Select re-verifies the identity, so an operation of document A can never act on
//! document B even when handles collide. The details follow the log live (undo/redo state,
//! redo-branch truncation) through a revision-keyed cache, never a permanent static copy.

use cadcraft_doc::Handle;
use cadcraft_engine::history::HistoryEntry;

use crate::{
    CadApp, history_chips,
    icons::{self, Icon},
    theme::{self, Tokens},
};

/// Vertical padding around the chips row (panel inner margin 3+3, frame stroke 1+1, slack 2).
const BAR_PAD: f32 = 10.0;

/// Which operation's details are open: the document that owns it (stable session `uid`, never a
/// tab index, path or handle set) and the operation's stable sequence number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistorySelection {
    pub doc_uid: u64,
    pub seq: u64,
}

/// The actions the details window offers on the affected entities that still exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryAction {
    Locate,
    Select,
}

/// The resolved-details cache key: everything that can change what a sequence number means.
/// The document revision bumps on every edit, undo and redo; the log length changes on every
/// push and truncation (UI markers bump neither revision nor... they bump the length). Together
/// they invalidate the cache exactly when the log can have changed.
type CacheKey = (u64, u64, usize);

struct ResolvedCache {
    key: CacheKey,
    sel: HistorySelection,
    entry: Option<HistoryEntry>,
}

/// Runtime (non-persisted) state of the history bar.
#[derive(Default)]
pub struct HistoryUi {
    pub selected: Option<HistorySelection>,
    cache: Option<ResolvedCache>,
}

impl HistoryUi {
    /// Close the details and drop the resolved cache.
    pub fn clear(&mut self) {
        self.selected = None;
        self.cache = None;
    }

    /// The resolved entry of the current selection, when it still exists in the log.
    pub fn selected_entry(&self) -> Option<&HistoryEntry> {
        let c = self.cache.as_ref()?;
        if Some(c.sel) != self.selected {
            return None;
        }
        c.entry.as_ref()
    }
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
        // Grip editing records the mode actually executed ("grip move" from the interactive
        // session, "grip.move" from the JSON command); both spellings map to the mode's icon.
        "grip move" | "grip.move" => Icon::Move,
        "grip rotate" | "grip.rotate" => Icon::Rotate,
        "grip scale" | "grip.scale" => Icon::Scale,
        "grip mirror" | "grip.mirror" => Icon::Mirror,
        "grip stretch" | "grip.stretch" | "grip edit" | "grip" => Icon::Stretch,
        "erase.selection" | "erase selection" | "delete" => Icon::Erase,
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
        c if c.starts_with("layer") => Icon::Layers,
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

/// Ellipsize `translated` to `max_w` points, measured by `width`: only as much as genuinely
/// needed, never a fixed character count. Pub so tests can exercise the rule directly.
pub fn ellipsize_to_width(width: impl Fn(&str) -> f32, translated: &str, max_w: f32) -> String {
    if width(translated) <= max_w {
        return translated.to_string();
    }
    // Trim from the end until the name plus the ellipsis fits; never cut more than needed.
    let mut chars: Vec<char> = translated.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate: String = chars.iter().collect::<String>() + "…";
        if width(&candidate) <= max_w {
            return candidate;
        }
    }
    translated.chars().take(1).collect()
}

/// The chip's brief name: the operation's label in the active interface language, ellipsized
/// only when it genuinely exceeds the chip's width (measured in points, so it stays correct at
/// any DPI scale or font). The full name stays in the tooltip, the header summary and the
/// details window.
fn brief_name(painter: &egui::Painter, entry: &HistoryEntry) -> String {
    let font = egui::FontId::proportional(history_chips::NAME_FONT);
    ellipsize_to_width(
        |s| painter.layout_no_wrap(s.to_owned(), font.clone(), egui::Color32::WHITE).size().x,
        crate::i18n::t(&entry.summary),
        history_chips::CHIP_W - 8.0,
    )
}

/// The state text of an entry.
fn state_text(entry: &HistoryEntry) -> &'static str {
    if entry.failed {
        crate::tl!("failed")
    } else if entry.undone {
        crate::tl!("undone")
    } else {
        crate::tl!("applied")
    }
}

/// Execute Locate/Select for a selection, re-verifying the document identity at execution time.
/// This is the second protection beyond the frame-level cancel: even if a stale selection
/// reached here, it can only act on the document that owns it, and only while the operation
/// still exists in that document's log. Returns whether the action ran.
pub fn run_action(app: &mut CadApp, sel: HistorySelection, action: HistoryAction) -> bool {
    // Everything read from the session happens in this scope, so the mutable actions below
    // never hold a borrow.
    let existing: Vec<Handle> = {
        let Some(st) = app.session.docs.get(app.session.active) else { return false };
        if st.uid != sel.doc_uid {
            return false; // never act on another document, even with colliding handles
        }
        let Some(entry) = st.history.entries().iter().find(|e| e.seq == sel.seq) else { return false };
        entry.affected.iter().copied().filter(|h| st.doc.model.get(*h).is_some()).collect()
    };
    match action {
        HistoryAction::Locate => {
            if existing.is_empty() {
                return false;
            }
            let handles: Vec<String> = existing.iter().map(|h| h.hex()).collect();
            let _ = app.run("zoom.object", serde_json::json!({ "handles": handles }));
        }
        HistoryAction::Select => {
            app.session.set_selection(existing);
        }
    }
    true
}

/// Resolve the selected entry live against the active document's log. The log is scanned only
/// when the document, its revision or the log's length changed since the last lookup — never on
/// every frame (P1). When the operation disappeared (redo-branch truncation removed it), the
/// selection is cleared rather than showing a stale copy; sequence numbers are never reused, so
/// no other operation can be mistaken for it.
fn refresh_resolved(app: &mut CadApp, doc_uid: Option<u64>) {
    let (Some(sel), Some(uid)) = (app.history_ui.selected, doc_uid) else {
        return;
    };
    let (revision, len) = app.session.docs.get(app.session.active).map(|d| (d.revision, d.history.len())).unwrap_or((0, 0));
    let key: CacheKey = (uid, revision, len);
    let stale = app.history_ui.cache.as_ref().is_none_or(|c| c.key != key || c.sel != sel);
    if stale {
        let entry = app.session.history().and_then(|h| h.entries().iter().find(|e| e.seq == sel.seq)).cloned();
        app.history_ui.cache = Some(ResolvedCache { key, sel, entry });
    }
    if app.history_ui.cache.as_ref().is_some_and(|c| c.entry.is_none()) {
        app.history_ui.clear();
    }
}

/// Draw the operation history bar when `app.ui.show_history_bar` is enabled. The caller gates it
/// to the 3D modeling workspace: the 2D drafting space never reserves this space.
pub fn show(app: &mut CadApp, ui: &mut egui::Ui) {
    if !app.ui.show_history_bar {
        return;
    }
    let t = Tokens::get();

    // Root cause of the clipped chips: the bar's content area must hold the chip row AND the
    // horizontal scroll bar. egui's default scroll style floats the bar (10 pt) over the
    // content, so a fixed 30 pt panel left only 24 pt for 22 pt chips plus the overlaying bar.
    // Derive the height from the active style instead of a constant, so it stays correct at any
    // DPI scale or font size: chips + scroll bar + padding.
    let scroll = ui.style().spacing.scroll;
    let bar_h = history_chips::CHIP_H + scroll.bar_width + BAR_PAD;

    // The active document's stable identity. No document: no chips, no details.
    let doc_uid = app.session.docs.get(app.session.active).map(|d| d.uid);
    // P0: the details belong to the document they were opened in; switching or closing the
    // document cancels them before they can act on another drawing.
    if let Some(sel) = app.history_ui.selected
        && Some(sel.doc_uid) != doc_uid
    {
        app.history_ui.clear();
    }
    // Resolve before painting, so the header summary and the details window always describe the
    // current log state (undo/redo, redo-branch truncation) on the same frame.
    refresh_resolved(app, doc_uid);

    let count = app.session.history().map_or(0, |h| h.len());
    let mut open_details: Option<HistorySelection> = None;
    let mut hide = false;

    egui::Panel::bottom("cc_history_bar")
        .resizable(false)
        .exact_size(bar_h)
        .frame(egui::Frame::new().fill(t.panel).stroke(egui::Stroke::new(1.0, t.border)).inner_margin(egui::Margin::symmetric(6, 3)))
        .show(ui, |ui| {
            // Deterministic geometry: header at the left, hide button at the right, and the chip
            // scroll area in an exact rect between them. A horizontal layout let the ScrollArea
            // collapse towards its content height, which is what clipped the chips; an exact
            // child rect cannot.
            let content = ui.max_rect();
            let close_w = 24.0_f32.min(content.width() * 0.1);
            // The header reserves exactly what its content needs: the counter and, only while an
            // operation is selected, its summary. With no selection there is no reserved space:
            // the first chip starts right after the counter and the chips grow rightwards.
            let small = theme::small();
            let counter_text = format!("{} ({count})", crate::tl!("History"));
            let text_w = |s: &str| ui.painter().layout_no_wrap(s.to_owned(), small.clone(), t.text).size().x;
            let counter_w = text_w(&counter_text);
            let summary_text =
                app.history_ui.selected_entry().map(|entry| format!("#{} {} — {}", entry.seq, crate::i18n::t(&entry.summary), state_text(entry)));
            let summary_w = summary_text.as_deref().map_or(0.0, text_w);
            let desired_w = counter_w + 12.0 + if summary_text.is_some() { 6.0 + summary_w } else { 0.0 };
            // Never invert the rects on a tiny window, and always leave room for ~one chip.
            let room = (content.width() - close_w - 60.0).max(counter_w + 12.0);
            let label_w = desired_w.clamp(counter_w + 12.0, room);
            let label_rect = egui::Rect::from_min_max(content.left_top(), egui::pos2(content.left() + label_w, content.bottom()));
            let close_rect = egui::Rect::from_min_max(egui::pos2(content.right() - close_w, content.top()), content.right_bottom());
            let scroll_rect =
                egui::Rect::from_min_max(egui::pos2(label_rect.right() + 4.0, content.top()), egui::pos2(close_rect.left() - 4.0, content.bottom()));

            let mut label_ui = ui.new_child(egui::UiBuilder::new().max_rect(label_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
            label_ui.label(egui::RichText::new(&counter_text).font(small.clone()).color(t.text.gamma_multiply(0.6)));
            // The selected operation's summary in the header: sequence, full translated name and
            // live state. It truncates visually when space is tight; the tooltip and the details
            // window always carry the full text.
            if let Some(summary) = &summary_text {
                label_ui.add_space(6.0);
                label_ui.add(egui::Label::new(egui::RichText::new(summary).font(small.clone()).color(t.text)).truncate());
            }
            let mut close_ui = ui.new_child(egui::UiBuilder::new().max_rect(close_rect).layout(egui::Layout::right_to_left(egui::Align::Center)));
            if close_ui.small_button("×").on_hover_text(crate::tl!("Hide Operation History")).clicked() {
                hide = true;
            }

            if count == 0 {
                let mut empty_ui =
                    ui.new_child(egui::UiBuilder::new().max_rect(scroll_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
                empty_ui.label(egui::RichText::new(crate::tl!("No operations yet")).font(theme::small()).color(t.text.gamma_multiply(0.6)));
                return;
            }

            // Solid, compact scroll bar: egui's default floating bar overlays the bottom of the
            // content, which is what clipped the chips. A solid bar reserves its own space inside
            // the exact rect above, so chips and bar never overlap, at any DPI scale.
            // stick_to_right: new operations scroll into view automatically while the user is at
            // the end of the history; once the user scrolls back to consult earlier operations
            // the view stays where they left it (egui semantics).
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(scroll_rect).layout(egui::Layout::top_down(egui::Align::LEFT)));
            child.style_mut().spacing.scroll = egui::style::ScrollStyle {
                floating: false,
                bar_width: 6.0,
                bar_inner_margin: 2.0,
                bar_outer_margin: 0.0,
                ..egui::style::ScrollStyle::solid()
            };
            // Fixed-stride chips keep the virtualization arithmetic exact: only the chips inside
            // the viewport are laid out and painted, whatever the log's length.
            let stride = history_chips::stride();
            egui::ScrollArea::horizontal().id_salt("cc_history_scroll").auto_shrink([false, false]).stick_to_right(true).show_viewport(
                &mut child,
                |ui, viewport| {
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
                        let rect = egui::Rect::from_min_size(egui::pos2(x, top), egui::vec2(history_chips::CHIP_W, history_chips::CHIP_H));
                        let resp = ui.interact(rect, ui.id().with(("history_chip", entry.seq)), egui::Sense::click());
                        let selected = app.history_ui.selected.is_some_and(|s| Some(s.doc_uid) == doc_uid && s.seq == entry.seq);
                        // Family colour for the operation, with failed, undone and selected states
                        // resolved on top of it (shape cues included, never colour alone).
                        let style = history_chips::chip_style(&entry.cmd, entry.failed, entry.undone, entry.is_ui_only, selected, resp.hovered(), &t);
                        let p = ui.painter();
                        p.rect(rect, 3.0, style.bg, egui::Stroke::new(style.border_w, style.border), egui::StrokeKind::Inside);
                        if selected {
                            // An outer ring in the theme's ink colour: no family uses it, so the
                            // selected chip stays distinguishable from every family tint.
                            p.rect(rect.expand(2.0), 4.0, egui::Color32::TRANSPARENT, egui::Stroke::new(2.0, t.text), egui::StrokeKind::Inside);
                        }
                        // The operation's icon above its brief name.
                        let icon_rect = egui::Rect::from_center_size(
                            egui::pos2(rect.center().x, rect.top() + 3.0 + history_chips::CHIP_ICON / 2.0),
                            egui::vec2(history_chips::CHIP_ICON, history_chips::CHIP_ICON),
                        );
                        icons::paint(p, icon_rect, icon_for(&entry.cmd), style.dim_icon);
                        // The brief name below the icon, clipped to the chip so a long translated
                        // name can never bleed into its neighbours.
                        let name = brief_name(ui.painter(), &entry);
                        let font = egui::FontId::proportional(history_chips::NAME_FONT);
                        let name_pos = egui::pos2(rect.center().x, rect.top() + 29.0);
                        let p = p.with_clip_rect(rect);
                        p.text(name_pos, egui::Align2::CENTER_CENTER, &name, font.clone(), style.fg);
                        if style.strike {
                            // Struck through: this operation has been undone.
                            let w = p.layout_no_wrap(name, font, style.fg).size().x;
                            p.hline(name_pos.x - w / 2.0..=name_pos.x + w / 2.0, name_pos.y, egui::Stroke::new(1.0, style.fg));
                        }
                        if style.badge {
                            // Failed operations carry a "!" badge: a shape cue on top of the
                            // stronger tint and thicker border.
                            p.text(
                                egui::pos2(rect.right() - 4.0, rect.top() + 2.0),
                                egui::Align2::RIGHT_TOP,
                                "!",
                                egui::FontId::proportional(12.0),
                                t.text,
                            );
                        }
                        if resp.clicked()
                            && let Some(uid) = doc_uid
                        {
                            open_details = Some(HistorySelection { doc_uid: uid, seq: entry.seq });
                        }
                        let origin = origin_text(app, &entry);
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{} {}", entry.seq, entry.summary)));
                        resp.on_hover_text(format!("#{} {} — {} — {}", entry.seq, entry.summary, state_text(&entry), origin));
                    }
                },
            );
        });

    if hide {
        app.ui.show_history_bar = false;
        app.ui.history_bar_hidden_by_user = true;
        app.history_ui.clear();
    }
    if let Some(sel) = open_details {
        app.history_ui.selected = Some(sel);
        app.history_ui.cache = None;
        // Resolve immediately so the details window opens on the same frame as the click.
        refresh_resolved(app, doc_uid);
    }

    // The details of the selected operation, live from the resolved entry.
    let Some(sel) = app.history_ui.selected else { return };
    let Some(entry) = app.history_ui.selected_entry().cloned() else { return };
    let file_seq_max = app.session.docs.get(app.session.active).map_or(0, |d| d.history_file_seq_max);
    let mut close = false;
    let mut action: Option<HistoryAction> = None;
    egui::Window::new(crate::tl!("Operation Details"))
        .id(egui::Id::new("cc_history_details"))
        .collapsible(false)
        .resizable(false)
        .default_pos(egui::pos2(620.0, 500.0))
        .show(ui.ctx(), |ui| {
            ui.label(egui::RichText::new(format!("#{} {}", entry.seq, crate::i18n::t(&entry.summary))).strong());
            ui.label(format!("{}: {}", crate::tl!("Command"), entry.cmd));
            ui.label(format!("{}: {}", crate::tl!("State"), state_text(&entry)));
            // P1: say clearly whether this operation comes from the file (no undo snapshot in
            // this session) or was performed in this session (undo/redo available).
            let origin = if entry.seq <= file_seq_max && file_seq_max > 0 {
                crate::tl!("Loaded from file — no undo snapshot in this session")
            } else {
                crate::tl!("Session operation — undo/redo available")
            };
            ui.label(origin);
            ui.label(format!("{}: {}", crate::tl!("Affected entities"), entry.affected.len()));
            let shown = entry.affected.iter().take(8).map(|h| h.hex()).collect::<Vec<_>>().join(", ");
            if !shown.is_empty() {
                ui.label(shown);
            }
            ui.horizontal(|ui| {
                if ui.button(crate::tl!("Locate")).clicked() {
                    action = Some(HistoryAction::Locate);
                }
                if ui.button(crate::tl!("Select")).clicked() {
                    action = Some(HistoryAction::Select);
                }
                if ui.button(crate::tl!("Close")).clicked() {
                    close = true;
                }
            });
        });
    if close {
        app.history_ui.clear();
        return;
    }
    if let Some(a) = action {
        // run_action re-verifies the document identity and the operation's existence.
        run_action(app, sel, a);
    }
}

/// The origin text of an entry for tooltips: from the file (no snapshot this session) or
/// performed in this session.
fn origin_text(app: &CadApp, entry: &HistoryEntry) -> &'static str {
    let file_seq_max = app.session.docs.get(app.session.active).map_or(0, |d| d.history_file_seq_max);
    if entry.seq <= file_seq_max && file_seq_max > 0 {
        crate::tl!("Loaded from file — no undo snapshot in this session")
    } else {
        crate::tl!("Session operation — undo/redo available")
    }
}
