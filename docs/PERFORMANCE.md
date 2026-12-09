# Performance baseline

Status: **measurement artifact, not a product or release claim.** The committed
report is [`reports/gpu-baseline.json`](../reports/gpu-baseline.json); the
generator is [`tools/perf-baseline/`](../tools/perf-baseline/).

This baseline records how long the software GPU takes on one host for the named
workloads, and the deterministic counters each workload produces. It exists so a
later change can be compared against a known, reproducible state without
re-deriving the M1/M1b harnesses.

## What it measures

| Workload | Path | Host time | Deterministic values |
|---|---|---|---|
| Checkers, 1280×720, 600 ticks | native `lodolite-raster` fill/blit/present | render, readback, hash and elapsed, separated | pixels written, present regions/bytes, samples |
| Checkers, 1280×720, 600 ticks | native `lodolite-gles` instanced/procedural | render, readback, hash and elapsed, separated | draws, instances, vertices, fragments, primitive tests, texture samples, bytes, cycles |
| UI composite, 1280×720, 60 frames | native `lodolite-gles`, cached vs direct static layer | per-frame render only | draws, vertices, fragments, texture samples, bytes, cycles, final frame SHA-256 |
| Four model spins, 320×320, 50 frames | native `lodolite-gles` GLSL path | full-sequence render only, readback separate | per-frame SHA-256, sequence SHA-256, draws, vertices, fragments, primitive tests, bytes, cycles |
| Reference, 128×128 | committed wasm in headless Chrome | one call per sample | draws, instances, vertices, fragments, texture samples, bytes, cycles, FNV hash |
| Checkers, 1280×720, frames 0/1/2 | committed wasm in headless Chrome | three calls per sample | accumulated counters, three SHA-256 hashes |
| Four model spins, 320×320, 50 frames | committed wasm in headless Chrome | one full 50-call "Verify 50" per sample | accumulated counters, 50 frame hashes, sequence pin |

The native numbers reuse the existing fair-timing harnesses:

- `poc/gles/examples/checkers_bench.rs` (M1) separates render, readback and
  hashing, and compares only `render_ns` between paths.
- `poc/gles/examples/ui_composite.rs` (M1b) times only the per-frame render call
  and requires exact cached-vs-direct frame parity.
- `poc/gles/examples/spin_bench.rs` is measurement-only. It performs exactly the
  commands in `model_spin.rs`, checks every frame hash and the sequence pin
  against the fixture, and times the render calls without writing frames. It
  changes no rendered output.

The browser numbers instantiate the committed `web/lodolite_gpu_web.wasm` in
Chromium and call the same exports the panel uses:
`gpu_run_reference`, `gpu_run_checkers(0..2)` and
`gpu_run_spin(model, frame)` for all 50 frames. The panel itself is left
unmodified. Browser host time scopes the device calls: it includes wasm
execution and reading the per-call hash/stats, but excludes the panel's DOM
updates, canvas painting and presentation. Panel-reported host time is therefore
slightly higher and is not what this report records.

## Reproduce

Requirements: Rust toolchain from the report, Node 22+ (built-in WebSocket),
`python3`, `curl`, and Chrome or Chromium. No npm dependencies. The native
examples need no browser; the browser section needs the local server and Chrome.

From the repository root:

```sh
sh tools/perf-baseline/run.sh
```

The script builds the release examples, runs the native harnesses, starts a
local HTTP server and headless Chrome, measures the browser path, and rewrites
`reports/gpu-baseline.json`. It takes roughly a minute on the recorded host.
Overrides:

```sh
OUT=/tmp/gpu-baseline.json sh tools/perf-baseline/run.sh
KEEP=1 sh tools/perf-baseline/run.sh        # keep intermediate reports
CHROME="/path/to/Chrome" sh tools/perf-baseline/run.sh
```

To verify determinism, run the tool twice and compare the counters:

```sh
OUT=/tmp/run1.json sh tools/perf-baseline/run.sh
OUT=/tmp/run2.json sh tools/perf-baseline/run.sh
```

The deterministic fields must match exactly. Host-time samples will not match:
they are wall-clock measurements on a shared machine.

The underlying examples can also be run directly:

```sh
cargo run --release -p lodolite-gles --example checkers_bench
cargo run --release -p lodolite-gles --example ui_composite
cargo run --release -p lodolite-gles --example spin_bench -- --help
```

## Reading the report

- `toolchain` and `host` identify the machine and compilers. The numbers are
  only meaningful for that host.
- `inputs` records SHA-256 digests for the committed wasm, manifest, fixtures,
  panel sources and the measurement examples. A different wasm or fixture is a
  different baseline even if the schema looks the same.
- `native_gles.checkers` reports separate `render_ns`, `readback_ns`, `hash_ns`
  and `elapsed_ns` spreads (min/median/max plus every sample). Readback and
  hashing are verification overhead; compare render only.
- `native_gles.ui_composite` reports cached and direct render spreads, counters
  and the shared final-frame digest.
- `native_gles.model_spin` reports one full-sequence render spread per model and
  the frame/sequence digests.
- `browser_panel` reports `samples_ms` spreads for Reference, Checkers and each
  model's full 50-frame run, plus the accumulated stats counters and hashes.
- `determinism` records the checks the generator enforced. It fails the run if
  counters change between repeated samples, a fixture hash mismatches, or
  cached/direct frame parity breaks.

Host-time samples use `min`, `median` and `max`, with the raw samples retained.
The median of the timed runs is the headline number; warmups are excluded.

## What the numbers do and do not establish

They establish:

- the relative cost of the named workloads on the recorded host and toolchain;
- the deterministic draw/vertex/fragment/sample/byte/cycle counters and exact
  frame digests for those workloads;
- that cached UI compositing saves draws and simulated cycles versus a full
  redraw while producing byte-identical frames;
- that the native and browser spin counters agree for the same 50-frame work.

They do not establish:

- a physical display refresh, scan-out or compositor rate;
- GPU hardware performance: both paths are software rasterizers, and the wasm
  path runs on the CPU inside Chromium;
- a cross-machine ranking, a speedup claim, or a latency guarantee;
- that host time will repeat. Only the counters and digests are deterministic.

The report's `notes` array repeats the one-machine wall-clock and simulated-cycle
caveats in machine-readable form.

## Relation to the M1/M1b reports

[`reports/gles-m1.json`](../reports/gles-m1.json) and
[`reports/gles-m1b.json`](../reports/gles-m1b.json) are the stage-acceptance records for
the Checkers and UI-composite workloads. They include the admission decisions
and the same fair-timing method.

This baseline is a consolidated snapshot: it reuses those measurement paths,
adds the 50-frame spin sequences and the browser panel's wasm path, and pins all
inputs in one file. It does not replace the stage reports or change their
conclusions. In particular, the M1 record's draw-call win remains a draw-call
win, not a host-time win; the M1b record remains the authority on the
cached-vs-direct comparison.

## Validation performed

The checked-in run was verified by running the tool twice on the recorded host
and comparing every counter and digest. All counters matched; host medians
differed within normal machine noise. The generator itself aborts on counter
drift, hash mismatch or frame-parity failure, so a successful run is the
determinism check.

The wider gates still apply:

```sh
cargo test --workspace --locked --offline     # 70 tests
node web/wasm/smoke.mjs                       # 5,785 assertions
git diff --check
```
