//! The CADCraft engine.
//!
//! Every user-visible action is a command with a stable id (AutoCAD's command names in lower
//! case: `line`, `circle`, `zoom`, `layer`…, plus dotted ids for UI operations). Commands run two
//! ways: programmatically with JSON parameters ([`Session::execute`], no dialogs, used by the
//! control channel, MCP, CLI and scripts) and interactively through prompts ([`Session::start`],
//! [`Session::input`], [`Session::cmdline`]) exactly like typing at AutoCAD's command line.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod assoc;
#[cfg(not(target_arch = "wasm32"))]
pub mod atomic_write;
pub mod audit;
pub mod autosave;
pub mod blockedit;
#[cfg(not(target_arch = "wasm32"))]
pub mod capped_read;
pub mod cmd;
pub mod doc_path;
mod finite;
pub mod grip_dims;
pub mod grips;
mod guard;
pub mod history;
pub mod lisp;
pub mod mtext_edit;
pub mod opdetails;
pub mod pointmod;
pub mod prompt;
mod recent;
pub mod sample;
pub mod select;
pub mod snap;
pub mod spatial;
pub mod sysvars;
pub mod undoctl;
pub mod units;

use std::sync::Arc;

use cadcraft_color::Color;
use cadcraft_doc::{Common, Drawing, Entity, EntityKind, Handle, Space};
use cadcraft_geom::{Bounds2, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Part of the error of a create-only export whose destination exists: the caller may try
/// another name.
pub const FILE_EXISTS: &str = "the file already exists";

pub use cadcraft_brep as brep;
pub use cadcraft_doc as doc;
pub use cadcraft_geom as geom;
pub use cadcraft_render as render;
pub use cmd::hatch::{HatchPicks, PatternChoice, PickMode, pattern_choices};
pub use cmd::{CommandInfo, CommandSpec, command_specs, find_command};
pub use prompt::{Accept, Drag, Input, Interactive, Picker, Prompt, Step};

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("unknown command `{0}`")]
    UnknownCommand(String),
    #[error("command `{0}` is not available right now: {1}")]
    Disabled(String, String),
    #[error("invalid parameters for `{cmd}`: {msg}")]
    BadParams { cmd: String, msg: String },
    #[error("no active document")]
    NoDocument,
    #[error("{0}")]
    NoIntersection(String),
    #[error("{0}")]
    Other(String),
    /// A command panicked; the guard kept the drawing as it was (a bug: please report it).
    #[error("internal error in `{0}` (the drawing was kept as it was): {1}")]
    Internal(String, String),
}

impl From<cadcraft_doc::DocError> for EngineError {
    fn from(e: cadcraft_doc::DocError) -> Self {
        EngineError::Other(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, EngineError>;

/// A 2D view of a space: world centre and visible height in drawing units.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub center: Vec2,
    pub height: f64,
}

impl Default for View {
    fn default() -> Self {
        View { center: Vec2::new(6.0, 4.5), height: 10.0 }
    }
}

fn usable_view(v: &View) -> bool {
    v.center.is_finite() && v.height.is_finite() && v.height > 1e-12
}

/// Tiled model viewports (VPORTS): the session side of the drawing's `*Active` configuration.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelTiles {
    /// The tile corners these views belong to (when the drawing's tiles change, by VPORTS or
    /// undo, its views take over).
    pub rects: Vec<(Vec2, Vec2)>,
    /// Each tile's view; the current tile shows the model space view itself.
    pub views: Vec<View>,
    /// Each tile's reference framing height for adaptive orbit sensitivity.
    pub ref_heights: Vec<f64>,
    /// The current tile.
    pub active: usize,
}

/// One tile of the model space drawing area, for the UI ([`Session::model_tiles`]): its corners
/// as fractions of the drawing area (0,0 lower left) and its view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelTile {
    pub min: Vec2,
    pub max: Vec2,
    pub view: View,
    pub active: bool,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub label: String,
    pub doc: Arc<Drawing>,
    pub selection: Vec<Handle>,
}

/// Record an operation in the document's history log, deriving its structured details from the
/// real before/after geometry and classifying grip edits by the action actually executed (a
/// circle dragged by its center grip records as a Move, not a Stretch). Returns how many redo
/// steps the new operation discards (0 for UI markers), so the caller can warn about the lost
/// redo branch after pushing the undo step.
fn record_operation(st: &mut DocState, before: &Drawing, cmd: &str, summary: &str, affected: Vec<Handle>, is_ui_only: bool, failed: bool) -> usize {
    let redo_dropped = if is_ui_only { 0 } else { st.redo.len() };
    let intent = opdetails::GripIntent::from_cmd(cmd);
    let (cmd, summary, details) = if cmd.starts_with("grip") {
        match opdetails::classify_modification(before, &st.doc, &affected, intent) {
            Some(class) => {
                let (c, s) = class.cmd_summary();
                (c.to_string(), s.to_string(), Some(class.details()))
            }
            None => (cmd.to_string(), summary.to_string(), opdetails::derive_details(before, &st.doc, &affected, intent)),
        }
    } else {
        (cmd.to_string(), summary.to_string(), opdetails::derive_details(before, &st.doc, &affected, intent))
    };
    st.history.push(cmd, summary, affected, is_ui_only, failed, details);
    redo_dropped
}

/// One open drawing.
#[derive(Clone, Debug)]
pub struct DocState {
    pub doc: Arc<Drawing>,
    pub undo: Vec<Snapshot>,
    pub redo: Vec<Snapshot>,
    /// UNDO marks, BEgin/End group and Control (see [`undoctl`]).
    pub undo_ctl: undoctl::UndoCtl,
    pub selection: Vec<Handle>,
    pub previous_selection: Vec<Handle>,
    pub path: Option<String>,
    pub title: String,
    pub saved: Arc<Drawing>,
    pub revision: u64,
    pub space: Space,
    /// Tiled model viewports (VPORTS).
    pub tiles: ModelTiles,
    /// MSPACE: the layout viewport whose model space is being edited (None = paper space).
    pub mspace: Option<Handle>,
    pub views: Vec<(Space, View)>,
    pub view_history: Vec<View>,
    pub uid: u64,
    /// The drawing is saved as binary DXF (it was opened from one, or last saved as one).
    pub binary_dxf: bool,
    /// The Block Editor (BEDIT), when it is open: `doc` is then the editor's drawing, and the
    /// drawing itself waits in it ([`DocState::drawing`]).
    pub block_edit: Option<blockedit::BlockEdit>,
    pub camera: cadcraft_geom::OrbitCamera,
    pub drawing_plane: cadcraft_geom::DrawingPlane,
    pub ucs: cadcraft_geom::UcsFrame,
    pub ucs_history: Vec<cadcraft_geom::UcsFrame>,
    /// Framing height of the working set for adaptive orbit sensitivity.
    pub ref_height: f64,
    /// Incremental operation history log.
    pub history: history::OperationHistory,
    /// The largest sequence number loaded from the file when the drawing opened (0 when the
    /// drawing carried no history). Entries at or below it come from the file and have no undo
    /// snapshot in this session; entries above it were performed in this session and do. Sequence
    /// numbers are never reused, so the comparison stays correct across redo-branch truncations.
    pub history_file_seq_max: u64,
}

static NEXT_UID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl DocState {
    pub fn new(doc: Drawing, title: &str, path: Option<String>) -> Self {
        let ucs = if let (Some(org), Some(xdir), Some(ydir)) = (doc.header.point("UCSORG"), doc.header.point("UCSXDIR"), doc.header.point("UCSYDIR"))
        {
            cadcraft_geom::UcsFrame::from_3_points(org, org + xdir, org + ydir).unwrap_or(cadcraft_geom::UcsFrame::WORLD)
        } else {
            cadcraft_geom::UcsFrame::WORLD
        };
        let doc = Arc::new(doc);
        // The operation history persisted with the file (CADCRAFT_HISTORY XRECORD) seeds the
        // session log; a drawing from another program carries none and starts empty.
        let history = history::OperationHistory::from_records(&doc.history_log);
        let history_file_seq_max = doc.history_log.iter().map(|r| r.seq).max().unwrap_or(0);
        DocState {
            saved: doc.clone(),
            doc,
            undo: Vec::new(),
            redo: Vec::new(),
            undo_ctl: undoctl::UndoCtl::default(),
            selection: Vec::new(),
            previous_selection: Vec::new(),
            path,
            title: title.into(),
            revision: 1,
            space: Space::Model,
            tiles: ModelTiles::default(),
            mspace: None,
            views: Vec::new(),
            view_history: Vec::new(),
            uid: NEXT_UID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            binary_dxf: false,
            block_edit: None,
            camera: cadcraft_geom::OrbitCamera::default(),
            drawing_plane: cadcraft_geom::DrawingPlane::XY,
            ucs,
            ucs_history: Vec::new(),
            ref_height: 10.0,
            history,
            history_file_seq_max,
        }
    }
    /// The drawing has changes not saved to its file, or the Block Editor has changes not yet
    /// saved into its block.
    pub fn is_dirty(&self) -> bool {
        !Arc::ptr_eq(self.drawing(), &self.saved) || self.block_unsaved()
    }
    /// After undo/redo replaced the drawing (`before` is the one shown until then): if the current
    /// layout no longer exists, follow it to its other name when it was renamed (same tab order,
    /// a name `before` did not have), else go to the Model tab.
    fn follow_layout(&mut self, before: &Drawing) {
        let Space::Paper(name) = &self.space else { return };
        if self.doc.layouts.iter().any(|l| l.name == *name) {
            return;
        }
        let renamed = before
            .layouts
            .iter()
            .find(|l| l.name == *name)
            .and_then(|old| self.doc.layouts.iter().find(|l| l.tab_order == old.tab_order && !before.layouts.iter().any(|b| b.name == l.name)));
        match renamed.map(|l| Space::Paper(l.name.clone())) {
            Some(to) => {
                let from = self.space.clone();
                for (sp, _) in self.views.iter_mut() {
                    if *sp == from {
                        *sp = to.clone();
                    }
                }
                self.space = to;
            }
            None => {
                self.space = Space::Model;
                self.mspace = None;
            }
        }
    }
    /// The space edits, picks and snaps act on: model space inside an active viewport.
    pub fn edit_space(&self) -> Space {
        if self.active_viewport().is_some() { Space::Model } else { self.space.clone() }
    }
    /// The active MSPACE viewport, if it still exists in the current layout.
    pub fn active_viewport(&self) -> Option<(Handle, cadcraft_doc::Viewport)> {
        let h = self.mspace?;
        let e = self.doc.space(&self.space)?.get(h)?;
        match &e.kind {
            cadcraft_doc::EntityKind::Viewport(v) if v.height > 1e-12 && v.view_height > 1e-12 => Some((h, v.clone())),
            _ => None,
        }
    }
    pub fn paper_view(&self) -> View {
        self.views.iter().find(|(s, _)| *s == self.space).map(|(_, v)| *v).unwrap_or_default()
    }
    /// The screen view. Inside an MSPACE viewport this is the model-space view that maps the
    /// screen consistently with the paper view, so picks, snaps and previews work in model units.
    pub fn view(&self) -> View {
        let pv = self.paper_view();
        match self.active_viewport() {
            Some((_, vp)) => {
                let k = vp.view_height / vp.height;
                View { center: vp.view_center + (pv.center - vp.center.xy()) * k, height: pv.height * k }
            }
            None => pv,
        }
    }
    /// Map a requested screen view to the paper view, or (in MSPACE) to the viewport's model view.
    /// A finite request can still map to a view too large to represent: then nothing changes and
    /// this returns false.
    fn store_view(&mut self, v: View) -> bool {
        if let Some((h, vp)) = self.active_viewport() {
            let pv = self.paper_view();
            let k = v.height / pv.height.max(1e-12);
            if vp.locked {
                // A locked viewport keeps its scale: pan/zoom the sheet instead.
                let k0 = vp.view_height / vp.height;
                let pc = vp.center.xy() + (v.center - vp.view_center) / k0;
                let paper = View { center: pc, height: v.height / k0 };
                if !usable_view(&paper) {
                    return false;
                }
                self.put_paper_view(paper);
            } else {
                let center = v.center - (pv.center - vp.center.xy()) * k;
                let height = vp.height * k;
                if !usable_view(&View { center, height }) {
                    return false;
                }
                let doc = Arc::make_mut(&mut self.doc);
                if let Some(store) = doc.space_mut(&self.space.clone()) {
                    store.modify(h, |e| {
                        if let cadcraft_doc::EntityKind::Viewport(x) = &mut e.kind {
                            x.view_center = center;
                            x.view_height = height;
                        }
                    });
                }
            }
            return true;
        }
        self.put_paper_view(v);
        true
    }
    fn put_paper_view(&mut self, v: View) {
        if self.space == Space::Model {
            if self.camera.is_plan() {
                self.camera.target = cadcraft_geom::Vec3::new(v.center.x, v.center.y, self.camera.target.z);
            }
            self.camera.height = v.height;
        }
        match self.views.iter_mut().find(|(s, _)| *s == self.space) {
            Some((_, slot)) => *slot = v,
            None => self.views.push((self.space.clone(), v)),
        }
    }
    /// Set the view, recording view history. Returns false, changing nothing, when the view (or,
    /// in MSPACE, the viewport view it maps to) isn't finite with a positive height.
    pub fn set_view(&mut self, v: View) -> bool {
        if !usable_view(&v) {
            return false;
        }
        let old = self.view();
        if !self.store_view(v) {
            return false;
        }
        if old != v {
            self.view_history.push(old);
            if self.view_history.len() > 50 {
                self.view_history.remove(0);
            }
        }
        true
    }
    /// The active MSPACE viewport when ZOOM works on its own view, as in AutoCAD: extents and
    /// windows fit the viewport, and zooms keep its centre. A locked viewport keeps its scale, so
    /// zooming it moves the sheet instead (see `store_view`).
    pub fn zoom_viewport(&self) -> Option<cadcraft_doc::Viewport> {
        self.active_viewport().map(|(_, v)| v).filter(|v| !v.locked && v.width > 1e-12)
    }
    /// The view ZOOM starts from: the model view of the active unlocked viewport, else [`Self::view`].
    pub fn zoom_frame(&self) -> View {
        match self.zoom_viewport() {
            Some(v) => View { center: v.view_center, height: v.view_height },
            None => self.view(),
        }
    }
    /// Width / height of the area ZOOM fits into: the active unlocked viewport, else `screen`.
    pub fn zoom_aspect(&self, screen: f64) -> f64 {
        self.zoom_viewport().map_or(screen, |v| v.width / v.height)
    }
    /// Update the reference framing height for adaptive 3D orbit sensitivity (both active doc and active tile).
    pub fn set_ref_height(&mut self, h: f64) {
        let h = h.max(1e-6);
        self.ref_height = h;
        if self.tiles.active < self.tiles.ref_heights.len() {
            self.tiles.ref_heights[self.tiles.active] = h;
        }
    }
    /// Set the view ZOOM works on (see [`Self::zoom_frame`]), recording view history.
    pub fn set_zoom_frame(&mut self, f: View) {
        let v = match self.zoom_viewport() {
            // The screen view that `store_view` maps to this model view of the viewport.
            Some(vp) => {
                let pv = self.paper_view();
                let k = f.height / vp.height;
                View { center: f.center + (pv.center - vp.center.xy()) * k, height: pv.height * k }
            }
            None => f,
        };
        self.set_view(v);
    }
    /// Set without recording view history (realtime pan/zoom frames).
    pub fn set_view_quiet(&mut self, v: View) {
        if !(v.center.is_finite() && v.height.is_finite() && v.height > 1e-12) {
            return;
        }
        self.store_view(v);
    }
}

/// Session-level drafting settings. [`Session::drafting_settings`] supplies the active drawing's
/// snap/grid spacing in the corresponding fields for UI and JSON consumers.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub osmode: u32,
    pub orthomode: bool,
    pub polarmode: bool,
    /// POLARANG (radians).
    pub polarang: f64,
    pub gridmode: bool,
    pub snapmode: bool,
    /// SNAPUNIT in a drafting settings snapshot; stored in the drawing header.
    pub snapunit: Vec2,
    /// OSNAPHATCH: object snaps find hatch objects (off by default, as in AutoCAD).
    pub osnaphatch: bool,
    /// GRIDUNIT in a drafting settings snapshot; zero components follow SNAPUNIT.
    pub gridunit: Vec2,
    /// Major grid line every N minor lines (GRIDMAJOR).
    pub gridmajor: u32,
    /// ZOOMFACTOR: how far one mouse wheel step zooms (3..=100).
    pub zoomfactor: u32,
    /// The user's 3D printer, for the size checks before printing (PRINTER).
    pub printer: Option<cmd::Printer>,
    /// MEASUREINIT: the units of a new drawing made without a template (NEW, QNEW and the first
    /// drawing at startup): `false` (0, the default) imperial, `true` (1) metric.
    pub measureinit: bool,
    /// -VIEW sEttings > Layer snapshot: named views save the layer settings with them.
    pub view_layer_snapshot: bool,
    pub dynmode: bool,
    /// DYNDIGRIP: which dimensions grip dimensional input shows while a grip is stretched (bits:
    /// 1 resulting length, 2 length change, 4 absolute angle, 8 angle change, 16 radius); read
    /// when DYNDIVIS = 2.
    pub dyndigrip: u32,
    /// DYNDIVIS: how many of them: 0 the first, 1 the first two (default), 2 all DYNDIGRIP asks for.
    pub dyndivis: u8,
    /// DYNPIFORMAT = 1: Dynamic Input shows second and next points as Cartesian `x,y` instead of
    /// polar `distance<angle` (the default).
    pub dynpi_cartesian: bool,
    /// DYNPICOORDS = 1: incomplete second and next Dynamic Input entries are absolute instead of
    /// relative to the last point (the default). Complete Cartesian pairs are absolute unless
    /// prefixed with `@`.
    pub dynpi_absolute: bool,
    /// DYNPROMPT: Dynamic Input shows the prompt beside the cursor, and Down Arrow opens the
    /// prompt's options there (on by default).
    pub dynprompt: bool,
    pub lwdisplay: bool,
    /// TRANSPARENCYDISPLAY: draw objects with their transparency on screen (on by default).
    pub transparency_display: bool,
    /// PLOTTRANSPARENCYOVERRIDE: 0 never plots transparency, 1 (default) uses the page setup's or
    /// the Plot dialog's "Plot transparency", 2 always plots it.
    pub plot_transparency_override: u8,
    /// Selection cycling on (the status-bar toggle, the sign of SELECTIONCYCLING).
    pub selection_cycling: bool,
    /// What selection cycling shows over overlapping objects (SELECTIONCYCLING's magnitude): 0
    /// nothing, 1 a badge, 2 (default) the badge and a list to pick from on a click.
    pub selection_cycling_display: u8,
    /// SELECTSIMILARMODE: what SELECTSIMILAR matches besides the object type (bits: 1 colour,
    /// 2 layer, 4 linetype, 8 linetype scale, 16 lineweight, 32 plot style, 64 object style,
    /// 128 name).
    pub selectsimilarmode: u32,
    pub otrack: bool,
    /// PICKBOX in pixels.
    pub pickbox: f64,
    /// APERTURE in pixels.
    pub aperture: f64,
    pub pickfirst: bool,
    /// ACADLSPASDOC: acad.lsp loads into every drawing, not once per session.
    pub acadlspasdoc: bool,
    /// CMDECHO: kept for routines that switch command echo around their commands; no command reads it yet.
    pub cmdecho: bool,
    /// FILEDIA: kept for routines that switch file dialogs off around a script; no command reads it yet.
    pub filedia: bool,
    pub pickadd: bool,
    /// PICKDRAG: false = two-click windows (0), true = clicks or dragging (2).
    /// Drag-only mode (1) is not supported yet.
    pub pickdrag: bool,
    /// PICKSTYLE: bit 1 picks whole selectable groups ([`cmd::groups`]), bit 2 associative hatches
    /// with their boundaries (stored, not used yet).
    pub pickstyle: u8,
    pub gripsize: f64,
    pub cursorsize: f64,
    /// MAXARRAY: the most objects one array command creates (items × selected objects).
    pub maxarray: u64,
    /// SNAPSTYL 1: isometric snap and grid, ortho and crosshair along the isometric plane's axes.
    pub isodraft: bool,
    /// SNAPISOPAIR: the current isometric plane (ISOPLANE, F5).
    pub isoplane: snap::iso::IsoPlane,
    pub annoallvisible: bool,
    pub annoautoscale: bool,
    /// QPMODE: show the Quick Properties palette when objects are selected.
    pub qpmode: bool,
    /// HIGHLIGHT: selected objects are highlighted (their grips show either way). Not saved:
    /// every session starts with it on, as in AutoCAD, so it can't stay off unnoticed.
    pub highlight: bool,
    /// SELECTIONEFFECT: how selected objects are highlighted: 0 dashed, 1 redrawn in the
    /// selection colour.
    pub selectioneffect: u8,
    /// SELECTIONPREVIEW bits: the object under the cursor is highlighted (1) when no command is
    /// active, (2) when a command asks for objects.
    pub selectionpreview: u8,
    /// PREVIEWEFFECT: how that object is highlighted: 0 dashed, 1 thicker, 2 dashed and thicker.
    pub previeweffect: u8,
    /// PREVIEWFILTER bits: objects the cursor never highlights: 1 on locked layers, 2 xrefs,
    /// 4 tables, 8 multiline text, 16 hatches, 32 in groups.
    pub previewfilter: u8,
    /// GRIPS: selected objects show their grips (0 off; AutoCAD's 2, more grips on polylines,
    /// shows them as 1 does).
    pub grips: u8,
    /// GRIPOBJLIMIT: no grips while more objects than this are selected (0: no limit).
    pub gripobjlimit: u32,
    /// SELECTIONAREA: the selection window and crossing areas are filled.
    pub selectionarea: bool,
    /// WINDOWAREACOLOR, CROSSINGAREACOLOR: their colours (ACI 1-255).
    pub windowareacolor: u8,
    pub crossingareacolor: u8,
    /// SELECTIONAREAOPACITY: their opacity, 0-100.
    pub selectionareaopacity: u8,
    /// POLARMODE bits ([`snap::tracking::polarmode`]); polar tracking itself is on while
    /// `polarmode` is (AUTOSNAP bit 8, F10).
    pub polar_flags: u32,
    /// POLARADDANG: additional polar tracking angles (radians), used with POLARMODE bit 4.
    pub polaraddang: Vec<f64>,
    /// SNAPTYPE 1: snap mode (F9) snaps along tracking paths at POLARDIST steps (PolarSnap)
    /// instead of to the grid.
    pub polarsnap: bool,
    /// POLARDIST: the PolarSnap step; 0 uses the snap X spacing.
    pub polardist: f64,
    /// AUDITCTL: 1 creates an audit report (.adt) file when AUDIT is run (default: 0).
    pub auditctl: bool,
    pub drawing_plane: cadcraft_geom::DrawingPlane,
    /// Whether `drawing_plane` overrides the view-derived automatic principal plane.
    pub drawing_plane_manual: bool,
    /// Elevation offset of the active drawing plane when manually set.
    pub drawing_plane_offset: f64,
    /// Whether `drawing_plane_offset` overrides the automatically derived plane offset.
    pub drawing_plane_offset_manual: bool,
    /// Explicit Z-Axis vertical constraint (locks next point to vertical axis through base point).
    pub zlock: bool,
    /// Softly track global X/Y/Z directions while drawing LINE in oblique views.
    pub axistrack: bool,
    /// VSCURRENT: current visual style name ("2dWireframe", "Conceptual", etc.).
    pub vscurrent: String,
    /// Acompañar vista al definir SCP (view continuously follows candidate UCS orientation).
    pub ucs_follow_view: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            osmode: 4133,
            orthomode: false,
            drawing_plane_offset: 0.0,
            drawing_plane_offset_manual: false,
            drawing_plane_manual: false,
            zlock: false,
            axistrack: true,
            polarmode: true,
            polarang: std::f64::consts::FRAC_PI_2,
            gridmode: true,
            snapmode: false,
            snapunit: Vec2::new(0.5, 0.5),
            osnaphatch: false,
            gridunit: Vec2::new(0.5, 0.5),
            gridmajor: 5,
            zoomfactor: 60,
            printer: None,
            measureinit: true,
            view_layer_snapshot: true,
            dynmode: true,
            dyndigrip: 31,
            dyndivis: 1,
            dynpi_cartesian: false,
            dynpi_absolute: false,
            dynprompt: true,
            lwdisplay: false,
            transparency_display: true,
            plot_transparency_override: 1,
            selection_cycling: false,
            selection_cycling_display: 2,
            selectsimilarmode: 130,
            otrack: true,
            pickbox: 3.0,
            aperture: 10.0,
            pickfirst: true,
            acadlspasdoc: false,
            cmdecho: true,
            filedia: true,
            pickadd: true,
            pickdrag: true,
            pickstyle: 1,
            gripsize: 5.0,
            cursorsize: 5.0,
            maxarray: 100_000,
            isodraft: false,
            isoplane: snap::iso::IsoPlane::Left,
            annoallvisible: true,
            annoautoscale: false,
            qpmode: false,
            highlight: true,
            selectioneffect: 1,
            selectionpreview: 3,
            previeweffect: 2,
            previewfilter: 3,
            grips: 1,
            gripobjlimit: 100,
            selectionarea: true,
            windowareacolor: 150,
            crossingareacolor: 100,
            selectionareaopacity: 25,
            polar_flags: 0,
            polaraddang: Vec::new(),
            polarsnap: false,
            polardist: 0.0,
            auditctl: false,
            drawing_plane: cadcraft_geom::DrawingPlane::XY,
            vscurrent: "2dWireframe".into(),
            ucs_follow_view: false,
        }
    }
}

/// An interactive command in progress.
pub struct Running {
    pub id: String,
    pub machine: Box<dyn Interactive>,
    pub before: Arc<Drawing>,
    pub selection_before: Vec<Handle>,
}

/// The command name shown at the command line while a command runs. Grip editing runs as its
/// mode's `grip.*` id (so the history records the operation executed), but the prompt keeps
/// showing GRIP — the mode itself is echoed separately.
fn display_running_id(r: &Running) -> &str {
    if r.id.starts_with("grip.") { "grip" } else { &r.id }
}

/// A pending window/crossing selection started by a click on empty space.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct PendingWindow {
    pub corner: Vec2,
    pub during_command: bool,
    pub force_crossing: bool,
}

/// Options and values the interactive commands remember for the rest of the session, offered as
/// the `<default>` the next time they ask (as AutoCAD does). Values AutoCAD keeps in a drawing
/// system variable (HPNAME, OFFSETDIST, FILLETRAD, CHAMFERA, POLYSIDES…) live in the drawing
/// header instead. JSON calls never read these: their explicit parameters and documented defaults
/// stay authoritative.
#[derive(Clone, Debug, PartialEq)]
pub struct LastUsed {
    /// HATCH/GRADIENT starts at "Select objects" instead of "Pick internal point".
    pub hatch_select: bool,
    /// POLYGON: circumscribed about the circle (the `C` option) instead of inscribed.
    pub polygon_circumscribed: bool,
    /// ROTATE angle (radians).
    pub rotate_angle: f64,
    /// SCALE factor.
    pub scale_factor: f64,
    /// TXT2MTXT's Settings.
    pub txt2mtxt: cmd::Txt2MtxtOptions,
    /// MATCHPROP Settings: the properties it copies.
    pub matchprop: cmd::MatchProps,
    /// MLEADER placement order and Options.
    pub mleader: MLeaderOptions,
    /// MLEADER's block content name (Options > Content type > Block).
    pub mleader_block: String,
    /// BREAKLINE's Block, Size and Extension.
    pub breakline: cmd::BreaklineOptions,
}

impl Default for LastUsed {
    fn default() -> Self {
        LastUsed {
            hatch_select: false,
            polygon_circumscribed: false,
            rotate_angle: 0.0,
            scale_factor: 1.0,
            txt2mtxt: cmd::Txt2MtxtOptions::default(),
            matchprop: cmd::MatchProps::default(),
            mleader: MLeaderOptions::default(),
            mleader_block: String::new(),
            breakline: cmd::BreaklineOptions::default(),
        }
    }
}

/// Which part of a multileader MLEADER places first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LeaderOrder {
    #[default]
    Arrowhead,
    Landing,
    Content,
}

/// The MLEADER placement order and the values set at its Options prompt.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MLeaderOptions {
    pub order: LeaderOrder,
    /// Maximum points of the leader line (2..=64).
    pub max_points: usize,
    /// First and second angle constraints (radians; 0 = free).
    pub angles: [f64; 2],
    /// Draw the landing line (dogleg).
    pub landing: bool,
    /// Ask for multiline text content (Content type None turns it off).
    pub content: bool,
    /// Leader lines: straight, spline, or none (content only).
    pub leader_type: LeaderType,
    /// The content is a block (`LastUsed::mleader_block`) instead of multiline text.
    pub block: bool,
    /// The block's extents centre (not its insertion point) sits at the end of the landing.
    pub block_center: bool,
}

/// MLEADER's leader line type (Options > Leader type).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LeaderType {
    #[default]
    Straight,
    Spline,
    None,
}

impl Default for MLeaderOptions {
    fn default() -> Self {
        MLeaderOptions {
            order: LeaderOrder::Arrowhead,
            max_points: 2,
            angles: [0.0; 2],
            landing: true,
            content: true,
            leader_type: LeaderType::Straight,
            block: false,
            block_center: true,
        }
    }
}

/// The editor session: open drawings, settings, the running command and the command log.
pub struct Session {
    defer_desktop_solid: Option<bool>,
    desktop_solid: Option<cmd::solids::SolidWork>,
    solid_metrics: Vec<(cadcraft_doc::Recipe, cmd::solids::SolidMetrics)>,
    pub docs: Vec<DocState>,
    pub active: usize,
    pub settings: Settings,
    pub running: Option<Running>,
    /// A script is running ([`Session::script`]); a SCRIPT command inside it is refused.
    pub in_script: bool,
    /// Incremental runner for the active script.
    pub script_runner: Option<ScriptExecution>,
    /// The command suspended while a transparent command (`'ZOOM`, `'PAN`…) prompts inside it;
    /// it resumes when that command ends. One level, as in AutoCAD.
    pub suspended: Option<Running>,
    pub log: Vec<String>,
    pub last_command: Option<String>,
    /// LASTPOINT.
    pub last_point: Vec2,
    pub last_point3: Vec3,
    /// The last segment given at a point prompt (its base point and the point): polar angles
    /// relative to the last segment (POLARMODE bit 1) are measured from it.
    pub last_segment: Option<(Vec2, Vec2)>,
    /// The last typed `@distance<angle` input, as `(distance, angle in radians)`.
    /// Set by [`Session::typed`] and consumed by commands that resolve a deferred
    /// tangent first point (e.g. [`cmd::draw::LineM`]) when the next point is typed
    /// rather than clicked. Cleared at [`Session::start`].
    pub last_polar: Option<(f64, f64)>,
    /// Point modifiers pending at the current point prompt (`FROM`, `M2P`, `.x`, `<a`…).
    pub point_mods: Vec<pointmod::Frame>,
    /// Cursor position in world coordinates (from the UI; used for direct distance entry).
    pub cursor: Vec2,
    /// Entity and point resolved from the current screen hover for TRIM preview.
    pub cursor_entity_point: Option<(Handle, Vec2, Option<Vec3>)>,
    pub cursor3: Vec3,
    /// Explicit validity flag for cursor3: true only when actively resolved by the view/camera
    /// for the current command and segment base point.
    pub cursor3_valid: bool,
    /// Base point associated with the current cursor3 resolution.
    pub cursor3_base: Option<Vec3>,
    pub cursor3_snapped: bool,
    /// Flag indicating whether the point currently being dispatched came from an object snap.
    pub input_is_snapped: bool,
    /// An already-resolved spatial endpoint offered by a one-shot END override.
    pub(crate) input_is_spatial_end_override: bool,
    /// Flag indicating whether the point currently being dispatched came from explicit typed coordinates.
    pub input_is_explicit: bool,
    /// Explicit coordinate input included a Z component (including an explicit world/relative Z).
    pub input_has_explicit_z: bool,
    /// Whether the session is actively attached to an interactive UI canvas.
    pub is_interactive_ui: bool,
    /// The deferred tangent/perpendicular snap under the cursor, if any (from the UI; lets the
    /// rubber band show the line it resolves to).
    pub cursor_deferred: Option<snap::Deferred>,
    /// Whether Ctrl is held right now (from the UI, overwritten every frame). Commands that
    /// change behavior on Ctrl — currently only ARC's "hold Ctrl to switch direction" — read
    /// this instead of receiving modifiers through `Input`, which stays free of UI state.
    pub ctrl_down: bool,
    /// Whether Shift is held right now (from the UI, overwritten every frame).
    pub shift_down: bool,
    /// Origin of the point currently being fed by `input_snapped`; never reused by typed points.
    picked_viewport: Option<snap::ViewportPoint>,
    /// The last drawing comparison (COMPARE), drawn over the drawing it was made for.
    pub compare: Option<cmd::file::compare::Comparison>,
    /// Object snap tracking: acquired points and the path under the cursor (from the UI's
    /// [`Session::snap_cursor`] calls; direct distance entry follows the path).
    pub tracking: snap::tracking::Tracker,
    /// Viewport size in pixels (from the UI; used for zoom and pick apertures).
    pub viewport_px: (f64, f64),
    pub clipboard: Vec<Entity>,
    pub clipboard_base: Vec3,
    pub pending_window: Option<PendingWindow>,
    /// A selection mode typed at "Select objects" (W, C, F, WP, CP) collecting its points.
    pub select_mode: Option<select::SelectMode>,
    /// SIngle typed at "Select objects": the next selection ends the prompt.
    pub select_single: bool,
    pub untitled_counter: u32,
    /// The last dimension created (DIMCONTINUE / DIMBASELINE).
    pub last_dim: Option<Handle>,
    /// Options remembered between invocations of interactive commands.
    pub last_used: LastUsed,
    /// Where `clipboard` came from and the layers, styles and blocks its objects need.
    pub clipboard_source: Option<cmd::clipboard::ClipSource>,
    /// The window last picked with PLOTWINDOW (the Plot dialog's "Window <").
    pub plot_window: Option<cadcraft_geom::Bounds2>,
    /// AutoLISP: each drawing's symbols and the routine running ([`lisp`]).
    lisp: lisp::LispState,
    /// How the last LISP run ended (its value or error message).
    lisp_last: Option<std::result::Result<lisp::value::Value, String>>,
    /// What the last HATCHPICK kept (the Hatch and Gradient dialog's picks).
    pub hatch_picks: Option<cmd::hatch::HatchPicks>,
    /// Hatch preview parameters set during point/boundary picking or dialog preview.
    pub hatch_preview_params: Option<serde_json::Value>,
    /// Multiplier for 3D orbit angular sensitivity, frozen at the start of each orbit gesture.
    pub orbit_sensitivity: f64,
    /// Monotonic start time of this session, for elapsed time measurements (e.g. MILLISECS).
    pub started_at: std::time::Instant,
}

impl Default for Session {
    fn default() -> Self {
        Session::new()
    }
}

impl Session {
    pub fn new() -> Self {
        let mut s = Session::empty();
        let metric = s.settings.measureinit;
        s.new_drawing(metric);
        s
    }
    /// Invalidate spatial 3D cursor tracking and transient dispatch flags.
    pub fn invalidate_cursor3(&mut self) {
        self.cursor3_valid = false;
        self.cursor3_base = None;
        self.cursor3_snapped = false;
        self.input_is_snapped = false;
        self.input_is_explicit = false;
        self.input_has_explicit_z = false;
    }
    /// A session with no open drawing (the Start tab).
    pub fn empty() -> Self {
        Session {
            defer_desktop_solid: None,
            desktop_solid: None,
            solid_metrics: Vec::new(),
            docs: Vec::new(),
            active: 0,
            settings: Settings::default(),
            running: None,
            in_script: false,
            script_runner: None,
            suspended: None,
            log: Vec::new(),
            last_command: None,
            last_point: Vec2::ZERO,
            last_point3: Vec3::ZERO,
            last_segment: None,
            last_polar: None,
            point_mods: Vec::new(),
            cursor: Vec2::ZERO,
            cursor_entity_point: None,
            cursor3: Vec3::ZERO,
            cursor3_valid: false,
            cursor3_base: None,
            cursor3_snapped: false,
            input_is_snapped: false,
            input_is_spatial_end_override: false,
            input_is_explicit: false,
            input_has_explicit_z: false,
            is_interactive_ui: false,
            cursor_deferred: None,
            ctrl_down: false,
            shift_down: false,
            picked_viewport: None,
            compare: None,
            tracking: snap::tracking::Tracker::default(),
            viewport_px: (1200.0, 800.0),
            clipboard: Vec::new(),
            clipboard_base: Vec3::ZERO,
            pending_window: None,
            select_mode: None,
            select_single: false,
            untitled_counter: 0,
            last_dim: None,
            last_used: LastUsed::default(),
            clipboard_source: None,
            plot_window: None,
            lisp: lisp::LispState::default(),
            lisp_last: None,
            hatch_picks: None,
            hatch_preview_params: None,
            orbit_sensitivity: 1.0,
            started_at: std::time::Instant::now(),
        }
    }
    /// Synchronize session-level drafting settings (`gridmode`) from the currently active drawing's header.
    pub fn sync_active_doc_settings(&mut self) {
        self.settings.gridmode = self.doc().ok().and_then(|d| d.header.grid_mode()).unwrap_or(true);
    }
    pub fn new_drawing(&mut self, metric: bool) -> usize {
        self.untitled_counter += 1;
        let d = if metric { Drawing::new_metric() } else { Drawing::new_imperial() };
        let mut st = DocState::new(d, &format!("Drawing{}", self.untitled_counter), None);
        st.set_view_quiet(if metric { View { center: Vec2::new(210.0, 148.5), height: 297.0 } } else { View::default() });
        st.set_ref_height(st.view().height);
        self.end_running();
        self.docs.push(st);
        self.active = self.docs.len() - 1;
        self.sync_active_doc_settings();
        self.active
    }
    pub fn open_drawing(&mut self, d: Drawing, title: &str, path: Option<String>) -> usize {
        let mut st = DocState::new(d, title, path);
        let ext = st.doc.extents(&Space::Model);
        if !ext.is_empty() {
            st.set_view_quiet(View {
                center: ext.center(),
                height: (ext.height().max(ext.width() * self.viewport_px.1 / self.viewport_px.0.max(1.0)) * 1.1).max(1e-6),
            });
        }
        st.set_ref_height(st.view().height);
        self.end_running();
        self.docs.push(st);
        self.active = self.docs.len() - 1;
        self.sync_active_doc_settings();
        self.active
    }
    /// A command still waiting for input belongs to the drawing it started in: end it there
    /// before another drawing becomes current, so its undo step lands in that drawing.
    fn end_running(&mut self) {
        if self.running.is_some() {
            self.cancel();
        }
    }

    /// Add a file read off-thread with [`cmd::file::read_file`] as the active drawing (OPEN's fast
    /// half). A panic while adding it is reported as an error, never propagated.
    pub fn finish_open(&mut self, f: cmd::file::ReadFile) -> Result<Value> {
        let n = self.docs.len();
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cmd::file::finish_open(self, f))) {
            Ok(r) => r,
            Err(_) => {
                self.invalidate_cursor3();
                self.docs.truncate(n);
                self.active = self.active.min(self.docs.len().saturating_sub(1));
                self.sync_active_doc_settings();
                Err(EngineError::Internal("open".into(), "panic".into()))
            }
        }
    }

    pub fn state(&self) -> Result<&DocState> {
        self.docs.get(self.active).ok_or(EngineError::NoDocument)
    }
    pub fn state_mut(&mut self) -> Result<&mut DocState> {
        self.docs.get_mut(self.active).ok_or(EngineError::NoDocument)
    }
    pub fn camera(&self) -> cadcraft_geom::OrbitCamera {
        self.state()
            .map(|st| {
                let v = st.view();
                if matches!(st.space, Space::Paper(_)) && st.mspace.is_none() {
                    cadcraft_geom::OrbitCamera::plan(cadcraft_geom::Vec3::new(v.center.x, v.center.y, 0.0), v.height)
                } else if st.camera.is_plan() {
                    let mut c = st.camera;
                    c.target = cadcraft_geom::Vec3::new(v.center.x, v.center.y, c.target.z);
                    c.height = v.height;
                    c
                } else {
                    let mut c = st.camera;
                    c.height = v.height;
                    c
                }
            })
            .unwrap_or_default()
    }
    pub fn set_camera(&mut self, camera: cadcraft_geom::OrbitCamera) {
        self.invalidate_cursor3();
        if let Ok(st) = self.state_mut() {
            if !matches!(st.space, Space::Paper(_)) || st.mspace.is_some() {
                st.camera = camera;
            }
            let center = cadcraft_geom::Vec2::new(camera.target.x, camera.target.y);
            st.set_view_quiet(View { center, height: camera.height });
        }
    }
    /// Calculate the current 3D orbit sensitivity factor M based on zoom relative to reference framing.
    /// rho = current_height / ref_height
    /// M = clamp(sqrt(rho), 0.15, 1.0)
    pub fn orbit_sensitivity_factor(&self) -> f64 {
        let h_cur = self.camera().height;
        let h_ref = self.state().map(|st| st.ref_height).unwrap_or(h_cur).max(1e-6);
        let rho = (h_cur / h_ref).max(1e-12);
        rho.sqrt().clamp(0.15, 1.0)
    }
    pub fn ucs(&self) -> cadcraft_geom::UcsFrame {
        self.state().map(|st| st.ucs).unwrap_or(cadcraft_geom::UcsFrame::WORLD)
    }
    pub fn set_ucs(&mut self, ucs: cadcraft_geom::UcsFrame) -> Result<()> {
        self.invalidate_cursor3();
        if let Ok(st) = self.state_mut()
            && st.ucs != ucs
        {
            st.ucs_history.push(st.ucs);
            if st.ucs_history.len() > 10 {
                st.ucs_history.remove(0);
            }
            st.ucs = ucs;
        }
        if let Ok(doc) = self.doc_mut() {
            doc.header.set("UCSORG", cadcraft_doc::HVal::Point(ucs.origin));
            doc.header.set("UCSXDIR", cadcraft_doc::HVal::Point(ucs.x_axis));
            doc.header.set("UCSYDIR", cadcraft_doc::HVal::Point(ucs.y_axis));
        }
        Ok(())
    }
    pub fn restore_previous_ucs(&mut self) -> Result<bool> {
        self.invalidate_cursor3();
        let prev = if let Ok(st) = self.state_mut() { st.ucs_history.pop() } else { None };
        if let Some(ucs) = prev {
            if let Ok(st) = self.state_mut() {
                st.ucs = ucs;
            }
            if let Ok(doc) = self.doc_mut() {
                doc.header.set("UCSORG", cadcraft_doc::HVal::Point(ucs.origin));
                doc.header.set("UCSXDIR", cadcraft_doc::HVal::Point(ucs.x_axis));
                doc.header.set("UCSYDIR", cadcraft_doc::HVal::Point(ucs.y_axis));
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }
    pub fn preview_ucs(&self) -> Option<cadcraft_geom::UcsFrame> {
        self.running.as_ref()?.machine.preview_ucs(self)
    }
    pub fn preview_camera(&self) -> Option<cadcraft_geom::OrbitCamera> {
        self.running.as_ref()?.machine.preview_camera(self)
    }
    pub fn save_named_ucs(&mut self, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(EngineError::Other("El nombre del SCP no puede estar vacío.".into()));
        }
        let cur = self.ucs();
        let doc = self.doc_mut()?;
        doc.ucss.retain(|u| !u.name.eq_ignore_ascii_case(name));
        doc.ucss.push(cadcraft_doc::Ucs { name: name.to_string(), origin: cur.origin, x_axis: cur.x_axis, y_axis: cur.y_axis });
        Ok(())
    }
    pub fn restore_named_ucs(&mut self, name: &str) -> Result<bool> {
        let name = name.trim();
        let found = self.doc()?.ucss.iter().find(|u| u.name.eq_ignore_ascii_case(name)).cloned();
        if let Some(u) = found {
            let z_axis = u.x_axis.cross(u.y_axis).normalized();
            let y_axis = z_axis.cross(u.x_axis).normalized();
            self.set_ucs(cadcraft_geom::UcsFrame::new(u.origin, u.x_axis, y_axis, z_axis))?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    pub fn delete_named_ucs(&mut self, name: &str) -> Result<bool> {
        let name = name.trim();
        let doc = self.doc_mut()?;
        let before = doc.ucss.len();
        doc.ucss.retain(|u| !u.name.eq_ignore_ascii_case(name));
        Ok(doc.ucss.len() < before)
    }
    pub fn rename_named_ucs(&mut self, old_name: &str, new_name: &str) -> Result<bool> {
        let old_name = old_name.trim();
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return Err(EngineError::Other("El nuevo nombre del SCP no puede estar vacío.".into()));
        }
        let doc = self.doc_mut()?;
        if doc.ucss.iter().any(|u| u.name.eq_ignore_ascii_case(new_name)) {
            return Err(EngineError::Other(format!("Ya existe un SCP llamado `{new_name}`.")));
        }
        if let Some(u) = doc.ucss.iter_mut().find(|u| u.name.eq_ignore_ascii_case(old_name)) {
            u.name = new_name.to_string();
            Ok(true)
        } else {
            Ok(false)
        }
    }
    pub fn named_ucss(&self) -> Result<Vec<cadcraft_doc::Ucs>> {
        Ok(self.doc()?.ucss.clone())
    }
    pub fn drawing_plane(&self) -> cadcraft_geom::DrawingPlane {
        if self.settings.drawing_plane_manual {
            self.state().map(|st| st.drawing_plane).unwrap_or(self.settings.drawing_plane)
        } else {
            self.camera().principal_drawing_plane().unwrap_or(cadcraft_geom::DrawingPlane::XY)
        }
    }
    pub fn set_drawing_plane(&mut self, plane: cadcraft_geom::DrawingPlane) {
        self.invalidate_cursor3();
        if let Ok(st) = self.state_mut() {
            st.drawing_plane = plane;
        }
        self.settings.drawing_plane = plane;
        self.settings.drawing_plane_manual = true;
    }
    pub fn drawing_plane_is_manual(&self) -> bool {
        self.settings.drawing_plane_manual
    }
    pub fn set_drawing_plane_automatic(&mut self) {
        self.invalidate_cursor3();
        self.settings.drawing_plane_manual = false;
    }
    pub fn drawing_plane_offset(&self) -> f64 {
        self.settings.drawing_plane_offset
    }
    pub fn set_drawing_plane_offset(&mut self, offset: f64) {
        self.invalidate_cursor3();
        if offset.is_finite() {
            if !self.settings.drawing_plane_manual {
                let plane = self.drawing_plane();
                self.set_drawing_plane(plane);
            }
            self.settings.drawing_plane_offset = offset;
            self.settings.drawing_plane_offset_manual = true;
        }
    }
    /// The active offset for a new free point: manual elevation or the global origin.
    pub fn effective_drawing_plane_offset(&self) -> f64 {
        if self.settings.drawing_plane_offset_manual { self.settings.drawing_plane_offset } else { 0.0 }
    }
    /// The automatic free-point depth is the reference point's coordinate along the plane
    /// normal, or zero when no reference exists. Manual elevation overrides both.
    pub fn drawing_plane_offset_for(&self, reference: Option<cadcraft_geom::Vec3>) -> f64 {
        if self.settings.drawing_plane_offset_manual {
            self.settings.drawing_plane_offset
        } else {
            reference.map_or(0.0, |point| self.drawing_plane().normal_offset(point))
        }
    }
    pub fn drawing_plane_offset_is_manual(&self) -> bool {
        self.settings.drawing_plane_offset_manual
    }
    pub fn set_drawing_plane_offset_automatic(&mut self) {
        self.invalidate_cursor3();
        self.settings.drawing_plane_offset_manual = false;
    }
    pub fn zlock(&self) -> bool {
        self.settings.zlock
    }
    pub fn set_zlock(&mut self, on: bool) {
        self.invalidate_cursor3();
        self.settings.zlock = on;
    }
    pub fn doc(&self) -> Result<&Drawing> {
        Ok(&self.state()?.doc)
    }
    /// Copy-on-write access to the drawing.
    pub fn doc_mut(&mut self) -> Result<&mut Drawing> {
        Ok(Arc::make_mut(&mut self.state_mut()?.doc))
    }
    /// Settings for the active drawing, without caching drawing variables in the profile.
    pub fn drafting_settings(&self) -> Settings {
        let mut settings = self.settings.clone();
        if let Ok(d) = self.doc() {
            settings.annoallvisible = d.anno_all_visible();
            settings.snapunit = d.header.snap_unit();
            settings.gridunit = d.header.grid_unit();
            if let Some(gm) = d.header.grid_mode() {
                settings.gridmode = gm;
            }
        }
        settings
    }
    /// The space commands act on (model space while working inside a layout viewport).
    pub fn space(&self) -> Space {
        self.state().map(|s| s.edit_space()).unwrap_or_default()
    }
    /// The tab being displayed: Model or a layout, regardless of MSPACE.
    pub fn layout_space(&self) -> Space {
        self.state().map(|s| s.space.clone()).unwrap_or_default()
    }
    pub fn selection(&self) -> Vec<Handle> {
        self.state().map(|s| s.selection.clone()).unwrap_or_default()
    }
    pub fn set_selection(&mut self, sel: Vec<Handle>) {
        if let Ok(st) = self.state_mut() {
            let mut seen = std::collections::HashSet::new();
            st.selection = sel.into_iter().filter(|h| seen.insert(*h)).collect();
        }
    }

    /// Apply handles selected by a viewport-space window, preserving group expansion and the
    /// same PICKADD/Shift behavior as a drawing-space selection window.
    pub fn select_window_handles(&mut self, handles: Vec<Handle>, shift: bool) -> Result<()> {
        let handles = cmd::groups::expand(self, handles);
        if self.running.is_some() {
            return self.input(Input::Pick(handles));
        }
        let pickadd = self.settings.pickadd;
        let mut selection = if pickadd || shift { self.selection() } else { Vec::new() };
        if shift && pickadd {
            selection.retain(|handle| !handles.contains(handle));
        } else {
            selection.extend(handles);
        }
        self.set_selection(selection);
        Ok(())
    }

    /// Message on the command line history.
    pub fn echo(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        log::debug!("{m}");
        self.log.push(m);
        if self.log.len() > 5000 {
            self.log.drain(..1000);
        }
    }

    /// Common properties for new objects (CLAYER, CECOLOR, CELTYPE, CELWEIGHT, CELTSCALE).
    pub fn current_common(&self) -> Common {
        let Ok(d) = self.doc() else { return Common::default() };
        let h = &d.header;
        Common {
            layer: h.str("CLAYER", "0"),
            color: cadcraft_color::Color::from_aci(h.i64("CECOLOR", 256) as i16),
            linetype: h.str("CELTYPE", "ByLayer"),
            lineweight: cadcraft_doc::Lineweight::from_dxf(h.i64("CELWEIGHT", -1) as i16),
            ltscale: h.f64("CELTSCALE", 1.0),
            plot_style: h.str("CPLOTSTYLE", "ByLayer"),
            ..Common::default()
        }
    }

    /// Add an entity to the current space with current properties.
    pub fn add_entity(&mut self, kind: EntityKind) -> Result<Handle> {
        self.add_entity_with_extrusion(kind, cadcraft_geom::Vec3::Z)
    }

    /// Add an entity to the current space with current properties and a specified extrusion normal.
    pub fn add_entity_with_extrusion(&mut self, kind: EntityKind, extrusion: cadcraft_geom::Vec3) -> Result<Handle> {
        let mut common = self.current_common();
        let space = self.space();
        let true_color = self.doc()?.header.get("CECOLOR_RGB").and_then(|v| v.as_i64());
        if let Some(rgb) = true_color {
            common.color = cadcraft_color::Color::True(cadcraft_color::Rgb::from_u32(rgb as u32));
        }
        common.extrusion = extrusion;
        // Text, dimensions, multileaders, hatches and block references of annotative styles are
        // annotative, supporting the current annotation scale.
        let d = self.doc()?;
        if d.annotative_by_style(&kind) {
            common.anno_scales = vec![d.current_anno_scale()];
        }
        let h = self.doc_mut()?.add(&space, common, kind)?;
        Ok(h)
    }

    /// Add an entity with custom preconfigured entity envelope.
    pub fn add_entity_direct(&mut self, ent: cadcraft_doc::Entity) -> Result<Handle> {
        let space = self.space();
        let h = self.doc_mut()?.add(&space, ent.common, ent.kind)?;
        Ok(h)
    }

    /// Check whether `layer_name` is valid for an annotation entity (dimension or hatch).
    /// If the layer already exists, checks that it is not locked, off, or frozen.
    pub fn check_annotation_layer(&self, layer_name: &str) -> Result<()> {
        let d = self.doc()?;
        if let Some(layer) = d.layer(layer_name)
            && (layer.locked || !layer.on || layer.frozen)
        {
            return Err(EngineError::Other(format!("layer '{layer_name}' is locked, off or frozen")));
        }
        Ok(())
    }

    /// Common properties for previewing an entity on an annotation layer (DIMCLAYER / HATCHCLAYER).
    ///
    /// Validates that the layer is not locked, off, or frozen.
    /// Resolves ByLayer properties against the target layer if it exists, or against the default
    /// creation properties (`default_color`, Continuous, Default lineweight) if the layer does not exist yet.
    /// Does not modify the document, CLAYER, or CECOLOR.
    pub fn annotation_preview_common(&self, layer_name: &str, default_color: Color) -> Result<Common> {
        self.check_annotation_layer(layer_name)?;
        let d = self.doc()?;
        let mut common = self.current_common();
        common.layer = layer_name.to_string();
        common.extrusion = cadcraft_geom::Vec3::Z;

        let (layer_color, ltype, lweight, trans) = if let Some(layer) = d.layer(layer_name) {
            (layer.color, layer.linetype.clone(), layer.lineweight, cadcraft_doc::Transparency::Percent(layer.transparency))
        } else {
            (default_color, "Continuous".into(), cadcraft_doc::Lineweight::Default, cadcraft_doc::Transparency::Percent(0))
        };

        if let Some(rgb) = d.header.get("CECOLOR_RGB").and_then(|v| v.as_i64()) {
            common.color = cadcraft_color::Color::True(cadcraft_color::Rgb::from_u32(rgb as u32));
        } else {
            common.color = layer_color;
        }

        if common.linetype.eq_ignore_ascii_case("bylayer") {
            common.linetype = ltype;
        }
        if common.lineweight == cadcraft_doc::Lineweight::ByLayer {
            common.lineweight = lweight;
        }
        if common.transparency == cadcraft_doc::Transparency::ByLayer {
            common.transparency = trans;
        }

        Ok(common)
    }

    /// Add an entity on the annotation layer for dimensions or hatches.
    ///
    /// Resolves the target layer from `layer_name` (a `DIMCLAYER`/`HATCHCLAYER` sysvar value),
    /// creating it with `default_color` if missing. Rejects if the layer is locked, off or
    /// frozen. The entity is created with ByLayer color so it takes the layer's colour.
    /// Does not touch CLAYER.
    pub fn add_entity_on_layer(&mut self, kind: EntityKind, layer_name: &str, default_color: Color) -> Result<Handle> {
        self.check_annotation_layer(layer_name)?;
        let resolved = {
            let d = self.doc_mut()?;
            if d.layer(layer_name).is_none() {
                d.ensure_layer(layer_name);
                if let Some(layer) = d.layer_mut(layer_name) {
                    layer.color = default_color;
                }
            }
            layer_name.to_string()
        };

        let mut common = self.current_common();
        common.layer = resolved;
        common.color = Color::ByLayer;
        let space = self.space();
        let true_color = self.doc()?.header.get("CECOLOR_RGB").and_then(|v| v.as_i64());
        if let Some(rgb) = true_color {
            common.color = cadcraft_color::Color::True(cadcraft_color::Rgb::from_u32(rgb as u32));
        }
        common.extrusion = cadcraft_geom::Vec3::Z;
        let d = self.doc()?;
        if d.annotative_by_style(&kind) {
            common.anno_scales = vec![d.current_anno_scale()];
        }
        let h = self.doc_mut()?.add(&space, common, kind)?;
        Ok(h)
    }

    /// World units per pixel at the current view.
    pub fn pixel_size(&self) -> f64 {
        let v = self.state().map(|s| s.view()).unwrap_or_default();
        v.height / self.viewport_px.1.max(1.0)
    }

    // ---------------- programmatic execution ----------------

    /// Run a command with JSON parameters (no dialogs). Records undo when the drawing changes.
    pub fn execute(&mut self, id: &str, params: &Value) -> Result<Value> {
        let spec = self.programmatic_command(id)?;
        self.execute_command(spec, |session| (spec.run)(session, params))
    }

    /// [`Session::execute`] for a caller outside the window (the control channel, MCP), which
    /// can act while a command is open in it. An open command with unfinished changes would
    /// have them mixed up with the caller's, so writing is refused until it ends.
    pub fn execute_external(&mut self, id: &str, params: &Value) -> Result<Value> {
        self.refuse_external_write(id)?;
        self.execute(id, params)
    }

    /// Whether `id` can change the drawing.
    pub fn writes(&self, id: &str) -> bool {
        self.programmatic_command(id).is_ok_and(|spec| spec.undoable || matches!(spec.id, "u" | "undo" | "redo" | "oops"))
    }

    /// Why a caller outside the window may not run `id` right now.
    pub fn refuse_external_write(&self, id: &str) -> Result<()> {
        // An id the engine does not have, or a disabled command, is reported by running it.
        let Ok(spec) = self.programmatic_command(id) else { return Ok(()) };
        if !self.writes(id) {
            return Ok(());
        }
        let Ok(st) = self.state() else { return Ok(()) };
        if let Some(open) = [&self.suspended, &self.running].into_iter().flatten().find(|r| !Arc::ptr_eq(&r.before, &st.doc)) {
            return Err(EngineError::Disabled(
                spec.id.into(),
                format!(
                    "{} is active in the window with unfinished changes; finish it (Enter) or cancel it (Esc) first. Nothing was changed",
                    open.id.to_ascii_uppercase()
                ),
            ));
        }
        Ok(())
    }

    fn programmatic_command(&self, id: &str) -> Result<&'static CommandSpec> {
        let id_lower = id.to_ascii_lowercase();
        let real_id = if find_command(&id_lower).is_some() { id_lower } else { cmd::resolve_alias(&id_lower) };
        if self.in_script
            && let Some(reason) = is_script_forbidden(&real_id)
        {
            return Err(EngineError::BadParams { cmd: real_id, msg: format!("command `{id}` is restricted in scripts: {reason}") });
        }
        let spec = find_command(&real_id).ok_or_else(|| EngineError::UnknownCommand(id.to_string()))?;
        (spec.enabled)(self).map_err(|m| EngineError::Disabled(spec.id.into(), m))?;
        if let Some(why) = cmd::blocks::bedit::refused_in_editor(self, spec.id) {
            return Err(EngineError::Disabled(spec.id.into(), why));
        }
        Ok(spec)
    }

    fn execute_command(&mut self, spec: &CommandSpec, run: impl FnOnce(&mut Self) -> Result<Value>) -> Result<Value> {
        let before = self.state().ok().map(|s| (s.doc.clone(), s.selection.clone(), s.uid));
        let editing = self.state().is_ok_and(|s| s.block_edit.is_some());
        // A command left open in the window that has not changed anything yet must not take
        // what this one does as its own: its snapshot moves past it.
        let untouched = |run: &Option<Running>| before.as_ref().is_some_and(|b| run.as_ref().is_some_and(|r| Arc::ptr_eq(&r.before, &b.0)));
        let (rebase_running, rebase_suspended) = (untouched(&self.running), untouched(&self.suspended));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(self)));
        let result = match result {
            Ok(r) => r,
            Err(p) => {
                self.invalidate_cursor3();
                let msg =
                    p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_else(|| "panic".into());
                // Restore the drawing as it was.
                if let Some((doc, sel, uid)) = &before
                    && let Some(st) = self.docs.iter_mut().find(|d| d.uid == *uid)
                {
                    st.doc = doc.clone();
                    st.selection = sel.clone();
                }
                return Err(EngineError::Internal(spec.id.into(), msg));
            }
        };
        let violation = before.as_ref().and_then(|b| cmd::blocks::refedit::after_command(self, &b.0, spec.id));
        let result = match (violation, result) {
            (Some(m), Ok(_)) => Err(EngineError::Other(m)),
            (_, r) => r,
        };
        // Opening or closing the Block Editor swaps the whole drawing: nothing in it changed.
        if self.state().is_ok_and(|s| s.block_edit.is_some()) == editing {
            self.after_command(before.as_ref().map(|b| &b.0), before.as_ref().map(|b| b.2), spec.undoable && result.is_ok());
        }
        let result = match (result, &before) {
            (Ok(v), Some((doc, sel, uid))) if spec.undoable => self.refuse_non_finite(Some(*uid), doc, sel, spec.id).map(|()| v),
            (r, _) => r,
        };
        let grouped = self.lisp_groups_undo();
        // A command that failed after changing the drawing keeps its undo step (the change is
        // real and must stay undoable), but the log marks it failed: it is never presented as a
        // successful operation.
        let failed = result.is_err();
        let mut redo_dropped = 0;
        if (rebase_running || rebase_suspended)
            && let Some((doc, _, uid)) = &before
            && let Some(st) = self.docs.iter().find(|d| d.uid == *uid)
            && !Arc::ptr_eq(doc, &st.doc)
        {
            let (now, selected) = (st.doc.clone(), st.selection.clone());
            let open = [(rebase_running, self.running.as_mut()), (rebase_suspended, self.suspended.as_mut())];
            for (rebase, run) in open {
                if rebase && let Some(run) = run {
                    run.before = now.clone();
                    run.selection_before = selected.clone();
                }
            }
        }
        if spec.undoable
            && let Some((doc, sel, uid)) = before
            && let Some(st) = self.docs.iter_mut().find(|d| d.uid == uid)
            && !Arc::ptr_eq(&doc, &st.doc)
        {
            let affected = history::diff_affected_handles(&doc, &st.doc);
            redo_dropped = record_operation(st, &doc, spec.id, spec.label, affected, false, failed);
            // Inside a LISP routine the routine's single undo step records it.
            if !grouped {
                st.push_undo(Snapshot { label: spec.label.to_string(), doc, selection: sel });
            }
            st.revision += 1;
        }
        if redo_dropped > 0 {
            self.echo(format!("Redo branch discarded: {redo_dropped} operation(s) can no longer be redone."));
        }
        result
    }

    /// Bump the revision without an undo step (view-only or settings changes that redraw).
    pub fn touch(&mut self) {
        if let Ok(st) = self.state_mut() {
            st.revision += 1;
        }
    }

    // ---------------- interactive commands ----------------

    /// Start a command by name or alias as if typed at the command line.
    pub fn start(&mut self, name: &str) -> Result<()> {
        self.invalidate_cursor3();
        self.last_polar = None;
        let name = name.trim();
        let (transparent, name) = match name.strip_prefix('\'') {
            Some(n) => (true, n),
            None => (false, name),
        };
        let lower = name.trim_start_matches(['_', '.', '-']).to_ascii_lowercase();
        // A command-line form with an id of its own (-ATTEDIT) is not the command it prefixes.
        let dashed = cmd::resolve_alias(&name.trim_start_matches(['_', '.']).to_ascii_lowercase());
        let id = if find_command(&dashed).is_some() { dashed } else { cmd::resolve_alias(&lower) };
        if self.in_script
            && let Some(reason) = is_script_forbidden(&id)
        {
            return Err(EngineError::BadParams { cmd: id, msg: format!("command `{name}` is restricted in scripts: {reason}") });
        }
        let Some(spec) = find_command(&id) else {
            // A command defined in LISP: (defun c:NAME …).
            if !transparent && let Some(f) = self.lisp_command(&lower) {
                if self.running.is_some() {
                    self.cancel();
                }
                self.last_command = Some(lower.clone());
                self.echo(format!("Command: {}", lower.to_ascii_uppercase()));
                return self.lisp_run_command(&lower, f);
            }
            // A bare system variable name (ORTHOMODE, GRIDMODE…) acts as SETVAR on that variable.
            let var = lower.to_ascii_uppercase();
            if !name.starts_with('-') && sysvars::get(self, &var).is_some() {
                self.start(if transparent { "'setvar" } else { "setvar" })?;
                return self.input(Input::Text(var));
            }
            return Err(EngineError::UnknownCommand(name.to_string()));
        };
        if transparent && spec.transparent && self.running.is_some() {
            // Transparent commands (zoom, pan…) run without cancelling the active one.
            if spec.interactive.is_none() {
                self.echo(format!(">>{}", spec.label));
                return self.execute(spec.id, &Value::Null).map(|_| ());
            }
            if self.suspended.is_some() {
                self.echo("A transparent command is already in progress.");
                return Ok(());
            }
        }
        let nested = transparent && spec.transparent && self.running.is_some() && spec.interactive.is_some();
        // Ctrl+Z / U / UNDO while a command's prompt offers its own Undo keyword (LINE, PLINE…)
        // takes back the last segment and keeps the command running, as the keyword does.
        if !nested && matches!(spec.id, "u" | "undo") && self.current_prompt().is_some_and(|p| p.keywords.iter().any(|k| k == "Undo")) {
            self.echo(format!("Command: {}", spec.id.to_ascii_uppercase()));
            return self.input(Input::Keyword("Undo".into()));
        }
        if !nested && self.running.is_some() {
            self.cancel();
        }
        (spec.enabled)(self).map_err(|m| EngineError::Disabled(spec.id.into(), m))?;
        if let Some(why) = cmd::blocks::bedit::refused_in_editor(self, spec.id) {
            return Err(EngineError::Disabled(spec.id.into(), why));
        }
        if nested {
            // The outer command stays the one Enter repeats.
            self.echo(format!(">>{}", spec.id.to_ascii_uppercase()));
        } else if spec.id != "hatchpick" {
            self.last_command = Some(spec.id.to_string());
            self.echo(format!("Command: {}", spec.id.to_ascii_uppercase()));
        } else {
            self.echo(format!("Command: {}", spec.id.to_ascii_uppercase()));
        }
        match spec.interactive {
            Some(factory) => {
                let machine = guard::Guarded::create(spec.id, factory, self)?;
                let st = self.state()?;
                let before = st.doc.clone();
                let selection_before = st.selection.clone();
                if nested {
                    self.suspended = self.running.take();
                }
                self.running = Some(Running { id: spec.id.to_string(), machine, before, selection_before });
                self.pending_window = None;
                // Some commands complete immediately (e.g. ERASE with a pickfirst selection).
                self.feed(None)?;
                Ok(())
            }
            None => {
                let r = self.execute(spec.id, &Value::Null)?;
                if let Some(s) = r.as_str() {
                    self.echo(s.to_string());
                } else if !r.is_null()
                    && let Some(msg) = r.get("message").and_then(Value::as_str)
                {
                    for l in msg.lines() {
                        self.echo(l.to_string());
                    }
                }
                Ok(())
            }
        }
    }

    /// Feed an object-snap pick, retaining its viewport origin for measurements. Point modifiers
    /// that combine or constrain coordinates produce ordinary drawing-space points.
    pub fn input_snapped(&mut self, hit: snap::SnapHit) -> Result<()> {
        let endpoint_override = self.consume_resolved_spatial_override(&hit) && hit.mode == snap::mode::END;
        let previous_override = std::mem::replace(&mut self.input_is_spatial_end_override, endpoint_override);
        let source = hit.viewport.filter(|_| self.point_mods.iter().all(|f| matches!(f, pointmod::Frame::Snap { mode } if *mode != 0)));
        let previous = std::mem::replace(&mut self.picked_viewport, source);
        self.input_is_snapped = true;
        let result = self.input(hit.input());
        self.input_is_snapped = false;
        self.picked_viewport = previous;
        self.input_is_spatial_end_override = previous_override;
        result
    }

    /// Give an input to the running command. With no command running, `Enter` repeats the last
    /// command (as in AutoCAD) and points do nothing. A LISP routine waiting in a `get…`
    /// function takes the input instead; one paused in `command` carries on after it.
    pub fn input(&mut self, input: Input) -> Result<()> {
        if self.lisp_input(input.clone()) {
            return Ok(());
        }
        let r = self.input_to_command(input);
        self.lisp_after_command_input();
        r
    }

    /// Confirm an interactive command from the desktop and allow expensive
    /// solid pairs to hand work back to the host. Control and script input use
    /// the ordinary synchronous input path.
    pub fn desktop_confirm(&mut self, solid_worker_busy: bool) -> Result<()> {
        self.defer_desktop_solid = (!self.in_script && !self.lisp_running()).then_some(solid_worker_busy);
        let result = self.input(Input::Enter);
        self.defer_desktop_solid = None;
        result
    }

    pub fn take_desktop_solid(&mut self) -> Option<cmd::solids::SolidWork> {
        self.desktop_solid.take()
    }

    /// On the desktop, hand a solid boolean to the worker instead of running it here. False
    /// when the caller has to run it itself.
    pub(crate) fn defer_solids(&mut self, command: &str, params: &Value) -> Result<bool> {
        let Some(worker_busy) = self.defer_desktop_solid else {
            return Ok(false);
        };
        if worker_busy || self.desktop_solid.is_some() {
            return Err(EngineError::Other("A solid calculation is already running".into()));
        }
        let revision = self.state()?.revision;
        let Some(work) = cmd::solids::background_work(self, command, params)? else {
            return Ok(false);
        };
        self.desktop_solid = Some(Box::new(move || {
            let commit = work()?;
            Ok(Box::new(move |session| {
                if session.state()?.revision != revision || session.prompting() {
                    return Err(EngineError::Other("Drawing or command changed during calculation; no result applied".into()));
                }
                commit(session)
            }))
        }));
        Ok(true)
    }

    fn input_to_command(&mut self, input: Input) -> Result<()> {
        if self.running.is_none() {
            if input == Input::Enter
                && let Some(last) = self.last_command.clone()
            {
                return self.start(&last);
            }
            return Ok(());
        }
        if !self.point_mods.is_empty() {
            return self.modifier_input(input);
        }
        // A deferred snap is only meaningful where the prompt resolves it; elsewhere it is the
        // point it was picked at.
        let input = match input {
            Input::Deferred(d) if !self.current_prompt().is_some_and(|p| p.deferred) => Input::Point(d.at),
            other => other,
        };
        // Generic selection handling during "Select objects:" prompts.
        let input = self.preprocess_selection(input)?;
        match input {
            Some(i) => {
                // SIngle: the first selection that finds objects also ends the prompt.
                let single = self.select_single && matches!(&i, Input::Pick(hs) if !hs.is_empty());
                self.feed(Some(i))?;
                if single {
                    self.select_single = false;
                    if self.current_prompt().is_some_and(|p| p.accept.select) {
                        self.feed(Some(Input::Enter))?;
                    }
                }
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn preprocess_selection(&mut self, input: Input) -> Result<Option<Input>> {
        // The command's own prompt: a typed selection mode only applies at its "Select objects".
        let Some(prompt) = self.running.as_ref().map(|r| r.machine.prompt(self)) else { return Ok(Some(input)) };
        if !prompt.accept.select {
            return Ok(Some(input));
        }
        if self.select_mode.is_some() {
            return self.select_mode_input(input);
        }
        // `_L`, `_ALL`, `_W`: the English name of a selection keyword, as scripts write it.
        let input = match input {
            Input::Text(t) => Input::Text(t.trim().strip_prefix('_').map(str::to_string).unwrap_or(t)),
            other => other,
        };
        if let Input::Text(t) | Input::Keyword(t) = &input
            && let Some(m) = select::SelectMode::from_keyword(t)
        {
            self.pending_window = None;
            self.select_mode = Some(m);
            return Ok(None);
        }
        if let Input::Text(t) | Input::Keyword(t) = &input
            && !prompt.keywords.iter().any(|k| k.eq_ignore_ascii_case(t.trim()))
        {
            match t.trim().to_ascii_lowercase().as_str() {
                "si" | "single" => {
                    self.select_single = true;
                    return Ok(None);
                }
                // AUto (a pick, or a window where nothing is picked) is how points always select;
                // Multiple picks the same way until Enter.
                "au" | "auto" | "m" | "multiple" => return Ok(None),
                _ => {}
            }
        }
        let space = self.space();
        match input {
            Input::Point(p) => {
                let ap = self.pixel_size() * self.settings.pickbox.max(1.0) * 1.5;
                if let Some(pw) = self.pending_window.take() {
                    let crossing = pw.force_crossing || p.x < pw.corner.x;
                    let hs = select::select_window(self.doc()?, &space, Bounds2::new(pw.corner, p), crossing);
                    return Ok(Some(Input::Pick(cmd::groups::expand(self, hs))));
                }
                match select::pick(self.doc()?, &space, p, ap) {
                    Some(h) => Ok(Some(Input::Pick(cmd::groups::expand(self, vec![h])))),
                    None => {
                        self.pending_window = Some(PendingWindow { corner: p, during_command: true, force_crossing: false });
                        Ok(None)
                    }
                }
            }
            Input::Point3(p) => {
                let p2 = p.xy();
                let ap = self.pixel_size() * self.settings.pickbox.max(1.0) * 1.5;
                if let Some(pw) = self.pending_window.take() {
                    let crossing = pw.force_crossing || p2.x < pw.corner.x;
                    let hs = select::select_window(self.doc()?, &space, Bounds2::new(pw.corner, p2), crossing);
                    return Ok(Some(Input::Pick(cmd::groups::expand(self, hs))));
                }
                match select::pick(self.doc()?, &space, p2, ap) {
                    Some(h) => Ok(Some(Input::Pick(cmd::groups::expand(self, vec![h])))),
                    None => {
                        self.pending_window = Some(PendingWindow { corner: p2, during_command: true, force_crossing: false });
                        Ok(None)
                    }
                }
            }
            Input::Text(ref t) | Input::Keyword(ref t) => {
                let tl = t.trim().to_ascii_lowercase();
                let d = self.doc()?;
                let store = d.space(&space);
                let picked = match tl.as_str() {
                    "all" => store.map(|s| s.iter().filter(|e| d.is_visible(e)).map(|e| e.handle).collect()),
                    "l" | "last" => store.and_then(|s| s.last()).map(|e| vec![e.handle]),
                    "p" | "previous" => Some(self.state()?.previous_selection.clone()),
                    _ => None,
                };
                match picked {
                    Some(hs) => Ok(Some(Input::Pick(cmd::groups::expand(self, hs)))),
                    None => Ok(Some(input)),
                }
            }
            Input::Cancel => {
                self.pending_window = None;
                Ok(Some(Input::Cancel))
            }
            other => Ok(Some(other)),
        }
    }

    /// Input while a typed selection mode (W, C, F, WP, CP) collects its points: the selected
    /// objects go to the command as a pick once the mode is complete.
    fn select_mode_input(&mut self, input: Input) -> Result<Option<Input>> {
        let Some(mut mode) = self.select_mode.take() else { return Ok(Some(input)) };
        if mode.kind == select::SelectKind::Group {
            return match input {
                Input::Text(name) | Input::Keyword(name) => match select::select_group(self.doc()?, &self.space(), &name) {
                    Some(hs) => Ok(Some(Input::Pick(hs))),
                    None => {
                        self.echo(format!("No group named \"{}\".", name.trim()));
                        Ok(None)
                    }
                },
                // Enter or Esc leaves the group name prompt.
                Input::Cancel => Ok(Some(input)),
                Input::Enter => Ok(None),
                _ => {
                    self.echo("Invalid group name.");
                    self.select_mode = Some(mode);
                    Ok(None)
                }
            };
        }
        match input {
            Input::Point(p) => {
                if mode.push(p) {
                    return Ok(mode.select(self.doc()?, &self.space()).map(Input::Pick));
                }
            }
            Input::Point3(p) => {
                if mode.push(p.xy()) {
                    return Ok(mode.select(self.doc()?, &self.space()).map(Input::Pick));
                }
            }
            Input::Keyword(k) if k == "Undo" => {
                mode.pts.pop();
            }
            // Enter ends a fence or polygon; with too few points the mode is dropped.
            Input::Enter => return Ok(mode.select(self.doc()?, &self.space()).map(Input::Pick)),
            Input::Cancel | Input::Pick(_) => return Ok(Some(input)),
            _ => self.echo("Invalid point."),
        }
        self.select_mode = Some(mode);
        Ok(None)
    }

    fn feed(&mut self, input: Option<Input>) -> Result<()> {
        let prompt = matches!(input, Some(Input::Point(_) | Input::Point3(_))).then(|| self.current_prompt()).flatten();
        let base = prompt.as_ref().and_then(|p| p.base);
        let spatial = prompt.is_some_and(|p| p.spatial_point);
        let Some(mut run) = self.running.take() else { return Ok(()) };
        let step = match input {
            Some(Input::Cancel) => Ok(Step::Cancel),
            Some(i) => {
                let i = match i {
                    Input::Point3(p3)
                        if !spatial
                            && !matches!(
                                run.id.as_str(),
                                "line"
                                    | "3dpoly"
                                    | "3dface"
                                    | "cylinder"
                                    | "box"
                                    | "solid.cylinder"
                                    | "sphere"
                                    | "solid.sphere"
                                    | "mtext"
                                    | "ucs"
                                    | "ucs.3point"
                                    | "ucs.2point"
                                    | "ucs.origin"
                                    | "ucs.xaxis"
                                    | "ucs.yaxis"
                                    | "ucs.zaxis"
                                    | "circle"
                                    | "ellipse"
                                    | "ellipse.axis"
                                    | "ellipse.center"
                                    | "ellipse.arc"
                                    | "pline"
                                    | "rectang"
                                    | "text"
                                    | "copybase"
                                    | "pasteclip"
                            ) =>
                    {
                        Input::Point(p3.xy())
                    }
                    other => other,
                };
                if let Input::Point(p) = &i {
                    self.last_point = *p;
                    self.last_point3 = Vec3::new(p.x, p.y, self.last_point3.z);
                    if let Some(b) = base.filter(|b| b.is_finite() && p.is_finite() && b.dist(*p) > 1e-12) {
                        self.last_segment = Some((b, *p));
                    }
                    // A temporary tracking point (TT) serves one point.
                    self.tracking.release_temporary();
                } else if let Input::Point3(p) = &i {
                    self.last_point = p.xy();
                    self.last_point3 = if spatial && self.input_is_explicit { p.xy().to3(self.last_point3.z) } else { *p };
                    if let Some(b) = base.filter(|b| b.is_finite() && p.xy().is_finite() && b.dist(p.xy()) > 1e-12) {
                        self.last_segment = Some((b, p.xy()));
                    }
                    self.tracking.release_temporary();
                }
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run.machine.input(self, i)));
                match r {
                    Ok(r) => r,
                    Err(_) => {
                        self.invalidate_cursor3();
                        Err(EngineError::Internal(run.id.clone(), "panic".into()))
                    }
                }
            }
            // A command starts with no modifiers pending.
            None => {
                self.point_mods.clear();
                run.machine.begin(self)
            }
        };
        // Redraw what the command has added so far (LINE adds a segment per point), not only when it ends.
        if let Ok(st) = self.state_mut()
            && !Arc::ptr_eq(&run.before, &st.doc)
        {
            st.revision += 1;
        }
        match step {
            Ok(Step::Continue) => {
                // A machine whose identity changes while running (grip editing cycles
                // STRETCH/MOVE/…) syncs it, so the history records the operation actually
                // executed rather than the generic session id.
                if let Some(id) = run.machine.running_id() {
                    run.id = id.to_string();
                }
                self.running = Some(run);
                Ok(())
            }
            Ok(Step::Done) => {
                self.finish(run, false);
                self.resume_suspended();
                Ok(())
            }
            Ok(Step::Cancel) => {
                self.echo("*Cancel*");
                self.finish(run, true);
                self.resume_suspended();
                Ok(())
            }
            Err(EngineError::Internal(id, m)) => {
                self.invalidate_cursor3();
                // Restore the drawing and selection, and clean the session state.
                let uid = self.state().map(|s| s.uid).ok();
                if let Some(uid) = uid
                    && let Some(st) = self.docs.iter_mut().find(|d| d.uid == uid)
                {
                    st.doc = run.before.clone();
                    st.selection = run.selection_before.clone();
                }
                self.reset_command_state();
                self.echo(format!("Internal error in {id}: {m}"));
                self.resume_suspended();
                Err(EngineError::Internal(id, m))
            }
            Err(e) => {
                // Invalid input: report and keep prompting (AutoCAD re-prompts).
                self.echo(e.to_string());
                if self.in_script {
                    self.finish(run, true);
                    self.resume_suspended();
                    return Err(e);
                }
                self.running = Some(run);
                Ok(())
            }
        }
    }

    /// Reset the interactive session state that a command leaves behind: typed selection mode,
    /// single-select flag, ZLOCK, object tracking, and any pending selection window.
    fn reset_command_state(&mut self) {
        self.select_mode = None;
        self.select_single = false;
        self.settings.zlock = false;
        self.tracking.clear();
        self.pending_window = None;
    }

    fn finish(&mut self, run: Running, cancelled: bool) {
        // A typed selection mode or SIngle never outlives its command.
        self.reset_command_state();
        if find_command(&run.id).is_some_and(|c| c.undoable)
            && let Err(e) = self.refuse_non_finite(None, &run.before, &run.selection_before, &run.id)
        {
            self.echo(e.to_string());
        }
        // A command outside undo that changed the drawing (UNDO, which swapped it for an earlier
        // one) records no undo step, as in `execute`.
        if find_command(&run.id).is_some_and(|c| !c.undoable) && self.state().is_ok_and(|st| !Arc::ptr_eq(&run.before, &st.doc)) {
            return;
        }
        let label = find_command(&run.id).map(|c| c.label).unwrap_or("Command");
        if let Some(m) = cmd::blocks::refedit::after_command(self, &run.before, &run.id) {
            self.echo(m);
        }
        self.after_command(Some(&run.before), None, true);
        // A transparent command's changes belong to the command it ran inside, and a command a
        // LISP routine ran belongs to the routine's single undo step.
        if self.suspended.is_some() || self.lisp_groups_undo() {
            if let Ok(st) = self.state_mut()
                && !Arc::ptr_eq(&run.before, &st.doc)
            {
                st.revision += 1;
            }
            return;
        }
        let mut redo_dropped = 0;
        if let Ok(st) = self.state_mut()
            && !Arc::ptr_eq(&run.before, &st.doc)
        {
            let affected = history::diff_affected_handles(&run.before, &st.doc);
            // A cancelled command that still changed the drawing is logged as failed, never as
            // a successful operation; its undo step stays for coherence.
            redo_dropped = record_operation(st, &run.before, &label.to_ascii_lowercase(), label, affected, false, cancelled);
            st.push_undo(Snapshot { label: label.to_string(), doc: run.before, selection: run.selection_before });
            st.revision += 1;
        }
        if redo_dropped > 0 {
            self.echo(format!("Redo branch discarded: {redo_dropped} operation(s) can no longer be redone."));
        }
    }

    /// The post-command passes, in order, run after every command — by [`Session::execute`] and
    /// when an interactive command finishes — so their edits land in the command's own undo step:
    /// group membership is pruned, constraints are inferred, purged and re-solved, and
    /// associative dimensions and hatches follow their sources. A new pass is added here, once.
    ///
    /// `before` is the drawing the command started from; `uid` (when known) is the document it
    /// started in, so associativity is not applied across a document switch; `ok` is false for a
    /// failed or non-undoable programmatic command, which skips the constraint pass.
    fn after_command(&mut self, before: Option<&Arc<Drawing>>, uid: Option<u64>, ok: bool) {
        cmd::groups::after_command(self, before);
        cmd::constraints::after_command(self, before, ok);
        assoc::after_command(self, before, uid);
    }

    fn resume_suspended(&mut self) {
        if let Some(outer) = self.suspended.take() {
            self.echo(format!("Resuming {} command.", outer.id.to_ascii_uppercase()));
            self.running = Some(outer);
        }
    }

    /// Cancel the running command (Esc). With no command, clears the selection. Inside a
    /// transparent command, cancels it and the command it interrupted.
    pub fn cancel(&mut self) {
        self.invalidate_cursor3();
        self.point_mods.clear();
        self.tracking.clear();
        // Esc stops a LISP routine waiting for input, and the command it paused in.
        if self.lisp_waiting() {
            if self.running.is_some() {
                let _ = self.feed(Some(Input::Cancel));
            }
            self.echo("*Cancel*");
            self.lisp_abort("Function cancelled");
            return;
        }
        if self.running.is_some() {
            if self.suspended.is_some() {
                if let Some(nested) = self.running.take() {
                    self.finish(nested, true);
                }
                self.running = self.suspended.take();
            }
            let _ = self.feed(Some(Input::Cancel));
        } else {
            self.pending_window = None;
            self.set_selection(Vec::new());
        }
    }

    /// The multiline text the running command is collecting, for the in-place editor
    /// ([`Interactive::editing_mtext`]).
    pub fn editing_mtext(&self) -> Option<cadcraft_doc::MText> {
        self.running.as_ref().and_then(|r| r.machine.editing_mtext())
    }

    /// The entity handle being edited in-place by a text editor.
    pub fn editing_text_entity(&self) -> Option<Handle> {
        self.running.as_ref().and_then(|r| r.machine.editing_text_entity())
    }

    pub fn current_prompt(&self) -> Option<Prompt> {
        if let Some(p) = self.lisp_prompt() {
            return Some(p);
        }
        self.running.as_ref().map(|r| {
            let mut p = r.machine.prompt(self);
            p.picks_entity_point &= self.point_mods.is_empty();
            match &self.select_mode {
                Some(m) if p.accept.select => m.prompt(),
                _ => p,
            }
        })
    }

    /// Whether the cursor picks objects right now, so the UI shows the pick box (PICKBOX) at the
    /// crosshair: at prompts that select objects, and with no command running when PICKFIRST is on
    /// (noun-verb selection).
    pub fn picking_objects(&self) -> bool {
        match self.current_prompt() {
            Some(p) => p.picks_objects(),
            None => self.settings.pickfirst,
        }
    }

    /// Whether the object under the cursor is highlighted (SELECTIONPREVIEW): the cursor picks
    /// objects ([`Self::picking_objects`]) and the bit for a command asking for them (2) or for
    /// no command (1) is on.
    pub fn previews_selection(&self) -> bool {
        if self.current_prompt().is_some_and(|p| p.suppress_hover) {
            return false;
        }
        let bit = if self.current_prompt().is_some() { 2 } else { 1 };
        self.picking_objects() && self.settings.selectionpreview & bit != 0
    }

    /// Whether selected objects show grips while `selected` objects are selected (GRIPS,
    /// GRIPOBJLIMIT).
    pub fn shows_grips(&self, selected: usize) -> bool {
        let limit = self.settings.gripobjlimit;
        self.settings.grips > 0 && (limit == 0 || selected <= limit as usize)
    }

    /// The text shown on the command line: the active prompt, or "Command:".
    pub fn prompt_text(&self) -> String {
        if let Some(p) = self.lisp_prompt() {
            return p.display();
        }
        match &self.running {
            Some(r) if self.suspended.is_some() => format!(">>{} {}", display_running_id(r).to_ascii_uppercase(), r.machine.prompt(self).display()),
            Some(r) => format!("{} {}", display_running_id(r).to_ascii_uppercase(), r.machine.prompt(self).display()),
            None => "Command:".into(),
        }
    }

    /// True when an interactive command, script, or LISP routine is currently active.
    pub fn is_command_active(&self) -> bool {
        self.running.is_some() || self.is_script_running() || self.lisp_running()
    }

    /// WCS cursor for a spatial preview, with a deterministic fallback for headless previews.
    pub(crate) fn preview_point3(&self, cursor: Vec2, base: Vec3) -> Vec3 {
        if self.cursor3_valid && self.cursor == cursor && self.cursor3_base == Some(base) { self.cursor3 } else { cursor.to3(base.z) }
    }

    pub(crate) fn preview_spatial_end_override(&self, cursor: Vec2, base: Vec3) -> Option<Vec3> {
        (self.cursor3_snapped
            && matches!(self.point_mods.as_slice(), [pointmod::Frame::Snap { mode: snap::mode::END }])
            && self.cursor3_valid
            && self.cursor == cursor
            && self.cursor3_base == Some(base))
        .then_some(self.cursor3)
    }

    /// Preview entities for the cursor: objects drawn with their own properties
    /// ([`Interactive::preview_objects`]), then the rubber band with the current properties, in
    /// the grip blue over such objects (so it shows over their fills, whatever their colour).
    pub fn preview(&self, cursor: Vec2) -> Vec<Entity> {
        let mut common = self.current_common();
        let (kinds, mut out) = match (self.lisp_preview(cursor), &self.running) {
            (Some(k), _) => (k, Vec::new()),
            (None, Some(r)) => (r.machine.preview(self, cursor), r.machine.preview_objects(self, cursor)),
            (None, None) => (Vec::new(), Vec::new()),
        };
        if !out.is_empty() {
            common.color = cadcraft_doc::color::Color::True(cadcraft_doc::color::Rgb(0x2f, 0x6b, 0xff));
        }
        out.extend(kinds.into_iter().map(|k| Entity { handle: Handle(0), common: common.clone(), kind: k }));
        out
    }

    /// Preview entities for a hatch with given parameters and points/handles (used by hatch dialog and canvas).
    pub fn hatch_preview_entities(&self, params: &serde_json::Value, points: &[[f64; 2]], handles: &[Handle]) -> Vec<EntityKind> {
        cmd::hatch::preview_entities(self, params, points, handles)
    }

    /// The active command's preview as a transform of existing objects (see
    /// [`Interactive::drag`]), with its extra rubber-band geometry as entities.
    pub fn drag(&self, cursor: Vec2) -> Option<(Drag, Vec<Entity>)> {
        let r = self.running.as_ref()?;
        let d = r.machine.drag(self, cursor)?;
        let common = self.current_common();
        let extra = d.extra.iter().map(|k| Entity { handle: Handle(0), common: common.clone(), kind: k.clone() }).collect();
        Some((d, extra))
    }

    /// Process one line typed at the command line (Enter pressed). Spaces separate inputs as in a
    /// script line (see [`Session::script`]), so `MOVE L  0,0 5,5` ends the selection with the
    /// second space and `ERASE L ` with the trailing one. Input after the command ends is ignored.
    pub fn cmdline(&mut self, text: &str) -> Result<()> {
        let t = text.trim_end_matches(['\r', '\n']);
        // The command line types spaces literally at free-text prompts: the line is one input.
        if self.current_prompt().is_some_and(|p| p.accept.text && !p.accept.point && !p.accept.number) {
            return self.typed(t);
        }
        // At `Command:` leading blanks before a command name are not Enter (`" LINE"` from the
        // control channel starts LINE); a line of only blanks still is.
        let t = if self.running.is_none() && !t.trim().is_empty() { t.trim_start() } else { t };
        self.input_line(t, false)
    }

    /// One line of input: each space ends an input and an empty input (two spaces in a row, a
    /// trailing space, an empty line) is Enter, which at `Command:` repeats the last command. In a
    /// script, a free-text prompt (TEXT/MTEXT contents) takes the rest of the line, a prompt with
    /// keywords still splits so `I 15` reaches the keyword and the value, and the line goes on
    /// after its command ends; at the command line the rest after the command ends is ignored.
    fn input_line(&mut self, line: &str, script: bool) -> Result<()> {
        let mut rest = line;
        let mut first = true;
        loop {
            if self.running.is_none() {
                if !script && !first {
                    return Ok(());
                }
                // `cmd {json}`: programmatic call with parameters.
                if let Some((name, json)) = rest.trim().split_once(' ')
                    && json.trim_start().starts_with('{')
                {
                    if script && let Some(reason) = is_script_forbidden(name) {
                        return Err(EngineError::BadParams { cmd: name.into(), msg: format!("command `{name}` is restricted in scripts: {reason}") });
                    }
                    let params: Value =
                        serde_json::from_str(json.trim()).map_err(|e| EngineError::BadParams { cmd: name.into(), msg: e.to_string() })?;
                    let id = cmd::resolve_alias(&name.to_ascii_lowercase());
                    if script && let Some(reason) = is_script_forbidden(&id) {
                        return Err(EngineError::BadParams { cmd: id, msg: format!("command `{name}` is restricted in scripts: {reason}") });
                    }
                    let r = self.execute(&id, &params)?;
                    if !r.is_null() {
                        self.echo(r.to_string());
                    }
                    return Ok(());
                }
            } else if script && self.current_prompt().is_some_and(|p| p.accept.text && !p.accept.point && !p.accept.number && p.keywords.is_empty()) {
                return self.typed(rest);
            }
            first = false;
            let (tok, more) = next_token(rest);
            if self.running.is_some() || self.lisp_prompt().is_some() {
                self.typed(tok)?;
            } else if tok.trim().is_empty() {
                if !script || self.script_has_more_input() {
                    self.input(Input::Enter)?;
                }
            } else if lisp_expression(tok) {
                // `(expression)` or `!variable` at Command: evaluates LISP and shows the value.
                let src = tok.trim().strip_prefix('!').unwrap_or(tok.trim()).to_string();
                match self.lisp_eval(&src, !script, false, Vec::new()) {
                    Ok(Some(Err(err))) => {
                        if script {
                            return Err(EngineError::BadParams { cmd: "script".into(), msg: format!("AutoLISP error: {err}") });
                        }
                        self.echo(format!("; error: {err}"));
                    }
                    Err(e) => {
                        if script {
                            return Err(EngineError::BadParams { cmd: "script".into(), msg: e.to_string() });
                        }
                        self.echo(e.to_string());
                    }
                    _ => {}
                }
            } else {
                if script && let Some(reason) = is_script_forbidden(tok) {
                    return Err(EngineError::BadParams { cmd: tok.into(), msg: format!("command `{tok}` is restricted in scripts: {reason}") });
                }
                self.start(tok)?;
            }
            match more {
                Some(more) => rest = more,
                None => return Ok(()),
            }
        }
    }

    /// One token typed while a command runs.
    fn typed(&mut self, t: &str) -> Result<()> {
        let Some(prompt) = self.current_prompt() else { return Ok(()) };
        let tt = t.trim();
        let unquoted = tt.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(tt);
        let tt = if prompt.accept.text || prompt.accept.point || prompt.accept.number { unquoted } else { tt };
        if tt.is_empty() {
            return self.input(Input::Enter);
        }
        // FROM, M2P, point filters, `<a` (before `'`: `'_from` is a modifier).
        if let Some(r) = self.typed_modifier(&prompt, tt) {
            return r;
        }
        // Transparent command.
        if tt.starts_with('\'') {
            if self.in_script
                && let Some(reason) = is_script_forbidden(tt.trim_start_matches('\''))
            {
                return Err(EngineError::BadParams { cmd: tt.into(), msg: format!("command `{tt}` is restricted in scripts: {reason}") });
            }
            return self.start(tt);
        }
        // A LISP expression typed at a command's prompt: its value is the answer.
        // Not at a free-text prompt: there the text is the answer (CAL takes "(3+4)*2").
        if lisp_expression(tt) && !prompt.accept.text && self.lisp_prompt().is_none() && !self.lisp_groups_undo() {
            let src = tt.strip_prefix('!').unwrap_or(tt).to_string();
            let v = match self.lisp_eval(&src, false, true, Vec::new()) {
                Ok(Some(Ok(v))) => v,
                Ok(_) => return Ok(()),
                Err(e) => {
                    if self.in_script {
                        return Err(EngineError::BadParams { cmd: "script".into(), msg: e.to_string() });
                    }
                    self.echo(e.to_string());
                    return Ok(());
                }
            };
            return match v {
                lisp::value::Value::Nil => Ok(()),
                lisp::value::Value::Int(i) => self.typed(&i.to_string()),
                lisp::value::Value::Real(r) => self.typed(&format!("{r}")),
                lisp::value::Value::Str(s) => self.typed(&s),
                other => match other.as_point() {
                    Some(p) => {
                        if p[2] != 0.0 {
                            self.input(Input::Point3(Vec3::new(p[0], p[1], p[2])))
                        } else {
                            self.input(Input::Point(Vec2::new(p[0], p[1])))
                        }
                    }
                    None => {
                        self.echo(format!("Invalid input: {}", lisp::value::to_text(&other, true)));
                        Ok(())
                    }
                },
            };
        }
        // At "Select objects" prompts the selection modes (Previous, Last, ALL) win over a command
        // keyword sharing the letter (HATCH's "picK internal point" against `P`).
        let selection_mode = prompt.accept.select
            && matches!(tt.strip_prefix('_').unwrap_or(tt).to_ascii_lowercase().as_str(), "all" | "l" | "last" | "p" | "previous");
        // A leading underscore asks for a keyword by its English name, whatever the interface
        // language (`_M`, `_Yes`): scripts and LISP routines write them that way. (Snap
        // overrides such as `_cen` were taken above.)
        if !selection_mode
            && let Some(k) = prompt.match_keyword(tt).or_else(|| tt.strip_prefix('_').and_then(|r| prompt.match_keyword(r)))
            && !(prompt.accept.number && tt.parse::<f64>().is_ok())
        {
            return self.input(Input::Keyword(k));
        }
        if prompt.accept.point {
            let line_prompt = self.running.as_ref().is_some_and(|run| run.id == "line");
            let angles = self.angle_settings();
            if let Some((p3, has_z)) = prompt::parse_point3_opt(tt, self.last_point3, &angles) {
                self.last_polar = prompt::parse_polar_text(tt, &self.angle_settings());
                let explicit_world = tt.starts_with('*') || tt.strip_prefix('@').is_some_and(|rest| rest.trim_start().starts_with('*'));
                let is_relative = tt.starts_with('@') || tt.starts_with("*@") || tt.starts_with("@*");
                let transformed_p3 = if explicit_world {
                    p3
                } else if is_relative {
                    let delta = p3 - self.last_point3;
                    let ucs = self.ucs();
                    self.last_point3 + ucs.x_axis * delta.x + ucs.y_axis * delta.y + ucs.z_axis * delta.z
                } else {
                    self.ucs().to_world(p3)
                };
                let previous_explicit = std::mem::replace(&mut self.input_is_explicit, true);
                let previous_explicit_z = std::mem::replace(&mut self.input_has_explicit_z, has_z);
                let res = if line_prompt
                    && !has_z
                    && self.ucs().is_world()
                    && !explicit_world
                    && let Some(point) = prompt::parse_point_with(tt, self.last_point, &angles)
                {
                    self.input(Input::Point(point))
                } else {
                    self.input(Input::Point3(transformed_p3))
                };
                self.input_is_explicit = previous_explicit;
                self.input_has_explicit_z = previous_explicit_z;
                return res;
            }
            // Direct distance entry along the tracking path the cursor is on, from the point it
            // comes from (an acquired or temporary tracking point needs no base point).
            if let Some(dist) = units::parse_distance(tt).filter(|_| !prompt.accept.number)
                && let Some((from, dir)) = self.tracking.last.as_ref().filter(|t| t.point.near(self.cursor, 1e-9)).and_then(|t| t.along())
            {
                return self.input(Input::Point(from + dir * dist));
            }
            // Direct distance entry along the rubber band.
            if let Some(dist) = units::parse_distance(tt).filter(|_| !prompt.accept.number) {
                if line_prompt && let Some(base3) = prompt.base3 {
                    if self.settings.zlock {
                        let sign = if self.cursor3_valid && self.cursor3_base == Some(base3) && self.cursor3.z < base3.z { -1.0 } else { 1.0 };
                        let p3 = cadcraft_geom::Vec3::new(base3.x, base3.y, base3.z + sign * dist);
                        return self.input(Input::Point3(p3));
                    }
                    if self.settings.orthomode && !self.camera().is_plan() {
                        if self.cursor3_valid && self.cursor3_base == Some(base3) {
                            // ORTHO follows the active UCS axes, not the world axes.
                            let ucs = self.ucs();
                            let screen = self.camera().project_point(self.cursor3);
                            let (pt, _, _) = if ucs.is_world() {
                                self.camera().closest_axis_3d_with_prev(screen, base3, None)
                            } else {
                                self.camera().closest_axis_3d_in_ucs(screen, base3, None, [ucs.x_axis, ucs.y_axis, ucs.z_axis])
                            };
                            let diff = pt - base3;
                            if diff.len() > 1e-6 {
                                let p3 = base3 + diff.normalized() * dist;
                                return self.input(Input::Point3(p3));
                            }
                        }
                        self.echo("Valid direction required to enter distance.");
                        return Ok(());
                    }
                    if self.cursor3_valid && self.cursor3_base == Some(base3) {
                        let diff = self.cursor3 - base3;
                        if diff.len() > 1e-9 {
                            let u = diff.normalized();
                            let p3 = base3 + u * dist;
                            return self.input(Input::Point3(p3));
                        }
                    }
                    // Non-interactive / headless fallback: strictly for headless non-UI, non-script tests
                    // in 2D plan view on World UCS ground Z=0 where s.cursor was directly assigned without an egui canvas.
                    if !self.is_interactive_ui
                        && !self.in_script
                        && self.camera().is_plan()
                        && self.ucs().is_world()
                        && base3.z.abs() < 1e-9
                        && self.cursor.is_finite()
                        && let Some(base2) = prompt.base
                    {
                        let mut c = self.cursor;
                        if self.settings.orthomode && !prompt.corner {
                            c = snap::iso::constrain(&self.drafting_settings(), base2, c);
                        }
                        let diff = c - base2;
                        if diff.len() > 1e-9 {
                            let dir = diff.normalized();
                            return self.input(Input::Point(base2 + dir * dist));
                        }
                    }
                    self.echo("Valid direction required to enter distance.");
                    return Ok(());
                }
                if let Some(base) = prompt.base {
                    if self.settings.zlock {
                        let sign = if self.cursor3.z >= self.last_point3.z { 1.0 } else { -1.0 };
                        let p3 = cadcraft_geom::Vec3::new(self.last_point3.x, self.last_point3.y, self.last_point3.z + sign * dist);
                        return self.input(Input::Point3(p3));
                    }
                    if self.settings.orthomode && !self.camera().is_plan() {
                        // ORTHO follows the active UCS axes, not the world axes.
                        let ucs = self.ucs();
                        let screen = self.camera().project_point(self.cursor3);
                        let (pt, _, delta) = if ucs.is_world() {
                            self.camera().closest_axis_3d_with_prev(screen, self.last_point3, None)
                        } else {
                            self.camera().closest_axis_3d_in_ucs(screen, self.last_point3, None, [ucs.x_axis, ucs.y_axis, ucs.z_axis])
                        };
                        let diff = pt - self.last_point3;
                        if diff.len() > 1e-6 {
                            let sign = if delta >= 0.0 { 1.0 } else { -1.0 };
                            let p3 = self.last_point3 + diff.normalized() * (dist * sign);
                            return self.input(Input::Point3(p3));
                        }
                    }
                    let mut c = self.cursor;
                    if self.settings.orthomode && !prompt.corner {
                        c = snap::iso::constrain(&self.drafting_settings(), base, c);
                    }
                    let dir = (c - base).normalized();
                    let dir = if dir == Vec2::ZERO { Vec2::X } else { dir };
                    return self.input(Input::Point(base + dir * dist));
                }
            }
        }
        self.input(Input::Text(tt.to_string()))
    }

    /// Whether a script is currently running.
    pub fn is_script_running(&self) -> bool {
        self.in_script
    }

    /// Whether there are remaining non-empty, non-comment lines in the running script.
    pub fn script_has_more_input(&self) -> bool {
        if let Some(runner) = &self.script_runner {
            runner.lines[runner.index..].iter().any(|l| !l.trim().is_empty() && !l.trim_start().starts_with(';'))
        } else {
            false
        }
    }

    /// Prepare a script for execution.
    pub fn start_script(&mut self, name: &str, text: &str) -> Result<()> {
        self.start_script_opts(name, text, false)
    }

    /// Prepare a script file for execution (checking for EOF pending commands).
    pub fn start_script_file(&mut self, name: &str, text: &str) -> Result<()> {
        self.start_script_opts(name, text, true)
    }

    fn start_script_opts(&mut self, name: &str, text: &str, check_eof_pending: bool) -> Result<()> {
        if self.in_script {
            return Err(EngineError::BadParams { cmd: "script".into(), msg: "a script is already running; nested scripts are not supported".into() });
        }
        let lines: Vec<String> = text.lines().map(|l| l.trim_end_matches(|c: char| c.is_whitespace() && c != ' ').to_string()).collect();
        self.in_script = true;
        self.script_runner = Some(ScriptExecution { name: name.to_string(), lines, index: 0, check_eof_pending });
        Ok(())
    }

    /// Execute one line of the active script.
    pub fn step_script(&mut self) -> ScriptStep {
        let Some(mut runner) = self.script_runner.take() else {
            self.in_script = false;
            return ScriptStep::Done { total: 0 };
        };

        if self.lisp_running() {
            let line = runner.index.min(runner.lines.len());
            let total = runner.lines.len();
            self.script_runner = Some(runner);
            return ScriptStep::Progress { line, total };
        }

        if let Some(Err(err)) = self.lisp_last.take() {
            let line_num = runner.index.min(runner.lines.len());
            let line_idx = line_num.saturating_sub(1);
            let total = runner.lines.len();
            let line_text = runner.lines.get(line_idx).cloned().unwrap_or_default();
            self.cancel();
            self.in_script = false;
            return ScriptStep::Error { line: line_num, total, line_text, error: format!("AutoLISP error: {err}") };
        }

        if runner.index >= runner.lines.len() {
            self.in_script = false;
            if runner.check_eof_pending
                && let Some(r) = &self.running
            {
                let cmd = r.id.clone();
                self.cancel();
                return ScriptStep::EofPending { line: runner.lines.len(), total: runner.lines.len(), command: cmd };
            }
            return ScriptStep::Done { total: runner.lines.len() };
        }

        let line_idx = runner.index;
        let line_num = line_idx + 1;
        let total = runner.lines.len();
        let line_text = runner.lines[line_idx].clone();
        runner.index += 1;

        if line_text.trim_start().starts_with(';') {
            if runner.index >= runner.lines.len() {
                self.in_script = false;
                if runner.check_eof_pending
                    && let Some(r) = &self.running
                {
                    let cmd = r.id.clone();
                    self.cancel();
                    return ScriptStep::EofPending { line: line_num, total, command: cmd };
                }
                return ScriptStep::Done { total };
            }
            self.script_runner = Some(runner);
            return ScriptStep::Progress { line: line_num, total };
        }

        self.script_runner = Some(runner.clone());
        let res = self.input_line(&line_text, true);
        if let Some(r) = self.script_runner.take() {
            runner = r;
        }

        match res {
            Ok(()) => {
                if self.lisp_running() {
                    self.script_runner = Some(runner);
                    return ScriptStep::Progress { line: line_num, total };
                }
                if runner.index >= runner.lines.len() {
                    self.in_script = false;
                    if runner.check_eof_pending
                        && let Some(r) = &self.running
                    {
                        let cmd = r.id.clone();
                        self.cancel();
                        return ScriptStep::EofPending { line: line_num, total, command: cmd };
                    }
                    return ScriptStep::Done { total };
                }
                self.script_runner = Some(runner);
                ScriptStep::Progress { line: line_num, total }
            }
            Err(e) => {
                self.cancel();
                self.in_script = false;
                ScriptStep::Error { line: line_num, total, line_text, error: e.to_string() }
            }
        }
    }

    /// Cancel the active script execution.
    pub fn cancel_script(&mut self) -> Option<ScriptStep> {
        if let Some(runner) = self.script_runner.take() {
            if self.lisp_running() {
                self.lisp_abort("Function cancelled");
            }
            self.cancel();
            self.in_script = false;
            let line = runner.index.min(runner.lines.len());
            let total = runner.lines.len();
            Some(ScriptStep::Cancelled { line, total })
        } else {
            self.in_script = false;
            None
        }
    }

    /// Run a script, as AutoCAD reads one: a space or a line end ends an input, and an empty
    /// input (two spaces in a row, a space at the end of a line, an empty line) is Enter. At
    /// free-text prompts spaces are part of the text. Lines starting with `;` are comments.
    ///
    /// A script cannot run a script: the SCRIPT command (or another `cmd {json}` call) inside a
    /// running one is refused, so two files that run each other cannot recurse until the stack dies.
    pub fn script(&mut self, text: &str) -> Result<()> {
        self.script_named("<script>", text)
    }

    /// Run a named script synchronously to completion or error.
    pub fn script_named(&mut self, name: &str, text: &str) -> Result<()> {
        self.start_script(name, text)?;
        while self.in_script {
            if self.lisp_busy() {
                self.lisp_tick();
            }
            match self.step_script() {
                ScriptStep::Progress { .. } => {}
                ScriptStep::Done { .. } => return Ok(()),
                ScriptStep::EofPending { line, command, .. } => {
                    return Err(EngineError::BadParams {
                        cmd: "script".into(),
                        msg: format!(
                            "Script '{name}' ended at EOF with command '{command}' awaiting input at line {line} (partial changes may have been applied)"
                        ),
                    });
                }
                ScriptStep::Error { line, line_text, error, .. } => {
                    return Err(EngineError::BadParams {
                        cmd: "script".into(),
                        msg: format!("Script '{name}' error at line {line}: '{line_text}' — {error} (partial changes may have been applied)"),
                    });
                }
                ScriptStep::Cancelled { line, .. } => {
                    return Err(EngineError::BadParams {
                        cmd: "script".into(),
                        msg: format!("Script '{name}' cancelled at line {line} (partial changes may have been applied)"),
                    });
                }
            }
        }
        Ok(())
    }

    /// Run a script file synchronously to completion, checking that interactive commands do not remain pending at EOF.
    pub fn script_file(&mut self, name: &str, text: &str) -> Result<()> {
        self.start_script_file(name, text)?;
        while self.in_script {
            if self.lisp_busy() {
                self.lisp_tick();
            }
            match self.step_script() {
                ScriptStep::Progress { .. } => {}
                ScriptStep::Done { .. } => return Ok(()),
                ScriptStep::EofPending { line, command, .. } => {
                    return Err(EngineError::BadParams {
                        cmd: "script".into(),
                        msg: format!(
                            "Script '{name}' ended at EOF with command '{command}' awaiting input at line {line} (partial changes may have been applied)"
                        ),
                    });
                }
                ScriptStep::Error { line, line_text, error, .. } => {
                    return Err(EngineError::BadParams {
                        cmd: "script".into(),
                        msg: format!("Script '{name}' error at line {line}: '{line_text}' — {error} (partial changes may have been applied)"),
                    });
                }
                ScriptStep::Cancelled { line, .. } => {
                    return Err(EngineError::BadParams {
                        cmd: "script".into(),
                        msg: format!("Script '{name}' cancelled at line {line} (partial changes may have been applied)"),
                    });
                }
            }
        }
        Ok(())
    }

    // ---------------- undo ----------------

    pub fn undo(&mut self) -> Result<Option<String>> {
        let st = self.state_mut()?;
        let Some(snap) = st.undo.pop() else { return Ok(None) };
        let cur = Snapshot { label: snap.label.clone(), doc: st.doc.clone(), selection: st.selection.clone() };
        st.doc = snap.doc;
        st.follow_layout(&cur.doc);
        st.selection = Vec::new();
        st.redo.push(cur);
        st.history.mark_last_undone();
        st.revision += 1;
        Ok(Some(snap.label))
    }
    pub fn redo(&mut self) -> Result<Option<String>> {
        let st = self.state_mut()?;
        let Some(snap) = st.redo.pop() else { return Ok(None) };
        let cur = Snapshot { label: snap.label.clone(), doc: st.doc.clone(), selection: st.selection.clone() };
        st.doc = snap.doc;
        st.follow_layout(&cur.doc);
        st.selection = Vec::new();
        st.undo.push(cur);
        st.history.mark_next_redone();
        st.revision += 1;
        Ok(Some(snap.label))
    }

    /// Depth of the real undo stack: snapshots available for undo right now.
    pub fn undo_depth(&self) -> usize {
        self.state().map(|st| st.undo.len()).unwrap_or(0)
    }

    /// Depth of the real redo stack: snapshots available for redo right now.
    pub fn redo_depth(&self) -> usize {
        self.state().map(|st| st.redo.len()).unwrap_or(0)
    }

    /// Navigate the real undo/redo stacks to the state just after operation `seq` (or just
    /// before it when `before` is true), reusing [`Session::undo`] and [`Session::redo`].
    ///
    /// Returns the number of steps taken. The navigation stops honestly when a stack runs out
    /// or when the next step would mark an operation loaded from a file, which has no snapshot
    /// in this session: the returned count is then smaller than the distance to the target, and
    /// the caller can report that the state is not reachable.
    pub fn goto_operation(&mut self, seq: u64, before: bool) -> Result<usize> {
        enum Dir {
            Back,
            Forward,
            Done,
            Blocked,
        }
        let mut steps = 0usize;
        loop {
            let dir = {
                let Ok(st) = self.state() else { return Ok(steps) };
                let entries = st.history.entries();
                let max_active = entries.iter().filter(|e| !e.undone && !e.is_ui_only).map(|e| e.seq).max();
                let back = max_active.is_some_and(|m| if before { m >= seq } else { m > seq });
                let fwd = entries.iter().any(|e| e.undone && !e.is_ui_only && if before { e.seq < seq } else { e.seq <= seq });
                if back {
                    // The entry the next undo would mark must be a session operation with a
                    // snapshot in the stack; file-loaded operations have none.
                    let next = max_active.unwrap_or(0);
                    if next <= st.history_file_seq_max || st.undo.is_empty() { Dir::Blocked } else { Dir::Back }
                } else if fwd {
                    let last_active = entries.iter().filter(|e| !e.undone && !e.is_ui_only).map(|e| e.seq).max().unwrap_or(0);
                    let next = entries.iter().filter(|e| e.undone && !e.is_ui_only && e.seq > last_active).map(|e| e.seq).min();
                    match next {
                        Some(n) if n <= st.history_file_seq_max || st.redo.is_empty() => Dir::Blocked,
                        Some(_) => Dir::Forward,
                        None => Dir::Done,
                    }
                } else {
                    Dir::Done
                }
            };
            match dir {
                Dir::Back => {
                    if self.undo()?.is_none() {
                        break;
                    }
                    steps += 1;
                }
                Dir::Forward => {
                    if self.redo()?.is_none() {
                        break;
                    }
                    steps += 1;
                }
                Dir::Done | Dir::Blocked => break,
            }
            if steps >= 100_000 {
                break; // hostile-input cap
            }
        }
        Ok(steps)
    }

    /// Read-only access to the active document's incremental operation history.
    pub fn history(&self) -> Option<&history::OperationHistory> {
        self.state().ok().map(|st| &st.history)
    }

    /// Mutable access to the active document's incremental operation history.
    pub fn history_mut(&mut self) -> Option<&mut history::OperationHistory> {
        self.state_mut().ok().map(|st| &mut st.history)
    }

    /// Record a UI-only marker (such as a workspace switch) in the active document's history.
    pub fn record_ui_marker(&mut self, cmd: impl Into<String>, summary: impl Into<String>) {
        if let Ok(st) = self.state_mut() {
            st.history.push(cmd, summary, Vec::new(), true, false, None);
        }
    }

    // ---------------- picking without a command ----------------

    /// Open a selection window with one corner at `corner`, for press-and-drag selection
    /// (AutoCAD's PICKDRAG = 2: a drag opens the window wherever it starts, even over an object;
    /// the next point, where the drag ends, closes it). Only while objects are being selected: no
    /// command running, or a command asking for objects. Returns whether a window was opened.
    pub fn begin_window(&mut self, corner: Vec2) -> bool {
        let during_command = self.running.is_some();
        if !self.settings.pickdrag || !corner.is_finite() || (during_command && !self.current_prompt().is_some_and(|p| p.accept.select)) {
            return false;
        }
        self.pending_window = Some(PendingWindow { corner, during_command, force_crossing: false });
        true
    }

    /// A click with no command running: pick/toggle objects or start a selection window.
    ///
    /// PICKADD on (the default): picks add to the selection and Shift removes. PICKADD off: each pick
    /// replaces the selection and Shift adds (Shift+pick on a selected object removes it).
    pub fn idle_click(&mut self, p: Vec2, shift: bool) -> Result<()> {
        let space = self.space();
        let pickadd = self.settings.pickadd;
        if let Some(pw) = self.pending_window.take() {
            let crossing = pw.force_crossing || p.x < pw.corner.x;
            let hs = select::select_window(self.doc()?, &space, Bounds2::new(pw.corner, p), crossing);
            let hs = cmd::groups::expand(self, hs);
            let mut sel = if pickadd || shift { self.selection() } else { Vec::new() };
            if shift && pickadd {
                sel.retain(|h| !hs.contains(h));
            } else {
                sel.extend(hs);
            }
            self.set_selection(sel);
            return Ok(());
        }
        let ap = self.pixel_size() * self.settings.pickbox.max(1.0) * 1.5;
        match select::pick(self.doc()?, &space, p, ap) {
            Some(h) => self.idle_pick(h, shift),
            None => self.pending_window = Some(PendingWindow { corner: p, during_command: false, force_crossing: false }),
        }
        Ok(())
    }

    /// An idle click that picked `h`, with [`Self::idle_click`]'s PICKADD and Shift rules.
    fn idle_pick(&mut self, h: Handle, shift: bool) {
        let pickadd = self.settings.pickadd;
        // With group selection the object's selectable groups come (or go) with it.
        let hs = cmd::groups::expand(self, vec![h]);
        let mut sel = if pickadd || shift { self.selection() } else { Vec::new() };
        let had = sel.contains(&h);
        if shift && (pickadd || had) {
            sel.retain(|x| !hs.contains(x));
        } else if !had {
            sel.extend(hs);
        }
        self.set_selection(sel);
    }

    /// Whether a click at `p` selects objects by picking: no command running, or a command at
    /// "Select objects" with no selection window or typed mode under way.
    pub fn click_picks(&self) -> bool {
        self.pending_window.is_none()
            && match self.running.as_ref() {
                None => self.lisp_prompt().is_none(),
                Some(r) => self.select_mode.is_none() && r.machine.prompt(self).accept.select,
            }
    }

    /// The objects under the pick box at `p` when selection cycling is on and more than one is
    /// there: what a click at `p` would choose between.
    fn cycling_hits(&self, p: Vec2) -> Vec<Handle> {
        if !self.settings.selection_cycling {
            return Vec::new();
        }
        let hs = self.pick_candidates(p);
        if hs.len() > 1 { hs } else { Vec::new() }
    }

    /// Every object under the pick box at `p`, nearest first, when a click there picks objects
    /// (empty otherwise): what Shift+Space steps the highlight through.
    pub fn pick_candidates(&self, p: Vec2) -> Vec<Handle> {
        if !self.click_picks() {
            return Vec::new();
        }
        let ap = self.pixel_size() * self.settings.pickbox.max(1.0) * 1.5;
        self.doc().map(|d| select::pick_all(d, &self.space(), p, ap)).unwrap_or_default()
    }

    /// Whether selection cycling marks `p` with its badge (SELECTIONCYCLING 1 or 2): overlapping
    /// objects a click there would choose between.
    pub fn cycling_badge(&self, p: Vec2) -> bool {
        self.settings.selection_cycling_display >= 1 && !self.cycling_hits(p).is_empty()
    }

    /// The objects a click at `p` lists to choose from (SELECTIONCYCLING 2), nearest first; empty
    /// when the click should pick as usual.
    pub fn cycling_candidates(&self, p: Vec2) -> Vec<Handle> {
        if self.settings.selection_cycling_display < 2 {
            return Vec::new();
        }
        self.cycling_hits(p)
    }

    /// Pick `h` from the selection cycling list, as a click on it alone would have: into the
    /// command at "Select objects", else into the selection (Shift as for [`Self::idle_click`]).
    pub fn pick_cycled(&mut self, h: Handle, shift: bool) -> Result<()> {
        // The list may be older than an undo or an erase.
        if self.doc()?.entity(h).is_none() {
            return Ok(());
        }
        if self.running.is_some() {
            let hs = cmd::groups::expand(self, vec![h]);
            return self.input(Input::Pick(hs));
        }
        self.idle_pick(h, shift);
        Ok(())
    }

    /// Remember the selection used by a command as "Previous".
    pub fn remember_selection(&mut self, sel: &[Handle]) {
        if let Ok(st) = self.state_mut() {
            st.previous_selection = sel.to_vec();
        }
    }

    // ---------------- views ----------------

    /// The limits of the space being edited: the sheet in paper space, else LIMMIN/LIMMAX.
    pub fn zoom_limits(&self) -> Result<Bounds2> {
        let d = self.doc()?;
        if let Space::Paper(name) = self.space()
            && let Some(sheet) = cadcraft_render::sheet(d, &name)
        {
            return Ok(sheet.bounds());
        }
        let lo = d.header.point("LIMMIN").map(|p| p.xy()).unwrap_or(Vec2::ZERO);
        let hi = d.header.point("LIMMAX").map(|p| p.xy()).unwrap_or(Vec2::new(12.0, 9.0));
        Ok(Bounds2::new(lo, hi))
    }

    /// Whether the view being zoomed looks at the model from somewhere other than above.
    pub(crate) fn view_is_3d(&self) -> bool {
        self.state().is_ok_and(|st| !st.camera.is_plan() && (!matches!(st.space, Space::Paper(_)) || st.mspace.is_some()))
    }

    /// Turn the 3D camera to the middle of `bounds` and zoom so that it fills the view.
    pub(crate) fn frame_3d(&mut self, bounds: cadcraft_doc::Bounds3) -> Result<()> {
        let (w, h) = self.viewport_px;
        let center = bounds.center();
        let st = self.state_mut()?;
        st.camera.target = center;
        let aspect = st.zoom_aspect(w / h.max(1.0));
        let mut u = (f64::INFINITY, f64::NEG_INFINITY);
        let mut v = u;
        for corner in bounds.corners() {
            let q = st.camera.project_point(corner);
            u = (u.0.min(q.x), u.1.max(q.x));
            v = (v.0.min(q.y), v.1.max(q.y));
        }
        let span_u = (u.1 - u.0).max(1e-6);
        let span_v = (v.1 - v.0).max(1e-6);
        let height = span_v.max(span_u / aspect.max(1e-6)) * 1.10;
        st.camera.height = height;
        st.set_zoom_frame(View { center: center.xy(), height });
        st.set_ref_height(height);
        Ok(())
    }

    pub fn zoom_extents(&mut self) -> Result<()> {
        let space = self.space();
        if self.view_is_3d() {
            let ext3 = self.doc()?.extents3(&space);
            if !ext3.is_empty() {
                return self.frame_3d(ext3);
            }
        }

        let ext = self.doc()?.extents(&space);
        let ext = if ext.is_empty() { self.zoom_limits()? } else { ext };
        let (w, h) = self.viewport_px;
        let st = self.state_mut()?;
        let aspect = st.zoom_aspect(w / h.max(1.0));
        let height = ext.height().max(ext.width() / aspect.max(1e-6)).max(1e-6) * 1.05;
        st.set_zoom_frame(View { center: ext.center(), height });
        st.set_ref_height(height);
        Ok(())
    }

    /// Zoom by `factor` (> 1 zooms in) keeping `about` fixed on screen.
    pub fn zoom_about(&mut self, factor: f64, about: Vec2) -> Result<()> {
        if !(factor.is_finite() && factor > 0.0) {
            return Ok(());
        }
        let st = self.state_mut()?;
        let v = st.view();
        let h = (v.height / factor).clamp(1e-9, 1e12);
        let k = h / v.height;
        let c = about + (v.center - about) * k;
        st.set_view_quiet(View { center: c, height: h });
        Ok(())
    }

    /// Zoom by `factor` (> 1 zooms in) keeping camera-plane offset `q` (in drawing units from target)
    /// fixed on screen.
    pub fn zoom_about_camera(&mut self, factor: f64, q: Vec2) -> Result<()> {
        if !(factor.is_finite() && factor > 0.0 && q.x.is_finite() && q.y.is_finite()) {
            return Ok(());
        }
        let st = self.state_mut()?;
        let v = st.view();
        let h = (v.height / factor).clamp(1e-9, 1e12);
        let effective_k = h / v.height;
        if matches!(st.space, Space::Paper(_)) && st.mspace.is_none() {
            let c = v.center + q * (1.0 - effective_k);
            st.set_view_quiet(View { center: c, height: h });
            return Ok(());
        }
        if st.camera.is_plan() {
            let c = v.center + q * (1.0 - effective_k);
            st.set_view_quiet(View { center: c, height: h });
            return Ok(());
        }
        let r = st.camera.right_dir();
        let u = st.camera.up_dir();
        let shift = r * (q.x * (1.0 - effective_k)) + u * (q.y * (1.0 - effective_k));
        st.camera.target += shift;
        st.camera.height = h;
        let center = cadcraft_geom::Vec2::new(st.camera.target.x, st.camera.target.y);
        st.set_view_quiet(View { center, height: h });
        Ok(())
    }

    /// Serializable summary for inspect/automation.
    pub fn summary(&self) -> Value {
        let docs: Vec<Value> = self
            .docs
            .iter()
            .enumerate()
            .map(|(i, d)| {
                serde_json::json!({
                    "index": i, "title": d.title, "path": d.path, "dirty": d.is_dirty(),
                    "entities": d.doc.entity_count(), "active": i == self.active, "revision": d.revision,
                    "blockEditor": d.block_editor(),
                })
            })
            .collect();
        serde_json::json!({
            "documents": docs,
            "prompt": self.prompt_text(),
            "running": self.running.as_ref().map(|r| r.id.clone()),
            "selection": self.selection().iter().map(|h| h.hex()).collect::<Vec<_>>(),
            "settings": self.drafting_settings(),
        })
    }
}

/// Typed text that is LISP: `(expression)` or `!variable`.
fn lisp_expression(t: &str) -> bool {
    let t = t.trim();
    t.starts_with('(') || (t.starts_with('!') && t.len() > 1)
}

/// The next command-line input in `rest` and what follows it: up to a space or tab, except that
/// a LISP expression runs to its closing parenthesis (spaces and quoted strings inside it).
fn next_token(rest: &str) -> (&str, Option<&str>) {
    let lead = rest.len() - rest.trim_start_matches('!').len();
    if rest.get(lead..).is_some_and(|r| r.starts_with('(')) {
        let (mut depth, mut in_str, mut escaped) = (0i32, false, false);
        for (i, c) in rest.char_indices().skip(lead) {
            if in_str {
                match (escaped, c) {
                    (true, _) => escaped = false,
                    (false, '\\') => escaped = true,
                    (false, '"') => in_str = false,
                    _ => {}
                }
                continue;
            }
            match c {
                '"' => in_str = true,
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        let end = i + 1;
                        // As after any input, a space ends it and a trailing one is Enter.
                        let more = rest.get(end..).filter(|m| !m.is_empty()).map(|m| m.strip_prefix([' ', '\t']).unwrap_or(m));
                        return (&rest[..end], more);
                    }
                }
                _ => {}
            }
        }
        // Unbalanced: all of it (the reader reports the error).
        return (rest, None);
    }
    if rest.starts_with('"') {
        let mut escaped = false;
        for (i, c) in rest.char_indices().skip(1) {
            if escaped {
                escaped = false;
                continue;
            }
            match c {
                '\\' => escaped = true,
                '"' => {
                    let end = i + 1;
                    let more = rest.get(end..).filter(|m| !m.is_empty()).map(|m| m.strip_prefix([' ', '\t']).unwrap_or(m));
                    return (&rest[..end], more);
                }
                _ => {}
            }
        }
        return (rest, None);
    }
    match rest.split_once([' ', '\t']) {
        Some((tok, more)) => (tok, Some(more)),
        None => (rest, None),
    }
}

/// Incremental execution state of a running script.
#[derive(Clone, Debug)]
pub struct ScriptExecution {
    pub name: String,
    pub lines: Vec<String>,
    pub index: usize,
    pub check_eof_pending: bool,
}

/// The result of executing one step of a script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptStep {
    /// Progress: executed line `line` (1-based) of `total`.
    Progress { line: usize, total: usize },
    /// Successfully finished all lines at EOF with no pending command.
    Done { total: usize },
    /// Reached EOF while an interactive command was still awaiting input.
    EofPending { line: usize, total: usize, command: String },
    /// Execution error at `line` (1-based).
    Error { line: usize, total: usize, line_text: String, error: String },
    /// Script was cancelled by the user.
    Cancelled { line: usize, total: usize },
}

/// Commands restricted in scripts (v1 security policy).
pub fn is_script_forbidden(name: &str) -> Option<&'static str> {
    let lower = name.trim_start_matches(['_', '.', '-']).to_ascii_lowercase();
    let dashed = cmd::resolve_alias(&name.trim_start_matches(['_', '.']).to_ascii_lowercase());
    let id = if cmd::find_command(&dashed).is_some() { dashed } else { cmd::resolve_alias(&lower) };
    match id.as_str() {
        "new" | "qnew" | "open" | "close" | "closeall" | "quit" | "exit" => Some("document lifecycle commands are not allowed in scripts"),
        "save" | "qsave" | "saveas" | "export" | "exportpdf" | "publish" | "wblock" => {
            Some("file-saving and export commands are not allowed in scripts")
        }
        "script" => Some("a script is already running; nested scripts are not supported"),
        "appload" => Some("loading external applications is not allowed in scripts"),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
