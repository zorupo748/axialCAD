//! A solid's edges, classified once for every view.

use std::collections::HashMap;

use cadcraft_doc::Solid3d;
use cadcraft_geom::Vec3;

use super::CREASE_ANGLE_DOT_HEURISTIC;

/// An edge of a curved surface that shows only while it is its silhouette.
pub(crate) struct SmoothEdge {
    pub a: Vec3,
    pub b: Vec3,
    /// Pairs of face normals: the edge shows while the two of any pair face opposite ways.
    pub pairs: Vec<(Vec3, Vec3)>,
}

/// A solid's edges, classified once.
#[derive(Default)]
pub(crate) struct SolidEdges {
    /// Edges drawn from every direction: real edges, creases and open boundaries.
    pub sharp: Vec<(Vec3, Vec3)>,
    pub smooth: Vec<SmoothEdge>,
}

/// Which side of a silhouette a face is on, with the tolerance of grazing views.
fn side(normal: Vec3, view_dir: Vec3) -> i8 {
    let d = normal.dot(view_dir);
    if d > 1e-5 {
        1
    } else if d < -1e-5 {
        -1
    } else {
        0
    }
}

impl SolidEdges {
    /// The edges seen along `view_dir` (in the solid's own axes), for drawing on the CPU.
    pub fn shown(&self, view_dir: Vec3) -> Vec<(Vec3, Vec3)> {
        let mut out = self.sharp.clone();
        if view_dir.len() > 1e-6 {
            let silhouettes = self.smooth.iter().filter(|e| e.pairs.iter().any(|(a, b)| side(*a, view_dir) * side(*b, view_dir) < 0));
            out.extend(silhouettes.map(|e| (e.a, e.b)));
        }
        out
    }

    pub fn of(s: &Solid3d) -> Self {
        let quantize =
            |v: Vec3| -> (i64, i64, i64) { ((v.x * 10000.0).round() as i64, (v.y * 10000.0).round() as i64, (v.z * 10000.0).round() as i64) };
        let curved =
            s.recipe.features.iter().any(|f| matches!(f.op, cadcraft_doc::FeatureOp::Cylinder { .. } | cadcraft_doc::FeatureOp::Sphere { .. }));

        struct Record {
            a: Vec3,
            b: Vec3,
            normals: Vec<Vec3>,
        }
        type Key = ((i64, i64, i64), (i64, i64, i64));
        let mut index: HashMap<Key, usize> = HashMap::new();
        let mut records: Vec<Record> = Vec::new();

        for f in &s.faces {
            let c = &f.corners;
            let is_triangle = c[2] == c[3];
            let edge_count = if is_triangle { 3 } else { 4 };
            let n = (c[1] - c[0]).cross(c[2] - c[0]);
            if n.len() <= 1e-9 {
                continue;
            }
            let normal = n.normalized();
            for i in 0..edge_count {
                let next = if is_triangle && i == 2 { 0 } else { (i + 1) % 4 };
                let (Some(&a), Some(&b)) = (c.get(i), c.get(next)) else { continue };
                let (qa, qb) = (quantize(a), quantize(b));
                if a == b || qa == qb {
                    continue;
                }
                let key = if qa < qb { (qa, qb) } else { (qb, qa) };
                let at = *index.entry(key).or_insert_with(|| {
                    records.push(Record { a, b, normals: Vec::with_capacity(2) });
                    records.len() - 1
                });
                if let Some(record) = records.get_mut(at)
                    && record.normals.len() < 8
                {
                    record.normals.push(normal);
                }
            }
        }

        let mut out = SolidEdges::default();
        for Record { a, b, normals } in records {
            if normals.len() == 1 {
                out.sharp.push((a, b));
            } else if !curved {
                // Every real edge of a faceted solid shows; only the diagonals that triangulate
                // one flat face are left out.
                if !normals.windows(2).all(|w| matches!(w, [x, y] if x.dot(*y) > 0.9999)) {
                    out.sharp.push((a, b));
                }
            } else {
                let mut pairs = Vec::new();
                let mut crease = false;
                for (i, x) in normals.iter().enumerate() {
                    for y in normals.iter().skip(i + 1) {
                        let dot = x.dot(*y);
                        crease |= dot < CREASE_ANGLE_DOT_HEURISTIC;
                        // Faces of one plane never face opposite ways.
                        if dot < 1.0 - 1e-12 {
                            pairs.push((*x, *y));
                        }
                    }
                }
                if crease {
                    out.sharp.push((a, b));
                } else if !pairs.is_empty() {
                    out.smooth.push(SmoothEdge { a, b, pairs });
                }
            }
        }
        out
    }
}
