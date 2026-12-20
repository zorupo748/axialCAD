// Modified by axialCAD from ricosjp/truck rev 78d699b0792b39e27c2bf073b682986701644e91.
// Licensed under Apache-2.0; the original license is in vendor/truck/LICENSE.
// Change: stitch geometrically coincident vertices/edges of the assembled
// shells (stitch_shell) so that intersection curves lying on seams shared by
// adjacent faces still produce closed manifold shells (axialCAD BUG-006).

use crate::alternative::Alternative;

use super::*;
use truck_geometry::prelude::*;
use truck_meshalgo::prelude::*;
use truck_topology::*;

/// Only solids consisting of faces whose surface is implemented this trait can be used for set operations.
pub trait ShapeOpsSurface:
    ParametricSurface3D
    + ParameterDivision2D
    + SearchParameter<D2, Point = Point3>
    + SearchNearestParameter<D2, Point = Point3>
    + Invertible
    + Send
    + Sync {
}
impl<S> ShapeOpsSurface for S where S: ParametricSurface3D
        + ParameterDivision2D
        + SearchParameter<D2, Point = Point3>
        + SearchNearestParameter<D2, Point = Point3>
        + Invertible
        + Send
        + Sync
{
}

/// Only solids consisting of edges whose curve is implemented this trait can be used for set operations.
pub trait ShapeOpsCurve<S: ShapeOpsSurface>:
    ParametricCurve3D
    + ParameterDivision1D<Point = Point3>
    + Cut
    + Invertible
    + From<IntersectionCurve<BSplineCurve<Point3>, S, S>>
    + SearchParameter<D1, Point = Point3>
    + SearchNearestParameter<D1, Point = Point3>
    + Send
    + Sync {
}
impl<C, S: ShapeOpsSurface> ShapeOpsCurve<S> for C where C: ParametricCurve3D
        + ParameterDivision1D<Point = Point3>
        + Cut
        + Invertible
        + From<IntersectionCurve<BSplineCurve<Point3>, S, S>>
        + SearchParameter<D1, Point = Point3>
        + SearchNearestParameter<D1, Point = Point3>
        + Send
        + Sync
{
}

type AltCurveShell<C, S> =
    Shell<Point3, Alternative<C, IntersectionCurve<PolylineCurve<Point3>, S, S>>, S>;

fn altshell_to_shell<C: ShapeOpsCurve<S>, S: ShapeOpsSurface>(
    altshell: &AltCurveShell<C, S>,
    tol: f64,
) -> Option<Shell<Point3, C, S>> {
    altshell.try_mapped(
        |p| Some(*p),
        |c| match c {
            Alternative::FirstType(c) => Some(c.clone()),
            Alternative::SecondType(ic) => {
                let bsp = BSplineCurve::quadratic_approximation(ic, ic.range_tuple(), tol, 100)?;
                Some(
                    IntersectionCurve::new(ic.surface0().clone(), ic.surface1().clone(), bsp)
                        .into(),
                )
            }
        },
        |s| Some(s.clone()),
    )
}

fn process_one_pair_of_shells<C: ShapeOpsCurve<S>, S: ShapeOpsSurface>(
    shell0: &Shell<Point3, C, S>,
    shell1: &Shell<Point3, C, S>,
    tol: f64,
) -> Option<[Shell<Point3, C, S>; 2]> {
    nonpositive_tolerance!(tol);
    let poly_shell0 = shell0.triangulation(tol);
    let poly_shell1 = shell1.triangulation(tol);
    let altshell0: AltCurveShell<C, S> =
        shell0.mapped(|x| *x, |c| Alternative::FirstType(c.clone()), Clone::clone);
    let altshell1: AltCurveShell<C, S> =
        shell1.mapped(|x| *x, |c| Alternative::FirstType(c.clone()), Clone::clone);
    let loops_store::LoopsStoreQuadruple {
        geom_loops_store0: loops_store0,
        geom_loops_store1: loops_store1,
        ..
    } = loops_store::create_loops_stores(&altshell0, &poly_shell0, &altshell1, &poly_shell1)?;
    let mut cls0 = divide_face::divide_faces(&altshell0, &loops_store0, tol)?;
    cls0.integrate_by_component();
    let mut cls1 = divide_face::divide_faces(&altshell1, &loops_store1, tol)?;
    cls1.integrate_by_component();
    let [mut and0, mut or0, unknown0] = cls0.and_or_unknown();
    unknown0.into_iter().try_for_each(|face| {
        let pt = face.boundaries()[0].vertex_iter().next().unwrap().point();
        let dir = hash::take_one_unit(pt);
        let count = poly_shell1.iter().try_fold(0, |count, face| {
            let poly = face.surface()?;
            Some(count + poly.signed_crossing_faces(pt, dir))
        })?;
        if count >= 1 {
            and0.push(face);
        } else {
            or0.push(face);
        }
        Some(())
    })?;
    let [mut and1, mut or1, unknown1] = cls1.and_or_unknown();
    unknown1.into_iter().try_for_each(|face| {
        let pt = face.boundaries()[0].vertex_iter().next().unwrap().point();
        let dir = hash::take_one_unit(pt);
        let count = poly_shell0.iter().try_fold(0, |count, face| {
            let poly = face.surface()?;
            Some(count + poly.signed_crossing_faces(pt, dir))
        })?;
        if count >= 1 {
            and1.push(face);
        } else {
            or1.push(face);
        }
        Some(())
    })?;
    and0.append(&mut and1);
    or0.append(&mut or1);
    Some([
        stitch_shell(&altshell_to_shell(&and0, tol)?, tol)?,
        stitch_shell(&altshell_to_shell(&or0, tol)?, tol)?,
    ])
}

/// True when two curves are geometrically coincident within `tol`: every
/// sample of `a` lies on `b` (and vice versa) up to `tol`.
fn curves_coincide<C>(a: &C, b: &C, tol: f64) -> bool
where
    C: ParametricCurve3D + BoundedCurve + SearchNearestParameter<D1, Point = Point3>,
{
    let coincides = |x: &C, y: &C| {
        let (t0, t1) = x.range_tuple();
        if !(t1 > t0) {
            return false;
        }
        (0..=4).all(|k| {
            let t = t0 + (t1 - t0) * (k as f64) / 4.0;
            let p = x.subs(t);
            y.search_nearest_parameter(p, None, 10)
                .is_some_and(|s| y.subs(s).distance(p) <= tol)
        })
    };
    coincides(a, b) && coincides(b, a)
}

/// Stitches geometrically coincident vertices and edges of an assembled shell.
///
/// When an intersection curve lies exactly on a seam shared by two adjacent
/// faces of one solid, the boolean pipeline can emit geometrically identical
/// edges (with duplicated endpoint vertices) carrying distinct IDs. Each copy
/// then appears only once in the assembled shell and the shell fails the
/// closed-manifold check (axialCAD BUG-006). This pass welds vertices closer
/// than `TOLERANCE` and unifies edges that share both endpoint vertices and
/// whose curves coincide within `tol`, so that every geometric edge pairs up
/// exactly twice with opposite orientations. It is a no-op on shells whose
/// edges are already consistent.
fn stitch_shell<C: ShapeOpsCurve<S>, S: ShapeOpsSurface>(
    shell: &Shell<Point3, C, S>,
    tol: f64,
) -> Option<Shell<Point3, C, S>> {
    use std::collections::HashMap;
    // 1. Weld vertices: map every vertex ID to a canonical representative.
    let mut reps: Vec<Vertex<Point3>> = Vec::new();
    let mut vmap: HashMap<VertexID<Point3>, Vertex<Point3>> = HashMap::new();
    for edge in shell.edge_iter() {
        for v in [edge.absolute_front(), edge.absolute_back()] {
            if vmap.contains_key(&v.id()) {
                continue;
            }
            let rep = match reps.iter().find(|r| r.point().near(&v.point())) {
                Some(r) => r.clone(),
                None => {
                    reps.push(v.clone());
                    v.clone()
                }
            };
            vmap.insert(v.id(), rep);
        }
    }
    // 2. Rebuild edges with welded vertices, cached per original edge ID so
    // that copies of one edge stay one edge.
    let mut ecache: HashMap<EdgeID<C>, Edge<Point3, C>> = HashMap::new();
    let mut rebuilt: HashMap<EdgeID<C>, Edge<Point3, C>> = HashMap::new();
    for edge in shell.edge_iter() {
        if rebuilt.contains_key(&edge.id()) {
            continue;
        }
        let f = vmap[&edge.absolute_front().id()].clone();
        let b = vmap[&edge.absolute_back().id()].clone();
        let new_edge = if f.id() == edge.absolute_front().id()
            && b.id() == edge.absolute_back().id()
            || f.id() == b.id()
        {
            edge.clone()
        } else {
            ecache
                .entry(edge.id())
                .or_insert_with(|| Edge::new(&f, &b, edge.curve()))
                .clone()
        };
        rebuilt.insert(edge.id(), new_edge);
    }
    // 3. Group rebuilt edges by their (unordered) endpoint vertex pair and
    // unify the IDs of curves that coincide within `tol`.
    let mut groups: HashMap<(VertexID<Point3>, VertexID<Point3>), Vec<Edge<Point3, C>>> =
        HashMap::new();
    for edge in rebuilt.values() {
        let f = edge.absolute_front();
        let b = edge.absolute_back();
        // Canonical key: order the endpoint pair by point coordinates.
        let fp = f.point();
        let bp = b.point();
        let ord = (fp.x, fp.y, fp.z)
            .partial_cmp(&(bp.x, bp.y, bp.z))
            .unwrap_or(std::cmp::Ordering::Equal);
        let key = if ord == std::cmp::Ordering::Greater {
            (b.id(), f.id())
        } else {
            (f.id(), b.id())
        };
        groups.entry(key).or_default().push(edge.clone());
    }
    let mut canon: HashMap<EdgeID<C>, Edge<Point3, C>> = HashMap::new();
    for edges in groups.values() {
        let mut clusters: Vec<Edge<Point3, C>> = Vec::new();
        for edge in edges {
            if canon.contains_key(&edge.id()) {
                continue;
            }
            match clusters
                .iter()
                .find(|rep| curves_coincide(&rep.curve(), &edge.curve(), tol * 2.0))
            {
                Some(rep) => {
                    canon.insert(edge.id(), rep.clone());
                }
                None => clusters.push(edge.clone()),
            }
        }
    }
    if canon.is_empty() && ecache.is_empty() {
        return Some(shell.clone());
    }
    // 4. Rebuild the shell substituting welded/canonical edges, preserving
    // each occurrence's traversal direction.
    let substitute = |edge: &Edge<Point3, C>| -> Edge<Point3, C> {
        let r = rebuilt.get(&edge.id()).cloned().unwrap_or_else(|| edge.clone());
        let c = canon.get(&r.id()).cloned().unwrap_or(r);
        let a = vmap[&edge.front().id()].clone();
        // Preserve the occurrence's traversal direction: the entry must run
        // from `a` to the other endpoint, whatever flag `c` carries.
        let want_forward = c.absolute_front().id() == a.id();
        let mut entry = c;
        if entry.orientation() != want_forward {
            entry.invert();
        }
        entry
    };
    shell
        .iter()
        .map(|face| {
            let wires: Vec<Wire<Point3, C>> = face
                .absolute_boundaries()
                .iter()
                .map(|wire| wire.iter().map(|edge| substitute(edge)).collect::<Vec<_>>().into())
                .collect();
            let mut new_face = Face::debug_new(wires, face.surface());
            if !face.orientation() {
                new_face.invert();
            }
            Some(new_face)
        })
        .collect()
}

/// AND operation between two solids.
pub fn and<C: ShapeOpsCurve<S>, S: ShapeOpsSurface>(
    solid0: &Solid<Point3, C, S>,
    solid1: &Solid<Point3, C, S>,
    tol: f64,
) -> Option<Solid<Point3, C, S>> {
    let mut iter0 = solid0.boundaries().iter();
    let mut iter1 = solid1.boundaries().iter();
    let shell0 = iter0.next().unwrap();
    let shell1 = iter1.next().unwrap();
    let [mut and_shell, _] = process_one_pair_of_shells(shell0, shell1, tol)?;
    for shell in iter0 {
        let [res, _] = process_one_pair_of_shells(&and_shell, shell, tol)?;
        and_shell = res;
    }
    for shell in iter1 {
        let [res, _] = process_one_pair_of_shells(&and_shell, shell, tol)?;
        and_shell = res;
    }
    let boundaries = and_shell.connected_components();
    Some(Solid::new(boundaries))
}

/// OR operation between two solids.
pub fn or<C: ShapeOpsCurve<S>, S: ShapeOpsSurface>(
    solid0: &Solid<Point3, C, S>,
    solid1: &Solid<Point3, C, S>,
    tol: f64,
) -> Option<Solid<Point3, C, S>> {
    let mut iter0 = solid0.boundaries().iter();
    let mut iter1 = solid1.boundaries().iter();
    let shell0 = iter0.next().unwrap();
    let shell1 = iter1.next().unwrap();
    let [_, mut or_shell] = process_one_pair_of_shells(shell0, shell1, tol)?;
    for shell in iter0 {
        let [_, res] = process_one_pair_of_shells(&or_shell, shell, tol)?;
        or_shell = res;
    }
    for shell in iter1 {
        let [_, res] = process_one_pair_of_shells(&or_shell, shell, tol)?;
        or_shell = res;
    }
    let boundaries = or_shell.connected_components();
    Some(Solid::new(boundaries))
}

#[cfg(test)]
mod tests;
