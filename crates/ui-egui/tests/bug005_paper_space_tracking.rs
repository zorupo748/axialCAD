//! BUG-005 directed checks, point 1: tracking guides (POLAR / OTRACK) and cursor resolution in
//! PAPER SPACE (layouts).
//!
//! Two situations are driven with real mouse events through the egui kittest harness:
//!
//! * PSPACE (plain paper space): grip-editing a paper-space entity with polar tracking on.
//! * MSPACE (inside the active layout viewport): a LINE command whose points are model-space
//!   coordinates displayed through the viewport's flat paper mapping (the renderer draws the
//!   active viewport's contents with a 2D paper transform, `VpContent`, camera None;
//!   crates/ui-egui/src/canvas.rs:720-795). The guides are observed through
//!   `canvas::tracking_guide_polylines`, the same function the paint code (`draw_tracking`)
//!   uses, and contrasted with an INDEPENDENT computation of where the viewport displays each
//!   model point (paper mapping from the `Viewport` entity and the paper view), so the test
//!   sees what the user sees, not what the canvas transform claims.
//!
//! The orbit-camera case measures what happens when the stored model camera is not a plan
//! view when MSPACE is entered (reachability: `run_layout_set` and `run_mspace` never reset
//! `DocState::camera`, crates/engine/src/cmd/layout.rs:353-380 and 115-143).

use cadcraft_engine::Session;
use cadcraft_engine::doc::{Common, Drawing, EntityKind, Line, Space, Viewport};
use cadcraft_engine::geom::{Vec2, Vec3};
use cadcraft_engine::snap::tracking::PathKind;
use cadcraft_ui_egui::canvas::tracking_guide_polylines;
use cadcraft_ui_egui::{CadApp, Services};
use egui::{Event, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::Harness;
use serde_json::json;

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

fn move_to(h: &mut Harness<'static, CadApp>, pos: Pos2) {
    h.event(Event::PointerMoved(pos));
    h.run_steps(2);
}

fn press(h: &mut Harness<'static, CadApp>, pos: Pos2) {
    h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

fn release(h: &mut Harness<'static, CadApp>, pos: Pos2) {
    h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

fn click(h: &mut Harness<'static, CadApp>, pos: Pos2) {
    move_to(h, pos);
    press(h, pos);
    release(h, pos);
}

fn dist_to_polyline(p: Pos2, poly: &[Pos2]) -> f32 {
    poly.windows(2).map(|w| dist_to_segment(p, w[0], w[1])).fold(f32::INFINITY, f32::min)
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 <= 1e-12 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn polar_track_engaged(h: &Harness<'static, CadApp>) -> bool {
    h.state().canvas.track.as_ref().is_some_and(|tr| tr.paths.iter().any(|p| p.kind == PathKind::Polar))
}

/// PSPACE: a paper-space line from (10,10) to (20,10) on Layout1, selected, with only polar
/// tracking on (no object snaps, no ortho, no OTRACK acquisition, no grid snap).
fn pspace_app() -> (Harness<'static, CadApp>, cadcraft_engine::doc::Handle) {
    let mut d = Drawing::new_metric();
    let paper = Space::Paper("Layout1".into());
    let handle = d.add(&paper, Common::default(), EntityKind::Line(Line { a: Vec3::new(10.0, 10.0, 0.0), b: Vec3::new(20.0, 10.0, 0.0) })).unwrap();
    let mut session = Session::empty();
    session.open_drawing(d, "bug005 pspace", None);
    session.execute("layout.set", &json!({"name": "Layout1"})).unwrap();
    session.execute("view.set", &json!({"center": [15.0, 10.0], "height": 30.0})).unwrap();
    session.set_selection(vec![handle]);
    session.settings.osmode = 0;
    session.settings.orthomode = false;
    session.settings.polarmode = true;
    session.settings.otrack = false;
    session.settings.snapmode = false;
    (make_harness(CadApp::new(session, Services::default())), handle)
}

/// MSPACE: model space holds a line from (0,0) to (20,0). Layout1 holds an 8x6 viewport
/// centred at paper (5,4) looking at model (10,0) 40 units high (0.15 paper units per model
/// unit), so model (0,0) is displayed at paper (3.5,4). `orbit` first leaves the stored model
/// camera in a SW-isometric orientation before switching to the layout, to measure what
/// MSPACE does with a non-plan stored camera.
fn mspace_app(orbit: bool) -> Harness<'static, CadApp> {
    let mut d = Drawing::new_metric();
    d.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(20.0, 0.0, 0.0) })).unwrap();
    let paper = Space::Paper("Layout1".into());
    d.add(
        &paper,
        Common::default(),
        EntityKind::Viewport(Viewport {
            center: Vec3::new(5.0, 4.0, 0.0),
            width: 8.0,
            height: 6.0,
            view_center: Vec2::new(10.0, 0.0),
            view_height: 40.0,
            id: 2,
            on: true,
            ..Default::default()
        }),
    )
    .unwrap();
    let mut session = Session::empty();
    session.open_drawing(d, "bug005 mspace", None);
    if orbit {
        session.execute("view.swiso", &json!({})).unwrap();
    }
    session.execute("layout.set", &json!({"name": "Layout1"})).unwrap();
    session.execute("view.set", &json!({"center": [5.0, 4.0], "height": 10.0})).unwrap();
    session.execute("mspace", &json!({})).unwrap();
    session.settings.osmode = 0;
    session.settings.orthomode = false;
    session.settings.polarmode = true;
    session.settings.otrack = false;
    session.settings.snapmode = false;
    let mut app = CadApp::new(session, Services::default());
    app.canvas.zoom_pending = false;
    make_harness(app)
}

/// Where the ACTIVE VIEWPORT displays a model point on screen: the flat paper mapping the
/// renderer uses for the viewport's contents (paper p = vp.center + (m - vp.view_center) ·
/// vp.height/vp.view_height, then the paper view transform). Computed here independently of
/// the canvas `Xf`, from the `Viewport` entity and the paper view, so it is what the user
/// actually sees drawn.
fn displayed_screen(app: &CadApp, m: Vec3) -> Pos2 {
    let st = app.session.state().unwrap();
    let (_, vp) = st.active_viewport().expect("an active MSPACE viewport");
    let pv = st.paper_view();
    let k = vp.height / vp.view_height;
    let paper = vp.center.xy() + (m.xy() - vp.view_center) * k;
    let xf = app.canvas.xf.unwrap();
    let scale = f64::from(xf.rect.height()) / pv.height;
    let c = xf.rect.center();
    pos2(c.x + ((paper.x - pv.center.x) * scale) as f32, c.y - ((paper.y - pv.center.y) * scale) as f32)
}

/// The model-space lines in the drawing, as (a, b) pairs.
fn model_lines(app: &CadApp) -> Vec<(Vec3, Vec3)> {
    let doc = app.session.doc().unwrap();
    doc.space(&Space::Model)
        .map(|st| {
            st.iter()
                .filter_map(|e| match &e.kind {
                    EntityKind::Line(l) => Some((l.a, l.b)),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn pspace_polar_guide_passes_through_paper_grip_base() {
    // Grip STRETCH of a paper-space line in plain paper space, dragging along +X (paper).
    let (mut h, handle) = pspace_app();
    let base3 = Vec3::new(10.0, 10.0, 0.0);
    let xf = h.state().canvas.xf.unwrap();
    click(&mut h, xf.to_screen3(base3));
    assert_eq!(
        h.state().session.running.as_ref().map(|r| r.id.as_str()),
        Some("grip.stretch"),
        "clicking a paper-space grip must start grip editing in PSPACE"
    );
    // Drag along +X (paper units), at the base's own elevation.
    let xf = h.state().canvas.xf.unwrap();
    move_to(&mut h, xf.to_screen3(base3 + Vec3::new(4.0, 0.0, 0.0)));
    h.run_steps(2);
    assert!(polar_track_engaged(&h), "polar tracking must engage in paper space");
    // Every painted guide must pass through the screen position of the paper-space base.
    let app = h.state();
    let xf = app.canvas.xf.unwrap();
    let base_screen = xf.to_screen3(base3);
    let polys = tracking_guide_polylines(app, &xf, 1000.0);
    assert!(!polys.is_empty(), "a polar guide must be painted while tracking in PSPACE");
    for poly in &polys {
        let d = dist_to_polyline(base_screen, poly);
        assert!(d < 2.0, "PSPACE: tracking guide misses the paper-space base point ({d:.1} pt)");
    }
    // The resolved 3D cursor must sit on the painted guide (cursor/guide coherence).
    let cursor3 = app.canvas.cursor3.expect("a 3D cursor must be resolved while tracking in PSPACE");
    for poly in &polys {
        let d = dist_to_polyline(xf.to_screen3(cursor3), poly);
        assert!(d < 2.0, "PSPACE: cursor and guide disagree on screen ({d:.1} pt)");
    }
    assert!(cursor3.z.abs() < 1e-6, "PSPACE cursor must stay on the paper plane, got {cursor3:?}");
    // Click: the stored point must be the tracked paper-space point.
    let target = xf.to_screen3(base3 + Vec3::new(4.0, 0.0, 0.0));
    click(&mut h, target);
    let doc = h.state().session.doc().unwrap();
    let Some(EntityKind::Line(line)) = doc.entity(handle).map(|e| &e.kind) else {
        panic!("the stretched entity must still be a line");
    };
    assert!((line.a - Vec3::new(14.0, 10.0, 0.0)).len() < 1e-4, "PSPACE: the stretched grip must land on the polar ray, got {:?}", line.a);
}

#[test]
fn mspace_polar_guide_matches_the_viewport_display_mapping() {
    // LINE inside the active MSPACE viewport (plan camera): the painted polar guide must pass
    // through where the VIEWPORT displays the model base point (flat paper mapping), the
    // cursor must sit on the guide, and the stored points must be model coordinates.
    let mut h = mspace_app(false);
    assert!(h.state().session.camera().is_plan(), "the stored camera must be plan for this check");
    // The canvas transform and the independent viewport display mapping must agree (plan camera).
    {
        let app = h.state();
        let xf = app.canvas.xf.unwrap();
        for m in [Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 0.0), Vec3::new(20.0, 0.0, 0.0)] {
            let d = xf.to_screen3(m).distance(displayed_screen(app, m));
            assert!(d < 1.0, "MSPACE plan camera: canvas transform and viewport display mapping disagree ({d:.1} pt) at {m:?}");
        }
    }
    h.state_mut().cmdline("line");
    h.run_steps(2);
    assert_eq!(h.state().session.running.as_ref().map(|r| r.id.as_str()), Some("line"));
    // First point: model (0,0,0), clicked where the viewport displays it (screen round-trip
    // through f32 point coordinates, hence the tolerance).
    let first = displayed_screen(h.state(), Vec3::new(0.0, 0.0, 0.0));
    click(&mut h, first);
    let base3 = h.state().session.current_prompt().and_then(|p| p.base3).expect("LINE continuation base");
    assert!(
        (base3 - Vec3::new(0.0, 0.0, 0.0)).len() < 1e-3,
        "MSPACE: the first LINE point must be the model origin clicked through the viewport, got {base3:?}"
    );
    // Drag along model +X, where the viewport displays model (4,0,0).
    let target = displayed_screen(h.state(), Vec3::new(4.0, 0.0, 0.0));
    move_to(&mut h, target);
    h.run_steps(2);
    assert!(polar_track_engaged(&h), "polar tracking must engage inside the MSPACE viewport");
    // The painted guide must pass through the DISPLAYED position of the model base point.
    let app = h.state();
    let xf = app.canvas.xf.unwrap();
    let base_screen = displayed_screen(app, base3);
    let polys = tracking_guide_polylines(app, &xf, 1000.0);
    assert!(!polys.is_empty(), "a polar guide must be painted while tracking in MSPACE");
    for poly in &polys {
        let d = dist_to_polyline(base_screen, poly);
        assert!(
            d < 2.0,
            "MSPACE: tracking guide misses the viewport-displayed base point ({d:.1} pt; the guide does not follow the viewport transformation)"
        );
    }
    // The resolved cursor must be a model point on the +X ray and sit on the painted guide.
    let cursor3 = app.canvas.cursor3.expect("a 3D cursor must be resolved while tracking in MSPACE");
    assert!((cursor3 - base3).y.abs() < 1e-3 && cursor3.z.abs() < 1e-3, "MSPACE cursor must stay on the model +X ray, got {cursor3:?}");
    assert!((cursor3.x - 4.0).abs() < 0.5, "MSPACE cursor must follow the drag along +X, got {cursor3:?}");
    for poly in &polys {
        let d = dist_to_polyline(xf.to_screen3(cursor3), poly);
        assert!(d < 2.0, "MSPACE: cursor and guide disagree on screen ({d:.1} pt)");
    }
    // Click: the stored segment must be model-space geometry through the viewport.
    click(&mut h, target);
    let lines = model_lines(h.state());
    assert_eq!(lines.len(), 2, "MSPACE: LINE must add one model-space segment");
    let (a, b) = lines[1];
    assert!((a - base3).len() < 1e-3, "MSPACE: stored start must be the clicked model origin, got {a:?} vs {base3:?}");
    assert!((b - Vec3::new(4.0, 0.0, 0.0)).len() < 0.5, "MSPACE: stored end must follow the tracked drag, got {b:?}");
}

#[test]
fn mspace_orbit_camera_cursor_resolution_vs_displayed_content() {
    // Reachability and measurement: the stored model camera is left in a SW-isometric
    // orientation, then the layout is shown and MSPACE entered. `run_layout_set` and
    // `run_mspace` never reset `DocState::camera` (crates/engine/src/cmd/layout.rs), so the
    // canvas `Xf` carries a non-plan camera while the viewport's contents are drawn with the
    // flat 2D paper mapping (VpContent, canvas.rs:789, camera None). This test MEASURES the
    // disagreement and characterises the current behaviour (see the audit report for the
    // classification): with a non-plan stored camera, cursor resolution and guide painting do
    // not agree with the displayed viewport content.
    let mut h = mspace_app(true);
    let cam = h.state().session.camera();
    assert!(!cam.is_plan(), "the stored SW-isometric camera must survive into MSPACE (reachability)");
    // (a) Where the viewport displays model points vs where the canvas `Xf` paints them
    // (guides, snap markers and previews are painted through this `Xf`).
    {
        let app = h.state();
        let xf = app.canvas.xf.unwrap();
        let mut worst: f32 = 0.0;
        for m in [Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0), Vec3::new(20.0, 0.0, 0.0)] {
            let shown = displayed_screen(app, m);
            let painted = xf.to_screen3(m);
            let d = shown.distance(painted);
            worst = worst.max(d);
            eprintln!("MSPACE orbit camera: model {m:?} displayed at {shown:?} but canvas Xf paints it at {painted:?} ({d:.1} pt apart)");
        }
        assert!(
            worst > 2.0,
            "with a non-plan stored camera the canvas transform must visibly disagree with the viewport display mapping (measured worst {worst:.1} pt)"
        );
    }
    // (b) Cursor resolution: click where the viewport DISPLAYS the model origin during LINE and
    // read back the model point the app resolved there.
    h.state_mut().cmdline("line");
    h.run_steps(2);
    let first = displayed_screen(h.state(), Vec3::new(0.0, 0.0, 0.0));
    click(&mut h, first);
    let base3 = h.state().session.current_prompt().and_then(|p| p.base3).expect("LINE continuation base");
    eprintln!("MSPACE orbit camera: clicking the displayed model origin resolved base3 = {base3:?}");
    assert!(
        (base3 - Vec3::new(0.0, 0.0, 0.0)).len() > 1.0,
        "cursor resolution must disagree with the displayed content under a non-plan stored camera (clicked the displayed origin, resolved {base3:?})"
    );
    // (c) Hovering the displayed model (4,0,0) resolves a different model point.
    let target = displayed_screen(h.state(), Vec3::new(4.0, 0.0, 0.0));
    move_to(&mut h, target);
    h.run_steps(2);
    let app = h.state();
    let cursor3 = app.canvas.cursor3;
    let track = app.canvas.track.as_ref().map(|tr| tr.paths.len());
    eprintln!("MSPACE orbit camera: hovering the displayed model (4,0,0) resolved cursor3 = {cursor3:?}, track paths = {track:?}");
    if let Some(c3) = cursor3 {
        assert!(
            (c3 - Vec3::new(4.0, 0.0, 0.0)).len() > 1.0,
            "the resolved cursor must disagree with the displayed drag target (hovered displayed (4,0,0), resolved {c3:?})"
        );
    }
}
