#!/usr/bin/env bash
set -euo pipefail

# Persistent Cargo storage guard for axialCAD (main repo + Orca subagent worktrees).
# Budget (GiB): target=40, autoclean=50, hard_max=60, min_free_sys=50.

TARGET_GIB="${AXIALCAD_TARGET_GIB:-40}"
AUTOCLEAN_GIB="${AXIALCAD_AUTOCLEAN_GIB:-50}"
HARD_MAX_GIB="${AXIALCAD_HARD_MAX_GIB:-60}"
MIN_FREE_GIB="${AXIALCAD_MIN_FREE_GIB:-50}"

MAIN_TARGET="/home/zorupo/Documentos/axialCAD/target"
WORKTREES_GLOB="/home/zorupo/.config/orca/agy-sessions/*/worktrees/*/*/target"
LOCK_FILE="/tmp/axialcad-cargo-storage.lock"

exec 9>"$LOCK_FILE"
flock -x 9

gib_of_bytes() {
    awk -v b="$1" 'BEGIN { printf "%.2f", b / (1024*1024*1024) }'
}

total_target_bytes() {
    local sum=0
    if [[ -d "$MAIN_TARGET" ]]; then
        sum=$((sum + $(du -sb "$MAIN_TARGET" 2>/dev/null | awk '{print $1}')))
    fi
    for d in $WORKTREES_GLOB; do
        if [[ -d "$d" ]]; then
            sum=$((sum + $(du -sb "$d" 2>/dev/null | awk '{print $1}')))
        fi
    done
    echo "$sum"
}

free_sys_gib() {
    df -BG --output=avail /home/zorupo | tail -n1 | tr -dc '0-9'
}

is_cargo_active_in() {
    local target_dir="$1"
    fuser "$target_dir/.cargo-lock" >/dev/null 2>&1 && return 0
    return 1
}

BEFORE_BYTES=$(total_target_bytes)
BEFORE_GIB=$(gib_of_bytes "$BEFORE_BYTES")
FREE_GIB=$(free_sys_gib)
AUTOCLEAN_BYTES=$((AUTOCLEAN_GIB * 1024 * 1024 * 1024))
HARD_MAX_BYTES=$((HARD_MAX_GIB * 1024 * 1024 * 1024))

echo "[cargo-storage] before: ${BEFORE_GIB} GiB | system_free: ${FREE_GIB} GiB"

if (( BEFORE_BYTES > AUTOCLEAN_BYTES )) || [[ "${1:-}" == "--clean" ]]; then
    for d in $WORKTREES_GLOB; do
        [[ -d "$d" ]] || continue
        if is_cargo_active_in "$d"; then
            echo "[cargo-storage] skip active: $d"
            continue
        fi
        echo "[cargo-storage] removing finished worktree target: $d"
        rm -rf "$d"
    done
fi

AFTER_BYTES=$(total_target_bytes)
AFTER_GIB=$(gib_of_bytes "$AFTER_BYTES")
FREE_AFTER_GIB=$(free_sys_gib)
echo "[cargo-storage] after:  ${AFTER_GIB} GiB | system_free: ${FREE_AFTER_GIB} GiB"

if (( FREE_AFTER_GIB < MIN_FREE_GIB )); then
    echo "[cargo-storage] ERROR: system free space (${FREE_AFTER_GIB} GiB) < ${MIN_FREE_GIB} GiB reserve. Halting new builds." >&2
    exit 2
fi

if (( AFTER_BYTES > HARD_MAX_BYTES )); then
    echo "[cargo-storage] ERROR: total Cargo target (${AFTER_GIB} GiB) > ${HARD_MAX_GIB} GiB hard limit. Halting new builds." >&2
    exit 3
fi
