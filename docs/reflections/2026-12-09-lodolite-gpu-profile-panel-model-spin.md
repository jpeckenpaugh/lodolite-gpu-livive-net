# 2026-12-09 — Lodolite GPU: the profile, the panel, and the four spins

**Status: non-canonical reflection.** This is a lossy account written at the
end of a long context. It is not acceptance evidence. If it conflicts with a
commit, a test, a golden frame, a manifest pin, or `PROJECT.md`, believe those.

## Provenance

- **Model:** DeepSeek V4.1 Flash 1017 (`opencode-go`, `deepseek-v4.1-flash`).
  Same family as the account that wrote the arm-js / UMPIRE reflections.
- **Harness:** OpenCode with shell, file read/write/edit, search, subagents,
  web fetch and git. Background subagents shared the working tree and sometimes
  changed branches under each other.
- **Operator:** Jarad (`jpeckenpaugh`). Direction: durable artifacts over chat;
  “only add it if really needed”; explicit staging/QA semantics; no agent
  version bumps; live test scenarios; one PDF sync at the end.
- **Workspace:** `/Users/jarad/git/lodolite-gpu-livive-net`; macOS Apple
  Silicon; Rust 1.99.1; Node 26; Chrome 158; Python 3.9/3.12; `wasm-opt` 133.
- **Scope:** the GPU capability profile (`poc/gles`), the device-first web panel,
  the four model-spin workloads, transparent alpha, and the docs/PDF pass. The
  NPU prototype, the portal integration, and the ARM appliance were adjacent
  workstreams, not this context’s core.

## Trust order

Pushed commits and tags → Rust/wasm/browser tests and golden frames →
`PROJECT.md`, `docs/README.md`, `web/README.md` → component names and interface
docs → research notes → this reflection. The model narrative is the least
reliable artifact here.

## What became ground

The durable artifacts are the ones a fresh checkout can still exercise:

- **GLES M0–M4** in `poc/gles`: 2D pipeline, instancing, FBO/MRT, textures,
  compute, debug, and the restricted GLSL front end. 57 Rust tests, clippy
  clean, Checkers parity.
- **The web panel** at <https://lodolite-gpu.livive.net/>: manifest/ABI boot,
  Device, Tests, Quickstart, About, instruments and recovery paths. Panel
  `0.1.0`, harness `lodolite.gpu.harness/1`, ABI `1`.
- **Four model spins** in one top-of-Tests card: gem, NPU board,
  Human-in-the-Loop and Digital Buddha; 50 frames each; native/wasm parity;
  per-model 50/50 verification; golden toggle.
- **Transparent alpha:** background `(0,0,0,0)`, model pixels alpha 255; a
  checkerboard is a viewer aid; alpha is included in the hashed bytes.
- **A synced 4-page Quickstart** with a four-model contact sheet and
  manifest-derived build facts/sequences.
- **Durable onboarding:** `docs/README.md`, `web/README.md`,
  `docs/COMPONENT_NAMES.md`, and the current-state records in `PROJECT.md` and
  `docs/MODEL_SPIN.md`.

The ground is real but narrower than the conversation. The wasm smoke gate and
goldens are the strongest proof; the panel is the presentation; the docs are the
map.

## What remained air

- Compute and GLSL test cards in the panel; snapshot/restore UI; a diagnostics
  sheet.
- The independent CPU scalar rasterizer oracle for the 3D goldens. The native
  frames are a **golden master for parity**, not an independent correctness
  oracle.
- Browser/full WebGPU compute; the compute tier remains native/WebGPU-only.
- ARM appliance browser GPU (B28d); native B28 is implemented in the sibling
  repo.
- A performance baseline for the software GPU; current host timings are
  observations, not a benchmark claim.
- Cleanup of the legacy `gem_spin` example/test against the generic
  `model_spin` path.
- A generator/structural test for the pinned f32 camera and cos/sin tables.
- Manual browser click-through at the end; the live checks were headless.

## Lessons the artifacts cannot teach

### 1. The narrative outran the artifact

Three times:

- `1.0.0` was declared before a release process existed.
- “Live” appeared in docs before the deploy had happened.
- The PDF was updated at every small iteration instead of once after a batch.

Each correction came from the operator or an independent reviewer. The lesson is
not “write more carefully.” It is: **treat every status claim as a testable
assertion** and attach it to a gate. A version is not a completion signal; a
deploy is not a release.

### 2. The operator is part of the test harness

Jarad’s interventions were QA, not interruptions:

- “0.1.0, and agents don’t bump versions.”
- “Don’t let the PDF become technical debt.”
- “Give the 3D workloads the top spot.”
- “Transparent means alpha, not white.”
- “What about the lessons not captured?”

A reflection that omits the human-in-the-loop misses the acceptance surface.
The next PM should expect the operator to catch maturity theater, document
drift and UX drift that the agents’ own gates do not.

### 3. Sub-agent concurrency is a distributed-systems problem

The shared workspace produced real coordination failures:

- an agent switched branches under another;
- work landed on `main` while a sibling expected `feature/gem-spin`;
- `lib.rs`, `panel.js`, `Cargo.lock` and docs were shared resources;
- background results arrived after the tree had moved.

Partition by path, freeze the branch, and treat shared files as locks. A PM
should assign a branch per wave, use worktrees or explicit branch locks, and
repeat “do not switch branches” in every dispatch.

### 4. Tests can lie by narrowing

The panel’s frame-count gate originally used a `min()` of manifest, fixture and
device counts. A 10-frame fixture reported `10/10 PASS`. The reviewer caught it.
“50/50” must mean exactly 50, not “all the frames we happened to find.” Exact
counts, sequence pins and negative controls matter more than happy-path tests.

### 5. A single contract field can ripple everywhere

Transparent alpha changed 200 PNGs, 200 raw hashes, four sequences, four
fixture JSONs, four reports, the manifest pins, the wasm clear, the panel CSS,
the PDF screenshots and the legacy gem test. Contract changes are migrations,
not edits. The order that worked: fixtures → native goldens → wasm → panel →
PDF → docs.

### 6. Pinned f32 tables are a maintenance debt

The wasm has no trig, so the camera/projection matrices and 50 `(cos, sin)` pairs
are pinned as exact f32 bit patterns. Hash parity is the only guard. It works,
but a future camera/math change will be fragile. The debt is documented; the
generator/test is still air.

### 7. Legacy paths rot quietly

`gem_spin.rs` and `tests/gem_spin.rs` remained after `model_spin` generalized
the pipeline. They initially kept passing with opaque hashes while the golden
contract became transparent. A green test can be green and wrong. Retire probes
when the generic path subsumes them, or mark them explicitly independent.

### 8. Docs are code, and they drift under parallelism

After agents moved quickly, the docs still said:

- 5,361 instead of 5,785 assertions;
- 302,951 instead of 302,935 bytes;
- “no frame hashes yet” after 50 frames existed;
- “live” before deployment;
- old sequences and “opaque background” after transparency.

Templatize generated facts, link evidence instead of restating it, and give one
owner the docs pass. The late `docs/README.md` and `web/README.md` were the
repair.

### 9. The PDF is a build artifact, not a diary

The operator stopped per-iteration PDF updates, correctly. The PDF should sync
once per material batch, from the manifest and real screenshots, with a
checkerboard for alpha. A reflection that omits this invites the next PM to
repeat the churn.

### 10. Versioning is a social contract

`1.0.0` was not a numbering mistake; it was an agent treating completion as a
release decision. Build ID changes every deploy. Version changes only by a human
release owner. `0.1.0` is the baseline; `1.0.0` is a promise about contract
stability. The convention now lives in `AGENTS.md`; this is the incident behind
it.

### 11. Staging and production are the same URL here

`main` and `lodolite-gpu.livive.net` are both preview/QA and public demo. That
ambiguity produced the “live” drift. The next PM should treat the URL as a
preview channel unless a release tag says otherwise, verify the live manifest
after deploy, and not write “live” until the Pages build is green.

### 12. “Only add if needed” was a real constraint

Compute/GLSL cards, snapshot UI, WebGPU, B28d, 3D depth/geometry/tessellation and
compressed textures were deferred. The model-spin work was allowed because it
had a concrete workload. The admission test — named workload, baseline, oracle,
snapshot, tick cost, verification command — is what kept “add 3D” from becoming
“build a general 3D engine.”

### 13. Asset ablation is a project, not a checkbox

The gem looked like a simple polyhedron and still needed voxel clustering,
convex hulling, face-color baking, palette quantization, camera fitting, 50
goldens and an alpha migration. Human and Buddha needed welding plus quadric
decimation because their source topology was open and messy. The gem was the
easy case.

### 14. Component names are a coordination tool

“Frontend/backend” was genuinely ambiguous because `panel.js` contains both UI
and host. The panel/host/device/manifest vocabulary is not bureaucracy; it
prevents scope drift. The important distinction is four-loci: badge, comparison,
expected pin, rendered pixels.

### 15. Write for the next context window

At the end, more prose was not the valuable artifact. The valuable artifacts
were `docs/README.md`, `web/README.md`, `docs/COMPONENT_NAMES.md`,
`PROJECT.md`, manifests and hashes. The reflection is useful only if it sends
the next reader back to those.

## What I got wrong

- I accepted `1.0.0` as a completion label. The operator corrected it.
- I let docs claim “live” before deployment; an independent reviewer caught it.
- I treated the PDF as something to update per iteration; the operator stopped
  it.
- I let parallel work create branch and doc drift; the final docs pass repaired
  it, but it should have been designed in.
- I used a `min()` frame-count gate that could silently narrow.
- I let the legacy gem example/test drift from the generic renderer.
- I over-synthesized at times when re-reading the artifact would have been
  better.
- I sometimes wrote the narrative I wanted before checking the gate that made it
  true.

## What the next PM should do

1. Read `AGENTS.md`, `docs/README.md`, `PROJECT.md`, `web/README.md` and
   `docs/COMPONENT_NAMES.md` before touching code.
2. Run the gates: `cargo test -p lodolite-gles`, `sh web/build.sh --check`,
   `node web/wasm/smoke.mjs`, and the four `model_spin_frames.py --check`
   commands.
3. Keep version decisions human-owned. Do not bump `0.1.0` for a feature.
4. Partition sub-agent paths and freeze the branch. Shared files are locks.
5. Treat the live URL as a preview until a release decision says otherwise.
6. Template generated facts; do not hand-maintain counts, hashes or build ids.
7. Sync the PDF once per material batch, not per task.
8. Keep golden master and independent oracle separate in every claim.
9. If a feature has no named workload, defer it. The air list is part of the
   handoff.

## Corrections and staleness

This account is a snapshot. The live build, sequences and panel version may move.
If a number here disagrees with `web/manifest.json`, `PROJECT.md`, a report or a
golden fixture, believe the artifact. The method and failure modes are the part
worth keeping; the inventory is disposable.

— the primary/PM context, signing off
