#!/bin/sh
# Build the Lodolite GPU wasm bridge and refresh the panel manifest.
#
# Usage:
#   sh web/build.sh          # build, update lodolite_gpu_web.wasm + manifest build
#   sh web/build.sh --check  # rebuild and verify the committed wasm and hash
#
# Requires the wasm32-unknown-unknown Rust target. wasm-opt is used when it is
# available on PATH.

set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
WASM_DIR="$ROOT/wasm"
MANIFEST="$ROOT/manifest.json"
OUT="$ROOT/lodolite_gpu_web.wasm"
CRATE_WASM="$WASM_DIR/target/wasm32-unknown-unknown/release/lodolite_gpu_web.wasm"

MODE=build
if [ "$#" -gt 0 ]; then
    case "$1" in
        --check) MODE=check ;;
        *)
            echo "usage: sh web/build.sh [--check]" >&2
            exit 2
            ;;
    esac
fi

for tool in cargo rustc python3 shasum; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "build.sh: required tool not found: $tool" >&2
        exit 1
    fi
done

echo "==> cargo build (wasm32-unknown-unknown, release)"
cargo build \
    --manifest-path "$WASM_DIR/Cargo.toml" \
    --target wasm32-unknown-unknown \
    --release \
    --locked

if [ ! -f "$CRATE_WASM" ]; then
    echo "build.sh: missing build output: $CRATE_WASM" >&2
    exit 1
fi

TMP=$(mktemp "${TMPDIR:-/tmp}/lodolite-gpu-web.XXXXXX")
TMP_OPT="$TMP.opt"
trap 'rm -f "$TMP" "$TMP_OPT"' EXIT HUP INT TERM
cp "$CRATE_WASM" "$TMP"

if command -v wasm-opt >/dev/null 2>&1; then
    echo "==> wasm-opt -Oz"
    wasm-opt -Oz "$TMP" -o "$TMP_OPT"
    mv "$TMP_OPT" "$TMP"
    WASM_OPT_VERSION=$(wasm-opt --version 2>/dev/null | head -n 1)
else
    echo "==> wasm-opt not found; using unoptimised cargo output"
    WASM_OPT_VERSION="unavailable"
fi

SHA=$(shasum -a 256 "$TMP" | awk '{print $1}')
SIZE=$(wc -c < "$TMP" | tr -d ' ')

if [ "$MODE" = check ]; then
    if [ ! -f "$OUT" ]; then
        echo "build.sh --check: committed wasm is missing: $OUT" >&2
        exit 1
    fi
    if ! cmp -s "$TMP" "$OUT"; then
        echo "build.sh --check: committed wasm differs from a fresh build" >&2
        echo "  fresh sha256:     $SHA" >&2
        echo "  committed sha256: $(shasum -a 256 "$OUT" | awk '{print $1}')" >&2
        exit 1
    fi
    COMMITTED_SHA=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["build"]["wasmSha256"])' "$MANIFEST")
    if [ "$SHA" != "$COMMITTED_SHA" ]; then
        echo "build.sh --check: manifest wasmSha256 does not match" >&2
        echo "  computed:  $SHA" >&2
        echo "  manifest:  $COMMITTED_SHA" >&2
        exit 1
    fi
    echo "PASS: committed wasm matches fresh build ($SIZE bytes, sha256 $SHA)"
    exit 0
fi

RUSTC_VERSION=$(rustc --version)
CARGO_VERSION=$(cargo --version)
BUILT_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)
BUILD_ID="wasm-$(date -u +%Y%m%d-%H%M%S)"

echo "==> install $OUT ($SIZE bytes, sha256 $SHA)"
cp "$TMP" "$OUT"
chmod 0644 "$OUT"

python3 - "$MANIFEST" "$BUILD_ID" "$SHA" "$BUILT_AT" "$RUSTC_VERSION" "$CARGO_VERSION" "$WASM_OPT_VERSION" <<'PY'
import json
import sys

path, build_id, sha, built_at, rustc, cargo, wasm_opt = sys.argv[1:8]
with open(path, "r", encoding="utf-8") as handle:
    text = handle.read()

manifest = json.loads(text)
build = manifest.setdefault("build", {})
build["id"] = build_id
build["wasmSha256"] = sha
build["builtAt"] = built_at
build["toolchain"] = {
    "rustc": rustc,
    "cargo": cargo,
    "wasmOpt": wasm_opt,
}

# Replace only the value span of the top-level "build" object so the rest of
# the manifest keeps its original formatting and content byte-for-byte.
key = text.index('"build"')
start = text.index("{", key)
depth = 0
in_string = False
escaped = False
end = None
for index in range(start, len(text)):
    char = text[index]
    if in_string:
        if escaped:
            escaped = False
        elif char == "\\":
            escaped = True
        elif char == '"':
            in_string = False
        continue
    if char == '"':
        in_string = True
    elif char == "{":
        depth += 1
    elif char == "}":
        depth -= 1
        if depth == 0:
            end = index + 1
            break

if end is None:
    raise SystemExit("build.sh: could not locate the build object in the manifest")

body_lines = json.dumps(build, indent=2).splitlines()
body = "\n".join([body_lines[0]] + ["  " + line for line in body_lines[1:]])
updated = text[:start] + body + text[end:]

with open(path, "w", encoding="utf-8") as handle:
    handle.write(updated)
PY

echo "==> manifest build object updated"
echo "    id:        $BUILD_ID"
echo "    wasmSha256: $SHA"
echo "    builtAt:   $BUILT_AT"
echo "    size:      $SIZE bytes"
