//! Planar regions: find the closed boundary around a point from a soup of curves (HATCH pick
//! points, BOUNDARY, REGION).
//!
//! The curves arrive as polylines. Segments are split at every crossing, vertices merged within
//! a tolerance, and the face to the left of the edge hit by a ray from the point is traced by
//! always taking the sharpest left turn.
//!
//! Islands are the connected groups of curves that lie inside that face without touching its
//! boundary; each one contributes the outline of its outside (traced the same way, clockwise
//! around the group), so a square drawn as four separate lines is as much an island as a closed
//! polyline.

use std::collections::HashMap;

use crate::{Bounds2, Line, Vec2, line_line, point_in_polygon, shoelace};

/// Upper bound on input segments.
pub const MAX_SEGMENTS: usize = 400_000;

/// Upper bound on the segment pairs tested against each other, and on the crossings found
/// (hostile input where everything crosses everything).
const MAX_PAIR_TESTS: usize = 20_000_000;
const MAX_CROSSINGS: usize = 4_000_000;

/// Upper bound on islands reported for one boundary (hostile input with many tiny shapes).
pub const MAX_ISLANDS: usize = 4096;

/// Upper bound on open curve ends considered for closing gaps, and on the pairs compared.
const MAX_GAP_ENDS: usize = 50_000;
const MAX_GAP_PAIRS: usize = 5_000_000;

/// The closed boundary around a point and the islands inside it.
#[derive(Clone, Debug, PartialEq)]
pub struct Boundary {
    /// Counter-clockwise outer loop.
    pub outer: Vec<Vec2>,
    /// Groups of curves inside `outer` that don't touch it and don't surround the point.
    pub islands: Vec<Island>,
    /// Indices into the input polylines that make up `outer`, ascending.
    pub outer_sources: Vec<usize>,
}

/// One island: the outside outline of a connected group of curves.
#[derive(Clone, Debug, PartialEq)]
pub struct Island {
    /// Counter-clockwise outline (dangling ends removed).
    pub outline: Vec<Vec2>,
    /// Indices into the input polylines that make up the group, ascending.
    pub sources: Vec<usize>,
}

fn key(p: Vec2, origin: Vec2, q: f64) -> (i64, i64) {
    // The drawing may be georeferenced far from (0, 0). Quantizing absolute
    // coordinates saturates i64 and aliases distinct vertices into one key.
    // Shift to the bounds origin before converting to tolerance-sized bins.
    (((p.x - origin.x) / q).round() as i64, ((p.y - origin.y) / q).round() as i64)
}

/// Bounding boxes of segments in a balanced tree, to find the ones near a segment or a point. Unlike
/// a uniform grid it doesn't depend on how the segments are spread: one stray object far from the
/// drawing would put everything else in a single grid cell.
struct SegTree {
    /// Segment indices, grouped by leaf.
    order: Vec<usize>,
    nodes: Vec<Node>,
}

struct Node {
    min: Vec2,
    max: Vec2,
    /// The leaf's range in `order`, or an inner node's two children.
    leaf: bool,
    a: usize,
    b: usize,
}

impl SegTree {
    const LEAF: usize = 8;

    /// A tree of `segs`, each found from up to `slack` away.
    fn new(segs: &[(Vec2, Vec2)], slack: impl Fn(usize, (Vec2, Vec2)) -> f64) -> SegTree {
        let mut tree = SegTree { order: (0..segs.len()).collect(), nodes: Vec::with_capacity(segs.len() / 2 + 1) };
        if !segs.is_empty() {
            let mut order = std::mem::take(&mut tree.order);
            tree.add(segs, &slack, &mut order, 0);
            tree.order = order;
        }
        tree
    }

    /// Add the node for `items`, which start at `start` in the whole order. Halving the items
    /// bounds the recursion to log2(n).
    fn add(&mut self, segs: &[(Vec2, Vec2)], slack: &impl Fn(usize, (Vec2, Vec2)) -> f64, items: &mut [usize], start: usize) -> usize {
        let bb = Bounds2::from_points(items.iter().filter_map(|&i| Some((i, *segs.get(i)?))).flat_map(|(i, (a, b))| {
            let past = Vec2::new(1.0, 1.0) * slack(i, (a, b));
            [a.min(b) - past, a.max(b) + past]
        }));
        let id = self.nodes.len();
        self.nodes.push(Node { min: bb.min, max: bb.max, leaf: true, a: start, b: start + items.len() });
        if items.len() <= Self::LEAF {
            return id;
        }
        let wide = bb.width() >= bb.height();
        let center = |i: &usize| segs.get(*i).map_or(0.0, |(a, b)| if wide { a.x * 0.5 + b.x * 0.5 } else { a.y * 0.5 + b.y * 0.5 });
        let mid = items.len() / 2;
        items.select_nth_unstable_by(mid, |i, j| center(i).total_cmp(&center(j)));
        let (left, right) = items.split_at_mut(mid);
        let a = self.add(segs, slack, left, start);
        let b = self.add(segs, slack, right, start + mid);
        if let Some(n) = self.nodes.get_mut(id) {
            (n.leaf, n.a, n.b) = (false, a, b);
        }
        id
    }

    /// Call `visit` with every segment of the leaves that the segment `a`–`b` passes within `slack`
    /// of, until it returns false. Returns whether all were visited.
    fn near(&self, a: Vec2, b: Vec2, slack: f64, mut visit: impl FnMut(usize) -> bool) -> bool {
        let mut stack = vec![0usize];
        while let Some(n) = stack.pop().and_then(|i| self.nodes.get(i)) {
            if !segment_meets_box(a, b, n.min, n.max, slack) {
                continue;
            }
            if n.leaf {
                for &i in self.order.get(n.a..n.b).unwrap_or_default() {
                    if !visit(i) {
                        return false;
                    }
                }
            } else {
                stack.push(n.b);
                stack.push(n.a);
            }
        }
        true
    }
}

/// How far past a segment's ends `line_line` still accepts a crossing, with some margin.
fn end_slack(a: Vec2, b: Vec2) -> f64 {
    2e-9 * a.dist(b)
}

/// Whether the segment `a`–`b` passes within about `slack` of the box: their bounds meet, and the
/// box isn't all on one side of the segment's line.
fn segment_meets_box(a: Vec2, b: Vec2, min: Vec2, max: Vec2, slack: f64) -> bool {
    if a.x.min(b.x) > max.x + slack || a.x.max(b.x) < min.x - slack || a.y.min(b.y) > max.y + slack || a.y.max(b.y) < min.y - slack {
        return false;
    }
    let d = b - a;
    let (center, half) = ((min + max) * 0.5, (max - min) * 0.5);
    let reach = (half.x + slack) * d.y.abs() + (half.y + slack) * d.x.abs();
    // Written so that a NaN (overflow on huge coordinates) keeps the box.
    d.cross(center - a).abs().partial_cmp(&(reach * (1.0 + 1e-9))) != Some(std::cmp::Ordering::Greater)
}

struct Graph {
    pts: Vec<Vec2>,
    adj: Vec<Vec<usize>>,
    /// (graph vertex, input polyline) for every input segment: which curve touches which group.
    src: Vec<(usize, usize)>,
    /// The input polyline of every edge (lower vertex index first).
    edge_src: HashMap<(usize, usize), usize>,
}

fn build(polys: &[Vec<Vec2>], tol: f64) -> Option<Graph> {
    let mut segs: Vec<(Vec2, Vec2)> = Vec::new();
    let mut owner: Vec<usize> = Vec::new();
    for (k, pl) in polys.iter().enumerate() {
        for w in pl.windows(2) {
            if let [a, b] = w
                && a.is_finite()
                && b.is_finite()
                && !a.near(*b, tol)
            {
                segs.push((*a, *b));
                owner.push(k);
            }
        }
        if segs.len() > MAX_SEGMENTS {
            return None;
        }
    }
    if segs.is_empty() || segs.len() > MAX_SEGMENTS {
        return None;
    }
    // Split points per segment (parameters).
    let bb = Bounds2::from_points(segs.iter().flat_map(|(a, b)| [*a, *b]));
    let n = segs.len();
    let tree = SegTree::new(&segs, |_, (a, b)| end_slack(a, b));
    let mut splits: Vec<Vec<f64>> = vec![vec![0.0, 1.0]; n];
    let (mut tests, mut crossings) = (0usize, 0usize);
    for (i, si) in segs.iter().enumerate() {
        let li = Line::new(si.0, si.1);
        let within = tree.near(si.0, si.1, end_slack(si.0, si.1), |j| {
            let Some(sj) = segs.get(j).filter(|_| j > i) else { return true };
            tests += 1;
            let lj = Line::new(sj.0, sj.1);
            if let Some(x) = line_line(&li, &lj) {
                crossings += 1;
                if let Some(v) = splits.get_mut(i) {
                    v.push(li.param_of(x).clamp(0.0, 1.0));
                }
                if let Some(v) = splits.get_mut(j) {
                    v.push(lj.param_of(x).clamp(0.0, 1.0));
                }
            }
            tests <= MAX_PAIR_TESTS && crossings <= MAX_CROSSINGS
        });
        if !within {
            return None;
        }
    }
    let mut g = Graph { pts: Vec::new(), adj: Vec::new(), src: Vec::with_capacity(n), edge_src: HashMap::new() };
    let mut index: HashMap<(i64, i64), usize> = HashMap::new();
    let mut vid = |p: Vec2, g: &mut Graph| -> usize {
        let k = key(p, bb.min, tol);
        *index.entry(k).or_insert_with(|| {
            g.pts.push(p);
            g.adj.push(Vec::new());
            g.pts.len() - 1
        })
    };
    for (i, (a, b)) in segs.iter().enumerate() {
        let mut ts = splits.get(i).cloned().unwrap_or_default();
        ts.sort_by(f64::total_cmp);
        ts.dedup_by(|x, y| (*x - *y).abs() < 1e-12);
        let line = Line::new(*a, *b);
        let first = vid(*a, &mut g);
        if let Some(k) = owner.get(i) {
            g.src.push((first, *k));
        }
        for w in ts.windows(2) {
            if let [t0, t1] = w {
                let u = vid(line.at(*t0), &mut g);
                let v = vid(line.at(*t1), &mut g);
                if u != v {
                    if let Some(k) = owner.get(i) {
                        g.edge_src.entry((u.min(v), u.max(v))).or_insert(*k);
                    }
                    if let Some(l) = g.adj.get_mut(u)
                        && !l.contains(&v)
                    {
                        l.push(v);
                    }
                    if let Some(l) = g.adj.get_mut(v)
                        && !l.contains(&u)
                    {
                        l.push(u);
                    }
                }
            }
        }
    }
    Some(g)
}

/// The graph of the curves with gaps of up to `gap` between open ends bridged: each open end
/// joins the nearest other open end within reach.
fn build_gap(polys: &[Vec<Vec2>], tol: f64, gap: f64) -> Option<Graph> {
    let mut g = build(polys, tol.max(1e-12))?;
    if !(gap.is_finite() && gap > tol) {
        return Some(g);
    }
    let mut ends: Vec<(Vec2, usize)> =
        g.adj.iter().enumerate().filter(|(_, ns)| ns.len() == 1).filter_map(|(u, _)| Some((*g.pts.get(u)?, u))).take(MAX_GAP_ENDS).collect();
    ends.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    let mut joined = vec![false; ends.len()];
    let mut budget = MAX_GAP_PAIRS;
    for i in 0..ends.len() {
        let (Some(&(pu, u)), Some(false)) = (ends.get(i), joined.get(i).copied()) else { continue };
        let lo = ends.partition_point(|e| e.0.x < pu.x - gap);
        let mut best: Option<(f64, usize)> = None;
        for (j, &(pv, v)) in ends.iter().enumerate().skip(lo) {
            if pv.x > pu.x + gap || budget == 0 {
                break;
            }
            budget -= 1;
            if j == i || joined.get(j).copied().unwrap_or(true) || g.adj.get(u).is_some_and(|l| l.contains(&v)) {
                continue;
            }
            let d = pu.dist(pv);
            if d <= gap && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, j));
            }
        }
        let Some((_, j)) = best else { continue };
        let Some(&(_, v)) = ends.get(j) else { continue };
        let owner = g.adj.get(u).and_then(|l| l.first()).and_then(|w| g.edge_src.get(&(u.min(*w), u.max(*w))).copied());
        if let Some(l) = g.adj.get_mut(u) {
            l.push(v);
        }
        if let Some(l) = g.adj.get_mut(v) {
            l.push(u);
        }
        if let Some(k) = owner {
            g.edge_src.insert((u.min(v), u.max(v)), k);
        }
        if let Some(f) = joined.get_mut(i) {
            *f = true;
        }
        if let Some(f) = joined.get_mut(j) {
            *f = true;
        }
    }
    Some(g)
}

/// Trace the face left of half-edge u→v (vertex indices), giving up after `max_steps` edges.
fn trace(g: &Graph, u0: usize, v0: usize, max_steps: usize) -> Option<Vec<usize>> {
    let (mut u, mut v) = (u0, v0);
    let mut out = vec![u];
    for _ in 0..max_steps {
        out.push(v);
        let pv = *g.pts.get(v)?;
        let back = (*g.pts.get(u)? - pv).angle();
        let mut best: Option<(f64, usize)> = None;
        for &w in g.adj.get(v)? {
            if w == u && g.adj.get(v).is_some_and(|l| l.len() > 1) {
                continue;
            }
            let a = (*g.pts.get(w)? - pv).angle();
            let mut cw = crate::norm_angle(back - a);
            if cw < 1e-12 {
                cw = crate::TAU;
            }
            if best.is_none_or(|(b, _)| cw < b) {
                best = Some((cw, w));
            }
        }
        let (_, w) = best?;
        u = v;
        v = w;
        if u == u0 && v == v0 {
            out.pop();
            return Some(out);
        }
    }
    None
}

fn points(g: &Graph, ids: &[usize]) -> Option<Vec<Vec2>> {
    ids.iter().map(|&i| g.pts.get(i).copied()).collect()
}

/// The face around `p`, as vertex indices (counter-clockwise).
fn outer_face(g: &Graph, p: Vec2) -> Option<Vec<usize>> {
    // Try hits along a ray to +X from nearest outward, so nested faces resolve to the innermost.
    let mut hits: Vec<(f64, usize, usize)> = Vec::new();
    for (u, ns) in g.adj.iter().enumerate() {
        for &v in ns {
            if u >= v {
                continue;
            }
            let (Some(a), Some(b)) = (g.pts.get(u), g.pts.get(v)) else { continue };
            if (a.y > p.y) != (b.y > p.y) {
                let x = a.x + (b.x - a.x) * (p.y - a.y) / (b.y - a.y);
                if x > p.x {
                    hits.push((x, u, v));
                }
            }
        }
    }
    hits.sort_by(|x, y| x.0.total_cmp(&y.0));
    let max_steps = g.pts.len().saturating_mul(2).max(16);
    for (_, a, b) in hits.into_iter().take(64) {
        let (pa, pb) = (*g.pts.get(a)?, *g.pts.get(b)?);
        let (u, v) = if (pb - pa).cross(p - pa) > 0.0 { (a, b) } else { (b, a) };
        if let Some(ids) = trace(g, u, v, max_steps)
            && ids.len() >= 3
            && let Some(lp) = points(g, &ids)
            && shoelace(&lp) > 0.0
            && point_in_polygon(&lp, p)
        {
            return Some(ids);
        }
    }
    None
}

/// Connected component id of every vertex.
fn components(g: &Graph) -> Vec<usize> {
    let mut comp = vec![usize::MAX; g.pts.len()];
    let mut next = 0;
    let mut stack = Vec::new();
    for start in 0..g.pts.len() {
        if comp.get(start).is_none_or(|c| *c != usize::MAX) {
            continue;
        }
        stack.push(start);
        while let Some(u) = stack.pop() {
            match comp.get_mut(u) {
                Some(c) if *c == usize::MAX => *c = next,
                _ => continue,
            }
            stack.extend(g.adj.get(u).into_iter().flatten().copied());
        }
        next += 1;
    }
    comp
}

/// The graph without dangling ends: vertices of degree one are removed until none remain, so
/// only edges on cycles are left.
fn prune(g: &Graph) -> Graph {
    let mut adj = g.adj.clone();
    let mut stack: Vec<usize> = (0..adj.len()).filter(|&u| adj.get(u).is_some_and(|l| l.len() == 1)).collect();
    while let Some(u) = stack.pop() {
        let Some(l) = adj.get_mut(u) else { continue };
        if l.len() != 1 {
            continue;
        }
        let ns = std::mem::take(l);
        for v in ns {
            if let Some(lv) = adj.get_mut(v) {
                lv.retain(|&w| w != u);
                if lv.len() == 1 {
                    stack.push(v);
                }
            }
        }
    }
    Graph { pts: g.pts.clone(), adj, src: Vec::new(), edge_src: HashMap::new() }
}

/// The outline of the outside of a group of curves on cycles, traced counter-clockwise from its
/// leftmost (then lowest) vertex `u`, giving up after `steps` edges.
fn outside(core: &Graph, u: usize, steps: usize) -> Option<Vec<Vec2>> {
    let pu = *core.pts.get(u)?;
    // Every neighbour lies to the right of the leftmost vertex; the one turned furthest
    // counter-clockwise has the outside of the group on its left.
    let signed = |w: &usize| {
        core.pts.get(*w).map(|q| {
            let a = (*q - pu).angle();
            if a > crate::PI { a - crate::TAU } else { a }
        })
    };
    let w = core.adj.get(u).into_iter().flatten().filter_map(|w| Some((signed(w)?, *w))).max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, w)| w)?;
    let mut lp = trace(core, u, w, steps).and_then(|ids| points(core, &ids))?;
    lp.reverse();
    Some(lp)
}

/// Outlines of the groups of curves inside the face `outer` (vertex indices into `g`).
fn islands(g: &Graph, outer: &[usize], p: Vec2) -> Vec<Island> {
    let comp = components(g);
    let outer_comp: std::collections::HashSet<usize> = outer.iter().filter_map(|&i| comp.get(i).copied()).collect();
    let Some(outer_pts) = points(g, outer) else { return Vec::new() };
    let ob = Bounds2::from_points(outer_pts.iter().copied());
    let core = prune(g);
    // Leftmost (then lowest) vertex still on a cycle, per component.
    let mut start: HashMap<usize, usize> = HashMap::new();
    let mut edges: HashMap<usize, usize> = HashMap::new();
    for (u, ns) in core.adj.iter().enumerate() {
        let (Some(&c), Some(q)) = (comp.get(u), core.pts.get(u)) else { continue };
        if ns.is_empty() || outer_comp.contains(&c) {
            continue;
        }
        *edges.entry(c).or_default() += ns.len();
        let e = start.entry(c).or_insert(u);
        if let Some(b) = core.pts.get(*e)
            && (q.x < b.x || (q.x == b.x && q.y < b.y))
        {
            *e = u;
        }
    }
    let mut sources: HashMap<usize, Vec<usize>> = HashMap::new();
    for &(v, k) in &g.src {
        if let Some(&c) = comp.get(v)
            && start.contains_key(&c)
        {
            sources.entry(c).or_default().push(k);
        }
    }
    let mut starts: Vec<(usize, usize)> = start.into_iter().collect();
    starts.sort_unstable();
    let mut out = Vec::new();
    for (c, u) in starts {
        if out.len() >= MAX_ISLANDS {
            break;
        }
        let Some(&pu) = core.pts.get(u) else { continue };
        if !ob.contains(pu) || !point_in_polygon(&outer_pts, pu) {
            continue;
        }
        let steps = edges.get(&c).copied().unwrap_or(0).saturating_add(4);
        let Some(lp) = outside(&core, u, steps) else { continue };
        let area = shoelace(&lp);
        let ib = Bounds2::from_points(lp.iter().copied());
        if lp.len() < 3 || !area.is_finite() || area <= 0.0 || !ob.contains_box(&ib) || point_in_polygon(&lp, p) {
            continue;
        }
        let mut src = sources.remove(&c).unwrap_or_default();
        src.sort_unstable();
        src.dedup();
        out.push(Island { outline: lp, sources: src });
    }
    out
}

/// The curves with each open end that stops within reach of another curve (`snap` of it: one
/// distance per curve, its flattening tolerance) moved onto that
/// curve (which gains a vertex there), so the two meet exactly. A curve that is flattened
/// into chords (an ellipse, a spline) lies up to the flattening tolerance off the true curve,
/// so a line that ends on the true curve can stop just short of the chords.
pub fn snap_ends(polys: &[Vec<Vec2>], snap: &[f64], tol: f64) -> Vec<Vec<Vec2>> {
    let mut out: Vec<Vec<Vec2>> = polys.to_vec();
    let snap_of = |j: usize| snap.get(j).copied().filter(|s| s.is_finite() && *s > tol).unwrap_or(0.0);
    if !(0..polys.len()).any(|j| snap_of(j) > 0.0) {
        return out;
    }
    // build() refuses this input anyway.
    let total: usize = polys.iter().map(|p| p.len().saturating_sub(1)).sum();
    if total > MAX_SEGMENTS {
        return out;
    }
    // Every finite segment, with its polyline and its index there.
    let mut segs: Vec<(Vec2, Vec2)> = Vec::with_capacity(total);
    let mut place: Vec<(usize, usize)> = Vec::with_capacity(total);
    for (j, pl) in polys.iter().enumerate() {
        for (k, w) in pl.windows(2).enumerate() {
            if let [a, b] = w
                && a.is_finite()
                && b.is_finite()
            {
                segs.push((*a, *b));
                place.push((j, k));
            }
        }
    }
    let tree = SegTree::new(&segs, |i, _| place.get(i).map_or(0.0, |(j, _)| snap_of(*j)).max(tol));
    // (target polyline, segment index, parameter on it, the point) for every vertex to insert.
    let mut inserts: Vec<(usize, usize, f64, Vec2)> = Vec::new();
    let mut budget = MAX_GAP_PAIRS;
    'ends: for (i, pl) in polys.iter().enumerate() {
        let (Some(&first), Some(&last)) = (pl.first(), pl.last()) else { continue };
        if pl.len() < 2 || first.near(last, tol) {
            continue;
        }
        for at_end in [false, true] {
            let e = if at_end { last } else { first };
            if !e.is_finite() {
                continue;
            }
            let mut best: Option<(f64, usize, usize, f64, Vec2)> = None;
            let mut touching = false;
            let within = tree.near(e, e, 0.0, |s| {
                let (Some(&(a, b)), Some(&(j, k))) = (segs.get(s), place.get(s)) else { return true };
                if j == i {
                    return true;
                }
                budget -= 1;
                let line = Line::new(a, b);
                let t = line.param_of(e).clamp(0.0, 1.0);
                let q = line.at(t);
                let d = q.dist(e);
                if d <= tol {
                    touching = true;
                } else if d <= snap_of(j) && best.is_none_or(|(bd, bj, bk, ..)| d < bd || (d == bd && (j, k) < (bj, bk))) {
                    best = Some((d, j, k, t, q));
                }
                budget > 0
            });
            if !within {
                break 'ends;
            }
            let Some((_, j, k, t, q)) = best.filter(|_| !touching) else { continue };
            let Some(slot) = out.get_mut(i).and_then(|v| if at_end { v.last_mut() } else { v.first_mut() }) else { continue };
            *slot = q;
            let ends = polys.get(j).and_then(|o| o.get(k).zip(o.get(k + 1)));
            if let Some((&a, &b)) = ends
                && !q.near(a, tol)
                && !q.near(b, tol)
            {
                inserts.push((j, k, t, q));
            }
        }
    }
    // Later segments and larger parameters first, so earlier indices stay valid.
    inserts.sort_by(|x, y| y.0.cmp(&x.0).then(y.1.cmp(&x.1)).then(y.2.total_cmp(&x.2)));
    for (j, k, _, q) in inserts {
        if let Some(v) = out.get_mut(j)
            && k < v.len()
        {
            v.insert(k + 1, q);
        }
    }
    out
}

/// The closed loop enclosing `p`, counter-clockwise, or `None`.
pub fn enclosing_loop(polys: &[Vec<Vec2>], p: Vec2, tol: f64) -> Option<Vec<Vec2>> {
    enclosing_loop_gap(polys, p, tol, 0.0)
}

/// [`enclosing_loop`], with gaps of up to `gap` between curve ends closed (HPGAPTOL).
pub fn enclosing_loop_gap(polys: &[Vec<Vec2>], p: Vec2, tol: f64, gap: f64) -> Option<Vec<Vec2>> {
    let g = build_gap(polys, tol, gap)?;
    points(&g, &outer_face(&g, p)?)
}

/// The closed loop enclosing `p` plus the islands inside it, or `None` when `p` isn't enclosed.
pub fn boundary_at(polys: &[Vec<Vec2>], p: Vec2, tol: f64) -> Option<Boundary> {
    boundary_at_gap(polys, p, tol, 0.0)
}

/// [`boundary_at`], with gaps of up to `gap` between curve ends closed (HPGAPTOL).
pub fn boundary_at_gap(polys: &[Vec<Vec2>], p: Vec2, tol: f64, gap: f64) -> Option<Boundary> {
    let g = build_gap(polys, tol, gap)?;
    let ids = outer_face(&g, p)?;
    let outer = points(&g, &ids)?;
    let islands = islands(&g, &ids, p);
    let mut outer_sources: Vec<usize> =
        ids.iter().zip(ids.iter().cycle().skip(1)).filter_map(|(&u, &v)| g.edge_src.get(&(u.min(v), u.max(v))).copied()).collect();
    outer_sources.sort_unstable();
    outer_sources.dedup();
    Some(Boundary { outer, islands, outer_sources })
}

/// The outside outline of curves that together enclose an area (counter-clockwise, dangling
/// ends removed), or `None` when they enclose nothing or form more than one separate group.
/// Gaps of up to `gap` between curve ends are closed (HPGAPTOL).
pub fn outline(polys: &[Vec<Vec2>], tol: f64, gap: f64) -> Option<Vec<Vec2>> {
    let g = build_gap(polys, tol, gap)?;
    let core = prune(&g);
    let comp = components(&core);
    let mut start: Option<usize> = None;
    let mut group: Option<usize> = None;
    let mut edges = 0usize;
    for (u, ns) in core.adj.iter().enumerate() {
        if ns.is_empty() {
            continue;
        }
        let c = comp.get(u).copied()?;
        if group.is_some_and(|g| g != c) {
            return None;
        }
        group = Some(c);
        edges = edges.saturating_add(ns.len());
        let q = core.pts.get(u)?;
        if start.and_then(|s| core.pts.get(s)).is_none_or(|b| q.x < b.x || (q.x == b.x && q.y < b.y)) {
            start = Some(u);
        }
    }
    let lp = outside(&core, start?, edges.saturating_add(4))?;
    (lp.len() >= 3 && shoelace(&lp) > 0.0).then_some(lp)
}

/// A point strictly inside a closed polygon (either orientation), for re-finding the face a
/// loop encloses: the middle of the widest span of a horizontal line through it.
pub fn interior_point(poly: &[Vec2]) -> Option<Vec2> {
    let b = Bounds2::from_points(poly.iter().copied().filter(|p| p.is_finite()));
    if poly.len() < 3 || b.is_empty() || b.height() <= 0.0 {
        return None;
    }
    let mut best: Option<(f64, Vec2)> = None;
    for f in [0.5, 0.381_966, 0.618_034, 0.25, 0.75] {
        let y = b.min.y + b.height() * f;
        let mut xs: Vec<f64> = Vec::new();
        for (a, c) in poly.iter().zip(poly.iter().cycle().skip(1)) {
            if (a.y > y) != (c.y > y) {
                xs.push(a.x + (c.x - a.x) * (y - a.y) / (c.y - a.y));
            }
        }
        xs.sort_by(f64::total_cmp);
        for [x0, x1] in xs.as_chunks::<2>().0 {
            let width = x1 - x0;
            if width.is_finite() && best.is_none_or(|(bw, _)| width > bw) {
                best = Some((width, Vec2::new((x0 + x1) / 2.0, y)));
            }
        }
    }
    best.filter(|(w, _)| *w > 0.0).map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x0: f64, y0: f64, s: f64) -> Vec<Vec2> {
        vec![Vec2::new(x0, y0), Vec2::new(x0 + s, y0), Vec2::new(x0 + s, y0 + s), Vec2::new(x0, y0 + s), Vec2::new(x0, y0)]
    }

    #[test]
    fn finds_square_around_point() {
        let l = enclosing_loop(&[square(0.0, 0.0, 10.0)], Vec2::new(5.0, 5.0), 1e-9).unwrap();
        assert!((shoelace(&l) - 100.0).abs() < 1e-9);
    }

    /// Rooms of 10 × 10 in an `n` × `n` plan.
    fn plan(n: usize) -> Vec<Vec<Vec2>> {
        let size = n as f64 * 10.0;
        let lines = (0..=n).map(|i| i as f64 * 10.0);
        lines.flat_map(|c| [vec![Vec2::new(c, 0.0), Vec2::new(c, size)], vec![Vec2::new(0.0, c), Vec2::new(size, c)]]).collect()
    }

    #[test]
    fn a_stray_object_far_away_does_not_hide_the_boundary() {
        let mut polys = plan(20);
        // Furniture, so there are thousands of segments in the plan.
        for i in 0..100 {
            for j in 0..100 {
                let p = Vec2::new(f64::from(i) * 2.0 + 0.5, f64::from(j) * 2.0 + 0.5);
                polys.push(vec![p, p + Vec2::new(1.0, 0.0)]);
            }
        }
        polys.push(vec![Vec2::new(1e7, 1e7), Vec2::new(1e7 + 10.0, 1e7)]);
        let l = enclosing_loop(&polys, Vec2::new(105.0, 105.2), 1e-6).expect("the room around the point");
        assert!((shoelace(&l) - 100.0).abs() < 1e-6, "{}", shoelace(&l));
    }

    #[test]
    fn a_long_diagonal_is_split_by_everything_it_crosses() {
        let n = 200;
        let mut polys = plan(n);
        for i in 0..n * 100 {
            // Short marks outside the plan, only to make the drawing large.
            let p = Vec2::new((i % 200) as f64 * 10.0, -10.0 - (i / 200) as f64);
            polys.push(vec![p, p + Vec2::new(1.0, 0.0)]);
        }
        let size = n as f64 * 10.0;
        polys.push(vec![Vec2::new(0.0, 0.0), Vec2::new(size, size)]);
        // The diagonal cuts each room on its way in two triangles.
        for k in [0, 1, 50, 99, 133, 199] {
            let corner = Vec2::new(1.0, 1.0) * (f64::from(k) * 10.0);
            let l = enclosing_loop(&polys, corner + Vec2::new(7.0, 2.0), 1e-6).expect("half a room");
            assert!((shoelace(&l) - 50.0).abs() < 1e-6, "room {k}: {}", shoelace(&l));
        }
    }

    #[test]
    fn boundaries_at_large_world_coordinates_keep_distinct_vertices() {
        // Absolute-position / tolerance is beyond i64::MAX for this normal
        // georeferenced drawing; the old key collapsed every square corner.
        let origin = 1e12;
        let outline = square(origin, origin, 100.0);
        let picked = Vec2::new(origin + 50.0, origin + 50.0);
        let found = enclosing_loop(&[outline], picked, 1e-9).expect("large-coordinate boundary");
        assert_eq!(found.len(), 4);
        assert!((shoelace(&found) - 10_000.0).abs() < 1e-5);

        // Island detection uses the same graph and must preserve its loop.
        let result = boundary_at(&[square(origin, origin, 100.0)], picked, 1e-9).expect("boundary with islands");
        assert_eq!(result.outer.len(), 4);
        assert!(result.islands.is_empty());
    }

    #[test]
    fn crossing_lines_make_faces() {
        // A square cut by a diagonal: the face is a triangle.
        let polys = vec![square(0.0, 0.0, 10.0), vec![Vec2::new(0.0, 0.0), Vec2::new(10.0, 10.0)]];
        let l = enclosing_loop(&polys, Vec2::new(7.0, 2.0), 1e-9).unwrap();
        assert!((shoelace(&l) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn overlapping_separate_lines() {
        // Four separate lines that overshoot each other (typical hand drafting).
        let polys = vec![
            vec![Vec2::new(-1.0, 0.0), Vec2::new(11.0, 0.0)],
            vec![Vec2::new(10.0, -1.0), Vec2::new(10.0, 6.0)],
            vec![Vec2::new(11.0, 5.0), Vec2::new(-1.0, 5.0)],
            vec![Vec2::new(0.0, 6.0), Vec2::new(0.0, -1.0)],
        ];
        let l = enclosing_loop(&polys, Vec2::new(3.0, 3.0), 1e-9).unwrap();
        assert!((shoelace(&l) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn open_shape_has_no_boundary() {
        let polys = vec![vec![Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0), Vec2::new(10.0, 10.0)]];
        assert!(enclosing_loop(&polys, Vec2::new(5.0, 2.0), 1e-9).is_none());
        assert!(enclosing_loop(&[], Vec2::ZERO, 1e-9).is_none());
    }

    #[test]
    fn innermost_of_nested() {
        let polys = vec![square(0.0, 0.0, 10.0), square(2.0, 2.0, 2.0)];
        let l = enclosing_loop(&polys, Vec2::new(3.0, 3.0), 1e-9).unwrap();
        assert!((shoelace(&l) - 4.0).abs() < 1e-9);
        let outer = enclosing_loop(&polys, Vec2::new(8.0, 8.0), 1e-9).unwrap();
        assert!((shoelace(&outer) - 100.0).abs() < 1e-9);
    }

    fn lines_of(poly: &[Vec2]) -> Vec<Vec<Vec2>> {
        poly.windows(2).map(|w| w.to_vec()).collect()
    }

    #[test]
    fn island_from_separate_lines() {
        // Issue #106: a square drawn as four separate lines inside a rectangle is an island.
        let mut polys = vec![square(0.0, 0.0, 20.0)];
        polys.extend(lines_of(&square(5.0, 5.0, 5.0)));
        let b = boundary_at(&polys, Vec2::new(2.0, 2.0), 1e-9).unwrap();
        assert!((shoelace(&b.outer) - 400.0).abs() < 1e-9);
        assert_eq!(b.islands.len(), 1);
        let isl = &b.islands[0];
        assert!((shoelace(&isl.outline) - 25.0).abs() < 1e-9, "counter-clockwise square");
        assert_eq!(isl.outline.len(), 4);
        assert_eq!(isl.sources, vec![1, 2, 3, 4]);
        // The same square as one closed polyline: same island.
        let b2 = boundary_at(&[square(0.0, 0.0, 20.0), square(5.0, 5.0, 5.0)], Vec2::new(2.0, 2.0), 1e-9).unwrap();
        assert_eq!(b2.islands.len(), 1);
        assert_eq!(b2.islands[0].sources, vec![1]);
        // Picking inside the square gives the square, with no islands.
        let inner = boundary_at(&polys, Vec2::new(7.0, 7.0), 1e-9).unwrap();
        assert!((shoelace(&inner.outer) - 25.0).abs() < 1e-9);
        assert!(inner.islands.is_empty());
    }

    #[test]
    fn island_outline_ignores_dangling_ends_and_inner_edges() {
        let mut polys = vec![square(0.0, 0.0, 20.0)];
        polys.extend(lines_of(&square(5.0, 5.0, 5.0)));
        polys.push(vec![Vec2::new(10.0, 10.0), Vec2::new(13.0, 12.0)]); // tail sticking out
        polys.push(vec![Vec2::new(5.0, 5.0), Vec2::new(10.0, 10.0)]); // diagonal inside
        let b = boundary_at(&polys, Vec2::new(2.0, 2.0), 1e-9).unwrap();
        assert_eq!(b.islands.len(), 1);
        assert!((shoelace(&b.islands[0].outline) - 25.0).abs() < 1e-9);
        assert_eq!(b.islands[0].sources, vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn open_curves_and_attached_lines_are_not_islands() {
        let polys = vec![
            square(0.0, 0.0, 20.0),
            // An open U inside the region.
            vec![Vec2::new(5.0, 10.0), Vec2::new(5.0, 5.0), Vec2::new(10.0, 5.0), Vec2::new(10.0, 10.0)],
            // A closed shape touching the outer boundary is part of the boundary, not an island.
            vec![Vec2::new(20.0, 15.0), Vec2::new(15.0, 15.0), Vec2::new(15.0, 20.0)],
        ];
        let b = boundary_at(&polys, Vec2::new(2.0, 2.0), 1e-9).unwrap();
        assert!(b.islands.is_empty());
        assert!((shoelace(&b.outer) - 375.0).abs() < 1e-9);
    }

    #[test]
    fn nested_islands_and_outside_curves() {
        let mut polys = vec![square(0.0, 0.0, 20.0)];
        polys.extend(lines_of(&square(4.0, 4.0, 10.0)));
        polys.extend(lines_of(&square(6.0, 6.0, 2.0)));
        polys.extend(lines_of(&square(30.0, 0.0, 5.0))); // outside the region
        let b = boundary_at(&polys, Vec2::new(2.0, 2.0), 1e-9).unwrap();
        let mut areas: Vec<f64> = b.islands.iter().map(|i| shoelace(&i.outline)).collect();
        areas.sort_by(f64::total_cmp);
        assert_eq!(areas.len(), 2);
        assert!((areas[0] - 4.0).abs() < 1e-9 && (areas[1] - 100.0).abs() < 1e-9);
        // Between the island and the nested one: the island is the boundary, the nested square
        // its island.
        let mid = boundary_at(&polys, Vec2::new(5.0, 5.0), 1e-9).unwrap();
        assert!((shoelace(&mid.outer) - 100.0).abs() < 1e-9);
        assert_eq!(mid.islands.len(), 1);
    }

    #[test]
    fn hostile_input_does_not_panic() {
        let nan = Vec2::new(f64::NAN, 0.0);
        let inf = Vec2::new(f64::INFINITY, 1.0);
        let mut polys = vec![square(0.0, 0.0, 20.0), vec![nan, inf, Vec2::new(5.0, 5.0)], vec![Vec2::new(3.0, 3.0); 3]];
        polys.extend(lines_of(&square(5.0, 5.0, 5.0)));
        let b = boundary_at(&polys, Vec2::new(2.0, 2.0), 1e-9).unwrap();
        assert_eq!(b.islands.len(), 1);
        assert!(boundary_at(&polys, Vec2::new(f64::NAN, 2.0), 1e-9).is_none());
        // Many islands stay bounded.
        let mut many = vec![square(-1.0, -1.0, 200.0)];
        for i in 0..80 {
            for j in 0..80 {
                many.push(square(f64::from(i) * 2.0, f64::from(j) * 2.0, 1.0));
            }
        }
        let b = boundary_at(&many, Vec2::new(-0.5, -0.5), 1e-9).unwrap();
        assert!(b.islands.len() <= MAX_ISLANDS);
    }

    #[test]
    fn outer_sources_outline_and_interior_point() {
        // A square cut by a diagonal: the triangle picked is made of the square and the diagonal;
        // a far-away line takes no part.
        let polys = vec![square(0.0, 0.0, 10.0), vec![Vec2::new(0.0, 0.0), Vec2::new(10.0, 10.0)], vec![Vec2::new(30.0, 0.0), Vec2::new(40.0, 0.0)]];
        let b = boundary_at(&polys, Vec2::new(7.0, 2.0), 1e-9).unwrap();
        assert_eq!(b.outer_sources, vec![0, 1]);
        // Four separate lines: one outline; an open U and two separate squares have none.
        let l = outline(&lines_of(&square(5.0, 5.0, 5.0)), 1e-9, 0.0).unwrap();
        assert!((shoelace(&l) - 25.0).abs() < 1e-9);
        assert!(outline(&[vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0)]], 1e-9, 0.0).is_none());
        assert!(outline(&[square(0.0, 0.0, 1.0), square(5.0, 5.0, 1.0)], 1e-9, 0.0).is_none());
        // An L shape: the point is inside, also for a clockwise loop.
        let l_shape =
            vec![Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0), Vec2::new(10.0, 1.0), Vec2::new(1.0, 1.0), Vec2::new(1.0, 10.0), Vec2::new(0.0, 10.0)];
        let p = interior_point(&l_shape).unwrap();
        assert!(point_in_polygon(&l_shape, p));
        let rev: Vec<Vec2> = l_shape.iter().rev().copied().collect();
        assert!(point_in_polygon(&rev, interior_point(&rev).unwrap()));
        assert!(interior_point(&[Vec2::ZERO, Vec2::new(1.0, 0.0)]).is_none());
        assert!(interior_point(&[Vec2::new(f64::NAN, 0.0); 4]).is_none());
    }

    #[test]
    fn gap_tolerance_closes_small_gaps() {
        // Four lines with 0.5 gaps at two corners.
        let polys = vec![
            vec![Vec2::new(0.0, 0.0), Vec2::new(9.5, 0.0)],
            vec![Vec2::new(10.0, 0.0), Vec2::new(10.0, 10.0)],
            vec![Vec2::new(10.0, 10.0), Vec2::new(0.0, 10.0)],
            vec![Vec2::new(0.0, 10.0), Vec2::new(0.0, 0.5)],
        ];
        let p = Vec2::new(5.0, 5.0);
        assert!(enclosing_loop(&polys, p, 1e-9).is_none());
        assert!(enclosing_loop_gap(&polys, p, 1e-9, 0.25).is_none(), "gap larger than the tolerance");
        let l = enclosing_loop_gap(&polys, p, 1e-9, 0.6).unwrap();
        assert!((shoelace(&l) - 100.0).abs() < 1e-9, "{}", shoelace(&l));
        let b = boundary_at_gap(&polys, p, 1e-9, 0.6).unwrap();
        assert_eq!(b.outer_sources, vec![0, 1, 2, 3]);
        assert!(outline(&polys, 1e-9, 0.6).is_some());
        // Hostile gaps.
        assert!(enclosing_loop_gap(&polys, p, 1e-9, f64::NAN).is_none());
        assert!(enclosing_loop_gap(&polys, p, 1e-9, f64::INFINITY).is_none());
    }

    #[test]
    fn line_ending_just_short_of_a_chord_is_joined_to_it() {
        // A strip between two verticals and a flattened arc that bows below the ends of the
        // verticals by 0.05 (the verticals stop on the true curve, the chord is lower).
        let top = vec![Vec2::new(0.0, 10.0), Vec2::new(2.0, 10.0)];
        let left = vec![Vec2::new(0.0, 10.0), Vec2::new(0.0, 0.05)];
        let right = vec![Vec2::new(2.0, 10.0), Vec2::new(2.0, 0.05)];
        let chord = vec![Vec2::new(-5.0, 0.0), Vec2::new(5.0, 0.0)];
        let polys = vec![top, left, right, chord];
        let p = Vec2::new(1.0, 5.0);
        assert!(enclosing_loop(&polys, p, 1e-9).is_none());
        let snapped = snap_ends(&polys, &vec![0.1; polys.len()], 1e-9);
        let l = enclosing_loop(&snapped, p, 1e-9).unwrap();
        assert!((shoelace(&l) - 20.0).abs() < 1e-6, "{}", shoelace(&l));
        // Too far away: left alone.
        assert_eq!(snap_ends(&polys, &vec![0.01; polys.len()], 1e-9), polys);
    }

    #[test]
    fn snap_ends_skips_input_over_the_segment_cap() {
        let mut polys: Vec<Vec<Vec2>> = (0..=MAX_SEGMENTS)
            .map(|i| {
                let x = i as f64 * 10.0;
                vec![Vec2::new(x, 0.0), Vec2::new(x, 1.0)]
            })
            .collect();
        polys.push(vec![Vec2::new(0.0, 1.05), Vec2::new(5.0, 1.05)]);
        assert_eq!(snap_ends(&polys, &vec![0.1; polys.len()], 1e-9), polys);
    }
}
