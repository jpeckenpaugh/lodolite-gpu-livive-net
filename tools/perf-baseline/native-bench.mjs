#!/usr/bin/env node
// Run the native GLES measurement examples and normalize their reports.
//
// Driven by tools/perf-baseline/run.sh, which builds the release examples first.
// This script only invokes existing committed measurements plus the
// measurement-only `spin_bench` example; it never changes rendered output.

import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

function parseArgs(argv) {
  const out = { root: process.cwd(), out: null };
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--root') out.root = resolve(argv[++i]);
    else if (argv[i] === '--out') out.out = resolve(argv[++i]);
  }
  if (!out.out) throw new Error('--out is required');
  return out;
}

const args = parseArgs(process.argv.slice(2));
const root = args.root;
const work = mkdtempSync(join(tmpdir(), 'lodolite-perf-native-'));

function run(binary, binaryArgs) {
  const result = spawnSync(join(root, 'target', 'release', 'examples', binary), binaryArgs, {
    cwd: root,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error(`${binary} failed with ${result.status}\n${result.stderr || ''}`);
  }
  return result;
}

function readJson(path) {
  return JSON.parse(readFileSync(path, 'utf8'));
}

function median(values) {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted.length ? sorted[Math.floor(sorted.length / 2)] : 0;
}

function spread(values) {
  return {
    samples: values,
    min: Math.min(...values),
    median: median(values),
    max: Math.max(...values)
  };
}

/* ── Checkers: fair render/readback/hash separation ───────────────────── */
const checkersPath = join(work, 'checkers.json');
run('checkers_bench', ['--report', checkersPath]);
const checkers = readJson(checkersPath);
const checkersTimed = (path) => path.runs.filter((run) => run.phase === 'timed');
const glesRuns = checkersTimed(checkers.paths.gles_instanced_procedural);
const rasterRuns = checkersTimed(checkers.paths.raster_fill_blit_present);

function counterKey(counters) {
  return JSON.stringify(counters);
}
function assertSameCounters(runs, label) {
  const first = counterKey(runs[0].counters);
  for (const run of runs.slice(1)) {
    if (counterKey(run.counters) !== first) {
      throw new Error(`${label}: deterministic counters changed between runs`);
    }
  }
}
assertSameCounters(glesRuns, 'native checkers GLES');
assertSameCounters(rasterRuns, 'native checkers raster');

const nativeCheckers = {
  command: 'cargo run --release -p lodolite-gles --example checkers_bench -- --report <tmp>/checkers.json',
  argv: ['target/release/examples/checkers_bench', '--report', '<tmp>/checkers.json'],
  width: checkers.configuration.width,
  height: checkers.configuration.height,
  ticks: checkers.configuration.ticks,
  sample_interval_ticks: checkers.configuration.sample_interval_ticks,
  warmup_runs: checkers.configuration.warmup_runs,
  timed_runs: checkers.configuration.timed_runs,
  fixture: checkers.fixture,
  paths: {
    raster_fill_blit_present: {
      render_ns: spread(rasterRuns.map((run) => run.render_ns)),
      readback_ns: spread(rasterRuns.map((run) => run.readback_ns)),
      hash_ns: spread(rasterRuns.map((run) => run.hash_ns)),
      elapsed_ns: spread(rasterRuns.map((run) => run.elapsed_ns)),
      counters: rasterRuns[0].counters,
      hashes: rasterRuns[0].hashes
    },
    gles_instanced_procedural: {
      render_ns: spread(glesRuns.map((run) => run.render_ns)),
      readback_ns: spread(glesRuns.map((run) => run.readback_ns)),
      hash_ns: spread(glesRuns.map((run) => run.hash_ns)),
      elapsed_ns: spread(glesRuns.map((run) => run.elapsed_ns)),
      readback_bytes: checkers.paths.gles_instanced_procedural.readback_bytes,
      counters: glesRuns[0].counters,
      hashes: glesRuns[0].hashes
    }
  },
  comparison: checkers.comparison
};

/* ── UI composite: cached vs direct static layer ──────────────────────── */
const uiPath = join(work, 'ui.json');
run('ui_composite', ['--report', uiPath]);
const ui = readJson(uiPath);
const uiTimed = (strategy) => strategy.runs.filter((run) => run.phase === 'timed');
const cachedRuns = uiTimed(ui.strategies.cached_static);
const directRuns = uiTimed(ui.strategies.direct_static);
assertSameCounters(cachedRuns, 'native ui cached');
assertSameCounters(directRuns, 'native ui direct');
if (ui.comparison.final_frame_parity_exact !== true) {
  throw new Error('native ui composite lost cached-vs-direct frame parity');
}

const nativeUi = {
  command: 'cargo run --release -p lodolite-gles --example ui_composite -- --report <tmp>/ui.json',
  argv: ['target/release/examples/ui_composite', '--report', '<tmp>/ui.json'],
  width: ui.configuration.width,
  height: ui.configuration.height,
  frames: ui.configuration.frames,
  warmup_runs: ui.configuration.warmup_runs,
  timed_runs: ui.configuration.timed_runs,
  fixture: ui.fixture,
  cached_static: {
    render_ns: spread(cachedRuns.map((run) => run.render_ns)),
    counters: cachedRuns[0].counters,
    draws_per_frame: ui.strategies.cached_static.draws_per_frame,
    final_frame_sha256: ui.strategies.cached_static.final_frame_sha256
  },
  direct_static: {
    render_ns: spread(directRuns.map((run) => run.render_ns)),
    counters: directRuns[0].counters,
    draws_per_frame: ui.strategies.direct_static.draws_per_frame,
    final_frame_sha256: ui.strategies.direct_static.final_frame_sha256
  },
  comparison: ui.comparison
};

/* ── 3D spins: full 50-frame sequences, per model ─────────────────────── */
const manifest = readJson(join(root, 'web', 'manifest.json'));
const spinTest = manifest.tests.find((test) => test.id === 'model-spin');
const spin = {};
for (const model of spinTest.models) {
  const fixturePath = join(root, model.fixture);
  const fixture = readJson(fixturePath);
  const camera = fixture.camera;
  const frame = fixture.frame;
  const reportPath = join(work, `spin-${model.id}.json`);
  const fixtureBin = join(root, 'fixtures', `${model.id}-spin`, `${model.id}_spin.bin`);
  const spinArgs = [
    '--bin', fixtureBin,
    '--frames', String(fixture.animation.frames),
    '--width', String(frame.width),
    '--height', String(frame.height),
    '--camera-pos', camera.position.join(','),
    '--camera-target', camera.target.join(','),
    '--up', camera.up.join(','),
    '--ortho-height', String(camera.ortho_height),
    '--background', frame.background.join(','),
    '--warmup', '1',
    '--runs', '5',
    '--expected-sequence', model.expectedSequence,
    '--report', reportPath
  ];
  run('spin_bench', spinArgs);
  const report = readJson(reportPath);
  const timed = report.runs.filter((item) => item.phase === 'timed');
  assertSameCounters(timed, `native spin ${model.id}`);
  if (!report.summary.sequence_match) {
    throw new Error(`native spin ${model.id}: sequence digest mismatch`);
  }
  const expectedHashes = fixture.frames.map((item) => item.raw_sha256);
  const frameHashesMatch = JSON.stringify(expectedHashes) === JSON.stringify(report.summary.frame_hashes);
  if (!frameHashesMatch) {
    throw new Error(`native spin ${model.id}: per-frame digests mismatch`);
  }
  spin[model.id] = {
    label: model.label,
    command:
      'cargo run --release -p lodolite-gles --example spin_bench -- --bin <fixture> --expected-sequence <pin> --report <tmp>/spin.json',
    argv: ['target/release/examples/spin_bench', '--bin', '<fixture>', '--expected-sequence', '<pin>', '--report', '<tmp>/spin.json'],
    fixture: model.fixture,
    fixture_bin: `fixtures/${model.id}-spin/${model.id}_spin.bin`,
    fixture_bin_sha256: report.fixture.sha256,
    width: report.configuration.width,
    height: report.configuration.height,
    frames: report.configuration.frames,
    triangles: report.fixture.triangles,
    warmup_runs: report.configuration.warmup_runs,
    timed_runs: report.configuration.timed_runs,
    render_ns: spread(timed.map((item) => item.render_ns)),
    readback_ns: spread(timed.map((item) => item.readback_ns)),
    counters: report.summary.counters,
    frame_sha256: report.summary.frame_hashes,
    sequence_sha256: report.summary.sequence_sha256,
    expected_sequence_sha256: model.expectedSequence,
    sequence_match: true,
    frame_hashes_match: true
  };
}

const native = {
  schema: 'lodolite-gpu-baseline-native/1',
  checkers: nativeCheckers,
  ui_composite: nativeUi,
  model_spin: spin
};

writeFileSync(args.out, JSON.stringify(native, null, 2) + '\n');
console.log(`native-bench: wrote ${args.out}`);
