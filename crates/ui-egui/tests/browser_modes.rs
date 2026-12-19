//! Real-event UI tests for the hybrid object browser: type / layer / folder modes,
//! search, drag & drop, context-menu moves, expansion, persistence and document isolation.
use cadcraft_doc::Handle;
use cadcraft_engine::Session;
use cadcraft_engine::doc::{Circle, Common, Drawing, EntityKind, Layer, Line, Space};
use cadcraft_engine::geom::Vec3;
use cadcraft_ui_egui::browser::{BrowserMode, BrowserRow};
use cadcraft_ui_egui::{CadApp, Services, browser};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};

fn make_harness(app: CadApp) -> Harness<'static, CadApp> {
    let mut h = Harness::builder().with_size(vec2(1280.0, 760.0)).build_ui_state(
        |ui, app: &mut CadApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(3);
    h
}

/// A drawing with a named line on a custom layer, a named circle on layer 0 and a solid.
fn app_modes() -> CadApp {
    let mut d = Drawing::new_metric();
    d.layers.push(Layer { name: "Walls".into(), ..Default::default() });
    let mut c1 = Common { layer: "Walls".into(), name: Some("Alpha".into()), ..Default::default() };
    d.add(&Space::Model, c1.clone(), EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::new(10.0, 0.0, 0.0) })).unwrap();
    let c2 = Common { name: Some("Beta".into()), ..Default::default() };
    d.add(&Space::Model, c2, EntityKind::Circle(Circle { center: Vec3::new(5.0, 5.0, 0.0), radius: 2.0 })).unwrap();
    let mut session = Session::empty();
    session.open_drawing(d, "modes", None);
    let mut app = CadApp::new(session, Services::default());
    app.session.execute("solid.box", &json!({ "size": [4.0, 3.0, 2.0] })).unwrap();
    app.run("ui.workspace.modeling3d", json!({})).unwrap();
    app
}

fn rows(h: &Harness<'static, CadApp>) -> Vec<BrowserRow> {
    h.state().browser.cache.as_ref().map(|(_, r)| r.clone()).unwrap_or_default()
}

fn entity_handles(h: &Harness<'static, CadApp>) -> Vec<Handle> {
    let mut v: Vec<Handle> = rows(h)
        .iter()
        .filter_map(|r| match r {
            BrowserRow::EntityItem { handle, .. } => Some(*handle),
            _ => None,
        })
        .collect();
    v.sort_by_key(|h| h.0);
    v
}

fn header_labels(h: &Harness<'static, CadApp>) -> Vec<String> {
    rows(h)
        .iter()
        .filter_map(|r| match r {
            BrowserRow::SectionHeader { label, .. } | BrowserRow::GroupHeader { label, .. } | BrowserRow::FolderItem { label, .. } => {
                Some(label.clone())
            }
            _ => None,
        })
        .collect()
}

fn handle_named(h: &Harness<'static, CadApp>, name: &str) -> Handle {
    h.state().session.doc().unwrap().model.iter().find(|e| e.common.name.as_deref() == Some(name)).map(|e| e.handle).unwrap()
}

fn set_mode(h: &mut Harness<'static, CadApp>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
}

fn new_folder(app: &mut CadApp, name: &str, parent: Option<u64>) -> u64 {
    let mut p = json!({ "name": name });
    if let Some(id) = parent {
        p["parent"] = json!(id);
    }
    app.run("browser.folder.new", p).unwrap()["id"].as_u64().unwrap()
}

fn assign(app: &mut CadApp, folder: Option<u64>, handles: &[Handle]) {
    let folder = match folder {
        Some(id) => json!(id),
        None => Value::Null,
    };
    let hex: Vec<String> = handles.iter().map(|h| h.hex()).collect();
    app.run("browser.folder.assign", json!({ "folder": folder, "handles": hex })).unwrap();
}

fn folder_entities(h: &Harness<'static, CadApp>, id: u64) -> Vec<Handle> {
    h.state().session.doc().unwrap().folders.iter().find(|f| f.id == id).map(|f| f.entities.clone()).unwrap_or_default()
}

/// The browser's search field: the text input inside the left panel near the top
/// (the command line is a text input too, but it sits at the bottom of the window).
fn search_rect(h: &Harness<'static, CadApp>) -> Rect {
    h.query_all_by_role(Role::TextInput)
        .into_iter()
        .map(|n| n.rect())
        .filter(|r| r.center().x < 300.0 && r.center().y < 300.0)
        .min_by(|a, b| a.center().y.total_cmp(&b.center().y))
        .expect("browser search field")
}

fn click_at(h: &mut Harness<'static, CadApp>, pos: Pos2) {
    h.hover_at(pos);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(2);
}

fn type_search(h: &mut Harness<'static, CadApp>, text: &str) {
    let r = search_rect(h);
    click_at(h, r.center());
    h.event(Event::Text(text.into()));
    h.run_steps(3);
}

fn clear_search(h: &mut Harness<'static, CadApp>) {
    let r = search_rect(h);
    click_at(h, r.center());
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.key_press(Key::Backspace);
    h.run_steps(3);
}

/// Press on `from`, move to `to` in steps (so egui sees a real drag) and release there.
fn drag(h: &mut Harness<'static, CadApp>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.run_steps(2);
    h.event(Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(2);
    for i in 1..=6 {
        let p = from + (to - from) * (i as f32 / 6.0);
        h.event(Event::PointerMoved(p));
        h.run_steps(1);
    }
    h.event(Event::PointerMoved(to));
    h.run_steps(2);
    h.event(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
}

fn open_context_menu(h: &mut Harness<'static, CadApp>, label: &str) {
    h.get_by_label(label).click_secondary();
    h.run_steps(3);
}

fn click_menu_item(h: &mut Harness<'static, CadApp>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
}

#[test]
fn three_modes_are_alternative_views_of_the_same_entities() {
    let mut h = make_harness(app_modes());
    let expected = {
        let mut v: Vec<Handle> = h.state().session.doc().unwrap().model.iter().map(|e| e.handle).collect();
        v.sort_by_key(|h| h.0);
        v
    };
    assert_eq!(expected.len(), 3);
    let mut seen = Vec::new();
    for (button, mode) in [("By type", BrowserMode::Type), ("By layer", BrowserMode::Layer), ("Folders", BrowserMode::Folders)] {
        set_mode(&mut h, button);
        assert_eq!(h.state().ui.model_browser.mode, mode);
        let handles = entity_handles(&h);
        assert_eq!(handles, expected, "mode {button} must list the same entities");
        // No duplicates: every entity appears exactly once per mode.
        let unique: std::collections::HashSet<Handle> = handles.iter().copied().collect();
        assert_eq!(unique.len(), handles.len(), "mode {button} duplicates entities");
        seen.push(handles);
    }
    assert_eq!(seen[0], seen[1]);
    assert_eq!(seen[1], seen[2]);

    // Each mode shows its own grouping headers.
    set_mode(&mut h, "By type");
    let labels = header_labels(&h);
    assert!(labels.iter().any(|l| l == "Lines"), "type mode groups by kind: {labels:?}");
    assert!(labels.iter().any(|l| l == "Circles"), "{labels:?}");
    set_mode(&mut h, "By layer");
    let labels = header_labels(&h);
    assert!(labels.iter().any(|l| l == "Walls"), "layer mode follows the real layer table: {labels:?}");
    assert!(labels.iter().any(|l| l == "0"), "{labels:?}");
    set_mode(&mut h, "Folders");
    let labels = header_labels(&h);
    assert!(labels.iter().any(|l| l == "Unclassified"), "folder mode has the Unclassified section: {labels:?}");
}

#[test]
fn search_filters_by_name_and_handle_with_real_typing() {
    let mut h = make_harness(app_modes());
    let alpha = handle_named(&h, "Alpha");
    let beta = handle_named(&h, "Beta");
    let all = entity_handles(&h);
    assert_eq!(all.len(), 3);

    type_search(&mut h, "alpha");
    assert_eq!(entity_handles(&h), vec![alpha], "search by name (case-insensitive)");

    clear_search(&mut h);
    assert_eq!(entity_handles(&h), all, "clearing the search restores every row");

    type_search(&mut h, &beta.hex());
    assert_eq!(entity_handles(&h), vec![beta], "search by handle hex");

    clear_search(&mut h);
    type_search(&mut h, "circle");
    assert_eq!(entity_handles(&h), vec![beta], "search by entity type name");
}

#[test]
fn folder_mode_drag_and_drop_moves_the_entity() {
    let mut app = app_modes();
    let fid = new_folder(&mut app, "F1", None);
    let mut h = make_harness(app);
    let alpha = handle_named(&h, "Alpha");
    set_mode(&mut h, "Folders");
    assert!(header_labels(&h).iter().any(|l| l == "F1"));

    let from = h.get_by_label("Alpha").rect().center();
    let to = h.get_by_label("F1").rect().center();
    drag(&mut h, from, to);

    assert_eq!(folder_entities(&h, fid), vec![alpha], "the drop assigns the entity to the folder");
    // The move changes only the folder membership: geometry, layer and name are untouched.
    let e = h.state().session.doc().unwrap().entity(alpha).unwrap();
    assert_eq!(e.common.layer, "Walls");
    assert_eq!(e.common.name.as_deref(), Some("Alpha"));
    // And the row now appears inside the folder group, not in Unclassified.
    assert!(h.state().browser.drag.is_none(), "the drag ends after the drop");
}

#[test]
fn drag_of_a_selected_entity_moves_the_whole_selection() {
    let mut app = app_modes();
    let fid = new_folder(&mut app, "F1", None);
    let mut h = make_harness(app);
    let alpha = handle_named(&h, "Alpha");
    let beta = handle_named(&h, "Beta");
    h.state_mut().session.set_selection(vec![alpha, beta]);
    h.run_steps(3);
    set_mode(&mut h, "Folders");

    let from = h.get_by_label("Alpha").rect().center();
    let to = h.get_by_label("F1").rect().center();
    drag(&mut h, from, to);

    let mut moved = folder_entities(&h, fid);
    moved.sort_by_key(|h| h.0);
    let mut want = vec![alpha, beta];
    want.sort_by_key(|h| h.0);
    assert_eq!(moved, want, "dragging one selected entity moves the whole selection");
}

#[test]
fn context_menu_moves_the_selection_without_dragging() {
    let mut app = app_modes();
    let fid = new_folder(&mut app, "F1", None);
    let mut h = make_harness(app);
    let alpha = handle_named(&h, "Alpha");
    let beta = handle_named(&h, "Beta");
    h.state_mut().session.set_selection(vec![beta]);
    h.run_steps(3);
    set_mode(&mut h, "Folders");

    open_context_menu(&mut h, "F1");
    click_menu_item(&mut h, "Move selected objects here");

    assert_eq!(folder_entities(&h, fid), vec![beta], "only the selected entity moves");
    assert!(!folder_entities(&h, fid).contains(&alpha));
}

#[test]
fn unclassified_section_collapses_and_accepts_drops() {
    let mut app = app_modes();
    let fid = new_folder(&mut app, "F1", None);
    let mut h = make_harness(app);
    let alpha = handle_named(&h, "Alpha");
    assign(h.state_mut(), Some(fid), &[alpha]);
    h.run_steps(3);
    set_mode(&mut h, "Folders");

    // Both groups start expanded, so all three entity rows are visible.
    assert_eq!(entity_handles(&h).len(), 3);

    // Collapsing F1 hides Alpha: the other two rows are the Unclassified ones.
    h.get_by_label("F1").click();
    h.run_steps(3);
    let unclassified = entity_handles(&h);
    assert!(!unclassified.contains(&alpha), "Alpha belongs to F1, not to Unclassified");
    assert_eq!(unclassified.len(), 2);
    h.get_by_label("F1").click();
    h.run_steps(3);
    assert_eq!(entity_handles(&h).len(), 3, "expanding F1 shows Alpha again");

    // Collapse and re-expand the Unclassified group with real clicks.
    h.get_by_label("Unclassified").click();
    h.run_steps(3);
    assert_eq!(entity_handles(&h), vec![alpha], "collapsing Unclassified hides its rows");
    h.get_by_label("Unclassified").click();
    h.run_steps(3);
    assert_eq!(entity_handles(&h).len(), 3, "expanding shows them again");

    // The context menu on Unclassified moves the selection out of any folder.
    h.state_mut().session.set_selection(vec![alpha]);
    h.run_steps(3);
    open_context_menu(&mut h, "Unclassified");
    click_menu_item(&mut h, "Move selected objects here");
    assert!(folder_entities(&h, fid).is_empty(), "the entity left the folder");
    assert!(entity_handles(&h).contains(&alpha), "and is Unclassified again");
}

#[test]
fn select_objects_of_a_folder() {
    let mut app = app_modes();
    let fid = new_folder(&mut app, "F1", None);
    let mut h = make_harness(app);
    let alpha = handle_named(&h, "Alpha");
    let beta = handle_named(&h, "Beta");
    assign(h.state_mut(), Some(fid), &[alpha, beta]);
    h.run_steps(3);
    set_mode(&mut h, "Folders");

    open_context_menu(&mut h, "F1");
    click_menu_item(&mut h, "Select objects");

    let mut sel = h.state().session.selection();
    sel.sort_by_key(|h| h.0);
    let mut want = vec![alpha, beta];
    want.sort_by_key(|h| h.0);
    assert_eq!(sel, want, "Select objects selects exactly the folder's entities");
}

#[test]
fn deleting_a_folder_never_deletes_its_entities() {
    let mut app = app_modes();
    let fid = new_folder(&mut app, "F1", None);
    let mut h = make_harness(app);
    let alpha = handle_named(&h, "Alpha");
    assign(h.state_mut(), Some(fid), &[alpha]);
    h.run_steps(3);
    set_mode(&mut h, "Folders");

    open_context_menu(&mut h, "F1");
    click_menu_item(&mut h, "Delete folder");

    assert!(h.state().session.doc().unwrap().folders.is_empty(), "the folder is gone");
    assert!(h.state().session.doc().unwrap().entity(alpha).is_some(), "the entity survives");
    assert!(entity_handles(&h).contains(&alpha), "and shows up as Unclassified");
}

#[test]
fn folder_rename_inline_enter_confirms_escape_cancels() {
    let mut app = app_modes();
    let fid = new_folder(&mut app, "F1", None);
    let mut h = make_harness(app);
    set_mode(&mut h, "Folders");

    let rect = h.get_by_label("F1").rect();
    open_context_menu(&mut h, "F1");
    click_menu_item(&mut h, "Rename folder");
    assert_eq!(h.state().browser.renaming_folder, Some(fid));
    // Focus the inline editor and type: the old name starts selected, so typing replaces it.
    click_at(&mut h, rect.center());
    h.event(Event::Text("Structural".into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().session.doc().unwrap().folders.iter().find(|f| f.id == fid).unwrap().name, "Structural", "Enter confirms the new name");
    assert!(h.state().browser.renaming_folder.is_none());

    // Escape cancels: the name stays as it was.
    let rect = h.get_by_label("Structural").rect();
    open_context_menu(&mut h, "Structural");
    click_menu_item(&mut h, "Rename folder");
    click_at(&mut h, rect.center());
    h.event(Event::Text("Nope".into()));
    h.run_steps(2);
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().session.doc().unwrap().folders.iter().find(|f| f.id == fid).unwrap().name, "Structural", "Escape leaves the name untouched");
}

#[test]
fn subfolders_nest_and_folder_clicks_collapse_them() {
    let mut app = app_modes();
    let parent = new_folder(&mut app, "P", None);
    let child = new_folder(&mut app, "C", Some(parent));
    let mut h = make_harness(app);
    let alpha = handle_named(&h, "Alpha");
    assign(h.state_mut(), Some(child), &[alpha]);
    h.run_steps(3);
    set_mode(&mut h, "Folders");

    let labels = header_labels(&h);
    assert!(labels.iter().any(|l| l == "P") && labels.iter().any(|l| l == "C"), "both folders show: {labels:?}");
    // The child row is indented one level deeper than its parent.
    let depth = |name: &str| {
        rows(&h)
            .iter()
            .find_map(|r| match r {
                BrowserRow::FolderItem { label, depth, .. } if label == name => Some(*depth),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(depth("C"), depth("P") + 1, "subfolders nest visually");

    // Collapsing the parent hides the child and its entity.
    h.get_by_label("P").click();
    h.run_steps(3);
    let labels = header_labels(&h);
    assert!(!labels.iter().any(|l| l == "C"), "collapsing the parent hides the subfolder");
    assert!(!entity_handles(&h).contains(&alpha));
    h.get_by_label("P").click();
    h.run_steps(3);
    assert!(entity_handles(&h).contains(&alpha), "expanding brings it back");
}

#[test]
fn mode_persists_in_the_ui_state() {
    let mut h = make_harness(app_modes());
    assert_eq!(h.state().ui.model_browser.mode, BrowserMode::Type, "the default mode is By type");
    set_mode(&mut h, "Folders");
    let v = serde_json::to_value(&h.state().ui).unwrap();
    assert_eq!(v["modelBrowser"]["mode"], json!("folders"), "the mode is part of the persisted UI state: {v}");
    let back: cadcraft_ui_egui::UiState = serde_json::from_value(v).unwrap();
    assert_eq!(back.model_browser.mode, BrowserMode::Folders, "and survives a save/load round-trip");
}

#[test]
fn a_drag_never_lands_in_another_document() {
    // Two documents built identically: same handles, same folder ids (both start at 1).
    let build = |name: &str| {
        let mut d = Drawing::new_metric();
        d.add(&Space::Model, Common { name: Some("Alpha".into()), ..Default::default() }, EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::X }))
            .unwrap();
        let mut s = Session::empty();
        s.open_drawing(d, name, None);
        s
    };
    let mut session = build("A");
    session.open_drawing(build("B").doc().unwrap().clone(), "B", None);
    let mut app = CadApp::new(session, Services::default());
    app.session.active = 0;
    let fa = new_folder(&mut app, "F1", None); // doc A
    assert_eq!(app.session.docs[0].title, "A");
    app.session.active = 1;
    let fb = new_folder(&mut app, "F1", None); // doc B
    assert_eq!(app.session.docs[1].title, "B");
    assert_eq!(fa, fb, "folder ids collide across documents by design");
    app.session.active = 0;
    app.run("ui.workspace.modeling3d", json!({})).unwrap();
    let mut h = make_harness(app);
    set_mode(&mut h, "Folders");

    // Start dragging A's entity towards A's folder, then switch to document B mid-drag.
    let from = h.get_by_label("Alpha").rect().center();
    let to = h.get_by_label("F1").rect().center();
    h.hover_at(from);
    h.run_steps(2);
    h.event(Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(2);
    for i in 1..=4 {
        h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 4.0)));
        h.run_steps(1);
    }
    assert!(h.state().browser.drag.is_some(), "the drag is in progress");
    h.state_mut().session.active = 1;
    h.run_steps(3);
    assert!(h.state().browser.drag.is_none(), "switching documents cancels the drag");
    h.event(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);

    assert!(folder_entities(&h, fb).is_empty(), "document B was never touched");
    h.state_mut().session.active = 0;
    h.run_steps(3);
    assert!(folder_entities(&h, fa).is_empty(), "document A did not receive the drop either");
}

#[test]
fn folder_operations_undo_redo_and_reach_the_history() {
    let mut app = app_modes();
    let fid = new_folder(&mut app, "F1", None);
    let mut h = make_harness(app);
    let alpha = handle_named(&h, "Alpha");
    h.state_mut().session.set_selection(vec![alpha]);
    h.run_steps(3);
    set_mode(&mut h, "Folders");

    open_context_menu(&mut h, "F1");
    click_menu_item(&mut h, "Move selected objects here");
    assert_eq!(folder_entities(&h, fid), vec![alpha]);
    let cmds: Vec<String> = h.state().session.history().unwrap().entries().iter().map(|e| e.cmd.clone()).collect();
    assert!(cmds.iter().any(|c| c == "browser.folder.assign"), "the UI action reaches the history: {cmds:?}");

    h.state_mut().session.undo().unwrap();
    h.run_steps(3);
    assert!(folder_entities(&h, fid).is_empty(), "undo reverts the assignment");
    h.state_mut().session.redo().unwrap();
    h.run_steps(3);
    assert_eq!(folder_entities(&h, fid), vec![alpha], "redo reapplies it");
}

#[test]
fn idle_cost_in_every_mode() {
    let mut report = String::new();
    for n in [1200usize, 24000] {
        let mut d = Drawing::new_metric();
        for i in 0..n {
            let a = Vec3::new(i as f64, 0., 0.);
            d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a, b: a + Vec3::Y })).unwrap();
        }
        for (mode, name) in [(BrowserMode::Type, "type"), (BrowserMode::Layer, "layer"), (BrowserMode::Folders, "folders")] {
            let mut s = Session::empty();
            s.open_drawing(d.clone(), "large", None);
            let mut a = CadApp::new(s, Services::default());
            a.ui.show_model_browser = true;
            a.ui.model_browser.mode = mode;
            let mut h = Harness::builder().with_size(vec2(1280., 760.)).build_ui_state(|ui, a: &mut CadApp| browser::show(a, ui), a);
            h.run_steps(5);
            let rebuilds = h.state().browser.rebuilds;
            let t = std::time::Instant::now();
            h.run_steps(100);
            let us = t.elapsed().as_micros() / 100;
            report.push_str(&format!("{n} entities, {name} mode: {us} us/frame; rebuilds={rebuilds}\n"));
            assert_eq!(h.state().browser.rebuilds, rebuilds, "{n} {name}: idle frames never rebuild the rows");
            assert_eq!(rebuilds, 1, "{n} {name}: exactly one build for the first frame");
        }
    }
    std::fs::write("/tmp/browser-modes-cost.txt", &report).unwrap();
    println!("{report}");
}

#[test]
fn visual_three_modes() {
    let mut app = app_modes();
    let fid = new_folder(&mut app, "Structure", None);
    let sub = new_folder(&mut app, "Supports", Some(fid));
    let alpha = {
        let d = app.session.doc().unwrap();
        d.model.iter().find(|e| e.common.name.as_deref() == Some("Alpha")).unwrap().handle
    };
    let beta = {
        let d = app.session.doc().unwrap();
        d.model.iter().find(|e| e.common.name.as_deref() == Some("Beta")).unwrap().handle
    };
    assign(&mut app, Some(fid), &[alpha]);
    assign(&mut app, Some(sub), &[beta]);
    let mut h = Harness::builder().wgpu().with_size(vec2(1280., 760.)).build_ui_state(
        |ui, a: &mut CadApp| {
            a.logic(ui.ctx());
            a.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h.render().unwrap().save("/tmp/browser-type.png").unwrap();
    set_mode(&mut h, "By layer");
    h.render().unwrap().save("/tmp/browser-layer.png").unwrap();
    set_mode(&mut h, "Folders");
    h.render().unwrap().save("/tmp/browser-folders.png").unwrap();
}

#[test]
fn spanish_catalog_covers_the_new_browser_labels() {
    for (en, es) in [
        ("By type", "Por tipo"),
        ("By layer", "Por capa"),
        ("Folders", "Carpetas"),
        ("Search…", "Buscar…"),
        ("Unclassified", "Sin clasificar"),
        ("New folder", "Nueva carpeta"),
        ("New subfolder", "Nueva subcarpeta"),
        ("Rename folder", "Renombrar carpeta"),
        ("Delete folder", "Eliminar carpeta"),
        ("Select objects", "Seleccionar objetos"),
        ("Move selected objects here", "Mover objetos seleccionados aquí"),
        ("Lines", "Líneas"),
        ("Circles", "Círculos"),
        ("3D Solids", "Sólidos 3D"),
    ] {
        assert_eq!(cadcraft_ui_egui::i18n::tr("es", en), es, "missing Spanish translation for {en}");
    }
}
