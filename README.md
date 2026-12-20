<p align="center">
  <img src="assets/app-icon/hicolor/256x256/apps/ai.storyteller.cadcraft.png" width="128" height="128" alt="axialCAD icon: blue isometric cube with white detail on a rounded dark navy background">
</p>

<h1 align="center">axialCAD</h1>

<p align="center">
  <b>Computer-aided design and drafting; an open-source, modern 2D and 3D CAD application, built in pure Rust.</b>
</p>

<p align="center">
  A fast, open-source CAD workflow: the command line, object snaps, layers,
  dimensions, hatches, blocks and DXF/DWG drawings you already know.
  Designed in pure Rust with cross-platform architecture in mind. Primary development and testing are currently conducted on Linux (x86_64). Support for Windows and macOS is pending validation and distribution.
</p>

<p align="center">
  <i>axialCAD es una versión modificada e independiente basada en CADCraft, desarrollado originalmente por el equipo ArtCraft y sus colaboradores. No está afiliada ni respaldada por ArtCraft.</i>
</p>

<p align="center">
  <img alt="Written in Rust" src="https://img.shields.io/badge/written%20in-Rust-0b6f88?style=flat-square&logo=rust&logoColor=white">
  <img alt="Platform: Linux (tested) · Windows & macOS (pending validation)" src="https://img.shields.io/badge/platform-Linux%20(tested)%20%C2%B7%20Windows%20%26%20macOS%20(pending%20validation)-14a3c7?style=flat-square">
  <img alt="License: MIT OR Apache-2.0" src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-0b6f88?style=flat-square">
  <img alt="Agent-drivable over MCP" src="https://img.shields.io/badge/agents-MCP-14a3c7?style=flat-square">
</p>

<br>

<p align="center">
  <img src="docs/images/ui-apartment.png" alt="axialCAD with an apartment floor plan open: hatched grey walls, blue windows, green door swings, furniture outlines, yellow room names with areas, a yellow room schedule table, a multileader note and cyan dimensions with architectural ticks; Tool Sets on the left, Layers and Properties on the right, the command line at the bottom" width="100%">
  <br><sub><b>Apartment plan</b> (<a href="examples/apartment.dxf">examples/apartment.dxf</a>): walls with pick-point hatching, TrueType MTEXT room labels, a TABLE, a multileader and architectural dimensions.</sub>
</p>

<p align="center">
  <a href="#screenshots">Screenshots</a> ·
  <a href="#why-axialcad">Why axialCAD</a> ·
  <a href="#what-works-today">What works today</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#drive-it-from-agents-mcp-and-the-cli">Agents, MCP and the CLI</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#roadmap">Roadmap</a> ·
  <a href="#downloads">Downloads</a> ·
  <a href="#license-and-credits">License and credits</a>
</p>

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/images/ui-layout.png" alt="A paper-space layout in axialCAD: a white sheet with a dashed printable area and a viewport showing the apartment plan at scale, the status bar showing the A1 Plan layout tab and a PAPER toggle"></td>
    <td width="50%"><img src="docs/images/ui-bracket.png" alt="axialCAD with a mounting bracket part drawing: front view with bolt holes, centre lines and dimensions, a hatched section view, notes and a title block"></td>
  </tr>
  <tr>
    <td><sub><b>Layouts</b>: paper space with viewports, page setups and PLOT to PDF. Double-click a viewport to work in model space through it.</sub></td>
    <td><sub><b>Mounting bracket</b>: a two-view part drawing with centre lines, hidden lines, an ANSI31 section hatch and a title block.</sub></td>
  </tr>
</table>

### Workspaces

<table>
  <tr>
    <td width="50%"><img src="docs/images/workspace-2d-drafting.png" alt="axialCAD in the 2D Drafting workspace: the apartment plan with hatched walls, dimensions and a room schedule table, the 2D ribbon with Draw, Modify, Annotation, Layers, Block, Properties and Utilities panels, and the 2D Drafting badge in the top-right corner"></td>
    <td width="50%"><img src="docs/images/workspace-3d-modeling.png" alt="axialCAD in the 3D Modeling workspace: a unioned base, pedestal and horizontal cylinder rendered Shaded with Edges in SW Isometric view, the 3D ribbon with Primitives, Solid, Boolean, Modify and Navigate panels, the Model Browser listing the 3D solids, and the compact colour-coded operation history bar at the bottom"></td>
  </tr>
  <tr>
    <td><sub><b>2D Drafting</b>: the classic drafting ribbon (Draw, Modify, Annotation, Layers, Block, Properties, Utilities) with the full 2D command set.</sub></td>
    <td><sub><b>3D Modeling</b>: solids ribbon (primitives, extrude, booleans), the Model Browser and the interactive operation history; per-workspace visual styles (2D Wireframe, Shaded, Shaded with Edges) are remembered per workspace.</sub></td>
  </tr>
</table>

## Why axialCAD

- **The workflow you know.** Type `L`, click two points, type `@5<45`, press Enter. The command
  line, prompts with clickable `[Keywords]`, AutoComplete, object snaps, polar tracking, ortho,
  direct distance entry, window and crossing selection, grips, and right-click-to-repeat behave
  the way decades of drafting habit expect.
- **Open files.** DXF is read and written natively (ASCII and binary, R12 through 2018), and DWG
  files (R13 through 2018) open and save through the open-source acadrust library. Export to SVG
  and PNG today.
- **Fast and native.** Pure Rust and egui, no Electron, no web view. One binary on macOS
  (universal), Windows, Linux and FreeBSD, plus a WebAssembly build for the browser.
- **Built for agents.** Every menu item, tool and prompt is a command. Agents can type at the
  command line exactly like a person, call any command with JSON, inspect the drawing to verify
  their work, and render it — over MCP, a JSON control channel, or the CLI.
- **Free.** MIT OR Apache-2.0, with no account and no subscription.

## What works today

axialCAD is in early, fast development. Honest status (see [ROADMAP.md](ROADMAP.md) for parity
numbers):

| Area | Status |
|---|---|
| Drawing area | Model space with adaptive grid, axes, pan/zoom (wheel, middle-drag, pinch), crosshair cursor with pickbox, UCS icon, ViewCube, viewport label |
| Command line | Prompts with keywords, history, AutoComplete, aliases, `@dx,dy`, `@d<a`, `#x,y`, direct distance entry, Enter/space/right-click to repeat, transparent commands, `.scr`-style scripts |
| Draw | LINE, PLINE (arcs, widths), CIRCLE (center/radius/diameter, 2P, 3P), ARC, RECTANG (fillet/chamfer), POLYGON, ELLIPSE (+arcs), SPLINE, POINT, XLINE, RAY, DONUT, TEXT, MTEXT |
| Modify | ERASE, MOVE, COPY, ROTATE, SCALE, MIRROR, STRETCH, OFFSET, TRIM, EXTEND, FILLET, CHAMFER, BREAK, JOIN, EXPLODE, rectangular/polar ARRAY, draw order, OVERKILL |
| Precision | Object snaps (endpoint, midpoint, center, geometric center, node, quadrant, intersection, insertion, perpendicular, tangent, nearest; deferred tangent/perpendicular for the first point of a line, e.g. belt lines tangent to two circles), polar tracking, ortho, grid snap |
| Layers & properties | Layers palette and Layer Properties Manager (on/off, freeze, lock, plot, colour, linetype), layer tools (isolate, freeze, off, lock, match, previous), Properties palette with per-object editing, linetypes, lineweights, colour index and true colour |
| Annotation | All DIM* commands with full DIMSTYLE variables, overrides and every arrowhead, associative dimensions that follow geometry, MLEADER, TABLE, TrueType fonts (`.ttf`, `.otf`, `.ttc` collections), MTEXT formatting codes (fonts, heights, colours, stacked fractions), our own single-stroke drafting font |
| Hatch & blocks | Pick-point hatch boundaries with islands, pattern, solid and gradient fills from our own pattern library, BLOCK/INSERT, attributes and nested blocks |
| Files | DXF read (R12–2018, ASCII and binary) and write (R2000), including dimension styles, associativity, tables and constraints; DWG read (via the acadrust library) and write (R2000); PDF plotting, SVG and PNG export. Entities axialCAD doesn't model yet are not kept on save: see [file-format parity](docs/file-format-parity.md) |
| Layouts & plotting | Paper-space layouts, viewports (scale, lock, per-viewport layer freeze), MSPACE/PSPACE through viewports, page setups, PLOT and EXPORTPDF |
| Parametric | Geometric and dimensional constraints, AUTOCONSTRAIN, PARAMETERS with expressions, conflict detection; constraints re-solve after every edit |
| Grips | Hot grips with Space to cycle Stretch, Move, Rotate, Scale and Mirror; grip MOVE keeps the full 3D delta and tracking guides are built from the real 3D base point at any elevation, under any UCS |
| Workspaces | 2D Drafting and 3D Modeling workspaces, each with its own ribbon; panel visibility and visual style (2D Wireframe, Shaded, Shaded with Edges) are remembered per workspace, and the 2D space stays free of 3D panels |
| 3D solids | Box, cylinder, sphere and extruded profiles; UNION, SUBTRACT and INTERSECT booleans robust on curved, tangent and coincident faces; solid translate/rotate/scale/mirror; analytical volume and bounding-box queries; STL export |
| Model Browser | Collapsible, virtualized object browser grouped by type, by layer or by custom folders, with locate and select; object names and folder organization persist in DXF/DWG (CADCRAFT xdata) |
| Operation history | Compact, family-colour-coded history chips (drawing, edit, solids, booleans, organization; failed and undone states stay distinct); clicking a chip opens a dropdown anchored to it with the operation's real geometric parameters and Previous/Next state actions driven by the engine's real undo/redo, with redo-branch loss warnings |
| Interface languages | English, Ukrainian (Українська), Brazilian Portuguese (Português (Brasil)), German (Deutsch), Spanish (Español), Czech (Čeština), Russian (Русский), French (Français), Simplified Chinese (简体中文, with an installed CJK font), Italian (Italiano), Korean (한국어, with an installed Hangul font), Swedish (Svenska), Arabic (العربية, with an installed Arabic font), Hungarian (Magyar) and Turkish (Türkçe), live switching and a remembered Auto/system-language choice; [details](docs/localization.md) |
| Automation | MCP server, JSON control channel, `cadcraft-cli` (info, convert, run, commands, mcp) |

## What's new since v0.12.0-preview.2

The last published pre-release was [v0.12.0-preview.2](https://github.com/zorupo748/axialCAD/releases/tag/v0.12.0-preview.2). The consolidated candidate adds, on top of it:

- **2D/3D workspaces.** Separate 2D Drafting and 3D Modeling workspaces with per-workspace ribbons, panel layouts and visual styles; the workspace selector lives in the status bar and switches with `ui.workspace.switch`.
- **3D solid modeling.** A B-Rep kernel with box/cylinder/sphere primitives, profile extrusion, UNION/SUBTRACT/INTERSECT booleans, solid rotate/scale/mirror/translate, analytical metrics (volume, bounding box) and STL export — including robust booleans on curved, tangent and seam-coincident faces (BUG-006: a base+pedestal+horizontal-cylinder union that previously failed with «non-transversal intersection» now returns the correct volume, 160831 vs 160838.37 theoretical, 0.005% error).
- **Model Browser.** A hybrid object browser (by type, by layer, custom folders) with rename, visibility, locate and select; object names and folders persist in DXF/DWG through CADCRAFT xdata.
- **Interactive operation history.** A virtualized, compact, family-colour-coded history bar; each chip opens a dropdown anchored to it with real geometric parameters (endpoints, radii, displacement vectors, angles…) and Previous/Next state navigation backed by the engine's real undo/redo, including redo-branch preservation and loss warnings. Grip edits are classified by the geometric action actually performed (rigid translation → «Move», radius edit → «Change radius», vertex edits → «Stretch»).
- **Spatial drafting fixes (BUG-005).** Tracking guides (OTRACK, PAR, EXT, POLAR) are built from the real 3D base point and follow it at any elevation — positive, negative, under world or custom/vertical/tilted UCS — instead of being projected onto Z=0; grip MOVE keeps the full 3D displacement delta. Cursor, guide, preview, dynamic input and stored coordinates stay coherent.
- **3D/UCS drafting breadth.** Point3 input and elevation preservation across LINE, PLINE, CIRCLE, ARC, ELLIPSE, SPLINE, POLYGON, POINT, RAY, XLINE and the modify commands (MOVE, COPY, ROTATE, SCALE, MIRROR, STRETCH, OFFSET, FILLET, CHAMFER, TRIM, EXTEND…), analytical 3D OSNAP intersections for circles/arcs/ellipses/lines (BUG-004), and spatial TRIM/EXTEND projection.
- **OAuth/MCP credential persistence.** OAuth client registrations, secrets and signing keys now live in per-channel persistent storage (Secret Service profile `axialcad-mcp:<channel>` plus `$XDG_DATA_HOME/axialcad-mcp/<channel>/oauth/`, directory 0700, files 0600, atomic writes) instead of per-version profile directories: register the client once and keep the connection across restarts, updates and worktree changes. A silent `secret-tool` exit 1 is treated as a credential miss, not an error (14e7399).
- **Start page catalog.** Persistent drawing catalog with virtual folders, favorites, search and drag-and-drop, plus the optional 7-step MCP connection tutorial.
- **Robustness.** Native file dialogs run asynchronously off the UI thread (BUG-001), previews use effective layer/entity colours (BUG-003), and the corrections from `development/next` are integrated.

## Quick start

Desktop and web UI builds require Rust 1.95 or later. The core workspace's declared minimum
remains Rust 1.90.

```sh
git clone https://github.com/zorupo748/axialCAD
cd axialCAD
cargo run --release -p cadcraft -- --sample       # opens the sample drawing
```

Then try typing at the command line:

```text
line 0,0 @10,0 @0,5 c          a closed triangle
circle 5,2 1                    a circle
offset 0.25                     then pick the circle and a side
zoom e                          zoom to extents
```

The web build: `cd apps/cadcraft-web && trunk serve` (needs [trunk](https://github.com/trunk-rs/trunk)).

### Fonts

axialCAD has no fonts in its repository; it uses the TrueType/OpenType fonts installed on your
system. Builds made with the optional [craft-fonts](https://github.com/storytold/craft-fonts)
input (`CRAFT_FONTS_DIR=<absolute path to a checkout> cargo build --release`) also embed its
fonts: BIZ UDPGothic, BIZ UDMincho and Shippori Mincho (Japanese) and Noto Sans Arabic (the web
build, which has no system fonts, only BIZ UDPGothic Regular and Noto Sans Arabic). A text style
can use them by family name, and they draw characters a text's font lacks when no installed
wide-coverage CJK font has them. Without `CRAFT_FONTS_DIR` nothing is embedded. SHX
fonts (including big fonts such as `chineset.shx`) aren't read yet: text in an SHX style is drawn
with our own stroke font, and any character a text's font lacks (CJK, for example) is drawn from
an installed font that has it, preferring wide-coverage fonts such as Noto Sans CJK, Source Han
Sans, WenQuanYi, PingFang or Microsoft JhengHei. Two settings, set with `SETVAR` or (for every
run) an environment variable, steer this:

| Variable | Environment | Meaning |
|---|---|---|
| `FONTALT` | `CADCRAFT_FONTALT` | Font used instead of a text style font that can't be found (an SHX file, a missing TTF), by file or family name, e.g. `Noto Sans CJK TC`. Empty (default) = our stroke font. |
| `FONTFALLBACK` | `CADCRAFT_FONTFALLBACK` | Fonts tried first for characters a text's font lacks, comma-separated, e.g. `Noto Sans CJK TC, msjh.ttc`. |

`.` clears either one.

**Your own fonts.** Any `.ttf`, `.otf` or `.ttc` font works: install it in the system font folder
(Windows `C:\Windows\Fonts` or per-user fonts, macOS `/Library/Fonts` or `~/Library/Fonts`,
Linux and the BSDs `/usr/share/fonts`, `/usr/local/share/fonts`, `~/.local/share/fonts` or
`~/.fonts`) and name it in a text style (`STYLE`, or `style {"name":"FA","font":"Vazirmatn"}`)
by file name (`Vazirmatn-Regular.ttf`) or family name (`Vazirmatn`), or inline in MTEXT with
`\fVazirmatn;`. Restart axialCAD after installing a font: the font folders are scanned once.

**Right-to-left text (Persian, Arabic, Urdu, Hebrew).** TEXT and MTEXT lines are laid out with the
Unicode Bidirectional Algorithm (the paragraph direction comes from its first letter, so numbers
and Latin words inside Persian text keep their own order), and Arabic-script text is shaped with
OpenType (contextual letter forms, lam-alef and other ligatures, ZWNJ / ZWJ, mark positioning).
Justification (left, centre, right, MTEXT attachment and wrapping) still refers to the text's box.
Our stroke font has no Arabic letters, so Persian in a stroke-font style is drawn from an
installed font that has them: Vazirmatn, Noto Naskh Arabic, Noto Sans Arabic, Segoe UI, Tahoma,
Arial and DejaVu Sans are looked for first. To choose the font, install a free Persian font such
as [Vazirmatn](https://github.com/rastikerdar/vazirmatn) (SIL Open Font License) and either use it
in the text style or set `FONTFALLBACK` (`CADCRAFT_FONTFALLBACK="Vazirmatn"`). Formatting changes
inside a word (an MTEXT colour change in the middle of a Persian word) break the joining at that
point.

### Logs

The desktop app writes its `log` records to standard error and to `logs/cadcraft.log` in the
settings directory (Linux and the BSDs `~/.config/cadcraft/logs/`, or
`$XDG_CONFIG_HOME/cadcraft/logs/`; macOS `~/Library/Application Support/CADCraft/logs/`; Windows
`%APPDATA%\CADCraft\logs\`; or under `CADCRAFT_CONFIG_DIR`). A start from a desktop menu or the
Dock has no terminal, so this file is what to attach to a bug report. Each launch moves the
previous log to `cadcraft.1.log` (and that one to `cadcraft.2.log`), so the log of a run that
crashed survives the next start. The file stops growing at 16 MiB. `--version` writes no file.

| Variable | Effect |
|---|---|
| `CADCRAFT_CONFIG_DIR` | Use this directory instead of the platform settings directory (the log goes to its `logs/`) |
| `RUST_LOG` | Log levels for standard error and the log file. Default: `info` for CADCraft's own crates, `warn` for everything else. env_logger-style directives replace that, e.g. `RUST_LOG=debug`, `RUST_LOG=warn,cadcraft_io=trace` or `RUST_LOG=info,wgpu_core=warn`; a directive ending in `*` covers every target starting with it (`cadcraft*=debug`). `cadcraft_engine=debug` also logs every command-line message. |

The logger is `apps/cadcraft/src/logging.rs`; the web build logs to the browser console instead.

## Drive it from agents, MCP and the CLI

For local MCP clients, open **Tools → MCP…** in the desktop app. It configures loopback pairing, startup, reviewed command packs, permissions and an optional user-selected STL export folder. An OpenAI tunnel supervisor is available as an unverified opt-in prototype; this is not generic OAuth or a production ChatGPT connection. [Native MCP setup, migration and limitations](docs/native-mcp.md) · [Phase-three status](docs/qa-phase-three-mcp.md).

```sh
# MCP server on stdio, headless:
cadcraft-cli mcp
# …or bridged to the running app (start it with --control 7979):
cadcraft-cli mcp --connect 127.0.0.1:7979

# One-shot headless runs:
cadcraft-cli run --sample --script 'CIRCLE 22,3 1\n' --save out.dxf --export out.png
cadcraft-cli info drawing.dxf
cadcraft-cli convert drawing.dxf drawing.svg

# Frame part of the drawing (model space, drawing units, lower-left corner first):
cadcraft-cli convert drawing.dwg detail.png --window 0,0,20000,15000
cadcraft-cli run drawing.dwg --cmd 'zoom {"mode":"window","p1":[0,0],"p2":[20000,15000]}' --export detail.png
cadcraft-cli run drawing.dwg --cmd 'select {"window":[[0,0],[20000,15000]]}' --cmd 'zoom {"mode":"object"}' --export sel.png

# Act on what an earlier --cmd made: {last} is the last handle it returned.
cadcraft-cli run --metric --cmd 'layout.set {"name":"Layout1"}' \
  --cmd 'mview {"p1":[20,20],"p2":[200,150]}' --cmd 'viewport.set {"handle":"{last}","scale":1}'
```

How image exports (PNG 2400×1600, SVG, PDF) are framed: `convert` fits the model-space extents.
`run --export` shows the current view when the script or commands changed it (`zoom`, `pan`,
`view.set`, …) and otherwise fits the extents too. `--window x0,y0,x1,y1` shows exactly that
rectangle, centred and scaled without distortion; `--view extents` or `--view current` forces
either framing. To frame a selection set, `zoom {"mode":"object"}` after selecting.

MCP tools include reviewed `execute` commands, the eight command packs backed by 416 explicit
command policies, `inspect_drawing`, `query_entities`, `render`, `screenshot`, `ui_inspect` and
`export_stl` (after selecting an export folder and enabling edits). The desktop app's JSON control channel is documented in
[docs/control-protocol.md](docs/control-protocol.md).

To run LISP routines, scripts and alias files, or to drive axialCAD from your own programs, see
[docs/customization.md](docs/customization.md).

## Architecture

```text
geom ─┐                       f64 geometry: arcs, bulges, splines, intersections, offsets
dxf   │  (standalone)         DXF tag reader/writer
color ┤                       colour index, true colour
doc   ┤                       drawing database, copy-on-write entity store (cheap undo)
fonts ┤ render               stroke font + TEXT/MTEXT layout │ display lists, linetypes, hatches, dims, CPU raster
io    ┤                       DXF mapping, SVG/PNG export
engine┤                       sessions, commands, command line + prompts, snaps, selection, undo
ui-egui · mcp                 the swappable egui front end · MCP server
apps: cadcraft · cadcraft-cli · cadcraft-web
```

Nothing below `ui-egui` knows about egui, so the front end can be replaced. `cargo xtask ci`
checks formatting, clippy, tests, asset attribution, the crate layering and the wasm build.

Drafting and layer-palette icon buttons use the pinned `craft-ui` button component for interaction,
accessible labels and keyboard focus. axialCAD keeps its multicolor icon painter, dark palette,
disabled tint and tool commands. The native host saves workspace visibility and toolset choices
atomically; `CADCRAFT_CONFIG_DIR` selects an isolated profile. Compact toolbar groups move into a
More menu, and status readouts truncate with a full-value tooltip before they reach layout tabs.
Painted toolbar and tab controls
have accessible labels and visible keyboard focus. Property controls remain application-specific.

## Accessibility

### System cursor

Over the drawing area axialCAD hides the system cursor and draws its own crosshair. Tools that follow the system cursor (Windows Magnifier set to follow or centre the mouse pointer, other screen magnifiers, screen recorders, remote desktops) lose track of it there. Turn on **View ▸ Accessibility ▸ Show System Cursor** to keep a small system crosshair visible at the centre of the drawn one, or start axialCAD with the environment variable `CADCRAFT_SYSTEM_CURSOR=1` (on Windows, set it once with `setx CADCRAFT_SYSTEM_CURSOR 1` and start axialCAD again). Agents can switch it with the control channel: `ui.set {"systemCursor": true}`.

### Animation effects

axialCAD follows the operating system's animation setting. When the system is set to show no animations, dialogs, menus and tooltips appear at once instead of fading in, collapsing sections and scroll bars change at once, and the mouse wheel scrolls lists a whole step at a time instead of gliding. Zooming the drawing with the wheel always moves a whole step; with Ctrl held (a touchpad pinch, on Windows) it glides to the new zoom only while animation effects show.

| System | Where the setting is |
|---|---|
| Windows | Settings ▸ Accessibility ▸ Visual effects ▸ Animation effects |
| macOS | System Settings ▸ Accessibility ▸ Reduce motion |
| Linux, BSD | the desktop's reduced-motion (or animations) setting, read through the XDG Desktop Portal |
| Web | the browser's `prefers-reduced-motion` |

A change to the system setting is picked up while axialCAD runs, within a few seconds. To choose for axialCAD alone, use **View ▸ Accessibility ▸ Animation Effects**: **Use System Setting** (the default), **On** or **Off**. Options ▸ Display has the same choice. Agents can set it with the control channel: `ui.set {"animations": "off"}` (`"system"`, `"on"` or `"off"`), and `ui.inspect` reports whether animations show (`animations`).

Drafting feedback is not an animation effect and stays as it is: rubber bands and previews, snap markers, the pause that acquires an object snap tracking point, the text cursor's blink, the spinner shown while a drawing opens, and pan and zoom, which follow the pointer and the wheel directly.

## Known limitations

Honest inventory of the defects and limits known at this consolidation (see also [docs/gaps.md](docs/gaps.md) for the full parity work list):

- **Profile isolation is partial.** `CADCRAFT_CONFIG_DIR` redirects the log and `workspace.json`, but eframe's own storage (interface preferences, recent-files list, start-page catalog) lives in the XDG data directory (`~/.local/share/ai.storyteller.cadcraft/`) and is **not** redirected by it. Launchers that promise full profile isolation must also set `XDG_DATA_HOME`. The OAuth/MCP channel state *is* fully isolated per `AXIALCAD_MCP_CHANNEL`.
- **Two pre-existing boolean limits** (fail on the base too, kept as `#[ignore]` regression tests): subtracting a tool fully contained inside the target returns an empty solid, and a bore whose axis crosses the axis of a previously curved face can still report «non-transversal». Neither is caused by the BUG-006 fixes.
- **Boolean performance.** Input solids fragmented into many coplanar facets make booleans O(faces₀×faces₁): a counterbore subtract takes ~3 s. Merging coplanar facets in the box fast-path is pending.
- **History chips ellipsize long labels** (e.g. «Union Soli…») at the fixed compact width; the full name and all details are in the chip tooltip and dropdown.
- **Two interface strings fall back to English** in non-Spanish catalogs (Model Browser title, touch hint) until community translations are added; `cargo xtask i18n` lists all gaps.
- **3D scope limits:** `INT` 3D covers segment-segment intersections (curve-curve 3D intersections and deferred PER/TAN remain 2D); `Spline` is planar in `cadcraft_geom`; the orbit camera is orthographic (no perspective).
- **External OAuth tunnel** is an unverified opt-in prototype, not a production ChatGPT connection; the local MCP path is the validated one.
- **Windows and macOS** builds exist in the architecture but packaging, runtime validation and signing are pending; only Linux (x86_64) is validated.

## Roadmap

See [ROADMAP.md](ROADMAP.md) for the stage, measured parity and the estimate of remaining work, and [docs/gaps.md](docs/gaps.md) for everything still missing.

## Downloads and Distribution

axialCAD is currently in active development. The latest published pre-release for Linux (x86_64) is [v0.12.0-preview.2](https://github.com/zorupo748/axialCAD/releases/tag/v0.12.0-preview.2); the first was [v0.12.0-preview.1](https://github.com/zorupo748/axialCAD/releases/tag/v0.12.0-preview.1) (`axialcad-0.12.0-preview.1-linux-x86_64.tar.gz`). `preview.N` is the public release identifier, while packaged executables retain their internal `0.12.0` version metadata. A consolidated candidate with the features listed in [What's new](#whats-new-since-v0120-preview2) is in preparation; packaging (tar.gz, AppImage, SHA-256 sums, install/verify scripts) lives in [packaging/linux](packaging/linux/) and is documented in [docs/packaging-linux.md](docs/packaging-linux.md). Public packages never contain credentials, personal profiles, tokens or user data, and updating never deletes configurations, drawings or OAuth credentials.

### MCP (Local, OAuth Bridge, OpenAI Tunnel, and Connection Tutorial)

Open **Tools ▸ MCP…** to configure Model Context Protocol access for AI clients:

- **Local MCP:** listens only on local loopback (`http://127.0.0.1:<port>/mcp`, Streamable HTTP) with an explicit `Authorization: Bearer <pairing-key>` token. Read-only inspection is the default; drawing edits and destructive operations remain opt-in.
- **OAuth bridge (opt-in):** supervises a local OAuth bridge process that forwards authenticated external OAuth requests to the active local MCP endpoint using a fresh session pairing key. It stays off by default and keeps secrets out of public settings and diagnostics. Live external OAuth client validation is pending. **Credentials persist across updates:** client registrations, secrets and JWT signing keys are stored per channel in the system Secret Service (profile `axialcad-mcp:<channel>`) and in `$XDG_DATA_HOME/axialcad-mcp/<channel>/oauth/` (directory 0700, files 0600, atomic writes), independent of the binary, worktree or profile directory — so an authorized client keeps working after restarting or updating axialCAD. Set `AXIALCAD_MCP_CHANNEL` to isolate channels (e.g. `experimental` vs `academic`); credentials are never copied across channels automatically.
- **OpenAI tunnel (experimental):** manages a tunnel client profile referencing Secret Service credentials without storing secrets in plain config files.
- **Connection tutorial:** an optional 7-step guided setup inside **Tools ▸ MCP…** (reopenable via **Connection tutorial**). Only `tutorial_welcome_seen` and `tutorial_completed` are persisted; the pairing key remains hidden until explicitly revealed or copied.

### Start Page Catalog and Virtual Folders

The Start page (**My Drawings**) maintains a persistent catalog beyond the 9-file recent menu limit without moving or deleting files on disk:

- **Views:** **All**, **Favorites**, and **Unfiled**, plus search by name, path, or folder.
- **Virtual folders:** single-level folders with custom name and color (one folder per drawing, no subfolders). Deleting a folder keeps its drawings in the catalog.
- **Organization:** multi-select, drag-and-drop into folders, **Remove from Catalog** / **Remove from Folder** (never deletes disk files), **Locate File…** for missing files (preserving catalog ID, folder, and favorite state), and **Save As** creating a new catalog entry.

### Drawing Aids (OSNAP & Tracking) at Non-Zero Z

Object snaps and drafting aids preserve 3D WCS coordinates (`Z != 0`) in **both Top/Plan view and orbited 3D views**, including `Tab` cycling across overlapping candidates at different heights and under translated/inclined UCS:

- **Point & entity snaps:** `END`, `MID`, `CEN`, `NOD`, `QUA` (entity OCS/major-minor axes), `INS`, and `GCEN` across `Line`, `Point`, `Circle`, `Arc`, `Ellipse`, `LwPolyline`, `Polyline3d`, `Spline`, `Ray`, `XLine`, `Solid`/`Trace`, `Face3d`, `Text`/`MText`/`Tolerance`/`AttDef`/`MLeader`, `Dimension`, and nested `Insert` blocks.
- **Intersection & Nearest:** `INT` requires real 3D contact (skew crossings are rejected); `APP` offers 3D points on both crossing entities selectable with `Tab` (deterministic tie-break: higher Z, then handle, then sub-index); `NEA` returns the closest point on the 3D entity with `Tab` cycling on visual ties.
- **Perpendicular & Tangent:** `PER` supports 3D bases outside the entity plane (`Line`, `LwPolyline`, `Polyline3d`, `Face3d`, `Ray`, `XLine`, `Circle`, `Arc`, rejecting degenerate normal-axis cases); `TAN` enforces strict coplanarity of `base3` with `Circle`/`Arc` planes and sweep bounds.
- **Tracking:** `EXT` follows true 3D entity prolongation, `PAR` preserves 3D reference direction through `base3`, and `POLAR`/`OTRACK` follow the UCS plane passing through the 3D anchor (`base3` or acquired `at3`). Explicit OSNAPs override tracking guides.
- **Free cursor without snap** stays on the active work plane (`Z=0` in World XY) as intended.
- **`LINE` `Z=0` one-shot option** continues to reject elevated snaps and restrict the next point to global `Z=0`.
- **`ID`, `DIST`, and `POINT` (`PU`/`PUNTO`/`PO`):** preserve `Input::Point3` coordinates directly (`ID`, `DIST` including `Multiple points`, and `POINT` entity creation), while retaining `Input::Point` 2D compatibility; `purge` retains `purge` and `-purge`.
- **Known scope limits:** 3D `INT` covers segment-segment intersections (curve-curve 3D intersections and deferred `PER`/`TAN` remain 2D). `OrbitCamera` is orthographic (no perspective camera).

### Running from source (Linux)

You can build and run axialCAD from source using the Rust toolchain:

```sh
# Clone the repository
git clone https://github.com/zorupo748/axialCAD.git
cd axialCAD

# Run the desktop application (opens the sample drawing)
cargo run --release -p cadcraft -- --sample

# Run the command-line interface
cargo run --release -p cadcraft-cli -- --help
```

### Platform status and distribution roadmap

- **Linux (x86_64):**
  - **Build environment & runtime requirements:** Portable tarball candidate (`.tar.gz`) built in an isolated Ubuntu 22.04 container. Both distributed binaries (`cadcraft` and `cadcraft-cli`) link against a measured minimum of `GLIBC_2.35`. Binaries are dynamically linked and require host system runtime libraries (`glibc`, graphics/Vulkan/OpenGL drivers, and X11 or Wayland libraries); glibc 2.35 alone does not guarantee compatibility across all distributions or GPU drivers.
  - **Verified packaging & execution:** The user-level installer lifecycle (`install.sh`, `uninstall.sh`) and CLI drawing workflows (sample creation, entity inspection, saving, reopening) have been verified in containerized Ubuntu 22.04. On host Fedora 44 (Intel GPU), graphical window launch, canvas rendering, automated workflows, and a basic interactive manual workflow (creating lines and circles with mouse/keyboard, saving DXF, exiting, and reopening with geometry correctly preserved) have been verified by the user. Comprehensive validation across all CAD tools, prolonged usage sessions, and other Linux distributions or GPU drivers remain pending.
  - **Additional package formats:** AppImage packaging specification is in preparation in `packaging/linux/`.
- **Windows (x64 / ARM64):** Multiplatform architecture and rendering abstractions are implemented in the codebase. Packaging (MSI via WiX), runtime validation on DirectX 12 / Vulkan, and code signing are pending dedicated environment validation and distribution.
- **macOS (Apple Silicon / Intel):** Metal/wgpu rendering architecture is supported in the codebase layers. DMG packaging, universal binary compilation, and Apple notarization are pending dedicated environment validation and distribution.
- **Web (WebAssembly):** Architectural target present (`cargo xtask wasm`), with browser canvas integration under development.

#### Technical reference: Windows GPU troubleshooting

The desktop app initializes DirectX 12 by default on Windows. If graphics driver issues occur with OpenGL initialization, `WGPU_BACKEND` can override the default for troubleshooting (e.g. `dx12` or `vulkan` in PowerShell: `$env:WGPU_BACKEND = "vulkan"; .\cadcraft.exe`). The Linux and macOS backend defaults are unaffected.

## License and credits

axialCAD es una versión modificada e independiente basada en CADCraft, desarrollado originalmente por el equipo ArtCraft y sus colaboradores. No está afiliada ni respaldada por ArtCraft.

axialCAD is an independent modified version based on CADCraft, originally developed by the ArtCraft team and contributors. Not affiliated with or endorsed by ArtCraft.

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
Copyright (c) 2026 ArtCraft Team, CADCraft contributors, and axialCAD contributors. Required notices are in [NOTICE](NOTICE).

Bundled fonts, icons, images and other assets keep their own licenses; each one is listed
with its author, source and license in [ATTRIBUTION.md](ATTRIBUTION.md).

The UI icons, the single-stroke drafting font, the hatch patterns and the linetypes are all
original work, drawn or defined in code. The sample drawings are generated in code too.

The ArtCraft name, wordmark and logos were trademarks of the ArtCraft Team under [`docs/brand/LICENSE-brand.txt`](docs/brand/LICENSE-brand.txt) and have been removed from this modified version as required by those brand terms.

**Optional 3D solid kernel component.** An experimental migration adds Open CASCADE Technology 7.9.3 as an isolated helper process (`geom/occt-helper/`) for 3D solid operations. OCCT is licensed under LGPL-2.1 with the Open CASCADE exception; its license texts ship in `geom/occt-helper/LICENSE-OCCT.txt` and `geom/occt-helper/OCCT-LGPL-EXCEPTION.txt`, it is dynamically linked and runs as a separate, user-replaceable process, and its corresponding sources are available from https://dev.opencascade.org/ (release 7.9.3). The built-in pure-Rust Truck kernel remains the default during the migration. See `docs/adr/0002-occt-kernel.md`.

Tool Sets, Layers, and Properties can be regrouped, split, floated within the app window, closed, and reopened. The drawing canvas stays visible and cannot be closed or turned into a tab. Drag a panel header to a target edge or another header. Its context menu offers Float panel, Move to group, and Close panel. Existing panel toggles reopen panels at their saved location; Reset Panel Layout restores the app layout. Floating panels remain inside the current app window.
