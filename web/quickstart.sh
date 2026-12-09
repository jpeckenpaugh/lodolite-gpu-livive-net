#!/bin/sh
# Regenerate the Lodolite GPU Quickstart Guide.
#
#   sh web/quickstart.sh
#
# Captures fresh screenshots from the local panel with headless Chrome, crops
# them for print, renders web/quickstart.pdf from web/quickstart.html, and
# verifies that the result is exactly four Letter pages.
#
# Requirements (macOS): Google Chrome, Python 3 with Pillow, poppler
# (pdfinfo/pdftotext), and Node 22+ (built-in WebSocket for the Chrome
# DevTools Protocol wait used by the Checkers capture).
# Optional: PORT to override the local HTTP port.
#
# The PDF is self-contained: local images only, no remote fonts or requests.

set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
WEB="$ROOT/web"
SHOTS="$WEB/screenshots"
HTML="$WEB/quickstart.html"
PDF="$WEB/quickstart.pdf"
PORT="${PORT:-8137}"
CHROME="${CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
BASE="http://127.0.0.1:$PORT"

fail() { printf 'quickstart: %s\n' "$*" >&2; exit 1; }

[ -x "$CHROME" ] || fail "Chrome not found at $CHROME (set CHROME=...)"
command -v python3 >/dev/null 2>&1 || fail "python3 is required"
command -v node >/dev/null 2>&1 || fail "node 22+ is required (built-in WebSocket)"
node -e 'if (typeof WebSocket !== "function") process.exit(1)' \
  || fail "node 22+ with built-in WebSocket is required"
command -v pdfinfo >/dev/null 2>&1 || fail "pdfinfo (poppler) is required"
command -v pdftotext >/dev/null 2>&1 || fail "pdftotext (poppler) is required"
python3 -c 'import PIL' >/dev/null 2>&1 || fail "Pillow is required (python3 -m pip install pillow)"
[ -f "$HTML" ] || fail "missing $HTML"
[ -f "$WEB/manifest.json" ] || fail "missing manifest; run web/build.sh first"
[ -f "$WEB/lodolite_gpu_web.wasm" ] || fail "missing wasm; run web/build.sh first"

case "$PORT" in
  8000|8011|8012) fail "port $PORT is reserved; set PORT to another value" ;;
esac

mkdir -p "$SHOTS"
TMP=$(mktemp -d "${TMPDIR:-/tmp}/lodolite-quickstart.XXXXXX")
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
  rm -rf "$TMP"
}
trap cleanup EXIT INT TERM

printf 'starting local server on %s\n' "$BASE"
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
[ "$ready" = "1" ] || fail "local server did not answer on $BASE"

shoot() { # name width height url
  printf '  screenshot %s\n' "$1"
  "$CHROME" --headless=new --disable-gpu --no-sandbox --hide-scrollbars \
    --virtual-time-budget=20000 --run-all-compositor-stages-before-draw \
    --window-size="$2,$3" --force-device-scale-factor=2 \
    --screenshot="$SHOTS/$1" "$BASE/$4" 2>/dev/null
  [ -f "$SHOTS/$1" ] || fail "screenshot $1 was not written"
}

# The Checkers screenshots must be captured only after the demo run has
# actually finished. A fixed --virtual-time-budget races the async boot/run and
# can freeze a NOT RUN card next to stale instruments. Drive Chrome through the
# DevTools Protocol and poll the live DOM instead: badge PASS, "Checkers parity"
# selected in the instruments, the board canvas rendered, all three observed
# hashes ticked, and the Checkers counters populated.
cat > "$TMP/capture-tests.mjs" <<'JS'
import { writeFileSync } from 'node:fs';

const port = process.env.CDP_PORT;
const jobs = [];
const args = process.argv.slice(2);
for (let i = 0; i + 4 < args.length; i += 5) {
  jobs.push({ out: args[i], w: +args[i + 1], h: +args[i + 2], dpr: +args[i + 3], url: args[i + 4] });
}
if (!jobs.length) throw new Error('no capture jobs');

const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const page = list.find((t) => t.type === 'page');
if (!page) throw new Error('no page target');
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
let nextId = 1;
const waiting = new Map();
ws.onmessage = (ev) => {
  const msg = JSON.parse(ev.data);
  if (msg.id && waiting.has(msg.id)) {
    const p = waiting.get(msg.id);
    waiting.delete(msg.id);
    msg.error ? p.rej(new Error(JSON.stringify(msg.error))) : p.res(msg.result);
  }
};
const send = (method, params = {}) => new Promise((res, rej) => {
  const id = nextId++;
  waiting.set(id, { res, rej });
  ws.send(JSON.stringify({ id, method, params }));
});

await send('Page.enable');
await send('Runtime.enable');

const stateExpr = `(() => {
  const norm = (s) => (s || '').replace(/\\s+/g, ' ').trim();
  const screen = document.querySelector('#screen-tests');
  const card = document.querySelector('.test-card[data-test="checkers"]');
  const badge = card && card.querySelector('[data-badge]');
  const live = document.querySelector('#instrLive');
  const canvas = card && card.querySelector('canvas');
  const obs = card ? [...card.querySelectorAll('[data-observed] > div')] : [];
  const q = (k) => document.querySelector('#railCounters [data-c="' + k + '"]');
  const s = {
    badge: norm(badge && badge.textContent),
    live: norm(live && live.textContent),
    rendered: canvas && canvas.dataset.rendered,
    observed: obs.length,
    observedOk: obs.length === 3 && obs.every((n) => norm(n.textContent).startsWith('✓')),
    instances: norm(q('instances') && q('instances').textContent),
    fragments: norm(q('fragments') && q('fragments').textContent),
    cycles: norm(q('cycles') && q('cycles').textContent)
  };
  s.ok = !!(screen && !screen.hidden) && s.badge.includes('PASS') &&
    s.live === 'Checkers parity' && s.rendered === 'checkers-crop' &&
    s.observedOk && s.instances === '69' && s.fragments === '17,664' &&
    s.cycles === '957,115';
  return s;
})()`;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

for (const job of jobs) {
  await send('Emulation.setDeviceMetricsOverride', {
    width: job.w, height: job.h, deviceScaleFactor: job.dpr, mobile: false
  });
  await send('Page.navigate', { url: job.url });
  let last = null;
  let ok = false;
  const deadline = Date.now() + 45000;
  while (Date.now() < deadline) {
    await sleep(150);
    try {
      const r = await send('Runtime.evaluate', { expression: stateExpr, returnByValue: true });
      last = r.result && r.result.value;
      if (last && last.ok) { ok = true; break; }
    } catch (_) { /* navigation still in flight */ }
  }
  if (!ok) throw new Error(`Checkers did not settle for ${job.url}: ${JSON.stringify(last)}`);
  // Flush the final DOM/canvas paint before grabbing the surface.
  await send('Runtime.evaluate', {
    expression: 'new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))',
    awaitPromise: true
  });
  const shot = await send('Page.captureScreenshot', {
    format: 'png', fromSurface: true, captureBeyondViewport: false
  });
  writeFileSync(job.out, Buffer.from(shot.data, 'base64'));
  console.log(`  ${job.out} ready: ${last.badge} / ${last.live} / inst ${last.instances}`);
}
ws.close();
JS

printf 'capturing Checkers screenshots (CDP wait)\n'
"$CHROME" --headless=new --disable-gpu --no-sandbox --hide-scrollbars \
  --no-first-run --no-default-browser-check --remote-debugging-port=0 \
  --user-data-dir="$TMP/chrome-profile" about:blank \
  >"$TMP/chrome.log" 2>&1 &
CHROME_PID=$!

cdp_ready=0
i=0
while [ "$i" -lt 150 ]; do
  if [ -s "$TMP/chrome-profile/DevToolsActivePort" ]; then cdp_ready=1; break; fi
  i=$((i + 1))
  sleep 0.1
done
[ "$cdp_ready" = "1" ] || fail "Chrome DevTools endpoint did not start"
CDP_PORT=$(head -n 1 "$TMP/chrome-profile/DevToolsActivePort")
[ -n "$CDP_PORT" ] || fail "could not read the DevTools port"

i=0
while [ "$i" -lt 100 ]; do
  if curl -fsS -o /dev/null "http://127.0.0.1:$CDP_PORT/json/version" 2>/dev/null; then break; fi
  i=$((i + 1))
  sleep 0.1
done

CDP_PORT="$CDP_PORT" node "$TMP/capture-tests.mjs" \
  "$SHOTS/tests-desktop.png" 1440 2150 2 "$BASE/?demo=checkers&static=1" \
  "$SHOTS/tests-mobile.png"   390 2500 2 "$BASE/?demo=checkers&static=1"

kill "$CHROME_PID" 2>/dev/null || true
wait "$CHROME_PID" 2>/dev/null || true
CHROME_PID=""

printf 'capturing static screenshots\n'
shoot device-desktop.png   1280 1120 "?panel=device&static=1"
shoot about-desktop.png    1280 1250 "?panel=about&static=1"

printf 'cropping for print\n'
python3 - "$SHOTS" <<'PY'
import sys
from PIL import Image

shots = sys.argv[1]

def crop(src, out, box, dpr=2):
    """box is (x0, y0, x1, y1) in CSS pixels of the captured viewport."""
    im = Image.open(f"{shots}/{src}")
    x0, y0, x1, y1 = [int(round(v * dpr)) for v in box]
    piece = im.crop((x0, y0, x1, y1))
    piece.save(f"{shots}/{out}")
    print(f"  {out} {piece.width}x{piece.height}")

# Device desktop: main column (title/device/actions), and a tight cover hero.
crop("device-desktop.png", "crop-device-hero.png",  (370, 20, 805, 540))
crop("device-desktop.png", "crop-device-panel.png", (370, 20, 805, 820))

# Checkers card: header + PASS badge + full board crop + caption.
crop("tests-desktop.png", "crop-checkers-card.png", (450, 774, 895, 1270))
# Instruments rail: full card, gauges and counters.
crop("tests-desktop.png", "crop-instruments.png",   (906, 26, 1216, 562))

# About: versions card.
crop("about-desktop.png", "crop-about-versions.png", (378, 120, 812, 430))
# Mobile: bottom flight strip.
crop("tests-mobile.png", "crop-flight-bar.png",      (0, 2440, 390, 2500))
PY

printf 'rendering PDF\n'
"$CHROME" --headless=new --disable-gpu --no-sandbox --allow-file-access-from-files \
  --no-pdf-header-footer --virtual-time-budget=20000 \
  --print-to-pdf="$PDF" "file://$HTML" 2>/dev/null
[ -f "$PDF" ] || fail "PDF was not written"

pages=$(pdfinfo "$PDF" | awk '/^Pages:/{print $2}')
[ "$pages" = "4" ] || fail "expected 4 pages, pdfinfo reports $pages"
text=$(pdftotext "$PDF" - 2>/dev/null || true)
flat=$(printf '%s' "$text" | tr '\n' ' ' | tr -s ' ')
for needle in "Lodolite GPU" "Boot and Device" "Tests and instruments" "Configure, verify, explore"; do
  printf '%s' "$flat" | grep -q "$needle" || fail "PDF text is missing: $needle"
done
printf '%s' "$text" | grep -q "Page 4 of 4" || fail "PDF is missing the final page footer"

# Verify the Quickstart tab now that the PDF exists (iframe + download link).
printf 'capturing Quickstart tab\n'
shoot quickstart-tab.png 1280 900 "?panel=quickstart&static=1"

printf '\nquickstart.pdf: %s pages, %s bytes\n' "$pages" "$(wc -c < "$PDF" | tr -d ' ')"
printf 'screenshots in %s:\n' "$SHOTS"
for f in device-desktop.png tests-desktop.png tests-mobile.png about-desktop.png \
         crop-device-hero.png crop-device-panel.png crop-checkers-card.png \
         crop-instruments.png crop-about-versions.png crop-flight-bar.png \
         quickstart-tab.png; do
  [ -f "$SHOTS/$f" ] && printf '  %-26s %s bytes\n' "$f" "$(wc -c < "$SHOTS/$f" | tr -d ' ')"
done
printf 'done\n'
