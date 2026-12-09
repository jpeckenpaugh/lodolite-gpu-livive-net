#!/bin/sh
# Reproducible performance baseline for the Lodolite software GPU.
#
#   sh tools/perf-baseline/run.sh
#
# Measures, on this one machine:
#   * native GLES Checkers render/readback/hash (fair timing, existing example)
#   * native UI composite cached vs direct (existing example)
#   * native 50-frame model spins (measurement-only example)
#   * the committed panel wasm in headless Chrome: Reference, Checkers and each
#     model's 50-frame "Verify 50" run, with host wall time and deterministic
#     simulated counters
#
# Writes reports/gpu-baseline.json by default. This is a local tool, not a CI
# gate. It does not modify panel code, wasm, fixtures, goldens, version or ABI.
#
# Environment overrides:
#   ROOT    repo root (default: two levels above this script)
#   OUT     final report path (default: $ROOT/reports/gpu-baseline.json)
#   PORT    local HTTP port (default: an ephemeral free port)
#   CHROME  browser binary (default: common macOS/Linux Chrome/Chromium paths)
#   KEEP    set to 1 to keep intermediate native/browser reports
#   TMP     intermediate directory (default: a temp directory, removed)

set -eu

fail() { printf 'perf-baseline: %s\n' "$*" >&2; exit 1; }

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT="${ROOT:-$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)}"
OUT="${OUT:-$ROOT/reports/gpu-baseline.json}"

[ -f "$ROOT/web/manifest.json" ] || fail "missing $ROOT/web/manifest.json (set ROOT=/path/to/repo)"
[ -f "$ROOT/web/lodolite_gpu_web.wasm" ] || fail "missing committed wasm in $ROOT/web"
[ -f "$ROOT/fixtures/checkers-replay.json" ] || fail "missing Checkers fixture"

command -v python3 >/dev/null 2>&1 || fail "python3 is required (local HTTP server)"
command -v node >/dev/null 2>&1 || fail "node 22+ is required"
node -e 'if (typeof WebSocket !== "function") process.exit(1)' \
  || fail "node 22+ with built-in WebSocket is required"
command -v curl >/dev/null 2>&1 || fail "curl is required"
command -v cargo >/dev/null 2>&1 || fail "cargo is required"

if [ -z "${CHROME:-}" ]; then
  for candidate in \
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
    "/Applications/Chromium.app/Contents/MacOS/Chromium"; do
    if [ -x "$candidate" ]; then CHROME="$candidate"; break; fi
  done
fi
if [ -z "${CHROME:-}" ]; then
  for candidate in google-chrome google-chrome-stable chromium chromium-browser; do
    if command -v "$candidate" >/dev/null 2>&1; then CHROME=$(command -v "$candidate"); break; fi
  done
fi
[ -n "${CHROME:-}" ] && [ -x "$CHROME" ] \
  || fail "Chrome/Chromium not found (set CHROME=/path/to/browser)"

if [ -z "${PORT:-}" ]; then
  PORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()') \
    || fail "could not allocate a free port (set PORT=...)"
fi
case "$PORT" in
  *[!0-9]*|'') fail "PORT must be a number, got '$PORT'" ;;
esac

TMP="${TMP:-$(mktemp -d "${TMPDIR:-/tmp}/lodolite-perf-baseline.XXXXXX")}"
PROFILE="${PROFILE:-$(mktemp -d "${TMPDIR:-/tmp}/lodolite-perf-profile.XXXXXX")}"
mkdir -p "$TMP" "$PROFILE" "$(dirname "$OUT")"
BASE="http://127.0.0.1:$PORT"

SERVER_PID=""
CHROME_PID=""
cleanup() {
  if [ -n "$CHROME_PID" ]; then
    kill "$CHROME_PID" 2>/dev/null || true
    wait "$CHROME_PID" 2>/dev/null || true
  fi
  if [ -n "$SERVER_PID" ]; then
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
  rm -rf "$PROFILE"
  if [ "${KEEP:-0}" = "1" ]; then
    printf 'perf-baseline: kept intermediate files in %s\n' "$TMP"
  else
    rm -rf "$TMP"
  fi
}
trap cleanup EXIT INT TERM HUP

printf 'perf-baseline: root=%s\n' "$ROOT"
printf 'perf-baseline: building release examples\n'
( cd "$ROOT" && cargo build --release --locked --offline -p lodolite-gles --examples ) \
  || fail "release example build failed"

printf 'perf-baseline: running native GLES measurements\n'
node "$SCRIPT_DIR/native-bench.mjs" --root "$ROOT" --out "$TMP/native.json" \
  || fail "native measurements failed"

printf 'perf-baseline: serving %s on %s\n' "$ROOT" "$BASE"
( cd "$ROOT" && exec python3 -m http.server "$PORT" --bind 127.0.0.1 ) \
  >"$TMP/http.log" 2>&1 &
SERVER_PID=$!

ready=0
i=0
while [ "$i" -lt 100 ]; do
  if curl -fsS -o /dev/null "$BASE/" 2>/dev/null; then ready=1; break; fi
  i=$((i + 1))
  sleep 0.1
done
[ "$ready" = "1" ] || fail "local server did not answer on $BASE (see $TMP/http.log)"

printf 'perf-baseline: launching headless Chrome\n'
"$CHROME" --headless=new --disable-gpu --no-sandbox --hide-scrollbars \
  --no-first-run --no-default-browser-check --remote-debugging-port=0 \
  --user-data-dir="$PROFILE" about:blank >"$TMP/chrome.log" 2>&1 &
CHROME_PID=$!

cdp_ready=0
i=0
while [ "$i" -lt 150 ]; do
  if [ -s "$PROFILE/DevToolsActivePort" ]; then cdp_ready=1; break; fi
  i=$((i + 1))
  sleep 0.1
done
if [ "$cdp_ready" != "1" ]; then
  sed 's/^/perf-baseline: chrome: /' "$TMP/chrome.log" >&2 || true
  fail "Chrome DevTools endpoint did not start"
fi
CDP_PORT=$(head -n 1 "$PROFILE/DevToolsActivePort")
[ -n "$CDP_PORT" ] || fail "could not read the Chrome DevTools port"

i=0
api_ready=0
while [ "$i" -lt 100 ]; do
  if curl -fsS -o /dev/null "http://127.0.0.1:$CDP_PORT/json/version" 2>/dev/null; then
    api_ready=1
    break
  fi
  i=$((i + 1))
  sleep 0.1
done
[ "$api_ready" = "1" ] || fail "Chrome DevTools API did not answer on port $CDP_PORT"

printf 'perf-baseline: running browser measurements (CDP port %s)\n' "$CDP_PORT"
CDP_PORT="$CDP_PORT" BASE="$BASE" \
  node "$SCRIPT_DIR/browser-bench.mjs" --root "$ROOT" --out "$TMP/browser.json" \
  || fail "browser measurements failed"

printf 'perf-baseline: writing %s\n' "$OUT"
node "$SCRIPT_DIR/aggregate.mjs" --root "$ROOT" \
  --native "$TMP/native.json" --browser "$TMP/browser.json" --out "$OUT" \
  || fail "report aggregation failed"

printf 'perf-baseline: done\n'
