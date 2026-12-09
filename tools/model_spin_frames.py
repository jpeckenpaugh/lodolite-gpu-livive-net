#!/usr/bin/env python3
"""E0: generic golden-frame tooling for ``LGSP`` model-spin fixtures.

Point this at a fixture directory that contains a compact ``LGSP`` ``.bin`` and
its JSON manifest (camera, animation, frame size). It renders the sequence with
``poc/gles/examples/model_spin.rs``, converts the raw RGBA frames to lossless
PNGs, and pins per-frame raw/PNG SHA-256 plus the concatenated raw sequence hash
in the same JSON. Existing unrelated JSON fields are preserved.

This is a build-time tool. It uses only the Python standard library and Pillow.

Typical use::

    python3 tools/model_spin_frames.py --fixture fixtures/gem-spin --check
    python3 tools/model_spin_frames.py --fixture fixtures/gem-spin --render
    python3 tools/model_spin_frames.py --fixture fixtures/gem-spin \
        --render --determinism

``--check`` never invokes cargo and never needs ``/tmp``: it decodes each
committed PNG back to raw RGBA, hashes it, and compares against the manifest.
PNGs are lossless, so the raw hash is reproducible even after the raw frames are
gone.

When ``--out`` is omitted, PNGs are written to ``<fixture>/frames``. Raw frames
default to ``/tmp/model-spin/<fixture-name>/raw``.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import shutil
import subprocess
import sys
import time
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_FIXTURE = ROOT / "fixtures" / "gem-spin"
DEFAULT_RAW_ROOT = Path("/tmp/model-spin")


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def load_json(path: Path) -> dict:
    with path.open("r", encoding="utf-8") as handle:
        return json.load(handle)


def discover_json(fixture: Path, override: Path | None) -> Path:
    if override is not None:
        return override
    candidates = sorted(fixture.glob("*.json"))
    if not candidates:
        raise SystemExit(f"no JSON manifest found in {fixture}")
    if len(candidates) > 1:
        names = ", ".join(path.name for path in candidates)
        raise SystemExit(
            f"multiple JSON manifests in {fixture}: {names}; pass --json"
        )
    return candidates[0]


def discover_bin(fixture: Path, manifest: dict, override: Path | None) -> Path:
    if override is not None:
        return override
    output = manifest.get("output", {})
    name = output.get("bin") if isinstance(output, dict) else None
    if isinstance(name, str) and name:
        candidate = fixture / name
        if candidate.exists():
            return candidate
    candidates = sorted(fixture.glob("*.bin"))
    if not candidates:
        raise SystemExit(f"no LGSP .bin found in {fixture}")
    if len(candidates) > 1:
        names = ", ".join(path.name for path in candidates)
        raise SystemExit(
            f"multiple .bin files in {fixture}: {names}; pass --bin"
        )
    return candidates[0]


def frame_count(manifest: dict) -> int:
    animation = manifest.get("animation")
    if not isinstance(animation, dict) or "frames" not in animation:
        raise SystemExit("manifest is missing animation.frames")
    frames = int(animation["frames"])
    if frames <= 0:
        raise SystemExit(f"animation.frames must be positive, got {frames}")
    return frames


def frame_size(manifest: dict) -> tuple[int, int]:
    frame = manifest.get("frame")
    if not isinstance(frame, dict):
        raise SystemExit("manifest is missing frame metadata")
    width = int(frame.get("width", 320))
    height = int(frame.get("height", 320))
    if width <= 0 or height <= 0:
        raise SystemExit(f"invalid frame size {width}x{height}")
    if width * height * 4 <= 0:
        raise SystemExit("invalid frame byte size")
    return width, height


def frame_angle(index: int, frames: int) -> float:
    return 360.0 * index / frames


def vector_arg(value, name: str) -> str:
    if not isinstance(value, (list, tuple)) or len(value) != 3:
        raise SystemExit(f"camera.{name} must be a three-element array")
    return ",".join(format(float(item), ".17g") for item in value)


def background_arg(manifest: dict) -> str:
    frame = manifest.get("frame")
    background = frame.get("background") if isinstance(frame, dict) else None
    if not isinstance(background, (list, tuple)) or len(background) != 4:
        raise SystemExit("frame.background must be a four-element array")
    color = []
    for item in background:
        value = int(item)
        if not 0 <= value <= 255:
            raise SystemExit(f"frame.background value {value} is not a byte")
        color.append(value)
    return ",".join(str(value) for value in color)


def render_args(manifest: dict, bin_path: Path, raw_dir: Path) -> list[str]:
    camera = manifest.get("camera")
    if not isinstance(camera, dict):
        raise SystemExit("manifest is missing camera metadata")
    projection = camera.get("projection")
    if projection not in (None, "orthographic"):
        raise SystemExit(f"unsupported camera.projection {projection!r}")
    for key in ("position", "target", "up"):
        if key not in camera:
            raise SystemExit(f"camera is missing {key}")
    if "ortho_height" not in camera:
        raise SystemExit("camera is missing ortho_height")
    width, height = frame_size(manifest)
    frames = frame_count(manifest)
    return [
        "cargo",
        "run",
        "-q",
        "-p",
        "lodolite-gles",
        "--locked",
        "--offline",
        "--example",
        "model_spin",
        "--",
        "--bin",
        str(bin_path),
        "--out",
        str(raw_dir),
        "--camera-pos",
        vector_arg(camera["position"], "position"),
        "--camera-target",
        vector_arg(camera["target"], "target"),
        "--up",
        vector_arg(camera["up"], "up"),
        "--ortho-height",
        format(float(camera["ortho_height"]), ".17g"),
        "--background",
        background_arg(manifest),
        "--frames",
        str(frames),
        "--width",
        str(width),
        "--height",
        str(height),
    ]


def render_once(
    manifest: dict, bin_path: Path, raw_dir: Path, quiet: bool
) -> float:
    if raw_dir.exists():
        shutil.rmtree(raw_dir)
    raw_dir.parent.mkdir(parents=True, exist_ok=True)
    command = render_args(manifest, bin_path, raw_dir)
    started = time.monotonic()
    result = subprocess.run(
        command,
        cwd=ROOT,
        check=False,
        stdout=subprocess.DEVNULL if quiet else None,
    )
    elapsed_ms = (time.monotonic() - started) * 1000.0
    if result.returncode != 0:
        raise SystemExit(
            f"renderer failed with exit code {result.returncode}: {' '.join(command)}"
        )
    return elapsed_ms


def run_self_test(manifest: dict, bin_path: Path) -> str:
    command = render_args(manifest, bin_path, Path("/tmp/model-spin/self-test-unused"))
    command.append("--self-test")
    result = subprocess.run(
        command, cwd=ROOT, check=False, capture_output=True, text=True
    )
    if result.returncode != 0:
        raise SystemExit(
            "self-test failed with exit code "
            f"{result.returncode}: {result.stderr.strip()}"
        )
    line = result.stdout.strip().splitlines()[-1] if result.stdout.strip() else ""
    return line


def raw_paths(raw_dir: Path, frames: int) -> list[Path]:
    return [raw_dir / f"frame_{index:02d}.rgba" for index in range(frames)]


def check_raw_files(
    raw_dir: Path, frames: int, width: int, height: int
) -> list[bytes]:
    expected_bytes = width * height * 4
    paths = raw_paths(raw_dir, frames)
    missing = [path for path in paths if not path.exists()]
    if missing:
        raise SystemExit(
            f"{len(missing)} raw frame(s) missing, first: {missing[0]}"
        )
    extras = sorted(
        path.name
        for path in raw_dir.glob("frame_*.rgba")
        if path.name not in {item.name for item in paths}
    )
    if extras:
        raise SystemExit(f"unexpected raw frame files: {', '.join(extras)}")
    raw_frames = []
    for path in paths:
        data = path.read_bytes()
        if len(data) != expected_bytes:
            raise SystemExit(
                f"{path} has {len(data)} bytes, expected {expected_bytes}"
            )
        raw_frames.append(data)
    return raw_frames


def write_png(raw: bytes, path: Path, width: int, height: int) -> None:
    image = Image.frombytes("RGBA", (width, height), raw)
    image.save(path, format="PNG", compress_level=9)


def compare_dirs(first: Path, second: Path, frames: int) -> tuple[bool, str | None]:
    for index in range(frames):
        name = f"frame_{index:02d}.rgba"
        a = (first / name).read_bytes()
        b = (second / name).read_bytes()
        if a != b:
            return False, name
    return True, None


def build_frames(
    manifest: dict, raw_frames: list[bytes], frames_dir: Path
) -> tuple[list[dict], str]:
    width, height = frame_size(manifest)
    frames = frame_count(manifest)
    frames_dir.mkdir(parents=True, exist_ok=True)

    sequence = hashlib.sha256()
    records = []
    for index, raw in enumerate(raw_frames):
        png_path = frames_dir / f"{index:02d}.png"
        write_png(raw, png_path, width, height)
        sequence.update(raw)
        records.append(
            {
                "index": index,
                "angle_deg": frame_angle(index, frames),
                "raw_sha256": sha256_bytes(raw),
                "png_sha256": sha256_file(png_path),
            }
        )
    return records, sequence.hexdigest()


def update_manifest(path: Path, manifest: dict, records: list[dict], sequence: str) -> None:
    manifest["frames"] = records
    manifest["sequence_rgba_sha256"] = sequence
    text = json.dumps(manifest, indent=2, ensure_ascii=True) + "\n"
    path.write_text(text, encoding="utf-8")


def verify_records(path: Path, manifest: dict, frames: int) -> list[dict]:
    records = manifest.get("frames")
    if not isinstance(records, list) or len(records) != frames:
        found = len(records) if isinstance(records, list) else "none"
        raise SystemExit(
            f"{path}: expected {frames} frame records, found {found}"
        )
    return records


def check(
    manifest_path: Path,
    manifest: dict,
    frames_dir: Path,
    bin_path: Path,
) -> int:
    frames = frame_count(manifest)
    width, height = frame_size(manifest)
    expected_bytes = width * height * 4
    records = verify_records(manifest_path, manifest, frames)
    sequence = hashlib.sha256()
    failures = []

    for index, record in enumerate(records):
        png_path = frames_dir / f"{index:02d}.png"
        if not png_path.exists():
            failures.append(f"frame {index:02d}: missing {png_path}")
            continue
        if record.get("index") != index:
            failures.append(
                f"frame {index:02d}: manifest index is {record.get('index')}"
            )
        expected_angle = frame_angle(index, frames)
        if abs(float(record.get("angle_deg", -1.0)) - expected_angle) > 1.0e-9:
            failures.append(
                f"frame {index:02d}: angle {record.get('angle_deg')} != {expected_angle}"
            )
        file_hash = sha256_file(png_path)
        if file_hash != record.get("png_sha256"):
            failures.append(
                f"frame {index:02d}: png sha256 {file_hash} != "
                f"{record.get('png_sha256')}"
            )
        with Image.open(png_path) as image:
            if image.size != (width, height):
                failures.append(
                    f"frame {index:02d}: size {image.size} != {(width, height)}"
                )
            raw = image.convert("RGBA").tobytes()
        if len(raw) != expected_bytes:
            failures.append(
                f"frame {index:02d}: decoded {len(raw)} raw bytes, "
                f"expected {expected_bytes}"
            )
        raw_hash = sha256_bytes(raw)
        if raw_hash != record.get("raw_sha256"):
            failures.append(
                f"frame {index:02d}: raw sha256 {raw_hash} != "
                f"{record.get('raw_sha256')}"
            )
        sequence.update(raw)

    sequence_hash = sequence.hexdigest()
    if sequence_hash != manifest.get("sequence_rgba_sha256"):
        failures.append(
            f"sequence sha256 {sequence_hash} != "
            f"{manifest.get('sequence_rgba_sha256')}"
        )

    output = manifest.get("output", {})
    if isinstance(output, dict) and output.get("sha256"):
        binary_hash = sha256_file(bin_path)
        if binary_hash != output.get("sha256"):
            failures.append(
                f"bin sha256 {binary_hash} != manifest output.sha256 "
                f"{output.get('sha256')}"
            )
        if output.get("size_bytes") is not None:
            if bin_path.stat().st_size != int(output["size_bytes"]):
                failures.append("bin size does not match manifest output.size_bytes")

    if failures:
        print(f"CHECK FAIL ({len(failures)} problem(s))", file=sys.stderr)
        for failure in failures:
            print(f"  {failure}", file=sys.stderr)
        return 1

    print(f"CHECK PASS frames={frames} sequence_rgba_sha256={sequence_hash}")
    print(f"  frames: {frames_dir}")
    print(f"  manifest: {manifest_path}")
    print(f"  bin sha256: {sha256_file(bin_path)}")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fixture", type=Path, default=DEFAULT_FIXTURE)
    parser.add_argument("--json", type=Path, help="override manifest path")
    parser.add_argument("--bin", type=Path, help="override LGSP binary path")
    parser.add_argument(
        "--out",
        type=Path,
        help="PNG frame directory (default: <fixture>/frames)",
    )
    parser.add_argument(
        "--raw",
        type=Path,
        help="raw RGBA directory (default: /tmp/model-spin/<fixture>/raw)",
    )
    parser.add_argument(
        "--render",
        action="store_true",
        help="run the native example into --raw before converting",
    )
    parser.add_argument(
        "--determinism",
        action="store_true",
        help="with --render, render a second time and require byte-identical frames",
    )
    parser.add_argument(
        "--quiet", action="store_true", help="suppress renderer frame lines"
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="verify committed PNGs and hashes without writing anything",
    )
    args = parser.parse_args()

    fixture = args.fixture.resolve()
    if not fixture.is_dir():
        raise SystemExit(f"fixture directory not found: {fixture}")
    manifest_path = discover_json(fixture, args.json)
    manifest_path = manifest_path.resolve()
    bin_path = discover_bin(fixture, load_json(manifest_path), args.bin)
    bin_path = bin_path.resolve()
    manifest = load_json(manifest_path)
    frames = frame_count(manifest)
    width, height = frame_size(manifest)

    frames_dir = (args.out if args.out is not None else fixture / "frames").resolve()
    raw_dir = (
        args.raw
        if args.raw is not None
        else DEFAULT_RAW_ROOT / fixture.name / "raw"
    ).resolve()

    if not bin_path.exists():
        raise SystemExit(f"missing binary: {bin_path}")

    if args.check:
        if args.render or args.determinism:
            raise SystemExit("--check cannot be combined with --render/--determinism")
        return check(manifest_path, manifest, frames_dir, bin_path)

    if args.determinism and not args.render:
        raise SystemExit("--determinism requires --render")

    render_ms = None
    determinism = None
    snapshot_restore = None
    if args.render:
        snapshot_restore = run_self_test(manifest, bin_path)
        if not args.quiet:
            print(f"self-test: {snapshot_restore}")
        render_ms = render_once(manifest, bin_path, raw_dir, args.quiet)
        if args.determinism:
            second_dir = DEFAULT_RAW_ROOT / fixture.name / "raw-check"
            render_once(manifest, bin_path, second_dir, args.quiet)
            identical, first_difference = compare_dirs(raw_dir, second_dir, frames)
            determinism = {
                "runs": 2,
                "byte_identical": identical,
                "first_difference": first_difference,
            }
            if not identical:
                raise SystemExit(
                    "two renders differ, first at " + str(first_difference)
                )
            print("determinism PASS: two renders are byte-identical")

    raw_frames = check_raw_files(raw_dir, frames, width, height)

    convert_started = time.monotonic()
    records, sequence = build_frames(manifest, raw_frames, frames_dir)
    convert_ms = (time.monotonic() - convert_started) * 1000.0
    update_manifest(manifest_path, manifest, records, sequence)

    print(
        f"wrote {frames} PNGs to {frames_dir}\n"
        f"sequence_rgba_sha256={sequence}\n"
        f"updated {manifest_path}"
    )
    if snapshot_restore is not None:
        print(f"self-test: {snapshot_restore}")
    if determinism is not None:
        print("determinism: 2 runs byte-identical")
    if render_ms is not None:
        print(f"render wall {render_ms:.1f} ms, convert wall {convert_ms:.1f} ms")
    return 0


if __name__ == "__main__":
    sys.exit(main())
