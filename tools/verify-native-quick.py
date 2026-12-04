#!/usr/bin/env python3
"""Compare real native tensor and raster observations against the pinned fixtures."""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "fixtures"
WIDTH = 96
NAMES = ("zero", "unit", "alternating")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def check(label, actual, expected):
    if actual != expected:
        raise ValueError(f"{label}: expected {expected}, observed {actual}")


def run_example(package, example, arguments, commands):
    cmd = ["cargo", "run", "--release", "--locked", "--offline", "--quiet",
           "-p", package, "--example", example, "--", *map(str, arguments)]
    commands.append(cmd)
    result = subprocess.run(cmd, cwd=ROOT, text=True, stdout=subprocess.PIPE,
                            check=True, timeout=180)
    return [json.loads(line) for line in result.stdout.splitlines()]


def tensor_check(model, tmp, commands):
    fixture = json.loads((FIXTURES / "tiny-wq0.json").read_text())
    data = model.read_bytes()
    check("model digest", sha(data), fixture["model_sha256"])
    layer = data[fixture["offset"]:fixture["offset"] + fixture["length"]]
    check("projection digest", sha(layer), fixture["layer_sha256"])
    weights = [row[1:] for row in struct.iter_unpack("<f96b", layer)]
    vectors = [[0] * WIDTH, [1] + [0] * 95, [1, -1] * 48]
    raw = tmp / "inputs.f32le"
    raw.write_bytes(b"".join(struct.pack("<96f", *row) for row in vectors))
    expected = [[sum(127 * a * w for a, w in zip(x, row)) for row in weights]
                for x in vectors]
    flat = sum(expected, [])
    hashes = [sha(struct.pack("<96i", *row)) for row in expected]
    check("scalar oracle", dict(zip(NAMES, hashes)), fixture["i32_le_output_sha256"])
    rows = run_example("lodolite-quant", "observe_tensor", [model, raw], commands)
    by_case = {r["case"]: r for r in rows}
    labels = ["batch-1", "batch-2", "single-0", "single-1", "single-2",
              "checkpoint-7", "restored-7", "checkpoint-389", "restored-389"]
    check("tensor observations", sorted(r["case"] for r in rows), sorted(labels))
    compared = {}
    for name in labels:
        r = by_case[name]
        if name.startswith("checkpoint"):
            tick = int(name.split("-")[1])
            check(f"{name} cycles", r["cycles"], tick)
            check(f"{name} completed tiles", r["tile_loads"], 0 if tick == 7 else 8)
            check(f"{name} partial sums present", any(r["output"]), tick != 7)
            continue
        batch = 1 if name.startswith("single") else 3
        count = 2 if name == "batch-2" else 1
        sums = expected[int(name.split("-")[1])] if batch == 1 else flat
        check(f"{name} output length", len(r["output"]), len(sums))
        for idx, (got, want) in enumerate(zip(r["output"], sums)):
            check(f"{name} output[{idx}]", got, want)
        cycles = (batch + 47) * 36
        remaining = cycles - int(name.split("-")[1]) if name.startswith("restored") else cycles
        counters = dict(cycles=cycles*count, compute_cycles=(batch+31)*36*count,
                        imports=1, tile_loads=36*count, weight_bytes=9216*count,
                        steps=remaining)
        for field, want in counters.items():
            check(f"{name} {field}", r[field], want)
        actual_hash = sha(struct.pack(f"<{len(sums)}i", *r["output"]))
        compared[name] = {"expected": counters, "observed": {k: r[k] for k in counters},
                          "i32_values_compared": len(sums),
                          "expected_i32_sha256": sha(struct.pack(f"<{len(sums)}i", *sums)),
                          "observed_i32_sha256": actual_hash}
    return fixture["model_sha256"], {"cases": compared, "checkpoint_ticks": [7, 389]}


def tile_set(rects):
    tiles = set()
    for x, y, w, h in rects:
        if min(x, y) < 0 or min(w, h) <= 0 or x+w > 1280 or y+h > 720 or any(
                n % 16 for n in (x, y, w, h)):
            raise ValueError(f"invalid dirty rectangle {x,y,w,h}")
        tiles.update((col, row) for row in range(y//16, (y+h)//16)
                     for col in range(x//16, (x+w)//16))
    return tiles


def raster_check(tmp, commands):
    fixture = json.loads((FIXTURES / "checkers-replay.json").read_text())
    hashes = fixture["rgba_frame_sha256"]
    moves = fixture["positions"]
    rows = run_example("lodolite-raster", "observe_raster", [tmp], commands)
    ticks = {"60hz": [0, 10, 20, 30, 40, 60, 600], "10hz": [0, 60, 600],
             "1hz": [0, 600], "restored": [20, 30, 40, 60, 600]}
    check("raster observations", sorted((r["stream"], r["tick"]) for r in rows),
          sorted((stream, tick) for stream, samples in ticks.items() for tick in samples))
    previous = {"60hz": -1, "10hz": -1, "1hz": -1, "restored": 10}
    checked = []
    for r in rows:
        stream, tick = r["stream"], r["tick"]
        name = f"{stream} tick {tick}"
        state = max(i for i,m in enumerate(moves) if m["tick"] <= tick)
        digest = hashes[moves[state]["frame"]]
        frame = (tmp / r["file"]).read_bytes()
        check(f"{name} frame length", len(frame), 1280*720*4)
        actual = sha(frame)
        check(f"{name} frame digest", actual, digest)
        dirty = set()
        if tick == 0:
            dirty = {(x,y) for x in range(80) for y in range(45)}
        else:
            for i, move in enumerate(moves[1:], 1):
                if previous[stream] < move["tick"] <= tick:
                    dirty.update((m["column"],m["row"]) for m in moves[i-1:i+1])
        actual_tiles = tile_set(r["dirty"])
        if actual_tiles != dirty:
            raise ValueError(f"{name}: missing tiles {sorted(dirty-actual_tiles)[:8]}, "
                             f"extra tiles {sorted(actual_tiles-dirty)[:8]}")
        previous[stream] = tick
        # Each sprite contains 80 opaque pixels, each move also restores one 16x16 square.
        writes = 1280*720 + 128*128 + 80 + state*(256+80)
        check(f"{name} raster writes", r["pixels_written"], writes)
        checked.append(dict(stream=stream, tick=tick, expected_sha256=digest,
                            observed_sha256=actual, dirty_tiles_compared=len(dirty),
                            pixels_written=writes))
    return {"restored_before_present_tick": 20, "observations": checked}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", type=Path, default=ROOT.parent / "tiny-rs-livive-net/dos/TINY.BIN")
    parser.add_argument("--output", "--evidence", type=Path,
                        help="write JSON evidence to this file (default: stdout)")
    args = parser.parse_args()
    commands = []
    if not args.model.is_file():
        raise ValueError(f"Missing model {args.model}. Pass --model /path/to/TINY.BIN")
    with tempfile.TemporaryDirectory(prefix="lodolite-native-") as directory:
        tmp = Path(directory)
        model_hash, tensor = tensor_check(args.model.resolve(), tmp, commands)
        raster = raster_check(tmp, commands)
    result = dict(status="pass", model_sha256=model_hash, commands=commands,
                  tensor=tensor, raster=raster)
    output = json.dumps(result, indent=2) + "\n"
    if args.output:
        args.output.write_text(output)
        print(f"PASS native tensor, raster and restore; evidence {args.output}")
    else:
        print(output, end="")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, struct.error, subprocess.SubprocessError) as error:
        sys.exit(f"Native quick verification failed: {error}")
