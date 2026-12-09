#!/usr/bin/env python3
"""Prepare the compact Buddha-spin asset from the source Meshy GLB.

This is a build-time helper, not a runtime dependency. It reads the source GLB
read-only, welds duplicate vertices so the mesh is 2-manifold, reduces it with
quadric edge-collapse decimation, bakes a constant RGBA colour per triangle,
writes the deterministic LGSP binary, writes metadata, and renders a static
preview.

The source is an organic seated figure with a branching tree canopy and a
cable/root nest. A convex hull or voxel-cluster hull would lose the tree, so the
reduction uses quadric decimation instead. The source also carries 557,811
duplicate vertex records: welding by exact position turns 1,088,582 open-border
edges into shared manifold edges. Decimating the unwelded mesh stalls at about
70k triangles; the welded mesh reaches the 2,000-triangle target.

Colours are sampled from the embedded 2048x2048 base-colour texture at each
source triangle's UV centroid, assigned to the nearest reduced-face centroid in
3D, shaded with one fixed world-space light, and quantised to a small palette.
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
    "/Users/jarad/git/lodolite-3d-models/"
    "Meshy_AI_Hypervisor_the_Digital_Buddha_sitting_20261209_texture.glb"
)
REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_OUT = REPO_ROOT / "fixtures" / "buddha-spin"

TARGET_TRIANGLES = 2000
SIMPLIFY_AGGRESSIVENESS = 5.0
PALETTE_SIZE = 48
BACKGROUND = (8, 10, 18, 255)

CAMERA_YAW_DEG = 30.0
CAMERA_PITCH_DEG = 12.0
CAMERA_DISTANCE = 5.0
ORTHO_HEIGHT = 2.35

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


def weld_vertices(vertices: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Merge exactly coincident vertex records, returning (positions, inverse)."""
    unique, inverse = np.unique(vertices, axis=0, return_inverse=True)
    return unique, inverse.astype(np.int64)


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


def face_normals(positions: np.ndarray, faces: np.ndarray) -> np.ndarray:
    a = positions[faces[:, 0]]
    b = positions[faces[:, 1]]
    c = positions[faces[:, 2]]
    normals = np.cross(b - a, c - a)
    lengths = np.linalg.norm(normals, axis=1)
    if np.any(lengths < 1e-15):
        raise ValueError("reduced mesh has a degenerate triangle")
    return normals / lengths[:, None]


def signed_volume(positions: np.ndarray, faces: np.ndarray) -> float:
    a = positions[faces[:, 0]]
    b = positions[faces[:, 1]]
    c = positions[faces[:, 2]]
    return float(np.sum(np.einsum("ij,ij->i", a, np.cross(b, c))) / 6.0)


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

    # Colour every source triangle at the centroid of its UVs.
    source_uv = uv[faces].mean(axis=1)
    source_rgb = sample_texture_bilinear(texture, source_uv)
    source_centroids = vertices[faces].mean(axis=1)
    source_tree = cKDTree(source_centroids)

    # Weld exactly coincident vertex records so decimation sees a 2-manifold
    # surface. Without this the source's open patches block edge collapse.
    welded_vertices, inverse = weld_vertices(vertices)
    welded_faces = inverse[faces].astype(np.int32)
    duplicate_vertices = source_vertices - len(welded_vertices)

    reduced_vertices, reduced_faces = fast_simplification.simplify(
        welded_vertices,
        welded_faces,
        target_count=TARGET_TRIANGLES,
        agg=SIMPLIFY_AGGRESSIVENESS,
    )
    reduced_vertices = np.asarray(reduced_vertices, dtype=np.float64)
    reduced_faces = np.asarray(reduced_faces, dtype=np.int64)
    triangle_count = int(len(reduced_faces))

    if not (1000 <= triangle_count <= 2000):
        raise ValueError(
            f"reduced triangle count {triangle_count} is outside 1000..2000"
        )

    # The decimator preserves the source winding; check orientation and flip
    # only if the whole closed component came out inward-facing.
    if signed_volume(reduced_vertices, reduced_faces) < 0.0:
        reduced_faces = reduced_faces[:, ::-1].copy()

    normals = face_normals(reduced_vertices, reduced_faces)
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

    vertex_count = triangle_count * 3  # unwelded triangle soup
    index_count = triangle_count * 3
    soup_positions = reduced_vertices[reduced_faces].reshape(-1, 3).astype("<f4")
    indices = np.arange(vertex_count, dtype="<u4")
    bounds = min_max(soup_positions)

    bin_path = out_dir / "buddha_spin.bin"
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
            "bin": "buddha_spin.bin",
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
            "method": "welded quadric edge-collapse decimation",
            "details": (
                "exact-coincident vertices merged, then fast_simplification quadric "
                "decimation; welding closes 1,088,582 open-edge records so the "
                "organic figure, tree canopy and cable/root nest survive as one "
                "silhouette"
            ),
            "target_triangles": TARGET_TRIANGLES,
            "aggressiveness": SIMPLIFY_AGGRESSIVENESS,
            "duplicate_vertices_merged": int(duplicate_vertices),
            "welded_vertices": int(len(welded_vertices)),
            "output_triangles": triangle_count,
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
    }

    json_path = out_dir / "buddha_spin.json"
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
        help="only validate an existing buddha_spin.bin and exit",
    )
    args = parser.parse_args()

    if args.check is not None:
        validate_asset(args.check)
        return 0

    build_asset(args.source, args.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
