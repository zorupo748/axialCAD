#!/usr/bin/env bash
###############################################################################
# orca-medicion-reposo.sh — Medición repetible de consumo en reposo.
#
# Genera un CSV con cabecera. El resume lee las columnas por NOMBRE (del
# header), así es robusto aunque un campo intermedio contenga espacios.
#
# Uso:
#   orca-medicion-reposo.sh <escenario> <duracion_seg> [intervalo_seg]
#   orca-medicion-reposo.sh resume <fichero.csv>
###############################################################################
set -u

PROG="${0##*/}"
OUT_DIR="/tmp/orca-mediciones"
mkdir -p "$OUT_DIR"

HEADER="ts_iso,ts_epoch,escenario,ac_online,bat_status,bat_capacity_pct,bat_power_now_uW,bat_energy_rate_W,bat_energy_Wh,temp_pkg_mC,temp_tcpu_mC,cpu_busy_pct,load1,mem_available_MB,swap_used_MB,io_rd_sectors,io_wr_sectors,n_orca_procs,n_agent_procs,n_cargo_procs,top_cpu_cmd,orca_cswch_total"

now_ts() { date +%s; }
now_iso() { date --iso-8601=seconds 2>/dev/null || date; }

bat_line() {
    local ac st cap pnow energy rate
    ac=$(cat /sys/class/power_supply/AC0/online 2>/dev/null || echo ?)
    st=$(awk -F= '/^POWER_SUPPLY_STATUS=/{print $2}' /sys/class/power_supply/BAT0/uevent 2>/dev/null || echo ?)
    cap=$(awk -F= '/^POWER_SUPPLY_CAPACITY=/{print $2}' /sys/class/power_supply/BAT0/uevent 2>/dev/null || echo ?)
    pnow=$(awk -F= '/^POWER_SUPPLY_POWER_NOW=/{print $2}' /sys/class/power_supply/BAT0/uevent 2>/dev/null || echo ?)
    energy=$(awk -F= '/^POWER_SUPPLY_ENERGY_NOW=/{print $2}' /sys/class/power_supply/BAT0/uevent 2>/dev/null || echo ?)
    rate=$(upower -i /org/freedesktop/UPower/devices/battery_BAT0 2>/dev/null \
        | awk -F': *' '/energy-rate/ {gsub(/ W/,"",$2); printf "%.3f", $2}')
    printf '%s|%s|%s|%s|%s|%s' "$ac" "$st" "$cap" "$pnow" "$energy" "$rate"
}

temp_zone() {
    local pattern="$1" z v
    for z in /sys/class/thermal/thermal_zone*; do
        if [[ "$(cat "$z/type" 2>/dev/null)" == "$pattern" ]]; then
            v=$(cat "$z/temp" 2>/dev/null || echo ?); printf '%s' "$v"; return
        fi
    done
    printf '?'
}

# cpu_busy_pct en una ventana de 1 segundo.
cpu_busy() {
    local a1 b1 c1 d1 e1 f1 g1 h1 i1 j1 k1
    read -r _ a1 b1 c1 d1 e1 f1 g1 h1 i1 j1 k1 < <(head -n1 /proc/stat)
    local idle_a=$((d1+e1)) total_a=$((a1+b1+c1+d1+e1+f1+g1+h1+i1+j1+k1))
    sleep "${1:-1}"
    read -r _ a1 b1 c1 d1 e1 f1 g1 h1 i1 j1 k1 < <(head -n1 /proc/stat)
    local idle_b=$((d1+e1)) total_b=$((a1+b1+c1+d1+e1+f1+g1+h1+i1+j1+k1))
    local dt=$((total_b-total_a)) di=$((idle_b-idle_a))
    if (( dt > 0 )); then printf '%d' $(( 100*(dt-di)/dt )); else printf '0'; fi
}

mem_line() {
    awk '/^MemAvailable:/{a=$2} /^SwapTotal:/{t=$2} /^SwapFree:/{f=$2} END{printf "%d %d", a/1024, (t-f)/1024}' /proc/meminfo
}

io_line() {
    awk '$4 ~ /^(nvme|sd|mmcblk)/ {print $6, $10; exit}' /proc/diskstats
}

top_cmd() {
    ps -eo pid,%cpu,cmd --sort=-%cpu --no-headers 2>/dev/null | head -n1 \
        | awk '{printf "%s %.1f%% %.60s", $1, $2, $3}'
}

orca_cswch() {
    local pids vol=0 nonvol=0 p v nv
    pids=$(pgrep -f 'orca-ide|opencode|/usr/bin/agy|orca-provider-exec|orca-sidecar' 2>/dev/null)
    for p in $pids; do
        v=$(awk '/^voluntary_ctxt_switches:/{print $2}' "/proc/$p/status" 2>/dev/null || printf 0)
        nv=$(awk '/^nonvoluntary_ctxt_switches:/{print $2}' "/proc/$p/status" 2>/dev/null || printf 0)
        vol=$((vol + v)); nonvol=$((nonvol + nv))
    done
    printf '%d' $((vol + nonvol))
}

count_procs() { pgrep -f "$1" 2>/dev/null | wc -l; }

write_header() { printf '%s\n' "$HEADER" > "$1"; }

take_sample() {
    local escenario="$1" interval="$2"
    local ts_iso ts_epoch ac st cap pnow energy rate pkg_t tcpu_t busy load1 mem swap
    local io rd wr n_orca n_agent n_cargo top csw
    ts_iso=$(now_iso); ts_epoch=$(now_ts)
    IFS='|' read -r ac st cap pnow energy rate < <(bat_line)
    pkg_t=$(temp_zone x86_pkg_temp); tcpu_t=$(temp_zone TCPU)
    busy=$(cpu_busy "$interval"); load1=$(awk '{print $1}' /proc/loadavg)
    IFS=' ' read -r mem swap < <(mem_line)
    IFS=' ' read -r rd wr < <(io_line)
    n_orca=$(count_procs 'orca-ide')
    n_agent=$(count_procs 'opencode|/usr/bin/agy|orca-provider-exec|orca-sidecar')
    n_cargo=$(count_procs '^cargo$|rustc')
    top=$(top_cmd); csw=$(orca_cswch)
    printf '%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s,%s\n' \
        "$ts_iso" "$ts_epoch" "$escenario" "$ac" "$st" "$cap" "$pnow" "$rate" "$energy" \
        "$pkg_t" "$tcpu_t" "$busy" "$load1" "$mem" "$swap" "$rd" "$wr" \
        "$n_orca" "$n_agent" "$n_cargo" "$top" "$csw"
}

# --- resume: mapea columnas por nombre del header --------------------------
col_index() {
    # $1=fichero, $2=nombre de columna -> imprime índice (1-based) o vacía
    local f="$1" name="$2"
    head -n1 "$f" | awk -F, -v n="$name" '{for(i=1;i<=NF;i++) if($i==n){print i; exit}}'
}

cmd_resume() {
    local f="$1"; [[ -f "$f" ]] || { echo "no existe: $f" >&2; return 2; }
    local ipwr itemp itcpu icpu iload imem iswap inorca iagent incargo icsw iese
    ipwr=$(col_index "$f" bat_energy_rate_W)
    itemp=$(col_index "$f" temp_pkg_mC)
    itcpu=$(col_index "$f" temp_tcpu_mC)
    icpu=$(col_index "$f" cpu_busy_pct)
    iload=$(col_index "$f" load1)
    imem=$(col_index "$f" mem_available_MB)
    iswap=$(col_index "$f" swap_used_MB)
    inorca=$(col_index "$f" n_orca_procs)
    iagent=$(col_index "$f" n_agent_procs)
    icsw=$(col_index "$f" orca_cswch_total)
    iese=$(col_index "$f" escenario)

    local data; data=$(tail -n +2 "$f")
    local n; n=$(echo "$data" | grep -c ',')
    echo "=== Resumen reposo: $f ==="
    echo "Muestras: $n  Escenario: $(echo "$data" | awk -F, -v c="$iese" '{print $c}' | sort -u | tr '\n' ' ')"
    echo "$data" | awk -F, -v ipwr="$ipwr" -v itemp="$itemp" -v itcpu="$itcpu" \
        -v icpu="$icpu" -v iload="$iload" -v imem="$imem" -v iswap="$iswap" \
        -v inorca="$inorca" -v icsw="$icsw" '
        {
            n++
            if ($ipwr != "?" && $ipwr != "") {s8+=$ipwr; c8++; if(c8==1||$ipwr>m8)m8=$ipwr}
            if ($itemp != "?" && $itemp != "") {v=$itemp/1000; s9+=v; c9++; if(c9==1||v>m9)m9=v; if(c9==1||v<n9)n9=v}
            if ($itcpu != "?" && $itcpu != "") {v=$itcpu/1000; s10+=v; c10++; if(c10==1||v>m10)m10=v; if(c10==1||v<n10)n10=v}
            if ($icpu != "?" && $icpu != "") {s12+=$icpu; c12++; if(c12==1||$icpu>m12)m12=$icpu}
            if ($iload != "?" && $iload != "") {s13+=$iload; c13++}
            if ($imem != "?" && $imem != "") {s14+=$imem; c14++}
            if ($iswap != "?" && $iswap != "") {s15+=$iswap; c15++; if(c15==1||$iswap>m15)m15=$iswap}
            if ($inorca != "?" && $inorca != "") {s20+=$inorca; c20++}
            if ($icsw != "?" && $icsw != "") {s21+=$icsw; c21++; if(c21==1||$icsw>m21)m21=$icsw}
        }
        END{
            if(c8>0) printf "  Potencia batería (upower energy-rate): media %.2f W  pico %.2f W  (n=%d)\n", s8/c8, m8, c8
            else print "  Potencia batería: sin muestras válidas"
            if(c9>0) printf "  Temp paquete x86: media %.1f C  pico %.1f C  min %.1f C\n", s9/c9, m9, n9
            else print "  Temp paquete x86: sin muestras válidas"
            if(c10>0) printf "  Temp TCPU: media %.1f C  pico %.1f C  min %.1f C\n", s10/c10, m10, n10
            else print "  Temp TCPU: sin muestras válidas"
            if(c12>0) printf "  CPU ocupada: media %.1f%%  pico %.1f%%\n", s12/c12, m12
            else print "  CPU ocupada: sin muestras válidas"
            if(c13>0) printf "  Load1: media %.2f\n", s13/c13
            if(c14>0) printf "  RAM disponible: media %.0f MB\n", s14/c14
            if(c15>0) printf "  Swap usado: medio %.0f MB  pico %.0f MB\n", s15/c15, m15
            if(c20>0) printf "  Nº procesos orca-ide: medio %.0f\n", s20/c20
            if(c21>0) printf "  Cambios de contexto orca/agentes: medio %.0f  pico %.0f (proxy de actividad)\n", s21/c21, m21
        }
    '
}

cmd_run() {
    local escenario="$1" dur="$2" interval="${3:-3}"
    local f="$OUT_DIR/reposo-${escenario}.csv"
    write_header "$f"
    local end=$(( $(now_ts) + dur ))
    echo "[reposo] escenario='$escenario' dur=${dur}s interval=${interval}s -> $f" >&2
    while [[ $(now_ts) -lt $end ]]; do
        take_sample "$escenario" "$interval" >> "$f"
        local remaining=$(( end - $(now_ts) ))
        if (( remaining > interval )); then sleep $(( interval - 1 )); fi
    done
    echo "[reposo] terminado: $f" >&2
    cmd_resume "$f"
}

usage() {
    cat <<EOF
Uso: $PROG <escenario> <duracion_seg> [intervalo_seg]
       $PROG resume <fichero.csv>

Ejemplos:
  $PROG orca-con-agentes-inactivos 60 3
  $PROG orca-sin-agentes 60 3
  $PROG resume /tmp/orca-mediciones/reposo-orca-con-agentes-inactivos.csv
EOF
}

main() {
    if [[ $# -eq 0 ]]; then usage; exit 0; fi
    local cmd="$1"; shift
    case "$cmd" in
        run) cmd_run "$@" ;;
        resume) cmd_resume "$@" ;;
        -h|--help) usage ;;
        *) cmd_run "$cmd" "$@" ;;
    esac
}

main "$@"
