#!/usr/bin/env bash
# The legacy lock path is read through `eval`, traps call the cleanup functions, and the manifest
# loop only prints the name of the file it reads.
# shellcheck disable=SC2034,SC2094,SC2329
# install.sh — Installs, updates, or rolls back axialCAD for the current Linux user.
#
# Default installation prefix: $HOME/.local (no root privileges needed)
#
# Usage:
#   ./install.sh [OPTIONS]
#
# Options:
#   --prefix <path>     Target installation directory (default: $HOME/.local)
#   --destdir <path>    Staging root directory for packaging/sandboxing
#   --update            Update an existing installation (preserves configs and documents)
#   --rollback          Roll back to the previous version
#   --force             Override unmanaged file collisions in prefix (does NOT bypass running processes, containment, or immutable build identity)
#   --dry-run           Display actions without modifying files
#   --non-interactive   Run without interactive confirmation prompts (-y)
#   -h, --help          Show this help message
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Source directory containing the application files (bin/, share/, etc.)
if [[ -d "$SCRIPT_DIR/bin" && -d "$SCRIPT_DIR/share" ]]; then
  SRC_DIR="$SCRIPT_DIR"
elif [[ "$SCRIPT_DIR" == */share/axialcad || "$SCRIPT_DIR" == */share/cadcraft ]]; then
  SRC_DIR=""
else
  SRC_DIR="$SCRIPT_DIR"
fi

PREFIX="${HOME}/.local"
DESTDIR=""
IS_UPDATE=0
IS_ROLLBACK=0
FORCE=0
DRY_RUN=0
NON_INTERACTIVE=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --prefix)
      PREFIX="$2"
      shift 2
      ;;
    --destdir)
      DESTDIR="$2"
      shift 2
      ;;
    --update)
      IS_UPDATE=1
      shift
      ;;
    --rollback)
      IS_ROLLBACK=1
      shift
      ;;
    --force)
      FORCE=1
      shift
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --non-interactive|-y)
      NON_INTERACTIVE=1
      shift
      ;;
    -h|--help)
      sed -n '2,17p' "$0" | sed 's/^# \?//'
      exit 0
      ;;
    *)
      echo "error: unknown argument: $1" >&2
      echo "Run '$0 --help' for usage." >&2
      exit 2
      ;;
  esac
done

if [[ "$IS_UPDATE" -eq 1 && "$IS_ROLLBACK" -eq 1 ]]; then
  echo "error: cannot specify both --update and --rollback." >&2
  exit 2
fi

# Expand leading tilde in PREFIX if present
PREFIX="${PREFIX/#\~/$HOME}"

# Validate prefix
if [[ -z "$PREFIX" || "$PREFIX" == "/" ]]; then
  echo "error: invalid installation prefix: '$PREFIX'" >&2
  exit 1
fi

TARGET_ROOT="${DESTDIR}${PREFIX}"
TARGET_BIN="${TARGET_ROOT}/bin"
TARGET_SHARE="${TARGET_ROOT}/share"
TARGET_APPS="${TARGET_SHARE}/applications"
TARGET_ICONS="${TARGET_SHARE}/icons"
TARGET_MIME="${TARGET_SHARE}/mime"
TARGET_METAINFO="${TARGET_SHARE}/metainfo"
TARGET_DOC="${TARGET_SHARE}/doc/cadcraft"
TARGET_AXIALCAD="${TARGET_SHARE}/axialcad"
TARGET_VERSIONS="${TARGET_AXIALCAD}/versions"
LOCK_FILE="${TARGET_AXIALCAD}/.install.lock"
TARGET_LEGACY_CADCRAFT="${TARGET_SHARE}/cadcraft"
LEGACY_LOCK_FILE="${TARGET_LEGACY_CADCRAFT}/.install.lock"

# Prevent installing into package source directory
if [[ -n "$SRC_DIR" ]]; then
  RESOLVED_PREFIX="$(mkdir -p "$PREFIX" 2>/dev/null && cd "$PREFIX" && pwd || echo "$PREFIX")"
  if [[ "$RESOLVED_PREFIX" == "$SRC_DIR" ]]; then
    echo "error: installation prefix cannot be the package source directory ($SRC_DIR)." >&2
    exit 1
  fi
  if [[ -d "$SRC_DIR/.git" && "$RESOLVED_PREFIX" == "$(cd "$SRC_DIR" && pwd)" ]]; then
    echo "error: cannot install directly into the git repository." >&2
    exit 1
  fi
fi

# -----------------------------------------------------------------------------
# System Protection Tools Check: Exige herramientas reales para integridad y procesos
# -----------------------------------------------------------------------------
if ! command -v flock >/dev/null 2>&1; then
  echo "error: required system tool 'flock' is not available in PATH." >&2
  echo "flock is mandatory to prevent concurrent modifications and race conditions." >&2
  exit 1
fi

if ! command -v sha256sum >/dev/null 2>&1 && ! command -v shasum >/dev/null 2>&1; then
  echo "error: required SHA-256 utility not found (neither 'sha256sum' nor 'shasum' is in PATH)." >&2
  echo "A verified SHA-256 tool is required for security and integrity validation." >&2
  exit 1
fi

if ! command -v pgrep >/dev/null 2>&1 || ! command -v readlink >/dev/null 2>&1; then
  echo "error: required system tools ('pgrep' and 'readlink') are not available for process protection." >&2
  exit 1
fi

# -----------------------------------------------------------------------------
# Path and Parent Directory Verification: Reject unexpected symlinks in parents
# -----------------------------------------------------------------------------
CANON_ROOT="$(mkdir -p "$TARGET_ROOT" 2>/dev/null && cd "$TARGET_ROOT" && pwd || echo "$TARGET_ROOT")"

verify_parent_boundaries() {
  local dir="$1"
  if [[ -L "$dir" ]]; then
    local canon_link
    canon_link="$(readlink -f "$dir" 2>/dev/null || true)"
    if [[ "$canon_link" != "$CANON_ROOT" && "$canon_link" != "$CANON_ROOT/"* ]]; then
      echo "error: managed directory '$dir' is an unexpected symlink pointing outside installation prefix: $canon_link" >&2
      exit 1
    fi
  fi
}

verify_parent_boundaries "$TARGET_BIN"
verify_parent_boundaries "$TARGET_SHARE"
verify_parent_boundaries "$TARGET_AXIALCAD"
verify_parent_boundaries "$TARGET_VERSIONS"
if [[ -e "$TARGET_LEGACY_CADCRAFT" || -L "$TARGET_LEGACY_CADCRAFT" ]]; then
  verify_parent_boundaries "$TARGET_LEGACY_CADCRAFT"
fi

# -----------------------------------------------------------------------------
# Locking: Prevent concurrent install / update / rollback operations
# -----------------------------------------------------------------------------
LOCK_FD=200
LEGACY_LOCK_FD=201
LOCK_ACQUIRED=0
LEGACY_LOCK_ACQUIRED=0

acquire_lock() {
  if [[ "$DRY_RUN" -eq 1 ]]; then
    return 0
  fi
  if [[ -d "$TARGET_AXIALCAD" ]]; then
    TARGET_AXIALCAD_PREEXISTED=1
  else
    TARGET_AXIALCAD_PREEXISTED=0
  fi
  mkdir -p "$TARGET_AXIALCAD"
  eval "exec ${LOCK_FD}>\"\$LOCK_FILE\""
  if ! flock -n "$LOCK_FD"; then
    echo "error: another axialCAD installation or rollback operation is currently running in $TARGET_ROOT." >&2
    exit 1
  fi
  LOCK_ACQUIRED=1

  if [[ -d "$TARGET_LEGACY_CADCRAFT" ]]; then
    eval "exec ${LEGACY_LOCK_FD}>\"\$LEGACY_LOCK_FILE\""
    if ! flock -n "$LEGACY_LOCK_FD"; then
      echo "error: another operation is currently running in legacy $TARGET_LEGACY_CADCRAFT." >&2
      exit 1
    fi
    LEGACY_LOCK_ACQUIRED=1
  fi
}

release_lock() {
  if [[ "$LEGACY_LOCK_ACQUIRED" -eq 1 ]]; then
    flock -u "$LEGACY_LOCK_FD" 2>/dev/null || true
    eval "exec ${LEGACY_LOCK_FD}>&-" 2>/dev/null || true
    LEGACY_LOCK_ACQUIRED=0
  fi
  if [[ "$LOCK_ACQUIRED" -eq 1 ]]; then
    flock -u "$LOCK_FD" 2>/dev/null || true
    eval "exec ${LOCK_FD}>&-" 2>/dev/null || true
    LOCK_ACQUIRED=0
  fi
}

# -----------------------------------------------------------------------------
# Process inspection: check axialcad, axialcad-cli, cadcraft and cadcraft-cli
# -----------------------------------------------------------------------------
check_cadcraft_running() {
  if [[ "$DRY_RUN" -eq 1 ]]; then
    return 0
  fi

  local pids_axial=""
  local pids_axial_cli=""
  local pids_cadcraft=""
  local pids_cli=""
  pids_axial="$(pgrep -x axialcad 2>/dev/null || true)"
  pids_axial_cli="$(pgrep -x axialcad-cli 2>/dev/null || true)"
  pids_cadcraft="$(pgrep -x cadcraft 2>/dev/null || true)"
  pids_cli="$(pgrep -x cadcraft-cli 2>/dev/null || true)"
  local running_pids=""
  running_pids="$(echo "$pids_axial $pids_axial_cli $pids_cadcraft $pids_cli" | tr ' ' '\n' | grep -v '^$' | sort -u || true)"

  [[ -z "$running_pids" ]] && return 0

  local canon_axial_bin=""
  [[ -e "${TARGET_BIN}/axialcad" ]] && canon_axial_bin="$(readlink -f "${TARGET_BIN}/axialcad" 2>/dev/null || true)"
  local canon_axial_cli=""
  [[ -e "${TARGET_BIN}/axialcad-cli" ]] && canon_axial_cli="$(readlink -f "${TARGET_BIN}/axialcad-cli" 2>/dev/null || true)"
  local canon_target_bin=""
  [[ -e "${TARGET_BIN}/cadcraft" ]] && canon_target_bin="$(readlink -f "${TARGET_BIN}/cadcraft" 2>/dev/null || true)"
  local canon_target_cli=""
  [[ -e "${TARGET_BIN}/cadcraft-cli" ]] && canon_target_cli="$(readlink -f "${TARGET_BIN}/cadcraft-cli" 2>/dev/null || true)"

  local canon_axial_share=""
  [[ -d "$TARGET_AXIALCAD" ]] && canon_axial_share="$(readlink -f "$TARGET_AXIALCAD" 2>/dev/null || true)"
  local canon_cadcraft_share=""
  [[ -d "$TARGET_LEGACY_CADCRAFT" ]] && canon_cadcraft_share="$(readlink -f "$TARGET_LEGACY_CADCRAFT" 2>/dev/null || true)"

  local matched_pids=()
  for pid in $running_pids; do
    if [[ -e "/proc/$pid/exe" ]]; then
      local exe_path
      exe_path="$(readlink -f "/proc/$pid/exe" 2>/dev/null || true)"
      local is_match=0

      if [[ -n "$canon_axial_bin" && "$exe_path" == "$canon_axial_bin" ]]; then
        is_match=1
      elif [[ -n "$canon_axial_cli" && "$exe_path" == "$canon_axial_cli" ]]; then
        is_match=1
      elif [[ -n "$canon_target_bin" && "$exe_path" == "$canon_target_bin" ]]; then
        is_match=1
      elif [[ -n "$canon_target_cli" && "$exe_path" == "$canon_target_cli" ]]; then
        is_match=1
      elif [[ -n "$canon_axial_share" && "$exe_path" == "${canon_axial_share}/"* ]]; then
        is_match=1
      elif [[ -n "$canon_cadcraft_share" && "$exe_path" == "${canon_cadcraft_share}/"* ]]; then
        is_match=1
      elif [[ "$exe_path" == "${TARGET_ROOT}/"* && ( "$exe_path" == */axialcad || "$exe_path" == */axialcad-cli || "$exe_path" == */cadcraft || "$exe_path" == */cadcraft-cli ) ]]; then
        is_match=1
      fi

      if [[ "$is_match" -eq 1 ]]; then
        matched_pids+=("$pid ($exe_path)")
      fi
    fi
  done

  if [[ ${#matched_pids[@]} -gt 0 ]]; then
    echo "error: axialCAD processes are currently running from target installation:" >&2
    for m in "${matched_pids[@]}"; do
      echo "  - PID $m" >&2
    done
    echo "Please save your drawings and close axialCAD before installing, updating, or rolling back." >&2
    echo "For safety and data integrity, process bypass is not permitted." >&2
    exit 1
  fi
}

# -----------------------------------------------------------------------------
# Metadata Parser: Strict validation for packages, explicit legacy migration parser
# -----------------------------------------------------------------------------
PARSED_VERSION=""
PARSED_SHA=""
PARSED_DATE=""
PARSED_ARCH=""

parse_package_version_env() {
  local env_file="$1"

  PARSED_VERSION=""
  PARSED_SHA=""
  PARSED_DATE=""
  PARSED_ARCH=""

  if [[ ! -f "$env_file" ]]; then
    echo "error: metadata file not found: $env_file" >&2
    exit 1
  fi

  local seen_version=0
  local seen_sha=0
  local seen_date=0
  local seen_arch=0

  while IFS='=' read -r key val || [[ -n "$key" ]]; do
    key="$(echo "$key" | tr -d '[:space:]')"
    [[ -z "$key" || "$key" =~ ^# ]] && continue
    if [[ ! "$key" =~ ^[A-Za-z0-9_]+$ ]]; then
      echo "error: invalid metadata key '$key' in $env_file" >&2
      exit 1
    fi

    val="${val#\"}"
    val="${val%\"}"
    val="${val#\'}"
    val="${val%\'}"

    case "$key" in
      CADCRAFT_VERSION)
        if [[ "$seen_version" -eq 1 ]]; then
          echo "error: duplicate CADCRAFT_VERSION key in $env_file" >&2
          exit 1
        fi
        seen_version=1
        if [[ ! "$val" =~ ^[0-9]+(\.[0-9]+)+(-[A-Za-z0-9._+-]+)?$ ]]; then
          echo "error: invalid CADCRAFT_VERSION format in $env_file: '$val'" >&2
          exit 1
        fi
        PARSED_VERSION="$val"
        ;;
      CADCRAFT_BUILD_SHA)
        if [[ "$seen_sha" -eq 1 ]]; then
          echo "error: duplicate CADCRAFT_BUILD_SHA key in $env_file" >&2
          exit 1
        fi
        seen_sha=1
        if [[ ! "$val" =~ ^[0-9a-fA-F]{40}$ ]]; then
          echo "error: CADCRAFT_BUILD_SHA in $env_file must be a 40-character hexadecimal SHA (got '$val')" >&2
          exit 1
        fi
        PARSED_SHA="$val"
        ;;
      CADCRAFT_BUILD_DATE)
        if [[ "$seen_date" -eq 1 ]]; then
          echo "error: duplicate CADCRAFT_BUILD_DATE key in $env_file" >&2
          exit 1
        fi
        seen_date=1
        if [[ ! "$val" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}(T[0-9]{2}:[0-9]{2}:[0-9]{2}Z?)?$ ]]; then
          echo "error: invalid CADCRAFT_BUILD_DATE format in $env_file: '$val'" >&2
          exit 1
        fi
        PARSED_DATE="$val"
        ;;
      CADCRAFT_ARCH)
        if [[ "$seen_arch" -eq 1 ]]; then
          echo "error: duplicate CADCRAFT_ARCH key in $env_file" >&2
          exit 1
        fi
        seen_arch=1
        if [[ ! "$val" =~ ^[A-Za-z0-9_-]+$ ]]; then
          echo "error: invalid CADCRAFT_ARCH in $env_file: '$val'" >&2
          exit 1
        fi
        PARSED_ARCH="$val"
        ;;
      *)
        echo "error: unrecognized metadata key '$key' in $env_file" >&2
        exit 1
        ;;
    esac
  done < "$env_file"

  # All 4 metadata keys are mandatory in new packages
  if [[ "$seen_version" -eq 0 || -z "$PARSED_VERSION" ]]; then
    echo "error: missing required metadata 'CADCRAFT_VERSION' in $env_file" >&2
    exit 1
  fi
  if [[ "$seen_sha" -eq 0 || -z "$PARSED_SHA" ]]; then
    echo "error: missing required metadata 'CADCRAFT_BUILD_SHA' in $env_file" >&2
    exit 1
  fi
  if [[ "$seen_date" -eq 0 || -z "$PARSED_DATE" ]]; then
    echo "error: missing required metadata 'CADCRAFT_BUILD_DATE' in $env_file" >&2
    exit 1
  fi
  if [[ "$seen_arch" -eq 0 || -z "$PARSED_ARCH" ]]; then
    echo "error: missing required metadata 'CADCRAFT_ARCH' in $env_file" >&2
    exit 1
  fi
}

# Explicit parser for legacy pre-versioned metadata only
parse_legacy_version_env() {
  local env_file="$1"
  PARSED_VERSION="legacy"
  PARSED_SHA="unknown"
  PARSED_DATE=""
  PARSED_ARCH=""

  [[ -f "$env_file" ]] || return 0

  while IFS='=' read -r key val || [[ -n "$key" ]]; do
    key="$(echo "$key" | tr -d '[:space:]')"
    [[ -z "$key" || "$key" =~ ^# ]] && continue
    val="${val#\"}"
    val="${val%\"}"
    val="${val#\'}"
    val="${val%\'}"
    case "$key" in
      CADCRAFT_VERSION) [[ -n "$val" ]] && PARSED_VERSION="$val" ;;
      CADCRAFT_BUILD_SHA) [[ -n "$val" ]] && PARSED_SHA="$val" ;;
      CADCRAFT_BUILD_DATE) PARSED_DATE="$val" ;;
      CADCRAFT_ARCH) PARSED_ARCH="$val" ;;
    esac
  done < "$env_file"
}

# Real SHA-256 tool requirement (no fallback to size or mtime)
compute_sha256() {
  local file="$1"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$file" | cut -d' ' -f1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$file" | cut -d' ' -f1
  else
    echo "error: SHA-256 utility not found (neither 'sha256sum' nor 'shasum' is available in PATH)." >&2
    echo "A verified SHA-256 tool is required for security and integrity validation." >&2
    exit 1
  fi
}

# Run command with timeout
run_with_timeout() {
  local sec="$1"
  shift
  if command -v timeout >/dev/null 2>&1; then
    timeout "$sec" "$@"
  else
    "$@" &
    local cmd_pid=$!
    ( sleep "$sec" && kill -9 "$cmd_pid" 2>/dev/null ) &
    local watcher_pid=$!
    local ret=0
    wait "$cmd_pid" 2>/dev/null || ret=$?
    kill "$watcher_pid" 2>/dev/null || true
    wait "$watcher_pid" 2>/dev/null || true
    return "$ret"
  fi
}

# Refresh desktop, MIME, and icon databases
refresh_desktop_databases() {
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q "$TARGET_APPS" 2>/dev/null || true
  fi
  if command -v update-mime-database >/dev/null 2>&1; then
    update-mime-database "$TARGET_MIME" 2>/dev/null || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f "$TARGET_ICONS/hicolor" 2>/dev/null || true
  fi
}

# -----------------------------------------------------------------------------
# Transaction Recovery Manager: Captures state before mutations
# -----------------------------------------------------------------------------
RECOVERY_DIR="${TARGET_AXIALCAD}/.recovery.$$"
TRANSACTION_COMMITTED=0
NEW_BUILD_DIR_CREATED=0
STAGE_DIR=""
TARGET_BUILD_DIR=""
MIGRATED_LEGACY_DIR=""

record_created_file() {
  local rel="$1"
  [[ -d "$RECOVERY_DIR" ]] || return 0
  # If it existed before this operation, do not record it as created
  if [[ -f "$RECOVERY_DIR/existed_files.txt" ]] && grep -Fxq "$rel" "$RECOVERY_DIR/existed_files.txt" 2>/dev/null; then
    return 0
  fi
  # Record it as created by this operation so recovery removes it
  if [[ ! -f "$RECOVERY_DIR/created_files.txt" ]] || ! grep -Fxq "$rel" "$RECOVERY_DIR/created_files.txt" 2>/dev/null; then
    echo "$rel" >> "$RECOVERY_DIR/created_files.txt"
  fi
}

recover_transaction() {
  local orig_exit_code=$?
  if [[ "$TRANSACTION_COMMITTED" -eq 1 ]]; then
    rm -rf "$RECOVERY_DIR" 2>/dev/null || true
    [[ -n "$STAGE_DIR" ]] && rm -rf "$STAGE_DIR" 2>/dev/null || true
    release_lock
    return 0
  fi
  # A dry run changes nothing, so there is nothing to recover or to report.
  if [[ "$DRY_RUN" -eq 1 ]]; then
    release_lock
    return 0
  fi

  echo "" >&2
  echo "error: operation did not complete successfully (exit code $orig_exit_code). Initiating rollback recovery..." >&2

  local recovery_failed=0

  # Clean up staging directory
  [[ -n "$STAGE_DIR" ]] && rm -rf "$STAGE_DIR" 2>/dev/null || true

  # If a new build directory was created in this run, remove it
  if [[ "$NEW_BUILD_DIR_CREATED" -eq 1 && -n "$TARGET_BUILD_DIR" && -d "$TARGET_BUILD_DIR" ]]; then
    if ! rm -rf "$TARGET_BUILD_DIR"; then
      recovery_failed=1
    fi
  fi

  # If a legacy migration directory was created in this run, remove it to leave flat install intact
  if [[ -n "$MIGRATED_LEGACY_DIR" && -d "$MIGRATED_LEGACY_DIR" ]]; then
    if ! rm -rf "$MIGRATED_LEGACY_DIR"; then
      recovery_failed=1
    fi
  fi

  # If versions directory is empty, remove it so flat installs don't retain an empty versions/ folder
  if [[ -d "${TARGET_AXIALCAD}/versions" ]]; then
    rmdir "${TARGET_AXIALCAD}/versions" 2>/dev/null || true
  fi

  # Remove any newly created outside files that did not exist before operation
  if [[ -f "$RECOVERY_DIR/created_files.txt" ]]; then
    while IFS= read -r c_file || [[ -n "$c_file" ]]; do
      [[ -z "$c_file" ]] && continue
      if [[ -e "$TARGET_ROOT/$c_file" || -L "$TARGET_ROOT/$c_file" ]]; then
        if ! rm -f "$TARGET_ROOT/$c_file"; then
          recovery_failed=1
        fi
      fi
    done < "$RECOVERY_DIR/created_files.txt"
  fi

  # Restore current symlink
  if [[ -f "$RECOVERY_DIR/current.target" ]]; then
    local orig_curr
    orig_curr="$(cat "$RECOVERY_DIR/current.target")"
    if [[ -n "$orig_curr" ]]; then
      local curr_tmp="${TARGET_AXIALCAD}/current.tmp.$$"
      if ! ln -s "$orig_curr" "$curr_tmp" || ! mv -Tf "$curr_tmp" "${TARGET_AXIALCAD}/current"; then
        rm -f "$curr_tmp" 2>/dev/null || true
        recovery_failed=1
      fi
    else
      if [[ -e "${TARGET_AXIALCAD}/current" || -L "${TARGET_AXIALCAD}/current" ]]; then
        if ! rm -f "${TARGET_AXIALCAD}/current"; then
          recovery_failed=1
        fi
      fi
    fi
  fi

  # Restore previous symlink
  if [[ -f "$RECOVERY_DIR/previous.target" ]]; then
    local orig_prev
    orig_prev="$(cat "$RECOVERY_DIR/previous.target")"
    if [[ -n "$orig_prev" ]]; then
      local prev_tmp="${TARGET_AXIALCAD}/previous.tmp.$$"
      if ! ln -s "$orig_prev" "$prev_tmp" || ! mv -Tf "$prev_tmp" "${TARGET_AXIALCAD}/previous"; then
        rm -f "$prev_tmp" 2>/dev/null || true
        recovery_failed=1
      fi
    else
      if [[ -e "${TARGET_AXIALCAD}/previous" || -L "${TARGET_AXIALCAD}/previous" ]]; then
        if ! rm -f "${TARGET_AXIALCAD}/previous"; then
          recovery_failed=1
        fi
      fi
    fi
  fi

  # Restore entry binaries in TARGET_BIN safely distinguishing absent, symlink, and regular
  restore_entry_binary() {
    local name="$1"
    local bin_dest="${TARGET_BIN}/${name}"
    local type_file="$RECOVERY_DIR/bin_${name}.type"

    [[ -f "$type_file" ]] || return 0
    local bin_type
    bin_type="$(cat "$type_file")"

    case "$bin_type" in
      absent)
        if [[ -e "$bin_dest" || -L "$bin_dest" ]]; then
          if ! rm -f "$bin_dest"; then
            recovery_failed=1
          fi
        fi
        ;;
      symlink)
        local target
        target="$(cat "$RECOVERY_DIR/bin_${name}.val" 2>/dev/null || true)"
        if [[ -n "$target" ]]; then
          local tmp_link="${TARGET_BIN}/${name}.tmp.$$"
          if ! ln -s "$target" "$tmp_link" || ! mv -Tf "$tmp_link" "$bin_dest"; then
            rm -f "$tmp_link" 2>/dev/null || true
            recovery_failed=1
          fi
        else
          if [[ -e "$bin_dest" || -L "$bin_dest" ]]; then
            if ! rm -f "$bin_dest"; then
              recovery_failed=1
            fi
          fi
        fi
        ;;
      regular)
        local backup_file="$RECOVERY_DIR/bin_${name}.file"
        local tmp_file="${TARGET_BIN}/${name}.tmp.$$"
        # Copy to adjacent temporary file preserving original content and permissions, then atomic replace
        if [[ "${CADCRAFT_TEST_MOCK_CP_FAIL:-0}" -eq 1 ]] || ! cp -p "$backup_file" "$tmp_file" || ! mv -Tf "$tmp_file" "$bin_dest"; then
          rm -f "$tmp_file" 2>/dev/null || true
          recovery_failed=1
        fi
        ;;
    esac
  }

  restore_entry_binary "axialcad"
  restore_entry_binary "axialcad-cli"
  restore_entry_binary "cadcraft"
  restore_entry_binary "cadcraft-cli"

  # Restore backed up shared files without pipeline subshell and propagating errors
  if [[ -d "$RECOVERY_DIR/files" ]]; then
    while IFS= read -r f_rel || [[ -n "$f_rel" ]]; do
      [[ -z "$f_rel" ]] && continue
      f_clean="${f_rel#./}"
      local dest_dir
      dest_dir="$(dirname "$TARGET_ROOT/$f_clean")"
      if ! mkdir -p "$dest_dir"; then
        recovery_failed=1
        continue
      fi
      if [[ "${CADCRAFT_TEST_MOCK_CP_FAIL:-0}" -eq 1 ]] || ! cp -p "$RECOVERY_DIR/files/$f_clean" "$TARGET_ROOT/$f_clean"; then
        recovery_failed=1
      fi
    done < <(cd "$RECOVERY_DIR/files" && find . -type f)
  fi

  # Prune empty directories created during failed operation
  if [[ -d "$TARGET_DOC" ]]; then
    rmdir "$TARGET_DOC" 2>/dev/null || true
  fi
  if [[ -d "${TARGET_ROOT}/share/icons/hicolor" ]]; then
    find "${TARGET_ROOT}/share/icons/hicolor" -depth -type d -empty -delete 2>/dev/null || true
  fi
  if [[ -d "${TARGET_AXIALCAD}/versions" ]]; then
    rmdir "${TARGET_AXIALCAD}/versions" 2>/dev/null || true
  fi
  if [[ -d "$TARGET_AXIALCAD" ]]; then
    rmdir "$TARGET_AXIALCAD" 2>/dev/null || true
  fi

  if [[ "$recovery_failed" -eq 0 ]]; then
    echo "Recovery completed: system restored cleanly to pre-operation state." >&2
    rm -rf "$RECOVERY_DIR" 2>/dev/null || true
  else
    echo "FATAL: recovery encountered errors! Backup state preserved in: $RECOVERY_DIR" >&2
    echo "Warning: target installation may be in an incomplete recovery state." >&2
  fi

  release_lock

  if [[ "${TARGET_AXIALCAD_PREEXISTED:-1}" -eq 0 && "$recovery_failed" -eq 0 ]]; then
    rm -f "$LOCK_FILE" 2>/dev/null || true
    rmdir "${TARGET_AXIALCAD}/versions" 2>/dev/null || true
    rmdir "$TARGET_AXIALCAD" 2>/dev/null || true
  fi

  if [[ "$recovery_failed" -ne 0 ]]; then
    exit 1
  elif [[ "$orig_exit_code" -ne 0 ]]; then
    exit "$orig_exit_code"
  fi
}
trap recover_transaction EXIT

snapshot_state_for_recovery() {
  mkdir -p "$RECOVERY_DIR/files"
  touch "$RECOVERY_DIR/existed_files.txt"
  touch "$RECOVERY_DIR/created_files.txt"

  # Record current/previous symlink targets
  if [[ -L "${TARGET_AXIALCAD}/current" ]]; then
    readlink "${TARGET_AXIALCAD}/current" > "$RECOVERY_DIR/current.target"
    echo "share/axialcad/current" >> "$RECOVERY_DIR/existed_files.txt"
  else
    touch "$RECOVERY_DIR/current.target"
  fi

  if [[ -L "${TARGET_AXIALCAD}/previous" ]]; then
    readlink "${TARGET_AXIALCAD}/previous" > "$RECOVERY_DIR/previous.target"
    echo "share/axialcad/previous" >> "$RECOVERY_DIR/existed_files.txt"
  else
    touch "$RECOVERY_DIR/previous.target"
  fi

  # Record TARGET_BIN entry points with explicit state: "absent", "symlink", or "regular"
  for b_name in "axialcad" "axialcad-cli" "cadcraft" "cadcraft-cli"; do
    local b_path="${TARGET_BIN}/${b_name}"
    if [[ -L "$b_path" ]]; then
      echo "symlink" > "$RECOVERY_DIR/bin_${b_name}.type"
      readlink "$b_path" > "$RECOVERY_DIR/bin_${b_name}.val"
      echo "bin/${b_name}" >> "$RECOVERY_DIR/existed_files.txt"
    elif [[ -f "$b_path" ]]; then
      echo "regular" > "$RECOVERY_DIR/bin_${b_name}.type"
      cp -p "$b_path" "$RECOVERY_DIR/bin_${b_name}.file"
      echo "bin/${b_name}" >> "$RECOVERY_DIR/existed_files.txt"
    else
      echo "absent" > "$RECOVERY_DIR/bin_${b_name}.type"
    fi
  done

  # Backup metadata, manifest, desktop and mime files if existing
  for cand in \
    "share/applications/ai.storyteller.cadcraft.desktop" \
    "share/mime/packages/ai.storyteller.cadcraft.xml" \
    "share/metainfo/ai.storyteller.cadcraft.metainfo.xml" \
    "share/axialcad/version.env" \
    "share/axialcad/install-manifest.txt" \
    "share/axialcad/uninstall.sh" \
    "share/axialcad/install.sh" \
    "share/cadcraft/version.env" \
    "share/cadcraft/install-manifest.txt" \
    "share/cadcraft/uninstall.sh" \
    "share/cadcraft/install.sh"
  do
    if [[ -f "$TARGET_ROOT/$cand" ]]; then
      mkdir -p "$(dirname "$RECOVERY_DIR/files/$cand")"
      cp -p "$TARGET_ROOT/$cand" "$RECOVERY_DIR/files/$cand"
      echo "$cand" >> "$RECOVERY_DIR/existed_files.txt"
    fi
  done

  # Backup icons if present in source package and installed target
  if [[ -n "$SRC_DIR" && -d "$SRC_DIR/share/icons/hicolor" ]]; then
    while read -r icon_rel; do
      if [[ -f "$TARGET_ROOT/$icon_rel" ]]; then
        mkdir -p "$(dirname "$RECOVERY_DIR/files/$icon_rel")"
        cp -p "$TARGET_ROOT/$icon_rel" "$RECOVERY_DIR/files/$icon_rel"
        echo "$icon_rel" >> "$RECOVERY_DIR/existed_files.txt"
      fi
    done < <(cd "$SRC_DIR" && find share/icons/hicolor -type f 2>/dev/null || true)
  fi

  # Backup doc if present in source package and installed target
  if [[ -n "$SRC_DIR" && -d "$SRC_DIR/share/doc/cadcraft" ]]; then
    while read -r doc_rel; do
      if [[ -f "$TARGET_ROOT/$doc_rel" ]]; then
        mkdir -p "$(dirname "$RECOVERY_DIR/files/$doc_rel")"
        cp -p "$TARGET_ROOT/$doc_rel" "$RECOVERY_DIR/files/$doc_rel"
        echo "$doc_rel" >> "$RECOVERY_DIR/existed_files.txt"
      fi
    done < <(cd "$SRC_DIR" && find share/doc/cadcraft -type f 2>/dev/null || true)
  fi
}

# -----------------------------------------------------------------------------
# Mode: Explicit Rollback
# -----------------------------------------------------------------------------
if [[ "$IS_ROLLBACK" -eq 1 ]]; then
  acquire_lock
  check_cadcraft_running

  if [[ -L "${TARGET_AXIALCAD}/previous" ]]; then
    PREV_SYMLINK="${TARGET_AXIALCAD}/previous"
    CURR_SYMLINK="${TARGET_AXIALCAD}/current"
    MANAGED_BASE="${TARGET_AXIALCAD}"
  elif [[ -L "${TARGET_LEGACY_CADCRAFT}/previous" ]]; then
    PREV_SYMLINK="${TARGET_LEGACY_CADCRAFT}/previous"
    CURR_SYMLINK="${TARGET_LEGACY_CADCRAFT}/current"
    MANAGED_BASE="${TARGET_LEGACY_CADCRAFT}"
  else
    PREV_SYMLINK="${TARGET_AXIALCAD}/previous"
    CURR_SYMLINK="${TARGET_AXIALCAD}/current"
    MANAGED_BASE="${TARGET_AXIALCAD}"
  fi

  if [[ ! -L "$PREV_SYMLINK" ]]; then
    echo "error: no previous version symlink found at $PREV_SYMLINK to roll back to." >&2
    exit 1
  fi

  PREV_TARGET="$(readlink "$PREV_SYMLINK" 2>/dev/null || true)"
  if [[ -z "$PREV_TARGET" ]]; then
    echo "error: previous version symlink is empty." >&2
    exit 1
  fi

  if [[ "$PREV_TARGET" == /* ]]; then
    PREV_DIR="$PREV_TARGET"
  else
    PREV_DIR="${MANAGED_BASE}/${PREV_TARGET}"
  fi

  # Strict containment check: previous must resolve strictly inside versions/
  CANON_PREV="$(readlink -f "$PREV_DIR" 2>/dev/null || true)"
  CANON_VERSIONS="$(mkdir -p "${MANAGED_BASE}/versions" 2>/dev/null && cd "${MANAGED_BASE}/versions" && pwd)"
  if [[ -z "$CANON_PREV" || "$(dirname "$CANON_PREV")" != "$CANON_VERSIONS" ]]; then
    echo "error: previous version symlink target '$PREV_TARGET' resolves outside versions directory: $CANON_PREV" >&2
    exit 1
  fi

  if [[ ! -d "$PREV_DIR" || ( ! -f "$PREV_DIR/bin/axialcad" && ! -f "$PREV_DIR/bin/cadcraft" ) ]]; then
    echo "error: previous version directory '$PREV_DIR' is invalid or missing binary." >&2
    exit 1
  fi

  CURR_TARGET="$(readlink "$CURR_SYMLINK" 2>/dev/null || true)"
  if [[ "$PREV_TARGET" == "$CURR_TARGET" ]]; then
    echo "error: previous version is already the active version ($CURR_TARGET)." >&2
    exit 1
  fi

  parse_legacy_version_env "$PREV_DIR/version.env"
  ROLLBACK_VERSION="$PARSED_VERSION"
  ROLLBACK_SHA="$PARSED_SHA"

  echo "=================================================================="
  echo " axialCAD — Rolling Back Installation"
  echo "=================================================================="
  echo "Current Version:   ${CURR_TARGET:-unknown}"
  echo "Rollback Target:   $PREV_TARGET ($ROLLBACK_VERSION, ${ROLLBACK_SHA:0:10})"
  echo "Destination:       $PREFIX"
  if [[ "$DRY_RUN" -eq 1 ]]; then
    echo "Mode:              DRY RUN (no changes will be made)"
  fi
  echo "=================================================================="

  if [[ "$NON_INTERACTIVE" -eq 0 && "$DRY_RUN" -eq 0 ]]; then
    read -r -p "Roll back to $PREV_TARGET? [y/N] " CONFIRM || CONFIRM="n"
    if [[ ! "$CONFIRM" =~ ^[yY] ]]; then
      echo "Rollback cancelled."
      exit 0
    fi
  fi

  if [[ "$DRY_RUN" -eq 1 ]]; then
    echo "[dry-run] Would point $PREV_SYMLINK to $CURR_TARGET"
    echo "[dry-run] Would point $CURR_SYMLINK to $PREV_TARGET"
    echo "[dry-run] Would point $TARGET_BIN/axialcad and $TARGET_BIN/cadcraft to active version"
    echo "[dry-run] Would update manifest and refresh desktop databases"
    exit 0
  fi

  snapshot_state_for_recovery

  # Step 1: Update 'previous' to point to old current
  if [[ -n "$CURR_TARGET" ]]; then
    PREV_TMP="${MANAGED_BASE}/previous.tmp.$$"
    ln -s "$CURR_TARGET" "$PREV_TMP"
    mv -Tf "$PREV_TMP" "$PREV_SYMLINK"
  fi

  if [[ "${CADCRAFT_TEST_FAIL_DURING_ROLLBACK:-0}" -eq 1 ]]; then
    echo "test injection: simulating failure during rollback" >&2
    exit 96
  fi

  # Step 2: Update 'current' to point to rollback target
  CURR_TMP="${MANAGED_BASE}/current.tmp.$$"
  ln -s "$PREV_TARGET" "$CURR_TMP"
  mv -Tf "$CURR_TMP" "$CURR_SYMLINK"

  # Step 3: Refresh entry binaries in TARGET_BIN
  mkdir -p "$TARGET_BIN"
  target_axial_bin="../share/axialcad/current/bin/axialcad"
  if [[ "$MANAGED_BASE" == "$TARGET_LEGACY_CADCRAFT" ]]; then
    target_axial_bin="../share/cadcraft/current/bin/cadcraft"
  elif [[ ! -f "$PREV_DIR/bin/axialcad" && -f "$PREV_DIR/bin/cadcraft" ]]; then
    target_axial_bin="../share/axialcad/current/bin/cadcraft"
  fi
  BIN_AXIAL_TMP="${TARGET_BIN}/axialcad.tmp.$$"
  ln -s "$target_axial_bin" "$BIN_AXIAL_TMP"
  mv -Tf "$BIN_AXIAL_TMP" "${TARGET_BIN}/axialcad"

  BIN_CAD_TMP="${TARGET_BIN}/cadcraft.tmp.$$"
  ln -s "axialcad" "$BIN_CAD_TMP"
  mv -Tf "$BIN_CAD_TMP" "${TARGET_BIN}/cadcraft"

  if [[ -f "$PREV_DIR/bin/axialcad-cli" || -f "$PREV_DIR/bin/cadcraft-cli" ]]; then
    target_cli_bin="../share/axialcad/current/bin/axialcad-cli"
    if [[ "$MANAGED_BASE" == "$TARGET_LEGACY_CADCRAFT" ]]; then
      target_cli_bin="../share/cadcraft/current/bin/cadcraft-cli"
    elif [[ ! -f "$PREV_DIR/bin/axialcad-cli" && -f "$PREV_DIR/bin/cadcraft-cli" ]]; then
      target_cli_bin="../share/axialcad/current/bin/cadcraft-cli"
    fi
    CLI_AXIAL_TMP="${TARGET_BIN}/axialcad-cli.tmp.$$"
    ln -s "$target_cli_bin" "$CLI_AXIAL_TMP"
    mv -Tf "$CLI_AXIAL_TMP" "${TARGET_BIN}/axialcad-cli"

    CLI_CAD_TMP="${TARGET_BIN}/cadcraft-cli.tmp.$$"
    ln -s "axialcad-cli" "$CLI_CAD_TMP"
    mv -Tf "$CLI_CAD_TMP" "${TARGET_BIN}/cadcraft-cli"
  else
    rm -f "${TARGET_BIN}/axialcad-cli" "${TARGET_BIN}/cadcraft-cli" 2>/dev/null || true
  fi

  # Step 4: Update active version.env
  cp -f "$PREV_DIR/version.env" "${MANAGED_BASE}/version.env" 2>/dev/null || true

  # Step 5: Refresh desktop and mime databases
  refresh_desktop_databases

  TRANSACTION_COMMITTED=1

  echo ""
  echo "Rollback complete!"
  echo "Active version is now: $PREV_TARGET"
  echo ""
  echo "Notice:"
  echo "  - Your personal settings (~/.config/cadcraft) and user drawings were NOT modified."
  echo "  - Important: Rolling back the application binaries does not revert configuration"
  echo "    or drawing schema migrations made by a newer version."
  echo "=================================================================="
  exit 0
fi

# -----------------------------------------------------------------------------
# Mode: Normal Installation / Local Update
# -----------------------------------------------------------------------------
if [[ -z "$SRC_DIR" ]]; then
  echo "error: install.sh must be run from an extracted axialCAD package directory." >&2
  exit 1
fi

if [[ ! -f "$SRC_DIR/bin/axialcad" && ! -f "$SRC_DIR/bin/cadcraft" ]]; then
  echo "error: neither $SRC_DIR/bin/axialcad nor $SRC_DIR/bin/cadcraft found. Invalid package directory." >&2
  exit 1
fi

SRC_MAIN_BIN=""
if [[ -f "$SRC_DIR/bin/axialcad" ]]; then
  SRC_MAIN_BIN="$SRC_DIR/bin/axialcad"
else
  SRC_MAIN_BIN="$SRC_DIR/bin/cadcraft"
fi

SRC_CLI_BIN=""
if [[ -f "$SRC_DIR/bin/axialcad-cli" ]]; then
  SRC_CLI_BIN="$SRC_DIR/bin/axialcad-cli"
elif [[ -f "$SRC_DIR/bin/cadcraft-cli" ]]; then
  SRC_CLI_BIN="$SRC_DIR/bin/cadcraft-cli"
fi

acquire_lock
check_cadcraft_running

# Parse metadata from package with strict 40-character hex SHA requirement
parse_package_version_env "$SRC_DIR/version.env"
PKG_VERSION="$PARSED_VERSION"
PKG_SHA="$PARSED_SHA"
PKG_DATE="$PARSED_DATE"
PKG_ARCH="$PARSED_ARCH"
BUILD_ID="${PKG_VERSION}-${PKG_SHA}"
TARGET_BUILD_DIR="${TARGET_VERSIONS}/${BUILD_ID}"

# -----------------------------------------------------------------------------
# Full Content Verification on Existing Same-Identity Build
# -----------------------------------------------------------------------------
SAME_BUILD_EXISTS=0
ALREADY_ACTIVE=0

if [[ -d "$TARGET_BUILD_DIR" ]]; then
  SAME_BUILD_EXISTS=1

  # Compare main binary
  SRC_BIN_SHA="$(compute_sha256 "$SRC_MAIN_BIN")"
  DEST_BIN_SHA=""
  if [[ -f "$TARGET_BUILD_DIR/bin/axialcad" ]]; then
    DEST_BIN_SHA="$(compute_sha256 "$TARGET_BUILD_DIR/bin/axialcad")"
  elif [[ -f "$TARGET_BUILD_DIR/bin/cadcraft" ]]; then
    DEST_BIN_SHA="$(compute_sha256 "$TARGET_BUILD_DIR/bin/cadcraft")"
  fi

  # Compare CLI if present
  SRC_CLI_SHA=""
  DEST_CLI_SHA=""
  [[ -n "$SRC_CLI_BIN" && -f "$SRC_CLI_BIN" ]] && SRC_CLI_SHA="$(compute_sha256 "$SRC_CLI_BIN")"
  if [[ -f "$TARGET_BUILD_DIR/bin/axialcad-cli" ]]; then
    DEST_CLI_SHA="$(compute_sha256 "$TARGET_BUILD_DIR/bin/axialcad-cli")"
  elif [[ -f "$TARGET_BUILD_DIR/bin/cadcraft-cli" ]]; then
    DEST_CLI_SHA="$(compute_sha256 "$TARGET_BUILD_DIR/bin/cadcraft-cli")"
  fi

  CONTENT_MATCH=1
  [[ "$SRC_BIN_SHA" != "$DEST_BIN_SHA" ]] && CONTENT_MATCH=0
  [[ "$SRC_CLI_SHA" != "$DEST_CLI_SHA" ]] && CONTENT_MATCH=0

  # Verify full build inventory if build-manifest.txt is present
  if [[ "$CONTENT_MATCH" -eq 1 && -f "$TARGET_BUILD_DIR/build-manifest.txt" ]]; then
    while read -r exp_sha rel_path; do
      [[ -z "$rel_path" || "$exp_sha" =~ ^# ]] && continue
      dest_item="$TARGET_BUILD_DIR/$rel_path"
      if [[ ! -f "$dest_item" ]]; then
        CONTENT_MATCH=0
        break
      fi
      cur_sha="$(compute_sha256 "$dest_item")"
      if [[ "$cur_sha" != "$exp_sha" ]]; then
        CONTENT_MATCH=0
        break
      fi
    done < "$TARGET_BUILD_DIR/build-manifest.txt"
  fi

  if [[ "$CONTENT_MATCH" -eq 0 ]]; then
    echo "error: version directory for '$BUILD_ID' already exists with DIFFERENT content!" >&2
    echo "  axialCAD source SHA:        $SRC_BIN_SHA" >&2
    echo "  axialCAD installed SHA:     $DEST_BIN_SHA" >&2
    echo "  axialCAD CLI source SHA:    ${SRC_CLI_SHA:-none}" >&2
    echo "  axialCAD CLI installed SHA: ${DEST_CLI_SHA:-none}" >&2
    echo "Refusing to overwrite existing build with same identity but different content, even with --force." >&2
    exit 1
  else
    if [[ -L "${TARGET_AXIALCAD}/current" && "$(readlink "${TARGET_AXIALCAD}/current")" == "versions/${BUILD_ID}" ]]; then
      ALREADY_ACTIVE=1
    fi
  fi
fi

# Check ambiguous coexistence between share/axialcad and share/cadcraft
if [[ -d "$TARGET_AXIALCAD" && -d "$TARGET_LEGACY_CADCRAFT" ]]; then
  has_axial_install=0
  [[ -L "${TARGET_AXIALCAD}/current" || -f "${TARGET_AXIALCAD}/install-manifest.txt" ]] && has_axial_install=1
  has_legacy_install=0
  [[ -L "${TARGET_LEGACY_CADCRAFT}/current" || -f "${TARGET_LEGACY_CADCRAFT}/install-manifest.txt" ]] && has_legacy_install=1
  if [[ "$has_axial_install" -eq 1 && "$has_legacy_install" -eq 1 ]]; then
    echo "error: ambiguous installation state: both share/axialcad and share/cadcraft contain active installations." >&2
    echo "Aborting to prevent data loss or conflicting version states." >&2
    exit 1
  fi
fi

PREVIOUS_MANAGED_FILES=()
EXISTING_MANIFESTS=()
[[ -f "${TARGET_AXIALCAD}/install-manifest.txt" ]] && EXISTING_MANIFESTS+=("${TARGET_AXIALCAD}/install-manifest.txt")
[[ -f "${TARGET_LEGACY_CADCRAFT}/install-manifest.txt" ]] && EXISTING_MANIFESTS+=("${TARGET_LEGACY_CADCRAFT}/install-manifest.txt")

if [[ ${#EXISTING_MANIFESTS[@]} -gt 0 ]]; then
  IS_UPDATE=1
  for man_file in "${EXISTING_MANIFESTS[@]}"; do
    if [[ -L "$man_file" ]]; then
      manifest_canon="$(readlink -f "$man_file" 2>/dev/null || true)"
      if [[ -z "$manifest_canon" || ( "$manifest_canon" != "$CANON_ROOT" && "$manifest_canon" != "$CANON_ROOT/"* ) ]]; then
        echo "error: $(basename "$man_file") is an unresolvable or escaping symlink: $manifest_canon" >&2
        exit 1
      fi
    fi

    while IFS= read -r line || [[ -n "$line" ]]; do
      line="$(echo "$line" | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//')"
      [[ -z "$line" || "$line" =~ ^# ]] && continue

      if [[ "$line" == /* || "$line" == *".."* ]]; then
        echo "error: $(basename "$man_file") contains uncontained or invalid entry: $line" >&2
        exit 1
      fi

      target_entry="${TARGET_ROOT}/${line}"

      if [[ ! -e "$target_entry" && ! -L "$target_entry" ]]; then
        parent_dir="$(dirname "$target_entry")"
        canon_parent=""
        if [[ -d "$parent_dir" ]]; then
          canon_parent="$(readlink -f "$parent_dir" 2>/dev/null || true)"
        fi
        if [[ -n "$canon_parent" && ( "$canon_parent" == "$CANON_ROOT" || "$canon_parent" == "$CANON_ROOT/"* ) ]]; then
          PREVIOUS_MANAGED_FILES+=("$line")
        else
          echo "error: $(basename "$man_file") entry cannot be verified (parent directory missing, unresolvable or escaping): $line" >&2
          exit 1
        fi
      elif [[ -L "$target_entry" ]]; then
        canon_entry="$(readlink -e "$target_entry" 2>/dev/null || true)"
        if [[ -z "$canon_entry" ]]; then
          echo "error: $(basename "$man_file") entry is an unresolvable or broken symlink: $line" >&2
          exit 1
        elif [[ "$canon_entry" != "$CANON_ROOT" && "$canon_entry" != "$CANON_ROOT/"* ]]; then
          echo "error: $(basename "$man_file") entry resolves outside installation prefix: $line (resolves to: $canon_entry)" >&2
          exit 1
        else
          PREVIOUS_MANAGED_FILES+=("$line")
        fi
      else
        canon_entry="$(readlink -f "$target_entry" 2>/dev/null || true)"
        if [[ -z "$canon_entry" ]]; then
          echo "error: $(basename "$man_file") entry cannot be canonically verified: $line" >&2
          exit 1
        elif [[ "$canon_entry" != "$CANON_ROOT" && "$canon_entry" != "$CANON_ROOT/"* ]]; then
          echo "error: $(basename "$man_file") entry resolves outside installation prefix: $line (resolves to: $canon_entry)" >&2
          exit 1
        else
          PREVIOUS_MANAGED_FILES+=("$line")
        fi
      fi
    done < "$man_file"
  done
fi

if [[ -d "$TARGET_LEGACY_CADCRAFT" && ( -f "$TARGET_LEGACY_CADCRAFT/install-manifest.txt" || -f "$TARGET_LEGACY_CADCRAFT/version.env" ) ]]; then
  if [[ -L "$TARGET_LEGACY_CADCRAFT/current" ]]; then
    PREVIOUS_MANAGED_FILES+=("share/cadcraft/current")
  fi
  if [[ -L "$TARGET_LEGACY_CADCRAFT/previous" ]]; then
    PREVIOUS_MANAGED_FILES+=("share/cadcraft/previous")
  fi
fi

CANDIDATE_OUTSIDE_FILES=(
  "bin/axialcad"
  "bin/cadcraft"
)
if [[ -n "$SRC_CLI_BIN" || -e "$TARGET_BIN/axialcad-cli" || -e "$TARGET_BIN/cadcraft-cli" || -L "$TARGET_BIN/axialcad-cli" || -L "$TARGET_BIN/cadcraft-cli" ]]; then
  CANDIDATE_OUTSIDE_FILES+=("bin/axialcad-cli" "bin/cadcraft-cli")
fi
if [[ -f "$SRC_DIR/share/applications/ai.storyteller.cadcraft.desktop" ]]; then
  CANDIDATE_OUTSIDE_FILES+=("share/applications/ai.storyteller.cadcraft.desktop")
fi
if [[ -d "$SRC_DIR/share/icons/hicolor" ]]; then
  while read -r icon_rel; do
    CANDIDATE_OUTSIDE_FILES+=("$icon_rel")
  done < <(cd "$SRC_DIR" && find share/icons/hicolor -type f)
fi
if [[ -f "$SRC_DIR/share/mime/packages/ai.storyteller.cadcraft.xml" ]]; then
  CANDIDATE_OUTSIDE_FILES+=("share/mime/packages/ai.storyteller.cadcraft.xml")
fi
if [[ -f "$SRC_DIR/share/metainfo/ai.storyteller.cadcraft.metainfo.xml" ]]; then
  CANDIDATE_OUTSIDE_FILES+=("share/metainfo/ai.storyteller.cadcraft.metainfo.xml")
fi
if [[ -d "$SRC_DIR/share/doc/cadcraft" ]]; then
  while read -r doc_rel; do
    CANDIDATE_OUTSIDE_FILES+=("$doc_rel")
  done < <(cd "$SRC_DIR" && find share/doc/cadcraft -type f)
fi
CANDIDATE_OUTSIDE_FILES+=(
  "share/axialcad/uninstall.sh"
  "share/axialcad/install.sh"
  "share/axialcad/version.env"
  "share/axialcad/install-manifest.txt"
  "share/axialcad/current"
  "share/cadcraft/uninstall.sh"
  "share/cadcraft/install.sh"
  "share/cadcraft/version.env"
  "share/cadcraft/install-manifest.txt"
  "share/cadcraft/current"
)

# Unconditional containment check: ANY destination file/symlink resolving outside CANON_ROOT
# or that cannot be resolved (broken link / loop) aborts immediately, EVEN WITH --force
ESCAPING_COLLISIONS=()
UNRESOLVABLE_COLLISIONS=()
for cand in "${CANDIDATE_OUTSIDE_FILES[@]}"; do
  target_path="${TARGET_ROOT}/${cand}"
  if [[ -L "$target_path" ]]; then
    canon_target="$(readlink -e "$target_path" 2>/dev/null || true)"
    if [[ -z "$canon_target" ]]; then
      UNRESOLVABLE_COLLISIONS+=("$cand")
    elif [[ "$canon_target" != "$CANON_ROOT" && "$canon_target" != "$CANON_ROOT/"* ]]; then
      ESCAPING_COLLISIONS+=("$cand (resolves to: $canon_target)")
    fi
  fi
done

if [[ ${#UNRESOLVABLE_COLLISIONS[@]} -gt 0 ]]; then
  echo "error: destination symlink(s) cannot be resolved (broken link or loop):" >&2
  for uc in "${UNRESOLVABLE_COLLISIONS[@]}"; do
    echo "  - $TARGET_ROOT/$uc" >&2
  done
  echo "Refusing to overwrite unresolvable symlinks, even with --force." >&2
  exit 1
fi

if [[ ${#ESCAPING_COLLISIONS[@]} -gt 0 ]]; then
  echo "error: destination symlink(s) resolve outside installation prefix:" >&2
  for ec in "${ESCAPING_COLLISIONS[@]}"; do
    echo "  - $TARGET_ROOT/$ec" >&2
  done
  echo "Refusing to overwrite destinations resolving outside installation prefix, even with --force." >&2
  exit 1
fi

# Public entry points in bin/ (axialcad, cadcraft, axialcad-cli, cadcraft-cli)
# must NEVER be overwritten if they are unmanaged regular files or symlinks, even with --force.
UNMANAGED_PUBLIC_BINS=()
for pub_bin in "bin/axialcad" "bin/cadcraft" "bin/axialcad-cli" "bin/cadcraft-cli"; do
  target_bin_path="${TARGET_ROOT}/${pub_bin}"
  if [[ -e "$target_bin_path" || -L "$target_bin_path" ]]; then
    is_pub_managed=0
    for prev in "${PREVIOUS_MANAGED_FILES[@]}"; do
      if [[ "$prev" == "$pub_bin" ]]; then
        is_pub_managed=1
        break
      fi
    done
    if [[ "$is_pub_managed" -eq 0 ]]; then
      UNMANAGED_PUBLIC_BINS+=("$pub_bin")
    fi
  fi
done

if [[ ${#UNMANAGED_PUBLIC_BINS[@]} -gt 0 ]]; then
  echo "error: unmanaged file or symlink detected at public binary entry point:" >&2
  for upb in "${UNMANAGED_PUBLIC_BINS[@]}"; do
    echo "  - $TARGET_ROOT/$upb" >&2
  done
  echo "Refusing to overwrite unmanaged binary entry points, even with --force." >&2
  exit 1
fi

if [[ "$FORCE" -eq 0 ]]; then
  COLLISIONS=()
  for cand in "${CANDIDATE_OUTSIDE_FILES[@]}"; do
    target_path="${TARGET_ROOT}/${cand}"
    if [[ -e "$target_path" || -L "$target_path" ]]; then
      WAS_MANAGED=0
      for prev in "${PREVIOUS_MANAGED_FILES[@]}"; do
        if [[ "$prev" == "$cand" ]]; then
          WAS_MANAGED=1
          break
        fi
      done

      if [[ "$WAS_MANAGED" -eq 0 ]]; then
        COLLISIONS+=("$cand")
      fi
    fi
  done

  if [[ ${#COLLISIONS[@]} -gt 0 ]]; then
    echo "error: collision detected with unmanaged existing file(s) in $TARGET_ROOT:" >&2
    for c in "${COLLISIONS[@]}"; do
      echo "  - $TARGET_ROOT/$c" >&2
    done
    echo "These files already exist and are not accredited by any existing axialCAD manifest." >&2
    echo "Refusing to overwrite unmanaged files. Use --force to override." >&2
    exit 1
  fi
fi

echo "=================================================================="
if [[ "$IS_UPDATE" -eq 1 ]]; then
  echo " axialCAD — Updating Installation"
else
  echo " axialCAD — User Installation"
fi
echo "=================================================================="
echo "Version:      $PKG_VERSION (${PKG_SHA:0:10})"
echo "Build ID:     $BUILD_ID"
echo "Architecture: $PKG_ARCH"
echo "Build Date:   $PKG_DATE"
echo "Source:       $SRC_DIR"
echo "Destination:  $PREFIX"
if [[ -n "$DESTDIR" ]]; then
  echo "DestDir root: $DESTDIR"
fi
if [[ "$DRY_RUN" -eq 1 ]]; then
  echo "Mode:         DRY RUN (no changes will be made)"
fi
echo "=================================================================="

# User confirmation requested BEFORE any mutations
if [[ "$NON_INTERACTIVE" -eq 0 && "$DRY_RUN" -eq 0 ]]; then
  read -r -p "Proceed with installation? [Y/n] " CONFIRM || CONFIRM="n"
  if [[ "$CONFIRM" =~ ^[nN] ]]; then
    echo "Installation cancelled by user."
    exit 0
  fi
fi

if [[ "$DRY_RUN" -eq 1 ]]; then
  echo "[dry-run] Prevalidation passed. Would stage build $BUILD_ID and update installation."
  exit 0
fi

# Snapshot state for rollback recovery before any mutations
snapshot_state_for_recovery

# -----------------------------------------------------------------------------
# Staging and Mandatory Pre-Activation Smoke Tests
# -----------------------------------------------------------------------------
mkdir -p "$TARGET_VERSIONS"
mkdir -p "$TARGET_BIN"
mkdir -p "$TARGET_APPS"
mkdir -p "$TARGET_ICONS"
mkdir -p "$TARGET_MIME/packages"
mkdir -p "$TARGET_METAINFO"
mkdir -p "$TARGET_DOC"

STAGE_DIR="${TARGET_VERSIONS}/${BUILD_ID}.staging.$$"
rm -rf "$STAGE_DIR"

if [[ "$SAME_BUILD_EXISTS" -eq 0 ]]; then
  mkdir -p "$STAGE_DIR/bin"
  install -m 755 "$SRC_MAIN_BIN" "$STAGE_DIR/bin/axialcad"
  ln -s axialcad "$STAGE_DIR/bin/cadcraft"

  if [[ -n "$SRC_CLI_BIN" && -f "$SRC_CLI_BIN" ]]; then
    install -m 755 "$SRC_CLI_BIN" "$STAGE_DIR/bin/axialcad-cli"
    ln -s axialcad-cli "$STAGE_DIR/bin/cadcraft-cli"
  fi

  # The solid kernel (the OCCT helper and its libraries), which the program looks for next to its
  # own binary: every version keeps the one it was built with.
  if [[ -d "$SRC_DIR/libexec/axialcad" ]]; then
    while read -r kernel_rel; do
      kernel_mode=644
      [[ -x "$SRC_DIR/$kernel_rel" ]] && kernel_mode=755
      install -Dm "$kernel_mode" "$SRC_DIR/$kernel_rel" "$STAGE_DIR/$kernel_rel"
    done < <(cd "$SRC_DIR" && find libexec/axialcad -type f)
  fi

  if [[ -d "$SRC_DIR/share/doc/cadcraft" ]]; then
    mkdir -p "$STAGE_DIR/share/doc/cadcraft"
    (cd "$SRC_DIR" && find share/doc/cadcraft -type f) | while read -r doc_rel; do
      doc_dest="$STAGE_DIR/$doc_rel"
      mkdir -p "$(dirname "$doc_dest")"
      install -m 644 "$SRC_DIR/$doc_rel" "$doc_dest"
    done
  fi

  cat > "$STAGE_DIR/version.env" <<EOF
CADCRAFT_VERSION="$PKG_VERSION"
CADCRAFT_BUILD_SHA="$PKG_SHA"
CADCRAFT_BUILD_DATE="$PKG_DATE"
CADCRAFT_ARCH="$PKG_ARCH"
CADCRAFT_BUILD_ID="$BUILD_ID"
EOF

  # Pre-activation validation
  if [[ ! -s "$STAGE_DIR/bin/axialcad" || ! -x "$STAGE_DIR/bin/axialcad" ]]; then
    echo "error: validation failed: $STAGE_DIR/bin/axialcad is missing, empty, or not executable." >&2
    exit 1
  fi

  # Mandatory smoke tests with timeout before modifying installation
  if ! run_with_timeout 10 "$STAGE_DIR/bin/axialcad" --version >/dev/null 2>&1; then
    echo "error: mandatory smoke test failed: '$STAGE_DIR/bin/axialcad --version' failed or timed out." >&2
    echo "Aborting installation before modifying existing active installation." >&2
    exit 1
  fi

  if [[ -f "$STAGE_DIR/bin/axialcad-cli" ]]; then
    if ! run_with_timeout 10 "$STAGE_DIR/bin/axialcad-cli" --version >/dev/null 2>&1; then
      echo "error: mandatory smoke test failed: '$STAGE_DIR/bin/axialcad-cli --version' failed or timed out." >&2
      echo "Aborting installation before modifying existing active installation." >&2
      exit 1
    fi
  fi

  STAGED_KERNEL="$STAGE_DIR/libexec/axialcad/occt/occt-helper"
  if [[ -f "$STAGED_KERNEL" ]] && ! run_with_timeout 10 "$STAGED_KERNEL" </dev/null >/dev/null 2>&1; then
    echo "error: mandatory smoke test failed: the 3D solid kernel '$STAGED_KERNEL' does not start." >&2
    echo "Aborting installation before modifying existing active installation." >&2
    exit 1
  fi

  # Generate individual build manifest inventory
  {
    echo "# axialCAD build inventory: $BUILD_ID"
    echo "$(compute_sha256 "$STAGE_DIR/bin/axialcad")  bin/axialcad"
    if [[ -f "$STAGE_DIR/bin/axialcad-cli" ]]; then
      echo "$(compute_sha256 "$STAGE_DIR/bin/axialcad-cli")  bin/axialcad-cli"
    fi
    echo "$(compute_sha256 "$STAGE_DIR/version.env")  version.env"
    if [[ -d "$STAGE_DIR/libexec" ]]; then
      while read -r kernel_rel; do
        echo "$(compute_sha256 "$STAGE_DIR/$kernel_rel")  $kernel_rel"
      done < <(cd "$STAGE_DIR" && find libexec -type f)
    fi
    if [[ -d "$STAGE_DIR/share/doc/cadcraft" ]]; then
      while read -r df; do
        echo "$(compute_sha256 "$STAGE_DIR/$df")  $df"
      done < <(cd "$STAGE_DIR" && find share/doc/cadcraft -type f)
    fi
  } > "$STAGE_DIR/build-manifest.txt"

  rm -rf "$TARGET_BUILD_DIR"
  mv -Tf "$STAGE_DIR" "$TARGET_BUILD_DIR"
  NEW_BUILD_DIR_CREATED=1
fi

# -----------------------------------------------------------------------------
# Migration from legacy cadcraft installation (executed AFTER prevalidation)
# -----------------------------------------------------------------------------
if [[ -d "$TARGET_LEGACY_CADCRAFT" && ! -L "${TARGET_AXIALCAD}/current" ]]; then
  echo "Migrating accredited legacy installation from share/cadcraft to share/axialcad..."
  parse_legacy_version_env "${TARGET_LEGACY_CADCRAFT}/version.env"
  LEGACY_VER="${PARSED_VERSION:-legacy}"
  LEGACY_SHA="${PARSED_SHA:-unknown}"
  LEGACY_BUILD_ID="${LEGACY_VER}-${LEGACY_SHA}"
  LEGACY_DIR="${TARGET_VERSIONS}/${LEGACY_BUILD_ID}"
  MIGRATED_LEGACY_DIR="$LEGACY_DIR"

  if [[ "${CADCRAFT_TEST_FAIL_AT_MIGRATION:-0}" -eq 1 ]]; then
    echo "test injection: simulating failure during migration" >&2
    exit 99
  fi

  mkdir -p "${LEGACY_DIR}/bin"

  if [[ -L "${TARGET_LEGACY_CADCRAFT}/current" ]]; then
    # Versioned legacy install: copy active version content into TARGET_VERSIONS
    legacy_curr_target="$(readlink "${TARGET_LEGACY_CADCRAFT}/current" 2>/dev/null || true)"
    if [[ -n "$legacy_curr_target" && -d "${TARGET_LEGACY_CADCRAFT}/${legacy_curr_target}" ]]; then
      cp -a "${TARGET_LEGACY_CADCRAFT}/${legacy_curr_target}/"* "${LEGACY_DIR}/" 2>/dev/null || true
    fi
  fi

  # Also copy accredited legacy flat binaries/docs if present
  for mf in "${PREVIOUS_MANAGED_FILES[@]}"; do
    case "$mf" in
      bin/cadcraft|bin/axialcad)
        if [[ -f "${TARGET_ROOT}/bin/cadcraft" && ! -L "${TARGET_ROOT}/bin/cadcraft" ]]; then
          cp -p "${TARGET_ROOT}/bin/cadcraft" "${LEGACY_DIR}/bin/cadcraft"
          [[ ! -f "${LEGACY_DIR}/bin/axialcad" ]] && cp -p "${TARGET_ROOT}/bin/cadcraft" "${LEGACY_DIR}/bin/axialcad"
        fi
        ;;
      bin/cadcraft-cli|bin/axialcad-cli)
        if [[ -f "${TARGET_ROOT}/bin/cadcraft-cli" && ! -L "${TARGET_ROOT}/bin/cadcraft-cli" ]]; then
          cp -p "${TARGET_ROOT}/bin/cadcraft-cli" "${LEGACY_DIR}/bin/cadcraft-cli"
          [[ ! -f "${LEGACY_DIR}/bin/axialcad-cli" ]] && cp -p "${TARGET_ROOT}/bin/cadcraft-cli" "${LEGACY_DIR}/bin/axialcad-cli"
        fi
        ;;
      share/doc/cadcraft/*)
        doc_rel="${mf#share/doc/cadcraft/}"
        if [[ -f "${TARGET_ROOT}/$mf" ]]; then
          mkdir -p "${LEGACY_DIR}/share/doc/cadcraft/$(dirname "$doc_rel")"
          cp -p "${TARGET_ROOT}/$mf" "${LEGACY_DIR}/share/doc/cadcraft/$doc_rel"
        fi
        ;;
    esac
  done

  if [[ -f "${TARGET_LEGACY_CADCRAFT}/version.env" && ! -f "${LEGACY_DIR}/version.env" ]]; then
    cp -p "${TARGET_LEGACY_CADCRAFT}/version.env" "${LEGACY_DIR}/version.env"
  fi

  # Create build inventory for legacy version
  {
    echo "# axialCAD build inventory: $LEGACY_BUILD_ID"
    [[ -f "${LEGACY_DIR}/bin/axialcad" ]] && echo "$(compute_sha256 "${LEGACY_DIR}/bin/axialcad")  bin/axialcad"
    [[ -f "${LEGACY_DIR}/bin/cadcraft" ]] && echo "$(compute_sha256 "${LEGACY_DIR}/bin/cadcraft")  bin/cadcraft"
    [[ -f "${LEGACY_DIR}/bin/axialcad-cli" ]] && echo "$(compute_sha256 "${LEGACY_DIR}/bin/axialcad-cli")  bin/axialcad-cli"
    [[ -f "${LEGACY_DIR}/bin/cadcraft-cli" ]] && echo "$(compute_sha256 "${LEGACY_DIR}/bin/cadcraft-cli")  bin/cadcraft-cli"
    [[ -f "${LEGACY_DIR}/version.env" ]] && echo "$(compute_sha256 "${LEGACY_DIR}/version.env")  version.env"
  } > "${LEGACY_DIR}/build-manifest.txt"

  # Set initial previous symlink in TARGET_AXIALCAD to legacy build
  record_created_file "share/axialcad/previous"
  MIGRATE_PREV_TMP="${TARGET_AXIALCAD}/previous.tmp.$$"
  ln -s "versions/${LEGACY_BUILD_ID}" "$MIGRATE_PREV_TMP"
  mv -Tf "$MIGRATE_PREV_TMP" "${TARGET_AXIALCAD}/previous"
fi

# -----------------------------------------------------------------------------
# Atomic Activation: Update previous and current symlinks
# -----------------------------------------------------------------------------
OLD_CURRENT=""
if [[ -L "${TARGET_AXIALCAD}/current" ]]; then
  OLD_CURRENT="$(readlink "${TARGET_AXIALCAD}/current" 2>/dev/null || true)"
fi

# Step 1: Update 'previous' symlink if different from target build
if [[ -n "$OLD_CURRENT" && "$OLD_CURRENT" != "versions/${BUILD_ID}" && -d "${TARGET_AXIALCAD}/${OLD_CURRENT}" ]]; then
  record_created_file "share/axialcad/previous"
  PREV_TMP="${TARGET_AXIALCAD}/previous.tmp.$$"
  ln -s "$OLD_CURRENT" "$PREV_TMP"
  mv -Tf "$PREV_TMP" "${TARGET_AXIALCAD}/previous"
fi

if [[ "${CADCRAFT_TEST_FAIL_AFTER_PREVIOUS:-0}" -eq 1 ]]; then
  echo "test injection: simulating failure after previous and before current" >&2
  exit 98
fi

# Step 2: Update 'current' symlink
record_created_file "share/axialcad/current"
CURR_TMP="${TARGET_AXIALCAD}/current.tmp.$$"
ln -s "versions/${BUILD_ID}" "$CURR_TMP"
mv -Tf "$CURR_TMP" "${TARGET_AXIALCAD}/current"

# -----------------------------------------------------------------------------
# Entry Symlinks: Stable pointers in TARGET_BIN
# -----------------------------------------------------------------------------
record_created_file "bin/axialcad"
AXIAL_BIN_TMP="${TARGET_BIN}/axialcad.tmp.$$"
ln -s "../share/axialcad/current/bin/axialcad" "$AXIAL_BIN_TMP"
mv -Tf "$AXIAL_BIN_TMP" "${TARGET_BIN}/axialcad"

record_created_file "bin/cadcraft"
CAD_BIN_TMP="${TARGET_BIN}/cadcraft.tmp.$$"
ln -s "axialcad" "$CAD_BIN_TMP"
mv -Tf "$CAD_BIN_TMP" "${TARGET_BIN}/cadcraft"

if [[ -f "$TARGET_BUILD_DIR/bin/axialcad-cli" || -f "$SRC_DIR/bin/axialcad-cli" || -f "$TARGET_BUILD_DIR/bin/cadcraft-cli" || -f "$SRC_DIR/bin/cadcraft-cli" ]]; then
  record_created_file "bin/axialcad-cli"
  CLI_AXIAL_TMP="${TARGET_BIN}/axialcad-cli.tmp.$$"
  ln -s "../share/axialcad/current/bin/axialcad-cli" "$CLI_AXIAL_TMP"
  mv -Tf "$CLI_AXIAL_TMP" "${TARGET_BIN}/axialcad-cli"

  record_created_file "bin/cadcraft-cli"
  CLI_CAD_TMP="${TARGET_BIN}/cadcraft-cli.tmp.$$"
  ln -s "axialcad-cli" "$CLI_CAD_TMP"
  mv -Tf "$CLI_CAD_TMP" "${TARGET_BIN}/cadcraft-cli"
fi

if [[ "${CADCRAFT_TEST_FAIL_AFTER_CURRENT:-0}" -eq 1 ]]; then
  echo "test injection: simulating failure after current and before completing metadata/manifest" >&2
  exit 97
fi

# -----------------------------------------------------------------------------
# Desktop Integration: Launcher, Icons, MIME, and Metainfo
# -----------------------------------------------------------------------------
INSTALLED_MANIFEST_FILES=(
  "bin/axialcad"
  "bin/cadcraft"
  "share/axialcad/current"
)
if [[ -L "${TARGET_AXIALCAD}/previous" ]]; then
  INSTALLED_MANIFEST_FILES+=("share/axialcad/previous")
fi
if [[ -e "${TARGET_BIN}/axialcad-cli" || -L "${TARGET_BIN}/axialcad-cli" ]]; then
  INSTALLED_MANIFEST_FILES+=("bin/axialcad-cli")
fi
if [[ -e "${TARGET_BIN}/cadcraft-cli" || -L "${TARGET_BIN}/cadcraft-cli" ]]; then
  INSTALLED_MANIFEST_FILES+=("bin/cadcraft-cli")
fi

DESKTOP_SRC="$SRC_DIR/share/applications/ai.storyteller.cadcraft.desktop"
if [[ -f "$DESKTOP_SRC" ]]; then
  DESKTOP_STAGE="${TARGET_AXIALCAD}/cadcraft.desktop.tmp.$$"
  ESCAPED_PREFIX="${PREFIX//\"/\\\"}"
  sed \
    -e "s|^Exec=.*|Exec=\"${ESCAPED_PREFIX}/bin/axialcad\" %F|" \
    -e "s|^TryExec=.*|TryExec=${ESCAPED_PREFIX}/bin/axialcad|" \
    "$DESKTOP_SRC" > "$DESKTOP_STAGE"

  record_created_file "share/applications/ai.storyteller.cadcraft.desktop"
  install -m 644 "$DESKTOP_STAGE" "$TARGET_APPS/ai.storyteller.cadcraft.desktop"
  rm -f "$DESKTOP_STAGE"
  INSTALLED_MANIFEST_FILES+=("share/applications/ai.storyteller.cadcraft.desktop")
fi

if [[ -d "$SRC_DIR/share/icons/hicolor" ]]; then
  while IFS= read -r icon_rel || [[ -n "$icon_rel" ]]; do
    [[ -z "$icon_rel" ]] && continue
    icon_dest="$TARGET_ROOT/$icon_rel"
    mkdir -p "$(dirname "$icon_dest")"
    record_created_file "$icon_rel"
    install -m 644 "$SRC_DIR/$icon_rel" "$icon_dest"
    INSTALLED_MANIFEST_FILES+=("$icon_rel")
  done < <(cd "$SRC_DIR" && find share/icons/hicolor -type f)
fi

if [[ -f "$SRC_DIR/share/mime/packages/ai.storyteller.cadcraft.xml" ]]; then
  record_created_file "share/mime/packages/ai.storyteller.cadcraft.xml"
  install -m 644 "$SRC_DIR/share/mime/packages/ai.storyteller.cadcraft.xml" "$TARGET_MIME/packages/ai.storyteller.cadcraft.xml"
  INSTALLED_MANIFEST_FILES+=("share/mime/packages/ai.storyteller.cadcraft.xml")
fi

if [[ -f "$SRC_DIR/share/metainfo/ai.storyteller.cadcraft.metainfo.xml" ]]; then
  record_created_file "share/metainfo/ai.storyteller.cadcraft.metainfo.xml"
  install -m 644 "$SRC_DIR/share/metainfo/ai.storyteller.cadcraft.metainfo.xml" "$TARGET_METAINFO/ai.storyteller.cadcraft.metainfo.xml"
  INSTALLED_MANIFEST_FILES+=("share/metainfo/ai.storyteller.cadcraft.metainfo.xml")
fi

if [[ -d "$SRC_DIR/share/doc/cadcraft" ]]; then
  while IFS= read -r doc_rel || [[ -n "$doc_rel" ]]; do
    [[ -z "$doc_rel" ]] && continue
    doc_dest="$TARGET_ROOT/$doc_rel"
    mkdir -p "$(dirname "$doc_dest")"
    record_created_file "$doc_rel"
    install -m 644 "$SRC_DIR/$doc_rel" "$doc_dest"
    INSTALLED_MANIFEST_FILES+=("$doc_rel")
  done < <(cd "$SRC_DIR" && find share/doc/cadcraft -type f)
fi

if [[ -f "$SRC_DIR/uninstall.sh" ]]; then
  record_created_file "share/axialcad/uninstall.sh"
  install -m 755 "$SRC_DIR/uninstall.sh" "$TARGET_AXIALCAD/uninstall.sh"
  INSTALLED_MANIFEST_FILES+=("share/axialcad/uninstall.sh")
fi
if [[ -f "$SRC_DIR/install.sh" ]]; then
  record_created_file "share/axialcad/install.sh"
  install -m 755 "$SRC_DIR/install.sh" "$TARGET_AXIALCAD/install.sh"
  INSTALLED_MANIFEST_FILES+=("share/axialcad/install.sh")
fi

record_created_file "share/axialcad/version.env"
cat > "$TARGET_AXIALCAD/version.env" <<EOF
CADCRAFT_VERSION="$PKG_VERSION"
CADCRAFT_BUILD_SHA="$PKG_SHA"
CADCRAFT_BUILD_DATE="$PKG_DATE"
CADCRAFT_ARCH="$PKG_ARCH"
CADCRAFT_BUILD_ID="$BUILD_ID"
CADCRAFT_INSTALL_DATE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
CADCRAFT_PREFIX="$PREFIX"
EOF
INSTALLED_MANIFEST_FILES+=("share/axialcad/version.env")

if [[ "${CADCRAFT_TEST_FAIL_AFTER_SHARED_RESOURCES:-0}" -eq 1 ]]; then
  echo "test injection: simulating failure after shared resources creation" >&2
  exit 95
fi

# -----------------------------------------------------------------------------
# Explicit build manifest entries (DO NOT sweep whole versions/ dir with find)
# -----------------------------------------------------------------------------
for prev_entry in "${PREVIOUS_MANAGED_FILES[@]}"; do
  if [[ "$prev_entry" == share/axialcad/versions/* || "$prev_entry" == share/cadcraft/versions/* ]]; then
    trans_entry="${prev_entry/share\/cadcraft\/versions/share\/axialcad\/versions}"
    INSTALLED_MANIFEST_FILES+=("$trans_entry")
  fi
done

if [[ -f "$TARGET_BUILD_DIR/build-manifest.txt" ]]; then
  while read -r b_hash b_path; do
    [[ -z "$b_path" || "$b_hash" =~ ^# ]] && continue
    INSTALLED_MANIFEST_FILES+=("share/axialcad/versions/$BUILD_ID/$b_path")
  done < "$TARGET_BUILD_DIR/build-manifest.txt"
  [[ -L "$TARGET_BUILD_DIR/bin/cadcraft" ]] && INSTALLED_MANIFEST_FILES+=("share/axialcad/versions/$BUILD_ID/bin/cadcraft")
  [[ -L "$TARGET_BUILD_DIR/bin/cadcraft-cli" ]] && INSTALLED_MANIFEST_FILES+=("share/axialcad/versions/$BUILD_ID/bin/cadcraft-cli")
  INSTALLED_MANIFEST_FILES+=("share/axialcad/versions/$BUILD_ID/build-manifest.txt")
fi

if [[ -n "$MIGRATED_LEGACY_DIR" && -f "$MIGRATED_LEGACY_DIR/build-manifest.txt" ]]; then
  while read -r b_hash b_path; do
    [[ -z "$b_path" || "$b_hash" =~ ^# ]] && continue
    INSTALLED_MANIFEST_FILES+=("share/axialcad/versions/${LEGACY_BUILD_ID}/$b_path")
  done < "$MIGRATED_LEGACY_DIR/build-manifest.txt"
  [[ -L "$MIGRATED_LEGACY_DIR/bin/cadcraft" ]] && INSTALLED_MANIFEST_FILES+=("share/axialcad/versions/${LEGACY_BUILD_ID}/bin/cadcraft")
  [[ -L "$MIGRATED_LEGACY_DIR/bin/cadcraft-cli" ]] && INSTALLED_MANIFEST_FILES+=("share/axialcad/versions/${LEGACY_BUILD_ID}/bin/cadcraft-cli")
  INSTALLED_MANIFEST_FILES+=("share/axialcad/versions/${LEGACY_BUILD_ID}/build-manifest.txt")
fi

# -----------------------------------------------------------------------------
# Write Manifest
# -----------------------------------------------------------------------------
MANIFEST_TEMP="${TARGET_AXIALCAD}/manifest.tmp.$$"
{
  echo "# axialCAD installation manifest"
  echo "# Generated: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "# Prefix: $PREFIX"
  echo "# Build ID: $BUILD_ID"
  printf "%s\n" "${INSTALLED_MANIFEST_FILES[@]}" | sort -u
  echo "share/axialcad/install-manifest.txt"
} > "$MANIFEST_TEMP"
record_created_file "share/axialcad/install-manifest.txt"
install -m 644 "$MANIFEST_TEMP" "$TARGET_AXIALCAD/install-manifest.txt"
rm -f "$MANIFEST_TEMP"

# Clean up legacy cadcraft directory if migrated and empty
if [[ -d "$TARGET_LEGACY_CADCRAFT" ]]; then
  rm -f "${TARGET_LEGACY_CADCRAFT}/current" 2>/dev/null || true
  rm -f "${TARGET_LEGACY_CADCRAFT}/previous" 2>/dev/null || true
  rm -f "${TARGET_LEGACY_CADCRAFT}/install.sh" 2>/dev/null || true
  rm -f "${TARGET_LEGACY_CADCRAFT}/uninstall.sh" 2>/dev/null || true
  rm -f "${TARGET_LEGACY_CADCRAFT}/version.env" 2>/dev/null || true
  rm -f "${TARGET_LEGACY_CADCRAFT}/install-manifest.txt" 2>/dev/null || true
  rm -f "${TARGET_LEGACY_CADCRAFT}/.install.lock" 2>/dev/null || true
  if [[ -d "${TARGET_LEGACY_CADCRAFT}/versions" ]]; then
    (
      cd "${TARGET_LEGACY_CADCRAFT}/versions" 2>/dev/null && \
      find . -type f -o -type l | while IFS= read -r rel; do
        rel="${rel#./}"
        if [[ -e "${TARGET_VERSIONS}/${rel}" || -L "${TARGET_VERSIONS}/${rel}" ]]; then
          rm -f "${TARGET_LEGACY_CADCRAFT}/versions/${rel}" 2>/dev/null || true
        fi
      done
    )
    find "${TARGET_LEGACY_CADCRAFT}/versions" -depth -type d -empty -delete 2>/dev/null || true
    rmdir "${TARGET_LEGACY_CADCRAFT}/versions" 2>/dev/null || true
  fi
  rmdir "${TARGET_LEGACY_CADCRAFT}" 2>/dev/null || true
fi

refresh_desktop_databases

TRANSACTION_COMMITTED=1

echo ""
if [[ "$SAME_BUILD_EXISTS" -eq 1 && "$ALREADY_ACTIVE" -eq 1 ]]; then
  echo "axialCAD build $BUILD_ID is already installed and active."
  echo "Refreshed desktop integration, symlinks, and caches."
else
  echo "Installation complete!"
  echo "Active version: $BUILD_ID"
fi
echo "Files installed to: $PREFIX"
echo ""
echo "Desktop Integration:"
echo "  - Application launcher: $TARGET_APPS/ai.storyteller.cadcraft.desktop"
echo "  - Primary executable:   $PREFIX/bin/axialcad"
echo "  - Compatibility link:   $PREFIX/bin/cadcraft"
echo ""
echo "Note on Desktop Menus:"
echo "  Most modern desktop environments (GNOME, KDE, XFCE) update their application"
echo "  menus automatically within a few seconds. If the icon does not appear immediately:"
echo "  - GNOME on X11: Press Alt+F2, type 'r', and press Enter."
echo "  - GNOME on Wayland: Log out and log back in, or run:"
echo "      update-desktop-database ~/.local/share/applications"
echo "  - KDE Plasma: Run 'kbuildsycoca5' (or 'kbuildsycoca6') or restart plasma."
echo ""
echo "Rollback:"
echo "  To roll back to the previous version at any time:"
if [[ "$PREFIX" == "${HOME}/.local" ]]; then
  echo "  $PREFIX/share/axialcad/install.sh --rollback"
else
  echo "  $PREFIX/share/axialcad/install.sh --prefix \"$PREFIX\" --rollback"
fi
echo ""
echo "Uninstallation:"
echo "  To uninstall axialCAD cleanly (preserving personal drawings and configs):"
if [[ "$PREFIX" == "${HOME}/.local" ]]; then
  echo "  $PREFIX/share/axialcad/uninstall.sh"
else
  echo "  $PREFIX/share/axialcad/uninstall.sh --prefix \"$PREFIX\""
fi
echo "=================================================================="

exit 0
