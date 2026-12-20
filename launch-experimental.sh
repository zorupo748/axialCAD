#!/bin/bash
# axialCAD — experimental OCCT launcher (kernel migration phase 1.5,
# docs/adr/0002-occt-kernel.md). Runs the experimental binary with the OCCT
# backend (isolated helper process) selected automatically.
#
# Three strictly separate profiles:
#   1. Academic install   — the installed academic version; this script never touches it.
#   2. Experimental user  — $HERE/.profile-experimental (persistent: your preferences,
#                           recent files and panel choices survive restarts and reboots).
#   3. Automated tests    — ephemeral; launch with AXIALCAD_EXP_PROFILE=/tmp/axialcad-test-profile
#                           (or any throwaway dir) so tests never reuse or modify your
#                           experimental preferences.
#
# Profile isolation:
#   - AXIALCAD_CONFIG_DIR  → $PROFILE/config (settings, logs, recent files, autosave).
#   - XDG_DATA_HOME        → $PROFILE/data (eframe preference storage; without this,
#                            prefs leak into the shared ~/.local/share/axialcad and
#                            profiles contaminate each other).
#
# OAuth/MCP credentials are NOT tied to the profile dir: the channel state is pinned
# to the persistent per-user location ($HOME/.local/share/axialcad-mcp/<channel>,
# override with AXIALCAD_MCP_STATE_DIR) and the Secret Service profile
# "axialcad-mcp:<channel>", so the existing ChatGPT client registration survives
# binary updates, worktree changes and profile wipes. Automated tests must override
# AXIALCAD_MCP_STATE_DIR with an ephemeral absolute dir so they never reuse or
# modify your experimental credentials.
#
# Kernel selection:
#   - AXIALCAD_KERNEL=occt (default here; override with AXIALCAD_KERNEL=truck to
#     run the reference backend) and AXIALCAD_OCCT_HELPER points at the helper
#     binary. There is NO silent fallback: if the helper fails, operations error
#     loudly and query.kernel reports it.
#
# Usage: ./launch-experimental.sh [extra app args...]
# Env overrides: AXIALCAD_EXP_BIN, AXIALCAD_EXP_PROFILE, AXIALCAD_EXP_PORT,
#                AXIALCAD_KERNEL, AXIALCAD_OCCT_HELPER, AXIALCAD_OCCT_ROOT,
#                AXIALCAD_MCP_CHANNEL, AXIALCAD_MCP_STATE_DIR.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN="${AXIALCAD_EXP_BIN:-$HERE/bin/cadcraft-experimental}"
PROFILE="${AXIALCAD_EXP_PROFILE:-$HERE/.profile-experimental}"
PORT="${AXIALCAD_EXP_PORT:-7789}"
CHANNEL="${AXIALCAD_MCP_CHANNEL:-experimental}"
KERNEL="${AXIALCAD_KERNEL:-occt}"
OCCT_ROOT="${AXIALCAD_OCCT_ROOT:-/home/zorupo/Documentos/occt-sandbox/root/usr}"
HELPER="${AXIALCAD_OCCT_HELPER:-$HERE/geom/occt-helper/occt-helper}"
# Persistent OAuth/MCP channel state (NOT inside the profile, NOT inside XDG_DATA_HOME).
MCP_STATE="${AXIALCAD_MCP_STATE_DIR:-$HOME/.local/share/axialcad-mcp/$CHANNEL}"

if [[ ! -x "$BIN" ]]; then
    echo "experimental binary not found at $BIN" >&2
    echo "build it with: cargo build --release -p cadcraft  (then copy to $HERE/bin/cadcraft-experimental)" >&2
    exit 1
fi
if [[ "$KERNEL" == "occt" && ! -x "$HELPER" ]]; then
    echo "OCCT helper not found at $HELPER" >&2
    echo "build it with: cd geom/occt-helper && OCCT_ROOT=$OCCT_ROOT ./build.sh" >&2
    exit 1
fi

mkdir -p "$PROFILE/config" "$PROFILE/data"
export AXIALCAD_CONFIG_DIR="$PROFILE/config"
export XDG_DATA_HOME="$PROFILE/data"
export AXIALCAD_MCP_CHANNEL="$CHANNEL"
export AXIALCAD_MCP_STATE_DIR="$MCP_STATE"
export AXIALCAD_KERNEL="$KERNEL"
export AXIALCAD_OCCT_HELPER="$HELPER"
# Fallback library path for the helper (its RPATH already points at OCCT_ROOT/lib).
export LD_LIBRARY_PATH="$OCCT_ROOT/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

echo "axialCAD experimental (kernel: $KERNEL) — isolated profile: $PROFILE"
echo "OCCT helper: $HELPER"
echo "MCP/OAuth channel: $CHANNEL (state: $MCP_STATE)"
echo "control channel: 127.0.0.1:$PORT (JSON lines; see docs/control-protocol.md)"
exec "$BIN" --sample --control "$PORT" "$@"
