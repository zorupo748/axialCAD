//! Start page catalog UI: virtual folders, views, multi-select, drag-and-drop, and search.

use egui::{Color32, Rect, Sense, Stroke, pos2, vec2};

use crate::CadApp;
use crate::catalog::{CatalogEntry, CatalogFolder, CatalogView, DEFAULT_FOLDER_COLOR, FOLDER_COLORS, FolderDialogState, folder_color32};
use crate::theme::Tokens;

#[derive(Default)]
struct PendingActions {
    open_path: Option<String>,
    toggle_pin: Option<String>,
    remove_from_catalog: Vec<String>,
    trash_target: Option<(String, String)>,
    locate_entry_id: Option<String>,
    add_to_folder: Option<Option<String>>,
    move_to_folder: Option<(Vec<String>, Option<String>)>,
    toggle_select: Option<String>,
    toggle_collapse: Option<String>,
    open_folder_dialog: Option<FolderDialogState>,
    delete_folder_id: Option<String>,
    drop_target_folder: Option<Option<String>>,
}

/// Render the Start page catalog area (toolbar, views, folders, grid/list, drag-and-drop, modal).
pub fn render(app: &mut CadApp, ui: &mut egui::Ui, main_rect: Rect) {
    let t = Tokens::get();

    // Keep catalog seeded from recent/pinned files (including tests that mutate those lists directly).
    app.ui.catalog.seed_from_legacy(&app.ui.pinned_files, &app.ui.recent_files);
    app.ui.selected_model_ids.retain(|id| app.ui.catalog.entry_by_id(id).is_some());
    app.prune_thumbnail_textures();

    let mut actions = PendingActions::default();
    let can_pick_files = !app.services.no_file_system && (app.services.pick_open.is_some() || app.services.pick_async.is_some());

    ui.scope_builder(egui::UiBuilder::new().max_rect(main_rect), |ui| {
        // Row 1: Title, Search, Grid/List toggle
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(crate::tl!("My Drawings")).font(egui::FontId::proportional(22.0)).color(t.text));
            ui.add_space(16.0);

            ui.label(egui::RichText::new(crate::tl!("Search:")).color(t.text_dim));
            ui.add(
                egui::TextEdit::singleline(&mut app.ui.start_search).desired_width(220.0).hint_text(crate::tl!("Filter by name, path, or folder...")),
            );
            if !app.ui.start_search.is_empty() && ui.small_button("×").clicked() {
                app.ui.start_search.clear();
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.selectable_label(!app.ui.start_grid_view, crate::tl!("List")).clicked() {
                    app.ui.start_grid_view = false;
                }
                if ui.selectable_label(app.ui.start_grid_view, crate::tl!("Grid")).clicked() {
                    app.ui.start_grid_view = true;
                }
            });
        });

        ui.add_space(8.0);

        // Row 2: Views (All | Favorites | Unfiled) + New Folder + Add Drawings
        ui.horizontal(|ui| {
            for (view, label) in [
                (CatalogView::All, crate::tl!("All")),
                (CatalogView::Favorites, crate::tl!("Favorites")),
                (CatalogView::Unfiled, crate::tl!("Unfiled")),
            ] {
                if ui.selectable_label(app.ui.catalog_view == view, label).clicked() {
                    app.ui.catalog_view = view;
                }
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if can_pick_files && ui.button(crate::tl!("+ Add Drawings...")).clicked() {
                    let target = match app.ui.catalog_view {
                        CatalogView::All | CatalogView::Favorites | CatalogView::Unfiled => None,
                    };
                    actions.add_to_folder = Some(target);
                }
                if ui.button(crate::tl!("+ New Folder")).clicked() {
                    actions.open_folder_dialog =
                        Some(FolderDialogState { editing_id: None, name: String::new(), color: DEFAULT_FOLDER_COLOR.to_string(), error: None });
                }
            });
        });

        // Row 3: Multi-selection action bar
        if !app.ui.selected_model_ids.is_empty() {
            ui.add_space(6.0);
            let sel_count = app.ui.selected_model_ids.len();
            let sel_ids = app.ui.selected_model_ids.clone();
            let any_in_folder = sel_ids.iter().any(|id| app.ui.catalog.entry_by_id(id).is_some_and(|e| e.folder_id.is_some()));
            let folders_snapshot = app.ui.catalog.folders.clone();

            egui::Frame::NONE.fill(t.panel).stroke(Stroke::new(1.0, t.accent)).corner_radius(4.0).inner_margin(egui::Margin::symmetric(10, 6)).show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("{sel_count} {}", crate::tl!("selected"))).color(t.text));
                        ui.separator();

                        ui.menu_button(crate::tl!("Move to Folder..."), |ui| {
                            if folders_snapshot.is_empty() {
                                ui.label(egui::RichText::new(crate::tl!("No folders yet")).color(t.text_dim));
                            }
                            for folder in &folders_snapshot {
                                let label = format!("● {}", folder.name);
                                if ui.button(egui::RichText::new(label).color(folder_color32(&folder.color))).clicked() {
                                    actions.move_to_folder = Some((sel_ids.clone(), Some(folder.id.clone())));
                                    ui.close();
                                }
                            }
                            if any_in_folder {
                                ui.separator();
                                if ui.button(crate::tl!("Unfiled")).clicked() {
                                    actions.move_to_folder = Some((sel_ids.clone(), None));
                                    ui.close();
                                }
                            }
                        });

                        if any_in_folder && ui.button(crate::tl!("Remove from Folder")).clicked() {
                            actions.move_to_folder = Some((sel_ids.clone(), None));
                        }
                        if ui.button(crate::tl!("Remove from Catalog")).clicked() {
                            actions.remove_from_catalog.extend(sel_ids.clone());
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button(crate::tl!("Clear Selection")).clicked() {
                                app.ui.selected_model_ids.clear();
                            }
                        });
                    });
                },
            );
        }

        ui.add_space(10.0);

        let ordered_entries = ordered_catalog_entries(app);
        let query = app.ui.start_search.trim().to_lowercase();

        if ordered_entries.is_empty() && app.ui.catalog.folders.is_empty() {
            render_empty_state(ui, &t);
            return;
        }

        let ctx = ui.ctx().clone();
        let is_dragging = !app.ui.dragging_models.is_empty();
        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        let pointer_released = ctx.input(|i| i.pointer.any_released());

        egui::ScrollArea::vertical().id_salt("start_recents_scroll").show(ui, |ui| {
            if !query.is_empty() {
                // Global search across all models, showing each result's folder pill.
                let matches: Vec<CatalogEntry> = ordered_entries
                    .into_iter()
                    .filter(|e| {
                        let fname = crate::menus::file_name(&e.path).to_lowercase();
                        let path_lc = e.path.to_lowercase();
                        let folder_lc = e
                            .folder_id
                            .as_deref()
                            .and_then(|fid| app.ui.catalog.folder_by_id(fid))
                            .map(|f| f.name.to_lowercase())
                            .unwrap_or_default();
                        fname.contains(&query) || path_lc.contains(&query) || folder_lc.contains(&query)
                    })
                    .collect();

                if matches.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(60.0);
                        ui.label(egui::RichText::new(crate::tl!("No matching drawings.")).color(t.text_dim));
                    });
                } else {
                    render_entry_collection(app, ui, &ctx, &matches, true, can_pick_files, &mut actions);
                }
            } else {
                match app.ui.catalog_view {
                    CatalogView::Favorites => {
                        let favs: Vec<CatalogEntry> = ordered_entries.into_iter().filter(|e| app.ui.pinned_files.contains(&e.path)).collect();
                        if favs.is_empty() {
                            ui.vertical_centered(|ui| {
                                ui.add_space(60.0);
                                ui.label(egui::RichText::new(crate::tl!("No favorite drawings yet.")).color(t.text_dim));
                            });
                        } else {
                            render_entry_collection(app, ui, &ctx, &favs, true, can_pick_files, &mut actions);
                        }
                    }
                    CatalogView::Unfiled => {
                        let unfiled: Vec<CatalogEntry> = ordered_entries.into_iter().filter(|e| e.folder_id.is_none()).collect();
                        if unfiled.is_empty() {
                            ui.vertical_centered(|ui| {
                                ui.add_space(60.0);
                                ui.label(egui::RichText::new(crate::tl!("No unfiled drawings.")).color(t.text_dim));
                            });
                        } else {
                            render_entry_collection(app, ui, &ctx, &unfiled, false, can_pick_files, &mut actions);
                        }
                    }
                    CatalogView::All => {
                        let folders = app.ui.catalog.folders.clone();
                        for folder in &folders {
                            let folder_entries: Vec<CatalogEntry> =
                                ordered_entries.iter().filter(|e| e.folder_id.as_deref() == Some(folder.id.as_str())).cloned().collect();

                            render_folder_header(
                                ui,
                                folder,
                                folder_entries.len(),
                                can_pick_files,
                                is_dragging,
                                pointer_pos,
                                pointer_released,
                                &mut actions,
                            );

                            if !folder.collapsed {
                                if folder_entries.is_empty() {
                                    ui.horizontal(|ui| {
                                        ui.add_space(20.0);
                                        ui.label(egui::RichText::new(crate::tl!("Empty folder")).small().color(t.text_faint));
                                    });
                                    ui.add_space(6.0);
                                } else {
                                    render_entry_collection(app, ui, &ctx, &folder_entries, false, can_pick_files, &mut actions);
                                }
                            }
                            ui.add_space(8.0);
                        }

                        let unfiled: Vec<CatalogEntry> = ordered_entries.into_iter().filter(|e| e.folder_id.is_none()).collect();
                        if !folders.is_empty() {
                            render_unfiled_header(ui, unfiled.len(), is_dragging, pointer_pos, pointer_released, &mut actions);
                        }
                        if !unfiled.is_empty() {
                            render_entry_collection(app, ui, &ctx, &unfiled, false, can_pick_files, &mut actions);
                        }
                    }
                }
            }
        });
    });

    // Floating drag indicator
    if !app.ui.dragging_models.is_empty() {
        if let Some(pos) = ui.ctx().input(|i| i.pointer.hover_pos()) {
            let count = app.ui.dragging_models.len();
            let text = if count == 1 { crate::tl!("Moving 1 drawing").to_string() } else { format!("{} {count}", crate::tl!("Moving drawings:")) };
            let badge = Rect::from_min_size(pos + vec2(14.0, 14.0), vec2(150.0, 24.0));
            let layer_painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, ui.id().with("drag_badge")));
            layer_painter.rect_filled(badge, 4.0, t.panel);
            layer_painter.rect_stroke(badge, 4.0, Stroke::new(1.5, t.accent), egui::StrokeKind::Inside);
            layer_painter.text(badge.center(), egui::Align2::CENTER_CENTER, text, crate::theme::small(), t.text);
        }
        if ui.ctx().input(|i| i.pointer.any_released()) {
            if let Some(target_folder) = actions.drop_target_folder.take() {
                let dragged = std::mem::take(&mut app.ui.dragging_models);
                app.ui.catalog.move_entries_to_folder(&dragged, target_folder.as_deref());
            } else {
                app.ui.dragging_models.clear();
            }
        }
    }

    // Apply deferred actions
    if let Some(fid) = actions.toggle_collapse {
        app.ui.catalog.toggle_folder_collapsed(&fid);
    }
    if let Some(fid) = actions.delete_folder_id {
        app.ui.catalog.delete_folder(&fid);
    }
    if let Some(dlg) = actions.open_folder_dialog {
        app.ui.folder_dialog = Some(dlg);
    }
    if let Some(entry_id) = actions.toggle_select {
        if let Some(pos) = app.ui.selected_model_ids.iter().position(|id| id == &entry_id) {
            app.ui.selected_model_ids.remove(pos);
        } else {
            app.ui.selected_model_ids.push(entry_id);
        }
    }
    if let Some((ids, target)) = actions.move_to_folder {
        app.ui.catalog.move_entries_to_folder(&ids, target.as_deref());
    }
    if !actions.remove_from_catalog.is_empty() {
        app.catalog_remove_entries(&actions.remove_from_catalog);
    }
    if let Some(path) = actions.toggle_pin {
        app.toggle_pinned(&path);
    }
    if let Some((path, fname)) = actions.trash_target {
        let is_open = crate::chrome::is_file_open_in_cadcraft(app, &path);
        app.ui.pending_trash = Some(crate::PendingTrash { path, filename: fname, is_open_in_cadcraft: is_open, error: None });
    }
    if let Some(target_folder) = actions.add_to_folder {
        let dir = app.ui.default_drawings_dir.clone();
        app.pick_file_async(crate::FileDialogSpec { kind: crate::FileDialogKind::Open, name: String::new(), dir }, move |app, picked| {
            if let Some(picked) = picked {
                app.catalog_add_drawing(&picked, target_folder.as_deref());
            }
        });
    }
    if let Some(entry_id) = actions.locate_entry_id {
        let dir = app.ui.default_drawings_dir.clone();
        app.pick_file_async(crate::FileDialogSpec { kind: crate::FileDialogKind::Open, name: String::new(), dir }, move |app, picked| {
            if let Some(picked) = picked {
                app.catalog_relocate_entry(&entry_id, &picked);
            }
        });
    }
    if let Some(path) = actions.open_path {
        app.open_path(&path);
    }

    render_folder_dialog(app, ui.ctx());
}

fn render_empty_state(ui: &mut egui::Ui, t: &Tokens) {
    ui.vertical_centered(|ui| {
        ui.add_space(80.0);
        ui.label(egui::RichText::new(crate::tl!("There is nothing here yet.")).font(egui::FontId::proportional(18.0)).color(t.text));
        ui.add_space(8.0);
        ui.label(egui::RichText::new(crate::tl!("To get started, create or open a drawing.")).color(t.text_dim));
    });
}

/// Order catalog entries preserving pinned favorites first, then recent order, then remaining catalog entries.
fn ordered_catalog_entries(app: &CadApp) -> Vec<CatalogEntry> {
    let mut ordered = Vec::with_capacity(app.ui.catalog.entries.len());
    let mut seen = std::collections::HashSet::new();

    for p in &app.ui.pinned_files {
        if let Some(entry) = app.ui.catalog.entry_by_path(p)
            && seen.insert(entry.id.clone())
        {
            ordered.push(entry.clone());
        }
    }
    for p in &app.ui.recent_files {
        if let Some(entry) = app.ui.catalog.entry_by_path(p)
            && seen.insert(entry.id.clone())
        {
            ordered.push(entry.clone());
        }
    }
    for entry in &app.ui.catalog.entries {
        if seen.insert(entry.id.clone()) {
            ordered.push(entry.clone());
        }
    }
    ordered
}

fn paint_chevron(p: &egui::Painter, center: egui::Pos2, collapsed: bool, color: Color32) {
    let s = 4.0;
    let pts = if collapsed {
        vec![pos2(center.x - 2.0, center.y - s), pos2(center.x + 3.0, center.y), pos2(center.x - 2.0, center.y + s)]
    } else {
        vec![pos2(center.x - s, center.y - 2.0), pos2(center.x, center.y + 3.0), pos2(center.x + s, center.y - 2.0)]
    };
    p.add(egui::Shape::line(pts, Stroke::new(1.8, color)));
}

fn paint_menu_dots(p: &egui::Painter, center: egui::Pos2, color: Color32) {
    for dx in [-4.5, 0.0, 4.5] {
        p.circle_filled(pos2(center.x + dx, center.y), 1.5, color);
    }
}

fn paint_checkmark(p: &egui::Painter, r: Rect, color: Color32) {
    let c = r.center();
    let pts = vec![pos2(c.x - 4.0, c.y), pos2(c.x - 1.0, c.y + 3.5), pos2(c.x + 4.5, c.y - 3.5)];
    p.add(egui::Shape::line(pts, Stroke::new(1.8, color)));
}

#[allow(clippy::too_many_arguments)]
fn render_folder_header(
    ui: &mut egui::Ui,
    folder: &CatalogFolder,
    count: usize,
    can_pick_files: bool,
    is_dragging: bool,
    pointer_pos: Option<egui::Pos2>,
    pointer_released: bool,
    actions: &mut PendingActions,
) {
    let t = Tokens::get();
    let fcolor = folder_color32(&folder.color);
    let width = ui.available_width().max(260.0);
    let (hdr_rect, hdr_resp) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());

    let drop_hovered = is_dragging && pointer_pos.is_some_and(|p| hdr_rect.contains(p));
    if drop_hovered && pointer_released {
        actions.drop_target_folder = Some(Some(folder.id.clone()));
    }

    let bg = if drop_hovered {
        t.accent.gamma_multiply(0.18)
    } else if hdr_resp.hovered() {
        t.control_hover.gamma_multiply(0.35)
    } else {
        t.panel
    };
    let border = if drop_hovered { Stroke::new(2.0, t.accent) } else { Stroke::new(1.0, t.border) };
    let p = ui.painter().with_clip_rect(hdr_rect);
    p.rect_filled(hdr_rect, 4.0, bg);
    p.rect_stroke(hdr_rect, 4.0, border, egui::StrokeKind::Inside);

    // Color accent bar
    let bar_r = Rect::from_min_size(hdr_rect.min, vec2(5.0, hdr_rect.height()));
    p.rect_filled(bar_r, 2.0, fcolor);

    // Distinct vector expand/collapse control
    let chev_r = Rect::from_min_size(pos2(hdr_rect.left() + 10.0, hdr_rect.center().y - 10.0), vec2(20.0, 20.0));
    let chev_resp = ui.interact(chev_r, ui.id().with(("fld_chev", &folder.id)), Sense::click());
    if chev_resp.hovered() {
        p.rect_filled(chev_r, 3.0, t.control_hover.gamma_multiply(0.6));
    }
    paint_chevron(&p, chev_r.center(), folder.collapsed, t.text);
    let chev_clicked = chev_resp.clicked();
    let chev_tip = if folder.collapsed { crate::tl!("Expand folder") } else { crate::tl!("Collapse folder") };
    chev_resp.on_hover_text(chev_tip);

    p.circle_filled(pos2(hdr_rect.left() + 38.0, hdr_rect.center().y), 5.0, fcolor);
    p.text(
        pos2(hdr_rect.left() + 50.0, hdr_rect.center().y),
        egui::Align2::LEFT_CENTER,
        format!("{} ({count})", folder.name),
        crate::theme::body(),
        t.text,
    );

    if drop_hovered {
        p.text(
            pos2(hdr_rect.right() - 40.0, hdr_rect.center().y),
            egui::Align2::RIGHT_CENTER,
            crate::tl!("Drop here"),
            crate::theme::small(),
            t.accent,
        );
    }

    // Folder action button (vector 3-dot icon)
    let menu_btn_r = Rect::from_min_size(pos2(hdr_rect.right() - 30.0, hdr_rect.center().y - 11.0), vec2(24.0, 22.0));
    let menu_btn_resp = ui.interact(menu_btn_r, ui.id().with(("fld_menu_btn", &folder.id)), Sense::click());
    if menu_btn_resp.hovered() {
        p.rect_filled(menu_btn_r, 3.0, t.control_hover.gamma_multiply(0.6));
    }
    paint_menu_dots(&p, menu_btn_r.center(), t.text_dim);
    let menu_clicked = menu_btn_resp.clicked();

    let mut folder_menu = |ui: &mut egui::Ui| {
        if can_pick_files && ui.button(crate::tl!("Add Drawings...")).clicked() {
            actions.add_to_folder = Some(Some(folder.id.clone()));
            ui.close();
        }
        if ui.button(crate::tl!("Rename / Color...")).clicked() {
            actions.open_folder_dialog =
                Some(FolderDialogState { editing_id: Some(folder.id.clone()), name: folder.name.clone(), color: folder.color.clone(), error: None });
            ui.close();
        }
        ui.separator();
        if ui.button(crate::tl!("Delete Folder")).clicked() {
            actions.delete_folder_id = Some(folder.id.clone());
            ui.close();
        }
    };

    hdr_resp.context_menu(&mut folder_menu);
    if menu_clicked {
        egui::Popup::toggle_id(ui.ctx(), ui.id().with(("fld_popup", &folder.id)));
    }
    egui::Popup::from_toggle_button_response(&menu_btn_resp)
        .id(ui.id().with(("fld_popup", &folder.id)))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(&mut folder_menu);

    if (hdr_resp.clicked() || chev_clicked) && !menu_clicked {
        actions.toggle_collapse = Some(folder.id.clone());
    }
    ui.add_space(4.0);
}

fn render_unfiled_header(
    ui: &mut egui::Ui,
    count: usize,
    is_dragging: bool,
    pointer_pos: Option<egui::Pos2>,
    pointer_released: bool,
    actions: &mut PendingActions,
) {
    let t = Tokens::get();
    let width = ui.available_width().max(260.0);
    let (hdr_rect, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
    let drop_hovered = is_dragging && pointer_pos.is_some_and(|p| hdr_rect.contains(p));
    if drop_hovered && pointer_released {
        actions.drop_target_folder = Some(None);
    }

    let p = ui.painter().with_clip_rect(hdr_rect);
    if drop_hovered {
        p.rect_filled(hdr_rect, 4.0, t.accent.gamma_multiply(0.18));
        p.rect_stroke(hdr_rect, 4.0, Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
        p.text(
            pos2(hdr_rect.right() - 12.0, hdr_rect.center().y),
            egui::Align2::RIGHT_CENTER,
            crate::tl!("Drop here"),
            crate::theme::small(),
            t.accent,
        );
    }
    p.text(
        pos2(hdr_rect.left() + 6.0, hdr_rect.center().y),
        egui::Align2::LEFT_CENTER,
        format!("{} ({count})", crate::tl!("Unfiled")),
        crate::theme::small(),
        t.text_dim,
    );
    ui.add_space(4.0);
}

fn render_entry_collection(
    app: &mut CadApp,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    entries: &[CatalogEntry],
    show_folder_badge: bool,
    can_pick_files: bool,
    actions: &mut PendingActions,
) {
    if app.ui.start_grid_view {
        let card_w = 230.0f32;
        let card_h = 186.0f32;
        let gap = 16.0f32;
        let avail_w = ui.available_width();
        let cols = ((avail_w + gap) / (card_w + gap)).floor().max(1.0) as usize;

        for chunk in entries.chunks(cols) {
            ui.horizontal(|ui| {
                for entry in chunk {
                    render_grid_card(app, ui, ctx, entry, card_w, card_h, show_folder_badge, can_pick_files, actions);
                }
            });
            ui.add_space(gap);
        }
    } else {
        for entry in entries {
            render_list_row(app, ui, ctx, entry, show_folder_badge, can_pick_files, actions);
            ui.add_space(4.0);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_grid_card(
    app: &mut CadApp,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    entry: &CatalogEntry,
    card_w: f32,
    card_h: f32,
    show_folder_badge: bool,
    can_pick_files: bool,
    actions: &mut PendingActions,
) {
    let t = Tokens::get();
    let path = &entry.path;
    let (card_rect, resp) = ui.allocate_exact_size(vec2(card_w, card_h), Sense::click_and_drag());
    let cp = ui.painter().with_clip_rect(card_rect);

    let is_pinned = app.ui.pinned_files.contains(path);
    let is_selected = app.ui.selected_model_ids.contains(&entry.id);
    let exists = crate::thumbnails::file_exists(path);
    let fname = crate::menus::file_name(path);

    if resp.drag_started() {
        if is_selected {
            app.ui.dragging_models = app.ui.selected_model_ids.clone();
        } else {
            app.ui.dragging_models = vec![entry.id.clone()];
        }
    }

    render_entry_context_menu(app, &resp, entry, exists, &fname, can_pick_files, actions);

    // Card background & border
    let bg = if is_selected {
        t.accent.gamma_multiply(0.14)
    } else if resp.hovered() {
        t.control_hover.gamma_multiply(0.35)
    } else {
        t.panel
    };
    let border_color = if is_selected || is_pinned {
        t.accent
    } else if resp.hovered() {
        t.text_dim
    } else {
        t.border
    };
    cp.rect_filled(card_rect, 4.0, bg);
    cp.rect_stroke(card_rect, 4.0, Stroke::new(if is_selected || is_pinned { 1.5 } else { 1.0 }, border_color), egui::StrokeKind::Inside);

    // Thumbnail image area
    let thumb_rect = Rect::from_min_size(pos2(card_rect.left() + 6.0, card_rect.top() + 6.0), vec2(card_w - 12.0, 102.0));
    if !app.thumbnail_textures.contains_key(path)
        && let Some(tex) = crate::thumbnails::load_thumbnail_texture(ctx, path)
    {
        app.thumbnail_textures.insert(path.clone(), tex);
    }
    if let Some(tex) = app.thumbnail_textures.get(path) {
        cp.image(tex.id(), thumb_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    } else {
        cp.rect_filled(thumb_rect, 2.0, t.canvas);
        cp.text(thumb_rect.center(), egui::Align2::CENTER_CENTER, "📐", egui::FontId::proportional(26.0), t.text_faint);
    }

    // Always-visible selection checkbox (accessible without hover)
    let cb_r = Rect::from_min_size(pos2(card_rect.left() + 10.0, card_rect.top() + 10.0), vec2(18.0, 18.0));
    let cb_resp = ui.interact(cb_r, ui.id().with(("cb", &entry.id)), Sense::click());
    cp.rect_filled(cb_r, 3.0, if is_selected { t.accent } else { Color32::from_black_alpha(150) });
    cp.rect_stroke(cb_r, 3.0, Stroke::new(1.0, Color32::WHITE), egui::StrokeKind::Inside);
    if is_selected {
        paint_checkmark(&cp, cb_r, Color32::WHITE);
    }
    let cb_clicked = cb_resp.clicked();
    cb_resp.on_hover_text(crate::tl!("Select drawing"));
    if cb_clicked {
        actions.toggle_select = Some(entry.id.clone());
    }

    // Missing badge + Locate button
    let mut child_clicked = cb_clicked;
    if !exists {
        let badge_r = Rect::from_min_size(pos2(thumb_rect.left() + 28.0, thumb_rect.top() + 4.0), vec2(92.0, 18.0));
        cp.rect_filled(badge_r, 2.0, Color32::from_rgb(180, 50, 40));
        cp.text(badge_r.center(), egui::Align2::CENTER_CENTER, crate::tl!("Missing"), crate::theme::small(), Color32::WHITE);

        if can_pick_files {
            let loc_r = Rect::from_min_size(pos2(thumb_rect.left() + 28.0, thumb_rect.bottom() - 22.0), vec2(116.0, 18.0));
            let loc_resp = ui.interact(loc_r, ui.id().with(("loc", &entry.id)), Sense::click());
            cp.rect_filled(loc_r, 2.0, if loc_resp.hovered() { t.accent } else { Color32::from_black_alpha(170) });
            cp.text(loc_r.center(), egui::Align2::CENTER_CENTER, crate::tl!("Locate File..."), crate::theme::small(), Color32::WHITE);
            if loc_resp.clicked() {
                actions.locate_entry_id = Some(entry.id.clone());
                child_clicked = true;
            }
        }
    }

    // Pin toggle button (★ / ☆)
    let pin_r = Rect::from_min_size(pos2(card_rect.right() - 26.0, card_rect.top() + 8.0), vec2(18.0, 18.0));
    let pin_resp = ui.interact(pin_r, ui.id().with(("pin", &entry.id)), Sense::click());
    cp.rect_filled(pin_r, 2.0, if pin_resp.hovered() { t.control_hover } else { Color32::from_black_alpha(140) });
    let pin_icon = if is_pinned { "★" } else { "☆" };
    let pin_color = if is_pinned { t.accent } else { Color32::WHITE };
    cp.text(pin_r.center(), egui::Align2::CENTER_CENTER, pin_icon, egui::FontId::proportional(12.0), pin_color);
    let pin_clicked = pin_resp.clicked();
    pin_resp.on_hover_text(if is_pinned { crate::tl!("Remove from favorites") } else { crate::tl!("Add to favorites") });
    if pin_clicked {
        actions.toggle_pin = Some(path.clone());
        child_clicked = true;
    }

    // Metadata text
    let text_area =
        Rect::from_min_max(pos2(card_rect.left() + 8.0, card_rect.top() + 114.0), pos2(card_rect.right() - 8.0, card_rect.bottom() - 4.0));
    let text_p = cp.with_clip_rect(text_area);
    text_p.text(pos2(text_area.left(), text_area.top() + 2.0), egui::Align2::LEFT_TOP, &fname, crate::theme::body(), t.text);

    let dir = std::path::Path::new(path).parent().map(|d| d.display().to_string()).unwrap_or_default();
    text_p.text(pos2(text_area.left(), text_area.top() + 20.0), egui::Align2::LEFT_TOP, dir, crate::theme::small(), t.text_faint);

    if show_folder_badge {
        let (badge_label, badge_color) = folder_badge_info(app, entry, &t);
        let pill_r = Rect::from_min_size(pos2(text_area.left(), text_area.top() + 38.0), vec2(text_area.width().min(150.0), 18.0));
        text_p.rect_filled(pill_r, 3.0, badge_color.gamma_multiply(0.22));
        text_p.rect_stroke(pill_r, 3.0, Stroke::new(1.0, badge_color), egui::StrokeKind::Inside);
        text_p.text(pill_r.left_center() + vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, badge_label, crate::theme::small(), t.text);
    } else {
        let mtime = crate::thumbnails::file_modified_time(path);
        text_p.text(pos2(text_area.left(), text_area.top() + 38.0), egui::Align2::LEFT_TOP, mtime, crate::theme::small(), t.text_dim);
    }

    let dragged = resp.dragged();
    let modifiers = ui.ctx().input(|i| i.modifiers);
    if resp.on_hover_text(path).clicked() && !child_clicked && !dragged {
        if modifiers.command || modifiers.ctrl {
            actions.toggle_select = Some(entry.id.clone());
        } else if app.ui.dragging_models.is_empty() {
            actions.open_path = Some(path.clone());
        }
    }
}

fn render_list_row(
    app: &mut CadApp,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    entry: &CatalogEntry,
    show_folder_badge: bool,
    can_pick_files: bool,
    actions: &mut PendingActions,
) {
    let t = Tokens::get();
    let path = &entry.path;
    let (row_r, resp) = ui.allocate_exact_size(vec2(ui.available_width().max(260.0), 46.0), Sense::click_and_drag());
    let cp = ui.painter().with_clip_rect(row_r);

    let is_pinned = app.ui.pinned_files.contains(path);
    let is_selected = app.ui.selected_model_ids.contains(&entry.id);
    let exists = crate::thumbnails::file_exists(path);
    let fname = crate::menus::file_name(path);

    if resp.drag_started() {
        if is_selected {
            app.ui.dragging_models = app.ui.selected_model_ids.clone();
        } else {
            app.ui.dragging_models = vec![entry.id.clone()];
        }
    }

    render_entry_context_menu(app, &resp, entry, exists, &fname, can_pick_files, actions);

    if is_selected {
        cp.rect_filled(row_r, 2.0, t.accent.gamma_multiply(0.14));
    } else if resp.hovered() {
        cp.rect_filled(row_r, 2.0, t.control_hover.gamma_multiply(0.4));
    }
    if is_selected || is_pinned {
        cp.rect_stroke(row_r, 2.0, Stroke::new(1.0, t.accent), egui::StrokeKind::Inside);
    }

    // Always-visible checkbox
    let cb_r = Rect::from_min_size(pos2(row_r.left() + 8.0, row_r.center().y - 9.0), vec2(18.0, 18.0));
    let cb_resp = ui.interact(cb_r, ui.id().with(("list_cb", &entry.id)), Sense::click());
    cp.rect_filled(cb_r, 3.0, if is_selected { t.accent } else { t.panel });
    cp.rect_stroke(cb_r, 3.0, Stroke::new(1.0, if is_selected { t.accent } else { t.text_dim }), egui::StrokeKind::Inside);
    if is_selected {
        paint_checkmark(&cp, cb_r, Color32::WHITE);
    }
    let mut child_clicked = cb_resp.clicked();
    cb_resp.on_hover_text(crate::tl!("Select drawing"));
    if child_clicked {
        actions.toggle_select = Some(entry.id.clone());
    }

    // Mini thumbnail
    let mini_r = Rect::from_min_size(pos2(row_r.left() + 34.0, row_r.top() + 6.0), vec2(50.0, 34.0));
    if !app.thumbnail_textures.contains_key(path)
        && let Some(tex) = crate::thumbnails::load_thumbnail_texture(ctx, path)
    {
        app.thumbnail_textures.insert(path.clone(), tex);
    }
    if let Some(tex) = app.thumbnail_textures.get(path) {
        cp.image(tex.id(), mini_r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    } else {
        cp.rect_filled(mini_r, 2.0, t.canvas);
        cp.text(mini_r.center(), egui::Align2::CENTER_CENTER, "📐", egui::FontId::proportional(16.0), t.text_faint);
    }

    let dir = std::path::Path::new(path).parent().map(|d| d.display().to_string()).unwrap_or_default();
    cp.text(pos2(row_r.left() + 94.0, row_r.top() + 14.0), egui::Align2::LEFT_CENTER, &fname, crate::theme::body(), t.text);
    cp.text(pos2(row_r.left() + 94.0, row_r.top() + 32.0), egui::Align2::LEFT_CENTER, dir, crate::theme::small(), t.text_faint);

    if show_folder_badge {
        let (badge_label, badge_color) = folder_badge_info(app, entry, &t);
        let pill_r = Rect::from_min_size(pos2(row_r.right() - 250.0, row_r.center().y - 9.0), vec2(110.0, 18.0));
        cp.rect_filled(pill_r, 3.0, badge_color.gamma_multiply(0.22));
        cp.rect_stroke(pill_r, 3.0, Stroke::new(1.0, badge_color), egui::StrokeKind::Inside);
        cp.text(pill_r.left_center() + vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, badge_label, crate::theme::small(), t.text);
    } else {
        let mtime = crate::thumbnails::file_modified_time(path);
        let mtime_label = if mtime.is_empty() { String::new() } else { format!("{}: {mtime}", crate::tl!("Modified")) };
        cp.text(pos2(row_r.right() - 120.0, row_r.center().y), egui::Align2::RIGHT_CENTER, mtime_label, crate::theme::small(), t.text_dim);
    }

    if !exists {
        let badge_r = Rect::from_min_size(pos2(row_r.right() - 110.0, row_r.center().y - 9.0), vec2(52.0, 18.0));
        cp.rect_filled(badge_r, 2.0, Color32::from_rgb(180, 50, 40));
        cp.text(badge_r.center(), egui::Align2::CENTER_CENTER, crate::tl!("Missing"), crate::theme::small(), Color32::WHITE);
    }

    // Pin button
    let pin_r = Rect::from_min_size(pos2(row_r.right() - 30.0, row_r.center().y - 10.0), vec2(20.0, 20.0));
    let pin_resp = ui.interact(pin_r, ui.id().with(("list_pin", &entry.id)), Sense::click());
    let pin_icon = if is_pinned { "★" } else { "☆" };
    let pin_color = if is_pinned { t.accent } else { t.text_dim };
    cp.text(pin_r.center(), egui::Align2::CENTER_CENTER, pin_icon, egui::FontId::proportional(14.0), pin_color);
    let pin_clicked = pin_resp.clicked();
    pin_resp.on_hover_text(if is_pinned { crate::tl!("Remove from favorites") } else { crate::tl!("Add to favorites") });
    if pin_clicked {
        actions.toggle_pin = Some(path.clone());
        child_clicked = true;
    }

    let dragged = resp.dragged();
    let modifiers = ui.ctx().input(|i| i.modifiers);
    if resp.on_hover_text(path).clicked() && !child_clicked && !dragged {
        if modifiers.command || modifiers.ctrl {
            actions.toggle_select = Some(entry.id.clone());
        } else if app.ui.dragging_models.is_empty() {
            actions.open_path = Some(path.clone());
        }
    }
}

fn folder_badge_info(app: &CadApp, entry: &CatalogEntry, t: &Tokens) -> (String, Color32) {
    if let Some(fid) = &entry.folder_id
        && let Some(folder) = app.ui.catalog.folder_by_id(fid)
    {
        return (folder.name.clone(), folder_color32(&folder.color));
    }
    (crate::tl!("Unfiled").to_string(), t.text_dim)
}

fn render_entry_context_menu(
    app: &CadApp,
    resp: &egui::Response,
    entry: &CatalogEntry,
    exists: bool,
    fname: &str,
    can_pick_files: bool,
    actions: &mut PendingActions,
) {
    let folders = app.ui.catalog.folders.clone();
    let target_ids = if app.ui.selected_model_ids.contains(&entry.id) && app.ui.selected_model_ids.len() > 1 {
        app.ui.selected_model_ids.clone()
    } else {
        vec![entry.id.clone()]
    };

    resp.context_menu(|ui| {
        if exists && ui.button(crate::tl!("Open")).clicked() {
            actions.open_path = Some(entry.path.clone());
            ui.close();
        }
        if !exists && can_pick_files && ui.button(crate::tl!("Locate File...")).clicked() {
            actions.locate_entry_id = Some(entry.id.clone());
            ui.close();
        }
        ui.menu_button(crate::tl!("Move to Folder"), |ui| {
            if folders.is_empty() {
                ui.label(egui::RichText::new(crate::tl!("No folders yet")).color(Tokens::get().text_dim));
            }
            for folder in &folders {
                let label = format!("● {}", folder.name);
                if ui.button(egui::RichText::new(label).color(folder_color32(&folder.color))).clicked() {
                    actions.move_to_folder = Some((target_ids.clone(), Some(folder.id.clone())));
                    ui.close();
                }
            }
            if entry.folder_id.is_some() {
                ui.separator();
                if ui.button(crate::tl!("Unfiled")).clicked() {
                    actions.move_to_folder = Some((target_ids.clone(), None));
                    ui.close();
                }
            }
        });
        if entry.folder_id.is_some() && ui.button(crate::tl!("Remove from Folder")).clicked() {
            actions.move_to_folder = Some((target_ids.clone(), None));
            ui.close();
        }
        ui.separator();
        let remove_label =
            if app.ui.recent_files.contains(&entry.path) { crate::tl!("Remove from Recents") } else { crate::tl!("Remove from Catalog") };
        if ui.button(remove_label).clicked() {
            actions.remove_from_catalog.extend(target_ids.clone());
            ui.close();
        }
        if exists && ui.button(crate::tl!("Move to Trash...")).clicked() {
            actions.trash_target = Some((entry.path.clone(), fname.to_string()));
            ui.close();
        }
    });
}

fn render_folder_dialog(app: &mut CadApp, ctx: &egui::Context) {
    let Some(mut dlg) = app.ui.folder_dialog.take() else { return };
    let title = if dlg.editing_id.is_some() { crate::tl!("Edit Folder") } else { crate::tl!("New Folder") };
    let mut keep_open = true;
    let mut submit = false;
    let mut cancelled = false;

    egui::Window::new(title)
        .id(egui::Id::new("start_folder_dialog"))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .default_width(320.0)
        .open(&mut keep_open)
        .show(ctx, |ui| {
            ui.label(crate::tl!("Folder name:"));
            let edit_resp = ui.text_edit_singleline(&mut dlg.name);
            if edit_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                submit = true;
            }
            ui.add_space(8.0);

            ui.label(crate::tl!("Color:"));
            ui.horizontal_wrapped(|ui| {
                for (key, _label, [r, g, b]) in FOLDER_COLORS {
                    let selected = dlg.color == *key;
                    let (sw_rect, sw_resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                    let c = Color32::from_rgb(*r, *g, *b);
                    ui.painter().circle_filled(sw_rect.center(), 9.0, c);
                    if selected {
                        ui.painter().circle_stroke(sw_rect.center(), 10.5, Stroke::new(2.0, Tokens::get().text));
                    }
                    if sw_resp.clicked() {
                        dlg.color = (*key).to_string();
                    }
                }
            });

            if let Some(err) = &dlg.error {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(err).color(Color32::from_rgb(220, 70, 60)));
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let ok_label = if dlg.editing_id.is_some() { crate::tl!("Save") } else { crate::tl!("Create") };
                if ui.button(ok_label).clicked() {
                    submit = true;
                }
                if ui.button(crate::tl!("Cancel")).clicked() {
                    cancelled = true;
                }
            });
        });

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        cancelled = true;
    }
    if !keep_open || cancelled {
        return;
    }
    if submit {
        let trimmed = dlg.name.trim().to_string();
        if trimmed.is_empty() {
            dlg.error = Some(crate::tl!("Please enter a folder name.").to_string());
            app.ui.folder_dialog = Some(dlg);
            return;
        }
        if let Some(fid) = &dlg.editing_id {
            app.ui.catalog.rename_folder(fid, &trimmed);
            app.ui.catalog.set_folder_color(fid, &dlg.color);
        } else {
            app.ui.catalog.create_folder(&trimmed, &dlg.color);
        }
        return;
    }
    // Keep dialog open unless Cancel was clicked (handled above by returning? Wait: Cancel didn't return out of render_folder_dialog!)
    app.ui.folder_dialog = Some(dlg);
}
