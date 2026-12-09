# Model Spin — 3D animation and golden-frame initiative

Status: **All four model spins are implemented, independently accepted, merged
to `main`, and live at <https://lodolite-gpu.livive.net/?demo=model-spin> on
2026-12-09.** The 4-page Quickstart is synced. Panel version remains `0.1.0`.

Related: [`WEB_PANEL.md`](WEB_PANEL.md), [`gles-profile.md`](gles-profile.md),
[`gles-glsl.md`](gles-glsl.md). The panel version remains `0.1.0`; this
initiative does not change the platform version. Build metadata changes only.

## 1. Objective

Add a **3D model spin** to the GPU demo:

- take a high-resolution Meshy GLB,
- ablate/compress it into a compact, recognizable low-poly asset,
- render a deterministic 50-frame spin loop at 320×320, 10 fps, one full
  revolution,
- store the lossless PNG frames and per-frame SHA-256 as golden samples,
- render the same loop live on Lodolite GPU and verify every frame,
- then repeat the pattern for the other three models.

The gem (`Lodalite_Stone_gold_and_blue.glb`) is trial 1 because it is the
simplest: a near-convex, faceted shape with most of its character in a base-color
texture.

## 2. Why the gem first

| Model | File size | Vertices | Triangles | Notes |
|---|---:|---:|---:|---|
| **Lodolite gem** | 56.8 MB | 203,435 | 388,304 | near-convex faceted slab; easiest to reduce |
| NPU board | 109.5 MB | 1,860,673 | 3,121,790 | geometric; should reduce well |
| Human-in-the-Loop | 37.2 MB | 541,954 | 960,210 | organic; needs heavier reduction |
| Digital Buddha | 166.0 MB | 2,927,068 | 4,747,102 | organic and dense; hardest |

The gem's bounds are roughly `1.49 × 1.90 × 0.37`: a thin faceted solid. It has
three embedded JPEG textures (base color, metallic-roughness, normal) and a
double-sided opaque material. At 320×320 it does not need anywhere near 388k
triangles.

## 3. What the GPU already supports

The M0/M4 pipeline is closer to 3D-ready than it looks:

- a real depth buffer per framebuffer, with `set_depth_test`,
  `depth_func`, `depth_write`, and depth clear;
- clip-space vertices with a perspective divide;
- vertex attributes of size 2–4, so `vec3`/`vec4` positions work;
- GLSL `mat4 * vec4`, `vec4` attributes and `vec4` varyings;
- triangle rasterization with depth interpolation and viewport clipping;
- orthographic projection support (and no need for perspective for this demo);
- snapshot/restore and deterministic counters.

There is no backface culling, but a closed convex gem with a depth test does not
need it. There is no indexed draw in M0, so the low-poly model can be uploaded as
an unwelded triangle soup.

What is missing is the 3D **scene**: compact mesh format, camera/spin matrices,
face colors, golden frames and a web test card.

## 4. Trial scope (Gem Spin v0)

Assumptions (locked 2026-12-09):

| Parameter | Value |
|---|---|
| Resolution | `320 × 320` (the request said “320x20”; assumed square) |
| Frames | 50 |
| Frame rate | 10 fps |
| Loop | 5 seconds, one full revolution |
| Angle | `2π × i / 50` |
| Projection | orthographic |
| Camera | fixed 3/4 tilt, model centered |
| Spin axis | Y (or a small tilted variant if the thin edge reads poorly) |
| Background | fixed opaque neutral color for the first pass |
| Shading | baked per-face color with a fixed light; no runtime texture sampling |
| Output | lossless PNG per frame + SHA-256 manifest |

### 4.1 Asset ablation

Target: **200–500 triangles**, recognizable, deterministic.

1. Decimate the gem with a dev-only tool (quadric decimation or a convex hull).
   Assimp is installed but does not decimate. Use a temporary `/tmp` tool such
   as `gltf-transform`/meshoptimizer or `trimesh` + `fast-simplification`; these
   are build-time tools, not runtime dependencies. A hand-authored faceted gem
   from the bounds is the fallback if tooling is unavailable.
2. Bake a color per face:
   - sample the base-color JPEG at the face centroid;
   - shade with a fixed directional light using the face normal;
   - quantize to an RGBA8 palette (16–32 colors) for a crisp low-poly gem.
3. Duplicate vertices per face so each triangle has a constant color. This
   avoids UV/texture interpolation and makes the rasterized result stable.
4. Emit a compact `gem_spin.bin`:
   - magic/version, vertex count, triangle count, bounds;
   - positions (f32 or quantized i16);
   - indices (u16/u32);
   - face colors (RGBA8).
5. Emit `gem_spin.json`:
   - source GLB name and SHA-256;
   - reduction method and triangle count;
   - camera, spin axis, frame count, resolution, background;
   - palette and per-frame hash list.

Proposed location:

```text
fixtures/gem-spin/
  gem_spin.bin
  gem_spin.json
  frames/00.png … 49.png
```

### 4.2 Native golden renderer

Add a native example, e.g. `poc/gles/examples/gem_spin.rs`:

- `Context::new(320, 320)`
- GLSL program:

```glsl
// vertex
in vec4 a_pos;
in vec4 a_color;
out vec4 v_color;
uniform mat4 u_mvp;

void main() {
    gl_Position = u_mvp * a_pos;
    v_color = a_color;
}

// fragment
in vec4 v_color;
out vec4 o_color;

void main() {
    o_color = v_color;
}
```

- depth test on, `Less`, depth write on;
- clear color and depth;
- orthographic projection; fixed 3/4 camera tilt;
- per frame: `angle = 2π * i / 50`, build `mvp` on the CPU, draw, `read_pixels`;
- write raw RGBA/PPM; a Python/PIL step converts to PNG and computes SHA-256.

Run the sequence twice; frames must be byte-identical. Snapshot at frame 25,
restore, and reproduce the next frame exactly.

**Golden master vs oracle.** Native GPU frames are a **golden master** for
cross-build parity: the wasm panel and the arm-rs appliance must match them.
They are not by themselves an independent correctness oracle for the rasterizer.
That gap is now covered by `tools/spin-oracle`, a standalone CPU scalar
rasterizer that re-renders the same LGSP scenes and reproduces all 200 pinned
frame hashes without linking `poc/gles`. It uses the same f64 trig as the native
example, so a last-ulp difference on a different libm is possible in principle;
the recorded verification is on macOS. A third-party renderer (e.g.
Meshy/Blender) is not suitable for bit-exact comparison unless we also
reimplement its exact rasterization and shading.

### 4.3 Web panel card

Extend the wasm bridge with:

```text
gpu_run_gem(frame) -> i32
```

- embed `gem_spin.bin` with `include_bytes!`;
- same GLSL, camera and spin as the native example;
- reuse the existing frame/hash/stats pointers;
- add a **Gem spin** card in the Tests screen:
  - 320×320 canvas;
  - play/pause and a frame scrubber;
  - a “Golden” toggle or side-by-side view;
  - `50/50 frames match` badge;
  - first failing frame and expected/observed hash on mismatch;
  - triangles, draws, fragments, cycles, host ms.
- The 50 golden PNGs can be a filmstrip, a download, or a PDF figure; the live
  canvas is rendered by the GPU, not replayed from the PNGs.

### 4.4 Arm-rs appliance (optional follow-through)

The native `gpu-device` can load the same `gem_spin.bin` and render the same
frames. That would give a three-surface parity story: native Rust, wasm web, and
the ARM appliance. The browser appliance still depends on B28d.

## 5. Acceptance (trial)

1. Compact gem is under ~200 KB and 200–500 triangles.
2. Native renders 50 frames at 320×320, twice, byte-identical.
3. `fixtures/gem-spin/gem_spin.json` pins all 50 SHA-256 hashes.
4. The web panel renders the same 50 frames and reports **50/50 PASS**.
5. A deliberately altered face color or angle produces a visible first-frame
   mismatch.
6. Snapshot/restore at frame 25 reproduces the next frame exactly.
7. Native and wasm hashes match.
8. The Quickstart PDF gained a 3D section/filmstrip; it was synced after Wave 2.

### Trial v0 result (2026-12-09)

- Compact asset: **370 triangles / 1,110 soup vertices / 19,280 bytes**,
  source GLB SHA-256 `a18f2607…bc6251`, bin SHA-256 `0790fca3…f655a`.
- Golden frames: 50 × 320×320, raw sequence SHA-256
  `5c70c72f32b2b503705eb522fe1470e2f66f8792408edb908291530447b951e7`
  after the transparent-background adjustment.
- Native and wasm both report **50/50**, byte-identical to the fixture.
- Snapshot/restore at frame 25 reproduces frame 26; a truncated fixture and an
  altered hash/angle fail the gates.
- Panel at trial v0: Gem spin card with play/pause, scrubber, Verify 50, golden
  toggle and 50/50 status; later generalized into the 3D Workloads card.
- PDF/docs: Quickstart deferred at trial v0, then synced after Wave 2.

### Wave 2 result (2026-12-09)

- Four assets: gem 370 tris, NPU board 786, Human 1,200, Buddha 1,996.
- Four 50-frame golden sets on a transparent `(0,0,0,0)` background; sequences:
  `5c70c72f…951e7`, `2f9116be…e8d3a`, `82020feb…b496`,
  `ada1903c…e4a258`.
- One top-of-Tests 3D Workloads card with a 4-model picker, per-model 50/50
  verification, playback, scrubber and golden toggle; the canvas/golden preview
  uses a checkerboard so alpha is visible.
- 200-frame wasm smoke gate (5,785 assertions); independent review ACCEPT.
- Wasm 302,935 bytes; panel `0.1.0`, ABI `1`.

## 6. Work packages

| Package | Deliverable | Depends on | Status |
|---|---|---|---|
| **S0 — 3D smoke test** | 12-triangle hand-authored gem/cube spin through GLSL + depth, 50 frames, hash loop | — | done |
| **A — asset ablation** | `gem_spin.bin` + `gem_spin.json`, palette, bounds, source hash | S0 | done |
| **B — native golden** | `gem_spin` example, PNG frames, manifest, determinism/snapshot checks | A | done |
| **C — web bridge/card** | `gpu_run_gem`, Gem spin card, 50/50 verification, canvas playback | B | done |
| **D — docs/PDF** | 4-page Quickstart sync, 3D figure/section, screenshot refresh | all model spins | done |
| **E — all four models** | generic `model-spin` manifest and selector; NPU, Human, Buddha | C | done |

S0 proved the 3D path with a trivial mesh before decimation or textures; that
de-risking worked.

## 7. Risks and mitigations

| Risk | Mitigation |
|---|---|
| No decimation tool installed | Use a temporary dev-only tool; fall back to a convex hull or hand-authored gem |
| Golden frames are GPU-generated, not independent | Call them golden masters; add a CPU reference as a follow-up |
| f32 cross-platform drift | Orthographic projection, constant face colors, no textures/FMA; compare native vs wasm |
| 50 PNGs add repo weight | 320×320 keeps it modest; include a manifest for verification |
| Organic models reduce poorly | Accept a faceted low-poly look; use silhouette-preserving decimation and a palette |
| PDF length | Add a 3D figure to the existing pages or make a 5-page guide |
| Scope creep into a general 3D engine | Stay with one spinning mesh, one camera, one light, one background |

## 8. Decisions (locked 2026-12-09)

1. **320×320**, square.
2. Transparent background `(0,0,0,0)` — alpha 0, not white. The web preview and
   PDF use a checkerboard to make the alpha visible.
3. **Y-axis spin** with a fixed 3/4 camera tilt; revisit only if edge-on frames
   read poorly.
4. **Native golden master first**; the independent CPU scalar oracle now exists
   as `tools/spin-oracle` and reproduces all four fixtures.
5. Quickstart remains **4 pages**; the single PDF sync was completed after
   Wave 2.
6. `gem_spin` remained the trial implementation; Wave 2 generalized it to
   `model-spin` and is complete.

## 9. Recommendation

The model-spin initiative is complete: all four spins are accepted, merged and
live, and the 4-page Quickstart is synced. Future 3D work should start from a
new, named workload rather than extending this set speculatively.
