#!/usr/bin/env python3
"""How far axialCAD goes on this computer, in one command (Linux).

    python3 -I scripts/limits-bench.py /path/to/axialcad [solids ...]

It runs that binary with a throwaway HOME on a private virtual KWin screen (see camera-bench.py),
draws ever more solids, and stops at the first size this computer can no longer hold: the 3D pass
over a 60 Hz frame while the view moves, more than half the memory in use, more than ten
minutes to draw it, or a saved drawing that does not open again. The results go to a folder of their own for each computer,
docs/benchmarks/limits/<processor>--<graphics>/, as <date>-<time>.json; LIMITS_DIR moves them.

BENCH_SIZE (1920x1080), BENCH_FRAMES and BENCH_PORT are those of camera-bench.py.
"""
import importlib.util
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.dont_write_bytecode = True
_spec = importlib.util.spec_from_file_location("camera_bench", os.path.join(HERE, "camera-bench.py"))
camera = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(camera)

SIZES = [1000, 2000, 5000, 10000, 20000, 40000, 80000]
FRAME_MS = 1000 / 60
MAX_BUILD_S = 600
MOTIONS = ["orbit", "pan", "zoom"]


def field(path, name):
    with open(path) as f:
        for line in f:
            if line.startswith(name):
                return line.split(":", 1)[1].strip()
    return ""


def resident_mib(exe):
    """Memory of the application and of the processes it started (the solid kernel)."""
    found = subprocess.run(["pgrep", "-f", "--", f"{exe} --control {camera.PORT}$"], capture_output=True, text=True).stdout.split()
    total, pending = 0, [int(p) for p in found]
    while pending:
        pid = pending.pop()
        try:
            total += int(field(f"/proc/{pid}/status", "VmRSS").split()[0])
            for task in os.listdir(f"/proc/{pid}/task"):
                with open(f"/proc/{pid}/task/{task}/children") as f:
                    pending.extend(int(p) for p in f.read().split())
        except (OSError, IndexError, ValueError):
            pass
    return total // 1024


def slug(text):
    text = re.sub(r"\((r|tm)\)|\bcpu\b|\bprocessor\b|@.*$", "", text.lower())
    return re.sub(r"[^a-z0-9]+", "-", text).strip("-")[:60] or "unknown"


def timed(action):
    started = time.time()
    action()
    return round(time.time() - started, 2)


def orbit_report(app, motion):
    app.call("ui.cameraBench", {"motion": motion, "frames": camera.FRAMES})
    while True:
        time.sleep(1)
        report = app.perf()["cameraBench"]
        if report and not report.get("running"):
            return report


def step(exe, solids, scratch):
    """One size, in an application of its own so that memory is its own."""
    with camera.running(exe) as app:
        result = {"solids": solids, "draw_s": timed(lambda: camera.build(app, solids))}
        app.settle()

        def restyle(style):
            app.run("vscurrent", style=style)
            time.sleep(0.05)
            app.settle()

        restyle("Shaded")
        result["scene_s"] = timed(lambda: restyle("Shaded with Edges"))
        inspected = app.call("ui.inspect")
        result["machine"] = {"adapter": inspected["perf"]["adapter"], "backend": inspected["perf"]["backend"]}
        result["build"] = inspected.get("build")
        result["window"] = inspected.get("window")
        for motion in MOTIONS:
            report = orbit_report(app, motion)
            result[motion] = {
                "gpu_p95_ms": (report["gpuMs"] or {}).get("p95"),
                "interval_p95_ms": (report["intervalMs"] or {}).get("p95"),
                "cpu_p95_ms": (report["cpuMs"] or {}).get("p95"),
            }
        result["memory_mib"] = resident_mib(os.path.realpath(exe))
        drawing = os.path.join(scratch, f"{solids}.dxf")
        result["save_s"] = timed(lambda: app.run("saveas", path=drawing))
        result["file_mib"] = round(os.path.getsize(drawing) / 2**20, 1)
        try:
            result["open_s"] = timed(lambda: app.run("open", path=drawing))
        except RuntimeError as error:  # what was measured until here still counts
            result["open_s"], result["open_failed"] = None, str(error)
        os.remove(drawing)
        return result


def limits_passed(result, memory_mib):
    """Which of the limits `result` is over."""
    over = []
    slow = [m for m in MOTIONS if (result[m]["gpu_p95_ms"] or 0) > FRAME_MS]
    if slow:
        over.append("3D pass over a 60 Hz frame: " + ", ".join(slow))
    if result["memory_mib"] > memory_mib / 2:
        over.append("more than half the memory")
    if result["draw_s"] > MAX_BUILD_S:
        over.append("more than ten minutes to draw")
    if result.get("open_failed"):
        over.append("the saved drawing does not open again")
    return over


def main():
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    exe = sys.argv[1]
    sizes = [int(a) for a in sys.argv[2:]] or SIZES
    memory_mib = int(field("/proc/meminfo", "MemTotal").split()[0]) // 1024
    machine = {"processor": field("/proc/cpuinfo", "model name"), "threads": os.cpu_count(), "memory_mib": memory_mib,
               "system": f"{platform.system()} {platform.release()}"}
    steps, path = [], None
    scratch = tempfile.mkdtemp(prefix="axialcad-limits-")
    started = time.strftime("%Y-%m-%d-%H%M%S")
    print(f"{'solids':>7} {'draw s':>7} {'scene s':>8} {'orbit':>6} {'pan':>6} {'zoom':>6} (gpu p95 ms) {'MiB':>6} {'save s':>7} {'open s':>7}")
    try:
        for solids in sizes:
            try:
                result = step(exe, solids, scratch)
            except (Exception, SystemExit) as error:  # the failure is the result
                result = {"solids": solids, "failed": str(error)}
            steps.append(result)
            machine.update(result.pop("machine", {}))
            over = [result["failed"]] if "failed" in result else limits_passed(result, memory_mib)
            result["over"] = over
            if "failed" not in result:
                print(f"{solids:7} {result['draw_s']:7} {result['scene_s']:8} "
                      + " ".join(camera.show(result[m]["gpu_p95_ms"]) for m in MOTIONS)
                      + f"              {result['memory_mib']:6} {result['save_s']:7} {result['open_s'] or 'no':>7}", flush=True)
            # Written after every size, so that a crash keeps what was measured.
            if path is None:
                root = os.environ.get("LIMITS_DIR") or os.path.join(HERE, "..", "docs", "benchmarks", "limits")
                folder = os.path.join(root, f"{slug(machine['processor'])}--{slug(machine.get('adapter') or 'unknown')}")
                os.makedirs(folder, exist_ok=True)
                path = os.path.normpath(os.path.join(folder, f"{started}.json"))
            with open(path, "w") as f:
                json.dump({"machine": machine, "steps": steps}, f, indent=1)
                f.write("\n")
            if over:
                print(f"limit at {solids:,} solids: {'; '.join(over)}")
                break
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    print(f"results: {path}")


if __name__ == "__main__":
    main()
