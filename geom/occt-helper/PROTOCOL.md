# OCCT helper protocol (version 4)

Transport: the helper reads **one JSON object per line** from stdin and
writes **one JSON object per line** to stdout. Every request has `op`
(string) and `id` (number). Every response echoes `id` and carries either
result fields or `"error": "<message>"`. The helper never exits on a bad
request; it exits when stdin closes. If the helper dies, the pipe closes
and the Rust client returns an I/O error — the application survives.

Handles: creation and boolean/transform operations return `"handle": <int>`.
Handles are helper-local integers, valid until `free`/`reset` or helper
exit; a released number can be handed out again. The Rust client maps them to its own `KernelHandle`s.

## Operations

| op | request fields | response fields |
|---|---|---|
| `ping` | — | `pong: true`, `protocol: 4`, `occt` (version string) |
| `reset` | — | `ok: true` (clears all handles) |
| `free` | `handle` | `ok: true` |
| `box` | `origin:[x,y,z]`, `size:[dx,dy,dz]` | `handle` |
| `cylinder` | `center:[x,y,z]`, `axis:[x,y,z]`, `radius`, `height` | `handle` |
| `sphere` | `center:[x,y,z]`, `radius` | `handle` |
| `extrude` | `profile:[[x,y,z],...]` (closed, coplanar 3D polygon), `direction:[dx,dy,dz]` | `handle` |
| `fuse` / `cut` / `common` | `a`, `b` (handles); `fuse` and `cut` also take `tools: [handle, ...]` instead of `b`, all in one operation | `handle` |
| `transform` | `handle`, `kind`, plus kind fields | `handle` |
| `volume` | `handle` | `value` |
| `area` | `handle` | `value` (surface area) |
| `bounds` | `handle` | `min:[x,y,z]`, `max:[x,y,z]` (tight bounds via `BRepBndLib::AddOptimal`, gap 0; `empty bounds` error on a void shape) |
| `valid` | `handle` | `valid: bool` (BRepCheck_Analyzer) |
| `counts` | `handle` | `faces`, `shells`, `solids` |
| `unify` | `handle` | `handle` (ShapeUpgrade_UnifySameDomain) |
| `distance` | `a`, `b` (handles) | `value` (shortest distance between the two shapes, 0 when they meet) |
| `mesh` | `handle`, `deflection`, `angle?` (angular deflection in radians, default 0.2) | `count`, `base64` (f64le triangle soup, 9 doubles/tri) |
| `stl` | `handle`, `deflection` | `count`, `base64` (binary STL bytes) |
| `brep` | `handle` | `base64` (OCCT BREP ASCII serialization) |
| `brep_load` | `base64` | `handle` |

`transform` kinds:
- `translate`: `delta:[dx,dy,dz]`
- `rotate`: `origin:[x,y,z]`, `axis:[x,y,z]`, `angle_deg`
- `scale`: `origin:[x,y,z]`, `factor` (positive)
- `mirror`: `origin:[x,y,z]`, `normal:[nx,ny,nz]`

## Errors

Any failure (bad input, OCCT `Standard_Failure`, boolean not done, null
result) returns `{"id": <id>, "error": "<message>"}`. The helper keeps
running. Mesh/STL/BREP payloads are base64 of raw bytes; `mesh` payloads
are little-endian f64 triples (x,y,z per vertex, 3 vertices per triangle,
wound consistently outward).

## Limits

- One request at a time (request/response); a boolean with `tools` uses OCCT's
  parallel mode.
- Long calculations run in a helper of their own, which is killed to cancel them.
- Response lines are capped client-side at 512 MiB.
- The limit is per request, not per command: a command is many requests, and
  may take longer than the limit in total. Sending the request counts too, so a
  helper that stops reading cannot block the client.
- The client kills a helper that takes longer than 120 s over one request, or
  900 s in the helper of a background calculation, which blocks nothing and can
  be cancelled (`AXIALCAD_OCCT_TIMEOUT` sets both, in seconds).
- The client rejects a helper whose `protocol` is not its own. Raise the number
  on both sides whenever a field changes meaning. Version 2 widened `mesh`
  coordinates from f32 to f64; version 3 added `tools`; version 4 added `angle` and `distance`.
- No authentication: the helper must only be spawned by the application
  itself (stdin/stdout pipes, never a network socket).
