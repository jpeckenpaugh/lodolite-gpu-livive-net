#!/usr/bin/env python3
"""Verify pinned inputs, native Rust outputs and browser Wasm outputs from the repository root."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shlex
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def run(command):
    """Keep stdout and stderr together so a failed assertion has an ordered diagnostic."""
    return subprocess.run([str(part) for part in command], cwd=ROOT, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, errors="replace")


def source_digest():
    # The prototype is commonly uncommitted. Fingerprint its source independently of Git.
    paths = [ROOT / "Cargo.toml", ROOT / "Cargo.lock"]
    for directory in ("fixtures", "poc", "tools"):
        paths.extend(p for p in (ROOT / directory).rglob("*") if p.is_file()
                     and not {"target", "__pycache__"}.intersection(p.parts)
                     and p.suffix in {".rs", ".toml", ".js", ".html", ".py", ".json"})
    digester = hashlib.sha256()
    for path in sorted(paths):
        digester.update(path.relative_to(ROOT).as_posix().encode() + b"\0")
        digester.update(hashlib.sha256(path.read_bytes()).digest())
    return digester.hexdigest()


def check(name, command, evidence=None):
    record = {"command": shlex.join([str(part) for part in command])}
    print(f"Running {name}", flush=True)
    result = run(command)
    record["exit_code"] = result.returncode
    if result.returncode:
        raise_result = result.stdout.strip()[-3000:] or "Command exited with no diagnostic"
        record.update(status="fail", diagnostic=raise_result)
        print(raise_result, file=sys.stderr, flush=True)
    elif evidence:
        try:
            payload = json.loads(evidence.read_text())
            if not isinstance(payload, dict) or not payload:
                raise ValueError("Verifier emitted an empty evidence object")
            record.update(status="pass", evidence=payload)
        except (OSError, ValueError) as error:
            record.update(status="fail", diagnostic=str(error))
    else:
        passed = [line for line in result.stdout.splitlines() if line.startswith("PASS ")]
        suites = [int(n) for n in re.findall(r"test result: ok\. (\d+) passed", result.stdout)]
        if "PASS Stage 0 baseline" not in passed or not suites:
            record.update(status="fail", diagnostic="Missing baseline success or Rust test results")
        else:
            record.update(status="pass", digest_checks=passed[:-1], rust_tests=sum(suites))
    print(f"{name}: {record['status'].upper()}", flush=True)
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--quick", action="store_true", help="run the deterministic quick gate (default)")
    parser.add_argument("--model", type=Path, default=ROOT.parent / "tiny-rs-livive-net/dos/TINY.BIN")
    parser.add_argument("--tiny-core", type=Path, default=ROOT.parent / "xbox-hv/tiny-rs/tiny-core")
    parser.add_argument("--browser", type=Path, help="override the browser verifier's Chromium executable")
    parser.add_argument("--output", type=Path, default=ROOT / "reports/quick-verification.json")
    args = parser.parse_args()
    model, tiny_core = args.model.resolve(), args.tiny_core.resolve()
    output = args.output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    report = {"status": "fail", "mode": "quick", "started_utc": datetime.now(timezone.utc).isoformat(),
              "working_directory": str(ROOT), "model": str(model), "tiny_core": str(tiny_core),
              "python": platform.python_version(), "platform": platform.platform(), "checks": {}}
    checks = report["checks"]
    try:
        report["prototype_source_sha256"] = source_digest()
        for tool in ("cargo", "rustc"):
            report[tool] = run([tool, "--version"]).stdout.strip()
        report["lodolite_revision"] = run(["git", "-C", "lodolite-livive-net", "rev-parse", "HEAD"]).stdout.strip()
        checks["baseline"] = check("baseline", [sys.executable, "tools/verify-baseline.py",
                                                  "--model", model, "--tiny-core", tiny_core])
        if checks["baseline"]["status"] == "pass":
            with tempfile.TemporaryDirectory(prefix="lodolite-quick-") as temp:
                for name, script in (("native", "tools/verify-native-quick.py"),
                                     ("browser", "tools/browser/verify.py")):
                    evidence = Path(temp) / f"{name}.json"
                    command = [sys.executable, script, "--model", model, "--output", evidence]
                    if name == "browser" and args.browser:
                        command.extend(["--browser", args.browser.resolve()])
                    checks[name] = check(name, command, evidence)
        if len(checks) == 3 and all(c["status"] == "pass" for c in checks.values()):
            report["status"] = "pass"
    except (OSError, ValueError) as error:
        report["diagnostic"] = str(error)
        print(error, file=sys.stderr)
    finally:
        report["finished_utc"] = datetime.now(timezone.utc).isoformat()
        with tempfile.NamedTemporaryFile(mode="w", dir=output.parent, delete=False) as stream:
            json.dump(report, stream, indent=2)
            stream.write("\n")
        os.replace(stream.name, output)
    print(f"{report['status'].upper()} {output}")
    return int(report["status"] != "pass")


if __name__ == "__main__":
    sys.exit(main())
