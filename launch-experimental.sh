#!/bin/bash
# axialCAD — experimental candidate launcher (BUG-005 + BUG-005-a + compact history +
# visual refinement + Fase 4: interactive history with real undo/redo navigation,
# semantic grip-edit classification and structured operation details).
# Three strictly separate profiles:
#   1. Academic install   — the installed academic version; this script never touches it.
#   2. Experimental user  — $HERE/.profile-experimental (persistent: your preferences,
#                           recent files and panel choices survive restarts and reboots).
#   3. Automated tests    — ephemeral; launch with AXIALCAD_EXP_PROFILE=/tmp/axialcad-test-profile
#                           (or any throwaway dir) so tests never reuse or modify your
#                           experimental preferences.
# Isolated profile: config, logs and recent-files live under the profile dir via
# AXIALCAD_CONFIG_DIR; the academic install, ~/.local and user drawings are NOT touched.
# OAuth/MCP credentials are NOT tied to this profile dir: they live in the per-user
# persistent channel state (Secret Service profile "axialcad-mcp:experimental" and
# $XDG_DATA_HOME/axialcad-mcp/experimental/oauth/signing-key), so they survive binary
# updates, worktree changes and profile wipes. Automated tests can override the
# channel state with AXIALCAD_MCP_CHANNEL=<name> and/or AXIALCAD_MCP_STATE_DIR=<abs dir>
# (ephemeral) so they never reuse or modify your experimental credentials.
# Usage: ./launch-experimental.sh [extra app args...]
# Env overrides: AXIALCAD_EXP_BIN, AXIALCAD_EXP_PROFILE, AXIALCAD_EXP_PORT.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN="${AXIALCAD_EXP_BIN:-$HERE/bin/cadcraft-experimental}"
PROFILE="${AXIALCAD_EXP_PROFILE:-$HERE/.profile-experimental}"
PORT="${AXIALCAD_EXP_PORT:-7789}"

if [[ ! -x "$BIN" ]]; then
    echo "experimental binary not found at $BIN" >&2
    echo "build it with: cargo build --release -p cadcraft  (then copy to $HERE/bin/cadcraft-experimental)" >&2
    exit 1
fi

mkdir -p "$PROFILE/config"
export AXIALCAD_CONFIG_DIR="$PROFILE/config"
# Stable MCP/OAuth channel for this candidate (default channel is "academic").
export AXIALCAD_MCP_CHANNEL="${AXIALCAD_MCP_CHANNEL:-experimental}"

echo "axialCAD experimental — isolated profile: $PROFILE"
echo "control channel: 127.0.0.1:$PORT (JSON lines; see docs/control-protocol.md)"
exec "$BIN" --sample --control "$PORT" "$@"
