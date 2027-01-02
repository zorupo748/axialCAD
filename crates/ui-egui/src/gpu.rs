//! GPU canvas: draws the drawing's display list with an `egui_wgpu` paint callback.
//!
//! The display list is converted once per (document, revision, tessellation band, background,
//! lineweight display, vertex origin) into vertex data ([`MeshData`]) and uploaded to wgpu
//! buffers; each frame only a small view uniform changes. Positions are stored as f32 relative to
//! a per-build origin so large world coordinates keep their precision; at deep zoom the origin
//! follows the view (see [`choose_origin`]).
//!
//! Batches: filled triangles (TriangleList), 1-px hairlines (LineList), and instanced screen-space
//! quads for wide lineweights and point markers. Fills are drawn first, then lines on top. A
//! wipeout starts a new draw-order group (see [`MeshData::breaks`]): its background-coloured mask
//! is drawn after everything before it and under everything after it. The shader only uses
//! vertex buffers and one uniform buffer, so it runs on WebGPU and WebGL2.
//!
//! Infinite lines (xline/ray) and all overlays stay egui shapes (see `canvas.rs`), and the
//! canvas falls back to the CPU path when no wgpu render state was handed to the app.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use crate::now_ms;
use crate::perf::GpuStats;
use std::sync::{Arc, Mutex};

use cadcraft_color::Rgb;
use cadcraft_geom::{Bounds2, Vec2};
use cadcraft_render::{DisplayList, Kind};
use egui_wgpu::wgpu;
use egui_wgpu::wgpu::util::DeviceExt;

/// Line/triangle vertex: position (2 × f32, relative to the origin) + sRGB colour (4 × u8,
/// premultiplied by its alpha: transparent objects blend with what is under them).
const VERTEX_SIZE: usize = 12;
/// 3D vertex: position (3 × f32, relative to the origin) + sRGB colour (4 × u8, premultiplied).
pub const VERTEX3D_SIZE: usize = 16;

const ATTRS_3D: [wgpu::VertexAttribute; 2] = [
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Unorm8x4, offset: 12, shader_location: 1 },
];

pub fn vertex3d_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout { array_stride: VERTEX3D_SIZE as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &ATTRS_3D }
}

pub fn push_vertex3d(out: &mut Vec<u8>, p: [f32; 3], c: [u8; 4]) {
    out.extend_from_slice(&p[0].to_le_bytes());
    out.extend_from_slice(&p[1].to_le_bytes());
    out.extend_from_slice(&p[2].to_le_bytes());
    out.extend_from_slice(&c);
}

pub fn premultiplied_u8(c: [u8; 3], a: u8) -> [u8; 4] {
    let k = |v: u8| u8::try_from((u32::from(v) * u32::from(a) + 127) / 255).unwrap_or(v);
    [k(c[0]), k(c[1]), k(c[2]), a]
}

/// Silhouette edge instance: a, b (3 × f32 each), colour (4 × u8), the two face normals (3 × f32).
pub const SMOOTH_SIZE: usize = 52;

const ATTRS_SMOOTH: [wgpu::VertexAttribute; 5] = [
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 12, shader_location: 1 },
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Unorm8x4, offset: 24, shader_location: 2 },
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 28, shader_location: 3 },
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 40, shader_location: 4 },
];

fn smooth_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout { array_stride: SMOOTH_SIZE as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &ATTRS_SMOOTH }
}

pub fn push_smooth_edge(out: &mut Vec<u8>, a: [f32; 3], b: [f32; 3], c: [u8; 4], n1: [f32; 3], n2: [f32; 3]) {
    out.extend(a.iter().chain(&b).flat_map(|v| v.to_le_bytes()));
    out.extend_from_slice(&c);
    out.extend(n1.iter().chain(&n2).flat_map(|v| v.to_le_bytes()));
}

/// CPU-side vertex data of 3D faces and edges.
#[derive(Default)]
pub struct Mesh3dData {
    pub tris: Vec<u8>,
    pub lines: Vec<u8>,
    /// Edges the vertex shader shows only as silhouettes ([`SMOOTH_SIZE`] bytes each).
    pub smooth: Vec<u8>,
    pub solids: u32,
    /// The same geometry with less detail, finest first, for when it is small on screen.
    pub coarse: Vec<Coarse>,
}

/// A level of detail of a [`Mesh3dData`].
#[derive(Default)]
pub struct Coarse {
    /// How far it may lie from the full geometry, in drawing units.
    pub tolerance: f64,
    pub tris: Vec<u8>,
    pub lines: Vec<u8>,
    pub smooth: Vec<u8>,
}

impl Mesh3dData {
    /// Triangles, line segments and solids.
    pub fn counts(&self) -> (u64, u64, u64) {
        let lines = self.lines.len() / (2 * VERTEX3D_SIZE) + self.smooth.len() / SMOOTH_SIZE;
        ((self.tris.len() / (3 * VERTEX3D_SIZE)) as u64, lines as u64, u64::from(self.solids))
    }
}

struct Buffers3d {
    tris: Vec<Batch>,
    lines: Vec<Batch>,
    smooth: Vec<Batch>,
}

/// A piece of 3D geometry that never changes: built on any thread and uploaded once.
pub struct Chunk3d {
    data: Mutex<Option<Mesh3dData>>,
    /// Full detail first, then each coarser level.
    buffers: OnceLock<Vec<Buffers3d>>,
    counts: (u64, u64, u64),
    /// Triangles and line segments of each level.
    level_counts: Vec<(u64, u64)>,
    /// The tolerance of each coarser level.
    tolerances: Vec<f64>,
    /// The box its vertices lie in, relative to the mesh origin; `None` when it has none.
    bounds: Option<([f32; 3], [f32; 3])>,
}

/// The box of the positions in `data`.
fn bounds_of(data: &Mesh3dData) -> Option<([f32; 3], [f32; 3])> {
    let mut found: Option<([f32; 3], [f32; 3])> = None;
    let mut add = |bytes: &[u8]| {
        let Some(xyz) = bytes.get(..12) else { return };
        let mut p = [0.0f32; 3];
        for (v, b) in p.iter_mut().zip(xyz.as_chunks::<4>().0) {
            *v = f32::from_le_bytes(*b);
        }
        let (min, max) = found.get_or_insert((p, p));
        for i in 0..3 {
            if let (Some(lo), Some(hi), Some(&v)) = (min.get_mut(i), max.get_mut(i), p.get(i)) {
                *lo = lo.min(v);
                *hi = hi.max(v);
            }
        }
    };
    data.tris.as_chunks::<VERTEX3D_SIZE>().0.iter().chain(data.lines.as_chunks::<VERTEX3D_SIZE>().0).for_each(|v| add(v));
    for edge in data.smooth.as_chunks::<SMOOTH_SIZE>().0 {
        add(edge);
        add(edge.get(12..).unwrap_or_default());
    }
    found
}

impl Chunk3d {
    pub fn new(data: Mesh3dData) -> Self {
        let tolerances = data.coarse.iter().map(|c| c.tolerance).collect();
        let full = data.counts();
        let coarse = data
            .coarse
            .iter()
            .map(|c| ((c.tris.len() / (3 * VERTEX3D_SIZE)) as u64, (c.lines.len() / (2 * VERTEX3D_SIZE) + c.smooth.len() / SMOOTH_SIZE) as u64));
        let level_counts = std::iter::once((full.0, full.1)).chain(coarse).collect();
        Self { counts: full, level_counts, tolerances, bounds: bounds_of(&data), data: Mutex::new(Some(data)), buffers: OnceLock::new() }
    }

    pub fn counts(&self) -> (u64, u64, u64) {
        self.counts
    }

    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        self.bounds
    }

    /// Triangles and line segments drawn at `level`.
    pub fn level_counts(&self, level: usize) -> (u64, u64) {
        self.level_counts.get(level).copied().unwrap_or_default()
    }

    /// The coarsest level within `tolerance` of the full geometry: 0 is the full one.
    pub fn level(&self, tolerance: f64) -> usize {
        self.tolerances.iter().rposition(|t| *t <= tolerance).map_or(0, |i| i + 1)
    }

    /// The buffers of `level`, once uploaded.
    fn level_buffers(&self, level: usize) -> Option<&Buffers3d> {
        let buffers = self.buffers.get()?;
        buffers.get(level).or_else(|| buffers.first())
    }

    /// Create the GPU buffers (freeing the CPU copy); false when they already exist.
    pub fn upload(&self, device: &wgpu::Device) -> bool {
        if self.buffers.get().is_some() {
            return false;
        }
        let Some(data) = self.data.lock().ok().and_then(|mut d| d.take()) else { return false };
        let usage = wgpu::BufferUsages::VERTEX;
        let make = |tris: &[u8], lines: &[u8], smooth: &[u8]| Buffers3d {
            tris: upload(device, "cad_3d_tris", tris, VERTEX3D_SIZE, usage),
            lines: upload(device, "cad_3d_lines", lines, VERTEX3D_SIZE, usage),
            smooth: upload(device, "cad_3d_silhouettes", smooth, SMOOTH_SIZE, usage),
        };
        let mut levels = vec![make(&data.tris, &data.lines, &data.smooth)];
        levels.extend(data.coarse.iter().map(|c| make(&c.tris, &c.lines, &c.smooth)));
        self.buffers.set(levels).is_ok()
    }

    /// The vertex data not uploaded yet, for tests.
    #[cfg(test)]
    pub fn with_data<R>(&self, f: impl FnOnce(&Mesh3dData) -> R) -> Option<R> {
        self.data.lock().ok()?.as_ref().map(f)
    }
}

/// Wide-line / point instance: a, b (2 × f32 each) + colour (4 × u8) + width in points (f32) +
/// length along its polyline before `a`, in world units (f32; dashing).
const INSTANCE_SIZE: usize = 28;
/// Vertices (or instances) per GPU buffer; divisible by 2 and 3 so no primitive straddles two.
const CHUNK: usize = 4_194_300;
/// Point markers are 1.5 × 1.5 points (as on the CPU path).
const POINT_SIZE: f32 = 1.5;

/// How the native window presents frames (`NativeOptions::wgpu_options.surface`).
///
/// The canvas hides the OS pointer and draws its own crosshair, so every frame the swapchain holds
/// back is visible as cursor lag. With FIFO (vsync) wgpu asks for one queued frame, but Vulkan
/// clamps that to the driver's minimum swapchain size, which is three images on X11 (two frames
/// queued behind the one on screen; Windows DX12 honours one). `low_latency` (the
/// app passes it on Linux/BSD) prefers a mode that never queues: `AutoNoVsync` picks Immediate,
/// then Mailbox, then falls back to FIFO, so it is valid on every surface; under a compositor the
/// compositor still syncs to the display. `vsync` is the `CADCRAFT_VSYNC` override: `1`/`on`
/// forces FIFO (tear-free without a compositor), `0`/`off` forces the low-latency mode.
pub fn surface_config(vsync: Option<&str>, low_latency: bool) -> egui_wgpu::SurfaceConfig {
    let no_vsync = match vsync.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "on" | "true" | "yes") => false,
        Some("0" | "off" | "false" | "no") => true,
        _ => low_latency,
    };
    egui_wgpu::SurfaceConfig {
        present_mode: if no_vsync { wgpu::PresentMode::AutoNoVsync } else { wgpu::PresentMode::AutoVsync },
        desired_maximum_frame_latency: Some(1),
    }
}

/// Frame-rate cap for presenting without vsync. Nothing else paces frames then (on X11; Wayland
/// still throttles to the compositor), so a 1000 Hz mouse made the app render ~900 frames per
/// second and keep a CPU core busy. Waiting out the rest of a short minimum interval adds at most
/// that interval of input age, far less than a vsync queue.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug)]
pub struct FrameCap {
    min: std::time::Duration,
    next: Option<std::time::Instant>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FrameCap {
    /// At most `max_fps` frames per second.
    pub fn new(max_fps: u32) -> Self {
        FrameCap { min: std::time::Duration::from_secs(1) / max_fps.max(1), next: None }
    }

    /// How long a frame starting at `now` waits; records when the following one may start.
    pub fn wait_at(&mut self, now: std::time::Instant) -> std::time::Duration {
        let wait = self.next.map_or(std::time::Duration::ZERO, |n| n.saturating_duration_since(now));
        self.next = now.checked_add(wait.saturating_add(self.min));
        wait
    }

    /// Block until this frame may start (call once per frame, at its start).
    pub fn wait(&mut self) {
        let wait = self.wait_at(std::time::Instant::now());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
}

/// The wgpu target the app renders into, recorded by [`install`].
#[derive(Clone, Copy, Debug)]
pub struct GpuTarget {
    pub format: wgpu::TextureFormat,
    /// The stencil buffer format of the render pass, when it has one (the native window asks
    /// for one): clipped viewports are clipped with it.
    pub stencil: Option<wgpu::TextureFormat>,
}

/// CPU-side vertex data for one display list, waiting to be uploaded.
#[derive(Default)]
pub struct MeshData {
    pub lines: Vec<u8>,
    pub tris: Vec<u8>,
    pub quads: Vec<u8>,
    /// Draw-order breaks, one before each wipeout mask: the fill vertices, line vertices and
    /// quad instances drawn before it. Each group is drawn fills, lines, quads in turn.
    pub breaks: Vec<[usize; 3]>,
    /// The vertex buffers already created from this data (see [`MeshData::upload_now`]); the
    /// paint callback then only swaps them in.
    uploaded: Option<Uploaded>,
}

/// GPU buffers made ahead of the frame that draws them.
struct Uploaded {
    lines: Vec<Batch>,
    tris: Vec<Batch>,
    quads: Vec<Batch>,
}

impl MeshData {
    /// Create the vertex buffers now, on the calling thread, and let the CPU copy go. Making a
    /// buffer zero-fills and copies it: about 0.35 s for a million-primitive drawing, which a
    /// background rebuild does off the UI thread (see `canvas::rebuild`).
    pub fn upload_now(&mut self, device: &wgpu::Device) {
        let usage = wgpu::BufferUsages::VERTEX;
        self.uploaded = Some(Uploaded {
            lines: upload(device, "cad_lines", &self.lines, VERTEX_SIZE, usage),
            tris: upload(device, "cad_fills", &self.tris, VERTEX_SIZE, usage),
            quads: upload(device, "cad_quads", &self.quads, INSTANCE_SIZE, usage),
        });
        self.lines = Vec::new();
        self.tris = Vec::new();
        self.quads = Vec::new();
    }

    pub fn line_vertices(&self) -> usize {
        self.lines.len() / VERTEX_SIZE
    }
    pub fn tri_vertices(&self) -> usize {
        self.tris.len() / VERTEX_SIZE
    }
    pub fn quad_instances(&self) -> usize {
        self.quads.len() / INSTANCE_SIZE
    }
}

fn rel(p: Vec2, origin: Vec2) -> [f32; 2] {
    [(p.x - origin.x) as f32, (p.y - origin.y) as f32]
}

fn push_vertex(out: &mut Vec<u8>, p: [f32; 2], c: [u8; 4]) {
    out.extend_from_slice(&p[0].to_le_bytes());
    out.extend_from_slice(&p[1].to_le_bytes());
    out.extend_from_slice(&c);
}

fn push_instance(out: &mut Vec<u8>, a: [f32; 2], b: [f32; 2], c: [u8; 4], width: f32, start: f32) {
    for v in [a[0], a[1], b[0], b[1]] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&c);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
}

/// Lineweight in screen points for a primitive (as on the CPU path), or `None` for a hairline.
pub fn wide_width(lw: f32, lwdisplay: bool) -> Option<f32> {
    if !lwdisplay || lw <= 0.0 {
        return None;
    }
    let w = (lw * 3.78).clamp(1.0, 12.0);
    (w > 1.0).then_some(w)
}

/// `c` with alpha `a`, premultiplied (as the pipelines blend).
fn premultiplied(c: Rgb, a: u8) -> [u8; 4] {
    let k = |v: u8| u8::try_from((u32::from(v) * u32::from(a) + 127) / 255).unwrap_or(v);
    [k(c.0), k(c.1), k(c.2), a]
}

/// Convert a display list into vertex data relative to `origin`, colours resolved against `bg`.
pub fn build_mesh(list: &DisplayList, origin: Vec2, bg: Rgb, lwdisplay: bool) -> MeshData {
    let mut m = MeshData {
        lines: Vec::with_capacity(list.segment_count().saturating_mul(2 * VERTEX_SIZE)),
        tris: Vec::with_capacity(list.tris.len().saturating_mul(VERTEX_SIZE)),
        quads: Vec::new(),
        breaks: Vec::new(),
        uploaded: None,
    };
    for prim in &list.prims {
        let col = premultiplied(prim.display_rgb(bg), prim.alpha());
        let pts = list.points(prim);
        match prim.kind {
            Kind::Polyline => match wide_width(prim.lw, lwdisplay) {
                Some(w) => {
                    for s in pts.windows(2) {
                        if let [a, b] = s {
                            push_instance(&mut m.quads, rel(*a, origin), rel(*b, origin), col, w, 0.0);
                        }
                    }
                }
                None => {
                    for s in pts.windows(2) {
                        if let [a, b] = s {
                            push_vertex(&mut m.lines, rel(*a, origin), col);
                            push_vertex(&mut m.lines, rel(*b, origin), col);
                        }
                    }
                }
            },
            Kind::Tris => {
                for t in pts.as_chunks::<3>().0 {
                    for q in t {
                        push_vertex(&mut m.tris, rel(*q, origin), col);
                    }
                }
            }
            Kind::Mask => {
                m.breaks.push([m.tri_vertices(), m.line_vertices(), m.quad_instances()]);
                for t in pts.as_chunks::<3>().0 {
                    for q in t {
                        push_vertex(&mut m.tris, rel(*q, origin), [bg.0, bg.1, bg.2, 255]);
                    }
                }
            }
            Kind::Point => {
                if let Some(q) = pts.first() {
                    let p = rel(*q, origin);
                    push_instance(&mut m.quads, p, p, col, POINT_SIZE, 0.0);
                }
            }
            // Drawn on the CPU each frame (clipped to the view).
            Kind::Infinite { .. } => {}
        }
    }
    m
}

/// Vertex data drawing primitives `prims` of `list` in `color` (the selection highlight), as on
/// the CPU path: lines `width` points wide, and fills filled, or with `dashed` (SELECTIONEFFECT 0;
/// the callback's `dash` dashes the lines) outlined. A wipeout is always outlined, since filling it
/// would hide the drawing; infinite lines are left to the CPU (they are clipped per frame).
pub fn build_highlight_mesh(list: &DisplayList, prims: &[usize], origin: Vec2, color: [u8; 4], width: f32, dashed: bool) -> MeshData {
    let mut m = MeshData::default();
    for prim in prims.iter().filter_map(|&i| list.prims.get(i)) {
        let pts = list.points(prim);
        match prim.kind {
            Kind::Polyline => {
                let mut run = 0.0;
                for s in pts.windows(2) {
                    if let [a, b] = s {
                        push_instance(&mut m.quads, rel(*a, origin), rel(*b, origin), color, width, run as f32);
                        run += a.dist(*b);
                    }
                }
            }
            Kind::Point => {
                if let Some(q) = pts.first() {
                    let p = rel(*q, origin);
                    push_instance(&mut m.quads, p, p, color, 3.0, 0.0);
                }
            }
            Kind::Tris if !dashed => {
                let fill = translucent(color, HIGHLIGHT_FILL_ALPHA);
                for t in pts.as_chunks::<3>().0 {
                    for q in t {
                        push_vertex(&mut m.tris, rel(*q, origin), fill);
                    }
                }
            }
            Kind::Tris | Kind::Mask => {
                for line in list.fill_outlines(prim) {
                    let mut run = 0.0;
                    for s in line.windows(2) {
                        if let [a, b] = s {
                            push_instance(&mut m.quads, rel(*a, origin), rel(*b, origin), color, width, run as f32);
                            run += a.dist(*b);
                        }
                    }
                }
            }
            Kind::Infinite { .. } => {}
        }
    }
    m
}

/// The vertex origin for a display list seen at `view_center` / `view_height`: the list's centre
/// normally; at deep zoom (the view much smaller than the drawing) a point near the view, snapped
/// to a coarse grid so panning re-uploads only every few dozen screens.
pub fn choose_origin(bounds: &Bounds2, view_center: Vec2, view_height: f64) -> Vec2 {
    let size = bounds.width().max(bounds.height());
    if bounds.is_empty()
        || !view_center.is_finite()
        || view_height.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater)
        || view_height * 2000.0 >= size
    {
        return if bounds.is_empty() { Vec2::ZERO } else { bounds.center() };
    }
    let step = view_height * 64.0;
    Vec2::new((view_center.x / step).round() * step, (view_center.y / step).round() * step)
}

/// Pending upload shared between the canvas (producer) and the paint callback (consumer).
pub type MeshSlot = Arc<Mutex<Option<MeshData>>>;

/// Per-frame parameters for the paint callback.
pub struct CanvasCallback {
    /// Identifies the mesh in `slot`; the GPU buffers are rebuilt when it changes.
    pub key: u64,
    pub slot: MeshSlot,
    /// (origin − view centre) in world units.
    pub offset: [f32; 2],
    /// Points per world unit.
    pub scale: f32,
    /// Canvas rect centre in points.
    pub center: [f32; 2],
    /// Which buffers to draw: [`LAYER_DRAWING`], [`LAYER_DRAG`], [`LAYER_HIGHLIGHT`] or
    /// [`LAYER_VIEWPORT`].
    pub layer: usize,
    /// Affine transform applied to the origin-relative positions before `offset`: the linear
    /// part (a, b, c, d as in `Mat3`) and the translation. [`IDENTITY_XFORM`] for the drawing.
    pub xform: [f32; 6],
    /// Dash period in points for wide lines (0 = solid): the selection highlight.
    pub dash: f32,
    /// How the draw uses the stencil buffer.
    pub stencil: Stencil,
}

/// How a [`CanvasCallback`] uses the stencil buffer ([`GpuTarget::stencil`]): a clipped
/// viewport's outline is drawn as a triangle fan that flips a stencil bit ([`Stencil::Mask`],
/// even-odd, as the outline clips on the CPU), then its contents draw only where the bit is set
/// ([`Stencil::Inside`]). The stencil is cleared every frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stencil {
    #[default]
    Off,
    Mask,
    Inside,
}

/// The drawing's display list.
pub const LAYER_DRAWING: usize = 0;
/// The objects a MOVE/COPY/ROTATE/SCALE preview drags, uploaded once per drag.
pub const LAYER_DRAG: usize = 1;
/// The selection highlight, rebuilt only when the selection or the drawing changes.
pub const LAYER_HIGHLIGHT: usize = 2;
/// Model space seen through the active layout viewport, moved to its current view each frame.
pub const LAYER_VIEWPORT: usize = 3;
/// The outline of the active viewport when it is clipped (stencil only, see [`Stencil`]).
pub const LAYER_MASK: usize = 4;

/// Opacity of filled areas in the selection and hover highlight: see-through, so the lines and
/// text on (and under) a highlighted hatch stay visible, as the reference app's dot pattern does.
pub const HIGHLIGHT_FILL_ALPHA: f32 = 0.5;

/// `c` at `alpha` opacity, premultiplied (as the pipelines blend).
fn translucent(c: [u8; 4], alpha: f32) -> [u8; 4] {
    let a = alpha.clamp(0.0, 1.0);
    let m = |v: u8| (f32::from(v) * a).round() as u8;
    [m(c[0]), m(c[1]), m(c[2]), m(c[3])]
}
pub const IDENTITY_XFORM: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

struct Batch {
    buffer: wgpu::Buffer,
    count: u32,
}

/// One uploaded mesh with its own view uniform (each callback's transform differs).
struct Layer {
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    key: Option<u64>,
    lines: Vec<Batch>,
    tris: Vec<Batch>,
    quads: Vec<Batch>,
    breaks: Vec<[usize; 3]>,
}

struct Resources {
    line_pipeline: wgpu::RenderPipeline,
    tri_pipeline: wgpu::RenderPipeline,
    quad_pipeline: wgpu::RenderPipeline,
    /// With a stencil buffer: the pipelines of [`Stencil::Mask`] and [`Stencil::Inside`].
    clipped: Option<ClipPipelines>,
    linear_out: bool,
    layers: Vec<Layer>,
    tri3d_pipeline: Option<wgpu::RenderPipeline>,
    line3d_pipeline: Option<wgpu::RenderPipeline>,
    smooth3d_pipeline: Option<wgpu::RenderPipeline>,
    uniform3d: Option<wgpu::Buffer>,
    bind_group3d: Option<wgpu::BindGroup>,
    timer: Option<GpuTimer>,
}

struct ClipPipelines {
    /// Flips the stencil bit under each triangle; draws no colour.
    mask: wgpu::RenderPipeline,
    line: wgpu::RenderPipeline,
    tri: wgpu::RenderPipeline,
    quad: wgpu::RenderPipeline,
}

const UNIFORM_SIZE: u64 = 80;

const SHADER_3D: &str = r#"
struct View3D {
    depth: vec4<f32>,      // 0, 0, 0, half the visible depth
    right: vec4<f32>,      // right.x, right.y, right.z, scale
    up: vec4<f32>,         // up.x, up.y, up.z, 0.0
    view_dir: vec4<f32>,   // view_dir.x, view_dir.y, view_dir.z, 0.0
    screen: vec4<f32>,     // center.x, center.y, width, height
    offset: vec4<f32>,     // mesh origin - middle of the visible depth (x, y, z), linear_out (1 or 0)
};
@group(0) @binding(0) var<uniform> view3d: View3D;

struct V3DOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

fn out_color_3d(c: vec4<f32>, linear: bool) -> vec4<f32> {
    if (linear) {
        let s = c.rgb / max(c.a, 0.0001);
        let lo = s / 12.92;
        let hi = pow((s + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
        return vec4<f32>(select(hi, lo, s <= vec3<f32>(0.04045)) * c.a, c.a);
    }
    return c;
}

fn project_3d(pos: vec3<f32>, color: vec4<f32>, copy: u32) -> V3DOut {
    var o: V3DOut;
    let d = pos + view3d.offset.xyz;

    let u = dot(d, view3d.right.xyz);
    let v = dot(d, view3d.up.xyz);
    let w = dot(d, view3d.view_dir.xyz);

    let scale = view3d.right.w;
    let center = view3d.screen.xy;
    let sw = view3d.screen.z;
    let sh = view3d.screen.w;

    // Lines are one pixel wide; wider ones are drawn again around it (see line_copies).
    var nudge = vec2<f32>(0.0, 0.0);
    switch copy {
        case 1u: { nudge = vec2<f32>(1.0, 0.0); }
        case 2u: { nudge = vec2<f32>(0.0, 1.0); }
        case 3u: { nudge = vec2<f32>(-1.0, 0.0); }
        case 4u: { nudge = vec2<f32>(0.0, -1.0); }
        default: {}
    }
    let px_x = center.x + u * scale + nudge.x;
    let px_y = center.y - v * scale + nudge.y;

    let clip_x = (px_x / sw) * 2.0 - 1.0;
    let clip_y = 1.0 - (px_y / sh) * 2.0;

    let depth_range = max(view3d.depth.w, 1e-9);
    let clip_z = clamp(0.5 - (w / (2.0 * depth_range)), 0.0001, 0.9999);

    o.pos = vec4<f32>(clip_x, clip_y, clip_z, 1.0);
    o.color = out_color_3d(color, view3d.offset.w > 0.5);
    return o;
}

@vertex
fn vs_3d(@location(0) pos: vec3<f32>, @location(1) color: vec4<f32>, @builtin(instance_index) copy: u32) -> V3DOut {
    return project_3d(pos, color, copy);
}

// One edge per instance, shown while its two faces face opposite ways (the projection is
// parallel, so the view direction is the same everywhere). Vertices 0 and 1 are its ends; 2 and 3
// the same again one pixel aside, and so on.
@vertex
fn vs_smooth(
    @location(0) a: vec3<f32>,
    @location(1) b: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) n1: vec3<f32>,
    @location(4) n2: vec3<f32>,
    @builtin(vertex_index) vertex: u32,
) -> V3DOut {
    var end = a;
    if ((vertex & 1u) == 1u) {
        end = b;
    }
    var o = project_3d(end, color, vertex >> 1u);
    let d1 = dot(n1, view3d.view_dir.xyz);
    let d2 = dot(n2, view3d.view_dir.xyz);
    let silhouette = (d1 > 0.00001 && d2 < -0.00001) || (d1 < -0.00001 && d2 > 0.00001);
    if (!silhouette) {
        // Both ends leave the clip volume, and the line with them.
        o.pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    }
    return o;
}

@fragment
fn fs_3d(in: V3DOut) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

const SHADER: &str = r#"
struct View {
    a: vec4<f32>, // offset x, offset y (world), scale (device px per unit), 1 = linear output
    b: vec4<f32>, // canvas centre x, y (device px), screen w, h (device px)
    c: vec4<f32>, // pixels per point, dash period in points (0 = solid)
    d: vec4<f32>, // transform linear part: a, b, c, d (x' = a x + c y, y' = b x + d y)
    e: vec4<f32>, // transform translation x, y (world, origin-relative)
};
@group(0) @binding(0) var<uniform> view: View;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    // Device pixels along a wide line from its start (dashing).
    @location(1) along: f32,
};

fn to_px(p: vec2<f32>) -> vec2<f32> {
    let q = vec2<f32>(view.d.x * p.x + view.d.z * p.y, view.d.y * p.x + view.d.w * p.y) + view.e.xy;
    let w = (q + view.a.xy) * view.a.z;
    return vec2<f32>(view.b.x + w.x, view.b.y - w.y);
}

fn px_to_clip(px: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(px.x / view.b.z * 2.0 - 1.0, 1.0 - px.y / view.b.w * 2.0, 0.0, 1.0);
}

// `c` is premultiplied sRGB; a linear target gets it linearised, still premultiplied.
fn out_color(c: vec4<f32>) -> vec4<f32> {
    if (view.a.w > 0.5) {
        let s = c.rgb / max(c.a, 0.0001);
        let lo = s / 12.92;
        let hi = pow((s + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
        return vec4<f32>(select(hi, lo, s <= vec3<f32>(0.04045)) * c.a, c.a);
    }
    return c;
}

@vertex
fn vs_line(@location(0) pos: vec2<f32>, @location(1) color: vec4<f32>) -> VOut {
    var o: VOut;
    o.pos = px_to_clip(to_px(pos));
    o.color = out_color(color);
    o.along = 0.0;
    return o;
}

@vertex
fn vs_quad(
    @builtin(vertex_index) vi: u32,
    @location(0) a: vec2<f32>,
    @location(1) b: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) width: f32,
    @location(4) start: f32,
) -> VOut {
    let pa = to_px(a);
    let pb = to_px(b);
    let d = pb - pa;
    let len = length(d);
    var dir = vec2<f32>(1.0, 0.0);
    if (len > 0.0001) {
        dir = d / len;
    }
    let n = vec2<f32>(-dir.y, dir.x);
    // Width arrives in points.
    let hw = 0.5 * width * view.c.x;
    let t = select(0.0, 1.0, vi == 1u || vi == 4u || vi == 5u);
    let s = select(-1.0, 1.0, vi == 2u || vi == 3u || vi == 5u);
    let along = mix(pa - dir * hw, pb + dir * hw, t);
    var o: VOut;
    o.pos = px_to_clip(along + n * hw * s);
    o.color = out_color(color);
    o.along = start * view.a.z + mix(-hw, len + hw, t);
    return o;
}

@fragment
fn fs_main(v: VOut) -> @location(0) vec4<f32> {
    if (view.c.y > 0.0) {
        // 6 on, 4 off (as the CPU selection highlight's dashes).
        if (fract(v.along / (view.c.y * view.c.x)) > 0.6) {
            discard;
        }
    }
    return v.color;
}
"#;

fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![0 => Float32x2, 1 => Unorm8x4];
    wgpu::VertexBufferLayout { array_stride: VERTEX_SIZE as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &ATTRS }
}

fn instance_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4, 3 => Float32, 4 => Float32];
    wgpu::VertexBufferLayout { array_stride: INSTANCE_SIZE as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &ATTRS }
}

impl Resources {
    fn new(device: &wgpu::Device, target: GpuTarget) -> Self {
        let module =
            device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cad_canvas"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cad_canvas"), entries: &[entry(0)] });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cad_canvas"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let layer = || {
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cad_canvas_view"),
                size: UNIFORM_SIZE,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cad_canvas"),
                layout: &bgl,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
            });
            Layer { uniform, bind_group, key: None, lines: Vec::new(), tris: Vec::new(), quads: Vec::new(), breaks: Vec::new() }
        };
        // A render pass with a stencil buffer needs every pipeline to name its format; only the
        // clipped-viewport pipelines read or write it.
        let face = |compare, pass_op| wgpu::StencilFaceState {
            compare,
            fail_op: wgpu::StencilOperation::Keep,
            depth_fail_op: wgpu::StencilOperation::Keep,
            pass_op,
        };
        let stencil_state = |s: Stencil| {
            target.stencil.map(|format| {
                let stencil = match s {
                    Stencil::Off => wgpu::StencilState::default(),
                    Stencil::Mask => {
                        let f = face(wgpu::CompareFunction::Always, wgpu::StencilOperation::Invert);
                        wgpu::StencilState { front: f, back: f, read_mask: 1, write_mask: 1 }
                    }
                    Stencil::Inside => {
                        let f = face(wgpu::CompareFunction::Equal, wgpu::StencilOperation::Keep);
                        wgpu::StencilState { front: f, back: f, read_mask: 1, write_mask: 0 }
                    }
                };
                wgpu::DepthStencilState {
                    format,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil,
                    bias: wgpu::DepthBiasState::default(),
                }
            })
        };
        let pipeline = |label: &str, vs: &str, topology: wgpu::PrimitiveTopology, buffer: wgpu::VertexBufferLayout<'static>, s: Stencil| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    buffers: &[Some(buffer)],
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState { topology, ..Default::default() },
                depth_stencil: stencil_state(s),
                multisample: wgpu::MultisampleState { count: 1, mask: !0, alpha_to_coverage_enabled: false },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target.format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: if s == Stencil::Mask { wgpu::ColorWrites::empty() } else { wgpu::ColorWrites::ALL },
                    })],
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        use wgpu::PrimitiveTopology::{LineList, TriangleList};

        let module_3d = device
            .create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cad_canvas_3d"), source: wgpu::ShaderSource::Wgsl(SHADER_3D.into()) });
        let bgl_3d = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("cad_canvas_3d"), entries: &[entry(0)] });
        let layout_3d = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cad_canvas_3d"),
            bind_group_layouts: &[Some(&bgl_3d)],
            immediate_size: 0,
        });
        let uniform3d = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cad_canvas_view3d"),
            size: 96,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group3d = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cad_canvas_3d"),
            layout: &bgl_3d,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform3d.as_entire_binding() }],
        });

        let tri3d_pipeline = target.stencil.filter(|f| f.has_depth_aspect()).map(|format| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cad_3d_tris"),
                layout: Some(&layout_3d),
                vertex: wgpu::VertexState {
                    module: &module_3d,
                    entry_point: Some("vs_3d"),
                    buffers: &[Some(vertex3d_layout())],
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState { constant: 2, slope_scale: 1.5, clamp: 0.0 },
                }),
                multisample: wgpu::MultisampleState { count: 1, mask: !0, alpha_to_coverage_enabled: false },
                fragment: Some(wgpu::FragmentState {
                    module: &module_3d,
                    entry_point: Some("fs_3d"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target.format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        });

        let line3d_pipeline = target.stencil.filter(|f| f.has_depth_aspect()).map(|format| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cad_3d_lines"),
                layout: Some(&layout_3d),
                vertex: wgpu::VertexState {
                    module: &module_3d,
                    entry_point: Some("vs_3d"),
                    buffers: &[Some(vertex3d_layout())],
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::LineList, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState { count: 1, mask: !0, alpha_to_coverage_enabled: false },
                fragment: Some(wgpu::FragmentState {
                    module: &module_3d,
                    entry_point: Some("fs_3d"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target.format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        });

        let smooth3d_pipeline = target.stencil.filter(|f| f.has_depth_aspect()).map(|format| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cad_3d_silhouettes"),
                layout: Some(&layout_3d),
                vertex: wgpu::VertexState {
                    module: &module_3d,
                    entry_point: Some("vs_smooth"),
                    buffers: &[Some(smooth_layout())],
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::LineList, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState { count: 1, mask: !0, alpha_to_coverage_enabled: false },
                fragment: Some(wgpu::FragmentState {
                    module: &module_3d,
                    entry_point: Some("fs_3d"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target.format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        });

        Resources {
            line_pipeline: pipeline("cad_lines", "vs_line", LineList, vertex_layout(), Stencil::Off),
            tri_pipeline: pipeline("cad_fills", "vs_line", TriangleList, vertex_layout(), Stencil::Off),
            quad_pipeline: pipeline("cad_quads", "vs_quad", TriangleList, instance_layout(), Stencil::Off),
            clipped: target.stencil.map(|_| ClipPipelines {
                mask: pipeline("cad_clip_mask", "vs_line", TriangleList, vertex_layout(), Stencil::Mask),
                line: pipeline("cad_clip_lines", "vs_line", LineList, vertex_layout(), Stencil::Inside),
                tri: pipeline("cad_clip_fills", "vs_line", TriangleList, vertex_layout(), Stencil::Inside),
                quad: pipeline("cad_clip_quads", "vs_quad", TriangleList, instance_layout(), Stencil::Inside),
            }),
            linear_out: target.format.is_srgb(),
            layers: (0..=LAYER_MASK).map(|_| layer()).collect(),
            tri3d_pipeline,
            line3d_pipeline,
            smooth3d_pipeline,
            uniform3d: Some(uniform3d),
            bind_group3d: Some(bind_group3d),
            timer: GpuTimer::new(device),
        }
    }
}

fn upload(device: &wgpu::Device, label: &str, bytes: &[u8], stride: usize, usage: wgpu::BufferUsages) -> Vec<Batch> {
    bytes
        .chunks(CHUNK * stride)
        .filter(|c| c.len() >= stride)
        .map(|c| Batch {
            buffer: device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: c, usage }),
            count: u32::try_from(c.len() / stride).unwrap_or(0),
        })
        .collect()
}

/// GPU trouble wgpu reported: uncaptured errors (validation, out of memory) and the device being
/// lost (a driver reset or a hung GPU). wgpu's default handler panics on the first uncaptured
/// error, closing the app with any unsaved work (#602); the handlers [`install`] registers record
/// them here instead, and the app autosaves and tells the user (see `CadApp::gpu_fault_tick`).
#[derive(Debug, Default)]
pub struct GpuFaults {
    state: Mutex<FaultState>,
}

#[derive(Debug, Default)]
struct FaultState {
    errors: u64,
    errors_seen: u64,
    lost: bool,
    lost_seen: bool,
    last: String,
}

/// What [`GpuFaults::take`] reports.
#[derive(Clone, Debug, PartialEq)]
pub struct GpuFault {
    /// Uncaptured errors so far (an invalid resource can fail again every frame).
    pub errors: u64,
    /// The device was lost: nothing more can be drawn until the app restarts.
    pub lost: bool,
    /// The latest error or device-lost message.
    pub message: String,
}

impl GpuFaults {
    /// Errors logged in full before only every 1000th is (a repeating error would flood the log).
    const LOGGED: u64 = 10;

    pub fn error(&self, message: String) {
        let Ok(mut s) = self.state.lock() else { return };
        s.errors += 1;
        if s.errors <= Self::LOGGED || s.errors % 1000 == 0 {
            log::error!("wgpu error #{}: {message}", s.errors);
        }
        s.last = message;
    }

    pub fn device_lost(&self, reason: wgpu::DeviceLostReason, message: String) {
        // `Destroyed` is the device being dropped on purpose (the app closing), not a failure.
        if reason == wgpu::DeviceLostReason::Destroyed {
            return;
        }
        log::error!("wgpu device lost ({reason:?}): {message}");
        let Ok(mut s) = self.state.lock() else { return };
        s.lost = true;
        s.last = message;
    }

    /// Faults reported since the last call, if any.
    pub fn take(&self) -> Option<GpuFault> {
        let Ok(mut s) = self.state.lock() else { return None };
        if s.errors == s.errors_seen && s.lost == s.lost_seen {
            return None;
        }
        s.errors_seen = s.errors;
        s.lost_seen = s.lost;
        Some(GpuFault { errors: s.errors, lost: s.lost, message: s.last.clone() })
    }
}

/// Create the canvas pipelines in the renderer's callback resources, and report wgpu errors and
/// device loss to `faults` instead of panicking. Call once with the app's render state (eframe
/// `CreationContext::wgpu_render_state`) and the format of its render pass's stencil buffer,
/// if it has one (eframe `NativeOptions::stencil_buffer`).
pub fn install(rs: &egui_wgpu::RenderState, faults: &Arc<GpuFaults>, stencil: Option<wgpu::TextureFormat>) -> GpuTarget {
    let f = Arc::clone(faults);
    rs.device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| f.error(e.to_string())));
    let f = Arc::clone(faults);
    rs.device.set_device_lost_callback(move |reason, message| f.device_lost(reason, message));
    let target = GpuTarget { format: rs.target_format, stencil: stencil.filter(|s| s.has_stencil_aspect()) };
    let res = Resources::new(&rs.device, target);
    rs.renderer.write().callback_resources.insert(res);
    log::info!("gpu canvas: target {:?}, stencil {:?}", rs.target_format, target.stencil);
    target
}

impl egui_wgpu::CallbackTrait for CanvasCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(res) = resources.get_mut::<Resources>() else { return Vec::new() };
        let linear_out = res.linear_out;
        let Some(res) = res.layers.get_mut(self.layer) else { return Vec::new() };
        if res.key != Some(self.key) {
            let pending = self.slot.lock().ok().and_then(|mut s| s.take());
            if let Some(mut m) = pending {
                if m.uploaded.is_none() {
                    m.upload_now(device);
                }
                if let Some(u) = m.uploaded {
                    (res.lines, res.tris, res.quads) = (u.lines, u.tris, u.quads);
                }
                res.breaks = m.breaks;
                res.key = Some(self.key);
            }
        }
        let ppp = screen.pixels_per_point;
        let [w, h] = screen.size_in_pixels;
        let a = [self.offset[0], self.offset[1], self.scale * ppp, if linear_out { 1.0 } else { 0.0 }];
        let b = [self.center[0] * ppp, self.center[1] * ppp, w.max(1) as f32, h.max(1) as f32];
        let c = [ppp, self.dash, 0.0, 0.0];
        let [ma, mb, mc, md, tx, ty] = self.xform;
        let d = [ma, mb, mc, md];
        let e = [tx, ty, 0.0, 0.0];
        let bytes: Vec<u8> = a.iter().chain(&b).chain(&c).chain(&d).chain(&e).flat_map(|v| v.to_le_bytes()).collect();
        queue.write_buffer(&res.uniform, 0, &bytes);
        Vec::new()
    }

    fn paint(&self, info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        let Some(shared) = resources.get::<Resources>() else { return };
        let Some(res) = shared.layers.get(self.layer) else { return };
        if res.key != Some(self.key) {
            return;
        }
        let [sw, sh] = info.screen_size_px;
        if sw == 0 || sh == 0 {
            return;
        }
        // Whole-screen device pixels; egui already set the scissor to the canvas clip rect.
        pass.set_viewport(0.0, 0.0, sw as f32, sh as f32, 0.0, 1.0);
        pass.set_bind_group(0, &res.bind_group, &[]);
        let (tri, line, quad) = match (self.stencil, &shared.clipped) {
            (Stencil::Off, _) => (&shared.tri_pipeline, &shared.line_pipeline, &shared.quad_pipeline),
            // The outline is all triangles.
            (Stencil::Mask, Some(c)) => (&c.mask, &c.mask, &c.mask),
            (Stencil::Inside, Some(c)) => (&c.tri, &c.line, &c.quad),
            // No stencil buffer: the canvas never asks for these.
            (_, None) => return,
        };
        if self.stencil != Stencil::Off {
            pass.set_stencil_reference(1);
        }
        let mask = self.stencil == Stencil::Mask;
        // Draw-order groups split at each wipeout; without wipeouts there is one group.
        let total = |bs: &[Batch]| bs.iter().map(|b| b.count as usize).sum::<usize>();
        let all = [total(&res.tris), if mask { 0 } else { total(&res.lines) }, if mask { 0 } else { total(&res.quads) }];
        let mut from = [0usize; 3];
        for to in res.breaks.iter().copied().chain(std::iter::once(all)) {
            for (i, (pipeline, batches)) in [(tri, &res.tris), (line, &res.lines), (quad, &res.quads)].into_iter().enumerate() {
                let parts = batch_ranges(batches.iter().map(|b| b.count), from[i]..to[i]);
                if parts.is_empty() {
                    continue;
                }
                pass.set_pipeline(pipeline);
                for (j, r) in parts {
                    let Some(b) = batches.get(j) else { continue };
                    pass.set_vertex_buffer(0, b.buffer.slice(..));
                    // Quads are instanced: six vertices per instance.
                    if i == 2 { pass.draw(0..6, r) } else { pass.draw(r, 0..1) }
                }
            }
            from = to;
        }
    }
}

/// How many times to draw one-pixel lines so they look `px` physical pixels wide.
fn line_copies(px: f32) -> u32 {
    if px < 1.5 {
        1
    } else if px < 2.5 {
        3
    } else {
        5
    }
}

/// GPU time of the 3D pass: a timestamp before and after its draws, read back one or more frames
/// later. Only on adapters that can write timestamps inside a render pass.
struct GpuTimer {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    state: Arc<AtomicU8>,
    /// The frame whose pass holds the queries (one pair per frame), and whether they are unread.
    frame: AtomicU64,
    written: AtomicBool,
    copied_at: u64,
}

const TIMER_IDLE: u8 = 0;
const TIMER_COPIED: u8 = 1;
const TIMER_MAPPING: u8 = 2;
const TIMER_MAPPED: u8 = 3;

impl GpuTimer {
    fn new(device: &wgpu::Device) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES) {
            return None;
        }
        let buffer = |label, usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: 32, usage, mapped_at_creation: false });
        Some(Self {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("cad_3d_time"), ty: wgpu::QueryType::Timestamp, count: 4 }),
            resolve: buffer("cad_3d_time_resolve", wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            read: buffer("cad_3d_time_read", wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
            state: Arc::new(AtomicU8::new(TIMER_IDLE)),
            frame: AtomicU64::new(u64::MAX),
            written: AtomicBool::new(false),
            copied_at: 0,
        })
    }

    /// Advance the read-back; called from `prepare`, before this frame's pass.
    fn poll(&mut self, frame: u64, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, stats: &GpuStats) {
        match self.state.load(Ordering::Acquire) {
            TIMER_IDLE if self.written.swap(false, Ordering::AcqRel) => {
                encoder.resolve_query_set(&self.queries, 0..4, &self.resolve, 0);
                encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.read, 0, 32);
                self.copied_at = frame;
                self.state.store(TIMER_COPIED, Ordering::Release);
            }
            // Mapping must wait until the copy has been submitted: a later frame.
            TIMER_COPIED if frame > self.copied_at => {
                self.state.store(TIMER_MAPPING, Ordering::Release);
                let state = self.state.clone();
                self.read.slice(..).map_async(wgpu::MapMode::Read, move |done| {
                    state.store(if done.is_ok() { TIMER_MAPPED } else { TIMER_IDLE }, Ordering::Release);
                });
            }
            TIMER_MAPPED => {
                if let Ok(data) = self.read.slice(..).get_mapped_range() {
                    let at = |i: usize| data.get(i * 8..i * 8 + 8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes);
                    if let (Some(start), Some(faces), Some(edges), Some(end)) = (at(0), at(1), at(2), at(3)) {
                        let period = f64::from(queue.get_timestamp_period());
                        let us = |from: u64, to: u64| (to.saturating_sub(from) as f64 * period / 1e3) as u64;
                        stats.set_gpu(us(start, end));
                        stats.set_gpu_parts([us(start, faces), us(faces, edges), us(edges, end)]);
                    }
                }
                self.read.unmap();
                self.state.store(TIMER_IDLE, Ordering::Release);
            }
            _ => {}
        }
    }

    /// Write the first (`end` false) or second timestamp, for the first 3D view of the frame.
    fn mark(&self, frame: u64, pass: &mut wgpu::RenderPass<'static>) -> bool {
        if self.state.load(Ordering::Acquire) != TIMER_IDLE || self.frame.swap(frame, Ordering::AcqRel) == frame {
            return false;
        }
        pass.write_timestamp(&self.queries, 0);
        true
    }

    /// The end of the faces (1) and of the edges (2).
    fn stamp(&self, pass: &mut wgpu::RenderPass<'static>, at: u32) {
        pass.write_timestamp(&self.queries, at);
    }

    fn finish(&self, pass: &mut wgpu::RenderPass<'static>) {
        pass.write_timestamp(&self.queries, 3);
        self.written.store(true, Ordering::Release);
    }
}

pub struct Spatial3dCallback {
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub view_dir: [f32; 3],
    pub scale: f32,
    pub center: [f32; 2],
    /// The mesh origin relative to the middle of the visible depth, on the camera axis.
    pub offset: [f32; 3],
    /// Half the visible depth, in drawing units.
    pub depth_range: f32,
    /// The drawing's geometry in view, in draw order, each with the level of detail to draw.
    pub scene: Vec<(Arc<Chunk3d>, usize)>,
    /// What follows the camera (point markers, curves tessellated to the zoom).
    pub view: Option<Arc<Chunk3d>>,
    /// The selected objects again, in their highlight colour.
    pub overlay: Option<Arc<Chunk3d>>,
    /// The outline of the hovered solid and its width in points.
    pub hover: Option<(Arc<Chunk3d>, f32)>,
    pub stats: Arc<GpuStats>,
    /// The frame this is drawn in.
    pub frame: u64,
    /// What a benchmark leaves out, to measure what each part costs.
    pub debug: PassDebug,
}

/// Switches of `ui.cameraBench`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PassDebug {
    pub no_faces: bool,
    pub no_edges: bool,
    pub no_silhouettes: bool,
    /// Draw into half the width and height: the same vertices over a quarter of the pixels.
    pub half_resolution: bool,
}

impl Spatial3dCallback {
    fn chunks(&self) -> impl Iterator<Item = &Arc<Chunk3d>> {
        self.scene.iter().map(|(chunk, _)| chunk).chain(&self.view).chain(&self.overlay).chain(self.hover.as_ref().map(|(chunk, _)| chunk))
    }
}

impl egui_wgpu::CallbackTrait for Spatial3dCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &egui_wgpu::ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(res) = resources.get_mut::<Resources>() else { return Vec::new() };
        let started = now_ms();
        if let Some(timer) = &mut res.timer {
            timer.poll(self.frame, queue, encoder, &self.stats);
        }
        // Chunks built on the UI thread (or where there are no threads) are uploaded here.
        let upload = now_ms();
        // Every chunk, not only up to the first that needed it.
        if self.chunks().map(|chunk| chunk.upload(device)).filter(|uploaded| *uploaded).count() > 0 {
            self.stats.add_upload(now_ms() - upload);
        }
        if let Some(uniform) = &res.uniform3d {
            let ppp = screen.pixels_per_point;
            let [sw, sh] = screen.size_in_pixels;
            let linear_out = if res.linear_out { 1.0f32 } else { 0.0f32 };
            let v_depth = [0.0, 0.0, 0.0, self.depth_range];
            let v_right = [self.right[0], self.right[1], self.right[2], self.scale * ppp];
            let v_up = [self.up[0], self.up[1], self.up[2], 0.0];
            let v_view = [self.view_dir[0], self.view_dir[1], self.view_dir[2], 0.0];
            let v_screen = [self.center[0] * ppp, self.center[1] * ppp, sw.max(1) as f32, sh.max(1) as f32];
            let v_offset = [self.offset[0], self.offset[1], self.offset[2], linear_out];

            let bytes: Vec<u8> =
                v_depth.iter().chain(&v_right).chain(&v_up).chain(&v_view).chain(&v_screen).chain(&v_offset).flat_map(|v| v.to_le_bytes()).collect();
            queue.write_buffer(uniform, 0, &bytes);
        }
        self.stats.add_prepare(now_ms() - started);
        Vec::new()
    }

    fn paint(&self, info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        let Some(shared) = resources.get::<Resources>() else { return };
        let [sw, sh] = info.screen_size_px;
        if sw == 0 || sh == 0 {
            return;
        }
        let Some(bg3d) = &shared.bind_group3d else { return };
        let (Some(tri), Some(line), Some(smooth)) = (&shared.tri3d_pipeline, &shared.line3d_pipeline, &shared.smooth3d_pipeline) else { return };
        let part = if self.debug.half_resolution { 0.5 } else { 1.0 };
        pass.set_viewport(0.0, 0.0, sw as f32 * part, sh as f32 * part, 0.0, 1.0);
        pass.set_bind_group(0, bg3d, &[]);
        let timed = shared.timer.as_ref().filter(|timer| timer.mark(self.frame, pass));

        let scene = || self.scene.iter().filter_map(|(c, level)| c.level_buffers(*level));
        let view = self.view.as_ref().and_then(|c| c.level_buffers(0));
        let overlay = self.overlay.as_ref().and_then(|c| c.level_buffers(0));
        // Faces first, then the edges over them; the highlight colours over the scene's own.
        pass.set_pipeline(tri);
        for b in scene().chain(overlay).flat_map(|c| &c.tris).filter(|_| !self.debug.no_faces) {
            pass.set_vertex_buffer(0, b.buffer.slice(..));
            pass.draw(0..b.count, 0..1);
        }
        if let Some(timer) = timed {
            timer.stamp(pass, 1);
        }
        pass.set_pipeline(line);
        for b in scene().chain(view).chain(overlay).flat_map(|c| &c.lines).filter(|_| !self.debug.no_edges) {
            pass.set_vertex_buffer(0, b.buffer.slice(..));
            pass.draw(0..b.count, 0..1);
        }
        if let Some(timer) = timed {
            timer.stamp(pass, 2);
        }
        pass.set_pipeline(smooth);
        for b in scene().chain(overlay).flat_map(|c| &c.smooth).filter(|_| !self.debug.no_silhouettes) {
            pass.set_vertex_buffer(0, b.buffer.slice(..));
            pass.draw(0..2, 0..b.count);
        }
        // The hovered solid's outline, over its own edges but behind the faces in front.
        if let Some((chunk, width)) = &self.hover
            && let Some(c) = chunk.level_buffers(0)
        {
            let copies = line_copies(width * info.pixels_per_point);
            pass.set_pipeline(line);
            for b in &c.lines {
                pass.set_vertex_buffer(0, b.buffer.slice(..));
                pass.draw(0..b.count, 0..copies);
            }
            pass.set_pipeline(smooth);
            for b in &c.smooth {
                pass.set_vertex_buffer(0, b.buffer.slice(..));
                pass.draw(0..2 * copies, 0..b.count);
            }
        }
        if let Some(timer) = timed {
            timer.finish(pass);
        }
    }
}

/// For batches holding `counts` vertices (or instances) each: the batch indices and the ranges
/// within them that cover `range` of the batches laid end to end.
fn batch_ranges(counts: impl IntoIterator<Item = u32>, range: std::ops::Range<usize>) -> Vec<(usize, std::ops::Range<u32>)> {
    let mut out = Vec::new();
    let mut off = 0usize;
    for (j, n) in counts.into_iter().enumerate() {
        let n = n as usize;
        let (lo, hi) = (range.start.max(off), range.end.min(off + n));
        if lo < hi {
            out.push((j, (lo - off) as u32..(hi - off) as u32));
        }
        off += n;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadcraft_doc::Handle;
    use cadcraft_render::DPrim;

    #[test]
    fn surface_config_prefers_low_latency_where_asked_and_honours_override() {
        use wgpu::PresentMode::{AutoNoVsync, AutoVsync};
        assert_eq!(surface_config(None, true).present_mode, AutoNoVsync);
        assert_eq!(surface_config(None, false).present_mode, AutoVsync);
        for on in ["1", "on", " TRUE ", "yes"] {
            assert_eq!(surface_config(Some(on), true).present_mode, AutoVsync, "{on}");
        }
        for off in ["0", "Off", "false", "no"] {
            assert_eq!(surface_config(Some(off), false).present_mode, AutoNoVsync, "{off}");
        }
        assert_eq!(surface_config(Some("maybe"), true).present_mode, AutoNoVsync);
        assert_eq!(surface_config(Some(""), false).present_mode, AutoVsync);
        assert_eq!(surface_config(None, true).desired_maximum_frame_latency, Some(1));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn frame_cap_waits_out_the_minimum_interval_only() {
        use std::time::{Duration, Instant};
        let mut cap = FrameCap::new(250); // 4 ms
        let t0 = Instant::now();
        assert_eq!(cap.wait_at(t0), Duration::ZERO, "first frame never waits");
        assert_eq!(cap.wait_at(t0 + Duration::from_millis(1)), Duration::from_millis(3));
        // That frame started at 4 ms; the next one 10 ms later is long past the interval.
        assert_eq!(cap.wait_at(t0 + Duration::from_millis(14)), Duration::ZERO);
        assert_eq!(cap.wait_at(t0 + Duration::from_millis(18)), Duration::ZERO);
        assert_eq!(FrameCap::new(0).min, Duration::from_secs(1));
    }

    fn list() -> DisplayList {
        let mut l = DisplayList {
            verts: vec![Vec2::new(1e6, 1e6), Vec2::new(1e6 + 1.0, 1e6), Vec2::new(1e6 + 1.0, 1e6 + 1.0), Vec2::new(5.0, 5.0)],
            tris: vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0)],
            ..Default::default()
        };
        let p = |kind, start, len, lw| DPrim { handle: Handle(1), color: Rgb(255, 255, 255), aci7: true, lw, transparency: 0, kind, start, len };
        l.prims =
            vec![p(Kind::Polyline, 0, 3, 0.0), p(Kind::Tris, 0, 3, 0.0), p(Kind::Point, 3, 1, 0.0), p(Kind::Infinite { ray: false }, 0, 2, 0.0)];
        for v in l.verts.clone() {
            l.bounds.add(v);
        }
        l
    }

    #[test]
    fn highlight_dashes_run_on_along_each_polyline() {
        let l = list();
        // The 3-point polyline (two unit segments) and the point marker.
        let m = build_highlight_mesh(&l, &[0, 2], Vec2::new(1e6, 1e6), [1, 2, 3, 255], 1.5, true);
        assert_eq!(m.quad_instances(), 3);
        let start = |i: usize| {
            let o = i * INSTANCE_SIZE + 24;
            f32::from_le_bytes([m.quads[o], m.quads[o + 1], m.quads[o + 2], m.quads[o + 3]])
        };
        assert_eq!([start(0), start(1), start(2)], [0.0, 1.0, 0.0]);
        assert!(m.lines.is_empty() && m.tris.is_empty());
    }

    #[test]
    fn highlight_fills_fills_and_outlines_wipeouts() {
        let mut l = list();
        // The filled triangle (0,0) (1,0) (0,1) is filled in the highlight colour...
        let m = build_highlight_mesh(&l, &[1], Vec2::ZERO, [1, 2, 3, 255], 1.5, false);
        assert_eq!((m.tri_vertices(), m.quad_instances()), (3, 0));
        assert_eq!(&m.tris[8..12], &[1, 1, 2, 128], "in the highlight colour, see-through (premultiplied)");
        // ...or, dashed (SELECTIONEFFECT 0), outlined by its three edges, the dash running on.
        let m = build_highlight_mesh(&l, &[1], Vec2::ZERO, [1, 2, 3, 255], 1.5, true);
        assert_eq!((m.tri_vertices(), m.quad_instances()), (0, 3));
        let start = |i: usize| {
            let o = i * INSTANCE_SIZE + 24;
            f32::from_le_bytes([m.quads[o], m.quads[o + 1], m.quads[o + 2], m.quads[o + 3]])
        };
        let mut runs = [start(0), start(1), start(2)];
        runs.sort_by(f32::total_cmp);
        assert!(runs[0] == 0.0 && runs[1] > 0.9 && runs[2] > runs[1] + 0.9, "{runs:?}");
        // A wipeout would hide the drawing if filled: outlined either way.
        if let Some(p) = l.prims.get_mut(1) {
            p.kind = Kind::Mask;
        }
        let m = build_highlight_mesh(&l, &[1], Vec2::ZERO, [1, 2, 3, 255], 1.5, false);
        assert_eq!((m.tri_vertices(), m.quad_instances()), (0, 3));
    }

    #[test]
    fn rebuilding_dashed_fill_highlights_keeps_the_same_gpu_dash_positions() {
        let l = list();
        let expected = build_highlight_mesh(&l, &[1], Vec2::ZERO, [1, 2, 3, 255], 1.5, true);
        assert_eq!(expected.quad_instances(), 3);
        for _ in 0..64 {
            let rebuilt = build_highlight_mesh(&l, &[1], Vec2::ZERO, [1, 2, 3, 255], 1.5, true);
            assert_eq!(rebuilt.quads, expected.quads, "the same filled triangle must keep its segment positions, directions and dash offsets");
        }
    }

    #[test]
    fn mesh_counts_and_precision() {
        let l = list();
        let origin = Vec2::new(1e6, 1e6);
        let m = build_mesh(&l, origin, Rgb(255, 255, 255), false);
        assert_eq!(m.line_vertices(), 4, "two segments");
        assert_eq!(m.tri_vertices(), 3);
        assert_eq!(m.quad_instances(), 1, "the point marker");
        // First vertex is stored relative to the origin, so it's exactly zero.
        assert_eq!(&m.lines[0..8], &[0u8; 8]);
        // Colour 7 on a white background inverts to black (display_rgb).
        assert_eq!(&m.lines[8..12], &[0, 0, 0, 255]);
        let x = f32::from_le_bytes([m.lines[12], m.lines[13], m.lines[14], m.lines[15]]);
        assert_eq!(x, 1.0);
    }

    #[test]
    fn transparent_objects_get_premultiplied_alpha() {
        let mut l = list();
        for p in &mut l.prims {
            p.transparency = 50;
        }
        // Colour 7 on a black background is white: half of it, premultiplied.
        let m = build_mesh(&l, Vec2::ZERO, Rgb(0, 0, 0), false);
        assert_eq!(&m.lines[8..12], &[128, 128, 128, 128]);
        assert_eq!(&m.tris[8..12], &[128, 128, 128, 128]);
        // A wipeout's mask stays opaque.
        if let Some(p) = l.prims.get_mut(1) {
            p.kind = Kind::Mask;
        }
        let m = build_mesh(&l, Vec2::ZERO, Rgb(10, 20, 30), false);
        assert_eq!(&m.tris[8..12], &[10, 20, 30, 255]);
        assert_eq!(premultiplied(Rgb(255, 0, 0), 255), [255, 0, 0, 255], "opaque colours are unchanged");
    }

    #[test]
    fn lineweights_become_quads() {
        let mut l = list();
        if let Some(p) = l.prims.first_mut() {
            p.lw = 0.7;
        }
        let m = build_mesh(&l, Vec2::ZERO, Rgb(0, 0, 0), true);
        assert_eq!(m.line_vertices(), 0);
        assert_eq!(m.quad_instances(), 3);
        assert_eq!(wide_width(0.25, true), None, "thin lineweights stay hairlines");
        assert_eq!(wide_width(0.7, false), None);
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn shader_is_valid_for_webgpu_and_webgl2() {
        let module = naga::front::wgsl::parse_str(SHADER).unwrap();
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).unwrap();
        for (stage, entry) in
            [(naga::ShaderStage::Vertex, "vs_line"), (naga::ShaderStage::Vertex, "vs_quad"), (naga::ShaderStage::Fragment, "fs_main")]
        {
            let options = naga::back::glsl::Options { version: naga::back::glsl::Version::new_gles(300), ..Default::default() };
            let pipeline = naga::back::glsl::PipelineOptions { shader_stage: stage, entry_point: entry.into(), multiview: None };
            let mut out = String::new();
            let mut w =
                naga::back::glsl::Writer::new(&mut out, &module, &info, &options, &pipeline, naga::proc::BoundsCheckPolicies::default()).unwrap();
            w.write().unwrap();
            assert!(out.contains("#version 300 es"), "{entry}");
        }
    }

    #[test]
    fn the_3d_shader_is_valid_for_webgpu_and_webgl2() {
        let module = naga::front::wgsl::parse_str(SHADER_3D).unwrap();
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).unwrap();
        for (stage, entry) in [(naga::ShaderStage::Vertex, "vs_3d"), (naga::ShaderStage::Vertex, "vs_smooth"), (naga::ShaderStage::Fragment, "fs_3d")]
        {
            let options = naga::back::glsl::Options { version: naga::back::glsl::Version::new_gles(300), ..Default::default() };
            let pipeline = naga::back::glsl::PipelineOptions { shader_stage: stage, entry_point: entry.into(), multiview: None };
            let mut out = String::new();
            let mut w =
                naga::back::glsl::Writer::new(&mut out, &module, &info, &options, &pipeline, naga::proc::BoundsCheckPolicies::default()).unwrap();
            w.write().unwrap();
            assert!(out.contains("#version 300 es"), "{entry}");
        }
    }

    #[test]
    fn origin_follows_deep_zoom() {
        let b = Bounds2::new(Vec2::new(0.0, 0.0), Vec2::new(1e6, 1e6));
        assert_eq!(choose_origin(&b, Vec2::new(10.0, 10.0), 1e5), b.center());
        let o = choose_origin(&b, Vec2::new(123_456.7, 654_321.2), 1.0);
        assert!((o.x - 123_456.7).abs() <= 32.0 && (o.y - 654_321.2).abs() <= 32.0);
        assert_eq!(choose_origin(&Bounds2::EMPTY, Vec2::new(1.0, 1.0), 1.0), Vec2::ZERO);
        assert_eq!(choose_origin(&b, Vec2::new(f64::NAN, 0.0), 1.0), b.center());
    }

    #[test]
    fn wipeout_masks_start_a_draw_order_group() {
        let mut l = list();
        if let Some(p) = l.prims.get_mut(1) {
            p.kind = Kind::Mask;
        }
        let bg = Rgb(10, 20, 30);
        let m = build_mesh(&l, Vec2::ZERO, bg, false);
        // The polyline's two segments come before the mask; the point marker after it.
        assert_eq!(m.breaks, vec![[0, 4, 0]]);
        assert_eq!(m.tri_vertices(), 3);
        assert_eq!(&m.tris[8..12], &[10, 20, 30, 255], "the mask takes the background colour");
        assert_eq!(m.quad_instances(), 1);
    }

    #[test]
    fn batch_ranges_cover_a_range_across_batches() {
        assert_eq!(batch_ranges([4, 4, 4], 2..9), vec![(0, 2..4), (1, 0..4), (2, 0..1)]);
        assert_eq!(batch_ranges([4, 4], 4..8), vec![(1, 0..4)]);
        assert!(batch_ranges([4, 4], 3..3).is_empty());
        assert!(batch_ranges([], 0..5).is_empty());
    }
}
