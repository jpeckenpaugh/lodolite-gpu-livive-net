# Gem Spin asset

Compact, deterministic low-poly version of the Lodolite gem for the 320×320
GPU spin demo. The source GLB is not committed. The fixture contains the compact
asset, its metadata, a preview, and the 50 golden frames:

| File | Purpose |
|---|---|
| `gem_spin.bin` | `LGSP` v1 triangle soup: positions, indices, one RGBA colour per face |
| `gem_spin.json` | source pin, reduction/colour metadata, palette, camera, frame/spin parameters, per-frame hashes |
| `preview.png` | 320×320 static frame-0 preview (not a golden frame) |
| `frames/00.png … 49.png` | 50 lossless 320×320 golden frames |

The asset is **370 triangles** and **1,110 unwelded vertices**, in **19,280
bytes**. The source mesh is 388,304 triangles / 203,435 vertices, read from:

```text
/Users/jarad/git/lodolite-3d-models/Lodalite_Stone_gold_and_blue.glb
size   56,769,424 bytes
sha256 a18f2607875baf6601ea89614e1c848517fa67e438265d7f746e20a8f0bc6251
```

## Reduction

The source is a thin, near-convex faceted slab, but it is split into 38 open
surface patches. Direct quadric decimation of that topology produces cracks and
long spikes at patch boundaries, so this asset uses:

1. Average source vertices per **0.12** unit voxel (404 cluster centres).
2. Take the **convex hull** of those centres (187 vertices, 370 faces).
3. Sample the embedded 8192×8192 base-colour JPEG at each source triangle's UV
   centroid with bilinear filtering.
4. Give each hull face the colour of the nearest source triangle centroid in 3D.
5. Shade in linear light with a fixed direction:
   `c_linear * (0.82 + 0.38 * max(0, n·L))`, where
   `L = (-0.332580, 0.617649, 0.712672)`, then sRGB encode.
6. Quantise the 370 baked face colours to a **28-colour** median-cut palette.
7. Duplicate the three vertices of every triangle so each face has one constant
   RGBA8 colour (no texture sampling at runtime).

The hull fills shallow concavities. Voxel clustering also shrinks the output
bounds by roughly 0.02 units in X/Y relative to the source; the silhouette at
320×320 is preserved. This is intentional: the result is a clean faceted gem,
not a mesh-fidelity archive.

Tool versions used to generate this copy are recorded in `gem_spin.json`:
Python 3.12.15, numpy 2.5.5, trimesh 5.2.2, scipy 1.18.1, Pillow 13.0.0.

## Binary layout (`gem_spin.bin`)

All integers and floats are **little-endian**. `LGSP` positions are the actual
model-space coordinates in metres; no additional scale or centring is applied.
The mesh is already centred near the origin by the source transform.

| Offset | Size | Type | Meaning |
|---:|---:|---|---|
| 0 | 4 | bytes | Magic: `4c 47 53 50` (`LGSP`) |
| 4 | 4 | `u32` | Format version: `1` |
| 8 | 4 | `u32` | `vertex_count` = 1110 |
| 12 | 4 | `u32` | `index_count` = 1110 (three indices per triangle) |
| 16 | 24 | 6 × `f32` | Bounds: `min_x, min_y, min_z, max_x, max_y, max_z` |
| 40 | 13,320 | `vertex_count` × 3 × `f32` | Positions, `x y z` per vertex |
| 13,360 | 4,440 | `index_count` × `u32` | Triangle indices |
| 17,800 | 1,480 | `triangle_count` × 4 × `u8` | Face colours: `r g b a` per triangle |
| 19,280 | | | End of file |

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
- Camera position `(2.581687, 1.124755, 4.131563)`, target `(0,0,0)`,
  up `(0,1,0)`, orthographic view height **2.25** world units. The position is
  yaw **32°**, pitch **13°**, distance 5.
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
python3.12 -m venv /tmp/gemspin-venv
/tmp/gemspin-venv/bin/pip install "numpy==2.5.5" "trimesh==5.2.2" \
  "scipy==1.18.1" "pillow==13.0.0"
/tmp/gemspin-venv/bin/python tools/gem_spin_prepare.py
```

The default source and output paths are the ones above. Override them with
`--source` and `--out` if the checkout is elsewhere:

```sh
/tmp/gemspin-venv/bin/python tools/gem_spin_prepare.py \
  --source /path/to/Lodalite_Stone_gold_and_blue.glb \
  --out fixtures/gem-spin
```

The script validates the binary as it writes it. To validate an existing file:

```sh
/tmp/gemspin-venv/bin/python tools/gem_spin_prepare.py --check fixtures/gem-spin/gem_spin.bin
```

Check the metadata syntax with:

```sh
python3 -m json.tool fixtures/gem-spin/gem_spin.json >/dev/null
```

## Golden frames

`frames/00.png … 49.png` are the native golden frames. Each entry in
`gem_spin.json` records:

- `raw_sha256` — canonical hash over the 320×320 RGBA8 bytes (409,600 bytes).
- `png_sha256` — hash of the committed PNG file, for file integrity.
- `angle_deg` — the frame's Y rotation.

The manifest also pins `sequence_rgba_sha256` over the concatenated raw frames.
Use raw hashes for GPU/native parity; PNG hashes can depend on the Pillow/zlib
version used to write the file.

Regenerate and verify with package B's tool:

```sh
python3 tools/gem_spin_frames.py --render --determinism
python3 tools/gem_spin_frames.py --check
```

The native renderer is `poc/gles/examples/gem_spin.rs`; the evidence report is
`reports/gem-spin.json`.
