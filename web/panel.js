/*
 * Lodolite GPU web panel — static hypervisor.
 *
 * Boots the committed wasm build, verifies the manifest/ABI contract, renders
 * the reference frame, then reveals the device panel. There is no build step
 * and no network access beyond this origin.
 *
 * Screenshot / inspection URL query affordances (normal visits are unchanged):
 *   ?demo=reference | ?demo=checkers | ?demo=model-spin | ?demo=snapshot
 *        Reaches Device, opens Tests and runs that test once. Model spin
 *        verification renders all 50 frames of the selected model and reports
 *        a PASS/FAIL sequence. Snapshot runs the store/restore continuation
 *        drill. `?demo=gem-spin` and `?demo=gem` are aliases for model-spin
 *        with the gem selected.
 *   ?model=gem | npu | human | buddha
 *        Selects the 3D Workloads model (default gem).
 *   ?panel=device | tests | quickstart | about
 *        Opens that section after boot. Combine with ?demo=… if useful.
 *   ?static=1
 *        Disables animations and transitions for stable screenshots.
 * Example: index.html?demo=model-spin&model=npu&static=1
 */
(function () {
  'use strict';

  const MANIFEST_URL = 'web/manifest.json';
  const WASM_URL = 'web/lodolite_gpu_web.wasm';
  const MANIFEST_SCHEMA = 'lodolite.gpu.harness/1';
  const UI_VERSION = '0.1.0';
  const FALLBACK_REFERENCE = '0x09bf7db223e17525';
  const FRAME_BUDGET_MS = 1000 / 60;

  const REQUIRED_EXPORTS = [
    'gpu_abi_version', 'gpu_health', 'gpu_last_error', 'gpu_reset',
    'gpu_run_reference', 'gpu_run_checkers', 'gpu_checkers_session_begin',
    'gpu_checkers_session_step', 'gpu_snapshot_store', 'gpu_snapshot_restore',
    'gpu_snapshot_tick', 'gpu_snapshot_len',
    'gpu_run_spin', 'gpu_spin_models', 'gpu_spin_frames', 'gpu_run_gem',
    'gpu_gem_frames', 'gpu_frame_ptr', 'gpu_frame_len', 'gpu_frame_width',
    'gpu_frame_height', 'gpu_hash_ptr', 'gpu_hash_len', 'gpu_stats_ptr',
    'gpu_stats_len'
  ];

  const KNOWN_CAPABILITIES = [
    'reference', 'checkers', 'gemSpin', 'modelSpin', 'compute', 'glsl', 'snapshot'
  ];

  // A true flag is a promise this panel can run the capability. `null` means
  // the flag is recognised but this build has no UI or export path for it, so
  // boot refuses instead of silently ignoring the promise. Export names come
  // from REQUIRED_EXPORTS; no new ABI is implied.
  const CAPABILITY_HANDLERS = {
    reference: { exports: ['gpu_run_reference'] },
    checkers: { exports: ['gpu_run_checkers'] },
    gemSpin: { exports: ['gpu_run_gem', 'gpu_gem_frames'] },
    modelSpin: { exports: ['gpu_run_spin', 'gpu_spin_models', 'gpu_spin_frames'] },
    compute: null,
    glsl: null,
    snapshot: {
      exports: [
        'gpu_checkers_session_begin', 'gpu_checkers_session_step',
        'gpu_snapshot_store', 'gpu_snapshot_restore',
        'gpu_snapshot_tick', 'gpu_snapshot_len'
      ]
    }
  };

  const CAPABILITY_FOR_TEST = {
    reference: 'reference',
    checkers: 'checkers',
    'model-spin': 'modelSpin',
    'gem-spin': 'gemSpin',
    snapshot: 'snapshot'
  };

  const REPO_FALLBACK = {
    gpu: 'https://github.com/jpeckenpaugh/lodolite-gpu-livive-net',
    npu: 'https://github.com/jpeckenpaugh/lodolite-livive-net',
    appliance: 'https://github.com/jpeckenpaugh/arm-rs-livive-net'
  };

  const params = new URLSearchParams(window.location.search);
  const demoParam = (params.get('demo') || '').toLowerCase();
  const DEMO_ALIASES = {
    'reference': 'reference',
    'checkers': 'checkers',
    'model-spin': 'model-spin',
    'snapshot': 'snapshot',
    'gem': 'model-spin',
    'gem-spin': 'model-spin'
  };
  const SPIN_MODEL_IDS = ['gem', 'npu', 'human', 'buddha'];
  const modelParam = (params.get('model') || '').toLowerCase();
  const initialModel = SPIN_MODEL_IDS.indexOf(modelParam) >= 0 ? modelParam : 'gem';
  const panelParam = (params.get('panel') || '').toLowerCase();
  const staticMode = params.get('static') === '1';
  if (staticMode) document.documentElement.classList.add('is-static');
  // Headless Chrome clamps --window-size below 500 CSS px, so a 390 px
  // screenshot is a crop of a 500 px layout. In that capture configuration
  // only, pin the mobile panel to the 390 px column so the crop is complete.
  if (staticMode && window.innerWidth === 500) {
    document.documentElement.classList.add('capture-narrow');
  }

  const state = {
    manifest: null,
    instance: null,
    wasmSha: null,
    abi: null,
    health: 0,
    lastError: 0,
    ready: false,
    busy: false,
    tests: {},
    cards: {},
    lastRun: null,
    previewScale: 2,
    instruments: true,
    demo: DEMO_ALIASES[demoParam] || null,
    model: initialModel,
    workload: DEMO_ALIASES[demoParam] || 'model-spin',
    panel: (['device', 'tests', 'quickstart', 'about'].indexOf(panelParam) >= 0) ? panelParam : null,
    bootChecks: []
  };

  const $ = (sel, root) => (root || document).querySelector(sel);
  const $$ = (sel, root) => Array.prototype.slice.call((root || document).querySelectorAll(sel));

  const dom = {};
  const gauges = { rail: {}, flight: {} };
  const counterNodes = { rail: {}, flight: {} };

  const GAUGE_DEFS = [
    { id: 'coverage', name: 'Overdraw' },
    { id: 'traffic', name: 'Traffic' },
    { id: 'velocity', name: 'Velocity' },
    { id: 'parity', name: 'Parity' }
  ];
  const COUNTER_KEYS = [
    { id: 'draws', name: 'Draws' },
    { id: 'instances', name: 'Instances' },
    { id: 'vertices', name: 'Vertices' },
    { id: 'fragments', name: 'Fragments' },
    { id: 'cycles', name: 'Cycles', note: 'simulated' }
  ];

  const GAUGE_R = 32;
  const GAUGE_C = 2 * Math.PI * GAUGE_R;
  const GAUGE_ARC = GAUGE_C * 0.75;

  const reducedMotion = () =>
    staticMode || window.matchMedia('(prefers-reduced-motion: reduce)').matches;

  function BootError(check, code, expected, observed, detail, cause) {
    this.name = 'BootError';
    this.check = check;
    this.code = code;
    this.expected = expected;
    this.observed = observed;
    this.detail = detail || '';
    this.cause = cause || null;
  }
  BootError.prototype = Object.create(Error.prototype);
  BootError.prototype.constructor = BootError;

  /* ── Small helpers ──────────────────────────────────────────────────── */

  function fmtInt(n) {
    const v = Number(n) || 0;
    return v.toLocaleString('en-US');
  }

  function fmtBytes(n) {
    const v = Number(n) || 0;
    if (v < 1024) return v + ' B';
    if (v < 1024 * 1024) return (v / 1024).toFixed(1) + ' KB';
    return (v / (1024 * 1024)).toFixed(2) + ' MB';
  }

  function truncate(hash, n) {
    const s = String(hash || '—');
    return s.length > n ? s.slice(0, n) + '…' : s;
  }

  function normalizeHash(value) {
    let h = String(value == null ? '' : value).trim();
    if (/^0x[0-9a-f]+$/i.test(h)) {
      try { return '0x' + BigInt(h).toString(16); } catch (_) { /* fall through */ }
    }
    return h.toLowerCase();
  }

  function hashEquals(a, b) {
    const x = normalizeHash(a);
    const y = normalizeHash(b);
    return x !== '' && x === y;
  }

  function semverAtLeast(have, need) {
    const a = String(have).split('.').map((p) => parseInt(p, 10) || 0);
    const b = String(need).split('.').map((p) => parseInt(p, 10) || 0);
    for (let i = 0; i < Math.max(a.length, b.length); i += 1) {
      const x = a[i] || 0;
      const y = b[i] || 0;
      if (x > y) return true;
      if (x < y) return false;
    }
    return true;
  }

  function escapeHtml(value) {
    return String(value == null ? '' : value)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  /* ── Boot UI ────────────────────────────────────────────────────────── */

  function setCheck(name, status, note) {
    state.bootChecks.push({ name: name, status: status, note: note || '' });
    const li = $('.boot-checks li[data-check="' + name + '"]');
    if (!li) return;
    li.classList.remove('running', 'pass', 'fail');
    li.classList.add(status);
    const label = $('.check-state', li);
    if (label) {
      label.textContent = status === 'pass' ? 'OK'
        : status === 'fail' ? 'Fail'
          : status === 'running' ? '…' : 'Waiting';
      if (note) label.title = note;
    }
  }

  function setBootProgress(pct) {
    const bar = $('#bootBar');
    const progress = $('.boot-progress');
    if (bar) bar.style.width = pct + '%';
    if (progress) progress.setAttribute('aria-valuenow', String(pct));
  }

  function bootNote(text) {
    const el = $('#bootNote');
    if (el) el.textContent = text;
  }

  /* ── Manifest / wasm ────────────────────────────────────────────────── */

  async function loadManifest() {
    let res;
    try {
      res = await fetch(MANIFEST_URL, { cache: 'no-store' });
    } catch (err) {
      throw new BootError('manifest', 'MANIFEST_FETCH', 'HTTP 200 for ' + MANIFEST_URL,
        'Network error: ' + err.message, String(err && err.stack || err), err);
    }
    if (!res.ok) {
      throw new BootError('manifest', 'MANIFEST_HTTP_' + res.status, 'HTTP 200 for ' + MANIFEST_URL,
        'HTTP ' + res.status, 'Manifest response status ' + res.status);
    }
    let json;
    try {
      json = await res.json();
    } catch (err) {
      throw new BootError('manifest', 'MANIFEST_PARSE', 'Valid JSON', err.message,
        String(err && err.stack || err), err);
    }
    if (!json || json.schema !== MANIFEST_SCHEMA) {
      throw new BootError('manifest', 'MANIFEST_SCHEMA', MANIFEST_SCHEMA,
        json && json.schema ? json.schema : 'missing schema',
        'Manifest: ' + JSON.stringify(json, null, 2));
    }
    const min = json.ui && json.ui.minVersion;
    if (min && !semverAtLeast(UI_VERSION, min)) {
      throw new BootError('manifest', 'UI_TOO_OLD', 'UI ≥ ' + min, 'UI ' + UI_VERSION,
        'The manifest requires a newer hypervisor.');
    }
    if (!Array.isArray(json.tests) || !json.tests.length) {
      throw new BootError('manifest', 'MANIFEST_TESTS', 'Non-empty tests array',
        'Missing tests', 'Manifest: ' + JSON.stringify(json, null, 2));
    }
    json.tests.forEach((test) => { if (test && test.id) state.tests[test.id] = test; });
    state.manifest = json;
    return json;
  }

  async function sha256Hex(bytes) {
    if (!(window.crypto && window.crypto.subtle)) return null;
    try {
      const digest = await window.crypto.subtle.digest('SHA-256', bytes);
      return Array.prototype.map.call(new Uint8Array(digest), (b) =>
        b.toString(16).padStart(2, '0')).join('');
    } catch (_) {
      return null;
    }
  }

  async function loadWasm() {
    let res;
    try {
      res = await fetch(WASM_URL, { cache: 'no-store' });
    } catch (err) {
      throw new BootError('wasm', 'WASM_FETCH', 'HTTP 200 for ' + WASM_URL,
        'Network error: ' + err.message, String(err && err.stack || err), err);
    }
    if (!res.ok) {
      throw new BootError('wasm', 'WASM_HTTP_' + res.status, 'HTTP 200 for ' + WASM_URL,
        'HTTP ' + res.status,
        'The wasm artifact is not built or not deployed yet.',
        'Response status ' + res.status);
    }
    const bytes = new Uint8Array(await res.arrayBuffer());
    state.wasmSha = await sha256Hex(bytes);

    if (!('WebAssembly' in window)) {
      throw new BootError('wasm', 'WASM_UNSUPPORTED', 'WebAssembly support', 'Not available',
        'This browser cannot instantiate WebAssembly.');
    }
    let instance;
    try {
      const result = await WebAssembly.instantiate(bytes, {});
      instance = result.instance;
    } catch (err) {
      throw new BootError('wasm', 'WASM_INSTANTIATE', 'Instantiable module', err.message,
        String(err && err.stack || err), err);
    }
    state.instance = instance;
    return { instance: instance, bytes: bytes };
  }

  function verifyExports(instance) {
    const ex = instance.exports;
    if (!(ex.memory instanceof WebAssembly.Memory)) {
      throw new BootError('abi', 'EXPORT_MEMORY_MISSING', 'export memory', 'missing',
        'Exports: ' + Object.keys(ex).join(', '));
    }
    const missing = REQUIRED_EXPORTS.filter((name) => typeof ex[name] !== 'function');
    if (missing.length) {
      throw new BootError('abi', 'EXPORT_MISSING', REQUIRED_EXPORTS.join(', '),
        'Missing: ' + missing.join(', '), 'Exports: ' + Object.keys(ex).join(', '));
    }
    const abi = ex.gpu_abi_version() >>> 0;
    state.abi = abi;
    const expected = state.manifest && state.manifest.abi ? state.manifest.abi.version : 1;
    if (abi !== expected) {
      throw new BootError('abi', 'ABI_MISMATCH', 'ABI version ' + expected, 'ABI version ' + abi,
        'Manifest abi.version=' + expected + ', wasm gpu_abi_version()=' + abi);
    }
    return abi;
  }

  /* ── Capability contract ────────────────────────────────────────────── */

  function capabilityForTest(test) {
    if (!test) return null;
    const direct = CAPABILITY_FOR_TEST[test.id];
    if (direct) return direct;
    return test.kind === 'spin' ? 'modelSpin'
      : test.kind === 'snapshot' ? 'snapshot'
        : null;
  }

  function validateCapabilities(manifest, instance) {
    const capabilities = manifest && manifest.capabilities;
    if (!capabilities || typeof capabilities !== 'object' || Array.isArray(capabilities)) {
      throw new BootError('capabilities', 'CAPABILITY_INVALID',
        'capabilities object with boolean flags',
        capabilities === undefined ? 'missing capabilities'
          : (Array.isArray(capabilities) ? 'array' : typeof capabilities),
        'Manifest capabilities must be an object; known flags: ' +
          KNOWN_CAPABILITIES.join(', ') + '.');
    }

    const invalid = KNOWN_CAPABILITIES.filter((flag) =>
      typeof capabilities[flag] !== 'boolean');
    if (invalid.length) {
      const observed = invalid.map((flag) =>
        flag + '=' + (Object.prototype.hasOwnProperty.call(capabilities, flag)
          ? JSON.stringify(capabilities[flag]) : 'missing')).join(', ');
      throw new BootError('capabilities', 'CAPABILITY_INVALID',
        'booleans for ' + KNOWN_CAPABILITIES.join(', '), observed,
        'Known capability flags must be present booleans; unknown flags are ignored.');
    }

    const tests = (manifest && Array.isArray(manifest.tests)) ? manifest.tests : [];
    tests.forEach((test) => {
      const id = (test && test.id) || '(unnamed test)';
      const flag = capabilityForTest(test);
      if (!flag) {
        throw new BootError('capabilities', 'CAPABILITY_UNSUPPORTED',
          'a capability and handler for test ' + id, 'no mapping',
          'Manifest test "' + id + '" has no capability mapping in this panel build.');
      }
      if (capabilities[flag] !== true) {
        throw new BootError('capabilities', 'CAPABILITY_MISMATCH',
          flag + ' = true for declared test ' + id,
          flag + ' = ' + String(capabilities[flag]),
          'Manifest test "' + id + '" requires capability "' + flag +
            '"; enable it or remove the test.');
      }
    });

    KNOWN_CAPABILITIES.forEach((flag) => {
      if (capabilities[flag] !== true) return;
      const handler = CAPABILITY_HANDLERS[flag];
      if (!handler) {
        throw new BootError('capabilities', 'CAPABILITY_UNSUPPORTED',
          'a panel handler for capability ' + flag,
          flag + ' = true but this panel has no UI or export path',
          'Set "' + flag + '" to false in web/manifest.json or ship the handler before enabling it.');
      }
      const ex = instance && instance.exports;
      const missing = handler.exports.filter((name) =>
        !ex || typeof ex[name] !== 'function');
      if (missing.length) {
        throw new BootError('capabilities', 'CAPABILITY_UNSUPPORTED',
          'export ' + handler.exports.join(', ') + ' for capability ' + flag,
          'missing: ' + missing.join(', '),
          'Capability "' + flag + '" is true but the wasm build does not export ' +
            missing.join(', ') + '.');
      }
    });
  }

  /* ── Device reads ───────────────────────────────────────────────────── */

  function readHash(ex) {
    const ptr = ex.gpu_hash_ptr() >>> 0;
    const len = ex.gpu_hash_len() >>> 0;
    if (!len) return '';
    const bytes = new Uint8Array(ex.memory.buffer, ptr, len).slice();
    let text = new TextDecoder('utf-8').decode(bytes);
    text = text.replace(/\0+$/g, '').trim();
    return text;
  }

  function readFrame(ex) {
    const w = ex.gpu_frame_width() >>> 0;
    const h = ex.gpu_frame_height() >>> 0;
    const ptr = ex.gpu_frame_ptr() >>> 0;
    const len = ex.gpu_frame_len() >>> 0;
    const need = w * h * 4;
    if (!w || !h) throw new Error('Frame dimensions are zero (' + w + '×' + h + ').');
    if (len < need) {
      throw new Error('Frame buffer is ' + len + ' bytes, expected ' + need + ' for ' + w + '×' + h + ' RGBA.');
    }
    const bytes = new Uint8Array(ex.memory.buffer, ptr, need).slice();
    return { w: w, h: h, bytes: bytes };
  }

  function readStats(ex) {
    const ptr = ex.gpu_stats_ptr() >>> 0;
    const n = Math.min(ex.gpu_stats_len() >>> 0, 8);
    const raw = n ? Array.prototype.slice.call(new Float64Array(ex.memory.buffer, ptr, n)) : [];
    while (raw.length < 8) raw.push(0);
    return {
      draws: raw[0],
      instances: raw[1],
      vertices: raw[2],
      fragments: raw[3],
      textureSamples: raw[4],
      bytesWritten: raw[5],
      cycles: raw[6],
      parity: raw[7]
    };
  }

  function drawFrame(canvas, frame, smooth) {
    if (!frame) return;
    if (smooth) {
      const off = document.createElement('canvas');
      off.width = frame.w;
      off.height = frame.h;
      const offCtx = off.getContext('2d');
      if (!offCtx) throw new Error('2D canvas is unavailable.');
      offCtx.putImageData(new ImageData(new Uint8ClampedArray(frame.bytes), frame.w, frame.h), 0, 0);
      const outW = Math.min(640, frame.w);
      const outH = Math.round(outW * frame.h / frame.w);
      canvas.width = outW;
      canvas.height = outH;
      const ctx = canvas.getContext('2d');
      if (!ctx) throw new Error('2D canvas is unavailable.');
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = 'high';
      ctx.clearRect(0, 0, outW, outH);
      ctx.drawImage(off, 0, 0, outW, outH);
      canvas.classList.add('smooth');
      canvas.dataset.rendered = 'smooth:' + frame.w + 'x' + frame.h;
    } else {
      canvas.width = frame.w;
      canvas.height = frame.h;
      const ctx = canvas.getContext('2d');
      if (!ctx) throw new Error('2D canvas is unavailable.');
      const image = new ImageData(new Uint8ClampedArray(frame.bytes), frame.w, frame.h);
      ctx.putImageData(image, 0, 0);
      canvas.classList.remove('smooth');
      canvas.dataset.rendered = 'raw:' + frame.w + 'x' + frame.h;
    }
  }

  function drawCheckersCrop(canvas, frame) {
    // Display-only crop. The Checkers fixture is a 128x128 board at the
    // origin of a 1280x720 frame; hashes still cover the full frame.
    const board = Math.min(128, frame.w, frame.h);
    const pad = 16;
    const size = board + pad * 2;
    const off = document.createElement('canvas');
    off.width = size;
    off.height = size;
    const offCtx = off.getContext('2d');
    if (!offCtx) throw new Error('2D canvas is unavailable.');
    const r = frame.bytes[0];
    const g = frame.bytes[1];
    const b = frame.bytes[2];
    const a = frame.bytes[3];
    offCtx.fillStyle = 'rgba(' + r + ',' + g + ',' + b + ',' + (a / 255).toFixed(3) + ')';
    offCtx.fillRect(0, 0, size, size);

    const boardBytes = new Uint8ClampedArray(board * board * 4);
    for (let y = 0; y < board; y += 1) {
      const rowStart = y * frame.w * 4;
      boardBytes.set(frame.bytes.subarray(rowStart, rowStart + board * 4), y * board * 4);
    }
    offCtx.putImageData(new ImageData(boardBytes, board, board), pad, pad);

    const out = 320;
    canvas.width = out;
    canvas.height = out;
    const ctx = canvas.getContext('2d');
    if (!ctx) throw new Error('2D canvas is unavailable.');
    ctx.imageSmoothingEnabled = false;
    ctx.clearRect(0, 0, out, out);
    ctx.drawImage(off, 0, 0, out, out);
    canvas.classList.remove('smooth');
    canvas.dataset.rendered = 'checkers-crop';
  }

  /* ── Runs ───────────────────────────────────────────────────────────── */

  function runReferenceRaw() {
    const ex = state.instance.exports;
    const t0 = performance.now();
    const rc = ex.gpu_run_reference();
    const hostMs = performance.now() - t0;
    const hash = readHash(ex);
    const stats = readStats(ex);
    let frame = null;
    try { frame = readFrame(ex); } catch (_) { frame = null; }
    return { ok: rc === 0, rc: rc, hostMs: hostMs, hash: hash, stats: stats, frame: frame };
  }

  function runCheckersRaw(frames) {
    const ex = state.instance.exports;
    const t0 = performance.now();
    const hashes = [];
    const perFrame = [];
    let lastStats = readStats(ex);
    let lastFrame = null;
    for (let i = 0; i < frames.length; i += 1) {
      const frameIndex = frames[i];
      const start = performance.now();
      const rc = ex.gpu_run_checkers(frameIndex);
      const ms = performance.now() - start;
      if (rc !== 0) {
        return {
          ok: false,
          rc: rc,
          failedFrame: frameIndex,
          hostMs: performance.now() - t0,
          hashes: hashes,
          perFrame: perFrame,
          stats: lastStats,
          frame: lastFrame
        };
      }
      const hash = readHash(ex);
      hashes.push(hash);
      lastStats = readStats(ex);
      try { lastFrame = readFrame(ex); } catch (_) { /* keep previous frame */ }
      perFrame.push({ frame: frameIndex, ms: ms, hash: hash });
    }
    return {
      ok: true,
      rc: 0,
      hostMs: performance.now() - t0,
      hashes: hashes,
      perFrame: perFrame,
      stats: lastStats,
      frame: lastFrame
    };
  }

  function runSnapshotRaw() {
    const ex = state.instance.exports;
    const expected = expectedFor('snapshot')[0] || '';
    if (!/^[0-9a-f]{64}$/i.test(expected)) {
      throw new RunError('FIXTURE_MISSING', 'One pinned tick-40 snapshot hash in manifest.tests',
        expected || 'missing', 'The snapshot test needs an expected continuation hash.');
    }
    const operations = [];
    const t0 = performance.now();

    function operation(label, call, tick) {
      const rc = call();
      if (rc !== 0) {
        throw new RunError('SNAPSHOT_' + label.toUpperCase().replace(/[^A-Z0-9]+/g, '_'),
          label + ' to return 0', 'returned ' + rc,
          'Timeline: ' + operations.map((entry) => entry.label).join(' → '));
      }
      const hash = readHash(ex);
      operations.push({ label: label, tick: tick, hash: hash });
      return hash;
    }

    const hash0 = operation('Begin', () => ex.gpu_checkers_session_begin(), 0);
    const hash20 = operation('Step', () => ex.gpu_checkers_session_step(), 20);

    let rc = ex.gpu_snapshot_store();
    if (rc !== 0) {
      throw new RunError('SNAPSHOT_STORE_FAILED', 'gpu_snapshot_store() = 0', 'returned ' + rc,
        'Timeline: ' + operations.map((entry) => entry.label).join(' → '));
    }
    const savedTick = ex.gpu_snapshot_tick() >>> 0;
    const snapshotLen = ex.gpu_snapshot_len() >>> 0;
    operations.push({ label: 'Store', tick: savedTick, hash: hash20, bytes: snapshotLen });

    const hashA = operation('Step', () => ex.gpu_checkers_session_step(), 40);
    rc = ex.gpu_snapshot_restore();
    if (rc !== 0) {
      throw new RunError('SNAPSHOT_RESTORE_FAILED', 'gpu_snapshot_restore() = 0', 'returned ' + rc,
        'Timeline: ' + operations.map((entry) => entry.label).join(' → '));
    }
    const restoredTick = ex.gpu_snapshot_tick() >>> 0;
    const restoredHash = readHash(ex);
    operations.push({ label: 'Restore', tick: restoredTick, hash: restoredHash, bytes: snapshotLen });
    const hashB = operation('Step', () => ex.gpu_checkers_session_step(), 40);

    const stats = readStats(ex);
    let frame = null;
    try { frame = readFrame(ex); } catch (_) { frame = null; }

    const matchA = hashEquals(hashA, expected);
    const matchB = hashEquals(hashB, expected);
    const restoredSaved = restoredHash === hash20;
    const pass = matchA && matchB && hashesDiffer(hashA, hash20) &&
      hashesDiffer(hashB, hash20) && restoredSaved && savedTick === 20 &&
      restoredTick === 20 && snapshotLen > 8;
    return {
      pass: pass,
      hostMs: performance.now() - t0,
      expected: expected,
      hash0: hash0,
      hash20: hash20,
      hashA: hashA,
      hashB: hashB,
      restoredHash: restoredHash,
      savedTick: savedTick,
      restoredTick: restoredTick,
      snapshotLen: snapshotLen,
      operations: operations,
      stats: stats,
      frame: frame,
      hashes: [hashA, hashB],
      error: pass ? null : {
        code: 'SNAPSHOT_CONTINUATION_MISMATCH',
        expected: expected,
        observed: 'A ' + hashA + ' · B ' + hashB
      }
    };
  }

  function hashesDiffer(a, b) {
    return !!a && !!b && a !== b;
  }

  function expectedFor(id) {
    const test = state.tests[id];
    if (!test) return [];
    if (Array.isArray(test.expected)) return test.expected.slice();
    if (typeof test.expected === 'string') return [test.expected];
    return [];
  }

  function bootReference() {
    const expected = expectedFor('reference')[0] || FALLBACK_REFERENCE;
    let result;
    try {
      result = runReferenceRaw();
    } catch (err) {
      throw new BootError('reference', 'REFERENCE_CALL_FAILED', 'gpu_run_reference() returns 0',
        err.message, String(err && err.stack || err), err);
    }
    if (!result.ok) {
      throw new BootError('reference', 'REFERENCE_RUN_FAILED', 'gpu_run_reference() = 0',
        'returned ' + result.rc, 'Raw run: ' + JSON.stringify({
          rc: result.rc, hash: result.hash, stats: result.stats
        }));
    }
    if (!hashEquals(result.hash, expected)) {
      throw new BootError('reference', 'REFERENCE_HASH_MISMATCH', expected,
        result.hash || '(empty hash)',
        'Host FNV-1a 64 reference hash differs from the manifest pin.');
    }
    state.lastRun = {
      id: 'reference',
      label: 'Reference frame · boot check',
      pass: true,
      hostMs: result.hostMs,
      hashes: [result.hash],
      expected: [expected],
      stats: result.stats,
      frame: result.frame,
      perFrame: [{ frame: 0, ms: result.hostMs, hash: result.hash }]
    };
    return result;
  }

  /* ── Screens ────────────────────────────────────────────────────────── */

  function selectScreen(name, opts) {
    const target = ['device', 'tests', 'quickstart', 'about'].indexOf(name) >= 0 ? name : 'device';
    if (target !== 'quickstart') closeReadInfo({ restoreFocus: false });
    if (target !== 'tests') stopAllSpins();
    $$('.screen').forEach((section) => {
      section.hidden = section.dataset.screen !== target;
    });
    $$('.nav-btn').forEach((btn) => {
      if (btn.dataset.screen === target) btn.setAttribute('aria-current', 'page');
      else btn.removeAttribute('aria-current');
    });
    const screen = $('.screen[data-screen="' + target + '"]');
    const heading = screen && $('h1', screen);
    if (opts && opts.focusHeading) {
      // Phones hide the Tests title block, so fall back to the visible screen
      // itself rather than leaving focus on the navigation or on <body>.
      const targetEl = heading && heading.getClientRects().length ? heading : screen;
      if (targetEl) {
        targetEl.setAttribute('tabindex', '-1');
        targetEl.focus({ preventScroll: true });
      }
    }
    if (window.matchMedia('(max-width: 1023px)').matches) {
      window.scrollTo({ top: 0, behavior: reducedMotion() ? 'auto' : 'smooth' });
    }
    if (target === 'quickstart' && state.ready) checkQuickstart();
  }

  function workloadSub(test) {
    if (!test) return '';
    if (test.kind === 'spin') {
      const models = Array.isArray(test.models) ? test.models.length : 1;
      return models + ' model' + (models === 1 ? '' : 's') + ' · ' + (test.frames || 50) + ' frames';
    }
    if (test.id === 'snapshot') {
      return (test.width || '—') + ' × ' + (test.height || '—') + ' · resume';
    }
    const frames = test.id === 'checkers' ? '3 frames' : '1 frame';
    return (test.width || '—') + ' × ' + (test.height || '—') + ' · ' + frames;
  }

  function buildWorkloadTabs(tests) {
    const host = $('#workloadTabs');
    if (!host) return;
    host.textContent = '';
    host.dataset.count = String(tests.filter((test) => test && test.id).length);
    tests.forEach((test) => {
      if (!test || !test.id) return;
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'workload-tab';
      btn.id = 'workload-tab-' + test.id;
      btn.dataset.workload = test.id;
      btn.setAttribute('role', 'tab');
      btn.setAttribute('aria-controls', 'test-card-' + test.id);
      btn.setAttribute('aria-selected', String(test.id === state.workload));
      btn.tabIndex = test.id === state.workload ? 0 : -1;
      const tabLabel = test.id === 'reference' ? 'Reference'
        : test.id === 'checkers' ? 'Checkers'
          : test.id === 'snapshot' ? 'Snapshot'
            : (test.label || test.id);
      btn.innerHTML = '<span class="wt-title">' + escapeHtml(tabLabel) + '</span>' +
        '<span class="wt-sub">' + escapeHtml(workloadSub(test)) + '</span>';
      btn.addEventListener('click', () => selectWorkload(test.id));
      host.appendChild(btn);
    });
    host.addEventListener('keydown', (event) => {
      const tabs = $$('.workload-tab', host);
      const current = tabs.indexOf(document.activeElement);
      if (current < 0) return;
      let next = -1;
      if (event.key === 'ArrowRight' || event.key === 'ArrowDown') next = (current + 1) % tabs.length;
      else if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') next = (current - 1 + tabs.length) % tabs.length;
      else if (event.key === 'Home') next = 0;
      else if (event.key === 'End') next = tabs.length - 1;
      if (next < 0) return;
      event.preventDefault();
      const target = tabs[next];
      selectWorkload(target.dataset.workload);
      target.focus();
    });
  }

  function selectWorkload(name, opts) {
    const tests = (state.manifest && state.manifest.tests) || [];
    const known = tests.some((test) => test && test.id === name);
    const target = known ? name : (tests[0] && tests[0].id) || 'model-spin';
    if (target !== 'model-spin') stopAllSpins();
    state.workload = target;
    $$('.workload-tab').forEach((tab) => {
      const active = tab.dataset.workload === target;
      tab.setAttribute('aria-selected', String(active));
      tab.tabIndex = active ? 0 : -1;
    });
    Object.keys(state.cards).forEach((id) => {
      const card = state.cards[id];
      if (!card || !card.el) return;
      card.el.hidden = id !== target;
    });
    const chosen = state.tests[target];
    const hint = $('#workloadHint');
    if (hint) {
      hint.textContent = chosen && chosen.description
        ? chosen.description
        : 'Four ways to exercise the GPU.';
    }
    if (opts && opts.focusPanel) {
      const card = state.cards[target];
      const heading = card && $('h3', card.el);
      if (heading) {
        heading.setAttribute('tabindex', '-1');
        heading.focus({ preventScroll: true });
      }
    }
    syncInstrumentCurrency();
  }

  function refreshHealth() {
    if (!state.instance) return;
    const ex = state.instance.exports;
    state.health = ex.gpu_health() >>> 0;
    state.lastError = ex.gpu_last_error() >>> 0;
    const healthEl = $('#devHealth');
    if (healthEl) {
      if (state.health === 0) {
        healthEl.innerHTML = '<span class="ok">Healthy · no faults</span>';
      } else {
        healthEl.innerHTML = '<span class="bad">Fault mask 0x' + state.health.toString(16) +
          '</span> <span class="mono">last error 0x' + (state.lastError >>> 0).toString(16) + '</span>';
      }
    }
    const pill = $('#statusPill');
    if (pill) {
      pill.className = 'status-pill' + (state.health ? ' warn' : '');
      $('#statusText').textContent = state.health ? 'Device ready · attention' : 'Device ready';
    }
  }

  function applyManifestToUI() {
    const m = state.manifest;
    const build = (m && m.build) || {};
    const limits = (m && m.limits) || {};
    const repos = (m && m.provenance && m.provenance.repos) || REPO_FALLBACK;

    $('#devBuild').textContent = build.id || '—';
    $('#devUi').textContent = UI_VERSION;
    $('#devAbi').textContent = state.abi != null ? 'v' + state.abi : '—';
    $('#devRenderer').textContent = build.renderer || '—';
    const shaText = state.wasmSha || build.wasmSha256 || '—';
    const shaEl = $('#devSha');
    shaEl.textContent = shaText;
    shaEl.title = state.wasmSha || shaText;
    $('#devLimits').textContent = limits.maxWidth
      ? limits.maxWidth + ' × ' + limits.maxHeight : '—';
    const bootEl = $('#devBoot');
    if (bootEl) {
      const passed = state.bootChecks.filter((check) => check.status === 'pass').length;
      bootEl.textContent = passed + '/4 passed · reference pinned';
    }

    refreshHealth();

    $('#railFoot').textContent = 'v' + UI_VERSION + ' · ABI ' + (state.abi != null ? state.abi : '—');

    $('#linkGpu').href = repos.gpu || REPO_FALLBACK.gpu;
    $('#linkNpu').href = repos.npu || REPO_FALLBACK.npu;
    $('#linkAppliance').href = repos.appliance || REPO_FALLBACK.appliance;

    $('#aboutUi').textContent = UI_VERSION + ' (hypervisor)';
    $('#aboutBuild').textContent = build.id || '—';
    $('#aboutAbi').textContent = state.abi != null ? 'v' + state.abi + ' · wasm' : '—';
    $('#aboutRenderer').textContent = build.renderer || '—';
    const aboutSha = $('#aboutSha');
    aboutSha.textContent = state.wasmSha || build.wasmSha256 || '—';
    aboutSha.title = aboutSha.textContent;

    const tc = build.toolchain || {};
    $('#aboutRustc').textContent = tc.rustc || '—';
    $('#aboutCargo').textContent = tc.cargo || '—';
    $('#aboutWasmOpt').textContent = tc.wasmOpt || '—';
    $('#aboutBuiltAt').textContent = build.builtAt || '—';

    [['Gpu', repos.gpu], ['Npu', repos.npu], ['Appliance', repos.appliance]].forEach((pair) => {
      const key = pair[0];
      const url = pair[1] || REPO_FALLBACK[key.toLowerCase()] || '';
      const link = $('#about' + key);
      const host = $('#about' + key + 'Host');
      if (link) link.href = url;
      if (host) {
        host.textContent = String(url).replace(/^https?:\/\//, '').replace(/\/$/, '');
      }
    });
  }

  /* ── Test cards ─────────────────────────────────────────────────────── */

  function spinModelsFor(test) {
    if (Array.isArray(test.models) && test.models.length) {
      return test.models.filter((m) => m && m.id).map((m) => ({
        id: m.id,
        label: m.label || m.id,
        fixture: m.fixture || '',
        framesDir: m.framesDir || '',
        expectedSequence: String(m.expectedSequence || '').toLowerCase()
      }));
    }
    // Compatibility fallback for a single-model spin manifest entry.
    return [{
      id: 'gem',
      label: 'Lodolite gem',
      fixture: test.fixture || '',
      framesDir: 'fixtures/gem-spin/frames',
      expectedSequence: String(test.expectedSequence || '').toLowerCase()
    }];
  }

  function buildSpinCard(test) {
    const frames = Number(test.frames) || 50;
    const models = spinModelsFor(test);
    let initialIndex = 0;
    for (let i = 0; i < models.length; i += 1) {
      if (models[i].id === state.model) { initialIndex = i; break; }
    }
    const initial = models[initialIndex];

    let picker = '';
    if (models.length > 1) {
      picker = '<div class="segmented model-picker" role="radiogroup" aria-label="3D model" data-model-picker>' +
        models.map((m, index) =>
          '<button type="button" role="radio" data-model="' + escapeHtml(m.id) + '" ' +
            'aria-checked="' + (index === initialIndex ? 'true' : 'false') + '">' +
            escapeHtml(m.label) + '</button>').join('') +
        '</div>';
    }

    const card = document.createElement('article');
    card.className = 'card test-card spin-card';
    card.dataset.test = test.id;
    card.id = 'test-card-' + test.id;
    card.setAttribute('role', 'tabpanel');
    card.setAttribute('aria-labelledby', 'workload-tab-' + test.id);
    card.setAttribute('aria-label', test.label || test.id);
    card.innerHTML =
      '<header class="test-head">' +
        '<div><h3 id="test-title-' + escapeHtml(test.id) + '">' + escapeHtml(test.label || test.id) + '</h3>' +
        '<p class="sub">' + escapeHtml(test.width + ' × ' + test.height) + ' · ' +
          escapeHtml(frames + ' frames · 10 fps') + ' · SHA-256</p></div>' +
        '<span class="badge" data-badge>Not run</span>' +
      '</header>' +
      picker +
      '<div class="preview spin-preview" data-spin-preview>' +
        '<figure class="spin-frame">' +
          '<div class="scaled" data-scaled>' +
            '<canvas data-canvas width="' + (test.width || 320) + '" height="' + (test.height || 320) + '" ' +
              'aria-label="' + escapeHtml(initial.label + ' live GPU frame') + '"></canvas>' +
          '</div>' +
          '<figcaption>GPU live · <span data-model-name>' + escapeHtml(initial.label) + '</span>' +
            ' · <span class="alpha-note">transparent α</span></figcaption>' +
        '</figure>' +
        '<figure class="spin-frame spin-golden" data-golden-wrap hidden>' +
          '<img data-golden width="' + (test.width || 320) + '" height="' + (test.height || 320) + '" ' +
            'alt="Golden PNG for the selected frame">' +
          '<figcaption data-golden-cap>Golden PNG</figcaption>' +
        '</figure>' +
      '</div>' +
      '<div class="spin-controls">' +
        '<button class="btn primary compact" type="button" data-play>Play</button>' +
        '<button class="btn compact" type="button" data-run data-verify>Verify ' + frames + '</button>' +
        '<label class="spin-scrub">' +
          '<span>Frame</span>' +
          '<input type="range" min="0" max="' + (frames - 1) + '" step="1" value="0" data-scrub>' +
          '<output data-frame>0 / ' + (frames - 1) + '</output>' +
        '</label>' +
        '<label class="spin-golden-toggle">' +
          '<input type="checkbox" data-golden-toggle> Golden PNG' +
        '</label>' +
      '</div>' +
      '<div class="verdict is-idle" data-verdict>' +
        '<span class="verdict-mark" aria-hidden="true"></span>' +
        '<div class="verdict-copy">' +
          '<strong data-verdict-title data-spin-status>Ready to verify</strong>' +
          '<span data-verdict-detail>Play the loop or verify all ' + frames +
            ' frames against the golden sequence.</span>' +
        '</div>' +
      '</div>' +
      '<div class="evidence-bar">' +
        '<button class="evidence-btn" type="button" data-evidence-toggle ' +
          'aria-expanded="false" aria-controls="evidence-' + escapeHtml(test.id) + '">View evidence</button>' +
        '<span class="meta" data-meta></span>' +
      '</div>' +
      '<details class="detail" data-evidence id="evidence-' + escapeHtml(test.id) + '">' +
        '<summary>Evidence &amp; provenance</summary>' +
        '<div class="detail-body">' +
          '<dl class="test-facts">' +
            '<div><dt>Expected</dt><dd data-expected class="spin-expected">' +
              escapeHtml(initial.expectedSequence || '—') + '</dd></div>' +
            '<div><dt>Observed</dt><dd data-observed>—</dd></div>' +
            '<div><dt>Host wall time <span class="dt-sub">whole run</span></dt><dd data-ms>—</dd></div>' +
          '</dl>' +
          '<dl class="counters" data-counters></dl>' +
          '<div class="evidence-note" data-detail>No run yet.</div>' +
        '</div></details>';

    const scaled = $('[data-scaled]', card);
    if (scaled) scaled.style.setProperty('--preview-base', (test.width || 320) + 'px');

    const countersEl = $('[data-counters]', card);
    COUNTER_KEYS.slice(0, 3).forEach((key) => {
      const wrap = document.createElement('div');
      wrap.innerHTML = '<dt>' + key.name + '</dt><dd data-c="' + key.id + '">—</dd>';
      countersEl.appendChild(wrap);
    });
    [['Cycles', 'cycles'], ['Fragments', 'fragments']].forEach((pair) => {
      const wrap = document.createElement('div');
      wrap.innerHTML = '<dt>' + pair[0] + '</dt><dd data-c="' + pair[1] + '">—</dd>';
      countersEl.appendChild(wrap);
    });

    $('#testList').appendChild(card);

    const runBtn = $('[data-run]', card);
    const playBtn = $('[data-play]', card);
    const scrub = $('[data-scrub]', card);
    const goldenToggle = $('[data-golden-toggle]', card);
    const spin = {
      frames: frames,
      frame: 0,
      timer: 0,
      playing: false,
      models: models,
      modelIndex: initialIndex,
      fixtureToken: 0,
      fixtures: {},
      canvas: $('[data-canvas]', card),
      playBtn: playBtn,
      scrub: scrub,
      frameLabel: $('[data-frame]', card),
      status: $('[data-spin-status]', card),
      goldenWrap: $('[data-golden-wrap]', card),
      goldenImg: $('[data-golden]', card),
      goldenCap: $('[data-golden-cap]', card),
      goldenToggle: goldenToggle,
      preview: $('[data-spin-preview]', card),
      picker: $('[data-model-picker]', card),
      modelName: $('[data-model-name]', card)
    };
    spin.golden = false;

    state.cards[test.id] = {
      el: card,
      test: test,
      spin: spin,
      badge: $('[data-badge]', card),
      canvas: spin.canvas,
      runBtn: runBtn,
      expected: $('[data-expected]', card),
      meta: $('[data-meta]', card),
      observed: $('[data-observed]', card),
      ms: $('[data-ms]', card),
      detail: $('[data-detail]', card),
      verdict: $('[data-verdict]', card),
      verdictTitle: $('[data-verdict-title]', card),
      verdictDetail: $('[data-verdict-detail]', card),
      evidence: $('[data-evidence]', card),
      evidenceBtn: $('[data-evidence-toggle]', card),
      counters: {
        draws: $('[data-c="draws"]', card),
        instances: $('[data-c="instances"]', card),
        vertices: $('[data-c="vertices"]', card),
        fragments: $('[data-c="fragments"]', card),
        cycles: $('[data-c="cycles"]', card)
      }
    };
    wireEvidence(state.cards[test.id], test.id);

    runBtn.addEventListener('click', () => runTest(test.id));
    playBtn.addEventListener('click', () => toggleSpinPlayback(test.id));
    scrub.addEventListener('input', () => {
      stopSpinPlayback(test.id);
      const frame = parseInt(scrub.value, 10) || 0;
      spin.frame = frame;
      renderSpinFrame(test.id, frame);
    });
    goldenToggle.addEventListener('change', () => {
      spin.golden = goldenToggle.checked;
      spin.goldenWrap.hidden = !spin.golden;
      spin.preview.classList.toggle('has-golden', spin.golden);
      if (spin.golden) updateGoldenFrame(test.id, spin.frame);
    });
    if (spin.picker) {
      spin.picker.addEventListener('click', (event) => {
        const btn = event.target.closest('[data-model]');
        if (!btn) return;
        selectSpinModel(test.id, btn.dataset.model);
      });
    }

    state.model = initial.id;
    loadSpinFixture(state.cards[test.id], initialIndex);

    // Frame 0 is cheap and gives the card a preview before any run.
    try { renderSpinFrame(test.id, 0); } catch (_) { /* boot still validates the device */ }

    // Pause the loop when the card scrolls out of view.
    if ('IntersectionObserver' in window) {
      const observer = new IntersectionObserver((entries) => {
        entries.forEach((entry) => {
          if (!entry.isIntersecting) stopSpinPlayback(test.id);
        });
      }, { threshold: 0.15 });
      observer.observe(card);
    }
  }

  function buildSnapshotCard(test) {
    const expected = expectedFor('snapshot')[0] || '';
    const card = document.createElement('article');
    card.className = 'card test-card snapshot-card';
    card.dataset.test = test.id;
    card.id = 'test-card-' + test.id;
    card.setAttribute('role', 'tabpanel');
    card.setAttribute('aria-labelledby', 'workload-tab-' + test.id);
    card.setAttribute('aria-label', test.label || test.id);
    card.innerHTML =
      '<header class="test-head">' +
        '<div><h3 id="test-title-' + escapeHtml(test.id) + '">' + escapeHtml(test.label || test.id) + '</h3>' +
        '<p class="sub">' + escapeHtml(test.width + ' × ' + test.height) + ' · SHA-256 · save at tick 20</p></div>' +
        '<span class="badge" data-badge>Not run</span>' +
      '</header>' +
      '<div class="preview"><div class="scaled" data-scaled>' +
        '<canvas data-canvas width="160" height="160" aria-label="Checkers board crop after the restored continuation"></canvas>' +
      '</div></div>' +
      '<p class="preview-cap"><strong>Drill:</strong> Begin → step to tick 20 → store → step to tick 40 ' +
        '(hash A) → restore → step to tick 40 (hash B). <strong>Verification:</strong> both full ' +
        test.width + ' × ' + test.height + ' frames must match the pinned continuation hash.</p>' +
      '<div class="test-actions">' +
        '<button class="btn primary compact" type="button" data-run>Run restore drill</button>' +
        '<span class="meta" data-meta>Not run</span>' +
      '</div>' +
      '<dl class="snapshot-summary" data-snapshot-summary hidden>' +
        '<div><dt>Tick</dt><dd data-snapshot-tick>—</dd></div>' +
        '<div><dt>Hash A · forward</dt><dd data-hash-a class="hash-value">—</dd></div>' +
        '<div><dt>Hash B · restored</dt><dd data-hash-b class="hash-value">—</dd></div>' +
        '<div><dt>Expected</dt><dd data-snapshot-expected class="hash-value">' +
          escapeHtml(expected || '—') + '</dd></div>' +
      '</dl>' +
      '<div class="verdict is-idle" data-verdict>' +
        '<span class="verdict-mark" aria-hidden="true"></span>' +
        '<div class="verdict-copy">' +
          '<strong data-verdict-title>Ready to resume</strong>' +
          '<span data-verdict-detail>Store a live Checkers session at tick 20 and compare the ' +
            'forward and restored continuations at tick 40.</span>' +
        '</div>' +
      '</div>' +
      '<div class="evidence-bar">' +
        '<button class="evidence-btn" type="button" data-evidence-toggle ' +
          'aria-expanded="false" aria-controls="evidence-' + escapeHtml(test.id) + '">View evidence</button>' +
      '</div>' +
      '<details class="detail" data-evidence id="evidence-' + escapeHtml(test.id) + '">' +
        '<summary>Evidence &amp; provenance</summary>' +
        '<div class="detail-body">' +
          '<dl class="test-facts">' +
            '<div><dt>Expected</dt><dd data-expected class="hash-value">' + escapeHtml(expected || '—') + '</dd></div>' +
            '<div><dt>Observed</dt><dd data-observed>—</dd></div>' +
            '<div><dt>Saved tick</dt><dd data-saved-tick>—</dd></div>' +
            '<div><dt>Snapshot bytes</dt><dd data-snapshot-bytes>—</dd></div>' +
            '<div><dt>Host wall time <span class="dt-sub">whole drill</span></dt><dd data-ms>—</dd></div>' +
          '</dl>' +
          '<dl class="counters" data-counters></dl>' +
          '<div class="evidence-note" data-detail>No run yet.</div>' +
        '</div></details>';

    const scaled = $('[data-scaled]', card);
    if (scaled) scaled.style.setProperty('--preview-base', '200px');
    const countersEl = $('[data-counters]', card);
    COUNTER_KEYS.slice(0, 3).forEach((key) => {
      const wrap = document.createElement('div');
      wrap.innerHTML = '<dt>' + key.name + '</dt><dd data-c="' + key.id + '">—</dd>';
      countersEl.appendChild(wrap);
    });
    [['Cycles', 'cycles'], ['Fragments', 'fragments']].forEach((pair) => {
      const wrap = document.createElement('div');
      wrap.innerHTML = '<dt>' + pair[0] + '</dt><dd data-c="' + pair[1] + '">—</dd>';
      countersEl.appendChild(wrap);
    });

    $('#testList').appendChild(card);
    const runBtn = $('[data-run]', card);
    state.cards[test.id] = {
      el: card,
      test: test,
      badge: $('[data-badge]', card),
      canvas: $('[data-canvas]', card),
      runBtn: runBtn,
      expected: $('[data-expected]', card),
      meta: $('[data-meta]', card),
      observed: $('[data-observed]', card),
      ms: $('[data-ms]', card),
      detail: $('[data-detail]', card),
      verdict: $('[data-verdict]', card),
      verdictTitle: $('[data-verdict-title]', card),
      verdictDetail: $('[data-verdict-detail]', card),
      evidence: $('[data-evidence]', card),
      evidenceBtn: $('[data-evidence-toggle]', card),
      summary: $('[data-snapshot-summary]', card),
      snapTick: $('[data-snapshot-tick]', card),
      hashA: $('[data-hash-a]', card),
      hashB: $('[data-hash-b]', card),
      savedTick: $('[data-saved-tick]', card),
      snapshotBytes: $('[data-snapshot-bytes]', card),
      counters: {
        draws: $('[data-c="draws"]', card),
        instances: $('[data-c="instances"]', card),
        vertices: $('[data-c="vertices"]', card),
        fragments: $('[data-c="fragments"]', card),
        cycles: $('[data-c="cycles"]', card)
      }
    };
    runBtn.addEventListener('click', () => runTest(test.id));
    wireEvidence(state.cards[test.id], test.id);
  }

  function buildTestCards() {
    const list = $('#testList');
    list.textContent = '';
    // 3D workloads lead the Tests view; everything else follows manifest order.
    const tests = ((state.manifest && state.manifest.tests) || [])
      .slice()
      .sort((a, b) => (b.kind === 'spin' ? 1 : 0) - (a.kind === 'spin' ? 1 : 0));
    tests.forEach((test) => { if (test && test.id) state.tests[test.id] = test; });
    buildWorkloadTabs(tests);
    tests.forEach((test) => {
      if (test.kind === 'spin') {
        buildSpinCard(test);
        return;
      }
      if (test.kind === 'snapshot') {
        buildSnapshotCard(test);
        return;
      }
      const expected = Array.isArray(test.expected) ? test.expected : [test.expected].filter(Boolean);
      const base = test.id === 'checkers' ? 200 : 96;
      const previewW = test.id === 'checkers' ? 160 : test.width;
      const previewH = test.id === 'checkers' ? 160 : test.height;
      const card = document.createElement('article');
      card.className = 'card test-card';
      card.dataset.test = test.id;
      card.id = 'test-card-' + test.id;
      card.setAttribute('role', 'tabpanel');
      card.setAttribute('aria-labelledby', 'workload-tab-' + test.id);
      card.setAttribute('aria-label', test.label || test.id);
      card.innerHTML =
        '<header class="test-head">' +
          '<div><h3 id="test-title-' + escapeHtml(test.id) + '">' + escapeHtml(test.label || test.id) + '</h3>' +
          '<p class="sub">' + escapeHtml(test.width + ' × ' + test.height) + ' · ' +
            escapeHtml(String(test.hash || 'hash').toUpperCase()) + '</p></div>' +
          '<span class="badge" data-badge>Not run</span>' +
        '</header>' +
        '<div class="preview"><div class="scaled" data-scaled>' +
          '<canvas data-canvas width="' + previewW + '" height="' + previewH + '" ' +
            'aria-label="' + escapeHtml((test.label || test.id) + ' preview') + '"></canvas>' +
        '</div></div>' +
        (test.id === 'checkers'
          ? '<p class="preview-cap"><strong>Preview:</strong> a 128 × 128 board crop of frame 2. ' +
            '<strong>Verification:</strong> three full ' + test.width + ' × ' + test.height +
            ' frames are hashed.</p>'
          : '<p class="preview-cap">Single ' + test.width + ' × ' + test.height +
            ' frame · ' + escapeHtml(String(test.hash || 'hash').toUpperCase()) + ' hash.</p>') +
        '<div class="test-actions">' +
          '<button class="btn primary compact" type="button" data-run>Run test</button>' +
          '<span class="meta" data-meta>Not run</span>' +
        '</div>' +
        '<div class="verdict is-idle" data-verdict>' +
          '<span class="verdict-mark" aria-hidden="true"></span>' +
          '<div class="verdict-copy">' +
            '<strong data-verdict-title>Ready to run</strong>' +
            '<span data-verdict-detail>' +
              (test.id === 'checkers'
                ? 'Three full ' + test.width + ' × ' + test.height + ' frames are hashed; the preview is cropped.'
                : 'One ' + test.width + ' × ' + test.height + ' frame is rendered and hashed.') +
            '</span>' +
          '</div>' +
        '</div>' +
        '<div class="evidence-bar">' +
          '<button class="evidence-btn" type="button" data-evidence-toggle ' +
            'aria-expanded="false" aria-controls="evidence-' + escapeHtml(test.id) + '">View evidence</button>' +
        '</div>' +
        '<details class="detail" data-evidence id="evidence-' + escapeHtml(test.id) + '">' +
          '<summary>Evidence &amp; provenance</summary>' +
          '<div class="detail-body">' +
            '<dl class="test-facts">' +
              '<div><dt>Expected</dt><dd data-expected class="' +
                (expected.length > 1 ? 'hash-list' : '') + '"></dd></div>' +
              '<div><dt>Observed</dt><dd data-observed>—</dd></div>' +
              '<div><dt>Host wall time <span class="dt-sub">' +
                (test.id === 'checkers' ? '3 frames' : '1 frame') + '</span></dt><dd data-ms>—</dd></div>' +
            '</dl>' +
            '<dl class="counters" data-counters></dl>' +
            '<div class="evidence-note" data-detail>No run yet.</div>' +
          '</div></details>';

      const expectedEl = $('[data-expected]', card);
      const scaled = $('[data-scaled]', card);
      if (scaled) scaled.style.setProperty('--preview-base', base + 'px');
      if (expected.length > 1) {
        expected.forEach((h) => {
          const row = document.createElement('div');
          row.textContent = h;
          expectedEl.appendChild(row);
        });
      } else {
        expectedEl.textContent = expected[0] || '—';
      }

      const countersEl = $('[data-counters]', card);
      COUNTER_KEYS.slice(0, 3).forEach((key) => {
        const wrap = document.createElement('div');
        wrap.innerHTML = '<dt>' + key.name + '</dt><dd data-c="' + key.id + '">—</dd>';
        countersEl.appendChild(wrap);
      });
      const cycleWrap = document.createElement('div');
      cycleWrap.innerHTML = '<dt>Cycles</dt><dd data-c="cycles">—</dd>';
      countersEl.appendChild(cycleWrap);
      const fragWrap = document.createElement('div');
      fragWrap.innerHTML = '<dt>Fragments</dt><dd data-c="fragments">—</dd>';
      countersEl.appendChild(fragWrap);

      list.appendChild(card);

      const runBtn = $('[data-run]', card);
      runBtn.addEventListener('click', () => runTest(test.id));

      state.cards[test.id] = {
        el: card,
        test: test,
        badge: $('[data-badge]', card),
        canvas: $('[data-canvas]', card),
        runBtn: runBtn,
        meta: $('[data-meta]', card),
        observed: $('[data-observed]', card),
        ms: $('[data-ms]', card),
        detail: $('[data-detail]', card),
        verdict: $('[data-verdict]', card),
        verdictTitle: $('[data-verdict-title]', card),
        verdictDetail: $('[data-verdict-detail]', card),
        evidence: $('[data-evidence]', card),
        evidenceBtn: $('[data-evidence-toggle]', card),
        counters: {
          draws: $('[data-c="draws"]', card),
          instances: $('[data-c="instances"]', card),
          vertices: $('[data-c="vertices"]', card),
          fragments: $('[data-c="fragments"]', card),
          cycles: $('[data-c="cycles"]', card)
        }
      };
      wireEvidence(state.cards[test.id], test.id);
    });
    selectWorkload(state.workload);
  }

  /* ── 3D workload playback and verification ──────────────────────────── */

  function spinCard(id) {
    const card = state.cards[id];
    return card && card.spin ? card : null;
  }

  function spinModel(card) {
    return card.spin.models[card.spin.modelIndex] || card.spin.models[0];
  }

  function syncEvidenceButton(card) {
    if (!card || !card.evidenceBtn) return;
    const open = !!(card.evidence && card.evidence.open);
    card.evidenceBtn.textContent = open ? 'Hide evidence' : (card.evidenceLabel || 'View evidence');
    card.evidenceBtn.setAttribute('aria-expanded', String(open));
  }

  function setEvidenceLabel(card, label) {
    if (!card) return;
    card.evidenceLabel = label || 'View evidence';
    syncEvidenceButton(card);
  }

  function wireEvidence(card, id) {
    if (!card || !card.evidence || !card.evidenceBtn) return;
    card.evidenceBtn.addEventListener('click', () => {
      if (card.evidence.open) {
        card.evidence.open = false;
        card.evidenceBtn.focus({ preventScroll: true });
      } else {
        card.evidence.open = true;
        const summary = $('summary', card.evidence);
        if (summary) summary.focus({ preventScroll: true });
      }
      syncEvidenceButton(card);
    });
    card.evidence.addEventListener('toggle', () => {
      syncEvidenceButton(card);
      const summary = $('summary', card.evidence);
      // The closed summary is visually hidden, so do not strand focus on it.
      if (!card.evidence.open && summary && summary.contains(document.activeElement)) {
        card.evidenceBtn.focus({ preventScroll: false });
      }
    });
    card.evidence.addEventListener('keydown', (event) => {
      if (event.key !== 'Escape' || !card.evidence.open) return;
      event.preventDefault();
      card.evidence.open = false;
      card.evidenceBtn.focus({ preventScroll: false });
      syncEvidenceButton(card);
    });
    syncEvidenceButton(card);
  }

  function setVerdict(card, kind, title, detail) {
    if (!card || !card.verdict) return;
    card.verdict.className = 'verdict is-' + (kind || 'idle');
    if (card.verdictTitle) card.verdictTitle.textContent = title || '';
    if (card.verdictDetail) card.verdictDetail.textContent = detail || '';
  }

  function spinSay(card, text, kind, detail) {
    const verdictKind = kind === 'ok' ? 'pass'
      : kind === 'bad' ? 'fail'
        : (/^(Verifying|Running)/.test(text) ? 'running' : 'idle');
    setVerdict(card, verdictKind, text, detail);
    const el = card.spin && card.spin.status;
    if (!el) return;
    el.classList.toggle('is-ok', kind === 'ok');
    el.classList.toggle('is-bad', kind === 'bad');
  }

  function updateSpinFrameLabel(card, frame) {
    const spin = card.spin;
    if (spin.frameLabel) spin.frameLabel.textContent = frame + ' / ' + (spin.frames - 1);
    if (spin.scrub && String(spin.scrub.value) !== String(frame)) spin.scrub.value = String(frame);
  }

  function updateGoldenFrame(id, frame) {
    const card = spinCard(id);
    if (!card || !card.spin.goldenImg || !card.spin.golden) return;
    const spin = card.spin;
    const model = spinModel(card);
    const dir = model.framesDir || ('fixtures/' + model.id + '-spin/frames');
    const file = dir + '/' + String(frame).padStart(2, '0') + '.png';
    if (spin.goldenImg.getAttribute('src') !== file) spin.goldenImg.setAttribute('src', file);
    if (spin.goldenCap) {
      spin.goldenCap.textContent = 'Golden PNG · ' + model.label + ' · frame ' + frame;
    }
  }

  function resetSpinRunState(card) {
    setBadge(card, '', 'Not run');
    card.meta.textContent = '';
    card.observed.classList.remove('hash-list');
    card.observed.textContent = '—';
    card.ms.textContent = '—';
    card.detail.textContent = 'No run yet.';
    if (card.evidence) card.evidence.open = false;
    setEvidenceLabel(card, 'View evidence');
    Object.keys(card.counters).forEach((key) => {
      if (card.counters[key]) card.counters[key].textContent = '—';
    });
    setVerdict(card, 'idle', 'Ready to verify',
      'Play the loop or verify all ' + card.spin.frames +
      ' frames against the golden sequence.');
  }

  function resetCardRunState(card, id) {
    card.meta.textContent = 'Running…';
    card.observed.classList.remove('hash-list');
    card.observed.textContent = '—';
    card.ms.textContent = '—';
    card.detail.textContent = 'Run in progress. Evidence is replaced when this run completes.';
    if (card.evidence) card.evidence.open = false;
    if (card.summary) card.summary.hidden = true;
    if (card.snapTick) card.snapTick.textContent = '—';
    if (card.hashA) card.hashA.textContent = '—';
    if (card.hashB) card.hashB.textContent = '—';
    if (card.savedTick) card.savedTick.textContent = '—';
    if (card.snapshotBytes) card.snapshotBytes.textContent = '—';
    Object.keys(card.counters).forEach((key) => {
      if (card.counters[key]) card.counters[key].textContent = '—';
    });
    setEvidenceLabel(card, 'View evidence');
  }

  function selectSpinModel(id, modelId) {
    const card = spinCard(id);
    if (!card) return;
    const spin = card.spin;
    let index = -1;
    for (let i = 0; i < spin.models.length; i += 1) {
      if (spin.models[i].id === modelId) { index = i; break; }
    }
    if (index < 0 || index === spin.modelIndex) return;

    stopSpinPlayback(id);
    spin.modelIndex = index;
    spin.frame = 0;
    state.model = spin.models[index].id;
    if (spin.picker) {
      $$('[data-model]', spin.picker).forEach((btn) => {
        btn.setAttribute('aria-checked', String(btn.dataset.model === modelId));
      });
    }
    const model = spinModel(card);
    if (spin.modelName) spin.modelName.textContent = model.label;
    if (card.expected) card.expected.textContent = model.expectedSequence || '—';
    resetSpinRunState(card);
    setVerdict(card, 'idle', 'Ready to verify',
      'Selected ' + model.label + '. Play the loop or verify all ' + spin.frames +
      ' frames against its golden sequence.');
    setSpinParity('Not run', model.label, 'is-idle');
    updateSpinFrameLabel(card, 0);
    updateGoldenFrame(id, 0);
    syncInstrumentCurrency();
    loadSpinFixture(card, index);

    // Reset the canvas to the new model's frame 0 and pause playback.
    try { renderSpinFrame(id, 0); } catch (_) { /* fixture/device error surfaces on run */ }
  }

  function renderSpinFrame(id, frame) {
    const card = spinCard(id);
    if (!card || !state.instance) return null;
    const ex = state.instance.exports;
    const rc = ex.gpu_run_spin(card.spin.modelIndex >>> 0, frame);
    if (rc !== 0) {
      throw new RunError('SPIN_RUN_FAILED', 'gpu_run_spin() = 0',
        'frame ' + frame + ' returned ' + rc, '');
    }
    const stats = readStats(ex);
    fillCounters(card.counters, stats);
    let image = null;
    try { image = readFrame(ex); } catch (_) { image = null; }
    if (image) drawFrame(card.spin.canvas, image, false);
    updateSpinFrameLabel(card, frame);
    if (card.spin.golden) updateGoldenFrame(id, frame);
    return { stats: stats, frame: image };
  }

  function stopSpinPlayback(id) {
    const card = spinCard(id);
    if (!card) return;
    if (card.spin.timer) {
      window.clearInterval(card.spin.timer);
      card.spin.timer = 0;
    }
    card.spin.playing = false;
    if (card.spin.playBtn) {
      card.spin.playBtn.textContent = 'Play';
      card.spin.playBtn.setAttribute('aria-pressed', 'false');
    }
  }

  function stopAllSpins() {
    Object.keys(state.cards).forEach(stopSpinPlayback);
  }

  function toggleSpinPlayback(id) {
    const card = spinCard(id);
    if (!card || !state.ready) return;
    if (card.spin.playing) {
      stopSpinPlayback(id);
      return;
    }
    card.spin.playing = true;
    card.spin.playBtn.textContent = 'Pause';
    card.spin.playBtn.setAttribute('aria-pressed', 'true');
    const tick = () => {
      if (!card.spin.playing) return;
      const frame = card.spin.frame;
      try {
        renderSpinFrame(id, frame);
      } catch (err) {
        stopSpinPlayback(id);
        spinSay(card, 'Frame ' + frame + ' error ' + ((err && err.code) || 'RUN_FAILED'), 'bad',
          'Playback stopped. The device could not render this frame.');
        return;
      }
      card.spin.frame = (frame + 1) % card.spin.frames;
    };
    tick();
    card.spin.timer = window.setInterval(tick, 100);
  }

  async function fetchSpinFixture(model) {
    if (!model.fixture) {
      throw new RunError('FIXTURE_MISSING', 'model-spin fixture path', 'missing',
        'The manifest model ' + model.id + ' has no fixture field.');
    }
    let res;
    try {
      res = await fetch(model.fixture, { cache: 'no-store' });
    } catch (err) {
      throw new RunError('FIXTURE_FETCH', 'HTTP 200 for ' + model.fixture,
        'Network error: ' + err.message, '');
    }
    if (!res.ok) {
      throw new RunError('FIXTURE_HTTP_' + res.status, 'HTTP 200 for ' + model.fixture,
        'HTTP ' + res.status, 'The golden fixture is not deployed with this build.');
    }
    const json = await res.json();
    if (!json || !Array.isArray(json.frames) || !json.frames.length) {
      throw new RunError('FIXTURE_FORMAT', 'a frames array', 'missing frames',
        'The ' + model.id + ' fixture has no frame hashes.');
    }
    return json;
  }

  function loadSpinFixture(card, index) {
    const spin = card.spin;
    const model = spin.models[index];
    const token = (spin.fixtureToken += 1);
    if (spin.fixtures[model.id]) return Promise.resolve(spin.fixtures[model.id]);
    return fetchSpinFixture(model).then((json) => {
      spin.fixtures[model.id] = json;
      // Only refresh the visible status if this model is still selected.
      if (spin.modelIndex === index && spin.fixtureToken === token) {
        const expected = String(model.expectedSequence || '').toLowerCase();
        const pin = String(json.sequence_rgba_sha256 || '').toLowerCase();
        if (expected && pin && expected !== pin) {
          setBadge(card, 'fail', '✗ ERROR');
          spinSay(card, 'Fixture sequence mismatch', 'bad',
            'The golden fixture is not the one pinned by this manifest; verification would be refused.');
          setEvidenceLabel(card, 'Inspect failure evidence');
        }
      }
      return json;
    }).catch((err) => {
      if (spin.modelIndex === index && spin.fixtureToken === token) {
        setBadge(card, 'fail', '✗ ERROR');
        spinSay(card, 'Fixture error ' + ((err && err.code) || 'FIXTURE'), 'bad',
          'The golden fixture is not available; verification cannot establish a match.');
        setEvidenceLabel(card, 'Inspect failure evidence');
      }
      return null;
    });
  }

  async function fixtureFor(card) {
    const spin = card.spin;
    const model = spinModel(card);
    if (!spin.fixtures[model.id]) {
      const json = await fetchSpinFixture(model);
      spin.fixtures[model.id] = json;
    }
    return spin.fixtures[model.id];
  }

  async function runSpinVerification(card, id) {
    const model = spinModel(card);
    spinSay(card, 'Verifying 0/' + card.spin.frames, null,
      model.label + ' · rendering frames and comparing SHA-256.');
    setSpinParity('Verifying', model.label, 'is-idle');
    const fixture = await fixtureFor(card);
    const ex = state.instance.exports;
    const test = card.test;

    // The gate is the full declared loop. The manifest, the golden fixture and
    // the wasm device must agree exactly; never narrow verification to the
    // shortest of the three.
    const declaredFrames = Number(test.frames);
    const fixtureFrames = fixture.frames.length;
    const deviceFrames = ex.gpu_spin_frames() >>> 0;
    const declaredModels = Array.isArray(test.models) ? test.models.length : 1;
    const deviceModels = ex.gpu_spin_models() >>> 0;
    if (declaredFrames !== fixtureFrames || declaredFrames !== deviceFrames) {
      throw new RunError('SPIN_FRAME_COUNT_MISMATCH',
        'manifest.frames == fixture.frames == gpu_spin_frames()',
        'manifest ' + declaredFrames + ' · fixture ' + fixtureFrames + ' · device ' + deviceFrames,
        'The manifest, the golden fixture and the wasm device disagree on the ' +
        'frame count. Verification is refused rather than narrowed to a subset.');
    }
    if (declaredModels !== deviceModels || card.spin.modelIndex >= deviceModels) {
      throw new RunError('SPIN_MODEL_COUNT_MISMATCH',
        'manifest.models.length == gpu_spin_models()',
        'manifest ' + declaredModels + ' · device ' + deviceModels +
          ' · selected ' + card.spin.modelIndex,
        'The manifest and the wasm device disagree on the model registry.');
    }
    const total = declaredFrames;

    const expectedSequence = String(model.expectedSequence || '').toLowerCase();
    const fixtureSequence = String(fixture.sequence_rgba_sha256 || '').toLowerCase();
    if (!expectedSequence || expectedSequence !== fixtureSequence) {
      throw new RunError('SPIN_SEQUENCE_MISMATCH',
        expectedSequence || '(manifest expectedSequence)',
        fixtureSequence || '(fixture sequence_rgba_sha256)',
        'The ' + model.label + ' fixture sequence pin does not match the ' +
        'manifest; the golden set is not the one this build was verified against.');
    }
    if (card.expected) card.expected.textContent = model.expectedSequence;

    const expected = fixture.frames.map((entry) =>
      String(entry && entry.raw_sha256 ? entry.raw_sha256 : '').toLowerCase());

    stopSpinPlayback(id);
    const t0 = performance.now();
    const hashes = [];
    const perFrame = [];
    let stats = readStats(ex);
    let lastFrame = null;
    let firstFail = null;

    for (let frame = 0; frame < total; frame += 1) {
      const start = performance.now();
      const rc = ex.gpu_run_spin(card.spin.modelIndex >>> 0, frame);
      const ms = performance.now() - start;
      if (rc !== 0) {
        throw new RunError('SPIN_RUN_FAILED', 'gpu_run_spin() = 0',
          'frame ' + frame + ' returned ' + rc, '');
      }
      const hash = readHash(ex);
      hashes.push(hash);
      stats = readStats(ex);
      try { lastFrame = readFrame(ex); } catch (_) { /* keep previous frame */ }
      perFrame.push({ frame: frame, ms: ms, hash: hash });

      if (lastFrame && (frame === 0 || frame === total - 1 || frame % 10 === 9)) {
        try { drawFrame(card.spin.canvas, lastFrame, false); } catch (_) { /* preview only */ }
      }
      card.spin.frame = frame;
      updateSpinFrameLabel(card, frame);
      if (card.spin.golden) updateGoldenFrame(id, frame);

      if (hash !== expected[frame]) {
        firstFail = { frame: frame, expected: expected[frame], observed: hash };
        break;
      }
      if (frame % 4 === 3 || frame === total - 1) {
        spinSay(card, 'Verifying ' + (frame + 1) + '/' + total, null,
          model.label + ' · rendering frames and comparing SHA-256.');
      }
      if (frame % 4 === 3) {
        await new Promise((resolve) => window.setTimeout(resolve, 0));
      }
    }

    const matched = firstFail ? hashes.length - 1 : hashes.length;
    return {
      pass: !firstFail && matched === total && total > 0,
      hostMs: performance.now() - t0,
      hashes: hashes,
      expected: expected,
      stats: stats,
      frame: lastFrame,
      perFrame: perFrame,
      matched: matched,
      total: total,
      firstFail: firstFail,
      sequence: fixture.sequence_rgba_sha256 || model.expectedSequence || '',
      model: model
    };
  }

  function applySpinResult(card, result) {
    const model = result.model || spinModel(card);
    setBadge(card, result.pass ? 'pass' : 'fail', result.pass ? '✓ PASS' : '✗ FAIL');
    card.meta.textContent = result.pass ? 'Verified · ' + model.label : 'Mismatch';
    card.ms.textContent = result.hostMs.toFixed(1) + ' ms · ' + result.total + ' frames';

    if (result.frame) {
      try { drawFrame(card.spin.canvas, result.frame, false); } catch (_) { /* keep preview */ }
    }

    card.observed.classList.remove('hash-list');
    card.observed.textContent = '';
    if (result.pass) {
      setVerdict(card, 'pass', result.total + '/' + result.total + ' frames match',
        'All ' + result.total + ' ' + card.test.width + ' × ' + card.test.height +
        ' frames match the golden sequence for ' + model.label + '.');
      setEvidenceLabel(card, 'View evidence');
      card.observed.textContent = '✓ ' + result.total + '/' + result.total + ' frames match';
    } else {
      const fail = result.firstFail || { frame: '—', expected: '—', observed: '—' };
      setVerdict(card, 'fail', 'Frame ' + fail.frame + ' does not match',
        result.matched + '/' + result.total + ' frames matched · ' + model.label +
        '. Expected and observed hashes are in Evidence.');
      setEvidenceLabel(card, 'Inspect mismatch evidence');
      card.observed.classList.add('hash-list');
      ['✗ frame ' + fail.frame,
        'expected ' + (fail.expected || '—'),
        'observed ' + (fail.observed || '—')].forEach((line) => {
        const row = document.createElement('div');
        row.textContent = line;
        card.observed.appendChild(row);
      });
    }

    fillCounters(card.counters, result.stats);

    let detail = '';
    if (card.test.description) detail += '<p>' + escapeHtml(card.test.description) + '</p>';
    detail += '<p>' + escapeHtml(model.label) + ' · raw RGBA SHA-256 per frame, ' +
      card.test.width + '×' + card.test.height + ', 10 fps loop. Transparent alpha; ' +
      'the checkerboard is a viewer matte, not rendered pixels.</p>';
    if (result.sequence) {
      detail += '<p>Golden sequence pin: ' + escapeHtml(result.sequence) + '</p>';
    }
    detail += '<p>Fixture: ' + escapeHtml(model.fixture || '—') + '</p>';
    detail += '<p>Host wall time: ' + result.hostMs.toFixed(1) +
      ' ms for the complete ' + result.total + '-frame verification (JavaScript ' +
      'performance.now, this browser). Simulated device cycles: ' +
      fmtInt(result.stats.cycles) + ' (virtual, not wall time).</p>';
    const sample = result.perFrame.slice(0, 3);
    if (sample.length) {
      detail += '<p>First frames, host time: ' + sample.map((f) =>
        'frame ' + f.frame + ': ' + f.ms.toFixed(1) + ' ms').join(' · ') + '</p>';
    }
    detail += '<p>Stats parity: ' + (Number(result.stats.parity) >= 0.5 ? '1 (renderer agrees)' : '0') +
      ' · draws ' + fmtInt(result.stats.draws) +
      ' · vertices ' + fmtInt(result.stats.vertices) +
      ' · bytes written ' + fmtInt(result.stats.bytesWritten) + '</p>';
    if (result.firstFail) {
      detail += '<p><strong>First mismatch at frame ' + escapeHtml(String(result.firstFail.frame)) +
        '</strong></p><p>Expected: ' + escapeHtml(result.firstFail.expected) +
        '</p><p>Observed: ' + escapeHtml(result.firstFail.observed) + '</p>';
    }
    card.detail.innerHTML = detail;
  }

  function setBadge(card, kind, text) {
    card.badge.className = 'badge' + (kind ? ' ' + kind : '');
    card.badge.textContent = text;
  }

  function fillCounters(nodes, stats) {
    if (!nodes) return;
    if (nodes.draws) nodes.draws.textContent = fmtInt(stats.draws);
    if (nodes.instances) nodes.instances.textContent = fmtInt(stats.instances);
    if (nodes.vertices) nodes.vertices.textContent = fmtInt(stats.vertices);
    if (nodes.fragments) nodes.fragments.textContent = fmtInt(stats.fragments);
    if (nodes.cycles) nodes.cycles.textContent = fmtInt(stats.cycles);
  }

  function setBusyUI() {
    const busy = state.busy;
    $$('[data-run], [data-play], [data-model], [data-scrub], [data-workload], #runAll, [data-action]').forEach((btn) => {
      btn.disabled = busy;
    });
    if (!busy) {
      state.cards && Object.keys(state.cards).forEach((id) => {
        const card = state.cards[id];
        if (card && card.runBtn) card.runBtn.disabled = false;
        if (card && card.spin && card.spin.playBtn) card.spin.playBtn.disabled = false;
      });
    }
  }

  function setRunStatus(text) {
    const el = $('#runStatus');
    if (el) el.textContent = text;
  }

  async function runTest(id) {
    if (!state.ready || state.busy) return;
    const card = state.cards[id];
    if (!card) return;
    if (state.workload !== id) selectWorkload(id);
    const expected = expectedFor(id);
    state.busy = true;
    setBusyUI();
    if (card.spin) {
      resetSpinRunState(card);
      setVerdict(card, 'running', 'Running ' + (card.test.label || id),
        'Preparing the ' + (card.test.frames || 50) + '-frame verification.');
    } else {
      resetCardRunState(card, id);
      setVerdict(card, 'running', 'Running ' + (card.test.label || id),
        id === 'checkers'
          ? 'Rendering and hashing three full ' + card.test.width + ' × ' + card.test.height + ' frames.'
          : id === 'snapshot'
            ? 'Saving a Checkers session at tick 20 and resuming it through tick 40.'
            : 'Rendering and hashing one ' + card.test.width + ' × ' + card.test.height + ' frame.');
    }
    setEvidenceLabel(card, 'View evidence');
    setBadge(card, 'running', 'Running');
    card.meta.textContent = card.spin ? '' : 'Running…';
    setRunStatus((card.test.label || id) + ' running…');
    markInstrumentsRunning(card.test.label || id);
    try {
      let result;
      if (id === 'reference') {
        const raw = runReferenceRaw();
        if (!raw.ok) {
          throw new RunError('REFERENCE_RUN_FAILED', 'gpu_run_reference() = 0', 'returned ' + raw.rc,
            'Raw run: ' + JSON.stringify({ rc: raw.rc, hash: raw.hash }));
        }
        if (!raw.frame) {
          throw new RunError('FRAME_UNAVAILABLE', 'Readable RGBA frame', 'gpu_frame_len() was too small',
            'Frame could not be read after gpu_run_reference().');
        }
        const pass = raw.hash !== '' && expected.length > 0 && hashEquals(raw.hash, expected[0]);
        result = {
          pass: pass,
          hostMs: raw.hostMs,
          hashes: [raw.hash],
          expected: expected,
          stats: raw.stats,
          frame: raw.frame,
          perFrame: [{ frame: 0, ms: raw.hostMs, hash: raw.hash }],
          error: pass ? null : {
            code: 'REFERENCE_HASH_MISMATCH', expected: expected[0] || '—', observed: raw.hash || '(empty)'
          }
        };
      } else if (id === 'checkers') {
        if (expected.length !== 3) {
          throw new RunError('FIXTURE_MISSING', 'Three pinned hashes in manifest.tests',
            expected.length + ' found', 'The checkers test needs three expected hashes.');
        }
        const raw = runCheckersRaw([0, 1, 2]);
        if (!raw.ok) {
          throw new RunError('CHECKERS_RUN_FAILED', 'gpu_run_checkers() = 0',
            'frame ' + raw.failedFrame + ' returned ' + raw.rc,
            'Raw hashes: ' + JSON.stringify(raw.hashes));
        }
        if (!raw.frame) {
          throw new RunError('FRAME_UNAVAILABLE', 'Readable RGBA frame', 'gpu_frame_len() was too small',
            'Frame could not be read after gpu_run_checkers(2).');
        }
        const results = raw.hashes.map((h, i) => hashEquals(h, expected[i]));
        const pass = results.length === 3 && results.every(Boolean);
        result = {
          pass: pass,
          hostMs: raw.hostMs,
          hashes: raw.hashes,
          expected: expected,
          stats: raw.stats,
          frame: raw.frame,
          perFrame: raw.perFrame,
          error: pass ? null : {
            code: 'CHECKERS_HASH_MISMATCH', expected: expected.join(', '), observed: raw.hashes.join(', ')
          }
        };
      } else if (id === 'snapshot') {
        result = runSnapshotRaw();
      } else if (card.spin) {
        result = await runSpinVerification(card, id);
      } else {
        throw new RunError('TEST_UNSUPPORTED', 'reference, checkers, snapshot or gem-spin', id,
          'No runner is wired for this manifest test.');
      }

      if (card.spin) applySpinResult(card, result);
      else if (id === 'snapshot') applySnapshotResult(card, result);
      else applyResult(card, id, result);
      state.lastRun = Object.assign({ id: id, label: card.test.label || id }, result);
      if (card.spin) state.lastRun.model = spinModel(card).id;
      state.lastRun.scope = card.spin ? result.total + ' frames'
        : (id === 'checkers' ? '3 full frames'
          : id === 'snapshot' ? 'store/restore drill' : '1 frame');
      state.lastRun.at = Date.now();
      updateInstruments(state.lastRun);
      syncInstrumentCurrency();
      setRunStatus((card.test.label || id) + ': ' + (result.pass ? 'PASS' : 'FAIL') +
        ' · ' + result.hostMs.toFixed(1) + ' ms host for ' + state.lastRun.scope);
    } catch (err) {
      if (card.spin) {
        spinSay(card, 'Error ' + ((err && err.code) || 'UNEXPECTED'), 'bad');
        setSpinParity('ERROR', spinModel(card).label, 'is-fail');
      }
      applyRunError(card, id, err);
      markInstrumentsStale((card.test.label || id) + ' error');
      setRunStatus((card.test.label || id) + ': error ' + (err.code || 'UNEXPECTED'));
    } finally {
      state.busy = false;
      setBusyUI();
      if (state.ready) refreshHealth();
    }
  }

  function RunError(code, expected, observed, detail) {
    this.name = 'RunError';
    this.code = code;
    this.expected = expected;
    this.observed = observed;
    this.detail = detail || '';
  }
  RunError.prototype = Object.create(Error.prototype);
  RunError.prototype.constructor = RunError;

  function applyResult(card, id, result) {
    const frames = id === 'checkers' ? 3 : 1;
    const matched = result.hashes.filter((hash, index) => hashEquals(hash, result.expected[index])).length;
    setBadge(card, result.pass ? 'pass' : 'fail',
      result.pass ? '✓ PASS' : '✗ FAIL');
    card.meta.textContent = result.pass ? 'Verified' : 'Mismatch';
    card.ms.textContent = result.hostMs.toFixed(1) + ' ms · ' + frames +
      (frames === 1 ? ' frame' : ' frames');

    const observedEl = card.observed;
    observedEl.textContent = '';
    if (id === 'checkers') {
      observedEl.classList.add('hash-list');
      result.hashes.forEach((h, i) => {
        const row = document.createElement('div');
        const ok = hashEquals(h, result.expected[i]);
        row.textContent = (ok ? '✓ ' : '✗ ') + h;
        observedEl.appendChild(row);
      });
    } else {
      observedEl.classList.remove('hash-list');
      observedEl.textContent = (result.pass ? '✓ ' : '✗ ') + (result.hashes[0] || '—');
    }

    fillCounters(card.counters, result.stats);
    if (result.frame) {
      try {
        if (id === 'checkers') drawCheckersCrop(card.canvas, result.frame);
        else drawFrame(card.canvas, result.frame, false);
      } catch (err) {
        card.detail.textContent = 'Frame render failed: ' + err.message;
      }
    }

    if (result.pass) {
      if (id === 'checkers') {
        setVerdict(card, 'pass', '3/3 full frames match',
          'All three ' + card.test.width + ' × ' + card.test.height +
          ' SHA-256 frames match. The preview is a cropped board; it is not the hashed area.');
      } else {
        setVerdict(card, 'pass', 'Single frame matches',
          'The ' + card.test.width + ' × ' + card.test.height +
          ' frame hash matches the pinned FNV-1a 64 value.');
      }
      setEvidenceLabel(card, 'View evidence');
    } else {
      if (id === 'checkers') {
        setVerdict(card, 'fail', matched + '/3 full frames match',
          'At least one full ' + card.test.width + ' × ' + card.test.height +
          ' frame differs. Expected and observed hashes are in Evidence.');
      } else {
        setVerdict(card, 'fail', 'Reference hash mismatch',
          'The rendered frame did not match the pinned hash. Expected and observed values are in Evidence.');
      }
      setEvidenceLabel(card, 'Inspect mismatch evidence');
    }

    let detail = '';
    if (card.test.description) detail += '<p>' + escapeHtml(card.test.description) + '</p>';
    detail += '<p>Hash: ' + escapeHtml(String(card.test.hash || 'fnv1a64').toUpperCase()) +
      ' · Frame ' + card.test.width + '×' + card.test.height + '</p>';
    detail += '<p><strong>Expected ' + (id === 'checkers' ? 'full-frame hashes' : 'hash') + '</strong><br>' +
      result.expected.map((h) => escapeHtml(h)).join('<br>') + '</p>';
    detail += '<p><strong>Observed ' + (id === 'checkers' ? 'full-frame hashes' : 'hash') + '</strong><br>' +
      result.hashes.map((h) => escapeHtml(h)).join('<br>') + '</p>';
    if (id === 'checkers') {
      const crop = $('.preview-cap', card.el);
      detail += '<p>Frames 0/1/2 (initial, first move, second move). The canvas shows a ' +
        '128×128 board crop of frame 2, upscaled; all three hashes cover the full ' +
        card.test.width + '×' + card.test.height + ' frame.' +
        (crop ? ' The same crop explanation is shown beside the preview.' : '') + '</p>';
      detail += '<p>Per-frame host time: ' + result.perFrame.map((f) =>
        'frame ' + f.frame + ': ' + f.ms.toFixed(1) + ' ms').join(' · ') + '</p>';
    }
    detail += '<p>Host wall time: ' + result.hostMs.toFixed(1) +
      ' ms for ' + frames + (frames === 1 ? ' frame' : ' full frames') +
      ' (JavaScript performance.now). Simulated device cycles: ' +
      fmtInt(result.stats.cycles) + ' (virtual, not wall time).</p>';
    detail += '<p>Stats parity: ' + (Number(result.stats.parity) >= 0.5 ? '1 (renderer agrees)' : '0') +
      ' · bytes written ' + fmtInt(result.stats.bytesWritten) +
      ' · texture samples ' + fmtInt(result.stats.textureSamples) + '</p>';
    card.detail.innerHTML = detail;
    setRunStatus((card.test.label || id) + ': ' + (result.pass ? 'PASS' : 'FAIL'));
    if (!result.pass) {
      setBadge(card, 'fail', '✗ FAIL');
    }
  }

  function applySnapshotResult(card, result) {
    const matchedA = hashEquals(result.hashA, result.expected);
    const matchedB = hashEquals(result.hashB, result.expected);
    setBadge(card, result.pass ? 'pass' : 'fail', result.pass ? '✓ PASS' : '✗ FAIL');
    card.meta.textContent = result.pass ? 'Verified' : 'Mismatch';
    card.ms.textContent = result.hostMs.toFixed(1) + ' ms · 3 steps';
    card.savedTick.textContent = String(result.savedTick);
    card.snapshotBytes.textContent = fmtInt(result.snapshotLen) + ' bytes';
    card.observed.innerHTML =
      '<span class="hash-value">' + (matchedA ? '✓ ' : '✗ ') + escapeHtml(result.hashA) + '</span><br>' +
      '<span class="hash-value">' + (matchedB ? '✓ ' : '✗ ') + escapeHtml(result.hashB) + '</span>';
    if (card.summary) card.summary.hidden = false;
    if (card.snapTick) card.snapTick.textContent = '40 · saved ' + result.savedTick;
    if (card.hashA) card.hashA.textContent = result.hashA;
    if (card.hashB) card.hashB.textContent = result.hashB;
    fillCounters(card.counters, result.stats);
    if (result.frame) {
      try { drawCheckersCrop(card.canvas, result.frame); } catch (err) {
        card.detail.textContent = 'Frame render failed: ' + err.message;
      }
    }
    if (result.pass) {
      setVerdict(card, 'pass', 'Restored continuation matches',
        'Tick 40 after restore matched hash A and the pinned tick-40 hash. The session resumed from the saved tick-20 state, not a tick-0 rebuild.');
      setEvidenceLabel(card, 'View evidence');
    } else {
      setVerdict(card, 'fail', 'Restore continuation mismatch',
        'Hash A and hash B did not both match the pinned tick-40 continuation. Expected and observed values are in Evidence.');
      setEvidenceLabel(card, 'Inspect mismatch evidence');
    }

    let detail = '<p>' + escapeHtml(card.test.description || '') + '</p>';
    detail += '<ol class="snapshot-timeline">';
    result.operations.forEach((entry) => {
      detail += '<li><strong>' + escapeHtml(entry.label) + '</strong> · tick ' +
        escapeHtml(String(entry.tick)) +
        (entry.hash ? '<br><span class="hash-value">' + escapeHtml(entry.hash) + '</span>' : '') +
        (entry.bytes ? '<br>Snapshot: ' + fmtInt(entry.bytes) + ' bytes' : '') + '</li>';
    });
    detail += '</ol>';
    detail += '<p><strong>Expected tick-40 continuation</strong><br><span class="hash-value">' +
      escapeHtml(result.expected) + '</span></p>';
    detail += '<p><strong>Hash A · forward</strong><br><span class="hash-value">' +
      escapeHtml(result.hashA) + '</span></p>';
    detail += '<p><strong>Hash B · after restore</strong><br><span class="hash-value">' +
      escapeHtml(result.hashB) + '</span></p>';
    detail += '<p>Saved tick ' + escapeHtml(String(result.savedTick)) +
      ' · restored tick ' + escapeHtml(String(result.restoredTick)) +
      ' · snapshot ' + fmtInt(result.snapshotLen) + ' bytes. ' +
      'The restored frame hash at tick 20 was ' +
      (result.restoredHash === result.hash20 ? 'reproduced exactly' : 'different from the saved frame') + '.</p>';
    detail += '<p>Host wall time: ' + result.hostMs.toFixed(1) +
      ' ms for the complete store/restore drill (JavaScript performance.now). ' +
      'Simulated device cycles: ' + fmtInt(result.stats.cycles) + ' (virtual, not wall time).</p>';
    detail += '<p>Stats parity: ' + (Number(result.stats.parity) >= 0.5 ? '1 (renderer agrees)' : '0') +
      ' · bytes written ' + fmtInt(result.stats.bytesWritten) + '</p>';
    card.detail.innerHTML = detail;
    setRunStatus((card.test.label || 'snapshot') + ': ' + (result.pass ? 'PASS' : 'FAIL'));
  }

  function applyRunError(card, id, err) {
    const code = (err && err.code) || 'UNEXPECTED';
    setBadge(card, 'fail', '✗ ERROR');
    setVerdict(card, 'fail', 'Run failed · ' + code,
      (err && err.observed ? String(err.observed) : err && err.message ? err.message : 'Unknown error') +
      '. Expected and observed values are in Evidence.');
    setEvidenceLabel(card, 'Inspect failure evidence');
    card.meta.textContent = 'Error ' + code;
    if (card.summary) card.summary.hidden = true;
    card.observed.classList.remove('hash-list');
    card.observed.textContent = '✗ ' + (err && err.observed ? err.observed : err.message || 'unknown error');
    card.detail.innerHTML = '<p>' + escapeHtml(err && err.message || 'Test failed.') + '</p>' +
      '<p>Code: ' + escapeHtml(code) + '</p>' +
      (err && err.expected ? '<p>Expected: ' + escapeHtml(err.expected) + '</p>' : '') +
      (err && err.observed ? '<p>Observed: ' + escapeHtml(err.observed) + '</p>' : '') +
      (err && err.detail ? '<p>' + escapeHtml(err.detail) + '</p>' : '');
    const retry = document.createElement('button');
    retry.type = 'button';
    retry.className = 'btn compact retry-btn';
    retry.textContent = 'Retry run';
    retry.addEventListener('click', () => runTest(id));
    card.detail.appendChild(retry);
  }

  async function runAllTests() {
    if (!state.ready || state.busy) return;
    selectScreen('tests', { focusHeading: true });
    const tests = ((state.manifest && state.manifest.tests) || [])
      .slice()
      .sort((a, b) => (b.kind === 'spin' ? 1 : 0) - (a.kind === 'spin' ? 1 : 0));
    const outcomes = [];
    for (const test of tests) {
      if (!state.cards[test.id]) continue;
      await runTest(test.id);
      const card = state.cards[test.id];
      outcomes.push((card.test.label || test.id) + ' ' +
        (card.badge && /PASS/.test(card.badge.textContent) ? 'PASS' : 'FAIL'));
    }
    setRunStatus('Run all complete · ' + outcomes.join(' · '));
  }

  /* ── Instruments ────────────────────────────────────────────────────── */

  function gaugeMarkup() {
    return '<svg viewBox="0 0 80 80" aria-hidden="true" focusable="false">' +
      '<circle class="track" cx="40" cy="40" r="' + GAUGE_R + '" ' +
        'transform="rotate(135 40 40)" stroke-dasharray="' + GAUGE_ARC.toFixed(2) + ' ' + GAUGE_C.toFixed(2) + '"/>' +
      '<circle class="fill" cx="40" cy="40" r="' + GAUGE_R + '" ' +
        'transform="rotate(135 40 40)" stroke-dasharray="0 ' + GAUGE_C.toFixed(2) + '"/>' +
    '</svg>' +
    '<div class="gauge-read"><b data-val>—</b><span data-unit></span></div>' +
    '<div class="gauge-name"></div><div class="gauge-sub" data-sub>No run</div>';
  }

  function buildInstruments() {
    const hosts = [
      { el: $('#railGauges'), store: gauges.rail, prefix: 'rail' },
      { el: $('#flightGauges'), store: gauges.flight, prefix: 'flight' }
    ];
    hosts.forEach((host) => {
      if (!host.el) return;
      host.el.textContent = '';
      GAUGE_DEFS.forEach((def) => {
        const wrap = document.createElement('div');
        wrap.className = 'gauge is-idle';
        wrap.dataset.gauge = def.id;
        wrap.setAttribute('role', 'meter');
        wrap.setAttribute('aria-label', def.name);
        wrap.setAttribute('aria-valuemin', '0');
        wrap.setAttribute('aria-valuemax', '100');
        wrap.setAttribute('aria-valuenow', '0');
        wrap.setAttribute('aria-valuetext', 'No run yet');
        wrap.innerHTML = gaugeMarkup();
        $('.gauge-name', wrap).textContent = def.name;
        host.el.appendChild(wrap);
        host.store[def.id] = {
          el: wrap,
          fill: $('.fill', wrap),
          val: $('[data-val]', wrap),
          unit: $('[data-unit]', wrap),
          sub: $('[data-sub]', wrap)
        };
        $('.fill', wrap).dataset.key = host.prefix;
      });
    });

    const buildCounters = (host, store) => {
      if (!host) return;
      host.textContent = '';
      COUNTER_KEYS.forEach((key) => {
        const wrap = document.createElement('div');
        wrap.innerHTML = '<dt>' + key.name + (key.note ? ' <span class="sr-only">(' + key.note + ')</span>' : '') +
          '</dt><dd data-c="' + key.id + '">—</dd>';
        host.appendChild(wrap);
        store[key.id] = $('[data-c="' + key.id + '"]', wrap);
      });
    };
    buildCounters($('#railCounters'), counterNodes.rail);
    buildCounters($('#flightCounters'), counterNodes.flight);
  }

  function setGauge(store, id, ratio, readout, unit, sub, ariaText, stateClass) {
    const g = store[id];
    if (!g) return;
    const clamped = Math.max(0, Math.min(1, ratio));
    g.fill.style.strokeDasharray = (GAUGE_ARC * clamped).toFixed(2) + ' ' + GAUGE_C.toFixed(2);
    g.val.textContent = readout;
    g.unit.textContent = unit || '';
    g.sub.textContent = sub || '';
    g.el.setAttribute('aria-valuenow', String(Math.round(clamped * 100)));
    g.el.setAttribute('aria-valuetext', ariaText);
    g.el.classList.remove('is-idle', 'is-fail');
    if (stateClass) g.el.classList.add(stateClass);
  }

  function setSpinParity(status, label, stateClass) {
    [gauges.rail, gauges.flight].forEach((store) => {
      setGauge(store, 'parity', 0, status, '', label, status + ' · ' + label, stateClass);
    });
    const summary = $('#flightSummary');
    if (summary) summary.textContent = status + ' · ' + label;
  }

  function modelLabel(id) {
    const spin = state.tests['model-spin'];
    const models = spin && Array.isArray(spin.models) ? spin.models : [];
    const model = models.filter((m) => m && m.id === id)[0];
    return model ? (model.label || model.id) : id;
  }

  function runDisplayName(run) {
    if (!run) return 'No run yet';
    let name = run.label || run.id || 'Test';
    if (run.model) name += ' · ' + modelLabel(run.model);
    return name;
  }

  function selectionName() {
    if (state.workload === 'model-spin' && state.model) {
      return '3D Workloads · ' + modelLabel(state.model);
    }
    const test = state.tests[state.workload];
    return test ? (test.label || test.id) : (state.workload || 'workload');
  }

  function runMatchesSelection(run) {
    if (!run) return false;
    if (run.id !== state.workload) return false;
    if (run.id === 'model-spin' && run.model && run.model !== state.model) return false;
    return true;
  }

  function markInstrumentsRunning(label) {
    const live = $('#instrLive');
    if (live) live.textContent = 'Running';
    const foot = $('#instrFoot');
    if (foot) foot.textContent = 'Measuring ' + label + ' now. Values update when the run completes.';
    const summary = $('#flightSummary');
    if (summary) summary.textContent = 'Running · ' + label;
  }

  function markInstrumentsStale(reason) {
    const live = $('#instrLive');
    if (live) live.textContent = 'Prior run';
    const foot = $('#instrFoot');
    const run = state.lastRun;
    if (foot) {
      foot.textContent = run
        ? 'Prior run: ' + runDisplayName(run) + (run.scope ? ' · ' + run.scope : '') +
          '. Not the current selection (' + (reason || selectionName()) + '). Run to refresh. ' +
          'Host ' + run.hostMs.toFixed(1) + ' ms; ' + fmtInt(run.stats.cycles) +
          ' simulated cycles (virtual).'
        : 'No run yet. Run ' + selectionName() + ' to populate the instruments.';
    }
    const summary = $('#flightSummary');
    if (summary) summary.textContent = 'Prior run' + (run ? ' · ' + runDisplayName(run) : '');
  }

  function syncInstrumentCurrency() {
    const run = state.lastRun;
    if (!run) {
      markInstrumentsStale(selectionName());
      return;
    }
    if (!runMatchesSelection(run)) {
      markInstrumentsStale(selectionName());
      return;
    }
    const live = $('#instrLive');
    if (live) live.textContent = 'Current run';
    const foot = $('#instrFoot');
    if (foot) {
      foot.textContent = 'Current run: ' + runDisplayName(run) +
        (run.scope ? ' · ' + run.scope : '') + ' · host ' + run.hostMs.toFixed(1) +
        ' ms (wall time). ' + fmtInt(run.stats.cycles) +
        ' simulated cycles are virtual, not wall time.';
    }
  }

  function updateInstruments(run) {
    if (!run || !run.stats) return;
    const stats = run.stats;
    const w = run.frame ? run.frame.w : (run.stats.width || 0);
    const h = run.frame ? run.frame.h : (run.stats.height || 0);
    const pixels = w && h ? w * h : 0;
    const frameBytes = pixels * 4;

    // bytes_written / 4 ÷ frame pixels: multiple draws can overdraw, so this
    // ratio can exceed 100%. Shown as "Overdraw", same derivation as before.
    const coverage = pixels ? (stats.bytesWritten / 4) / pixels : 0;
    const trafficBytes = stats.bytesWritten + stats.textureSamples;
    const trafficRatio = frameBytes ? trafficBytes / frameBytes : 0;
    const velocity = Math.max(0, Math.min(1, run.hostMs / FRAME_BUDGET_MS));
    const parity = Number(stats.parity) >= 0.5 && run.pass !== false;

    [gauges.rail, gauges.flight].forEach((store) => {
      setGauge(store, 'coverage', coverage,
        (coverage * 100).toFixed(1) + '%', 'of frame px',
        coverage.toFixed(2) + '× frame pixels',
        'Overdraw ' + coverage.toFixed(2) + ' times frame pixels, ' +
          (pixels ? fmtBytes(stats.bytesWritten) + ' written / ' + fmtBytes(frameBytes) : 'no frame'));
      setGauge(store, 'traffic', trafficRatio,
        fmtBytes(trafficBytes), '',
        trafficRatio.toFixed(2) + '× frame',
        'Traffic ' + fmtBytes(trafficBytes) + ', ' + trafficRatio.toFixed(2) + ' times one frame buffer');
      setGauge(store, 'velocity', velocity,
        run.hostMs.toFixed(1), 'ms host',
        fmtInt(stats.cycles) + ' cycles',
        'Host ' + run.hostMs.toFixed(1) + ' milliseconds, ' + fmtInt(stats.cycles) + ' simulated cycles');
      setGauge(store, 'parity', parity ? 1 : 0,
        parity ? 'PASS' : 'FAIL', '',
        parity ? 'renderer + host agree' : 'check failed',
        'Parity ' + (parity ? 'pass' : 'fail'),
        parity ? '' : 'is-fail');
      // Spark a zero arc for FAIL rather than a full green arc.
      if (!parity) {
        const g = store.parity;
        if (g) g.fill.style.strokeDasharray = '0 ' + GAUGE_C.toFixed(2);
      }
    });

    fillCounters(counterNodes.rail, stats);
    fillCounters(counterNodes.flight, stats);

    const summary = $('#flightSummary');
    if (summary) {
      summary.textContent = 'Over ' + (coverage * 100).toFixed(0) + '% · T ' + fmtBytes(trafficBytes) +
        ' · ' + (parity ? 'PASS' : 'FAIL') + ' · ' + run.hostMs.toFixed(1) + ' ms';
    }
    syncInstrumentCurrency();
  }

  /* ── Panel wiring ───────────────────────────────────────────────────── */

  function closeReadInfo(options) {
    const button = $('#readInfoBtn');
    const panel = $('#readInfoPanel');
    if (!panel || panel.hidden) return;
    const restoreFocus = !options || options.restoreFocus !== false;
    const focusedInside = panel.contains(document.activeElement);
    // Move focus out before hiding the panel so the browser's hidden-focus
    // fix-up cannot land on <body> after the destination has been focused.
    if (!restoreFocus && focusedInside && document.activeElement.blur) {
      document.activeElement.blur();
    }
    panel.hidden = true;
    if (button) button.setAttribute('aria-expanded', 'false');
    if (restoreFocus && button) button.focus({ preventScroll: true });
  }

  function wireReadInfo() {
    const button = $('#readInfoBtn');
    const panel = $('#readInfoPanel');
    if (!button || !panel) return;
    const closeButton = $('[data-read-close]', panel);

    function setOpen(open, options) {
      if (open === !panel.hidden) return;
      if (open) {
        panel.hidden = false;
        button.setAttribute('aria-expanded', 'true');
        if (closeButton) closeButton.focus({ preventScroll: true });
        else {
          panel.setAttribute('tabindex', '-1');
          panel.focus({ preventScroll: true });
        }
      } else {
        closeReadInfo(options);
      }
    }

    button.addEventListener('click', () => setOpen(panel.hidden));
    if (closeButton) closeButton.addEventListener('click', () => setOpen(false));

    document.addEventListener('click', (event) => {
      if (panel.hidden) return;
      if (panel.contains(event.target) || button.contains(event.target)) return;
      setOpen(false, { restoreFocus: false });
    });

    document.addEventListener('keydown', (event) => {
      if (event.key !== 'Escape' || panel.hidden) return;
      event.preventDefault();
      setOpen(false, { restoreFocus: true });
    });
  }

  function wirePanel() {
    wireReadInfo();

    $$('.nav-btn').forEach((btn) => {
      btn.addEventListener('click', () => {
        selectScreen(btn.dataset.screen, { focusHeading: true });
      });
    });

    $$('[data-action]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const action = btn.dataset.action;
        if (action === 'open-quickstart') {
          selectScreen('quickstart', { focusHeading: true });
        } else if (action === 'open-tests') {
          selectScreen('tests', { focusHeading: true });
        } else if (action === 'run-reference' || action === 'run-checkers') {
          selectScreen('tests', { focusHeading: true });
          runTest(action === 'run-reference' ? 'reference' : 'checkers');
        }
      });
    });

    $$('[data-scale]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const scale = parseInt(btn.dataset.scale, 10) || 2;
        state.previewScale = scale;
        document.documentElement.style.setProperty('--preview-scale', String(scale));
        $$('[data-scale]').forEach((b) => {
          b.setAttribute('aria-checked', String(parseInt(b.dataset.scale, 10) === scale));
        });
      });
    });
    const initialScale = $('[data-scale="2"]');
    if (initialScale) initialScale.setAttribute('aria-checked', 'true');

    const toggle = $('#instrumentsToggle');
    if (toggle) {
      toggle.addEventListener('change', () => {
        state.instruments = toggle.checked;
        document.body.classList.toggle('no-instruments', !toggle.checked);
      });
    }

    const runAll = $('#runAll');
    if (runAll) runAll.addEventListener('click', runAllTests);

    const flightToggle = $('#flightToggle');
    const flightBody = $('#flightBody');
    if (flightToggle && flightBody) {
      flightToggle.addEventListener('click', () => {
        const open = flightBody.hidden;
        flightBody.hidden = !open;
        flightToggle.setAttribute('aria-expanded', String(open));
        $('#flight').classList.toggle('open', open);
      });
    }

    const copy = $('#rcCopy');
    if (copy) copy.addEventListener('click', copyDiagnostics);
    const retry = $('#rcRetry');
    if (retry) retry.addEventListener('click', () => window.location.reload());

    document.addEventListener('visibilitychange', () => {
      if (document.hidden) stopAllSpins();
    });
  }

  /* ── Quickstart presence ──────────────────────────────────────────────
   * Probed lazily on first visit to the Quickstart section so a missing PDF
   * does not produce a 404 on the default Device landing.
   */

  async function checkQuickstart() {
    if (state.quickstartChecked) return;
    state.quickstartChecked = true;
    const fallback = $('#qsFallback');
    const embed = $('#qsEmbed');
    const frame = $('#qsFrame');
    const download = $('#qsDownload');
    const sub = $('#qsSub');
    let available = false;
    try {
      const res = await fetch('web/quickstart.pdf', { method: 'HEAD', cache: 'no-store' });
      available = res.ok;
    } catch (_) {
      available = false;
    }
    if (!available) {
      if (fallback) fallback.hidden = false;
      if (embed) embed.hidden = true;
      if (download) download.setAttribute('aria-disabled', 'true');
      if (sub) sub.textContent = 'Unavailable on this build';
      return;
    }
    if (fallback) fallback.hidden = true;
    if (embed) embed.hidden = false;
    if (frame) frame.src = 'web/quickstart.pdf';
    if (download) {
      download.removeAttribute('aria-disabled');
      download.href = 'web/quickstart.pdf';
    }
    if (sub) sub.textContent = '4-page guide · PDF';
  }

  /* ── Recovery ───────────────────────────────────────────────────────── */

  function buildDiagnostics(err) {
    const payload = {
      ui: UI_VERSION,
      url: window.location.href,
      userAgent: navigator.userAgent,
      time: new Date().toISOString(),
      check: err && err.check,
      code: err && err.code,
      expected: err && err.expected,
      observed: err && err.observed,
      detail: err && err.detail,
      manifest: state.manifest,
      wasmSha256: state.wasmSha,
      abi: state.abi,
      bootChecks: state.bootChecks
    };
    return 'Lodolite GPU diagnostics\n' + JSON.stringify(payload, null, 2);
  }

  async function copyDiagnostics() {
    const btn = $('#rcCopy');
    const text = buildDiagnostics(state.bootError || {});
    try {
      await navigator.clipboard.writeText(text);
    } catch (_) {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.setAttribute('readonly', '');
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      try { document.execCommand('copy'); } catch (e) { /* ignore */ }
      document.body.removeChild(ta);
    }
    if (btn) {
      const old = btn.textContent;
      btn.textContent = 'Copied';
      window.setTimeout(() => { btn.textContent = old; }, 1600);
    }
  }

  function showRecovery(err) {
    const boot = $('#boot');
    const stage = $('#bootStage');
    const recovery = $('#recovery');
    state.bootError = err;
    if (stage) stage.hidden = true;
    if (recovery) recovery.hidden = false;
    if (boot) boot.style.overflowY = 'auto';

    const labels = {
      manifest: 'Fetch manifest',
      wasm: 'Instantiate wasm',
      abi: 'Verify ABI and exports',
      reference: 'Reference frame hash',
      capabilities: 'Capability contract'
    };
    $('#rcCheck').textContent = labels[err.check] || err.check || 'Boot';
    $('#rcCode').textContent = err.code || 'UNEXPECTED';
    $('#rcLead').textContent = err.code === 'WASM_HTTP_404' || err.code === 'WASM_FETCH'
      ? 'The wasm artifact is not available on this build, so the device cannot boot.'
      : 'A boot check failed, so the panel is not revealed.';
    $('#rcExpected').textContent = err.expected || '—';
    $('#rcObserved').textContent = err.observed || '—';
    const hint = $('#rcHint');
    if (hint) {
      const check = String(err.check);
      if (check === 'manifest') {
        hint.textContent = 'Restore web/manifest.json and reload. Copy diagnostics if the artifact is present but rejected.';
      } else if (check === 'capabilities') {
        hint.textContent = err.code === 'CAPABILITY_UNSUPPORTED'
          ? 'Set the unsupported capability flag to false in web/manifest.json or ship its handler, then reload.'
          : 'Align the web/manifest.json capability flags with the declared tests and this panel build, then reload.';
      } else if (check === 'wasm') {
        hint.textContent = 'Restore web/lodolite_gpu_web.wasm and reload. Copy diagnostics if the artifact is present but rejected.';
      } else if (check === 'abi') {
        hint.textContent = 'The manifest and wasm disagree. Redeploy a matching pair, then reload.';
      } else {
        hint.textContent = 'The device rendered the wrong reference frame. Reload, then copy diagnostics if it recurs.';
      }
    }

    const passing = state.bootChecks.filter((c) => c.status === 'pass').map((c) => c.name);
    const raw = {
      error: {
        check: err.check, code: err.code, expected: err.expected,
        observed: err.observed, detail: err.detail,
        message: err.message || null,
        stack: err.cause && err.cause.stack ? err.cause.stack : (err.stack || null)
      },
      passedChecks: passing,
      bootChecks: state.bootChecks,
      abi: state.abi,
      wasmSha256: state.wasmSha
    };
    $('#rcDetail').textContent = JSON.stringify(raw, null, 2);
    document.title = 'Lodolite GPU · boot failed';
  }

  /* ── Boot ───────────────────────────────────────────────────────────── */

  async function boot() {
    try {
      setCheck('manifest', 'running');
      setBootProgress(8);
      bootNote('Fetching build manifest…');
      const manifest = await loadManifest();
      setCheck('manifest', 'pass', manifest.schema);
      setBootProgress(28);

      setCheck('wasm', 'running');
      bootNote('Instantiating wasm device…');
      await loadWasm();
      setCheck('wasm', 'pass', state.wasmSha ? 'sha256 ' + truncate(state.wasmSha, 16) : 'loaded');
      setBootProgress(52);

      setCheck('abi', 'running');
      bootNote('Verifying ABI and exports…');
      verifyExports(state.instance);
      setCheck('abi', 'pass', 'ABI v' + state.abi);
      setBootProgress(74);

      setCheck('reference', 'running');
      bootNote('Rendering reference frame…');
      bootReference();
      setCheck('reference', 'pass', state.lastRun.hashes[0]);

      // Schema, ABI and reference diagnostics keep their order. Only then is
      // the declared capability contract checked, before any test card exists.
      setBootProgress(88);
      bootNote('Verifying capability contract…');
      validateCapabilities(manifest, state.instance);
      setBootProgress(100);
      bootNote('Device ready.');

      const ex = state.instance.exports;
      state.health = ex.gpu_health() >>> 0;
      state.lastError = ex.gpu_last_error() >>> 0;
      state.ready = true;

      buildTestCards();
      applyManifestToUI();
      if (state.lastRun) updateInstruments(state.lastRun);

      revealPanel();
    } catch (err) {
      const bootErr = err instanceof BootError ? err : new BootError(
        'reference', 'UNEXPECTED', 'Boot sequence completes',
        err && err.message ? err.message : String(err),
        String(err && err.stack || err), err);
      if (!(err instanceof BootError)) {
        const running = state.bootChecks.filter((c) => c.status === 'running').pop();
        bootErr.check = running ? running.name : 'reference';
        bootErr.code = 'UNEXPECTED';
      }
      const li = $('.boot-checks li[data-check="' + bootErr.check + '"]');
      if (li && !li.classList.contains('fail')) setCheck(bootErr.check, 'fail', bootErr.code);
      bootNote('Boot failed: ' + bootErr.code);
      showRecovery(bootErr);
    }
  }

  function revealPanel() {
    const bootEl = $('#boot');
    const stage = $('#bootStage');
    const app = $('#app');
    const finish = () => {
      if (bootEl) bootEl.hidden = true;
      if (app) app.hidden = false;
      const target = state.panel || (state.demo ? 'tests' : 'device');
      selectScreen(target);
      if (state.demo) {
        window.setTimeout(() => {
          const running = runTest(state.demo);
          if (running && typeof running.then === 'function') {
            running.then(() => {
              const card = state.cards[state.demo];
              if (card && window.matchMedia('(max-width: 1023px)').matches) {
                card.el.scrollIntoView({
                  block: 'start',
                  behavior: reducedMotion() ? 'auto' : 'smooth'
                });
              }
            });
          }
        }, 0);
      }
    };
    const instant = reducedMotion() || !stage;
    if (instant) {
      finish();
      return;
    }
    if (stage) stage.classList.add('leaving');
    window.setTimeout(finish, 320);
  }

  /* ── Start ──────────────────────────────────────────────────────────── */

  function init() {
    wirePanel();
    buildInstruments();
    document.documentElement.style.setProperty('--preview-scale', String(state.previewScale));
    boot();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
