#!/usr/bin/env bash
# Reproducible graphical test for physical mouse-wheel ZOOM under Hyprland.
# Launches an isolated cadcraft instance with --sample --control PORT and
# records `view_height` via `ui.inspect` before/after zooming out and in.
set -euo pipefail

PORT="${CADCRAFT_CONTROL_PORT:-}"
if [[ -z "$PORT" ]]; then
  PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
fi

LOG_FILE="/tmp/axialcad-zoom-repro-$(date +%Y%m%d-%H%M%S).log"
CADCRAFT_PID=""

cleanup() {
  if [[ -n "$CADCRAFT_PID" ]] && kill -0 "$CADCRAFT_PID" 2>/dev/null; then
    python3 - "$PORT" <<'PY' 2>/dev/null || true
import json, socket, sys
port = int(sys.argv[1])
with socket.create_connection(("127.0.0.1", port), timeout=1.0) as s:
    s.sendall(b'{"id":999,"method":"app.quit","params":{}}\n')
PY
    sleep 0.3
    kill "$CADCRAFT_PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT

query_view() {
  local req_id="$1"
  python3 - "$PORT" "$req_id" <<'PY'
import json, socket, sys
port = int(sys.argv[1])
req_id = int(sys.argv[2])
with socket.create_connection(("127.0.0.1", port), timeout=3.0) as s:
    s.sendall((json.dumps({"id": req_id, "method": "ui.inspect", "params": {}}) + "\n").encode())
    buf = b""
    while b"\n" not in buf:
        chunk = s.recv(4096)
        if not chunk:
            break
        buf += chunk
resp = json.loads(buf.decode().splitlines()[0])
res = resp.get("result", {})
view = res.get("view", {})
print(json.dumps(view))
PY
}

echo "Starting isolated cadcraft (--sample --control $PORT)..."
echo "Log file: $LOG_FILE"
cargo run --release -p cadcraft -- --sample --control "$PORT" >"$LOG_FILE" 2>&1 &
CADCRAFT_PID=$!

echo -n "Waiting for control port $PORT"
for _ in $(seq 1 120); do
  if python3 -c "import socket; s=socket.create_connection(('127.0.0.1', $PORT), 0.2); s.close()" 2>/dev/null; then
    echo " ready."
    break
  fi
  if ! kill -0 "$CADCRAFT_PID" 2>/dev/null; then
    echo " failed! See $LOG_FILE"
    exit 1
  fi
  echo -n "."
  sleep 0.5
done

INITIAL_JSON="$(query_view 1)"
INITIAL_H="$(python3 -c "import json,sys; print(json.loads(sys.argv[1]).get('view_height', 'null'))" "$INITIAL_JSON")"
echo ""
echo "=== Baseline ==="
echo "view: $INITIAL_JSON"
echo "initial view_height = $INITIAL_H"
echo "initial: $INITIAL_JSON" >>"$LOG_FILE"

echo ""
echo "=== Step 1: Zoom OUT ==="
echo "Move the physical mouse cursor over the axialCAD canvas and scroll DOWN (zoom out)."
read -r -p "Press Enter here after zooming out..."

OUT_JSON="$(query_view 2)"
OUT_H="$(python3 -c "import json,sys; print(json.loads(sys.argv[1]).get('view_height', 'null'))" "$OUT_JSON")"
echo "after_zoom_out: $OUT_JSON"
echo "after_zoom_out: $OUT_JSON" >>"$LOG_FILE"
python3 - "$INITIAL_H" "$OUT_H" <<'PY'
import sys
a, b = float(sys.argv[1]), float(sys.argv[2])
print(f"view_height: {a:.6g} -> {b:.6g} (ratio {b/a:.4f}x)")
PY

echo ""
echo "=== Step 2: Zoom IN ==="
echo "Scroll UP (zoom in) with the physical mouse wheel to return toward the initial view."
read -r -p "Press Enter here after zooming in..."

IN_JSON="$(query_view 3)"
IN_H="$(python3 -c "import json,sys; print(json.loads(sys.argv[1]).get('view_height', 'null'))" "$IN_JSON")"
echo "after_zoom_in: $IN_JSON"
echo "after_zoom_in: $IN_JSON" >>"$LOG_FILE"
python3 - "$INITIAL_H" "$OUT_H" "$IN_H" <<'PY'
import sys
a, b, c = float(sys.argv[1]), float(sys.argv[2]), float(sys.argv[3])
print(f"view_height: {b:.6g} -> {c:.6g} (vs initial {a:.6g}, ratio {c/a:.4f}x)")
PY

echo ""
echo "Done. Full log saved to: $LOG_FILE"
