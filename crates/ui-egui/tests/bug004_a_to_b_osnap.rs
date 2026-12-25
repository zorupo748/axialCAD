use cadcraft_doc::{Circle, Common, Drawing, EntityKind, Line, Point, Space};
use cadcraft_engine::Session;
use cadcraft_geom::{OrbitCamera, Vec3};
use cadcraft_ui_egui::{CadApp, Services};
use egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect};

fn build_app() -> (CadApp, Context) {
    let mut doc = Drawing::new_metric();
    doc.add(&Space::Model, Common::default(), EntityKind::Point(Point { p: Vec3::new(-150.0, 0.0, 0.0), angle: 0.0 })).unwrap();
    doc.add(
        &Space::Model,
        Common { extrusion: Vec3::new(0.0, 0.0, 1.0), ..Default::default() },
        EntityKind::Circle(Circle { center: Vec3::new(100.0, 100.0, 156.06601717798213), radius: 106.06601717798213 }),
    )
    .unwrap();
    doc.add(
        &Space::Model,
        Common { extrusion: Vec3::new(-1.0, 0.0, 0.0), ..Default::default() },
        EntityKind::Circle(Circle { center: Vec3::new(175.0, 100.0, 50.0), radius: 129.9038105676658 }),
    )
    .unwrap();

    let mut session = Session::new();
    session.open_drawing(doc, "Bug004AtoB", None);
    let mut cam = OrbitCamera::plan(Vec3::new(50.0, 100.0, 80.0), 600.0);
    cam.azimuth = 0.6;
    cam.elevation = 0.55;
    session.set_camera(cam);
    session.settings.osmode = 1071;
    session.settings.orthomode = false;
    session.settings.polarmode = true;
    session.settings.otrack = true;
    session.settings.axistrack = true;
    session.settings.dynmode = true;
    session.settings.zlock = false;

    let mut app = CadApp::new(session, Services::default());
    let ctx = Context::default();
    let mut out =
        ctx.run_ui(RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 800.0))), ..Default::default() }, |ui| {
            app.ui(ui);
        });
    out.textures_delta.clear();
    (app, ctx)
}

fn step_events(app: &mut CadApp, ctx: &Context, events: Vec<Event>) {
    let mut out =
        ctx.run_ui(RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 800.0))), events, ..Default::default() }, |ui| {
            app.ui(ui);
        });
    out.textures_delta.clear();
}

#[test]
fn line_from_a_z0_to_circle_intersection_b_without_bc_line() {
    let (mut app, ctx) = build_app();
    let b_world = Vec3::new(175.0, 25.0, 156.06601717798213);
    let b_screen = app.canvas.xf.unwrap().to_screen3(b_world);

    app.cmdline("line");
    app.cmdline("-150,0,0");

    step_events(&mut app, &ctx, vec![Event::PointerMoved(b_screen)]);
    step_events(
        &mut app,
        &ctx,
        vec![
            Event::PointerMoved(b_screen),
            Event::PointerButton { pos: b_screen, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
            Event::PointerButton { pos: b_screen, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        ],
    );
    step_events(&mut app, &ctx, vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);

    let doc = app.session.doc().unwrap();
    let lines: Vec<_> = doc
        .space(&Space::Model)
        .unwrap()
        .iter()
        .filter_map(|e| match &e.kind {
            EntityKind::Line(l) => Some(l.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 1, "expected 1 line");
    let line = &lines[0];
    assert!(line.a.dist(Vec3::new(-150.0, 0.0, 0.0)) < 1e-6, "start A mismatch: {:?}", line.a);
    assert!(line.b.dist(b_world) < 1e-6, "end B mismatch: expected {b_world:?}, got {:?}", line.b);
}

#[test]
fn line_from_a_node_to_circle_intersection_c_with_bc_line_present() {
    let (mut app, ctx) = build_app();
    let a_world = Vec3::new(-150.0, 0.0, 0.0);
    let b_world = Vec3::new(175.0, 25.0, 156.06601717798213);
    let c_world = Vec3::new(175.0, 175.0, 156.06601717798213);
    app.session.doc_mut().unwrap().add(&Space::Model, Common::default(), EntityKind::Line(Line { a: b_world, b: c_world })).unwrap();

    let a_screen = app.canvas.xf.unwrap().to_screen3(a_world);
    let c_screen = app.canvas.xf.unwrap().to_screen3(c_world);

    app.cmdline("line");
    // Click A via OSNAP NODE
    step_events(
        &mut app,
        &ctx,
        vec![
            Event::PointerMoved(a_screen),
            Event::PointerButton { pos: a_screen, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
            Event::PointerButton { pos: a_screen, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        ],
    );
    // Click C via OSNAP INTERSECTION / ENDPOINT
    step_events(
        &mut app,
        &ctx,
        vec![
            Event::PointerMoved(c_screen),
            Event::PointerButton { pos: c_screen, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
            Event::PointerButton { pos: c_screen, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        ],
    );
    step_events(&mut app, &ctx, vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);

    let doc = app.session.doc().unwrap();
    let lines: Vec<_> = doc
        .space(&Space::Model)
        .unwrap()
        .iter()
        .filter_map(|e| match &e.kind {
            EntityKind::Line(l) => Some(l.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 2, "expected existing B-C line plus new A-C line");
    let new_line = &lines[1];
    assert!(new_line.a.dist(a_world) < 1e-6, "start A (NODE) mismatch: {:?}", new_line.a);
    assert!(new_line.b.dist(c_world) < 1e-6, "end C mismatch: expected {c_world:?}, got {:?}", new_line.b);
}

#[test]
fn all_eight_combinations_acquire_int_and_preserve_xyz_across_zooms_and_cursor_offsets() {
    let b_world = Vec3::new(175.0, 25.0, 156.06601717798213);
    let c_world = Vec3::new(175.0, 175.0, 156.06601717798213);
    let a_world = Vec3::new(-150.0, 0.0, 0.0);

    for use_node in [false, true] {
        for with_bc in [false, true] {
            for (target_name, target_world) in [("B", b_world), ("C", c_world)] {
                for (zoom_height, px_offset) in [(600.0, egui::vec2(0.0, 0.0)), (250.0, egui::vec2(3.0, -2.0))] {
                    let (mut app, ctx) = build_app();
                    let mut cam = app.session.camera().clone();
                    cam.height = zoom_height;
                    app.session.set_camera(cam);
                    step_events(&mut app, &ctx, vec![]);

                    if with_bc {
                        app.session
                            .doc_mut()
                            .unwrap()
                            .add(&Space::Model, Common::default(), EntityKind::Line(Line { a: b_world, b: c_world }))
                            .unwrap();
                    }

                    let a_screen = app.canvas.xf.unwrap().to_screen3(a_world);
                    let target_screen = app.canvas.xf.unwrap().to_screen3(target_world) + px_offset;

                    app.cmdline("line");
                    if use_node {
                        step_events(
                            &mut app,
                            &ctx,
                            vec![
                                Event::PointerMoved(a_screen),
                                Event::PointerButton { pos: a_screen, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
                                Event::PointerButton { pos: a_screen, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
                            ],
                        );
                    } else {
                        app.cmdline("-150,0,0");
                    }

                    step_events(&mut app, &ctx, vec![Event::PointerMoved(target_screen)]);
                    step_events(
                        &mut app,
                        &ctx,
                        vec![
                            Event::PointerMoved(target_screen),
                            Event::PointerButton { pos: target_screen, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
                            Event::PointerButton { pos: target_screen, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
                        ],
                    );
                    step_events(
                        &mut app,
                        &ctx,
                        vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }],
                    );

                    let doc = app.session.doc().unwrap();
                    let lines: Vec<_> = doc
                        .space(&Space::Model)
                        .unwrap()
                        .iter()
                        .filter_map(|e| match &e.kind {
                            EntityKind::Line(l) => Some(l.clone()),
                            _ => None,
                        })
                        .collect();
                    let created = lines.last().expect("created line");
                    assert!(
                        created.a.dist(a_world) < 1e-6 && created.b.dist(target_world) < 1e-6,
                        "failed combo use_node={use_node} with_bc={with_bc} target={target_name} zoom={zoom_height}: {created:?}"
                    );
                }
            }
        }
    }
}
