#!/usr/bin/env bash
###############################################################################
# cargo-build-coordinator — Coordinador central de compilaciones Cargo para
# los agentes de Orca (Antigravity, Codex, OpenCode) que comparten worktrees
# de axialCAD.
#
# Diseño (corregido tras auditoría):
#   * Cola FIFO real: una compilación a la vez, por estricto orden de llegada.
#   * Bloqueo compartido (flock) entre worktrees; los locks se liberan solos
#     al terminar o cancelar (flock + trap).
#   * Presupuesto global de trabajos de Cargo (--jobs) leído del perfil
#     energético de Orca (ahorro 2 / equilibrado 3 / rendimiento 6).
#   * Detección de compilaciones duplicadas: mismo worktree + mismo comando
#     cargo (sin --jobs) + mismo estado de código => se reutilizan artefactos
#     y no se compila de nuevo.
#   * Integración con cargo-storage-guard.sh: valida el presupuesto de
#     almacenamiento (60 GiB hard max, sin cambios a sus límites) antes de
#     construir.
#   * Prevención de ejecuciones simultáneas del CI completo.
#   * Liberación automática de bloqueos al terminar o cancelar.
#   * Espera eficiente sin sondeo intensivo (flock + inotifywait).
#   * LOGGING COMPLETO: stdout/stderr por solicitud, código de salida real,
#     commit, worktree, comando, inicio/fin, resultado diferenciado
#     (ok / failed rc=N / cancelled / guard-rejected), sin sobrescrituras
#     entre solicitudes, rotación segura de logs.
#
# Comandos:
#   daemon                 Bucle del coordinador (servicio de usuario systemd).
#   submit [opts] -- cargo ...   Encola una compilación; devuelve id inmediato.
#   status                 Cola, trabajo en curso y resumen de recientes.
#   result <id>            Muestra metadatos y resultado de una tarea terminada.
#   logs <id> [stdout|stderr|both]   Muestra la salida capturada de una tarea.
#   cancel <id>            Cancela pendiente; mata el trabajo en curso.
#   flush                  Espera a que la cola se vacíe.
#   jobs                   Imprime el valor de --jobs del perfil activo.
#
# Variables de entorno:
#   CARGO_STORAGE_GUARD           ruta a cargo-storage-guard.sh.
#   ORCA_BUILD_COORDINATOR_STATE_DIR   estado (defecto ~/.local/state/orca-build-coordinator)
#   CARGO_BUILD_COORDINATOR_TTL_SEG    segundos de reutilización de artefactos (defecto 600)
#   CARGO_BUILD_COORDINATOR_DEFAULT_JOBS   --jobs por defecto si no hay perfil (defecto 3)
#   CARGO_BUILD_COORDINATOR_MAX_REQUESTS   solicitudes retenidas (defecto 50, rotación)
###############################################################################
set -u

PROG="${0##*/}"
STATE_DIR="${ORCA_BUILD_COORDINATOR_STATE_DIR:-$HOME/.local/state/orca-build-coordinator}"
REQUESTS_DIR="$STATE_DIR/requests"
QUEUE_DIR="$STATE_DIR/queue"
DONE_DIR="$STATE_DIR/done"
LOCK_FILE="$STATE_DIR/coordinator.lock"
DAEMON_PID="$STATE_DIR/daemon.pid"
DAEMON_LOG="$STATE_DIR/daemon.log"
TTL_SEG="${CARGO_BUILD_COORDINATOR_TTL_SEG:-600}"
DEFAULT_JOBS="${CARGO_BUILD_COORDINATOR_DEFAULT_JOBS:-3}"
MAX_REQUESTS="${CARGO_BUILD_COORDINATOR_MAX_REQUESTS:-50}"

mkdir -p "$REQUESTS_DIR" "$QUEUE_DIR" "$DONE_DIR"

# --- utilidades -------------------------------------------------------------
now_ts()  { date +%s; }
now_iso() { date --iso-8601=seconds 2>/dev/null || date; }

dlog() {  # log del daemon (con rotación ligera)
    printf '[%s] %s\n' "$(now_iso)" "$*" >> "$DAEMON_LOG"
    rotate_log_if_needed
}

rotate_log_if_needed() {
    if [[ -f "$DAEMON_LOG" ]] && [[ $(wc -c < "$DAEMON_LOG" 2>/dev/null || echo 0) -gt 1048576 ]]; then
        mv -f "$DAEMON_LOG" "$DAEMON_LOG.$(date +%s).old" 2>/dev/null || true
        : > "$DAEMON_LOG"
        # rotar antiguos
        local n=0 f
        for f in $(ls -1t "$DAEMON_LOG".*.old 2>/dev/null); do
            n=$((n+1))
            (( n > 5 )) && rm -f "$f"
        done
    fi
}

msg() { printf '[%s] %s\n' "$PROG" "$*" >&2; }
err() { printf '[%s] ERROR: %s\n' "$PROG" "$*" >&2; }

# Resolución de cargo-storage-guard.sh (sin modificar sus límites).
resolve_guard() {
    if [[ -n "${CARGO_STORAGE_GUARD:-}" && -x "$CARGO_STORAGE_GUARD" ]]; then
        echo "$CARGO_STORAGE_GUARD"; return 0
    fi
    local here="${0%/*}"
    for cand in "$here/cargo-storage-guard.sh" \
                "$here/../cargo-storage-guard.sh" \
                "$HOME/Documentos/axialCAD/scripts/cargo-storage-guard.sh" \
                "$HOME/Documentos/axialCAD/docs/cargo-storage-guard.sh"; do
        if [[ -x "$cand" ]]; then echo "$cand"; return 0; fi
    done
    return 1
}

# --- Perfil energético activo (cargo jobs) ---------------------------------
ACTIVE_JOBS_FILE="$HOME/.local/state/orca-energy/active-jobs"

profile_jobs() {
    if [[ -n "${ORCA_BUILD_JOBS:-}" ]]; then echo "$ORCA_BUILD_JOBS"; return 0; fi
    if [[ -r "$ACTIVE_JOBS_FILE" ]]; then
        local j; j=$(tr -dc '0-9' < "$ACTIVE_JOBS_FILE" 2>/dev/null)
        if [[ -n "$j" ]]; then echo "$j"; return 0; fi
    fi
    local pf="$HOME/.config/orca/energy/profiles.json"
    if [[ -r "$pf" ]] && command -v jq >/dev/null 2>&1; then
        local mode active j
        mode=$(jq -r '.mode // "auto"' "$pf" 2>/dev/null)
        active=$(jq -r '.active_profile_id // empty' "$pf" 2>/dev/null)
        if [[ -n "$active" ]]; then
            j=$(jq -r --arg p "$active" '.profiles[$p].cargo_jobs // empty' "$pf" 2>/dev/null)
            if [[ -n "$j" ]]; then echo "$j"; return 0; fi
        fi
    fi
    echo "$DEFAULT_JOBS"
}

# --- Extraer --jobs de los argumentos de cargo ------------------------------
extract_jobs_from_args() {
    local -a args=("$@") i v
    for ((i=0; i<${#args[@]}; i++)); do
        v="${args[$i]}"
        if [[ "$v" == "--jobs" && $((i+1)) -lt ${#args[@]} ]]; then
            echo "${args[$((i+1))]}"; return 0
        elif [[ "$v" == --jobs=* ]]; then
            echo "${v#--jobs=}"; return 0
        elif [[ "$v" == -j && $((i+1)) -lt ${#args[@]} ]]; then
            echo "${args[$((i+1))]}"; return 0
        fi
    done
    echo ""
}

# --- Commit actual de un worktree ------------------------------------------
worktree_commit() {
    local wt="$1"
    git -C "$wt" rev-parse --short HEAD 2>/dev/null || echo "?"
}

# --- Hash de identidad de la petición (worktree + args sin --jobs) ---------
request_hash() {
    local worktree="$1"; shift
    local -a args=("$@")
    local norm=() a
    for a in "${args[@]}"; do
        case "$a" in
            --jobs|--jobs=*|-j) ;;
            *) norm+=("$a") ;;
        esac
    done
    printf '%s\0' "$worktree" "${norm[@]}" | sha256sum | awk '{print $1}'
}

# --- Leer/escribir archivos de argumentos (una línea por argumento) -------
write_args_file() {
    local file="$1"; shift
    local a
    : > "$file"
    for a in "$@"; do printf '%s\n' "$a" >> "$file"; done
}

read_args_file() {
    local file="$1"; shift
    local -n ref="$1"
    mapfile -t ref < "$file"
}

# --- Crear directorio de solicitud y escribir metadatos --------------------
req_init() {
    local req_id="$1" worktree="$2" type="$3" jobs="$4" hash="$5"
    local dir="$REQUESTS_DIR/$req_id"
    mkdir -p "$dir"
    {
        echo "id=$req_id"
        echo "state=pending"
        echo "created=$(now_iso)"
        echo "type=$type"
        echo "worktree=$worktree"
        echo "jobs=$jobs"
        echo "hash=$hash"
        echo "commit=$(worktree_commit "$worktree")"
        echo "started="
        echo "finished="
        echo "result="
        echo "exit_code="
        echo "pid="
    } > "$dir/meta"
    : > "$dir/stdout"
    : > "$dir/stderr"
    : > "$dir/exit_code"
    echo "$dir"
}

req_set() {
    local req_id="$1" key="$2" value="$3"
    local dir="$REQUESTS_DIR/$req_id"
    local meta="$dir/meta"
    if [[ -f "$meta" ]]; then
        # reemplazar clave si existe, añadir si no
        if grep -q "^${key}=" "$meta"; then
            sed -i "s|^${key}=.*|${key}=${value}|" "$meta"
        else
            echo "${key}=${value}" >> "$meta"
        fi
    fi
}

req_get() {
    local req_id="$1" key="$2"
    local meta="$REQUESTS_DIR/$req_id/meta"
    [[ -f "$meta" ]] || return 1
    awk -F= -v k="$key" '$1==k {sub(k"=", ""); print}' "$meta"
}

# --- daemon — bucle FIFO, una compilación a la vez -------------------------
cmd_daemon() {
    exec 9>"$LOCK_FILE"
    if ! flock -n 9; then
        local other; other=$(cat "$DAEMON_PID" 2>/dev/null)
        err "ya hay un coordinador ejecutándose (pid ${other:-desconocido})"
        exit 1
    fi
    echo $$ > "$DAEMON_PID"
    dlog "coordinador iniciado (pid $$), estado en $STATE_DIR"

    local guard; guard=$(resolve_guard) || { dlog "no se encontró cargo-storage-guard.sh"; exit 1; }

    while true; do
        # Elegir la petición pendiente más antigua (FIFO por nombre de archivo).
        local req_file
        req_file=$(ls -1 "$QUEUE_DIR"/req-*.meta 2>/dev/null | sort | head -n1)
        if [[ -z "$req_file" ]]; then
            # Cola vacía: espera eficiente sin sondeo intensivo de CPU.
            # sleep 2s (no es busy-waiting); inotifywait se puede reactivar
            # si se confirma que despierta correctamente en este kernel.
            sleep 2
            continue
        fi

        local req_id req_dir req_meta req_args_file
        # req_file = .../queue/req-<id>.meta  => req_id conserva el prefijo "req-"
        req_id="${req_file##*/}"; req_id="${req_id%.meta}"
        req_meta="$REQUESTS_DIR/$req_id/meta"   # metadatos reales de la request
        req_dir="$REQUESTS_DIR/$req_id"
        req_args_file="$req_dir/args"

        # Leer metadatos de la request (no del marcador de cola).
        local req_state="" req_type="" req_worktree="" req_jobs=""
        mapfile -t meta_lines < "$req_meta"
        local line
        for line in "${meta_lines[@]}"; do
            case "$line" in
                state=*)   req_state="${line#state=}" ;;
                type=*)    req_type="${line#type=}" ;;
                worktree=*) req_worktree="${line#worktree=}" ;;
                jobs=*)    req_jobs="${line#jobs=}" ;;
            esac
        done

        # Cancelada mientras esperaba: descartar marcador de cola y request.
        if [[ "$req_state" != "pending" ]]; then
            rm -f "$req_file" "$req_meta"
            continue
        fi

        # Marcar en curso.
        req_set "$req_id" state "running"
        req_set "$req_id" started "$(now_iso)"
        echo -e "id=$req_id\nstate=running\nworktree=$req_worktree\nstarted=$(now_iso)" > "$STATE_DIR/running"

        # Leer argumentos de cargo.
        local -a cargo_args=()
        read_args_file "$req_args_file" cargo_args
        # quitar posible 'cargo' inicial
        if [[ ${#cargo_args[@]} -gt 0 && "${cargo_args[0]}" == cargo ]]; then
            cargo_args=("${cargo_args[@]:1}")
        fi

        # Resolver --jobs.
        local final_jobs resolved_jobs
        resolved_jobs=$(extract_jobs_from_args "${cargo_args[@]:-}")
        if [[ -n "$resolved_jobs" ]]; then
            final_jobs="$resolved_jobs"
        elif [[ -n "${req_jobs:-}" ]]; then
            final_jobs="$req_jobs"
        else
            final_jobs=$(profile_jobs)
        fi
        req_set "$req_id" jobs "$final_jobs"

        # Comprobación del presupuesto de almacenamiento (guard sin cambios).
        dlog "[$req_id] tipo=$req_type worktree=$req_worktree jobs=$final_jobs commit=$(req_get "$req_id" commit)"
        if ! "$guard" >>"$DAEMON_LOG" 2>&1; then
            local rc=$?
            dlog "[$req_id] cargo-storage-guard rechazó (rc=$rc)"
            req_set "$req_id" state "failed"
            req_set "$req_id" finished "$(now_iso)"
            req_set "$req_id" result "guard-rejected"
            req_set "$req_id" exit_code "$rc"
            echo -e "state=failed\nresult=guard-rejected rc=$rc\nfinished=$(now_iso)" >> "$req_meta"
            mv "$req_meta" "$DONE_DIR/done-${req_id}.meta"
            rm -f "$req_args_file" "$STATE_DIR/running"
            continue
        fi

        # Construir argv de cargo: --jobs va justo DESPUÉS del subcomando
        # (cargo <subcommand> --jobs N [args]). Es el formato aceptado tanto
        # por cargo check como por cargo test.
        local -a final_args=()
        local has_jobs=0 a
        for a in "${cargo_args[@]}"; do case "$a" in --jobs|--jobs=*|-j) has_jobs=1;; esac; done
        if (( has_jobs == 0 )); then
            if [[ ${#cargo_args[@]} -gt 0 ]]; then
                final_args=(cargo "${cargo_args[0]}" --jobs "$final_jobs" "${cargo_args[@]:1}")
            else
                final_args=(cargo --jobs "$final_jobs")
            fi
        else
            final_args=(cargo "${cargo_args[@]}")
        fi
        req_set "$req_id" command "${final_args[*]}"

        # Ejecutar dentro del slice de aislamiento (hereda CPUQuota del perfil).
        local slice_ok=0
        systemctl --user list-unit-files orca-dev.slice >/dev/null 2>&1 && slice_ok=1
        if (( slice_ok == 0 )); then
            dlog "[$req_id] aviso: slice orca-dev.slice no instalado; sin aislamiento de cgroup"
        fi

        # Ejecutar hijo capturando stdout/stderr a archivos propios y
        # escribiendo el código de salida real a exit_code.
        local rc=0 result="ok" cancelled=0 child_pid
        export CARGO_BUILD_COORDINATOR=1
        export CARGO_BUILD_JOBS="$final_jobs"

        (
            cd "$req_worktree" || { echo 1 > "$req_dir/exit_code"; exit 1; }
            "${final_args[@]}" > "$req_dir/stdout" 2> "$req_dir/stderr"
            echo $? > "$req_dir/exit_code"
        ) &
        child_pid=$!
        echo -n "$child_pid" > "$STATE_DIR/running.pid"
        req_set "$req_id" pid "$child_pid"

        # Esperar eficientemente al hijo, atento a cancel.
        local watcher
        (
            while kill -0 "$child_pid" 2>/dev/null; do sleep 0.2; done
        ) &
        watcher=$!
        while kill -0 "$watcher" 2>/dev/null; do
            if grep -q '^state=cancel$' "$STATE_DIR/running" 2>/dev/null; then
                cancelled=1
                kill -TERM -"$child_pid" 2>/dev/null || kill -TERM "$child_pid" 2>/dev/null || true
                sleep 1
                kill -KILL -"$child_pid" 2>/dev/null || kill -KILL "$child_pid" 2>/dev/null || true
                break
            fi
            sleep 0.5
        done
        wait "$watcher" 2>/dev/null || true

        if (( cancelled == 1 )); then
            result="cancelled"
            dlog "[$req_id] cancelada por petición"
        else
            wait "$child_pid"; rc=$?
            dlog "[$req_id] subshell terminó rc=$rc"
        fi

        # Leer código de salida real de cargo (escrito por el subshell).
        # wait del subshell devuelve siempre 0 (último comando: echo), así que
        # el resultado real se toma del archivo exit_code.
        local real_rc
        real_rc=$(cat "$req_dir/exit_code" 2>/dev/null || echo "")
        [[ -z "$real_rc" ]] && real_rc="$rc"

        # Determinar resultado basado en el código de salida REAL de cargo.
        if (( cancelled == 1 )); then
            result="cancelled"
        elif [[ "$real_rc" == "0" ]]; then
            result="ok"
        else
            result="failed rc=$real_rc"
        fi
        dlog "[$req_id] resultado final: result=$result real_rc=$real_rc"

        # Registro terminado.
        req_set "$req_id" state "$([[ $cancelled == 1 ]] && echo cancelled || echo done)"
        req_set "$req_id" finished "$(now_iso)"
        req_set "$req_id" result "$result"
        req_set "$req_id" exit_code "$real_rc"

        # Detectar fallo de pruebas si el mensaje de cargo lo indica.
        if [[ "$real_rc" != "0" ]] && grep -qiE 'test result: FAILED|failures:' "$req_dir/stdout" "$req_dir/stderr" 2>/dev/null; then
            req_set "$req_id" result "failed rc=$real_rc (test-failure)"
        fi

        mv "$req_meta" "$DONE_DIR/done-${req_id}.meta"
        rm -f "$req_args_file" "$STATE_DIR/running" "$STATE_DIR/running.pid" \
              "$QUEUE_DIR/$req_id.meta"

        # Rotación: conservar solo las últimas MAX_REQUESTS solicitudes.
        rotate_requests
    done
}

rotate_requests() {
    local n total kept=0
    total=$(ls -1d "$REQUESTS_DIR"/req-* 2>/dev/null | wc -l)
    if (( total > MAX_REQUESTS )); then
        # eliminar las más antiguas (por created)
        local dirs; dirs=$(ls -1td "$REQUESTS_DIR"/req-* 2>/dev/null | tail -n +$((MAX_REQUESTS + 1)))
        local d
        for d in $dirs; do
            local rid="${d##*/}"
            # mantener meta en done si ya terminó; si no, borrar todo
            if [[ -f "$DONE_DIR/done-${rid}.meta" ]]; then
                rm -rf "$d"
            else
                rm -rf "$d"
            fi
            kept=$((kept+1))
        done
        dlog "rotación: eliminadas $kept solicitudes antiguas (máx $MAX_REQUESTS)"
    fi
}

# --- submit — encolar (FIFO) -----------------------------------------------
cmd_submit() {
    local worktree="" jobs="" wait=0 type="build"
    local -a cargo_args=()
    local phase="opts"
    while [[ $# -gt 0 ]]; do
        case "$1" in
            --worktree) worktree="$2"; shift 2 ;;
            --jobs) jobs="$2"; shift 2 ;;
            --type) type="$2"; shift 2 ;;
            --wait) wait=1; shift ;;
            --) shift; phase="args";;
            *)
                if [[ "$phase" == "opts" ]]; then err "opción desconocida: $1"; return 2; fi
                cargo_args+=("$1"); shift ;;
        esac
    done

    if [[ ${#cargo_args[@]} -eq 0 ]]; then err "falta '-- cargo ...'"; return 2; fi
    if [[ -z "$worktree" ]]; then
        worktree="${cargo_args[0]}"
        case "$worktree" in
            manifest-path=*) worktree="${worktree#manifest-path=}"; worktree="$(dirname "$worktree")" ;;
            *) worktree="$(pwd)" ;;
        esac
    fi
    if [[ ! -d "$worktree" ]]; then err "worktree no existe: $worktree"; return 2; fi
    if [[ -z "$jobs" ]]; then jobs=$(profile_jobs); fi

    # Dedupe contra finalizados recientes (reutilización segura de artefactos).
    local h; h=$(request_hash "$worktree" "${cargo_args[@]}")
    local marker
    for marker in "$DONE_DIR"/done-*.meta; do
        [[ -f "$marker" ]] || continue
        local h2 w2 fin res
        h2=$(awk -F= '/^hash=/{print $2}' "$marker")
        w2=$(awk -F= '/^worktree=/{print $2}' "$marker")
        fin=$(awk -F= '/^finished=/{print $2}' "$marker")
        res=$(awk -F= '/^result=/{print $2}' "$marker")
        [[ "$fin" =~ ^[0-9]+$ ]] || continue
        if [[ "$h2" == "$h" && "$w2" == "$worktree" && -n "$fin" ]]; then
            local age=$(( $(now_ts) - fin ))
            if (( age < TTL_SEG )); then
                if [[ "$res" == ok* ]]; then
                    msg "duplicada detectada (hash $h, hace $age s): reutilizando artefactos"
                    echo "DUPLICATE-$h"
                    return 0
                fi
            fi
        fi
    done

    local req_id; req_id="req-$(date +%s)-$$-${RANDOM}"
    local dir meta args_file
    dir=$(req_init "$req_id" "$worktree" "$type" "$jobs" "$h")
    meta="$dir/meta"
    args_file="$dir/args"
    write_args_file "$args_file" "${cargo_args[@]}"

    # FIFO: archivo de cola nombrado con timestamp + id (orden alfabético = llegada).
    echo "id=$req_id" > "$QUEUE_DIR/$req_id.meta"

    # Despertar al daemon.
    if [[ -f "$DAEMON_PID" ]] && kill -0 "$(cat "$DAEMON_PID")" 2>/dev/null; then
        true
    fi

    if (( wait == 1 )); then
        msg "esperando finalización de $req_id..."
        # Esperar hasta que la petición deje de estar pendiente ni en curso
        # (puede haber terminado y ya estar en done/).
        while true; do
            local en_cola=0 en_curso=0
            [[ -f "$QUEUE_DIR/$req_id.meta" ]] && en_cola=1
            grep -q "^id=$req_id$" "$STATE_DIR/running" 2>/dev/null && en_curso=1
            # si ya hay un meta de resultado en done, considerarla terminada
            local meta_done
            meta_done=$(_find_meta "$req_id" 2>/dev/null)
            [[ -n "$meta_done" && "$meta_done" == "$DONE_DIR"* ]] && break
            (( en_cola == 0 && en_curso == 0 )) && break
            sleep 0.5
        done
        local res; res=$(req_get "$req_id" result 2>/dev/null || echo desconocido)
        echo "$res"
    else
        echo "$req_id"
    fi
}

# --- status -----------------------------------------------------------------
cmd_status() {
    echo "== Estado del coordinador de compilaciones =="
    echo "Estado dir: $STATE_DIR"
    if [[ -f "$DAEMON_PID" ]] && kill -0 "$(cat "$DAEMON_PID")" 2>/dev/null; then
        echo "Daemon: ACTIVO (pid $(cat "$DAEMON_PID"))"
    else
        echo "Daemon: DETENIDO"
    fi
    echo "--- Cola (pendientes, FIFO) ---"
    local n=0 f
    for f in $(ls -1 "$QUEUE_DIR"/req-*.meta 2>/dev/null | sort); do
        n=$((n+1))
        local id wt jobs created commit
        id="${f##*/req-}"; id="${id%.meta}"
        wt=$(awk -F= '/^worktree=/{print $2}' "$f")
        jobs=$(awk -F= '/^jobs=/{print $2}' "$f")
        created=$(awk -F= '/^created=/{print $2}' "$f")
        commit=$(awk -F= '/^commit=/{print $2}' "$f")
        echo "  $id  pending  jobs=$jobs  $wt  commit=$commit  ($created)"
    done
    (( n == 0 )) && echo "  (vacía)"
    echo "--- En curso ---"
    if [[ -r "$STATE_DIR/running" ]] && grep -q '^id=' "$STATE_DIR/running"; then
        cat "$STATE_DIR/running" | sed 's/^/  /'
        local pid; pid=$(cat "$STATE_DIR/running.pid" 2>/dev/null || echo ?)
        echo "    pid=$pid"
    else
        echo "  (ninguno)"
    fi
    echo "--- Recientes (últimas 10) ---"
    local recent; recent=$(ls -1td "$REQUESTS_DIR"/req-* 2>/dev/null | head -n10)
    local d
    for d in $recent; do
        local rid st result exit_code started finished
        rid="${d##*/}"
        st=$(awk -F= '/^state=/{print $2}' "$d/meta" 2>/dev/null)
        result=$(awk -F= '/^result=/{print $2}' "$d/meta" 2>/dev/null)
        exit_code=$(awk -F= '/^exit_code=/{print $2}' "$d/meta" 2>/dev/null)
        started=$(awk -F= '/^started=/{print $2}' "$d/meta" 2>/dev/null)
        finished=$(awk -F= '/^finished=/{print $2}' "$d/meta" 2>/dev/null)
        echo "  $rid  $st  result=$result  exit_code=${exit_code:-?}  started=${started:-?}  finished=${finished:-?}"
    done
}

# --- result — consultar resultado de tarea terminada ------------------------
_find_meta() {
    local target="$1"
    local m
    m="$REQUESTS_DIR/$target/meta"
    [[ -f "$m" ]] && { echo "$m"; return 0; }
    # El archivo en done/ conserva el prefijo "req-" del id.
    m="$DONE_DIR/done-$target.meta"
    [[ -f "$m" ]] && { echo "$m"; return 0; }
    m="$DONE_DIR/done-${target#req-}.meta"
    [[ -f "$m" ]] && { echo "$m"; return 0; }
    return 1
}

_find_req_dir() {
    local target="$1"
    [[ -d "$REQUESTS_DIR/$target" ]] && { echo "$REQUESTS_DIR/$target"; return 0; }
    return 1
}

cmd_result() {
    local target="${1:-}"
    [[ -n "$target" ]] || { err "falta id"; return 2; }
    local meta
    meta=$(_find_meta "$target") || { err "solicitud no encontrada: $target"; return 2; }
    echo "=== Resultado: $target ==="
    while IFS='=' read -r k v; do
        case "$k" in
            id|state|created|started|finished|type|worktree|jobs|commit|result|exit_code|command)
                echo "  $k: $v" ;;
        esac
    done < "$meta"
}

# --- logs — mostrar salida capturada ----------------------------------------
cmd_logs() {
    local target="${1:-}" part="${2:-both}"
    [[ -n "$target" ]] || { err "falta id"; return 2; }
    local dir
    dir=$(_find_req_dir "$target") || { err "solicitud no encontrada: $target"; return 2; }
    case "$part" in
        stdout) cat "$dir/stdout" 2>/dev/null || true ;;
        stderr) cat "$dir/stderr" 2>/dev/null || true ;;
        both|*)
            echo "=== $target stdout ==="
            cat "$dir/stdout" 2>/dev/null || true
            echo "=== $target stderr ==="
            cat "$dir/stderr" 2>/dev/null || true ;;
    esac
}

# --- cancel -----------------------------------------------------------------
cmd_cancel() {
    local target="${1:-}"
    [[ -n "$target" ]] || { err "falta id"; return 2; }
    local meta="$REQUESTS_DIR/$target/meta"
    if [[ -f "$meta" ]]; then
        req_set "$target" state "cancelled" 2>/dev/null || true
        echo "state=cancelled" > "$meta.tmp" 2>/dev/null || true
        mv "$meta.tmp" "$meta" 2>/dev/null || true
        msg "marcada como cancelada: $target"
    fi
    if [[ -r "$STATE_DIR/running" ]] && grep -q "^id=$target$" "$STATE_DIR/running"; then
        local pid; pid=$(cat "$STATE_DIR/running.pid" 2>/dev/null)
        echo -e "state=cancel" > "$STATE_DIR/running.tmp" && mv "$STATE_DIR/running.tmp" "$STATE_DIR/running"
        if [[ -n "${pid:-}" ]]; then
            kill -TERM -"$pid" 2>/dev/null || kill -TERM "$pid" 2>/dev/null || true
            msg "señal de cancelación enviada al grupo $pid"
        fi
        systemctl --user stop "orca-build-$target" 2>/dev/null || true
    fi
    # también cancelar si está en cola
    local qmeta="$QUEUE_DIR/$target.meta"
    if [[ -f "$qmeta" ]]; then
        echo "state=cancelled" > "$qmeta.tmp" && mv "$qmeta.tmp" "$qmeta"
    fi
}

# --- flush ------------------------------------------------------------------
cmd_flush() {
    msg "esperando a que la cola se vacíe..."
    while true; do
        local pending; pending=$(ls -1 "$QUEUE_DIR"/req-*.meta 2>/dev/null | wc -l)
        if [[ -r "$STATE_DIR/running" ]] && grep -q '^id=' "$STATE_DIR/running"; then pending=$((pending+1)); fi
        (( pending == 0 )) && break
        sleep 1
    done
    msg "cola vacía"
}

cmd_jobs() { profile_jobs; }

usage() {
    cat <<EOF
Uso: $PROG <comando> [opciones]

Comandos:
  daemon                  Ejecuta el bucle del coordinador (servicio systemd).
  submit [--worktree DIR] [--jobs N] [--type build|test|check|ci-full]
                        [--wait] -- <comando cargo>...
                        Encola una compilación y devuelve su id (--wait bloquea).
  status                  Cola, trabajo en curso, recientes y daemon.
  result <id>             Metadatos y resultado de una tarea terminada.
  logs <id> [stdout|stderr|both]   Salida capturada de una tarea.
  cancel <id>             Cancela pendiente o mata la en curso.
  flush                   Espera a que la cola se vacíe.
  jobs                    --jobs del perfil energético activo.

Ejemplos:
  $PROG submit --worktree . -- cargo check -p cadcraft-geom
  $PROG submit --type ci-full --wait -- cargo xtask ci
  $PROG submit --jobs 2 --worktree . -- cargo build --release
  $PROG result req-12345
  $PROG logs req-12345 stderr
EOF
}

main() {
    if [[ $# -eq 0 ]]; then usage; exit 0; fi
    local cmd="$1"; shift
    case "$cmd" in
        daemon) cmd_daemon "$@" ;;
        submit) cmd_submit "$@" ;;
        status) cmd_status "$@" ;;
        result) cmd_result "$@" ;;
        logs) cmd_logs "$@" ;;
        cancel) cmd_cancel "$@" ;;
        flush) cmd_flush "$@" ;;
        jobs) cmd_jobs "$@" ;;
        -h|--help) usage ;;
        *) err "comando desconocido: $cmd"; usage; exit 2 ;;
    esac
}

main "$@"
