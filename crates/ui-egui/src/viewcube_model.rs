//! Extract and normalize the live drawing preview inside the ViewCube.
//!
//! The miniature reads evaluated solid faces from the drawing and rasterizes
//! them at its own small resolution, independently of the canvas framebuffer.

use std::collections::BTreeMap;

use cadcraft_doc::{BooleanKind, Bounds3, Drawing, Entity, EntityKind, EntityStore, FeatureOp, Handle, Prim, Solid3d};
use cadcraft_geom::{OrbitCamera, Segment, Vec2, Vec3};

/// Maximum segments extracted for the miniature wireframe to preserve UI responsiveness.
pub const MAX_WIREFRAME_SEGMENTS: usize = 1500;

/// Proportion of the cube extent occupied by the miniature model (~75%).
pub const CUBE_FILL_RATIO: f64 = 0.75;

const MAX_SOLID_FACES: usize = 4096;
const MAX_PIXEL_TESTS: usize = 500_000;
const PREVIEW_SIZE: usize = 72;
const MAX_CONTAINMENT_SOLIDS: usize = 64;

/// A 3D line segment in wireframe model space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WireSegment {
    pub a: Vec3,
    pub b: Vec3,
}

impl WireSegment {
    #[inline]
    pub const fn new(a: Vec3, b: Vec3) -> Self {
        Self { a, b }
    }

    #[inline]
    pub fn length_sq(&self) -> f64 {
        let dx = self.b.x - self.a.x;
        let dy = self.b.y - self.a.y;
        let dz = self.b.z - self.a.z;
        dx * dx + dy * dy + dz * dz
    }

    #[inline]
    pub fn length(&self) -> f64 {
        self.length_sq().sqrt()
    }
}

/// Normalized drawing segments and references to evaluated solids for the ViewCube.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewCubeWireframe {
    /// Segments normalized into cube coordinate space `[-1.0, 1.0]^3`.
    ///
    /// For 3D models, segments are centered around the origin and scale to occupy `~75%`
    /// of the cube volume (spanning roughly `[-0.75, 0.75]^3`).
    ///
    /// For 2D models, segments are centered around the origin on the XY plane (`z = 0.0`),
    /// scaled uniformly to occupy `~75%` of the XY cube extent.
    pub segments: Vec<WireSegment>,
    /// The true 3D bounding box of the extracted geometry in world coordinates (WCS).
    pub bounds: Bounds3,
    /// Whether the model was classified as 2D (flat model centered on the XY plane at `z = 0.0`).
    pub is_2d: bool,
    filled_solids: Vec<Handle>,
    transparent_exteriors: BTreeMap<Handle, Bounds3>,
    pub(crate) filled_outlines: Vec<WireSegment>,
}

impl ViewCubeWireframe {
    /// Build the miniature model from visible model space entities.
    pub fn build(doc: &Drawing, store: &EntityStore) -> Self {
        let mut raw_segments = Vec::new();
        let mut filled_solids = Vec::new();
        let mut filled_outlines = Vec::new();
        let mut remaining_faces = MAX_SOLID_FACES;
        let mut bounds = Bounds3::EMPTY;

        for entity in store.iter() {
            if !doc.is_visible(entity) {
                continue;
            }
            if let EntityKind::Solid3d(solid) = &entity.kind
                && !solid.faces.is_empty()
                && solid.faces.len() <= remaining_faces
                && solid.bbox.is_finite()
            {
                remaining_faces -= solid.faces.len();
                filled_solids.push(entity.handle);
                bounds.add_point(solid.bbox.min);
                bounds.add_point(solid.bbox.max);
                let before = filled_outlines.len();
                solid_edges(solid, &mut filled_outlines);
                if filled_outlines.len() == before && filled_outlines.len() + 12 <= MAX_WIREFRAME_SEGMENTS {
                    // No crease or boundary edges (e.g. a fully smooth sphere):
                    // keep the bounding-box outline as a last-resort fallback.
                    add_bbox_edges(solid.bbox, &mut filled_outlines);
                }
            } else {
                extract_entity_segments(entity, &mut raw_segments);
            }
        }

        if raw_segments.is_empty() && filled_outlines.is_empty() {
            return Self::default();
        }

        // Include all extracted points in the bounds before capping the wire buffer.
        for seg in &raw_segments {
            bounds.add_point(seg.a);
            bounds.add_point(seg.b);
        }

        if bounds.is_empty() || !bounds.size().is_finite() {
            return Self::default();
        }

        // If there are more segments than the limit, keep the longest ones.
        if raw_segments.len() > MAX_WIREFRAME_SEGMENTS {
            raw_segments.sort_by(|s1, s2| s2.length_sq().total_cmp(&s1.length_sq()));
            raw_segments.truncate(MAX_WIREFRAME_SEGMENTS);
        }

        let dx = (bounds.max.x - bounds.min.x).max(0.0);
        let dy = (bounds.max.y - bounds.min.y).max(0.0);
        let dz = (bounds.max.z - bounds.min.z).max(0.0);
        let max_xy = dx.max(dy);

        // Classify as 2D if Z extent is negligible compared to XY extent or near zero.
        let is_2d = filled_solids.is_empty() && (dz <= 1e-4 || (max_xy > 1e-6 && (dz / max_xy) < 0.01));

        // Cube coordinates are [-1, 1], so full width is 2.0.
        // 75% of the cube width is 2.0 * 0.75 = 1.5 (span [-0.75, 0.75]).
        let target_span = 2.0 * CUBE_FILL_RATIO;

        let mut segments = Vec::with_capacity(raw_segments.len());

        if is_2d {
            let max_dim = if max_xy > 1e-6 { max_xy } else { 1.0 };
            let scale = target_span / max_dim;
            let center_x = bounds.min.x + dx * 0.5;
            let center_y = bounds.min.y + dy * 0.5;
            let bottom_z = 0.0; // Centered at origin of the cube [-1, 1]

            for seg in raw_segments {
                let a = Vec3::new((seg.a.x - center_x) * scale, (seg.a.y - center_y) * scale, bottom_z);
                let b = Vec3::new((seg.b.x - center_x) * scale, (seg.b.y - center_y) * scale, bottom_z);
                segments.push(WireSegment::new(a, b));
            }
        } else {
            let max_dim = dx.max(dy).max(dz);
            let max_dim = if max_dim > 1e-6 { max_dim } else { 1.0 };
            let scale = target_span / max_dim;
            let center = bounds.min + bounds.size() * 0.5;

            for seg in &mut filled_outlines {
                seg.a = (seg.a - center) * scale;
                seg.b = (seg.b - center) * scale;
            }
            for seg in raw_segments {
                let a = (seg.a - center) * scale;
                let b = (seg.b - center) * scale;
                segments.push(WireSegment::new(a, b));
            }
        }

        let transparent_exteriors = transparent_exteriors(doc, &filled_solids);
        Self { segments, bounds, is_2d, filled_solids, transparent_exteriors, filled_outlines }
    }

    /// Rasterize the evaluated faces into a small depth-tested texture.
    /// The drawing remains the source of the faces and effective colours.
    pub(crate) fn solid_image(
        &self,
        doc: &Drawing,
        camera: OrbitCamera,
        mode: crate::canvas::Visual3dMode,
        manual: Option<Handle>,
    ) -> Option<egui::ColorImage> {
        use crate::canvas::{Visual3dMode, face_shade, shade_rgb};
        if self.filled_solids.is_empty() {
            return None;
        }
        let mode = if mode == Visual3dMode::Wireframe { Visual3dMode::Shaded } else { mode };
        let size = self.bounds.size();
        let center = self.bounds.min + size * 0.5;
        let scale = (2.0 * CUBE_FILL_RATIO) / size.x.max(size.y).max(size.z).max(1e-6);
        let right = camera.right_dir();
        let up = camera.up_dir();
        let front = camera.view_dir();
        let light = Vec3::new(0.5, 0.5, 0.707).normalized();
        let project_normalized = |p: Vec3| {
            let half = PREVIEW_SIZE as f64 * 0.5;
            let radius = PREVIEW_SIZE as f64 / 3.0;
            Vec3::new(half + p.dot(right) * radius, half - p.dot(up) * radius, p.dot(front))
        };
        let project = |point: Vec3| project_normalized((point - center) * scale);

        let mut remaining_tests = MAX_PIXEL_TESTS;
        let mut raster = PreviewRaster::new(PREVIEW_SIZE, PREVIEW_SIZE);
        let mut exterior = (!self.transparent_exteriors.is_empty() || manual.is_some_and(|handle| self.filled_solids.contains(&handle)))
            .then(|| PreviewRaster::new(PREVIEW_SIZE, PREVIEW_SIZE));
        for &handle in &self.filled_solids {
            let Some(entity) = doc.entity(handle) else { continue };
            let EntityKind::Solid3d(solid) = &entity.kind else { continue };
            let layer = doc.layer(&entity.common.layer).map_or(cadcraft_color::Color::WHITE, |layer| layer.color);
            let cadcraft_color::Rgb(r, g, b) = entity.common.color.resolve(layer, cadcraft_color::Color::WHITE);
            let outer_bounds = self.transparent_exteriors.get(&handle).copied();
            for face in &solid.faces {
                let target = if outer_bounds.map_or(manual == Some(handle), |bounds| on_box_boundary(bounds, face.corners)) {
                    exterior.as_mut().unwrap_or(&mut raster)
                } else {
                    &mut raster
                };
                let corners = face.corners.map(project);
                for indices in [[0, 1, 2], [0, 2, 3]] {
                    let points = indices.map(|i| face.corners[i]);
                    let [first, second, third] = points;
                    let normal = (second - first).cross(third - first).normalized();
                    let [r, g, b] = shade_rgb([r, g, b], face_shade(light, normal, mode), mode);
                    target.triangle(indices.map(|i| corners[i]), egui::Color32::from_rgb(r, g, b), &mut remaining_tests)?;
                }
            }
        }
        let wire_color = egui::Color32::from_rgba_unmultiplied(0x38, 0x82, 0xd8, 220);
        for segment in &self.segments {
            raster.line(project_normalized(segment.a), project_normalized(segment.b), wire_color);
        }
        if let Some(exterior) = exterior {
            raster.overlay_exterior(&exterior);
        }
        Some(egui::ColorImage::new([PREVIEW_SIZE; 2], raster.pixels))
    }
}

// Recognize closed interiors from exact primitive recipes. In particular, a box
// is convex, so checking an exact inner primitive's bounds proves containment.
fn transparent_exteriors(doc: &Drawing, handles: &[Handle]) -> BTreeMap<Handle, Bounds3> {
    let solids: Vec<_> = handles
        .iter()
        .filter_map(|&handle| match &doc.entity(handle)?.kind {
            EntityKind::Solid3d(solid) => Some((handle, solid)),
            _ => None,
        })
        .collect();
    solids
        .iter()
        .filter_map(|&(handle, solid)| {
            if let Some(bounds) = enclosed_box_cavity(solid) {
                return Some((handle, bounds));
            }
            if solids.len() > MAX_CONTAINMENT_SOLIDS {
                return None;
            }
            let [feature] = solid.recipe.features.as_slice() else { return None };
            let bounds = box_bounds(&feature.op)?;
            solids
                .iter()
                .any(|&(other, inner)| other != handle && primitive_extent(inner).is_some_and(|extent| strictly_contains(bounds, extent)))
                .then_some((handle, bounds))
        })
        .collect()
}

fn box_bounds(op: &FeatureOp) -> Option<Bounds3> {
    let FeatureOp::Box { origin, size } = *op else { return None };
    (size.x > 0.0 && size.y > 0.0 && size.z > 0.0).then(|| Bounds3::new(origin, origin + size)).filter(|b| b.is_finite())
}

fn primitive_extent(solid: &Solid3d) -> Option<Bounds3> {
    let [feature] = solid.recipe.features.as_slice() else { return None };
    if let FeatureOp::Sphere { center, radius } = feature.op {
        let extent = Vec3::new(radius, radius, radius);
        return (radius > 0.0).then(|| Bounds3::new(center - extent, center + extent)).filter(|b| b.is_finite());
    }
    box_bounds(&feature.op)
}

fn enclosed_box_cavity(solid: &Solid3d) -> Option<Bounds3> {
    let [stock, tool, cut] = solid.recipe.features.as_slice() else { return None };
    let FeatureOp::Boolean { kind: BooleanKind::Difference, target_id, tool_id, .. } = cut.op else { return None };
    if target_id != stock.id || tool_id != tool.id {
        return None;
    }
    let outer = box_bounds(&stock.op)?;
    strictly_contains(outer, box_bounds(&tool.op)?).then_some(outer)
}

fn strictly_contains(outer: Bounds3, inner: Bounds3) -> bool {
    let size = outer.size();
    let margin = size.x.max(size.y).max(size.z) * 1e-8;
    let low = inner.min - outer.min;
    let high = outer.max - inner.max;
    [low.x, low.y, low.z, high.x, high.y, high.z].into_iter().all(|distance| distance > margin)
}

fn on_box_boundary(bounds: Bounds3, corners: [Vec3; 4]) -> bool {
    let size = bounds.size();
    let margin = size.x.max(size.y).max(size.z) * 1e-9;
    [(Vec3::X, bounds.min.x, bounds.max.x), (Vec3::Y, bounds.min.y, bounds.max.y), (Vec3::Z, bounds.min.z, bounds.max.z)]
        .into_iter()
        .any(|(axis, low, high)| [low, high].into_iter().any(|side| corners.iter().all(|corner| (corner.dot(axis) - side).abs() <= margin)))
}

/// Z-buffered software rasterizer shared by the ViewCube miniature and the
/// headless MCP `ui.render` path. Pixels are `egui::Color32`; `depth` keeps the
/// largest view-direction coordinate per pixel (nearest sample wins).
pub(crate) struct PreviewRaster {
    pub(crate) pixels: Vec<egui::Color32>,
    pub(crate) depth: Vec<f64>,
    width: usize,
    height: usize,
}

impl PreviewRaster {
    pub(crate) fn new(width: usize, height: usize) -> Self {
        Self { pixels: vec![egui::Color32::TRANSPARENT; width * height], depth: vec![f64::NEG_INFINITY; width * height], width, height }
    }

    pub(crate) fn line(&mut self, a: Vec3, b: Vec3, color: egui::Color32) {
        if !a.is_finite() || !b.is_finite() {
            return;
        }
        let delta = b - a;
        let steps = delta.x.abs().max(delta.y.abs()).ceil().clamp(1.0, self.width.max(self.height) as f64) as usize;
        for i in 0..=steps {
            let p = a + delta * (i as f64 / steps as f64);
            if p.x < 0.0 || p.x >= self.width as f64 || p.y < 0.0 || p.y >= self.height as f64 {
                continue;
            }
            let index = p.y as usize * self.width + p.x as usize;
            if p.z >= self.depth[index] - 1e-8 {
                self.depth[index] = p.z;
                self.pixels[index] = color;
            }
        }
    }

    pub(crate) fn overlay_exterior(&mut self, exterior: &Self) {
        for (index, &front) in exterior.depth.iter().enumerate() {
            if front <= self.depth[index] {
                continue;
            }
            let (x, y) = (index % self.width, index / self.width);
            let edge = x == 0
                || y == 0
                || x + 1 == self.width
                || y + 1 == self.height
                || [index.wrapping_sub(1), index + 1, index.wrapping_sub(self.width), index + self.width]
                    .into_iter()
                    .any(|i| i >= exterior.depth.len() || !exterior.depth[i].is_finite());
            let alpha = if edge { 215 } else { 96 };
            let front = exterior.pixels[index];
            let front = egui::Color32::from_rgba_unmultiplied(front.r(), front.g(), front.b(), alpha);
            let back = self.pixels[index];
            let blend = |fg, bg| u8::saturating_add(fg, (u16::from(bg) * (255 - u16::from(alpha)) / 255) as u8);
            self.pixels[index] = egui::Color32::from_rgba_premultiplied(
                blend(front.r(), back.r()),
                blend(front.g(), back.g()),
                blend(front.b(), back.b()),
                blend(front.a(), back.a()),
            );
        }
    }

    pub(crate) fn triangle(&mut self, [a, b, c]: [Vec3; 3], color: egui::Color32, remaining_tests: &mut usize) -> Option<()> {
        let edge = |p: Vec3, q: Vec3, x: f64, y: f64| (q.x - p.x) * (y - p.y) - (q.y - p.y) * (x - p.x);
        let area = edge(a, b, c.x, c.y);
        if !area.is_finite() || area.abs() < 1e-10 || ![a, b, c].iter().all(|p| p.is_finite()) {
            return Some(());
        }
        let inverse_area = area.recip();
        let range = |a: f64, b: f64, c: f64, max: f64| {
            let lo = a.min(b).min(c).floor().clamp(0.0, max) as usize;
            let hi = a.max(b).max(c).ceil().clamp(0.0, max) as usize;
            lo..hi
        };
        let xs = range(a.x, b.x, c.x, self.width as f64);
        let ys = range(a.y, b.y, c.y, self.height as f64);
        *remaining_tests = remaining_tests.checked_sub(xs.len() * ys.len())?;
        for y in ys {
            for x in xs.clone() {
                let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                let weights = [edge(b, c, px, py) * inverse_area, edge(c, a, px, py) * inverse_area, edge(a, b, px, py) * inverse_area];
                if weights.iter().any(|w| *w < -1e-8) {
                    continue;
                }
                let z = a.z * weights[0] + b.z * weights[1] + c.z * weights[2];
                let index = y * self.width + x;
                // Early-z test: skip pixels that are already covered by a closer triangle.
                if z <= self.depth[index] {
                    continue;
                }
                self.depth[index] = z;
                self.pixels[index] = color;
            }
        }
        Some(())
    }
}

/// Lift a 2D point with elevation and extrusion into 3D WCS coordinates.
fn lift_to_wcs(p: Vec2, elevation: f64, extrusion: Vec3) -> Vec3 {
    if extrusion.near(Vec3::Z, 1e-9) && elevation.abs() < 1e-9 {
        Vec3::new(p.x, p.y, 0.0)
    } else {
        let mat = cadcraft_geom::Mat4::ocs(extrusion);
        mat.apply(Vec3::new(p.x, p.y, elevation))
    }
}

/// Extract 3D wireframe segments for a single entity.
fn extract_entity_segments(entity: &Entity, out: &mut Vec<WireSegment>) {
    match &entity.kind {
        EntityKind::Line(l) => {
            if !l.a.near(l.b, 1e-12) {
                out.push(WireSegment::new(l.a, l.b));
            }
        }
        EntityKind::Polyline3d(pl) => {
            let pts = pl.path_3d();
            for w in pts.windows(2) {
                if let (Some(&a), Some(&b)) = (w.first(), w.get(1))
                    && !a.near(b, 1e-12)
                {
                    out.push(WireSegment::new(a, b));
                }
            }
        }
        EntityKind::Face3d(f) => {
            let c = &f.corners;
            let pairs = [(c[0], c[1]), (c[1], c[2]), (c[2], c[3]), (c[3], c[0])];
            for (a, b) in pairs {
                if !a.near(b, 1e-12) {
                    out.push(WireSegment::new(a, b));
                }
            }
        }
        EntityKind::Solid3d(s) => {
            let before = out.len();
            if !s.faces.is_empty() {
                solid_edges(s, out);
            }
            if out.len() == before && !s.bbox.is_empty() {
                add_bbox_edges(s.bbox, out);
            }
        }
        EntityKind::Circle(c) => {
            let pts = c.sample_points_3d(entity.common.extrusion, 16);
            for w in pts.windows(2) {
                if let (Some(&a), Some(&b)) = (w.first(), w.get(1))
                    && !a.near(b, 1e-12)
                {
                    out.push(WireSegment::new(a, b));
                }
            }
            if let (Some(&first), Some(&last)) = (pts.first(), pts.last())
                && !first.near(last, 1e-12)
            {
                out.push(WireSegment::new(last, first));
            }
        }
        EntityKind::Arc(a) => {
            sample_arc_3d(a, entity.common.extrusion, 10, out);
        }
        EntityKind::Ellipse(el) => {
            sample_ellipse_3d(el, entity.common.extrusion, 16, out);
        }
        EntityKind::Spline(sp) => {
            sample_spline_3d(sp, entity.common.extrusion, out);
        }
        EntityKind::Helix(h) => {
            let sp = h.spline();
            sample_spline_3d(&sp, entity.common.extrusion, out);
        }
        EntityKind::Point(p) => {
            // A point represented as a tiny zero-length wire segment to track bounds and location.
            out.push(WireSegment::new(p.p, p.p));
        }
        EntityKind::LwPolyline(pl) => {
            let elevation = pl.elevation;
            let extrusion = entity.common.extrusion;
            for prim in entity.kind.prims() {
                if let Prim::Seg(seg) = prim {
                    match seg {
                        Segment::Line(l) => {
                            let p1 = lift_to_wcs(l.a, elevation, extrusion);
                            let p2 = lift_to_wcs(l.b, elevation, extrusion);
                            if !p1.near(p2, 1e-12) {
                                out.push(WireSegment::new(p1, p2));
                            }
                        }
                        Segment::Arc { arc, ccw } => {
                            tessellate_arc_to_wcs(arc, ccw, elevation, extrusion, 8, out);
                        }
                    }
                }
            }
        }
        // Discard infinite lines, fills, text, dimensions, hatches, blocks, etc.
        EntityKind::Ray(_)
        | EntityKind::XLine(_)
        | EntityKind::Solid(_)
        | EntityKind::Trace(_)
        | EntityKind::Hatch(_)
        | EntityKind::Text(_)
        | EntityKind::MText(_)
        | EntityKind::Dimension(_)
        | EntityKind::Leader(_)
        | EntityKind::MLeader(_)
        | EntityKind::AttDef(_)
        | EntityKind::Insert(_)
        | EntityKind::Viewport(_)
        | EntityKind::Image(_)
        | EntityKind::Wipeout(_)
        | EntityKind::Table(_)
        | EntityKind::Tolerance(_)
        | EntityKind::Region(_)
        | EntityKind::MLine(_)
        | EntityKind::Unknown(_) => {}
    }
}

/// Real wireframe edges of a tessellated solid: boundary edges (a single
/// adjacent face) and crease edges whose dihedral angle exceeds 30°, so the
/// smooth tessellation of curved faces does not flood the miniature. Uses the
/// cached `solid.faces`; no kernel access and no re-tessellation.
pub(crate) fn solid_edges(solid: &Solid3d, out: &mut Vec<WireSegment>) {
    const CREASE_DOT: f64 = 0.866_025_403_784_438_6; // cos(30°), same heuristic as the canvas
    let quantize = |v: Vec3| ((v.x * 10000.0).round() as i64, (v.y * 10000.0).round() as i64, (v.z * 10000.0).round() as i64);
    // Quantized edge -> (original a, original b, first normal, second normal, face count).
    // HashMap is faster than BTreeMap here since we don't need ordering.
    let mut edges: std::collections::HashMap<((i64, i64, i64), (i64, i64, i64)), (Vec3, Vec3, Vec3, Option<Vec3>, u8)> =
        std::collections::HashMap::new();
    for face in &solid.faces {
        let c = &face.corners;
        let normal = (c[1] - c[0]).cross(c[2] - c[0]);
        if normal.len() < 1e-12 {
            continue; // degenerate face: no orientation contribution
        }
        let normal = normal.normalized();
        for (a, b) in [(c[0], c[1]), (c[1], c[2]), (c[2], c[3]), (c[3], c[0])] {
            if a.near(b, 1e-12) {
                continue;
            }
            let (qa, qb) = (quantize(a), quantize(b));
            let key = if qa <= qb { (qa, qb) } else { (qb, qa) };
            edges
                .entry(key)
                .and_modify(|e| {
                    e.4 = e.4.saturating_add(1);
                    if e.3.is_none() {
                        e.3 = Some(normal);
                    }
                })
                .or_insert((a, b, normal, None, 1));
        }
    }
    for (_, (a, b, n1, n2, count)) in edges {
        if out.len() >= MAX_WIREFRAME_SEGMENTS {
            break;
        }
        let keep = count == 1 || count > 2 || n2.is_none_or(|n| n1.dot(n) < CREASE_DOT);
        if keep {
            out.push(WireSegment::new(a, b));
        }
    }
}

/// Add the 12 wireframe edges of an axis-aligned bounding box.
fn add_bbox_edges(bbox: Bounds3, out: &mut Vec<WireSegment>) {
    let (min, max) = (bbox.min, bbox.max);
    // 4 edges along X
    out.push(WireSegment::new(Vec3::new(min.x, min.y, min.z), Vec3::new(max.x, min.y, min.z)));
    out.push(WireSegment::new(Vec3::new(min.x, max.y, min.z), Vec3::new(max.x, max.y, min.z)));
    out.push(WireSegment::new(Vec3::new(min.x, min.y, max.z), Vec3::new(max.x, min.y, max.z)));
    out.push(WireSegment::new(Vec3::new(min.x, max.y, max.z), Vec3::new(max.x, max.y, max.z)));

    // 4 edges along Y
    out.push(WireSegment::new(Vec3::new(min.x, min.y, min.z), Vec3::new(min.x, max.y, min.z)));
    out.push(WireSegment::new(Vec3::new(max.x, min.y, min.z), Vec3::new(max.x, max.y, min.z)));
    out.push(WireSegment::new(Vec3::new(min.x, min.y, max.z), Vec3::new(min.x, max.y, max.z)));
    out.push(WireSegment::new(Vec3::new(max.x, min.y, max.z), Vec3::new(max.x, max.y, max.z)));

    // 4 edges along Z
    out.push(WireSegment::new(Vec3::new(min.x, min.y, min.z), Vec3::new(min.x, min.y, max.z)));
    out.push(WireSegment::new(Vec3::new(max.x, min.y, min.z), Vec3::new(max.x, min.y, max.z)));
    out.push(WireSegment::new(Vec3::new(min.x, max.y, min.z), Vec3::new(min.x, max.y, max.z)));
    out.push(WireSegment::new(Vec3::new(max.x, max.y, min.z), Vec3::new(max.x, max.y, max.z)));
}

/// Discretize an arc in 3D.
fn sample_arc_3d(a: &cadcraft_doc::Arc, extrusion: Vec3, count: usize, out: &mut Vec<WireSegment>) {
    let sweep = if a.end >= a.start { a.end - a.start } else { a.end - a.start + std::f64::consts::TAU };
    let n = count.max(4);
    let step = sweep / n as f64;
    let mat = if extrusion.near(Vec3::Z, 1e-9) { None } else { Some(cadcraft_geom::Mat4::ocs(extrusion)) };

    let mut prev: Option<Vec3> = None;
    for i in 0..=n {
        let theta = a.start + step * i as f64;
        let local = Vec3::new(a.center.x + a.radius * theta.cos(), a.center.y + a.radius * theta.sin(), a.center.z);
        let pt = mat.map_or(local, |m| m.apply(local));
        if let Some(p0) = prev
            && !p0.near(pt, 1e-12)
        {
            out.push(WireSegment::new(p0, pt));
        }
        prev = Some(pt);
    }
}

/// Discretize an ellipse in 3D.
fn sample_ellipse_3d(el: &cadcraft_doc::Ellipse, extrusion: Vec3, count: usize, out: &mut Vec<WireSegment>) {
    let minor_len = el.major.len() * el.ratio;
    let normal = if extrusion.near(Vec3::ZERO, 1e-9) { Vec3::Z } else { extrusion.normalized() };
    let major_len = el.major.len();
    let major_unit = if major_len > 1e-9 { el.major / major_len } else { Vec3::X };
    let minor_unit = normal.cross(major_unit).normalized();
    let sweep = if el.end >= el.start { el.end - el.start } else { el.end - el.start + std::f64::consts::TAU };
    let n = count.max(6);
    let step = sweep / n as f64;

    let mut prev: Option<Vec3> = None;
    for i in 0..=n {
        let t = el.start + step * i as f64;
        let pt = el.center + el.major * t.cos() + minor_unit * (minor_len * t.sin());
        if let Some(p0) = prev
            && !p0.near(pt, 1e-12)
        {
            out.push(WireSegment::new(p0, pt));
        }
        prev = Some(pt);
    }
}

/// Discretize a spline in 3D. DXF SPLINE control points are WCS, so the 3D samples are used
/// as they are (no OCS lift, no hardcoded z = 0).
fn sample_spline_3d(sp: &cadcraft_geom::Spline, _extrusion: Vec3, out: &mut Vec<WireSegment>) {
    let pts = sp.tessellate3(0.05);
    if pts.len() >= 2 {
        let mut prev: Option<Vec3> = None;
        for p in pts {
            if let Some(p0) = prev
                && !p0.near(p, 1e-12)
            {
                out.push(WireSegment::new(p0, p));
            }
            prev = Some(p);
        }
    } else if sp.control.len() >= 2 {
        for w in sp.control.windows(2) {
            if let (Some(&a), Some(&b)) = (w.first(), w.get(1))
                && !a.near(b, 1e-12)
            {
                out.push(WireSegment::new(a, b));
            }
        }
    }
}

/// Tessellate a 2D arc segment lifted to WCS.
fn tessellate_arc_to_wcs(arc: cadcraft_geom::Arc, ccw: bool, elevation: f64, extrusion: Vec3, count: usize, out: &mut Vec<WireSegment>) {
    let sweep = if ccw {
        if arc.end >= arc.start { arc.end - arc.start } else { arc.end - arc.start + std::f64::consts::TAU }
    } else if arc.start >= arc.end {
        arc.start - arc.end
    } else {
        arc.start - arc.end + std::f64::consts::TAU
    };
    let n = count.max(4);
    let step = sweep / n as f64;
    let dir = if ccw { 1.0 } else { -1.0 };

    let mut prev: Option<Vec3> = None;
    for i in 0..=n {
        let t = arc.start + dir * step * i as f64;
        let local = Vec2::new(arc.center.x + arc.radius * t.cos(), arc.center.y + arc.radius * t.sin());
        let pt3 = lift_to_wcs(local, elevation, extrusion);
        if let Some(p0) = prev
            && !p0.near(pt3, 1e-12)
        {
            out.push(WireSegment::new(p0, pt3));
        }
        prev = Some(pt3);
    }
}

/// Project a normalized wireframe segment from cube coordinates `[-1, 1]^3` to 2D screen coordinates.
///
/// `camera`: The active ViewCube camera.
/// `cube_radius`: Radius of the cube in pixels.
/// `center`: Screen centre of the ViewCube.
#[inline]
pub fn project_segment_to_screen(seg: &WireSegment, camera: &OrbitCamera, cube_radius: f64, center: (f32, f32)) -> ((f32, f32), (f32, f32)) {
    let pa = seg.a * cube_radius;
    let pb = seg.b * cube_radius;

    let sa_x = pa.dot(camera.right_dir()) as f32;
    let sa_y = pa.dot(camera.up_dir()) as f32;
    let sb_x = pb.dot(camera.right_dir()) as f32;
    let sb_y = pb.dot(camera.up_dir()) as f32;

    ((center.0 + sa_x, center.1 - sa_y), (center.0 + sb_x, center.1 - sb_y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadcraft_doc::solid3d::{Recipe, Solid3d};
    use cadcraft_doc::{Drawing, Handle, Layer, Line, LwPolyline, RayLine};
    use cadcraft_geom::PolyVertex;

    #[test]
    fn solid_preview_uses_evaluated_geometry_and_depth() {
        use crate::canvas::Visual3dMode;
        use cadcraft_color::{Color, Rgb};
        use cadcraft_engine::Session;
        use serde_json::json;

        let mut camera = OrbitCamera::default();
        camera.set_preset("top");
        let preview = |session: &Session| {
            let doc = session.doc().unwrap();
            ViewCubeWireframe::build(doc, &doc.model).solid_image(doc, camera, Visual3dMode::Shaded, None)
        };
        let pixel = |image: &egui::ColorImage, x: usize, y: usize| image.pixels[y * PREVIEW_SIZE + x];
        let middle = PREVIEW_SIZE / 2;

        let mut session = Session::new();
        session.execute("line", &json!({"points":[[0,0],[10,10]]})).unwrap();
        assert!(preview(&session).is_none());
        let mut session = Session::new();
        let outer = session.execute("solid.box", &json!({"size":[60,40,5]})).unwrap();
        session.doc_mut().unwrap().layer_mut("0").unwrap().color = Color::True(Rgb(220, 0, 0));
        let box_image = preview(&session).unwrap();
        assert!(pixel(&box_image, middle, middle).r() > 0);
        assert_eq!(pixel(&box_image, middle, middle).g(), 0);
        assert_eq!(pixel(&box_image, middle, middle).a(), 255);

        let inner = session.execute("solid.sphere", &json!({"center":[30,20,2.5],"radius":2})).unwrap();
        let handle = Handle::parse_hex(inner["handle"].as_str().unwrap()).unwrap();
        session.doc_mut().unwrap().modify_entity(handle, |entity| entity.common.color = Color::True(Rgb(0, 0, 255))).unwrap();
        let before = session.state().unwrap();
        let geometry = before.doc.clone();
        let editor_state = (before.selection.clone(), before.undo.len(), before.redo.len(), before.is_dirty());
        let nested = preview(&session).unwrap();
        assert!(pixel(&nested, middle, middle).b() > 0, "the sphere is visible behind the exterior");
        assert_eq!(pixel(&nested, middle, middle).a(), 255);
        assert!(pixel(&nested, middle + 12, middle).a() < 255, "the exterior is translucent");
        let after = session.state().unwrap();
        assert!(std::sync::Arc::ptr_eq(&geometry, &after.doc));
        assert_eq!((after.selection.clone(), after.undo.len(), after.redo.len(), after.is_dirty()), editor_state);
        session.execute("erase", &json!({"handles":[inner["handle"]]})).unwrap();
        let drill = session.execute("solid.cylinder", &json!({"center":[30,20,0],"radius":6,"height":5})).unwrap();
        session.execute("solid.subtract", &json!({"target":outer["handle"],"tool":drill["handle"],"delete_operands":true})).unwrap();
        let plate = preview(&session).unwrap();
        assert_eq!(pixel(&plate, middle, middle).a(), 0, "the real through bore must expose the background");
        assert_eq!(pixel(&plate, middle + 12, middle).a(), 255);

        let mut session = Session::new();
        let stock = session.execute("solid.box", &json!({"size":[60,40,20]})).unwrap();
        let tool = session.execute("solid.box", &json!({"origin":[15,10,5],"size":[30,20,10]})).unwrap();
        session.execute("solid.subtract", &json!({"target":stock["handle"],"tool":tool["handle"],"delete_operands":true})).unwrap();
        let cavity = preview(&session).unwrap();
        assert_eq!(session.doc().unwrap().entity_count(), 1);
        assert_eq!(pixel(&cavity, middle, middle).a(), 255, "the closed cavity has an opaque interior wall");
        assert!(pixel(&cavity, middle + 12, middle).a() < 255, "the outer stock reveals the cavity");
        for orientation in ["swiso", "front", "right"] {
            let mut view = camera;
            view.set_preset(orientation);
            let doc = session.doc().unwrap();
            let image = ViewCubeWireframe::build(doc, &doc.model).solid_image(doc, view, Visual3dMode::Shaded, None).unwrap();
            assert!(image.pixels.iter().any(|pixel| pixel.a() == 96), "{orientation}");
            assert!(image.pixels.iter().any(|pixel| pixel.a() == 255), "{orientation}");
        }

        let mut session = Session::new();
        let sphere = session.execute("solid.sphere", &json!({"center":[-15,0,0],"radius":5})).unwrap();
        session.execute("solid.box", &json!({"origin":[10,-5,-5],"size":[10,10,10]})).unwrap();
        let separated = preview(&session).unwrap();
        assert_eq!(pixel(&separated, middle, middle).a(), 0);
        assert_eq!(pixel(&separated, middle - 13, middle).a(), 255);
        assert_eq!(pixel(&separated, middle + 13, middle).a(), 255);
        let manual = Handle::parse_hex(sphere["handle"].as_str().unwrap()).unwrap();
        let doc = session.doc().unwrap();
        let image = ViewCubeWireframe::build(doc, &doc.model).solid_image(doc, camera, Visual3dMode::Shaded, Some(manual)).unwrap();
        assert!(pixel(&image, middle - 13, middle).a() < 255, "manual selection reveals only that solid");
        assert_eq!(pixel(&image, middle + 13, middle), pixel(&separated, middle + 13, middle));
    }

    #[test]
    fn test_empty_drawing_produces_empty_wireframe() {
        let doc = Drawing::default();
        let wf = ViewCubeWireframe::build(&doc, &doc.model);
        assert!(wf.segments.is_empty());
        assert!(wf.bounds.is_empty());
    }

    #[test]
    fn test_infinite_lines_do_not_contribute_segments_or_bounds() {
        let mut doc = Drawing::default();
        let ray = RayLine { base: Vec3::new(1000.0, 2000.0, 3000.0), dir: Vec3::Z };
        let xline = RayLine { base: Vec3::new(-1000.0, -2000.0, -3000.0), dir: Vec3::Y };
        doc.model.push(Entity::new(Handle(1), EntityKind::Ray(ray)));
        doc.model.push(Entity::new(Handle(2), EntityKind::XLine(xline)));

        let infinite_only = ViewCubeWireframe::build(&doc, &doc.model);
        assert!(infinite_only.segments.is_empty());
        assert!(infinite_only.bounds.is_empty());

        let a = Vec3::new(1.0, 2.0, 3.0);
        let b = Vec3::new(4.0, 5.0, 6.0);
        doc.model.push(Entity::new(Handle(3), EntityKind::Line(Line { a, b })));
        let mixed = ViewCubeWireframe::build(&doc, &doc.model);
        assert_eq!(mixed.segments.len(), 1);
        assert_eq!(mixed.bounds, Bounds3::new(a, b));
    }

    #[test]
    fn test_solid3d_extracts_all_twelve_distinct_bounding_box_edges() {
        let min = Vec3::new(-3.0, 2.0, 5.0);
        let max = Vec3::new(7.0, 6.0, 8.0);
        let bbox = Bounds3::new(min, max);
        let solid = Entity::new(Handle(1), EntityKind::Solid3d(Solid3d::with_bbox(Recipe::new(), bbox)));
        let mut segments = Vec::new();
        extract_entity_segments(&solid, &mut segments);
        assert_eq!(segments.len(), 12);

        assert_eq!(segments.iter().filter(|s| s.a.x != s.b.x).count(), 4);
        assert_eq!(segments.iter().filter(|s| s.a.y != s.b.y).count(), 4);
        assert_eq!(segments.iter().filter(|s| s.a.z != s.b.z).count(), 4);
        for (i, edge) in segments.iter().enumerate() {
            for point in [edge.a, edge.b] {
                assert!(point.x == min.x || point.x == max.x);
                assert!(point.y == min.y || point.y == max.y);
                assert!(point.z == min.z || point.z == max.z);
            }
            let delta = edge.b - edge.a;
            let changed_axes = [delta.x, delta.y, delta.z].into_iter().filter(|&d| d != 0.0).count();
            assert_eq!(changed_axes, 1);
            assert!(!segments.iter().take(i).any(|prior| *prior == *edge || (prior.a == edge.b && prior.b == edge.a)));
        }

        let mut doc = Drawing::default();
        doc.model.push(solid);
        assert_eq!(ViewCubeWireframe::build(&doc, &doc.model).bounds, bbox);
    }

    #[test]
    fn test_2d_planar_model_is_centered_in_cube() {
        let mut doc = Drawing::default();
        // A 2D rectangle in XY at Z=0
        let h1 = Handle(1);
        doc.model.push(Entity::new(h1, EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(10.0, 0.0, 0.0) })));
        let h2 = Handle(2);
        doc.model.push(Entity::new(h2, EntityKind::Line(Line { a: Vec3::new(10.0, 0.0, 0.0), b: Vec3::new(10.0, 5.0, 0.0) })));

        let wf = ViewCubeWireframe::build(&doc, &doc.model);
        assert!(wf.is_2d, "Planar Z=0 drawing must be classified as 2D");
        assert_eq!(wf.segments.len(), 2);
        for s in &wf.segments {
            assert_eq!(s.a.z, 0.0, "2D model segments must lie on z = 0");
            assert_eq!(s.b.z, 0.0, "2D model segments must lie on z = 0");
            assert!(s.a.x >= -0.75 - 1e-6 && s.a.x <= 0.75 + 1e-6);
            assert!(s.a.y >= -0.75 - 1e-6 && s.a.y <= 0.75 + 1e-6);
            assert!(s.b.x >= -0.75 - 1e-6 && s.b.x <= 0.75 + 1e-6);
            assert!(s.b.y >= -0.75 - 1e-6 && s.b.y <= 0.75 + 1e-6);
        }

        // Center of the 2D model (bounding box center) must be at the origin (0, 0, 0)
        let mut seg_bounds = Bounds3::EMPTY;
        for s in &wf.segments {
            seg_bounds.add_point(s.a);
            seg_bounds.add_point(s.b);
        }
        let center = (seg_bounds.min + seg_bounds.max) * 0.5;
        assert!(center.len() < 1e-6, "2D model must be centered at the origin: {center:?}");

        // Elevated sheet (Z = 25.0) that is planar must also end up at z = 0
        let mut doc_elevated = Drawing::default();
        doc_elevated.model.push(Entity::new(Handle(3), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 25.0), b: Vec3::new(10.0, 0.0, 25.0) })));
        doc_elevated.model.push(Entity::new(Handle(4), EntityKind::Line(Line { a: Vec3::new(10.0, 0.0, 25.0), b: Vec3::new(10.0, 5.0, 25.0) })));
        let wf_elevated = ViewCubeWireframe::build(&doc_elevated, &doc_elevated.model);
        assert!(wf_elevated.is_2d, "Planar drawing at Z=25 must be classified as 2D");
        assert_eq!(wf_elevated.segments.len(), 2);
        for s in &wf_elevated.segments {
            assert_eq!(s.a.z, 0.0, "Elevated sheet must project to z = 0");
            assert_eq!(s.b.z, 0.0, "Elevated sheet must project to z = 0");
            assert!(s.a.x >= -0.75 - 1e-6 && s.a.x <= 0.75 + 1e-6);
            assert!(s.a.y >= -0.75 - 1e-6 && s.a.y <= 0.75 + 1e-6);
            assert!(s.b.x >= -0.75 - 1e-6 && s.b.x <= 0.75 + 1e-6);
            assert!(s.b.y >= -0.75 - 1e-6 && s.b.y <= 0.75 + 1e-6);
        }
        let mut elev_bounds = Bounds3::EMPTY;
        for s in &wf_elevated.segments {
            elev_bounds.add_point(s.a);
            elev_bounds.add_point(s.b);
        }
        let elev_center = (elev_bounds.min + elev_bounds.max) * 0.5;
        assert!(elev_center.len() < 1e-6, "Elevated sheet must be centered at the origin: {elev_center:?}");
    }

    #[test]
    fn test_3d_model_is_centered_in_cube() {
        let mut doc = Drawing::default();
        // A 3D box from (0, 0, 0) to (10, 10, 10)
        let bbox = Bounds3::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 10.0, 10.0));
        let solid = Solid3d::with_bbox(Recipe::new(), bbox);
        doc.model.push(Entity::new(Handle(1), EntityKind::Solid3d(solid)));

        let wf = ViewCubeWireframe::build(&doc, &doc.model);
        assert!(!wf.is_2d, "3D model with Z height must not be 2D");
        assert_eq!(wf.segments.len(), 12, "Bounding box wireframe has 12 edges");

        // The center of the box was (5, 5, 5). In normalized cube space it must be centered at 0.
        let mut avg = Vec3::ZERO;
        for s in &wf.segments {
            avg = avg + s.a + s.b;
        }
        avg = avg * (1.0 / (wf.segments.len() * 2) as f64);
        assert!(avg.len() < 1e-6, "3D model must be centered at the origin of the cube: {avg:?}");

        // Span must fit within [-0.75, 0.75]
        for s in &wf.segments {
            assert!(s.a.x.abs() <= 0.75 + 1e-6);
            assert!(s.a.y.abs() <= 0.75 + 1e-6);
            assert!(s.a.z.abs() <= 0.75 + 1e-6);
        }
    }

    #[test]
    fn test_uniform_scale_and_rescaling_upon_growth() {
        let mut doc = Drawing::default();
        doc.model.push(Entity::new(Handle(1), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(10.0, 0.0, 0.0) })));
        let wf1 = ViewCubeWireframe::build(&doc, &doc.model);
        assert_eq!(wf1.segments.len(), 1);
        let len1 = wf1.segments[0].length();
        assert!((len1 - 1.5).abs() < 1e-6, "Model spanning 10 units must scale to occupy 1.5 (75% of cube)");

        // Now double the drawing extent to 20 units
        doc.model.push(Entity::new(Handle(2), EntityKind::Line(Line { a: Vec3::new(10.0, 0.0, 0.0), b: Vec3::new(20.0, 0.0, 0.0) })));
        let wf2 = ViewCubeWireframe::build(&doc, &doc.model);
        assert_eq!(wf2.segments.len(), 2);
        // Total span of the two segments together should be 1.5
        let total_len = wf2.segments[0].length() + wf2.segments[1].length();
        assert!((total_len - 1.5).abs() < 1e-6, "Combined model must still occupy 1.5 (75% of cube)");
    }

    #[test]
    fn test_layer_off_and_invisible_entities_ignored() {
        let mut doc = Drawing::default();
        // Visible entity on layer 0
        doc.model.push(Entity::new(Handle(1), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(5.0, 0.0, 0.0) })));

        // Hidden layer
        let mut hidden_layer = Layer::new("HIDDEN");
        hidden_layer.on = false;
        doc.layers.push(hidden_layer);
        let mut e_hidden = Entity::new(Handle(2), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(0.0, 50.0, 0.0) }));
        e_hidden.common.layer = "HIDDEN".into();
        doc.model.push(e_hidden);

        // Invisible entity
        let mut e_invis = Entity::new(Handle(3), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(100.0, 0.0, 0.0) }));
        e_invis.common.visible = false;
        doc.model.push(e_invis);

        let wf = ViewCubeWireframe::build(&doc, &doc.model);
        assert_eq!(wf.segments.len(), 1, "Only the visible entity on active layer should be extracted");
    }

    #[test]
    fn test_segment_cap_1500_selects_longest() {
        let mut doc = Drawing::default();
        // Create 2000 lines of lengths from 1 to 2000
        for i in 1..=2000 {
            let len = i as f64;
            doc.model.push(Entity::new(Handle(i as u64), EntityKind::Line(Line { a: Vec3::new(0.0, len, 0.0), b: Vec3::new(len, len, 0.0) })));
        }

        let wf = ViewCubeWireframe::build(&doc, &doc.model);
        assert_eq!(wf.segments.len(), MAX_WIREFRAME_SEGMENTS, "Segments must be capped at 1500");
    }

    #[test]
    fn test_elevated_lwpolyline_preserves_3d() {
        let mut doc = Drawing::default();
        let poly = LwPolyline {
            vertices: vec![PolyVertex::new(Vec2::new(0.0, 0.0)), PolyVertex::new(Vec2::new(10.0, 0.0))],
            closed: false,
            const_width: 0.0,
            elevation: 25.0,
            plinegen: false,
        };
        doc.model.push(Entity::new(Handle(1), EntityKind::LwPolyline(poly)));

        // Also add a ground line at Z=0 to create a 3D bounding box
        doc.model.push(Entity::new(Handle(2), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(10.0, 0.0, 0.0) })));

        let wf = ViewCubeWireframe::build(&doc, &doc.model);
        assert_eq!(wf.bounds.min.z, 0.0);
        assert_eq!(wf.bounds.max.z, 25.0, "Elevated lwpolyline must contribute true Z elevation to bounding box");
        assert!(!wf.is_2d, "Drawing with 25 units in Z over 10 in XY is 3D");
    }

    #[test]
    fn solid_edges_are_real_geometry_edges_not_bbox() {
        use cadcraft_engine::Session;
        use serde_json::json;

        // Vertical cylinder: smooth side (no crease edges), two discretized
        // rim loops. Bounding-box edges would sit at the bbox corners instead.
        let mut session = Session::new();
        session.execute("solid.cylinder", &json!({"center":[0,0,0],"radius":10.0,"height":20.0,"axis":[0,0,1]})).unwrap();
        let doc = session.doc().unwrap();
        let solid = doc
            .model
            .iter()
            .find_map(|e| match &e.kind {
                EntityKind::Solid3d(s) => Some(s),
                _ => None,
            })
            .unwrap();
        let mut edges = Vec::new();
        solid_edges(solid, &mut edges);
        assert!(edges.len() > 12, "two discretized rim loops, got {}", edges.len());
        for seg in &edges {
            for p in [seg.a, seg.b] {
                let r = (p.x * p.x + p.y * p.y).sqrt();
                assert!((r - 10.0).abs() < 1e-6, "edge endpoint off the cylinder surface: r={r}");
                assert!(p.z.abs() < 1e-9 || (p.z - 20.0).abs() < 1e-9, "rim edge off the cap planes: z={}", p.z);
            }
        }

        // A box keeps exactly its 12 real edges (face diagonals are smooth).
        let mut session = Session::new();
        session.execute("solid.box", &json!({"size":[60,40,5]})).unwrap();
        let doc = session.doc().unwrap();
        let solid = doc
            .model
            .iter()
            .find_map(|e| match &e.kind {
                EntityKind::Solid3d(s) => Some(s),
                _ => None,
            })
            .unwrap();
        let mut edges = Vec::new();
        solid_edges(solid, &mut edges);
        assert_eq!(edges.len(), 12, "box edges: {}", edges.len());

        // A fully smooth sphere yields no crease edges; the wireframe builder
        // falls back to the bounding-box outline.
        let mut session = Session::new();
        session.execute("solid.sphere", &json!({"center":[0,0,0],"radius":5})).unwrap();
        let doc = session.doc().unwrap();
        let wf = ViewCubeWireframe::build(doc, &doc.model);
        assert_eq!(wf.filled_outlines.len(), 12, "sphere fallback outlines");
    }

    #[test]
    fn test_projection_aligns_with_wcs_axes() {
        let seg = WireSegment::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0)); // along +X (Right)
        let camera = OrbitCamera::plan(Vec3::ZERO, 100.0); // Looking down -Z, Right is +X, Up is +Y
        let (p1, p2) = project_segment_to_screen(&seg, &camera, 100.0, (200.0, 200.0));
        assert!((p1.0 - 200.0).abs() < 1e-4);
        assert!((p2.0 - 300.0).abs() < 1e-4, "+X must project to the right on screen");
    }
}
