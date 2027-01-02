# Native desktop MCP

The **Manage → MCP** ribbon button or **Tools → MCP…** menu configures axialCAD's built-in Streamable HTTP MCP endpoint. It shares the desktop control queue, active document and Undo history; it does not start another axialCAD process. MCP is disabled by default.

## Local client setup

1. Open **Tools → MCP…**, enable **Local MCP**, and choose a port (0 selects an available port).
2. Select **Allow drawing edits** only when needed. **Allow destructive operations** is a separate, more permissive switch. Both permissions apply to every client sharing this local pairing; per-client grants are not implemented.
3. Choose **Start**, copy the displayed `http://127.0.0.1:PORT/mcp` URL and pairing key, and configure a local MCP client to send `Authorization: Bearer <pairing key>`.
4. Choose **Test connection**. **Start with axialCAD** starts the local server on later app launches. Pairing is ephemeral unless saved in Secret Service. **Revoke pairing** stops the server and invalidates the key.
5. To export an STL through MCP, enable drawing edits; no folder selection is required. By default axialCAD uses `axialCAD-export` in the system documents folder (or its data folder when documents are unavailable). The default folder is created when the MCP server starts with drawing edits enabled and is recreated if it is deleted before an export. The panel shows the active path and whether it is the default, with **Change folder**, **Open folder** and **Use default folder** actions. A manually chosen folder is always respected: if it later disappears, export fails with that path instead of silently switching folders. `export_stl` accepts solid handles and a safe filename stem, uses `name.stl` and then `name-2.stl`, `name-3.stl` and so on when those names are occupied, refuses to overwrite existing files, and returns the full path of the created file. The MCP client cannot choose or change the export folder.
6. `export_3mf` (preferred for 3D printing) has the same contract as `export_stl` and writes a 3MF package. Both accept `quality` (`draft`, `normal`, `fine`), `drop_to_bed` (default true), `dry_run` (report only), `unit` (only for a drawing without units; otherwise the drawing's unit applies and the file is in millimetres) and `mode` (`merge`, `separate`, `together`), which is required when solids touch or overlap. `separate` writes `name-<handle>` files and lists them in `files`.
6. A call that waits more than 60 s answers `timeout (may-have-run)`. Ask `operation_status` with the same `operationId`: it reports `running`, `done` with the result, `failed` or `unknown`. Do not send the command again. A client whose tool list predates `operation_status` can send `execute` with `command: "operation.status"` and `params: {operationId}`. A `query.metrics` that times out keeps calculating: ask again.

The server is loopback-only. It limits request bodies and concurrent connections, checks Host/Origin when supplied, authenticates every request, and only exposes reviewed commands. Operation IDs are single-use for the lifetime of the running server. Paths, scripts, LISP, shell execution and arbitrary file operations are not available through this desktop policy.

## Command packs

The MCP tool list contains the standard inspection/render tools, `pack_catalog`, and eight reviewed command tools: `pack_draw`, `pack_modify`, `pack_solid`, `pack_dimension`, `pack_layers`, `pack_view`, `pack_workspace` and `pack_inspect`. The policy data contains 416 reviewed command contracts and checks each ID against the engine registry before use. `pack_catalog` reports allowed parameters, required-field alternatives and access level. The individual legacy Python convenience wrappers are not all migrated; see the phase-three report.

`TEXTTOFRONT` accepts its command-specific `objects: "all"` value. `MLEDIT` treats `tool: "av"` as the command option, not as an entity handle. `view` deletion accepts one literal name and rejects wildcards. These contracts are command-specific.

## Optional OpenAI tunnel

The panel has an opt-in supervisor for OpenAI's Secure MCP Tunnel client. This is a private outbound-tunnel route, not axialCAD's general OAuth authorization server. It keeps the native MCP listener on loopback and forwards the local pairing header. The feature is off by default and requires the official `tunnel-client`, a tunnel ID and a runtime key. The key can be stored in Secret Service; without Secret Service it is session-only.

The implementation has not been verified against a live OpenAI tunnel or ChatGPT account. Its UI readiness probe is not proof that ChatGPT can initialize or call tools. Tailscale Funnel, arbitrary HTTPS reverse proxies, generic MCP OAuth discovery/registration, PKCE flows and per-client permissions are not implemented. Do not treat this route as production-ready or as a replacement for the existing OAuth bridge.

## Migration and rollback

Keep the current Python bridge, its OAuth credentials, Tailscale Funnel and ChatGPT connector unchanged while evaluating the native endpoint. They use separate endpoints and may coexist. First test local MCP against a disposable drawing. For the OpenAI tunnel prototype, create a separate tunnel/runtime key and connector; do not copy credentials into app settings or source files. A new connector may be required because the native endpoint is not the old bridge's HTTPS/OAuth resource.

If any native connection check fails, stop the native endpoint or tunnel and continue using the old bridge. Do not uninstall the Python environment or revoke its credentials until a real ChatGPT connection has been independently verified. See [QA phase three](qa-phase-three-mcp.md) for what remains incomplete.
