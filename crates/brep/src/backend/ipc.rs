//! Client of the isolated OCCT helper process (`geom/occt-helper/`).
//!
//! Native targets only (`cfg(not(target_arch = "wasm32"))`). Communication is
//! JSON lines over the helper's stdin/stdout — **zero `unsafe`** in this
//! crate. If the helper crashes, the pipe closes, the client returns
//! [`BrepError::IoError`] and the calling application survives (the drawing
//! lives in this process). The helper binary is located via the environment
//! variable `AXIALCAD_OCCT_HELPER`, falling back to `occt-helper` in `PATH`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};

use serde_json::{Value, json};

use crate::BooleanKind;
use crate::backend::{KernelBackend, KernelCounts, KernelHandle, KernelMesh, Transform, finite3, positive_finite};
use crate::error::BrepError;

/// Cap on a single response line (runaway-helper guard; the helper is our own
/// component, but a malformed payload must not allocate without bound).
const MAX_RESPONSE_BYTES: usize = 512 * 1024 * 1024;

/// IPC client backend for the OCCT helper process.
pub struct OcctProcessBackend {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<std::process::ChildStdout>,
    next_request_id: u64,
    next_handle: u64,
    handles: HashMap<KernelHandle, i64>,
    dead: bool,
}

impl OcctProcessBackend {
    /// Spawn the helper and verify it answers `ping`.
    pub fn spawn() -> Result<Self, BrepError> {
        let program = std::env::var("AXIALCAD_OCCT_HELPER").unwrap_or_else(|_| "occt-helper".to_string());
        Self::spawn_program(&program)
    }

    /// Spawn a specific helper binary path and verify it answers `ping`.
    pub fn spawn_program(program: &str) -> Result<Self, BrepError> {
        let mut child = Command::new(program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| BrepError::Backend(format!("cannot spawn OCCT helper '{program}': {e}")))?;
        let stdin = child.stdin.take().ok_or_else(|| BrepError::Backend("OCCT helper: no stdin pipe".into()))?;
        let stdout = child.stdout.take().ok_or_else(|| BrepError::Backend("OCCT helper: no stdout pipe".into()))?;
        let mut backend = OcctProcessBackend {
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            next_request_id: 0,
            next_handle: 1,
            handles: HashMap::new(),
            dead: false,
        };
        let pong = backend.request("ping", json!({}))?;
        if pong.get("pong").and_then(Value::as_bool) != Some(true) {
            return Err(BrepError::Backend("OCCT helper did not answer ping".into()));
        }
        Ok(backend)
    }

    /// Send one request and return the parsed response object.
    fn request(&mut self, op: &str, params: Value) -> Result<Value, BrepError> {
        self.next_request_id += 1;
        let id = self.next_request_id;
        let mut req = params;
        req["op"] = Value::String(op.to_string());
        req["id"] = Value::Number(id.into());
        let mut line = serde_json::to_string(&req).map_err(|e| BrepError::SerializationError(format!("ipc request: {e}")))?;
        line.push('\n');
        let stdin = self.stdin.as_mut().ok_or_else(|| BrepError::IoError("occt helper stdin closed".into()))?;
        if let Err(e) = stdin.write_all(line.as_bytes()).and_then(|()| stdin.flush()) {
            self.dead = true;
            return Err(BrepError::IoError(format!("occt helper write: {e}")));
        }
        let mut response = String::new();
        let read = self.stdout.read_line(&mut response).map_err(|e| BrepError::IoError(format!("occt helper read: {e}")))?;
        if read == 0 {
            self.dead = true;
            return Err(BrepError::IoError("occt helper terminated unexpectedly (crash or exit); the application is still alive".into()));
        }
        if response.len() > MAX_RESPONSE_BYTES {
            return Err(BrepError::IoError("occt helper response exceeds size cap".into()));
        }
        let value: Value =
            serde_json::from_str(response.trim_end()).map_err(|e| BrepError::SerializationError(format!("ipc response parse: {e}")))?;
        if value.get("id").and_then(Value::as_u64) != Some(id) {
            self.dead = true;
            return Err(BrepError::Backend("occt helper response id mismatch (protocol corruption)".into()));
        }
        if let Some(err) = value.get("error").and_then(Value::as_str) {
            // Surface the kernel failure to the caller — never fall back
            // silently to another backend (project rule, ADR 0002).
            return Err(BrepError::Backend(format!("occt: {err}")));
        }
        Ok(value)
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
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.dead = true;
    }

    /// Whether the helper process is known to be dead (transport failure or
    /// killed). The kernel registry respawns it on the next operation.
    pub fn is_dead(&self) -> bool {
        self.dead
    }

    /// Terminate the helper process (test hook: simulates a kernel crash).
    /// The next operation fails with a transport error and the registry
    /// respawns a fresh helper afterwards.
    #[doc(hidden)]
    pub fn kill(&mut self) {
        self.dead = true;
        self.stdin = None;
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

    fn mesh(&mut self, handle: KernelHandle, deflection: f64) -> Result<KernelMesh, BrepError> {
        let deflection = positive_finite(deflection, "mesh deflection")?;
        let r = self.handle_field("mesh", handle, json!({"deflection": deflection}))?;
        let b64 = r.get("base64").and_then(Value::as_str).ok_or_else(|| BrepError::Backend("occt: mesh response missing base64".into()))?;
        let bytes = b64_decode(b64)?;
        if bytes.len() % 36 != 0 {
            return Err(BrepError::Backend("occt: mesh payload size not a multiple of 36".into()));
        }
        let tri_count = bytes.len() / 36;
        let mut positions = Vec::with_capacity(tri_count * 3);
        let mut indices = Vec::with_capacity(tri_count);
        for t in 0..tri_count {
            let base = t * 36;
            let mut idx = [0u32; 3];
            for (k, slot) in idx.iter_mut().enumerate() {
                let off = base + k * 12;
                let x = f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
                let y = f32::from_le_bytes([bytes[off + 4], bytes[off + 5], bytes[off + 6], bytes[off + 7]]);
                let z = f32::from_le_bytes([bytes[off + 8], bytes[off + 9], bytes[off + 10], bytes[off + 11]]);
                *slot = positions.len() as u32;
                positions.push([x, y, z]);
            }
            indices.push(idx);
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
            let _ = self.request("free", json!({"handle": hh}));
        }
        Ok(())
    }
}

impl Drop for OcctProcessBackend {
    fn drop(&mut self) {
        // Close the helper's stdin so it exits on its own, then reap it.
        // `stdin` is an Option precisely so Drop can take it out.
        drop(self.stdin.take());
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
