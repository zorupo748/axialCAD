//! Turning solids into printable meshes, shared by the STL and 3MF exports.
//!
//! Each solid is meshed and checked on its own: two good solids that touch are not a bad mesh.
//! How solids meet is asked of the kernel, and decides what may be written without asking.

use std::collections::HashMap;

use cadcraft_brep::kernel::{self, Contact, EvaluatedSolid};
use cadcraft_brep::threemf;
use cadcraft_brep::{MIN_SAFE_MESH_TOLERANCE, TriangleMesh};
use cadcraft_doc::{Drawing, EntityKind, Handle};
use serde_json::{Value, json};

use super::{Result, bad};
use crate::units::InsUnitInfo;

/// Distance under which two solids count as touching, in millimetres.
const TOUCH_GAP_MM: f64 = 1e-5;
/// Vertices closer than this (millimetres) are one vertex of a mesh.
pub(super) const MERGE_TOL_MM: f64 = 1e-5;
/// Pairs listed in a message or a reply; the count covers all of them.
const MAX_LISTED: usize = 20;

/// Largest difference between the vertices of two copies of one part, in millimetres.
const COPY_TOL_MM: f64 = 1e-4;

/// The file formats a printer's software reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    Stl,
    ThreeMf,
}

impl Format {
    pub(super) fn extension(self) -> &'static str {
        match self {
            Format::Stl => "stl",
            Format::ThreeMf => "3mf",
        }
    }
}

/// How closely curved surfaces are followed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Quality {
    Draft,
    #[default]
    Normal,
    Fine,
}

impl Quality {
    pub(super) fn parse(text: &str) -> Option<Quality> {
        match text.trim().to_ascii_lowercase().as_str() {
            "draft" => Some(Quality::Draft),
            "normal" => Some(Quality::Normal),
            "fine" => Some(Quality::Fine),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Quality::Draft => "draft",
            Quality::Normal => "normal",
            Quality::Fine => "fine",
        }
    }

    /// Largest distance between the surface and the mesh, in millimetres.
    pub(super) fn linear_mm(self) -> f64 {
        match self {
            Quality::Draft => 0.2,
            Quality::Normal => 0.05,
            Quality::Fine => 0.01,
        }
    }

    /// Largest angle between neighbouring facets' chords, in radians. This is what keeps a small
    /// hole round: its chord error is tiny however few sides it has.
    pub(super) fn angle(self) -> f64 {
        match self {
            Quality::Draft => 0.4,
            Quality::Normal => 0.2,
            Quality::Fine => 0.1,
        }
    }
}

/// What to do with several solids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// One file with the solids as they are.
    Together,
    /// A real boolean union.
    Merge,
    /// One file for each solid.
    Separate,
}

impl Mode {
    pub(super) fn parse(text: &str) -> Option<Mode> {
        match text.trim().to_ascii_lowercase().as_str() {
            "together" => Some(Mode::Together),
            "merge" => Some(Mode::Merge),
            "separate" => Some(Mode::Separate),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Mode::Together => "together",
            Mode::Merge => "merge",
            Mode::Separate => "separate",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Options {
    pub unit: InsUnitInfo,
    /// Chordal deflection, in drawing units.
    pub linear: f64,
    /// Angular deflection, in radians.
    pub angle: f64,
    pub quality: Quality,
    /// `None`: together, unless solids meet — then the caller has to say.
    pub mode: Option<Mode>,
    pub drop_to_bed: bool,
}

/// The printing options of a command's parameters. `linear` already holds the tolerance asked
/// for, if any.
pub(super) fn options(p: &Value, unit: InsUnitInfo, cmd: &'static str) -> Result<Options> {
    let quality = match p.get("quality").filter(|v| !v.is_null()) {
        None => Quality::Normal,
        Some(v) => v.as_str().and_then(Quality::parse).ok_or_else(|| bad(cmd, "`quality` must be \"draft\", \"normal\" or \"fine\""))?,
    };
    let mode = match p.get("mode").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => Some(v.as_str().and_then(Mode::parse).ok_or_else(|| bad(cmd, "`mode` must be \"together\", \"merge\" or \"separate\""))?),
    };
    let positive = |key: &str| -> Result<Option<f64>> {
        match p.get(key).filter(|v| !v.is_null()) {
            None => Ok(None),
            Some(v) => {
                v.as_f64().filter(|x| x.is_finite() && *x > 0.0).map(Some).ok_or_else(|| bad(cmd, format!("`{key}` must be positive and finite")))
            }
        }
    };
    let linear = match (positive("tolerance_mm")?, positive("tolerance")?) {
        (Some(mm), _) => mm / unit.mm_per_unit,
        (None, Some(units)) => units,
        (None, None) => quality.linear_mm() / unit.mm_per_unit,
    };
    Ok(Options {
        unit,
        linear: linear.max(MIN_SAFE_MESH_TOLERANCE),
        angle: quality.angle(),
        quality,
        mode,
        drop_to_bed: p.get("drop_to_bed").and_then(Value::as_bool).unwrap_or(true),
    })
}

/// One solid of the drawing, evaluated.
pub(super) struct Part {
    pub handle: Handle,
    pub name: String,
    /// Its colour, unless it is the drafting black-or-white that says nothing about the part.
    pub color: Option<[u8; 3]>,
    solid: EvaluatedSolid,
}

/// One mesh to be written: a solid, or the union of all of them. In millimetres.
pub(super) struct Piece {
    pub handle: Handle,
    pub name: String,
    pub color: Option<[u8; 3]>,
    pub mesh: TriangleMesh,
    pub volume_mm3: f64,
}

pub(super) struct Meeting {
    pub a: Handle,
    pub b: Handle,
    pub overlapping: bool,
}

impl Meeting {
    fn describe(&self) -> String {
        format!("{} and {} {}", self.a.hex(), self.b.hex(), if self.overlapping { "overlap" } else { "touch" })
    }
}

/// Everything an export writes.
pub(super) struct Job {
    pub pieces: Vec<Piece>,
    pub meetings: Vec<Meeting>,
    pub mode: Mode,
    solids: usize,
    /// Volume of the material, overlaps counted once; `None` when the kernel can't tell.
    volume_mm3: Option<f64>,
    /// How far the pieces were raised to stand on Z = 0, in millimetres.
    raised_mm: f64,
}

/// Evaluate the solids `handles` name.
pub(super) fn parts(doc: &Drawing, handles: &[Handle], cmd: &'static str) -> Result<Vec<Part>> {
    handles
        .iter()
        .map(|&h| {
            let ent = doc.entity(h).ok_or_else(|| bad(cmd, format!("entity {} not found", h.hex())))?;
            let EntityKind::Solid3d(solid) = &ent.kind else { return Err(bad(cmd, format!("entity {} is not a 3D Solid", h.hex()))) };
            let solid = kernel::evaluate(&solid.recipe).map_err(|e| bad(cmd, format!("solid {} evaluation failed: {e}", h.hex())))?;
            let layer = doc.layer(&ent.common.layer).map_or(cadcraft_color::Color::WHITE, |l| l.color);
            let rgb = ent.common.color.resolve(layer, cadcraft_color::Color::WHITE);
            let color = (rgb != cadcraft_color::aci_rgb(7)).then_some([rgb.0, rgb.1, rgb.2]);
            let name = if ent.common.layer == "0" { format!("Solid {}", h.hex()) } else { format!("{} {}", ent.common.layer, h.hex()) };
            Ok(Part { handle: h, name, color, solid })
        })
        .collect()
}

/// Which parts touch or overlap.
pub(super) fn meetings(parts: &[Part], unit: InsUnitInfo, cmd: &'static str) -> Result<Vec<Meeting>> {
    let gap = TOUCH_GAP_MM / unit.mm_per_unit;
    let mut found = Vec::new();
    for (i, a) in parts.iter().enumerate() {
        for b in parts.iter().skip(i.saturating_add(1)) {
            let contact = kernel::contact(&a.solid, &b.solid, gap)
                .map_err(|e| bad(cmd, format!("could not compare solids {} and {}: {e}", a.handle.hex(), b.handle.hex())))?;
            if contact != Contact::Apart {
                found.push(Meeting { a: a.handle, b: b.handle, overlapping: contact == Contact::Overlapping });
            }
        }
    }
    Ok(found)
}

fn describe_all(meetings: &[Meeting]) -> String {
    let mut text = meetings.iter().take(MAX_LISTED).map(Meeting::describe).collect::<Vec<_>>().join("; ");
    if meetings.len() > MAX_LISTED {
        text.push_str(&format!("; and {} more", meetings.len().saturating_sub(MAX_LISTED)));
    }
    text
}

/// Scale a mesh from drawing units to millimetres and check it is closed and outward.
fn checked(mesh: &TriangleMesh, unit: InsUnitInfo, what: &str, cmd: &'static str) -> Result<TriangleMesh> {
    let mm = mesh.scaled(unit.mm_per_unit).map_err(|e| bad(cmd, format!("{what} scaling failed: {e}")))?;
    mm.validate_for_stl(MERGE_TOL_MM).map_err(|e| bad(cmd, format!("{what} mesh invalid: {e}")))?;
    Ok(mm)
}

/// The union of all the parts, in drawing units.
fn union(parts: &[Part], o: &Options) -> std::result::Result<TriangleMesh, cadcraft_brep::BrepError> {
    let solids: Vec<&EvaluatedSolid> = parts.iter().map(|p| &p.solid).collect();
    kernel::union_mesh(&solids, o.linear, o.angle).map(|(mesh, _)| mesh)
}

/// Lower or raise `pieces` together so that their lowest point is at Z = 0; returns the move.
fn stand_on_bed(pieces: &mut [Piece]) -> f64 {
    let lowest = pieces.iter().flat_map(|p| &p.mesh.positions).map(|v| v.z).fold(f64::INFINITY, f64::min);
    if !lowest.is_finite() {
        return 0.0;
    }
    for v in pieces.iter_mut().flat_map(|p| p.mesh.positions.iter_mut()) {
        v.z -= lowest;
    }
    -lowest
}

/// Mesh the solids `handles` name as `o` asks.
pub(super) fn job(doc: &Drawing, handles: &[Handle], o: &Options, cmd: &'static str) -> Result<Job> {
    let parts = parts(doc, handles, cmd)?;
    let meetings = meetings(&parts, o.unit, cmd)?;
    let mode = match o.mode {
        Some(mode) => mode,
        None if meetings.is_empty() => Mode::Together,
        None => {
            return Err(bad(
                cmd,
                format!(
                    "some solids meet ({}). Choose `mode`: \"merge\" unites them into one (recommended), \"separate\" writes one \
                     file for each, \"together\" writes them as they are in one file",
                    describe_all(&meetings)
                ),
            ));
        }
    };
    let mut pieces = Vec::new();
    match mode {
        Mode::Merge => {
            let Some(first) = parts.first() else { return Err(bad(cmd, "no solids to export")) };
            let mesh = union(&parts, o).map_err(|e| bad(cmd, format!("the union failed: {e}")))?;
            let mesh = checked(&mesh, o.unit, "merged", cmd).map_err(|e| {
                bad(
                    cmd,
                    format!(
                        "the solids can't be merged into a printable one ({e}). Solids that meet only along an edge or at a \
                         point stay that way: make them overlap, or choose `mode` \"separate\""
                    ),
                )
            })?;
            let volume_mm3 = mesh.signed_volume();
            pieces.push(Piece { handle: first.handle, name: first.name.clone(), color: first.color, mesh, volume_mm3 });
        }
        Mode::Together | Mode::Separate => {
            for part in &parts {
                let what = format!("solid {}", part.handle.hex());
                let mesh = part.solid.mesh_with(o.linear, o.angle).map_err(|e| bad(cmd, format!("{what} triangulation failed: {e}")))?;
                let mesh = checked(&mesh, o.unit, &what, cmd)?;
                let volume_mm3 = mesh.signed_volume();
                pieces.push(Piece { handle: part.handle, name: part.name.clone(), color: part.color, mesh, volume_mm3 });
            }
        }
    }
    let volume_mm3 = if mode != Mode::Merge && meetings.iter().any(|m| m.overlapping) {
        union(&parts, o).ok().and_then(|m| m.scaled(o.unit.mm_per_unit).ok()).map(|m| m.signed_volume())
    } else {
        Some(pieces.iter().map(|p| p.volume_mm3).sum())
    };
    let raised_mm = match (o.drop_to_bed, mode) {
        (false, _) => 0.0,
        // Each file is a print of its own.
        (true, Mode::Separate) => {
            let mut last = 0.0;
            for piece in &mut pieces {
                last = stand_on_bed(std::slice::from_mut(piece));
            }
            last
        }
        (true, _) => stand_on_bed(&mut pieces),
    };
    Ok(Job { pieces, meetings, mode, solids: parts.len(), volume_mm3, raised_mm })
}

impl Job {
    pub(super) fn triangles(&self) -> usize {
        self.pieces.iter().map(|p| p.mesh.triangles.len()).sum()
    }

    /// Smallest box around the written meshes, in millimetres.
    pub(super) fn bounds(&self) -> ([f64; 3], [f64; 3]) {
        let (mut min, mut max) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for v in self.pieces.iter().flat_map(|p| &p.mesh.positions) {
            for ((low, high), c) in min.iter_mut().zip(max.iter_mut()).zip([v.x, v.y, v.z]) {
                *low = low.min(c);
                *high = high.max(c);
            }
        }
        (min, max)
    }

    /// What the reply says about the job, whatever the format.
    pub(super) fn report(&self, o: &Options) -> Value {
        let (min, max) = self.bounds();
        let size: Vec<f64> = min.iter().zip(max).map(|(a, b)| b - a).collect();
        let meetings: Vec<Value> = self
            .meetings
            .iter()
            .take(MAX_LISTED)
            .map(|m| json!({"a": m.a.hex(), "b": m.b.hex(), "kind": if m.overlapping { "overlap" } else { "touch" }}))
            .collect();
        let mut out = json!({
            "status": "ok",
            "solids_count": self.solids,
            "triangles_count": self.triangles(),
            "mode": self.mode.name(),
            "quality": o.quality.name(),
            "unit": o.unit.name,
            "insunits": o.unit.code,
            "mm_per_unit": o.unit.mm_per_unit,
            "model_tolerance": o.linear,
            "angle_tolerance": o.angle,
            "volume_mm3": self.volume_mm3,
            "bbox_mm": {"min": min, "max": max},
            "size_mm": size,
            "raised_mm": self.raised_mm,
            // Every mesh written passed the check, or there is no reply.
            "topology": {"open_edges": 0, "non_manifold_edges": 0, "degenerate_faces": 0, "consistent_orientation": true},
        });
        if let Some(m) = out.as_object_mut()
            && !self.meetings.is_empty()
        {
            m.insert("contacts".into(), json!(meetings));
            if self.mode == Mode::Together {
                m.insert("warning".into(), json!(format!("written as they are although some solids meet: {}", describe_all(&self.meetings))));
            }
        }
        out
    }

    /// The files to write: one in all, or one for each piece when separate.
    pub(super) fn files(&self, format: Format, cmd: &'static str) -> Result<Vec<(Handle, Vec<u8>)>> {
        match format {
            Format::Stl => self.stl(cmd),
            Format::ThreeMf => self.threemf(cmd),
        }
    }

    fn threemf(&self, cmd: &'static str) -> Result<Vec<(Handle, Vec<u8>)>> {
        let mut objects = Vec::with_capacity(self.pieces.len());
        for piece in &self.pieces {
            objects.push((piece.handle, object(piece, cmd)?));
        }
        let failed = |e| bad(cmd, format!("failed writing the 3MF file: {e}"));
        if self.mode == Mode::Separate {
            return objects.into_iter().map(|(h, o)| Ok((h, threemf::write(&[o]).map_err(failed)?))).collect();
        }
        let first = self.pieces.first().map(|p| p.handle).ok_or_else(|| bad(cmd, "no solids to export"))?;
        // Equal parts are one object placed several times, not the same mesh over again.
        let mut distinct: Vec<threemf::Object> = Vec::new();
        for (_, copy) in objects {
            match distinct.iter_mut().find(|o| same_shape(o, &copy)) {
                Some(original) => original.placements.extend(copy.placements),
                None => distinct.push(copy),
            }
        }
        Ok(vec![(first, threemf::write(&distinct).map_err(failed)?)])
    }

    /// The binary STL files: one in all, or one for each piece when separate.
    fn stl(&self, cmd: &'static str) -> Result<Vec<(Handle, Vec<u8>)>> {
        let failed = |e| bad(cmd, format!("failed serializing binary STL: {e}"));
        if self.mode == Mode::Separate {
            return self.pieces.iter().map(|p| Ok((p.handle, p.mesh.to_stl_binary_bytes().map_err(failed)?))).collect();
        }
        let mut all = TriangleMesh::default();
        for piece in &self.pieces {
            let base = all.positions.len();
            all.positions.extend_from_slice(&piece.mesh.positions);
            all.normals.extend_from_slice(&piece.mesh.normals);
            all.triangles.extend(piece.mesh.triangles.iter().map(|t| t.map(|i| i.saturating_add(base))));
        }
        let first = self.pieces.first().map(|p| p.handle).ok_or_else(|| bad(cmd, "no solids to export"))?;
        Ok(vec![(first, all.to_stl_binary_bytes().map_err(failed)?)])
    }
}

fn same_shape(a: &threemf::Object, b: &threemf::Object) -> bool {
    a.color == b.color
        && a.triangles == b.triangles
        && a.vertices.len() == b.vertices.len()
        && a.vertices.iter().zip(&b.vertices).all(|(p, q)| p.iter().zip(q).all(|(x, y)| (x - y).abs() <= COPY_TOL_MM))
}

/// A piece as an indexed 3MF object: its vertices from the corner of its box, placed there.
fn object(piece: &Piece, cmd: &'static str) -> Result<threemf::Object> {
    let low = piece.mesh.positions.iter().fold([f64::INFINITY; 3], |m, v| [m[0].min(v.x), m[1].min(v.y), m[2].min(v.z)]);
    let (vertices, triangles) =
        weld(&piece.mesh, low).ok_or_else(|| bad(cmd, format!("solid {} can't be written as a closed indexed mesh", piece.handle.hex())))?;
    Ok(threemf::Object { name: piece.name.clone(), color: piece.color, vertices, triangles, placements: vec![low] })
}

type Welded = (Vec<[f64; 3]>, Vec<[u32; 3]>);

/// Join the vertices of `mesh` that are one point, measured from `origin`. `None` when the
/// result is not a closed, consistently wound surface.
fn weld(mesh: &TriangleMesh, origin: [f64; 3]) -> Option<Welded> {
    // Grid cells of the merge distance: a point's twin is in its cell or a neighbouring one.
    let cell = |p: [f64; 3]| p.map(|c| (c / MERGE_TOL_MM).floor() as i64);
    let mut grid: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
    let mut vertices: Vec<[f64; 3]> = Vec::new();
    let mut index = Vec::with_capacity(mesh.positions.len());
    for v in &mesh.positions {
        let p = [v.x - origin[0], v.y - origin[1], v.z - origin[2]];
        let [cx, cy, cz] = cell(p);
        let near =
            |i: &u32| vertices.get(usize::try_from(*i).ok()?).filter(|q| q.iter().zip(p).all(|(a, b)| (a - b).abs() <= MERGE_TOL_MM)).map(|_| *i);
        let mut found = None;
        'search: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let key = [cx.saturating_add(dx), cy.saturating_add(dy), cz.saturating_add(dz)];
                    if let Some(i) = grid.get(&key).and_then(|in_cell| in_cell.iter().find_map(near)) {
                        found = Some(i);
                        break 'search;
                    }
                }
            }
        }
        let i = match found {
            Some(i) => i,
            None => {
                let i = u32::try_from(vertices.len()).ok()?;
                vertices.push(p);
                grid.entry([cx, cy, cz]).or_default().push(i);
                i
            }
        };
        index.push(i);
    }
    let mut triangles = Vec::with_capacity(mesh.triangles.len());
    // Closed and consistently wound: every edge is walked once each way.
    let mut edges: HashMap<(u32, u32), i64> = HashMap::new();
    for t in &mesh.triangles {
        let [a, b, c] = t.map(|i| index.get(i).copied());
        let (a, b, c) = (a?, b?, c?);
        if a == b || b == c || c == a {
            continue;
        }
        for (u, v) in [(a, b), (b, c), (c, a)] {
            let (key, way) = if u < v { ((u, v), 1) } else { ((v, u), -1) };
            *edges.entry(key).or_default() += way;
        }
        triangles.push([a, b, c]);
    }
    (!triangles.is_empty() && edges.values().all(|&n| n == 0)).then_some((vertices, triangles))
}
