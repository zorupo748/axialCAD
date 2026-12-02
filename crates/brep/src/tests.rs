//! Regression tests and geometric validation suite for CADCraft B-Rep.

use std::collections::HashSet;

use cadcraft_geom::Vec3;

use crate::error::BrepError;
use crate::mesh::TriangleMesh;
use crate::recipe::{BooleanKind, EvaluateRecipe, FeatureOp, Recipe};
use crate::snapshot::{BREP_FORMAT_VERSION, KERNEL_REVISION};
use crate::solid::{BrepSolid, SubtractOptions};

#[test]
fn test_box_creation() {
    let b = BrepSolid::box_dimensions(Vec3::new(10.0, 20.0, 30.0), Vec3::new(100.0, 50.0, 25.0)).expect("box should succeed");
    let bbox = b.bounding_box();
    assert!((bbox.min.x - 10.0).abs() < 1e-4);
    assert!((bbox.min.y - 20.0).abs() < 1e-4);
    assert!((bbox.min.z - 30.0).abs() < 1e-4);
    assert!((bbox.max.x - 110.0).abs() < 1e-4);
    assert!((bbox.max.y - 70.0).abs() < 1e-4);
    assert!((bbox.max.z - 55.0).abs() < 1e-4);
    assert_eq!(b.boundaries_count(), 1);

    // Negative dimensions must fail gracefully
    let err = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(-10.0, 50.0, 25.0)).unwrap_err();
    assert!(matches!(err, BrepError::InvalidGeometry(_)));
}

#[test]
fn test_cylinder_creation() {
    let cyl = BrepSolid::cylinder(Vec3::new(0.0, 0.0, 0.0), 10.0, 50.0, Vec3::new(0.0, 0.0, 1.0)).expect("cylinder should succeed");
    let bbox = cyl.bounding_box();
    assert!((bbox.min.x - (-10.0)).abs() < 1.0);
    assert!((bbox.max.x - 10.0).abs() < 1.0);
    assert!((bbox.min.z - 0.0).abs() < 1e-4);
    assert!((bbox.max.z - 50.0).abs() < 1e-4);

    let vol = cyl.volume().expect("cylinder volume");
    let expected_vol = std::f64::consts::PI * 100.0 * 50.0;
    assert!((vol - expected_vol).abs() / expected_vol < 0.01);
}

#[test]
fn test_extrusion_closed_polygon() {
    let profile = vec![Vec3::new(10.0, 10.0, 0.0), Vec3::new(40.0, 10.0, 0.0), Vec3::new(40.0, 30.0, 0.0), Vec3::new(10.0, 30.0, 0.0)];
    let prism = BrepSolid::extrude(&profile, Vec3::new(0.0, 0.0, 25.0)).expect("extrusion should succeed");
    let vol = prism.volume().expect("prism volume");
    let expected_vol = 30.0 * 20.0 * 25.0; // 15,000.0
    assert!((vol - expected_vol).abs() / expected_vol < 0.01);
}

#[test]
fn test_extrusion_negative_direction_and_topology() {
    let profile = vec![Vec3::new(10.0, 10.0, 0.0), Vec3::new(40.0, 10.0, 0.0), Vec3::new(40.0, 30.0, 0.0), Vec3::new(10.0, 30.0, 0.0)];
    let prism = BrepSolid::extrude(&profile, Vec3::new(0.0, 0.0, -25.0)).expect("negative extrusion should succeed");
    let vol = prism.volume().expect("prism volume");
    let expected_vol = 30.0 * 20.0 * 25.0;
    assert!((vol - expected_vol).abs() / expected_vol < 0.01);

    let bbox = prism.bounding_box();
    assert!((bbox.min.z - (-25.0)).abs() < 1e-3);
    assert!((bbox.max.z - 0.0).abs() < 1e-3);

    let mesh = prism.triangulate(0.05).expect("triangulate");
    let topo = mesh.analyze_topology(1e-4);
    assert_eq!(topo.open_edges, 0, "must be a closed manifold solid");
    assert_eq!(topo.non_manifold_edges, 0, "must have zero non-manifold edges");
    assert_eq!(topo.degenerate_faces, 0, "must have zero degenerate faces");
    assert!(topo.consistent_orientation, "normal orientation must be consistent");
    assert!(topo.signed_volume > 0.0, "outward normals must give positive signed volume, got {}", topo.signed_volume);
}

#[test]
fn test_cw_and_inclined_extrusion_outward_normals_and_through_hole() {
    // Clockwise base polygon extruded in +Z and -Z must still produce outward normals (+volume)
    let cw = vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 30.0, 0.0), Vec3::new(40.0, 30.0, 0.0), Vec3::new(40.0, 0.0, 0.0)];
    let solid_pos = BrepSolid::extrude(&cw, Vec3::new(0.0, 0.0, 5.0)).expect("cw +Z extrude");
    let rep_pos = solid_pos.triangulate(0.05).expect("triangulate").validate_for_stl(1e-5).expect("valid STL mesh");
    assert!((rep_pos.signed_volume - 6000.0).abs() < 1e-2);

    let solid_neg = BrepSolid::extrude(&cw, Vec3::new(0.0, 0.0, -5.0)).expect("cw -Z extrude");
    let rep_neg = solid_neg.triangulate(0.05).expect("triangulate").validate_for_stl(1e-5).expect("valid STL mesh");
    assert!((rep_neg.signed_volume - 6000.0).abs() < 1e-2);

    // Inclined profile (tilted 30 degrees around X) extruded along its local normal
    let angle = std::f64::consts::FRAC_PI_6;
    let rot_x = |x: f64, y: f64| Vec3::new(x, y * angle.cos(), y * angle.sin());
    let inclined = vec![rot_x(0.0, 0.0), rot_x(40.0, 0.0), rot_x(40.0, 30.0), rot_x(0.0, 30.0)];
    let normal = Vec3::new(0.0, -angle.sin(), angle.cos()).normalized() * 5.0;
    let solid_inc = BrepSolid::extrude(&inclined, normal).expect("inclined extrude");
    let rep_inc = solid_inc.triangulate(0.05).expect("triangulate").validate_for_stl(1e-5).expect("inclined STL valid");
    assert!((rep_inc.signed_volume - 6000.0).abs() < 1e-2);

    // Standalone cylinder at tol=0.05
    let cyl_only = BrepSolid::cylinder(Vec3::new(20.0, 15.0, 0.0), 4.0, 5.0, Vec3::Z).expect("cyl only");
    let rep_cyl = cyl_only.triangulate(0.05).expect("triangulate cyl").validate_for_stl(1e-5).expect("standalone cylinder STL valid");
    assert!((rep_cyl.signed_volume - std::f64::consts::PI * 16.0 * 5.0).abs() < 2.0);

    // Extruded plate 40x30x5 with through-hole diameter 8mm (radius 4mm) at center (20, 15)
    let hole_cyl = BrepSolid::cylinder(Vec3::new(20.0, 15.0, -1.0), 4.0, 7.0, Vec3::Z).expect("hole cyl");
    let plate_hole = solid_pos.subtract(&hole_cyl, SubtractOptions::default()).expect("subtract hole");
    let rep_coarse = plate_hole.triangulate(0.25).expect("triangulate").validate_for_stl(1e-5).expect("valid STL at tol=0.25");
    let expected_vol = 40.0 * 30.0 * 5.0 - std::f64::consts::PI * 16.0 * 5.0;
    assert!((rep_coarse.signed_volume - expected_vol).abs() < 20.0, "got {}", rep_coarse.signed_volume);

    // Fine meshing at tol=0.05 now succeeds and produces a valid watertight STL mesh!
    let rep_fine = plate_hole.triangulate(0.05).expect("triangulate at 0.05").validate_for_stl(1e-5).expect("valid STL at tol=0.05");
    assert!((rep_fine.signed_volume - expected_vol).abs() < 10.0, "got {}", rep_fine.signed_volume);
}

#[test]
fn test_extrusion_validation_and_rejections() {
    // 1. Self-intersecting bowtie
    let bowtie_profile = vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(30.0, 20.0, 0.0), Vec3::new(0.0, 20.0, 0.0), Vec3::new(20.0, 0.0, 0.0)];
    let res = BrepSolid::extrude(&bowtie_profile, Vec3::new(0.0, 0.0, 25.0));
    assert!(res.is_err(), "bowtie profile must be rejected");
    let err = res.unwrap_err();
    assert!(matches!(err, BrepError::InvalidGeometry(_)), "expected InvalidGeometry, got {err:?}");
    let err_str = err.to_string();
    assert!(err_str.contains("self-intersects"), "must report self-intersection: {err_str}");

    // 2. Extrusion direction coplanar with profile plane
    let valid_profile = vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(30.0, 0.0, 0.0), Vec3::new(30.0, 20.0, 0.0), Vec3::new(0.0, 20.0, 0.0)];
    let coplanar_res = BrepSolid::extrude(&valid_profile, Vec3::new(10.0, 0.0, 0.0));
    assert!(coplanar_res.is_err(), "coplanar direction must be rejected");
    let err = coplanar_res.unwrap_err();
    assert!(matches!(err, BrepError::InvalidGeometry(_)));
    assert!(err.to_string().contains("coplanar"), "must mention coplanar: {err}");

    // 3. Degenerate collinear vertices (zero area)
    let collinear_profile = vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0), Vec3::new(20.0, 0.0, 0.0)];
    let col_res = BrepSolid::extrude(&collinear_profile, Vec3::new(0.0, 0.0, 10.0));
    assert!(col_res.is_err(), "collinear zero-area profile must be rejected");

    // 4. Non-planar 3D profile
    let nonplanar_profile = vec![
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(10.0, 0.0, 0.0),
        Vec3::new(10.0, 10.0, 0.0),
        Vec3::new(0.0, 10.0, 5.0), // z deviates significantly
    ];
    let np_res = BrepSolid::extrude(&nonplanar_profile, Vec3::new(0.0, 0.0, 10.0));
    assert!(np_res.is_err(), "non-planar profile must be rejected");
    assert!(np_res.unwrap_err().to_string().contains("coplanar"));
}

#[test]
fn test_disjoint_intersection() {
    let box_a = BrepSolid::box_dimensions(Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 10.0, 10.0)).expect("box a");
    let box_b = BrepSolid::box_dimensions(Vec3::new(100.0, 100.0, 100.0), Vec3::new(10.0, 10.0, 10.0)).expect("box b");
    let solid = box_a.intersect(&box_b).expect("disjoint intersection evaluation");
    assert!(solid.is_empty(), "disjoint intersection must be empty solid");
    assert_eq!(solid.boundaries_count(), 0);
}

#[test]
fn test_boolean_coplanar_rejection() {
    let cube = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(100.0, 100.0, 50.0)).expect("cube");
    // Coplanar cylinder sharing Z=0 and Z=50 faces
    let cyl = BrepSolid::cylinder(Vec3::new(50.0, 50.0, 0.0), 10.0, 50.0, Vec3::new(0.0, 0.0, 1.0)).expect("cyl");

    let err = cube.subtract(&cyl, SubtractOptions::default()).unwrap_err();
    assert!(matches!(err, BrepError::NonTransversalIntersection(_)), "coplanar subtraction must return NonTransversalIntersection, got {err:?}");
}

#[test]
fn test_through_hole_boolean_subtraction_and_metrics() {
    let cube = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(100.0, 100.0, 50.0)).expect("cube");
    // Tool oversizing: extend cylinder in Z from -5 to 55 (h = 60)
    let cyl = BrepSolid::cylinder(Vec3::new(50.0, 50.0, -5.0), 10.0, 60.0, Vec3::new(0.0, 0.0, 1.0)).expect("cyl");

    let punched = cube.subtract(&cyl, SubtractOptions::default()).expect("through-hole should succeed");
    assert_eq!(punched.boundaries_count(), 1);

    let bbox = punched.bounding_box();
    assert!((bbox.min.x - 0.0).abs() < 1e-3);
    assert!((bbox.max.x - 100.0).abs() < 1e-3);
    assert!((bbox.min.y - 0.0).abs() < 1e-3);
    assert!((bbox.max.y - 100.0).abs() < 1e-3);
    assert!((bbox.min.z - 0.0).abs() < 1e-3);
    assert!((bbox.max.z - 50.0).abs() < 1e-3);

    let expected_vol = 100.0 * 100.0 * 50.0 - std::f64::consts::PI * 100.0 * 50.0; // 484,292.0367 mm³
    let measured_vol = punched.volume().expect("volume");
    let err_rel = (measured_vol - expected_vol).abs() / expected_vol;
    assert!(err_rel < 0.005, "volume error relative {err_rel} should be < 0.5%");
}

#[test]
fn test_translation_of_boolean_result() {
    let cube = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(100.0, 100.0, 50.0)).expect("cube");
    let cyl = BrepSolid::cylinder(Vec3::new(50.0, 50.0, -5.0), 10.0, 60.0, Vec3::new(0.0, 0.0, 1.0)).expect("cyl");
    let punched = cube.subtract(&cyl, SubtractOptions::default()).expect("punched");

    // Translation vector that previously triggered issues in buggy versions (issue #135)
    let delta = Vec3::new(25.0, -15.0, 10.0);
    let moved = punched.translate(delta).expect("translate");
    assert_eq!(moved.boundaries_count(), 1);

    let bbox = moved.bounding_box();
    assert!((bbox.min.x - 25.0).abs() < 1e-3);
    assert!((bbox.max.x - 125.0).abs() < 1e-3);
    assert!((bbox.min.y - (-15.0)).abs() < 1e-3);
    assert!((bbox.max.y - 85.0).abs() < 1e-3);
    assert!((bbox.min.z - 10.0).abs() < 1e-3);
    assert!((bbox.max.z - 60.0).abs() < 1e-3);
}

#[test]
fn test_deterministic_translations_suite() {
    let cube = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(100.0, 100.0, 50.0)).expect("cube");
    let cyl = BrepSolid::cylinder(Vec3::new(50.0, 50.0, -5.0), 10.0, 60.0, Vec3::new(0.0, 0.0, 1.0)).expect("cyl");
    let punched = cube.subtract(&cyl, SubtractOptions::default()).expect("punched");

    // Sequence of various translations ensuring no lockups or boundary corruption
    let test_vectors =
        [Vec3::new(0.0, 0.0, 0.0), Vec3::new(100.0, 0.0, 0.0), Vec3::new(0.0, -50.0, 0.0), Vec3::new(0.0, 0.0, 120.0), Vec3::new(-33.3, 44.4, -11.1)];

    let mut current = punched;
    let mut total_offset = Vec3::ZERO;

    for v in test_vectors {
        current = current.translate(v).expect("deterministic translation");
        total_offset = total_offset + v;
        assert_eq!(current.boundaries_count(), 1);

        let bbox = current.bounding_box();
        assert!((bbox.min.x - total_offset.x).abs() < 1e-2);
        assert!((bbox.max.x - (total_offset.x + 100.0)).abs() < 1e-2);
    }
}

#[test]
fn test_triangulation_tolerance_control() {
    let cube = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(100.0, 100.0, 50.0)).expect("cube");
    let cyl = BrepSolid::cylinder(Vec3::new(50.0, 50.0, -5.0), 10.0, 60.0, Vec3::new(0.0, 0.0, 1.0)).expect("cyl");
    let punched = cube.subtract(&cyl, SubtractOptions::default()).expect("punched");

    // Safe tolerances must succeed
    for &tol in &[0.5, 0.1, 0.05, 0.02, 0.01] {
        let mesh = punched.triangulate(tol).expect("triangulation should succeed");
        assert!(mesh.is_finite());
        assert!(!mesh.triangles.is_empty());
    }

    // Unsafe tolerance (< 0.01) must be rejected with NumericalConvergenceFailed without crashing
    let err = punched.triangulate(0.005).unwrap_err();
    assert!(matches!(err, BrepError::NumericalConvergenceFailed(_)), "unsafe fine tolerance should return NumericalConvergenceFailed, got {err:?}");
}

#[test]
fn test_stl_export_and_topology_validation() {
    let cube = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(100.0, 100.0, 50.0)).expect("cube");
    let cyl = BrepSolid::cylinder(Vec3::new(50.0, 50.0, -5.0), 10.0, 60.0, Vec3::new(0.0, 0.0, 1.0)).expect("cyl");
    let punched = cube.subtract(&cyl, SubtractOptions::default()).expect("punched");

    let mesh = punched.triangulate(0.5).expect("triangulate");
    let report = mesh.analyze_topology(0.01);

    assert!(report.all_finite, "all values must be finite");
    assert_eq!(report.open_edges, 0, "closed solid must have 0 open edges");
    assert_eq!(report.non_manifold_edges, 0, "manifold solid must have 0 non-manifold edges");
    assert_eq!(report.degenerate_faces, 0, "solid must have 0 degenerate faces");
    assert!(report.consistent_orientation, "normal orientation must be consistent and outward");

    let out_path = std::env::temp_dir().join("cadcraft_test_punched.stl");
    punched.export_stl_binary(&out_path, 0.5).expect("export stl");
    assert!(out_path.exists());
    let _ = std::fs::remove_file(out_path);
}

#[test]
fn test_step_export_no_duplicate_ids() {
    let cube = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(100.0, 100.0, 50.0)).expect("cube");
    let cyl = BrepSolid::cylinder(Vec3::new(50.0, 50.0, -5.0), 10.0, 60.0, Vec3::new(0.0, 0.0, 1.0)).expect("cyl");
    let punched = cube.subtract(&cyl, SubtractOptions::default()).expect("punched");

    let out_path = std::env::temp_dir().join("cadcraft_test_punched.stp");
    punched.export_step(&out_path).expect("export step");
    assert!(out_path.exists());

    let content = std::fs::read_to_string(&out_path).expect("read step");
    assert!(content.contains("ISO-10303-21;"));
    assert!(content.contains("END-ISO-10303-21;"));

    // Verify commit e704a992: ensure NO duplicate entity IDs (#123=...) in STEP output
    let mut ids = HashSet::new();
    let mut duplicates = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#')
            && trimmed.contains('=')
            && let Some(id_str) = trimmed.split('=').next()
            && !ids.insert(id_str.to_string())
        {
            duplicates.push(id_str.to_string());
        }
    }
    assert!(duplicates.is_empty(), "STEP file contains duplicate entity IDs: {:?}", duplicates);

    let _ = std::fs::remove_file(out_path);
}

#[test]
fn test_brep_snapshot_versioning() {
    let cube = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(10.0, 10.0, 10.0)).expect("cube");
    let snapshot = cube.to_snapshot().expect("snapshot");

    assert_eq!(snapshot.format_version, BREP_FORMAT_VERSION);
    assert_eq!(snapshot.kernel_revision, KERNEL_REVISION);
    assert!(!snapshot.payload.is_empty());

    // Successful restore
    let restored = BrepSolid::from_snapshot(&snapshot).expect("restore");
    assert_eq!(restored.boundaries_count(), 1);

    // Incompatible kernel revision rejection
    let mut bad_kernel_snapshot = snapshot.clone();
    bad_kernel_snapshot.kernel_revision = "0000000000000000000000000000000000000000".to_string();
    let err = BrepSolid::from_snapshot(&bad_kernel_snapshot).unwrap_err();
    assert!(matches!(err, BrepError::UnsupportedKernelVersion { .. }));

    // Incompatible format version rejection
    let mut bad_version_snapshot = snapshot.clone();
    bad_version_snapshot.format_version = 999;
    let err = BrepSolid::from_snapshot(&bad_version_snapshot).unwrap_err();
    assert!(matches!(err, BrepError::UnsupportedKernelVersion { .. }));
}

#[test]
fn test_recipe_evaluation_reconstructs_solid() {
    let mut recipe = Recipe::new();
    recipe.add_feature(1, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(100.0, 100.0, 50.0) });
    recipe.add_feature(2, FeatureOp::Cylinder { center: Vec3::new(50.0, 50.0, -5.0), radius: 10.0, height: 60.0, axis: Vec3::new(0.0, 0.0, 1.0) });
    recipe.add_feature(3, FeatureOp::Boolean { kind: BooleanKind::Difference, target_id: 1, tool_id: 2, oversized: true });
    recipe.add_feature(4, FeatureOp::Translation { target_id: 3, delta: Vec3::new(10.0, 20.0, 30.0) });

    let evaluated = recipe.evaluate().expect("recipe evaluation should succeed");
    assert_eq!(evaluated.boundaries_count(), 1);

    let bbox = evaluated.bounding_box();
    assert!((bbox.min.x - 10.0).abs() < 1e-2);
    assert!((bbox.max.x - 110.0).abs() < 1e-2);
    assert!((bbox.min.y - 20.0).abs() < 1e-2);
    assert!((bbox.max.y - 120.0).abs() < 1e-2);
    assert!((bbox.min.z - 30.0).abs() < 1e-2);
    assert!((bbox.max.z - 80.0).abs() < 1e-2);
}

#[test]
fn test_binary_stl_header_and_layout_invariants() {
    // Deterministic in-memory mesh fixture with fractional f64 values to check f32 conversion,
    // explicit normals, signed vertex positions, and 2-triangle serialization.
    let mesh = TriangleMesh {
        positions: vec![Vec3::new(-1.25, 2.5, 3.123456789), Vec3::new(40.0, 0.0, -0.5), Vec3::new(40.0, 30.0, 5.0), Vec3::new(0.0, 30.0, 5.0)],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
        normals: vec![Vec3::new(0.0, -0.5, 0.8660254037844386), Vec3::new(0.125, 0.25, 0.96024)],
    };

    // Independent binary STL reference encoding (never calls TriangleMesh::write_stl_binary).
    let mut expected_header = [0u8; 80];
    let title = b"axialCAD binary STL";
    expected_header[..title.len()].copy_from_slice(title);

    let mut expected_body = Vec::new();
    expected_body.extend_from_slice(&(mesh.triangles.len() as u32).to_le_bytes());
    for (idx, tri) in mesh.triangles.iter().enumerate() {
        let n = mesh.normals[idx];
        let p0 = mesh.positions[tri[0]];
        let p1 = mesh.positions[tri[1]];
        let p2 = mesh.positions[tri[2]];
        for v in [n, p0, p1, p2] {
            expected_body.extend_from_slice(&(v.x as f32).to_le_bytes());
            expected_body.extend_from_slice(&(v.y as f32).to_le_bytes());
            expected_body.extend_from_slice(&(v.z as f32).to_le_bytes());
        }
        expected_body.extend_from_slice(&0u16.to_le_bytes());
    }

    let actual = mesh.to_stl_binary_bytes().expect("serialize deterministic fixture");

    // A. Exact 80-byte header with zero padding.
    assert_eq!(&actual[..80], &expected_header[..]);
    assert!(actual[title.len()..80].iter().all(|&b| b == 0));

    // B. u32 little-endian triangle count.
    let count_le = u32::from_le_bytes([actual[80], actual[81], actual[82], actual[83]]) as usize;
    assert_eq!(count_le, mesh.triangles.len());

    // C. Total byte size is 84 + 50 * triangles.
    assert_eq!(actual.len(), 84 + 50 * mesh.triangles.len());

    // D & E. Normals, vertices (after f32 conversion), attributes (=0), and body bytes from offset 80
    // match the independent binary reference byte-for-byte.
    assert_eq!(&actual[80..], &expected_body[..]);

    // Also verify plate 40x30x5 mm B-Rep serialization layout (12 triangles, 684 bytes).
    let rect = vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(40.0, 0.0, 0.0), Vec3::new(40.0, 30.0, 0.0), Vec3::new(0.0, 30.0, 0.0)];
    let plate = BrepSolid::extrude(&rect, Vec3::new(0.0, 0.0, 5.0)).expect("extrude plate");
    let plate_mesh = plate.triangulate(0.05).expect("triangulate plate");
    plate_mesh.validate_for_stl(1e-5).expect("plate mesh valid for STL");
    let plate_bytes = plate_mesh.to_stl_binary_bytes().expect("serialize plate");
    assert_eq!(&plate_bytes[..80], &expected_header[..]);
    assert_eq!(u32::from_le_bytes([plate_bytes[80], plate_bytes[81], plate_bytes[82], plate_bytes[83]]), 12);
    assert_eq!(plate_bytes.len(), 684);
}

#[test]
fn test_validation_suite_cases_a_through_g() {
    let pi = std::f64::consts::PI;

    // Case A: Standalone cylinder at 0.05 mm
    let cyl_a = BrepSolid::cylinder(Vec3::new(20.0, 15.0, 0.0), 4.0, 5.0, Vec3::Z).expect("case A cylinder");
    let mesh_a = cyl_a.triangulate(0.05).expect("case A triangulate");
    let rep_a = mesh_a.validate_for_stl(1e-5).expect("case A STL valid");
    assert_eq!(rep_a.open_edges, 0);
    assert_eq!(rep_a.non_manifold_edges, 0);
    assert_eq!(rep_a.degenerate_faces, 0);
    assert!(rep_a.consistent_orientation);
    let vol_a_expected = pi * 16.0 * 5.0; // ~251.327
    assert!((rep_a.signed_volume - vol_a_expected).abs() < 2.0);

    // Case B: Solid extruded plate 40x30x5 at 0.05 mm
    let rect_b = vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(40.0, 0.0, 0.0), Vec3::new(40.0, 30.0, 0.0), Vec3::new(0.0, 30.0, 0.0)];
    let plate_b = BrepSolid::extrude(&rect_b, Vec3::new(0.0, 0.0, 5.0)).expect("case B extrude");
    let mesh_b = plate_b.triangulate(0.05).expect("case B triangulate");
    let rep_b = mesh_b.validate_for_stl(1e-5).expect("case B STL valid");
    assert_eq!(rep_b.open_edges, 0);
    assert_eq!(rep_b.non_manifold_edges, 0);
    assert_eq!(rep_b.degenerate_faces, 0);
    assert!(rep_b.consistent_orientation);
    assert!((rep_b.signed_volume - 6000.0).abs() < 1e-2);

    // Case C: Holed plate 40x30x5 with hole R=4 at tol=0.25 mm
    let hole_tool = BrepSolid::cylinder(Vec3::new(20.0, 15.0, -1.0), 4.0, 7.0, Vec3::Z).expect("hole tool");
    let plate_c = plate_b.subtract(&hole_tool, SubtractOptions { tolerance: 0.25 }).expect("case C subtract");
    let mesh_c = plate_c.triangulate(0.25).expect("case C triangulate");
    let rep_c = mesh_c.validate_for_stl(1e-5).expect("case C STL valid");
    assert_eq!(rep_c.open_edges, 0);
    assert_eq!(rep_c.non_manifold_edges, 0);
    assert_eq!(rep_c.degenerate_faces, 0);
    assert!(rep_c.consistent_orientation);
    let vol_holed_expected = 6000.0 - vol_a_expected; // ~5748.67
    assert!((rep_c.signed_volume - vol_holed_expected).abs() < 20.0);

    // Case D: Holed plate 40x30x5 with hole R=4 at fine tol=0.05 mm (Target case)
    let plate_d = plate_b.subtract(&hole_tool, SubtractOptions { tolerance: 0.05 }).expect("case D subtract");
    let mesh_d = plate_d.triangulate(0.05).expect("case D triangulate");
    let rep_d = mesh_d.validate_for_stl(1e-5).expect("case D STL valid");
    assert_eq!(rep_d.open_edges, 0, "must have zero open edges at 0.05 mm");
    assert_eq!(rep_d.non_manifold_edges, 0, "must have zero non-manifold edges at 0.05 mm");
    assert_eq!(rep_d.degenerate_faces, 0, "must have zero degenerate faces");
    assert!(rep_d.consistent_orientation, "must have consistent outward orientation");
    assert!((rep_d.signed_volume - vol_holed_expected).abs() < 10.0, "signed volume must match analytical");

    // Check maximum radial deviation on hole (<= 0.05 mm)
    let mut max_rad_dev = 0.0f64;
    let mut hole_vertex_count = 0;
    for pos in &mesh_d.positions {
        if pos.z >= -1e-4 && pos.z <= 5.0 + 1e-4 {
            let r = ((pos.x - 20.0).powi(2) + (pos.y - 15.0).powi(2)).sqrt();
            if (r - 4.0).abs() < 0.2 {
                let dev = (r - 4.0).abs();
                if dev > max_rad_dev {
                    max_rad_dev = dev;
                }
                hole_vertex_count += 1;
            }
        }
    }
    assert!(hole_vertex_count >= 16, "must have vertices around hole, got {hole_vertex_count}");
    assert!(max_rad_dev <= 0.05, "max radial deviation {max_rad_dev} exceeds tolerance 0.05 mm");

    // Validate the binary STL export in memory (no files outside the repo).
    let stl_bytes = mesh_d.to_stl_binary_bytes().expect("serialize STL");
    assert!(stl_bytes.len() >= 84, "binary STL must contain a header and triangle count");
    let stl_triangles = u32::from_le_bytes([stl_bytes[80], stl_bytes[81], stl_bytes[82], stl_bytes[83]]) as usize;
    assert_eq!(stl_triangles, mesh_d.triangles.len(), "binary STL triangle count must match the mesh");
    assert_eq!(stl_bytes.len(), 84 + 50 * stl_triangles, "binary STL length must match its triangle count");

    // Case E: Off-center hole at (15, 10), radius 3, height 7 at tol=0.05 mm
    let off_tool = BrepSolid::cylinder(Vec3::new(15.0, 10.0, -1.0), 3.0, 7.0, Vec3::Z).expect("off-center tool");
    let plate_e = plate_b.subtract(&off_tool, SubtractOptions { tolerance: 0.05 }).expect("case E subtract");
    let mesh_e = plate_e.triangulate(0.05).expect("case E triangulate");
    let rep_e = mesh_e.validate_for_stl(1e-5).expect("case E STL valid");
    assert_eq!(rep_e.open_edges, 0);
    assert_eq!(rep_e.non_manifold_edges, 0);
    assert_eq!(rep_e.degenerate_faces, 0);
    assert!(rep_e.consistent_orientation);
    let vol_e_expected = 6000.0 - pi * 9.0 * 5.0; // ~5858.63
    assert!((rep_e.signed_volume - vol_e_expected).abs() < 10.0);

    // Case F: Square plate 50x50x10 with two through holes (R=4 at (15, 25), R=5 at (35, 25)) at tol=0.05 mm
    let square_profile = vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(50.0, 0.0, 0.0), Vec3::new(50.0, 50.0, 0.0), Vec3::new(0.0, 50.0, 0.0)];
    let plate_f_solid = BrepSolid::extrude(&square_profile, Vec3::new(0.0, 0.0, 10.0)).expect("case F extrude");
    let tool_f1 = BrepSolid::cylinder(Vec3::new(15.0, 25.0, -1.0), 4.0, 12.0, Vec3::Z).expect("tool F1");
    let tool_f2 = BrepSolid::cylinder(Vec3::new(35.0, 25.0, -1.0), 5.0, 12.0, Vec3::Z).expect("tool F2");
    let plate_f = plate_f_solid
        .subtract(&tool_f1, SubtractOptions { tolerance: 0.05 })
        .expect("case F subtract 1")
        .subtract(&tool_f2, SubtractOptions { tolerance: 0.05 })
        .expect("case F subtract 2");
    let mesh_f = plate_f.triangulate(0.05).expect("case F triangulate");
    let rep_f = mesh_f.validate_for_stl(1e-5).expect("case F STL valid");
    assert_eq!(rep_f.open_edges, 0);
    assert_eq!(rep_f.non_manifold_edges, 0);
    assert_eq!(rep_f.degenerate_faces, 0);
    assert!(rep_f.consistent_orientation);
    let vol_f_expected = 50.0 * 50.0 * 10.0 - (pi * 16.0 * 10.0) - (pi * 25.0 * 10.0); // 25000 - 502.65 - 785.40 = ~23711.95
    assert!((rep_f.signed_volume - vol_f_expected).abs() < 30.0);

    // Case G: Inclined prism and inclined through cylinder (non-canonical axis alignment)
    let angle = std::f64::consts::FRAC_PI_4; // 45 deg tilt
    let rot = |v: Vec3| Vec3::new(v.x, v.y * angle.cos() - v.z * angle.sin(), v.y * angle.sin() + v.z * angle.cos());
    let inc_profile =
        vec![rot(Vec3::new(0.0, 0.0, 0.0)), rot(Vec3::new(40.0, 0.0, 0.0)), rot(Vec3::new(40.0, 30.0, 0.0)), rot(Vec3::new(0.0, 30.0, 0.0))];
    let inc_dir = rot(Vec3::new(0.0, 0.0, 5.0));
    let inc_solid = BrepSolid::extrude(&inc_profile, inc_dir).expect("inc extrude");
    let inc_cyl_origin = rot(Vec3::new(20.0, 15.0, -1.0));
    let inc_cyl_axis = rot(Vec3::Z).normalized();
    let inc_tool = BrepSolid::cylinder(inc_cyl_origin, 4.0, 7.0, inc_cyl_axis).expect("inc cylinder");
    let inc_holed = inc_solid.subtract(&inc_tool, SubtractOptions { tolerance: 0.05 }).expect("inc subtract");
    let mesh_g = inc_holed.triangulate(0.05).expect("inc triangulate");
    let rep_g = mesh_g.validate_for_stl(1e-5).expect("inc STL valid");
    assert_eq!(rep_g.open_edges, 0);
    assert_eq!(rep_g.non_manifold_edges, 0);
    assert_eq!(rep_g.degenerate_faces, 0);
    assert!(rep_g.consistent_orientation);
    assert!((rep_g.signed_volume - vol_holed_expected).abs() < 15.0);
}

#[test]
fn test_rigid_rotation_preserves_volume_bounds_and_stl_validity() {
    let b = BrepSolid::box_dimensions(Vec3::new(0.0, 0.0, 0.0), Vec3::new(100.0, 40.0, 20.0)).expect("box");
    let v0 = b.volume().expect("vol0");

    // Rotate +90 deg around Z at non-origin pivot (10, 20, 0):
    // Corners [0..100, 0..40, 0..20] -> x' = 10 - (y - 20) in [-10..30], y' = 20 + (x - 10) in [10..110], z' in [0..20].
    let r90 = b.rotate(Vec3::new(10.0, 20.0, 0.0), Vec3::Z, std::f64::consts::FRAC_PI_2).expect("rotate 90");
    let bb = r90.bounding_box();
    assert!((bb.min.x - (-10.0)).abs() < 0.15, "min.x={}", bb.min.x);
    assert!((bb.max.x - 30.0).abs() < 0.15, "max.x={}", bb.max.x);
    assert!((bb.min.y - 10.0).abs() < 0.15, "min.y={}", bb.min.y);
    assert!((bb.max.y - 110.0).abs() < 0.15, "max.y={}", bb.max.y);
    assert!((bb.min.z - 0.0).abs() < 0.15, "min.z={}", bb.min.z);
    assert!((bb.max.z - 20.0).abs() < 0.15, "max.z={}", bb.max.z);
    let v1 = r90.volume().expect("vol1");
    assert!((v1 - v0).abs() < 1.0, "volume changed: {v0} -> {v1}");

    // 4x90 deg returns to original bounds and passes closed manifold STL validation.
    let r360 = r90
        .rotate(Vec3::new(10.0, 20.0, 0.0), Vec3::Z, std::f64::consts::FRAC_PI_2)
        .expect("180")
        .rotate(Vec3::new(10.0, 20.0, 0.0), Vec3::Z, std::f64::consts::FRAC_PI_2)
        .expect("270")
        .rotate(Vec3::new(10.0, 20.0, 0.0), Vec3::Z, std::f64::consts::FRAC_PI_2)
        .expect("360");
    let bb360 = r360.bounding_box();
    assert!((bb360.min.x - 0.0).abs() < 0.15);
    assert!((bb360.max.x - 100.0).abs() < 0.15);
    assert!((bb360.min.y - 0.0).abs() < 0.15);
    assert!((bb360.max.y - 40.0).abs() < 0.15);
    let mesh = r90.triangulate(0.05).expect("triangulate");
    let report = mesh.validate_for_stl(1e-5).expect("STL valid");
    assert_eq!(report.open_edges, 0);
    assert_eq!(report.non_manifold_edges, 0);
    assert!(report.consistent_orientation);

    // Snapshot roundtrip preserves rotated geometry.
    let snap = r90.to_snapshot().expect("snapshot");
    let restored = BrepSolid::from_snapshot(&snap).expect("restore");
    let bb_restored = restored.bounding_box();
    assert!((bb_restored.min.x - (-10.0)).abs() < 0.15);
    assert!((bb_restored.max.y - 110.0).abs() < 0.15);
}

#[test]
fn test_rigid_rotation_rejects_invalid_inputs() {
    let b = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(10.0, 10.0, 10.0)).expect("box");
    assert!(b.rotate(Vec3::ZERO, Vec3::ZERO, 1.0).is_err(), "zero axis must fail");
    assert!(b.rotate(Vec3::new(f64::NAN, 0.0, 0.0), Vec3::Z, 1.0).is_err(), "NaN origin must fail");
    assert!(b.rotate(Vec3::ZERO, Vec3::new(0.0, 0.0, f64::INFINITY), 1.0).is_err(), "Inf axis must fail");
    assert!(b.rotate(Vec3::ZERO, Vec3::Z, f64::NAN).is_err(), "NaN angle must fail");
    // Zero, pi, and direct 2*pi rotations with a far non-zero pivot.
    let pivot = Vec3::new(1000.0, -500.0, 250.0);
    let r0 = b.rotate(pivot, Vec3::Z, 0.0).expect("zero angle ok");
    assert!((r0.volume().expect("vol0") - 1000.0).abs() < 1.0);
    let r2pi = b.rotate(pivot, Vec3::Z, std::f64::consts::TAU).expect("2pi angle ok");
    let bb0 = b.bounding_box();
    let bb2pi = r2pi.bounding_box();
    assert!((bb2pi.min.x - bb0.min.x).abs() < 1e-6);
    assert!((bb2pi.max.x - bb0.max.x).abs() < 1e-6);
    assert!((bb2pi.min.y - bb0.min.y).abs() < 1e-6);
    assert!((bb2pi.max.y - bb0.max.y).abs() < 1e-6);
    assert!((r2pi.volume().expect("vol2pi") - 1000.0).abs() < 1.0);

    let rpi = b.rotate(Vec3::new(5.0, 5.0, 0.0), Vec3::Z, std::f64::consts::PI).expect("pi angle ok");
    let bbpi = rpi.bounding_box();
    assert!((bbpi.min.x - 0.0).abs() < 0.15);
    assert!((bbpi.max.x - 10.0).abs() < 0.15);
    assert!((bbpi.min.y - 0.0).abs() < 0.15);
    assert!((bbpi.max.y - 10.0).abs() < 0.15);
    assert!((rpi.volume().expect("volpi") - 1000.0).abs() < 1.0);
}

#[test]
fn test_uniform_scale_planar_and_roundtrip_oracle() {
    // G01, G02, G03: asymmetric box B from (2,4,6) to (10,10,10), size (8,6,4), A=208, V=192.
    let b = BrepSolid::box_dimensions(Vec3::new(2.0, 4.0, 6.0), Vec3::new(8.0, 6.0, 4.0)).expect("box B");
    let pivot = Vec3::new(4.0, 2.0, 10.0);

    // G01: origin (0,0,0), s=2 -> (4,8,12) to (20,20,20), A=832, V=1536.
    let g01 = b.scale(Vec3::ZERO, 2.0).expect("scale G01");
    assert_eq!(g01.boundaries_count(), 1);
    let m01 = g01.triangulate(0.02).expect("mesh G01");
    let bb01 = m01.bounding_box();
    assert!((bb01.min.x - 4.0).abs() < 1e-7 && (bb01.min.y - 8.0).abs() < 1e-7 && (bb01.min.z - 12.0).abs() < 1e-7);
    assert!((bb01.max.x - 20.0).abs() < 1e-7 && (bb01.max.y - 20.0).abs() < 1e-7 && (bb01.max.z - 20.0).abs() < 1e-7);
    assert!((m01.signed_volume() - 1536.0).abs() <= 1e-8 * 1536.0);
    assert!((m01.surface_area() - 832.0).abs() <= 1e-8 * 832.0);
    let rep01 = m01.validate_for_stl(1e-5).expect("STL G01");
    assert_eq!(rep01.open_edges, 0);
    assert_eq!(rep01.non_manifold_edges, 0);
    assert!(rep01.consistent_orientation);

    // G02: pivot P=(4,2,10), s=2 -> (0,6,2) to (16,18,10), z=10 stays fixed; then s=0.5 restores B.
    let g02 = b.scale(pivot, 2.0).expect("scale G02");
    let m02 = g02.triangulate(0.02).expect("mesh G02");
    let bb02 = m02.bounding_box();
    assert!((bb02.min.x - 0.0).abs() < 1e-7 && (bb02.min.y - 6.0).abs() < 1e-7 && (bb02.min.z - 2.0).abs() < 1e-7);
    assert!((bb02.max.x - 16.0).abs() < 1e-7 && (bb02.max.y - 18.0).abs() < 1e-7 && (bb02.max.z - 10.0).abs() < 1e-7);
    assert!((m02.signed_volume() - 1536.0).abs() <= 1e-8 * 1536.0);
    assert!((m02.surface_area() - 832.0).abs() <= 1e-8 * 832.0);

    let restored = g02.scale(pivot, 0.5).expect("restore G02");
    let m_rest = restored.triangulate(0.02).expect("mesh restored");
    let bb_rest = m_rest.bounding_box();
    assert!((bb_rest.min.x - 2.0).abs() < 1e-7 && (bb_rest.min.y - 4.0).abs() < 1e-7 && (bb_rest.min.z - 6.0).abs() < 1e-7);
    assert!((bb_rest.max.x - 10.0).abs() < 1e-7 && (bb_rest.max.y - 10.0).abs() < 1e-7 && (bb_rest.max.z - 10.0).abs() < 1e-7);
    assert!((m_rest.signed_volume() - 192.0).abs() <= 1e-8 * 192.0);
    assert!((m_rest.surface_area() - 208.0).abs() <= 1e-8 * 208.0);

    // G03: identity s=1.0 preserves geometry identically.
    let g03 = b.scale(pivot, 1.0).expect("identity scale");
    let m03 = g03.triangulate(0.02).expect("mesh G03");
    assert!((m03.signed_volume() - 192.0).abs() <= 1e-8 * 192.0);
    assert!((m03.surface_area() - 208.0).abs() <= 1e-8 * 208.0);
}

#[test]
fn test_uniform_scale_oblique_cylinder_and_chordal_budgets() {
    // G04, G05: cylinder base (3,-2,5), r=10, h=17, axis u=(1,2,2)/3, pivot b=(2,1,7).
    let base = Vec3::new(3.0, -2.0, 5.0);
    let axis = Vec3::new(1.0, 2.0, 2.0);
    let u = axis.normalized();
    let pivot = Vec3::new(2.0, 1.0, 7.0);
    let cyl = BrepSolid::cylinder(base, 10.0, 17.0, axis).expect("oblique cylinder");

    for s in [2.5_f64, 0.4_f64] {
        let mut r = Recipe::new();
        r.add_feature(1, FeatureOp::Cylinder { center: base, radius: 10.0, height: 17.0, axis });
        r.add_feature(2, FeatureOp::Scale { target_id: 1, origin: pivot, factor: s });
        let scaled = BrepSolid::evaluate_recipe(&r).expect("evaluate scaled cylinder recipe");
        let direct = cyl.scale(pivot, s).expect("direct scaled cylinder");

        let tol = 0.02;
        let mesh = scaled.triangulate(tol).expect("mesh scaled cyl");
        let mesh_direct = direct.triangulate(tol).expect("mesh direct cyl");
        assert!((mesh.signed_volume() - mesh_direct.signed_volume()).abs() < 1e-6);

        let r_prime = 10.0 * s;
        let h_prime = 17.0 * s;
        let c_prime = pivot + (base - pivot) * s;
        let end = c_prime + u * h_prime;
        let radial = Vec3::new(r_prime * (1.0 - u.x * u.x).sqrt(), r_prime * (1.0 - u.y * u.y).sqrt(), r_prime * (1.0 - u.z * u.z).sqrt());
        let exp_min = Vec3::new(c_prime.x.min(end.x), c_prime.y.min(end.y), c_prime.z.min(end.z)) - radial;
        let exp_max = Vec3::new(c_prime.x.max(end.x), c_prime.y.max(end.y), c_prime.z.max(end.z)) + radial;
        let bb = mesh.bounding_box();
        assert!((bb.min.x - exp_min.x).abs() <= tol + 1e-6 && (bb.max.x - exp_max.x).abs() <= tol + 1e-6, "s={s} x bbox mismatch");
        assert!((bb.min.y - exp_min.y).abs() <= tol + 1e-6 && (bb.max.y - exp_max.y).abs() <= tol + 1e-6, "s={s} y bbox mismatch");
        assert!((bb.min.z - exp_min.z).abs() <= tol + 1e-6 && (bb.max.z - exp_max.z).abs() <= tol + 1e-6, "s={s} z bbox mismatch");

        let exp_vol = std::f64::consts::PI * r_prime * r_prime * h_prime;
        let vol_budget = exp_vol * (1.0 - (1.0 - tol / r_prime).powi(2)) + 1e-8 * exp_vol;
        let vol = mesh.signed_volume();
        assert!(vol > 0.0 && (vol - exp_vol).abs() <= vol_budget, "s={s} vol {vol} vs {exp_vol} (budget {vol_budget})");

        let exp_area = 2.0 * std::f64::consts::PI * r_prime * (r_prime + h_prime);
        let area_budget = (2.0 * tol / r_prime) * exp_area + 1e-7 * exp_area;
        let area = mesh.surface_area();
        assert!((area - exp_area).abs() <= area_budget, "s={s} area {area} vs {exp_area} (budget {area_budget})");

        let stl = mesh.validate_for_stl(1e-5).expect("STL scaled cyl");
        assert_eq!(stl.open_edges, 0);
        assert_eq!(stl.non_manifold_edges, 0);
        assert!(stl.consistent_orientation);
    }
}

#[test]
fn test_uniform_scale_rejects_invalid_inputs() {
    // H01 direct Rust NaN/Inf/0/-1 checks.
    let b = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(10.0, 10.0, 10.0)).expect("box");
    assert!(b.scale(Vec3::ZERO, 0.0).is_err());
    assert!(b.scale(Vec3::ZERO, -1.0).is_err());
    assert!(b.scale(Vec3::ZERO, f64::NAN).is_err());
    assert!(b.scale(Vec3::ZERO, f64::INFINITY).is_err());
    assert!(b.scale(Vec3::ZERO, f64::NEG_INFINITY).is_err());
    assert!(b.scale(Vec3::new(f64::NAN, 0.0, 0.0), 2.0).is_err());
    assert!(b.scale(Vec3::new(0.0, f64::INFINITY, 0.0), 2.0).is_err());
}

#[test]
fn test_signed_volume_georeferenced_and_orientation() {
    // Cube of side 2 located far from origin at (1e9, 1e9, 1e9): shifted divergence integral must
    // stay exact (+8.0 outward, -8.0 inverted) without catastrophic cancellation.
    let cube = BrepSolid::box_dimensions(Vec3::new(1e9, 1e9, 1e9), Vec3::new(2.0, 2.0, 2.0)).expect("georef cube");
    let mesh = cube.triangulate(0.05).expect("mesh georef cube");
    let v_pos = mesh.signed_volume();
    assert!((v_pos - 8.0).abs() < 1e-6, "georeferenced signed_volume must be 8.0, got {v_pos}");

    let mut inverted = mesh.clone();
    for tri in &mut inverted.triangles {
        tri.swap(1, 2);
    }
    let v_neg = inverted.signed_volume();
    assert!((v_neg + 8.0).abs() < 1e-6, "inverted georeferenced signed_volume must be -8.0, got {v_neg}");

    // I2: Closed georeferenced mesh passes validate_closed_manifold; removing one face leaves
    // 10 triangles (>4) with positive signed_volume but open edges and MUST be rejected.
    mesh.validate_closed_manifold().expect("closed georeferenced cube must pass closed-manifold check");
    let mut open_mesh = mesh.clone();
    open_mesh.triangles.truncate(10);
    assert!(open_mesh.triangles.len() > 4);
    assert!(open_mesh.signed_volume() > 0.0, "open mesh fixture must still have positive signed volume");
    assert!(open_mesh.validate_closed_manifold().is_err(), "open mesh with >4 triangles and positive signed volume must be rejected");

    // Degenerate extra triangle [0, 0, 0] with finite normal must be rejected even on an otherwise closed cube.
    let mut degen_mesh = mesh.clone();
    degen_mesh.triangles.push([0, 0, 0]);
    degen_mesh.normals.push(Vec3::Z);
    assert!(degen_mesh.validate_closed_manifold().is_err(), "closed mesh with extra degenerate triangle [0,0,0] must be rejected");

    // Out-of-bounds triangle vertex index must also be rejected.
    let mut oob_mesh = mesh.clone();
    oob_mesh.triangles.push([0, 1, 999]);
    oob_mesh.normals.push(Vec3::Z);
    assert!(oob_mesh.validate_closed_manifold().is_err(), "mesh with out-of-bounds vertex index must be rejected");

    // Well-conditioned large subdivided cube of side 1e15 ([-5e14..5e14]^3) must validate without i64 saturation.
    let h = 5e14;
    let mut big = BrepSolid::box_dimensions(Vec3::new(-h, -h, -h), Vec3::new(2.0 * h, 2.0 * h, 2.0 * h))
        .expect("large cube")
        .triangulate(1e12)
        .expect("mesh large cube");
    // Subdivide the first edge shared by two triangles at its exact midpoint so intermediate coordinates exist.
    let tri0 = big.triangles[0];
    let u = tri0[0];
    let v = tri0[1];
    let mid_idx = big.positions.len();
    big.positions.push((big.positions[u] + big.positions[v]) * 0.5);
    let mut new_tris = Vec::with_capacity(big.triangles.len() + 2);
    let mut new_norms = Vec::with_capacity(big.normals.len() + 2);
    for (idx, &t) in big.triangles.iter().enumerate() {
        let n = big.normals.get(idx).copied().unwrap_or(Vec3::Z);
        let p_u = big.positions[u];
        let p_v = big.positions[v];
        let mut split = false;
        for e in 0..3 {
            let a = t[e];
            let b = t[(e + 1) % 3];
            let c = t[(e + 2) % 3];
            let matches_fwd = (big.positions[a] - p_u).len() < 1.0 && (big.positions[b] - p_v).len() < 1.0;
            let matches_rev = (big.positions[a] - p_v).len() < 1.0 && (big.positions[b] - p_u).len() < 1.0;
            if matches_fwd || matches_rev {
                new_tris.push([a, mid_idx, c]);
                new_tris.push([mid_idx, b, c]);
                new_norms.push(n);
                new_norms.push(n);
                split = true;
                break;
            }
        }
        if !split {
            new_tris.push(t);
            new_norms.push(n);
        }
    }
    big.triangles = new_tris;
    big.normals = new_norms;
    let big_rep = big.validate_closed_manifold().expect("large subdivided 1e15 cube must validate without i64 saturation");
    assert_eq!(big_rep.degenerate_faces, 0);
    assert!((big_rep.signed_volume - 1e45).abs() <= 1e-8 * 1e45);

    // Thin high-aspect-ratio solid (1e6 × 100 × 0.01) must validate without fusing thin thickness faces.
    let thin = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(1e6, 100.0, 0.01)).expect("thin sheet").triangulate(0.05).expect("mesh thin sheet");
    let thin_rep = thin.validate_closed_manifold().expect("thin 1e6 × 100 × 0.01 sheet must validate cleanly");
    assert_eq!(thin_rep.degenerate_faces, 0);
    assert_eq!(thin_rep.open_edges, 0);
    assert!((thin_rep.signed_volume - 1e6).abs() <= 1e-6 * 1e6);
}

#[test]
fn test_brep_scale_and_recipe_reject_overflow_underflow_and_collapse() {
    // H02 / H03 + I1 (normal spans 1e-109 whose volume 1e-327 underflows to 0.0 in f64) directly on BrepSolid::scale and EvaluateRecipe.
    let b = BrepSolid::box_dimensions(Vec3::new(2.0, 4.0, 6.0), Vec3::new(8.0, 6.0, 4.0)).expect("box B");
    let cases = [
        (Vec3::ZERO, 1e308),
        (Vec3::new(1e308, 0.0, 0.0), 4.0),
        (Vec3::new(1e308, 0.0, 0.0), 2.0),
        (Vec3::new(4.0, 2.0, 10.0), 1e-308),
        (Vec3::ZERO, 1e-110),
        (Vec3::ZERO, 1e110),
        (Vec3::new(1e17, 0.0, 0.0), 2.0),
        (Vec3::new(1e17, 0.0, 0.0), 0.5),
    ];
    for (origin, factor) in cases {
        assert!(b.scale(origin, factor).is_err(), "BrepSolid::scale({origin:?}, {factor}) must fail");
        let mut r = Recipe::new();
        r.add_feature(1, FeatureOp::Box { origin: Vec3::new(2.0, 4.0, 6.0), size: Vec3::new(8.0, 6.0, 4.0) });
        r.add_feature(2, FeatureOp::Scale { target_id: 1, origin, factor });
        assert!(BrepSolid::evaluate_recipe(&r).is_err(), "EvaluateRecipe scale({origin:?}, {factor}) must fail");
    }
}

fn assert_convex_outward_mesh(mesh: &TriangleMesh, interior_pt: Vec3) {
    assert!(!mesh.triangles.is_empty(), "mesh must have triangles");
    assert_eq!(mesh.triangles.len(), mesh.normals.len(), "normal per triangle");
    for (idx, tri) in mesh.triangles.iter().enumerate() {
        let p0 = mesh.positions[tri[0]];
        let p1 = mesh.positions[tri[1]];
        let p2 = mesh.positions[tri[2]];
        let cross = (p1 - p0).cross(p2 - p0);
        let cross_len = cross.len();
        assert!(cross_len > 1e-12, "triangle {idx} must have positive area");
        let n_geom = cross * (1.0 / cross_len);
        let n_stored = mesh.normals[idx];
        assert!(n_stored.is_finite() && (n_stored.len() - 1.0).abs() < 1e-9, "stored normal must be finite unit vector");
        assert!(n_stored.dot(n_geom) > 0.999999, "stored normal must align with positive cross product");
        let centroid = (p0 + p1 + p2) * (1.0 / 3.0);
        assert!(
            n_geom.dot(centroid - interior_pt) > 0.0,
            "triangle {idx} normal {n_geom:?} at {centroid:?} points inward relative to {interior_pt:?}"
        );
    }
}

#[test]
fn test_brep_mirror_g01_box_involution_and_inverted_winding_control() {
    let b = BrepSolid::box_dimensions(Vec3::new(2.0, 4.0, 6.0), Vec3::new(8.0, 6.0, 4.0)).expect("box B");

    // Symmetry plane x = 6 preserves footprint but tests full reflection + orientation restoration.
    let m_sym = b.mirror(Vec3::new(6.0, 0.0, 0.0), Vec3::X).expect("mirror across x=6");
    let mesh_sym = m_sym.triangulate(0.05).expect("mesh x=6");
    let rep_sym = mesh_sym.validate_closed_manifold().expect("closed manifold x=6");
    let stl_sym = mesh_sym.validate_for_stl(1e-5).expect("stl valid x=6");
    assert_eq!(rep_sym.open_edges, 0);
    assert_eq!(rep_sym.non_manifold_edges, 0);
    assert_eq!(stl_sym.degenerate_faces, 0);
    assert!((mesh_sym.signed_volume() - 192.0).abs() <= 1e-8 * 192.0);
    assert!((mesh_sym.surface_area() - 208.0).abs() <= 1e-8 * 208.0);
    assert_convex_outward_mesh(&mesh_sym, Vec3::new(6.0, 7.0, 8.0));

    // Plane x = 12 moves box to [14..22, 4..10, 6..10] (proves not a no-op; original intact).
    let m_off = b.mirror(Vec3::new(12.0, 0.0, 0.0), Vec3::X).expect("mirror across x=12");
    let bb_orig = b.bounding_box();
    assert!((bb_orig.min.x - 2.0).abs() < 1e-7 && (bb_orig.max.x - 10.0).abs() < 1e-7, "original box must remain intact");
    let mesh_off = m_off.triangulate(0.05).expect("mesh x=12");
    mesh_off.validate_closed_manifold().expect("closed manifold x=12");
    mesh_off.validate_for_stl(1e-5).expect("stl valid x=12");
    let bb_off = mesh_off.bounding_box();
    assert!((bb_off.min.x - 14.0).abs() < 1e-7 && (bb_off.max.x - 22.0).abs() < 1e-7);
    assert!((bb_off.min.y - 4.0).abs() < 1e-7 && (bb_off.max.y - 10.0).abs() < 1e-7);
    assert!((bb_off.min.z - 6.0).abs() < 1e-7 && (bb_off.max.z - 10.0).abs() < 1e-7);
    assert!((mesh_off.signed_volume() - 192.0).abs() <= 1e-8 * 192.0);
    assert!((mesh_off.surface_area() - 208.0).abs() <= 1e-8 * 208.0);
    assert_convex_outward_mesh(&mesh_off, Vec3::new(18.0, 7.0, 8.0));

    // Involution: double mirror across x = 12 restores original footprint and outward orientation.
    let m_inv = m_off.mirror(Vec3::new(12.0, 0.0, 0.0), Vec3::X).expect("double mirror");
    let mesh_inv = m_inv.triangulate(0.05).expect("mesh involution");
    mesh_inv.validate_closed_manifold().expect("closed manifold involution");
    let bb_inv = mesh_inv.bounding_box();
    assert!((bb_inv.min.x - 2.0).abs() < 1e-7 && (bb_inv.max.x - 10.0).abs() < 1e-7);
    assert!((mesh_inv.signed_volume() - 192.0).abs() <= 1e-8 * 192.0);
    assert_convex_outward_mesh(&mesh_inv, Vec3::new(6.0, 7.0, 8.0));

    // Negative control: inverted winding yields -V and MUST fail closed-manifold & STL validation.
    let mut inverted = mesh_off.clone();
    for (idx, tri) in inverted.triangles.iter_mut().enumerate() {
        tri.swap(1, 2);
        inverted.normals[idx] = -inverted.normals[idx];
    }
    assert!((inverted.signed_volume() + 192.0).abs() <= 1e-8 * 192.0, "inverted mesh must have negative signed volume");
    assert!(inverted.validate_closed_manifold().is_err(), "inverted mesh must fail validate_closed_manifold");
    assert!(inverted.validate_for_stl(1e-5).is_err(), "inverted mesh must fail validate_for_stl");
}

#[test]
fn test_brep_mirror_g02_g03_chiral_l_extrusion_and_analytic_side_oracle() {
    let profile = vec![
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(8.0, 0.0, 0.0),
        Vec3::new(8.0, 2.0, 0.0),
        Vec3::new(3.0, 2.0, 0.0),
        Vec3::new(3.0, 6.0, 0.0),
        Vec3::new(0.0, 6.0, 0.0),
    ];
    let l_solid = BrepSolid::extrude(&profile, Vec3::new(0.0, 0.0, 4.0)).expect("extrude L");

    // Analytic interior classifier for original L: 0<z<4 and ((0<x<8 && 0<y<2) || (0<x<3 && 0<y<6)).
    let in_orig_l = |p: Vec3| -> bool {
        p.z > 0.0 && p.z < 4.0 && ((p.x > 0.0 && p.x < 8.0 && p.y > 0.0 && p.y < 2.0) || (p.x > 0.0 && p.x < 3.0 && p.y > 0.0 && p.y < 6.0))
    };

    // G02: mirror across x = 6 -> bbox (4,0,0) to (12,6,4), A = 168, +V = 112.
    let m_g02 = l_solid.mirror(Vec3::new(6.0, 0.0, 0.0), Vec3::X).expect("G02 mirror");
    let mesh_g02 = m_g02.triangulate(0.05).expect("G02 mesh");
    mesh_g02.validate_closed_manifold().expect("G02 closed manifold");
    mesh_g02.validate_for_stl(1e-5).expect("G02 stl");
    let bb_g02 = mesh_g02.bounding_box();
    assert!((bb_g02.min.x - 4.0).abs() < 1e-7 && (bb_g02.max.x - 12.0).abs() < 1e-7);
    assert!((bb_g02.min.y - 0.0).abs() < 1e-7 && (bb_g02.max.y - 6.0).abs() < 1e-7);
    assert!((bb_g02.min.z - 0.0).abs() < 1e-7 && (bb_g02.max.z - 4.0).abs() < 1e-7);
    assert!((mesh_g02.signed_volume() - 112.0).abs() <= 1e-8 * 112.0);
    assert!((mesh_g02.surface_area() - 168.0).abs() <= 1e-8 * 168.0);

    // Extract top-face (z = 4) outer boundary loop (CCW from +Z) and verify chirality inversion:
    // original CCW lengths are [8, 2, 5, 4, 3, 6]; mirrored CCW lengths MUST be a cyclic shift of
    // the reversed sequence [6, 3, 4, 5, 2, 8] and NOT a cyclic shift of [8, 2, 5, 4, 3, 6].
    let q2 = |p: Vec3| -> (i64, i64) { ((p.x * 1e5).round() as i64, (p.y * 1e5).round() as i64) };
    let mut top_dir_edges: std::collections::HashSet<((i64, i64), (i64, i64))> = std::collections::HashSet::new();
    let mut key_to_xy: std::collections::HashMap<(i64, i64), (f64, f64)> = std::collections::HashMap::new();
    for tri in &mesh_g02.triangles {
        let pts = [mesh_g02.positions[tri[0]], mesh_g02.positions[tri[1]], mesh_g02.positions[tri[2]]];
        if pts.iter().all(|p| (p.z - 4.0).abs() < 1e-5) {
            let ks = [q2(pts[0]), q2(pts[1]), q2(pts[2])];
            for (k, p) in ks.iter().zip(pts.iter()) {
                key_to_xy.insert(*k, (p.x, p.y));
            }
            for e in 0..3 {
                top_dir_edges.insert((ks[e], ks[(e + 1) % 3]));
            }
        }
    }
    let mut next_map: std::collections::HashMap<(i64, i64), (i64, i64)> = std::collections::HashMap::new();
    for &(u, v) in &top_dir_edges {
        if !top_dir_edges.contains(&(v, u)) {
            next_map.insert(u, v);
        }
    }
    let start_k = *next_map.keys().next().expect("top boundary start");
    let mut loop_pts: Vec<(f64, f64)> = Vec::new();
    let mut cur = start_k;
    for _ in 0..=next_map.len() {
        loop_pts.push(key_to_xy[&cur]);
        cur = next_map[&cur];
        if cur == start_k {
            break;
        }
    }
    // Collapse any collinear intermediate vertices along straight sides.
    let mut corners: Vec<(f64, f64)> = Vec::new();
    let n_lp = loop_pts.len();
    for i in 0..n_lp {
        let prev = loop_pts[(i + n_lp - 1) % n_lp];
        let curr = loop_pts[i];
        let next = loop_pts[(i + 1) % n_lp];
        let cross = (curr.0 - prev.0) * (next.1 - curr.1) - (curr.1 - prev.1) * (next.0 - curr.0);
        if cross.abs() > 1e-6 {
            corners.push(curr);
        }
    }
    assert_eq!(corners.len(), 6, "top L face must have 6 corners, got {corners:?}");
    let signed_area2: f64 = (0..6)
        .map(|i| {
            let a = corners[i];
            let b = corners[(i + 1) % 6];
            a.0 * b.1 - b.0 * a.1
        })
        .sum();
    assert!(signed_area2 > 0.0, "top boundary loop must be CCW (outward +Z), signed_area2={signed_area2}");
    let lens: Vec<f64> = (0..6)
        .map(|i| {
            let a = corners[i];
            let b = corners[(i + 1) % 6];
            (b.0 - a.0).hypot(b.1 - a.1)
        })
        .collect();
    let is_cyclic_match = |target: &[f64; 6]| -> bool { (0..6).any(|rot| (0..6).all(|k| (lens[(k + rot) % 6] - target[k]).abs() < 1e-5)) };
    assert!(is_cyclic_match(&[6.0, 3.0, 4.0, 5.0, 2.0, 8.0]), "mirrored L top CCW lengths must be reversed cycle, got {lens:?}");
    assert!(!is_cyclic_match(&[8.0, 2.0, 5.0, 4.0, 3.0, 6.0]), "mirrored L must NOT match unreflected rotation cycle, got {lens:?}");

    // Analytic exterior-side oracle for reflected L (x' = 12 - x):
    // Bar 1 interior (6,1,2) inside; Bar 2 interior (10.5,4,2) inside; notch (6,4,2) outside.
    let in_g02_l = |p: Vec3| -> bool { in_orig_l(Vec3::new(12.0 - p.x, p.y, p.z)) };
    assert!(in_g02_l(Vec3::new(6.0, 1.0, 2.0)));
    assert!(in_g02_l(Vec3::new(10.5, 4.0, 2.0)));
    assert!(!in_g02_l(Vec3::new(6.0, 4.0, 2.0)));
    for (idx, tri) in mesh_g02.triangles.iter().enumerate() {
        let p0 = mesh_g02.positions[tri[0]];
        let p1 = mesh_g02.positions[tri[1]];
        let p2 = mesh_g02.positions[tri[2]];
        let n = (p1 - p0).cross(p2 - p0).normalized();
        assert!(mesh_g02.normals[idx].dot(n) > 0.999999);
        let c = (p0 + p1 + p2) * (1.0 / 3.0);
        let eps = 1e-3;
        assert!(!in_g02_l(c + n * eps), "G02 tri {idx}: c + eps*n must be outside L");
        assert!(in_g02_l(c - n * eps), "G02 tri {idx}: c - eps*n must be inside L");
    }

    // G03: mirror across y = x + 1 -> (x', y', z') = (y - 1, x + 1, z), bbox (-1,1,0) to (5,9,4).
    let m_g03 = l_solid.mirror(Vec3::new(0.0, 1.0, 0.0), Vec3::new(-1.0, 1.0, 0.0)).expect("G03 mirror");
    let m_g03_flip = l_solid.mirror(Vec3::new(3.0, 4.0, 0.0), Vec3::new(1.0, -1.0, 0.0)).expect("G03 flipped normal");
    for m in [&m_g03, &m_g03_flip] {
        let mesh = m.triangulate(0.05).expect("G03 mesh");
        mesh.validate_closed_manifold().expect("G03 closed manifold");
        mesh.validate_for_stl(1e-5).expect("G03 stl");
        let bb = mesh.bounding_box();
        assert!((bb.min.x + 1.0).abs() < 1e-7 && (bb.max.x - 5.0).abs() < 1e-7);
        assert!((bb.min.y - 1.0).abs() < 1e-7 && (bb.max.y - 9.0).abs() < 1e-7);
        assert!((bb.min.z - 0.0).abs() < 1e-7 && (bb.max.z - 4.0).abs() < 1e-7);
        assert!((mesh.signed_volume() - 112.0).abs() <= 1e-8 * 112.0);
        assert!((mesh.surface_area() - 168.0).abs() <= 1e-8 * 168.0);
        let in_g03_l = |p: Vec3| -> bool { in_orig_l(Vec3::new(p.y - 1.0, p.x + 1.0, p.z)) };
        for (idx, tri) in mesh.triangles.iter().enumerate() {
            let p0 = mesh.positions[tri[0]];
            let p1 = mesh.positions[tri[1]];
            let p2 = mesh.positions[tri[2]];
            let n = (p1 - p0).cross(p2 - p0).normalized();
            let c = (p0 + p1 + p2) * (1.0 / 3.0);
            assert!(!in_g03_l(c + n * 1e-3), "G03 tri {idx} exterior check");
            assert!(in_g03_l(c - n * 1e-3), "G03 tri {idx} interior check");
        }
    }

    // Involution on G03 restores original L.
    let m_inv = m_g03.mirror(Vec3::new(0.0, 1.0, 0.0), Vec3::new(-1.0, 1.0, 0.0)).expect("G03 double mirror");
    let mesh_inv = m_inv.triangulate(0.05).expect("G03 inv mesh");
    mesh_inv.validate_closed_manifold().expect("G03 inv closed");
    let bb_inv = mesh_inv.bounding_box();
    assert!((bb_inv.min.x - 0.0).abs() < 1e-7 && (bb_inv.max.x - 8.0).abs() < 1e-7);
    assert!((bb_inv.min.y - 0.0).abs() < 1e-7 && (bb_inv.max.y - 6.0).abs() < 1e-7);
    assert!((mesh_inv.signed_volume() - 112.0).abs() <= 1e-8 * 112.0);
}

#[test]
fn test_brep_mirror_g04_oblique_3d_plane_exact_corners() {
    let b = BrepSolid::box_dimensions(Vec3::new(2.0, 4.0, 6.0), Vec3::new(8.0, 6.0, 4.0)).expect("box B");
    let o = Vec3::new(4.0, 2.0, 10.0);
    let n = Vec3::new(1.0, 2.0, 2.0); // n·n = 9
    let reflect_analytic = |p: Vec3| -> Vec3 {
        let d = p - o;
        let coeff = 2.0 * (d.x * n.x + d.y * n.y + d.z * n.z) / 9.0;
        p - n * coeff
    };
    let c000 = reflect_analytic(Vec3::new(2.0, 4.0, 6.0));
    assert!((c000.x - 10.0 / 3.0).abs() < 1e-12);
    assert!((c000.y - 20.0 / 3.0).abs() < 1e-12);
    assert!((c000.z - 26.0 / 3.0).abs() < 1e-12);

    let orig_corners = [
        Vec3::new(2.0, 4.0, 6.0),
        Vec3::new(10.0, 4.0, 6.0),
        Vec3::new(2.0, 10.0, 6.0),
        Vec3::new(10.0, 10.0, 6.0),
        Vec3::new(2.0, 4.0, 10.0),
        Vec3::new(10.0, 4.0, 10.0),
        Vec3::new(2.0, 10.0, 10.0),
        Vec3::new(10.0, 10.0, 10.0),
    ];
    let mut exp_bb = crate::bounds::Bounds3::EMPTY;
    let exp_corners: Vec<Vec3> = orig_corners
        .iter()
        .map(|&p| {
            let q = reflect_analytic(p);
            exp_bb.add_point(q);
            q
        })
        .collect();

    for (origin_variant, normal_variant) in [(o, n), (o, -n), (o + Vec3::new(2.0, -1.0, 0.0), n * 5.0)] {
        let m = b.mirror(origin_variant, normal_variant).expect("G04 mirror");
        let mesh = m.triangulate(0.05).expect("G04 mesh");
        mesh.validate_closed_manifold().expect("G04 closed manifold");
        mesh.validate_for_stl(1e-5).expect("G04 stl");
        assert!((mesh.signed_volume() - 192.0).abs() <= 1e-8 * 192.0);
        assert!((mesh.surface_area() - 208.0).abs() <= 1e-8 * 208.0);
        let bb = mesh.bounding_box();
        assert!((bb.min.x - exp_bb.min.x).abs() < 1e-7 && (bb.max.x - exp_bb.max.x).abs() < 1e-7);
        assert!((bb.min.y - exp_bb.min.y).abs() < 1e-7 && (bb.max.y - exp_bb.max.y).abs() < 1e-7);
        assert!((bb.min.z - exp_bb.min.z).abs() < 1e-7 && (bb.max.z - exp_bb.max.z).abs() < 1e-7);
        for ec in &exp_corners {
            assert!(mesh.positions.iter().any(|p| (*p - *ec).len() < 1e-7), "missing reflected corner {ec:?}");
        }
        assert_convex_outward_mesh(&mesh, reflect_analytic(Vec3::new(6.0, 7.0, 8.0)));
    }

    // Involution restores box B.
    let m1 = b.mirror(o, n).expect("G04 first");
    let m2 = m1.mirror(o, n).expect("G04 second");
    let bb2 = m2.triangulate(0.05).expect("G04 inv mesh").bounding_box();
    assert!((bb2.min.x - 2.0).abs() < 1e-7 && (bb2.max.x - 10.0).abs() < 1e-7);
    assert!((bb2.min.y - 4.0).abs() < 1e-7 && (bb2.max.y - 10.0).abs() < 1e-7);
    assert!((bb2.min.z - 6.0).abs() < 1e-7 && (bb2.max.z - 10.0).abs() < 1e-7);
}

#[test]
fn test_brep_mirror_g05_oblique_cylinder_surface_and_cap_normals() {
    let r = 10.0;
    let h = 17.0;
    let c = Vec3::new(3.0, -2.0, 5.0);
    let u = Vec3::new(1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0);
    let cyl = BrepSolid::cylinder(c, r, h, u).expect("oblique cylinder");

    let o = Vec3::new(2.0, 1.0, 7.0);
    let n = Vec3::new(2.0, -1.0, 2.0);
    let unit_n = n.normalized();
    let reflect_pt = |p: Vec3| p - unit_n * (2.0 * (p - o).dot(unit_n));
    let reflect_vec = |v: Vec3| v - unit_n * (2.0 * v.dot(unit_n));

    let c_p = reflect_pt(c);
    let u_p = reflect_vec(u).normalized();
    let top_p = c_p + u_p * h;

    let m = cyl.mirror(o, n).expect("G05 mirror cylinder");
    let t = 0.02;
    let mesh = m.triangulate(t).expect("G05 mesh");
    mesh.validate_closed_manifold().expect("G05 closed manifold");
    mesh.validate_for_stl(1e-5).expect("G05 stl");

    let v_exact = std::f64::consts::PI * r * r * h; // 1700 * pi
    let a_exact = 2.0 * std::f64::consts::PI * r * (r + h); // 540 * pi
    let v_tol = v_exact * (1.0 - (1.0 - t / r).powi(2)) + 1e-8 * v_exact;
    let a_tol = a_exact * (2.0 * t / r) + 1e-8 * a_exact;
    assert!((mesh.signed_volume() - v_exact).abs() <= v_tol, "signed vol {} vs {v_exact} (tol {v_tol})", mesh.signed_volume());
    assert!((mesh.surface_area() - a_exact).abs() <= a_tol, "area {} vs {a_exact} (tol {a_tol})", mesh.surface_area());

    // Exact projected AABB bounds per axis with chordal margin t.
    let rx = r * (1.0 - u_p.x * u_p.x).max(0.0).sqrt();
    let ry = r * (1.0 - u_p.y * u_p.y).max(0.0).sqrt();
    let rz = r * (1.0 - u_p.z * u_p.z).max(0.0).sqrt();
    let bb = mesh.bounding_box();
    let bb_tol = t + 1e-6;
    assert!((bb.min.x - (c_p.x.min(top_p.x) - rx)).abs() <= bb_tol);
    assert!((bb.max.x - (c_p.x.max(top_p.x) + rx)).abs() <= bb_tol);
    assert!((bb.min.y - (c_p.y.min(top_p.y) - ry)).abs() <= bb_tol);
    assert!((bb.max.y - (c_p.y.max(top_p.y) + ry)).abs() <= bb_tol);
    assert!((bb.min.z - (c_p.z.min(top_p.z) - rz)).abs() <= bb_tol);
    assert!((bb.max.z - (c_p.z.max(top_p.z) + rz)).abs() <= bb_tol);

    // Explicitly verify bottom cap (-u'), top cap (+u'), and lateral outward radial normals.
    let (mut bottom_tris, mut top_tris, mut lateral_tris) = (0usize, 0usize, 0usize);
    for (idx, tri) in mesh.triangles.iter().enumerate() {
        let p0 = mesh.positions[tri[0]];
        let p1 = mesh.positions[tri[1]];
        let p2 = mesh.positions[tri[2]];
        let n_tri = (p1 - p0).cross(p2 - p0).normalized();
        assert!(mesh.normals[idx].dot(n_tri) > 0.999999);
        let centroid = (p0 + p1 + p2) * (1.0 / 3.0);
        let axial = (centroid - c_p).dot(u_p);
        if axial.abs() < 1e-3 {
            bottom_tris += 1;
            assert!(n_tri.dot(-u_p) > 0.999, "bottom cap tri {idx} normal {n_tri:?} expected -u' {:?}", -u_p);
        } else if (axial - h).abs() < 1e-3 {
            top_tris += 1;
            assert!(n_tri.dot(u_p) > 0.999, "top cap tri {idx} normal {n_tri:?} expected +u' {:?}", u_p);
        } else {
            lateral_tris += 1;
            let radial = (centroid - c_p) - u_p * axial;
            let rad_unit = radial.normalized();
            assert!(n_tri.dot(rad_unit) > 0.95, "lateral tri {idx} normal {n_tri:?} expected radial {rad_unit:?}");
        }
    }
    assert!(bottom_tris > 0 && top_tris > 0 && lateral_tris > 0, "expected bottom, top, and lateral triangles");

    // Double mirror involution restores cylinder.
    let m2 = m.mirror(o, n).expect("G05 double mirror");
    let mesh2 = m2.triangulate(t).expect("G05 inv mesh");
    mesh2.validate_closed_manifold().expect("G05 inv closed");
    assert!((mesh2.signed_volume() - v_exact).abs() <= v_tol);
}

#[test]
fn test_brep_mirror_b04_boolean_classification_and_hostiles() {
    // B04: Two 10×9×8 boxes at (0,0,0) and (6,5,4). Overlap is 4×4×4 = 64, union = 720+720-64 = 1376.
    let box_a = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(10.0, 9.0, 8.0)).expect("box A");
    let box_b = BrepSolid::box_dimensions(Vec3::new(6.0, 5.0, 4.0), Vec3::new(10.0, 9.0, 8.0)).expect("box B");

    // Case 1: mirror box A across x = 5 (keeps footprint, flips winding before .not()).
    let mirrored_sym = box_a.mirror(Vec3::new(5.0, 0.0, 0.0), Vec3::X).expect("mirror sym");
    // Case 2: mirror shifted box [-10..0] across x = 0 -> [0..10] (proves non-no-op).
    let box_a_neg = BrepSolid::box_dimensions(Vec3::new(-10.0, 0.0, 0.0), Vec3::new(10.0, 9.0, 8.0)).expect("box A neg");
    let mirrored_moved = box_a_neg.mirror(Vec3::ZERO, Vec3::X).expect("mirror moved");

    for a_m in [&mirrored_sym, &mirrored_moved] {
        let inter = a_m.intersect(&box_b).expect("intersect after mirror");
        let imesh = inter.triangulate(0.05).expect("inter mesh");
        imesh.validate_closed_manifold().expect("inter closed");
        imesh.validate_for_stl(1e-5).expect("inter stl");
        assert!((imesh.signed_volume() - 64.0).abs() <= 1e-7 * 64.0, "inter vol {}", imesh.signed_volume());

        let uni = a_m.union(&box_b).expect("union after mirror");
        let umesh = uni.triangulate(0.05).expect("union mesh");
        umesh.validate_closed_manifold().expect("union closed");
        umesh.validate_for_stl(1e-5).expect("union stl");
        assert!((umesh.signed_volume() - 1376.0).abs() <= 1e-7 * 1376.0, "union vol {}", umesh.signed_volume());
    }

    // Negative boolean control: disjoint box returns recoverable error and leaves mirrored_moved intact.
    let disjoint = BrepSolid::box_dimensions(Vec3::new(100.0, 0.0, 0.0), Vec3::new(5.0, 5.0, 5.0)).expect("disjoint");
    let inter_disjoint = mirrored_moved.intersect(&disjoint);
    assert!(inter_disjoint.is_err() || inter_disjoint.as_ref().is_ok_and(|s| s.is_empty()));
    assert!((mirrored_moved.volume().expect("intact vol") - 720.0).abs() <= 1e-6);

    // Hostile mirror parameters: reject zero, non-finite, far overflow, and 1e17 precision collapse.
    let bad_cases = [
        (Vec3::ZERO, Vec3::ZERO),
        (Vec3::new(f64::NAN, 0.0, 0.0), Vec3::X),
        (Vec3::new(f64::INFINITY, 0.0, 0.0), Vec3::X),
        (Vec3::ZERO, Vec3::new(f64::NAN, 0.0, 0.0)),
        (Vec3::ZERO, Vec3::new(f64::INFINITY, 0.0, 0.0)),
        (Vec3::new(1e308, 0.0, 0.0), Vec3::X),
        (Vec3::new(1e17, 0.0, 0.0), Vec3::X),
    ];
    for (origin, normal) in bad_cases {
        assert!(box_a.mirror(origin, normal).is_err(), "BrepSolid::mirror({origin:?}, {normal:?}) must fail");
        let mut r = Recipe::new();
        r.add_feature(1, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(10.0, 9.0, 8.0) });
        r.add_feature(2, FeatureOp::Mirror { target_id: 1, origin, normal });
        assert!(BrepSolid::evaluate_recipe(&r).is_err(), "EvaluateRecipe mirror({origin:?}, {normal:?}) must fail");
    }

    // Robust normal normalization: finite huge (1e308,0,0), subnormal, and rescaled normals succeed cleanly!
    for good_normal in [Vec3::new(1e308, 0.0, 0.0), Vec3::new(f64::MIN_POSITIVE * 1e-10, 0.0, 0.0), Vec3::new(3e100, 0.0, 0.0)] {
        let m = box_a.mirror(Vec3::new(5.0, 0.0, 0.0), good_normal).expect("robustly normalized normal must succeed");
        let mesh = m.triangulate(0.05).expect("mesh");
        mesh.validate_closed_manifold().expect("closed");
        assert!((mesh.signed_volume() - 720.0).abs() <= 1e-7 * 720.0);
    }

    // Thin long plate (1e12 × 100 × 0.01) mirrored across x = 0 preserves thin Z exactly and validates cleanly.
    let plate = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(1e12, 100.0, 0.01)).expect("long thin plate");
    let plate_m = plate.mirror(Vec3::ZERO, Vec3::X).expect("exact x=0 mirror of 1e12×100×0.01 plate must succeed");
    let plate_mesh = plate_m.triangulate(0.05).expect("plate mesh");
    let plate_rep = plate_mesh.validate_closed_manifold().expect("mirrored thin plate must pass validate_closed_manifold");
    assert_eq!(plate_rep.open_edges, 0);
    assert_eq!(plate_rep.non_manifold_edges, 0);
    let pbb = plate_mesh.bounding_box();
    assert!((pbb.min.x + 1e12).abs() <= 1e-3 && pbb.max.x.abs() <= 1e-3);
    assert!(pbb.min.y.abs() <= 1e-9 && (pbb.max.y - 100.0).abs() <= 1e-9);
    assert!(pbb.min.z.abs() <= 1e-12 && (pbb.max.z - 0.01).abs() <= 1e-12);
    assert!((plate_mesh.signed_volume() - 1e12).abs() <= 1e-6 * 1e12);

    // Regression (Codex ronda 2 finding 1): subdivide a longitudinal edge of the mirrored
    // 1e12 × 100 × 0.01 plate off-midpoint at x = -1.0 (1 unit from x = 0), splitting both
    // incident triangles with preserved outward winding. Must validate cleanly in BOTH exact pass
    // and approximate seam-welding pass without collapsing x=0 into x=-1.0!
    let mut sub_plate = plate_mesh.clone();
    let (mut edge_u, mut edge_v) = (None, None);
    for tri in &sub_plate.triangles {
        for e in 0..3 {
            let a = tri[e];
            let b = tri[(e + 1) % 3];
            let pa = sub_plate.positions[a];
            let pb = sub_plate.positions[b];
            if (pa.x - pb.x).abs() > 1e11 && (pa.y - pb.y).abs() < 1e-9 && (pa.z - pb.z).abs() < 1e-9 {
                edge_u = Some(a);
                edge_v = Some(b);
                break;
            }
        }
        if edge_u.is_some() {
            break;
        }
    }
    let (eu, ev) = (edge_u.expect("longitudinal edge u"), edge_v.expect("longitudinal edge v"));
    let pu = sub_plate.positions[eu];
    let pv = sub_plate.positions[ev];
    let split_pt = Vec3::new(-1.0, pu.y, pu.z);
    let split_idx = sub_plate.positions.len();
    sub_plate.positions.push(split_pt);
    let mut split_tris = Vec::with_capacity(sub_plate.triangles.len() + 2);
    let mut split_norms = Vec::with_capacity(sub_plate.normals.len() + 2);
    let mut split_count = 0usize;
    for (idx, &t) in sub_plate.triangles.iter().enumerate() {
        let n = sub_plate.normals[idx];
        let mut matched = false;
        for e in 0..3 {
            let a = t[e];
            let b = t[(e + 1) % 3];
            let c = t[(e + 2) % 3];
            let pa = sub_plate.positions[a];
            let pb = sub_plate.positions[b];
            if ((pa - pu).len() < 1e-6 && (pb - pv).len() < 1e-6) || ((pa - pv).len() < 1e-6 && (pb - pu).len() < 1e-6) {
                split_tris.push([a, split_idx, c]);
                split_tris.push([split_idx, b, c]);
                split_norms.push(n);
                split_norms.push(n);
                split_count += 1;
                matched = true;
                break;
            }
        }
        if !matched {
            split_tris.push(t);
            split_norms.push(n);
        }
    }
    assert_eq!(split_count, 2, "longitudinal edge must be shared by exactly 2 triangles");
    sub_plate.triangles = split_tris;
    sub_plate.normals = split_norms;
    let sub_rep = sub_plate.validate_closed_manifold().expect("subdivided 1e12 plate at x=-1 must validate (exact pass)");
    assert_eq!(sub_rep.open_edges, 0);
    assert_eq!(sub_rep.non_manifold_edges, 0);
    assert!((sub_rep.signed_volume - 1e12).abs() <= 1e-6 * 1e12);

    // Also duplicate and slightly perturb one shared vertex by 1e-9 along Z so Pass 3 (approximate
    // seam welding) executes and STILL distinguishes x = 0 from x = -1.0 without collapsing!
    let mut seam_plate = sub_plate.clone();
    let perturbed_idx = seam_plate.positions.len();
    seam_plate.positions.push(split_pt + Vec3::new(0.0, 0.0, 1e-9));
    for t in &mut seam_plate.triangles {
        if t.contains(&split_idx) {
            for slot in t.iter_mut() {
                if *slot == split_idx {
                    *slot = perturbed_idx;
                }
            }
            break;
        }
    }
    let seam_rep = seam_plate.validate_closed_manifold().expect("subdivided 1e12 plate with 1e-9 seam must validate (welded pass)");
    assert_eq!(seam_rep.open_edges, 0);
    assert_eq!(seam_rep.non_manifold_edges, 0);

    // Hostile far-plane and precision-destroying oblique controls on the same thin plate MUST fail cleanly.
    assert!(plate.mirror(Vec3::new(0.0, 0.0, 1e14), Vec3::Z).is_err(), "far Z plane 1e14 collapses 0.01 thickness");
    assert!(plate.mirror(Vec3::ZERO, Vec3::new(0.6, 0.0, 0.8)).is_err(), "oblique mirror mixing 1e12 into 0.01 thickness must fail");
}

#[test]
fn test_brep_sphere_g01_exact_nurbs_surfaces_and_k49() {
    use truck_modeling::{ParametricSurface, ParametricSurface3D, Surface};

    // G01 / K49: R = 3 at origin via both direct API and EvaluateRecipe.
    let s_api = BrepSolid::sphere(Vec3::ZERO, 3.0).expect("BrepSolid::sphere K49");
    let mut rec = Recipe::new();
    rec.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 3.0 });
    let s_rec = BrepSolid::evaluate_recipe(&rec).expect("EvaluateRecipe Sphere K49");

    for sol in [&s_api, &s_rec] {
        assert_eq!(sol.boundaries_count(), 1, "sphere must have 1 closed boundary shell");
        let shell = &sol.inner.boundaries()[0];
        assert_eq!(shell.len(), 6, "exact cubed-sphere B-Rep must have 6 congruent NURBS faces independent of mesh tolerance");

        // Sample underlying B-Rep NURBS surfaces directly (independent of tessellation!) across
        // corners, edges, and interiors of all 6 faces: exact radius 3.0 and unit outward normal!
        let sample_params = [0.0, 0.25, 0.5, 0.75, 1.0];
        for (f_idx, face) in shell.face_iter().enumerate() {
            let surf = face.oriented_surface();
            assert!(matches!(surf, Surface::NurbsSurface(_)), "face {f_idx} must be an exact Surface::NurbsSurface, not planar facets");
            for &u in &sample_params {
                for &v in &sample_params {
                    let p = surf.subs(u, v);
                    let pv = Vec3::new(p.x, p.y, p.z);
                    let r_err = (pv.len() - 3.0).abs();
                    assert!(r_err < 1e-13, "face {f_idx} ({u},{v}) deviated from exact sphere by {r_err:.3e}");
                    let n = surf.normal(u, v);
                    let nv = Vec3::new(n.x, n.y, n.z);
                    assert!(nv.is_finite() && (nv.len() - 1.0).abs() < 1e-12, "face {f_idx} ({u},{v}) normal must be finite unit");
                    let radial = pv.normalized();
                    assert!(nv.dot(radial) > 1.0 - 1e-12, "face {f_idx} ({u},{v}) normal {nv:?} must equal outward radial {radial:?}");
                }
            }
        }

        let mesh = sol.triangulate(0.02).expect("triangulate K49 sphere");
        let rep = mesh.validate_closed_manifold().expect("K49 sphere closed manifold");
        let stl = mesh.validate_for_stl(1e-5).expect("K49 sphere STL valid");
        assert_eq!(rep.open_edges, 0);
        assert_eq!(rep.non_manifold_edges, 0);
        assert_eq!(stl.degenerate_faces, 0);

        let bb = mesh.bounding_box();
        assert!((bb.min.x + 3.0).abs() < 1e-7 && (bb.max.x - 3.0).abs() < 1e-7);
        assert!((bb.min.y + 3.0).abs() < 1e-7 && (bb.max.y - 3.0).abs() < 1e-7);
        assert!((bb.min.z + 3.0).abs() < 1e-7 && (bb.max.z - 3.0).abs() < 1e-7);

        let v_exact = 36.0 * std::f64::consts::PI;
        let a_exact = 36.0 * std::f64::consts::PI;
        assert!((mesh.signed_volume() - v_exact).abs() <= 0.01 * v_exact);
        assert!((mesh.surface_area() - a_exact).abs() <= 0.01 * a_exact);
        assert_convex_outward_mesh(&mesh, Vec3::ZERO);
    }
}

#[test]
fn test_brep_sphere_g02_refinement_convergence() {
    let c = Vec3::new(3.0, -2.0, 5.0);
    let r = 10.0;
    let s = BrepSolid::sphere(c, r).expect("sphere R=10");
    let v_exact = (4.0 / 3.0) * std::f64::consts::PI * r * r * r;
    let a_exact = 4.0 * std::f64::consts::PI * r * r;

    let mut prev_v_err = f64::INFINITY;
    let mut prev_a_err = f64::INFINITY;
    for tol in [0.5, 0.1, 0.05, 0.02, 0.01] {
        let mesh = s.triangulate(tol).expect("triangulate sphere");
        let rep = mesh.validate_closed_manifold().expect("closed manifold");
        mesh.validate_for_stl(1e-5).expect("stl valid");
        assert_eq!(rep.open_edges, 0);
        assert_eq!(rep.non_manifold_edges, 0);
        assert_eq!(rep.degenerate_faces, 0);
        for p in &mesh.positions {
            assert!(((*p - c).len() - r).abs() < 1e-12, "vertex must lie on exact sphere surface");
        }
        assert_convex_outward_mesh(&mesh, c);

        let v_err = (mesh.signed_volume() - v_exact).abs() / v_exact;
        let a_err = (mesh.surface_area() - a_exact).abs() / a_exact;
        assert!(v_err < prev_v_err, "volume error must decrease on refinement tol={tol}: {v_err} vs {prev_v_err}");
        assert!(a_err < prev_a_err, "area error must decrease on refinement tol={tol}: {a_err} vs {prev_a_err}");
        prev_v_err = v_err;
        prev_a_err = a_err;
    }
    assert!(prev_v_err < 0.002, "fine volume error at t=0.01 must be < 0.2%, got {prev_v_err}");
    assert!(prev_a_err < 0.001, "fine area error at t=0.01 must be < 0.1%, got {prev_a_err}");

    // Explicit rejection of invalid tolerances.
    assert!(s.triangulate(0.005).is_err());
    assert!(s.triangulate(0.0).is_err());
    assert!(s.triangulate(f64::NAN).is_err());
}

#[test]
fn test_brep_sphere_g03_transforms_step_and_snapshot() {
    let c0 = Vec3::new(3.0, -2.0, 5.0);
    let r0 = 10.0;
    let s0 = BrepSolid::sphere(c0, r0).expect("sphere R=10");
    let v0 = (4.0 / 3.0) * std::f64::consts::PI * r0 * r0 * r0;
    let a0 = 4.0 * std::f64::consts::PI * r0 * r0;

    // 1. Translate (12, -7, 4) -> center (15, -9, 9)
    let s_tr = s0.translate(Vec3::new(12.0, -7.0, 4.0)).expect("translate sphere");
    // 2. Rotate +90 deg around Z through (1,1,1) -> center (4, 3, 5)
    let s_rot = s0.rotate(Vec3::new(1.0, 1.0, 1.0), Vec3::Z, std::f64::consts::FRAC_PI_2).expect("rotate sphere");
    // 3. Scale by 2.5 about (1,1,1) -> center (6, -6.5, 11), r = 25
    let s_sc_up = s0.scale(Vec3::new(1.0, 1.0, 1.0), 2.5).expect("scale up sphere");
    // 4. Scale by 0.4 about (1,1,1) -> center (1.8, -0.2, 2.6), r = 4
    let s_sc_dn = s0.scale(Vec3::new(1.0, 1.0, 1.0), 0.4).expect("scale down sphere");
    // 5. Oblique mirror across o=(1,1,1), n=(1,2,2) (n·n = 9)
    let o_m = Vec3::new(1.0, 1.0, 1.0);
    let n_m = Vec3::new(1.0, 2.0, 2.0);
    let c_mir = c0 - n_m * (2.0 * (c0 - o_m).dot(n_m) / 9.0);
    let s_mir = s0.mirror(o_m, n_m).expect("mirror sphere");
    let s_mir2 = s_mir.mirror(o_m, n_m).expect("double mirror sphere");

    let cases: [(&str, &BrepSolid, Vec3, f64); 6] = [
        ("translate", &s_tr, Vec3::new(15.0, -9.0, 9.0), r0),
        ("rotate", &s_rot, Vec3::new(4.0, 3.0, 5.0), r0),
        ("scale_up", &s_sc_up, Vec3::new(6.0, -6.5, 11.0), r0 * 2.5),
        ("scale_dn", &s_sc_dn, Vec3::new(1.8, -0.2, 2.6), r0 * 0.4),
        ("mirror", &s_mir, c_mir, r0),
        ("mirror2", &s_mir2, c0, r0),
    ];

    for (label, sol, exp_c, exp_r) in cases {
        let mesh = sol.triangulate(0.05).expect(label);
        mesh.validate_closed_manifold().expect(label);
        mesh.validate_for_stl(1e-5).expect(label);
        for p in &mesh.positions {
            assert!(((*p - exp_c).len() - exp_r).abs() < 1e-10 * exp_r, "{label}: vertex radius error");
        }
        assert_convex_outward_mesh(&mesh, exp_c);
        let scale = exp_r / r0;
        let exp_v = v0 * scale.powi(3);
        let exp_a = a0 * scale.powi(2);
        let chord_ratio = 1.0 - (0.05 / exp_r);
        let min_v = exp_v * chord_ratio.powi(3) * (1.0 - 1e-6);
        let min_a = exp_a * chord_ratio.powi(2) * (1.0 - 1e-6);
        assert!(
            mesh.signed_volume() >= min_v && mesh.signed_volume() <= exp_v * (1.0 + 1e-6),
            "{label}: vol {} outside inscribed chordal bound [{min_v}, {exp_v}]",
            mesh.signed_volume()
        );
        assert!(
            mesh.surface_area() >= min_a && mesh.surface_area() <= exp_a * (1.0 + 1e-6),
            "{label}: area {} outside inscribed chordal bound [{min_a}, {exp_a}]",
            mesh.surface_area()
        );

        // P02 STEP export + real ISO 10303-21 Part-21 re-import check on every transformed sphere (including det=-1 mirror!).
        let step_path = std::env::temp_dir().join(format!("b4_step_{label}_{}.step", std::process::id()));
        sol.export_step(&step_path).expect("export_step");
        let step_txt = std::fs::read_to_string(&step_path).expect("read step");
        let _ = std::fs::remove_file(&step_path);
        assert!(step_txt.contains("ISO-10303-21;"), "{label}: STEP header");
        assert!(step_txt.contains("RATIONAL_B_SPLINE_SURFACE"), "{label}: STEP must export exact rational B-spline surfaces");
        assert!(step_txt.contains("CLOSED_SHELL"), "{label}: STEP must contain CLOSED_SHELL");
        assert!(!step_txt.contains("Transform is not regular"), "{label}: STEP transform must succeed cleanly");
        assert_step_reimport_valid(label, &step_txt, 6, min_v, exp_v * (1.0 + 1e-6));

        // P03 Snapshot round-trip preserves exact 6-face NURBS topology and outward metrics.
        let snap = sol.to_snapshot().expect("to_snapshot");
        let restored = BrepSolid::from_snapshot(&snap).expect("from_snapshot");
        assert_eq!(restored.boundaries_count(), 1);
        assert_eq!(restored.inner.boundaries()[0].len(), 6);
        let rmesh = restored.triangulate(0.05).expect("restored mesh");
        rmesh.validate_closed_manifold().expect("restored closed");
        assert!((rmesh.signed_volume() - mesh.signed_volume()).abs() <= 1e-9 * exp_v);
    }

    // Combined recipe chain re-evaluates identically and leaves original s0 intact.
    let mut chain = Recipe::new();
    chain.add_feature(1, FeatureOp::Sphere { center: c0, radius: r0 });
    chain.add_feature(2, FeatureOp::Translation { target_id: 1, delta: Vec3::new(12.0, -7.0, 4.0) });
    chain.add_feature(3, FeatureOp::Mirror { target_id: 2, origin: o_m, normal: n_m });
    let eval_chain = BrepSolid::evaluate_recipe(&chain).expect("evaluate sphere chain");
    let cmesh = eval_chain.triangulate(0.05).expect("chain mesh");
    cmesh.validate_closed_manifold().expect("chain closed");
    assert!((cmesh.signed_volume() - v0).abs() <= 0.01 * v0);
    assert!((s0.bounding_box().min.x - (c0.x - r0)).abs() < 0.05, "original s0 untouched");
}

#[test]
fn test_brep_sphere_g04_scale_precision_and_h01_hostiles() {
    // Below MIN_BREP_SPHERE_RADIUS -> explicit InvalidGeometry (not silent mesh proxy in B-Rep).
    for small_r in [1e-10, 1e-6, 5e-5] {
        assert!(BrepSolid::sphere(Vec3::ZERO, small_r).is_err(), "r={small_r} must fail B-Rep minimum");
        let mut r = Recipe::new();
        r.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: small_r });
        assert!(BrepSolid::evaluate_recipe(&r).is_err());
    }

    // Boundary radius r = 1e-4 and r = 0.01 succeed cleanly.
    for ok_r in [cadcraft_doc::solid3d::MIN_BREP_SPHERE_RADIUS, 0.01] {
        let s = BrepSolid::sphere(Vec3::ZERO, ok_r).expect("valid B-Rep sphere");
        let m = s.triangulate(0.05).expect("mesh");
        m.validate_closed_manifold().expect("closed");
        assert!(m.signed_volume() > 0.0);
    }

    // Georeferenced sphere at 1e9 with R = 10 preserves exact shifted signed volume.
    let geo_c = Vec3::new(1e9, -2e9, 3e9);
    let geo_s = BrepSolid::sphere(geo_c, 10.0).expect("georeferenced sphere");
    let geo_m = geo_s.triangulate(0.05).expect("georeferenced mesh");
    geo_m.validate_closed_manifold().expect("georeferenced closed");
    let v_exact = (4.0 / 3.0) * std::f64::consts::PI * 1000.0;
    assert!((geo_m.signed_volume() - v_exact).abs() <= 0.01 * v_exact);

    // Hostile parameters: zero, negative, NaN, Inf, huge radius, extreme 1e17 center.
    let bad = [
        (Vec3::ZERO, 0.0),
        (Vec3::ZERO, -3.0),
        (Vec3::ZERO, f64::NAN),
        (Vec3::ZERO, f64::INFINITY),
        (Vec3::new(f64::NAN, 0.0, 0.0), 5.0),
        (Vec3::new(f64::INFINITY, 0.0, 0.0), 5.0),
        (Vec3::ZERO, 1e308),
        (Vec3::new(1e17, 0.0, 0.0), 5.0),
    ];
    for (c, r) in bad {
        assert!(BrepSolid::sphere(c, r).is_err(), "hostile sphere({c:?}, {r}) must fail");
    }
}

#[test]
fn test_brep_sphere_b02_drilled_and_b05_mirrored() {
    let s = BrepSolid::sphere(Vec3::ZERO, 10.0).expect("sphere R=10");

    // B02: Sphere R=10 minus vertical through-cylinder r=3, Z=[-20,20] -> V = 4*pi*(100-9)^(3/2)/3.
    let cyl = BrepSolid::cylinder(Vec3::new(0.0, 0.0, -20.0), 3.0, 40.0, Vec3::Z).expect("drill cyl");
    let drilled = s.subtract(&cyl, SubtractOptions::default()).expect("B02 sphere minus cyl");
    let d_mesh = drilled.triangulate(0.05).expect("B02 mesh");
    d_mesh.validate_closed_manifold().expect("B02 drilled sphere must be closed manifold");
    d_mesh.validate_for_stl(1e-5).expect("B02 drilled sphere must pass STL validation");
    let v_drilled = 4.0 * std::f64::consts::PI * (91.0_f64).powf(1.5) / 3.0;
    assert!((d_mesh.signed_volume() - v_drilled).abs() <= 0.01 * v_drilled, "B02 vol {} vs {v_drilled}", d_mesh.signed_volume());
    // Check cylindrical hole wall normals point INWARD toward Z axis.
    let mut hole_tris = 0usize;
    for (idx, tri) in d_mesh.triangles.iter().enumerate() {
        let p0 = d_mesh.positions[tri[0]];
        let p1 = d_mesh.positions[tri[1]];
        let p2 = d_mesh.positions[tri[2]];
        let c = (p0 + p1 + p2) * (1.0 / 3.0);
        let r_xy = c.x.hypot(c.y);
        if (r_xy - 3.0).abs() < 0.15 && c.z.abs() < 8.5 {
            hole_tris += 1;
            let to_axis = Vec3::new(-c.x, -c.y, 0.0).normalized();
            assert!(d_mesh.normals[idx].dot(to_axis) > 0.9, "B02 hole wall normal must point toward axis");
        }
    }
    assert!(hole_tris > 0, "expected cylindrical hole wall triangles in B02");

    // B05: Mirror the drilled sphere (off-center translation + mirror + STEP export) and verify orientation & closure!
    let shifted_drilled = drilled.translate(Vec3::new(20.0, 0.0, 0.0)).expect("shift B02");
    let mirrored_drilled = shifted_drilled.mirror(Vec3::new(50.0, 0.0, 0.0), Vec3::X).expect("B05 mirror drilled sphere");
    let md_mesh = mirrored_drilled.triangulate(0.05).expect("B05 mesh");
    md_mesh.validate_closed_manifold().expect("B05 mirrored drilled sphere must be closed manifold");
    md_mesh.validate_for_stl(1e-5).expect("B05 mirrored drilled sphere STL valid");
    assert!((md_mesh.signed_volume() - v_drilled).abs() <= 0.01 * v_drilled);
    let md_bb = md_mesh.bounding_box();
    assert!((md_bb.min.x - 70.0).abs() < 0.05 && (md_bb.max.x - 90.0).abs() < 0.05, "B05 mirrored center at x=80: {md_bb:?}");
    let step_path = std::env::temp_dir().join(format!("b4_b05_mirrored_drilled_{}.step", std::process::id()));
    mirrored_drilled.export_step(&step_path).expect("B05 STEP export");
    let step_txt = std::fs::read_to_string(&step_path).expect("read B05 step");
    let _ = std::fs::remove_file(&step_path);
    assert!(step_txt.contains("CLOSED_SHELL") && step_txt.contains("RATIONAL_B_SPLINE_SURFACE"));
    assert_step_unique_ids("B05_mirrored_drilled", &step_txt);
    assert!(truck_stepio::r#in::Table::from_step(&step_txt).is_some(), "B05 mirrored drilled STEP must parse cleanly with ISO 10303-21 parser");
}

fn assert_step_unique_ids(label: &str, step_txt: &str) {
    let mut ids = HashSet::new();
    for line in step_txt.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#')
            && let Some((id_str, _)) = trimmed.split_once('=')
        {
            assert!(ids.insert(id_str.trim().to_string()), "{label}: duplicate STEP entity id {id_str}");
        }
    }
    assert!(!ids.is_empty(), "{label}: STEP file has no entity instances");
}

/// Parses an exported ISO 10303-21 STEP text using `truck_stepio::r#in::Table::from_step`,
/// converts its `CLOSED_SHELL` back to a `CompressedShell`, triangulates the re-imported shell,
/// and verifies positive signed volume within `[min_vol, max_vol]`.
fn assert_step_reimport_valid(label: &str, step_txt: &str, expected_faces: usize, min_vol: f64, max_vol: f64) {
    use truck_meshalgo::prelude::{MeshableShape, MeshedShape};

    assert_step_unique_ids(label, step_txt);
    let table = truck_stepio::r#in::Table::from_step(step_txt).unwrap_or_else(|| panic!("{label}: ISO 10303-21 parse failed"));
    let step_shell = table.shell.values().next().unwrap_or_else(|| panic!("{label}: no CLOSED_SHELL in parsed STEP table"));
    let cshell = table.to_compressed_shell(step_shell).unwrap_or_else(|e| panic!("{label}: STEP shell conversion failed: {e:?}"));
    assert_eq!(cshell.faces.len(), expected_faces, "{label}: STEP re-imported face count mismatch");
    let poly = cshell.triangulation(0.05).to_polygon();
    let positions: Vec<Vec3> = poly.positions().iter().map(|p| Vec3::new(p.x, p.y, p.z)).collect();
    let mut triangles = Vec::new();
    let mut normals = Vec::new();
    for face in poly.faces().face_iter() {
        if face.len() == 3 {
            let (i0, i1, i2) = (face[0].pos, face[1].pos, face[2].pos);
            triangles.push([i0, i1, i2]);
            normals.push((positions[i1] - positions[i0]).cross(positions[i2] - positions[i0]).normalized());
        } else if face.len() == 4 {
            let (i0, i1, i2, i3) = (face[0].pos, face[1].pos, face[2].pos, face[3].pos);
            triangles.push([i0, i1, i2]);
            triangles.push([i0, i2, i3]);
            normals.push((positions[i1] - positions[i0]).cross(positions[i2] - positions[i0]).normalized());
            normals.push((positions[i2] - positions[i0]).cross(positions[i3] - positions[i0]).normalized());
        }
    }
    let reimported = TriangleMesh { positions, triangles, normals };
    reimported.validate_closed_manifold().unwrap_or_else(|e| panic!("{label}: STEP re-imported mesh not closed manifold: {e}"));
    let vol = reimported.signed_volume();
    assert!(
        vol >= min_vol && vol <= max_vol,
        "{label}: STEP re-imported signed volume {vol} outside [{min_vol}, {max_vol}] (check det=-1 orientation!)"
    );
}

#[test]
fn test_brep_sphere_b01_box_cuts() {
    let s = BrepSolid::sphere(Vec3::ZERO, 10.0).expect("sphere R=10");

    // B01: Sphere R=10 and box cutting at z=3 (cap height h=7, V_cap = pi*49*(10 - 7/3)).
    let box_cap = BrepSolid::box_dimensions(Vec3::new(-20.0, -20.0, 3.0), Vec3::new(40.0, 40.0, 20.0)).expect("cap box");
    let v_cap = std::f64::consts::PI * 49.0 * (10.0 - 7.0 / 3.0);
    let cap_and = s.intersect(&box_cap).expect("B01 cap intersect");
    assert_eq!(cap_and.boundaries_count(), 1);
    let cap_vol = cap_and.volume().expect("B01 cap vol");
    assert!((cap_vol - v_cap).abs() <= 0.015 * v_cap, "B01 cap vol {cap_vol} vs {v_cap}");
    let box_minus_s = box_cap.subtract(&s, SubtractOptions::default()).expect("B01 box minus sphere");
    assert_eq!(box_minus_s.boundaries_count(), 1);
    let bms_exp = 40.0 * 40.0 * 20.0 - v_cap;
    assert!((box_minus_s.volume().expect("bms vol") - bms_exp).abs() <= 0.01 * bms_exp);
}

#[test]
fn test_brep_sphere_b03_lens_b04_limits_and_recipe_dag_transitions() {
    let s = BrepSolid::sphere(Vec3::ZERO, 10.0).expect("sphere R=10");
    let v_sphere = (4.0 / 3.0) * std::f64::consts::PI * 1000.0;

    // B03: Sphere-sphere lens (two R=10 separated by d=8 -> V_lens = pi*(4R+d)*(2R-d)^2/12 = 576*pi).
    let s2 = BrepSolid::sphere(Vec3::new(8.0, 0.0, 0.0), 10.0).expect("sphere 2");
    let lens = s.intersect(&s2).expect("B03 sphere-sphere lens");
    let v_lens = std::f64::consts::PI * 48.0 * 144.0 / 12.0;
    assert!((lens.volume().expect("lens vol") - v_lens).abs() <= 0.015 * v_lens);

    // B04 limits: disjoint intersection -> empty solid; contained -> recoverable without panic; operands intact.
    let s_far = BrepSolid::sphere(Vec3::new(30.0, 0.0, 0.0), 10.0).expect("disjoint sphere");
    let inter_far = s.intersect(&s_far);
    assert!(inter_far.is_err() || inter_far.as_ref().is_ok_and(|x| x.is_empty()), "disjoint spheres must yield empty or error");
    let s_inner = BrepSolid::sphere(Vec3::ZERO, 3.0).expect("contained sphere");
    let _ = s.intersect(&s_inner); // Must never panic (recoverable Ok or Err)
    assert!((s.volume().expect("s intact") - v_sphere).abs() <= 0.01 * v_sphere);

    // Recipe DAG validation: disconnected multi-root [Sphere(1), Box(2)] rejected.
    let mut bad = Recipe::new();
    bad.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 5.0 });
    bad.add_feature(2, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(5.0, 5.0, 5.0) });
    assert!(BrepSolid::evaluate_recipe(&bad).is_err());

    // Demote-then-re-promote round-trip: 10 -> 1e-10 -> 10 evaluates cleanly to exact B-Rep sphere.
    let mut bounce = Recipe::new();
    bounce.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 10.0 });
    bounce.add_feature(2, FeatureOp::Scale { target_id: 1, origin: Vec3::ZERO, factor: 1e-11 });
    bounce.add_feature(3, FeatureOp::Scale { target_id: 2, origin: Vec3::ZERO, factor: 1e11 });
    let bounced = BrepSolid::evaluate_recipe(&bounce).expect("10 -> 1e-10 -> 10 round-trip");
    assert!((bounced.volume().expect("bounced vol") - v_sphere).abs() <= 0.01 * v_sphere);

    // Promoted tiny sphere feeds a boolean cleanly: Sphere(1e-10) -> Scale(1e11) -> Subtract(Cylinder).
    let mut prom_bool = Recipe::new();
    prom_bool.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 1e-10 });
    prom_bool.add_feature(2, FeatureOp::Scale { target_id: 1, origin: Vec3::ZERO, factor: 1e11 });
    prom_bool.add_feature(3, FeatureOp::Cylinder { center: Vec3::new(0.0, 0.0, -20.0), radius: 3.0, height: 40.0, axis: Vec3::Z });
    prom_bool.add_feature(4, FeatureOp::Boolean { kind: BooleanKind::Difference, target_id: 2, tool_id: 3, oversized: false });
    let drilled_prom = BrepSolid::evaluate_recipe(&prom_bool).expect("promoted tiny sphere boolean");
    let v_drilled = 4.0 * std::f64::consts::PI * (91.0_f64).powf(1.5) / 3.0;
    assert!((drilled_prom.volume().expect("drilled promoted vol") - v_drilled).abs() <= 0.01 * v_drilled);
}

#[test]
fn test_validate_closed_manifold_order_invariant_across_quantization_boundary() {
    // Construct a closed unit cube whose split seam vertices differ by 1e-9 (<< axis_tol = 1e-6)
    // and sit at arbitrary offsets that would straddle a single-grid `.round()` cell wall under
    // different `origin_ref` choices. 27-neighbor exact-distance seam welding must accept every
    // cyclic vertex/triangle permutation while still rejecting a genuinely open cube.
    let cube = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(10.0, 10.0, 10.0)).expect("cube");
    let base = cube.triangulate(0.05).expect("mesh");
    assert_eq!(base.triangles.len(), 12);

    // Duplicate all triangle vertices so each face has independent vertex indices, then perturb
    // every duplicate on face >= 1 by 1e-9 along X/Y/Z so Pass 2 exact bit equality misses and
    // Pass 3 seam welding is exercised across shifting `origin_ref` positions.
    let mut positions = Vec::new();
    let mut triangles = Vec::new();
    let mut normals = Vec::new();
    for (ti, tri) in base.triangles.iter().enumerate() {
        let base_idx = positions.len();
        let jitter = if ti % 2 == 0 { 0.0 } else { 1e-9 };
        for &vi in tri {
            let p = base.positions[vi];
            positions.push(Vec3::new(p.x + jitter, p.y - jitter, p.z + 0.5 * jitter));
        }
        triangles.push([base_idx, base_idx + 1, base_idx + 2]);
        normals.push(base.normals[ti]);
    }
    for shift in 0..triangles.len() {
        let mut rot_tris = triangles.clone();
        rot_tris.rotate_left(shift);
        let mut rot_pos = positions.clone();
        rot_pos.rotate_left(shift * 3);
        let mapped_tris: Vec<[usize; 3]> = (0..rot_tris.len()).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect();
        let mesh = TriangleMesh { positions: rot_pos, triangles: mapped_tris, normals: normals.clone() };
        let rep = mesh.validate_closed_manifold().expect("sub-tolerance seam must weld deterministically regardless of origin_ref");
        assert_eq!(rep.open_edges, 0);
        assert_eq!(rep.unique_vertex_count, 8);
    }

    // Removing one triangle must still be rejected as open.
    let mut open = TriangleMesh { positions, triangles, normals };
    open.triangles.pop();
    assert!(open.validate_closed_manifold().is_err());

    // Codex Finding 1 regression: 4-face tetrahedron with 3 corner samples
    // A=(0,0,0), B=(0.75e-6,0,0), C=(1.5e-6,0,0) (tol_x = 1e-6): |A-B|<=tol and |B-C|<=tol
    // but |A-C|=1.5e-6 > tol. Every one of the 24 face permutations must agree (rejecting the
    // over-diameter cluster deterministically), while a tightened 3-sample corner within tol
    // (0, 0.4e-6, 0.8e-6) must accept all 24 permutations with 4 canonical vertices.
    let x = Vec3::new(1.0, 0.0, 0.0);
    let y = Vec3::new(0.0, 1.0, 0.0);
    let z = Vec3::new(0.0, 0.0, 1.0);
    let build_tet = |a: Vec3, b: Vec3, c: Vec3, order: [usize; 4]| -> TriangleMesh {
        let faces = [[a, y, x], [b, x, z], [c, z, y], [x, y, z]];
        let mut pos = Vec::with_capacity(12);
        let mut tris = Vec::with_capacity(4);
        let mut norms = Vec::with_capacity(4);
        for (idx, &fi) in order.iter().enumerate() {
            let [p0, p1, p2] = faces[fi];
            pos.push(p0);
            pos.push(p1);
            pos.push(p2);
            tris.push([idx * 3, idx * 3 + 1, idx * 3 + 2]);
            norms.push((p1 - p0).cross(p2 - p0).normalized());
        }
        TriangleMesh { positions: pos, triangles: tris, normals: norms }
    };

    let mut perms = Vec::with_capacity(24);
    for i in 0..4 {
        for j in 0..4 {
            if j == i {
                continue;
            }
            for k in 0..4 {
                if k == i || k == j {
                    continue;
                }
                let l = 6 - i - j - k;
                perms.push([i, j, k, l]);
            }
        }
    }
    assert_eq!(perms.len(), 24);

    let amb_a = Vec3::ZERO;
    let amb_b = Vec3::new(0.75e-6, 0.0, 0.0);
    let amb_c = Vec3::new(1.5e-6, 0.0, 0.0);
    for &perm in &perms {
        let tet = build_tet(amb_a, amb_b, amb_c, perm);
        assert!(
            tet.validate_closed_manifold().is_err(),
            "over-diameter corner cluster (1.5e-6 > 1e-6) must fail deterministically for perm {perm:?}"
        );
    }

    let ok_a = Vec3::ZERO;
    let ok_b = Vec3::new(0.4e-6, 0.0, 0.0);
    let ok_c = Vec3::new(0.8e-6, 0.0, 0.0);
    for &perm in &perms {
        let tet = build_tet(ok_a, ok_b, ok_c, perm);
        let rep = tet.validate_closed_manifold().unwrap_or_else(|e| panic!("within-tolerance corner cluster must weld for perm {perm:?}: {e}"));
        assert_eq!(rep.unique_vertex_count, 4);
        assert_eq!(rep.open_edges, 0);
    }

    // Codex Round-2 Finding 1 regression: exact IEEE-754 f64 pair whose distance <= tol_x yet
    // whose naive `floor((v - bb.min) / tol_x)` values differed by 2 cells (`903910` vs `903912`).
    let min_x = -0.432_892_114_416_956_5_f64;
    let max_x = 0.512_229_413_135_739_8_f64;
    let px = 0.421_413_630_674_728_65_f64;
    let qx = 0.421_414_575_796_256_2_f64;
    let tol_expected = (max_x - min_x) * 1e-6;
    assert!((qx - px) <= tol_expected, "pair must satisfy qx - px <= tol_x");
    let r2_a = Vec3::new(px, 0.0, 0.0);
    let r2_b = Vec3::new(qx, 0.0, 0.0);
    let r2_x = Vec3::new(min_x, 0.0, 0.0);
    let r2_y = Vec3::new(max_x, 1.0, 0.0);
    let r2_z = Vec3::new(max_x, 0.0, 1.0);
    let r2_faces = [[r2_a, r2_x, r2_y], [r2_b, r2_z, r2_x], [r2_a, r2_y, r2_z], [r2_x, r2_z, r2_y]];
    let mut r2_pos = Vec::with_capacity(12);
    let mut r2_tris = Vec::with_capacity(4);
    let mut r2_norms = Vec::with_capacity(4);
    for (idx, &[p0, p1, p2]) in r2_faces.iter().enumerate() {
        r2_pos.push(p0);
        r2_pos.push(p1);
        r2_pos.push(p2);
        r2_tris.push([idx * 3, idx * 3 + 1, idx * 3 + 2]);
        r2_norms.push((p1 - p0).cross(p2 - p0).normalized());
    }
    let r2_mesh = TriangleMesh { positions: r2_pos, triangles: r2_tris, normals: r2_norms };
    let r2_rep = r2_mesh.validate_closed_manifold().expect("f64 cell-rounding boundary seam pair <= tol_x must weld");
    assert_eq!(r2_rep.unique_vertex_count, 4);
    assert_eq!(r2_rep.open_edges, 0);
}

#[test]
fn test_brep_sphere_recipe_rejects_collapsed_transforms_direct_and_in_boolean() {
    // Codex Finding 2 regression: pure sphere transforms whose destination center breaks f64 ULP
    // conditioning must be rejected explicitly by `Recipe::evaluate()` (both directly and when
    // feeding subsequent scale or boolean ops) instead of silently dropping analytic tracking.
    let mut r_tr = Recipe::new();
    r_tr.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 1.0 });
    r_tr.add_feature(2, FeatureOp::Translation { target_id: 1, delta: Vec3::new(1e17, 0.0, 0.0) });
    assert!(matches!(BrepSolid::evaluate_recipe(&r_tr), Err(BrepError::InvalidGeometry(_))));

    let mut r_tr_scale = r_tr.clone();
    r_tr_scale.add_feature(3, FeatureOp::Scale { target_id: 2, origin: Vec3::new(1e17, 0.0, 0.0), factor: 2.0 });
    assert!(matches!(BrepSolid::evaluate_recipe(&r_tr_scale), Err(BrepError::InvalidGeometry(_))));

    let mut r_tr_bool = r_tr;
    r_tr_bool.add_feature(3, FeatureOp::Box { origin: Vec3::new(1e17, 0.0, 0.0), size: Vec3::new(10.0, 10.0, 10.0) });
    r_tr_bool.add_feature(4, FeatureOp::Boolean { kind: BooleanKind::Difference, target_id: 2, tool_id: 3, oversized: false });
    assert!(matches!(BrepSolid::evaluate_recipe(&r_tr_bool), Err(BrepError::InvalidGeometry(_))));

    let mut r_rot = Recipe::new();
    r_rot.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 1.0 });
    r_rot.add_feature(2, FeatureOp::Rotation { target_id: 1, origin: Vec3::new(1e17, 0.0, 0.0), axis: Vec3::Z, angle: std::f64::consts::PI });
    assert!(matches!(BrepSolid::evaluate_recipe(&r_rot), Err(BrepError::InvalidGeometry(_))));

    let mut r_mir = Recipe::new();
    r_mir.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 1.0 });
    r_mir.add_feature(2, FeatureOp::Mirror { target_id: 1, origin: Vec3::new(1e17, 0.0, 0.0), normal: Vec3::X });
    assert!(matches!(BrepSolid::evaluate_recipe(&r_mir), Err(BrepError::InvalidGeometry(_))));

    // Codex Round-2 Finding 2 regression: effective-zero rotation (`|eff_angle| <= 1e-15`) and
    // effective-unit scale (`|factor - 1| <= 1e-15`) about a huge pivot (1e17, 0, 0) are no-ops
    // in B-Rep; analytic sphere tracking and subsequent demote/re-promote MUST stay at origin
    // instead of drifting to y ~= -100.
    let mut r_noop_rot = Recipe::new();
    r_noop_rot.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 1.0 });
    r_noop_rot.add_feature(2, FeatureOp::Rotation { target_id: 1, origin: Vec3::new(1e17, 0.0, 0.0), axis: Vec3::Z, angle: 1e-15 });
    r_noop_rot.add_feature(3, FeatureOp::Scale { target_id: 2, origin: Vec3::ZERO, factor: 1e-10 });
    r_noop_rot.add_feature(4, FeatureOp::Scale { target_id: 3, origin: Vec3::ZERO, factor: 1e10 });
    let doc_rot = cadcraft_doc::Solid3d::new(r_noop_rot.clone());
    let (c_rot, rad_rot) = doc_rot.evaluated_sphere_params().expect("noop rot analytic params");
    assert!(c_rot.len() < 1e-12 && (rad_rot - 1.0).abs() < 1e-12, "noop rot drifted analytic params: ({c_rot:?}, {rad_rot})");
    let eval_rot = BrepSolid::evaluate_recipe(&r_noop_rot).expect("noop rot + demote + re-promote");
    let bb_rot = eval_rot.triangulate(0.05).expect("mesh noop rot").bounding_box();
    assert!(bb_rot.center().len() < 1e-9, "noop rot B-Rep center drifted to {:?}", bb_rot.center());

    let mut r_noop_scale = Recipe::new();
    r_noop_scale.add_feature(1, FeatureOp::Sphere { center: Vec3::ZERO, radius: 1.0 });
    r_noop_scale.add_feature(2, FeatureOp::Scale { target_id: 1, origin: Vec3::new(1e17, 0.0, 0.0), factor: 1.0 + 5e-16 });
    r_noop_scale.add_feature(3, FeatureOp::Scale { target_id: 2, origin: Vec3::ZERO, factor: 1e-10 });
    r_noop_scale.add_feature(4, FeatureOp::Scale { target_id: 3, origin: Vec3::ZERO, factor: 1e10 });
    let doc_sc = cadcraft_doc::Solid3d::new(r_noop_scale.clone());
    let (c_sc, rad_sc) = doc_sc.evaluated_sphere_params().expect("noop scale analytic params");
    assert!(c_sc.len() < 1e-12 && (rad_sc - 1.0).abs() < 1e-12, "noop scale drifted analytic params: ({c_sc:?}, {rad_sc})");
    let eval_sc = BrepSolid::evaluate_recipe(&r_noop_scale).expect("noop scale + demote + re-promote");
    let bb_sc = eval_sc.triangulate(0.05).expect("mesh noop scale").bounding_box();
    assert!(bb_sc.center().len() < 1e-9, "noop scale B-Rep center drifted to {:?}", bb_sc.center());
}

#[test]
fn test_brep_sphere_scale_bounded_display_and_metrics() {
    for &r in &[10.0_f64, 100.0, 500.0, 2000.0, 10_000.0] {
        let s = BrepSolid::sphere(Vec3::ZERO, r).expect("sphere B-Rep");
        let tol = s.display_tolerance();
        let mesh = s.triangulate(tol).expect("display tessellation");
        mesh.validate_closed_manifold().expect("display mesh must be closed manifold");
        assert!(
            mesh.triangles.len() <= 6000,
            "display tessellation for R={r} must remain O(1) bounded, got {} triangles (tol={tol})",
            mesh.triangles.len()
        );
        let (vol, area, bb) = s.metrics().expect("single-pass metrics");
        let exp_v = (4.0 / 3.0) * std::f64::consts::PI * r * r * r;
        let exp_a = 4.0 * std::f64::consts::PI * r * r;
        assert!((vol - exp_v).abs() / exp_v < 0.006, "R={r} volume mismatch: got {vol}, exp {exp_v}");
        assert!((area - exp_a).abs() / exp_a < 0.006, "R={r} area mismatch: got {area}, exp {exp_a}");
        assert!((bb.min.x + r).abs() < r * 0.02 && (bb.max.x - r).abs() < r * 0.02, "R={r} bbox mismatch: {bb:?}");
    }

    // Explicit fine tessellation (used by STL export) must still honor caller-requested tolerance.
    let s10 = BrepSolid::sphere(Vec3::ZERO, 10.0).expect("R=10 sphere");
    let coarse = s10.triangulate(0.05).expect("0.05 mesh");
    let fine = s10.triangulate(0.02).expect("0.02 mesh");
    assert!(
        fine.triangles.len() > coarse.triangles.len(),
        "explicit fine tolerance 0.02 must still refine beyond 0.05 ({} vs {})",
        fine.triangles.len(),
        coarse.triangles.len()
    );
}

#[test]
fn test_brep_boolean_recipe_cache_reuses_prefix_deterministically() {
    let mut r_sub = Recipe::new();
    r_sub.add_feature(1, FeatureOp::Box { origin: Vec3::ZERO, size: Vec3::new(20.0, 20.0, 20.0) });
    r_sub.add_feature(2, FeatureOp::Box { origin: Vec3::new(5.0, 5.0, -5.0), size: Vec3::new(10.0, 10.0, 30.0) });
    r_sub.add_feature(3, FeatureOp::Boolean { kind: BooleanKind::Difference, target_id: 1, tool_id: 2, oversized: true });

    let a = BrepSolid::evaluate_recipe(&r_sub).expect("first boolean eval");
    let b = BrepSolid::evaluate_recipe(&r_sub).expect("cached boolean eval");
    let (va, aa, _) = a.metrics().expect("metrics a");
    let (vb, ab, _) = b.metrics().expect("metrics b");
    assert!((va - vb).abs() < 1e-9 && (aa - ab).abs() < 1e-9, "cached boolean diverged: ({va},{aa}) vs ({vb},{ab})");

    // Downstream transform recipe reuses the cached boolean prefix and mirrors deterministically.
    let mut r_mir = r_sub.clone();
    r_mir.add_feature(4, FeatureOp::Mirror { target_id: 3, origin: Vec3::new(30.0, 0.0, 0.0), normal: Vec3::X });
    let m = BrepSolid::evaluate_recipe(&r_mir).expect("mirrored boolean via cached prefix");
    let (vm, am, bb_m) = m.metrics().expect("metrics mirrored");
    assert!((vm - va).abs() < 1e-6 && (am - aa).abs() < 1e-6, "mirrored metrics mismatch");
    assert!((bb_m.min.x - 40.0).abs() < 0.2 && (bb_m.max.x - 60.0).abs() < 0.2, "mirrored bbox wrong: {bb_m:?}");
}

#[test]
fn test_brep_curvature_scale_rotation_axial_and_mixed_scale_boolean_precision() {
    // 1. Rotation invariance on R=10 sphere (45 deg Z and oblique 3D rotation preserve exact 0.05 floor).
    let s10 = BrepSolid::sphere(Vec3::ZERO, 10.0).expect("R=10 sphere");
    let s10_rot45 = s10.rotate(Vec3::ZERO, Vec3::Z, std::f64::consts::FRAC_PI_4).expect("rot 45 Z");
    let s10_oblique = s10.rotate(Vec3::new(100.0, -50.0, 25.0), Vec3::new(1.0, 2.0, 3.0), 1.1).expect("oblique rot");
    assert!((s10.curved_characteristic_scale() - 10.0).abs() < 1e-6, "aligned R=10 scale");
    assert!((s10_rot45.curved_characteristic_scale() - 10.0).abs() < 1e-6, "rot45 R=10 scale");
    assert!((s10_oblique.curved_characteristic_scale() - 10.0).abs() < 1e-6, "oblique R=10 scale");
    assert_eq!(s10.display_tolerance(), 0.05);
    assert_eq!(s10_rot45.display_tolerance(), 0.05);
    assert_eq!(s10_oblique.display_tolerance(), 0.05);

    // 2. Axial-length invariance on tall thin cylinder (R=1, H=10_000): straight generatrix must not inflate scale.
    let tall_cyl = BrepSolid::cylinder(Vec3::ZERO, 1.0, 10_000.0, Vec3::Z).expect("tall thin cylinder");
    let cyl_scale = tall_cyl.curved_characteristic_scale();
    assert!((cyl_scale - 1.0).abs() < 0.05, "tall thin cylinder scale must match R=1, got {cyl_scale}");
    assert_eq!(tall_cyl.display_tolerance(), 0.05, "tall thin cylinder display tolerance must stay 0.05");
    let cyl_100 = BrepSolid::cylinder(Vec3::ZERO, 1.0, 100.0, Vec3::Z).expect("R=1 H=100 cylinder");
    assert!((cyl_100.curved_characteristic_scale() - 1.0).abs() < 0.05);
    let (cyl_vol, _, cyl_bb) = cyl_100.metrics().expect("R=1 H=100 cylinder metrics");
    let exp_cyl_vol = std::f64::consts::PI * 1.0 * 1.0 * 100.0;
    assert!((cyl_vol - exp_cyl_vol).abs() / exp_cyl_vol < 0.02, "cylinder vol mismatch: {cyl_vol} vs {exp_cyl_vol}");
    assert!((cyl_bb.max.z - 100.0).abs() < 0.2 && (cyl_bb.max.x - 1.0).abs() < 0.05);

    // 3. Explicit SubtractOptions { tolerance: 0.02 } contract on boxes and mixed-scale detail cut
    // (plate 200x200x20 minus small 2x2x30 slot, plus plate 100x100x20 minus r=2 cylinder) must keep
    // the small feature present and accurately represented in both metrics and STL.
    let big_plate = BrepSolid::box_dimensions(Vec3::new(-100.0, -100.0, 0.0), Vec3::new(200.0, 200.0, 20.0)).expect("big plate");
    let small_slot = BrepSolid::box_dimensions(Vec3::new(-1.0, -1.0, -5.0), Vec3::new(2.0, 2.0, 30.0)).expect("small 2x2 slot");
    let slotted = big_plate.subtract(&small_slot, SubtractOptions { tolerance: 0.02 }).expect("box subtract at 0.02");
    let slotted_mesh = slotted.triangulate(0.02).expect("triangulate slotted plate at 0.02");
    slotted_mesh.validate_closed_manifold().expect("slotted plate must be watertight");
    slotted_mesh.validate_for_stl(1e-5).expect("slotted plate must be STL-valid");
    let exp_slot_vol = 200.0 * 200.0 * 20.0 - 2.0 * 2.0 * 20.0;
    let slot_vol = slotted_mesh.signed_volume();
    assert!((slot_vol - exp_slot_vol).abs() < 1.0, "mixed-scale 2x2 slot volume lost: got {slot_vol}, exp {exp_slot_vol} (undrilled=800_000)");
    let slot_stl = slotted_mesh.to_stl_binary_bytes().expect("slotted STL binary bytes");
    assert_eq!(slot_stl.len(), 84 + 50 * slotted_mesh.triangles.len());

    let plate100 = BrepSolid::box_dimensions(Vec3::new(-50.0, -50.0, 0.0), Vec3::new(100.0, 100.0, 20.0)).expect("plate 100");
    let small_drill = BrepSolid::cylinder(Vec3::new(0.0, 0.0, -5.0), 2.0, 30.0, Vec3::Z).expect("small r=2 drill");
    let drilled = plate100.subtract(&small_drill, SubtractOptions::default()).expect("mixed-scale cyl subtract");
    let drilled_mesh = drilled.triangulate(0.05).expect("triangulate mixed-scale drilled plate");
    drilled_mesh.validate_closed_manifold().expect("mixed-scale drilled plate must be watertight");
    drilled_mesh.validate_for_stl(1e-5).expect("mixed-scale drilled plate must be STL-valid");
    let exp_plate_vol = 100.0 * 100.0 * 20.0 - std::f64::consts::PI * 4.0 * 20.0;
    let drilled_vol = drilled_mesh.signed_volume();
    assert!(
        (drilled_vol - exp_plate_vol).abs() < 15.0,
        "mixed-scale r=2 drill volume lost or inaccurate: got {drilled_vol}, exp {exp_plate_vol} (undrilled=200_000)"
    );
    let stl_bytes = drilled_mesh.to_stl_binary_bytes().expect("STL binary bytes");
    assert_eq!(stl_bytes.len(), 84 + 50 * drilled_mesh.triangles.len());
}
