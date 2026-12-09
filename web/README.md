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
node web/wasm/smoke.mjs         # 5,905 assertions, spins + snapshot integrity
sh web/build.sh --check         # rebuild and fail unless wasm is byte-identical
sh web/quickstart.sh            # regenerate screenshots + 4-page PDF
python3 -m http.server 8000     # local: http://localhost:8000/
```

Local UX/behaviour checks live in `tools/ux-verify/`. They boot the committed
panel in headless Chrome and assert navigation, model runs, evidence, recovery,
focus and three viewports:

```sh
sh tools/ux-verify/run.sh       # 171 assertions; OUT=... keeps captures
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
- `capabilities`: `reference`, `checkers`, `modelSpin`, `gemSpin` and
  `snapshot` are `true`; `compute` and `glsl` are `false`
- `tests`: `model-spin` first, then reference, checkers and snapshot.
  `model-spin.models[]` carries the four fixture paths, `framesDir` and
  `expectedSequence`; the snapshot test pins the tick-40 continuation hash.

The wasm exports:

```text
gpu_abi_version, gpu_health, gpu_last_error, gpu_reset
gpu_run_reference, gpu_run_checkers, gpu_run_gem (alias), gpu_run_spin(model, frame)
gpu_checkers_session_begin, gpu_checkers_session_step
gpu_snapshot_store, gpu_snapshot_restore, gpu_snapshot_tick, gpu_snapshot_len
gpu_gem_frames, gpu_spin_models, gpu_spin_frames
gpu_frame_ptr/len/width/height, gpu_hash_ptr/len, gpu_stats_ptr/len
```

Stats is `f64[8]`: draws, instances, vertices, fragments, texture_samples,
bytes_written, simulated_cycles, parity. Spin hashes are SHA-256 over raw RGBA.

## Snapshot & resume

The fourth Tests card runs the Checkers session drill:

```text
Begin → step to tick 20 → Store → step to tick 40 (hash A)
      → Restore → step to tick 40 (hash B)
```

A and B must both match the pinned tick-40 hash
`0ae34bf74b49ec117c6b40c698e6dc686889c3e3ab17516b92001d60950667a3`.
`?demo=snapshot` opens Tests and runs it. The live session is bounded to
0→20→40; a further step returns `-3` and does not wrap.

`gpu_snapshot_store()` keeps the `LGLE` bytes, saved tick, length and a
SHA-256 digest over the complete byte stream in bridge statics.
`gpu_snapshot_restore()` checks magic/version, recomputes and compares the
digest, then lets `Context::restore` validate structure before replacing live
state. Absent, header-corrupt or payload-corrupt snapshots return nonzero and
leave the live frame, hash, session tick and stored slot untouched.

```sh
node web/wasm/smoke.mjs   # includes header/payload corruption and a second drill
```

The smoke gate locates the live slot in exported wasm memory, corrupts the
header and a byte at slot offset +2,000,000, then repairs both. It also checks
that a fresh store from the restored tick-20 context is byte-identical.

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
