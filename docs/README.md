# Documentation index

Start here when you boot into this checkout. The workspace contains two related
efforts:

- the **NPU prototype** (the earlier `poc/quant` + `poc/raster` work pinned to
  the `lodolite-livive-net` submodule), and
- the **GPU capability profile + web panel** (`poc/gles`, `web/`), which is the
  current active surface.

## Read first

| Document | Why |
|---|---|
| [`../AGENTS.md`](../AGENTS.md) | Assignment protocol, handoff fields, and the versioning convention (build metadata is not a release version). |
| [`../PROJECT.md`](../PROJECT.md) | Durable stage register: NPU prototype, portal integration, GLES M0–M4, web panel, model-spin wave. |
| [`../som.md`](../som.md) · [`../pov.md`](../pov.md) | Original NPU sprint contract and adopted decisions. Historical but authoritative for that work. |
| [`gles-profile.md`](gles-profile.md) | GLES capability profile: M0 pipeline, M1/M1b measurement, M2 compute, M3 debug, M4 GLSL. |
| [`gles-glsl.md`](gles-glsl.md) | Restricted GLSL ES 3.00 grammar, IR, stage interface and limitations. |
| [`gles-es32-matrix.md`](gles-es32-matrix.md) | ES 3.2 core capability gap matrix: what `poc/gles` implements, what the panel exposes, and the open gaps. |
| [`gles-m1-m3-plan.md`](gles-m1-m3-plan.md) | Historical M1–M3 dispatch plan; not an acceptance record. |
| [`WEB_PANEL.md`](WEB_PANEL.md) | Device-first web panel UX, manifest/ABI contract, V1 scope and acceptance. |
| [`MODEL_SPIN.md`](MODEL_SPIN.md) | 3D model-spin initiative: ablation, golden frames, transparent alpha, four-model wave and decisions. |
| [`COMPONENT_NAMES.md`](COMPONENT_NAMES.md) | Component vocabulary: control panel, JavaScript host, Wasm GPU, and the manifest boundary. |
| [`../web/README.md`](../web/README.md) | Web build, ABI, smoke test, goldens, PDF and deploy notes. |
| [`upstream-proposal.md`](upstream-proposal.md) | NPU upstream benchmark-only proposal; user decision pending. |

## Current state (2026-12-09)

- **GLES M0–M4 accepted** on `main`; `poc/gles` is `no_std` + `alloc`, forbids
  `unsafe`, no external production deps. **70 workspace tests**, clippy clean.
- **Web panel V1 is live; V2 M1 adds Snapshot & resume:**
  <https://lodolite-gpu.livive.net/>.
  - Manifest capability flags are enforced at boot: the panel refuses to render
    if a declared test lacks its enabled flag (`CAPABILITY_MISMATCH`) or a
    `true` flag has no handler (`CAPABILITY_UNSUPPORTED`); see the Web exposure
    section of `docs/gles-es32-matrix.md`.
  - panel `0.1.0`, harness contract `lodolite.gpu.harness/1`, ABI `1`
  - build `wasm-20261209-213643`, wasm **321,437 bytes**, sha256
    `edf4991e5183cbe34b22d5167fe82db2f53fa9e7710bbe56e96f1328c89e0c2b`
  - **3D Workloads** leads Tests: four 50-frame spins, transparent
    `(0,0,0,0)` background, checkerboard viewer matte, per-model 50/50
    verification.
  - Reference frame (FNV-1a 64 `0x09bf7db223e17525`) and Checkers parity remain
    opaque baseline checks below the 3D card.
  - **Snapshot & resume** is the fourth Tests card: Begin → tick 20 → Store →
    tick 40 hash A → Restore → tick 40 hash B, both pinned to
    `0ae34bf7…67a3`; `?demo=snapshot`. Six additive exports, no ABI or panel
    version change. Store keeps a SHA-256 over the full `LGLE` bytes; restore
    rejects header or payload corruption before replacing live state.
  - 4-page Quickstart PDF synced and embedded in the Quickstart tab.
- **3D assets** (goldens are native GPU golden masters; independently verified
  by `tools/spin-oracle`):

| Model | Triangles | Sequence |
|---|---:|---|
| Lodolite gem | 370 | `5c70c72f…951e7` |
| NPU board | 786 | `2f9116be…e8d3a` |
| Human-in-the-Loop | 1,200 | `82020feb…b496` |
| Digital Buddha | 1,996 | `ada1903c…e4a258` |

- **ARM appliance:** native B28 GPU hypercall is implemented; browser B28d is
  deferred. See `~/git/arm-rs-livive-net` and `docs/decisions/0015-gpu-hypercall.md`
  there.

## Commands

```sh
# GLES library gates
cargo test -p lodolite-gles --locked --offline
cargo clippy -p lodolite-gles --all-targets --locked --offline -- -D warnings
cargo run --release -p lodolite-gles --example checkers_parity

# Native golden checks (gem, npu, human, buddha)
python3 tools/model_spin_frames.py --fixture fixtures/gem-spin --check
python3 tools/model_spin_frames.py --fixture fixtures/npu-spin --check
python3 tools/model_spin_frames.py --fixture fixtures/human-spin --check
python3 tools/model_spin_frames.py --fixture fixtures/buddha-spin --check

# Independent CPU oracle for the 3D goldens (standalone crate, no deps)
tools/spin-oracle/run.sh --model all --frame all --check \
  --report /tmp/spin-oracle-report.json

# Web build, smoke and PDF
sh web/build.sh
node web/wasm/smoke.mjs          # 5,905 assertions, 4 x 50 spin frames + snapshot
sh web/build.sh --check
sh web/quickstart.sh             # regenerates screenshots + 4-page PDF

# Local panel UX/behaviour checks (headless Chrome, not CI)
sh tools/ux-verify/run.sh        # 171 assertions; OUT=... keeps captures

# Local panel
python3 -m http.server 8000
# http://localhost:8000/?demo=model-spin
```

Deploy is a push to `main`; GitHub Pages serves `main` root at
`lodolite-gpu.livive.net`. The committed wasm and PDF mean Pages needs no build.

## Evidence map

- `reports/gles-m1.json`, `reports/gles-m1b.json` — 2D measurement/admission.
- `tools/spin-oracle/` — independent CPU rasterizer oracle; reproduces all four
  fixtures and 200/200 pinned frame hashes (see its `README.md`).
- `reports/{gem,npu,human,buddha}-spin.json` — 3D frame/hash evidence.
- `fixtures/{gem,npu,human,buddha}-spin/` — compact LGSP assets, JSON hashes,
  50 PNG goldens, preview and README.
- `web/manifest.json` — live build, capabilities, tests and model sequence pins.
- `poc/gles/tests/` — M0 through GLSL and the 3D smoke/gem regressions.
- `web/wasm/smoke.mjs` — wasm ABI, hashes, alpha, 200-frame spin gate and the
  snapshot store/restore drill (including corrupt and absent restore).
- `tools/ux-verify/` — local headless-Chrome UX/behaviour checks (171
  assertions); not a CI gate.
- `reports/ux-2026-12-09/` — the 2026-12-09 UX pass captures and `results.json`.

## Conventions and guardrails

- **No agent version bumps.** Panel version is `0.1.0`; release/version changes
  are a human release-owner decision. Build ids and wasm hashes change every
  deploy. See the versioning convention in `AGENTS.md`.
- **Build metadata ≠ release version.** The manifest build object is generated
  by `web/build.sh`.
- **Golden master vs oracle.** Native frames are the golden master for
  native/wasm parity. `tools/spin-oracle` is the independent CPU rasterizer
  oracle and reproduces the pinned hashes without linking `poc/gles`.
- **Source GLBs are external.** The 3D source models live in
  `/Users/jarad/git/lodolite-3d-models` and are not committed. Only the compact
  LGSP assets and their source hashes belong in the repo.
- **Transparent alpha is binary.** Background `(0,0,0,0)`, model pixels alpha
  255; no antialiasing, so edges are hard. The checkerboard is a viewer aid.
- **Pinned tables.** The wasm camera/projection and 50 cos/sin pairs are pinned
  as exact f32 bit patterns to reproduce native hashes without trig in `no_std`.
  They are covered by hash parity, not a direct fixture-to-table unit test.

## Known deferred work

- 3D Workloads are the current top card; compute and GLSL test cards are still
  not exposed in the panel.
- Diagnostics/debug-message sheet.
- Browser/full WebGPU compute path; the compute tier is native/WebGPU only.
- ARM appliance browser GPU (B28d).
- Legacy `gem_spin.rs`/`tests/gem_spin.rs` overlap with the generic
  `model_spin` renderer; keep them aligned until a cleanup pass.
- Quickstart screenshots are regenerated by `web/quickstart.sh`; the device/tab
  captures change bytes incidentally even when only one section is edited.

## Narrative

Non-canonical, lossy context notes live under
[`reflections/`](reflections/README.md). They preserve method, coordination
failures and lessons that the artifacts cannot teach. They are not acceptance
evidence; read them after the canonical docs and obey their trust order.

## Next candidates

1. V2 panel: Compute and GLSL cards (Snapshot & resume landed in M1).
2. Web CI/parity gate — **done** in `.github/workflows/web-panel.yml`
   (committed wasm hash, 5,905-assertion smoke, PDF page count, version guard).
   Byte-identical rebuild and the 390 px browser check remain local-only.
3. B28d browser GPU appliance.
4. Performance report / benchmark baseline for the software GPU.
5. WebGPU compute path, only when a named workload needs it.
