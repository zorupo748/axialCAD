//! The navigation overlays on the drawing area: the camera-oriented ViewCube, compass ring,
//! Home button, WCS menu and UCS icon.
//!
//! Overlay pointer regions are reserved from canvas picking so a ViewCube click never also picks
//! or starts a selection window in the drawing. View changes go through commands.
//!
use std::collections::BTreeSet;
use std::sync::Arc;

use cadcraft_doc::{Drawing, EntityStore, Handle};
use cadcraft_geom::{OrbitCamera, Vec3};
use egui::{Color32, CursorIcon, Pos2, Rect, Sense, Stroke, pos2, vec2};
use serde_json::json;

use crate::CadApp;
use crate::theme::Tokens;
use crate::viewcube_model::ViewCubeWireframe;

/// The ViewCube's parts and controls positioned over the canvas.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub center: Pos2,
    /// Radius of the compass ring's centre line.
    pub ring: f32,
    pub home: Rect,
    /// The "WCS" coordinate-system menu under the cube.
    pub pill: Rect,
    /// Everything that belongs to the cube (the area kept away from the canvas).
    pub bounds: Rect,
    cube_radius: f32,
}

impl Layout {
    pub fn new(canvas: Rect) -> Self {
        let center = pos2(canvas.right() - 92.0, canvas.top() + 82.0);
        let ring = 58.0;
        Layout {
            center,
            ring,
            home: Rect::from_center_size(center + vec2(-ring + 2.0, -ring + 2.0), vec2(20.0, 20.0)),
            pill: Rect::from_center_size(center + vec2(0.0, ring + 26.0), vec2(56.0, 16.0)),
            bounds: Rect::from_center_size(center, vec2(2.0 * (ring + 10.0), 2.0 * (ring + 10.0))),
            cube_radius: 24.0,
        }
    }

    fn part_at(&self, point: Pos2, geometry: &CubeGeometry) -> Option<Part> {
        if self.home.contains(point) {
            return Some(Part::Home);
        }
        if let Some(part) = geometry.part_at(point) {
            return Some(part);
        }
        let distance = point.distance(self.center);
        if (self.ring - 12.0..=self.ring + 12.0).contains(&distance) {
            let offset = point - self.center;
            if offset.y < -35.0 && offset.x.abs() <= 20.0 {
                return Some(Part::CompassN);
            }
            if offset.y > 35.0 && offset.x.abs() <= 20.0 {
                return Some(Part::CompassS);
            }
            if offset.x > 35.0 && offset.y.abs() <= 20.0 {
                return Some(Part::CompassE);
            }
            if offset.x < -35.0 && offset.y.abs() <= 20.0 {
                return Some(Part::CompassW);
            }
            return Some(Part::Ring);
        }
        None
    }

    pub fn blocks_canvas_pointer(canvas: Rect, point: Pos2) -> bool {
        let layout = Self::new(canvas);
        layout.bounds.contains(point) || layout.pill.contains(point)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CubeFace {
    XPositive,
    XNegative,
    YPositive,
    YNegative,
    ZPositive,
    ZNegative,
}

impl CubeFace {
    const ALL: [Self; 6] = [Self::XPositive, Self::XNegative, Self::YPositive, Self::YNegative, Self::ZPositive, Self::ZNegative];

    fn normal(self) -> Vec3 {
        match self {
            Self::XPositive => Vec3::new(1.0, 0.0, 0.0),
            Self::XNegative => Vec3::new(-1.0, 0.0, 0.0),
            Self::YPositive => Vec3::new(0.0, 1.0, 0.0),
            Self::YNegative => Vec3::new(0.0, -1.0, 0.0),
            Self::ZPositive => Vec3::new(0.0, 0.0, 1.0),
            Self::ZNegative => Vec3::new(0.0, 0.0, -1.0),
        }
    }

    fn label(self) -> String {
        match self {
            Self::XPositive => crate::tl!("Right").to_owned(),
            Self::XNegative => crate::tl!("Left").to_owned(),
            Self::YPositive => crate::tl!("Back").to_owned(),
            Self::YNegative => crate::tl!("Front").to_owned(),
            Self::ZPositive => crate::tl!("Top").to_owned(),
            Self::ZNegative => crate::tl!("Bottom").to_owned(),
        }
    }

    fn preset(self) -> &'static str {
        match self {
            Self::XPositive => "right",
            Self::XNegative => "left",
            Self::YPositive => "back",
            Self::YNegative => "front",
            Self::ZPositive => "top",
            Self::ZNegative => "bottom",
        }
    }

    fn face_abbreviation(self) -> String {
        let faces = [Self::ZPositive, Self::ZNegative, Self::YNegative, Self::YPositive, Self::XPositive, Self::XNegative];
        let mut used = Vec::new();
        for face in faces {
            let label = face.label();
            let abbreviation = label
                .char_indices()
                .map(|(i, ch)| &label[..i + ch.len_utf8()])
                .find(|candidate| !used.contains(&candidate.to_lowercase()))
                .unwrap_or(&label);
            if face == self {
                return abbreviation.to_owned();
            }
            used.push(abbreviation.to_lowercase());
        }
        String::new()
    }

    fn ring_abbreviation(self) -> String {
        let horizontal_faces = [Self::YPositive, Self::YNegative, Self::XPositive, Self::XNegative];
        let labels: Vec<String> = horizontal_faces.iter().map(|f| f.label()).collect();
        let target_idx = horizontal_faces.iter().position(|f| *f == self).unwrap_or(0);
        let target_label = &labels[target_idx];

        let initials: Vec<String> = labels.iter().map(|s| s.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()).collect();

        let target_initial = &initials[target_idx];
        let is_ambiguous = initials.iter().filter(|i| *i == target_initial).count() > 1;

        if is_ambiguous {
            let mut chars = target_label.chars();
            match (chars.next(), chars.next()) {
                (Some(c1), Some(c2)) => {
                    let mut out = c1.to_uppercase().to_string();
                    out.extend(c2.to_lowercase());
                    out
                }
                (Some(c1), None) => c1.to_uppercase().to_string(),
                _ => String::new(),
            }
        } else {
            target_initial.clone()
        }
    }

    fn vertex_signs(self) -> [[i8; 3]; 4] {
        self.vertex_indices().map(corner_signs)
    }

    fn vertex_indices(self) -> [usize; 4] {
        match self {
            Self::XPositive => [4, 6, 7, 5],
            Self::XNegative => [0, 1, 3, 2],
            Self::YPositive => [2, 3, 7, 6],
            Self::YNegative => [0, 4, 5, 1],
            Self::ZPositive => [1, 5, 7, 3],
            Self::ZNegative => [0, 2, 6, 4],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CubeEdge {
    AlongX { y: i8, z: i8 },
    AlongY { x: i8, z: i8 },
    AlongZ { x: i8, y: i8 },
}

impl CubeEdge {
    const ALL: [Self; 12] = [
        Self::AlongX { y: -1, z: -1 },
        Self::AlongX { y: 1, z: -1 },
        Self::AlongX { y: -1, z: 1 },
        Self::AlongX { y: 1, z: 1 },
        Self::AlongY { x: -1, z: -1 },
        Self::AlongY { x: 1, z: -1 },
        Self::AlongY { x: -1, z: 1 },
        Self::AlongY { x: 1, z: 1 },
        Self::AlongZ { x: -1, y: -1 },
        Self::AlongZ { x: 1, y: -1 },
        Self::AlongZ { x: -1, y: 1 },
        Self::AlongZ { x: 1, y: 1 },
    ];

    fn endpoints(self) -> [[i8; 3]; 2] {
        match self {
            Self::AlongX { y, z } => [[-1, y, z], [1, y, z]],
            Self::AlongY { x, z } => [[x, -1, z], [x, 1, z]],
            Self::AlongZ { x, y } => [[x, y, -1], [x, y, 1]],
        }
    }

    fn direction(self) -> Vec3 {
        let [a, b] = self.endpoints();
        (corner_vec(a) + corner_vec(b)).normalized()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CubeCorner {
    At(i8, i8, i8),
}

impl CubeCorner {
    const ALL: [Self; 8] = [
        Self::At(-1, -1, -1),
        Self::At(-1, -1, 1),
        Self::At(-1, 1, -1),
        Self::At(-1, 1, 1),
        Self::At(1, -1, -1),
        Self::At(1, -1, 1),
        Self::At(1, 1, -1),
        Self::At(1, 1, 1),
    ];

    fn signs(self) -> [i8; 3] {
        match self {
            Self::At(x, y, z) => [x, y, z],
        }
    }

    fn direction(self) -> Vec3 {
        corner_vec(self.signs()).normalized()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Face(CubeFace),
    Edge(CubeEdge),
    Corner(CubeCorner),
    Home,
    CompassN,
    CompassS,
    CompassE,
    CompassW,
    Ring,
}

impl Part {
    fn ring_label(self) -> Option<String> {
        match self {
            Self::CompassN => Some(CubeFace::YPositive.ring_abbreviation()),
            Self::CompassS => Some(CubeFace::YNegative.ring_abbreviation()),
            Self::CompassE => Some(CubeFace::XPositive.ring_abbreviation()),
            Self::CompassW => Some(CubeFace::XNegative.ring_abbreviation()),
            _ => None,
        }
    }

    fn tip(self) -> String {
        match self {
            Part::Face(face) => face.label(),
            Part::Edge(_) => crate::tl!("Select view along cube edge").to_owned(),
            Part::Corner(_) => crate::tl!("Select view from cube corner").to_owned(),
            Part::Home => crate::tl!("Home: SW Isometric View (zoom extents)").to_owned(),
            Part::CompassN => CubeFace::YPositive.label(),
            Part::CompassS => CubeFace::YNegative.label(),
            Part::CompassE => CubeFace::XPositive.label(),
            Part::CompassW => CubeFace::XNegative.label(),
            Part::Ring => crate::tl!("Compass Ring (drag to orbit)").to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ProjectedFace {
    face: CubeFace,
    points: [Pos2; 4],
}

#[derive(Clone, Copy, Debug)]
struct ProjectedEdge {
    edge: CubeEdge,
    points: [Pos2; 2],
}

#[derive(Clone, Copy, Debug)]
struct ProjectedCorner {
    corner: CubeCorner,
    point: Pos2,
}

#[derive(Clone, Debug)]
struct CubeGeometry {
    faces: Vec<ProjectedFace>,
    back_faces: Vec<ProjectedFace>,
    edges: [ProjectedEdge; 12],
    corners: [ProjectedCorner; 8],
    center: Pos2,
    radius: f32,
    camera: OrbitCamera,
}

impl CubeGeometry {
    fn new(layout: &Layout, camera: OrbitCamera) -> Self {
        let project = |signs: [i8; 3]| {
            let point = corner_vec(signs) * f64::from(layout.cube_radius);
            let screen_x = point.dot(camera.right_dir()) as f32;
            let screen_y = point.dot(camera.up_dir()) as f32;
            layout.center + vec2(screen_x, -screen_y)
        };
        let mut faces: Vec<_> = CubeFace::ALL
            .into_iter()
            .filter(|face| face.normal().dot(camera.view_dir()) > 1e-6)
            .map(|face| ProjectedFace { face, points: face.vertex_signs().map(project) })
            .collect();
        faces.sort_by(|a, b| a.face.normal().dot(camera.view_dir()).total_cmp(&b.face.normal().dot(camera.view_dir())));
        let back_faces: Vec<_> = CubeFace::ALL
            .into_iter()
            .filter(|face| face.normal().dot(camera.view_dir()) <= 1e-6)
            .map(|face| ProjectedFace { face, points: face.vertex_signs().map(project) })
            .collect();
        let edges = CubeEdge::ALL.map(|edge| {
            let [a, b] = edge.endpoints();
            ProjectedEdge { edge, points: [project(a), project(b)] }
        });
        let corners = CubeCorner::ALL.map(|corner| ProjectedCorner { corner, point: project(corner.signs()) });
        Self { faces, back_faces, edges, corners, center: layout.center, radius: layout.cube_radius, camera }
    }

    fn part_at(&self, point: Pos2) -> Option<Part> {
        let mut nearest_corner = None;
        for projected in self.corners {
            let distance = projected.point.distance(point);
            if distance <= 6.5
                && let Some(depth) = self.front_depth_at(projected.point)
                && (depth - self.depth_at_corner(projected.corner)).abs() <= 0.02
                && nearest_corner.is_none_or(|(_, best)| distance < best)
            {
                nearest_corner = Some((projected.corner, distance));
            }
        }
        if let Some((corner, _)) = nearest_corner {
            return Some(Part::Corner(corner));
        }

        let mut nearest_edge = None;
        for projected in self.edges {
            let (closest, distance, t) = closest_on_segment(point, projected.points[0], projected.points[1]);
            if distance <= 5.5
                && let Some(depth) = self.front_depth_at(closest)
            {
                let edge_depth = self.depth_at_edge(projected.edge, t);
                if (depth - edge_depth).abs() <= 0.02 && nearest_edge.is_none_or(|(_, best)| distance < best) {
                    nearest_edge = Some((projected.edge, distance));
                }
            }
        }
        if let Some((edge, _)) = nearest_edge {
            return Some(Part::Edge(edge));
        }

        self.front_face_at(point).map(Part::Face)
    }

    fn front_face_at(&self, point: Pos2) -> Option<CubeFace> {
        self.faces
            .iter()
            .filter(|face| point_in_polygon(point, &face.points))
            .max_by(|a, b| self.face_depth_at(a.face, point).total_cmp(&self.face_depth_at(b.face, point)))
            .map(|face| face.face)
    }

    fn front_depth_at(&self, point: Pos2) -> Option<f64> {
        self.faces.iter().filter(|face| point_in_polygon(point, &face.points)).map(|face| self.face_depth_at(face.face, point)).max_by(f64::total_cmp)
    }

    fn face_depth_at(&self, face: CubeFace, point: Pos2) -> f64 {
        let normal = face.normal();
        let right = self.camera.right_dir();
        let up = self.camera.up_dir();
        let screen =
            Vec3::new(f64::from(point.x - self.center.x) / f64::from(self.radius), -f64::from(point.y - self.center.y) / f64::from(self.radius), 0.0);
        let ray_origin = right * screen.x + up * screen.y;
        let plane = 1.0;
        (plane - normal.dot(ray_origin)) / normal.dot(self.camera.view_dir())
    }

    fn depth_at_corner(&self, corner: CubeCorner) -> f64 {
        corner_vec(corner.signs()).dot(self.camera.view_dir())
    }

    fn depth_at_edge(&self, edge: CubeEdge, t: f32) -> f64 {
        let [a, b] = edge.endpoints();
        (corner_vec(a) * f64::from(1.0 - t) + corner_vec(b) * f64::from(t)).dot(self.camera.view_dir())
    }
}

fn corner_signs(index: usize) -> [i8; 3] {
    [if index & 4 == 0 { -1 } else { 1 }, if index & 2 == 0 { -1 } else { 1 }, if index & 1 == 0 { -1 } else { 1 }]
}

fn corner_vec(signs: [i8; 3]) -> Vec3 {
    Vec3::new(f64::from(signs[0]), f64::from(signs[1]), f64::from(signs[2]))
}

fn closest_on_segment(point: Pos2, a: Pos2, b: Pos2) -> (Pos2, f32, f32) {
    let delta = b - a;
    let length_sq = delta.length_sq();
    let t = if length_sq > 1e-6 { ((point - a).dot(delta) / length_sq).clamp(0.0, 1.0) } else { 0.0 };
    let closest = a + delta * t;
    (closest, closest.distance(point), t)
}

fn point_in_polygon(point: Pos2, polygon: &[Pos2; 4]) -> bool {
    let mut sign = 0.0f32;
    for index in 0..polygon.len() {
        let a = polygon[index];
        let b = polygon[(index + 1) % polygon.len()];
        let cross = (b.x - a.x) * (point.y - a.y) - (b.y - a.y) * (point.x - a.x);
        if cross.abs() <= 1e-3 {
            continue;
        }
        if sign != 0.0 && sign * cross < 0.0 {
            return false;
        }
        sign = cross;
    }
    sign != 0.0
}

fn activate_part(app: &mut CadApp, part: Part) {
    match part {
        Part::Face(face) => {
            let _ = app.run(&format!("view.{}", face.preset()), json!({}));
        }
        Part::Edge(edge) => {
            let direction = edge.direction();
            let _ = app.run("vpoint", json!({"direction": [direction.x, direction.y, direction.z]}));
        }
        Part::Corner(corner) => {
            let direction = corner.direction();
            let _ = app.run("vpoint", json!({"direction": [direction.x, direction.y, direction.z]}));
        }
        Part::Home => {
            let _ = app.run("view.swiso", json!({}));
        }
        Part::CompassN => {
            let _ = app.run("view.back", json!({}));
        }
        Part::CompassS => {
            let _ = app.run("view.front", json!({}));
        }
        Part::CompassE => {
            let _ = app.run("view.right", json!({}));
        }
        Part::CompassW => {
            let _ = app.run("view.left", json!({}));
        }
        Part::Ring => {}
    }
}

/// Paint the camera-oriented ViewCube and handle its pointer input.
/// The canvas paints the WCS pill itself.
pub fn show(app: &mut CadApp, ui: &mut egui::Ui, l: &Layout) {
    let resp = ui.interact(l.bounds, ui.id().with("viewcube"), Sense::click_and_drag());
    let camera = app.session.camera();
    let geometry = CubeGeometry::new(l, camera);
    let part = resp.hover_pos().and_then(|point| l.part_at(point, &geometry));
    let drag_origin_id = ui.id().with("viewcube_drag_origin");
    let (primary_pressed, primary_down, focused, cancelled) = ui.input(|input| {
        (
            input.pointer.button_pressed(egui::PointerButton::Primary),
            input.pointer.primary_down(),
            input.focused,
            input.key_pressed(egui::Key::Escape),
        )
    });
    if primary_pressed
        && resp.hovered()
        && let Some(point) = resp.interact_pointer_pos()
        && let Some(origin) = l.part_at(point, &geometry)
    {
        ui.ctx().data_mut(|data| data.insert_temp(drag_origin_id, origin));
    }
    if !focused || cancelled || resp.drag_stopped() || (!primary_down && !primary_pressed) {
        ui.ctx().data_mut(|data| data.remove::<Part>(drag_origin_id));
    }
    let drag_origin = ui.ctx().data(|data| data.get_temp::<Part>(drag_origin_id));
    let p = ui.painter_at(l.bounds.union(l.pill));
    let ring_col = if part == Some(Part::Ring) { Color32::from_rgb(0x5c, 0x67, 0x7c) } else { Color32::from_rgb(0x48, 0x50, 0x5c) };
    p.circle_stroke(l.center, l.ring, Stroke::new(9.0, ring_col));
    p.circle_stroke(l.center, l.ring + 4.5, Stroke::new(1.0, Color32::from_rgb(0x5c, 0x65, 0x72)));
    let f = egui::FontId::proportional(17.0);
    let lc = Color32::from_rgb(0xc8, 0xcc, 0xd2);
    let l_hot = Color32::from_rgb(0x60, 0xaa, 0xff);
    let c = l.center;
    let ring = l.ring;
    let label_n = Part::CompassN.ring_label().unwrap_or_default();
    let label_s = Part::CompassS.ring_label().unwrap_or_default();
    let label_e = Part::CompassE.ring_label().unwrap_or_default();
    let label_w = Part::CompassW.ring_label().unwrap_or_default();

    p.text(c + vec2(0.0, -ring - 1.0), egui::Align2::CENTER_CENTER, label_n, f.clone(), if part == Some(Part::CompassN) { l_hot } else { lc });
    p.text(c + vec2(0.0, ring + 1.0), egui::Align2::CENTER_CENTER, label_s, f.clone(), if part == Some(Part::CompassS) { l_hot } else { lc });
    p.text(c + vec2(ring + 1.0, 0.0), egui::Align2::CENTER_CENTER, label_e, f.clone(), if part == Some(Part::CompassE) { l_hot } else { lc });
    p.text(c + vec2(-ring - 1.0, 0.0), egui::Align2::CENTER_CENTER, label_w, f, if part == Some(Part::CompassW) { l_hot } else { lc });

    // 1. Back faces of the cube (very faint)
    let back_fill = Color32::from_rgba_unmultiplied(65, 72, 82, 25);
    let back_stroke = Stroke::new(0.5, Color32::from_rgba_unmultiplied(85, 95, 110, 35));
    for face in &geometry.back_faces {
        p.add(egui::Shape::convex_polygon(face.points.to_vec(), back_fill, back_stroke));
    }

    // 2. Live model preview
    if app.ui.show_viewcube_model {
        paint_model(app, ui, &p, l, camera);
    }

    // 3. Front faces with transparency (alpha 60..90)
    let highlight = Color32::from_rgba_unmultiplied(0x40, 0x90, 0xf0, 0x75);
    for face in &geometry.faces {
        let facing = face.face.normal().dot(camera.view_dir());
        let shade = if facing.is_finite() { (120.0 + facing.clamp(0.0, 1.0) * 56.0).round() as u8 } else { 120 };
        let alpha = if app.ui.show_viewcube_model { 32 } else { 75 };
        let fill = if part == Some(Part::Face(face.face)) { highlight } else { Color32::from_rgba_unmultiplied(shade, shade, shade, alpha) };
        p.add(egui::Shape::convex_polygon(face.points.to_vec(), fill, Stroke::new(0.7, Color32::from_rgba_unmultiplied(0x35, 0x3a, 0x42, 160))));
        let center = face.points.iter().copied().fold(Pos2::ZERO, |sum, point| sum + point.to_vec2()) / 4.0;
        let edge = face
            .points
            .iter()
            .zip(face.points.iter().cycle().skip(1))
            .map(|(a, b)| a.lerp(*b, 0.5))
            .max_by(|a, b| a.distance_sq(l.center).total_cmp(&b.distance_sq(l.center)));
        let anchor = edge.map_or(center, |point| point.lerp(center, 0.36));
        let ink = Tokens::get().canvas_ink;
        p.text(anchor, egui::Align2::CENTER_CENTER, face.face.face_abbreviation(), egui::FontId::proportional(8.0), ink);
    }
    for edge in geometry.edges {
        let midpoint = edge.points[0].lerp(edge.points[1], 0.5);
        if geometry.front_depth_at(midpoint).is_some_and(|depth| (depth - geometry.depth_at_edge(edge.edge, 0.5)).abs() <= 0.02) {
            let stroke =
                if part == Some(Part::Edge(edge.edge)) { Stroke::new(3.0, l_hot) } else { Stroke::new(1.5, Color32::from_rgb(0x28, 0x2d, 0x35)) };
            p.line_segment(edge.points, stroke);
        }
    }
    for corner in geometry.corners {
        if geometry.front_depth_at(corner.point).is_some_and(|depth| (depth - geometry.depth_at_corner(corner.corner)).abs() <= 0.02) {
            let fill = if part == Some(Part::Corner(corner.corner)) { l_hot } else { Color32::from_rgb(0x34, 0x3a, 0x44) };
            p.circle_filled(corner.point, 2.7, fill);
            p.circle_stroke(corner.point, 2.7, Stroke::new(0.7, Color32::from_rgb(0xd0, 0xd4, 0xdc)));
        }
    }

    let view_name = app.session.camera().view_name();
    p.text(c + vec2(0.0, -40.0), egui::Align2::CENTER_CENTER, view_name, egui::FontId::proportional(9.5), Color32::from_rgb(0x30, 0x34, 0x3a));
    paint_home(&p, l.home, part == Some(Part::Home));

    let resp = match part {
        Some(part) => resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(part.tip()),
        None => resp,
    };
    let pressed_on = resp.interact_pointer_pos().and_then(|point| l.part_at(point, &geometry));
    if resp.dragged() && drag_origin.is_some_and(|origin| origin != Part::Home) {
        let d = resp.drag_delta();
        let _ = app.session.viewcube_orbit_step(f64::from(d.x), f64::from(d.y));
    }
    if resp.clicked()
        && let Some(part) = pressed_on
    {
        activate_part(app, part);
    }
    let mut action = None;
    let model_cache_id = ui.id().with("viewcube_model_cache");
    resp.context_menu(|ui| {
        if ui.button("Top (Plan View)").clicked() {
            action = Some(("view.top", json!({})));
            ui.close();
        }
        if ui.button("Bottom View").clicked() {
            action = Some(("view.bottom", json!({})));
            ui.close();
        }
        if ui.button("Front View").clicked() {
            action = Some(("view.front", json!({})));
            ui.close();
        }
        if ui.button("Back View").clicked() {
            action = Some(("view.back", json!({})));
            ui.close();
        }
        if ui.button("Left View").clicked() {
            action = Some(("view.left", json!({})));
            ui.close();
        }
        if ui.button("Right View").clicked() {
            action = Some(("view.right", json!({})));
            ui.close();
        }
        ui.separator();
        if ui.button("SW Isometric").clicked() {
            action = Some(("view.swiso", json!({})));
            ui.close();
        }
        if ui.button("SE Isometric").clicked() {
            action = Some(("view.seiso", json!({})));
            ui.close();
        }
        if ui.button("NE Isometric").clicked() {
            action = Some(("view.neiso", json!({})));
            ui.close();
        }
        if ui.button("NW Isometric").clicked() {
            action = Some(("view.nwiso", json!({})));
            ui.close();
        }
        ui.separator();
        if ui.button("Home (SW ISO)").clicked() {
            action = Some(("view.swiso", json!({})));
            ui.close();
        }
        if ui.button("Hide ViewCube").clicked() {
            action = Some(("ui.toggle.viewcube", json!({"on": false})));
            ui.close();
        }
        if app.ui.show_viewcube_model {
            preview_transparency_menu(app, ui, model_cache_id);
        }
        let model_label = if app.ui.show_viewcube_model { "Hide Model" } else { "Show Model" };
        if ui.button(crate::i18n::t(model_label)).clicked() {
            action = Some(("ui.toggle.viewcube_model", json!({})));
            ui.close();
        }
    });
    if let Some((id, params)) = action {
        let _ = app.run(id, params);
    }
    // The WCS pill (painted by the canvas) opens the coordinate-system menu.
    let pill = ui.interact(l.pill, ui.id().with("viewcube_wcs"), Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
    let pill = pill.on_hover_text("Coordinate system");
    ucs_menu(app, egui::Popup::menu(&pill));
}

fn preview_transparency_menu(app: &CadApp, ui: &mut egui::Ui, cache_id: egui::Id) {
    let Ok(state) = app.session.state() else { return };
    let selection = app.session.selection();
    let selected = match selection.as_slice() {
        [handle] if state.doc.entity(*handle).is_some_and(|entity| matches!(entity.kind, cadcraft_doc::EntityKind::Solid3d(_))) => Some(*handle),
        _ => None,
    };
    let active = ui.ctx().data(|data| {
        data.get_temp::<ModelCache>(cache_id).filter(|cache| cache.document_uid == Some(state.uid)).and_then(|cache| cache.manual_transparency)
    });
    let make_transparent = ui.add_enabled(selected.is_some(), egui::Button::new(crate::tl!("Make selected solid translucent in ViewCube"))).clicked();
    let reset = active.is_some() && ui.button(crate::tl!("Reset manual ViewCube transparency")).clicked();
    if make_transparent || reset {
        ui.ctx().data_mut(|data| {
            let cache = data.get_temp_mut_or_default::<ModelCache>(cache_id);
            if cache.document_uid != Some(state.uid) {
                *cache = ModelCache { document_uid: Some(state.uid), ..ModelCache::default() };
            }
            cache.manual_transparency = if make_transparent { selected } else { None };
            cache.projection = None;
        });
        ui.close();
    }
}

const MODEL_DEBOUNCE_SECS: f64 = 0.35;
const MODEL_PROJECTION_INTERVAL_SECS: f64 = 1.0 / 30.0;
const MODEL_JOB_POLL_SECS: f64 = 0.1;

#[derive(Clone, Default)]
struct ModelCache {
    document_uid: Option<u64>,
    store: Option<EntityStore>,
    layers: Vec<(String, bool, cadcraft_color::Color)>,
    hidden_objects: BTreeSet<Handle>,
    wireframe: Option<Arc<ViewCubeWireframe>>,
    /// A large model being prepared on its own thread.
    job: Option<Arc<std::sync::OnceLock<Arc<ViewCubeWireframe>>>>,
    rebuild_at: Option<f64>,
    texture: Option<egui::TextureHandle>,
    drawing: Option<Arc<Drawing>>,
    projection: Option<(Vec3, Vec3, crate::canvas::Visual3dMode)>,
    projected_at: f64,
    manual_transparency: Option<Handle>,
}

impl ModelCache {
    /// Prepare a large model on its own thread; false when it should be done now.
    fn start_job(&mut self, doc: &Drawing, store: &EntityStore) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut faces = 0usize;
            let heavy = store.iter().any(|e| {
                if let cadcraft_doc::EntityKind::Solid3d(solid) = &e.kind {
                    faces = faces.saturating_add(solid.faces.len());
                }
                faces > crate::canvas::BACKGROUND_FACES
            });
            if !heavy {
                return false;
            }
            let slot = Arc::new(std::sync::OnceLock::new());
            let (done, doc, store) = (slot.clone(), doc.clone(), store.clone());
            let started = std::thread::Builder::new().name("viewcube-model".into()).spawn(move || {
                let _ = done.set(Arc::new(ViewCubeWireframe::build(&doc, &store)));
            });
            if started.is_ok() {
                self.job = Some(slot);
                return true;
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (doc, store);
        false
    }

    /// Track the most recently observed input and return the delay until the next check.
    fn update(&mut self, doc: &Drawing, store: &EntityStore, now: f64, is_active: bool) -> Option<f64> {
        let layers = doc.layers.iter().map(|layer| (&layer.name, layer.visible(), layer.color));
        if self.store.as_ref().is_none_or(|observed| !observed.same_as(store))
            || !layers.eq(self.layers.iter().map(|(name, visible, color)| (name, *visible, *color)))
            || self.hidden_objects != doc.hidden_objects
        {
            self.store = Some(store.clone());
            self.layers = doc.layers.iter().map(|layer| (layer.name.clone(), layer.visible(), layer.color)).collect();
            self.hidden_objects.clone_from(&doc.hidden_objects);
            self.rebuild_at = Some(now + MODEL_DEBOUNCE_SECS);
        }

        if let Some(job) = &self.job {
            if let Some(built) = job.get() {
                self.wireframe = Some(built.clone());
                self.projection = None;
                self.job = None;
            } else if Arc::strong_count(job) > 1 {
                return Some(MODEL_JOB_POLL_SECS);
            } else {
                // The thread ended without a model: keep the one shown.
                self.job = None;
            }
        }

        let deadline = self.rebuild_at?;
        if is_active {
            return Some(MODEL_DEBOUNCE_SECS);
        }
        if self.wireframe.is_some() && now < deadline {
            return Some(deadline - now);
        }

        self.rebuild_at = None;
        if self.start_job(doc, store) {
            return Some(MODEL_JOB_POLL_SECS);
        }
        self.wireframe = Some(Arc::new(ViewCubeWireframe::build(doc, store)));
        self.projection = None;
        None
    }
}

fn paint_model(app: &CadApp, ui: &mut egui::Ui, p: &egui::Painter, l: &Layout, camera: OrbitCamera) {
    let Ok(st) = app.session.state() else { return };
    let Some(store) = st.doc.space(&cadcraft_doc::Space::Model) else { return };
    let cache_id = ui.id().with("viewcube_model_cache");
    let now = ui.input(|i| i.time);
    let is_active = app.session.is_command_active();

    let mode = crate::canvas::visual_3d_mode(&app.session.settings.vscurrent);
    let ctx = ui.ctx();
    let projection = (camera.view_dir(), camera.up_dir(), mode);
    let (wireframe, mut texture, redraw, wait, manual) = ctx.data_mut(|data| {
        let cache = data.get_temp_mut_or_default::<ModelCache>(cache_id);
        if cache.document_uid != Some(st.uid) {
            *cache = ModelCache { document_uid: Some(st.uid), ..ModelCache::default() };
        }
        let wait = cache.update(&st.doc, store, now, is_active);
        if wait.is_none() && cache.projection.is_none() {
            cache.drawing = Some(st.doc.clone());
        }
        let redraw = cache.drawing.as_ref().filter(|_| cache.projection != Some(projection));
        let delay =
            if cache.projection.is_some() && redraw.is_some() { (cache.projected_at + MODEL_PROJECTION_INTERVAL_SECS - now).max(0.0) } else { 0.0 };
        let (redraw, wait) = if delay > 0.0 { (None, Some(wait.map_or(delay, |wait| wait.min(delay)))) } else { (redraw.cloned(), wait) };
        (cache.wireframe.clone(), cache.texture.clone(), redraw, wait, cache.manual_transparency)
    });
    if let Some(drawing) = redraw {
        let image = wireframe.as_ref().and_then(|model| model.solid_image(&drawing, camera, mode, manual));
        match (texture.as_mut(), image) {
            (Some(current), Some(image)) => current.set(image, egui::TextureOptions::LINEAR),
            (None, Some(image)) => texture = Some(ctx.load_texture("ViewCube solids", image, egui::TextureOptions::LINEAR)),
            (_, None) => texture = None,
        }
        ctx.data_mut(|data| {
            let cache = data.get_temp_mut_or_default::<ModelCache>(cache_id);
            cache.texture = texture.clone();
            cache.projection = Some(projection);
            cache.projected_at = now;
        });
    }
    if let Some(wait) = wait {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait));
    }

    let Some(wireframe) = wireframe else { return };
    let wire_color = Color32::from_rgba_unmultiplied(0x38, 0x82, 0xd8, 220);
    let stroke = Stroke::new(1.0, wire_color);
    let radius = f64::from(l.cube_radius);
    let right = camera.right_dir();
    let up = camera.up_dir();
    let center = l.center;

    // Shaded solid texture first; the real edges (and any 2D wireframe) are
    // drawn on top so the miniature reads as the actual part in every view.
    if let Some(texture) = &texture {
        p.image(
            texture.id(),
            Rect::from_center_size(center, egui::Vec2::splat(l.cube_radius * 3.0)),
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    for seg in wireframe.segments.iter().chain(&wireframe.filled_outlines) {
        let pa = seg.a * radius;
        let pb = seg.b * radius;

        let sa_x = pa.dot(right) as f32;
        let sa_y = pa.dot(up) as f32;
        let sb_x = pb.dot(right) as f32;
        let sb_y = pb.dot(up) as f32;

        let screen_a = center + vec2(sa_x, -sa_y);
        let screen_b = center + vec2(sb_x, -sb_y);

        p.line_segment([screen_a, screen_b], stroke);
    }
}

/// A small house, drawn in code.
fn paint_home(p: &egui::Painter, r: Rect, hot: bool) {
    let t = Tokens::get();
    if hot {
        p.rect_filled(r, 3.0, t.control_hover);
    }
    let st = Stroke::new(1.3, if hot { t.text } else { t.text_dim });
    let c = r.center();
    let roof = [c + vec2(-6.5, 0.5), c + vec2(0.0, -6.0), c + vec2(6.5, 0.5)];
    p.line(roof.to_vec(), st);
    p.line(vec![c + vec2(-4.5, -1.0), c + vec2(-4.5, 6.0), c + vec2(4.5, 6.0), c + vec2(4.5, -1.0)], st);
    p.line_segment([c + vec2(-1.2, 6.0), c + vec2(-1.2, 2.5)], st);
    p.line_segment([c + vec2(1.2, 6.0), c + vec2(1.2, 2.5)], st);
    p.line_segment([c + vec2(-1.2, 2.5), c + vec2(1.2, 2.5)], st);
}

#[derive(Clone, Copy, Debug)]
pub struct UcsIconPos {
    pub origin: Pos2,
    pub is_at_origin: bool,
    pub bounds: Rect,
}

pub fn ucs_icon_pos(app: &CadApp, canvas: Rect) -> UcsIconPos {
    let ucs = app.session.ucs();
    let margin = 50.0;
    let safe_rect = canvas.shrink(margin);
    let mut origin_pos = None;
    if let Some(xf) = &app.canvas.xf {
        let p_screen = xf.to_screen3(ucs.origin);
        if p_screen.x.is_finite() && p_screen.y.is_finite() && safe_rect.contains(p_screen) {
            origin_pos = Some(p_screen);
        }
    }
    let (o, is_at_origin) = match origin_pos {
        Some(p) => (p, true),
        None => (pos2(canvas.left() + 36.0, canvas.bottom() - 34.0), false),
    };
    let bounds = Rect::from_center_size(o, vec2(80.0, 80.0));
    UcsIconPos { origin: o, is_at_origin, bounds }
}

pub fn ucs_blocks_pointer(app: &CadApp, canvas: Rect, point: Pos2) -> bool {
    if !app.ui.show_ucs_icon {
        return false;
    }
    let pos_info = ucs_icon_pos(app, canvas);
    pos_info.bounds.contains(point)
}

/// The bounding box of the UCS icon at the lower-left corner of the canvas.
pub fn ucs_bounds(canvas: Rect) -> Rect {
    let o = pos2(canvas.left() + 36.0, canvas.bottom() - 34.0);
    Rect::from_min_max(o + vec2(-16.0, -90.0), o + vec2(90.0, 16.0))
}

/// The UCS icon's arms (as drawn by the canvas at the lower-left corner): the X arm and the Y arm.
pub fn ucs_arms(canvas: Rect) -> [Rect; 2] {
    let o = pos2(canvas.left() + 36.0, canvas.bottom() - 34.0);
    [Rect::from_min_max(o + vec2(-8.0, -8.0), o + vec2(80.0, 8.0)), Rect::from_min_max(o + vec2(-8.0, -82.0), o + vec2(8.0, 8.0))]
}

/// Make the UCS icon interactive: hovering highlights it, right-click opens the
/// coordinate-system menu. Left-click is not consumed and passes through to the canvas.
/// The coordinate-system menu popup for the UCS icon.
pub fn ucs_icon(app: &mut CadApp, ui: &mut egui::Ui, canvas: Rect, secondary_clicked: bool) {
    let pos_info = ucs_icon_pos(app, canvas);
    let popup_id = egui::Id::new("ucs_icon_menu");
    let pos_id = popup_id.with("pos");

    if secondary_clicked {
        let click_pos = ui
            .ctx()
            .pointer_interact_pos()
            .or_else(|| ui.ctx().pointer_hover_pos())
            .or_else(|| ui.ctx().pointer_latest_pos())
            .unwrap_or(pos_info.origin);
        ui.ctx().data_mut(|d| d.insert_temp(pos_id, click_pos));
    }

    let is_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    if !is_open && !secondary_clicked {
        ui.ctx().data_mut(|d| d.remove_temp::<Pos2>(pos_id));
    }

    let pos = ui.ctx().data(|d| d.get_temp::<Pos2>(pos_id)).unwrap_or(pos_info.origin);
    let open = secondary_clicked.then_some(egui::SetOpenCommand::Bool(true));
    let popup = egui::Popup::new(popup_id, ui.ctx().clone(), egui::PopupAnchor::Position(pos), ui.layer_id())
        .kind(egui::PopupKind::Menu)
        .layout(egui::Layout::top_down_justified(egui::Align::Min))
        .style(egui::containers::menu::menu_style)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .open_memory(open);
    ucs_menu(app, popup);
}

/// The coordinate-system menu: direct flat menu of actions without nested submenus.
fn ucs_menu(app: &mut CadApp, popup: egui::Popup<'_>) {
    let mut hide = false;
    let in_command = app.session.running.is_some();
    let can_restore_prev = app.session.state().is_ok_and(|st| !st.ucs_history.is_empty());

    popup.show(|ui| {
        if in_command {
            ui.label(
                egui::RichText::new("Un comando está en curso. Cancele o finalice el comando para cambiar el SCP.")
                    .color(Tokens::get().text_dim)
                    .small(),
            );
            ui.separator();
        }

        egui::ScrollArea::vertical().max_height(380.0).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;

            ui.add_enabled_ui(!in_command, |ui| {
                // --- DEFINIR ---
                ui.label(egui::RichText::new("DEFINIR").strong().small().color(Tokens::get().text_dim));
                if ui.button("Mover origen").on_hover_text("Traslada solo el origen del SCP conservando su orientación actual.").clicked() {
                    app.start("ucs.origin");
                    ui.close();
                }
                if ui.button("Definir por 2 puntos").on_hover_text("Define el SCP mediante origen y dirección positiva de X.").clicked() {
                    app.start("ucs.2point");
                    ui.close();
                }
                if ui
                    .button("Definir por 3 puntos")
                    .on_hover_text("Define el SCP mediante origen, dirección positiva de X y punto en el semiplano positivo XY.")
                    .clicked()
                {
                    app.start("ucs.3point");
                    ui.close();
                }
                if ui
                    .button("Definir dirección X")
                    .on_hover_text("Define el vector del eje X (solicita nuevo origen o pulsa Enter para conservar el actual).")
                    .clicked()
                {
                    app.start("ucs.xaxis");
                    ui.close();
                }
                if ui
                    .button("Definir dirección Y")
                    .on_hover_text("Define el vector del eje Y (solicita nuevo origen o pulsa Enter para conservar el actual).")
                    .clicked()
                {
                    app.start("ucs.yaxis");
                    ui.close();
                }
                if ui
                    .button("Definir dirección Z")
                    .on_hover_text("Define el vector del eje Z (solicita nuevo origen o pulsa Enter para conservar el actual).")
                    .clicked()
                {
                    app.start("ucs.zaxis");
                    ui.close();
                }

                ui.separator();

                // --- GIRAR ---
                ui.label(egui::RichText::new("GIRAR").strong().small().color(Tokens::get().text_dim));
                if ui
                    .button("Girar alrededor de X")
                    .on_hover_text("Gira el SCP alrededor de su eje X local (solicita ángulo o arrastre interactivo).")
                    .clicked()
                {
                    app.start("ucs.x");
                    ui.close();
                }
                if ui
                    .button("Girar alrededor de Y")
                    .on_hover_text("Gira el SCP alrededor de su eje Y local (solicita ángulo o arrastre interactivo).")
                    .clicked()
                {
                    app.start("ucs.y");
                    ui.close();
                }
                if ui
                    .button("Girar alrededor de Z")
                    .on_hover_text("Gira el SCP alrededor de su eje Z local (solicita ángulo o arrastre interactivo).")
                    .clicked()
                {
                    app.start("ucs.z");
                    ui.close();
                }

                ui.separator();

                // --- ALINEAR ---
                ui.label(egui::RichText::new("ALINEAR").strong().small().color(Tokens::get().text_dim));
                if ui
                    .button("Alinear con objeto")
                    .on_hover_text("Alinea el SCP con una entidad seleccionada (Línea, Círculo, Arco, Cara 3D).")
                    .clicked()
                {
                    app.start("ucs.object");
                    ui.close();
                }
                if ui
                    .button("Alinear con cara")
                    .on_hover_text("Alinea el SCP con una cara (permite alternar cara, invertir X e invertir Y).")
                    .clicked()
                {
                    app.start("ucs.face");
                    ui.close();
                }
                if ui
                    .button("Definir Z por objeto")
                    .on_hover_text("Alinea la dirección del eje Z del SCP según la orientación o normal de un objeto seleccionado.")
                    .clicked()
                {
                    app.start("ucs.zobject");
                    ui.close();
                }
                if ui
                    .button("Alinear SCP con vista")
                    .on_hover_text("Cambia el plano XY del SCP para ajustarlo a la dirección de la vista actual.")
                    .clicked()
                {
                    let _ = app.run("ucs.view", json!({}));
                    ui.close();
                }

                ui.separator();

                // --- REFERENCIAS ---
                ui.label(egui::RichText::new("REFERENCIAS").strong().small().color(Tokens::get().text_dim));
                if ui.button("Universal").on_hover_text("Restaura el Sistema de Coordenadas Universal base (WCS).").clicked() {
                    let _ = app.run("ucs.world", json!({}));
                    ui.close();
                }
                if ui
                    .add_enabled(can_restore_prev, egui::Button::new("Anterior"))
                    .on_hover_text("Restaura el SCP anterior guardado en el historial (hasta 10 cambios confirmados).")
                    .clicked()
                {
                    let _ = app.run("ucs.previous", json!({}));
                    ui.close();
                }

                ui.separator();

                // --- ORIENTACIONES PREDEFINIDAS ---
                ui.label(egui::RichText::new("ORIENTACIONES PREDEFINIDAS (WCS)").strong().small().color(Tokens::get().text_dim));
                if ui.button("Superior").on_hover_text("Plano XY horizontal estándar mirando hacia abajo (+Z WCS).").clicked() {
                    let _ = app.run("ucs.preset", json!({ "preset": "top" }));
                    ui.close();
                }
                if ui.button("Inferior").on_hover_text("Plano XY horizontal estándar mirando hacia arriba (-Z WCS).").clicked() {
                    let _ = app.run("ucs.preset", json!({ "preset": "bottom" }));
                    ui.close();
                }
                if ui.button("Frontal").on_hover_text("Plano XZ vertical mirando hacia el frente (-Y WCS).").clicked() {
                    let _ = app.run("ucs.preset", json!({ "preset": "front" }));
                    ui.close();
                }
                if ui.button("Posterior").on_hover_text("Plano XZ vertical mirando hacia atrás (+Y WCS).").clicked() {
                    let _ = app.run("ucs.preset", json!({ "preset": "back" }));
                    ui.close();
                }
                if ui.button("Izquierda").on_hover_text("Plano YZ vertical mirando desde la izquierda (-X WCS).").clicked() {
                    let _ = app.run("ucs.preset", json!({ "preset": "left" }));
                    ui.close();
                }
                if ui.button("Derecha").on_hover_text("Plano YZ vertical mirando desde la derecha (+X WCS).").clicked() {
                    let _ = app.run("ucs.preset", json!({ "preset": "right" }));
                    ui.close();
                }

                ui.separator();

                // --- GESTIÓN SCP ---
                ui.label(egui::RichText::new("GESTIÓN SCP").strong().small().color(Tokens::get().text_dim));
                if ui.button("Guardar SCP").on_hover_text("Guarda el SCP actual con un nombre.").clicked() {
                    app.start("ucs.save");
                    ui.close();
                }
                if ui.button("Restaurar SCP").on_hover_text("Restaura un SCP previamente guardado.").clicked() {
                    app.start("ucs.restore");
                    ui.close();
                }
                if ui.button("Renombrar SCP").on_hover_text("Cambia el nombre de un SCP guardado.").clicked() {
                    app.start("ucs.rename");
                    ui.close();
                }
                if ui.button("Eliminar SCP").on_hover_text("Elimina un SCP guardado.").clicked() {
                    app.start("ucs.delete");
                    ui.close();
                }
                if ui.button("Gestionar/listar SCP").on_hover_text("Muestra el listado de todos los SCP guardados en la línea de comandos.").clicked()
                {
                    let _ = app.run("ucs.list", json!({}));
                    ui.close();
                }
            });

            ui.separator();
            ui.checkbox(&mut app.session.settings.ucs_follow_view, "Acompañar vista al definir SCP").on_hover_text(
                "Al mover el ratón, orienta continuamente la vista según el SCP candidato antes de hacer clic (desactivado por defecto).",
            );

            ui.separator();
            if ui.button("Ocultar icono del SCP").clicked() {
                hide = true;
                ui.close();
            }
        });
    });
    if hide {
        let _ = app.run("ui.toggle.ucsicon", json!({"on": false}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadcraft_engine::Session;

    /// The app with the sample drawing, laid out once in a 1400×900 window.
    fn app_and_ctx() -> (CadApp, egui::Context) {
        let mut app = CadApp::new(Session::empty(), crate::Services::default());
        app.ui.in_window_menu = true;
        app.start("ui.sample");
        let ctx = egui::Context::default();
        frame(&mut app, &ctx, Vec::new());
        frame(&mut app, &ctx, Vec::new());
        (app, ctx)
    }

    fn frame(app: &mut CadApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        frame_with_focus(app, ctx, events, true);
    }

    fn frame_with_focus(app: &mut CadApp, ctx: &egui::Context, events: Vec<egui::Event>, focused: bool) {
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))), focused, events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }

    /// A real pointer click (move, press, release in separate frames, like the control channel).
    pub(crate) fn click(app: &mut CadApp, ctx: &egui::Context, at: Pos2, button: egui::PointerButton) {
        let m = egui::Modifiers::default();
        frame(app, ctx, vec![egui::Event::PointerMoved(at)]);
        frame(app, ctx, vec![egui::Event::PointerButton { pos: at, button, pressed: true, modifiers: m }]);
        frame(app, ctx, vec![egui::Event::PointerButton { pos: at, button, pressed: false, modifiers: m }]);
        frame(app, ctx, Vec::new());
    }

    /// A menu popup was shown in the last frame.
    fn menu_shown(ctx: &egui::Context) -> bool {
        ctx.memory(|m| m.areas().visible_layer_ids().iter().any(|l| l.order == egui::Order::Foreground))
    }

    fn canvas(app: &CadApp) -> Rect {
        app.canvas.rect.unwrap_or(Rect::NOTHING)
    }

    fn camera(preset: &str) -> OrbitCamera {
        let mut camera = OrbitCamera::default();
        camera.set_preset(preset);
        camera
    }

    fn projected_center(face: ProjectedFace) -> Pos2 {
        face.points.iter().copied().fold(Pos2::ZERO, |sum, point| sum + point.to_vec2()) / 4.0
    }

    #[test]
    fn cube_orientation_matches_each_principal_camera_view() {
        let layout = Layout::new(Rect::from_min_size(pos2(200.0, 80.0), vec2(1000.0, 800.0)));
        for (preset, face) in [
            ("top", CubeFace::ZPositive),
            ("bottom", CubeFace::ZNegative),
            ("front", CubeFace::YNegative),
            ("back", CubeFace::YPositive),
            ("left", CubeFace::XNegative),
            ("right", CubeFace::XPositive),
        ] {
            let camera = camera(preset);
            let geometry = CubeGeometry::new(&layout, camera);
            assert_eq!(geometry.faces.len(), 1, "{preset}");
            assert_eq!(geometry.faces[0].face, face, "{preset} visible side");
            assert_eq!(layout.part_at(layout.center, &geometry), Some(Part::Face(face)), "{preset} center hit");

            let center = projected_center(geometry.faces[0]);
            assert!(center.distance(layout.center) < 0.01, "{preset} face center should project to widget center");

            let x_axis = camera.right_dir();
            let y_axis = camera.up_dir();
            let face_corners = geometry.faces[0].points;
            let rightmost = face_corners.iter().copied().max_by(|a, b| a.x.total_cmp(&b.x)).unwrap_or(Pos2::ZERO);
            let leftmost = face_corners.iter().copied().min_by(|a, b| a.x.total_cmp(&b.x)).unwrap_or(Pos2::ZERO);
            let topmost = face_corners.iter().copied().min_by(|a, b| a.y.total_cmp(&b.y)).unwrap_or(Pos2::ZERO);
            assert!(rightmost.x > layout.center.x && leftmost.x < layout.center.x, "{preset} camera-right axis {x_axis:?}");
            assert!(topmost.y < layout.center.y, "{preset} camera-up axis {y_axis:?}");
        }
    }

    #[test]
    fn cube_tracks_isometric_arbitrary_and_orbited_camera_orientations() {
        let layout = Layout::new(Rect::from_min_size(pos2(200.0, 80.0), vec2(1000.0, 800.0)));
        for camera in [camera("swiso"), {
            let mut camera = OrbitCamera::default();
            camera.set_view_dir(Vec3::new(1.0, 2.0, 3.0));
            camera
        }] {
            let geometry = CubeGeometry::new(&layout, camera);
            assert_eq!(geometry.faces.len(), 3);
            assert!(geometry.front_face_at(layout.center).is_some());
            assert!(geometry.faces.iter().all(|face| face.face.normal().dot(camera.view_dir()) > 0.0));
        }
        let initial = camera("swiso");
        let first = CubeGeometry::new(&layout, initial);
        let mut orbited = initial;
        orbited.orbit(75.0, -32.0, (1400.0, 900.0));
        let second = CubeGeometry::new(&layout, orbited);
        assert_ne!(first.faces[0].points, second.faces[0].points, "other camera controls must move the cube");
    }

    #[test]
    fn cube_projection_is_independent_of_camera_target_and_zoom() {
        let layout = Layout::new(Rect::from_min_size(pos2(200.0, 80.0), vec2(1000.0, 800.0)));
        let first = camera("swiso");
        let mut second = first;
        second.target = Vec3::new(500.0, -250.0, 73.0);
        second.height = 0.001;
        assert_eq!(
            CubeGeometry::new(&layout, first).faces.iter().map(|f| f.points).collect::<Vec<_>>(),
            CubeGeometry::new(&layout, second).faces.iter().map(|f| f.points).collect::<Vec<_>>()
        );
    }

    #[test]
    fn hit_testing_only_returns_visible_faces_edges_and_corners() {
        let layout = Layout::new(Rect::from_min_size(pos2(200.0, 80.0), vec2(1000.0, 800.0)));
        let camera = camera("swiso");
        let geometry = CubeGeometry::new(&layout, camera);

        for face in &geometry.faces {
            assert_eq!(geometry.part_at(projected_center(*face)), Some(Part::Face(face.face)), "face hit");
        }
        let visible_corner = geometry
            .corners
            .iter()
            .find(|corner| geometry.front_depth_at(corner.point).is_some_and(|depth| (depth - geometry.depth_at_corner(corner.corner)).abs() <= 0.02))
            .copied()
            .expect("isometric cube has a visible corner");
        assert_eq!(geometry.part_at(visible_corner.point), Some(Part::Corner(visible_corner.corner)));

        let visible_edge = geometry
            .edges
            .iter()
            .find(|edge| {
                let midpoint = edge.points[0].lerp(edge.points[1], 0.5);
                edge.points[0].distance(edge.points[1]) > 10.0
                    && geometry.front_depth_at(midpoint).is_some_and(|depth| (depth - geometry.depth_at_edge(edge.edge, 0.5)).abs() <= 0.02)
                    && geometry.corners.iter().all(|corner| corner.point.distance(midpoint) > 6.5)
            })
            .copied()
            .expect("isometric cube has a visible edge");
        let midpoint = visible_edge.points[0].lerp(visible_edge.points[1], 0.5);
        assert_eq!(geometry.part_at(midpoint), Some(Part::Edge(visible_edge.edge)));

        let hidden_corner = geometry
            .corners
            .iter()
            .find(|corner| geometry.front_depth_at(corner.point).is_none_or(|depth| (depth - geometry.depth_at_corner(corner.corner)).abs() > 0.02))
            .copied()
            .expect("isometric cube has a hidden corner");
        assert_ne!(geometry.part_at(hidden_corner.point), Some(Part::Corner(hidden_corner.corner)));
        for edge in &geometry.edges {
            let midpoint = edge.points[0].lerp(edge.points[1], 0.5);
            if geometry.front_depth_at(midpoint).is_none_or(|depth| (depth - geometry.depth_at_edge(edge.edge, 0.5)).abs() > 0.02) {
                assert_ne!(geometry.part_at(midpoint), Some(Part::Edge(edge.edge)), "occluded edge must not hit");
            }
        }
        assert!(layout.bounds.contains_rect(layout.home));
        assert_eq!(layout.part_at(layout.home.center(), &geometry), Some(Part::Home));
        assert_eq!(layout.part_at(layout.center + vec2(0.0, -layout.ring), &geometry), Some(Part::CompassN));
        assert_eq!(layout.part_at(layout.center + vec2(layout.ring, 0.0), &geometry), Some(Part::CompassE));
    }

    #[test]
    fn pointer_area_for_drawn_cube_is_reserved_from_the_canvas() {
        let canvas = Rect::from_min_size(pos2(100.0, 40.0), vec2(1200.0, 800.0));
        let layout = Layout::new(canvas);
        assert!(Layout::blocks_canvas_pointer(canvas, layout.center));
        assert!(Layout::blocks_canvas_pointer(canvas, layout.pill.center()));
        assert!(!Layout::blocks_canvas_pointer(canvas, layout.center + vec2(0.0, layout.ring + 15.0)));
        assert!(!Layout::blocks_canvas_pointer(canvas, pos2(canvas.left() + 100.0, canvas.top() + 100.0)));
    }

    #[test]
    fn viewcube_clicks_reach_the_cube_not_the_drawing() {
        let (mut app, ctx) = app_and_ctx();
        app.session.set_camera(camera("top"));
        let l = Layout::new(canvas(&app));

        click(&mut app, &ctx, l.center, egui::PointerButton::Primary);
        assert_eq!(app.session.camera().view_name(), "TOP", "clicking the top face keeps/activates the top view");
        assert!(app.session.camera().view_dir().near(Vec3::new(0.0, 0.0, 1.0), 1e-6));
        assert!(app.session.pending_window.is_none());
        assert!(app.session.selection().is_empty());

        click(&mut app, &ctx, l.center, egui::PointerButton::Primary);
        assert_eq!(app.session.camera().view_name(), "TOP", "clicking the top face keeps the top view");

        for (point, preset, expected) in [
            (l.center + vec2(0.0, l.ring), "front", Vec3::new(0.0, -1.0, 0.0)),
            (l.center + vec2(0.0, -l.ring), "back", Vec3::new(0.0, 1.0, 0.0)),
            (l.center + vec2(-l.ring, 0.0), "left", Vec3::new(-1.0, 0.0, 0.0)),
            (l.center + vec2(l.ring, 0.0), "right", Vec3::new(1.0, 0.0, 0.0)),
        ] {
            click(&mut app, &ctx, point, egui::PointerButton::Primary);
            assert_eq!(app.session.camera().view_name(), preset.to_ascii_uppercase());
            assert!(app.session.camera().view_dir().near(expected, 1e-6), "{preset} compass vector");
        }

        click(&mut app, &ctx, l.home.center(), egui::PointerButton::Primary);
        assert_eq!(app.session.camera().view_name(), "SW ISO", "Home button sets SW ISO view");
        assert!(app.session.pending_window.is_none());
        assert!(app.session.selection().is_empty());

        let orbit_start = l.center + vec2(l.ring, 0.0);
        let orbit_mid = orbit_start + vec2(10.0, 6.0);
        let orbit_end = orbit_mid + vec2(10.0, 6.0);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(orbit_start)]);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: orbit_start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            }],
        );
        let before_orbit = app.session.camera();
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(orbit_mid)]);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(orbit_end)]);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: orbit_end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            }],
        );
        let after_orbit = app.session.camera();
        assert!(after_orbit.azimuth > before_orbit.azimuth, "dragging right advances azimuth");
        assert!(after_orbit.elevation < before_orbit.elevation, "dragging down lowers elevation");
        let expected_azimuth = 20.0 * std::f64::consts::PI / app.session.viewport_px.0;
        let expected_elevation = -12.0 * std::f64::consts::PI / app.session.viewport_px.1;
        assert!(((after_orbit.azimuth - before_orbit.azimuth) - expected_azimuth).abs() < 1e-8, "orbit applies incremental X motion once");
        assert!(((after_orbit.elevation - before_orbit.elevation) - expected_elevation).abs() < 1e-8, "orbit applies incremental Y motion once");

        // A click in the drawing still reaches the drawing.
        let empty = canvas(&app).center() + vec2(0.0, -300.0);
        click(&mut app, &ctx, empty, egui::PointerButton::Primary);
        assert!(app.canvas.selection_window.is_some(), "an empty-space click starts a screen-space selection window");
    }

    #[test]
    fn viewcube_does_not_submit_points_to_an_active_line_command() {
        let (mut app, ctx) = app_and_ctx();
        let layout = Layout::new(canvas(&app));
        app.start("line");
        let prompt_before = app.session.current_prompt().map(|prompt| prompt.message);
        assert!(prompt_before.is_some());

        click(&mut app, &ctx, layout.center + vec2(0.0, -layout.ring), egui::PointerButton::Primary);

        assert_eq!(app.session.current_prompt().map(|prompt| prompt.message), prompt_before);
        assert_eq!(app.session.running.as_ref().map(|running| running.id.as_str()), Some("line"));
        assert!(app.session.pending_window.is_none());
        assert!(app.session.selection().is_empty());
    }

    #[test]
    fn faces_edges_and_corners_activate_existing_view_commands() {
        let (mut app, _ctx) = app_and_ctx();
        for (face, expected) in [
            (CubeFace::XPositive, Vec3::new(1.0, 0.0, 0.0)),
            (CubeFace::XNegative, Vec3::new(-1.0, 0.0, 0.0)),
            (CubeFace::YPositive, Vec3::new(0.0, 1.0, 0.0)),
            (CubeFace::YNegative, Vec3::new(0.0, -1.0, 0.0)),
            (CubeFace::ZPositive, Vec3::new(0.0, 0.0, 1.0)),
            (CubeFace::ZNegative, Vec3::new(0.0, 0.0, -1.0)),
        ] {
            activate_part(&mut app, Part::Face(face));
            assert!(app.session.camera().view_dir().near(expected, 1e-6), "{face:?} face");
        }

        activate_part(&mut app, Part::Edge(CubeEdge::AlongX { y: -1, z: 1 }));
        assert!(app.session.camera().view_dir().near(Vec3::new(0.0, -1.0, 1.0).normalized(), 1e-6), "edge direction");
        activate_part(&mut app, Part::Corner(CubeCorner::At(1, -1, 1)));
        assert!(app.session.camera().view_dir().near(Vec3::new(1.0, -1.0, 1.0).normalized(), 1e-6), "corner direction");
    }

    #[test]
    fn cancel_and_focus_loss_stop_viewcube_dragging() {
        let (mut app, ctx) = app_and_ctx();
        let layout = Layout::new(canvas(&app));
        let start = layout.center + vec2(0.0, layout.ring);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            }],
        );
        let before_cancel = app.session.camera();
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::default() },
                egui::Event::PointerMoved(start + vec2(15.0, 10.0)),
            ],
        );
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(25.0, 20.0))]);
        assert_eq!(app.session.camera(), before_cancel, "Escape clears the active drag origin");

        frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            }],
        );
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            }],
        );
        let before_focus_loss = app.session.camera();
        frame_with_focus(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(10.0, 10.0))], false);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(20.0, 20.0))]);
        assert_eq!(app.session.camera(), before_focus_loss, "lost focus clears the active drag origin");
    }

    #[test]
    fn ucs_icon_and_wcs_pill_open_the_coordinate_system_menu() {
        let (mut app, ctx) = app_and_ctx();
        let pos_info = ucs_icon_pos(&app, canvas(&app));
        // Primary (left) click on UCS icon must NOT open menu; it is transparent to canvas
        click(&mut app, &ctx, pos_info.origin, egui::PointerButton::Primary);
        assert!(!menu_shown(&ctx), "UCS icon must not open menu on primary click");

        // Secondary (right) click on UCS icon opens menu
        click(&mut app, &ctx, pos_info.origin, egui::PointerButton::Secondary);
        assert!(menu_shown(&ctx), "UCS icon menu on secondary click");

        // Close menu before testing the WCS pill
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }],
        );
        frame(&mut app, &ctx, Vec::new());
        assert!(!menu_shown(&ctx), "menu closed after Escape");

        let l = Layout::new(canvas(&app));
        click(&mut app, &ctx, l.pill.center(), egui::PointerButton::Primary);
        assert!(menu_shown(&ctx), "WCS menu");
        assert!(app.session.pending_window.is_none());
    }

    #[test]
    fn ucs_icon_secondary_click_does_not_submit_enter_to_active_command() {
        let (mut app, ctx) = app_and_ctx();
        app.start("line");
        assert!(app.session.running.is_some(), "line command is running");

        let pos_info = ucs_icon_pos(&app, canvas(&app));
        click(&mut app, &ctx, pos_info.origin, egui::PointerButton::Secondary);

        assert!(app.session.running.is_some(), "line command is still active");
        assert_eq!(app.session.running.as_ref().map(|r| r.id.as_str()), Some("line"));
        assert!(menu_shown(&ctx), "UCS menu is shown");
    }

    #[test]
    fn ucs_icon_primary_click_is_transparent_and_submits_point_to_active_command() {
        let (mut app, ctx) = app_and_ctx();
        app.start("line");
        assert!(app.session.running.is_some(), "line command is running");
        let initial_prompt = app.session.current_prompt().map(|p| p.message);

        let pos_info = ucs_icon_pos(&app, canvas(&app));
        click(&mut app, &ctx, pos_info.origin, egui::PointerButton::Primary);

        assert!(!menu_shown(&ctx), "UCS menu is not shown on primary click");
        assert!(app.session.running.is_some(), "line command is still active");
        let next_prompt = app.session.current_prompt().map(|p| p.message);
        assert_ne!(initial_prompt, next_prompt, "primary click over UCS icon submitted point to active command");
    }

    #[test]
    fn ucs_icon_menu_position_remains_fixed_while_pointer_moves_and_options_receive_click() {
        let (mut app, ctx) = app_and_ctx();
        let pos_info = ucs_icon_pos(&app, canvas(&app));
        let click_pt = pos_info.origin;

        // 1. Right click on UCS icon opens the menu
        click(&mut app, &ctx, click_pt, egui::PointerButton::Secondary);
        assert!(menu_shown(&ctx), "UCS icon menu opened");
        let popup_id = egui::Id::new("ucs_icon_menu");
        let initial_rect = ctx.memory(|m| m.area_rect(popup_id)).expect("area_rect must exist");

        // 2 & 3. Release button and move pointer across several frames
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos2(click_pt.x + 20.0, click_pt.y + 10.0))]);
        let rect2 = ctx.memory(|m| m.area_rect(popup_id)).expect("area_rect must exist frame 2");
        assert_eq!(initial_rect, rect2, "Menu position must remain fixed after pointer move 1");

        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos2(click_pt.x + 50.0, click_pt.y + 30.0))]);
        let rect3 = ctx.memory(|m| m.area_rect(popup_id)).expect("area_rect must exist frame 3");
        assert_eq!(initial_rect, rect3, "Menu position must remain fixed after pointer move 2");

        // Moving outside icon bounds into menu area does NOT close menu
        assert!(menu_shown(&ctx), "Menu remains open while moving cursor inside/towards menu");

        // 4. Click an enabled option (e.g. "Mover origen")
        let item_click = initial_rect.min + vec2(40.0, 30.0);
        click(&mut app, &ctx, item_click, egui::PointerButton::Primary);

        // Verify the action executed: "ucs.origin" is running
        assert!(app.session.running.as_ref().is_some_and(|r| r.id == "ucs.origin"), "Mover origen was selected and started command");
        // Verify menu closed after selection
        assert!(!menu_shown(&ctx), "Menu closed after clicking an option");
    }

    #[test]
    fn ucs_icon_menu_closes_on_escape_and_on_click_outside_without_submitting_points() {
        let (mut app, ctx) = app_and_ctx();
        app.start("line");
        assert!(app.session.running.is_some(), "line is running");
        let prompt_before = app.session.current_prompt().map(|p| p.message);

        let pos_info = ucs_icon_pos(&app, canvas(&app));

        // 1. Open menu during active LINE command
        click(&mut app, &ctx, pos_info.origin, egui::PointerButton::Secondary);
        assert!(menu_shown(&ctx), "Menu is open during line command");

        // 2. Escape closes menu without cancelling active command
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }],
        );
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }],
        );
        assert!(!menu_shown(&ctx), "Menu closed after Escape");
        assert!(app.session.running.is_some(), "line command is still running after closing menu with Escape");
        assert_eq!(app.session.current_prompt().map(|p| p.message), prompt_before, "prompt unchanged");

        // 3. Open menu again
        click(&mut app, &ctx, pos_info.origin, egui::PointerButton::Secondary);
        assert!(menu_shown(&ctx), "Menu re-opened");

        // 4. Click outside menu on canvas (far from menu and icon)
        let canvas_center = canvas(&app).center();
        click(&mut app, &ctx, canvas_center, egui::PointerButton::Primary);

        // Verify menu closed AND click did not submit accidental point to LINE
        assert!(!menu_shown(&ctx), "Menu closed on click outside");
        assert!(app.session.running.is_some(), "line command is still active");
        assert_eq!(app.session.current_prompt().map(|p| p.message), prompt_before, "click outside dismissed menu without submitting a point to LINE");

        // 5. Subsequent right-click opens at new position
        let new_click_pt = pos_info.origin + vec2(15.0, 10.0);
        click(&mut app, &ctx, new_click_pt, egui::PointerButton::Secondary);
        assert!(menu_shown(&ctx), "Menu opened at new click position");
        let new_rect = ctx.memory(|m| m.area_rect(egui::Id::new("ucs_icon_menu"))).expect("new area_rect");
        assert_ne!(new_rect.min, pos_info.origin, "New opening uses the new click position");
    }

    #[test]
    fn ucs_icon_menu_works_identically_when_origin_is_off_screen() {
        let (mut app, ctx) = app_and_ctx();
        app.session.pan_step(10000.0, 10000.0, 1.0).unwrap();
        frame(&mut app, &ctx, Vec::new());

        let pos_info = ucs_icon_pos(&app, canvas(&app));
        assert!(!pos_info.is_at_origin, "UCS icon must use off-screen indicator position at lower-left corner");

        click(&mut app, &ctx, pos_info.origin, egui::PointerButton::Secondary);
        assert!(menu_shown(&ctx), "Menu opens for off-screen origin icon");
        let initial_rect = ctx.memory(|m| m.area_rect(egui::Id::new("ucs_icon_menu"))).expect("area_rect");

        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos_info.origin + vec2(30.0, -20.0))]);
        let rect2 = ctx.memory(|m| m.area_rect(egui::Id::new("ucs_icon_menu"))).expect("area_rect after move");
        assert_eq!(initial_rect, rect2, "Menu position remains fixed for off-screen icon");

        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }],
        );
        frame(&mut app, &ctx, Vec::new());
        assert!(!menu_shown(&ctx), "Menu closed on Escape");
    }

    #[test]
    fn ring_labels_and_tooltips_match_cube_faces_in_english_and_spanish() {
        crate::i18n::with_language("en", || {
            assert_eq!(CubeFace::YPositive.label(), "Back");
            assert_eq!(CubeFace::YNegative.label(), "Front");
            assert_eq!(CubeFace::XPositive.label(), "Right");
            assert_eq!(CubeFace::XNegative.label(), "Left");
            assert_eq!(CubeFace::ZPositive.label(), "Top");
            assert_eq!(CubeFace::ZNegative.label(), "Bottom");

            assert_eq!(Part::CompassN.ring_label(), Some("B".into()));
            assert_eq!(Part::CompassS.ring_label(), Some("F".into()));
            assert_eq!(Part::CompassE.ring_label(), Some("R".into()));
            assert_eq!(Part::CompassW.ring_label(), Some("L".into()));

            assert_eq!(Part::CompassN.tip(), "Back");
            assert_eq!(Part::CompassS.tip(), "Front");
            assert_eq!(Part::CompassE.tip(), "Right");
            assert_eq!(Part::CompassW.tip(), "Left");
        });

        crate::i18n::with_language("es", || {
            assert_eq!(CubeFace::YPositive.label(), "Posterior");
            assert_eq!(CubeFace::YNegative.label(), "Frontal");
            assert_eq!(CubeFace::XPositive.label(), "Derecha");
            assert_eq!(CubeFace::XNegative.label(), "Izquierda");
            assert_eq!(CubeFace::ZPositive.label(), "Superior");
            assert_eq!(CubeFace::ZNegative.label(), "Inferior");
            assert_eq!(CubeFace::ZPositive.face_abbreviation(), "S");
            assert_eq!(CubeFace::ZNegative.face_abbreviation(), "I");
            assert_eq!(CubeFace::XNegative.face_abbreviation(), "Iz");

            assert_eq!(Part::CompassN.ring_label(), Some("P".into()));
            assert_eq!(Part::CompassS.ring_label(), Some("F".into()));
            assert_eq!(Part::CompassE.ring_label(), Some("D".into()));
            assert_eq!(Part::CompassW.ring_label(), Some("I".into()));

            assert_eq!(Part::CompassN.tip(), "Posterior");
            assert_eq!(Part::CompassS.tip(), "Frontal");
            assert_eq!(Part::CompassE.tip(), "Derecha");
            assert_eq!(Part::CompassW.tip(), "Izquierda");
        });
    }

    #[test]
    fn ring_controls_correspond_to_correct_views() {
        let (mut app, _ctx) = app_and_ctx();
        activate_part(&mut app, Part::CompassN);
        assert!(app.session.camera().view_dir().near(Vec3::new(0.0, 1.0, 0.0), 1e-6), "CompassN activates Back view");
        activate_part(&mut app, Part::CompassS);
        assert!(app.session.camera().view_dir().near(Vec3::new(0.0, -1.0, 0.0), 1e-6), "CompassS activates Front view");
        activate_part(&mut app, Part::CompassE);
        assert!(app.session.camera().view_dir().near(Vec3::new(1.0, 0.0, 0.0), 1e-6), "CompassE activates Right view");
        activate_part(&mut app, Part::CompassW);
        assert!(app.session.camera().view_dir().near(Vec3::new(-1.0, 0.0, 0.0), 1e-6), "CompassW activates Left view");
    }

    #[test]
    fn test_viewcube_independent_regressions_and_preset_expectations() {
        let (mut app, ctx) = app_and_ctx();
        let l = Layout::new(canvas(&app));

        // 1. Presets: check expected face, signs, and center click does not invert
        let presets = [
            ("top", CubeFace::ZPositive, Vec3::new(0.0, 0.0, 1.0), "Superior (+Z)"),
            ("bottom", CubeFace::ZNegative, Vec3::new(0.0, 0.0, -1.0), "Inferior (-Z)"),
            ("front", CubeFace::YNegative, Vec3::new(0.0, -1.0, 0.0), "Frontal (-Y)"),
            ("back", CubeFace::YPositive, Vec3::new(0.0, 1.0, 0.0), "Posterior (+Y)"),
            ("right", CubeFace::XPositive, Vec3::new(1.0, 0.0, 0.0), "Derecha (+X)"),
            ("left", CubeFace::XNegative, Vec3::new(-1.0, 0.0, 0.0), "Izquierda (-X)"),
        ];

        for (preset, expected_face, expected_dir, desc) in presets {
            app.session.set_camera(camera(preset));
            let cam = app.session.camera();
            assert!(cam.view_dir().near(expected_dir, 1e-6), "{preset} ({desc}) view_dir must match expected direction");

            let geom = CubeGeometry::new(&l, cam);
            assert_eq!(geom.faces.len(), 1, "{preset} must show exactly 1 visible face");
            assert_eq!(geom.faces[0].face, expected_face, "{preset} visible face must be {desc}");
            assert_eq!(l.part_at(l.center, &geom), Some(Part::Face(expected_face)), "{preset} center hit must be {desc}");

            // Center click must maintain/activate the expected preset, never the opposite face
            click(&mut app, &ctx, l.center, egui::PointerButton::Primary);
            assert_eq!(
                app.session.camera().view_name(),
                preset.to_ascii_uppercase(),
                "clicking center in {preset} must remain in {preset}, never invert"
            );
            assert!(
                app.session.camera().view_dir().near(expected_dir, 1e-6),
                "camera direction must remain {expected_dir:?} after clicking center in {preset}"
            );
        }

        // 2. Isometric view (SW ISO)
        app.session.set_camera(camera("swiso"));
        let cam = app.session.camera();
        let geom = CubeGeometry::new(&l, cam);

        // Exactly the 3 faces oriented towards the observer: Left (-X), Front (-Y), Top (+Z)
        let visible_face_kinds: Vec<CubeFace> = geom.faces.iter().map(|f| f.face).collect();
        assert_eq!(visible_face_kinds.len(), 3, "isometric view must show exactly 3 faces");
        assert!(visible_face_kinds.contains(&CubeFace::XNegative), "SW ISO must show Left (-X)");
        assert!(visible_face_kinds.contains(&CubeFace::YNegative), "SW ISO must show Front (-Y)");
        assert!(visible_face_kinds.contains(&CubeFace::ZPositive), "SW ISO must show Top (+Z)");
        assert!(!visible_face_kinds.contains(&CubeFace::XPositive), "SW ISO must NOT show Right (+X)");
        assert!(!visible_face_kinds.contains(&CubeFace::YPositive), "SW ISO must NOT show Back (+Y)");
        assert!(!visible_face_kinds.contains(&CubeFace::ZNegative), "SW ISO must NOT show Bottom (-Z)");

        // Center of each visible face must detect that face
        for face in &geom.faces {
            let center = projected_center(*face);
            assert_eq!(l.part_at(center, &geom), Some(Part::Face(face.face)), "center of visible face {:?} must detect that face", face.face);
        }

        // Visible corner (-1, -1, 1) and silhouette corners must be detected
        let visible_corner = CubeCorner::At(-1, -1, 1);
        let pt_vis = geom.corners.iter().find(|c| c.corner == visible_corner).unwrap().point;
        assert_eq!(l.part_at(pt_vis, &geom), Some(Part::Corner(visible_corner)), "front-facing corner (-1, -1, 1) must be detected");

        let front_bottom_corner = CubeCorner::At(-1, -1, -1);
        let pt_fb = geom.corners.iter().find(|c| c.corner == front_bottom_corner).unwrap().point;
        assert_eq!(l.part_at(pt_fb, &geom), Some(Part::Corner(front_bottom_corner)), "corner (-1, -1, -1) on front/left faces must be detected");

        // Hidden corner (1, 1, -1) on the back MUST NOT be detected through the cube
        let hidden_corner = CubeCorner::At(1, 1, -1);
        let pt_hid = geom.corners.iter().find(|c| c.corner == hidden_corner).unwrap().point;
        assert_ne!(
            l.part_at(pt_hid, &geom),
            Some(Part::Corner(hidden_corner)),
            "hidden corner (1, 1, -1) on the back of the cube must NOT capture the click"
        );

        // 3. Arbitrary orientation and orbit
        let arb_cam = OrbitCamera { azimuth: 30.0f64.to_radians(), elevation: 20.0f64.to_radians(), ..Default::default() };
        let geom_arb = CubeGeometry::new(&l, arb_cam);
        for f in &geom_arb.faces {
            assert!(f.face.normal().dot(arb_cam.view_dir()) > 0.0);
            let center = projected_center(*f);
            assert_eq!(l.part_at(center, &geom_arb), Some(Part::Face(f.face)));
        }
    }

    #[test]
    fn viewcube_model_cache_debounces_from_last_edit_and_reuses_wireframe() {
        use cadcraft_doc::{Bounds3, Entity, EntityKind, Line};

        let mut doc = Drawing::default();
        let mut cache = ModelCache::default();
        let add_line = |doc: &mut Drawing, x| {
            let handle = doc.new_handle();
            doc.model.push(Entity::new(handle, EntityKind::Line(Line { a: Vec3::ZERO, b: Vec3::X * x })));
            handle
        };

        add_line(&mut doc, 1.0);
        assert_eq!(cache.update(&doc, &doc.model, 0.0, false), None);
        let initial = cache.wireframe.clone().unwrap();
        assert_eq!(initial.segments.len(), 1);
        assert_eq!(cache.update(&doc, &doc.model, 0.5, false), None);
        assert!(Arc::ptr_eq(cache.wireframe.as_ref().unwrap(), &initial));

        add_line(&mut doc, 2.0);
        assert!(cache.update(&doc, &doc.model, 1.0, false).is_some());
        let third = add_line(&mut doc, 3.0);
        assert!(cache.update(&doc, &doc.model, 1.25, false).is_some());
        assert!(cache.update(&doc, &doc.model, 1.599, false).is_some());
        assert!(Arc::ptr_eq(cache.wireframe.as_ref().unwrap(), &initial));
        assert_eq!(cache.update(&doc, &doc.model, 1.6, false), None);
        let updated = cache.wireframe.clone().unwrap();
        assert_eq!(updated.segments.len(), 3);
        assert_eq!(updated.bounds, Bounds3::new(Vec3::ZERO, Vec3::X * 3.0));

        doc.hidden_objects.insert(third);
        assert!(cache.update(&doc, &doc.model, 2.0, true).is_some());
        assert!(cache.update(&doc, &doc.model, 2.5, true).is_some());
        assert!(Arc::ptr_eq(cache.wireframe.as_ref().unwrap(), &updated));
        assert_eq!(cache.update(&doc, &doc.model, 2.5, false), None);
        assert_eq!(cache.wireframe.as_ref().unwrap().segments.len(), 2);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_large_viewcube_model_is_prepared_off_the_ui_thread() {
        let mut session = cadcraft_engine::Session::new();
        let h = session.execute("solid.cylinder", &json!({"center": [0, 0, 0], "radius": 3, "height": 5})).unwrap()["handle"].clone();
        session
            .execute("arrayrect", &json!({"handles": [h], "rows": 35, "cols": 40, "rowSpacing": 10, "colSpacing": 10, "associative": false}))
            .unwrap();
        let doc = session.doc().unwrap();
        let mut cache = ModelCache::default();
        assert!(cache.update(doc, &doc.model, 0.0, false).is_some(), "built inside the frame");
        assert!(cache.wireframe.is_none());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while cache.update(doc, &doc.model, 1.0, false).is_some() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(cache.wireframe.is_some(), "the model never arrived");
    }

    #[test]
    fn test_viewcube_miniature_model_toggle_command() {
        let (mut app, _) = app_and_ctx();
        assert!(app.ui.show_viewcube_model, "ViewCube miniature model must be enabled by default");
        let _ = app.run("ui.toggle.viewcube_model", json!({"on": false}));
        assert!(!app.ui.show_viewcube_model, "Command must turn off ViewCube miniature model");
        let _ = app.run("ui.toggle.viewcube_model", json!({"on": true}));
        assert!(app.ui.show_viewcube_model, "Command must turn on ViewCube miniature model");
        let _ = app.run("ui.toggle.viewcube_model", json!({}));
        assert!(!app.ui.show_viewcube_model, "No param must toggle ViewCube miniature model");
    }

    #[test]
    fn test_viewcube_back_faces_computed() {
        let l = Layout::new(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        let camera = OrbitCamera::plan(Vec3::ZERO, 100.0);
        let geom = CubeGeometry::new(&l, camera);
        // Top view: 1 front face (Top), 5 back faces
        assert_eq!(geom.faces.len(), 1);
        assert_eq!(geom.back_faces.len(), 5);
        assert_eq!(geom.faces[0].face, CubeFace::ZPositive);
    }
}
