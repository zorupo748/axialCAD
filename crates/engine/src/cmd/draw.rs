//! Draw commands: LINE, PLINE, CIRCLE, ARC, RECTANG, POLYGON, ELLIPSE, POINT, XLINE, RAY,
//! SPLINE, DONUT, TEXT, MTEXT. Each has a JSON form and an interactive prompt sequence.

use cadcraft_doc::{EntityKind, HAlign, MText, Point, RayLine, Text, VAlign};
use cadcraft_geom::{Arc, Circle, Ellipse, PolyVertex, Polyline, Spline, Vec2, arc_to_bulge, bulge_to_arc};
use serde_json::{Value, json};

use super::helpers::*;
use super::machines::number;
use super::pline_opts::{Outcome, PlineAsk};
use super::*;
use crate::{Accept, Input, Interactive, Prompt, Result, Session, Step, snap};

/// Every draw command's spec: JSON parameters, menu path, aliases and the interactive prompt
/// machine each command starts.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("line", "Line", run_line)
            .menu(&["Draw", "Line"])
            .alias(&["l"])
            .params("{points: [[x,y],...], closed?: bool}")
            .interactive(|_| Ok(Box::new(LineM::default()))),
        CommandSpec::new("pline", "Polyline", run_pline)
            .menu(&["Draw", "Polyline"])
            .alias(&["pl"])
            .params("{vertices: [[x,y] | {p:[x,y], bulge, startWidth, endWidth}], closed?, width?, elevation?, plane?: \"xy\"|\"xz\"|\"yz\"} — explicit vertices are interpreted in the active UCS; with `plane` they are interpreted in that plane instead (\"xz\"/\"yz\" produce vertical profiles when extruded; the drawing plane commands only affect interactive cursor clicks)")
            .interactive(|_| Ok(Box::new(PlineM::default()))),
        CommandSpec::new("circle", "Circle", run_circle)
            .menu(&["Draw", "Circle", "Center, Radius"])
            .alias(&["c"])
            .params("{center, radius} | {center, diameter} | {p1, p2} | {p1, p2, p3}")
            .interactive(|_| Ok(Box::new(CircleM::default()))),
        CommandSpec::new("arc", "Arc", run_arc)
            .menu(&["Draw", "Arc", "3 Points"])
            .alias(&["a"])
            .params("{p1, p2, p3} | {center, radius, start, end (degrees)} | {start, center, end}")
            .interactive(|_| Ok(super::draw2::arc_machine())),
        CommandSpec::new("rectang", "Rectangle", super::draw2::run_rectang2)
            .menu(&["Draw", "Rectangle"])
            .alias(&["rec", "rectangle"])
            .params("{p1, p2 | dimensions: [l, w] (p2 picks the quadrant) | area + length|breadth, rotation? (deg), fillet?, chamfer?: [d1, d2], width?, elevation?, thickness?, center?: bool (p1 is the centre, not a corner; the size spans it evenly)}")
            .interactive(|_| Ok(Box::new(super::draw2::RectM2::default()))),
        CommandSpec::new("polygon", "Polygon", run_polygon)
            .menu(&["Draw", "Polygon"])
            .alias(&["pol"])
            .params("{sides, center, radius, inscribed?: bool, angle?: deg to a vertex (inscribed) or edge midpoint (default: bottom edge horizontal)} | {sides, edge: [[x,y],[x,y]]}")
            .interactive(|_| Ok(Box::new(PolygonM::default()))),
        CommandSpec::new("ellipse", "Ellipse", run_ellipse)
            .menu(&["Draw", "Ellipse", "Center"])
            .alias(&["el"])
            .params("{center, major: [dx,dy], ratio, start?, end? (degrees)} | {isocircle: {center, radius | diameter, plane?}}")
            .interactive(|_| Ok(Box::new(EllipseM::default()))),
        CommandSpec::new("point", "Point", run_point)
            .menu(&["Draw", "Point", "Single Point"])
            .alias(&["po", "pu", "punto"])
            .params("{at: [x,y]} | {points: [...]}")
            .interactive(|_| Ok(Box::new(PointM { multiple: false }))),
        CommandSpec::new("point.multiple", "Multiple Point", run_point)
            .menu(&["Draw", "Point", "Multiple Point"])
            .params("{points: [...]}")
            .interactive(|_| Ok(Box::new(PointM { multiple: true }))),
        CommandSpec::new("xline", "Construction Line", super::draw2::run_xline2)
            .menu(&["Draw", "Construction Line"])
            .alias(&["xl"])
            .params("{base, through} | {base, angle (degrees)} | {base, hor|ver: true} | {vertex, start, end} (bisect) | {handle, distance, side} | {handle, through} (offset)")
            .interactive(|_| Ok(Box::new(super::draw2::XlineM2::default()))),
        CommandSpec::new("ray", "Ray", run_ray)
            .menu(&["Draw", "Ray"])
            .params("{base, through}")
            .interactive(|_| Ok(Box::new(RayM::default()))),
        CommandSpec::new("spline", "Spline", run_spline)
            .menu(&["Draw", "Spline", "Fit Points"])
            .alias(&["spl"])
            .params("{fit: [[x,y],...], closed?, knots?: chord|sqrt|uniform, startTangent?, endTangent? ([dx,dy]), tolerance?} | {control: [...], degree?} | {object: handle|true, handles?} (polyline to spline)")
            .interactive(|_| Ok(Box::new(SplineM::default()))),
        CommandSpec::new("donut", "Donut", run_donut)
            .menu(&["Draw", "Donut"])
            .alias(&["do", "doughnut"])
            .params("{center, inside, outside}")
            .interactive(|_| Ok(Box::new(DonutM::default()))),
        CommandSpec::new("text", "Single Line Text", run_text)
            .menu(&["Draw", "Text", "Single Line Text"])
            .alias(&["dt", "dtext"])
            .params("{at, text, height?, rotation? (degrees), justify?: L|C|R|M|TL|TC|TR|ML|MC|MR|BL|BC|BR}")
            .interactive(|s| Ok(Box::new(TextM::new(s)))),
        CommandSpec::new("mtext", "Multiline Text", run_mtext)
            .menu(&["Draw", "Text", "Multiline Text..."])
            .alias(&["t", "mt", "-mtext"])
            .params(
                "{at, text, height?, width?, attach?: 1..9 | justify?: TL..BR, rotation?, style?, lineSpacing?, lineSpacingExact?, \
                 list?: bullet|number|lower|upper, indent?, firstIndent?, rightIndent?, tabs?: [..], align?: left|center|right|justify|distributed, \
                 columns?: {type: static|dynamic, count?, gutter?, height, heights?, reversed?}} (indents and tabs in text heights; width = one column)",
            )
            .interactive(|_| Ok(Box::new(MTextM::default()))),
        CommandSpec::new("3dface", "3D Face", run_3dface)
            .menu(&["Draw", "Modeling", "Meshes", "3D Face"])
            .alias(&["3df", "face"])
            .params("{points: [[x,y,z], ...] (3 or 4 points)}")
            .interactive(|_| Ok(Box::new(Face3dM::default()))),
    ]
}

fn added(h: cadcraft_doc::Handle) -> Result<Value> {
    Ok(json!({ "handle": h.hex() }))
}

// ---------------- JSON forms ----------------

fn run_line(s: &mut Session, p: &Value) -> Result<Value> {
    let pts = points3_param(p, "points").ok_or_else(|| bad("line", "`points` [[x,y[,z]],...] (2 or more) is required"))?;
    if pts.len() < 2 {
        return Err(bad("line", "need at least 2 points"));
    }
    // A repeated point would make a zero-length line.
    let pts = distinct_points3(&pts);
    if pts.len() < 2 {
        return Err(bad("line", "need at least 2 different points"));
    }
    let ucs = s.ucs();
    let mut hs = Vec::new();
    for w in pts.windows(2) {
        if let [a, b] = w {
            hs.push(s.add_entity(line3(ucs.to_world(*a), ucs.to_world(*b)))?.hex());
        }
    }
    if bool_or(p, "closed", false)
        && pts.len() > 2
        && let (Some(a), Some(b)) = (pts.last(), pts.first())
        && !a.near(*b, 1e-12)
    {
        hs.push(s.add_entity(line3(ucs.to_world(*a), ucs.to_world(*b)))?.hex());
    }
    Ok(json!({ "handles": hs }))
}

fn vertex3_value(v: &Value) -> Option<(PolyVertex, f64)> {
    if let Some(p3) = point3_value(v) {
        return Some((PolyVertex::new(p3.xy()), p3.z));
    }
    let p3 = point3_value(v.get("p")?)?;
    Some((
        PolyVertex { p: p3.xy(), bulge: f64_or(v, "bulge", 0.0), start_width: f64_or(v, "startWidth", 0.0), end_width: f64_or(v, "endWidth", 0.0) },
        p3.z,
    ))
}

fn pline_in_ucs(ucs: &cadcraft_geom::UcsFrame, verts: &[PolyVertex], elevation: f64, width: f64, closed: bool) -> (EntityKind, Vec3) {
    if ucs.is_world() {
        let mut k = lwpoly(verts.to_vec(), closed);
        if let EntityKind::LwPolyline(pl) = &mut k {
            pl.const_width = width;
            pl.elevation = elevation;
        }
        (k, Vec3::Z)
    } else {
        let normal = ucs.z_axis;
        let mut ocs_elevation = 0.0;
        let vs = verts
            .iter()
            .map(|v| {
                let wcs_3d = ucs.to_world(Vec3::new(v.p.x, v.p.y, elevation));
                let ocs_3d = cadcraft_geom::Mat4::wcs_to_ocs(normal, wcs_3d);
                ocs_elevation = ocs_3d.z;
                PolyVertex { p: ocs_3d.xy(), bulge: v.bulge, start_width: v.start_width, end_width: v.end_width }
            })
            .collect();
        let mut k = lwpoly(vs, closed);
        if let EntityKind::LwPolyline(pl) = &mut k {
            pl.const_width = width;
            pl.elevation = ocs_elevation;
        }
        (k, normal)
    }
}

fn run_pline(s: &mut Session, p: &Value) -> Result<Value> {
    let raw = p.get("vertices").or_else(|| p.get("points")).and_then(Value::as_array);
    for v in raw.into_iter().flatten() {
        size_param("pline", v, "startWidth", true)?;
        size_param("pline", v, "endWidth", true)?;
    }
    let parsed: Vec<(PolyVertex, f64)> = raw.map(|a| a.iter().filter_map(vertex3_value).collect()).unwrap_or_default();
    if parsed.len() < 2 {
        return Err(bad("pline", "`vertices` needs at least 2 points"));
    }
    let first_z = parsed[0].1;
    if parsed.iter().any(|(_, z)| (*z - first_z).abs() > 1e-6) {
        return Err(bad("pline", "PLINE vertices must be coplanar (use 3DPOLY for non-planar 3D polylines)"));
    }
    let elevation = p.get("elevation").and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(first_z);
    let vs: Vec<PolyVertex> = parsed.into_iter().map(|(v, _)| v).collect();
    let width = size_param("pline", p, "width", true)?.unwrap_or(0.0);
    // `plane` interprets the 2D vertices in an explicit plane instead of the active UCS:
    // "xy" = world XY, "xz" = XZ (vertical rib when extruded), "yz" = YZ.
    let ucs = match p.get("plane").and_then(Value::as_str) {
        Some(plane) => {
            let preset = match plane.trim().to_ascii_lowercase().as_str() {
                "xy" => "top",
                "xz" => "front",
                "yz" => "right",
                other => return Err(bad("pline", format!("unknown `plane` `{other}`; expected \"xy\", \"xz\" or \"yz\""))),
            };
            cadcraft_geom::UcsFrame::preset(preset).ok_or_else(|| bad("pline", format!("unknown `plane` preset `{preset}`")))?
        }
        None => s.ucs(),
    };
    let (k, normal) = pline_in_ucs(&ucs, &vs, elevation, width, bool_or(p, "closed", false));
    added(s.add_entity_with_extrusion(k, normal)?)
}

pub(crate) fn run_circle(s: &mut Session, p: &Value) -> Result<Value> {
    let ucs = s.ucs();
    let mut extrusion = ucs.z_axis;
    let (center_wcs, r) = if let Some(center3) = point3_param(p, "center") {
        let r = match size_param("circle", p, "radius", false)? {
            Some(r) => r,
            None => size_param("circle", p, "diameter", false)?.ok_or_else(|| bad("circle", "`radius` or `diameter` is required"))? / 2.0,
        };
        (ucs.to_world(center3), r)
    } else if let Some(center2) = point_param(p, "center") {
        let r = match size_param("circle", p, "radius", false)? {
            Some(r) => r,
            None => size_param("circle", p, "diameter", false)?.ok_or_else(|| bad("circle", "`radius` or `diameter` is required"))? / 2.0,
        };
        (ucs.to_world2(center2), r)
    } else if let (Some(a), Some(b)) = (
        point3_param(p, "p1").or_else(|| point_param(p, "p1").map(|q| Vec3::new(q.x, q.y, 0.0))),
        point3_param(p, "p2").or_else(|| point_param(p, "p2").map(|q| Vec3::new(q.x, q.y, 0.0))),
    ) {
        match point3_param(p, "p3").or_else(|| point_param(p, "p3").map(|q| Vec3::new(q.x, q.y, 0.0))) {
            Some(c3) => {
                let w1 = ucs.to_world(a);
                let w2 = ucs.to_world(b);
                let w3 = ucs.to_world(c3);
                let a_vec = w2 - w1;
                let b_vec = w3 - w1;
                let n_raw = a_vec.cross(b_vec);
                let n_len = n_raw.len();
                if !(n_len > 1e-12 && n_len.is_finite()) {
                    return Err(bad("circle", "points are collinear"));
                }
                let normal = n_raw / n_len;
                let denom = 2.0 * n_raw.dot(n_raw);
                let center_wcs = w1 + (n_raw.cross(a_vec) * b_vec.dot(b_vec) + b_vec.cross(n_raw) * a_vec.dot(a_vec)) / denom;
                let r = center_wcs.dist(w1);
                extrusion = normal;
                (center_wcs, r)
            }
            None => {
                if (a.z - b.z).abs() > 1e-6 {
                    return Err(bad("circle", "2-point circle requires coplanar points in the active UCS (equal Z)"));
                }
                let ci = Circle::from_2_points(a.xy(), b.xy());
                (ucs.to_world(Vec3::new(ci.center.x, ci.center.y, a.z)), ci.radius)
            }
        }
    } else {
        return Err(bad("circle", "give {center, radius} or {p1, p2[, p3]}"));
    };
    if !(r > 1e-12 && r.is_finite()) {
        return Err(bad("circle", "radius must be positive"));
    }
    let hd = s.add_entity_with_extrusion(cadcraft_doc::EntityKind::Circle(cadcraft_doc::Circle { center: center_wcs, radius: r }), extrusion)?;
    s.doc_mut()?.header.set_f64("CIRCLERAD", r);
    added(hd)
}

fn run_arc(s: &mut Session, p: &Value) -> Result<Value> {
    let ucs = s.ucs();
    let (kind, extrusion) = if let (Some(a), Some(b), Some(c)) = (point3_param(p, "p1"), point3_param(p, "p2"), point3_param(p, "p3")) {
        let w1 = ucs.to_world(a);
        let w2 = ucs.to_world(b);
        let w3 = ucs.to_world(c);
        super::draw2::arc_3p_spatial(w1, w2, w3).ok_or_else(|| bad("arc", "points are collinear"))?
    } else if let (Some(st), Some(c), Some(e)) = (point3_param(p, "start"), point3_param(p, "center"), point3_param(p, "end")) {
        if (st.z - c.z).abs() > 1e-6 || (e.z - c.z).abs() > 1e-6 {
            return Err(bad("arc", "start, center, and end must be coplanar in the active UCS (equal Z)"));
        }
        let a = Arc::from_start_center_end(st.xy(), c.xy(), e.xy());
        // Zero or non-finite radius (e.g. start == center): refuse, like the interactive ARC and the
        // arc.* variants, before anything is added (#85).
        let a = super::curves::finite_arc(a).ok_or_else(|| bad("arc", "these values do not define an arc"))?;
        super::draw2::arc_in_ucs(a, &ucs, c.z)
    } else if let Some(c) = point3_param(p, "center") {
        let r = f64_req("arc", p, "radius")?;
        // Checked before `Arc::new`, which would turn a negative radius positive (zero is
        // refused below).
        if r < 0.0 {
            return Err(bad("arc", "`radius` must be positive"));
        }
        let a = Arc::new(c.xy(), r, f64_req("arc", p, "start")?.to_radians(), f64_req("arc", p, "end")?.to_radians());
        let a = super::curves::finite_arc(a).ok_or_else(|| bad("arc", "these values do not define an arc"))?;
        super::draw2::arc_in_ucs(a, &ucs, c.z)
    } else {
        return Err(bad("arc", "give {p1,p2,p3}, {start,center,end} or {center,radius,start,end}"));
    };
    added(s.add_entity_with_extrusion(kind, extrusion)?)
}

fn polygon_entity_in_ucs(ucs: &cadcraft_geom::UcsFrame, vs: Vec<PolyVertex>, elev: f64) -> (EntityKind, Vec3) {
    let mut ocs_z = elev;
    let ocs_vs: Vec<PolyVertex> = vs
        .into_iter()
        .map(|v| {
            let wcs = ucs.to_world(Vec3::new(v.p.x, v.p.y, elev));
            let ocs = cadcraft_geom::Mat4::wcs_to_ocs(ucs.z_axis, wcs);
            ocs_z = ocs.z;
            PolyVertex { p: ocs.xy(), ..v }
        })
        .collect();
    let mut k = lwpoly(ocs_vs, true);
    if let EntityKind::LwPolyline(ref mut pl) = k {
        pl.elevation = ocs_z;
    }
    (k, ucs.z_axis)
}

fn run_polygon(s: &mut Session, p: &Value) -> Result<Value> {
    // A `sides` that is not a whole number (e.g. -3) is refused, not replaced by the default 4.
    let n = match p.get("sides") {
        None | Some(Value::Null) => 4,
        Some(v) => v.as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(0),
    };
    if !(3..=1024).contains(&n) {
        return Err(bad("polygon", "sides must be 3..1024"));
    }
    let ucs = s.ucs();
    let (vs, elev) = if let Some(e) = points3_param(p, "edge").or_else(|| points_param(p, "edge").map(|v| v.into_iter().map(v3).collect())) {
        let (Some(a), Some(b)) = (e.first(), e.get(1)) else { return Err(bad("polygon", "edge needs 2 points")) };
        if a.xy().near(b.xy(), 1e-12) {
            return Err(bad("polygon", "edge endpoints must differ"));
        }
        (polygon_from_edge(a.xy(), b.xy(), n), a.z)
    } else {
        let c3 = match point3_param(p, "center") {
            Some(c) => c,
            None => v3(point_req("polygon", p, "center")?),
        };
        let c = c3.xy();
        let r = size_param("polygon", p, "radius", false)?.ok_or_else(|| bad("polygon", "`radius` (number) is required"))?;
        let inscribed = bool_or(p, "inscribed", true);
        // Without an angle, the bottom edge is horizontal, as with a typed radius.
        let rp = match p.get("angle").and_then(Value::as_f64).filter(|a| a.is_finite()) {
            Some(a) => Vec2::polar(c, r, a.to_radians()),
            None => polygon_typed_radius_point(c, n, r, inscribed),
        };
        (polygon_vertices(c, n, rp, inscribed), c3.z)
    };
    let (k, ext) = polygon_entity_in_ucs(&ucs, vs, elev);
    added(s.add_entity_with_extrusion(k, ext)?)
}

fn run_ellipse(s: &mut Session, p: &Value) -> Result<Value> {
    if p.get("isocircle").is_some() {
        return super::settings::iso::run_isocircle(s, p);
    }
    let c = point3_param(p, "center")
        .or_else(|| point_param(p, "center").map(|q| Vec3::new(q.x, q.y, 0.0)))
        .ok_or_else(|| bad("ellipse", "`center` is required"))?;
    let m = point3_param(p, "major")
        .or_else(|| point_param(p, "major").map(|q| Vec3::new(q.x, q.y, 0.0)))
        .ok_or_else(|| bad("ellipse", "`major` is required"))?;
    if m.z.abs() > 1e-6 {
        return Err(bad("ellipse", "major axis must lie in the active UCS plane"));
    }
    let ratio = f64_req("ellipse", p, "ratio")?;
    if !(ratio > 0.0 && ratio <= 1.0) || m.xy().len() < 1e-12 {
        return Err(bad("ellipse", "ratio must be in (0, 1] and major non-zero"));
    }
    let start = f64_or(p, "start", 0.0).to_radians();
    let end = f64_or(p, "end", 360.0).to_radians();
    let ucs = s.ucs();
    let center = ucs.to_world(c);
    let major = ucs.x_axis * m.x + ucs.y_axis * m.y;
    added(s.add_entity_with_extrusion(EntityKind::Ellipse(cadcraft_doc::Ellipse { center, major, ratio, start, end }), ucs.z_axis)?)
}

fn run_point(s: &mut Session, p: &Value) -> Result<Value> {
    let ucs = s.ucs();
    let pts = match point3_param(p, "at").or_else(|| point_param(p, "at").map(|q| Vec3::new(q.x, q.y, 0.0))) {
        Some(a) => vec![a],
        None => points3_param(p, "points").ok_or_else(|| bad("point", "`at` or `points` is required"))?,
    };
    let mut hs = Vec::new();
    for q in pts {
        hs.push(s.add_entity(EntityKind::Point(Point { p: ucs.to_world(q), angle: 0.0 }))?.hex());
    }
    Ok(json!({ "handles": hs }))
}

fn run_ray(s: &mut Session, p: &Value) -> Result<Value> {
    let b = point3_req("ray", p, "base")?;
    let t = point3_req("ray", p, "through")?;
    let dir = (t - b).normalized();
    if dir == Vec3::ZERO {
        return Err(bad("ray", "through point equals base"));
    }
    added(s.add_entity(EntityKind::Ray(RayLine { base: b, dir }))?)
}

fn run_spline(s: &mut Session, p: &Value) -> Result<Value> {
    if p.get("object").is_some() {
        return super::spline_opts::run_object(s, p);
    }
    let ucs = s.ucs();
    let (sp, normal) = if let Some(f3) = points3_param(p, "fit") {
        let first_z = f3.first().map_or(0.0, |q| q.z);
        if f3.iter().any(|q| (q.z - first_z).abs() > 1e-6) {
            return Err(bad("spline", "SPLINE points must be coplanar in the current UCS"));
        }
        let f2: Vec<Vec2> = f3.iter().map(|q| q.xy()).collect();
        if distinct_points(&f2).len() < 2 {
            return Err(bad("spline", "need 2+ different fit points"));
        }
        // The points arrive in the current UCS; the spline stores them in WCS, each point
        // carrying its own z (the legacy `elevation` field is not geometry).
        let wcs: Vec<Vec3> = f3.iter().map(|q| ucs.to_world(*q)).collect();
        let sp = Spline::fit_with(&wcs, bool_or(p, "closed", false), super::spline_opts::json_options(s, p)?);
        (sp, ucs.z_axis)
    } else if let Some(c3) = points3_param(p, "control") {
        if c3.len() < 2 || c3.len() > super::curves::MAX_GEN {
            return Err(bad("spline", "need 2+ control points"));
        }
        let first_z = c3[0].z;
        if c3.iter().any(|q| (q.z - first_z).abs() > 1e-6) {
            return Err(bad("spline", "SPLINE control points must be coplanar in the current UCS"));
        }
        let wcs: Vec<Vec3> = c3.iter().map(|q| ucs.to_world(*q)).collect();
        // Degree 1..=10 as at the Degree prompt, `spline.cv` and DXF input (tessellation grows
        // with its square).
        let sp = Spline::from_control(wcs, p.get("degree").and_then(Value::as_u64).unwrap_or(3).clamp(1, 10) as usize);
        (sp, ucs.z_axis)
    } else {
        return Err(bad("spline", "`fit` or `control` points are required"));
    };
    added(s.add_entity_with_extrusion(EntityKind::Spline(sp), normal)?)
}

fn donut(center: Vec2, inside: f64, outside: f64) -> EntityKind {
    let r = (inside.abs() + outside.abs()) / 4.0;
    let w = (outside.abs() - inside.abs()).abs() / 2.0;
    let mut k = lwpoly(vec![PolyVertex::with_bulge(center - Vec2::X * r, 1.0), PolyVertex::with_bulge(center + Vec2::X * r, 1.0)], true);
    if let EntityKind::LwPolyline(pl) = &mut k {
        pl.const_width = w;
    }
    k
}

fn run_donut(s: &mut Session, p: &Value) -> Result<Value> {
    let c = point_req("donut", p, "center")?;
    let inside = size_param("donut", p, "inside", true)?.unwrap_or(0.5);
    let outside = size_param("donut", p, "outside", false)?.unwrap_or(1.0);
    if inside > outside {
        return Err(bad("donut", "`inside` must not be larger than `outside`"));
    }
    added(s.add_entity(donut(c, inside, outside))?)
}

/// Justification code → (halign, valign).
pub(crate) fn justify(j: &str) -> Option<(HAlign, VAlign)> {
    Some(match j.to_ascii_uppercase().as_str() {
        "L" | "LEFT" => (HAlign::Left, VAlign::Baseline),
        "C" | "CENTER" => (HAlign::Center, VAlign::Baseline),
        "R" | "RIGHT" => (HAlign::Right, VAlign::Baseline),
        "A" | "ALIGN" => (HAlign::Aligned, VAlign::Baseline),
        "M" | "MIDDLE" => (HAlign::Middle, VAlign::Baseline),
        "F" | "FIT" => (HAlign::Fit, VAlign::Baseline),
        "TL" => (HAlign::Left, VAlign::Top),
        "TC" => (HAlign::Center, VAlign::Top),
        "TR" => (HAlign::Right, VAlign::Top),
        "ML" => (HAlign::Left, VAlign::Middle),
        "MC" => (HAlign::Center, VAlign::Middle),
        "MR" => (HAlign::Right, VAlign::Middle),
        "BL" => (HAlign::Left, VAlign::Bottom),
        "BC" => (HAlign::Center, VAlign::Bottom),
        "BR" => (HAlign::Right, VAlign::Bottom),
        _ => return None,
    })
}

pub(crate) fn make_text_entity(s: &Session, at_wcs: Vec3, value: &str, height: f64, rotation_ocs: f64, j: (HAlign, VAlign)) -> EntityKind {
    let style = s.doc().map(|d| d.header.str("TEXTSTYLE", "Standard")).unwrap_or_else(|_| "Standard".into());
    let (h, v) = j;
    let left = h == HAlign::Left && v == VAlign::Baseline;
    EntityKind::Text(Text {
        insert: at_wcs,
        align_pt: if left { None } else { Some(at_wcs) },
        height,
        value: value.into(),
        rotation: rotation_ocs,
        width_factor: 1.0,
        oblique: 0.0,
        style,
        halign: h,
        valign: v,
    })
}

#[allow(dead_code)]
pub(crate) fn make_text(s: &Session, at: Vec2, value: &str, height: f64, rotation: f64, j: (HAlign, VAlign)) -> EntityKind {
    make_text_entity(s, v3(at), value, height, rotation, j)
}

fn run_text(s: &mut Session, p: &Value) -> Result<Value> {
    let at = point_req("text", p, "at")?;
    let text = str_param(p, "text").ok_or_else(|| bad("text", "`text` is required"))?;
    let height = f64_or(p, "height", s.doc()?.header.f64("TEXTSIZE", 0.2));
    if height <= 0.0 {
        return Err(bad("text", "height must be positive"));
    }
    let j = justify(str_param(p, "justify").unwrap_or("L")).ok_or_else(|| bad("text", "unknown justification"))?;
    let rot = f64_or(p, "rotation", 0.0).to_radians();
    let ucs = s.ucs();
    let at_wcs = ucs.to_world2(at);
    let n = ucs.z_axis;
    let (ax, ay, _) = cadcraft_geom::Mat4::ocs_basis(n);
    let d = ucs.x_axis * rot.cos() + ucs.y_axis * rot.sin();
    let rot_ocs = d.dot(ay).atan2(d.dot(ax));
    let k = make_text_entity(s, at_wcs, text, height, rot_ocs, j);
    added(s.add_entity_with_extrusion(k, n)?)
}

fn run_mtext(s: &mut Session, p: &Value) -> Result<Value> {
    let at = point_req("mtext", p, "at")?;
    let text = str_param(p, "text").ok_or_else(|| bad("mtext", "`text` is required"))?;
    let height = f64_or(p, "height", s.doc()?.header.f64("TEXTSIZE", 0.2));
    if height <= 0.0 {
        return Err(bad("mtext", "height must be positive"));
    }
    let style = match str_param(p, "style") {
        Some(n) => s.doc()?.text_style(n).map(|t| t.name.clone()).ok_or_else(|| bad("mtext", format!("no text style \"{n}\"")))?,
        None => s.doc()?.header.str("TEXTSTYLE", "Standard"),
    };
    let attach = match str_param(p, "justify") {
        Some(j) => super::mtext_opts::attach_code(j).ok_or_else(|| bad("mtext", "`justify` must be TL, TC, TR, ML, MC, MR, BL, BC or BR"))?,
        None => p.get("attach").and_then(Value::as_u64).unwrap_or(1).clamp(1, 9) as u8,
    };
    let width = f64_or(p, "width", 0.0).max(0.0);
    let k = EntityKind::MText(MText {
        insert: v3(at),
        height,
        width,
        attach,
        rotation: f64_or(p, "rotation", 0.0).to_radians(),
        style,
        contents: super::mtext_opts::json_paragraphs(p, text.replace('\n', "\\P"), height)?,
        line_spacing: f64_or(p, "lineSpacing", 1.0),
        line_spacing_exact: bool_or(p, "lineSpacingExact", false),
        columns: super::mtext_opts::json_columns(p, height, width)?,
    });
    added(s.add_entity(k)?)
}

fn run_3dface(s: &mut Session, p: &Value) -> Result<Value> {
    let pts = points3_param(p, "points").ok_or_else(|| bad("3dface", "`points` [[x,y[,z]], ...] (3 or 4 points) is required"))?;
    if pts.len() < 3 || pts.len() > 4 {
        return Err(bad("3dface", "3dface requires 3 or 4 points"));
    }
    let p0 = pts.first().copied().unwrap_or(Vec3::ZERO);
    let p1 = pts.get(1).copied().unwrap_or(Vec3::ZERO);
    let p2 = pts.get(2).copied().unwrap_or(Vec3::ZERO);
    let p3 = pts.get(3).copied().unwrap_or(p2);
    let h = s.add_entity(EntityKind::Face3d(cadcraft_doc::Face3d { corners: [p0, p1, p2, p3], hidden_edges: 0 }))?;
    added(h)
}

// ---------------- interactive ----------------

#[derive(Default)]
struct LineM {
    pts: Vec<Vec3>,
    handles: Vec<cadcraft_doc::Handle>,
    /// A first point picked as a deferred tangent/perpendicular, resolved by the next point.
    first: Option<snap::Deferred>,
    /// Resolve exactly one free continuation point on global Z=0.
    point_on_z0: bool,
    pick_extension: bool,
    extension: Option<(Vec3, Vec3)>,
}

impl LineM {
    /// Draw the first segment from the deferred first point to `end`.
    fn resolve_first(&mut self, s: &mut Session, first: snap::Deferred, end: snap::LineEnd3) -> Result<Step> {
        let plane = s.drawing_plane();
        let (a3, b3) = match (first.curve3d, end) {
            (None, snap::LineEnd3::Deferred(d2)) if d2.curve3d.is_none() => {
                let Some((a, b)) = snap::resolve_deferred(snap::LineEnd::Deferred(first), snap::LineEnd::Deferred(d2)) else {
                    let what = if first.mode == snap::mode::TAN { "tangent" } else { "perpendicular" };
                    return Err(crate::EngineError::Other(format!("No {what} line through that point; pick another point.")));
                };
                let offset = s.effective_drawing_plane_offset();
                (plane.embed(a, offset), plane.embed(b, offset))
            }
            _ => {
                let Some((a3, b3)) = snap::resolve_deferred_3d(snap::LineEnd3::Deferred(first), end) else {
                    let what = if first.mode == snap::mode::TAN { "tangent" } else { "perpendicular" };
                    return Err(crate::EngineError::Other(format!("No {what} line through that point; pick another point.")));
                };
                (a3, b3)
            }
        };
        self.handles.push(s.add_entity(line3(a3, b3))?);
        self.pts = vec![a3, b3];
        self.first = None;
        s.last_point = plane.coordinates(b3);
        s.last_point3 = b3;
        Ok(Step::Continue)
    }

    /// Draw the first segment from the deferred first point to `p`, resolving typed polar if present.
    fn resolve_first_point(&mut self, s: &mut Session, first: snap::Deferred, p: Vec2, captured: Option<Vec3>) -> Result<Step> {
        let plane = s.drawing_plane();
        if let Some((dist, ang)) = s.last_polar.take() {
            if first.curve3d.is_some() {
                let dir2 = Vec2::new(ang.cos(), ang.sin());
                let dir3 = (plane.embed(dir2, 0.0) - plane.embed(Vec2::ZERO, 0.0)).normalized();
                if let Some(t3) = snap::tangent_point_in_direction_3d(&first, dir3, first.at3.unwrap_or(Vec3::ZERO)) {
                    let e3 = captured.unwrap_or(t3 + dir3 * dist);
                    self.handles.push(s.add_entity(line3(t3, e3))?);
                    self.pts = vec![t3, e3];
                    s.last_point = plane.coordinates(e3);
                    s.last_point3 = e3;
                    self.first = None;
                    return Ok(Step::Continue);
                }
            } else if let Some(t) = snap::tangent_point_in_direction(&first.curve, ang, first.at) {
                let e = t + Vec2::new(ang.cos(), ang.sin()) * dist;
                let offset = captured.map_or(s.effective_drawing_plane_offset(), |p3| plane.normal_offset(p3));
                let t3 = plane.embed(t, offset);
                let e3 = captured.unwrap_or_else(|| plane.embed(e, offset));
                self.handles.push(s.add_entity(line3(t3, e3))?);
                self.pts = vec![t3, e3];
                s.last_point = plane.coordinates(e3);
                s.last_point3 = e3;
                self.first = None;
                return Ok(Step::Continue);
            }
        }
        let offset = captured
            .map_or_else(|| first.at3.map_or_else(|| s.effective_drawing_plane_offset(), |a3| plane.normal_offset(a3)), |p3| plane.normal_offset(p3));
        let (a3, b3) = if first.curve3d.is_some() {
            let p3 = captured.unwrap_or_else(|| plane.embed(p, offset));
            let Some((a3, b3)) = snap::resolve_deferred_3d(snap::LineEnd3::Deferred(first), snap::LineEnd3::Point(p3)) else {
                let what = if first.mode == snap::mode::TAN { "tangent" } else { "perpendicular" };
                return Err(crate::EngineError::Other(format!("No {what} line through that point; pick another point.")));
            };
            (a3, b3)
        } else {
            let Some((a, b)) = snap::resolve_deferred(snap::LineEnd::Deferred(first), snap::LineEnd::Point(p)) else {
                let what = if first.mode == snap::mode::TAN { "tangent" } else { "perpendicular" };
                return Err(crate::EngineError::Other(format!("No {what} line through that point; pick another point.")));
            };
            (plane.embed(a, offset), captured.unwrap_or_else(|| plane.embed(b, offset)))
        };
        self.handles.push(s.add_entity(line3(a3, b3))?);
        self.pts = vec![a3, b3];
        self.first = None;
        s.last_point = plane.coordinates(b3);
        s.last_point3 = b3;
        Ok(Step::Continue)
    }

    fn push_point(&mut self, s: &mut Session, p: Vec3) -> Result<Step> {
        if let Some(last) = self.pts.last().copied() {
            if last.near(p, 1e-12) {
                return Ok(Step::Continue);
            }
            self.handles.push(s.add_entity(line3(last, p))?);
        }
        self.pts.push(p);
        s.last_point = s.drawing_plane().coordinates(p);
        s.last_point3 = p;
        s.invalidate_cursor3();
        Ok(Step::Continue)
    }
}

impl Interactive for LineM {
    fn name(&self) -> &'static str {
        "LINE"
    }
    fn begin(&mut self, s: &mut Session) -> Result<Step> {
        s.settings.zlock = false;
        Ok(Step::Continue)
    }
    fn prompt(&self, s: &Session) -> Prompt {
        if self.pick_extension {
            let mut prompt = Prompt::new("Select a line near the endpoint to continue", Accept::POINT);
            prompt.picks_entity_point = true;
            return prompt;
        }
        if self.extension.is_some() {
            return Prompt::new("3D extension locked. Enter new segment length", Accept::NUMBER);
        }
        let base = self.pts.last().map(|p| if self.point_on_z0 { p.xy() } else { s.drawing_plane().coordinates(*p) });
        let base3 = self.pts.last().copied();
        let kw_v = if s.settings.zlock { "NoVertical" } else { "Vertical" };
        let message = if self.point_on_z0 { "Specify next point on global Z=0" } else { "Specify next point" };
        let point_options = if self.point_on_z0 { vec!["Free", kw_v, "Undo"] } else { vec!["Z=0", "Free", kw_v, "Undo"] };
        match self.pts.len() {
            0 if self.first.is_some() => Prompt::new("Specify next point", Accept::POINT).kw(&["Undo"]).deferred(),
            0 => Prompt::new("Specify first point", Accept::POINT).kw(&["COntinue"]).deferred(),
            1 | 2 => {
                let mut prompt = Prompt::new(message, Accept::POINT).kw(&point_options).base3_opt(base3).base_opt(base);
                prompt.global_xy_zero = self.point_on_z0;
                prompt
            }
            _ => {
                let mut options = vec!["Close"];
                options.extend(point_options);
                let mut prompt = Prompt::new(message, Accept::POINT).kw(&options).base3_opt(base3).base_opt(base);
                prompt.global_xy_zero = self.point_on_z0;
                prompt
            }
        }
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        if self.pick_extension {
            if matches!(i, Input::Enter | Input::Cancel) {
                return Ok(Step::Cancel);
            }
            let Input::EntityPoint { handle: Some(handle), point3: Some(pick), .. } = i else {
                return Err(crate::EngineError::Other("Pick a visible line near an endpoint.".into()));
            };
            let Some(EntityKind::Line(line)) = s.doc()?.entity(handle).map(|e| &e.kind) else {
                return Err(crate::EngineError::Other("Pick a line to continue it.".into()));
            };
            let (origin, opposite) = if pick.dist(line.a) <= pick.dist(line.b) { (line.a, line.b) } else { (line.b, line.a) };
            let axis = origin - opposite;
            let length = axis.len();
            if !length.is_finite() || length <= 1e-12 {
                return Err(crate::EngineError::Other("Invalid line length.".into()));
            }
            self.extension = Some((origin, axis / length));
            self.pick_extension = false;
            return Ok(Step::Continue);
        }
        if let Some((origin, direction)) = self.extension {
            if matches!(i, Input::Enter | Input::Cancel) {
                return Ok(Step::Cancel);
            }
            let Input::Text(distance) = i else {
                return Err(crate::EngineError::Other("Enter a positive length for the new segment.".into()));
            };
            let length = number(&distance)
                .filter(|n| *n > 0.0)
                .ok_or_else(|| crate::EngineError::Other("Enter a positive length for the new segment.".into()))?;
            let end = origin + direction * length;
            if !end.is_finite() || end == origin {
                return Err(crate::EngineError::Other("The new endpoint cannot be represented.".into()));
            }
            self.push_point(s, origin)?;
            self.push_point(s, end)?;
            return Ok(Step::Done);
        }
        if self.pts.is_empty()
            && let Some(first) = self.first
        {
            match i {
                Input::Point(p) => return self.resolve_first_point(s, first, p, None),
                Input::Point3(p3) => return self.resolve_first_point(s, first, s.drawing_plane().coordinates(p3), Some(p3)),
                Input::Deferred(d) => return self.resolve_first(s, first, snap::LineEnd3::Deferred(d)),
                _ => {}
            }
        }
        match i {
            Input::Keyword(k) if k == "COntinue" && self.pts.is_empty() && self.first.is_none() => {
                self.pick_extension = true;
                Ok(Step::Continue)
            }
            Input::Deferred(d) if self.pts.is_empty() => {
                self.first = Some(d);
                Ok(Step::Continue)
            }
            // A deferred pick with a known last point (not offered by the prompt, but harmless).
            Input::Deferred(d) => match self.pts.last().copied() {
                Some(last) => match snap::resolve_deferred_3d(snap::LineEnd3::Point(last), snap::LineEnd3::Deferred(d)) {
                    Some((_, p3)) => self.input(s, Input::Point3(p3)),
                    None => Err(crate::EngineError::Other("No tangent or perpendicular from the last point.".into())),
                },
                None => Ok(Step::Continue),
            },
            Input::Point(p) => {
                if self.point_on_z0 {
                    self.point_on_z0 = false;
                    s.echo("Z=0 point mode disabled for explicit 2D coordinates; normal LINE coordinates are unchanged.");
                }
                if s.settings.zlock
                    && let Some(last) = self.pts.last()
                    && !s.input_is_snapped
                    && !s.input_is_explicit
                {
                    let z = s.cursor3.z;
                    self.push_point(s, Vec3::new(last.x, last.y, z))
                } else if let Some(last) = self.pts.last() {
                    self.push_point(s, s.drawing_plane().embed(p, s.drawing_plane().normal_offset(*last)))
                } else {
                    self.push_point(s, s.drawing_plane().embed(p, s.effective_drawing_plane_offset()))
                }
            }
            Input::Point3(p3) => {
                if self.point_on_z0 && p3.z != 0.0 {
                    return Err(crate::EngineError::Other(
                        "The point is not on global Z=0. Choose Free to enter this 3D point without changing its coordinates.".into(),
                    ));
                }
                let point_on_z0 = self.point_on_z0;
                if point_on_z0 {
                    self.point_on_z0 = false;
                }
                if s.settings.zlock
                    && let Some(last) = self.pts.last()
                    && !point_on_z0
                    && !s.input_is_snapped
                    && !s.input_is_explicit
                {
                    self.push_point(s, Vec3::new(last.x, last.y, p3.z))
                } else {
                    // A 3D endpoint snap is an intentional WCS capture, not a 2D plane point.
                    self.push_point(s, if point_on_z0 { Vec3::new(p3.x, p3.y, 0.0) } else { p3 })
                }
            }
            Input::Keyword(k) if k == "Z=0" => {
                self.point_on_z0 = true;
                s.echo("Next free LINE point: global Z=0. ORTHO, V and soft axis tracking are bypassed; only actual Z=0 LINE endpoints can snap.");
                Ok(Step::Continue)
            }
            Input::Keyword(k) if k == "Free" => {
                if self.point_on_z0 {
                    self.point_on_z0 = false;
                    s.echo("Global Z=0 point mode disabled.");
                } else {
                    s.echo("Free point mode active.");
                }
                Ok(Step::Continue)
            }
            Input::Keyword(k) | Input::Text(k)
                if k.eq_ignore_ascii_case("Vertical")
                    || k.eq_ignore_ascii_case("V")
                    || k.eq_ignore_ascii_case("NoVertical")
                    || k.eq_ignore_ascii_case("V OFF")
                    || k.eq_ignore_ascii_case("VOFF")
                    || k.eq_ignore_ascii_case("Horizontal")
                    || k.eq_ignore_ascii_case("H")
                    || k.eq_ignore_ascii_case("V ON")
                    || k.eq_ignore_ascii_case("VON") =>
            {
                let enable = if k.eq_ignore_ascii_case("V OFF")
                    || k.eq_ignore_ascii_case("VOFF")
                    || k.eq_ignore_ascii_case("NoVertical")
                    || k.eq_ignore_ascii_case("Horizontal")
                    || k.eq_ignore_ascii_case("H")
                {
                    false
                } else if k.eq_ignore_ascii_case("V ON") || k.eq_ignore_ascii_case("VON") {
                    true
                } else {
                    !s.settings.zlock
                };
                s.settings.zlock = enable;
                if s.settings.zlock {
                    s.echo("Z-Axis vertical constraint enabled.");
                } else {
                    s.echo("Z-Axis vertical constraint disabled.");
                }
                Ok(Step::Continue)
            }
            Input::Keyword(k) if k == "Undo" => {
                if self.first.take().is_some() {
                    return Ok(Step::Continue);
                }
                if let Some(h) = self.handles.pop() {
                    s.doc_mut()?.remove_entity(h);
                }
                self.pts.pop();
                if let Some(last) = self.pts.last() {
                    s.last_point = s.drawing_plane().coordinates(*last);
                    s.last_point3 = *last;
                }
                s.invalidate_cursor3();
                Ok(Step::Continue)
            }
            Input::Keyword(k) if k == "Close" => {
                s.settings.zlock = false;
                s.invalidate_cursor3();
                if let (Some(a), Some(b)) = (self.pts.last().copied(), self.pts.first().copied()) {
                    s.add_entity(line3(a, b))?;
                }
                Ok(Step::Done)
            }
            Input::Cancel => {
                s.settings.zlock = false;
                s.invalidate_cursor3();
                Ok(Step::Cancel)
            }
            Input::Enter => {
                s.settings.zlock = false;
                s.invalidate_cursor3();
                Ok(Step::Done)
            }
            _ => Err(crate::EngineError::Other("Point or option keyword required.".into())),
        }
    }
    fn preview(&self, s: &Session, c: Vec2) -> Vec<EntityKind> {
        if let Some((origin, direction)) = self.extension {
            let cam = s.camera();
            let cursor = cam.project_point(s.cursor3);
            let default_length = cam.height * 0.15;
            let length = cam.unproject_axis_coordinate(cursor, origin, direction).filter(|n| *n > 1e-12).unwrap_or(default_length);
            let end = origin + direction * length;
            return if end.is_finite() { vec![line3(origin, end)] } else { Vec::new() };
        }
        if let Some(first) = self.first {
            // Over a second curve, show the tangent-to-tangent line the click would draw.
            let plane = s.drawing_plane();
            let c3 = if plane.coordinates(s.cursor3).near(c, 1e-6) {
                s.cursor3
            } else {
                let offset = first.at3.map_or_else(|| s.effective_drawing_plane_offset(), |a3| plane.normal_offset(a3));
                plane.embed(c, offset)
            };
            let end = s.cursor_deferred.map_or(snap::LineEnd3::Point(c3), snap::LineEnd3::Deferred);
            return snap::resolve_deferred_3d(snap::LineEnd3::Deferred(first), end).map(|(a3, b3)| vec![line3(a3, b3)]).unwrap_or_default();
        }
        self.pts.last().map(|l| vec![line3(*l, s.cursor3)]).unwrap_or_default()
    }
}

#[derive(Default)]
struct PlineM {
    verts: Vec<PolyVertex>,
    elevation: f64,
    arc_mode: bool,
    /// Total width at the start and end of the next segment (Width / Halfwidth answers).
    start_w: f64,
    end_w: f64,
    handle: Option<cadcraft_doc::Handle>,
    /// 1 = asking the starting width, 2 = the ending width.
    asking_width: u8,
    /// The widths are being asked as half-widths (centre line to edge).
    half: bool,
    /// An option asking further questions (arc mode's Angle, CEnter…, line mode's Length).
    ask: Option<PlineAsk>,
}

impl PlineM {
    #[allow(dead_code)]
    fn entity(&self, closed: bool) -> EntityKind {
        let mut k = lwpoly(self.verts.clone(), closed);
        if let EntityKind::LwPolyline(pl) = &mut k {
            // Every segment the same uniform width: store it as the constant width, as before.
            let segs = if closed { pl.vertices.len() } else { pl.vertices.len().saturating_sub(1) };
            let w = pl.vertices.first().map_or(0.0, |v| v.start_width);
            if pl.vertices.iter().take(segs).all(|v| v.start_width == w && v.end_width == w) {
                pl.const_width = w;
                for v in &mut pl.vertices {
                    (v.start_width, v.end_width) = (0.0, 0.0);
                }
            }
        }
        k
    }
    /// The next segment, starting at the last vertex, takes the requested widths (#104); the
    /// segments after it are uniform at the ending width, as in AutoCAD.
    fn begin_segment(&mut self) {
        if let Some(last) = self.verts.last_mut() {
            (last.start_width, last.end_width) = (self.start_w, self.end_w);
            self.start_w = self.end_w;
        }
    }
    fn sync(&mut self, s: &mut Session, closed: bool) -> Result<()> {
        if self.verts.len() < 2 {
            if let Some(h) = self.handle.take() {
                s.doc_mut()?.remove_entity(h);
            }
            return Ok(());
        }
        let (k, normal) = pline_in_ucs(&s.ucs(), &self.verts, self.elevation, 0.0, closed);
        let k = match k {
            EntityKind::LwPolyline(mut pl) => {
                let segs = if closed { pl.vertices.len() } else { pl.vertices.len().saturating_sub(1) };
                let w = pl.vertices.first().map_or(0.0, |v| v.start_width);
                if pl.vertices.iter().take(segs).all(|v| v.start_width == w && v.end_width == w) {
                    pl.const_width = w;
                    for v in &mut pl.vertices {
                        (v.start_width, v.end_width) = (0.0, 0.0);
                    }
                }
                EntityKind::LwPolyline(pl)
            }
            other => other,
        };
        match self.handle {
            Some(h) => {
                s.doc_mut()?.modify_entity(h, |e| {
                    e.kind = k;
                    e.common.extrusion = normal;
                })?;
            }
            None => self.handle = Some(s.add_entity_with_extrusion(k, normal)?),
        }
        Ok(())
    }
    /// The direction the polyline runs in at its last vertex (+X before the second vertex).
    fn tangent(&self) -> Vec2 {
        let n = self.verts.len();
        let Some(last) = self.verts.last() else { return Vec2::X };
        if n >= 2 {
            let prev = self.verts.get(n - 2).copied().unwrap_or_default();
            match bulge_to_arc(prev.p, last.p, prev.bulge) {
                Some((a, ccw)) => {
                    let r = (last.p - a.center).perp().normalized();
                    if ccw { r } else { -r }
                }
                None => (last.p - prev.p).normalized(),
            }
        } else {
            Vec2::X
        }
    }
    /// Bulge for a tangent-continuing arc from the last vertex to `p`.
    fn tangent_bulge(&self, p: Vec2) -> f64 {
        let Some(last) = self.verts.last() else { return 0.0 };
        let dir = self.tangent();
        let chord = p - last.p;
        // Included angle = 2 × angle between tangent and chord.
        let ang = dir.cross(chord).atan2(dir.dot(chord));
        arc_to_bulge(2.0 * ang)
    }
}

impl Interactive for PlineM {
    fn name(&self) -> &'static str {
        "PLINE"
    }
    fn prompt(&self, s: &Session) -> Prompt {
        if self.asking_width > 0 {
            let unit = if self.half { "half-width" } else { "width" };
            let (which, w) = if self.asking_width == 1 { ("starting", self.start_w) } else { ("ending", self.end_w) };
            let shown = if self.half { w / 2.0 } else { w };
            return Prompt::new(format!("Specify {which} {unit}"), Accept::NUMBER).default(format!("{shown:.4}"));
        }
        let base = self.verts.last().map(|v| v.p);
        let base3 =
            base.filter(|_| self.elevation.abs() > 1e-12 || !s.ucs().is_world()).map(|p| s.ucs().to_world(Vec3::new(p.x, p.y, self.elevation)));
        if let (Some(a), Some(st)) = (self.ask, base) {
            return a.prompt(st, self.tangent(), s);
        }
        match (self.verts.len(), self.arc_mode) {
            (0, _) => Prompt::new("Specify start point", Accept::POINT),
            (n, false) => {
                let mut kw = vec!["Arc", "Halfwidth", "Length", "Undo", "Width"];
                if n >= 2 {
                    kw.insert(1, "Close");
                }
                Prompt::new("Specify next point", Accept::POINT).kw(&kw).base_opt(base).base3_opt(base3)
            }
            (_, true) => Prompt::new("Specify endpoint of arc", Accept::POINT)
                .kw(&["Angle", "CEnter", "CLose", "Direction", "Halfwidth", "Line", "Radius", "Second pt", "Undo", "Width"])
                .base_opt(base)
                .base3_opt(base3),
        }
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        if self.asking_width > 0 {
            match i {
                Input::Text(t) => {
                    let w = number(&t).filter(|w| w.is_finite()).ok_or_else(|| crate::EngineError::Other("Requires a distance.".into()))?;
                    // Halfwidth is centre line to edge: the total width is twice the answer (#83).
                    let w = w.max(0.0) * if self.half { 2.0 } else { 1.0 };
                    if self.asking_width == 1 {
                        self.start_w = w;
                    } else {
                        self.end_w = w;
                    }
                }
                Input::Enter => {}
                _ => return Ok(Step::Continue),
            }
            if self.asking_width == 1 {
                // The ending width defaults to the starting width.
                self.end_w = self.start_w;
            }
            self.asking_width = if self.asking_width == 1 { 2 } else { 0 };
            return Ok(Step::Continue);
        }
        if let (Some(a), Some(st)) = (self.ask, self.verts.last().map(|v| v.p)) {
            let i_arc = match i {
                Input::Point3(p3) => Input::Point(s.ucs().to_local(p3).xy()),
                other => other,
            };
            match a.input(s, i_arc, st, self.tangent())? {
                Outcome::Ask(next) => self.ask = Some(next),
                Outcome::Back => self.ask = None,
                Outcome::Segment(end, bulge) => {
                    self.ask = None;
                    self.begin_segment();
                    if let Some(last) = self.verts.last_mut() {
                        last.bulge = bulge;
                    }
                    self.verts.push(PolyVertex::new(end));
                    self.sync(s, false)?;
                }
            }
            return Ok(Step::Continue);
        }
        match i {
            Input::Point3(p3) => {
                let p_local = s.ucs().to_local(p3);
                if self.verts.is_empty() {
                    self.elevation = p_local.z;
                    s.echo(format!("Current line-width is {:.4}", self.start_w));
                } else if (p_local.z - self.elevation).abs() > 1e-6 {
                    return Err(crate::EngineError::Other("Point is not coplanar with polyline plane.".into()));
                }
                let p = p_local.xy();
                self.begin_segment();
                if self.arc_mode && !self.verts.is_empty() {
                    let b = self.tangent_bulge(p);
                    if let Some(last) = self.verts.last_mut() {
                        last.bulge = b;
                    }
                }
                self.verts.push(PolyVertex::new(p));
                self.sync(s, false)?;
                Ok(Step::Continue)
            }
            Input::Point(p) => {
                if self.verts.is_empty() {
                    s.echo(format!("Current line-width is {:.4}", self.start_w));
                }
                self.begin_segment();
                if self.arc_mode && !self.verts.is_empty() {
                    let b = self.tangent_bulge(p);
                    if let Some(last) = self.verts.last_mut() {
                        last.bulge = b;
                    }
                }
                self.verts.push(PolyVertex::new(p));
                self.sync(s, false)?;
                Ok(Step::Continue)
            }
            Input::Keyword(k) => match k.as_str() {
                "Arc" => {
                    self.arc_mode = true;
                    Ok(Step::Continue)
                }
                "Line" => {
                    self.arc_mode = false;
                    Ok(Step::Continue)
                }
                "Close" | "CLose" => {
                    if self.arc_mode
                        && let Some(first) = self.verts.first().map(|v| v.p)
                    {
                        let b = self.tangent_bulge(first);
                        if let Some(last) = self.verts.last_mut() {
                            last.bulge = b;
                        }
                    }
                    // The closing segment starts at the last vertex.
                    self.begin_segment();
                    self.sync(s, true)?;
                    Ok(Step::Done)
                }
                "Undo" => {
                    self.verts.pop();
                    if let Some(l) = self.verts.last_mut() {
                        l.bulge = 0.0;
                        (l.start_width, l.end_width) = (0.0, 0.0);
                    }
                    self.sync(s, false)?;
                    Ok(Step::Continue)
                }
                "Width" | "Halfwidth" => {
                    self.half = k == "Halfwidth";
                    self.asking_width = 1;
                    Ok(Step::Continue)
                }
                k => {
                    match PlineAsk::from_keyword(k, self.arc_mode) {
                        Some(a) if !self.verts.is_empty() => self.ask = Some(a),
                        _ => return Err(crate::EngineError::Other("Point or option keyword required.".into())),
                    }
                    Ok(Step::Continue)
                }
            },
            Input::Enter => Ok(Step::Done),
            _ => Err(crate::EngineError::Other("Point or option keyword required.".into())),
        }
    }
    fn preview(&self, _s: &Session, c: Vec2) -> Vec<EntityKind> {
        let Some(last) = self.verts.last() else { return Vec::new() };
        if let Some(a) = self.ask {
            return a
                .preview(last.p, self.tangent(), c)
                .map(|(e, b)| vec![lwpoly(vec![PolyVertex::with_bulge(last.p, b), PolyVertex::new(e)], false)])
                .unwrap_or_default();
        }
        if self.arc_mode {
            let b = self.tangent_bulge(c);
            vec![lwpoly(vec![PolyVertex::with_bulge(last.p, b), PolyVertex::new(c)], false)]
        } else {
            vec![line(last.p, c)]
        }
    }
}

#[derive(Default)]
struct CircleM {
    mode: u8, // 0 center-radius, 1 = 3P, 2 = 2P, 3 = TTR
    pts: Vec<Vec3>,
    diameter: bool,
    radius_plane: Option<cadcraft_geom::UcsFrame>,
    /// The `Ttr` option hands over to the tangent-circle machine.
    delegate: Option<Box<dyn Interactive>>,
}

impl CircleM {
    fn process_point(&mut self, s: &mut Session, p3: Vec3) -> Result<Step> {
        if self.pts.is_empty() {
            if self.mode == 0 {
                self.radius_plane = Some(s.ucs().with_origin(p3));
            }
            self.pts.push(p3);
            return Ok(Step::Continue);
        }
        let p3 = self.radius_plane.map_or(p3, |plane| plane.to_world2(plane.to_local(p3).xy()));
        if !p3.is_finite() || (self.mode == 0 && self.pts.first().is_some_and(|c| c.dist(p3) < 1e-12)) {
            return Err(crate::EngineError::Other("Value must be positive and nonzero.".into()));
        }
        self.pts.push(p3);
        let done = match self.mode {
            0 if self.pts.len() == 2 => {
                let (Some(c), Some(e)) = (self.pts.first(), self.pts.get(1)) else { return Ok(Step::Continue) };
                let r = if self.diameter { c.dist(*e) / 2.0 } else { c.dist(*e) };
                Some((*c, r))
            }
            1 if self.pts.len() == 3 => {
                let ucs = s.ucs();
                let p0 = ucs.to_local(self.pts[0]);
                let p1 = ucs.to_local(self.pts[1]);
                let p2 = ucs.to_local(self.pts[2]);
                let Some(ci) = Circle::from_3_points(p0.xy(), p1.xy(), p2.xy()) else {
                    self.pts.pop();
                    return Err(crate::EngineError::Other("Points are collinear.".into()));
                };
                if !(ci.radius > 1e-12 && ci.radius.is_finite()) {
                    self.pts.pop();
                    return Err(crate::EngineError::Other("Value must be positive and nonzero.".into()));
                }
                Some((ucs.to_world(Vec3::new(ci.center.x, ci.center.y, p0.z)), ci.radius))
            }
            2 if self.pts.len() == 2 => {
                let ucs = s.ucs();
                let p0 = ucs.to_local(self.pts[0]);
                let p1 = ucs.to_local(self.pts[1]);
                let ci = Circle::from_2_points(p0.xy(), p1.xy());
                if !(ci.radius > 1e-12 && ci.radius.is_finite()) {
                    self.pts.pop();
                    return Err(crate::EngineError::Other("Value must be positive and nonzero.".into()));
                }
                let z = (p0.z + p1.z) * 0.5;
                Some((ucs.to_world(Vec3::new(ci.center.x, ci.center.y, z)), ci.radius))
            }
            _ => None,
        };
        if let Some((center, r)) = done {
            finish_circle(s, center, r, self.radius_plane)?;
            return Ok(Step::Done);
        }
        Ok(Step::Continue)
    }
}

impl Interactive for CircleM {
    fn name(&self) -> &'static str {
        "CIRCLE"
    }
    fn prompt(&self, s: &Session) -> Prompt {
        if let Some(d) = &self.delegate {
            return d.prompt(s);
        }
        let n = self.pts.len();
        let last_r = s.doc().map(|d| d.header.f64("CIRCLERAD", 0.0)).unwrap_or(0.0);
        let radius_prompt = |mut prompt: Prompt| {
            prompt.point_plane = self.radius_plane;
            prompt
        };
        match (self.mode, n) {
            (0, 0) => Prompt::new("Specify center point for circle", Accept::POINT).kw(&["3P", "2P", "Ttr (tan tan radius)"]),
            (0, _) if self.diameter => {
                radius_prompt(Prompt::new("Specify diameter of circle", Accept::POINT_OR_NUMBER).base3_opt(self.pts.first().copied()).distance())
            }
            (0, _) => {
                let p = radius_prompt(
                    Prompt::new("Specify radius of circle", Accept::POINT_OR_NUMBER)
                        .kw(&["Diameter"])
                        .base3_opt(self.pts.first().copied())
                        .distance(),
                );
                if last_r > 0.0 { p.default(format!("{last_r:.4}")) } else { p }
            }
            (1, k) => Prompt::new(
                ["Specify first point on circle", "Specify second point on circle", "Specify third point on circle"].get(k).copied().unwrap_or(""),
                Accept::POINT,
            )
            .base_opt(self.pts.last().map(|p| p.xy())),
            (2, k) => Prompt::new(
                if k == 0 { "Specify first end point of circle's diameter" } else { "Specify second end point of circle's diameter" },
                Accept::POINT,
            )
            .base_opt(self.pts.last().map(|p| p.xy())),
            _ => Prompt::new("Specify center point for circle", Accept::POINT),
        }
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        if let Some(d) = &mut self.delegate {
            return d.input(s, i);
        }
        match i {
            Input::Keyword(k) => {
                self.mode = match k.as_str() {
                    "3P" => 1,
                    "2P" => 2,
                    "Diameter" => {
                        self.diameter = true;
                        self.mode
                    }
                    _ => {
                        self.delegate = Some(Box::new(super::draw2::TanCircleM::new(true)));
                        3
                    }
                };
                Ok(Step::Continue)
            }
            Input::Point(p) => {
                let p3 = s.ucs().to_world2(p);
                self.process_point(s, p3)
            }
            Input::Point3(p3) => self.process_point(s, p3),
            Input::Text(t) if self.mode == 0 && self.pts.len() == 1 => {
                let v = number(&t).ok_or_else(|| crate::EngineError::Other("Requires numeric distance or second point.".into()))?;
                let r = if self.diameter { v / 2.0 } else { v };
                if r <= 0.0 {
                    return Err(crate::EngineError::Other("Value must be positive and nonzero.".into()));
                }
                finish_circle(s, self.pts[0], r, self.radius_plane)?;
                Ok(Step::Done)
            }
            Input::Enter if self.mode == 0 && self.pts.len() == 1 => {
                let r = s.doc()?.header.f64("CIRCLERAD", 0.0);
                if r > 0.0 {
                    finish_circle(s, self.pts[0], r, self.radius_plane)?;
                    Ok(Step::Done)
                } else {
                    Ok(Step::Continue)
                }
            }
            Input::Enter => Ok(Step::Cancel),
            Input::Text(_) if self.mode == 0 && self.pts.is_empty() => Err(crate::EngineError::Other("Point or option keyword required.".into())),
            Input::Text(_) => Err(crate::EngineError::Other("Invalid point.".into())),
            _ => Ok(Step::Continue),
        }
    }
    fn preview(&self, s: &Session, c: Vec2) -> Vec<EntityKind> {
        if let Some(d) = &self.delegate {
            return d.preview(s, c);
        }
        let ucs = s.ucs();
        let cur_3d = self.radius_plane.map_or(s.cursor3, |plane| plane.to_world2(plane.to_local(s.cursor3).xy()));
        match (self.mode, self.pts.as_slice()) {
            (0, [center]) => {
                vec![EntityKind::Line(cadcraft_doc::Line { a: *center, b: cur_3d })]
            }
            (1, [a, b]) => {
                let p0 = ucs.to_local(*a);
                let p1 = ucs.to_local(*b);
                Circle::from_3_points(p0.xy(), p1.xy(), c)
                    .map(|ci| {
                        let center = ucs.to_world(Vec3::new(ci.center.x, ci.center.y, p0.z));
                        vec![EntityKind::Circle(cadcraft_doc::Circle { center, radius: ci.radius })]
                    })
                    .unwrap_or_default()
            }
            (1, [a]) | (2, [a]) => {
                let p0 = ucs.to_local(*a);
                let ci = Circle::from_2_points(p0.xy(), c);
                let center = ucs.to_world(Vec3::new(ci.center.x, ci.center.y, p0.z));
                vec![EntityKind::Circle(cadcraft_doc::Circle { center, radius: ci.radius })]
            }
            _ => Vec::new(),
        }
    }
    fn preview_objects(&self, s: &Session, _c: Vec2) -> Vec<cadcraft_doc::Entity> {
        let cur_3d = self.radius_plane.map_or(s.cursor3, |plane| plane.to_world2(plane.to_local(s.cursor3).xy()));
        match (self.mode, self.pts.as_slice()) {
            (0, [center]) => {
                let r = if self.diameter { center.dist(cur_3d) / 2.0 } else { center.dist(cur_3d) };
                let mut common = s.current_common();
                if let Some(plane) = self.radius_plane {
                    common.extrusion = plane.z_axis;
                }
                vec![cadcraft_doc::Entity {
                    handle: cadcraft_doc::Handle(0),
                    common,
                    kind: EntityKind::Circle(cadcraft_doc::Circle { center: *center, radius: r }),
                }]
            }
            _ => Vec::new(),
        }
    }
}

fn finish_circle(s: &mut Session, center_wcs: Vec3, radius: f64, plane: Option<cadcraft_geom::UcsFrame>) -> Result<()> {
    let ucs = plane.unwrap_or_else(|| s.ucs());
    s.add_entity_with_extrusion(cadcraft_doc::EntityKind::Circle(cadcraft_doc::Circle { center: center_wcs, radius }), ucs.z_axis)?;
    s.doc_mut()?.header.set_f64("CIRCLERAD", radius);
    Ok(())
}

#[derive(Default)]
struct PolygonM {
    sides: Option<usize>,
    center: Option<Vec3>,
    edge: bool,
    edge_pts: Vec<Vec3>,
    inscribed: Option<bool>,
}

impl Interactive for PolygonM {
    fn name(&self) -> &'static str {
        "POLYGON"
    }
    fn prompt(&self, s: &Session) -> Prompt {
        let def = s.doc().map(|d| d.header.i64("POLYSIDES", 4)).unwrap_or(4);
        let ucs = s.ucs();
        match (self.sides, self.edge, self.center, self.inscribed) {
            (None, _, _, _) => Prompt::new("Enter number of sides", Accept::NUMBER).default(def.to_string()),
            (Some(_), true, _, _) => Prompt::new(
                if self.edge_pts.is_empty() { "Specify first endpoint of edge" } else { "Specify second endpoint of edge" },
                Accept::POINT,
            )
            .base3_opt(self.edge_pts.first().copied())
            .base_opt(self.edge_pts.first().map(|p| ucs.to_local(*p).xy())),
            (Some(_), false, None, _) => Prompt::new("Specify center of polygon", Accept::POINT).kw(&["Edge"]),
            (Some(_), false, Some(_), None) => Prompt::new("Enter an option", Accept::TEXT)
                .kw(&["Inscribed in circle", "Circumscribed about circle"])
                .default(if s.last_used.polygon_circumscribed { "C" } else { "I" }),
            (Some(_), false, Some(c), Some(_)) => {
                Prompt::new("Specify radius of circle", Accept::POINT_OR_NUMBER).base3(c).base(ucs.to_local(c).xy()).distance()
            }
        }
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        if self.sides.is_none() {
            let n = match &i {
                Input::Text(t) => t
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (3..=1024).contains(n))
                    .ok_or_else(|| crate::EngineError::Other("Requires an integer between 3 and 1024.".into()))?,
                Input::Enter => s.doc()?.header.i64("POLYSIDES", 4).clamp(3, 1024) as usize,
                _ => return Ok(Step::Continue),
            };
            self.sides = Some(n);
            s.doc_mut()?.header.set_i64("POLYSIDES", n as i64);
            return Ok(Step::Continue);
        }
        let n = self.sides.unwrap_or(4);
        let ucs = s.ucs();
        if self.edge {
            let p_wcs = match i {
                Input::Point3(p3) => Some(p3),
                Input::Point(p2) => Some(ucs.to_world2(p2)),
                _ => None,
            };
            if let Some(p_wcs) = p_wcs {
                let p_ucs = ucs.to_local(p_wcs);
                if self.edge_pts.first().is_some_and(|a| ucs.to_local(*a).xy().near(p_ucs.xy(), 1e-12)) {
                    return Err(crate::EngineError::Other("Edge endpoints must differ.".into()));
                }
                self.edge_pts.push(p_wcs);
                if self.edge_pts.len() == 2 {
                    let a_ucs = ucs.to_local(self.edge_pts[0]);
                    let b_ucs = ucs.to_local(self.edge_pts[1]);
                    let vs = polygon_from_edge(a_ucs.xy(), b_ucs.xy(), n);
                    let (k, ext) = polygon_entity_in_ucs(&ucs, vs, a_ucs.z);
                    s.add_entity_with_extrusion(k, ext)?;
                    return Ok(Step::Done);
                }
            }
            return Ok(Step::Continue);
        }
        match (self.center, self.inscribed, i) {
            (None, _, Input::Keyword(k)) if k == "Edge" => self.edge = true,
            (None, _, Input::Point3(p3)) => self.center = Some(p3),
            (None, _, Input::Point(p2)) => self.center = Some(ucs.to_world2(p2)),
            (Some(_), None, inp @ (Input::Keyword(_) | Input::Enter | Input::Text(_))) => {
                // Enter takes the option used last time (the prompt's default).
                let ins = match inp {
                    Input::Keyword(k) => k.starts_with('I'),
                    Input::Text(t) => !t.trim().to_ascii_lowercase().starts_with('c'),
                    _ => !s.last_used.polygon_circumscribed,
                };
                self.inscribed = Some(ins);
                s.last_used.polygon_circumscribed = !ins;
            }
            (Some(c_wcs), Some(ins), Input::Point3(p3)) => {
                let c_ucs = ucs.to_local(c_wcs);
                let p_ucs = ucs.to_local(p3);
                if c_ucs.xy().near(p_ucs.xy(), 1e-12) {
                    return Err(crate::EngineError::Other("Value must be positive and nonzero.".into()));
                }
                let vs = polygon_vertices(c_ucs.xy(), n, p_ucs.xy(), ins);
                let (k, ext) = polygon_entity_in_ucs(&ucs, vs, c_ucs.z);
                s.add_entity_with_extrusion(k, ext)?;
                return Ok(Step::Done);
            }
            (Some(c_wcs), Some(ins), Input::Point(p2)) => {
                let c_ucs = ucs.to_local(c_wcs);
                if c_ucs.xy().near(p2, 1e-12) {
                    return Err(crate::EngineError::Other("Value must be positive and nonzero.".into()));
                }
                let vs = polygon_vertices(c_ucs.xy(), n, p2, ins);
                let (k, ext) = polygon_entity_in_ucs(&ucs, vs, c_ucs.z);
                s.add_entity_with_extrusion(k, ext)?;
                return Ok(Step::Done);
            }
            (Some(c_wcs), Some(ins), Input::Text(t)) => {
                let r = number(&t).ok_or_else(|| crate::EngineError::Other("Requires numeric distance or point.".into()))?;
                if !r.is_finite() || r <= 0.0 {
                    return Err(crate::EngineError::Other("Value must be positive and nonzero.".into()));
                }
                let c_ucs = ucs.to_local(c_wcs);
                let rp = polygon_typed_radius_point(c_ucs.xy(), n, r, ins);
                let vs = polygon_vertices(c_ucs.xy(), n, rp, ins);
                let (k, ext) = polygon_entity_in_ucs(&ucs, vs, c_ucs.z);
                s.add_entity_with_extrusion(k, ext)?;
                return Ok(Step::Done);
            }
            _ => {}
        }
        Ok(Step::Continue)
    }
    fn preview(&self, s: &Session, c: Vec2) -> Vec<EntityKind> {
        let n = self.sides.unwrap_or(4);
        let ucs = s.ucs();
        if self.edge {
            return self.edge_pts.first().map(|a| vec![lwpoly(polygon_from_edge(ucs.to_local(*a).xy(), c, n), true)]).unwrap_or_default();
        }
        match (self.center, self.inscribed) {
            (Some(ctr), Some(ins)) => vec![lwpoly(polygon_vertices(ucs.to_local(ctr).xy(), n, c, ins), true)],
            _ => Vec::new(),
        }
    }
    fn preview_objects(&self, s: &Session, c: Vec2) -> Vec<cadcraft_doc::Entity> {
        let n = self.sides.unwrap_or(4);
        let ucs = s.ucs();
        let (vs, elev) = if self.edge {
            let Some(a) = self.edge_pts.first() else { return Vec::new() };
            let a_ucs = ucs.to_local(*a);
            (polygon_from_edge(a_ucs.xy(), c, n), a_ucs.z)
        } else if let (Some(ctr), Some(ins)) = (self.center, self.inscribed) {
            let c_ucs = ucs.to_local(ctr);
            (polygon_vertices(c_ucs.xy(), n, c, ins), c_ucs.z)
        } else {
            return Vec::new();
        };
        let (kind, ext) = polygon_entity_in_ucs(&ucs, vs, elev);
        let mut common = s.current_common();
        common.extrusion = ext;
        vec![cadcraft_doc::Entity { handle: cadcraft_doc::Handle(0), common, kind }]
    }
}

/// ELLIPSE prompt machine starting in axis-end or center mode, optionally for an elliptical arc.
pub(crate) fn ellipse_machine(center: bool, arc: bool) -> Box<dyn Interactive> {
    Box::new(EllipseM { center_mode: center, arc_mode: arc, ..Default::default() })
}

#[derive(Default)]
struct EllipseM {
    center_mode: bool,
    arc_mode: bool,
    pts: Vec<Vec3>,
    /// The `Rotation` option: the next value is the rotation around the major axis.
    rotation: bool,
    ellipse: Option<(Ellipse, f64)>,
    /// The `Parameter` option: arc start/end values are ellipse parameters, not true angles.
    param: bool,
    start: Option<f64>,
    /// The Isocircle option (isometric snap style) in progress.
    iso: Option<super::settings::iso::IsoCircle>,
}

impl EllipseM {
    fn axis(&self, ucs: &cadcraft_geom::UcsFrame) -> Option<(Vec2, Vec2, f64)> {
        // (center in UCS XY, major vector in UCS XY, z elevation in UCS)
        match (self.center_mode, self.pts.as_slice()) {
            (true, [c_wcs, e_wcs, ..]) => {
                let c = ucs.to_local(*c_wcs);
                let e = ucs.to_local(*e_wcs);
                Some((c.xy(), (e - c).xy(), c.z))
            }
            (false, [a_wcs, b_wcs, ..]) => {
                let a = ucs.to_local(*a_wcs);
                let b = ucs.to_local(*b_wcs);
                let mid = a.xy().mid(b.xy());
                Some((mid, b.xy() - mid, a.z))
            }
            _ => None,
        }
    }
    fn build(&self, ucs: &cadcraft_geom::UcsFrame, other: Vec2) -> Option<(Ellipse, f64)> {
        let (c, m, z) = self.axis(ucs)?;
        let ml = m.len();
        if ml < 1e-12 {
            return None;
        }
        let u = m / ml;
        let minor = ((other - c).dot(u.perp())).abs();
        let (major, ratio) = if minor > ml { (u.perp() * minor, ml / minor) } else { (m, minor / ml) };
        (ratio > 1e-9).then_some((Ellipse::full(c, major, ratio.min(1.0)), z))
    }
    /// The ellipse seen as a circle on the first axis rotated by `a` around it: ratio = cos(a),
    /// for rotations up to 89.4°.
    fn rotated(&self, ucs: &cadcraft_geom::UcsFrame, a: f64) -> Option<(Ellipse, f64)> {
        let (c, m, z) = self.axis(ucs)?;
        let ratio = a.cos().abs();
        (m.len() >= 1e-12 && ratio >= 89.4f64.to_radians().cos()).then_some((Ellipse::full(c, m, ratio.min(1.0)), z))
    }
    fn to_doc(ucs: &cadcraft_geom::UcsFrame, e: Ellipse, z: f64, start: f64, end: f64) -> cadcraft_doc::Ellipse {
        cadcraft_doc::Ellipse {
            center: ucs.to_world(Vec3::new(e.center.x, e.center.y, z)),
            major: ucs.x_axis * e.major.x + ucs.y_axis * e.major.y,
            ratio: e.ratio,
            start,
            end,
        }
    }
    /// The full ellipse is known: draw it, or go on to the arc angles.
    fn place(&mut self, s: &mut Session, e: Ellipse, z: f64) -> Result<Step> {
        if self.arc_mode {
            self.ellipse = Some((e, z));
            return Ok(Step::Continue);
        }
        let ucs = s.ucs();
        s.add_entity_with_extrusion(EntityKind::Ellipse(Self::to_doc(&ucs, e, z, 0.0, cadcraft_geom::TAU)), ucs.z_axis)?;
        Ok(Step::Done)
    }
}

impl Interactive for EllipseM {
    fn name(&self) -> &'static str {
        "ELLIPSE"
    }
    fn prompt(&self, s: &Session) -> Prompt {
        let ucs = s.ucs();
        if let Some((e, z)) = &self.ellipse {
            let msg = match (self.start.is_none(), self.param) {
                (true, false) => "Specify start angle",
                (false, false) => "Specify end angle",
                (true, true) => "Specify start parameter",
                (false, true) => "Specify end parameter",
            };
            let base_wcs = ucs.to_world(Vec3::new(e.center.x, e.center.y, *z));
            return Prompt::new(msg, Accept::POINT_OR_NUMBER).kw(if self.param { &["Angle"] } else { &["Parameter"] }).base3(base_wcs).base(e.center);
        }
        if let Some(iso) = &self.iso {
            return iso.prompt(s);
        }
        let first3 = self.pts.first().copied();
        let first2 = first3.map(|p| ucs.to_local(p).xy());
        let axis_center = self.axis(&ucs).map(|(c, _, z)| (ucs.to_world(Vec3::new(c.x, c.y, z)), c));
        match (self.center_mode, self.pts.len()) {
            (false, 0) if s.settings.isodraft => Prompt::new("Specify axis endpoint of ellipse", Accept::POINT).kw(&["Arc", "Center", "Isocircle"]),
            (false, 0) => Prompt::new("Specify axis endpoint of ellipse", Accept::POINT).kw(&["Arc", "Center"]),
            (false, 1) => Prompt::new("Specify other endpoint of axis", Accept::POINT).base3_opt(first3).base_opt(first2),
            (true, 0) => Prompt::new("Specify center of ellipse", Accept::POINT),
            (true, 1) => Prompt::new("Specify endpoint of axis", Accept::POINT).base3_opt(first3).base_opt(first2),
            _ if self.rotation => Prompt::new("Specify rotation around major axis", Accept::POINT_OR_NUMBER)
                .base3_opt(axis_center.map(|x| x.0))
                .base_opt(axis_center.map(|x| x.1)),
            _ => Prompt::new("Specify distance to other axis", Accept::POINT_OR_NUMBER)
                .kw(&["Rotation"])
                .base3_opt(axis_center.map(|x| x.0))
                .base_opt(axis_center.map(|x| x.1)),
        }
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        let ucs = s.ucs();
        // Typed coordinates without a Z lie at the elevation of the ellipse, not at zero.
        let i = match i {
            Input::Point3(p3) if s.input_is_explicit && !s.input_has_explicit_z && ucs.to_local(p3).z.abs() < 1e-9 => {
                Input::Point(ucs.to_local(p3).xy())
            }
            other => other,
        };
        if let Some((e, z)) = self.ellipse {
            let ge = Ellipse { start: 0.0, end: cadcraft_geom::TAU, ..e };
            let ang = match i {
                Input::Keyword(k) => {
                    match k.as_str() {
                        "Parameter" => self.param = true,
                        "Angle" => self.param = false,
                        _ => {}
                    }
                    return Ok(Step::Continue);
                }
                // A parameter is the angle from the major axis taken as the parameter itself.
                Input::Point3(p3) => {
                    let p = ucs.to_local(p3).xy();
                    if self.param { cadcraft_geom::norm_angle((p - e.center).angle() - e.major.angle()) } else { ge.param_of(p) }
                }
                Input::Point(p) if self.param => cadcraft_geom::norm_angle((p - e.center).angle() - e.major.angle()),
                Input::Point(p) => ge.param_of(p),
                Input::Text(t) => {
                    let a = s.angle_settings().amount(&t).ok_or_else(|| crate::EngineError::Other("Requires an angle.".into()))?;
                    if self.param {
                        cadcraft_geom::norm_angle(a)
                    } else {
                        // A typed angle is a true angle from the major axis; convert it to an ellipse parameter like a picked point.
                        ge.param_of(e.center + Vec2::from_angle(a + e.major.angle()))
                    }
                }
                _ => return Ok(Step::Continue),
            };
            match self.start {
                None => {
                    self.start = Some(ang);
                    return Ok(Step::Continue);
                }
                Some(st) => {
                    s.add_entity_with_extrusion(EntityKind::Ellipse(Self::to_doc(&ucs, e, z, st, ang)), ucs.z_axis)?;
                    return Ok(Step::Done);
                }
            }
        }
        if let Some(iso) = &mut self.iso {
            return match iso.input(s, i)? {
                Some((e, z)) => self.place(s, e, z),
                None => Ok(Step::Continue),
            };
        }
        match i {
            Input::Keyword(k) if k == "Isocircle" && self.pts.is_empty() => self.iso = Some(Default::default()),
            Input::Keyword(k) if k == "Center" => self.center_mode = true,
            Input::Keyword(k) if k == "Arc" => self.arc_mode = true,
            Input::Keyword(k) if k == "Rotation" && self.pts.len() == 2 => self.rotation = true,
            Input::Point3(p3) if self.pts.len() < 2 => {
                if let Some(&first) = self.pts.first()
                    && (ucs.to_local(p3).z - ucs.to_local(first).z).abs() > 1e-6
                {
                    return Err(crate::EngineError::Other("Axis endpoints must be coplanar in the active UCS.".into()));
                }
                self.pts.push(p3);
            }
            Input::Point(p) if self.pts.len() < 2 => {
                // A free first point takes the manual elevation, which only the XY plane measures along Z.
                let elevation = if s.drawing_plane() == cadcraft_geom::DrawingPlane::XY { s.effective_drawing_plane_offset() } else { 0.0 };
                let z = self.pts.first().map_or(elevation, |&first| ucs.to_local(first).z);
                self.pts.push(ucs.to_world(Vec3::new(p.x, p.y, z)));
            }
            Input::Point3(p3) if self.rotation => {
                let p = ucs.to_local(p3).xy();
                if let Some((e, z)) = self.axis(&ucs).and_then(|(c, _, _)| self.rotated(&ucs, (p - c).angle())) {
                    return self.place(s, e, z);
                }
            }
            Input::Point(p) if self.rotation => {
                if let Some((e, z)) = self.axis(&ucs).and_then(|(c, _, _)| self.rotated(&ucs, (p - c).angle())) {
                    return self.place(s, e, z);
                }
            }
            Input::Point3(p3) => {
                let p_local = ucs.to_local(p3);
                if let Some((_, _, z)) = self.axis(&ucs)
                    && (p_local.z - z).abs() > 1e-6
                {
                    return Err(crate::EngineError::Other("Third point must be coplanar with the axis in the active UCS.".into()));
                }
                if let Some((e, z)) = self.build(&ucs, p_local.xy()) {
                    return self.place(s, e, z);
                }
            }
            Input::Point(p) => {
                if let Some((e, z)) = self.build(&ucs, p) {
                    return self.place(s, e, z);
                }
            }
            Input::Text(t) if self.pts.len() == 2 && self.rotation => {
                let (e, z) = s
                    .angle_settings()
                    .amount(&t)
                    .and_then(|a| self.rotated(&ucs, a))
                    .ok_or_else(|| crate::EngineError::Other("Requires an angle between 0 and 89.4 degrees.".into()))?;
                return self.place(s, e, z);
            }
            Input::Text(t) if self.pts.len() == 2 => {
                let d = number(&t).ok_or_else(|| crate::EngineError::Other("Requires a distance.".into()))?;
                if let Some((c, m, _)) = self.axis(&ucs)
                    && let Some((e, z)) = self.build(&ucs, c + m.normalized().perp() * d)
                {
                    return self.place(s, e, z);
                }
            }
            Input::Enter => return Ok(Step::Cancel),
            _ => {}
        }
        Ok(Step::Continue)
    }
    fn preview(&self, s: &Session, c: Vec2) -> Vec<EntityKind> {
        let ucs = s.ucs();
        if let Some(iso) = &self.iso {
            return iso.preview(s, c).map(|(e, z)| super::settings::iso::ellipse_entity_ucs(&ucs, &e, z)).into_iter().collect();
        }
        if self.pts.len() < 2 {
            return self.pts.first().map(|a| vec![line3(*a, ucs.to_world(Vec3::new(c.x, c.y, ucs.to_local(*a).z)))]).unwrap_or_default();
        }
        let e = if self.rotation { self.axis(&ucs).and_then(|(ctr, _, _)| self.rotated(&ucs, (c - ctr).angle())) } else { self.build(&ucs, c) };
        e.map(|(e, z)| vec![EntityKind::Ellipse(Self::to_doc(&ucs, e, z, 0.0, cadcraft_geom::TAU))]).unwrap_or_default()
    }
}

struct PointM {
    multiple: bool,
}

impl Interactive for PointM {
    fn name(&self) -> &'static str {
        "POINT"
    }
    fn prompt(&self, s: &Session) -> Prompt {
        let d = s.doc().ok();
        let _ = d;
        Prompt::new("Specify a point", Accept::POINT).spatial_point()
    }
    fn begin(&mut self, s: &mut Session) -> Result<Step> {
        let (m, sz) = s.doc().map(|d| (d.header.i64("PDMODE", 0), d.header.f64("PDSIZE", 0.0))).unwrap_or((0, 0.0));
        s.echo(format!("Current point modes:  PDMODE={m}  PDSIZE={sz:.4}"));
        Ok(Step::Continue)
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        match i {
            Input::Point3(p3) => {
                s.add_entity(EntityKind::Point(Point { p: p3, angle: 0.0 }))?;
                Ok(if self.multiple { Step::Continue } else { Step::Done })
            }
            Input::Point(p) => {
                s.add_entity(EntityKind::Point(Point { p: s.ucs().to_world2(p), angle: 0.0 }))?;
                Ok(if self.multiple { Step::Continue } else { Step::Done })
            }
            Input::Enter => Ok(Step::Done),
            _ => Ok(Step::Continue),
        }
    }
}

/// RAY: a start point, then through points until Enter (XLINE is `draw2::XlineM2`).
#[derive(Default)]
struct RayM {
    base: Option<Vec3>,
}

impl Interactive for RayM {
    fn name(&self) -> &'static str {
        "RAY"
    }
    fn prompt(&self, _s: &Session) -> Prompt {
        match self.base {
            None => Prompt::new("Specify start point", Accept::POINT).spatial_point(),
            Some(b) => Prompt::new("Specify through point", Accept::POINT).spatial_point().base3(b),
        }
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        let p3 = match i {
            Input::Point3(p3) => p3,
            Input::Point(p) => s.ucs().to_world2(p),
            Input::Enter => return Ok(Step::Done),
            _ => return Ok(Step::Continue),
        };
        match self.base {
            None => self.base = Some(p3),
            Some(b) => {
                let d = (p3 - b).normalized();
                if d != Vec3::ZERO {
                    s.add_entity(EntityKind::Ray(RayLine { base: b, dir: d }))?;
                }
            }
        }
        Ok(Step::Continue)
    }
    fn preview(&self, s: &Session, c: Vec2) -> Vec<EntityKind> {
        let c3 = s.ucs().to_world2(c);
        match self.base {
            Some(b) => {
                let d = (c3 - b).normalized();
                if d != Vec3::ZERO { vec![EntityKind::Ray(RayLine { base: b, dir: d })] } else { Vec::new() }
            }
            _ => Vec::new(),
        }
    }
}

#[derive(Default)]
struct SplineM {
    pts: Vec<Vec2>,
    asking_method: bool,
    /// `Method` > `CV` hands over to the control-vertex machine (`spline.cv`).
    delegate: Option<Box<dyn Interactive>>,
    /// Knots, end tangents and fit tolerance chosen so far.
    opts: cadcraft_geom::FitOptions,
    /// An option asking a further question (Knots, Tangency, toLerance, Object).
    ask: Option<super::spline_opts::SplineAsk>,
}

impl SplineM {
    fn make(&self, closed: bool) -> Spline {
        Spline::fit_with(&self.pts, closed, self.opts)
    }
}

impl Interactive for SplineM {
    fn name(&self) -> &'static str {
        "SPLINE"
    }
    fn begin(&mut self, s: &mut Session) -> Result<Step> {
        self.opts.knots = super::spline_opts::current_knots(s);
        s.echo(format!("Current settings: Method=Fit   Knots={}", self.opts.knots.name()));
        Ok(Step::Continue)
    }
    fn prompt(&self, s: &Session) -> Prompt {
        if let Some(d) = &self.delegate {
            return d.prompt(s);
        }
        if let Some(a) = &self.ask {
            return a.prompt(&self.opts, &self.pts);
        }
        if self.asking_method {
            return Prompt::new("Enter spline creation method", super::curves::KW).kw(&["Fit", "CV"]).default("Fit");
        }
        match self.pts.len() {
            0 => Prompt::new("Specify first point", Accept::POINT).kw(&["Method", "Knots", "Object"]),
            1 => Prompt::new("Enter next point", Accept::POINT).kw(&["start Tangency", "toLerance"]).base_opt(self.pts.last().copied()),
            2 => Prompt::new("Enter next point", Accept::POINT).kw(&["end Tangency", "toLerance", "Undo"]).base_opt(self.pts.last().copied()),
            _ => {
                Prompt::new("Enter next point", Accept::POINT).kw(&["end Tangency", "toLerance", "Undo", "Close"]).base_opt(self.pts.last().copied())
            }
        }
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        if let Some(d) = &mut self.delegate {
            return d.input(s, i);
        }
        if let Some(a) = &mut self.ask {
            use super::spline_opts::Outcome;
            return match a.input(s, i, &mut self.opts, &self.pts)? {
                Outcome::Stay => Ok(Step::Continue),
                Outcome::Back => {
                    self.ask = None;
                    Ok(Step::Continue)
                }
                Outcome::Finish => {
                    self.ask = None;
                    if self.pts.len() >= 2 {
                        s.add_entity(EntityKind::Spline(self.make(false)))?;
                    }
                    Ok(Step::Done)
                }
                Outcome::Done => Ok(Step::Done),
            };
        }
        if self.asking_method {
            match i {
                Input::Keyword(k) if k == "CV" => {
                    let Some(factory) = find_command("spline.cv").and_then(|c| c.interactive) else {
                        return Err(crate::EngineError::Other("CV: not available yet".into()));
                    };
                    let mut m = factory(s)?;
                    self.asking_method = false;
                    let step = m.begin(s)?;
                    self.delegate = Some(m);
                    return Ok(step);
                }
                Input::Keyword(_) | Input::Enter => self.asking_method = false,
                Input::Text(_) => return Err(crate::EngineError::Other("Invalid option keyword.".into())),
                _ => {}
            }
            return Ok(Step::Continue);
        }
        match i {
            Input::Point3(p3) => {
                let p = s.ucs().to_local(p3).xy();
                self.pts.push(p);
                Ok(Step::Continue)
            }
            Input::Point(p) => {
                self.pts.push(p);
                Ok(Step::Continue)
            }
            Input::Keyword(k) if k == "Undo" => {
                self.pts.pop();
                Ok(Step::Continue)
            }
            Input::Keyword(k) if k == "Close" => {
                // A smooth closed (periodic) curve, not a repeat of the first point.
                s.add_entity(EntityKind::Spline(self.make(true)))?;
                Ok(Step::Done)
            }
            Input::Keyword(k) if k == "Method" => {
                self.asking_method = true;
                Ok(Step::Continue)
            }
            Input::Keyword(k) => {
                // Knots, Object, start/end Tangency, toLerance ask their own question.
                self.ask =
                    Some(super::spline_opts::SplineAsk::from_keyword(&k).ok_or_else(|| crate::EngineError::Other("Invalid option keyword.".into()))?);
                Ok(Step::Continue)
            }
            Input::Enter => {
                if self.pts.len() >= 2 {
                    s.add_entity(EntityKind::Spline(self.make(false)))?;
                }
                Ok(Step::Done)
            }
            Input::Text(_) => Err(crate::EngineError::Other("Point or option keyword required.".into())),
            _ => Ok(Step::Continue),
        }
    }
    fn preview(&self, s: &Session, c: Vec2) -> Vec<EntityKind> {
        if let Some(d) = &self.delegate {
            return d.preview(s, c);
        }
        if self.pts.is_empty() {
            return Vec::new();
        }
        let mut opts = self.opts;
        let mut pts = self.pts.clone();
        match self.ask {
            // Rubber-band the tangent being picked.
            Some(super::spline_opts::SplineAsk::StartTangent) => {
                opts.start_tangent = self.pts.first().map(|f| (c - *f).to3(0.0)).filter(|d| d.len() > 1e-12)
            }
            Some(super::spline_opts::SplineAsk::EndTangent) => {
                opts.end_tangent = self.pts.last().map(|l| (c - *l).to3(0.0)).filter(|d| d.len() > 1e-12)
            }
            Some(_) => {}
            None => pts.push(c),
        }
        if pts.len() < 2 {
            return Vec::new();
        }
        vec![EntityKind::Spline(Spline::fit_with(&pts, false, opts))]
    }
}

#[derive(Default)]
struct DonutM {
    inside: Option<f64>,
    outside: Option<f64>,
}

impl Interactive for DonutM {
    fn name(&self) -> &'static str {
        "DONUT"
    }
    fn prompt(&self, s: &Session) -> Prompt {
        let d = s.doc().ok();
        let di = d.map(|d| d.header.f64("DONUTID", 0.5)).unwrap_or(0.5);
        let dout = d.map(|d| d.header.f64("DONUTOD", 1.0)).unwrap_or(1.0);
        match (self.inside, self.outside) {
            (None, _) => Prompt::new("Specify inside diameter of donut", Accept::NUMBER).default(format!("{di:.4}")),
            (Some(_), None) => Prompt::new("Specify outside diameter of donut", Accept::NUMBER).default(format!("{dout:.4}")),
            _ => Prompt::new("Specify center of donut", Accept::POINT).kw(&[]),
        }
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        let hdr = |s: &Session, k: &str, d: f64| s.doc().map(|x| x.header.f64(k, d)).unwrap_or(d);
        match (self.inside, self.outside, i) {
            (None, _, Input::Text(t)) => {
                self.inside = Some(number(&t).ok_or_else(|| crate::EngineError::Other("Requires a distance.".into()))?.abs())
            }
            (None, _, Input::Enter) => self.inside = Some(hdr(s, "DONUTID", 0.5)),
            (Some(_), None, Input::Text(t)) => {
                self.outside = Some(number(&t).ok_or_else(|| crate::EngineError::Other("Requires a distance.".into()))?.abs())
            }
            (Some(_), None, Input::Enter) => self.outside = Some(hdr(s, "DONUTOD", 1.0)),
            (Some(a), Some(b), Input::Point(p)) => {
                s.add_entity(donut(p, a, b))?;
                let d = s.doc_mut()?;
                d.header.set_f64("DONUTID", a);
                d.header.set_f64("DONUTOD", b);
            }
            (Some(_), Some(_), Input::Enter) => return Ok(Step::Done),
            _ => {}
        }
        Ok(Step::Continue)
    }
    fn preview(&self, _s: &Session, c: Vec2) -> Vec<EntityKind> {
        match (self.inside, self.outside) {
            (Some(a), Some(b)) => vec![donut(c, a, b)],
            _ => Vec::new(),
        }
    }
}

struct TextM {
    at: Option<Vec2>,
    at_z: f64,
    height: Option<f64>,
    rotation: Option<f64>,
    justify: (HAlign, VAlign),
    asking_justify: bool,
    line: usize,
    /// Run by a LISP routine (`command`): one line of text ends the command, as AutoLISP's
    /// `command` runs TEXT; typed and in scripts each line asks for the next.
    single_line: bool,
}

impl TextM {
    fn new(s: &Session) -> Self {
        let single_line = s.lisp_running() || s.script_runner.as_ref().is_some_and(|r| r.check_eof_pending);
        TextM {
            at: None,
            at_z: 0.0,
            height: None,
            rotation: None,
            justify: (HAlign::Left, VAlign::Baseline),
            asking_justify: false,
            line: 0,
            single_line,
        }
    }
}

impl Interactive for TextM {
    fn name(&self) -> &'static str {
        "TEXT"
    }
    fn prompt(&self, s: &Session) -> Prompt {
        let th = s.doc().map(|d| d.header.f64("TEXTSIZE", 0.2)).unwrap_or(0.2);
        if self.asking_justify {
            return Prompt::new("Enter an option", Accept::TEXT)
                .kw(&["Left", "Center", "Right", "Align", "Middle", "Fit", "TL", "TC", "TR", "ML", "MC", "MR", "BL", "BC", "BR"]);
        }
        match (self.at, self.height, self.rotation) {
            (None, _, _) => Prompt::new("Specify start point of text", Accept::POINT).kw(&["Justify", "Style"]),
            (Some(a), None, _) => Prompt::new("Specify height", Accept::POINT_OR_NUMBER).default(format!("{th:.4}")).base(a),
            (Some(a), Some(_), None) => Prompt::new("Specify rotation angle of text", Accept::POINT_OR_NUMBER).default("0").base(a),
            _ => Prompt::new("Enter text", Accept::TEXT),
        }
    }
    fn begin(&mut self, s: &mut Session) -> Result<Step> {
        let d = s.doc()?;
        let style = d.header.str("TEXTSTYLE", "Standard");
        if let Some(st) = d.text_style(&style)
            && st.height > 0.0
        {
            self.height = Some(st.height);
        }
        let anno = if d.text_style(&style).is_some_and(|st| st.annotative) { "Yes" } else { "No" };
        let msg = format!(
            "Current text style:  \"{style}\"  Text height:  {:.4}  Annotative:  {anno}  Justify:  Left",
            self.height.unwrap_or_else(|| d.header.f64("TEXTSIZE", 0.2))
        );
        s.echo(msg);
        Ok(Step::Continue)
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        if self.asking_justify {
            let code = match &i {
                Input::Keyword(k) | Input::Text(k) => k.clone(),
                _ => return Ok(Step::Continue),
            };
            self.justify = justify(&code).unwrap_or(self.justify);
            self.asking_justify = false;
            return Ok(Step::Continue);
        }
        let th = s.doc()?.header.f64("TEXTSIZE", 0.2);
        match (self.at, self.height, self.rotation, i) {
            (None, _, _, Input::Keyword(k)) if k == "Justify" => self.asking_justify = true,
            (None, _, _, Input::Point(p)) => {
                self.at = Some(p);
                self.at_z = 0.0;
            }
            (None, _, _, Input::Point3(p3)) => {
                let loc = s.ucs().to_local(p3);
                self.at = Some(loc.xy());
                self.at_z = loc.z;
            }
            (Some(_), None, _, Input::Enter) => self.height = Some(th),
            (Some(a), None, _, Input::Point(p)) => self.height = Some(a.dist(p).max(1e-9)),
            (Some(a), None, _, Input::Point3(p3)) => self.height = Some(a.dist(s.ucs().to_local(p3).xy()).max(1e-9)),
            (Some(_), None, _, Input::Text(t)) => {
                let h = number(&t).filter(|h| *h > 0.0).ok_or_else(|| crate::EngineError::Other("Requires a positive height.".into()))?;
                self.height = Some(h);
                s.doc_mut()?.header.set_f64("TEXTSIZE", h);
            }
            (Some(_), Some(_), None, Input::Enter) => self.rotation = Some(0.0),
            (Some(a), Some(_), None, Input::Point(p)) => self.rotation = Some(a.angle_to(p)),
            (Some(a), Some(_), None, Input::Point3(p3)) => self.rotation = Some(a.angle_to(s.ucs().to_local(p3).xy())),
            (Some(_), Some(_), None, Input::Text(t)) => {
                self.rotation = Some(s.angle_settings().direction(&t).ok_or_else(|| crate::EngineError::Other("Requires an angle.".into()))?)
            }
            (Some(a), Some(h), Some(r), Input::Text(t)) => {
                let at_ucs = a + Vec2::from_angle(r - std::f64::consts::FRAC_PI_2) * (h * 5.0 / 3.0 * self.line as f64);
                let ucs = s.ucs();
                let at_wcs = ucs.to_world(Vec3::new(at_ucs.x, at_ucs.y, self.at_z));
                let n = ucs.z_axis;
                let (ax, ay, _) = cadcraft_geom::Mat4::ocs_basis(n);
                let d = ucs.x_axis * r.cos() + ucs.y_axis * r.sin();
                let rot_ocs = d.dot(ay).atan2(d.dot(ax));
                let k = make_text_entity(s, at_wcs, &t, h, rot_ocs, self.justify);
                s.add_entity_with_extrusion(k, n)?;
                self.line += 1;
                if self.single_line {
                    return Ok(Step::Done);
                }
            }
            (Some(_), Some(_), Some(_), Input::Enter) => return Ok(Step::Done),
            _ => {}
        }
        Ok(Step::Continue)
    }
}

#[derive(Default)]
struct MTextM {
    first: Option<Vec2>,
    first_z: f64,
    second: Option<Vec2>,
    /// Paragraphs typed so far: one per input line, an empty line ends the text (as on
    /// AutoCAD's command line and in scripts).
    lines: Vec<String>,
    /// Height, justification, line spacing, rotation, style and width set by the options.
    opts: super::mtext_opts::MTextOpts,
    /// An option asking a further question.
    ask: Option<super::mtext_opts::MTextAsk>,
}

impl MTextM {
    /// The box is known: the opposite corner was picked or the Width option answered.
    fn boxed(&self) -> bool {
        self.second.is_some() || self.opts.width.is_some()
    }
}

impl Interactive for MTextM {
    fn name(&self) -> &'static str {
        "MTEXT"
    }
    fn begin(&mut self, s: &mut Session) -> Result<Step> {
        self.opts = super::mtext_opts::MTextOpts::new(s);
        let anno = s.doc()?.text_style(&self.opts.style).is_some_and(|st| st.annotative);
        s.echo(format!(
            "Current text style:  \"{}\"  Text height:  {:.4}  Annotative:  {}",
            self.opts.style,
            self.opts.height,
            if anno { "Yes" } else { "No" }
        ));
        Ok(Step::Continue)
    }
    fn prompt(&self, _s: &Session) -> Prompt {
        if let (Some(a), Some(q)) = (self.first, self.ask) {
            return q.prompt(&self.opts, a);
        }
        match self.first {
            None => Prompt::new("Specify first corner", Accept::POINT),
            Some(a) if !self.boxed() => Prompt::new("Specify opposite corner", Accept::POINT)
                .kw(&["Height", "Justify", "Line spacing", "Rotation", "Style", "Width", "Columns"])
                .base(a),
            _ if self.lines.is_empty() => Prompt::new("Enter text (use \\P for new paragraphs)", Accept::TEXT),
            _ => Prompt::new("Enter next line of text (empty line to finish)", Accept::TEXT),
        }
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        if let (Some(a), Some(q)) = (self.first, self.ask) {
            use super::mtext_opts::Outcome;
            self.ask = match q.input(s, i, &mut self.opts, a)? {
                Outcome::Ask(next) => Some(next),
                Outcome::Back | Outcome::Text => None,
            };
            return Ok(Step::Continue);
        }
        match (self.first, self.boxed(), i) {
            (None, _, Input::Point3(p3)) => {
                self.first = Some(p3.xy());
                self.first_z = p3.z;
            }
            (None, _, Input::Point(p)) => {
                self.first = Some(p);
                self.first_z = s.effective_drawing_plane_offset();
            }
            (Some(_), false, Input::Point3(p3)) => self.second = Some(p3.xy()),
            (Some(_), false, Input::Point(p)) => self.second = Some(p),
            (Some(_), false, Input::Keyword(k)) => {
                self.ask =
                    Some(super::mtext_opts::MTextAsk::from_keyword(&k).ok_or_else(|| crate::EngineError::Other("Invalid option keyword.".into()))?);
            }
            (Some(_), true, Input::Text(t)) if !t.is_empty() => self.lines.push(t),
            (Some(a), true, Input::Text(_) | Input::Enter) => {
                if self.lines.is_empty() {
                    return Ok(Step::Done);
                }
                let first3 = Vec3::new(a.x, a.y, self.first_z);
                let second3 = self.second.map(|s| Vec3::new(s.x, s.y, self.first_z));
                s.add_entity(EntityKind::MText(self.opts.mtext3(first3, second3, self.lines.join("\\P"))))?;
                return Ok(Step::Done);
            }
            (_, _, Input::Enter) => return Ok(Step::Done),
            _ => {}
        }
        Ok(Step::Continue)
    }
    fn editing_mtext(&self) -> Option<MText> {
        let a = self.first?;
        (self.boxed() && self.ask.is_none()).then(|| self.opts.mtext(a, self.second, String::new()))
    }
    fn preview(&self, _s: &Session, c: Vec2) -> Vec<EntityKind> {
        match (self.first, self.boxed(), self.ask) {
            (Some(a), false, None) => {
                // The box, turned by the rotation about the first corner.
                let r = self.opts.rotation;
                let l = (c - a).rotate(-r);
                let corners = [Vec2::ZERO, Vec2::new(l.x, 0.0), l, Vec2::new(0.0, l.y)];
                vec![lwpoly(corners.iter().map(|q| PolyVertex::new(a + q.rotate(r))).collect(), true)]
            }
            _ => Vec::new(),
        }
    }
}

#[derive(Default)]
struct Face3dM {
    pts: Vec<Vec3>,
    prev_c: Option<Vec3>,
    prev_d: Option<Vec3>,
    hidden_edges: u8,
}

impl Interactive for Face3dM {
    fn name(&self) -> &'static str {
        "3DFACE"
    }

    fn prompt(&self, _s: &Session) -> Prompt {
        if self.pts.is_empty() && self.prev_c.is_some() {
            return Prompt::new("Specify third point or [Invisible] <exit>:", Accept::POINT).kw(&["Invisible"]);
        }
        match self.pts.len() {
            0 => Prompt::new("Specify first point or [Invisible]:", Accept::POINT).kw(&["Invisible"]),
            1 => Prompt::new("Specify second point or [Invisible]:", Accept::POINT).kw(&["Invisible"]),
            2 => Prompt::new("Specify third point or [Invisible] <exit>:", Accept::POINT).kw(&["Invisible"]),
            _ => Prompt::new("Specify fourth point or [Invisible] <Create three-sided face>:", Accept::POINT).kw(&["Invisible"]),
        }
    }

    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        let pt_opt = match &i {
            Input::Point3(p3) => Some(*p3),
            Input::Point(p) => Some(s.drawing_plane().embed(*p, s.effective_drawing_plane_offset())),
            _ => None,
        };

        if self.pts.is_empty() && self.prev_c.is_some() {
            match &i {
                Input::Enter | Input::Cancel => return Ok(Step::Done),
                Input::Text(t) if t.trim().is_empty() => return Ok(Step::Done),
                _ => {}
            }
            if let Some(p3) = pt_opt {
                let p1 = self.prev_d.unwrap_or(Vec3::ZERO);
                let p2 = self.prev_c.unwrap_or(Vec3::ZERO);
                self.pts = vec![p1, p2, p3];
                return Ok(Step::Continue);
            }
        }

        match &i {
            Input::Enter => {
                if self.pts.len() == 3 {
                    let p0 = self.pts.first().copied().unwrap_or(Vec3::ZERO);
                    let p1 = self.pts.get(1).copied().unwrap_or(Vec3::ZERO);
                    let p2 = self.pts.get(2).copied().unwrap_or(Vec3::ZERO);
                    s.add_entity(EntityKind::Face3d(cadcraft_doc::Face3d { corners: [p0, p1, p2, p2], hidden_edges: self.hidden_edges }))?;
                    self.prev_c = Some(p2);
                    self.prev_d = Some(p2);
                    self.pts.clear();
                    self.hidden_edges = 0;
                    return Ok(Step::Continue);
                }
                return Ok(Step::Done);
            }
            Input::Text(t) if t.trim().is_empty() => {
                if self.pts.len() == 3 {
                    let p0 = self.pts.first().copied().unwrap_or(Vec3::ZERO);
                    let p1 = self.pts.get(1).copied().unwrap_or(Vec3::ZERO);
                    let p2 = self.pts.get(2).copied().unwrap_or(Vec3::ZERO);
                    s.add_entity(EntityKind::Face3d(cadcraft_doc::Face3d { corners: [p0, p1, p2, p2], hidden_edges: self.hidden_edges }))?;
                    self.prev_c = Some(p2);
                    self.prev_d = Some(p2);
                    self.pts.clear();
                    self.hidden_edges = 0;
                    return Ok(Step::Continue);
                }
                return Ok(Step::Done);
            }
            Input::Cancel => return Ok(Step::Done),
            _ => {}
        }

        if let Some(p3) = pt_opt {
            self.pts.push(p3);
            if self.pts.len() == 4 {
                let p0 = self.pts.first().copied().unwrap_or(Vec3::ZERO);
                let p1 = self.pts.get(1).copied().unwrap_or(Vec3::ZERO);
                let p2 = self.pts.get(2).copied().unwrap_or(Vec3::ZERO);
                let p3 = self.pts.get(3).copied().unwrap_or(Vec3::ZERO);
                s.add_entity(EntityKind::Face3d(cadcraft_doc::Face3d { corners: [p0, p1, p2, p3], hidden_edges: self.hidden_edges }))?;
                self.prev_c = Some(p2);
                self.prev_d = Some(p3);
                self.pts.clear();
                self.hidden_edges = 0;
            }
            return Ok(Step::Continue);
        }

        Ok(Step::Continue)
    }

    fn preview(&self, _s: &Session, _c: Vec2) -> Vec<EntityKind> {
        Vec::new()
    }
}

/// Re-export for tests.
pub(crate) fn _unused(_: Polyline) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;

    fn last_entity(s: &Session) -> EntityKind {
        let d = s.doc().unwrap();
        d.model.last().unwrap().kind.clone()
    }

    #[test]
    fn point_json_preserves_z() {
        let mut s = Session::new();
        s.execute("point", &json!({ "at": [1.0, 2.0, 3.5] })).unwrap();
        match last_entity(&s) {
            EntityKind::Point(p) => assert!(p.p.near(Vec3::new(1.0, 2.0, 3.5), 1e-9)),
            other => panic!("expected Point, got {other:?}"),
        }

        s.execute("point", &json!({ "points": [[4.0, 5.0, -6.25]] })).unwrap();
        match last_entity(&s) {
            EntityKind::Point(p) => assert!(p.p.near(Vec3::new(4.0, 5.0, -6.25), 1e-9)),
            other => panic!("expected Point, got {other:?}"),
        }
    }

    #[test]
    fn point_interactive_3d_and_custom_ucs() {
        let mut s = Session::new();
        s.cmdline("point 1,2,3").unwrap();
        match last_entity(&s) {
            EntityKind::Point(p) => assert!(p.p.near(Vec3::new(1.0, 2.0, 3.0), 1e-9)),
            other => panic!("expected Point, got {other:?}"),
        }

        let mut s = Session::new();
        s.set_ucs(cadcraft_geom::UcsFrame::new(Vec3::new(0.0, 0.0, 10.0), Vec3::X, Vec3::Y, Vec3::Z)).unwrap();
        s.start("point").unwrap();
        s.input(Input::Point(Vec2::new(1.0, 2.0))).unwrap();
        match last_entity(&s) {
            EntityKind::Point(p) => assert!(p.p.near(Vec3::new(1.0, 2.0, 10.0), 1e-9)),
            other => panic!("expected Point, got {other:?}"),
        }
    }

    #[test]
    fn ray_json_and_interactive_3d_and_custom_ucs() {
        let mut s = Session::new();
        s.execute("ray", &json!({ "base": [0.0, 0.0, 5.0], "through": [0.0, 0.0, 10.0] })).unwrap();
        match last_entity(&s) {
            EntityKind::Ray(r) => {
                assert!(r.base.near(Vec3::new(0.0, 0.0, 5.0), 1e-9));
                assert!(r.dir.near(Vec3::Z, 1e-9));
            }
            other => panic!("expected Ray, got {other:?}"),
        }
        assert!(s.execute("ray", &json!({ "base": [1.0, 2.0, 3.0], "through": [1.0, 2.0, 3.0] })).is_err());

        let mut s = Session::new();
        s.cmdline("ray 0,0,2 0,3,6").unwrap();
        s.cmdline("").unwrap();
        match last_entity(&s) {
            EntityKind::Ray(r) => {
                assert!(r.base.near(Vec3::new(0.0, 0.0, 2.0), 1e-9));
                assert!(r.dir.near(Vec3::new(0.0, 0.6, 0.8), 1e-9));
            }
            other => panic!("expected Ray, got {other:?}"),
        }

        let mut s = Session::new();
        s.set_ucs(cadcraft_geom::UcsFrame::new(Vec3::new(0.0, 0.0, 7.0), Vec3::X, Vec3::Y, Vec3::Z)).unwrap();
        s.start("ray").unwrap();
        s.input(Input::Point(Vec2::new(0.0, 0.0))).unwrap();
        s.input(Input::Point(Vec2::new(3.0, 4.0))).unwrap();
        s.input(Input::Enter).unwrap();
        match last_entity(&s) {
            EntityKind::Ray(r) => {
                assert!(r.base.near(Vec3::new(0.0, 0.0, 7.0), 1e-9));
                assert!(r.dir.near(Vec3::new(0.6, 0.8, 0.0), 1e-9));
            }
            other => panic!("expected Ray, got {other:?}"),
        }
    }
}
