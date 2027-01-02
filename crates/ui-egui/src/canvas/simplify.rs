//! Fewer triangles for a solid that is small on screen: edges are collapsed onto one of their
//! ends while that end stays within a tolerance of the planes of every face it stands in for
//! (quadric error metrics). The result uses only vertices of the original mesh.

use std::collections::HashMap;

use cadcraft_geom::Vec3;

/// Passes over the edges; each removes an independent set, so a ring halves in one or two.
const MAX_PASSES: usize = 24;
/// A triangle may not turn further than this (cosine) when one of its corners moves.
const MIN_TURN: f64 = 0.2;

/// The squared distance to a set of planes, as a symmetric 4×4 matrix.
#[derive(Clone, Copy, Default)]
struct Quadric([f64; 10]);

impl Quadric {
    fn plane(n: Vec3, d: f64) -> Self {
        let (a, b, c) = (n.x, n.y, n.z);
        Self([a * a, a * b, a * c, a * d, b * b, b * c, b * d, c * c, c * d, d * d])
    }

    fn add(&mut self, other: &Self) {
        for (x, y) in self.0.iter_mut().zip(other.0) {
            *x += y;
        }
    }

    fn error(&self, p: Vec3) -> f64 {
        let [aa, ab, ac, ad, bb, bc, bd, cc, cd, dd] = self.0;
        let (x, y, z) = (p.x, p.y, p.z);
        aa * x * x + bb * y * y + cc * z * z + 2.0 * (ab * x * y + ac * x * z + bc * y * z + ad * x + bd * y + cd * z) + dd
    }
}

/// A mesh after collapsing: where each vertex of the original went, and the triangles left.
pub(crate) struct Reduced {
    /// For each original vertex, the vertex that stands for it.
    pub to: Vec<u32>,
    pub triangles: Vec<[u32; 3]>,
}

fn normal(p: &[Vec3], t: [usize; 3]) -> Option<Vec3> {
    let [a, b, c] = t.map(|i| p.get(i).copied());
    let n = (b? - a?).cross(c? - a?);
    (n.len() > 1e-12 && n.is_finite()).then(|| n.normalized())
}

/// Collapse `triangles` over `points` as far as `tolerance` (a distance) allows. The mesh keeps
/// its topology: an edge goes only when its ends share exactly two neighbours.
pub(crate) fn reduce(points: &[Vec3], triangles: &[[u32; 3]], tolerance: f64) -> Reduced {
    let n = points.len();
    // Measure from a vertex of the mesh, so that far-off coordinates keep their precision.
    let origin = points.first().copied().unwrap_or(Vec3::ZERO);
    let p: Vec<Vec3> = points.iter().map(|q| *q - origin).collect();
    let mut tris: Vec<[usize; 3]> = triangles
        .iter()
        .map(|t| t.map(|i| i as usize))
        .filter(|t| t.iter().all(|&i| i < n) && t[0] != t[1] && t[1] != t[2] && t[0] != t[2])
        .collect();
    let mut to: Vec<usize> = (0..n).collect();
    let mut quadric = vec![Quadric::default(); n];
    for &t in &tris {
        let Some(normal) = normal(&p, t) else { continue };
        let Some(a) = p.get(t[0]) else { continue };
        let plane = Quadric::plane(normal, -normal.dot(*a));
        for i in t {
            if let Some(q) = quadric.get_mut(i) {
                q.add(&plane);
            }
        }
    }
    let limit = tolerance * tolerance;
    for _ in 0..MAX_PASSES {
        let mut around: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut neighbours: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (at, t) in tris.iter().enumerate() {
            for (k, &i) in t.iter().enumerate() {
                if let Some(list) = around.get_mut(i) {
                    list.push(at);
                }
                if let Some(near) = neighbours.get_mut(i) {
                    near.extend(t.iter().enumerate().filter(|(j, _)| *j != k).map(|(_, &v)| v));
                }
            }
        }
        for near in &mut neighbours {
            near.sort_unstable();
            near.dedup();
        }
        // Every way of removing a vertex that stays within the tolerance, cheapest first.
        let mut candidates: Vec<(f64, usize, usize)> = Vec::new();
        for (u, set) in neighbours.iter().enumerate() {
            for &v in set {
                let (Some(qu), Some(qv), Some(&pv)) = (quadric.get(u), quadric.get(v), p.get(v)) else { continue };
                let mut q = *qu;
                q.add(qv);
                let cost = q.error(pv);
                if cost <= limit {
                    candidates.push((cost, u, v));
                }
            }
        }
        // Equal costs go shortest edge first, which spreads the collapses evenly round a ring.
        let length = |u: usize, v: usize| p.get(u).zip(p.get(v)).map_or(f64::INFINITY, |(a, b)| (*a - *b).len());
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then(length(a.1, a.2).total_cmp(&length(b.1, b.2))).then((a.1, a.2).cmp(&(b.1, b.2))));
        let mut touched = vec![false; n];
        let mut dead = vec![false; tris.len()];
        let mut collapsed = false;
        for (_, u, v) in candidates {
            if touched.get(u).copied().unwrap_or(true) || touched.get(v).copied().unwrap_or(true) {
                continue;
            }
            let (Some(nu), Some(nv), Some(at)) = (neighbours.get(u), neighbours.get(v), around.get(u)) else { continue };
            if nu.iter().filter(|x| nv.binary_search(x).is_ok()).count() != 2 {
                continue;
            }
            // No triangle that stays may flip or vanish.
            let keeps = at.iter().filter_map(|&i| tris.get(i)).filter(|t| !t.contains(&v)).all(|&t| {
                let moved = t.map(|i| if i == u { v } else { i });
                matches!((normal(&p, t), normal(&p, moved)), (Some(a), Some(b)) if a.dot(b) > MIN_TURN)
            });
            if !keeps {
                continue;
            }
            for &i in at {
                let Some(t) = tris.get_mut(i) else { continue };
                if t.contains(&v) {
                    if let Some(d) = dead.get_mut(i) {
                        *d = true;
                    }
                } else {
                    *t = t.map(|x| if x == u { v } else { x });
                }
            }
            for &i in nu.iter().chain(nv).chain([&u, &v]) {
                if let Some(t) = touched.get_mut(i) {
                    *t = true;
                }
            }
            let moved = quadric.get(u).copied().unwrap_or_default();
            if let Some(q) = quadric.get_mut(v) {
                q.add(&moved);
            }
            if let Some(slot) = to.get_mut(u) {
                *slot = v;
            }
            collapsed = true;
        }
        let mut i = 0;
        tris.retain(|_| {
            i += 1;
            !dead.get(i - 1).copied().unwrap_or(false)
        });
        if !collapsed {
            break;
        }
    }
    // Follow each chain of moves to its end.
    let end = |mut i: usize| {
        for _ in 0..=MAX_PASSES {
            match to.get(i) {
                Some(&next) if next != i => i = next,
                _ => break,
            }
        }
        u32::try_from(i).unwrap_or(0)
    };
    Reduced { to: (0..n).map(end).collect(), triangles: tris.iter().map(|t| t.map(|i| u32::try_from(i).unwrap_or(0))).collect() }
}

/// [`reduce`], remembering the answer for a shape: copies of a solid differ only by where they
/// are, and are collapsed once.
#[derive(Default)]
pub(crate) struct Cache(HashMap<(Vec<[i64; 3]>, Vec<[u32; 3]>, u64), std::sync::Arc<Reduced>>);

impl Cache {
    pub fn reduce(&mut self, points: &[Vec3], triangles: &[[u32; 3]], tolerance: f64) -> std::sync::Arc<Reduced> {
        let origin = points.first().copied().unwrap_or(Vec3::ZERO);
        let shape = points.iter().map(|p| [p.x - origin.x, p.y - origin.y, p.z - origin.z].map(|c| (c * 1e4).round() as i64)).collect();
        self.0
            .entry((shape, triangles.to_vec(), tolerance.to_bits()))
            .or_insert_with(|| std::sync::Arc::new(reduce(points, triangles, tolerance)))
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// A closed cylinder of radius `r` and height `h` with `n` sides.
    fn cylinder(n: u32, r: f64, h: f64) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let points = (0..2 * n)
            .map(|i| {
                let a = f64::from(i % n) / f64::from(n) * std::f64::consts::TAU;
                Vec3::new(1e6 + r * a.cos(), r * a.sin(), if i < n { 0.0 } else { h })
            })
            .collect();
        let mut t = Vec::new();
        for i in 0..n {
            let j = (i + 1) % n;
            t.extend([[i, j, j + n], [i, j + n, i + n]]);
        }
        for i in 1..n - 1 {
            t.extend([[0, i + 1, i], [n, n + i, n + i + 1]]);
        }
        (points, t)
    }

    /// Every edge is used once each way.
    fn closed(t: &[[u32; 3]]) -> bool {
        let edges: HashSet<(u32, u32)> = t.iter().flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]).collect();
        edges.len() == t.len() * 3 && edges.iter().all(|&(a, b)| edges.contains(&(b, a)))
    }

    #[test]
    fn a_cylinder_keeps_its_shape_within_the_tolerance() {
        let (points, triangles) = cylinder(63, 18.0, 120.0);
        for (tolerance, most) in [(1.0, 100), (4.0, 60)] {
            let r = reduce(&points, &triangles, tolerance);
            assert!(r.triangles.len() < most, "{tolerance}: {} triangles", r.triangles.len());
            assert!(closed(&r.triangles), "{tolerance}");
            // Every original vertex is near the surface left: within the tolerance of some triangle.
            for &p in &points {
                let near = r.triangles.iter().any(|t| {
                    let [a, b, c] = t.map(|i| points[i as usize]);
                    distance(p, a, b, c) <= tolerance * 1.01
                });
                assert!(near, "{tolerance}: {p:?} is lost");
            }
        }
    }

    #[test]
    fn a_box_is_left_alone() {
        let points: Vec<Vec3> =
            (0..8).map(|i| Vec3::new(f64::from(i & 1) * 10.0, f64::from((i >> 1) & 1) * 10.0, f64::from((i >> 2) & 1) * 10.0)).collect();
        let t =
            vec![[0, 2, 1], [1, 2, 3], [4, 5, 6], [5, 7, 6], [0, 1, 5], [0, 5, 4], [2, 6, 7], [2, 7, 3], [0, 4, 6], [0, 6, 2], [1, 3, 7], [1, 7, 5]];
        assert!(closed(&t));
        assert_eq!(reduce(&points, &t, 0.5).triangles.len(), 12);
    }

    #[test]
    fn hostile_input_is_not_a_crash() {
        let points = vec![Vec3::new(f64::NAN, 0.0, 0.0), Vec3::new(1.0, f64::INFINITY, 0.0), Vec3::ZERO];
        reduce(&points, &[[0, 1, 2], [2, 2, 2], [9, 1, 0]], f64::NAN);
        reduce(&[], &[[0, 1, 2]], 1.0);
    }

    /// Distance from `p` to the triangle `abc`.
    fn distance(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> f64 {
        let n = (b - a).cross(c - a).normalized();
        let flat = p - n * (p - a).dot(n);
        let inside = [(a, b), (b, c), (c, a)].iter().all(|&(s, e)| (e - s).cross(flat - s).dot(n) >= -1e-9);
        if inside {
            return (p - flat).len();
        }
        let segment = |s: Vec3, e: Vec3| {
            let t = ((p - s).dot(e - s) / (e - s).dot(e - s)).clamp(0.0, 1.0);
            (p - (s + (e - s) * t)).len()
        };
        segment(a, b).min(segment(b, c)).min(segment(c, a))
    }
}
