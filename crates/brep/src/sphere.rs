//! Exact rational cubed-sphere patches with shared boundary edges.
use crate::{BrepError, BrepSolid};
use cadcraft_geom::Vec3;
use std::collections::HashMap;
use truck_modeling::cgmath::{Point3, Vector3, Vector4};
use truck_modeling::{BSplineCurve, BSplineSurface, Curve, Edge, Face, KnotVec, NurbsCurve, NurbsSurface, Shell, Solid, Surface, Vertex, Wire};

/// Exact 5×5 homogeneous rational Bézier control net for the `+Z` sixth of the unit sphere
/// (`X² + Y² + Z² == W²` identically over `[0, 1]²`, with exact great-circle boundary arcs `X = ±Z`
/// and `Y = ±Z`, strictly positive weights `W >= 0.88`, and zero singularities).
fn unit_sphere_plus_z_control_net() -> [[Vector4<f64>; 5]; 5] {
    let s2 = std::f64::consts::SQRT_2;
    let a = s2 - 1.0;
    let coef_b = 2.0 * (2.0 - s2) * (-s2) - 6.0 * (s2 - 1.0);
    let disc = (coef_b * coef_b - 4.0 * (s2 - 1.0) * (s2 - 1.0)).max(0.0);
    let b = (coef_b + disc.sqrt()) * 0.5;
    let f = (1.0 - s2) * b;

    let eval_uv = |u: f64, v: f64| -> Vector4<f64> {
        let p = u * (a + b * v * v);
        let q = v * (a + b * u * u);
        let r = 1.0 + f * u * u * v * v;
        Vector4::new(2.0 * p * r, 2.0 * q * r, r * r - p * p - q * q, r * r + p * p + q * q)
    };

    // Invert the 5×5 quartic Bernstein evaluation matrix at uniform nodes [0, 1/4, 1/2, 3/4, 1].
    let nodes = [0.0, 0.25, 0.5, 0.75, 1.0];
    let mut aug = [[0.0_f64; 10]; 5];
    for (i, &s) in nodes.iter().enumerate() {
        let r = 1.0 - s;
        aug[i][0] = r * r * r * r;
        aug[i][1] = 4.0 * s * r * r * r;
        aug[i][2] = 6.0 * s * s * r * r;
        aug[i][3] = 4.0 * s * s * s * r;
        aug[i][4] = s * s * s * s;
        aug[i][5 + i] = 1.0;
    }
    for col in 0..5 {
        let mut piv = col;
        for row in (col + 1)..5 {
            if aug[row][col].abs() > aug[piv][col].abs() {
                piv = row;
            }
        }
        aug.swap(col, piv);
        let diag = aug[col][col];
        for elem in &mut aug[col] {
            *elem /= diag;
        }
        for row in 0..5 {
            if row != col {
                let factor = aug[row][col];
                for c in 0..10 {
                    aug[row][c] -= factor * aug[col][c];
                }
            }
        }
    }

    let mut samples = [[Vector4::new(0.0, 0.0, 0.0, 0.0); 5]; 5];
    for i in 0..5 {
        for j in 0..5 {
            samples[i][j] = eval_uv(2.0 * nodes[i] - 1.0, 2.0 * nodes[j] - 1.0);
        }
    }

    let mut ctrl = [[Vector4::new(0.0, 0.0, 0.0, 0.0); 5]; 5];
    for i in 0..5 {
        for j in 0..5 {
            let mut acc = Vector4::new(0.0, 0.0, 0.0, 0.0);
            for ii in 0..5 {
                let mi = aug[i][5 + ii];
                for jj in 0..5 {
                    let mj = aug[j][5 + jj];
                    acc += samples[ii][jj] * (mi * mj);
                }
            }
            ctrl[i][j] = acc;
        }
    }
    ctrl
}

pub(crate) fn build_exact_nurbs_cubed_sphere(center: Vec3, radius: f64) -> Result<BrepSolid, BrepError> {
    let base_net = unit_sphere_plus_z_control_net();
    let knot = KnotVec::bezier_knot(4);

    let map_pt = |h: Vector4<f64>, ex: Vector3<f64>, ey: Vector3<f64>, ez: Vector3<f64>| -> Result<Vector4<f64>, BrepError> {
        let p = ex * h.x + ey * h.y + ez * h.z;
        let w = h.w;
        let out = Vector4::new(center.x * w + radius * p.x, center.y * w + radius * p.y, center.z * w + radius * p.z, w);
        if !out.x.is_finite() || !out.y.is_finite() || !out.z.is_finite() || !out.w.is_finite() || out.w <= 0.0 {
            return Err(BrepError::InvalidGeometry("sphere NURBS control point overflowed finite f64 range".into()));
        }
        Ok(out)
    };

    let inv_s3 = radius / 3.0_f64.sqrt();
    let mut verts: Vec<Vertex> = Vec::with_capacity(8);
    for idx in 0..8usize {
        let sx = if idx & 1 != 0 { 1.0 } else { -1.0 };
        let sy = if idx & 2 != 0 { 1.0 } else { -1.0 };
        let sz = if idx & 4 != 0 { 1.0 } else { -1.0 };
        let pt = Point3::new(center.x + sx * inv_s3, center.y + sy * inv_s3, center.z + sz * inv_s3);
        if !pt.x.is_finite() || !pt.y.is_finite() || !pt.z.is_finite() {
            return Err(BrepError::InvalidGeometry("sphere corner vertex overflowed finite f64 range".into()));
        }
        verts.push(Vertex::new(pt));
    }

    let mut edge_map: HashMap<(usize, usize), Edge> = HashMap::with_capacity(12);
    let mut get_or_make_edge = |a: usize, b: usize| -> Result<Edge, BrepError> {
        if let Some(e) = edge_map.get(&(a, b)) {
            return Ok(e.clone());
        }
        if let Some(e) = edge_map.get(&(b, a)) {
            return Ok(e.inverse());
        }
        let coords = |idx: usize| -> [f64; 3] {
            [if idx & 1 != 0 { 1.0 } else { -1.0 }, if idx & 2 != 0 { 1.0 } else { -1.0 }, if idx & 4 != 0 { 1.0 } else { -1.0 }]
        };
        let ca = coords(a);
        let cb = coords(b);
        let axes = [Vector3::unit_x(), Vector3::unit_y(), Vector3::unit_z()];
        let Some(diff_axis) = (0..3).find(|&k| ca[k] != cb[k]) else {
            return Err(BrepError::InvalidGeometry("degenerate sphere cube edge".into()));
        };
        let (other0, other1) = match diff_axis {
            0 => (1, 2),
            1 => (0, 2),
            _ => (0, 1),
        };
        let ex = axes[diff_axis] * ((cb[diff_axis] - ca[diff_axis]) * 0.5);
        let ey = axes[other0] * (-ca[other0]);
        let ez = axes[other1] * ca[other1];
        let mut pts = Vec::with_capacity(5);
        for row in &base_net {
            pts.push(map_pt(row[0], ex, ey, ez)?);
        }
        let curve = Curve::NurbsCurve(NurbsCurve::new(BSplineCurve::new(knot.clone(), pts)));
        let (Some(va), Some(vb)) = (verts.get(a), verts.get(b)) else {
            return Err(BrepError::InvalidGeometry("invalid sphere vertex index".into()));
        };
        let edge = Edge::try_new(va, vb, curve).map_err(|e| BrepError::InvalidGeometry(format!("failed to construct sphere edge: {e:?}")))?;
        edge_map.insert((a, b), edge.clone());
        Ok(edge)
    };

    // 6 cube faces with right-handed outward frame (ex, ey, ez = ex × ey).
    type SphereFaceFrame = (Vector3<f64>, Vector3<f64>, Vector3<f64>, [usize; 4]);
    let face_frames: [SphereFaceFrame; 6] = [
        (Vector3::unit_x(), Vector3::unit_y(), Vector3::unit_z(), [4, 5, 7, 6]),
        (-Vector3::unit_x(), Vector3::unit_y(), -Vector3::unit_z(), [1, 0, 2, 3]),
        (Vector3::unit_y(), Vector3::unit_z(), Vector3::unit_x(), [1, 3, 7, 5]),
        (-Vector3::unit_y(), Vector3::unit_z(), -Vector3::unit_x(), [2, 0, 4, 6]),
        (-Vector3::unit_x(), Vector3::unit_z(), Vector3::unit_y(), [3, 2, 6, 7]),
        (Vector3::unit_x(), Vector3::unit_z(), -Vector3::unit_y(), [0, 1, 5, 4]),
    ];

    let mut faces = Vec::with_capacity(6);
    for (ex, ey, ez, c) in face_frames {
        let e0 = get_or_make_edge(c[0], c[1])?;
        let e1 = get_or_make_edge(c[1], c[2])?;
        let e2 = get_or_make_edge(c[2], c[3])?;
        let e3 = get_or_make_edge(c[3], c[0])?;
        let wire = Wire::from_iter([e0, e1, e2, e3]);
        let mut ctrl = Vec::with_capacity(5);
        for row in &base_net {
            let mut ctrl_row = Vec::with_capacity(5);
            for &h in row {
                ctrl_row.push(map_pt(h, ex, ey, ez)?);
            }
            ctrl.push(ctrl_row);
        }
        let surf = Surface::NurbsSurface(NurbsSurface::new(BSplineSurface::new((knot.clone(), knot.clone()), ctrl)));
        let face = Face::try_new(vec![wire], surf).map_err(|e| BrepError::InvalidGeometry(format!("failed to construct sphere face: {e:?}")))?;
        faces.push(face);
    }

    let shell = Shell::from(faces);
    let solid = Solid::try_new(vec![shell]).map_err(|e| BrepError::InvalidGeometry(format!("sphere shell is not closed and oriented: {e:?}")))?;
    Ok(BrepSolid { inner: solid, box_bounds: None })
}
