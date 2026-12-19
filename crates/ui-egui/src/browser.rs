//! Collapsible, virtualized Model Browser (`Navegador`) side panel with a hybrid organization:
//! three alternative views of the SAME document entities — by entity type, by layer, and by the
//! user's own folders — plus a name/type/handle search. None of the views duplicates or modifies
//! the drawing; folders are pure document organization (see `cadcraft_doc::FolderNode`).
//!
//! Rows are cached against the document identity and revision ([`RowCacheKey`]) and rebuilt only
//! when something relevant changes — never per frame. Rendering clones only the visible rows, so
//! drawings with 24,000 entities stay fluid. Selection stays bidirectional with the drawing, and
//! the visibility eye and inline rename of earlier phases are preserved.

use std::collections::HashSet;

use cadcraft_doc::{Drawing, EntityKind, Handle};
use egui::{Rect, Sense, pos2, vec2};
use serde::{Deserialize, Serialize};

use crate::CadApp;
use crate::icons::{self, Icon};
use crate::theme::Tokens;

const ROW_HEIGHT: f32 = 20.0;
const PANEL_DEFAULT_WIDTH: f32 = 230.0;
const PANEL_MIN_WIDTH: f32 = 160.0;
const PANEL_MAX_WIDTH: f32 = 360.0;

/// The browser's organization mode: three alternative views of the same entities.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BrowserMode {
    /// Automatic grouping by entity type (lines, circles, solids, texts, dimensions…).
    #[default]
    Type,
    /// Automatic grouping by the drawing's real layers.
    Layer,
    /// The user's own folders and subfolders, plus the Unclassified section.
    Folders,
}

/// Collapsible sections in the Model Browser tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BrowserSection {
    Document,
    Origin,
    UcsPlanes,
    Geometry2D,
    Profiles,
    SolidsBodies,
    Sketches,
}

/// Persistent configuration of the Model Browser, stored in `UiState` (host workspace file) so
/// it survives restarts. The legacy section booleans gate the type-mode categories; `mode`
/// selects the active view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BrowserState {
    #[serde(default = "default_true")]
    pub doc_expanded: bool,
    #[serde(default)]
    pub origin_expanded: bool,
    #[serde(default)]
    pub ucs_expanded: bool,
    #[serde(default = "default_true")]
    pub geom2d_expanded: bool,
    #[serde(default = "default_true")]
    pub profiles_expanded: bool,
    #[serde(default = "default_true")]
    pub solids_expanded: bool,
    #[serde(default = "default_true")]
    pub sketches_expanded: bool,
    /// The active organization mode.
    #[serde(default)]
    pub mode: BrowserMode,
}

fn default_true() -> bool {
    true
}

impl Default for BrowserState {
    fn default() -> Self {
        Self {
            doc_expanded: true,
            origin_expanded: false,
            ucs_expanded: false,
            geom2d_expanded: true,
            profiles_expanded: true,
            solids_expanded: true,
            sketches_expanded: true,
            mode: BrowserMode::Type,
        }
    }
}

impl BrowserState {
    pub fn is_expanded(&self, section: BrowserSection) -> bool {
        match section {
            BrowserSection::Document => self.doc_expanded,
            BrowserSection::Origin => self.origin_expanded,
            BrowserSection::UcsPlanes => self.ucs_expanded,
            BrowserSection::Geometry2D => self.geom2d_expanded,
            BrowserSection::Profiles => self.profiles_expanded,
            BrowserSection::SolidsBodies => self.solids_expanded,
            BrowserSection::Sketches => self.sketches_expanded,
        }
    }

    pub fn toggle(&mut self, section: BrowserSection) {
        let expanded = !self.is_expanded(section);
        self.set_expanded(section, expanded);
    }

    fn set_expanded(&mut self, section: BrowserSection, expanded: bool) {
        match section {
            BrowserSection::Document => self.doc_expanded = expanded,
            BrowserSection::Origin => self.origin_expanded = expanded,
            BrowserSection::UcsPlanes => self.ucs_expanded = expanded,
            BrowserSection::Geometry2D => self.geom2d_expanded = expanded,
            BrowserSection::Profiles => self.profiles_expanded = expanded,
            BrowserSection::SolidsBodies => self.solids_expanded = expanded,
            BrowserSection::Sketches => self.sketches_expanded = expanded,
        }
    }
}

/// The entity kinds the browser groups by, each with its own recognizable icon and a discrete
/// color of its own — deliberately NOT the entity's real color, so the tree reads as an
/// organization aid rather than a property editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KindTag {
    Line,
    Polyline,
    Polyline3d,
    Circle,
    Arc,
    Ellipse,
    Spline,
    Helix,
    Point,
    Ray,
    Text,
    Dimension,
    Leader,
    Hatch,
    Solid2d,
    Solid3d,
    Face3d,
    Region,
    Block,
    Table,
    Image,
    Other,
}

/// The legacy category a kind belongs to (its type-mode section).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category {
    Geometry2D,
    Profile,
    SolidBody,
    Sketch,
}

impl KindTag {
    fn category(self) -> Category {
        match self {
            KindTag::Region => Category::Profile,
            KindTag::Solid3d | KindTag::Face3d | KindTag::Polyline3d | KindTag::Helix => Category::SolidBody,
            KindTag::Block => Category::Sketch,
            _ => Category::Geometry2D,
        }
    }

    fn icon(self) -> Icon {
        match self {
            KindTag::Line => Icon::Line,
            KindTag::Polyline | KindTag::Polyline3d => Icon::Polyline,
            KindTag::Circle => Icon::Circle,
            KindTag::Arc => Icon::Arc,
            KindTag::Ellipse => Icon::Ellipse,
            KindTag::Spline | KindTag::Helix => Icon::Spline,
            KindTag::Point => Icon::Point,
            KindTag::Ray => Icon::Ray,
            KindTag::Text => Icon::Text,
            KindTag::Dimension => Icon::DimLinear,
            KindTag::Leader => Icon::MLeader,
            KindTag::Hatch => Icon::Hatch,
            KindTag::Solid2d => Icon::Rectangle,
            KindTag::Solid3d | KindTag::Face3d => Icon::Blocks,
            KindTag::Region => Icon::Region,
            KindTag::Block => Icon::Insert,
            KindTag::Table => Icon::Table,
            KindTag::Image | KindTag::Other => Icon::Plus,
        }
    }

    /// The group label (English source; translated at render time through the catalog).
    fn group_label(self) -> &'static str {
        match self {
            KindTag::Line => "Lines",
            KindTag::Polyline => "Polylines",
            KindTag::Polyline3d => "3D Polylines",
            KindTag::Circle => "Circles",
            KindTag::Arc => "Arcs",
            KindTag::Ellipse => "Ellipses",
            KindTag::Spline => "Splines",
            KindTag::Helix => "Helixes",
            KindTag::Point => "Points",
            KindTag::Ray => "Rays and Xlines",
            KindTag::Text => "Texts",
            KindTag::Dimension => "Dimensions",
            KindTag::Leader => "Leaders",
            KindTag::Hatch => "Hatches",
            KindTag::Solid2d => "2D Solids",
            KindTag::Solid3d => "3D Solids",
            KindTag::Face3d => "3D Faces",
            KindTag::Region => "Regions",
            KindTag::Block => "Block References",
            KindTag::Table => "Tables",
            KindTag::Image => "Images and Viewports",
            KindTag::Other => "Other",
        }
    }

    /// A discrete color per kind family — never the entity's own color.
    fn color(self, t: &Tokens) -> egui::Color32 {
        match self.category() {
            Category::Geometry2D => match self {
                KindTag::Text | KindTag::Dimension | KindTag::Leader => egui::Color32::from_rgb(0xd8, 0xa4, 0x4a),
                KindTag::Hatch | KindTag::Solid2d => egui::Color32::from_rgb(0x4a, 0xb8, 0xa8),
                KindTag::Table | KindTag::Image | KindTag::Other => t.text_dim,
                _ => t.icon,
            },
            Category::Profile => egui::Color32::from_rgb(0xa8, 0x8a, 0xd8),
            Category::SolidBody => egui::Color32::from_rgb(0x6a, 0x9f, 0xe8),
            Category::Sketch => egui::Color32::from_rgb(0x7a, 0xc0, 0x6a),
        }
    }
}

/// The browser's kind tag of an entity.
pub fn kind_tag(kind: &EntityKind) -> KindTag {
    match kind {
        EntityKind::Line(_) => KindTag::Line,
        EntityKind::LwPolyline(_) => KindTag::Polyline,
        EntityKind::Polyline3d(_) => KindTag::Polyline3d,
        EntityKind::Circle(_) => KindTag::Circle,
        EntityKind::Arc(_) => KindTag::Arc,
        EntityKind::Ellipse(_) => KindTag::Ellipse,
        EntityKind::Spline(_) => KindTag::Spline,
        EntityKind::Helix(_) => KindTag::Helix,
        EntityKind::Point(_) => KindTag::Point,
        EntityKind::Ray(_) | EntityKind::XLine(_) => KindTag::Ray,
        EntityKind::Text(_) | EntityKind::MText(_) | EntityKind::AttDef(_) => KindTag::Text,
        EntityKind::Dimension(_) | EntityKind::Tolerance(_) => KindTag::Dimension,
        EntityKind::Leader(_) | EntityKind::MLeader(_) | EntityKind::MLine(_) => KindTag::Leader,
        EntityKind::Hatch(_) => KindTag::Hatch,
        EntityKind::Solid(_) | EntityKind::Trace(_) => KindTag::Solid2d,
        EntityKind::Solid3d(_) => KindTag::Solid3d,
        EntityKind::Face3d(_) => KindTag::Face3d,
        EntityKind::Region(_) => KindTag::Region,
        EntityKind::Insert(_) => KindTag::Block,
        EntityKind::Table(_) => KindTag::Table,
        EntityKind::Image(_) | EntityKind::Viewport(_) | EntityKind::Wipeout(_) => KindTag::Image,
        EntityKind::Unknown(_) => KindTag::Other,
    }
}

/// A single flattened row in the virtualized Model Browser list.
#[derive(Clone, Debug, PartialEq)]
pub enum BrowserRow {
    /// A top-level section (document, origin, UCS/planes, and the type-mode categories).
    SectionHeader {
        section: BrowserSection,
        label: String,
        count: Option<usize>,
        expanded: bool,
        depth: u8,
    },
    StaticItem {
        label: String,
        depth: u8,
    },
    /// `visible` is the entity's own visibility property; `effective` is what the user actually
    /// sees (the entity can also be hidden by its layer being off or frozen).
    EntityItem {
        handle: Handle,
        label: String,
        selected: bool,
        visible: bool,
        effective: bool,
        depth: u8,
        tag: KindTag,
    },
    /// A kind group (type mode), a layer group (layer mode) or the Unclassified section
    /// (folder mode). `key` is the expansion key ("type:Line", "layer:Walls", "unclassified").
    GroupHeader {
        key: String,
        label: String,
        count: usize,
        expanded: bool,
        depth: u8,
        tag: Option<KindTag>,
        /// Layer mode: whether the layer is on and not frozen.
        layer_on: Option<bool>,
    },
    /// A user folder (folder mode). Drop target for entity drags.
    FolderItem {
        id: u64,
        label: String,
        count: usize,
        expanded: bool,
        depth: u8,
    },
}

/// What invalidates the browser's cached row list: the document identity (a tab position, a
/// revision or a handle set can be shared by different documents, so the cache key names the
/// document itself via its stable session `uid`), the revision (any create, modify, erase, undo
/// or redo bumps it), the selection (its marker is part of the rows), the mode, the expansion
/// state, the search text, and the document title.
#[derive(Clone, Debug, PartialEq)]
pub struct RowCacheKey {
    pub doc_uid: u64,
    pub revision: u64,
    pub selection: Vec<Handle>,
    pub mode: BrowserMode,
    pub expanded_sig: u64,
    pub search: String,
    pub doc_name: String,
}

/// A drag in progress: the handles being moved and the document the drag started in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserDrag {
    pub doc_uid: u64,
    pub handles: Vec<Handle>,
}

/// Runtime (non-persisted) browser state: the row cache, the inline renames, the expansion keys
/// of the dynamic groups, the search text and the drag in progress.
#[derive(Clone, Debug, Default)]
pub struct BrowserRuntime {
    pub cache: Option<(RowCacheKey, Vec<BrowserRow>)>,
    /// The entity being renamed; its row shows an inline text edit with `rename_buffer`.
    /// `renaming_doc` is the uid of the document the edit started in: a handle alone can collide
    /// between documents, so the edit only ever commits back to the document it was started in,
    /// and is cancelled the moment the active document changes.
    pub renaming: Option<Handle>,
    pub renaming_doc: u64,
    pub rename_buffer: String,
    /// Select-all bookkeeping for the inline rename: the existing name is selected exactly once,
    /// when the edit first gains focus, and never fights the user's cursor after.
    pub rename_selected: bool,
    /// The folder being renamed inline (folder mode), in the document `renaming_doc`.
    pub renaming_folder: Option<u64>,
    /// Expansion keys of the dynamic groups ("type:Line", "layer:Walls", "folder:3",
    /// "unclassified"). Absent means expanded (the default); a present key means collapsed.
    pub collapsed: HashSet<String>,
    /// The search text (name, type or handle); empty shows everything.
    pub search: String,
    /// The drag in progress (folder mode), with the document it started in.
    pub drag: Option<BrowserDrag>,
    /// How many times the row list has been rebuilt (test instrumentation: the count must not
    /// grow while only the mouse moves).
    pub rebuilds: u64,
}

impl BrowserRuntime {
    fn is_collapsed(&self, key: &str) -> bool {
        self.collapsed.contains(key)
    }
}

/// The display name of an entity: the user's object name when set, else the type with the stable
/// handle (`Line (#1a)`). Handles are the stable identifiers shared by the tree, the drawing and
/// the undo/redo history.
pub fn entity_label(entity: &cadcraft_doc::Entity) -> String {
    match &entity.common.name {
        Some(name) if !name.is_empty() => name.clone(),
        _ => format!("{} (#{})", entity.kind.type_name(), entity.handle.0),
    }
}

/// The legacy category sections in canonical order.
const CATEGORIES: [(BrowserSection, Category); 4] = [
    (BrowserSection::Geometry2D, Category::Geometry2D),
    (BrowserSection::Profiles, Category::Profile),
    (BrowserSection::SolidsBodies, Category::SolidBody),
    (BrowserSection::Sketches, Category::Sketch),
];

fn category_label(category: Category) -> &'static str {
    match category {
        Category::Geometry2D => "2D Geometry",
        Category::Profile => "Profiles",
        Category::SolidBody => "Solids / Bodies",
        Category::Sketch => "Sketches",
    }
}

/// The kind groups of a category, in canonical display order.
fn category_kinds(category: Category) -> &'static [KindTag] {
    match category {
        Category::Geometry2D => &[
            KindTag::Line,
            KindTag::Polyline,
            KindTag::Circle,
            KindTag::Arc,
            KindTag::Ellipse,
            KindTag::Spline,
            KindTag::Point,
            KindTag::Ray,
            KindTag::Text,
            KindTag::Dimension,
            KindTag::Leader,
            KindTag::Hatch,
            KindTag::Solid2d,
            KindTag::Table,
            KindTag::Image,
            KindTag::Other,
        ],
        Category::Profile => &[KindTag::Region],
        Category::SolidBody => &[KindTag::Solid3d, KindTag::Face3d, KindTag::Polyline3d, KindTag::Helix],
        Category::Sketch => &[KindTag::Block],
    }
}

/// Does the entity match the search text (name, type name or handle hex, case-insensitive)?
fn matches_search(entity: &cadcraft_doc::Entity, label: &str, search: &str) -> bool {
    if search.is_empty() {
        return true;
    }
    let q = search.to_lowercase();
    label.to_lowercase().contains(&q)
        || entity.kind.type_name().to_lowercase().contains(&q)
        || entity.handle.hex().to_lowercase().contains(&q)
        || format!("#{}", entity.handle.0).contains(&q)
}

/// The expansion signature: a stable hash of everything that can change which rows exist.
fn expanded_signature(state: &BrowserState, rt: &BrowserRuntime) -> u64 {
    let mut keys: Vec<&String> = rt.collapsed.iter().collect();
    keys.sort();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    mix(u64::from(state.doc_expanded)
        | (u64::from(state.origin_expanded) << 1)
        | (u64::from(state.ucs_expanded) << 2)
        | (u64::from(state.geom2d_expanded) << 3)
        | (u64::from(state.profiles_expanded) << 4)
        | (u64::from(state.solids_expanded) << 5)
        | (u64::from(state.sketches_expanded) << 6));
    for k in keys {
        for b in k.as_bytes() {
            mix(u64::from(*b));
        }
        mix(0xff);
    }
    h
}

/// One partitioned entity, shared by all three views (alternative views of the same entities).
struct Item {
    handle: Handle,
    label: String,
    tag: KindTag,
    layer: String,
    visible: bool,
    effective: bool,
    selected: bool,
}

/// Build the flattened list of visible rows for virtualized rendering, with explicit view state.
pub fn build_rows_view(doc: &Drawing, doc_name: &str, selection: &[Handle], state: &BrowserState, rt: &BrowserRuntime) -> Vec<BrowserRow> {
    let selected_set: HashSet<Handle> = selection.iter().copied().collect();
    let searching = !rt.search.is_empty();

    // Partition the model entities once; every mode reuses this partition.
    let mut items: Vec<Item> = Vec::with_capacity(doc.model.len());
    for entity in doc.model.iter() {
        let label = entity_label(entity);
        if !matches_search(entity, &label, &rt.search) {
            continue;
        }
        // What the user actually sees: the entity's own visibility AND its layer being on and
        // not frozen (the eye's click still toggles only this entity's own property).
        let effective = entity.common.visible && doc.layer(&entity.common.layer).is_none_or(|l| l.on && !l.frozen);
        items.push(Item {
            handle: entity.handle,
            label,
            tag: kind_tag(&entity.kind),
            layer: entity.common.layer.clone(),
            visible: entity.common.visible,
            effective,
            selected: selected_set.contains(&entity.handle),
        });
    }

    fn entity_row(it: &Item, depth: u8) -> BrowserRow {
        BrowserRow::EntityItem {
            handle: it.handle,
            label: it.label.clone(),
            selected: it.selected,
            visible: it.visible,
            effective: it.effective,
            depth,
            tag: it.tag,
        }
    }

    let mut rows: Vec<BrowserRow> = Vec::with_capacity(16 + items.len());
    rows.push(BrowserRow::SectionHeader {
        section: BrowserSection::Document,
        label: doc_name.to_string(),
        count: None,
        expanded: state.doc_expanded,
        depth: 0,
    });
    if !state.doc_expanded {
        return rows;
    }

    // Origin and UCS/Planes stay available in every mode.
    rows.push(BrowserRow::SectionHeader {
        section: BrowserSection::Origin,
        label: "Origin".to_string(),
        count: None,
        expanded: state.origin_expanded,
        depth: 1,
    });
    if state.origin_expanded {
        for axis in ["X Axis", "Y Axis", "Z Axis"] {
            rows.push(BrowserRow::StaticItem { label: axis.to_string(), depth: 2 });
        }
    }
    rows.push(BrowserRow::SectionHeader {
        section: BrowserSection::UcsPlanes,
        label: "UCS / Planes".to_string(),
        count: None,
        expanded: state.ucs_expanded,
        depth: 1,
    });
    if state.ucs_expanded {
        for plane in ["XY Plane", "XZ Plane", "YZ Plane"] {
            rows.push(BrowserRow::StaticItem { label: plane.to_string(), depth: 2 });
        }
    }

    match state.mode {
        BrowserMode::Type => {
            for (section, category) in CATEGORIES {
                let cat_items: Vec<&Item> = items.iter().filter(|it| it.tag.category() == category).collect();
                // Empty categories stay hidden, as before.
                if cat_items.is_empty() {
                    continue;
                }
                let expanded = state.is_expanded(section);
                rows.push(BrowserRow::SectionHeader {
                    section,
                    label: category_label(category).to_string(),
                    count: Some(cat_items.len()),
                    expanded,
                    depth: 1,
                });
                if !expanded {
                    continue;
                }
                for tag in category_kinds(category) {
                    let group: Vec<&Item> = cat_items.iter().filter(|it| it.tag == *tag).copied().collect();
                    if group.is_empty() {
                        continue;
                    }
                    let key = format!("type:{tag:?}");
                    // During a search the matching rows show expanded, so results are visible.
                    let group_expanded = searching || !rt.is_collapsed(&key);
                    rows.push(BrowserRow::GroupHeader {
                        key,
                        label: crate::i18n::t(tag.group_label()).to_string(),
                        count: group.len(),
                        expanded: group_expanded,
                        depth: 2,
                        tag: Some(*tag),
                        layer_on: None,
                    });
                    if group_expanded {
                        for it in group {
                            rows.push(entity_row(it, 3));
                        }
                    }
                }
            }
        }
        BrowserMode::Layer => {
            // Group by the drawing's real layers, in the layer table's order, then any layer
            // name only present on entities.
            let mut order: Vec<String> = doc.layers.iter().map(|l| l.name.clone()).collect();
            for it in &items {
                if !order.iter().any(|n| n.eq_ignore_ascii_case(&it.layer)) {
                    order.push(it.layer.clone());
                }
            }
            for name in order {
                let group: Vec<&Item> = items.iter().filter(|it| it.layer.eq_ignore_ascii_case(&name)).collect();
                if group.is_empty() {
                    continue;
                }
                let key = format!("layer:{name}");
                let expanded = searching || !rt.is_collapsed(&key);
                let layer_on = doc.layer(&name).map(|l| l.on && !l.frozen);
                rows.push(BrowserRow::GroupHeader { key, label: name, count: group.len(), expanded, depth: 1, tag: None, layer_on });
                if expanded {
                    for it in group {
                        rows.push(entity_row(it, 2));
                    }
                }
            }
        }
        BrowserMode::Folders => {
            // Which handles are assigned to some folder (an entity belongs to at most one).
            let assigned: HashSet<Handle> = doc.folders.iter().flat_map(|f| f.entities.iter().copied()).collect();
            let existing: HashSet<Handle> = items.iter().map(|it| it.handle).collect();
            let by_handle: std::collections::HashMap<Handle, &Item> = items.iter().map(|it| (it.handle, it)).collect();

            fn folder_rows(
                rows: &mut Vec<BrowserRow>,
                doc: &Drawing,
                folder_id: u64,
                depth: u8,
                rt: &BrowserRuntime,
                by_handle: &std::collections::HashMap<Handle, &Item>,
                existing: &HashSet<Handle>,
                searching: bool,
            ) {
                let Some(folder) = doc.folders.iter().find(|f| f.id == folder_id) else { return };
                let key = format!("folder:{folder_id}");
                let live: Vec<&Item> = folder.entities.iter().filter(|h| existing.contains(h)).filter_map(|h| by_handle.get(h).copied()).collect();
                let children: Vec<&cadcraft_doc::FolderNode> = doc.folders.iter().filter(|f| f.parent == Some(folder_id)).collect();
                if live.is_empty() && children.is_empty() && searching {
                    return;
                }
                let expanded = searching || !rt.is_collapsed(&key);
                rows.push(BrowserRow::FolderItem { id: folder_id, label: folder.name.clone(), count: live.len(), expanded, depth });
                if !expanded {
                    return;
                }
                for it in live {
                    rows.push(entity_row(it, depth + 1));
                }
                for child in children {
                    folder_rows(rows, doc, child.id, depth + 1, rt, by_handle, existing, searching);
                }
            }

            for folder in doc.folders.iter().filter(|f| f.parent.is_none()) {
                folder_rows(&mut rows, doc, folder.id, 1, rt, &by_handle, &existing, searching);
            }

            // The Unclassified section: entities no folder claims.
            let unclassified: Vec<&Item> = items.iter().filter(|it| !assigned.contains(&it.handle)).collect();
            if !unclassified.is_empty() {
                let expanded = searching || !rt.is_collapsed("unclassified");
                rows.push(BrowserRow::GroupHeader {
                    key: "unclassified".to_string(),
                    label: crate::tl!("Unclassified").to_string(),
                    count: unclassified.len(),
                    expanded,
                    depth: 1,
                    tag: None,
                    layer_on: None,
                });
                if expanded {
                    for it in unclassified {
                        rows.push(entity_row(it, 2));
                    }
                }
            }
        }
    }

    rows
}

/// Build the flattened list of visible rows with the default view (type mode, default expansion,
/// no search). Kept for callers that want the plain tree.
pub fn build_rows(doc: &Drawing, doc_name: &str, selection: &[Handle], state: &BrowserState) -> Vec<BrowserRow> {
    build_rows_view(doc, doc_name, selection, state, &BrowserRuntime::default())
}

/// Apply a click on an entity row to `Session::selection`.
pub fn apply_entity_click(selection: &mut Vec<Handle>, handle: Handle, multi_select: bool) {
    if multi_select {
        if let Some(pos) = selection.iter().position(|&h| h == handle) {
            selection.remove(pos);
        } else {
            selection.push(handle);
        }
    } else {
        selection.clear();
        selection.push(handle);
    }
}

/// Toggle the expansion of a dynamic group key (runtime state).
fn toggle_key(rt: &mut BrowserRuntime, key: &str) {
    if !rt.collapsed.remove(key) {
        rt.collapsed.insert(key.to_string());
    }
}

/// The folder context-menu actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FolderAction {
    Delete,
    AssignSelection,
}

/// Render the collapsible Model Browser side panel. The row list is cached against the document
/// identity and revision ([`RowCacheKey`]) and rebuilt only when something relevant changes —
/// never per frame. Rendering clones only the visible rows, never the whole list.
pub fn show(app: &mut CadApp, ui: &mut egui::Ui) {
    if !app.ui.show_model_browser {
        return;
    }

    let t = Tokens::get();
    let response = egui::Panel::left("cc_model_browser")
        .resizable(true)
        .default_size(if app.ui.model_browser_width > 0.0 { app.ui.model_browser_width } else { PANEL_DEFAULT_WIDTH })
        .size_range(PANEL_MIN_WIDTH..=PANEL_MAX_WIDTH)
        .frame(egui::Frame::NONE.fill(t.panel).inner_margin(egui::Margin::symmetric(6, 6)))
        .show(ui, |ui| {
            // Title row: name, new-folder button (folder mode) and hide button.
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(crate::tl!("Navegador")).strong().color(t.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text(crate::tl!("Hide Model Browser")).clicked() {
                        // Persist the user's choice: entering the modeling workspace later keeps
                        // it closed until it is opened again (View ▸ 3D Object Browser).
                        app.ui.show_model_browser = false;
                        app.ui.model_browser_hidden_by_user = true;
                    }
                    if app.ui.model_browser.mode == BrowserMode::Folders && ui.small_button("+").on_hover_text(crate::tl!("New folder")).clicked() {
                        let r = app.run("browser.folder.new", serde_json::json!({ "name": crate::tl!("New folder") }));
                        if let Ok(v) = r
                            && let Some(id) = v.get("id").and_then(serde_json::Value::as_u64)
                        {
                            // Start renaming the new folder inline so it can be named at once.
                            app.browser.renaming_folder = Some(id);
                            app.browser.rename_buffer = crate::tl!("New folder").to_string();
                            app.browser.rename_selected = false;
                            app.browser.renaming = None;
                            app.browser.renaming_doc = app.session.docs.get(app.session.active).map_or(0, |d| d.uid);
                        }
                    }
                });
            });
            // Mode selector: three alternative views of the same entities.
            ui.horizontal(|ui| {
                for (mode, label) in [
                    (BrowserMode::Type, crate::tl!("By type")),
                    (BrowserMode::Layer, crate::tl!("By layer")),
                    (BrowserMode::Folders, crate::tl!("Folders")),
                ] {
                    if ui.selectable_label(app.ui.model_browser.mode == mode, label).clicked() {
                        app.ui.model_browser.mode = mode;
                        app.browser.renaming = None;
                        app.browser.renaming_folder = None;
                        app.browser.drag = None;
                    }
                }
            });
            // Search by name, type or handle.
            ui.horizontal(|ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut app.browser.search)
                        .hint_text(crate::tl!("Search…"))
                        .desired_width(f32::INFINITY)
                        .font(egui::FontId::proportional(11.5)),
                );
                if resp.changed() {
                    app.browser.renaming = None;
                    app.browser.renaming_folder = None;
                }
            });
            ui.separator();

            // The active document's stable identity: a pending rename belongs to one document
            // only; opening, closing or switching documents cancels it before it can touch
            // another drawing, even if a handle happens to collide.
            let Some(doc_state) = app.session.docs.get(app.session.active) else {
                app.browser.renaming = None;
                app.browser.renaming_folder = None;
                app.browser.rename_buffer.clear();
                app.browser.cache = None;
                app.browser.drag = None;
                return;
            };
            let doc_uid = doc_state.uid;
            if (app.browser.renaming.is_some() || app.browser.renaming_folder.is_some()) && app.browser.renaming_doc != doc_uid {
                app.browser.renaming = None;
                app.browser.renaming_folder = None;
                app.browser.rename_buffer.clear();
            }
            if app.browser.drag.as_ref().is_some_and(|d| d.doc_uid != doc_uid) {
                app.browser.drag = None;
            }

            // Cached rows: rebuilt only when something relevant changed (see `RowCacheKey`).
            // The comparison reads the cached key without cloning the selection or the rows.
            let sig = expanded_signature(&app.ui.model_browser, &app.browser);
            let needs_rebuild = app.browser.cache.as_ref().is_none_or(|(k, _)| {
                k.doc_uid != doc_uid
                    || k.revision != doc_state.revision
                    || k.mode != app.ui.model_browser.mode
                    || k.expanded_sig != sig
                    || k.search != app.browser.search
                    || k.doc_name != doc_state.title
                    || k.selection != doc_state.selection.as_slice()
            });
            if needs_rebuild {
                let key = RowCacheKey {
                    doc_uid,
                    revision: doc_state.revision,
                    selection: doc_state.selection.clone(),
                    mode: app.ui.model_browser.mode,
                    expanded_sig: sig,
                    search: app.browser.search.clone(),
                    doc_name: doc_state.title.clone(),
                };
                let rows = build_rows_view(doc_state.drawing(), &key.doc_name, &key.selection, &app.ui.model_browser, &app.browser);
                app.browser.rebuilds += 1;
                app.browser.cache = Some((key, rows));
            }
            let total_rows = app.browser.cache.as_ref().map_or(0, |(_, rows)| rows.len());
            let mode = app.ui.model_browser.mode;

            let mut toggle_section: Option<BrowserSection> = None;
            let mut toggle_group: Option<String> = None;
            let mut clicked_entity: Option<(Handle, bool)> = None;
            let mut locate_entity: Option<Handle> = None;
            let mut toggle_visible: Option<(Handle, bool)> = None;
            let mut start_rename: Option<Handle> = None;
            let mut commit_rename: Option<Handle> = None;
            let mut start_folder_rename: Option<u64> = None;
            let mut commit_folder_rename: Option<u64> = None;
            let mut folder_action: Option<(u64, FolderAction)> = None;
            let mut new_subfolder: Option<u64> = None;
            let mut drop_target: Option<Option<u64>> = None;
            let mut select_folder: Option<u64> = None;
            let multi_select = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
            let dragging = app.browser.drag.is_some();
            let pointer_released = ui.input(|i| i.pointer.any_released());
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) && dragging {
                app.browser.drag = None;
            }

            egui::ScrollArea::vertical().id_salt("cc_model_browser_scroll").auto_shrink([false, false]).show_rows(
                ui,
                ROW_HEIGHT,
                total_rows,
                |ui, row_range| {
                    for idx in row_range {
                        // One row at a time, cloned only if visible: with 24,000 entities the
                        // per-frame cost stays proportional to the viewport, not the document.
                        let Some(row) = app.browser.cache.as_ref().and_then(|(_, rows)| rows.get(idx)).cloned() else { continue };
                        let indent = match &row {
                            BrowserRow::SectionHeader { depth, .. }
                            | BrowserRow::StaticItem { depth, .. }
                            | BrowserRow::EntityItem { depth, .. }
                            | BrowserRow::GroupHeader { depth, .. }
                            | BrowserRow::FolderItem { depth, .. } => f32::from(*depth) * 12.0,
                        };

                        let desired = vec2(ui.available_width().max(120.0), ROW_HEIGHT);
                        let folder_mode = mode == BrowserMode::Folders;
                        let sense = if folder_mode { Sense::click_and_drag() } else { Sense::click() };
                        let (rect, resp) = ui.allocate_exact_size(desired, sense);
                        let is_selected = matches!(&row, BrowserRow::EntityItem { selected: true, .. });

                        // Drop-target highlight while dragging over a folder or Unclassified.
                        let is_drop_target = dragging
                            && resp.hovered()
                            && match &row {
                                BrowserRow::FolderItem { .. } => true,
                                BrowserRow::GroupHeader { key, .. } => key == "unclassified",
                                _ => false,
                            };
                        if is_drop_target {
                            ui.painter().rect_filled(rect, 3.0, t.accent.gamma_multiply(0.35));
                        } else if is_selected {
                            ui.painter().rect_filled(rect, 3.0, t.accent.gamma_multiply(0.28));
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 3.0, t.control_hover.gamma_multiply(0.45));
                        }

                        // The label yields the right edge to the eye and pencil controls; long
                        // names are ellipsized and the full name is the tooltip, so labels never
                        // overlap the controls.
                        let text_max = rect.right() - 40.0;
                        let text_pos = egui::pos2(rect.left() + 4.0 + indent, rect.center().y);
                        match &row {
                            BrowserRow::SectionHeader { section, label, count, expanded, .. } => {
                                let arrow = if *expanded { "▾" } else { "▸" };
                                let text = match count {
                                    Some(n) => format!("{arrow} {label} ({n})"),
                                    None => format!("{arrow} {label}"),
                                };
                                let text = ellipsized(ui, &text, text_max - text_pos.x);
                                ui.painter().text(text_pos, egui::Align2::LEFT_CENTER, &text, egui::FontId::proportional(12.0), t.text);
                                if resp.clicked() {
                                    toggle_section = Some(*section);
                                }
                                resp.widget_info(|| {
                                    egui::WidgetInfo::labeled(egui::WidgetType::CollapsingHeader, true, crate::i18n::t(label).to_string())
                                });
                                resp.on_hover_text(crate::i18n::t(label).to_string());
                            }
                            BrowserRow::StaticItem { label, .. } => {
                                ui.painter().text(text_pos, egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(11.5), t.text_dim);
                            }
                            BrowserRow::GroupHeader { key, label, count, expanded, tag, layer_on, .. } => {
                                let arrow = if *expanded { "▾" } else { "▸" };
                                let text = ellipsized(ui, &format!("{arrow} {label} ({count})"), text_max - text_pos.x - 18.0);
                                // Group icon: the kind's icon, or the layer's state icon.
                                let icon_rect = Rect::from_min_size(pos2(text_pos.x, rect.center().y - 6.0), vec2(12.0, 12.0));
                                let (icon, color) = match (tag, layer_on) {
                                    (Some(tag), _) => (tag.icon(), tag.color(&t)),
                                    (None, Some(true)) => (Icon::Bulb, t.icon),
                                    (None, Some(false)) => (Icon::BulbOff, t.text_dim),
                                    (None, None) => (Icon::Blocks, t.icon),
                                };
                                icons::paint(ui.painter(), icon_rect, icon, false);
                                ui.painter().text(
                                    egui::pos2(text_pos.x + 16.0, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    &text,
                                    egui::FontId::proportional(11.5),
                                    color,
                                );
                                if resp.clicked() {
                                    toggle_group = Some(key.clone());
                                }
                                resp.widget_info(|| {
                                    egui::WidgetInfo::labeled(egui::WidgetType::CollapsingHeader, true, crate::i18n::t(label).to_string())
                                });
                                // Folder-mode context menu on Unclassified: move the selection
                                // here without dragging, or create a folder.
                                if folder_mode && key == "unclassified" {
                                    resp.context_menu(|ui| {
                                        if ui.button(crate::tl!("Move selected objects here")).clicked() {
                                            folder_action = Some((0, FolderAction::AssignSelection));
                                            ui.close();
                                        }
                                        if ui.button(crate::tl!("New folder")).clicked() {
                                            new_subfolder = Some(0);
                                            ui.close();
                                        }
                                    });
                                }
                                resp.on_hover_text(crate::i18n::t(label).to_string());
                                if is_drop_target && pointer_released {
                                    drop_target = Some(None);
                                }
                            }
                            BrowserRow::FolderItem { id, label, count, expanded, .. } => {
                                let renamed = app.browser.renaming_folder == Some(*id) && app.browser.renaming_doc == doc_uid;
                                if renamed {
                                    // Inline folder rename: same commit rules as entity renames.
                                    let edit_id = ui.id().with(("browser_folder_rename_edit", *id));
                                    let edit = ui.put(
                                        rect,
                                        egui::TextEdit::singleline(&mut app.browser.rename_buffer)
                                            .id(edit_id)
                                            .desired_width(rect.width() - 12.0)
                                            .font(egui::FontId::proportional(11.5)),
                                    );
                                    if edit.has_focus() && !app.browser.rename_selected {
                                        select_all(&app.browser.rename_buffer, ui, edit_id);
                                        app.browser.rename_selected = true;
                                    }
                                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                                    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
                                    if escape {
                                        app.browser.renaming_folder = None;
                                        app.browser.rename_buffer.clear();
                                    } else if edit.lost_focus() && (enter || !enter) {
                                        // Enter confirms; focus loss elsewhere commits as well.
                                        commit_folder_rename = Some(*id);
                                    }
                                } else {
                                    let arrow = if *expanded { "▾" } else { "▸" };
                                    let text = ellipsized(ui, &format!("{arrow} {label} ({count})"), text_max - text_pos.x - 18.0);
                                    let icon_rect = Rect::from_min_size(pos2(text_pos.x, rect.center().y - 6.0), vec2(12.0, 12.0));
                                    icons::paint(ui.painter(), icon_rect, if *expanded { Icon::ChevronDown } else { Icon::ChevronRight }, false);
                                    ui.painter().text(
                                        egui::pos2(text_pos.x + 16.0, rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        &text,
                                        egui::FontId::proportional(11.5),
                                        t.text,
                                    );
                                    if resp.clicked() {
                                        toggle_group = Some(format!("folder:{id}"));
                                    }
                                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::CollapsingHeader, true, label.clone()));
                                    // Context menu: subfolders, rename, delete, select, and moving
                                    // the current selection here without dragging.
                                    let fid = *id;
                                    resp.context_menu(|ui| {
                                        if ui.button(crate::tl!("New subfolder")).clicked() {
                                            new_subfolder = Some(fid);
                                            ui.close();
                                        }
                                        if ui.button(crate::tl!("Rename folder")).clicked() {
                                            start_folder_rename = Some(fid);
                                            ui.close();
                                        }
                                        if ui.button(crate::tl!("Select objects")).clicked() {
                                            select_folder = Some(fid);
                                            ui.close();
                                        }
                                        if ui.button(crate::tl!("Move selected objects here")).clicked() {
                                            folder_action = Some((fid, FolderAction::AssignSelection));
                                            ui.close();
                                        }
                                        if ui.button(crate::tl!("Delete folder")).clicked() {
                                            folder_action = Some((fid, FolderAction::Delete));
                                            ui.close();
                                        }
                                    });
                                    resp.clone().on_hover_text(label.clone());
                                    if is_drop_target && pointer_released {
                                        drop_target = Some(Some(*id));
                                    }
                                }
                            }
                            BrowserRow::EntityItem { handle, label, selected, visible, effective, tag, .. } => {
                                // Accessible label: screen readers and tests find rows by name.
                                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, *selected, label.clone()));
                                if app.browser.renaming == Some(*handle) && app.browser.renaming_doc == doc_uid {
                                    // Inline rename: Enter commits before any focus-loss discard,
                                    // Escape cancels, and the existing name starts out selected
                                    // so typing replaces it.
                                    let edit_id = ui.id().with(("browser_rename_edit", *handle));
                                    let edit = ui.put(
                                        rect,
                                        egui::TextEdit::singleline(&mut app.browser.rename_buffer)
                                            .id(edit_id)
                                            .desired_width(rect.width() - 12.0)
                                            .font(egui::FontId::proportional(11.5)),
                                    );
                                    if edit.has_focus() && !app.browser.rename_selected {
                                        select_all(&app.browser.rename_buffer, ui, edit_id);
                                        app.browser.rename_selected = true;
                                    }
                                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                                    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
                                    if escape {
                                        app.browser.renaming = None;
                                        app.browser.rename_buffer.clear();
                                    } else if edit.lost_focus() && enter {
                                        // Enter confirms even in the frame the focus is lost.
                                        commit_rename = Some(*handle);
                                    } else if edit.lost_focus() {
                                        // Focus lost without Enter (click elsewhere): commit the
                                        // buffer, exactly like pressing Enter would.
                                        commit_rename = Some(*handle);
                                    }
                                } else {
                                    // The kind icon with its discrete color, then the label.
                                    let icon_rect = Rect::from_min_size(pos2(text_pos.x, rect.center().y - 6.0), vec2(12.0, 12.0));
                                    icons::paint(ui.painter(), icon_rect, tag.icon(), !*effective);
                                    let shown = ellipsized(ui, label, text_max - text_pos.x - 16.0);
                                    ui.painter().text(
                                        egui::pos2(text_pos.x + 16.0, rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        &shown,
                                        egui::FontId::proportional(11.5),
                                        if *selected {
                                            t.text
                                        } else if *effective {
                                            t.text_dim
                                        } else {
                                            t.text_dim.gamma_multiply(0.55)
                                        },
                                    );
                                    if resp.clicked() {
                                        clicked_entity = Some((*handle, multi_select));
                                    }
                                    if resp.double_clicked() {
                                        locate_entity = Some(*handle);
                                    }
                                    if resp.secondary_clicked() {
                                        start_rename = Some(*handle);
                                    }
                                    let resp = resp.on_hover_text(label.clone());
                                    // Drag source (folder mode): dragging a selected entity moves
                                    // the whole selection; dragging an unselected one moves it.
                                    if folder_mode && resp.drag_started() {
                                        let selection = app.session.selection();
                                        let handles = if selection.contains(handle) { selection } else { vec![*handle] };
                                        app.browser.drag = Some(BrowserDrag { doc_uid, handles });
                                    }
                                    // Visibility eye (right edge) and rename pencil next to it.
                                    // The icon shows the *effective* visibility and distinguishes
                                    // why — off because the object itself is hidden, or off
                                    // because its layer is off/frozen. The click only ever
                                    // toggles this entity's own property.
                                    let eye = Rect::from_min_size(pos2(rect.right() - 34.0, rect.center().y - 7.0), vec2(14.0, 14.0));
                                    let eye_resp = ui.interact(eye, ui.id().with(("browser_eye", *handle)), Sense::click());
                                    let eye_tip = if !*visible {
                                        crate::tl!("Hidden (this object)")
                                    } else if !*effective {
                                        crate::tl!("Hidden by its layer")
                                    } else {
                                        crate::tl!("Visible")
                                    };
                                    icons::paint(ui.painter(), eye, if *effective { Icon::Bulb } else { Icon::BulbOff }, !*visible && *effective);
                                    eye_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, eye_tip.to_string()));
                                    if eye_resp.clicked() {
                                        toggle_visible = Some((*handle, !*visible));
                                    }
                                    eye_resp.on_hover_text(eye_tip);
                                    let pen = Rect::from_min_size(pos2(rect.right() - 18.0, rect.center().y - 7.0), vec2(14.0, 14.0));
                                    let pen_resp = ui.interact(pen, ui.id().with(("browser_rename", *handle)), Sense::click());
                                    icons::paint(ui.painter(), pen, Icon::Text, false);
                                    let rename_tip = crate::tl!("Rename");
                                    pen_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, rename_tip.to_string()));
                                    if pen_resp.clicked() {
                                        start_rename = Some(*handle);
                                    }
                                    pen_resp.on_hover_text(rename_tip);
                                }
                            }
                        }
                    }
                },
            );

            if let Some(section) = toggle_section {
                app.ui.model_browser.toggle(section);
            }
            if let Some(key) = toggle_group {
                toggle_key(&mut app.browser, &key);
            }
            if let Some((handle, multi)) = clicked_entity {
                let mut selection = app.session.selection();
                apply_entity_click(&mut selection, handle, multi);
                app.session.set_selection(selection);
            }
            if let Some(handle) = locate_entity {
                let _ = app.run("zoom.object", serde_json::json!({ "handles": [handle.hex()] }));
            }
            if let Some((handle, visible)) = toggle_visible {
                let _ = app.run("properties.set", serde_json::json!({ "handles": [handle.hex()], "visible": visible }));
            }
            if let Some(handle) = start_rename {
                if app.browser.renaming == Some(handle) {
                    // Right-click on a renaming row: commit what is in the buffer.
                    commit_rename = Some(handle);
                } else if app.browser.renaming.is_none() && app.browser.renaming_folder.is_none() {
                    // Only one inline edit at a time; a right-click elsewhere commits first.
                    app.browser.rename_buffer =
                        app.session.doc().ok().and_then(|d| d.model.iter().find(|e| e.handle == handle)).map(|e| entity_label(e)).unwrap_or_default();
                    app.browser.renaming = Some(handle);
                    app.browser.renaming_doc = doc_uid;
                    app.browser.rename_selected = false;
                }
            }
            if let Some(handle) = commit_rename {
                // The edit only ever lands in the document it started in; it names exactly this
                // entity, never the rest of a multi-selection.
                if app.browser.renaming == Some(handle) && app.browser.renaming_doc == doc_uid {
                    let name = app.browser.rename_buffer.trim().to_string();
                    let _ = app.run("properties.set", serde_json::json!({ "handles": [handle.hex()], "name": name }));
                }
                app.browser.renaming = None;
                app.browser.rename_buffer.clear();
                app.browser.rename_selected = false;
            }

            // Folder actions (folder mode).
            if let Some(parent) = new_subfolder {
                let name = crate::tl!("New folder").to_string();
                let params = if parent == 0 { serde_json::json!({ "name": name }) } else { serde_json::json!({ "name": name, "parent": parent }) };
                if let Ok(v) = app.run("browser.folder.new", params)
                    && let Some(id) = v.get("id").and_then(serde_json::Value::as_u64)
                {
                    app.browser.renaming_folder = Some(id);
                    app.browser.rename_buffer = crate::tl!("New folder").to_string();
                    app.browser.rename_selected = false;
                    app.browser.renaming = None;
                    app.browser.renaming_doc = doc_uid;
                    // Expand the parent so the new subfolder is visible.
                    if parent != 0 {
                        app.browser.collapsed.remove(&format!("folder:{parent}"));
                    }
                }
            }
            if let Some(id) = start_folder_rename {
                app.browser.rename_buffer =
                    app.session.doc().ok().and_then(|d| d.folders.iter().find(|f| f.id == id)).map(|f| f.name.clone()).unwrap_or_default();
                app.browser.renaming_folder = Some(id);
                app.browser.renaming_doc = doc_uid;
                app.browser.rename_selected = false;
                app.browser.renaming = None;
            }
            if let Some(id) = commit_folder_rename {
                if app.browser.renaming_folder == Some(id) && app.browser.renaming_doc == doc_uid {
                    let name = app.browser.rename_buffer.trim().to_string();
                    let _ = app.run("browser.folder.rename", serde_json::json!({ "id": id, "name": name }));
                }
                app.browser.renaming_folder = None;
                app.browser.rename_buffer.clear();
                app.browser.rename_selected = false;
            }
            if let Some((id, action)) = folder_action {
                match action {
                    FolderAction::Delete => {
                        let _ = app.run("browser.folder.delete", serde_json::json!({ "id": id }));
                    }
                    FolderAction::AssignSelection => {
                        // Move the current selection into the folder (or to Unclassified when
                        // id == 0) without dragging; only entities that still exist are sent.
                        let selection = app.session.selection();
                        let existing: Vec<String> = app
                            .session
                            .doc()
                            .map(|d| selection.iter().filter(|h| d.model.get(**h).is_some()).map(|h| h.hex()).collect())
                            .unwrap_or_default();
                        if !existing.is_empty() {
                            let folder = if id == 0 { serde_json::Value::Null } else { serde_json::json!(id) };
                            let _ = app.run("browser.folder.assign", serde_json::json!({ "folder": folder, "handles": existing }));
                        }
                    }
                }
            }
            if let Some(id) = select_folder {
                // Select the folder's objects that still exist.
                let handles: Vec<Handle> = app
                    .session
                    .doc()
                    .map(|d| {
                        d.folders
                            .iter()
                            .find(|f| f.id == id)
                            .map(|f| f.entities.iter().copied().filter(|h| d.model.get(*h).is_some()).collect())
                            .unwrap_or_default()
                    })
                    .unwrap_or_default();
                app.session.set_selection(handles);
            }
            // Drop: assign the dragged handles to the target folder (or Unclassified), only in
            // the document the drag started in. A release outside any target cancels the drag.
            if pointer_released && app.browser.drag.is_some() {
                if let Some(target) = drop_target
                    && let Some(drag) = app.browser.drag.clone()
                    && drag.doc_uid == doc_uid
                {
                    let existing: Vec<String> = app
                        .session
                        .doc()
                        .map(|d| drag.handles.iter().filter(|h| d.model.get(**h).is_some()).map(|h| h.hex()).collect())
                        .unwrap_or_default();
                    if !existing.is_empty() {
                        let folder = match target {
                            Some(id) => serde_json::json!(id),
                            None => serde_json::Value::Null,
                        };
                        let _ = app.run("browser.folder.assign", serde_json::json!({ "folder": folder, "handles": existing }));
                    }
                }
                app.browser.drag = None;
            }
        });
    // Persist the panel width the user chose (the panel state itself lives only in egui memory).
    let width = response.response.rect.width();
    if (app.ui.model_browser_width - width).abs() > 0.5 {
        app.ui.model_browser_width = width;
    }
}

/// `text` truncated to `max_width` with an ellipsis, measured with the painter's fonts. Only
/// called for the visible rows whose text overflows, never for the whole document.
fn ellipsized(ui: &egui::Ui, text: &str, max_width: f32) -> String {
    if max_width <= 0.0 {
        return "…".to_string();
    }
    let font = egui::FontId::proportional(11.5);
    let fits = |s: &str| ui.painter().layout_no_wrap(s.to_string(), font.clone(), egui::Color32::WHITE).size().x <= max_width;
    if fits(text) {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while chars.len() > 1 {
        chars.truncate(chars.len() - 1);
        let candidate: String = chars.iter().collect::<String>() + "…";
        if fits(&candidate) {
            return candidate;
        }
    }
    "…".to_string()
}

/// Select the whole rename buffer in the edit: typing replaces the existing name.
fn select_all(buffer: &str, ui: &egui::Ui, id: egui::Id) {
    if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) {
        let end = buffer.chars().count();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(end))));
        egui::TextEdit::store_state(ui.ctx(), id, st);
    }
}
