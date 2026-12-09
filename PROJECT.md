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

The PM accepted the prototype through Stage 4 and the Stage 5 proposal. The local implementation and reviewed reports are recorded in commit `0b626cf`. The next decision is whether to authorize the [benchmark-only upstream patch](docs/upstream-proposal.md).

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

Run from the repository root. For a fresh clone, run `git submodule update --init -- lodolite-livive-net` to fetch the pinned simulator. For a rustup-managed toolchain, `rustup target add wasm32-unknown-unknown` installs the browser build target. The quick gate needs Python 3.9+, Git, Cargo, rustc, the installed `wasm32-unknown-unknown` target, Chrome or Chromium, the pinned Lodolite submodule, and the Tiny model and reference files identified in [the contract](som.md). By default the model is `../tiny-rs-livive-net/dos/TINY.BIN` and the Rust reference crate is `../xbox-hv/tiny-rs/tiny-core`. Use `--model` and `--tiny-core` for alternate paths on the unified command. Use `--browser` for an alternate Chrome executable. The real browser run uses an ephemeral profile and a loopback HTTP port. The verifiers use only Python's standard library.

| Purpose | Command |
|---|---|
| Run baseline, native and real-browser checks with a separate review report | `python3 tools/verify-prototype.py --quick --output /tmp/lodolite-quick-review.json` |
| Inspect clipped blit, dirty-region and tensor-resume unit/integration tests | `cargo test --workspace --locked --offline` |
| Run native observation checks alone | `python3 tools/verify-native-quick.py` |
| Reproduce fidelity against Tiny's actual Rust math and the six native batch sizes | `python3 poc/quant/verify.py` (requires the Tiny Rust reference crate and Cargo's offline cache for its dependencies, including libm 0.2.16) |
| Re-run the paced browser and tensor benchmarks into a separate file | `python3 tools/browser/verify.py --benchmark --output /tmp/lodolite-browser-review.json` |

The [quick report](reports/quick-verification.json) includes the input and source fingerprints, commands, toolchain, browser version, expected and observed hashes, cycle and tile counters, coverage and diagnostics. All three checks must pass. A missing prerequisite, a failed assertion, an absent child report or an unavailable browser yields a nonzero exit. Omitting `--output` replaces the tracked `reports/quick-verification.json`, including on failure. Use the separate review path above for routine runs. The [browser benchmark](reports/browser-benchmark.json) records the wall-clock runs separately.

### Independent quick handoff

The native and browser verification owners supplied observation drivers and Python comparisons. The gate reviewer ran each through the unified command. Native Python compared every integer for repeated three-row submissions and single submissions, checked 17 full-frame observations including restored presentations, and verified completion ticks after restoring inside a load and after partial sums existed. Browser Python checked both submitted tensor outputs and 74 presentations across 1, 10 and 60 Hz. Coverage includes exact frame digests at the named ticks. Diagnostics were independently exercised with a missing model, a changed observed native output element, an all-zero browser result, and a blocked loopback listener. Each check detected its failure.

The independent reviewer also ran the native workspace suite (seven tests) and `python3 poc/quant/verify.py`. Across three fixture rows plus one ramp input, maximum absolute deviation from Tiny's Rust matvec was 0.020091534 and RMS deviation was 0.004140936. All six batch sizes reported one import, 72 tile loads and 18,432 weight bytes for two submissions. The PM accepted Stages 1–3 and browser correctness on this evidence. The browser benchmark uses two warmups and five timed submissions per batch, including host input and output copies. The paced canvas run times presentations including idle calls. Logical dirty rectangle bytes measure requested Canvas updates. These host timings do not establish physical scan-out rates.

### Independent benchmark and integration review

An independent paced Chrome run reproduced the expected simulation cycles, transfer counters and utilization for six tensor batches, all three raster presentation counts and region byte totals, and identical parity and frame hashes. The final saved browser report identifies the Apple M4 host, Chrome build, release Wasm target and exact cargo command, Tiny model and layer hashes, trace hash and tested Wasm binary digest. The gate reviewer matched the final binary digest against the quick report and the built Wasm file. The PM accepted Stage 4. The integration proposal's numerical claims and links were checked against those reports and the native scheduler. The proposed first upstream change is a benchmark regression for the pinned Tiny layer. The PM accepted the Stage 5 proposal for user review. Upstream implementation awaits the user's decision.

## Client portal integration

The portal integration owner registered `cp-livive-net/` from `git@github.com:jpeckenpaugh/cp-livive-net.git` at `2bcf1ee7b671356ec2b03e0b22bac1472f47e02c`, the observed `main` tip. Editable paths were `.gitmodules`, the `cp-livive-net` gitlink and this register. From the workspace root, `git submodule update --init -- cp-livive-net` retrieves the pinned source with authorized GitHub SSH access. `git ls-files --stage -- cp-livive-net` showed mode `160000` and the recorded revision. `git submodule status -- cp-livive-net` showed the matching checkout. The portal's [.github/workflows/ci.yml](cp-livive-net/.github/workflows/ci.yml) defines its tests and build reports. No local integration blocker was observed. The independent reviewer confirmed the exact SSH URL, gitlink, original Lodolite pin and workflow description. The PM accepted the integration separately from the numbered prototype gates.

## GLES capability profile (M0–M4)

The OpenGL ES initiative is implemented on `main` as the new [`poc/gles`](poc/gles) crate (`lodolite-gles`). The workload-driven profile is [docs/gles-profile.md](docs/gles-profile.md); dispatch and path ownership are in [docs/gles-m1-m3-plan.md](docs/gles-m1-m3-plan.md). The crate is `#![no_std]` plus `alloc`, forbids `unsafe`, and has no external production dependencies; `lodolite-raster` is a test-only baseline dependency. This is a capability profile, not an ES 3.2 conformance claim. Geometry shaders, tessellation, ASTC/ETC2, cube-map arrays, multiview, transform feedback and occlusion queries remain deliberately out of scope. The row-by-row ES 3.2 core gap analysis, with source and test evidence per row and a browser-exposure section, is [docs/gles-es32-matrix.md](docs/gles-es32-matrix.md).

| Stage | Status and owner | Editable paths | Verification / evidence | Blockers or next action |
|---|---|---|---|---|
| M0 | Accepted by PM after independent review and snapshot hardening. Core owner. | `poc/gles/src/`, `tests/m0.rs`, `tests/checkers.rs`, `examples/checkers_parity.rs` | 18 M0 tests plus Checkers parity; all three fixture frame hashes match exactly; structural snapshot corruption and truncation sweeps reject without panic. | Re-run after core changes. |
| M1 | Accepted by PM after fair-timing refinement. Measurement owner. | `examples/checkers_bench.rs`, `tests/m1.rs`, `reports/gles-m1.json` | GLES uses 6 draws versus 69 non-instanced equivalents, saving 63 draw calls. Render, readback and hash times are separate. No host-time win is claimed; the fixed `fill`/`blit` path is faster. | Re-run after workload changes. |
| M1b | Accepted by PM after second-workload admission. UI owner. | `examples/ui_composite.rs`, `tests/m1b.rs`, `tests/common/ui_scene.rs`, `reports/gles-m1b.json` | Cached layer saves 780 draws and 166,717,380 simulated cycles over 60 frames; exact cached-vs-direct frame parity; FBO, texture-array, sRGB, blend and stencil oracles pass. | Debug-profile parity takes about 55 s; use the release example for routine runs. |
| M2 | Accepted by PM after independent review. Compute owner. | `src/compute.rs`, `tests/m2.rs`, `examples/compute_reference.rs` | Deterministic convolution and normalize match scalar references; barrier ordering is distinguishable; repeated dispatches are byte-identical; snapshot between dispatches restores counters and buffers. Native/WebGPU only, never WebGL2. | Reserved internal state buffer is documented; a first-class `ComputeState` field is a future cleanup. |
| M3 | Accepted by PM after independent review and error-flag follow-up. Debug owner. | `src/debug.rs`, `tests/m3.rs` | 12 tests: stable message ids, synchronous ordering, groups/labels, cumulative `has_error`/`error_count`, ring overflow, snapshot-stable logs, and exact unsupported-format/incomplete-FBO messages across restore. Valid draws emit no messages. | Debug wrapper only; calls through `context_mut()` are intentionally unlogged. |
| M4 | Accepted by PM after independent review and rework. GLSL owner. | `src/glsl/`, `src/program.rs`, `src/pipeline.rs`, `src/lib.rs`, `tests/glsl.rs`, `docs/gles-glsl.md` | 13 tests: typed-local zero init, swizzle range diagnostics, deterministic compile errors, solid/textured/discard parity (bit-exact varying path; documented <=1 LSB for direct uniform reads), uniforms, snapshot/restore, and a full Checkers port matching all three fixture hashes. 52 GLES tests at M4 acceptance. | Vertical slice only: no loops, arrays, user functions, `&&`/`||`, or performance claim. |

From the workspace root, the acceptance gate is `cargo test --workspace --locked --offline` (63 GLES tests plus the existing 7 quant/raster tests), `cargo clippy -p lodolite-gles --all-targets -- -D warnings`, and the four examples `checkers_parity`, `checkers_bench`, `ui_composite` and `compute_reference`. The [M1 report](reports/gles-m1.json) and [M1b report](reports/gles-m1b.json) record the command, toolchain, host, fixture digests, hashes, counters and feature admission. Recorded caveats: the `no_std` sRGB transfer uses a local approximation with a +/-1 tolerance at 8-bit boundaries; compute state uses a reserved internal buffer; the debug tier is a wrapper; and GLES render time is slower than the fixed 2D path.

**Evidence-gap closure · 2026-12-09.** `31f90ac` added deterministic tests for FBO size mismatch (`IncompleteFramebuffer` without panic), separate alpha and constant-colour blending, colour write mask, repeat wrap, and exact unsupported-format/incomplete-FBO debug messages across snapshot/restore; `1415cb7` promoted the tested matrix rows. The workspace now runs 63 GLES tests (70 total), clippy is clean, and the wasm smoke is unchanged at 5,785. [docs/gles-es32-matrix.md](docs/gles-es32-matrix.md) now reports 29 implemented, 9 partial, 16 deferred, 10 out of scope and 0 unverified across 64 rows. `UnsupportedMode` stays unverified because the public `Mode` enum has only `Triangles`; adding a fake variant solely to test the message would grow the API without a workload. The prose drift the matrix recorded was corrected in `56b3bf1` and `a7aed4c`; the matrix now keeps a short resolved-review note instead of a stale discrepancy list.

## GPU web panel (V1)

The first device-first web panel is implemented and live on `main` for
<https://lodolite-gpu.livive.net/>. The panel version is `0.1.0`; the harness
contract is `lodolite.gpu.harness/1`, the wasm ABI is `1`, and each build keeps
its own generated id and hash. The UX and interface contract are recorded in
[`docs/WEB_PANEL.md`](docs/WEB_PANEL.md).

| Surface | Owner | Paths | Evidence |
|---|---|---|---|
| Wasm bridge | bridge owner | `web/wasm/`, `web/build.sh`, `web/lodolite_gpu_web.wasm` | V1 bridge accepted at 31,024 bytes and 131 smoke assertions; current artifact is the 321,437-byte wasm under the 5,905-assertion smoke, reference `0x09bf7db223e17525`, all three Checkers hashes, `web/build.sh --check` reproduces the artifact |
| Frontend | frontend owner | `index.html`, `web/panel.css`, `web/panel.js`, `.nojekyll` | white boot + four checks, Device, visual test cards, Overdraw/Traffic/Velocity/Parity instruments, Quickstart and About; desktop and 390 px |
| Quickstart | PDF owner | `web/quickstart.pdf`, `web/quickstart.html`, `web/screenshots/`, `web/quickstart.sh` | exactly 4 pages, six embedded screenshots, readable text, embedded in the Quickstart tab |

The JS hypervisor validates `web/manifest.json`, instantiates the committed wasm,
cross-checks the ABI and exports, runs the 128×128 reference frame, and only then
reveals the panel. It renders test cards from the manifest and reads hashes,
frames and `f64[8]` counters from the wasm bridge. Host wall time is measured
only in JavaScript; simulated cycles stay in the virtual domain.

Acceptance: `node web/wasm/smoke.mjs`; `sh web/build.sh --check`; headless boot
and both tests; `pdfinfo web/quickstart.pdf` reports 4 pages; no console errors
and no external requests. The independent reviewer accepted the local panel on
2026-12-08 after checking wasm reproduction, both test hashes, desktop and
390 px layouts, the Quickstart PDF, recovery paths, CSP/network scope, and the
absence of fake data. The live URL was verified after deployment.

### Web CI gate

The committed panel is gated on every push to `main` and every pull request by
[`.github/workflows/web-panel.yml`](.github/workflows/web-panel.yml). The job
verifies the deployed artifacts rather than rebuilding them: JavaScript syntax,
`UI_VERSION`/`ui.minVersion` and manifest schema/ABI consistency, wasm magic and
sha256 against `build.wasmSha256`, the four 50-frame fixture and sequence pins,
local `index.html` assets, the 5,905-assertion smoke and the 4-page PDF. It
checks out with `submodules: false` and needs no secrets.

`sh web/build.sh --check` (byte-identical rebuild) and the 390 px browser check
stay local-only: the committed wasm was produced with `rustc 1.99.1` and
`wasm-opt 133`, and a headless mobile check needs a browser harness the workflow
deliberately does not add.

Evidence: hosted run `48256776675` on `de3285b` passed every step in 41 s; the
log shows `submodules: false` and a `--no-recurse-submodules` fetch. The four
merged `feature/*` branches were safe-deleted, leaving `main` as the only local
branch. No version change.

### Operator UX pass · 2026-12-09

The release owner supplied a full UX brief and the implementation owner delivered
it in `d9e9049`, `284e3b2` and `632a0b7` on `main`: a workload-focused Tests
workbench with three tabs, grouped model/frame/action/verdict, evidence
disclosure with focus restoration, `Prior run` labelling, phone and iPad
breakpoints, and preserved deep links, Run all, Reference and Checkers
semantics. Paths: `index.html`, `web/panel.css`, `web/panel.js`,
`docs/WEB_PANEL.md`. The wasm, manifest pins, fixtures, ABI, CSP and panel
version (`0.1.0`) are unchanged.

Evidence: a temporary Node/CDP harness reported `ALL CHECKS PASSED` at
390×844, 834×1194 and 1194×834, including all four 50/50 model verdicts, the
pinned Reference hash, three full-frame Checkers hashes, Run all, model-switch
"Not run", blocked manifest/wasm recovery, keyboard focus and reduced motion.
The PM re-ran the harness and the 5,785-assertion smoke gate independently, and
measured no horizontal overflow at any of the three viewports. Screenshots,
`results.json` and a harness reference are in
[`reports/ux-2026-12-09/`](reports/ux-2026-12-09/).

The committed Quickstart PDF and screenshots were refreshed for the current
panel in `c0f584e` (captures and crop boxes measured from the live DOM) and
`38cde9e` (guide copy). The guide now shows the Tests workbench, the evidence
revealed state, the device screens and the `(i)` control, still exactly four
Letter pages. Deployed from `dfe5d2c`: hosted run
`48262554087` passed and the live `index.html`, `web/panel.js` and
`web/panel.css` match the commit byte for byte.

#### On-demand content follow-up

The release owner asked that guidance and evidence not occupy the screen
permanently. `62006e9` moved the Quickstart "Reading a result" rows behind a
labelled `(i)` control: an anchored dialog on wide screens, a bottom sheet on
phones, with `Esc`, close-button and outside-click dismissal and focus return
only for the explicit close paths. `d0101b1` moved the Test facts (expected,
observed, host wall time), counters and provenance inside the evidence
disclosure, so a completed card shows only its verdict and `View evidence`.
`8d8751f` fixed dismissal focus after review: outside clicks no longer pull focus
back to the control, and leaving Quickstart closes the panel.

Evidence: the extended CDP harness reported 119 assertions passed at
390×844, 834×1194 and 1194×834; the PM re-ran it and the 5,785-assertion smoke
gate independently. Closed Quickstart removes 148–305 px of content and closed
test cards remove about 256–272 px, with no horizontal overflow. Screenshots
and the extended harness reference are in
[`reports/ux-2026-12-09/`](reports/ux-2026-12-09/). No version change. Deployed
from `4f4658d`; hosted run `48273175503` passed and the live `index.html`,
`web/panel.js` and `web/panel.css` match the commit byte for byte.

### Capability contract · 2026-12-09

The manifest `capabilities` object is now a boot contract rather than declarative
metadata, closing the discrepancy recorded in the ES 3.2 matrix. `web/panel.js`
requires the object with seven boolean known flags, maps each declared test to
its capability, and requires a handler plus the existing exports for every
`true` flag. Failures reuse the boot recovery panel with `CAPABILITY_INVALID`,
`CAPABILITY_MISMATCH` or `CAPABILITY_UNSUPPORTED`; unknown flags are ignored and
no ABI is added.

Paths: `web/panel.js`, `.github/workflows/web-panel.yml`,
`docs/WEB_PANEL.md`, `docs/gles-es32-matrix.md`. Evidence: the CI consistency
step enforces the same contract statically; the CDP harness passed 149 assertions
including false-flag, non-boolean and true-without-handler refusals, and the PM
re-ran it independently. `actionlint`, YAML parse and the 5,785-assertion smoke
passed. Version unchanged; build `wasm-20261209-060654`. Deployed from
`200d3a7`; hosted run `48280827674` passed and the live `web/panel.js` matches
the commit.

## Performance baseline

A reproducible one-host baseline for the native GLES paths and the committed
browser panel is in [`reports/gpu-baseline.json`](reports/gpu-baseline.json),
generated by [`tools/perf-baseline/`](tools/perf-baseline/) and documented in
[`docs/PERFORMANCE.md`](docs/PERFORMANCE.md). It covers native Checkers
(raster fill/blit versus GLES), UI composite cached versus direct, four native
50-frame model spins, and the browser Reference, Checkers and four "Verify 50"
runs, with render/readback/hash separated and deterministic counters and digests
pinned.

The PM ran it twice independently. Every deterministic counter and digest
matched; the only difference was the host-derived Checkers render ratio, which is
expected wall-clock noise. All eight determinism flags passed, including
native/browser frame hashes, cached-vs-direct parity and spin sequence pins. The
recorded run takes about 50 s on the baseline host. Recorded caveats: one Apple M4 host, wall-clock host time
only, no physical scan-out or GPU claim, and browser time scopes the wasm calls
rather than panel DOM/canvas work. `poc/gles/examples/spin_bench.rs` repeats the
`model_spin` command sequence for measurement and fails if any frame digest
drifts; keep the two aligned. No version change.

## Snapshot & resume (V2 M1) · 2026-12-09

The panel now exposes the GLES snapshot/restore capability as a fourth Tests
card and `?demo=snapshot`. Six additive wasm exports drive a bounded Checkers
session: begin at tick 0, step to tick 20, store, step to tick 40 (forward
hash), restore, step to tick 40 again (restored hash). Both hashes must equal the
pinned tick-40 hash and differ from tick 20; the restored continuation uses the
restored context, not a tick-0 rebuild.

Snapshots carry a SHA-256 digest over the stored `LGLE` bytes. Restore checks
magic/version, digest and structure before replacing live state, so absent,
header-corrupt and payload-corrupt snapshots fail atomically. Panel version stays
`0.1.0`, ABI `1`, and every existing Checkers and spin hash is unchanged.

Evidence: `sh web/build.sh --check` reproduces the 321,437-byte wasm (sha256
`edf4991e5183cbe34b22d5167fe82db2f53fa9e7710bbe56e96f1328c89e0c2b`); smoke
5,905 assertions; `tools/ux-verify` 171; 70 workspace tests; clippy and
actionlint clean. The independent verifier reproduced payload corruption at
surface offsets 2,000, 100,000, 1,000,000 and 3,000,000, each returning an error
with frame, hash and tick untouched, and confirmed a repaired restore and a
byte-identical re-store. The digest/kind fix commits are `b986df3`, `0a00abf`,
`8838c3e`; the card is `098f98f`–`17dd1f5`.

Residual: the drill's expected-hash lookup keys on test id `snapshot`. An
alternate id with `kind: "snapshot"` passes the capability contract but will not
run the drill until that lookup is generalized. Deployed from `ee3b9d5`; hosted
run `48412467855` passed and the live wasm matches the manifest digest.

## Model Spin (3D)

All four model spins are implemented, independently accepted, merged to `main`,
and live at <https://lodolite-gpu.livive.net/?demo=model-spin> in one top-of-Tests
3D Workloads card. The 4-page Quickstart is synced. The plan and decisions are in
[`docs/MODEL_SPIN.md`](docs/MODEL_SPIN.md); the panel version remains `0.1.0`.

| Asset | Triangles | Golden sequence |
|---|---:|---|
| Lodolite gem | 370 | `5c70c72f…951e7` |
| NPU board | 786 | `2f9116be…e8d3a` |
| Human-in-the-Loop | 1,200 | `82020feb…b496` |
| Digital Buddha | 1,996 | `ada1903c…e4a258` |

All four spin goldens use a transparent `(0,0,0,0)` background; model pixels are
alpha 255. The panel previews alpha with a checkerboard.

| Surface | Evidence |
|---|---|
| Native golden | 4 × 50 frames at 320×320; two-run determinism and frame-25 snapshot/restore per model |
| Web card | one 3D Workloads card with 4-model picker, per-model 50/50 verification, play/pause, scrubber and golden toggle; wasm 302,935 bytes |
| Gates | 200-frame wasm smoke (5,905 assertions); native/wasm/fixture hashes match; frame-count and sequence mismatches refuse PASS; out-of-range frame/model return negative |
| Quickstart | 4-page PDF synced with the 3D Workloads card, four-model contact sheet and manifest-derived build facts |

No version bump; build metadata only.

### Independent model-spin oracle · 2026-12-09

`tools/spin-oracle/` is a standalone Rust crate (std only, no dependencies, not a
workspace member) that re-renders the LGSP model spins without linking
`poc/gles` or `lodolite-raster`, and checks the pinned frame and sequence hashes.
It parses only the fixture `.bin` and the hash/camera pins in the fixture JSON;
golden PNGs are never used as input.

Result: all four models and all 200 frames reproduce the pinned hashes, with
four matching sequence pins, in under a second. The PM re-ran
`tools/spin-oracle/run.sh --model all --frame all --check` independently and got
exit 0 with `pass: true`. Commits `83de8d7` and `e211e92`.

Caveats: rotation uses the same std f64 `cos`/`sin` as the native example, so the
bit-exact pass is recorded on macOS and a different libm could in principle shift
the last ulp; the oracle is a manual check, not wired into CI or the root
workspace. It closes the "native frames are both producer and checker" gap.

### Model verification status · 2026-12-09

The PM accepted the local `web/panel.js` change on base `3f97459` after independent verification. The status owner implemented the panel change, the reviewer checked it, and the records owner updated `PROJECT.md`. Deployment followed as a separate push (`062fa57` on `main`).

From the repository root, `node --check web/panel.js` and `git diff --check -- web/panel.js` passed. `node web/wasm/smoke.mjs` passed all 5,785 assertions using the committed assets. To reproduce the UI check, serve the checkout and open `/?demo=model-spin`. After the gem passed, selecting NPU board showed “Not run” and parity 0. Choosing “Verify 50” showed “Verifying NPU board · 44/50” during the run, then “50/50 frames match” and parity 100. The observed host time was 291.2 ms. No open blockers. Live deployment check: `https://lodolite-gpu.livive.net/web/panel.js` returned HTTP 200 with sha256 `e1b3d81d1ef9ad4fbc29deb70b7dd2b62e485afd9bce32a70f262de49446bf6a`, identical to the committed file.
