#!/usr/bin/env bash
###############################################################################
# orca-orphans — Detecta procesos huérfanos de las herramientas de desarrollo
# de Orca (Antigravity, Codex, OpenCode, cargo, rustc y derivados).
#
# Un proceso se considera huérfano cuando su PPID ya no existe (fue
# reparentado a PID 1) y no es un servicio del usuario iniciado a propósito.
# Se imprime un reporte (nunca se mata nada por defecto).
#
# Uso:
#   orca-orphans              Reporte de huérfanos sospechosos.
#   orca-orphans --groups     Miembros de los cgroups de desarrollo
#                             (orca-dev.slice, orca_agents.slice) para verificar
#                             que los procesos quedan dentro de sus límites.
#   orca-orphans --kill <pid> Mata uno o varios PIDs específicos (explícito).
###############################################################################
set -u

PROG="${0##*/}"
USER_ID="$(id -u)"

# PIDs existentes en el sistema.
declare -A existing_pids
for d in /proc/[0-9]*; do
    p="${d##*/}"
    [[ -r "$d/cmdline" ]] && existing_pids["$p"]=1
done

is_dev_cmd() {
    local cmd="$1"
    case "$cmd" in
        *cargo*|*rustc*|*rustc*|*opencode*|*codex*|*antigravity*|*gcc*|*clang*|*cc1*|*python*mcp*|*axialcad*) return 0 ;;
    esac
    return 1
}

cmdline_of() {
    tr '\0' ' ' < "/proc/$1/cmdline" 2>/dev/null | sed 's/  */ /g; s/^ //; s/ $//'
}

report_orphans() {
    echo "== Procesos huérfanos sospechosos (PPID no existe, reparentados a PID 1) =="
    local found=0 p ppid age cmd
    for p in "${!existing_pids[@]}"; do
        [[ "$p" == "$$" || "$p" == "$USER_ID" ]] && continue
        [[ -r "/proc/$p/stat" ]] || continue
        read -r _ _ state ppid _ _ _ _ _ _ _ _ _ _ _ _ starttime rest < "/proc/$p/stat"
        # campos de /proc/pid/stat: comm puede tener espacios; usamos starttime = campo 22 (índice 21 0-based).
        # Simplificar: leer ppid (campo 4) y starttime (campo 22) con awk.
        read -r ppid_field starttime_field < <(awk '{print $4, $22}' "/proc/$p/stat")
        ppid="$ppid_field"; starttime="$starttime_field"
        # Padre existe?
        if [[ -n "${existing_pids[$ppid]:-}" ]]; then continue; fi
        # PPID 1 puede ser systemd del usuario (normal para algunos servicios);
        # solo interesan los que además son herramientas de desarrollo.
        cmd=$(cmdline_of "$p")
        [[ -z "$cmd" ]] && continue
        if ! is_dev_cmd "$cmd"; then continue; fi
        local up; up=$(awk '{print int($1)}' /proc/uptime)
        local st_secs=$(( starttime / 100 ))
        local age_s=$(( up - st_secs ))
        echo "  PID=$p PPID=$ppid edad=${age_s}s  $cmd"
        found=1
    done
    (( found == 0 )) && echo "  (ninguno detectado)"
}

cmd_groups() {
    echo "== Miembros de los cgroups de desarrollo (verificación de aislamiento) =="
    for g in orca-dev.slice orca_agents.slice; do
        local f="/sys/fs/cgroup/user.slice/user-1000.slice/$g/cgroup.procs"
        echo "--- $g ---"
        if [[ -r "$f" ]]; then
            local n=0 pid cmd
            while read -r pid; do
                [[ -z "$pid" ]] && continue
                cmd=$(cmdline_of "$pid")
                echo "  PID=$pid  ${cmd:-(sin cmdline)}"
                n=$((n+1))
            done < "$f"
            (( n == 0 )) && echo "  (vacío)"
        else
            echo "  (cgroup no existe aún)"
        fi
    done
}

cmd_kill() {
    if [[ $# -eq 0 ]]; then echo "indica al menos un PID" >&2; return 2; fi
    for p in "$@"; do
        [[ -d "/proc/$p" ]] || { echo "PID $p no existe"; continue; }
        cmd=$(cmdline_of "$p")
        echo "matando PID=$p ($cmd)"
        kill -TERM "$p" 2>/dev/null || true
    done
    echo "esperando 2 s; lo que siga vivo recibirá KILL"
    sleep 2
    for p in "$@"; do
        [[ -d "/proc/$p" ]] || continue
        echo "PID $p aún vivo -> KILL"
        kill -KILL "$p" 2>/dev/null || true
    done
}

usage() {
    cat <<EOF
Uso: $PROG [--groups | --kill <pid>... | -h]

Sin argumentos: reporte de procesos huérfanos de herramientas de desarrollo
(nunca mata por defecto).

--groups   Miembros de orca-dev.slice y orca_agents.slice (verificación de
           aislamiento de recursos, cgroups v2).
--kill     Mata explícitamente los PIDs indicados (TERM, luego KILL).
EOF
}

main() {
    if [[ $# -eq 0 ]]; then report_orphans; return 0; fi
    case "$1" in
        --groups) cmd_groups ;;
        --kill) shift; cmd_kill "$@" ;;
        -h|--help) usage ;;
        *) echo "opción desconocida: $1" >&2; usage; return 2 ;;
    esac
}

main "$@"
