//! BUG-005 spatial tracking oracles, UI level, driven with real mouse events.
//!
//! BUG-005: during a grip edit (STRETCH/MOVE) whose base grip sits at a non-zero elevation,
//! the polar / axis tracking guides are drawn on the ground plane (Z=0) instead of passing
//! through the point being manipulated, and under a custom (vertical / inclined / displaced)
//! UCS the tracked point itself resolves off the plane through the base.
//!
//! Root cause (see the audit report): `draw_tracking` (crates/ui-egui/src/canvas.rs:2706)
//! maps every path point through `Xf::to_screen`, which projects at Z=0
//! (crates/geom/src/camera.rs:184 `project_point2`); the tracking data model itself is 2D
//! (`PathShape`/`Track.point`/`CursorQuery.base` are `Vec2`, crates/engine/src/snap/tracking.rs),
//! and under a non-world UCS the resolved 2D point is rebuilt with
//! `ucs.to_world(Vec3::new(eff.x, eff.y, a3_local.z))` (canvas.rs:3430), which reinterprets
//! world-XY coordinates as UCS-local ones.
//!
//! Tests marked `[ignore = "BUG-005 oracle: …"]` codify the CORRECT expected behaviour and
//! fail against the current code on purpose; un-ignore them once the fix lands. The rest are
//! guards that pass now and must keep passing.
//!
//! Run: `cargo test -p cadcraft-ui-egui --test bug005_spatial_tracking_oracles`
//! Or the oracles only: `cargo test -p cadcraft-ui-egui --test bug005_spatial_tracking_oracles -- --ignored`

use cadcraft_doc::{Drawing, EntityKind, Line};
use cadcraft_engine::Session;
use cadcraft_engine::geom::{OrbitCamera, Vec2, Vec3};
use cadcraft_engine::snap::mode;
use cadcraft_engine::snap::tracking::PathKind;
use cadcraft_ui_egui::{CadApp, Services};
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use serde_json::{Value, json};

const WIN: Vec2 = Vec2::new(1600.0, 1000.0);

fn frame(app: &mut CadApp, ctx: &egui::Context, events: Vec<Event>, time: f64) -> egui::FullOutput {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(WIN.x as f32, WIN.y as f32))),
        time: Some(time),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    output.textures_delta.clear();
    output
}

fn click_events(at: Pos2) -> Vec<Event> {
    vec![
        Event::PointerMoved(at),
        Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ]
}

/// The small dotted circles `draw_tracking` paints for a tracking guide (snap colour, radius 1).
fn guide_dots(output: &egui::FullOutput) -> Vec<Pos2> {
    let snap = cadcraft_ui_egui::theme::Tokens::get().snap;
    output
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Circle(c) if c.fill == snap && c.radius <= 1.5 => Some(c.center),
            _ => None,
        })
        .collect()
}

fn min_dist(dots: &[Pos2], at: Pos2) -> f32 {
    dots.iter().map(|d| d.distance(at)).fold(f32::INFINITY, f32::min)
}

/// A grip edit in progress on an elevated line, driven by real mouse events.
struct Rig {
    app: CadApp,
    ctx: egui::Context,
    t: f64,
    base: Vec3,
    handle: cadcraft_doc::Handle,
}

impl Rig {
    /// Line from (0,0,z) to (10,0,z), selected, oblique camera, grip at (0,0,z) clicked hot.
    fn new(z: f64, ucs: Option<Value>, camera: OrbitCamera) -> Self {
        let mut s = Session::new();
        let _ = s.open_drawing(Drawing::new_metric(), "bug005_oracles", None);
        if let Some(u) = ucs {
            s.execute("ucs.3point", &u).unwrap();
        }
        let base = Vec3::new(0.0, 0.0, z);
        let handle = s.add_entity(EntityKind::Line(Line { a: base, b: Vec3::new(10.0, 0.0, z) })).unwrap();
        s.set_selection(vec![handle]);
        s.set_camera(camera);
        s.settings.osmode = 0;
        s.settings.orthomode = false;
        s.settings.polarmode = true;
        s.settings.otrack = false;
        s.settings.axistrack = false;
        s.settings.zlock = false;
        s.settings.snapmode = false;
        s.settings.dynmode = false;
        let mut app = CadApp::new(s, Services::default());
        app.canvas.zoom_pending = false;
        let ctx = egui::Context::default();
        let mut rig = Rig { app, ctx, t: 1.0, base, handle };
        rig.settle(3);
        let grip = rig.xf().to_screen3(base);
        rig.events(click_events(grip));
        rig.settle(1);
        let prompt = rig.app.session.current_prompt().unwrap();
        assert!(prompt.message.contains("STRETCH"), "grip click must start STRETCH: {}", prompt.message);
        assert_eq!(prompt.base3, Some(base), "the prompt must publish the real 3D base");
        rig
    }

    fn oblique(z: f64) -> Self {
        Self::new(z, None, OrbitCamera { target: Vec3::new(5.0, 0.0, z - 5.0), azimuth: -0.6, elevation: 0.6, height: 60.0 })
    }

    fn settle(&mut self, n: usize) {
        for _ in 0..n {
            self.t += 0.05;
            frame(&mut self.app, &self.ctx, Vec::new(), self.t);
        }
    }

    fn events(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.t += 0.05;
        frame(&mut self.app, &self.ctx, events, self.t)
    }

    fn xf(&self) -> cadcraft_ui_egui::canvas::Xf {
        self.app.canvas.xf.expect("canvas xf after a frame")
    }

    /// Hover near the screen position of `world` (3 px off, inside the 6 px tracking tolerance).
    fn hover_near(&mut self, world: Vec3) -> egui::FullOutput {
        let pointer = self.xf().to_screen3(world) + vec2(0.0, 3.0);
        self.events(vec![Event::PointerMoved(pointer)]);
        self.events(vec![Event::PointerMoved(pointer)])
    }

    fn click_at(&mut self, world: Vec3) {
        let pointer = self.xf().to_screen3(world) + vec2(0.0, 3.0);
        self.events(click_events(pointer));
        self.settle(1);
    }

    fn cycle_mode(&mut self) {
        self.app.session.input(cadcraft_engine::Input::Enter).unwrap();
        self.settle(1);
    }

    fn stored_line(&self) -> Line {
        let EntityKind::Line(l) = &self.app.session.doc().unwrap().entity(self.handle).unwrap().kind else { panic!("expected a line") };
        l.clone()
    }
}

fn vertical_ucs() -> Value {
    // UCS XY plane = world XZ plane (y = 0), normal -Y.
    json!({ "origin": [0.0, 0.0, 0.0], "x_axis": [10.0, 0.0, 0.0], "y_pt": [0.0, 0.0, 10.0] })
}

fn inclined_ucs() -> Value {
    // Origin (0,0,10), X = world +X, Y tilted 45° towards +Z.
    json!({ "origin": [0.0, 0.0, 10.0], "x_axis": [10.0, 0.0, 10.0], "y_pt": [0.0, 10.0, 20.0] })
}

fn displaced_ucs() -> Value {
    // World-aligned axes, origin displaced to (3,-2,7).
    json!({ "origin": [3.0, -2.0, 7.0], "x_axis": [13.0, -2.0, 7.0], "y_pt": [3.0, 8.0, 7.0] })
}

/// CONTROL: at zero elevation the guide correctly passes through the base (the bug is
/// elevation-dependent). Guards the harness itself.
#[test]
fn polar_guide_at_zero_elevation_passes_through_the_base() {
    let mut rig = Rig::oblique(0.0);
    let out = rig.hover_near(rig.base + Vec3::X * 5.0);
    let track = rig.app.canvas.track.as_ref().expect("polar tracking must engage");
    assert_eq!(track.paths[0].kind, PathKind::Polar);
    let dots = guide_dots(&out);
    assert!(!dots.is_empty(), "a polar guide must be painted");
    let xf = rig.xf();
    assert!(min_dist(&dots, xf.to_screen3(rig.base)) < 4.0, "guide must pass through the base");
}

/// CONTROL: in a plan (Top) view the Z=0 projection coincides with the elevated base, so the
/// guide looks right; the bug only shows in oblique views.
#[test]
fn polar_guide_in_plan_view_passes_through_the_elevated_base() {
    let mut rig = Rig::new(30.0, None, OrbitCamera::plan(Vec3::new(5.0, 0.0, 0.0), 60.0));
    let out = rig.hover_near(rig.base + Vec3::X * 5.0);
    assert!(rig.app.canvas.track.is_some(), "polar tracking must engage in plan view");
    let dots = guide_dots(&out);
    let xf = rig.xf();
    assert!(min_dist(&dots, xf.to_screen3(rig.base)) < 4.0, "in plan view the guide must pass through the base");
}

/// RENDER ORACLE (fails against the current code): during a grip STRETCH/MOVE with the base at
/// a non-zero elevation, in an oblique view, the painted polar guide must pass through the real
/// 3D base point and through the resolved cursor — not through its Z=0 projection.
/// Currently the dots are painted ~330 px away, on the ground plane.
#[test]
// BUG-005 oracle (was ignored before the fix; verified green after it): polar guide is painted at Z=0 (draw_tracking uses Xf::to_screen / project_point2); un-ignore after the fix
fn polar_guide_passes_through_the_elevated_base() {
    for z in [30.0, -15.0] {
        for dir in [Vec3::X, Vec3::Y] {
            for move_mode in [false, true] {
                let mut rig = Rig::oblique(z);
                if move_mode {
                    rig.cycle_mode();
                    assert!(rig.app.session.current_prompt().unwrap().message.contains("MOVE"));
                }
                let out = rig.hover_near(rig.base + dir * 5.0);
                let track = rig.app.canvas.track.as_ref().expect("polar tracking must engage");
                assert_eq!(track.paths[0].kind, PathKind::Polar, "z={z} dir={dir:?} move={move_mode}");
                let cursor3 = rig.app.canvas.cursor3.expect("a resolved 3D cursor");
                let dots = guide_dots(&out);
                assert!(!dots.is_empty(), "z={z}: a polar guide must be painted");
                let xf = rig.xf();
                let d_base = min_dist(&dots, xf.to_screen3(rig.base));
                let d_cursor = min_dist(&dots, xf.to_screen3(cursor3));
                assert!(d_base < 4.0, "z={z} dir={dir:?} move={move_mode}: guide must pass through the elevated base (min dist {d_base:.1}px)");
                assert!(d_cursor < 4.0, "z={z} dir={dir:?} move={move_mode}: guide must reach the manipulated point (min dist {d_cursor:.1}px)");
            }
        }
    }
}

/// GEOMETRY GUARD (passes now): with the world UCS, polar tracking during a grip STRETCH keeps
/// the base elevation in the resolved cursor and in the stored geometry, at any elevation.
#[test]
fn polar_track_keeps_the_base_elevation_in_world_ucs() {
    for z in [0.0, 30.0, -15.0] {
        let mut rig = Rig::oblique(z);
        let expected = rig.base + Vec3::X * 5.0;
        rig.hover_near(expected);
        assert!(rig.app.canvas.track.is_some(), "z={z}: polar tracking must engage");
        let cursor3 = rig.app.canvas.cursor3.expect("z={z}: resolved cursor");
        assert!((cursor3.z - z).abs() < 1e-6, "z={z}: cursor must keep the elevation: {cursor3:?}");
        assert!(cursor3.dist(expected) < 1.0, "z={z}: cursor must slide on the +X ray: {cursor3:?}");
        rig.click_at(expected);
        let l = rig.stored_line();
        assert!((l.a.z - z).abs() < 1e-6, "z={z}: stored endpoint must keep the elevation: {:?}", l.a);
        assert!(l.a.dist(expected) < 1.0, "z={z}: stored endpoint must lie on the ray: {:?}", l.a);
        assert!(l.b.near(Vec3::new(10.0, 0.0, z), 1e-9), "z={z}: the other endpoint must not move: {:?}", l.b);
    }
}

/// GEOMETRY ORACLE (fails against the current code): under a vertical UCS, the polar-tracked
/// point must resolve on the UCS plane through the real 3D base, on the spatial UCS axis ray.
/// Currently it collapses to Z=0 (the world-XY projection of a vertical plane is degenerate and
/// the 2D result is rebuilt as if it were UCS-local).
#[test]
// BUG-005 oracle (was ignored before the fix; verified green after it): under a vertical UCS the tracked point resolves to Z=0 instead of the plane through the base (canvas.rs:3108/3430); un-ignore after the fix
fn polar_track_resolves_on_the_plane_through_the_base_under_a_vertical_ucs() {
    let mut rig =
        Rig::new(30.0, Some(vertical_ucs()), OrbitCamera { target: Vec3::new(5.0, 0.0, 20.0), azimuth: -0.6, elevation: 0.6, height: 60.0 });
    let ucs = rig.app.session.ucs();
    let expected = rig.base + ucs.x_axis * 5.0; // (5,0,30): UCS +X is world +X
    rig.hover_near(expected);
    assert!(rig.app.canvas.track.is_some(), "polar tracking must engage");
    let cursor3 = rig.app.canvas.cursor3.expect("resolved cursor");
    let local = ucs.to_local(cursor3);
    let local_base = ucs.to_local(rig.base);
    assert!((local.z - local_base.z).abs() < 1e-6, "cursor must stay in the UCS plane through the base: {cursor3:?}");
    assert!(local.xy().dist(local_base.xy() + Vec2::new(5.0, 0.0)) < 1.0, "cursor must lie on the UCS +X ray from the base: local {local:?}");
    assert!(cursor3.dist(expected) < 1.0, "cursor must resolve near {expected:?}: {cursor3:?}");
    rig.click_at(expected);
    let l = rig.stored_line();
    assert!(l.a.dist(expected) < 1.0, "stored endpoint must land on the ray: {:?}", l.a);
}

/// GEOMETRY ORACLE (fails against the current code): same contract under an inclined UCS.
/// Currently the world-XY tracked point is reinterpreted as UCS-local, landing off the ray.
#[test]
// BUG-005 oracle (was ignored before the fix; verified green after it): under an inclined UCS the tracked point is rebuilt with world-XY read as UCS-local (canvas.rs:3430); un-ignore after the fix
fn polar_track_resolves_on_the_plane_through_the_base_under_an_inclined_ucs() {
    let mut rig =
        Rig::new(30.0, Some(inclined_ucs()), OrbitCamera { target: Vec3::new(5.0, 3.0, 22.0), azimuth: -0.6, elevation: 0.6, height: 60.0 });
    let ucs = rig.app.session.ucs();
    let expected = rig.base + ucs.x_axis * 5.0; // (5,0,30)
    rig.hover_near(expected);
    assert!(rig.app.canvas.track.is_some(), "polar tracking must engage");
    let cursor3 = rig.app.canvas.cursor3.expect("resolved cursor");
    let local = ucs.to_local(cursor3);
    let local_base = ucs.to_local(rig.base);
    assert!((local.z - local_base.z).abs() < 1e-6, "cursor must stay in the UCS plane through the base: {cursor3:?}");
    assert!(local.xy().dist(local_base.xy() + Vec2::new(5.0, 0.0)) < 1.0, "cursor must lie on the UCS +X ray from the base: local {local:?}");
    assert!(cursor3.dist(expected) < 1.0, "cursor must resolve near {expected:?}: {cursor3:?}");
    rig.click_at(expected);
    let l = rig.stored_line();
    assert!(l.a.dist(expected) < 1.0, "stored endpoint must land on the ray: {:?}", l.a);
}

/// GEOMETRY ORACLE (fails against the current code): same contract under a displaced
/// (world-aligned) UCS; currently the result is offset by the UCS origin's XY.
#[test]
// BUG-005 oracle (was ignored before the fix; verified green after it): under a displaced UCS the tracked point is offset by the UCS origin (canvas.rs:3430); un-ignore after the fix
fn polar_track_resolves_on_the_plane_through_the_base_under_a_displaced_ucs() {
    let mut rig =
        Rig::new(30.0, Some(displaced_ucs()), OrbitCamera { target: Vec3::new(5.0, 0.0, 25.0), azimuth: -0.6, elevation: 0.6, height: 60.0 });
    let ucs = rig.app.session.ucs();
    let expected = rig.base + ucs.x_axis * 5.0; // (5,0,30)
    rig.hover_near(expected);
    assert!(rig.app.canvas.track.is_some(), "polar tracking must engage");
    let cursor3 = rig.app.canvas.cursor3.expect("resolved cursor");
    assert!(cursor3.dist(expected) < 1.0, "cursor must resolve near {expected:?}: {cursor3:?}");
    rig.click_at(expected);
    let l = rig.stored_line();
    assert!(l.a.dist(expected) < 1.0, "stored endpoint must land on the ray: {:?}", l.a);
}

/// GUARD (passes now): the ORTHO 3D axis guide already passes through the elevated base —
/// it is painted with `to_screen3` (canvas.rs:4842) and resolved with `closest_axis_3d`.
/// The polar fix must not regress it.
#[test]
fn ortho_axis_guide_passes_through_the_elevated_base() {
    let mut rig = Rig::oblique(30.0);
    rig.app.session.settings.orthomode = true;
    rig.app.session.settings.polarmode = false;
    let expected = rig.base + Vec3::X * 5.0;
    let out = rig.hover_near(expected);
    assert_eq!(rig.app.canvas.active_axis_3d, Some(cadcraft_engine::geom::Axis3D::X));
    let cursor3 = rig.app.canvas.cursor3.expect("resolved cursor");
    assert!(cursor3.dist(expected) < 1.0, "ortho cursor must slide on the +X axis: {cursor3:?}");
    assert!((cursor3.z - 30.0).abs() < 1e-6, "ortho cursor must keep the elevation: {cursor3:?}");
    // The painted axis guide (X = red) runs from the base's screen position to the cursor's.
    let red = egui::Color32::from_rgb(220, 60, 60);
    let xf = rig.xf();
    let painted = out.shapes.iter().any(|c| match &c.shape {
        egui::Shape::LineSegment { points, stroke } => {
            stroke.color == red && points[0].distance(xf.to_screen3(rig.base)) < 2.0 && points[1].distance(xf.to_screen3(cursor3)) < 2.0
        }
        _ => false,
    });
    assert!(painted, "the X axis guide must be painted from the elevated base to the cursor");
}

/// GUARD: the Z axis is trackable from an elevated base (ORTHO 3D), keeping the base's XY.
#[test]
fn ortho_z_axis_tracks_from_the_elevated_base() {
    let mut rig = Rig::oblique(30.0);
    rig.app.session.settings.orthomode = true;
    rig.app.session.settings.polarmode = false;
    let expected = rig.base + Vec3::Z * 5.0;
    rig.hover_near(expected);
    assert_eq!(rig.app.canvas.active_axis_3d, Some(cadcraft_engine::geom::Axis3D::Z));
    let cursor3 = rig.app.canvas.cursor3.expect("resolved cursor");
    assert!(cursor3.dist(expected) < 1.0, "Z-axis cursor must slide on the vertical: {cursor3:?}");
}

/// AXISTRACK ORACLE (fails against the current code): soft axis tracking (AXISTRACK) currently
/// only runs for the LINE command (canvas.rs:3499 requires `line_prompt`); during a grip edit it
/// never engages, so no axis guide through the 3D base is offered. Expected: like ORTHO, it
/// constrains the grip edit along the UCS axes through the real base.
#[test]
// BUG-005 oracle (was ignored before the fix; verified green after it): AXISTRACK does not engage during grip edits (canvas.rs:3499 line_prompt gate); un-ignore after the fix
fn axistrack_should_constrain_grip_edits_along_the_ucs_axes() {
    let mut rig = Rig::oblique(30.0);
    rig.app.session.settings.polarmode = false;
    rig.app.session.settings.axistrack = true;
    let expected = rig.base + Vec3::X * 5.0;
    rig.hover_near(expected);
    assert_eq!(rig.app.canvas.active_axis_3d, Some(cadcraft_engine::geom::Axis3D::X), "AXISTRACK must engage during a grip edit");
    let cursor3 = rig.app.canvas.cursor3.expect("resolved cursor");
    assert!(cursor3.dist(expected) < 1.0, "axis-tracked cursor must slide on the +X axis: {cursor3:?}");
}

/// GUARD (passes now): an OTRACK reference acquired in 3D (with its real elevation) resolves
/// the cursor on the spatial alignment line through that point (canvas.rs priority 2c).
#[test]
fn otrack_alignment_resolves_on_the_spatial_line_through_the_acquired_point() {
    let mut rig = Rig::oblique(30.0);
    let p = Vec3::new(20.0, 10.0, 20.0);
    rig.app.session.add_entity(EntityKind::Line(Line { a: p, b: p + Vec3::Y * 5.0 })).unwrap();
    rig.app.session.settings.osmode = mode::END;
    rig.app.session.settings.otrack = true;
    rig.app.session.settings.polarmode = false;
    // Dwell on P to acquire it (DWELL = 0.4 s).
    let p_screen = rig.xf().to_screen3(p);
    rig.events(vec![Event::PointerMoved(p_screen)]);
    rig.t += 0.50;
    frame(&mut rig.app, &rig.ctx, vec![Event::PointerMoved(p_screen)], rig.t);
    assert!(
        rig.app.session.tracking.acquired.iter().any(|a| a.at3().is_some_and(|q| q.near(p, 1e-6))),
        "P must be acquired with its 3D position: {:?}",
        rig.app.session.tracking.acquired
    );
    // Slide along the horizontal alignment line through P at its own elevation.
    let expected = Vec3::new(25.0, 10.0, 20.0);
    rig.hover_near(expected);
    let cursor3 = rig.app.canvas.cursor3.expect("resolved cursor");
    assert!((cursor3.z - 20.0).abs() < 1e-6, "cursor must keep the acquired elevation: {cursor3:?}");
    assert!((cursor3.y - 10.0).abs() < 1e-6, "cursor must stay on the horizontal through P: {cursor3:?}");
    assert!(cursor3.dist(expected) < 1.0, "cursor must slide on the alignment line: {cursor3:?}");
}

/// RENDER ORACLE (fails against the current code): when an OTRACK alignment guide is shown
/// during an elevated grip edit, it must be painted through the acquired point's real 3D
/// position. Currently no guide through P is painted (the 2D tracker's guides go to Z=0 and
/// the 3D resolution paints none).
#[test]
// BUG-005 oracle (was ignored before the fix; verified green after it): no OTRACK alignment guide is painted through the acquired 3D point during a grip edit; un-ignore after the fix
fn otrack_alignment_guide_passes_through_the_acquired_3d_point() {
    let mut rig = Rig::oblique(30.0);
    let p = Vec3::new(20.0, 10.0, 20.0);
    rig.app.session.add_entity(EntityKind::Line(Line { a: p, b: p + Vec3::Y * 5.0 })).unwrap();
    rig.app.session.settings.osmode = mode::END;
    rig.app.session.settings.otrack = true;
    rig.app.session.settings.polarmode = false;
    let p_screen = rig.xf().to_screen3(p);
    rig.events(vec![Event::PointerMoved(p_screen)]);
    rig.t += 0.50;
    frame(&mut rig.app, &rig.ctx, vec![Event::PointerMoved(p_screen)], rig.t);
    assert!(rig.app.session.tracking.acquired.iter().any(|a| a.at3().is_some_and(|q| q.near(p, 1e-6))));
    let out = rig.hover_near(Vec3::new(25.0, 10.0, 20.0));
    let dots = guide_dots(&out);
    let xf = rig.xf();
    let d = min_dist(&dots, xf.to_screen3(p));
    assert!(d < 4.0, "an alignment guide must be painted through the acquired 3D point (min dist {d:.1}px)");
}
