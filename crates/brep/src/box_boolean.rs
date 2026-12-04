//! Exact axis-aligned box booleans. A grid formed by both boxes' boundary planes
//! has at most 27 cells. Build only exposed facets, sharing their edges.
use std::collections::{HashMap, HashSet};

use cadcraft_doc::BooleanKind;
use truck_modeling::cgmath::Point3;
use truck_modeling::{Edge, Shell, Solid, Vertex, Wire, builder};

use crate::{Bounds3, BrepError, BrepSolid};

pub(super) fn evaluate(a: Bounds3, b: Bounds3, kind: BooleanKind) -> Result<BrepSolid, BrepError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(a, b, kind)))
        .map_err(|_| BrepError::KernelPanic("panic while constructing axis-aligned boolean shell".into()))?
}

fn build(a: Bounds3, b: Bounds3, kind: BooleanKind) -> Result<BrepSolid, BrepError> {
    let a_low = [a.min.x, a.min.y, a.min.z];
    let a_high = [a.max.x, a.max.y, a.max.z];
    let b_low = [b.min.x, b.min.y, b.min.z];
    let b_high = [b.max.x, b.max.y, b.max.z];
    let axes: [Vec<f64>; 3] = std::array::from_fn(|i| {
        let mut cuts = vec![a_low[i], a_high[i], b_low[i], b_high[i]];
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        cuts
    });
    let mut cells = HashSet::new();
    for (x, dx) in axes[0].windows(2).enumerate() {
        for (y, dy) in axes[1].windows(2).enumerate() {
            for (z, dz) in axes[2].windows(2).enumerate() {
                let interval = [dx, dy, dz];
                let inside = |low: [f64; 3], high: [f64; 3]| {
                    interval.iter().zip(low.into_iter().zip(high)).all(|(span, (lo, hi))| span[0] >= lo && span[1] <= hi)
                };
                let (in_a, in_b) = (inside(a_low, a_high), inside(b_low, b_high));
                if match kind {
                    BooleanKind::Union => in_a || in_b,
                    BooleanKind::Intersection => in_a && in_b,
                    BooleanKind::Difference => in_a && !in_b,
                } {
                    cells.insert([x, y, z]);
                }
            }
        }
    }

    let mut ordered: Vec<_> = cells.iter().copied().collect();
    ordered.sort_unstable();
    let mut vertices: HashMap<[usize; 3], Vertex> = HashMap::new();
    let mut edges: HashMap<([usize; 3], [usize; 3]), Edge> = HashMap::new();
    let mut shell = Shell::new();
    for cell in ordered {
        for axis in 0..3 {
            for positive in [false, true] {
                let mut neighbor = cell;
                let neighbor_axis = if positive { Some(cell[axis] + 1) } else { cell[axis].checked_sub(1) };
                if neighbor_axis.is_some_and(|position| {
                    neighbor[axis] = position;
                    cells.contains(&neighbor)
                }) {
                    continue;
                }
                let mut face = [cell; 4];
                let u = (axis + 1) % 3;
                let v = (axis + 2) % 3;
                for (corner, (du, dv)) in face.iter_mut().zip([(0, 0), (1, 0), (1, 1), (0, 1)]) {
                    corner[axis] += usize::from(positive);
                    corner[u] += du;
                    corner[v] += dv;
                    let coord = |i: usize| axes.get(i).and_then(|cuts| cuts.get(corner[i])).copied();
                    let (Some(x), Some(y), Some(z)) = (coord(0), coord(1), coord(2)) else {
                        return Err(BrepError::InvalidGeometry("invalid cuboid boolean vertex".into()));
                    };
                    vertices.entry(*corner).or_insert_with(|| Vertex::new(Point3::new(x, y, z)));
                }
                if !positive {
                    face.reverse();
                }
                let mut boundary = Wire::new();
                for (&from, &to) in face.iter().zip(face.iter().cycle().skip(1)) {
                    let edge = if let Some(edge) = edges.get(&(to, from)) {
                        edge.inverse()
                    } else if let Some(edge) = edges.get(&(from, to)) {
                        edge.clone()
                    } else {
                        let (Some(a), Some(b)) = (vertices.get(&from), vertices.get(&to)) else {
                            return Err(BrepError::InvalidGeometry("missing cuboid boolean edge vertex".into()));
                        };
                        let edge = builder::line(a, b);
                        edges.insert((from, to), edge.clone());
                        edge
                    };
                    boundary.push_back(edge);
                }
                shell.push(
                    builder::try_attach_plane(&[boundary]).map_err(|e| BrepError::InvalidGeometry(format!("invalid cuboid boolean facet: {e:?}")))?,
                );
            }
        }
    }

    let inner = Solid::try_new(shell.connected_components())
        .map_err(|e| BrepError::NonTransversalIntersection(format!("cuboid boolean cannot form manifold shells: {e:?}")))?;
    Ok(BrepSolid { inner, box_bounds: None })
}
