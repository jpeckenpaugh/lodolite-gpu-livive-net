# Statement of Work — Lodolite Accelerator Extension Sprint

**Objective.** Extend Lodolite to support two workloads: **quantized tensor projections** using its existing 16 × 16 systolic array, and **deterministic 2D rasterization** through a basic framebuffer driver. Deliver each capability as a working Rust `no_std` implementation with a Wasm-callable interface, a representative workload, and reproducible correctness and performance measurements.

The local prototype fulfilled this contract in commit `0b626cf`. The [project register](PROJECT.md) links the accepted evidence and reproduction commands. The [upstream integration proposal](docs/upstream-proposal.md) covers the separate decision about adoption.

## 1. Quantized tensor operations

Use one linear projection from Tiny as the reference workload. Import its quantized weights into a projection session once, then apply those weights to either a single activation vector or a batch. This exercises two conditions that matter for inference: how efficiently the array handles one vector during character generation, and how much utilization improves when several vectors share the same weights.

| Deliverable | Acceptance criterion |
|---|---|
| Weight-loading and projection interface | A caller can load the selected projection from the existing Tiny model artifact, submit activation vectors, and retrieve results. Repeated submissions reuse the imported projection. Count each on-array tile load separately. |
| Arithmetic specification and scalar reference | Document activation quantization, weight scales, accumulator width, rounding, and saturation. Accelerator output matches the scalar reference under those rules. Measure any deviation from Tiny’s current Rust projection separately. |
| Single-vector and batch benchmarks | The same vectors produce identical per-vector outputs in both modes. Report cycles per vector, array utilization, bytes transferred, and elapsed Wasm execution time across the tested batch sizes. |

### Reference projection and repeated submissions

Use the first attention query projection, `wq[0]`, from [Tiny 2.1 TINY.BIN at the pinned revision](https://github.com/jpeckenpaugh/tiny-rs-livive-net/blob/29f259acf3bf13fef117e68a4859252ef0974c83/dos/TINY.BIN). Verify the artifact and layer digests in [the projection fixture](fixtures/tiny-wq0.json). Its 96 output rows each contain a little-endian float32 scale and 96 signed weight bytes in input-column order. The projection has zero bias and symmetric zero-points.

For each finite float32 activation row, use Tiny's symmetric quantizer. Set `m = max(1e-20f32, max(abs(x)))`, multiply each element by `127/m`, and round half away from zero to INT8. Return the 96 signed i32 dot products with no saturation. For fidelity measurement, multiply each sum by the activation scale `m/127` and its output-row scale. Compare against Tiny's Rust `matvec` on the original float32 inputs and report maximum absolute and RMS error. This sprint characterizes model deviation. Exact equality with the integer reference gates acceptance.

The fixture vectors before quantization are 96 zeros, a leading one followed by 95 zeros, and alternating +1 and −1 starting with +1. Hash each ordered integer result as 96 little-endian i32 values. For the Rust comparison use the local Tiny workspace's `tiny-core/src/math.rs` (SHA-256 `82369b8b4b88826e7083369a8a078aaa334fc3def8161efecb3abda3c2e07544`) and `src/format.rs` (SHA-256 `5cc17db81a2eb4920a48ba71068081e05d33f02c7950a436bba867d3abeedd7b`). Record the Rust build inputs with the benchmark report.

The native model loader accepts the full TNY2 artifact. In the browser the runner verifies the model digest and the host extracts the 9,600-byte layer for the Wasm import. The session import counter counts these layer bytes. Import the projection once per session. The single-array baseline streams every activation in a submission under each of 36 active 16 × 16 tiles. Submit the same batch twice on one handle, reusing the output buffer. Assert one model import, 36 tile loads per submission (9,216 weight bytes each sweep), and identical fresh outputs. Report model-import bytes, array weight bytes, and guest/host copies separately. For batches of 1, 2, 7, 16, 17, and 128, report compute-only and load-inclusive utilization. Time session setup and repeated submissions separately in the browser and record warm-up, repetition count, and the timed interval.

## 2. Deterministic 2D rasterization

Add a framebuffer device with three guest-facing operations: `fill_rect`, `blit`, and `present`. A blit copies a source rectangle into the framebuffer with clipping and optional color-key transparency. `present` makes the completed surface and its changed regions available to the caller. A Checkers board, piece placement, and recorded move sequence provide the reference workload.

| Deliverable | Acceptance criterion |
|---|---|
| Raster device and basic graphics driver | A Wasm caller can draw a board and move a piece using the driver. Pixel-level tests cover fills, clipped blits, and transparent sprites. |
| Dirty-region reporting | A piece move identifies the affected board regions. An idle board reports no changes. Benchmarks distinguish pixels written by the rasterizer from bytes copied for presentation. |
| Configurable framebuffer observation | Demonstrate a **1280 × 720 display targeting 10 Hz by default**, a low-frequency view at 1 Hz or slower, and a focused replay sampled at 60 Hz. All three reproduce identical pixels at common simulation ticks. |

The observation cadence belongs to the caller. The raster workload will retain timed drawing commands so a 60 Hz replay can expose changes between default 10 Hz samples. Benchmark reports distinguish requested cadence from achieved presentation rate on the test machine. The browser report measures host-paced Canvas calls and counts logical dirty-region bytes submitted for presentation.

### Checkers replay fixture

Use [the timed positions and expected frame digests](fixtures/checkers-replay.json). The caller supplies a tightly packed 1280 × 720 RGBA8 surface with top-left origin. At tick 0, fill the surface with `101010ff` and draw an 8 × 8 board at the origin with 16-pixel squares. Even column-plus-row parity uses `e0c080ff` and odd parity uses `604020ff`. Blit one 16 × 16 sprite at the listed square. Its local pixel (x,y) is `c03030ff` where `(2x−15)² + (2y−15)² ≤ 100`; every other sprite pixel uses the transparent key `00000000`. Each move repaints the old square and blits the sprite at its new square. This fixture exercises the graphics driver independently of game rules.

Replay each observation cadence from the same initial state. The trace clock is 600 ticks/s. Apply commands before sampling on the same tick. The 60, 10, and 1 Hz observers sample every 10, 60, and 600 ticks respectively, starting at zero. Compare SHA-256 over the entire surface in row-major RGBA byte order. At tick 20 only the 60 Hz observer sees the first move; by tick 60 both faster observers must see the second move. At tick 600 all three must agree.

Dirty regions cover aligned 16 × 16 tiles written since that observer's previous presentation. First presentation covers the entire initialized surface. At 60 Hz, the exact dirty tiles at tick 20 are (2,5) and (3,4); at tick 40 they are (3,4) and (4,3). The intervening and subsequent idle presentations report an empty set. At 10 Hz the first post-initial presentation includes all three touched tiles. Equivalent merged rectangles must cover exactly the same tiles. Restore the 60 Hz run after the tick-20 commands and before presentation. Verify that the next presentation reproduces both the frame digest and the pending dirty tiles, then continue through tick 600.

## Verification and completion

Both workloads must support deterministic stepping and snapshot restoration. For tensors, restore a projection in flight and verify identical output on the same completion tick. For rasterization, restore during a recorded draw sequence and verify the framebuffer checksum after subsequent commands.

The sprint is complete when **both interfaces, both reference workloads, the replay tests, and the benchmark report** ship together. The report will separate simulated accelerator cycles from actual Wasm execution time and identify the model artifact, workload, build, browser, and machine used. The sprint establishes a measured baseline for future optimization.
