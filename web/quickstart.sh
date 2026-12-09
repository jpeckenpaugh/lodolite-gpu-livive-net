#!/bin/sh
# Regenerate the Lodolite GPU Quickstart Guide.
#
#   sh web/quickstart.sh
#
# Captures fresh screenshots from the local panel with headless Chrome, composes
# the four-model 3D contact sheet from the golden fixture frames, templates the
# current build facts from web/manifest.json, renders web/quickstart.pdf, and
# verifies that the result is exactly four Letter pages.
#
# The golden frames carry a transparent (0,0,0,0) background, so the contact
# sheet keeps their RGBA data and composites each frame over a light checkerboard
# matte. The checker is a viewer aid for print; it is not part of the render.
#
# Requirements (macOS): Google Chrome, Python 3 with Pillow, poppler
# (pdfinfo/pdftotext), and Node 22+ (built-in WebSocket for the Chrome
# DevTools Protocol waits used by the live captures).
# Optional: PORT to override the local HTTP port.
#
# The PDF is self-contained: local images only, no remote fonts or requests.

set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
WEB="$ROOT/web"
SHOTS="$WEB/screenshots"
HTML="$WEB/quickstart.html"
RENDER="$WEB/.quickstart.render.html"
PDF="$WEB/quickstart.pdf"
MANIFEST="$WEB/manifest.json"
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
[ -f "$MANIFEST" ] || fail "missing manifest; run web/build.sh first"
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
  rm -f "$RENDER"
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

# Live captures wait on the real DOM instead of racing a fixed time budget.
# The 3D card must have finished a 50-frame verification with Human-in-the-Loop
# selected; we then scrub to frame 10 and reset any demo auto-scroll so the
# figure reads clearly in print. Each job also measures the live bounding boxes
# it needs, so the print crops follow the current layout instead of stale
# hand-written coordinates.
cat > "$TMP/capture-live.mjs" <<'JS'
import { writeFileSync } from 'node:fs';

const port = process.env.CDP_PORT;
const jobs = [];
const args = process.argv.slice(2);
for (let i = 0; i + 5 < args.length; i += 6) {
  jobs.push({ out: args[i], w: +args[i + 1], h: +args[i + 2], dpr: +args[i + 3],
    kind: args[i + 4], url: args[i + 5] });
}
if (!jobs.length) throw new Error('no capture jobs');

const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const page = list.find((t) => t.type === 'page');
if (!page) throw new Error('no page target');
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
let nextId = 1;
const waiting = new Map();
let consoleErrors = [];
ws.onmessage = (ev) => {
  const msg = JSON.parse(ev.data);
  if (msg.id && waiting.has(msg.id)) {
    const p = waiting.get(msg.id);
    waiting.delete(msg.id);
    msg.error ? p.rej(new Error(JSON.stringify(msg.error))) : p.res(msg.result);
    return;
  }
  if (msg.method === 'Runtime.exceptionThrown') {
    const d = msg.params.exceptionDetails || {};
    consoleErrors.push('exception: ' + (d.text || d.exception && d.exception.description || 'unknown'));
  } else if (msg.method === 'Runtime.consoleAPICalled' && msg.params.type === 'error') {
    consoleErrors.push('console.error: ' + (msg.params.args || []).map((a) => a.value || a.description || '').join(' '));
  }
};
const send = (method, params = {}) => new Promise((res, rej) => {
  const id = nextId++;
  waiting.set(id, { res, rej });
  ws.send(JSON.stringify({ id, method, params }));
});

await send('Page.enable');
await send('Runtime.enable');

const spinExpr = `(() => {
  const norm = (s) => (s || '').replace(/\\s+/g, ' ').trim();
  const screen = document.querySelector('#screen-tests');
  const card = document.querySelector('.test-card[data-test="model-spin"]');
  const selected = card && card.querySelector('[data-model][aria-checked="true"]');
  const s = {
    badge: norm(card && card.querySelector('[data-badge]') && card.querySelector('[data-badge]').textContent),
    status: norm(card && card.querySelector('[data-spin-status]') && card.querySelector('[data-spin-status]').textContent),
    observed: norm(card && card.querySelector('[data-observed]') && card.querySelector('[data-observed]').textContent),
    model: norm(card && card.querySelector('[data-model-name]') && card.querySelector('[data-model-name]').textContent),
    selected: selected && selected.dataset.model,
    rendered: card && card.querySelector('canvas') && card.querySelector('canvas').dataset.rendered,
    frame: norm(card && card.querySelector('[data-frame]') && card.querySelector('[data-frame]').textContent)
  };
  s.ok = !!(screen && !screen.hidden) && s.badge.includes('PASS') &&
    s.status === '50/50 frames match' && s.observed.startsWith('✓ 50/50') &&
    s.model === 'Human-in-the-Loop' && s.selected === 'human' &&
    s.rendered === 'raw:320x320';
  return s;
})()`;

const quickstartExpr = `(() => {
  const norm = (s) => (s || '').replace(/\\s+/g, ' ').trim();
  const embed = document.querySelector('#qsEmbed');
  const frame = document.querySelector('#qsFrame');
  const download = document.querySelector('#qsDownload');
  const sub = document.querySelector('#qsSub');
  const s = {
    embed: !!(embed && !embed.hidden),
    src: (frame && frame.getAttribute('src')) || '',
    download: !!(download && !download.hasAttribute('aria-disabled')),
    sub: norm(sub && sub.textContent)
  };
  s.ok = s.embed && /web\\/quickstart\\.pdf$/.test(s.src) && s.download &&
    s.sub === '4-page guide · PDF';
  return s;
})()`;

const deviceExpr = `(() => {
  const norm = (s) => (s || '').replace(/\\s+/g, ' ').trim();
  const screen = document.querySelector('#screen-device');
  const build = document.querySelector('#devBuild');
  const health = document.querySelector('#devHealth');
  const s = {
    build: norm(build && build.textContent),
    health: norm(health && health.textContent)
  };
  s.ok = !!(screen && !screen.hidden) && s.build && s.build !== '—' &&
    s.health.indexOf('Healthy') >= 0;
  return s;
})()`;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const scrub = `(() => {
  const card = document.querySelector('.test-card[data-test="model-spin"]');
  const s = card && card.querySelector('[data-scrub]');
  if (!s) return false;
  s.value = '10';
  s.dispatchEvent(new Event('input', { bubbles: true }));
  window.scrollTo(0, 0);
  return true;
})()`;

const openEvidence = `(async () => {
  const card = document.querySelector('.test-card[data-test="model-spin"]');
  const btn = card && card.querySelector('[data-evidence-toggle]');
  const detail = card && card.querySelector('[data-evidence]');
  if (!btn || !detail) return false;
  if (!detail.open) btn.click();
  const deadline = Date.now() + 5000;
  while (!detail.open && Date.now() < deadline) {
    await new Promise((r) => setTimeout(r, 50));
  }
  window.scrollTo(0, 0);
  return detail.open;
})()`;

const openInfo = `(async () => {
  const btn = document.querySelector('#readInfoBtn');
  const panel = document.querySelector('#readInfoPanel');
  if (!btn || !panel) return false;
  if (panel.hidden) btn.click();
  const deadline = Date.now() + 5000;
  while (panel.hidden && Date.now() < deadline) {
    await new Promise((r) => setTimeout(r, 50));
  }
  window.scrollTo(0, 0);
  return !panel.hidden;
})()`;

const measureExpr = `(() => {
  const rect = (sel) => {
    const el = document.querySelector(sel);
    if (!el) return null;
    const r = el.getBoundingClientRect();
    return { x: r.x, y: r.y, w: r.width, h: r.height, r: r.right, b: r.bottom };
  };
  const card = '.test-card[data-test="model-spin"]';
  return {
    title: rect('#screen-device .title-block'),
    devGroup: rect('#screen-device section[aria-labelledby="deviceGroupTitle"]'),
    actionsGroup: rect('#screen-device section[aria-labelledby="actionsGroupTitle"]'),
    workbench: rect('.workbench-head'),
    card: rect(card),
    evidenceBtn: rect(card + ' [data-evidence-toggle]'),
    evidence: rect(card + ' [data-evidence]'),
    counters: rect(card + ' [data-counters]'),
    qsHead: rect('.read-head'),
    qsPanel: rect('#readInfoPanel')
  };
})()`;

const boxFor = (kind, m, w, h) => {
  let box = [0, 0, w, h];
  if (kind === 'device' && m.title && m.devGroup && m.actionsGroup) {
    return {
      hero: [Math.min(m.title.x, m.devGroup.x) - 8, m.title.y - 8,
        Math.max(m.title.r, m.devGroup.r) + 8, m.devGroup.b + 8],
      panel: [Math.min(m.title.x, m.devGroup.x) - 8, m.title.y - 8,
        Math.max(m.title.r, m.actionsGroup.r) + 8, m.actionsGroup.b + 8]
    };
  }
  if (kind === 'spin' && m.workbench && m.card) {
    box = [m.workbench.x - 8, m.workbench.y - 10, m.card.r + 8, m.card.b + 8];
  } else if (kind === 'evidence' && m.evidenceBtn && m.evidence && m.counters) {
    box = [m.evidence.x - 8, m.evidenceBtn.y - 8,
      m.evidence.r + 8, m.counters.b + 10];
  } else if (kind === 'qsinfo' && m.qsHead && m.qsPanel) {
    box = [Math.min(m.qsHead.x, m.qsPanel.x) - 8,
      Math.min(m.qsHead.y, m.qsPanel.y) - 8,
      Math.max(m.qsHead.r, m.qsPanel.r) + 8,
      Math.max(m.qsHead.b, m.qsPanel.b) + 8];
  }
  return box;
};

const boxes = {};

for (const job of jobs) {
  await send('Emulation.setDeviceMetricsOverride', {
    width: job.w, height: job.h, deviceScaleFactor: job.dpr, mobile: false
  });
  consoleErrors = [];
  await send('Page.navigate', { url: job.url });
  const expr = (job.kind === 'quickstart' || job.kind === 'qsinfo')
    ? quickstartExpr : (job.kind === 'device' ? deviceExpr : spinExpr);
  let last = null;
  let ok = false;
  const deadline = Date.now() + 45000;
  while (Date.now() < deadline) {
    await sleep(150);
    try {
      const r = await send('Runtime.evaluate', { expression: expr, returnByValue: true });
      last = r.result && r.result.value;
      if (last && last.ok) { ok = true; break; }
    } catch (_) { /* navigation still in flight */ }
  }
  if (!ok) throw new Error(`capture did not settle for ${job.url}: ${JSON.stringify(last)}`);

  if (job.kind === 'spin' || job.kind === 'evidence') {
    const r = await send('Runtime.evaluate', {
      expression: scrub, returnByValue: true, awaitPromise: true
    });
    if (!r.result || !r.result.value) throw new Error('frame scrub did not run');
  }
  if (job.kind === 'evidence') {
    const r = await send('Runtime.evaluate', {
      expression: openEvidence, returnByValue: true, awaitPromise: true
    });
    if (!r.result || !r.result.value) throw new Error('evidence disclosure did not open');
  }
  if (job.kind === 'qsinfo') {
    const r = await send('Runtime.evaluate', {
      expression: openInfo, returnByValue: true, awaitPromise: true
    });
    if (!r.result || !r.result.value) throw new Error('result info did not open');
  }

  await sleep(350);
  if (consoleErrors.length) {
    throw new Error(`console errors for ${job.url}: ${consoleErrors.join(' | ')}`);
  }

  const measured = await send('Runtime.evaluate', {
    expression: measureExpr, returnByValue: true
  });
  const m = measured.result.value;
  const raw = boxFor(job.kind, m, job.w, job.h);
  const clamp = (b) => [Math.max(0, b[0]), Math.max(0, b[1]),
    Math.min(job.w, b[2]), Math.min(job.h, b[3])].map((v) => Math.round(v));
  if (job.kind === 'device') {
    boxes['device-hero'] = clamp(raw.hero);
    boxes['device-panel'] = clamp(raw.panel);
  }
  const box = clamp(raw.panel || raw);
  boxes[job.out.split('/').pop()] = box;
  console.log(`  ${job.out} ready: ${JSON.stringify(last)} crop=${box.join(',')}` +
    (job.kind === 'device' ? ` hero=${boxes['device-hero'].join(',')}` : ''));

  // Flush the final DOM/canvas paint before grabbing the surface.
  await send('Runtime.evaluate', {
    expression: 'new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))',
    awaitPromise: true
  });
  const shot = await send('Page.captureScreenshot', {
    format: 'png', fromSurface: true, captureBeyondViewport: false
  });
  writeFileSync(job.out, Buffer.from(shot.data, 'base64'));
}
writeFileSync(process.env.CROP_BOXES, JSON.stringify(boxes, null, 2));
ws.close();
JS

start_chrome() {
  rm -f "$TMP/chrome-profile/DevToolsActivePort"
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
}

stop_chrome() {
  kill "$CHROME_PID" 2>/dev/null || true
  wait "$CHROME_PID" 2>/dev/null || true
  CHROME_PID=""
}

printf 'capturing 3D Workloads and result guidance (CDP wait)\n'
start_chrome
CROP_BOXES="$TMP/crop-boxes.json" CDP_PORT="$CDP_PORT" node "$TMP/capture-live.mjs" \
  "$SHOTS/device-desktop.png"         1280 1120 2 device  "$BASE/?panel=device&static=1" \
  "$SHOTS/model-spin-desktop.png"     1440 1100 2 spin    "$BASE/?demo=model-spin&model=human&static=1" \
  "$SHOTS/model-spin-evidence.png"    1440 1500 2 evidence "$BASE/?demo=model-spin&model=human&static=1" \
  "$SHOTS/model-spin-mobile.png"       390  844 2 spin    "$BASE/?demo=model-spin&model=human&static=1" \
  "$SHOTS/quickstart-info-desktop.png" 1280 1000 2 qsinfo "$BASE/?panel=quickstart&static=1" \
  "$SHOTS/quickstart-info-mobile.png"   390  844 2 qsinfo "$BASE/?panel=quickstart&static=1"
stop_chrome

printf 'composing contact sheet and cropping for print\n'
python3 - "$SHOTS" "$ROOT" "$TMP/crop-boxes.json" <<'PY'
import json
import sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

shots = Path(sys.argv[1])
root = Path(sys.argv[2])
boxes = json.loads(Path(sys.argv[3]).read_text())
manifest = json.loads((root / "web/manifest.json").read_text())
spin = next(t for t in manifest["tests"] if t.get("kind") == "spin")
models = spin["models"]


def crop(src, out, box, dpr=2):
    """box is (x0, y0, x1, y1) in CSS pixels of the captured viewport."""
    im = Image.open(shots / src)
    x0, y0, x1, y1 = [int(round(v * dpr)) for v in box]
    piece = im.crop((x0, y0, x1, y1))
    piece.save(shots / out)
    print(f"  {out} {piece.width}x{piece.height}")


def crop_measured(src, out, dpr=2):
    """Crop using the live bounding box measured during capture."""
    if src not in boxes:
        raise SystemExit(f"missing measured crop box for {src}")
    crop(src, out, boxes[src], dpr)
    print(f"    box {tuple(boxes[src])}")


# Device desktop: main column (title/device/actions), and a tight cover hero.
crop("device-desktop.png", "crop-device-hero.png", boxes["device-hero"])
print(f"    box {tuple(boxes['device-hero'])}")
crop("device-desktop.png", "crop-device-panel.png", boxes["device-panel"])
print(f"    box {tuple(boxes['device-panel'])}")

# Tests workbench: workload heading, three-way tabs, focused card, verdict and
# the closed "View evidence" control. Page-3 lead figure.
crop_measured("model-spin-desktop.png", "crop-model-spin.png")

# The same card after "View evidence" is opened: expected/observed hashes, host
# wall time and counters are only laid out in this state.
crop_measured("model-spin-evidence.png", "crop-model-evidence.png")

# Quickstart "How to read a result" control with its dialog open.
crop_measured("quickstart-info-desktop.png", "crop-quickstart-info.png")

# Phone captures at the documented 390x844 CSS viewport. Full-height copies are
# kept for review; the flight strip stays a tight print crop.
crop("model-spin-mobile.png", "crop-phone-workbench.png", (0, 0, 390, 844))
crop("quickstart-info-mobile.png", "crop-phone-info.png", (0, 0, 390, 844))
crop("model-spin-mobile.png", "crop-flight-bar.png", (0, 794, 390, 844))

# Four-model 2x2 golden contact sheet, labelled in the image.
#
# The frames are RGBA with a transparent (0,0,0,0) background. Keep the alpha
# channel and composite each frame over a light checkerboard matte so print
# readers can see that the background is transparent, not black. The checker is
# a viewer aid only; no alpha is dropped without being reported.
tile = 320
label_h = 34
gap = 12
margin = 12
cell_w = tile
cell_h = tile + label_h
sheet_w = margin * 2 + cell_w * 2 + gap
sheet_h = margin * 2 + cell_h * 2 + gap
matte_light = (255, 255, 255)
matte_shade = (226, 226, 232)
matte_step = 8  # 8 px squares = 16 px checker period, like the web preview
sheet_bg = (244, 244, 247)
label_ink = (28, 28, 30)
sheet = Image.new("RGB", (sheet_w, sheet_h), sheet_bg)
draw = ImageDraw.Draw(sheet)


def checkerboard(size):
    """RGB checkerboard matte used behind each transparent frame."""
    board = Image.new("RGB", size, matte_light)
    board_draw = ImageDraw.Draw(board)
    for y in range(0, size[1], matte_step):
        for x in range(0, size[0], matte_step):
            if ((x // matte_step) + (y // matte_step)) % 2:
                board_draw.rectangle(
                    [x, y, x + matte_step - 1, y + matte_step - 1],
                    fill=matte_shade,
                )
    return board

font_paths = [
    "/System/Library/Fonts/Helvetica.ttc",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
    "/Library/Fonts/Arial.ttf",
]
font = None
for path in font_paths:
    if Path(path).exists():
        try:
            font = ImageFont.truetype(path, 26)
            break
        except OSError:
            pass
if font is None:
    font = ImageFont.load_default()

for index, model in enumerate(models[:4]):
    frame = root / model["framesDir"] / "00.png"
    im = Image.open(frame)
    if "A" not in im.getbands():
        raise SystemExit(f"{frame}: expected an alpha channel; refusing to drop it")
    im = im.convert("RGBA")
    if im.size != (tile, tile):
        im = im.resize((tile, tile), Image.Resampling.LANCZOS)
    alpha = im.getchannel("A")
    transparent = sum(1 for value in alpha.getdata() if value == 0)
    if transparent == 0:
        raise SystemExit(f"{frame}: fully opaque; transparency would be lost")
    cell = checkerboard((tile, tile)).convert("RGBA")
    cell.alpha_composite(im)
    col = index % 2
    row = index // 2
    x = margin + col * (cell_w + gap)
    y = margin + row * (cell_h + gap)
    sheet.paste(cell.convert("RGB"), (x, y))
    label = model["label"]
    bbox = draw.textbbox((0, 0), label, font=font)
    tw = bbox[2] - bbox[0]
    draw.text((x + (tile - tw) / 2, y + tile + 5), label, fill=label_ink, font=font)
    print(f"  {model['id']}: {transparent} transparent px of {tile * tile} composited over checkerboard")

sheet.save(shots / "crop-model-contact-sheet.png")
print(f"  crop-model-contact-sheet.png {sheet.width}x{sheet.height}")
PY

printf 'templating build facts from web/manifest.json\n'
python3 - "$MANIFEST" "$HTML" "$RENDER" "$WEB/lodolite_gpu_web.wasm" <<'PY'
import json
import re
import sys
from pathlib import Path

manifest_path, source_path, render_path, wasm_path = map(Path, sys.argv[1:])
manifest = json.loads(manifest_path.read_text())
build = manifest["build"]
ui = manifest["ui"]["minVersion"]
abi = manifest["abi"]
limits = manifest["limits"]
spin = next(t for t in manifest["tests"] if t.get("kind") == "spin")
models = {m["id"]: m for m in spin["models"]}

def short_seq(model_id, suffix_len):
    seq = models[model_id]["expectedSequence"]
    return seq[:8] + "…" + seq[-suffix_len:]

facts = {
    "BUILD_ID": build["id"],
    "BUILD_RENDERER": build["renderer"],
    "BUILD_WASM_SHA256": build["wasmSha256"],
    "BUILD_BUILT_AT": build["builtAt"],
    "BUILD_UI_VERSION": ui,
    "BUILD_ABI_VERSION": str(abi["version"]),
    "BUILD_ABI_TRANSPORT": abi["transport"],
    "BUILD_LIMITS": f'{limits["maxWidth"]} × {limits["maxHeight"]}',
    "BUILD_WASM_BYTES": f"{wasm_path.stat().st_size:,}",
    "SEQ_GEM": short_seq("gem", 5),
    "SEQ_NPU": short_seq("npu", 7),
    "SEQ_HUMAN": short_seq("human", 8),
    "SEQ_BUDDHA": short_seq("buddha", 7),
}
html = source_path.read_text()
for key, value in facts.items():
    html = html.replace("{{" + key + "}}", value)
missing = sorted(set(re.findall(r"\{\{[A-Z0-9_]+\}\}", html)))
if missing:
    raise SystemExit("unresolved template placeholders: " + ", ".join(missing))
render_path.write_text(html)
print("  " + ", ".join(f"{k}={facts[k]}" for k in ("BUILD_ID", "BUILD_UI_VERSION", "BUILD_ABI_VERSION")))
PY

printf 'rendering PDF\n'
"$CHROME" --headless=new --disable-gpu --no-sandbox --allow-file-access-from-files \
  --no-pdf-header-footer --virtual-time-budget=20000 \
  --print-to-pdf="$PDF" "file://$RENDER" 2>/dev/null
[ -f "$PDF" ] || fail "PDF was not written"

pages=$(pdfinfo "$PDF" | awk '/^Pages:/{print $2}')
[ "$pages" = "4" ] || fail "expected 4 pages, pdfinfo reports $pages"
build_id=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["build"]["id"])' "$MANIFEST")
text=$(pdftotext "$PDF" - 2>/dev/null || true)
flat=$(printf '%s' "$text" | tr '\n' ' ' | tr -s ' ' | tr '[:upper:]' '[:lower:]')
for needle in "lodolite gpu" "boot and device" "3d workloads" \
  "human-in-the-loop" "digital buddha" "50/50" "$build_id" \
  "transparent" "alpha" "checkerboard" \
  "configure, verify, explore" "js hypervisor" "wasm"; do
  printf '%s' "$flat" | grep -q "$needle" || fail "PDF text is missing: $needle"
done
printf '%s' "$text" | grep -q "Page 4 of 4" || fail "PDF is missing the final page footer"

# Verify the Quickstart tab now that the PDF exists: iframe + download link.
printf 'verifying Quickstart tab (CDP)\n'
start_chrome
CROP_BOXES="$TMP/crop-boxes-verify.json" CDP_PORT="$CDP_PORT" node "$TMP/capture-live.mjs" \
  "$SHOTS/quickstart-tab.png" 1280 900 2 quickstart "$BASE/?panel=quickstart&static=1"
stop_chrome

printf '\nquickstart.pdf: %s pages, %s bytes\n' "$pages" "$(wc -c < "$PDF" | tr -d ' ')"
printf 'screenshots in %s:\n' "$SHOTS"
for f in device-desktop.png model-spin-desktop.png model-spin-evidence.png \
         model-spin-mobile.png quickstart-info-desktop.png quickstart-info-mobile.png \
         crop-device-hero.png crop-device-panel.png crop-model-spin.png \
         crop-model-evidence.png crop-quickstart-info.png crop-phone-workbench.png \
         crop-phone-info.png crop-model-contact-sheet.png crop-flight-bar.png \
         quickstart-tab.png; do
  [ -f "$SHOTS/$f" ] && printf '  %-30s %s bytes\n' "$f" "$(wc -c < "$SHOTS/$f" | tr -d ' ')"
done
printf 'done\n'
