//! 3D object snap candidate gathering in camera projection space.

use cadcraft_doc::{Drawing, EntityKind, Handle, Insert, MAX_BLOCK_DEPTH, Space};
use cadcraft_geom::{
    Circle as GCircle, Ellipse as GEllipse, Mat3, Mat4, OrbitCamera, PI, Polyline, UcsFrame, Vec2, Vec3, angle_in_sweep, bulge_to_arc, ccw_sweep,
    line_line_infinite,
};

use super::snap3d_intersect::{
    Arc3, Ellipse3, Seg3, SegKind, clamp_seg_param, intersect_arc_arc_3d, intersect_ellipse_arc_3d, intersect_ellipse_ellipse_3d,
    intersect_seg_arc_3d, intersect_seg_ellipse_3d, intersect_seg_seg_3d, seg_param_in_range,
};
use super::{Deferred, DeferredCurve3d, MAX_BLOCK_LEAVES, SnapCurve, SnapHit, centroid, curves, mode};

pub(super) type Cand3 = (f64, Handle, u8, Vec3, u32, &'static str);
type DeferredCand3 = (f64, Handle, u8, Vec3, u32, &'static str, Deferred);

struct Collector<'a> {
    doc: &'a Drawing,
    cam: &'a OrbitCamera,
    cursor_q: Vec2,
    aperture_cam: f64,
    osmode: u32,
    base3: Option<Vec3>,
    deferred: bool,
    frozen: &'a [String],
    cands: Vec<Cand3>,
    nea_cands: Vec<Cand3>,
    deferred_cands: Vec<DeferredCand3>,
    segs: Vec<Seg3>,
    arcs: Vec<Arc3>,
    ellipses: Vec<Ellipse3>,
}

impl<'a> Collector<'a> {
    fn push(&mut self, handle: Handle, sub_idx: u8, p: Vec3, mode_bit: u32, name: &'static str) {
        if !p.is_finite() {
            return;
        }
        let p_screen = self.cam.project_point(p);
        if !p_screen.is_finite() {
            return;
        }
        if (p_screen.x - self.cursor_q.x).abs() <= self.aperture_cam && (p_screen.y - self.cursor_q.y).abs() <= self.aperture_cam {
            let dist = (p_screen - self.cursor_q).len();
            if dist <= self.aperture_cam {
                self.cands.push((dist, handle, sub_idx, p, mode_bit, name));
            }
        }
    }

    fn push_nea(&mut self, handle: Handle, sub_idx: u8, p: Vec3) {
        if !p.is_finite() {
            return;
        }
        let p_screen = self.cam.project_point(p);
        if !p_screen.is_finite() {
            return;
        }
        let dist = (p_screen - self.cursor_q).len();
        if dist <= self.aperture_cam {
            self.nea_cands.push((dist, handle, sub_idx, p, mode::NEA, "Nearest"));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_deferred(
        &mut self,
        handle: Handle,
        sub_idx: u8,
        at3: Vec3,
        mode_bit: u32,
        name: &'static str,
        curve3d: DeferredCurve3d,
        curve2d: SnapCurve,
    ) {
        if !at3.is_finite() {
            return;
        }
        let p_screen = self.cam.project_point(at3);
        if !p_screen.is_finite() {
            return;
        }
        let dist = (p_screen - self.cursor_q).len();
        if dist <= self.aperture_cam {
            let mut d = Deferred::new(mode_bit, curve2d, at3.xy());
            d.curve3d = Some(curve3d);
            d.at3 = Some(at3);
            self.deferred_cands.push((dist, handle, sub_idx, at3, mode_bit, name, d));
        }
    }

    fn push_seg(&mut self, handle: Handle, sub_idx: u8, a: Vec3, b: Vec3, kind: SegKind) {
        if a.is_finite() && b.is_finite() && a.dist(b) > 1e-12 {
            if self.osmode & (mode::INT | mode::APP) != 0 {
                self.segs.push(Seg3 { handle, sub_idx, a, b, kind });
            }
            if let Some(base) = self.base3
                && self.osmode & mode::PER != 0
            {
                let d = b - a;
                let len2 = d.dot(d);
                if len2 > 1e-18 {
                    let t = (base - a).dot(d) / len2;
                    if seg_param_in_range(t, kind) {
                        let q = a + d * clamp_seg_param(t, kind);
                        self.push(handle, sub_idx.saturating_add(150), q, mode::PER, "Perpendicular");
                    }
                }
            }
            if self.osmode & mode::NEA != 0 || (self.deferred && self.base3.is_none() && self.osmode & mode::PER != 0) {
                let pa = self.cam.project_point(a);
                let pb = self.cam.project_point(b);
                if pa.is_finite() && pb.is_finite() {
                    let ab = pb - pa;
                    let len2 = ab.dot(ab);
                    if len2 > 1e-18 {
                        let raw_t = (self.cursor_q - pa).dot(ab) / len2;
                        let t = match kind {
                            SegKind::Finite => raw_t.clamp(0.0, 1.0),
                            SegKind::Ray => raw_t.max(0.0),
                            SegKind::XLine => raw_t,
                        };
                        let at3 = a + (b - a) * t;
                        if self.osmode & mode::NEA != 0 {
                            self.push_nea(handle, sub_idx, at3);
                        }
                        if self.deferred && self.base3.is_none() && self.osmode & mode::PER != 0 {
                            self.push_deferred(
                                handle,
                                sub_idx.saturating_add(190),
                                at3,
                                mode::PER,
                                "Deferred Perpendicular",
                                DeferredCurve3d::Line { a, b, infinite: kind != SegKind::Finite },
                                SnapCurve::Line { a: a.xy(), b: b.xy() },
                            );
                        }
                    }
                }
            }
        }
    }

    fn push_curve_nea(&mut self, handle: Handle, sub_idx: u8, pts: &[Vec3]) {
        if self.osmode & mode::NEA == 0 || pts.len() < 2 {
            return;
        }
        let mut best: Option<(f64, Vec3)> = None;
        for w in pts.windows(2) {
            let [a, b] = [w[0], w[1]];
            let pa = self.cam.project_point(a);
            let pb = self.cam.project_point(b);
            if !(pa.is_finite() && pb.is_finite()) {
                continue;
            }
            let ab = pb - pa;
            let len2 = ab.dot(ab);
            let t = if len2 > 1e-18 { ((self.cursor_q - pa).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let p3 = a + (b - a) * t;
            let dd = self.cam.project_point(p3).dist(self.cursor_q);
            if dd <= self.aperture_cam && best.is_none_or(|(bd, _)| dd < bd) {
                best = Some((dd, p3));
            }
        }
        if let Some((_, p3)) = best {
            self.push_nea(handle, sub_idx, p3);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_circle_or_arc_per_tan(
        &mut self,
        handle: Handle,
        sub_base: u8,
        center: Vec3,
        ax: Vec3,
        ay: Vec3,
        az: Vec3,
        radius: f64,
        arc_range: Option<(f64, f64)>,
        xf: Option<&Mat4>,
    ) {
        let osmode = self.osmode;
        if osmode & (mode::PER | mode::TAN) == 0 || !radius.is_finite() || radius <= 1e-12 {
            return;
        }
        let xform = |p: Vec3| xf.map_or(p, |m| m.apply(p));
        let center_w = xform(center);
        let ax_w = (xform(center + ax) - center_w).normalized();
        let ay_w = (xform(center + ay) - center_w).normalized();
        let az_w = ax_w.cross(ay_w).normalized();
        let r_w = (xform(center + ax * radius) - center_w).len();
        let _ = az;
        let in_arc = |ang: f64| arc_range.is_none_or(|(s, e)| angle_in_sweep(ang, s, e));

        if let Some(base) = self.base3 {
            let rel = base - center_w;
            let u = rel.dot(ax_w);
            let v = rel.dot(ay_w);

            if osmode & mode::PER != 0 && u.hypot(v) > 1e-9 * (1.0 + r_w) {
                let ang1 = v.atan2(u);
                let ang2 = ang1 + PI;
                for (k, ang) in [ang1, ang2].into_iter().enumerate() {
                    if in_arc(ang) {
                        let q = center_w + ax_w * (r_w * ang.cos()) + ay_w * (r_w * ang.sin());
                        self.push(handle, sub_base.saturating_add((160 + k) as u8), q, mode::PER, "Perpendicular");
                    }
                }
            }
            if osmode & mode::TAN != 0 {
                let plane_dist = rel.dot(az_w).abs();
                let coplanar_tol = 1e-6 * (1.0 + center_w.len().max(base.len()));
                if plane_dist <= coplanar_tol {
                    for (k, pt) in GCircle::new(Vec2::ZERO, r_w).tangent_points(Vec2::new(u, v)).into_iter().enumerate() {
                        let ang = pt.y.atan2(pt.x);
                        if in_arc(ang) {
                            let q = center_w + ax_w * pt.x + ay_w * pt.y;
                            self.push(handle, sub_base.saturating_add((170 + k) as u8), q, mode::TAN, "Tangent");
                        }
                    }
                }
            }
        } else if self.deferred {
            let frame = UcsFrame { origin: center_w, x_axis: ax_w, y_axis: ay_w, z_axis: az_w };
            let at3 = if let Some(hit_plane) = self.cam.unproject_to_ucs(self.cursor_q, &frame) {
                let rel = hit_plane - center_w;
                let mut ang = rel.dot(ay_w).atan2(rel.dot(ax_w));
                if let Some((s, e)) = arc_range
                    && !angle_in_sweep(ang, s, e)
                {
                    let p0 = center_w + ax_w * (r_w * s.cos()) + ay_w * (r_w * s.sin());
                    let p1 = center_w + ax_w * (r_w * e.cos()) + ay_w * (r_w * e.sin());
                    ang = if p0.dist(hit_plane) <= p1.dist(hit_plane) { s } else { e };
                }
                center_w + ax_w * (r_w * ang.cos()) + ay_w * (r_w * ang.sin())
            } else {
                let n_steps = 48usize;
                let (s_ang, sweep) = arc_range.map_or((0.0, cadcraft_geom::TAU), |(s, e)| (s, ccw_sweep(s, e)));
                let mut best: Option<(f64, Vec3)> = None;
                for k in 0..=n_steps {
                    let ang = s_ang + sweep * (k as f64 / n_steps as f64);
                    let pt = center_w + ax_w * (r_w * ang.cos()) + ay_w * (r_w * ang.sin());
                    let dd = self.cam.project_point(pt).dist(self.cursor_q);
                    if dd.is_finite() && best.is_none_or(|(bd, _)| dd < bd) {
                        best = Some((dd, pt));
                    }
                }
                let Some((_, pt)) = best else { return };
                pt
            };
            let curve_local = match arc_range {
                None => SnapCurve::Circle { center: Vec2::ZERO, radius: r_w },
                Some((s, e)) => SnapCurve::Arc { center: Vec2::ZERO, radius: r_w, start: s, end: e },
            };
            let curve2d = match arc_range {
                None => SnapCurve::Circle { center: center_w.xy(), radius: r_w },
                Some((s, e)) => SnapCurve::Arc { center: center_w.xy(), radius: r_w, start: s, end: e },
            };
            let curve3d = DeferredCurve3d::Planar { center: center_w, ax: ax_w, ay: ay_w, az: az_w, curve: curve_local };
            if osmode & mode::TAN != 0 {
                self.push_deferred(handle, sub_base.saturating_add(175), at3, mode::TAN, "Deferred Tangent", curve3d, curve2d);
            } else if osmode & mode::PER != 0 {
                self.push_deferred(handle, sub_base.saturating_add(176), at3, mode::PER, "Deferred Perpendicular", curve3d, curve2d);
            }
        }
    }

    fn entity(&mut self, handle: cadcraft_doc::Handle, kind: &EntityKind, extrusion: Vec3, xf: Option<&Mat4>) {
        let osmode = self.osmode;
        let xform = |p: Vec3| xf.map_or(p, |m| m.apply(p));
        let xform_vec = |v: Vec3| match xf {
            Some(m) => m.apply(v) - m.apply(Vec3::ZERO),
            None => v,
        };

        if osmode & mode::INS != 0 {
            match kind {
                EntityKind::Text(t) => {
                    let jp = t.justify_point();
                    self.push(handle, 0, xform(Vec3::new(jp.x, jp.y, t.insert.z)), mode::INS, "Insertion");
                }
                EntityKind::MText(t) => self.push(handle, 0, xform(t.insert), mode::INS, "Insertion"),
                EntityKind::Tolerance(t) => self.push(handle, 0, xform(t.insert), mode::INS, "Insertion"),
                EntityKind::Insert(ins) => {
                    self.push(handle, 0, xform(ins.insert), mode::INS, "Insertion");
                    for (idx, a) in ins.attribs.iter().filter(|a| !a.invisible).enumerate() {
                        let jp = a.text.justify_point();
                        self.push(handle, (1 + idx) as u8, xform(Vec3::new(jp.x, jp.y, a.text.insert.z)), mode::INS, "Insertion");
                    }
                }
                EntityKind::AttDef(a) => {
                    let jp = a.text.justify_point();
                    self.push(handle, 0, xform(Vec3::new(jp.x, jp.y, a.text.insert.z)), mode::INS, "Insertion");
                }
                EntityKind::MLeader(m) => {
                    if let Some(t) = &m.text {
                        self.push(handle, 0, xform(t.insert), mode::INS, "Insertion");
                    }
                    if let Some(b) = &m.block {
                        self.push(handle, 1, xform(b.insert), mode::INS, "Insertion");
                    }
                }
                _ => {}
            }
        }

        match kind {
            EntityKind::Line(line) => {
                if osmode & mode::END != 0 {
                    self.push(handle, 0, xform(line.a), mode::END, "Endpoint");
                    self.push(handle, 1, xform(line.b), mode::END, "Endpoint");
                }
                if osmode & mode::MID != 0 {
                    self.push(handle, 2, xform((line.a + line.b) * 0.5), mode::MID, "Midpoint");
                }
                self.push_seg(handle, 0, xform(line.a), xform(line.b), SegKind::Finite);
            }
            EntityKind::Point(point) => {
                if osmode & mode::NOD != 0 {
                    self.push(handle, 0, xform(point.p), mode::NOD, "Node");
                }
            }
            EntityKind::Circle(c) => {
                if osmode & mode::CEN != 0 {
                    self.push(handle, 0, xform(c.center), mode::CEN, "Center");
                }
                if osmode & mode::QUA != 0 {
                    let (ax, ay, _) = Mat4::ocs_basis(extrusion);
                    for (q_idx, dir) in [ax, -ax, ay, -ay].into_iter().enumerate() {
                        self.push(handle, (1 + q_idx) as u8, xform(c.center + dir * c.radius), mode::QUA, "Quadrant");
                    }
                }
                if osmode & mode::NEA != 0 {
                    let pts: Vec<Vec3> = c.sample_points_3d(extrusion, 64).into_iter().map(xform).collect();
                    if let Some(first) = pts.first().copied() {
                        let mut loop_pts = pts;
                        loop_pts.push(first);
                        self.push_curve_nea(handle, 0, &loop_pts);
                    }
                }
                let (ax, ay, az) = Mat4::ocs_basis(extrusion);
                if osmode & (mode::INT | mode::APP) != 0 {
                    let u_vec = xform_vec(ax);
                    let v_vec = xform_vec(ay);
                    let u_len = u_vec.len();
                    let v_len = v_vec.len();
                    if u_len > 1e-12 && v_len > 1e-12 {
                        let u = u_vec / u_len;
                        let v = v_vec / v_len;
                        let normal = u.cross(v).normalized();
                        if (u_len - v_len).abs() <= 1e-9 * u_len.max(v_len) && u.dot(v).abs() <= 1e-9 {
                            self.arcs.push(Arc3 { handle, sub_idx: 0, center: xform(c.center), u, v, normal, radius: c.radius * u_len, arc: None });
                        } else {
                            self.ellipses.push(Ellipse3 {
                                handle,
                                sub_idx: 0,
                                center: xform(c.center),
                                major: u_vec * c.radius,
                                minor: v_vec * c.radius,
                                normal,
                                arc: None,
                            });
                        }
                    }
                }
                self.push_circle_or_arc_per_tan(handle, 0, c.center, ax, ay, az, c.radius, None, xf);
            }
            EntityKind::Arc(a) => {
                if osmode & mode::CEN != 0 {
                    self.push(handle, 0, xform(a.center), mode::CEN, "Center");
                }
                let (ax, ay, az) = Mat4::ocs_basis(extrusion);
                let pt_at = |ang: f64| a.center + ax * (a.radius * ang.cos()) + ay * (a.radius * ang.sin());
                if osmode & mode::END != 0 {
                    self.push(handle, 1, xform(pt_at(a.start)), mode::END, "Endpoint");
                    self.push(handle, 2, xform(pt_at(a.end)), mode::END, "Endpoint");
                }
                if osmode & mode::MID != 0 {
                    let mid_ang = a.start + ccw_sweep(a.start, a.end) * 0.5;
                    self.push(handle, 3, xform(pt_at(mid_ang)), mode::MID, "Midpoint");
                }
                if osmode & mode::QUA != 0 {
                    for k in 0..4 {
                        let ang = k as f64 * PI / 2.0;
                        if angle_in_sweep(ang, a.start, a.end) {
                            self.push(handle, (4 + k) as u8, xform(pt_at(ang)), mode::QUA, "Quadrant");
                        }
                    }
                }
                if osmode & mode::NEA != 0 {
                    let pts: Vec<Vec3> = a.sample_points_3d(extrusion, 48).into_iter().map(xform).collect();
                    self.push_curve_nea(handle, 0, &pts);
                }
                if osmode & (mode::INT | mode::APP) != 0 {
                    let u_vec = xform_vec(ax);
                    let v_vec = xform_vec(ay);
                    let u_len = u_vec.len();
                    let v_len = v_vec.len();
                    if u_len > 1e-12 && v_len > 1e-12 {
                        let u = u_vec / u_len;
                        let v = v_vec / v_len;
                        let normal = u.cross(v).normalized();
                        if (u_len - v_len).abs() <= 1e-9 * u_len.max(v_len) && u.dot(v).abs() <= 1e-9 {
                            self.arcs.push(Arc3 {
                                handle,
                                sub_idx: 0,
                                center: xform(a.center),
                                u,
                                v,
                                normal,
                                radius: a.radius * u_len,
                                arc: Some((a.start, a.end)),
                            });
                        } else {
                            self.ellipses.push(Ellipse3 {
                                handle,
                                sub_idx: 0,
                                center: xform(a.center),
                                major: u_vec * a.radius,
                                minor: v_vec * a.radius,
                                normal,
                                arc: Some((a.start, a.end)),
                            });
                        }
                    }
                }
                self.push_circle_or_arc_per_tan(handle, 0, a.center, ax, ay, az, a.radius, Some((a.start, a.end)), xf);
            }
            EntityKind::Ellipse(el) => {
                if osmode & mode::CEN != 0 {
                    self.push(handle, 0, xform(el.center), mode::CEN, "Center");
                }
                let ext_len = extrusion.len();
                let major_len = el.major.len();
                if ext_len > 1e-12 && major_len > 1e-12 && el.ratio.is_finite() {
                    let n = extrusion / ext_len;
                    let minor_dir = n.cross(el.major);
                    let minor_dir_len = minor_dir.len();
                    if minor_dir_len > 1e-12 {
                        let minor = (minor_dir / minor_dir_len) * (major_len * el.ratio);
                        let pt_at = |t: f64| el.center + el.major * t.cos() + minor * t.sin();
                        let g2d = GEllipse { center: Vec2::ZERO, major: Vec2::X * major_len, ratio: el.ratio, start: el.start, end: el.end };
                        if osmode & mode::END != 0 && !g2d.is_full() {
                            self.push(handle, 1, xform(pt_at(el.start)), mode::END, "Endpoint");
                            self.push(handle, 2, xform(pt_at(el.end)), mode::END, "Endpoint");
                        }
                        if osmode & mode::MID != 0
                            && let Some(m2d) = curves::ellipse_mid(&g2d)
                        {
                            let t_mid = g2d.param_of(m2d);
                            self.push(handle, 3, xform(pt_at(t_mid)), mode::MID, "Midpoint");
                        }
                        if osmode & mode::QUA != 0 {
                            for k in 0..4 {
                                let t = k as f64 * PI / 2.0;
                                if angle_in_sweep(t, el.start, el.end) {
                                    self.push(handle, (4 + k) as u8, xform(pt_at(t)), mode::QUA, "Quadrant");
                                }
                            }
                        }
                        if osmode & (mode::PER | mode::TAN) != 0 {
                            let c_w = xform(el.center);
                            let u_w = xform(el.center + el.major) - c_w;
                            let v_w = xform(el.center + minor) - c_w;
                            let a_w = u_w.len();
                            let b_w = v_w.len();
                            if a_w > 1e-12 && b_w > 1e-12 {
                                let ax_w = u_w / a_w;
                                let ay_w = v_w / b_w;
                                let az_w = ax_w.cross(ay_w).normalized();
                                let g2d_w = GEllipse { center: Vec2::ZERO, major: Vec2::X * a_w, ratio: b_w / a_w, start: el.start, end: el.end };
                                if let Some(base) = self.base3 {
                                    let rel = base - c_w;
                                    let uv = Vec2::new(rel.dot(ax_w), rel.dot(ay_w));
                                    if osmode & mode::PER != 0 {
                                        for (k, pt) in curves::ellipse_perpendiculars(&g2d_w, uv).into_iter().enumerate() {
                                            let q = c_w + ax_w * pt.x + ay_w * pt.y;
                                            self.push(handle, (160 + k) as u8, q, mode::PER, "Perpendicular");
                                        }
                                    }
                                    if osmode & mode::TAN != 0 {
                                        let plane_dist = rel.dot(az_w).abs();
                                        let coplanar_tol = 1e-6 * (1.0 + c_w.len().max(base.len()));
                                        if plane_dist <= coplanar_tol {
                                            for (k, pt) in curves::ellipse_tangents(&g2d_w, uv).into_iter().enumerate() {
                                                let q = c_w + ax_w * pt.x + ay_w * pt.y;
                                                self.push(handle, (170 + k) as u8, q, mode::TAN, "Tangent");
                                            }
                                        }
                                    }
                                } else if self.deferred {
                                    let frame = UcsFrame { origin: c_w, x_axis: ax_w, y_axis: ay_w, z_axis: az_w };
                                    if let Some(hit_plane) = self.cam.unproject_to_ucs(self.cursor_q, &frame) {
                                        let rel = hit_plane - c_w;
                                        let uv = Vec2::new(rel.dot(ax_w), rel.dot(ay_w));
                                        let closest_2d = g2d_w.closest(uv);
                                        let at3 = c_w + ax_w * closest_2d.x + ay_w * closest_2d.y;
                                        let curve3d = DeferredCurve3d::Ellipse {
                                            center: c_w,
                                            ax: ax_w,
                                            ay: ay_w,
                                            az: az_w,
                                            major_len: a_w,
                                            ratio: b_w / a_w,
                                            start: el.start,
                                            end: el.end,
                                        };
                                        let curve2d = SnapCurve::Circle { center: c_w.xy(), radius: a_w };
                                        if osmode & mode::TAN != 0 {
                                            self.push_deferred(handle, 175, at3, mode::TAN, "Deferred Tangent", curve3d, curve2d);
                                        } else if osmode & mode::PER != 0 {
                                            self.push_deferred(handle, 176, at3, mode::PER, "Deferred Perpendicular", curve3d, curve2d);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            EntityKind::LwPolyline(pl) => {
                let v3d = pl.vertices_3d(extrusion);
                let n = v3d.len();
                if n > 0 {
                    if osmode & mode::END != 0 {
                        for (idx, &p) in v3d.iter().enumerate() {
                            self.push(handle, idx as u8, xform(p), mode::END, "Endpoint");
                        }
                    }
                    if n >= 2 {
                        let seg_count = if pl.closed { n } else { n - 1 };
                        let ocs = Mat4::ocs(extrusion);
                        let (ax_ocs, ay_ocs, az_ocs) = Mat4::ocs_basis(extrusion);
                        for i in 0..seg_count {
                            let next = (i + 1) % n;
                            let bulge = pl.vertices[i].bulge;
                            if let Some((arc, _ccw)) = bulge_to_arc(pl.vertices[i].p, pl.vertices[next].p, bulge) {
                                let c3 = ocs.apply(Vec3::new(arc.center.x, arc.center.y, pl.elevation));
                                if osmode & mode::MID != 0 {
                                    let mid_ang = arc.start + ccw_sweep(arc.start, arc.end) * 0.5;
                                    let m2 = arc.center + Vec2::new(mid_ang.cos(), mid_ang.sin()) * arc.radius;
                                    let mid3 = ocs.apply(Vec3::new(m2.x, m2.y, pl.elevation));
                                    self.push(handle, (n + i) as u8, xform(mid3), mode::MID, "Midpoint");
                                }
                                if osmode & mode::CEN != 0 {
                                    self.push(handle, (2 * n + i) as u8, xform(c3), mode::CEN, "Center");
                                }
                                self.push_circle_or_arc_per_tan(
                                    handle,
                                    (i as u8).saturating_mul(4),
                                    c3,
                                    ax_ocs,
                                    ay_ocs,
                                    az_ocs,
                                    arc.radius,
                                    Some((arc.start, arc.end)),
                                    xf,
                                );
                            } else {
                                if osmode & mode::MID != 0 {
                                    let mid = (v3d[i] + v3d[next]) * 0.5;
                                    self.push(handle, (n + i) as u8, xform(mid), mode::MID, "Midpoint");
                                }
                                self.push_seg(handle, i as u8, xform(v3d[i]), xform(v3d[next]), SegKind::Finite);
                            }
                        }
                    }
                    if osmode & mode::GCEN != 0 && pl.closed {
                        let pts = Polyline { vertices: pl.vertices.clone(), closed: true }.tessellate((self.aperture_cam / 10.0).max(1e-6));
                        if let Some(c) = centroid(&pts) {
                            let c3 = Mat4::ocs_to_wcs(extrusion, Vec3::new(c.x, c.y, pl.elevation));
                            self.push(handle, 250, xform(c3), mode::GCEN, "Geometric Center");
                        }
                    }
                }
            }
            EntityKind::Polyline3d(pl) => {
                let n = pl.points.len();
                if n > 0 {
                    if osmode & mode::END != 0 {
                        for (idx, &p) in pl.points.iter().enumerate() {
                            self.push(handle, idx as u8, xform(p), mode::END, "Endpoint");
                        }
                    }
                    if osmode & mode::MID != 0 && n >= 2 {
                        let seg_count = if pl.closed { n } else { n - 1 };
                        for i in 0..seg_count {
                            let mid = (pl.points[i] + pl.points[(i + 1) % n]) * 0.5;
                            self.push(handle, (n + i) as u8, xform(mid), mode::MID, "Midpoint");
                        }
                    }
                    if n >= 2 {
                        let seg_count = if pl.closed { n } else { n - 1 };
                        for i in 0..seg_count {
                            self.push_seg(handle, i as u8, xform(pl.points[i]), xform(pl.points[(i + 1) % n]), SegKind::Finite);
                        }
                    }
                }
            }
            EntityKind::Spline(s) => {
                if osmode & mode::END != 0 && !s.closed {
                    let (lo, hi) = s.domain();
                    // `eval3`: the endpoints carry the spline's real elevation, not z = 0.
                    self.push(handle, 0, xform(s.eval3(lo)), mode::END, "Endpoint");
                    self.push(handle, 1, xform(s.eval3(hi)), mode::END, "Endpoint");
                }
                if osmode & mode::MID != 0
                    && let Some(m) = curves::spline_mid3(s)
                {
                    self.push(handle, 2, xform(m), mode::MID, "Midpoint");
                }
                if osmode & mode::GCEN != 0 && s.closed {
                    // The XY centroid of the 3D tessellation at its mean elevation (a planar
                    // spline keeps z = 0 exactly).
                    let pts = s.tessellate3(1e-3);
                    let xy: Vec<Vec2> = pts.iter().map(|p| p.xy()).collect();
                    if let Some(c) = centroid(&xy) {
                        let z = pts.iter().map(|p| p.z).sum::<f64>() / pts.len().max(1) as f64;
                        self.push(handle, 3, xform(Vec3::new(c.x, c.y, z)), mode::GCEN, "Geometric Center");
                    }
                }
                // PER/TAN on a spline is solved on its XY projection (`spline_perpendiculars`/
                // `spline_tangents` work in 2D). That is exact for a planar spline (every point
                // has z = 0, so the lifted point lies on the curve); for a spatial spline it would
                // return z = 0 points that do not lie on the 3D curve, so the snap is rejected
                // explicitly instead: no PER/TAN candidates are offered for a non-planar spline
                // (a true 3D solve is not available yet).
                if let Some(base) = self.base3
                    && osmode & (mode::PER | mode::TAN) != 0
                    && s.is_planar()
                {
                    let o_w = xform(Vec3::ZERO);
                    let ax_w = xform(Vec3::X) - o_w;
                    let ay_w = xform(Vec3::Y) - o_w;
                    let az_w = ax_w.cross(ay_w).normalized();
                    let ax_len2 = ax_w.dot(ax_w);
                    let ay_len2 = ay_w.dot(ay_w);
                    if ax_len2 > 1e-18 && ay_len2 > 1e-18 && az_w != Vec3::ZERO {
                        let rel = base - o_w;
                        let uv = Vec2::new(rel.dot(ax_w) / ax_len2, rel.dot(ay_w) / ay_len2);
                        if osmode & mode::PER != 0 {
                            for (k, pt) in curves::spline_perpendiculars(s, uv).into_iter().enumerate() {
                                self.push(handle, (160 + k) as u8, xform(Vec3::new(pt.x, pt.y, 0.0)), mode::PER, "Perpendicular");
                            }
                        }
                        if osmode & mode::TAN != 0 {
                            let plane_dist = rel.dot(az_w).abs();
                            let coplanar_tol = 1e-6 * (1.0 + o_w.len().max(base.len()));
                            if plane_dist <= coplanar_tol {
                                for (k, pt) in curves::spline_tangents(s, uv).into_iter().enumerate() {
                                    self.push(handle, (170 + k) as u8, xform(Vec3::new(pt.x, pt.y, 0.0)), mode::TAN, "Tangent");
                                }
                            }
                        }
                    }
                }
            }
            EntityKind::Ray(r) => {
                if osmode & mode::END != 0 {
                    self.push(handle, 0, xform(r.base), mode::END, "Endpoint");
                }
                self.push_seg(handle, 0, xform(r.base), xform(r.base + r.dir), SegKind::Ray);
            }
            EntityKind::XLine(r) => {
                self.push_seg(handle, 0, xform(r.base), xform(r.base + r.dir), SegKind::XLine);
            }
            EntityKind::Solid(s) | EntityKind::Trace(s) => {
                if osmode & mode::END != 0 {
                    for (idx, &c) in s.corners.iter().enumerate() {
                        self.push(handle, idx as u8, xform(c), mode::END, "Endpoint");
                    }
                }
            }
            EntityKind::Face3d(f) => {
                if osmode & mode::END != 0 {
                    for (idx, &c) in f.corners.iter().enumerate() {
                        self.push(handle, idx as u8, xform(c), mode::END, "Endpoint");
                    }
                }
                if osmode & mode::MID != 0 {
                    for i in 0..4 {
                        let mid = (f.corners[i] + f.corners[(i + 1) % 4]) * 0.5;
                        self.push(handle, (4 + i) as u8, xform(mid), mode::MID, "Midpoint");
                    }
                }
                for i in 0..4 {
                    self.push_seg(handle, i as u8, xform(f.corners[i]), xform(f.corners[(i + 1) % 4]), SegKind::Finite);
                }
            }
            EntityKind::Dimension(dm) => {
                if osmode & mode::NOD != 0 {
                    for (idx, p) in dim_def_points_3d(dm).into_iter().enumerate() {
                        self.push(handle, (200 + idx) as u8, xform(p), mode::NOD, "Node");
                    }
                }
                if let Some(blk) = dm.block.as_ref().and_then(|n| self.doc.block(n)) {
                    let ins = Insert {
                        block: blk.name.clone(),
                        insert: blk.base,
                        scale: Vec3::new(1.0, 1.0, 1.0),
                        rotation: 0.0,
                        attribs: Vec::new(),
                        cols: 1,
                        rows: 1,
                        col_spacing: 0.0,
                        row_spacing: 0.0,
                    };
                    let mut budget = MAX_BLOCK_LEAVES;
                    let base_m = xf.cloned().unwrap_or(Mat4::IDENTITY);
                    self.expand_insert(handle, &ins, &base_m, 0, &mut budget);
                } else {
                    let g = cadcraft_render::dimension_in(self.doc, dm);
                    let z = dm.defpt.z;
                    for (li, line) in g.lines.iter().enumerate() {
                        let (Some(a), Some(b)) = (line.first(), line.last()) else { continue };
                        let a3 = Vec3::new(a.x, a.y, z);
                        let b3 = Vec3::new(b.x, b.y, z);
                        if osmode & mode::END != 0 {
                            self.push(handle, (li * 2) as u8, xform(a3), mode::END, "Endpoint");
                            self.push(handle, (li * 2 + 1) as u8, xform(b3), mode::END, "Endpoint");
                        }
                        if osmode & mode::MID != 0 && line.len() == 2 {
                            self.push(handle, (100 + li) as u8, xform((a3 + b3) * 0.5), mode::MID, "Midpoint");
                        }
                    }
                }
            }
            _ => {}
        }
        let _ = xform_vec;
    }

    fn expand_insert(&mut self, root_handle: cadcraft_doc::Handle, ins: &Insert, parent_m: &Mat4, depth: usize, budget: &mut usize) {
        if depth >= MAX_BLOCK_DEPTH {
            return;
        }
        let Some(blk) = self.doc.block(&ins.block) else { return };
        if blk.entities.is_empty() {
            return;
        }
        let (cols, rows) = (ins.cols.clamp(1, 10_000), ins.rows.clamp(1, 10_000));
        for r in 0..rows {
            for c in 0..cols {
                if *budget == 0 {
                    return;
                }
                *budget -= 1;
                let off = Vec2::new(ins.col_spacing * f64::from(c), ins.row_spacing * f64::from(r)).rotate(ins.rotation);
                let local_m = insert_mat4(ins, blk.base, off);
                let mm = parent_m.mul(&local_m);
                for be in blk.entities.iter() {
                    if *budget == 0 {
                        return;
                    }
                    *budget -= 1;
                    if !be.common.visible
                        || (be.common.layer != "0"
                            && (!self.doc.is_visible(be) || self.frozen.iter().any(|l| l.eq_ignore_ascii_case(&be.common.layer))))
                    {
                        continue;
                    }
                    match &be.kind {
                        EntityKind::AttDef(_) => {}
                        EntityKind::Insert(inner) => self.expand_insert(root_handle, inner, &mm, depth + 1, budget),
                        k => self.entity(root_handle, k, be.common.extrusion, Some(&mm)),
                    }
                }
            }
        }
    }
}

fn insert_mat4(ins: &Insert, blk_base: Vec3, off: Vec2) -> Mat4 {
    let m3 = Mat3::translate(ins.insert.xy() + off)
        .then_before(Mat3::rotate(ins.rotation))
        .then_before(Mat3::scale(ins.scale.x, ins.scale.y))
        .then_before(Mat3::translate(-blk_base.xy()));
    let mut m4 = Mat4::from_mat3(&m3);
    m4.m[2][2] = ins.scale.z;
    m4.m[2][3] = ins.insert.z - ins.scale.z * blk_base.z;
    m4
}

fn dim_def_points_3d(dm: &cadcraft_doc::Dimension) -> Vec<Vec3> {
    use cadcraft_doc::DimKind;
    let pts = match dm.kind {
        DimKind::Linear { .. } | DimKind::Aligned | DimKind::ArcLength => vec![dm.defpt, dm.p13, dm.p14],
        DimKind::Radius | DimKind::Diameter => vec![dm.defpt, dm.p15],
        DimKind::Angular3P => vec![dm.defpt, dm.p13, dm.p14, dm.p15],
        DimKind::Angular => vec![dm.defpt, dm.p13, dm.p14, dm.p15, dm.p16],
        DimKind::Ordinate { .. } => vec![dm.p13, dm.p14],
    };
    pts.into_iter().filter(|p| p.is_finite()).collect()
}

fn push_intersection_cand(collector: &mut Collector<'_>, handle: Handle, sub_idx: u8, p: Vec3, want_int: bool) {
    if !p.is_finite() {
        return;
    }
    let p_screen = collector.cam.project_point(p);
    if !p_screen.is_finite() {
        return;
    }
    let dist_screen = p_screen.dist(collector.cursor_q);
    if dist_screen.is_finite() && dist_screen <= collector.aperture_cam {
        if want_int {
            collector.cands.push((dist_screen, handle, sub_idx, p, mode::INT, "Intersection"));
        } else {
            collector.cands.push((dist_screen, handle, sub_idx, p, mode::APP, "Apparent Intersection"));
        }
    }
}

fn gather_intersections_and_apparent(collector: &mut Collector<'_>) {
    let want_int = collector.osmode & mode::INT != 0;
    let want_app = collector.osmode & mode::APP != 0;
    if !want_int && !want_app {
        return;
    }

    // 1. Exact 3D intersections for segments/rays/xlines, plus 2D projected apparent intersections.
    if collector.segs.len() >= 2 {
        let mut near_segs: Vec<(Seg3, Vec2, Vec2)> = Vec::new();
        for s in &collector.segs {
            let pa = collector.cam.project_point(s.a);
            let pb = collector.cam.project_point(s.b);
            if !(pa.is_finite() && pb.is_finite()) {
                continue;
            }
            if s.kind == SegKind::Finite {
                let min_x = pa.x.min(pb.x) - collector.aperture_cam;
                let max_x = pa.x.max(pb.x) + collector.aperture_cam;
                let min_y = pa.y.min(pb.y) - collector.aperture_cam;
                let max_y = pa.y.max(pb.y) + collector.aperture_cam;
                if collector.cursor_q.x < min_x || collector.cursor_q.x > max_x || collector.cursor_q.y < min_y || collector.cursor_q.y > max_y {
                    continue;
                }
            }
            near_segs.push((*s, pa, pb));
        }

        for (i, &(s1, p1a, p1b)) in near_segs.iter().enumerate() {
            for &(s2, p2a, p2b) in near_segs.iter().skip(i + 1) {
                if s1.handle == s2.handle && s1.sub_idx == s2.sub_idx {
                    continue;
                }
                if want_int && let Some(mid) = intersect_seg_seg_3d(&s1, &s2) {
                    push_intersection_cand(collector, s1.handle, s1.sub_idx, mid, true);
                    continue;
                }
                if want_app {
                    let Some((crossing, t1, t2)) = line_line_infinite(p1a, p1b, p2a, p2b) else { continue };
                    if !crossing.is_finite() || !seg_param_in_range(t1, s1.kind) || !seg_param_in_range(t2, s2.kind) {
                        continue;
                    }
                    let dist_screen = crossing.dist(collector.cursor_q);
                    if !dist_screen.is_finite() || dist_screen > collector.aperture_cam {
                        continue;
                    }
                    let q1 = s1.a + (s1.b - s1.a) * clamp_seg_param(t1, s1.kind);
                    let q2 = s2.a + (s2.b - s2.a) * clamp_seg_param(t2, s2.kind);
                    let real_tol = 1e-6 * (1.0 + q1.len().max(q2.len()));
                    if q1.dist(q2) <= real_tol {
                        let mid = (q1 + q2) * 0.5;
                        collector.cands.push((dist_screen, s1.handle, s1.sub_idx, mid, mode::APP, "Apparent Intersection"));
                    } else {
                        collector.cands.push((dist_screen, s1.handle, s1.sub_idx, q1, mode::APP, "Apparent Intersection"));
                        collector.cands.push((dist_screen, s2.handle, s2.sub_idx, q2, mode::APP, "Apparent Intersection"));
                    }
                }
            }
        }
    }

    // 2. Analytical 3D intersections involving circles/arcs and ellipses.
    let segs = collector.segs.clone();
    let arcs = collector.arcs.clone();
    let ellipses = collector.ellipses.clone();

    for (i, a) in arcs.iter().enumerate() {
        for b in arcs.iter().skip(i + 1) {
            if a.handle == b.handle && a.sub_idx == b.sub_idx {
                continue;
            }
            for p in intersect_arc_arc_3d(a, b) {
                push_intersection_cand(collector, a.handle, a.sub_idx, p, want_int);
            }
        }
        for s in &segs {
            if s.handle == a.handle && s.sub_idx == a.sub_idx {
                continue;
            }
            for p in intersect_seg_arc_3d(s, a) {
                push_intersection_cand(collector, s.handle, s.sub_idx, p, want_int);
            }
        }
        for el in &ellipses {
            if el.handle == a.handle && el.sub_idx == a.sub_idx {
                continue;
            }
            for p in intersect_ellipse_arc_3d(el, a) {
                push_intersection_cand(collector, el.handle, el.sub_idx, p, want_int);
            }
        }
    }

    for (i, e1) in ellipses.iter().enumerate() {
        for e2 in ellipses.iter().skip(i + 1) {
            if e1.handle == e2.handle && e1.sub_idx == e2.sub_idx {
                continue;
            }
            for p in intersect_ellipse_ellipse_3d(e1, e2) {
                push_intersection_cand(collector, e1.handle, e1.sub_idx, p, want_int);
            }
        }
        for s in &segs {
            if s.handle == e1.handle && s.sub_idx == e1.sub_idx {
                continue;
            }
            for p in intersect_seg_ellipse_3d(s, e1) {
                push_intersection_cand(collector, s.handle, s.sub_idx, p, want_int);
            }
        }
    }
}

fn sort_cands(cands: &mut [Cand3], aperture_cam: f64) {
    // Choose the geometrically closest projected candidate. A mode-based bonus made a nearby
    // endpoint beat an exact midpoint/intersection, even when the pointer was centered on it.
    let score = |c: &Cand3| c.0.min(aperture_cam);
    cands.sort_by(|a, b| {
        let sa = score(a);
        let sb = score(b);
        if (sa - sb).abs() <= 1e-9 {
            // Stable tie-break: higher Z first (nearest viewer in Top view), then handle, then sub_idx.
            b.3.z.total_cmp(&a.3.z).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2))
        } else {
            sa.total_cmp(&sb)
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub fn snap_3d_endpoints_with_base_and_deferred(
    doc: &Drawing,
    space: &Space,
    cam: &OrbitCamera,
    cursor_q: Vec2,
    aperture_cam: f64,
    osmode: u32,
    base3: Option<Vec3>,
    deferred: bool,
    cycle_idx: usize,
) -> Option<SnapHit> {
    if !cursor_q.is_finite() || !aperture_cam.is_finite() || aperture_cam <= 0.0 || (osmode & mode::OFF != 0) {
        return None;
    }
    let store = doc.space(space)?;
    let frozen: Vec<String> = Vec::new();
    let mut collector = Collector {
        doc,
        cam,
        cursor_q,
        aperture_cam,
        osmode,
        base3,
        deferred,
        frozen: &frozen,
        cands: Vec::new(),
        nea_cands: Vec::new(),
        deferred_cands: Vec::new(),
        segs: Vec::new(),
        arcs: Vec::new(),
        ellipses: Vec::new(),
    };
    let mut budget = MAX_BLOCK_LEAVES;

    for ent in store.iter() {
        if !doc.is_visible(ent) || frozen.iter().any(|l| l.eq_ignore_ascii_case(&ent.common.layer)) {
            continue;
        }
        collector.entity(ent.handle, &ent.kind, ent.common.extrusion, None);
        if let EntityKind::Insert(ins) = &ent.kind {
            collector.expand_insert(ent.handle, ins, &Mat4::IDENTITY, 0, &mut budget);
        }
    }

    gather_intersections_and_apparent(&mut collector);

    if !collector.cands.is_empty() {
        sort_cands(&mut collector.cands, aperture_cam);
        let chosen = collector.cands[cycle_idx % collector.cands.len()];
        return Some(SnapHit { point: chosen.3.xy(), point3: Some(chosen.3), mode: chosen.4, name: chosen.5, viewport: None, deferred: None });
    }
    if !collector.nea_cands.is_empty() {
        sort_cands(&mut collector.nea_cands, aperture_cam);
        let chosen = collector.nea_cands[cycle_idx % collector.nea_cands.len()];
        return Some(SnapHit { point: chosen.3.xy(), point3: Some(chosen.3), mode: chosen.4, name: chosen.5, viewport: None, deferred: None });
    }
    if !collector.deferred_cands.is_empty() {
        let overlap_tol = aperture_cam * 0.25;
        collector.deferred_cands.sort_by(|a, b| {
            let sa = a.0;
            let sb = b.0;
            if sa <= overlap_tol && sb <= overlap_tol && (sa - sb).abs() <= overlap_tol {
                b.3.z.total_cmp(&a.3.z).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2))
            } else {
                sa.total_cmp(&sb)
            }
        });
        let chosen = collector.deferred_cands[cycle_idx % collector.deferred_cands.len()];
        return Some(SnapHit {
            point: chosen.3.xy(),
            point3: Some(chosen.3),
            mode: chosen.4,
            name: chosen.5,
            viewport: None,
            deferred: Some(chosen.6),
        });
    }
    None
}

/// 3D Extension (EXT): project `cursor_q` onto the true 3D outward ray of any open endpoint
/// matching `acquired3` within `tol_cam`. Returns `(point3, end3, dir3)` if on the ray (`s > 0`).
pub fn ext_3d_ray_hit(
    doc: &Drawing,
    space: &Space,
    cam: &OrbitCamera,
    cursor_q: Vec2,
    tol_cam: f64,
    acquired3: &[Vec3],
) -> Option<(Vec3, Vec3, Vec3)> {
    if !cursor_q.is_finite() || !tol_cam.is_finite() || tol_cam <= 0.0 || acquired3.is_empty() {
        return None;
    }
    let store = doc.space(space)?;
    let mut best: Option<(f64, Vec3, Vec3, Vec3)> = None;
    let mut check_ray = |end3: Vec3, dir3: Vec3| {
        if !end3.is_finite() || !dir3.is_finite() || dir3.len() <= 1e-12 {
            return;
        }
        let dir3 = dir3.normalized();
        if !acquired3.iter().any(|a| a.dist(end3) <= 1e-6 * (1.0 + end3.len())) {
            return;
        }
        let p0 = cam.project_point(end3);
        let p1 = cam.project_point(end3 + dir3);
        let d_screen = p1 - p0;
        let len2 = d_screen.dot(d_screen);
        if len2 <= 1e-18 {
            return;
        }
        let s = (cursor_q - p0).dot(d_screen) / len2;
        if s <= 1e-6 {
            return;
        }
        let on_ray = end3 + dir3 * s;
        let dd = cam.project_point(on_ray).dist(cursor_q);
        if dd <= tol_cam && best.is_none_or(|(bd, ..)| dd < bd) {
            best = Some((dd, on_ray, end3, dir3));
        }
    };

    for ent in store.iter() {
        if !doc.is_visible(ent) {
            continue;
        }
        match &ent.kind {
            EntityKind::Line(l) => {
                check_ray(l.a, l.a - l.b);
                check_ray(l.b, l.b - l.a);
            }
            EntityKind::Polyline3d(pl) if !pl.closed && pl.points.len() >= 2 => {
                check_ray(pl.points[0], pl.points[0] - pl.points[1]);
                let n = pl.points.len();
                check_ray(pl.points[n - 1], pl.points[n - 1] - pl.points[n - 2]);
            }
            EntityKind::LwPolyline(pl) if !pl.closed && pl.vertices.len() >= 2 => {
                let v = pl.vertices_3d(ent.common.extrusion);
                let n = v.len();
                check_ray(v[0], v[0] - v[1]);
                check_ray(v[n - 1], v[n - 1] - v[n - 2]);
            }
            _ => {}
        }
    }
    best.map(|(_, pt, end3, dir3)| (pt, end3, dir3))
}

/// 3D Parallel (PAR): given a base point `base3` and a reference 3D direction `dir3`,
/// project `cursor_q` onto the 3D line through `base3` parallel to `dir3`.
pub fn par_3d_line_hit(cam: &OrbitCamera, cursor_q: Vec2, tol_cam: f64, base3: Vec3, dir3: Vec3) -> Option<Vec3> {
    if !cursor_q.is_finite() || !tol_cam.is_finite() || tol_cam <= 0.0 || dir3.len() <= 1e-12 {
        return None;
    }
    let dir3 = dir3.normalized();
    let p0 = cam.project_point(base3);
    let p1 = cam.project_point(base3 + dir3);
    let d_screen = p1 - p0;
    let len2 = d_screen.dot(d_screen);
    if len2 <= 1e-18 {
        return None;
    }
    let s = (cursor_q - p0).dot(d_screen) / len2;
    let on_line = base3 + dir3 * s;
    let dd = cam.project_point(on_line).dist(cursor_q);
    (dd <= tol_cam && on_line.is_finite()).then_some(on_line)
}

/// Find the 3D unit direction of the segment closest to `cursor_q` within `aperture_cam` (for PAR acquisition).
pub fn par_3d_acquire_dir(doc: &Drawing, space: &Space, cam: &OrbitCamera, cursor_q: Vec2, aperture_cam: f64) -> Option<(Vec3, Vec3)> {
    let store = doc.space(space)?;
    let mut best: Option<(f64, Vec3, Vec3)> = None;
    let mut check_seg = |a: Vec3, b: Vec3| {
        if !(a.is_finite() && b.is_finite()) || a.dist(b) <= 1e-12 {
            return;
        }
        let pa = cam.project_point(a);
        let pb = cam.project_point(b);
        let ab = pb - pa;
        let len2 = ab.dot(ab);
        let t = if len2 > 1e-18 { ((cursor_q - pa).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let on_seg = a + (b - a) * t;
        let dd = cam.project_point(on_seg).dist(cursor_q);
        if dd <= aperture_cam && best.is_none_or(|(bd, ..)| dd < bd) {
            best = Some((dd, on_seg, (b - a).normalized()));
        }
    };
    for ent in store.iter() {
        if !doc.is_visible(ent) {
            continue;
        }
        match &ent.kind {
            EntityKind::Line(l) => check_seg(l.a, l.b),
            EntityKind::Polyline3d(pl) if pl.points.len() >= 2 => {
                let n = pl.points.len();
                let segs = if pl.closed { n } else { n - 1 };
                for i in 0..segs {
                    check_seg(pl.points[i], pl.points[(i + 1) % n]);
                }
            }
            EntityKind::LwPolyline(pl) if pl.vertices.len() >= 2 => {
                let v = pl.vertices_3d(ent.common.extrusion);
                let n = v.len();
                let segs = if pl.closed { n } else { n - 1 };
                for i in 0..segs {
                    check_seg(v[i], v[(i + 1) % n]);
                }
            }
            _ => {}
        }
    }
    best.map(|(_, at, dir)| (at, dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadcraft_doc::{Circle, Common, Line};

    #[test]
    fn drawing6_spatial_circle_circle_intersection_exact() {
        let mut doc = Drawing::new_imperial();
        let c1 = Common { extrusion: Vec3::new(0.0, 0.0, 1.0), ..Default::default() };
        doc.add(&Space::Model, c1, EntityKind::Circle(Circle { center: Vec3::new(100.0, 100.0, 156.06601717798213), radius: 106.06601717798213 }))
            .unwrap();

        let c2 = Common { extrusion: Vec3::new(-1.0, 0.0, 0.0), ..Default::default() };
        doc.add(&Space::Model, c2, EntityKind::Circle(Circle { center: Vec3::new(175.0, 100.0, 50.0), radius: 129.9038105676658 })).unwrap();

        let mut cam = OrbitCamera::plan(Vec3::new(100.0, 100.0, 100.0), 500.0);
        cam.azimuth = 0.6;
        cam.elevation = 0.5;
        let osmode = 5231_u32;
        assert_ne!(osmode & mode::INT, 0);

        for expected in [Vec3::new(175.0, 25.0, 156.06601717798213), Vec3::new(175.0, 175.0, 156.06601717798213)] {
            let cursor_q = cam.project_point(expected);
            let hit = snap_3d_endpoints_with_base_and_deferred(&doc, &Space::Model, &cam, cursor_q, 10.0, osmode, None, false, 0)
                .expect("expected 3D intersection hit");
            assert_eq!(hit.mode, mode::INT);
            let p3 = hit.point3.expect("expected 3D point");
            assert!(p3.dist(expected) < 1e-12, "expected {expected:?}, got {p3:?} (err={})", p3.dist(expected));
        }
    }

    #[test]
    fn skew_3d_lines_do_not_snap_in_intersection_mode() {
        let mut doc = Drawing::new_imperial();
        doc.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(10.0, 0.0, 0.0) })).unwrap();
        doc.add(&Space::Model, Common::default(), EntityKind::Line(Line { a: Vec3::new(5.0, -5.0, 10.0), b: Vec3::new(5.0, 5.0, 10.0) })).unwrap();

        let cam = OrbitCamera::plan(Vec3::new(5.0, 0.0, 0.0), 100.0);
        let cursor_q = cam.project_point(Vec3::new(5.0, 0.0, 0.0));
        assert!(
            snap_3d_endpoints_with_base_and_deferred(&doc, &Space::Model, &cam, cursor_q, 1.0, mode::INT, None, false, 0).is_none(),
            "skew 3D lines must not produce an INT snap"
        );
        let app_hit = snap_3d_endpoints_with_base_and_deferred(&doc, &Space::Model, &cam, cursor_q, 1.0, mode::APP, None, false, 0)
            .expect("skew 3D lines should produce APP snap");
        assert_eq!(app_hit.mode, mode::APP);
    }

    #[test]
    fn per_tan_on_a_spatial_spline_are_rejected_while_a_planar_spline_keeps_them() {
        // A planar spline (every point at z = 0): the PER solve on the XY projection is exact and
        // the lifted point lies on the curve.
        let planar = cadcraft_geom::Spline::from_control(
            vec![
                cadcraft_geom::Vec2::new(0.0, 0.0),
                cadcraft_geom::Vec2::new(10.0, 10.0),
                cadcraft_geom::Vec2::new(20.0, 10.0),
                cadcraft_geom::Vec2::new(30.0, 0.0),
            ],
            3,
        );
        let mut doc = Drawing::new_imperial();
        doc.add(&Space::Model, Common::default(), EntityKind::Spline(planar.clone())).unwrap();
        let cam = OrbitCamera::plan(Vec3::ZERO, 100.0);
        let base = Vec3::new(15.0, -20.0, 0.0);
        let feet = curves::spline_perpendiculars(&planar, base.xy());
        assert!(!feet.is_empty(), "the planar spline must offer perpendicular feet");
        let foot = feet[0];
        let cursor_q = cam.project_point(Vec3::new(foot.x, foot.y, 0.0));
        let hit = snap_3d_endpoints_with_base_and_deferred(&doc, &Space::Model, &cam, cursor_q, 5.0, mode::PER, Some(base), false, 0)
            .expect("a planar spline keeps its PER snap");
        assert_eq!(hit.mode, mode::PER);
        assert_eq!(hit.point3.map(|p| p.z), Some(0.0), "a planar spline lies at z = 0 exactly");

        // A spatial spline (same XY, z varying): PER/TAN are rejected explicitly instead of
        // answering with z = 0 points that do not lie on the 3D curve.
        let spatial = cadcraft_geom::Spline::from_control(
            vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 10.0, 20.0), Vec3::new(20.0, 10.0, 20.0), Vec3::new(30.0, 0.0, 0.0)],
            3,
        );
        let mut doc2 = Drawing::new_imperial();
        doc2.add(&Space::Model, Common::default(), EntityKind::Spline(spatial)).unwrap();
        let base3 = Vec3::new(15.0, -20.0, 10.0);
        let cursor_q = cam.project_point(Vec3::new(foot.x, foot.y, 0.0));
        assert!(
            snap_3d_endpoints_with_base_and_deferred(&doc2, &Space::Model, &cam, cursor_q, 5.0, mode::PER, Some(base3), false, 0).is_none(),
            "PER on a spatial spline must be rejected, not answered with a z = 0 point"
        );
        assert!(
            snap_3d_endpoints_with_base_and_deferred(&doc2, &Space::Model, &cam, cursor_q, 5.0, mode::TAN, Some(base3), false, 0).is_none(),
            "TAN on a spatial spline must be rejected, not answered with a z = 0 point"
        );
    }
}
