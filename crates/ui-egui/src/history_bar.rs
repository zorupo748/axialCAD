//! Virtualized bottom operation history bar connected to `Session::history()`.

use crate::{
    CadApp,
    theme::{self, Tokens},
};

const CHIP_W: f32 = 108.0;
const CHIP_GAP: f32 = 4.0;
const STRIDE: f32 = CHIP_W + CHIP_GAP;

/// Draw the collapsible bottom operation history bar when `app.ui.show_history_bar` is enabled.
pub fn show(app: &mut CadApp, ui: &mut egui::Ui) {
    if !app.ui.show_history_bar {
        return;
    }
    let t = Tokens::get();
    let entries = app.session.history().map_or(&[][..], |h| h.entries());
    let count = entries.len();

    egui::Panel::bottom("cc_history_bar")
        .resizable(false)
        .exact_size(28.0)
        .frame(egui::Frame::new().fill(t.panel).stroke(egui::Stroke::new(1.0, t.border)).inner_margin(egui::Margin::symmetric(6, 3)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("History ({count})")).font(theme::small()).color(t.text.gamma_multiply(0.6)));
                ui.separator();
                if count == 0 {
                    ui.label(egui::RichText::new("No operations yet").font(theme::small()).color(t.text.gamma_multiply(0.6)));
                    return;
                }
                let total_w = (count as f32) * STRIDE;
                egui::ScrollArea::horizontal().id_salt("cc_history_scroll").auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
                    ui.set_width(total_w);
                    let first = ((viewport.min.x / STRIDE).floor().max(0.0) as usize).min(count);
                    let last = ((viewport.max.x / STRIDE).ceil().max(0.0) as usize + 1).min(count);
                    let top = ui.min_rect().top();
                    let left = ui.min_rect().left();
                    for (idx, entry) in entries.iter().enumerate().take(last).skip(first) {
                        let x = left + (idx as f32) * STRIDE;
                        let rect = egui::Rect::from_min_size(egui::pos2(x, top), egui::vec2(CHIP_W, 20.0));
                        let (bg, fg) = if entry.undone {
                            (t.control, t.text.gamma_multiply(0.5))
                        } else if entry.is_ui_only {
                            (t.control, t.text)
                        } else {
                            (t.tab_active, t.text)
                        };
                        ui.painter().rect(rect, 3.0, bg, egui::Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
                        let mut text = egui::RichText::new(format!("{}. {}", entry.seq, entry.cmd)).font(theme::small()).color(fg);
                        if entry.undone {
                            text = text.strikethrough();
                        }
                        ui.put(rect.shrink2(egui::vec2(4.0, 2.0)), egui::Label::new(text).truncate()).on_hover_text(format!(
                            "#{} {} ({})",
                            entry.seq,
                            entry.summary,
                            if entry.undone { "undone" } else { "active" }
                        ));
                    }
                });
            });
        });
}
