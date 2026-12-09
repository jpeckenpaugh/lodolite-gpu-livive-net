#!/usr/bin/env python3
"""Prepare the compact NPU board spin asset from the source Meshy GLB.

This is a build-time helper, not a runtime dependency.  It reads the source
GLB read-only, builds a recognisable low-poly NPU package, bakes a constant
RGBA colour per triangle, writes the deterministic LGSP binary, writes
metadata, and renders a static preview.

Why a heightfield instead of plain quadric decimation
-----------------------------------------------------
The source board is a flat 1.90 x 0.18 x 1.90 m slab whose identity lives in
its *layout*: a raised central die with a dense bump array, a carrier frame
with radial bond wires, gold pads, and a square package with a hard edge.
Direct quadric decimation of the 3.1M-triangle scan to a few hundred faces
turns the package into spikes and loses the die/edge read entirely (the source
is also split into ~5,900 open patches).

The board is geometric, so this tool builds it from the geometry instead:

  * weld the source vertices on a 1e-4 m grid (the patches then form one
    connected surface),
  * detect the raised die plateau from a 64x64 max-height raster,
  * emit a closed package: a 16x16 die-top grid at the plateau height, a flat
    16-segment carrier frame at the rim height, a vertical die wall, square
    package sides, and a flat bottom,
  * bake the base colour of every face from the nearest source-triangle
    centroid in 3D (sampled from the embedded base-colour JPEG),
  * shade in linear light with a fixed directional light,
  * quantise the baked face colours to a small median-cut palette.

The 16x16 die grid deliberately aliases against the source's ~15x15 bump
array.  That moire is what keeps the array visible at 320x320 with a constant
colour per face; a grid aligned 1:1 with the bumps would average the array
away.  This is a stylised low-poly read, not a mesh-fidelity archive.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import platform
import struct
import sys
from pathlib import Path

import numpy as np
import scipy
import trimesh
from PIL import Image
from scipy.spatial import cKDTree

MAGIC = b"LGSP"
VERSION = 1
HEADER_SIZE = 40  # 4 + 4*3 + 6*4

DEFAULT_SOURCE = Path(
    "/Users/jarad/git/lodolite-3d-models/"
    "Meshy_AI_Lodolite_NPU_is_a_Deterministic_zero_20261209_texture.glb"
)
REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_OUT = REPO_ROOT / "fixtures" / "npu-spin"

WELD_TOLERANCE = 1e-4
HEIGHT_RASTER = 64
DIE_DIVISIONS = 16
PALETTE_SIZE = 48
BACKGROUND = (8, 10, 18, 255)

CAMERA_YAW_DEG = 35.0
CAMERA_PITCH_DEG = 48.0
CAMERA_DISTANCE = 5.0
ORTHO_HEIGHT = 2.9

# Fixed world-space light, stored normalised in the JSON.
LIGHT = np.array([-0.35, 0.65, 0.75], dtype=np.float64)
LIGHT = LIGHT / np.linalg.norm(LIGHT)
AMBIENT = 0.82
DIFFUSE = 0.38
GAMMA = 2.2


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def min_max(positions: np.ndarray) -> np.ndarray:
    """Return min/max rows as little-endian float32."""
    return np.vstack((positions.min(axis=0), positions.max(axis=0))).astype("<f4")


def load_source(source: Path) -> dict:
    """Read the GLB once and extract the welded geometry and baked colours."""
    scene = trimesh.load(source, process=False)
    if len(scene.geometry) != 1:
        raise ValueError(f"expected one geometry, found {len(scene.geometry)}")
    mesh = next(iter(scene.geometry.values()))
    vertices = np.asarray(mesh.vertices, dtype=np.float64)
    faces = np.asarray(mesh.faces, dtype=np.int32)
    uv = np.asarray(mesh.visual.uv, dtype=np.float64)
    if len(uv) != len(vertices):
        raise ValueError("source has no per-vertex UVs")
    texture = mesh.visual.material.baseColorTexture
    if texture is None:
        raise ValueError("source has no base-colour texture")

    # Weld the open photogrammetry patches into one connected surface.  The
    # positions are averaged per 1e-4 m cell so the result is deterministic.
    keys = np.round(vertices / WELD_TOLERANCE).astype(np.int64)
    _, inverse = np.unique(keys, axis=0, return_inverse=True)
    counts = np.bincount(inverse)
    welded = np.column_stack(
        [np.bincount(inverse, weights=vertices[:, axis]) / counts for axis in range(3)]
    )
    welded_faces = inverse[faces].astype(np.int32)

    # Sample the embedded texture at every source-triangle UV centroid.
    image = np.asarray(texture.convert("RGB"), dtype=np.float32)
    height, width = image.shape[:2]
    source_uv = uv[faces].mean(axis=1)
    x = np.clip(source_uv[:, 0] * (width - 1), 0.0, width - 1.0)
    y = np.clip((1.0 - source_uv[:, 1]) * (height - 1), 0.0, height - 1.0)
    x0 = np.floor(x).astype(np.int64)
    y0 = np.floor(y).astype(np.int64)
    x1 = np.minimum(x0 + 1, width - 1)
    y1 = np.minimum(y0 + 1, height - 1)
    fx = (x - x0)[:, None]
    fy = (y - y0)[:, None]
    face_rgb = (
        image[y0, x0] * (1.0 - fx) * (1.0 - fy)
        + image[y0, x1] * fx * (1.0 - fy)
        + image[y1, x0] * (1.0 - fx) * fy
        + image[y1, x1] * fx * fy
    )

    return {
        "vertices": vertices,
        "faces": faces,
        "welded": welded,
        "welded_faces": welded_faces,
        "face_rgb": face_rgb,
        "texture_size": (texture.width, texture.height),
        "source_vertices": int(len(vertices)),
        "source_triangles": int(len(faces)),
    }


def detect_die(
    welded: np.ndarray,
) -> tuple[np.ndarray, np.ndarray, float]:
    """Find the raised central die from a max-height raster."""
    low = welded.min(axis=0)
    high = welded.max(axis=0)
    span = high - low
    gx = np.clip(
        ((welded[:, 0] - low[0]) / span[0] * HEIGHT_RASTER).astype(np.int64),
        0,
        HEIGHT_RASTER - 1,
    )
    gz = np.clip(
        ((welded[:, 2] - low[2]) / span[2] * HEIGHT_RASTER).astype(np.int64),
        0,
        HEIGHT_RASTER - 1,
    )
    max_y = np.full(HEIGHT_RASTER * HEIGHT_RASTER, -np.inf)
    np.maximum.at(max_y, gz * HEIGHT_RASTER + gx, welded[:, 1])
    max_y = max_y.reshape(HEIGHT_RASTER, HEIGHT_RASTER)

    border = np.r_[max_y[0, :], max_y[-1, :], max_y[:, 0], max_y[:, -1]]
    rim = float(np.median(border))
    plateau = max_y > rim + 0.5 * (max_y.max() - rim)
    jj, ii = np.where(plateau)
    if not len(ii):
        raise ValueError("could not detect a raised die plateau")

    die_min = np.array(
        [
            low[0] + ii.min() / HEIGHT_RASTER * span[0],
            rim,
            low[2] + jj.min() / HEIGHT_RASTER * span[2],
        ]
    )
    die_max = np.array(
        [
            low[0] + (ii.max() + 1) / HEIGHT_RASTER * span[0],
            float(max_y[plateau].max()),
            low[2] + (jj.max() + 1) / HEIGHT_RASTER * span[2],
        ]
    )
    return die_min, die_max, rim


def bake_face_colors(
    welded: np.ndarray,
    source_faces: np.ndarray,
    source_face_rgb: np.ndarray,
    die_min: np.ndarray,
    die_max: np.ndarray,
    rim: float,
) -> tuple[np.ndarray, np.ndarray, list[tuple[np.ndarray, ...]], dict]:
    """Build the closed package mesh and a baked colour per face."""
    source_vertices = welded
    centroids = source_vertices[source_faces].mean(axis=1)
    tree = cKDTree(centroids)

    def color_at(point: np.ndarray) -> np.ndarray:
        return source_face_rgb[tree.query(point)[1]]

    # Die cell colours: nearest upward source triangle at the cell centre.  A
    # nearest sample (rather than an average) preserves the array contrast.
    xs = np.linspace(die_min[0], die_max[0], DIE_DIVISIONS + 1)
    zs = np.linspace(die_min[2], die_max[2], DIE_DIVISIONS + 1)
    die_level = float(die_max[1])
    die_colors = np.zeros((DIE_DIVISIONS, DIE_DIVISIONS, 3))
    for j in range(DIE_DIVISIONS):
        for i in range(DIE_DIVISIONS):
            centre = np.array(
                [(xs[i] + xs[i + 1]) / 2, die_level, (zs[j] + zs[j + 1]) / 2]
            )
            die_colors[j, i] = color_at(centre)

    vertices: list[tuple[float, float, float]] = []
    faces: list[tuple[int, int, int]] = []
    colors: list[tuple[int, int, int]] = []

    def add(pts, color) -> None:
        start = len(vertices)
        vertices.extend(tuple(float(value) for value in point) for point in pts)
        faces.append((start, start + 1, start + 2))
        colors.append(color)

    def shade(rgb, normal) -> tuple[int, int, int]:
        linear = (np.asarray(rgb, dtype=np.float64) / 255.0) ** GAMMA
        lambert = max(0.0, float(np.dot(normal, LIGHT)))
        scale = AMBIENT + DIFFUSE * lambert
        out = np.clip(255.0 * np.clip(linear * scale, 0.0, 1.0) ** (1.0 / GAMMA), 0, 255)
        return tuple(int(round(value)) for value in out)

    up = np.array([0.0, 1.0, 0.0])

    # Die top grid.
    for j in range(DIE_DIVISIONS):
        for i in range(DIE_DIVISIONS):
            a = (xs[i], die_level, zs[j])
            b = (xs[i + 1], die_level, zs[j])
            c = (xs[i], die_level, zs[j + 1])
            d = (xs[i + 1], die_level, zs[j + 1])
            color = shade(die_colors[j, i], up)
            add((a, c, b), color)
            add((b, c, d), color)

    x0, z0 = float(welded[:, 0].min()), float(welded[:, 2].min())
    x1, z1 = float(welded[:, 0].max()), float(welded[:, 2].max())
    dx0, dz0 = float(die_min[0]), float(die_min[2])
    dx1, dz1 = float(die_max[0]), float(die_max[2])

    # Carrier frame, one axis-aligned strip per side, split along the side.
    def strip(outer_a, outer_b, inner_a, inner_b) -> None:
        for k in range(DIE_DIVISIONS):
            t0 = k / DIE_DIVISIONS
            t1 = (k + 1) / DIE_DIVISIONS
            oa = np.array(outer_a) + t0 * (np.array(outer_b) - np.array(outer_a))
            ob = np.array(outer_a) + t1 * (np.array(outer_b) - np.array(outer_a))
            ia = np.array(inner_a) + t0 * (np.array(inner_b) - np.array(inner_a))
            ib = np.array(inner_a) + t1 * (np.array(inner_b) - np.array(inner_a))
            color = shade(color_at((oa + ob + ia + ib) / 4), up)
            add((oa, ia, ob), color)
            add((ob, ia, ib), color)

    strip((x0, rim, z0), (x1, rim, z0), (dx0, rim, dz0), (dx1, rim, dz0))
    strip((x1, rim, z0), (x1, rim, z1), (dx1, rim, dz0), (dx1, rim, dz1))
    strip((x1, rim, z1), (x0, rim, z1), (dx1, rim, dz1), (dx0, rim, dz1))
    strip((x0, rim, z1), (x0, rim, z0), (dx0, rim, dz1), (dx0, rim, dz0))

    # Four frame corners, split along the diagonal.
    for a, b, c, d in (
        ((x0, z0), (dx0, z0), (x0, dz0), (dx0, dz0)),
        ((x1, z0), (x1, dz0), (dx1, z0), (dx1, dz0)),
        ((x0, z1), (x0, dz1), (dx0, z1), (dx0, dz1)),
        ((x1, z1), (dx1, z1), (x1, dz1), (dx1, dz1)),
    ):
        pa = np.array([a[0], rim, a[1]])
        pb = np.array([b[0], rim, b[1]])
        pc = np.array([c[0], rim, c[1]])
        pd = np.array([d[0], rim, d[1]])
        color = shade(color_at((pa + pb + pc + pd) / 4), up)
        add((pa, pb, pc), color)
        add((pb, pd, pc), color)

    # Vertical die wall, one quad per die-edge segment.
    def wall(a, b, normal) -> None:
        pa = np.array(a)
        pb = np.array(b)
        pa2 = np.array([pa[0], rim, pa[2]])
        pb2 = np.array([pb[0], rim, pb[2]])
        color = shade(
            color_at((pa + pb + pa2 + pb2) / 4),
            np.array([normal[0], 0.0, normal[2]]),
        )
        add((pa, pb, pa2), color)
        add((pb, pb2, pa2), color)

    for i in range(DIE_DIVISIONS):
        wall((xs[i], die_level, dz0), (xs[i + 1], die_level, dz0), (0.0, 0.0, -1.0))
        wall((xs[i + 1], die_level, dz1), (xs[i], die_level, dz1), (0.0, 0.0, 1.0))
    for j in range(DIE_DIVISIONS):
        wall((dx1, die_level, zs[j]), (dx1, die_level, zs[j + 1]), (1.0, 0.0, 0.0))
        wall((dx0, die_level, zs[j + 1]), (dx0, die_level, zs[j]), (-1.0, 0.0, 0.0))

    # Package outer walls and bottom.
    bottom_y = float(welded[:, 1].min())

    def outer_wall(a, b, normal) -> None:
        pa = np.array(a)
        pb = np.array(b)
        pa2 = np.array([pa[0], bottom_y, pa[2]])
        pb2 = np.array([pb[0], bottom_y, pb[2]])
        color = shade(
            color_at((pa + pb + pa2 + pb2) / 4),
            np.array([normal[0], 0.0, normal[2]]),
        )
        add((pa, pb, pa2), color)
        add((pb, pb2, pa2), color)

    outer_wall((x0, rim, z0), (x1, rim, z0), (0.0, 0.0, -1.0))
    outer_wall((x1, rim, z0), (x1, rim, z1), (1.0, 0.0, 0.0))
    outer_wall((x1, rim, z1), (x0, rim, z1), (0.0, 0.0, 1.0))
    outer_wall((x0, rim, z1), (x0, rim, z0), (-1.0, 0.0, 0.0))

    bottom = np.array(
        [
            [x0, bottom_y, z0],
            [x1, bottom_y, z0],
            [x0, bottom_y, z1],
            [x1, bottom_y, z1],
        ]
    )
    bottom_color = shade(color_at([0.0, bottom_y, 0.0]), np.array([0.0, -1.0, 0.0]))
    add((bottom[0], bottom[1], bottom[2]), bottom_color)
    add((bottom[1], bottom[3], bottom[2]), bottom_color)

    vertices_array = np.asarray(vertices, dtype=np.float64)
    faces_array = np.asarray(faces, dtype=np.int32)
    colors_array = np.asarray(colors, dtype=np.uint8)

    details = {
        "die_min": [float(value) for value in die_min],
        "die_max": [float(value) for value in die_max],
        "die_level": die_level,
        "rim_level": rim,
        "bottom_level": bottom_y,
        "die_divisions": DIE_DIVISIONS,
    }
    return vertices_array, faces_array, colors_array, details


def quantise_palette(colors: np.ndarray, count: int) -> np.ndarray:
    """Median-cut palette over baked RGB values, sorted for reproducibility."""
    image = Image.fromarray(colors.reshape(1, -1, 3), mode="RGB")
    quantised = image.quantize(
        colors=count,
        method=Image.Quantize.MEDIANCUT,
        dither=Image.Dither.NONE,
    )
    raw = np.asarray(quantised.getpalette()[: count * 3], dtype=np.uint8).reshape(-1, 3)
    used = np.unique(np.asarray(quantised))
    palette = np.unique(raw[used], axis=0)
    if not (32 <= len(palette) <= 64):
        raise ValueError(f"palette has {len(palette)} colours; expected 32..64")
    return palette


def map_to_palette(colors: np.ndarray, palette: np.ndarray) -> np.ndarray:
    diff = colors[:, None, :].astype(np.int32) - palette[None, :, :].astype(np.int32)
    nearest = np.argmin(np.einsum("ijk,ijk->ij", diff, diff), axis=1)
    return palette[nearest]


def camera_geometry() -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray, np.ndarray]:
    yaw = math.radians(CAMERA_YAW_DEG)
    pitch = math.radians(CAMERA_PITCH_DEG)
    position = np.array(
        [
            CAMERA_DISTANCE * math.sin(yaw) * math.cos(pitch),
            CAMERA_DISTANCE * math.sin(pitch),
            CAMERA_DISTANCE * math.cos(yaw) * math.cos(pitch),
        ],
        dtype=np.float64,
    )
    target = np.zeros(3, dtype=np.float64)
    up = np.array([0.0, 1.0, 0.0], dtype=np.float64)
    forward = target - position
    forward /= np.linalg.norm(forward)
    right = np.cross(forward, up)
    right /= np.linalg.norm(right)
    true_up = np.cross(right, forward)
    return position, target, right, true_up, forward


def render_preview(
    positions: np.ndarray,
    faces: np.ndarray,
    face_rgb: np.ndarray,
    path: Path,
) -> None:
    """Rasterize the reduced mesh with an orthographic z-buffer at 4x."""
    position, target, right, true_up, forward = camera_geometry()
    supersample = 4
    size = 320
    canvas = size * supersample
    scale = canvas / ORTHO_HEIGHT

    relative = positions - target
    depth = relative @ forward
    screen_x = canvas / 2.0 + (relative @ right) * scale
    screen_y = canvas / 2.0 - (relative @ true_up) * scale

    z_buffer = np.full((canvas, canvas), np.inf, dtype=np.float64)
    image = np.empty((canvas, canvas, 3), dtype=np.uint8)
    image[:, :] = BACKGROUND[:3]

    for triangle in range(len(faces)):
        a, b, c = faces[triangle]
        xa, ya, za = screen_x[a], screen_y[a], depth[a]
        xb, yb, zb = screen_x[b], screen_y[b], depth[b]
        xc, yc, zc = screen_x[c], screen_y[c], depth[c]
        min_x = max(int(np.floor(min(xa, xb, xc))), 0)
        max_x = min(int(np.ceil(max(xa, xb, xc))), canvas - 1)
        min_y = max(int(np.floor(min(ya, yb, yc))), 0)
        max_y = min(int(np.ceil(max(ya, yb, yc))), canvas - 1)
        if max_x < min_x or max_y < min_y:
            continue

        grid_x, grid_y = np.meshgrid(
            np.arange(min_x, max_x + 1) + 0.5,
            np.arange(min_y, max_y + 1) + 0.5,
        )
        denominator = (yb - yc) * (xa - xc) + (xc - xb) * (ya - yc)
        if abs(denominator) < 1e-12:
            continue
        l1 = ((yb - yc) * (grid_x - xc) + (xc - xb) * (grid_y - yc)) / denominator
        l2 = ((yc - ya) * (grid_x - xc) + (xa - xc) * (grid_y - yc)) / denominator
        l3 = 1.0 - l1 - l2
        inside = (l1 >= 0.0) & (l2 >= 0.0) & (l3 >= 0.0)
        if not inside.any():
            continue
        triangle_depth = l1 * za + l2 * zb + l3 * zc
        window = z_buffer[min_y : max_y + 1, min_x : max_x + 1]
        update = inside & (triangle_depth < window)
        if update.any():
            window[update] = triangle_depth[update]
            window_image = image[min_y : max_y + 1, min_x : max_x + 1]
            window_image[update] = face_rgb[triangle]

    Image.fromarray(image).resize((size, size), Image.Resampling.LANCZOS).save(path)


def build_asset(source: Path, out_dir: Path) -> dict:
    if not source.is_file():
        raise FileNotFoundError(source)
    out_dir.mkdir(parents=True, exist_ok=True)

    source_hash = sha256_file(source)
    data = load_source(source)
    welded = data["welded"]
    source_faces = data["welded_faces"]
    source_face_rgb = data["face_rgb"]

    die_min, die_max, rim = detect_die(welded)
    positions, faces, baked_rgb, details = bake_face_colors(
        welded, source_faces, source_face_rgb, die_min, die_max, rim
    )

    palette_rgb = quantise_palette(baked_rgb, PALETTE_SIZE)
    face_rgb = map_to_palette(baked_rgb, palette_rgb)
    palette_rgba = np.column_stack(
        (palette_rgb, np.full(len(palette_rgb), 255, dtype=np.uint8))
    )
    face_rgba = np.column_stack(
        (face_rgb, np.full(len(face_rgb), 255, dtype=np.uint8))
    )

    triangle_count = int(len(faces))
    vertex_count = triangle_count * 3  # unwelded triangle soup
    index_count = triangle_count * 3
    soup_positions = positions[faces].reshape(-1, 3).astype("<f4")
    indices = np.arange(vertex_count, dtype="<u4")
    bounds = min_max(soup_positions)

    if not (300 <= triangle_count <= 800):
        raise ValueError(f"triangle count {triangle_count} is outside 300..800")

    bin_path = out_dir / "npu_spin.bin"
    with open(bin_path, "wb") as handle:
        handle.write(struct.pack("<4sIII", MAGIC, VERSION, vertex_count, index_count))
        handle.write(bounds.tobytes(order="C"))
        handle.write(soup_positions.tobytes(order="C"))
        handle.write(indices.tobytes(order="C"))
        handle.write(face_rgba.astype(np.uint8).tobytes(order="C"))

    preview_path = out_dir / "preview.png"
    render_preview(positions, faces, face_rgb, preview_path)

    # Read the binary back before publishing metadata.
    validate_asset(
        bin_path,
        expected_vertices=vertex_count,
        expected_indices=index_count,
        palette=palette_rgb,
    )

    camera_position, target, _, _, _ = camera_geometry()
    metadata = {
        "format": "LGSP",
        "version": VERSION,
        "source": {
            "name": source.name,
            "sha256": source_hash,
            "size_bytes": int(source.stat().st_size),
            "mesh": {
                "vertices": data["source_vertices"],
                "triangles": data["source_triangles"],
                "bounds": {
                    "min": [float(value) for value in data["vertices"].min(axis=0)],
                    "max": [float(value) for value in data["vertices"].max(axis=0)],
                },
                "welded_vertices": int(len(welded)),
            },
        },
        "output": {
            "bin": "npu_spin.bin",
            "sha256": sha256_file(bin_path),
            "size_bytes": int(bin_path.stat().st_size),
            "vertices": vertex_count,
            "indices": index_count,
            "triangles": triangle_count,
            "bounds": {
                "min": [float(value) for value in bounds[0]],
                "max": [float(value) for value in bounds[1]],
            },
        },
        "reduction": {
            "method": "welded heightfield ablation (raised die + carrier frame)",
            "details": (
                "source vertices welded at 1e-4 m; raised die plateau detected on a "
                "64x64 max-height raster; the package is rebuilt as a closed mesh "
                "with a 16x16 die-top grid, a flat 16-segment carrier frame, die "
                "wall, package sides and bottom; the 16x16 grid deliberately aliases "
                "against the source's ~15x15 bump array so the array survives "
                "constant per-face colour"
            ),
            "weld_tolerance": WELD_TOLERANCE,
            "height_raster": HEIGHT_RASTER,
            "die_divisions": details["die_divisions"],
            "die_bounds_min": details["die_min"],
            "die_bounds_max": details["die_max"],
            "die_level": details["die_level"],
            "rim_level": details["rim_level"],
            "bottom_level": details["bottom_level"],
            "tools": {
                "python": platform.python_version(),
                "numpy": np.__version__,
                "trimesh": trimesh.__version__,
                "scipy": scipy.__version__,
                "pillow": Image.__version__,
            },
        },
        "color_bake": {
            "base_color_texture": {
                "embedded_jpeg": "{}x{}".format(*data["texture_size"]),
            },
            "source_sample": "bilinear base-colour sample at source-triangle UV centroid",
            "face_assignment": "nearest source-triangle centroid in 3D at the face centroid",
            "shading": (
                "linear-light Lambert: c_linear * (ambient + diffuse * max(0, n·L)), "
                "then sRGB encode and quantise"
            ),
            "light_direction": [float(value) for value in LIGHT],
            "ambient": AMBIENT,
            "diffuse": DIFFUSE,
            "gamma": GAMMA,
            "palette_size": int(len(palette_rgba)),
        },
        "palette": [[int(value) for value in row] for row in palette_rgba],
        "frame": {
            "width": 320,
            "height": 320,
            "background": [int(value) for value in BACKGROUND],
        },
        "camera": {
            "projection": "orthographic",
            "position": [round(float(value), 6) for value in camera_position],
            "target": [0.0, 0.0, 0.0],
            "up": [0.0, 1.0, 0.0],
            "ortho_height": ORTHO_HEIGHT,
            "yaw_deg": CAMERA_YAW_DEG,
            "pitch_deg": CAMERA_PITCH_DEG,
            "distance": CAMERA_DISTANCE,
            "convention": (
                "right-handed look-at; +X right, +Y up, +Z toward viewer at yaw=0"
            ),
        },
        "animation": {
            "frames": 50,
            "fps": 10,
            "duration_seconds": 5.0,
            "spin_axis": [0.0, 1.0, 0.0],
            "angle_formula": "theta_i = 2*pi*i/50, i=0..49",
            "rotation": "right-handed rotation about +Y before the camera view",
        },
        "frames": [],
        "preview": {
            "file": "preview.png",
            "note": "static frame-0 inspection aid, not a golden frame",
        },
    }

    json_path = out_dir / "npu_spin.json"
    json_path.write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")
    print(f"source: {source} ({source_hash})")
    print(
        f"reduced: {data['source_triangles']} -> {triangle_count} triangles, "
        f"{vertex_count} soup vertices, {len(palette_rgba)} colours"
    )
    print(f"wrote: {bin_path} ({bin_path.stat().st_size} bytes)")
    print(f"wrote: {json_path}")
    print(f"wrote: {preview_path}")
    return metadata


def validate_asset(
    bin_path: Path,
    expected_vertices: int | None = None,
    expected_indices: int | None = None,
    palette: np.ndarray | None = None,
) -> dict:
    """Parse the LGSP file back and check every structural invariant."""
    data = bin_path.read_bytes()
    if len(data) < HEADER_SIZE:
        raise ValueError("binary is shorter than the header")
    magic, version, vertex_count, index_count = struct.unpack_from("<4sIII", data, 0)
    if magic != MAGIC:
        raise ValueError(f"bad magic: {magic!r}")
    if version != VERSION:
        raise ValueError(f"bad version: {version}")
    if index_count % 3:
        raise ValueError("index_count is not a multiple of 3")
    triangle_count = index_count // 3
    if vertex_count != index_count:
        raise ValueError("this asset must use one unwelded vertex per index")
    if expected_vertices is not None and vertex_count != expected_vertices:
        raise ValueError("vertex_count mismatch")
    if expected_indices is not None and index_count != expected_indices:
        raise ValueError("index_count mismatch")

    expected_size = HEADER_SIZE + vertex_count * 12 + index_count * 4 + triangle_count * 4
    if len(data) != expected_size:
        raise ValueError(f"file size {len(data)} != expected {expected_size}")

    offset = 16
    bounds = np.frombuffer(data, dtype="<f4", count=6, offset=offset)
    offset += 24
    positions = np.frombuffer(
        data, dtype="<f4", count=vertex_count * 3, offset=offset
    ).reshape(-1, 3)
    offset += vertex_count * 12
    indices = np.frombuffer(
        data, dtype="<u4", count=index_count, offset=offset
    )
    offset += index_count * 4
    colors = np.frombuffer(
        data, dtype=np.uint8, count=triangle_count * 4, offset=offset
    ).reshape(-1, 4)

    if not np.isfinite(positions).all():
        raise ValueError("non-finite position")
    if indices.min() < 0 or indices.max() >= vertex_count:
        raise ValueError("index out of range")
    if not np.array_equal(indices, np.arange(vertex_count, dtype=np.uint32)):
        raise ValueError("indices are not the identity soup ordering")
    actual_bounds = np.vstack((positions.min(axis=0), positions.max(axis=0))).astype(
        "<f4"
    )
    if not np.array_equal(bounds.reshape(2, 3), actual_bounds):
        raise ValueError("header bounds do not match positions")
    if colors.shape != (triangle_count, 4):
        raise ValueError("colour count does not match triangle count")
    if not (colors[:, 3] == 255).all():
        raise ValueError("face alpha is not opaque")
    soup = positions.reshape(triangle_count, 3, 3)
    if np.any(
        np.linalg.norm(
            np.cross(soup[:, 1] - soup[:, 0], soup[:, 2] - soup[:, 0]), axis=1
        )
        < 1e-15
    ):
        raise ValueError("degenerate triangle")
    if palette is not None:
        unique_colors = np.unique(colors[:, :3], axis=0)
        if not np.all(
            np.any(np.all(unique_colors[:, None, :] == palette[None, :, :], axis=2), axis=1)
        ):
            raise ValueError("face colour is not in the declared palette")

    summary = {
        "bytes": len(data),
        "vertices": int(vertex_count),
        "indices": int(index_count),
        "triangles": int(triangle_count),
        "colors": int(colors.shape[0]),
        "palette_colors": int(len(palette)) if palette is not None else None,
        "bounds_min": [float(value) for value in actual_bounds[0]],
        "bounds_max": [float(value) for value in actual_bounds[1]],
    }
    print("validated:", json.dumps(summary))
    return summary


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=DEFAULT_SOURCE)
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT)
    parser.add_argument(
        "--check",
        type=Path,
        help="only validate an existing npu_spin.bin and exit",
    )
    args = parser.parse_args()

    if args.check is not None:
        validate_asset(args.check)
        return 0

    build_asset(args.source, args.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
