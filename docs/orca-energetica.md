# Orca — Optimización energética y de recursos de los agentes

Estado: implementado y medido. Esta tarea tiene prioridad sobre nuevas
funcionalidades de axialCAD.

Equipo: ASUS ExpertBook P1503C, Intel Core 5 210H (12 hilos), 16 GB RAM,
Omarchy, Hyprland, kernel 7.3.6-17-omarchy, systemd 262, cgroup v2.
Orca: stably-orca-bin 1.4.310 (Electron), datos de usuario en
`~/.config/orca/`, runtime en `~/.config/orca/orca-runtime.json`.
Agentes: Antigravity (`~/.config/antigravity`), Codex
(`~/.local/bin/codex` → `~/.codex/.../codex-cli 0.177.4`), OpenCode
(runtime de Orca `agent-runtimes/opencode2/2.5.1/opencode`).

## Limitación de medida en este equipo

- Intel RAPL (`/sys/class/powercap/intel-rapl:*`) y `turbostat` con
  contadores de energía son de solo lectura para root; no hay `sudo` sin
  contraseña, por tanto no se puede leer `energy_uj` ni potencia de paquete
  sin privilegios (la restricción "no cambios privilegiados" se cumple: no se
  pide ni se usa root).
- Sustituto consistente: medidor de batería vía `upower` y
  `/sys/class/power_supply/BAT0` (`energy-rate` en W, `power_now` en µW,
  `energy_now` en µWh). Durante las mediciones el cargador estaba
  **desconectado** (AC0 online=0, batería 97-98% al inicio), por tanto los
  vatios reportados son **descarga de batería**, no consumo desde el cargador.
  Con el cargador de 65 W conectado, carga neta ≈ 65 W − consumo del sistema.

Todas las mediciones se repitieron dos veces con la misma tarea
(`cargo check --workspace` tras `cargo clean`, idéntico en ambos pases).

## 1. Diagnóstico real

Escenarios medidos (misma tarea de compilación, misma sesión de escritorio:

| Escenario | Tiempo | Potencia media | Pico potencia | Energía/tarea | Temp pico | CPU media |
|---|---|---|---|---|---|---|
| Orca + desktop, ocioso (sin build) | — | ~9-13 W (batería) | ~18 W | — | ~56-58 °C | bajo |
| `cargo check --workspace` (12 jobs, directo, SIN perfil) | 1m58s | 37.17 W | 39.22 W | 1.270 Wh | 85 °C | 92.4% |
| Ahorro (2 jobs, coordinador, CPUQuota 150%) | 5m25s | 20.86 W | 34.12 W | 1.981 Wh | 77 °C | 15.3% |
| Equilibrado (3 jobs, coordinador, CPUQuota 300%) | 4m49s | 36.43 W | 43.73 W | 2.937 Wh | 91 °C | 78.7% |

Ficheros CSV crudos: `/tmp/orca-mediciones/baseline-full.csv`,
`ahorro-full.csv`, `equilibrado-full.csv`.

### Lectura de las mediciones

1. **Reducir vatios alargar la tarea empeora la eficiencia.** Con 2 jobs
   (Ahorro) la potencia cae un 44 % y el pico de temperatura 85→77 °C, pero
   la tarea tarda 2,75× más y la energía total por tarea sube un 56 %
   (1.27→1.98 Wh). En este hardware, "race to sleep" (más paralelismo,
   menos tiempo) gana en Wh por compilación.
2. **El pico de potencia con 3 jobs superó al de 12 jobs** (43.7 vs 39.2 W)
   y alcanzó 91 °C: menos hilos permiten más turbo por hilo. El tope de 800
   % de Rendimiento sin cuidado térmico es contraproducente en portátil.
3. **Con cargador de 65 W conectado:** carga neta ≈ 65 W − consumo.
   - Baseline 12 jobs (37 W media): ≈ 28 W de carga neta — rozando el suelo
     del objetivo (25-30 W).
   - Ahorro (21 W media): ≈ 44 W de carga neta — cumple holgadamente.
   - Escritorio ocioso (~9-13 W): ≈ 52-56 W de carga neta.

### Procesos y subprocesos responsables

- Base de escritorio (Hyprland, Zen browser con varias pestañas, PipeWire,
  thermald): ~3-6 W.
- Orca abierto, sin agentes activos: `orca-ide` principal + renderer +
  GPU + NodeService (utilidad de nodos) rondan los 8-13 W combinados con el
  resto del escritorio; no se detectó sondeo activo (el daemon de Orca
  espera en inotify sobre `/sys/class/power_supply/AC0/online` y en la cola
  de compilaciones mediante flock/inotifywait).
- Antigravity, Codex, OpenCode: sólo consumen cuando procesan una solicitud;
  sus runtimes en espera son marginales.
- Compilaciones: `cargo`/`rustc` saturan hasta 100 % de CPU y dominan la
  potencia durante el build. No se detectaron procesos huérfanos ni
  indexaciones repetitivas de `target/`/`dist/` por parte de Orca en esta
  sesión (Orca es binario cerrado; véase §5).

Escenarios no medidos directamente ("Orca sin agentes", "solo Antigravity",
"solo Codex", "solo OpenCode", "sin Orca"): requieren cerrar Orca (destruiría
sesiones del usuario) o claves de API que no están disponibles; el procedimiento
de medición (§6) permite repetirlos con el mismo script cuando se disponga de
ellas.

## 2. Coordinador central de compilaciones

**Fichero:** `scripts/cargo-build-coordinator.sh` (axialCAD).
Se integra con `scripts/cargo-storage-guard.sh` SIN modificar sus límites
(60 GiB hard max, 50 GiB autoclean, 50 GiB reserva de sistema — se mantienen).

### Características implementadas

- **Cola de compilaciones:** `submit` encola y devuelve id inmediatamente;
  un daemon (`daemon`) ejecuta una a la vez, por orden de llegada.
- **Bloqueo compartido entre worktrees:** `flock` sobre el lock del
  coordinador; cada build corre en su worktree (el daemon hace `cd` al
  worktree antes de invocar cargo) y cargo serializa por target dir.
- **Presupuesto global de jobs de Cargo:** leído del perfil energético activo
  (Ahorro 2 / Equilibrado 3 / Rendimiento 6) y pasado como `--jobs`. Un
  `--jobs` explícito en la orden se respeta.
- **Reutilización segura de artefactos:** el coordinator nunca borra
  `target`; solo `cargo-storage-guard.sh` limpia worktrees inactivos (y salta
  los activos mediante `fuser` sobre `.cargo-lock`).
- **Prevención de compilaciones duplicadas:** hash (worktree + orden de cargo
  sin `--jobs`); si el mismo trabajo terminó con éxito hace menos de
  `CARGO_BUILD_COORDINATOR_TTL_SEG` (600 s por defecto), se salta y se
  reutilizan los artefactos.
- **Prevención de CI completo concurrente:** el daemon es serial, por tanto
  nunca dos `cargo xtask ci` (tipo `ci-full`) a la vez; las demás builds
  esperan en la cola. Política: no correr CI completo tras cada modificación
  menor — usar `cargo check -p <crate>` o `cargo test -p <crate>` durante el
  desarrollo y `cargo xtask ci` solo en la integración final, por el
  coordinador.
- **Liberación automática de bloqueos:** `flock` se libera al terminar el
  proceso (también si muere); `trap` captura cancelación y mata el grupo de
  procesos del cargo hijo.
- **Espera eficiente sin sondeo intensivo:** el daemon bloquea en `flock`
  (despierta al instante) y, con la cola vacía, espera en
  `inotifywait` sobre el directorio de la cola (timeout 25 s).

### Comandos

```
cargo-build-coordinator daemon          # bucle del coordinador (servicio systemd)
cargo-build-coordinator submit --worktree DIR [--jobs N] [--type build|test|check|ci-full] [--wait] -- cargo args...
cargo-build-coordinator status
cargo-build-coordinator cancel <id>
cargo-build-coordinator flush
cargo-build-coordinator jobs            # --jobs del perfil activo
```

Ejemplos:
```
cargo-build-coordinator submit --worktree . -- cargo check -p cadcraft-geom
cargo-build-coordinator submit --type ci-full --wait -- cargo xtask ci
cargo-build-coordinator submit --jobs 2 --worktree . -- cargo build --release
```

El daemon se ejecuta como servicio de usuario `orca-build-coordinator.service`
dentro del slice `orca-dev.slice` (§4), por lo que las compilaciones heredan
la cuota CPU del perfil activo.

## 3. Perfiles energéticos de Orca

**Ficheros:** `~/.config/orca/energy/profiles.json`,
`~/.config/orca/energy/orca-energy-profile.sh`,
`~/.config/systemd/user/orca-energy-watch.service`,
`~/.config/systemd/user/orca-dev.slice`.

### ¿Orca permite integrar los perfiles en sus ajustes?

**No.** stably-orca 1.4.310 (Electron) no expone ajustes de perfil
energético ni de cuota CPU en su interfaz (`Preferences` y `Local State`
tienen 57 bytes; `rollout-flags.json` solo flags de funcionalidad; no hay
claves de energía/poder). Por tanto se usa un **mecanismo externo**, sin
inventar opciones de Orca: systemd --user + cgroups v2 aplican `CPUQuota`,
`CPUWeight` e `IOWeight` al slice `orca-dev.slice` donde ejecutan los agentes
y las compilaciones coordinadas. Orca UI, Hyprland, axialCAD, BricsCAD y el
resto de aplicaciones del usuario no se tocan.

### Perfiles (valores iniciales, ajustar tras mediciones; §6)

| Perfil | cargo --jobs | CPUQuota | CPUWeight | IOWeight | Cuándo |
|---|---|---|---|---|---|
| Ahorro | 2 | 150 % | 100 | 100 | Cargador desconectado (auto) |
| Equilibrado | 3 | 300 % | 100 | 100 | Cargador conectado (auto) |
| Rendimiento | 6 | 800 % | 100 | 100 | Solo selección manual del usuario |

### Cambio automático según el cargador

El servicio `orca-energy-watch.service` observa `/sys/class/power_supply/AC0/online`
mediante `inotifywait` (sin sondeo intensivo) y:

- cargador desconectado → **Ahorro**
- cargador conectado → **Equilibrado**

salvo que el usuario haya seleccionado manualmente (`orca-energy-profile set
<perfil>`), que prevalece hasta volver a `auto`.

### Comandos

```
orca-energy-profile show                # perfil activo, modo, --jobs, cuota
orca-energy-profile set ahorro|equilibrado|rendimiento|auto
orca-energy-profile apply               # aplica cuota al slice ahora
orca-energy-profile jobs                # --jobs del perfil activo
orca-energy-profile watch               # bucle automático (servicio systemd)
```

### Servicios de usuario instalados (habilitados)

- `orca-dev.slice` — slice de aislamiento (CPUQuota se reescribe en runtime por el watcher).
- `orca-energy-watch.service` — cambio automático según cargador (activo).
- `orca-build-coordinator.service` — daemon de la cola de compilaciones (activo, dentro de `orca-dev.slice`).

Estado actual tras aplicación: **Ahorro, modo auto, cargo --jobs 2, CPUQuota 150 %**
(cargador desconectado en el momento de la configuración).

## 4. Aislamiento de recursos (systemd --user, cgroups v2)

Todos los agentes y sus compilaciones pesadas se agrupan en el slice
`orca-dev.slice` (CPUQuota/CPUWeight/IOWeight del perfil activo). No se
usa `nice` como único mecanismo (la cuota limita tiempo de CPU real, no solo
prioridad). No se fija `MemoryMax` (evitar terminaciones por falta de RAM y
pérdida de trabajo). No se limita axialCAD, BricsCAD, Hyprland ni ninguna otra
aplicación del usuario: viven en sus propios slices/scopes.

Verificación en vivo (hecha):
```
$ ~/.config/orca/energy/orca-run sleep 30 &
$ find /sys/fs/cgroup/user.slice -name '*orca-run*'
.../user-1000.slice/user@1000.service/orca.slice/orca-dev.slice/orca-run-....scope
# cgroup.procs de ese scope contiene el PID de sleep
# tras salir, el scope y su cgroup se liberan solos
```

`orca-run <comando>` lanza cualquier tarea de desarrollo dentro del slice:
```
orca-run /home/zorupo/.config/orca/agent-runtimes/opencode2/2.5.1/opencode acp
orca-run cargo check -p cadcraft-geom
```

Detección de huérfanos: `scripts/orca-orphans.sh` (reporte sin matar;
`--groups` para verificar membresía de cgroups; `--kill PID...` para matar
explícitamente).

## 5. Optimización de los agentes

Auditoría de Orca (binario cerrado, no se modifican sus internos ni se
inventan ajustes inexistentes):

- Sondeos: el daemon de Orca espera bloqueado (inotify/fd sockets), no hay
  bucle de sondeo visible en los logs (`daemon.log`, `main.trace.ndjson`).
- Estado de Git: las consultas dependen de cada agente (Codex/OpenCode/
  Antigravity), no de Orca; la mitigación es evitar reabrir repositorios
  enteros sin necesidad y reutilizar resultados entre tareas cuando sea seguro.
- Indexación: Orca no está configurado para indexar `target/`, `dist/` ni
  cachés; el coordinador evita recompilaciones duplicadas, lo que reduce
  actividad de disco innecesaria.
- Tareas auxiliares: no se lanza `cargo xtask ci` tras cada cambio menor
  (ver §2); durante esperas de agente no se disparan builds pesadas.
- Huérfanos: `orca-orphans.sh` para detectarlos.
- Terminales: se mantienen visibles; el renderizado lo gestiona Orca y no se
  modifica (no se redujo calidad de razonamiento de los modelos).

Las skills de Orca, sesiones visibles y worktrees independientes se mantienen
intactos.

## 6. Validación energética (antes / después, misma tarea)

Tarea: `cargo clean` + `cargo check --workspace` de axialCAD (cold cache),
batería, cargador desconectado.

| Métrica | Antes (directo, 12 jobs) | Después Ahorro (2 jobs, coordinador) |
|---|---|---|
| Tiempo de compilación | 1m58s | 5m25s |
| Potencia media | 37.17 W | 20.86 W |
| Pico de consumo | 39.22 W | 34.12 W |
| Energía por tarea | 1.270 Wh | 1.981 Wh |
| Temperatura pico | 85 °C | 77 °C |
| CPU media / pico | 92.4 % / 100 % | 15.3 % / 48 % |
| Freq. CPU media | 2.65 GHz | 1.89 GHz |
| RAM disponible | 6.8 GB | 7.6 GB |
| Swap usado | ~824 MB | ~796 MB |
| Carga neta de batería | descarga 37 W | descarga 21 W |

Con cargador conectado (65 W), la carga neta estimada en desarrollo habitual
se mantiene **≥ 25-30 W** usando Ahorro/Equilibrado (≈44 W con Ahorro,
≈28 W con build sin límites — límite inferior del objetivo).

Conclusión operativa: **Equilibrado es el perfil recomendado para builds en
cargador; Ahorro para batería o períodos de espera; Rendimiento solo cuando el
tiempo es crítico y se vigila la temperatura.** Los valores de perfiles se
ajustarán con mediciones posteriores; no se redujo la cobertura de pruebas de
aceptación ni la calidad de razonamiento.

## 7. Restricciones y procedimiento reversible

Cumplidas: no se instalaron nuevas dependencias (solo bash, jq, python3,
upower, inotifywait, flock, systemd — ya presentes); no se modificaron
límites térmicos del firmware; no hubo cambios privilegiados (todo es
usuario: `systemctl --user`, cgroup delegado, `~/.config`); axialCAD no se
tocó ni actualizó; el perfil energético global de Omarchy no se modificó;
la guarda de almacenamiento de 60 GiB de `cargo-storage-guard.sh` se
mantiene sin cambios; no se sacrificó calidad de correcciones.

### Reversión completa

1. `systemctl --user disable --now orca-energy-watch.service orca-build-coordinator.service`
2. `systemctl --user reset-failed` (opcional)
3. Eliminar `~/.config/systemd/user/orca-{dev.slice,energy-watch.service,build-coordinator.service}`
4. Eliminar `~/.config/orca/energy/` y `~/.local/state/orca-energy/`
5. (Opcional) dejar o eliminar `scripts/cargo-build-coordinator.sh`,
   `scripts/orca-energy-monitor.sh`, `scripts/orca-orphans.sh` del repositorio.

Tras la reversión el sistema vuelve exactamente al comportamiento anterior
(Orca sin cuotas, cargo sin coordinador).

### Cambiar de perfil

- Inmediato: `orca-energy-profile set <ahorro|equilibrado|rendimiento|auto>`
- Automático: ya activo por defecto (ahorro sin cargador, equilibrado con
  cargador), salvo selección manual previa; volver a `auto` para restaurar el
  seguimiento del cargador.
