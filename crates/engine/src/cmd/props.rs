//! Properties: per-object property edits, current properties, MATCHPROP, linetypes, units, RENAME.

mod matchprop;
mod rename;

pub use matchprop::MatchProps;

use cadcraft_color::Color;
use cadcraft_doc::{EntityKind, Lineweight, Transparency};
use cadcraft_geom::Vec3;
use serde_json::{Map, Value, json};

use super::*;
use crate::{Accept, Input, Interactive, Prompt, Result, Session, Step};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("properties", "Properties", run_get).menu(&["Modify", "Properties"]).alias(&["pr", "props", "ch"]).params("{handles?, offset?, limit? (500), includeMesh?: bool (a solid's mesh and recipe; default false)} → properties of the selection, paged by size").noundo(),
        CommandSpec::new("properties.set", "Set Properties", run_set).params("{handles?, layer?, color?, linetype?, lineweight?, ltscale?, thickness?, transparency?: \"ByLayer\" | \"ByBlock\" | 0..90, visible?, name? (object name for the 3D model browser; empty clears it), <geometry fields: radius, center, start, end, text, height, rotation…>; dimensions: textOverride, dimStyle, textHeight, arrowSize, dimScale, precision (per-dimension overrides); mleaders: arrowSize (per-entity arrowhead size)}"),
        CommandSpec::new("matchprop", "Match Properties", matchprop::run_matchprop)
            .menu(&["Modify", "Match Properties"])
            .alias(&["ma", "painter"])
            .params("{source, targets?: [hex] (default: selection), properties?: [name] | {name: bool} (default: all; names: color, layer, linetype, ltscale, lineweight, transparency, thickness, plotStyle, dimension, text, hatch, polyline, viewport, table, multileader)} → {changed}")
            .interactive(|_| Ok(Box::new(matchprop::MatchPropM::new()))),
        CommandSpec::new("color", "Color...", run_color).menu(&["Format", "Color..."]).alias(&["col", "colour"]).params("{color: \"ByLayer\" | \"red\" | 1..255 | \"r,g,b\"}"),
        CommandSpec::new("linetype", "Linetype...", run_linetype).menu(&["Format", "Linetype..."]).alias(&["lt", "ltype"]).params("{current?: name, load?: name | \"*\" (with a file: comma-separated names, wildcards), file?: path to a .lin file | text?: its contents, reload?: bool}"),
        CommandSpec::new("hatch.patterns", "Hatch Patterns", super::hatch::run_patterns)
            .params("{file?: path to a .pat file | text?: its contents, clear?: bool} → {standard, user, added, warnings} (HATCH also takes patternFile | patternText)")
            .enabled(always)
            .noundo(),
        CommandSpec::new("-linetype", "Linetype", run_linetype).params("{current?, load?, file? | text?, reload?} (as LINETYPE)").interactive(|_| Ok(Box::new(linfile::DashLinetype::new()))),
        CommandSpec::new("lweight", "Lineweight...", run_lweight).menu(&["Format", "Lineweight..."]).alias(&["lw", "lineweight"]).params("{lineweight: mm | ByLayer}"),
        CommandSpec::new("ltscale", "Linetype Scale", run_ltscale).alias(&["lts"]).params("{scale}").interactive(|_| Ok(Box::new(LtscaleM))),
        CommandSpec::new("units", "Units...", run_units).menu(&["Format", "Units..."]).alias(&["un"]).params("{lunits?: 1..5, luprec?: 0..8, aunits?: 0..4, auprec?: 0..8, insunits?}"),
        CommandSpec::new("limits", "Drawing Limits", run_limits).menu(&["Format", "Drawing Limits"]).params("{min: [x,y], max: [x,y]}"),
        CommandSpec::new("style", "Text Style...", run_style)
            .menu(&["Format", "Text Style..."])
            .alias(&["st", "-style"])
            .params("{name, font?, bigFont?, height?, widthFactor?, oblique? (degrees), backwards?, upsideDown?, vertical?, annotative?, current?} → styles")
            .interactive(|s| Ok(Box::new(StyleM::new(s)))),
        CommandSpec::new("style.list", "List Text Styles", run_style_list).params("{} → text styles").noundo(),
        CommandSpec::new("style.rename", "Rename Text Style", run_style_rename).params("{from, to}"),
        CommandSpec::new("style.delete", "Delete Text Style", run_style_delete).params("{name} (not Standard, the current style or one in use)"),
        CommandSpec::new("style.current", "Set Current Text Style", run_style_current).params("{name}"),
        CommandSpec::new("dimstyle", "Dimension Style...", run_dimstyle)
            .menu(&["Format", "Dimension Style..."])
            .alias(&["d", "dst", "ddim"])
            .params("{name, current?, <style fields or DIM* variables, e.g. arrowSize / DIMASZ, DIMTSZ, DIMBLK, DIMTAD, DIMLUNIT…>} → styles"),
        CommandSpec::new("dimstyle.dimension", "Dimension Style...", run_dimstyle).menu(&["Dimension", "Dimension Style..."]).params("same as `dimstyle`"),
        CommandSpec::new("dimstyle.list", "List Dimension Styles", run_dimstyle_list).params("{name?} → styles (with all variables for `name`)").noundo(),
        CommandSpec::new("dimstyle.rename", "Rename Dimension Style", run_dimstyle_rename).params("{from, to}"),
        CommandSpec::new("dimstyle.delete", "Delete Dimension Style", run_dimstyle_delete).params("{name} (not Standard, the current style or one in use)"),
        CommandSpec::new("dimstyle.current", "Set Current Dimension Style", run_dimstyle_current).params("{name}"),
        CommandSpec::new("dimstyle.override", "Dimension Style Override", dim_override)
            .params("{handles?, <style fields or DIM* variables: values>, clear?: bool} (per-dimension overrides)"),
        CommandSpec::new("tablestyle", "Table Style...", run_tablestyle)
            .menu(&["Format", "Table Style..."])
            .alias(&["ts"])
            .params("{name, textHeight?, margin?, title?, header?, current?, cellStyle?: {name, …} (see tablestyle.cellstyle)} → styles"),
        CommandSpec::new("mleaderstyle", "Multileader Style...", run_mleaderstyle)
            .menu(&["Format", "Multileader Style..."])
            .alias(&["mls"])
            .params("{name, arrowSize?, textHeight?, landingGap?, dogleg?, textStyle?, annotative?, current?} → styles"),
        CommandSpec::new("ddptype", "Point Style...", run_ptype)
            .menu(&["Format", "Point Style..."])
            .alias(&["ptype"])
            .params("{pdmode, pdsize}"),
        CommandSpec::new("rename", "Rename...", run_rename)
            .menu(&["Format", "Rename..."])
            .alias(&["ren", "-rename"])
            .params("{table: layer|linetype|style|dimstyle|block|mleaderstyle|tablestyle|view|ucs, from, to}")
            .interactive(|_| Ok(Box::new(rename::RenameM::default()))),
    ]
}

pub(super) fn entity_props(d: &cadcraft_doc::Drawing, e: &cadcraft_doc::Entity) -> Value {
    entity_props_with(d, e, true)
}

fn entity_props_with(d: &cadcraft_doc::Drawing, e: &cadcraft_doc::Entity, include_mesh: bool) -> Value {
    let mut v = json!({
        "handle": e.handle.hex(),
        "type": e.kind.type_name(),
        "layer": e.common.layer,
        "color": e.common.color.name(),
        "linetype": e.common.linetype,
        "lineweight": e.common.lineweight.name(),
        "ltscale": e.common.ltscale,
        "transparency": transparency_value(e.common.transparency),
        "thickness": e.common.thickness,
        "extrusion": [e.common.extrusion.x, e.common.extrusion.y, e.common.extrusion.z],
        "visible": e.common.visible,
        "name": e.common.name,
    });
    if cadcraft_doc::can_be_annotative(&e.kind)
        && let Some(o) = v.as_object_mut()
    {
        o.insert("annotative".into(), json!(cadcraft_doc::is_annotative(e)));
        o.insert("annotativeScales".into(), json!(e.common.anno_scales.iter().map(|s| s.name.clone()).collect::<Vec<_>>()));
    }
    let geo = reply_geometry(d, e, include_mesh);
    if let (Some(o), Some(g)) = (v.as_object_mut(), geo.as_object()) {
        o.insert("geometry".into(), Value::Object(g.clone()));
        let b = cadcraft_doc::entity_bounds(d, e, 0);
        if !b.is_empty() {
            o.insert("bounds".into(), json!([[b.min.x, b.min.y], [b.max.x, b.max.y]]));
        }
        match &e.kind {
            EntityKind::Line(l) => {
                o.insert("length".into(), json!(l.a.dist(l.b)));
                o.insert("angle".into(), json!(l.a.xy().angle_to(l.b.xy()).to_degrees()));
            }
            EntityKind::Circle(c) => {
                o.insert("diameter".into(), json!(c.radius * 2.0));
                o.insert("circumference".into(), json!(c.radius * cadcraft_geom::TAU));
                o.insert("area".into(), json!(c.radius * c.radius * cadcraft_geom::PI));
            }
            EntityKind::Arc(a) => {
                o.insert("arcLength".into(), json!(a.radius * cadcraft_geom::ccw_sweep(a.start, a.end)));
                o.insert("totalAngle".into(), json!(cadcraft_geom::ccw_sweep(a.start, a.end).to_degrees()));
            }
            EntityKind::Ellipse(el) => {
                let major_r = el.major.len();
                let minor_r = major_r * el.ratio;
                o.insert("majorRadius".into(), json!(major_r));
                o.insert("minorRadius".into(), json!(minor_r));
                if (el.end - el.start).abs() >= cadcraft_geom::TAU - 1e-9 {
                    o.insert("area".into(), json!(cadcraft_geom::PI * major_r * minor_r));
                }
            }
            EntityKind::LwPolyline(p) => {
                let pl = cadcraft_geom::Polyline { vertices: p.vertices.clone(), closed: p.closed };
                o.insert("elevation".into(), json!(p.elevation));
                o.insert("length".into(), json!(pl.len()));
                if p.closed {
                    o.insert("area".into(), json!(pl.area().abs()));
                }
            }
            EntityKind::Polyline3d(p) => {
                let path = p.path_3d();
                let length: f64 = path.windows(2).map(|w| w[0].dist(w[1])).sum();
                o.insert("length".into(), json!(length));
            }
            EntityKind::Spline(s) => {
                o.insert("elevation".into(), json!(s.elevation));
            }
            _ => {}
        }
    }
    v
}

fn run_get(s: &mut Session, p: &Value) -> Result<Value> {
    let hs = targets(s, p)?;
    let d = s.doc()?;
    if hs.is_empty() {
        let h = &d.header;
        let (ml_name, ml_style) = d.effective_mleader_style();
        let ml_arrow = ml_style.arrow_size;
        return Ok(json!({
            "selection": "No selection",
            "color": Color::from_aci(h.i64("CECOLOR", 256) as i16).name(),
            "layer": h.str("CLAYER", "0"),
            "linetype": h.str("CELTYPE", "ByLayer"),
            "linetypeScale": h.f64("CELTSCALE", 1.0),
            "lineweight": Lineweight::from_dxf(h.i64("CELWEIGHT", -1) as i16).name(),
            "textStyle": h.str("TEXTSTYLE", "Standard"),
            "dimStyle": h.str("DIMSTYLE", "Standard"),
            "mleaderStyle": ml_name,
            "mleaderArrowSize": ml_arrow,
            "textHeight": h.f64("TEXTSIZE", 0.2),
        }));
    }
    let include_mesh = bool_or(p, "includeMesh", false);
    let (offset, limit) = reply::page_of(p, 500);
    let found: Vec<_> = hs.iter().filter_map(|h| d.entity(*h)).collect();
    let page = reply::fill(found.iter().skip(offset).map(|e| entity_props_with(d, e, include_mesh)), limit, &["geometry"]);
    let mut out = Map::new();
    out.insert("count".into(), json!(found.len()));
    reply::insert_page(&mut out, "objects", page, offset, found.len());
    Ok(Value::Object(out))
}

/// [`entity_geometry`] as replies send it: a solid's mesh and recipe only with `include_mesh`
/// (they run to megabytes), else their sizes.
pub(super) fn reply_geometry(d: &cadcraft_doc::Drawing, e: &cadcraft_doc::Entity, include_mesh: bool) -> Value {
    match &e.kind {
        EntityKind::Solid3d(s) if !include_mesh => json!({
            "type": "solid3d",
            "bbox": s.bbox,
            "status": s.status,
            "features": s.recipe.features.len(),
            "faces": s.faces.len(),
        }),
        _ => entity_geometry(d, e),
    }
}

pub(super) fn entity_geometry(d: &cadcraft_doc::Drawing, e: &cadcraft_doc::Entity) -> Value {
    let mut geometry = serde_json::to_value(&e.kind).unwrap_or(Value::Null);
    if let EntityKind::Dimension(dim) = &e.kind
        && let Some(fields) = geometry.as_object_mut()
    {
        fields.insert("measurement".into(), json!(cadcraft_render::dimension_in(d, dim).measurement));
    }
    geometry
}

pub(super) fn parse_color(v: &Value) -> Option<Color> {
    v.as_str().and_then(Color::parse).or_else(|| v.as_i64().and_then(|i| i16::try_from(i).ok()).map(Color::from_aci))
}

/// A transparency as JSON, in the form `properties.set` takes: "ByLayer", "ByBlock" or a percentage.
pub(super) fn transparency_value(t: Transparency) -> Value {
    match t {
        Transparency::Percent(p) => json!(p),
        other => json!(other.name()),
    }
}

/// "ByLayer", "ByBlock" or a percentage 0..=90 (a number, or a string such as "50" or "50%").
fn parse_transparency(v: &Value) -> Option<Transparency> {
    let pct = match v.as_str() {
        Some(s) if s.trim().eq_ignore_ascii_case("bylayer") => return Some(Transparency::ByLayer),
        Some(s) if s.trim().eq_ignore_ascii_case("byblock") => return Some(Transparency::ByBlock),
        Some(s) => s.trim().trim_end_matches('%').trim_end().parse::<f64>().ok()?,
        None => v.as_f64()?,
    };
    (pct.is_finite() && (0.0..=90.0).contains(&pct)).then(|| Transparency::Percent(pct.round() as u8))
}

fn set_xy(p: &mut Vec3, v: &Value) {
    if let Some(q) = point_value(v) {
        p.x = q.x;
        p.y = q.y;
    }
}

fn run_set(s: &mut Session, p: &Value) -> Result<Value> {
    let hs = targets(s, p)?;
    if hs.is_empty() {
        return Err(bad("properties.set", "nothing selected"));
    }
    let color = p.get("color").map(|c| parse_color(c).ok_or_else(|| bad("properties.set", "bad colour"))).transpose()?;
    let transparency = p
        .get("transparency")
        .map(|v| parse_transparency(v).ok_or_else(|| bad("properties.set", "transparency must be ByLayer, ByBlock or a percentage from 0 to 90")))
        .transpose()?;
    let thickness = p
        .get("thickness")
        .map(|v| v.as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad("properties.set", "thickness must be a finite number")))
        .transpose()?;
    let lw = p.get("lineweight").map(|v| super::layer::parse_lw(v).ok_or_else(|| bad("properties.set", "bad lineweight"))).transpose()?;
    // The object name for the 3D model browser: a non-empty trimmed string names the object; an
    // empty string clears the name. Bounded so a hostile or pasted value cannot bloat the file.
    let name = p
        .get("name")
        .map(|v| {
            let raw = v.as_str().ok_or_else(|| bad("properties.set", "name must be a string"))?;
            let trimmed = raw.trim();
            if trimmed.chars().count() > 128 {
                return Err(bad("properties.set", "name must be at most 128 characters"));
            }
            Ok((!trimmed.is_empty()).then(|| trimmed.to_string()))
        })
        .transpose()?;
    let dim_over = dim_overrides(p)?;
    let (linetype, dim_style) = {
        let d = s.doc()?;
        // Validate every target against its original layer before mutating the document.
        // A mixed selection is rejected as a unit so changing the layer cannot bypass its lock,
        // and rejecting before `doc_mut()` leaves `is_dirty()`, `revision`, and Undo/Redo intact.
        if hs.iter().any(|h| d.entity(*h).and_then(|e| d.layer(&e.common.layer)).is_some_and(|l| l.locked)) {
            return Err(crate::EngineError::Other("The object is on a locked layer.".into()));
        }
        // An explicit object linetype must be ByLayer, ByBlock or a loaded definition (as `linetype current` requires).
        let linetype = str_param(p, "linetype")
            .map(|n| {
                if n.eq_ignore_ascii_case("ByLayer") || n.eq_ignore_ascii_case("ByBlock") {
                    Ok(n.to_string())
                } else {
                    d.linetype(n).map(|t| t.name.clone()).ok_or_else(|| bad("properties.set", format!("linetype `{n}` is not loaded")))
                }
            })
            .transpose()?;
        let dim_style = str_param(p, "dimStyle")
            .map(|n| d.dim_style(n).map(|st| st.name.clone()).ok_or_else(|| bad("properties.set", format!("dimension style `{n}` not found"))))
            .transpose()?;
        if let Some(arrow) = p.get("arrowSize").filter(|v| !v.is_null())
            && hs.iter().any(|h| d.entity(*h).is_some_and(|e| matches!(e.kind, EntityKind::MLeader(_))))
            && !arrow.as_f64().is_some_and(|x| x.is_finite() && x > 0.0)
        {
            return Err(bad("properties.set", "`arrowSize` must be a positive finite number"));
        }
        (linetype, dim_style)
    };
    let d = s.doc_mut()?;
    if let Some(l) = str_param(p, "layer") {
        d.ensure_layer(l);
    }
    let anno_scale = d.current_anno_scale();
    for h in &hs {
        d.modify_entity(*h, |e| {
            // Annotative: Yes supports the current annotation scale; No drops every scale.
            if let Some(a) = p.get("annotative").and_then(Value::as_bool) {
                cadcraft_doc::set_annotative(e, a, &anno_scale);
            }
            if let Some(l) = str_param(p, "layer") {
                e.common.layer = l.to_string();
            }
            if let Some(c) = color {
                e.common.color = c;
            }
            if let Some(lt) = &linetype {
                e.common.linetype.clone_from(lt);
            }
            if let Some(w) = lw {
                e.common.lineweight = w;
            }
            if let Some(x) = p.get("ltscale").and_then(Value::as_f64).filter(|x| *x > 0.0) {
                e.common.ltscale = x;
            }
            if let Some(t) = transparency {
                e.common.transparency = t;
            }
            if let Some(th) = thickness {
                e.common.thickness = th;
            }
            if let Some(v) = p.get("visible").and_then(Value::as_bool) {
                e.common.visible = v;
            }
            if let Some(n) = &name {
                e.common.name.clone_from(n);
            }
            let num = |k: &str| p.get(k).and_then(Value::as_f64).filter(|v| v.is_finite());
            match &mut e.kind {
                EntityKind::Line(l) => {
                    if let Some(v) = p.get("start") {
                        set_xy(&mut l.a, v);
                    }
                    if let Some(v) = p.get("end") {
                        set_xy(&mut l.b, v);
                    }
                    // Length / angle keep the start point and move the end point.
                    let (a, b) = (l.a.xy(), l.b.xy());
                    let len = num("length").filter(|x| *x > 0.0 && *x < 1e15).unwrap_or_else(|| a.dist(b));
                    let ang = num("angle").map(f64::to_radians).unwrap_or_else(|| a.angle_to(b));
                    if num("length").is_some() || num("angle").is_some() {
                        let e = cadcraft_geom::Vec2::polar(a, len, ang);
                        if e.is_finite() {
                            l.b.x = e.x;
                            l.b.y = e.y;
                        }
                    }
                }
                EntityKind::Circle(c) => {
                    if let Some(v) = p.get("center") {
                        set_xy(&mut c.center, v);
                    }
                    if let Some(r) = num("radius").filter(|r| *r > 0.0) {
                        c.radius = r;
                    }
                    if let Some(dm) = num("diameter").filter(|r| *r > 0.0) {
                        c.radius = dm / 2.0;
                    }
                    if let Some(cf) = num("circumference").filter(|x| *x > 0.0) {
                        c.radius = cf / cadcraft_geom::TAU;
                    }
                    if let Some(a) = num("area").filter(|x| *x > 0.0) {
                        c.radius = (a / cadcraft_geom::PI).sqrt();
                    }
                }
                EntityKind::Arc(a) => {
                    if let Some(v) = p.get("center") {
                        set_xy(&mut a.center, v);
                    }
                    if let Some(r) = num("radius").filter(|r| *r > 0.0) {
                        a.radius = r;
                    }
                    if let Some(x) = num("startAngle") {
                        a.start = cadcraft_geom::norm_angle(x.to_radians());
                    }
                    if let Some(x) = num("endAngle") {
                        a.end = cadcraft_geom::norm_angle(x.to_radians());
                    }
                }
                EntityKind::Text(t) => {
                    if let Some(v) = str_param(p, "text") {
                        t.value = v.to_string();
                    }
                    if let Some(x) = num("height").filter(|x| *x > 0.0) {
                        t.height = x;
                    }
                    if let Some(x) = num("rotation") {
                        t.rotation = x.to_radians();
                    }
                    if let Some(x) = num("widthFactor").filter(|x| *x > 0.0) {
                        t.width_factor = x;
                    }
                    // The position is the point the text is placed by: moving it moves the text.
                    if let Some(to) = p.get("position").and_then(point_value) {
                        let d = to - t.justify_point();
                        for q in std::iter::once(&mut t.insert).chain(t.align_pt.as_mut()) {
                            q.x += d.x;
                            q.y += d.y;
                        }
                    }
                }
                EntityKind::MText(t) => {
                    if let Some(v) = str_param(p, "text") {
                        t.contents = v.replace('\n', "\\P");
                    }
                    if let Some(x) = num("height").filter(|x| *x > 0.0) {
                        t.height = x;
                    }
                    if let Some(x) = num("width").filter(|x| *x >= 0.0) {
                        t.width = x;
                    }
                    if let Some(x) = num("rotation") {
                        t.rotation = x.to_radians();
                    }
                }
                EntityKind::LwPolyline(pl) => {
                    if let Some(x) = num("width").filter(|x| *x >= 0.0) {
                        pl.const_width = x;
                    }
                    if let Some(c) = p.get("closed").and_then(Value::as_bool) {
                        pl.closed = c;
                    }
                }
                EntityKind::Insert(i) => {
                    if let Some(x) = num("rotation") {
                        let turn = x.to_radians() - i.rotation;
                        i.rotation = x.to_radians();
                        // The attached text turns with the reference, around its insertion point (as ROTATE does).
                        let base = i.insert.xy();
                        for a in &mut i.attribs {
                            let t = &mut a.text;
                            for q in std::iter::once(&mut t.insert).chain(t.align_pt.as_mut()) {
                                let r = q.xy().rotate_about(base, turn);
                                q.x = r.x;
                                q.y = r.y;
                            }
                            t.rotation = cadcraft_geom::norm_angle(t.rotation + turn);
                            if let Some(ml) = &mut a.multiline {
                                let r = ml.mtext.insert.xy().rotate_about(base, turn);
                                ml.mtext.insert.x = r.x;
                                ml.mtext.insert.y = r.y;
                                ml.mtext.rotation = cadcraft_geom::norm_angle(ml.mtext.rotation + turn);
                            }
                        }
                    }
                    if let Some(x) = num("scale").filter(|x| *x != 0.0) {
                        // A new positive scale carries the attached attribute text with it, like SCALE about the insertion point.
                        if x > 0.0 && i.scale.x > 0.0 {
                            let m = cadcraft_geom::Mat3::scale_about(i.insert.xy(), x / i.scale.x);
                            for a in &mut i.attribs {
                                let mut k = EntityKind::Text(a.text.clone());
                                k.transform(&m, Vec3::Z);
                                if let EntityKind::Text(t) = k {
                                    a.text = t;
                                }
                                a.transform_multiline(&m);
                            }
                        }
                        i.scale = Vec3::new(x, x, x);
                    }
                }
                EntityKind::Dimension(dm) => {
                    if let Some(v) = str_param(p, "textOverride") {
                        dm.text = v.to_string();
                        dm.block = None;
                    }
                    if let Some(st) = &dim_style {
                        dm.style.clone_from(st);
                        dm.block = None;
                    }
                    if !dim_over.is_empty() {
                        dm.overrides.extend(dim_over.clone());
                        dm.block = None;
                    }
                }
                EntityKind::Hatch(h) => {
                    if let Some(v) = str_param(p, "pattern") {
                        let up = v.to_ascii_uppercase();
                        if !h.pattern.eq_ignore_ascii_case(&up) {
                            if up == "_U" || up == "USER" {
                                let spacing = p.get("spacing").and_then(Value::as_f64).filter(|x| x.is_finite() && *x > 0.0).unwrap_or(1.0);
                                let double = bool_or(p, "double", false);
                                let mut lines = vec![cadcraft_doc::library::PatternLine {
                                    angle: 0.0,
                                    origin: (0.0, 0.0),
                                    delta: (0.0, spacing),
                                    dashes: Vec::new(),
                                }];
                                if double {
                                    lines.push(cadcraft_doc::library::PatternLine {
                                        angle: 90.0,
                                        origin: (0.0, 0.0),
                                        delta: (0.0, spacing),
                                        dashes: Vec::new(),
                                    });
                                }
                                h.pattern_lines = lines;
                            } else {
                                h.pattern_lines = super::hatch::lines_for(&up);
                            }
                            h.pattern = up;
                        }
                        h.solid = h.pattern == "SOLID";
                        if !h.solid {
                            // A named pattern replaces the gradient fill; the renderer draws the gradient first when it is set.
                            h.gradient = None;
                        }
                    }
                    if h.pattern == "_U" || h.pattern == "USER" {
                        if let Some(sp) = p.get("spacing").and_then(Value::as_f64).filter(|x| x.is_finite() && *x > 0.0) {
                            let double = bool_or(p, "double", h.pattern_lines.len() > 1);
                            let mut lines =
                                vec![cadcraft_doc::library::PatternLine { angle: 0.0, origin: (0.0, 0.0), delta: (0.0, sp), dashes: Vec::new() }];
                            if double {
                                lines.push(cadcraft_doc::library::PatternLine {
                                    angle: 90.0,
                                    origin: (0.0, 0.0),
                                    delta: (0.0, sp),
                                    dashes: Vec::new(),
                                });
                            }
                            h.pattern_lines = lines;
                        } else if let Some(dbl) = p.get("double").and_then(Value::as_bool) {
                            let sp = h.pattern_lines.first().map(|pl| pl.delta.1.abs()).filter(|x| *x > 0.0).unwrap_or(1.0);
                            let mut lines =
                                vec![cadcraft_doc::library::PatternLine { angle: 0.0, origin: (0.0, 0.0), delta: (0.0, sp), dashes: Vec::new() }];
                            if dbl {
                                lines.push(cadcraft_doc::library::PatternLine {
                                    angle: 90.0,
                                    origin: (0.0, 0.0),
                                    delta: (0.0, sp),
                                    dashes: Vec::new(),
                                });
                            }
                            h.pattern_lines = lines;
                        }
                    }
                    if let Some(x) = num("scale").filter(|x| *x > 0.0) {
                        h.scale = x;
                    }
                    if let Some(x) = num("angle") {
                        h.angle = x.to_radians();
                    }
                }
                EntityKind::MLeader(m) => {
                    if let Some(x) = num("arrowSize").filter(|x| *x > 0.0) {
                        m.arrow_size = x;
                    }
                }
                _ => {}
            }
        })?;
    }
    Ok(json!({ "changed": hs.len() }))
}

fn run_color(s: &mut Session, p: &Value) -> Result<Value> {
    let c = p.get("color").and_then(parse_color).ok_or_else(|| bad("color", "`color` is required"))?;
    set_current_color(s.doc_mut()?, c);
    ok()
}

/// `setvar CECOLOR`: the same input as the `color` command, stored the same way.
pub(crate) fn set_current_color_value(s: &mut Session, v: &Value) -> Option<()> {
    // An out-of-range index is refused here, where `color` folds it to ByLayer.
    let c = match v {
        Value::String(t) => Color::parse(t),
        Value::Number(n) => n.as_i64().and_then(|i| Color::parse(&i.to_string())),
        _ => None,
    }?;
    set_current_color(s.doc_mut().ok()?, c);
    Some(())
}

/// A true colour keeps its RGB in CECOLOR_RGB (which wins for new objects); any other colour must
/// clear a stale one.
fn set_current_color(d: &mut cadcraft_doc::Drawing, c: Color) {
    match c {
        Color::True(rgb) => {
            d.header.set_i64("CECOLOR", i64::from(cadcraft_color::nearest_aci(rgb)));
            d.header.set_i64("CECOLOR_RGB", i64::from(rgb.to_u32()));
        }
        other => {
            d.header.set_i64("CECOLOR", i64::from(other.to_aci()));
            d.header.vars.remove("CECOLOR_RGB");
        }
    }
}

mod linfile;

fn run_linetype(s: &mut Session, p: &Value) -> Result<Value> {
    if linfile::has_file(p) {
        return linfile::run(s, p);
    }
    let d = s.doc_mut()?;
    if let Some(load) = str_param(p, "load") {
        let lib = cadcraft_doc::library::standard_linetypes_for(d);
        let mut n = 0;
        for lt in lib {
            if (load == "*" || lt.name.eq_ignore_ascii_case(load)) && d.linetype(&lt.name).is_none() {
                d.linetypes.push(lt);
                n += 1;
            }
        }
        if n == 0 && load != "*" && d.linetype(load).is_none() {
            return Err(bad("linetype", format!("linetype `{load}` not found in the library")));
        }
    }
    if let Some(cur) = str_param(p, "current") {
        if !["bylayer", "byblock"].contains(&cur.to_ascii_lowercase().as_str()) && d.linetype(cur).is_none() {
            return Err(bad("linetype", format!("linetype `{cur}` is not loaded")));
        }
        d.header.set_str("CELTYPE", cur);
    }
    Ok(
        json!({ "loaded": d.linetypes.iter().map(|l| json!({"name": l.name, "description": l.description})).collect::<Vec<_>>(), "library": cadcraft_doc::library::standard_linetypes().iter().map(|l| l.name.clone()).collect::<Vec<_>>() }),
    )
}

fn run_lweight(s: &mut Session, p: &Value) -> Result<Value> {
    let v = p.get("lineweight").ok_or_else(|| bad("lweight", "`lineweight` is required"))?;
    let code = match v.as_str().map(str::to_ascii_lowercase).as_deref() {
        Some("bylayer") => -1,
        Some("byblock") => -2,
        Some("default") => -3,
        _ => (v.as_f64().ok_or_else(|| bad("lweight", "bad lineweight"))? * 100.0).round().clamp(0.0, 211.0) as i64,
    };
    s.doc_mut()?.header.set_i64("CELWEIGHT", code);
    ok()
}

fn run_ltscale(s: &mut Session, p: &Value) -> Result<Value> {
    let v = f64_req("ltscale", p, "scale")?;
    if v <= 0.0 {
        return Err(bad("ltscale", "scale must be positive"));
    }
    s.doc_mut()?.header.set_f64("LTSCALE", v);
    Ok(json!({ "message": "Regenerating model." }))
}

/// Typed LTSCALE: "Enter new linetype scale factor <1.0000>:".
struct LtscaleM;

impl Interactive for LtscaleM {
    fn name(&self) -> &'static str {
        "LTSCALE"
    }
    fn prompt(&self, s: &Session) -> Prompt {
        let cur = s.doc().map(|d| d.header.f64("LTSCALE", 1.0)).unwrap_or(1.0);
        Prompt::new("Enter new linetype scale factor", Accept::NUMBER).default(format!("{cur:.4}"))
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        let text = match i {
            Input::Enter | Input::Cancel => return Ok(Step::Done),
            Input::Text(t) => t,
            _ => return Ok(Step::Continue),
        };
        let scale = text.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0);
        match scale.map(|v| run_ltscale(s, &json!({ "scale": v }))) {
            Some(Ok(r)) => {
                if let Some(m) = r.get("message").and_then(Value::as_str) {
                    s.echo(m.to_string());
                }
                Ok(Step::Done)
            }
            _ => {
                s.echo("Requires a positive number.");
                Ok(Step::Continue)
            }
        }
    }
}

fn run_units(s: &mut Session, p: &Value) -> Result<Value> {
    let d = s.doc_mut()?;
    for (k, lo, hi) in [("lunits", 1, 5), ("luprec", 0, 8), ("aunits", 0, 4), ("auprec", 0, 8), ("insunits", 0, 24)] {
        if let Some(v) = p.get(k).and_then(Value::as_i64) {
            d.header.set_i64(&k.to_ascii_uppercase(), v.clamp(lo, hi));
        }
    }
    let h = &d.header;
    Ok(
        json!({ "lunits": h.i64("LUNITS", 2), "luprec": h.i64("LUPREC", 4), "aunits": h.i64("AUNITS", 0), "auprec": h.i64("AUPREC", 0), "insunits": h.i64("INSUNITS", 1) }),
    )
}

fn run_limits(s: &mut Session, p: &Value) -> Result<Value> {
    let a = point_req("limits", p, "min")?;
    let b = point_req("limits", p, "max")?;
    let d = s.doc_mut()?;
    d.header.set("LIMMIN", cadcraft_doc::HVal::Point(a.to3(0.0)));
    d.header.set("LIMMAX", cadcraft_doc::HVal::Point(b.to3(0.0)));
    ok()
}

fn style_json(st: &cadcraft_doc::TextStyle, current: &str) -> Value {
    json!({
        "name": st.name,
        "font": st.font,
        "bigFont": st.big_font,
        "height": st.height,
        "widthFactor": st.width_factor,
        "oblique": st.oblique.to_degrees(),
        "backwards": st.backwards,
        "upsideDown": st.upside_down,
        "vertical": st.vertical,
        "annotative": st.annotative,
        "current": st.name.eq_ignore_ascii_case(current),
        "trueType": cadcraft_fonts::TextFont::resolve(&st.font).is_outline(),
    })
}

fn styles_json(d: &cadcraft_doc::Drawing) -> Value {
    let cur = d.header.str("TEXTSTYLE", "Standard");
    json!({ "current": cur, "styles": d.text_styles.iter().map(|t| style_json(t, &cur)).collect::<Vec<_>>() })
}

fn run_style(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").ok_or_else(|| bad("style", "`name` is required"))?.trim().to_string();
    if name.is_empty() || name.len() > 255 {
        return Err(bad("style", "bad style name"));
    }
    let d = s.doc_mut()?;
    let idx = match d.text_styles.iter().position(|t| t.name.eq_ignore_ascii_case(&name)) {
        Some(i) => i,
        None => {
            d.text_styles.push(cadcraft_doc::TextStyle { name: name.clone(), ..Default::default() });
            d.text_styles.len() - 1
        }
    };
    let num = |k: &str| p.get(k).and_then(Value::as_f64).filter(|v| v.is_finite());
    if let Some(st) = d.text_styles.get_mut(idx) {
        if let Some(f) = str_param(p, "font").map(str::trim).filter(|f| !f.is_empty()) {
            st.font = cadcraft_fonts::canonical_font_name(f).to_string();
        }
        if let Some(f) = str_param(p, "bigFont") {
            st.big_font = f.to_string();
        }
        if let Some(h) = num("height").filter(|h| *h >= 0.0) {
            st.height = h;
        }
        if let Some(w) = num("widthFactor").filter(|w| *w > 0.0 && *w <= 100.0) {
            st.width_factor = w;
        }
        if let Some(o) = num("oblique").filter(|o| o.abs() <= 85.0) {
            st.oblique = o.to_radians();
        }
        for (k, slot) in [
            ("backwards", &mut st.backwards),
            ("upsideDown", &mut st.upside_down),
            ("vertical", &mut st.vertical),
            ("annotative", &mut st.annotative),
        ] {
            if let Some(b) = p.get(k).and_then(Value::as_bool) {
                *slot = b;
            }
        }
    }
    if bool_or(p, "current", true) {
        d.header.set_str("TEXTSTYLE", &name);
    }
    Ok(styles_json(d))
}

fn run_style_list(s: &mut Session, _p: &Value) -> Result<Value> {
    Ok(styles_json(s.doc()?))
}

fn run_style_current(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").ok_or_else(|| bad("style.current", "`name` is required"))?;
    let d = s.doc_mut()?;
    let n = d.text_style(name).map(|t| t.name.clone()).ok_or_else(|| bad("style.current", format!("no text style `{name}`")))?;
    d.header.set_str("TEXTSTYLE", &n);
    ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StyleStep {
    Name,
    Font,
    Height,
    WidthFactor,
    Oblique,
    Backwards,
    UpsideDown,
    Vertical,
}

struct StyleM {
    step: StyleStep,
    name: String,
    font: String,
    height: f64,
    width_factor: f64,
    oblique: f64,
    backwards: bool,
    upside_down: bool,
    vertical: bool,
}

impl StyleM {
    fn new(s: &Session) -> Self {
        let cur = s.doc().map(|d| d.header.str("TEXTSTYLE", "Standard")).unwrap_or_else(|_| "Standard".into());
        let (font, height, width_factor, oblique, backwards, upside_down, vertical) = s
            .doc()
            .ok()
            .and_then(|d| d.text_style(&cur))
            .map(|st| (st.font.clone(), st.height, st.width_factor, st.oblique.to_degrees(), st.backwards, st.upside_down, st.vertical))
            .unwrap_or(("txt.shx".into(), 0.0, 1.0, 0.0, false, false, false));
        StyleM { step: StyleStep::Name, name: cur, font, height, width_factor, oblique, backwards, upside_down, vertical }
    }
}

impl Interactive for StyleM {
    fn name(&self) -> &'static str {
        "STYLE"
    }

    fn prompt(&self, _s: &Session) -> Prompt {
        match self.step {
            StyleStep::Name => Prompt::new("Enter name of text style or [?]", Accept::TEXT).kw(&["?"]).default(&self.name),
            StyleStep::Font => Prompt::new("Specify full font name or font filename", Accept::TEXT).default(&self.font),
            StyleStep::Height => Prompt::new("Specify text height", Accept::NUMBER).default(format!("{:.4}", self.height)),
            StyleStep::WidthFactor => Prompt::new("Specify width factor", Accept::NUMBER).default(format!("{:.4}", self.width_factor)),
            StyleStep::Oblique => Prompt::new("Specify obliquing angle", Accept::NUMBER).default(format!("{:.0}", self.oblique)),
            StyleStep::Backwards => {
                Prompt::new("Display text backwards? [Yes/No]", Accept::TEXT).kw(&["Yes", "No"]).default(if self.backwards { "Y" } else { "N" })
            }
            StyleStep::UpsideDown => {
                Prompt::new("Display text upside-down? [Yes/No]", Accept::TEXT).kw(&["Yes", "No"]).default(if self.upside_down { "Y" } else { "N" })
            }
            StyleStep::Vertical => Prompt::new("Vertical? [Yes/No]", Accept::TEXT).kw(&["Yes", "No"]).default(if self.vertical { "Y" } else { "N" }),
        }
    }

    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        if matches!(i, Input::Cancel) {
            return Ok(Step::Cancel);
        }
        let text = match i {
            Input::Enter => "".to_string(),
            Input::Text(t) => t.trim().to_string(),
            Input::Keyword(k) => k.trim().to_string(),
            _ => return Ok(Step::Continue),
        };

        match self.step {
            StyleStep::Name => {
                let name = if text.is_empty() { self.name.clone() } else { text };
                if name == "?" {
                    let styles = run_style_list(s, &Value::Null)?;
                    s.echo(format!("Text styles: {}", styles));
                    return Ok(Step::Continue);
                }
                self.name = name.clone();
                if let Ok(d) = s.doc()
                    && let Some(st) = d.text_style(&name)
                {
                    self.font = st.font.clone();
                    self.height = st.height;
                    self.width_factor = st.width_factor;
                    self.oblique = st.oblique.to_degrees();
                    self.backwards = st.backwards;
                    self.upside_down = st.upside_down;
                    self.vertical = st.vertical;
                }
                self.step = StyleStep::Font;
            }
            StyleStep::Font => {
                if !text.is_empty() {
                    self.font = text;
                }
                self.step = StyleStep::Height;
            }
            StyleStep::Height => {
                if !text.is_empty()
                    && let Ok(h) = text.parse::<f64>()
                    && h >= 0.0
                {
                    self.height = h;
                }
                self.step = StyleStep::WidthFactor;
            }
            StyleStep::WidthFactor => {
                if !text.is_empty()
                    && let Ok(w) = text.parse::<f64>()
                    && w > 0.0
                    && w <= 100.0
                {
                    self.width_factor = w;
                }
                self.step = StyleStep::Oblique;
            }
            StyleStep::Oblique => {
                if !text.is_empty()
                    && let Ok(o) = text.parse::<f64>()
                    && o.abs() <= 85.0
                {
                    self.oblique = o;
                }
                self.step = StyleStep::Backwards;
            }
            StyleStep::Backwards => {
                if !text.is_empty() {
                    let t = text.trim_start_matches('_');
                    if t.eq_ignore_ascii_case("y") || t.eq_ignore_ascii_case("yes") {
                        self.backwards = true;
                    } else if t.eq_ignore_ascii_case("n") || t.eq_ignore_ascii_case("no") {
                        self.backwards = false;
                    }
                }
                self.step = StyleStep::UpsideDown;
            }
            StyleStep::UpsideDown => {
                if !text.is_empty() {
                    let t = text.trim_start_matches('_');
                    if t.eq_ignore_ascii_case("y") || t.eq_ignore_ascii_case("yes") {
                        self.upside_down = true;
                    } else if t.eq_ignore_ascii_case("n") || t.eq_ignore_ascii_case("no") {
                        self.upside_down = false;
                    }
                }
                self.step = StyleStep::Vertical;
            }
            StyleStep::Vertical => {
                if !text.is_empty() {
                    let t = text.trim_start_matches('_');
                    if t.eq_ignore_ascii_case("y") || t.eq_ignore_ascii_case("yes") {
                        self.vertical = true;
                    } else if t.eq_ignore_ascii_case("n") || t.eq_ignore_ascii_case("no") {
                        self.vertical = false;
                    }
                }
                run_style(
                    s,
                    &json!({
                        "name": self.name,
                        "font": self.font,
                        "height": self.height,
                        "widthFactor": self.width_factor,
                        "oblique": self.oblique,
                        "backwards": self.backwards,
                        "upsideDown": self.upside_down,
                        "vertical": self.vertical,
                        "current": true,
                    }),
                )?;
                return Ok(Step::Done);
            }
        }
        Ok(Step::Continue)
    }
}

/// Text style names used by entities (in model, paper spaces and blocks) and dimension styles.
pub(super) fn text_styles_in_use(d: &cadcraft_doc::Drawing) -> Vec<String> {
    let mut out: Vec<String> = d.dim_styles.iter().map(|s| s.text_style.clone()).collect();
    out.extend(d.mleader_styles.iter().map(|s| s.text_style.clone()));
    let stores = std::iter::once(&d.model).chain(d.layouts.iter().map(|l| &l.entities)).chain(d.blocks.values().map(|b| &b.entities));
    for st in stores {
        for e in st.iter() {
            match &e.kind {
                EntityKind::Text(t) => out.push(t.style.clone()),
                EntityKind::MText(t) => out.push(t.style.clone()),
                EntityKind::AttDef(a) => out.push(a.text.style.clone()),
                EntityKind::Insert(i) => out.extend(i.attribs.iter().map(|a| a.text.style.clone())),
                EntityKind::MLeader(m) => out.extend(m.text.iter().map(|t| t.style.clone())),
                _ => {}
            }
        }
    }
    out
}

fn run_style_rename(s: &mut Session, p: &Value) -> Result<Value> {
    let from = str_param(p, "from").ok_or_else(|| bad("style.rename", "`from` is required"))?.to_string();
    let to = str_param(p, "to").map(str::trim).filter(|t| !t.is_empty()).ok_or_else(|| bad("style.rename", "`to` is required"))?.to_string();
    let d = s.doc_mut()?;
    if from.eq_ignore_ascii_case("Standard") {
        return Err(bad("style.rename", "the Standard style cannot be renamed"));
    }
    if d.text_style(&to).is_some() && !to.eq_ignore_ascii_case(&from) {
        return Err(bad("style.rename", format!("a text style `{to}` already exists")));
    }
    let st = d.text_styles.iter_mut().find(|t| t.name.eq_ignore_ascii_case(&from)).ok_or_else(|| bad("style.rename", "no such style"))?;
    st.name = to.clone();
    // References follow the new name.
    let fix = |n: &mut String| {
        if n.eq_ignore_ascii_case(&from) {
            *n = to.clone();
        }
    };
    if d.header.str("TEXTSTYLE", "Standard").eq_ignore_ascii_case(&from) {
        d.header.set_str("TEXTSTYLE", &to);
    }
    d.dim_styles.iter_mut().for_each(|x| fix(&mut x.text_style));
    d.mleader_styles.iter_mut().for_each(|x| fix(&mut x.text_style));
    let uses = |k: &EntityKind| match k {
        EntityKind::Text(t) => t.style.eq_ignore_ascii_case(&from),
        EntityKind::MText(t) => t.style.eq_ignore_ascii_case(&from),
        EntityKind::AttDef(a) => a.text.style.eq_ignore_ascii_case(&from),
        EntityKind::Insert(i) => i.attribs.iter().any(|a| a.text.style.eq_ignore_ascii_case(&from)),
        EntityKind::MLeader(m) => m.text.iter().any(|t| t.style.eq_ignore_ascii_case(&from)),
        _ => false,
    };
    let repoint = |k: &mut EntityKind| match k {
        EntityKind::Text(t) => fix(&mut t.style),
        EntityKind::MText(t) => fix(&mut t.style),
        EntityKind::AttDef(a) => fix(&mut a.text.style),
        EntityKind::Insert(i) => i.attribs.iter_mut().for_each(|a| fix(&mut a.text.style)),
        EntityKind::MLeader(m) => m.text.iter_mut().for_each(|t| fix(&mut t.style)),
        _ => {}
    };
    let mut hs: Vec<cadcraft_doc::Handle> = d.model.iter().filter(|e| uses(&e.kind)).map(|e| e.handle).collect();
    hs.extend(d.layouts.iter().flat_map(|l| l.entities.iter().filter(|e| uses(&e.kind)).map(|e| e.handle)));
    for h in hs {
        d.modify_entity(h, |e| repoint(&mut e.kind))?;
    }
    // Block definitions too, so their text keeps resolving to the renamed style.
    for block in d.blocks.values_mut() {
        let hs: Vec<cadcraft_doc::Handle> = block.entities.iter().filter(|e| uses(&e.kind)).map(|e| e.handle).collect();
        if !hs.is_empty() {
            let b = std::sync::Arc::make_mut(block);
            for h in hs {
                b.entities.modify(h, |e| repoint(&mut e.kind));
            }
        }
    }
    Ok(styles_json(d))
}

fn run_style_delete(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").ok_or_else(|| bad("style.delete", "`name` is required"))?.to_string();
    let d = s.doc_mut()?;
    if name.eq_ignore_ascii_case("Standard") {
        return Err(bad("style.delete", "the Standard style cannot be deleted"));
    }
    if d.header.str("TEXTSTYLE", "Standard").eq_ignore_ascii_case(&name) {
        return Err(bad("style.delete", "the current text style cannot be deleted"));
    }
    if text_styles_in_use(d).iter().any(|n| n.eq_ignore_ascii_case(&name)) {
        return Err(bad("style.delete", format!("text style `{name}` is in use")));
    }
    let before = d.text_styles.len();
    d.text_styles.retain(|t| !t.name.eq_ignore_ascii_case(&name));
    if d.text_styles.len() == before {
        return Err(bad("style.delete", format!("no text style `{name}`")));
    }
    Ok(styles_json(d))
}

fn dimstyles_json(d: &cadcraft_doc::Drawing) -> Value {
    json!({ "current": d.header.str("DIMSTYLE", "Standard"), "styles": d.dim_styles.iter().map(|s| s.name.clone()).collect::<Vec<_>>() })
}

/// Invalidate only the cached graphics of dimensions using `style`, including block definitions.
fn invalidate_dimension_blocks(d: &mut cadcraft_doc::Drawing, style: &str) -> Result<()> {
    let uses_style = |e: &cadcraft_doc::Entity| matches!(&e.kind, EntityKind::Dimension(dm) if dm.style.eq_ignore_ascii_case(style));
    let mut hs: Vec<_> = d.model.iter().filter(|e| uses_style(e)).map(|e| e.handle).collect();
    hs.extend(d.layouts.iter().flat_map(|l| l.entities.iter().filter(|e| uses_style(e)).map(|e| e.handle)));
    for h in hs {
        d.modify_entity(h, |e| {
            if let EntityKind::Dimension(dm) = &mut e.kind {
                dm.block = None;
            }
        })?;
    }
    for block in d.blocks.values_mut() {
        let hs: Vec<_> = block.entities.iter().filter(|e| uses_style(e)).map(|e| e.handle).collect();
        if !hs.is_empty() {
            let b = std::sync::Arc::make_mut(block);
            for h in hs {
                b.entities.modify(h, |e| {
                    if let EntityKind::Dimension(dm) = &mut e.kind {
                        dm.block = None;
                    }
                });
            }
        }
    }
    Ok(())
}

fn run_dimstyle(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").ok_or_else(|| bad("dimstyle", "`name` is required"))?.trim().to_string();
    if name.is_empty() || name.len() > 255 {
        return Err(bad("dimstyle", "bad style name"));
    }
    let d = s.doc_mut()?;
    let base = d.dim_style(&d.header.str("DIMSTYLE", "Standard")).cloned().unwrap_or_default();
    let existed = d.dim_styles.iter().any(|t| t.name.eq_ignore_ascii_case(&name));
    let idx = match d.dim_styles.iter().position(|t| t.name.eq_ignore_ascii_case(&name)) {
        Some(i) => i,
        None => {
            d.dim_styles.push(cadcraft_doc::DimStyle { name: name.clone(), ..base });
            d.dim_styles.len() - 1
        }
    };
    let before_style = d.dim_styles.get(idx).cloned();
    let mut rejected = Vec::new();
    if let (Some(st), Some(src)) = (d.dim_styles.get_mut(idx), p.as_object()) {
        let fields: serde_json::Map<String, Value> =
            src.iter().filter(|(k, _)| !matches!(k.as_str(), "name" | "current")).map(|(k, v)| (k.clone(), v.clone())).collect();
        rejected = st.apply_fields(&fields);
    }
    let changed_style = !existed || d.dim_styles.get(idx).is_some_and(|st| before_style.as_ref() != Some(st));
    let style_name = d.dim_styles.get(idx).map(|st| st.name.clone());
    if changed_style && let Some(style_name) = style_name {
        invalidate_dimension_blocks(d, &style_name)?;
    }
    if bool_or(p, "current", true) {
        d.header.set_str("DIMSTYLE", &name);
    }
    // Editing or making the current style current clears the SETVAR overrides.
    if d.header.str("DIMSTYLE", "Standard").eq_ignore_ascii_case(&name) {
        d.sync_dim_vars();
    }
    let mut out = dimstyles_json(d);
    if !rejected.is_empty()
        && let Some(o) = out.as_object_mut()
    {
        o.insert("ignored".into(), json!(rejected));
    }
    Ok(out)
}

fn run_dimstyle_list(s: &mut Session, p: &Value) -> Result<Value> {
    let d = s.doc()?;
    let mut out = dimstyles_json(d);
    if let Some(n) = str_param(p, "name") {
        let st = d.dim_style(n).ok_or_else(|| bad("dimstyle.list", format!("no dimension style `{n}`")))?;
        let vars: serde_json::Map<String, Value> = {
            let v = serde_json::to_value(st).unwrap_or(Value::Null);
            cadcraft_doc::DIMVARS.iter().filter_map(|(var, field)| v.get(*field).map(|x| ((*var).to_string(), x.clone()))).collect()
        };
        if let Some(o) = out.as_object_mut() {
            o.insert("style".into(), serde_json::to_value(st).unwrap_or(Value::Null));
            o.insert("variables".into(), Value::Object(vars));
        }
    }
    Ok(out)
}

fn run_dimstyle_current(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").ok_or_else(|| bad("dimstyle.current", "`name` is required"))?;
    let d = s.doc_mut()?;
    let n = d.dim_style(name).map(|t| t.name.clone()).ok_or_else(|| bad("dimstyle.current", format!("no dimension style `{name}`")))?;
    d.header.set_str("DIMSTYLE", &n);
    d.sync_dim_vars();
    Ok(dimstyles_json(d))
}

fn dims_using(d: &cadcraft_doc::Drawing, name: &str) -> Vec<(cadcraft_doc::Space, cadcraft_doc::Handle)> {
    let mut out = Vec::new();
    for space in std::iter::once(cadcraft_doc::Space::Model).chain(d.layouts.iter().map(|l| cadcraft_doc::Space::Paper(l.name.clone()))) {
        if let Some(st) = d.space(&space) {
            for e in st.iter() {
                let uses = match &e.kind {
                    EntityKind::Dimension(dm) => dm.style.eq_ignore_ascii_case(name),
                    EntityKind::Leader(l) => l.style.eq_ignore_ascii_case(name),
                    EntityKind::Tolerance(t) => t.style.eq_ignore_ascii_case(name),
                    _ => false,
                };
                if uses {
                    out.push((space.clone(), e.handle));
                }
            }
        }
    }
    out
}

/// Dimensions and leaders inside block definitions that use the style (block name, entity handle).
fn block_dims_using(d: &cadcraft_doc::Drawing, name: &str) -> Vec<(String, cadcraft_doc::Handle)> {
    let mut out = Vec::new();
    for (bname, b) in &d.blocks {
        for e in b.entities.iter() {
            let uses = match &e.kind {
                EntityKind::Dimension(dm) => dm.style.eq_ignore_ascii_case(name),
                EntityKind::Leader(l) => l.style.eq_ignore_ascii_case(name),
                EntityKind::Tolerance(t) => t.style.eq_ignore_ascii_case(name),
                _ => false,
            };
            if uses {
                out.push((bname.clone(), e.handle));
            }
        }
    }
    out
}

fn run_dimstyle_rename(s: &mut Session, p: &Value) -> Result<Value> {
    let from = str_param(p, "from").ok_or_else(|| bad("dimstyle.rename", "`from` is required"))?.to_string();
    let to = str_param(p, "to").map(str::trim).filter(|t| !t.is_empty()).ok_or_else(|| bad("dimstyle.rename", "`to` is required"))?.to_string();
    let d = s.doc_mut()?;
    if from.eq_ignore_ascii_case("Standard") {
        return Err(bad("dimstyle.rename", "the Standard style cannot be renamed"));
    }
    if d.dim_style(&to).is_some() && !to.eq_ignore_ascii_case(&from) {
        return Err(bad("dimstyle.rename", format!("a dimension style `{to}` already exists")));
    }
    let st = d.dim_styles.iter_mut().find(|t| t.name.eq_ignore_ascii_case(&from)).ok_or_else(|| bad("dimstyle.rename", "no such dimension style"))?;
    st.name = to.clone();
    if d.header.str("DIMSTYLE", "Standard").eq_ignore_ascii_case(&from) {
        d.header.set_str("DIMSTYLE", &to);
    }
    for (_, h) in dims_using(d, &from) {
        d.modify_entity(h, |e| match &mut e.kind {
            EntityKind::Dimension(dm) => dm.style = to.clone(),
            EntityKind::Leader(l) => l.style = to.clone(),
            EntityKind::Tolerance(t) => t.style = to.clone(),
            _ => {}
        })?;
    }
    for (bname, h) in block_dims_using(d, &from) {
        if let Some(b) = d.blocks.get_mut(&bname) {
            std::sync::Arc::make_mut(b).entities.modify(h, |e| match &mut e.kind {
                EntityKind::Dimension(dm) => dm.style = to.clone(),
                EntityKind::Leader(l) => l.style = to.clone(),
                _ => {}
            });
        }
    }
    Ok(dimstyles_json(d))
}

fn run_dimstyle_delete(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").ok_or_else(|| bad("dimstyle.delete", "`name` is required"))?.to_string();
    let d = s.doc_mut()?;
    if name.eq_ignore_ascii_case("Standard") {
        return Err(bad("dimstyle.delete", "the Standard style cannot be deleted"));
    }
    if d.header.str("DIMSTYLE", "Standard").eq_ignore_ascii_case(&name) {
        return Err(bad("dimstyle.delete", "the current dimension style cannot be deleted"));
    }
    if !dims_using(d, &name).is_empty() || !block_dims_using(d, &name).is_empty() {
        return Err(bad("dimstyle.delete", format!("dimension style `{name}` is in use")));
    }
    let before = d.dim_styles.len();
    d.dim_styles.retain(|t| !t.name.eq_ignore_ascii_case(&name));
    if d.dim_styles.len() == before {
        return Err(bad("dimstyle.delete", format!("no dimension style `{name}`")));
    }
    Ok(dimstyles_json(d))
}

/// A dimension's text height, arrow size, overall scale (DIMSCALE) and precision as Properties
/// sets them: per-dimension overrides, as in AutoCAD's Properties palette.
fn dim_overrides(p: &Value) -> Result<serde_json::Map<String, Value>> {
    let mut o = serde_json::Map::new();
    for (key, field, zero_ok) in [("textHeight", "textHeight", false), ("arrowSize", "arrowSize", true), ("dimScale", "scale", false)] {
        if let Some(v) = p.get(key).filter(|v| !v.is_null()) {
            let x = v
                .as_f64()
                .filter(|x| x.is_finite() && (*x > 0.0 || (zero_ok && *x == 0.0)))
                .ok_or_else(|| bad("properties.set", format!("`{key}` must be a positive number")))?;
            o.insert(field.into(), json!(x));
        }
    }
    if let Some(v) = p.get("precision").filter(|v| !v.is_null()) {
        let n = v.as_u64().filter(|n| *n <= 8).ok_or_else(|| bad("properties.set", "`precision` must be 0 to 8 decimal places"))?;
        o.insert("decimals".into(), json!(n));
    }
    Ok(o)
}

/// Per-dimension style overrides (DIMOVERRIDE): merge fields, or `clear` them.
pub(super) fn dim_override(s: &mut Session, p: &Value) -> Result<Value> {
    let hs = targets(s, p)?;
    let clear = bool_or(p, "clear", false);
    let fields: serde_json::Map<String, Value> = p
        .as_object()
        .map(|o| o.iter().filter(|(k, _)| !matches!(k.as_str(), "handles" | "handle" | "clear")).map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    // Validate against a scratch style; store canonical field names.
    let mut scratch = cadcraft_doc::DimStyle::default();
    let rejected = scratch.apply_fields(&fields);
    let good: serde_json::Map<String, Value> = fields
        .iter()
        .filter(|(k, _)| !rejected.contains(k))
        .filter_map(|(k, v)| cadcraft_doc::DimStyle::field_name(k).map(|f| (f.to_string(), v.clone())))
        .collect();
    if !clear && good.is_empty() {
        return Err(bad("dimoverride", format!("no valid dimension variables given (ignored: {})", rejected.join(", "))));
    }
    let d = s.doc_mut()?;
    let mut n = 0;
    for h in &hs {
        d.modify_entity(*h, |e| {
            if let EntityKind::Dimension(dm) = &mut e.kind {
                if clear {
                    dm.overrides.clear();
                }
                for (k, v) in &good {
                    dm.overrides.insert(k.clone(), v.clone());
                }
                dm.block = None;
                n += 1;
            }
        })?;
    }
    Ok(json!({ "changed": n, "ignored": rejected }))
}

fn run_tablestyle(s: &mut Session, p: &Value) -> Result<Value> {
    let d = s.doc_mut()?;
    if let Some(name) = str_param(p, "name").map(str::trim).filter(|n| !n.is_empty()) {
        let idx = match d.table_styles.iter().position(|t| t.name.eq_ignore_ascii_case(name)) {
            Some(i) => i,
            None => {
                d.table_styles.push(cadcraft_doc::TableStyle { name: name.to_string(), ..Default::default() });
                d.table_styles.len() - 1
            }
        };
        if let Some(st) = d.table_styles.get_mut(idx) {
            if let Some(h) = p.get("textHeight").and_then(Value::as_f64).filter(|h| h.is_finite() && *h > 0.0) {
                st.text_height = h;
            }
            if let Some(m) = p.get("margin").and_then(Value::as_f64).filter(|h| h.is_finite() && *h >= 0.0) {
                st.margin = m;
            }
            if let Some(b) = p.get("title").and_then(Value::as_bool) {
                st.title = b;
            }
            if let Some(b) = p.get("header").and_then(Value::as_bool) {
                st.header = b;
            }
        }
        super::table::tablestyle_cell_style(d, name, p)?;
        if bool_or(p, "current", true) {
            d.header.set_str("CTABLESTYLE", name);
        }
    }
    Ok(json!({ "current": d.header.str("CTABLESTYLE", "Standard"), "styles": serde_json::to_value(&d.table_styles).unwrap_or(Value::Null) }))
}

fn run_mleaderstyle(s: &mut Session, p: &Value) -> Result<Value> {
    let arrow_size = match p.get("arrowSize") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_f64().filter(|h| h.is_finite() && *h > 0.0).ok_or_else(|| bad("mleaderstyle", "`arrowSize` must be a positive finite number"))?,
        ),
    };
    let d = s.doc_mut()?;
    if let Some(name) = str_param(p, "name").map(str::trim).filter(|n| !n.is_empty()) {
        let idx = match d.mleader_styles.iter().position(|t| t.name.eq_ignore_ascii_case(name)) {
            Some(i) => i,
            None => {
                d.mleader_styles.push(cadcraft_doc::MLeaderStyle { name: name.to_string(), ..Default::default() });
                d.mleader_styles.len() - 1
            }
        };
        if let Some(st) = d.mleader_styles.get_mut(idx) {
            let num = |k: &str| p.get(k).and_then(Value::as_f64).filter(|h| h.is_finite() && *h >= 0.0);
            if let Some(v) = arrow_size {
                st.arrow_size = v;
            }
            if let Some(v) = num("textHeight").filter(|v| *v > 0.0) {
                st.text_height = v;
            }
            if let Some(v) = num("landingGap") {
                st.landing_gap = v;
            }
            if let Some(v) = num("dogleg") {
                st.dogleg = v;
            }
            if let Some(t) = str_param(p, "textStyle") {
                st.text_style = t.to_string();
            }
            if let Some(a) = p.get("annotative").and_then(Value::as_bool) {
                st.annotative = a;
            }
        }
        if bool_or(p, "current", true) {
            d.header.set_str("CMLEADERSTYLE", name);
        }
    }
    Ok(json!({ "current": d.header.str("CMLEADERSTYLE", "Standard"), "styles": serde_json::to_value(&d.mleader_styles).unwrap_or(Value::Null) }))
}

fn run_ptype(s: &mut Session, p: &Value) -> Result<Value> {
    // PDMODE is a shape 0..=4 plus 32 (circle) and/or 64 (square).
    let mode = match p.get("pdmode") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_i64().filter(|m| (0..=100).contains(m) && m & !96 <= 4).ok_or_else(|| bad("ddptype", "`pdmode` must be 0..4, plus 32 and/or 64"))?,
        ),
    };
    let d = s.doc_mut()?;
    if let Some(m) = mode {
        d.header.set_i64("PDMODE", m);
    }
    if let Some(z) = p.get("pdsize").and_then(Value::as_f64) {
        d.header.set_f64("PDSIZE", z);
    }
    ok()
}

fn run_rename(s: &mut Session, p: &Value) -> Result<Value> {
    let table = str_param(p, "table").unwrap_or("layer").to_ascii_lowercase();
    let from = str_param(p, "from").ok_or_else(|| bad("rename", "`from` is required"))?.to_string();
    let to = str_param(p, "to").ok_or_else(|| bad("rename", "`to` is required"))?.to_string();
    match table.as_str() {
        "layer" => {
            // The command body, not `execute`: RENAME records the one undo step.
            let set = find_command("layer.set").ok_or_else(|| bad("rename", "no layer.set command"))?;
            (set.run)(s, &json!({ "name": from, "newName": to }))?;
        }
        "block" => rename::block(s, &from, &to)?,
        "mleaderstyle" | "multileaderstyle" => rename::simple(s, "mleaderstyle", &from, &to)?,
        "tablestyle" | "view" | "ucs" => rename::simple(s, &table, &from, &to)?,
        "style" | "textstyle" => {
            run_style_rename(s, &json!({ "from": from, "to": to }))?;
        }
        "dimstyle" => {
            run_dimstyle_rename(s, &json!({ "from": from, "to": to }))?;
        }
        "linetype" | "ltype" => {
            let d = s.doc_mut()?;
            if ["ByBlock", "ByLayer", "Continuous"].iter().any(|n| from.eq_ignore_ascii_case(n)) {
                return Err(bad("rename", format!("the {from} linetype cannot be renamed")));
            }
            if d.linetype(&to).is_some() && !to.eq_ignore_ascii_case(&from) {
                return Err(bad("rename", format!("a linetype `{to}` already exists")));
            }
            let st = d.linetypes.iter_mut().find(|t| t.name.eq_ignore_ascii_case(&from)).ok_or_else(|| bad("rename", "no such linetype"))?;
            st.name = to.clone();
            // References follow the new name.
            let fix = |n: &mut String| {
                if n.eq_ignore_ascii_case(&from) {
                    *n = to.clone();
                }
            };
            d.layers.iter_mut().for_each(|l| fix(&mut l.linetype));
            if d.header.str("CELTYPE", "ByLayer").eq_ignore_ascii_case(&from) {
                d.header.set_str("CELTYPE", &to);
            }
            let users = |st: &cadcraft_doc::EntityStore| -> Vec<cadcraft_doc::Handle> {
                st.iter().filter(|e| e.common.linetype.eq_ignore_ascii_case(&from)).map(|e| e.handle).collect()
            };
            let mut hs = users(&d.model);
            hs.extend(d.layouts.iter().flat_map(|l| users(&l.entities)));
            for h in hs {
                d.modify_entity(h, |e| fix(&mut e.common.linetype))?;
            }
            for block in d.blocks.values_mut() {
                let hs = users(&block.entities);
                if !hs.is_empty() {
                    let b = std::sync::Arc::make_mut(block);
                    for h in hs {
                        b.entities.modify(h, |e| fix(&mut e.common.linetype));
                    }
                }
            }
        }
        _ => return Err(bad("rename", "unsupported table")),
    }
    ok()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Session;

    fn line(s: &mut Session, y: f64) -> cadcraft_doc::Handle {
        s.execute("line", &json!({"points": [[0.0, y], [10.0, y]]})).unwrap();
        s.doc().unwrap().model.last().unwrap().handle
    }

    fn locked_line(s: &mut Session, y: f64) -> cadcraft_doc::Handle {
        let h = line(s, y);
        s.execute("layer.new", &json!({"name": "PROPS_LOCKED"})).unwrap();
        s.execute("properties.set", &json!({"handle": h.hex(), "layer": "PROPS_LOCKED"})).unwrap();
        s.execute("layer.set", &json!({"name": "PROPS_LOCKED", "locked": true})).unwrap();
        h
    }

    #[test]
    fn properties_set_rejects_unloaded_linetype() {
        let mut s = Session::new();
        s.execute("linetype", &json!({ "load": "DASHED" })).unwrap();
        s.execute("line", &json!({ "points": [[0, 0], [50, 0]] })).unwrap();
        let h = s.doc().unwrap().model.last().unwrap().handle.hex();
        s.execute("properties.set", &json!({ "handles": [h], "linetype": "DASHED" })).unwrap();
        assert!(s.execute("properties.set", &json!({ "handles": [h], "linetype": "NOPE" })).is_err());
        let lt = |s: &Session| s.doc().unwrap().model.last().unwrap().common.linetype.clone();
        assert_eq!(lt(&s), "DASHED");
        for ok in ["ByBlock", "ByLayer"] {
            s.execute("properties.set", &json!({ "handles": [h], "linetype": ok })).unwrap();
            assert_eq!(lt(&s), ok);
        }
    }

    #[test]
    fn properties_set_edits_unlocked_entity_with_undo_redo() {
        let mut s = Session::new();
        let h = line(&mut s, 0.0);
        let original = s.doc().unwrap().entity(h).unwrap().common.color;
        s.execute("properties.set", &json!({"handle": h.hex(), "color": "red"})).unwrap();
        assert_eq!(s.doc().unwrap().entity(h).unwrap().common.color, cadcraft_color::Color::Index(1));
        s.undo().unwrap();
        assert_eq!(s.doc().unwrap().entity(h).unwrap().common.color, original);
        s.redo().unwrap();
        assert_eq!(s.doc().unwrap().entity(h).unwrap().common.color, cadcraft_color::Color::Index(1));
    }

    #[test]
    fn properties_set_rejects_locked_entity_and_layer_change() {
        let mut s = Session::new();
        let h = locked_line(&mut s, 0.0);
        let before = format!("{:?}", s.doc().unwrap().entity(h).unwrap());
        let result = s.execute("properties.set", &json!({"handle": h.hex(), "layer": "0", "color": "red"}));
        assert!(result.is_err(), "locked entity property edit should be rejected");
        assert_eq!(format!("{:?}", s.doc().unwrap().entity(h).unwrap()), before);
        assert!(s.doc().unwrap().layer("PROPS_LOCKED").unwrap().locked);
    }

    #[test]
    fn properties_set_rejects_mixed_targets_atomically() {
        let mut s = Session::new();
        let unlocked = line(&mut s, 0.0);
        let locked = locked_line(&mut s, 5.0);
        let before_unlocked = format!("{:?}", s.doc().unwrap().entity(unlocked).unwrap());
        let before_locked = format!("{:?}", s.doc().unwrap().entity(locked).unwrap());
        let result = s.execute("properties.set", &json!({"handles": [unlocked.hex(), locked.hex()], "color": "red"}));
        assert!(result.is_err(), "a mixed selection should be rejected as a unit");
        assert_eq!(format!("{:?}", s.doc().unwrap().entity(unlocked).unwrap()), before_unlocked);
        assert_eq!(format!("{:?}", s.doc().unwrap().entity(locked).unwrap()), before_locked);
    }

    #[test]
    fn properties_set_locked_rejection_keeps_dirty_revision_and_undo_redo_clean_and_modified() {
        // 1. Clean document (saved snapshot equals current doc), single locked and mixed selection
        let mut s = Session::new();
        let unlocked = line(&mut s, 0.0);
        let locked = locked_line(&mut s, 5.0);
        {
            let st = s.state_mut().unwrap();
            st.saved = st.doc.clone();
            st.undo.clear();
            st.redo.clear();
        }
        s.set_selection(vec![unlocked, locked]);
        assert!(!s.state().unwrap().is_dirty());
        let rev_clean = s.state().unwrap().revision;

        let err = s.execute("properties.set", &json!({"handle": locked.hex(), "layer": "0", "color": "red"}));
        assert!(err.is_err());
        assert!(!s.state().unwrap().is_dirty(), "rejected locked edit must not dirty a clean document");
        assert_eq!(s.state().unwrap().revision, rev_clean, "rejected locked edit must not bump revision");
        assert_eq!(s.state().unwrap().undo.len(), 0, "rejected locked edit must not push undo");
        assert_eq!(s.state().unwrap().redo.len(), 0);
        assert_eq!(s.selection(), vec![unlocked, locked], "rejected edit must leave selection intact");

        let err = s.execute("properties.set", &json!({"handles": [unlocked.hex(), locked.hex()], "layer": "0", "color": "red"}));
        assert!(err.is_err());
        assert!(!s.state().unwrap().is_dirty(), "rejected mixed edit must not dirty a clean document");
        assert_eq!(s.state().unwrap().revision, rev_clean);
        assert_eq!(s.state().unwrap().undo.len(), 0);
        assert_eq!(s.state().unwrap().redo.len(), 0);
        assert_eq!(s.selection(), vec![unlocked, locked]);
        assert_eq!(s.doc().unwrap().entity(unlocked).unwrap().common.layer, "0");
        assert_eq!(s.doc().unwrap().entity(locked).unwrap().common.layer, "PROPS_LOCKED");

        // Implicit selection via `s.selection()` (no `handle`/`handles` parameter)
        let err = s.execute("properties.set", &json!({"layer": "0", "color": "red"}));
        assert!(err.is_err());
        assert!(!s.state().unwrap().is_dirty());
        assert_eq!(s.state().unwrap().revision, rev_clean);
        assert_eq!(s.state().unwrap().undo.len(), 0);
        assert_eq!(s.state().unwrap().redo.len(), 0);
        assert_eq!(s.selection(), vec![unlocked, locked], "rejected implicit-selection edit must keep selection intact");

        // 2. Modified document with existing Undo and Redo history
        s.execute("properties.set", &json!({"handle": unlocked.hex(), "color": "green"})).unwrap();
        s.execute("properties.set", &json!({"handle": unlocked.hex(), "color": "blue"})).unwrap();
        s.undo().unwrap();
        s.set_selection(vec![unlocked, locked]);
        assert!(s.state().unwrap().is_dirty());
        let rev_mod = s.state().unwrap().revision;
        let undo_len = s.state().unwrap().undo.len();
        let redo_len = s.state().unwrap().redo.len();
        assert_eq!(undo_len, 1);
        assert_eq!(redo_len, 1);

        for params in [
            json!({"handles": [locked.hex()], "layer": "0", "color": "yellow"}),
            json!({"handles": [unlocked.hex(), locked.hex()], "layer": "0", "color": "yellow"}),
            json!({"layer": "0", "color": "yellow"}),
        ] {
            let err = s.execute("properties.set", &params);
            assert!(err.is_err());
            assert!(s.state().unwrap().is_dirty());
            assert_eq!(s.state().unwrap().revision, rev_mod, "rejected edit must not bump revision on modified document");
            assert_eq!(s.state().unwrap().undo.len(), undo_len, "rejected edit must not push undo on modified document");
            assert_eq!(s.state().unwrap().redo.len(), redo_len, "rejected edit must not clear redo on modified document");
            assert_eq!(s.selection(), vec![unlocked, locked], "rejected edit must keep selection intact on modified document");
        }

        // Verify Undo and Redo still restore exact states
        s.redo().unwrap();
        assert_eq!(s.doc().unwrap().entity(unlocked).unwrap().common.color, cadcraft_color::Color::Index(5));
        s.undo().unwrap();
        assert_eq!(s.doc().unwrap().entity(unlocked).unwrap().common.color, cadcraft_color::Color::Index(3));
        s.undo().unwrap();
        assert!(!s.state().unwrap().is_dirty());
    }

    #[test]
    fn spatial_properties_3d_entities() {
        let mut s = Session::new();
        let approx = |actual: f64, expected: f64| {
            assert!((actual - expected).abs() < 1e-6, "expected {expected}, got {actual}");
        };

        // 1. Vertical line (zero XY projection)
        let vline = s.execute("line", &json!({"points": [[505, 25, -10], [505, 25, -50]]})).unwrap();
        let vline_h = vline["handles"][0].as_str().unwrap();
        let vp = s.execute("properties", &json!({"handles": [vline_h]})).unwrap();
        approx(vp["objects"][0]["length"].as_f64().unwrap(), 40.0);

        // 2. Spatial chamfer line (YZ diagonal)
        let cline = s.execute("line", &json!({"points": [[505, 20, -185], [505, 25, -190]]})).unwrap();
        let cline_h = cline["handles"][0].as_str().unwrap();
        let cp = s.execute("properties", &json!({"handles": [cline_h]})).unwrap();
        approx(cp["objects"][0]["length"].as_f64().unwrap(), 50.0_f64.sqrt());

        // 3. 3D inclined line (3-4-12-13)
        let iline = s.execute("line", &json!({"points": [[0, 0, 0], [3, 4, 12]]})).unwrap();
        let iline_h = iline["handles"][0].as_str().unwrap();
        let ip = s.execute("properties", &json!({"handles": [iline_h]})).unwrap();
        approx(ip["objects"][0]["length"].as_f64().unwrap(), 13.0);

        // 4. Vertical UCS for Circle, Arc, Ellipse, LwPolyline
        s.execute("ucs", &json!({"option": "3point", "origin": [500, 0, 0], "x_axis": [500, 0, -1], "y_pt": [500, 1, 0]})).unwrap();

        let circ = s.execute("circle", &json!({"center": [0, 0, 5], "radius": 10.0})).unwrap();
        let circ_p = s.execute("properties", &json!({"handles": [circ["handle"].as_str().unwrap()]})).unwrap();
        approx(circ_p["objects"][0]["diameter"].as_f64().unwrap(), 20.0);
        approx(circ_p["objects"][0]["circumference"].as_f64().unwrap(), 10.0 * cadcraft_geom::TAU);
        approx(circ_p["objects"][0]["area"].as_f64().unwrap(), 100.0 * cadcraft_geom::PI);

        let arc = s.execute("arc", &json!({"center": [0, 0, 5], "radius": 10.0, "start": 0.0, "end": 90.0})).unwrap();
        let arc_p = s.execute("properties", &json!({"handles": [arc["handle"].as_str().unwrap()]})).unwrap();
        approx(arc_p["objects"][0]["arcLength"].as_f64().unwrap(), 10.0 * std::f64::consts::FRAC_PI_2);
        approx(arc_p["objects"][0]["totalAngle"].as_f64().unwrap(), 90.0);

        let el = s.execute("ellipse", &json!({"center": [-40, 50, 5], "major": [20, 0, 0], "ratio": 0.5})).unwrap();
        let el_p = s.execute("properties", &json!({"handles": [el["handle"].as_str().unwrap()]})).unwrap();
        approx(el_p["objects"][0]["majorRadius"].as_f64().unwrap(), 20.0);
        approx(el_p["objects"][0]["minorRadius"].as_f64().unwrap(), 10.0);
        approx(el_p["objects"][0]["area"].as_f64().unwrap(), cadcraft_geom::PI * 20.0 * 10.0);

        let lwp = s.execute("pline", &json!({"points": [[0, 0], [10, 0], [10, 5], [0, 5]], "closed": true})).unwrap();
        let lwp_p = s.execute("properties", &json!({"handles": [lwp["handle"].as_str().unwrap()]})).unwrap();
        approx(lwp_p["objects"][0]["length"].as_f64().unwrap(), 30.0);
        approx(lwp_p["objects"][0]["area"].as_f64().unwrap(), 50.0);

        s.execute("ucs", &json!({"option": "world"})).unwrap();

        // 5. 3D Polyline (Polyline3d)
        let p3d = s.execute("3dpoly", &json!({"points": [[0, 0, 0], [0, 0, 10], [3, 4, 10]]})).unwrap();
        let p3d_p = s.execute("properties", &json!({"handles": [p3d["handle"].as_str().unwrap()]})).unwrap();
        approx(p3d_p["objects"][0]["length"].as_f64().unwrap(), 15.0);
    }
}
