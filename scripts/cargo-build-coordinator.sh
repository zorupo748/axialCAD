#!/usr/bin/env bash
###############################################################################
# cargo-build-coordinator — Coordinador central de compilaciones Cargo para
# los agentes de Orca (Antigravity, Codex, OpenCode) que comparten worktrees
# de axialCAD.
#
# Diseño:
#   * Una cola de peticiones de compilación (una a la vez, por orden de
#     llegada) => nunca dos compilaciones pesadas a la vez, nunca dos CI
#     completos concurrentes.
#   * Bloqueo compartido (flop) entre todos los worktrees; los locks se
#     liberan solos al terminar o cancelar (flock + trap).
#   * Presupuesto global de trabajos de Cargo (--jobs) leído del perfil
#     energético de Orca (ahorro 2 / equilibrado 3 / rendimiento 6).
#   * Detección de compilaciones duplicadas: mismo worktree + mismo comando
#     cargo ya terminado hace poco => se reutilizan los artefactos (target
#     intacto) y no se compila de nuevo.
#   * Integración con cargo-storage-guard.sh: se valida el presupuesto de
#     almacenamiento (60 GiB hard max, sin cambios a sus límites) antes de
#     construir.
#   * Espera eficiente: el daemon bloquea en flock (despierta al instante
#     cuando se libera) e inotifywait en la cola (sin sondeo intensivo).
#
# Comandos:
#   daemon                 Bucle del coordinador (servicio de usuario systemd).
#   submit [opts] -- cargo ...   Encola una compilación; devuelve id inmediato.
#   status                 Cola y trabajo en curso.
#   cancel <id>            Cancela pendiente; mata el trabajo en curso.
#   flush                  Espera a que la cola se vacíe.
#   jobs                   Imprime el valor de --jobs del perfil activo.
#
# Variables de entorno:
#   CARGO_STORAGE_GUARD   ruta a cargo-storage-guard.sh (por defecto, junto a
#                         este script en scripts/ o $HOME/Documentos/axialCAD).
#   ORCA_BUILD_COORDINATOR_STATE_DIR   estado (defecto ~/.local/state/orca-build-coordinator)
#   CARGO_BUILD_COORDINATOR_TTL_SEG    segundos de reutilización de artefactos (defecto 600)
#   CARGO_BUILD_COORDINATOR_DEFAULT_JOBS   --jobs por defecto si no hay perfil (defecto 3)
###############################################################################
set -u

PROG="${0##*/}"
STATE_DIR="${ORCA_BUILD_COORDINATOR_STATE_DIR:-$HOME/.local/state/orca-build-coordinator}"
QUEUE_DIR="$STATE_DIR/queue"
DONE_DIR="$STATE_DIR/done"
LOCK_FILE="$STATE_DIR/coordinator.lock"
QUEUE_LOCK="$STATE_DIR/queue.lock"
RUNNING_FILE="$STATE_DIR/running"
DAEMON_PID="$STATE_DIR/daemon.pid"
TTL_SEG="${CARGO_BUILD_COORDINATOR_TTL_SEG:-600}"
DEFAULT_JOBS="${CARGO_BUILD_COORDINATOR_DEFAULT_JOBS:-3}"

# Resolución de cargo-storage-guard.sh (sin modificar sus límites de almacenamiento).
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
    echo "" >&2
    return 1
}

msg() { printf '[%s] %s\n' "$PROG" "$*" >&2; }
err() { printf '[%s] ERROR: %s\n' "$PROG" "$*" >&2; }

now_ts() { date +%s; }
now_iso() { date --iso-8601=seconds 2>/dev/null || date; }

mkdir -p "$QUEUE_DIR" "$DONE_DIR"

# --- Perfil energético activo (cargo jobs) -------------------------------
PROFILE_STATE_DIR="$HOME/.local/state/orca-energy"
ACTIVE_JOBS_FILE="$PROFILE_STATE_DIR/active-jobs"

profile_jobs() {
    # 1) variable de entorno explícita
    if [[ -n "${ORCA_BUILD_JOBS:-}" ]]; then echo "$ORCA_BUILD_JOBS"; return 0; fi
    # 2) fichero escrito por orca-energy-profile.sh apply
    if [[ -r "$ACTIVE_JOBS_FILE" ]]; then
        local j; j=$(cat "$ACTIVE_JOBS_FILE" 2>/dev/null | tr -dc '0-9')
        if [[ -n "$j" ]]; then echo "$j"; return 0; fi
    fi
    # 3) profiles.json directamente (fallback)
    local pf="$HOME/.config/orca/energy/profiles.json"
    if [[ -r "$pf" ]] && command -v jq >/dev/null 2>&1; then
        local mode active
        mode=$(jq -r '.mode // "auto"' "$pf" 2>/dev/null)
        active=$(jq -r '.active_profile_id // empty' "$pf" 2>/dev/null)
        if [[ -n "$active" ]]; then
            local j; j=$(jq -r --arg p "$active" '.profiles[$p].cargo_jobs // empty' "$pf" 2>/dev/null)
            if [[ -n "$j" ]]; then echo "$j"; return 0; fi
        fi
    fi
    echo "$DEFAULT_JOBS"
}

# --- Extraer valor de --jobs si el usuario ya lo puso en los argumentos --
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

# --- Hash de la petición (worktree + argumentos de cargo normalizados) ---
request_hash() {
    local worktree="$1"; shift
    local -a args=("$@")
    local norm=() a
    for a in "${args[@]}"; do
        case "$a" in
            --jobs|--jobs=*|-j) ;;   # el presupuesto de jobs no cambia la identidad de la compilación
            *) norm+=("$a") ;;
        esac
    done
    printf '%s\0' "$worktree" "${norm[@]}" | sha256sum | awk '{print $1}'
}

# --- Guardar argumentos por línea (robusto a espacios) -------------------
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

###############################################################################
# daemon — bucle principal (una compilación a la vez, bloqueo eficiente)
###############################################################################
cmd_daemon() {
    # Un solo daemon a la vez.
    exec 9>"$LOCK_FILE"
    if ! flock -n 9; then
        local other; other=$(cat "$DAEMON_PID" 2>/dev/null)
        err "ya hay un coordinador ejecutándose (pid ${other:-desconocido})"
        exit 1
    fi
    echo $$ > "$DAEMON_PID"
    msg "coordinador iniciado (pid $$), estado en $STATE_DIR"

    local guard; guard=$(resolve_guard) || { err "no se encontró cargo-storage-guard.sh"; exit 1; }

    while true; do
        local req_id="" req_file="" req_args_file="" req_meta=""

        # Elegir la petición pendiente más antigua.
        req_file=$(ls -1t "$QUEUE_DIR"/req-*.meta 2>/dev/null | head -n1)
        if [[ -z "$req_file" ]]; then
            # Cola vacía: espera eficiente (sin sondeo intensivo).
            inotifywait -q -t 25 -e create,moved_to,delete "$QUEUE_DIR" >/dev/null 2>&1 || true
            continue
        fi

        req_id="${req_file##*/req-}"; req_id="${req_id%.meta}"
        req_meta="$req_file"
        req_args_file="$QUEUE_DIR/req-${req_id}.args"

        # Leer metadatos.
        mapfile -t meta_lines < "$req_meta"
        local req_state="" req_type="" req_worktree="" req_jobs=""
        for line in "${meta_lines[@]}"; do
            case "$line" in
                state=*) req_state="${line#state=}" ;;
                type=*) req_type="${line#type=}" ;;
                worktree=*) req_worktree="${line#worktree=}" ;;
                jobs=*) req_jobs="${line#jobs=}" ;;
            esac
        done

        # Si fue cancelada mientras esperaba, descartar.
        if [[ "$req_state" != "pending" ]]; then
            rm -f "$req_meta" "$req_args_file"
            continue
        fi

        # Marcar en curso y advertir a cancel.
        echo -e "id=$req_id\npid=\nstate=running\nstarted=$(now_iso)" > "$RUNNING_FILE"
        echo "running" > "$req_meta.tmp" && mv "$req_meta.tmp" "$req_meta"

        # Leer argumentos de cargo (pueden empezar por la palabra "cargo").
        local -a cargo_args=()
        read_args_file "$req_args_file" cargo_args
        if [[ ${#cargo_args[@]} -gt 0 && "${cargo_args[0]}" == cargo ]]; then
            cargo_args=("${cargo_args[@]:1}")
        fi

        # Resolver --jobs: explícito en args > opción --jobs > perfil activo > default.
        local final_jobs resolved_jobs
        resolved_jobs=$(extract_jobs_from_args "${cargo_args[@]:-}")
        if [[ -n "$resolved_jobs" ]]; then
            final_jobs="$resolved_jobs"
        elif [[ -n "${req_jobs:-}" ]]; then
            final_jobs="$req_jobs"
        else
            final_jobs=$(profile_jobs)
        fi

        # Comprobación del presupuesto de almacenamiento (guard sin cambios).
        msg "[$req_id] tipo=$req_type worktree=$req_worktree jobs=$final_jobs"
        if ! "$guard" >"$STATE_DIR/guard-$(now_ts).log" 2>&1; then
            local rc=$?
            msg "[$req_id] cargo-storage-guard rechazó la compilación (rc=$rc)"
            echo -e "state=failed\nfinished=$(now_iso)\nresult=guard-rejected rc=$rc" >> "$req_meta"
            mv "$req_meta" "$DONE_DIR/done-${req_id}.meta"
            rm -f "$req_args_file" "$RUNNING_FILE"
            continue
        fi

        # Construir argv de cargo: inyectar --jobs si no está presente.
        local -a final_args=()
        local has_jobs=0 a
        for a in "${cargo_args[@]}"; do
            case "$a" in --jobs|--jobs=*|-j) has_jobs=1;; esac
        done
        if (( has_jobs == 0 )); then
            if [[ ${#cargo_args[@]} -gt 0 && "${cargo_args[0]}" != -* ]]; then
                final_args=(cargo "${cargo_args[0]}" --jobs "$final_jobs" "${cargo_args[@]:1}")
            else
                final_args=(cargo --jobs "$final_jobs" "${cargo_args[@]}")
            fi
        else
            final_args=(cargo "${cargo_args[@]}")
        fi

        # Ejecutar el cargo hijo como proceso directo del daemon. El daemon
        # corre en el slice orca-dev.slice (servicio systemd), por lo que el
        # hijo hereda la cuota CPU del perfil activo sin necesidad de
        # systemd-run --scope (incompatible con --wait en esta versión).
        local slice_ok=0
        systemctl --user list-unit-files orca-dev.slice >/dev/null 2>&1 && slice_ok=1
        if (( slice_ok == 0 )); then
            msg "[$req_id] aviso: slice orca-dev.slice no instalado; ejecutando sin aislamiento de cgroup"
        fi

        local rc=0 result="ok"
        export CARGO_BUILD_COORDINATOR=1
        export CARGO_BUILD_JOBS="$final_jobs"
        printf 'CMD: %s\n' "$(printf ' %q' "${final_args[@]}")" >> "$STATE_DIR/last-cmd.log"
        # Ejecutar hijo en grupo de procesos propio, dentro de su worktree,
        # para poder matarlo al cancelar.
        (
            cd "$req_worktree" || exit 1
            exec "${final_args[@]}"
        ) &
        local child_pid=$!
        echo -n "$child_pid" > "$RUNNING_FILE.tmp" && mv "$RUNNING_FILE.tmp" "$RUNNING_FILE"

        # Esperar eficientemente al hijo, atento a cancel.
        local cancelled=0
        (
            while kill -0 "$child_pid" 2>/dev/null; do sleep 0.2; done
        ) &
        local watcher=$!
        while kill -0 "$watcher" 2>/dev/null; do
            if [[ ! -r "$RUNNING_FILE" ]] || grep -q '^state=cancel$' "$RUNNING_FILE" 2>/dev/null; then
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
            msg "[$req_id] compilación cancelada por petición"
        else
            wait "$child_pid"; rc=$?
            if (( rc == 0 )); then result="ok"; else result="failed rc=$rc"; fi
            msg "[$req_id] terminado rc=$rc"
        fi

        # Registro terminado (dedupe futuro) y limpieza.
        echo -e "state=$([[ $cancelled == 1 ]] && echo cancelled || echo done)\nfinished=$(now_iso)\nresult=$result\npid=$child_pid" >> "$req_meta"
        mv "$req_meta" "$DONE_DIR/done-${req_id}.meta"
        echo -e "id=$req_id\nhash=$(request_hash "$req_worktree" "${cargo_args[@]}")\nworktree=$req_worktree\nfinished=$(now_ts)\nresult=$result" > "$DONE_DIR/done-${req_id}.hash"
        rm -f "$req_args_file" "$RUNNING_FILE"
    done
}

###############################################################################
# submit — encolar una petición
###############################################################################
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
                if [[ "$phase" == "opts" ]]; then
                    err "opción desconocida: $1"; return 2
                fi
                cargo_args+=("$1"); shift ;;
        esac
    done

    # Normalizar: eliminar una palabra "cargo" inicial si la trae el usuario.
    if [[ ${#cargo_args[@]} -gt 0 && "${cargo_args[0]}" == cargo ]]; then
        cargo_args=("${cargo_args[@]:1}")
    fi

    if [[ ${#cargo_args[@]} -eq 0 ]]; then
        err "falta '-- cargo ...'"; return 2
    fi
    if [[ -z "$worktree" ]]; then
        # Intentar inferir el worktree del primer argumento parecido a ruta.
        worktree="${cargo_args[0]}"
        case "$worktree" in
            manifest-path=*) worktree="${worktree#manifest-path=}"; worktree="$(dirname "$worktree")" ;;
            *) worktree="$(pwd)" ;;
        esac
    fi
    if [[ ! -d "$worktree" ]]; then
        err "worktree no existe: $worktree"; return 2
    fi
    if [[ -z "$jobs" ]]; then jobs=$(profile_jobs); fi

    # Dedupe contra finalizados recientes (reutilización segura de artefactos).
    local h; h=$(request_hash "$worktree" "${cargo_args[@]}")
    local marker
    for marker in "$DONE_DIR"/done-*.hash; do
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
                    msg "duplicada detectada (hash $h, hace $age s): reutilizando artefactos, no se compila"
                    echo "DUPLICATE-$h"
                    return 0
                fi
            fi
        fi
    done

    local req_id; req_id="req-$(date +%s)-$$-${RANDOM}"
    local meta="$QUEUE_DIR/$req_id.meta"
    local args_file="$QUEUE_DIR/$req_id.args"
    {
        echo "id=$req_id"
        echo "state=pending"
        echo "created=$(now_iso)"
        echo "type=$type"
        echo "worktree=$worktree"
        echo "jobs=$jobs"
        echo "hash=$h"
    } > "$meta"
    write_args_file "$args_file" "${cargo_args[@]}"

    # Despertar al daemon (inotifywait en el directorio de la cola).
    if [[ -f "$DAEMON_PID" ]] && kill -0 "$(cat "$DAEMON_PID")" 2>/dev/null; then
        true  # el daemon espera en inotifywait sobre $QUEUE_DIR
    fi

    if (( wait == 1 )); then
        msg "esperando finalización de $req_id..."
        while [[ -f "$QUEUE_DIR/$req_id.meta" ]] || grep -q "^id=$req_id$" "$RUNNING_FILE" 2>/dev/null; do sleep 0.5; done
        local res="desconocido"
        if [[ -f "$DONE_DIR/done-${req_id#req-}.meta" ]]; then
            res=$(awk -F= '/^result=/{print $2}' "$DONE_DIR/done-${req_id#req-}.meta" 2>/dev/null)
        fi
        echo "$res"
    else
        echo "$req_id"
    fi
}

###############################################################################
# status / cancel / flush / jobs
###############################################################################
cmd_status() {
    echo "== Estado del coordinador de compilaciones =="
    echo "Estado dir: $STATE_DIR"
    if [[ -f "$DAEMON_PID" ]] && kill -0 "$(cat "$DAEMON_PID")" 2>/dev/null; then
        echo "Daemon: ACTIVO (pid $(cat "$DAEMON_PID"))"
    else
        echo "Daemon: DETENIDO"
    fi
    echo "--- Cola (pendientes) ---"
    local f n=0
    for f in $(ls -1t "$QUEUE_DIR"/req-*.meta 2>/dev/null); do
        n=$((n+1))
        local id st="" type="" wt="" jobs="" created=""
        id="${f##*/req-}"; id="${id%.meta}"
        while IFS='=' read -r k v; do
            case "$k" in state) st="$v";; type) type="$v";; worktree) wt="$v";; jobs) jobs="$v";; created) created="$v";; esac
        done < "$f"
        echo "  $id  ${st:-?}  ${type:-?}  jobs=${jobs:-?}  $wt  (${created:-?})"
    done
    (( n == 0 )) && echo "  (vacía)"
    echo "--- En curso ---"
    if [[ -r "$RUNNING_FILE" ]] && grep -q '^id=' "$RUNNING_FILE"; then
        cat "$RUNNING_FILE" | sed 's/^/  /'
    else
        echo "  (ninguno)"
    fi
    echo "--- Perfil activo ---"
    profile_jobs >/dev/null && echo "  cargo --jobs $(profile_jobs)"
}

cmd_cancel() {
    local target="${1:-}"
    if [[ -z "$target" ]]; then err "falta id"; return 2; fi
    local meta="$QUEUE_DIR/$target.meta"
    if [[ -f "$meta" ]]; then
        echo "state=cancelled" > "$meta.tmp" && mv "$meta.tmp" "$meta"
        msg "marcada como cancelada: $target"
    fi
    if [[ -r "$RUNNING_FILE" ]] && grep -q "^id=$target$" "$RUNNING_FILE"; then
        local pid; pid=$(awk -F= '/^pid=/{print $2}' "$RUNNING_FILE")
        echo -e "state=cancel" > "$RUNNING_FILE.tmp" && mv "$RUNNING_FILE.tmp" "$RUNNING_FILE"
        if [[ -n "${pid:-}" ]]; then
            kill -TERM -"$pid" 2>/dev/null || kill -TERM "$pid" 2>/dev/null || true
            msg "señal de cancelación enviada al grupo $pid"
        fi
        systemctl --user stop "orca-build-$target" 2>/dev/null || true
    fi
}

cmd_flush() {
    msg "esperando a que la cola se vacíe..."
    while true; do
        local pending; pending=$(ls -1 "$QUEUE_DIR"/req-*.meta 2>/dev/null | wc -l)
        if [[ -r "$RUNNING_FILE" ]] && grep -q '^id=' "$RUNNING_FILE"; then pending=$((pending+1)); fi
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
  daemon                  Ejecuta el bucle del coordinador (servicio systemd de usuario).
  submit [--worktree DIR] [--jobs N] [--type build|test|check|ci-full]
                        [--wait] -- <comando cargo>...
                        Encola una compilación y devuelve su id (--wait bloquea hasta terminar).
  status                  Muestra la cola, el trabajo en curso y el perfil activo.
  cancel <id>             Cancela una petición pendiente o mata la en curso.
  flush                   Espera a que la cola se vacíe.
  jobs                    Imprime --jobs del perfil energético activo.

Ejemplos:
  $PROG submit --worktree . -- cargo check --all-targets
  $PROG submit --type ci-full --wait -- cargo xtask ci
  $PROG submit --jobs 2 --worktree . -- cargo build --release
EOF
}

main() {
    if [[ $# -eq 0 ]]; then usage; exit 0; fi
    local cmd="$1"; shift
    case "$cmd" in
        daemon) cmd_daemon "$@" ;;
        submit) cmd_submit "$@" ;;
        status) cmd_status "$@" ;;
        cancel) cmd_cancel "$@" ;;
        flush) cmd_flush "$@" ;;
        jobs) cmd_jobs "$@" ;;
        -h|--help) usage ;;
        *) err "comando desconocido: $cmd"; usage; exit 2 ;;
    esac
}

main "$@"
