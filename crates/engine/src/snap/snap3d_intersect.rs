//! Analytical 3D spatial intersection helpers for 3D OSNAP.

use cadcraft_doc::Handle;
use cadcraft_geom::{Vec2, Vec3, angle_in_sweep};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SegKind {
    Finite,
    Ray,
    XLine,
}

#[derive(Clone, Copy)]
pub(super) struct Seg3 {
    pub handle: Handle,
    pub sub_idx: u8,
    pub a: Vec3,
    pub b: Vec3,
    pub kind: SegKind,
}

#[derive(Clone, Copy)]
pub(super) struct Arc3 {
    pub handle: Handle,
    pub sub_idx: u8,
    pub center: Vec3,
    pub u: Vec3,
    pub v: Vec3,
    pub normal: Vec3,
    pub radius: f64,
    pub arc: Option<(f64, f64)>,
}

#[derive(Clone, Copy)]
pub(super) struct Ellipse3 {
    pub handle: Handle,
    pub sub_idx: u8,
    pub center: Vec3,
    pub major: Vec3,
    pub minor: Vec3,
    pub normal: Vec3,
    pub arc: Option<(f64, f64)>,
}

pub(super) fn seg_param_in_range(t: f64, kind: SegKind) -> bool {
    match kind {
        SegKind::Finite => (-1e-9..=1.0 + 1e-9).contains(&t),
        SegKind::Ray => t >= -1e-9,
        SegKind::XLine => t.is_finite(),
    }
}

pub(super) fn clamp_seg_param(t: f64, kind: SegKind) -> f64 {
    match kind {
        SegKind::Finite => t.clamp(0.0, 1.0),
        SegKind::Ray => t.max(0.0),
        SegKind::XLine => t,
    }
}

fn solve_quadratic(a: f64, b: f64, c: f64) -> Vec<f64> {
    if a.abs() <= 1e-18 {
        if b.abs() <= 1e-18 {
            return Vec::new();
        }
        return vec![-c / b];
    }
    let disc = b * b - 4.0 * a * c;
    let scale = (b * b).max(4.0 * (a * c).abs()).max(1.0);
    if disc < -1e-11 * scale {
        return Vec::new();
    }
    if disc <= 1e-11 * scale {
        return vec![-b / (2.0 * a)];
    }
    let s = disc.sqrt();
    let q = if b >= 0.0 { -0.5 * (b + s) } else { -0.5 * (b - s) };
    vec![q / a, c / q]
}

fn point_on_arc3(arc: &Arc3, p: Vec3, tol: f64) -> bool {
    let rel = p - arc.center;
    if rel.dot(arc.normal).abs() > tol {
        return false;
    }
    if (rel.len() - arc.radius).abs() > tol {
        return false;
    }
    if let Some((start, end)) = arc.arc {
        let ang = rel.dot(arc.v).atan2(rel.dot(arc.u));
        return angle_in_sweep(ang, start, end);
    }
    true
}

fn point_on_ellipse3(el: &Ellipse3, p: Vec3, tol: f64) -> bool {
    let rel = p - el.center;
    if rel.dot(el.normal).abs() > tol {
        return false;
    }
    let m2 = el.major.dot(el.major);
    let n2 = el.minor.dot(el.minor);
    if m2 <= 1e-18 || n2 <= 1e-18 {
        return false;
    }
    let x = rel.dot(el.major) / m2;
    let y = rel.dot(el.minor) / n2;
    if (x * x + y * y - 1.0).abs() > 1e-7 {
        return false;
    }
    if let Some((start, end)) = el.arc {
        let ang = y.atan2(x);
        return angle_in_sweep(ang, start, end);
    }
    true
}

fn plane_plane_line(c1: Vec3, n1: Vec3, c2: Vec3, n2: Vec3) -> Option<(Vec3, Vec3)> {
    let cross = n1.cross(n2);
    let cross_len2 = cross.dot(cross);
    if cross_len2 <= 1e-24 {
        return None;
    }
    let dir = cross / cross_len2.sqrt();
    let d1 = c1.dot(n1);
    let d2 = c2.dot(n2);
    let n12 = n1.dot(n2);
    let denom = 1.0 - n12 * n12;
    if denom.abs() <= 1e-18 {
        return None;
    }
    let p0 = (n1 * (d1 - d2 * n12) + n2 * (d2 - d1 * n12)) / denom;
    Some((p0, dir))
}

/// True 3D intersection between two segments/rays/xlines. Returns `None` for skew lines.
pub(super) fn intersect_seg_seg_3d(s1: &Seg3, s2: &Seg3) -> Option<Vec3> {
    let d1 = s1.b - s1.a;
    let d2 = s2.b - s2.a;
    let a = d1.dot(d1);
    let e = d2.dot(d2);
    if a <= 1e-18 || e <= 1e-18 {
        return None;
    }
    let r = s1.a - s2.a;
    let b = d1.dot(d2);
    let c = d1.dot(r);
    let f = d2.dot(r);
    let denom = a * e - b * b;
    if denom.abs() <= 1e-12 * a * e {
        return None;
    }
    let t1 = (b * f - c * e) / denom;
    let t2 = (a * f - b * c) / denom;
    if !seg_param_in_range(t1, s1.kind) || !seg_param_in_range(t2, s2.kind) {
        return None;
    }
    let q1 = s1.a + d1 * clamp_seg_param(t1, s1.kind);
    let q2 = s2.a + d2 * clamp_seg_param(t2, s2.kind);
    let tol = 1e-6 * (1.0 + q1.len().max(q2.len()));
    (q1.dist(q2) <= tol).then_some((q1 + q2) * 0.5)
}

/// True 3D intersection between a segment/ray/xline and a circle/arc.
pub(super) fn intersect_seg_arc_3d(s: &Seg3, arc: &Arc3) -> Vec<Vec3> {
    let d = s.b - s.a;
    let d_len = d.len();
    if d_len <= 1e-12 {
        return Vec::new();
    }
    let tol = 1e-8 * (1.0 + arc.radius);
    let dn = d.dot(arc.normal);
    if dn.abs() <= 1e-9 * d_len {
        if (s.a - arc.center).dot(arc.normal).abs() > tol {
            return Vec::new();
        }
        let oc = s.a - arc.center;
        let ts = solve_quadratic(d.dot(d), 2.0 * oc.dot(d), oc.dot(oc) - arc.radius * arc.radius);
        return ts
            .into_iter()
            .filter(|&t| seg_param_in_range(t, s.kind))
            .map(|t| s.a + d * clamp_seg_param(t, s.kind))
            .filter(|&p| point_on_arc3(arc, p, tol))
            .collect();
    }
    let t = (arc.center - s.a).dot(arc.normal) / dn;
    if !seg_param_in_range(t, s.kind) {
        return Vec::new();
    }
    let p = s.a + d * clamp_seg_param(t, s.kind);
    if point_on_arc3(arc, p, tol) { vec![p] } else { Vec::new() }
}

/// True 3D intersection between two circles/arcs.
pub(super) fn intersect_arc_arc_3d(a: &Arc3, b: &Arc3) -> Vec<Vec3> {
    let tol = 1e-8 * (1.0 + a.radius.max(b.radius));
    if let Some((p0, dir)) = plane_plane_line(a.center, a.normal, b.center, b.normal) {
        let oc = p0 - a.center;
        let ts = solve_quadratic(1.0, 2.0 * oc.dot(dir), oc.dot(oc) - a.radius * a.radius);
        return ts
            .into_iter()
            .map(|t| p0 + dir * t)
            .filter(|&p| point_on_arc3(a, p, tol) && point_on_arc3(b, p, tol))
            .collect();
    }
    // Coplanar or parallel planes.
    if (b.center - a.center).dot(a.normal).abs() > tol {
        return Vec::new();
    }
    let rel = b.center - a.center;
    let c2 = Vec2::new(rel.dot(a.u), rel.dot(a.v));
    let d = c2.len();
    if d <= 1e-12 || d > a.radius + b.radius + tol || d < (a.radius - b.radius).abs() - tol {
        return Vec::new();
    }
    let x = (a.radius * a.radius - b.radius * b.radius + d * d) / (2.0 * d);
    let h2 = (a.radius * a.radius - x * x).max(0.0);
    let h = h2.sqrt();
    let ex = c2 / d;
    let ey = Vec2::new(-ex.y, ex.x);
    let mut out = Vec::new();
    for sign in [1.0, -1.0] {
        if h <= 1e-12 && sign < 0.0 {
            continue;
        }
        let q = ex * x + ey * (sign * h);
        let p = a.center + a.u * q.x + a.v * q.y;
        if point_on_arc3(a, p, tol) && point_on_arc3(b, p, tol) {
            out.push(p);
        }
    }
    out
}

/// True 3D intersection between a segment/ray/xline and an ellipse.
pub(super) fn intersect_seg_ellipse_3d(s: &Seg3, el: &Ellipse3) -> Vec<Vec3> {
    let d = s.b - s.a;
    let d_len = d.len();
    let m2 = el.major.dot(el.major);
    let n2 = el.minor.dot(el.minor);
    if d_len <= 1e-12 || m2 <= 1e-18 || n2 <= 1e-18 {
        return Vec::new();
    }
    let tol = 1e-8 * (1.0 + m2.sqrt().max(n2.sqrt()));
    let dn = d.dot(el.normal);
    if dn.abs() <= 1e-9 * d_len {
        if (s.a - el.center).dot(el.normal).abs() > tol {
            return Vec::new();
        }
        let oc = s.a - el.center;
        let ox = oc.dot(el.major) / m2;
        let oy = oc.dot(el.minor) / n2;
        let dx = d.dot(el.major) / m2;
        let dy = d.dot(el.minor) / n2;
        let ts = solve_quadratic(dx * dx + dy * dy, 2.0 * (ox * dx + oy * dy), ox * ox + oy * oy - 1.0);
        return ts
            .into_iter()
            .filter(|&t| seg_param_in_range(t, s.kind))
            .map(|t| s.a + d * clamp_seg_param(t, s.kind))
            .filter(|&p| point_on_ellipse3(el, p, tol))
            .collect();
    }
    let t = (el.center - s.a).dot(el.normal) / dn;
    if !seg_param_in_range(t, s.kind) {
        return Vec::new();
    }
    let p = s.a + d * clamp_seg_param(t, s.kind);
    if point_on_ellipse3(el, p, tol) { vec![p] } else { Vec::new() }
}

/// True 3D intersection between an ellipse and a circle/arc (non-coplanar).
pub(super) fn intersect_ellipse_arc_3d(el: &Ellipse3, arc: &Arc3) -> Vec<Vec3> {
    let Some((p0, dir)) = plane_plane_line(el.center, el.normal, arc.center, arc.normal) else {
        return Vec::new();
    };
    let tol = 1e-8 * (1.0 + arc.radius);
    let oc = p0 - arc.center;
    let ts = solve_quadratic(1.0, 2.0 * oc.dot(dir), oc.dot(oc) - arc.radius * arc.radius);
    ts.into_iter()
        .map(|t| p0 + dir * t)
        .filter(|&p| point_on_arc3(arc, p, tol) && point_on_ellipse3(el, p, tol))
        .collect()
}

/// True 3D intersection between two ellipses (non-coplanar).
pub(super) fn intersect_ellipse_ellipse_3d(e1: &Ellipse3, e2: &Ellipse3) -> Vec<Vec3> {
    let Some((p0, dir)) = plane_plane_line(e1.center, e1.normal, e2.center, e2.normal) else {
        return Vec::new();
    };
    let m2 = e1.major.dot(e1.major);
    let n2 = e1.minor.dot(e1.minor);
    if m2 <= 1e-18 || n2 <= 1e-18 {
        return Vec::new();
    }
    let tol = 1e-8 * (1.0 + m2.sqrt().max(n2.sqrt()));
    let oc = p0 - e1.center;
    let ox = oc.dot(e1.major) / m2;
    let oy = oc.dot(e1.minor) / n2;
    let dx = dir.dot(e1.major) / m2;
    let dy = dir.dot(e1.minor) / n2;
    let ts = solve_quadratic(dx * dx + dy * dy, 2.0 * (ox * dx + oy * dy), ox * ox + oy * oy - 1.0);
    ts.into_iter()
        .map(|t| p0 + dir * t)
        .filter(|&p| point_on_ellipse3(e1, p, tol) && point_on_ellipse3(e2, p, tol))
        .collect()
}
