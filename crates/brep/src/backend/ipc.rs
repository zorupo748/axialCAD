//! Client of the isolated OCCT helper process (`geom/occt-helper/`).
//!
//! Native targets only (`cfg(not(target_arch = "wasm32"))`). Communication is
//! JSON lines over the helper's stdin/stdout — **zero `unsafe`** in this
//! crate. If the helper crashes, the pipe closes, the client returns
//! [`BrepError::IoError`] and the calling application survives (the drawing
//! lives in this process). A helper that stops answering is killed after a
//! timeout, so a hung kernel operation cannot freeze the application for good.
//!
//! The helper binary is located by [`helper_candidates`]: the environment
//! variable `AXIALCAD_OCCT_HELPER`, the directories next to the running
//! executable where packages put it, the development tree, then `PATH`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::BooleanKind;
use crate::backend::{KernelBackend, KernelCounts, KernelHandle, KernelMesh, Transform, finite3, positive_finite};
use crate::error::BrepError;

/// Cap on a single response line (runaway-helper guard; the helper is our own
/// component, but a malformed payload must not allocate without bound).
const MAX_RESPONSE_BYTES: usize = 512 * 1024 * 1024;

/// Protocol revision this client speaks (see `geom/occt-helper/PROTOCOL.md`).
/// A helper built from other sources is rejected at startup instead of
/// returning data in a layout the client would misread.
const PROTOCOL_VERSION: u64 = 4;

/// Longest a single kernel operation may take before the helper is considered
/// hung (override in seconds with `AXIALCAD_OCCT_TIMEOUT`).
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// The limit in a helper of its own ([`OcctProcessBackend::spawn_for_background`]): the wait
/// blocks nothing and can be cancelled, and a union of a hundred crossing bars takes minutes.
const BACKGROUND_TIMEOUT: Duration = Duration::from_secs(900);

/// Longest the helper may take to answer its first `ping`.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(20);

/// Grace period for the helper to exit on its own once its stdin closes.
const EXIT_GRACE: Duration = Duration::from_millis(500);

/// How often a wait looks at its cancel flag.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// File name of the helper binary.
const HELPER_NAME: &str = if cfg!(windows) { "occt-helper.exe" } else { "occt-helper" };

fn operation_timeout(default: Duration) -> Duration {
    std::env::var("AXIALCAD_OCCT_TIMEOUT")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .map_or(default, Duration::from_secs)
}

/// Places the helper is looked for next to `exe` (the running executable with
/// symbolic links resolved), most specific first.
fn candidates_near(exe: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(dir) = exe.parent() else { return out };
    // Installed layouts: `<prefix>/libexec/axialcad/occt/`, a flat directory
    // (Windows, portable archives) and a macOS bundle's `Resources`.
    if let Some(prefix) = dir.parent() {
        out.push(prefix.join("libexec/axialcad/occt").join(HELPER_NAME));
        out.push(prefix.join("Resources/occt").join(HELPER_NAME));
    }
    out.push(dir.join("occt").join(HELPER_NAME));
    out.push(dir.join(HELPER_NAME));
    // Development tree: `target/**/<binary>` belongs to the checkout that
    // holds `target`, where `build.sh` leaves the helper.
    let checkout = dir.ancestors().find(|a| a.file_name().is_some_and(|n| n == "target")).and_then(Path::parent);
    if let Some(root) = checkout {
        out.push(root.join("geom/occt-helper").join(HELPER_NAME));
    }
    out
}

/// The helper to run: `AXIALCAD_OCCT_HELPER` when set (never second-guessed),
/// else the first existing file next to the executable, else the bare name,
/// which the operating system looks up in `PATH`.
fn locate_helper() -> PathBuf {
    if let Some(path) = std::env::var_os("AXIALCAD_OCCT_HELPER").filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    let exe = std::env::current_exe().ok().map(|e| e.canonicalize().unwrap_or(e));
    exe.as_deref().map(candidates_near).unwrap_or_default().into_iter().find(|c| c.is_file()).unwrap_or_else(|| PathBuf::from(HELPER_NAME))
}

/// IPC client backend for the OCCT helper process.
pub struct OcctProcessBackend {
    child: Child,
    /// Requests for the thread that writes them. A helper that stops reading blocks that
    /// thread, not the caller, whose wait then times out. Dropping it closes the helper's stdin.
    requests: Option<SyncSender<String>>,
    /// Response lines, read by a thread that ends when the helper's stdout
    /// closes. A channel rather than a direct read, so waiting can time out.
    responses: Receiver<std::io::Result<String>>,
    timeout: Duration,
    next_request_id: u64,
    next_handle: u64,
    handles: HashMap<KernelHandle, i64>,
    dead: bool,
    program: PathBuf,
    occt_version: String,
    /// Set by whoever waits for the operation to stop it: the helper is then killed.
    cancel: Option<Arc<AtomicBool>>,
}

impl OcctProcessBackend {
    /// Locate the helper, spawn it and verify it answers `ping`.
    pub fn spawn() -> Result<Self, BrepError> {
        Self::spawn_path(&locate_helper(), operation_timeout(DEFAULT_TIMEOUT))
    }

    /// [`OcctProcessBackend::spawn`] for a calculation that runs apart and can be cancelled.
    pub fn spawn_for_background() -> Result<Self, BrepError> {
        Self::spawn_path(&locate_helper(), operation_timeout(BACKGROUND_TIMEOUT))
    }

    /// Spawn a specific helper binary path and verify it answers `ping`.
    pub fn spawn_program(program: &str) -> Result<Self, BrepError> {
        Self::spawn_path(Path::new(program), operation_timeout(DEFAULT_TIMEOUT))
    }

    fn spawn_path(program: &Path, timeout: Duration) -> Result<Self, BrepError> {
        let mut command = Command::new(program);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|e| BrepError::Backend(format!("cannot spawn OCCT helper '{}': {e}", program.display())))?;
        let pipes = (child.stdin.take(), child.stdout.take());
        let (Some(stdin), Some(stdout)) = pipes else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(BrepError::Backend("OCCT helper: missing stdin or stdout pipe".into()));
        };
        let (tx, responses) = sync_channel(1);
        let (requests, to_write) = sync_channel::<String>(1);
        // The writer holds no sender of the responses: when the helper dies, the reader's
        // ending must be what disconnects that channel.
        let mut stdin: ChildStdin = stdin;
        let writer = std::thread::Builder::new().name("occt-helper-writer".into()).spawn(move || {
            for line in to_write {
                if stdin.write_all(line.as_bytes()).and_then(|()| stdin.flush()).is_err() {
                    return;
                }
            }
        });
        let reader = std::thread::Builder::new().name("occt-helper-reader".into()).spawn(move || {
            let mut stdout = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                // One byte over the cap tells a line that is too long apart
                // from one that just fits, without reading the rest of it.
                match stdout.by_ref().take(MAX_RESPONSE_BYTES as u64 + 1).read_line(&mut line) {
                    Ok(0) => return,
                    Ok(_) => {
                        if tx.send(Ok(line)).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        return;
                    }
                }
            }
        });
        if let Err(e) = reader.and(writer) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(BrepError::Backend(format!("OCCT helper: cannot start its pipe threads: {e}")));
        }
        let mut backend = OcctProcessBackend {
            child,
            requests: Some(requests),
            responses,
            timeout: STARTUP_TIMEOUT.min(timeout),
            next_request_id: 0,
            next_handle: 1,
            handles: HashMap::new(),
            dead: false,
            program: program.to_path_buf(),
            occt_version: String::new(),
            cancel: None,
        };
        let pong = backend.request("ping", json!({}))?;
        if pong.get("pong").and_then(Value::as_bool) != Some(true) {
            return Err(BrepError::Backend("OCCT helper did not answer ping".into()));
        }
        let protocol = pong.get("protocol").and_then(Value::as_u64).unwrap_or(1);
        if protocol != PROTOCOL_VERSION {
            return Err(BrepError::Backend(format!(
                "OCCT helper '{}' speaks protocol {protocol}, this version needs {PROTOCOL_VERSION}; rebuild it with geom/occt-helper/build.sh",
                program.display()
            )));
        }
        backend.occt_version = pong.get("occt").and_then(Value::as_str).unwrap_or_default().to_string();
        backend.timeout = timeout;
        Ok(backend)
    }

    /// Stop the operation in progress, by killing the helper, once `cancel` is set.
    pub fn cancel_with(&mut self, cancel: Arc<AtomicBool>) {
        self.cancel = Some(cancel);
    }

    /// Path of the helper this client runs.
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Open CASCADE version the helper was built against.
    pub fn occt_version(&self) -> &str {
        &self.occt_version
    }

    /// Send one request and return the parsed response object. Any transport
    /// failure ends the helper: after it, request and response could no longer
    /// be matched.
    fn request(&mut self, op: &str, params: Value) -> Result<Value, BrepError> {
        if self.dead {
            return Err(BrepError::IoError("occt helper is not running".into()));
        }
        self.next_request_id += 1;
        let id = self.next_request_id;
        let mut req = params;
        req["op"] = Value::String(op.to_string());
        req["id"] = Value::Number(id.into());
        let mut line = serde_json::to_string(&req).map_err(|e| BrepError::SerializationError(format!("ipc request: {e}")))?;
        line.push('\n');
        let value = match self.exchange(op, line) {
            Ok(value) => value,
            Err(e) => {
                self.kill();
                return Err(e);
            }
        };
        if value.get("id").and_then(Value::as_u64) != Some(id) {
            self.kill();
            return Err(BrepError::Backend("occt helper response id mismatch (protocol corruption)".into()));
        }
        if let Some(err) = value.get("error").and_then(Value::as_str) {
            // Surface the kernel failure to the caller — never fall back
            // silently to another backend (project rule, ADR 0002).
            return Err(BrepError::Backend(format!("occt: {err}")));
        }
        Ok(value)
    }

    fn exchange(&mut self, op: &str, line: String) -> Result<Value, BrepError> {
        let requests = self.requests.as_ref().ok_or_else(|| BrepError::IoError("occt helper stdin closed".into()))?;
        requests.try_send(line).map_err(|_| BrepError::IoError("occt helper no longer takes requests".into()))?;
        let started = Instant::now();
        let received = loop {
            if self.cancel.as_ref().is_some_and(|c| c.load(Ordering::Acquire)) {
                return Err(BrepError::Backend("cancelled; the drawing is unchanged".into()));
            }
            let left = self.timeout.saturating_sub(started.elapsed());
            match self.responses.recv_timeout(left.min(CANCEL_POLL)) {
                Err(RecvTimeoutError::Timeout) if left > CANCEL_POLL => continue,
                other => break other,
            }
        };
        let response = match received {
            Ok(Ok(response)) => response,
            Ok(Err(e)) => return Err(BrepError::IoError(format!("occt helper read: {e}"))),
            Err(RecvTimeoutError::Timeout) => {
                return Err(BrepError::IoError(format!(
                    "occt helper did not finish `{op}` within {} s and was stopped; the drawing is unchanged",
                    self.timeout.as_secs_f32()
                )));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(BrepError::IoError("occt helper terminated unexpectedly (crash or exit); the application is still alive".into()));
            }
        };
        if response.len() > MAX_RESPONSE_BYTES {
            return Err(BrepError::IoError("occt helper response exceeds size cap".into()));
        }
        serde_json::from_str(response.trim_end()).map_err(|e| BrepError::SerializationError(format!("ipc response parse: {e}")))
    }

    fn helper_handle(&self, handle: KernelHandle) -> Result<i64, BrepError> {
        self.handles.get(&handle).copied().ok_or_else(|| BrepError::Backend(format!("occt: unknown handle {}", handle.0)))
    }

    fn store_handle(&mut self, helper_handle: i64) -> KernelHandle {
        let handle = KernelHandle(self.next_handle);
        self.next_handle += 1;
        self.handles.insert(handle, helper_handle);
        handle
    }

    fn handle_field(&mut self, op: &str, handle: KernelHandle, extra: Value) -> Result<Value, BrepError> {
        let hh = self.helper_handle(handle)?;
        let mut params = extra;
        params["handle"] = json!(hh);
        self.request(op, params)
    }

    fn new_handle_from(&mut self, response: &Value) -> Result<KernelHandle, BrepError> {
        let hh = response.get("handle").and_then(Value::as_i64).ok_or_else(|| BrepError::Backend("occt: response missing handle".into()))?;
        Ok(self.store_handle(hh))
    }

    /// Test hook: kill the helper process to verify crash containment
    /// (the next request must return an error, never panic).
    #[doc(hidden)]
    pub fn testing_kill_helper(&mut self) {
        self.kill();
    }

    /// Whether the helper process is known to be dead (transport failure or
    /// killed). The kernel registry respawns it on the next operation.
    pub fn is_dead(&mut self) -> bool {
        // It may also have died between operations, with nobody listening.
        self.dead || !matches!(self.child.try_wait(), Ok(None))
    }

    /// Terminate the helper process. The registry starts a fresh one for the
    /// next operation.
    pub fn kill(&mut self) {
        self.dead = true;
        self.requests = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn vec3_field(response: &Value, key: &str) -> Result<[f64; 3], BrepError> {
        let arr = response.get(key).and_then(Value::as_array).ok_or_else(|| BrepError::Backend(format!("occt: response missing {key}")))?;
        if arr.len() != 3 {
            return Err(BrepError::Backend(format!("occt: {key} is not a 3-vector")));
        }
        let mut out = [0.0; 3];
        for (i, v) in arr.iter().enumerate() {
            out[i] = v.as_f64().ok_or_else(|| BrepError::Backend(format!("occt: {key}[{i}] is not a number")))?;
        }
        Ok(out)
    }
}

impl KernelBackend for OcctProcessBackend {
    fn name(&self) -> &'static str {
        "occt"
    }

    fn make_box(&mut self, origin: [f64; 3], size: [f64; 3]) -> Result<KernelHandle, BrepError> {
        let origin = finite3(origin)?;
        let size = finite3(size)?;
        for c in size {
            positive_finite(c, "box size component")?;
        }
        let r = self.request("box", json!({"origin": origin, "size": size}))?;
        self.new_handle_from(&r)
    }

    fn make_cylinder(&mut self, center: [f64; 3], axis: [f64; 3], radius: f64, height: f64) -> Result<KernelHandle, BrepError> {
        let center = finite3(center)?;
        let axis = finite3(axis)?;
        let radius = positive_finite(radius, "cylinder radius")?;
        let height = positive_finite(height, "cylinder height")?;
        // Parity with the Truck backend (`BrepSolid::cylinder`): a zero axis is
        // rejected here, before the request reaches the helper, so both
        // backends fail with the same error instead of only Truck rejecting it.
        // (`axis` is a plain array here, so the Euclidean length is computed
        // by hand; `finite3` already guaranteed finite components.)
        if (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt() <= 1e-9 {
            return Err(BrepError::InvalidGeometry("cylinder axis vector must be non-zero".into()));
        }
        let r = self.request("cylinder", json!({"center": center, "axis": axis, "radius": radius, "height": height}))?;
        self.new_handle_from(&r)
    }

    fn make_sphere(&mut self, center: [f64; 3], radius: f64) -> Result<KernelHandle, BrepError> {
        let center = finite3(center)?;
        let radius = positive_finite(radius, "sphere radius")?;
        let r = self.request("sphere", json!({"center": center, "radius": radius}))?;
        self.new_handle_from(&r)
    }

    fn extrude(&mut self, profile: &[[f64; 3]], direction: [f64; 3]) -> Result<KernelHandle, BrepError> {
        if profile.len() < 3 {
            return Err(BrepError::InvalidGeometry("extrude profile needs >= 3 points".into()));
        }
        let direction = finite3(direction)?;
        // Parity with the Truck backend (`BrepSolid::extrude`): a zero direction
        // is rejected here, before the request reaches the helper.
        if (direction[0] * direction[0] + direction[1] * direction[1] + direction[2] * direction[2]).sqrt() <= 1e-9 {
            return Err(BrepError::InvalidGeometry("extrusion direction must be non-zero and finite".into()));
        }
        for p in profile {
            finite3(*p)?;
        }
        let r = self.request("extrude", json!({"profile": profile, "direction": direction}))?;
        self.new_handle_from(&r)
    }

    fn boolean(&mut self, op: BooleanKind, a: KernelHandle, b: KernelHandle) -> Result<KernelHandle, BrepError> {
        let (ha, hb) = (self.helper_handle(a)?, self.helper_handle(b)?);
        let op_str = match op {
            BooleanKind::Union => "fuse",
            BooleanKind::Difference => "cut",
            BooleanKind::Intersection => "common",
        };
        let r = self.request(op_str, json!({"a": ha, "b": hb}))?;
        self.new_handle_from(&r)
    }

    fn boolean_many(&mut self, op: BooleanKind, a: KernelHandle, tools: &[KernelHandle]) -> Result<KernelHandle, BrepError> {
        let op_str = match (op, tools) {
            (BooleanKind::Union, [_, _, ..]) => "fuse",
            (BooleanKind::Difference, [_, _, ..]) => "cut",
            (op, _) => {
                let mut result = a;
                for tool in tools {
                    result = self.boolean(op, result, *tool)?;
                }
                return Ok(result);
            }
        };
        let ha = self.helper_handle(a)?;
        let helpers = tools.iter().map(|t| self.helper_handle(*t)).collect::<Result<Vec<_>, _>>()?;
        let r = self.request(op_str, json!({"a": ha, "tools": helpers}))?;
        self.new_handle_from(&r)
    }

    fn transform(&mut self, handle: KernelHandle, xform: Transform) -> Result<KernelHandle, BrepError> {
        let params = match xform {
            Transform::Translate(delta) => json!({"kind": "translate", "delta": finite3(delta)?}),
            Transform::Rotate { origin, axis, angle_deg } => {
                if !angle_deg.is_finite() {
                    return Err(BrepError::InvalidGeometry("rotate angle must be finite".into()));
                }
                json!({"kind": "rotate", "origin": finite3(origin)?, "axis": finite3(axis)?, "angle_deg": angle_deg})
            }
            Transform::Scale { origin, factor } => {
                json!({"kind": "scale", "origin": finite3(origin)?, "factor": positive_finite(factor, "scale factor")?})
            }
            Transform::Mirror { origin, normal } => {
                json!({"kind": "mirror", "origin": finite3(origin)?, "normal": finite3(normal)?})
            }
        };
        let r = self.handle_field("transform", handle, params)?;
        self.new_handle_from(&r)
    }

    fn volume(&mut self, handle: KernelHandle) -> Result<f64, BrepError> {
        let r = self.handle_field("volume", handle, json!({}))?;
        r.get("value").and_then(Value::as_f64).ok_or_else(|| BrepError::Backend("occt: volume response missing value".into()))
    }

    fn surface_area(&mut self, handle: KernelHandle) -> Result<f64, BrepError> {
        let r = self.handle_field("area", handle, json!({}))?;
        r.get("value").and_then(Value::as_f64).ok_or_else(|| BrepError::Backend("occt: area response missing value".into()))
    }

    fn bounds(&mut self, handle: KernelHandle) -> Result<([f64; 3], [f64; 3]), BrepError> {
        let r = self.handle_field("bounds", handle, json!({}))?;
        Ok((Self::vec3_field(&r, "min")?, Self::vec3_field(&r, "max")?))
    }

    fn is_valid(&mut self, handle: KernelHandle) -> Result<bool, BrepError> {
        let r = self.handle_field("valid", handle, json!({}))?;
        r.get("valid").and_then(Value::as_bool).ok_or_else(|| BrepError::Backend("occt: valid response missing flag".into()))
    }

    fn counts(&mut self, handle: KernelHandle) -> Result<KernelCounts, BrepError> {
        let r = self.handle_field("counts", handle, json!({}))?;
        let get = |key: &str| -> Result<u64, BrepError> {
            r.get(key).and_then(Value::as_u64).ok_or_else(|| BrepError::Backend(format!("occt: counts missing {key}")))
        };
        Ok(KernelCounts { faces: get("faces")?, shells: get("shells")?, solids: get("solids")? })
    }

    fn unify_same_domain(&mut self, handle: KernelHandle) -> Result<KernelHandle, BrepError> {
        let r = self.handle_field("unify", handle, json!({}))?;
        self.new_handle_from(&r)
    }

    fn distance(&mut self, a: KernelHandle, b: KernelHandle) -> Result<f64, BrepError> {
        let (ha, hb) = (self.helper_handle(a)?, self.helper_handle(b)?);
        let r = self.request("distance", json!({"a": ha, "b": hb}))?;
        r.get("value").and_then(Value::as_f64).ok_or_else(|| BrepError::Backend("occt: distance response missing value".into()))
    }

    fn mesh(&mut self, handle: KernelHandle, deflection: f64) -> Result<KernelMesh, BrepError> {
        self.mesh_with_angle(handle, deflection, super::DEFAULT_MESH_ANGLE)
    }

    fn mesh_with_angle(&mut self, handle: KernelHandle, deflection: f64, angle: f64) -> Result<KernelMesh, BrepError> {
        let deflection = positive_finite(deflection, "mesh deflection")?;
        let angle = positive_finite(angle, "mesh angular deflection")?;
        let r = self.handle_field("mesh", handle, json!({"deflection": deflection, "angle": angle}))?;
        let b64 = r.get("base64").and_then(Value::as_str).ok_or_else(|| BrepError::Backend("occt: mesh response missing base64".into()))?;
        let bytes = b64_decode(b64)?;
        // Nine little-endian f64 per triangle.
        let (coords, rest) = bytes.as_chunks::<8>();
        if !rest.is_empty() || coords.len() % 9 != 0 {
            return Err(BrepError::Backend("occt: mesh payload is not a whole number of triangles".into()));
        }
        let mut positions = Vec::with_capacity(coords.len() / 3);
        let mut indices = Vec::with_capacity(coords.len() / 9);
        for triangle in coords.as_chunks::<9>().0 {
            let first = u32::try_from(positions.len()).map_err(|_| BrepError::Backend("occt: mesh has too many vertices".into()))?;
            for vertex in triangle.as_chunks::<3>().0 {
                positions.push(vertex.map(f64::from_le_bytes));
            }
            indices.push([first, first + 1, first + 2]);
        }
        Ok(KernelMesh { positions, indices })
    }

    fn export_stl(&mut self, handle: KernelHandle, deflection: f64) -> Result<Vec<u8>, BrepError> {
        let deflection = positive_finite(deflection, "stl deflection")?;
        let r = self.handle_field("stl", handle, json!({"deflection": deflection}))?;
        let b64 = r.get("base64").and_then(Value::as_str).ok_or_else(|| BrepError::Backend("occt: stl response missing base64".into()))?;
        b64_decode(b64)
    }

    fn serialize(&mut self, handle: KernelHandle) -> Result<Vec<u8>, BrepError> {
        let r = self.handle_field("brep", handle, json!({}))?;
        let b64 = r.get("base64").and_then(Value::as_str).ok_or_else(|| BrepError::Backend("occt: brep response missing base64".into()))?;
        b64_decode(b64)
    }

    fn deserialize(&mut self, payload: &[u8]) -> Result<KernelHandle, BrepError> {
        let r = self.request("brep_load", json!({"base64": b64_encode(payload)}))?;
        self.new_handle_from(&r)
    }

    fn release(&mut self, handle: KernelHandle) -> Result<(), BrepError> {
        if let Some(hh) = self.handles.remove(&handle) {
            // Nothing to free in a helper that is gone.
            if !self.dead {
                let _ = self.request("free", json!({"handle": hh}));
            }
        }
        Ok(())
    }
}

impl Drop for OcctProcessBackend {
    fn drop(&mut self) {
        // Close the helper's stdin so it exits on its own, then reap it.
        // `requests` is an Option precisely so Drop can take it out. A helper
        // still busy after the grace period is killed: closing the
        // application must not wait for it.
        drop(self.requests.take());
        let deadline = Instant::now() + EXIT_GRACE;
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Standard base64 decode (with padding), no external dependency.
fn b64_decode(input: &str) -> Result<Vec<u8>, BrepError> {
    const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits: i32 = -8;
    for &c in input.as_bytes() {
        if c == b'=' {
            break;
        }
        let pos = TBL.iter().position(|&t| t == c);
        let Some(pos) = pos else {
            if c.is_ascii_whitespace() {
                continue;
            }
            return Err(BrepError::SerializationError("invalid base64 in helper response".into()));
        };
        acc = (acc << 6) | pos as u32;
        bits += 6;
        if bits >= 0 {
            out.push(((acc >> bits) & 0xFF) as u8);
            bits -= 8;
        }
    }
    Ok(out)
}

/// Standard base64 encode (with padding), no external dependency.
fn b64_encode(data: &[u8]) -> String {
    const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    let (chunks, rem) = data.as_chunks::<3>();
    for c in chunks {
        let n = ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32;
        out.push(TBL[(n >> 18) as usize & 63] as char);
        out.push(TBL[(n >> 12) as usize & 63] as char);
        out.push(TBL[(n >> 6) as usize & 63] as char);
        out.push(TBL[n as usize & 63] as char);
    }
    if rem.len() == 1 {
        let n = (rem[0] as u32) << 16;
        out.push(TBL[(n >> 18) as usize & 63] as char);
        out.push(TBL[(n >> 12) as usize & 63] as char);
        out.push('=');
        out.push('=');
    } else if rem.len() == 2 {
        let n = ((rem[0] as u32) << 16) | ((rem[1] as u32) << 8);
        out.push(TBL[(n >> 18) as usize & 63] as char);
        out.push(TBL[(n >> 12) as usize & 63] as char);
        out.push(TBL[(n >> 6) as usize & 63] as char);
        out.push('=');
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A helper that is alive but answers nothing (stopped, deadlocked): the wait must end, even
    /// when the request is too large to fit in the pipe.
    #[cfg(unix)]
    #[test]
    fn a_stopped_helper_times_out_whatever_the_size_of_the_request() {
        for (name, bytes) in [("small", 16), ("larger than the pipe", 8 << 20)] {
            let Ok(mut b) = OcctProcessBackend::spawn_path(&locate_helper(), Duration::from_secs(2)) else {
                eprintln!("SKIP: OCCT helper not available");
                return;
            };
            let pid = b.child.id().to_string();
            assert!(Command::new("kill").args(["-STOP", &pid]).status().unwrap().success());
            let (done, finished) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let result = b.request("brep_load", json!({"base64": "A".repeat(bytes)})).map(|_| ());
                let _ = done.send((result, b.is_dead()));
            });
            let finished = finished.recv_timeout(Duration::from_secs(20));
            if finished.is_err() {
                let _ = Command::new("kill").args(["-KILL", &pid]).status();
            }
            let (result, dead) = finished.unwrap_or_else(|_| panic!("{name}: still waiting for a stopped helper"));
            let error = result.unwrap_err().to_string();
            assert!(error.contains("did not finish `brep_load` within 2 s"), "{name}: {error}");
            assert!(dead, "{name}");
        }
    }

    #[test]
    fn helper_is_looked_for_in_installed_and_development_layouts() {
        let near = candidates_near(Path::new("/opt/axialcad/bin/axialcad"));
        assert!(near.contains(&PathBuf::from("/opt/axialcad/libexec/axialcad/occt").join(HELPER_NAME)), "{near:?}");
        assert!(!near.iter().any(|c| c.starts_with("/opt/axialcad/geom")), "{near:?}");

        for exe in ["/src/axialCAD/target/release/cadcraft", "/src/axialCAD/target/debug/deps/it-0123"] {
            let near = candidates_near(Path::new(exe));
            assert!(near.contains(&PathBuf::from("/src/axialCAD/geom/occt-helper").join(HELPER_NAME)), "{exe}: {near:?}");
        }
        assert!(candidates_near(Path::new("/")).is_empty());
    }

    #[cfg(unix)]
    fn fake_helper(name: &str, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("axialcad-fake-{name}-{}", std::process::id()));
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Another test's child, forked while the file was open for writing, keeps it "busy" until
        // it starts its own program.
        for _ in 0..200 {
            match Command::new(&path).stdin(Stdio::null()).stdout(Stdio::null()).spawn() {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => std::thread::sleep(Duration::from_millis(10)),
                Err(e) => panic!("{e}"),
                Ok(mut child) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
        path
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_helper_times_out_and_is_stopped() {
        let path = fake_helper("hang", r#"read l; echo '{"id":1,"pong":true,"protocol":4,"occt":"test"}'; exec sleep 60"#);
        let mut b = OcctProcessBackend::spawn_path(&path, Duration::from_millis(400)).expect("answers ping");
        let started = Instant::now();
        let err = b.make_box([0.0; 3], [1.0; 3]).unwrap_err().to_string();
        assert!(err.contains("did not finish `box`"), "{err}");
        assert!(b.is_dead());
        // Later operations fail at once instead of waiting again.
        assert!(b.make_sphere([0.0; 3], 1.0).is_err());
        drop(b);
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        let _ = std::fs::remove_file(path);
    }

    #[cfg(unix)]
    #[test]
    fn a_helper_that_dies_fails_the_operation_and_is_noticed() {
        let path = fake_helper("crash", r#"read l; echo '{"id":1,"pong":true,"protocol":4,"occt":"test"}'; read l; kill -SEGV $$"#);
        let mut b = OcctProcessBackend::spawn_path(&path, Duration::from_secs(10)).expect("answers ping");
        assert!(!b.is_dead());
        let asked = Instant::now();
        let err = b.make_box([0.0; 3], [1.0; 3]).unwrap_err().to_string();
        // Noticed when it dies, not when the time limit runs out.
        assert!(err.contains("terminated unexpectedly"), "{err}");
        assert!(asked.elapsed() < Duration::from_secs(5), "{:?}", asked.elapsed());
        assert!(b.is_dead());
        // Dying while idle counts too.
        let mut b = OcctProcessBackend::spawn_path(&path, Duration::from_secs(10)).expect("answers ping");
        let _ = b.child.kill();
        let _ = b.child.wait();
        assert!(b.is_dead());
        let _ = std::fs::remove_file(path);
    }

    #[cfg(unix)]
    #[test]
    fn a_helper_of_another_protocol_is_rejected() {
        let path = fake_helper("old", r#"read l; echo '{"id":1,"pong":true}'; cat >/dev/null"#);
        let err = OcctProcessBackend::spawn_path(&path, Duration::from_secs(5)).err().expect("old helper").to_string();
        assert!(err.contains("speaks protocol 1"), "{err}");
        let _ = std::fs::remove_file(path);
    }

    /// Regression: `make_cylinder`/`extrude` used to forward zero axis/direction
    /// vectors to the helper while the Truck backend rejects them
    /// (`len <= 1e-9`), breaking error parity. The fake helper answers any
    /// request with a handle, so without client-side validation these calls
    /// would succeed — this test proves they are rejected before the request
    /// is sent, exactly like Truck rejects them.
    #[cfg(unix)]
    #[test]
    fn zero_axis_and_zero_direction_are_rejected_before_talking_to_the_helper() {
        let path = fake_helper(
            "validate",
            r#"read l; echo '{"id":1,"pong":true,"protocol":4,"occt":"test"}'; read l; echo '{"id":2,"handle":1}'; cat >/dev/null"#,
        );
        let mut b = OcctProcessBackend::spawn_path(&path, Duration::from_secs(10)).expect("answers ping");
        let err = b.make_cylinder([0.0; 3], [0.0; 3], 1.0, 1.0).expect_err("zero axis must be rejected");
        assert!(matches!(err, BrepError::InvalidGeometry(_)), "{err}");
        let err = b.extrude(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], [0.0; 3]).expect_err("zero direction must be rejected");
        assert!(matches!(err, BrepError::InvalidGeometry(_)), "{err}");
        // Parity: the Truck backend rejects the very same inputs.
        let mut truck = crate::backend::TruckBackend::new();
        assert!(matches!(crate::backend::KernelBackend::make_cylinder(&mut truck, [0.0; 3], [0.0; 3], 1.0, 1.0), Err(BrepError::InvalidGeometry(_))));
        assert!(matches!(
            crate::backend::KernelBackend::extrude(&mut truck, &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], [0.0; 3]),
            Err(BrepError::InvalidGeometry(_))
        ));
        let _ = std::fs::remove_file(path);
    }
}
