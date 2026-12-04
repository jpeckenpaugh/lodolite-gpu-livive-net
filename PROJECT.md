# Lodolite local prototype project register

The [sprint contract](som.md) defines acceptance. [Adopted design decisions and the implementation plan](pov.md) guide the work. [AGENTS.md](AGENTS.md) governs all assignments. Build and verify the prototype in this workspace. The PM determines readiness for each stage from the assigned agent's handoff and independent verification.

## Stage gates

| Stage | Deliverable | Evidence required for PM acceptance |
|---|---|---|
| 0 · Reproducible baseline | One local verifier, input provenance, toolchain and dependency record | From the workspace root run `python3 tools/verify-baseline.py` using the sibling Tiny checkouts by default, or pass `--model /path/to/TINY.BIN --tiny-core /path/to/tiny-core`. Verify submodule identity, existing crate tests, model and layer hashes, all three integer output hashes and all three frame hashes. Verify an actionable diagnostic on missing external input. |
| 1 · Native tensor | Resumable-by-design, tick-stepped projection session, scalar reference, Rust Tiny comparison and counters | Fixed vectors agree exactly with the integer reference and across batch sizes. Two submissions reuse one import and perform 72 active tile loads total. Record Tiny error, cycles, bytes and both utilization measures. |
| 2 · Native raster | Caller-backed framebuffer, fill, clipped color-key blit, present, timed Checkers replay | Match all three frame hashes, exact dirty tiles, idle presentation and the intermediate 60 Hz frame. Exercise clipping and transparency at the pixel level. |
| 3 · Resume | Snapshot and restore for projection and raster | Resume mid-projection with identical output on the same completion tick. Restore between draw and present and reproduce pending dirty tiles and pixels, then continue replay. |
| 4 · Browser and report | Wasm interfaces, browser parity runner and reproducible benchmark report | Run both real workloads in a documented browser and match native results. Report cold and repeated calls, virtual cycles, elapsed time, transfer boundaries and requested/achieved frame rates. Bundle workloads, interfaces, replay tests and report. |
| 5 · Upstream decision | Measured bottlenecks, reusable pieces and candidate upstream changes | Present the evidence, smallest proposed changes, proposed regression checks and pieces that should stay local. Obtain the user's decision before upstream implementation. |

Stages 1 and 2 may proceed independently. Stage 3 needs both devices to finish its combined gate. Stage 4 closes the prototype sprint. Stage 5 is the later integration review.

## Status and handoff register

Fixture preparation is verified in the prior PM handoff. The [projection fixture](fixtures/tiny-wq0.json) pins Tiny 2.1 layer wq[0], input provenance and three output digests. The [Checkers fixture](fixtures/checkers-replay.json) pins three timed positions and frame digests. A prior independent calculation reproduced these hashes. Stage 0 independently reproduced the baseline and the PM accepted the gate.

| Stage | Status and owner | Editable paths | Verification / evidence | Blockers or next action |
|---|---|---|---|---|
| 0 | Accepted by PM. Baseline and independent verifier | `tools/verify-baseline.py` | Ten digests and 121 tests. See handoff below. | Inputs are available locally. |
| 1 | Accepted by PM after independent native checks. Tensor owner. | `poc/quant/` | `python3 poc/quant/verify.py` checks the pinned Rust reference, six batches and repeated import/tile counts. | Re-run after component or fixture changes. |
| 2 | Accepted by PM after independent native checks. Raster owner. | `poc/raster/` | `cargo test --workspace --locked --offline` includes four pixel, clipping, dirty tile and replay tests. | Re-run after component or fixture changes. |
| 3 | Accepted by PM after independent resume checks. Tensor and raster owners. | `poc/quant/`, `poc/raster/` | Three tensor tests and four raster tests cover progress, outputs and pending presentation. | Python checked load tick 7, partial-sum tick 389 and pending raster presentation at tick 20. |
| 4 | Accepted by PM following independent browser parity, benchmark and provenance verification. Browser owner. | `poc/wasm/`, `tools/browser/`, `reports/` | Quick correctness evidence and performance report are separate outputs. | Ready for local review and reruns. |
| 5 | PM accepted the independently reviewed local proposal deliverable. | Proposal owner holds `docs/upstream-proposal.md`. | [Upstream integration proposal](docs/upstream-proposal.md), based on accepted Stage 4 evidence. | User decision required before upstream implementation. |

For each dispatch, record the named owner and actual editable paths. On handoff add exact command, working directory, input revisions, evidence location, observed results, independent reviewer, unresolved blockers and next owner. Record a stage as accepted only with the PM's decision and evidence. Escalations identify what was attempted, which outcome is blocked, available options and the recommended decision.


### Stage 0 accepted handoff

The baseline agent delivered `tools/verify-baseline.py`. The independent verifier ran `python3 tools/verify-baseline.py` from the workspace root with the default sibling inputs. The command exited 0, checked ten digests and passed 121 Rust tests including the doctest. The submodule was clean at `f6a0ae829509d4ed1c1631e25a13122eb73e7ad4`. The run used Python 3.9.6 and Cargo/rustc 1.99.1. Separate negative checks passing missing paths through `--model` and `--tiny-core` each exited 1. The PM accepted Stage 0 on independent evidence. The PM authorized native tensor and raster development after this gate.


## Review and reproduce locally

Run from the repository root. The quick gate needs Python 3.9+, Git, Cargo, rustc, the installed `wasm32-unknown-unknown` target, Chrome or Chromium, the pinned Lodolite submodule, and the Tiny model and reference files identified in [the contract](som.md). By default the model is `../tiny-rs-livive-net/dos/TINY.BIN` and the Rust reference crate is `../xbox-hv/tiny-rs/tiny-core`. Use `--model` and `--tiny-core` for alternate paths on the unified command. Use `--browser` for an alternate Chrome executable. The real browser run uses an ephemeral profile and a loopback HTTP port. The verifiers use only Python's standard library.

| Purpose | Command |
|---|---|
| Reproduce the quick verification evidence, including the baseline and real browser | `python3 tools/verify-prototype.py --quick` |
| Compare with the saved quick report without overwriting it | `python3 tools/verify-prototype.py --quick --output /tmp/lodolite-quick-review.json` |
| Inspect clipped blit, dirty-region and tensor-resume unit/integration tests | `cargo test --workspace --locked --offline` |
| Run native observation checks alone | `python3 tools/verify-native-quick.py` |
| Reproduce fidelity against Tiny's actual Rust math and the six native batch sizes | `python3 poc/quant/verify.py` (requires the Tiny Rust reference crate and Cargo's offline cache for its dependencies, including libm 0.2.16) |
| Re-run the paced browser and tensor benchmarks into a separate file | `python3 tools/browser/verify.py --benchmark --output /tmp/lodolite-browser-review.json` |

The [quick report](reports/quick-verification.json) includes the input and source fingerprints, commands, toolchain, browser version, expected and observed hashes, cycle and tile counters, coverage and diagnostics. All three checks must pass. A missing prerequisite, a failed assertion, an absent child report or an unavailable browser yields a nonzero exit. The unified command writes the latest result even on failure. Use `--output` to retain earlier evidence. The [browser benchmark](reports/browser-benchmark.json) records the wall-clock runs separately.

### Independent quick handoff

The native and browser verification owners supplied observation drivers and Python comparisons. The gate reviewer ran each through the unified command. Native Python compared every integer for repeated three-row submissions and single submissions, checked 17 full-frame observations including restored presentations, and verified completion ticks after restoring inside a load and after partial sums existed. Browser Python checked both submitted tensor outputs and 74 presentations across 1, 10 and 60 Hz. Coverage includes exact frame digests at the named ticks. Diagnostics were independently exercised with a missing model, a changed observed native output element, an all-zero browser result, and a blocked loopback listener. Each check detected its failure.

The independent reviewer also ran the native workspace suite (seven tests) and `python3 poc/quant/verify.py`. Across three fixture rows plus one ramp input, maximum absolute deviation from Tiny's Rust matvec was 0.020091534 and RMS deviation was 0.004140936. All six batch sizes reported one import, 72 tile loads and 18,432 weight bytes for two submissions. The PM accepted Stages 1–3 and browser correctness on this evidence. The browser benchmark uses two warmups and five timed submissions per batch, including host input and output copies. The paced canvas run times presentations including idle calls. Logical dirty rectangle bytes measure requested Canvas updates. These host timings do not establish physical scan-out rates.

### Independent benchmark and integration review

An independent paced Chrome run reproduced the expected simulation cycles, transfer counters and utilization for six tensor batches, all three raster presentation counts and region byte totals, and identical parity and frame hashes. The final saved browser report identifies the Apple M4 host, Chrome build, release Wasm target and exact cargo command, Tiny model and layer hashes, trace hash and tested Wasm binary digest. The gate reviewer matched the final binary digest against the quick report and the built Wasm file. The PM accepted Stage 4. The integration proposal's numerical claims and links were checked against those reports and the native scheduler. The proposed first upstream change is a benchmark regression for the pinned Tiny layer. The PM accepted the Stage 5 proposal for user review. Upstream implementation awaits the user's decision.
