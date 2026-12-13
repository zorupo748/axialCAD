//! Integration tests for Start page virtual folders and persistent model catalog.

use cadcraft_engine::Session;
use cadcraft_ui_egui::catalog::CatalogView;
use cadcraft_ui_egui::{CadApp, RECENT_FILES, Services};
use egui_kittest::Harness;

fn make_fictitious_files(tag: &str, names: &[&str]) -> (std::path::PathBuf, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("axialcad-catalog-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let paths = names
        .iter()
        .map(|name| {
            let p = dir.join(name);
            std::fs::write(&p, b"0\nEOF\n").unwrap();
            p.to_string_lossy().to_string()
        })
        .collect();
    (dir, paths)
}

#[test]
fn catalog_persists_beyond_recent_limit_and_unpin() {
    let (dir, files) = make_fictitious_files(
        "overflow",
        &["target.dwg", "r01.dwg", "r02.dwg", "r03.dwg", "r04.dwg", "r05.dwg", "r06.dwg", "r07.dwg", "r08.dwg", "r09.dwg", "r10.dwg"],
    );
    let target = &files[0];

    let mut app = CadApp::new(Session::empty(), Services::default());
    let fid = app.ui.catalog.create_folder("Architecture", "blue").unwrap();
    let eid = app.catalog_add_drawing(target, Some(&fid));
    app.toggle_pinned(target);
    assert!(app.ui.pinned_files.contains(target));

    // Unpin and overflow recent_files past RECENT_FILES (9)
    app.toggle_pinned(target);
    assert!(!app.ui.pinned_files.contains(target));
    for p in &files[1..] {
        app.remember_recent(p.clone());
    }
    assert_eq!(app.ui.recent_files.len(), RECENT_FILES);
    assert!(!app.ui.recent_files.contains(target));

    // Persist and restore in a fresh CadApp (fictitious profile)
    let saved = app.prefs_json();
    let mut restored = CadApp::new(Session::empty(), Services::default());
    restored.load_prefs(&saved);

    let entry = restored.ui.catalog.entry_by_id(&eid).expect("catalog entry preserved");
    assert_eq!(entry.path, *target);
    assert_eq!(entry.folder_id.as_deref(), Some(fid.as_str()));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn legacy_prefs_compatibility_and_other_prefs_preserve_catalog() {
    let mut app = CadApp::new(Session::empty(), Services::default());
    let legacy = serde_json::json!({
        "recentFiles": ["/fictitious/a.dwg", "/fictitious/b.dwg"],
        "pinnedFiles": ["/fictitious/fav.dwg"]
    })
    .to_string();
    app.load_prefs(&legacy);

    // Legacy entries are seeded into Unfiled
    assert!(app.ui.catalog.entry_by_path("/fictitious/a.dwg").is_some());
    assert!(app.ui.catalog.entry_by_path("/fictitious/b.dwg").is_some());
    assert!(app.ui.catalog.entry_by_path("/fictitious/fav.dwg").is_some());

    // Create a folder and move a.dwg into it, then change an unrelated preference
    let fid = app.ui.catalog.create_folder("Civil", "green").unwrap();
    let eid = app.ui.catalog.entry_by_path("/fictitious/a.dwg").unwrap().id.clone();
    app.ui.catalog.move_entries_to_folder(std::slice::from_ref(&eid), Some(&fid));
    app.ui.theme = cadcraft_ui_egui::theme::ThemePref::Dark;

    let saved = app.prefs_json();
    let mut reopened = CadApp::new(Session::empty(), Services::default());
    reopened.load_prefs(&saved);

    assert_eq!(reopened.ui.theme, cadcraft_ui_egui::theme::ThemePref::Dark);
    assert_eq!(reopened.ui.catalog.folder_by_id(&fid).unwrap().name, "Civil");
    assert_eq!(reopened.ui.catalog.entry_by_id(&eid).unwrap().folder_id.as_deref(), Some(fid.as_str()));
}

#[test]
fn save_as_does_not_overwrite_original_catalog_entry() {
    let mut app = CadApp::new(Session::empty(), Services::default());
    let fid = app.ui.catalog.create_folder("Facades", "amber").unwrap();
    let orig_id = app.catalog_add_drawing("/fictitious/facade_v1.dwg", Some(&fid));

    // Simulate Save As creating a new file
    app.remember_recent("/fictitious/facade_v2.dwg".to_string());

    let orig = app.ui.catalog.entry_by_id(&orig_id).expect("original entry untouched");
    assert_eq!(orig.path, "/fictitious/facade_v1.dwg");
    assert_eq!(orig.folder_id.as_deref(), Some(fid.as_str()));

    let copy = app.ui.catalog.entry_by_path("/fictitious/facade_v2.dwg").expect("new entry created");
    assert_ne!(copy.id, orig_id);
    assert_eq!(copy.folder_id, None);
}

#[test]
fn missing_file_relocate_preserves_folder_and_favorite() {
    let mut app = CadApp::new(Session::empty(), Services::default());
    let fid = app.ui.catalog.create_folder("MEP", "teal").unwrap();
    let old_path = "/fictitious/old_dir/ducts.dwg";
    let new_path = "/fictitious/new_dir/ducts_final.dwg";

    let eid = app.catalog_add_drawing(old_path, Some(&fid));
    app.toggle_pinned(old_path);
    assert!(app.ui.pinned_files.contains(&old_path.to_string()));

    assert!(app.catalog_relocate_entry(&eid, new_path));

    let entry = app.ui.catalog.entry_by_id(&eid).unwrap();
    assert_eq!(entry.path, new_path);
    assert_eq!(entry.folder_id.as_deref(), Some(fid.as_str()));
    assert!(!app.ui.pinned_files.contains(&old_path.to_string()));
    assert!(app.ui.pinned_files.contains(&new_path.to_string()));
}

#[test]
fn folder_operations_and_remove_never_delete_disk_files() {
    let (dir, files) = make_fictitious_files("ops", &["one.dwg", "two.dwg", "three.dwg"]);
    let mut app = CadApp::new(Session::empty(), Services::default());

    let fid = app.ui.catalog.create_folder("Drafts", "slate").unwrap();
    let e1 = app.catalog_add_drawing(&files[0], None);
    let e2 = app.catalog_add_drawing(&files[1], None);
    let e3 = app.catalog_add_drawing(&files[2], Some(&fid));

    // Multi-select move into folder
    app.ui.catalog.move_entries_to_folder(&[e1.clone(), e2.clone()], Some(&fid));
    assert_eq!(app.ui.catalog.entry_by_id(&e1).unwrap().folder_id.as_deref(), Some(fid.as_str()));
    assert_eq!(app.ui.catalog.entry_by_id(&e2).unwrap().folder_id.as_deref(), Some(fid.as_str()));

    // Remove e1 from folder -> moves to Unfiled, still in catalog
    app.ui.catalog.remove_from_folder(std::slice::from_ref(&e1));
    assert_eq!(app.ui.catalog.entry_by_id(&e1).unwrap().folder_id, None);

    // Delete folder -> e2 and e3 remain in Unfiled
    assert!(app.ui.catalog.delete_folder(&fid));
    assert_eq!(app.ui.catalog.entry_by_id(&e2).unwrap().folder_id, None);
    assert_eq!(app.ui.catalog.entry_by_id(&e3).unwrap().folder_id, None);

    // Remove e3 from catalog -> removed from catalog, disk file untouched!
    app.catalog_remove_entries(std::slice::from_ref(&e3));
    assert!(app.ui.catalog.entry_by_id(&e3).is_none());
    for p in &files {
        assert!(std::path::Path::new(p).exists(), "disk file must never be deleted: {p}");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn start_page_ui_renders_folders_views_and_search() {
    let (dir, files) = make_fictitious_files("ui", &["alpha.dwg", "beta.dwg"]);
    let mut app = CadApp::new(Session::empty(), Services::default());
    app.ui.start_tab = true;
    let fid = app.ui.catalog.create_folder("Structures", "purple").unwrap();
    app.catalog_add_drawing(&files[0], Some(&fid));
    app.catalog_add_drawing(&files[1], None);
    app.toggle_pinned(&files[0]);

    let mut harness = Harness::new_ui_state(
        |ui, app| {
            cadcraft_ui_egui::chrome::start_page(app, ui);
        },
        app,
    );
    harness.set_size(egui::vec2(1200.0, 800.0));
    harness.run();

    // Switch views and run search without panics
    harness.state_mut().ui.catalog_view = CatalogView::Favorites;
    harness.run();
    harness.state_mut().ui.catalog_view = CatalogView::Unfiled;
    harness.run();
    harness.state_mut().ui.catalog_view = CatalogView::All;
    harness.state_mut().ui.start_search = "alpha".to_string();
    harness.run();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn favorites_and_folders_are_independent() {
    let mut app = CadApp::new(Session::empty(), Services::default());
    let f1 = app.ui.catalog.create_folder("Zone A", "blue").unwrap();
    let f2 = app.ui.catalog.create_folder("Zone B", "red").unwrap();
    let path = "/fictitious/site_plan.dwg";
    let eid = app.catalog_add_drawing(path, Some(&f1));

    // Toggle favorite on -> folder stays Zone A
    app.toggle_pinned(path);
    assert!(app.ui.pinned_files.contains(&path.to_string()));
    assert_eq!(app.ui.catalog.entry_by_id(&eid).unwrap().folder_id.as_deref(), Some(f1.as_str()));

    // Move to Zone B -> favorite stays on
    app.ui.catalog.move_entries_to_folder(std::slice::from_ref(&eid), Some(&f2));
    assert!(app.ui.pinned_files.contains(&path.to_string()));
    assert_eq!(app.ui.catalog.entry_by_id(&eid).unwrap().folder_id.as_deref(), Some(f2.as_str()));

    // Delete Zone B -> favorite stays on, folder becomes Unfiled
    assert!(app.ui.catalog.delete_folder(&f2));
    assert!(app.ui.pinned_files.contains(&path.to_string()));
    assert_eq!(app.ui.catalog.entry_by_id(&eid).unwrap().folder_id, None);
}

#[test]
fn selecting_and_dragging_do_not_open_drawing() {
    let (dir, files) = make_fictitious_files("drag_select", &["nodragopen.dwg"]);
    let mut app = CadApp::new(Session::empty(), Services::default());
    app.ui.start_tab = true;
    let eid = app.catalog_add_drawing(&files[0], None);

    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut CadApp| {
            cadcraft_ui_egui::chrome::start_page(app, ui);
        },
        app,
    );
    h.run_steps(3);

    // Locate card text on screen using visual bounding rect center (same as start_trash.rs)
    let mut card_pos = None;
    fn find_text(shape: &egui::Shape, needle: &str, out: &mut Option<egui::Pos2>) {
        if out.is_some() {
            return;
        }
        match shape {
            egui::Shape::Text(t) if t.galley.text() == needle => {
                *out = Some(shape.visual_bounding_rect().center());
            }
            egui::Shape::Vec(v) => {
                for s in v {
                    find_text(s, needle, out);
                }
            }
            _ => {}
        }
    }
    for s in &h.output().shapes {
        find_text(&s.shape, "nodragopen.dwg", &mut card_pos);
    }
    let pos = card_pos.expect("card filename rendered");

    // 1. Ctrl+click selects without opening
    let ctrl = egui::Modifiers { ctrl: true, command: true, ..Default::default() };
    h.hover_at(pos);
    h.run_steps(1);
    h.event(egui::Event::ModifiersChanged(ctrl));
    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: ctrl });
    h.run_steps(1);
    h.event(egui::Event::ModifiersChanged(ctrl));
    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: ctrl });
    h.run_steps(3);
    h.event(egui::Event::ModifiersChanged(Default::default()));

    assert!(h.state().ui.selected_model_ids.contains(&eid), "Ctrl+click must select entry");
    assert!(h.state().session.docs.is_empty() && !h.state().opening.busy(), "Ctrl+click must not open drawing");

    // 2. Dragging across card does not open drawing
    let drag_end = pos + egui::vec2(40.0, 20.0);
    h.event(egui::Event::PointerMoved(pos));
    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
    h.event(egui::Event::PointerMoved(drag_end));
    h.run_steps(2);
    assert!(!h.state().ui.dragging_models.is_empty(), "drag must populate dragging_models");
    h.event(egui::Event::PointerButton { pos: drag_end, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
    h.run_steps(3);

    assert!(h.state().session.docs.is_empty() && !h.state().opening.busy(), "drag must not open drawing");

    let _ = std::fs::remove_dir_all(&dir);
}
