//! What drawing costs: the real time between frames, the time `prepare`, uploads and the GPU
//! take for the 3D pass, and a repeatable camera run that measures them (`ui.cameraBench`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use cadcraft_engine::Session;
use cadcraft_geom::{OrbitCamera, Vec2};
use serde_json::{Value, json};

use crate::now_ms;

/// Frames the figures of `ui_inspect` cover.
const WINDOW: usize = 120;
/// A longer gap between frames that nobody asked to repaint is the app idling, not a slow frame.
const IDLE_MS: f64 = 250.0;
/// Longest camera run.
const MAX_BENCH_FRAMES: u32 = 3600;

/// Times measured by the GPU callbacks, in microseconds. Shared with the render thread.
#[derive(Debug)]
pub struct GpuStats {
    prepare_us: AtomicU64,
    upload_us: AtomicU64,
    /// `u64::MAX` until the adapter has reported one (or when it cannot).
    gpu_us: AtomicU64,
}

impl Default for GpuStats {
    fn default() -> Self {
        Self { prepare_us: AtomicU64::new(0), upload_us: AtomicU64::new(0), gpu_us: AtomicU64::new(u64::MAX) }
    }
}

fn micros(ms: f64) -> u64 {
    (ms.max(0.0) * 1e3) as u64
}

impl GpuStats {
    pub fn add_prepare(&self, ms: f64) {
        self.prepare_us.fetch_add(micros(ms), Ordering::AcqRel);
    }
    pub fn add_upload(&self, ms: f64) {
        self.upload_us.fetch_add(micros(ms), Ordering::AcqRel);
    }
    pub fn set_gpu(&self, microseconds: u64) {
        self.gpu_us.store(microseconds, Ordering::Release);
    }
    /// `(prepare, upload)` added since the last call, and the latest GPU time, in milliseconds.
    fn take(&self) -> (f64, f64, Option<f64>) {
        let gpu = self.gpu_us.load(Ordering::Acquire);
        (
            self.prepare_us.swap(0, Ordering::AcqRel) as f64 / 1e3,
            self.upload_us.swap(0, Ordering::AcqRel) as f64 / 1e3,
            (gpu != u64::MAX).then(|| gpu as f64 / 1e3),
        )
    }
}

/// One frame's figures, in milliseconds.
#[derive(Clone, Copy, Default)]
struct Frame {
    interval: f64,
    /// CPU time of the interface code of the frame before.
    cpu: f64,
    prepare: f64,
    upload: f64,
    gpu: Option<f64>,
}

/// How the benchmark moves the camera, one step per frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motion {
    /// One degree of azimuth per frame.
    Orbit,
    /// Across the view and back.
    Pan,
    /// In by ×16 and back out.
    Zoom,
}

impl Motion {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "orbit" => Some(Self::Orbit),
            "pan" => Some(Self::Pan),
            "zoom" => Some(Self::Zoom),
            _ => None,
        }
    }

    /// Step `i` of `n` (from 1), made with the same calls as the mouse and the touchpad.
    pub fn step(self, session: &mut Session, i: u32, n: u32) {
        let n = n.max(2);
        // There for the first half, back for the second.
        let way = if i <= n / 2 { 1.0 } else { -1.0 };
        let height_px = session.viewport_px.1.max(1.0);
        let moved = match self {
            Self::Orbit => {
                if i == 1 {
                    session.begin_orbit();
                }
                session.orbit_step(3.0, 0.0)
            }
            // A view's height across and back.
            Self::Pan => {
                let scale = height_px / session.camera().height.max(1e-12);
                session.pan_step(way * 2.0 * height_px / f64::from(n), 0.0, scale)
            }
            // In by ×16 and back out.
            Self::Zoom => session.zoom_about_camera(16f64.powf(way * 2.0 / f64::from(n)), Vec2::ZERO),
        };
        if let Err(e) = moved {
            log::warn!("camera benchmark: {e}");
        }
    }
}

#[derive(Debug)]
struct Run {
    motion: Motion,
    start: OrbitCamera,
    step: u32,
    frames: u32,
    rebuilds_before: u64,
    revision_before: u64,
}

/// Frame timing kept by the app.
#[derive(Default)]
pub struct Perf {
    last: Option<f64>,
    /// The last frame asked for another one at once, so the next interval is a frame time.
    continuous: bool,
    recent: VecDeque<Frame>,
    run: Option<Run>,
    run_frames: Vec<Frame>,
    report: Option<Value>,
}

/// `(p50, p95, max)` of `values`.
fn percentiles(mut values: Vec<f64>) -> Value {
    if values.is_empty() {
        return Value::Null;
    }
    values.sort_by(f64::total_cmp);
    let at = |q: f64| values.get(((values.len() - 1) as f64 * q).round() as usize).copied().unwrap_or(0.0);
    let round = |v: f64| (v * 100.0).round() / 100.0;
    json!({ "p50": round(at(0.5)), "p95": round(at(0.95)), "max": round(at(1.0)) })
}

impl Perf {
    /// Record the frame now starting.
    pub fn frame(&mut self, stats: &GpuStats, cpu: f64) {
        let now = now_ms();
        let interval = self.last.replace(now).map(|last| now - last);
        let (prepare, upload, gpu) = stats.take();
        let Some(interval) = interval.filter(|ms| self.continuous || *ms < IDLE_MS) else { return };
        let frame = Frame { interval, cpu, prepare, upload, gpu };
        self.recent.push_back(frame);
        while self.recent.len() > WINDOW {
            self.recent.pop_front();
        }
        // The first interval of a run still belongs to the frame before it.
        if self.run.as_ref().is_some_and(|r| r.step > 1) {
            self.run_frames.push(frame);
        }
    }

    /// Whether the frame that just ended asked to be followed at once.
    pub fn set_continuous(&mut self, continuous: bool) {
        self.continuous = continuous;
    }

    /// Start a camera run from the view now shown.
    pub fn start(&mut self, motion: Motion, frames: u32, session: &Session, rebuilds: u64) {
        self.run = Some(Run {
            motion,
            start: session.camera(),
            step: 0,
            frames: frames.clamp(2, MAX_BENCH_FRAMES),
            rebuilds_before: rebuilds,
            revision_before: session.state().map_or(0, |st| st.revision),
        });
        self.run_frames.clear();
        self.report = None;
    }

    pub fn running(&self) -> bool {
        self.run.is_some()
    }

    /// Move the camera for this frame of the run, ending the run after its last one, which
    /// puts the view back. True while it moved something.
    pub fn advance(&mut self, session: &mut Session, rebuilds: u64) -> bool {
        let Some(run) = self.run.as_mut() else { return false };
        if run.step < run.frames {
            run.step += 1;
            run.motion.step(session, run.step, run.frames);
            return true;
        }
        session.set_camera(run.start);
        let revisions = session.state().map_or(0, |st| st.revision).saturating_sub(run.revision_before);
        let frames = &self.run_frames;
        self.report = Some(json!({
            "motion": format!("{:?}", run.motion).to_lowercase(),
            "frames": frames.len(),
            "intervalMs": percentiles(frames.iter().map(|f| f.interval).collect()),
            "cpuMs": percentiles(frames.iter().map(|f| f.cpu).collect()),
            "prepareMs": percentiles(frames.iter().map(|f| f.prepare).collect()),
            "uploadMs": percentiles(frames.iter().map(|f| f.upload).collect()),
            "gpuMs": percentiles(frames.iter().filter_map(|f| f.gpu).collect()),
            "meshRebuilds": rebuilds.saturating_sub(run.rebuilds_before),
            "revisionChanges": revisions,
        }));
        self.run = None;
        true
    }

    /// The figures for `ui_inspect`.
    pub fn inspect(&self) -> Value {
        let last = self.recent.back().copied().unwrap_or_default();
        let intervals = percentiles(self.recent.iter().map(|f| f.interval).collect());
        json!({
            "frameIntervalMs": {
                "last": last.interval,
                "p95": intervals.get("p95"),
                "max": intervals.get("max"),
                "frames": self.recent.len(),
            },
            "prepareMs": last.prepare,
            "uploadMs": last.upload,
            "gpuMs": last.gpu,
            "cameraBench": if self.run.is_some() { json!({"running": true}) } else { self.report.clone().unwrap_or(Value::Null) },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zoom_run_goes_in_sixteen_times_and_comes_back() {
        let mut session = Session::new();
        session.set_camera(OrbitCamera { height: 160.0, ..OrbitCamera::default() });
        let heights: Vec<f64> = (1..=100)
            .map(|i| {
                Motion::Zoom.step(&mut session, i, 100);
                session.camera().height
            })
            .collect();
        assert!((heights[49] - 10.0).abs() < 1e-9, "{}", heights[49]);
        assert!((heights[99] - 160.0).abs() < 1e-9, "{}", heights[99]);
    }

    #[test]
    fn a_run_ends_with_its_report_and_the_starting_camera() {
        let mut perf = Perf::default();
        let stats = GpuStats::default();
        let mut session = Session::new();
        let start = session.camera();
        perf.start(Motion::Orbit, 3, &session, 5);
        perf.set_continuous(true);
        let mut seen = 0;
        while perf.running() {
            perf.frame(&stats, 1.0);
            assert!(perf.advance(&mut session, 7));
            seen += 1;
            assert!(seen < 20, "the run does not end");
        }
        assert_eq!(session.camera(), start);
        let report = perf.inspect();
        assert_eq!(report["cameraBench"]["motion"], "orbit");
        assert_eq!(report["cameraBench"]["meshRebuilds"], 2);
        assert_eq!(report["cameraBench"]["revisionChanges"], 0);
    }
}
