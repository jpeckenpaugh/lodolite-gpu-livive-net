# Human-in-the-Loop Spin asset

Compact, deterministic low-poly version of the Human-in-the-Loop figure for the
320×320 GPU spin demo. The source GLB is not committed. The fixture contains the
compact asset, its metadata, a preview and the 50 golden frames:

| File | Purpose |
|---|---|
| `human_spin.bin` | `LGSP` v1 triangle soup: positions, indices, one RGBA colour per face |
| `human_spin.json` | source pin, reduction/colour metadata, palette, camera, frame/spin parameters, per-frame hashes |
| `preview.png` | 320×320 static frame-0 preview (not a golden frame) |
| `frames/00.png … 49.png` | 50 lossless 320×320 golden frames |

The asset is **1,200 triangles** and **3,600 unwelded vertices**, in **62,440
bytes**. The source mesh is 960,210 triangles / 541,954 vertices, read from:

```text
/Users/jarad/git/lodolite-3d-models/Human_in_the_Loop_20261209_texture.glb
size   37,237,096 bytes
sha256 943fc730173b6c64554048b241ab245a4c95809867b34bfe714c7cafe72004fd
```

## Reduction

The source is organic and split into 1,084 disconnected surface patches. A
convex hull is wrong, and direct decimation of the raw mesh preserves roughly
four triangles per patch, which floors the output above 4,000 triangles. This
asset instead uses:

1. Weld source vertices on a **0.008** unit voxel grid (84,039 averaged cluster
   centres, 171,896 non-degenerate cluster triangles). Shared patch boundaries
   merge into one connected surface; 788,314 degenerate cluster triangles are
   dropped.
2. Quadric edge-collapse decimate the welded surface to **1,200 triangles**
   (`fast_simplification` 0.2.0).
3. Sample the embedded 2048×2048 base-colour JPEG at each source triangle's UV
   centroid with bilinear filtering.
4. Give each reduced face the colour of the nearest source triangle centroid in
   3D; flip its winding if it disagrees with that source triangle's normal.
5. Shade in linear light with a fixed direction:
   `c_linear * (0.90 + 0.45 * max(0, n·L))`, where
   `L = (-0.332580, 0.617649, 0.712672)`, then sRGB encode.
6. Quantise the 1,200 baked face colours to a **63-colour** median-cut palette.
   Saturated baked colours (`sat > 0.30`, value `> 0.30`) are repeated 8× before
   the median cut so the molecular-sphere colours, including the blue chest
   sphere, survive quantisation.
7. Duplicate the three vertices of every triangle so each face has one constant
   RGBA8 colour (no texture sampling at runtime).

The result is faceted and deliberately low-poly; the figure, hands, head and
the orbit of molecular spheres remain recognisable at 320×320.

Tool versions used to generate this copy are recorded in `human_spin.json`:
Python 3.12.15, numpy 2.5.5, trimesh 5.2.2, scipy 1.18.1, Pillow 13.0.0,
fast_simplification 0.2.0.

## Binary layout (`human_spin.bin`)

All integers and floats are **little-endian**. `LGSP` positions are the actual
model-space coordinates in metres; no additional scale or centring is applied.
The mesh is already centred near the origin by the source transform.

| Offset | Size | Type | Meaning |
|---:|---:|---|---|
| 0 | 4 | bytes | Magic: `4c 47 53 50` (`LGSP`) |
| 4 | 4 | `u32` | Format version: `1` |
| 8 | 4 | `u32` | `vertex_count` = 3600 |
| 12 | 4 | `u32` | `index_count` = 3600 (three indices per triangle) |
| 16 | 24 | 6 × `f32` | Bounds: `min_x, min_y, min_z, max_x, max_y, max_z` |
| 40 | 43,200 | `vertex_count` × 3 × `f32` | Positions, `x y z` per vertex |
| 43,240 | 14,400 | `index_count` × `u32` | Triangle indices |
| 57,640 | 4,800 | `triangle_count` × 4 × `u8` | Face colours: `r g b a` per triangle |
| 62,440 | | | End of file |

The arrays are an **unwelded triangle soup**:

- `vertex_count == index_count == triangle_count × 3`
- vertex `3t`, `3t+1`, `3t+2` are triangle `t`'s three corners
- the index array is exactly `0, 1, 2, …, vertex_count-1`
- colour record `t` is the constant RGBA colour of triangle `t`
- the 24-byte header bounds equal the min/max of the position array

This is deliberately simple to parse on the CPU or upload to a GPU that has no
indexed draw.

## Camera and animation

The metadata fixes the scene contract for the native/web renderers:

- Orthographic projection.
- Viewport / frame: **320×320**, transparent background `(0, 0, 0, 0)`; model
  pixels are opaque (`alpha = 255`).
- Camera position `(2.591696, 1.039558, 4.147581)`, target `(0,0,0)`,
  up `(0,1,0)`, orthographic view height **2.15** world units. The position is
  yaw **32°**, pitch **12°**, distance 5.
- The ortho height is fitted to the maximum projected extent over all 50 spin
  frames with roughly 8% margin, so orbiting spheres stay in frame.
- Spin about **+Y** (right-handed) before the camera view.
- **50 frames**, **10 fps**, 5-second loop.
- Frame angle: `theta_i = 2*pi*i/50`, for `i = 0..49`.

`preview.png` is frame 0, rendered with the per-face palette colours using a
back-to-front painter at 4× supersampling and Lanczos downsample. It is an
inspection aid only, not one of the golden frames. `human_spin.json`
intentionally carries no frame hashes yet; the shared model-spin renderer will
add them for this model in wave 2.

## Reproduce

This is a build-time tool, not a project dependency. Use a temporary Python
3.12 environment:

```sh
python3.12 -m venv /tmp/gemspin-venv312
/tmp/gemspin-venv312/bin/pip install "numpy==2.5.5" "trimesh==5.2.2" \
  "scipy==1.18.1" "pillow==13.0.0" "fast-simplification==0.2.0"
/tmp/gemspin-venv312/bin/python tools/human_spin_prepare.py
```

The default source and output paths are the ones above. Override them with
`--source` and `--out` if the checkout is elsewhere:

```sh
/tmp/gemspin-venv312/bin/python tools/human_spin_prepare.py \
  --source /path/to/Human_in_the_Loop_20261209_texture.glb \
  --out fixtures/human-spin
```

The script validates the binary as it writes it, and two consecutive runs are
byte-identical. To validate an existing file:

```sh
/tmp/gemspin-venv312/bin/python tools/human_spin_prepare.py --check fixtures/human-spin/human_spin.bin
```

Check the metadata syntax with:

```sh
python3 -m json.tool fixtures/human-spin/human_spin.json >/dev/null
```

## Golden frames

`frames/00.png … 49.png` are the native golden frames. `human_spin.json` records
each frame's `index`, `angle_deg`, `raw_sha256` and `png_sha256`, plus
`sequence_rgba_sha256`:

```text
82020feb3d31751e9d35b9d3fc414b01b707db319fd55dc65ada1a9d65a2b496
```

Raw hashes are canonical for GPU parity; PNG hashes pin the committed files.
Verify with:

```sh
python3 tools/model_spin_frames.py --fixture fixtures/human-spin --check
```

The native renderer is `poc/gles/examples/model_spin.rs`; evidence is in
`reports/human-spin.json`.
