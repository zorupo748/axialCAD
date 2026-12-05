use std::collections::BTreeSet;
use std::f64::consts::PI;
use std::path::PathBuf;

use cadcraft_brep::{BooleanKind, BrepError, BrepSolid, EvaluateRecipe, FeatureOp, Recipe, SubtractOptions, TriangleMesh};
use cadcraft_geom::Vec3;

type SolidResult = Result<BrepSolid, BrepError>;

const O: Vec3 = Vec3::ZERO;
const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const Y: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);
const STOCK: Vec3 = Vec3::new(100.0, 100.0, 50.0);
const OFFSET: Vec3 = Vec3::new(25.0, -15.0, 10.0);

fn v(x: f64, y: f64, z: f64) -> Vec3 {
    Vec3::new(x, y, z)
}

fn stock() -> SolidResult {
    BrepSolid::box_dimensions(O, STOCK)
}

fn drill(bottom: f64, height: f64) -> SolidResult {
    BrepSolid::cylinder(v(50.0, 50.0, bottom), 10.0, height, Z)
}

fn cut(bottom: f64, height: f64) -> SolidResult {
    stock()?.subtract(&drill(bottom, height)?, SubtractOptions::default())
}

fn box_op(origin: Vec3, size: Vec3) -> FeatureOp {
    FeatureOp::Box { origin, size }
}

fn boolean_op(kind: BooleanKind, target_id: u64, tool_id: u64) -> FeatureOp {
    FeatureOp::Boolean { kind, target_id, tool_id, oversized: false }
}

fn recipe(ops: impl IntoIterator<Item = FeatureOp>) -> Recipe {
    let mut recipe = Recipe::new();
    for (index, op) in ops.into_iter().enumerate() {
        recipe.add_feature(index as u64 + 1, op);
    }
    recipe
}

#[derive(Clone, Copy)]
struct Geometry {
    min: Vec3,
    max: Vec3,
    volume: f64,
    area: f64,
    curved_area: f64,
    curved_volume: f64,
    radius: Option<f64>,
    curved_bounds: bool,
    shells: usize,
}

impl Geometry {
    fn planar(min: Vec3, max: Vec3, volume: f64, area: f64) -> Self {
        Self { min, max, volume, area, curved_area: 0.0, curved_volume: 0.0, radius: None, curved_bounds: false, shells: 1 }
    }

    fn cuboid(origin: Vec3, size: Vec3) -> Self {
        let Vec3 { x, y, z } = size;
        Self::planar(origin, origin + size, x * y * z, 2.0 * (x * y + x * z + y * z))
    }

    fn moved(self, delta: Vec3) -> Self {
        Self { min: self.min + delta, max: self.max + delta, ..self }
    }

    fn drilled(height: f64, through: bool) -> Self {
        let radial_area = PI * 100.0;
        let curved_area = 20.0 * PI * height + 2.0 * radial_area;
        Self {
            volume: 500_000.0 - radial_area * height,
            area: 40_000.0 + 20.0 * PI * height - if through { 2.0 * radial_area } else { 0.0 },
            curved_area,
            curved_volume: radial_area * height,
            radius: Some(10.0),
            ..Self::cuboid(O, STOCK)
        }
    }

    fn cylinder(center: Vec3, axis: Vec3, radius: f64, height: f64) -> Self {
        let unit = axis.normalized();
        let displacement = unit * height;
        let extent = |component: f64| radius * (1.0 - component * component).sqrt();
        let radial = v(extent(unit.x), extent(unit.y), extent(unit.z));
        let end = center + displacement;
        let area = 2.0 * PI * radius * (radius + height);
        Self {
            min: v(center.x.min(end.x), center.y.min(end.y), center.z.min(end.z)) - radial,
            max: v(center.x.max(end.x), center.y.max(end.y), center.z.max(end.z)) + radial,
            volume: PI * radius * radius * height,
            area,
            curved_area: area,
            curved_volume: PI * radius * radius * height,
            radius: Some(radius),
            curved_bounds: true,
            shells: 1,
        }
    }

    fn sphere(center: Vec3, radius: f64) -> Self {
        let volume = 4.0 * PI * radius * radius * radius / 3.0;
        let area = 4.0 * PI * radius * radius;
        Self {
            min: center - Vec3::new(radius, radius, radius),
            max: center + Vec3::new(radius, radius, radius),
            volume,
            area,
            curved_area: area,
            curved_volume: volume,
            radius: Some(radius),
            curved_bounds: true,
            shells: 1,
        }
    }

    fn volume_budget(self, tol: f64) -> f64 {
        // Bound chordal loss by the annulus between r and r - tol. For a cut,
        // the budget is based on the removed volume, independent of stock size.
        let chord = self.radius.map_or(0.0, |r| self.curved_volume * (1.0 - (1.0 - tol / r).max(0.0).powi(2)));
        1e-8 * self.volume + chord
    }
}

fn close(actual: f64, expected: f64, budget: f64) -> bool {
    actual.is_finite() && (actual - expected).abs() <= budget
}

fn bounds_match(min: Vec3, max: Vec3, expected: Geometry, tol: f64) -> bool {
    let budget = if expected.curved_bounds { tol } else { 1e-7 };
    min.is_finite()
        && max.is_finite()
        && [min.x, min.y, min.z, max.x, max.y, max.z]
            .into_iter()
            .zip([expected.min.x, expected.min.y, expected.min.z, expected.max.x, expected.max.y, expected.max.z])
            .all(|(actual, target)| close(actual, target, budget))
}

fn mesh_checks(mesh: &TriangleMesh, expected: Geometry, tol: f64, failures: &mut Vec<String>) {
    let topology = mesh.analyze_topology(1e-5);
    if !topology.all_finite || !mesh.is_finite() {
        failures.push("nonfinite mesh".into());
    }
    if topology.open_edges != 0 || topology.non_manifold_edges != 0 || topology.degenerate_faces != 0 || !topology.consistent_orientation {
        failures.push(format!(
            "topology open={} nonmanifold={} degenerate={} oriented={}",
            topology.open_edges, topology.non_manifold_edges, topology.degenerate_faces, topology.consistent_orientation
        ));
    }
    if !(4..=100_000).contains(&mesh.triangles.len()) || mesh.normals.len() != mesh.triangles.len() || topology.unique_vertex_count < 4 {
        failures.push("invalid mesh counts".into());
    }
    let bbox = mesh.bounding_box();
    if !bounds_match(bbox.min, bbox.max, expected, tol) {
        failures.push(format!("mesh bbox {bbox:?}"));
    }
    if topology.signed_volume <= 0.0 || !close(topology.signed_volume, expected.volume, expected.volume_budget(tol)) {
        failures.push(format!("signed mesh volume {:.9}", topology.signed_volume));
    }
    let mut area = 0.0;
    for (indices, normal) in mesh.triangles.iter().zip(&mesh.normals) {
        let [a, b, c] = indices.map(|index| mesh.positions.get(index).copied());
        let (Some(a), Some(b), Some(c)) = (a, b, c) else {
            failures.push("invalid vertex index".into());
            return;
        };
        let cross = (b - a).cross(c - a);
        let twice_area = cross.len();
        if !close(normal.len(), 1.0, 1e-8) || !close(normal.dot(cross / twice_area), 1.0, 1e-8) {
            failures.push("non-unit or mismatched triangle normal".into());
            return;
        }
        area += twice_area / 2.0;
    }
    let area_budget = 1e-8 * expected.area + expected.radius.map_or(0.0, |r| 2.0 * tol / r * expected.curved_area);
    if !close(area, expected.area, area_budget) {
        failures.push(format!("mesh area {area:.9}"));
    }
}

fn inspect(result: SolidResult, expected: Geometry, tol: f64) -> Vec<String> {
    let solid = match result {
        Ok(solid) => solid,
        Err(err) => return vec![format!("{err:?}")],
    };
    let mut failures = Vec::new();
    if solid.is_empty() || solid.boundaries_count() != expected.shells {
        failures.push(format!("shells {}", solid.boundaries_count()));
    }
    let bbox = solid.bounding_box();
    if !bounds_match(bbox.min, bbox.max, expected, 0.1) {
        failures.push(format!("solid bbox {bbox:?}"));
    }
    match solid.volume() {
        Ok(volume) if volume > 0.0 && close(volume, expected.volume, expected.volume_budget(0.02)) => {}
        Ok(volume) => failures.push(format!("solid volume {volume:.9}")),
        Err(err) => failures.push(format!("volume error {err:?}")),
    }
    match solid.triangulate(tol) {
        Ok(mesh) => mesh_checks(&mesh, expected, tol, &mut failures),
        Err(err) => failures.push(format!("triangulation error {err:?}")),
    }
    failures
}

struct Matrix {
    counts: [usize; 4],
    ids: BTreeSet<String>,
    failures: Vec<String>,
}

#[derive(Clone, Copy)]
enum Category {
    Works,
    Defect,
    Unavailable,
    Rejected,
}

impl Matrix {
    fn record(&mut self, id: &str, category: Category, actual: Vec<String>, expected: &[&str]) {
        assert!(self.ids.insert(id.into()), "duplicate qualification case {id}");
        self.counts[category as usize] += 1;
        eprintln!("{id} ({}) {actual:?}", ['a', 'b', 'c', 'd'][category as usize]);
        if actual != expected {
            self.failures.push(format!("{id} expected {expected:?}, found {actual:?}"));
        }
    }

    fn solid(&mut self, id: &str, result: SolidResult, expected: Geometry) {
        self.record(id, Category::Works, inspect(result, expected, 0.02), &[]);
    }

    fn expect_error<T>(&mut self, id: &str, result: Result<T, BrepError>, category: Category, expected: BrepError) {
        let actual = match result {
            Ok(_) => "accepted".to_string(),
            Err(err) => format!("{err:?}"),
        };
        self.record(id, category, vec![actual], &[&format!("{expected:?}")]);
    }

    fn source_audit(&mut self, id: &str, absent: bool) {
        self.record(id, Category::Unavailable, vec![if absent { "unavailable".into() } else { "API now present".into() }], &["unavailable"]);
    }
}

fn extrude(profile: &[(f64, f64)], direction: Vec3) -> SolidResult {
    let points: Vec<_> = profile.iter().map(|&(x, y)| v(x, y, 0.0)).collect();
    BrepSolid::extrude(&points, direction)
}

const RECT: &[(f64, f64)] = &[(0.0, 0.0), (12.0, 0.0), (12.0, 8.0), (0.0, 8.0)];

fn primitives(m: &mut Matrix) {
    for (id, origin, size) in [
        ("K01", v(-3.0, 2.0, 4.0), v(12.0, 8.0, 5.0)),
        ("K02", O, v(0.1, 0.1, 0.1)),
        ("K03", v(-100.0, 50.0, 20.0), v(1000.0, 500.0, 250.0)),
        ("K04", O, v(10.0, 8.0, 0.025)),
    ] {
        m.solid(id, BrepSolid::box_dimensions(origin, size), Geometry::cuboid(origin, size));
    }
    for (id, axis) in [("K05", X * 2.0), ("K06", -Y), ("K07", Z), ("K08", v(1.0, 2.0, 2.0))] {
        let center = v(3.0, -2.0, 5.0);
        m.solid(id, BrepSolid::cylinder(center, 10.0, 17.0, axis), Geometry::cylinder(center, axis, 10.0, 17.0));
    }
    m.solid("K09", extrude(RECT, Z * 5.0), Geometry::cuboid(O, v(12.0, 8.0, 5.0)));
    m.solid("K10", extrude(&[(0.0, 0.0), (8.0, 0.0), (5.0, 4.0), (0.0, 4.0)], Z * 3.0), Geometry::planar(O, v(8.0, 4.0, 3.0), 78.0, 118.0));
    let concave = &[(0.0, 0.0), (8.0, 0.0), (8.0, 2.0), (3.0, 2.0), (3.0, 6.0), (0.0, 6.0)];
    m.solid("K11", extrude(concave, Z * 4.0), Geometry::planar(O, v(8.0, 6.0, 4.0), 112.0, 168.0));
    m.solid(
        "K12",
        extrude(RECT, v(3.0, -4.0, -5.0)),
        Geometry::planar(v(0.0, -4.0, -5.0), v(15.0, 8.0, 0.0), 480.0, 192.0 + 24.0 * 41.0_f64.sqrt() + 16.0 * 34.0_f64.sqrt()),
    );
}

fn overlapping() -> SolidResult {
    BrepSolid::box_dimensions(v(6.0, 5.0, 4.0), v(10.0, 9.0, 8.0))
}

fn boolean_and_transforms(m: &mut Matrix) -> SolidResult {
    let a = BrepSolid::box_dimensions(O, v(10.0, 9.0, 8.0))?;
    let b = overlapping()?;
    m.solid("K13", a.union(&b), Geometry::planar(O, v(16.0, 14.0, 12.0), 1376.0, 872.0));
    let drilled = cut(-5.0, 60.0)?;
    m.solid("K14", Ok(drilled.clone()), Geometry::drilled(50.0, true));
    m.solid("K15", cut(30.0, 25.0), Geometry::drilled(20.0, false));
    m.solid("K16", a.intersect(&b), Geometry::cuboid(v(6.0, 5.0, 4.0), v(4.0, 4.0, 4.0)));
    let inside = BrepSolid::box_dimensions(v(2.0, 2.0, 2.0), v(3.0, 4.0, 5.0))?;
    // The strictly contained result should be the inner cuboid (volume 60).
    m.solid("K17", a.intersect(&inside), Geometry::cuboid(v(2.0, 2.0, 2.0), v(3.0, 4.0, 5.0)));
    m.expect_error("K18", cut(0.0, 50.0), Category::Defect, BrepError::NonTransversalIntersection(
        "boolean difference failed: tool and target have coplanar or non-transversal faces. Ensure cutting tools extend through boundaries (through-cut tool oversizing).".into()));
    for (id, bottom, height) in
        [("K57-bottom-cap", 0.0, 25.0), ("K58-top-cap", 25.0, 25.0), ("K59-both-caps", 0.0, 50.0), ("K60-neither-cap", -5.0, 60.0)]
    {
        match cut(bottom, height) {
            Ok(solid) => eprintln!(
                "{id} clean: shells={} empty={} bbox={:?} volume={:?}",
                solid.boundaries_count(),
                solid.is_empty(),
                solid.bounding_box(),
                solid.volume(),
            ),
            Err(err) => eprintln!("{id} error: {err:?}"),
        }
    }
    let tangent = BrepSolid::box_dimensions(v(10.0, 9.0, 8.0), v(2.0, 3.0, 4.0))?;
    empty_intersection(m, "K19", a.intersect(&tangent));
    let remote = BrepSolid::box_dimensions(v(200.0, 200.0, 200.0), v(2.0, 3.0, 4.0))?;
    empty_intersection(m, "K20", a.intersect(&remote));
    empty_intersection(m, "K56", a.intersect(&remote)?.intersect(&a));
    let disjoint = Geometry { shells: 2, ..Geometry::planar(O, v(202.0, 203.0, 204.0), 744.0, 536.0) };
    m.solid("K53", a.union(&remote), disjoint);
    let geometry = Geometry::cuboid(O, v(10.0, 9.0, 8.0));
    m.solid("K21", a.translate(OFFSET), geometry.moved(OFFSET));
    let remote_origin = v(1_000_000.0, -2_000_000.0, 3_000_000.0);
    m.solid("K55", a.translate(remote_origin), geometry.moved(remote_origin));
    let back = v(-7.0, 4.0, 5.0);
    m.solid("K22", drilled.translate(OFFSET).and_then(|moved| moved.translate(back)), Geometry::drilled(50.0, true).moved(OFFSET + back));
    let moved_cut = stock()?.translate(OFFSET)?.subtract(&drill(-5.0, 60.0)?.translate(OFFSET)?, SubtractOptions::default());
    m.solid("K23", moved_cut, Geometry::drilled(50.0, true).moved(OFFSET));
    let thin = BrepSolid::box_dimensions(O, v(2.0, 2.0, 0.1))?;
    let tool = BrepSolid::box_dimensions(v(1.0, 1.0, 0.08), v(2.0, 2.0, 0.1))?;
    m.solid("K24", thin.intersect(&tool), Geometry::cuboid(v(1.0, 1.0, 0.08), v(1.0, 1.0, 0.02)));
    Ok(drilled)
}

fn empty_intersection(m: &mut Matrix, id: &str, result: SolidResult) {
    let actual = match result {
        Ok(solid) => match (solid.triangulate(0.02), solid.volume()) {
            (Ok(mesh), Ok(0.0))
                if solid.is_empty()
                    && solid.boundaries_count() == 0
                    && solid.bounding_box() == cadcraft_brep::Bounds3::EMPTY
                    && mesh.positions.is_empty()
                    && mesh.triangles.is_empty()
                    && mesh.normals.is_empty() =>
            {
                Vec::new()
            }
            state => vec![format!("expected empty intersection: shells={} {state:?}", solid.boundaries_count())],
        },
        Err(err) => vec![format!("{err:?}")],
    };
    m.record(id, Category::Works, actual, &[]);
}

fn persistence_and_exports(m: &mut Matrix, solid: BrepSolid) -> Result<(), Box<dyn std::error::Error>> {
    let move_op = FeatureOp::Translation { target_id: 1, delta: OFFSET };
    let tool = FeatureOp::Cylinder { center: v(50.0, 50.0, -5.0) + OFFSET, radius: 10.0, height: 60.0, axis: Z };
    let after_cut = FeatureOp::Translation { target_id: 4, delta: -OFFSET };
    m.solid(
        "K25",
        recipe([box_op(O, STOCK), move_op, tool, boolean_op(BooleanKind::Difference, 2, 3), after_cut]).evaluate(),
        Geometry::drilled(50.0, true),
    );
    let snapshot = solid.to_snapshot()?;
    assert_eq!(snapshot.format_version, cadcraft_brep::BREP_FORMAT_VERSION);
    assert_eq!(snapshot.kernel_revision, cadcraft_brep::KERNEL_REVISION);
    assert!(!snapshot.payload.is_empty());
    m.solid("K26", BrepSolid::from_snapshot(&snapshot), Geometry::drilled(50.0, true));

    let cylinder = BrepSolid::cylinder(O, 10.0, 17.0, Z)?;
    let geometry = Geometry::cylinder(O, Z, 10.0, 17.0);
    let fine = cylinder.triangulate(0.01)?;
    let coarse = cylinder.triangulate(0.5)?;
    let mut failures = inspect(Ok(cylinder), geometry, 0.01);
    mesh_checks(&coarse, geometry, 0.5, &mut failures);
    if fine.triangles.len() <= coarse.triangles.len()
        || (fine.signed_volume() - geometry.volume).abs() >= (coarse.signed_volume() - geometry.volume).abs()
    {
        failures.push("finer mesh fails refinement or convergence".into());
    }
    m.record("K27", Category::Works, failures, &[]);

    let geometry = Geometry::drilled(50.0, true);
    let mesh = solid.triangulate(0.02)?;
    let mut failures = inspect(Ok(solid.clone()), geometry, 0.02);
    let faces = solid.to_face3d_mesh(0.02)?;
    if faces.len() != mesh.triangles.len() {
        failures.push(format!("3DFACE count {} vs {}", faces.len(), mesh.triangles.len()));
    }
    // Test the bore axis against each upward or downward cap triangle.
    for face in &faces {
        let [a, b, c, last] = face.corners;
        assert!(face.corners.iter().all(|p| p.is_finite()));
        assert_eq!(last, c);
        assert_eq!(face.hidden_edges, 0);
        let radial = |p: Vec3| (p.x - 50.0).hypot(p.y - 50.0);
        let axis = v(50.0, 50.0, a.z);
        let side = |p: Vec3, q: Vec3| (q - p).cross(axis - p).z;
        let sides = [side(a, b), side(b, c), side(c, a)];
        let spans_axis = sides.iter().all(|&value| value >= 0.0) || sides.iter().all(|&value| value <= 0.0);
        let is_cap = (a.z - b.z).abs() < 1e-7 && (a.z - c.z).abs() < 1e-7 && (a.z.abs() < 1e-7 || (a.z - 50.0).abs() < 1e-7);
        if [a, b, c].into_iter().any(|p| radial(p) < 9.98) || (is_cap && spans_axis) {
            failures.push("3DFACE intrudes into bore".into());
            break;
        }
    }
    for cap in [0.0, 50.0] {
        let rim_vertices = mesh.positions.iter().filter(|p| (p.z - cap).abs() < 1e-7 && ((p.x - 50.0).hypot(p.y - 50.0) - 10.0).abs() < 1e-6).count();
        if rim_vertices < 8 {
            failures.push(format!("cap {cap} lacks circular rim: {rim_vertices}"));
        }
    }
    m.record("K28", Category::Works, failures, &[]);

    let exports = ExportDir::new()?;
    let stl = exports.0.join("stock.stl");
    let stock = stock()?;
    stock.export_stl_binary(&stl, 0.02)?;
    let bytes = std::fs::read(stl)?;
    let mut header = [0; 80];
    header[..19].copy_from_slice(b"axialCAD binary STL");
    assert_eq!(bytes[..80], header);
    let n = u32::from_le_bytes(bytes[80..84].try_into()?) as usize;
    assert_eq!(n, 12);
    assert_eq!(bytes.len(), 84 + 50 * n);
    let mut serialized = TriangleMesh::default();
    for record in bytes[84..].as_chunks::<50>().0 {
        let coordinates = record[..48].as_chunks::<4>().0;
        let coordinate = |index: usize| f64::from(f32::from_le_bytes(coordinates[index]));
        let point = |index: usize| v(coordinate(index), coordinate(index + 1), coordinate(index + 2));
        serialized.normals.push(point(0));
        let base = serialized.positions.len();
        serialized.positions.extend([point(3), point(6), point(9)]);
        serialized.triangles.push([base, base + 1, base + 2]);
        assert_eq!(record[48..], [0, 0]);
    }
    let mut failures = inspect(Ok(stock), Geometry::cuboid(O, STOCK), 0.02);
    mesh_checks(&serialized, Geometry::cuboid(O, STOCK), 0.02, &mut failures);
    m.record("K29", Category::Works, failures, &[]);

    let step = exports.0.join("hole.step");
    solid.export_step(&step)?;
    let step = std::fs::read_to_string(step)?;
    let mut lines = step.lines().map(str::trim).filter(|line| !line.is_empty());
    assert_eq!(lines.next(), Some("ISO-10303-21;"));
    assert_eq!(lines.next_back(), Some("END-ISO-10303-21;"));
    let (header, data) = step.split_once("\nDATA;").expect("STEP DATA section");
    assert!(header.contains("\nHEADER;") && header.contains("FILE_SCHEMA(") && header.contains("ENDSEC;"));
    let (data, trailer) = data.split_once("ENDSEC;").expect("terminated DATA section");
    assert_eq!(trailer.trim(), "END-ISO-10303-21;");
    assert!(truck_stepio::r#in::Table::from_step(&step).is_some(), "STEP Part 21 parser rejected export");
    let mut ids = BTreeSet::new();
    let mut references = BTreeSet::new();
    for entry in data.split(';').map(str::trim).filter(|entry| !entry.is_empty()) {
        let (id, value) = entry.strip_prefix('#').and_then(|entry| entry.split_once('=')).expect("STEP entity assignment");
        assert!(ids.insert(id.trim().parse::<u64>()?), "duplicate STEP ID {id}");
        assert!(value.trim_end().ends_with(')'), "incomplete STEP assignment {id}");
        for reference in value.split('#').skip(1) {
            let digits = reference.trim_start().split(|c: char| !c.is_ascii_digit()).next().expect("reference digits");
            references.insert(digits.parse::<u64>()?);
        }
    }
    assert!(ids.len() > 50 && !references.is_empty() && references.is_subset(&ids));
    assert!(data.contains("MANIFOLD_SOLID_BREP") && !data.contains("NaN"));
    m.solid("K30", Ok(solid), geometry);
    Ok(())
}

struct ExportDir(PathBuf);

impl ExportDir {
    fn new() -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("axialcad-kernel-qualification-{}", std::process::id()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for ExportDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rejected_and_unavailable(m: &mut Matrix) -> Result<(), BrepError> {
    let invalid = |message: &str| BrepError::InvalidGeometry(message.into());
    m.expect_error(
        "K31",
        BrepSolid::box_dimensions(O, v(1.0, 0.0, 2.0)),
        Category::Rejected,
        invalid("box dimensions must be strictly positive, got size=(1, 0, 2)"),
    );
    m.expect_error(
        "K32",
        BrepSolid::box_dimensions(O, v(-1.0, 2.0, 3.0)),
        Category::Rejected,
        invalid("box dimensions must be strictly positive, got size=(-1, 2, 3)"),
    );
    m.expect_error("K33", BrepSolid::box_dimensions(v(f64::NAN, 0.0, 0.0), STOCK), Category::Rejected, invalid("origin and size must be finite"));
    m.expect_error("K34", BrepSolid::cylinder(O, 1.0, f64::INFINITY, Z), Category::Rejected, invalid("cylinder parameters must be finite"));
    m.expect_error("K35", BrepSolid::cylinder(O, 0.0, 2.0, Z), Category::Rejected, invalid("radius must be positive, got 0"));
    m.expect_error("K36", BrepSolid::cylinder(O, 1.0, -2.0, Z), Category::Rejected, invalid("height must be positive, got -2"));
    m.expect_error("K37", BrepSolid::cylinder(O, 1.0, 2.0, O), Category::Rejected, invalid("cylinder axis vector must be non-zero"));
    m.expect_error(
        "K38",
        extrude(&[(0.0, 0.0), (1.0, 0.0)], Z),
        Category::Rejected,
        invalid("extrusion profile requires at least 3 vertices, got 2"),
    );
    m.expect_error(
        "K39",
        extrude(&[(0.0, 0.0), (1.0, 1.0), (2.0, 2.0)], Z),
        Category::Rejected,
        invalid("extrusion profile has degenerate zero area or collinear vertices"),
    );
    m.expect_error("K40", extrude(RECT, O), Category::Rejected, invalid("extrusion direction must be non-zero and finite"));
    m.expect_error(
        "K54",
        extrude(&[(0.0, 0.0), (12.0, 0.0), (12.0, 8.0), (0.0, 8.0), (0.0, 0.0)], Z),
        Category::Rejected,
        invalid("extrusion profile self-intersects: polygon has zero-length edge between consecutive vertices 0 and 4"),
    );
    m.expect_error(
        "K41",
        extrude(RECT, X),
        Category::Rejected,
        invalid("extrusion direction cannot be coplanar with profile plane (would create zero-volume solid)"),
    );
    m.expect_error("K42", Recipe::new().evaluate(), Category::Rejected, invalid("empty recipe cannot be evaluated"));
    m.expect_error(
        "K43",
        recipe([box_op(O, STOCK), boolean_op(BooleanKind::Union, 9, 1)]).evaluate(),
        Category::Rejected,
        invalid("boolean target feature id 9 not found"),
    );
    m.expect_error(
        "K44",
        recipe([box_op(O, STOCK), boolean_op(BooleanKind::Union, 1, 9)]).evaluate(),
        Category::Rejected,
        invalid("boolean tool feature id 9 not found"),
    );
    let solid = stock()?;
    m.expect_error("K45", solid.triangulate(0.0), Category::Rejected, invalid("meshing tolerance must be positive and finite, got 0"));
    m.expect_error("K46", solid.triangulate(f64::NAN), Category::Rejected, invalid("meshing tolerance must be positive and finite, got NaN"));
    m.expect_error(
        "K47",
        solid.triangulate(0.005),
        Category::Rejected,
        BrepError::NumericalConvergenceFailed(
            "tolerance 0.005 is finer than safe limit 0.01; kernel intersection solver may fail to converge".into(),
        ),
    );
    let mut snapshot = solid.to_snapshot()?;
    snapshot.format_version += 1;
    m.expect_error(
        "K48",
        BrepSolid::from_snapshot(&snapshot),
        Category::Rejected,
        BrepError::UnsupportedKernelVersion { expected: "format version 1".into(), actual: "format version 2".into() },
    );
    let sphere_center = v(7.0, -4.0, 2.0);
    let sphere_radius = 3.0;
    m.solid(
        "K49",
        recipe([FeatureOp::Sphere { center: sphere_center, radius: sphere_radius }]).evaluate(),
        Geometry::sphere(sphere_center, sphere_radius),
    );
    // The Rust point-list API closes the ring by design. An open entity cannot
    // be represented by that input type. Check the command boundary separately.
    let brep = include_str!("../src/solid.rs");
    let engine = include_str!("../../engine/src/cmd/solids.rs");
    m.source_audit(
        "K50",
        brep.contains("next_idx = (i + 1) % vertices.len()") && engine.contains("if !poly.closed") && engine.contains("if !p3.closed"),
    );
    m.solid(
        "K51",
        recipe([
            box_op(O, v(2.0, 3.0, 4.0)),
            FeatureOp::Rotation { target_id: 1, origin: O, axis: Z, angle: PI / 2.0 },
            FeatureOp::Scale { target_id: 2, origin: O, factor: 2.0 },
            FeatureOp::Mirror { target_id: 3, origin: O, normal: X },
        ])
        .evaluate(),
        Geometry::cuboid(O, v(6.0, 4.0, 8.0)),
    );
    let doc = include_str!("../../doc/src/solid3d.rs");
    m.source_audit(
        "K52",
        ["revolve", "fillet", "chamfer", "shell"].iter().all(|op| !brep.contains(&format!("pub fn {op}(")))
            && ["Revolve", "Fillet", "Chamfer", "Shell"].iter().all(|op| !doc.contains(&format!("{op} {{"))),
    );
    Ok(())
}

#[test]
fn kernel_qualification() -> Result<(), Box<dyn std::error::Error>> {
    let mut matrix = Matrix { counts: [0; 4], ids: BTreeSet::new(), failures: Vec::new() };
    primitives(&mut matrix);
    let drilled = boolean_and_transforms(&mut matrix)?;
    persistence_and_exports(&mut matrix, drilled)?;
    rejected_and_unavailable(&mut matrix)?;
    let [a, b, c, d] = matrix.counts;
    let implemented = a + b + d;
    let total = implemented + c;
    eprintln!("qualification total={total} (a)={a} (b)={b} (c)={c} (d)={d} implemented={}/{implemented} matrix={}/{total}", a + d, a + d);
    assert_eq!(matrix.counts, [34, 1, 2, 19]);
    assert!(matrix.failures.is_empty(), "{}", matrix.failures.join("\n"));
    Ok(())
}
