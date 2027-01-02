//! 3D solid modeling and inquiry commands (Milestone 2B).
//!
//! Exposes structured non-interactive JSON commands and interactive modeling / STL workflows:
//! - `solid.box`, `cylinder` / `solid.cylinder`, `sphere` / `solid.sphere`
//! - `extrude`, `dmextrude` (planar closed profiles + exact height), `solid.extrude`
//! - `solid.translate`, `solid.union`, `solid.subtract`, `solid.intersect`
//! - `query.solid`, `query.metrics`
//! - `stlout`, `export.stl` (validated binary STL in millimeters)

use std::sync::atomic::AtomicBool;

use cadcraft_brep::{TriangleMesh, kernel};
use cadcraft_doc::{BooleanKind, Bounds3, Drawing, EntityKind, FeatureOp, Handle, Recipe, Solid3d, Solid3dStatus};
use cadcraft_geom::{Mat4, Polyline, Vec2, Vec3};
use serde_json::{Value, json};

use super::machines::{SelOutcome, SelectPhase};
use super::solid_metrics::{Primitive, Transform, analytical_metrics};
use super::{CommandSpec, Result, Session};
use super::{bad, print3d};
use crate::units::{InsUnitInfo, insunits_info, insunits_name, parse_insunits_choice};
use crate::{Accept, Input, Interactive, Prompt, Step};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("box", "Box", run_box)
            .menu(&["Draw", "Modeling", "Solids", "Box"])
            .params("{origin?: [x,y,z], size: [dx,dy,dz]}")
            .interactive(|_| Ok(Box::new(BoxM::default()))),
        CommandSpec::new("solid.box", "Box", run_box).params("{origin?: [x,y,z], size: [dx,dy,dz]}"),
        CommandSpec::new("cylinder", "Cylinder", run_cylinder)
            .menu(&["Draw", "Modeling", "Solids", "Cylinder"])
            .alias(&["cyl"])
            .params("{center?: [x,y,z], radius: f64, height?: f64, axis?: [x,y,z], axis_endpoint?: [x,y,z]}")
            .interactive(|_| Ok(Box::new(CylinderM::default()))),
        CommandSpec::new("solid.cylinder", "Cylinder", run_cylinder)
            .params("{center?: [x,y,z], radius: f64, height?: f64, axis?: [x,y,z], axis_endpoint?: [x,y,z]}"),
        CommandSpec::new("sphere", "Sphere", run_sphere)
            .menu(&["Draw", "Modeling", "Solids", "Sphere"])
            .alias(&["sph"])
            .params("{center?: [x,y,z], radius: f64}")
            .interactive(|_| Ok(Box::new(SphereM::default()))),
        CommandSpec::new("solid.sphere", "Sphere", run_solid_sphere).params("{center?: [x,y,z], radius: f64}"),
        CommandSpec::new("extrude", "Extrude", run_extrude_multi)
            .menu(&["Draw", "Modeling", "Solids", "Extrude"])
            .alias(&["ext"])
            .params("{profile?: string|u64, handles?: [string|u64], height?: f64, direction?: [dx,dy,dz], delete_profile?: bool}")
            .interactive(|_| Ok(Box::new(ExtrudeM::new("EXTRUDE")))),
        CommandSpec::new("dmextrude", "Extrude (Planar)", run_dmextrude)
            .params("{profile?: string|u64, handles?: [string|u64], height?: f64, direction?: [dx,dy,dz], delete_profile?: bool} — planar closed profiles and exact height only")
            .interactive(|_| Ok(Box::new(ExtrudeM::new("DMEXTRUDE")))),
        CommandSpec::new("solid.extrude", "Extrude Profile", run_extrude).params("{profile: string|u64, height?: f64, direction?: [dx,dy,dz]}"),
        CommandSpec::new("solid.translate", "Translate Solid", run_translate).params("{handle: string|u64, delta: [dx,dy,dz]}"),
        CommandSpec::new("solid.rotate", "Rotate Solid", run_rotate_solid)
            .params("{handle: string|u64, origin?: [x,y,z], axis?: [x,y,z], angle: f64 (degrees)}"),
        CommandSpec::new("solid.scale", "Scale Solid", run_scale_solid)
            .params("{handle: string|u64, origin?: [x,y,z], factor: f64 (positive uniform)}"),
        CommandSpec::new("solid.mirror", "Mirror Solid", run_mirror_solid).params(
            "{handle: string|u64, origin?: [x,y,z] (default [0,0,0]), normal: [nx,ny,nz]} | {handle: string|u64, p1: [x,y,z], p2: [x,y,z], p3: [x,y,z]} (edits in place; optional copy?: bool)",
        ),
        CommandSpec::new("solid.union", "Union Solids", run_union)
            .params("{target?: string|u64, tool?: string|u64, handles?: [string|u64] (N>=2: first is target, the rest are tools combined in one call), tools?: [string|u64] (multi-tool union), delete_operands?: bool (default false; set true when chaining booleans to build a model so only the result remains — avoids accumulating redundant mega-solids)}"),
        CommandSpec::new("solid.subtract", "Subtract Solids", run_subtract)
            .params("{target: string|u64, tool: string|u64, handles?: [string|u64] (N>=2: first is target, the rest are tools combined in one call), tools?: [string|u64] or remove?: [string|u64] (multi-tool subtract), delete_operands?: bool (default false; set true when chaining booleans to build a model so only the result remains — avoids accumulating redundant mega-solids), oversized?: bool}"),
        CommandSpec::new("solid.intersect", "Intersect Solids", run_intersect)
            .params("{target?: string|u64, tool?: string|u64, handles?: [string|u64] (N>=2: first is target, the rest are tools combined in one call), tools?: [string|u64] (multi-tool intersect), delete_operands?: bool (default false; set true when chaining booleans to build a model so only the result remains — avoids accumulating redundant mega-solids)}"),
        CommandSpec::new("query.solid", "Query Solid", run_query_solid).params("{handle: string|u64}").noundo(),
        CommandSpec::new("query.metrics", "Query Metrics", run_query_metrics).params("{handle: string|u64}").noundo(),
        CommandSpec::new("query.kernel", "Query Kernel", run_query_kernel).params("{}").noundo(),
        CommandSpec::new("stlout", "Export STL...", run_stlout)
            .menu(&["File", "Export STL..."])
            .params("{handles?: [string|u64], handle?: string|u64, path: string, unit?: string|i64, save_units?: bool, tolerance_mm?: f64, tolerance?: f64, quality?: draft|normal|fine, mode?: together|merge|separate, drop_to_bed?: bool (true), dry_run?: bool}")
            .interactive(|_| Ok(Box::new(StlOutM::new(print3d::Format::Stl))))
            .noundo(),
        CommandSpec::new("export.stl", "Export STL", run_export_stl)
            .params("{handles: [string], path: string, unit?: string|i64, save_units?: bool, tolerance_mm?: f64, tolerance?: f64, quality?: draft|normal|fine, mode?: together|merge|separate (required when solids touch or overlap), drop_to_bed?: bool (true), dry_run?: bool, no_overwrite?: bool} — CLI: path required; desktop MCP: use the export_stl tool instead (path is confined to the active default or configured export folder)")
            .noundo(),
        CommandSpec::new("3mfout", "Export 3MF...", run_3mfout)
            .menu(&["File", "Export 3MF..."])
            .params("as stlout; writes a 3MF package (millimetres, one object per solid), the format to prefer for 3D printing")
            .interactive(|_| Ok(Box::new(StlOutM::new(print3d::Format::ThreeMf))))
            .noundo(),
        CommandSpec::new("printcheck", "Check for 3D Printing", run_printcheck)
            .params("{handles?: [string] (all solids by default), unit?: string|i64, printer?: {width, depth, height, nozzle?, name?}|null} — exact checks: closed meshes, volume, solids that touch or overlap, size against the printer, unlikely units; findings with severity blocks|warning")
            .noundo(),
        CommandSpec::new("printer", "3D Printer", run_printer).params("{name?, width, depth, height, nozzle?} (mm) | {clear: true} | {} to report it").enabled(super::always).noundo(),
        CommandSpec::new("export.3mf", "Export 3MF", run_export_3mf)
            .params("{handles: [string], path: string, unit?: string|i64, save_units?: bool, tolerance_mm?: f64, tolerance?: f64, quality?: draft|normal|fine, mode?: together|merge|separate (required when solids touch or overlap), drop_to_bed?: bool (true), dry_run?: bool, no_overwrite?: bool} — CLI: path required; desktop MCP: use the export_3mf tool instead (path is confined to the active default or configured export folder)")
            .noundo(),
    ]
}

fn parse_vec3(v: &Value) -> Option<Vec3> {
    if let Some(arr) = v.as_array() {
        if arr.len() >= 3 {
            let x = arr.first()?.as_f64()?;
            let y = arr.get(1)?.as_f64()?;
            let z = arr.get(2)?.as_f64()?;
            if x.is_finite() && y.is_finite() && z.is_finite() {
                return Some(Vec3::new(x, y, z));
            }
        }
    } else if let Some(obj) = v.as_object() {
        let x = obj.get("x")?.as_f64()?;
        let y = obj.get("y")?.as_f64()?;
        let z = obj.get("z")?.as_f64()?;
        if x.is_finite() && y.is_finite() && z.is_finite() {
            return Some(Vec3::new(x, y, z));
        }
    }
    None
}

fn parse_handle(v: &Value) -> Option<Handle> {
    if let Some(s) = v.as_str() { Handle::parse_hex(s) } else { v.as_u64().map(Handle) }
}

fn bbox_to_json(b: &Bounds3) -> Value {
    json!({
        "min": [b.min.x, b.min.y, b.min.z],
        "max": [b.max.x, b.max.y, b.max.z]
    })
}

fn run_box(s: &mut Session, p: &Value) -> Result<Value> {
    let origin = match p.get("origin") {
        Some(value) => parse_vec3(value).ok_or_else(|| bad("solid.box", "`origin` must be a finite 3D vector"))?,
        None => Vec3::ZERO,
    };
    let size = p
        .get("size")
        .and_then(parse_vec3)
        .or_else(|| {
            let dx = p.get("width")?.as_f64()?;
            let dy = p.get("depth").or_else(|| p.get("length"))?.as_f64()?;
            let dz = p.get("height")?.as_f64()?;
            if dx.is_finite() && dy.is_finite() && dz.is_finite() { Some(Vec3::new(dx, dy, dz)) } else { None }
        })
        .ok_or_else(|| bad("solid.box", "`size` [dx, dy, dz] is required"))?;

    if size.x <= 0.0 || size.y <= 0.0 || size.z <= 0.0 {
        return Err(bad("solid.box", "box dimensions must be strictly positive"));
    }

    let mut recipe = Recipe::new();
    recipe.add_feature(1, FeatureOp::Box { origin, size });

    let evaluated = kernel::evaluate(&recipe).map_err(|e| bad("solid.box", format!("evaluation failed: {e}")))?;
    let bbox = evaluated.bbox;
    let faces = evaluated.faces(0.05).map_err(|e| bad("solid.box", e.to_string()))?;

    let solid = Solid3d::with_faces(recipe, bbox, faces);
    let handle = s.add_entity(EntityKind::Solid3d(solid))?;

    Ok(json!({
        "status": "ok",
        "handle": handle.hex(),
        "bbox": bbox_to_json(&bbox)
    }))
}

fn run_cylinder(s: &mut Session, p: &Value) -> Result<Value> {
    let center = p.get("center").and_then(parse_vec3).unwrap_or(Vec3::ZERO);
    let radius = p
        .get("radius")
        .and_then(Value::as_f64)
        .filter(|r| r.is_finite() && *r > 0.0)
        .ok_or_else(|| bad("cylinder", "`radius` (positive number) is required"))?;

    let (height, axis) = if let Some(end) = p.get("axis_endpoint").and_then(parse_vec3) {
        let delta = end - center;
        let len = delta.len();
        if len <= 1e-12 {
            return Err(bad("cylinder", "`axis_endpoint` cannot coincide with base center"));
        }
        (len, delta.normalized())
    } else {
        let h = p
            .get("height")
            .and_then(Value::as_f64)
            .filter(|h| h.is_finite() && *h > 0.0)
            .ok_or_else(|| bad("cylinder", "`height` (positive number) is required"))?;
        let a = p.get("axis").and_then(parse_vec3).unwrap_or(Vec3::new(0.0, 0.0, 1.0));
        let len_sq = a.x * a.x + a.y * a.y + a.z * a.z;
        if len_sq <= 1e-12 {
            return Err(bad("cylinder", "`axis` vector cannot be zero-length"));
        }
        (h, a.normalized())
    };

    let handle = create_and_add_cylinder(s, center, radius, height, axis)?;
    let ent = s.state()?.doc.entity(handle).cloned().ok_or_else(|| bad("cylinder", "created entity not found"))?;
    let bbox = match &ent.kind {
        EntityKind::Solid3d(sol) => sol.bbox,
        _ => Bounds3::EMPTY,
    };

    Ok(json!({
        "status": "ok",
        "handle": handle.hex(),
        "bbox": bbox_to_json(&bbox)
    }))
}

fn run_sphere(s: &mut Session, p: &Value) -> Result<Value> {
    let center = p.get("center").and_then(parse_vec3).unwrap_or(Vec3::ZERO);
    sphere_at(s, p, center)
}

fn run_solid_sphere(s: &mut Session, p: &Value) -> Result<Value> {
    let center = match p.get("center") {
        Some(value) => parse_vec3(value).ok_or_else(|| bad("solid.sphere", "`center` must be a finite 3D vector"))?,
        None => Vec3::ZERO,
    };
    sphere_at(s, p, center)
}

fn sphere_at(s: &mut Session, p: &Value, center: Vec3) -> Result<Value> {
    let radius = p
        .get("radius")
        .and_then(Value::as_f64)
        .filter(|r| r.is_finite() && *r > 0.0)
        .ok_or_else(|| bad("sphere", "`radius` (positive number) is required"))?;

    let handle = create_and_add_sphere(s, center, radius)?;
    let ent = s.state()?.doc.entity(handle).cloned().ok_or_else(|| bad("sphere", "created entity not found"))?;
    let bbox = match &ent.kind {
        EntityKind::Solid3d(sol) => sol.bbox,
        _ => Bounds3::EMPTY,
    };

    Ok(json!({
        "status": "ok",
        "handle": handle.hex(),
        "bbox": bbox_to_json(&bbox)
    }))
}

/// BOX at the command line: two opposite corners of the base, then the height.
#[derive(Default)]
struct BoxM {
    first: Option<Vec3>,
    second: Option<Vec3>,
}

/// The direction a box rises from a base picked on the drawing plane. Boxes are axis-aligned, so a
/// UCS tilted against the world axes is refused instead of building a different box than picked.
fn box_normal(s: &Session) -> Result<Vec3> {
    let ucs = s.ucs();
    let aligned = |v: Vec3| [Vec3::X, Vec3::Y, Vec3::Z].iter().any(|a| v.dot(*a).abs() > 1.0 - 1e-9);
    if !aligned(ucs.x_axis) || !aligned(ucs.z_axis) {
        return Err(crate::EngineError::Other("BOX on a UCS tilted against the world axes is not available yet.".into()));
    }
    if !ucs.z_axis.near(Vec3::Z, 1e-9) {
        return Ok(ucs.z_axis);
    }
    Ok(match s.drawing_plane() {
        cadcraft_geom::DrawingPlane::XY => Vec3::Z,
        cadcraft_geom::DrawingPlane::XZ => Vec3::Y,
        cadcraft_geom::DrawingPlane::YZ => Vec3::X,
    })
}

impl Interactive for BoxM {
    fn name(&self) -> &'static str {
        "BOX"
    }

    fn prompt(&self, _s: &Session) -> Prompt {
        match (self.first, self.second) {
            (None, _) => Prompt::new("Specify first corner:", Accept::POINT),
            (_, None) => Prompt::new("Specify opposite corner:", Accept::POINT),
            _ => Prompt::new("Specify height:", Accept::POINT_OR_NUMBER),
        }
    }

    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        let point = match i {
            Input::Cancel => return Ok(Step::Done),
            Input::Point3(p) => Some(p),
            Input::Point(p) => Some(s.drawing_plane().embed(p, s.effective_drawing_plane_offset())),
            _ => None,
        };
        let normal = box_normal(s)?;
        let Some(first) = self.first else {
            self.first = point;
            return Ok(Step::Continue);
        };
        let Some(second) = self.second else {
            if let Some(p) = point {
                // The base is level with the first corner, and needs an area.
                let across = (p - first) - normal * (p - first).dot(normal);
                if [across.x, across.y, across.z].iter().filter(|v| v.abs() > 1e-9).count() < 2 {
                    return Err(crate::EngineError::Other("The corners must span a rectangle.".into()));
                }
                self.second = Some(first + across);
            }
            return Ok(Step::Continue);
        };
        let height = match (&i, point) {
            (Input::Text(t), _) => crate::units::parse_distance(t).ok_or_else(|| crate::EngineError::Other("Requires a distance.".into()))?,
            (_, Some(p)) => (p - first).dot(normal),
            _ => return Ok(Step::Continue),
        };
        if !height.is_finite() || height.abs() <= 1e-9 {
            return Err(crate::EngineError::Other("Height must be nonzero.".into()));
        }
        let top = first + normal * height;
        let origin = Vec3::new(first.x.min(second.x).min(top.x), first.y.min(second.y).min(top.y), first.z.min(second.z).min(top.z));
        let far = Vec3::new(first.x.max(second.x).max(top.x), first.y.max(second.y).max(top.y), first.z.max(second.z).max(top.z));
        let size = far - origin;
        run_box(s, &json!({ "origin": [origin.x, origin.y, origin.z], "size": [size.x, size.y, size.z] }))?;
        Ok(Step::Done)
    }

    fn preview(&self, _s: &Session, _c: Vec2) -> Vec<EntityKind> {
        Vec::new()
    }
}

fn create_and_add_cylinder(s: &mut Session, center: Vec3, radius: f64, height: f64, axis: Vec3) -> Result<Handle> {
    let mut recipe = Recipe::new();
    recipe.add_feature(1, FeatureOp::Cylinder { center, radius, height, axis });

    let evaluated = kernel::evaluate(&recipe).map_err(|e| bad("cylinder", format!("evaluation failed: {e}")))?;
    let bbox = evaluated.bbox;
    // Visualization comes from the active backend: OCCT tessellates its own
    // B-rep; the Truck path keeps the historical analytical faces untouched.
    let faces = if evaluated.backend == "occt" {
        evaluated.faces(0.05).map_err(|e| bad("cylinder", e.to_string()))?
    } else {
        cadcraft_doc::solid3d::cylinder_faces(center, radius, height, axis, 32)
    };

    let solid = Solid3d::with_faces(recipe, bbox, faces);
    s.add_entity(EntityKind::Solid3d(solid))
}

fn create_and_add_sphere(s: &mut Session, center: Vec3, radius: f64) -> Result<Handle> {
    let mut recipe = Recipe::new();
    recipe.add_feature(1, FeatureOp::Sphere { center, radius });
    let evaluated = kernel::evaluate(&recipe).map_err(|e| bad("sphere", format!("evaluation failed: {e}")))?;

    // Visualization and bounds come from the active backend: OCCT tessellates
    // its own B-rep and reports exact bounds; the Truck path keeps the
    // historical analytical sphere untouched.
    let (bbox, faces) = if evaluated.backend == "occt" {
        (evaluated.bbox, evaluated.faces(0.05).map_err(|e| bad("sphere", e.to_string()))?)
    } else {
        let r_vec = Vec3::new(radius, radius, radius);
        (Bounds3::new(center - r_vec, center + r_vec), cadcraft_doc::solid3d::sphere_faces(center, radius, 16, 32))
    };

    let solid = Solid3d::with_faces(recipe, bbox, faces);
    s.add_entity(EntityKind::Solid3d(solid))
}

#[derive(Clone, Debug)]
enum ExtrudeProfile {
    Polygon { points: Vec<Vec3>, plane_normal: Vec3 },
    Circle { center: Vec3, radius: f64, plane_normal: Vec3 },
}

impl ExtrudeProfile {
    fn plane_normal(&self) -> Vec3 {
        match self {
            ExtrudeProfile::Polygon { plane_normal, .. } | ExtrudeProfile::Circle { plane_normal, .. } => *plane_normal,
        }
    }

    fn reference_point(&self) -> Vec3 {
        match self {
            ExtrudeProfile::Polygon { points, .. } => points.first().copied().unwrap_or(Vec3::ZERO),
            ExtrudeProfile::Circle { center, .. } => *center,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum DirectionSpec {
    Height(f64),
    Vector(Vec3),
}

fn newell_normal_3d(pts: &[Vec3]) -> Option<Vec3> {
    let n = pts.len();
    if n < 3 {
        return None;
    }
    let mut normal = Vec3::ZERO;
    for i in 0..n {
        let p0 = *pts.get(i)?;
        let p1 = *pts.get((i + 1) % n)?;
        normal.x += (p0.y - p1.y) * (p0.z + p1.z);
        normal.y += (p0.z - p1.z) * (p0.x + p1.x);
        normal.z += (p0.x - p1.x) * (p0.y + p1.y);
    }
    (normal.len() > 1e-9).then(|| normal.normalized())
}

fn clean_2d_closed_ring(raw: &[Vec2], cmd: &'static str) -> Result<Vec<Vec2>> {
    let mut distinct: Vec<Vec2> = Vec::new();
    for p in raw {
        if !p.x.is_finite() || !p.y.is_finite() {
            return Err(bad(cmd, "polyline vertex coordinates must be finite"));
        }
        if let Some(last) = distinct.last()
            && (last.x - p.x).abs() <= 1e-9
            && (last.y - p.y).abs() <= 1e-9
        {
            continue;
        }
        distinct.push(*p);
    }
    if distinct.len() > 1
        && let (Some(first), Some(last)) = (distinct.first(), distinct.last())
        && (first.x - last.x).abs() <= 1e-9
        && (first.y - last.y).abs() <= 1e-9
    {
        distinct.pop();
    }
    if distinct.len() < 3 {
        return Err(bad(cmd, "profile polyline must have at least 3 distinct vertices"));
    }
    if let Err(err_msg) = cadcraft_geom::validate_simple_polygon(&distinct) {
        return Err(bad(cmd, format!("cannot extrude self-intersecting polyline: {err_msg}")));
    }
    if cadcraft_geom::shoelace(&distinct).abs() <= 1e-9 {
        return Err(bad(cmd, "profile polyline has degenerate zero area"));
    }
    Ok(distinct)
}

fn extract_extrude_profile(s: &Session, profile_handle: Handle, cmd: &'static str) -> Result<ExtrudeProfile> {
    let doc = s.doc()?;
    let entity = doc.entity(profile_handle).ok_or_else(|| bad(cmd, format!("profile entity with handle {} not found", profile_handle.hex())))?;
    let extrusion =
        if entity.common.extrusion.is_finite() && entity.common.extrusion.len() > 1e-9 { entity.common.extrusion.normalized() } else { Vec3::Z };

    match &entity.kind {
        EntityKind::LwPolyline(poly) => {
            if !poly.closed {
                return Err(bad(cmd, "profile polyline must be closed"));
            }
            if !poly.elevation.is_finite() {
                return Err(bad(cmd, "profile elevation must be finite"));
            }
            if poly.vertices.iter().any(|v| !v.p.x.is_finite() || !v.p.y.is_finite() || !v.bulge.is_finite()) {
                return Err(bad(cmd, "polyline vertex coordinates must be finite"));
            }
            let raw_2d: Vec<Vec2> = if poly.vertices.iter().any(|v| v.bulge.abs() > 1e-9) {
                let geom_poly = Polyline { vertices: poly.vertices.clone(), closed: true };
                let b = geom_poly.bounds();
                let diag = if b.is_empty() { 10.0 } else { b.min.dist(b.max) };
                let tol = (diag * 1e-3).clamp(1e-4, 0.01);
                geom_poly.tessellate(tol)
            } else {
                poly.vertices.iter().map(|v| v.p).collect()
            };
            let distinct = clean_2d_closed_ring(&raw_2d, cmd)?;
            let ocs = Mat4::ocs(extrusion);
            let points = distinct.into_iter().map(|p| ocs.apply(Vec3::new(p.x, p.y, poly.elevation))).collect();
            Ok(ExtrudeProfile::Polygon { points, plane_normal: extrusion })
        }
        EntityKind::Polyline3d(p3) => {
            if !p3.closed {
                return Err(bad(cmd, "3D polyline profile must be closed"));
            }
            let mut distinct = Vec::new();
            for p in &p3.points {
                if !p.is_finite() {
                    return Err(bad(cmd, "3D polyline vertex coordinates must be finite"));
                }
                if distinct.last().is_some_and(|l: &Vec3| l.near(*p, 1e-9)) {
                    continue;
                }
                distinct.push(*p);
            }
            if distinct.len() > 1
                && let (Some(first), Some(last)) = (distinct.first(), distinct.last())
                && first.near(*last, 1e-9)
            {
                distinct.pop();
            }
            if distinct.len() < 3 {
                return Err(bad(cmd, "3D polyline profile must have at least 3 distinct vertices"));
            }
            let Some(mut normal) = newell_normal_3d(&distinct) else {
                return Err(bad(cmd, "3D polyline profile has degenerate zero area"));
            };
            let p_base = distinct.first().copied().unwrap_or(Vec3::ZERO);
            for (i, p) in distinct.iter().enumerate() {
                let dist = (*p - p_base).dot(normal).abs();
                if dist > 1e-4 {
                    return Err(bad(cmd, format!("3D polyline vertex {i} is not coplanar (deviation {dist:.6})")));
                }
            }
            // Align default height direction with active UCS Z when non-orthogonal.
            if normal.dot(s.ucs().z_axis) < -1e-6 {
                normal = -normal;
            }
            Ok(ExtrudeProfile::Polygon { points: distinct, plane_normal: normal })
        }
        EntityKind::Circle(c) => {
            if !c.center.is_finite() || !c.radius.is_finite() || c.radius <= 1e-9 {
                return Err(bad(cmd, "circle profile must have finite center and positive radius"));
            }
            Ok(ExtrudeProfile::Circle { center: c.center, radius: c.radius, plane_normal: extrusion })
        }
        EntityKind::Region(r) => {
            if r.loops.len() != 1 {
                return Err(bad(cmd, "extruding regions with islands or multiple loops is not supported yet"));
            }
            let Some(loop0) = r.loops.first() else {
                return Err(bad(cmd, "region has no boundary loop"));
            };
            let raw_2d: Vec<Vec2> = if loop0.vertices.iter().any(|v| v.bulge.abs() > 1e-9) {
                let geom_poly = Polyline { vertices: loop0.vertices.clone(), closed: true };
                let b = geom_poly.bounds();
                let diag = if b.is_empty() { 10.0 } else { b.min.dist(b.max) };
                let tol = (diag * 1e-3).clamp(1e-4, 0.01);
                geom_poly.tessellate(tol)
            } else {
                loop0.vertices.iter().map(|v| v.p).collect()
            };
            let distinct = clean_2d_closed_ring(&raw_2d, cmd)?;
            let ocs = Mat4::ocs(extrusion);
            let points = distinct.into_iter().map(|p| ocs.apply(Vec3::new(p.x, p.y, 0.0))).collect();
            Ok(ExtrudeProfile::Polygon { points, plane_normal: extrusion })
        }
        _ => Err(bad(cmd, "profile entity must be a closed planar polyline, circle, or single-loop region")),
    }
}

fn parse_direction_spec(p: &Value, cmd: &'static str) -> Result<DirectionSpec> {
    if p.get("taper").is_some_and(|v| !v.is_null() && v.as_f64() != Some(0.0))
        || p.get("angle").is_some_and(|v| !v.is_null() && v.as_f64() != Some(0.0))
        || p.get("path").is_some_and(|v| !v.is_null())
    {
        return Err(bad(cmd, "tapered and path extrusions are not supported yet; provide height or direction"));
    }
    let height_opt = match p.get("height") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_f64().ok_or_else(|| bad(cmd, "`height` must be a finite, non-zero number"))?),
    };
    let dir_opt = match p.get("direction") {
        None | Some(Value::Null) => None,
        Some(v) => Some(parse_vec3(v).ok_or_else(|| bad(cmd, "`direction` must be a finite 3D vector [dx, dy, dz]"))?),
    };

    match (height_opt, dir_opt) {
        (Some(h), None) => {
            if !h.is_finite() || h.abs() <= 1e-9 {
                return Err(bad(cmd, "`height` must be a finite, non-zero number"));
            }
            Ok(DirectionSpec::Height(h))
        }
        (None, Some(d)) => {
            if !d.is_finite() || d.len() <= 1e-9 {
                return Err(bad(cmd, "`direction` must be a finite, non-zero vector"));
            }
            Ok(DirectionSpec::Vector(d))
        }
        (Some(h), Some(d)) => {
            if !d.is_finite() || d.len() <= 1e-9 {
                return Err(bad(cmd, "`direction` must be a finite, non-zero vector"));
            }
            if !h.is_finite() || h.abs() <= 1e-9 {
                return Err(bad(cmd, "`height` must be a finite, non-zero number"));
            }
            Ok(DirectionSpec::Vector(d.normalized() * h))
        }
        (None, None) => Err(bad(cmd, "either `height` or `direction` is required")),
    }
}

fn extrude_profile_to_solid(s: &mut Session, profile: ExtrudeProfile, spec: DirectionSpec, cmd: &'static str) -> Result<(Handle, Bounds3)> {
    let normal = profile.plane_normal();
    let direction = match spec {
        DirectionSpec::Height(h) => normal * h,
        DirectionSpec::Vector(d) => d,
    };

    if !direction.is_finite() || direction.len() <= 1e-9 {
        return Err(bad(cmd, "extrusion direction must be finite and non-zero"));
    }
    if normal.dot(direction).abs() <= 1e-9 * direction.len() {
        return Err(bad(cmd, "extrusion direction cannot be coplanar with profile plane"));
    }

    let mut recipe = Recipe::new();
    match profile {
        ExtrudeProfile::Polygon { points, .. } => {
            recipe.add_feature(1, FeatureOp::Extrusion { profile: points, direction });
        }
        ExtrudeProfile::Circle { center, radius, plane_normal } => {
            let dir_unit = direction.normalized();
            if dir_unit.cross(plane_normal).len() > 1e-6 {
                return Err(bad(cmd, "oblique (non-perpendicular) extrusion of Circle is not supported yet"));
            }
            recipe.add_feature(1, FeatureOp::Cylinder { center, radius, height: direction.len(), axis: dir_unit });
        }
    }

    let evaluated = kernel::evaluate(&recipe).map_err(|e| bad(cmd, format!("evaluation failed: {e}")))?;
    let bbox = evaluated.bbox;
    let faces = evaluated.faces(0.05).map_err(|e| bad(cmd, e.to_string()))?;

    let solid = Solid3d::with_faces(recipe, bbox, faces);
    let handle = s.add_entity(EntityKind::Solid3d(solid))?;
    Ok((handle, bbox))
}

fn run_extrude(s: &mut Session, p: &Value) -> Result<Value> {
    let profile_handle = p.get("profile").and_then(parse_handle).ok_or_else(|| bad("solid.extrude", "`profile` handle is required"))?;
    let spec = parse_direction_spec(p, "solid.extrude")?;
    let profile = extract_extrude_profile(s, profile_handle, "solid.extrude")?;
    let (handle, bbox) = extrude_profile_to_solid(s, profile, spec, "solid.extrude")?;

    Ok(json!({
        "status": "ok",
        "handle": handle.hex(),
        "bbox": bbox_to_json(&bbox)
    }))
}

fn collect_profile_handles(s: &Session, p: &Value, cmd: &'static str) -> Result<Vec<Handle>> {
    let mut handles = Vec::new();
    if let Some(arr) = p.get("handles").and_then(Value::as_array) {
        for v in arr {
            let h = parse_handle(v).ok_or_else(|| bad(cmd, format!("invalid handle `{v}` in `handles`")))?;
            if !handles.contains(&h) {
                handles.push(h);
            }
        }
    }
    if let Some(v) = p.get("profile") {
        let h = parse_handle(v).ok_or_else(|| bad(cmd, "`profile` must be a valid entity handle"))?;
        if !handles.contains(&h) {
            handles.push(h);
        }
    }
    if handles.is_empty() {
        for h in s.selection() {
            if !handles.contains(&h) {
                handles.push(h);
            }
        }
    }
    if handles.is_empty() {
        return Err(bad(cmd, "at least one closed profile `profile` or `handles` (or preselected entity) is required"));
    }
    Ok(handles)
}

fn extrude_handles_atomic(s: &mut Session, handles: &[Handle], spec: DirectionSpec, delete_profile: bool, cmd: &'static str) -> Result<Value> {
    if handles.is_empty() {
        return Err(bad(cmd, "no profile entities selected"));
    }
    if delete_profile {
        ensure_unlocked(s.doc()?, handles, cmd)?;
    }
    let mut profiles = Vec::with_capacity(handles.len());
    for h in handles {
        profiles.push((*h, extract_extrude_profile(s, *h, cmd)?));
    }

    let doc_backup = s.doc()?.clone();
    let mut created = Vec::with_capacity(profiles.len());
    let mut first_bbox = Bounds3::EMPTY;
    for (src_h, profile) in profiles {
        match extrude_profile_to_solid(s, profile, spec, cmd) {
            Ok((solid_h, bbox)) => {
                if created.is_empty() {
                    first_bbox = bbox;
                }
                created.push((src_h, solid_h));
            }
            Err(e) => {
                *s.doc_mut()? = doc_backup;
                return Err(e);
            }
        }
    }

    if delete_profile {
        let doc_mut = s.doc_mut()?;
        for (src_h, _) in &created {
            doc_mut.remove_entity(*src_h);
        }
    }

    if cmd == "extrude" && !s.settings.vscurrent.eq_ignore_ascii_case("Conceptual") {
        s.settings.vscurrent = "Conceptual".into();
    }

    let out_handles: Vec<String> = created.iter().map(|(_, h)| h.hex()).collect();
    let first_handle = out_handles.first().cloned().unwrap_or_default();
    Ok(json!({
        "status": "ok",
        "handle": first_handle,
        "handles": out_handles,
        "bbox": bbox_to_json(&first_bbox)
    }))
}

fn run_extrude_cmd(s: &mut Session, p: &Value, cmd: &'static str) -> Result<Value> {
    let handles = collect_profile_handles(s, p, cmd)?;
    let spec = parse_direction_spec(p, cmd)?;
    let delete_profile = p.get("delete_profile").and_then(Value::as_bool).unwrap_or(false);
    extrude_handles_atomic(s, &handles, spec, delete_profile, cmd)
}

fn run_extrude_multi(s: &mut Session, p: &Value) -> Result<Value> {
    run_extrude_cmd(s, p, "extrude")
}

fn run_dmextrude(s: &mut Session, p: &Value) -> Result<Value> {
    run_extrude_cmd(s, p, "dmextrude")
}

fn run_translate(s: &mut Session, p: &Value) -> Result<Value> {
    let handle = p.get("handle").and_then(parse_handle).ok_or_else(|| bad("solid.translate", "`handle` is required"))?;
    let delta = p.get("delta").and_then(parse_vec3).ok_or_else(|| bad("solid.translate", "`delta` [dx, dy, dz] is required"))?;

    let mut candidate = {
        let doc = s.doc()?;
        let ent = doc.entity(handle).ok_or_else(|| bad("solid.translate", format!("entity {} not found", handle.hex())))?;
        if doc.layer(&ent.common.layer).is_some_and(|l| l.locked) {
            return Err(bad("solid.translate", format!("entity {} is on a locked layer", handle.hex())));
        }
        let EntityKind::Solid3d(solid) = &ent.kind else {
            return Err(bad("solid.translate", format!("entity {} is not a 3D solid", handle.hex())));
        };
        solid.clone()
    };

    if !candidate.try_translate(delta) {
        return Err(bad("solid.translate", "invalid translation parameters, coordinate overflow, or precision collapse"));
    }
    if candidate.faces.is_empty() || candidate.status != Solid3dStatus::Evaluated {
        validate_and_sync_solid(&mut candidate, "solid.translate")?;
    }
    if let Some(metrics) = primitive_metrics(&candidate.recipe) {
        candidate.bbox = metrics.bbox;
    }
    let new_bbox = candidate.bbox;
    s.doc_mut()?.modify_entity(handle, |e| {
        e.kind = EntityKind::Solid3d(candidate.clone());
    })?;

    Ok(json!({
        "status": "ok",
        "handle": handle.hex(),
        "bbox": bbox_to_json(&new_bbox)
    }))
}

/// Validate a candidate `Solid3d` after a rigid transform, re-evaluating B-Rep geometry and
/// unifying its mesh faces and bounding box atomically.
fn validate_and_sync_solid(candidate: &mut Solid3d, cmd: &'static str) -> Result<()> {
    if !candidate.has_valid_recipe_references() {
        return Err(bad(cmd, "solid has an empty or invalid recipe"));
    }

    if candidate.uses_brep_evaluation() {
        let eval = kernel::evaluate(&candidate.recipe).map_err(|e| bad(cmd, format!("re-evaluation failed after transform: {e}")))?;
        let eval_bbox = eval.bbox;
        let eval_span = eval_bbox.size();
        if !eval_bbox.is_finite() || !eval_span.is_finite() || eval_span.x <= 0.0 || eval_span.y <= 0.0 || eval_span.z <= 0.0 {
            return Err(bad(cmd, "transformed solid evaluated to empty, non-finite, or degenerate bounds"));
        }
        let mesh = eval.display_mesh(0.05).map_err(|e| bad(cmd, format!("mesh tessellation failed after transform: {e}")))?;
        mesh.validate_closed_manifold().map_err(|e| bad(cmd, format!("transformed solid failed closedness validation: {e}")))?;
        let faces = mesh.to_face3d_mesh();
        if faces.is_empty() {
            return Err(bad(cmd, "transformed solid produced an empty mesh"));
        }
        let mut face_bbox = Bounds3::EMPTY;
        for f in &faces {
            for c in &f.corners {
                if !c.is_finite() {
                    return Err(bad(cmd, "transformed solid mesh contains non-finite coordinates"));
                }
                face_bbox.add_point(*c);
            }
        }
        let face_span = face_bbox.size();
        if !face_bbox.is_finite() || !face_span.is_finite() || face_span.x <= 0.0 || face_span.y <= 0.0 || face_span.z <= 0.0 {
            return Err(bad(cmd, "transformed solid mesh has invalid or degenerate bounds"));
        }
        // The OCCT path keeps the kernel's exact bounds: tessellation
        // vertices lie on the surface, so the mesh bbox underestimates the
        // true extents by the chord error. Truck keeps its historical
        // mesh-derived bbox untouched.
        candidate.bbox = if eval.backend == "occt" { eval_bbox } else { face_bbox };
        candidate.faces = faces;
        candidate.status = Solid3dStatus::Evaluated;
        return Ok(());
    }

    if candidate.is_mesh_only_sphere() {
        let Some((center, radius)) = candidate.evaluated_sphere_params() else {
            return Err(bad(cmd, "transformed sphere parameters overflowed or lost precision"));
        };
        if !cadcraft_doc::solid3d::faces_are_outward_sphere(&candidate.faces, center, radius) {
            candidate.faces = cadcraft_doc::solid3d::sphere_faces(center, radius, 16, 32);
        }
        if candidate.faces.is_empty() {
            return Err(bad(cmd, "sphere solid has no mesh faces"));
        }
        let mut face_bbox = Bounds3::EMPTY;
        for f in &candidate.faces {
            for c in &f.corners {
                if !c.is_finite() {
                    return Err(bad(cmd, "transformed sphere contains non-finite coordinates"));
                }
                face_bbox.add_point(*c);
            }
        }
        let face_span = face_bbox.size();
        if !face_bbox.is_finite() || !face_span.is_finite() || face_span.x <= 0.0 || face_span.y <= 0.0 || face_span.z <= 0.0 {
            return Err(bad(cmd, "transformed sphere has invalid or degenerate bounds"));
        }
        // The faces are inside the sphere; its extents are known exactly.
        let r = Vec3::new(radius, radius, radius);
        candidate.bbox = Bounds3::new(center - r, center + r);
        candidate.status = Solid3dStatus::Evaluated;
        return Ok(());
    }

    Err(bad(cmd, "solid has an unsupported or invalid recipe"))
}

/// Rotate a `Solid3d` around `(origin, axis)` by `angle_rad` radians (right-hand rule),
/// re-evaluating B-Rep geometry, bounding box, and visible mesh faces atomically before writing back.
pub(super) fn rotate_solid_3d(solid: &mut Solid3d, origin: Vec3, axis: Vec3, angle_rad: f64, cmd: &'static str) -> Result<()> {
    if !solid.has_valid_recipe_references() {
        return Err(bad(cmd, "solid has an empty or invalid recipe"));
    }
    if !origin.is_finite() || !axis.is_finite() || !angle_rad.is_finite() {
        return Err(bad(cmd, "rotation origin, axis, and angle must be finite"));
    }
    let axis_len = axis.len();
    if !axis_len.is_finite() || axis_len <= 1e-12 {
        return Err(bad(cmd, "rotation axis must be non-zero"));
    }

    let mut candidate = solid.clone();
    if !candidate.rotate(origin, axis, angle_rad) {
        return Err(bad(cmd, "invalid rotation parameters or coordinate overflow"));
    }
    validate_and_sync_solid(&mut candidate, cmd)?;
    *solid = candidate;
    Ok(())
}

/// Uniformly scale a `Solid3d` about `origin` by a strictly positive finite `factor`,
/// re-evaluating B-Rep geometry, bounding box, and visible mesh faces atomically before writing back.
pub(super) fn scale_solid_3d(solid: &mut Solid3d, origin: Vec3, factor: f64, cmd: &'static str) -> Result<()> {
    if !solid.has_valid_recipe_references() {
        return Err(bad(cmd, "solid has an empty or invalid recipe"));
    }
    if !origin.is_finite() || !factor.is_finite() || factor <= 0.0 {
        return Err(bad(cmd, "scale origin must be finite and factor must be strictly positive and finite"));
    }

    let mut candidate = solid.clone();
    if !candidate.scale(origin, factor) {
        return Err(bad(cmd, "invalid scale parameters, coordinate overflow, or precision collapse"));
    }
    validate_and_sync_solid(&mut candidate, cmd)?;
    *solid = candidate;
    Ok(())
}

/// Mirror (reflect) a `Solid3d` across the 3D plane `(origin, normal)`, re-evaluating B-Rep
/// geometry, outward orientation, bounding box, and visible mesh faces atomically before writing
/// back.
pub(super) fn mirror_solid_3d(solid: &mut Solid3d, origin: Vec3, normal: Vec3, cmd: &'static str) -> Result<()> {
    if !solid.has_valid_recipe_references() {
        return Err(bad(cmd, "solid has an empty or invalid recipe"));
    }
    if !origin.is_finite() {
        return Err(bad(cmd, "mirror plane origin must be finite"));
    }
    let Some(unit_normal) = cadcraft_doc::solid3d::normalize_mirror_normal(normal) else {
        return Err(bad(cmd, "mirror plane normal must be finite and non-zero"));
    };

    let mut candidate = solid.clone();
    if !candidate.mirror(origin, unit_normal) {
        return Err(bad(cmd, "invalid mirror parameters, coordinate overflow, or precision collapse"));
    }
    validate_and_sync_solid(&mut candidate, cmd)?;
    *solid = candidate;
    Ok(())
}

/// Apply a positive uniform 2D similarity matrix (orthogonal equal-length linear columns with
/// `det = +s² > 0`, plus translation) to a `Solid3d` via the same validated atomic path as
/// `ROTATE`/`SCALE` (used by `MOCORO` and `ALIGN`). Non-uniform scale, shear, and mirror/reflection
/// leave the solid untouched without corrupting it. A solid scales in height too, about `pivot_z`,
/// the elevation the matrix's base point stands at.
pub(super) fn apply_similarity_2d_transform_solid(solid: &mut Solid3d, m: &cadcraft_geom::Mat3, pivot_z: f64, cmd: &'static str) -> Result<()> {
    let c0 = m.apply_vec(cadcraft_geom::Vec2::X);
    let c1 = m.apply_vec(cadcraft_geom::Vec2::Y);
    let t = m.apply(cadcraft_geom::Vec2::ZERO);
    if !c0.is_finite() || !c1.is_finite() || !t.is_finite() {
        return Err(bad(cmd, "transform matrix contains non-finite values"));
    }
    let s0 = c0.x.hypot(c0.y);
    let s1 = c1.x.hypot(c1.y);
    if !s0.is_finite() || !s1.is_finite() {
        return Err(bad(cmd, "transform matrix scale overflowed"));
    }
    if s0 <= 0.0 || s1 <= 0.0 {
        return Ok(());
    }
    let u0 = c0 * (1.0 / s0);
    let u1 = c1 * (1.0 / s1);
    let unit_det = u0.x * u1.y - u0.y * u1.x;
    let similarity = (s0 - s1).abs() <= 1e-9 * s0.max(s1) && u0.dot(u1).abs() <= 1e-9 && (unit_det - 1.0).abs() <= 1e-9;
    if !similarity {
        return Ok(());
    }
    if !solid.has_valid_recipe_references() {
        return Err(bad(cmd, "solid has an empty or invalid recipe"));
    }

    let angle = u0.y.atan2(u0.x);
    let mut candidate = solid.clone();
    if (s0 - 1.0).abs() > 1e-15 && !candidate.scale(Vec3::new(0.0, 0.0, pivot_z), s0) {
        return Err(bad(cmd, "invalid scale parameters, coordinate overflow, or precision collapse"));
    }
    if angle.abs() > 1e-15 && !candidate.rotate(Vec3::ZERO, Vec3::Z, angle) {
        return Err(bad(cmd, "invalid rotation parameters or coordinate overflow"));
    }
    if (t.x != 0.0 || t.y != 0.0) && !candidate.try_translate(Vec3::new(t.x, t.y, 0.0)) {
        return Err(bad(cmd, "translation overflow, precision collapse, or invalid solid recipe"));
    }
    validate_and_sync_solid(&mut candidate, cmd)?;
    *solid = candidate;
    Ok(())
}

fn run_rotate_solid(s: &mut Session, p: &Value) -> Result<Value> {
    let handle = p.get("handle").and_then(parse_handle).ok_or_else(|| bad("solid.rotate", "`handle` is required"))?;
    let origin = match p.get("origin") {
        Some(v) => parse_vec3(v).ok_or_else(|| bad("solid.rotate", "`origin` must be [x, y, z] with finite numbers"))?,
        None => Vec3::ZERO,
    };
    let axis = match p.get("axis") {
        Some(v) => parse_vec3(v).ok_or_else(|| bad("solid.rotate", "`axis` must be [x, y, z] with finite numbers"))?,
        None => Vec3::Z,
    };
    let angle_deg = p
        .get("angle")
        .and_then(Value::as_f64)
        .filter(|a| a.is_finite())
        .ok_or_else(|| bad("solid.rotate", "`angle` (finite degrees) is required"))?;

    let mut candidate = {
        let doc = s.doc()?;
        let ent = doc.entity(handle).ok_or_else(|| bad("solid.rotate", format!("entity {} not found", handle.hex())))?;
        if doc.layer(&ent.common.layer).is_some_and(|l| l.locked) {
            return Err(bad("solid.rotate", "entity is on a locked layer"));
        }
        let EntityKind::Solid3d(solid) = &ent.kind else {
            return Err(bad("solid.rotate", format!("entity {} is not a 3D Solid", handle.hex())));
        };
        solid.clone()
    };

    rotate_solid_3d(&mut candidate, origin, axis, angle_deg.to_radians(), "solid.rotate")?;
    let new_bbox = candidate.bbox;

    s.doc_mut()?.modify_entity(handle, |e| {
        if let EntityKind::Solid3d(solid) = &mut e.kind {
            *solid = candidate.clone();
        }
    })?;

    Ok(json!({
        "status": "ok",
        "handle": handle.hex(),
        "bbox": bbox_to_json(&new_bbox)
    }))
}

fn parse_vec3_exact(v: &Value) -> Option<Vec3> {
    if let Some(arr) = v.as_array() {
        if arr.len() == 3 {
            let x = arr.first()?.as_f64()?;
            let y = arr.get(1)?.as_f64()?;
            let z = arr.get(2)?.as_f64()?;
            if x.is_finite() && y.is_finite() && z.is_finite() {
                return Some(Vec3::new(x, y, z));
            }
        }
        return None;
    }
    parse_vec3(v)
}

fn run_scale_solid(s: &mut Session, p: &Value) -> Result<Value> {
    let handle = p.get("handle").and_then(parse_handle).ok_or_else(|| bad("solid.scale", "`handle` is required"))?;
    let origin = match p.get("origin") {
        Some(v) => parse_vec3_exact(v).ok_or_else(|| bad("solid.scale", "`origin` must be [x, y, z] with 3 finite numbers"))?,
        None => Vec3::ZERO,
    };
    let factor = p
        .get("factor")
        .and_then(Value::as_f64)
        .filter(|f| f.is_finite() && *f > 0.0)
        .ok_or_else(|| bad("solid.scale", "`factor` (strictly positive finite number) is required"))?;

    let mut candidate = {
        let doc = s.doc()?;
        let ent = doc.entity(handle).ok_or_else(|| bad("solid.scale", format!("entity {} not found", handle.hex())))?;
        if doc.layer(&ent.common.layer).is_some_and(|l| l.locked) {
            return Err(bad("solid.scale", "entity is on a locked layer"));
        }
        let EntityKind::Solid3d(solid) = &ent.kind else {
            return Err(bad("solid.scale", format!("entity {} is not a 3D Solid", handle.hex())));
        };
        solid.clone()
    };

    scale_solid_3d(&mut candidate, origin, factor, "solid.scale")?;
    let new_bbox = candidate.bbox;

    s.doc_mut()?.modify_entity(handle, |e| {
        if let EntityKind::Solid3d(solid) = &mut e.kind {
            *solid = candidate.clone();
        }
    })?;

    Ok(json!({
        "status": "ok",
        "handle": handle.hex(),
        "bbox": bbox_to_json(&new_bbox)
    }))
}

fn parse_mirror_plane_params(p: &Value, cmd: &'static str) -> Result<(Vec3, Vec3)> {
    let has_origin_normal = p.get("origin").is_some() || p.get("normal").is_some();
    let has_three_points = p.get("p1").is_some() || p.get("p2").is_some() || p.get("p3").is_some();
    if has_origin_normal && has_three_points {
        return Err(bad(cmd, "specify either `{origin?, normal}` or `{p1, p2, p3}`, not both"));
    }
    if has_three_points {
        let p1 = p.get("p1").and_then(parse_vec3_exact).ok_or_else(|| bad(cmd, "`p1` must be [x, y, z] with 3 finite numbers"))?;
        let p2 = p.get("p2").and_then(parse_vec3_exact).ok_or_else(|| bad(cmd, "`p2` must be [x, y, z] with 3 finite numbers"))?;
        let p3 = p.get("p3").and_then(parse_vec3_exact).ok_or_else(|| bad(cmd, "`p3` must be [x, y, z] with 3 finite numbers"))?;
        let d1 = p2 - p1;
        let d2 = p3 - p1;
        let Some(u1) = cadcraft_doc::solid3d::normalize_mirror_normal(d1) else {
            return Err(bad(cmd, "`p1` and `p2` must be distinct finite points"));
        };
        let Some(u2) = cadcraft_doc::solid3d::normalize_mirror_normal(d2) else {
            return Err(bad(cmd, "`p1` and `p3` must be distinct finite points"));
        };
        let cross = u1.cross(u2);
        if !cross.is_finite() || cross.len() <= 1e-12 {
            return Err(bad(cmd, "three mirror plane points `p1`, `p2`, `p3` must be non-collinear"));
        }
        let unit = cadcraft_doc::solid3d::normalize_mirror_normal(cross)
            .ok_or_else(|| bad(cmd, "three mirror plane points `p1`, `p2`, `p3` must be non-collinear"))?;
        return Ok((p1, unit));
    }

    let origin = match p.get("origin") {
        Some(v) => parse_vec3_exact(v).ok_or_else(|| bad(cmd, "`origin` must be [x, y, z] with 3 finite numbers"))?,
        None => Vec3::ZERO,
    };
    let raw_normal = p.get("normal").and_then(parse_vec3_exact).ok_or_else(|| bad(cmd, "`normal` must be [nx, ny, nz] with 3 finite numbers"))?;
    let unit = cadcraft_doc::solid3d::normalize_mirror_normal(raw_normal).ok_or_else(|| bad(cmd, "`normal` must be a finite non-zero 3D vector"))?;
    Ok((origin, unit))
}

fn run_mirror_solid(s: &mut Session, p: &Value) -> Result<Value> {
    let handle = p.get("handle").and_then(parse_handle).ok_or_else(|| bad("solid.mirror", "`handle` is required"))?;
    let (origin, normal) = parse_mirror_plane_params(p, "solid.mirror")?;
    let copy = match p.get("copy") {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| bad("solid.mirror", "`copy` must be a boolean"))?,
    };

    let (mut candidate, source_entity) = {
        let doc = s.doc()?;
        let ent = doc.entity(handle).ok_or_else(|| bad("solid.mirror", format!("entity {} not found", handle.hex())))?;
        if !copy && doc.layer(&ent.common.layer).is_some_and(|l| l.locked) {
            return Err(bad("solid.mirror", "entity is on a locked layer"));
        }
        let EntityKind::Solid3d(solid) = &ent.kind else {
            return Err(bad("solid.mirror", format!("entity {} is not a 3D Solid", handle.hex())));
        };
        (solid.clone(), (**ent).clone())
    };

    mirror_solid_3d(&mut candidate, origin, normal, "solid.mirror")?;
    let new_bbox = candidate.bbox;

    let out_handle = if copy {
        let sp = s.doc()?.space_of(handle).ok_or_else(|| bad("solid.mirror", format!("entity {} has no space", handle.hex())))?;
        let d = s.doc_mut()?;
        let nh = d.new_handle();
        let ne = cadcraft_doc::Entity { handle: nh, kind: EntityKind::Solid3d(candidate), ..source_entity };
        if let Some(st) = d.space_mut(&sp) {
            st.push(ne);
        }
        nh
    } else {
        s.doc_mut()?.modify_entity(handle, |e| {
            if let EntityKind::Solid3d(solid) = &mut e.kind {
                *solid = candidate.clone();
            }
        })?;
        handle
    };

    Ok(json!({
        "status": "ok",
        "handle": out_handle.hex(),
        "bbox": bbox_to_json(&new_bbox)
    }))
}

fn run_query_kernel(_s: &mut Session, _p: &Value) -> Result<Value> {
    Ok(json!({
        "status": "ok",
        "kernel": kernel::backend_status(),
    }))
}

fn run_query_solid(s: &mut Session, p: &Value) -> Result<Value> {
    let handle = p.get("handle").and_then(parse_handle).ok_or_else(|| bad("query.solid", "`handle` is required"))?;

    let doc = s.doc()?;
    let ent = doc.entity(handle).ok_or_else(|| bad("query.solid", format!("entity {handle:?} not found")))?;
    let EntityKind::Solid3d(solid) = &ent.kind else {
        return Err(bad("query.solid", format!("entity {handle:?} is not a 3D Solid")));
    };

    let status_str = match &solid.status {
        Solid3dStatus::Evaluated => "evaluated",
        Solid3dStatus::Pending => "pending",
        Solid3dStatus::Failed(err) => err.as_str(),
    };

    Ok(json!({
        "status": "ok",
        "handle": handle.hex(),
        "type": "Solid3d",
        "layer": ent.common.layer,
        "schema_version": solid.schema_version,
        "evaluated": matches!(solid.status, Solid3dStatus::Evaluated),
        "evaluation_status": status_str,
        "bbox": bbox_to_json(&solid.bbox),
        "features_count": solid.recipe.features.len()
    }))
}

/// What `query.metrics` reports about one recipe.
#[derive(Clone, Copy)]
pub struct SolidMetrics {
    volume: f64,
    surface_area: Option<f64>,
    bbox: Bounds3,
    boundaries: usize,
    volume_method: MetricsMethod,
    surface_area_method: MetricsMethod,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MetricsMethod {
    Analytical,
    Mesh,
    /// Exact values reported by the active kernel backend (OCCT B-rep
    /// properties), not derived from a tessellation.
    Kernel,
}

impl MetricsMethod {
    fn as_str(self) -> &'static str {
        match self {
            Self::Analytical => "analytical",
            Self::Mesh => "mesh",
            Self::Kernel => "kernel",
        }
    }
}

impl SolidMetrics {
    fn from_parts(mesh: &TriangleMesh, boundaries: u64) -> Self {
        Self {
            volume: mesh.signed_volume().abs(),
            surface_area: Some(mesh.surface_area()),
            bbox: mesh.bounding_box(),
            boundaries: boundaries as usize,
            volume_method: MetricsMethod::Mesh,
            surface_area_method: MetricsMethod::Mesh,
        }
    }

    /// Exact B-rep properties from the active backend. Returns `None` when the
    /// backend is not OCCT or did not report a finite volume (falls back to
    /// mesh metrics, preserving the historical Truck behaviour).
    fn from_kernel(evaluated: &kernel::EvaluatedSolid) -> Option<Self> {
        if evaluated.backend != "occt" || !evaluated.volume.is_finite() {
            return None;
        }
        Some(Self {
            volume: evaluated.volume,
            surface_area: evaluated.surface_area.is_finite().then_some(evaluated.surface_area),
            bbox: evaluated.bbox,
            boundaries: evaluated.boundaries as usize,
            volume_method: MetricsMethod::Kernel,
            surface_area_method: MetricsMethod::Kernel,
        })
    }

    /// The `query.metrics` answer for the solid `handle`.
    pub fn reply(self, handle: Handle) -> Value {
        json!({
            "status": "ok",
            "handle": handle.hex(),
            "volume": self.volume,
            "surfaceArea": self.surface_area,
            "surface_area": self.surface_area,
            "bbox": bbox_to_json(&self.bbox),
            "boundaries": self.boundaries,
            "volumeMethod": self.volume_method.as_str(),
            "surfaceAreaMethod": self.surface_area_method.as_str(),
        })
    }
}

fn metrics_input<'a>(s: &'a Session, p: &Value) -> Result<(Handle, &'a Recipe)> {
    let handle = p.get("handle").and_then(parse_handle).ok_or_else(|| bad("query.metrics", "`handle` is required"))?;
    let recipe = solid_recipe(s, "query.metrics", handle)?;
    Ok((handle, recipe))
}

fn solid_recipe<'a>(s: &'a Session, cmd: &'static str, handle: Handle) -> Result<&'a Recipe> {
    let ent = s.doc()?.entity(handle).ok_or_else(|| bad(cmd, format!("entity {handle:?} not found")))?;
    let EntityKind::Solid3d(solid) = &ent.kind else {
        return Err(bad(cmd, format!("entity {handle:?} is not a 3D Solid")));
    };
    Ok(&solid.recipe)
}

fn cached_metrics(s: &Session, recipe: &Recipe) -> Option<SolidMetrics> {
    s.solid_metrics.iter().find_map(|(cached, metrics)| (cached == recipe).then_some(*metrics))
}

/// Most metrics kept, and most recipe features and profile points over all of them.
const MAX_CACHED_METRICS: usize = 512;
const MAX_CACHED_WEIGHT: usize = 200_000;

fn recipe_weight(recipe: &Recipe) -> usize {
    recipe
        .features
        .iter()
        .map(|f| match &f.op {
            FeatureOp::Extrusion { profile, .. } => 1 + profile.len(),
            _ => 1,
        })
        .sum()
}

/// Keep what was measured of a recipe, however large: the larger it is, the longer measuring it
/// again takes. The oldest go first.
pub fn remember_metrics(s: &mut Session, recipe: Recipe, metrics: SolidMetrics) {
    let weight = recipe_weight(&recipe);
    if weight > MAX_CACHED_WEIGHT || cached_metrics(s, &recipe).is_some() {
        return;
    }
    let mut total: usize = weight + s.solid_metrics.iter().map(|(r, _)| recipe_weight(r)).sum::<usize>();
    let mut drop = 0;
    for (old, _) in &s.solid_metrics {
        if total <= MAX_CACHED_WEIGHT && s.solid_metrics.len() - drop < MAX_CACHED_METRICS {
            break;
        }
        total = total.saturating_sub(recipe_weight(old));
        drop += 1;
    }
    s.solid_metrics.drain(..drop);
    s.solid_metrics.push((recipe, metrics));
}

/// A `query.metrics` that needs the kernel: what to measure.
pub struct PendingMetrics {
    pub handle: Handle,
    pub recipe: Recipe,
}

/// The measurement `id` with `p` would have to make, for a caller that runs it apart with
/// [`calculate_metrics`] and stores it with [`remember_metrics`]. `None` for other commands and
/// when the answer is at hand.
pub fn pending_metrics(s: &Session, id: &str, p: &Value) -> Result<Option<PendingMetrics>> {
    if !s.programmatic_command(id).is_ok_and(|spec| spec.id == "query.metrics") {
        return Ok(None);
    }
    let (handle, recipe) = metrics_input(s, p)?;
    if primitive_metrics(recipe).is_some() || cached_metrics(s, recipe).is_some() {
        return Ok(None);
    }
    Ok(Some(PendingMetrics { handle, recipe: recipe.clone() }))
}

/// Recognize a primitive followed only by supported analytical transforms. A compound recipe keeps
/// the kernel's mesh-based metrics, even if it happens to contain primitives.
fn primitive_metrics(recipe: &Recipe) -> Option<SolidMetrics> {
    let (primitive, transforms) = recipe.features.split_first()?;
    let mut previous = primitive.id;
    let mut chain = Vec::new();
    for feature in transforms {
        let transform = match feature.op {
            FeatureOp::Translation { target_id, delta } if target_id == previous => Transform::Translation { delta },
            FeatureOp::Rotation { target_id, origin, axis, angle } if target_id == previous => Transform::Rotation { origin, axis, angle },
            FeatureOp::Scale { target_id, origin, factor } if target_id == previous => Transform::Scale { origin, factor },
            FeatureOp::Mirror { target_id, origin, normal } if target_id == previous => Transform::Mirror { origin, normal },
            _ => return None,
        };
        chain.push(transform);
        previous = feature.id;
    }
    let primitive = match primitive.op {
        FeatureOp::Box { origin, size } => Primitive::Box { origin, size },
        FeatureOp::Cylinder { center, radius, height, axis } => Primitive::Cylinder { center, radius, height, axis },
        FeatureOp::Sphere { center, radius } => Primitive::Sphere { center, radius },
        _ => return None,
    };
    let metrics = analytical_metrics(primitive, &chain)?;
    Some(SolidMetrics {
        volume: metrics.volume,
        surface_area: Some(metrics.surface_area),
        bbox: metrics.bounds,
        boundaries: 1,
        volume_method: MetricsMethod::Analytical,
        surface_area_method: MetricsMethod::Analytical,
    })
}

/// Evaluate a recipe and measure the result.
pub fn calculate_metrics(recipe: &Recipe) -> Result<SolidMetrics> {
    let evaluated = kernel::evaluate(recipe).map_err(|e| bad("query.metrics", format!("failed to evaluate solid: {e}")))?;
    // Prefer the kernel's exact B-rep properties (OCCT path) over
    // tessellation-derived values.
    if let Some(metrics) = SolidMetrics::from_kernel(&evaluated) {
        return Ok(metrics);
    }
    let mesh = evaluated
        .mesh(0.02)
        .or_else(|_| evaluated.mesh(0.1))
        .or_else(|_| evaluated.mesh(0.25))
        .map_err(|e| bad("query.metrics", format!("failed volume calculation: {e}")))?;
    Ok(SolidMetrics::from_parts(&mesh, evaluated.boundaries))
}

fn run_query_metrics(s: &mut Session, p: &Value) -> Result<Value> {
    let (handle, recipe) = metrics_input(s, p)?;
    if let Some(metrics) = primitive_metrics(recipe).or_else(|| cached_metrics(s, recipe)) {
        return Ok(metrics.reply(handle));
    }
    let metrics = calculate_metrics(recipe)?;
    remember_metrics(s, recipe.clone(), metrics);
    Ok(metrics.reply(handle))
}

#[derive(Clone, Copy, Debug)]
struct StlUnitChoice {
    info: InsUnitInfo,
    save_in_doc: bool,
}

fn parse_unit_value(v: &Value, cmd: &'static str) -> Result<InsUnitInfo> {
    let parsed = if let Some(s) = v.as_str() {
        parse_insunits_choice(s)
    } else if let Some(code) = v.as_i64() {
        insunits_info(code)
    } else {
        None
    };
    parsed.ok_or_else(|| bad(cmd, "unknown or unitless STL unit; specify a physical unit such as \"mm\", \"cm\", \"m\", \"in\", or \"ft\""))
}

fn resolve_stl_unit(doc: &Drawing, p: &Value, cmd: &'static str) -> Result<StlUnitChoice> {
    let explicit = p.get("unit").or_else(|| p.get("insunits")).filter(|v| !v.is_null());
    let save_in_doc = p.get("save_units").and_then(Value::as_bool).unwrap_or(false);

    if let Some(v) = explicit {
        let info = parse_unit_value(v, cmd)?;
        return Ok(StlUnitChoice { info, save_in_doc });
    }

    let doc_code = doc.header.i64("INSUNITS", 0);
    if let Some(info) = insunits_info(doc_code) {
        return Ok(StlUnitChoice { info, save_in_doc: false });
    }

    let name = insunits_name(doc_code);
    Err(bad(
        cmd,
        format!(
            "drawing has no known physical units (INSUNITS={doc_code} \"{name}\"); specify an explicit unit \
             (\"mm\", \"cm\", \"m\", \"in\", \"ft\") or set INSUNITS via UNITS before exporting STL"
        ),
    ))
}

fn collect_stl_handles(s: &Session, p: &Value, cmd: &'static str, allow_all_model_solids: bool) -> Result<(Vec<Handle>, usize)> {
    let doc = s.doc()?;
    let mut explicit = Vec::new();
    let mut saw_explicit_key = false;

    if let Some(arr) = p.get("handles").and_then(Value::as_array) {
        saw_explicit_key = true;
        for v in arr {
            let h = parse_handle(v).ok_or_else(|| bad(cmd, format!("invalid handle `{v}` in `handles`")))?;
            if !explicit.contains(&h) {
                explicit.push(h);
            }
        }
    } else if let Some(v) = p.get("handle").filter(|v| !v.is_null()) {
        saw_explicit_key = true;
        let h = parse_handle(v).ok_or_else(|| bad(cmd, format!("invalid handle `{v}`")))?;
        explicit.push(h);
    }

    if saw_explicit_key {
        if explicit.is_empty() {
            return Err(bad(cmd, "at least one valid solid `handle` or `handles` array is required"));
        }
        for h in &explicit {
            let ent = doc.entity(*h).ok_or_else(|| bad(cmd, format!("entity {h:?} not found")))?;
            if !matches!(ent.kind, EntityKind::Solid3d(_)) {
                return Err(bad(cmd, format!("entity {h:?} is not a 3D Solid")));
            }
        }
        return Ok((explicit, 0));
    }

    if !allow_all_model_solids && cmd.starts_with("export.") {
        return Err(bad(cmd, "at least one valid solid `handle` or `handles` array is required"));
    }

    let sel = s.selection();
    if !sel.is_empty() {
        let mut solids = Vec::new();
        let mut skipped = 0usize;
        for h in sel {
            match doc.entity(h).map(|e| &e.kind) {
                Some(EntityKind::Solid3d(_)) => {
                    if !solids.contains(&h) {
                        solids.push(h);
                    }
                }
                Some(_) => skipped = skipped.saturating_add(1),
                None => {}
            }
        }
        if solids.is_empty() {
            return Err(bad(cmd, "selected objects contain no 3D solids to export to STL"));
        }
        return Ok((solids, skipped));
    }

    if allow_all_model_solids {
        let space = s.space();
        let solids: Vec<Handle> = doc
            .space(&space)
            .map(|st| st.iter().filter_map(|e| matches!(e.kind, EntityKind::Solid3d(_)).then_some(e.handle)).collect())
            .unwrap_or_default();
        if solids.is_empty() {
            return Err(bad(cmd, "no 3D solids found in current space to export to STL"));
        }
        return Ok((solids, 0));
    }

    Err(bad(cmd, "select one or more 3D solids to export to STL"))
}

pub(super) fn persist_stl_unit_if_requested(s: &mut Session, p: &Value) -> Result<()> {
    let unit_choice = resolve_stl_unit(s.doc()?, p, "stl")?;
    if unit_choice.save_in_doc {
        s.doc_mut()?.header.set_i64("INSUNITS", unit_choice.info.code);
    }
    Ok(())
}

/// The printable file EXPORT writes in `format` ("stl" or "3mf").
pub(super) fn export_solids_for_export(s: &Session, p: &Value, format: &str) -> Result<(Vec<u8>, Value)> {
    let format = if format == "3mf" { print3d::Format::ThreeMf } else { print3d::Format::Stl };
    let doc = s.doc()?;
    let unit_choice = resolve_stl_unit(doc, p, "export")?;
    let options = print3d::options(p, unit_choice.info, "export")?;
    if options.mode == Some(print3d::Mode::Separate) {
        return Err(bad("export", "`mode` \"separate\" writes several files: use STLOUT, 3MFOUT, export.stl or export.3mf"));
    }
    let (handles, skipped) = collect_stl_handles(s, p, "export", true)?;
    let job = print3d::job(doc, &handles, &options, &NEVER, "export")?;
    let bytes = job.files(format, "export")?.pop().map(|(_, bytes)| bytes).ok_or_else(|| bad("export", "no solids to export"))?;
    let mut meta = job.report(&options);
    if let Some(m) = meta.as_object_mut() {
        m.insert("skipped_non_solids".into(), json!(skipped));
        m.insert("unit_saved".into(), json!(unit_choice.save_in_doc));
    }
    Ok((bytes, meta))
}

/// Names tried for one file of a separate export before giving up.
const MAX_PIECE_NAMES: u32 = 1000;

/// Write one piece next to `path` as `<name>-<handle>.stl`, never over an existing file.
fn write_piece(cmd: &'static str, path: &str, extension: &str, handle: Handle, bytes: &[u8]) -> Result<String> {
    let path = std::path::Path::new(path);
    let stem = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "part".into());
    let mut last = bad(cmd, "could not name the file");
    for n in 1..=MAX_PIECE_NAMES {
        let again = if n == 1 { String::new() } else { format!("-{n}") };
        let file = path.with_file_name(format!("{stem}-{}{again}.{extension}", handle.hex())).to_string_lossy().into_owned();
        match super::exchange::write_file_new(cmd, &file, bytes) {
            Ok(()) => return Ok(file),
            Err(e) if e.to_string().contains(crate::FILE_EXISTS) => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

#[allow(clippy::too_many_arguments)]
fn execute_print_write(
    s: &mut Session,
    format: print3d::Format,
    handles: &[Handle],
    unit_choice: StlUnitChoice,
    options: &print3d::Options,
    path_str: &str,
    cmd: &'static str,
    no_overwrite: bool,
    dry_run: bool,
) -> Result<Value> {
    let job = print3d::job(s.doc()?, handles, options, &NEVER, cmd)?;
    let mut meta = job.report(options);
    let outputs = job.files(format, cmd)?;
    let total: usize = outputs.iter().map(|(_, bytes)| bytes.len()).sum();
    let mut files = Vec::new();
    if !dry_run {
        if job.mode == print3d::Mode::Separate && outputs.len() > 1 {
            for (handle, bytes) in &outputs {
                files.push(write_piece(cmd, path_str, format.extension(), *handle, bytes)?);
            }
        } else if let Some((_, bytes)) = outputs.first() {
            if no_overwrite {
                super::exchange::write_file_new(cmd, path_str, bytes)?;
            } else {
                super::exchange::write_file(cmd, path_str, bytes)?;
            }
        }
        if unit_choice.save_in_doc {
            s.doc_mut()?.header.set_i64("INSUNITS", unit_choice.info.code);
        }
    }
    if let Some(m) = meta.as_object_mut() {
        if files.is_empty() && !dry_run {
            m.insert("path".into(), json!(path_str));
        } else if !files.is_empty() {
            m.insert("files".into(), json!(files));
        }
        m.insert("bytes".into(), json!(total));
        m.insert("dry_run".into(), json!(dry_run));
        m.insert("unit_saved".into(), json!(unit_choice.save_in_doc && !dry_run));
    }
    Ok(meta)
}

fn run_print_command(s: &mut Session, p: &Value, format: print3d::Format, cmd: &'static str, allow_selection: bool) -> Result<Value> {
    let dry_run = p.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    let path_str = p.get("path").and_then(Value::as_str).filter(|t| !t.trim().is_empty());
    let path_str = match path_str {
        Some(path) => path,
        None if dry_run => "",
        None => return Err(bad(cmd, "`path` is required")),
    };
    let (handles, skipped) = collect_stl_handles(s, p, cmd, allow_selection && p.get("all").and_then(Value::as_bool) == Some(true))?;
    let unit_choice = resolve_stl_unit(s.doc()?, p, cmd)?;
    let options = print3d::options(p, unit_choice.info, cmd)?;
    let no_overwrite = p.get("no_overwrite").and_then(Value::as_bool).unwrap_or(false);
    let mut out = execute_print_write(s, format, &handles, unit_choice, &options, path_str, cmd, no_overwrite, dry_run)?;
    if let Some(m) = out.as_object_mut() {
        m.insert("skipped_non_solids".into(), json!(skipped));
    }
    Ok(out)
}

/// The unit a check reads the drawing in: the one asked for, else the drawing's; `None` when
/// neither says.
fn check_unit(doc: &Drawing, p: &Value, cmd: &'static str) -> Result<Option<InsUnitInfo>> {
    let asked = p.get("unit").is_some_and(|u| !u.is_null());
    if !asked && crate::units::insunits_info(doc.header.i64("INSUNITS", 0)).is_none() {
        return Ok(None);
    }
    Ok(Some(resolve_stl_unit(doc, p, cmd)?.info))
}

/// The printer the parameters name, else the user's; `"printer": null` checks without one.
fn check_printer(s: &Session, p: &Value, cmd: &'static str) -> Result<Option<print3d::Printer>> {
    match p.get("printer") {
        None => Ok(s.settings.printer.clone()),
        Some(Value::Null) => Ok(None),
        Some(v) => print3d::Printer::from_json(v).map(Some).map_err(|e| bad(cmd, e)),
    }
}

/// The work of a check: run it anywhere; setting the flag ends it with an error.
pub type CheckWork = Box<dyn FnOnce(&AtomicBool) -> Result<Value> + Send>;

/// Prepare `printcheck` with `params`, so that a window can run it on another thread.
pub fn check_work(s: &Session, params: &Value) -> Result<CheckWork> {
    const CMD: &str = "printcheck";
    let all = params.get("handles").is_none_or(Value::is_null);
    let (handles, skipped) = collect_stl_handles(s, params, CMD, all)?;
    let unit = check_unit(s.doc()?, params, CMD)?;
    let printer = check_printer(s, params, CMD)?;
    let doc = std::sync::Arc::clone(&s.state()?.doc);
    Ok(Box::new(move |cancel| {
        let mut report = print3d::check(&doc, &handles, unit, printer.as_ref(), cancel, CMD)?;
        if let Some(m) = report.as_object_mut() {
            m.insert("skipped_non_solids".into(), json!(skipped));
        }
        Ok(report)
    }))
}

fn run_printcheck(s: &mut Session, p: &Value) -> Result<Value> {
    check_work(s, p)?(&NEVER)
}

fn run_printer(s: &mut Session, p: &Value) -> Result<Value> {
    if p.get("clear").and_then(Value::as_bool) == Some(true) {
        s.settings.printer = None;
    } else if p.as_object().is_some_and(|o| !o.is_empty()) {
        s.settings.printer = Some(print3d::Printer::from_json(p).map_err(|e| bad("printer", e))?);
    }
    Ok(json!({ "printer": s.settings.printer }))
}

/// For exports run on the command's own thread, which nothing interrupts.
static NEVER: AtomicBool = AtomicBool::new(false);

/// What an export would write, worked out without touching the session so that a window can do it
/// on another thread: the report, and the bytes ready to be saved.
pub struct PrintPreview {
    /// The reply a dry run of the command gives.
    pub report: Value,
    extension: &'static str,
    separate: bool,
    files: Vec<(Handle, Vec<u8>)>,
}

impl PrintPreview {
    /// Save a single file as `stem` in `dir`, numbered rather than replacing one there.
    pub fn write_new(&self, dir: &std::path::Path, stem: &str) -> Result<String> {
        const CMD: &str = "export for 3D printing";
        let (_, bytes) = self.files.first().filter(|_| !self.separate || self.files.len() == 1).ok_or_else(|| bad(CMD, "nothing to write"))?;
        let mut last = bad(CMD, "could not name the file");
        for n in 1..=MAX_PIECE_NAMES {
            let again = if n == 1 { String::new() } else { format!("-{n}") };
            let file = dir.join(format!("{stem}{again}.{}", self.extension)).to_string_lossy().into_owned();
            match super::exchange::write_file_new(CMD, &file, bytes) {
                Ok(()) => return Ok(file),
                Err(e) if e.to_string().contains(crate::FILE_EXISTS) => last = e,
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }

    /// Save the files next to (or as) `path`; returns the paths written. Separate pieces never
    /// replace a file; a single one does, as the save dialog that chose it asked.
    pub fn write(&self, path: &str) -> Result<Vec<String>> {
        const CMD: &str = "export for 3D printing";
        if self.separate && self.files.len() > 1 {
            return self.files.iter().map(|(handle, bytes)| write_piece(CMD, path, self.extension, *handle, bytes)).collect();
        }
        let (_, bytes) = self.files.first().ok_or_else(|| bad(CMD, "nothing to write"))?;
        super::exchange::write_file(CMD, path, bytes)?;
        Ok(vec![path.to_string()])
    }
}

/// The work of a preview: run it anywhere; setting the flag ends it with an error.
pub type PrintWork = Box<dyn FnOnce(&AtomicBool) -> Result<PrintPreview> + Send>;

/// Prepare a preview of `3mfout` (or `stlout` with `stl`) with `params`, whose `mode` applies only
/// if some solids meet.
pub fn print_work(s: &Session, params: &Value, stl: bool) -> Result<PrintWork> {
    let (format, cmd) = if stl { (print3d::Format::Stl, "stlout") } else { (print3d::Format::ThreeMf, "3mfout") };
    let (handles, _) = collect_stl_handles(s, params, cmd, true)?;
    let unit = resolve_stl_unit(s.doc()?, params, cmd)?.info;
    let mut options = print3d::options(params, unit, cmd)?;
    options.mode_if_meeting = options.mode.take();
    let doc = std::sync::Arc::clone(&s.state()?.doc);
    Ok(Box::new(move |cancel| {
        let job = print3d::job(&doc, &handles, &options, cancel, cmd)?;
        let files = job.files(format, cmd)?;
        let mut report = job.report(&options);
        if let Some(m) = report.as_object_mut() {
            m.insert("bytes".into(), json!(files.iter().map(|(_, b)| b.len()).sum::<usize>()));
        }
        Ok(PrintPreview { report, extension: format.extension(), separate: job.mode == print3d::Mode::Separate, files })
    }))
}

fn run_stlout(s: &mut Session, p: &Value) -> Result<Value> {
    run_print_command(s, p, print3d::Format::Stl, "stlout", true)
}

fn run_export_stl(s: &mut Session, p: &Value) -> Result<Value> {
    run_print_command(s, p, print3d::Format::Stl, "export.stl", false)
}

fn run_3mfout(s: &mut Session, p: &Value) -> Result<Value> {
    run_print_command(s, p, print3d::Format::ThreeMf, "3mfout", true)
}

fn run_export_3mf(s: &mut Session, p: &Value) -> Result<Value> {
    run_print_command(s, p, print3d::Format::ThreeMf, "export.3mf", false)
}

// ---------------- 3D Boolean Operations ----------------

struct BooleanParams {
    target: Handle,
    /// Solids combined with the target one after another; at least one, all distinct.
    tools: Vec<Handle>,
    delete_operands: bool,
    oversized: bool,
}

fn parse_boolean_params(cmd: &str, p: &Value) -> Result<BooleanParams> {
    let mut target = None;
    if let Some(v) = p.get("target") {
        target = Some(parse_handle(v).ok_or_else(|| bad(cmd, "invalid `target` handle"))?);
    }
    if let Some(v) = p.get("from") {
        let from_h = parse_handle(v).ok_or_else(|| bad(cmd, "invalid `from` handle"))?;
        if let Some(t) = target {
            if t != from_h {
                return Err(bad(cmd, "conflicting `target` and `from` operand handles"));
            }
        } else {
            target = Some(from_h);
        }
    }

    let mut tool = None;
    let mut more_tools = Vec::new();
    if let Some(v) = p.get("tool") {
        tool = Some(parse_handle(v).ok_or_else(|| bad(cmd, "invalid `tool` handle"))?);
    }
    if let Some(v) = p.get("tools").or_else(|| p.get("remove")) {
        let tools_h = if let Some(arr) = v.as_array() {
            let mut listed = Vec::with_capacity(arr.len());
            for v in arr {
                listed.push(parse_handle(v).ok_or_else(|| bad(cmd, "invalid handle in `tools` array"))?);
            }
            let Some((first, rest)) = listed.split_first() else {
                return Err(bad(cmd, "`tools` array cannot be empty"));
            };
            more_tools.extend_from_slice(rest);
            *first
        } else {
            parse_handle(v).ok_or_else(|| bad(cmd, "invalid `tool` handle"))?
        };

        if let Some(t) = tool {
            if t != tools_h {
                return Err(bad(cmd, "conflicting `tool` and `tools` operand handles"));
            }
        } else {
            tool = Some(tools_h);
        }
    }

    if let Some(v) = p.get("handles") {
        if let Some(arr) = v.as_array() {
            if arr.len() < 2 {
                let hint = match cmd {
                    "solid.union" => " Pass at least a target and one tool, e.g. `handles: [A, B, C]` to union three solids in one call.",
                    "solid.subtract" => " Pass a target and at least one tool, e.g. `handles: [T, H1, H2]`.",
                    "solid.intersect" => " Pass at least a target and one tool, e.g. `handles: [A, B, C]`.",
                    _ => " For multiple operands use the `tools` array or the legacy boolean command.",
                };
                return Err(bad(cmd, format!("`handles` array must contain at least 2 solid handles (target and at least one tool).{hint}")));
            }
            // `handles: [target, tool1, tool2, ...]` — N >= 2: the first handle is the target,
            // the rest are additional tools combined in one call.
            let h0 = parse_handle(&arr[0]).ok_or_else(|| bad(cmd, "invalid target handle in `handles`"))?;
            if let Some(t) = target {
                if t != h0 {
                    return Err(bad(cmd, "conflicting target handle specified in `target` and `handles`"));
                }
            } else {
                target = Some(h0);
            }
            for (i, v) in arr[1..].iter().enumerate() {
                let h = parse_handle(v).ok_or_else(|| bad(cmd, "invalid tool handle in `handles`"))?;
                if i == 0 {
                    if let Some(t) = tool {
                        if t != h {
                            return Err(bad(cmd, "conflicting tool handle specified in `tool` and `handles`"));
                        }
                        // Matches the `tool`/`tools` operand already given: keep it, don't re-add.
                    } else {
                        tool = Some(h);
                    }
                } else {
                    more_tools.push(h);
                }
            }
        } else {
            return Err(bad(cmd, "`handles` parameter must be an array"));
        }
    }

    let target = target.ok_or_else(|| bad(cmd, "missing `target` operand handle (or `handles` array)"))?;
    let tool = tool.ok_or_else(|| bad(cmd, "missing `tool` operand handle (or `handles` array)"))?;

    let mut tools = vec![tool];
    tools.append(&mut more_tools);
    if tools.contains(&target) || tools.iter().enumerate().any(|(i, h)| tools[..i].contains(h)) {
        return Err(bad(cmd, "target and tool must be distinct entities"));
    }

    let delete_operands = p.get("delete_operands").and_then(Value::as_bool).unwrap_or(false);

    let oversized_opt = p.get("oversized").and_then(Value::as_bool);
    let oversize_through_opt = p.get("oversize_through").and_then(Value::as_bool);
    let oversized = match (oversized_opt, oversize_through_opt) {
        (Some(a), Some(b)) if a != b => {
            return Err(bad(cmd, "conflicting values for `oversized` and `oversize_through`"));
        }
        (Some(a), _) => a,
        (None, Some(b)) => b,
        (None, None) => false,
    };

    Ok(BooleanParams { target, tools, delete_operands, oversized })
}

fn merge_recipes_for_boolean(cmd: &str, target_recipe: &Recipe, tool_recipe: &Recipe, kind: BooleanKind, oversized: bool) -> Result<Recipe> {
    if target_recipe.features.is_empty() {
        return Err(bad(cmd, "target solid recipe contains no features"));
    }
    if tool_recipe.features.is_empty() {
        return Err(bad(cmd, "tool solid recipe contains no features"));
    }

    let target_last_id = target_recipe.features.last().map(|f| f.id).ok_or_else(|| bad(cmd, "target solid recipe is empty"))?;
    let tool_last_id = tool_recipe.features.last().map(|f| f.id).ok_or_else(|| bad(cmd, "tool solid recipe is empty"))?;

    let mut combined = Recipe::new();
    let mut next_id: u64 = 1;
    let mut target_map = std::collections::HashMap::new();

    for feature in &target_recipe.features {
        let new_id = next_id;
        next_id = next_id.saturating_add(1);
        target_map.insert(feature.id, new_id);

        let remapped_op = match &feature.op {
            FeatureOp::Box { origin, size } => FeatureOp::Box { origin: *origin, size: *size },
            FeatureOp::Cylinder { center, radius, height, axis } => {
                FeatureOp::Cylinder { center: *center, radius: *radius, height: *height, axis: *axis }
            }
            FeatureOp::Sphere { center, radius } => FeatureOp::Sphere { center: *center, radius: *radius },
            FeatureOp::Extrusion { profile, direction } => FeatureOp::Extrusion { profile: profile.clone(), direction: *direction },
            FeatureOp::Translation { target_id, delta } => {
                let mapped_target = target_map
                    .get(target_id)
                    .copied()
                    .ok_or_else(|| bad(cmd, format!("invalid recipe: reference target_id {target_id} not found")))?;
                FeatureOp::Translation { target_id: mapped_target, delta: *delta }
            }
            FeatureOp::Rotation { target_id, origin, axis, angle } => {
                let mapped_target = target_map
                    .get(target_id)
                    .copied()
                    .ok_or_else(|| bad(cmd, format!("invalid recipe: reference target_id {target_id} not found")))?;
                FeatureOp::Rotation { target_id: mapped_target, origin: *origin, axis: *axis, angle: *angle }
            }
            FeatureOp::Scale { target_id, origin, factor } => {
                let mapped_target = target_map
                    .get(target_id)
                    .copied()
                    .ok_or_else(|| bad(cmd, format!("invalid recipe: reference target_id {target_id} not found")))?;
                FeatureOp::Scale { target_id: mapped_target, origin: *origin, factor: *factor }
            }
            FeatureOp::Mirror { target_id, origin, normal } => {
                let mapped_target = target_map
                    .get(target_id)
                    .copied()
                    .ok_or_else(|| bad(cmd, format!("invalid recipe: reference target_id {target_id} not found")))?;
                FeatureOp::Mirror { target_id: mapped_target, origin: *origin, normal: *normal }
            }
            FeatureOp::Boolean { kind, target_id, tool_id, oversized } => {
                let mapped_target = target_map
                    .get(target_id)
                    .copied()
                    .ok_or_else(|| bad(cmd, format!("invalid recipe: reference target_id {target_id} not found")))?;
                let mapped_tool =
                    target_map.get(tool_id).copied().ok_or_else(|| bad(cmd, format!("invalid recipe: reference tool_id {tool_id} not found")))?;
                FeatureOp::Boolean { kind: *kind, target_id: mapped_target, tool_id: mapped_tool, oversized: *oversized }
            }
        };
        combined.add_feature(new_id, remapped_op);
    }

    let final_target_id = target_map.get(&target_last_id).copied().ok_or_else(|| bad(cmd, "failed to map target feature id"))?;

    let mut tool_map = std::collections::HashMap::new();

    for feature in &tool_recipe.features {
        let new_id = next_id;
        next_id = next_id.saturating_add(1);
        tool_map.insert(feature.id, new_id);

        let remapped_op = match &feature.op {
            FeatureOp::Box { origin, size } => FeatureOp::Box { origin: *origin, size: *size },
            FeatureOp::Cylinder { center, radius, height, axis } => {
                FeatureOp::Cylinder { center: *center, radius: *radius, height: *height, axis: *axis }
            }
            FeatureOp::Sphere { center, radius } => FeatureOp::Sphere { center: *center, radius: *radius },
            FeatureOp::Extrusion { profile, direction } => FeatureOp::Extrusion { profile: profile.clone(), direction: *direction },
            FeatureOp::Translation { target_id, delta } => {
                let mapped_target =
                    tool_map.get(target_id).copied().ok_or_else(|| bad(cmd, format!("invalid recipe: reference target_id {target_id} not found")))?;
                FeatureOp::Translation { target_id: mapped_target, delta: *delta }
            }
            FeatureOp::Rotation { target_id, origin, axis, angle } => {
                let mapped_target =
                    tool_map.get(target_id).copied().ok_or_else(|| bad(cmd, format!("invalid recipe: reference target_id {target_id} not found")))?;
                FeatureOp::Rotation { target_id: mapped_target, origin: *origin, axis: *axis, angle: *angle }
            }
            FeatureOp::Scale { target_id, origin, factor } => {
                let mapped_target =
                    tool_map.get(target_id).copied().ok_or_else(|| bad(cmd, format!("invalid recipe: reference target_id {target_id} not found")))?;
                FeatureOp::Scale { target_id: mapped_target, origin: *origin, factor: *factor }
            }
            FeatureOp::Mirror { target_id, origin, normal } => {
                let mapped_target =
                    tool_map.get(target_id).copied().ok_or_else(|| bad(cmd, format!("invalid recipe: reference target_id {target_id} not found")))?;
                FeatureOp::Mirror { target_id: mapped_target, origin: *origin, normal: *normal }
            }
            FeatureOp::Boolean { kind, target_id, tool_id, oversized } => {
                let mapped_target =
                    tool_map.get(target_id).copied().ok_or_else(|| bad(cmd, format!("invalid recipe: reference target_id {target_id} not found")))?;
                let mapped_tool =
                    tool_map.get(tool_id).copied().ok_or_else(|| bad(cmd, format!("invalid recipe: reference tool_id {tool_id} not found")))?;
                FeatureOp::Boolean { kind: *kind, target_id: mapped_target, tool_id: mapped_tool, oversized: *oversized }
            }
        };
        combined.add_feature(new_id, remapped_op);
    }

    let final_tool_id = tool_map.get(&tool_last_id).copied().ok_or_else(|| bad(cmd, "failed to map tool feature id"))?;

    let boolean_id = next_id;
    combined.add_feature(boolean_id, FeatureOp::Boolean { kind, target_id: final_target_id, tool_id: final_tool_id, oversized });

    Ok(combined)
}

fn boolean_recipe(s: &Session, params: &BooleanParams, cmd: &'static str, kind: BooleanKind) -> Result<Recipe> {
    let mut recipe = solid_recipe(s, cmd, params.target)?.clone();
    for tool in &params.tools {
        recipe = merge_recipes_for_boolean(cmd, &recipe, solid_recipe(s, cmd, *tool)?, kind, params.oversized)?;
    }
    if params.delete_operands {
        let operands: Vec<Handle> = std::iter::once(params.target).chain(params.tools.iter().copied()).collect();
        ensure_unlocked(s.doc()?, &operands, cmd)?;
    }
    Ok(recipe)
}

/// Refuse to go on when a command is about to delete an object on a locked layer.
fn ensure_unlocked(doc: &Drawing, handles: &[Handle], cmd: &str) -> Result<()> {
    for h in handles {
        if doc.entity(*h).and_then(|e| doc.layer(&e.common.layer)).is_some_and(|l| l.locked) {
            return Err(bad(cmd, format!("entity {} is on a locked layer and cannot be deleted", h.hex())));
        }
    }
    Ok(())
}

fn evaluate_boolean(cmd: &'static str, recipe: Recipe) -> Result<(Solid3d, Option<SolidMetrics>)> {
    let evaluated = kernel::evaluate(&recipe).map_err(|e| bad(cmd, format!("boolean evaluation failed: {e}")))?;
    if evaluated.is_empty() {
        return Err(bad(cmd, "boolean operation produced an empty solid (no common volume)"));
    }
    let kernel_metrics = SolidMetrics::from_kernel(&evaluated);
    if let Ok(mesh) = evaluated.display_mesh(0.02) {
        let metrics = kernel_metrics.unwrap_or_else(|| SolidMetrics::from_parts(&mesh, evaluated.boundaries));
        return Ok((Solid3d::with_faces(recipe, metrics.bbox, mesh.to_face3d_mesh()), Some(metrics)));
    }
    let bbox = evaluated.bbox;
    let faces = evaluated.faces(0.05).map_err(|e| bad(cmd, e.to_string()))?;
    Ok((Solid3d::with_faces(recipe, bbox, faces), kernel_metrics))
}

fn run_boolean_op(s: &mut Session, p: &Value, cmd: &'static str, kind: BooleanKind) -> Result<Value> {
    let params = parse_boolean_params(cmd, p)?;
    let recipe = boolean_recipe(s, &params, cmd, kind)?;
    let (solid, metrics) = evaluate_boolean(cmd, recipe)?;
    apply_boolean(s, params, cmd, solid, metrics)
}

fn apply_boolean(s: &mut Session, params: BooleanParams, cmd: &'static str, solid: Solid3d, metrics: Option<SolidMetrics>) -> Result<Value> {
    let bbox = solid.bbox;
    let cache = metrics.map(|metrics| (solid.recipe.clone(), metrics));

    // Snapshot document before modifying to guarantee complete atomicity on any mutation failure
    let doc_backup = s.state()?.doc.clone();

    let handle = match s.add_entity(EntityKind::Solid3d(solid)) {
        Ok(h) => h,
        Err(e) => {
            s.state_mut()?.doc = doc_backup.clone();
            return Err(e);
        }
    };

    if params.delete_operands {
        let doc = s.doc_mut()?;
        let mut removed = doc.remove_entity(params.target).is_some();
        for tool in &params.tools {
            removed &= doc.remove_entity(*tool).is_some();
        }
        if !removed {
            // Revert changes if operand deletion failed
            s.state_mut()?.doc = doc_backup;
            return Err(bad(cmd, "failed to remove operand entities cleanly; document restored"));
        }
    }

    if let Some((recipe, metrics)) = cache {
        remember_metrics(s, recipe, metrics);
    }
    let mut resp = json!({
        "status": "ok",
        "handle": handle.hex(),
        "bbox": bbox_to_json(&bbox),
        "target": params.target.hex(),
        "tool": params.tools.first().map(|h| h.hex()),
        "tools": params.tools.iter().map(|h| h.hex()).collect::<Vec<_>>(),
    });
    if params.delete_operands {
        resp["deleted"] = std::iter::once(&params.target).chain(&params.tools).map(|h| h.hex()).collect();
    }

    Ok(resp)
}

/// One boolean over any number of solids, as UNION, SUBTRACT and INTERSECT ask for it: every
/// tool goes into one calculation per target, and the operands are replaced by the results.
pub(crate) struct BooleanPlan {
    kind: BooleanKind,
    cmd: &'static str,
    jobs: Vec<(Handle, Recipe)>,
    tools: Vec<Handle>,
}

pub(crate) struct EvaluatedPlan {
    kind: BooleanKind,
    cmd: &'static str,
    done: Vec<(Handle, Solid3d, Option<SolidMetrics>)>,
    tools: Vec<Handle>,
}

pub(crate) fn plan_boolean(s: &Session, kind: BooleanKind, targets: &[Handle], tools: &[Handle]) -> Result<BooleanPlan> {
    let cmd = match kind {
        BooleanKind::Union => "solid.union",
        BooleanKind::Difference => "solid.subtract",
        BooleanKind::Intersection => "solid.intersect",
    };
    s.programmatic_command(cmd)?;
    let mut seen = std::collections::HashSet::new();
    let tools: Vec<Handle> = tools.iter().copied().filter(|h| seen.insert(*h)).collect();
    if targets.iter().any(|t| seen.contains(t)) {
        return Err(bad(cmd, "a solid can't be combined with itself"));
    }
    let mut jobs = Vec::new();
    for target in targets {
        if !seen.insert(*target) {
            continue;
        }
        let params = BooleanParams { target: *target, tools: tools.clone(), delete_operands: true, oversized: false };
        jobs.push((*target, boolean_recipe(s, &params, cmd, kind)?));
    }
    Ok(BooleanPlan { kind, cmd, jobs, tools })
}

impl BooleanPlan {
    pub(crate) fn evaluate(self) -> Result<EvaluatedPlan> {
        let mut done = Vec::new();
        for (target, recipe) in self.jobs {
            let (solid, metrics) = evaluate_boolean(self.cmd, recipe)?;
            done.push((target, solid, metrics));
        }
        Ok(EvaluatedPlan { kind: self.kind, cmd: self.cmd, done, tools: self.tools })
    }
}

impl EvaluatedPlan {
    pub(crate) fn apply(self, s: &mut Session) -> Result<Value> {
        let backup = s.state()?.doc.clone();
        let mut results = Vec::new();
        let mut cache = Vec::new();
        let mut operands = self.tools;
        for (target, solid, metrics) in self.done {
            operands.push(target);
            if let Some(metrics) = metrics {
                cache.push((solid.recipe.clone(), metrics));
            }
            match s.add_entity(EntityKind::Solid3d(solid)) {
                Ok(h) => results.push(h.hex()),
                Err(e) => {
                    s.state_mut()?.doc = backup;
                    return Err(e);
                }
            }
        }
        let doc = s.doc_mut()?;
        // Each is removed, even after one that was already gone.
        let missing = operands.iter().filter(|h| doc.remove_entity(**h).is_none()).count();
        if missing > 0 {
            s.state_mut()?.doc = backup;
            return Err(bad(self.cmd, "failed to remove operand entities cleanly; document restored"));
        }
        for (recipe, metrics) in cache {
            remember_metrics(s, recipe, metrics);
        }
        let first = results.first().cloned().unwrap_or_default();
        Ok(match self.kind {
            BooleanKind::Difference => json!({ "handle": first, "handles": results, "message": "" }),
            _ => json!({ "handle": first, "message": "" }),
        })
    }
}

/// A solid calculation whose inputs are captured on the session thread and whose result is
/// committed through the normal command transaction on that same thread.
pub type SolidWork = Box<dyn FnOnce() -> Result<SolidCommit> + Send>;
pub type SolidCommit = Box<dyn FnOnce(&mut Session) -> Result<Value> + Send>;

/// Return background work for the boolean commands. `query.metrics` has [`pending_metrics`].
pub fn background_work(s: &Session, id: &str, p: &Value) -> Result<Option<SolidWork>> {
    // An unknown or disabled command is reported by the ordinary dispatch.
    let Ok(spec) = s.programmatic_command(id) else { return Ok(None) };
    let cmd = spec.id;
    let combined = match cmd {
        "union" | "subtract" | "intersect" => match crate::cmd::inquiry::solid_operands(s, cmd, p)? {
            Some(operands) => Some(operands),
            // Regions, or operands the command itself will refuse.
            None => return Ok(None),
        },
        "solid.union" | "solid.subtract" | "solid.intersect" => None,
        _ => return Ok(None),
    };
    let state = s.state()?;
    let uid = state.uid;
    let space = s.space();
    let drawing = state.doc.clone();

    let check_context = move |s: &Session| -> Result<()> {
        let state = s.state()?;
        if uid != state.uid || space != s.space() || !std::sync::Arc::ptr_eq(&drawing, &state.doc) {
            return Err(bad(cmd, "drawing changed during calculation; no result applied"));
        }
        Ok(())
    };

    let work: SolidWork = if let Some((kind, targets, tools)) = combined {
        let plan = plan_boolean(s, kind, &targets, &tools)?;
        Box::new(move || {
            let evaluated = plan.evaluate()?;
            Ok(Box::new(move |s| {
                check_context(s)?;
                let spec = s.programmatic_command(cmd)?;
                s.execute_command(spec, |s| evaluated.apply(s))
            }))
        })
    } else {
        let kind = match cmd {
            "solid.union" => BooleanKind::Union,
            "solid.subtract" => BooleanKind::Difference,
            _ => BooleanKind::Intersection,
        };
        let params = parse_boolean_params(cmd, p)?;
        let recipe = boolean_recipe(s, &params, cmd, kind)?;
        Box::new(move || {
            let (solid, metrics) = evaluate_boolean(cmd, recipe)?;
            Ok(Box::new(move |s| {
                check_context(s)?;
                let spec = s.programmatic_command(cmd)?;
                s.execute_command(spec, |s| apply_boolean(s, params, cmd, solid, metrics))
            }))
        })
    };
    Ok(Some(work))
}

fn run_union(s: &mut Session, p: &Value) -> Result<Value> {
    run_boolean_op(s, p, "solid.union", BooleanKind::Union)
}

fn run_subtract(s: &mut Session, p: &Value) -> Result<Value> {
    run_boolean_op(s, p, "solid.subtract", BooleanKind::Difference)
}

fn run_intersect(s: &mut Session, p: &Value) -> Result<Value> {
    run_boolean_op(s, p, "solid.intersect", BooleanKind::Intersection)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CylStage {
    #[default]
    Center,
    Radius,
    HeightOrAxis,
    AxisEndpoint,
}

#[derive(Default)]
pub struct CylinderM {
    stage: CylStage,
    center: Option<Vec3>,
    radius: Option<f64>,
    diameter_mode: bool,
}

impl Interactive for CylinderM {
    fn name(&self) -> &'static str {
        "CYLINDER"
    }

    fn prompt(&self, _s: &Session) -> Prompt {
        match self.stage {
            CylStage::Center => {
                Prompt::new("Specify center point of base or [3P/2P/Ttr/Elliptical]:", Accept::POINT).kw(&["3P", "2P", "Ttr", "Elliptical"])
            }
            CylStage::Radius => {
                if self.diameter_mode {
                    Prompt::new("Specify diameter of base:", Accept::POINT_OR_NUMBER)
                } else {
                    Prompt::new("Specify base radius or [Diameter]:", Accept::POINT_OR_NUMBER).kw(&["Diameter"])
                }
            }
            CylStage::HeightOrAxis => {
                Prompt::new("Specify height or [2Point/Axis endpoint]:", Accept::POINT_OR_NUMBER).kw(&["2Point", "Axis endpoint"])
            }
            CylStage::AxisEndpoint => Prompt::new("Specify axis endpoint:", Accept::POINT),
        }
    }

    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        match self.stage {
            CylStage::Center => {
                let pt = match i {
                    Input::Point3(p3) => p3,
                    Input::Point(p) => s.drawing_plane().embed(p, s.effective_drawing_plane_offset()),
                    Input::Cancel => return Ok(Step::Done),
                    _ => return Ok(Step::Continue),
                };
                self.center = Some(pt);
                self.stage = CylStage::Radius;
                Ok(Step::Continue)
            }
            CylStage::Radius => match i {
                Input::Keyword(k) if !self.diameter_mode && k.trim().eq_ignore_ascii_case("Diameter") => {
                    self.diameter_mode = true;
                    Ok(Step::Continue)
                }
                Input::Text(t) => {
                    let upper = t.trim().to_ascii_uppercase();
                    if !self.diameter_mode && (upper == "D" || upper == "DIAMETER") {
                        self.diameter_mode = true;
                        return Ok(Step::Continue);
                    }
                    let v = crate::units::parse_distance(&t).ok_or_else(|| crate::EngineError::Other("Requires a distance.".into()))?;
                    let r = if self.diameter_mode { v * 0.5 } else { v };
                    if r <= 0.0 || !r.is_finite() {
                        return Err(crate::EngineError::Other("Radius must be positive and nonzero.".into()));
                    }
                    self.radius = Some(r);
                    self.diameter_mode = false;
                    self.stage = CylStage::HeightOrAxis;
                    Ok(Step::Continue)
                }
                Input::Point3(p3) => {
                    let center = self.center.unwrap_or(Vec3::ZERO);
                    let d = (p3 - center).len();
                    let r = if self.diameter_mode { d * 0.5 } else { d };
                    if r <= 1e-9 || !r.is_finite() {
                        return Err(crate::EngineError::Other("Radius must be positive and nonzero.".into()));
                    }
                    self.radius = Some(r);
                    self.diameter_mode = false;
                    self.stage = CylStage::HeightOrAxis;
                    Ok(Step::Continue)
                }
                Input::Point(p) => {
                    let center = self.center.unwrap_or(Vec3::ZERO);
                    let p3 = s.drawing_plane().embed(p, s.effective_drawing_plane_offset());
                    let d = (p3 - center).len();
                    let r = if self.diameter_mode { d * 0.5 } else { d };
                    if r <= 1e-9 || !r.is_finite() {
                        return Err(crate::EngineError::Other("Radius must be positive and nonzero.".into()));
                    }
                    self.radius = Some(r);
                    self.diameter_mode = false;
                    self.stage = CylStage::HeightOrAxis;
                    Ok(Step::Continue)
                }
                Input::Cancel => Ok(Step::Done),
                _ => Ok(Step::Continue),
            },
            CylStage::HeightOrAxis => match i {
                Input::Keyword(k) => {
                    let upper = k.trim().to_ascii_uppercase();
                    if upper == "A" || upper == "_A" || upper.starts_with("AXIS") {
                        self.stage = CylStage::AxisEndpoint;
                        Ok(Step::Continue)
                    } else {
                        Err(crate::EngineError::Other("Invalid option keyword.".into()))
                    }
                }
                Input::Text(t) => {
                    let upper = t.trim().to_ascii_uppercase();
                    if upper == "A" || upper == "_A" || upper.starts_with("AXIS") {
                        self.stage = CylStage::AxisEndpoint;
                        return Ok(Step::Continue);
                    }
                    let h = crate::units::parse_distance(&t).ok_or_else(|| crate::EngineError::Other("Requires a distance.".into()))?;
                    if h.abs() <= 1e-9 || !h.is_finite() {
                        return Err(crate::EngineError::Other("Height must be nonzero.".into()));
                    }
                    let center = self.center.unwrap_or(Vec3::ZERO);
                    let radius = self.radius.unwrap_or(1.0);
                    let height = h.abs();
                    let ucs_z = s.ucs().z_axis;
                    let axis = if h >= 0.0 { ucs_z } else { -ucs_z };
                    create_and_add_cylinder(s, center, radius, height, axis)?;
                    Ok(Step::Done)
                }
                Input::Point3(p3) => {
                    let center = self.center.unwrap_or(Vec3::ZERO);
                    let h = (p3 - center).len();
                    if h <= 1e-9 || !h.is_finite() {
                        return Err(crate::EngineError::Other("Height must be nonzero.".into()));
                    }
                    let radius = self.radius.unwrap_or(1.0);
                    let axis = (p3 - center).normalized();
                    create_and_add_cylinder(s, center, radius, h, axis)?;
                    Ok(Step::Done)
                }
                Input::Point(p) => {
                    let center = self.center.unwrap_or(Vec3::ZERO);
                    let p3 = s.drawing_plane().embed(p, s.effective_drawing_plane_offset());
                    let h = (p3 - center).len();
                    if h <= 1e-9 || !h.is_finite() {
                        return Err(crate::EngineError::Other("Height must be nonzero.".into()));
                    }
                    let radius = self.radius.unwrap_or(1.0);
                    let axis = (p3 - center).normalized();
                    create_and_add_cylinder(s, center, radius, h, axis)?;
                    Ok(Step::Done)
                }
                Input::Cancel => Ok(Step::Done),
                _ => Ok(Step::Continue),
            },
            CylStage::AxisEndpoint => match i {
                Input::Point3(p3) => {
                    let center = self.center.unwrap_or(Vec3::ZERO);
                    let delta = p3 - center;
                    let len = delta.len();
                    if len <= 1e-9 || !len.is_finite() {
                        return Err(crate::EngineError::Other("Axis endpoint cannot coincide with the base center.".into()));
                    }
                    let radius = self.radius.unwrap_or(1.0);
                    let axis = delta.normalized();
                    create_and_add_cylinder(s, center, radius, len, axis)?;
                    Ok(Step::Done)
                }
                Input::Point(p) => {
                    let center = self.center.unwrap_or(Vec3::ZERO);
                    let p3 = s.drawing_plane().embed(p, s.effective_drawing_plane_offset());
                    let delta = p3 - center;
                    let len = delta.len();
                    if len <= 1e-9 || !len.is_finite() {
                        return Err(crate::EngineError::Other("Axis endpoint cannot coincide with the base center.".into()));
                    }
                    let radius = self.radius.unwrap_or(1.0);
                    let axis = delta.normalized();
                    create_and_add_cylinder(s, center, radius, len, axis)?;
                    Ok(Step::Done)
                }
                Input::Cancel => Ok(Step::Done),
                _ => Ok(Step::Continue),
            },
        }
    }

    fn preview(&self, _s: &Session, _c: Vec2) -> Vec<EntityKind> {
        Vec::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExtrudeStage {
    Select,
    HeightOrDirection,
    DirectionStart,
    DirectionEnd,
}

struct ExtrudeM {
    cmd_name: &'static str,
    cmd_id: &'static str,
    sel: SelectPhase,
    stage: ExtrudeStage,
    profiles: Vec<Handle>,
    ref_point: Vec3,
    ref_normal: Vec3,
    dir_start: Option<Vec3>,
}

impl ExtrudeM {
    fn new(cmd_name: &'static str) -> Self {
        let cmd_id = if cmd_name == "DMEXTRUDE" { "dmextrude" } else { "extrude" };
        ExtrudeM {
            cmd_name,
            cmd_id,
            sel: SelectPhase::default(),
            stage: ExtrudeStage::Select,
            profiles: Vec::new(),
            ref_point: Vec3::ZERO,
            ref_normal: Vec3::Z,
            dir_start: None,
        }
    }

    fn accept_profiles(&mut self, s: &mut Session, raw: Vec<Handle>) -> Result<()> {
        let doc = s.doc()?;
        let mut valid = Vec::new();
        let mut skipped = 0usize;
        for h in raw {
            if let Some(e) = doc.entity(h) {
                match &e.kind {
                    EntityKind::LwPolyline(_) | EntityKind::Polyline3d(_) | EntityKind::Circle(_) | EntityKind::Region(_) => {
                        if !valid.contains(&h) {
                            valid.push(h);
                        }
                    }
                    _ => skipped = skipped.saturating_add(1),
                }
            }
        }
        if skipped > 0 {
            s.echo(format!("{skipped} non-extrudable object(s) ignored."));
        }
        let Some(&first_h) = valid.first() else {
            return Err(crate::EngineError::Other("Select one or more closed planar profiles (polyline, circle, or region) to extrude.".into()));
        };
        let first_profile = extract_extrude_profile(s, first_h, self.cmd_id)?;
        for &h in valid.iter().skip(1) {
            let _ = extract_extrude_profile(s, h, self.cmd_id)?;
        }
        self.ref_point = first_profile.reference_point();
        self.ref_normal = first_profile.plane_normal();
        self.profiles = valid;
        self.stage = ExtrudeStage::HeightOrDirection;
        Ok(())
    }
}

impl Interactive for ExtrudeM {
    fn name(&self) -> &'static str {
        self.cmd_name
    }

    fn begin(&mut self, s: &mut Session) -> Result<Step> {
        self.sel = SelectPhase::begin(s);
        if self.sel.done {
            let hs = std::mem::take(&mut self.sel.picked);
            if hs.is_empty() {
                return Ok(Step::Done);
            }
            self.accept_profiles(s, hs)?;
        }
        Ok(Step::Continue)
    }

    fn prompt(&self, _s: &Session) -> Prompt {
        match self.stage {
            ExtrudeStage::Select => self.sel.prompt(),
            ExtrudeStage::HeightOrDirection => Prompt::new("Specify height of extrusion or [Direction]:", Accept::POINT_OR_NUMBER).kw(&["Direction"]),
            ExtrudeStage::DirectionStart => Prompt::new("Specify start point of direction:", Accept::POINT),
            ExtrudeStage::DirectionEnd => Prompt::new("Specify end point of direction:", Accept::POINT),
        }
    }

    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        match self.stage {
            ExtrudeStage::Select => match self.sel.feed(s, &i)? {
                SelOutcome::More => Ok(Step::Continue),
                SelOutcome::Empty => Ok(Step::Done),
                SelOutcome::Done(hs) => {
                    self.accept_profiles(s, hs)?;
                    Ok(Step::Continue)
                }
            },
            ExtrudeStage::HeightOrDirection => match i {
                Input::Cancel => Ok(Step::Done),
                Input::Keyword(k) => {
                    if k.trim().eq_ignore_ascii_case("Direction") || k.trim().eq_ignore_ascii_case("D") {
                        self.stage = ExtrudeStage::DirectionStart;
                        Ok(Step::Continue)
                    } else {
                        Err(crate::EngineError::Other(format!("Option `{}` is not supported; specify exact height or Direction.", k.trim())))
                    }
                }
                Input::Text(t) => {
                    let upper = t.trim().to_ascii_uppercase();
                    if upper == "D" || upper == "DIRECTION" {
                        self.stage = ExtrudeStage::DirectionStart;
                        return Ok(Step::Continue);
                    }
                    let h = crate::units::parse_distance(&t).ok_or_else(|| crate::EngineError::Other("Requires a distance.".into()))?;
                    if !h.is_finite() || h.abs() <= 1e-9 {
                        return Err(crate::EngineError::Other("Extrusion height must be finite and non-zero.".into()));
                    }
                    let res = extrude_handles_atomic(s, &self.profiles, DirectionSpec::Height(h), false, self.cmd_id)?;
                    if let Some(h) = res.get("handle").and_then(Value::as_str) {
                        s.echo(format!("Extruded {} solid(s) (first handle {h}).", self.profiles.len()));
                    }
                    s.set_selection(Vec::new());
                    Ok(Step::Done)
                }
                Input::Point3(p3) => {
                    let proj = (p3 - self.ref_point).dot(self.ref_normal);
                    let h = if proj.abs() > 1e-6 { proj } else { (p3 - self.ref_point).len() };
                    if !h.is_finite() || h.abs() <= 1e-9 {
                        return Err(crate::EngineError::Other("Extrusion height must be non-zero.".into()));
                    }
                    extrude_handles_atomic(s, &self.profiles, DirectionSpec::Height(h), false, self.cmd_id)?;
                    s.set_selection(Vec::new());
                    Ok(Step::Done)
                }
                Input::Point(p) => {
                    let p3 = s.drawing_plane().embed(p, s.effective_drawing_plane_offset());
                    let proj = (p3 - self.ref_point).dot(self.ref_normal);
                    let h = if proj.abs() > 1e-6 { proj } else { (p3 - self.ref_point).len() };
                    if !h.is_finite() || h.abs() <= 1e-9 {
                        return Err(crate::EngineError::Other("Extrusion height must be non-zero.".into()));
                    }
                    extrude_handles_atomic(s, &self.profiles, DirectionSpec::Height(h), false, self.cmd_id)?;
                    s.set_selection(Vec::new());
                    Ok(Step::Done)
                }
                _ => Ok(Step::Continue),
            },
            ExtrudeStage::DirectionStart => match i {
                Input::Cancel => Ok(Step::Done),
                Input::Point3(p3) => {
                    self.dir_start = Some(p3);
                    self.stage = ExtrudeStage::DirectionEnd;
                    Ok(Step::Continue)
                }
                Input::Point(p) => {
                    self.dir_start = Some(s.drawing_plane().embed(p, s.effective_drawing_plane_offset()));
                    self.stage = ExtrudeStage::DirectionEnd;
                    Ok(Step::Continue)
                }
                _ => Ok(Step::Continue),
            },
            ExtrudeStage::DirectionEnd => match i {
                Input::Cancel => Ok(Step::Done),
                Input::Point3(p3) => {
                    let start = self.dir_start.unwrap_or(Vec3::ZERO);
                    let dir = p3 - start;
                    extrude_handles_atomic(s, &self.profiles, DirectionSpec::Vector(dir), false, self.cmd_id)?;
                    s.set_selection(Vec::new());
                    Ok(Step::Done)
                }
                Input::Point(p) => {
                    let start = self.dir_start.unwrap_or(Vec3::ZERO);
                    let p3 = s.drawing_plane().embed(p, s.effective_drawing_plane_offset());
                    let dir = p3 - start;
                    extrude_handles_atomic(s, &self.profiles, DirectionSpec::Vector(dir), false, self.cmd_id)?;
                    s.set_selection(Vec::new());
                    Ok(Step::Done)
                }
                _ => Ok(Step::Continue),
            },
        }
    }

    fn preview(&self, _s: &Session, _c: Vec2) -> Vec<EntityKind> {
        Vec::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StlStage {
    Select,
    AskUnit,
    AskSaveUnit,
    AskMode,
    Path,
}

struct StlOutM {
    sel: SelectPhase,
    stage: StlStage,
    solids: Vec<Handle>,
    chosen_unit: Option<InsUnitInfo>,
    save_unit: bool,
    mode: Option<print3d::Mode>,
    format: print3d::Format,
}

impl StlOutM {
    fn new(format: print3d::Format) -> Self {
        StlOutM { format, sel: SelectPhase::default(), stage: StlStage::Select, solids: Vec::new(), chosen_unit: None, save_unit: false, mode: None }
    }

    fn accept_solids(&mut self, s: &mut Session, raw: Vec<Handle>) -> Result<()> {
        let (solids, skipped, insunits) = {
            let doc = s.doc()?;
            let mut solids = Vec::new();
            let mut skipped = 0usize;
            for h in raw {
                match doc.entity(h).map(|e| &e.kind) {
                    Some(EntityKind::Solid3d(_)) => {
                        if !solids.contains(&h) {
                            solids.push(h);
                        }
                    }
                    Some(_) => skipped = skipped.saturating_add(1),
                    None => {}
                }
            }
            (solids, skipped, doc.header.i64("INSUNITS", 0))
        };
        if skipped > 0 {
            s.echo(format!("Skipped {skipped} non-solid object(s)."));
        }
        if solids.is_empty() {
            return Err(crate::EngineError::Other("Select at least one valid 3D Solid to export to STL.".into()));
        }
        self.solids = solids;

        if let Some(info) = insunits_info(insunits) {
            self.chosen_unit = Some(info);
            self.ask_mode_or_path(s)?;
        } else {
            s.echo(format!(
                "Drawing units are unset (INSUNITS={insunits} \"{}\"). Choose the drawing unit before exporting STL.",
                insunits_name(insunits)
            ));
            self.stage = StlStage::AskUnit;
        }
        Ok(())
    }

    /// With the unit known: ask what to do if some solids meet, else ask for the file.
    fn ask_mode_or_path(&mut self, s: &mut Session) -> Result<()> {
        let unit = self.chosen_unit.ok_or_else(|| crate::EngineError::Other("Drawing units must be resolved before STL export.".into()))?;
        let parts = print3d::parts(s.doc()?, &self.solids, &NEVER, "stlout")?;
        let meetings = print3d::meetings(&parts, unit, &NEVER, "stlout")?;
        if meetings.is_empty() {
            self.stage = StlStage::Path;
        } else {
            let overlaps = meetings.iter().filter(|m| m.overlapping).count();
            s.echo(format!(
                "{} pair(s) of solids overlap and {} touch. Merge unites them; Separate writes one file each; Together writes them as they are.",
                overlaps,
                meetings.len().saturating_sub(overlaps)
            ));
            self.stage = StlStage::AskMode;
        }
        Ok(())
    }
}

impl Interactive for StlOutM {
    fn name(&self) -> &'static str {
        match self.format {
            print3d::Format::Stl => "STLOUT",
            print3d::Format::ThreeMf => "3MFOUT",
        }
    }

    fn begin(&mut self, s: &mut Session) -> Result<Step> {
        self.sel = SelectPhase::begin(s);
        if self.sel.done {
            let hs = std::mem::take(&mut self.sel.picked);
            if hs.is_empty() {
                return Ok(Step::Done);
            }
            self.accept_solids(s, hs)?;
        }
        Ok(Step::Continue)
    }

    fn prompt(&self, s: &Session) -> Prompt {
        match self.stage {
            StlStage::Select => self.sel.prompt(),
            StlStage::AskUnit => {
                Prompt::new("Drawing units are unset. Specify unit for STL export [Millimeters/Centimeters/Meters/Inches/Feet]:", Accept::TEXT).kw(&[
                    "Millimeters",
                    "Centimeters",
                    "Meters",
                    "Inches",
                    "Feet",
                ])
            }
            StlStage::AskSaveUnit => Prompt::new("Save chosen unit into drawing (INSUNITS)? [Yes/No] <Yes>:", Accept::TEXT).kw(&["Yes", "No"]),
            StlStage::AskMode => Prompt::new("[Merge/Separate/Together] <Merge>:", Accept::TEXT).kw(&["Merge", "Separate", "Together"]),
            StlStage::Path => {
                let title = s.state().map(|st| st.title.clone()).unwrap_or_default();
                let stem = std::path::Path::new(&title)
                    .file_stem()
                    .map(|n| n.to_string_lossy().to_string())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| "Drawing".into());
                let ext = self.format.extension();
                let text = match self.format {
                    print3d::Format::Stl => "Enter binary STL output file path (.stl):",
                    print3d::Format::ThreeMf => "Enter 3MF output file path (.3mf):",
                };
                Prompt::new(text, Accept::TEXT)
                    .picker(crate::prompt::Picker::SaveFile { default_name: format!("{stem}.{ext}"), extension: ext.into() })
            }
        }
    }

    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        match self.stage {
            StlStage::Select => match self.sel.feed(s, &i)? {
                SelOutcome::More => Ok(Step::Continue),
                SelOutcome::Empty => Ok(Step::Done),
                SelOutcome::Done(hs) => {
                    self.accept_solids(s, hs)?;
                    Ok(Step::Continue)
                }
            },
            StlStage::AskUnit => match i {
                Input::Cancel => Ok(Step::Done),
                Input::Text(t) | Input::Keyword(t) => {
                    let info = parse_insunits_choice(&t).ok_or_else(|| {
                        crate::EngineError::Other(
                            "Invalid or unitless choice; enter Millimeters (mm), Centimeters (cm), Meters (m), Inches (in), or Feet (ft).".into(),
                        )
                    })?;
                    self.chosen_unit = Some(info);
                    self.stage = StlStage::AskSaveUnit;
                    Ok(Step::Continue)
                }
                _ => Ok(Step::Continue),
            },
            StlStage::AskSaveUnit => match i {
                Input::Cancel => Ok(Step::Done),
                Input::Enter => {
                    self.save_unit = true;
                    self.ask_mode_or_path(s)?;
                    Ok(Step::Continue)
                }
                Input::Text(t) | Input::Keyword(t) => {
                    let ans = t.trim().to_ascii_lowercase();
                    self.save_unit = match ans.as_str() {
                        "" | "y" | "yes" | "s" | "si" | "sí" => true,
                        "n" | "no" => false,
                        _ => return Err(crate::EngineError::Other("Please answer Yes or No.".into())),
                    };
                    self.ask_mode_or_path(s)?;
                    Ok(Step::Continue)
                }
                _ => Ok(Step::Continue),
            },
            StlStage::AskMode => {
                let answer = match i {
                    Input::Cancel => return Ok(Step::Done),
                    Input::Enter => "merge".to_string(),
                    Input::Text(t) | Input::Keyword(t) => t,
                    _ => return Ok(Step::Continue),
                };
                let mode = print3d::Mode::parse(if answer.trim().is_empty() { "merge" } else { &answer })
                    .ok_or_else(|| crate::EngineError::Other("Please answer Merge, Separate or Together.".into()))?;
                self.mode = Some(mode);
                self.stage = StlStage::Path;
                Ok(Step::Continue)
            }
            StlStage::Path => match i {
                Input::Cancel => Ok(Step::Done),
                Input::Text(raw_path) => {
                    let path_str = raw_path.trim().trim_matches('"');
                    if path_str.is_empty() {
                        return Err(crate::EngineError::Other("STL file path cannot be empty.".into()));
                    }
                    let unit =
                        self.chosen_unit.ok_or_else(|| crate::EngineError::Other("Drawing units must be resolved before STL export.".into()))?;
                    let mut options = print3d::options(&json!({}), unit, "stlout")?;
                    options.mode = self.mode;
                    let out = execute_print_write(
                        s,
                        self.format,
                        &self.solids,
                        StlUnitChoice { info: unit, save_in_doc: self.save_unit },
                        &options,
                        path_str,
                        "stlout",
                        false,
                        false,
                    )?;
                    let tris = out["triangles_count"].as_u64().unwrap_or(0);
                    s.echo(format!(
                        "Exported {} solid(s) ({tris} triangles) in millimeters (source: {}) to {path_str}",
                        self.solids.len(),
                        unit.name
                    ));
                    Ok(Step::Done)
                }
                _ => Ok(Step::Continue),
            },
        }
    }

    fn preview(&self, _s: &Session, _c: Vec2) -> Vec<EntityKind> {
        Vec::new()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SphStage {
    #[default]
    Center,
    Radius,
}

#[derive(Default)]
pub struct SphereM {
    stage: SphStage,
    center: Option<Vec3>,
}

impl Interactive for SphereM {
    fn name(&self) -> &'static str {
        "SPHERE"
    }

    fn prompt(&self, _s: &Session) -> Prompt {
        match self.stage {
            SphStage::Center => Prompt::new("Specify center point or [3P/2P/Ttr]:", Accept::POINT).kw(&["3P", "2P", "Ttr"]),
            SphStage::Radius => Prompt::new("Specify radius or [Diameter]:", Accept::POINT_OR_NUMBER).kw(&["Diameter"]),
        }
    }

    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        match self.stage {
            SphStage::Center => {
                let pt = match i {
                    Input::Point3(p3) => p3,
                    Input::Point(p) => s.drawing_plane().embed(p, s.effective_drawing_plane_offset()),
                    Input::Cancel => return Ok(Step::Done),
                    _ => return Ok(Step::Continue),
                };
                self.center = Some(pt);
                self.stage = SphStage::Radius;
                Ok(Step::Continue)
            }
            SphStage::Radius => match i {
                Input::Text(t) => {
                    let r = crate::units::parse_distance(&t).ok_or_else(|| crate::EngineError::Other("Requires a distance.".into()))?;
                    if r <= 0.0 || !r.is_finite() {
                        return Err(crate::EngineError::Other("Radius must be positive and nonzero.".into()));
                    }
                    create_and_add_sphere(s, self.center.unwrap_or(Vec3::ZERO), r)?;
                    Ok(Step::Done)
                }
                Input::Point3(p3) => {
                    let center = self.center.unwrap_or(Vec3::ZERO);
                    let r = (p3 - center).len();
                    if r <= 1e-9 || !r.is_finite() {
                        return Err(crate::EngineError::Other("Radius must be positive and nonzero.".into()));
                    }
                    create_and_add_sphere(s, center, r)?;
                    Ok(Step::Done)
                }
                Input::Point(p) => {
                    let center = self.center.unwrap_or(Vec3::ZERO);
                    let p3 = s.drawing_plane().embed(p, s.effective_drawing_plane_offset());
                    let r = (p3 - center).len();
                    if r <= 1e-9 || !r.is_finite() {
                        return Err(crate::EngineError::Other("Radius must be positive and nonzero.".into()));
                    }
                    create_and_add_sphere(s, center, r)?;
                    Ok(Step::Done)
                }
                Input::Cancel => Ok(Step::Done),
                _ => Ok(Step::Continue),
            },
        }
    }

    fn preview(&self, _s: &Session, _c: Vec2) -> Vec<EntityKind> {
        Vec::new()
    }
}
