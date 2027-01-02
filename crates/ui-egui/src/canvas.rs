//! The drawing area: grid, entities, selection highlighting, grips, rubber bands, object-snap
//! markers, crosshair cursor, ViewCube, UCS icon and mouse handling.

use cadcraft_color::Rgb;
use cadcraft_doc::Handle;
use cadcraft_engine::Input;
use cadcraft_engine::snap::{self, SnapHit};
use cadcraft_geom::{Bounds2, OrbitCamera, Vec2, Vec3};
use cadcraft_render::{DisplayList, Kind};
use egui::{Color32, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use crate::CadApp;
use crate::theme::Tokens;

/// World ↔ screen transform for the canvas rect.
#[derive(Clone, Copy, Debug)]
pub struct Xf {
    pub rect: Rect,
    pub center: Vec2,
    /// Pixels (points) per drawing unit.
    pub scale: f64,
    pub camera: Option<OrbitCamera>,
}

impl Xf {
    pub fn to_screen(&self, p: Vec2) -> Pos2 {
        let c = self.rect.center();
        if let Some(cam) = &self.camera {
            let q = cam.project_point2(p);
            pos2(c.x + (q.x * self.scale) as f32, c.y - (q.y * self.scale) as f32)
        } else {
            pos2(c.x + ((p.x - self.center.x) * self.scale) as f32, c.y - ((p.y - self.center.y) * self.scale) as f32)
        }
    }
    pub fn to_screen3(&self, p: Vec3) -> Pos2 {
        let c = self.rect.center();
        if let Some(cam) = &self.camera {
            let q = cam.project_point(p);
            pos2(c.x + (q.x * self.scale) as f32, c.y - (q.y * self.scale) as f32)
        } else {
            pos2(c.x + ((p.x - self.center.x) * self.scale) as f32, c.y - ((p.y - self.center.y) * self.scale) as f32)
        }
    }
    pub fn to_world(&self, p: Pos2) -> Vec2 {
        let c = self.rect.center();
        let q = Vec2::new(f64::from(p.x - c.x) / self.scale, -f64::from(p.y - c.y) / self.scale);
        if let Some(cam) = &self.camera { cam.unproject_to_plane(q) } else { self.center + q }
    }
    pub fn to_world3(&self, p: Pos2, plane: cadcraft_geom::DrawingPlane) -> Vec3 {
        self.to_world3_at(p, plane, 0.0)
    }
    pub fn to_world3_at(&self, p: Pos2, plane: cadcraft_geom::DrawingPlane, offset: f64) -> Vec3 {
        let c = self.rect.center();
        let q = Vec2::new(f64::from(p.x - c.x) / self.scale, -f64::from(p.y - c.y) / self.scale);
        if let Some(cam) = &self.camera {
            cam.unproject_to_drawing_plane_at(q, plane, offset)
        } else {
            match plane {
                cadcraft_geom::DrawingPlane::XY => Vec3::new(self.center.x + q.x, self.center.y + q.y, offset),
                cadcraft_geom::DrawingPlane::XZ => Vec3::new(self.center.x + q.x, offset, self.center.y + q.y),
                cadcraft_geom::DrawingPlane::YZ => Vec3::new(offset, self.center.x + q.x, self.center.y + q.y),
            }
        }
    }
    pub fn to_world3_with_offset(&self, p: Pos2, plane: cadcraft_geom::DrawingPlane, offset: f64) -> Option<Vec3> {
        let c = self.rect.center();
        let q = Vec2::new(f64::from(p.x - c.x) / self.scale, -f64::from(p.y - c.y) / self.scale);
        if let Some(cam) = &self.camera {
            cam.unproject_to_plane_with_offset(q, plane, offset)
        } else {
            Some(match plane {
                cadcraft_geom::DrawingPlane::XY => Vec3::new(self.center.x + q.x, self.center.y + q.y, offset),
                cadcraft_geom::DrawingPlane::XZ => Vec3::new(self.center.x + q.x, offset, self.center.y + q.y),
                cadcraft_geom::DrawingPlane::YZ => Vec3::new(offset, self.center.x + q.x, self.center.y + q.y),
            })
        }
    }
    pub fn world_bounds(&self) -> Bounds2 {
        let p0 = self.to_world(self.rect.left_bottom());
        let p1 = self.to_world(self.rect.right_top());
        let p2 = self.to_world(self.rect.left_top());
        let p3 = self.to_world(self.rect.right_bottom());
        Bounds2::from_points([p0, p1, p2, p3])
    }
}

/// What a display list was built from: drawing uid, revision, tessellation band, hatch level of
/// detail band, lineweight display, document and active viewport view (see [`ensure_list`]).
type ListKey = (u64, u64, i32, i32, bool, bool, usize, u64, bool);

/// Whether two list keys are for the same drawing content (they may differ only in the view).
fn same_content(a: &ListKey, b: &ListKey) -> bool {
    (a.0, a.1, a.4, a.5, a.6, a.7, a.8) == (b.0, b.1, b.4, b.5, b.6, b.7, b.8)
}

fn spatial_point_overlay(xf: &Xf) -> bool {
    xf.camera.as_ref().is_some_and(|camera| !camera.is_plan())
}

fn spatial_point_overlay_for_camera(camera: &OrbitCamera, doc: &cadcraft_doc::Drawing) -> bool {
    !camera.is_plan() && doc.header.i64("PDMODE", 0) & 32 != 0 && doc.header.i64("PDMODE", 0) & 31 != 1
}

/// Whether the spatial pass draws `entity` (rather than the 2D display list).
fn is_spatial_pass_entity(entity: &cadcraft_doc::Entity, point_overlay: bool) -> bool {
    use cadcraft_doc::EntityKind;
    match &entity.kind {
        EntityKind::Face3d(_) => true,
        EntityKind::Solid3d(s) => !s.faces.is_empty(),
        EntityKind::Line(l) => l.a.z != 0.0 || l.b.z != 0.0,
        EntityKind::Circle(c) => c.center.z.abs() > 1e-6 || !entity.common.extrusion.near(Vec3::Z, 1e-6),
        EntityKind::Ellipse(el) => el.is_spatial(entity.common.extrusion),
        EntityKind::Arc(a) => a.center.z.abs() > 1e-6 || !entity.common.extrusion.near(Vec3::Z, 1e-6),
        EntityKind::LwPolyline(pl) => pl.elevation.abs() > 1e-6 || !entity.common.extrusion.near(Vec3::Z, 1e-6),
        EntityKind::Polyline3d(pl) => pl.is_spatial(),
        EntityKind::Spline(s) => !s.is_planar(),
        EntityKind::Text(text) => text.insert.z.abs() > 1e-6 || !entity.common.extrusion.near(Vec3::Z, 1e-6),
        EntityKind::Point(p) => p.p.z.abs() > 1e-6 || point_overlay,
        _ => false,
    }
}

/// Embed a 2D plane coordinate `p` into 3D world coordinates for the given drawing plane and offset.
pub(crate) fn point_on_plane(p: Vec2, plane: cadcraft_geom::DrawingPlane, offset: f64) -> Vec3 {
    plane.embed(p, offset)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionWindow {
    pub anchor: Pos2,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VirtualNavState {
    pub is_orbit: bool,
    pub virtual_pos: Pos2,
    pub anchor_pos: Pos2,
    pub viewport_rect: Rect,
    pub doc_uid: u64,
    pub using_relative: bool,
}

/// True when the native Linux desktop runner uses the X11 backend (`with_x11()`), where
/// `winit 0.30` returns `ExternalError::NotSupported` for `CursorGrabMode::Locked` and
/// `CursorGrabMode::Confined` breaks passive XI2 button-release grabs. Under XWayland (and X11),
/// hiding the cursor (`CursorVisible(false)` + `CursorIcon::None`) and warping it to `anchor_pos`
/// via `ViewportCommand::CursorPosition(anchor_pos)` activates XWayland's
/// `xwl_pointer_warp_emulator` (`zwp_pointer_constraints_v1::lock_pointer`) and keeps the OS
/// pointer pinned inside the canvas without suppressing `XI_RawMotion` deltas or button release.
pub fn uses_x11_backend() -> bool {
    cfg!(all(unix, not(target_os = "macos"), not(target_arch = "wasm32")))
        && (std::env::var_os("CADCRAFT_X11").is_some()
            || (std::env::var_os("DISPLAY").is_some()
                && std::env::var_os("WAYLAND_DISPLAY").is_none()
                && std::env::var_os("CADCRAFT_WAYLAND").is_none()))
}

pub fn release_virtual_nav(ctx: &egui::Context, canvas: &mut CanvasState) {
    release_virtual_nav_mode(ctx, canvas, false);
}

pub fn release_virtual_nav_mode(ctx: &egui::Context, canvas: &mut CanvasState, force_visible: bool) {
    if canvas.virtual_nav.take().is_some() {
        crate::debug_cursor::trace_vnav_release(ctx, if force_visible { "release_force_visible" } else { "release_contextual" });
        ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(egui::viewport::CursorGrab::None));
        if force_visible {
            crate::debug_cursor::trace_cursor_visible_req(ctx, "release_virtual_nav", true);
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(true));
        }
    }
    canvas.pan_last = None;
}

pub fn wrap_virtual_cursor_pos(pos: Pos2, rect: Rect) -> Pos2 {
    let w = rect.width();
    let h = rect.height();
    if w <= 1.0 || h <= 1.0 {
        return pos;
    }
    let x = rect.min.x + (pos.x - rect.min.x).rem_euclid(w);
    let y = rect.min.y + (pos.y - rect.min.y).rem_euclid(h);
    Pos2::new(x, y)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TrackpadNavMode {
    #[default]
    Pan,
    Orbit,
}

impl TrackpadNavMode {
    pub fn toggle(self) -> Self {
        match self {
            TrackpadNavMode::Pan => TrackpadNavMode::Orbit,
            TrackpadNavMode::Orbit => TrackpadNavMode::Pan,
        }
    }
}

/// The 2D coordinate frame the engine tracker worked in for the current cursor resolution: how
/// the raw cursor point and the prompt base were expressed when `Session::snap_cursor` ran.
/// Tracking guides are lifted from this frame onto the real 3D anchor of the operation instead
/// of being projected onto the Z=0 floor (BUG-005).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum TrackFrame {
    /// World XY: spatial prompts (grip editing, MOVE…) and the plain no-base fallback
    /// (`Xf::to_world` unprojects onto the world XY plane).
    #[default]
    WorldXy,
    /// UCS-local coordinates: non-spatial prompts with an explicit (non-world) UCS.
    Ucs,
    /// Active drawing-plane coordinates at `offset`: LINE continuations and prompts with a 3D
    /// base on the world UCS.
    Plane(cadcraft_geom::DrawingPlane, f64),
}

impl TrackFrame {
    /// Embed a 2D vector of the tracker frame as a world-space vector (linear in `d`): the
    /// spatial direction of the tracked axis.
    fn dir3(self, app: &CadApp, d: Vec2) -> Vec3 {
        match self {
            TrackFrame::WorldXy => Vec3::new(d.x, d.y, 0.0),
            TrackFrame::Ucs => {
                let ucs = app.session.ucs();
                ucs.x_axis * d.x + ucs.y_axis * d.y
            }
            TrackFrame::Plane(plane, offset) => plane.embed(d, offset) - plane.embed(Vec2::ZERO, offset),
        }
    }

    /// Embed a 2D point of the tracker frame as a world point (the flat projection the guides
    /// used before BUG-005 was fixed).
    fn point3(self, app: &CadApp, p: Vec2) -> Vec3 {
        match self {
            TrackFrame::WorldXy => Vec3::new(p.x, p.y, 0.0),
            TrackFrame::Ucs => app.session.ucs().to_world2(p),
            TrackFrame::Plane(plane, offset) => plane.embed(p, offset),
        }
    }
}

#[derive(Default)]
pub struct CanvasState {
    pub list: Option<DisplayList>,
    key: ListKey,
    /// The area `list` was built for (hatch patterns exist only inside it); a view leaving it
    /// rebuilds the list.
    window: Option<Bounds2>,
    /// A rebuild for a new view running on a worker thread (see [`rebuild`]); `list` is drawn
    /// meanwhile.
    job: Option<rebuild::Job>,
    /// Bumped whenever `list` is rebuilt (identifies it for [`PrimIndex`]).
    list_gen: u64,
    prim_index: PrimIndex,
    /// Set when the app runs on wgpu: entities are drawn by [`crate::gpu`]; otherwise on the CPU.
    pub gpu: Option<crate::gpu::GpuTarget>,
    /// The wgpu device, for background rebuilds to create their buffers (see [`rebuild`]).
    pub gpu_device: Option<egui_wgpu::wgpu::Device>,
    /// The mesh last handed to the GPU (see [`crate::gpu::CanvasCallback::key`]).
    mesh_key: Option<u64>,
    mesh_slot: crate::gpu::MeshSlot,
    mesh_origin: Vec2,
    /// 3D spatial mesh on the GPU with hardware depth testing (see [`draw_spatial_gpu`]).
    spatial3d_key: Option<u64>,
    spatial3d_slot: crate::gpu::Mesh3dSlot,
    spatial3d_job: Option<MeshJob>,
    spatial3d_origin: Vec3,
    /// Times the 3D mesh was built, and its triangles, lines and solids.
    pub mesh3d_rebuilds: u64,
    pub mesh3d_counts: (u64, u64, u64),
    pub gpu_stats: std::sync::Arc<crate::perf::GpuStats>,
    /// The graphics adapter's name and backend.
    pub adapter: Option<(String, String)>,
    /// Edges of the hovered solid, hidden by the mesh like its own edges (see [`build_hover_mesh`]).
    hover3d_key: Option<u64>,
    hover3d_slot: crate::gpu::Mesh3dSlot,
    /// Model-space bounds used for the 3D depth range. The key follows the display list's
    /// content identity contract, so ordinary frames don't walk every entity again.
    spatial3d_extents_key: Option<(u64, u64, usize)>,
    spatial3d_extents_space: cadcraft_doc::Space,
    /// Bounds of every object in the 3D pass, for the depth range (see [`depth_window`]).
    spatial3d_bounds: Vec<cadcraft_doc::Bounds3>,
    /// Model center, the preferred 3D mesh origin (see [`spatial_mesh_origin`]).
    spatial3d_extents_center: Vec3,
    /// The dragged objects of a MOVE/COPY/ROTATE/SCALE preview, uploaded once per drag (see
    /// [`draw_drag_gpu`]).
    drag_key: Option<u64>,
    drag_slot: crate::gpu::MeshSlot,
    drag_origin: Vec2,
    /// The selection highlight on the GPU (see [`draw_highlight_gpu`]).
    hl_key: Option<u64>,
    hl_slot: crate::gpu::MeshSlot,
    hl_origin: Vec2,
    /// Selected infinite lines (clipped and drawn on the CPU each frame).
    hl_infinite: Vec<usize>,
    /// The selection and hover highlights inside the active MSPACE viewport (see [`VpHighlight`]).
    vp_sel: VpHighlight,
    vp_hover: VpHighlight,
    /// Model space seen through the active MSPACE viewport (see [`VpContent`]).
    vp: VpContent,
    /// Indices of infinite-line primitives in `list` (drawn on the CPU in GPU mode).
    infinite: Vec<usize>,
    /// Milliseconds spent converting the display list to vertex data (last rebuild).
    pub mesh_ms: f64,
    pub rect: Option<Rect>,
    pub zlock_btn_rect: Option<Rect>,
    pub xf: Option<Xf>,
    pub hover: Option<Handle>,
    pub snap: Option<SnapHit>,
    /// Effective cursor point after snaps/ortho/polar.
    pub cursor: Option<Vec2>,
    pub cursor3: Option<Vec3>,
    /// The polar or object snap tracking path(s) the cursor is on.
    pub track: Option<snap::tracking::Track>,
    /// The 2D frame the tracker worked in for the current `track`; the painted guides lift
    /// from it onto the real 3D anchor of the operation (see [`TrackFrame`], BUG-005).
    pub(crate) track_frame: TrackFrame,
    /// 3D tracking guides resolved by the canvas itself (Priority 2c: PAR, EXT and OTRACK
    /// alignment) through real 3D positions: (origin, unit direction) pairs. The 2D tracker
    /// never sees these resolutions, so without this field no guide would be painted for them
    /// (BUG-005 coherence: cursor, guide and stored point must agree).
    pub(crate) spatial_guides3: Vec<(Vec3, Vec3)>,
    /// Active 3D axis under ORTHO constraint (X, Y, or Z).
    pub active_axis_3d: Option<cadcraft_geom::Axis3D>,
    /// The soft Z-axis guide is snapping to the global Z = 0 crossing.
    pub axis_track_z_zero: bool,
    /// Graphical height adjustment manipulator active.
    pub height_adjust: bool,
    pub height_adjust_anchor: Option<Vec3>,
    pub height_adjust_start_offset: f64,
    pub height_adjust_start_manual: bool,
    pub height_adjust_start_plane_manual: bool,
    /// Whether the view ray is parallel (ambiguous) to the active drawing plane.
    pub parallel_plane_warning: bool,
    pan_last: Option<Pos2>,
    pub virtual_nav: Option<VirtualNavState>,
    /// Preferred trackpad navigation mode: Pan (default) or Orbit.
    pub trackpad_mode: TrackpadNavMode,
    /// Whether an orbit gesture is currently active (to avoid calling begin_orbit repeatedly).
    orbit_gesture_active: bool,
    /// True while kinetic scroll inertia from a pan gesture is decaying after fingers lifted.
    pan_inertia: bool,
    /// True when the latest scroll came from a trackpad (or other precise-scrolling device):
    /// scrolling then pans and pinch zooms. A notched mouse wheel clears it so the wheel zooms.
    scroll_pans: bool,
    /// Navigation diagnostic logger throttle time.
    last_diag_time: Option<std::time::Instant>,
    /// Navigation diagnostic logger last recorded action.
    last_diag_action: Option<&'static str>,
    /// Diagnostics: timestamp of latest pointer movement.
    last_pointer_move_time: Option<std::time::Instant>,
    /// Diagnostics: number of pointer motion events received since last gesture.
    pointer_motion_count_before_gesture: usize,
    /// Diagnostics: whether a pinch gesture has already logged its start.
    pinch_diag_active: bool,
    /// Diagnostics: timestamp when pinch gesture started.
    pinch_diag_start: Option<std::time::Instant>,
    /// Hot grips (object, grip index): the ones Shift+clicked while idle, then the ones the
    /// running GRIP edit works on (the engine's grip modes take them from there).
    pub hot_grips: Vec<(Handle, usize)>,
    /// Grip dimensional input: the value fields of the grip being stretched.
    pub grip_dyn: crate::grip_dyn::GripDyn,
    /// A GRIP edit was running last frame (its grips go cold when it ends).
    grip_editing: bool,
    /// The grip whose menu (Stretch, Add Vertex, Lengthen…) a right-click opened.
    grip_menu: Option<(Handle, usize)>,
    /// Dynamic block grips of the selection (cached), the one being dragged, and the list grip
    /// whose choices are open (and whether it opened this frame).
    pub(crate) dyn_grips: crate::dyngrips::Cache,
    pub(crate) dyn_hot: Option<(Handle, i32, cadcraft_engine::doc::dynblock::GripPart)>,
    pub(crate) dyn_menu: Option<(Handle, cadcraft_engine::doc::dynblock::DynGrip)>,
    pub(crate) dyn_menu_fresh: bool,
    /// Zoom to extents once the canvas size is known (after opening a drawing).
    pub zoom_pending: bool,
    pub build_ms: f64,
    pub draw_ms: f64,
    hover_at: Option<Pos2>,
    /// Constraint glyphs for the parametric overlay (cached per drawing revision).
    pub param: crate::parametric::Cache,
    /// A selection window opened by a press-and-drag, to close where the button is let go.
    drag_window: bool,
    /// Selection windows are defined in viewport pixels, independently of the drawing plane.
    pub selection_window: Option<SelectionWindow>,
    /// The right-click that opened the shortcut menu held Shift or Ctrl: it is the object snap
    /// menu ([`crate::context_menu`]).
    pub snap_menu: bool,
    /// Whether any egui popup or menu was open at the beginning of the frame.
    pub popup_open: bool,
    /// Tab was pressed over a snap marker: show the next candidate ([`SnapCycle`]).
    pub snap_tab: bool,
    pub snap_cycle: Option<SnapCycle>,
    /// The selection cycling list a click over overlapping objects opened (SELECTIONCYCLING 2).
    cycle: Option<CycleList>,
    /// Selection cycling's badge shows beside the cursor, and where it was last worked out.
    cycle_badge: bool,
    cycle_badge_at: Option<Pos2>,
    /// Shift+Space stepping the highlight through the objects under the cursor (selection
    /// cycling's temporary override): where it started, the objects, which one is highlighted.
    hover_cycle: Option<(Pos2, Vec<Handle>, usize)>,
    /// What the cycling list and the Shift+Space highlight were made for (see [`CycleKey`]).
    cycle_key: Option<CycleKey>,
}

/// The command, prompt, drawing (and its revision) and view that the objects under the cursor
/// were listed for: when any of them changes, the list and the Shift+Space highlight are stale.
type CycleKey = (Option<String>, Option<String>, u64, u64, Vec2, f64, Option<OrbitCamera>);

impl CanvasState {
    /// The active MSPACE viewport's contents when they are drawn apart from the layout's list
    /// (see [`VpContent`]): where they are on paper at the viewport's current view, and how many
    /// times they have been built.
    pub fn viewport_content(&self) -> Option<(Bounds2, u64)> {
        self.vp.key.and(self.vp.paper_bounds()).map(|b| (b, self.vp.builds))
    }

    /// The rows of the open selection cycling list (screen rectangle, object), top to bottom.
    pub fn cycle_rows(&self) -> Vec<(Rect, Handle)> {
        self.cycle.as_ref().map(|c| c.rows.iter().copied().zip(c.items.iter().map(|(h, _, _)| *h)).collect()).unwrap_or_default()
    }

    /// Whether a rebuild for the current view is still running in the background (the canvas
    /// shows the previous list until it lands).
    pub fn building(&self) -> bool {
        self.job.is_some() || self.spatial3d_job.is_some()
    }

    /// Put a finished background build in place, with its GPU vertex data when it has some.
    fn install(&mut self, key: ListKey, window: Option<Bounds2>, built: rebuild::Built) {
        self.list_gen = self.list_gen.wrapping_add(1);
        if let Some(m) = built.mesh {
            if let Ok(mut slot) = self.mesh_slot.lock() {
                *slot = Some(m.data);
            }
            self.mesh_key = Some(list_mesh_key(&key, self.list_gen, m.origin, m.bg, m.lwdisplay));
            self.mesh_origin = m.origin;
            self.mesh_ms = m.ms;
            self.infinite = m.infinite;
        }
        self.list = Some(built.list);
        self.key = key;
        self.window = window;
        self.build_ms = built.build_ms;
    }
}

/// Tab cycling through the candidate snaps under the cursor: where it started and which
/// candidate shows. Moving the cursor out of the aperture ends it.
#[derive(Clone, Copy, Debug)]
pub struct SnapCycle {
    anchor: Vec2,
    index: usize,
}

/// The objects under a click that selection cycling lets the user choose between: where the click
/// was, each object with its row's label (type and layer), Shift held, and the rows as drawn.
#[derive(Clone, Debug)]
struct CycleList {
    at: Pos2,
    items: Vec<(Handle, String, String)>,
    shift: bool,
    rows: Vec<Rect>,
}

impl CycleList {
    fn row_at(&self, p: Pos2) -> Option<Handle> {
        self.rows.iter().zip(&self.items).find(|(r, _)| r.contains(p)).map(|(_, (h, _, _))| *h)
    }
}

/// Primitives of `list` sorted by entity handle, built on the first highlight after each list
/// rebuild. Highlighting the hovered entity used to scan every primitive on every frame: ~2.5 ms
/// per frame on a 270k-entity drawing, whether or not anything changed.
#[derive(Default)]
struct PrimIndex {
    list_gen: Option<u64>,
    by_handle: Vec<(Handle, usize)>,
}

impl PrimIndex {
    /// Indices of the primitives drawn for `handles` (in list order).
    fn prims(&mut self, list_gen: u64, list: &DisplayList, handles: &[Handle]) -> Vec<usize> {
        if handles.is_empty() {
            return Vec::new();
        }
        if self.list_gen != Some(list_gen) {
            self.by_handle = list.prims.iter().enumerate().map(|(i, p)| (p.handle, i)).collect();
            self.by_handle.sort_unstable();
            self.list_gen = Some(list_gen);
        }
        let mut out = Vec::new();
        for h in handles {
            let from = self.by_handle.partition_point(|(k, _)| k < h);
            out.extend(self.by_handle.get(from..).unwrap_or(&[]).iter().take_while(|(k, _)| k == h).map(|(_, i)| *i));
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Indices of the primitives in `list` drawn for `handles` (a scan: the reference [`PrimIndex`]
/// is tested against).
#[cfg(test)]
fn prims_of(list: &DisplayList, handles: &[Handle]) -> Vec<usize> {
    if handles.is_empty() {
        return Vec::new();
    }
    let set: std::collections::HashSet<Handle> = handles.iter().copied().collect();
    list.prims.iter().enumerate().filter(|(_, pr)| set.contains(&pr.handle)).map(|(i, _)| i).collect()
}

/// Build options for previews at `scale` pixels per drawing unit (opaque).
fn preview_options(scale: f64) -> cadcraft_render::Options {
    cadcraft_render::Options { tolerance: 0.5 / scale, min_dash: 2.0 / scale, skip_spatial: true, ..Default::default() }
}

/// The display list of preview entities the session builds with the current properties
/// ([`cadcraft_engine::Session::preview`], the extras of [`cadcraft_engine::Session::drag`]): the
/// command's rubber band and rebuilt copies of existing objects. They carry CLAYER's properties,
/// not the objects', so they are drawn opaque (the GPU drag of the objects themselves keeps their
/// transparency, see [`draw_drag_gpu`]).
fn rebuilt_preview<'a>(doc: &cadcraft_doc::Drawing, ents: impl IntoIterator<Item = &'a cadcraft_doc::Entity>, scale: f64) -> DisplayList {
    cadcraft_render::build_entities(doc, ents, &preview_options(scale))
}

fn color32(c: Rgb) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

/// Resolve an entity's effective preview colour against its layer and background.
fn resolve_entity_preview_color(doc: &cadcraft_doc::Drawing, common: &cadcraft_doc::Common, bg: Rgb) -> Color32 {
    let layer_col = doc.layer(&common.layer).map(|l| l.color).unwrap_or(cadcraft_color::Color::Index(7));
    let rgb = common.color.resolve(layer_col, cadcraft_color::Color::Index(7));
    let is_aci7 = matches!(
        common.color,
        cadcraft_color::Color::Index(7)
            | cadcraft_color::Color::ByBlock
            | cadcraft_color::Color::ByLayer if matches!(layer_col, cadcraft_color::Color::Index(7) | cadcraft_color::Color::ByLayer | cadcraft_color::Color::ByBlock)
    ) || matches!(common.color, cadcraft_color::Color::Index(7) | cadcraft_color::Color::ByBlock);
    color32(cadcraft_color::display_rgb(rgb, is_aci7, bg))
}

/// Return the UCS axis tint (`axis_x`, `axis_y`, or `axis_z`) if the 3D segment `a -> b` is
/// aligned with an active UCS axis within `1e-3` radians in 3D UCS space.
fn ucs_axis_alignment_color(a: Vec3, b: Vec3, ucs: &cadcraft_geom::UcsFrame, t: &crate::theme::Tokens) -> Option<Color32> {
    const AXIS_ALIGN_TOL_RAD: f64 = 1e-3;
    let d = b - a;
    let len = d.len();
    if len <= 1e-9 {
        return None;
    }
    let dir = d / len;
    let cos_tol = AXIS_ALIGN_TOL_RAD.cos();
    if dir.dot(ucs.x_axis).abs() >= cos_tol {
        Some(t.axis_x)
    } else if dir.dot(ucs.y_axis).abs() >= cos_tol {
        Some(t.axis_y)
    } else if dir.dot(ucs.z_axis).abs() >= cos_tol {
        Some(t.axis_z)
    } else {
        None
    }
}

/// A primitive's colour on `bg`, with its transparency.
fn prim_color32(prim: &cadcraft_render::DPrim, bg: Rgb) -> Color32 {
    let c = prim.display_rgb(bg);
    Color32::from_rgba_unmultiplied(c.0, c.1, c.2, prim.alpha())
}

/// Rebuild the display list when needed. `xf`: the current view; `views`: every area on screen
/// that shows the list (the current view, other model tiles) with its drawing units per pixel.
///
/// A rebuild only the view asks for (a new zoom band, a pan out of the built area) runs in the
/// background while the current list is drawn (see [`rebuild`]); a changed drawing, or no list
/// yet, is built at once.
fn ensure_list(app: &mut CadApp, xf: &Xf, views: &[(Bounds2, f64)], ctx: &egui::Context) {
    let px = 1.0 / xf.scale;
    let Ok(st) = app.session.state() else { return };
    // Rebuild when the drawing changes, the zoom moves by more than 2x (tessellation band) or a
    // view leaves the area the list was built for.
    let band = |px: f64| px.max(1e-300).log2().floor() as i32;
    // Hatch level of detail follows the finest view showing the list.
    let lod_band = views.iter().map(|v| band(v.1)).fold(band(px), i32::min);
    // The active MSPACE viewport's contents are drawn apart (see `VpContent`), so panning and
    // zooming inside it leave this list alone. Without a stencil buffer a clipped viewport's
    // contents stay in the list, which then follows its view: realtime navigation changes it
    // without a new revision.
    let split = split_viewport(st, stencil_clip(app)).map(|(h, ..)| h);
    let vp_view = {
        use std::hash::{Hash, Hasher};
        let mut s = std::collections::hash_map::DefaultHasher::new();
        split.hash(&mut s);
        if split.is_none()
            && let Some((h, vp)) = st.active_viewport()
        {
            (h, vp.view_center.x.to_bits(), vp.view_center.y.to_bits(), vp.view_height.to_bits()).hash(&mut s);
        }
        s.finish()
    };
    let (lwdisplay, transparency_display) = (app.session.settings.lwdisplay, app.session.settings.transparency_display);
    let overlay_points = spatial_point_overlay(xf);
    let key: ListKey =
        (st.uid, st.revision, band(px), lod_band, lwdisplay, transparency_display, std::sync::Arc::as_ptr(&st.doc) as usize, vp_view, overlay_points);
    // A background build that finished: use it unless the drawing has changed since it started
    // (or the list was dropped to force a rebuild).
    if let Some(job) = &app.canvas.job {
        match job.poll() {
            rebuild::Poll::Pending => {}
            rebuild::Poll::Done(built) => {
                let (job_key, window) = (job.key, job.window);
                app.canvas.job = None;
                if app.canvas.list.is_some() && same_content(&job_key, &key) {
                    app.canvas.install(job_key, window, *built);
                }
            }
            rebuild::Poll::Lost => {
                log::warn!("canvas: a background rebuild failed; rebuilding on the UI thread");
                app.canvas.job = None;
                app.canvas.list = None;
            }
        }
    }
    let visible = views.iter().fold(Bounds2::EMPTY, |acc, v| acc.union(&v.0));
    let inside = app.canvas.window.is_none_or(|w| visible.is_empty() || w.contains_box(&visible));
    if app.canvas.list.is_some() && app.canvas.key == key && inside {
        return;
    }
    // Only the view moved: keep drawing the current list and build the new one in the background.
    let view_only = app.canvas.list.is_some() && same_content(&app.canvas.key, &key);
    if view_only && app.canvas.job.as_ref().is_some_and(|j| j.serves(&key, &visible)) {
        return;
    }
    // A build for another view, or for a drawing that has since changed, is no longer wanted:
    // dropping it cancels it.
    app.canvas.job = None;
    let t0 = crate::now_ms();
    let opts = cadcraft_render::Options {
        tolerance: 2f64.powi(band(px)) * 0.5,
        // Two pixels at the band's finest zoom: the list serves every zoom in the band, so its
        // level of detail must hold at the finest one.
        min_dash: 2f64.powi(lod_band) * 2.0,
        text: true,
        fill: true,
        lineweights: lwdisplay,
        view_height: st.paper_view().height,
        plot_style_table: None,
        view: build_window(views),
        transparency: app.session.settings.transparency_display,
        skip_viewport: split,
        skip_spatial: true,
        skip_solids: false,
        skip_points: overlay_points,
        cancel: None,
    };
    if view_only {
        let t = Tokens::get();
        let mesh = app.canvas.gpu.is_some().then(|| rebuild::MeshRequest {
            view_center: xf.center,
            view_height: f64::from(xf.rect.height()) / xf.scale.max(1e-300),
            model_bg: Rgb(t.canvas.r(), t.canvas.g(), t.canvas.b()),
            paper_bg: Rgb(t.paper.r(), t.paper.g(), t.paper.b()),
            lwdisplay,
            device: app.canvas.gpu_device.clone(),
        });
        let window = opts.view;
        let req = rebuild::Request { doc: st.doc.clone(), space: st.space.clone(), opts: opts.clone(), mesh };
        if let Some(job) = rebuild::spawn(req, key, window, ctx) {
            app.canvas.job = Some(job);
            return;
        }
    }
    let space = st.space.clone();
    app.canvas.list = Some(cadcraft_render::build(&st.doc, &space, &opts));
    app.canvas.key = key;
    app.canvas.window = opts.view;
    app.canvas.list_gen = app.canvas.list_gen.wrapping_add(1);
    app.canvas.build_ms = crate::now_ms() - t0;
}

/// The active MSPACE viewport when its contents are drawn apart from the layout's list (see
/// [`VpContent`]), with its clip outline when it is clipped. A clipped viewport is clipped with
/// the GPU's stencil buffer (`stencil`); without one its contents stay in the list.
fn split_viewport(
    st: &cadcraft_engine::DocState,
    stencil: bool,
) -> Option<(Handle, cadcraft_doc::Viewport, Option<cadcraft_render::clip::PolyClip>)> {
    let (h, vp) = st.active_viewport()?;
    let clip = cadcraft_render::viewport_clip(&st.doc, h, &vp);
    (clip.is_none() || stencil).then_some((h, vp, clip))
}

/// Whether the canvas can clip a viewport to any outline (a GPU with a stencil buffer).
fn stencil_clip(app: &CadApp) -> bool {
    app.canvas.gpu.is_some_and(|g| g.stencil.is_some())
}

/// How long the view inside the active viewport stays still before a zoomed [`VpContent`] is
/// rebuilt at the exact view (dash lengths and curve detail follow the viewport's scale).
const VP_SETTLE_MS: f64 = 150.0;

/// Model space seen through the active MSPACE viewport, drawn apart from the layout's list. It is
/// built for an area around the viewport at one view and drawn clipped to the viewport, moved
/// and scaled to the current view, so panning and zooming inside the viewport redraw without
/// rebuilding anything. It is rebuilt when the drawing changes, when the zoom has moved 2x from
/// the view it was built for, when the view leaves the area, and once a zoom comes to rest.
#[derive(Default)]
struct VpContent {
    list: DisplayList,
    /// What the list was built from: drawing, revision, document, viewport, tessellation band
    /// and lineweight display.
    key: Option<(u64, u64, usize, Handle, i32, bool, bool)>,
    /// The viewport's view (centre, height) the list was built for, and the paper area it covers.
    view: (Vec2, f64),
    area: Bounds2,
    /// The view on the previous frame and when it last changed (ms).
    last_view: (Vec2, f64),
    moved_at: f64,
    /// Scale and offset drawing the list at the viewport's current view (see [`vp_motion`]).
    motion: Option<(f64, Vec2)>,
    /// Bumped on each rebuild.
    builds: u64,
    mesh_key: Option<u64>,
    mesh_slot: crate::gpu::MeshSlot,
    mesh_origin: Vec2,
    /// A clipped viewport's outline on the GPU (see [`draw_vp_mask`]).
    mask_key: Option<u64>,
    mask_slot: crate::gpu::MeshSlot,
    mask_origin: Vec2,
}

impl VpContent {
    /// Where the contents are on paper at the viewport's current view.
    fn paper_bounds(&self) -> Option<Bounds2> {
        let (k, b) = self.motion?;
        (!self.list.bounds.is_empty()).then(|| Bounds2::new(self.list.bounds.min * k + b, self.list.bounds.max * k + b))
    }
}

/// How a list built for view `built` (centre, height) of viewport `vp` maps to its current
/// view, as `p = k·p0 + b` on paper. A model point m is at p0 = c + s0 (m − c0) in the list and
/// belongs at p = c + s (m − vc), with c the viewport's centre and s, s0 paper units per model
/// unit, so k = s / s0 and b = c (1 − k) + s (c0 − vc).
fn vp_motion(vp: &cadcraft_doc::Viewport, built: (Vec2, f64)) -> Option<(f64, Vec2)> {
    let (s, k) = (vp.height / vp.view_height, built.1 / vp.view_height);
    let b = vp.center.xy() * (1.0 - k) + (built.0 - vp.view_center) * s;
    (k.is_finite() && k > 0.0 && b.is_finite()).then_some((k, b))
}

/// How to draw the active viewport's [`VpContent`] this frame.
struct VpFrame {
    /// Draws the list at the viewport's current view.
    xf: Xf,
    /// The viewport's rectangle (a clipped one's outline bounds) on screen.
    on_screen: Rect,
    /// A clipped viewport's outline on paper, masked with the stencil buffer.
    outline: Option<Vec<Vec2>>,
}

/// Build or reuse the active viewport's [`VpContent`] for this frame.
fn ensure_vp_content(app: &mut CadApp, xf_paper: &Xf, ctx: &egui::Context) -> Option<VpFrame> {
    let (lwdisplay, transparency) = (app.session.settings.lwdisplay, app.session.settings.transparency_display);
    let stencil = stencil_clip(app);
    let c = &mut app.canvas.vp;
    let Some((st, (h, vp, clip))) = app.session.state().ok().and_then(|st| Some((st, split_viewport(st, stencil)?))) else {
        // Not working in a viewport drawn apart: let the geometry go.
        if c.key.is_some() {
            *c = VpContent::default();
        }
        return None;
    };
    let half = Vec2::new(vp.width / 2.0, vp.height / 2.0);
    let rect = match &clip {
        Some(p) => p.bounds(),
        None => Bounds2::new(vp.center.xy() - half, vp.center.xy() + half),
    };
    let px = 1.0 / xf_paper.scale.max(1e-300);
    let band = px.max(1e-300).log2().floor() as i32;
    let key = (st.uid, st.revision, std::sync::Arc::as_ptr(&st.doc) as usize, h, band, lwdisplay, transparency);
    let now = crate::now_ms();
    let view = (vp.view_center, vp.view_height);
    if view != c.last_view {
        c.last_view = view;
        c.moved_at = now;
    }
    let rebuild = match vp_motion(&vp, c.view).filter(|_| c.key == Some(key)) {
        Some((k, b)) => {
            // The viewport in the list's own coordinates.
            let visible = Bounds2::new((rect.min - b) / k, (rect.max - b) / k);
            let zoomed = (k - 1.0).abs() > 1e-9;
            let still = now - c.moved_at;
            if zoomed && still < VP_SETTLE_MS {
                ctx.request_repaint_after(std::time::Duration::from_millis((VP_SETTLE_MS - still).max(1.0) as u64));
            }
            !(0.5..2.0).contains(&k) || !c.area.contains_box(&visible) || (zoomed && still >= VP_SETTLE_MS)
        }
        None => true,
    };
    if rebuild {
        let t0 = crate::now_ms();
        // The viewport with half its larger side of margin all round: panning by up to that much
        // only moves the geometry.
        let area = rect.expand(rect.width().max(rect.height()) * 0.5);
        let opts = cadcraft_render::Options {
            tolerance: 2f64.powi(band) * 0.5,
            min_dash: 2f64.powi(band) * 2.0,
            text: true,
            fill: true,
            lineweights: lwdisplay,
            view_height: st.paper_view().height,
            plot_style_table: None,
            view: Some(area),
            skip_viewport: None,
            transparency,
            skip_spatial: true,
            skip_solids: false,
            skip_points: false,
            cancel: None,
        };
        c.list = cadcraft_render::viewport_content(&st.doc, &st.space, h, area, &opts);
        c.key = Some(key);
        c.view = view;
        c.area = area;
        c.builds = c.builds.wrapping_add(1);
        app.canvas.build_ms = crate::now_ms() - t0;
    }
    let c = &mut app.canvas.vp;
    let (k, b) = vp_motion(&vp, c.view)?;
    c.motion = Some((k, b));
    // Paper p = k·p0 + b, so the list is drawn by the paper transform scaled by k about b.
    let xf = Xf { rect: xf_paper.rect, center: (xf_paper.center - b) / k, scale: xf_paper.scale * k, camera: xf_paper.camera };
    let on_screen = Rect::from_two_pos(xf_paper.to_screen(Vec2::new(rect.min.x, rect.max.y)), xf_paper.to_screen(Vec2::new(rect.max.x, rect.min.y)));
    Some(VpFrame { xf, on_screen, outline: clip.map(|p| p.polygon().to_vec()) })
}

/// Draw the active viewport's contents (see [`VpContent`]) as [`ensure_vp_content`] set out;
/// `p` clips them to the viewport's rectangle, and a clipped viewport's outline is masked with
/// the stencil buffer first.
fn draw_vp_content(c: &mut VpContent, gpu: bool, p: &egui::Painter, f: &VpFrame, xf_paper: &Xf, bg: Rgb, lwdisplay: bool) {
    let xf = &f.xf;
    if !gpu {
        draw_list(p, xf, &c.list, bg, lwdisplay);
        return;
    }
    let mut stencil = crate::gpu::Stencil::Off;
    if let Some(outline) = &f.outline {
        draw_vp_mask(c, p, outline, xf_paper);
        stencil = crate::gpu::Stencil::Inside;
    }
    let origin = crate::gpu::choose_origin(&c.list.bounds, xf.center, f64::from(xf.rect.height()) / xf.scale.max(1e-300));
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (c.builds, origin.x.to_bits(), origin.y.to_bits(), bg.0, bg.1, bg.2, lwdisplay).hash(&mut h);
        h.finish()
    };
    if c.mesh_key != Some(key) {
        let mesh = crate::gpu::build_mesh(&c.list, origin, bg, lwdisplay);
        if let Ok(mut slot) = c.mesh_slot.lock() {
            *slot = Some(mesh);
        }
        c.mesh_key = Some(key);
        c.mesh_origin = origin;
    }
    let center = xf.rect.center();
    p.add(egui_wgpu::Callback::new_paint_callback(
        xf.rect,
        crate::gpu::CanvasCallback {
            key,
            slot: c.mesh_slot.clone(),
            offset: [(c.mesh_origin.x - xf.center.x) as f32, (c.mesh_origin.y - xf.center.y) as f32],
            scale: xf.scale as f32,
            center: [center.x, center.y],
            layer: crate::gpu::LAYER_VIEWPORT,
            xform: crate::gpu::IDENTITY_XFORM,
            dash: 0.0,
            stencil,
        },
    ));
}

/// Mask a clipped viewport's `outline` (paper units) in the stencil buffer: a triangle fan from
/// its first point, each triangle flipping the stencil bit, leaves the bit set inside the outline
/// (even-odd, concave or not), with no triangulation.
fn draw_vp_mask(c: &mut VpContent, p: &egui::Painter, outline: &[Vec2], xf_paper: &Xf) {
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        outline.iter().for_each(|q| (q.x.to_bits(), q.y.to_bits()).hash(&mut h));
        h.finish()
    };
    if c.mask_key != Some(key) {
        let mut fan = DisplayList::default();
        if let Some((&first, rest)) = outline.split_first() {
            for w in rest.windows(2) {
                if let [a, b] = w {
                    fan.tris.extend_from_slice(&[first, *a, *b]);
                }
            }
        }
        fan.bounds = Bounds2::from_points(outline.iter().copied());
        let len = u32::try_from(fan.tris.len()).unwrap_or(0);
        fan.prims.push(cadcraft_render::DPrim {
            handle: Handle(0),
            color: Rgb(0, 0, 0),
            aci7: false,
            lw: 0.0,
            transparency: 0,
            kind: Kind::Tris,
            start: 0,
            len,
        });
        let origin = if fan.bounds.is_empty() { Vec2::ZERO } else { fan.bounds.center() };
        if let Ok(mut slot) = c.mask_slot.lock() {
            *slot = Some(crate::gpu::build_mesh(&fan, origin, Rgb(0, 0, 0), false));
        }
        c.mask_key = Some(key);
        c.mask_origin = origin;
    }
    let center = xf_paper.rect.center();
    p.add(egui_wgpu::Callback::new_paint_callback(
        xf_paper.rect,
        crate::gpu::CanvasCallback {
            key,
            slot: c.mask_slot.clone(),
            offset: [(c.mask_origin.x - xf_paper.center.x) as f32, (c.mask_origin.y - xf_paper.center.y) as f32],
            scale: xf_paper.scale as f32,
            center: [center.x, center.y],
            layer: crate::gpu::LAYER_MASK,
            xform: crate::gpu::IDENTITY_XFORM,
            dash: 0.0,
            stencil: crate::gpu::Stencil::Mask,
        },
    ));
}

/// Tessellation tolerance for the highlights inside the active viewport: `scale` (pixels per
/// drawing unit) snapped to its 2x zoom band, as in [`ensure_list`], so zooming and panning
/// inside the band doesn't rebuild the geometry.
fn viewport_highlight_tolerance(scale: f64) -> f64 {
    2f64.powi((1.0 / scale.max(1e-300)).log2().floor() as i32) * 0.5
}

/// The selected or the hovered objects tessellated in model units for the active MSPACE
/// viewport, whose contents can't be looked up by handle in the layout's lists. The selection and
/// the hover are kept apart, so moving the cursor over objects doesn't tessellate the selection
/// again; each is rebuilt only when the drawing, the objects or the zoom band change.
#[derive(Default)]
struct VpHighlight {
    key: Option<u64>,
    list: DisplayList,
    /// Bumped on each rebuild (identifies `list` for [`draw_highlight_gpu`]).
    list_gen: u64,
}

impl VpHighlight {
    fn update(&mut self, st: &cadcraft_engine::DocState, handles: &[Handle], scale: f64) {
        let tolerance = viewport_highlight_tolerance(scale);
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (st.uid, st.revision, std::sync::Arc::as_ptr(&st.doc) as usize, tolerance.to_bits(), handles).hash(&mut h);
            h.finish()
        };
        if self.key != Some(key) {
            let ents = handles.iter().filter_map(|h| st.doc.model.get(*h)).map(|e| e.as_ref());
            self.list =
                cadcraft_render::build_entities(&st.doc, ents, &cadcraft_render::Options { tolerance, skip_spatial: true, ..Default::default() });
            self.key = Some(key);
            self.list_gen = self.list_gen.wrapping_add(1);
        }
    }
}

/// The area a display list is built for: each view with half its larger side of margin all
/// round (panning by up to that much doesn't rebuild), joined. `None` (everything) when a view
/// isn't usable.
fn build_window(views: &[(Bounds2, f64)]) -> Option<Bounds2> {
    let mut w = Bounds2::EMPTY;
    for (v, _) in views {
        let side = v.width().max(v.height());
        if v.is_empty() || !side.is_finite() {
            return None;
        }
        w = w.union(&v.expand(side * 0.5));
    }
    (!w.is_empty()).then_some(w)
}

/// Grid spacing adapted to the zoom: multiply the unit until lines are at least `min_px` apart.
fn adaptive(unit: f64, scale: f64, min_px: f64) -> f64 {
    let mut u = unit.max(1e-12);
    let mut guard = 0;
    while u * scale < min_px && guard < 40 {
        u *= 5.0;
        guard += 1;
    }
    u
}

fn draw_grid(app: &CadApp, p: &egui::Painter, xf: &Xf) {
    let t = Tokens::get();
    let s = app.session.drafting_settings();
    let wb = xf.world_bounds();
    if s.gridmode && s.isodraft {
        draw_iso_grid(app, p, xf);
    } else if s.gridmode {
        let major_n = f64::from(s.gridmajor.max(1));
        let unit = if s.gridunit.x == 0.0 { s.snapunit.x } else { s.gridunit.x };
        let minor = adaptive(unit, xf.scale, 8.0);
        let major = minor * major_n;
        let mut lines = Vec::new();
        let x0 = (wb.min.x / minor).floor() as i64;
        let x1 = (wb.max.x / minor).ceil() as i64;
        let y0 = (wb.min.y / minor).floor() as i64;
        let y1 = (wb.max.y / minor).ceil() as i64;
        let is_3d = xf.camera.as_ref().is_some_and(|c| !c.is_plan());
        if (x1 - x0) < 2000 && (y1 - y0) < 2000 {
            for i in x0..=x1 {
                let x = i as f64 * minor;
                let is_major = (x / major).round() * major - x == 0.0 || ((x / major) - (x / major).round()).abs() < 1e-6;
                let stroke = Stroke::new(1.0, if is_major { t.grid_major } else { t.grid_minor });
                if is_3d {
                    let p0 = xf.to_screen(Vec2::new(x, y0 as f64 * minor));
                    let p1 = xf.to_screen(Vec2::new(x, y1 as f64 * minor));
                    lines.push(Shape::line_segment([p0, p1], stroke));
                } else {
                    let sx = xf.to_screen(Vec2::new(x, 0.0)).x;
                    lines.push(Shape::line_segment([pos2(sx, xf.rect.top()), pos2(sx, xf.rect.bottom())], stroke));
                }
            }
            for j in y0..=y1 {
                let y = j as f64 * minor;
                let is_major = ((y / major) - (y / major).round()).abs() < 1e-6;
                let stroke = Stroke::new(1.0, if is_major { t.grid_major } else { t.grid_minor });
                if is_3d {
                    let p0 = xf.to_screen(Vec2::new(x0 as f64 * minor, y));
                    let p1 = xf.to_screen(Vec2::new(x1 as f64 * minor, y));
                    lines.push(Shape::line_segment([p0, p1], stroke));
                } else {
                    let sy = xf.to_screen(Vec2::new(0.0, y)).y;
                    lines.push(Shape::line_segment([pos2(xf.rect.left(), sy), pos2(xf.rect.right(), sy)], stroke));
                }
            }
        }
        p.extend(lines);
    }
    // Axes through the origin.
    let o = xf.to_screen(Vec2::ZERO);
    if xf.camera.as_ref().is_some_and(|c| !c.is_plan()) {
        let axis_len = (f64::from(xf.rect.height()) / xf.scale).max(1.0) * 0.4;
        let px = xf.to_screen(Vec2::new(axis_len, 0.0));
        let py = xf.to_screen(Vec2::new(0.0, axis_len));
        let pz = xf.to_screen3(Vec3::new(0.0, 0.0, axis_len));
        p.line_segment([o, px], Stroke::new(1.5, t.axis_x));
        p.line_segment([o, py], Stroke::new(1.5, t.axis_y));
        p.line_segment([o, pz], Stroke::new(1.5, Color32::from_rgb(0x3a, 0x8a, 0xff)));
    } else {
        if xf.rect.y_range().contains(o.y) {
            p.line_segment([pos2(xf.rect.left(), o.y), pos2(xf.rect.right(), o.y)], Stroke::new(1.0, t.axis_x));
        }
        if xf.rect.x_range().contains(o.x) {
            p.line_segment([pos2(o.x, xf.rect.top()), pos2(o.x, xf.rect.bottom())], Stroke::new(1.0, t.axis_y));
        }
    }
}

/// The isometric grid (SNAPSTYL 1): lines at 30°, 90° and 150° through the snap lattice, GRIDUNIT
/// Y apart along the axes, coarsened while they would crowd closer than 8 pixels.
fn draw_iso_grid(app: &CadApp, p: &egui::Painter, xf: &Xf) {
    use cadcraft_engine::snap::iso;
    let t = Tokens::get();
    let s = app.session.drafting_settings();
    let mut d = s.gridunit.y.max(1e-12);
    for _ in 0..40 {
        if d * 0.866 * xf.scale >= 8.0 {
            break;
        }
        d *= 5.0;
    }
    let (origin, angle) = app.session.doc().map(cadcraft_engine::snap::grid_frame).unwrap_or((Vec2::ZERO, 0.0));
    let lines = iso::grid_lines(xf.world_bounds(), d, origin, angle, s.gridmajor);
    p.extend(
        lines.into_iter().map(|l| {
            Shape::line_segment([xf.to_screen(l.a), xf.to_screen(l.b)], Stroke::new(1.0, if l.major { t.grid_major } else { t.grid_minor }))
        }),
    );
}

fn spatial_line_at_screen(doc: &cadcraft_doc::Drawing, space: &cadcraft_doc::Space, xf: &Xf, at: Pos2, aperture: f32) -> Option<Handle> {
    let store = doc.space(space)?;
    let mut best: Option<(f32, Handle)> = None;
    for e in store.iter() {
        if !doc.is_visible(e) {
            continue;
        }
        let cadcraft_doc::EntityKind::Line(line) = &e.kind else { continue };
        if line.a.z == 0.0 && line.b.z == 0.0 {
            continue;
        }
        let a = xf.to_screen3(line.a);
        let b = xf.to_screen3(line.b);
        let segment = b - a;
        let t = if segment.length_sq() > 0.0 { ((at - a).dot(segment) / segment.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
        let distance = at.distance(a + segment * t);
        if distance <= aperture && best.is_none_or(|(best_distance, _)| distance <= best_distance) {
            best = Some((distance, e.handle));
        }
    }
    best.map(|(_, handle)| handle)
}

fn spatial_line_pick_at(app: &CadApp, xf: &Xf, at: Pos2) -> Option<Handle> {
    let st = app.session.state().ok()?;
    spatial_line_at_screen(&st.doc, &st.edit_space(), xf, at, (app.session.settings.pickbox.max(1.0) * 1.5) as f32)
}

fn spatial_lwpolyline_path(pl: &cadcraft_doc::LwPolyline, extrusion: Vec3, pixel_size: f64) -> Vec<Vec3> {
    let polyline = cadcraft_geom::Polyline { vertices: pl.vertices.clone(), closed: pl.closed };
    let ocs = cadcraft_geom::Mat4::ocs(extrusion);
    polyline.tessellate((0.5 * pixel_size).max(1e-9)).into_iter().map(|p| ocs.apply(p.to3(pl.elevation))).collect()
}

fn screen_entity_polylines(doc: &cadcraft_doc::Drawing, entity: &cadcraft_doc::Entity, xf: &Xf) -> Vec<Vec<Pos2>> {
    let paths = match &entity.kind {
        // The solids of a block reference or array, where they stand.
        cadcraft_doc::EntityKind::Insert(_) if cadcraft_doc::Solids::new(doc).any_in(entity) => {
            let view_dir = xf.camera.as_ref().map_or(Vec3::Z, |camera| camera.view_dir());
            let mut edges = SolidEdgeCache::default();
            let mut out = Vec::new();
            cadcraft_doc::Solids::new(doc).visit(entity, &mut |i| {
                for &(a, b) in edges.of(i.solid, i.place.local_view(view_dir)) {
                    out.push(vec![xf.to_screen3(i.place.point(a)), xf.to_screen3(i.place.point(b))]);
                }
            });
            out
        }
        cadcraft_doc::EntityKind::Line(line) if line.a.z != 0.0 || line.b.z != 0.0 => {
            vec![vec![line.a, line.b].into_iter().map(|point| xf.to_screen3(point)).collect()]
        }
        cadcraft_doc::EntityKind::Circle(c) if !entity.common.extrusion.near(Vec3::Z, 1e-6) || c.center.z.abs() > 1e-6 => {
            let pts = c.sample_points_3d(entity.common.extrusion, 64);
            vec![pts.into_iter().map(|p| xf.to_screen3(p)).collect()]
        }
        cadcraft_doc::EntityKind::Ellipse(el) if el.is_spatial(entity.common.extrusion) => {
            let points = el.sample_points_3d(entity.common.extrusion, 128);
            vec![points.into_iter().map(|p| xf.to_screen3(p)).collect()]
        }
        cadcraft_doc::EntityKind::Arc(arc) if arc.center.z != 0.0 || !entity.common.extrusion.near(Vec3::Z, 1e-6) => {
            let points = arc.sample_points_3d(entity.common.extrusion, 64);
            vec![points.into_iter().map(|p| xf.to_screen3(p)).collect()]
        }
        cadcraft_doc::EntityKind::LwPolyline(pl) if !entity.common.extrusion.near(Vec3::Z, 1e-6) || pl.elevation.abs() > 1e-6 => {
            let path = spatial_lwpolyline_path(pl, entity.common.extrusion, 1.0 / xf.scale.max(1e-12));
            vec![path.into_iter().map(|p| xf.to_screen3(p)).collect()]
        }
        cadcraft_doc::EntityKind::Polyline3d(pl) if pl.is_spatial() => {
            vec![pl.path_3d().into_iter().map(|p| xf.to_screen3(p)).collect()]
        }
        // Pick on the spline's real 3D curve, not its flattened XY projection: in a 3D view the
        // two differ wherever the spline leaves the z = 0 plane.
        cadcraft_doc::EntityKind::Spline(s) if !s.is_planar() => {
            let tol = (0.5 / xf.scale.max(1e-12)).max(1e-9);
            vec![s.tessellate3(tol).into_iter().map(|p| xf.to_screen3(p)).collect()]
        }
        cadcraft_doc::EntityKind::Text(text) if !entity.common.extrusion.near(Vec3::Z, 1e-6) || text.insert.z.abs() > 1e-6 => {
            let strokes = cadcraft_render::text_strokes_3d(doc, text, entity.common.extrusion);
            strokes.into_iter().map(|s| s.into_iter().map(|p| xf.to_screen3(p)).collect()).collect()
        }
        // The edges the view draws, where it draws them (not their shadow on z = 0).
        cadcraft_doc::EntityKind::Face3d(face) => {
            let [a, b, c, d] = face.corners;
            vec![[a, b, c, d, a].into_iter().map(|p| xf.to_screen3(p)).collect()]
        }
        cadcraft_doc::EntityKind::Solid3d(solid) if !solid.faces.is_empty() => {
            let view_dir = xf.camera.as_ref().map_or(Vec3::Z, |camera| camera.view_dir());
            classify_solid_edges(solid, view_dir).into_iter().map(|(a, b)| vec![xf.to_screen3(a), xf.to_screen3(b)]).collect()
        }
        _ => cadcraft_engine::select::hit_polylines(doc, entity, (0.5 / xf.scale.max(1e-12)).max(1e-9))
            .into_iter()
            .map(|path| path.into_iter().map(|point| xf.to_screen3(Vec3::new(point.x, point.y, 0.0))).collect())
            .collect(),
    };
    paths
        .into_iter()
        .map(|path: Vec<Pos2>| path.into_iter().filter(|point| point.x.is_finite() && point.y.is_finite()).collect())
        .filter(|path: &Vec<Pos2>| !path.is_empty())
        .collect()
}

fn filled_for_screen_pick(entity: &cadcraft_doc::Entity) -> bool {
    matches!(
        entity.kind,
        cadcraft_doc::EntityKind::Text(_)
            | cadcraft_doc::EntityKind::MText(_)
            | cadcraft_doc::EntityKind::Insert(_)
            | cadcraft_doc::EntityKind::Dimension(_)
            | cadcraft_doc::EntityKind::AttDef(_)
            | cadcraft_doc::EntityKind::Table(_)
            | cadcraft_doc::EntityKind::Tolerance(_)
            | cadcraft_doc::EntityKind::MLeader(_)
            | cadcraft_doc::EntityKind::Image(_)
            | cadcraft_doc::EntityKind::Solid(_)
            | cadcraft_doc::EntityKind::Trace(_)
            | cadcraft_doc::EntityKind::Hatch(_)
    )
}

fn screen_polyline_contains(path: &[Pos2], point: Pos2) -> bool {
    if path.len() < 4 || path.first().zip(path.last()).is_none_or(|(a, b)| a.distance(*b) > 0.01) {
        return false;
    }
    let polygon: Vec<Vec2> = path.iter().map(|point| Vec2::new(f64::from(point.x), f64::from(point.y))).collect();
    cadcraft_geom::point_in_polygon(&polygon, Vec2::new(f64::from(point.x), f64::from(point.y)))
}

fn screen_segment_intersects(a: Pos2, b: Pos2, c: Pos2, d: Pos2) -> bool {
    let orient = |p: Pos2, q: Pos2, r: Pos2| f64::from(q.x - p.x) * f64::from(r.y - p.y) - f64::from(q.y - p.y) * f64::from(r.x - p.x);
    let on_segment = |p: Pos2, q: Pos2, r: Pos2| {
        f64::from(r.x.min(p.x)) - 1e-4 <= f64::from(q.x)
            && f64::from(q.x) <= f64::from(r.x.max(p.x)) + 1e-4
            && f64::from(r.y.min(p.y)) - 1e-4 <= f64::from(q.y)
            && f64::from(q.y) <= f64::from(r.y.max(p.y)) + 1e-4
    };
    let (o1, o2, o3, o4) = (orient(a, b, c), orient(a, b, d), orient(c, d, a), orient(c, d, b));
    (o1.signum() != o2.signum() && o3.signum() != o4.signum())
        || (o1.abs() <= 1e-8 && on_segment(a, c, b))
        || (o2.abs() <= 1e-8 && on_segment(a, d, b))
        || (o3.abs() <= 1e-8 && on_segment(c, a, d))
        || (o4.abs() <= 1e-8 && on_segment(c, b, d))
}

fn screen_segment_intersects_rect(a: Pos2, b: Pos2, rect: Rect) -> bool {
    if rect.contains(a) || rect.contains(b) {
        return true;
    }
    let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
    (0..4).any(|index| screen_segment_intersects(a, b, corners[index], corners[(index + 1) % 4]))
}

/// Whether the screen bounds of a simple entity are within `aperture` of `at`.
///
/// This is a broad phase for the projected picker, not a replacement for its exact distance test.
/// The guards mirror [`screen_entity_polylines`]: entities drawn on their real 3D path use 3D
/// bounds, while entities drawn through the flattened fallback use their 2D bounds at z = 0.
/// Other entity kinds keep the full scan because their bounds can require tessellation or text
/// layout. Invalid/empty bounds fail open rather than losing a pick.
fn screen_entity_near(doc: &cadcraft_doc::Drawing, entity: &cadcraft_doc::Entity, xf: &Xf, at: Pos2, aperture: f32) -> bool {
    use cadcraft_doc::EntityKind;
    let use_3d = match &entity.kind {
        EntityKind::Line(line) => line.a.z != 0.0 || line.b.z != 0.0,
        EntityKind::Circle(circle) => !entity.common.extrusion.near(Vec3::Z, 1e-6) || circle.center.z.abs() > 1e-6,
        EntityKind::Arc(arc) => arc.center.z != 0.0 || !entity.common.extrusion.near(Vec3::Z, 1e-6),
        EntityKind::Ellipse(ellipse) => ellipse.is_spatial(entity.common.extrusion),
        EntityKind::LwPolyline(polyline) => !entity.common.extrusion.near(Vec3::Z, 1e-6) || polyline.elevation.abs() > 1e-6,
        EntityKind::Polyline3d(polyline) => polyline.is_spatial(),
        EntityKind::Face3d(_) | EntityKind::Solid3d(_) => true,
        // POINT is picked through the flattened fallback in `screen_entity_polylines`.
        EntityKind::Point(_) => false,
        EntityKind::Insert(_) if cadcraft_doc::Solids::new(doc).any_in(entity) => true,
        _ => return true,
    };
    let flatten = |p: Vec3| Vec3::new(p.x, p.y, 0.0);
    let bounds3 = match &entity.kind {
        EntityKind::Line(line) => cadcraft_doc::Bounds3::new(line.a, line.b),
        EntityKind::Point(point) => {
            let p = flatten(point.p);
            cadcraft_doc::Bounds3::new(p, p)
        }
        _ => cadcraft_doc::entity_bounds3(doc, entity),
    };
    if bounds3.is_empty() {
        return true;
    }
    let bounds = if use_3d { bounds3 } else { cadcraft_doc::Bounds3::new(flatten(bounds3.min), flatten(bounds3.max)) };
    let mut area = Rect::NOTHING;
    for corner in bounds.corners() {
        area.extend_with(xf.to_screen3(corner));
    }
    // As with the old solid test, fail open for non-finite projections.
    !area.is_finite() || area.expand(aperture + 1.0).contains(at)
}

/// How close to the viewer the face of `faces` under `at` is, if there is one.
fn face_depth_at(faces: &[cadcraft_doc::Face3d], xf: &Xf, view_dir: Vec3, at: Pos2) -> Option<f64> {
    let mut nearest: Option<f64> = None;
    for face in faces {
        let [p0, p1, p2, p3] = face.corners;
        for [a, b, c] in [[p0, p1, p2], [p0, p2, p3]] {
            let (sa, sb, sc) = (xf.to_screen3(a), xf.to_screen3(b), xf.to_screen3(c));
            let (u, v, w) = (sb - sa, sc - sa, at - sa);
            let area = u.x * v.y - u.y * v.x;
            if !area.is_finite() || area.abs() < 1e-6 {
                continue;
            }
            let (s, t) = ((w.x * v.y - w.y * v.x) / area, (u.x * w.y - u.y * w.x) / area);
            if s >= 0.0 && t >= 0.0 && s + t <= 1.0 {
                let depth = (a + (b - a) * f64::from(s) + (c - a) * f64::from(t)).dot(view_dir);
                nearest = Some(nearest.map_or(depth, |n| n.max(depth)));
            }
        }
    }
    nearest
}

/// The object drawn under `at`: the nearest line within the pick box or, when the visual style
/// paints faces, the front face there.
fn screen_projected_pick_at(app: &CadApp, xf: &Xf, at: Pos2) -> Option<Handle> {
    let st = app.session.state().ok()?;
    let store = st.doc.space(&st.edit_space())?;
    let aperture = (app.session.settings.pickbox.max(1.0) * 1.5) as f32;
    let mut best: Option<(f32, Handle)> = None;
    let mut front: Option<(f64, Handle)> = None;
    let painted = visual_3d_mode(&app.session.settings.vscurrent) != Visual3dMode::Wireframe;
    let view_dir = xf.camera.as_ref().map_or(Vec3::Z, |camera| camera.view_dir());
    for entity in store.iter().filter(|entity| st.doc.is_visible(entity)) {
        if !screen_entity_near(&st.doc, entity, xf, at, aperture) {
            continue;
        }
        let placed: Vec<cadcraft_doc::Face3d>;
        let faces = match &entity.kind {
            cadcraft_doc::EntityKind::Solid3d(solid) if !solid.faces.is_empty() => solid.faces.as_slice(),
            cadcraft_doc::EntityKind::Face3d(face) => std::slice::from_ref(face),
            cadcraft_doc::EntityKind::Insert(_) if painted => {
                let mut all = Vec::new();
                cadcraft_doc::Solids::new(&st.doc).visit(entity, &mut |i| {
                    all.extend(i.solid.faces.iter().map(|f| cadcraft_doc::Face3d { corners: i.place.face(f.corners), ..f.clone() }));
                });
                placed = all;
                placed.as_slice()
            }
            _ => &[],
        };
        if painted
            && let Some(depth) = face_depth_at(faces, xf, view_dir, at)
            && front.is_none_or(|(nearest, _)| depth >= nearest)
        {
            front = Some((depth, entity.handle));
        }
        let paths = screen_entity_polylines(&st.doc, entity, xf);
        let mut distance = paths
            .iter()
            .flat_map(|path| {
                if path.len() == 1 {
                    path.first().map(|point| vec![at.distance(*point)]).unwrap_or_default()
                } else {
                    path.windows(2)
                        .filter_map(|segment| Some((*segment.first()?, *segment.get(1)?)))
                        .map(|(a, b)| {
                            let delta = b - a;
                            let t = if delta.length_sq() > 0.0 { ((at - a).dot(delta) / delta.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
                            at.distance(a + delta * t)
                        })
                        .collect()
                }
            })
            .fold(f32::INFINITY, f32::min);
        if filled_for_screen_pick(entity) && paths.iter().any(|path| screen_polyline_contains(path, at)) {
            distance = 0.0;
        }
        if distance <= aperture && best.is_none_or(|(nearest, _)| distance <= nearest) {
            best = Some((distance, entity.handle));
        }
    }
    best.map(|(_, handle)| handle).or(front.map(|(_, handle)| handle))
}

/// Resolve TRIM's hover and click against the same visible geometry.
fn screen_entity_point(app: &CadApp, xf: &Xf, at: Pos2) -> cadcraft_engine::Result<Input> {
    let handle = screen_projected_pick_at(app, xf, at);
    let projection = |a: Vec3, b: Vec3| {
        let start = xf.to_screen3(a);
        let delta = xf.to_screen3(b) - start;
        let length_sq = delta.length_sq();
        if !length_sq.is_finite() || length_sq <= 1e-8 {
            return None;
        }
        let t = ((at - start).dot(delta) / length_sq).clamp(0.0, 1.0);
        Some((at.distance(start + delta * t), a + (b - a) * f64::from(t)))
    };
    let nearest = |points: &[Vec3]| {
        points
            .windows(2)
            .filter_map(|pair| {
                let [a, b] = pair else { return None };
                projection(*a, *b)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, p)| p)
    };
    let point3 = if let Some(e) = handle.and_then(|h| app.session.doc().ok()?.entity(h)) {
        match &e.kind {
            cadcraft_doc::EntityKind::Line(line) => Some(
                projection(line.a, line.b)
                    .ok_or_else(|| cadcraft_engine::EngineError::Other("Degenerate projection: the line projects to a point in this view.".into()))?
                    .1,
            ),
            cadcraft_doc::EntityKind::Circle(circle) => {
                let mut points = circle.sample_points_3d(e.common.extrusion, 64);
                if let Some(first) = points.first().copied() {
                    points.push(first);
                }
                nearest(&points)
            }
            cadcraft_doc::EntityKind::Arc(arc) => nearest(&arc.sample_points_3d(e.common.extrusion, 64)),
            _ => None,
        }
    } else {
        None
    };
    let point = point3.map_or_else(|| xf.to_world(at), Vec3::xy);
    Ok(Input::EntityPoint { handle, point, point3 })
}

fn screen_window_selection(app: &CadApp, xf: &Xf, start: Pos2, end: Pos2) -> Vec<Handle> {
    let Some(st) = app.session.state().ok() else { return Vec::new() };
    let Some(store) = st.doc.space(&st.edit_space()) else { return Vec::new() };
    let rect = Rect::from_two_pos(start, end);
    let crossing = end.x < start.x;
    let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
    store
        .iter()
        .filter(|entity| st.doc.is_visible(entity))
        .filter_map(|entity| {
            let paths = screen_entity_polylines(&st.doc, entity, xf);
            let complete = !paths.is_empty() && paths.iter().flatten().all(|point| rect.contains(*point));
            let crosses = paths.iter().any(|path| {
                path.iter().any(|point| rect.contains(*point))
                    || path
                        .windows(2)
                        .any(|segment| segment.first().zip(segment.get(1)).is_some_and(|(a, b)| screen_segment_intersects_rect(*a, *b, rect)))
                    || (filled_for_screen_pick(entity) && corners.iter().any(|corner| screen_polyline_contains(path, *corner)))
            });
            (if crossing { crosses } else { complete }).then_some(entity.handle)
        })
        .collect()
}

fn draw_spatial_polyline(painter: &egui::Painter, xf: &Xf, pts3: &[Vec3], stroke: Stroke, dashed: bool) {
    let screen_pts: Vec<Pos2> = pts3.iter().map(|p| xf.to_screen3(*p)).collect();
    if screen_pts.len() >= 2 {
        if dashed {
            painter.extend(Shape::dashed_line(&screen_pts, stroke, 6.0, 4.0));
        } else {
            painter.add(Shape::line(screen_pts, stroke));
        }
    }
}

fn push_3d_polyline(lines: &mut Vec<u8>, origin: Vec3, pts3: &[Vec3], color: [u8; 4]) {
    for seg in pts3.windows(2) {
        let rel1 = [(seg[0].x - origin.x) as f32, (seg[0].y - origin.y) as f32, (seg[0].z - origin.z) as f32];
        let rel2 = [(seg[1].x - origin.x) as f32, (seg[1].y - origin.y) as f32, (seg[1].z - origin.z) as f32];
        crate::gpu::push_vertex3d(lines, rel1, color);
        crate::gpu::push_vertex3d(lines, rel2, color);
    }
}

fn draw_spatial_lines(app: &CadApp, painter: &egui::Painter, xf: &Xf) {
    let Ok(st) = app.session.state() else { return };
    let space = app.session.space();
    let Some(store) = st.doc.space(&space) else { return };
    let sel = app.session.selection();
    let t = Tokens::get();
    let selection_look = Look::selection(&app.session.settings);
    let preview_look = Look::preview(&app.session.settings);
    let point_overlay = xf.camera.as_ref().is_some_and(|camera| spatial_point_overlay_for_camera(camera, &st.doc));
    let mut solids = cadcraft_doc::Solids::new(&st.doc);
    for e in store.iter() {
        // The 2D display list owns planar entities. Avoid resolving their selection, layer and
        // colour here: on a large 2D drawing this was pure O(N) work before the match fell through.
        if !st.doc.is_visible(e) {
            continue;
        }
        let block_solids = matches!(e.kind, cadcraft_doc::EntityKind::Insert(_)) && solids.any_in(e);
        if !block_solids && !is_spatial_pass_entity(e, point_overlay) {
            continue;
        }
        let is_sel = sel.contains(&e.handle);
        let look = if is_sel {
            selection_look
        } else if app.canvas.hover == Some(e.handle) {
            Some(preview_look)
        } else {
            None
        };
        let color = if is_sel && look.is_some() {
            t.selection
        } else if !is_sel && look.is_some() {
            t.hover
        } else {
            let layer_color = st.doc.layer(&e.common.layer).map_or(cadcraft_color::Color::WHITE, |layer| layer.color);
            let rgb = e.common.color.resolve(layer_color, cadcraft_color::Color::WHITE);
            Color32::from_rgb(rgb.0, rgb.1, rgb.2)
        };
        let width = look.map(|l| l.width).unwrap_or(1.0);
        let stroke = Stroke::new(width, color);

        if block_solids {
            let mode = visual_3d_mode(&app.session.settings.vscurrent);
            let view_dir = app.session.camera().view_dir();
            solids.visit(e, &mut |i| {
                let own = if look.is_some() { color } else { Color32::from_rgb(i.rgb.0, i.rgb.1, i.rgb.2) };
                let clear = if app.session.settings.transparency_display { u32::from(i.transparency) } else { 0 };
                let alpha = (((100 - clear) * 255) / 100) as u8;
                draw_solid3d(painter, xf, i.solid, &i.place, stroke, mode, own, alpha, view_dir);
            });
            continue;
        }

        match &e.kind {
            cadcraft_doc::EntityKind::Line(l) if l.a.z != 0.0 || l.b.z != 0.0 => {
                let p1 = xf.to_screen3(l.a);
                let p2 = xf.to_screen3(l.b);
                if look.is_some_and(|l| l.dashed) {
                    painter.extend(Shape::dashed_line(&[p1, p2], stroke, 6.0, 4.0));
                } else {
                    painter.line_segment([p1, p2], stroke);
                }
            }
            cadcraft_doc::EntityKind::Ellipse(el) if el.is_spatial(e.common.extrusion) => {
                let points = el.sample_points_3d(e.common.extrusion, 128);
                draw_spatial_polyline(painter, xf, &points, stroke, look.is_some_and(|look| look.dashed));
            }
            cadcraft_doc::EntityKind::Arc(arc) if arc.center.z.abs() > 1e-6 || !e.common.extrusion.near(Vec3::Z, 1e-6) => {
                let points = arc.sample_points_3d(e.common.extrusion, 64);
                draw_spatial_polyline(painter, xf, &points, stroke, look.is_some_and(|look| look.dashed));
            }
            cadcraft_doc::EntityKind::Circle(c) if c.center.z.abs() > 1e-6 || !e.common.extrusion.near(Vec3::Z, 1e-6) => {
                let pts3 = c.sample_points_3d(e.common.extrusion, 64);
                let screen_pts: Vec<Pos2> = pts3.into_iter().map(|p| xf.to_screen3(p)).collect();
                if screen_pts.len() >= 2 {
                    if look.is_some_and(|l| l.dashed) {
                        painter.extend(Shape::dashed_line(&screen_pts, stroke, 6.0, 4.0));
                    } else {
                        painter.add(Shape::line(screen_pts, stroke));
                    }
                }
            }
            cadcraft_doc::EntityKind::LwPolyline(pl) if pl.elevation.abs() > 1e-6 || !e.common.extrusion.near(Vec3::Z, 1e-6) => {
                let pts3 = spatial_lwpolyline_path(pl, e.common.extrusion, 1.0 / xf.scale.max(1e-12));
                draw_spatial_polyline(painter, xf, &pts3, stroke, look.is_some_and(|l| l.dashed));
            }
            cadcraft_doc::EntityKind::Polyline3d(pl) if pl.is_spatial() => {
                draw_spatial_polyline(painter, xf, &pl.path_3d(), stroke, look.is_some_and(|l| l.dashed));
            }
            // Spatial splines (any control/fit point off the XY plane) are tessellated in 3D and
            // projected with the camera; planar ones stay in the 2D display list only.
            cadcraft_doc::EntityKind::Spline(s) if !s.is_planar() => {
                let tol = (0.5 / xf.scale.max(1e-12)).max(1e-9);
                draw_spatial_polyline(painter, xf, &s.tessellate3(tol), stroke, look.is_some_and(|l| l.dashed));
            }
            cadcraft_doc::EntityKind::Text(text) if text.insert.z.abs() > 1e-6 || !e.common.extrusion.near(Vec3::Z, 1e-6) => {
                let strokes = cadcraft_render::text_strokes_3d(&st.doc, text, e.common.extrusion);
                for s in strokes {
                    let screen_pts: Vec<Pos2> = s.into_iter().map(|p| xf.to_screen3(p)).collect();
                    if screen_pts.len() >= 2 {
                        painter.add(Shape::line(screen_pts, stroke));
                    }
                }
            }
            cadcraft_doc::EntityKind::Point(p)
                if p.p.z.abs() > 1e-6
                    || (spatial_point_overlay(xf) && st.doc.header.i64("PDMODE", 0) & 32 != 0 && st.doc.header.i64("PDMODE", 0) & 31 != 1) =>
            {
                let view_height = (xf.rect.height() as f64) / xf.scale.max(1e-12);
                let pdmode = st.doc.header.i64("PDMODE", 0);
                let pdsize = st.doc.header.f64("PDSIZE", 0.0);
                let size = cadcraft_render::point::size(pdsize, view_height);
                let tol = 0.5 / xf.scale.max(1e-12);
                let fig = cadcraft_render::point::figure(pdmode, size, Vec2::ZERO, p.angle, tol);
                let sp = xf.to_screen3(p.p);
                if fig.dot {
                    painter.rect_filled(Rect::from_center_size(sp, vec2(2.0, 2.0)), 0.0, color);
                    if look.is_some() {
                        painter.circle_stroke(sp, 3.0, Stroke::new(1.0, color));
                    }
                }
                if !fig.lines.is_empty() {
                    // POINT symbols stay in the world XY plane at the entity's real elevation.
                    let (ax, ay) = (Vec3::X, Vec3::Y);
                    for l in &fig.lines {
                        let pts3: Vec<Vec3> = l.iter().map(|pt| p.p + ax * pt.x + ay * pt.y).collect();
                        draw_spatial_polyline(painter, xf, &pts3, stroke, look.is_some_and(|lk| lk.dashed));
                    }
                }
            }
            cadcraft_doc::EntityKind::Face3d(f) => {
                let mode = visual_3d_mode(&app.session.settings.vscurrent);
                let transparency = if app.session.settings.transparency_display {
                    match e.common.transparency {
                        cadcraft_doc::Transparency::Percent(p) => p.min(90),
                        cadcraft_doc::Transparency::ByLayer => st.doc.layer(&e.common.layer).map_or(0, |l| l.transparency.min(90)),
                        cadcraft_doc::Transparency::ByBlock => 0,
                    }
                } else {
                    0
                };
                let alpha = (((100 - transparency as u32) * 255) / 100) as u8;
                draw_face3d(painter, xf, f, stroke, mode, color, alpha);
            }
            cadcraft_doc::EntityKind::Solid3d(s) => {
                let mode = visual_3d_mode(&app.session.settings.vscurrent);
                let transparency = if app.session.settings.transparency_display {
                    match e.common.transparency {
                        cadcraft_doc::Transparency::Percent(p) => p.min(90),
                        cadcraft_doc::Transparency::ByLayer => st.doc.layer(&e.common.layer).map_or(0, |l| l.transparency.min(90)),
                        cadcraft_doc::Transparency::ByBlock => 0,
                    }
                } else {
                    0
                };
                let alpha = (((100 - transparency as u32) * 255) / 100) as u8;
                let view_dir = app.session.camera().view_dir();
                draw_solid3d(painter, xf, s, &cadcraft_doc::Placement::IDENTITY, stroke, mode, color, alpha, view_dir);
            }
            _ => {}
        }
    }
}

fn draw_face3d(painter: &egui::Painter, xf: &Xf, f: &cadcraft_doc::Face3d, stroke: Stroke, mode: Visual3dMode, color: Color32, alpha: u8) {
    let c = &f.corners;
    let is_triangle = c[2] == c[3];
    let show_faces = matches!(mode, Visual3dMode::Conceptual | Visual3dMode::Shaded | Visual3dMode::ShadedWithEdges | Visual3dMode::ShadesOfGray);
    let show_edges = matches!(mode, Visual3dMode::Wireframe | Visual3dMode::Conceptual | Visual3dMode::ShadedWithEdges | Visual3dMode::ShadesOfGray);
    if show_faces {
        let v1 = c[1] - c[0];
        let v2 = c[2] - c[0];
        let n = v1.cross(v2);
        let normal = if n.len() > 1e-9 { n.normalized() } else { Vec3::Z };
        let light = Vec3::new(0.5, 0.5, 0.707).normalized();
        let factor = face_shade(light, normal, mode);
        let [r, g, b] = shade_rgb([color.r(), color.g(), color.b()], factor, mode);
        let fill_color = Color32::from_rgba_unmultiplied(r, g, b, alpha);

        let pts: Vec<Pos2> = if is_triangle {
            vec![xf.to_screen3(c[0]), xf.to_screen3(c[1]), xf.to_screen3(c[2])]
        } else {
            vec![xf.to_screen3(c[0]), xf.to_screen3(c[1]), xf.to_screen3(c[2]), xf.to_screen3(c[3])]
        };
        if pts.iter().all(|p| p.x.is_finite() && p.y.is_finite()) && pts.len() >= 3 {
            painter.add(Shape::convex_polygon(pts, fill_color, Stroke::NONE));
        }
    }

    if show_edges {
        let edge_count = if is_triangle { 3 } else { 4 };
        for i in 0..edge_count {
            if f.hidden_edges & (1 << i) == 0 {
                let next = if is_triangle && i == 2 { 0 } else { (i + 1) % 4 };
                let p1 = c[i];
                let p2 = c[next];
                if p1 != p2 {
                    let s1 = xf.to_screen3(p1);
                    let s2 = xf.to_screen3(p2);
                    if s1.x.is_finite() && s1.y.is_finite() && s2.x.is_finite() && s2.y.is_finite() {
                        painter.line_segment([s1, s2], stroke);
                    }
                }
            }
        }
    }
}

/// Heurística angular provisional para mallas cerradas sin procedencia topológica:
/// Si dos caras contiguas tienen un ángulo diedro mayor a 30° (dot < cos(30°) ≈ 0.866),
/// se tratan provisionalmente como arista viva (crease). Si el diedro es menor o igual a 30°,
/// solo se dibujan cuando forman silueta con la cámara.
/// NOTA: Esto es una heurística geométrica provisional, no un estándar industrial ni una
/// garantía formal de discretización. Cuando existe procedencia topológica (e.g. extrusiones
/// poligonales), las aristas topológicas reales se conservan sin importar su ángulo diedro.
const CREASE_ANGLE_DOT_HEURISTIC: f64 = 0.866_025_403_784_438_6;

fn classify_solid_edges(s: &cadcraft_doc::Solid3d, view_dir: Vec3) -> Vec<(Vec3, Vec3)> {
    let quantize = |v: Vec3| -> (i64, i64, i64) { ((v.x * 10000.0).round() as i64, (v.y * 10000.0).round() as i64, (v.z * 10000.0).round() as i64) };

    let is_smooth_curved =
        s.recipe.features.iter().any(|f| matches!(f.op, cadcraft_doc::FeatureOp::Cylinder { .. } | cadcraft_doc::FeatureOp::Sphere { .. }));

    struct EdgeRecord {
        p1: Vec3,
        p2: Vec3,
        normals: Vec<Vec3>,
    }

    let mut edges: std::collections::HashMap<((i64, i64, i64), (i64, i64, i64)), EdgeRecord> = std::collections::HashMap::new();

    for f in &s.faces {
        let c = &f.corners;
        let is_triangle = c[2] == c[3];
        let edge_count = if is_triangle { 3 } else { 4 };
        let v1 = c[1] - c[0];
        let v2 = c[2] - c[0];
        let n = v1.cross(v2);
        if n.len() <= 1e-9 {
            continue;
        }
        let normal = n.normalized();

        for i in 0..edge_count {
            let next = if is_triangle && i == 2 { 0 } else { (i + 1) % 4 };
            let p1 = c[i];
            let p2 = c[next];
            if p1 == p2 {
                continue;
            }
            let q1 = quantize(p1);
            let q2 = quantize(p2);
            if q1 == q2 {
                continue;
            }
            let key = if q1 < q2 { (q1, q2) } else { (q2, q1) };
            let rec = edges.entry(key).or_insert_with(|| EdgeRecord { p1, p2, normals: Vec::with_capacity(2) });
            if rec.normals.len() < 8 {
                rec.normals.push(normal);
            }
        }
    }

    let mut result = Vec::new();

    for rec in edges.values() {
        let draw_this_edge = match rec.normals.len() {
            0 => false,
            1 => {
                // Open boundary edge: edge belongs to only 1 face (open sheet / unclosed mesh). Always draw.
                true
            }
            _ => {
                if !is_smooth_curved {
                    // Sólido facetado (e.g. extrusión de polígono, prisma o caja):
                    // Todas las aristas topológicas reales se conservan, incluso si el ángulo diedro es <= 30°.
                    // Solo se descartan diagonales coplanares idénticas (diedro 0°, n1 . n2 > 0.9999) fruto de triangulación plana.
                    let coplanar = rec.normals.windows(2).all(|w| w[0].dot(w[1]) > 0.9999);
                    !coplanar
                } else {
                    // Superficie analítica curva discretizada (cilindro / esfera):
                    // Evaluar si es arista viva (diedro > 30° como heurística provisional) o silueta respecto a la cámara.
                    let mut is_crease = false;
                    let mut has_front = false;
                    let mut has_back = false;

                    // Robusto para 2 o más normales (incidencias no manifold)
                    for i in 0..rec.normals.len() {
                        let ni = rec.normals[i];
                        let dot_cam = ni.dot(view_dir);
                        // Tolerancia de 1e-5 para estados casi tangentes de cámara (grazing angles)
                        if dot_cam > 1e-5 {
                            has_front = true;
                        } else if dot_cam < -1e-5 {
                            has_back = true;
                        }

                        for nj in rec.normals.iter().skip(i + 1) {
                            if ni.dot(*nj) < CREASE_ANGLE_DOT_HEURISTIC {
                                is_crease = true;
                                break;
                            }
                        }
                        if is_crease {
                            break;
                        }
                    }

                    is_crease || (view_dir.len() > 1e-6 && has_front && has_back)
                }
            }
        };

        if draw_this_edge {
            result.push((rec.p1, rec.p2));
        }
    }

    result
}

/// Maximum face count of a Solid3d for which the hover overlay still classifies and draws
/// every edge. Above this, the overlay draws only the bounding-box wireframe: classifying
/// tens of thousands of degenerate boolean faces on every frame is both a CPU stall and
/// unreadable (long thin triangles fan across the whole viewport).
const SOLID_HOVER_OVERLAY_MAX_FACES: usize = 2048;

/// Whether the hover overlay draws only the bounding box instead of every edge of a solid.
fn solid_hover_uses_bbox(face_count: usize) -> bool {
    face_count > SOLID_HOVER_OVERLAY_MAX_FACES
}

/// The 12 edges of a 3D bounding box (used for mega-solid hover).
fn bbox_edges(bbox: &cadcraft_doc::Bounds3) -> Vec<(Vec3, Vec3)> {
    if bbox.is_empty() {
        return Vec::new();
    }
    let (min, max) = (bbox.min, bbox.max);
    let c = [
        Vec3::new(min.x, min.y, min.z),
        Vec3::new(max.x, min.y, min.z),
        Vec3::new(max.x, max.y, min.z),
        Vec3::new(min.x, max.y, min.z),
        Vec3::new(min.x, min.y, max.z),
        Vec3::new(max.x, min.y, max.z),
        Vec3::new(max.x, max.y, max.z),
        Vec3::new(min.x, max.y, max.z),
    ];
    [(0, 1), (1, 2), (2, 3), (3, 0), (4, 5), (5, 6), (6, 7), (7, 4), (0, 4), (1, 5), (2, 6), (3, 7)].map(|(a, b)| (c[a], c[b])).to_vec()
}

/// The hover outline of a solid: lines only, no face fills (a filled horizontal cylinder in plan
/// view reads as an infinite band). It is drawn on the GPU against the depth of the shaded faces,
/// so edges behind them stay hidden; drawn on top they made opaque solids look see-through.
fn build_hover_mesh(solid: &cadcraft_doc::Solid3d, origin: Vec3, view_dir: Vec3, color: Color32) -> crate::gpu::Mesh3dData {
    let mut m = crate::gpu::Mesh3dData::default();
    let edges = if solid_hover_uses_bbox(solid.faces.len()) { bbox_edges(&solid.bbox) } else { classify_solid_edges(solid, view_dir) };
    let color = crate::gpu::premultiplied_u8([color.r(), color.g(), color.b()], 255);
    for (a, b) in edges {
        for p in [a, b] {
            let p = p - origin;
            crate::gpu::push_vertex3d(&mut m.lines, [p.x as f32, p.y as f32, p.z as f32], color);
        }
    }
    m
}

/// The depth interval to spread the z-buffer over: `(middle, half)`, along the view direction and
/// relative to `target`. Only the objects that can show in the view (`half_view`: half its width
/// and height in drawing units) count, so one far away doesn't cost the visible ones the precision
/// that tells their front faces from their back ones.
fn depth_window(bounds: &[cadcraft_doc::Bounds3], axes: [Vec3; 3], target: Vec3, half_view: [f64; 2]) -> (f64, f64) {
    let [right, up, view_dir] = axes;
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for b in bounds {
        let (c, h) = (b.center() - target, b.size() * 0.5);
        let reach = |axis: Vec3| axis.x.abs() * h.x + axis.y.abs() * h.y + axis.z.abs() * h.z;
        if c.dot(right).abs() > reach(right) + half_view[0] || c.dot(up).abs() > reach(up) + half_view[1] {
            continue;
        }
        let (d, r) = (c.dot(view_dir), reach(view_dir));
        if d.is_finite() && r.is_finite() {
            lo = lo.min(d - r);
            hi = hi.max(d + r);
        }
    }
    // Room for what the bounds leave out (point markers are sized on screen).
    let margin = (half_view[0] + half_view[1]).max(1e-9);
    if lo > hi { (0.0, margin) } else { ((lo + hi) * 0.5, (hi - lo) * 0.505 + margin) }
}

fn draw_solid3d(
    painter: &egui::Painter,
    xf: &Xf,
    s: &cadcraft_doc::Solid3d,
    place: &cadcraft_doc::Placement,
    stroke: Stroke,
    mode: Visual3dMode,
    color: Color32,
    alpha: u8,
    view_dir: Vec3,
) {
    if s.faces.is_empty() {
        return;
    }
    let show_faces = matches!(mode, Visual3dMode::Conceptual | Visual3dMode::Shaded | Visual3dMode::ShadedWithEdges | Visual3dMode::ShadesOfGray);
    let show_edges = matches!(mode, Visual3dMode::Wireframe | Visual3dMode::Conceptual | Visual3dMode::ShadedWithEdges | Visual3dMode::ShadesOfGray);

    // Step 1: Render filled faces (separated from edge lines)
    if show_faces {
        let light = Vec3::new(0.5, 0.5, 0.707).normalized();
        for f in &s.faces {
            let c = place.face(f.corners);
            let is_triangle = c[2] == c[3];
            let v1 = c[1] - c[0];
            let v2 = c[2] - c[0];
            let n = v1.cross(v2);
            if n.len() <= 1e-9 {
                continue;
            }
            let normal = n.normalized();
            let factor = face_shade(light, normal, mode);
            let [r, g, b] = shade_rgb([color.r(), color.g(), color.b()], factor, mode);
            let fill_color = Color32::from_rgba_unmultiplied(r, g, b, alpha);

            let pts: Vec<Pos2> = if is_triangle {
                vec![xf.to_screen3(c[0]), xf.to_screen3(c[1]), xf.to_screen3(c[2])]
            } else {
                vec![xf.to_screen3(c[0]), xf.to_screen3(c[1]), xf.to_screen3(c[2]), xf.to_screen3(c[3])]
            };
            if pts.iter().all(|p| p.x.is_finite() && p.y.is_finite()) && pts.len() >= 3 {
                let area2 = (pts[1].x - pts[0].x) * (pts[2].y - pts[0].y) - (pts[1].y - pts[0].y) * (pts[2].x - pts[0].x);
                if area2.abs() >= 1e-2 {
                    painter.add(Shape::convex_polygon(pts, fill_color, Stroke::NONE));
                }
            }
        }
    }

    // Step 2: Render classified edges
    if show_edges {
        draw_solid3d_edges(painter, xf, s, place, stroke, view_dir);
    }
}

/// Draw only the classified edges of a solid (no face fills).
fn draw_solid3d_edges(painter: &egui::Painter, xf: &Xf, s: &cadcraft_doc::Solid3d, place: &cadcraft_doc::Placement, stroke: Stroke, view_dir: Vec3) {
    for (p1, p2) in classify_solid_edges(s, place.local_view(view_dir)) {
        let s1 = xf.to_screen3(place.point(p1));
        let s2 = xf.to_screen3(place.point(p2));
        if s1.x.is_finite() && s1.y.is_finite() && s2.x.is_finite() && s2.y.is_finite() && s1.distance(s2) >= 0.5 {
            painter.line_segment([s1, s2], stroke);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Visual3dMode {
    Wireframe,
    Shaded,
    ShadedWithEdges,
    Conceptual,
    ShadesOfGray,
}

pub(crate) fn visual_3d_mode(vscurrent: &str) -> Visual3dMode {
    match vscurrent.trim().to_ascii_lowercase().as_str() {
        "conceptual" | "c" => Visual3dMode::Conceptual,
        "shaded" | "s" => Visual3dMode::Shaded,
        "shaded with edges" | "shaded_with_edges" | "shadedwithedges" | "edges" | "e" => Visual3dMode::ShadedWithEdges,
        "shades of gray" | "shades_of_gray" | "shadesofgray" | "gray" | "g" => Visual3dMode::ShadesOfGray,
        _ => Visual3dMode::Wireframe,
    }
}

pub(super) fn face_shade(light: Vec3, normal: Vec3, mode: Visual3dMode) -> f32 {
    let diff = normal.dot(light).abs() as f32;
    let (ambient, span) = match mode {
        Visual3dMode::Conceptual => (0.4, 0.6),
        Visual3dMode::Shaded | Visual3dMode::ShadedWithEdges => (0.25, 0.75),
        Visual3dMode::ShadesOfGray => (0.2, 0.8),
        Visual3dMode::Wireframe => (1.0, 0.0),
    };
    ambient + span * diff
}

pub(super) fn shade_rgb(color: [u8; 3], factor: f32, mode: Visual3dMode) -> [u8; 3] {
    let (r, g, b) = if mode == Visual3dMode::ShadesOfGray {
        let l = (0.299 * f32::from(color[0]) + 0.587 * f32::from(color[1]) + 0.114 * f32::from(color[2])).clamp(0.0, 255.0);
        (l, l, l)
    } else {
        (f32::from(color[0]), f32::from(color[1]), f32::from(color[2]))
    };
    [((r * factor).clamp(0.0, 255.0)) as u8, ((g * factor).clamp(0.0, 255.0)) as u8, ((b * factor).clamp(0.0, 255.0)) as u8]
}

/// Silhouette and crease edges of a mesh, worked out once per mesh and view direction: the items
/// of an array share them.
#[derive(Default)]
struct SolidEdgeCache(std::collections::HashMap<(usize, [i64; 3]), Vec<(Vec3, Vec3)>>);

impl SolidEdgeCache {
    fn of(&mut self, s: &cadcraft_doc::Solid3d, view: Vec3) -> &[(Vec3, Vec3)] {
        let q = |v: f64| (v * 1000.0).round() as i64;
        let key = (std::ptr::from_ref(s) as usize, [q(view.x), q(view.y), q(view.z)]);
        self.0.entry(key).or_insert_with(|| classify_solid_edges(s, view))
    }
}

/// How one solid goes into the GPU mesh.
struct SolidPaint {
    origin: Vec3,
    light: Vec3,
    mode: Visual3dMode,
    view_dir: Vec3,
    rgb: [u8; 3],
    alpha: u8,
}

impl SolidPaint {
    fn push(&self, m: &mut crate::gpu::Mesh3dData, s: &cadcraft_doc::Solid3d, place: &cadcraft_doc::Placement, edges: &mut SolidEdgeCache) {
        let (mode, origin) = (self.mode, self.origin);
        if s.faces.is_empty() {
            return;
        }
        m.solids += 1;
        let show_faces = matches!(mode, Visual3dMode::Conceptual | Visual3dMode::Shaded | Visual3dMode::ShadedWithEdges | Visual3dMode::ShadesOfGray);
        let show_edges =
            matches!(mode, Visual3dMode::Wireframe | Visual3dMode::Conceptual | Visual3dMode::ShadedWithEdges | Visual3dMode::ShadesOfGray);
        let rel = |p: Vec3| [(p.x - origin.x) as f32, (p.y - origin.y) as f32, (p.z - origin.z) as f32];
        if show_faces {
            for f in &s.faces {
                let c = place.face(f.corners);
                let is_triangle = c[2] == c[3];
                let n = (c[1] - c[0]).cross(c[2] - c[0]);
                if n.len() <= 1e-9 {
                    continue;
                }
                let [r, g, b] = shade_rgb(self.rgb, face_shade(self.light, n.normalized(), mode), mode);
                let fill = crate::gpu::premultiplied_u8([r, g, b], self.alpha);
                for i in if is_triangle { &[0, 1, 2][..] } else { &[0, 1, 2, 0, 2, 3][..] } {
                    crate::gpu::push_vertex3d(&mut m.tris, rel(c[*i]), fill);
                }
            }
        }
        // Classified edges (suppressed for pure Shaded).
        if show_edges {
            let edge_col = crate::gpu::premultiplied_u8(self.rgb, self.alpha);
            for &(a, b) in edges.of(s, place.local_view(self.view_dir)) {
                crate::gpu::push_vertex3d(&mut m.lines, rel(place.point(a)), edge_col);
                crate::gpu::push_vertex3d(&mut m.lines, rel(place.point(b)), edge_col);
            }
        }
    }
}

/// What the 3D mesh is built from, taken from the session so the build can run on its own thread.
struct MeshScene {
    doc: std::sync::Arc<cadcraft_doc::Drawing>,
    space: cadcraft_doc::Space,
    selection: Vec<Handle>,
    settings: cadcraft_engine::Settings,
    camera: OrbitCamera,
    pixel_size: f64,
    /// The theme's colours, read where they are set (the UI thread).
    tokens: Tokens,
}

impl MeshScene {
    fn of(session: &cadcraft_engine::Session) -> Option<Self> {
        let st = session.state().ok()?;
        Some(Self {
            doc: st.doc.clone(),
            space: session.space(),
            selection: session.selection(),
            settings: session.settings.clone(),
            camera: session.preview_camera().unwrap_or_else(|| session.camera()),
            pixel_size: session.pixel_size(),
            tokens: Tokens::get(),
        })
    }

    /// Whether the mesh is large enough to take a noticeable part of a frame.
    #[cfg(not(target_arch = "wasm32"))]
    fn is_heavy(&self) -> bool {
        let Some(store) = self.doc.space(&self.space) else { return false };
        let mut solids = cadcraft_doc::Solids::new(&self.doc);
        let mut faces = 0usize;
        for e in store.iter().filter(|e| self.doc.is_visible(e)) {
            solids.visit(e, &mut |i| faces = faces.saturating_add(i.solid.faces.len()));
            if faces > BACKGROUND_FACES {
                return true;
            }
        }
        false
    }

    fn build(&self, origin: Vec3, view_dir: Vec3, mode: Visual3dMode, hover_handle: Option<cadcraft_doc::Handle>) -> crate::gpu::Mesh3dData {
        let scene = self;
        let mut m = crate::gpu::Mesh3dData::default();
        let Some(store) = scene.doc.space(&scene.space) else { return m };
        let sel = &scene.selection;
        let t = &scene.tokens;
        let selection_look = Look::selection(&scene.settings);
        let preview_look = Look::preview(&scene.settings);
        let camera = scene.camera;

        let light = Vec3::new(0.5, 0.5, 0.707).normalized();
        let point_overlay = spatial_point_overlay_for_camera(&camera, &scene.doc);

        let mut solids = cadcraft_doc::Solids::new(&scene.doc);
        let mut edge_cache = SolidEdgeCache::default();

        for e in store.iter() {
            if !scene.doc.is_visible(e) {
                continue;
            }
            let block_solids = matches!(e.kind, cadcraft_doc::EntityKind::Insert(_)) && solids.any_in(e);
            if !block_solids && !is_spatial_pass_entity(e, point_overlay) {
                continue;
            }
            let is_sel = sel.contains(&e.handle);
            let look = if is_sel {
                selection_look
            } else if hover_handle == Some(e.handle) {
                Some(preview_look)
            } else {
                None
            };
            let (color_r, color_g, color_b) = if is_sel && look.is_some() {
                (t.selection.r(), t.selection.g(), t.selection.b())
            } else if !is_sel && look.is_some() {
                (t.hover.r(), t.hover.g(), t.hover.b())
            } else {
                let layer_color = scene.doc.layer(&e.common.layer).map_or(cadcraft_color::Color::WHITE, |layer| layer.color);
                let rgb = e.common.color.resolve(layer_color, cadcraft_color::Color::WHITE);
                (rgb.0, rgb.1, rgb.2)
            };
            let transparency = if scene.settings.transparency_display {
                match e.common.transparency {
                    cadcraft_doc::Transparency::Percent(p) => p.min(90),
                    cadcraft_doc::Transparency::ByLayer => scene.doc.layer(&e.common.layer).map_or(0, |l| l.transparency.min(90)),
                    cadcraft_doc::Transparency::ByBlock => 0,
                }
            } else {
                0
            };
            let alpha = (((100 - transparency as u32) * 255) / 100) as u8;
            let edge_col = crate::gpu::premultiplied_u8([color_r, color_g, color_b], alpha);

            // The solids inside a block reference or array: their own colours, unless the reference
            // is picked or hovered.
            if block_solids {
                solids.visit(e, &mut |i| {
                    let (rgb, alpha) = match look {
                        Some(_) => ([color_r, color_g, color_b], alpha),
                        None => {
                            let clear = if scene.settings.transparency_display { u32::from(i.transparency) } else { 0 };
                            ([i.rgb.0, i.rgb.1, i.rgb.2], (((100 - clear) * 255) / 100) as u8)
                        }
                    };
                    SolidPaint { origin, light, mode, view_dir, rgb, alpha }.push(&mut m, i.solid, &i.place, &mut edge_cache);
                });
                continue;
            }

            match &e.kind {
                cadcraft_doc::EntityKind::Face3d(f) => {
                    let c = &f.corners;
                    let is_triangle = c[2] == c[3];
                    let show_faces =
                        matches!(mode, Visual3dMode::Conceptual | Visual3dMode::Shaded | Visual3dMode::ShadedWithEdges | Visual3dMode::ShadesOfGray);
                    let show_edges = matches!(
                        mode,
                        Visual3dMode::Wireframe | Visual3dMode::Conceptual | Visual3dMode::ShadedWithEdges | Visual3dMode::ShadesOfGray
                    );
                    // 1. Filled faces (Conceptual/Shaded/Shaded with Edges/Shades of Gray)
                    if show_faces {
                        let v1 = c[1] - c[0];
                        let v2 = c[2] - c[0];
                        let n = v1.cross(v2);
                        if n.len() > 1e-9 {
                            let normal = n.normalized();
                            let factor = face_shade(light, normal, mode);
                            let [r, g, b] = shade_rgb([color_r, color_g, color_b], factor, mode);
                            let fill_col = crate::gpu::premultiplied_u8([r, g, b], alpha);

                            let p0 = [(c[0].x - origin.x) as f32, (c[0].y - origin.y) as f32, (c[0].z - origin.z) as f32];
                            let p1 = [(c[1].x - origin.x) as f32, (c[1].y - origin.y) as f32, (c[1].z - origin.z) as f32];
                            let p2 = [(c[2].x - origin.x) as f32, (c[2].y - origin.y) as f32, (c[2].z - origin.z) as f32];

                            crate::gpu::push_vertex3d(&mut m.tris, p0, fill_col);
                            crate::gpu::push_vertex3d(&mut m.tris, p1, fill_col);
                            crate::gpu::push_vertex3d(&mut m.tris, p2, fill_col);

                            if !is_triangle {
                                let p3 = [(c[3].x - origin.x) as f32, (c[3].y - origin.y) as f32, (c[3].z - origin.z) as f32];
                                crate::gpu::push_vertex3d(&mut m.tris, p0, fill_col);
                                crate::gpu::push_vertex3d(&mut m.tris, p2, fill_col);
                                crate::gpu::push_vertex3d(&mut m.tris, p3, fill_col);
                            }
                        }
                    }
                    // 2. Edges according to hidden_edges
                    if show_edges {
                        let edge_count = if is_triangle { 3 } else { 4 };
                        for i in 0..edge_count {
                            if f.hidden_edges & (1 << i) == 0 {
                                let next = if is_triangle && i == 2 { 0 } else { (i + 1) % 4 };
                                let p1 = c[i];
                                let p2 = c[next];
                                if p1 != p2 {
                                    let rel1 = [(p1.x - origin.x) as f32, (p1.y - origin.y) as f32, (p1.z - origin.z) as f32];
                                    let rel2 = [(p2.x - origin.x) as f32, (p2.y - origin.y) as f32, (p2.z - origin.z) as f32];
                                    crate::gpu::push_vertex3d(&mut m.lines, rel1, edge_col);
                                    crate::gpu::push_vertex3d(&mut m.lines, rel2, edge_col);
                                }
                            }
                        }
                    }
                }
                cadcraft_doc::EntityKind::Solid3d(s) => {
                    let paint = SolidPaint { origin, light, mode, view_dir, rgb: [color_r, color_g, color_b], alpha };
                    paint.push(&mut m, s, &cadcraft_doc::Placement::IDENTITY, &mut edge_cache);
                }
                cadcraft_doc::EntityKind::Line(l) if l.a.z != 0.0 || l.b.z != 0.0 => {
                    let rel1 = [(l.a.x - origin.x) as f32, (l.a.y - origin.y) as f32, (l.a.z - origin.z) as f32];
                    let rel2 = [(l.b.x - origin.x) as f32, (l.b.y - origin.y) as f32, (l.b.z - origin.z) as f32];
                    crate::gpu::push_vertex3d(&mut m.lines, rel1, edge_col);
                    crate::gpu::push_vertex3d(&mut m.lines, rel2, edge_col);
                }
                cadcraft_doc::EntityKind::Circle(c) if c.center.z.abs() > 1e-6 || !e.common.extrusion.near(Vec3::Z, 1e-6) => {
                    let pts3 = c.sample_points_3d(e.common.extrusion, 64);
                    for seg in pts3.windows(2) {
                        let rel1 = [(seg[0].x - origin.x) as f32, (seg[0].y - origin.y) as f32, (seg[0].z - origin.z) as f32];
                        let rel2 = [(seg[1].x - origin.x) as f32, (seg[1].y - origin.y) as f32, (seg[1].z - origin.z) as f32];
                        crate::gpu::push_vertex3d(&mut m.lines, rel1, edge_col);
                        crate::gpu::push_vertex3d(&mut m.lines, rel2, edge_col);
                    }
                    if let (Some(first), Some(last)) = (pts3.first(), pts3.last()) {
                        let rel1 = [(last.x - origin.x) as f32, (last.y - origin.y) as f32, (last.z - origin.z) as f32];
                        let rel2 = [(first.x - origin.x) as f32, (first.y - origin.y) as f32, (first.z - origin.z) as f32];
                        crate::gpu::push_vertex3d(&mut m.lines, rel1, edge_col);
                        crate::gpu::push_vertex3d(&mut m.lines, rel2, edge_col);
                    }
                }
                cadcraft_doc::EntityKind::Ellipse(el) if el.is_spatial(e.common.extrusion) => {
                    let points = el.sample_points_3d(e.common.extrusion, 128);
                    push_3d_polyline(&mut m.lines, origin, &points, edge_col);
                }
                cadcraft_doc::EntityKind::Arc(arc) if arc.center.z.abs() > 1e-6 || !e.common.extrusion.near(Vec3::Z, 1e-6) => {
                    let points = arc.sample_points_3d(e.common.extrusion, 64);
                    push_3d_polyline(&mut m.lines, origin, &points, edge_col);
                }
                cadcraft_doc::EntityKind::LwPolyline(pl) if pl.elevation.abs() > 1e-6 || !e.common.extrusion.near(Vec3::Z, 1e-6) => {
                    let pts3 = spatial_lwpolyline_path(pl, e.common.extrusion, scene.pixel_size);
                    push_3d_polyline(&mut m.lines, origin, &pts3, edge_col);
                }
                cadcraft_doc::EntityKind::Polyline3d(pl) if pl.is_spatial() => {
                    push_3d_polyline(&mut m.lines, origin, &pl.path_3d(), edge_col);
                }
                // Spatial splines are meshed with their real XYZ, like the other spatial entities
                // (this is the GPU path; the CPU path in `draw_spatial_lines` has its own arm).
                // Planar ones stay in the 2D display list only.
                cadcraft_doc::EntityKind::Spline(s) if !s.is_planar() => {
                    let tol = (0.5 * scene.pixel_size).max(1e-9);
                    push_3d_polyline(&mut m.lines, origin, &s.tessellate3(tol), edge_col);
                }
                cadcraft_doc::EntityKind::Text(text) if text.insert.z.abs() > 1e-6 || !e.common.extrusion.near(Vec3::Z, 1e-6) => {
                    let strokes = cadcraft_render::text_strokes_3d(&scene.doc, text, e.common.extrusion);
                    for s in strokes {
                        for seg in s.windows(2) {
                            let rel1 = [(seg[0].x - origin.x) as f32, (seg[0].y - origin.y) as f32, (seg[0].z - origin.z) as f32];
                            let rel2 = [(seg[1].x - origin.x) as f32, (seg[1].y - origin.y) as f32, (seg[1].z - origin.z) as f32];
                            crate::gpu::push_vertex3d(&mut m.lines, rel1, edge_col);
                            crate::gpu::push_vertex3d(&mut m.lines, rel2, edge_col);
                        }
                    }
                }
                cadcraft_doc::EntityKind::Point(p)
                    if p.p.z.abs() > 1e-6
                        || (!camera.is_plan() && scene.doc.header.i64("PDMODE", 0) & 32 != 0 && scene.doc.header.i64("PDMODE", 0) & 31 != 1) =>
                {
                    let cam = camera;
                    let view_height = cam.height.max(1e-12);
                    let pdmode = scene.doc.header.i64("PDMODE", 0);
                    let pdsize = scene.doc.header.f64("PDSIZE", 0.0);
                    let size = cadcraft_render::point::size(pdsize, view_height);
                    let tol = scene.pixel_size.max(1e-6);
                    let fig = cadcraft_render::point::figure(pdmode, size, Vec2::ZERO, p.angle, tol);
                    if fig.dot && p.p.z.abs() > 1e-6 {
                        let half = scene.pixel_size.max(1e-6) * 1.5;
                        let r = cam.right_dir() * half;
                        let u = cam.up_dir() * half;
                        for (a3, b3) in [(p.p - r, p.p + r), (p.p - u, p.p + u)] {
                            let rel1 = [(a3.x - origin.x) as f32, (a3.y - origin.y) as f32, (a3.z - origin.z) as f32];
                            let rel2 = [(b3.x - origin.x) as f32, (b3.y - origin.y) as f32, (b3.z - origin.z) as f32];
                            crate::gpu::push_vertex3d(&mut m.lines, rel1, edge_col);
                            crate::gpu::push_vertex3d(&mut m.lines, rel2, edge_col);
                        }
                    }
                    if !fig.lines.is_empty() {
                        // Keep the marker in the world XY plane at the entity's real elevation.
                        let (ax, ay) = (Vec3::X, Vec3::Y);
                        for l in &fig.lines {
                            let pts3: Vec<Vec3> = l.iter().map(|pt| p.p + ax * pt.x + ay * pt.y).collect();
                            push_3d_polyline(&mut m.lines, origin, &pts3, edge_col);
                        }
                    }
                }
                _ => {}
            }
        }

        m
    }
}

/// Faces from which the 3D mesh is built off the UI thread (about 100 ms of work).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const BACKGROUND_FACES: usize = 200_000;

/// A 3D mesh being built on its own thread, for the key and origin it will be shown with.
struct MeshJob {
    key: u64,
    origin: Vec3,
    mesh: std::sync::mpsc::Receiver<crate::gpu::Mesh3dData>,
}

pub(crate) fn build_3d_mesh(
    session: &cadcraft_engine::Session,
    origin: Vec3,
    view_dir: Vec3,
    mode: Visual3dMode,
    hover_handle: Option<cadcraft_doc::Handle>,
) -> crate::gpu::Mesh3dData {
    MeshScene::of(session).map_or_else(Default::default, |scene| scene.build(origin, view_dir, mode, hover_handle))
}

/// Start building the mesh on its own thread when it is heavy; false when it should be built now.
fn spawn_mesh(
    c: &mut CanvasState,
    session: &cadcraft_engine::Session,
    ctx: &egui::Context,
    key: u64,
    args: (Vec3, Vec3, Visual3dMode, Option<Handle>),
) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(scene) = MeshScene::of(session) else { return false };
        if !scene.is_heavy() {
            return false;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (origin, view_dir, mode, hover) = args;
        let ctx = ctx.clone();
        let started = std::thread::Builder::new().name("mesh-3d".into()).spawn(move || {
            let _ = tx.send(scene.build(origin, view_dir, mode, hover));
            ctx.request_repaint();
        });
        if started.is_err() {
            return false;
        }
        c.spatial3d_job = Some(MeshJob { key, origin, mesh: rx });
        c.mesh3d_rebuilds += 1;
        true
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (c, session, ctx, key, args);
        false
    }
}

/// Show the mesh of a finished job.
fn deliver_mesh(c: &mut CanvasState) {
    let Some(job) = &c.spatial3d_job else { return };
    match job.mesh.try_recv() {
        Err(std::sync::mpsc::TryRecvError::Empty) => return,
        Ok(mesh) => {
            c.mesh3d_counts = mesh.counts();
            if let Ok(mut slot) = c.spatial3d_slot.lock() {
                *slot = Some(mesh);
            }
        }
        // The thread failed: keep what is shown rather than starting it again every frame.
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
    }
    c.spatial3d_key = Some(job.key);
    c.spatial3d_origin = job.origin;
    c.spatial3d_job = None;
}

/// Where the 3D mesh's vertices are measured from. `built` is the origin of the mesh on the GPU,
/// kept while f32 positions relative to it stay within a fraction of a pixel near `target` (the
/// middle of the view); then the model's `center`, or `target` itself when that is too far too.
fn spatial_mesh_origin(built: Option<Vec3>, center: Vec3, target: Vec3, scale: f64) -> Vec3 {
    const MAX_ERROR_PX: f64 = 0.25;
    let exact = |o: &Vec3| (*o - target).len() * f64::from(f32::EPSILON) * scale <= MAX_ERROR_PX;
    built.filter(exact).or_else(|| Some(center).filter(exact)).unwrap_or(target)
}

pub(crate) fn draw_spatial_gpu(c: &mut CanvasState, session: &cadcraft_engine::Session, painter: &egui::Painter, xf: &Xf) {
    let cam = xf.camera.unwrap_or_else(|| session.preview_camera().unwrap_or_else(|| session.camera()));
    let mode = visual_3d_mode(&session.settings.vscurrent);
    let target = cam.target;
    let right = cam.right_dir();
    let up = cam.up_dir();
    let view_dir = cam.view_dir();
    let center = xf.rect.center();

    let space = session.space();
    let state = session.state().ok();
    let in_mspace = state.is_some_and(|st| st.mspace.is_some());
    // Outside MSPACE, hover is an overlay rather than a reason to rebuild every 3D solid.
    // MSPACE keeps the existing mesh path because its highlights use a different transform.
    let mesh_hover = if in_mspace { c.hover } else { None };
    // Content-identity cache for model extents; also provides the fixed mesh origin
    // (model center) so camera movement never invalidates the 3D mesh.
    let content_key = state.map(|st| (st.uid, st.revision, std::sync::Arc::as_ptr(&st.doc) as usize));
    if let Some(st) = state
        && (c.spatial3d_extents_key != content_key || c.spatial3d_extents_space != space)
    {
        let bb3 = st.doc.extents3(&space);
        c.spatial3d_extents_center = if bb3.is_empty() { Vec3::ZERO } else { bb3.center() };
        let mut solids = cadcraft_doc::Solids::new(&st.doc);
        c.spatial3d_bounds = st.doc.space(&space).map_or_else(Vec::new, |store| {
            let shown = store.iter().filter(|e| st.doc.is_visible(e) && (is_spatial_pass_entity(e, true) || solids.any_in(e)));
            shown.map(|e| cadcraft_doc::entity_bounds3(&st.doc, e)).filter(|b| !b.is_empty()).collect()
        });
        c.spatial3d_extents_key = content_key;
        c.spatial3d_extents_space = space.clone();
    }
    deliver_mesh(c);
    let model_center = if state.is_some() { c.spatial3d_extents_center } else { Vec3::ZERO };

    // The mesh keeps its origin while the camera moves, so orbiting, panning and zooming don't
    // rebuild it, unless the view is so deep and far away that f32 positions would show.
    let built_origin = c.spatial3d_key.map(|_| c.spatial3d_origin);
    let origin = spatial_mesh_origin(built_origin, model_center, target, xf.scale);

    // Only the quantized view direction participates in the mesh key: it selects the
    // silhouette edges of curved (cylinder/sphere) solids. Faceted solids and all face
    // geometry are view-independent; azimuth/elevation/target/scale are GPU uniforms.
    let view_q = ((view_dir.x * 20.0).round() as i32, (view_dir.y * 20.0).round() as i32, (view_dir.z * 20.0).round() as i32);

    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (c.list_gen, view_q, mode as u8, session.settings.transparency_display, mesh_hover).hash(&mut h);
        [origin.x.to_bits(), origin.y.to_bits(), origin.z.to_bits()].hash(&mut h);
        if Look::selection(&session.settings).is_some() {
            state.map(|st| &st.selection).hash(&mut h);
        }
        h.finish()
    };

    if c.spatial3d_key != Some(key) && c.spatial3d_job.is_none() && !spawn_mesh(c, session, painter.ctx(), key, (origin, view_dir, mode, mesh_hover))
    {
        let mesh = build_3d_mesh(session, origin, view_dir, mode, mesh_hover);
        c.mesh3d_rebuilds += 1;
        c.mesh3d_counts = mesh.counts();
        if let Ok(mut slot) = c.spatial3d_slot.lock() {
            *slot = Some(mesh);
        }
        c.spatial3d_key = Some(key);
        c.spatial3d_origin = origin;
    }
    // While a mesh is being built the previous one stays, with its own origin.
    let (key, origin) = (c.spatial3d_key, c.spatial3d_origin);

    let scale = xf.scale.max(1e-12);
    let half_view = [f64::from(xf.rect.width()) * 0.5 / scale, f64::from(xf.rect.height()) * 0.5 / scale];
    let (mid_depth, half_depth) = depth_window(&c.spatial3d_bounds, [right, up, view_dir], target, half_view);

    // The hovered solid's outline goes to the GPU too, so the faces in front hide it. MSPACE
    // recolours the mesh instead.
    let look = Look::preview(&session.settings);
    let hover_color = Tokens::get().hover;
    let hovered_solid = state.filter(|_| !in_mspace).and_then(|st| {
        let handle = c.hover.filter(|h| !st.selection.contains(h))?;
        let entity = st.doc.entity(handle).filter(|e| st.doc.is_visible(e))?;
        match &entity.kind {
            cadcraft_doc::EntityKind::Solid3d(s) if !s.faces.is_empty() => Some((handle, s)),
            _ => None,
        }
    });
    let hover_key = hovered_solid.map(|(handle, solid)| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (handle, content_key, view_q, hover_color.to_array()).hash(&mut h);
        [origin.x.to_bits(), origin.y.to_bits(), origin.z.to_bits()].hash(&mut h);
        let key = h.finish();
        if c.hover3d_key != Some(key) {
            if let Ok(mut slot) = c.hover3d_slot.lock() {
                *slot = Some(build_hover_mesh(solid, origin, view_dir, hover_color));
            }
            c.hover3d_key = Some(key);
        }
        key
    });

    // Subtracted here in f64: in the shader, two large f32 coordinates would lose the difference.
    // Moving along the view direction puts depth 0 in the middle of what is visible and changes
    // nothing else, since the projection is parallel.
    let offset = origin - (target + view_dir * mid_depth);
    // Nothing to show yet while the first mesh is being built.
    if let Some(key) = key {
        painter.add(egui_wgpu::Callback::new_paint_callback(
            xf.rect,
            crate::gpu::Spatial3dCallback {
                key,
                slot: c.spatial3d_slot.clone(),
                right: [right.x as f32, right.y as f32, right.z as f32],
                up: [up.x as f32, up.y as f32, up.z as f32],
                view_dir: [view_dir.x as f32, view_dir.y as f32, view_dir.z as f32],
                scale: xf.scale as f32,
                center: [center.x, center.y],
                offset: [offset.x as f32, offset.y as f32, offset.z as f32],
                depth_range: half_depth as f32,
                stats: c.gpu_stats.clone(),
                frame: painter.ctx().cumulative_pass_nr(),
                hover: hover_key.map(|key| crate::gpu::Hover3d { key, slot: c.hover3d_slot.clone(), width: look.width }),
            },
        ));
    }

    // Spatial entities are absent from the 2D display list, so the usual highlight pass cannot
    // draw their hover. Tessellate only the hovered entity, never the whole drawing. Planar
    // entities keep the existing highlight path and MSPACE keeps its mesh-hover path.
    if !in_mspace && let (Some(handle), Some(st)) = (c.hover, state) {
        let camera = session.preview_camera().unwrap_or_else(|| session.camera());
        let point_overlay = spatial_point_overlay_for_camera(&camera, &st.doc);
        if !st.selection.contains(&handle)
            && let Some(entity) = st.doc.entity(handle)
            && st.doc.is_visible(entity)
            && is_spatial_pass_entity(entity, point_overlay)
        {
            let t = Tokens::get();
            let stroke = Stroke::new(look.width, t.hover);
            let mode = visual_3d_mode(&session.settings.vscurrent);
            let transparency = if session.settings.transparency_display {
                match entity.common.transparency {
                    cadcraft_doc::Transparency::Percent(p) => p.min(90),
                    cadcraft_doc::Transparency::ByLayer => st.doc.layer(&entity.common.layer).map_or(0, |layer| layer.transparency.min(90)),
                    cadcraft_doc::Transparency::ByBlock => 0,
                }
            } else {
                0
            };
            let alpha = (((100 - transparency as u32) * 255) / 100) as u8;
            match &entity.kind {
                cadcraft_doc::EntityKind::Face3d(face) => draw_face3d(painter, xf, face, stroke, mode, t.hover, alpha),
                // Drawn by the GPU callback above, behind the faces that hide it.
                cadcraft_doc::EntityKind::Solid3d(_) => {}
                cadcraft_doc::EntityKind::Point(point) => {
                    let view_height = (xf.rect.height() as f64) / xf.scale.max(1e-12);
                    let pdmode = st.doc.header.i64("PDMODE", 0);
                    let pdsize = st.doc.header.f64("PDSIZE", 0.0);
                    let size = cadcraft_render::point::size(pdsize, view_height);
                    let fig = cadcraft_render::point::figure(pdmode, size, Vec2::ZERO, point.angle, 0.5 / xf.scale.max(1e-12));
                    let sp = xf.to_screen3(point.p);
                    if fig.dot {
                        painter.rect_filled(Rect::from_center_size(sp, vec2(2.0, 2.0)), 0.0, t.hover);
                        painter.circle_stroke(sp, 3.0, Stroke::new(1.0, t.hover));
                    }
                    for line in fig.lines {
                        let points = line.into_iter().map(|p| point.p + Vec3::X * p.x + Vec3::Y * p.y).collect::<Vec<_>>();
                        draw_spatial_polyline(painter, xf, &points, stroke, look.dashed);
                    }
                }
                _ => {
                    for path in screen_entity_polylines(&st.doc, entity, xf) {
                        if path.len() >= 2 {
                            if look.dashed {
                                painter.extend(Shape::dashed_line(&path, stroke, 6.0, 4.0));
                            } else {
                                painter.add(Shape::line(path, stroke));
                            }
                        } else if let Some(&point) = path.first() {
                            painter.rect_filled(Rect::from_center_size(point, vec2(3.0, 3.0)), 0.0, t.hover);
                        }
                    }
                }
            }
        }
    }
}

fn clip_infinite(xf: &Xf, base: Vec2, dir: Vec2, ray: bool) -> Option<[Pos2; 2]> {
    let wb = xf.world_bounds();
    let far = (wb.width() + wb.height()) * 2.0 + base.dist(wb.center());
    let a = if ray { base } else { base - dir * far };
    let b = base + dir * far;
    Some([xf.to_screen(a), xf.to_screen(b)])
}

/// Draw a display list.
pub(crate) fn draw_list(p: &egui::Painter, xf: &Xf, list: &DisplayList, bg: Rgb, lwdisplay: bool) {
    let vis = xf.world_bounds();
    let mut shapes: Vec<Shape> = Vec::with_capacity(list.prims.len());
    let px = 1.0 / xf.scale;
    for prim in &list.prims {
        let col = prim_color32(prim, bg);
        let pts = list.points(prim);
        match prim.kind {
            Kind::Polyline => {
                let bb = Bounds2::from_points(pts.iter().copied());
                if !bb.intersects(&vis) {
                    continue;
                }
                let w = if lwdisplay && prim.lw > 0.0 { (prim.lw * 3.78).clamp(1.0, 12.0) } else { 1.0 };
                // Skip sub-pixel objects except as a dot.
                if bb.width() < px && bb.height() < px {
                    shapes.push(Shape::rect_filled(Rect::from_center_size(xf.to_screen(bb.center()), vec2(1.0, 1.0)), 0.0, col));
                    continue;
                }
                let screen: Vec<Pos2> = pts.iter().map(|q| xf.to_screen(*q)).collect();
                if screen.len() == 2 {
                    if let [a, b] = screen.as_slice() {
                        shapes.push(Shape::line_segment([*a, *b], Stroke::new(w, col)));
                    }
                } else {
                    shapes.push(Shape::line(screen, Stroke::new(w, col)));
                }
            }
            Kind::Tris | Kind::Mask => {
                // A wipeout's mask hides what was drawn before it with the background colour.
                let col = if prim.kind == Kind::Mask { color32(bg) } else { col };
                let mut mesh = egui::Mesh::default();
                for tri in pts.chunks(3) {
                    if let [a, b, c] = tri {
                        let i = mesh.vertices.len() as u32;
                        for q in [a, b, c] {
                            mesh.colored_vertex(xf.to_screen(*q), col);
                        }
                        mesh.add_triangle(i, i + 1, i + 2);
                    }
                }
                if !mesh.vertices.is_empty() {
                    shapes.push(Shape::mesh(mesh));
                }
            }
            Kind::Point => {
                if let Some(q) = pts.first()
                    && vis.contains(*q)
                {
                    shapes.push(Shape::rect_filled(Rect::from_center_size(xf.to_screen(*q), vec2(1.5, 1.5)), 0.0, col));
                }
            }
            Kind::Infinite { ray } => {
                if let (Some(b), Some(d)) = (pts.first(), pts.get(1))
                    && let Some(seg) = clip_infinite(xf, *b, *d, ray)
                {
                    shapes.push(Shape::line_segment(seg, Stroke::new(1.0, col)));
                }
            }
        }
    }
    p.extend(shapes);
}

/// Draw the selection highlight (as `look` says) through the GPU: its vertex data is
/// rebuilt only when the display list, the selection or the vertex origin changes. Dashing every
/// selected line and tessellating it as egui shapes each frame made large selections sluggish.
/// `prims`: the selection's primitives in `list`, asked for only when the vertex data is rebuilt.
/// `stencil`: [`crate::gpu::Stencil::Inside`] keeps it inside a clipped viewport's outline.
#[allow(clippy::too_many_arguments)]
fn draw_highlight_gpu(
    p: &egui::Painter,
    xf: &Xf,
    list: &DisplayList,
    list_gen: u64,
    prims: impl FnOnce() -> Vec<usize>,
    sel: &[Handle],
    color: Color32,
    look: Look,
    hl: (&mut Option<u64>, &crate::gpu::MeshSlot, &mut Vec2, &mut Vec<usize>),
    stencil: crate::gpu::Stencil,
) {
    let (hl_key, hl_slot, hl_origin, hl_infinite) = hl;
    let origin = crate::gpu::choose_origin(&list.bounds, xf.center, f64::from(xf.rect.height()) / xf.scale.max(1e-300));
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (list_gen, sel, origin.x.to_bits(), origin.y.to_bits(), color.to_array(), look.width.to_bits(), look.dashed).hash(&mut h);
        h.finish()
    };
    if *hl_key != Some(key) {
        let prims = prims();
        let mesh = crate::gpu::build_highlight_mesh(list, &prims, origin, color.to_array(), look.width, look.dashed);
        *hl_infinite = prims.into_iter().filter(|&i| list.prims.get(i).is_some_and(|p| matches!(p.kind, Kind::Infinite { .. }))).collect();
        if let Ok(mut slot) = hl_slot.lock() {
            *slot = Some(mesh);
        }
        *hl_key = Some(key);
        *hl_origin = origin;
    }
    let center = xf.rect.center();
    let (xform, offset) = highlight_gpu_view(xf, *hl_origin);
    p.add(egui_wgpu::Callback::new_paint_callback(
        xf.rect,
        crate::gpu::CanvasCallback {
            key,
            slot: hl_slot.clone(),
            offset,
            scale: xf.scale as f32,
            center: [center.x, center.y],
            layer: crate::gpu::LAYER_HIGHLIGHT,
            xform,
            dash: if look.dashed { 10.0 } else { 0.0 },
            stencil,
        },
    ));
}

fn highlight_gpu_view(xf: &Xf, origin: Vec2) -> ([f32; 6], [f32; 2]) {
    gpu_mesh_xform(origin, xf.center, xf.camera.as_ref())
}

/// Draw a MOVE/COPY/ROTATE/SCALE preview the way the drawing itself is drawn: the dragged
/// objects are tessellated and uploaded once (again only when the drawing, the selection or the
/// zoom band changes), and each frame only the transform in the view uniform moves. Rebuilding
/// the transformed copies as egui shapes every frame was slow with heavy selections and could
/// overflow the GPU buffer limit.
/// `clipboard` is the session's clipboard and its serial (dragged when `drag.clipboard`, by PASTE).
/// `transparency`: TRANSPARENCYDISPLAY (dragged objects keep their transparency).
#[allow(clippy::too_many_arguments)]
fn draw_drag_gpu(
    c: &mut CanvasState,
    p: &egui::Painter,
    xf: &Xf,
    doc: &cadcraft_doc::Drawing,
    drag: &cadcraft_engine::Drag,
    clipboard: (&[cadcraft_doc::Entity], u64),
    bg: Rgb,
    transparency: bool,
) {
    // Tessellate for a power-of-two zoom band so zooming mid-drag rebuilds only every 2x.
    let band = xf.scale.max(1e-300).log2().round() as i32;
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (c.key, band, bg.0, bg.1, bg.2, &drag.handles, transparency).hash(&mut h);
        if drag.clipboard {
            clipboard.1.hash(&mut h);
        }
        h.finish()
    };
    if c.drag_key != Some(key) {
        let band_scale = 2f64.powi(band);
        let opts = cadcraft_render::Options { transparency, ..preview_options(band_scale) };
        let list = if drag.clipboard {
            cadcraft_render::build_entities(doc, clipboard.0.iter(), &opts)
        } else {
            cadcraft_render::build_entities(doc, drag.handles.iter().filter_map(|h| doc.entity(*h)).map(|e| e.as_ref()), &opts)
        };
        let origin = if list.bounds.is_empty() { Vec2::ZERO } else { list.bounds.center() };
        let mesh = crate::gpu::build_mesh(&list, origin, bg, false);
        if let Ok(mut slot) = c.drag_slot.lock() {
            *slot = Some(mesh);
        }
        c.drag_key = Some(key);
        c.drag_origin = origin;
    }
    // Positions are relative to the origin o: M(o + p) = L·p + (M(o) − o).
    let m = drag.matrix;
    let o = c.drag_origin;
    let t = m.apply(o) - o;
    let center = xf.rect.center();
    p.add(egui_wgpu::Callback::new_paint_callback(
        xf.rect,
        crate::gpu::CanvasCallback {
            key,
            slot: c.drag_slot.clone(),
            offset: [(o.x - xf.center.x) as f32, (o.y - xf.center.y) as f32],
            scale: xf.scale as f32,
            center: [center.x, center.y],
            layer: crate::gpu::LAYER_DRAG,
            xform: [m.a as f32, m.b as f32, m.c as f32, m.d as f32, t.x as f32, t.y as f32],
            dash: 0.0,
            stencil: crate::gpu::Stencil::Off,
        },
    ));
}

/// Identifies the GPU vertex data of list `key` / `list_gen` converted at `origin` against `bg`.
fn list_mesh_key(key: &ListKey, list_gen: u64, origin: Vec2, bg: Rgb, lwdisplay: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (key, list_gen, origin.x.to_bits(), origin.y.to_bits(), bg.0, bg.1, bg.2, lwdisplay).hash(&mut h);
    h.finish()
}

/// Draw the display list through the GPU paint callback (uploading it when it changed), plus
/// the infinite lines, which are clipped to the view on the CPU every frame.
/// The GPU mesh transform `([a, b, c, d, tx, ty], offset)` for `draw_list_gpu`.
///
/// In 3D views, projects vertices relative to `mesh_origin` onto camera plane (u, v) centered at
/// `cam.target`, including the vertical offset term `-up.z * cam.target.z` so that 2D geometry
/// shifts synchronously with the 3D grid and spatial lines during vertical pan.
pub(crate) fn gpu_mesh_xform(mesh_origin: Vec2, center: Vec2, cam: Option<&cadcraft_geom::OrbitCamera>) -> ([f32; 6], [f32; 2]) {
    if let Some(cam) = cam {
        if !cam.is_plan() {
            let m = cam.orient_matrix();
            let to = Vec2::new(mesh_origin.x - cam.target.x, mesh_origin.y - cam.target.y);
            let a = m.a as f32;
            let b = m.b as f32;
            let c_mat = m.c as f32;
            let d = m.d as f32;
            let e = a * to.x as f32 + c_mat * to.y as f32;
            let u = cam.up_dir();
            let f = b * to.x as f32 + d * to.y as f32 - (u.z * cam.target.z) as f32;
            ([a, b, c_mat, d, e, f], [0.0f32, 0.0f32])
        } else {
            (crate::gpu::IDENTITY_XFORM, [(mesh_origin.x - center.x) as f32, (mesh_origin.y - center.y) as f32])
        }
    } else {
        (crate::gpu::IDENTITY_XFORM, [(mesh_origin.x - center.x) as f32, (mesh_origin.y - center.y) as f32])
    }
}

fn draw_list_gpu(c: &mut CanvasState, p: &egui::Painter, xf: &Xf, bg: Rgb, lwdisplay: bool) {
    let Some(list) = &c.list else { return };
    let origin = crate::gpu::choose_origin(&list.bounds, xf.center, f64::from(xf.rect.height()) / xf.scale.max(1e-300));
    let key = list_mesh_key(&c.key, c.list_gen, origin, bg, lwdisplay);
    if c.mesh_key != Some(key) {
        let t0 = crate::now_ms();
        let mesh = crate::gpu::build_mesh(list, origin, bg, lwdisplay);
        if let Ok(mut slot) = c.mesh_slot.lock() {
            *slot = Some(mesh);
        }
        c.infinite = list.prims.iter().enumerate().filter(|(_, pr)| matches!(pr.kind, Kind::Infinite { .. })).map(|(i, _)| i).collect();
        c.mesh_key = Some(key);
        c.mesh_origin = origin;
        c.mesh_ms = crate::now_ms() - t0;
    }
    let center = xf.rect.center();
    let (xform, offset) = gpu_mesh_xform(c.mesh_origin, xf.center, xf.camera.as_ref());
    p.add(egui_wgpu::Callback::new_paint_callback(
        xf.rect,
        crate::gpu::CanvasCallback {
            key,
            slot: c.mesh_slot.clone(),
            offset,
            scale: xf.scale as f32,
            center: [center.x, center.y],
            layer: crate::gpu::LAYER_DRAWING,
            xform,
            dash: 0.0,
            stencil: crate::gpu::Stencil::Off,
        },
    ));
    let mut shapes = Vec::new();
    for prim in c.infinite.iter().filter_map(|i| list.prims.get(*i)) {
        let pts = list.points(prim);
        if let (Kind::Infinite { ray }, Some(b), Some(d)) = (prim.kind, pts.first(), pts.get(1))
            && let Some(seg) = clip_infinite(xf, *b, *d, ray)
        {
            shapes.push(Shape::line_segment(seg, Stroke::new(1.0, prim_color32(prim, bg))));
        }
    }
    p.extend(shapes);
}

/// How a highlight is drawn: lines `width` points wide, and either solid with fills filled or
/// dashed with fills outlined.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    pub width: f32,
    pub dashed: bool,
}

impl Look {
    /// Selected objects (HIGHLIGHT, SELECTIONEFFECT); `None`: not highlighted.
    pub(crate) fn selection(s: &cadcraft_engine::Settings) -> Option<Look> {
        s.highlight.then_some(Look { width: 1.5, dashed: s.selectioneffect == 0 })
    }
    /// The object under the cursor (PREVIEWEFFECT: 0 dashed, 1 thicker, 2 both).
    pub(crate) fn preview(s: &cadcraft_engine::Settings) -> Look {
        Look { width: if s.previeweffect == 0 { 1.0 } else { 2.0 }, dashed: s.previeweffect != 1 }
    }
}

/// Draw selected/hovered entities as highlight overlays: `prims` are indices into `list` (from
/// [`PrimIndex::prims`], [`prims_of`], or all of a [`VpHighlight`] list), redrawn in `color` as `look` says. A wipeout is always
/// outlined, since filling it would hide the drawing under it.
pub(crate) fn draw_highlight(p: &egui::Painter, xf: &Xf, list: &DisplayList, prims: &[usize], color: Color32, look: Look) {
    let stroke = Stroke::new(look.width, color);
    let line = |pts: Vec<Pos2>, out: &mut Vec<Shape>| {
        if look.dashed {
            out.extend(Shape::dashed_line(&pts, stroke, 6.0, 4.0));
        } else {
            out.push(Shape::line(pts, stroke));
        }
    };
    let mut shapes = Vec::new();
    let mut fill = egui::Mesh::default();
    let fill_color = color.gamma_multiply(crate::gpu::HIGHLIGHT_FILL_ALPHA);
    for prim in prims.iter().filter_map(|&i| list.prims.get(i)) {
        let pts = list.points(prim);
        match prim.kind {
            Kind::Polyline => line(pts.iter().map(|q| xf.to_screen(*q)).collect(), &mut shapes),
            Kind::Infinite { ray } => {
                if let (Some(b), Some(d)) = (pts.first(), pts.get(1))
                    && let Some(seg) = clip_infinite(xf, *b, *d, ray)
                {
                    line(seg.to_vec(), &mut shapes);
                }
            }
            Kind::Point => {
                if let Some(q) = pts.first() {
                    shapes.push(Shape::circle_stroke(xf.to_screen(*q), 3.0, Stroke::new(1.0, color)));
                }
            }
            Kind::Tris if !look.dashed => {
                for q in pts.as_chunks::<3>().0.iter().flatten() {
                    let i = fill.vertices.len() as u32;
                    fill.colored_vertex(xf.to_screen(*q), fill_color);
                    fill.indices.push(i);
                }
            }
            Kind::Tris | Kind::Mask => {
                for outline in list.fill_outlines(prim) {
                    line(outline.iter().map(|q| xf.to_screen(*q)).collect(), &mut shapes);
                }
            }
        }
    }
    if !fill.is_empty() {
        shapes.push(Shape::mesh(fill));
    }
    p.extend(shapes);
}

#[cfg(test)]
mod highlight_stability_tests {
    use super::*;

    fn frame(list: &DisplayList, look: Look, pointer: Pos2) -> Vec<egui::epaint::ClippedShape> {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0));
        let input = egui::RawInput { screen_rect: Some(rect), events: vec![egui::Event::PointerMoved(pointer)], ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            draw_highlight(ui.painter(), &Xf { rect, center: Vec2::ZERO, scale: 11.0, camera: None }, list, &[0], Color32::LIGHT_BLUE, look);
        });
        let shapes = std::mem::take(&mut output.shapes);
        output.textures_delta.clear();
        shapes
    }

    // Compare visible dash segments, not their submission order or endpoint direction.
    fn dash_positions(shapes: &[egui::epaint::ClippedShape]) -> Vec<((u32, u32), (u32, u32))> {
        let mut segments: Vec<_> = shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::LineSegment { points: [a, b], stroke } if stroke.color == Color32::LIGHT_BLUE => {
                    let (a, b) = ((a.x.to_bits(), a.y.to_bits()), (b.x.to_bits(), b.y.to_bits()));
                    Some(if a < b { (a, b) } else { (b, a) })
                }
                _ => None,
            })
            .collect();
        segments.sort_unstable();
        segments
    }

    fn uniform_screen(xf: &Xf, origin: Vec2, point: Vec2, view: ([f32; 6], [f32; 2])) -> Pos2 {
        let (xform, offset) = view;
        let local = point - origin;
        let qx = xform[0] * local.x as f32 + xform[2] * local.y as f32 + xform[4] + offset[0];
        let qy = xform[1] * local.x as f32 + xform[3] * local.y as f32 + xform[5] + offset[1];
        let center = xf.rect.center();
        pos2(center.x + qx * xf.scale as f32, center.y - qy * xf.scale as f32)
    }

    fn camera_screen(xf: &Xf, point: Vec3) -> Pos2 {
        let projected = xf.camera.as_ref().map_or(point.xy() - xf.center, |cam| cam.project_point(point));
        let center = xf.rect.center();
        pos2(center.x + (projected.x * xf.scale) as f32, center.y - (projected.y * xf.scale) as f32)
    }

    #[test]
    fn moving_the_pointer_does_not_move_cpu_fill_highlight_dashes() {
        let p = |x, y| Vec2::new(x, y);
        let mut list = DisplayList { tris: vec![p(0.0, 0.0), p(7.0, 0.0), p(7.0, 3.0), p(0.0, 0.0), p(7.0, 3.0), p(0.0, 3.0)], ..Default::default() };
        list.prims.push(cadcraft_render::DPrim {
            handle: Handle(256),
            color: Rgb(255, 255, 255),
            aci7: true,
            lw: 0.0,
            transparency: 0,
            kind: Kind::Tris,
            start: 0,
            len: 6,
        });
        // Filled glyphs, hatches, solids and arrowheads share the Tris path; wipeouts use Mask.
        for kind in [Kind::Tris, Kind::Mask] {
            list.prims.first_mut().unwrap().kind = kind;
            for width in [1.0, 1.5, 2.0] {
                let look = Look { width, dashed: true };
                let expected = dash_positions(&frame(&list, look, pos2(320.0, 190.0)));
                assert!(!expected.is_empty());
                for i in 0..32 {
                    assert_eq!(
                        dash_positions(&frame(&list, look, pos2(320.0 + i as f32, 190.0))),
                        expected,
                        "pointer movement changes only the cursor, not the dashed contour"
                    );
                }
            }
        }

        if let Some(dir) = std::env::var_os("CADCRAFT_HIGHLIGHT_SHOTS") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            let mut h = egui_kittest::Harness::builder().with_size(vec2(600.0, 400.0)).build_ui(|ui| {
                let xf = Xf { rect: ui.max_rect(), center: Vec2::new(3.5, 1.5), scale: 31.0, camera: None };
                draw_highlight(ui.painter(), &xf, &list, &[0], Color32::LIGHT_BLUE, Look { width: 2.0, dashed: true });
            });
            h.run_steps(3);
            h.event(egui::Event::PointerMoved(pos2(250.0, 190.0)));
            h.run_steps(2);
            // Harness::render adds a synthetic cursor; omit it from the pixel comparison.
            h.remove_cursor();
            h.run_steps(1);
            let first = h.render().unwrap();
            first.save(dir.join("highlight-pointer-a.png")).unwrap();
            h.event(egui::Event::PointerMoved(pos2(320.0, 190.0)));
            h.run_steps(2);
            h.remove_cursor();
            h.run_steps(1);
            let second = h.render().unwrap();
            second.save(dir.join("highlight-pointer-b.png")).unwrap();
            let changed = first.pixels().zip(second.pixels()).filter(|(a, b)| a != b).count();
            assert_eq!(changed, 0, "moving the pointer cannot change any highlight pixels");
        }
    }

    #[test]
    fn gpu_selection_highlight_tracks_multiple_entities_through_camera_changes() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0));
        let origin = Vec2::new(4.0, 3.0);
        let vertices = [Vec2::new(0.0, 0.0), Vec2::new(8.0, 0.0), Vec2::new(8.0, 5.0), Vec2::new(0.0, 5.0), Vec2::new(12.0, 2.0)];
        for preset in ["top", "front", "swiso"] {
            let mut camera = cadcraft_geom::OrbitCamera::default();
            camera.set_preset(preset);
            let before = Xf { rect, center: camera.target.xy(), scale: 24.0, camera: Some(camera) };
            let view = highlight_gpu_view(&before, origin);
            for point in vertices {
                let actual = uniform_screen(&before, origin, point, view);
                let expected = camera_screen(&before, Vec3::new(point.x, point.y, 0.0));
                assert!(actual.distance(expected) < 1e-3, "{preset} selection vertex {point:?}: {actual:?} != {expected:?}");
            }

            camera.azimuth += 0.37;
            camera.elevation += if camera.elevation > 0.3 { -0.19 } else { 0.19 };
            let after = Xf { rect, center: camera.target.xy(), scale: 24.0, camera: Some(camera) };
            let view_after_orbit = highlight_gpu_view(&after, origin);
            for point in vertices {
                let actual = uniform_screen(&after, origin, point, view_after_orbit);
                let expected = camera_screen(&after, Vec3::new(point.x, point.y, 0.0));
                assert!(actual.distance(expected) < 1e-3, "{preset} after orbit, {point:?}: {actual:?} != {expected:?}");
            }
        }
    }

    #[test]
    fn grip_centers_and_hit_areas_follow_real_3d_line_points() {
        let cases = [
            (
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(2.0, 3.0, 4.0), b: Vec3::new(2.0, 3.0, 12.0) }),
                [Vec3::new(2.0, 3.0, 4.0), Vec3::new(2.0, 3.0, 8.0), Vec3::new(2.0, 3.0, 12.0)],
            ),
            (
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(1.0, 2.0, -3.0), b: Vec3::new(7.0, 8.0, 9.0) }),
                [Vec3::new(1.0, 2.0, -3.0), Vec3::new(4.0, 5.0, 3.0), Vec3::new(7.0, 8.0, 9.0)],
            ),
            (
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(0.0, 0.0, 11.0), b: Vec3::new(10.0, 0.0, 11.0) }),
                [Vec3::new(0.0, 0.0, 11.0), Vec3::new(5.0, 0.0, 11.0), Vec3::new(10.0, 0.0, 11.0)],
            ),
            (
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(10.0, 0.0, 11.0), b: Vec3::new(10.0, 5.0, 11.0) }),
                [Vec3::new(10.0, 0.0, 11.0), Vec3::new(10.0, 2.5, 11.0), Vec3::new(10.0, 5.0, 11.0)],
            ),
            (
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(10.0, 5.0, 11.0), b: Vec3::new(0.0, 5.0, 11.0) }),
                [Vec3::new(10.0, 5.0, 11.0), Vec3::new(5.0, 5.0, 11.0), Vec3::new(0.0, 5.0, 11.0)],
            ),
            (
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(0.0, 5.0, 11.0), b: Vec3::new(0.0, 0.0, 11.0) }),
                [Vec3::new(0.0, 5.0, 11.0), Vec3::new(0.0, 2.5, 11.0), Vec3::new(0.0, 0.0, 11.0)],
            ),
            (
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(10.0, 0.0, 0.0) }),
                [Vec3::new(0.0, 0.0, 0.0), Vec3::new(5.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0)],
            ),
            (
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(10.0, 0.0, 0.0), b: Vec3::new(10.0, 5.0, 0.0) }),
                [Vec3::new(10.0, 0.0, 0.0), Vec3::new(10.0, 2.5, 0.0), Vec3::new(10.0, 5.0, 0.0)],
            ),
            (
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(10.0, 5.0, 0.0), b: Vec3::new(0.0, 5.0, 0.0) }),
                [Vec3::new(10.0, 5.0, 0.0), Vec3::new(5.0, 5.0, 0.0), Vec3::new(0.0, 5.0, 0.0)],
            ),
            (
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(0.0, 5.0, 0.0), b: Vec3::new(0.0, 0.0, 0.0) }),
                [Vec3::new(0.0, 5.0, 0.0), Vec3::new(0.0, 2.5, 0.0), Vec3::new(0.0, 0.0, 0.0)],
            ),
            (
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(4.0, 0.0, 8.0) }),
                [Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.0, 0.0, 4.0), Vec3::new(4.0, 0.0, 8.0)],
            ),
            (
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(0.0, 5.0, 8.0) }),
                [Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 2.5, 4.0), Vec3::new(0.0, 5.0, 8.0)],
            ),
        ];
        let rect = Rect::from_min_size(pos2(20.0, 30.0), vec2(800.0, 600.0));
        let mut cameras = Vec::new();
        for preset in ["top", "front", "swiso"] {
            let mut camera = cadcraft_geom::OrbitCamera::default();
            camera.set_preset(preset);
            cameras.push(camera);
        }
        let mut orbited = cameras[2];
        orbited.azimuth += 0.41;
        orbited.elevation -= 0.23;
        cameras.push(orbited);

        for camera in cameras {
            let xf = Xf { rect, center: camera.target.xy(), scale: 30.0, camera: Some(camera) };
            for (kind, expected_points) in &cases {
                let centers = screen_grips(kind, Vec3::Z, &xf);
                assert_eq!(centers.len(), expected_points.len());
                for (i, point) in expected_points.iter().enumerate() {
                    let expected = camera_screen(&xf, *point);
                    let actual = centers[i];
                    assert!(actual.distance(expected) < 1e-3, "grip {i} at {point:?}: {actual:?} != {expected:?}");
                    let clickable = grip_rect(kind, centers.len(), i, actual, 6.0).expand(3.0);
                    assert!(clickable.contains(expected), "visible grip center {expected:?} is outside hit area {clickable:?}");
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod grip_projection_tests {
    use super::*;

    #[test]
    fn visible_3d_grip_is_clickable_and_selection_clears_the_overlays() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let handle = app
            .session
            .doc_mut()
            .unwrap()
            .add(
                &cadcraft_doc::Space::Model,
                cadcraft_doc::Common::default(),
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(1.0, 2.0, 4.0), b: Vec3::new(8.0, 5.0, 10.0) }),
            )
            .unwrap();
        app.session.set_selection(vec![handle]);

        let mut camera = cadcraft_geom::OrbitCamera::default();
        camera.set_preset("swiso");
        let xf = Xf { rect: Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0)), center: camera.target.xy(), scale: 30.0, camera: Some(camera) };
        let projected = camera.project_point(Vec3::new(1.0, 2.0, 4.0));
        let visible_center = pos2(xf.rect.center().x + (projected.x * xf.scale) as f32, xf.rect.center().y - (projected.y * xf.scale) as f32);
        assert_eq!(grip_at(&app, &xf, Some(visible_center)), Some((handle, 0)));
        click_grip(&mut app, (handle, 0), false);
        assert_eq!(app.session.running.as_ref().map(|r| r.id.as_str()), Some("grip.stretch"));
        let preview = app.session.preview(Vec2::new(3.0, 2.0));
        let moved = preview.iter().find_map(|entity| match &entity.kind {
            cadcraft_doc::EntityKind::Line(line) if line.a.z == 4.0 => Some(line),
            _ => None,
        });
        assert_eq!(moved.map(|line| (line.a, line.b)), Some((Vec3::new(3.0, 2.0, 4.0), Vec3::new(8.0, 5.0, 10.0))));
        app.session.cancel();

        let doc = app.session.doc().unwrap();
        let entity = doc.entity(handle).unwrap();
        let list = cadcraft_render::build_entities(doc, std::iter::once(entity.as_ref()), &cadcraft_render::Options::default());
        let mut index = PrimIndex::default();
        assert!(!index.prims(1, &list, &[handle]).is_empty());

        app.session.set_selection(Vec::new());
        assert_eq!(grip_at(&app, &xf, Some(visible_center)), None);
        assert!(index.prims(1, &list, &[]).is_empty());
    }

    #[test]
    fn spatial_line_hit_testing_uses_the_visible_projected_position() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let handle = app
            .session
            .doc_mut()
            .unwrap()
            .add(
                &cadcraft_doc::Space::Model,
                cadcraft_doc::Common::default(),
                cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(1.0, 2.0, 4.0), b: Vec3::new(8.0, 5.0, 10.0) }),
            )
            .unwrap();
        let doc = app.session.doc().unwrap();
        let midpoint = Vec3::new(4.5, 3.5, 7.0);
        let mut cameras = Vec::new();
        for preset in ["top", "front", "swiso"] {
            let mut camera = cadcraft_geom::OrbitCamera::default();
            camera.set_preset(preset);
            cameras.push(camera);
        }
        let mut orbited = cameras[2];
        orbited.azimuth += 0.41;
        orbited.elevation -= 0.23;
        cameras.push(orbited);

        for camera in cameras {
            let xf = Xf { rect: Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0)), center: camera.target.xy(), scale: 30.0, camera: Some(camera) };
            let visible = xf.to_screen3(midpoint);
            assert_eq!(spatial_line_at_screen(doc, &cadcraft_doc::Space::Model, &xf, visible, 4.0), Some(handle));
            assert_eq!(spatial_line_at_screen(doc, &cadcraft_doc::Space::Model, &xf, visible + vec2(0.0, 20.0), 4.0), None);
        }

        app.session.pick_cycled(handle, false).unwrap();
        assert_eq!(app.session.selection(), vec![handle]);
    }

    #[test]
    fn projected_pick_broad_phase_keeps_planar_and_spatial_hits() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let add_line = |app: &mut CadApp, a, b| {
            app.session
                .doc_mut()
                .unwrap()
                .add(&cadcraft_doc::Space::Model, cadcraft_doc::Common::default(), cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a, b }))
                .unwrap()
        };
        let planar = add_line(&mut app, Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0));
        let spatial = add_line(&mut app, Vec3::new(20.0, 20.0, 5.0), Vec3::new(30.0, 20.0, 10.0));
        let doc = app.session.doc().unwrap();
        let planar_entity = doc.entity(planar).unwrap();
        let spatial_entity = doc.entity(spatial).unwrap();
        assert!(!super::is_spatial_pass_entity(planar_entity.as_ref(), false));
        assert!(super::is_spatial_pass_entity(spatial_entity.as_ref(), false));

        for preset in ["top", "front", "swiso"] {
            let mut camera = cadcraft_geom::OrbitCamera::default();
            camera.set_preset(preset);
            let xf = Xf { rect: Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0)), center: camera.target.xy(), scale: 10.0, camera: Some(camera) };
            for (handle, entity, a, b) in [
                (planar, planar_entity.as_ref(), Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0)),
                (spatial, spatial_entity.as_ref(), Vec3::new(20.0, 20.0, 5.0), Vec3::new(30.0, 20.0, 10.0)),
            ] {
                let mid = xf.to_screen3((a + b) * 0.5);
                assert!(super::screen_entity_near(doc, entity, &xf, mid, 4.0), "{preset}: broad phase rejected a hit");
                assert!(
                    !super::screen_entity_near(doc, entity, &xf, mid + vec2(1000.0, 1000.0), 4.0),
                    "{preset}: broad phase accepted a distant point"
                );
                assert_eq!(super::screen_projected_pick_at(&app, &xf, mid), Some(handle), "{preset}: exact pick changed");
            }
        }
    }

    #[test]
    fn spatial_line_highlights_follow_geometry_and_clear_when_deselected() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let add_line = |app: &mut CadApp, a, b| {
            app.session
                .doc_mut()
                .unwrap()
                .add(&cadcraft_doc::Space::Model, cadcraft_doc::Common::default(), cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a, b }))
                .unwrap()
        };
        let selected = add_line(&mut app, Vec3::new(1.0, 2.0, 4.0), Vec3::new(8.0, 5.0, 10.0));
        let hovered = add_line(&mut app, Vec3::new(1.0, 2.0, 8.0), Vec3::new(8.0, 5.0, 14.0));
        app.session.set_selection(vec![selected]);
        app.canvas.hover = Some(hovered);
        app.session.settings.selectioneffect = 1;
        app.session.settings.previeweffect = 1;
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0));
        let ctx = egui::Context::default();

        let draw = |app: &CadApp, xf: &Xf| {
            let input = egui::RawInput { screen_rect: Some(xf.rect), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| draw_spatial_lines(app, ui.painter(), xf));
            output.textures_delta.clear();
            output
        };
        let has_segment = |shapes: &[egui::epaint::ClippedShape], a: Pos2, b: Pos2| {
            shapes.iter().any(|shape| matches!(&shape.shape, Shape::LineSegment { points, .. } if *points == [a, b] || *points == [b, a]))
        };
        let camera_frame = |camera: cadcraft_geom::OrbitCamera| Xf { rect, center: camera.target.xy(), scale: 30.0, camera: Some(camera) };
        let mut camera = cadcraft_geom::OrbitCamera::default();
        camera.set_preset("swiso");
        let before = camera_frame(camera);
        let output = draw(&app, &before);
        assert!(has_segment(&output.shapes, before.to_screen3(Vec3::new(1.0, 2.0, 4.0)), before.to_screen3(Vec3::new(8.0, 5.0, 10.0))));
        assert!(has_segment(&output.shapes, before.to_screen3(Vec3::new(1.0, 2.0, 8.0)), before.to_screen3(Vec3::new(8.0, 5.0, 14.0))));

        camera.azimuth += 0.41;
        camera.elevation -= 0.23;
        let after = camera_frame(camera);
        let output = draw(&app, &after);
        assert!(has_segment(&output.shapes, after.to_screen3(Vec3::new(1.0, 2.0, 4.0)), after.to_screen3(Vec3::new(8.0, 5.0, 10.0))));
        assert!(has_segment(&output.shapes, after.to_screen3(Vec3::new(1.0, 2.0, 8.0)), after.to_screen3(Vec3::new(8.0, 5.0, 14.0))));

        app.session.set_selection(Vec::new());
        app.canvas.hover = None;
        let output = draw(&app, &after);
        assert!(output.shapes.iter().any(|shape| {
            matches!(&shape.shape, Shape::LineSegment { points, stroke } if *points == [after.to_screen3(Vec3::new(1.0, 2.0, 4.0)), after.to_screen3(Vec3::new(8.0, 5.0, 10.0))] && stroke.width == 1.0)
        }));
    }

    #[test]
    fn spatial_spline_uses_its_real_3d_curve_for_pick_draw_and_grips_without_double_render() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        // Same XY shape as the planar one, but with z varying: a spatial spline.
        let spatial = cadcraft_geom::Spline::from_control(
            vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 10.0, 20.0), Vec3::new(20.0, 10.0, 20.0), Vec3::new(30.0, 0.0, 0.0)],
            3,
        );
        let planar = cadcraft_geom::Spline::from_control(
            vec![
                cadcraft_geom::Vec2::new(40.0, 0.0),
                cadcraft_geom::Vec2::new(50.0, 10.0),
                cadcraft_geom::Vec2::new(60.0, 10.0),
                cadcraft_geom::Vec2::new(70.0, 0.0),
            ],
            3,
        );
        let h_spatial = app
            .session
            .doc_mut()
            .unwrap()
            .add(&cadcraft_doc::Space::Model, cadcraft_doc::Common::default(), cadcraft_doc::EntityKind::Spline(spatial.clone()))
            .unwrap();
        let h_planar = app
            .session
            .doc_mut()
            .unwrap()
            .add(&cadcraft_doc::Space::Model, cadcraft_doc::Common::default(), cadcraft_doc::EntityKind::Spline(planar.clone()))
            .unwrap();

        let mut camera = cadcraft_geom::OrbitCamera::default();
        camera.set_preset("swiso");
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0));
        let xf = Xf { rect, center: camera.target.xy(), scale: 30.0, camera: Some(camera) };
        let doc = app.session.doc().unwrap();
        let ent = doc.entity(h_spatial).unwrap();

        // 1. Picking: the screen polylines come from the real 3D tessellation, not the XY projection.
        let paths = super::screen_entity_polylines(doc, ent, &xf);
        assert_eq!(paths.len(), 1);
        let expected: Vec<Pos2> = spatial.tessellate3(0.5 / xf.scale).into_iter().map(|p| xf.to_screen3(p)).collect();
        assert_eq!(paths[0].len(), expected.len());
        for (a, b) in paths[0].iter().zip(expected.iter()) {
            assert!(a.distance(*b) < 1e-3, "pick path must follow the 3D curve: {a:?} vs {b:?}");
        }
        let mid3 = xf.to_screen3(spatial.eval3(0.5));
        let mid_flat = xf.to_screen3(Vec3::new(spatial.eval(0.5).x, spatial.eval(0.5).y, 0.0));
        assert!(paths[0].iter().any(|p| p.distance(mid3) < 2.0), "pick path must pass through the curve's true 3D midpoint");
        assert!(mid3.distance(mid_flat) > 5.0, "the 3D midpoint must not collapse onto the z = 0 projection in a 3D view");

        // 2. No double render: the 2D display list omits the spatial spline and keeps the planar one.
        let opts = cadcraft_render::Options { skip_spatial: true, ..Default::default() };
        let spatial_list = cadcraft_render::build_entities(doc, std::iter::once(ent.as_ref()), &opts);
        assert!(spatial_list.prims.is_empty(), "spatial spline must be omitted from the 2D display list");
        let pent = doc.entity(h_planar).unwrap();
        let planar_list = cadcraft_render::build_entities(doc, std::iter::once(pent.as_ref()), &opts);
        assert!(!planar_list.prims.is_empty(), "planar spline stays in the 2D display list");

        // 3. The spatial pass paints the spatial spline along its 3D projection.
        let ctx = egui::Context::default();
        let draw = |app: &CadApp| {
            let input = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| draw_spatial_lines(app, ui.painter(), &xf));
            out.textures_delta.clear();
            out
        };
        let out = draw(&app);
        assert!(
            out.shapes.iter().any(|s| matches!(&s.shape, Shape::Path(l) if l.points.iter().any(|p| p.distance(mid3) < 2.0))),
            "the spatial pass must paint the spline through its true 3D midpoint: {:?}",
            out.shapes
        );

        // A planar spline alone is not painted by the spatial pass (it lives in the 2D list only).
        let mut app2 = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        app2.session
            .doc_mut()
            .unwrap()
            .add(&cadcraft_doc::Space::Model, cadcraft_doc::Common::default(), cadcraft_doc::EntityKind::Spline(planar.clone()))
            .unwrap();
        let input = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
        let mut out2 = ctx.run_ui(input, |ui| draw_spatial_lines(&app2, ui.painter(), &xf));
        out2.textures_delta.clear();
        assert!(out2.shapes.is_empty(), "planar spline must not be drawn by the spatial pass");

        // 4. Grips sit on the control points' real elevations, and stay clickable there.
        let grips = screen_grips(&cadcraft_doc::EntityKind::Spline(spatial.clone()), Vec3::Z, &xf);
        assert_eq!(grips.len(), spatial.control.len());
        for (g, c) in grips.iter().zip(spatial.control.iter()) {
            assert!(g.distance(xf.to_screen3(*c)) < 1e-3, "grip must sit on the control point's 3D position");
        }
        app.session.set_selection(vec![h_spatial]);
        let clickable = grip_rect(&cadcraft_doc::EntityKind::Spline(spatial.clone()), grips.len(), 1, grips[1], 6.0).expand(3.0);
        assert!(clickable.contains(grips[1]));
        assert_eq!(grip_at(&app, &xf, Some(grips[1])), Some((h_spatial, 1)));

        // 5. GPU path: the app runs the GPU renderer, where `draw_spatial_lines` is not called;
        //    `build_3d_mesh` must mesh the spatial spline with its real Z and leave the planar
        //    one to the 2D display list.
        let mut camera2 = cadcraft_geom::OrbitCamera::default();
        camera2.set_preset("swiso");
        let origin = camera2.target;
        let mesh = super::build_3d_mesh(&app.session, origin, camera2.view_dir(), super::Visual3dMode::Wireframe, None);
        assert!(!mesh.lines.is_empty(), "the GPU spatial mesh must contain the spatial spline");
        let zs: Vec<f32> = mesh.lines.as_chunks::<16>().0.iter().map(|c| f32::from_le_bytes([c[8], c[9], c[10], c[11]]) + origin.z as f32).collect();
        let z_max = zs.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        // Control z = 0, 20, 20, 0: the cubic curve peaks at z = 15 (t = 0.5). The mesh must
        // carry that real elevation, not the flattened z = 0 of the old 2D path.
        assert!((z_max - 15.0).abs() < 0.5, "the meshed spline must reach its real elevation z ≈ 15, got max z {z_max}");
        let mesh2 = super::build_3d_mesh(&app2.session, origin, camera2.view_dir(), super::Visual3dMode::Wireframe, None);
        assert!(mesh2.lines.is_empty(), "the planar spline must not be meshed by the GPU spatial path");
    }
}

/// The fill of a selection window or crossing area (SELECTIONAREA, WINDOWAREACOLOR,
/// CROSSINGAREACOLOR, SELECTIONAREAOPACITY); `None` when areas aren't filled.
fn selection_area_fill(s: &cadcraft_engine::Settings, crossing: bool) -> Option<Color32> {
    let aci = if crossing { s.crossingareacolor } else { s.windowareacolor };
    let c = cadcraft_color::aci_rgb(aci);
    s.selectionarea.then(|| Color32::from_rgb(c.0, c.1, c.2).gamma_multiply(f32::from(s.selectionareaopacity.min(100)) / 100.0))
}

fn draw_snap_marker(p: &egui::Painter, at: Pos2, hit: &SnapHit) {
    let t = Tokens::get();
    let s = crate::theme::snap_marker_half();
    let st = Stroke::new(2.0, t.snap);
    use snap::mode;
    match hit.mode {
        mode::END => {
            p.rect_stroke(Rect::from_center_size(at, vec2(2.0 * s, 2.0 * s)), 0.0, st, egui::StrokeKind::Middle);
        }
        mode::MID => {
            p.add(Shape::closed_line(vec![at + vec2(0.0, -s), at + vec2(s, s * 0.8), at + vec2(-s, s * 0.8)], st));
        }
        mode::CEN | mode::GCEN => {
            p.circle_stroke(at, s, st);
        }
        mode::QUA => {
            p.add(Shape::closed_line(vec![at + vec2(0.0, -s), at + vec2(s, 0.0), at + vec2(0.0, s), at + vec2(-s, 0.0)], st));
        }
        mode::INT | mode::APP => {
            p.line_segment([at + vec2(-s, -s), at + vec2(s, s)], st);
            p.line_segment([at + vec2(s, -s), at + vec2(-s, s)], st);
            if hit.mode == mode::APP {
                p.rect_stroke(Rect::from_center_size(at, vec2(2.0 * s, 2.0 * s)), 0.0, st, egui::StrokeKind::Middle);
            }
        }
        mode::PER => {
            p.line(vec![at + vec2(-s, -s), at + vec2(-s, s), at + vec2(s, s)], st);
            p.line(vec![at + vec2(-s, 0.0), at + vec2(0.0, 0.0), at + vec2(0.0, s)], st);
        }
        mode::TAN => {
            p.circle_stroke(at, s * 0.8, st);
            p.line_segment([at + vec2(-s, -s), at + vec2(s, -s)], st);
        }
        mode::NOD => {
            p.circle_stroke(at, s, st);
            p.line_segment([at + vec2(-s, -s), at + vec2(s, s)], st);
            p.line_segment([at + vec2(s, -s), at + vec2(-s, s)], st);
        }
        mode::INS => {
            p.line(
                vec![
                    at + vec2(-s, -s),
                    at + vec2(0.0, -s),
                    at + vec2(0.0, 0.0),
                    at + vec2(s, 0.0),
                    at + vec2(s, s),
                    at + vec2(-s, s),
                    at + vec2(-s, -s),
                ],
                st,
            );
        }
        _ => {
            p.line(vec![at + vec2(-s, -s), at + vec2(s, -s), at + vec2(-s, s), at + vec2(s, s), at + vec2(-s, -s)], st);
        }
    }
    p.text(at + vec2(12.0, 12.0), egui::Align2::LEFT_TOP, crate::i18n::t(hit.name), crate::theme::small(), Color32::BLACK);
    let galley = p.layout_no_wrap(crate::i18n::t(hit.name).to_string(), crate::theme::small(), Color32::BLACK);
    let r = Rect::from_min_size(at + vec2(10.0, 10.0), galley.size() + vec2(6.0, 2.0));
    p.rect_filled(r, 2.0, Color32::from_rgb(0xff, 0xff, 0xe1));
    p.galley(r.min + vec2(3.0, 1.0), galley, Color32::BLACK);
}

/// The 2D points of one tracking path around the tracked point `at`, in the tracker's frame.
/// Shared by [`draw_tracking`] and [`tracking_guide_polylines`] so the paint code and the
/// guide tests always look at exactly the same geometry.
fn track_path_world_points(shape: &snap::tracking::PathShape, at: Vec2, far: f64) -> Vec<Vec2> {
    use snap::tracking::PathShape;
    match *shape {
        PathShape::Ray { origin, dir } => {
            let back = (at - origin).dot(dir).clamp(0.0, far);
            vec![at - dir * back, at + dir * far]
        }
        PathShape::Line { dir, .. } => vec![at - dir * far, at + dir * far],
        PathShape::Circle { center, radius, .. } => {
            let (a0, span) = (center.angle_to(at), (far / radius).min(std::f64::consts::PI));
            (0..=96).map(|i| Vec2::polar(center, radius, a0 - span + span * f64::from(i) / 48.0)).collect()
        }
        PathShape::Ellipse { center, major, ratio, .. } => {
            let e = cadcraft_geom::Ellipse::full(center, major, ratio);
            let (t0, span) = (e.param_of(at), (far / (major.len() * ratio.min(1.0))).min(std::f64::consts::PI));
            (0..=96).map(|i| e.at_param(t0 - span + span * f64::from(i) / 48.0)).collect()
        }
    }
}

/// The real 3D point a tracking path is painted through (BUG-005): the operation's 3D base
/// point for polar paths, the acquired 3D reference for alignment paths, or the frame
/// projection of the path origin when no 3D anchor exists. Never the Z=0 floor by default.
fn track_path_anchor3(app: &CadApp, path: &snap::tracking::Path, frame: TrackFrame) -> Vec3 {
    // Polar and Parallel paths run through the operation's base point.
    if matches!(path.kind, snap::tracking::PathKind::Polar | snap::tracking::PathKind::Parallel)
        && let Some(base3) = app.session.current_prompt().and_then(|p| p.base3)
    {
        return base3;
    }
    app.session
        .tracking
        .acquired
        .iter()
        .find(|a| a.at().near(path.from, 1e-6))
        .and_then(|a| match a {
            snap::tracking::Acquired::Point { at3: Some(p3), .. } => Some(*p3),
            _ => None,
        })
        .unwrap_or_else(|| frame.point3(app, path.from))
}

/// The screen polylines the tracking guides are painted as (what [`draw_tracking`] draws).
/// Each path is lifted from the tracker's 2D frame onto its real 3D anchor along the spatial
/// direction of the tracked axis (BUG-005). Exposed for the regression tests.
#[doc(hidden)]
pub fn tracking_guide_polylines(app: &CadApp, xf: &Xf, far: f64) -> Vec<Vec<Pos2>> {
    let Some(tr) = app.canvas.track.as_ref() else { return Vec::new() };
    let frame = app.canvas.track_frame;
    tr.paths
        .iter()
        .map(|path| {
            let anchor3 = track_path_anchor3(app, path, frame);
            track_path_world_points(&path.shape, tr.point, far)
                .into_iter()
                .map(|p2| xf.to_screen3(anchor3 + frame.dir3(app, p2 - path.from)))
                .collect()
        })
        .collect()
}

/// Acquired tracking points (small `+`, `//` for a Parallel line), the dotted paths the cursor
/// is on and the tooltip naming them ("Endpoint: 5.0000 < 90°").
fn draw_tracking(p: &egui::Painter, app: &CadApp, xf: &Xf, far: f64) {
    use snap::tracking::Acquired;
    let t = Tokens::get();
    let st = Stroke::new(1.0, t.snap);
    for a in &app.session.tracking.acquired {
        let c = if let Some(p3) = a.at3() { xf.to_screen3(p3) } else { xf.to_screen(a.at()) };
        if let Acquired::Parallel { .. } = a {
            p.line_segment([c + vec2(-5.0, 3.0), c + vec2(-1.0, -5.0)], st);
            p.line_segment([c + vec2(1.0, 3.0), c + vec2(5.0, -5.0)], st);
        } else {
            p.line_segment([c + vec2(-4.0, 0.0), c + vec2(4.0, 0.0)], st);
            p.line_segment([c + vec2(0.0, -4.0), c + vec2(0.0, 4.0)], st);
        }
    }
    let Some(tr) = app.canvas.track.as_ref() else { return };
    let frame = app.canvas.track_frame;
    let mut tips = Vec::new();
    for path in &tr.paths {
        // Around the cursor only (a path's origin may be far off screen), lifted from the
        // tracker's 2D frame onto the path's real 3D anchor (BUG-005).
        let anchor3 = track_path_anchor3(app, path, frame);
        let pts: Vec<Pos2> = track_path_world_points(&path.shape, tr.point, far)
            .into_iter()
            .map(|p2| xf.to_screen3(anchor3 + frame.dir3(app, p2 - path.from)))
            .collect();
        p.extend(Shape::dotted_line(&pts, t.snap, 6.0, 1.0));
        let (distance, angle) = (
            cadcraft_engine::units::format_distance(path.from.dist(tr.point), 2, 4),
            (path.from.angle_to(tr.point).to_degrees().round() as i64).rem_euclid(360),
        );
        tips.push(if path.name == "Polar" {
            crate::tf!("Polar: {distance} < {angle}°", distance = distance, angle = angle)
        } else {
            crate::tf!("{name}: {distance} < {angle}°", name = crate::i18n::t(path.name), distance = distance, angle = angle)
        });
    }
    if let Some(o) = tr.object {
        tips.push(crate::i18n::t(o).to_string());
    }
    let at = match tr.paths.first() {
        Some(path) => {
            let anchor3 = track_path_anchor3(app, path, frame);
            xf.to_screen3(anchor3 + frame.dir3(app, tr.point - path.from))
        }
        None => xf.to_screen(tr.point),
    };
    if tr.paths.len() > 1 || tr.object.is_some() {
        p.line_segment([at + vec2(-4.0, -4.0), at + vec2(4.0, 4.0)], st);
        p.line_segment([at + vec2(4.0, -4.0), at + vec2(-4.0, 4.0)], st);
    }
    tooltip(p, at + vec2(16.0, 18.0), &tips.join(", "));
}

/// The rubber-band and snap-adjusted cursor point for the current prompt (the engine's
/// `Session::snap_cursor`: object snaps, acquiring tracking points, grid, tracking paths, ortho).
fn effective_point(app: &mut CadApp, raw: Vec2, xf: &Xf, ctx: &egui::Context, excluded_modes: u32) -> Vec2 {
    let prompt = app.session.current_prompt();
    let wants_point = prompt.as_ref().is_some_and(cadcraft_engine::pointmod::accepts);
    let base = prompt.as_ref().and_then(|p| p.base);
    let deferred = prompt.as_ref().is_some_and(|p| p.deferred);
    let corner = prompt.as_ref().is_some_and(|p| p.corner);
    app.canvas.snap = None;
    app.canvas.track = None;
    if !wants_point || app.session.pending_window.is_some() {
        if !wants_point {
            app.session.tracking.clear();
        }
        return raw;
    }
    let (now, shift) = ctx.input(|i| (i.time, i.modifiers.shift));
    let q =
        snap::tracking::CursorQuery { base, deferred, corner, aperture: app.session.settings.aperture / xf.scale, tol: 6.0 / xf.scale, now, shift };
    let line = app.session.running.as_ref().is_some_and(|r| r.id == "line");
    let r = if line && app.session.drawing_plane() != cadcraft_geom::DrawingPlane::XY {
        app.session.snap_cursor_without_object_snaps(raw, &q)
    } else if line && prompt.is_some_and(|p| p.base3.is_some()) {
        app.session.snap_cursor_excluding(raw, &q, excluded_modes | snap::mode::APP)
    } else if excluded_modes != 0 {
        app.session.snap_cursor_excluding(raw, &q, excluded_modes)
    } else {
        app.session.snap_cursor(raw, &q)
    };
    if r.wait {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(snap::tracking::DWELL / 4.0));
    }
    app.canvas.snap = r.snap;
    app.canvas.track = r.track;
    r.point
}

fn submit_canvas_point(app: &mut CadApp, point: Vec3) -> cadcraft_engine::Result<()> {
    if let Some(hit) = app.canvas.snap {
        return app.session.input_snapped(hit);
    }
    if app.session.snap_override() == Some(snap::mode::APP)
        && app.session.running.as_ref().is_some_and(|r| r.id == "line")
        && app.session.current_prompt().is_some_and(|p| p.base3.is_some() && !p.global_xy_zero)
    {
        app.session.echo("No Apparent Intersection found for specified point.");
        return Ok(());
    }
    if point.is_finite() {
        app.session.input(Input::Point3(point))
    } else {
        app.session.echo("Point coordinates must be finite.");
        Ok(())
    }
}

fn store_cursor_resolution(app: &mut CadApp, point: Option<(Vec2, Vec3)>) {
    app.session.is_interactive_ui = true;
    if let Some((cursor, cursor3)) = point {
        app.canvas.cursor = Some(cursor);
        app.session.cursor = cursor;
        app.canvas.cursor3 = Some(cursor3);
        app.session.cursor3 = cursor3;
        app.session.cursor3_valid = true;
        app.session.cursor3_base = app.session.current_prompt().and_then(|p| p.base3);
        app.session.cursor3_snapped = app.canvas.snap.is_some_and(|hit| hit.point3.is_some());
        app.session.cursor_deferred = app.canvas.snap.and_then(|hit| hit.deferred);
        app.canvas.parallel_plane_warning = false;
    } else {
        app.canvas.cursor = None;
        app.canvas.cursor3 = None;
        app.session.invalidate_cursor3();
        app.canvas.snap = None;
        app.canvas.active_axis_3d = None;
        app.canvas.axis_track_z_zero = false;
        app.session.cursor_deferred = None;
        // The canvas option gates preview and click handling; session cursor fields stay last-valid.
    }
}

fn z0_tolerance(point: Vec3) -> f64 {
    1e-9 * point.x.abs().max(point.y.abs()).max(1.0)
}

fn global_z0_ray_point(xf: &Xf, hp: Pos2) -> Option<Vec3> {
    let point = xf.to_world3_with_offset(hp, cadcraft_geom::DrawingPlane::XY, 0.0)?;
    point.is_finite().then_some(Vec3::new(point.x, point.y, 0.0))
}

fn resolve_global_z0_point(app: &mut CadApp, hp: Pos2, xf: &Xf, dyn_frame: Option<crate::dyninput::Frame>) -> Option<(Vec2, Vec3)> {
    app.session.tracking.clear();
    app.canvas.snap = None;
    app.canvas.track = None;
    app.canvas.active_axis_3d = None;
    app.canvas.axis_track_z_zero = false;

    let c = xf.rect.center();
    let q = Vec2::new(f64::from(hp.x - c.x) / xf.scale, -f64::from(hp.y - c.y) / xf.scale);
    let cam = app.session.camera();
    let raw = global_z0_ray_point(xf, hp);
    if let (Some(frame), Some(raw)) = (dyn_frame, raw)
        && let Some(entries) = crate::dyninput::parse(&app.cmd.buffer, &frame)
        && entries.first_locked().is_some()
    {
        let point = crate::dyninput::constrain(&entries, &frame, raw.xy(), app.cmd.second_locked());
        let point3 = if entries.split_z
            && let Some(z) = entries.third_value()
        {
            let base_z = if entries.prefix == "@" || frame.relative() { app.session.last_point3.z } else { 0.0 };
            Vec3::new(point.x, point.y, base_z + z)
        } else {
            Vec3::new(point.x, point.y, 0.0)
        };
        app.canvas.parallel_plane_warning = false;
        return point3.is_finite().then_some((point, point3));
    }

    let osmode = app.session.snap_override().unwrap_or(app.session.settings.osmode);
    let snap_modes_3d = snap::mode::END | snap::mode::MID | snap::mode::CEN | snap::mode::NOD;
    if (osmode & snap_modes_3d != 0)
        && (osmode & snap::mode::OFF == 0)
        && let Ok(st) = app.session.state()
        && let Some(mut hit) = snap::snap_3d_endpoints(
            &st.doc,
            &st.edit_space(),
            &cam,
            q,
            app.session.settings.aperture / xf.scale,
            osmode,
            app.canvas.snap_cycle.map_or(0, |cycle| cycle.index),
        )
        && let Some(point) = hit.point3
        && point.z.abs() <= z0_tolerance(point)
    {
        let point = Vec3::new(point.x, point.y, 0.0);
        hit.point = point.xy();
        hit.point3 = Some(point);
        app.canvas.snap = Some(hit);
        app.canvas.parallel_plane_warning = false;
        return Some((point.xy(), point));
    }

    app.canvas.parallel_plane_warning = raw.is_none();
    raw.map(|p| (p.xy(), p))
}

const VERTICAL_DROP_ACQUIRE_PIXELS: f32 = 8.0;
const VERTICAL_DROP_RELEASE_PIXELS: f32 = 12.0;

/// Acquire at the pick-box scale and release with a wider radius to prevent cursor flicker.
const AXIS_TRACK_ACQUIRE_PIXELS: f64 = 8.0;
const AXIS_TRACK_RELEASE_PIXELS: f64 = 14.0;
/// Below five degrees from the view direction, depth error is too amplified to guide reliably.
const AXIS_TRACK_MIN_VIEW_ANGLE: f64 = 5.0 * std::f64::consts::PI / 180.0;
/// Angular hysteresis around 30° for Z-down tracking:
/// - When not currently tracking Z, require >32° from view direction (`|cos| < cos(32°)`).
/// - When already tracking Z, stay active until <26° (`|cos| >= cos(26°)`).
const Z_DOWN_ENTER_AMBIGUOUS_COS: f64 = 0.848048096156426; // cos(32°)
const Z_DOWN_EXIT_AMBIGUOUS_COS: f64 = 0.898794046299167; // cos(26°)
fn soft_axis_track(
    cam: &OrbitCamera,
    q: Vec2,
    base: Vec3,
    scale: f64,
    previous: Option<cadcraft_geom::Axis3D>,
    ucs: &cadcraft_geom::UcsFrame,
) -> Option<(cadcraft_geom::Axis3D, Vec3, f64)> {
    let view = cam.view_dir();
    let screen_base = cam.project_point(base);
    let delta = q - screen_base;
    let min_axis_view_cos = AXIS_TRACK_MIN_VIEW_ANGLE.cos();
    // The tracked axes are the active UCS axes: with a custom (vertical/inclined) UCS the user
    // drafts along the UCS, never silently along world axes.
    let axes = [(cadcraft_geom::Axis3D::X, ucs.x_axis), (cadcraft_geom::Axis3D::Y, ucs.y_axis), (cadcraft_geom::Axis3D::Z, ucs.z_axis)];
    let mut candidates = Vec::new();
    for (axis, direction) in axes {
        if direction.dot(view).abs() >= min_axis_view_cos {
            continue;
        }
        let screen_axis = cam.project_point(base + direction) - screen_base;
        let axis_len = screen_axis.len();
        // Cursor travel below is measured in pixels; a per-unit pixel threshold breaks visible
        // guides when zoomed out.
        if !axis_len.is_finite() || axis_len < 1e-12 {
            continue;
        }
        let along_pixels = delta.dot(screen_axis) / axis_len * scale;
        if along_pixels.abs() < 2.0 {
            continue;
        }
        let distance_pixels = (delta.x * screen_axis.y - delta.y * screen_axis.x).abs() / axis_len * scale;
        let Some(coordinate) = cam.unproject_axis_coordinate(q, base, direction) else { continue };
        // A downward step along the UCS-Z axis is blocked only when that axis is NOT clearly
        // distinguishable on screen (within 30° of the view direction, i.e. near-plan views),
        // where a screen point cannot fix the depth unambiguously. In clearly 3D views (iso,
        // orbit) both directions are offered, so a line can leave the work plane downwards too.
        // `coordinate` and `base.dot(direction)` are both world coordinates along the axis: no
        // local/world elevation mixing.
        let z_down_ambiguous_cos = if previous == Some(cadcraft_geom::Axis3D::Z) { Z_DOWN_EXIT_AMBIGUOUS_COS } else { Z_DOWN_ENTER_AMBIGUOUS_COS };
        if axis == cadcraft_geom::Axis3D::Z && direction.dot(view).abs() >= z_down_ambiguous_cos && coordinate < base.dot(direction) - 1e-6 {
            continue;
        }
        let point = base + direction * (coordinate - base.dot(direction));
        if point.is_finite() && distance_pixels.is_finite() {
            candidates.push((axis, point, distance_pixels));
        }
    }

    if let Some(previous) = previous
        && let Some(candidate) = candidates.iter().find(|candidate| candidate.0 == previous)
        && candidate.2 <= AXIS_TRACK_RELEASE_PIXELS
    {
        return Some(*candidate);
    }
    let order = |axis| match axis {
        cadcraft_geom::Axis3D::X => 0,
        cadcraft_geom::Axis3D::Y => 1,
        cadcraft_geom::Axis3D::Z => 2,
    };
    candidates
        .into_iter()
        .filter(|candidate| candidate.2 <= AXIS_TRACK_ACQUIRE_PIXELS)
        .min_by(|a, b| a.2.total_cmp(&b.2).then_with(|| order(a.0).cmp(&order(b.0))))
}

/// Unified 3D effective point resolution for hover, dynamic input, previews, and click confirmation.
/// Enforces the explicit priority:
/// 1. Locked Dynamic Input / grip dimensions.
/// 2. Snaps: screen-space 3D LINE endpoints if in 3D camera view, otherwise standard 2D snaps.
/// 3. The existing soft Z-axis capture at the vertical crossing of global Z=0.
/// 4. The visible global-Z=0 target for elevated LINE continuations.
/// 5. Ejes: ORTHO 3D closest axis (X, Y, or Z) with hysteresis, or legacy Z-LOCK if active.
/// 6. Remaining soft global-axis tracking for LINE continuations in oblique views.
/// 7. Plano libre: work plane unprojection with elevation offset (user work plane for first point,
///    continuation height of previous vertex for subsequent points).
///
/// A parallel free-plane ray has no point: it clears the cursor and cannot confirm a click.
/// At a LINE continuation APP tests the resulting drafting ray after existing object snaps.
/// Spatial snaps remain WCS points. LINE embeds ordinary 2D snaps in the active plane.
fn resolve_effective_point(
    app: &mut CadApp,
    hp: Pos2,
    xf: &Xf,
    ctx: &egui::Context,
    prompt_base: Option<Vec2>,
    dyn_frame: Option<crate::dyninput::Frame>,
) -> Option<(Vec2, Vec3)> {
    let result = resolve_point_before_apparent_snap(app, hp, xf, ctx, prompt_base, dyn_frame)?;
    if let Some(plane) = app.session.current_prompt().and_then(|prompt| prompt.point_plane) {
        let point = plane.to_world2(plane.to_local(result.1).xy());
        return point.is_finite().then_some((result.0, point));
    }
    let over = app.session.snap_override();
    let osmode = over.unwrap_or(app.session.settings.osmode);
    if osmode & snap::mode::APP == 0
        || osmode & snap::mode::OFF != 0
        || app.canvas.snap.is_some()
        || app.session.pending_window.is_some()
        || !app.session.running.as_ref().is_some_and(|r| r.id == "line")
        || (!app.session.point_mods.is_empty() && over != Some(snap::mode::APP))
        || dyn_frame.and_then(|f| crate::dyninput::parse(&app.cmd.buffer, &f)).is_some_and(|e| e.first_locked().is_some())
    {
        return Some(result);
    }
    let Some(base) = app.session.current_prompt().filter(|p| !p.global_xy_zero).and_then(|p| p.base3) else { return Some(result) };
    let Some(camera) = xf.camera.as_ref() else { return Some(result) };
    let delta = hp - xf.rect.center();
    let cursor = Vec2::new(f64::from(delta.x) / xf.scale, -f64::from(delta.y) / xf.scale);
    let Ok(st) = app.session.state() else { return Some(result) };
    let Some(hit) = snap::projected_apparent_line_intersection(
        &st.doc,
        &st.edit_space(),
        camera,
        cursor,
        app.session.settings.aperture / xf.scale,
        base,
        result.1,
    ) else {
        return Some(result);
    };
    let Some(point) = hit.point3 else { return Some(result) };
    let ucs = app.session.ucs();
    let point2 = if ucs.is_world() { app.session.drawing_plane().coordinates(point) } else { ucs.to_local(point).xy() };
    app.canvas.snap = Some(hit);
    app.canvas.track = None;
    Some((point2, point))
}

fn resolve_point_before_apparent_snap(
    app: &mut CadApp,
    hp: Pos2,
    xf: &Xf,
    ctx: &egui::Context,
    prompt_base: Option<Vec2>,
    dyn_frame: Option<crate::dyninput::Frame>,
) -> Option<(Vec2, Vec3)> {
    // Recomputed from scratch on every cursor resolution.
    app.canvas.spatial_guides3.clear();
    let is_ucs_cmd = app.session.running.as_ref().is_some_and(|r| r.id.starts_with("ucs"));
    let cam = app.session.camera();
    let raw_world = if is_ucs_cmd {
        let c = xf.rect.center();
        let q = Vec2::new(f64::from(hp.x - c.x) / xf.scale, -f64::from(hp.y - c.y) / xf.scale);
        cam.unproject_to_plane(q)
    } else {
        xf.to_world(hp)
    };
    let c = xf.rect.center();
    let q = Vec2::new(f64::from(hp.x - c.x) / xf.scale, -f64::from(hp.y - c.y) / xf.scale);
    let aperture = app.session.settings.aperture;
    let base_osmode = app.session.settings.osmode;
    let zlock = app.session.settings.zlock;
    let orthomode = app.session.settings.orthomode;
    let prompt = app.session.current_prompt();
    let spatial = prompt.as_ref().is_some_and(|p| p.spatial_point);
    let prompt_base3 = prompt.as_ref().and_then(|p| p.base3);
    let base3 = prompt_base3.unwrap_or(app.session.last_point3);
    let was_z_zero = app.canvas.axis_track_z_zero;
    let line_prompt = is_ucs_cmd || app.session.running.as_ref().is_some_and(|r| r.id == "line");
    let z0_mode = app.session.current_prompt().is_some_and(|p| p.global_xy_zero);
    if line_prompt && z0_mode {
        return resolve_global_z0_point(app, hp, xf, dyn_frame);
    }
    let ucs = app.session.ucs();
    let is_world_ucs = ucs.is_world();
    let is_near_plan_or_oblique = cam.principal_drawing_plane().is_none_or(|p| p == cadcraft_geom::DrawingPlane::XY);
    // The "automatic oblique LINE drafts on the world XY work plane" rule only applies with the
    // world UCS: an explicitly set UCS defines its own work plane, and its 2D coordinates are
    // UCS-local, never world XY.
    let is_auto_oblique_line = line_prompt
        && is_world_ucs
        && !app.session.drawing_plane_is_manual()
        && !app.session.drawing_plane_offset_is_manual()
        && !cam.is_plan()
        && is_near_plan_or_oblique;
    let plane = if is_auto_oblique_line { cadcraft_geom::DrawingPlane::XY } else { app.session.drawing_plane() };
    let continuation_offset = if is_auto_oblique_line { 0.0 } else { app.session.drawing_plane_offset_for(prompt_base3) };
    let fixed_plane = prompt.as_ref().and_then(|prompt| prompt.point_plane);
    let shifted_ucs = if (spatial || prompt_base3.is_some()) && !is_world_ucs && !app.session.drawing_plane_offset_is_manual() {
        prompt_base3.map(|base| cadcraft_geom::UcsFrame { origin: ucs.origin + ucs.z_axis * ucs.to_local(base).z, ..ucs })
    } else {
        None
    };
    let (plane_point, raw2) = if let Some(fixed) = fixed_plane {
        let point = cam.unproject_to_ucs(q, &fixed);
        (point, point.map_or(raw_world, |point| ucs.to_local(point).xy()))
    } else if !is_world_ucs {
        let ucs_pt3 = cam.unproject_to_ucs(q, &shifted_ucs.unwrap_or(ucs));
        let r2 = ucs_pt3.map_or(raw_world, |p| if spatial { p.xy() } else { ucs.to_local(p).xy() });
        (ucs_pt3, r2)
    } else {
        let pp = if is_ucs_cmd {
            cam.unproject_to_plane_with_offset(q, plane, continuation_offset)
        } else {
            xf.to_world3_with_offset(hp, plane, continuation_offset)
        };
        let r2 = if spatial {
            pp.map_or(raw_world, Vec3::xy)
        } else if line_prompt || prompt_base3.is_some() {
            pp.map_or(raw_world, |p| plane.coordinates(p))
        } else {
            raw_world
        };
        (pp, r2)
    };
    // The 2D frame the engine tracker works in for this cursor: the painted guides lift from
    // it onto the real 3D anchor of the operation instead of the Z=0 floor (BUG-005).
    app.canvas.track_frame = if spatial {
        TrackFrame::WorldXy
    } else if fixed_plane.is_some() || !is_world_ucs {
        TrackFrame::Ucs
    } else if line_prompt || prompt_base3.is_some() {
        TrackFrame::Plane(plane, continuation_offset)
    } else {
        // `raw_world` comes from `Xf::to_world`, which unprojects onto the world XY plane.
        TrackFrame::WorldXy
    };
    let prompt_point = |p: Vec2| {
        if spatial && let Some(origin) = plane_point {
            let normal = if is_world_ucs {
                match plane {
                    cadcraft_geom::DrawingPlane::XY => Vec3::Z,
                    cadcraft_geom::DrawingPlane::XZ => Vec3::Y,
                    cadcraft_geom::DrawingPlane::YZ => Vec3::X,
                }
            } else {
                ucs.z_axis
            };
            let flat = p.to3(origin.z);
            if normal.z.abs() > 1e-9 {
                flat - Vec3::Z * ((flat - origin).dot(normal) / normal.z)
            } else {
                flat - normal * (flat - origin).dot(normal)
            }
        } else if !is_world_ucs {
            ucs.to_world2(p)
        } else if prompt_base.is_some() && !line_prompt {
            Vec3::new(p.x, p.y, base3.z)
        } else {
            plane.embed(p, continuation_offset)
        }
    };

    // Priority 1: Locked Dynamic Input or Grip Held
    if let Some(f) = dyn_frame
        && let Some(e) = crate::dyninput::parse(&app.cmd.buffer, &f)
        && e.first_locked().is_some()
    {
        let dyn_continuation_offset = app.session.drawing_plane_offset_for(prompt_base3);
        // With an explicit UCS the free point lives on the UCS plane (already resolved above);
        // only the world UCS drafts on the world drawing plane.
        let dyn_plane_point = if spatial || fixed_plane.is_some() || !is_world_ucs {
            plane_point
        } else {
            xf.to_world3_with_offset(hp, plane, dyn_continuation_offset)
        };
        if (spatial || line_prompt) && dyn_plane_point.is_none() && !(app.cmd.second_locked() && e.second_value().is_some()) {
            app.canvas.parallel_plane_warning = true;
            return None;
        }
        let dyn_raw2 = if spatial || fixed_plane.is_some() {
            raw2
        } else if !is_world_ucs {
            // 2D coordinates follow the active UCS plane (same convention as the mouse path).
            dyn_plane_point.map_or(raw_world, |p| ucs.to_local(p).xy())
        } else if line_prompt {
            dyn_plane_point.map_or(raw_world, |p| plane.coordinates(p))
        } else {
            raw_world
        };
        let eff = crate::dyninput::constrain(&e, &f, dyn_raw2, app.cmd.second_locked());
        app.canvas.snap = None;
        app.canvas.track = None;
        app.canvas.active_axis_3d = None;
        app.canvas.axis_track_z_zero = false;
        let dyn_p3 = if e.split_z
            && let Some(z) = e.third_value()
        {
            let base = if e.prefix == "@" || f.relative() { prompt_base3.unwrap_or(Vec3::ZERO) } else { Vec3::ZERO };
            // Relative XYZ offsets apply along the active UCS axes.
            base + ucs.x_axis * eff.x + ucs.y_axis * eff.y + ucs.z_axis * z
        } else if spatial {
            prompt_point(eff)
        } else if fixed_plane.is_some() {
            ucs.to_world2(eff)
        } else if !is_world_ucs {
            // Continuations draft on the UCS plane through the 3D base (shifted origin);
            // first points on the UCS plane through its origin.
            shifted_ucs.unwrap_or(ucs).to_world2(eff)
        } else {
            plane.embed(eff, dyn_continuation_offset)
        };
        return Some((if spatial { dyn_p3.xy() } else { eff }, dyn_p3));
    }
    let grip_held = crate::grip_dyn::constrain(app, raw2);
    if let Some(q_grip) = grip_held {
        app.canvas.snap = None;
        app.canvas.track = None;
        app.canvas.active_axis_3d = None;
        app.canvas.axis_track_z_zero = false;
        let p = prompt_point(q_grip);
        return Some((if spatial { p.xy() } else { q_grip }, p));
    }

    // Priority 2: 3D Object Snap (screen-space projection works in both Plan/Top and 3D views)
    let prompt_now = app.session.current_prompt();
    let wants_point = prompt_now.as_ref().is_some_and(cadcraft_engine::pointmod::accepts);
    let prompt_deferred = prompt_now.as_ref().is_some_and(|p| p.deferred);
    let over = app.session.snap_override();
    let osmode = over.unwrap_or(base_osmode);
    // In paper space the engine's 2D snap route projects model geometry through layout
    // viewports and preserves the viewport/model coordinate mapping. The camera based 3D query
    // only sees entities in the paper space and must not suppress those viewport candidates.
    let in_paper_space = matches!(app.session.space(), cadcraft_doc::Space::Paper(_));
    let snap_modes_3d = if in_paper_space {
        0
    } else if app.session.drawing_plane_is_manual() && app.session.drawing_plane() != cadcraft_geom::DrawingPlane::XY {
        snap::mode::END
    } else {
        snap::mode::END
            | snap::mode::MID
            | snap::mode::CEN
            | snap::mode::NOD
            | snap::mode::QUA
            | snap::mode::INS
            | snap::mode::GCEN
            | snap::mode::INT
            | snap::mode::APP
            | snap::mode::NEA
            | if prompt_base3.is_some() || prompt_deferred { snap::mode::PER | snap::mode::TAN } else { 0 }
    };
    let is_3d_active = (osmode & snap_modes_3d != 0) && (osmode & snap::mode::OFF == 0);
    if wants_point && app.session.pending_window.is_none() && is_3d_active {
        let ap_cam = aperture / xf.scale;
        let cycle_idx = if app.canvas.snap_tab {
            app.canvas.snap_cycle.as_ref().filter(|c| c.anchor.dist(q) <= ap_cam).map_or(1, |c| c.index + 1)
        } else {
            app.canvas.snap_cycle.as_ref().filter(|c| c.anchor.dist(q) <= ap_cam).map_or(0, |c| c.index)
        };
        if let Ok(st) = app.session.state()
            && let Some(hit3d) = snap::snap_3d_endpoints_with_base_and_deferred(
                &st.doc,
                &st.edit_space(),
                &cam,
                q,
                ap_cam,
                osmode & snap_modes_3d,
                prompt_base3,
                prompt_deferred,
                cycle_idx,
            )
        {
            let _ = snap_cycle(app, q, ap_cam);
            let p3 = hit3d.point3.unwrap_or_else(|| Vec3::new(hit3d.point.x, hit3d.point.y, 0.0));
            let at2 = if spatial {
                p3.xy()
            } else if !is_world_ucs {
                ucs.to_local(p3).xy()
            } else if line_prompt {
                plane.coordinates(p3)
            } else {
                p3.xy()
            };
            let (now, shift) = ctx.input(|i| (i.time, i.modifiers.shift));
            if app.session.settings.otrack {
                let cand = Some(snap::tracking::Acquired::Point { at: at2, at3: Some(p3), name: hit3d.name, ext: None });
                let wait =
                    app.session.tracking.hover(cand, now, app.session.settings.polar_flags & snap::tracking::polarmode::SHIFT_ACQUIRE != 0, shift);
                if wait {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(snap::tracking::DWELL / 4.0));
                }
            }
            app.session.cursor_deferred = hit3d.deferred;
            app.canvas.snap = Some(hit3d);
            app.canvas.track = None;
            app.canvas.active_axis_3d = None;
            app.canvas.axis_track_z_zero = false;
            app.canvas.parallel_plane_warning = false;
            return Some((at2, p3));
        }
    }

    // Priority 2b: Standard 2D snap and tracking (modes already checked in 3D are excluded so 2D never invents false hits)
    let mut eff = effective_point(app, raw2, xf, ctx, snap_modes_3d);
    if !zlock && dyn_frame.and_then(|f| crate::dyninput::parse(&app.cmd.buffer, &f)).is_none_or(|e| e.first_locked().is_none()) {
        override_cursor(app, raw2, xf, snap_modes_3d);
        if (app.session.snap_override().is_some() || snap_cycle(app, raw2, aperture / xf.scale).is_some())
            && let Some(c) = app.canvas.cursor
        {
            eff = c;
        }
    }

    // Priority 2c: 3D EXT and 3D PAR tracking (when no explicit OSNAP hit took Priority 2)
    if wants_point && app.session.pending_window.is_none() && app.canvas.snap.is_none() && (osmode & snap::mode::OFF == 0) {
        let ap_cam = aperture / xf.scale;
        let tol_cam = 6.0 / xf.scale;
        if osmode & snap::mode::PAR != 0
            && let Some(b3) = prompt_base3
            && let Ok(st) = app.session.state()
        {
            if let Some((at3, dir3)) = snap::par_3d_acquire_dir(&st.doc, &st.edit_space(), &cam, q, ap_cam) {
                let at2 = if is_world_ucs { plane.coordinates(at3) } else { ucs.to_local(at3).xy() };
                let (now, shift) = ctx.input(|i| (i.time, i.modifiers.shift));
                let cand = Some(snap::tracking::Acquired::Parallel { dir: dir3.xy(), at: at2, at3: Some(dir3) });
                let _ =
                    app.session.tracking.hover(cand, now, app.session.settings.polar_flags & snap::tracking::polarmode::SHIFT_ACQUIRE != 0, shift);
            }
            let par_dirs: Vec<Vec3> = app
                .session
                .tracking
                .acquired
                .iter()
                .filter_map(|a| match a {
                    snap::tracking::Acquired::Parallel { at3: Some(d3), .. } => Some(*d3),
                    _ => None,
                })
                .collect();
            for d3 in par_dirs {
                if let Some(p3) = snap::par_3d_line_hit(&cam, q, tol_cam, b3, d3) {
                    let pt2 = if spatial {
                        p3.xy()
                    } else if !is_world_ucs {
                        ucs.to_local(p3).xy()
                    } else {
                        plane.coordinates(p3)
                    };
                    // Paint the parallel guide through the real 3D base (BUG-005: this
                    // resolution bypasses the 2D tracker, which would paint nothing). Drop any
                    // 2D track so only the guide coherent with the returned cursor is painted.
                    app.canvas.spatial_guides3.push((b3, d3.normalized()));
                    app.canvas.track = None;
                    app.canvas.active_axis_3d = None;
                    app.canvas.axis_track_z_zero = false;
                    app.canvas.parallel_plane_warning = false;
                    return Some((pt2, p3));
                }
            }
        }
        if osmode & snap::mode::EXT != 0
            && let Ok(st) = app.session.state()
        {
            let acq3: Vec<Vec3> = app.session.tracking.acquired.iter().filter_map(|a| a.at3()).collect();
            if let Some((p3, end3, dir3)) = snap::ext_3d_ray_hit(&st.doc, &st.edit_space(), &cam, q, tol_cam, &acq3) {
                let pt2 = if spatial {
                    p3.xy()
                } else if !is_world_ucs {
                    ucs.to_local(p3).xy()
                } else {
                    plane.coordinates(p3)
                };
                // Paint the extension ray through the acquired endpoint's real 3D position,
                // and drop any 2D track so only the coherent guide is painted.
                app.canvas.spatial_guides3.push((end3, dir3));
                app.canvas.track = None;
                app.canvas.active_axis_3d = None;
                app.canvas.axis_track_z_zero = false;
                app.canvas.parallel_plane_warning = false;
                return Some((pt2, p3));
            }
        }
        if app.session.settings.otrack && app.canvas.track.is_none() {
            let acq3: Vec<Vec3> = app.session.tracking.acquired.iter().filter_map(|a| a.at3()).collect();
            for a3 in acq3 {
                let ucs_a3 = cadcraft_geom::UcsFrame { origin: a3, ..ucs };
                if let Some(p_plane) = cam.unproject_to_ucs(q, &ucs_a3) {
                    let delta = p_plane - a3;
                    for dir in [ucs_a3.x_axis, ucs_a3.y_axis] {
                        let proj = a3 + dir * delta.dot(dir);
                        if proj.is_finite() && cam.project_point(proj).dist(q) <= tol_cam {
                            let pt2 = if spatial {
                                proj.xy()
                            } else if !is_world_ucs {
                                ucs.to_local(proj).xy()
                            } else {
                                plane.coordinates(proj)
                            };
                            // Paint the alignment guide through the acquired point's real 3D
                            // position: this resolution bypasses the 2D tracker, which would
                            // otherwise leave the cursor sliding on an invisible line.
                            app.canvas.spatial_guides3.push((a3, dir));
                            app.canvas.active_axis_3d = None;
                            app.canvas.axis_track_z_zero = false;
                            app.canvas.parallel_plane_warning = false;
                            return Some((pt2, proj));
                        }
                    }
                }
            }
        }
    }

    let has_2d_constraint =
        app.canvas.snap.is_some() || app.canvas.track.is_some() || (cam.is_plan() && (orthomode || app.session.settings.snapmode));

    if has_2d_constraint {
        app.canvas.active_axis_3d = None;
        app.canvas.axis_track_z_zero = false;
        app.canvas.parallel_plane_warning = false;
        let eff3 = if let Some(hit) = app.canvas.snap
            && let Some(p3) = hit.point3
            && (spatial || line_prompt || fixed_plane.is_some())
        {
            return Some((
                if spatial {
                    p3.xy()
                } else if line_prompt {
                    plane.coordinates(p3)
                } else {
                    ucs.to_local(p3).xy()
                },
                p3,
            ));
        } else if let Some(track) = &app.canvas.track {
            // POLAR and OTRACK follow the UCS plane passing through the 3D anchor (base3 or acquired at3).
            let anchor3 = track.paths.first().and_then(|path| match path.kind {
                snap::tracking::PathKind::Polar | snap::tracking::PathKind::Parallel => prompt_base3,
                snap::tracking::PathKind::Alignment => {
                    app.session.tracking.acquired.iter().find(|a| a.at().near(path.from, 1e-6)).and_then(|a| a.at3())
                }
                _ => None,
            });
            if line_prompt && is_auto_oblique_line {
                // Automatic oblique LINE drafts on the world XY work plane. The projected
                // tracking ray constrains XY, but must not carry the elevated first point's Z.
                plane.embed(eff, continuation_offset)
            } else if let Some(a3) = anchor3 {
                // `eff` is expressed in the active drawing plane's 2D coordinates whenever the
                // prompt resolves on that plane (LINE continuations and prompts with a 3D base);
                // rebuild the 3D point on that plane through the tracking anchor. Spatial prompts
                // track in world XY: keep the anchor's elevation and never re-interpret world XY
                // coordinates as UCS-local ones (BUG-005: inclined, vertical and offset UCS).
                if spatial {
                    Vec3::new(eff.x, eff.y, a3.z)
                } else if is_world_ucs && (line_prompt || prompt_base3.is_some()) {
                    plane.embed(eff, plane.normal_offset(a3))
                } else {
                    let a3_local = ucs.to_local(a3);
                    ucs.to_world(Vec3::new(eff.x, eff.y, a3_local.z))
                }
            } else {
                prompt_point(eff)
            }
        } else {
            prompt_point(eff)
        };
        return Some((if spatial { eff3.xy() } else { eff }, eff3));
    }

    // Priority 3: 3D Axis Snapping (ORTHO 3D) or legacy Z-LOCK (skip opposite-corner prompts like RECTANG)
    if prompt_base.is_some() && !cam.is_plan() && !prompt.is_some_and(|p| p.corner) {
        if zlock {
            let z = cam.unproject_vertical_z(q, base3);
            let eff3 = Vec3::new(base3.x, base3.y, z);
            app.canvas.active_axis_3d = Some(cadcraft_geom::Axis3D::Z);
            app.canvas.axis_track_z_zero = false;
            app.canvas.snap = None;
            app.canvas.track = None;
            app.canvas.parallel_plane_warning = false;
            return Some((if line_prompt { plane.coordinates(eff3) } else { eff3.xy() }, eff3));
        } else if orthomode {
            let prev_axis = app.canvas.active_axis_3d;
            // ORTHO follows the active UCS: with an explicitly set UCS the constrained axes are
            // the UCS axes (world axes only with the world UCS).
            let (ortho_pt3, axis, _) = if is_world_ucs {
                cam.closest_axis_3d_with_prev(q, base3, prev_axis)
            } else {
                cam.closest_axis_3d_in_ucs(q, base3, prev_axis, [ucs.x_axis, ucs.y_axis, ucs.z_axis])
            };
            app.canvas.active_axis_3d = Some(axis);
            app.canvas.axis_track_z_zero = false;
            app.canvas.snap = None;
            app.canvas.track = None;
            app.canvas.parallel_plane_warning = false;
            let ortho2 =
                if line_prompt { if is_world_ucs { plane.coordinates(ortho_pt3) } else { ucs.to_local(ortho_pt3).xy() } } else { ortho_pt3.xy() };
            return Some((ortho2, ortho_pt3));
        }
    }

    // Priority 4: Vertical drop helper to Z=0 for elevated base point in LINE.
    if line_prompt
        && app.options.z_zero_drop_helper
        && !app.session.drawing_plane_is_manual()
        && !app.session.drawing_plane_offset_is_manual()
        && !cam.is_plan()
        && is_near_plan_or_oblique
        && app.session.pending_window.is_none()
        && let Some(base) = prompt_base3
        && base.z.abs() > z0_tolerance(base)
    {
        let drop_pt = Vec3::new(base.x, base.y, 0.0);
        let center = xf.to_screen3(drop_pt);
        if center.x.is_finite() && center.y.is_finite() && xf.rect.contains(center) {
            let limit = if was_z_zero { VERTICAL_DROP_RELEASE_PIXELS } else { VERTICAL_DROP_ACQUIRE_PIXELS };
            if hp.distance(center) <= limit {
                app.canvas.active_axis_3d = Some(cadcraft_geom::Axis3D::Z);
                app.canvas.axis_track_z_zero = true;
                app.canvas.parallel_plane_warning = false;
                app.canvas.track = None;
                app.canvas.snap =
                    Some(SnapHit { point: plane.coordinates(drop_pt), point3: Some(drop_pt), mode: 0, name: "Z=0", viewport: None, deferred: None });
                return Some((plane.coordinates(drop_pt), drop_pt));
            }
        }
    }

    // Priority 5: Soft spatial axis tracking, below explicit constraints. LINE continuations
    // and grip editing (STRETCH/MOVE…) both track the spatial axes through the 3D base point.
    let axis_track_prompt = line_prompt || app.session.running.as_ref().is_some_and(|r| r.id.starts_with("grip"));
    let soft_candidate = if axis_track_prompt
        && prompt_base3.is_some()
        && app.session.settings.axistrack
        && !orthomode
        && !zlock
        && app.session.pending_window.is_none()
        && !cam.is_plan()
        && is_near_plan_or_oblique
    {
        soft_axis_track(&cam, q, base3, xf.scale, app.canvas.active_axis_3d, &ucs)
    } else {
        None
    };
    if let Some((axis, axis_point, _)) = soft_candidate {
        app.canvas.active_axis_3d = Some(axis);
        app.canvas.parallel_plane_warning = false;
        app.canvas.track = None;
        app.canvas.axis_track_z_zero = false;
        let pt2 = if spatial { axis_point.xy() } else { plane.coordinates(axis_point) };
        return Some((pt2, axis_point));
    }

    // Priority 6: Free plane unprojection
    app.canvas.active_axis_3d = None;
    app.canvas.axis_track_z_zero = false;
    match plane_point {
        Some(p3) => {
            app.canvas.parallel_plane_warning = false;
            let pt2 = if spatial {
                p3.xy()
            } else if !is_world_ucs {
                ucs.to_local(p3).xy()
            } else if line_prompt {
                plane.coordinates(p3)
            } else {
                p3.xy()
            };
            Some((pt2, p3))
        }
        None => {
            app.canvas.parallel_plane_warning = true;
            None
        }
    }
}

/// The vertical wheel scroll this frame that zooms, in points, read from the raw wheel events so
/// each notch zooms by its whole step at once, as in standard CAD (#660). egui's smoothed delta
/// spreads a notch over several frames, so quick notches lag behind the wheel. Units convert to
/// points as egui does (a line is `line_scroll_speed` points, a page the view's height), and
/// events egui turns into a pinch zoom (⌘/Ctrl) or a sideways scroll (⇧) are left out, as it does.
fn wheel_zoom_points(events: &[egui::Event], opts: &egui::InputOptions, page: f32) -> f32 {
    let points: f32 = events
        .iter()
        .filter_map(|e| match e {
            egui::Event::MouseWheel { unit, delta, modifiers, .. }
                if !modifiers.matches_any(opts.zoom_modifier) && !modifiers.matches_any(opts.horizontal_scroll_modifier) =>
            {
                let per = match unit {
                    egui::MouseWheelUnit::Point => 1.0,
                    egui::MouseWheelUnit::Line => opts.line_scroll_speed,
                    egui::MouseWheelUnit::Page => page,
                };
                Some(delta.y * per)
            }
            _ => None,
        })
        .sum();
    if points.is_finite() { points } else { 0.0 }
}

/// Draw the drawing area and handle its input (zoom and pan, picking, the crosshair) for this
/// frame.
///
/// It also owns the cursor-visibility contract: the OS cursor is hidden only while the pointer is
/// over the drawing area *and* the canvas is the topmost layer under it, so the drawn crosshair
/// replaces the pointer over the drawing alone. A menu bar, an open menu (including its frame, not
/// just its items), a tooltip or a floating palette above the canvas keeps the normal OS cursor
/// visible (#1701), and so do the menus painted on the canvas itself (see [`over_canvas_menu`]).
pub fn show(app: &mut CadApp, ui: &mut egui::Ui) {
    let t = Tokens::get();
    let full = ui.available_rect_before_wrap();
    // Tiled model viewports (VPORTS): the current tile is the drawing area below; `draw_tiles`
    // draws the others.
    let tiles = tile_rects(app, full);
    let rect = tiles.iter().find(|(_, tile)| tile.active).map_or(full, |(r, _)| *r);
    let resp = ui.interact(full, ui.id().with("canvas"), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    app.canvas.rect = Some(rect);
    app.session.viewport_px = (f64::from(rect.width()).max(1.0), f64::from(rect.height()).max(1.0));
    if app.canvas.zoom_pending {
        app.canvas.zoom_pending = false;
        let _ = app.session.zoom_extents();
    }
    let Ok(st) = app.session.state() else {
        release_virtual_nav(ui.ctx(), &mut app.canvas);
        return;
    };
    let doc_uid = st.uid;
    let curr_prompt = app.session.current_prompt();
    crate::debug_cursor::trace_prompt(ui.ctx(), curr_prompt.as_ref().map(|p| p.message.as_str()));
    let view = st.view();
    let scale = f64::from(rect.height()) / view.height.max(1e-12);
    let camera = if matches!(st.space, cadcraft_doc::Space::Paper(_)) && st.mspace.is_none() { None } else { Some(app.session.camera()) };
    let xf = Xf { rect, center: view.center, scale, camera };
    app.canvas.xf = Some(xf);

    // ---------- input ----------
    let (hover_pos, scroll, mods, middle_down, pressed_primary, pressed_secondary, dbl_middle, dbl_primary) = ui.input(|i| {
        (
            i.pointer.hover_pos(),
            i.smooth_scroll_delta,
            i.modifiers,
            i.pointer.middle_down(),
            i.pointer.primary_clicked(),
            i.pointer.secondary_clicked(),
            i.pointer.button_double_clicked(egui::PointerButton::Middle),
            i.pointer.button_double_clicked(egui::PointerButton::Primary),
        )
    });
    // The drawing area alone: a menu popup's frame (between its items and its border), a tooltip
    // or a floating palette lives on a layer above the canvas, where `hovered()` alone still
    // counts the canvas. Over those the OS cursor stays visible and the crosshair stays put, as
    // over the menu bar (#1701).
    let any_popup_open = egui::Popup::is_any_open(ui.ctx());
    let popup_blocked = any_popup_open || app.canvas.popup_open;
    app.canvas.popup_open = popup_blocked;
    let pressed_primary = pressed_primary && !popup_blocked;
    let dbl_primary = dbl_primary && !popup_blocked;
    let contains = hover_pos.is_some_and(|p| rect.contains(p));
    let layer_ok = hover_pos.is_some_and(|p| ui.ctx().layer_id_at(p) == Some(ui.layer_id()));
    let hovered = resp.hovered();
    let viewcube_blocked = hover_pos.is_some_and(|p| crate::viewcube::Layout::blocks_canvas_pointer(rect, p));
    let canvas_hit = contains && layer_ok && hovered && !viewcube_blocked;
    let inside = !popup_blocked && canvas_hit;
    crate::debug_cursor::trace_inside(ui.ctx(), inside, hover_pos, rect, any_popup_open, contains, layer_ok, hovered, viewcube_blocked);
    if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        crate::debug_cursor::trace_escape(ui.ctx(), "canvas::selection_window", "Escape clears selection/drag window");
        app.canvas.selection_window = None;
        app.canvas.drag_window = false;
    }
    // The menus the canvas paints itself (selection cycling's rows, Dynamic Input's options) are
    // menus too, but they share the canvas's layer: `layer_id_at` reports the drawing under them,
    // so only their rectangles tell them apart from it ([`over_canvas_menu`]). They are excluded
    // from the cursor contract below, though not from the canvas's input: a click on a row is
    // taken by the row.
    let on_menu = hover_pos.is_some_and(|p| over_canvas_menu(app, p));
    // Graphical height adjustment manipulator
    let mut offset_adjust_confirmed = false;
    if app.canvas.height_adjust {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            app.canvas.height_adjust = false;
            app.session.set_drawing_plane_offset(app.canvas.height_adjust_start_offset);
            if !app.canvas.height_adjust_start_manual {
                app.session.set_drawing_plane_offset_automatic();
            }
            if !app.canvas.height_adjust_start_plane_manual {
                app.session.set_drawing_plane_automatic();
            }
            app.session.echo(crate::tl!("Plane offset adjustment cancelled."));
        } else if inside && pressed_primary && !middle_down {
            app.canvas.height_adjust = false;
            offset_adjust_confirmed = true;
            app.session.echo(crate::tf!("Drawing plane offset fixed at {offset}.", offset = format!("{:.2}", app.session.drawing_plane_offset())));
        } else if let Some(hp) = hover_pos {
            let cam = app.session.camera();
            let c = xf.rect.center();
            let q = Vec2::new(f64::from(hp.x - c.x) / xf.scale, -f64::from(hp.y - c.y) / xf.scale);
            let anchor = app.canvas.height_adjust_anchor.unwrap_or(Vec3::ZERO);
            let plane = app.session.drawing_plane();
            let normal = match plane {
                cadcraft_geom::DrawingPlane::XY => Vec3::Z,
                cadcraft_geom::DrawingPlane::XZ => Vec3::new(0.0, 1.0, 0.0),
                cadcraft_geom::DrawingPlane::YZ => Vec3::new(1.0, 0.0, 0.0),
            };
            if let Some(offset) = cam.unproject_axis_coordinate(q, anchor, normal) {
                app.session.set_drawing_plane_offset(offset);
            }
        }
    }
    // Whether Ctrl/Shift is held right now. Written every frame (not just while a command prompts), so
    // previews that read `Session::ctrl_down` / `Session::shift_down` always see the current state. The engine
    // deliberately does not carry modifiers through `Input`, which is UI-agnostic (see PR
    // #407's Limits note: modifiers used to be dropped on the floor at this point).
    let has_focus = ui.ctx().input(|i| i.focused);
    app.session.ctrl_down = has_focus && mods.ctrl;
    app.session.shift_down = has_focus && mods.shift;
    // Which device is scrolling? Under Auto, precise point deltas (trackpad on Wayland/macOS/Windows)
    // pan and pinch zooms; line deltas (mouse wheels) zoom. Under explicit Trackpad/Mouse profiles,
    // the user's preference decides unconditionally.
    match app.options.nav_device {
        crate::options::NavDevice::Trackpad => app.canvas.scroll_pans = true,
        crate::options::NavDevice::Mouse => app.canvas.scroll_pans = false,
        crate::options::NavDevice::Auto => {}
    }
    let (touch_started, touch_ended, wheel_shift, wheel_ctrl, raw_scroll, scroll_unit_opt, had_wheel, pointer_motion_count) = ui.input(|i| {
        let (mut started, mut ended, mut w_shift, mut w_ctrl) = (false, false, false, false);
        let mut raw_sc = egui::Vec2::ZERO;
        let mut last_unit = None;
        let mut had_w = false;
        let mut ptr_moves = 0;
        for e in &i.raw.events {
            match e {
                egui::Event::PointerMoved(_) => ptr_moves += 1,
                egui::Event::MouseWheel { unit, delta, phase, modifiers } => {
                    had_w = true;
                    last_unit = Some(*unit);
                    if modifiers.shift {
                        w_shift = true;
                    }
                    if modifiers.ctrl || modifiers.command {
                        w_ctrl = true;
                    }
                    raw_sc += *delta;
                    match phase {
                        egui::TouchPhase::Start => started = true,
                        egui::TouchPhase::End | egui::TouchPhase::Cancel => ended = true,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        (started, ended, w_shift, w_ctrl, raw_sc, last_unit, had_w, ptr_moves)
    });
    let has_raw_wheel = raw_scroll != egui::Vec2::ZERO;
    let trackpad_delta = if has_raw_wheel { raw_scroll } else { scroll };
    let is_shift = mods.shift || wheel_shift;
    let is_ctrl = mods.ctrl || mods.command || wheel_ctrl;

    // Pointer diagnostics before gesture starts
    if pointer_motion_count > 0 {
        app.canvas.pointer_motion_count_before_gesture += pointer_motion_count;
        app.canvas.last_pointer_move_time = Some(std::time::Instant::now());
    }

    if app.options.nav_device == crate::options::NavDevice::Auto && had_wheel {
        // Under Auto:
        // 1) Point deltas (Wayland/macOS/Windows trackpad) pan/orbit.
        // 2) Any touch lifecycle phase (Start/End/Cancel) identifies a touch surface.
        // 3) Simultaneous 2-axis deltas identify a 2D trackpad swipe.
        // 4) When Shift is held, notched mouse wheels don't zoom in CAD anyway;
        //    treating Shift+scroll as orbit ensures 3D orbit works seamlessly across all backends.
        // 5) When Ctrl is held on trackpad, it triggers trackpad zoom.
        app.canvas.scroll_pans = scroll_unit_opt == Some(egui::MouseWheelUnit::Point)
            || touch_started
            || touch_ended
            || (raw_scroll.x.abs() > 0.01 && raw_scroll.y.abs() > 0.01)
            || is_shift
            || (is_ctrl && (touch_started || touch_ended || scroll_unit_opt == Some(egui::MouseWheelUnit::Point)));
    }

    if touch_ended {
        // If fingers lifted while panning (not orbiting), mark trailing inertia as pan
        app.canvas.pan_inertia = !app.canvas.orbit_gesture_active;
        app.canvas.orbit_gesture_active = false;
    } else if touch_started || !has_raw_wheel {
        app.canvas.pan_inertia = false;
    }
    if trackpad_delta == egui::Vec2::ZERO {
        app.canvas.orbit_gesture_active = false;
    }

    let opts = ui.ctx().options(|o| o.input_options);
    // Native pinch detection: strictly real pinch (Touch/Zoom events), not egui's Ctrl+wheel synthesis
    let zoom_pinch = ui.input(|i| {
        if let Some(touch) = i.multi_touch() {
            return touch.zoom_delta;
        }
        let pinch: f32 = i
            .raw
            .events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Zoom(factor) => Some(*factor),
                _ => None,
            })
            .product();
        if pinch.is_finite() && pinch > 0.0 { pinch } else { 1.0 }
    });
    let is_pinching = (zoom_pinch - 1.0).abs() > 1e-4;

    let mut chosen_action = "none";
    let mut action_reason = "idle";

    // Diagnostic logging for Pinch start / progress / end
    if is_pinching {
        if !app.canvas.pinch_diag_active {
            app.canvas.pinch_diag_active = true;
            let now = std::time::Instant::now();
            app.canvas.pinch_diag_start = Some(now);
            let time_since_pointer_ms = app.canvas.last_pointer_move_time.map(|t| now.duration_since(t).as_millis()).unwrap_or(0);
            let msg = format!(
                "[PINCH_DIAG] START | dt_since_last_ptr_move={}ms ptr_events_before={} inside={} on_menu={}",
                time_since_pointer_ms, app.canvas.pointer_motion_count_before_gesture, inside, on_menu
            );
            log::info!(target: "cadcraft_ui_egui::pinch", "{msg}");
            if std::env::var_os("CADCRAFT_NAV_DEBUG").is_some() || std::env::var_os("CADCRAFT_DEBUG").is_some() {
                eprintln!("{msg}");
            }
            app.canvas.pointer_motion_count_before_gesture = 0;
        }
    } else if app.canvas.pinch_diag_active {
        app.canvas.pinch_diag_active = false;
        let duration_ms = app.canvas.pinch_diag_start.map(|t| std::time::Instant::now().duration_since(t).as_millis()).unwrap_or(0);
        let msg = format!("[PINCH_DIAG] END | duration={}ms", duration_ms);
        log::info!(target: "cadcraft_ui_egui::pinch", "{msg}");
        if std::env::var_os("CADCRAFT_NAV_DEBUG").is_some() || std::env::var_os("CADCRAFT_DEBUG").is_some() {
            eprintln!("{msg}");
        }
    }

    if is_pinching {
        if inside && !on_menu {
            if let Some(hp) = hover_pos {
                let c = rect.center();
                let q = Vec2::new(f64::from(hp.x - c.x) / scale, -f64::from(hp.y - c.y) / scale);
                let _ = app.session.zoom_about_camera(f64::from(zoom_pinch), q);
                chosen_action = "zoom";
                action_reason = "pinch_gesture";
            }
        } else {
            chosen_action = "ignored";
            action_reason = if !inside { "pinch_outside_canvas" } else { "pinch_blocked_on_menu" };
        }
    } else if app.canvas.scroll_pans && trackpad_delta != egui::Vec2::ZERO {
        if inside && !on_menu {
            // Priority arbitration when both Ctrl and Shift are held:
            // Shift takes precedence for 3D Orbit so an accidental Ctrl doesn't block orbit.
            // When Ctrl alone is held (without Shift): reliable trackpad 2-finger zoom anchored at cursor.
            if is_shift {
                let can_orbit = !app.canvas.pan_inertia;
                let is_orbit = app.canvas.orbit_gesture_active || can_orbit;
                if is_orbit {
                    if !app.canvas.orbit_gesture_active {
                        app.session.begin_orbit();
                        app.canvas.orbit_gesture_active = true;
                    }
                    let _ = app.session.orbit_step(f64::from(trackpad_delta.x), f64::from(trackpad_delta.y));
                    chosen_action = "orbit";
                    action_reason = if mods.shift { "shift_key_orbit" } else { "wheel_shift_orbit" };
                }
            } else if is_ctrl {
                // Ctrl + 2-finger scroll = continuous smooth zoom anchored at cursor.
                // Releasing Ctrl mid-gesture seamlessly drops back to panning without jumps.
                app.canvas.orbit_gesture_active = false;
                if let Some(hp) = hover_pos {
                    let factor = (-f64::from(trackpad_delta.y) * 0.005).exp();
                    let c = rect.center();
                    let q = Vec2::new(f64::from(hp.x - c.x) / scale, -f64::from(hp.y - c.y) / scale);
                    let _ = app.session.zoom_about_camera(factor, q);
                    chosen_action = "zoom";
                    action_reason = "ctrl_trackpad_scroll_zoom";
                }
            } else {
                if app.canvas.orbit_gesture_active {
                    // If user releases Shift mid-gesture, smoothly switch back to pan without residual orbit
                    app.canvas.orbit_gesture_active = false;
                }
                let _ = app.session.pan_step(f64::from(trackpad_delta.x), f64::from(trackpad_delta.y), scale);
                chosen_action = "pan";
                action_reason = match app.options.nav_device {
                    crate::options::NavDevice::Trackpad => "nav_device_trackpad_pan",
                    crate::options::NavDevice::Auto if scroll_unit_opt == Some(egui::MouseWheelUnit::Point) => "auto_point_unit_pan",
                    crate::options::NavDevice::Auto if touch_started || touch_ended => "auto_touch_phase_pan",
                    crate::options::NavDevice::Auto if raw_scroll.x.abs() > 0.01 && raw_scroll.y.abs() > 0.01 => "auto_2axis_delta_pan",
                    _ => "scroll_pans_fallback",
                };
            }
        } else {
            chosen_action = "ignored";
            action_reason = if !inside { "scroll_outside_canvas" } else { "scroll_blocked_on_menu" };
        }
    } else if trackpad_delta == egui::Vec2::ZERO || is_pinching {
        app.canvas.orbit_gesture_active = false;
    }

    let wheel = ui.input(|i| wheel_zoom_points(&i.raw.events, &opts, rect.height()));
    if chosen_action == "none" && !app.canvas.scroll_pans && wheel != 0.0 {
        if inside && !on_menu {
            if let Some(hp) = hover_pos {
                // Zoom with the mouse wheel about the cursor, each notch at once.
                let f = app.session.wheel_zoom_factor(f64::from(wheel));
                let c = rect.center();
                let q = Vec2::new(f64::from(hp.x - c.x) / scale, -f64::from(hp.y - c.y) / scale);
                let _ = app.session.zoom_about_camera(f, q);
                chosen_action = "zoom";
                action_reason = "mouse_wheel_notch";
            }
        } else {
            chosen_action = "ignored";
            action_reason = if !inside { "wheel_outside_canvas" } else { "wheel_blocked_on_menu" };
        }
    }

    // Concise per-gesture diagnostic logging (actionable, deduplicated, throttle-capped)
    if had_wheel || is_pinching {
        let backend = if uses_x11_backend() { "x11" } else { "wayland" };
        let dev_str = app.options.nav_device.as_str();
        let ev_str = if is_pinching { "Pinch" } else { "MouseWheel" };
        let unit_str = match scroll_unit_opt {
            Some(egui::MouseWheelUnit::Point) => "Point",
            Some(egui::MouseWheelUnit::Line) => "Line",
            Some(egui::MouseWheelUnit::Page) => "Page",
            None => "None",
        };
        let delta = if is_pinching { egui::vec2(zoom_pinch, 0.0) } else { trackpad_delta };
        let cam = app.session.camera();

        let now = std::time::Instant::now();
        let should_log = touch_started
            || touch_ended
            || app.canvas.last_diag_action != Some(chosen_action)
            || app.canvas.last_diag_time.is_none_or(|t| now.duration_since(t).as_millis() >= 250);

        if should_log {
            app.canvas.last_diag_time = Some(now);
            app.canvas.last_diag_action = Some(chosen_action);
            let msg = format!(
                "[NAV_DIAG] backend={backend} dev={dev_str} ev={ev_str} unit={unit_str} delta=({:.1},{:.1}) shift={is_shift} ctrl={is_ctrl} inside={inside} on_menu={on_menu} action={chosen_action} reason=\"{action_reason}\" target=[{:.2},{:.2},{:.2}] az={:.1}° el={:.1}° h={:.1}",
                delta.x,
                delta.y,
                cam.target.x,
                cam.target.y,
                cam.target.z,
                cam.azimuth.to_degrees(),
                cam.elevation.to_degrees(),
                cam.height
            );
            log::info!(target: "cadcraft_ui_egui::nav", "{msg}");
            if std::env::var_os("CADCRAFT_NAV_DEBUG").is_some() || std::env::var_os("CADCRAFT_DEBUG").is_some() {
                eprintln!("{msg}");
            }
        }
    }
    let escape_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape));
    if escape_pressed {
        crate::debug_cursor::trace_escape(ui.ctx(), "canvas::nav_check", "Escape detected during nav check");
    }
    let middle_pressed = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Middle));
    let primary_down = ui.input(|i| i.pointer.primary_down());
    let primary_drag_started = resp.drag_started_by(egui::PointerButton::Primary) && app.session.orbit_active();
    let focused = ui.input(|i| i.focused);
    crate::debug_cursor::trace_focus(ui.ctx(), ui.ctx().egui_wants_keyboard_input(), focused);

    if let Some(vnav) = app.canvas.virtual_nav {
        let button_held = middle_down || (app.session.orbit_active() && primary_down);
        let viewport_ok = vnav.doc_uid == doc_uid && vnav.viewport_rect == rect && rect.width() >= 10.0 && rect.height() >= 10.0;
        if !focused || escape_pressed || !button_held || !viewport_ok {
            let reason = if !focused {
                "lost_focus"
            } else if escape_pressed {
                "escape_pressed"
            } else if !button_held {
                "button_released"
            } else if !viewport_ok {
                "viewport_invalid"
            } else {
                "other"
            };
            crate::debug_cursor::trace_vnav_release(ui.ctx(), reason);
            release_virtual_nav_mode(ui.ctx(), &mut app.canvas, !focused);
        }
    }

    let start_gesture = app.canvas.virtual_nav.is_none()
        && focused
        && !escape_pressed
        && rect.width() >= 10.0
        && rect.height() >= 10.0
        && ((middle_down && middle_pressed && inside) || (app.session.orbit_active() && primary_drag_started && primary_down));

    if start_gesture {
        let is_orbit = mods.shift || app.session.orbit_active();
        if is_orbit {
            app.session.begin_orbit();
        }
        let hp = hover_pos.unwrap_or_else(|| rect.center());
        let margin = egui::vec2((rect.width() * 0.25).min(16.0), (rect.height() * 0.25).min(16.0));
        let anchor_pos = rect.shrink2(margin).clamp(hp);
        app.canvas.virtual_nav = Some(VirtualNavState { is_orbit, virtual_pos: hp, anchor_pos, viewport_rect: rect, doc_uid, using_relative: false });
        app.canvas.pan_last = Some(hp);
        crate::debug_cursor::trace_vnav_start(ui.ctx(), is_orbit, anchor_pos, hp);
        crate::debug_cursor::trace_local_cursor_req(ui.ctx(), "canvas::nav_start", egui::CursorIcon::None);
        crate::debug_cursor::trace_cursor_visible_req(ui.ctx(), "canvas::nav_start", false);
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::CursorVisible(false));
        if !uses_x11_backend() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::CursorGrab(egui::viewport::CursorGrab::Locked));
        }
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::CursorPosition(anchor_pos));
    }

    if let Some(vnav) = &mut app.canvas.virtual_nav {
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);

        let (raw_mouse_delta, had_mouse_moved) = ui.input(|i| {
            let mut delta = egui::Vec2::ZERO;
            let mut had = false;
            for ev in &i.raw.events {
                if let egui::Event::MouseMoved(d) = ev {
                    delta += *d;
                    had = true;
                }
            }
            (delta, had)
        });

        if had_mouse_moved && !vnav.using_relative {
            vnav.using_relative = true;
            app.canvas.pan_last = None;
        }

        if had_mouse_moved {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::CursorPosition(vnav.anchor_pos));
        }

        let delta_points = if vnav.using_relative {
            if had_mouse_moved {
                let ppp = ui.ctx().pixels_per_point();
                raw_mouse_delta / ppp.max(0.1)
            } else {
                egui::Vec2::ZERO
            }
        } else if let (Some(hp), Some(last)) = (hover_pos, app.canvas.pan_last) {
            hp - last
        } else {
            resp.drag_delta()
        };

        let new_pos = vnav.virtual_pos + delta_points;
        vnav.virtual_pos = wrap_virtual_cursor_pos(new_pos, vnav.viewport_rect);

        if vnav.is_orbit {
            let _ = app.session.orbit_step(f64::from(delta_points.x), f64::from(delta_points.y));
        } else {
            let _ = app.session.pan_step(f64::from(delta_points.x), f64::from(delta_points.y), scale);
        }

        if !vnav.using_relative
            && let Some(hp) = hover_pos
        {
            app.canvas.pan_last = Some(hp);
        }
    }
    if dbl_middle && inside {
        let _ = app.session.zoom_extents();
    }
    // ZOOM Realtime: dragging up zooms in, down zooms out.
    if resp.dragged_by(egui::PointerButton::Primary) && app.session.realtime_zoom_active() {
        let _ = app.session.realtime_zoom(f64::from(resp.drag_delta().y));
    }
    // A click in another tile makes it current (or answers -VPORTS Join's prompts).
    if pressed_primary
        && let Some(hp) = hover_pos
        && !rect.contains(hp)
        && let Some(i) = tiles.iter().position(|(r, _)| r.contains(hp))
    {
        if let Err(e) = app.session.click_tile(i) {
            app.session.echo(e.to_string());
        }
        ui.ctx().request_repaint();
        return;
    }
    // Re-read the view after navigation.
    let (view, camera) = app
        .session
        .state()
        .map(|s| {
            let cam = app.session.preview_camera().unwrap_or_else(|| app.session.camera());
            (s.view(), if matches!(s.space, cadcraft_doc::Space::Paper(_)) && s.mspace.is_none() { None } else { Some(cam) })
        })
        .unwrap_or((view, camera));
    let scale = f64::from(rect.height()) / view.height.max(1e-12);
    let xf = Xf { rect, center: view.center, scale, camera };
    app.canvas.xf = Some(xf);
    // The paper (display) transform; equal to `xf` except inside an MSPACE viewport.
    let (xf_paper, active_vp) = match app.session.state() {
        Ok(st) => {
            let pv = st.paper_view();
            let xp = Xf { rect, center: pv.center, scale: f64::from(rect.height()) / pv.height.max(1e-12), camera: None };
            (if st.mspace.is_some() { xp } else { xf }, st.active_viewport().map(|(_, v)| v))
        }
        Err(_) => (xf, None),
    };
    // A clipped active viewport's outline (picks and its heavy border follow it).
    let active_clip = app.session.state().ok().and_then(|st| st.active_viewport().and_then(|(h, v)| cadcraft_render::viewport_clip(&st.doc, h, &v)));
    // Double-click text to edit it, as in AutoCAD: TEXTEDIT with that object already picked.
    if inside
        && dbl_primary
        && app.session.running.is_none()
        && let Some(hp) = hover_pos
        && edit_text_at(app, xf.to_world(hp))
    {
        return;
    }

    // Double-click a viewport to work inside it; double-click the sheet outside it to return.
    if inside
        && dbl_primary
        && !app.session.prompting()
        && matches!(app.session.layout_space(), cadcraft_doc::Space::Paper(_))
        && let Some(hp) = hover_pos
    {
        let pp = xf_paper.to_world(hp);
        let in_rect = |v: &cadcraft_doc::Viewport| (pp.x - v.center.x).abs() <= v.width / 2.0 && (pp.y - v.center.y).abs() <= v.height / 2.0;
        let in_active = active_vp.as_ref().is_some_and(|v| active_clip.as_ref().map_or(in_rect(v), |c| c.contains(pp)));
        if !in_active {
            app.canvas.hot_grips.clear();
            app.session.pending_window = None;
            app.canvas.drag_window = false;
            if app.run("mspace", serde_json::json!({"at": [pp.x, pp.y]})).is_err() && active_vp.is_some() {
                let _ = app.run("pspace", serde_json::json!({}));
            }
            app.session.pending_window = None;
            app.canvas.drag_window = false;
            app.canvas.list = None;
            return;
        }
    }

    // Double-click a hatch (no command running) to edit it in the Hatch Edit dialog. The click is
    // used up: it must not also start a grip edit on the hatch's centre grip below.
    let mut hatch_dialog = false;
    if inside
        && dbl_primary
        && app.session.running.is_none()
        && let Some(hp) = hover_pos
        && let Some(h) = hatch_at(app, &xf, hp)
    {
        app.session.set_selection(vec![h]);
        crate::hatchdlg::open_edit(app);
        hatch_dialog = true;
    }

    let prompt = app.session.current_prompt();

    // While a command asks for a point, every click places one, however fast the drafting (#815).
    // egui drops a click whose button comes up a few pixels from where it went down (a drag to it),
    // and eframe hands a slow frame's clicks over together, which egui reports as one.
    let point_prompt = prompt.as_ref().is_some_and(cadcraft_engine::pointmod::accepts)
        && app.session.pending_window.is_none()
        && !app.session.realtime_zoom_active();
    let pressed_primary = pressed_primary || (!popup_blocked && point_prompt && resp.drag_stopped_by(egui::PointerButton::Primary));
    if point_prompt && inside && pressed_primary && !middle_down && app.cmd.options.is_none() && app.cmd.buffer.is_empty() {
        let releases: Vec<egui::Pos2> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, .. } => Some(*pos),
                    _ => None,
                })
                .collect()
        });
        // The last one is placed below, at the cursor, like any click.
        if let Some((_, earlier)) = releases.split_last() {
            for pos in earlier.iter().filter(|p| rect.contains(**p)) {
                if !app.session.prompting() {
                    break;
                }
                let loop_prompt = app.session.current_prompt();
                if !loop_prompt.as_ref().is_some_and(cadcraft_engine::pointmod::accepts) {
                    break;
                }
                if loop_prompt.as_ref().is_some_and(|p| p.picks_entity_point) {
                    if let Err(error) = screen_entity_point(app, &xf, *pos).and_then(|input| app.session.input(input)) {
                        app.session.echo(error.to_string());
                    }
                    continue;
                }
                let loop_base = loop_prompt.as_ref().and_then(|p| p.base);
                let loop_dyn_frame = crate::cmdline::dyn_frame(app);
                let Some((_, pt3)) = resolve_effective_point(app, *pos, &xf, ui.ctx(), loop_base, loop_dyn_frame) else {
                    continue;
                };
                let result = submit_canvas_point(app, pt3);
                match result {
                    Ok(_) => {
                        app.canvas.active_axis_3d = None;
                        app.canvas.axis_track_z_zero = false;
                    }
                    Err(e) => app.session.echo(e.to_string()),
                }
            }
        }
    }

    let prompt = app.session.current_prompt();
    let prompt_base = prompt.as_ref().and_then(|p| p.base);
    let prompt_base3 = prompt.as_ref().and_then(|p| p.base3);

    let plane = app.session.drawing_plane();
    let plane_offset = app.session.drawing_plane_offset_for(prompt_base3);
    let raw_world = hover_pos.filter(|_| inside).map(|p| xf.to_world(p));
    let dyn_frame = crate::cmdline::dyn_frame(app);
    if raw_world.is_some() {
        let point = resolve_effective_point(app, hover_pos.unwrap_or(pos2(0.0, 0.0)), &xf, ui.ctx(), prompt_base, dyn_frame);
        store_cursor_resolution(app, point);
    } else {
        store_cursor_resolution(app, None);
        app.canvas.parallel_plane_warning = false;
    }

    // A click on the Dynamic Input options menu picks the keyword; elsewhere it closes the menu.
    let mut picked = false;
    if pressed_primary && app.cmd.options.is_some() {
        match hover_pos.and_then(|h| app.cmd.option_at(h)) {
            Some(k) => {
                crate::cmdline::pick_option(app, k);
                picked = true;
            }
            None => app.cmd.options = None,
        }
    }
    // A double-click with no command running (on a layout viewport, say) leaves no selection
    // window behind; while a command asks for points, every click still counts (#815).
    let idle_dbl = dbl_primary && app.session.running.is_none();
    if idle_dbl {
        app.session.pending_window = None;
        app.canvas.drag_window = false;
    }
    let pressed_primary =
        pressed_primary && !app.session.in_script && !app.canvas.height_adjust && !offset_adjust_confirmed && !picked && !hatch_dialog && !idle_dbl;
    let pressed_secondary = pressed_secondary && !app.session.in_script;
    if app.session.in_script {
        app.canvas.selection_window = None;
        app.canvas.drag_window = false;
    }
    let key: CycleKey = (
        app.session.running.as_ref().map(|r| r.id.clone()),
        app.session.current_prompt().map(|p| p.message),
        app.session.state().map_or(0, |st| st.uid),
        app.session.state().map_or(0, |st| st.revision),
        xf.center,
        xf.scale,
        xf.camera,
    );
    if app.canvas.cycle_key.as_ref() != Some(&key) {
        app.canvas.cycle = None;
        app.canvas.hover_cycle = None;
        app.canvas.hover = None;
        app.canvas.hover_at = None;
        app.canvas.cycle_key = Some(key);
    }
    if app.canvas.selection_window.is_some() && (!app.session.click_picks() || app.session.pending_window.is_some()) {
        app.canvas.selection_window = None;
        app.canvas.drag_window = false;
    }
    let picks_entity_point = app.session.current_prompt().is_some_and(|p| p.picks_entity_point);
    let cycled = pressed_primary
        && !picks_entity_point
        && !middle_down
        && app.canvas.selection_window.is_none()
        && cycle_click(app, &xf, hover_pos, raw_world.filter(|_| inside), mods.shift);
    let mut screen_selection_handled = false;
    if pressed_primary && !middle_down && picks_entity_point {
        // A later pointer move in the frame updates hover independently of this click.
        let release = ui.input(|i| {
            i.events.iter().rev().find_map(|event| match event {
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, .. } => Some(*pos),
                _ => None,
            })
        });
        if let Some(at) = release.filter(|&at| {
            !popup_blocked
                && rect.contains(at)
                && ui.ctx().layer_id_at(at) == Some(ui.layer_id())
                && !crate::viewcube::Layout::blocks_canvas_pointer(rect, at)
        }) && let Err(error) = screen_entity_point(app, &xf, at).and_then(|input| app.session.input(input))
        {
            app.session.echo(error.to_string());
        }
        screen_selection_handled = true;
    }
    if inside && pressed_primary && !middle_down && !cycled && app.session.click_picks() && app.session.pending_window.is_none() {
        if let Some(window) = app.canvas.selection_window.take() {
            if let Some(end) = hover_pos {
                let handles = screen_window_selection(app, &xf, window.anchor, end);
                if let Err(error) = app.session.select_window_handles(handles, mods.shift) {
                    app.session.echo(error.to_string());
                }
            }
            screen_selection_handled = true;
        } else if let Some(at) = hover_pos {
            if !app.session.prompting()
                && let Some(grip) = crate::dyngrips::at(app, &xf, Some(at))
            {
                crate::dyngrips::click(app, grip);
            } else if !app.session.prompting()
                && let Some(grip) = grip_at(app, &xf, Some(at))
            {
                click_grip(app, grip, mods.shift);
            } else if let Some(handle) = screen_projected_pick_at(app, &xf, at) {
                if let Err(error) = app.session.pick_cycled(handle, mods.shift) {
                    app.session.echo(error.to_string());
                }
            } else {
                app.canvas.selection_window = Some(SelectionWindow { anchor: at });
            }
            screen_selection_handled = true;
        }
    }
    // Clicks.
    if !screen_selection_handled
        && inside
        && pressed_primary
        && !middle_down
        && !cycled
        && let Some(p) = app.canvas.cursor
    {
        if app.session.prompting() {
            // Ctrl held while picking the point of a grip edit makes copies (the Copy option).
            if mods.ctrl && app.session.running.as_ref().is_some_and(|r| r.id.starts_with("grip")) {
                let _ = app.session.input(Input::Keyword("Copy".into()));
            }
            // Clicking places the point; a value typed into the Dynamic Input boxes is used up.
            if let Some(f) = dyn_frame
                && crate::dyninput::parse(&app.cmd.buffer, &f).is_some()
            {
                app.cmd.buffer.clear();
            }
            let spatial_pick = if app.session.click_picks() { hover_pos.and_then(|hp| spatial_line_pick_at(app, &xf, hp)) } else { None };
            // Preserve a snap's viewport origin for DIST, and its deferred curve where needed.
            let result = if let Some(handle) = spatial_pick {
                app.session.pick_cycled(handle, false)
            } else {
                let pt3 = app.canvas.cursor3.unwrap_or_else(|| point_on_plane(p, plane, plane_offset));
                submit_canvas_point(app, pt3)
            };

            match result {
                Ok(_) => {
                    app.canvas.active_axis_3d = None;
                    app.canvas.axis_track_z_zero = false;
                }
                Err(e) => app.session.echo(e.to_string()),
            }
        } else if let Some(g) = crate::dyngrips::at(app, &xf, hover_pos) {
            crate::dyngrips::click(app, g);
        } else if let Some(g) = grip_at(app, &xf, hover_pos) {
            click_grip(app, g, mods.shift);
        } else if app.session.click_picks()
            && let Some(h) = hover_pos.and_then(|hp| spatial_line_pick_at(app, &xf, hp))
        {
            if let Err(e) = app.session.pick_cycled(h, mods.shift) {
                app.session.echo(e.to_string());
            }
        } else if let Err(e) = app.session.idle_click(raw_world.unwrap_or(p), mods.shift) {
            app.session.echo(e.to_string());
        }
    }
    // Press-and-drag selection window (PICKDRAG = 2; click-click still works): a drag
    // that starts while objects are being selected opens a window where the button went down,
    // and letting go closes it. Drags on grips and drags while drawing are left alone.
    if !app.session.settings.pickdrag {
        app.canvas.drag_window = false;
    }
    if app.session.settings.pickdrag
        && resp.drag_started_by(egui::PointerButton::Primary)
        && !middle_down
        && app.canvas.cycle.is_none()
        && app.session.pending_window.is_none()
        && app.canvas.selection_window.is_none()
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        && rect.contains(origin)
        && grip_at(app, &xf, Some(origin)).is_none()
        && crate::dyngrips::at(app, &xf, Some(origin)).is_none()
    {
        app.canvas.drag_window = app.session.click_picks();
        if app.canvas.drag_window {
            app.canvas.selection_window = Some(SelectionWindow { anchor: origin });
        }
    }
    if app.canvas.drag_window && resp.drag_stopped_by(egui::PointerButton::Primary) {
        app.canvas.drag_window = false;
        if let Some(window) = app.canvas.selection_window.take()
            && let Some(end) = ui.input(|i| i.pointer.interact_pos())
            && app.session.click_picks()
        {
            let handles = screen_window_selection(app, &xf, window.anchor, end);
            if let Err(error) = app.session.select_window_handles(handles, mods.shift) {
                app.session.echo(error.to_string());
            }
        }
    }
    // Right-click acts as Enter while a command runs (the classic CAD default; held, it opens the
    // command menu); otherwise it opens the shortcut menu (Repeat, Clipboard, …).
    // Shift/Ctrl+right-click opens the object snap menu.
    let idle = !app.session.prompting();
    let over_ucs_icon = hover_pos.is_some_and(|p| crate::viewcube::ucs_blocks_pointer(app, rect, p));
    if inside && pressed_secondary && !over_ucs_icon {
        app.canvas.snap_menu = mods.shift || mods.ctrl;
    }
    let command_menu_open = egui::Popup::is_id_open(ui.ctx(), egui::Id::new("cc_command_menu"));
    let right_click_inside = inside || (command_menu_open && canvas_hit && pressed_secondary && !mods.shift && !mods.ctrl);
    if !over_ucs_icon && crate::context_menu::in_command(app, ui, right_click_inside, pressed_secondary) {
        app.confirm_desktop_command();
    }
    // Right-click on a grip with options (polyline vertex, line end…) opens the grip menu.
    if inside && pressed_secondary && idle && !app.canvas.snap_menu && !over_ucs_icon {
        app.canvas.grip_menu = grip_at(app, &xf, hover_pos).filter(|g| !grip_options(app, *g).is_empty());
    }
    crate::dyngrips::menu(app, ui.ctx(), &xf);
    if !over_ucs_icon {
        if idle && !app.canvas.snap_menu && app.canvas.grip_menu.is_some() {
            grip_menu(app, &resp);
        } else if idle || app.canvas.snap_menu {
            crate::context_menu::show(app, &resp);
        }
    }

    // Hover highlight (throttled to cursor movement).
    // The cursor picks objects (pick box, rollover highlight): "Select objects" and single-object
    // prompts, or no command with PICKFIRST on; SELECTIONPREVIEW says in which of those it shows.
    app.session.cursor_entity_point = if inside && app.session.current_prompt().is_some_and(|p| p.picks_entity_point) {
        hover_pos.and_then(|at| match screen_entity_point(app, &xf, at).ok()? {
            Input::EntityPoint { handle: Some(handle), point, point3 } => Some((handle, point, point3)),
            _ => None,
        })
    } else {
        None
    };
    let selecting = app.session.previews_selection();
    if inside && selecting && app.session.pending_window.is_none() {
        if hover_pos != app.canvas.hover_at
            && let (Some(w), Ok(st)) = (raw_world, app.session.state())
        {
            let filter = app.session.settings.previewfilter;
            // Seen from the side, what a click picks is not above the cursor's point on z = 0.
            let under = if xf.camera.as_ref().is_some_and(|camera| !camera.is_plan()) {
                hover_pos.and_then(|hp| screen_projected_pick_at(app, &xf, hp))
            } else {
                hover_pos
                    .and_then(|hp| spatial_line_pick_at(app, &xf, hp))
                    .or_else(|| cadcraft_engine::select::pick(&st.doc, &st.edit_space(), w, app.session.settings.pickbox.max(1.0) * 1.5 / scale))
            };
            app.canvas.hover = under.filter(|h| st.doc.entity(*h).is_none_or(|e| !cadcraft_engine::select::preview_filtered(&st.doc, e, filter)));
            app.canvas.hover_at = hover_pos;
        }
    } else {
        app.canvas.hover = None;
        app.canvas.hover_at = None;
    }
    // The open selection cycling list highlights the object of the row under the pointer.
    if app.canvas.cycle.is_some() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.canvas.cycle = None;
    }
    if let Some(c) = &app.canvas.cycle {
        app.canvas.hover = hover_pos.and_then(|hp| c.row_at(hp));
        app.canvas.hover_at = None;
    }
    shift_space_cycle(app, ui, hover_pos.filter(|_| inside), raw_world);
    if inside && hover_pos != app.canvas.cycle_badge_at {
        app.canvas.cycle_badge = raw_world.is_some_and(|w| app.session.cycling_badge(w));
        app.canvas.cycle_badge_at = hover_pos;
    } else if !inside {
        app.canvas.cycle_badge = false;
        app.canvas.cycle_badge_at = None;
    }

    // ---------- paint ----------
    painter.rect_filled(rect, 0.0, t.canvas);
    let t0 = crate::now_ms();
    let mut views = vec![(xf_paper.world_bounds(), 1.0 / xf_paper.scale)];
    views.extend(tiles.iter().filter(|(r, tile)| !tile.active && r.width() >= 1.0 && r.height() >= 1.0).map(|(r, tile)| {
        let xf = tile_xf(*r, tile);
        (xf.world_bounds(), 1.0 / xf.scale)
    }));
    ensure_list(app, &xf_paper, &views, ui.ctx());
    let sheet = app.canvas.list.as_ref().and_then(|l| l.sheet);
    let surround = Color32::from_rgb(0x50, 0x57, 0x63);
    let (bg, paper_rect) = match sheet {
        Some(sh) => {
            // Paper space: grey surround, the sheet with a shadow, the printable area dashed.
            painter.rect_filled(rect, 0.0, surround);
            let a = xf_paper.to_screen(Vec2::new(0.0, sh.size.y));
            let b = xf_paper.to_screen(Vec2::new(sh.size.x, 0.0));
            let paper = Rect::from_two_pos(a, b);
            painter.rect_filled(paper.translate(vec2(5.0, 5.0)), 0.0, Color32::from_black_alpha(110));
            painter.rect_filled(paper, 0.0, t.paper);
            let pa = Rect::from_two_pos(
                xf_paper.to_screen(Vec2::new(sh.printable.min.x, sh.printable.max.y)),
                xf_paper.to_screen(Vec2::new(sh.printable.max.x, sh.printable.min.y)),
            );
            let pts = [pa.left_top(), pa.right_top(), pa.right_bottom(), pa.left_bottom(), pa.left_top()];
            painter.extend(Shape::dashed_line(&pts, Stroke::new(1.0, Color32::from_gray(150)), 4.0, 4.0));
            (Rgb(t.paper.r(), t.paper.g(), t.paper.b()), Some(paper))
        }
        None => {
            blockedit::wash(app, &painter, rect);
            draw_grid(app, &painter, &xf);
            (Rgb(t.canvas.r(), t.canvas.g(), t.canvas.b()), None)
        }
    };
    let sel = app.session.selection();
    // How the object under the cursor and the selected ones are highlighted (PREVIEWEFFECT,
    // HIGHLIGHT, SELECTIONEFFECT); with HIGHLIGHT off only their grips show.
    let (preview_look, selection_look) = (Look::preview(&app.session.settings), Look::selection(&app.session.settings));
    // The active viewport's contents, drawn apart from the layout's list, under its own objects.
    // `masked`: its outline is in the stencil buffer this frame.
    let mut masked = false;
    if let Some(f) = ensure_vp_content(app, &xf_paper, ui.ctx()) {
        let gpu = app.canvas.gpu.is_some();
        let clipped = painter.with_clip_rect(f.on_screen.intersect(rect));
        draw_vp_content(&mut app.canvas.vp, gpu, &clipped, &f, &xf_paper, bg, app.session.settings.lwdisplay);
        masked = gpu && f.outline.is_some();
    }
    if app.canvas.gpu.is_some() {
        draw_list_gpu(&mut app.canvas, &painter, &xf_paper, bg, app.session.settings.lwdisplay);
        draw_spatial_gpu(&mut app.canvas, &app.session, &painter, &xf);
    } else {
        if let Some(list) = &app.canvas.list {
            draw_list(&painter, &xf_paper, list, bg, app.session.settings.lwdisplay);
        }
        draw_spatial_lines(app, &painter, &xf);
    }
    if let Some(vp) = &active_vp {
        // The active viewport: a heavy border, highlights in model units clipped to it.
        let r = Rect::from_two_pos(
            xf_paper.to_screen(Vec2::new(vp.center.x - vp.width / 2.0, vp.center.y + vp.height / 2.0)),
            xf_paper.to_screen(Vec2::new(vp.center.x + vp.width / 2.0, vp.center.y - vp.height / 2.0)),
        );
        let heavy = Stroke::new(3.0, Color32::from_rgb(0x2a, 0x2a, 0x2a));
        match &active_clip {
            Some(c) => {
                let mut pts: Vec<egui::Pos2> = c.polygon().iter().map(|q| xf_paper.to_screen(*q)).collect();
                pts.extend(pts.first().copied());
                painter.add(egui::Shape::line(pts, heavy));
            }
            None => {
                painter.rect_stroke(r, 0.0, heavy, egui::StrokeKind::Middle);
            }
        }
        if let Ok(st) = app.session.state() {
            // A clipped viewport's outline bounds (its outline is masked when `masked`).
            let bounds = active_clip.as_ref().map_or(r, |c| {
                let b = c.bounds();
                Rect::from_two_pos(xf_paper.to_screen(Vec2::new(b.min.x, b.max.y)), xf_paper.to_screen(Vec2::new(b.max.x, b.min.y)))
            });
            let clipped = painter.with_clip_rect(bounds.intersect(rect));
            let c = &mut app.canvas;
            if let Some(h) = c.hover
                && !sel.contains(&h)
            {
                c.vp_hover.update(st, &[h], scale);
                let list = &c.vp_hover.list;
                draw_highlight(&clipped, &xf, list, &(0..list.prims.len()).collect::<Vec<_>>(), t.hover, preview_look);
            }
            if let Some(look) = selection_look
                && !sel.is_empty()
            {
                c.vp_sel.update(st, &sel, scale);
                let list = &c.vp_sel.list;
                let all = || (0..list.prims.len()).collect::<Vec<_>>();
                if c.gpu.is_some() {
                    // Shares the GPU highlight layer with the layout's own selection; the high bit
                    // keeps this list's generations apart from the layout list's.
                    let list_id = c.vp_sel.list_gen | 1 << 63;
                    let stencil = if masked { crate::gpu::Stencil::Inside } else { crate::gpu::Stencil::Off };
                    let hl = (&mut c.hl_key, &c.hl_slot, &mut c.hl_origin, &mut c.hl_infinite);
                    draw_highlight_gpu(&clipped, &xf, list, list_id, all, &sel, t.selection, look, hl, stencil);
                    draw_highlight(&clipped, &xf, list, &c.hl_infinite, t.selection, look);
                } else {
                    draw_highlight(&clipped, &xf, list, &all(), t.selection, look);
                }
            }
        }
    } else if let CanvasState { list: Some(list), list_gen, prim_index, hover, gpu, hl_key, hl_slot, hl_origin, hl_infinite, .. } = &mut app.canvas {
        if let Some(h) = *hover
            && !sel.contains(&h)
        {
            draw_highlight(&painter, &xf, list, &prim_index.prims(*list_gen, list, &[h]), t.hover, preview_look);
        }
        if let Some(look) = selection_look {
            if gpu.is_some() && !sel.is_empty() {
                let list_id = *list_gen;
                let hl = (hl_key, &*hl_slot, hl_origin, &mut *hl_infinite);
                draw_highlight_gpu(
                    &painter,
                    &xf,
                    list,
                    list_id,
                    || prim_index.prims(list_id, list, &sel),
                    &sel,
                    t.selection,
                    look,
                    hl,
                    crate::gpu::Stencil::Off,
                );
                draw_highlight(&painter, &xf, list, hl_infinite, t.selection, look);
            } else {
                draw_highlight(&painter, &xf, list, &prim_index.prims(*list_gen, list, &sel), t.selection, look);
            }
        }
    }
    app.canvas.draw_ms = crate::now_ms() - t0;
    compare::paint(app, ui.ctx(), &painter, &xf_paper, rect);
    blockedit::paint(app, ui.ctx(), &painter, &xf_paper, rect);
    // Constraint bars and dynamic dimensional constraints (model space, or inside a viewport).
    if sheet.is_none() || active_vp.is_some() {
        let clip = match &active_vp {
            Some(vp) => Rect::from_two_pos(
                xf_paper.to_screen(Vec2::new(vp.center.x - vp.width / 2.0, vp.center.y + vp.height / 2.0)),
                xf_paper.to_screen(Vec2::new(vp.center.x + vp.width / 2.0, vp.center.y - vp.height / 2.0)),
            )
            .intersect(rect),
            None => rect,
        };
        let p = painter.with_clip_rect(clip);
        crate::parametric::draw_overlay(app, ui, &p, &xf);
    }
    // Grips on selected objects (when idle or editing grips).
    let grip_edit = app.session.running.as_ref().is_some_and(|r| r.id.starts_with("grip"));
    if (!grip_edit && (app.canvas.grip_editing || app.session.prompting())) || sel.is_empty() {
        app.canvas.hot_grips.clear();
    }
    if !grip_edit {
        app.canvas.dyn_hot = None;
    }
    app.canvas.grip_editing = grip_edit;
    if (!app.session.prompting() || grip_edit)
        && app.session.shows_grips(sel.len())
        && let Ok(st) = app.session.state()
    {
        let gs = app.session.settings.gripsize as f32;
        for h in sel.iter().take(200) {
            if let Some(e) = st.doc.entity(*h) {
                let grips = screen_grips(&e.kind, e.common.extrusion, &xf);
                let count = grips.len();
                for (gi, sp) in grips.into_iter().enumerate() {
                    if rect.contains(sp) {
                        let r = grip_rect(&e.kind, count, gi, sp, gs);
                        let hot = app.canvas.hot_grips.contains(&(*h, gi));
                        let warm = !hot && hover_pos.is_some_and(|hp| r.expand(2.0).contains(hp));
                        painter.rect_filled(
                            r,
                            0.0,
                            if hot {
                                t.grip_hot
                            } else if warm {
                                Color32::from_rgb(0xff, 0x7f, 0x9f)
                            } else {
                                t.grip
                            },
                        );
                        painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_rgb(0x10, 0x30, 0x80)), egui::StrokeKind::Middle);
                    }
                }
            }
        }
        crate::dyngrips::draw(app, &painter, &xf, rect, hover_pos);
    }
    // Rubber band preview of the active command.
    // `xf` is the space being edited: paper space, or model space inside the active viewport.
    let drag = match (app.canvas.cursor, app.canvas.gpu.is_some()) {
        (Some(c), true) => app.session.drag(c),
        _ => None,
    };
    if let Some((drag, extra)) = drag {
        if let Ok(st) = app.session.state() {
            let serial = app.session.clipboard_source.as_ref().map_or(0, |c| c.serial);
            let transparency = app.session.settings.transparency_display;
            draw_drag_gpu(&mut app.canvas, &painter, &xf, &st.doc, &drag, (&app.session.clipboard, serial), bg, transparency);
            let planar = extra.iter().filter(|e| {
                if let cadcraft_doc::EntityKind::Line(l) = &e.kind
                    && (l.a.z != 0.0 || l.b.z != 0.0)
                {
                    let col = resolve_entity_preview_color(&st.doc, &e.common, bg);
                    painter.line_segment([xf.to_screen3(l.a), xf.to_screen3(l.b)], Stroke::new(1.0, col));
                    false
                } else {
                    true
                }
            });
            let list = rebuilt_preview(&st.doc, planar, scale);
            draw_list(&painter, &xf, &list, bg, false);
        }
    } else if let (Some(c), true) = (
        app.canvas.cursor.or_else(|| {
            app.session
                .running
                .as_ref()
                .is_some_and(|r| matches!(r.id.as_str(), "hatch" | "hatch.user" | "hatch.diag45" | "gradient" | "hatchpick"))
                .then_some(app.session.cursor)
        }),
        app.session.prompting(),
    ) {
        let ents = app.session.preview(c);
        if !ents.is_empty()
            && let Ok(st) = app.session.state()
        {
            let is_trim_pick = app.session.current_prompt().is_some_and(|p| p.suppress_hover);
            let ucs = app.session.ucs();
            let (mut dashed, normal): (Vec<_>, Vec<_>) =
                ents.iter().cloned().partition(|e| is_trim_pick && e.common.linetype.eq_ignore_ascii_case("DASHED"));
            let normal_non_axis: Vec<_> = normal
                .iter()
                .filter(|e| {
                    !matches!(
                        &e.kind,
                        cadcraft_doc::EntityKind::Line(l)
                            if ucs_axis_alignment_color(l.a, l.b, &ucs, &t).is_some()
                    )
                })
                .collect();
            if !normal_non_axis.is_empty() {
                let list = rebuilt_preview(&st.doc, normal_non_axis, scale);
                draw_list(&painter, &xf, &list, bg, false);
            }
            if !dashed.is_empty() {
                let bg_col = color32(bg);
                let fg_col = crate::theme::crosshair_color(bg_col);
                dashed.retain(|e| {
                    let ext = e.common.extrusion;
                    let points = match &e.kind {
                        cadcraft_doc::EntityKind::Line(line) if line.a.z != 0.0 || line.b.z != 0.0 => vec![line.a, line.b],
                        cadcraft_doc::EntityKind::Ellipse(el) if el.is_spatial(ext) => el.sample_points_3d(ext, 128),
                        cadcraft_doc::EntityKind::Arc(arc) if arc.center.z != 0.0 || !ext.near(Vec3::Z, 1e-6) => arc.sample_points_3d(ext, 64),
                        cadcraft_doc::EntityKind::Circle(circle) if circle.center.z != 0.0 || !ext.near(Vec3::Z, 1e-6) => {
                            let mut points = circle.sample_points_3d(ext, 64);
                            if let Some(first) = points.first().copied() {
                                points.push(first);
                            }
                            points
                        }
                        _ => return true,
                    };
                    draw_spatial_polyline(&painter, &xf, &points, Stroke::new(4.5, bg_col), false);
                    draw_spatial_polyline(&painter, &xf, &points, Stroke::new(2.0, fg_col), true);
                    false
                });
                for e in &mut dashed {
                    e.common.linetype = "Continuous".into();
                }
                let list = rebuilt_preview(&st.doc, dashed.iter(), scale);
                for prim in &list.prims {
                    let pts = list.points(prim);
                    let screen_pts: Vec<Pos2> = pts.iter().map(|q| xf.to_screen(*q)).collect();
                    if screen_pts.len() >= 2 {
                        painter.add(Shape::line(screen_pts.clone(), Stroke::new(4.5, bg_col)));
                        painter.extend(Shape::dashed_line(&screen_pts, Stroke::new(2.0, fg_col), 6.0, 4.0));
                    }
                }
            }
            for k in &ents {
                if is_trim_pick && k.common.linetype.eq_ignore_ascii_case("DASHED") {
                    continue;
                }
                let entity_col = resolve_entity_preview_color(&st.doc, &k.common, bg);
                match &k.kind {
                    cadcraft_doc::EntityKind::Line(l) => {
                        if let Some(axis_col) = ucs_axis_alignment_color(l.a, l.b, &ucs, &t) {
                            painter.line_segment([xf.to_screen3(l.a), xf.to_screen3(l.b)], Stroke::new(1.0, axis_col));
                        } else if l.a.z != 0.0 || l.b.z != 0.0 {
                            painter.line_segment([xf.to_screen3(l.a), xf.to_screen3(l.b)], Stroke::new(1.0, entity_col));
                        }
                    }
                    cadcraft_doc::EntityKind::Circle(c)
                        if c.center.z.abs() > 1e-6 || !k.common.extrusion.near(Vec3::Z, 1e-6) || !ucs.z_axis.near(Vec3::Z, 1e-6) =>
                    {
                        let ext = if !k.common.extrusion.near(Vec3::Z, 1e-6) { k.common.extrusion } else { ucs.z_axis };
                        let pts3 = c.sample_points_3d(ext, 64);
                        let screen_pts: Vec<Pos2> = pts3.into_iter().map(|p| xf.to_screen3(p)).collect();
                        if screen_pts.len() >= 2 {
                            painter.add(Shape::line(screen_pts, Stroke::new(1.0, entity_col)));
                        }
                    }
                    cadcraft_doc::EntityKind::LwPolyline(pl)
                        if pl.elevation.abs() > 1e-6 || !k.common.extrusion.near(Vec3::Z, 1e-6) || !ucs.z_axis.near(Vec3::Z, 1e-6) =>
                    {
                        let ext = if !k.common.extrusion.near(Vec3::Z, 1e-6) { k.common.extrusion } else { ucs.z_axis };
                        let pts3 = spatial_lwpolyline_path(pl, ext, 1.0 / xf.scale.max(1e-12));
                        let screen_pts: Vec<Pos2> = pts3.into_iter().map(|p| xf.to_screen3(p)).collect();
                        if screen_pts.len() >= 2 {
                            painter.add(Shape::line(screen_pts, Stroke::new(1.0, entity_col)));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    if let Some(hd) = &app.hatch_dlg
        && (app.ui.dialog.as_deref() == Some("hatch") || hd.picking.is_some())
        && (!hd.points.is_empty() || !hd.handles.is_empty())
    {
        let p = crate::hatchdlg::preview_params(&hd.fill);
        let kinds = app.session.hatch_preview_entities(&p, &hd.points, &hd.handles);
        if !kinds.is_empty()
            && let Ok(st) = app.session.state()
        {
            let common = if let Some(edit_common) = hd.edit.first().and_then(|h| st.doc.entity(*h)).map(|e| e.common.clone()) {
                Some(edit_common)
            } else {
                let layer = st.doc.header.str("HATCHCLAYER", "01 Rayados 0.18");
                app.session.annotation_preview_common(&layer, cadcraft_color::Color::Index(8)).ok()
            };
            if let Some(common) = common {
                let ents: Vec<cadcraft_doc::Entity> =
                    kinds.into_iter().map(|k| cadcraft_doc::Entity { handle: cadcraft_doc::Handle(0), common: common.clone(), kind: k }).collect();
                let list = rebuilt_preview(&st.doc, ents.iter(), scale);
                draw_list(&painter, &xf, &list, bg, false);
            }
        }
    }
    // Viewport-space selection windows stay aligned with the visible rectangle in every camera.
    if let (Some(window), Some(end)) = (app.canvas.selection_window, hover_pos.filter(|point| rect.contains(*point))) {
        let r = Rect::from_two_pos(window.anchor, end);
        let crossing = end.x < window.anchor.x;
        if let Some(fill) = selection_area_fill(&app.session.settings, crossing) {
            painter.rect_filled(r, 0.0, fill);
        }
        let stroke = Stroke::new(1.0, if crossing { t.crossing_stroke } else { t.window_stroke });
        if crossing {
            let points = vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
            painter.extend(Shape::dashed_line(&points, stroke, 5.0, 3.0));
        } else {
            painter.rect_stroke(r, 0.0, stroke, egui::StrokeKind::Middle);
        }
    }
    // Legacy engine selection windows used by typed point-collection modes and TRIM/EXTEND.
    if let (Some(pw), Some(c)) = (app.session.pending_window, raw_world.or(app.canvas.cursor)) {
        let a = xf.to_screen(pw.corner);
        let b = xf.to_screen(c);
        let r = Rect::from_two_pos(a, b);
        let crossing = pw.force_crossing || c.x < pw.corner.x;
        if let Some(fill) = selection_area_fill(&app.session.settings, crossing) {
            painter.rect_filled(r, 0.0, fill);
        }
        let st = Stroke::new(1.0, if crossing { t.crossing_stroke } else { t.window_stroke });
        if crossing {
            let pts = vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
            painter.extend(Shape::dashed_line(&pts, st, 5.0, 3.0));
        } else {
            painter.rect_stroke(r, 0.0, st, egui::StrokeKind::Middle);
        }
    }
    // Acquired tracking points and the polar / tracking paths under the cursor.
    if app.canvas.cursor.is_some() {
        draw_tracking(&painter, app, &xf, view.height * 4.0);
        // 3D tracking guides resolved through real 3D positions (Priority 2c PAR/EXT/OTRACK
        // bypass the 2D tracker, so they paint their own guides; BUG-005).
        for &(o3, d3) in &app.canvas.spatial_guides3 {
            let far = view.height * 4.0;
            let pts = [xf.to_screen3(o3 - d3 * far), xf.to_screen3(o3 + d3 * far)];
            painter.extend(Shape::dotted_line(&pts, Tokens::get().snap, 6.0, 1.0));
        }
    }
    if let (Some(hit), Some(_)) = (app.canvas.snap, app.canvas.cursor) {
        let marker_pos = if let Some(p3) = hit.point3 { xf.to_screen3(p3) } else { xf.to_screen(hit.point) };
        draw_snap_marker(&painter, marker_pos, &hit);
    }
    // 3D axis guide and coordinate readout; it sits below the dynamic-input prompt.
    let axis_base3 = prompt_base3.or_else(|| prompt_base.map(|_| app.session.last_point3));
    if let (Some(axis), Some(base3), Some(c3)) = (app.canvas.active_axis_3d, axis_base3, app.canvas.cursor3) {
        let p1 = xf.to_screen3(base3);
        let p2 = xf.to_screen3(c3);
        let col = match axis {
            cadcraft_geom::Axis3D::X => Color32::from_rgb(220, 60, 60),
            cadcraft_geom::Axis3D::Y => Color32::from_rgb(50, 190, 50),
            cadcraft_geom::Axis3D::Z => Color32::from_rgb(50, 130, 240),
        };
        painter.line_segment([p1, p2], Stroke::new(1.5, col));
        let ucs = app.session.ucs();
        let axis_dir = match axis {
            cadcraft_geom::Axis3D::X => ucs.x_axis,
            cadcraft_geom::Axis3D::Y => ucs.y_axis,
            cadcraft_geom::Axis3D::Z => ucs.z_axis,
        };
        let delta = c3.dot(axis_dir) - base3.dot(axis_dir);
        let direction = format!("{}{}", if delta.is_sign_negative() { "-" } else { "+" }, axis.name());
        let (lu, lp) = length_units(&app.session);
        let length = cadcraft_engine::units::format_distance(base3.dist(c3), lu, lp);
        let z = cadcraft_engine::units::format_distance(c3.z, lu, lp);
        let readout = crate::tf!("{direction} | Length: {length} | Z: {z}", direction = direction, length = length, z = z);
        tooltip(&painter, p2 + vec2(14.0, 36.0), &readout);
    }
    // Graphical Height Manipulator Display
    if app.canvas.height_adjust {
        let anchor = app.canvas.height_adjust_anchor.unwrap_or(Vec3::ZERO);
        let cur_z = app.session.effective_drawing_plane_offset();
        let p_base = xf.to_screen3(anchor);
        let plane = app.session.drawing_plane();
        let p_top = xf.to_screen3(plane.embed(plane.coordinates(anchor), cur_z));
        painter.line_segment([p_base, p_top], Stroke::new(2.0, t.toggle_on));
        painter.circle_filled(p_top, 4.0, t.toggle_on);
        let readout = crate::tf!("Elevation: {offset} (Click: fix, Esc: cancel)", offset = format!("{cur_z:+.2}"));
        tooltip(&painter, p_top + vec2(16.0, -12.0), &readout);
    }
    // Parallel plane view ambiguity warning
    let active_normal = match app.session.drawing_plane() {
        cadcraft_geom::DrawingPlane::XY => Vec3::Z,
        cadcraft_geom::DrawingPlane::XZ => Vec3::new(0.0, 1.0, 0.0),
        cadcraft_geom::DrawingPlane::YZ => Vec3::new(1.0, 0.0, 0.0),
    };
    let adjust_axis_hidden = app.canvas.height_adjust && 1.0 - app.session.camera().view_dir().dot(active_normal).powi(2) <= 1e-6;
    let z0_point_mode = app.session.current_prompt().is_some_and(|p| p.global_xy_zero);
    if z0_point_mode {
        tooltip(
            &painter,
            pos2(rect.center().x, rect.top() + 24.0),
            crate::tl!("Point at Z=0 active; ORTHO, V and soft tracking are bypassed. Only actual LINE endpoints on Z=0 can snap."),
        );
    }
    if !z0_point_mode
        && app.options.z_zero_drop_helper
        && app.session.running.as_ref().is_some_and(|r| r.id == "line")
        && !app.session.drawing_plane_is_manual()
        && !app.session.drawing_plane_offset_is_manual()
        && app.session.camera().principal_drawing_plane().is_none()
        && let Some(base3) = app.session.current_prompt().and_then(|p| p.base3)
        && base3.z.abs() > z0_tolerance(base3)
    {
        draw_vertical_drop_marker(&painter, &xf, base3, app.canvas.axis_track_z_zero, &t);
    }
    if app.canvas.parallel_plane_warning || adjust_axis_hidden {
        let warn_pos = pos2(rect.center().x, rect.top() + if z0_point_mode { 48.0 } else { 24.0 });
        let warning = if z0_point_mode && app.canvas.parallel_plane_warning {
            crate::tl!("The camera ray is parallel to global Z=0; orbit the view or choose Free.")
        } else if adjust_axis_hidden {
            crate::tl!("⚠ View is parallel to the plane normal; its offset cannot be adjusted from this view")
        } else {
            crate::tl!("⚠ View is parallel to the drawing plane (offset is ambiguous)")
        };
        tooltip(&painter, warn_pos, warning);
    }
    draw_tiles(app, ui, &tiles);
    // Candidate UCS triad preview (drawn directly in 3D drawing canvas at candidate origin)
    draw_candidate_ucs_triad(app, &painter, &xf, rect);
    // UCS icon, ViewCube and viewport label.
    if app.ui.show_ucs_icon {
        let ucs_pos = crate::viewcube::ucs_icon_pos(app, rect);
        let ucs_hovered = hover_pos.is_some_and(|hp| ucs_pos.bounds.contains(hp));
        draw_ucs_icon(app, &painter, rect, ucs_hovered);
        let ucs_right_click = pressed_secondary && ucs_hovered;
        crate::viewcube::ucs_icon(app, ui, rect, ucs_right_click);
    }
    if app.ui.show_viewcube && sheet.is_none() {
        draw_viewcube(app, ui, rect);
    }
    viewport_label(&painter, rect, app.session.camera().view_dir(), &app.session.settings.vscurrent);
    // Typing and Escape reach the command line even when its overlay is hidden.
    crate::cmdline::keyboard(app, ui.ctx());
    // Command line overlay.
    if app.ui.show_command_line {
        crate::cmdline::show(app, ui, full);
    }
    // Crosshair cursor.
    // Crosshair or virtual navigation cursor.
    if let Some(vnav) = app.canvas.virtual_nav {
        crate::debug_cursor::trace_local_cursor_req(ui.ctx(), "canvas::vnav_active", egui::CursorIcon::None);
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        let p = vnav.virtual_pos;
        let p_clip = painter.with_clip_rect(vnav.viewport_rect);
        draw_virtual_nav_cursor(&p_clip, p, vnav.is_orbit);
    } else if inside && !on_menu && !egui::Popup::is_any_open(ui.ctx()) {
        // Hide the OS cursor under the drawn crosshair, unless assistive tech needs it (#39).
        let icon = if app.ui.system_cursor { egui::CursorIcon::Crosshair } else { egui::CursorIcon::None };
        crate::debug_cursor::trace_local_cursor_req(ui.ctx(), "canvas::inside_reticle", icon);
        ui.ctx().set_cursor_icon(icon);
        if let Some(hp) = hover_pos {
            // Use the painted sheet even in MSPACE, where the editing transform follows a
            // model viewport. The whole cursor takes one colour from its centre.
            let ink = paper_rect.map_or(t.crosshair, |paper| crate::theme::crosshair_color(if paper.contains(hp) { t.paper } else { surround }));
            let show_pickbox = app.session.picking_objects();
            let show_crosshair = match app.session.current_prompt() {
                Some(p) => !p.picks_objects(),
                None => true,
            };
            draw_crosshair(app, &painter, rect, hp, show_crosshair, show_pickbox, ink);
            if app.canvas.cycle_badge && app.canvas.cycle.is_none() {
                cycle_badge(&painter, hp);
            }
        }
    }
    if inside
        && app.session.settings.dynmode
        && let Some(hp) = hover_pos
    {
        // A stretched grip shows its dimensions instead of the pointer boxes; a prompt asking for
        // a distance shows its one field and keeps the prompt and its options.
        let fields = crate::grip_dyn::draw(app, &painter);
        if !fields || app.session.current_prompt().is_some_and(|p| p.distance) {
            dynamic_input(app, &painter, hp, fields);
        }
    }
    // Over the crosshair, so the row under the pointer reads clearly.
    cycle_list(app, &painter);
    // Refresh after canvas popups and `cmdline::keyboard` so a popup dismissed this frame does not
    // block the first frame after dismissal while still blocking Escape/clicks during dismissal.
    app.canvas.popup_open = egui::Popup::is_any_open(ui.ctx());
    // No continuous repaint while hovering: input events repaint by themselves. Repainting every
    // frame kept a vsync swapchain's queue full (every frame waited behind queued ones) and would
    // spin the CPU with the low-latency present mode (`gpu::surface_config`).
}

/// The model space tiles on screen (none without tiling): each tile's rectangle in `full`.
/// Start TEXTEDIT on the text, mtext or attribute definition at `p` (the objects its shortcut menu
/// offers Edit Text for); false when there is none.
fn edit_text_at(app: &mut CadApp, p: Vec2) -> bool {
    use cadcraft_engine::doc::EntityKind;
    let target = cadcraft_engine::cmd::curves::pick_at(&app.session, p).and_then(|h| {
        let e = app.session.doc().ok()?.entity(h)?;
        match &e.kind {
            EntityKind::Text(_) | EntityKind::MText(_) | EntityKind::AttDef(_) => Some((h, false)),
            EntityKind::Insert(i) if !i.attribs.is_empty() => Some((h, true)),
            _ => None,
        }
    });
    let Some((_h, is_insert)) = target else {
        return false;
    };
    if is_insert {
        app.start("attedit");
        if let Err(e) = app.session.input(Input::Point(p)) {
            app.session.echo(e.to_string());
        }
    } else {
        app.start("textedit");
        if let Err(e) = app.session.input(Input::Point(p)) {
            app.session.echo(e.to_string());
        }
    }
    true
}

fn tile_rects(app: &CadApp, full: Rect) -> Vec<(Rect, cadcraft_engine::ModelTile)> {
    let x = |f: f64| full.left() + full.width() * f.clamp(0.0, 1.0) as f32;
    let y = |f: f64| full.bottom() - full.height() * f.clamp(0.0, 1.0) as f32;
    app.session
        .model_tiles()
        .into_iter()
        .map(|t| (Rect::from_min_max(pos2(x(t.min.x), y(t.max.y)), pos2(x(t.max.x), y(t.min.y))).shrink(1.0), t))
        .collect()
}

/// The world ↔ screen transform of a model tile drawn in `r`.
fn tile_xf(r: Rect, tile: &cadcraft_engine::ModelTile) -> Xf {
    Xf { rect: r, center: tile.view.center, scale: f64::from(r.height()) / tile.view.height.max(1e-12), camera: None }
}

/// The tiles other than the current one (each with its own view, clipped to it), then the
/// tile borders: thin, and heavy around the current tile.
fn draw_tiles(app: &CadApp, ui: &egui::Ui, tiles: &[(Rect, cadcraft_engine::ModelTile)]) {
    let t = Tokens::get();
    let bg = Rgb(t.canvas.r(), t.canvas.g(), t.canvas.b());
    for (r, tile) in tiles.iter().filter(|(r, tile)| !tile.active && r.width() >= 1.0 && r.height() >= 1.0) {
        let p = ui.painter_at(*r);
        let xf = tile_xf(*r, tile);
        p.rect_filled(*r, 0.0, t.canvas);
        draw_grid(app, &p, &xf);
        if let Some(list) = &app.canvas.list {
            draw_list(&p, &xf, list, bg, app.session.settings.lwdisplay);
        }
        viewport_label(&p, *r, Vec3::new(0.0, 0.0, 1.0), "2dWireframe");
    }
    let p = ui.painter();
    for (r, tile) in tiles {
        let (w, c) = if tile.active { (2.0, t.accent) } else { (1.0, t.border) };
        p.rect_stroke(*r, 0.0, Stroke::new(w, c), egui::StrokeKind::Outside);
    }
}

/// A click while selection cycling's list is open picks the row under it (anywhere else just
/// closes the list); otherwise a click over overlapping objects that a pick would choose between
/// opens the list (SELECTIONCYCLING 2). True when the click was used up here.
fn cycle_click(app: &mut CadApp, xf: &Xf, hover: Option<Pos2>, world: Option<Vec2>, shift: bool) -> bool {
    // Only where a click picks objects; a click that places a point goes through.
    let picks = app.session.click_picks();
    if let Some((_, hs, i)) = app.canvas.hover_cycle.take()
        && picks
        && let Some(h) = hs.get(i % hs.len().max(1))
    {
        if let Err(e) = app.session.pick_cycled(*h, shift) {
            app.session.echo(e.to_string());
        }
        return true;
    }
    if let Some(list) = app.canvas.cycle.take() {
        let Some(h) = hover.and_then(|hp| list.row_at(hp)).filter(|_| picks) else { return picks };
        if let Err(e) = app.session.pick_cycled(h, list.shift) {
            app.session.echo(e.to_string());
        }
        return true;
    }
    let (Some(hp), Some(w)) = (hover, world) else { return false };
    if crate::dyngrips::at(app, xf, hover).is_some() || grip_at(app, xf, hover).is_some() {
        return false;
    }
    let hs = app.session.cycling_candidates(w);
    let Ok(d) = app.session.doc() else { return false };
    let items: Vec<_> =
        hs.into_iter().filter_map(|h| d.entity(h).map(|e| (h, crate::i18n::t(e.kind.type_name()).to_string(), e.common.layer.clone()))).collect();
    if items.len() < 2 {
        return false;
    }
    app.canvas.cycle = Some(CycleList { at: hp, items, shift, rows: Vec::new() });
    true
}

/// Shift+Space over overlapping objects highlights the next one under the cursor, and a click
/// picks the highlighted one, whether selection cycling is on or not; moving the cursor off the
/// pick box where it started ends it.
fn shift_space_cycle(app: &mut CadApp, ui: &egui::Ui, hover: Option<Pos2>, world: Option<Vec2>) {
    let pick_px = (app.session.settings.pickbox.max(1.0) * 1.5) as f32;
    let (Some(hp), Some(w)) = (hover, world) else {
        app.canvas.hover_cycle = None;
        return;
    };
    if app.canvas.hover_cycle.as_ref().is_some_and(|(a, _, _)| a.distance(hp) > pick_px) {
        app.canvas.hover_cycle = None;
    }
    let pressed = ui
        .input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::Space, pressed: true, modifiers, .. } if modifiers.shift)));
    if pressed {
        // With the list open Shift+Space does nothing, and isn't Enter either.
        let next = match app.canvas.hover_cycle.take() {
            _ if app.canvas.cycle.is_some() => None,
            Some((a, hs, i)) => Some((a, hs, i + 1)),
            None => Some((hp, app.session.pick_candidates(w), 1)).filter(|(_, hs, _)| hs.len() > 1),
        };
        if next.is_some() || app.canvas.cycle.is_some() {
            // Space is Enter at the command line; this one only steps the highlight.
            ui.ctx().input_mut(|i| {
                i.events.retain(|e| !matches!(e, egui::Event::Key { key: egui::Key::Space, .. }) && !matches!(e, egui::Event::Text(t) if t == " "))
            });
        }
        app.canvas.hover_cycle = next;
    }
    if let Some((_, hs, i)) = &app.canvas.hover_cycle {
        app.canvas.hover = hs.get(i % hs.len().max(1)).copied();
        app.canvas.hover_at = None;
    }
}

/// Selection cycling's badge beside the cursor: two overlapping squares, objects overlap here.
fn cycle_badge(p: &egui::Painter, at: Pos2) {
    let t = Tokens::get();
    for off in [vec2(14.0, -22.0), vec2(19.0, -17.0)] {
        let r = Rect::from_min_size(at + off, vec2(9.0, 9.0));
        p.rect_filled(r, 1.0, t.cmd_bg);
        p.rect_stroke(r, 1.0, Stroke::new(1.0, t.text), egui::StrokeKind::Inside);
    }
}

/// Whether `p` lies on a menu the canvas paints itself — the selection cycling list's rows or the
/// Dynamic Input options menu's rows. They are menus, so the OS cursor stays visible over them, but
/// they share the canvas's layer: `layer_id_at` reports the drawing, and only their rectangles can
/// tell them apart from it (#1701).
fn over_canvas_menu(app: &CadApp, p: Pos2) -> bool {
    app.canvas.cycle.as_ref().is_some_and(|c| c.rows.iter().any(|r| r.expand(2.0).contains(p)))
        || app.cmd.option_rows.iter().any(|(r, _)| r.expand(2.0).contains(p))
}

/// The selection cycling list beside the click that opened it: a row per object, its type and
/// layer, the row under the pointer highlighted; the rows are kept for clicks.
fn cycle_list(app: &mut CadApp, p: &egui::Painter) {
    let Some(list) = app.canvas.cycle.as_mut() else { return };
    let t = Tokens::get();
    let font = crate::theme::small();
    let galleys: Vec<_> = list
        .items
        .iter()
        .map(|(_, ty, layer)| (p.layout_no_wrap(ty.clone(), font.clone(), t.text), p.layout_no_wrap(layer.clone(), font.clone(), t.text_dim)))
        .collect();
    let row_h = galleys.iter().map(|(a, _)| a.size().y).fold(12.0, f32::max) + 6.0;
    let ty_w = galleys.iter().map(|(a, _)| a.size().x).fold(40.0, f32::max);
    let layer_w = galleys.iter().map(|(_, b)| b.size().x).fold(20.0, f32::max);
    let w = ty_w + layer_w + 36.0;
    let m = Rect::from_min_size(list.at + vec2(14.0, 14.0), vec2(w, row_h * galleys.len() as f32 + 4.0));
    p.rect_filled(m, 3.0, t.cmd_bg);
    p.rect_stroke(m, 3.0, Stroke::new(1.0, t.cmd_border), egui::StrokeKind::Inside);
    let hover = app.canvas.hover;
    list.rows.clear();
    for (i, ((ty, layer), (h, _, _))) in galleys.into_iter().zip(&list.items).enumerate() {
        let row = Rect::from_min_size(pos2(m.left() + 2.0, m.top() + 2.0 + row_h * i as f32), vec2(w - 4.0, row_h));
        if hover == Some(*h) {
            p.rect_filled(row, 2.0, t.cmd_keyword_hover);
        }
        p.galley(pos2(row.left() + 8.0, row.center().y - ty.size().y / 2.0), ty, t.text);
        p.galley(pos2(row.left() + 20.0 + ty_w, row.center().y - layer.size().y / 2.0), layer, t.text_dim);
        list.rows.push(row);
    }
}

fn tooltip(p: &egui::Painter, at: Pos2, text: &str) {
    let galley = p.layout_no_wrap(text.to_string(), crate::theme::small(), Color32::from_rgb(0x20, 0x20, 0x20));
    let r = Rect::from_min_size(at, galley.size() + vec2(8.0, 4.0));
    p.rect_filled(r, 2.0, Color32::from_rgb(0xf4, 0xf4, 0xf4));
    p.galley(r.min + vec2(4.0, 2.0), galley, Color32::BLACK);
}

fn draw_vertical_drop_marker(painter: &egui::Painter, xf: &Xf, base: Vec3, captured: bool, tokens: &Tokens) {
    let center = xf.to_screen3(Vec3::new(base.x, base.y, 0.0));
    if !center.x.is_finite() || !center.y.is_finite() || !xf.rect.contains(center) {
        return;
    }
    let color = if captured { tokens.toggle_on } else { tokens.snap };
    let p = painter.with_clip_rect(xf.rect);
    p.circle_stroke(center, 6.0, Stroke::new(1.5, color));
    p.circle_filled(center, 1.5, color);
    p.text(center + vec2(0.0, -9.0), egui::Align2::CENTER_BOTTOM, "Z=0", crate::theme::small(), color);
}

/// The hatch under the screen point `at` within the pick aperture (PICKBOX × 1.5 pixels), if any.
fn hatch_at(app: &CadApp, xf: &Xf, at: Pos2) -> Option<Handle> {
    let st = app.session.state().ok()?;
    let h = if xf.camera.as_ref().is_some_and(|camera| !camera.is_plan()) {
        screen_projected_pick_at(app, xf, at)?
    } else {
        let aperture = app.session.settings.pickbox.max(1.0) * 1.5 / xf.scale.max(1e-12);
        cadcraft_engine::select::pick(&st.doc, &st.edit_space(), xf.to_world(at), aperture)?
    };
    matches!(st.doc.entity(h)?.kind, cadcraft_doc::EntityKind::Hatch(_)).then_some(h)
}

/// Half the side of the pick box: the pick aperture (PICKBOX × 1.5 pixels, as `select::pick` is
/// called with), so the square shows what a click hits. `None` when PICKBOX is 0 (no box).
/// The candidate Tab has cycled to, if cycling: a Tab press starts or advances it, and the
/// cursor leaving the aperture where it started ends it.
fn snap_cycle(app: &mut CadApp, raw: Vec2, ap: f64) -> Option<usize> {
    let tab = std::mem::take(&mut app.canvas.snap_tab);
    let c = &mut app.canvas.snap_cycle;
    if c.is_some_and(|c| c.anchor.dist(raw) > ap) {
        *c = None;
    }
    if tab {
        *c = Some(c.map_or(SnapCycle { anchor: raw, index: 1 }, |c| SnapCycle { index: c.index + 1, ..c }));
    }
    c.map(|c| c.index)
}

/// The cursor under a one-pick object snap override (`Session::snap_override`: END, NON…) or
/// while Tab cycles the candidates: the snap of that mode (or the cycled candidate) replaces
/// what the running snaps found; with none, a running snap no longer holds the cursor.
fn override_cursor(app: &mut CadApp, raw: Vec2, xf: &Xf, excluded_modes: u32) {
    if app.session.running.as_ref().is_some_and(|r| r.id == "line") && app.session.drawing_plane() != cadcraft_geom::DrawingPlane::XY {
        app.canvas.snap = None;
        app.canvas.cursor = Some(raw);
        app.session.cursor = raw;
        app.session.cursor_deferred = None;
        return;
    }
    let over = app.session.snap_override();
    let ap = app.session.settings.aperture / xf.scale;
    let cycle = snap_cycle(app, raw, ap);
    let prompt = app.session.current_prompt();
    let wants_point = prompt.as_ref().is_some_and(cadcraft_engine::pointmod::accepts);
    if (over.is_none() && cycle.is_none()) || !wants_point || app.session.pending_window.is_some() {
        return;
    }
    let base = prompt.as_ref().and_then(|p| p.base);
    let deferred = prompt.as_ref().is_some_and(|p| p.deferred);
    let s = &app.session.settings;
    let mut osmode = (over.unwrap_or(s.osmode) & !excluded_modes) | if s.osnaphatch { snap::mode::HATCH } else { 0 };
    if app.session.running.as_ref().is_some_and(|r| r.id == "line") && prompt.as_ref().is_some_and(|p| p.base3.is_some()) {
        osmode &= !snap::mode::APP;
    }
    let Ok(st) = app.session.state() else { return };
    let hit = match cycle {
        Some(i) => {
            let cands = cadcraft_engine::pointmod::snap_candidates(&st.doc, &st.edit_space(), raw, ap, osmode, base, deferred);
            cands.get(i % cands.len().max(1)).copied()
        }
        None => snap::osnap(&st.doc, &st.edit_space(), raw, ap, osmode, base, deferred),
    };
    let p = match (hit, app.canvas.snap) {
        (Some(h), _) => {
            app.canvas.snap = Some(h);
            h.point
        }
        (None, Some(_)) => {
            app.canvas.snap = None;
            raw
        }
        (None, None) => return,
    };
    app.canvas.cursor = Some(p);
    app.session.cursor = p;
    app.session.cursor_deferred = app.canvas.snap.and_then(|h| h.deferred);
}

fn pickbox_half(pickbox: f64) -> Option<f32> {
    let half = (pickbox * 1.5) as f32;
    (half.is_finite() && half >= 1.0).then_some(half)
}

fn draw_virtual_nav_cursor(painter: &egui::Painter, p: Pos2, is_orbit: bool) {
    let shadow = egui::Color32::from_black_alpha(180);
    let fill = egui::Color32::WHITE;
    if is_orbit {
        painter.circle_stroke(p, 9.0, egui::Stroke::new(3.0, shadow));
        painter.circle_stroke(p, 9.0, egui::Stroke::new(1.5, fill));
        painter.circle_filled(p, 2.0, fill);
        for dir in [egui::vec2(0.0, -11.0), egui::vec2(11.0, 0.0), egui::vec2(0.0, 11.0), egui::vec2(-11.0, 0.0)] {
            painter.line_segment([p + dir * 0.7, p + dir * 1.3], egui::Stroke::new(2.5, shadow));
            painter.line_segment([p + dir * 0.7, p + dir * 1.3], egui::Stroke::new(1.2, fill));
        }
    } else {
        for (dir, arrow_head) in [
            (egui::vec2(0.0, -12.0), [egui::vec2(-3.0, -9.0), egui::vec2(3.0, -9.0)]),
            (egui::vec2(0.0, 12.0), [egui::vec2(-3.0, 9.0), egui::vec2(3.0, 9.0)]),
            (egui::vec2(-12.0, 0.0), [egui::vec2(-9.0, -3.0), egui::vec2(-9.0, 3.0)]),
            (egui::vec2(12.0, 0.0), [egui::vec2(9.0, -3.0), egui::vec2(9.0, 3.0)]),
        ] {
            painter.line_segment([p, p + dir], egui::Stroke::new(3.0, shadow));
            painter.line_segment([p, p + dir], egui::Stroke::new(1.5, fill));
            painter.line_segment([p + dir, p + arrow_head[0]], egui::Stroke::new(2.5, shadow));
            painter.line_segment([p + dir, p + arrow_head[0]], egui::Stroke::new(1.2, fill));
            painter.line_segment([p + dir, p + arrow_head[1]], egui::Stroke::new(2.5, shadow));
            painter.line_segment([p + dir, p + arrow_head[1]], egui::Stroke::new(1.2, fill));
        }
        painter.circle_filled(p, 2.5, shadow);
        painter.circle_filled(p, 1.5, fill);
    }
}

fn draw_crosshair(app: &CadApp, p: &egui::Painter, rect: Rect, at: Pos2, show_crosshair: bool, show_pickbox: bool, ink: Color32) {
    let st = Stroke::new(1.0, ink);
    let pb = if show_pickbox { pickbox_half(app.session.settings.pickbox) } else { None };
    if show_crosshair {
        let len = (rect.height() * app.session.settings.cursorsize as f32 / 100.0).max(12.0);
        let gap = pb.unwrap_or(0.0);
        // Along the isometric plane's axes in isometric drafting.
        if app.session.settings.isodraft {
            for a in cadcraft_engine::snap::iso::cursor_axes(&app.session.settings) {
                let dir = vec2(a.cos() as f32, -(a.sin() as f32));
                p.line_segment([at - dir * len, at - dir * gap], st);
                p.line_segment([at + dir * gap, at + dir * len], st);
            }
        } else {
            p.line_segment([pos2(at.x - len, at.y), pos2(at.x - gap, at.y)], st);
            p.line_segment([pos2(at.x + gap, at.y), pos2(at.x + len, at.y)], st);
            p.line_segment([pos2(at.x, at.y - len), pos2(at.x, at.y - gap)], st);
            p.line_segment([pos2(at.x, at.y + gap), pos2(at.x, at.y + len)], st);
        }
    }
    if let Some(pb) = pb {
        p.rect_stroke(Rect::from_center_size(at, vec2(pb * 2.0, pb * 2.0)), 0.0, st, egui::StrokeKind::Middle);
    }
}

/// The Dynamic Input tooltip beside the cursor, styled like the command line. At a point prompt
/// it shows the pair of value boxes, a view of the command-line text (see [`crate::dyninput`]);
/// otherwise the prompt with what is being typed, or the live distance and angle. With `fields`
/// (a distance prompt's field is on show, [`crate::grip_dyn`]) only the prompt and its options.
fn dynamic_input(app: &mut CadApp, p: &egui::Painter, hover: Pos2, fields: bool) {
    app.cmd.option_rows.clear();
    // While the options menu is open the tooltip stays where it opened, so the menu can be reached.
    let at = match app.cmd.options {
        Some(_) => *app.cmd.options_anchor.get_or_insert(hover),
        None => {
            app.cmd.options_anchor = None;
            hover
        }
    };
    let Some(prompt) = app.session.current_prompt() else { return };
    // DYNPROMPT = 0: no prompt beside the cursor (the value boxes stay).
    let show_prompt = app.session.settings.dynprompt;
    let options = show_prompt && !prompt.keywords.is_empty();
    let zlock_info =
        if app.session.settings.zlock && prompt.base.is_some() { app.canvas.cursor3.map(|c3| (c3, app.session.last_point3)) } else { None };
    if !fields
        && let Some(f) = crate::cmdline::dyn_frame(app)
        && let Some(e) = crate::dyninput::parse(&app.cmd.buffer, &f)
        && let Some(c) = app.canvas.cursor
    {
        let message = if show_prompt { crate::i18n::t(&prompt.message) } else { "" };
        let r = dynamic_input_boxes(
            p,
            at,
            message,
            &f,
            &e,
            c,
            app.cmd.second_locked(),
            app.cmd.dyn_active_field,
            options,
            length_units(&app.session),
            zlock_info,
        );
        options_menu(app, p, r, hover);
        return;
    }
    if !show_prompt {
        return;
    }
    let mut text = crate::i18n::t(&prompt.message).to_string();
    if fields {
        // The field shows the distance and what is typed.
    } else if !app.cmd.buffer.is_empty() {
        text = format!("{}: {}", crate::i18n::t(&prompt.message), app.cmd.buffer);
    } else if let (Some(base), Some(c)) = (prompt.base, app.canvas.cursor) {
        if let Some((c3, base3)) = zlock_info {
            let dz = c3.z - base3.z;
            let ang = if dz >= 0.0 { 90.0 } else { -90.0 };
            text = format!("{}   {}  <  {}°", crate::i18n::t(&prompt.message), distance_text(&app.session, dz.abs()), ang);
        } else {
            text = format!(
                "{}   {}  <  {}°",
                crate::i18n::t(&prompt.message),
                distance_text(&app.session, base.dist(c)),
                (base.angle_to(c).to_degrees() * 10.0).round() / 10.0
            );
        }
    } else if let Some(c) = app.canvas.cursor {
        text = format!("{}   {}, {}", crate::i18n::t(&prompt.message), distance_text(&app.session, c.x), distance_text(&app.session, c.y));
    }
    let t = Tokens::get();
    let galley = p.layout_no_wrap(text, crate::theme::small(), t.text);
    let hint = if options { OPTIONS_HINT_W } else { 0.0 };
    let r = tooltip_frame(p, at, galley.size() + vec2(12.0 + hint, 8.0));
    p.galley(r.min + vec2(6.0, 4.0), galley, t.text);
    if options {
        options_hint(p, r);
    }
    options_menu(app, p, r, hover);
}

/// The drawing's length units: (LUNITS, LUPREC).
pub(crate) fn length_units(session: &cadcraft_engine::Session) -> (i64, i64) {
    session.doc().map(|d| (d.header.i64("LUNITS", 2), d.header.i64("LUPREC", 4))).unwrap_or((2, 4))
}

/// A distance in the drawing's length units.
fn distance_text(session: &cadcraft_engine::Session, v: f64) -> String {
    let (lu, lp) = length_units(session);
    cadcraft_engine::units::format_distance(v, lu, lp)
}

/// Room for the down-arrow sign that a prompt has options.
const OPTIONS_HINT_W: f32 = 14.0;

/// The down-arrow sign at the right end of the tooltip `r`: the prompt has options, and Down
/// Arrow lists them.
fn options_hint(p: &egui::Painter, r: Rect) {
    let t = Tokens::get();
    let c = pos2(r.right() - OPTIONS_HINT_W / 2.0 - 2.0, r.center().y + 1.0);
    p.add(Shape::convex_polygon(vec![pos2(c.x - 4.0, c.y - 2.5), pos2(c.x + 4.0, c.y - 2.5), pos2(c.x, c.y + 2.5)], t.text_dim, Stroke::NONE));
}

/// The options menu under the tooltip `r` (DYNPROMPT): one row per keyword, the highlighted one
/// marked; the rows are kept for clicks.
fn options_menu(app: &mut CadApp, p: &egui::Painter, r: Rect, hover: Pos2) {
    let Some(mut menu) = app.cmd.options.clone() else { return };
    let t = Tokens::get();
    let font = crate::theme::small();
    let rows: Vec<_> = menu.keywords.iter().map(|k| p.layout_no_wrap(crate::i18n::prompt_keyword_label(k), font.clone(), t.text)).collect();
    let row_h = rows.iter().map(|g| g.size().y).fold(12.0, f32::max) + 6.0;
    let w = rows.iter().map(|g| g.size().x).fold(60.0, f32::max) + 28.0;
    let h = row_h * rows.len() as f32 + 4.0;
    let m = Rect::from_min_size(pos2(r.left(), r.bottom() + 2.0), vec2(w, h));
    p.rect_filled(m, 3.0, t.cmd_bg);
    p.rect_stroke(m, 3.0, Stroke::new(1.0, t.cmd_border), egui::StrokeKind::Inside);
    let row_at = |i: usize| Rect::from_min_size(pos2(m.left() + 2.0, m.top() + 2.0 + row_h * i as f32), vec2(w - 4.0, row_h));
    // The row under the pointer is the highlighted one.
    if let Some(i) = (0..menu.keywords.len()).find(|i| row_at(*i).contains(hover)) {
        menu.index = i;
        app.cmd.options = Some(menu.clone());
    }
    for (i, (g, k)) in rows.into_iter().zip(&menu.keywords).enumerate() {
        let row = row_at(i);
        if i == menu.index {
            p.rect_filled(row, 2.0, t.cmd_keyword_hover);
            p.circle_filled(pos2(row.left() + 9.0, row.center().y), 2.5, t.accent);
        }
        p.galley(pos2(row.left() + 20.0, row.center().y - g.size().y / 2.0), g, t.text);
        app.cmd.option_rows.push((row, k.clone()));
    }
}

/// The tooltip background, matching the command line bar; returns its rectangle clamped within canvas.
fn tooltip_frame(p: &egui::Painter, at: Pos2, size: egui::Vec2) -> Rect {
    let t = Tokens::get();
    let clip = p.clip_rect();
    let pad = 4.0;
    let clamped_w = size.x.min((clip.width() - 2.0 * pad).max(1.0));
    let clamped_h = size.y.min((clip.height() - 2.0 * pad).max(1.0));

    let mut min_x = at.x + 18.0;
    if min_x + clamped_w > clip.max.x - pad {
        min_x = at.x - clamped_w - 18.0;
    }
    min_x = min_x.clamp(clip.min.x + pad, (clip.max.x - clamped_w - pad).max(clip.min.x + pad));

    let mut min_y = at.y - clamped_h - 14.0;
    if min_y < clip.min.y + pad {
        min_y = at.y + 18.0;
    }
    min_y = min_y.clamp(clip.min.y + pad, (clip.max.y - clamped_h - pad).max(clip.min.y + pad));

    let r = Rect::from_min_size(pos2(min_x, min_y), vec2(clamped_w, clamped_h));
    p.rect_filled(r, 3.0, t.cmd_bg);
    p.rect_stroke(r, 3.0, Stroke::new(1.0, t.cmd_border), egui::StrokeKind::Inside);
    r
}

/// The Dynamic Input value boxes: X and Y, or distance and angle. Typed values show in full
/// text colour, a locked value (a separator typed after it) gets a lock, the active box gets the
/// accent outline, and open boxes show the cursor's live value, dimmed. Values measured from the
/// last point are marked with `@`.
#[allow(clippy::too_many_arguments)]
fn dynamic_input_boxes(
    p: &egui::Painter,
    at: Pos2,
    message: &str,
    f: &crate::dyninput::Frame,
    e: &crate::dyninput::Entry<'_>,
    cursor: Vec2,
    second_locked: bool,
    active_field: Option<usize>,
    options: bool,
    (lu, lp): (i64, i64),
    zlock_info: Option<(Vec3, Vec3)>,
) -> Rect {
    use crate::dyninput::Format;
    let t = Tokens::get();
    let font = crate::theme::small();
    let dist = |v: f64| cadcraft_engine::units::format_distance(v, lu, lp);
    let (live_first, live_second) = if let Some((c3, base3)) = zlock_info {
        let dz = c3.z - base3.z;
        match e.format {
            Format::Cartesian => (0.0, dz),
            Format::Polar => (dz.abs(), if dz >= 0.0 { std::f64::consts::FRAC_PI_2 } else { -std::f64::consts::FRAC_PI_2 }),
        }
    } else {
        f.live(e.format, cursor)
    };
    let live_second = match e.format {
        Format::Cartesian => dist(live_second),
        Format::Polar => format!("{}°", (live_second.to_degrees() * 10.0).round() / 10.0),
    };
    let (label_first, label_second, label_third) = match e.format {
        Format::Cartesian => {
            if e.split_z {
                ("X", "Y", "Z")
            } else {
                match f.plane {
                    cadcraft_geom::DrawingPlane::XY => ("X", "Y", "Z"),
                    cadcraft_geom::DrawingPlane::XZ => ("X", "Z", "Y"),
                    cadcraft_geom::DrawingPlane::YZ => ("Y", "Z", "X"),
                }
            }
        }
        Format::Polar => ("", "<", ""),
    };
    let count = if e.split_z {
        3
    } else if e.split {
        2
    } else {
        1
    };
    let cur_active = active_field.unwrap_or(count - 1).min(count - 1);
    // (label, text, typed, locked, active)
    let mut cells = vec![
        (
            label_first,
            if e.first.is_empty() { dist(live_first) } else { e.first.to_owned() },
            !e.first.is_empty(),
            e.first_locked().is_some(),
            cur_active == 0,
        ),
        (
            label_second,
            if e.second.is_empty() { live_second } else { e.second.to_owned() },
            !e.second.is_empty(),
            if e.split_z { e.second_locked().is_some() } else { second_locked },
            cur_active == 1,
        ),
    ];
    if e.split_z {
        let live_z = zlock_info.map(|(c3, _)| c3.z).unwrap_or(0.0);
        let third_val = if e.third.is_empty() { dist(live_z) } else { e.third.to_owned() };
        cells.push((label_third, third_val, !e.third.is_empty(), second_locked && e.third_value().is_some(), cur_active == 2));
    }

    let msg = p.layout_no_wrap(message.to_owned(), font.clone(), t.text_dim);
    let marker_text = if !e.prefix.is_empty() {
        e.prefix.to_owned()
    } else if f.relative() {
        "@".to_owned()
    } else {
        String::new()
    };
    let marker = p.layout_no_wrap(marker_text, font.clone(), t.text_faint);
    let lock_w = 10.0;
    let laid: Vec<_> = cells
        .into_iter()
        .map(|(label, text, typed, locked, active)| {
            let label = p.layout_no_wrap(label.to_owned(), font.clone(), t.text_faint);
            let value = p.layout_no_wrap(text, font.clone(), if typed { t.text } else { t.text_faint });
            let w = (value.size().x + 10.0 + if locked { lock_w } else { 0.0 }).max(48.0);
            (label, value, w, locked, active)
        })
        .collect();

    // Measure, then draw.
    let pad = 6.0;
    let gap = 6.0;
    let box_h = msg.size().y + 6.0;
    let mut w = pad + msg.size().x + gap + marker.size().x;
    for (label, _, bw, _, _) in &laid {
        w += gap + label.size().x + 3.0 + bw;
    }
    let hint = if options { OPTIONS_HINT_W } else { 0.0 };
    let r = tooltip_frame(p, at, vec2(w + pad + hint, box_h + 2.0 * pad - 2.0));
    if options {
        options_hint(p, r);
    }
    let cy = r.center().y;
    let mut x = r.left() + pad;
    let (msg_w, msg_h) = (msg.size().x, msg.size().y);
    p.galley(pos2(x, cy - msg_h / 2.0), msg, t.text_dim);
    x += msg_w + gap;
    let mw = marker.size().x;
    p.galley(pos2(x, cy - marker.size().y / 2.0), marker, t.text_faint);
    x += mw;
    for (label, value, bw, locked, active) in laid {
        x += gap;
        let lw = label.size().x;
        p.galley(pos2(x, cy - label.size().y / 2.0), label, t.text_faint);
        x += lw + 3.0;
        let b = Rect::from_min_size(pos2(x, cy - box_h / 2.0), vec2(bw, box_h));
        p.rect_filled(b, 2.0, t.chrome_dark);
        let stroke = if active { Stroke::new(1.5, t.accent) } else { Stroke::new(1.0, t.border) };
        p.rect_stroke(b, 2.0, stroke, egui::StrokeKind::Inside);
        let vw = value.size().x;
        p.galley(pos2(b.left() + 5.0, cy - value.size().y / 2.0), value, t.text);
        if active {
            let cx = b.left() + 6.0 + vw;
            p.line_segment([pos2(cx, b.top() + 3.0), pos2(cx, b.bottom() - 3.0)], Stroke::new(1.0, t.text));
        }
        if locked {
            draw_lock(p, pos2(b.right() - lock_w / 2.0 - 3.0, cy), t.accent);
        }
        x += bw;
    }
    r
}

/// A small padlock, drawn in code: body plus shackle.
fn draw_lock(p: &egui::Painter, c: Pos2, color: Color32) {
    p.rect_filled(Rect::from_center_size(c + vec2(0.0, 1.5), vec2(7.0, 5.0)), 1.0, color);
    p.add(Shape::line(
        vec![pos2(c.x - 2.0, c.y - 1.0), pos2(c.x - 2.0, c.y - 4.0), pos2(c.x + 2.0, c.y - 4.0), pos2(c.x + 2.0, c.y - 1.0)],
        Stroke::new(1.2, color),
    ));
}

fn draw_ucs_icon(app: &CadApp, p: &egui::Painter, rect: Rect, hovered: bool) {
    let t = Tokens::get();
    let pos_info = crate::viewcube::ucs_icon_pos(app, rect);
    let o = pos_info.origin;
    let ucs = app.session.ucs();
    let cam = app.session.camera();
    let is_world = ucs.is_world();
    const UCS_HOVER_COLOR: Color32 = Color32::from_rgb(255, 215, 0); // Yellow/gold hover confirmation
    let st = if hovered { Stroke::new(2.0, UCS_HOVER_COLOR) } else { Stroke::new(1.0, t.canvas_ink) };

    if is_world && cam.is_plan() {
        p.line_segment([o, o + vec2(60.0, 0.0)], st);
        p.line_segment([o, o + vec2(0.0, -60.0)], st);
        if pos_info.is_at_origin {
            p.rect_stroke(Rect::from_center_size(o, vec2(9.0, 9.0)), 0.0, st, egui::StrokeKind::Middle);
            p.line_segment([o + vec2(-4.0, 0.0), o + vec2(4.0, 0.0)], st);
            p.line_segment([o + vec2(0.0, -4.0), o + vec2(0.0, 4.0)], st);
        } else {
            p.rect_stroke(Rect::from_center_size(o, vec2(7.0, 7.0)), 0.0, st, egui::StrokeKind::Middle);
        }
        let f = egui::FontId::proportional(13.0);
        let text_col = if hovered { UCS_HOVER_COLOR } else { t.canvas_ink };
        p.text(o + vec2(70.0, 0.0), egui::Align2::LEFT_CENTER, crate::tl!("X"), f.clone(), text_col);
        p.text(o + vec2(0.0, -70.0), egui::Align2::CENTER_BOTTOM, crate::tl!("Y"), f, text_col);
        return;
    }

    // 3D projected UCS icon
    let proj_dir = |v: Vec3| -> Vec2 { Vec2::new(v.dot(cam.right_dir()), -v.dot(cam.up_dir())) };
    let arm_len = 50.0;
    let f = egui::FontId::proportional(12.0);

    // Origin box/marker
    if pos_info.is_at_origin {
        p.rect_stroke(Rect::from_center_size(o, vec2(8.0, 8.0)), 0.0, st, egui::StrokeKind::Middle);
        p.line_segment([o + vec2(-4.0, 0.0), o + vec2(4.0, 0.0)], st);
        p.line_segment([o + vec2(0.0, -4.0), o + vec2(0.0, 4.0)], st);
    } else {
        p.rect_stroke(Rect::from_center_size(o, vec2(6.0, 6.0)), 0.0, st, egui::StrokeKind::Middle);
    }

    let axes = [
        (ucs.x_axis, "X", Color32::from_rgb(0xd3, 0x2f, 0x2f)),
        (ucs.y_axis, "Y", Color32::from_rgb(0x38, 0x8e, 0x3c)),
        (ucs.z_axis, "Z", Color32::from_rgb(0x19, 0x76, 0xd2)),
    ];

    for (axis_vec, name, color) in axes {
        let dir = proj_dir(axis_vec);
        let len = dir.len();
        if len > 0.08 {
            let ndir = dir.normalized();
            let tip = o + vec2((ndir.x * arm_len) as f32, (ndir.y * arm_len) as f32);
            let stroke = if hovered { Stroke::new(2.5, UCS_HOVER_COLOR) } else { Stroke::new(1.8, color) };
            p.line_segment([o, tip], stroke);
            let text_pos = tip + vec2((ndir.x * 12.0) as f32, (ndir.y * 12.0) as f32);
            let text_col = if hovered { UCS_HOVER_COLOR } else { color };
            p.text(text_pos, egui::Align2::CENTER_CENTER, name, f.clone(), text_col);
        }
    }
}

/// Renders the candidate UCS triad directly in the 3D drawing canvas at the candidate origin.
fn draw_candidate_ucs_triad(app: &CadApp, p: &egui::Painter, xf: &Xf, _rect: Rect) {
    let Some(cand) = app.session.preview_ucs() else {
        return;
    };
    let origin_screen = xf.to_screen3(cand.origin);
    if !origin_screen.x.is_finite() || !origin_screen.y.is_finite() {
        return;
    }

    let arm_screen_len = 60.0f32;
    let f_bold = egui::FontId::proportional(13.0);

    // If candidate origin is distinct from current cursor (e.g. during axis or plane picking),
    // draw rubber-band guide line from candidate origin to cursor.
    let cursor3 = app.session.cursor3;
    if cand.origin.dist(cursor3) > 1e-4 {
        let cursor_screen = xf.to_screen3(cursor3);
        if cursor_screen.x.is_finite() && cursor_screen.y.is_finite() {
            let guide_col = Color32::from_rgb(0xff, 0xd7, 0x00); // Gold
            p.extend(egui::Shape::dashed_line(&[origin_screen, cursor_screen], Stroke::new(1.8, guide_col), 6.0, 4.0));
            p.circle_filled(cursor_screen, 3.5, guide_col);
            p.circle_stroke(cursor_screen, 4.5, Stroke::new(1.0, Color32::BLACK));
        }
    }

    // Origin marker (distinct gold diamond with dark border)
    let marker_col = Color32::from_rgb(0xff, 0xd7, 0x00);
    let marker_sz = 6.0f32;
    let diamond = vec![
        origin_screen + vec2(0.0, -marker_sz),
        origin_screen + vec2(marker_sz, 0.0),
        origin_screen + vec2(0.0, marker_sz),
        origin_screen + vec2(-marker_sz, 0.0),
    ];
    p.add(egui::Shape::convex_polygon(diamond, marker_col, Stroke::new(1.2, Color32::BLACK)));

    // Badge label "SCP candidato"
    let badge_pos = origin_screen + vec2(10.0, 12.0);
    p.text(badge_pos, egui::Align2::LEFT_TOP, crate::tl!("SCP candidato"), egui::FontId::proportional(10.5), Color32::from_rgb(0xff, 0xd7, 0x00));

    // Project each axis arm (X = Red, Y = Green, Z = Blue)
    let axes = [
        (cand.x_axis, "X", Color32::from_rgb(0xf4, 0x43, 0x36)),
        (cand.y_axis, "Y", Color32::from_rgb(0x4c, 0xaf, 0x50)),
        (cand.z_axis, "Z", Color32::from_rgb(0x21, 0x96, 0xf3)),
    ];

    for (axis_vec, label, color) in axes {
        let pt_screen = xf.to_screen3(cand.origin + axis_vec);
        let screen_delta = pt_screen - origin_screen;
        let len = screen_delta.length();
        if len > 1e-4 {
            let dir = screen_delta / len;
            let tip = origin_screen + dir * arm_screen_len;
            p.line_segment([origin_screen, tip], Stroke::new(2.5, color));

            // Arrow head lines
            let perp = vec2(-dir.y, dir.x);
            let arrow_base = tip - dir * 8.0;
            let a1 = arrow_base + perp * 4.0;
            let a2 = arrow_base - perp * 4.0;
            p.line_segment([tip, a1], Stroke::new(2.0, color));
            p.line_segment([tip, a2], Stroke::new(2.0, color));

            let label_pos = tip + dir * 12.0;
            p.text(label_pos, egui::Align2::CENTER_CENTER, label, f_bold.clone(), color);
        }
    }
}

fn view_label_name(dir: Vec3) -> &'static str {
    let d = dir.normalized();
    let (x, y, z) = (d.x, d.y, d.z);
    let a = 0.35;
    match ((x > a) as i8 - (x < -a) as i8, (y > a) as i8 - (y < -a) as i8, (z > a) as i8 - (z < -a) as i8) {
        (0, 0, 1) => "Top",
        (0, 0, -1) => "Bottom",
        (0, -1, 0) => "Front",
        (0, 1, 0) => "Back",
        (1, 0, 0) => "Right",
        (-1, 0, 0) => "Left",
        (-1, -1, 1) => "SW Isometric",
        (1, -1, 1) => "SE Isometric",
        (1, 1, 1) => "NE Isometric",
        (-1, 1, 1) => "NW Isometric",
        _ => "Custom View",
    }
}

fn viewport_label(p: &egui::Painter, rect: Rect, direction: Vec3, style: &str) {
    let t = Tokens::get();
    let at = pos2(rect.left() + 10.0, rect.top() + 8.0);
    let view_name = view_label_name(direction);
    let label = if view_name == "Top" && style == "2dWireframe" {
        crate::tl!("+  |  Top  |  2D Wireframe").to_string()
    } else {
        let style = if style == "2dWireframe" { "2D Wireframe" } else { style };
        format!("+  |  {}  |  {}", crate::i18n::t(view_name), crate::i18n::t(style))
    };
    p.text(at, egui::Align2::LEFT_TOP, label, crate::theme::small(), t.canvas_ink);

    let help_at = pos2(rect.left() + 10.0, rect.top() + 26.0);
    p.text(
        help_at,
        egui::Align2::LEFT_TOP,
        crate::tl!("Two fingers: pan · Shift + two fingers: orbit · Ctrl + two fingers or pinch: zoom"),
        crate::theme::small(),
        t.text_dim,
    );
}

pub fn trackpad_toggle_rect(rect: Rect) -> Rect {
    let min = pos2(rect.left() + 10.0, rect.top() + 26.0);
    Rect::from_min_size(min, vec2(174.0, 22.0))
}

fn draw_viewcube(app: &mut CadApp, ui: &mut egui::Ui, rect: Rect) {
    let l = crate::viewcube::Layout::new(rect);
    let (c, ring) = (l.center, l.ring);
    let p = ui.painter_at(rect);
    crate::viewcube::show(app, ui, &l);
    // WCS pill: the label and a down chevron, drawn as lines rather than a "⌄" glyph that a UI
    // font may lack (it showed as a box, #1541).
    let pill = Rect::from_center_size(c + vec2(0.0, ring + 26.0), vec2(56.0, 16.0));
    p.rect_filled(pill, 8.0, Color32::from_rgb(0x48, 0x50, 0x5c));
    let ink = Tokens::DARK.canvas_ink;
    let label = p.layout_no_wrap(crate::tl!("WCS").to_string(), crate::theme::small(), ink);
    let (gap, chevron) = (4.0, 6.0);
    let left = pill.center().x - (label.size().x + gap + chevron) / 2.0;
    let mid = pill.center().y;
    p.galley(pos2(left, mid - label.size().y / 2.0), label.clone(), ink);
    let x = left + label.size().x + gap;
    p.line(vec![pos2(x, mid - 1.5), pos2(x + chevron / 2.0, mid + 1.5), pos2(x + chevron, mid - 1.5)], Stroke::new(1.2, ink));
}

/// A click on grip `g` (idle): Shift+click makes it hot or cold again; a plain click starts
/// editing it, with the other hot grips when it is one of them.
fn click_grip(app: &mut CadApp, g: (Handle, usize), shift: bool) {
    let hot = &mut app.canvas.hot_grips;
    if shift {
        match hot.iter().position(|x| *x == g) {
            Some(i) => {
                hot.remove(i);
            }
            None => hot.push(g),
        }
        return;
    }
    if !hot.contains(&g) {
        hot.clear();
    }
    hot.retain(|x| *x != g);
    hot.insert(0, g);
    let hs = hot.clone();
    if let Err(e) = app.session.start_grip_edit(&hs) {
        app.canvas.hot_grips.clear();
        app.session.echo(e.to_string());
    }
}

/// The multifunctional options of grip `g` (Add Vertex, Lengthen…; empty: Stretch only).
fn grip_options(app: &CadApp, (h, i): (Handle, usize)) -> Vec<cadcraft_engine::grips::GripAction> {
    let Ok(st) = app.session.state() else { return Vec::new() };
    st.doc.entity(h).map(|e| cadcraft_engine::grips::grip_actions(&e.kind, i)).unwrap_or_default()
}

/// The menu of a multifunctional grip: Stretch and its options. A choice makes the grip hot and
/// runs the option at the grip prompt, as typing its keyword would.
fn grip_menu(app: &mut CadApp, resp: &egui::Response) {
    let Some(g) = app.canvas.grip_menu else { return };
    let options = grip_options(app, g);
    let mut chosen: Option<Option<cadcraft_engine::grips::GripAction>> = None;
    let open = resp
        .context_menu(|ui| {
            let vertex = options.contains(&cadcraft_engine::grips::GripAction::RemoveVertex);
            if ui.button(crate::i18n::t(if vertex { "Stretch Vertex" } else { "Stretch" })).clicked() {
                chosen = Some(None);
                ui.close();
            }
            for a in &options {
                if ui.button(crate::i18n::t(a.label())).clicked() {
                    chosen = Some(Some(*a));
                    ui.close();
                }
            }
        })
        .is_some();
    if !open || chosen.is_some() {
        app.canvas.grip_menu = None;
    }
    let Some(choice) = chosen else { return };
    app.canvas.hot_grips = vec![g];
    let r = app.session.start_grip_edit(&[g]).and_then(|()| match choice {
        Some(a) => app.session.input(Input::Keyword(a.keyword().to_string())),
        None => Ok(()),
    });
    if let Err(e) = r {
        app.canvas.hot_grips.clear();
        app.session.echo(e.to_string());
    }
}

/// Polyline segment midpoint grips are rectangular; vertex grips remain square.
fn grip_rect(kind: &cadcraft_doc::EntityKind, count: usize, index: usize, center: Pos2, size: f32) -> Rect {
    // The grip list interleaves vertices and available segment midpoints, then any remaining vertices.
    let midpoint = matches!(kind, cadcraft_doc::EntityKind::LwPolyline(p) if index % 2 == 1 && index / 2 < count.saturating_sub(p.vertices.len()));
    Rect::from_center_size(center, vec2(size * 2.0, if midpoint { size } else { size * 2.0 }))
}

fn screen_grips(kind: &cadcraft_doc::EntityKind, extrusion: Vec3, xf: &Xf) -> Vec<Pos2> {
    kind.grips3_wcs(extrusion).into_iter().map(|g| xf.to_screen3(g)).collect()
}

/// The grip of a selected object under the cursor, if any: (object, grip index).
fn grip_at(app: &CadApp, xf: &Xf, hover: Option<Pos2>) -> Option<(Handle, usize)> {
    let hp = hover?;
    let st = app.session.state().ok()?;
    let gs = app.session.settings.gripsize as f32;
    let sel = app.session.selection();
    if !app.session.shows_grips(sel.len()) {
        return None;
    }
    for h in sel.iter().take(200) {
        let e = st.doc.entity(*h)?;
        if st.doc.layer(&e.common.layer).is_some_and(|l| l.locked) {
            continue;
        }
        let grips = screen_grips(&e.kind, e.common.extrusion, xf);
        let count = grips.len();
        for (i, sp) in grips.into_iter().enumerate() {
            if grip_rect(&e.kind, count, i, sp, gs).expand(3.0).contains(hp) {
                return Some((*h, i));
            }
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;
    use cadcraft_render::DPrim;

    fn list(handles: &[u64]) -> DisplayList {
        let prim =
            |h| DPrim { handle: Handle(h), color: Rgb(255, 255, 255), aci7: true, lw: 0.0, transparency: 0, kind: Kind::Polyline, start: 0, len: 0 };
        DisplayList { prims: handles.iter().map(|&h| prim(h)).collect(), ..Default::default() }
    }

    fn hs(v: &[u64]) -> Vec<Handle> {
        v.iter().map(|&h| Handle(h)).collect()
    }

    /// A dragged object keeps its transparency in the GPU preview when TRANSPARENCYDISPLAY is
    /// on, and is opaque when it is off.
    #[test]
    fn dragged_objects_keep_their_transparency() {
        let mut d = cadcraft_doc::Drawing::new_metric();
        let common = cadcraft_doc::Common { transparency: cadcraft_doc::Transparency::Percent(50), ..Default::default() };
        let line = cadcraft_doc::Line { a: cadcraft_geom::Vec3::ZERO, b: cadcraft_geom::Vec3::new(10.0, 0.0, 0.0) };
        let h = d.add(&cadcraft_doc::Space::Model, common, cadcraft_doc::EntityKind::Line(line)).unwrap();
        let drag = cadcraft_engine::Drag { handles: vec![h], matrix: cadcraft_geom::Mat3::IDENTITY, extra: Vec::new(), clipboard: false };
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0));
        let xf = Xf { rect, center: Vec2::new(5.0, 0.0), scale: 10.0, camera: None };
        let painter = egui::Painter::new(egui::Context::default(), egui::LayerId::background(), rect);
        // One canvas across the toggle: the cached drag mesh must be rebuilt.
        let mut c = CanvasState::default();
        let mut alpha = |transparency: bool| {
            draw_drag_gpu(&mut c, &painter, &xf, &d, &drag, (&[], 0), Rgb(0, 0, 0), transparency);
            let mesh = c.drag_slot.lock().unwrap().take().unwrap();
            // The first line vertex's colour alpha (after its 2 × f32 position).
            mesh.lines[11]
        };
        assert_eq!(alpha(true), 128);
        assert_eq!(alpha(false), 255);
        assert_eq!(alpha(true), 128);
    }

    /// Previews the session rebuilds with the current properties (the rubber band, copies of
    /// objects) stay opaque even when CLAYER is transparent: they were opaque before transparency
    /// was drawn, and CLAYER's transparency isn't the objects'.
    #[test]
    fn rebuilt_previews_stay_opaque_on_a_transparent_current_layer() {
        let mut s = cadcraft_engine::Session::new();
        let d = s.doc_mut().unwrap();
        d.layers.push(cadcraft_doc::Layer { name: "Glass".into(), transparency: 40, ..Default::default() });
        d.header.set_str("CLAYER", "Glass");
        assert!(s.settings.transparency_display);
        // LINE: the segment from the first point to the cursor.
        s.cmdline("line").unwrap();
        s.cmdline("0,0").unwrap();
        let ents = s.preview(Vec2::new(10.0, 5.0));
        assert!(!ents.is_empty());
        assert_eq!(ents[0].common.layer, "Glass");
        let doc = s.doc().unwrap();
        // Built with transparency, the preview would take CLAYER's 40 %.
        let with = cadcraft_render::build_entities(doc, ents.iter(), &cadcraft_render::Options { transparency: true, ..preview_options(1.0) });
        assert!(with.prims.iter().all(|p| p.transparency == 40));
        let list = rebuilt_preview(doc, ents.iter(), 1.0);
        assert!(!list.prims.is_empty() && list.prims.iter().all(|p| p.transparency == 0));
        s.cancel();
        // MOVE's base-to-cursor rubber band (a drag extra).
        s.execute("line", &serde_json::json!({"points": [[0, 0], [10, 0]]})).unwrap();
        s.cmdline("move").unwrap();
        s.cmdline("all").unwrap();
        s.cmdline("").unwrap();
        s.cmdline("0,0").unwrap();
        let (_, extra) = s.drag(Vec2::new(4.0, 4.0)).unwrap();
        assert!(!extra.is_empty());
        let list = rebuilt_preview(s.doc().unwrap(), extra.iter(), 1.0);
        assert!(!list.prims.is_empty() && list.prims.iter().all(|p| p.transparency == 0));
    }

    #[test]
    fn viewport_highlight_tolerance_is_constant_within_a_zoom_band() {
        assert_eq!(viewport_highlight_tolerance(4.0), viewport_highlight_tolerance(3.0));
        assert_ne!(viewport_highlight_tolerance(4.0), viewport_highlight_tolerance(1.5));
        for s in [0.3, 1.0, 3.0, 4.0, 250.0] {
            assert!(viewport_highlight_tolerance(s) <= 0.5 / s);
        }
    }

    #[test]
    fn selection_area_fill_follows_the_area_effect_settings() {
        let mut s = cadcraft_engine::Settings::default();
        // Window: ACI 150 at 25 %; crossing: ACI 100.
        let rgb = |c: Rgb| Color32::from_rgb(c.0, c.1, c.2);
        assert_eq!(selection_area_fill(&s, false), Some(rgb(cadcraft_color::aci_rgb(150)).gamma_multiply(0.25)));
        assert_eq!(selection_area_fill(&s, true), Some(rgb(cadcraft_color::aci_rgb(100)).gamma_multiply(0.25)));
        s.selectionareaopacity = 100;
        assert_eq!(selection_area_fill(&s, false), Some(rgb(cadcraft_color::aci_rgb(150))));
        s.selectionarea = false;
        assert_eq!(selection_area_fill(&s, false), None, "Indicate selection area off: no fill");
    }

    #[test]
    fn viewport_highlight_is_tessellated_once_per_selection_and_zoom_band() {
        use cadcraft_doc::{Circle, Common, Drawing, EntityKind, Space};
        let mut d = Drawing::new_imperial();
        let circle = |r| EntityKind::Circle(Circle { center: cadcraft_geom::Vec3::new(0.0, 0.0, 0.0), radius: r });
        let a = d.add(&Space::Model, Common::default(), circle(10.0)).unwrap();
        let b = d.add(&Space::Model, Common::default(), circle(5.0)).unwrap();
        let spatial = d
            .add(&Space::Model, Common::default(), EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(2.0, 3.0, 4.0), b: Vec3::new(8.0, 5.0, 12.0) }))
            .unwrap();
        let st = cadcraft_engine::DocState::new(d, "highlight", None);
        let points = |l: &DisplayList| l.prims.iter().map(|p| l.points(p).len()).sum::<usize>();
        let (mut sel, mut hover) = (VpHighlight::default(), VpHighlight::default());
        sel.update(&st, &[a], 10.0);
        let (first, segments) = (sel.list_gen, points(&sel.list));
        assert!(!sel.list.prims.is_empty());
        // Every frame of a pan, zooming within the 2x band, and the hover moving: the same list.
        sel.update(&st, &[a], 10.0);
        sel.update(&st, &[a], 12.0);
        hover.update(&st, &[b], 12.0);
        hover.update(&st, &[a], 12.0);
        assert_eq!(sel.list_gen, first);
        // Zooming in past the band tessellates finer.
        sel.update(&st, &[a], 40.0);
        assert_ne!(sel.list_gen, first);
        assert!(points(&sel.list) > segments);
        // A different selection is rebuilt.
        let zoomed = sel.list_gen;
        sel.update(&st, &[a, b], 40.0);
        assert_ne!(sel.list_gen, zoomed);
        assert_eq!(sel.list.prims.iter().map(|p| p.handle).collect::<std::collections::BTreeSet<_>>().len(), 2);

        sel.update(&st, &[spatial], 40.0);
        assert!(sel.list.prims.is_empty(), "3D LINE highlighting must use the spatial-line screen projection, not a flattened XY primitive");
    }

    #[test]
    fn prim_index_matches_a_scan_and_follows_list_rebuilds() {
        let a = list(&[3, 1, 3, 2, 7, 3]);
        let mut ix = PrimIndex::default();
        assert_eq!(ix.prims(1, &a, &hs(&[3])), vec![0, 2, 5]);
        assert_eq!(ix.prims(1, &a, &hs(&[3])), prims_of(&a, &hs(&[3])));
        assert_eq!(ix.prims(1, &a, &hs(&[2, 1, 2])), vec![1, 3]);
        assert!(ix.prims(1, &a, &hs(&[9])).is_empty());
        assert!(ix.prims(1, &a, &[]).is_empty());
        // A rebuilt list (new generation) is re-indexed.
        let b = list(&[3, 9]);
        assert_eq!(ix.prims(2, &b, &hs(&[9, 3])), vec![0, 1]);
    }

    fn wheel(unit: egui::MouseWheelUnit, dy: f32, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::MouseWheel { unit, delta: vec2(0.0, dy), phase: egui::TouchPhase::Move, modifiers }
    }

    /// Wheel events convert to points as egui does; ⌘/Ctrl (egui's pinch zoom) and ⇧ (a sideways
    /// scroll) don't zoom here, and every notch of the frame counts (#660).
    #[test]
    fn wheel_zoom_reads_every_notch_of_the_frame() {
        use egui::{Modifiers, MouseWheelUnit as U};
        let o = egui::InputOptions::default();
        let none = Modifiers::NONE;
        assert_eq!(wheel_zoom_points(&[wheel(U::Line, 1.0, none)], &o, 500.0), o.line_scroll_speed);
        assert_eq!(wheel_zoom_points(&[wheel(U::Line, -2.0, none)], &o, 500.0), -2.0 * o.line_scroll_speed);
        assert_eq!(wheel_zoom_points(&[wheel(U::Point, 7.5, none)], &o, 500.0), 7.5);
        assert_eq!(wheel_zoom_points(&[wheel(U::Page, 1.0, none)], &o, 500.0), 500.0);
        // Three quick notches in one frame zoom three steps at once.
        let three = [wheel(U::Line, 1.0, none), wheel(U::Line, 1.0, none), wheel(U::Line, 1.0, none)];
        assert_eq!(wheel_zoom_points(&three, &o, 500.0), 3.0 * o.line_scroll_speed);
        assert_eq!(wheel_zoom_points(&[wheel(U::Line, 1.0, Modifiers::COMMAND)], &o, 500.0), 0.0);
        assert_eq!(wheel_zoom_points(&[wheel(U::Line, 1.0, Modifiers::SHIFT)], &o, 500.0), 0.0);
        assert_eq!(wheel_zoom_points(&[wheel(U::Line, f32::NAN, none)], &o, 500.0), 0.0);
        assert_eq!(wheel_zoom_points(&[egui::Event::PointerGone], &o, 500.0), 0.0);
    }

    /// The frame a notch arrives, egui's smoothed scroll holds only part of it (the rest trickles
    /// in over later frames, which made quick notches lag), while the raw reading zooms the
    /// whole notch at once (#660).
    #[test]
    fn a_wheel_notch_zooms_whole_in_its_own_frame() {
        let ctx = egui::Context::default();
        let o = ctx.options(|o| o.input_options);
        let input = egui::RawInput { events: vec![wheel(egui::MouseWheelUnit::Line, 1.0, egui::Modifiers::NONE)], ..Default::default() };
        let mut seen = (0.0, 0.0);
        ctx.run_ui(input, |ui| {
            seen = ui.input(|i| (i.smooth_scroll_delta.y, wheel_zoom_points(&i.raw.events, &o, 500.0)));
        })
        .textures_delta
        .clear();
        let (smoothed, raw) = seen;
        assert_eq!(raw, o.line_scroll_speed, "the whole notch");
        assert!(smoothed < raw, "egui's smoothed delta lags behind: {smoothed} of {raw}");
    }

    #[test]
    fn wheel_step_is_independent_of_line_preview_and_grip_state() {
        let session = cadcraft_engine::Session::new();
        let mut app = CadApp::new(session, crate::Services::default());
        let line = app
            .session
            .add_entity(cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(10.0, 10.0, 10.0) }))
            .unwrap();
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))),
                events,
                time: Some(time),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| app.ui(ui)).textures_delta.clear();
        };
        frame(&mut app, Vec::new());
        frame(&mut app, Vec::new());
        let cursor = app.canvas.rect.unwrap().center();
        let mut notch = |app: &mut CadApp| {
            frame(app, vec![egui::Event::PointerMoved(cursor)]);
            let before = app.session.camera().height;
            frame(app, vec![wheel(egui::MouseWheelUnit::Line, 1.0, egui::Modifiers::NONE)]);
            let after = app.session.camera().height;
            frame(app, Vec::new());
            assert_eq!(app.session.camera().height, after, "no delayed zoom after the notch");
            after / before
        };

        let idle = notch(&mut app);
        assert!(idle < 1.0);
        app.session.start("line").unwrap();
        assert!((notch(&mut app) - idle).abs() < 1e-12);
        app.session.input(Input::Point3(Vec3::ZERO)).unwrap();
        assert!((notch(&mut app) - idle).abs() < 1e-12);
        app.session.cancel();
        assert_eq!(app.session.doc().unwrap().entity_count(), 1);
        app.session.set_selection(vec![line]);
        assert!((notch(&mut app) - idle).abs() < 1e-12);
        app.session.start_grip_edit(&[(line, 0)]).unwrap();
        assert!((notch(&mut app) - idle).abs() < 1e-12);
        app.session.cancel();
        assert_eq!(app.session.doc().unwrap().entity_count(), 1);
    }

    /// The text painted by one frame of the app at `pointer`.
    pub(crate) fn painted_text(app: &mut CadApp, ctx: &egui::Context, pointer: Pos2) -> String {
        fn collect(shape: &Shape, text: &mut String) {
            match shape {
                Shape::Text(s) => {
                    text.push_str(s.galley.text());
                    text.push('\n');
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, text)),
                _ => {}
            }
        }
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))),
            events: vec![egui::Event::PointerMoved(pointer)],
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
        let mut text = String::new();
        out.shapes.iter().for_each(|s| collect(&s.shape, &mut text));
        text
    }

    /// The Dynamic Input distance box shows the cursor's live distance in the drawing's length
    /// units (LUNITS/LUPREC), as DIST and the status bar do (#841).
    #[test]
    fn dynamic_input_distance_follows_the_drawing_units() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        app.session.execute("units", &serde_json::json!({"lunits": 4, "luprec": 4})).unwrap();
        let ctx = egui::Context::default();
        painted_text(&mut app, &ctx, pos2(700.0, 450.0));
        app.session.cmdline("line").unwrap();
        app.session.input(Input::Point(Vec2::ZERO)).unwrap();
        let at = app.canvas.xf.unwrap().to_screen(Vec2::ZERO) + vec2(130.0, -70.0);
        painted_text(&mut app, &ctx, at);
        let text = painted_text(&mut app, &ctx, at);
        let c = app.canvas.cursor.unwrap();
        let arch = |v: f64| cadcraft_engine::units::format_distance(v, 4, 4);
        // The status bar shows X and Y in the same units: the distance must be neither.
        assert!(arch(c.len()) != arch(c.x) && arch(c.len()) != arch(c.y), "{c:?}");
        assert!(text.contains(&arch(c.len())), "no {} in:\n{text}", arch(c.len()));
        // Without the value boxes (a window corner pending) the tooltip shows the distance too.
        app.session.pending_window = Some(cadcraft_engine::PendingWindow { corner: Vec2::ZERO, during_command: true, force_crossing: false });
        let text = painted_text(&mut app, &ctx, at);
        assert!(text.contains(&format!("   {}  <", arch(c.len()))), "no {} in:\n{text}", arch(c.len()));
    }

    /// Simulates the exact vertex position computed by the GPU vertex shader (`to_px` in gpu.rs).
    fn sim_gpu_vertex_screen(xf: &Xf, mesh_origin: Vec2, p: Vec2) -> Pos2 {
        let (xform, offset) = gpu_mesh_xform(mesh_origin, xf.center, xf.camera.as_ref());
        let center = xf.rect.center();
        let p_local = p - mesh_origin;
        let qx = (xform[0] * p_local.x as f32 + xform[2] * p_local.y as f32) + xform[4] + offset[0];
        let qy = (xform[1] * p_local.x as f32 + xform[3] * p_local.y as f32) + xform[5] + offset[1];
        let wx = qx * xf.scale as f32;
        let wy = qy * xf.scale as f32;
        pos2(center.x + wx, center.y - wy)
    }

    #[test]
    fn gpu_mesh_xform_vertical_pan_and_target_z() {
        let rect = Rect::from_min_size(pos2(20.0, 100.0), vec2(1000.0, 800.0));
        let scale = 50.0;
        let mesh_origin = Vec2::new(10.0, 10.0);
        let test_points = [Vec2::new(0.0, 0.0), Vec2::new(10.0, 10.0), Vec2::new(25.5, -14.2), Vec2::new(-30.0, 45.0)];

        // 1. Target Z = 0: verify exact match between GPU shader and OrbitCamera::project_point
        let mut cam_iso = cadcraft_geom::OrbitCamera::default();
        cam_iso.set_preset("swiso");
        cam_iso.target = cadcraft_geom::Vec3::new(5.0, 5.0, 0.0);
        let xf_iso_z0 = Xf { rect, center: cam_iso.target.xy(), scale, camera: Some(cam_iso) };
        for pt in &test_points {
            let gpu = sim_gpu_vertex_screen(&xf_iso_z0, mesh_origin, *pt);
            let cpu = xf_iso_z0.to_screen3(cadcraft_geom::Vec3::new(pt.x, pt.y, 0.0));
            assert!((gpu.x - cpu.x).abs() < 1e-3, "Z=0 mismatch X: gpu={}, cpu={}", gpu.x, cpu.x);
            assert!((gpu.y - cpu.y).abs() < 1e-3, "Z=0 mismatch Y: gpu={}, cpu={}", gpu.y, cpu.y);
        }

        // 2. Positive and negative target.z: verify match remains exact
        for &tz in &[15.5, -28.25] {
            let mut cam_z = cam_iso;
            cam_z.target.z = tz;
            let xf_z = Xf { rect, center: cam_z.target.xy(), scale, camera: Some(cam_z) };
            for pt in &test_points {
                let gpu = sim_gpu_vertex_screen(&xf_z, mesh_origin, *pt);
                let cpu = xf_z.to_screen3(cadcraft_geom::Vec3::new(pt.x, pt.y, 0.0));
                assert!((gpu.x - cpu.x).abs() < 1e-3, "tz={tz} mismatch X: gpu={}, cpu={}", gpu.x, cpu.x);
                assert!((gpu.y - cpu.y).abs() < 1e-3, "tz={tz} mismatch Y: gpu={}, cpu={}", gpu.y, cpu.y);
            }
        }

        // 3. Front view (elevation = 0°): pan vertical +100 px
        let mut cam_front = cadcraft_geom::OrbitCamera::default();
        cam_front.set_preset("front");
        let xf_front_before = Xf { rect, center: cam_front.target.xy(), scale, camera: Some(cam_front) };

        let mut cam_front_after = cam_front;
        cam_front_after.pan(0.0, 100.0, scale);
        let xf_front_after = Xf { rect, center: cam_front_after.target.xy(), scale, camera: Some(cam_front_after) };

        for pt in &test_points {
            let b = sim_gpu_vertex_screen(&xf_front_before, mesh_origin, *pt);
            let a = sim_gpu_vertex_screen(&xf_front_after, mesh_origin, *pt);
            let dy = a.y - b.y;
            assert!((dy - 100.0).abs() < 1e-3, "Front view vertical pan must move +100 px, got {dy}");

            // Verify historical bug reproduction: without -up.z * target.z, displacement was 0.0
            let m = cam_front_after.orient_matrix();
            let to = mesh_origin - cam_front_after.target.xy();
            let f_old = (m.b as f32) * (to.x as f32) + (m.d as f32) * (to.y as f32);
            let p_local = *pt - mesh_origin;
            let qy_old = (m.b as f32) * (p_local.x as f32) + (m.d as f32) * (p_local.y as f32) + f_old;
            let a_old_y = rect.center().y - qy_old * (scale as f32);
            assert!((a_old_y - b.y).abs() < 1e-3, "Old uncorrected formula stayed frozen at 0 px displacement");
        }

        // 4. Isometric view (elevation = 35.2644°): pan vertical +100 px
        let mut cam_swiso_before = cadcraft_geom::OrbitCamera::default();
        cam_swiso_before.set_preset("swiso");
        let xf_swiso_before = Xf { rect, center: cam_swiso_before.target.xy(), scale, camera: Some(cam_swiso_before) };

        let mut cam_swiso_after = cam_swiso_before;
        cam_swiso_after.pan(0.0, 100.0, scale);
        let xf_swiso_after = Xf { rect, center: cam_swiso_after.target.xy(), scale, camera: Some(cam_swiso_after) };

        for pt in &test_points {
            let b = sim_gpu_vertex_screen(&xf_swiso_before, mesh_origin, *pt);
            let a = sim_gpu_vertex_screen(&xf_swiso_after, mesh_origin, *pt);
            let dy = a.y - b.y;
            assert!((dy - 100.0).abs() < 1e-3, "Isometric view vertical pan must move +100 px, got {dy}");

            // Verify historical bug reproduction: without -up.z * target.z, displacement was only 33.33 px
            let m = cam_swiso_after.orient_matrix();
            let to = mesh_origin - cam_swiso_after.target.xy();
            let f_old = (m.b as f32) * (to.x as f32) + (m.d as f32) * (to.y as f32);
            let p_local = *pt - mesh_origin;
            let qy_old = (m.b as f32) * (p_local.x as f32) + (m.d as f32) * (p_local.y as f32) + f_old;
            let a_old_y = rect.center().y - qy_old * (scale as f32);
            assert!(((a_old_y - b.y) - 33.33333).abs() < 0.1, "Old uncorrected formula moved only 33.33 px");
        }
    }

    #[test]
    fn crosshair_modes_selection_vs_point_input() {
        let app = CadApp::new(cadcraft_engine::Session::default(), crate::Services::default());
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let painter = egui::Painter::new(ctx, egui::LayerId::background(), rect);

        // Selection mode: show_crosshair = false, show_pickbox = true
        draw_crosshair(&app, &painter, rect, pos2(400.0, 300.0), false, true, Color32::WHITE);

        // Point input mode: show_crosshair = true, show_pickbox = false
        draw_crosshair(&app, &painter, rect, pos2(400.0, 300.0), true, false, Color32::WHITE);

        // Idle mode with pickfirst: show_crosshair = true, show_pickbox = true
        draw_crosshair(&app, &painter, rect, pos2(400.0, 300.0), true, true, Color32::WHITE);
    }
}

/// The Block Editor's tint, base point and bar.
mod blockedit;
/// The COMPARE overlay.
mod compare;

/// Background rebuilds of the display list for a new view.
mod rebuild;

#[cfg(test)]
mod hatch_pick_tests {
    use cadcraft_engine::Session;
    use cadcraft_geom::{Vec2, Vec3};
    use serde_json::json;

    use super::{Handle, OrbitCamera, Pos2, Rect, Xf, point_on_plane, screen_entity_point, vec2};
    use crate::{CadApp, Services};

    #[test]
    fn hatch_at_finds_a_hatch_under_the_cursor_only() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("rectang", &json!({ "p1": [0, 0], "p2": [10, 10] })).unwrap();
        let hx = app.session.execute("hatch", &json!({ "points": [[5, 5]], "pattern": "SOLID" })).unwrap()["handle"].as_str().unwrap().to_string();
        app.session.execute("line", &json!({ "points": [[20, 0], [30, 0]] })).unwrap();
        let xf = super::Xf {
            rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)),
            center: Vec2::new(5.0, 5.0),
            scale: 10.0,
            camera: None,
        };
        let at = |x: f64, y: f64| super::hatch_at(&app, &xf, xf.to_screen(Vec2::new(x, y))).map(|h| h.hex());
        assert_eq!(at(5.0, 5.0), Some(hx));
        assert_eq!(at(25.0, 0.0), None, "a line is not a hatch");
        assert_eq!(at(60.0, 60.0), None);
    }

    #[test]
    fn solids_are_picked_where_the_view_draws_them() {
        let mut app = CadApp::new(Session::new(), Services::default());
        let mut cube = |x: f64, y: f64, z: f64| {
            let r = app.session.execute("solid.box", &json!({ "origin": [x, y, z], "size": [10, 10, 10] })).unwrap();
            cadcraft_doc::Handle::parse_hex(r["handle"].as_str().unwrap()).unwrap()
        };
        // High above z = 0, one in front of the other as seen from the south-west.
        let (back, front) = (cube(30.0, 30.0, 100.0), cube(0.0, 0.0, 100.0));
        app.session.execute("view.swiso", &json!({})).unwrap();
        let camera = app.session.camera();
        let xf = super::Xf {
            rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)),
            center: Vec2::ZERO,
            scale: 5.0,
            camera: Some(camera),
        };
        let pick = |app: &CadApp, x: f64, y: f64, z: f64| super::screen_projected_pick_at(app, &xf, xf.to_screen3(cadcraft_geom::Vec3::new(x, y, z)));
        // On an edge and, in wireframe, not between them.
        app.session.settings.vscurrent = "2D Wireframe".into();
        assert_eq!(pick(&app, 5.0, 0.0, 110.0), Some(front));
        assert_eq!(pick(&app, 40.0, 35.0, 110.0), Some(back));
        assert_eq!(pick(&app, 2.5, 7.0, 110.0), None);
        // Their shadow on the XY plane is not them.
        assert_eq!(pick(&app, 5.0, 0.0, 0.0), None);
        // With faces painted, the front one.
        app.session.settings.vscurrent = "Conceptual".into();
        assert_eq!(pick(&app, 2.5, 7.0, 110.0), Some(front));
        // A crossing window over the first takes it, and only it.
        let corner = xf.to_screen3(cadcraft_geom::Vec3::new(0.0, 0.0, 110.0));
        let around = egui::vec2(8.0, 8.0);
        assert_eq!(super::screen_window_selection(&app, &xf, corner + around, corner - around), vec![front]);
    }

    #[cfg(test)]
    mod work_plane_cursor_tests {
        use super::super::{Xf, resolve_effective_point};
        use cadcraft_engine::{Input, Session};
        use cadcraft_geom::{DrawingPlane, Vec2, Vec3};
        use egui::{Context, Pos2, Rect, vec2};
        use serde_json::json;

        use crate::{CadApp, Services};

        fn app_on_plane(plane: DrawingPlane, offset: f64) -> CadApp {
            let mut app = CadApp::new(Session::new(), Services::default());
            app.session.execute("view.swiso", &json!({})).unwrap();
            app.session.set_drawing_plane(plane);
            app.session.set_drawing_plane_offset(offset);
            app.session.settings.orthomode = false;
            app.session.settings.osmode = 0;
            app
        }

        fn test_xf(app: &CadApp) -> Xf {
            let state = app.session.state().unwrap();
            Xf {
                rect: Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0)),
                center: state.view().center,
                scale: 50.0,
                camera: Some(app.session.camera()),
            }
        }

        fn resolve_at_screen(app: &mut CadApp, screen: Pos2) -> Option<(Vec2, Vec3)> {
            let xf = test_xf(app);
            let prompt_base = app.session.current_prompt().and_then(|p| p.base);
            let dyn_frame = crate::cmdline::dyn_frame(app);
            resolve_effective_point(app, screen, &xf, &Context::default(), prompt_base, dyn_frame)
        }

        fn resolve_at(app: &mut CadApp, point: Vec3) -> Option<(Vec2, Vec3)> {
            resolve_at_screen(app, test_xf(app).to_screen3(point))
        }

        #[test]
        fn base3_grip_stretch_follows_the_pointer_and_respects_spatial_snaps() {
            use cadcraft_doc::{EntityKind, Line};

            for (manual, snapped) in [(false, false), (false, true), (true, false), (true, true)] {
                let mut app = app_on_plane(DrawingPlane::XY, if manual { 10.0 } else { 0.0 });
                if !manual {
                    app.session.set_drawing_plane_offset_automatic();
                }
                let a = Vec3::new(-4.0, 1.0, 30.0);
                let b = Vec3::new(4.0, 1.0, 30.0);
                let target = app.session.add_entity(EntityKind::Line(Line { a, b })).unwrap();
                let point = Vec3::new(
                    -2.0,
                    5.0,
                    if snapped {
                        20.0
                    } else if manual {
                        10.0
                    } else {
                        30.0
                    },
                );
                if snapped {
                    app.session.settings.osmode = cadcraft_engine::snap::mode::END;
                    app.session.add_entity(EntityKind::Line(Line { a: point, b: point + Vec3::Y * 3.0 })).unwrap();
                }
                app.session.set_selection(vec![target]);
                let mut camera = app.session.camera();
                camera.target = point;
                app.session.set_camera(camera);
                let xf = test_xf(&app);
                let grip = super::super::grip_at(&app, &xf, Some(xf.to_screen3(a))).expect("visible endpoint grip");
                assert_eq!(grip, (target, 0));
                super::super::click_grip(&mut app, grip, false);
                let prompt = app.session.current_prompt().unwrap();
                assert!(prompt.spatial_point);
                assert_eq!(prompt.base3, Some(a));

                let screen = xf.to_screen3(point);
                let resolved = resolve_at_screen(&mut app, screen).expect("cursor resolves");
                assert!(resolved.1.near(point, 1e-5), "{manual} {snapped}: {:?}", resolved.1);
                if snapped {
                    assert_eq!(app.canvas.snap.and_then(|hit| hit.point3), Some(point));
                }
                super::super::store_cursor_resolution(&mut app, Some(resolved));
                let preview = app.session.preview(resolved.0);
                let EntityKind::Line(preview_line) = &preview.first().expect("moved line preview").kind else { panic!("expected line") };
                let expected = if manual && !snapped { point.xy().to3(a.z) } else { point };
                assert!(preview_line.a.near(expected, 1e-5));
                assert_eq!(preview_line.b, b);
                if !manual || snapped {
                    assert!(xf.to_screen3(preview_line.a).distance(screen) < 1.0);
                }
                super::super::submit_canvas_point(&mut app, resolved.1).unwrap();
                let EntityKind::Line(stored) = &app.session.doc().unwrap().entity(target).unwrap().kind else { panic!("expected line") };
                assert_eq!(stored, preview_line);
            }
        }

        #[test]
        fn one_shot_end_retains_the_other_elevation_for_stretch_and_move() {
            use super::super::{store_cursor_resolution, submit_canvas_point};
            use cadcraft_doc::{EntityKind, Line};

            for (mode, point) in
                [("grip stretch", Vec3::new(-2.0, 5.0, 20.0)), ("grip move", Vec3::new(-4.0, 1.0, 20.0)), ("move", Vec3::new(-2.0, 5.0, 20.0))]
            {
                let mut app = app_on_plane(DrawingPlane::XY, 0.0);
                app.session.set_drawing_plane_offset_automatic();
                let a = Vec3::new(-4.0, 1.0, 30.0);
                let b = Vec3::new(4.0, 1.0, 30.0);
                let target = app.session.add_entity(EntityKind::Line(Line { a, b })).unwrap();
                app.session.add_entity(EntityKind::Line(Line { a: point, b: point + Vec3::Y * 3.0 })).unwrap();
                let mut camera = app.session.camera();
                camera.target = point;
                app.session.set_camera(camera);
                if mode == "move" {
                    app.session.start("move").unwrap();
                    app.session.input(Input::Pick(vec![target])).unwrap();
                    app.session.input(Input::Enter).unwrap();
                    app.session.input(Input::Point3(a)).unwrap();
                } else {
                    app.session.start_grip_edit(&[(target, 0)]).unwrap();
                    if mode == "grip move" {
                        app.session.input(Input::Enter).unwrap();
                    }
                }

                app.session.cmdline("_END").unwrap();
                assert_eq!(app.session.snap_override(), Some(cadcraft_engine::snap::mode::END));
                let resolved = resolve_at(&mut app, point).expect("END point");
                assert_eq!(resolved.1, point);
                assert_eq!(app.canvas.snap.and_then(|hit| hit.point3), Some(point));
                store_cursor_resolution(&mut app, Some(resolved));
                let preview = app.session.preview(resolved.0);
                let EntityKind::Line(preview_line) = &preview[0].kind else { panic!("expected line") };
                let other = if mode == "grip stretch" { b } else { b + point - a };
                assert_eq!((preview_line.a, preview_line.b), (point, other), "{mode}");

                submit_canvas_point(&mut app, resolved.1).unwrap();
                assert_eq!(app.session.snap_override(), None);
                let stored = app.session.doc().unwrap().entity(target).unwrap();
                assert_eq!(stored.kind, preview[0].kind, "{mode}");
            }
        }

        #[test]
        fn base3_grip_transform_modes_use_the_same_cursor_for_preview_and_apply() {
            use cadcraft_doc::{EntityKind, Line};
            use cadcraft_geom::Mat3;

            for (steps, matrix) in [
                (1, Mat3::translate(Vec2::new(0.0, 3.0))),
                (2, Mat3::rotate_about(Vec2::ZERO, std::f64::consts::FRAC_PI_2)),
                (3, Mat3::scale_about(Vec2::ZERO, 3.0)),
                (4, Mat3::mirror(Vec2::ZERO, Vec2::new(0.0, 3.0))),
            ] {
                let base = Vec3::new(0.0, 0.0, 30.0);
                let b = Vec3::new(4.0, 1.0, 30.0);
                let mut app = app_on_plane(DrawingPlane::XY, 0.0);
                app.session.set_drawing_plane_offset_automatic();
                let mut camera = app.session.camera();
                camera.target = base;
                app.session.set_camera(camera);
                let target = app.session.add_entity(EntityKind::Line(Line { a: base, b })).unwrap();
                app.session.start_grip_edit(&[(target, 0)]).unwrap();
                for _ in 0..steps {
                    app.session.input(Input::Enter).unwrap();
                }
                let resolved = resolve_at(&mut app, base + Vec3::Y * 3.0).unwrap();
                super::super::store_cursor_resolution(&mut app, Some(resolved));
                let preview = app.session.preview(resolved.0);
                let EntityKind::Line(line) = &preview[0].kind else { panic!("expected line") };
                assert!(line.b.near(matrix.apply(b.xy()).to3(30.0), 1e-5), "mode {steps}");
                super::super::submit_canvas_point(&mut app, resolved.1).unwrap();
                assert_eq!(app.session.doc().unwrap().entity(target).unwrap().kind, preview[0].kind);
            }
        }

        #[test]
        fn base3_grip_reference_and_redefined_base_keep_wcs() {
            use cadcraft_doc::{EntityKind, Line};

            let base = Vec3::new(0.0, 0.0, 30.0);
            let mut s = Session::new();
            let target = s.add_entity(EntityKind::Line(Line { a: base, b: base + Vec3::X })).unwrap();
            s.start_grip_edit(&[(target, 0)]).unwrap();
            for _ in 0..2 {
                s.input(Input::Enter).unwrap();
            }
            s.input(Input::Keyword("Base point".into())).unwrap();
            let new_base = Vec3::new(3.0, 1.0, 40.0);
            s.input(Input::Point3(new_base)).unwrap();
            assert_eq!(s.current_prompt().unwrap().base3, Some(new_base));
            s.input(Input::Keyword("Reference".into())).unwrap();
            let first = Vec3::new(1.0, 2.0, 20.0);
            s.input(Input::Point3(first)).unwrap();
            assert_eq!(s.current_prompt().unwrap().base3, Some(first));
            s.input(Input::Point3(first + Vec3::X)).unwrap();
            assert_eq!(s.current_prompt().unwrap().base3, Some(new_base));
        }

        fn oblique_line_from(base: Vec3) -> CadApp {
            let mut app = CadApp::new(Session::new(), Services::default());
            app.session.execute("view.swiso", &json!({})).unwrap();
            app.session.settings.osmode = 0;
            app.session.settings.orthomode = false;
            app.session.settings.zlock = false;
            app.session.cmdline("line").unwrap();
            app.session.input(Input::Point3(base)).unwrap();
            app
        }

        #[test]
        fn base3_modify_commands_share_the_resolved_destination_with_the_preview() {
            use cadcraft_doc::{EntityKind, Line};
            use cadcraft_geom::Mat3;

            let to = Vec2::new(0.0, 3.0);
            for (command, transform) in [
                ("move", Mat3::translate(to)),
                ("copy", Mat3::translate(to)),
                ("stretch", Mat3::translate(to)),
                ("rotate", Mat3::rotate_about(Vec2::ZERO, std::f64::consts::FRAC_PI_2)),
                ("scale", Mat3::scale_about(Vec2::ZERO, 3.0)),
                ("mirror", Mat3::mirror(Vec2::ZERO, to)),
            ] {
                let mut app = app_on_plane(DrawingPlane::XY, 0.0);
                app.session.set_drawing_plane_offset_automatic();
                let base = Vec3::new(0.0, 0.0, 30.0);
                let end = Vec3::new(3.0, 2.0, 30.0);
                let mut camera = app.session.camera();
                camera.target = base;
                app.session.set_camera(camera);
                let target = app.session.add_entity(EntityKind::Line(Line { a: base, b: end })).unwrap();
                app.session.start(command).unwrap();
                app.session.input(Input::Pick(vec![target])).unwrap();
                app.session.input(Input::Enter).unwrap();
                app.session.input(Input::Point3(base)).unwrap();
                assert_eq!(app.session.current_prompt().unwrap().base3, Some(base), "{command}");

                let resolved = resolve_at(&mut app, to.to3(30.0)).unwrap();
                super::super::store_cursor_resolution(&mut app, Some(resolved));
                let preview = app.session.preview(resolved.0);
                let EntityKind::Line(line) = &preview[0].kind else { panic!("expected line for {command}") };
                assert!(line.a.near(transform.apply(base.xy()).to3(30.0), 1e-5), "{command}: {line:?}");
                assert!(line.b.near(transform.apply(end.xy()).to3(30.0), 1e-5), "{command}: {line:?}");
                let EntityKind::Line(guide) = &preview.last().unwrap().kind else { panic!("expected guide") };
                assert_eq!((guide.a, guide.b), (base, resolved.1));
                assert!(app.session.drag(resolved.0).is_none(), "elevated lines use the WCS preview");

                super::super::submit_canvas_point(&mut app, resolved.1).unwrap();
                if command == "mirror" {
                    app.session.input(Input::Keyword("Yes".into())).unwrap();
                }
                let found = app.session.doc().unwrap().model.iter().any(|e| e.kind == preview[0].kind);
                assert!(found, "{command}: click must commit the preview");
            }
        }

        #[test]
        fn base3_modify_typed_absolute_and_relative_coordinates_keep_planar_semantics() {
            use cadcraft_doc::{EntityKind, Line};

            for (base, to) in [("0,0,30", "2,4,0"), ("0,0,30", "@2,4,9"), ("0,0", "@2,4")] {
                let mut s = Session::new();
                let a = Vec3::new(0.0, 0.0, 30.0);
                let b = Vec3::new(4.0, 2.0, 30.0);
                let target = s.add_entity(EntityKind::Line(Line { a, b })).unwrap();
                s.start("move").unwrap();
                s.input(Input::Pick(vec![target])).unwrap();
                s.input(Input::Enter).unwrap();
                s.cmdline(base).unwrap();
                s.cmdline(to).unwrap();
                let EntityKind::Line(stored) = &s.doc().unwrap().entity(target).unwrap().kind else { panic!("expected line") };
                let delta = Vec3::new(2.0, 4.0, 0.0);
                assert_eq!((stored.a, stored.b), (a + delta, b + delta));
            }
        }

        #[test]
        fn circle_radius_preview_and_click_use_the_elevated_center_plane_in_auto() {
            let mut app = CadApp::new(Session::new(), Services::default());
            app.session.execute("view.swiso", &json!({})).unwrap();
            app.session.set_drawing_plane_offset_automatic();
            app.session.settings.osmode = 0;
            app.session.settings.orthomode = false;
            app.session.settings.polarmode = false;
            app.session.start("circle").unwrap();
            let center = Vec3::new(2.0, 3.0, 30.0);
            app.session.input(Input::Point3(center)).unwrap();
            assert_eq!(app.session.current_prompt().unwrap().base3, Some(center));
            let at = test_xf(&app).to_screen3(center + Vec3::X * 2.0);
            let cursor = resolve_at_screen(&mut app, at).unwrap();
            assert!(cursor.1.near(center + Vec3::X * 2.0, 1e-5));
            super::super::store_cursor_resolution(&mut app, Some(cursor));
            let preview = app.session.preview(cursor.0);
            let circle = preview
                .iter()
                .find_map(|e| match &e.kind {
                    cadcraft_doc::EntityKind::Circle(c) => Some(c.clone()),
                    _ => None,
                })
                .unwrap();
            assert!((circle.radius - 2.0).abs() < 1e-5);
            super::super::submit_canvas_point(&mut app, cursor.1).unwrap();
            assert!(app.session.doc().unwrap().model.iter().any(|e| { matches!(&e.kind, cadcraft_doc::EntityKind::Circle(c) if *c == circle) }));
        }

        #[test]
        fn apparent_snap_follows_the_45_degree_polar_ray_at_a_different_height() {
            use cadcraft_engine::snap::mode;

            let mut app = CadApp::new(Session::new(), Services::default());
            app.session.settings.osmode = mode::APP;
            app.session.settings.aperture = 10.0;
            app.session.settings.orthomode = false;
            app.session.execute("polar", &json!({ "on": true })).unwrap();
            app.session.execute("setvar", &json!({ "name": "POLARANG", "value": 45 })).unwrap();
            app.session.execute("line", &json!({ "points": [[5.0, 3.0, 20.0], [5.0, 7.0, 20.0]] })).unwrap();
            app.session.start("line").unwrap();
            app.session.input(Input::Point3(Vec3::new(0.0, 0.0, 10.0))).unwrap();

            let target = Vec3::new(5.0, 5.0, 20.0);
            let xf = test_xf(&app);
            let pointer = xf.to_screen3(target) + vec2(0.0, 4.0);
            let (_, endpoint) = resolve_at_screen(&mut app, pointer).unwrap();
            assert_eq!(app.canvas.snap.map(|hit| hit.mode), Some(mode::APP));
            assert!(endpoint.near(target, 1e-6), "APP follows the polar guide: {endpoint:?}");
        }

        #[test]
        fn apparent_snap_uses_the_current_horizontal_ortho_direction() {
            use cadcraft_engine::snap::mode;
            use cadcraft_geom::OrbitCamera;

            for (elevation, y, z) in [(std::f64::consts::FRAC_PI_4, 2.0, 8.0), (std::f64::consts::FRAC_PI_2, 0.0, 10.0)] {
                let mut app = CadApp::new(Session::new(), Services::default());
                app.session.set_camera(OrbitCamera { elevation, height: 30.0, ..OrbitCamera::default() });
                app.session.settings.osmode = mode::APP;
                app.session.settings.orthomode = true;
                app.session.settings.axistrack = false;
                app.session.settings.zlock = false;
                app.session.execute("line", &json!({ "points": [[0.0, y - 5.0, z], [0.0, y + 5.0, z]] })).unwrap();
                app.session.start("line").unwrap();
                app.session.input(Input::Point3(Vec3::new(-5.0, 0.0, 10.0))).unwrap();
                let target = Vec3::new(0.0, y, z);
                // Approach across the horizontal guide to distinguish the ortho ray from a free ray.
                let xf = test_xf(&app);
                let pointer = xf.to_screen3(target) + vec2(0.0, 2.0);
                let (_, endpoint) = resolve_at_screen(&mut app, pointer).unwrap();
                assert_eq!(app.canvas.snap.map(|hit| hit.mode), Some(mode::APP));
                assert!(endpoint.near(target, 1e-6));
            }
        }

        #[test]
        fn apparent_snap_marker_preview_and_click_share_the_target_depth() {
            let start = Vec3::new(0.0, 0.0, 30.0);
            let target = Vec3::new(0.0, 4.0, 8.0);
            let camera = super::super::OrbitCamera { target, elevation: std::f64::consts::FRAC_PI_4, height: 50.0, ..Default::default() };
            for (near, parallel, endpoint) in [(true, false, false), (false, false, false), (true, true, false), (true, false, true)] {
                let mut app = CadApp::new(Session::new(), Services::default());
                app.session.set_camera(camera);
                app.session.settings.osmode = cadcraft_engine::snap::mode::APP;
                app.session.settings.aperture = 10.0;
                app.session.settings.orthomode = false;
                app.session.settings.polarmode = false;
                app.session.settings.otrack = false;
                app.session.settings.dynmode = false;
                if endpoint {
                    app.session.settings.osmode |= cadcraft_engine::snap::mode::END;
                }
                let points = if parallel {
                    json!([[0.0, 4.0, 3.0], [0.0, 4.0, 13.0]])
                } else if endpoint {
                    json!([[0.0, 4.0, 8.0], [5.0, 4.0, 8.0]])
                } else {
                    json!([[-5.0, 4.0, 8.0], [5.0, 4.0, 8.0]])
                };
                app.session.execute("line", &json!({ "points": points })).unwrap();
                app.session.start("line").unwrap();
                app.session.input(Input::Point3(start)).unwrap();
                app.session.settings.zlock = true;
                let ctx = Context::default();
                let frame = |app: &mut CadApp, events, time| {
                    app.logic(&ctx);
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))),
                            events,
                            time: Some(time),
                            ..Default::default()
                        },
                        |ui| app.ui(ui),
                    );
                    output.textures_delta.clear();
                    output
                };
                frame(&mut app, Vec::new(), 0.0);
                let center = app.canvas.xf.unwrap().to_screen3(target);
                let pointer = center + vec2(if near { 6.0 } else { 14.0 }, 0.0);
                let output = frame(&mut app, vec![egui::Event::PointerMoved(pointer)], 0.1);
                let expected_mode = if endpoint {
                    Some(cadcraft_engine::snap::mode::END)
                } else if near && !parallel {
                    Some(cadcraft_engine::snap::mode::APP)
                } else {
                    None
                };
                assert_eq!(app.canvas.snap.map(|h| h.mode), expected_mode);
                let painted_marker = output.shapes.iter().any(|clipped| {
                    matches!(&clipped.shape, egui::Shape::Rect(rect)
                        if rect.stroke.color == crate::theme::Tokens::get().snap && rect.rect.center().distance(center) < 0.1)
                });
                assert_eq!(painted_marker, expected_mode.is_some());
                let preview = app.session.preview(app.canvas.cursor.unwrap());
                let cadcraft_doc::EntityKind::Line(preview) = &preview[0].kind else { panic!("expected a LINE preview") };
                let end = preview.b;
                if expected_mode.is_some() {
                    assert!(end.near(target, 1e-6));
                    assert_eq!(end, app.canvas.snap.unwrap().point3.unwrap());
                } else {
                    let xf = app.canvas.xf.unwrap();
                    let free = xf.to_screen3(end);
                    assert_eq!(end.xy(), start.xy(), "the unsnapped point stays on the WCS vertical: {end:?}");
                    assert!((free.y - pointer.y).abs() < 0.1, "the unsnapped preview follows the pointer: {free:?} vs {pointer:?}");
                    assert!((end.z - target.z).abs() > 1.0, "without APP the target depth is ignored: {end:?}");
                }
                let click = |pressed| egui::Event::PointerButton {
                    pos: pointer,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                };
                frame(&mut app, vec![click(true), click(false)], 0.2);
                let doc = app.session.doc().unwrap();
                let segment = doc
                    .model
                    .iter()
                    .find_map(|entity| match &entity.kind {
                        cadcraft_doc::EntityKind::Line(line) if line.a == start => Some(line),
                        _ => None,
                    })
                    .expect("click creates a segment");
                assert!(segment.b.near(end, 1e-6));
            }
        }

        #[test]
        fn soft_axis_tracking_resolves_x_y_and_releases_to_free_cursor() {
            let base = Vec3::new(4.0, -3.0, 8.0);
            for (axis, direction) in [(cadcraft_geom::Axis3D::X, Vec3::new(1.0, 0.0, 0.0)), (cadcraft_geom::Axis3D::Y, Vec3::new(0.0, 1.0, 0.0))] {
                let mut app = oblique_line_from(base);
                let (_, point) = resolve_at(&mut app, base + direction * 3.0).expect("axis point resolves");
                assert_eq!(app.canvas.active_axis_3d, Some(axis));
                assert!(point.dist(base + direction * 3.0) < 1e-5, "{axis:?}: {point:?}");
            }

            let mut app = oblique_line_from(base);
            let xf = test_xf(&app);
            let z_point = base + Vec3::new(0.0, 0.0, 3.0);
            let (_, tracked) = resolve_at(&mut app, z_point).expect("Z axis acquires");
            assert_eq!(app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z));
            let outside = xf.to_screen3(z_point) + egui::vec2(20.0, 0.0);
            let (_, free) = resolve_at_screen(&mut app, outside).expect("free cursor remains resolvable");
            assert_eq!(app.canvas.active_axis_3d, None, "leaving the release radius must clear the guide");
            assert!(free.dist(tracked) > 0.1, "released cursor must return to the untracked plane");
            assert!(app.canvas.snap.is_none(), "leaving the guide must clear its snap candidate");
        }

        #[test]
        fn soft_axis_tracking_has_axis_hysteresis_and_rejects_view_aligned_axes() {
            let app = oblique_line_from(Vec3::ZERO);
            let cam = app.session.camera();
            let base = Vec3::ZERO;
            let screen_x = cam.project_point(Vec3::new(1.0, 0.0, 0.0)) - cam.project_point(base);
            let screen_y = cam.project_point(Vec3::new(0.0, 1.0, 0.0)) - cam.project_point(base);
            let between = (screen_x.normalized() + screen_y.normalized()).normalized() * (12.0 / test_xf(&app).scale);
            let q = cam.project_point(base) + between;
            let retained_x =
                super::super::soft_axis_track(&cam, q, base, test_xf(&app).scale, Some(cadcraft_geom::Axis3D::X), &cadcraft_geom::UcsFrame::WORLD);
            let retained_y =
                super::super::soft_axis_track(&cam, q, base, test_xf(&app).scale, Some(cadcraft_geom::Axis3D::Y), &cadcraft_geom::UcsFrame::WORLD);
            assert_eq!(retained_x.map(|candidate| candidate.0), Some(cadcraft_geom::Axis3D::X));
            assert_eq!(retained_y.map(|candidate| candidate.0), Some(cadcraft_geom::Axis3D::Y));
            let first = super::super::soft_axis_track(&cam, q, base, test_xf(&app).scale, None, &cadcraft_geom::UcsFrame::WORLD);
            let second = super::super::soft_axis_track(&cam, q, base, test_xf(&app).scale, None, &cadcraft_geom::UcsFrame::WORLD);
            assert_eq!(first, second, "ambiguous projected axes must resolve deterministically");

            let distant_base = Vec3::new(0.0, 0.0, 100.0);
            let distant_ground = cam.project_point(Vec3::ZERO);
            let low_zoom = 0.4;
            let distant_z = super::super::soft_axis_track(&cam, distant_ground, distant_base, low_zoom, None, &cadcraft_geom::UcsFrame::WORLD);
            assert!(
                distant_z.is_some_and(|(axis, point, _)| axis == cadcraft_geom::Axis3D::Z && point.dist(Vec3::ZERO) < 1e-6),
                "a visibly long axis remains trackable when one world unit is less than one pixel"
            );

            let x_dir = screen_x.normalized();
            let x_normal = Vec2::new(-x_dir.y, x_dir.x);
            for scale in [25.0, 50.0, 100.0] {
                let seven_pixels = cam.project_point(base) + (x_dir * 30.0 + x_normal * 7.0) / scale;
                let nine_pixels = cam.project_point(base) + (x_dir * 30.0 + x_normal * 9.0) / scale;
                assert_eq!(
                    super::super::soft_axis_track(&cam, seven_pixels, base, scale, None, &cadcraft_geom::UcsFrame::WORLD)
                        .map(|candidate| candidate.0),
                    Some(cadcraft_geom::Axis3D::X),
                    "the acquire radius is pixel-based at zoom scale {scale}"
                );
                assert!(
                    super::super::soft_axis_track(&cam, nine_pixels, base, scale, None, &cadcraft_geom::UcsFrame::WORLD).is_none(),
                    "outside the acquire radius at zoom scale {scale}"
                );
            }

            let mut edge_on = cam;
            edge_on.set_view_dir(Vec3::new(1.0, 0.0, 0.0));
            let axis_projection = edge_on.project_point(Vec3::new(4.0, 0.0, 0.0));
            assert!(
                super::super::soft_axis_track(&edge_on, axis_projection, base, test_xf(&app).scale, None, &cadcraft_geom::UcsFrame::WORLD).is_none(),
                "an axis near-parallel to the view must not acquire an unstable depth"
            );
        }

        #[test]
        fn real_3d_endpoint_snap_precedes_soft_axis_tracking() {
            let mut app = oblique_line_from(Vec3::ZERO);
            let endpoint = Vec3::new(0.0, 0.0, 3.0);
            app.session.execute("line", &json!({"points": [[0.0, 0.0, 3.0], [8.0, 0.0, 3.0]]})).unwrap();
            app.session.settings.osmode = cadcraft_engine::snap::mode::END;

            let (_, point) = resolve_at(&mut app, endpoint).expect("spatial endpoint snap resolves");
            let hit = app.canvas.snap.expect("endpoint snap must be preserved");
            assert_eq!(hit.name, "Endpoint");
            assert_eq!(hit.point3, Some(endpoint));
            assert_eq!(app.canvas.active_axis_3d, None, "entity snap must outrank soft axis tracking");
            assert_eq!(point, endpoint);
        }

        #[test]
        fn locked_dynamic_input_precedes_the_vertical_drop_helper() {
            let base = Vec3::new(4.0, -3.0, 100.0);
            let mut app = oblique_line_from(base);
            app.session.settings.dynpi_cartesian = true;
            app.cmd.buffer = "5,".into();
            let mut xf = test_xf(&app);
            xf.scale = 0.25;
            let screen = xf.to_screen3(Vec3::new(base.x, base.y, 0.0));
            let frame = crate::cmdline::dyn_frame(&app);
            let resolved =
                resolve_effective_point(&mut app, screen, &xf, &Context::default(), Some(base.xy()), frame).expect("locked input resolves");
            assert!(!app.canvas.axis_track_z_zero, "locked dynamic input must prevent vertical drop snap");
            assert!((resolved.1.z - base.z).abs() < 1e-6, "dynamic input keeps the current continuation plane");
        }

        #[test]
        fn explicit_and_dynamic_coordinates_keep_priority_over_axis_tracking() {
            let base = Vec3::new(4.0, -3.0, 8.0);
            let mut app = oblique_line_from(base);
            app.session.settings.dynpi_cartesian = true;
            app.cmd.buffer = "5,".into();
            let (_, locked) = resolve_at(&mut app, base + Vec3::new(1.0, 0.0, 2.0)).expect("dynamic input resolves");
            assert!((locked.x - (base.x + 5.0)).abs() < 1e-6);
            assert_eq!(app.canvas.active_axis_3d, None, "a locked dynamic field suppresses soft tracking");

            app.cmd.buffer = "5,6".into();
            crate::cmdline::submit(&mut app);
            assert_eq!(app.session.last_point3, Vec3::new(5.0, 6.0, base.z), "complete coordinates remain absolute");
            app.cmd.buffer = "@2,3".into();
            crate::cmdline::submit(&mut app);
            assert_eq!(app.session.last_point3, Vec3::new(7.0, 9.0, base.z), "explicit @ coordinates remain relative");
        }

        #[test]
        fn z_zero_capture_uses_the_elevated_base_and_clears_after_acceptance_and_cancel() {
            let base = Vec3::new(2.0, -3.0, 10.0);
            let mut app = oblique_line_from(base);
            let mut cam = app.session.camera();
            cam.target = base;
            cam.height = 35.0;
            app.session.set_camera(cam);

            let ctx = Context::default();
            let screen = Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0)));
            let mut time = 0.0;
            let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
                time += 0.05;
                app.logic(&ctx);
                let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| app.ui(ui));
                out.textures_delta.clear();
            };
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };

            frame(&mut app, Vec::new());
            let xf = app.canvas.xf.expect("canvas transform");
            let zero = Vec3::new(base.x, base.y, 0.0);
            let crossing = xf.to_screen3(zero) + egui::vec2(3.0, 0.0);
            assert!(xf.rect.contains(crossing), "the Z=0 test point must be in the viewport");
            frame(&mut app, vec![egui::Event::PointerMoved(crossing)]);
            assert_eq!(app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z));
            let hit = app.canvas.snap.expect("Z=0 crossing is offered as a snap");
            assert_eq!(hit.name, "Z=0");
            assert_eq!(hit.point3, Some(zero));
            let cursor = app.canvas.cursor3.expect("Z=0 cursor");
            assert_eq!(cursor, zero, "cursor and marker use the exact global Z=0 point");
            let preview = app
                .session
                .preview(app.canvas.cursor.expect("cursor"))
                .into_iter()
                .find_map(|entity| match entity.kind {
                    cadcraft_doc::EntityKind::Line(line) => Some(line.b),
                    _ => None,
                })
                .expect("vertical preview");
            assert_eq!(preview, zero);

            let away = xf.to_screen3(base + Vec3::new(0.0, 0.0, 2.0)) + egui::vec2(3.0, 0.0);
            frame(&mut app, vec![egui::Event::PointerMoved(away)]);
            assert_eq!(app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z));
            assert_ne!(app.canvas.snap.map(|snap| snap.name), Some("Z=0"), "the crossing snap releases while the axis remains acquired");
            assert!(app.canvas.cursor3.is_some_and(|point| point.z > 0.1));

            frame(&mut app, vec![egui::Event::PointerMoved(crossing)]);
            let hit = app.canvas.snap.expect("moving back near the crossing reacquires Z=0");
            assert_eq!(hit.point3, Some(zero));
            assert_eq!(app.canvas.cursor3, Some(zero));
            frame(&mut app, vec![button(crossing, true), button(crossing, false)]);
            frame(&mut app, Vec::new());
            assert_eq!(app.session.last_point3, zero, "click confirms the same Z=0 point as the preview");
            assert_ne!(app.canvas.snap.map(|snap| snap.name), Some("Z=0"), "accepted candidates must not remain stale");

            let next = xf.to_screen3(zero + Vec3::new(0.0, 0.0, 2.0)) + egui::vec2(3.0, 0.0);
            frame(&mut app, vec![egui::Event::PointerMoved(next)]);
            assert_eq!(app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z), "the new base must be evaluated afresh");
            assert_ne!(app.canvas.snap.map(|snap| snap.name), Some("Z=0"), "Z=0 must release away from its crossing");
            assert!(app.canvas.cursor3.is_some_and(|point| point.z.abs() > 0.1));

            frame(
                &mut app,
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
                vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::default(),
                }],
            );
            assert!(app.session.running.is_none(), "Escape cancels LINE");
            assert_eq!(app.canvas.active_axis_3d, None, "cancellation clears the guide");
            assert_ne!(app.canvas.snap.map(|snap| snap.name), Some("Z=0"));
        }

        #[test]
        fn axis_tracking_status_button_toggles_without_changing_ortho_or_v() {
            let mut app = CadApp::new(Session::new(), Services::default());
            app.session.cmdline("line").unwrap();
            let ctx = Context::default();
            let screen = Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0)));
            let mut time = 0.0;
            let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
                time += 0.05;
                app.logic(&ctx);
                let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| app.ui(ui));
                out.textures_delta.clear();
            };
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };

            frame(&mut app, Vec::new());
            let at = Pos2::new(1314.0, 987.0);
            frame(&mut app, vec![egui::Event::PointerMoved(at)]);
            frame(&mut app, vec![button(at, true), button(at, false)]);
            frame(&mut app, Vec::new());
            assert!(!app.session.settings.axistrack, "the visible 3D Axis Tracking button disables the feature");
            assert!(!app.session.settings.orthomode);
            assert!(!app.session.settings.zlock);

            frame(&mut app, vec![egui::Event::PointerMoved(at)]);
            frame(&mut app, vec![button(at, true), button(at, false)]);
            frame(&mut app, Vec::new());
            assert!(app.session.settings.axistrack, "the same control re-enables tracking");
        }

        #[test]
        fn oblique_mouse_tracking_resolves_the_real_z_axis() {
            let mut sess = Session::new();
            let _ = sess.new_drawing(false);
            let mut app = CadApp::new(sess, Services::default());
            app.session.execute("view.swiso", &json!({})).unwrap();
            app.session.settings.osmode = 0;
            app.session.settings.orthomode = false;
            app.session.settings.zlock = false;
            app.session.cmdline("line").unwrap();

            let ctx = Context::default();
            let screen = Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0)));
            let mut time = 0.0;
            let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
                time += 0.05;
                app.logic(&ctx);
                let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| app.ui(ui));
                out.textures_delta.clear();
            };
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };

            frame(&mut app, Vec::new());
            let xf = app.canvas.xf.expect("canvas transform");
            let base_screen = Pos2::new(800.0, 500.0);
            frame(&mut app, vec![egui::Event::PointerMoved(base_screen)]);
            frame(&mut app, vec![button(base_screen, true), button(base_screen, false)]);
            frame(&mut app, Vec::new());
            assert!(app.session.current_prompt().and_then(|prompt| prompt.base3).is_some(), "mouse click must begin the continuation prompt");
            let base = app.session.last_point3;

            let target = xf.to_screen3(base + Vec3::new(0.0, 0.0, 2.0)) + egui::vec2(4.0, 0.0);
            assert!(xf.rect.contains(target), "test target must be inside canvas: target={target:?}, rect={:?}", xf.rect);
            frame(&mut app, vec![egui::Event::PointerMoved(target)]);
            let resolved = app.canvas.cursor3.unwrap_or_else(|| panic!("oblique cursor resolves at {target:?}"));
            assert!(
                (resolved.x - base.x).abs() < 1e-6 && (resolved.y - base.y).abs() < 1e-6 && (resolved.z - (base.z + 2.0)).abs() < 1e-4,
                "near-projection cursor must resolve onto the global +Z axis, got {resolved:?}"
            );
            assert_eq!(app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z));

            let preview = app
                .session
                .preview(app.canvas.cursor.expect("cursor"))
                .into_iter()
                .find_map(|entity| match entity.kind {
                    cadcraft_doc::EntityKind::Line(line) => Some(line.b),
                    _ => None,
                })
                .expect("line preview endpoint");
            assert!(preview.dist(resolved) < 1e-6, "preview must use the acquired 3D point");

            frame(&mut app, vec![button(target, true), button(target, false)]);
            frame(&mut app, Vec::new());
            assert!(app.session.last_point3.dist(resolved) < 1e-6, "mouse click must accept the previewed 3D point");
            frame(
                &mut app,
                vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::default(),
                }],
            );
            frame(
                &mut app,
                vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::default(),
                }],
            );
            assert!(app.session.running.is_none(), "Enter with an empty buffer must finish LINE");
            let line = app
                .session
                .doc()
                .unwrap()
                .space(&cadcraft_doc::Space::Model)
                .unwrap()
                .iter()
                .find_map(|entity| match &entity.kind {
                    cadcraft_doc::EntityKind::Line(line) => Some(line),
                    _ => None,
                })
                .expect("confirmed line");
            assert!(line.a.dist(base) < 1e-6 && line.b.dist(resolved) < 1e-6);
        }

        #[test]
        fn dynamic_input_uses_local_coordinates_on_each_work_plane() {
            for (plane, offset) in [(DrawingPlane::XY, 12.5), (DrawingPlane::XZ, -7.25), (DrawingPlane::YZ, 3.75)] {
                let mut app = app_on_plane(plane, offset);
                app.session.settings.dynpi_cartesian = true;
                app.session.start("line").unwrap();
                app.cmd.buffer = "5,".into();

                let first_target = plane.embed(Vec2::new(5.0, 7.0), offset);
                let (_, first) = resolve_at(&mut app, first_target).expect("first point resolves");
                assert!(first.dist(first_target) < 1e-4, "first dynamic point on {plane:?}: {first:?}");

                let base = plane.embed(Vec2::new(10.0, 20.0), offset);
                app.session.input(Input::Point3(base)).unwrap();
                assert_eq!(
                    app.session.current_prompt().and_then(|p| p.base),
                    Some(Vec2::new(10.0, 20.0)),
                    "LINE prompt base uses local plane coordinates for {plane:?}; active plane={:?}, prompt base3={:?}",
                    app.session.drawing_plane(),
                    app.session.current_prompt().and_then(|p| p.base3),
                );
                let next_target = plane.embed(Vec2::new(15.0, 27.0), offset);
                let (_, next) = resolve_at(&mut app, next_target).expect("continuation resolves");
                assert!(next.dist(next_target) < 1e-4, "continuation dynamic point on {plane:?}: {next:?}");
            }
        }

        #[test]
        fn parallel_work_plane_ray_does_not_create_a_fallback_point() {
            let mut app = app_on_plane(DrawingPlane::XZ, 14.0);
            app.session.execute("view.top", &json!({})).unwrap();
            app.session.start("line").unwrap();
            assert!(resolve_at(&mut app, Vec3::new(2.0, 14.0, 3.0)).is_none());
            assert!(app.canvas.parallel_plane_warning);
        }

        #[test]
        fn global_z0_mode_projects_the_preview_and_consumes_one_mouse_point() {
            let mut app = app_on_plane(DrawingPlane::XZ, 17.0);
            app.session.settings.axistrack = true;
            app.session.start("line").unwrap();
            let base = Vec3::new(4.0, 17.0, 100.0);
            app.session.input(Input::Point3(base)).unwrap();
            app.session.input(Input::Keyword("Z=0".into())).unwrap();
            app.session.settings.zlock = true;
            app.session.settings.orthomode = true;

            let target = Vec3::new(30.0, 40.0, 0.0);
            let resolved = resolve_at(&mut app, target).expect("camera ray intersects global Z=0");
            assert!(resolved.1.dist(target) < 1e-5, "expected {target:?}, got {:?}", resolved.1);
            assert_eq!(resolved.1.z, 0.0);
            assert_eq!(app.canvas.active_axis_3d, None, "soft axis tracking must not constrain the ground point");
            super::super::store_cursor_resolution(&mut app, Some(resolved));
            let preview = app.session.preview(resolved.0);
            assert!(
                preview
                    .iter()
                    .any(|entity| { matches!(&entity.kind, cadcraft_doc::EntityKind::Line(line) if line.a == base && line.b == resolved.1) }),
                "preview and resolved point must use the same WCS endpoint"
            );

            app.session.input(Input::Point3(resolved.1)).unwrap();
            assert!(!app.session.current_prompt().unwrap().global_xy_zero, "the mouse point consumes the option");
            assert!(app.session.settings.zlock && app.session.settings.orthomode, "temporary plane mode does not change ORTHO or V");
            assert_eq!(app.session.drawing_plane(), DrawingPlane::XZ);
            assert!(app.session.drawing_plane_offset_is_manual());
            assert_eq!(app.session.drawing_plane_offset(), 17.0);
            let line = app.session.doc().unwrap().model.iter().last().unwrap();
            let cadcraft_doc::EntityKind::Line(line) = &line.kind else { panic!("expected line") };
            assert_eq!((line.a, line.b), (base, resolved.1));

            app.session.settings.zlock = false;
            app.session.settings.orthomode = false;
            let normal_target = Vec3::new(50.0, 17.0, 30.0);
            let (_, normal_point) = resolve_at(&mut app, normal_target).expect("normal work plane resumes");
            assert!(normal_point.dist(normal_target) < 1e-5, "expected {normal_target:?}, got {normal_point:?}");
        }

        #[test]
        fn global_z0_mode_rejects_elevated_snaps_and_accepts_real_ground_endpoints() {
            let mut app = app_on_plane(DrawingPlane::XY, 12.0);
            app.session.start("line").unwrap();
            app.session.input(Input::Point3(Vec3::new(0.0, 0.0, 100.0))).unwrap();
            app.session.input(Input::Keyword("Z=0".into())).unwrap();
            app.session.settings.osmode = cadcraft_engine::snap::mode::END;
            let elevated = Vec3::new(20.0, 30.0, 50.0);
            let ground = Vec3::new(60.0, 40.0, 0.0);
            for (a, b) in [(Vec3::new(10.0, 20.0, 30.0), elevated), (Vec3::new(55.0, 40.0, 0.0), ground)] {
                app.session
                    .doc_mut()
                    .unwrap()
                    .add(&cadcraft_doc::Space::Model, cadcraft_doc::Common::default(), cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a, b }))
                    .unwrap();
            }

            let elevated_point = resolve_at(&mut app, elevated).expect("free ground ray still resolves");
            assert_eq!(elevated_point.1.z, 0.0);
            assert_ne!(elevated_point.1, elevated, "an elevated endpoint is never projected to the ground");
            assert!(app.canvas.snap.is_none(), "elevated object snap is not accepted");

            let ground_point = resolve_at(&mut app, ground).expect("ground endpoint resolves");
            assert_eq!(ground_point.1, ground);
            assert_eq!(app.canvas.snap.and_then(|hit| hit.point3), Some(ground), "a real ground endpoint may snap");
        }

        #[test]
        fn parallel_global_z0_ray_clears_the_visible_cursor_instead_of_reusing_it() {
            let mut app = app_on_plane(DrawingPlane::XY, 0.0);
            app.session.start("line").unwrap();
            app.session.input(Input::Point3(Vec3::new(3.0, 4.0, 100.0))).unwrap();
            app.session.input(Input::Keyword("Z=0".into())).unwrap();

            let visible = resolve_at(&mut app, Vec3::new(20.0, 30.0, 0.0));
            assert!(visible.is_some(), "oblique view has a ground-plane intersection");
            app.canvas.cursor3 = visible.map(|(_, point)| point);

            let mut camera = app.session.camera();
            camera.set_preset("front");
            app.session.set_camera(camera);
            let point = resolve_at(&mut app, Vec3::new(20.0, 30.0, 0.0));
            super::super::store_cursor_resolution(&mut app, point);
            assert!(point.is_none(), "front view ray is parallel to global Z=0");
            assert!(app.canvas.parallel_plane_warning);
            assert!(app.canvas.cursor3.is_none(), "no old cursor may be reused");
            assert!(app.canvas.snap.is_none());

            app.session.input(Input::Keyword("Free".into())).unwrap();
            assert!(!app.session.current_prompt().unwrap().global_xy_zero, "the visible prompt option can disable the mode");
        }

        #[test]
        fn automatic_principal_views_choose_the_visible_coordinate_plane() {
            for (preset, plane) in [
                ("top", DrawingPlane::XY),
                ("bottom", DrawingPlane::XY),
                ("front", DrawingPlane::XZ),
                ("back", DrawingPlane::XZ),
                ("left", DrawingPlane::YZ),
                ("right", DrawingPlane::YZ),
            ] {
                let mut app = CadApp::new(Session::new(), Services::default());
                app.session.execute(&format!("view.{preset}"), &json!({})).unwrap();
                app.session.settings.osmode = 0;
                app.session.settings.orthomode = false;
                app.session.start("line").unwrap();
                assert!(!app.session.drawing_plane_is_manual(), "{preset} must use automatic plane selection");
                assert_eq!(app.session.drawing_plane(), plane, "{preset}");
                assert_eq!(app.session.effective_drawing_plane_offset(), 0.0, "{preset} free points start at global zero");

                let first = plane.embed(Vec2::new(4.0, 6.0), 0.0);
                let resolved_first = resolve_at(&mut app, first).expect("free point resolves in a principal view");
                assert!(resolved_first.1.dist(first) < 1e-5, "{preset}: {:?}", resolved_first.1);
                app.session.input(Input::Point3(resolved_first.1)).unwrap();

                let next = plane.embed(Vec2::new(9.0, 11.0), plane.normal_offset(first));
                let resolved_next = resolve_at(&mut app, next).expect("continuation resolves in a principal view");
                assert!(resolved_next.1.dist(next) < 1e-5, "{preset}: {:?}", resolved_next.1);
            }
        }

        struct SpatialProbe(cadcraft_engine::Prompt);

        impl cadcraft_engine::Interactive for SpatialProbe {
            fn name(&self) -> &'static str {
                "SPATIALPROBE"
            }
            fn prompt(&self, _: &Session) -> cadcraft_engine::Prompt {
                self.0.clone()
            }
            fn input(&mut self, _: &mut Session, _: Input) -> cadcraft_engine::Result<cadcraft_engine::Step> {
                Ok(cadcraft_engine::Step::Continue)
            }
        }

        fn start_probe(app: &mut CadApp, prompt: cadcraft_engine::Prompt) {
            let before = app.session.state().unwrap().doc.clone();
            app.session.running = Some(cadcraft_engine::Running {
                id: "spatial-probe".into(),
                machine: Box::new(SpatialProbe(prompt)),
                before,
                selection_before: Vec::new(),
            });
        }

        #[test]
        fn base3_resolver_shifts_an_inclined_ucs_and_rejects_an_edge_on_plane() {
            use cadcraft_engine::{Accept, Prompt};
            use cadcraft_geom::UcsFrame;

            let mut app = app_on_plane(DrawingPlane::XY, 0.0);
            app.session.set_drawing_plane_offset_automatic();
            let y = Vec3::new(0.0, 1.0, 1.0).normalized();
            let normal = Vec3::X.cross(y);
            let ucs = UcsFrame::new(Vec3::new(2.0, 3.0, 4.0), Vec3::X, y, normal);
            app.session.set_ucs(ucs).unwrap();
            let base = ucs.origin + normal * 30.0;
            let expected = base + Vec3::X * 2.0 + y;
            let mut camera = app.session.camera();
            camera.target = expected;
            app.session.set_camera(camera);
            start_probe(&mut app, Prompt::new("Point", Accept::POINT).base3(base).spatial_point());
            assert!(resolve_at(&mut app, expected).unwrap().1.near(expected, 1e-5));

            app.session.set_drawing_plane_offset(10.0);
            let legacy_manual = ucs.origin + Vec3::X * 2.0 + y;
            assert!(resolve_at(&mut app, legacy_manual).unwrap().1.near(legacy_manual, 1e-5));
            app.session.set_drawing_plane_offset_automatic();
            app.session.set_ucs(UcsFrame::WORLD).unwrap();
            app.session.execute("view.front", &json!({})).unwrap();
            assert!(resolve_at_screen(&mut app, Pos2::new(500.0, 400.0)).is_none());
        }

        #[test]
        fn base3_resolver_preserves_legacy_line_and_pline_auto_points() {
            for command in ["line", "pline"] {
                let mut app = app_on_plane(DrawingPlane::XY, 0.0);
                app.session.set_drawing_plane_automatic();
                app.session.set_drawing_plane_offset_automatic();
                app.session.settings.axistrack = false;
                app.session.start(command).unwrap();
                let first = Vec3::new(3.0, 4.0, 30.0);
                app.session.input(Input::Point3(first)).unwrap();
                let prompt = app.session.current_prompt().unwrap();
                assert!(!prompt.spatial_point);
                assert_eq!(prompt.base3, Some(first));
                let expected = Vec3::new(2.0, -1.0, 0.0);
                let resolved = resolve_at(&mut app, expected).expect("legacy point");
                if command == "line" {
                    assert!(resolved.1.near(expected, 1e-5), "{command}: {resolved:?}");
                    assert!(resolved.0.near(expected.xy(), 1e-5));
                } else {
                    assert!((resolved.1.z - 30.0).abs() < 1e-5, "{command}: {resolved:?}");
                }
            }
        }

        #[test]
        fn trim_none_oblique_auto_cuts_pointer_drawn_lines_and_circles_on_xy() {
            use super::super::{screen_entity_point, store_cursor_resolution, submit_canvas_point};
            use cadcraft_doc::EntityKind;

            for (circle, noise) in [(false, 0.0), (true, 0.0), (false, 1e-6), (true, 1e-6)] {
                let mut app = app_on_plane(DrawingPlane::XY, 0.0);
                app.session.set_drawing_plane_automatic();
                app.session.set_drawing_plane_offset_automatic();
                app.session.settings.axistrack = false;
                let draw = |app: &mut CadApp, command, a, b| {
                    app.session.start(command).unwrap();
                    for p in [a, b] {
                        let resolved = resolve_at(app, p).expect("free Auto point");
                        assert_eq!(resolved.1.z, p.z);
                        store_cursor_resolution(app, Some(resolved));
                        submit_canvas_point(app, resolved.1).unwrap();
                    }
                    if command == "line" {
                        app.session.input(Input::Enter).unwrap();
                    }
                };
                let target_right = Vec3::new(4.0, 0.0, 0.0);
                let (a, b) = if circle {
                    draw(&mut app, "circle", Vec3::ZERO, target_right);
                    (Vec3::new(-7.0, 0.0, noise), Vec3::new(7.0, 0.0, noise))
                } else {
                    draw(&mut app, "line", -target_right, target_right);
                    (Vec3::new(0.0, -4.0, noise), Vec3::new(0.0, 4.0, noise))
                };
                let target = app.session.doc().unwrap().model.iter().next().unwrap().handle;
                if noise != 0.0 {
                    app.session.settings.osmode = cadcraft_engine::snap::mode::NOD;
                    for p in [a, b] {
                        app.session.add_entity(EntityKind::Point(cadcraft_doc::Point { p, angle: 0.0 })).unwrap();
                    }
                }
                draw(&mut app, "line", a, b);
                app.session.settings.osmode = 0;
                app.session.start("trim").unwrap();
                let at = if circle { Vec3::new(0.0, 4.0, 0.0) } else { Vec3::new(-2.0, 0.0, 0.0) };
                let xf = test_xf(&app);
                let pick = screen_entity_point(&app, &xf, xf.to_screen3(at)).unwrap();
                let Input::EntityPoint { handle: Some(h), point, point3 } = pick else { panic!("expected projected target") };
                assert_eq!(h, target);
                app.session.is_interactive_ui = true;
                app.session.cursor_entity_point = Some((h, point, point3));
                let preview = app.session.preview(point);
                assert_eq!(preview.len(), 1);
                app.session.input(pick).unwrap();
                let doc = app.session.doc().unwrap();
                assert!(doc.entity(target).is_none());
                assert_eq!(doc.model.iter().filter(|e| !matches!(e.kind, EntityKind::Point(_))).count(), 2);
                assert_eq!(doc.model.iter().any(|e| matches!(e.kind, EntityKind::Arc(_))), circle);
            }
        }

        #[test]
        fn automatic_oblique_plane_ignores_camera_target_depth_and_uses_reference_depth() {
            let mut app = CadApp::new(Session::new(), Services::default());
            app.session.execute("view.swiso", &json!({})).unwrap();
            let mut camera = app.session.camera();
            camera.target = Vec3::new(31.0, -17.0, 50.0);
            app.session.set_camera(camera);
            app.session.settings.osmode = 0;
            app.session.settings.orthomode = false;
            app.session.start("line").unwrap();
            assert!(!app.session.drawing_plane_is_manual());
            assert_eq!(app.session.drawing_plane(), DrawingPlane::XY);

            let resolve_at_center = |app: &mut CadApp| {
                let state = app.session.state().unwrap();
                let xf = Xf {
                    rect: Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0)),
                    center: state.view().center,
                    scale: 50.0,
                    camera: Some(app.session.camera()),
                };
                let screen = xf.rect.center();
                let prompt_base = app.session.current_prompt().and_then(|p| p.base);
                resolve_effective_point(app, screen, &xf, &Context::default(), prompt_base, None)
            };
            let first = resolve_at_center(&mut app).expect("oblique free point resolves on XY");
            assert_eq!(first.1.z, 0.0, "camera target Z must not choose free-point depth");
            let mut moved_camera = app.session.camera();
            moved_camera.target.z = 90.0;
            app.session.set_camera(moved_camera);
            let after_target_move = resolve_at_center(&mut app).expect("free point remains resolvable after camera movement");
            assert_eq!(after_target_move.1.z, 0.0, "unreferenced free-point depth stays at the origin");

            app.session.input(Input::Point3(Vec3::new(3.0, 4.0, 12.0))).unwrap();
            let referenced = resolve_at_center(&mut app).expect("continuation resolves on global Z=0");
            assert_eq!(referenced.1.z, 0.0, "free oblique continuation falls back to global Z=0");

            let mut moved_camera = app.session.camera();
            moved_camera.target.z = 120.0;
            app.session.set_camera(moved_camera);
            let after_camera_move = resolve_at_center(&mut app).expect("reference plane survives camera movement");
            assert_eq!(after_camera_move.1.z, 0.0, "free oblique continuation stays at global Z=0");
        }

        #[test]
        fn automatic_oblique_spatial_snap_preserves_wcs_and_continuation_depth() {
            let mut app = CadApp::new(Session::new(), Services::default());
            app.session.execute("view.swiso", &json!({})).unwrap();
            let base = Vec3::ZERO;
            let endpoint = Vec3::new(4.0, 12.0, 6.0);
            app.session.execute("line", &json!({"points": [[100.0, 100.0, 100.0], [4.0, 12.0, 6.0]]})).unwrap();
            app.session.settings.osmode = cadcraft_engine::snap::mode::END;
            app.session.start("line").unwrap();
            app.session.input(Input::Point3(base)).unwrap();

            let resolved = resolve_at(&mut app, endpoint).expect("spatial endpoint snap resolves in automatic oblique mode");
            assert_eq!(resolved.1, endpoint);
            let hit = app.canvas.snap.expect("captured endpoint remains an OSNAP");
            app.session.input_snapped(hit).unwrap();
            let free_next = resolve_at(&mut app, Vec3::new(6.0, 9.0, endpoint.z)).expect("free continuation resolves on global Z=0");
            assert_eq!(free_next.1.z, 0.0, "free continuation forms diagonal to ground Z=0");
            super::super::store_cursor_resolution(&mut app, Some(free_next));
            let preview = app
                .session
                .preview(free_next.0)
                .into_iter()
                .find_map(|entity| match entity.kind {
                    cadcraft_doc::EntityKind::Line(line) => Some(line),
                    _ => None,
                })
                .expect("free continuation preview");
            assert!(preview.a.dist(endpoint) < 1e-5);
            assert!(preview.b.dist(free_next.1) < 1e-5);
            app.session.input(Input::Point3(free_next.1)).unwrap();
            app.session.input(Input::Enter).unwrap();
            let confirmed = app
                .session
                .doc()
                .unwrap()
                .model
                .iter()
                .last()
                .and_then(|entity| match &entity.kind {
                    cadcraft_doc::EntityKind::Line(line) => Some(line),
                    _ => None,
                })
                .expect("confirmed continuation");
            assert!(confirmed.a.dist(endpoint) < 1e-5);
            assert!(confirmed.b.dist(preview.b) < 1e-5);
        }

        #[test]
        fn spatial_endpoint_snap_remains_a_wcs_capture_off_the_work_plane() {
            let mut app = app_on_plane(DrawingPlane::XZ, 9.0);
            let endpoint = Vec3::new(4.0, 12.0, 6.0);
            app.session.execute("line", &json!({"points": [[100.0, 100.0, 100.0], [4.0, 12.0, 6.0]]})).unwrap();
            app.session.settings.osmode = cadcraft_engine::snap::mode::END;
            app.session.start("line").unwrap();
            let base = DrawingPlane::XZ.embed(Vec2::ZERO, 9.0);
            app.session.input(Input::Point3(base)).unwrap();

            let resolved = resolve_at(&mut app, endpoint).expect("3D endpoint snap resolves");
            let hit = app.canvas.snap.expect("3D endpoint candidate");
            let captured = resolved.1;
            assert_eq!(captured, endpoint, "3D endpoint snaps stay at their captured WCS point");
            assert_ne!(captured.y, app.session.drawing_plane_offset());

            super::super::store_cursor_resolution(&mut app, Some(resolved));
            let preview = app.session.preview(resolved.0);
            let preview_line = preview
                .iter()
                .find_map(|entity| match &entity.kind {
                    cadcraft_doc::EntityKind::Line(line) => Some(line),
                    _ => None,
                })
                .expect("LINE preview");
            assert_eq!(preview_line.b, endpoint);
            app.session.input_snapped(hit).unwrap();
            app.session.input(Input::Enter).unwrap();

            let doc = app.session.doc().unwrap();
            let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
            let confirmed = store
                .iter()
                .last()
                .and_then(|entity| match &entity.kind {
                    cadcraft_doc::EntityKind::Line(line) => Some(line),
                    _ => None,
                })
                .expect("confirmed LINE");
            assert_eq!(confirmed.b, endpoint, "spatial endpoint confirmation remains at the WCS point");
        }

        #[test]
        fn ordinary_2d_midpoint_snap_remains_available_in_xy() {
            let mut app = app_on_plane(DrawingPlane::XY, 0.0);
            app.session.execute("line", &json!({"points": [[0.0, 0.0], [10.0, 10.0]]})).unwrap();
            app.session.settings.osmode = cadcraft_engine::snap::mode::MID;
            app.session.start("line").unwrap();
            app.session.input(Input::Point3(Vec3::ZERO)).unwrap();

            let midpoint = Vec3::new(5.0, 5.0, 0.0);
            let resolved = resolve_at(&mut app, midpoint).expect("XY midpoint snap resolves");
            let hit = app.canvas.snap.expect("XY midpoint candidate remains available");
            assert_eq!(hit.mode, cadcraft_engine::snap::mode::MID);
            assert_eq!(hit.point, midpoint.xy());
            assert_eq!(resolved.1, midpoint);

            super::super::store_cursor_resolution(&mut app, Some(resolved));
            let preview = app.session.preview(resolved.0);
            let preview_line = preview
                .iter()
                .find_map(|entity| match &entity.kind {
                    cadcraft_doc::EntityKind::Line(line) => Some(line),
                    _ => None,
                })
                .expect("LINE preview");
            assert_eq!(preview_line.b, midpoint);
            app.session.input_snapped(hit).unwrap();
            app.session.input(Input::Enter).unwrap();

            let doc = app.session.doc().unwrap();
            let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
            let confirmed = store
                .iter()
                .last()
                .and_then(|entity| match &entity.kind {
                    cadcraft_doc::EntityKind::Line(line) => Some(line),
                    _ => None,
                })
                .expect("confirmed LINE");
            assert_eq!(confirmed.b, midpoint, "XY midpoint confirmation matches the preview");
        }

        #[test]
        fn non_xy_2d_snap_does_not_offer_a_point_from_another_plane() {
            for (plane, offset) in [(DrawingPlane::XZ, -6.0), (DrawingPlane::YZ, 8.0)] {
                let mut app = app_on_plane(plane, offset);
                app.session.execute("line", &json!({"points": [[0.0, 0.0], [10.0, 10.0]]})).unwrap();
                app.session.settings.osmode = cadcraft_engine::snap::mode::MID;
                app.session.start("line").unwrap();
                let base = plane.embed(Vec2::ZERO, offset);
                app.session.input(Input::Point3(base)).unwrap();

                let midpoint = Vec3::new(5.0, 5.0, 0.0);
                let plane_point = plane.embed(Vec2::new(5.0, 5.0), offset);
                let state = app.session.state().unwrap();
                let xf = Xf {
                    rect: Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0)),
                    center: state.view().center,
                    scale: 50.0,
                    camera: Some(app.session.camera()),
                };
                let entity_screen = xf.to_screen3(midpoint);
                let wrong_capture_screen = xf.to_screen3(plane_point);
                assert_ne!(entity_screen, wrong_capture_screen, "the real midpoint and {plane:?} point project separately");
                let at_entity = resolve_effective_point(&mut app, entity_screen, &xf, &Context::default(), Some(Vec2::ZERO), None)
                    .expect("free work-plane point resolves at the entity's projected midpoint");
                assert!(app.canvas.snap.is_none(), "the 2D midpoint must not claim the entity's projected WCS point on {plane:?}");
                assert!(at_entity.1.dist(midpoint) > 1e-4, "work-plane free point is distinct from the off-plane entity point");

                app.canvas.cursor = Some(Vec2::new(123.0, 456.0));
                app.canvas.snap_tab = true;
                app.canvas.snap = Some(cadcraft_engine::snap::SnapHit {
                    point: Vec2::new(5.0, 5.0),
                    point3: None,
                    mode: cadcraft_engine::snap::mode::MID,
                    name: "Midpoint",
                    viewport: None,
                    deferred: None,
                });
                let raw = resolve_effective_point(&mut app, wrong_capture_screen, &xf, &Context::default(), Some(Vec2::ZERO), None)
                    .expect("free work-plane point resolves");
                let candidate = app.canvas.snap;
                let marker_screen = candidate.map(|hit| if let Some(p3) = hit.point3 { xf.to_screen3(p3) } else { xf.to_screen(hit.point) });
                assert!(
                    candidate.is_none(),
                    "2D midpoint snap must be unavailable on {plane:?}: entity midpoint WCS={midpoint:?}, entity screen={entity_screen:?}, \
                     cursor screen={wrong_capture_screen:?}, candidate={candidate:?}, marker screen={marker_screen:?}, resolved WCS={:?}",
                    raw.1
                );
                assert_eq!(marker_screen, None, "an unavailable 2D candidate must clear the old marker");
                assert_eq!(app.canvas.cursor, Some(raw.0), "an unavailable candidate must replace a stale cursor");
                assert!(raw.1.dist(midpoint) > 1e-4, "free point on {plane:?} must not masquerade as the entity midpoint");

                super::super::store_cursor_resolution(&mut app, Some(raw));
                let preview = app.session.preview(raw.0);
                let preview_line = preview
                    .iter()
                    .find_map(|entity| match &entity.kind {
                        cadcraft_doc::EntityKind::Line(line) => Some(line),
                        _ => None,
                    })
                    .expect("LINE preview");
                assert_eq!(preview_line.b, raw.1, "preview uses the resolved free point on {plane:?}");

                app.session.input(Input::Point3(raw.1)).unwrap();
                app.session.input(Input::Enter).unwrap();
                let doc = app.session.doc().unwrap();
                let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
                let confirmed = store
                    .iter()
                    .last()
                    .and_then(|entity| match &entity.kind {
                        cadcraft_doc::EntityKind::Line(line) => Some(line),
                        _ => None,
                    })
                    .expect("confirmed LINE");
                assert_eq!(confirmed.b, raw.1, "confirmation must match the preview endpoint on {plane:?}");
            }
        }

        #[test]
        fn dynamic_input_acceptance_uses_the_work_plane_coordinate_contract() {
            for (plane, offset) in [(DrawingPlane::XY, 12.5), (DrawingPlane::XZ, -7.25), (DrawingPlane::YZ, 3.75)] {
                let mut app = app_on_plane(plane, offset);
                app.session.settings.dynpi_cartesian = true;
                app.session.cmdline("line").unwrap();

                app.canvas.cursor = Some(Vec2::new(10.0, 20.0));
                app.cmd.buffer = "10,20".into();
                crate::cmdline::submit(&mut app);
                assert_eq!(app.session.last_point3, plane.embed(Vec2::new(10.0, 20.0), offset), "Dynamic Input first point on {plane:?}");

                app.canvas.cursor = Some(Vec2::new(13.0, 24.0));
                app.cmd.buffer = "3,4".into();
                crate::cmdline::submit(&mut app);
                assert_eq!(
                    app.session.last_point3,
                    plane.embed(Vec2::new(3.0, 4.0), offset),
                    "complete Cartesian continuation is an absolute point on {plane:?}"
                );
            }
        }

        #[test]
        fn invalid_cursor_cannot_complete_dynamic_input_from_a_stale_position() {
            let mut app = app_on_plane(DrawingPlane::XZ, 9.0);
            app.session.settings.dynpi_cartesian = true;
            app.session.cmdline("line").unwrap();
            app.session.cmdline("10,20").unwrap();
            let accepted = app.session.last_point3;
            app.session.cursor = Vec2::new(80.0, 90.0);
            app.canvas.cursor = None;
            app.canvas.parallel_plane_warning = true;
            app.cmd.buffer = "5".into();

            crate::cmdline::submit(&mut app);
            assert_eq!(app.session.last_point3, accepted, "direct distance input must not use a stale cursor");
            assert!(app.session.log.last().is_some_and(|line| line.contains("valid cursor position")));

            app.cmd.buffer = "5,".into();

            crate::cmdline::submit(&mut app);
            assert_eq!(app.session.last_point3, accepted, "a missing second Dynamic Input value must not reuse stale cursor state");
            assert!(app.session.prompting(), "invalid cursor input must leave LINE active");

            app.cmd.buffer = "5,6".into();
            crate::cmdline::submit(&mut app);
            assert_eq!(
                app.session.last_point3,
                DrawingPlane::XZ.embed(Vec2::new(5.0, 6.0), 9.0),
                "a complete Cartesian point is absolute and needs no cursor intersection"
            );
        }

        #[test]
        fn cursor_state_clears_after_valid_projection_becomes_parallel() {
            let mut app = app_on_plane(DrawingPlane::XZ, 9.0);
            app.session.cmdline("line").unwrap();
            let valid = resolve_at(&mut app, DrawingPlane::XZ.embed(Vec2::new(10.0, 20.0), 9.0)).expect("isometric ray intersects XZ");
            super::super::store_cursor_resolution(&mut app, Some(valid));
            let last_valid = app.session.cursor3;
            assert!(app.canvas.cursor.is_some());

            app.session.execute("view.top", &json!({})).unwrap();
            let invalid = resolve_at(&mut app, DrawingPlane::XZ.embed(Vec2::new(10.0, 20.0), 9.0));
            assert!(invalid.is_none(), "top view ray is parallel to XZ");
            super::super::store_cursor_resolution(&mut app, invalid);

            assert!(app.canvas.cursor.is_none(), "no cursor means the canvas preview path is suppressed");
            assert!(app.canvas.cursor3.is_none());
            assert_eq!(app.session.cursor3, last_valid, "engine cursor remains the last real point, not a fabricated replacement");
            assert!(app.canvas.parallel_plane_warning);

            app.cmd.buffer = "5,6".into();
            crate::cmdline::submit(&mut app);
            assert_eq!(app.session.last_point3, DrawingPlane::XZ.embed(Vec2::new(5.0, 6.0), 9.0), "explicit coordinates still work");

            app.session.execute("view.swiso", &json!({})).unwrap();
            let valid_again = resolve_at(&mut app, DrawingPlane::XZ.embed(Vec2::new(10.0, 20.0), 9.0));
            super::super::store_cursor_resolution(&mut app, valid_again);
            assert!(app.canvas.cursor.is_some(), "cursor resolution recovers with a non-parallel view");
            assert!(!app.canvas.parallel_plane_warning);
        }
    }

    #[test]
    fn trim_hover_and_click_follow_the_elevated_line() {
        let mut app = CadApp::new(Session::new(), Services::default());
        let mut add_line = |a, b| {
            let out = app.session.execute("line", &json!({ "points": [a, b] })).unwrap();
            Handle::parse_hex(out["handles"][0].as_str().unwrap()).unwrap()
        };
        let flat = add_line([-5.0, 0.0, 0.0], [15.0, 0.0, 0.0]);
        let raised = add_line([-5.0, 0.0, 10.0], [15.0, 0.0, 10.0]);
        let edge = add_line([0.0, -5.0, 10.0], [0.0, 5.0, 10.0]);
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.zoom_extents().unwrap();
        app.session.settings.selectionpreview = 3;
        app.session.start("trim").unwrap();
        let ctx = egui::Context::default();
        let frame = |app: &mut CadApp, events, time| {
            app.logic(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))),
                events,
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.ui(ui));
            output.textures_delta.clear();
        };
        frame(&mut app, Vec::new(), 0.0);
        let at = app.canvas.xf.unwrap().to_screen3(Vec3::new(-2.0, 0.0, 10.0));
        frame(&mut app, vec![egui::Event::PointerMoved(at)], 0.1);
        assert_eq!(app.session.cursor_entity_point.map(|(handle, _, _)| handle), Some(raised));
        assert!(
            app.session
                .preview(app.session.cursor)
                .iter()
                .any(|entity| { matches!(&entity.kind, cadcraft_doc::EntityKind::Line(line) if line.a.z == 10.0 && line.b.z == 10.0) })
        );
        let button =
            |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };
        frame(&mut app, vec![button(true), button(false)], 0.2);
        let doc = app.session.doc().unwrap();
        assert!(doc.entity(flat).is_some());
        assert!(doc.entity(edge).is_some());
        assert!(doc.entity(raised).is_none());
        let fragment = doc.model.iter().find(|e| e.handle != flat && e.handle != edge).unwrap();
        let cadcraft_doc::EntityKind::Line(line) = &fragment.kind else { panic!("expected a line fragment") };
        assert_eq!(line.a, Vec3::new(0.0, 0.0, 10.0));
        assert_eq!(line.b, Vec3::new(15.0, 0.0, 10.0));
    }

    #[test]
    fn trim_elevated_circle_paints_preview_and_keeps_spatial_mesh() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        let center = Vec3::new(0.0, 0.0, 50.0);
        app.session.set_camera(OrbitCamera { target: center, height: 40.0, ..app.session.camera() });
        let target = app.session.add_entity(cadcraft_doc::EntityKind::Circle(cadcraft_doc::Circle { center, radius: 5.0 })).unwrap();
        app.session.execute("line", &json!({ "points": [[0,0,50], [8,0,50]] })).unwrap();
        app.session.execute("line", &json!({ "points": [[8,0,50], [-8,0,50]] })).unwrap();
        for x in [-2, 2] {
            app.session.execute("line", &json!({ "points": [[x,-8,0], [x,8,0]] })).unwrap();
        }
        app.session.start("trim").unwrap();
        let ctx = egui::Context::default();
        let frame = |app: &mut CadApp, events, time| {
            app.logic(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))),
                events,
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.ui(ui));
            output.textures_delta.clear();
            output
        };
        frame(&mut app, Vec::new(), 0.0);
        let xf = app.canvas.xf.unwrap();
        let at = xf.to_screen3(center + Vec3::Y * 5.0);
        let output = frame(&mut app, vec![egui::Event::PointerMoved(at)], 0.1);
        assert!(output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Path(path) if path.stroke.width == 4.5
                && path.points.iter().any(|point| point.distance(at) < 1.0))
        }));
        assert_eq!(app.session.cursor_entity_point.map(|(handle, _, _)| handle), Some(target));
        let preview = app.session.preview(app.session.cursor);
        let cadcraft_doc::EntityKind::Arc(removed) = &preview.first().expect("semicircle preview").kind else {
            panic!("expected arc preview");
        };
        assert_eq!((removed.center, removed.start, removed.end), (center, 0.0, std::f64::consts::PI));
        let button =
            |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };
        frame(&mut app, vec![button(true), button(false)], 0.2);
        let doc = app.session.doc().unwrap();
        assert!(doc.entity(target).is_none());
        let kept = doc
            .model
            .iter()
            .find_map(|e| match &e.kind {
                cadcraft_doc::EntityKind::Arc(arc) => Some(arc),
                _ => None,
            })
            .expect("surviving semicircle");
        assert_eq!((kept.center, kept.radius, kept.start, kept.end), (center, 5.0, removed.end, removed.start));
        let mesh = super::build_3d_mesh(&app.session, Vec3::ZERO, app.session.camera().view_dir(), super::Visual3dMode::Wireframe, None);
        let (vertices, _) = mesh.lines.as_chunks::<{ crate::gpu::VERTEX3D_SIZE }>();
        let mut arc_vertices = 0;
        for vertex in vertices {
            let coord = |axis| f32::from_le_bytes(vertex[axis..axis + 4].try_into().unwrap());
            let (x, y, z) = (coord(0), coord(4), coord(8));
            if y.abs() > 0.01 {
                assert!(y < 0.0, "the removed half must not appear in the mesh");
                assert_eq!(z, 50.0);
                assert!((x.hypot(y) - 5.0).abs() < 1e-5);
                arc_vertices += 1;
            }
        }
        assert!(arc_vertices > 0, "the retained elevated semicircle must appear in the GPU mesh");
    }

    #[test]
    fn trim_rejects_a_line_that_projects_to_a_point() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("line", &json!({ "points": [[0.0, 0.0, 10.0], [0.0, 10.0, 10.0]] })).unwrap();
        let xf = Xf {
            rect: Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0)),
            center: Vec2::ZERO,
            scale: 50.0,
            camera: Some(OrbitCamera { elevation: 0.0, ..OrbitCamera::default() }),
        };
        let at = xf.to_screen3(Vec3::new(0.0, 0.0, 10.0));
        let error = screen_entity_point(&app, &xf, at).unwrap_err();
        assert!(error.to_string().contains("projects to a point"));
        assert_eq!(app.session.doc().unwrap().model.iter().count(), 1);
    }

    #[test]
    fn double_clicking_a_hatch_opens_the_hatch_edit_dialog() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("rectang", &json!({ "p1": [0, 0], "p2": [10, 10] })).unwrap();
        let hx = app.session.execute("hatch", &json!({ "points": [[5, 5]], "pattern": "SOLID" })).unwrap()["handle"].as_str().unwrap().to_string();
        let _ = app.session.zoom_extents();
        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let frame = |app: &mut CadApp, events: Vec<egui::Event>, time: f64| {
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };
        frame(&mut app, Vec::new(), 0.0);
        let at = app.canvas.xf.unwrap().to_screen(Vec2::new(5.0, 5.0));
        let button =
            |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };
        frame(&mut app, vec![egui::Event::PointerMoved(at)], 0.1);
        frame(&mut app, vec![button(true), button(false)], 0.2);
        frame(&mut app, vec![button(true), button(false)], 0.3);
        frame(&mut app, Vec::new(), 0.4);
        assert_eq!(app.ui.dialog.as_deref(), Some("hatch"));
        assert_eq!(app.hatch_dlg.as_ref().map(|s| s.edit.iter().map(|h| h.hex()).collect::<Vec<_>>()), Some(vec![hx]));
        // The double-click (at the hatch's centre grip) only opens the dialog: no grip edit.
        assert!(app.session.running.is_none(), "{:?}", app.session.running.as_ref().map(|r| r.machine.name()));
    }

    #[test]
    fn canvas_mouse_vertical_line_under_zlock() {
        for view_name in &["front", "swiso"] {
            for mode in &["button", "v_opt"] {
                println!("\n=== RUNNING TEST view={} mode={} ===", view_name, mode);
                let mut app = CadApp::new(Session::new(), Services::default());
                app.session.execute(&format!("view.{view_name}"), &json!({})).unwrap();
                let ctx = egui::Context::default();
                let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
                let mut time = 0.0;
                let frame_id = std::cell::Cell::new(0usize);
                let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
                    frame_id.set(frame_id.get() + 1);
                    time += 0.05;
                    app.logic(&ctx);
                    let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
                    let mut out = ctx.run_ui(input, |ui| app.ui(ui));
                    out.textures_delta.clear();
                };

                // Initial frame to establish canvas layout and xf
                frame(&mut app, Vec::new());
                let center = egui::pos2(800.0, 500.0);

                let button = |pos, pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                };

                // 1. Start LINE
                app.session.cmdline("line").unwrap();
                assert!(app.session.prompting(), "LINE must be prompting");
                assert!(!app.session.settings.zlock, "LINE starts with vertical lock disabled");

                // FRONT looks along the active XY plane, so this test seeds the first point explicitly.
                if *view_name == "front" {
                    app.session.input(cadcraft_engine::Input::Point3(Vec3::ZERO)).unwrap();
                } else {
                    println!("Frame {}: Clicking first point at center {:?}", frame_id.get(), center);
                    frame(&mut app, vec![egui::Event::PointerMoved(center)]);
                    frame(&mut app, vec![button(center, true), button(center, false)]);
                    frame(&mut app, Vec::new());
                }

                let prompt_after_p1 = app.session.current_prompt();
                println!("Prompt after P1: {:?}", prompt_after_p1);
                assert!(prompt_after_p1.as_ref().and_then(|p| p.base).is_some(), "LINE prompt.base must be Some after P1");
                let base3 = app.session.last_point3;
                println!("Base point 3D: {:?}", base3);

                if *mode == "button" {
                    // Enable the command-local vertical mode through the real status-bar control.
                    let zlock_btn_pos = app.canvas.zlock_btn_rect.map_or(egui::pos2(1028.0, 987.5), |r| r.center());
                    println!("Frame {}: Clicking V-LOCK button at {:?}", frame_id.get(), zlock_btn_pos);
                    frame(&mut app, vec![egui::Event::PointerMoved(zlock_btn_pos)]);
                    frame(&mut app, vec![button(zlock_btn_pos, true), button(zlock_btn_pos, false)]);
                    frame(&mut app, Vec::new());
                } else {
                    println!("Frame {}: Typing 'V' to toggle Vertical option", frame_id.get());
                    let err = app.cmdline("V");
                    println!("app.cmdline('V') result: {:?}", err);
                }
                println!("After {mode}: settings.zlock={}", app.session.settings.zlock);
                assert!(app.session.settings.zlock, "{mode} must enable zlock after the first point");

                // 4. Move pointer vertically by 80 px (in distinct frames)
                let mut p_curr = center;
                for step in 1..=4 {
                    p_curr -= egui::vec2(0.0, 20.0);
                    frame(&mut app, vec![egui::Event::PointerMoved(p_curr)]);

                    let xf = app.canvas.xf.expect("canvas.xf must exist");
                    let cam = app.session.camera();
                    let c = xf.rect.center();
                    let q = Vec2::new(f64::from(p_curr.x - c.x) / xf.scale, -f64::from(p_curr.y - c.y) / xf.scale);
                    let prompt = app.session.current_prompt();
                    let pbase = prompt.as_ref().and_then(|p| p.base);
                    let running_id = app.session.running.as_ref().map(|r| r.id.as_str()).unwrap_or("none");
                    let preview = app.session.preview(app.canvas.cursor.unwrap_or(Vec2::ZERO));

                    println!(
                        "Step {}: frame={} cmd={} hover_pos={:?} zlock={} ortho={} plane={:?} prompt.base={:?} last_p3={:?} cam_target={:?} scale={} q={:?} eff3={:?} canvas.c3={:?} session.c3={:?} snap={:?} preview_count={}",
                        step,
                        frame_id.get(),
                        running_id,
                        p_curr,
                        app.session.settings.zlock,
                        app.session.settings.orthomode,
                        app.session.drawing_plane(),
                        pbase,
                        app.session.last_point3,
                        cam.target,
                        xf.scale,
                        q,
                        app.canvas.cursor3,
                        app.canvas.cursor3,
                        app.session.cursor3,
                        app.canvas.snap,
                        preview.len()
                    );
                }

                // 5. Verify cursor3 height changed vertically
                let c3 = app.canvas.cursor3.expect("cursor3 must be set under zlock");
                assert!((c3.x - base3.x).abs() < 1e-6, "X must match base: c3.x={}, base.x={}", c3.x, base3.x);
                assert!((c3.y - base3.y).abs() < 1e-6, "Y must match base: c3.y={}, base.y={}", c3.y, base3.y);
                assert!((c3.z - base3.z).abs() > 0.1, "Z must change with vertical mouse move, got {}", c3.z);

                // Examine preview geometry
                let preview = app.session.preview(app.canvas.cursor.expect("canvas.cursor must be set"));
                assert_eq!(preview.len(), 1, "Preview should contain 1 line");
                let preview_line = match &preview[0].kind {
                    cadcraft_doc::EntityKind::Line(l) => l.clone(),
                    other => panic!("Preview entity must be Line, got {:?}", other),
                };
                println!("Preview line endpoints: a={:?}, b={:?}", preview_line.a, preview_line.b);
                assert!((preview_line.b.x - c3.x).abs() < 1e-6, "Preview endpoint X must match c3.x");
                assert!((preview_line.b.y - c3.y).abs() < 1e-6, "Preview endpoint Y must match c3.y");
                assert!((preview_line.b.z - c3.z).abs() < 1e-6, "Preview endpoint Z must match c3.z");

                // 6. Click point 2 at final position
                println!("Frame {}: Clicking second point at {:?}", frame_id.get(), p_curr);
                frame(&mut app, vec![button(p_curr, true), button(p_curr, false)]);
                frame(&mut app, Vec::new());

                // 7. Finish LINE with Enter
                app.session.input(cadcraft_engine::Input::Enter).unwrap();

                // 8. Verify the line in drawing is strictly vertical
                let doc = app.session.doc().unwrap();
                let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
                let line_ent = store
                    .iter()
                    .find_map(|e| match &e.kind {
                        cadcraft_doc::EntityKind::Line(l) => Some(l.clone()),
                        _ => None,
                    })
                    .expect("vertical line entity must exist in model space");

                println!("Stored line endpoints: a={:?}, b={:?}", line_ent.a, line_ent.b);
                assert!((line_ent.a.x - line_ent.b.x).abs() < 1e-6, "Line must have identical X: a={:?}, b={:?}", line_ent.a, line_ent.b);
                assert!((line_ent.a.y - line_ent.b.y).abs() < 1e-6, "Line must have identical Y: a={:?}, b={:?}", line_ent.a, line_ent.b);
                assert!((line_ent.a.z - line_ent.b.z).abs() > 0.1, "Line must have distinct vertical Z: a={:?}, b={:?}", line_ent.a, line_ent.b);

                // Check gap 2: final endpoint matches last preview endpoint!
                assert!(
                    (line_ent.b.x - preview_line.b.x).abs() < 1e-6,
                    "Stored endpoint X must match preview: line.b.x={}, preview.b.x={}",
                    line_ent.b.x,
                    preview_line.b.x
                );
                assert!(
                    (line_ent.b.y - preview_line.b.y).abs() < 1e-6,
                    "Stored endpoint Y must match preview: line.b.y={}, preview.b.y={}",
                    line_ent.b.y,
                    preview_line.b.y
                );
                assert!(
                    (line_ent.b.z - preview_line.b.z).abs() < 1e-6,
                    "Stored endpoint Z must match preview: line.b.z={}, preview.b.z={}",
                    line_ent.b.z,
                    preview_line.b.z
                );
            }
        }
    }

    #[test]
    fn canvas_front_view_auto_axis_matches_preview_click_and_keyboard_finish() {
        let mut sess = Session::new();
        let _ = sess.new_drawing(false);
        let mut app = CadApp::new(sess, Services::default());
        app.session.execute("view.front", &json!({})).unwrap();
        app.session.settings.orthomode = true;
        app.session.settings.osmode = 0;
        app.session.settings.zlock = false;

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };

        frame(&mut app, Vec::new());
        app.session.cmdline("line").unwrap();
        assert!(!app.session.drawing_plane_offset_is_manual(), "automatic axis test must not use a manual plane offset");
        assert!(!app.session.drawing_plane_is_manual(), "automatic axis test must not choose a work plane");
        let base = Vec3::ZERO;
        let base_screen = app.canvas.xf.expect("canvas transform").to_screen3(base);
        frame(&mut app, vec![egui::Event::PointerMoved(base_screen)]);
        frame(&mut app, vec![button(base_screen, true), button(base_screen, false)]);
        frame(&mut app, Vec::new());
        assert!(app.session.last_point3.dist(base) < 1e-4, "first point must be the expected WCS base: {:?}", app.session.last_point3);
        assert!(!app.session.settings.zlock, "automatic axis resolution must not enable V-LOCK");

        let vertical_screen = base_screen - egui::vec2(0.0, 100.0);
        frame(&mut app, vec![egui::Event::PointerMoved(vertical_screen)]);
        assert_eq!(app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z));
        let vertical = app.canvas.cursor3.expect("vertical endpoint resolves");
        assert!((vertical.x - base.x).abs() < 1e-6);
        assert!((vertical.y - base.y).abs() < 1e-6);
        assert!((vertical.z - base.z).abs() > 0.1, "screen-vertical axis must change global Z");
        let vertical_preview = app
            .session
            .preview(app.canvas.cursor.expect("cursor"))
            .into_iter()
            .find_map(|entity| match entity.kind {
                cadcraft_doc::EntityKind::Line(line) => Some(line),
                _ => None,
            })
            .expect("vertical preview line");
        assert!(vertical_preview.a.dist(base) < 1e-6);
        assert!(vertical_preview.b.dist(vertical) < 1e-6);

        frame(&mut app, vec![button(vertical_screen, true), button(vertical_screen, false)]);
        frame(&mut app, Vec::new());
        let horizontal_screen = vertical_screen + egui::vec2(100.0, 0.0);
        frame(&mut app, vec![egui::Event::PointerMoved(horizontal_screen)]);
        assert_eq!(app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::X));
        let horizontal = app.canvas.cursor3.expect("horizontal endpoint resolves");
        assert!((horizontal.y - base.y).abs() < 1e-6);
        assert!((horizontal.z - vertical.z).abs() < 1e-6, "screen-horizontal axis must retain global Z");
        assert!((horizontal.x - vertical.x).abs() > 0.1, "screen-horizontal axis must change global X");
        let horizontal_preview = app
            .session
            .preview(app.canvas.cursor.expect("cursor"))
            .into_iter()
            .find_map(|entity| match entity.kind {
                cadcraft_doc::EntityKind::Line(line) => Some(line),
                _ => None,
            })
            .expect("horizontal preview line");
        assert!(horizontal_preview.a.dist(vertical) < 1e-6);
        assert!(horizontal_preview.b.dist(horizontal) < 1e-6);

        frame(&mut app, vec![button(horizontal_screen, true), button(horizontal_screen, false)]);
        frame(&mut app, Vec::new());
        frame(
            &mut app,
            vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::default() }],
        );
        frame(
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }],
        );

        let doc = app.session.doc().unwrap();
        let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
        let lines: Vec<_> = store
            .iter()
            .filter_map(|entity| match &entity.kind {
                cadcraft_doc::EntityKind::Line(line) => Some(line),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].a.dist(base) < 1e-6);
        assert!(lines[0].b.dist(vertical) < 1e-6, "confirmed vertical endpoint must match preview");
        assert!(lines[1].a.dist(vertical) < 1e-6);
        assert!(lines[1].b.dist(horizontal) < 1e-6, "confirmed horizontal endpoint must match preview");
    }

    #[test]
    fn canvas_front_view_auto_free_mode_draws_diagonal_without_v() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.front", &json!({})).unwrap();
        app.session.settings.orthomode = false;
        app.session.settings.osmode = 0;
        assert!(!app.session.drawing_plane_is_manual());

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };
        frame(&mut app, Vec::new());
        app.session.cmdline("line").unwrap();

        let base = Vec3::ZERO;
        let base_screen = app.canvas.xf.expect("canvas transform").to_screen3(base);
        frame(&mut app, vec![egui::Event::PointerMoved(base_screen)]);
        frame(&mut app, vec![button(base_screen, true), button(base_screen, false)]);
        frame(&mut app, Vec::new());
        assert!(app.session.last_point3.dist(base) < 1e-5, "first free point uses the actual mouse input");

        let diagonal_screen = base_screen + egui::vec2(70.0, -90.0);
        frame(&mut app, vec![egui::Event::PointerMoved(diagonal_screen)]);
        let diagonal = app.canvas.cursor3.expect("diagonal point resolves");
        assert!(diagonal.x.abs() > 0.1);
        assert!(diagonal.z > 0.1);
        assert_eq!(diagonal.y, 0.0, "south-view free plane keeps global depth fixed");
        let preview = app
            .session
            .preview(app.canvas.cursor.expect("cursor"))
            .into_iter()
            .find_map(|entity| match entity.kind {
                cadcraft_doc::EntityKind::Line(line) => Some(line),
                _ => None,
            })
            .expect("diagonal preview");
        assert!(preview.a.dist(base) < 1e-5);
        assert!(preview.b.dist(diagonal) < 1e-5);

        frame(&mut app, vec![button(diagonal_screen, true), button(diagonal_screen, false)]);
        frame(&mut app, Vec::new());
        frame(
            &mut app,
            vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::default() }],
        );
        frame(
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }],
        );
        let line = app
            .session
            .doc()
            .unwrap()
            .model
            .iter()
            .last()
            .and_then(|entity| match &entity.kind {
                cadcraft_doc::EntityKind::Line(line) => Some(line),
                _ => None,
            })
            .expect("confirmed diagonal LINE");
        assert!(line.a.dist(preview.a) < 1e-5);
        assert!(line.b.dist(preview.b) < 1e-5, "confirmed endpoint matches free-mode preview");
    }

    #[test]
    fn canvas_mouse_free_line_unaffected_when_zlock_is_off() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.settings.zlock = false;
        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        frame(&mut app, Vec::new());
        let center = egui::pos2(800.0, 500.0);
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };

        app.session.cmdline("line").unwrap();
        frame(&mut app, vec![egui::Event::PointerMoved(center)]);
        frame(&mut app, vec![button(center, true), button(center, false)]);
        frame(&mut app, Vec::new());

        let target = center + egui::vec2(100.0, 50.0);
        frame(&mut app, vec![egui::Event::PointerMoved(target)]);
        frame(&mut app, vec![button(target, true), button(target, false)]);
        frame(&mut app, Vec::new());
        app.session.input(cadcraft_engine::Input::Enter).unwrap();

        let doc = app.session.doc().unwrap();
        let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
        let line_ent = store
            .iter()
            .find_map(|e| match &e.kind {
                cadcraft_doc::EntityKind::Line(l) => Some(l.clone()),
                _ => None,
            })
            .expect("free line entity must exist");

        // When zlock is OFF, line is drawn on drawing plane (free 2D or plane displacement)
        assert!((line_ent.a.x - line_ent.b.x).abs() > 0.01 || (line_ent.a.y - line_ent.b.y).abs() > 0.01);
    }

    #[test]
    fn canvas_mouse_elevated_base_horizontal_line_drawing() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.settings.zlock = false;
        app.session.settings.orthomode = false;
        app.session.settings.osmode = 0; // isolate free mouse input

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        frame(&mut app, Vec::new());
        let center = egui::pos2(800.0, 500.0);
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };

        // 1. Start LINE and introduce explicit elevated first point at Z = 10.0
        app.session.cmdline("line").unwrap();
        app.session.input(cadcraft_engine::Input::Point3(Vec3::new(0.0, 0.0, 10.0))).unwrap();

        let prompt = app.session.current_prompt().expect("prompt must exist");
        assert_eq!(prompt.base3, Some(Vec3::new(0.0, 0.0, 10.0)));

        // 2. Move mouse freely without snapping
        let target_pos = center + egui::vec2(120.0, -80.0);
        frame(&mut app, vec![egui::Event::PointerMoved(target_pos)]);

        // In the simplified Z=0 model, free mouse points resolve on global Z=0 forming a diagonal
        let c3 = app.canvas.cursor3.expect("cursor3 must be set");
        assert_eq!(c3.z, 0.0, "free cursor3.z must be 0.0, got {}", c3.z);

        // Verify reprojection: unprojected point on Z = 0.0 reprojects to mouse pointer
        let screen_pos = app.canvas.xf.expect("xf").to_screen3(c3);
        assert!((screen_pos.x - target_pos.x).abs() < 1.0, "screen_pos.x {} != target {}", screen_pos.x, target_pos.x);
        assert!((screen_pos.y - target_pos.y).abs() < 1.0, "screen_pos.y {} != target {}", screen_pos.y, target_pos.y);

        // Verify preview endpoint
        let preview = app.session.preview(app.canvas.cursor.expect("cursor"));
        assert_eq!(preview.len(), 1);
        let preview_line = match &preview[0].kind {
            cadcraft_doc::EntityKind::Line(l) => l.clone(),
            other => panic!("expected Line, got {:?}", other),
        };
        assert!((preview_line.a.z - 10.0).abs() < 1e-6);
        assert_eq!(preview_line.b.z, 0.0);
        assert!((preview_line.b.x - c3.x).abs() < 1e-6);
        assert!((preview_line.b.y - c3.y).abs() < 1e-6);

        // 3. Click second point and finish
        frame(&mut app, vec![button(target_pos, true), button(target_pos, false)]);
        frame(&mut app, Vec::new());
        app.session.input(cadcraft_engine::Input::Enter).unwrap();

        // 4. Verify stored line in model space
        let doc = app.session.doc().unwrap();
        let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
        let line_ent = store
            .iter()
            .find_map(|e| match &e.kind {
                cadcraft_doc::EntityKind::Line(l) => Some(l.clone()),
                _ => None,
            })
            .expect("line entity must exist");

        assert!((line_ent.a.z - 10.0).abs() < 1e-6, "start Z must be 10.0, got {}", line_ent.a.z);
        assert_eq!(line_ent.b.z, 0.0, "diagonal end Z must be 0.0, got {}", line_ent.b.z);
        assert!((line_ent.b.x - preview_line.b.x).abs() < 1e-6, "stored end X must match preview");
        assert!((line_ent.b.y - preview_line.b.y).abs() < 1e-6, "stored end Y must match preview");
        assert!((line_ent.b.z - preview_line.b.z).abs() < 1e-6, "stored end Z must match preview");
    }

    #[test]
    fn canvas_mouse_elevated_base_negative_z() {
        let mut sess = Session::new();
        let _ = sess.new_drawing(false);
        let mut app = CadApp::new(sess, Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.settings.zlock = false;
        app.session.settings.orthomode = false;
        app.session.settings.osmode = 0;

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        frame(&mut app, Vec::new());
        let center = egui::pos2(800.0, 500.0);
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };

        app.session.cmdline("line").unwrap();
        app.session.input(cadcraft_engine::Input::Point3(Vec3::new(0.0, 0.0, -15.0))).unwrap();

        let target_pos = center + egui::vec2(-100.0, 70.0);
        frame(&mut app, vec![egui::Event::PointerMoved(target_pos)]);

        let c3 = app.canvas.cursor3.expect("cursor3 must be set");
        assert_eq!(c3.z, 0.0, "cursor3.z must be 0.0, got {}", c3.z);

        frame(&mut app, vec![button(target_pos, true), button(target_pos, false)]);
        frame(&mut app, Vec::new());
        app.session.input(cadcraft_engine::Input::Enter).unwrap();

        let doc = app.session.doc().unwrap();
        let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
        let line_ent = store
            .iter()
            .find_map(|e| match &e.kind {
                cadcraft_doc::EntityKind::Line(l) => Some(l.clone()),
                _ => None,
            })
            .expect("line entity must exist");

        assert!((line_ent.a.z - (-15.0)).abs() < 1e-6);
        assert_eq!(line_ent.b.z, 0.0);
    }

    #[test]
    fn canvas_mouse_horizontal_continuation_after_vertical_v_segment() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.settings.zlock = false;
        app.session.settings.orthomode = false;
        app.session.settings.osmode = 0;

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        frame(&mut app, Vec::new());
        let center = egui::pos2(800.0, 500.0);
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };

        // 1. Start LINE and click P1 at center (Z = 0)
        app.session.cmdline("line").unwrap();
        frame(&mut app, vec![egui::Event::PointerMoved(center)]);
        frame(&mut app, vec![button(center, true), button(center, false)]);
        frame(&mut app, Vec::new());

        // 2. Enable Vertical constraint with 'V'
        app.cmdline("V");
        assert!(app.session.settings.zlock);

        // 3. Move up by 80px and click P2
        let p_vert = center - egui::vec2(0.0, 80.0);
        frame(&mut app, vec![egui::Event::PointerMoved(p_vert)]);
        let c3_vert = app.canvas.cursor3.expect("cursor3 under zlock");
        let elevated_z = c3_vert.z;
        assert!(elevated_z.abs() > 0.1);

        frame(&mut app, vec![button(p_vert, true), button(p_vert, false)]);
        frame(&mut app, Vec::new());

        // 4. Disable Vertical constraint with 'V'
        app.cmdline("V");
        assert!(!app.session.settings.zlock);

        // 5. Move freely by 100px: in the new model, free continuation resolves to global Z=0
        let p_horiz = p_vert + egui::vec2(100.0, 0.0);
        frame(&mut app, vec![egui::Event::PointerMoved(p_horiz)]);

        let c3_horiz = app.canvas.cursor3.expect("cursor3 for free move");
        assert_eq!(c3_horiz.z, 0.0, "Free continuation resolves on global Z=0 forming diagonal");

        // Preview matches
        let preview = app.session.preview(app.canvas.cursor.expect("cursor"));
        assert_eq!(preview.len(), 1);
        let preview_line = match &preview[0].kind {
            cadcraft_doc::EntityKind::Line(l) => l.clone(),
            other => panic!("expected Line, got {:?}", other),
        };
        assert!((preview_line.a.z - elevated_z).abs() < 1e-6);
        assert_eq!(preview_line.b.z, 0.0);

        // 6. Click P3 and finish
        frame(&mut app, vec![button(p_horiz, true), button(p_horiz, false)]);
        frame(&mut app, Vec::new());
        app.session.input(cadcraft_engine::Input::Enter).unwrap();

        // 7. Verify both segments in drawing
        let doc = app.session.doc().unwrap();
        let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
        let lines: Vec<_> = store
            .iter()
            .filter_map(|e| match &e.kind {
                cadcraft_doc::EntityKind::Line(l) => Some(l.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 2);

        // Segment 1 is vertical from Z=0 to elevated_z
        assert!((lines[0].a.x - lines[0].b.x).abs() < 1e-6);
        assert!((lines[0].a.y - lines[0].b.y).abs() < 1e-6);
        assert!((lines[0].a.z - 0.0).abs() < 1e-6);
        assert!((lines[0].b.z - elevated_z).abs() < 1e-6);

        // Segment 2 is diagonal from elevated_z to Z=0
        assert!((lines[1].a.z - elevated_z).abs() < 1e-6);
        assert_eq!(lines[1].b.z, 0.0);
        assert!((lines[1].b.x - preview_line.b.x).abs() < 1e-6);
        assert!((lines[1].b.y - preview_line.b.y).abs() < 1e-6);
    }

    #[test]
    fn canvas_mouse_ortho_3d_preserves_elevated_base() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.settings.zlock = false;
        app.session.settings.orthomode = true;
        app.session.settings.osmode = 0;

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        frame(&mut app, Vec::new());
        let center = egui::pos2(800.0, 500.0);
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };

        app.session.cmdline("line").unwrap();
        app.session.input(cadcraft_engine::Input::Point3(Vec3::new(0.0, 0.0, 10.0))).unwrap();

        // Move horizontally along screen X (picks 3D horizontal axis X or Y)
        let target_pos = center + egui::vec2(150.0, 0.0);
        frame(&mut app, vec![egui::Event::PointerMoved(target_pos)]);

        let c3 = app.canvas.cursor3.expect("cursor3 must be set under 3D ortho");
        assert!((c3.z - 10.0).abs() < 1e-6, "3D ortho along horizontal axis must retain base Z=10.0, got {}", c3.z);

        frame(&mut app, vec![button(target_pos, true), button(target_pos, false)]);
        frame(&mut app, Vec::new());
        app.session.input(cadcraft_engine::Input::Enter).unwrap();

        let doc = app.session.doc().unwrap();
        let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
        let line_ent = store
            .iter()
            .find_map(|e| match &e.kind {
                cadcraft_doc::EntityKind::Line(l) => Some(l.clone()),
                _ => None,
            })
            .expect("line entity must exist");

        assert!((line_ent.a.z - 10.0).abs() < 1e-6);
        assert!((line_ent.b.z - 10.0).abs() < 1e-6);
    }

    #[test]
    fn canvas_mouse_new_line_does_not_inherit_previous_elevation() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.settings.zlock = false;
        app.session.settings.orthomode = false;
        app.session.settings.osmode = 0;

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        frame(&mut app, Vec::new());
        let center = egui::pos2(800.0, 500.0);
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };

        // 1. Draw an elevated line at Z = 25.0
        app.session.cmdline("line").unwrap();
        app.session.input(cadcraft_engine::Input::Point3(Vec3::new(0.0, 0.0, 25.0))).unwrap();
        let target_pos = center + egui::vec2(80.0, -40.0);
        frame(&mut app, vec![egui::Event::PointerMoved(target_pos)]);
        frame(&mut app, vec![button(target_pos, true), button(target_pos, false)]);
        frame(&mut app, Vec::new());
        app.session.input(cadcraft_engine::Input::Enter).unwrap();

        // Under the simplified Z=0 rule, a free continuation forms a diagonal to ground (Z=0.0)
        assert!((app.session.last_point3.z - 0.0).abs() < 1e-6);

        // 2. Start a completely NEW LINE command with free mouse clicking
        app.session.cmdline("line").unwrap();
        let prompt = app.session.current_prompt().expect("prompt");
        assert!(prompt.base3.is_none(), "New command must not have base3");

        // Click P1 at center
        frame(&mut app, vec![egui::Event::PointerMoved(center)]);
        let c3_p1 = app.canvas.cursor3.expect("cursor3 for P1");
        assert_eq!(c3_p1.z, 0.0, "First point of new command must be at Z=0.0");

        frame(&mut app, vec![button(center, true), button(center, false)]);
        frame(&mut app, Vec::new());

        // Move to P2 and click
        let p2_pos = center + egui::vec2(60.0, 60.0);
        frame(&mut app, vec![egui::Event::PointerMoved(p2_pos)]);
        let c3_p2 = app.canvas.cursor3.expect("cursor3 for P2");
        assert_eq!(c3_p2.z, 0.0, "Second point from base Z=0 must stay at Z=0.0");

        frame(&mut app, vec![button(p2_pos, true), button(p2_pos, false)]);
        frame(&mut app, Vec::new());
        app.session.input(cadcraft_engine::Input::Enter).unwrap();

        // 3. Verify the second line was drawn at Z = 0.0
        let doc = app.session.doc().unwrap();
        let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
        let lines: Vec<_> = store
            .iter()
            .filter_map(|e| match &e.kind {
                cadcraft_doc::EntityKind::Line(l) => Some(l.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 2);
        assert!((lines[1].a.z - 0.0).abs() < 1e-6, "New line start must be at Z=0, got {}", lines[1].a.z);
        assert!((lines[1].b.z - 0.0).abs() < 1e-6, "New line end must be at Z=0, got {}", lines[1].b.z);
    }

    #[test]
    fn test_fallback_point_on_plane_xy_xz_yz() {
        let p = Vec2::new(14.0, 28.0);

        // DrawingPlane::XY: offset is Z
        let pt_xy = point_on_plane(p, cadcraft_geom::DrawingPlane::XY, 50.0);
        assert_eq!(pt_xy, Vec3::new(14.0, 28.0, 50.0));
        assert!(pt_xy.is_finite());

        // DrawingPlane::XZ: offset is Y
        let pt_xz = point_on_plane(p, cadcraft_geom::DrawingPlane::XZ, -35.0);
        assert_eq!(pt_xz, Vec3::new(14.0, -35.0, 28.0));
        assert!(pt_xz.is_finite());

        // DrawingPlane::YZ: offset is X
        let pt_yz = point_on_plane(p, cadcraft_geom::DrawingPlane::YZ, 77.0);
        assert_eq!(pt_yz, Vec3::new(77.0, 14.0, 28.0));
        assert!(pt_yz.is_finite());
    }

    #[test]
    fn test_osnap_priority_over_ortho_in_3d() {
        let mut sess = Session::new();
        let _ = sess.new_drawing(false);
        let mut app = CadApp::new(sess, Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.settings.zlock = false;
        app.session.settings.orthomode = true;
        app.session.settings.osmode = 1; // Endpoint snap

        // Create an existing line from (0, 0, 0) to (10, 0, 0)
        app.session.execute("line", &json!({"points": [[0, 0], [10, 0]]})).unwrap();

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        frame(&mut app, Vec::new());

        // Start LINE command with initial base at Z = 0.0
        app.session.cmdline("line").unwrap();
        app.session.input(cadcraft_engine::Input::Point3(Vec3::new(0.0, 5.0, 0.0))).unwrap();

        // Calculate screen position of the existing endpoint (10, 0, 0) using canvas transform
        let xf = app.canvas.xf.expect("xf must be set");
        let snap_pos = xf.to_screen(Vec2::new(10.0, 0.0));

        // Hover over the endpoint
        frame(&mut app, vec![egui::Event::PointerMoved(snap_pos)]);

        // OSNAP must take priority over ORTHO in 3D: snap must NOT be wiped out!
        assert!(app.canvas.snap.is_some(), "OSNAP must be detected and not overridden by 3D ORTHO");
        let snap_hit = app.canvas.snap.unwrap();
        assert!((snap_hit.point.x - 10.0).abs() < 1e-4);
        assert!((snap_hit.point.y - 0.0).abs() < 1e-4);

        // Click to confirm the snapped point
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };
        frame(&mut app, vec![button(snap_pos, true), button(snap_pos, false)]);
        frame(&mut app, Vec::new());
        app.session.input(cadcraft_engine::Input::Enter).unwrap();

        // Check the newly created line in model space
        let doc = app.session.doc().unwrap();
        let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
        let lines: Vec<_> = store
            .iter()
            .filter_map(|e| match &e.kind {
                cadcraft_doc::EntityKind::Line(l) => Some(l.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 2);
        // The newly drawn line starts at base (0, 5, 0) and ends at the snapped (10, 0, 0)
        assert!((lines[1].a.x - 0.0).abs() < 1e-4);
        assert!((lines[1].a.y - 5.0).abs() < 1e-4);
        assert!((lines[1].a.z - 0.0).abs() < 1e-4);
        assert!((lines[1].b.x - 10.0).abs() < 1e-4);
        assert!((lines[1].b.y - 0.0).abs() < 1e-4);
        assert!((lines[1].b.z - 0.0).abs() < 1e-4);
    }

    #[test]
    fn test_2d_command_with_prompt_base_in_3d_view_keeps_snaps() {
        let mut sess = Session::new();
        let _ = sess.new_drawing(false);
        let mut app = CadApp::new(sess, Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.settings.zlock = false;
        app.session.settings.orthomode = true;
        app.session.settings.osmode = 1; // Endpoint snap

        // Create an existing line from (10, 10, 0) to (30, 10, 0)
        app.session.execute("line", &json!({"points": [[10, 10], [30, 10]]})).unwrap();

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        frame(&mut app, Vec::new());

        // Start RECTANG command (2D command) and place first corner at (0, 0)
        app.session.cmdline("rectang").unwrap();
        app.session.cmdline("0,0").unwrap();

        let prompt = app.session.current_prompt().expect("prompt");
        assert!(prompt.base.is_some(), "RECTANG must have 2D base");
        assert!(prompt.base3.is_none(), "RECTANG must NOT have base3");

        // Hover over the endpoint (10, 10, 0) using canvas transform
        let xf = app.canvas.xf.expect("xf must be set");
        let snap_pos = xf.to_screen(Vec2::new(10.0, 10.0));
        frame(&mut app, vec![egui::Event::PointerMoved(snap_pos)]);

        // Snap must NOT be cleared by 3D ORTHO for 2D commands!
        assert!(app.canvas.snap.is_some(), "2D commands with prompt_base must preserve OSNAP in 3D views");
    }

    #[test]
    fn test_rectang_elevated_preview_and_commit_follow_cursor_in_isometric_view() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        frame(&mut app, Vec::new());

        app.session.start("rectang").unwrap();
        app.session.input(cadcraft_engine::Input::Point3(Vec3::new(0.0, 0.0, 100.0))).unwrap();

        let xf = app.canvas.xf.expect("xf must be set");
        let target3 = Vec3::new(50.0, 50.0, 100.0);
        let screen_pos = xf.to_screen3(target3);
        frame(&mut app, vec![egui::Event::PointerMoved(screen_pos)]);

        let cursor2 = app.canvas.cursor.expect("cursor must be set");
        assert!((cursor2.x - 50.0).abs() < 1e-3 && (cursor2.y - 50.0).abs() < 1e-3, "cursor2={cursor2:?}");

        let preview = app.session.preview(cursor2);
        assert_eq!(preview.len(), 1);
        let cadcraft_doc::EntityKind::LwPolyline(prev_pl) = &preview[0].kind else {
            panic!("expected LwPolyline preview");
        };
        assert!((prev_pl.elevation - 100.0).abs() < 1e-6);

        frame(
            &mut app,
            vec![
                egui::Event::PointerButton { pos: screen_pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
                egui::Event::PointerButton {
                    pos: screen_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );

        let ent = app.session.doc().unwrap().model.iter().last().expect("committed rectangle");
        let cadcraft_doc::EntityKind::LwPolyline(pl) = &ent.kind else {
            panic!("expected LwPolyline");
        };
        assert!((pl.elevation - 100.0).abs() < 1e-6);
        assert_eq!(pl.vertices.len(), prev_pl.vertices.len());
        for (a, b) in pl.vertices.iter().zip(prev_pl.vertices.iter()) {
            assert!((a.p - b.p).len() < 1e-3, "committed {:?} != preview {:?}", a.p, b.p);
        }
    }

    #[test]
    fn test_rectang_elevated_in_custom_ucs_projects_onto_elevated_ucs_plane() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        let a = std::f64::consts::FRAC_PI_4;
        let x_axis = Vec3::new(a.cos(), a.sin(), 0.0);
        let y_axis = Vec3::new(-a.sin(), a.cos(), 0.0);
        let ucs = cadcraft_geom::UcsFrame::new(Vec3::new(10.0, 20.0, 30.0), x_axis, y_axis, Vec3::Z);
        app.session.set_ucs(ucs).unwrap();

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };
        frame(&mut app, Vec::new());

        app.session.start("rectang").unwrap();
        let p1_world = ucs.to_world(Vec3::new(0.0, 0.0, 50.0));
        app.session.input(cadcraft_engine::Input::Point3(p1_world)).unwrap();

        let xf = app.canvas.xf.expect("xf must be set");
        let p2_world = ucs.to_world(Vec3::new(40.0, 25.0, 50.0));
        let screen_pos = xf.to_screen3(p2_world);
        frame(&mut app, vec![egui::Event::PointerMoved(screen_pos)]);

        let cursor2 = app.canvas.cursor.expect("cursor must be set");
        assert!((cursor2.x - 40.0).abs() < 1e-2 && (cursor2.y - 25.0).abs() < 1e-2, "cursor2={cursor2:?}");
    }

    #[test]
    fn test_rectang_elevated_polar_tracking_uses_elevated_plane_in_isometric_view() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.execute("setvar", &json!({ "name": "POLARMODE", "value": 1 })).unwrap();

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };
        frame(&mut app, Vec::new());

        app.session.start("rectang").unwrap();
        app.session.input(cadcraft_engine::Input::Point3(Vec3::new(0.0, 0.0, 100.0))).unwrap();

        let xf = app.canvas.xf.expect("xf must be set");
        let screen_pos = xf.to_screen3(Vec3::new(50.0, 50.0, 100.0));
        frame(&mut app, vec![egui::Event::PointerMoved(screen_pos)]);

        let cursor2 = app.canvas.cursor.expect("cursor must be set");
        assert!((cursor2.x - 50.0).abs() < 1e-2 && (cursor2.y - 50.0).abs() < 1e-2, "cursor2={cursor2:?}");
    }

    #[test]
    fn test_rectang_elevated_with_ortho_on_in_isometric_view() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.settings.orthomode = true;

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };
        frame(&mut app, Vec::new());

        app.session.start("rectang").unwrap();
        app.session.input(cadcraft_engine::Input::Point3(Vec3::new(0.0, 0.0, 100.0))).unwrap();

        let xf = app.canvas.xf.expect("xf must be set");
        let screen_pos = xf.to_screen3(Vec3::new(50.0, 30.0, 100.0));
        frame(&mut app, vec![egui::Event::PointerMoved(screen_pos)]);

        let cursor2 = app.canvas.cursor.expect("cursor must be set");
        assert!((cursor2.x - 50.0).abs() < 1e-2 && (cursor2.y - 30.0).abs() < 1e-2, "ORTHO must not collapse RECTANG in 3D: cursor2={cursor2:?}");
    }

    #[test]
    fn test_rectang_elevated_with_ortho_on_all_four_quadrants() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.settings.orthomode = true;

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };
        frame(&mut app, Vec::new());

        app.session.start("rectang").unwrap();
        app.session.input(cadcraft_engine::Input::Point3(Vec3::new(0.0, 0.0, 100.0))).unwrap();
        let xf = app.canvas.xf.expect("xf must be set");

        for (qx, qy) in [(50.0, 30.0), (-50.0, 30.0), (-50.0, -30.0), (50.0, -30.0)] {
            let screen_pos = xf.to_screen3(Vec3::new(qx, qy, 100.0));
            frame(&mut app, vec![egui::Event::PointerMoved(screen_pos)]);
            let cursor2 = app.canvas.cursor.expect("cursor must be set");
            assert!((cursor2.x - qx).abs() < 1e-2 && (cursor2.y - qy).abs() < 1e-2, "quadrant ({qx},{qy}) got {cursor2:?}");
        }
    }

    #[test]
    fn test_otrack_dwell_acquires_point_and_tracks_horizontally() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("line", &json!({ "points": [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0]] })).unwrap();
        app.session.settings.otrack = true;

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, dt: f64, events: Vec<egui::Event>| {
            time += dt;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };
        frame(&mut app, 0.05, Vec::new());

        app.session.start("line").unwrap();
        let xf = app.canvas.xf.expect("xf must be set");
        let end_screen = xf.to_screen(Vec2::new(20.0, 0.0));
        // Hover over endpoint (20, 0) for > DWELL (0.3s) to acquire OTRACK point.
        frame(&mut app, 0.05, vec![egui::Event::PointerMoved(end_screen)]);
        frame(&mut app, 0.45, vec![egui::Event::PointerMoved(end_screen)]);
        assert!(!app.session.tracking.acquired.is_empty(), "OTRACK must acquire hovered endpoint");

        // Move vertically off the endpoint to (20.1, 35.0): OTRACK should align X to 20.0.
        let track_screen = xf.to_screen(Vec2::new(20.1, 35.0));
        frame(&mut app, 0.05, vec![egui::Event::PointerMoved(track_screen)]);
        let cursor2 = app.canvas.cursor.expect("cursor must be set");
        assert!((cursor2.x - 20.0).abs() < 1e-3, "OTRACK must align X=20.0, got {cursor2:?}");
    }

    #[test]
    fn test_non_finite_point_rejected_without_creating_entity_or_advancing_base() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        frame(&mut app, Vec::new());
        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };

        // Start LINE command and establish a first point at (0, 0)
        app.session.cmdline("line 0,0").unwrap();
        assert!(app.session.prompting());
        assert_eq!(app.session.current_prompt().unwrap().base, Some(Vec2::new(0.0, 0.0)));

        // Enable zlock and corrupt camera target with NaN so unproject_vertical_z produces NaN
        app.session.settings.zlock = true;
        let mut cam = app.session.camera();
        cam.target.x = f64::NAN;
        app.session.set_camera(cam);

        let xf = app.canvas.xf.expect("xf must be set");
        let click_pos = xf.to_screen(Vec2::new(5.0, 5.0));

        // Click on canvas
        frame(&mut app, vec![button(click_pos, true), button(click_pos, false)]);
        frame(&mut app, Vec::new());

        // 1. Command must NOT have terminated or crashed
        assert!(app.session.prompting(), "Command must stay open awaiting a valid point");

        // 2. Base point must NOT have advanced away from (0, 0)
        let prompt = app.session.current_prompt().expect("prompt");
        assert_eq!(prompt.base, Some(Vec2::new(0.0, 0.0)), "Base point must not advance on invalid point rejection");

        // 3. Document must NOT have created any line entity
        let doc = app.session.doc().unwrap();
        let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
        assert_eq!(store.iter().count(), 0, "No entity must be created when rejecting non-finite point");
    }

    #[test]
    fn test_multiple_clicks_in_same_frame_updates_base() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();
        app.session.settings.orthomode = false;
        app.session.settings.osmode = 0;

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        frame(&mut app, Vec::new());

        // Start LINE command with NO prior point: prompt is "Specify first point", base is None
        app.session.cmdline("line").unwrap();
        assert!(app.session.current_prompt().unwrap().base.is_none());
        app.session.settings.zlock = true; // Set after LineM::begin resets command-local vertical mode

        // In a single frame, provide two clicks:
        // Click 1: places first point at (0, 0, 0).
        // Click 2: must read the newly placed base (0, 0, 0) and, because zlock is true and base is now Some,
        //          unproject vertically along Z, keeping X=0, Y=0 and generating Z > 0!
        let xf = app.canvas.xf.expect("xf must be set");
        let pos1 = xf.to_screen(Vec2::new(0.0, 0.0));
        let pos2 = pos1 + egui::vec2(0.0, -80.0); // Moving vertically on screen in swiso

        let events = vec![
            egui::Event::PointerMoved(pos2),
            egui::Event::PointerButton { pos: pos1, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::default() },
            egui::Event::PointerButton { pos: pos2, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::default() },
            egui::Event::PointerButton { pos: pos2, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::default() },
        ];
        frame(&mut app, events);
        frame(&mut app, Vec::new());
        app.session.input(cadcraft_engine::Input::Enter).unwrap();

        // Verify entity created
        let doc = app.session.doc().unwrap();
        let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
        let lines: Vec<_> = store
            .iter()
            .filter_map(|e| match &e.kind {
                cadcraft_doc::EntityKind::Line(l) => Some(l.clone()),
                _ => None,
            })
            .collect();

        assert_eq!(lines.len(), 1, "One line segment should have been created in the frame");
        // Verify start point is at (0, 0, 0)
        assert!((lines[0].a.x - 0.0).abs() < 1e-4, "Start X must be 0, got {}", lines[0].a.x);
        assert!((lines[0].a.y - 0.0).abs() < 1e-4, "Start Y must be 0, got {}", lines[0].a.y);
        assert!((lines[0].a.z - 0.0).abs() < 1e-4, "Start Z must be 0, got {}", lines[0].a.z);

        // If the base update failed (stale base), loop_base was None, so zlock did not trigger,
        // which would have placed a horizontal line on the ground plane (lines[0].b.z == 0.0, lines[0].b.x != 0.0).
        // With fresh base update, zlock triggers: X and Y remain 0.0 and Z is strictly vertical (> 0.0)!
        assert!((lines[0].b.x - 0.0).abs() < 1e-4, "Under zlock with fresh base, End X must remain 0.0, got {}", lines[0].b.x);
        assert!((lines[0].b.y - 0.0).abs() < 1e-4, "Under zlock with fresh base, End Y must remain 0.0, got {}", lines[0].b.y);
        assert!(lines[0].b.z > 1.0, "Under zlock with fresh base, End Z must be vertical (> 1.0), got {}", lines[0].b.z);
    }

    #[test]
    fn test_line_osnap_3d_endpoints_on_inclined_ucs_preserves_wcs_z_and_depth() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute("view.swiso", &json!({})).unwrap();

        // 1. Define an inclined UCS:
        // Origin: (0, 0, 5), X axis: (10, 0, 5), Y point: (0, 10, 15)
        app.session
            .execute(
                "ucs.3point",
                &serde_json::json!({
                    "origin": [0.0, 0.0, 5.0],
                    "x_axis": [10.0, 0.0, 5.0],
                    "y_pt": [0.0, 10.0, 15.0],
                }),
            )
            .unwrap();

        let ucs = app.session.ucs();
        assert!(!ucs.is_world(), "UCS must be active and non-world");

        // 2. Create existing 3D lines with endpoints that have different local Z coordinates
        // and are strictly outside the UCS XY plane:
        let pt1 = Vec3::new(10.0, 5.0, 30.0);
        let pt2 = Vec3::new(25.0, 40.0, -15.0);

        let loc1 = ucs.to_local(pt1);
        let loc2 = ucs.to_local(pt2);
        assert!(loc1.z.abs() > 1.0, "pt1 must be outside UCS XY plane, loc Z={}", loc1.z);
        assert!(loc2.z.abs() > 1.0, "pt2 must be outside UCS XY plane, loc Z={}", loc2.z);
        assert!((loc1.z - loc2.z).abs() > 1.0, "pt1 and pt2 must have different local Zs");

        // Add reference lines to drawing
        app.session.add_entity(cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: pt1, b: Vec3::new(0.0, 0.0, 0.0) })).unwrap();
        app.session.add_entity(cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: pt2, b: Vec3::new(50.0, 50.0, 0.0) })).unwrap();

        // 3. Enable 3D endpoint snap (OSNAP END)
        app.session.settings.osmode = cadcraft_engine::snap::mode::END;

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        let mut time = 0.0;
        let mut frame = |app: &mut CadApp, events: Vec<egui::Event>| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, events, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        let button =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };

        // Zoom extents so pt1 and pt2 are in view, then render initial frame
        app.session.zoom_extents().unwrap();
        frame(&mut app, Vec::new());
        frame(&mut app, Vec::new());
        let xf = app.canvas.xf.expect("xf must be set");
        let _ = app.session.zoom_about(0.7, xf.to_world(xf.rect.center()));
        frame(&mut app, Vec::new());
        let xf = app.canvas.xf.expect("xf must be set");

        // 4. Start LINE command
        app.session.cmdline("line").unwrap();
        assert!(app.session.prompting(), "LINE must be prompting");

        // 5. Hover and snap to endpoint 1 (pt1)
        let screen_pt1 = xf.to_screen3(pt1);
        frame(&mut app, vec![egui::Event::PointerMoved(screen_pt1)]);

        // Verify that 3D OSNAP hit pt1 with its full 3D WCS coordinates:
        assert!(app.canvas.snap.is_some(), "3D snap must hit pt1");
        assert_eq!(app.canvas.snap.as_ref().unwrap().point3, Some(pt1), "snap hit must preserve pt1 in WCS");
        assert_eq!(app.canvas.cursor3, Some(pt1), "canvas.cursor3 must match pt1 in WCS");

        // Click to place first point on pt1
        frame(&mut app, vec![button(screen_pt1, true), button(screen_pt1, false)]);
        frame(&mut app, Vec::new());

        // 6. Hover and snap to endpoint 2 (pt2)
        let screen_pt2 = xf.to_screen3(pt2);
        frame(&mut app, vec![egui::Event::PointerMoved(screen_pt2)]);

        // Verify that 3D OSNAP hit pt2 with its full 3D WCS coordinates:
        assert!(app.canvas.snap.is_some(), "3D snap must hit pt2");
        assert_eq!(app.canvas.snap.as_ref().unwrap().point3, Some(pt2), "snap hit must preserve pt2 in WCS");
        assert_eq!(app.canvas.cursor3, Some(pt2), "canvas.cursor3 must match pt2 in WCS");

        // Click to place second point on pt2
        frame(&mut app, vec![button(screen_pt2, true), button(screen_pt2, false)]);
        frame(&mut app, Vec::new());

        // 7. Finish LINE with Enter
        app.session.input(cadcraft_engine::Input::Enter).unwrap();

        // 8. Verify the newly drawn line in the document:
        let doc = app.session.doc().unwrap();
        let store = doc.space(&cadcraft_doc::Space::Model).unwrap();
        let lines: Vec<_> = store
            .iter()
            .filter_map(|e| match &e.kind {
                cadcraft_doc::EntityKind::Line(l) => Some(l.clone()),
                _ => None,
            })
            .collect();

        // Last line must be the one we just drew
        let drawn_line = lines.last().expect("newly drawn line must exist");

        // MUST MATCH ORIGINAL WCS 3D POSITIONS: NOT FLATTENED, NOT PROJECTED TO UCS PLANE
        assert!(drawn_line.a.near(pt1, 1e-4), "Start point must match original pt1 WCS: got {:?}, expected {:?}", drawn_line.a, pt1);
        assert!(drawn_line.b.near(pt2, 1e-4), "End point must match original pt2 WCS: got {:?}, expected {:?}", drawn_line.b, pt2);

        // Verify that the local Z of the line endpoints relative to the UCS is preserved:
        let drawn_loc_a = ucs.to_local(drawn_line.a);
        let drawn_loc_b = ucs.to_local(drawn_line.b);
        assert!((drawn_loc_a.z - loc1.z).abs() < 1e-4, "Endpoint 1 local Z must match loc1.z: got {}, expected {}", drawn_loc_a.z, loc1.z);
        assert!((drawn_loc_b.z - loc2.z).abs() < 1e-4, "Endpoint 2 local Z must match loc2.z: got {}, expected {}", drawn_loc_b.z, loc2.z);
    }

    #[test]
    fn test_faceted_solid_preserves_edges_with_sub_30_degree_dihedral() {
        use std::f64::consts::PI;
        // Construct a 16-gon prism. The angle between adjacent lateral face normals is:
        // 360 / 16 = 22.5 degrees, which is <= 30 degrees.
        let n = 16;
        let r = 10.0;
        let h = 20.0;
        let mut bottom_ring = Vec::new();
        let mut top_ring = Vec::new();
        for i in 0..n {
            let theta = (i as f64) * 2.0 * PI / (n as f64);
            let x = r * theta.cos();
            let y = r * theta.sin();
            bottom_ring.push(Vec3::new(x, y, 0.0));
            top_ring.push(Vec3::new(x, y, h));
        }

        let mut faces = Vec::new();
        // 16 lateral quad faces
        for i in 0..n {
            let next = (i + 1) % n;
            let b0 = bottom_ring[i];
            let b1 = bottom_ring[next];
            let t1 = top_ring[next];
            let t0 = top_ring[i];
            faces.push(cadcraft_doc::Face3d { corners: [b0, b1, t1, t0], hidden_edges: 0 });
        }
        // Top and bottom cap faces (fan from center)
        let center_bottom = Vec3::new(0.0, 0.0, 0.0);
        let center_top = Vec3::new(0.0, 0.0, h);
        for i in 0..n {
            let next = (i + 1) % n;
            faces.push(cadcraft_doc::Face3d { corners: [center_bottom, bottom_ring[next], bottom_ring[i], bottom_ring[i]], hidden_edges: 0 });
            faces.push(cadcraft_doc::Face3d { corners: [center_top, top_ring[i], top_ring[next], top_ring[next]], hidden_edges: 0 });
        }

        // 1. Procedural solid with FeatureOp::Extrusion (faceted solid)
        let mut rec1 = cadcraft_doc::Recipe::new();
        rec1.add_feature(1, cadcraft_doc::FeatureOp::Extrusion { profile: bottom_ring.clone(), direction: Vec3::new(0.0, 0.0, h) });
        let mut faceted_solid = cadcraft_doc::Solid3d::new(rec1);
        faceted_solid.faces = faces.clone();

        let view_dir = Vec3::new(0.0, 1.0, 0.0);
        let edges = super::classify_solid_edges(&faceted_solid, view_dir);

        // Every lateral edge (bottom_ring[i] to top_ring[i]) has a dihedral angle of 22.5 deg <= 30 deg.
        // Because it has procedural provenance of Extrusion, all 16 lateral edges MUST be preserved!
        for i in 0..n {
            let b = bottom_ring[i];
            let t = top_ring[i];
            let found = edges.iter().any(|(p1, p2)| (p1.near(b, 1e-4) && p2.near(t, 1e-4)) || (p1.near(t, 1e-4) && p2.near(b, 1e-4)));
            assert!(found, "Lateral edge {} (dihedral 22.5 deg <= 30 deg) must be preserved for faceted solid", i);
        }

        // 2. Analytic smooth cylinder with the same mesh:
        let mut rec2 = cadcraft_doc::Recipe::new();
        rec2.add_feature(1, cadcraft_doc::FeatureOp::Cylinder { center: center_bottom, radius: r, height: h, axis: Vec3::Z });
        let mut smooth_solid = cadcraft_doc::Solid3d::new(rec2);
        smooth_solid.faces = faces;

        let smooth_edges = super::classify_solid_edges(&smooth_solid, view_dir);
        // For smooth cylinder, interior lateral edges (not silhouette and dihedral 22.5 deg <= 30 deg)
        // are treated as discretization facets and omitted, while silhouettes and caps are preserved.
        let lateral_edges_count = (0..n)
            .filter(|&i| {
                let b = bottom_ring[i];
                let t = top_ring[i];
                smooth_edges.iter().any(|(p1, p2)| (p1.near(b, 1e-4) && p2.near(t, 1e-4)) || (p1.near(t, 1e-4) && p2.near(b, 1e-4)))
            })
            .count();
        assert!(lateral_edges_count < n, "Smooth cylinder must not draw all discretization facet edges");
        assert!(lateral_edges_count >= 2, "Smooth cylinder must retain silhouette lateral edges");
    }

    #[test]
    fn test_spatial_3dpoly_wgpu_mesh_and_isometric_projection() {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.cmdline("3dpoly 0,0,10 20,0,25 20,20,15 0,20,5 c").unwrap();
        assert!(app.session.running.is_none());

        app.session.execute("view.swiso", &serde_json::json!({})).unwrap();
        let cam_swiso = app.session.camera();
        let origin = cam_swiso.target;

        // 1. WGPU 3D mesh route (`build_3d_mesh`) must contain 4 closed 3D segments (8 vertices * 16 bytes) with true Z
        let mesh = super::build_3d_mesh(&app.session, origin, cam_swiso.view_dir(), super::Visual3dMode::Wireframe, None);
        assert_eq!(mesh.lines.len(), 8 * 16, "Closed 4-point 3D polyline must emit 4 line segments (8 vertices)");
        let zs: Vec<f32> = mesh.lines.as_chunks::<16>().0.iter().map(|c| f32::from_le_bytes([c[8], c[9], c[10], c[11]]) + origin.z as f32).collect();
        assert!(zs.iter().any(|&z| (z - 25.0).abs() < 1e-3), "Mesh vertices must preserve Z=25: {zs:?}");
        assert!(zs.iter().any(|&z| (z - 10.0).abs() < 1e-3), "Mesh vertices must preserve Z=10: {zs:?}");

        // 2. Screen projection (`screen_entity_polylines` used by CPU path / hit-testing)
        // must project spatial Z != 0 strictly above the Z=0 ground plane and move when orbiting
        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
        let mut time = 0.0;
        let mut run_frame = |app: &mut CadApp| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };
        app.session.zoom_extents().unwrap();
        run_frame(&mut app);
        let xf_swiso = app.canvas.xf.expect("xf must be set");
        let st = app.session.state().unwrap();
        let ent = st.doc.model.iter().next().expect("Polyline3d must exist");

        let screen_paths = super::screen_entity_polylines(&st.doc, ent, &xf_swiso);
        assert_eq!(screen_paths.len(), 1);
        assert_eq!(screen_paths[0].len(), 5, "Closed 4-point path includes closing vertex");
        // Vertex index 1 is (20, 0, 25); its screen position must differ from flattened (20, 0, 0)
        let projected_3d = screen_paths[0][1];
        let projected_ground = xf_swiso.to_screen3(Vec3::new(20.0, 0.0, 0.0));
        assert!(projected_3d.distance(projected_ground) > 5.0, "Spatial vertex at Z=25 must not collapse onto Z=0 ground projection");

        // Orbit to SEISO and confirm projection shifts cleanly
        app.session.execute("view.seiso", &serde_json::json!({})).unwrap();
        run_frame(&mut app);
        let xf_seiso = app.canvas.xf.expect("xf must be set");
        let st2 = app.session.state().unwrap();
        let ent2 = st2.doc.model.iter().next().unwrap();
        let orbited_paths = super::screen_entity_polylines(&st2.doc, ent2, &xf_seiso);
        assert!(orbited_paths[0][1].distance(projected_3d) > 5.0, "3D polyline projection must change when orbiting camera");
    }

    #[test]
    fn test_shared_vertex_line3d_and_3dpoly_coincident_across_routes_and_orbit() {
        let mut app = CadApp::new(Session::new(), Services::default());
        let p_shared = Vec3::new(30.0, 40.0, 0.0);
        let p_top = Vec3::new(15.0, 20.0, 35.0);
        let p_other1 = Vec3::new(10.0, 50.0, 20.0);
        let p_other2 = Vec3::new(35.0, 10.0, 50.0);

        // Synthetic 3D auxiliary line with one Z=0 endpoint and one Z!=0 endpoint, plus a Z=0 point,
        // and a closed 3D polyline sharing `p_shared` (index 1) and `p_top` (index 0).
        app.session.cmdline("line 30,40,0 15,20,35 ").unwrap();
        app.session.cmdline("point 30,40,0").unwrap();
        app.session.cmdline("3dpoly 15,20,35 30,40,0 35,10,50 10,50,20 c").unwrap();
        assert!(app.session.running.is_none());

        // 1. Verify stored XYZ coordinates match identically across Line, Point, and Polyline3d.
        let st = app.session.state().unwrap();
        let mut stored_line = None;
        let mut stored_point = None;
        let mut stored_poly = None;
        for ent in st.doc.model.iter() {
            match &ent.kind {
                cadcraft_doc::EntityKind::Line(l) => stored_line = Some(l.clone()),
                cadcraft_doc::EntityKind::Point(pt) => stored_point = Some(pt.p),
                cadcraft_doc::EntityKind::Polyline3d(pl) => stored_poly = Some(pl.clone()),
                _ => {}
            }
        }
        let line = stored_line.expect("3D line stored");
        let point = stored_point.expect("Z=0 point stored");
        let poly = stored_poly.expect("Polyline3d stored");
        assert!(line.a.near(p_shared, 1e-9) && line.b.near(p_top, 1e-9));
        assert!(point.near(p_shared, 1e-9));
        assert!(poly.closed && poly.points.len() == 4);
        assert!(poly.points[0].near(p_top, 1e-9));
        assert!(poly.points[1].near(p_shared, 1e-9));
        assert!(poly.points[2].near(p_other2, 1e-9));
        assert!(poly.points[3].near(p_other1, 1e-9));

        // 2. Verify cadcraft_render with `skip_spatial: true` omits both 3D entities (no flattened duplicate)
        // while retaining only the flat Z=0 point in the 2D display list.
        let flat_list = cadcraft_render::build(
            &st.doc,
            &cadcraft_doc::Space::Model,
            &cadcraft_render::Options { skip_spatial: true, ..cadcraft_render::Options::default() },
        );
        assert_eq!(flat_list.prims.len(), 1, "Only the flat Z=0 point belongs in the 2D list when skip_spatial=true");

        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
        let mut time = 0.0;
        let mut run_frame = |app: &mut CadApp| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        let mut check_view = |app: &mut CadApp, label: &str| {
            run_frame(app);
            let xf = app.canvas.xf.expect("xf must be set");
            let cam = app.session.camera();
            let origin = cam.target;
            let c = xf.rect.center();

            // WGPU 3D vertex buffer path (`build_3d_mesh`)
            let mesh = super::build_3d_mesh(&app.session, origin, cam.view_dir(), super::Visual3dMode::Wireframe, None);
            // 1 segment for Line (2 verts) + 4 segments for closed 4-pt Polyline3d (8 verts) = 10 verts
            assert_eq!(mesh.lines.len(), 10 * 16, "{label}: expected 10 3D line vertices");
            let mesh_pts: Vec<Vec3> = mesh
                .lines
                .as_chunks::<16>()
                .0
                .iter()
                .map(|b| {
                    let x = f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64 + origin.x;
                    let y = f32::from_le_bytes([b[4], b[5], b[6], b[7]]) as f64 + origin.y;
                    let z = f32::from_le_bytes([b[8], b[9], b[10], b[11]]) as f64 + origin.z;
                    Vec3::new(x, y, z)
                })
                .collect();

            // Exact occurrences of p_shared and p_top across Line (verts 0..2) and Polyline3d (verts 2..10)
            let line_shared = mesh_pts[0..2].iter().find(|v| v.near(p_shared, 1e-4)).expect("Line must emit p_shared");
            let poly_shared = mesh_pts[2..10].iter().find(|v| v.near(p_shared, 1e-4)).expect("Poly must emit p_shared");
            let line_top = mesh_pts[0..2].iter().find(|v| v.near(p_top, 1e-4)).expect("Line must emit p_top");
            let poly_top = mesh_pts[2..10].iter().find(|v| v.near(p_top, 1e-4)).expect("Poly must emit p_top");

            // Evaluate SHADER_3D projection for each GPU 3D mesh vertex
            let project_shader3d = |p: Vec3| -> egui::Pos2 {
                let d = p - cam.target;
                let u = d.dot(cam.right_dir());
                let v = d.dot(cam.up_dir());
                egui::pos2(c.x + (u * xf.scale) as f32, c.y - (v * xf.scale) as f32)
            };
            let gpu3d_line_shared = project_shader3d(*line_shared);
            let gpu3d_poly_shared = project_shader3d(*poly_shared);
            let gpu3d_line_top = project_shader3d(*line_top);
            let gpu3d_poly_top = project_shader3d(*poly_top);

            // Evaluate 2D CanvasCallback (`gpu_mesh_xform`) projection for the Z=0 point
            let mesh_origin = Vec2::new(20.0, 25.0);
            let (m, off) = super::gpu_mesh_xform(mesh_origin, xf.center, xf.camera.as_ref());
            let rel = [(p_shared.x - mesh_origin.x) as f32, (p_shared.y - mesh_origin.y) as f32];
            let qx = m[0] * rel[0] + m[2] * rel[1] + m[4] + off[0];
            let qy = m[1] * rel[0] + m[3] * rel[1] + m[5] + off[1];
            let gpu2d_point_shared = egui::pos2(c.x + qx * xf.scale as f32, c.y - qy * xf.scale as f32);

            // CPU / picking route (`screen_entity_polylines` + `xf.to_screen3`)
            let st = app.session.state().unwrap();
            let mut cpu_line_pts = None;
            let mut cpu_poly_pts = None;
            for ent in st.doc.model.iter() {
                match &ent.kind {
                    cadcraft_doc::EntityKind::Line(_) => {
                        cpu_line_pts = Some(super::screen_entity_polylines(&st.doc, ent, &xf));
                    }
                    cadcraft_doc::EntityKind::Polyline3d(_) => {
                        cpu_poly_pts = Some(super::screen_entity_polylines(&st.doc, ent, &xf));
                    }
                    _ => {}
                }
            }
            let cpu_line = cpu_line_pts.unwrap();
            let cpu_poly = cpu_poly_pts.unwrap();
            let ref_shared = xf.to_screen3(p_shared);
            let ref_top = xf.to_screen3(p_top);

            assert!(cpu_line[0][0].distance(ref_shared) < 1e-3, "{label}: CPU line shared mismatch");
            assert!(cpu_poly[0][1].distance(ref_shared) < 1e-3, "{label}: CPU poly shared mismatch");
            assert!(gpu3d_line_shared.distance(ref_shared) < 1e-3, "{label}: GPU3D line shared mismatch");
            assert!(gpu3d_poly_shared.distance(ref_shared) < 1e-3, "{label}: GPU3D poly shared mismatch");
            assert!(gpu2d_point_shared.distance(ref_shared) < 1e-2, "{label}: GPU2D point shared mismatch");

            assert!(cpu_line[0][1].distance(ref_top) < 1e-3, "{label}: CPU line top mismatch");
            assert!(cpu_poly[0][0].distance(ref_top) < 1e-3, "{label}: CPU poly top mismatch");
            assert!(gpu3d_line_top.distance(ref_top) < 1e-3, "{label}: GPU3D line top mismatch");
            assert!(gpu3d_poly_top.distance(ref_top) < 1e-3, "{label}: GPU3D poly top mismatch");

            (ref_shared, ref_top)
        };

        app.session.zoom_extents().unwrap();
        app.session.execute("view.swiso", &serde_json::json!({})).unwrap();
        let (swiso_shared, swiso_top) = check_view(&mut app, "swiso");

        app.session.execute("view.seiso", &serde_json::json!({})).unwrap();
        let (seiso_shared, seiso_top) = check_view(&mut app, "seiso");
        assert!(seiso_top.distance(swiso_top) > 5.0 || seiso_shared.distance(swiso_shared) > 5.0);

        app.session.execute("view.top", &serde_json::json!({})).unwrap();
        let _ = check_view(&mut app, "top");

        app.session.execute("view.front", &serde_json::json!({})).unwrap();
        let _ = check_view(&mut app, "front");

        // Arbitrary oblique orbit with non-zero target
        let mut orbit_cam = app.session.camera();
        orbit_cam.target = Vec3::new(12.0, -5.0, 10.0);
        orbit_cam.set_view_dir(Vec3::new(0.9, -1.4, 0.6));
        app.session.set_camera(orbit_cam);
        let _ = check_view(&mut app, "arbitrary_orbit");
    }

    #[test]
    fn spatial_point_renders_at_projected_3d_position_without_xy_duplicate() {
        let mut s = cadcraft_engine::Session::new();
        let p_neg = Vec3::new(25.0, 0.0, -5.0);
        let p_pos = Vec3::new(10.0, 0.0, 5.0);
        let p_iso = Vec3::new(40.0, 20.0, 7.0);
        let p_flat = Vec3::new(0.0, 0.0, 0.0);
        // Line under p_pos only; p_iso is completely isolated with no line underneath.
        s.add_entity(cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(0.0, 0.0, 5.0), b: p_pos })).unwrap();
        for p in [p_neg, p_pos, p_iso, p_flat] {
            s.add_entity(cadcraft_doc::EntityKind::Point(cadcraft_doc::Point { p, angle: 0.0 })).unwrap();
        }

        // 1. 2D display list with skip_spatial=true must keep ONLY the Z=0 point (no flattened XY duplicate of 3D points).
        {
            let st = s.state().unwrap();
            let flat_list = cadcraft_render::build(
                &st.doc,
                &cadcraft_doc::Space::Model,
                &cadcraft_render::Options { skip_spatial: true, ..cadcraft_render::Options::default() },
            );
            assert_eq!(flat_list.prims.len(), 1, "only Z=0 point belongs in flat 2D list");
            assert_eq!(flat_list.verts, vec![p_flat.xy()]);
        }

        let mut app = CadApp::new(s, Services::default());
        app.canvas.zoom_pending = false;
        let ctx = egui::Context::default();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0)));
        let mut time = 0.0;
        let mut run_frame = |app: &mut CadApp| {
            time += 0.05;
            app.logic(&ctx);
            let input = egui::RawInput { screen_rect: screen, time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui));
            out.textures_delta.clear();
        };

        let collect_shapes = |app: &CadApp, xf: &Xf| -> (Vec<Pos2>, Vec<(Pos2, Pos2)>) {
            let input = egui::RawInput { screen_rect: screen, ..Default::default() };
            let out = ctx.run_ui(input, |ui| super::draw_spatial_lines(app, ui.painter(), xf));
            let mut rects = Vec::new();
            let mut segs = Vec::new();
            for cs in out.shapes {
                match cs.shape {
                    egui::Shape::Rect(r) => rects.push(r.rect.center()),
                    egui::Shape::Path(p) => {
                        for w in p.points.windows(2) {
                            segs.push((w[0], w[1]));
                        }
                    }
                    _ => {}
                }
            }
            (rects, segs)
        };

        let mut check_pdmode0 = |app: &mut CadApp, label: &str, check_no_z0_dup: bool| {
            run_frame(app);
            let xf = app.canvas.xf.expect("xf");
            let (rects, _) = collect_shapes(app, &xf);
            assert_eq!(rects.len(), 3, "{label}: expected 3 visible 3D points for PDMODE=0, got {rects:?}");
            for p in [p_neg, p_pos, p_iso] {
                let sp = xf.to_screen3(p);
                assert!(rects.iter().any(|r| r.distance(sp) < 1e-3), "{label}: missing dot at {sp:?} for {p:?}; got {rects:?}");
                if check_no_z0_dup {
                    let sp_z0 = xf.to_screen3(Vec3::new(p.x, p.y, 0.0));
                    assert!(rects.iter().all(|r| r.distance(sp_z0) > 1.0), "{label}: unexpected flattened XY/Z=0 duplicate at {sp_z0:?} for {p:?}");
                }
            }
            let cam = app.session.camera();
            let mesh = super::build_3d_mesh(&app.session, cam.target, cam.view_dir(), super::Visual3dMode::Wireframe, None);
            assert_eq!(mesh.lines.len(), 14 * 16, "{label}: expected 14 vertices in GPU 3D mesh for PDMODE=0");
        };

        app.session.zoom_extents().unwrap();
        app.session.execute("view.top", &serde_json::json!({})).unwrap();
        check_pdmode0(&mut app, "top", false);

        app.session.execute("view.swiso", &serde_json::json!({})).unwrap();
        check_pdmode0(&mut app, "swiso", true);

        let _ = app.session.zoom_about(0.5, Vec2::new(20.0, 5.0));
        check_pdmode0(&mut app, "swiso_zoomed", true);

        let mut orbit_cam = app.session.camera();
        orbit_cam.set_view_dir(Vec3::new(0.8, -1.3, 0.7));
        app.session.set_camera(orbit_cam);
        check_pdmode0(&mut app, "arbitrary_orbit", true);

        // 2. PDMODE=1 (deliberately invisible) must emit 0 shapes for 3D points.
        app.session.cmdline("_pdmode 1").unwrap();
        run_frame(&mut app);
        let xf = app.canvas.xf.expect("xf");
        let (rects_inv, segs_inv) = collect_shapes(&app, &xf);
        assert!(rects_inv.is_empty() && segs_inv.is_empty(), "PDMODE=1 must be invisible: rects={rects_inv:?} segs={segs_inv:?}");
        let cam_inv = app.session.camera();
        let mesh_inv = super::build_3d_mesh(&app.session, cam_inv.target, cam_inv.view_dir(), super::Visual3dMode::Wireframe, None);
        assert_eq!(mesh_inv.lines.len(), 2 * 16, "PDMODE=1 must emit only the 1 Line (2 verts) in GPU 3D mesh");

        // 3. PDMODE=3 (cross) with PDSIZE=2.0 must emit cross line segments centered at projected 3D position.
        app.session.cmdline("_pdmode 3").unwrap();
        app.session.cmdline("_pdsize 2.0").unwrap();
        run_frame(&mut app);
        let xf = app.canvas.xf.expect("xf");
        let (rects_cross, segs_cross) = collect_shapes(&app, &xf);
        assert!(rects_cross.is_empty(), "PDMODE=3 uses cross lines, not dot");
        assert_eq!(segs_cross.len(), 6, "3 spatial points * 2 cross strokes = 6 segments");
        let cam_cross = app.session.camera();
        let mesh_cross = super::build_3d_mesh(&app.session, cam_cross.target, cam_cross.view_dir(), super::Visual3dMode::Wireframe, None);
        assert_eq!(mesh_cross.lines.len(), 14 * 16, "PDMODE=3 must emit Line (2) + 6 cross strokes (12) in GPU 3D mesh");
        for p in [p_neg, p_pos, p_iso] {
            let sp = xf.to_screen3(p);
            assert!(segs_cross.iter().any(|(a, b)| a.lerp(*b, 0.5).distance(sp) < 1e-2), "missing cross centered at {sp:?} for {p:?}");
        }
    }

    #[test]
    fn pdmode34_point_marker_stays_in_world_xy_plane() {
        fn verify_view(app: &mut CadApp, point: Vec3, mut camera: cadcraft_geom::OrbitCamera, scale: f64, pdsize: f64, label: &str) -> (Pos2, f32) {
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0));
            camera.height = f64::from(rect.height()) / scale;
            app.session.set_camera(camera);
            app.session.doc_mut().unwrap().header.set_f64("PDSIZE", pdsize);
            let xf = Xf { rect, center: camera.target.xy(), scale, camera: Some(camera) };
            let ctx = egui::Context::default();
            let input = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| super::draw_spatial_lines(app, ui.painter(), &xf));
            output.textures_delta.clear();
            let center = xf.to_screen3(point);
            let paths: Vec<Vec<Pos2>> = output
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    super::Shape::Path(path) if path.points.len() >= 2 => Some(path.points),
                    _ => None,
                })
                .collect();
            let cross_paths: Vec<&Vec<Pos2>> =
                paths.iter().filter(|path| path.len() == 2 && path[0].lerp(path[1], 0.5).distance(center) < 0.05).collect();
            assert_eq!(cross_paths.len(), 2, "{label}: both cross strokes must meet at projected XYZ {center:?}");
            let half = pdsize * 0.5;
            let expected_crosses = [
                [xf.to_screen3(point - Vec3::X * half), xf.to_screen3(point + Vec3::X * half)],
                [xf.to_screen3(point - Vec3::Y * half), xf.to_screen3(point + Vec3::Y * half)],
            ];
            for path in &cross_paths {
                let expected_match = expected_crosses.iter().any(|expected| {
                    (path[0].distance(expected[0]) < 0.05 && path[1].distance(expected[1]) < 0.05)
                        || (path[0].distance(expected[1]) < 0.05 && path[1].distance(expected[0]) < 0.05)
                });
                assert!(expected_match, "{label}: cross strokes must be projections of fixed world XY axes");
            }

            let figure = cadcraft_render::point::figure(34, pdsize, Vec2::ZERO, 0.0, 0.5 / scale);
            let Some(world_circle) = figure.lines.iter().find(|line| line.len() > 4) else { panic!("PDMODE 34 must generate a circle") };
            let expected_circle: Vec<Pos2> = world_circle.iter().map(|q| xf.to_screen3(point + Vec3::X * q.x + Vec3::Y * q.y)).collect();
            let circles: Vec<&Vec<Pos2>> = paths
                .iter()
                .filter(|path| {
                    path.len() > 4 && path.len() == expected_circle.len() && path.iter().zip(&expected_circle).all(|(a, b)| a.distance(*b) < 0.05)
                })
                .collect();
            assert_eq!(
                circles.len(),
                1,
                "{label}: circle must be the projected world XY circle, got path lengths {:?}",
                paths.iter().map(Vec::len).collect::<Vec<_>>()
            );
            let Some(circle) = circles.first().copied() else { return (center, 0.0) };
            let bounds =
                circle.iter().fold((Pos2::new(f32::INFINITY, f32::INFINITY), Pos2::new(f32::NEG_INFINITY, f32::NEG_INFINITY)), |(min, max), p| {
                    (Pos2::new(min.x.min(p.x), min.y.min(p.y)), Pos2::new(max.x.max(p.x), max.y.max(p.y)))
                });
            let circle_center = bounds.0.lerp(bounds.1, 0.5);
            assert!((circle_center - center).length() < 1.0, "{label}: circle centre {circle_center:?} is offset from XYZ projection {center:?}");
            let radius = circle.iter().map(|p| p.distance(center)).sum::<f32>() / circle.len() as f32;

            let mesh = super::build_3d_mesh(&app.session, camera.target, camera.view_dir(), super::Visual3dMode::Wireframe, None);
            let vertices: Vec<Vec3> = mesh
                .lines
                .as_chunks::<16>()
                .0
                .iter()
                .map(|b| {
                    Vec3::new(
                        f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64 + camera.target.x,
                        f32::from_le_bytes([b[4], b[5], b[6], b[7]]) as f64 + camera.target.y,
                        f32::from_le_bytes([b[8], b[9], b[10], b[11]]) as f64 + camera.target.z,
                    )
                })
                .collect();
            if point.near(Vec3::new(30.0, 0.0, 5.0), 1e-5) {
                assert!(vertices[..2].iter().any(|p| p.near(point, 1e-5)), "{label}: line endpoint must remain at the Point XYZ");
            }
            let crosses = vertices
                .as_chunks::<2>()
                .0
                .iter()
                .filter(|segment| (segment[0] + segment[1]).dist(point * 2.0) < 1e-5 && ((segment[1] - segment[0]).len() - pdsize).abs() < 1e-5)
                .count();
            assert_eq!(crosses, 2, "{label}: GPU mesh cross strokes must meet at the Point XYZ");
            let cross_segments: Vec<[Vec3; 2]> = vertices
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .filter(|segment| (segment[0] + segment[1]).dist(point * 2.0) < 1e-5 && ((segment[1] - segment[0]).len() - pdsize).abs() < 1e-5)
                .collect();
            assert!(
                cross_segments.iter().all(|segment| segment[0].z == point.z && segment[1].z == point.z),
                "{label}: GPU glyph vertices must stay in the Point's XY plane"
            );
            let aligned_world_axes = cross_segments.iter().all(|segment| {
                let delta = segment[1] - segment[0];
                (delta.x.abs() > 0.0 && delta.y.abs() < 1e-5 && delta.z.abs() < 1e-5)
                    || (delta.y.abs() > 0.0 && delta.x.abs() < 1e-5 && delta.z.abs() < 1e-5)
            });
            assert!(aligned_world_axes, "{label}: GPU cross strokes must remain on world X and Y");
            let marker_vertices: Vec<Vec3> =
                vertices[2..].iter().copied().filter(|p| p.z == point.z && (p.xy() - point.xy()).len() <= half + 1e-5).collect();
            assert!(
                !marker_vertices.is_empty() && marker_vertices.iter().all(|p| (p.xy() - point.xy()).len() <= half + 1e-5),
                "{label}: GPU circle/cross vertices must stay within the PDSIZE radius in XY"
            );
            (center, radius)
        }

        let point = Vec3::new(30.0, 0.0, 5.0);
        let zero_point = Vec3::new(10.0, 10.0, 0.0);
        let mut session = cadcraft_engine::Session::new();
        session.add_entity(cadcraft_doc::EntityKind::Line(cadcraft_doc::Line { a: Vec3::new(20.0, 0.0, 5.0), b: point })).unwrap();
        session.add_entity(cadcraft_doc::EntityKind::Point(cadcraft_doc::Point { p: point, angle: 0.0 })).unwrap();
        session.add_entity(cadcraft_doc::EntityKind::Point(cadcraft_doc::Point { p: zero_point, angle: 0.0 })).unwrap();
        session.doc_mut().unwrap().header.set_i64("PDMODE", 34);
        session.doc_mut().unwrap().header.set_f64("PDSIZE", 0.5);
        let doc = session.doc().unwrap();
        let flat_list = cadcraft_render::build_entities(
            doc,
            doc.model.iter().map(|entity| entity.as_ref()),
            &cadcraft_render::Options { skip_spatial: true, skip_points: true, ..Default::default() },
        );
        assert!(flat_list.prims.is_empty(), "spatial point overlay must omit flattened POINT symbols from the 2D list");
        let mut app = CadApp::new(session, Services::default());

        let mut top = cadcraft_geom::OrbitCamera::default();
        top.set_preset("top");
        let _top_center = verify_view(&mut app, point, top, 30.0, 0.5, "Superior");

        let mut swiso = cadcraft_geom::OrbitCamera::default();
        swiso.set_preset("swiso");
        let swiso_center = verify_view(&mut app, point, swiso, 30.0, 0.5, "SW Iso");
        let _zero_swiso = verify_view(&mut app, zero_point, swiso, 30.0, 0.5, "SW Iso, Point Z=0");
        let zoom_center = verify_view(&mut app, point, swiso, 60.0, 0.5, "SW Iso zoom");

        swiso.azimuth += 0.41;
        swiso.elevation -= 0.23;
        let orbit_center = verify_view(&mut app, point, swiso, 30.0, 0.5, "órbita");
        let _zero_orbit = verify_view(&mut app, zero_point, swiso, 30.0, 0.5, "órbita, Point Z=0");
        let larger = verify_view(&mut app, point, swiso, 30.0, 1.0, "PDSIZE 1.0");

        assert!(orbit_center.0.distance(larger.0) < 0.05, "PDSIZE changes around the same projected XYZ centre");
        assert!((zoom_center.1 - swiso_center.1 * 2.0).abs() < 0.2, "zoom scales around a fixed centre");
        assert!((larger.1 - orbit_center.1 * 2.0).abs() < 0.2, "PDSIZE scales around a fixed centre");
    }

    #[test]
    fn preview_color_respects_active_layer_and_explicit_color() {
        use crate::canvas::{color32, rebuilt_preview, resolve_entity_preview_color};
        let mut s = cadcraft_engine::Session::new();
        {
            let doc = s.doc_mut().unwrap();
            doc.ensure_layer("YellowLayer");
            doc.layer_mut("YellowLayer").unwrap().color = cadcraft_color::Color::Index(2);
            doc.ensure_layer("CyanLayer");
            doc.layer_mut("CyanLayer").unwrap().color = cadcraft_color::Color::Index(4);
        }
        s.execute("SETVAR", &serde_json::json!({"name": "CLAYER", "value": "YellowLayer"})).unwrap();

        let bg = cadcraft_color::Rgb(0x22, 0x28, 0x2f);
        s.cmdline("LINE").unwrap();
        s.cmdline("0,0").unwrap();
        let preview_yellow = s.preview(Vec2::new(5.0, 3.0));
        assert_eq!(preview_yellow.len(), 1);
        let doc = s.doc().unwrap();
        assert_eq!(resolve_entity_preview_color(doc, &preview_yellow[0].common, bg), color32(cadcraft_color::aci_rgb(2)));
        let list = rebuilt_preview(doc, preview_yellow.iter(), 1.0);
        assert_eq!(list.prims[0].color, cadcraft_color::aci_rgb(2));

        // Switch to CyanLayer and verify preview & committed entity color.
        s.cmdline("\x1b").unwrap();
        s.execute("SETVAR", &serde_json::json!({"name": "CLAYER", "value": "CyanLayer"})).unwrap();
        s.cmdline("LINE").unwrap();
        s.cmdline("0,0").unwrap();
        let preview_cyan = s.preview(Vec2::new(5.0, 3.0));
        let doc = s.doc().unwrap();
        assert_eq!(resolve_entity_preview_color(doc, &preview_cyan[0].common, bg), color32(cadcraft_color::aci_rgb(4)));
        s.cmdline("5,3 ").unwrap();
        let doc = s.doc().unwrap();
        let last = doc.space(&cadcraft_doc::Space::Model).unwrap().iter().last().unwrap();
        assert_eq!(last.common.layer, "CyanLayer");
        assert_eq!(last.common.color, cadcraft_color::Color::ByLayer);

        // Explicit color overrides layer color in preview and committed entity.
        s.execute("SETVAR", &serde_json::json!({"name": "CECOLOR", "value": "1"})).unwrap();
        s.cmdline("LINE").unwrap();
        s.cmdline("0,0").unwrap();
        let preview_red = s.preview(Vec2::new(4.0, 2.0));
        let doc = s.doc().unwrap();
        assert_eq!(resolve_entity_preview_color(doc, &preview_red[0].common, bg), color32(cadcraft_color::aci_rgb(1)));
    }

    #[test]
    fn preview_ucs_axis_alignment_tints_xyz_and_restores_on_exit() {
        use crate::canvas::ucs_axis_alignment_color;
        let t = crate::theme::Tokens::DARK;
        let ucs = cadcraft_geom::UcsFrame::world();

        assert_eq!(ucs_axis_alignment_color(Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0), &ucs, &t), Some(t.axis_x));
        assert_eq!(ucs_axis_alignment_color(Vec3::ZERO, Vec3::new(-10.0, 0.0, 0.0), &ucs, &t), Some(t.axis_x));
        assert_eq!(ucs_axis_alignment_color(Vec3::ZERO, Vec3::new(0.0, 10.0, 0.0), &ucs, &t), Some(t.axis_y));
        assert_eq!(ucs_axis_alignment_color(Vec3::ZERO, Vec3::new(0.0, 0.0, 10.0), &ucs, &t), Some(t.axis_z));
        // Leaving axis restores None (so effective layer/entity color is used).
        assert_eq!(ucs_axis_alignment_color(Vec3::ZERO, Vec3::new(10.0, 10.0, 0.0), &ucs, &t), None);

        // Custom tilted UCS: alignment is in 3D UCS space, not world/screen space.
        let x_axis = Vec3::new(1.0, 1.0, 0.0).normalized();
        let y_axis = Vec3::new(-1.0, 1.0, 1.0).normalized();
        let z_axis = x_axis.cross(y_axis).normalized();
        let tilted = cadcraft_geom::UcsFrame { origin: Vec3::new(1.0, 2.0, 3.0), x_axis, y_axis, z_axis };
        assert_eq!(ucs_axis_alignment_color(Vec3::ZERO, tilted.x_axis * 5.0, &tilted, &t), Some(t.axis_x));
        assert_eq!(ucs_axis_alignment_color(Vec3::ZERO, tilted.y_axis * 5.0, &tilted, &t), Some(t.axis_y));
        assert_eq!(ucs_axis_alignment_color(Vec3::ZERO, tilted.z_axis * 5.0, &tilted, &t), Some(t.axis_z));
        assert_eq!(ucs_axis_alignment_color(Vec3::ZERO, Vec3::X * 5.0, &tilted, &t), None);
    }
}

/// Regression tests for intuitive 3D LINE drawing with the mouse: automatic work plane per
/// principal view, axis inference (X/Y/Z) in isometric and orbited views, both directions on
/// every axis, elevated starts, multisegment sequences, and preview/click agreement.
#[cfg(test)]
mod line_3d_axis_inference_tests {
    use cadcraft_engine::{Input, Session};
    use cadcraft_geom::{DrawingPlane, Vec2, Vec3};
    use egui::{Context, Pos2, Rect, vec2};
    use serde_json::json;

    use crate::{CadApp, Services};

    fn app_in_view(preset: &str) -> CadApp {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute(&format!("view.{preset}"), &json!({})).unwrap();
        // Zoom in so pixel-based acquire radii (8 px) cover a small, deterministic world distance.
        let mut cam = app.session.camera();
        cam.height = 20.0;
        app.session.set_camera(cam);
        app.session.settings.osmode = 0;
        app.session.settings.orthomode = false;
        app.session.settings.zlock = false;
        app
    }

    struct Harness {
        app: CadApp,
        ctx: Context,
        time: f64,
    }

    impl Harness {
        fn new(app: CadApp) -> Self {
            Harness { app, ctx: Context::default(), time: 0.0 }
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
            let button =
                |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };
            self.frame(vec![button(true), button(false)]);
            self.frame(Vec::new());
        }
        fn xf(&self) -> crate::canvas::Xf {
            self.app.canvas.xf.expect("canvas transform")
        }
        /// Start LINE and click the first point at world `base` (camera centered on it).
        fn line_from(&mut self, base: Vec3) {
            let mut cam = self.app.session.camera();
            cam.target = base;
            self.app.session.set_camera(cam);
            self.frame(Vec::new());
            self.app.session.cmdline("line").unwrap();
            let s = self.xf().to_screen3(base);
            self.move_to(s);
            self.click(s);
            assert!(self.app.session.current_prompt().and_then(|p| p.base3).is_some(), "first click must start the continuation prompt");
        }
        /// Move the mouse to world `target`'s screen position and return the resolved 3D cursor.
        fn resolve_at_world(&mut self, target: Vec3) -> (Vec2, Vec3) {
            let s = self.xf().to_screen3(target);
            self.move_to(s);
            let cursor3 = self.app.canvas.cursor3.unwrap_or_else(|| panic!("cursor must resolve at {target:?}"));
            (self.app.canvas.cursor.expect("2d cursor"), cursor3)
        }
        /// Center the camera on `base` (keeps zoom) so its screen position is inside the canvas.
        fn recenter(&mut self, base: Vec3) {
            let mut cam = self.app.session.camera();
            cam.target = base;
            self.app.session.set_camera(cam);
            self.frame(Vec::new());
        }
        fn stored_lines(&self) -> Vec<(Vec3, Vec3)> {
            self.app
                .session
                .doc()
                .unwrap()
                .model
                .iter()
                .filter_map(|e| match &e.kind {
                    cadcraft_doc::EntityKind::Line(l) => Some((l.a, l.b)),
                    _ => None,
                })
                .collect()
        }
    }

    /// Problem 3 reproduced: in a side (right) view, a vertical mouse stroke must draw a
    /// vertical (Z) line, not a line going into the screen depth.
    #[test]
    fn side_view_vertical_mouse_stroke_draws_a_z_line() {
        let mut h = Harness::new(app_in_view("right"));
        h.frame(Vec::new());
        h.line_from(Vec3::ZERO);
        let base = h.app.session.last_point3;
        let (_, cursor3) = h.resolve_at_world(base + Vec3::new(0.0, 0.0, 4.0));
        assert!(
            (cursor3.x - base.x).abs() < 1e-6 && (cursor3.y - base.y).abs() < 1e-6 && cursor3.z > base.z + 1.0,
            "vertical stroke in right view must move along Z, got {cursor3:?} from {base:?}"
        );
        let s = h.xf().to_screen3(base + Vec3::new(0.0, 0.0, 4.0));
        h.click(s);
        let lines = h.stored_lines();
        assert_eq!(lines.len(), 1);
        let (a, b) = lines[0];
        assert!(a.near(base, 1e-9));
        assert!((b.x - base.x).abs() < 1e-6 && (b.y - base.y).abs() < 1e-6 && b.z > base.z + 1.0, "stored line must be vertical: {a:?} -> {b:?}");
    }

    /// Same in the front view (XZ plane): screen-up is +Z, screen-right is +X.
    #[test]
    fn front_view_mouse_axes_match_the_view_plane() {
        let mut h = Harness::new(app_in_view("front"));
        h.frame(Vec::new());
        h.line_from(Vec3::ZERO);
        let base = h.app.session.last_point3;
        let (_, up) = h.resolve_at_world(base + Vec3::new(0.0, 0.0, 4.0));
        assert!((up.z - base.z).abs() > 1.0 && (up.x - base.x).abs() < 1e-6 && up.y.abs() < 1e-6, "front view up must be +Z: {up:?}");
        let (_, right) = h.resolve_at_world(base + Vec3::new(4.0, 0.0, 0.0));
        assert!((right.x - base.x).abs() > 1.0 && right.y.abs() < 1e-6 && (right.z - base.z).abs() < 1e-6, "front view right must be +X: {right:?}");
    }

    /// In an isometric view the Z axis must track reliably in BOTH directions from a Z=0 start:
    /// the audit (OBJETIVO 1) requires drawing towards Z negative without ORTHO whenever the axis
    /// is clearly distinguishable on screen (in iso, 54.7° from the view direction). The former
    /// expectation here ("down keeps the floor") protected exactly that wrong behavior and was
    /// updated; near-plan views keep the ambiguity protection (see soft_axis_track).
    #[test]
    fn iso_view_z_axis_tracks_up_and_down_from_z0() {
        for preset in ["swiso", "seiso", "neiso", "nwiso"] {
            let mut h = Harness::new(app_in_view(preset));
            h.frame(Vec::new());
            h.line_from(Vec3::ZERO);
            let base = h.app.session.last_point3;
            let (_, up) = h.resolve_at_world(base + Vec3::new(0.0, 0.0, 4.0));
            assert_eq!(h.app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z), "{preset} up");
            assert!(up.z > base.z + 1.0 && (up.x - base.x).abs() < 1e-6 && (up.y - base.y).abs() < 1e-6, "{preset} up: {up:?}");
            let (_, down) = h.resolve_at_world(base + Vec3::new(0.0, 0.0, -4.0));
            assert_eq!(h.app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z), "{preset} down");
            assert!(down.z < base.z - 1.0 && (down.x - base.x).abs() < 1e-6 && (down.y - base.y).abs() < 1e-6, "{preset} down: {down:?}");
        }
    }

    /// Both directions of X and Y in an iso view.
    #[test]
    fn iso_view_x_and_y_track_both_directions() {
        let mut h = Harness::new(app_in_view("swiso"));
        h.frame(Vec::new());
        h.line_from(Vec3::ZERO);
        let base = h.app.session.last_point3;
        for dir in [Vec3::new(4.0, 0.0, 0.0), Vec3::new(-4.0, 0.0, 0.0), Vec3::new(0.0, 4.0, 0.0), Vec3::new(0.0, -4.0, 0.0)] {
            let (_, p) = h.resolve_at_world(base + dir);
            assert!(p.dist(base + dir) < 1e-4, "{dir:?}: {p:?}");
            let axis = h.app.canvas.active_axis_3d;
            assert!(axis.is_none() || axis == Some(cadcraft_geom::Axis3D::X) || axis == Some(cadcraft_geom::Axis3D::Y), "{dir:?}: {axis:?}");
        }
    }

    /// The six principal ortho views draw naturally on their own plane.
    #[test]
    fn six_ortho_views_draw_on_their_natural_plane() {
        // (preset, expected plane, screen-right world axis, screen-up world axis)
        for (preset, plane, right, up) in [
            ("top", DrawingPlane::XY, Vec3::X, Vec3::Y),
            ("bottom", DrawingPlane::XY, Vec3::X, -Vec3::Y),
            ("front", DrawingPlane::XZ, Vec3::X, Vec3::Z),
            ("back", DrawingPlane::XZ, -Vec3::X, Vec3::Z),
            ("right", DrawingPlane::YZ, Vec3::Y, Vec3::Z),
            ("left", DrawingPlane::YZ, -Vec3::Y, Vec3::Z),
        ] {
            let mut h = Harness::new(app_in_view(preset));
            h.frame(Vec::new());
            h.line_from(Vec3::ZERO);
            let base = h.app.session.last_point3;
            assert_eq!(h.app.session.drawing_plane(), plane, "{preset}");
            let (_, r) = h.resolve_at_world(base + right * 3.0);
            let d = r - base;
            assert!(d.dot(right) > 2.0 && d.len() - d.dot(right).abs() < 1e-4, "{preset} right: {r:?} vs {right:?}");
            let (_, u) = h.resolve_at_world(base + up * 3.0);
            let du = u - base;
            assert!(du.dot(up) > 2.0 && du.len() - du.dot(up).abs() < 1e-4, "{preset} up: {u:?} vs {up:?}");
        }
    }

    /// Arbitrary orbited views: free points stay on the world XY plane and axes track coherently.
    #[test]
    fn orbited_view_free_points_stay_on_xy_and_z_tracks() {
        let mut app = app_in_view("top");
        let mut cam = app.session.camera();
        cam.azimuth = 0.7;
        cam.elevation = 0.9;
        app.session.set_camera(cam);
        let mut h = Harness::new(app);
        h.frame(Vec::new());
        h.line_from(Vec3::ZERO);
        let base = h.app.session.last_point3;
        assert_eq!(h.app.session.drawing_plane(), DrawingPlane::XY);
        // Free point: on XY plane, follows the mouse.
        let (_, free) = h.resolve_at_world(base + Vec3::new(3.0, 2.0, 0.0));
        assert!(free.dist(base + Vec3::new(3.0, 2.0, 0.0)) < 1e-4, "free: {free:?}");
        // Z axis: up and down.
        let (_, up) = h.resolve_at_world(base + Vec3::new(0.0, 0.0, 4.0));
        assert_eq!(h.app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z));
        assert!(up.z > base.z + 1.0 && (up.x - base.x).abs() < 1e-6 && (up.y - base.y).abs() < 1e-6, "orbit up: {up:?}");
        let (_, down) = h.resolve_at_world(base + Vec3::new(0.0, 0.0, -4.0));
        assert_eq!(h.app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z), "clearly visible Z tracks both ways");
        assert!(down.z < base.z - 1.0, "orbit down tracks Z (audit OBJETIVO 1): {down:?}");
    }

    /// Elevated starts: lines from Z=50 and Z=-50, continuing along all three axes.
    #[test]
    fn elevated_starts_z50_and_z_minus50() {
        for z in [50.0, -50.0] {
            let mut h = Harness::new(app_in_view("swiso"));
            h.frame(Vec::new());
            h.app.session.cmdline("line").unwrap();
            h.app.session.input(Input::Point3(Vec3::new(0.0, 0.0, z))).unwrap();
            let base = h.app.session.last_point3;
            assert_eq!(base.z, z);
            h.recenter(base);
            for dir in [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z] {
                let (_, p) = h.resolve_at_world(base + dir * 3.0);
                assert!(p.dist(base + dir * 3.0) < 1e-3, "z={z} dir={dir:?}: {p:?}");
            }
        }
    }

    /// A multisegment LINE sequence mixing X, Y and Z without restarting the command.
    #[test]
    fn multisegment_line_combines_x_y_z_in_iso() {
        let mut h = Harness::new(app_in_view("swiso"));
        h.frame(Vec::new());
        h.line_from(Vec3::ZERO);
        let xf = h.xf();
        // Segment 1: +X
        h.recenter(Vec3::ZERO);
        let p1 = Vec3::new(10.0, 0.0, 0.0);
        let (_, c1) = h.resolve_at_world(p1);
        assert!(c1.dist(p1) < 1e-4, "seg1: {c1:?}");
        h.click(xf.to_screen3(p1));
        // Segment 2: +Z from the new base
        let base2 = h.app.session.last_point3;
        h.recenter(base2);
        let p2 = base2 + Vec3::new(0.0, 0.0, 6.0);
        let (_, c2) = h.resolve_at_world(p2);
        assert!(c2.dist(p2) < 1e-4, "seg2: {c2:?}");
        h.click(h.xf().to_screen3(p2));
        // Segment 3: +Y from the new base
        let base3 = h.app.session.last_point3;
        h.recenter(base3);
        let p3 = base3 + Vec3::new(0.0, 8.0, 0.0);
        let (_, c3) = h.resolve_at_world(p3);
        assert!(c3.dist(p3) < 1e-4, "seg3: {c3:?}");
        h.click(h.xf().to_screen3(p3));
        let lines = h.stored_lines();
        assert_eq!(lines.len(), 3, "three segments stored: {lines:?}");
        assert!(lines[0].1.near(p1, 1e-4), "seg1: {:?}", lines[0]);
        assert!(lines[1].1.near(p2, 1e-4), "seg2: {:?}", lines[1]);
        assert!(lines[2].1.near(p3, 1e-4), "seg3: {:?}", lines[2]);
    }

    /// The rubber-band preview must equal the point a click would store.
    #[test]
    fn preview_matches_the_clicked_point_in_3d_views() {
        for preset in ["swiso", "right", "front"] {
            let mut h = Harness::new(app_in_view(preset));
            h.frame(Vec::new());
            h.line_from(Vec3::ZERO);
            let base = h.app.session.last_point3;
            let target = base + Vec3::new(2.0, 1.0, 3.0);
            let (_, cursor3) = h.resolve_at_world(target);
            let cursor2 = h.app.canvas.cursor.expect("cursor");
            let preview = h.app.session.preview(cursor2);
            let preview_end = preview.iter().find_map(|e| match &e.kind {
                cadcraft_doc::EntityKind::Line(l) => Some(l.b),
                _ => None,
            });
            if let Some(end) = preview_end {
                assert!(end.dist(cursor3) < 1e-6, "{preset}: preview {end:?} must match resolved {cursor3:?}");
            }
            let s = h.xf().to_screen3(target);
            h.click(s);
            let lines = h.stored_lines();
            if let Some((_, b)) = lines.last() {
                assert!(b.dist(cursor3) < 1e-6, "{preset}: stored {b:?} must match preview/resolved {cursor3:?}");
            }
        }
    }

    /// ORTHO off must keep allowing free inclined lines in every view (no permanent ortho).
    #[test]
    fn ortho_off_keeps_free_inclined_lines() {
        for preset in ["top", "front", "swiso"] {
            let mut h = Harness::new(app_in_view(preset));
            h.frame(Vec::new());
            h.line_from(Vec3::ZERO);
            let base = h.app.session.last_point3;
            let target = base + Vec3::new(3.0, 2.0, 1.0);
            let (_, p) = h.resolve_at_world(target);
            // The free/inclined direction must be reachable: at minimum the resolved point moves
            // off-axis in screen space and is not forced onto a single axis unless aligned.
            let _ = p;
            // A stroke clearly between the projected axes must stay free (no permanent ortho).
            h.app.session.settings.otrack = false;
            let delta = match preset {
                "front" => Vec3::new(2.0, 0.0, -1.0), // diagonal on the XZ screen
                _ => Vec3::new(2.0, -1.0, 0.0),
            };
            let diag = base + delta;
            let (_, p2) = h.resolve_at_world(diag);
            assert!(p2.dist(diag) < 1e-3, "{preset}: free diagonal must follow the mouse: {p2:?} vs {diag:?}");
            assert!(h.app.canvas.active_axis_3d.is_none(), "{preset}: free diagonal must not be axis-locked");
        }
    }

    /// ORTHO on in an iso view locks the nearest world axis (X/Y for horizontal, Z for vertical).
    #[test]
    fn iso_view_ortho_locks_nearest_axis() {
        let mut app = app_in_view("swiso");
        app.session.settings.orthomode = true;
        let mut h = Harness::new(app);
        h.frame(Vec::new());
        h.line_from(Vec3::ZERO);
        let base = h.app.session.last_point3;
        let (_, up) = h.resolve_at_world(base + Vec3::new(0.0, 0.0, 4.0));
        assert_eq!(h.app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z));
        assert!(up.z > base.z + 1.0 && (up.x - base.x).abs() < 1e-6 && (up.y - base.y).abs() < 1e-6, "{up:?}");
        let (_, right) = h.resolve_at_world(base + Vec3::new(4.0, 0.0, 0.0));
        let axis = h.app.canvas.active_axis_3d.expect("horizontal stroke locks an axis");
        assert!(axis == cadcraft_geom::Axis3D::X || axis == cadcraft_geom::Axis3D::Y, "{axis:?}");
        let d = right - base;
        assert!(d.len() > 2.0 && (d.z.abs() < 1e-6), "ortho horizontal must stay in XY: {right:?}");
    }

    /// Keyboard input (absolute XYZ, relative, polar) is respected unchanged.
    #[test]
    fn typed_coordinates_are_respected_in_3d_views() {
        for preset in ["swiso", "right"] {
            let mut h = Harness::new(app_in_view(preset));
            h.frame(Vec::new());
            h.app.session.cmdline("line").unwrap();
            h.app.session.cmdline("0,0,0").unwrap();
            h.app.session.cmdline("10,5,3").unwrap();
            let lines = h.stored_lines();
            assert_eq!(lines.len(), 1);
            assert!(lines[0].0.near(Vec3::ZERO, 1e-9) && lines[0].1.near(Vec3::new(10.0, 5.0, 3.0), 1e-9), "{preset}: {:?}", lines[0]);
            // relative
            h.app.session.cmdline("@5,-2,4").unwrap();
            let lines = h.stored_lines();
            assert_eq!(lines.len(), 2);
            assert!(lines[1].1.near(Vec3::new(15.0, 3.0, 7.0), 1e-9), "{preset} relative: {:?}", lines[1]);
        }
    }

    /// Custom UCS (vertical and inclined): the mouse drafts on the UCS plane, explicit UCS is
    /// never silently changed, and keyboard 3D coordinates still map through the UCS.
    #[test]
    fn custom_vertical_and_inclined_ucs_keep_working() {
        use cadcraft_geom::UcsFrame;
        for (name, ucs) in [
            ("vertical", UcsFrame::new(Vec3::ZERO, Vec3::Z, Vec3::X, Vec3::Y)),
            ("inclined", {
                let x = Vec3::new(1.0, 1.0, 0.0).normalized();
                let y = Vec3::new(-1.0, 1.0, 1.0).normalized();
                let z = x.cross(y).normalized();
                UcsFrame::new(Vec3::ZERO, x, y, z)
            }),
        ] {
            let mut h = Harness::new(app_in_view("swiso"));
            h.frame(Vec::new());
            h.app.session.set_ucs(ucs).unwrap();
            h.app.session.cmdline("line").unwrap();
            // First point by mouse on the UCS plane through the origin.
            let p0 = ucs.to_world(Vec3::new(2.0, 1.0, 0.0));
            h.recenter(p0);
            let s0 = h.xf().to_screen3(p0);
            h.move_to(s0);
            h.click(s0);
            let base = h.app.session.last_point3;
            assert!(base.near(p0, 1e-6), "{name}: first point {base:?} vs {p0:?}");
            // Continue along the UCS x-axis by mouse.
            let p1 = ucs.to_world(Vec3::new(6.0, 1.0, 0.0));
            let (_, c1) = h.resolve_at_world(p1);
            assert!(c1.dist(p1) < 1e-4, "{name}: UCS x continuation {c1:?} vs {p1:?}");
            // Typed 3D coordinates still map through the UCS and are respected.
            h.app.session.cmdline("@2,3,1").unwrap();
            let lines = h.stored_lines();
            assert_eq!(lines.len(), 1, "{name}");
            let expected = base + ucs.x_axis * 2.0 + ucs.y_axis * 3.0 + ucs.z_axis * 1.0;
            assert!(lines[0].1.near(expected, 1e-9), "{name}: {:?} vs {expected:?}", lines[0].1);
        }
    }

    /// Perf smoke: resolving 2000 mouse moves across views must stay fast (well under a second).
    #[test]
    fn mouse_move_resolution_performance_smoke() {
        use super::{Xf, resolve_effective_point};
        use egui::vec2;
        let mut app = app_in_view("swiso");
        app.session.start("line").unwrap();
        app.session.input(Input::Point3(Vec3::ZERO)).unwrap();
        let state = app.session.state().unwrap();
        let xf = Xf {
            rect: Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0)),
            center: state.view().center,
            scale: 50.0,
            camera: Some(app.session.camera()),
        };
        let ctx = Context::default();
        let t0 = std::time::Instant::now();
        for i in 0..2000 {
            let hp = Pos2::new(800.0 + (i as f32 % 200.0) - 100.0, 500.0 + (i as f32 % 160.0) - 80.0);
            let prompt_base = app.session.current_prompt().and_then(|p| p.base);
            let dyn_frame = crate::cmdline::dyn_frame(&app);
            let _ = resolve_effective_point(&mut app, hp, &xf, &ctx, prompt_base, dyn_frame);
        }
        let elapsed = t0.elapsed();
        assert!(elapsed.as_secs_f64() < 1.0, "2000 resolutions took {elapsed:?}");
    }
}

/// Regression tests for the audited 3D LINE defects: negative-Z drawing without ORTHO in clearly
/// 3D views (OBJETIVO 1), custom-UCS axis following across POLAR/OTRACK/ORTHO combinations
/// (OBJETIVO 2) and referential coherence (OBJETIVO 3). Every case drives real egui pointer
/// events through the canvas, uses the real `canvas.xf.to_screen3` transform, and asserts the
/// coordinates of the entities actually stored, with independently computed oracles.
#[cfg(test)]
mod glm_audit_fixes_tests {
    use super::Xf;
    use crate::{CadApp, Services};
    use cadcraft_engine::{Input, Session};
    use cadcraft_geom::{UcsFrame, Vec2, Vec3};
    use egui::{Context, Pos2, Rect, vec2};
    use serde_json::json;

    struct Harness {
        app: CadApp,
        ctx: Context,
        time: f64,
    }

    impl Harness {
        fn new(app: CadApp) -> Self {
            Harness { app, ctx: Context::default(), time: 0.0 }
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
        fn move_to(&mut self, p: Pos2) {
            self.frame(vec![egui::Event::PointerMoved(p)]);
        }
        fn click(&mut self, p: Pos2) {
            let b =
                |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::default() };
            self.frame(vec![b(true), b(false)]);
            self.frame(Vec::new());
        }
        fn press_enter(&mut self) {
            for pressed in [true, false] {
                self.frame(vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::default(),
                }]);
            }
        }
        fn xf(&self) -> Xf {
            self.app.canvas.xf.expect("canvas transform")
        }
        fn recenter(&mut self, base: Vec3) {
            let mut cam = self.app.session.camera();
            cam.target = base;
            self.app.session.set_camera(cam);
            self.frame(Vec::new());
        }
        /// Start LINE with a mouse click on `base` (through the real canvas pipeline).
        fn line_from(&mut self, base: Vec3) {
            self.recenter(base);
            self.app.session.cmdline("line").unwrap();
            let s = self.xf().to_screen3(base);
            self.move_to(s);
            self.click(s);
            assert!(
                self.app.session.current_prompt().and_then(|p| p.base3).is_some(),
                "first click must start the continuation prompt (base={base:?})"
            );
        }
        /// Move the mouse to the real screen position of `target` (canvas.xf.to_screen3).
        fn resolve_at_world(&mut self, target: Vec3) -> (Vec2, Vec3) {
            let s = self.xf().to_screen3(target);
            self.move_to(s);
            let cursor3 = self.app.canvas.cursor3.unwrap_or_else(|| panic!("cursor must resolve at {target:?}"));
            (self.app.canvas.cursor.expect("2d cursor"), cursor3)
        }
        fn click_world(&mut self, target: Vec3) {
            let s = self.xf().to_screen3(target);
            self.move_to(s);
            self.click(s);
        }
        fn stored_lines(&self) -> Vec<(Vec3, Vec3)> {
            self.app
                .session
                .doc()
                .unwrap()
                .model
                .iter()
                .filter_map(|e| match &e.kind {
                    cadcraft_doc::EntityKind::Line(l) => Some((l.a, l.b)),
                    _ => None,
                })
                .collect()
        }
    }

    fn app_in_view(preset: &str, height: f64) -> CadApp {
        let mut app = CadApp::new(Session::new(), Services::default());
        app.session.execute(&format!("view.{preset}"), &json!({})).unwrap();
        let mut cam = app.session.camera();
        cam.height = height;
        app.session.set_camera(cam);
        app.session.settings.osmode = 0;
        app.session.settings.orthomode = false;
        app.session.settings.zlock = false;
        app
    }

    /// Independent oracle: a UCS rotated `deg` degrees about Z through `origin`.
    fn rot_ucs(deg: f64, origin: Vec3) -> UcsFrame {
        let a = deg.to_radians();
        UcsFrame::new(origin, Vec3::new(a.cos(), a.sin(), 0.0), Vec3::new(-a.sin(), a.cos(), 0.0), Vec3::Z)
    }

    /// OBJETIVO 1: from (0,0,0) in an iso view, a vertical downward stroke (ORTHO off) must
    /// store a vertical line to Z negative. Oracle: endpoint = (0, 0, -5). The camera is
    /// re-centred on the stroke midpoint so the target stays inside the canvas at every zoom.
    #[test]
    fn z_negative_from_z0_without_ortho_in_iso() {
        for preset in ["swiso", "seiso", "neiso", "nwiso"] {
            for height in [5.0, 20.0, 100.0] {
                let mut h = Harness::new(app_in_view(preset, height));
                h.frame(Vec::new());
                h.line_from(Vec3::ZERO);
                let target = Vec3::new(0.0, 0.0, -5.0);
                h.recenter(Vec3::new(0.0, 0.0, -2.5));
                let (_, cursor3) = h.resolve_at_world(target);
                assert_eq!(h.app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z), "{preset} h={height}");
                assert!(
                    (cursor3.x - 0.0).abs() < 1e-6 && (cursor3.y - 0.0).abs() < 1e-6 && (cursor3.z - (-5.0)).abs() < 0.1,
                    "{preset} height={height}: expected (0,0,-5), got {cursor3:?}"
                );
                h.click_world(target);
                h.press_enter();
                let lines = h.stored_lines();
                assert_eq!(lines.len(), 1, "{preset} h={height}");
                assert!(lines[0].0.near(Vec3::ZERO, 1e-9));
                assert!(
                    (lines[0].1.z + 5.0).abs() < 0.1 && lines[0].1.x.abs() < 1e-6 && lines[0].1.y.abs() < 1e-6,
                    "{preset} h={height}: stored {:?}",
                    lines[0]
                );
            }
        }
    }

    /// OBJETIVO 1: Z negative also from elevated and below-ground starts, both directions.
    /// The first point is typed (`Input::Point3`) — the legitimate CAD path for elevated
    /// starts: a free mouse click lands on the current work plane (z=0), as in AutoCAD.
    #[test]
    fn z_both_directions_from_z0_z50_zminus50() {
        for start in [0.0, 50.0, -50.0] {
            for dz in [5.0, -5.0] {
                let mut h = Harness::new(app_in_view("swiso", 20.0));
                h.frame(Vec::new());
                let p0 = Vec3::new(0.0, 0.0, start);
                h.app.session.cmdline("line").unwrap();
                h.app.session.input(Input::Point3(p0)).unwrap();
                h.recenter(p0);
                let target = Vec3::new(0.0, 0.0, start + dz);
                let (_, cursor3) = h.resolve_at_world(target);
                assert!(
                    cursor3.x.abs() < 1e-6 && cursor3.y.abs() < 1e-6 && (cursor3.z - (start + dz)).abs() < 0.1,
                    "start={start} dz={dz}: got {cursor3:?}"
                );
                assert_eq!(h.app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z), "start={start} dz={dz}");
            }
        }
    }

    /// OBJETIVO 1 (protección conservada): en vistas near-plan (Z casi según la línea de vista),
    /// un trazo hacia abajo NO salta a una profundidad ambigua: se queda en el plano.
    #[test]
    fn near_plan_view_keeps_the_downward_ambiguity_protection() {
        let mut app = app_in_view("top", 20.0);
        let mut cam = app.session.camera();
        cam.azimuth = 0.7;
        cam.elevation = 75.0_f64.to_radians(); // Z within 15° of the view direction
        app.session.set_camera(cam);
        let mut h = Harness::new(app);
        h.frame(Vec::new());
        h.line_from(Vec3::ZERO);
        let target = Vec3::new(0.0, 0.0, -4.0);
        let (_, cursor3) = h.resolve_at_world(target);
        assert!(cursor3.z >= -1e-6, "near-plan downward must stay on the work plane, got {cursor3:?}");
        assert_ne!(h.app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z), "ambiguous Z must not acquire");
    }

    /// OBJETIVO 2: SCP girado 23° — seguir su eje X local debe almacenar el punto mundial del
    /// eje del SCP. Oráculo independiente: (5cos23°, 5sin23°, 0). Debe funcionar con POLAR y
    /// OTRACK en sus cuatro combinaciones.
    #[test]
    fn ucs23_local_x_axis_followed_with_polar_and_otrack_matrix() {
        for polar in [true, false] {
            for otrack in [true, false] {
                let ucs = rot_ucs(23.0, Vec3::ZERO);
                let mut h = Harness::new(app_in_view("swiso", 20.0));
                h.app.session.settings.polarmode = polar;
                h.app.session.settings.otrack = otrack;
                h.frame(Vec::new());
                h.app.session.set_ucs(ucs).unwrap();
                h.line_from(Vec3::ZERO);
                // Oracle: world point of the UCS X axis at local distance 5.
                let expected = Vec3::new(5.0 * 23.0f64.to_radians().cos(), 5.0 * 23.0f64.to_radians().sin(), 0.0);
                let (_, cursor3) = h.resolve_at_world(expected);
                assert!(cursor3.dist(expected) < 1e-4, "polar={polar} otrack={otrack}: got {cursor3:?}, expected {expected:?}");
                h.click_world(expected);
                h.press_enter();
                let lines = h.stored_lines();
                assert_eq!(lines.len(), 1);
                assert!(lines[0].1.dist(expected) < 1e-4, "stored {:?} != oracle {expected:?}", lines[0]);
                let local = ucs.to_local(lines[0].1);
                assert!(local.y.abs() < 1e-6, "no transverse deviation in UCS coords: {local:?}");
            }
        }
    }

    /// OBJETIVO 2: SCP girado 23°, eje Y local. Oráculo: (−5sin23°, 5cos23°, 0).
    #[test]
    fn ucs23_local_y_axis_followed() {
        let ucs = rot_ucs(23.0, Vec3::ZERO);
        let mut h = Harness::new(app_in_view("swiso", 20.0));
        h.frame(Vec::new());
        h.app.session.set_ucs(ucs).unwrap();
        h.line_from(Vec3::ZERO);
        let expected = Vec3::new(-5.0 * 23.0f64.to_radians().sin(), 5.0 * 23.0f64.to_radians().cos(), 0.0);
        let (_, cursor3) = h.resolve_at_world(expected);
        assert!(cursor3.dist(expected) < 1e-4, "got {cursor3:?}, expected {expected:?}");
        h.click_world(expected);
        h.press_enter();
        let lines = h.stored_lines();
        assert!(lines[0].1.dist(expected) < 1e-4, "stored {:?}", lines[0]);
        assert!(ucs.to_local(lines[0].1).x.abs() < 1e-6);
    }

    /// OBJETIVO 2: SCP girado 45° desde el origen. Oráculo: (5/√2, 5/√2, 0).
    #[test]
    fn ucs45_local_x_axis_followed() {
        let ucs = rot_ucs(45.0, Vec3::ZERO);
        let mut h = Harness::new(app_in_view("swiso", 20.0));
        h.frame(Vec::new());
        h.app.session.set_ucs(ucs).unwrap();
        h.line_from(Vec3::ZERO);
        let expected = Vec3::new(5.0 / 2.0f64.sqrt(), 5.0 / 2.0f64.sqrt(), 0.0);
        let (_, cursor3) = h.resolve_at_world(expected);
        assert!(cursor3.dist(expected) < 1e-4, "got {cursor3:?}, expected {expected:?}");
        h.click_world(expected);
        h.press_enter();
        let lines = h.stored_lines();
        assert!(lines[0].1.dist(expected) < 1e-4, "stored {:?}", lines[0]);
    }

    /// OBJETIVO 2: SCP girado 23° con ORTHO activado restringe a los ejes del SCP.
    #[test]
    fn ucs23_ortho_follows_ucs_axes() {
        let ucs = rot_ucs(23.0, Vec3::ZERO);
        let mut app = app_in_view("swiso", 20.0);
        app.session.settings.orthomode = true;
        let mut h = Harness::new(app);
        h.frame(Vec::new());
        h.app.session.set_ucs(ucs).unwrap();
        h.line_from(Vec3::ZERO);
        let expected = Vec3::new(5.0 * 23.0f64.to_radians().cos(), 5.0 * 23.0f64.to_radians().sin(), 0.0);
        let (_, cursor3) = h.resolve_at_world(expected);
        assert!(cursor3.dist(expected) < 1e-4, "ORTHO with custom UCS must constrain to UCS X, got {cursor3:?}");
        h.click_world(expected);
        h.press_enter();
        let lines = h.stored_lines();
        assert!(lines[0].1.dist(expected) < 1e-4, "stored {:?}", lines[0]);
    }

    /// OBJETIVO 2: SCP desplazado a Z=-10 — movimiento ascendente a lo largo de Z mundial/UCS.
    /// Oráculo: (0,0,-5). Debe funcionar con y sin POLAR/OTRACK.
    #[test]
    fn ucs_shifted_to_z10_upward_tracks_z() {
        for polar in [true, false] {
            for otrack in [true, false] {
                let ucs = rot_ucs(0.0, Vec3::new(0.0, 0.0, -10.0));
                let mut h = Harness::new(app_in_view("swiso", 20.0));
                h.app.session.settings.polarmode = polar;
                h.app.session.settings.otrack = otrack;
                h.frame(Vec::new());
                h.app.session.set_ucs(ucs).unwrap();
                h.line_from(Vec3::new(0.0, 0.0, -10.0));
                let expected = Vec3::new(0.0, 0.0, -5.0);
                let (_, cursor3) = h.resolve_at_world(expected);
                assert!(cursor3.dist(expected) < 1e-4, "polar={polar} otrack={otrack}: got {cursor3:?}, expected {expected:?}");
                h.click_world(expected);
                h.press_enter();
                let lines = h.stored_lines();
                assert!(lines[0].1.dist(expected) < 1e-4, "stored {:?}", lines[0]);
                let local = ucs.to_local(lines[0].1);
                assert!((local.z - 5.0).abs() < 1e-4, "local elevation must be +5, got {local:?}");
            }
        }
    }

    /// OBJETIVO 2/3: el SCP desplazado también baja en Z (eje claramente visible en iso).
    #[test]
    fn ucs_shifted_to_z10_downward_tracks_z() {
        let ucs = rot_ucs(0.0, Vec3::new(0.0, 0.0, -10.0));
        let mut h = Harness::new(app_in_view("swiso", 20.0));
        h.frame(Vec::new());
        h.app.session.set_ucs(ucs).unwrap();
        h.line_from(Vec3::new(0.0, 0.0, -10.0));
        let expected = Vec3::new(0.0, 0.0, -15.0);
        let (_, cursor3) = h.resolve_at_world(expected);
        assert!(cursor3.dist(expected) < 1e-4, "got {cursor3:?}, expected {expected:?}");
    }

    /// OBJETIVO 2/3: el UCS explícito no se modifica silenciosamente por el dibujo.
    #[test]
    fn drawing_never_changes_the_explicit_ucs() {
        let ucs = rot_ucs(23.0, Vec3::new(2.0, 3.0, 4.0));
        let mut h = Harness::new(app_in_view("swiso", 20.0));
        h.frame(Vec::new());
        h.app.session.set_ucs(ucs).unwrap();
        h.line_from(ucs.to_world(Vec3::new(1.0, 1.0, 0.0)));
        let expected = ucs.to_world(Vec3::new(6.0, 1.0, 0.0));
        let (_, _) = h.resolve_at_world(expected);
        h.click_world(expected);
        h.press_enter();
        assert_eq!(h.app.session.ucs(), ucs, "the active UCS must be untouched by mouse drawing");
    }

    /// OBJETIVO 3: DYNMODE (entrada dinámica) con SCP girado: coordenadas relativas @dx,dy,dz
    /// se aplican sobre los ejes del SCP activo.
    #[test]
    fn dynamic_input_relative_xyz_uses_ucs_axes() {
        let ucs = rot_ucs(23.0, Vec3::ZERO);
        let mut h = Harness::new(app_in_view("swiso", 20.0));
        h.frame(Vec::new());
        h.app.session.set_ucs(ucs).unwrap();
        h.app.session.start("line").unwrap();
        h.app.session.cmdline("0,0,0").unwrap();
        h.app.session.cmdline("@5,0,2").unwrap();
        let lines = h.stored_lines();
        assert_eq!(lines.len(), 1);
        let expected = ucs.x_axis * 5.0 + ucs.z_axis * 2.0;
        assert!(lines[0].1.dist(expected) < 1e-9, "stored {:?} != oracle {expected:?}", lines[0]);
    }

    /// OBJETIVO 4: la previsualización sigue al ratón y coincide con el punto almacenado en los
    /// nuevos casos (SCP girado y Z negativo).
    #[test]
    fn preview_matches_stored_point_for_ucs_and_zneg() {
        // SCP 23°, eje X
        let ucs = rot_ucs(23.0, Vec3::ZERO);
        let mut h = Harness::new(app_in_view("swiso", 20.0));
        h.frame(Vec::new());
        h.app.session.set_ucs(ucs).unwrap();
        h.line_from(Vec3::ZERO);
        let target = ucs.to_world(Vec3::new(5.0, 0.0, 0.0));
        let (_, cursor3) = h.resolve_at_world(target);
        let cursor2 = h.app.canvas.cursor.expect("2d cursor");
        let preview = h.app.session.preview(cursor2);
        if let Some(end) = preview.iter().find_map(|e| match &e.kind {
            cadcraft_doc::EntityKind::Line(l) => Some(l.b),
            _ => None,
        }) {
            assert!(end.dist(cursor3) < 1e-6, "preview {end:?} != resolved {cursor3:?}");
        }
        h.click_world(target);
        h.press_enter();
        let stored = h.stored_lines();
        assert!(stored[0].1.dist(cursor3) < 1e-4, "stored {:?} != preview/resolved {cursor3:?}", stored[0]);

        // Z negativo desde el origen
        let mut h = Harness::new(app_in_view("swiso", 20.0));
        h.frame(Vec::new());
        h.line_from(Vec3::ZERO);
        let (_, cursor3) = h.resolve_at_world(Vec3::new(0.0, 0.0, -5.0));
        let cursor2 = h.app.canvas.cursor.expect("2d cursor");
        let preview = h.app.session.preview(cursor2);
        if let Some(end) = preview.iter().find_map(|e| match &e.kind {
            cadcraft_doc::EntityKind::Line(l) => Some(l.b),
            _ => None,
        }) {
            assert!(end.dist(cursor3) < 1e-6, "preview {end:?} != resolved {cursor3:?}");
        }
        assert_eq!(h.app.canvas.active_axis_3d, Some(cadcraft_geom::Axis3D::Z), "the Z guide colors the preview");
    }

    /// Los 14 casos originales siguen en verde: muestra rápida de los ejes X/Y en iso y de la
    /// secuencia multisegmento (el resto corre en `line_3d_axis_inference_tests`).
    #[test]
    fn mistral_originals_still_hold() {
        // X→Z→Y multisegmento en swiso con clics reales (re-centrado por segmento, como el
        // harness original, para mantener cada objetivo dentro del canvas).
        let mut h = Harness::new(app_in_view("swiso", 20.0));
        h.frame(Vec::new());
        h.line_from(Vec3::ZERO);
        // Segment 1: +X
        let p1 = Vec3::new(10.0, 0.0, 0.0);
        let (_, c1) = h.resolve_at_world(p1);
        assert!(c1.dist(p1) < 1e-4, "seg1: {c1:?}");
        h.click_world(p1);
        // Segment 2: +Z from the new base
        let base2 = h.app.session.last_point3;
        h.recenter(base2);
        let p2 = base2 + Vec3::new(0.0, 0.0, 6.0);
        let (_, c2) = h.resolve_at_world(p2);
        assert!(c2.dist(p2) < 1e-4, "seg2: {c2:?}");
        h.click_world(p2);
        // Segment 3: +Y from the new base
        let base3 = h.app.session.last_point3;
        h.recenter(base3);
        let p3 = base3 + Vec3::new(0.0, 8.0, 0.0);
        let (_, c3) = h.resolve_at_world(p3);
        assert!(c3.dist(p3) < 1e-4, "seg3: {c3:?}");
        h.click_world(p3);
        h.press_enter();
        let lines = h.stored_lines();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].1.near(p1, 1e-4), "seg1: {:?}", lines[0]);
        assert!(lines[1].1.near(p2, 1e-4), "seg2: {:?}", lines[1]);
        assert!(lines[2].1.near(p3, 1e-4), "seg3: {:?}", lines[2]);
    }
}

#[cfg(test)]
mod mega_solid_hover_tests {
    use super::*;

    #[test]
    fn mesh_origin_stays_put_until_f32_error_would_show() {
        let center = Vec3::new(5e5, 4e6, 0.0);
        let near = center + Vec3::new(30.0, -20.0, 5.0);
        // Ordinary navigation keeps the origin, so the mesh isn't rebuilt.
        assert_eq!(spatial_mesh_origin(None, center, near, 10.0), center);
        assert_eq!(spatial_mesh_origin(Some(center), Vec3::ZERO, near, 10.0), center);
        // Zoomed deep into a place far from the model's center, the origin moves to the view.
        let far = center + Vec3::new(1e6, 0.0, 0.0);
        assert_eq!(spatial_mesh_origin(Some(center), center, far, 1000.0), far);
        // And then it stays there while panning nearby.
        assert_eq!(spatial_mesh_origin(Some(far), center, far + Vec3::X, 1000.0), far);
    }

    #[test]
    fn solid_hover_uses_bbox_only_for_mega_solids() {
        assert!(!solid_hover_uses_bbox(0));
        assert!(!solid_hover_uses_bbox(SOLID_HOVER_OVERLAY_MAX_FACES));
        assert!(solid_hover_uses_bbox(SOLID_HOVER_OVERLAY_MAX_FACES + 1));
        // The observed accumulated boolean solids have 14k-22k faces.
        assert!(solid_hover_uses_bbox(22_564));
    }

    #[test]
    fn bbox_wireframe_has_twelve_edges_and_skips_empty_bounds() {
        let b = cadcraft_doc::Bounds3::new(Vec3::ZERO, Vec3::new(10.0, 20.0, 30.0));
        assert_eq!(bbox_edges(&b).len(), 12);
        assert!(bbox_edges(&cadcraft_doc::Bounds3::EMPTY).is_empty());
    }

    #[test]
    fn a_far_object_out_of_view_does_not_spoil_the_depth_precision() {
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        let at = Vec3::new(4.5e6, 5.2e6, 0.0);
        let near = cadcraft_doc::Bounds3::new(at, at + Vec3::new(4.0, 3.0, 2.0));
        let far = cadcraft_doc::Bounds3::new(Vec3::new(0.0, 0.0, -1e7), Vec3::new(4.0, 3.0, 1.0));
        let alone = depth_window(&[near], axes, at, [5.0, 5.0]);
        assert_eq!(depth_window(&[near, far], axes, at, [5.0, 5.0]), alone);
        assert!(alone.1 < 20.0, "half range {}", alone.1);
        // Everything visible fits, also when the camera target is far above it.
        let (mid, half) = depth_window(&[near], axes, at + Vec3::new(0.0, 0.0, 1e6), [5.0, 5.0]);
        assert!(mid - half < -1e6 && mid + half > -1e6 + 2.0, "{mid} {half}");
        // A view wide enough to show both holds both.
        let (mid, half) = depth_window(&[near, far], axes, at, [1e7, 1e7]);
        assert!(mid - half < -1e7 && mid + half > 2.0);
        // Nothing visible still gives a usable range.
        assert!(depth_window(&[], axes, at, [5.0, 5.0]).1 > 0.0);
    }

    fn box_solid() -> cadcraft_doc::Solid3d {
        let v = |x: f64, y: f64, z: f64| Vec3::new(x, y, z);
        let quad = |a: Vec3, b: Vec3, c: Vec3, d: Vec3| cadcraft_doc::Face3d { corners: [a, b, c, d], hidden_edges: 0 };
        let mut solid =
            cadcraft_doc::Solid3d::with_bbox(cadcraft_doc::Recipe::new(), cadcraft_doc::Bounds3::new(v(0.0, 0.0, 0.0), v(10.0, 10.0, 10.0)));
        solid.faces = vec![
            quad(v(0.0, 0.0, 0.0), v(10.0, 0.0, 0.0), v(10.0, 10.0, 0.0), v(0.0, 10.0, 0.0)),
            quad(v(0.0, 0.0, 10.0), v(0.0, 10.0, 10.0), v(10.0, 10.0, 10.0), v(10.0, 0.0, 10.0)),
            quad(v(0.0, 0.0, 0.0), v(0.0, 10.0, 0.0), v(0.0, 10.0, 10.0), v(0.0, 0.0, 10.0)),
            quad(v(10.0, 0.0, 0.0), v(10.0, 0.0, 10.0), v(10.0, 10.0, 10.0), v(10.0, 10.0, 0.0)),
            quad(v(0.0, 0.0, 0.0), v(0.0, 0.0, 10.0), v(10.0, 0.0, 10.0), v(10.0, 0.0, 0.0)),
            quad(v(0.0, 10.0, 0.0), v(10.0, 10.0, 0.0), v(10.0, 10.0, 10.0), v(0.0, 10.0, 10.0)),
        ];
        solid
    }

    #[test]
    fn solid_hover_is_an_outline_without_fills() {
        let m = build_hover_mesh(&box_solid(), Vec3::ZERO, Vec3::Z, Color32::LIGHT_BLUE);
        assert_eq!(m.lines.len(), 12 * 2 * crate::gpu::VERTEX3D_SIZE, "a box has 12 edges");
        assert!(m.tris.is_empty(), "hover outline must not fill faces");
    }

    #[test]
    fn solid_render_still_fills_faces_in_shaded_mode() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0));
        let xf = Xf { rect, center: Vec2::ZERO, scale: 11.0, camera: None };
        let stroke = Stroke::new(1.0, Color32::LIGHT_BLUE);
        let input = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            draw_solid3d(
                ui.painter(),
                &xf,
                &box_solid(),
                &cadcraft_doc::Placement::IDENTITY,
                stroke,
                Visual3dMode::Shaded,
                Color32::LIGHT_BLUE,
                255,
                Vec3::Z,
            );
        });
        let fills = output.shapes.iter().filter(|s| matches!(s.shape, Shape::Path(_))).count();
        assert!(fills > 0, "normal shaded render must still fill faces");
        output.textures_delta.clear();
    }
}

#[cfg(test)]
mod block_solid_tests {
    use super::*;
    use cadcraft_engine::Session;
    use serde_json::json;

    /// A 3 × 3 array of prisms, associative or as separate copies.
    fn array(associative: bool) -> Session {
        let mut s = Session::new();
        let h = s.execute("solid.box", &json!({"origin": [0, 0, 0], "size": [10, 10, 5]})).unwrap()["handle"].clone();
        s.execute("arrayrect", &json!({"handles": [h], "rows": 3, "cols": 3, "rowSpacing": 30, "colSpacing": 30, "associative": associative}))
            .unwrap();
        s
    }

    fn mesh_size(s: &Session) -> (usize, usize) {
        let mesh = build_3d_mesh(s, Vec3::ZERO, s.camera().view_dir(), Visual3dMode::ShadedWithEdges, None);
        (mesh.tris.len(), mesh.lines.len())
    }

    #[test]
    fn solids_of_an_associative_array_are_meshed() {
        let (array_mesh, copies) = (mesh_size(&array(true)), mesh_size(&array(false)));
        assert!(copies.0 > 0 && copies.1 > 0);
        assert_eq!(array_mesh, copies, "(triangles, lines) bytes");
    }

    #[test]
    fn a_solid_inside_an_array_picks_the_array() {
        for preset in ["top", "swiso"] {
            let mut s = array(true);
            let array_handle = s.doc().unwrap().model.iter().next().unwrap().handle.hex();
            // A second level high above: its footprint on z = 0 is nowhere near it on screen.
            s.execute("arrayedit", &json!({"handle": array_handle, "levels": 2, "levelSpacing": 100})).unwrap();
            let handle = s.doc().unwrap().model.iter().next().map(|e| e.handle);
            let mut camera = cadcraft_geom::OrbitCamera::default();
            camera.set_preset(preset);
            let mut app = CadApp::new(s, crate::Services::default());
            app.session.settings.vscurrent = "shaded".into();
            let xf = Xf { rect: Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0)), center: camera.target.xy(), scale: 5.0, camera: Some(camera) };
            // The middle of the top face of the last prism, well away from any edge.
            let at = xf.to_screen3(Vec3::new(65.0, 65.0, 105.0));
            assert_eq!(screen_projected_pick_at(&app, &xf, at), handle, "{preset}");
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod heavy_mesh_tests {
    use super::*;
    use serde_json::json;

    /// The mesh of a large drawing is built off the UI thread: the frame that finds it out of date
    /// does not build it, and it arrives in a later one.
    #[test]
    fn a_large_mesh_is_not_built_inside_the_frame() {
        let mut app = CadApp::new(cadcraft_engine::Session::new(), crate::Services::default());
        let h = app.session.execute("solid.cylinder", &json!({"center": [0, 0, 0], "radius": 3, "height": 5})).unwrap()["handle"].clone();
        app.session
            .execute("arrayrect", &json!({"handles": [h], "rows": 35, "cols": 40, "rowSpacing": 10, "colSpacing": 10, "associative": false}))
            .unwrap();
        let camera = app.session.camera();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0));
        let xf = Xf { rect, center: camera.target.xy(), scale: 2.0, camera: Some(camera) };
        let ctx = egui::Context::default();
        let frame = |app: &mut CadApp| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| draw_spatial_gpu(&mut app.canvas, &app.session, ui.painter(), &xf));
            out.textures_delta.clear();
        };
        let built = |app: &CadApp| app.canvas.spatial3d_slot.lock().is_ok_and(|slot| slot.is_some());
        frame(&mut app);
        assert!(!built(&app), "built inside the frame");
        assert!(app.canvas.building(), "a screenshot would not wait for it");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !built(&app) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
            frame(&mut app);
        }
        assert!(built(&app), "the mesh never arrived");
        assert!(!app.canvas.building());
    }
}
