//! Turning solids into printable meshes, shared by the STL and 3MF exports.
//!
//! Each solid is meshed and checked on its own: two good solids that touch are not a bad mesh.
//! How solids meet is asked of the kernel, and decides what may be written without asking.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use cadcraft_brep::kernel::{self, Contact, EvaluatedSolid};
use cadcraft_brep::threemf;
use cadcraft_brep::{MIN_SAFE_MESH_TOLERANCE, TriangleMesh};
use cadcraft_doc::{Drawing, EntityKind, FeatureOp, Handle, Recipe};
use cadcraft_geom::Vec3;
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
    /// The mode for solids that turn out to meet when `mode` is `None`; without it, an error.
    pub mode_if_meeting: Option<Mode>,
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
        mode_if_meeting: None,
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
    /// Its recipe without where it was moved to, and that move, in drawing units.
    shape: Recipe,
    at: Vec3,
}

/// A recipe without the moves that end it and, for a lone primitive, without its position: equal
/// for a solid and its copies, which differ only in the move returned.
fn without_moves(recipe: &Recipe) -> (Recipe, Vec3) {
    let mut features = recipe.features.clone();
    let mut at = Vec3::ZERO;
    while let [.., before, last] = features.as_slice()
        && let FeatureOp::Translation { target_id, delta } = last.op
        && target_id == before.id
    {
        at += delta;
        features.pop();
    }
    if let [only] = features.as_mut_slice() {
        match &mut only.op {
            FeatureOp::Box { origin: p, .. } | FeatureOp::Cylinder { center: p, .. } | FeatureOp::Sphere { center: p, .. } => {
                at += *p;
                *p = Vec3::ZERO;
            }
            FeatureOp::Extrusion { profile, .. } => {
                if let Some(&first) = profile.first() {
                    at += first;
                    for point in profile {
                        *point -= first;
                    }
                }
            }
            _ => {}
        }
    }
    (Recipe { features }, at)
}

fn stop_if(cancel: &AtomicBool, cmd: &'static str) -> Result<()> {
    if cancel.load(Ordering::Acquire) { Err(bad(cmd, "cancelled")) } else { Ok(()) }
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
pub(super) fn parts(doc: &Drawing, handles: &[Handle], cancel: &AtomicBool, cmd: &'static str) -> Result<Vec<Part>> {
    handles
        .iter()
        .map(|&h| {
            stop_if(cancel, cmd)?;
            let ent = doc.entity(h).ok_or_else(|| bad(cmd, format!("entity {} not found", h.hex())))?;
            let EntityKind::Solid3d(solid) = &ent.kind else { return Err(bad(cmd, format!("entity {} is not a 3D Solid", h.hex()))) };
            let (shape, at) = without_moves(&solid.recipe);
            let solid = kernel::evaluate(&solid.recipe).map_err(|e| bad(cmd, format!("solid {} evaluation failed: {e}", h.hex())))?;
            let layer = doc.layer(&ent.common.layer).map_or(cadcraft_color::Color::WHITE, |l| l.color);
            let rgb = ent.common.color.resolve(layer, cadcraft_color::Color::WHITE);
            let color = (rgb != cadcraft_color::aci_rgb(7)).then_some([rgb.0, rgb.1, rgb.2]);
            let name = if ent.common.layer == "0" { format!("Solid {}", h.hex()) } else { format!("{} {}", ent.common.layer, h.hex()) };
            Ok(Part { handle: h, name, color, solid, shape, at })
        })
        .collect()
}

/// Which parts touch or overlap.
pub(super) fn meetings(parts: &[Part], unit: InsUnitInfo, cancel: &AtomicBool, cmd: &'static str) -> Result<Vec<Meeting>> {
    let gap = TOUCH_GAP_MM / unit.mm_per_unit;
    let mut found = Vec::new();
    for (i, a) in parts.iter().enumerate() {
        stop_if(cancel, cmd)?;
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
pub(super) fn job(doc: &Drawing, handles: &[Handle], o: &Options, cancel: &AtomicBool, cmd: &'static str) -> Result<Job> {
    let parts = parts(doc, handles, cancel, cmd)?;
    let meetings = meetings(&parts, o.unit, cancel, cmd)?;
    let mode = match o.mode {
        Some(mode) => mode,
        None if meetings.is_empty() => Mode::Together,
        None if o.mode_if_meeting.is_some() => o.mode_if_meeting.unwrap_or(Mode::Merge),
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
            // Copies are meshed once: the mesher doesn't cut a moved surface the same way.
            let mut shapes: Vec<(&Recipe, TriangleMesh)> = Vec::new();
            for part in &parts {
                stop_if(cancel, cmd)?;
                let what = format!("solid {}", part.handle.hex());
                let failed = |e| bad(cmd, format!("{what} triangulation failed: {e}"));
                let mut mesh = match shapes.iter().find(|(shape, _)| **shape == part.shape) {
                    Some((_, mesh)) => mesh.clone(),
                    None => {
                        let mesh = kernel::evaluate(&part.shape).and_then(|s| s.mesh_with(o.linear, o.angle)).map_err(failed)?;
                        shapes.push((&part.shape, mesh.clone()));
                        mesh
                    }
                };
                for v in &mut mesh.positions {
                    *v += part.at;
                }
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
                let safe = if self.meetings.iter().any(|x| x.overlapping) {
                    ". Solids kept as they are still overlap: \"merge\" is the safe choice"
                } else {
                    ""
                };
                m.insert("warning".into(), json!(format!("written as they are although some solids meet: {}{safe}", describe_all(&self.meetings))));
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

    /// For each piece, the number of the cluster of touching or overlapping pieces it is in.
    fn clusters(&self) -> Vec<usize> {
        let index: HashMap<Handle, usize> = self.pieces.iter().enumerate().map(|(i, p)| (p.handle, i)).collect();
        let mut parent: Vec<usize> = (0..self.pieces.len()).collect();
        fn root(parent: &mut [usize], mut i: usize) -> usize {
            while let Some(&up) = parent.get(i)
                && up != i
            {
                // Halve the path on the way.
                let above = parent.get(up).copied().unwrap_or(up);
                if let Some(slot) = parent.get_mut(i) {
                    *slot = above;
                }
                i = above;
            }
            i
        }
        for meeting in &self.meetings {
            if let (Some(&a), Some(&b)) = (index.get(&meeting.a), index.get(&meeting.b)) {
                let (a, b) = (root(&mut parent, a), root(&mut parent, b));
                if let Some(slot) = parent.get_mut(a.max(b)) {
                    *slot = a.min(b);
                }
            }
        }
        (0..self.pieces.len()).map(|i| root(&mut parent, i)).collect()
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
        // Equal parts are one object used several times, not the same mesh over again. Parts
        // that meet are one mesh, so that a slicer can't pull them apart.
        let clusters = self.clusters();
        let mut size: HashMap<usize, usize> = HashMap::new();
        for &cluster in &clusters {
            *size.entry(cluster).or_default() += 1;
        }
        let mut distinct: Vec<threemf::Object> = Vec::new();
        let mut groups: Vec<(usize, Handle, Vec<threemf::Object>)> = Vec::new();
        for ((handle, copy), &cluster) in objects.into_iter().zip(&clusters) {
            if size.get(&cluster).is_some_and(|&n| n > 1) {
                match groups.iter_mut().find(|g| g.0 == cluster) {
                    Some((_, _, members)) => members.push(copy),
                    None => groups.push((cluster, handle, vec![copy])),
                }
                continue;
            }
            match distinct.iter_mut().find(|o| same_shape(o, &copy)) {
                Some(original) => original.placements.extend(copy.placements),
                None => distinct.push(copy),
            }
        }
        for (_, handle, members) in groups {
            let joined = joined(format!("Assembly {}", handle.hex()), &members);
            distinct.push(joined.ok_or_else(|| bad(cmd, "too many vertices for one 3MF object"))?);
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

/// Several placed objects as one mesh, each keeping its own vertices. It has a color only when
/// all of them have that one.
fn joined(name: String, members: &[threemf::Object]) -> Option<threemf::Object> {
    let at = |o: &threemf::Object| o.placements.first().copied().unwrap_or_default();
    let low = members.iter().map(at).fold([f64::INFINITY; 3], |m, p| [m[0].min(p[0]), m[1].min(p[1]), m[2].min(p[2])]);
    let color = members.first().and_then(|o| o.color).filter(|c| members.iter().all(|o| o.color == Some(*c)));
    let mut out = threemf::Object { name, color, placements: vec![low], ..Default::default() };
    for member in members {
        let base = u32::try_from(out.vertices.len()).ok()?;
        let p = at(member);
        out.vertices.extend(member.vertices.iter().map(|v| [v[0] + p[0] - low[0], v[1] + p[1] - low[1], v[2] + p[2] - low[2]]));
        for t in &member.triangles {
            out.triangles.push([t[0].checked_add(base)?, t[1].checked_add(base)?, t[2].checked_add(base)?]);
        }
    }
    Some(out)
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

/// Below this, in millimetres, a whole model is more likely drawn in the wrong units than meant.
const SUSPICIOUSLY_SMALL_MM: f64 = 5.0;
/// Above this, likewise.
const SUSPICIOUSLY_LARGE_MM: f64 = 2000.0;
/// Findings of one kind listed in a reply; the counts cover all of them.
const MAX_FINDINGS: usize = 100;
/// The longest printer name kept.
const MAX_PRINTER_NAME: usize = 80;
/// No printer is larger than this, in millimetres.
const MAX_PRINTER_MM: f64 = 1e5;

/// The user's printer: the room it prints in and its nozzle, in millimetres.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Printer {
    #[serde(default)]
    pub name: String,
    pub width: f64,
    pub depth: f64,
    pub height: f64,
    #[serde(default)]
    pub nozzle: Option<f64>,
}

impl Printer {
    /// `{name?, width, depth, height, nozzle?}`, refused unless the sizes are usable.
    pub fn from_json(v: &Value) -> std::result::Result<Printer, String> {
        let mm = |key: &str, x: Option<&Value>| {
            x.and_then(Value::as_f64)
                .filter(|n| n.is_finite() && *n > 0.0 && *n <= MAX_PRINTER_MM)
                .ok_or_else(|| format!("printer `{key}` must be a number of millimetres above 0"))
        };
        let nozzle = v.get("nozzle").filter(|n| !n.is_null()).map(|n| mm("nozzle", Some(n))).transpose()?;
        let name = v.get("name").and_then(Value::as_str).unwrap_or_default().trim().chars().take(MAX_PRINTER_NAME).collect();
        Ok(Printer { name, width: mm("width", v.get("width"))?, depth: mm("depth", v.get("depth"))?, height: mm("height", v.get("height"))?, nozzle })
    }

    /// Whether a box of `size` fits, turned a quarter round if need be.
    fn holds(&self, size: [f64; 3]) -> bool {
        let [x, y, z] = size;
        // A hair over, as a part drawn to the exact size of the bed.
        let fits = |a: f64, b: f64| a <= b + 1e-6;
        fits(z, self.height) && (fits(x, self.width) && fits(y, self.depth) || fits(y, self.width) && fits(x, self.depth))
    }
}

/// Why one solid can't be printed, or its box in millimetres.
fn examine(doc: &Drawing, h: Handle, unit: InsUnitInfo) -> std::result::Result<(EvaluatedSolid, [Vec3; 2]), (&'static str, String)> {
    let recipe = match doc.entity(h).map(|e| &e.kind) {
        Some(EntityKind::Solid3d(s)) => &s.recipe,
        _ => return Err(("invalid_solid", "is not a 3D solid".into())),
    };
    let solid = kernel::evaluate(recipe).map_err(|e| ("invalid_solid", format!("is not a valid solid: {e}")))?;
    let quality = Quality::Normal;
    let mesh = solid
        .mesh_with(quality.linear_mm() / unit.mm_per_unit, quality.angle())
        .and_then(|m| m.scaled(unit.mm_per_unit))
        .map_err(|e| ("open_mesh", format!("can't be turned into triangles: {e}")))?;
    mesh.validate_for_stl(MERGE_TOL_MM).map_err(|e| ("open_mesh", format!("is not closed and facing outwards: {e}")))?;
    let volume = mesh.signed_volume();
    if !(volume.is_finite() && volume > 1e-9) {
        return Err(("no_volume", "has no volume".into()));
    }
    let mut low = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
    let mut high = Vec3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for v in &mesh.positions {
        low = Vec3::new(low.x.min(v.x), low.y.min(v.y), low.z.min(v.z));
        high = Vec3::new(high.x.max(v.x), high.y.max(v.y), high.z.max(v.z));
    }
    Ok((solid, [low, high]))
}

fn size_of(low: Vec3, high: Vec3) -> [f64; 3] {
    [high.x - low.x, high.y - low.y, high.z - low.z]
}

fn millimetres(size: [f64; 3]) -> String {
    size.map(|v| format!("{v:.1}")).join(" × ")
}

/// Check the solids `handles` name for printing: only what can be known exactly (closed meshes,
/// volume, solids that touch or overlap, size against the printer, unlikely units). `unit` is
/// `None` for a drawing without units, which is read as millimetres.
pub(super) fn check(
    doc: &Drawing,
    handles: &[Handle],
    unit: Option<InsUnitInfo>,
    printer: Option<&Printer>,
    cancel: &AtomicBool,
    cmd: &'static str,
) -> Result<Value> {
    let mut findings: Vec<Value> = Vec::new();
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    let mut blocks = false;
    let mut add = |severity: &str, code: &'static str, handles: &[Handle], message: String, size: Option<[f64; 3]>| {
        blocks |= severity == "blocks";
        let n = counts.entry(code).or_default();
        *n += 1;
        if *n <= MAX_FINDINGS {
            let handles: Vec<String> = handles.iter().map(|h| h.hex()).collect();
            findings.push(json!({ "severity": severity, "code": code, "handles": handles, "message": message, "size_mm": size }));
        }
    };
    if unit.is_none() {
        add("warning", "no_units", &[], "The drawing has no units: 1 unit is read as 1 mm.".into(), None);
    }
    let unit = match unit {
        Some(unit) => unit,
        None => crate::units::insunits_info(4).ok_or_else(|| bad(cmd, "millimetres are not a unit"))?,
    };
    let mut good = Vec::new();
    let mut whole: Option<[Vec3; 2]> = None;
    for &h in handles {
        stop_if(cancel, cmd)?;
        match examine(doc, h, unit) {
            Err((code, why)) => add("blocks", code, &[h], format!("Solid {} {why}.", h.hex()), None),
            Ok((solid, [low, high])) => {
                let size = size_of(low, high);
                if let Some(printer) = printer.filter(|p| !p.holds(size)) {
                    let room = millimetres([printer.width, printer.depth, printer.height]);
                    add(
                        "warning",
                        "too_big",
                        &[h],
                        format!("Solid {} is {} mm, larger than the printer ({room} mm).", h.hex(), millimetres(size)),
                        Some(size),
                    );
                }
                let [a, b] = whole.get_or_insert([low, high]);
                *a = Vec3::new(a.x.min(low.x), a.y.min(low.y), a.z.min(low.z));
                *b = Vec3::new(b.x.max(high.x), b.y.max(high.y), b.z.max(high.z));
                good.push((h, solid));
            }
        }
    }
    let gap = TOUCH_GAP_MM / unit.mm_per_unit;
    for (i, (a, first)) in good.iter().enumerate() {
        stop_if(cancel, cmd)?;
        for (b, second) in good.iter().skip(i.saturating_add(1)) {
            let (code, verb) = match kernel::contact(first, second, gap) {
                Ok(Contact::Apart) => continue,
                Ok(Contact::Overlapping) => ("overlap", "overlap"),
                Ok(_) => ("touch", "touch"),
                Err(e) => return Err(bad(cmd, format!("could not compare solids {} and {}: {e}", a.hex(), b.hex()))),
            };
            add("warning", code, &[*a, *b], format!("Solids {} and {} {verb}.", a.hex(), b.hex()), None);
        }
    }
    let size = whole.map(|[low, high]| size_of(low, high));
    if let Some(size) = size {
        let largest = size.into_iter().fold(0.0, f64::max);
        if largest < SUSPICIOUSLY_SMALL_MM || largest > SUSPICIOUSLY_LARGE_MM {
            add("warning", "suspicious_size", &[], format!("The model is {} mm. Check the drawing units.", millimetres(size)), Some(size));
        } else if let Some(printer) = printer.filter(|p| !p.holds(size) && good.len() > 1) {
            let room = millimetres([printer.width, printer.depth, printer.height]);
            add(
                "warning",
                "all_too_big",
                &[],
                format!("All together the solids are {} mm, larger than the printer ({room} mm).", millimetres(size)),
                Some(size),
            );
        }
    }
    Ok(json!({
        "blocks": blocks,
        "findings": findings,
        "counts": counts,
        "solids_count": handles.len(),
        "size_mm": size,
        "printer": printer,
    }))
}
