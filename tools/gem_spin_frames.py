#!/usr/bin/env python3
"""B: golden-frame tooling for the Gem Spin trial.

Converts the native renderer's raw RGBA frames into lossless PNGs, pins SHA-256
hashes in ``fixtures/gem-spin/gem_spin.json`` and writes an evidence report to
``reports/gem-spin.json``.

This is a build-time tool. It uses only the Python standard library and Pillow.

Typical use::

    python3 tools/gem_spin_frames.py --render --determinism
    python3 tools/gem_spin_frames.py --check

``--check`` never rewrites files: it decodes each committed PNG back to raw
RGBA, hashes it, and compares against the manifest. The PNG is lossless, so the
raw hash is reproducible even when ``/tmp/gem-spin/raw`` is gone.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import platform
import shutil
import subprocess
import sys
import time
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_BIN = ROOT / "fixtures" / "gem-spin" / "gem_spin.bin"
DEFAULT_JSON = ROOT / "fixtures" / "gem-spin" / "gem_spin.json"
DEFAULT_FRAMES = ROOT / "fixtures" / "gem-spin" / "frames"
DEFAULT_REPORT = ROOT / "reports" / "gem-spin.json"
DEFAULT_RAW = Path("/tmp/gem-spin/raw")
DEFAULT_RAW_CHECK = Path("/tmp/gem-spin/raw-check")
RAW_BYTES = 320 * 320 * 4


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def load_manifest(path: Path) -> dict:
    with path.open("r", encoding="utf-8") as handle:
        return json.load(handle)


def frame_angle(index: int, frames: int) -> float:
    return 360.0 * index / frames


def expected_frames(manifest: dict) -> int:
    frames = int(manifest["animation"]["frames"])
    width = int(manifest["frame"]["width"])
    height = int(manifest["frame"]["height"])
    if (width, height) != (320, 320):
        raise SystemExit(f"manifest frame size {width}x{height} is not 320x320")
    return frames


def raw_paths(raw_dir: Path, frames: int) -> list[Path]:
    return [raw_dir / f"frame_{index:02d}.rgba" for index in range(frames)]


def render_once(bin_path: Path, raw_dir: Path, quiet: bool) -> float:
    if raw_dir.exists():
        shutil.rmtree(raw_dir)
    command = [
        "cargo",
        "run",
        "-q",
        "-p",
        "lodolite-gles",
        "--locked",
        "--offline",
        "--example",
        "gem_spin",
        "--",
        "--bin",
        str(bin_path),
        "--out",
        str(raw_dir),
    ]
    started = time.monotonic()
    result = subprocess.run(
        command,
        cwd=ROOT,
        check=False,
        stdout=subprocess.DEVNULL if quiet else None,
    )
    elapsed_ms = (time.monotonic() - started) * 1000.0
    if result.returncode != 0:
        raise SystemExit(f"renderer failed with exit code {result.returncode}: {' '.join(command)}")
    return elapsed_ms


def run_self_test(bin_path: Path) -> str:
    command = [
        "cargo",
        "run",
        "-q",
        "-p",
        "lodolite-gles",
        "--locked",
        "--offline",
        "--example",
        "gem_spin",
        "--",
        "--bin",
        str(bin_path),
        "--self-test",
    ]
    result = subprocess.run(command, cwd=ROOT, check=False, capture_output=True, text=True)
    if result.returncode != 0:
        raise SystemExit(
            "self-test failed with exit code "
            f"{result.returncode}: {result.stderr.strip()}"
        )
    line = result.stdout.strip().splitlines()[-1] if result.stdout.strip() else ""
    return line


def check_raw_files(raw_dir: Path, frames: int) -> list[bytes]:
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
    for index, path in enumerate(paths):
        data = path.read_bytes()
        if len(data) != RAW_BYTES:
            raise SystemExit(
                f"{path} has {len(data)} bytes, expected {RAW_BYTES}"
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


def toolchain() -> dict:
    def version(command: list[str]) -> str:
        try:
            return subprocess.run(
                command, cwd=ROOT, check=False, capture_output=True, text=True
            ).stdout.strip()
        except OSError as error:  # pragma: no cover - environment dependent
            return f"unavailable ({error})"

    try:
        pillow_version = Image.__version__
    except AttributeError:  # pragma: no cover - older Pillow
        pillow_version = "unknown"
    return {
        "rustc": version(["rustc", "--version"]),
        "cargo": version(["cargo", "--version"]),
        "python": platform.python_version(),
        "pillow": pillow_version,
        "platform": platform.platform(),
    }


def build_frames(
    manifest: dict, raw_frames: list[bytes], frames_dir: Path
) -> tuple[list[dict], str]:
    width = int(manifest["frame"]["width"])
    height = int(manifest["frame"]["height"])
    frames = int(manifest["animation"]["frames"])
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


def verify_manifest(path: Path, manifest: dict, frames: int) -> list[dict]:
    records = manifest.get("frames")
    if not isinstance(records, list) or len(records) != frames:
        raise SystemExit(
            f"{path}: expected {frames} frame records, found "
            f"{len(records) if isinstance(records, list) else 'none'}"
        )
    return records


def check(
    manifest_path: Path,
    manifest: dict,
    frames_dir: Path,
    bin_path: Path,
    frames: int,
) -> int:
    records = verify_manifest(manifest_path, manifest, frames)
    width = int(manifest["frame"]["width"])
    height = int(manifest["frame"]["height"])
    sequence = hashlib.sha256()
    failures = []

    for index, record in enumerate(records):
        png_path = frames_dir / f"{index:02d}.png"
        if not png_path.exists():
            failures.append(f"frame {index:02d}: missing {png_path}")
            continue
        if record.get("index") != index:
            failures.append(f"frame {index:02d}: manifest index is {record.get('index')}")
        expected_angle = frame_angle(index, frames)
        if abs(float(record.get("angle_deg", -1.0)) - expected_angle) > 1.0e-9:
            failures.append(
                f"frame {index:02d}: angle {record.get('angle_deg')} != {expected_angle}"
            )
        file_hash = sha256_file(png_path)
        if file_hash != record.get("png_sha256"):
            failures.append(
                f"frame {index:02d}: png sha256 {file_hash} != {record.get('png_sha256')}"
            )
        with Image.open(png_path) as image:
            if image.size != (width, height):
                failures.append(
                    f"frame {index:02d}: size {image.size} != {(width, height)}"
                )
            raw = image.convert("RGBA").tobytes()
        if len(raw) != RAW_BYTES:
            failures.append(f"frame {index:02d}: decoded {len(raw)} raw bytes")
        raw_hash = sha256_bytes(raw)
        if raw_hash != record.get("raw_sha256"):
            failures.append(
                f"frame {index:02d}: raw sha256 {raw_hash} != {record.get('raw_sha256')}"
            )
        sequence.update(raw)

    sequence_hash = sequence.hexdigest()
    if sequence_hash != manifest.get("sequence_rgba_sha256"):
        failures.append(
            f"sequence sha256 {sequence_hash} != {manifest.get('sequence_rgba_sha256')}"
        )

    binary_hash = sha256_file(bin_path)
    output = manifest.get("output", {})
    if binary_hash != output.get("sha256"):
        failures.append(
            f"bin sha256 {binary_hash} != manifest output.sha256 {output.get('sha256')}"
        )
    if bin_path.stat().st_size != output.get("size_bytes"):
        failures.append("bin size does not match manifest output.size_bytes")

    if failures:
        print(f"CHECK FAIL ({len(failures)} problem(s))", file=sys.stderr)
        for failure in failures:
            print(f"  {failure}", file=sys.stderr)
        return 1

    print(f"CHECK PASS frames={frames} sequence_rgba_sha256={sequence_hash}")
    print(f"  frames: {frames_dir}")
    print(f"  manifest: {manifest_path}")
    print(f"  bin sha256: {binary_hash}")
    return 0


def write_report(
    path: Path,
    manifest: dict,
    records: list[dict],
    sequence: str,
    bin_path: Path,
    frames_dir: Path,
    render_ms: float | None,
    convert_ms: float,
    determinism: dict | None,
    snapshot_restore: str | None,
) -> None:
    output = manifest.get("output", {})
    source = manifest.get("source", {})
    camera = manifest.get("camera", {})
    animation = manifest.get("animation", {})
    report = {
        "initiative": "gem-spin",
        "stage": "B - native golden",
        "pass": True,
        "format": f"{manifest.get('format', 'LGSP')} v{manifest.get('version')}",
        "resolution": [manifest["frame"]["width"], manifest["frame"]["height"]],
        "frames": len(records),
        "triangles": output.get("triangles"),
        "vertices": output.get("vertices"),
        "camera": camera,
        "animation": animation,
        "inputs": {
            "bin": {
                "path": str(bin_path.relative_to(ROOT)),
                "sha256": sha256_file(bin_path),
                "size_bytes": bin_path.stat().st_size,
            },
            "source": {
                "name": source.get("name"),
                "sha256": source.get("sha256"),
                "size_bytes": source.get("size_bytes"),
                "note": "source GLB is not committed and was not re-read",
            },
        },
        "outputs": {
            "frames_dir": str(frames_dir.relative_to(ROOT)),
            "manifest": "fixtures/gem-spin/gem_spin.json",
            "report": str(path.relative_to(ROOT)),
        },
        "sequence_rgba_sha256": sequence,
        "frame_hashes": records,
        "checks": {
            "snapshot_restore_frame_25_to_26": snapshot_restore or "not run in this invocation",
            "determinism": determinism or {"runs": 1, "byte_identical": None},
            "manifest_check": "run python3 tools/gem_spin_frames.py --check",
        },
        "toolchain": toolchain(),
        "timings": {
            "note": "host wall-clock, measured outside the deterministic frame loop",
            "render_wall_ms": None if render_ms is None else round(render_ms, 3),
            "convert_wall_ms": round(convert_ms, 3),
        },
        "commands": {
            "render": (
                "cargo run -q -p lodolite-gles --locked --offline --example gem_spin -- "
                "--bin fixtures/gem-spin/gem_spin.bin --out /tmp/gem-spin/raw"
            ),
            "self_test": (
                "cargo run -q -p lodolite-gles --locked --offline --example gem_spin -- "
                "--bin fixtures/gem-spin/gem_spin.bin --self-test"
            ),
            "generate": "python3 tools/gem_spin_frames.py --render --determinism",
            "check": "python3 tools/gem_spin_frames.py --check",
        },
    }
    text = json.dumps(report, indent=2, ensure_ascii=False) + "\n"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=DEFAULT_BIN)
    parser.add_argument("--json", type=Path, default=DEFAULT_JSON)
    parser.add_argument("--frames-dir", type=Path, default=DEFAULT_FRAMES)
    parser.add_argument("--report", type=Path, default=DEFAULT_REPORT)
    parser.add_argument("--raw", type=Path, default=DEFAULT_RAW)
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

    bin_path = args.bin.resolve()
    manifest_path = args.json.resolve()
    frames_dir = args.frames_dir.resolve()
    report_path = args.report.resolve()
    manifest = load_manifest(manifest_path)
    frames = expected_frames(manifest)

    if not bin_path.exists():
        raise SystemExit(f"missing binary: {bin_path}")

    if args.check:
        if args.render or args.determinism:
            raise SystemExit("--check cannot be combined with --render/--determinism")
        return check(manifest_path, manifest, frames_dir, bin_path, frames)

    render_ms = None
    determinism = None
    snapshot_restore = None
    if args.render:
        snapshot_restore = run_self_test(bin_path)
        if not args.quiet:
            print(f"self-test: {snapshot_restore}")
        render_ms = render_once(bin_path, args.raw.resolve(), args.quiet)
        if args.determinism:
            render_once(bin_path, DEFAULT_RAW_CHECK, args.quiet)
            identical, first_difference = compare_dirs(
                args.raw.resolve(), DEFAULT_RAW_CHECK, frames
            )
            determinism = {
                "runs": 2,
                "byte_identical": identical,
                "first_difference": first_difference,
            }
            if not identical:
                raise SystemExit(
                    "two renders differ, first at " + str(first_difference)
                )

    raw_frames = check_raw_files(args.raw.resolve(), frames)

    convert_started = time.monotonic()
    records, sequence = build_frames(manifest, raw_frames, frames_dir)
    convert_ms = (time.monotonic() - convert_started) * 1000.0
    update_manifest(manifest_path, manifest, records, sequence)
    write_report(
        report_path,
        manifest,
        records,
        sequence,
        bin_path,
        frames_dir,
        render_ms,
        convert_ms,
        determinism,
        snapshot_restore,
    )

    print(
        f"wrote {frames} PNGs to {frames_dir}\n"
        f"sequence_rgba_sha256={sequence}\n"
        f"updated {manifest_path}\n"
        f"wrote {report_path}"
    )
    if render_ms is not None:
        print(f"render wall {render_ms:.1f} ms, convert wall {convert_ms:.1f} ms")
    return 0


if __name__ == "__main__":
    sys.exit(main())
