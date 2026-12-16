#!/usr/bin/env bash
###############################################################################
# orca-energy-monitor — Muestreo de consumo energético y recursos para el
# diagnóstico y validación de Orca (solo bash, /sys, /proc, upower; sin
# dependencias nuevas).
#
# Columnas del CSV:
#   ts_iso, ts_epoch, ac_online, bat_status, bat_capacity_pct,
#   bat_power_now_uW, bat_energy_rate_W (upower), bat_energy_Wh,
#   temp_pkg_mC, temp_tcpu_mC, cpu_freq_max_kHz, cpu_freq_avg_kHz,
#   load1, cpu_busy_pct, mem_available_MB, swap_used_MB,
#   io_rd_sectors_s, io_wr_sectors_s, n_cargo_procs, n_orca_procs,
#   top_cpu_pct_cmd, top_mem_pct_cmd
#
# Comandos:
#   once  <fichero.csv>           Una muestra y salir.
#   start <fichero.csv> [intervalo_s]   Muestreo continuo en segundo plano (guarda PID).
#   stop                            Detiene el muestreo en curso.
#   summary <fichero.csv>           Resumen: potencia media/pico (W), Wh, ºC,
#                                   CPU, RAM, swap.
###############################################################################
set -u

PROG="${0##*/}"
PID_FILE="/tmp/orca-energy-monitor.pid"
DEFAULT_INTERVAL="${ORCA_ENERGY_INTERVAL:-5}"

now_ts() { date +%s; }
now_iso() { date --iso-8601=seconds 2>/dev/null || date; }

bat_field() {
    grep -m1 "^$1=" /sys/class/power_supply/BAT0/uevent 2>/dev/null | cut -d= -f2
}

ac_online() {
    local v; v=$(bat_field POWER_SUPPLY_ONLINE)
    [[ -z "$v" ]] && v=$(cat /sys/class/power_supply/AC0/online 2>/dev/null)
    echo "${v:-?}"
}

temp_zone() {
    local pattern="$1" z
    for z in /sys/class/thermal/thermal_zone*; do
        if [[ "$(cat "$z/type" 2>/dev/null)" == "$pattern" ]]; then
            cat "$z/temp" 2>/dev/null; return
        fi
    done
    echo "?"
}

freq_stats() {
    local max=0 sum=0 n=0 f v
    for f in /sys/devices/system/cpu/cpu[0-9]*/cpufreq/scaling_cur_freq; do
        [[ -r "$f" ]] || continue
        v=$(cat "$f" 2>/dev/null || echo 0)
        [[ "$v" =~ ^[0-9]+$ ]] || v=0
        (( v > max )) && max=$v
        sum=$((sum + v)); n=$((n + 1))
    done
    if (( n > 0 )); then echo "$max $((sum / n))"; else echo "0 0"; fi
}

io_stats() {
    local line v
    line=$(awk '$4 !~ /^(ram|loop|sr|nvme[0-9]+$)/ && $4 ~ /^(nvme|sd)/ {print; exit}' /proc/diskstats)
    [[ -z "$line" ]] && line=$(awk 'NR>1 && $4 !~ /^(ram|loop)/ {print; exit}' /proc/diskstats)
    echo "${line:-?}"
}

mem_values() {
    awk '/^MemAvailable:/{a=$2} /^SwapTotal:/{t=$2} /^SwapFree:/{f=$2} END{printf "%d %d", a/1024, (t-f)/1024}' /proc/meminfo
}

rate_W() {
    upower -i /org/freedesktop/UPower/devices/battery_BAT0 2>/dev/null \
        | awk -F': *' '/energy-rate/ {gsub(/ W/,"",$2); printf "%.3f", $2}'
}

top_values() {
    local cpu mem
    cpu=$(ps -eo pid,%cpu,cmd --sort=-%cpu --no-headers 2>/dev/null | head -n1 | awk '{printf "%s %s %.1f", $1, $2, $3}')
    mem=$(ps -eo pid,%mem,cmd --sort=-%mem --no-headers 2>/dev/null | head -n1 | awk '{printf "%s %s %.1f", $1, $2, $3}')
    echo "${cpu:-? ? ?} ${mem:-? ? ?}"
}

# cpu_busy_pct segundos — carga global de CPU entre dos lecturas de /proc/stat.
cpu_busy_pct() {
    local secs="${1:-1}"
    local a1 b1 c1 d1 e1 f1 g1 h1 i1 j1 k1
    read -r _ a1 b1 c1 d1 e1 f1 g1 h1 i1 j1 k1 < <(head -n1 /proc/stat)
    local idle_a=$((d1 + e1)) total_a=$((a1+b1+c1+d1+e1+f1+g1+h1+i1+j1+k1))
    sleep "$secs"
    read -r _ a1 b1 c1 d1 e1 f1 g1 h1 i1 j1 k1 < <(head -n1 /proc/stat)
    local idle_b=$((d1 + e1)) total_b=$((a1+b1+c1+d1+e1+f1+g1+h1+i1+j1+k1))
    local dt=$((total_b - total_a)) di=$((idle_b - idle_a))
    if (( dt > 0 )); then echo $(( 100 * (dt - di) / dt )); else echo 0; fi
}

emit_data_line() {
    local busy="$1"
    local ts_iso ts_epoch ac status cap pnow energy_Wh rate freq
    ts_iso=$(now_iso); ts_epoch=$(now_ts)
    ac=$(ac_online); status=$(bat_field POWER_SUPPLY_STATUS)
    cap=$(bat_field POWER_SUPPLY_CAPACITY); pnow=$(bat_field POWER_SUPPLY_POWER_NOW)
    local energy_uWh; energy_uWh=$(bat_field POWER_SUPPLY_ENERGY_NOW)
    if [[ "$energy_uWh" =~ ^[0-9]+$ ]]; then energy_Wh=$(awk -v u="$energy_uWh" 'BEGIN{printf "%.3f", u/1000000}'); else energy_Wh="?"; fi
    rate=$(rate_W)
    freq=$(freq_stats); local freq_max=${freq%% *}; local freq_avg=${freq##* }
    local pkg_t tcpu_t
    pkg_t=$(temp_zone x86_pkg_temp); tcpu_t=$(temp_zone TCPU)
    local load1; load1=$(awk '{print $1}' /proc/loadavg)
    local mem swap; read -r mem swap < <(mem_values)
    local io; io=$(io_stats); local io_rd io_wr
    io_rd=$(echo "$io" | awk '{print $6}'); io_wr=$(echo "$io" | awk '{print $10}')
    local n_cargo n_orca
    n_cargo=$(pgrep -x cargo 2>/dev/null | wc -l)
    n_orca=$(pgrep -f 'orca-ide' 2>/dev/null | wc -l)
    local top; top=$(top_values)
    local top_cpu="${top%% *} ${top#* }"   # placeholder, se rellena abajo
    top_cpu=$(echo "$top" | awk '{print $1, $2, $3}')
    top_mem=$(echo "$top" | awk '{print $4, $5, $6}')
    echo "${ts_iso},${ts_epoch},${ac},${status},${cap},${pnow:-?},${rate:-?},${energy_Wh:-?},${pkg_t},${tcpu_t},${freq_max},${freq_avg},${load1},${busy},${mem},${swap},${io_rd:-?},${io_wr:-?},${n_cargo},${n_orca},${top_cpu:-?},${top_mem:-?}"
}

cmd_once() {
    local file="$1"; [[ -n "$file" ]] || { echo "falta fichero csv" >&2; return 2; }
    echo "ts_iso,ts_epoch,ac_online,bat_status,bat_capacity_pct,bat_power_now_uW,bat_energy_rate_W,bat_energy_Wh,temp_pkg_mC,temp_tcpu_mC,cpu_freq_max_kHz,cpu_freq_avg_kHz,load1,cpu_busy_pct,mem_available_MB,swap_used_MB,io_rd_sectors_s,io_wr_sectors_s,n_cargo_procs,n_orca_procs,top_cpu_pct_cmd,top_mem_pct_cmd" > "$file"
    # Medir carga de CPU con una ventana de 1 s para tener un valor real.
    local busy; busy=$(cpu_busy_pct 1)
    emit_data_line "$busy" >> "$file"
    cat "$file"
}

monitor_loop() {
    local file="$1" interval="$2"
    echo "ts_iso,ts_epoch,ac_online,bat_status,bat_capacity_pct,bat_power_now_uW,bat_energy_rate_W,bat_energy_Wh,temp_pkg_mC,temp_tcpu_mC,cpu_freq_max_kHz,cpu_freq_avg_kHz,load1,cpu_busy_pct,mem_available_MB,swap_used_MB,io_rd_sectors_s,io_wr_sectors_s,n_cargo_procs,n_orca_procs,top_cpu_pct_cmd,top_mem_pct_cmd" > "$file"
    # Primera ventana de calibración de cpu_busy.
    local busy; busy=$(cpu_busy_pct 1)
    emit_data_line "$busy" >> "$file"
    while true; do
        sleep "$interval"
        busy=$(cpu_busy_pct "$interval")
        emit_data_line "$busy" >> "$file"
    done
}

cmd_start() {
    local file="$1"; local interval="${2:-$DEFAULT_INTERVAL}"
    [[ -n "$file" ]] || { echo "falta fichero csv" >&2; return 2; }
    if [[ -f "$PID_FILE" ]] && kill -0 "$(cat "$PID_FILE")" 2>/dev/null; then
        echo "ya hay un monitoreo en marcha (pid $(cat "$PID_FILE"))" >&2; return 1
    fi
    monitor_loop "$file" "$interval" &
    echo $! > "$PID_FILE"
    echo "monitoreo iniciado (pid $!), intervalo ${interval}s, salida: $file"
}

cmd_stop() {
    if [[ -f "$PID_FILE" ]] && kill -0 "$(cat "$PID_FILE")" 2>/dev/null; then
        kill "$(cat "$PID_FILE")" 2>/dev/null || true
        sleep 0.5
        kill -9 "$(cat "$PID_FILE")" 2>/dev/null || true
        rm -f "$PID_FILE"
        echo "monitoreo detenido"
    else
        echo "no había monitoreo en marcha"
    fi
}

cmd_summary() {
    local file="$1"; [[ -f "$file" ]] || { echo "fichero no encontrado: $file" >&2; return 2; }
    local n; n=$(tail -n +2 "$file" | grep -c ',')
    echo "=== Resumen de mediciones: $file ==="
    echo "Muestras: $n"
    tail -n +2 "$file" | awk -F, '
        NR > 1 {
            total++
            if ($7 != "?") { r7 += $7; if (c7 == 0 || $7 > m7) m7 = $7; c7++ }
            if ($8 != "?") { if (e8 == "") { e8 = $8; t8 = $2 } l8 = $8; lt8 = $2; c8++ }
            if ($9 != "?") { v = $9 / 1000; s9 += v; if (c9 == 0 || v > m9) m9 = v; if (c9 == 0 || v < n9) n9 = v; c9++ }
            if ($10 != "?") { v = $10 / 1000; s10 += v; if (c10 == 0 || v > m10) m10 = v; if (c10 == 0 || v < n10) n10 = v; c10++ }
            if ($11 != "?") { s11 += $11; if (c11 == 0 || $11 > m11) m11 = $11; c11++ }
            if ($12 != "?") { s12 += $12; if (c12 == 0 || $12 > m12) m12 = $12; c12++ }
            if ($14 != "?") { s14 += $14; if (c14 == 0 || $14 > m14) m14 = $14; if (c14 == 0 || $14 < n14) n14 = $14; c14++ }
            if ($15 != "?") { s15 += $15; c15++ }
            if ($16 != "?") { s16 += $16; if (c16 == 0 || $16 > m16) m16 = $16; c16++ }
            ac[$3]++
        }
        END {
            if (c7 > 0) printf "  Potencia batería (upower energy-rate): media %.2f W  pico %.2f W  (n=%d)\n", r7/c7, m7, c7
            else print "  Potencia batería: sin muestras válidas"
            if (c8 > 0) printf "  Energía batería: inicio %.3f Wh  final %.3f Wh  delta %.3f Wh  (n=%d)\n", e8, l8, e8-l8, c8
            else print "  Energía batería: sin muestras válidas"
            if (c9 > 0) printf "  Temp paquete x86: media %.1f ºC  pico %.1f ºC  min %.1f ºC  (n=%d)\n", s9/c9, m9, n9, c9
            else print "  Temp paquete x86: sin muestras válidas"
            if (c10 > 0) printf "  Temp TCPU: media %.1f ºC  pico %.1f ºC  min %.1f ºC  (n=%d)\n", s10/c10, m10, n10, c10
            else print "  Temp TCPU: sin muestras válidas"
            if (c11 > 0) printf "  Frecuencia CPU max: media %.0f kHz  pico %.0f kHz  (n=%d)\n", s11/c11, m11, c11
            else print "  Frecuencia CPU: sin muestras válidas"
            if (c12 > 0) printf "  Frecuencia CPU avg: media %.0f kHz  (n=%d)\n", s12/c12, c12
            if (c14 > 0) printf "  Carga global CPU: media %.1f%%  pico %.1f%%  min %.1f%%  (n=%d)\n", s14/c14, m14, n14, c14
            else print "  Carga CPU: sin muestras válidas"
            if (c15 > 0) printf "  RAM disponible: media %.0f MB  (n=%d)\n", s15/c15, c15
            if (c16 > 0) printf "  Swap usado: medio %.0f MB  pico %.0f MB  (n=%d)\n", s16/c16, m16, c16
            print "  Cargador AC:"
            for (k in ac) printf "    ac_online=%s: %d muestras\n", k, ac[k]
        }
    '
}

usage() {
    cat <<EOF
Uso: $PROG <comando> [argumentos]

Comandos:
  once  <fichero.csv>                         Una muestra completa y salir.
  start <fichero.csv> [intervalo_segundos]    Muestreo continuo en segundo plano.
  stop                                        Detiene el monitoreo continuo.
  summary <fichero.csv>                       Resumen comparativo.

Variable: ORCA_ENERGY_INTERVAL (segundos entre muestras, defecto 5).

Notas:
  * RAPL (intel-rapl energy_uj) es de solo lectura para root en este equipo y
    no hay sudo sin contraseña; la potencia se toma de la batería
    (upower energy-rate / power_now) como sustituto consistente.
  * Referencia del usuario: con cargador de 65 W, desarrollo habitual debería
    mantener >= 25-30 W de carga neta de batería.
EOF
}

main() {
    if [[ $# -eq 0 ]]; then usage; exit 0; fi
    local cmd="$1"; shift
    case "$cmd" in
        once) cmd_once "$@" ;;
        start) cmd_start "$@" ;;
        stop) cmd_stop "$@" ;;
        summary) cmd_summary "$@" ;;
        -h|--help) usage ;;
        *) echo "comando desconocido: $cmd" >&2; usage; exit 2 ;;
    esac
}

main "$@"
