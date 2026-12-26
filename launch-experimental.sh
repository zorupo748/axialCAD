#!/bin/bash
# axialCAD — launcher for a development build with its own profile (OCCT kernel,
# docs/adr/0002-occt-kernel.md). Runs the experimental binary with the OCCT
# backend (isolated helper process) selected automatically.
#
# Three strictly separate instances, keyed by the MCP channel name — the
# stable identity that keys ALL persistent per-instance state:
#   1. Academic install   — no channel override; the app keeps eframe's default
#                           storage and the "academic" channel. Never touched here.
#   2. Experimental user  — channel "experimental" (default profile
#                           $HERE/.profile-experimental). UI/panel preferences
#                           (eframe storage), Secret Service profile and
#                           OAuth/MCP state all live under this channel, so they
#                           survive restarts, worktree changes, version updates
#                           and kernel backend switches — including the existing
#                           ChatGPT client registration.
#   3. Automated tests    — launch with AXIALCAD_EXP_PROFILE=/tmp/... (any
#                           throwaway dir). The channel defaults to
#                           "experimental-test", so tests get their own eframe
#                           storage, Secret Service profile and state dir and
#                           never read or modify your experimental credentials
#                           or preferences. Override AXIALCAD_MCP_CHANNEL (and
#                           optionally AXIALCAD_MCP_STATE_DIR) to opt in to
#                           sharing or to fully ephemeral state.
#
# What this script sets:
#   - AXIALCAD_CONFIG_DIR  → $PROFILE/config (logs, recent files, autosave).
#   - AXIALCAD_MCP_CHANNEL → instance identity (see above). The app derives its
#                           eframe persistence file from the channel state dir;
#                           on first run of a channel it migrates the OAuth
#                           panel configuration from the legacy shared storage.
#   - AXIALCAD_KERNEL=occt and AXIALCAD_OCCT_HELPER (no silent fallback: if the
#                           helper fails, operations error loudly and
#                           query.kernel reports it).
#
# What this script deliberately does NOT set:
#   - XDG_DATA_HOME. Overriding it moved eframe storage AND the OAuth bridge
#     sidecar's FastMCP client store AND the legacy-store detection to the
#     profile dir (regression fixed in 43574bb follow-up). The app isolates
#     storage via the channel instead.
#   - AXIALCAD_MCP_STATE_DIR. Default resolution ($XDG_DATA_HOME or
#     ~/.local/share, then axialcad-mcp/<channel>) is where the signing key and
#     the FastMCP client store already live; tests override it themselves.
#
# Usage: ./launch-experimental.sh [extra app args...]
# Env overrides: AXIALCAD_EXP_BIN, AXIALCAD_EXP_PROFILE, AXIALCAD_EXP_PORT,
#                AXIALCAD_KERNEL, AXIALCAD_OCCT_HELPER, AXIALCAD_OCCT_ROOT,
#                AXIALCAD_MCP_CHANNEL, AXIALCAD_MCP_STATE_DIR.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN="${AXIALCAD_EXP_BIN:-$HERE/bin/cadcraft-experimental}"
PORT="${AXIALCAD_EXP_PORT:-7789}"
KERNEL="${AXIALCAD_KERNEL:-occt}"
OCCT_ROOT="${AXIALCAD_OCCT_ROOT:-/home/zorupo/Documentos/occt-sandbox/root/usr}"
HELPER="${AXIALCAD_OCCT_HELPER:-$HERE/geom/occt-helper/occt-helper}"

if [[ -n "${AXIALCAD_EXP_PROFILE+x}" ]]; then
    # Explicit profile (automated tests / throwaway): isolated channel so eframe
    # storage, Secret Service profile and channel state never mix with the
    # user's experimental instance.
    PROFILE="$AXIALCAD_EXP_PROFILE"
    CHANNEL="${AXIALCAD_MCP_CHANNEL:-experimental-test}"
else
    PROFILE="$HERE/.profile-experimental"
    CHANNEL="${AXIALCAD_MCP_CHANNEL:-experimental}"
fi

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

mkdir -p "$PROFILE/config"
export AXIALCAD_CONFIG_DIR="$PROFILE/config"
export AXIALCAD_MCP_CHANNEL="$CHANNEL"
export AXIALCAD_KERNEL="$KERNEL"
export AXIALCAD_OCCT_HELPER="$HELPER"
# Fallback library path for the helper (its RPATH already points at OCCT_ROOT/lib).
export LD_LIBRARY_PATH="$OCCT_ROOT/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

echo "axialCAD experimental (kernel: $KERNEL, channel: $CHANNEL) — profile: $PROFILE"
echo "OCCT helper: $HELPER"
echo "control channel: 127.0.0.1:$PORT (JSON lines; see docs/control-protocol.md)"
exec "$BIN" --sample --control "$PORT" "$@"
