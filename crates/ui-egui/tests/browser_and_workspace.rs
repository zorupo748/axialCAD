use std::time::Instant;

use cadcraft_doc::{Common, EntityKind, Line, Space};
use cadcraft_engine::Session;
use cadcraft_geom::Vec3;
use cadcraft_ui_egui::browser::{BrowserRow, BrowserSection, BrowserState, apply_entity_click, build_rows};
use cadcraft_ui_egui::ribbon::visible_tabs;
use cadcraft_ui_egui::{CadApp, Services, WorkspaceMode};

fn add_test_lines(session: &mut Session, count: usize) -> Vec<cadcraft_doc::Handle> {
    let Ok(doc) = session.doc_mut() else {
        panic!("active drawing missing");
    };
    let mut handles = Vec::with_capacity(count);
    for i in 0..count {
        let x = i as f64;
        let line = Line { a: Vec3::new(x, 0.0, 0.0), b: Vec3::new(x, 10.0, 0.0) };
        let Ok(h) = doc.add(&Space::Model, Common::default(), EntityKind::Line(line)) else {
            panic!("failed to add line");
        };
        handles.push(h);
    }
    handles
}

#[test]
fn browser_lists_document_origin_ucs_and_1200_entities() {
    let mut session = Session::new();
    let _handles = add_test_lines(&mut session, 1200);
    let state = BrowserState::default();

    let doc_state = &session.docs[session.active];
    let rows = build_rows(doc_state.drawing(), "Drawing 1", &doc_state.selection, &state);

    let has_doc = rows.iter().any(|r| matches!(r, BrowserRow::SectionHeader { section: BrowserSection::Document, .. }));
    let has_origin = rows.iter().any(|r| matches!(r, BrowserRow::SectionHeader { section: BrowserSection::Origin, .. }));
    let has_ucs = rows.iter().any(|r| matches!(r, BrowserRow::SectionHeader { section: BrowserSection::UcsPlanes, .. }));
    let has_2d = rows.iter().any(|r| matches!(r, BrowserRow::SectionHeader { section: BrowserSection::Geometry2D, count: Some(1200), .. }));
    let has_profiles = rows.iter().any(|r| matches!(r, BrowserRow::SectionHeader { section: BrowserSection::Profiles, .. }));
    let has_solids = rows.iter().any(|r| matches!(r, BrowserRow::SectionHeader { section: BrowserSection::SolidsBodies, .. }));
    let has_sketches = rows.iter().any(|r| matches!(r, BrowserRow::SectionHeader { section: BrowserSection::Sketches, .. }));

    assert!(has_doc, "Document header missing");
    assert!(has_origin, "Origin header missing");
    assert!(has_ucs, "UCS/Planes header missing");
    assert!(has_2d, "2D Geometry (1200) header missing");
    assert!(!has_profiles, "Profiles should not appear when empty");
    assert!(!has_solids, "Solids/Bodies should not appear when empty");
    assert!(!has_sketches, "Sketches should not appear when empty");
}

#[test]
fn browser_selection_syncs_with_session_selection() {
    let mut session = Session::new();
    let handles = add_test_lines(&mut session, 3);
    let h1 = handles[0];
    let h2 = handles[1];

    let sel = &mut session.docs[session.active].selection;
    apply_entity_click(sel, h1, false);
    assert_eq!(*sel, vec![h1]);

    apply_entity_click(sel, h2, true);
    assert_eq!(*sel, vec![h1, h2]);

    apply_entity_click(sel, h1, true);
    assert_eq!(*sel, vec![h2]);

    let state = BrowserState::default();
    let doc_state = &session.docs[session.active];
    let rows = build_rows(doc_state.drawing(), "Drawing 1", &doc_state.selection, &state);

    let h1_selected = rows.iter().any(|r| matches!(r, BrowserRow::EntityItem { handle, selected: true, .. } if *handle == h1));
    let h2_selected = rows.iter().any(|r| matches!(r, BrowserRow::EntityItem { handle, selected: true, .. } if *handle == h2));
    assert!(!h1_selected);
    assert!(h2_selected);
}

#[test]
fn ribbon_workspace_filtering_drafting2d_vs_modeling3d() {
    let drafting_ids: Vec<&str> = visible_tabs(WorkspaceMode::Drafting2D).map(|t| t.id).collect();
    assert!(!drafting_ids.contains(&"Modeling3D"), "Modeling3D tab should be hidden in Drafting2D");
    assert!(drafting_ids.contains(&"Home"));
    assert!(drafting_ids.contains(&"Annotate"));

    let modeling_ids: Vec<&str> = visible_tabs(WorkspaceMode::Modeling3D).map(|t| t.id).collect();
    assert!(modeling_ids.contains(&"Modeling3D"), "Modeling3D tab should be visible in Modeling3D");
    // The 3D modeling workspace has its own top bar: the drafting tabs stay in Drafting2D.
    assert!(!modeling_ids.contains(&"Home"), "the Home tab stays in the 2D drafting workspace");
    assert!(!modeling_ids.contains(&"Annotate"), "the Annotate tab stays in the 2D drafting workspace");
    assert!(modeling_ids.contains(&"View"), "navigation stays available in 3D modeling");
    assert!(modeling_ids.contains(&"Manage"), "management stays available in 3D modeling");
    assert!(modeling_ids.contains(&"Output"), "output/print stays available in 3D modeling");
}

#[test]
fn perf_1200_entities_browser_and_headless_ui() {
    let t_session = Instant::now();
    let mut session = Session::new();
    let session_ms = t_session.elapsed().as_secs_f64() * 1000.0;

    let t_entities = Instant::now();
    let handles = add_test_lines(&mut session, 1200);
    let entities_ms = t_entities.elapsed().as_secs_f64() * 1000.0;

    let mut app = CadApp::new(session, Services::default());
    let ctx = egui::Context::default();

    // Warmup frame
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.ui(ui);
    });
    out.textures_delta.clear();

    let t_frame = Instant::now();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.ui(ui);
    });
    let frame_ms = t_frame.elapsed().as_secs_f64() * 1000.0;
    out.textures_delta.clear();

    let t_sel = Instant::now();
    apply_entity_click(&mut app.session.docs[app.session.active].selection, handles[500], false);
    let sel_us = t_sel.elapsed().as_secs_f64() * 1_000_000.0;

    eprintln!(
        "PERF: session_new={session_ms:.2}ms, create_1200_entities={entities_ms:.2}ms, ui_frame_with_browser={frame_ms:.2}ms, select_sync={sel_us:.2}us"
    );
    assert!(frame_ms < 250.0, "UI frame with 1200 entities took too long: {frame_ms:.2}ms");
}

// ---- Visual refinement: panel visibility defaults, persistence and profile separation ----

/// A new profile shows the object browser and the operation-history bar by default when
/// entering the 3D modeling workspace; the 2D drafting workspace shows neither.
#[test]
fn new_profile_shows_both_panels_in_3d_and_neither_in_2d() {
    let mut app = CadApp::new(Session::new(), Services::default());
    assert_eq!(app.ui.workspace_mode, WorkspaceMode::Drafting2D);
    assert!(!app.ui.show_model_browser, "2D drafting starts with no browser");

    app.run("ui.workspace.modeling3d", serde_json::json!({})).unwrap();
    assert!(app.ui.show_model_browser, "entering 3D modeling opens the browser by default");
    assert!(app.ui.show_history_bar, "entering 3D modeling opens the history bar by default");

    app.run("ui.workspace.drafting", serde_json::json!({})).unwrap();
    assert!(!app.ui.show_model_browser && !app.ui.show_history_bar, "entering 2D closes both 3D panels; the drafting layout is untouched");
}

/// Each panel follows its own visibility flag: hiding the browser never hides the history bar.
#[test]
fn the_browser_and_the_history_bar_are_independent() {
    let mut app = CadApp::new(Session::new(), Services::default());
    app.run("ui.workspace.modeling3d", serde_json::json!({})).unwrap();

    app.run("ui.toggle.modelbrowser", serde_json::json!({})).unwrap();
    assert!(!app.ui.show_model_browser);
    assert!(app.ui.show_history_bar, "hiding the browser leaves the history bar visible");

    app.run("ui.toggle.modelbrowser", serde_json::json!({})).unwrap();
    app.run("ui.toggle.historybar", serde_json::json!({})).unwrap();
    assert!(app.ui.show_model_browser, "hiding the history bar leaves the browser visible");
    assert!(!app.ui.show_history_bar);
}

/// The user's panel choices persist across restarts (prefs round trip) and survive the
/// 2D round trip; re-opening a panel clears its hidden flag.
#[test]
fn panel_choices_persist_across_restarts_and_workspace_round_trips() {
    let mut app = CadApp::new(Session::new(), Services::default());
    app.run("ui.workspace.modeling3d", serde_json::json!({})).unwrap();
    app.run("ui.toggle.modelbrowser", serde_json::json!({})).unwrap();
    app.run("ui.toggle.historybar", serde_json::json!({})).unwrap();
    assert!(!app.ui.show_model_browser && !app.ui.show_history_bar);

    // Restart: a fresh app loads the saved preferences.
    let saved = app.prefs_json();
    assert!(saved.contains("modelBrowserHiddenByUser") && saved.contains("historyBarHiddenByUser"), "the choices are persisted: {saved}");
    let mut app2 = CadApp::new(Session::new(), Services::default());
    app2.load_prefs(&saved);
    assert_eq!(app2.ui.workspace_mode, WorkspaceMode::Modeling3D);
    assert!(!app2.ui.show_model_browser && !app2.ui.show_history_bar, "hidden panels stay hidden after a restart");

    // The 2D round trip respects the choices too.
    app2.run("ui.workspace.drafting", serde_json::json!({})).unwrap();
    app2.run("ui.workspace.modeling3d", serde_json::json!({})).unwrap();
    assert!(!app2.ui.show_model_browser && !app2.ui.show_history_bar, "the round trip respects the hidden choices");

    // Re-opening a panel clears its hidden flag and persists as visible.
    app2.run("ui.toggle.modelbrowser", serde_json::json!({})).unwrap();
    app2.run("ui.toggle.historybar", serde_json::json!({})).unwrap();
    assert!(app2.ui.show_model_browser && app2.ui.show_history_bar);
    assert!(!app2.ui.model_browser_hidden_by_user && !app2.ui.history_bar_hidden_by_user);
    let saved2 = app2.prefs_json();
    assert!(!saved2.contains("HiddenByUser"), "re-opened panels persist as visible: {saved2}");

    let mut app3 = CadApp::new(Session::new(), Services::default());
    app3.load_prefs(&saved2);
    assert!(app3.ui.show_model_browser && app3.ui.show_history_bar, "visible panels come back visible");
}
