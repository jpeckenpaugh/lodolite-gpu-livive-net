#!/usr/bin/env node
// Measure the committed panel wasm in headless Chrome over the DevTools
// Protocol. Driven by tools/perf-baseline/run.sh, which starts a local HTTP
// server and Chrome and passes CDP_PORT/BASE.
//
// The page is the committed panel, instantiating the same committed wasm. The
// measurement calls are the same exports the panel calls for Reference,
// Checkers and "Verify 50". Host time is Chromium performance.now on this one
// machine. Stats counters are deterministic device values.
//
// Measurements are split into separate CDP evaluations so a stall names the
// stage instead of hiding inside one long promise.

import { readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';

const CDP_PORT = process.env.CDP_PORT;
const BASE = process.env.BASE;
if (!CDP_PORT || !BASE) {
  console.error('FAIL: CDP_PORT and BASE are required; run tools/perf-baseline/run.sh');
  process.exit(2);
}
const log = (message) => console.error(`browser-bench: ${message}`);

function arg(name, fallback = null) {
  const index = process.argv.indexOf(name);
  return index >= 0 ? process.argv[index + 1] : fallback;
}

const ROOT = resolve(arg('--root', process.cwd()));
const OUT = resolve(arg('--out', 'browser-baseline.json'));
const MANIFEST = JSON.parse(readFileSync(resolve(ROOT, 'web/manifest.json'), 'utf8'));
const REFERENCE_WARMUPS = Number(arg('--reference-warmups', '3'));
const REFERENCE_SAMPLES = Number(arg('--reference-samples', '10'));
const CHECKERS_WARMUPS = Number(arg('--checkers-warmups', '2'));
const CHECKERS_SAMPLES = Number(arg('--checkers-samples', '5'));
const SPIN_WARMUPS = Number(arg('--spin-warmups', '1'));
const SPIN_SAMPLES = Number(arg('--spin-samples', '5'));

const spinTest = MANIFEST.tests.find((test) => test.id === 'model-spin');
const checkersTest = MANIFEST.tests.find((test) => test.id === 'checkers');
const referenceTest = MANIFEST.tests.find((test) => test.id === 'reference');

const spinModels = spinTest.models.map((model, index) => {
  const fixture = JSON.parse(readFileSync(resolve(ROOT, model.fixture), 'utf8'));
  return {
    id: model.id,
    label: model.label,
    index,
    expectedSequence: model.expectedSequence,
    expectedFrameHashes: fixture.frames.map((item) => item.raw_sha256)
  };
});

log('fetching page target');
const list = await (await fetch(`http://127.0.0.1:${CDP_PORT}/json/list`)).json();
const page = list.find((target) => target.type === 'page');
if (!page) throw new Error('no page target');
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });

let nextId = 1;
const waiting = new Map();
ws.onmessage = (event) => {
  const message = JSON.parse(event.data);
  if (message.id && waiting.has(message.id)) {
    const pending = waiting.get(message.id);
    waiting.delete(message.id);
    clearTimeout(pending.timer);
    if (message.error) pending.rej(new Error(JSON.stringify(message.error)));
    else pending.res(message.result);
  }
};
const send = (method, params = {}, timeout = 120000) => new Promise((res, rej) => {
  const id = nextId++;
  const timer = setTimeout(() => {
    waiting.delete(id);
    rej(new Error(`CDP ${method} did not answer within ${timeout} ms`));
  }, timeout);
  waiting.set(id, { res, rej, timer });
  ws.send(JSON.stringify({ id, method, params }));
});
const evaluate = async (expression, timeout = 120000) => {
  const result = await send('Runtime.evaluate', {
    expression,
    awaitPromise: true,
    returnByValue: true,
    timeout
  }, timeout + 5000);
  if (result.exceptionDetails) {
    throw new Error('page evaluation failed: ' + JSON.stringify(result.exceptionDetails));
  }
  return result.result.value;
};

log('enabling domains');
await send('Page.enable');
await send('Runtime.enable');
log(`navigating to ${BASE}/`);
await send('Page.navigate', { url: `${BASE}/` });

const deadline = Date.now() + 30000;
while (Date.now() < deadline) {
  const state = await send('Runtime.evaluate', {
    expression: 'document.readyState',
    returnByValue: true
  });
  if (state.result && state.result.value === 'complete') break;
  await new Promise((resolve) => setTimeout(resolve, 100));
}
// Let the panel finish its own boot (instantiate + reference) so it is idle
// before the measured wasm instance runs.
const bootDeadline = Date.now() + 20000;
while (Date.now() < bootDeadline) {
  const state = await send('Runtime.evaluate', {
    expression: '(() => { const app = document.getElementById("app"); return !!(app && !app.hidden); })()',
    returnByValue: true
  });
  if (state.result && state.result.value === true) break;
  await new Promise((resolve) => setTimeout(resolve, 100));
}

log('instantiating the committed wasm');
const setup = await evaluate(`(async () => {
  const bytes = await (await fetch('/web/lodolite_gpu_web.wasm')).arrayBuffer();
  const { instance } = await WebAssembly.instantiate(bytes, {});
  const ex = instance.exports;
  const memory = ex.memory;
  function readStats() {
    const ptr = ex.gpu_stats_ptr() >>> 0;
    const len = Math.min(ex.gpu_stats_len() >>> 0, 8);
    const raw = Array.prototype.slice.call(new Float64Array(memory.buffer, ptr, len));
    while (raw.length < 8) raw.push(0);
    return raw;
  }
  function readHash() {
    const ptr = ex.gpu_hash_ptr() >>> 0;
    const len = ex.gpu_hash_len() >>> 0;
    return new TextDecoder().decode(new Uint8Array(memory.buffer, ptr, len));
  }
  function summary(values) {
    const sorted = values.slice().sort((a, b) => a - b);
    return {
      samples: values,
      min: Math.min.apply(null, values),
      median: sorted[Math.floor(sorted.length / 2)],
      max: Math.max.apply(null, values)
    };
  }
  function counters(totals, parity) {
    return {
      draws: totals[0], instances: totals[1], vertices: totals[2],
      fragments: totals[3], textureSamples: totals[4],
      bytesWritten: totals[5], cycles: totals[6], parity: parity ? 1 : 0
    };
  }
  window.__perf = { ex, readStats, readHash, summary, counters };
  return { abi: ex.gpu_abi_version(), models: ex.gpu_spin_models(), frames: ex.gpu_spin_frames() };
})()`);

log('measuring Reference');
const reference = await evaluate(`(() => {
  const p = window.__perf;
  const config = ${JSON.stringify({
    warmups: REFERENCE_WARMUPS,
    samples: REFERENCE_SAMPLES,
    expected: referenceTest.expected
  })};
  const samples = [];
  const counters = [];
  let hash = '';
  let parity = true;
  for (let i = 0; i < config.warmups + config.samples; i += 1) {
    const started = performance.now();
    const rc = p.ex.gpu_run_reference();
    const ms = performance.now() - started;
    if (rc !== 0) throw new Error('gpu_run_reference returned ' + rc);
    const stats = p.readStats();
    hash = p.readHash();
    parity = parity && stats[7] >= 0.5;
    if (i >= config.warmups) {
      samples.push(ms);
      counters.push(p.counters(stats, stats[7] >= 0.5));
    }
  }
  for (const item of counters.slice(1)) {
    if (JSON.stringify(item) !== JSON.stringify(counters[0])) {
      throw new Error('reference counters changed between samples');
    }
  }
  if (hash !== config.expected) throw new Error('reference hash ' + hash + ' != ' + config.expected);
  return { samples_ms: p.summary(samples), counters: counters[0], hash, expected_hash: config.expected, parity_all: parity };
})()`);

log('measuring Checkers (frames 0, 1, 2)');
const checkers = await evaluate(`(() => {
  const p = window.__perf;
  const config = ${JSON.stringify({
    warmups: CHECKERS_WARMUPS,
    samples: CHECKERS_SAMPLES,
    expected: checkersTest.expected
  })};
  const samples = [];
  const perFrame = [];
  const counters = [];
  let hashes = [];
  let parity = true;
  for (let i = 0; i < config.warmups + config.samples; i += 1) {
    const totals = [0, 0, 0, 0, 0, 0, 0];
    const runHashes = [];
    const runPerFrame = [];
    const startedAll = performance.now();
    let runParity = true;
    for (const frame of [0, 1, 2]) {
      const started = performance.now();
      const rc = p.ex.gpu_run_checkers(frame);
      const ms = performance.now() - started;
      if (rc !== 0) throw new Error('gpu_run_checkers(' + frame + ') returned ' + rc);
      const stats = p.readStats();
      for (let k = 0; k < 7; k += 1) totals[k] += stats[k];
      runParity = runParity && stats[7] >= 0.5;
      runHashes.push(p.readHash());
      runPerFrame.push({ frame, ms });
    }
    const total = performance.now() - startedAll;
    if (i >= config.warmups) {
      samples.push(total);
      perFrame.push(runPerFrame);
      counters.push(p.counters(totals, runParity));
      hashes = runHashes;
      parity = parity && runParity;
    }
  }
  for (const item of counters.slice(1)) {
    if (JSON.stringify(item) !== JSON.stringify(counters[0])) {
      throw new Error('checkers counters changed between samples');
    }
  }
  if (JSON.stringify(hashes) !== JSON.stringify(config.expected)) {
    throw new Error('checkers hashes do not match the manifest');
  }
  return {
    samples_ms: p.summary(samples), per_frame_ms: perFrame, counters: counters[0],
    hashes, expected_hashes: config.expected, parity_all: parity
  };
})()`);

const spin = {};
for (const model of spinModels) {
  log(`measuring ${model.id} spin (50 frames)`);
  const measured = await evaluate(`(() => {
    const p = window.__perf;
    const config = ${JSON.stringify({
      index: model.index,
      warmups: SPIN_WARMUPS,
      samples: SPIN_SAMPLES,
      expected: model.expectedFrameHashes
    })};
    const samples = [];
    const counters = [];
    let hashes = [];
    let hashesMatch = true;
    let parity = true;
    for (let i = 0; i < config.warmups + config.samples; i += 1) {
      const totals = [0, 0, 0, 0, 0, 0, 0];
      const runHashes = [];
      const startedAll = performance.now();
      let runParity = true;
      for (let frame = 0; frame < 50; frame += 1) {
        const rc = p.ex.gpu_run_spin(config.index, frame);
        if (rc !== 0) throw new Error('gpu_run_spin(' + config.index + ',' + frame + ') returned ' + rc);
        const stats = p.readStats();
        for (let k = 0; k < 7; k += 1) totals[k] += stats[k];
        runParity = runParity && stats[7] >= 0.5;
        runHashes.push(p.readHash());
      }
      const total = performance.now() - startedAll;
      if (i >= config.warmups) {
        samples.push(total);
        counters.push(p.counters(totals, runParity));
        hashes = runHashes;
        parity = parity && runParity;
        hashesMatch = hashesMatch &&
          JSON.stringify(hashes) === JSON.stringify(config.expected);
      }
    }
    for (const item of counters.slice(1)) {
      if (JSON.stringify(item) !== JSON.stringify(counters[0])) {
        throw new Error('spin counters changed between samples');
      }
    }
    return {
      samples_ms: p.summary(samples), counters: counters[0],
      frame_hashes: hashes, frame_hashes_match: hashesMatch, parity_all: parity
    };
  })()`, 180000);
  if (!measured.frame_hashes_match) {
    throw new Error(`browser spin ${model.id}: frame hashes do not match the fixture`);
  }
  if (!measured.parity_all) {
    throw new Error(`browser spin ${model.id}: renderer parity failed`);
  }
  spin[model.id] = {
    label: model.label,
    model_index: model.index,
    expected_sequence_sha256: model.expectedSequence,
    ...measured
  };
}
if (!checkers.parity_all || !reference.parity_all) {
  throw new Error('browser Reference/Checkers parity failed');
}

const version = await send('Browser.getVersion');
const userAgent = await evaluate('navigator.userAgent');

const report = {
  schema: 'lodolite-gpu-baseline-browser/1',
  base: BASE,
  chrome: {
    product: version.product,
    revision: version.revision,
    user_agent: version.userAgent,
    js_version: version.jsVersion
  },
  page_user_agent: userAgent,
  wasm: setup,
  config: {
    reference_warmups: REFERENCE_WARMUPS,
    reference_samples: REFERENCE_SAMPLES,
    checkers_warmups: CHECKERS_WARMUPS,
    checkers_samples: CHECKERS_SAMPLES,
    spin_warmups: SPIN_WARMUPS,
    spin_samples: SPIN_SAMPLES,
    spin_frames: 50
  },
  reference,
  checkers,
  spin
};

writeFileSync(OUT, JSON.stringify(report, null, 2) + '\n');
console.log(`browser-bench: wrote ${OUT}`);
// The live CDP WebSocket otherwise keeps the Node event loop open.
ws.close();
process.exit(0);
