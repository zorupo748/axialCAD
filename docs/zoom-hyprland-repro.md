# Physical Mouse-Wheel Zoom Reproduction (Hyprland)

Automated tests verify mathematical proportionality of zoom factors, but do not reproduce the physical mouse-wheel experience under Hyprland.

## Running the Repro Script

From the repository root:

```bash
./scripts/repro-zoom-hyprland.sh
```

Optionally pin a control port:

```bash
CADCRAFT_CONTROL_PORT=19847 ./scripts/repro-zoom-hyprland.sh
```

## What the Script Does

1. Starts an isolated `cadcraft` instance with `--sample --control <PORT>`.
2. Queries `ui.inspect` over `127.0.0.1:<PORT>` to record the baseline `view_height`.
3. Prompts you to **zoom out** (scroll down) with the physical mouse wheel over the canvas, then records `view_height` and the zoom-out ratio.
4. Prompts you to **zoom in** (scroll up) with the physical mouse wheel, then records `view_height` and the ratio relative to the baseline.
5. Saves the recorded `view` snapshots to `/tmp/axialcad-zoom-repro-<timestamp>.log` and cleanly exits `cadcraft`.
