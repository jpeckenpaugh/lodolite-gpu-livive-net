#!/usr/bin/env python3
"""Run the projection gate against the actual Tiny Rust matvec and quantizer."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

QUANT = Path(__file__).resolve().parent
ROOT = QUANT.parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--model", type=Path, default=ROOT.parent / "tiny-rs-livive-net/dos/TINY.BIN")
parser.add_argument("--tiny-core", type=Path, default=ROOT.parent / "xbox-hv/tiny-rs/tiny-core")
args = parser.parse_args()
fixture = json.loads((ROOT / "fixtures/tiny-wq0.json").read_text())


def verify(path, expected):
    if not path.is_file() or hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        raise SystemExit(f"Missing or mismatched input/output: {path}")


verify(args.model, fixture["model_sha256"])
verify(args.tiny_core / "src/math.rs", "82369b8b4b88826e7083369a8a078aaa334fc3def8161efecb3abda3c2e07544")
verify(args.tiny_core / "src/format.rs", "5cc17db81a2eb4920a48ba71068081e05d33f02c7950a436bba867d3abeedd7b")
with tempfile.TemporaryDirectory(prefix="lodolite-quant-") as d:
    tmp = Path(d)
    # Keep the external Tiny reference out of the workspace/Wasm dependency graph.
    manifest = f'''[workspace]
[package]
name = "quant-reference-gate"
version = "0.1.0"
edition = "2021"
[dependencies]
lodolite-quant = {{path = {json.dumps(str(QUANT))}}}
tiny-core = {{path = {json.dumps(str(args.tiny_core.resolve()))}}}
libm = "=0.2.16"
[[bin]]
name = "quant-reference-gate"
path = {json.dumps(str(QUANT / 'verify/main.rs'))}
'''
    (tmp / "Cargo.toml").write_text(manifest)
    subprocess.run(["cargo", "run", "--quiet", "--release", "--offline", "--",
                    str(args.model.resolve()), d], cwd=tmp, check=True)
    for name, digest in fixture["i32_le_output_sha256"].items():
        verify(tmp / name, digest)
        print(f"PASS {name} {digest}")
