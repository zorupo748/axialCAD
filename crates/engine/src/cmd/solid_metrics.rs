//! Exact metrics for primitive solids followed by rigid, mirror, or uniform-scale transforms.

use cadcraft_doc::Bounds3;
use cadcraft_geom::Vec3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Primitive {
    Box { origin: Vec3, size: Vec3 },
    Cylinder { center: Vec3, radius: f64, height: f64, axis: Vec3 },
    Sphere { center: Vec3, radius: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Transform {
    Translation { delta: Vec3 },
    Rotation { origin: Vec3, axis: Vec3, angle: f64 },
    Scale { origin: Vec3, factor: f64 },
    Mirror { origin: Vec3, normal: Vec3 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AnalyticalMetrics {
    pub(crate) volume: f64,
    pub(crate) surface_area: f64,
    pub(crate) bounds: Bounds3,
}

#[inline]
fn finite_vec(v: Vec3) -> bool {
    v.is_finite()
}

fn unit_axis(axis: Vec3) -> Option<Vec3> {
    if !finite_vec(axis) {
        return None;
    }
    let len = axis.len();
    if !len.is_finite() || len <= 1e-12 {
        return None;
    }
    cadcraft_doc::solid3d::normalize_mirror_normal(axis)
}

fn unit_normal(normal: Vec3) -> Option<Vec3> {
    cadcraft_doc::solid3d::normalize_mirror_normal(normal)
}

fn reflect(p: Vec3, origin: Vec3, normal: Vec3) -> Vec3 {
    cadcraft_doc::solid3d::reflect_point_across_plane(p, origin, normal)
}

fn rotate(p: Vec3, origin: Vec3, axis: Vec3, angle: f64) -> Vec3 {
    cadcraft_doc::solid3d::rotate_point_around_axis(p, origin, axis, cadcraft_doc::solid3d::normalize_rotation_angle(angle))
}

fn transform_point(p: Vec3, transform: Transform) -> Option<Vec3> {
    match transform {
        Transform::Translation { delta } => {
            if !finite_vec(delta) {
                None
            } else {
                let result = p + delta;
                finite_vec(result).then_some(result)
            }
        }
        Transform::Rotation { origin, axis, angle } => {
            let axis = unit_axis(axis)?;
            if !finite_vec(origin) || !angle.is_finite() {
                return None;
            }
            let result = rotate(p, origin, axis, angle);
            finite_vec(result).then_some(result)
        }
        Transform::Scale { origin, factor } => {
            if !finite_vec(origin) || !factor.is_finite() || factor <= 0.0 {
                None
            } else {
                let result = cadcraft_doc::solid3d::scale_point_about(p, origin, factor);
                finite_vec(result).then_some(result)
            }
        }
        Transform::Mirror { origin, normal } => {
            let normal = unit_normal(normal)?;
            if !finite_vec(origin) {
                return None;
            }
            let result = reflect(p, origin, normal);
            finite_vec(result).then_some(result)
        }
    }
}

pub(crate) fn analytical_metrics(primitive: Primitive, transforms: &[Transform]) -> Option<AnalyticalMetrics> {
    match primitive {
        Primitive::Box { origin, size } => box_metrics(origin, size, transforms),
        Primitive::Cylinder { center, radius, height, axis } => cylinder_metrics(center, radius, height, axis, transforms),
        Primitive::Sphere { center, radius } => sphere_metrics(center, radius, transforms),
    }
}

fn box_metrics(origin: Vec3, size: Vec3, transforms: &[Transform]) -> Option<AnalyticalMetrics> {
    if !finite_vec(origin) || !finite_vec(size) || size.x <= 1e-9 || size.y <= 1e-9 || size.z <= 1e-9 {
        return None;
    }
    let mut corners = [
        origin,
        Vec3::new(origin.x + size.x, origin.y, origin.z),
        Vec3::new(origin.x, origin.y + size.y, origin.z),
        Vec3::new(origin.x, origin.y, origin.z + size.z),
        Vec3::new(origin.x + size.x, origin.y + size.y, origin.z),
        Vec3::new(origin.x + size.x, origin.y, origin.z + size.z),
        Vec3::new(origin.x, origin.y + size.y, origin.z + size.z),
        origin + size,
    ];
    if corners.iter().any(|corner| !finite_vec(*corner)) {
        return None;
    }
    let mut scale_squared = 1.0;
    let mut scale_cubed = 1.0;
    for transform in transforms {
        if let Transform::Scale { factor, .. } = transform {
            if !factor.is_finite() || *factor <= 0.0 {
                return None;
            }
            scale_squared *= *factor * *factor;
            scale_cubed *= *factor * *factor * *factor;
        }
        for corner in &mut corners {
            *corner = transform_point(*corner, *transform)?;
        }
    }
    let mut bounds = Bounds3::EMPTY;
    for corner in corners {
        bounds.add_point(corner);
    }
    let base_area = 2.0 * (size.x * size.y + size.y * size.z + size.z * size.x);
    let base_volume = size.x * size.y * size.z;
    let volume = base_volume * scale_cubed;
    let surface_area = base_area * scale_squared;
    if !volume.is_finite() || !surface_area.is_finite() || !bounds.min.is_finite() || !bounds.max.is_finite() {
        return None;
    }
    Some(AnalyticalMetrics { volume, surface_area, bounds })
}

fn cylinder_metrics(center: Vec3, radius: f64, height: f64, axis: Vec3, transforms: &[Transform]) -> Option<AnalyticalMetrics> {
    if !finite_vec(center) || !radius.is_finite() || radius <= 1e-9 || !height.is_finite() || height <= 1e-9 {
        return None;
    }
    let axis = unit_axis(axis)?;
    let mut start = center;
    let mut end = center + axis * height;
    let mut radius = radius;
    for transform in transforms {
        if let Transform::Scale { factor, .. } = transform {
            if !factor.is_finite() || *factor <= 0.0 {
                return None;
            }
            radius *= *factor;
            if !radius.is_finite() {
                return None;
            }
        }
        start = transform_point(start, *transform)?;
        end = transform_point(end, *transform)?;
    }
    let axis_delta = end - start;
    let height = axis_delta.len();
    let axis = unit_axis(axis_delta)?;
    if !height.is_finite() || height <= 1e-9 {
        return None;
    }
    let pi = std::f64::consts::PI;
    let volume = pi * radius * radius * height;
    let surface_area = 2.0 * pi * radius * (height + radius);
    let radial = Vec3::new(
        radius * (1.0 - axis.x * axis.x).max(0.0).sqrt(),
        radius * (1.0 - axis.y * axis.y).max(0.0).sqrt(),
        radius * (1.0 - axis.z * axis.z).max(0.0).sqrt(),
    );
    let low = Vec3::new(start.x.min(end.x), start.y.min(end.y), start.z.min(end.z));
    let high = Vec3::new(start.x.max(end.x), start.y.max(end.y), start.z.max(end.z));
    let bounds = Bounds3::new(low - radial, high + radial);
    if !volume.is_finite() || !surface_area.is_finite() || !bounds.min.is_finite() || !bounds.max.is_finite() {
        return None;
    }
    Some(AnalyticalMetrics { volume, surface_area, bounds })
}

fn sphere_metrics(center: Vec3, radius: f64, transforms: &[Transform]) -> Option<AnalyticalMetrics> {
    if !finite_vec(center) || !radius.is_finite() || radius <= 0.0 {
        return None;
    }
    let mut center = center;
    let mut radius = radius;
    for transform in transforms {
        match *transform {
            Transform::Translation { .. } | Transform::Rotation { .. } | Transform::Mirror { .. } => {
                center = transform_point(center, *transform)?;
            }
            Transform::Scale { origin, factor } => {
                if !finite_vec(origin) || !factor.is_finite() || factor <= 0.0 {
                    return None;
                }
                center = cadcraft_doc::solid3d::scale_point_about(center, origin, factor);
                radius *= factor;
                if !finite_vec(center) || !radius.is_finite() {
                    return None;
                }
            }
        }
    }
    let pi = std::f64::consts::PI;
    let surface_area = 4.0 * pi * radius * radius;
    let volume = surface_area * radius / 3.0;
    let radial = Vec3::new(radius, radius, radius);
    let bounds = Bounds3::new(center - radial, center + radial);
    if !volume.is_finite() || !surface_area.is_finite() || !bounds.min.is_finite() || !bounds.max.is_finite() {
        return None;
    }
    Some(AnalyticalMetrics { volume, surface_area, bounds })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_40x30x5_has_surface_area_3100() {
        let metrics = analytical_metrics(Primitive::Box { origin: Vec3::ZERO, size: Vec3::new(40.0, 30.0, 5.0) }, &[]).expect("box metrics");
        assert_eq!(metrics.volume, 6000.0);
        assert_eq!(metrics.surface_area, 3100.0);
    }

    #[test]
    fn box_chain_preserves_exact_volume_area_and_reports_transformed_bounds() {
        let transforms = [
            Transform::Translation { delta: Vec3::new(10.0, 20.0, 30.0) },
            Transform::Scale { origin: Vec3::ZERO, factor: 2.0 },
            Transform::Rotation { origin: Vec3::ZERO, axis: Vec3::new(0.0, 0.0, 1.0), angle: std::f64::consts::FRAC_PI_2 },
        ];
        let metrics = analytical_metrics(Primitive::Box { origin: Vec3::ZERO, size: Vec3::new(40.0, 30.0, 5.0) }, &transforms)
            .expect("transformed box metrics");
        assert_eq!(metrics.volume, 48000.0);
        assert_eq!(metrics.surface_area, 12400.0);
        let min = metrics.bounds.min;
        let max = metrics.bounds.max;
        for (actual, expected) in [min.x, min.y, min.z].into_iter().zip([-100.0, 20.0, 60.0]) {
            assert!((actual - expected).abs() < 1e-9);
        }
        for (actual, expected) in [max.x, max.y, max.z].into_iter().zip([-40.0, 100.0, 70.0]) {
            assert!((actual - expected).abs() < 1e-9);
        }
    }

    #[test]
    fn cylinder_transform_chain_scales_volume_area_and_bounds() {
        let transforms = [
            Transform::Rotation { origin: Vec3::ZERO, axis: Vec3::new(0.0, 0.0, 1.0), angle: std::f64::consts::FRAC_PI_2 },
            Transform::Scale { origin: Vec3::ZERO, factor: 2.0 },
        ];
        let metrics =
            analytical_metrics(Primitive::Cylinder { center: Vec3::ZERO, radius: 2.0, height: 10.0, axis: Vec3::new(1.0, 0.0, 0.0) }, &transforms)
                .expect("transformed cylinder metrics");
        assert!((metrics.volume - 320.0 * std::f64::consts::PI).abs() < 1e-12);
        assert!((metrics.surface_area - 192.0 * std::f64::consts::PI).abs() < 1e-12);
        let min = metrics.bounds.min;
        let max = metrics.bounds.max;
        for (actual, expected) in [min.x, min.y, min.z].into_iter().zip([-4.0, 0.0, -4.0]) {
            assert!((actual - expected).abs() < 1e-9);
        }
        for (actual, expected) in [max.x, max.y, max.z].into_iter().zip([4.0, 20.0, 4.0]) {
            assert!((actual - expected).abs() < 1e-9);
        }
    }

    #[test]
    fn sphere_transform_chain_scales_volume_area_and_bounds() {
        let transforms = [
            Transform::Translation { delta: Vec3::new(1.0, 2.0, 3.0) },
            Transform::Scale { origin: Vec3::ZERO, factor: 3.0 },
            Transform::Mirror { origin: Vec3::ZERO, normal: Vec3::new(1.0, 0.0, 0.0) },
        ];
        let metrics =
            analytical_metrics(Primitive::Sphere { center: Vec3::new(4.0, 5.0, 6.0), radius: 2.0 }, &transforms).expect("transformed sphere metrics");
        let radius = 6.0;
        let volume = 4.0 * std::f64::consts::PI * radius * radius * radius / 3.0;
        let area = 4.0 * std::f64::consts::PI * radius * radius;
        assert!((metrics.volume - volume).abs() < 1e-12);
        assert!((metrics.surface_area - area).abs() < 1e-12);
        assert_eq!(metrics.bounds.min, Vec3::new(-21.0, 15.0, 21.0));
        assert_eq!(metrics.bounds.max, Vec3::new(-9.0, 27.0, 33.0));
    }
}
