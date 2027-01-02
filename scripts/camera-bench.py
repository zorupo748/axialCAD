#!/usr/bin/env python3
"""Repeatable camera benchmark: orbit, pan and zoom over 1,000, 7,000 and 20,000 solids.

    python3 -I scripts/camera-bench.py /path/to/axialcad [solids ...]

It runs that binary with a throwaway HOME on a private virtual KWin screen (1920x1080, the real
GPU, nothing shown on yours), drives `ui.cameraBench` and prints the figures of `ui.inspect`.
Without kwin_wayland, or with BENCH_ON_SCREEN=1, the window opens on your own screen. Set BENCH_PORT for another port.
"""
import contextlib
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

PORT = int(os.environ.get("BENCH_PORT", "47933"))
DISPLAY_NAME = f"axbench-{PORT}"
FRAMES = int(os.environ.get("BENCH_FRAMES", "360"))
# The window the figures are taken at: a full-HD screen unless BENCH_SIZE says otherwise.
WIDTH, HEIGHT = (int(v) for v in os.environ.get("BENCH_SIZE", "1920x1080").split("x"))


class App:
    def __init__(self, process):
        self.token_file = os.path.join(os.environ["XDG_RUNTIME_DIR"], f"cadcraft-control-{PORT}.token")
        self.n = 0
        for _ in range(600):
            if process.poll() is not None:
                break
            try:
                socket.create_connection(("127.0.0.1", PORT), timeout=1).close()
                if os.path.exists(self.token_file):
                    time.sleep(2)
                    return
            except OSError:
                pass
            time.sleep(0.1)
        raise SystemExit("the application did not open its control channel")

    def call(self, method, params=None, timeout=900):
        self.n += 1
        with open(self.token_file) as f:
            token = f.read().strip()
        with socket.create_connection(("127.0.0.1", PORT), timeout=timeout) as s:
            stream = s.makefile("rwb")
            stream.write((json.dumps({"id": self.n, "method": method, "params": params or {}, "token": token}) + "\n").encode())
            stream.flush()
            reply = json.loads(stream.readline())
        if not reply.get("ok"):
            raise RuntimeError(f"{method} {params}: {reply.get('error')}")
        return reply.get("result")

    def run(self, command, **params):
        return self.call("engine.execute", {"command": command, "params": params})

    def perf(self):
        return self.call("ui.inspect")["perf"]

    def settle(self):
        """Wait until nothing is being built."""
        for _ in range(900):
            if not self.perf()["building"]:
                return
            time.sleep(0.5)
        raise RuntimeError("the view never finished building")


def build(app, solids):
    """`solids` cylinders, 100 to a row, in Shaded with Edges seen from the south-west."""
    app.run("new")
    done = 0
    while done < solids:
        block = min(1000, solids - done)
        rows = block // 100
        y = done // 100 * 55
        handle = app.run("solid.cylinder", center=[0, y, 0], radius=18, height=120)["handle"]
        app.run("arrayrect", handles=[handle], rows=rows, cols=100, rowSpacing=55, colSpacing=55, associative=False)
        done += block
    app.run("vscurrent", style="Shaded with Edges")
    app.run("view.swiso")
    app.call("ui.resize", {"width": WIDTH, "height": HEIGHT})
    time.sleep(2)
    app.run("zoom", option="extents")


def show(value):
    return "     -" if value is None else f"{value:6.1f}"


def parts(app):
    """What each part of the 3D pass costs while orbiting, and the same at half resolution."""
    print(f"{'orbit without':16} {'gpu p50':>8} {'gpu p95':>8}   {'faces':>6} {'edges':>6} {'silh.':>6}  (p50 by part)")
    for label, off in [("nothing", {}), ("faces", {"noFaces": True}), ("edges", {"noEdges": True}),
                       ("silhouettes", {"noSilhouettes": True}), ("half resolution", {"halfResolution": True})]:
        app.call("ui.cameraBench", {"motion": "orbit", "frames": FRAMES, **off})
        while True:
            time.sleep(2)
            report = app.perf()["cameraBench"]
            if report and not report.get("running"):
                break
        gpu = report["gpuMs"] or {}
        by = report.get("gpuPartsMs") or {"faces": None, "edges": None, "silhouettes": None}
        print(f"{label:16} {show(gpu.get('p50')):>8} {show(gpu.get('p95')):>8}   "
              + " ".join(show((by[k] or {}).get("p50")) for k in ["faces", "edges", "silhouettes"]), flush=True)


def bench(app, solids):
    started = time.time()
    build(app, solids)
    built = time.time() - started
    app.settle()
    first = app.perf()
    print(f"\n{solids:,} solids: {first['triangles']:,} triangles, {first['lines']:,} lines, created in {built:.0f} s; "
          f"{first['adapter']} ({first['backend']})")
    print(f"window {app.call('ui.inspect').get('window')}, drawn at zoom extents: {first.get('drawnTriangles', first['triangles']):,} triangles, {first.get('drawnLines', first['lines']):,} lines")
    print(f"{'motion':7} {'frame ms p50':>13} {'p95':>6} {'max':>6} {'cpu p95':>8} {'gpu p50':>8} {'p95':>6} {'prepare max':>12} {'upload max':>11} {'rebuilds':>9} {'revisions':>9}")
    for motion in ["orbit", "pan", "zoom"]:
        measure(app, motion, motion)
    if os.environ.get("BENCH_PARTS"):
        parts(app)
    # One solid edited, then selected, while the view turns: the max is the worst stall.
    one = app.run("entities", limit=1)["entities"][0]["handle"]
    measure(app, "edit", "orbit", lambda: app.run("move", handles=[one], **{"from": [0, 0], "to": [5, 5]}))
    measure(app, "select", "orbit", lambda: app.run("select", handles=[one]))


def measure(app, label, motion, meanwhile=None):
    app.call("ui.cameraBench", {"motion": motion, "frames": FRAMES})
    if meanwhile:
        time.sleep(1.5)
        meanwhile()
    while True:
        time.sleep(2)
        report = app.perf()["cameraBench"]
        if report and not report.get("running"):
            break
    interval, gpu, cpu = report["intervalMs"], report["gpuMs"] or {}, report["cpuMs"]
    print(f"{label:7} {show(interval['p50']):>13} {show(interval['p95'])} {show(interval['max'])} {show(cpu['p95']):>8} {show(gpu.get('p50')):>8} {show(gpu.get('p95'))} "
          f"{show(report['prepareMs']['max']):>12} {show(report['uploadMs']['max']):>11} {report['meshRebuilds']:>9} {report['revisionChanges']:>9}", flush=True)
    app.settle()


def stop(process):
    if process and process.poll() is None:
        os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(10)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)


def wait_for_compositor(path):
    for _ in range(300):
        try:
            with socket.socket(socket.AF_UNIX) as s:
                s.connect(path)
            return
        except OSError:
            time.sleep(0.1)
    raise SystemExit("the virtual screen did not start")


@contextlib.contextmanager
def running(exe):
    """axialCAD on its private screen, with a throwaway HOME."""
    home = tempfile.mkdtemp(prefix="axialcad-camera-")
    env = {**os.environ, "HOME": home, "XDG_CONFIG_HOME": f"{home}/config", "XDG_DATA_HOME": f"{home}/data",
           "XDG_CACHE_HOME": f"{home}/cache"}
    screen = app = None
    log = open(os.environ["BENCH_LOG"], "ab") if os.environ.get("BENCH_LOG") else subprocess.DEVNULL
    quiet = {"stdout": log, "stderr": log, "start_new_session": True}
    try:
        if not os.environ.get("BENCH_ON_SCREEN") and shutil.which("kwin_wayland") and shutil.which("dbus-run-session"):
            path = os.path.join(os.environ["XDG_RUNTIME_DIR"], DISPLAY_NAME)
            # A socket left by an earlier run would pass for this one.
            for left in (path, path + ".lock"):
                if os.path.exists(left):
                    os.remove(left)
            screen = subprocess.Popen(["dbus-run-session", "kwin_wayland", "--virtual", "--no-lockscreen", "--width", "1920",
                                       "--height", "1080", "--socket", DISPLAY_NAME], env=env, **quiet)
            wait_for_compositor(path)
            env["WAYLAND_DISPLAY"] = DISPLAY_NAME
            env.pop("DISPLAY", None)
        app = subprocess.Popen([os.path.realpath(exe), "--control", str(PORT)], env=env, **quiet)
        yield App(app)
    finally:
        stop(app)
        stop(screen)
        shutil.rmtree(home, ignore_errors=True)


def main():
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    sizes = [int(a) for a in sys.argv[2:]] or [1000, 7000, 20000]
    with running(sys.argv[1]) as control:
        for solids in sizes:
            bench(control, solids)


if __name__ == "__main__":
    main()
