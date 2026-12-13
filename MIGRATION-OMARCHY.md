# Rebuild axialCAD on a clean Omarchy / Arch Linux install

This procedure builds the application from the checked-out source; it does not depend on the
Fedora user's Cargo cache, fonts checkout, profiles, or installed axialCAD binary. The repository
lockfile fixes Rust crate versions. The validated Fedora toolchain for this consolidation is
`rustc 1.100.0` / `cargo 1.100.0`; use stable Rust 1.100.0 or newer (edition 2024 is required).
Arch is rolling release, so system package versions are the versions published by the enabled Arch
repositories on installation day.

## 1. Install build and graphics dependencies

```sh
sudo pacman -Syu
sudo pacman -S --needed base-devel git rustup pkgconf cmake clang \
  wayland libxkbcommon libxcb xcb-util-cursor libxrandr libxi libxcursor \
  fontconfig freetype2 mesa vulkan-icd-loader vulkan-intel
```

For AMD graphics use `vulkan-radeon` instead of `vulkan-intel`; for NVIDIA install the matching
proprietary driver and Vulkan package for that GPU. Mesa supplies the OpenGL runtime. A working
Wayland compositor (Omarchy's default) is sufficient; XWayland is useful for X11-only desktop
tools. `base-devel`, `pkgconf`, CMake and Clang provide the native build toolchain and discovery
tools used by Cargo dependencies. No GTK development package is required by the current CI build.

Install and select the Rust toolchain:

```sh
rustup toolchain install 1.100.0 --profile minimal
rustup default 1.100.0
rustup component add rustfmt clippy
rustc --version
cargo --version
```

If the repository's CI later requires a newer stable compiler, select that version instead. Do not
remove `Cargo.lock`; all Cargo commands below use `--locked` to make dependency resolution
reproducible.

## 2. Clone and build

```sh
git clone https://github.com/zorupo748/axialCAD.git
cd axialCAD
# For the consolidated pre-migration branch, after it has been published:
git switch integration/pre-omarchy-consolidation
cargo build --locked --release -p cadcraft -p cadcraft-cli
```

The executable files are `target/release/cadcraft` and `target/release/cadcraft-cli`.
Build the full validation suite when desired with:

```sh
cargo install cargo-nextest --locked
cargo xtask ci
cargo build --locked --release -p cadcraft -p cadcraft-cli
```

`cargo xtask ci` includes formatting, Clippy, tests, asset and layering checks, and the WebAssembly
gate. The desktop executable itself is a native build; the WASM gate also needs the Rust
`wasm32-unknown-unknown` target and any tools specified by the current `xtask wasm` implementation.

## 3. Run

```sh
./target/release/cadcraft
```

To start with the bundled sample drawing and local control endpoint:

```sh
./target/release/cadcraft --sample --control 7979
```

Headless CLI examples:

```sh
./target/release/cadcraft-cli --help
./target/release/cadcraft-cli run --sample --script 'LINE 0,0 10,10\n' --export /tmp/axialcad.png
./target/release/cadcraft-cli info /path/to/drawing.dxf
```

## 4. Configure MCP

For a headless MCP server, configure the MCP client with the absolute path to the freshly built
CLI. Example JSON for an MCP client:

```json
{
  "mcpServers": {
    "axialcad": {
      "command": "/absolute/path/to/axialCAD/target/release/cadcraft-cli",
      "args": ["mcp", "--read-only"]
    }
  }
}
```

Remove `--read-only` only for a trusted local client that is intended to modify drawings. To connect
the MCP server to a running desktop app, start axialCAD with `--control 7979`, then configure:

```json
{
  "mcpServers": {
    "axialcad": {
      "command": "/absolute/path/to/axialCAD/target/release/cadcraft-cli",
      "args": ["mcp", "--connect", "127.0.0.1:7979", "--read-only"]
    }
  }
}
```

The local control listener should stay bound to loopback. Do not expose it to a network interface;
the control API is not an authentication boundary. See [`docs/mcp.md`](docs/mcp.md) and
[`docs/native-mcp.md`](docs/native-mcp.md) for the current transport and policy details.

## 5. Optional fonts

The application builds without the separate `storytold/craft-fonts` repository. If you have
permission to access that optional repository and want its extra fonts, clone it separately and
set `CRAFT_FONTS_DIR` to its path for the build. Do not copy proprietary fonts into axialCAD.

## 6. Rebuild provenance

Record `git rev-parse HEAD`, `rustc --version`, `cargo --version`, and the output of
`pacman -Q` alongside any binary you archive. Build from the intended published commit in a clean
clone when verifying migration readiness; do not copy `target/` from Fedora.
