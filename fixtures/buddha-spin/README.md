# Buddha Spin asset

Compact, deterministic low-poly version of the Digital Buddha for the 320×320
GPU spin demo. The source GLB is not committed. The fixture contains the compact
asset, its metadata, a preview and the 50 golden frames:

| File | Purpose |
|---|---|
| `buddha_spin.bin` | `LGSP` v1 triangle soup: positions, indices, one RGBA colour per face |
| `buddha_spin.json` | source pin, reduction/colour metadata, palette, camera, spin parameters, per-frame hashes |
| `preview.png` | 320×320 static frame-0 preview (not a golden frame) |
| `frames/00.png … 49.png` | 50 lossless 320×320 golden frames |

The asset is **1,996 triangles** and **5,988 unwelded vertices**, in **103,832
bytes**. The source mesh is 4,747,102 triangles / 2,927,068 vertices, read from:

```text
/Users/jarad/git/lodolite-3d-models/Meshy_AI_Hypervisor_the_Digital_Buddha_sitting_20261209_texture.glb
size   165,985,240 bytes
sha256 f923f54e29b3d8aa0165f70c9ccdbbf300068c2730379582c79b288ce32891b7
```

## Reduction

The source is one dense organic mesh: a seated figure, a branching tree canopy
and a cable/root nest. A convex hull or voxel-cluster hull (the gem method)
would fill the gaps between the branches and cables, so this asset uses quadric
edge-collapse decimation instead:

1. Merge exactly coincident vertex records. This removes **557,811** duplicate
   vertices; the source has 1,088,582 open-border edge records, and without
   welding the decimator stalls at roughly 70k triangles.
2. Decimate the welded 2-manifold mesh to 2,000 triangles with
   `fast_simplification` quadric edge collapse, aggressiveness **5.0**. The
   output is 1,996 triangles.
3. Sample the embedded 2048×2048 base-colour JPEG at each source triangle's UV
   centroid with bilinear filtering.
4. Give each reduced face the colour of the nearest source-triangle centroid in
   3D.
5. Shade in linear light with a fixed direction:
   `c_linear * (0.82 + 0.38 * max(0, n·L))`, where
   `L = (-0.332580, 0.617649, 0.712672)`, then sRGB encode.
6. Quantise the 1,996 baked face colours to a **48-colour** median-cut palette.
7. Duplicate the three vertices of every triangle so each face has one constant
   RGBA8 colour (no texture sampling at runtime).

The decimated bounds shrink slightly relative to the source
(`x` minimum −0.954 → −0.914, `y` minimum −0.950 → −0.921); the seated
silhouette, canopy and root nest are preserved. Some thin cable ribbons become
faceted shards at this budget. This is intentional: the result is a clean
low-poly spin asset, not a mesh-fidelity archive.

Tool versions used to generate this copy are recorded in `buddha_spin.json`:
Python 3.12.15, numpy 2.5.5, trimesh 5.2.2, scipy 1.18.1, Pillow 13.0.0,
fast_simplification 0.2.0.

## Binary layout (`buddha_spin.bin`)

All integers and floats are **little-endian**. `LGSP` positions are the actual
model-space coordinates in metres; no additional scale or centring is applied.
The mesh is already centred near the origin by the source transform.

| Offset | Size | Type | Meaning |
|---:|---:|---|---|
| 0 | 4 | bytes | Magic: `4c 47 53 50` (`LGSP`) |
| 4 | 4 | `u32` | Format version: `1` |
| 8 | 4 | `u32` | `vertex_count` = 5988 |
| 12 | 4 | `u32` | `index_count` = 5988 (three indices per triangle) |
| 16 | 24 | 6 × `f32` | Bounds: `min_x, min_y, min_z, max_x, max_y, max_z` |
| 40 | 71,856 | `vertex_count` × 3 × `f32` | Positions, `x y z` per vertex |
| 71,896 | 23,952 | `index_count` × `u32` | Triangle indices |
| 95,848 | 7,984 | `triangle_count` × 4 × `u8` | Face colours: `r g b a` per triangle |
| 103,832 | | | End of file |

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
- Camera position `(2.445369, 1.039558, 4.235503)`, target `(0,0,0)`,
  up `(0,1,0)`, orthographic view height **2.35** world units. The position is
  yaw **30°**, pitch **12°**, distance 5. This is a 3/4 view of the figure,
  which faces the viewer at yaw 0.
- Spin about **+Y** (right-handed) before the camera view.
- **50 frames**, **10 fps**, 5-second loop.
- Frame angle: `theta_i = 2*pi*i/50`, for `i = 0..49`.

`preview.png` is frame 0, rendered with the per-face palette colours using a
back-to-front painter at 4× supersampling and Lanczos downsample. It is an
inspection aid only, not one of the golden frames.

## Reproduce

This is a build-time tool, not a project dependency. Use a temporary Python
3.12 environment:

```sh
python3.12 -m venv /tmp/gemspin-venv312
/tmp/gemspin-venv312/bin/pip install "numpy==2.5.5" "trimesh==5.2.2" \
  "scipy==1.18.1" "pillow==13.0.0" "fast_simplification==0.2.0"
/tmp/gemspin-venv312/bin/python tools/buddha_spin_prepare.py
```

The default source and output paths are the ones above. Override them with
`--source` and `--out` if the checkout is elsewhere:

```sh
/tmp/gemspin-venv312/bin/python tools/buddha_spin_prepare.py \
  --source /path/to/Meshy_AI_Hypervisor_the_Digital_Buddha_sitting_20261209_texture.glb \
  --out fixtures/buddha-spin
```

The script validates the binary as it writes it. To validate an existing file:

```sh
/tmp/gemspin-venv312/bin/python tools/buddha_spin_prepare.py \
  --check fixtures/buddha-spin/buddha_spin.bin
```

Check the metadata syntax with:

```sh
python3 -m json.tool fixtures/buddha-spin/buddha_spin.json >/dev/null
```

Two prepare runs produce byte-identical `buddha_spin.bin`, `buddha_spin.json`
and `preview.png`.

## Golden frames

`frames/00.png … 49.png` are the native golden frames. `buddha_spin.json`
records each frame's `index`, `angle_deg`, `raw_sha256` and `png_sha256`, plus
`sequence_rgba_sha256`:

```text
ada1903c4c306a5edf63aa1e1fe1d83aec2c29a9f6458141bf92714dd9e4a258
```

Raw hashes are canonical for GPU parity; PNG hashes pin the committed files.
Verify with:

```sh
python3 tools/model_spin_frames.py --fixture fixtures/buddha-spin --check
```

The native renderer is `poc/gles/examples/model_spin.rs`; evidence is in
`reports/buddha-spin.json`.
