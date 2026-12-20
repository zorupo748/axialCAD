//! Semantic classification of modifications and structured operation details, derived from the
//! real before/after geometry of an operation — never from the internal mode identifier alone
//! and never invented.
//!
//! [`classify_modification`] answers "what did this operation actually do geometrically"
//! (rigid translation, rotation, uniform scale, circle radius change, vertex/endpoint
//! modification, or an honest mixed fallback). The classification is primarily geometric — a
//! circle dragged by its center grip classifies as [`SemanticClass::Move`] whatever the mode
//! was called — and the operation's intent ([`GripIntent`], from the command or grip mode that
//! produced it) breaks the ties geometry cannot: a radial endpoint drag is geometrically also
//! a scale about the far endpoint, but under a stretch intent it is a vertex modification, and
//! a rotation is only labeled as such when a rotate intent produced it.
//!
//! [`derive_details`] builds the structured [`OpDetails`] record persisted with the operation
//! history: creation geometry, transform parameters, modified points, deleted entities, and 3D
//! primitive / extrusion parameters read from the solid's own parametric recipe. Operations
//! whose geometry does not fit a single class are labeled `Mixed` instead of being mislabeled.

use cadcraft_doc::{DeletedEntity, Drawing, Entity, EntityKind, Handle, OpDetails, PointChange, SolidPrimitive};
use cadcraft_geom::Vec3;

/// How many point changes a stretch record keeps at most (hostile-input cap).
const MAX_POINT_CHANGES: usize = 24;

/// How many moved pairs take part in generating candidate centers (hostile-input cap; the
/// verification still runs over every pair, so a capped candidate search degrades to an honest
/// `Stretch`/`Mixed` instead of mislabeling).
const MAX_CANDIDATE_PAIRS: usize = 32;

/// The intent of the operation that produced a modification: the command or grip mode that was
/// running. Geometry stays the primary source of truth; the intent only breaks ties.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GripIntent {
    /// A rigid translation was requested (MOVE command, grip move mode).
    Move,
    /// A rotation was requested (ROTATE command, grip rotate mode).
    Rotate,
    /// A uniform scale was requested (SCALE command, grip scale mode).
    Scale,
    /// Vertex/endpoint editing was requested (STRETCH command, grip stretch mode — the default
    /// mode when a grip is grabbed).
    Stretch,
    /// A mirror was requested (MIRROR command, grip mirror mode).
    Mirror,
    /// Any other command: pure geometric classification, no intent to reconcile.
    Unknown,
}

impl GripIntent {
    /// The intent of a command id. Both id forms are accepted: the dotted spec id
    /// (`grip.move`, from JSON execution) and the lowercased label (`grip move`, from the
    /// interactive finish path).
    pub fn from_cmd(cmd: &str) -> Self {
        match cmd {
            "move" | "grip.move" | "grip move" => Self::Move,
            "rotate" | "grip.rotate" | "grip rotate" => Self::Rotate,
            "scale" | "grip.scale" | "grip scale" => Self::Scale,
            "stretch" | "grip.stretch" | "grip stretch" => Self::Stretch,
            "mirror" | "grip.mirror" | "grip mirror" => Self::Mirror,
            _ => Self::Unknown,
        }
    }
}

/// The geometric class of a modification, with the parameters measured from the real geometry.
#[derive(Clone, Debug, PartialEq)]
pub enum SemanticClass {
    /// Rigid translation of every affected entity by the same vector.
    Move { vector: Vec3, point_before: Vec3, point_after: Vec3 },
    /// Rigid rotation about an axis through a center.
    Rotate { center: Vec3, axis: Vec3, angle_deg: f64 },
    /// Uniform scale about a fixed center.
    Scale { center: Vec3, factor: f64 },
    /// Circle radius change with the center unchanged.
    Radius { handle: Handle, center: Vec3, before: f64, after: f64 },
    /// Vertex/endpoint/parameter point modifications.
    Stretch { points: Vec<PointChange> },
    /// The geometry changed but fits no single class above.
    Mixed,
}

impl SemanticClass {
    /// The command id and summary recorded for a grip edit of this class: the semantic action,
    /// not the internal mode id (a circle dragged by its center grip is a Move, not a Stretch).
    pub fn cmd_summary(&self) -> (&'static str, &'static str) {
        match self {
            SemanticClass::Move { .. } => ("move", "Move"),
            SemanticClass::Rotate { .. } => ("rotate", "Rotate"),
            SemanticClass::Scale { .. } => ("scale", "Scale"),
            SemanticClass::Radius { .. } => ("grip.radius", "Change radius"),
            SemanticClass::Stretch { .. } => ("grip.stretch", "Stretch"),
            SemanticClass::Mixed => ("grip edit", "Grip edit"),
        }
    }

    /// The structured details record for this class.
    pub fn details(&self) -> OpDetails {
        match self {
            SemanticClass::Move { vector, point_before, point_after } => {
                OpDetails::Move { vector: *vector, point_before: *point_before, point_after: *point_after }
            }
            SemanticClass::Rotate { center, axis, angle_deg } => OpDetails::Rotate { center: *center, axis: *axis, angle_deg: *angle_deg },
            SemanticClass::Scale { center, factor } => OpDetails::Scale { center: *center, factor: *factor },
            SemanticClass::Radius { handle, center, before, after } => {
                OpDetails::Radius { handle: *handle, center: *center, before: *before, after: *after }
            }
            SemanticClass::Stretch { points } => OpDetails::Stretch { points: points.clone() },
            SemanticClass::Mixed => OpDetails::Mixed,
        }
    }
}

/// Tolerance scaled to the coordinate magnitude, as elsewhere in the engine.
fn tol(scale: f64) -> f64 {
    1e-9 * (1.0 + scale.abs())
}

fn near(a: f64, b: f64, scale: f64) -> bool {
    (a - b).abs() <= tol(scale)
}

fn vec_near(a: Vec3, b: Vec3) -> bool {
    let scale = a.len().max(b.len());
    (a - b).len() <= tol(scale)
}

/// The geometric diff of an operation over its affected handles.
pub struct GeoDiff {
    pub created: Vec<Handle>,
    pub deleted: Vec<Handle>,
    pub modified: Vec<Handle>,
    /// Correspondence points (grip positions) of modified entities, before and after.
    pub pairs: Vec<(Handle, Vec3, Vec3)>,
    /// Whether any affected entity changed geometry (kind or grip positions).
    pub geometry_changed: bool,
    /// Whether any modified entity changed kind or grip count (structural change).
    pub structural: bool,
}

/// Compute the geometric diff of an operation between two drawings.
pub fn diff_geometry(before: &Drawing, after: &Drawing, affected: &[Handle]) -> GeoDiff {
    let mut diff =
        GeoDiff { created: Vec::new(), deleted: Vec::new(), modified: Vec::new(), pairs: Vec::new(), geometry_changed: false, structural: false };
    for &h in affected {
        let b = before.model.get(h);
        let a = after.model.get(h);
        match (b, a) {
            (Some(_), None) => diff.deleted.push(h),
            (None, Some(_)) => diff.created.push(h),
            (Some(be), Some(ae)) => {
                diff.modified.push(h);
                let bg = be.kind.grips3_wcs(be.common.extrusion);
                let ag = ae.kind.grips3_wcs(ae.common.extrusion);
                if be.kind.type_name() != ae.kind.type_name() || bg.len() != ag.len() {
                    diff.structural = true;
                    diff.geometry_changed = true;
                    continue;
                }
                if be.kind != ae.kind {
                    diff.geometry_changed = true;
                }
                for (&p, &q) in bg.iter().zip(ag.iter()) {
                    if !vec_near(p, q) {
                        diff.geometry_changed = true;
                    }
                    diff.pairs.push((h, p, q));
                }
            }
            (None, None) => {}
        }
    }
    diff
}

/// Classify the geometric action executed on the modified entities, reconciled with the
/// operation's intent.
///
/// Returns `None` when nothing moved geometrically (a property-only change). The classification
/// is primarily geometric: a circle dragged by its center grip classifies as
/// [`SemanticClass::Move`] because that is what the geometry shows, whatever the internal mode
/// was called. The intent breaks the ties geometry cannot (see [`apply_intent`]).
pub fn classify_modification(before: &Drawing, after: &Drawing, affected: &[Handle], intent: GripIntent) -> Option<SemanticClass> {
    let diff = diff_geometry(before, after, affected);
    if diff.modified.is_empty() || !diff.geometry_changed {
        return None;
    }
    if diff.structural || diff.pairs.is_empty() {
        return Some(SemanticClass::Mixed);
    }
    // Circle radius change: a single circle, same center, different radius. The most specific
    // true description, so it wins whatever the intent (a quadrant-grip drag under the default
    // stretch mode is a radius change, not a generic stretch).
    if let Some(radius) = detect_radius_change(before, after, &diff) {
        return Some(radius);
    }
    let geo = classify_pairs(&diff);
    Some(apply_intent(intent, &diff.pairs, geo))
}

/// The radius-change class when exactly one modified entity is a circle whose center did not
/// move but whose radius did.
fn detect_radius_change(before: &Drawing, after: &Drawing, diff: &GeoDiff) -> Option<SemanticClass> {
    if diff.modified.len() != 1 {
        return None;
    }
    let h = diff.modified[0];
    let (Some(be), Some(ae)) = (before.model.get(h), after.model.get(h)) else {
        return None;
    };
    let (EntityKind::Circle(bc), EntityKind::Circle(ac)) = (&be.kind, &ae.kind) else {
        return None;
    };
    if vec_near(bc.center, ac.center) && !near(bc.radius, ac.radius, bc.radius.max(ac.radius)) {
        Some(SemanticClass::Radius { handle: h, center: ac.center, before: bc.radius, after: ac.radius })
    } else {
        None
    }
}

/// Reconcile the geometric class with the operation's intent. Geometry wins when it is
/// unambiguous (a rigid translation is a displacement whatever the mode was called; a radius
/// change is already resolved before this); the intent breaks the ties geometry cannot:
/// under a stretch intent, radial or arc-like grip movement is a vertex modification, not a
/// "real" scale or rotation, and a rotate/scale intent verifies its transformation directly.
fn apply_intent(intent: GripIntent, pairs: &[(Handle, Vec3, Vec3)], geo: SemanticClass) -> SemanticClass {
    match intent {
        GripIntent::Move => detect_move(pairs).unwrap_or(geo),
        GripIntent::Rotate => detect_rotation(pairs).map(|(c, a)| rotate_class(pairs, c, a)).unwrap_or(geo),
        GripIntent::Scale => detect_scale(pairs).map(|(c, f)| SemanticClass::Scale { center: c, factor: f }).unwrap_or(geo),
        GripIntent::Stretch => match geo {
            SemanticClass::Rotate { .. } | SemanticClass::Scale { .. } => stretch_class(pairs),
            other => other,
        },
        GripIntent::Mirror | GripIntent::Unknown => geo,
    }
}

/// Classify from correspondence pairs (all grips of all modified entities, before and after),
/// preferring the most specific transformation that fits.
fn classify_pairs(diff: &GeoDiff) -> SemanticClass {
    let pairs = &diff.pairs;
    if let Some(m) = detect_move(pairs) {
        return m;
    }
    if let Some((center, angle_deg)) = detect_rotation(pairs) {
        return rotate_class(pairs, center, angle_deg);
    }
    if let Some((center, factor)) = detect_scale(pairs) {
        return SemanticClass::Scale { center, factor };
    }
    stretch_class(pairs)
}

/// Rigid translation: every point moves by the same non-zero vector.
fn detect_move(pairs: &[(Handle, Vec3, Vec3)]) -> Option<SemanticClass> {
    let &(_, p0, q0) = pairs.first()?;
    let d0 = q0 - p0;
    if d0.len() > tol(d0.len()) && pairs.iter().all(|(_, p, q)| vec_near(*q - *p, d0)) {
        Some(SemanticClass::Move { vector: d0, point_before: p0, point_after: q0 })
    } else {
        None
    }
}

/// The rotation class for a verified center and angle: planar rotations get the Z axis; a
/// rotation that leaves the XY plane is reported honestly as mixed.
fn rotate_class(pairs: &[(Handle, Vec3, Vec3)], center: Vec3, angle_deg: f64) -> SemanticClass {
    let planar = pairs.iter().all(|(_, p, q)| near(p.z, q.z, p.z.abs().max(q.z.abs())));
    if planar { SemanticClass::Rotate { center, axis: Vec3::new(0.0, 0.0, 1.0), angle_deg } } else { SemanticClass::Mixed }
}

/// The vertex/endpoint modification class: every moved correspondence point, capped.
fn stretch_class(pairs: &[(Handle, Vec3, Vec3)]) -> SemanticClass {
    let mut points: Vec<PointChange> = Vec::new();
    for &(h, p, q) in pairs {
        if !vec_near(p, q) && points.len() < MAX_POINT_CHANGES {
            points.push(PointChange { handle: h, before: p, after: q });
        }
    }
    if points.is_empty() { SemanticClass::Mixed } else { SemanticClass::Stretch { points } }
}

/// Detect a rigid rotation from correspondence pairs: a center equidistant from every
/// before/after pair with one common non-zero angle. Returns (center, angle_deg).
fn detect_rotation(pairs: &[(Handle, Vec3, Vec3)]) -> Option<(Vec3, f64)> {
    if pairs.len() < 2 {
        return None;
    }
    // Candidate centers: fixed points and perpendicular-bisector intersections of moved pairs.
    let mut candidates: Vec<Vec3> = Vec::new();
    for &(_, p, q) in pairs {
        if vec_near(p, q) {
            candidates.push(p);
        }
    }
    let moved: Vec<(Vec3, Vec3)> = pairs.iter().filter(|(_, p, q)| !vec_near(*p, *q)).map(|(_, p, q)| (*p, *q)).collect();
    let sample = &moved[..moved.len().min(MAX_CANDIDATE_PAIRS)];
    for i in 0..sample.len() {
        for j in (i + 1)..sample.len() {
            if let Some(c) = bisector_intersection(sample[i], sample[j]) {
                candidates.push(c);
            }
        }
    }
    for c in candidates {
        if let Some(angle) = verify_rotation(pairs, c) {
            return Some((c, angle));
        }
    }
    None
}

/// Intersection of the perpendicular bisectors of two point pairs (XY plane).
fn bisector_intersection(a: (Vec3, Vec3), b: (Vec3, Vec3)) -> Option<Vec3> {
    let (p1, q1) = a;
    let (p2, q2) = b;
    // Midpoints and direction vectors of the two segments.
    let m1 = (p1 + q1) * 0.5;
    let m2 = (p2 + q2) * 0.5;
    let d1 = q1 - p1;
    let d2 = q2 - p2;
    // Bisector line: points x with (x - m)·d = 0. Solve the 2x2 system in XY.
    let a11 = d1.x;
    let a12 = d1.y;
    let a21 = d2.x;
    let a22 = d2.y;
    let b1 = m1.x * d1.x + m1.y * d1.y;
    let b2 = m2.x * d2.x + m2.y * d2.y;
    let det = a11 * a22 - a12 * a21;
    if det.abs() <= 1e-12 {
        return None;
    }
    let x = (b1 * a22 - a12 * b2) / det;
    let y = (a11 * b2 - b1 * a21) / det;
    Some(Vec3::new(x, y, m1.z))
}

/// Verify that `c` is a rotation center for every pair, with one common non-zero angle.
fn verify_rotation(pairs: &[(Handle, Vec3, Vec3)], c: Vec3) -> Option<f64> {
    let mut angle: Option<f64> = None;
    for &(_, p, q) in pairs {
        let u = p - c;
        let v = q - c;
        let lu = u.len();
        let lv = v.len();
        if lu <= tol(lu) || lv <= tol(lv) {
            // A point at the center must stay at the center.
            if !vec_near(p, q) {
                return None;
            }
            continue;
        }
        if !near(lu, lv, lu.max(lv)) {
            return None;
        }
        let cross = u.x * v.y - u.y * v.x;
        let dot = u.x * v.x + u.y * v.y;
        let a = cross.atan2(dot);
        match angle {
            None => angle = Some(a),
            Some(a0) => {
                let mut d = a - a0;
                while d > std::f64::consts::PI {
                    d -= 2.0 * std::f64::consts::PI;
                }
                while d < -std::f64::consts::PI {
                    d += 2.0 * std::f64::consts::PI;
                }
                if d.abs() > 1e-6 {
                    return None;
                }
            }
        }
    }
    let a = angle?;
    if a.abs() <= 1e-9 {
        return None;
    }
    Some(a.to_degrees())
}

/// Detect a uniform scale about a fixed point: every moved point stays on its ray from the
/// center with one common factor. Returns (center, factor).
fn detect_scale(pairs: &[(Handle, Vec3, Vec3)]) -> Option<(Vec3, f64)> {
    // The planar verification below cannot see Z: a Z change never fits this class and is left
    // to Stretch/Mixed rather than mislabeled.
    if pairs.iter().any(|(_, p, q)| !near(p.z, q.z, p.z.abs().max(q.z.abs()))) {
        return None;
    }
    let mut centers: Vec<Vec3> = Vec::new();
    // Fixed points are candidate centers.
    for &(_, p, q) in pairs {
        if vec_near(p, q) {
            centers.push(p);
        }
    }
    let moved: Vec<(Vec3, Vec3)> = pairs.iter().filter(|(_, p, q)| !vec_near(*p, *q)).map(|(_, p, q)| (*p, *q)).collect();
    // Every correspondence of a scale about c is collinear with c, so the lines through the
    // (p, q) pairs concur at c: intersect them to find centers that are not grips themselves.
    let sample = &moved[..moved.len().min(MAX_CANDIDATE_PAIRS)];
    for i in 0..sample.len() {
        for j in (i + 1)..sample.len() {
            let (p1, q1) = sample[i];
            let (p2, q2) = sample[j];
            let d1 = q1 - p1;
            let d2 = q2 - p2;
            let cross = d1.x * d2.y - d1.y * d2.x;
            if cross.abs() > tol(d1.len() * d2.len()) {
                let t = ((p2.x - p1.x) * d2.y - (p2.y - p1.y) * d2.x) / cross;
                centers.push(p1 + d1 * t);
            }
        }
    }
    // All correspondence points collinear with the center (e.g. scaling a line about its
    // midpoint): the lines above are coincident, so solve on the line in one dimension.
    if let Some(c) = collinear_scale_center(&moved) {
        centers.push(c);
    }
    for c in centers {
        let mut factor: Option<f64> = None;
        let mut ok = true;
        for &(_, p, q) in pairs {
            let u = p - c;
            let v = q - c;
            let lu = u.len();
            let lv = v.len();
            if lu <= tol(lu) {
                if !vec_near(p, q) {
                    ok = false;
                    break;
                }
                continue;
            }
            // Collinear with the ray (cross ~ 0) and on the same side (dot > 0).
            let cross = u.x * v.y - u.y * v.x;
            let dot = u.x * v.x + u.y * v.y;
            if cross.abs() > tol(lu * lv) || dot <= 0.0 {
                ok = false;
                break;
            }
            let f = lv / lu;
            match factor {
                None => factor = Some(f),
                Some(f0) => {
                    if !near(f, f0, f0.max(f)) {
                        ok = false;
                        break;
                    }
                }
            }
        }
        if ok
            && let Some(f) = factor
            && (f - 1.0).abs() > 1e-9
        {
            return Some((c, f));
        }
    }
    None
}

/// Candidate scale center when every moved correspondence point lies on one line through the
/// center (the line intersections above are then degenerate). Solves `t_q - t_c = f (t_p - t_c)`
/// in one dimension along that line; the result is still verified against every pair by the
/// caller, so a wrong candidate degrades honestly instead of mislabeling.
fn collinear_scale_center(moved: &[(Vec3, Vec3)]) -> Option<Vec3> {
    let &(p0, q0) = moved.first()?;
    let d = q0 - p0;
    let len = d.len();
    if len <= tol(len) {
        return None;
    }
    let d = d * (1.0 / len);
    let t = |v: Vec3| (v - p0).x * d.x + (v - p0).y * d.y;
    // Every before/after point must lie on the line.
    for &(p, q) in moved {
        for v in [p, q] {
            let w = v - p0;
            if (w.x * d.y - w.y * d.x).abs() > tol(w.len()) {
                return None;
            }
        }
    }
    // One common factor from two pairs with distinct before-parameters.
    let sample = &moved[..moved.len().min(MAX_CANDIDATE_PAIRS)];
    let mut factor: Option<f64> = None;
    for i in 0..sample.len() {
        for j in (i + 1)..sample.len() {
            let (tp1, tq1) = (t(sample[i].0), t(sample[i].1));
            let (tp2, tq2) = (t(sample[j].0), t(sample[j].1));
            if (tp1 - tp2).abs() <= tol(tp1.abs().max(tp2.abs())) {
                continue;
            }
            let f = (tq1 - tq2) / (tp1 - tp2);
            match factor {
                None => factor = Some(f),
                Some(f0) => {
                    if !near(f, f0, f.abs().max(f0.abs())) {
                        return None;
                    }
                }
            }
        }
    }
    let f = factor?;
    if (f - 1.0).abs() <= 1e-9 {
        return None; // a translation along the line, not a scale
    }
    let (tp, tq) = (t(moved[0].0), t(moved[0].1));
    let tc = (tq - f * tp) / (1.0 - f);
    Some(p0 + d * tc)
}

/// Derive the structured details record of an operation from its real before/after geometry.
///
/// Returns `None` when there is nothing honest to record (no geometric change, or a creation
/// class without a structured representation). `Mixed` is returned when geometry changed but
/// fits no single class.
pub fn derive_details(before: &Drawing, after: &Drawing, affected: &[Handle], intent: GripIntent) -> Option<OpDetails> {
    let diff = diff_geometry(before, after, affected);
    // Creations only.
    if !diff.created.is_empty() && diff.deleted.is_empty() && diff.modified.is_empty() {
        if diff.created.len() == 1 {
            let e = after.model.get(diff.created[0])?;
            return created_details(e);
        }
        return None;
    }
    // Deletions only.
    if !diff.deleted.is_empty() && diff.created.is_empty() && diff.modified.is_empty() {
        let entities: Vec<DeletedEntity> = diff
            .deleted
            .iter()
            .filter_map(|h| before.model.get(*h))
            .map(|e| DeletedEntity { handle: e.handle, kind: e.kind.type_name().to_string(), summary: geometry_summary(&e.kind) })
            .collect();
        return Some(OpDetails::Delete { entities });
    }
    // Modifications only.
    if diff.created.is_empty() && diff.deleted.is_empty() && !diff.modified.is_empty() {
        if !diff.geometry_changed {
            return None; // property-only change: no geometric details to record
        }
        return Some(match classify_modification(before, after, affected, intent) {
            Some(class) => class.details(),
            None => OpDetails::Mixed,
        });
    }
    // Any mix of creations, deletions and modifications.
    if diff.geometry_changed || !diff.created.is_empty() || !diff.deleted.is_empty() {
        return Some(OpDetails::Mixed);
    }
    None
}

/// The structured details of a created entity, from its real geometry or parametric recipe.
fn created_details(e: &Entity) -> Option<OpDetails> {
    match &e.kind {
        EntityKind::Line(l) => Some(OpDetails::Line { a: l.a, b: l.b }),
        EntityKind::Circle(c) => Some(OpDetails::Circle { center: c.center, radius: c.radius, normal: e.common.extrusion }),
        EntityKind::Arc(a) => Some(OpDetails::Arc {
            center: a.center,
            radius: a.radius,
            start_deg: a.start.to_degrees(),
            end_deg: a.end.to_degrees(),
            normal: e.common.extrusion,
        }),
        EntityKind::Solid3d(s) => {
            let feature = s.recipe.features.last()?;
            match &feature.op {
                cadcraft_doc::FeatureOp::Box { origin, size } => {
                    Some(OpDetails::Solid { primitive: SolidPrimitive::Box { origin: *origin, size: *size } })
                }
                cadcraft_doc::FeatureOp::Cylinder { center, radius, height, axis } => {
                    Some(OpDetails::Solid { primitive: SolidPrimitive::Cylinder { center: *center, radius: *radius, height: *height, axis: *axis } })
                }
                cadcraft_doc::FeatureOp::Sphere { center, radius } => {
                    Some(OpDetails::Solid { primitive: SolidPrimitive::Sphere { center: *center, radius: *radius } })
                }
                cadcraft_doc::FeatureOp::Extrusion { profile, direction } => {
                    Some(OpDetails::Extrude { profile_vertices: profile.len(), direction: *direction, distance: direction.len() })
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// A brief geometry summary of an entity kind, for deleted-entity records.
fn geometry_summary(kind: &EntityKind) -> String {
    let fmt = |v: Vec3| format!("({:.3}, {:.3}, {:.3})", v.x, v.y, v.z);
    match kind {
        EntityKind::Line(l) => format!("{} -> {}", fmt(l.a), fmt(l.b)),
        EntityKind::Circle(c) => format!("center {}, r={:.3}", fmt(c.center), c.radius),
        EntityKind::Arc(a) => format!("center {}, r={:.3}", fmt(a.center), a.radius),
        EntityKind::Point(p) => fmt(p.p),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadcraft_doc::{Circle, Common, Line, Space};

    fn drawing_with(kind: EntityKind) -> (Drawing, Handle) {
        let mut d = Drawing::new_metric();
        let h = d.add(&Space::Model, Common::default(), kind).unwrap();
        (d, h)
    }

    fn line(a: Vec3, b: Vec3) -> EntityKind {
        EntityKind::Line(Line { a, b })
    }

    fn circle(c: Vec3, r: f64) -> EntityKind {
        EntityKind::Circle(Circle { center: c, radius: r })
    }

    #[test]
    fn circle_center_drag_classifies_as_move() {
        // The user's report: dragging a circle by its center grip (default stretch mode) must
        // record a displacement, because that is what the geometry shows.
        let (before, h) = drawing_with(circle(Vec3::new(5.0, 5.0, 0.0), 3.0));
        let mut after = before.clone();
        after.model.modify(h, |e| e.kind = circle(Vec3::new(8.0, 7.0, 0.0), 3.0));
        let class = classify_modification(&before, &after, &[h], GripIntent::Stretch).unwrap();
        match class {
            SemanticClass::Move { vector, .. } => {
                assert!(vec_near(vector, Vec3::new(3.0, 2.0, 0.0)), "vector {vector:?}");
            }
            other => panic!("expected Move, got {other:?}"),
        }
        assert_eq!(class.cmd_summary(), ("move", "Move"));
    }

    #[test]
    fn circle_quadrant_drag_classifies_as_radius() {
        // A quadrant-grip drag under the default stretch mode is a radius change.
        let (before, h) = drawing_with(circle(Vec3::new(5.0, 5.0, 0.0), 3.0));
        let mut after = before.clone();
        after.model.modify(h, |e| e.kind = circle(Vec3::new(5.0, 5.0, 0.0), 5.0));
        match classify_modification(&before, &after, &[h], GripIntent::Stretch).unwrap() {
            SemanticClass::Radius { before: b, after: a, .. } => {
                assert!((b - 3.0).abs() < 1e-12 && (a - 5.0).abs() < 1e-12);
            }
            other => panic!("expected Radius, got {other:?}"),
        }
    }

    #[test]
    fn line_endpoint_drag_classifies_as_stretch() {
        // Dragging one endpoint off the line's direction: only vertex modification fits. The
        // line's middle grip is a derived correspondence point and moves with the endpoint, so
        // both changes are recorded honestly.
        let (before, h) = drawing_with(line(Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0)));
        let mut after = before.clone();
        after.model.modify(h, |e| e.kind = line(Vec3::ZERO, Vec3::new(14.0, 3.0, 0.0)));
        match classify_modification(&before, &after, &[h], GripIntent::Stretch).unwrap() {
            SemanticClass::Stretch { points } => {
                assert_eq!(points.len(), 2, "middle and endpoint grips moved: {points:?}");
                assert!(vec_near(points[0].before, Vec3::new(5.0, 0.0, 0.0)));
                assert!(vec_near(points[0].after, Vec3::new(7.0, 1.5, 0.0)));
                assert!(vec_near(points[1].before, Vec3::new(10.0, 0.0, 0.0)));
                assert!(vec_near(points[1].after, Vec3::new(14.0, 3.0, 0.0)));
            }
            other => panic!("expected Stretch, got {other:?}"),
        }
    }

    #[test]
    fn radial_endpoint_drag_follows_the_intent() {
        // Dragging an endpoint along the line's own direction is geometrically ambiguous: it is
        // equally a uniform scale about the far endpoint. The intent breaks the tie.
        let (before, h) = drawing_with(line(Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0)));
        let mut after = before.clone();
        after.model.modify(h, |e| e.kind = line(Vec3::ZERO, Vec3::new(14.0, 0.0, 0.0)));
        // Under the default stretch mode it is a vertex modification.
        assert!(matches!(classify_modification(&before, &after, &[h], GripIntent::Stretch), Some(SemanticClass::Stretch { .. })));
        // Under a scale intent the same geometry is honored as a scale about the fixed endpoint.
        match classify_modification(&before, &after, &[h], GripIntent::Scale).unwrap() {
            SemanticClass::Scale { center, factor } => {
                assert!(vec_near(center, Vec3::ZERO), "center {center:?}");
                assert!((factor - 1.4).abs() < 1e-9, "factor {factor}");
            }
            other => panic!("expected Scale, got {other:?}"),
        }
    }

    #[test]
    fn line_middle_grip_drag_classifies_as_move() {
        // Dragging the middle grip translates the whole line (stretch_grip index 1).
        let (before, h) = drawing_with(line(Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0)));
        let mut after = before.clone();
        after.model.modify(h, |e| e.kind = line(Vec3::new(2.0, 1.0, 0.0), Vec3::new(12.0, 1.0, 0.0)));
        assert!(matches!(classify_modification(&before, &after, &[h], GripIntent::Stretch), Some(SemanticClass::Move { .. })));
    }

    #[test]
    fn rigid_rotation_classifies_as_rotate() {
        // Two lines rotated 90 degrees about the origin (a rotate intent).
        let (mut before, h1) = drawing_with(line(Vec3::new(10.0, 0.0, 0.0), Vec3::new(10.0, 5.0, 0.0)));
        let h2 = before.add(&Space::Model, Common::default(), line(Vec3::new(0.0, 10.0, 0.0), Vec3::new(5.0, 10.0, 0.0))).unwrap();
        let mut after = before.clone();
        // Rotate every point +90 degrees about Z through the origin: (x,y) -> (-y,x).
        let rot = |v: Vec3| Vec3::new(-v.y, v.x, v.z);
        for h in [h1, h2] {
            after.model.modify(h, |e| {
                if let EntityKind::Line(l) = &mut e.kind {
                    l.a = rot(l.a);
                    l.b = rot(l.b);
                }
            });
        }
        match classify_modification(&before, &after, &[h1, h2], GripIntent::Rotate).unwrap() {
            SemanticClass::Rotate { center, angle_deg, .. } => {
                assert!(vec_near(center, Vec3::ZERO), "center {center:?}");
                assert!((angle_deg - 90.0).abs() < 1e-6, "angle {angle_deg}");
            }
            other => panic!("expected Rotate, got {other:?}"),
        }
        // The same geometry under a stretch intent is a vertex modification, not a "real"
        // rotation: only a rotate intent labels it Rotate.
        assert!(matches!(classify_modification(&before, &after, &[h1, h2], GripIntent::Stretch), Some(SemanticClass::Stretch { .. })));
    }

    #[test]
    fn uniform_scale_classifies_as_scale() {
        // Scale x2 about the origin: every point stays on its ray from the origin, and no grip
        // is fixed, so the center must be solved from the correspondence lines (here degenerate:
        // all points are collinear with the center).
        let (before, h) = drawing_with(line(Vec3::new(1.0, 0.0, 0.0), Vec3::new(2.0, 0.0, 0.0)));
        let mut after = before.clone();
        after.model.modify(h, |e| e.kind = line(Vec3::new(2.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 0.0)));
        match classify_modification(&before, &after, &[h], GripIntent::Scale).unwrap() {
            SemanticClass::Scale { center, factor } => {
                assert!(vec_near(center, Vec3::ZERO), "center {center:?}");
                assert!((factor - 2.0).abs() < 1e-9, "factor {factor}");
            }
            other => panic!("expected Scale, got {other:?}"),
        }
        // Geometry alone (no intent) also finds the scale.
        assert!(matches!(classify_modification(&before, &after, &[h], GripIntent::Unknown), Some(SemanticClass::Scale { .. })));
    }

    #[test]
    fn scale_about_a_non_grip_center_is_detected() {
        // Scale x3 about (1, 1), a point that is not any grip: the correspondence lines
        // intersect at the center.
        let (before, h) = drawing_with(line(Vec3::new(2.0, 1.0, 0.0), Vec3::new(1.0, 2.0, 0.0)));
        let mut after = before.clone();
        // (2,1) -> (4,1); (1,2) -> (1,4); midpoint (1.5,1.5) -> (2.5,2.5).
        after.model.modify(h, |e| e.kind = line(Vec3::new(4.0, 1.0, 0.0), Vec3::new(1.0, 4.0, 0.0)));
        match classify_modification(&before, &after, &[h], GripIntent::Scale).unwrap() {
            SemanticClass::Scale { center, factor } => {
                assert!(vec_near(center, Vec3::new(1.0, 1.0, 0.0)), "center {center:?}");
                assert!((factor - 3.0).abs() < 1e-9, "factor {factor}");
            }
            other => panic!("expected Scale, got {other:?}"),
        }
    }

    #[test]
    fn scale_with_z_change_is_not_mislabeled() {
        // A Z change never fits the planar scale verification: it must not be labeled Scale.
        let (before, h) = drawing_with(line(Vec3::new(1.0, 0.0, 0.0), Vec3::new(2.0, 0.0, 0.0)));
        let mut after = before.clone();
        after.model.modify(h, |e| e.kind = line(Vec3::new(2.0, 0.0, 5.0), Vec3::new(4.0, 0.0, 5.0)));
        let class = classify_modification(&before, &after, &[h], GripIntent::Scale).unwrap();
        assert!(!matches!(class, SemanticClass::Scale { .. }), "got {class:?}");
    }

    #[test]
    fn property_only_change_has_no_class_and_no_details() {
        let (before, h) = drawing_with(line(Vec3::ZERO, Vec3::X));
        let mut after = before.clone();
        after.model.modify(h, |e| e.common.layer = "Other".into());
        assert!(classify_modification(&before, &after, &[h], GripIntent::Unknown).is_none());
        assert!(derive_details(&before, &after, &[h], GripIntent::Unknown).is_none());
    }

    #[test]
    fn derive_details_records_line_and_circle_creation() {
        let (before, _) = drawing_with(line(Vec3::ZERO, Vec3::X));
        let mut after = before.clone();
        let h = after.add(&Space::Model, Common::default(), line(Vec3::new(1.0, 2.0, 3.0), Vec3::new(4.0, 5.0, 6.0))).unwrap();
        match derive_details(&before, &after, &[h], GripIntent::Unknown).unwrap() {
            OpDetails::Line { a, b } => {
                assert!(vec_near(a, Vec3::new(1.0, 2.0, 3.0)));
                assert!(vec_near(b, Vec3::new(4.0, 5.0, 6.0)));
            }
            other => panic!("expected Line details, got {other:?}"),
        }
        let h2 = after.add(&Space::Model, Common::default(), circle(Vec3::new(1.0, 1.0, 0.0), 2.5)).unwrap();
        let before2 = after.clone();
        let mut after2 = before2.clone();
        let h3 = after2.add(&Space::Model, Common::default(), circle(Vec3::new(3.0, 3.0, 0.0), 1.5)).unwrap();
        match derive_details(&before2, &after2, &[h3], GripIntent::Unknown).unwrap() {
            OpDetails::Circle { center, radius, .. } => {
                assert!(vec_near(center, Vec3::new(3.0, 3.0, 0.0)));
                assert!((radius - 1.5).abs() < 1e-12);
            }
            other => panic!("expected Circle details, got {other:?}"),
        }
        let _ = h2;
    }

    #[test]
    fn derive_details_records_move_vector_and_delete() {
        let (before, h) = drawing_with(line(Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0)));
        let mut after = before.clone();
        after.model.modify(h, |e| e.kind = line(Vec3::new(1.0, 2.0, 3.0), Vec3::new(11.0, 2.0, 3.0)));
        match derive_details(&before, &after, &[h], GripIntent::Move).unwrap() {
            OpDetails::Move { vector, point_before, point_after } => {
                assert!(vec_near(vector, Vec3::new(1.0, 2.0, 3.0)));
                assert!(vec_near(point_after - point_before, vector));
            }
            other => panic!("expected Move details, got {other:?}"),
        }
        // Delete: remove the entity.
        let mut after2 = before.clone();
        after2.model.remove(h);
        match derive_details(&before, &after2, &[h], GripIntent::Unknown).unwrap() {
            OpDetails::Delete { entities } => {
                assert_eq!(entities.len(), 1);
                assert_eq!(entities[0].kind, "Line");
                assert!(entities[0].summary.contains("->"), "summary {:?}", entities[0].summary);
            }
            other => panic!("expected Delete details, got {other:?}"),
        }
    }
}
