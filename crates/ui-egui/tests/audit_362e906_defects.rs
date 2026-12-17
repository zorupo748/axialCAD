use cadcraft_doc::EntityKind;
use cadcraft_engine::Session;
use cadcraft_geom::{UcsFrame, Vec3};
use cadcraft_ui_egui::{CadApp, Services};
use egui::{Context, Pos2, Rect, vec2};

struct Harness {
    app: CadApp,
    ctx: Context,
    time: f64,
}

impl Harness {
    fn new_iso() -> Self {
        let mut app = CadApp::new(Session::new(), Services::default());
        let mut cam = cadcraft_geom::OrbitCamera::plan(Vec3::ZERO, 20.0);
        cam.azimuth = 0.785_398_163_397_448_3;
        cam.elevation = 0.615_479_708_670_387_4;
        app.session.set_camera(cam);
        app.session.settings.osmode = 0;
        app.session.settings.orthomode = false;
        app.session.settings.zlock = false;
        let mut h = Self { app, ctx: Context::default(), time: 0.0 };
        h.frame(Vec::new());
        h
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.05;
        self.app.logic(&self.ctx);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))),
            events,
            time: Some(self.time),
            ..Default::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| self.app.ui(ui));
        out.textures_delta.clear();
    }

    fn move_to(&mut self, pos: Pos2) {
        self.frame(vec![egui::Event::PointerMoved(pos)]);
    }

    fn click(&mut self, pos: Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.frame(vec![button(true), button(false)]);
        self.frame(Vec::new());
    }

    fn project(&self, world: Vec3) -> Pos2 {
        let cam = self.app.session.camera();
        let p = cam.project_point(world);
        // Approximate canvas center and scale for 1600x1000 window
        let center = Pos2::new(800.0, 500.0);
        let scale = 800.0 / cam.height as f32;
        Pos2::new(center.x + p.x as f32 * scale, center.y - p.y as f32 * scale)
    }
}

#[test]
fn defect_negative_z_from_z0_is_blocked_in_iso_view() {
    let mut h = Harness::new_iso();
    h.app.start("line");

    let start = h.project(Vec3::ZERO);
    h.move_to(start);
    h.click(start);

    // Move along visible -Z axis from (0,0,0) to (0,0,-5)
    let target_screen = h.project(Vec3::new(0.0, 0.0, -5.0));
    h.move_to(target_screen);
    h.click(target_screen);

    let lines: Vec<_> = h
        .app
        .session
        .doc()
        .unwrap()
        .model
        .iter()
        .filter_map(|e| match &e.kind {
            EntityKind::Line(l) => Some(l.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].b.z < -1.0,
        "Expected -Z tracking from Z=0, got {:?}",
        lines[0].b
    );
}

#[test]
fn defect_soft_axis_track_ignores_rotated_ucs_axes() {
    let mut h = Harness::new_iso();
    let c = std::f64::consts::FRAC_1_SQRT_2;
    let ucs = UcsFrame {
        origin: Vec3::ZERO,
        x_axis: Vec3::new(c, c, 0.0),
        y_axis: Vec3::new(-c, c, 0.0),
        z_axis: Vec3::Z,
    };
    h.app.session.set_ucs(ucs).unwrap();
    h.app.start("line");

    let start_world = Vec3::new(0.0, 0.0, 4.0);
    let start_screen = h.project(start_world);
    h.move_to(start_screen);
    h.click(start_screen);

    // Move slightly off-axis near UCS +X (at +5 along ucs.x_axis, +0.05 along ucs.y_axis)
    let near_ucs_x = start_world + ucs.x_axis * 5.0 + ucs.y_axis * 0.05;
    let target_screen = h.project(near_ucs_x);
    h.move_to(target_screen);
    h.click(target_screen);

    let lines: Vec<_> = h
        .app
        .session
        .doc()
        .unwrap()
        .model
        .iter()
        .filter_map(|e| match &e.kind {
            EntityKind::Line(l) => Some(l.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 1);
    let delta = lines[0].b - lines[0].a;
    let ucs_y_component = delta.dot(ucs.y_axis).abs();
    assert!(
        ucs_y_component < 1e-3,
        "Expected snap to rotated UCS X axis, got delta={delta:?} (ucs_y={ucs_y_component})"
    );
}
