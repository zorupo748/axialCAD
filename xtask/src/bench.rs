//! `cargo xtask bench [--reps N] [--warmup N] [--out PATH] [--no-build] [--cli PATH]`: reproducible performance baseline.
//!
//! Runs `cadcraft-cli` (release build) across deterministic headless 2D and 3D solid scenarios,
//! strictly separating compilation, warmup, and timed repetitions:
//! 1. New drawing to first stroke (`cadcraft-cli run --metric --script "LINE 0,0 100,0\n"`).
//! 2. 200,000-entity synthetic 2D drawing (`cadcraft-cli perf 200000`):
//!    selection, incremental re-index after edit, display list build, osnap, DXF I/O.
//! 3. Zoom/pan display-list regeneration (`cadcraft-cli perf <floorplan.dxf>` at 1x..256x).
//! 4. Deterministic 3D solid scenarios (`EXTRUDE`, `CYLINDER`, `EXTRUDE` + `ROTATE`).
//! 5. GPU / interactive display scenarios are recorded as `"skipped"` with an explicit limitation.
//!
//! Purely informational (no regression gate yet).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde_json::{Map, Value, json};

const DEFAULT_REPS: usize = 10;
const DEFAULT_WARMUP: usize = 1;
const DEFAULT_OUT: &str = "bench/baseline.json";
const SYNTHETIC_ENTITIES: usize = 200_000;

pub fn run(root: &Path, args: &[&str]) -> Result<(), String> {
    let mut reps = DEFAULT_REPS;
    let mut warmup = DEFAULT_WARMUP;
    let mut no_build = false;
    let mut cli_override: Option<PathBuf> = None;
    let mut out_rel = PathBuf::from(DEFAULT_OUT);
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--reps" => {
                i += 1;
                let raw = args.get(i).ok_or("bench: --reps requires a number")?;
                reps = raw.parse::<usize>().map_err(|_| format!("bench: invalid --reps `{raw}`"))?;
                if reps == 0 {
                    return Err("bench: --reps must be >= 1".into());
                }
            }
            "--warmup" => {
                i += 1;
                let raw = args.get(i).ok_or("bench: --warmup requires a number")?;
                warmup = raw.parse::<usize>().map_err(|_| format!("bench: invalid --warmup `{raw}`"))?;
            }
            "--out" => {
                i += 1;
                let raw = args.get(i).ok_or("bench: --out requires a path")?;
                out_rel = PathBuf::from(raw);
            }
            "--no-build" => {
                no_build = true;
            }
            "--cli" => {
                i += 1;
                let raw = args.get(i).ok_or("bench: --cli requires a path")?;
                cli_override = Some(PathBuf::from(raw));
            }
            other => return Err(format!("bench: unknown argument `{other}`")),
        }
        i += 1;
    }

    // Phase A: compilation (outside all timing).
    let cli_bin = if let Some(path) = cli_override {
        let resolved = if path.is_absolute() { path } else { std::env::current_dir().map_err(|e| format!("resolve --cli path: {e}"))?.join(path) };
        if !resolved.is_file() {
            return Err(format!("explicit CLI binary not found at {}", resolved.display()));
        }
        resolved
    } else if no_build {
        find_release_cli(root)?
    } else {
        build_release_cli(root)?
    };
    eprintln!("bench: using {} (warmup={warmup}, reps={reps})", cli_bin.display());

    let mut scenarios: Vec<Value> = Vec::new();

    // 1. New drawing to first stroke (cold CLI run: create metric drawing + execute LINE).
    eprintln!("bench: [1/4] new_drawing_to_first_stroke ({warmup} warmup + {reps} reps)...");
    let first_stroke_samples = measure_cli_script(&cli_bin, "LINE 0,0 100,0\n", warmup, reps)?;
    scenarios.push(ok_scenario(
        "new_drawing_to_first_stroke",
        "New metric drawing creation through first LINE command execution (cold cadcraft-cli run)",
        "cadcraft-cli run --metric --script \"LINE 0,0 100,0\\n\"",
        &first_stroke_samples,
        None,
    ));

    // 2. 200,000-entity synthetic benchmark via `cadcraft-cli perf 200000`.
    eprintln!("bench: [2/4] cadcraft-cli perf {SYNTHETIC_ENTITIES} ({warmup} warmup + {reps} reps)...");
    for w in 0..warmup {
        let out = Command::new(&cli_bin)
            .args(["perf", &SYNTHETIC_ENTITIES.to_string()])
            .output()
            .map_err(|e| format!("failed to run warmup cadcraft-cli perf: {e}"))?;
        if !out.status.success() {
            return Err(format!("cadcraft-cli perf warmup {} failed: {}", w + 1, String::from_utf8_lossy(&out.stderr)));
        }
    }
    let mut perf_series: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut perf_notes: BTreeMap<String, String> = BTreeMap::new();
    for rep in 0..reps {
        let out = Command::new(&cli_bin)
            .args(["perf", &SYNTHETIC_ENTITIES.to_string()])
            .output()
            .map_err(|e| format!("failed to run cadcraft-cli perf: {e}"))?;
        if !out.status.success() {
            return Err(format!("cadcraft-cli perf failed on rep {}: {}", rep + 1, String::from_utf8_lossy(&out.stderr)));
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let rows = parse_perf_table(&stdout)?;
        for (name, ms, note) in rows {
            perf_series.entry(name.clone()).or_default().push(ms);
            if !note.is_empty() {
                perf_notes.entry(name).or_insert(note);
            }
        }
    }

    let perf_map: &[(&str, &str, &str)] = &[
        ("build synthetic drawing", "synthetic_200k_build", "Generate synthetic drawing with 200,000 mixed entities"),
        ("display list build", "display_list_200k_zoom_extents", "Build 2D display list for 200,000 entities at zoom extents (1600 px)"),
        (
            "first pick (incl. index build)",
            "select_200k_first_pick_and_index",
            "First spatial pick on 200,000 entities including spatial index build",
        ),
        ("pick x1000", "select_200k_pick_x1000", "1,000 spatial point picks on 200,000 entities"),
        ("pick after one edit (incremental re-index)", "edit_and_reindex_200k", "Modify one entity and re-pick (incremental spatial index rebuild)"),
        (
            "window/crossing select x20 (10% side)",
            "select_200k_window_crossing_x20",
            "20 window/crossing selections (10% viewport side) on 200,000 entities",
        ),
        ("fence select (3 legs)", "select_200k_fence", "3-leg fence selection on 200,000 entities"),
        ("osnap x1000", "osnap_200k_x1000", "1,000 object-snap queries (END|MID|CEN|QUA|INT) on 200,000 entities"),
        ("DXF write", "dxf_write_200k", "Serialize 200,000-entity drawing to DXF"),
        ("DXF read", "dxf_read_200k", "Parse 200,000-entity drawing from DXF"),
    ];
    for (op, id, desc) in perf_map {
        if let Some(samples) = perf_series.get(*op) {
            scenarios.push(ok_scenario(id, desc, &format!("cadcraft-cli perf {SYNTHETIC_ENTITIES} -> {op}"), samples, perf_notes.get(*op).cloned()));
        }
    }

    // 3. Zoom/pan display-list regeneration via `cadcraft-cli perf <floorplan.dxf>`.
    eprintln!("bench: [3/4] zoom_pan_regen on floorplan sample ({warmup} warmup + {reps} reps)...");
    let sample_path = std::env::temp_dir().join(format!("axialcad-bench-floorplan-{}.dxf", std::process::id()));
    let gen_out = Command::new(&cli_bin)
        .args(["sample", "floorplan", &sample_path.to_string_lossy()])
        .output()
        .map_err(|e| format!("failed to generate floorplan sample: {e}"))?;
    if !gen_out.status.success() {
        return Err(format!("cadcraft-cli sample floorplan failed: {}", String::from_utf8_lossy(&gen_out.stderr)));
    }
    for w in 0..warmup {
        let out = Command::new(&cli_bin)
            .args(["perf", &sample_path.to_string_lossy()])
            .output()
            .map_err(|e| format!("failed to run warmup cadcraft-cli perf FILE: {e}"))?;
        if !out.status.success() {
            let _ = std::fs::remove_file(&sample_path);
            return Err(format!("cadcraft-cli perf FILE warmup {} failed: {}", w + 1, String::from_utf8_lossy(&out.stderr)));
        }
    }
    let mut zoom_series: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for rep in 0..reps {
        let out = Command::new(&cli_bin)
            .args(["perf", &sample_path.to_string_lossy()])
            .output()
            .map_err(|e| format!("failed to run cadcraft-cli perf FILE: {e}"))?;
        if !out.status.success() {
            let _ = std::fs::remove_file(&sample_path);
            return Err(format!("cadcraft-cli perf FILE failed on rep {}: {}", rep + 1, String::from_utf8_lossy(&out.stderr)));
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        for (zoom_label, ms) in parse_perf_file(&stdout)? {
            zoom_series.entry(zoom_label).or_default().push(ms);
        }
    }
    let _ = std::fs::remove_file(&sample_path);

    for (zoom_label, samples) in zoom_series {
        let id = format!("zoom_pan_regen_floorplan_{zoom_label}");
        scenarios.push(ok_scenario(
            &id,
            &format!("Display-list regeneration on floorplan sample at zoom {zoom_label}"),
            "cadcraft-cli perf <floorplan.dxf>",
            &samples,
            None,
        ));
    }

    // 4. Deterministic 3D solid scenarios via cold `cadcraft-cli run --metric --script`.
    eprintln!("bench: [4/4] 3D solid scenarios ({warmup} warmup + {reps} reps)...");
    let solid_cases: &[(&str, &str, &str)] = &[
        (
            "solid_extrude_25mm",
            "Create 100x60 rectangle and extrude 25mm B-Rep solid (cold cadcraft-cli run)",
            "RECTANG 0,0 100,60\nEXTRUDE ALL\n\n25\n",
        ),
        ("solid_cylinder_r15_h40", "Create r=15 h=40 B-Rep cylinder solid (cold cadcraft-cli run)", "CYLINDER 0,0,0 15 40\n"),
        (
            "solid_extrude_rotate_45deg",
            "Create 100x60x25 extruded B-Rep solid and run ROTATE 45 deg around origin (cold cadcraft-cli run)",
            "RECTANG 0,0 100,60\nEXTRUDE ALL\n\n25\nROTATE ALL\n\n0,0\n45\n",
        ),
    ];
    for (id, desc, script) in solid_cases {
        let samples = measure_cli_script(&cli_bin, script, warmup, reps)?;
        let escaped = script.replace('\n', "\\n");
        scenarios.push(ok_scenario(id, desc, &format!("cadcraft-cli run --metric --script \"{escaped}\""), &samples, None));
    }

    // 5. Scenarios requiring GPU or interactive display surface.
    scenarios.push(skipped_scenario(
        "gpu_viewport_frame_present",
        "End-to-end wgpu viewport frame presentation during continuous zoom/pan",
        "Headless benchmark: interactive GPU frame times are not measured here",
    ));
    scenarios.push(skipped_scenario(
        "interactive_trackpad_zoom_pan",
        "Interactive trackpad gesture latency from winit event to presented frame",
        "Headless benchmark: requires live display server and interactive input stream",
    ));

    let out_path = if out_rel.is_absolute() { out_rel } else { root.join(out_rel) };
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }

    let now_utc = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| chrono::DateTime::<chrono::Utc>::from_timestamp(d.as_secs() as i64, d.subsec_nanos()))
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| "unknown".into());

    let previous_baseline = root.join("bench/baseline-f020068.json").exists().then_some("bench/baseline-f020068.json");

    let report = json!({
        "schema_version": 2,
        "generated_at_utc": now_utc,
        "previous_baseline": previous_baseline,
        "environment": {
            "commit": git_output(root, &["rev-parse", "HEAD"]),
            "branch": git_output(root, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "rustc": cmd_output("rustc", &["--version"]),
            "cpu": detect_cpu(),
            "logical_cpus": std::thread::available_parallelism().map(usize::from).unwrap_or(1),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
        },
        "config": {
            "warmup_repetitions": warmup,
            "repetitions": reps,
            "synthetic_entities": SYNTHETIC_ENTITIES,
            "percentile_method": "nearest-rank",
            "profile": "release",
            "regression_gate": false,
            "measured_scope": "headless CLI startup, 2D 200k geometry/index/render/DXF, floorplan display-list regen, 3D B-Rep solid creation and transform",
            "limitations": "Interactive GUI frame presentation, wgpu swapchain timing, and live pointer/trackpad latency are not measured by this headless harness.",
        },
        "scenarios": scenarios,
    });

    let serialized = serde_json::to_string_pretty(&report).map_err(|e| format!("serialize baseline JSON: {e}"))?;
    std::fs::write(&out_path, format!("{serialized}\n")).map_err(|e| format!("write {}: {e}", out_path.display()))?;

    println!("Performance baseline written to {}", out_path.display());
    println!("{:<40} {:>10} {:>10} {:>10}  status", "scenario", "median ms", "p95 ms", "stddev ms");
    println!("{}", "-".repeat(88));
    if let Some(arr) = report.get("scenarios").and_then(Value::as_array) {
        for s in arr {
            let id = s.get("id").and_then(Value::as_str).unwrap_or("?");
            let status = s.get("status").and_then(Value::as_str).unwrap_or("?");
            if status == "ok" {
                let med = s.get("median_ms").and_then(Value::as_f64).unwrap_or(0.0);
                let p95 = s.get("p95_ms").and_then(Value::as_f64).unwrap_or(0.0);
                let sd = s.get("stddev_ms").and_then(Value::as_f64).unwrap_or(0.0);
                println!("{id:<40} {med:>10.2} {p95:>10.2} {sd:>10.2}  ok");
            } else {
                let reason = s.get("reason").and_then(Value::as_str).unwrap_or("");
                println!("{id:<40} {:>10} {:>10} {:>10}  skipped ({reason})", "-", "-", "-");
            }
        }
    }

    Ok(())
}

fn measure_cli_script(cli_bin: &Path, script: &str, warmup: usize, reps: usize) -> Result<Vec<f64>, String> {
    for w in 0..warmup {
        let out = Command::new(cli_bin)
            .args(["run", "--metric", "--script", script])
            .output()
            .map_err(|e| format!("failed to run warmup cadcraft-cli run: {e}"))?;
        if !out.status.success() {
            return Err(format!("cadcraft-cli run warmup {} failed: {}", w + 1, String::from_utf8_lossy(&out.stderr)));
        }
    }
    let mut samples = Vec::with_capacity(reps);
    for rep in 0..reps {
        let t0 = Instant::now();
        let out = Command::new(cli_bin)
            .args(["run", "--metric", "--script", script])
            .output()
            .map_err(|e| format!("failed to run cadcraft-cli run: {e}"))?;
        if !out.status.success() {
            return Err(format!("cadcraft-cli run rep {} failed: {}", rep + 1, String::from_utf8_lossy(&out.stderr)));
        }
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(samples)
}

fn build_release_cli(root: &Path) -> Result<PathBuf, String> {
    let mut cmd = crate::cargo();
    cmd.args(["build", "--release", "-p", "cadcraft-cli", "--bin", "cadcraft-cli"]);
    crate::run(cmd, "cargo build --release -p cadcraft-cli --bin cadcraft-cli")?;
    find_release_cli(root)
}

fn find_release_cli(root: &Path) -> Result<PathBuf, String> {
    let target_dir = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| root.join("target"));
    let exe = if cfg!(windows) { "cadcraft-cli.exe" } else { "cadcraft-cli" };
    let path = target_dir.join("release").join(exe);
    if !path.exists() {
        return Err(format!("built binary not found at {}", path.display()));
    }
    Ok(path)
}

fn ok_scenario(id: &str, description: &str, source: &str, samples: &[f64], note: Option<String>) -> Value {
    let stats = summarize(samples);
    let mut m = Map::new();
    m.insert("id".into(), json!(id));
    m.insert("status".into(), json!("ok"));
    m.insert("description".into(), json!(description));
    m.insert("source".into(), json!(source));
    m.insert("unit".into(), json!("ms"));
    m.insert("repetitions".into(), json!(samples.len()));
    m.insert("mean_ms".into(), json!(round3(stats.mean)));
    m.insert("stddev_ms".into(), json!(round3(stats.stddev)));
    m.insert("iqr_ms".into(), json!(round3(stats.iqr)));
    m.insert("median_ms".into(), json!(round3(stats.median)));
    m.insert("p95_ms".into(), json!(round3(stats.p95)));
    m.insert("min_ms".into(), json!(round3(stats.min)));
    m.insert("max_ms".into(), json!(round3(stats.max)));
    m.insert("samples_ms".into(), json!(samples.iter().map(|v| round3(*v)).collect::<Vec<_>>()));
    if let Some(n) = note {
        m.insert("note".into(), json!(n));
    }
    Value::Object(m)
}

fn skipped_scenario(id: &str, description: &str, reason: &str) -> Value {
    json!({
        "id": id,
        "status": "skipped",
        "description": description,
        "reason": reason,
    })
}

struct Stats {
    mean: f64,
    stddev: f64,
    iqr: f64,
    median: f64,
    p95: f64,
    min: f64,
    max: f64,
}

fn percentile_nearest_rank(sorted: &[f64], p: f64) -> f64 {
    let n = sorted.len();
    let idx = ((p * (n as f64)).ceil() as usize).saturating_sub(1).min(n - 1);
    sorted[idx]
}

fn summarize(samples: &[f64]) -> Stats {
    let mut sorted: Vec<f64> = samples.iter().copied().filter(|v| v.is_finite()).collect();
    sorted.sort_by(f64::total_cmp);
    if sorted.is_empty() {
        return Stats { mean: 0.0, stddev: 0.0, iqr: 0.0, median: 0.0, p95: 0.0, min: 0.0, max: 0.0 };
    }
    let n = sorted.len();
    let mean = sorted.iter().sum::<f64>() / (n as f64);
    let variance = if n > 1 { sorted.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / ((n - 1) as f64) } else { 0.0 };
    let stddev = variance.sqrt();
    let median = if n % 2 == 1 { sorted[n / 2] } else { 0.5 * (sorted[n / 2 - 1] + sorted[n / 2]) };
    let q25 = percentile_nearest_rank(&sorted, 0.25);
    let q75 = percentile_nearest_rank(&sorted, 0.75);
    let iqr = q75 - q25;
    let p95 = percentile_nearest_rank(&sorted, 0.95);
    Stats { mean, stddev, iqr, median, p95, min: sorted[0], max: sorted[n - 1] }
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn parse_perf_table(stdout: &str) -> Result<Vec<(String, f64, String)>, String> {
    let mut rows = Vec::new();
    let mut in_table = false;
    for line in stdout.lines() {
        if line.starts_with("--------") {
            in_table = true;
            continue;
        }
        if !in_table || line.trim().is_empty() {
            continue;
        }
        // Format: "{name:<40} {t:>12.2}  {note}" (name may exceed 40 chars).
        let bytes = line.as_bytes();
        let mut idx = 0;
        let mut found: Option<(usize, usize, f64)> = None;
        while idx < bytes.len() {
            while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
                idx += 1;
            }
            let start = idx;
            while idx < bytes.len() && !bytes[idx].is_ascii_whitespace() {
                idx += 1;
            }
            if start < idx && start > 0 {
                let tok = &line[start..idx];
                if tok.contains('.')
                    && let Ok(val) = tok.parse::<f64>()
                {
                    found = Some((start, idx, val));
                    break;
                }
            }
        }
        let Some((start, end, ms)) = found else {
            return Err(format!("parse perf row: no timing token in line `{line}`"));
        };
        let name = line[..start].trim().to_string();
        let note = line[end..].trim().to_string();
        rows.push((name, ms, note));
    }
    if rows.is_empty() {
        return Err("cadcraft-cli perf produced no parseable rows".into());
    }
    Ok(rows)
}

fn parse_perf_file(stdout: &str) -> Result<Vec<(String, f64)>, String> {
    let mut rows = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("open ") || trimmed.starts_with("zoom") {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() >= 2
            && let Ok(ms) = parts[1].parse::<f64>()
        {
            rows.push((parts[0].to_string(), ms));
        }
    }
    if rows.is_empty() {
        return Err("cadcraft-cli perf FILE produced no parseable rows".into());
    }
    Ok(rows)
}

fn git_output(root: &Path, args: &[&str]) -> String {
    Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}

fn cmd_output(prog: &str, args: &[&str]) -> String {
    Command::new(prog)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}

fn detect_cpu() -> String {
    if let Ok(cpuinfo) = std::fs::read_to_string("/proc/cpuinfo") {
        for line in cpuinfo.lines() {
            if let Some(val) = line.strip_prefix("model name")
                && let Some((_, name)) = val.split_once(':')
            {
                return name.trim().to_string();
            }
        }
    }
    "unknown".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_computes_median_p95_and_dispersion() {
        let samples = vec![10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0];
        let s = summarize(&samples);
        assert!((s.mean - 55.0).abs() < 1e-9);
        assert!((s.median - 55.0).abs() < 1e-9);
        assert!((s.p95 - 100.0).abs() < 1e-9);
        assert!((s.min - 10.0).abs() < 1e-9);
        assert!((s.max - 100.0).abs() < 1e-9);
        assert!((s.iqr - 50.0).abs() < 1e-9);
        assert!((s.stddev - 30.276503540974915).abs() < 1e-9);
    }

    #[test]
    fn parse_perf_table_extracts_rows() {
        let sample = "\
operation                                          ms  notes
--------------------------------------------------------------------------------
build synthetic drawing                        123.45  200000 entities
pick after one edit (incremental re-index)       1.23
";
        let rows = parse_perf_table(sample).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "build synthetic drawing");
        assert!((rows[0].1 - 123.45).abs() < 1e-9);
        assert_eq!(rows[0].2, "200000 entities");
        assert_eq!(rows[1].0, "pick after one edit (incremental re-index)");
        assert!((rows[1].1 - 1.23).abs() < 1e-9);
    }

    #[test]
    fn parse_perf_file_extracts_zoom_levels() {
        let sample = "\
open 12 ms, 120 entities, extents 100.0 x 50.0
    zoom   build ms      prims
      1x        0.5        200
      4x        0.4        180
    full        0.6        220
";
        let rows = parse_perf_file(sample).unwrap();
        assert_eq!(rows, vec![("1x".into(), 0.5), ("4x".into(), 0.4), ("full".into(), 0.6)]);
    }
}
