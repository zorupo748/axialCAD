#!/usr/bin/env python3
"""Repeatable stress test of a running axialCAD through its control channel.

    python3 -I scripts/stress-bench.py /path/to/axialcad

It starts that binary with a throwaway HOME (your settings and drawings are not touched), in a
hidden Hyprland workspace when there is one, builds the stress drawing in a new document, prints
the time and size of each step, and closes it.
"""
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

PORT = int(os.environ.get("BENCH_PORT", "47931"))


def app_pids():
    found = subprocess.run(["pgrep", "-f", "--", f"--control {PORT}$"], capture_output=True, text=True).stdout.split()
    return [int(p) for p in found if int(p) != os.getpid()]


def start(exe, home):
    env = {"HOME": home, "XDG_CONFIG_HOME": f"{home}/config", "XDG_DATA_HOME": f"{home}/data", "XDG_CACHE_HOME": f"{home}/cache"}
    command = " ".join(["env", *(f"{k}={v}" for k, v in env.items()), exe, "--control", str(PORT)])
    if shutil.which("hyprctl"):
        lua = f'hl.dsp.exec_cmd("{command}", {{ workspace = "special:axbench silent" }})'
        if subprocess.run(["hyprctl", "dispatch", lua], capture_output=True, text=True).stdout.strip() == "ok":
            return
    subprocess.Popen([exe, "--control", str(PORT)], env={**os.environ, **env}, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


class App:
    def __init__(self):
        self.token_file = os.path.join(os.environ["XDG_RUNTIME_DIR"], f"cadcraft-control-{PORT}.token")
        self.n = 0
        for _ in range(300):
            try:
                socket.create_connection(("127.0.0.1", PORT), timeout=1).close()
                if os.path.exists(self.token_file):
                    time.sleep(2)
                    return
            except OSError:
                pass
            time.sleep(0.1)
        raise SystemExit("the application did not open its control channel")

    def call(self, method, params=None, timeout=600):
        """(seconds, reply bytes, reply)"""
        self.n += 1
        with open(self.token_file) as f:
            token = f.read().strip()
        with socket.create_connection(("127.0.0.1", PORT), timeout=timeout) as s:
            stream = s.makefile("rwb")
            stream.write((json.dumps({"id": self.n, "method": method, "params": params or {}, "token": token}) + "\n").encode())
            stream.flush()
            t = time.time()
            try:
                line = stream.readline()
            except OSError:
                return time.time() - t, 0, {"ok": False, "error": f"no reply in {timeout} s"}
        return time.time() - t, len(line), json.loads(line)

    def run(self, command, **params):
        t, size, reply = self.call("engine.execute", {"command": command, "params": params})
        if not reply.get("ok"):
            raise RuntimeError(f"{command}: {reply.get('error')}")
        return t, size, reply["result"]

    def count(self):
        return self.run("drawing.inspect", entities=False)[2]["entityCount"]


def line(label, value):
    print(f"{label:52} {value}", flush=True)


def step(app, label, command, **params):
    before = app.count()
    try:
        t, _, _ = app.run(command, **params)
    except RuntimeError as e:
        line(label, f"FAILED: {e}")
        return None
    line(label, f"{t:8.2f} s   {app.count() - before:+6} objects")
    return t


def handles(app):
    """Every handle of the drawing, whatever the version's paging."""
    out, offset = [], 0
    while True:
        r = app.run("entities", limit=1_000_000, offset=offset)[2]
        out += [e["handle"] for e in r["entities"]]
        offset = r.get("nextOffset")
        if not offset:
            return out


def newest(app, before):
    return [h for h in handles(app) if h not in before]


def bench(app):
    last = lambda r: r["handle"]
    cylinder = lambda x, y, radius, height, z=0: last(app.run("solid.cylinder", center=[x, y, z], radius=radius, height=height)[2])
    box = lambda origin, size: last(app.run("solid.box", origin=origin, size=size)[2])

    # Levels (separate copies).
    h = box([-2000, 0, 0], [10, 10, 5])
    step(app, "arrayrect 28 levels, not associative", "arrayrect", handles=[h], rows=1, cols=1, levels=28, levelSpacing=20, associative=False)
    h = cylinder(-1500, 0, 3, 5)
    step(app, "arraypolar 60 x 5 levels, not associative", "arraypolar", handles=[h], center=[-1400, 0], count=60, levels=5, levelSpacing=70,
         associative=False)
    # Reply sizes for one solid.
    h = cylinder(-1000, 0, 10, 5)
    line("properties of one cylinder, reply", f"{app.run('properties', handles=[h])[1]:,} bytes")

    # Disc with 72 holes.
    disc = cylinder(0, -2000, 300, 10)
    hole = cylinder(250, -2000, 8, 30, -10)
    before = set(handles(app)) - {hole}
    step(app, "arraypolar 72 holes", "arraypolar", handles=[hole], center=[0, -2000], count=72, associative=False)
    step(app, "subtract the 72 holes from the disc", "subtract", **{"from": [disc], "remove": newest(app, before)})

    # Arrays of solids.
    h = box([0, 2000, 0], [8, 8, 20])
    step(app, "arrayrect 1,000 prisms", "arrayrect", handles=[h], rows=25, cols=40, rowSpacing=20, colSpacing=20, associative=False)
    h = cylinder(2000, 2000, 3, 10)
    step(app, "arrayrect 6,000 cylinders", "arrayrect", handles=[h], rows=60, cols=100, rowSpacing=10, colSpacing=10, associative=False)

    # Plate with 200 holes, in the now heavy drawing.
    plate = box([0, 0, 0], [1000, 750, 10])
    hole = cylinder(40, 40, 12, 30, -10)
    before = set(handles(app)) - {hole}
    step(app, "arrayrect 200 drills", "arrayrect", handles=[hole], rows=10, cols=20, rowSpacing=70, colSpacing=48, associative=False)
    step(app, "subtract the 200 drills from the plate", "subtract", **{"from": [plate], "remove": newest(app, before)})

    line("objects in the drawing", f"{app.count():,}")
    for label, method, params in [
        ("inspect_drawing", "drawing.inspect", {}),
        ("query_entities", "engine.execute", {"command": "entities", "params": {}}),
    ]:
        t, size, _ = app.call(method, params)
        line(f"{label}, reply", f"{t:8.2f} s   {size:,} bytes")
    for label, method in [("screenshot with the window hidden", "ui.screenshot"), ("render", "ui.render")]:
        t, _, reply = app.call(method, timeout=75)
        line(label, f"{t:8.2f} s   {'ok' if reply.get('ok') else reply.get('error')}")


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    if app_pids():
        raise SystemExit(f"something already listens for --control {PORT}; set BENCH_PORT")
    home = tempfile.mkdtemp(prefix="axialcad-bench-")
    try:
        start(os.path.realpath(sys.argv[1]), home)
        bench(App())
    finally:
        for sig in (signal.SIGTERM, signal.SIGKILL):
            for pid in app_pids():
                os.kill(pid, sig)
            time.sleep(1)
        shutil.rmtree(home, ignore_errors=True)


main()
