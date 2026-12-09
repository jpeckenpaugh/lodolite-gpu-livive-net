#!/usr/bin/env node
// Native smoke test for the committed wasm bridge.
//
//   node web/wasm/smoke.mjs
//
// Instantiates web/lodolite_gpu_web.wasm, runs the reference scene and the
// Checkers replay, and asserts the pinned hashes, parity and counters. No
// browser or server is required.

import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";

const WASM_URL = new URL("../lodolite_gpu_web.wasm", import.meta.url);
const WASM_PATH = fileURLToPath(WASM_URL);

const REFERENCE_HASH = "0x09bf7db223e17525";
const CHECKERS_HASHES = [
  "6c76c346c5d4cd8d096b0f9bbc1ea565673764351b2c8f01c67b570f7f1ebe85",
  "3836c92916ea3033f7de6bc6a5d0143a9f2440dc42961fedb291e30a16dd8f31",
  "0ae34bf74b49ec117c6b40c698e6dc686889c3e3ab17516b92001d60950667a3",
];

const REQUIRED = [
  "gpu_abi_version",
  "gpu_health",
  "gpu_last_error",
  "gpu_reset",
  "gpu_run_reference",
  "gpu_run_checkers",
  "gpu_run_gem",
  "gpu_gem_frames",
  "gpu_frame_ptr",
  "gpu_frame_len",
  "gpu_frame_width",
  "gpu_frame_height",
  "gpu_hash_ptr",
  "gpu_hash_len",
  "gpu_stats_ptr",
  "gpu_stats_len",
];

let checks = 0;
function ok(condition, message) {
  if (!condition) {
    throw new Error(`FAIL: ${message}`);
  }
  checks += 1;
}

function equal(actual, expected, message) {
  if (actual !== expected) {
    throw new Error(`FAIL: ${message}\n  expected: ${expected}\n  observed: ${actual}`);
  }
  checks += 1;
}

function hex(bytes) {
  return Buffer.from(bytes).toString("hex");
}

const bytes = await readFile(WASM_PATH);
const { instance } = await WebAssembly.instantiate(bytes, {});
const exports = instance.exports;

for (const name of REQUIRED) {
  ok(typeof exports[name] === "function", `missing export ${name}`);
}
ok(exports.memory instanceof WebAssembly.Memory, "module must export memory");

const memory = exports.memory;
const memoryBytes = memory.buffer.byteLength;
ok(memoryBytes <= 80 * 1024 * 1024, `memory stays under 80 MiB (got ${memoryBytes})`);

function readHash() {
  const ptr = exports.gpu_hash_ptr();
  const len = exports.gpu_hash_len();
  return Buffer.from(new Uint8Array(memory.buffer, ptr, len)).toString("utf8");
}

function readStats() {
  const ptr = exports.gpu_stats_ptr();
  const len = exports.gpu_stats_len();
  const view = new Float64Array(memory.buffer, ptr, len);
  return Array.from(view);
}

function checkFrame(width, height) {
  equal(exports.gpu_frame_width(), width, "frame width");
  equal(exports.gpu_frame_height(), height, "frame height");
  equal(exports.gpu_frame_len(), width * height * 4, "frame length");
  const ptr = exports.gpu_frame_ptr();
  ok(ptr >= 0 && ptr + width * height * 4 <= memory.buffer.byteLength, "frame pointer in bounds");
}

function checkStats(label, stats, expectedInstances) {
  equal(stats.length, 8, `${label}: stats length`);
  for (const [index, value] of stats.entries()) {
    ok(Number.isFinite(value), `${label}: stats[${index}] is finite`);
  }
  ok(stats[0] > 0, `${label}: draws > 0`);
  equal(stats[1], expectedInstances, `${label}: instances`);
  ok(stats[2] > 0, `${label}: vertices > 0`);
  ok(stats[3] > 0, `${label}: fragments > 0`);
  ok(stats[4] >= 0, `${label}: texture samples >= 0`);
  ok(stats[5] > 0, `${label}: bytes written > 0`);
  ok(stats[6] > 0, `${label}: simulated cycles > 0`);
  equal(stats[7], 1, `${label}: parity`);
}

console.log(`wasm: ${WASM_PATH}`);
console.log(`size: ${bytes.length} bytes, memory: ${memoryBytes} bytes`);

equal(exports.gpu_abi_version(), 1, "ABI version");
equal(exports.gpu_health(), 0, "initial health");
equal(exports.gpu_last_error(), 0, "initial last error");

// --- Reference frame -------------------------------------------------------
let rc = exports.gpu_run_reference();
equal(rc, 0, "gpu_run_reference return code");
equal(exports.gpu_health(), 0, "reference health");
equal(readHash(), REFERENCE_HASH, "reference FNV-1a hash");
checkFrame(128, 128);
let stats = readStats();
checkStats("reference", stats, 6);
ok(stats[4] > 0, "reference: texture samples > 0");
equal(stats[0], 6, "reference: draws");
console.log(`reference: ${readHash()} stats=[${stats.join(", ")}]`);

// --- Checkers replay -------------------------------------------------------
const instanceCounts = [65, 67, 69];
for (let frame = 0; frame < 3; frame += 1) {
  rc = exports.gpu_run_checkers(frame);
  equal(rc, 0, `gpu_run_checkers(${frame}) return code`);
  equal(exports.gpu_health(), 0, `checkers(${frame}) health`);
  equal(readHash(), CHECKERS_HASHES[frame], `checkers(${frame}) SHA-256`);
  checkFrame(1280, 720);
  stats = readStats();
  checkStats(`checkers(${frame})`, stats, instanceCounts[frame]);
  equal(stats[4], 0, `checkers(${frame}): no texture samples`);
  console.log(`checkers(${frame}): ${readHash()} stats=[${stats.join(", ")}]`);
}

// Tick 600 must remain byte-identical to the second move.
rc = exports.gpu_run_checkers(3);
equal(rc, 0, "gpu_run_checkers(3) return code");
equal(readHash(), CHECKERS_HASHES[2], "checkers(3) tick600 hash");
equal(readStats()[7], 1, "checkers(3): parity");

// --- Gem spin --------------------------------------------------------------
const FIXTURE_URL = new URL("../../fixtures/gem-spin/gem_spin.json", import.meta.url);
const fixture = JSON.parse(await readFile(fileURLToPath(FIXTURE_URL), "utf8"));
const gemFrames = fixture.frames.map((entry) => entry.raw_sha256);

equal(exports.gpu_gem_frames(), 50, "gpu_gem_frames()");
equal(gemFrames.length, 50, "fixture frame count");
equal(fixture.sequence_rgba_sha256,
  "807339c9c00af0f7754bcc5998817d7f4dab002a3f7aae20867552d1446baa57",
  "fixture sequence pin");

let gemMismatches = 0;
for (let frame = 0; frame < 50; frame += 1) {
  rc = exports.gpu_run_gem(frame);
  equal(rc, 0, `gpu_run_gem(${frame}) return code`);
  equal(exports.gpu_health(), 0, `gem(${frame}) health`);
  const hash = readHash();
  if (hash !== gemFrames[frame]) {
    gemMismatches += 1;
    if (gemMismatches === 1) {
      console.log(`  first gem mismatch: frame ${frame} expected ${gemFrames[frame]} observed ${hash}`);
    }
  }
  checkFrame(320, 320);
  stats = readStats();
  checkStats(`gem(${frame})`, stats, 1);
  equal(stats[0], 1, `gem(${frame}): draws`);
  equal(stats[2], 1110, `gem(${frame}): vertices`);
  equal(stats[4], 0, `gem(${frame}): no texture samples`);
  if (frame === 0 || frame === 25 || frame === 49) {
    console.log(`gem(${frame}): ${hash}`);
  }
}
equal(gemMismatches, 0, "all 50 gem frames match the fixture raw hashes");
console.log(`gem: 50/50 frames match, first ${gemFrames[0]}, last ${gemFrames[49]}`);

equal(exports.gpu_run_gem(50), -2, "gem out-of-range frame rejected");
ok(exports.gpu_health() !== 0, "gem out-of-range frame raises health");
ok(exports.gpu_last_error() !== 0, "gem out-of-range frame records an error");

equal(exports.gpu_run_checkers(99), -2, "out-of-range frame rejected");
ok(exports.gpu_health() !== 0, "out-of-range frame raises health");
ok(exports.gpu_last_error() !== 0, "out-of-range frame records an error");

equal(exports.gpu_reset(), 0, "gpu_reset return code");
equal(exports.gpu_health(), 0, "reset health");
equal(exports.gpu_last_error(), 0, "reset last error");
equal(exports.gpu_frame_len(), 0, "reset frame length");
equal(exports.gpu_hash_len(), 0, "reset hash length");

console.log(`PASS: ${checks} assertions`);
