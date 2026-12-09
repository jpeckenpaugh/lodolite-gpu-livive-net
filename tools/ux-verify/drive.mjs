// Browser-level UX/behaviour checks for the static panel.
//
// This file is driven by tools/ux-verify/run.sh, which starts a local HTTP
// server and headless Chrome, then passes CDP_PORT, BASE and OUT. Running it
// directly is possible if you supply those variables yourself.
//
//   CDP_PORT=... BASE=http://127.0.0.1:PORT OUT=/tmp/shots node drive.mjs
//
// Local tool, not a CI gate. See tools/ux-verify/README.md.

import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const CDP_PORT = process.env.CDP_PORT;
if (!CDP_PORT) {
  console.error('FAIL: CDP_PORT is required; run tools/ux-verify/run.sh instead');
  process.exit(2);
}
const BASE = process.env.BASE || 'http://127.0.0.1:8123';
const OUT = process.env.OUT || mkdtempSync(join(tmpdir(), 'lodolite-ux-verify-shots-'));
mkdirSync(OUT, { recursive: true });

const list = await (await fetch(`http://127.0.0.1:${CDP_PORT}/json/list`)).json();
const page = list.find((t) => t.type === 'page');
if (!page) throw new Error('no page target');
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });

let nextId = 1;
const waiting = new Map();
let consoleErrors = [];
let requests = [];
let manifestOverride = null;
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
    consoleErrors.push('exception: ' + (d.text || (d.exception && d.exception.description) || 'unknown'));
  } else if (msg.method === 'Runtime.consoleAPICalled' && msg.params.type === 'error') {
    consoleErrors.push('console.error: ' + (msg.params.args || []).map((a) => a.value || a.description || '').join(' '));
  } else if (msg.method === 'Log.entryAdded' && msg.params.entry.level === 'error') {
    consoleErrors.push('log: ' + msg.params.entry.text);
  } else if (msg.method === 'Fetch.requestPaused') {
    if (manifestOverride === null) {
      send('Fetch.continueRequest', { requestId: msg.params.requestId });
    } else {
      send('Fetch.fulfillRequest', {
        requestId: msg.params.requestId,
        responseCode: 200,
        responseHeaders: [{ name: 'Content-Type', value: 'application/json' }],
        body: Buffer.from(manifestOverride, 'utf8').toString('base64')
      });
    }
  } else if (msg.method === 'Network.requestWillBeSent') {
    requests.push(msg.params.request.url);
  }
};
const send = (method, params = {}) => new Promise((res, rej) => {
  const id = nextId++;
  waiting.set(id, { res, rej });
  ws.send(JSON.stringify({ id, method, params }));
});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function evaluate(expression, awaitPromise = false) {
  const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise });
  if (r.exceptionDetails) throw new Error('eval: ' + JSON.stringify(r.exceptionDetails));
  return r.result && r.result.value;
}
async function waitFor(expression, timeout = 45000) {
  const deadline = Date.now() + timeout;
  let last;
  while (Date.now() < deadline) {
    try {
      last = await evaluate(expression);
      if (last) return last;
    } catch (_) { /* navigation in flight */ }
    await sleep(150);
  }
  throw new Error('timeout waiting for: ' + expression + ' last=' + JSON.stringify(last));
}
async function setViewport(width, height) {
  await send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: true });
  await send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
}
async function navigate(path) {
  consoleErrors = [];
  requests = [];
  await send('Page.navigate', { url: BASE + path });
  await waitFor('document.readyState === "complete"');
}
async function shot(name) {
  await evaluate('new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))', true);
  const png = await send('Page.captureScreenshot', {
    format: 'png', fromSurface: true, captureBeyondViewport: false
  });
  writeFileSync(OUT + '/' + name, Buffer.from(png.data, 'base64'));
  console.log('screenshot', name);
}
function externalRequests() {
  return requests.filter((u) => !u.startsWith(BASE) && !u.startsWith('data:') &&
    !u.startsWith('blob:') && !u.startsWith('chrome-extension:') && !u.startsWith('chrome:'));
}
class AssertionFailure extends Error {
  constructor(message, extra) {
    super(message);
    this.name = 'AssertionFailure';
    this.extra = extra;
  }
}
let passed = 0;
let failed = 0;
function assert(cond, message, extra) {
  if (!cond) throw new AssertionFailure(message, extra);
  passed += 1;
  console.log('ok', message);
}
const results = {};

await send('Page.enable');
await send('Runtime.enable');
await send('Network.enable');
await send('Log.enable');
await send('Fetch.enable', { patterns: [{ urlPattern: '*web/manifest.json*', requestStage: 'Request' }] });

const baseManifest = await (await fetch(BASE + '/web/manifest.json')).json();
function manifestText(mutate) {
  const copy = JSON.parse(JSON.stringify(baseManifest));
  mutate(copy);
  return JSON.stringify(copy);
}

async function run() {
  /* ── Initial screen at three viewports ─────────────────────────────── */
  for (const vp of [
    { name: 'phone', w: 390, h: 844 },
    { name: 'portrait', w: 834, h: 1194 },
    { name: 'landscape', w: 1194, h: 834 }
  ]) {
    await setViewport(vp.w, vp.h);
    await navigate(vp.name === 'phone' ? '/' : '/?panel=device&static=1');
    await waitFor('(() => { const app = document.getElementById("app"); return app && !app.hidden; })()');
    await shot('device-' + vp.name + '.png');
    const metrics = await evaluate(`(() => ({
      innerWidth: window.innerWidth,
      innerHeight: window.innerHeight,
      scrollWidth: document.documentElement.scrollWidth,
      screen: [...document.querySelectorAll('.screen')].filter(s => !s.hidden).map(s => s.dataset.screen),
      title: document.getElementById('deviceTitle').textContent,
      status: document.getElementById('statusText').textContent
    }))()`);
    results['device-' + vp.name] = metrics;
    assert(metrics.scrollWidth <= metrics.innerWidth, 'no horizontal overflow at ' + vp.w + ' px', metrics);
    assert(metrics.screen.length === 1 && metrics.screen[0] === 'device', 'Device is the landing screen at ' + vp.w);
    assert(consoleErrors.length === 0, 'no console errors on Device at ' + vp.w, consoleErrors);
    assert(externalRequests().length === 0, 'no external requests on Device at ' + vp.w, externalRequests());
  }

  /* ── Phone: Tests, verify, evidence ────────────────────────────────── */
  await setViewport(390, 844);
  await navigate('/?panel=tests&model=gem&static=1');
  await waitFor('(() => { const c = document.querySelector(".test-card[data-test=\\"model-spin\\"]"); return c && !c.hidden; })()');
  await shot('tests-3d-phone.png');

  await evaluate('document.querySelector("[data-test=\\"model-spin\\"] [data-run]").click()');
  await waitFor('document.querySelector("[data-test=\\"model-spin\\"] [data-spin-status]").textContent.includes("50/50 frames match")');
  const phonePass = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="model-spin"]');
    const vis = el => el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    return {
      badge: c.querySelector('[data-badge]').textContent,
      status: c.querySelector('[data-spin-status]').textContent,
      observed: c.querySelector('[data-observed]').textContent,
      model: c.querySelector('[data-model-name]').textContent,
      evidenceLabel: c.querySelector('[data-evidence-toggle]').textContent,
      evidenceOpen: c.querySelector('[data-evidence]').open,
      summaryVisible: vis(c.querySelector('[data-evidence] summary')),
      factsVisible: vis(c.querySelector('.test-facts')),
      countersVisible: vis(c.querySelector('[data-counters]')),
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth
    };
  })()`);
  results.phoneGem = phonePass;
  assert(/PASS/.test(phonePass.badge), 'gem shows PASS', phonePass);
  assert(phonePass.status === '50/50 frames match', 'gem verdict says 50/50 frames match', phonePass);
  assert(phonePass.observed.startsWith('✓ 50/50'), 'gem observed says 50/50', phonePass);
  assert(!phonePass.evidenceOpen && !phonePass.summaryVisible &&
    !phonePass.factsVisible && !phonePass.countersVisible,
    'completed 3D card shows only the verdict and View evidence control', phonePass);
  assert(phonePass.scrollWidth <= phonePass.innerWidth, 'no horizontal overflow after 3D run at 390', phonePass);
  assert(consoleErrors.length === 0, 'no console errors on phone 3D run', consoleErrors);
  assert(externalRequests().length === 0, 'no external requests on phone 3D run', externalRequests());
  await shot('tests-3d-phone-pass.png');

  await evaluate('document.querySelector("[data-test=\\"model-spin\\"] [data-evidence-toggle]").click()');
  await evaluate('document.querySelector("[data-test=\\"model-spin\\"] [data-evidence]").scrollIntoView({ block: "start" })');
  await sleep(150);
  const evidenceOpen = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="model-spin"]');
    const d = c.querySelector('[data-evidence]');
    const vis = el => el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    return { open: d.open, focus: document.activeElement.tagName + ':' + document.activeElement.textContent.trim(),
      summaryVisible: vis(c.querySelector('[data-evidence] summary')),
      factsVisible: vis(c.querySelector('.test-facts')),
      countersVisible: vis(c.querySelector('[data-counters]')),
      observed: c.querySelector('[data-observed]').textContent.trim(),
      ms: c.querySelector('[data-ms]').textContent,
      text: d.querySelector('[data-detail]').textContent };
  })()`);
  results.evidence = evidenceOpen;
  assert(evidenceOpen.open, 'evidence opens from the result');
  assert(evidenceOpen.summaryVisible && evidenceOpen.factsVisible && evidenceOpen.countersVisible,
    'opened evidence reveals the summary, facts and counters', evidenceOpen);
  assert(evidenceOpen.observed.startsWith('✓ 50/50') && /ms/.test(evidenceOpen.ms),
    'opened evidence shows the completed run values', evidenceOpen);
  assert(evidenceOpen.text.indexOf('—') < 0, 'opened evidence carries the run provenance', evidenceOpen);
  assert(/wall time.*50-frame verification/i.test(evidenceOpen.text), 'evidence names host wall-time scope', evidenceOpen.text.slice(0, 300));
  assert(/Simulated device cycles/i.test(evidenceOpen.text), 'evidence names simulated cycles', evidenceOpen.text.slice(0, 300));
  await shot('tests-evidence-phone.png');
  await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  const afterEsc = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="model-spin"]');
    const d = c.querySelector('[data-evidence]');
    const vis = el => el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    return {
      open: d.open,
      summaryVisible: vis(c.querySelector('[data-evidence] summary')),
      factsVisible: vis(c.querySelector('.test-facts')),
      countersVisible: vis(c.querySelector('[data-counters]')),
      focus: document.activeElement.tagName + ':' + document.activeElement.textContent.trim()
    };
  })()`);
  results.afterEsc = afterEsc;
  assert(!afterEsc.open, 'Escape closes evidence');
  assert(!afterEsc.summaryVisible && !afterEsc.factsVisible && !afterEsc.countersVisible,
    'closing evidence hides the summary, facts and counters again', afterEsc);
  assert(/^BUTTON:View evidence/.test(afterEsc.focus),
    'Escape returns focus to the evidence toggle when the summary is hidden', afterEsc);

  /* ── Portrait and landscape Tests/3D screenshots ────────────────────── */
  for (const vp of [
    { name: 'portrait', w: 834, h: 1194 },
    { name: 'landscape', w: 1194, h: 834 }
  ]) {
    await setViewport(vp.w, vp.h);
    await navigate('/?panel=tests&model=gem&static=1');
    await waitFor('(() => { const c = document.querySelector(".test-card[data-test=\\"model-spin\\"]"); return c && !c.hidden; })()');
    await evaluate('document.querySelector("[data-test=\\"model-spin\\"] [data-run]").click()');
    await waitFor('document.querySelector("[data-test=\\"model-spin\\"] [data-spin-status]").textContent.includes("50/50 frames match")');
    await shot('tests-3d-' + vp.name + '.png');
    const m = await evaluate(`(() => ({ innerWidth: window.innerWidth, scrollWidth: document.documentElement.scrollWidth }))()`);
    assert(m.scrollWidth <= m.innerWidth, 'no horizontal overflow on ' + vp.name, m);
    assert(consoleErrors.length === 0, 'no console errors on ' + vp.name, consoleErrors);
    assert(externalRequests().length === 0, 'no external requests on ' + vp.name, externalRequests());
  }

  /* ── Model switching, reference, checkers, run all at landscape ─────── */
  await setViewport(1194, 834);
  await navigate('/?panel=tests&model=gem&static=1');
  await waitFor('(() => { const c = document.querySelector(".test-card[data-test=\\"model-spin\\"]"); return c && !c.hidden; })()');
  await evaluate('document.querySelector("[data-test=\\"model-spin\\"] [data-run]").click()');
  await waitFor('document.querySelector("[data-test=\\"model-spin\\"] [data-spin-status]").textContent.includes("50/50 frames match")');
  const playback = await evaluate(`(async () => {
    const c = document.querySelector('.test-card[data-test="model-spin"]');
    const play = c.querySelector('[data-play]');
    const before = c.querySelector('[data-frame]').textContent;
    play.click();
    await new Promise(r => setTimeout(r, 350));
    const during = c.querySelector('[data-frame]').textContent;
    play.click();
    const toggle = c.querySelector('[data-golden-toggle]');
    toggle.checked = true;
    toggle.dispatchEvent(new Event('change', { bubbles: true }));
    const wrap = c.querySelector('[data-golden-wrap]');
    const src = c.querySelector('[data-golden]').getAttribute('src');
    const goldenVisible = !wrap.hidden;
    toggle.checked = false;
    toggle.dispatchEvent(new Event('change', { bubbles: true }));
    return { before, during, playLabel: play.textContent, goldenVisible, src,
      goldenHidden: wrap.hidden };
  })()`, true);
  results.playback = playback;
  assert(playback.before !== playback.during, 'Play advances the frame', playback);
  assert(playback.playLabel === 'Play', 'second Play click pauses playback', playback);
  assert(playback.goldenVisible && /\.png$/.test(playback.src), 'Golden PNG toggle shows the golden frame', playback);
  assert(playback.goldenHidden, 'Golden PNG toggle hides again', playback);

  await evaluate('document.querySelector("[data-test=\\"model-spin\\"] [data-evidence-toggle]").click()');
  await evaluate('document.querySelector("[data-test=\\"model-spin\\"] [data-run]").click()');
  const newRunEvidence = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="model-spin"]');
    const vis = el => el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    return {
      open: c.querySelector('[data-evidence]').open,
      summaryVisible: vis(c.querySelector('[data-evidence] summary')),
      factsVisible: vis(c.querySelector('.test-facts'))
    };
  })()`);
  results.newRunEvidence = newRunEvidence;
  assert(!newRunEvidence.open && !newRunEvidence.summaryVisible && !newRunEvidence.factsVisible,
    'starting a new run leaves evidence closed', newRunEvidence);
  await waitFor('document.querySelector("[data-test=\\"model-spin\\"] [data-spin-status]").textContent.includes("50/50 frames match")');

  await evaluate('document.querySelector("[data-test=\\"model-spin\\"] [data-evidence-toggle]").click()');
  await evaluate('document.querySelector("[data-model=\\"npu\\"]").click()');
  const npuReset = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="model-spin"]');
    const vis = el => el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    return {
      badge: c.querySelector('[data-badge]').textContent,
      status: c.querySelector('[data-spin-status]').textContent,
      observed: c.querySelector('[data-observed]').textContent.trim(),
      ngpuName: c.querySelector('[data-model-name]').textContent,
      evidenceOpen: c.querySelector('[data-evidence]').open,
      factsVisible: vis(c.querySelector('.test-facts')),
      instruments: document.getElementById('instrLive').textContent,
      foot: document.getElementById('instrFoot').textContent
    };
  })()`);
  results.npuReset = npuReset;
  assert(npuReset.ngpuName === 'NPU board', 'model switch selects NPU board', npuReset);
  assert(npuReset.badge === 'Not run', 'model switch clears the previous PASS badge', npuReset);
  assert(!/PASS/.test(npuReset.status), 'model switch clears the verdict', npuReset);
  assert(npuReset.observed === '—', 'model switch clears observed evidence', npuReset);
  assert(!npuReset.evidenceOpen && !npuReset.factsVisible,
    'model switch leaves evidence closed', npuReset);
  assert(npuReset.instruments === 'Prior run', 'instruments label the prior run after a model switch', npuReset);
  assert(/Not the current selection/.test(npuReset.foot), 'prior-run measurement source is explicit', npuReset);

  await evaluate('document.querySelector("[data-workload=\\"reference\\"]").click()');
  await waitFor('(() => { const c = document.querySelector(".test-card[data-test=\\"reference\\"]"); return c && !c.hidden; })()');
  await evaluate('document.querySelector("[data-test=\\"reference\\"] [data-run]").click()');
  await waitFor('document.querySelector("[data-test=\\"reference\\"] [data-verdict-title]").textContent.includes("Single frame matches")');
  const refClosed = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="reference"]');
    const vis = el => el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    return {
      open: c.querySelector('[data-evidence]').open,
      factsVisible: vis(c.querySelector('.test-facts')),
      countersVisible: vis(c.querySelector('[data-counters]'))
    };
  })()`);
  results.referenceClosed = refClosed;
  assert(!refClosed.open && !refClosed.factsVisible && !refClosed.countersVisible,
    'completed Reference keeps facts and counters inside closed evidence', refClosed);
  const ref = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="reference"]');
    c.querySelector('[data-evidence-toggle]').click();
    const vis = el => el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    return {
      verdict: c.querySelector('[data-verdict-title]').textContent,
      observed: c.querySelector('[data-observed]').textContent.trim(),
      ms: c.querySelector('[data-ms]').textContent,
      factsVisible: vis(c.querySelector('.test-facts')),
      countersVisible: vis(c.querySelector('[data-counters]')),
      detail: c.querySelector('[data-detail]').textContent,
      badge: c.querySelector('[data-badge]').textContent
    };
  })()`);
  results.reference = ref;
  assert(/Single frame matches/.test(ref.verdict), 'reference shows a single-frame result', ref);
  assert(ref.observed.startsWith('✓ 0x09bf7db223e17525'), 'reference observed hash is the pinned hash', ref);
  assert(ref.factsVisible && ref.countersVisible && /ms/.test(ref.ms),
    'Reference evidence reveals its facts and counters on open', ref);
  assert(/Host wall time.*1 frame/i.test(ref.detail), 'reference evidence scopes host wall time to one frame', ref.detail.slice(0, 200));

  await evaluate('document.querySelector("[data-workload=\\"checkers\\"]").click()');
  await waitFor('(() => { const c = document.querySelector(".test-card[data-test=\\"checkers\\"]"); return c && !c.hidden; })()');
  const cap = await evaluate('document.querySelector(".test-card[data-test=\\"checkers\\"] .preview-cap").textContent');
  results.checkersCap = cap;
  assert(/three full 1280 × 720 frames are hashed/i.test(cap), 'Checkers crop explanation is visible with preview', cap);
  await evaluate('document.querySelector("[data-test=\\"checkers\\"] [data-run]").click()');
  await waitFor('document.querySelector("[data-test=\\"checkers\\"] [data-verdict-title]").textContent.includes("3/3 full frames match")');
  const checkersClosed = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="checkers"]');
    const vis = el => el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    return {
      open: c.querySelector('[data-evidence]').open,
      factsVisible: vis(c.querySelector('.test-facts')),
      countersVisible: vis(c.querySelector('[data-counters]'))
    };
  })()`);
  results.checkersClosed = checkersClosed;
  assert(!checkersClosed.open && !checkersClosed.factsVisible && !checkersClosed.countersVisible,
    'completed Checkers keeps facts and counters inside closed evidence', checkersClosed);
  const checkers = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="checkers"]');
    if (!c.querySelector('[data-evidence]').open) c.querySelector('[data-evidence-toggle]').click();
    const vis = el => el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    return {
      verdict: c.querySelector('[data-verdict-title]').textContent,
      observed: c.querySelector('[data-observed]').textContent.trim(),
      ms: c.querySelector('[data-ms]').textContent,
      factsVisible: vis(c.querySelector('.test-facts')),
      countersVisible: vis(c.querySelector('[data-counters]')),
      detail: c.querySelector('[data-detail]').textContent,
      badge: c.querySelector('[data-badge]').textContent
    };
  })()`);
  results.checkers = checkers;
  assert(checkers.badge.includes('PASS'), 'Checkers shows PASS', checkers);
  assert(checkers.factsVisible && checkers.countersVisible && /ms/.test(checkers.ms),
    'Checkers evidence reveals its facts and counters on open', checkers);
  assert(/full 1280×720 frame/i.test(checkers.detail), 'Checkers evidence states full-frame hashing', checkers.detail.slice(0, 400));
  assert((checkers.observed.match(/[0-9a-f]{64}/g) || []).length === 3, 'Checkers evidence carries three full hashes', checkers);

  /* ── Snapshot & resume drill ───────────────────────────────────────── */
  await evaluate('document.querySelector("[data-workload=\\"snapshot\\"]").click()');
  await waitFor('(() => { const c = document.querySelector(".test-card[data-test=\\"snapshot\\"]"); return c && !c.hidden; })()');
  const snapshotCap = await evaluate('document.querySelector(".test-card[data-test=\\"snapshot\\"] .preview-cap").textContent');
  results.snapshotCap = snapshotCap;
  assert(/Begin.*tick 20.*store.*tick 40.*restore.*tick 40/i.test(snapshotCap),
    'Snapshot card explains the begin/store/restore drill', snapshotCap);
  await evaluate('document.querySelector("[data-test=\\"snapshot\\"] [data-run]").click()');
  await waitFor('document.querySelector("[data-test=\\"snapshot\\"] [data-verdict-title]").textContent.includes("Restored continuation matches")');
  const snapshot = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="snapshot"]');
    const vis = el => el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    return {
      badge: c.querySelector('[data-badge]').textContent,
      verdict: c.querySelector('[data-verdict-title]').textContent,
      summaryVisible: vis(c.querySelector('[data-snapshot-summary]')),
      tick: c.querySelector('[data-snapshot-tick]').textContent,
      hashA: c.querySelector('[data-hash-a]').textContent,
      hashB: c.querySelector('[data-hash-b]').textContent,
      expected: c.querySelector('[data-snapshot-expected]').textContent,
      evidenceOpen: c.querySelector('[data-evidence]').open,
      factsVisible: vis(c.querySelector('.test-facts')),
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth
    };
  })()`);
  results.snapshot = snapshot;
  const expectedSnapshot = '0ae34bf74b49ec117c6b40c698e6dc686889c3e3ab17516b92001d60950667a3';
  assert(snapshot.badge.includes('PASS'), 'Snapshot drill shows PASS', snapshot);
  assert(snapshot.verdict === 'Restored continuation matches', 'Snapshot verdict states the continuation matched', snapshot);
  assert(snapshot.summaryVisible && /40/.test(snapshot.tick) && /20/.test(snapshot.tick),
    'Snapshot card shows the tick and saved tick', snapshot);
  assert(snapshot.hashA === expectedSnapshot && snapshot.hashB === expectedSnapshot,
    'Snapshot card shows both pinned continuation hashes', snapshot);
  assert(snapshot.expected === expectedSnapshot, 'Snapshot card shows the pinned expected hash', snapshot);
  assert(!snapshot.evidenceOpen && !snapshot.factsVisible,
    'Snapshot keeps the detailed evidence inside the closed disclosure', snapshot);
  assert(snapshot.scrollWidth <= snapshot.innerWidth, 'Snapshot card has no horizontal overflow', snapshot);
  assert(consoleErrors.length === 0, 'no console errors during the snapshot drill', consoleErrors);
  assert(externalRequests().length === 0, 'no external requests during the snapshot drill', externalRequests());
  await shot('tests-snapshot-landscape.png');

  await evaluate('document.querySelector("[data-test=\\"snapshot\\"] [data-evidence-toggle]").click()');
  const snapshotEvidence = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="snapshot"]');
    return {
      open: c.querySelector('[data-evidence]').open,
      detail: c.querySelector('[data-detail]').textContent,
      savedTick: c.querySelector('[data-saved-tick]').textContent,
      bytes: c.querySelector('[data-snapshot-bytes]').textContent,
      ms: c.querySelector('[data-ms]').textContent
    };
  })()`);
  results.snapshotEvidence = snapshotEvidence;
  assert(snapshotEvidence.open, 'Snapshot evidence opens from the result');
  assert(/Begin/.test(snapshotEvidence.detail) && /Store/.test(snapshotEvidence.detail) &&
    /Restore/.test(snapshotEvidence.detail) && /tick 40/.test(snapshotEvidence.detail),
    'Snapshot evidence carries the operation timeline', snapshotEvidence);
  assert((snapshotEvidence.detail.match(new RegExp(expectedSnapshot, 'g')) || []).length >= 3,
    'Snapshot evidence carries expected and both continuation hashes', snapshotEvidence);
  assert(snapshotEvidence.savedTick === '20' && /bytes/.test(snapshotEvidence.bytes),
    'Snapshot evidence shows saved tick and byte length', snapshotEvidence);
  assert(/ms/.test(snapshotEvidence.ms), 'Snapshot evidence shows host wall time', snapshotEvidence);
  await shot('tests-snapshot-evidence-landscape.png');

  await setViewport(834, 1194);
  await navigate('/?demo=snapshot&static=1');
  await waitFor('document.querySelector("[data-test=\\"snapshot\\"] [data-verdict-title]").textContent.includes("Restored continuation matches")');
  const portraitSnapshot = await evaluate(`(() => ({
    scrollWidth: document.documentElement.scrollWidth,
    innerWidth: window.innerWidth,
    tabs: document.querySelectorAll('.workload-tab').length
  }))()`);
  results.portraitSnapshot = portraitSnapshot;
  assert(portraitSnapshot.tabs === 4, 'portrait tablet shows all four workload tabs', portraitSnapshot);
  assert(portraitSnapshot.scrollWidth <= portraitSnapshot.innerWidth,
    'snapshot card has no horizontal overflow at 834 × 1194', portraitSnapshot);
  await shot('tests-snapshot-portrait.png');

  /* ── Remaining models, frame persistence, repeated clicks ─────────── */
  await setViewport(1194, 834);
  await navigate('/?panel=tests&model=human&static=1');
  await waitFor('(() => { const c = document.querySelector(".test-card[data-test=\\"model-spin\\"]"); return c && !c.hidden; })()');
  await evaluate(`(() => {
    const run = document.querySelector('[data-test="model-spin"] [data-run]');
    run.click();
    return null;
  })()`);
  const duringRun = await evaluate(`(() => ({
    runDisabled: document.querySelector('[data-test="model-spin"] [data-run]').disabled,
    modelDisabled: document.querySelector('[data-model="buddha"]').disabled,
    verdict: document.querySelector('[data-test="model-spin"] [data-verdict-title]').textContent
  }))()`);
  results.duringRun = duringRun;
  assert(duringRun.runDisabled, 'Verify is disabled while a run is in progress', duringRun);
  assert(duringRun.modelDisabled, 'model switching is disabled while a run is in progress', duringRun);
  await waitFor('document.querySelector("[data-test=\\"model-spin\\"] [data-spin-status]").textContent.includes("50/50 frames match")');
  const human = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="model-spin"]');
    return { model: c.querySelector('[data-model-name]').textContent,
      status: c.querySelector('[data-spin-status]').textContent,
      badge: c.querySelector('[data-badge]').textContent };
  })()`);
  results.human = human;
  assert(human.model === 'Human-in-the-Loop' && human.status === '50/50 frames match', 'Human-in-the-Loop verifies 50/50', human);

  await evaluate('document.querySelector("[data-model=\\"buddha\\"]").click()');
  const buddhaReset = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="model-spin"]');
    return { badge: c.querySelector('[data-badge]').textContent,
      observed: c.querySelector('[data-observed]').textContent.trim() };
  })()`);
  assert(buddhaReset.badge === 'Not run' && buddhaReset.observed === '—', 'Buddha selection inherits no prior PASS', buddhaReset);
  await evaluate('document.querySelector("[data-test=\\"model-spin\\"] [data-run]").click()');
  await waitFor('document.querySelector("[data-test=\\"model-spin\\"] [data-spin-status]").textContent.includes("50/50 frames match")');
  const buddha = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="model-spin"]');
    return { model: c.querySelector('[data-model-name]').textContent,
      status: c.querySelector('[data-spin-status]').textContent,
      badge: c.querySelector('[data-badge]').textContent };
  })()`);
  results.buddha = buddha;
  assert(buddha.model === 'Digital Buddha' && buddha.status === '50/50 frames match', 'Digital Buddha verifies 50/50', buddha);

  const framePersist = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="model-spin"]');
    const scrub = c.querySelector('[data-scrub]');
    scrub.value = '17';
    scrub.dispatchEvent(new Event('input', { bubbles: true }));
    const before = c.querySelector('[data-frame]').textContent;
    c.querySelector('[data-evidence-toggle]').click();
    const open = c.querySelector('[data-evidence]').open;
    c.querySelector('[data-evidence-toggle]').click();
    const after = c.querySelector('[data-frame]').textContent;
    return { before, after, open, badge: c.querySelector('[data-badge]').textContent,
      model: c.querySelector('[data-model-name]').textContent };
  })()`);
  results.framePersist = framePersist;
  assert(framePersist.before === '17 / 49' && framePersist.after === '17 / 49', 'selected frame survives evidence open/close', framePersist);
  assert(/PASS/.test(framePersist.badge) && framePersist.model === 'Digital Buddha', 'completed evidence survives evidence open/close', framePersist);

  /* ── Deep links and aliases ─────────────────────────────────────────── */
  await navigate('/?demo=gem&static=1');
  await waitFor('document.querySelector("[data-test=\\"model-spin\\"] [data-spin-status]").textContent.includes("50/50 frames match")');
  const demoGem = await evaluate(`(() => ({ model: document.querySelector('[data-model-name]').textContent,
    screen: [...document.querySelectorAll('.screen')].filter(s => !s.hidden).map(s => s.dataset.screen) }))()`);
  assert(demoGem.model === 'Lodolite gem' && demoGem.screen[0] === 'tests', '?demo=gem alias opens Tests and runs the gem', demoGem);

  await navigate('/?demo=gem-spin&static=1');
  await waitFor('document.querySelector("[data-test=\\"model-spin\\"] [data-spin-status]").textContent.includes("50/50 frames match")');
  assert(await evaluate('document.querySelector("[data-model-name]").textContent') === 'Lodolite gem', '?demo=gem-spin alias selects the gem');

  await navigate('/?demo=model-spin&model=npu&static=1');
  await waitFor('document.querySelector("[data-test=\\"model-spin\\"] [data-spin-status]").textContent.includes("50/50 frames match")');
  const demoNpu = await evaluate(`(() => ({ model: document.querySelector('[data-model-name]').textContent,
    status: document.querySelector('[data-test="model-spin"] [data-spin-status]').textContent,
    badge: document.querySelector('[data-test="model-spin"] [data-badge]').textContent }))()`);
  assert(demoNpu.model === 'NPU board' && demoNpu.status === '50/50 frames match', '?demo=model-spin&model=npu selects and verifies NPU', demoNpu);

  await navigate('/?demo=reference&static=1');
  await waitFor('document.querySelector("[data-test=\\"reference\\"] [data-verdict-title]").textContent.includes("Single frame matches")');
  assert(await evaluate('!document.querySelector("[data-test=\\"reference\\"]").hidden'), '?demo=reference opens and runs the reference card');

  await navigate('/?demo=checkers&static=1');
  await waitFor('document.querySelector("[data-test=\\"checkers\\"] [data-verdict-title]").textContent.includes("3/3 full frames match")');
  assert(await evaluate('!document.querySelector("[data-test=\\"checkers\\"]").hidden'), '?demo=checkers opens and runs the Checkers card');

  await navigate('/?demo=snapshot&static=1');
  await waitFor('document.querySelector("[data-test=\\"snapshot\\"] [data-verdict-title]").textContent.includes("Restored continuation matches")');
  const demoScreen = await evaluate(`(() => ({
    screen: [...document.querySelectorAll('.screen')].filter(s => !s.hidden).map(s => s.dataset.screen),
    active: document.querySelector('[data-workload="snapshot"]').getAttribute('aria-selected'),
    visible: !document.querySelector('[data-test="snapshot"]').hidden,
    badge: document.querySelector('[data-test="snapshot"] [data-badge]').textContent
  }))()`);
  results.demoSnapshot = demoScreen;
  assert(demoScreen.screen[0] === 'tests' && demoScreen.active === 'true' && demoScreen.visible &&
    /PASS/.test(demoScreen.badge), '?demo=snapshot opens Tests and runs the snapshot card', demoScreen);

  /* ── Phone Checkers evidence must not overflow ─────────────────────── */
  await setViewport(390, 844);
  await navigate('/?demo=checkers&static=1');
  await waitFor('document.querySelector("[data-test=\\"checkers\\"] [data-verdict-title]").textContent.includes("3/3 full frames match")');
  const phoneCheckers = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="checkers"]');
    c.querySelector('[data-evidence-toggle]').click();
    return { scrollWidth: document.documentElement.scrollWidth, innerWidth: window.innerWidth,
      detailText: c.querySelector('[data-detail]').textContent };
  })()`);
  results.phoneCheckers = phoneCheckers;
  assert(phoneCheckers.scrollWidth <= phoneCheckers.innerWidth, 'long Checkers hashes do not cause 390 px overflow', phoneCheckers);
  assert((phoneCheckers.detailText.match(/[0-9a-f]{64}/g) || []).length === 6, 'phone evidence contains expected and observed full hashes', phoneCheckers);

  await navigate('/?demo=snapshot&static=1');
  await waitFor('document.querySelector("[data-test=\\"snapshot\\"] [data-verdict-title]").textContent.includes("Restored continuation matches")');
  const phoneSnapshot = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="snapshot"]');
    c.querySelector('[data-evidence-toggle]').click();
    return {
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth,
      tabs: [...document.querySelectorAll('.workload-tab')].map((t) => ({
        width: Math.round(t.getBoundingClientRect().width),
        height: Math.round(t.getBoundingClientRect().height)
      })),
      summaryVisible: c.querySelector('[data-snapshot-summary]').checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }),
      detailText: c.querySelector('[data-detail]').textContent
    };
  })()`);
  results.phoneSnapshot = phoneSnapshot;
  assert(phoneSnapshot.scrollWidth <= phoneSnapshot.innerWidth,
    'Snapshot hashes do not cause 390 px overflow', phoneSnapshot);
  assert(phoneSnapshot.tabs.length === 4 && phoneSnapshot.tabs.every((box) => box.width >= 120),
    'four workload tabs stay legible at 390 px', phoneSnapshot);
  assert(phoneSnapshot.summaryVisible, 'Snapshot summary remains visible after opening evidence on phone', phoneSnapshot);
  assert((phoneSnapshot.detailText.match(/[0-9a-f]{64}/g) || []).length >= 3,
    'phone snapshot evidence carries full hashes', phoneSnapshot);
  await shot('tests-snapshot-evidence-phone.png');

  const touch = await evaluate(`(() => {
    const btn = document.querySelector('.nav-btn');
    const run = document.querySelector('.test-card:not([hidden]) [data-run]');
    return { coarse: matchMedia('(pointer: coarse)').matches,
      navHeight: btn && btn.getBoundingClientRect().height,
      runHeight: run && run.getBoundingClientRect().height };
  })()`);
  results.touch = touch;
  assert(touch.coarse, 'touch/coarse pointer is emulated on the phone viewport', touch);
  assert(touch.navHeight >= 44 && touch.runHeight >= 44, 'primary touch targets are at least 44 px', touch);

  /* ── Run all from Device ───────────────────────────────────────────── */
  await navigate('/?panel=device&static=1');
  await waitFor('(() => { const app = document.getElementById("app"); return app && !app.hidden; })()');
  await evaluate('document.getElementById("runAll").click()');
  await waitFor('document.getElementById("runStatus").textContent.includes("Run all complete")', 60000);
  const runAll = await evaluate(`(() => ({
    status: document.getElementById('runStatus').textContent,
    badges: [...document.querySelectorAll('.test-card')].map(c => ({ id: c.dataset.test, badge: c.querySelector('[data-badge]').textContent }))
  }))()`);
  results.runAll = runAll;
  assert(runAll.badges.length === 4 && runAll.badges.every(b => /PASS/.test(b.badge)), 'Run all completes with all four PASS', runAll);
  assert(consoleErrors.length === 0, 'no console errors during Run all', consoleErrors);
  assert(externalRequests().length === 0, 'no external requests during Run all', externalRequests());

  /* ── Keyboard: tab order and visible focus ─────────────────────────── */
  await navigate('/?panel=tests&static=1');
  await waitFor('(() => { const c = document.querySelector(".test-card[data-test=\\"model-spin\\"]"); return c && !c.hidden; })()');
  await evaluate('document.body.focus()');
  const focusOrder = [];
  for (let i = 0; i < 9; i += 1) {
    await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9 });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9 });
    await sleep(20);
    focusOrder.push(await evaluate(`(() => {
      const el = document.activeElement;
      const s = getComputedStyle(el);
      return { tag: el.tagName, text: (el.textContent || '').trim().slice(0, 40), outline: s.outlineStyle + ' ' + s.outlineWidth, visible: el.matches(':focus-visible') };
    })()`));
  }
  results.focusOrder = focusOrder;
  assert(focusOrder.some(f => f.tag === 'BUTTON' && f.visible && f.outline !== 'none 0px'), 'keyboard focus is visible on controls', focusOrder);
  assert(focusOrder.some(f => /3D Workloads/.test(f.text)), 'keyboard tab order reaches the workload tabs', focusOrder);

  /* ── Reduced motion ────────────────────────────────────────────────── */
  await send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
  await navigate('/?panel=tests&static=1');
  await waitFor('(() => { const c = document.querySelector(".test-card[data-test=\\"model-spin\\"]"); return c && !c.hidden; })()');
  const motion = await evaluate(`(() => ({
    matches: matchMedia('(prefers-reduced-motion: reduce)').matches,
    bootAnimation: getComputedStyle(document.querySelector('.boot-stage')).animationDuration,
    progressTransition: getComputedStyle(document.querySelector('.boot-progress span')).transitionDuration,
    scrollBehavior: getComputedStyle(document.documentElement).scrollBehavior
  }))()`);
  results.reducedMotion = motion;
  assert(motion.matches, 'reduced-motion emulation is active', motion);
  assert(parseFloat(motion.bootAnimation) <= 0.001, 'decorative boot animation is reduced', motion);
  assert(parseFloat(motion.progressTransition) <= 0.001, 'decorative transitions are reduced', motion);
  assert(motion.scrollBehavior === 'auto', 'smooth scrolling is disabled under reduced motion', motion);
  assert(consoleErrors.length === 0, 'no console errors under reduced motion', consoleErrors);
  await send('Emulation.setEmulatedMedia', { features: [] });

  /* ── Quickstart and About ──────────────────────────────────────────── */
  await navigate('/?panel=quickstart&static=1');
  await waitFor('(() => { const e = document.getElementById("qsEmbed"); return e && !e.hidden; })()');
  const qs = await evaluate(`(() => {
    const rows = [...document.querySelectorAll('.read-row')];
    const btn = document.getElementById('readInfoBtn');
    const panel = document.getElementById('readInfoPanel');
    const box = btn.getBoundingClientRect();
    return {
      src: document.getElementById('qsFrame').getAttribute('src'),
      downloadDisabled: document.getElementById('qsDownload').hasAttribute('aria-disabled'),
      sub: document.getElementById('qsSub').textContent,
      readRows: rows.length,
      visibleRows: rows.filter(r => r.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })).length,
      expanded: btn.getAttribute('aria-expanded'),
      buttonLabel: btn.getAttribute('aria-label'),
      buttonWidth: Math.round(box.width),
      buttonHeight: Math.round(box.height),
      coarse: matchMedia('(pointer: coarse)').matches,
      panelHidden: panel.hidden,
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: innerWidth
    };
  })()`);
  results.quickstart = qs;
  assert(/quickstart\.pdf$/.test(qs.src), 'Quickstart embeds the PDF', qs);
  assert(!qs.downloadDisabled, 'Quickstart download is enabled', qs);
  assert(qs.readRows === 4, 'Quickstart keeps the four verdict explanations', qs);
  assert(qs.visibleRows === 0 && qs.panelHidden && qs.expanded === 'false',
    'Quickstart hides the four explanations until the info control is used', qs);
  assert(qs.buttonLabel === 'How to read a result', 'info control has an accessible name', qs);
  assert(!qs.coarse || (qs.buttonWidth >= 44 && qs.buttonHeight >= 44),
    'info control is at least 44 px on coarse pointers', qs);
  assert(qs.scrollWidth <= qs.innerWidth, 'quickstart closed state has no horizontal overflow', qs);

  await evaluate('document.getElementById("readInfoBtn").click()');
  await sleep(120);
  const qsOpen = await evaluate(`(() => {
    const rows = [...document.querySelectorAll('.read-row')];
    const panel = document.getElementById('readInfoPanel');
    return {
      visibleRows: rows.filter(r => r.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })).length,
      hidden: panel.hidden,
      expanded: document.getElementById('readInfoBtn').getAttribute('aria-expanded'),
      role: panel.getAttribute('role'),
      labelledBy: panel.getAttribute('aria-labelledby'),
      focusInside: panel.contains(document.activeElement),
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: innerWidth
    };
  })()`);
  results.quickstartOpen = qsOpen;
  assert(qsOpen.visibleRows === 4, 'info control reveals all four verdict explanations', qsOpen);
  assert(!qsOpen.hidden && qsOpen.expanded === 'true', 'info control reports its expanded state', qsOpen);
  assert(qsOpen.role === 'dialog' && qsOpen.labelledBy === 'readInfoTitle',
    'info panel is a named dialog', qsOpen);
  assert(qsOpen.focusInside, 'opening the info panel moves focus into it', qsOpen);
  assert(qsOpen.scrollWidth <= qsOpen.innerWidth,
    'quickstart open state has no horizontal overflow at 390', qsOpen);
  await shot('quickstart-read-open-phone.png');

  await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await sleep(80);
  const qsEsc = await evaluate(`(() => ({
    hidden: document.getElementById('readInfoPanel').hidden,
    expanded: document.getElementById('readInfoBtn').getAttribute('aria-expanded'),
    focus: document.activeElement.id
  }))()`);
  results.quickstartEsc = qsEsc;
  assert(qsEsc.hidden && qsEsc.expanded === 'false' && qsEsc.focus === 'readInfoBtn',
    'Escape closes the info panel and returns focus to the control', qsEsc);

  await evaluate('document.getElementById("readInfoBtn").click()');
  await sleep(80);
  await evaluate('document.querySelector("[data-read-close]").click()');
  await sleep(80);
  const qsClose = await evaluate(`(() => ({
    hidden: document.getElementById('readInfoPanel').hidden,
    expanded: document.getElementById('readInfoBtn').getAttribute('aria-expanded'),
    focus: document.activeElement.id
  }))()`);
  results.quickstartClose = qsClose;
  assert(qsClose.hidden && qsClose.expanded === 'false' && qsClose.focus === 'readInfoBtn',
    'close button closes the info panel and returns focus to the control', qsClose);

  await evaluate('document.getElementById("readInfoBtn").click()');
  await sleep(80);
  await evaluate('document.body.click()');
  await sleep(80);
  const qsOutside = await evaluate(`(() => {
    const panel = document.getElementById('readInfoPanel');
    return {
      hidden: panel.hidden,
      expanded: document.getElementById('readInfoBtn').getAttribute('aria-expanded'),
      focus: document.activeElement.id,
      focusTag: document.activeElement.tagName,
      focusIsButton: document.activeElement === document.getElementById('readInfoBtn'),
      focusInsidePanel: panel.contains(document.activeElement)
    };
  })()`);
  results.quickstartOutside = qsOutside;
  assert(qsOutside.hidden && qsOutside.expanded === 'false' &&
    !qsOutside.focusIsButton && !qsOutside.focusInsidePanel,
    'outside click closes the info panel without moving focus to the control', qsOutside);

  await evaluate('document.getElementById("readInfoBtn").click()');
  await sleep(80);
  await evaluate('document.querySelector(".nav-btn[data-screen=\\"tests\\"]").click()');
  await sleep(150);
  const qsNav = await evaluate(`(() => {
    const panel = document.getElementById('readInfoPanel');
    return {
      hidden: panel.hidden,
      expanded: document.getElementById('readInfoBtn').getAttribute('aria-expanded'),
      testsVisible: !document.getElementById('screen-tests').hidden,
      focus: document.activeElement.id,
      focusTag: document.activeElement.tagName,
      focusInTests: document.getElementById('screen-tests').contains(document.activeElement),
      focusInQuickstart: document.getElementById('screen-quickstart').contains(document.activeElement)
    };
  })()`);
  results.quickstartNav = qsNav;
  assert(qsNav.hidden && qsNav.expanded === 'false' && qsNav.testsVisible,
    'navigating away closes the info panel', qsNav);
  assert(qsNav.focusInTests && !qsNav.focusInQuickstart,
    'navigating away leaves focus on the destination, not the hidden control', qsNav);

  await evaluate('document.querySelector(".nav-btn[data-screen=\\"quickstart\\"]").click()');
  await sleep(150);
  const qsReturned = await evaluate(`(() => {
    const panel = document.getElementById('readInfoPanel');
    return {
      hidden: panel.hidden,
      expanded: document.getElementById('readInfoBtn').getAttribute('aria-expanded'),
      quickstartVisible: !document.getElementById('screen-quickstart').hidden,
      focusInVisibleQuickstart: document.getElementById('screen-quickstart').contains(document.activeElement)
    };
  })()`);
  results.quickstartReturned = qsReturned;
  assert(qsReturned.quickstartVisible && qsReturned.hidden && qsReturned.expanded === 'false',
    'returning to Quickstart leaves the info panel closed', qsReturned);
  assert(qsReturned.focusInVisibleQuickstart,
    'returning to Quickstart leaves focus on the visible screen', qsReturned);

  await evaluate('document.getElementById("readInfoBtn").focus()');
  await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13, text: '\r', unmodifiedText: '\r' });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13 });
  await sleep(100);
  const qsKeyboard = await evaluate(`(() => {
    const panel = document.getElementById('readInfoPanel');
    return {
      hidden: panel.hidden,
      expanded: document.getElementById('readInfoBtn').getAttribute('aria-expanded'),
      focusInside: panel.contains(document.activeElement)
    };
  })()`);
  results.quickstartKeyboard = qsKeyboard;
  assert(!qsKeyboard.hidden && qsKeyboard.expanded === 'true' && qsKeyboard.focusInside,
    'the info panel opens from the keyboard and moves focus inside', qsKeyboard);
  await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await sleep(80);
  const qsKeyboardEsc = await evaluate(`(() => ({
    hidden: document.getElementById('readInfoPanel').hidden,
    expanded: document.getElementById('readInfoBtn').getAttribute('aria-expanded'),
    focus: document.activeElement.id
  }))()`);
  results.quickstartKeyboardEsc = qsKeyboardEsc;
  assert(qsKeyboardEsc.hidden && qsKeyboardEsc.expanded === 'false' && qsKeyboardEsc.focus === 'readInfoBtn',
    'keyboard Escape returns focus to the info control', qsKeyboardEsc);

  assert(externalRequests().length === 0, 'no external requests on Quickstart', externalRequests());

  await navigate('/?panel=about&static=1');
  await waitFor('(() => { const app = document.getElementById("app"); return app && !app.hidden; })()');
  const about = await evaluate(`(() => ({
    ui: document.getElementById('aboutUi').textContent,
    build: document.getElementById('aboutBuild').textContent,
    abi: document.getElementById('aboutAbi').textContent,
    sha: document.getElementById('aboutSha').textContent,
    links: [...document.querySelectorAll('#screen-about a')].map(a => a.href)
  }))()`);
  results.about = about;
  assert(/0\.1\.0/.test(about.ui), 'About shows UI version 0.1.0', about);
  assert(/^v1/.test(about.abi), 'About shows ABI v1', about);
  assert(about.sha.length === 64, 'About shows the full wasm SHA-256', about);
  assert(externalRequests().length === 0, 'no external requests on About', externalRequests());

  /* ── Negative: blocked manifest and blocked wasm ───────────────────── */
  await setViewport(390, 844);
  await send('Network.setBlockedURLs', { urls: ['*web/manifest.json*'] });
  await navigate('/?static=1');
  await waitFor('(() => { const r = document.getElementById("recovery"); return r && !r.hidden; })()');
  const recManifest = await evaluate(`(() => ({
    check: document.getElementById('rcCheck').textContent,
    code: document.getElementById('rcCode').textContent,
    expected: document.getElementById('rcExpected').textContent,
    observed: document.getElementById('rcObserved').textContent,
    hint: document.getElementById('rcHint').textContent,
    appHidden: document.getElementById('app').hidden
  }))()`);
  results.recoveryManifest = recManifest;
  assert(recManifest.check === 'Fetch manifest', 'blocked manifest names the failed check', recManifest);
  assert(/MANIFEST/.test(recManifest.code), 'blocked manifest exposes a diagnostic code', recManifest);
  assert(recManifest.expected.includes('HTTP 200'), 'blocked manifest states expected value', recManifest);
  assert(recManifest.hint.includes('web/manifest.json'), 'blocked manifest offers a recovery action', recManifest);
  assert(recManifest.appHidden, 'blocked manifest does not reveal the panel', recManifest);
  await shot('recovery-phone.png');

  await send('Network.setBlockedURLs', { urls: ['*web/lodolite_gpu_web.wasm*'] });
  await navigate('/?static=1');
  await waitFor('(() => { const r = document.getElementById("recovery"); return r && !r.hidden; })()');
  const recWasm = await evaluate(`(() => ({
    check: document.getElementById('rcCheck').textContent,
    code: document.getElementById('rcCode').textContent,
    expected: document.getElementById('rcExpected').textContent,
    observed: document.getElementById('rcObserved').textContent,
    hint: document.getElementById('rcHint').textContent
  }))()`);
  results.recoveryWasm = recWasm;
  assert(recWasm.check === 'Instantiate wasm', 'blocked wasm names the failed check', recWasm);
  assert(/WASM/.test(recWasm.code), 'blocked wasm exposes a diagnostic code', recWasm);
  assert(recWasm.hint.includes('lodolite_gpu_web.wasm'), 'blocked wasm offers a recovery action', recWasm);
  await send('Network.setBlockedURLs', { urls: [] });

  /* ── Negative: capability contract through intercepted manifest ────── */
  await setViewport(390, 844);
  async function bootWithManifest(mutate) {
    manifestOverride = manifestText(mutate);
    try {
      await navigate('/?static=1');
      await waitFor('(() => { const r = document.getElementById("recovery"); return r && !r.hidden; })()');
      return await evaluate(`(() => ({
        check: document.getElementById('rcCheck').textContent,
        code: document.getElementById('rcCode').textContent,
        expected: document.getElementById('rcExpected').textContent,
        observed: document.getElementById('rcObserved').textContent,
        hint: document.getElementById('rcHint').textContent,
        detail: document.getElementById('rcDetail').textContent,
        appHidden: document.getElementById('app').hidden,
        consoleErrors: ${JSON.stringify(consoleErrors)},
        externalRequests: ${JSON.stringify(externalRequests())}
      }))()`);
    } finally {
      manifestOverride = null;
    }
  }

  const capMismatch = await bootWithManifest((m) => { m.capabilities.checkers = false; });
  results.capabilityMismatch = capMismatch;
  const mismatchText = capMismatch.expected + ' ' + capMismatch.observed + ' ' + capMismatch.detail;
  assert(capMismatch.code === 'CAPABILITY_MISMATCH', 'declared test with capability false refuses boot: CAPABILITY_MISMATCH', capMismatch);
  assert(capMismatch.check === 'Capability contract', 'capability mismatch names the capability check', capMismatch);
  assert(/checkers/.test(mismatchText) && /checkers/.test(capMismatch.detail),
    'capability mismatch names the test and the flag', capMismatch);
  assert(capMismatch.appHidden, 'capability mismatch does not reveal the panel', capMismatch);
  assert(capMismatch.hint.includes('capability'), 'capability mismatch offers a recovery hint', capMismatch);
  assert(capMismatch.consoleErrors.length === 0, 'capability mismatch adds no console errors', capMismatch);
  assert(capMismatch.externalRequests.length === 0, 'capability mismatch makes no external requests', capMismatch);

  const capInvalid = await bootWithManifest((m) => { m.capabilities.checkers = 'yes'; });
  results.capabilityInvalid = capInvalid;
  assert(capInvalid.code === 'CAPABILITY_INVALID', 'non-boolean known flag refuses boot: CAPABILITY_INVALID', capInvalid);
  assert(/checkers/.test(capInvalid.observed) && /yes/.test(capInvalid.observed),
    'capability invalid names the offending flag and value', capInvalid);
  assert(capInvalid.appHidden, 'capability invalid does not reveal the panel', capInvalid);
  assert(capInvalid.consoleErrors.length === 0, 'capability invalid adds no console errors', capInvalid);

  for (const flag of ['compute', 'glsl']) {
    const unsupported = await bootWithManifest((m) => { m.capabilities[flag] = true; });
    results['capabilityUnsupported_' + flag] = unsupported;
    assert(unsupported.code === 'CAPABILITY_UNSUPPORTED',
      'true capability with no handler refuses boot: ' + flag, unsupported);
    assert(new RegExp(flag).test(unsupported.expected + ' ' + unsupported.observed + ' ' + unsupported.detail),
      'unsupported capability names the flag: ' + flag, unsupported);
    assert(unsupported.appHidden, 'unsupported capability does not reveal the panel: ' + flag, unsupported);
    assert(unsupported.hint.includes('false'), 'unsupported capability offers a recovery hint: ' + flag, unsupported);
    assert(unsupported.consoleErrors.length === 0, 'unsupported capability adds no console errors: ' + flag, unsupported);
  }

  /* ── Negative: snapshot mismatch display ───────────────────────────── */
  manifestOverride = manifestText((m) => {
    const test = (m.tests || []).find((entry) => entry.id === 'snapshot');
    if (test) test.expected = '0'.repeat(64);
  });
  await setViewport(390, 844);
  await navigate('/?demo=snapshot&static=1');
  await waitFor('document.querySelector("[data-test=\\"snapshot\\"] [data-verdict-title]").textContent.includes("Restore continuation mismatch")');
  const snapshotMismatch = await evaluate(`(() => {
    const c = document.querySelector('.test-card[data-test="snapshot"]');
    return {
      badge: c.querySelector('[data-badge]').textContent,
      verdict: c.querySelector('[data-verdict-title]').textContent,
      evidenceLabel: c.querySelector('[data-evidence-toggle]').textContent,
      observed: c.querySelector('[data-observed]').textContent,
      summaryVisible: c.querySelector('[data-snapshot-summary]').checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }),
      scrollWidth: document.documentElement.scrollWidth,
      innerWidth: window.innerWidth
    };
  })()`);
  results.snapshotMismatch = snapshotMismatch;
  manifestOverride = null;
  assert(/FAIL/.test(snapshotMismatch.badge), 'Snapshot mismatch shows a FAIL badge', snapshotMismatch);
  assert(snapshotMismatch.verdict === 'Restore continuation mismatch',
    'Snapshot mismatch names the continuation failure', snapshotMismatch);
  assert(/Inspect mismatch evidence/.test(snapshotMismatch.evidenceLabel),
    'Snapshot mismatch offers mismatch evidence', snapshotMismatch);
  assert(/✗/.test(snapshotMismatch.observed) && snapshotMismatch.summaryVisible,
    'Snapshot mismatch keeps both observed hashes visible', snapshotMismatch);
  assert(snapshotMismatch.scrollWidth <= snapshotMismatch.innerWidth,
    'snapshot mismatch display has no 390 px overflow', snapshotMismatch);
  await shot('tests-snapshot-mismatch-phone.png');

  /* ── Unmodified manifest still boots with every card and model ─────── */
  await navigate('/?panel=tests&static=1');
  await waitFor('(() => { const app = document.getElementById("app"); return app && !app.hidden; })()');
  const normalContract = await evaluate(`(() => ({
    cards: [...document.querySelectorAll('.test-card')].map(c => c.dataset.test),
    models: [...document.querySelectorAll('[data-model]')].map(b => b.dataset.model),
    screen: [...document.querySelectorAll('.screen')].filter(s => !s.hidden).map(s => s.dataset.screen)
  }))()`);
  results.normalContract = normalContract;
  assert(normalContract.cards.length === 4 &&
    ['model-spin', 'reference', 'checkers', 'snapshot'].every((id) => normalContract.cards.includes(id)),
    'unmodified manifest shows all four test cards', normalContract);
  assert(normalContract.models.length === 4 &&
    ['gem', 'npu', 'human', 'buddha'].every((id) => normalContract.models.includes(id)),
    'unmodified manifest shows all four models', normalContract);
  assert(consoleErrors.length === 0, 'unmodified manifest boots with no console errors', consoleErrors);
  assert(externalRequests().length === 0, 'unmodified manifest makes no external requests', externalRequests());

  /* ── Recovery after unblocking ─────────────────────────────────────── */
  await navigate('/?panel=device&static=1');
  await waitFor('(() => { const app = document.getElementById("app"); return app && !app.hidden; })()');
  assert(consoleErrors.length === 0, 'normal boot after unblocking has no console errors', consoleErrors);
  assert(externalRequests().length === 0, 'normal boot after unblocking has no external requests', externalRequests());

  writeFileSync(OUT + '/results.json', JSON.stringify(results, null, 2));
  console.log('\nALL CHECKS PASSED');
}

let exitCode = 0;
try {
  await run();
} catch (err) {
  failed += 1;
  if (err && err.name === 'AssertionFailure') {
    console.error('FAIL: ' + err.message + (err.extra === undefined ? '' : ': ' + JSON.stringify(err.extra)));
  } else {
    console.error('FAIL: ' + (err && err.stack ? err.stack : String(err)));
  }
  exitCode = 1;
} finally {
  try { ws.close(); } catch (_) { /* already closed */ }
}
console.log(`\n${exitCode === 0 ? 'PASS' : 'FAIL'}: ${passed} passed, ${failed} failed, ${passed + failed} assertions`);
console.log(`screenshots and results.json: ${OUT}`);
process.exitCode = exitCode;
