//! Tessellated triangle mesh representations and STL export.

use std::collections::{HashMap, HashSet};
use std::io::Write;

use cadcraft_geom::Vec3;
use serde::{Deserialize, Serialize};

use crate::bounds::Bounds3;
use crate::error::BrepError;

/// A tessellated 3D triangle mesh.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TriangleMesh {
    /// Distinct 3D vertex positions.
    pub positions: Vec<Vec3>,
    /// Triangle indices referencing `positions`.
    pub triangles: Vec<[usize; 3]>,
    /// Normal vector for each triangle.
    pub normals: Vec<Vec3>,
}

/// Diagnostic report verifying mesh manifoldness and topological integrity.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TopologyReport {
    /// Number of triangles in the mesh.
    pub triangle_count: usize,
    /// Number of unique geometric vertices after merging within tolerance.
    pub unique_vertex_count: usize,
    /// Whether all coordinates and normals are finite numbers.
    pub all_finite: bool,
    /// Number of open boundary edges (edges with exactly 1 incident face). Closed solids must have 0.
    pub open_edges: usize,
    /// Number of non-manifold edges (edges with > 2 incident faces). Manifold solids must have 0.
    pub non_manifold_edges: usize,
    /// Number of degenerate faces with zero surface area or duplicate vertex indices.
    pub degenerate_faces: usize,
    /// Whether triangle face windings/normal orientations are mutually consistent and closed.
    pub consistent_orientation: bool,
    /// Signed volume of the mesh computed via the divergence theorem.
    pub signed_volume: f64,
}

impl TriangleMesh {
    /// Check whether all vertex coordinates and normals contain strictly finite numbers.
    pub fn is_finite(&self) -> bool {
        self.positions.iter().all(|p| p.is_finite()) && self.normals.iter().all(|n| n.is_finite())
    }

    /// Compute the 3D axis-aligned bounding box.
    pub fn bounding_box(&self) -> Bounds3 {
        let mut b = Bounds3::EMPTY;
        for p in &self.positions {
            b.add_point(*p);
        }
        b
    }

    /// Convert tessellated triangles into standard 3DFACE representations.
    pub fn to_face3d_mesh(&self) -> Vec<cadcraft_doc::Face3d> {
        self.triangles
            .iter()
            .filter_map(|tri| {
                let p0 = *self.positions.get(tri[0])?;
                let p1 = *self.positions.get(tri[1])?;
                let p2 = *self.positions.get(tri[2])?;
                Some(cadcraft_doc::Face3d { corners: [p0, p1, p2, p2], hidden_edges: 0 })
            })
            .collect()
    }

    /// Compute the signed volume using the divergence theorem over oriented planar triangles.
    ///
    /// Coordinates are shifted relative to the first mesh vertex before integrating so that
    /// georeferenced solids far from the world origin (e.g. near `1e9`) do not suffer catastrophic
    /// cancellation. For a closed surface with outward-pointing normals, this returns the enclosed volume.
    pub fn signed_volume(&self) -> f64 {
        let Some(&origin_ref) = self.positions.first() else {
            return 0.0;
        };
        if !origin_ref.is_finite() {
            return f64::NAN;
        }
        let mut total = 0.0;
        for tri in &self.triangles {
            let Some(&raw0) = self.positions.get(tri[0]) else { continue };
            let Some(&raw1) = self.positions.get(tri[1]) else { continue };
            let Some(&raw2) = self.positions.get(tri[2]) else { continue };
            let p0 = raw0 - origin_ref;
            let p1 = raw1 - origin_ref;
            let p2 = raw2 - origin_ref;

            // 1/6 * det([p0, p1, p2])
            let det = p0.x * (p1.y * p2.z - p1.z * p2.y) - p0.y * (p1.x * p2.z - p1.z * p2.x) + p0.z * (p1.x * p2.y - p1.y * p2.x);
            total += det / 6.0;
        }
        total
    }

    /// Compute the total surface area as the sum of individual triangle areas.
    pub fn surface_area(&self) -> f64 {
        let mut total = 0.0;
        for tri in &self.triangles {
            let Some(&p0) = self.positions.get(tri[0]) else { continue };
            let Some(&p1) = self.positions.get(tri[1]) else { continue };
            let Some(&p2) = self.positions.get(tri[2]) else { continue };
            total += 0.5 * (p1 - p0).cross(p2 - p0).len();
        }
        total
    }

    /// Return a new mesh uniformly scaled by a strictly positive finite factor.
    ///
    /// Outward unit normals remain unchanged by uniform positive scaling.
    pub fn scaled(&self, factor: f64) -> Result<Self, BrepError> {
        if !factor.is_finite() || factor <= 0.0 {
            return Err(BrepError::InvalidGeometry(format!("STL scale factor must be positive and finite, got {factor}")));
        }
        if (factor - 1.0).abs() <= 1e-12 {
            return Ok(self.clone());
        }
        Ok(TriangleMesh {
            positions: self.positions.iter().map(|p| *p * factor).collect(),
            triangles: self.triangles.clone(),
            normals: self.normals.clone(),
        })
    }

    /// Analyze topology and manifoldness by quantizing and unifying vertices within `merge_tol`.
    ///
    /// Note: checking closedness (`open_edges == 0`), manifoldness (`non_manifold_edges == 0`),
    /// orientation consistency, degenerate faces, and positive signed volume does NOT guarantee
    /// absence of geometric self-intersections.
    pub fn analyze_topology(&self, merge_tol: f64) -> TopologyReport {
        if !self.is_finite() {
            return TopologyReport { triangle_count: self.triangles.len(), all_finite: false, ..Default::default() };
        }
        let tol = if merge_tol.is_finite() && merge_tol > 1e-12 { merge_tol } else { 1e-4 };
        let origin_ref = self.positions.first().copied().unwrap_or(Vec3::ZERO);

        let quant = |p: Vec3| -> (i64, i64, i64) {
            let local = p - origin_ref;
            let q = |v: f64| -> i64 { (v / tol).round().clamp(i64::MIN as f64, i64::MAX as f64) as i64 };
            (q(local.x), q(local.y), q(local.z))
        };

        let mut vertex_lut: HashMap<(i64, i64, i64), usize> = HashMap::new();
        let mut unified_indices: Vec<[usize; 3]> = Vec::with_capacity(self.triangles.len());

        for tri in &self.triangles {
            let mut idxs = [0usize; 3];
            for (i, &pos_idx) in tri.iter().enumerate() {
                let p = self.positions.get(pos_idx).copied().unwrap_or(Vec3::ZERO);
                let key = quant(p);
                let next_id = vertex_lut.len();
                let id = *vertex_lut.entry(key).or_insert(next_id);
                idxs[i] = id;
            }
            unified_indices.push(idxs);
        }

        let mut report = TopologyReport {
            triangle_count: self.triangles.len(),
            unique_vertex_count: vertex_lut.len(),
            all_finite: true,
            signed_volume: self.signed_volume(),
            ..Default::default()
        };

        let mut edge_counts: HashMap<(usize, usize), usize> = HashMap::new();
        let mut directed_edges: HashSet<(usize, usize)> = HashSet::new();
        let mut orientation_ok = true;

        for (tri_idx, idxs) in unified_indices.iter().enumerate() {
            let (i0, i1, i2) = (idxs[0], idxs[1], idxs[2]);
            let zero_area = self.triangles.get(tri_idx).is_none_or(|t| {
                let (Some(p0), Some(p1), Some(p2)) = (self.positions.get(t[0]), self.positions.get(t[1]), self.positions.get(t[2])) else {
                    return true;
                };
                (*p1 - *p0).cross(*p2 - *p0).len() <= 1e-12
            });
            if i0 == i1 || i1 == i2 || i2 == i0 || zero_area {
                report.degenerate_faces = report.degenerate_faces.saturating_add(1);
                continue;
            }

            let edges = [(i0, i1), (i1, i2), (i2, i0)];
            for (a, b) in edges {
                let canon = if a < b { (a, b) } else { (b, a) };
                let count = edge_counts.entry(canon).or_insert(0);
                *count = count.saturating_add(1);

                if !directed_edges.insert((a, b)) {
                    orientation_ok = false;
                }
            }
        }

        for &cnt in edge_counts.values() {
            if cnt == 1 {
                report.open_edges = report.open_edges.saturating_add(1);
            } else if cnt > 2 {
                report.non_manifold_edges = report.non_manifold_edges.saturating_add(1);
            }
        }

        report.consistent_orientation = orientation_ok && (report.open_edges == 0);
        report
    }

    /// Validate that this mesh represents a closed, manifold, consistently outward-oriented,
    /// non-degenerate, positive-volume solid, using scale-relative local quantization without
    /// `i64` saturation or coupling to binary STL's 32-bit float range.
    pub fn validate_closed_manifold(&self) -> Result<TopologyReport, BrepError> {
        if self.triangles.len() < 4 {
            return Err(BrepError::InvalidGeometry("solid mesh contains fewer than 4 triangles".into()));
        }
        if !self.is_finite() {
            return Err(BrepError::InvalidGeometry("solid mesh contains non-finite coordinates or normals".into()));
        }
        let Some(&origin_ref) = self.positions.first() else {
            return Err(BrepError::InvalidGeometry("solid mesh contains no vertices".into()));
        };
        let span = self.bounding_box().size();
        let min_span = span.x.min(span.y).min(span.z);
        let max_span = span.x.max(span.y).max(span.z);
        if !min_span.is_finite() || !max_span.is_finite() || min_span <= 0.0 || max_span <= 0.0 {
            return Err(BrepError::InvalidGeometry("solid mesh has degenerate bounding box".into()));
        }

        // Pass 1: validate indices, positive areas, and compute shortest triangle edge length so
        // approximate seam welding never collapses valid local subdivisions (e.g. an edge split at
        // x = 1 on a 1e12 × 100 × 0.01 plate).
        let min_area = (min_span * 1e-12) * (min_span * 1e-12);
        let mut min_edge_len = f64::INFINITY;
        for tri in &self.triangles {
            let Some(&p0) = self.positions.get(tri[0]) else {
                return Err(BrepError::InvalidGeometry("solid mesh contains an out-of-bounds triangle vertex index".into()));
            };
            let Some(&p1) = self.positions.get(tri[1]) else {
                return Err(BrepError::InvalidGeometry("solid mesh contains an out-of-bounds triangle vertex index".into()));
            };
            let Some(&p2) = self.positions.get(tri[2]) else {
                return Err(BrepError::InvalidGeometry("solid mesh contains an out-of-bounds triangle vertex index".into()));
            };

            let area = 0.5 * (p1 - p0).cross(p2 - p0).len();
            if !area.is_finite() || area <= min_area {
                return Err(BrepError::InvalidGeometry("solid mesh contains a degenerate zero-area triangle".into()));
            }
            for e_len in [(p1 - p0).len(), (p2 - p1).len(), (p0 - p2).len()] {
                if !e_len.is_finite() || e_len < f64::MIN_POSITIVE {
                    return Err(BrepError::InvalidGeometry("solid mesh contains a degenerate zero-length triangle edge".into()));
                }
                if e_len < min_edge_len {
                    min_edge_len = e_len;
                }
            }
        }

        let vol = self.signed_volume();
        if !vol.is_finite() || vol <= 0.0 {
            return Err(BrepError::InvalidGeometry(format!("solid mesh has non-positive or non-finite signed volume ({vol})")));
        }

        // Helper: run manifoldness + orientation check over a vertex-key mapping.
        let check_with_keys = |key_of: &dyn Fn(Vec3) -> Result<(u64, u64, u64), BrepError>| -> Result<(usize, usize, usize, bool), BrepError> {
            let mut vertex_lut: HashMap<(u64, u64, u64), usize> = HashMap::new();
            let mut edge_counts: HashMap<(usize, usize), usize> = HashMap::new();
            let mut directed_edges: HashMap<(usize, usize), usize> = HashMap::new();
            let mut orientation_ok = true;

            for tri in &self.triangles {
                let (Some(&p0), Some(&p1), Some(&p2)) = (self.positions.get(tri[0]), self.positions.get(tri[1]), self.positions.get(tri[2])) else {
                    return Err(BrepError::InvalidGeometry("solid mesh contains an out-of-bounds triangle vertex index".into()));
                };
                let mut idxs = [0usize; 3];
                for (k, p) in [p0, p1, p2].into_iter().enumerate() {
                    let key = key_of(p)?;
                    let next_id = vertex_lut.len();
                    idxs[k] = *vertex_lut.entry(key).or_insert(next_id);
                }
                let [a, b, c] = idxs;
                if a == b || b == c || c == a {
                    return Err(BrepError::InvalidGeometry("solid mesh contains a degenerate collapsed triangle".into()));
                }
                for &(u, v) in &[(a, b), (b, c), (c, a)] {
                    let key = if u < v { (u, v) } else { (v, u) };
                    *edge_counts.entry(key).or_insert(0) += 1;
                    let dir_count = directed_edges.entry((u, v)).or_insert(0);
                    *dir_count += 1;
                    if *dir_count > 1 {
                        orientation_ok = false;
                    }
                }
            }

            let mut open_edges = 0usize;
            let mut non_manifold_edges = 0usize;
            for &cnt in edge_counts.values() {
                if cnt == 1 {
                    open_edges = open_edges.saturating_add(1);
                } else if cnt > 2 {
                    non_manifold_edges = non_manifold_edges.saturating_add(1);
                }
            }
            Ok((vertex_lut.len(), open_edges, non_manifold_edges, orientation_ok))
        };

        // Pass 2: exact bit-equality coincidence check first (zero tolerance, zero saturation,
        // preserves arbitrarily fine local subdivisions on high-aspect-ratio solids).
        let canon_bits = |v: f64| -> u64 { if v == 0.0 { 0.0_f64.to_bits() } else { v.to_bits() } };
        let exact_key = |p: Vec3| -> Result<(u64, u64, u64), BrepError> { Ok((canon_bits(p.x), canon_bits(p.y), canon_bits(p.z))) };
        let (exact_verts, exact_open, exact_non_manifold, exact_orient) = check_with_keys(&exact_key)?;
        if exact_open == 0 {
            if exact_non_manifold > 0 {
                return Err(BrepError::InvalidGeometry(format!("solid mesh has {exact_non_manifold} non-manifold edge(s)")));
            }
            if !exact_orient {
                return Err(BrepError::InvalidGeometry("solid mesh has inconsistent face orientation".into()));
            }
            return Ok(TopologyReport {
                triangle_count: self.triangles.len(),
                unique_vertex_count: exact_verts,
                all_finite: true,
                degenerate_faces: 0,
                open_edges: 0,
                non_manifold_edges: 0,
                consistent_orientation: true,
                signed_volume: vol,
            });
        }

        // Pass 3: approximate seam welding for curved/trimmed B-Rep seams where adjacent face
        // tessellations differ by kernel tolerance (~1e-6). Cap each axis step by local edge
        // separation (`min_edge_len * 1e-3`) while flooring at `span_i * 1e-13` (keeps cell
        // indices <= 1e13 << 2^52 without i64 saturation). Use 27-neighbor spatial hashing with
        // explicit per-axis distance `<= tol` so seam welding is invariant to vertex/face ordering
        // and never splits sub-tolerance pairs that straddle a quantization grid boundary.
        let axis_tol = |s: f64| -> f64 { (min_edge_len * 1e-3).min(s * 1e-6).max(s * 1e-13).max(f64::MIN_POSITIVE) };
        let tol_x = axis_tol(span.x);
        let tol_y = axis_tol(span.y);
        let tol_z = axis_tol(span.z);
        const MAX_EXACT_INT: f64 = (1_i64 << 52) as f64;
        let cell_coord = |v: f64, tol: f64| -> Result<i64, BrepError> {
            let q = (v / tol).floor();
            if !q.is_finite() || q.abs() > MAX_EXACT_INT {
                return Err(BrepError::InvalidGeometry("solid mesh vertex quantization exceeded representable integer range".into()));
            }
            Ok(q as i64)
        };

        let mut canonical_pts: Vec<Vec3> = Vec::new();
        let mut grid: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
        let mut edge_counts: HashMap<(usize, usize), usize> = HashMap::new();
        let mut directed_edges: HashMap<(usize, usize), usize> = HashMap::new();
        let mut orientation_ok = true;

        for tri in &self.triangles {
            let (Some(&p0), Some(&p1), Some(&p2)) = (self.positions.get(tri[0]), self.positions.get(tri[1]), self.positions.get(tri[2])) else {
                return Err(BrepError::InvalidGeometry("solid mesh contains an out-of-bounds triangle vertex index".into()));
            };
            let mut idxs = [0usize; 3];
            for (k, p) in [p0, p1, p2].into_iter().enumerate() {
                let local = p - origin_ref;
                let cx = cell_coord(local.x, tol_x)?;
                let cy = cell_coord(local.y, tol_y)?;
                let cz = cell_coord(local.z, tol_z)?;

                let mut matched: Option<(usize, f64)> = None;
                for ox in -1_i64..=1 {
                    for oy in -1_i64..=1 {
                        for oz in -1_i64..=1 {
                            let (Some(nx), Some(ny), Some(nz)) = (cx.checked_add(ox), cy.checked_add(oy), cz.checked_add(oz)) else {
                                continue;
                            };
                            if let Some(bucket) = grid.get(&(nx, ny, nz)) {
                                for &cand_id in bucket {
                                    if let Some(&q) = canonical_pts.get(cand_id) {
                                        let dx = (p.x - q.x).abs();
                                        let dy = (p.y - q.y).abs();
                                        let dz = (p.z - q.z).abs();
                                        if dx <= tol_x && dy <= tol_y && dz <= tol_z {
                                            let dist2 = dx * dx + dy * dy + dz * dz;
                                            if matched.is_none_or(|(_, best)| dist2 < best) {
                                                matched = Some((cand_id, dist2));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                let vid = match matched {
                    Some((id, _)) => id,
                    None => {
                        let id = canonical_pts.len();
                        canonical_pts.push(p);
                        grid.entry((cx, cy, cz)).or_default().push(id);
                        id
                    }
                };
                idxs[k] = vid;
            }
            let [a, b, c] = idxs;
            if a == b || b == c || c == a {
                return Err(BrepError::InvalidGeometry("solid mesh contains a degenerate collapsed triangle".into()));
            }
            for &(u, v) in &[(a, b), (b, c), (c, a)] {
                let key = if u < v { (u, v) } else { (v, u) };
                *edge_counts.entry(key).or_insert(0) += 1;
                let dir_count = directed_edges.entry((u, v)).or_insert(0);
                *dir_count += 1;
                if *dir_count > 1 {
                    orientation_ok = false;
                }
            }
        }

        let unique_vertex_count = canonical_pts.len();
        let mut open_edges = 0usize;
        let mut non_manifold_edges = 0usize;
        for &cnt in edge_counts.values() {
            if cnt == 1 {
                open_edges = open_edges.saturating_add(1);
            } else if cnt > 2 {
                non_manifold_edges = non_manifold_edges.saturating_add(1);
            }
        }

        if open_edges > 0 {
            return Err(BrepError::InvalidGeometry(format!("solid mesh is not closed ({open_edges} open boundary edge(s))")));
        }
        if non_manifold_edges > 0 {
            return Err(BrepError::InvalidGeometry(format!("solid mesh has {non_manifold_edges} non-manifold edge(s)")));
        }
        if !orientation_ok {
            return Err(BrepError::InvalidGeometry("solid mesh has inconsistent face orientation".into()));
        }

        Ok(TopologyReport {
            triangle_count: self.triangles.len(),
            unique_vertex_count,
            all_finite: true,
            degenerate_faces: 0,
            open_edges,
            non_manifold_edges,
            consistent_orientation: true,
            signed_volume: vol,
        })
    }

    /// Validate that this mesh is suitable for binary STL printing export (closed, manifold,
    /// consistently outward oriented, non-degenerate, positive volume, f32-representable).
    ///
    /// Note: this check does not prove the absence of geometric self-intersections.
    pub fn validate_for_stl(&self, merge_tol: f64) -> Result<TopologyReport, BrepError> {
        if self.triangles.is_empty() {
            return Err(BrepError::InvalidGeometry("STL mesh contains no triangles".into()));
        }
        if !self.is_finite()
            || self.positions.iter().any(|p| !(p.x as f32).is_finite() || !(p.y as f32).is_finite() || !(p.z as f32).is_finite())
            || self.normals.iter().any(|n| !(n.x as f32).is_finite() || !(n.y as f32).is_finite() || !(n.z as f32).is_finite())
        {
            return Err(BrepError::InvalidGeometry("STL mesh contains non-finite coordinates or overflows 32-bit float range".into()));
        }

        let report = self.analyze_topology(merge_tol);
        if report.degenerate_faces > 0 {
            return Err(BrepError::InvalidGeometry(format!("STL validation failed: {} degenerate triangle(s) detected", report.degenerate_faces)));
        }
        if report.open_edges > 0 {
            return Err(BrepError::InvalidGeometry(format!(
                "STL validation failed: mesh is not closed ({} open boundary edge(s))",
                report.open_edges
            )));
        }
        if report.non_manifold_edges > 0 {
            return Err(BrepError::InvalidGeometry(format!("STL validation failed: {} non-manifold edge(s) detected", report.non_manifold_edges)));
        }
        if !report.consistent_orientation {
            return Err(BrepError::InvalidGeometry("STL validation failed: inconsistent triangle winding orientation".into()));
        }
        if report.signed_volume <= 1e-9 {
            return Err(BrepError::InvalidGeometry(format!(
                "STL validation failed: mesh has non-positive or inverted signed volume ({:.6})",
                report.signed_volume
            )));
        }
        Ok(report)
    }

    /// Serialize binary STL into a byte buffer.
    pub fn to_stl_binary_bytes(&self) -> Result<Vec<u8>, BrepError> {
        let mut buf = Vec::with_capacity(84usize.saturating_add(self.triangles.len().saturating_mul(50)));
        self.write_stl_binary(&mut buf)?;
        Ok(buf)
    }

    /// Write binary STL format to a stream.
    pub fn write_stl_binary<W: Write>(&self, w: &mut W) -> Result<(), BrepError> {
        let mut header = [0u8; 80];
        let title = b"axialCAD binary STL";
        header[..title.len()].copy_from_slice(title);
        w.write_all(&header).map_err(|e| BrepError::IoError(e.to_string()))?;

        let tri_count = u32::try_from(self.triangles.len()).map_err(|_| BrepError::InvalidGeometry("triangle count exceeds u32 limit".into()))?;
        w.write_all(&tri_count.to_le_bytes()).map_err(|e| BrepError::IoError(e.to_string()))?;

        for (idx, tri) in self.triangles.iter().enumerate() {
            let normal = self.normals.get(idx).copied().unwrap_or(Vec3::ZERO);
            let p0 = self.positions.get(tri[0]).copied().unwrap_or(Vec3::ZERO);
            let p1 = self.positions.get(tri[1]).copied().unwrap_or(Vec3::ZERO);
            let p2 = self.positions.get(tri[2]).copied().unwrap_or(Vec3::ZERO);

            let mut buf = [0u8; 50];
            buf[0..4].copy_from_slice(&(normal.x as f32).to_le_bytes());
            buf[4..8].copy_from_slice(&(normal.y as f32).to_le_bytes());
            buf[8..12].copy_from_slice(&(normal.z as f32).to_le_bytes());

            buf[12..16].copy_from_slice(&(p0.x as f32).to_le_bytes());
            buf[16..20].copy_from_slice(&(p0.y as f32).to_le_bytes());
            buf[20..24].copy_from_slice(&(p0.z as f32).to_le_bytes());

            buf[24..28].copy_from_slice(&(p1.x as f32).to_le_bytes());
            buf[28..32].copy_from_slice(&(p1.y as f32).to_le_bytes());
            buf[32..36].copy_from_slice(&(p1.z as f32).to_le_bytes());

            buf[36..40].copy_from_slice(&(p2.x as f32).to_le_bytes());
            buf[40..44].copy_from_slice(&(p2.y as f32).to_le_bytes());
            buf[44..48].copy_from_slice(&(p2.z as f32).to_le_bytes());

            // Attribute byte count = 0
            buf[48..50].copy_from_slice(&0u16.to_le_bytes());

            w.write_all(&buf).map_err(|e| BrepError::IoError(e.to_string()))?;
        }
        w.flush().map_err(|e| BrepError::IoError(e.to_string()))?;
        Ok(())
    }
}
