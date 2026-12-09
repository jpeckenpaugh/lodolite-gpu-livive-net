# spin-oracle — independent CPU oracle for the 3D goldens

A standalone Rust program that re-renders the `LGSP` model-spin frames from the
fixture data and checks the pinned `raw_sha256` hashes. It exists to provide the
missing second implementation: the native example (`model_spin.rs`) is both the
producer and the current checker, so it cannot independently validate the
rasterizer.

The oracle does **not** link `lodolite-gles` or `lodolite-raster`, has no
dependencies outside `std`, and is **not** a member of the repository workspace.
It reads fixtures read-only and consumes only the `.bin` plus the hashes and
scene pins in the fixture JSON. Golden PNGs are never used as rendering input.

## Usage

```sh
# one frame (default: gem frame 0)
tools/spin-oracle/run.sh

# all four models, all 50 frames; nonzero exit on any mismatch
tools/spin-oracle/run.sh --model all --frame all --check \
  --report /tmp/spin-oracle-report.json

# write rendered frames for inspection (rgba + ppm, never committed)
tools/spin-oracle/run.sh --model gem --frame 0 --out /tmp/spin-oracle
```

Options: `--model gem|npu|human|buddha|all`, `--frame N|all`, `--check`,
`--out DIR`, `--report PATH`, `--repo PATH` (checkout root; derived from the
crate location by default).

`--check` exits nonzero on any pinned frame-hash or sequence-hash mismatch and
writes a small JSON report with each frame's observed and pinned hash. Without
`--check` the same rendering runs and prints `PASS`/`FAIL` but exits zero.

The crate builds offline: `cargo build --release --manifest-path
tools/spin-oracle/Cargo.toml --offline`.

## Verified result (2026-12-09, `main` @ `bbf31b5`)

All four fixtures and all 200 frames reproduce the pinned hashes exactly:

| Model | Triangles | Frames | Sequence SHA-256 |
|---|---:|---:|---|
| gem | 370 | 50/50 | `5c70c72f32b2b503705eb522fe1470e2f66f8792408edb908291530447b951e7` |
| npu | 786 | 50/50 | `2f9116bee76374f3caed8143e65f6a3ce62da60a618b606e06052ed83aae8d3a` |
| human | 1,200 | 50/50 | `82020feb3d31751e9d35b9d3fc414b01b707db319fd55dc65ada1a9d65a2b496` |
| buddha | 1,996 | 50/50 | `ada1903c4c306a5edf63aa1e1fe1d83aec2c29a9f6458141bf92714dd9e4a258` |

Gem frame 0 observed `1d07ccff08ede91b7b3117e368c3515904690b01ae37be83a4119f7d6cce576c`,
matching `fixtures/gem-spin/gem_spin.json` `frames[0].raw_sha256`. The sequence
hashes match each fixture's `sequence_rgba_sha256` and the values documented in
`docs/MODEL_SPIN.md`.

## LGSP v1 layout (reverse-engineered from the fixtures)

All integers and floats are little-endian. See
`fixtures/gem-spin/README.md` for the authoritative description.

| Offset | Size | Meaning |
|---:|---:|---|
| 0 | 4 | magic `LGSP` |
| 4 | 4 | version (`1`) |
| 8 | 4 | `vertex_count` |
| 12 | 4 | `index_count` (3 per triangle) |
| 16 | 24 | bounds `min_x, min_y, min_z, max_x, max_y, max_z` (f32) |
| 40 | `vertex_count*12` | positions, `x y z` (f32) |
| … | `index_count*4` | indices (u32), expected to be `0..vertex_count` |
| … | `triangle_count*4` | one RGBA8 face colour per triangle |

`vertex_count == index_count == triangle_count*3`; the mesh is an unwelded soup,
so vertex `3t+c` is corner `c` of triangle `t`. Reading positions directly and
using the identity index order is equivalent.

## Reimplemented pipeline semantics

The implementation follows the native example and the `poc/gles` pipeline:

1. **Matrices** are column-major `[f32; 16]`; `mul(a, b)` sums
   `a[k*4+row] * b[col*4+k]` in `k = 0..3` order, and `mat4 * vec4` sums
   `m[row]*x + m[4+row]*y + m[8+row]*z + m[12+row]*w` left to right.
2. **Look-at** is right-handed: `forward = normalize(target - eye)`,
   `side = normalize(cross(forward, up))`, `up = cross(side, forward)`.
3. **Orthographic projection** uses `half_height = ortho_height/2`, aspect from
   the viewport, `y = -1/half_height` (top-left framebuffer origin), and a
   standard near/far mapping (`near = 0.1`, `far = 100`) so smaller depth is
   nearer.
4. **View-projection** is `projection * look_at`, computed once.
5. **Per frame** `angle = 2π * i / frames` in f64, converted to f32 sin/cos in a
   right-handed +Y rotation; `mvp = view_projection * rotation_y(angle)`.
6. **Vertex stage**: multiply by `mvp`, divide by `w`, map NDC to pixels
   `x = (ndc_x*0.5+0.5)*width`, `y = (ndc_y*0.5+0.5)*height`, depth
   `z = ndc_z*0.5+0.5`. Colour comes from the triangle's RGBA8 record divided by
   255 as f32 (the vertex colour is constant across the face).
7. **Clear** colour to the fixture background (`(0,0,0,0)`), depth to `1.0`.
8. **Triangle setup**: signed edge function
   `(bx-ax)*(py-ay) - (by-ay)*(px-ax)`; zero/non-finite area is skipped; negative
   area swaps vertices 1 and 2 and negates the area.
9. **Coverage**: pixel centres (`x+0.5`, `y+0.5`), bbox from `floor` of the vertex
   extents clamped to the viewport. The top-left rule is epsilon-biased:
   `eps = 1e-4 + 1e-3*(|dx|+|dy|)`, with `>= -eps` for top-left edges and
   `> eps` otherwise. (This is a `poc/gles` extension that closes cracks from f32
   projection error; a textbook zero-epsilon rule does not reproduce the
   goldens.)
10. **Depth and colour**: barycentrics `w/area`; depth is the barycentric
    interpolation of the three `z` values and passes only when
    `depth < depth_buffer[pixel]` (cleared to 1.0). Colour is the barycentric
    interpolation of the three per-vertex colour values (all equal), encoded as
    `clamp(v,0,1)*255 + 0.5`, truncated to u8. Blending is disabled.
11. **Output** is tightly packed RGBA8, row-major, top-left origin. SHA-256 is
    taken over exactly those 409,600 bytes per frame; the sequence hash is
    SHA-256 over the concatenated frames in index order.

No magic constants were tuned. The epsilon rule and the exact operation order are
part of the documented `poc/gles` rasterizer, not fitted parameters.

## Why bit-exactness is plausible here

The scene is deliberately friendly to cross-implementation parity: orthographic
projection, constant colour per face, no textures, no blending, no antialiasing,
and `Less` depth against a cleared buffer. On the same host and toolchain,
`f32` arithmetic, `sqrt`, `sin` and `cos` reproduce the native hashes exactly.
Cross-platform bit-exactness is not claimed; the oracle is a checker for this
checkout and toolchain, not a portable golden.

## When a frame mismatches

Run with `--out DIR` to write `<model>_frame_NN.rgba` (raw, the hash input) and a
matching `.ppm` for visual inspection. The oracle does not decode the golden
PNGs; compare the raw output or hash with the fixture, or use the existing
`tools/model_spin_frames.py --check` for the PNG side. `--check` names the first
mismatching model/frame and prints observed and pinned digests.

## Scope

- Read-only on `fixtures/`; writes only to `--out` and `--report`.
- Not wired into CI or the workspace; run it manually.
- Only the pinned `+Y` spin and orthographic camera documented in the fixtures
  are implemented.
