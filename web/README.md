# Web panel build notes

Static, device-first Lodolite GPU panel for
<https://lodolite-gpu.livive.net/>. There is no request-time build, no npm
dependency and no wasm-bindgen. The committed wasm and manifest are the artifact.

## Files

```text
index.html                 page shell: boot, Device, Tests, Quickstart, About
web/panel.css              panel styles, checkerboard preview
web/panel.js               hypervisor: manifest/ABI boot, tests, playback, gauges
web/manifest.json          build facts, capabilities, tests, model sequence pins
web/lodolite_gpu_web.wasm  committed raw wasm
web/wasm/                  standalone Rust cdylib bridge
web/build.sh               build wasm, wasm-opt, update manifest build object
web/wasm/smoke.mjs         Node ABI/hash/alpha/200-frame smoke
web/quickstart.html        print template with {{...}} placeholders
web/quickstart.sh          screenshots + contact sheet + 4-page PDF
web/quickstart.pdf         committed guide
web/screenshots/           guide captures/crops
```

## Build and verify

```sh
sh web/build.sh                 # build wasm, wasm-opt -Oz, update manifest build
node web/wasm/smoke.mjs         # 5,785 assertions, 4 x 50 spin frames
sh web/build.sh --check         # rebuild and fail unless wasm is byte-identical
sh web/quickstart.sh            # regenerate screenshots + 4-page PDF
python3 -m http.server 8000     # local: http://localhost:8000/
```

Local UX/behaviour checks live in `tools/ux-verify/`. They boot the committed
panel in headless Chrome and assert navigation, model runs, evidence, recovery,
focus and three viewports:

```sh
sh tools/ux-verify/run.sh       # 149 assertions; OUT=... keeps captures
```

They are a local tool, not part of the CI static gate. See
`tools/ux-verify/README.md` for requirements and overrides.

Requirements: Rust `wasm32-unknown-unknown`, `wasm-opt`, Python 3 + Pillow,
Node 22+ (the quickstart screenshot wait uses built-in WebSocket/CDP), Chrome at
the documented macOS path for `quickstart.sh`. `tools/ux-verify/run.sh` needs
Node 22+, `python3`, `curl` and a Chrome/Chromium binary.

## Manifest and ABI

`web/manifest.json` is the contract. The panel refuses to boot if the schema,
ABI or reference hash does not match. Current shape:

- `schema: lodolite.gpu.harness/1`
- `abi: { version: 1, transport: wasm }`
- `build`: generated id, wasm sha256, built-at, rustc/cargo/wasm-opt
- `capabilities`: reference, checkers, modelSpin, gemSpin, compute/glsl/snapshot
- `tests`: `model-spin` first, then reference and checkers. `model-spin.models[]`
  carries the four fixture paths, `framesDir` and `expectedSequence`.

The wasm exports:

```text
gpu_abi_version, gpu_health, gpu_last_error, gpu_reset
gpu_run_reference, gpu_run_checkers, gpu_run_gem (alias), gpu_run_spin(model, frame)
gpu_gem_frames, gpu_spin_models, gpu_spin_frames
gpu_frame_ptr/len/width/height, gpu_hash_ptr/len, gpu_stats_ptr/len
```

Stats is `f64[8]`: draws, instances, vertices, fragments, texture_samples,
bytes_written, simulated_cycles, parity. Spin hashes are SHA-256 over raw RGBA.

## 3D Workloads

Four compact `LGSP` assets are embedded in the wasm registry:

| Index | Model | Goldens |
|---:|---|---|
| 0 | Lodolite gem | `fixtures/gem-spin/frames/` |
| 1 | NPU board | `fixtures/npu-spin/frames/` |
| 2 | Human-in-the-Loop | `fixtures/human-spin/frames/` |
| 3 | Digital Buddha | `fixtures/buddha-spin/frames/` |

The spins render on a transparent `(0,0,0,0)` background; model pixels are alpha
255. The panel shows a checkerboard behind the canvas/golden image as a viewer
aid. Reference and Checkers remain opaque.

The native golden master is `poc/gles/examples/model_spin.rs`, driven by
`tools/model_spin_frames.py`:

```sh
python3 tools/model_spin_frames.py --fixture fixtures/gem-spin --check
python3 tools/model_spin_frames.py --fixture fixtures/gem-spin --render --determinism
```

Camera/projection and the 50 cos/sin pairs are pinned as exact f32 bit patterns
in `web/wasm/src/lib.rs` to reproduce native hashes without trig in `no_std`.
Hash parity is the guard; the independent CPU rasterizer oracle is
`tools/spin-oracle`, which reproduces all four fixtures and 200/200 pinned frame
hashes without linking `poc/gles`.

## Adding or changing a model

1. Produce `fixtures/<id>-spin/<id>_spin.bin` + JSON + preview with a
   `tools/<id>_spin_prepare.py`, following the LGSP layout and camera contract.
2. Generate 50 PNG goldens with `tools/model_spin_frames.py --render
   --determinism`; update `frames[]` and `sequence_rgba_sha256`.
3. Add the bin to the wasm registry, camera constants and model index.
4. Add the model to `web/manifest.json` `model-spin.models[]` with `fixture`,
   `framesDir` and `expectedSequence`.
5. Extend `smoke.mjs` to all 50 frames, rebuild, and verify the panel.
6. Run `sh web/quickstart.sh` once; do not update the PDF per small iteration.

## Deploy

Commit/push `main`; GitHub Pages serves the repo root at
`lodolite-gpu.livive.net`. `CNAME` and `.nojekyll` are committed. Verify the live
manifest, wasm sha and PDF after the Pages run.

## Caveats

- Committed wasm is the source of truth; `build.sh --check` guards drift.
- Pinned f32 tables are a maintenance cost; verify hash parity when changing
  camera math.
- Transparent alpha is binary (0/255); edges are hard (no MSAA).
- `preview.png` files are dark inspection aids and are not golden frames.
- `web/quickstart.html` is a template; unresolved `{{...}}` placeholders mean
  you need to run `web/quickstart.sh`.
- Panel version stays `0.1.0`; no agent version bumps. Build ids change per
  deploy, releases are human-owned.
