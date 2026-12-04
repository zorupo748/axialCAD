# Native desktop MCP

The **Manage → MCP** ribbon button or **Tools → MCP…** menu opens a dialog that manages the built-in Loopback Streamable HTTP endpoint. It shares the desktop control queue with regular commands and uses the same engine, document and Undo history. The desktop can be launched directly from the application menu. MCP starts disabled.

1. Open a drawing. Open **Tools → MCP…** and choose **Setup guide** for the connection steps.
2. Enable local MCP. Choose a port, or use 0 for an available port. Enable automatic start if desired, then select **Start**.
3. Copy the URL and the pairing key separately. Add a Streamable HTTP server to a local MCP client that supports setting headers. Set the URL to the copied `http://127.0.0.1:PORT/mcp` and set `Authorization` to `Bearer <pairing key>`.
4. Select **Test connection** to check authentication and the active drawing. Use the tool list to inspect the available operations.
5. The editing checkbox adds a limited set of drawing operations. Writes require a unique `operationId`. The built-in endpoint rejects a reused ID for the lifetime of the running server. Inspect the drawing before retrying after a lost response.

The key is ephemeral by default. On Linux, if `secret-tool` and an unlocked Secret Service store are available, **Save pairing in Secret Service** keeps the pairing across restarts. The key is passed on stdin and stored by the desktop credential service. A missing helper, locked store or invalid key is reported in the panel. **Revoke pairing** stops the endpoint immediately and removes the saved pairing if one exists. Already started commands follow the engine's normal completion semantics. A revoked or ephemeral pairing must be replaced in the client before reconnecting.

## Scope and permissions

The application binds this endpoint to loopback. A remote cloud client cannot reach that address. The built-in endpoint has a shared local pairing key and a common permission level. It does not implement a public listener, OAuth registration or per-client grants. Do not publish the loopback TCP control port or forward the native bearer endpoint to the public Internet.

The registry supplies command descriptions. An explicit admission policy limits what agents can execute. A new command requires review of its parameters and side effects before admission. Scripts, arbitrary commands and paths to local files remain outside the desktop HTTP policy. The explicit local `cadcraft-cli mcp` and `--control` interfaces remain available.

## Migrating from a remote bridge

Keep the existing OAuth-protected HTTPS bridge for ChatGPT or other cloud clients. Its CLI backend still uses the authenticated loopback control port from an explicitly launched desktop instance. The built-in endpoint can coexist on a different port. Migrate local clients first by following the pairing steps and checking the narrower tool catalog. The two endpoints serve the same active drawing, so choose a disposable drawing when comparing their behavior.

A replacement cloud connector requires a publicly reachable HTTPS endpoint, a provider-specific OAuth application and callback configuration, an authenticated transport to axialCAD, and deployment testing. Keep tunnel creation and OAuth enrollment explicit. Native local operation needs no tunnel, Python installation or OAuth environment variables.
