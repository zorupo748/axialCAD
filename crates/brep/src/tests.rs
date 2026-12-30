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
        total_offset += v;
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
fn empty_boolean_operands_obey_set_identities() -> Result<(), BrepError> {
    let size = Vec3::new(10.0, 9.0, 8.0);
    let solid = BrepSolid::box_dimensions(Vec3::ZERO, size)?;
    let remote = BrepSolid::box_dimensions(Vec3::new(20.0, 0.0, 0.0), size)?;
    let empty = solid.intersect(&remote)?;

    assert!(empty.is_empty());
    assert!(empty.intersect(&solid)?.is_empty());
    assert!(solid.intersect(&empty)?.is_empty());
    assert!(empty.subtract(&solid, SubtractOptions::default())?.is_empty());
    for result in [solid.union(&empty)?, empty.union(&solid)?, solid.subtract(&empty, SubtractOptions::default())?] {
        assert_eq!(result.bounding_box(), solid.bounding_box());
        assert!((result.volume()? - 720.0).abs() < 1e-8);
    }
    Ok(())
}

#[test]
fn coplanar_through_bore_recipe_is_closed_and_matches_volume() -> Result<(), BrepError> {
    let stock = Vec3::new(60.0, 40.0, 5.0);
    let box_solid = BrepSolid::box_dimensions(Vec3::ZERO, stock)?;
    for x in [5.0 - 1e-8, 5.0, 5.0 + 1e-8] {
        assert!(box_solid.coplanar_through_bore(Vec3::new(x, 20.0, 0.0), 5.0, 5.0, Vec3::new(0.0, 0.0, 1.0)).is_none());
    }
    for (z, height, axis) in [(0.0, 5.0, Vec3::new(0.0, 0.0, 1.0)), (5.0, 6.0, Vec3::new(0.0, 0.0, -1.0)), (0.0, 6.0, Vec3::new(0.0, 0.0, 1.0))] {
        let mut recipe = Recipe::new();
        recipe.add_feature(1, FeatureOp::Box { origin: Vec3::ZERO, size: stock });
        recipe.add_feature(2, FeatureOp::Cylinder { center: Vec3::new(30.0, 20.0, z), radius: 5.0, height, axis });
        recipe.add_feature(3, FeatureOp::Boolean { kind: BooleanKind::Difference, target_id: 1, tool_id: 2, oversized: false });
        let result = recipe.evaluate()?;
        let mesh = result.triangulate(0.02)?;
        mesh.validate_closed_manifold()?;
        let expected = 12_000.0 - 125.0 * std::f64::consts::PI;
        assert!((mesh.signed_volume() - expected).abs() < 3.0, "volume {}", mesh.signed_volume());
        // The circular wall area equals the area removed from the two caps for h = r.
        assert!((mesh.surface_area() - 5800.0).abs() < 3.0, "area {}", mesh.surface_area());
        let bounds = mesh.bounding_box();
        assert!((bounds.min - Vec3::ZERO).len() < 1e-8);
        assert!((bounds.max - stock).len() < 1e-8);
    }
    Ok(())
}

#[test]
fn test_stl_binary_rejects_oob_indices_and_missing_normals() {
    // Regression: write_stl_binary used to silently substitute Vec3::ZERO for
    // out-of-bounds vertex indices and missing normals, writing a corrupted
    // STL without any error. Both must now fail with InvalidGeometry.
    let oob = TriangleMesh {
        positions: vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0)],
        triangles: vec![[0, 1, 7]],
        normals: vec![Vec3::new(0.0, 0.0, 1.0)],
    };
    let err = oob.to_stl_binary_bytes().expect_err("out-of-bounds vertex index must fail");
    assert!(matches!(err, BrepError::InvalidGeometry(_)), "{err}");

    let no_normals = TriangleMesh {
        positions: vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0)],
        triangles: vec![[0, 1, 2]],
        normals: vec![],
    };
    let err = no_normals.write_stl_binary(&mut Vec::new()).expect_err("missing triangle normal must fail");
    assert!(matches!(err, BrepError::InvalidGeometry(_)), "{err}");
}

#[test]
fn test_truck_backend_reuses_released_handle_slots() {
    // Regression: the Truck backend slab grew monotonically because released
    // slots were never reused (the C++ helper keeps a free-list, g_free).
    use crate::backend::{KernelBackend, TruckBackend};
    let mut b = TruckBackend::new();
    let h1 = b.make_box([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]).expect("box 1");
    b.release(h1).expect("release h1");
    // The released slot must be reused instead of appending a new one.
    let h2 = b.make_box([0.0, 0.0, 0.0], [2.0, 2.0, 2.0]).expect("box 2");
    assert_eq!(h1, h2, "released slot must be reused (free-list)");
    // The reused slot must hold the new solid.
    assert!(b.volume(h2).is_ok(), "reused slot must serve the new solid");
    // A double release must be rejected: pushing the slot into the free-list
    // twice would hand the same slot to two live handles.
    b.release(h2).expect("release h2");
    assert!(b.release(h2).is_err(), "double release must be rejected");
    // The free-list still works after the rejected double release.
    let h3 = b.make_sphere([0.0, 0.0, 0.0], 1.0).expect("sphere");
    assert_eq!(h2, h3, "slot must be reusable after a rejected double release");
}

#[test]
fn test_try_bounding_box_propagates_instead_of_masking() {
    // Regression: bounding_box() used to mask tessellation failures as
    // Bounds3::EMPTY (min=+inf/max=-inf), which downstream code turned into
    // confusing tol=inf errors. The fallible try_bounding_box() propagates the
    // error with `?`; bounding_box() remains only as an infallible shim for
    // out-of-crate callers.
    //
    // A tessellation failure needs a kernel panic during discretization, which
    // no safe public constructor triggers deterministically, so this test pins
    // the contract: the fallible API, correct bounds on the happy path (both
    // the cached and the triangulated path), and a genuinely empty solid
    // reported as Ok(EMPTY) rather than as a failure.
    let b = BrepSolid::box_dimensions(Vec3::new(10.0, 20.0, 30.0), Vec3::new(100.0, 50.0, 25.0)).expect("box");
    let cached = b.try_bounding_box().expect("box bounds (cached path)");
    assert_eq!(cached, b.bounding_box(), "shim and fallible API must agree");
    assert!((cached.min - Vec3::new(10.0, 20.0, 30.0)).len() < 1e-9);
    assert!((cached.max - Vec3::new(110.0, 70.0, 55.0)).len() < 1e-9);

    // Triangulated path (no cached bounds): must agree with the shim.
    let cyl = BrepSolid::cylinder(Vec3::ZERO, 10.0, 50.0, Vec3::new(0.0, 0.0, 1.0)).expect("cylinder");
    let triangulated = cyl.try_bounding_box().expect("cylinder bounds");
    assert_eq!(triangulated, cyl.bounding_box(), "shim and fallible API must agree");
    assert!(!triangulated.is_empty());

    // A genuinely empty solid is not a failure: Ok(EMPTY), not Err.
    let a = BrepSolid::box_dimensions(Vec3::ZERO, Vec3::new(10.0, 10.0, 10.0)).expect("box a");
    let far = BrepSolid::box_dimensions(Vec3::new(100.0, 100.0, 100.0), Vec3::new(10.0, 10.0, 10.0)).expect("box b");
    let empty = a.intersect(&far).expect("disjoint intersection");
    assert!(empty.is_empty());
    let bounds = empty.try_bounding_box().expect("empty solid bounds are not an error");
    assert!(bounds.is_empty());
}
