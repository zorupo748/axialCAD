//! Parity tests for the backend-independent kernel interface
//! (`docs/adr/0002-occt-kernel.md`, phase 1).
//!
//! The ten evaluation batteries from `experimental/occt-evaluation` run
//! through [`KernelBackend`] on every available backend:
//!
//! - `TruckBackend` always runs (it is the in-tree reference kernel).
//! - `OcctProcessBackend` runs when the OCCT helper binary is available
//!   (`AXIALCAD_OCCT_HELPER` env var, or `geom/occt-helper/occt-helper` under
//!   the workspace root). When it is not available the OCCT tests skip with an
//!   explicit message so CI stays green on machines without OCCT.
//!
//! Assertions: OCCT must match the analytical oracles to 1e-9 relative and
//! report valid topology; Truck must never panic (error or valid result) and,
//! when it succeeds, stay within 1e-3 relative of the oracle (its current
//! measured precision on curved booleans is ~1e-4; the bound documents the
//! contract, not the ideal).

use cadcraft_brep::BooleanKind;
#[cfg(not(target_arch = "wasm32"))]
use cadcraft_brep::backend::OcctProcessBackend;
use cadcraft_brep::backend::{KernelBackend, Transform, TruckBackend};

const PI: f64 = std::f64::consts::PI;

/// Locate the OCCT helper binary, if built.
#[cfg(not(target_arch = "wasm32"))]
fn find_helper() -> Option<String> {
    if let Ok(path) = std::env::var("AXIALCAD_OCCT_HELPER")
        && std::path::Path::new(&path).is_file()
    {
        return Some(path);
    }
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let candidate = workspace.join("geom/occt-helper/occt-helper");
    if candidate.is_file() {
        return candidate.to_str().map(str::to_string);
    }
    None
}

fn rel_err(got: f64, expected: f64) -> f64 {
    if expected == 0.0 { (got - expected).abs() } else { (got - expected).abs() / expected.abs() }
}

/// The ten evaluation cases as (name, expected volume, builder).
/// `builder` receives the backend and returns the final handle.
struct Case {
    name: &'static str,
    expected: f64,
    build: fn(&mut dyn KernelBackend) -> Result<cadcraft_brep::backend::KernelHandle, cadcraft_brep::BrepError>,
}

fn case1(b: &mut dyn KernelBackend) -> Result<cadcraft_brep::backend::KernelHandle, cadcraft_brep::BrepError> {
    let base = b.make_box([0.0, 0.0, 0.0], [120.0, 80.0, 10.0])?;
    let ped = b.make_box([34.0, 26.0, 8.0], [52.0, 28.0, 34.0])?;
    let u1 = b.boolean(BooleanKind::Union, base, ped)?;
    let cyl = b.make_cylinder([60.0, 28.0, 42.0], [0.0, 1.0, 0.0], 22.0, 24.0)?;
    b.boolean(BooleanKind::Union, u1, cyl)
}

fn case2(b: &mut dyn KernelBackend) -> Result<cadcraft_brep::backend::KernelHandle, cadcraft_brep::BrepError> {
    let base = b.make_box([0.0, 0.0, 0.0], [120.0, 80.0, 10.0])?;
    let ped = b.make_box([34.0, 26.0, 8.0], [52.0, 28.0, 34.0])?;
    let u1 = b.boolean(BooleanKind::Union, base, ped)?;
    let hole = b.make_cylinder([60.0, 24.0, 27.0], [0.0, 1.0, 0.0], 11.0, 32.0)?;
    let s1 = b.boolean(BooleanKind::Difference, u1, hole)?;
    let cb = b.make_cylinder([60.0, 24.0, 27.0], [0.0, 1.0, 0.0], 13.5, 6.0)?;
    b.boolean(BooleanKind::Difference, s1, cb)
}

fn case3(b: &mut dyn KernelBackend) -> Result<cadcraft_brep::backend::KernelHandle, cadcraft_brep::BrepError> {
    let outer = b.make_box([0.0, 0.0, 0.0], [100.0, 100.0, 100.0])?;
    let inner = b.make_box([40.0, 40.0, 40.0], [20.0, 20.0, 20.0])?;
    b.boolean(BooleanKind::Difference, outer, inner)
}

fn case3b(b: &mut dyn KernelBackend) -> Result<cadcraft_brep::backend::KernelHandle, cadcraft_brep::BrepError> {
    let outer = b.make_box([0.0, 0.0, 0.0], [100.0, 100.0, 100.0])?;
    let inner = b.make_cylinder([50.0, 50.0, 30.0], [0.0, 0.0, 1.0], 10.0, 40.0)?;
    b.boolean(BooleanKind::Difference, outer, inner)
}

fn case4(b: &mut dyn KernelBackend) -> Result<cadcraft_brep::backend::KernelHandle, cadcraft_brep::BrepError> {
    let bx = b.make_box([0.0, 0.0, 0.0], [100.0, 100.0, 100.0])?;
    let c1 = b.make_cylinder([50.0, 50.0, -10.0], [0.0, 0.0, 1.0], 20.0, 120.0)?;
    let s1 = b.boolean(BooleanKind::Difference, bx, c1)?;
    let c2 = b.make_cylinder([-10.0, 50.0, 50.0], [1.0, 0.0, 0.0], 20.0, 120.0)?;
    b.boolean(BooleanKind::Difference, s1, c2)
}

fn case5a(b: &mut dyn KernelBackend) -> Result<cadcraft_brep::backend::KernelHandle, cadcraft_brep::BrepError> {
    let a = b.make_box([0.0, 0.0, 0.0], [50.0, 50.0, 50.0])?;
    let bb = b.make_box([50.0, 0.0, 0.0], [50.0, 50.0, 50.0])?;
    b.boolean(BooleanKind::Union, a, bb)
}

fn case5b(b: &mut dyn KernelBackend) -> Result<cadcraft_brep::backend::KernelHandle, cadcraft_brep::BrepError> {
    let a = b.make_cylinder([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 10.0, 50.0)?;
    let bb = b.make_cylinder([0.0, 0.0, 25.0], [0.0, 0.0, 1.0], 10.0, 50.0)?;
    b.boolean(BooleanKind::Union, a, bb)
}

fn case5c(b: &mut dyn KernelBackend) -> Result<cadcraft_brep::backend::KernelHandle, cadcraft_brep::BrepError> {
    let bx = b.make_box([0.0, 0.0, 0.0], [100.0, 100.0, 100.0])?;
    let c = b.make_cylinder([50.0, 50.0, -10.0], [0.0, 0.0, 1.0], 50.0, 120.0)?;
    b.boolean(BooleanKind::Difference, bx, c)
}

fn case6(b: &mut dyn KernelBackend) -> Result<cadcraft_brep::backend::KernelHandle, cadcraft_brep::BrepError> {
    let base = b.make_box([0.0, 0.0, 0.0], [120.0, 80.0, 10.0])?;
    let ped = b.make_box([34.0, 26.0, 8.0], [52.0, 28.0, 34.0])?;
    let u1 = b.boolean(BooleanKind::Union, base, ped)?;
    let cyl = b.make_cylinder([60.0, 28.0, 42.0], [0.0, 1.0, 0.0], 22.0, 24.0)?;
    let u2 = b.boolean(BooleanKind::Union, u1, cyl)?;
    let hole = b.make_cylinder([60.0, 24.0, 27.0], [0.0, 1.0, 0.0], 11.0, 32.0)?;
    let s1 = b.boolean(BooleanKind::Difference, u2, hole)?;
    let cb = b.make_cylinder([60.0, 24.0, 27.0], [0.0, 1.0, 0.0], 13.5, 6.0)?;
    b.boolean(BooleanKind::Difference, s1, cb)
}

fn case7(b: &mut dyn KernelBackend) -> Result<cadcraft_brep::backend::KernelHandle, cadcraft_brep::BrepError> {
    let mut s = b.make_box([0.0, 0.0, 0.0], [200.0, 200.0, 10.0])?;
    for i in 0..10u32 {
        let x = 10.0 + (i % 5) as f64 * 40.0;
        let y = 10.0 + (i / 5) as f64 * 40.0;
        let bx = b.make_box([x, y, 10.0], [20.0, 20.0, 20.0])?;
        s = b.boolean(BooleanKind::Union, s, bx)?;
        let cx = 30.0 + (i % 5) as f64 * 40.0;
        let cy = 30.0 + (i / 5) as f64 * 40.0 + 100.0;
        let c = b.make_cylinder([cx, cy, -5.0], [0.0, 0.0, 1.0], 5.0, 20.0)?;
        s = b.boolean(BooleanKind::Difference, s, c)?;
    }
    Ok(s)
}

fn case8(b: &mut dyn KernelBackend) -> Result<cadcraft_brep::backend::KernelHandle, cadcraft_brep::BrepError> {
    let a = b.make_box([0.0, 0.0, 0.0], [60.0, 40.0, 20.0])?;
    let bb = b.make_box([60.0, 0.0, 0.0], [60.0, 40.0, 20.0])?;
    b.boolean(BooleanKind::Union, a, bb)
}

fn cases() -> Vec<Case> {
    vec![
        Case { name: "case1_union_cylinder_pedestal", expected: 142592.0 + 5808.0 * PI, build: case1 },
        Case { name: "case2_blind_counterbore", expected: 142592.0 - 3388.0 * PI - 245.0 * PI, build: case2 },
        Case { name: "case3_contained_subtract", expected: 1_000_000.0 - 8_000.0, build: case3 },
        Case { name: "case3b_contained_cylinder", expected: 1_000_000.0 - PI * 100.0 * 40.0, build: case3b },
        Case { name: "case4_cross_bores", expected: 1_000_000.0 - 2.0 * (PI * 400.0 * 100.0) + 16.0 * 8000.0 / 3.0, build: case4 },
        Case { name: "case5a_coincident_faces", expected: 250_000.0, build: case5a },
        Case { name: "case5b_coaxial_cylinders", expected: PI * 100.0 * 75.0, build: case5b },
        Case { name: "case5c_tangent_inscribed_cut", expected: 1_000_000.0 - PI * 2500.0 * 100.0, build: case5c },
        // case6 has no closed-form oracle; checked cross-backend in its own test.
        Case { name: "case7_repeated_sequence", expected: 400_000.0 + 80_000.0 - 10.0 * 250.0 * PI, build: case7 },
        Case { name: "case8_coplanar_fusion", expected: 96_000.0, build: case8 },
    ]
}

/// Run every case on one backend. `strict` selects the assertion level:
/// OCCT must hit the oracles to 1e-9; Truck must not panic and stay within
/// 1e-3 when it succeeds (its known curved-boolean error is ~1e-4).
fn run_cases(backend: &mut dyn KernelBackend, strict: bool) {
    for case in cases() {
        match (case.build)(backend) {
            Ok(h) => {
                let volume = backend.volume(h).unwrap_or(f64::NAN);
                let valid = backend.is_valid(h).unwrap_or(false);
                let err = rel_err(volume, case.expected);
                if strict {
                    assert!(err < 1e-9, "{}: {} volume {volume} vs expected {} (rel {err:e})", backend.name(), case.name, case.expected);
                    assert!(valid, "{}: {} reported invalid topology", backend.name(), case.name);
                } else {
                    // Truck contract: never panic; when successful, stay
                    // within the documented precision bound.
                    assert!(err < 1e-3, "{}: {} volume {volume} vs expected {} (rel {err:e}) exceeds 1e-3", backend.name(), case.name, case.expected);
                }
                eprintln!("{} {}: ok volume={volume:.4} expected={:.4} rel={err:e} valid={valid}", backend.name(), case.name, case.expected);
            }
            Err(e) => {
                if strict {
                    panic!("{}: {} failed: {e}", backend.name(), case.name);
                }
                // Truck: failures are allowed (documented in the evaluation
                // report) but must be errors, never panics — reaching this
                // arm at all proves the no-panic contract.
                eprintln!("{} {}: error (allowed for truck): {e}", backend.name(), case.name);
            }
        }
    }
}

#[test]
fn truck_backend_runs_the_evaluation_battery() {
    let mut backend = TruckBackend::new();
    run_cases(&mut backend, false);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn occt_backend_runs_the_evaluation_battery() {
    let Some(helper) = find_helper() else {
        eprintln!("SKIP: OCCT helper not available (set AXIALCAD_OCCT_HELPER or build geom/occt-helper)");
        return;
    };
    let mut backend = OcctProcessBackend::spawn_program(&helper).expect("helper spawn");
    run_cases(&mut backend, true);
}

#[test]
fn truck_backend_transforms_and_metrics() {
    let mut b = TruckBackend::new();
    let h = b.make_box([0.0, 0.0, 0.0], [10.0, 10.0, 10.0]).expect("box");
    let t = b.transform(h, Transform::Translate([1.0, 2.0, 3.0])).expect("translate");
    let (min, max) = b.bounds(t).expect("bounds");
    assert!((min[0] - 1.0).abs() < 1e-6 && (max[0] - 11.0).abs() < 1e-6, "translated bounds {min:?} {max:?}");
    let v = b.volume(t).expect("volume");
    assert!((v - 1000.0).abs() < 1e-6, "volume {v}");
    let area = b.surface_area(t).expect("area");
    assert!((area - 600.0).abs() < 1e-6, "area {area}");
    let r = b.transform(h, Transform::Rotate { origin: [0.0, 0.0, 0.0], axis: [0.0, 0.0, 1.0], angle_deg: 90.0 }).expect("rotate");
    let (rmin, rmax) = b.bounds(r).expect("rotated bounds");
    assert!((rmin[0] + 10.0).abs() < 1e-6 && (rmax[1] - 10.0).abs() < 1e-6, "rotated bounds {rmin:?} {rmax:?}");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn occt_backend_transforms_metrics_and_roundtrip() {
    let Some(helper) = find_helper() else {
        eprintln!("SKIP: OCCT helper not available");
        return;
    };
    let mut b = OcctProcessBackend::spawn_program(&helper).expect("helper spawn");
    let h = b.make_box([0.0, 0.0, 0.0], [10.0, 10.0, 10.0]).expect("box");
    let t = b.transform(h, Transform::Translate([1.0, 2.0, 3.0])).expect("translate");
    let (min, max) = b.bounds(t).expect("bounds");
    assert!((min[0] - 1.0).abs() < 1e-5 && (max[0] - 11.0).abs() < 1e-5, "translated bounds {min:?} {max:?}");
    let v = b.volume(t).expect("volume");
    assert!((v - 1000.0).abs() < 1e-6, "volume {v}");
    let area = b.surface_area(t).expect("area");
    assert!((area - 600.0).abs() < 1e-6, "area {area}");

    // extrude: 10x10 square, height 5 -> 500
    let e = b.extrude(&[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0], [0.0, 10.0, 0.0]], [0.0, 0.0, 5.0]).expect("extrude");
    let ev = b.volume(e).expect("extrude volume");
    assert!((ev - 500.0).abs() < 1e-6, "extrude volume {ev}");

    // sphere
    let s = b.make_sphere([0.0, 0.0, 0.0], 10.0).expect("sphere");
    let sv = b.volume(s).expect("sphere volume");
    let expected = 4.0 / 3.0 * PI * 1000.0;
    assert!(rel_err(sv, expected) < 1e-9, "sphere volume {sv} vs {expected}");

    // serialize/deserialize round-trip preserves volume
    let payload = b.serialize(t).expect("serialize");
    let h2 = b.deserialize(&payload).expect("deserialize");
    let v2 = b.volume(h2).expect("volume after reload");
    assert!(rel_err(v2, v) < 1e-9, "roundtrip volume {v2} vs {v}");

    // mesh + stl are consistent and watertight-ish (nonempty, finite)
    let mesh = b.mesh(t, 0.1).expect("mesh");
    assert!(!mesh.indices.is_empty(), "empty mesh");
    let stl = b.export_stl(t, 0.1).expect("stl");
    assert!(stl.len() > 84, "stl too short");

    // unify on a coplanar union: 10 raw faces -> 6 unified
    let a = b.make_box([0.0, 0.0, 0.0], [60.0, 40.0, 20.0]).expect("box a");
    let c = b.make_box([60.0, 0.0, 0.0], [60.0, 40.0, 20.0]).expect("box b");
    let u = b.boolean(BooleanKind::Union, a, c).expect("union");
    let raw = b.counts(u).expect("counts");
    let unified = b.unify_same_domain(u).expect("unify");
    let uc = b.counts(unified).expect("unified counts");
    assert!(uc.faces <= raw.faces, "unify should not grow faces: {raw:?} -> {uc:?}");
    assert_eq!(uc.faces, 6, "unified box union should have 6 faces, got {uc:?}");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn occt_helper_crash_is_contained_and_reported() {
    let Some(helper) = find_helper() else {
        eprintln!("SKIP: OCCT helper not available");
        return;
    };
    let mut b = OcctProcessBackend::spawn_program(&helper).expect("helper spawn");
    let h = b.make_box([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]).expect("box");
    b.testing_kill_helper();
    // The next request must return an error, never panic or hang the app.
    let result = b.volume(h);
    assert!(result.is_err(), "expected an error after helper kill, got {result:?}");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn case6_cross_backend_volume_agreement() {
    // The MCP mechanical part has no closed-form oracle; both backends must
    // agree within the documented Truck precision bound (~1e-4 relative).
    let Some(helper) = find_helper() else {
        eprintln!("SKIP: OCCT helper not available");
        return;
    };
    let mut truck = TruckBackend::new();
    let mut occt = OcctProcessBackend::spawn_program(&helper).expect("helper spawn");
    let ht = case6(&mut truck).expect("truck case6");
    let ho = case6(&mut occt).expect("occt case6");
    let vt = truck.volume(ht).expect("truck volume");
    let vo = occt.volume(ho).expect("occt volume");
    let rel = rel_err(vt, vo);
    eprintln!("case6: truck={vt:.4} occt={vo:.4} rel={rel:e}");
    assert!(rel < 1e-3, "cross-backend disagreement {rel:e} exceeds 1e-3 (truck={vt}, occt={vo})");
}
