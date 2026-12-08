# Point of View — Lodolite Accelerator Extension Sprint

Reviewed `som.md` against the actual crate in `lodolite-livive-net/` (`src/array.rs`,
`src/scheduler.rs`, `src/mesh.rs`, `docs/DECISIONS.md`, README, benches).

## Adopted decisions

Use the [updated acceptance contract](som.md) and its fixtures for M0. The review and proposed milestones below record the original options. The selected layer is Tiny 2.1 `wq[0]`. Session imports persist across submissions and the baseline reloads each array tile per sweep. The raw result is i32 and dequantization runs in software. Run the final timing and presentation workload in a browser. Tensor and raster can land independently; sprint completion requires both workloads and the combined report.

Before building M1, inspect the existing phase-0 Tiny harness in the sibling Lodolite checkout (`benchmarks/tiny`, commit `53ffd8a58d7ffa8a24d4f9b4774ae56a73768cdd`). It already integrates Tiny's Rust reference and activation quantization. The sprint submodule is pinned separately. Reuse verified behavior without assuming the harness is available in that submodule. The reference Rust source in the local Tiny workspace has no Git commit; the acceptance contract identifies the relevant files by content digest.

## What makes sense

- **The tensor workload targets the right bottleneck.** A weight-stationary
  16 × 16 array is poor at batch-1 GEMV and much better when several activation
  rows stream under one resident weight tile. The crate already implements that
  path: `gemm_i8_streamed` (v2a), `gemm_i8_shadowed` (v2b), and the 2 × 2 mesh
  (v2c). Single-vector vs batch, cycles per vector, utilization, and bytes moved
  are the correct measurements. Requiring identical per-vector outputs across
  modes is a good non-negotiable.
- **A real model projection beats a random matrix.** It forces weight layout,
  scales, and zero-points into the open.
- **Determinism plus snapshot/restore is a strong acceptance test** for a pure-FSM
  simulator, and it is cheap to verify: snapshot, run N ticks, restore, replay,
  compare counters and outputs.
- **The raster surface is mostly right.** `fill_rect` / `blit` / `present` is a
  sensible minimal device. Dirty-region reporting is testable and meaningful.
  Decoupling draw timing from observation cadence is correct: the recorded
  command log is the source of truth and 10 Hz / 1 Hz / 60 Hz are sampling
  policies. "Idle board reports no changes" is a simple, strong invariant.
- **Separating simulated cycles from wall-clock Wasm time is essential.** The
  existing benchmarks already do this, and the SoW correctly asks for requested
  vs achieved presentation rate rather than promising 60 Hz in a browser.

## What is missing or underspecified

### Tensor / quantization

1. **"Load its quantized weights into Lodolite once" is physically impossible for
   most Tiny projections.** The array holds one 16 × 16 weight tile (256 weights).
   A 128 × 128 projection needs 64 tiles. "Resident weights" can only mean one
   tile resident while its M rows stream, then reload for the next tile. Separate
   calls reload unless a session stays open. The SoW must define whether "once"
   means per residency, per batch, or per model.
2. **No model artifact contract.** Which Tiny model and revision, which layer,
   K/N dimensions, weight layout, per-tensor vs per-channel scales, zero-points,
   bias, file format, expected outputs, and tolerance. Without a pinned artifact,
   "matches the scalar reference" is unfalsifiable.
3. **"Quantized" is ambiguous.** The array is INT8 × INT8 → i32. There is no
   scale, zero-point, requantization, or saturation hardware. Scales must be
   applied after accumulation in software. The integer formula, rounding rule,
   and dequantization location must be specified.
4. **Saturation is referenced but the crate explicitly has none.**
   `docs/DECISIONS.md` states the accumulator bound is `16 * 128 * 128 = 262_144`
   and saturation is unreachable. If saturating INT8 output is wanted, that is a
   new requantization unit, not a documentation task.
5. **"Measure deviation from Tiny's current Rust projection" assumes that
   projection exists and is runnable.** It needs its own pinned source, build,
   and test vectors, or it becomes an open-ended side quest.
6. **"Bytes transferred" is undefined.** Across the Wasm ABI? Weight loads inside
   the simulator? Guest ↔ host copies? These produce very different numbers.

### Raster / display

7. **No pixel format, stride, origin, or buffer ownership.** RGBA8888 vs BGRA,
   top-left vs bottom-left, guest linear memory vs host-owned surface, row
   padding, maximum dimensions. A 1280 × 720 RGBA buffer is ~3.7 MB, which forces
   heap allocation and interacts badly with the crate's zero-allocation story
   unless the caller supplies the buffer.
8. **`present` semantics are unclear.** Does it copy the surface, return dirty
   rectangles, clear the dirty set? Is dirtiness "since last present" or "since
   creation"? What does an idle present do?
9. **`blit` edge cases are unlisted:** negative destination coordinates, source
   rect out of bounds, zero-size rects, color-key comparison on packed pixels vs
   channels, overlapping source/destination, integer overflow.
10. **The clock domain is ambiguous.** Is 10 Hz relative to the virtual 500 MHz
    NPU clock, wall time, or a simulation tick counter? "Identical pixels at
    common simulation ticks" only works if sampling is a pure function of the
    draw log and tick, not wall-clock time.
11. **The Checkers workload is underspecified:** board dimensions, palette,
    sprite format, move notation, and dirty-region granularity (tile grid vs
    bounding boxes).
12. **No performance thresholds.** "Report cycles, utilization, bytes" is
    measurable; nothing states what counts as acceptable. A PoC can establish
    baselines, but acceptance reads as qualitative.

### Cross-cutting

13. **No Wasm ABI contract.** `wasm-bindgen` vs bare `extern "C"` exports,
    string/JSON passing, buffer ownership, error handling, browser vs Node
    harness.
14. **No snapshot format.** What is captured (cores, south/east pins, counters,
    scheduler cursor, partially filled output buffer), whether it is versioned,
    and its size budget. `VirtualNpu` exposes no setters and does not implement
    `Clone`, so mid-flight restore requires an additive core change.
15. **No build/CI integration** for a second crate, browser tests, or the model
    fixture. The core crate is intentionally dependency-free `no_std`; the
    Wasm/host layer must live elsewhere.
16. **The SoW does not acknowledge existing v2a/v2b/v2c work**, so it risks paying
    for streaming, shadowing, and mesh features that already exist.

## Where I disagree

1. **Drop or explicitly scope saturation.** The current arithmetic cannot
   saturate, and adding output requantization changes the hardware model.
   Document the i32 bound and declare saturation out of scope for this sprint.
   If output INT8 is required, make it its own deliverable with a saturating
   requant unit and tests.
2. **Reword "load weights once."** For K/N larger than 16, residency is per tile.
   Specify "load each tile once per batch sweep and reuse it across all activation
   rows in that sweep."
3. **Rasterization is not an NPU extension.** It is a deterministic memory device
   plus a dirty tracker. Keep it in a separate `lodolite-raster` crate/device
   model and do not pretend it exercises the systolic array.
4. **"Both workloads ship together" is unnecessary coupling.** Land them as
   independent crates and merge only for the final report. A failure in one
   should not block the other.
5. **"Accelerator output matches the scalar reference" should mean an integer
   quantized reference, not Tiny's float output.** Float comparison needs a
   tolerance and conflates quantization error with simulator correctness. Keep
   two numbers: bit-exact vs integer reference, and error vs the float model.
6. **Do not promise 60 Hz in Wasm.** The SoW already hedges with requested vs
   achieved, but the PoC should treat 60 Hz as a replay cadence, not a throughput
   target. A 3.7 MB surface at 60 Hz is ~221 MB/s of copying before rendering.
7. **A single "array utilization" number is gameable.** Always report compute-only
   and load-inclusive utilization separately, matching the existing README.

## PoC plan for this temporary repo

### Layout

Keep the submodule as the upstream dependency and add new top-level crates:

```
Cargo.toml                      # workspace; members = ["poc/*"]
lodolite-livive-net/            # existing submodule
poc/
  quant/                        # projection session + scalar reference + fixtures
  raster/                       # framebuffer device + dirty tracker + checkers
  wasm/                         # cdylib, wasm-bindgen, JS/HTML harness
  fixtures/                     # tiny_layer.json, checkers_moves.json
docs/
  QUANT_CONTRACT.md
  RASTER_CONTRACT.md
  SNAPSHOT.md
tools/
  report/                       # JSON -> markdown report generator
```

The workspace root depends on `lodolite-livive-net` by path. The core crate stays
`no_std` and dependency-free; `poc/wasm` is the only crate with `wasm-bindgen`
and `std`.

### Contracts to write first (M0)

- **Quant contract:** weight tensor shape/layout, per-channel vs per-tensor scale
  representation (prefer integer fixed-point multipliers + shifts for
  bit-exactness), zero-points, bias, accumulator formula, dequant formula,
  rounding mode, output type. Assume i32 output + caller-side dequant unless
  INT8 output is confirmed.
- **Projection session contract:** `load_tile`, `stream_rows`, `finish`, explicit
  residency boundaries, and a documented statement that weights are tile-resident,
  not whole-matrix-resident.
- **Snapshot contract:** version byte, NPU state, projection cursor, pending
  output buffer cursor, counters, raster state. Round-trip must be byte-identical.
- **Raster contract:** RGBA8888 packed `u32`, top-left origin, no row padding,
  caller-supplied buffer, 16 × 16 dirty tiles, clip/color-key rules, `present`
  clears dirtiness and returns regions.
- **ABI contract:** `wasm-bindgen` for the PoC, typed arrays for pixels, structs
  for counters. Document that this is not the final ABI.

### Milestones

**M1 — Tensor projection (native first).**
Build a `ProjectionSession` in `poc/quant` that drives `load_weight_tile` /
`step` / `south_outputs` one tick at a time for a fixed K × N weight tile,
streams M rows, and records counters. Use `gemm_i8_streamed` as the whole-call
correctness oracle. Implement the scalar/integer reference and compare bit-exactly
on shapes `1×1×1`, `1×16×16`, `1×17×33`, and batches `B = 1, 2, 7, 16, 17, 128`.
Report cycles/vector, compute-only and load-inclusive utilization, and bytes under
an explicit definition.

**M2 — Raster device (native).**
Implement `Raster` with `fill_rect`, `blit`, `present`, tile-based dirty tracking,
and a checksum. Tests: fills, negative/oversized rects, clipped blits, color-key
hit/miss, transparent sprites, zero-size, idle present, 1280 × 720. Add the
Checkers workload as draw commands with tick timestamps and a fixed move log.

**M3 — Determinism and mid-flight restore.**
Add an additive `snapshot()` / `restore()` to the submodule's `VirtualNpu`
(derive `Clone`/`Copy` or expose a snapshot struct; no cycle-behavior change).
Make `ProjectionSession` resumable and snapshot the full session. Test: snapshot
at every tick for small shapes, restore, replay, compare outputs and counters;
for raster, snapshot mid-draw-sequence and verify the final checksum. Do this
before the Wasm layer because it exposes hidden coupling.

**M4 — Wasm layer.**
`poc/wasm` exposes tensor and raster APIs plus counters. Use `wasm-bindgen-test`
with headless Chrome (or Node if browser is not required). Verify native and Wasm
outputs are identical. Measure wall-clock per call and compare against virtual
cycles at 500 MHz.

**M5 — Cadence replay and report.**
Implement a sampler that interprets the recorded draw log at 10 Hz / 1 Hz / 60 Hz
and presents at the corresponding tick boundaries. Assert identical framebuffer
checksums at common ticks across all three cadences. Generate a report with model
artifact hash, build/toolchain, browser, machine, shapes, cycles, utilization,
bytes, wall time, and requested vs achieved present rate.

### Phase order and effort

Roughly: M0 half a day, M1 one day, M2 one day, M3 one to two days, M4 half a
day, M5 one day. Build M1 and M2 independently so either can ship as a partial
PoC.

### Risk register

| Risk | Mitigation |
|---|---|
| No pinned Tiny artifact/layer | Block M1's real-model comparison; use a documented synthetic fixture until provided, and label it clearly in the report. |
| "Weights loaded once" impossible > 16 × 16 | Reword to per-residency reuse; document the 256-weight capacity. |
| Saturation contradicts current model | Scope out; document the i32 bound. |
| Snapshot needs private core state | Additive patch to the submodule, or vendor a patched copy with a diff; test cycle invariance. |
| 3.7 MB framebuffer / 60 Hz copy | Caller-supplied buffer, dirty-tile copies only, report requested vs achieved. |
| Raster is not NPU work | Separate crate; do not claim array utilization for it. |
| Both deliverables coupled | Independent crates, independent test suites, combined report only at the end. |

### Immediate next steps

1. Create the workspace skeleton and empty crates.
2. Write `docs/QUANT_CONTRACT.md`, `docs/RASTER_CONTRACT.md`, `docs/SNAPSHOT.md`.
3. Add the additive snapshot API to `lodolite-livive-net` and prove existing cycle
   tests still pass.
4. Implement the integer reference and `ProjectionSession`, then the raster device.
5. Only then add the Wasm harness and report generator.

### Blocking questions before M1

1. What exactly is "Tiny" (repo/revision/layer)?
2. Is the desired output i32 (caller dequantizes) or saturating INT8 (new hardware
   behavior)?
3. Is the Wasm target browser (`wasm-bindgen` + headless Chrome) or bare Node/WASI?

These answers change the contracts, not the overall plan.
