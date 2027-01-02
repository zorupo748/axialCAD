//! Camera-oriented 3D rendering of tessellated solids for the headless
//! `ui.render` path (the MCP `render` tool).
//!
//! Solids are drawn from their cached `Solid3d.faces` — no kernel access and no
//! re-tessellation — with a z-buffered software rasterizer shared with the
//! ViewCube miniature. 2D entities are projected through the same camera (their
//! points lifted to Z=0), so the whole image stays oriented with the camera.
//! Drawings without solids keep the plain 2D pipeline untouched.

use cadcraft_doc::{Drawing, SolidInstance, Solids};
use cadcraft_geom::{Bounds2, OrbitCamera, Vec2, Vec3};
use cadcraft_render::raster::View;

use crate::canvas::{Visual3dMode, face_shade, shade_rgb};
use crate::viewcube_model::{PreviewRaster, WireSegment, solid_edges};

/// Whether the model space contains at least one visible 3D solid.
pub(crate) fn has_solids(doc: &Drawing) -> bool {
    let mut solids = Solids::new(doc);
    doc.model.iter().any(|e| doc.is_visible(e) && solids.any_in(e))
}

/// Every visible solid of model space, those inside block references and arrays included.
fn model_solids(doc: &Drawing) -> Vec<SolidInstance<'_>> {
    let mut solids = Solids::new(doc);
    let mut out = Vec::new();
    for entity in doc.model.iter().filter(|e| doc.is_visible(e)) {
        solids.visit(entity, &mut |i| out.push(i));
    }
    out
}

/// Render `doc` with its solids as real camera-oriented shaded geometry and
/// the 2D display list `list` (built with `skip_solids`) projected through the
/// same camera. Returns the composited pixmap; PNG encoding is the caller's.
///
/// The light, shading and colour resolution match the ViewCube miniature and
/// the canvas, so all three renderers agree on appearance.
///
/// `framed` is the view to draw instead of one fitted to everything (a `window` request).
pub(crate) fn render_spatial(
    doc: &Drawing,
    list: &cadcraft_render::DisplayList,
    camera: &OrbitCamera,
    mode: Visual3dMode,
    width: u32,
    height: u32,
    framed: Option<View>,
) -> Option<tiny_skia::Pixmap> {
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return None;
    }
    let mode = if mode == Visual3dMode::Wireframe { Visual3dMode::Shaded } else { mode };
    let right = camera.right_dir();
    let up = camera.up_dir();
    let front = camera.view_dir();
    // World point -> camera plane (u, v); depth along the view direction.
    let to_plane = |p: Vec3| Vec2::new(p.dot(right), p.dot(up));

    // Fit the view to everything projected into the camera plane.
    let mut bounds = Bounds2::EMPTY;
    let solids = model_solids(doc);
    for instance in &solids {
        for face in &instance.solid.faces {
            for corner in &face.corners {
                bounds.add(to_plane(instance.place.point(*corner)));
            }
        }
    }
    for v in list.verts.iter().chain(&list.tris) {
        bounds.add(to_plane(Vec3::new(v.x, v.y, 0.0)));
    }
    if bounds.is_empty() {
        return None;
    }
    let view = framed.unwrap_or_else(|| View::fit(&bounds, width, height, 0.05));

    // Z-buffered shaded pass over the cached tessellated faces.
    let light = Vec3::new(0.5, 0.5, 0.707).normalized();
    let mut raster = PreviewRaster::new(width as usize, height as usize);
    // Bound the per-triangle bounding-box work with a generous per-pixel
    // allowance: dense tessellations scan many overlapping bounding boxes.
    let mut remaining_tests = (width as usize).saturating_mul(height as usize).saturating_mul(64);
    'solids: for instance in &solids {
        let cadcraft_color::Rgb(r, g, b) = instance.rgb;
        for face in &instance.solid.faces {
            let corners = instance.place.face(face.corners);
            let c = &corners;
            let normal = (c[1] - c[0]).cross(c[2] - c[0]);
            if normal.len() < 1e-12 {
                continue;
            }
            let normal = normal.normalized();
            // Back-face culling: skip faces pointing away from the camera.
            // The view direction is `front`; a face is visible when its normal
            // has a positive component along the view direction (dot > 0).
            if normal.dot(front) <= 0.0 {
                continue;
            }
            let [r, g, b] = shade_rgb([r, g, b], face_shade(light, normal, mode), mode);
            let color = egui::Color32::from_rgb(r, g, b);
            let [p0, p1, p2, p3] = corners.map(|corner| {
                let (sx, sy) = view.to_screen(to_plane(corner));
                Vec3::new(f64::from(sx), f64::from(sy), corner.dot(front))
            });
            for tri in [[p0, p1, p2], [p0, p2, p3]] {
                if raster.triangle(tri, color, &mut remaining_tests).is_none() {
                    break 'solids; // budget exhausted: keep the partial image
                }
            }
        }
    }

    // Real crease/boundary edges over the shaded faces, projected through the
    // same camera, so orthographic views keep the part's true outlines.
    let edge_color = egui::Color32::from_rgb(0x38, 0x82, 0xd8);
    // The items of an array share their mesh, so its edges are found once.
    let mut known: std::collections::HashMap<usize, Vec<WireSegment>> = std::collections::HashMap::new();
    for instance in &solids {
        let edges = known.entry(std::ptr::from_ref(instance.solid) as usize).or_insert_with(|| {
            let mut edges = Vec::new();
            solid_edges(instance.solid, &mut edges);
            edges
        });
        for seg in edges.iter() {
            let project = |corner: &Vec3| {
                let (sx, sy) = view.to_screen(to_plane(*corner));
                Vec3::new(f64::from(sx), f64::from(sy), corner.dot(front))
            };
            raster.line(project(&instance.place.point(seg.a)), project(&instance.place.point(seg.b)), edge_color);
        }
    }

    // Composite: background, solid pixels, then the camera-projected 2D list.
    let options = cadcraft_render::raster::RasterOptions::default();
    let mut pm = tiny_skia::Pixmap::new(width, height)?;
    pm.fill(tiny_skia::Color::from_rgba8(options.background.0, options.background.1, options.background.2, 255));
    for (index, pixel) in raster.pixels.iter().enumerate() {
        let (r, g, b, a) = (pixel.r(), pixel.g(), pixel.b(), pixel.a());
        if a == 0 {
            continue;
        }
        // tiny-skia stores premultiplied RGBA; egui colors here are opaque or
        // transparent, but premultiply defensively for any partial alpha.
        let premultiply = |c: u8| (u16::from(c) * u16::from(a) / 255) as u8;
        let (r, g, b) = if a == 255 { (r, g, b) } else { (premultiply(r), premultiply(g), premultiply(b)) };
        if let Some(px) = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, a) {
            pm.pixels_mut()[index] = px;
        }
    }
    let mut projected = list.clone();
    for v in projected.verts.iter_mut().chain(&mut projected.tris) {
        *v = to_plane(Vec3::new(v.x, v.y, 0.0));
    }
    cadcraft_render::raster::render_into(&mut pm, &projected, &view, &options);
    Some(pm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadcraft_engine::Session;
    use serde_json::json;

    const BACKGROUND: [u8; 3] = [33, 40, 48];

    fn pixel(pm: &tiny_skia::Pixmap, x: u32, y: u32) -> [u8; 4] {
        let p = pm.pixels()[y as usize * pm.width() as usize + x as usize];
        [p.red(), p.green(), p.blue(), p.alpha()]
    }

    fn is_background(px: [u8; 4]) -> bool {
        px[..3] == BACKGROUND && px[3] == 255
    }

    fn render(session: &Session, preset: &str, w: u32, h: u32) -> tiny_skia::Pixmap {
        let doc = session.doc().unwrap();
        let list = cadcraft_render::build(doc, &cadcraft_doc::Space::Model, &cadcraft_render::Options { skip_solids: true, ..Default::default() });
        let mut camera = OrbitCamera::default();
        camera.set_preset(preset);
        render_spatial(doc, &list, &camera, Visual3dMode::Shaded, w, h, None).expect("spatial render")
    }

    #[test]
    fn solids_render_as_real_shaded_geometry_not_bbox_outline() {
        let mut session = Session::new();
        session.execute("solid.box", &json!({"size":[60,40,5]})).unwrap();
        let pm = render(&session, "top", 200, 200);
        // A filled silhouette: the box top face covers most of the fitted area.
        let mut filled = 0;
        let mut colors = std::collections::BTreeSet::new();
        for y in 0..pm.height() {
            for x in 0..pm.width() {
                let px = pixel(&pm, x, y);
                if !is_background(px) {
                    filled += 1;
                    colors.insert((px[0], px[1], px[2]));
                }
            }
        }
        // A bbox outline would mark only its perimeter (~1200 px at this size);
        // the real top face fills tens of thousands of pixels.
        assert!(filled > 5000, "filled pixels: {filled}");
        assert!(!colors.is_empty());
        assert!(is_background(pixel(&pm, 2, 2)), "corners stay background");
    }

    #[test]
    fn through_bore_is_visible_from_top() {
        let mut session = Session::new();
        let plate = session.execute("solid.box", &json!({"size":[60,40,5]})).unwrap();
        let drill = session.execute("solid.cylinder", &json!({"center":[30,20,0],"radius":6,"height":5})).unwrap();
        session.execute("solid.subtract", &json!({"target":plate["handle"],"tool":drill["handle"],"delete_operands":true})).unwrap();
        let pm = render(&session, "top", 200, 200);
        // The bore goes through Z: the image centre must show the background.
        assert!(is_background(pixel(&pm, 100, 100)), "through bore must expose the background");
        // And material must surround it.
        assert!(!is_background(pixel(&pm, 100, 40)), "plate material around the bore");
    }

    #[test]
    fn isometric_view_shows_multiple_shades() {
        let mut session = Session::new();
        session.execute("solid.box", &json!({"size":[60,40,20]})).unwrap();
        let pm = render(&session, "swiso", 200, 200);
        let mut colors = std::collections::BTreeSet::new();
        for y in 0..pm.height() {
            for x in 0..pm.width() {
                let px = pixel(&pm, x, y);
                if !is_background(px) {
                    colors.insert((px[0], px[1], px[2]));
                }
            }
        }
        // The light is symmetric in X/Y, so the two visible side faces share a
        // shade: the top face and the sides must still differ (>= 2 colors),
        // which a flat bounding-box rectangle could never produce.
        assert!(colors.len() >= 2, "isometric view must shade distinct faces: {} colors: {:?}", colors.len(), colors);
    }

    #[test]
    fn drawings_without_solids_keep_the_2d_path() {
        let mut session = Session::new();
        session.execute("line", &json!({"points":[[0,0],[10,10]]})).unwrap();
        assert!(!has_solids(session.doc().unwrap()));
        session.execute("solid.sphere", &json!({"center":[0,0,0],"radius":5})).unwrap();
        assert!(has_solids(session.doc().unwrap()));
    }
}

#[cfg(test)]
mod block_solid_tests {
    use super::*;
    use cadcraft_engine::Session;
    use cadcraft_geom::OrbitCamera;
    use serde_json::json;

    fn render(s: &Session) -> Vec<u8> {
        let doc = s.doc().unwrap();
        let list = cadcraft_render::build(doc, &cadcraft_doc::Space::Model, &cadcraft_render::Options { skip_solids: true, ..Default::default() });
        let mut camera = OrbitCamera::default();
        camera.set_preset("swiso");
        render_spatial(doc, &list, &camera, Visual3dMode::Shaded, 200, 200, None).expect("spatial render").data().to_vec()
    }

    /// Prisms in a block inside a block, one of them mirrored, draw as the same prisms loose.
    #[test]
    fn solids_in_nested_and_mirrored_blocks_render_like_loose_ones() {
        let prisms = |s: &mut Session| {
            let a = s.execute("solid.box", &json!({"origin": [0, 0, 0], "size": [10, 10, 5]})).unwrap()["handle"].clone();
            let b = s.execute("solid.box", &json!({"origin": [15, 0, 0], "size": [4, 20, 9]})).unwrap()["handle"].clone();
            vec![a, b]
        };
        let mut loose = Session::new();
        prisms(&mut loose);
        let mut nested = Session::new();
        let hs = prisms(&mut nested);
        nested.execute("block", &json!({"name": "INNER", "base": [0, 0], "handles": hs, "keep": "delete"})).unwrap();
        let inner = nested.execute("insert", &json!({"name": "INNER", "at": [0, 0]})).unwrap()["handle"].clone();
        nested.execute("block", &json!({"name": "OUTER", "base": [0, 0], "handles": [inner], "keep": "delete"})).unwrap();
        nested.execute("insert", &json!({"name": "OUTER", "at": [0, 0]})).unwrap();
        assert!(has_solids(nested.doc().unwrap()));
        assert_eq!(render(&nested), render(&loose));

        let mut mirrored = Session::new();
        let hs = prisms(&mut mirrored);
        mirrored.execute("block", &json!({"name": "INNER", "base": [0, 0], "handles": hs, "keep": "delete"})).unwrap();
        mirrored.execute("insert", &json!({"name": "INNER", "at": [0, 0], "scale": [-1, 1]})).unwrap();
        let mut loose = Session::new();
        loose.execute("solid.box", &json!({"origin": [-10, 0, 0], "size": [10, 10, 5]})).unwrap();
        loose.execute("solid.box", &json!({"origin": [-19, 0, 0], "size": [4, 20, 9]})).unwrap();
        assert_eq!(render(&mirrored), render(&loose));
    }

    #[test]
    fn a_solid_array_counts_in_3d_extents_with_its_levels() {
        let mut s = Session::new();
        let h = s.execute("solid.box", &json!({"origin": [0, 0, 0], "size": [10, 10, 5]})).unwrap()["handle"].clone();
        s.execute("arrayrect", &json!({"handles": [h], "rows": 2, "cols": 2, "rowSpacing": 30, "colSpacing": 30, "levels": 3, "levelSpacing": 20}))
            .unwrap();
        let b = s.doc().unwrap().extents3(&cadcraft_doc::Space::Model);
        assert_eq!((b.min.x, b.min.y, b.min.z, b.max.x, b.max.y, b.max.z), (0.0, 0.0, 0.0, 40.0, 40.0, 45.0));
    }
}
