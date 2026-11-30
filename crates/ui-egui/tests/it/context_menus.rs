//! The canvas's shortcut menus (#512): the command menu while a command runs (Enter, Cancel,
//! Recent Input, the prompt's options, Snap Overrides, Pan/Zoom), the selection menu with the
//! selected object type's edit commands, Recent Commands, and time-sensitive right-click.

use cadcraft_engine::Session;
use cadcraft_ui_egui::menus::Entry;
use cadcraft_ui_egui::{CadApp, Services, cmdline, context_menu};
use serde_json::json;

/// (label, id, enabled) of the items, with submenu items prefixed by "Sub/".
fn flatten(groups: &[Vec<Entry>]) -> Vec<(String, String, bool)> {
    fn walk(prefix: &str, es: &[Entry], out: &mut Vec<(String, String, bool)>) {
        for e in es {
            match e {
                Entry::Item { label, id, enabled, .. } => out.push((format!("{prefix}{label}"), id.clone(), *enabled)),
                Entry::Sub { label, children } => walk(&format!("{prefix}{label}/"), children, out),
            }
        }
    }
    let mut out = Vec::new();
    for g in groups {
        walk("", g, &mut out);
    }
    out
}

fn labels(groups: &[Vec<Entry>]) -> Vec<String> {
    flatten(groups).into_iter().map(|(l, _, _)| l).collect()
}

fn ids(groups: &[Vec<Entry>]) -> Vec<String> {
    flatten(groups).into_iter().map(|(_, id, _)| id).collect()
}

fn app() -> CadApp {
    CadApp::new(Session::new(), Services::default())
}

/// Select everything in model space.
fn select_all(app: &mut CadApp) {
    let all = app.session.doc().unwrap().model.handles();
    app.session.set_selection(all);
}

fn type_line(app: &mut CadApp, text: &str) {
    app.cmd.buffer = text.into();
    cmdline::submit(app);
}

#[test]
fn command_menu_offers_enter_cancel_options_snaps_and_views() {
    let mut app = app();
    // Typed as is (Dynamic Input would make the second point relative).
    app.session.settings.dynmode = false;
    assert!(context_menu::command_entries(&app).is_none(), "no command, no command menu");
    type_line(&mut app, "LINE");
    type_line(&mut app, "0,0");
    type_line(&mut app, "10,0");
    let groups = context_menu::command_entries(&app).unwrap();
    let l = labels(&groups);
    for want in
        ["Enter", "Cancel", "Recent Input/10,0", "Recent Input/0,0", "Undo", "Snap Overrides/Endpoint", "Snap Overrides/From", "Zoom/Zoom Extents"]
    {
        assert!(l.iter().any(|x| x == want), "{want} missing from {l:?}");
    }
    let recent: Vec<_> = l.iter().filter(|x| x.starts_with("Recent Input/")).collect();
    assert_eq!(recent, ["Recent Input/10,0", "Recent Input/0,0"], "newest first");
    assert!(!l.iter().any(|x| x == "Recent Input/LINE"), "command names aren't input");

    // The prompt's option is the same input as typing it: LINE's Undo removes the segment.
    context_menu::choose(&mut app, "keyword:Undo");
    assert!(app.session.prompt_text().contains("next point"), "{}", app.session.prompt_text());
    // Recent Input types the value again: the segment comes back.
    context_menu::choose(&mut app, "type:10,0");
    // Zoom is transparent: the command keeps running.
    context_menu::choose(&mut app, "type:'zoom.extents");
    assert_eq!(app.session.running.as_ref().map(|r| r.id.as_str()), Some("line"));
    // Enter ends LINE with its one segment.
    context_menu::choose(&mut app, context_menu::ENTER);
    assert!(app.session.running.is_none());
    assert_eq!(app.session.doc().unwrap().model.handles().len(), 1);

    // A snap override is typed at the point prompt; Cancel is Escape.
    type_line(&mut app, "CIRCLE");
    context_menu::choose(&mut app, "snap:_endp");
    assert_eq!(app.session.snap_override(), Some(cadcraft_engine::snap::mode::END));
    context_menu::choose(&mut app, context_menu::CANCEL);
    assert!(app.session.running.is_none());
}

#[test]
fn snap_overrides_only_at_point_prompts() {
    let mut app = app();
    app.run("line", json!({ "points": [[0, 0], [10, 0]] })).unwrap();
    type_line(&mut app, "ERASE");
    let l = labels(&context_menu::command_entries(&app).unwrap());
    assert!(l.iter().any(|x| x == "Enter"));
    assert!(!l.iter().any(|x| x.starts_with("Snap Overrides/")), "Select objects isn't a point prompt: {l:?}");
}

#[test]
fn idle_menu_lists_recent_commands_and_selection_commands() {
    let mut app = app();
    let l = labels(&context_menu::entries(&app));
    assert!(!l.iter().any(|x| x.starts_with("Recent Commands/")), "nothing ran yet");
    assert!(!ids(&context_menu::entries(&app)).iter().any(|i| i == "erase"), "no selection");
    app.cmdline("LINE 0,0 10,0");
    app.cmdline("");
    app.cmdline("CIRCLE 5,5 2");
    let g = context_menu::entries(&app);
    let l = labels(&g);
    let recent: Vec<_> = l.iter().filter(|x| x.starts_with("Recent Commands/")).collect();
    assert_eq!(recent, ["Recent Commands/CIRCLE", "Recent Commands/LINE"]);
    assert_eq!(l.first().map(String::as_str), Some("Repeat CIRCLE"));

    select_all(&mut app);
    let g = context_menu::entries(&app);
    let ids = ids(&g);
    for id in ["erase", "move", "copy", "scale", "rotate", "draworder.front", "draworder.back", "group", "ai_deselect", "properties", "qselect"] {
        assert!(ids.iter().any(|x| x == id), "{id} missing from {ids:?}");
    }
    // Items for commands that don't exist are left out, not stubbed.
    for id in ids.iter().filter(|i| !i.contains(':')) {
        assert!(cadcraft_engine::find_command(id).is_some() || cadcraft_ui_egui::menus::is_ui_command(id), "{id} isn't a command");
    }
    // A line and a circle: no object-specific commands for a mixed selection.
    assert!(context_menu::object_entries(&app).is_empty());
    // Choosing an item starts the command, acting on the selection.
    context_menu::choose(&mut app, "erase");
    assert!(app.session.doc().unwrap().model.handles().is_empty());
}

#[test]
fn selection_menu_has_the_object_types_edit_commands() {
    let cases = [
        ("text", json!({ "at": [0, 0], "text": "hi" }), "textedit"),
        ("pline", json!({ "vertices": [[0, 0], [10, 0], [10, 5]] }), "pedit"),
        ("spline", json!({ "fit": [[0, 0], [5, 5], [10, 0]] }), "splinedit"),
    ];
    for (cmd, params, edit) in cases {
        let mut app = app();
        app.run(cmd, params).unwrap();
        select_all(&mut app);
        let g = vec![context_menu::object_entries(&app)];
        assert!(ids(&g).iter().any(|i| i == edit), "{cmd}: {edit} missing from {:?}", labels(&g));
        assert!(ids(&context_menu::entries(&app)).iter().any(|i| i == edit));
    }
    // Polyline Edit, not the command's bare "Polyline" label.
    let mut app = app();
    app.run("pline", json!({ "vertices": [[0, 0], [10, 0]] })).unwrap();
    select_all(&mut app);
    assert_eq!(labels(&[context_menu::object_entries(&app)]), ["Polyline Edit"]);
}

#[test]
fn a_selected_block_reference_offers_the_block_editor() {
    let mut app = app();
    let l = app.run("line", json!({ "points": [[0, 0], [10, 0]] })).unwrap()["handles"][0].clone();
    app.run("block", json!({ "name": "Door", "base": [0, 0], "handles": [l] })).unwrap();
    select_all(&mut app);
    let g = vec![context_menu::object_entries(&app)];
    assert_eq!(labels(&g), ["Block Editor", "Edit Reference In-Place"]);
    // Choosing it opens the Block Editor on that block; its own menu then saves and closes it.
    cadcraft_ui_egui::menus::activate(&mut app, "bedit");
    assert_eq!(app.session.state().unwrap().block_editor(), Some("Door"));
    let menu = ids(&context_menu::entries(&app));
    assert!(["bsave", "bsaveas", "bclose"].iter().all(|id| menu.iter().any(|i| i == id)), "{menu:?}");
    cadcraft_ui_egui::menus::activate(&mut app, "bclose");
    assert_eq!(app.session.state().unwrap().block_editor(), None);
}

/// Run one frame at `time` (seconds) and return the full egui output.
fn frame_output(app: &mut CadApp, ctx: &egui::Context, events: Vec<egui::Event>, time: f64) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0))),
        time: Some(time),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| app.ui(ui));
    output.textures_delta.clear();
    output
}

/// The text painted in one frame at `time` (seconds).
fn painted(app: &mut CadApp, ctx: &egui::Context, events: Vec<egui::Event>, time: f64) -> String {
    fn collect(shape: &egui::Shape, text: &mut String) {
        match shape {
            egui::Shape::Text(s) => {
                text.push_str(s.galley.text());
                text.push('\n');
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, text)),
            _ => {}
        }
    }
    let output = frame_output(app, ctx, events, time);
    let mut text = String::new();
    for s in &output.shapes {
        collect(&s.shape, &mut text);
    }
    text
}

/// Whether `shapes` contains the orthogonal crosshair arms drawn around `at`.
fn has_crosshair_arms(shapes: &[egui::epaint::ClippedShape], at: egui::Pos2) -> bool {
    fn visit(shape: &egui::Shape, at: egui::Pos2, horiz: &mut usize, vert: &mut usize) {
        match shape {
            egui::Shape::LineSegment { points: [a, b], .. } => {
                let near_y = (a.y - at.y).abs() < 1.0 && (b.y - at.y).abs() < 1.0;
                let near_x = (a.x - at.x).abs() < 1.0 && (b.x - at.x).abs() < 1.0;
                let dx = (a.x - b.x).abs();
                let dy = (a.y - b.y).abs();
                if near_y && dx >= 10.0 && ((a.x - at.x).abs() <= 20.0 || (b.x - at.x).abs() <= 20.0) {
                    *horiz += 1;
                }
                if near_x && dy >= 10.0 && ((a.y - at.y).abs() <= 20.0 || (b.y - at.y).abs() <= 20.0) {
                    *vert += 1;
                }
            }
            egui::Shape::Vec(children) => children.iter().for_each(|c| visit(c, at, horiz, vert)),
            _ => {}
        }
    }
    let (mut horiz, mut vert) = (0, 0);
    for clipped in shapes {
        visit(&clipped.shape, at, &mut horiz, &mut vert);
    }
    horiz >= 2 && vert >= 2
}

/// A quick right-click during a command is Enter; holding the button opens the command menu.
#[test]
fn time_sensitive_right_click() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.logic(&ctx);
    painted(&mut app, &ctx, Vec::new(), 0.0);
    let at = egui::pos2(800.0, 500.0);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE };
    painted(&mut app, &ctx, vec![egui::Event::PointerMoved(at)], 0.1);

    // Held: the menu opens and the command keeps running.
    app.cmdline("LINE 0,0 10,0");
    painted(&mut app, &ctx, vec![button(true)], 1.0);
    painted(&mut app, &ctx, Vec::new(), 1.2);
    painted(&mut app, &ctx, vec![button(false)], 1.0 + context_menu::HOLD_SECS + 0.1);
    let text = painted(&mut app, &ctx, Vec::new(), 1.5);
    for l in ["Enter", "Cancel", "Undo", "Snap Overrides", "Zoom"] {
        assert!(text.contains(l), "{l} missing from the painted menu:\n{text}");
    }
    assert!(app.session.prompt_text().contains("next point"), "no Enter: {}", app.session.prompt_text());
    // A quick click elsewhere closes the menu and is Enter.
    let away = egui::pos2(400.0, 300.0);
    let quick = |pressed| egui::Event::PointerButton { pos: away, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE };
    painted(&mut app, &ctx, vec![egui::Event::PointerMoved(away)], 2.0);
    painted(&mut app, &ctx, vec![quick(true)], 3.0);
    painted(&mut app, &ctx, vec![quick(false)], 3.05);
    painted(&mut app, &ctx, Vec::new(), 3.1);
    assert!(app.session.running.is_none(), "a quick right-click is Enter: {}", app.session.prompt_text());
    assert_eq!(app.session.doc().unwrap().model.handles().len(), 1);
}

/// A quick right-click on the first frame after dismissing the command menu acts as Enter.
#[test]
fn quick_right_click_immediately_after_popup_dismissal_is_enter() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.logic(&ctx);
    painted(&mut app, &ctx, Vec::new(), 0.0);
    app.cmdline("LINE 0,0 10,0");

    let menu_at = egui::pos2(800.0, 500.0);
    let away = egui::pos2(400.0, 300.0);
    let button = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE };
    let secondary = egui::PointerButton::Secondary;
    let primary = egui::PointerButton::Primary;

    painted(&mut app, &ctx, vec![egui::Event::PointerMoved(menu_at)], 0.1);
    painted(&mut app, &ctx, vec![button(menu_at, secondary, true)], 1.0);
    painted(&mut app, &ctx, vec![button(menu_at, secondary, false)], 1.0 + context_menu::HOLD_SECS + 0.1);
    let menu = painted(&mut app, &ctx, Vec::new(), 1.5);
    assert!(menu.contains("Snap Overrides"), "the command menu must be painted");
    assert!(egui::Popup::is_any_open(&ctx));

    painted(&mut app, &ctx, vec![egui::Event::PointerMoved(away), button(away, primary, true)], 2.0);
    assert!(egui::Popup::is_any_open(&ctx));
    painted(&mut app, &ctx, vec![button(away, primary, false)], 2.05);
    assert!(!egui::Popup::is_any_open(&ctx), "the outside click must dismiss the menu");
    assert!(app.session.prompt_text().contains("next point"));

    // Both events can arrive in one frame when a click occurs between two frames.
    painted(&mut app, &ctx, vec![button(away, secondary, true), button(away, secondary, false)], 2.1);
    assert!(ctx.input(|input| input.pointer.secondary_clicked()), "egui must see the quick click");
    assert!(app.session.running.is_none(), "quick right-click immediately after popup must be Enter: {}", app.session.prompt_text());
    assert_eq!(app.session.doc().unwrap().model.handles().len(), 1);
}

/// With an open popup, hovering uncovered canvas must not draw the crosshair or hide the OS cursor.
#[test]
fn open_popup_hides_crosshair_and_keeps_os_cursor_over_uncovered_canvas() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.logic(&ctx);
    painted(&mut app, &ctx, Vec::new(), 0.0);
    app.cmdline("LINE 0,0 10,0");

    let menu_at = egui::pos2(800.0, 500.0);
    let away = egui::pos2(400.0, 300.0);
    let button = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE };
    let secondary = egui::PointerButton::Secondary;

    // Baseline without popup: uncovered canvas draws the crosshair and hides the OS cursor.
    let baseline = frame_output(&mut app, &ctx, vec![egui::Event::PointerMoved(away)], 0.1);
    let canvas_layer = ctx.layer_id_at(away).expect("uncovered canvas must have a layer");
    assert_eq!(baseline.platform_output.cursor_icon, egui::CursorIcon::None, "baseline canvas hides OS cursor");
    assert!(has_crosshair_arms(&baseline.shapes, away), "baseline canvas must paint the crosshair at pointer");

    // Open a real command menu popup at `menu_at`.
    painted(&mut app, &ctx, vec![egui::Event::PointerMoved(menu_at)], 0.2);
    painted(&mut app, &ctx, vec![button(menu_at, secondary, true)], 1.0);
    painted(&mut app, &ctx, vec![button(menu_at, secondary, false)], 1.0 + context_menu::HOLD_SECS + 0.1);
    let menu = painted(&mut app, &ctx, Vec::new(), 1.5);
    assert!(menu.contains("Snap Overrides"), "the command menu must be painted");
    assert!(egui::Popup::is_any_open(&ctx));

    // Move over uncovered canvas while the popup remains open.
    let over_canvas = frame_output(&mut app, &ctx, vec![egui::Event::PointerMoved(away)], 1.6);
    assert!(egui::Popup::is_any_open(&ctx), "hovering uncovered canvas must keep the popup open");
    assert!(app.canvas.rect.is_some_and(|r| r.contains(away)), "test point must lie inside canvas");
    assert_eq!(ctx.layer_id_at(away), Some(canvas_layer), "test point must be on uncovered canvas, not over popup");
    assert_ne!(over_canvas.platform_output.cursor_icon, egui::CursorIcon::None, "an open popup must not hide the OS cursor over uncovered canvas");
    assert!(!has_crosshair_arms(&over_canvas.shapes, away), "an open popup must not draw the crosshair over uncovered canvas");

    // Same contract with assistive system_cursor enabled: must not request Crosshair or draw reticle.
    app.ui.system_cursor = true;
    let over_canvas_sys = frame_output(&mut app, &ctx, vec![egui::Event::PointerMoved(away)], 1.7);
    assert!(egui::Popup::is_any_open(&ctx));
    assert_ne!(over_canvas_sys.platform_output.cursor_icon, egui::CursorIcon::None);
    assert_ne!(
        over_canvas_sys.platform_output.cursor_icon,
        egui::CursorIcon::Crosshair,
        "an open popup must not switch to system crosshair over uncovered canvas"
    );
    assert!(!has_crosshair_arms(&over_canvas_sys.shapes, away), "an open popup must not draw the crosshair with system_cursor");
}

/// With an open popup, a primary drag-release over uncovered canvas at a point prompt must not place a point.
#[test]
fn open_popup_blocks_point_prompt_drag_release_over_uncovered_canvas() {
    let mut app = app();
    let ctx = egui::Context::default();
    app.logic(&ctx);
    painted(&mut app, &ctx, Vec::new(), 0.0);
    app.cmdline("LINE 0,0 10,0");
    assert_eq!(app.session.doc().unwrap().model.handles().len(), 1);

    let menu_at = egui::pos2(800.0, 500.0);
    let away = egui::pos2(400.0, 300.0);
    let drag_end = egui::pos2(420.0, 300.0);
    let button = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE };
    let secondary = egui::PointerButton::Secondary;
    let primary = egui::PointerButton::Primary;

    painted(&mut app, &ctx, vec![egui::Event::PointerMoved(menu_at)], 0.1);
    painted(&mut app, &ctx, vec![button(menu_at, secondary, true)], 1.0);
    painted(&mut app, &ctx, vec![button(menu_at, secondary, false)], 1.0 + context_menu::HOLD_SECS + 0.1);
    let menu = painted(&mut app, &ctx, Vec::new(), 1.5);
    assert!(menu.contains("Snap Overrides"));
    assert!(egui::Popup::is_any_open(&ctx));

    painted(&mut app, &ctx, vec![egui::Event::PointerMoved(away), button(away, primary, true)], 2.0);
    painted(&mut app, &ctx, vec![egui::Event::PointerMoved(drag_end)], 2.05);
    painted(&mut app, &ctx, vec![button(drag_end, primary, false)], 2.1);
    assert_eq!(app.session.doc().unwrap().model.handles().len(), 1, "drag-release over uncovered canvas with open popup must not place a point");
}

/// With an open popup, a primary double-click over an uncovered hatch must not open Hatch Edit.
#[test]
fn open_popup_blocks_hatch_double_click_over_uncovered_canvas() {
    let mut app = app();
    app.run("rectang", json!({ "p1": [0.0, 0.0], "p2": [100.0, 100.0] })).unwrap();
    app.run("hatch", json!({ "points": [[50.0, 50.0]], "pattern": "SOLID" })).unwrap();
    app.canvas.zoom_pending = true;
    let ctx = egui::Context::default();
    app.logic(&ctx);
    painted(&mut app, &ctx, Vec::new(), 0.0);
    painted(&mut app, &ctx, Vec::new(), 0.1);
    let xf = app.canvas.xf.expect("canvas xf must be set");
    let hatch_pos = xf.to_screen(cadcraft_geom::Vec2::new(50.0, 50.0));
    let idle_menu_at = egui::pos2(xf.rect.right() - 120.0, xf.rect.top() + 80.0);
    let button = |pos, button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE };
    let secondary = egui::PointerButton::Secondary;
    let primary = egui::PointerButton::Primary;

    // Open idle shortcut menu via right-click away from the hatch centre.
    painted(&mut app, &ctx, vec![egui::Event::PointerMoved(idle_menu_at)], 0.2);
    painted(&mut app, &ctx, vec![button(idle_menu_at, secondary, true)], 0.3);
    painted(&mut app, &ctx, vec![button(idle_menu_at, secondary, false)], 0.35);
    painted(&mut app, &ctx, Vec::new(), 0.4);
    assert!(egui::Popup::is_any_open(&ctx), "idle context menu must be open");

    // Double-click Primary directly over the uncovered hatch while the popup is open.
    // Wait past the triple-click window after opening the menu so egui counts it as a double-click.
    painted(&mut app, &ctx, vec![egui::Event::PointerMoved(hatch_pos)], 1.9);
    assert!(egui::Popup::is_any_open(&ctx));
    painted(
        &mut app,
        &ctx,
        vec![
            button(hatch_pos, primary, true),
            button(hatch_pos, primary, false),
            button(hatch_pos, primary, true),
            button(hatch_pos, primary, false),
        ],
        2.0,
    );
    assert!(ctx.input(|i| i.pointer.button_double_clicked(primary)), "egui must register the primary double-click");
    assert!(app.hatch_dlg.is_none(), "double-click over hatch while popup is open must not open Hatch Edit");
    assert_ne!(app.ui.dialog.as_deref(), Some("hatch"));
}
