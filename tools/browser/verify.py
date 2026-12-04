#!/usr/bin/env python3
"""Build the Wasm guest, observe it in headless Chromium and check the observations."""
import argparse
import hashlib
import json
import os
import platform
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
TARGET = "wasm32-unknown-unknown"
BROWSER_NAMES = ("google-chrome", "chromium", "chromium-browser")
MAC_CHROME = Path("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def checked(actual, expected, label):
    if actual != expected:
        raise ValueError(f"{label}: expected {expected!r}, observed {actual!r}")


def browser_path(explicit):
    candidates = [explicit] if explicit else [str(MAC_CHROME), *BROWSER_NAMES]
    for candidate in candidates:
        executable = shutil.which(candidate)
        if executable:
            return executable
    raise ValueError("Cannot find Chrome/Chromium. Pass --browser /path/to/executable.")


def run_page(browser, routes, benchmark, scratch):
    # Serve only the named inputs, never the workspace or browser profile.
    class Page(BaseHTTPRequestHandler):
        def do_GET(self):
            resource = routes.get(self.path.split("?", 1)[0])
            if resource is None:
                self.send_error(404)
                return
            content_type, data = resource
            self.send_response(200)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_POST(self):
            size = int(self.headers.get("Content-Length", "0"))
            origin = f"http://127.0.0.1:{self.server.server_port}"
            if self.path != "/result" or self.headers.get("Origin") != origin or not 0 < size < 2**20:
                self.send_error(403)
                return
            self.server.result = json.loads(self.rfile.read(size))
            self.send_response(204)
            self.end_headers()

        def log_message(self, *_):
            pass

    with HTTPServer(("127.0.0.1", 0), Page) as server:
        server.timeout = 0.25
        server.result = None
        url = f"http://127.0.0.1:{server.server_port}/" + ("?benchmark" if benchmark else "")
        args = [browser, "--headless=new", "--disable-gpu", "--disable-background-networking",
                "--no-first-run", "--no-default-browser-check",
                f"--user-data-dir={scratch / 'profile'}", url]
        with (scratch / "browser.log").open("w+") as log:
            proc = subprocess.Popen(args, stdout=log, stderr=log)
            try:
                deadline = time.monotonic() + 90
                while server.result is None:
                    if proc.poll() is not None or time.monotonic() >= deadline:
                        log.seek(0)
                        raise ValueError("Browser exited or timed out before posting results. "
                                         + log.read()[-1500:])
                    server.handle_request()
                return server.result
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()


def validate(report, fixture, trace, model):
    require("error" not in report, str(report.get("error")))
    parity = report["parity"]
    layer = model[fixture["offset"]:fixture["offset"] + fixture["length"]]
    checked(hashlib.sha256(layer).hexdigest(), fixture["layer_sha256"], "layer digest")
    rows = [struct.unpack_from("96b", layer, i * 100 + 4) for i in range(96)]
    expected = [r[0] * 127 for r in rows]
    expected.extend(sum((1 if i % 2 == 0 else -1) * 127 * w for i, w in enumerate(r)) for r in rows)
    expected.extend([0] * 96)
    for run in ("first", "second"):
        checked(parity[run], expected, f"{run} projection")
    for key, value in {"imports": 1, "tile_loads": 72, "weight_bytes": 18432}.items():
        checked(parity["two_submissions"][key], value, key)

    frames = report["frames"]
    by_sample = {(s["hz"], s["tick"]): s for s in frames}
    expected_keys = {(hz, tick) for hz in (1, 10, 60) for tick in range(0, 601, 600 // hz)}
    checked(set(by_sample), expected_keys, "sample coverage")
    checked(len(frames), len(expected_keys), "sample count")
    positions = trace["positions"]
    for (hz, tick), frame in by_sample.items():
        prev_tick = tick - 600 // hz
        expected_tiles = set()
        for first, second in zip(positions, positions[1:]):
            if prev_tick < second["tick"] <= tick:
                expected_tiles.update((p["column"], p["row"]) for p in (first, second))
        checked(frame["dirty_count"], len(expected_tiles) if tick else 80 * 45, f"dirty count {hz}/{tick}")
        if tick:
            checked({tuple(t) for t in frame["dirty_tiles"]}, expected_tiles, f"dirty tiles {hz}/{tick}")
        if tick in (0, 20, 40, 60, 600):
            state = next(p for p in reversed(positions) if tick >= p["tick"])
            digest = trace["rgba_frame_sha256"][state["frame"]]
            checked(frame["frame_sha256"], digest, f"canvas frame {hz}/{tick}")
            if hz == 60 and tick == 20:
                checked(frame["restored_frame_sha256"], digest, "restored frame")
                checked({tuple(t) for t in frame["restored_tiles"]}, expected_tiles, "restored dirty tiles")
    # Keep evidence compact after checking all 576 output values and 74 presentations.
    for run in ("first", "second"):
        parity[run + "_sha256"] = hashlib.sha256(struct.pack("<288i", *parity.pop(run))).hexdigest()
    report["samples_checked"] = len(frames)
    report["frames"] = [f for f in frames if "frame_sha256" in f]


def cpu_model():
    if sys.platform == "darwin":
        result = subprocess.run(["sysctl", "-n", "machdep.cpu.brand_string"],
                                text=True, capture_output=True)
        if result.returncode == 0 and result.stdout.strip():
            return result.stdout.strip()
    cpuinfo = Path("/proc/cpuinfo")
    if cpuinfo.is_file():
        for line in cpuinfo.read_text().splitlines():
            key, _, value = line.partition(":")
            if key.strip() == "model name" and value.strip():
                return value.strip()
    return platform.processor() or platform.machine()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", type=Path, default=ROOT.parent / "tiny-rs-livive-net/dos/TINY.BIN")
    parser.add_argument("--browser", help="Chrome or Chromium executable")
    parser.add_argument("--benchmark", action="store_true", help="also time all batches and paced presentations")
    parser.add_argument("--output", type=Path, help="save a JSON copy of the successful report")
    args = parser.parse_args()
    browser = browser_path(args.browser)
    require(args.model.is_file(), "Cannot find pinned model. Pass --model /path/to/TINY.BIN.")
    model = args.model.read_bytes()
    fixture = json.loads((ROOT / "fixtures/tiny-wq0.json").read_text())
    trace = json.loads((ROOT / "fixtures/checkers-replay.json").read_text())
    checked(hashlib.sha256(model).hexdigest(), fixture["model_sha256"], "model digest")
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    if not target_dir.is_absolute():
        target_dir = ROOT / target_dir
    build = ["cargo", "build", "--release", "--locked", "--offline", "--target", TARGET,
             "--target-dir", str(target_dir), "-p", "lodolite-browser"]
    subprocess.run(build, cwd=ROOT, check=True, stdout=sys.stderr)
    binary = (target_dir / TARGET / "release/lodolite_browser.wasm").read_bytes()
    routes = {"/": ("text/html", (HERE / "index.html").read_bytes()),
              "/run.js": ("text/javascript", (HERE / "run.js").read_bytes()),
              "/tensor.json": ("application/json", json.dumps(fixture).encode()),
              "/checkers.json": ("application/json", json.dumps(trace).encode()),
              "/model": ("application/octet-stream", model),
              "/core.wasm": ("application/wasm", binary)}
    with tempfile.TemporaryDirectory() as scratch:
        report = run_page(browser, routes, args.benchmark, Path(scratch))
    validate(report, fixture, trace, model)
    checked(report["wasm_sha256"], hashlib.sha256(binary).hexdigest(), "executed Wasm")
    checked(report["mode"], "benchmark" if args.benchmark else "quick", "mode")
    if args.benchmark:
        checked([r["batch"] for r in report["tensor"]], [1, 2, 7, 16, 17, 128], "benchmark batches")
        checked([r["requested_hz"] for r in report["raster"]], [10, 1, 60], "paced rates")
    report.update(browser=subprocess.check_output([browser, "--version"], text=True).strip(),
                  machine=platform.platform(), rustc=subprocess.check_output(["rustc", "--version"], text=True).strip())
    report.update(cpu_model=cpu_model(), build={"profile": "release", "target": TARGET, "command": build},
                  workloads={
                      "tensor": {"artifact": "Tiny 2.1 TNY2", "layer": fixture["layer"],
                                 "layer_sha256": fixture["layer_sha256"], "shape": [96, 96]},
                      "raster": {"trace": "Checkers replay", "surface_rgba8": [1280, 720],
                                 "trace_sha256": hashlib.sha256((ROOT / "fixtures/checkers-replay.json").read_bytes()).hexdigest()},
                  })
    data = json.dumps(report, indent=2)
    if args.output:
        args.output.write_text(data + "\n")
    print(data)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as exc:
        sys.exit(str(exc))
