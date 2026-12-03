//! Apparent intersections between a drafting ray and visible WCS lines.

use cadcraft_doc::{Drawing, EntityKind, Space};
use cadcraft_geom::{OrbitCamera, Vec2, Vec3, line_line_infinite};

use super::{SnapHit, mode, name_of};

const MIN_ANGLE_SINE: f64 = 1e-4;

/// Snap at the projected crossing of two visible finite LINE entities. INT requires
/// coincident WCS points. APP returns the point on the visible line nearer the camera.
pub fn projected_line_pair_intersection(
    doc: &Drawing,
    space: &Space,
    camera: &OrbitCamera,
    cursor: Vec2,
    aperture: f64,
    modes: u32,
) -> Option<SnapHit> {
    if !cursor.is_finite() || !aperture.is_finite() || aperture <= 0.0 || modes & mode::OFF != 0 {
        return None;
    }
    const MAX_NEAR_LINES: usize = 200;
    let mut near = Vec::new();
    for entity in doc.space(space)?.iter() {
        let EntityKind::Line(line) = &entity.kind else { continue };
        if !doc.is_visible(entity) {
            continue;
        }
        let a = camera.project_point(line.a);
        let b = camera.project_point(line.b);
        if a.is_finite()
            && b.is_finite()
            && a.x.min(b.x) - cursor.x <= aperture
            && cursor.x - a.x.max(b.x) <= aperture
            && a.y.min(b.y) - cursor.y <= aperture
            && cursor.y - a.y.max(b.y) <= aperture
        {
            near.push((a, b, line));
            if near.len() == MAX_NEAR_LINES {
                break;
            }
        }
    }

    let eye = camera.view_dir();
    let mut best = None;
    let mut nearest = f64::INFINITY;
    for (i, &(a, b, first)) in near.iter().enumerate() {
        for &(c, d, second) in near.iter().skip(i + 1) {
            let Some((crossing, t, u)) = line_line_infinite(a, b, c, d) else { continue };
            if !(0.0..=1.0).contains(&t) || !(0.0..=1.0).contains(&u) {
                continue;
            }
            let distance = crossing.dist(cursor);
            if !distance.is_finite() || distance > aperture || distance >= nearest {
                continue;
            }
            let pa = first.a + (first.b - first.a) * t;
            let pb = second.a + (second.b - second.a) * u;
            if !pa.is_finite() || !pb.is_finite() {
                continue;
            }
            let separation = (pa - pb).len();
            let tolerance = (1e-10 * (first.b - first.a).len().max((second.b - second.a).len())).clamp(1e-9, 1e-5);
            let option = if modes & mode::INT != 0 && separation <= tolerance {
                (mode::INT, pa)
            } else if modes & mode::APP != 0 {
                (mode::APP, if (pa - pb).dot(eye) >= 0.0 { pa } else { pb })
            } else {
                continue;
            };
            nearest = distance;
            best = Some(SnapHit {
                point: option.1.xy(),
                point3: Some(option.1),
                mode: option.0,
                name: name_of(option.0),
                viewport: None,
                deferred: None,
            });
        }
    }
    best
}

/// WCS foot on a finite visible line, measured from the drawing command's WCS base.
pub fn projected_perpendicular_to_line(
    doc: &Drawing,
    space: &Space,
    camera: &OrbitCamera,
    cursor: Vec2,
    aperture: f64,
    base: Vec3,
) -> Option<SnapHit> {
    if !base.is_finite() || !cursor.is_finite() || !aperture.is_finite() || aperture <= 0.0 {
        return None;
    }
    doc.space(space)?
        .iter()
        .filter(|entity| doc.is_visible(entity))
        .filter_map(|entity| {
            let EntityKind::Line(line) = &entity.kind else { return None };
            let axis = line.b - line.a;
            let length = axis.len();
            if !length.is_finite() || length <= 1e-12 {
                return None;
            }
            let direction = axis / length;
            let along = (base - line.a).dot(direction);
            if !(0.0..=length).contains(&along) {
                return None;
            }
            let point = line.a + direction * along;
            let distance = camera.project_point(point).dist(cursor);
            (distance <= aperture).then_some((distance, point))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, p)| SnapHit { point: p.xy(), point3: Some(p), mode: mode::PER, name: name_of(mode::PER), viewport: None, deferred: None })
}

/// Snap the current LINE ray to a crossing in the view. The aperture and cursor are in
/// camera coordinates. The chosen WCS point belongs to the existing line at the projected
/// crossing, so it shares the ray's screen position and the existing line's depth.
pub fn projected_apparent_line_intersection(
    doc: &Drawing,
    space: &Space,
    camera: &OrbitCamera,
    cursor: Vec2,
    aperture: f64,
    start: Vec3,
    toward: Vec3,
) -> Option<SnapHit> {
    let direction = toward - start;
    let length = direction.len();
    if !cursor.is_finite() || !aperture.is_finite() || aperture <= 0.0 || !length.is_finite() || length <= 1e-12 {
        return None;
    }

    let (right, up) = (camera.right_dir(), camera.up_dir());
    let project_direction = |d: Vec3| Vec2::new(d.dot(right), d.dot(up));
    let project = |p: Vec3| project_direction(p - camera.target);
    let origin = project(start);
    let ray = project_direction(direction) / length;
    let ray_length = ray.len();
    if !origin.is_finite() || !ray_length.is_finite() || ray_length < MIN_ANGLE_SINE {
        return None;
    }
    let ray = ray / ray_length;
    let from_origin = cursor - origin;
    let ray_distance = if from_origin.dot(ray) < 0.0 { from_origin.len() } else { ray.cross(from_origin).abs() };
    if !ray_distance.is_finite() || ray_distance > aperture {
        return None;
    }

    let mut best = None;
    let mut nearest = f64::INFINITY;
    for entity in doc.space(space)?.iter() {
        let EntityKind::Line(line) = &entity.kind else { continue };
        if !doc.is_visible(entity) {
            continue;
        }
        let a = project(line.a);
        let b = project(line.b);
        // A finite segment with a crossing inside the aperture must overlap its bounding square.
        if !a.is_finite()
            || !b.is_finite()
            || a.x.min(b.x) - cursor.x > aperture
            || cursor.x - a.x.max(b.x) > aperture
            || a.y.min(b.y) - cursor.y > aperture
            || cursor.y - a.y.max(b.y) > aperture
        {
            continue;
        }
        let segment = b - a;
        let projected_length = segment.len();
        if !projected_length.is_finite() || projected_length <= 1e-12 || ray.cross(segment).abs() < MIN_ANGLE_SINE * projected_length {
            continue;
        }
        let Some((crossing, along_ray, along_line)) = line_line_infinite(origin, origin + ray, a, b) else { continue };
        if !along_ray.is_finite() || along_ray <= 0.0 || !(-1e-9..=1.0 + 1e-9).contains(&along_line) {
            continue;
        }
        let distance = crossing.dist(cursor);
        if !distance.is_finite() || distance > aperture || distance >= nearest {
            continue;
        }
        let point3 = line.a + (line.b - line.a) * along_line;
        if point3.is_finite() {
            nearest = distance;
            best =
                Some(SnapHit { point: point3.xy(), point3: Some(point3), mode: mode::APP, name: name_of(mode::APP), viewport: None, deferred: None });
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;
    use serde_json::json;

    #[test]
    fn line_pair_snap_distinguishes_intersection_from_projected_crossing() {
        let crossing = Vec3::new(0.0, 0.0, 7.0);
        let x = Vec3::new(4.0, 0.0, 2.0);
        let y = Vec3::new(0.0, 5.0, 1.0);
        for camera in [OrbitCamera::default(), OrbitCamera { azimuth: 0.4, elevation: 0.8, ..Default::default() }] {
            for depth in [0.0, 5.0] {
                let mut session = Session::new();
                let other = crossing + camera.view_dir() * depth;
                for (center, axis) in [(crossing, x), (other, y)] {
                    let a = center - axis;
                    let b = center + axis;
                    session.execute("line", &json!({"points": [[a.x, a.y, a.z], [b.x, b.y, b.z]]})).unwrap();
                }
                let doc = session.doc().unwrap();
                let probe = camera.project_point(crossing);
                let hit = |mode| projected_line_pair_intersection(doc, &Space::Model, &camera, probe, 0.1, mode);
                if depth == 0.0 {
                    assert!(hit(mode::INT).unwrap().point3.unwrap().near(crossing, 1e-10));
                } else {
                    assert!(hit(mode::INT).is_none());
                }
                let apparent = hit(mode::APP).unwrap();
                assert_eq!(apparent.mode, mode::APP);
                assert!(apparent.point3.unwrap().near(other, 1e-10));
            }
        }
    }
}
