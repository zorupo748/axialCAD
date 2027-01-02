//! The 3D pass's geometry, which does not depend on the camera: moving the view only changes
//! uniforms (`docs/architecture.md`, "3D camera").
//!
//! - The **scene** is the faces and edges of every spatial object, in one GPU chunk per bucket of
//!   handles. A chunk is rebuilt only when something in it changed, and each solid's edges are
//!   classified once. Silhouettes are chosen by the vertex shader.
//! - The **view mesh** is the little that does follow the camera: POINT markers and the curves
//!   tessellated to the zoom (splines, lightweight polylines).
//! - The **overlay** recolours the selected objects, and the **hover** mesh outlines the solid
//!   under the cursor, both without touching the scene.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use cadcraft_doc::{Drawing, Entity, EntityKind, Handle, Placement, Solid3d, SolidInstance, Solids, Space, Transparency};
use cadcraft_geom::{OrbitCamera, Vec2, Vec3};

use super::{CREASE_ANGLE_DOT_HEURISTIC, Visual3dMode, face_shade, is_spatial_pass_entity, push_3d_polyline, shade_rgb, spatial_lwpolyline_path};
use crate::gpu::{Chunk3d, Mesh3dData, premultiplied_u8, push_smooth_edge, push_vertex3d};

/// Handles per chunk of the scene (a power of two).
const BUCKET_BITS: u32 = 8;
/// Faces to tessellate from which the scene is built on its own thread.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const BACKGROUND_BUILD_FACES: usize = 20_000;

/// An edge of a curved surface that shows only while it is its silhouette.
pub(crate) struct SmoothEdge {
    pub a: Vec3,
    pub b: Vec3,
    /// Pairs of face normals: the edge shows while the two of any pair face opposite ways.
    pub pairs: Vec<(Vec3, Vec3)>,
}

/// A solid's edges, classified once.
#[derive(Default)]
pub(crate) struct SolidEdges {
    /// Edges drawn from every direction: real edges, creases and open boundaries.
    pub sharp: Vec<(Vec3, Vec3)>,
    pub smooth: Vec<SmoothEdge>,
}

/// Which side of a silhouette a face is on, with the tolerance of grazing views.
fn side(normal: Vec3, view_dir: Vec3) -> i8 {
    let d = normal.dot(view_dir);
    if d > 1e-5 {
        1
    } else if d < -1e-5 {
        -1
    } else {
        0
    }
}

impl SolidEdges {
    /// The edges seen along `view_dir` (in the solid's own axes), for drawing on the CPU.
    pub fn shown(&self, view_dir: Vec3) -> Vec<(Vec3, Vec3)> {
        let mut out = self.sharp.clone();
        if view_dir.len() > 1e-6 {
            let silhouettes = self.smooth.iter().filter(|e| e.pairs.iter().any(|(a, b)| side(*a, view_dir) * side(*b, view_dir) < 0));
            out.extend(silhouettes.map(|e| (e.a, e.b)));
        }
        out
    }

    pub fn of(s: &Solid3d) -> Self {
        let quantize =
            |v: Vec3| -> (i64, i64, i64) { ((v.x * 10000.0).round() as i64, (v.y * 10000.0).round() as i64, (v.z * 10000.0).round() as i64) };
        let curved =
            s.recipe.features.iter().any(|f| matches!(f.op, cadcraft_doc::FeatureOp::Cylinder { .. } | cadcraft_doc::FeatureOp::Sphere { .. }));

        struct Record {
            a: Vec3,
            b: Vec3,
            normals: Vec<Vec3>,
        }
        type Key = ((i64, i64, i64), (i64, i64, i64));
        let mut index: HashMap<Key, usize> = HashMap::new();
        let mut records: Vec<Record> = Vec::new();

        for f in &s.faces {
            let c = &f.corners;
            let is_triangle = c[2] == c[3];
            let edge_count = if is_triangle { 3 } else { 4 };
            let n = (c[1] - c[0]).cross(c[2] - c[0]);
            if n.len() <= 1e-9 {
                continue;
            }
            let normal = n.normalized();
            for i in 0..edge_count {
                let next = if is_triangle && i == 2 { 0 } else { (i + 1) % 4 };
                let (Some(&a), Some(&b)) = (c.get(i), c.get(next)) else { continue };
                let (qa, qb) = (quantize(a), quantize(b));
                if a == b || qa == qb {
                    continue;
                }
                let key = if qa < qb { (qa, qb) } else { (qb, qa) };
                let at = *index.entry(key).or_insert_with(|| {
                    records.push(Record { a, b, normals: Vec::with_capacity(2) });
                    records.len() - 1
                });
                if let Some(record) = records.get_mut(at)
                    && record.normals.len() < 8
                {
                    record.normals.push(normal);
                }
            }
        }

        let mut out = SolidEdges::default();
        for Record { a, b, normals } in records {
            if normals.len() == 1 {
                out.sharp.push((a, b));
            } else if !curved {
                // Every real edge of a faceted solid shows; only the diagonals that triangulate
                // one flat face are left out.
                if !normals.windows(2).all(|w| matches!(w, [x, y] if x.dot(*y) > 0.9999)) {
                    out.sharp.push((a, b));
                }
            } else {
                let mut pairs = Vec::new();
                let mut crease = false;
                for (i, x) in normals.iter().enumerate() {
                    for y in normals.iter().skip(i + 1) {
                        let dot = x.dot(*y);
                        crease |= dot < CREASE_ANGLE_DOT_HEURISTIC;
                        // Faces of one plane never face opposite ways.
                        if dot < 1.0 - 1e-12 {
                            pairs.push((*x, *y));
                        }
                    }
                }
                if crease {
                    out.sharp.push((a, b));
                } else if !pairs.is_empty() {
                    out.smooth.push(SmoothEdge { a, b, pairs });
                }
            }
        }
        out
    }
}

/// Classified edges by the address of their solid, which is only good while the drawing it was
/// read from is alive (the [`Scene`] keeps it).
pub(crate) type EdgeMap = HashMap<usize, Arc<SolidEdges>>;

fn address(s: &Solid3d) -> usize {
    std::ptr::from_ref(s) as usize
}

/// What the scene and the overlay are built from.
#[derive(Clone)]
pub(crate) struct Input {
    pub doc: Arc<Drawing>,
    pub space: Space,
    pub mode: Visual3dMode,
    pub transparency: bool,
    pub origin: Vec3,
    /// The drawing's revision, for objects that depend on more than themselves (text styles).
    pub revision: u64,
}

impl Input {
    fn shows_faces(&self) -> bool {
        matches!(self.mode, Visual3dMode::Conceptual | Visual3dMode::Shaded | Visual3dMode::ShadedWithEdges | Visual3dMode::ShadesOfGray)
    }

    fn shows_edges(&self) -> bool {
        matches!(self.mode, Visual3dMode::Wireframe | Visual3dMode::Conceptual | Visual3dMode::ShadedWithEdges | Visual3dMode::ShadesOfGray)
    }

    fn rel(&self, p: Vec3) -> [f32; 3] {
        [(p.x - self.origin.x) as f32, (p.y - self.origin.y) as f32, (p.z - self.origin.z) as f32]
    }

    /// The colour and opacity `e` draws with.
    pub fn paint(&self, e: &Entity) -> ([u8; 3], u8) {
        let layer = self.doc.layer(&e.common.layer);
        let rgb = e.common.color.resolve(layer.map_or(cadcraft_color::Color::WHITE, |l| l.color), cadcraft_color::Color::WHITE);
        let clear = match e.common.transparency {
            _ if !self.transparency => 0,
            Transparency::Percent(p) => p.min(90),
            Transparency::ByLayer => layer.map_or(0, |l| l.transparency.min(90)),
            Transparency::ByBlock => 0,
        };
        ([rgb.0, rgb.1, rgb.2], opacity(clear))
    }

    /// The same for a solid inside a block reference.
    fn instance_paint(&self, i: &SolidInstance<'_>) -> ([u8; 3], u8) {
        ([i.rgb.0, i.rgb.1, i.rgb.2], opacity(if self.transparency { i.transparency } else { 0 }))
    }

    /// Add one solid, where `place` puts it.
    fn push_solid(&self, m: &mut Mesh3dData, s: &Solid3d, place: &Placement, (rgb, alpha): ([u8; 3], u8), edges: &mut EdgeMap) {
        if s.faces.is_empty() {
            return;
        }
        m.solids += 1;
        if self.shows_faces() {
            let light = Vec3::new(0.5, 0.5, 0.707).normalized();
            for f in &s.faces {
                let c = place.face(f.corners);
                let n = (c[1] - c[0]).cross(c[2] - c[0]);
                if n.len() <= 1e-9 {
                    continue;
                }
                let [r, g, b] = shade_rgb(rgb, face_shade(light, n.normalized(), self.mode), self.mode);
                let fill = premultiplied_u8([r, g, b], alpha);
                let [p0, p1, p2, p3] = c.map(|p| self.rel(p));
                for p in [p0, p1, p2] {
                    push_vertex3d(&mut m.tris, p, fill);
                }
                if c[2] != c[3] {
                    for p in [p0, p2, p3] {
                        push_vertex3d(&mut m.tris, p, fill);
                    }
                }
            }
        }
        if self.shows_edges() {
            let colour = premultiplied_u8(rgb, alpha);
            let classified = edges.entry(address(s)).or_insert_with(|| Arc::new(SolidEdges::of(s)));
            for &(a, b) in &classified.sharp {
                push_vertex3d(&mut m.lines, self.rel(place.point(a)), colour);
                push_vertex3d(&mut m.lines, self.rel(place.point(b)), colour);
            }
            // Normals go by the inverse transpose of the placement, which keeps the sign of
            // their dot product with the view (mirrored placements included).
            let turn = NormalTransform::of(place);
            for e in &classified.smooth {
                let (a, b) = (self.rel(place.point(e.a)), self.rel(place.point(e.b)));
                for (x, y) in &e.pairs {
                    push_smooth_edge(&mut m.smooth, a, b, colour, turn.apply(*x), turn.apply(*y));
                }
            }
        }
    }

    /// Add a spatial object that looks the same from everywhere. Returns false for those the view
    /// mesh draws (see [`follows_view`]).
    fn push_fixed(&self, m: &mut Mesh3dData, e: &Entity, (rgb, alpha): ([u8; 3], u8), edges: &mut EdgeMap) {
        let colour = premultiplied_u8(rgb, alpha);
        let path = |m: &mut Mesh3dData, points: &[Vec3]| push_3d_polyline(&mut m.lines, self.origin, points, colour);
        match &e.kind {
            EntityKind::Face3d(f) => {
                let c = &f.corners;
                let is_triangle = c[2] == c[3];
                if self.shows_faces() {
                    let n = (c[1] - c[0]).cross(c[2] - c[0]);
                    if n.len() > 1e-9 {
                        let light = Vec3::new(0.5, 0.5, 0.707).normalized();
                        let [r, g, b] = shade_rgb(rgb, face_shade(light, n.normalized(), self.mode), self.mode);
                        let fill = premultiplied_u8([r, g, b], alpha);
                        let [p0, p1, p2, p3] = c.map(|p| self.rel(p));
                        for p in [p0, p1, p2] {
                            push_vertex3d(&mut m.tris, p, fill);
                        }
                        if !is_triangle {
                            for p in [p0, p2, p3] {
                                push_vertex3d(&mut m.tris, p, fill);
                            }
                        }
                    }
                }
                if self.shows_edges() {
                    let count = if is_triangle { 3 } else { 4 };
                    for i in 0..count {
                        if f.hidden_edges & (1 << i) == 0 {
                            let next = if is_triangle && i == 2 { 0 } else { (i + 1) % 4 };
                            if let (Some(&a), Some(&b)) = (c.get(i), c.get(next))
                                && a != b
                            {
                                path(m, &[a, b]);
                            }
                        }
                    }
                }
            }
            EntityKind::Solid3d(s) => self.push_solid(m, s, &Placement::IDENTITY, (rgb, alpha), edges),
            EntityKind::Line(l) => path(m, &[l.a, l.b]),
            EntityKind::Circle(c) => {
                let mut points = c.sample_points_3d(e.common.extrusion, 64);
                points.extend(points.first().copied());
                path(m, &points);
            }
            EntityKind::Ellipse(el) => path(m, &el.sample_points_3d(e.common.extrusion, 128)),
            EntityKind::Arc(arc) => path(m, &arc.sample_points_3d(e.common.extrusion, 64)),
            EntityKind::Polyline3d(pl) => path(m, &pl.path_3d()),
            EntityKind::Text(text) => {
                for stroke in cadcraft_render::text_strokes_3d(&self.doc, text, e.common.extrusion) {
                    path(m, &stroke);
                }
            }
            _ => {}
        }
    }
}

fn opacity(clear: u8) -> u8 {
    u8::try_from((100 - u32::from(clear.min(100))) * 255 / 100).unwrap_or(255)
}

/// The inverse transpose of a placement's linear part.
struct NormalTransform {
    x: Vec3,
    y: Vec3,
    z: f64,
    identity: bool,
}

impl NormalTransform {
    fn of(place: &Placement) -> Self {
        let identity = place.is_identity();
        let (x, y) = (place.plan.apply_vec(Vec2::X), place.plan.apply_vec(Vec2::Y));
        // The inverse transpose of [x y] is [y⊥ x⊥] / det.
        let det = x.x * y.y - x.y * y.x;
        let det = if det.abs() > 1e-12 { det } else { 1.0 };
        let z = if place.z_scale.abs() > 1e-12 { 1.0 / place.z_scale } else { 1.0 };
        Self { x: Vec3::new(y.y / det, -y.x / det, 0.0), y: Vec3::new(-x.y / det, x.x / det, 0.0), z, identity }
    }

    fn apply(&self, n: Vec3) -> [f32; 3] {
        let v = if self.identity {
            n
        } else {
            let v = self.x * n.x + self.y * n.y + Vec3::new(0.0, 0.0, self.z * n.z);
            if v.len() > 1e-12 && v.is_finite() { v.normalized() } else { n }
        };
        [v.x as f32, v.y as f32, v.z as f32]
    }
}

/// Whether `e` is drawn by the view mesh: its shape follows the camera or the zoom.
fn follows_view(e: &Entity) -> bool {
    match &e.kind {
        EntityKind::Point(_) => true,
        EntityKind::LwPolyline(_) | EntityKind::Spline(_) => is_spatial_pass_entity(e, false),
        _ => false,
    }
}

/// One object, or one solid inside a block reference, of the scene.
enum Item<'a> {
    Object(&'a Arc<Entity>),
    Instance(SolidInstance<'a>),
}

struct Bucket<'a> {
    id: u64,
    signature: u64,
    faces: usize,
    items: Vec<(Item<'a>, ([u8; 3], u8))>,
}

/// The buckets of `input` in draw order, and the objects the view mesh draws.
fn collect(input: &Input) -> (Vec<Bucket<'_>>, Vec<Arc<Entity>>) {
    let mut buckets: Vec<(Bucket<'_>, std::collections::hash_map::DefaultHasher)> = Vec::new();
    let mut by_id: HashMap<u64, usize> = HashMap::new();
    let mut view_items = Vec::new();
    let Some(store) = input.doc.space(&input.space) else { return (Vec::new(), view_items) };
    let mut solids = Solids::new(&input.doc);
    for e in store.iter() {
        if !input.doc.is_visible(e) {
            continue;
        }
        if follows_view(e) {
            view_items.push(e.clone());
            continue;
        }
        let block = matches!(e.kind, EntityKind::Insert(_)) && solids.any_in(e);
        if !block && !is_spatial_pass_entity(e, false) {
            continue;
        }
        let id = e.handle.0 >> BUCKET_BITS;
        let at = *by_id.entry(id).or_insert_with(|| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (input.mode as u8, [input.origin.x, input.origin.y, input.origin.z].map(f64::to_bits)).hash(&mut h);
            buckets.push((Bucket { id, signature: 0, faces: 0, items: Vec::new() }, h));
            buckets.len() - 1
        });
        let Some((bucket, hash)) = buckets.get_mut(at) else { continue };
        if block {
            solids.visit(e, &mut |i| {
                let paint = input.instance_paint(&i);
                let corners = [Vec3::new(0.0, 0.0, 0.0), Vec3::X, Vec3::Y, Vec3::Z].map(|p| i.place.point(p));
                (address(i.solid), corners.map(|p| [p.x, p.y, p.z].map(f64::to_bits)), paint).hash(hash);
                bucket.faces = bucket.faces.saturating_add(i.solid.faces.len());
                bucket.items.push((Item::Instance(i), paint));
            });
        } else {
            let paint = input.paint(e);
            (Arc::as_ptr(e) as usize, paint).hash(hash);
            if matches!(e.kind, EntityKind::Text(_)) {
                input.revision.hash(hash);
            }
            bucket.faces = bucket.faces.saturating_add(match &e.kind {
                EntityKind::Solid3d(s) => s.faces.len(),
                _ => 1,
            });
            bucket.items.push((Item::Object(e), paint));
        }
    }
    let buckets = buckets
        .into_iter()
        .map(|(mut bucket, hash)| {
            bucket.signature = hash.finish();
            bucket
        })
        .collect();
    (buckets, view_items)
}

/// The geometry of every spatial object that looks the same from everywhere.
pub(crate) struct Scene {
    /// Keeps the solids whose addresses the maps below hold.
    _doc: Arc<Drawing>,
    pub origin: Vec3,
    /// In draw order.
    pub chunks: Vec<Arc<Chunk3d>>,
    /// Each chunk's bucket and signature, to reuse it in the next scene.
    by_bucket: HashMap<u64, (u64, Arc<Chunk3d>)>,
    pub edges: EdgeMap,
    /// Objects the view mesh draws.
    pub view_items: Vec<Arc<Entity>>,
    /// Chunks built (not reused) for this scene.
    pub built: u64,
}

impl Scene {
    /// Triangles, line segments and solids.
    pub fn counts(&self) -> (u64, u64, u64) {
        self.chunks.iter().fold((0, 0, 0), |(t, l, s), c| {
            let n = c.counts();
            (t + n.0, l + n.1, s + n.2)
        })
    }

    /// Faces that building `input` after `previous` would tessellate.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn faces_to_build(input: &Input, previous: Option<&Scene>) -> usize {
        let (buckets, _) = collect(input);
        buckets
            .iter()
            .filter(|b| previous.and_then(|p| p.by_bucket.get(&b.id)).is_none_or(|(signature, _)| *signature != b.signature))
            .fold(0, |n, b| n.saturating_add(b.faces))
    }

    /// Build the scene of `input`, keeping what did not change since `previous`.
    pub fn build(input: &Input, previous: Option<&Scene>) -> Scene {
        let (buckets, view_items) = collect(input);
        let mut edges = EdgeMap::new();
        let mut chunks = Vec::with_capacity(buckets.len());
        let mut by_bucket = HashMap::with_capacity(buckets.len());
        let mut built = 0;
        for bucket in buckets {
            // Carry over the classification of every solid still there.
            if let Some(previous) = previous {
                for (item, _) in &bucket.items {
                    let solid = match item {
                        Item::Instance(i) => Some(i.solid),
                        Item::Object(e) => match &e.kind {
                            EntityKind::Solid3d(s) => Some(s),
                            _ => None,
                        },
                    };
                    if let Some(key) = solid.map(address)
                        && let Some(known) = previous.edges.get(&key)
                    {
                        edges.entry(key).or_insert_with(|| known.clone());
                    }
                }
            }
            let kept = previous.and_then(|p| p.by_bucket.get(&bucket.id)).filter(|(signature, _)| *signature == bucket.signature);
            let chunk = if let Some((_, chunk)) = kept {
                chunk.clone()
            } else {
                let mut m = Mesh3dData::default();
                for (item, paint) in &bucket.items {
                    match item {
                        Item::Object(e) => input.push_fixed(&mut m, e, *paint, &mut edges),
                        Item::Instance(i) => input.push_solid(&mut m, i.solid, &i.place, *paint, &mut edges),
                    }
                }
                built += 1;
                Arc::new(Chunk3d::new(m))
            };
            by_bucket.insert(bucket.id, (bucket.signature, chunk.clone()));
            chunks.push(chunk);
        }
        Scene { _doc: input.doc.clone(), origin: input.origin, chunks, by_bucket, edges, view_items, built }
    }
}

/// The mesh of what follows the camera: POINT markers and the curves tessellated to the zoom,
/// those `marked` in their highlight colour.
pub(crate) fn view_mesh(
    input: &Input,
    items: &[Arc<Entity>],
    marked: &[(Handle, [u8; 3])],
    camera: &OrbitCamera,
    pixel_size: f64,
    point_overlay: bool,
) -> Mesh3dData {
    let mut m = Mesh3dData::default();
    let marked: HashMap<Handle, [u8; 3]> = marked.iter().copied().collect();
    for e in items {
        if is_spatial_pass_entity(e, point_overlay) {
            let (rgb, alpha) = input.paint(e);
            let paint = (marked.get(&e.handle).copied().unwrap_or(rgb), alpha);
            push_view_object(input, &mut m, e, paint, camera, pixel_size);
        }
    }
    m
}

fn push_view_object(input: &Input, m: &mut Mesh3dData, e: &Entity, (rgb, alpha): ([u8; 3], u8), camera: &OrbitCamera, pixel_size: f64) {
    let colour = premultiplied_u8(rgb, alpha);
    let mut path = |points: &[Vec3]| push_3d_polyline(&mut m.lines, input.origin, points, colour);
    match &e.kind {
        EntityKind::LwPolyline(pl) => path(&spatial_lwpolyline_path(pl, e.common.extrusion, pixel_size)),
        EntityKind::Spline(s) => path(&s.tessellate3((0.5 * pixel_size).max(1e-9))),
        EntityKind::Point(p) => {
            let size = cadcraft_render::point::size(input.doc.header.f64("PDSIZE", 0.0), camera.height.max(1e-12));
            let figure = cadcraft_render::point::figure(input.doc.header.i64("PDMODE", 0), size, Vec2::ZERO, p.angle, pixel_size.max(1e-6));
            if figure.dot && p.p.z.abs() > 1e-6 {
                let half = pixel_size.max(1e-6) * 1.5;
                for arm in [camera.right_dir() * half, camera.up_dir() * half] {
                    path(&[p.p - arm, p.p + arm]);
                }
            }
            // The marker lies in the world XY plane at the point's elevation.
            for line in &figure.lines {
                let points: Vec<Vec3> = line.iter().map(|q| p.p + Vec3::X * q.x + Vec3::Y * q.y).collect();
                path(&points);
            }
        }
        _ => {}
    }
}

/// The selected (or, in MSPACE, hovered) objects again in their highlight colour, to draw over the
/// scene. Those that follow the view are recoloured in [`view_mesh`] instead.
pub(crate) fn overlay_mesh(input: &Input, scene: Option<&Scene>, marked: &[(Handle, [u8; 3])]) -> Mesh3dData {
    let mut m = Mesh3dData::default();
    let Some(store) = input.doc.space(&input.space) else { return m };
    let wanted: HashMap<Handle, [u8; 3]> = marked.iter().copied().collect();
    let mut solids = Solids::new(&input.doc);
    // The scene's classifications when it was built from this drawing; else they are made here.
    let known = scene.filter(|sc| Arc::ptr_eq(&sc._doc, &input.doc)).map(|sc| &sc.edges);
    let mut edges: EdgeMap = HashMap::new();
    let classified = |edges: &mut EdgeMap, s: &Solid3d| {
        if let Some(found) = known.and_then(|k| k.get(&address(s))) {
            edges.insert(address(s), found.clone());
        }
    };
    for e in store.iter() {
        let Some(&rgb) = wanted.get(&e.handle) else { continue };
        if !input.doc.is_visible(e) || follows_view(e) {
            continue;
        }
        let paint = (rgb, input.paint(e).1);
        if matches!(e.kind, EntityKind::Insert(_)) && solids.any_in(e) {
            solids.visit(e, &mut |i| {
                classified(&mut edges, i.solid);
                input.push_solid(&mut m, i.solid, &i.place, paint, &mut edges);
            });
        } else if is_spatial_pass_entity(e, false) {
            if let EntityKind::Solid3d(s) = &e.kind {
                classified(&mut edges, s);
            }
            input.push_fixed(&mut m, e, paint, &mut edges);
        }
    }
    m
}

/// Faces [`overlay_mesh`] would tessellate.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn marked_faces(input: &Input, marked: &[(Handle, [u8; 3])]) -> usize {
    let Some(store) = input.doc.space(&input.space) else { return 0 };
    let wanted: std::collections::HashSet<Handle> = marked.iter().map(|(h, _)| *h).collect();
    let mut solids = Solids::new(&input.doc);
    let mut faces = 0usize;
    for e in store.iter().filter(|e| wanted.contains(&e.handle)) {
        solids.visit(e, &mut |i| faces = faces.saturating_add(i.solid.faces.len()));
    }
    faces
}

/// The outline of one solid, in `colour`.
pub(crate) fn outline_mesh(edges: &SolidEdges, origin: Vec3, colour: [u8; 4]) -> Mesh3dData {
    let mut m = Mesh3dData::default();
    let rel = |p: Vec3| {
        let p = p - origin;
        [p.x as f32, p.y as f32, p.z as f32]
    };
    for &(a, b) in &edges.sharp {
        push_vertex3d(&mut m.lines, rel(a), colour);
        push_vertex3d(&mut m.lines, rel(b), colour);
    }
    let turn = NormalTransform::of(&Placement::IDENTITY);
    for e in &edges.smooth {
        for (x, y) in &e.pairs {
            push_smooth_edge(&mut m.smooth, rel(e.a), rel(e.b), colour, turn.apply(*x), turn.apply(*y));
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::{Xf, draw_spatial_gpu};
    use super::*;
    use crate::CadApp;

    struct View {
        app: CadApp,
        ctx: egui::Context,
    }

    impl View {
        /// `boxes` separate boxes, ten to a row, seen from the south-west.
        fn new(boxes: u32) -> Self {
            let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
            app.session.execute("vscurrent", &json!({"style": "Shaded with Edges"})).unwrap();
            let h = app.session.execute("solid.box", &json!({"origin": [0, 0, 0], "size": [4, 4, 4]})).unwrap()["handle"].clone();
            let rows = boxes.div_ceil(10);
            app.session
                .execute("arrayrect", &json!({"handles": [h], "rows": rows, "cols": 10, "rowSpacing": 10, "colSpacing": 10, "associative": false}))
                .unwrap();
            app.session.execute("view.swiso", &Value::Null).unwrap();
            Self { app, ctx: egui::Context::default() }
        }

        fn frame(&mut self) {
            let camera = self.app.session.camera();
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0));
            let xf = Xf { rect, center: camera.target.xy(), scale: 600.0 / camera.height, camera: Some(camera) };
            let (app, ctx) = (&mut self.app, &self.ctx);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| draw_spatial_gpu(&mut app.canvas, &app.session, ui.painter(), &xf));
            out.textures_delta.clear();
        }

        /// Frames until nothing is being built.
        fn settle(&mut self) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            loop {
                self.frame();
                if !self.app.canvas.building() {
                    return;
                }
                assert!(std::time::Instant::now() < deadline, "the scene never arrived");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }

        fn built(&self) -> (u64, u64) {
            (self.app.canvas.mesh3d_rebuilds, self.app.canvas.mesh3d_chunks_built)
        }

        fn handles(&self) -> Vec<Handle> {
            let st = self.app.session.state().unwrap();
            st.doc.space(&Space::Model).unwrap().iter().map(|e| e.handle).collect()
        }
    }

    use egui::{Pos2, Rect, vec2};

    /// `docs/architecture.md`: moving the camera only changes uniforms.
    #[test]
    fn moving_the_camera_builds_no_geometry() {
        let mut v = View::new(40);
        v.app.session.execute("point", &json!({"at": [5, 5, 3]})).unwrap();
        v.app.session.execute("rectang", &json!({"p1": [0, 0], "p2": [9, 9], "elevation": 6})).unwrap();
        v.settle();
        let built = v.built();
        assert!(built.0 >= 1 && built.1 >= 1, "{built:?}");
        let followers = v.app.canvas.spatial3d_scene.as_ref().unwrap().view_items.len();
        assert_eq!(followers, 2, "the point and the raised polyline follow the view");
        let chunks: Vec<_> = v.app.canvas.spatial3d_scene.as_ref().unwrap().chunks.iter().map(Arc::as_ptr).collect();
        let revision = v.app.session.state().unwrap().revision;
        let doc = Arc::as_ptr(&v.app.session.state().unwrap().doc);
        // The gestures the mouse and the touchpad make, not a camera set from outside.
        v.app.session.begin_orbit();
        for step in 0..120u32 {
            let back = if step % 40 < 20 { 1.0 } else { -1.0 };
            let session = &mut v.app.session;
            match step % 4 {
                0 => session.orbit_step(17.0, 3.0 * back).unwrap(),
                1 => session.viewcube_orbit_step(11.0, 2.0 * back).unwrap(),
                2 => session.pan_step(30.0 * back, 10.0 * back, 8.0).unwrap(),
                _ => session.zoom_about_camera(1.25f64.powf(back), Vec2::new(3.0, 2.0)).unwrap(),
            }
            v.frame();
            assert!(!v.app.canvas.building(), "{step}");
        }
        assert_eq!(v.app.session.state().unwrap().revision, revision, "moving the camera is not an edit");
        assert_eq!(Arc::as_ptr(&v.app.session.state().unwrap().doc), doc);
        assert_eq!(v.built(), built);
        let after: Vec<_> = v.app.canvas.spatial3d_scene.as_ref().unwrap().chunks.iter().map(Arc::as_ptr).collect();
        assert_eq!(after, chunks);
    }

    #[test]
    fn selecting_a_solid_leaves_the_others_alone() {
        let mut v = View::new(700);
        v.settle();
        let built = v.built();
        let first = v.handles()[0];
        v.app.session.execute("select", &json!({"handles": [format!("{:X}", first.0)]})).unwrap();
        v.settle();
        assert_eq!(v.app.session.selection(), vec![first]);
        assert_eq!(v.built(), built, "selecting rebuilt the scene");
        let overlay = &v.app.canvas.spatial3d_overlay.as_ref().expect("no highlight").1;
        assert_eq!(overlay.counts().2, 1, "the highlight holds more than the selected solid");
    }

    #[test]
    fn editing_a_solid_rebuilds_only_its_chunk() {
        let mut v = View::new(700);
        v.settle();
        let (rebuilds, chunks_built) = v.built();
        let before = v.app.canvas.spatial3d_scene.clone().unwrap();
        assert!(before.chunks.len() >= 3, "{} chunks", before.chunks.len());
        let first = v.handles()[0];
        v.app.session.execute("move", &json!({"handles": [format!("{:X}", first.0)], "from": [0, 0], "to": [1, 1]})).unwrap();
        v.settle();
        assert_eq!(v.built(), (rebuilds + 1, chunks_built + 1));
        let after = v.app.canvas.spatial3d_scene.clone().unwrap();
        let kept = after.chunks.iter().filter(|c| before.chunks.iter().any(|b| Arc::ptr_eq(b, c))).count();
        assert_eq!(kept, before.chunks.len() - 1);
        // Only the moved solid was classified again.
        let reused = after.edges.values().filter(|e| before.edges.values().any(|b| Arc::ptr_eq(b, e))).count();
        assert_eq!(reused, after.edges.len() - 1);
    }

    #[test]
    fn point_markers_follow_the_view_from_plan_to_3d() {
        let mut v = View::new(1);
        v.app.session.execute("setvar", &json!({"name": "PDMODE", "value": 35})).unwrap();
        v.app.session.execute("point", &json!({"at": [20, 20]})).unwrap();
        v.app.session.execute("view.top", &Value::Null).unwrap();
        v.settle();
        let lines = |v: &View| v.app.canvas.spatial3d_view.as_ref().map_or(0, |(_, chunk)| chunk.counts().1);
        assert_eq!(lines(&v), 0, "a flat point belongs to the 2D list in plan view");
        v.app.session.execute("view.swiso", &Value::Null).unwrap();
        v.settle();
        assert!(lines(&v) > 0, "the marker is missing in 3D");
    }

    /// A cylinder's silhouette edges carry both normals, and the shader's test picks the same
    /// ones the CPU does.
    #[test]
    fn silhouettes_are_chosen_from_the_face_normals() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        app.session.execute("solid.cylinder", &json!({"center": [0, 0, 0], "radius": 3, "height": 5})).unwrap();
        let st = app.session.state().unwrap();
        let solid = st
            .doc
            .space(&Space::Model)
            .unwrap()
            .iter()
            .find_map(|e| match &e.kind {
                EntityKind::Solid3d(s) => Some(s.clone()),
                _ => None,
            })
            .unwrap();
        let edges = SolidEdges::of(&solid);
        assert!(!edges.smooth.is_empty() && !edges.sharp.is_empty());
        // From above no side edge is a silhouette; from the side there are two.
        assert_eq!(edges.shown(Vec3::Z).len(), edges.sharp.len());
        let side = edges.shown(Vec3::new(1.0, 0.013, 0.0).normalized());
        assert_eq!(side.len(), edges.sharp.len() + 2);
    }
}
