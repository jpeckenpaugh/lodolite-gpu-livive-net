#!/usr/bin/env python3
"""Prepare the compact Human-in-the-Loop spin asset from the source Meshy GLB.

This is a build-time helper, not a runtime dependency.  It reads the source
GLB read-only, reduces the organic figure and its orbiting molecular spheres to
a small faceted mesh, bakes a constant RGBA colour per triangle, writes the
deterministic LGSP binary, writes metadata, and renders a static preview.

The reduction is deliberately simple and reproducible:

  * weld source vertices on a 0.008 m voxel grid (averaged cluster centres),
    which also stitches the source's 1,084 open surface patches together,
  * quadric edge-collapse decimate the welded surface to 1,200 triangles
    (fast-simplification, deterministic),
  * sample the embedded base-colour texture at each source triangle's UV
    centroid with bilinear filtering,
  * give each reduced face the colour of the nearest source triangle centroid,
  * orient each face against that source triangle's normal,
  * shade in linear light with a fixed world-space directional light,
  * quantise the baked face colours to a 64-colour median-cut palette, with
    saturated accents repeated so the molecular sphere colours survive.

The source is organic and split into 1,084 disconnected patches, so a convex
hull is wrong and direct decimation of the raw mesh would preserve hundreds of
patch boundaries (at least ~4 triangles per component).  The fine voxel weld
merges shared patch boundaries into one surface before decimation.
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

import fast_simplification
import numpy as np
import scipy
import trimesh
from PIL import Image, ImageDraw
from scipy.spatial import cKDTree

MAGIC = b"LGSP"
VERSION = 1
HEADER_SIZE = 40  # 4 + 4*3 + 6*4

DEFAULT_SOURCE = Path(
    "/Users/jarad/git/lodolite-3d-models/Human_in_the_Loop_20261209_texture.glb"
)
REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_OUT = REPO_ROOT / "fixtures" / "human-spin"

VOXEL_SIZE = 0.008
TARGET_TRIANGLES = 1200
MIN_TRIANGLES = 800
MAX_TRIANGLES = 1500
PALETTE_SIZE = 64
ACCENT_WEIGHT = 8
BACKGROUND = (8, 10, 18, 255)

CAMERA_YAW_DEG = 32.0
CAMERA_PITCH_DEG = 12.0
CAMERA_DISTANCE = 5.0
ORTHO_HEIGHT = 2.15  # fits every spin frame with ~8% margin

# Fixed world-space light, stored normalised in the JSON.
LIGHT = np.array([-0.35, 0.65, 0.75], dtype=np.float64)
LIGHT = LIGHT / np.linalg.norm(LIGHT)
AMBIENT = 0.90
DIFFUSE = 0.45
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


def sample_texture_bilinear(image: Image.Image, uv: np.ndarray) -> np.ndarray:
    """Sample an RGB image at UV coordinates in trimesh's lower-left convention."""
    rgb = np.asarray(image.convert("RGB"), dtype=np.float32)
    height, width = rgb.shape[:2]
    x = np.clip(uv[:, 0] * (width - 1), 0.0, width - 1.0)
    y = np.clip((1.0 - uv[:, 1]) * (height - 1), 0.0, height - 1.0)

    x0 = np.floor(x).astype(np.int64)
    y0 = np.floor(y).astype(np.int64)
    x1 = np.minimum(x0 + 1, width - 1)
    y1 = np.minimum(y0 + 1, height - 1)
    fx = (x - x0)[:, None]
    fy = (y - y0)[:, None]

    c00 = rgb[y0, x0]
    c10 = rgb[y0, x1]
    c01 = rgb[y1, x0]
    c11 = rgb[y1, x1]
    return (
        c00 * (1.0 - fx) * (1.0 - fy)
        + c10 * fx * (1.0 - fy)
        + c01 * (1.0 - fx) * fy
        + c11 * fx * fy
    )


def weld_vertices(
    vertices: np.ndarray, faces: np.ndarray, voxel_size: float
) -> tuple[np.ndarray, np.ndarray, int, int, int]:
    """Weld vertices on a voxel grid so shared patch boundaries become connected."""
    origin = vertices.min(axis=0)
    keys = np.floor((vertices - origin) / voxel_size).astype(np.int64)
    _, inverse = np.unique(keys, axis=0, return_inverse=True)
    counts = np.bincount(inverse)
    welded = np.column_stack(
        [
            np.bincount(inverse, weights=vertices[:, axis]) / counts
            for axis in range(3)
        ]
    )
    remapped = inverse[faces]
    keep = (
        (remapped[:, 0] != remapped[:, 1])
        & (remapped[:, 1] != remapped[:, 2])
        & (remapped[:, 0] != remapped[:, 2])
    )
    degenerate = int((~keep).sum())
    return welded, remapped[keep], int(len(welded)), int(keep.sum()), degenerate


def face_normals(positions: np.ndarray, faces: np.ndarray) -> np.ndarray:
    a = positions[faces[:, 0]]
    b = positions[faces[:, 1]]
    c = positions[faces[:, 2]]
    normals = np.cross(b - a, c - a)
    lengths = np.linalg.norm(normals, axis=1)
    if np.any(lengths < 1e-15):
        raise ValueError("reduced mesh has a degenerate triangle")
    normals /= lengths[:, None]
    return normals


def orient_faces(
    positions: np.ndarray,
    faces: np.ndarray,
    source_normals: np.ndarray,
    source_tree: cKDTree,
) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Flip faces whose winding disagrees with the nearest source triangle."""
    faces = faces.copy()
    normals = face_normals(positions, faces)
    centroids = positions[faces].mean(axis=1)
    _, nearest = source_tree.query(centroids, k=1)
    flip = np.einsum("ij,ij->i", normals, source_normals[nearest]) < 0.0
    faces[flip] = faces[flip][:, [0, 2, 1]]
    normals = face_normals(positions, faces)
    return faces, normals, nearest


def quantise_palette(colors: np.ndarray, count: int) -> np.ndarray:
    """Median-cut palette, with saturated accents repeated for survival."""
    maximum = colors.max(axis=1).astype(np.float64)
    minimum = colors.min(axis=1).astype(np.float64)
    saturation = (maximum - minimum) / np.maximum(maximum, 1.0)
    value = maximum / 255.0
    accents = (saturation > 0.30) & (value > 0.30)

    samples = colors.reshape(-1, 3)
    if np.any(accents):
        samples = np.vstack([samples] + [colors[accents]] * ACCENT_WEIGHT)

    image = Image.fromarray(samples.reshape(1, -1, 3), mode="RGB")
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
    """Render the reduced mesh with a painter's algorithm at 4x then downsample."""
    position, _, right, true_up, forward = camera_geometry()
    supersample = 4
    size = 320
    canvas = size * supersample

    relative = positions - position
    cam_x = relative @ right
    cam_y = relative @ true_up
    depth = relative @ forward
    scale = canvas / ORTHO_HEIGHT
    screen = np.column_stack(
        (canvas / 2.0 + cam_x * scale, canvas / 2.0 - cam_y * scale)
    )

    image = Image.new("RGB", (canvas, canvas), BACKGROUND[:3])
    draw = ImageDraw.Draw(image)
    order = np.argsort(depth[faces].mean(axis=1))[::-1]
    for face_index in order:
        face = faces[face_index]
        polygon = [tuple(screen[index]) for index in face]
        colour = tuple(int(value) for value in face_rgb[face_index])
        draw.polygon(polygon, fill=colour, outline=colour)

    image = image.resize((size, size), Image.Resampling.LANCZOS)
    image.save(path)


def build_asset(source: Path, out_dir: Path) -> dict:
    if not source.is_file():
        raise FileNotFoundError(source)
    out_dir.mkdir(parents=True, exist_ok=True)

    source_hash = sha256_file(source)
    scene = trimesh.load(source, process=False)
    if len(scene.geometry) != 1:
        raise ValueError(f"expected one geometry, found {len(scene.geometry)}")
    mesh = next(iter(scene.geometry.values()))
    vertices = np.asarray(mesh.vertices, dtype=np.float64)
    faces = np.asarray(mesh.faces, dtype=np.int64)
    uv = np.asarray(mesh.visual.uv, dtype=np.float64)
    if len(uv) != len(vertices):
        raise ValueError("source has no per-vertex UVs")
    texture = mesh.visual.material.baseColorTexture
    if texture is None:
        raise ValueError("source has no base-colour texture")

    source_triangles = int(len(faces))
    source_vertices = int(len(vertices))

    # Colour every source triangle at the centroid of its UVs, and keep the
    # source normals for orientation.
    source_uv = uv[faces].mean(axis=1)
    source_rgb = sample_texture_bilinear(texture, source_uv)
    source_centroids = vertices[faces].mean(axis=1)
    source_normals = face_normals(vertices, faces)
    source_tree = cKDTree(source_centroids)

    # Weld patch boundaries, then decimate the now-connected surface.
    welded_vertices, welded_faces, cluster_points, cluster_triangles, degenerate = (
        weld_vertices(vertices, faces, VOXEL_SIZE)
    )
    reduced_vertices, reduced_faces = fast_simplification.simplify(
        welded_vertices, welded_faces, target_count=TARGET_TRIANGLES
    )
    reduced_vertices = np.asarray(reduced_vertices, dtype=np.float64)
    reduced_faces = np.asarray(reduced_faces, dtype=np.int64)

    reduced_faces, normals, nearest_source = orient_faces(
        reduced_vertices, reduced_faces, source_normals, source_tree
    )
    reduced_centroids = reduced_vertices[reduced_faces].mean(axis=1)
    _, nearest_source = source_tree.query(reduced_centroids, k=1)

    lambert = np.clip(normals @ LIGHT, 0.0, 1.0)
    shade = AMBIENT + DIFFUSE * lambert
    linear = (source_rgb[nearest_source] / 255.0) ** GAMMA
    baked = np.clip(
        255.0 * np.clip(linear * shade[:, None], 0.0, 1.0) ** (1.0 / GAMMA),
        0.0,
        255.0,
    )
    baked_rgb = np.rint(baked).astype(np.uint8)

    palette_rgb = quantise_palette(baked_rgb, PALETTE_SIZE)
    face_rgb = map_to_palette(baked_rgb, palette_rgb)
    palette_rgba = np.column_stack(
        (palette_rgb, np.full(len(palette_rgb), 255, dtype=np.uint8))
    )
    face_rgba = np.column_stack(
        (face_rgb, np.full(len(face_rgb), 255, dtype=np.uint8))
    )

    triangle_count = int(len(reduced_faces))
    if not (MIN_TRIANGLES <= triangle_count <= MAX_TRIANGLES):
        raise ValueError(
            f"reduced triangle count {triangle_count} is outside "
            f"{MIN_TRIANGLES}..{MAX_TRIANGLES}"
        )

    vertex_count = triangle_count * 3  # unwelded triangle soup
    index_count = triangle_count * 3
    soup_positions = reduced_vertices[reduced_faces].reshape(-1, 3).astype("<f4")
    indices = np.arange(vertex_count, dtype="<u4")
    bounds = min_max(soup_positions)

    # Component count, for the metadata / handoff.
    edges = np.vstack(
        (
            reduced_faces[:, [0, 1]],
            reduced_faces[:, [1, 2]],
            reduced_faces[:, [2, 0]],
        )
    )
    components = len(trimesh.graph.connected_components(edges, min_len=1))

    bin_path = out_dir / "human_spin.bin"
    with open(bin_path, "wb") as handle:
        handle.write(struct.pack("<4sIII", MAGIC, VERSION, vertex_count, index_count))
        handle.write(bounds.tobytes(order="C"))
        handle.write(soup_positions.tobytes(order="C"))
        handle.write(indices.tobytes(order="C"))
        handle.write(face_rgba.astype(np.uint8).tobytes(order="C"))

    preview_path = out_dir / "preview.png"
    render_preview(reduced_vertices, reduced_faces, face_rgb, preview_path)

    # Read the binary back before publishing metadata.
    validate_asset(bin_path, expected_vertices=vertex_count, expected_indices=index_count)

    camera_position, target, _, _, _ = camera_geometry()
    metadata = {
        "format": "LGSP",
        "version": VERSION,
        "source": {
            "name": source.name,
            "sha256": source_hash,
            "size_bytes": int(source.stat().st_size),
            "mesh": {
                "vertices": source_vertices,
                "triangles": source_triangles,
                "bounds": {
                    "min": [float(value) for value in vertices.min(axis=0)],
                    "max": [float(value) for value in vertices.max(axis=0)],
                },
            },
        },
        "output": {
            "bin": "human_spin.bin",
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
            "method": (
                "voxel-grid vertex weld followed by quadric edge-collapse decimation"
            ),
            "details": (
                "the source is organic and split into 1,084 disconnected surface "
                "patches; welding vertices on a 0.008 m grid stitches shared patch "
                "boundaries into one surface so decimation can reach 1,200 triangles "
                "without reserving four triangles per patch"
            ),
            "voxel_size": VOXEL_SIZE,
            "cluster_points": cluster_points,
            "cluster_triangles": cluster_triangles,
            "degenerate_triangles_removed": degenerate,
            "target_triangles": TARGET_TRIANGLES,
            "simplified_vertices": int(len(reduced_vertices)),
            "simplified_triangles": triangle_count,
            "components": components,
            "tools": {
                "python": platform.python_version(),
                "numpy": np.__version__,
                "trimesh": trimesh.__version__,
                "scipy": scipy.__version__,
                "pillow": Image.__version__,
                "fast_simplification": fast_simplification.__version__,
            },
        },
        "color_bake": {
            "base_color_texture": {
                "embedded_jpeg": f"{texture.width}x{texture.height}",
            },
            "source_sample": "bilinear base-colour sample at source-triangle UV centroid",
            "face_assignment": "nearest source-triangle centroid in 3D",
            "face_orientation": "flip winding when it disagrees with the nearest source normal",
            "shading": (
                "linear-light Lambert: c_linear * (ambient + diffuse * max(0, n·L)), "
                "then sRGB encode and quantise"
            ),
            "light_direction": [float(value) for value in LIGHT],
            "ambient": AMBIENT,
            "diffuse": DIFFUSE,
            "gamma": GAMMA,
            "palette_size": int(len(palette_rgba)),
            "accent_weight": ACCENT_WEIGHT,
            "accent_rule": "saturated baked colours (sat>0.30, value>0.30) repeated 8x before median cut",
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
            "fit": "max projected extent over all 50 spin frames, ~8% margin",
        },
        "animation": {
            "frames": 50,
            "fps": 10,
            "duration_seconds": 5.0,
            "spin_axis": [0.0, 1.0, 0.0],
            "angle_formula": "theta_i = 2*pi*i/50, i=0..49",
            "rotation": "right-handed rotation about +Y before the camera view",
        },
    }

    json_path = out_dir / "human_spin.json"
    json_path.write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")
    print(f"source: {source} ({source_hash})")
    print(
        f"reduced: {source_triangles} -> {triangle_count} triangles, "
        f"{vertex_count} soup vertices, {len(palette_rgba)} colours"
    )
    print(f"wrote: {bin_path} ({bin_path.stat().st_size} bytes)")
    print(f"wrote: {json_path}")
    print(f"wrote: {preview_path}")
    return metadata


def validate_asset(
    bin_path: Path, expected_vertices: int | None = None, expected_indices: int | None = None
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
    if not np.all(colors[:, 3] == 255):
        raise ValueError("face colours must be opaque")

    summary = {
        "bytes": len(data),
        "vertices": int(vertex_count),
        "indices": int(index_count),
        "triangles": int(triangle_count),
        "colors": int(colors.shape[0]),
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
        help="only validate an existing human_spin.bin and exit",
    )
    args = parser.parse_args()

    if args.check is not None:
        validate_asset(args.check)
        return 0

    build_asset(args.source, args.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
