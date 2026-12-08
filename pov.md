# Point of view — Lodolite accelerator extension sprint

## Adopted decisions

The local prototype and its verification evidence are committed in `0b626cf`. The PM accepted the six stage deliverables. The remaining decision is whether to begin the proposed benchmark-only upstream patch. The original pre-implementation review, risk register and estimates are available with `git show 0b626cf:pov.md`. [Acceptance contract](som.md) · [Stage register and reproduction commands](PROJECT.md) · [Upstream proposal](docs/upstream-proposal.md)

| Design question | Implemented choice and evidence |
|---|---|
| Which projection and output? | Tiny 2.1 attention query layer `wq[0]` has 96 input columns and 96 output rows. Per-row INT8 weights and quantized activations produce i32 dot products. The native comparison driver dequantizes for comparison with Tiny’s floating-point Rust projection. [Projection](poc/quant/src/lib.rs) · [Comparison driver](poc/quant/verify.py) |
| What survives a submission? | The session retains one 9,600-byte layer import. Each submission loads 36 active tiles (9,216 bytes) into the array. The browser report records the two utilization denominators and host input and output copy sizes. [Benchmark](reports/browser-benchmark.json) |
| How does a checkpoint work? | Tensor checkpoints save the job and counters, retain the immutable layer, and reconstruct the array by replaying the current tile prefix. Raster checkpoints preserve the surface, pending dirty regions and Checkers cursor. Both are in-memory checkpoints. [Tensor restore](poc/quant/src/lib.rs) · [Raster replay](poc/raster/src/checkers.rs) · [Wasm checkpoint calls](poc/wasm/src/lib.rs) |
| How do callers run it? | The workspace contains `no_std` quant and raster crates. Quant uses `alloc`. The browser wrapper uses Rust `std` and exports a single-session C ABI. JavaScript passes typed-array views into Wasm linear memory and reacquires them after allocating calls. The Python runner drives a real headless Chromium browser. [Workspace](Cargo.toml) · [Wasm exports](poc/wasm/src/lib.rs) · [Browser runner](tools/browser/verify.py) |
| What does display timing measure? | A 600-tick/s replay applies drawing commands before sampling. The benchmark counts requested dirty-region bytes and measures host-paced Canvas presentation calls, including idle calls. Physical display refresh and GPU transfers are outside the measured interval. [Browser workload](tools/browser/run.js) · [Report](reports/browser-benchmark.json) |

The sibling Lodolite checkout supplied prior art for the Tiny comparison and activation quantization in `benchmarks/tiny` at commit `53ffd8a58d7ffa8a24d4f9b4774ae56a73768cdd`. This prototype uses the separate submodule revision recorded by the baseline verifier. The Rust reference files from the local Tiny workspace are identified by content hash in the [sprint contract](som.md).

## Original design rationale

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
  original simulator benchmarks distinguish virtual cycles from native execution
  time. The browser benchmark extends that distinction to Wasm and records the
  achieved presentation rate for each requested cadence.
