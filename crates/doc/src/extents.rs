//! Approximate entity bounds (used for extents, zoom and selection pre-filtering).

use std::collections::HashMap;

use cadcraft_geom::{Arc, Bounds2, EPS, Mat4, Polyline, Vec2, Vec3, bulge_to_arc, ccw_sweep};

use crate::{Drawing, Entity, EntityKind, LwPolyline, Prim};

/// Nested block references deeper than this are ignored (cyclic or hostile files).
pub const MAX_BLOCK_DEPTH: usize = 16;

/// Bounds of a single-line TEXT / ATTDEF / ATTRIB of `len` characters, following its justification
/// the same way the renderer places it (the stroke font is about 0.88 of the height per character).
fn text_box(t: &crate::Text, len: usize) -> Bounds2 {
    use crate::{HAlign, VAlign};
    let w = t.height * 0.9 * t.width_factor.abs().max(0.01) * len.max(1) as f64;
    // Justified text (TL, ML and BL too) hangs from its alignment point (DXF group 11).
    let origin = t.justify_point();
    let dx = match t.halign {
        HAlign::Left | HAlign::Aligned | HAlign::Fit => 0.0,
        HAlign::Center | HAlign::Middle => -w / 2.0,
        HAlign::Right => -w,
    };
    let dy = match (t.halign, t.valign) {
        (HAlign::Middle, _) => -t.height / 2.0,
        (_, VAlign::Baseline) => 0.0,
        (_, VAlign::Bottom) => t.height / 3.0,
        (_, VAlign::Middle) => -t.height / 2.0,
        (_, VAlign::Top) => -t.height,
    };
    let local = [Vec2::new(dx, dy), Vec2::new(dx + w, dy), Vec2::new(dx + w, dy + t.height), Vec2::new(dx, dy + t.height)];
    Bounds2::from_points(local.map(|p| origin + p.rotate(t.rotation)))
}

/// Whether an entity inside a block definition shows: its own invisible flag and its layer count,
/// as when drawing. Dimensional constraints of dynamic blocks (layer `*ADSK_CONSTRAINTS`) and the
/// entities a visibility state hides are invisible this way, and they sit far from the block's
/// geometry in real drawings. Layer "0" takes the insert's layer, which the caller has checked.
fn in_block_visible(d: &Drawing, e: &Entity) -> bool {
    // Attribute definitions are not drawn in an insert (its attribs are, see below).
    !matches!(e.kind, EntityKind::AttDef(_))
        && e.common.visible
        && (e.common.layer == "0" || d.layer(&e.common.layer).is_none_or(crate::Layer::visible))
}

/// A text that draws no glyph (empty, or only blanks and non-breaking spaces) takes no room.
fn blank(s: &str) -> bool {
    s.replace("\\~", " ").chars().all(char::is_whitespace)
}

/// Approximate box of an MTEXT, from its attachment point, width and line count.
fn mtext_box(t: &crate::MText) -> Bounds2 {
    let lines = t.contents.split("\\P").count().max(1);
    let longest = t.contents.split("\\P").map(|l| l.chars().count()).max().unwrap_or(1);
    let mut w = if t.width > 0.0 { t.width } else { t.height * 0.8 * longest as f64 };
    let mut h = t.height * 1.66 * lines as f64;
    if let Some(c) = t.columns.as_ref().filter(|_| t.width > 0.0) {
        // Columns side by side, the text flowing down each in turn.
        w = c.total_width(t.width);
        h = if c.max_height() > 0.0 { c.max_height() } else { h };
    }
    let (dx, dy) = match t.attach {
        2 | 5 | 8 => (-w / 2.0, 0.0),
        3 | 6 | 9 => (-w, 0.0),
        _ => (0.0, 0.0),
    };
    let top = match t.attach {
        4..=6 => h / 2.0,
        7..=9 => h,
        _ => 0.0,
    };
    let o = t.insert.xy();
    let pts = [Vec2::new(dx, top + dy), Vec2::new(dx + w, top + dy), Vec2::new(dx + w, top - h + dy), Vec2::new(dx, top - h + dy)]
        .map(|p| o + p.rotate(t.rotation));
    Bounds2::from_points(pts)
}

pub fn entity_bounds(d: &Drawing, e: &Entity, depth: usize) -> Bounds2 {
    // A top-level annotative object measures as it draws at the current annotation scale.
    if depth == 0 {
        match d.anno_draw(e) {
            crate::AnnoDraw::Plain => {}
            crate::AnnoDraw::Hidden => return Bounds2::EMPTY,
            crate::AnnoDraw::Scaled(f) => return bounds_in(d, &crate::anno_scaled(e, f), 0, &mut HashMap::new()),
        }
    }
    bounds_in(d, e, depth, &mut HashMap::new())
}

/// [`entity_bounds`] with the bounds of block contents (in block coordinates) already computed,
/// by block name and depth: every further reference to a block at that depth reuses them instead of
/// expanding the block again, so nested or self-referencing blocks cost at most one pass over each
/// definition per depth instead of one per reference (which grows exponentially with the nesting
/// depth). The depth is part of the key because [`MAX_BLOCK_DEPTH`] cuts a deep visit short: its
/// bounds must not stand in for a shallower reference to the same block (#706).
fn bounds_in<'a>(d: &'a Drawing, e: &Entity, depth: usize, blocks: &mut HashMap<(&'a str, usize), Bounds2>) -> Bounds2 {
    match &e.kind {
        EntityKind::Table(t) if t.is_broken() => t.bounds(),
        EntityKind::Text(t) if blank(&t.value) => Bounds2::EMPTY,
        EntityKind::MText(t) if blank(&t.contents) => Bounds2::EMPTY,
        EntityKind::Text(t) => text_box(t, t.value.chars().count()),
        EntityKind::AttDef(a) => text_box(&a.text, a.tag.chars().count()),
        EntityKind::MText(t) => mtext_box(t),
        EntityKind::Insert(ins) => {
            if depth >= MAX_BLOCK_DEPTH {
                return Bounds2::EMPTY;
            }
            // A reference to a missing block (an unloaded xref, a purged definition) or to an empty
            // one draws nothing, so it contributes nothing: ZOOM Extents must not fly off to its
            // insertion point. Attributes below still count.
            let mut b = Bounds2::EMPTY;
            if let Some(blk) = d.block(&ins.block) {
                let m = ins.transform(blk.base.xy());
                let inner = match blocks.get(&(blk.name.as_str(), depth)) {
                    Some(b) => *b,
                    None => {
                        let mut inner = Bounds2::EMPTY;
                        for be in blk.entities.iter().filter(|be| in_block_visible(d, be)) {
                            inner = inner.union(&bounds_in(d, be, depth + 1, blocks));
                        }
                        blocks.insert((blk.name.as_str(), depth), inner);
                        inner
                    }
                };
                b = if inner.is_empty() { Bounds2::EMPTY } else { Bounds2::from_points(inner.corners().map(|c| m.apply(c))) };
                if ins.cols > 1 || ins.rows > 1 {
                    let off =
                        Vec2::new(ins.col_spacing * f64::from(ins.cols.saturating_sub(1)), ins.row_spacing * f64::from(ins.rows.saturating_sub(1)))
                            .rotate(ins.rotation);
                    b = b.union(&Bounds2::from_points(b.corners().map(|c| c + off)));
                }
            }
            for a in &ins.attribs {
                if !a.invisible {
                    b = b.union(&match a.multiline_text() {
                        Some(m) => mtext_box(&m),
                        None => text_box(&a.text, a.text.value.chars().count()),
                    });
                }
            }
            b
        }
        EntityKind::Dimension(dm) => {
            let pts: Vec<Vec2> = match dm.kind {
                crate::DimKind::Linear { .. } | crate::DimKind::Aligned | crate::DimKind::ArcLength => vec![dm.defpt.xy(), dm.p13.xy(), dm.p14.xy()],
                crate::DimKind::Radius | crate::DimKind::Diameter => vec![dm.defpt.xy(), dm.p15.xy()],
                crate::DimKind::Angular3P => vec![dm.defpt.xy(), dm.p13.xy(), dm.p14.xy(), dm.p15.xy()],
                crate::DimKind::Angular => vec![dm.defpt.xy(), dm.p13.xy(), dm.p14.xy(), dm.p15.xy(), dm.p16.xy()],
                crate::DimKind::Ordinate { .. } => vec![dm.p13.xy(), dm.p14.xy()],
            };
            let mut b = Bounds2::from_points(pts);
            if dm.user_text_pos {
                b.add(dm.text_mid.xy());
            }
            // Room for text and arrows.
            // The same scale the dimension's geometry uses.
            let th = d
                .dim_style(&dm.style)
                .map(|s| {
                    let s = s.with_overrides(&dm.overrides);
                    s.text_height * s.effective_scale(d.header.f64("DIMSCALE", 1.0))
                })
                .unwrap_or(0.18 * d.header.f64("DIMSCALE", 1.0).max(1e-9));
            b = b.expand(th * 2.5);
            if let Some(blk) = dm.block.as_ref().and_then(|n| d.block(n))
                && depth < MAX_BLOCK_DEPTH
            {
                // Reuse the shared block-bounds cache (as the Insert branch does) so a dimension
                // block with branching or self-referencing children costs one pass per definition
                // per depth, not one per reference (which grows exponentially) (CWE-400).
                let inner = match blocks.get(&(blk.name.as_str(), depth)) {
                    Some(cached) => *cached,
                    None => {
                        let mut inner = Bounds2::EMPTY;
                        for be in blk.entities.iter().filter(|be| in_block_visible(d, be)) {
                            inner = inner.union(&bounds_in(d, be, depth + 1, blocks));
                        }
                        blocks.insert((blk.name.as_str(), depth), inner);
                        inner
                    }
                };
                b = b.union(&inner);
            }
            b
        }
        EntityKind::MLeader(m) => {
            let mut b = Bounds2::from_points(m.leaders.iter().flatten().map(|v| v.xy()).chain(std::iter::once(m.landing.xy())));
            if let Some(t) = &m.text {
                b.add(t.insert.xy());
                if !blank(&t.contents) {
                    b = b.union(&mtext_box(t));
                }
            }
            if let Some(ins) = &m.block {
                let be = Entity { handle: e.handle, common: e.common.clone(), kind: EntityKind::Insert(ins.clone()) };
                b = b.union(&bounds_in(d, &be, depth, blocks));
            }
            b
        }
        EntityKind::Table(t) => {
            let w: f64 = t.col_widths.iter().sum();
            let h: f64 = t.row_heights.iter().sum();
            Bounds2::new(t.insert.xy(), t.insert.xy() + Vec2::new(w, -h))
        }
        // Text widths estimated like `text_box`; the renderer measures the font.
        EntityKind::Tolerance(t) => t.layout(d, &|s, h| h * 0.9 * s.chars().count() as f64).bounds,
        EntityKind::Image(i) => {
            let o = i.insert.xy();
            let u = i.u.xy() * i.size.x;
            let v = i.v.xy() * i.size.y;
            Bounds2::from_points([o, o + u, o + v, o + u + v])
        }
        EntityKind::Circle(c) if !e.common.extrusion.near(Vec3::Z, 1e-6) => {
            let b3 = circle_bounds3(c.center, c.radius, e.common.extrusion);
            if b3.is_empty() { Bounds2::EMPTY } else { Bounds2::new(b3.min.xy(), b3.max.xy()) }
        }
        EntityKind::Arc(a) if !e.common.extrusion.near(Vec3::Z, 1e-6) => {
            let b3 = arc_bounds3(a.center, a.radius, a.start, a.end, e.common.extrusion);
            if b3.is_empty() { Bounds2::EMPTY } else { Bounds2::new(b3.min.xy(), b3.max.xy()) }
        }
        EntityKind::LwPolyline(p) if !e.common.extrusion.near(Vec3::Z, 1e-6) => {
            let b3 = lwpolyline_bounds3(p, e.common.extrusion);
            if b3.is_empty() { Bounds2::EMPTY } else { Bounds2::new(b3.min.xy(), b3.max.xy()) }
        }
        EntityKind::Ellipse(el) if !e.common.extrusion.near(Vec3::Z, 1e-6) || el.center.z.abs() > 1e-6 || el.major.z.abs() > 1e-6 => {
            let b3 = ellipse_bounds3(el, e.common.extrusion);
            if b3.is_empty() { Bounds2::EMPTY } else { Bounds2::new(b3.min.xy(), b3.max.xy()) }
        }
        EntityKind::Spline(s) if !e.common.extrusion.near(Vec3::Z, 1e-6) => {
            let b3 = spline_bounds3(s, e.common.extrusion);
            if b3.is_empty() { Bounds2::EMPTY } else { Bounds2::new(b3.min.xy(), b3.max.xy()) }
        }
        EntityKind::LwPolyline(p) => lwpolyline_bounds(p),
        EntityKind::Solid3d(s) => {
            if s.bbox.is_empty() {
                Bounds2::EMPTY
            } else {
                Bounds2::new(s.bbox.min.xy(), s.bbox.max.xy())
            }
        }
        kind => {
            let mut b = Bounds2::EMPTY;
            for p in kind.prims() {
                let pb = match p {
                    Prim::Seg(s) => s.bounds(),
                    Prim::Circle(c) => c.bounds(),
                    Prim::Ellipse(e) => e.bounds(),
                    Prim::Spline(s) => s.bounds(),
                    Prim::Point(p) => Bounds2::from_points([p]),
                    // Infinite lines don't contribute to extents, rays included (as in ZOOM Extents;
                    // real drawings carry stray rays millions of units away).
                    Prim::Infinite { .. } => Bounds2::EMPTY,
                    Prim::Fill(pts) => Bounds2::from_points(pts),
                };
                b = b.union(&pb);
            }
            b
        }
    }
}

/// The polyline's drawn extent: its centre line, widened by the filled band of every segment,
/// with the constant width or each segment's own start/end widths tapering along it, as drawn.
fn lwpolyline_bounds(p: &LwPolyline) -> Bounds2 {
    let mut b = Polyline { vertices: p.vertices.clone(), closed: p.closed }.bounds();
    let n = p.vertices.len();
    let count = if p.closed { n } else { n.saturating_sub(1) };
    // The constant width wins, as when drawing; non-finite or negative widths count as zero.
    let half = |w: f64| if w.is_finite() && w > 0.0 { w / 2.0 } else { 0.0 };
    for i in 0..count {
        let (Some(v), Some(w)) = (p.vertices.get(i), p.vertices.get((i + 1) % n)) else { continue };
        let (h0, h1) = if p.const_width > 0.0 { (half(p.const_width), half(p.const_width)) } else { (half(v.start_width), half(v.end_width)) };
        if h0 == 0.0 && h1 == 0.0 {
            // A thin segment: the centre line already counts.
            continue;
        }
        match bulge_to_arc(v.p, w.p, v.bulge) {
            // A straight segment's band is a trapezoid: its four corners are exact.
            None if !v.p.near(w.p, EPS) => {
                let nrm = (w.p - v.p).normalized().perp();
                for q in [v.p + nrm * h0, v.p - nrm * h0, w.p + nrm * h1, w.p - nrm * h1] {
                    b.add(q);
                }
            }
            None => {}
            // An arc segment: both band edges, sampled finely along the arc with the width
            // interpolated along it, then widened by the sampling tolerance so the curve between
            // samples is inside.
            Some((arc, ccw)) => {
                let outer = arc.radius + h0.max(h1);
                let tol = outer * 1e-4;
                let mut pts = Vec::new();
                Arc { radius: outer, ..arc }.tessellate(tol, &mut pts);
                let last = pts.len().saturating_sub(1).max(1) as f64;
                let mut edges = Bounds2::EMPTY;
                for (k, q) in pts.iter().enumerate() {
                    // The fraction along the segment, which runs against the arc when not ccw.
                    let t = k as f64 / last;
                    let t = if ccw { t } else { 1.0 - t };
                    let h = h0 + (h1 - h0) * t;
                    let dir = (*q - arc.center).normalized();
                    edges.add(arc.center + dir * (arc.radius + h));
                    edges.add(arc.center + dir * (arc.radius - h));
                }
                if !edges.is_empty() {
                    b = b.union(&edges.expand(tol));
                }
            }
        }
    }
    b
}

fn circle_bounds3(center: Vec3, radius: f64, extrusion: Vec3) -> crate::Bounds3 {
    let r = radius.abs();
    let (ax, ay, _) = Mat4::ocs_basis(extrusion);
    let dx = r * ax.x.hypot(ay.x);
    let dy = r * ax.y.hypot(ay.y);
    let dz = r * ax.z.hypot(ay.z);
    let ext = Vec3::new(dx, dy, dz);
    crate::Bounds3::new(center - ext, center + ext)
}

fn arc_bounds3(center: Vec3, radius: f64, start: f64, end: f64, extrusion: Vec3) -> crate::Bounds3 {
    let r = radius.abs();
    let (ax, ay, _) = Mat4::ocs_basis(extrusion);
    let sweep = ccw_sweep(start, end);
    let pt = |a: f64| center + ax * (r * a.cos()) + ay * (r * a.sin());
    let mut b = crate::Bounds3::EMPTY;
    b.add_point(pt(start));
    b.add_point(pt(start + sweep));
    for (kx, ky) in [(ax.x, ay.x), (ax.y, ay.y), (ax.z, ay.z)] {
        if kx * kx + ky * ky > EPS * EPS {
            let t0 = ky.atan2(kx);
            for t in [t0, t0 + std::f64::consts::PI] {
                if ccw_sweep(start, t) <= sweep + 1e-9 {
                    b.add_point(pt(t));
                }
            }
        }
    }
    b
}

fn ellipse_bounds3(el: &crate::Ellipse, extrusion: Vec3) -> crate::Bounds3 {
    let n = if extrusion.len() > EPS { extrusion.normalized() } else { Vec3::Z };
    let ax = el.major;
    let ay_dir = n.cross(ax);
    let ay = if ay_dir.len() > EPS { ay_dir.normalized() * (ax.len() * el.ratio) } else { Vec3::ZERO };
    let sweep = ccw_sweep(el.start, el.end);
    if sweep >= std::f64::consts::TAU - 1e-9 || (el.end - el.start).abs() >= std::f64::consts::TAU - 1e-9 || (el.start - el.end).abs() <= 1e-9 {
        let ext = Vec3::new(ax.x.hypot(ay.x), ax.y.hypot(ay.y), ax.z.hypot(ay.z));
        return crate::Bounds3::new(el.center - ext, el.center + ext);
    }
    let pt = |t: f64| el.center + ax * t.cos() + ay * t.sin();
    let mut b = crate::Bounds3::EMPTY;
    b.add_point(pt(el.start));
    b.add_point(pt(el.start + sweep));
    for (kx, ky) in [(ax.x, ay.x), (ax.y, ay.y), (ax.z, ay.z)] {
        if kx * kx + ky * ky > EPS * EPS {
            let t0 = ky.atan2(kx);
            for t in [t0, t0 + std::f64::consts::PI] {
                if ccw_sweep(el.start, t) <= sweep + 1e-9 {
                    b.add_point(pt(t));
                }
            }
        }
    }
    b
}

fn spline_bounds3(s: &cadcraft_geom::Spline, _extrusion: Vec3) -> crate::Bounds3 {
    // DXF SPLINE control points are WCS, so the spatial bounds come straight from the curve's
    // own 3D points, whatever the entity extrusion says. The samples bound the curve up to the
    // tessellation chord error, as the 2D bounds do; the control box is the fallback.
    let mut b = crate::Bounds3::EMPTY;
    let pts = s.tessellate3(1e-3);
    if pts.is_empty() {
        for q in &s.control {
            b.add_point(*q);
        }
    } else {
        for q in pts {
            b.add_point(q);
        }
    }
    b
}

fn lwpolyline_bounds3(p: &LwPolyline, extrusion: Vec3) -> crate::Bounds3 {
    if extrusion.near(Vec3::Z, 1e-6) {
        let b2 = lwpolyline_bounds(p);
        return if b2.is_empty() {
            crate::Bounds3::EMPTY
        } else {
            crate::Bounds3::new(Vec3::new(b2.min.x, b2.min.y, p.elevation), Vec3::new(b2.max.x, b2.max.y, p.elevation))
        };
    }
    let mat = Mat4::ocs(extrusion);
    let to_wcs = |q: Vec2| mat.apply(Vec3::new(q.x, q.y, p.elevation));
    let mut b = crate::Bounds3::EMPTY;
    for v in &p.vertices {
        b.add_point(to_wcs(v.p));
    }
    let n = p.vertices.len();
    let count = if p.closed { n } else { n.saturating_sub(1) };
    let half = |w: f64| if w.is_finite() && w > 0.0 { w / 2.0 } else { 0.0 };
    for i in 0..count {
        let (Some(v), Some(w)) = (p.vertices.get(i), p.vertices.get((i + 1) % n)) else { continue };
        let (h0, h1) = if p.const_width > 0.0 { (half(p.const_width), half(p.const_width)) } else { (half(v.start_width), half(v.end_width)) };
        match bulge_to_arc(v.p, w.p, v.bulge) {
            None => {
                if (h0 > 0.0 || h1 > 0.0) && !v.p.near(w.p, EPS) {
                    let nrm = (w.p - v.p).normalized().perp();
                    for q in [v.p + nrm * h0, v.p - nrm * h0, w.p + nrm * h1, w.p - nrm * h1] {
                        b.add_point(to_wcs(q));
                    }
                }
            }
            Some((arc, ccw)) => {
                let c3 = to_wcs(arc.center);
                b = b.union(&arc_bounds3(c3, arc.radius, arc.start, arc.end, extrusion));
                if h0 > 0.0 || h1 > 0.0 {
                    let outer = arc.radius + h0.max(h1);
                    let tol = outer * 1e-4;
                    let mut pts = Vec::new();
                    Arc { radius: outer, ..arc }.tessellate(tol, &mut pts);
                    let last = pts.len().saturating_sub(1).max(1) as f64;
                    for (k, q) in pts.iter().enumerate() {
                        let t = k as f64 / last;
                        let t = if ccw { t } else { 1.0 - t };
                        let h = h0 + (h1 - h0) * t;
                        let dir = (*q - arc.center).normalized();
                        b.add_point(to_wcs(arc.center + dir * (arc.radius + h)));
                        b.add_point(to_wcs(arc.center + dir * (arc.radius - h)));
                    }
                }
            }
        }
    }
    b
}

pub fn entity_bounds3(d: &Drawing, e: &Entity) -> crate::Bounds3 {
    match &e.kind {
        EntityKind::Circle(c) => circle_bounds3(c.center, c.radius, e.common.extrusion),
        EntityKind::Arc(a) => arc_bounds3(a.center, a.radius, a.start, a.end, e.common.extrusion),
        EntityKind::Ellipse(el) => ellipse_bounds3(el, e.common.extrusion),
        EntityKind::Spline(s) => spline_bounds3(s, e.common.extrusion),
        EntityKind::LwPolyline(p) => lwpolyline_bounds3(p, e.common.extrusion),
        EntityKind::Solid3d(s) => s.bbox,
        // Block references with solids: the height they stand at comes from the solids.
        EntityKind::Insert(_) if crate::Solids::new(d).any_in(e) => {
            let mut b = crate::Bounds3::EMPTY;
            crate::Solids::new(d).visit(e, &mut |i| {
                let of = i.place.bounds(i.solid);
                if !of.is_empty() {
                    b.add_point(of.min);
                    b.add_point(of.max);
                }
            });
            let flat = entity_bounds(d, e, 0);
            if !b.is_empty() && !flat.is_empty() {
                let (lo, hi) = (b.min.z, b.max.z);
                b.add_point(cadcraft_geom::Vec3::new(flat.min.x, flat.min.y, lo));
                b.add_point(cadcraft_geom::Vec3::new(flat.max.x, flat.max.y, hi));
            }
            b
        }
        EntityKind::Face3d(f) => {
            let mut b = crate::Bounds3::EMPTY;
            for c in &f.corners {
                b.add_point(*c);
            }
            b
        }
        EntityKind::Line(l) => {
            let mut b = crate::Bounds3::EMPTY;
            b.add_point(l.a);
            b.add_point(l.b);
            b
        }
        EntityKind::Point(p) => {
            let mut b = crate::Bounds3::EMPTY;
            b.add_point(p.p);
            b
        }
        EntityKind::Polyline3d(p) => {
            let mut b = crate::Bounds3::EMPTY;
            for pt in &p.points {
                b.add_point(*pt);
            }
            b
        }
        EntityKind::Text(t) if !e.common.extrusion.near(cadcraft_geom::Vec3::Z, 1e-6) || t.insert.z.abs() > 1e-6 => {
            let mut b = crate::Bounds3::EMPTY;
            let (ax, ay, _) = cadcraft_geom::Mat4::ocs_basis(e.common.extrusion);
            let w = t.height * 0.9 * t.width_factor.abs().max(0.01) * t.value.chars().count().max(1) as f64;
            let corners = [t.insert, t.insert + ax * w, t.insert + ax * w + ay * t.height, t.insert + ay * t.height];
            for c in corners {
                b.add_point(c);
            }
            b
        }
        _ => {
            let b2 = entity_bounds(d, e, 0);
            if b2.is_empty() {
                crate::Bounds3::EMPTY
            } else {
                crate::Bounds3::new(cadcraft_geom::Vec3::new(b2.min.x, b2.min.y, 0.0), cadcraft_geom::Vec3::new(b2.max.x, b2.max.y, 0.0))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HAlign, Text, VAlign};
    use cadcraft_geom::Vec3;

    fn text(halign: HAlign, valign: VAlign) -> Text {
        Text {
            insert: Vec3::new(0.0, 0.0, 0.0),
            align_pt: Some(Vec3::new(0.0, 0.0, 0.0)),
            height: 1.0,
            value: "HELLO".into(),
            rotation: 0.0,
            width_factor: 1.0,
            oblique: 0.0,
            style: "Standard".into(),
            halign,
            valign,
        }
    }

    fn bounds(kind: EntityKind) -> Bounds2 {
        entity_bounds(&Drawing::default(), &Entity::new(crate::Handle(1), kind), 0)
    }

    #[test]
    fn right_justified_text_is_left_of_alignment_point() {
        let b = bounds(EntityKind::Text(text(HAlign::Right, VAlign::Baseline)));
        // Rendered strokes span x -4.4..0, y 0..1.
        assert!(b.min.x <= -4.4 && b.max.x >= 0.0 && b.max.x < 1.0);
        assert!(b.min.y <= 0.0 && b.max.y >= 1.0);
    }

    #[test]
    fn centered_and_top_left_text_follow_placement() {
        let c = bounds(EntityKind::Text(text(HAlign::Center, VAlign::Baseline)));
        assert!(c.min.x <= -2.2 && c.max.x >= 2.2);
        let tl = bounds(EntityKind::Text(text(HAlign::Left, VAlign::Top)));
        assert!(tl.min.x <= 0.0 && tl.max.x >= 4.4);
        assert!(tl.min.y <= -1.0 && tl.max.y >= 0.0 && tl.max.y < 1.0);
    }

    #[test]
    fn right_justified_attdef_is_left_of_alignment_point() {
        let text = text(HAlign::Right, VAlign::Baseline);
        let a = crate::Attrib {
            tag: "HELLO".into(),
            text,
            invisible: false,
            constant: false,
            prompt: String::new(),
            props: Default::default(),
            multiline: None,
            modes: Default::default(),
        };
        let b = bounds(EntityKind::AttDef(a));
        assert!(b.min.x <= -4.4 && b.max.x < 1.0);
    }

    #[test]
    fn multileader_text_is_inside_its_bounds() {
        let mtext = crate::MText {
            insert: Vec3::new(25.45, 0.0, 0.0),
            height: 5.0,
            width: 0.0,
            attach: 4,
            rotation: 0.0,
            style: "Standard".into(),
            contents: "N".into(),
            line_spacing: 1.0,
            line_spacing_exact: false,
            columns: None,
        };
        let ml = crate::MLeader {
            leaders: vec![vec![Vec3::new(0.0, 0.0, 0.0)]],
            landing: Vec3::new(25.0, 0.0, 0.0),
            dogleg: 0.45,
            text: Some(mtext.clone()),
            style: "Standard".into(),
            arrow_size: 1.0,
            spline: false,
            block: None,
        };
        let b = bounds(EntityKind::MLeader(ml.clone()));
        // The glyph spans x 25.45..28.78, y -2.5..2.5.
        assert!(b.min.x <= 0.0 && b.max.x >= 28.79 && b.min.y <= -2.5 && b.max.y >= 2.5);
        let mut empty = ml;
        empty.text = Some(crate::MText { contents: " ".into(), ..mtext });
        assert!(bounds(EntityKind::MLeader(empty)).max.x < 26.0);
    }

    #[test]
    fn inclined_circle_arc_and_lwpolyline_bounds_oracle() {
        let d = Drawing::default();
        let mut circle = Entity::new(crate::Handle(1), EntityKind::Circle(crate::Circle { center: Vec3::new(0.0, 182.0, 32.0), radius: 2.0 }));
        circle.common.extrusion = Vec3::X;
        let b3 = entity_bounds3(&d, &circle);
        assert!((b3.min.x - 0.0).abs() < 1e-9 && (b3.max.x - 0.0).abs() < 1e-9);
        assert!((b3.min.y - 180.0).abs() < 1e-9 && (b3.max.y - 184.0).abs() < 1e-9);
        assert!((b3.min.z - 30.0).abs() < 1e-9 && (b3.max.z - 34.0).abs() < 1e-9);
        let b2 = entity_bounds(&d, &circle, 0);
        assert!((b2.min.x - 0.0).abs() < 1e-9 && (b2.max.x - 0.0).abs() < 1e-9);
        assert!((b2.min.y - 180.0).abs() < 1e-9 && (b2.max.y - 184.0).abs() < 1e-9);

        let mut arc = Entity::new(
            crate::Handle(2),
            EntityKind::Arc(crate::Arc { center: Vec3::new(0.0, 182.0, 32.0), radius: 2.0, start: 0.0, end: std::f64::consts::FRAC_PI_2 }),
        );
        arc.common.extrusion = Vec3::X;
        let ab3 = entity_bounds3(&d, &arc);
        assert!((ab3.min.x - 0.0).abs() < 1e-9 && (ab3.max.x - 0.0).abs() < 1e-9);
        assert!((ab3.min.y - 182.0).abs() < 1e-9 && (ab3.max.y - 184.0).abs() < 1e-9);
        assert!((ab3.min.z - 32.0).abs() < 1e-9 && (ab3.max.z - 34.0).abs() < 1e-9);

        let mut pl = Entity::new(
            crate::Handle(3),
            EntityKind::LwPolyline(LwPolyline {
                vertices: vec![
                    cadcraft_geom::PolyVertex { p: Vec2::new(0.0, 0.0), ..Default::default() },
                    cadcraft_geom::PolyVertex { p: Vec2::new(4.0, 3.0), ..Default::default() },
                ],
                closed: false,
                const_width: 0.0,
                elevation: 10.0,
                plinegen: false,
            }),
        );
        pl.common.extrusion = Vec3::X;
        let pb3 = entity_bounds3(&d, &pl);
        assert!((pb3.min.x - 10.0).abs() < 1e-9 && (pb3.max.x - 10.0).abs() < 1e-9);
        assert!((pb3.min.y - 0.0).abs() < 1e-9 && (pb3.max.y - 4.0).abs() < 1e-9);
        assert!((pb3.min.z - 0.0).abs() < 1e-9 && (pb3.max.z - 3.0).abs() < 1e-9);
    }

    #[test]
    fn mirrored_ellipse_oracle() {
        let d = Drawing::default();
        let center = Vec3::new(1.0, 2.0, 3.0);
        let major = Vec3::new(6.0, 8.0, 0.0); // |major| = 10
        let ratio = 0.5;
        let extrusion = Vec3::new(0.0, 0.0, -1.0);
        let start = 0.0;
        let end = std::f64::consts::FRAC_PI_2;

        let mut el = Entity::new(crate::Handle(10), EntityKind::Ellipse(crate::Ellipse { center, major, ratio, start, end }));
        el.common.extrusion = extrusion;

        // 1. Normal & semi-axes: minor = (n x major).normalized() * (|major| * ratio) = (4, -3, 0).
        let n = extrusion.normalized();
        assert!(n.near(Vec3::new(0.0, 0.0, -1.0), 1e-12));
        let minor = n.cross(major).normalized() * (major.len() * ratio);
        assert!(minor.near(Vec3::new(4.0, -3.0, 0.0), 1e-12));

        // 2. Parameter sense & endpoints: P(t) = center + major*cos(t) + minor*sin(t)
        //    Sweeps clockwise in XY (right-hand rule around n = (0, 0, -1)).
        let p_start = center + major * start.cos() + minor * start.sin();
        let p_end = center + major * end.cos() + minor * end.sin();
        assert!(p_start.near(Vec3::new(7.0, 10.0, 3.0), 1e-12));
        assert!(p_end.near(Vec3::new(5.0, -1.0, 3.0), 1e-12));

        // 3. Analytical bounds over t in [0, pi/2]:
        //    x(t) = 1 + 6 cos(t) + 4 sin(t) -> interior max at tan(t) = 4/6 => 1 + sqrt(52)
        //    y(t) = 2 + 8 cos(t) - 3 sin(t) -> monotone on [0, pi/2] => [-1, 10]
        let b3 = entity_bounds3(&d, &el);
        let expected_x_max = 1.0 + 6.0_f64.hypot(4.0);
        assert!((b3.min.x - 5.0).abs() < 1e-9);
        assert!((b3.max.x - expected_x_max).abs() < 1e-9);
        assert!((b3.min.y - (-1.0)).abs() < 1e-9);
        assert!((b3.max.y - 10.0).abs() < 1e-9);
        assert!((b3.min.z - 3.0).abs() < 1e-9);
        assert!((b3.max.z - 3.0).abs() < 1e-9);
    }

    #[test]
    fn non_finite_arc_with_tilted_extrusion_keeps_empty_bounds() {
        let d = Drawing::default();
        // A hostile arc whose sample points are all non-finite: arc_bounds3 never adds a
        // point and stays Bounds3::EMPTY (min = +inf, max = -inf). The 2D bounds must remain
        // empty; feeding that box into Bounds2::new would normalize it into an infinite
        // box, which breaks ZOOM Extents and the selection pre-filter.
        let mut arc = Entity::new(
            crate::Handle(1),
            EntityKind::Arc(crate::Arc {
                center: Vec3::new(f64::NAN, f64::NAN, f64::NAN),
                radius: 2.0,
                start: 0.0,
                end: std::f64::consts::FRAC_PI_2,
            }),
        );
        arc.common.extrusion = Vec3::X;
        let b = entity_bounds(&d, &arc, 0);
        assert!(b.is_empty(), "expected empty bounds, got {b:?}");
    }
}
