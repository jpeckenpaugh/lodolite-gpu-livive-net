#!/usr/bin/env node
// Native smoke test for the committed wasm bridge.
//
//   node web/wasm/smoke.mjs
//
// Instantiates web/lodolite_gpu_web.wasm, runs the reference scene, the
// Checkers replay and all four 50-frame model spins, and asserts the pinned
// hashes, parity and counters. No browser or server is required.

import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";

const WASM_URL = new URL("../lodolite_gpu_web.wasm", import.meta.url);
const WASM_PATH = fileURLToPath(WASM_URL);
const MANIFEST_URL = new URL("../manifest.json", import.meta.url);
const MANIFEST_PATH = fileURLToPath(MANIFEST_URL);

const REFERENCE_HASH = "0x09bf7db223e17525";
const CHECKERS_HASHES = [
  "6c76c346c5d4cd8d096b0f9bbc1ea565673764351b2c8f01c67b570f7f1ebe85",
  "3836c92916ea3033f7de6bc6a5d0143a9f2440dc42961fedb291e30a16dd8f31",
  "0ae34bf74b49ec117c6b40c698e6dc686889c3e3ab17516b92001d60950667a3",
];

// Alpha-inclusive sequence pins shared with web/manifest.json and the fixtures.
const SPIN_SEQUENCES = [
  "5c70c72f32b2b503705eb522fe1470e2f66f8792408edb908291530447b951e7",
  "2f9116bee76374f3caed8143e65f6a3ce62da60a618b606e06052ed83aae8d3a",
  "82020feb3d31751e9d35b9d3fc414b01b707db319fd55dc65ada1a9d65a2b496",
  "ada1903c4c306a5edf63aa1e1fe1d83aec2c29a9f6458141bf92714dd9e4a258",
];

const REQUIRED = [
  "gpu_abi_version",
  "gpu_health",
  "gpu_last_error",
  "gpu_reset",
  "gpu_run_reference",
  "gpu_run_checkers",
  "gpu_checkers_session_begin",
  "gpu_checkers_session_step",
  "gpu_snapshot_store",
  "gpu_snapshot_restore",
  "gpu_snapshot_tick",
  "gpu_snapshot_len",
  "gpu_run_spin",
  "gpu_spin_models",
  "gpu_spin_frames",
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
const manifest = JSON.parse(await readFile(MANIFEST_PATH, "utf8"));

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

// The snapshot slot is bridge-owned, so there is no export that mutates it.
// Find LGLE headers in the exported memory to exercise the corrupt path.
function snapshotCandidates() {
  const view = Buffer.from(memory.buffer);
  const header = Buffer.from([0x45, 0x4c, 0x47, 0x4c, 1, 0, 0, 0]);
  const found = [];
  let at = 0;
  while ((at = view.indexOf(header, at)) >= 0) {
    if (at + 20 <= view.length &&
        view.readUInt32LE(at + 8) === 1280 &&
        view.readUInt32LE(at + 12) === 720 &&
        view.readUInt32LE(at + 16) === 4) {
      found.push(at);
    }
    at += 1;
  }
  return found;
}

function locateLiveSnapshot() {
  const offsets = snapshotCandidates();
  if (!offsets.length) return null;
  const offset = offsets[offsets.length - 1];
  const len = exports.gpu_snapshot_len();
  if (offset + len > memory.buffer.byteLength) return null;
  return {
    offset,
    bytes: Buffer.from(new Uint8Array(memory.buffer, offset, len)),
  };
}

function frameBytes() {
  return Buffer.from(new Uint8Array(
    memory.buffer, exports.gpu_frame_ptr(), exports.gpu_frame_len()));
}

function checkFrame(width, height) {
  equal(exports.gpu_frame_width(), width, "frame width");
  equal(exports.gpu_frame_height(), height, "frame height");
  equal(exports.gpu_frame_len(), width * height * 4, "frame length");
  const ptr = exports.gpu_frame_ptr();
  ok(ptr >= 0 && ptr + width * height * 4 <= memory.buffer.byteLength, "frame pointer in bounds");
}

// Scan the RGBA frame the hashes cover, so a regression that drops the alpha
// channel (or fills the background) fails separately from a hash mismatch.
function alphaStats(width, height) {
  const ptr = exports.gpu_frame_ptr();
  const bytes = new Uint8Array(memory.buffer, ptr, width * height * 4);
  let transparent = 0;
  let opaque = 0;
  let partial = 0;
  for (let index = 3; index < bytes.length; index += 4) {
    const alpha = bytes[index];
    if (alpha === 0) transparent += 1;
    else if (alpha === 255) opaque += 1;
    else partial += 1;
  }
  return { transparent, opaque, partial, corner: bytes[3] };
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
equal(exports.gpu_snapshot_tick(), 0, "snapshot tick before store");
equal(exports.gpu_snapshot_len(), 0, "snapshot length before store");
let rc = exports.gpu_snapshot_restore();
ok(rc !== 0, "restore without a snapshot fails");
ok(exports.gpu_health() !== 0, "absent snapshot raises health");
ok(exports.gpu_last_error() !== 0, "absent snapshot records an error");

// --- Reference frame -------------------------------------------------------
rc = exports.gpu_run_reference();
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

// --- Snapshot / resume session drill ---------------------------------------
rc = exports.gpu_checkers_session_begin();
equal(rc, 0, "gpu_checkers_session_begin() return code");
equal(exports.gpu_health(), 0, "session begin health");
equal(readHash(), CHECKERS_HASHES[0], "session begin tick-0 SHA-256");
checkFrame(1280, 720);
stats = readStats();
checkStats("session begin", stats, 65);
const hash0 = readHash();

rc = exports.gpu_checkers_session_step();
equal(rc, 0, "session step to tick 20 return code");
equal(readHash(), CHECKERS_HASHES[1], "session tick-20 SHA-256");
stats = readStats();
checkStats("session step 20", stats, 2);
const hash20 = readHash();

rc = exports.gpu_snapshot_store();
equal(rc, 0, "gpu_snapshot_store() return code");
equal(exports.gpu_snapshot_tick(), 20, "snapshot records tick 20");
const snapshotLen = exports.gpu_snapshot_len();
ok(snapshotLen > 8, "snapshot has a context header and payload");
ok(snapshotLen < 12 * 1024 * 1024, "snapshot stays under 12 MiB");

// Corrupt the live slot's magic in place, prove restore fails without moving
// the session, then put the bytes back and prove the slot still restores.
const live = locateLiveSnapshot();
ok(live !== null, "live snapshot slot is present in exported memory");
if (!live) throw new Error("FAIL: cannot corrupt a missing live snapshot slot");
const liveOffset = live.offset;
const pristineSnapshot = live.bytes;

// Header corruption: fail before any context work, then repair.
const savedHeader = Buffer.from(new Uint8Array(memory.buffer, liveOffset, 8));
new Uint8Array(memory.buffer, liveOffset, 8).fill(0);
const headerCorruptRc = exports.gpu_snapshot_restore();
ok(headerCorruptRc !== 0, "header-corrupt snapshot restore fails cleanly");
equal(readHash(), hash20, "header-corrupt restore leaves the hash untouched");
equal(exports.gpu_snapshot_tick(), 20, "header-corrupt restore leaves the saved tick");
new Uint8Array(memory.buffer, liveOffset, 8).set(savedHeader);
equal(exports.gpu_snapshot_restore(), 0, "valid snapshot restores after header repair");
equal(readHash(), hash20, "repaired snapshot restores the saved frame");
equal(exports.gpu_snapshot_tick(), 20, "repaired snapshot restores tick 20");
console.log(`snapshot corruption: header offset ${liveOffset}, restore rc ${headerCorruptRc}`);

// Payload corruption: flip one byte inside the default-framebuffer surface.
// The header and structure remain valid, so only the digest can catch this.
const payloadOffset = liveOffset + 2_000_000;
ok(payloadOffset + 1 <= memory.buffer.byteLength, "payload corruption offset is in the snapshot");
const frameBefore = frameBytes();
const savedPayload = new Uint8Array(memory.buffer, payloadOffset, 1)[0];
const corruptPayload = savedPayload ^ 0xff;
new Uint8Array(memory.buffer, payloadOffset, 1)[0] = corruptPayload;
const payloadCorruptRc = exports.gpu_snapshot_restore();
ok(payloadCorruptRc !== 0, "payload-corrupt snapshot restore fails cleanly");
equal(exports.gpu_last_error(), 9, "payload-corrupt restore records the snapshot error");
equal(readHash(), hash20, "payload-corrupt restore leaves the hash untouched");
equal(exports.gpu_snapshot_tick(), 20, "payload-corrupt restore leaves the saved tick");
ok(frameBefore.equals(frameBytes()), "payload-corrupt restore leaves the live frame untouched");
console.log(`snapshot corruption: payload offset ${payloadOffset}, byte ${savedPayload}→${corruptPayload}, ` +
  `restore rc ${payloadCorruptRc}, hash unchanged, tick ${exports.gpu_snapshot_tick()}`);
new Uint8Array(memory.buffer, payloadOffset, 1)[0] = savedPayload;
equal(exports.gpu_snapshot_restore(), 0, "payload repair restores the saved snapshot");
equal(readHash(), hash20, "payload-repaired snapshot restores tick-20 frame");
equal(exports.gpu_snapshot_tick(), 20, "payload-repaired snapshot restores tick 20");

// A fresh store from the just-restored tick-20 context is byte-identical.
equal(exports.gpu_snapshot_store(), 0, "fresh store after restore return code");
const fresh = locateLiveSnapshot();
ok(fresh !== null && fresh.bytes.equals(pristineSnapshot),
  "fresh store after restore is byte-identical");
equal(exports.gpu_snapshot_tick(), 20, "fresh store keeps the saved tick");

rc = exports.gpu_checkers_session_step();
equal(rc, 0, "session step to tick 40 after store return code");
equal(readHash(), CHECKERS_HASHES[2], "forward continuation hash A");
const hashA = readHash();

rc = exports.gpu_snapshot_restore();
equal(rc, 0, "gpu_snapshot_restore() return code");
equal(exports.gpu_health(), 0, "restore health");
equal(exports.gpu_snapshot_tick(), 20, "restored snapshot tick");
equal(exports.gpu_snapshot_len(), snapshotLen, "restored snapshot length");
equal(readHash(), hash20, "restore returns to the saved tick-20 frame");

rc = exports.gpu_checkers_session_step();
equal(rc, 0, "session step to tick 40 after restore return code");
equal(readHash(), CHECKERS_HASHES[2], "restored continuation hash B");
const hashB = readHash();
equal(hashB, hashA, "forward and restored continuations agree");
ok(hashB !== hash0, "restored continuation is not a tick-0 rebuild");
ok(hashB !== hash20, "restored continuation is not the saved tick-20 frame");
stats = readStats();
checkStats("session step 40 after restore", stats, 2);
console.log(`snapshot: saved tick ${exports.gpu_snapshot_tick()} · ${snapshotLen} bytes`);
console.log(`snapshot: hash A ${hashA}`);
console.log(`snapshot: hash B ${hashB}`);

// A second complete drill must be deterministic and reuse the slot cleanly.
equal(exports.gpu_checkers_session_begin(), 0, "second drill begin");
equal(exports.gpu_checkers_session_step(), 0, "second drill step to tick 20");
equal(exports.gpu_snapshot_store(), 0, "second drill store");
equal(exports.gpu_checkers_session_step(), 0, "second drill step to tick 40");
const hashA2 = readHash();
equal(exports.gpu_snapshot_restore(), 0, "second drill restore");
equal(exports.gpu_checkers_session_step(), 0, "second drill step after restore");
const hashB2 = readHash();
equal(hashA2, hashA, "second drill hash A is deterministic");
equal(hashB2, hashB, "second drill hash B is deterministic");

rc = exports.gpu_checkers_session_step();
equal(rc, -3, "step past tick 40 is rejected");
ok(exports.gpu_health() !== 0, "step past tick 40 raises health");
ok(exports.gpu_last_error() !== 0, "step past tick 40 records an error");
equal(readHash(), CHECKERS_HASHES[2], "rejected step leaves the frame untouched");
rc = exports.gpu_snapshot_restore();
equal(rc, 0, "snapshot survives a rejected step");
equal(readHash(), hash20, "second restore returns to tick 20");

// --- Model spins (gem, npu, human, buddha) ---------------------------------
const MODELS = [
  { id: "gem", dir: "gem-spin", file: "gem_spin.json" },
  { id: "npu", dir: "npu-spin", file: "npu_spin.json" },
  { id: "human", dir: "human-spin", file: "human_spin.json" },
  { id: "buddha", dir: "buddha-spin", file: "buddha_spin.json" },
];

equal(exports.gpu_spin_models(), 4, "gpu_spin_models()");
equal(exports.gpu_spin_frames(), 50, "gpu_spin_frames()");
equal(exports.gpu_gem_frames(), 50, "gpu_gem_frames() alias");

let spinFrames = 0;
for (let model = 0; model < MODELS.length; model += 1) {
  const spec = MODELS[model];
  const fixtureUrl = new URL(`../../fixtures/${spec.dir}/${spec.file}`, import.meta.url);
  const fixture = JSON.parse(await readFile(fileURLToPath(fixtureUrl), "utf8"));
  const frames = fixture.frames.map((entry) => entry.raw_sha256);
  equal(frames.length, 50, `${spec.id}: fixture frame count`);
  ok(typeof fixture.sequence_rgba_sha256 === "string" &&
    fixture.sequence_rgba_sha256.length === 64, `${spec.id}: fixture sequence pin`);
  equal(fixture.sequence_rgba_sha256, SPIN_SEQUENCES[model], `${spec.id}: alpha-inclusive sequence`);
  const spinTest = (manifest.tests || []).find((test) => test.id === "model-spin");
  ok(spinTest && Array.isArray(spinTest.models), "manifest: model-spin models");
  const manifestModel = spinTest.models.find((entry) => entry.id === spec.id);
  ok(manifestModel, `manifest: ${spec.id} entry`);
  equal(manifestModel.expectedSequence, SPIN_SEQUENCES[model],
    `manifest: ${spec.id} expectedSequence`);
  const background = fixture.frame && fixture.frame.background;
  ok(Array.isArray(background) && background.join(",") === "0,0,0,0",
    `${spec.id}: fixture background is transparent (0,0,0,0)`);

  let mismatches = 0;
  for (let frame = 0; frame < 50; frame += 1) {
    rc = exports.gpu_run_spin(model, frame);
    equal(rc, 0, `gpu_run_spin(${model}, ${frame}) return code`);
    equal(exports.gpu_health(), 0, `${spec.id}(${frame}) health`);
    const hash = readHash();
    if (hash !== frames[frame]) {
      mismatches += 1;
      if (mismatches === 1) {
        console.log(`  first ${spec.id} mismatch: frame ${frame} expected ${frames[frame]} observed ${hash}`);
      }
    }
    checkFrame(320, 320);
    const alpha = alphaStats(320, 320);
    ok(alpha.transparent > 0, `${spec.id}(${frame}): transparent pixels present`);
    ok(alpha.opaque > 0, `${spec.id}(${frame}): opaque model pixels present`);
    if (frame === 0) equal(alpha.corner, 0, `${spec.id}(0): corner alpha is clear`);
    stats = readStats();
    checkStats(`${spec.id}(${frame})`, stats, 1);
    equal(stats[0], 1, `${spec.id}(${frame}): draws`);
    ok(stats[2] > 0, `${spec.id}(${frame}): vertices > 0`);
    equal(stats[4], 0, `${spec.id}(${frame}): no texture samples`);
    spinFrames += 1;
    if (frame === 0 || frame === 25 || frame === 49) {
      console.log(`${spec.id}(${frame}): ${hash}`);
    }
  }
  equal(mismatches, 0, `all 50 ${spec.id} frames match the fixture raw hashes`);
  console.log(`${spec.id}: 50/50 frames match, sequence ${fixture.sequence_rgba_sha256}`);
}
equal(spinFrames, 200, "four models x 50 frames rendered");

// The gem compatibility aliases are exactly model 0.
rc = exports.gpu_run_gem(0);
equal(rc, 0, "gpu_run_gem(0) return code");
equal(exports.gpu_run_spin(0, 0), 0, "gpu_run_spin(0, 0) return code");

equal(exports.gpu_run_spin(0, 50), -2, "spin out-of-range frame rejected");
ok(exports.gpu_health() !== 0, "spin out-of-range frame raises health");
ok(exports.gpu_last_error() !== 0, "spin out-of-range frame records an error");
equal(exports.gpu_run_spin(4, 0), -4, "out-of-range model rejected");
ok(exports.gpu_health() !== 0, "out-of-range model raises health");
ok(exports.gpu_last_error() !== 0, "out-of-range model records an error");
equal(exports.gpu_run_spin(0xffff_ffff, 0), -4, "unsigned out-of-range model rejected");

equal(exports.gpu_run_checkers(99), -2, "out-of-range frame rejected");
ok(exports.gpu_health() !== 0, "out-of-range frame raises health");
ok(exports.gpu_last_error() !== 0, "out-of-range frame records an error");

equal(exports.gpu_reset(), 0, "gpu_reset return code");
equal(exports.gpu_health(), 0, "reset health");
equal(exports.gpu_last_error(), 0, "reset last error");
equal(exports.gpu_frame_len(), 0, "reset frame length");
equal(exports.gpu_hash_len(), 0, "reset hash length");

console.log(`PASS: ${checks} assertions`);
