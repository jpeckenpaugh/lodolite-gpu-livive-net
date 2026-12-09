# NPU Board Spin asset

Compact, deterministic low-poly version of the NPU board for the 320×320 GPU
spin demo. The source GLB is not committed. The fixture contains the compact
asset, its metadata, a preview and the 50 golden frames:

| File | Purpose |
|---|---|
| `npu_spin.bin` | `LGSP` v1 triangle soup: positions, indices, one RGBA colour per face |
| `npu_spin.json` | source pin, reduction/colour metadata, palette, camera, spin parameters, per-frame hashes |
| `preview.png` | 320×320 frame-0 inspection preview (not a golden frame) |
| `frames/00.png … 49.png` | 50 lossless 320×320 golden frames |

The asset is **786 triangles** and **2,358 unwelded vertices**, in **40,912
bytes**. The source mesh is 3,121,790 triangles / 1,860,673 vertices, read
from:

```text
/Users/jarad/git/lodolite-3d-models/Meshy_AI_Lodolite_NPU_is_a_Deterministic_zero_20261209_texture.glb
size   109,462,656 bytes
sha256 59325ddfd18ffa2b36e8c62036742e4eb33a9d241a51321722f9f54c0807e9b3
```

## Reduction

The board is a `1.904 × 0.179 × 1.904` slab: geometric, but the source scan is
split into ~5,900 open surface patches and carries 3.1M triangles. Direct
quadric decimation to a few hundred faces turns the package into spikes and
loses the die/edge read. This asset uses a geometry-first heightfield ablation:

1. Weld the source vertices on a **1e-4 m** grid (the patches then form one
   connected surface; 1,560,451 welded vertices).
2. Rasterise the source top surface onto a **64×64** max-height grid.
3. Detect the flat carrier rim (median border height, **0.075953**) and the
   raised central die plateau (**0.087257**); the plateau is
   `x,z ∈ [-0.5360, 0.5350]`.
4. Rebuild a closed package:
   - a **16×16** die-top grid at the plateau height (512 triangles),
   - a flat **16-segment** carrier frame at the rim height plus four corner
     quads (136 triangles),
   - a vertical die wall (128 triangles),
   - four package sides (8 triangles) and a flat bottom (2 triangles).
5. Sample the embedded 2048×2048 base-colour JPEG at every source-triangle UV
   centroid.
6. Give every new face the colour of the nearest source-triangle centroid in
   3D at the face centroid.
7. Shade in linear light with a fixed direction:
   `c_linear * (0.82 + 0.38 * max(0, n·L))`, where
   `L = (-0.332580, 0.617649, 0.712672)`, then sRGB encode.
8. Quantise the 786 baked face colours to a **48-colour** median-cut palette.
9. Duplicate the three vertices of every triangle so each face has one constant
   RGBA8 colour.

The 16×16 die grid deliberately **aliases** against the source's ~15×15 bump
array. That moiré is what keeps the array visible at 320×320 with one colour
per face; a grid aligned 1:1 with the bumps would average the array away. The
result is a clean package read — raised die, carrier frame, radial bond-wire
tones, square edge and thickness — not a mesh-fidelity archive. Bounds match
the source exactly in X/Z; the top is flattened to two levels (rim and die).

Tool versions used to generate this copy are recorded in `npu_spin.json`:
Python 3.12.15, numpy 2.5.5, trimesh 5.2.2, scipy 1.18.1, Pillow 13.0.0.

## Binary layout (`npu_spin.bin`)

All integers and floats are **little-endian**. `LGSP` positions are the actual
model-space coordinates in metres; no additional scale or centring is applied.
The mesh is already centred near the origin by the source transform.

| Offset | Size | Type | Meaning |
|---:|---:|---|---|
| 0 | 4 | bytes | Magic: `4c 47 53 50` (`LGSP`) |
| 4 | 4 | `u32` | Format version: `1` |
| 8 | 4 | `u32` | `vertex_count` = 2358 |
| 12 | 4 | `u32` | `index_count` = 2358 (three indices per triangle) |
| 16 | 24 | 6 × `f32` | Bounds: `min_x, min_y, min_z, max_x, max_y, max_z` |
| 40 | 28,296 | `vertex_count` × 3 × `f32` | Positions, `x y z` per vertex |
| 28,336 | 9,432 | `index_count` × `u32` | Triangle indices |
| 37,768 | 3,144 | `triangle_count` × 4 × `u8` | Face colours: `r g b a` per triangle |
| 40,912 | | | End of file |

The arrays are an **unwelded triangle soup**:

- `vertex_count == index_count == triangle_count × 3`
- vertex `3t`, `3t+1`, `3t+2` are triangle `t`'s three corners
- the index array is exactly `0, 1, 2, …, vertex_count-1`
- colour record `t` is the constant RGBA colour of triangle `t`
- the 24-byte header bounds equal the min/max of the position array
- every face colour is one of the 48 colours in `npu_spin.json`'s `palette`

This is deliberately simple to parse on the CPU or upload to a GPU that has no
indexed draw.

## Camera and animation

The metadata fixes the scene contract for the native/web renderers:

- Orthographic projection.
- Viewport / frame: **320×320**, transparent background `(0, 0, 0, 0)`; model
  pixels are opaque (`alpha = 255`).
- Camera position `(1.918988, 3.715724, 2.740599)`, target `(0,0,0)`,
  up `(0,1,0)`, orthographic view height **2.9** world units. The position is
  yaw **35°**, pitch **48°**, distance 5.
- Spin about **+Y** (right-handed) before the camera view.
- **50 frames**, **10 fps**, 5-second loop.
- Frame angle: `theta_i = 2*pi*i/50`, for `i = 0..49`.

`preview.png` is frame 0, rendered from the per-face palette colours with an
orthographic z-buffer at 4× supersampling and Lanczos downsample. It is an
inspection aid only, not one of the golden frames.

## Reproduce

This is a build-time tool, not a project dependency. Use a temporary Python
3.12 environment:

```sh
python3.12 -m venv /tmp/gemspin-venv
/tmp/gemspin-venv/bin/pip install "numpy==2.5.5" "trimesh==5.2.2" \
  "scipy==1.18.1" "pillow==13.0.0"
/tmp/gemspin-venv/bin/python tools/npu_spin_prepare.py
```

The default source and output paths are the ones above. Override them with
`--source` and `--out` if the checkout is elsewhere:

```sh
/tmp/gemspin-venv/bin/python tools/npu_spin_prepare.py \
  --source /path/to/Meshy_AI_Lodolite_NPU_is_a_Deterministic_zero_20261209_texture.glb \
  --out fixtures/npu-spin
```

The script validates the binary as it writes it. To validate an existing file:

```sh
/tmp/gemspin-venv/bin/python tools/npu_spin_prepare.py --check fixtures/npu-spin/npu_spin.bin
```

Check the metadata syntax with:

```sh
python3 -m json.tool fixtures/npu-spin/npu_spin.json >/dev/null
```

Two consecutive runs of the default command produce byte-identical `.bin`,
`.json` and `preview.png`.

## Golden frames

`frames/00.png … 49.png` are the native golden frames. `npu_spin.json` records
each frame's `index`, `angle_deg`, `raw_sha256` and `png_sha256`, plus
`sequence_rgba_sha256`:

```text
2f9116bee76374f3caed8143e65f6a3ce62da60a618b606e06052ed83aae8d3a
```

Raw hashes are canonical for GPU parity; PNG hashes pin the committed files.
Verify with:

```sh
python3 tools/model_spin_frames.py --fixture fixtures/npu-spin --check
```

The native renderer is `poc/gles/examples/model_spin.rs`; evidence is in
`reports/npu-spin.json`.
