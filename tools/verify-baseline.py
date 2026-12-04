"""Reproduce the Stage 0 fixture oracles and run the pinned Rust test suite."""

import argparse
import hashlib
import json
from pathlib import Path
import platform
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CORE = ROOT / "lodolite-livive-net"
CORE_REV = "f6a0ae829509d4ed1c1631e25a13122eb73e7ad4"
RUST_SOURCES = {
    "math.rs": "82369b8b4b88826e7083369a8a078aaa334fc3def8161efecb3abda3c2e07544",
    "format.rs": "5cc17db81a2eb4920a48ba71068081e05d33f02c7950a436bba867d3abeedd7b",
}


def check_digest(label, data, expected):
    digest = hashlib.sha256(data).hexdigest()
    if digest != expected:
        raise ValueError(f"{label}: expected {expected}, got {digest}")
    print(f"PASS {label} {digest}", flush=True)


def required_file(path, option):
    if not path.is_file():
        raise ValueError(f"Missing {path}. Supply the pinned input with {option}; see --help.")
    return path.read_bytes()


def check_tensor(model):
    fixture = json.loads((ROOT / "fixtures/tiny-wq0.json").read_text())
    check_digest("TINY.BIN", model, fixture["model_sha256"])
    offset = fixture["offset"]
    layer = model[offset:offset + fixture["length"]]
    check_digest("wq[0]", layer, fixture["layer_sha256"])
    # Each table row has a float32 scale followed by 96 signed weights.
    rows = [weights for _, *weights in struct.iter_unpack("<f96b", layer)]
    vectors = {
        "zero": [0] * 96,
        "unit": [127] + [0] * 95,
        "alternating": [127, -127] * 48,
    }
    for name, vector in vectors.items():
        sums = [sum(w * x for w, x in zip(row, vector)) for row in rows]
        check_digest(name, struct.pack("<96i", *sums), fixture["i32_le_output_sha256"][name])


def check_frames():
    fixture = json.loads((ROOT / "fixtures/checkers-replay.json").read_text())
    positions = fixture["positions"]
    expected_trace = [(0, 2, 5), (20, 3, 4), (40, 4, 3)]
    actual_trace = [(p["tick"], p["column"], p["row"]) for p in positions]
    if fixture["ticks_per_second"] != 600 or actual_trace != expected_trace:
        raise ValueError("Checkers fixture differs from the 600-tick/s two-move trace in som.md")
    for position in positions:
        surface = bytearray(bytes.fromhex("101010ff") * (1280 * 720))
        for y in range(128):
            for x in range(128):
                col, row = x // 16, y // 16
                color = "604020ff" if (col + row) % 2 else "e0c080ff"
                if (col, row) == (position["column"], position["row"]):
                    if (2 * (x % 16) - 15) ** 2 + (2 * (y % 16) - 15) ** 2 <= 100:
                        color = "c03030ff"
                offset = 4 * (1280 * y + x)
                surface[offset:offset + 4] = bytes.fromhex(color)
        name = position["frame"]
        check_digest(name, surface, fixture["rgba_frame_sha256"][name])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", type=Path, default=ROOT.parent / "tiny-rs-livive-net/dos/TINY.BIN",
                        help="pinned Tiny 2.1 model (default: sibling tiny-rs-livive-net/dos/TINY.BIN)")
    parser.add_argument("--tiny-core", type=Path, default=ROOT.parent / "xbox-hv/tiny-rs/tiny-core",
                        help="Tiny Rust reference crate (default: sibling xbox-hv/tiny-rs/tiny-core)")
    args = parser.parse_args()
    check_tensor(required_file(args.model, "--model"))
    for source, digest in RUST_SOURCES.items():
        path = args.tiny_core / "src" / source
        check_digest(source, required_file(path, "--tiny-core"), digest)
    check_frames()

    if not (CORE / "Cargo.toml").is_file():
        raise ValueError("Initialize lodolite-livive-net with git submodule update --init")
    revision = subprocess.check_output(["git", "-C", CORE, "rev-parse", "HEAD"], text=True).strip()
    if revision != CORE_REV:
        raise ValueError(f"Expected Lodolite {CORE_REV}, got {revision}")
    status = subprocess.check_output(["git", "-C", CORE, "status", "--porcelain"], text=True)
    if status:
        raise ValueError(f"Baseline requires a clean pinned Lodolite submodule. Inspect git -C {CORE} status")
    print(f"Lodolite {revision}\nPython {platform.python_version()}", flush=True)
    for tool in ["cargo", "rustc"]:
        subprocess.run([tool, "--version"], check=True)
    with tempfile.TemporaryDirectory(prefix="lodolite-baseline-") as target:
        subprocess.run(["cargo", "test", "--locked", "--offline", "--target-dir", target],
                       cwd=CORE, check=True)
    print("PASS Stage 0 baseline")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, struct.error, subprocess.CalledProcessError) as error:
        sys.exit(f"Baseline failed: {error}")
