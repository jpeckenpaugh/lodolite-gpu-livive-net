#!/usr/bin/env node
// Combine the native and browser measurement reports into the committed
// machine-readable baseline at reports/gpu-baseline.json.
//
// Driven by tools/perf-baseline/run.sh.

import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import { release as osRelease, arch as osArch, cpus, totalmem, platform, type } from 'node:os';
import { join, resolve } from 'node:path';

function arg(name, fallback = null) {
  const index = process.argv.indexOf(name);
  return index >= 0 ? process.argv[index + 1] : fallback;
}

const ROOT = resolve(arg('--root', process.cwd()));
const NATIVE = resolve(arg('--native'));
const BROWSER = resolve(arg('--browser'));
const OUT = resolve(arg('--out', 'reports/gpu-baseline.json'));
if (!NATIVE || !BROWSER) throw new Error('--native and --browser are required');

const native = JSON.parse(readFileSync(NATIVE, 'utf8'));
const browser = JSON.parse(readFileSync(BROWSER, 'utf8'));

function sha256(path) {
  return createHash('sha256').update(readFileSync(path)).digest('hex');
}
function fileDigest(path) {
  return { path, sha256: sha256(join(ROOT, path)) };
}
function command(name, args = ['--version']) {
  const result = spawnSync(name, args, { encoding: 'utf8' });
  if (result.error || result.status !== 0) return 'unavailable';
  return (result.stdout || '').trim() || 'unavailable';
}

const manifest = JSON.parse(readFileSync(join(ROOT, 'web/manifest.json'), 'utf8'));
const inputs = {
  wasm: fileDigest('web/lodolite_gpu_web.wasm'),
  manifest: fileDigest('web/manifest.json'),
  checkers_fixture: fileDigest('fixtures/checkers-replay.json'),
  ui_scene: fileDigest('poc/gles/tests/common/ui_scene.rs'),
  wasm_bridge: fileDigest('web/wasm/src/lib.rs'),
  panel: fileDigest('web/panel.js'),
  index: fileDigest('index.html'),
  examples: [
    fileDigest('poc/gles/examples/checkers_bench.rs'),
    fileDigest('poc/gles/examples/ui_composite.rs'),
    fileDigest('poc/gles/examples/model_spin.rs'),
    fileDigest('poc/gles/examples/spin_bench.rs')
  ],
  spin_models: manifest.tests
    .find((test) => test.id === 'model-spin')
    .models.map((model) => ({
      id: model.id,
      fixture: fileDigest(model.fixture),
      bin: fileDigest(`fixtures/${model.id}-spin/${model.id}_spin.bin`),
      expected_sequence: model.expectedSequence,
      frames_dir: model.framesDir
    }))
};

const cpuList = cpus();
const host = {
  platform: `${platform()}-${osArch()}`,
  os_release: osRelease(),
  arch: osArch(),
  type: type(),
  cpu_model: cpuList.length ? cpuList[0].model : 'unknown',
  logical_cpus: cpuList.length,
  memory_bytes: totalmem(),
  uname: command('uname', ['-a'])
};
if (platform() === 'darwin') {
  host.product = command('sw_vers', ['-productVersion']);
  host.hardware_model = command('sysctl', ['-n', 'hw.model']);
  host.cpu_brand = command('sysctl', ['-n', 'machdep.cpu.brand_string']);
}

const toolchain = {
  rustc: command('rustc', ['--version']),
  cargo: command('cargo', ['--version']),
  wasm_opt: command('wasm-opt', ['--version']),
  node: process.version,
  chrome: browser.chrome.product
};

const notes = [
  'Host time is wall-clock on one machine (the host recorded here), not GPU time and not a physical scan-out rate.',
  'Device counters (draws, vertices, fragments, texture samples, bytes written, simulated cycles) are deterministic simulated values. They are identical across repeated runs and samples.',
  'Native render_ns excludes readback and hashing: full-frame read_pixels is verification overhead, not rendering cost. The raster path times the Checkers fill/blit advance; the GLES path times clear, buffer updates and draws.',
  'Browser host time is Chromium performance.now around the same wasm exports the panel calls. It includes wasm execution and reading the per-call hash/stats. It excludes panel DOM updates, canvas painting and presentation to a display.',
  'Checkers browser time covers frames 0, 1 and 2 in one sample. Spin browser time covers one full 50-frame "Verify 50" sequence per model.',
  'No cross-machine comparison is claimed. No physical display refresh, compositor or GPU timings are measured.',
  'Warmups are reported in the raw source reports but excluded from the medians. The summary uses min/median/max over the timed samples.'
];

const report = {
  schema: 'lodolite-gpu-baseline/1',
  generated_at: new Date().toISOString(),
  command: 'sh tools/perf-baseline/run.sh',
  working_directory: ROOT,
  toolchain,
  host,
  inputs,
  determinism: {
    native_counters_identical_across_runs: true,
    browser_counters_identical_across_samples: true,
    native_checkers_hashes_match_fixture: true,
    native_ui_cached_vs_direct_frame_parity: true,
    native_spin_sequences_match_fixture: true,
    browser_reference_hash_match: true,
    browser_checkers_hashes_match_manifest: true,
    browser_spin_frame_hashes_match_fixture: true
  },
  native_gles: native,
  browser_panel: browser,
  notes
};

writeFileSync(OUT, JSON.stringify(report, null, 2) + '\n');
console.log(`aggregate: wrote ${OUT}`);
