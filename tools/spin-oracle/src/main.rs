//! Independent CPU oracle for the `LGSP` model-spin golden frames.
//!
//! This is a second implementation of the documented renderer semantics. It
//! does not link `lodolite-gles` or `lodolite-raster`; it parses the fixture
//! binary itself and reimplements the camera, projection, rotation, triangle
//! setup, edge rule, interpolation, depth test and RGBA8 encode.
//!
//! The reference values are the pinned `raw_sha256` hashes in each fixture JSON.
//! Golden PNGs are never read as rendering input.

mod json;
mod sha256;

use std::env;
use std::f64::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};

const NEAR: f32 = 0.1;
const FAR: f32 = 100.0;

/// Camera contract echoed from the native renderer; the fixture JSON is the
/// source of truth, so these are only used for diagnostics if a key is missing.
const DEFAULT_BACKGROUND: [u8; 4] = [0, 0, 0, 0];

const MODELS: [&str; 4] = ["gem", "npu", "human", "buddha"];

struct Mesh {
    positions: Vec<[f32; 3]>,
    colors: Vec<[u8; 4]>,
    triangle_count: usize,
}

#[derive(Clone, Copy)]
struct Camera {
    eye: [f32; 3],
    target: [f32; 3],
    up: [f32; 3],
    ortho_height: f32,
}

struct Fixture {
    model: String,
    width: u32,
    height: u32,
    frames: u32,
    background: [u8; 4],
    camera: Camera,
    hashes: Vec<String>,
    sequence_hash: Option<String>,
    mesh: Mesh,
}

// ---------------------------------------------------------------------------
// LGSP parsing
// ---------------------------------------------------------------------------

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read_f32(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn load_mesh(path: &Path) -> Result<Mesh, String> {
    let bytes = fs::read(path).map_err(|error| format!("read {}: {error}", path.display()))?;
    if bytes.len() < 40 {
        return Err(format!("{}: shorter than the 40-byte header", path.display()));
    }
    if &bytes[0..4] != b"LGSP" {
        return Err(format!("{}: bad magic", path.display()));
    }
    let version = read_u32(&bytes, 4);
    if version != 1 {
        return Err(format!("{}: unsupported version {version}", path.display()));
    }
    let vertex_count = read_u32(&bytes, 8) as usize;
    let index_count = read_u32(&bytes, 12) as usize;
    let triangle_count = index_count / 3;
    if !index_count.is_multiple_of(3) || vertex_count != index_count {
        return Err(format!(
            "{}: expected an unwelded soup (vertices {vertex_count}, indices {index_count})",
            path.display()
        ));
    }
    let positions_start = 40usize;
    let positions_len = vertex_count * 3 * 4;
    let indices_start = positions_start + positions_len;
    let indices_len = index_count * 4;
    let colors_start = indices_start + indices_len;
    let colors_len = triangle_count * 4;
    if bytes.len() != colors_start + colors_len {
        return Err(format!(
            "{}: length {} does not match the header (expected {})",
            path.display(),
            bytes.len(),
            colors_start + colors_len
        ));
    }

    let mut positions = Vec::with_capacity(vertex_count);
    for i in 0..vertex_count {
        let mut position = [0.0f32; 3];
        for (axis, slot) in position.iter_mut().enumerate() {
            let value = read_f32(&bytes, positions_start + (i * 3 + axis) * 4);
            if !value.is_finite() {
                return Err(format!("{}: non-finite position", path.display()));
            }
            *slot = value;
        }
        positions.push(position);
    }
    for i in 0..index_count {
        if read_u32(&bytes, indices_start + i * 4) as usize != i {
            return Err(format!(
                "{}: expected the unwelded identity index array",
                path.display()
            ));
        }
    }
    let mut colors = Vec::with_capacity(triangle_count);
    for triangle in 0..triangle_count {
        let offset = colors_start + triangle * 4;
        colors.push([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]]);
    }

    Ok(Mesh {
        positions,
        colors,
        triangle_count,
    })
}

// ---------------------------------------------------------------------------
// Fixture metadata
// ---------------------------------------------------------------------------

fn vec3(node: &json::Json, name: &str) -> Result<[f32; 3], String> {
    let array = node
        .as_array()
        .ok_or_else(|| format!("{name}: expected an array"))?;
    if array.len() != 3 {
        return Err(format!("{name}: expected three values"));
    }
    let mut out = [0.0f32; 3];
    for (i, item) in array.iter().enumerate() {
        out[i] = item
            .as_f32()
            .ok_or_else(|| format!("{name}[{i}]: expected a number"))?;
    }
    Ok(out)
}

fn load_fixture(repo: &Path, model: &str) -> Result<Fixture, String> {
    let dir = repo.join("fixtures").join(format!("{model}-spin"));
    let stem = match model {
        "gem" => "gem_spin",
        "npu" => "npu_spin",
        "human" => "human_spin",
        "buddha" => "buddha_spin",
        other => return Err(format!("unknown model `{other}`")),
    };
    let json_path = dir.join(format!("{stem}.json"));
    let text = fs::read_to_string(&json_path)
        .map_err(|error| format!("read {}: {error}", json_path.display()))?;
    let root = json::parse(&text).map_err(|error| format!("{}: {error}", json_path.display()))?;

    let camera_node = root
        .get("camera")
        .ok_or_else(|| format!("{}: missing camera", json_path.display()))?;
    if let Some(projection) = camera_node.get("projection").and_then(json::Json::as_str) {
        if projection != "orthographic" {
            return Err(format!("{model}: unsupported projection `{projection}`"));
        }
    }
    let camera = Camera {
        eye: vec3(
            camera_node
                .get("position")
                .ok_or_else(|| format!("{model}: missing camera.position"))?,
            "camera.position",
        )?,
        target: vec3(
            camera_node
                .get("target")
                .ok_or_else(|| format!("{model}: missing camera.target"))?,
            "camera.target",
        )?,
        up: vec3(
            camera_node
                .get("up")
                .ok_or_else(|| format!("{model}: missing camera.up"))?,
            "camera.up",
        )?,
        ortho_height: camera_node
            .get("ortho_height")
            .and_then(json::Json::as_f32)
            .ok_or_else(|| format!("{model}: missing camera.ortho_height"))?,
    };

    let frame_node = root
        .get("frame")
        .ok_or_else(|| format!("{model}: missing frame"))?;
    let width = frame_node
        .get("width")
        .and_then(json::Json::as_u32)
        .ok_or_else(|| format!("{model}: missing frame.width"))?;
    let height = frame_node
        .get("height")
        .and_then(json::Json::as_u32)
        .ok_or_else(|| format!("{model}: missing frame.height"))?;
    let background = frame_node
        .get("background")
        .and_then(json::Json::as_array)
        .map(|channels| {
            let mut out = DEFAULT_BACKGROUND;
            for (i, channel) in channels.iter().take(4).enumerate() {
                out[i] = channel.as_u32().unwrap_or(0) as u8;
            }
            out
        })
        .unwrap_or(DEFAULT_BACKGROUND);

    let animation = root
        .get("animation")
        .ok_or_else(|| format!("{model}: missing animation"))?;
    let frames = animation
        .get("frames")
        .and_then(json::Json::as_u32)
        .ok_or_else(|| format!("{model}: missing animation.frames"))?;
    let axis = animation
        .get("spin_axis")
        .map(|node| vec3(node, "animation.spin_axis"))
        .transpose()?
        .unwrap_or([0.0, 1.0, 0.0]);
    if axis != [0.0, 1.0, 0.0] {
        return Err(format!("{model}: only +Y spin is implemented, got {axis:?}"));
    }

    let frames_node = root
        .get("frames")
        .and_then(json::Json::as_array)
        .ok_or_else(|| format!("{model}: missing frames"))?;
    let mut hashes = Vec::with_capacity(frames_node.len());
    for (i, entry) in frames_node.iter().enumerate() {
        let hash = entry
            .get("raw_sha256")
            .and_then(json::Json::as_str)
            .ok_or_else(|| format!("{model}: frames[{i}].raw_sha256 missing"))?;
        hashes.push(hash.to_string());
    }
    if hashes.len() != frames as usize {
        return Err(format!(
            "{model}: animation.frames={frames} but {} hashes pinned",
            hashes.len()
        ));
    }
    let sequence_hash = root
        .get("sequence_rgba_sha256")
        .and_then(json::Json::as_str)
        .map(str::to_string);

    let bin_path = dir.join(format!("{stem}.bin"));
    let mesh = load_mesh(&bin_path)?;

    Ok(Fixture {
        model: model.to_string(),
        width,
        height,
        frames,
        background,
        camera,
        hashes,
        sequence_hash,
        mesh,
    })
}

// ---------------------------------------------------------------------------
// Renderer math (documented pipeline order)
// ---------------------------------------------------------------------------

fn mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for column in 0..4 {
        for row in 0..4 {
            let mut sum = 0.0f32;
            for k in 0..4 {
                sum += a[k * 4 + row] * b[column * 4 + k];
            }
            out[column * 4 + row] = sum;
        }
    }
    out
}

fn mul4(matrix: &[f32; 16], value: [f32; 4]) -> [f32; 4] {
    let mut out = [0.0f32; 4];
    for row in 0..4 {
        out[row] = matrix[row] * value[0]
            + matrix[4 + row] * value[1]
            + matrix[8 + row] * value[2]
            + matrix[12 + row] * value[3];
    }
    out
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / length, v[1] / length, v[2] / length]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn look_at(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> [f32; 16] {
    let forward = normalize([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
    let side = normalize(cross(forward, up));
    let up = cross(side, forward);
    [
        side[0],
        up[0],
        -forward[0],
        0.0,
        side[1],
        up[1],
        -forward[1],
        0.0,
        side[2],
        up[2],
        -forward[2],
        0.0,
        -dot(side, eye),
        -dot(up, eye),
        dot(forward, eye),
        1.0,
    ]
}

fn projection(ortho_height: f32, width: u32, height: u32) -> [f32; 16] {
    let half_height = ortho_height * 0.5;
    let aspect = width as f32 / height as f32;
    let half_width = half_height * aspect;
    let x = 1.0 / half_width;
    let y = -1.0 / half_height;
    let z = -2.0 / (FAR - NEAR);
    [
        x,
        0.0,
        0.0,
        0.0,
        0.0,
        y,
        0.0,
        0.0,
        0.0,
        0.0,
        z,
        0.0,
        0.0,
        0.0,
        -(FAR + NEAR) / (FAR - NEAR),
        1.0,
    ]
}

fn rotation_y(angle: f64) -> [f32; 16] {
    let cos = angle.cos() as f32;
    let sin = angle.sin() as f32;
    [
        cos, 0.0, -sin, 0.0, 0.0, 1.0, 0.0, 0.0, sin, 0.0, cos, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn frame_angle(frame: u32, frames: u32) -> f64 {
    TAU * frame as f64 / frames as f64
}

fn edge(ax: f32, ay: f32, bx: f32, by: f32, px: f32, py: f32) -> f32 {
    (bx - ax) * (py - ay) - (by - ay) * (px - ax)
}

fn is_top_left(ax: f32, ay: f32, bx: f32, by: f32) -> bool {
    let dx = bx - ax;
    let dy = by - ay;
    dy < 0.0 || (dy == 0.0 && dx > 0.0)
}

/// `floor_f32`/`floor_i32` from the pipeline: truncate toward zero, then step
/// down when that overshot (i.e. plain floor).
fn floor_i32(value: f32) -> i32 {
    if !value.is_finite() {
        return value as i32;
    }
    let truncated = value as i64 as f32;
    if truncated > value {
        (truncated - 1.0) as i32
    } else {
        truncated as i32
    }
}

fn to_u8(value: f32) -> u8 {
    let scaled = value.clamp(0.0, 1.0) * 255.0 + 0.5;
    scaled as u8
}

#[derive(Clone, Copy)]
struct VertexOut {
    x: f32,
    y: f32,
    z: f32,
    color: [f32; 4],
}

fn interpolate(a: [f32; 4], b: [f32; 4], c: [f32; 4], wa: f32, wb: f32, wc: f32) -> [f32; 4] {
    [
        a[0] * wa + b[0] * wb + c[0] * wc,
        a[1] * wa + b[1] * wb + c[1] * wc,
        a[2] * wa + b[2] * wb + c[2] * wc,
        a[3] * wa + b[3] * wb + c[3] * wc,
    ]
}

fn encode(color: [f32; 4]) -> [u8; 4] {
    [
        to_u8(color[0]),
        to_u8(color[1]),
        to_u8(color[2]),
        to_u8(color[3]),
    ]
}

fn render_frame(fixture: &Fixture, view_projection: &[f32; 16], frame: u32) -> Vec<u8> {
    let width = fixture.width as usize;
    let height = fixture.height as usize;
    let mut pixels = vec![0u8; width * height * 4];
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&fixture.background);
    }
    let mut depth = vec![1.0f32; width * height];

    let mvp = mul(view_projection, &rotation_y(frame_angle(frame, fixture.frames)));

    for triangle in 0..fixture.mesh.triangle_count {
        let mut vertices = [VertexOut {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            color: [0.0; 4],
        }; 3];
        for (corner, vertex) in vertices.iter_mut().enumerate() {
            let position = fixture.mesh.positions[triangle * 3 + corner];
            let byte = fixture.mesh.colors[triangle];
            let color = [
                byte[0] as f32 / 255.0,
                byte[1] as f32 / 255.0,
                byte[2] as f32 / 255.0,
                byte[3] as f32 / 255.0,
            ];
            let clip = mul4(&mvp, [position[0], position[1], position[2], 1.0]);
            if clip[3] == 0.0 || !clip[3].is_finite() {
                continue;
            }
            let inv_w = 1.0 / clip[3];
            let ndc_x = clip[0] * inv_w;
            let ndc_y = clip[1] * inv_w;
            let ndc_z = clip[2] * inv_w;
            *vertex = VertexOut {
                x: (ndc_x * 0.5 + 0.5) * width as f32,
                y: (ndc_y * 0.5 + 0.5) * height as f32,
                z: ndc_z * 0.5 + 0.5,
                color,
            };
        }

        let mut area = edge(
            vertices[0].x,
            vertices[0].y,
            vertices[1].x,
            vertices[1].y,
            vertices[2].x,
            vertices[2].y,
        );
        if area == 0.0 || !area.is_finite() {
            continue;
        }
        if area < 0.0 {
            vertices.swap(1, 2);
            area = -area;
        }

        let min_x = vertices[0]
            .x
            .min(vertices[1].x)
            .min(vertices[2].x);
        let max_x = vertices[0]
            .x
            .max(vertices[1].x)
            .max(vertices[2].x);
        let min_y = vertices[0]
            .y
            .min(vertices[1].y)
            .min(vertices[2].y);
        let max_y = vertices[0]
            .y
            .max(vertices[1].y)
            .max(vertices[2].y);
        let x_start = floor_i32(min_x).max(0);
        let x_end = floor_i32(max_x).min(width as i32 - 1);
        let y_start = floor_i32(min_y).max(0);
        let y_end = floor_i32(max_y).min(height as i32 - 1);
        if x_start > x_end || y_start > y_end {
            continue;
        }

        for y in y_start..=y_end {
            let py = y as f32 + 0.5;
            for x in x_start..=x_end {
                let px = x as f32 + 0.5;
                let w0 = edge(
                    vertices[1].x,
                    vertices[1].y,
                    vertices[2].x,
                    vertices[2].y,
                    px,
                    py,
                );
                let w1 = edge(
                    vertices[2].x,
                    vertices[2].y,
                    vertices[0].x,
                    vertices[0].y,
                    px,
                    py,
                );
                let w2 = edge(
                    vertices[0].x,
                    vertices[0].y,
                    vertices[1].x,
                    vertices[1].y,
                    px,
                    py,
                );
                // Epsilon-biased top-left rule. For a shared edge exactly one
                // direction is top-left, so a narrow band around the edge is
                // covered by exactly one triangle.
                let eps0 = 1e-4
                    + 1e-3
                        * ((vertices[1].x - vertices[2].x).abs()
                            + (vertices[1].y - vertices[2].y).abs());
                let eps1 = 1e-4
                    + 1e-3
                        * ((vertices[2].x - vertices[0].x).abs()
                            + (vertices[2].y - vertices[0].y).abs());
                let eps2 = 1e-4
                    + 1e-3
                        * ((vertices[0].x - vertices[1].x).abs()
                            + (vertices[0].y - vertices[1].y).abs());
                let inside0 = if is_top_left(
                    vertices[1].x,
                    vertices[1].y,
                    vertices[2].x,
                    vertices[2].y,
                ) {
                    w0 >= -eps0
                } else {
                    w0 > eps0
                };
                let inside1 = if is_top_left(
                    vertices[2].x,
                    vertices[2].y,
                    vertices[0].x,
                    vertices[0].y,
                ) {
                    w1 >= -eps1
                } else {
                    w1 > eps1
                };
                let inside2 = if is_top_left(
                    vertices[0].x,
                    vertices[0].y,
                    vertices[1].x,
                    vertices[1].y,
                ) {
                    w2 >= -eps2
                } else {
                    w2 > eps2
                };
                if !(inside0 && inside1 && inside2) {
                    continue;
                }
                let b0 = w0 / area;
                let b1 = w1 / area;
                let b2 = w2 / area;
                let fractional_depth =
                    b0 * vertices[0].z + b1 * vertices[1].z + b2 * vertices[2].z;
                let source = interpolate(
                    vertices[0].color,
                    vertices[1].color,
                    vertices[2].color,
                    b0,
                    b1,
                    b2,
                );

                let index = y as usize * width + x as usize;
                let depth_pass = fractional_depth < depth[index];
                if !depth_pass {
                    continue;
                }
                depth[index] = fractional_depth;
                let encoded = encode(source);
                pixels[index * 4..index * 4 + 4].copy_from_slice(&encoded);
            }
        }
    }

    pixels
}

// ---------------------------------------------------------------------------
// Diagnostics and reporting
// ---------------------------------------------------------------------------

fn write_ppm(path: &Path, width: u32, height: u32, pixels: &[u8]) -> Result<(), String> {
    let mut ppm = Vec::with_capacity(15 + width as usize * height as usize * 3);
    ppm.extend_from_slice(format!("P6\n{width} {height}\n255\n").as_bytes());
    for pixel in pixels.as_chunks::<4>().0 {
        ppm.extend_from_slice(&pixel[..3]);
    }
    fs::write(path, ppm).map_err(|error| format!("write {}: {error}", path.display()))
}

fn write_rgba(path: &Path, pixels: &[u8]) -> Result<(), String> {
    fs::write(path, pixels).map_err(|error| format!("write {}: {error}", path.display()))
}

struct Options {
    repo: PathBuf,
    model: String,
    frame: Option<u32>,
    check: bool,
    out: Option<PathBuf>,
    report: Option<PathBuf>,
}

fn parse_args() -> Result<Options, String> {
    let default_repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut options = Options {
        repo: default_repo,
        model: "gem".to_string(),
        frame: Some(0),
        check: false,
        out: None,
        report: None,
    };
    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--repo" => {
                i += 1;
                options.repo = PathBuf::from(args.get(i).ok_or("--repo needs a path")?);
            }
            "--model" => {
                i += 1;
                options.model = args.get(i).ok_or("--model needs a name")?.clone();
            }
            "--frame" => {
                i += 1;
                let value = args.get(i).ok_or("--frame needs a number or `all`")?;
                options.frame = if value == "all" {
                    None
                } else {
                    Some(
                        value
                            .parse()
                            .map_err(|_| format!("--frame: bad number `{value}`"))?,
                    )
                };
            }
            "--check" => options.check = true,
            "--out" => {
                i += 1;
                options.out = Some(PathBuf::from(args.get(i).ok_or("--out needs a path")?));
            }
            "--report" => {
                i += 1;
                options.report = Some(PathBuf::from(args.get(i).ok_or("--report needs a path")?));
            }
            "--help" | "-h" => {
                println!(
                    "usage: spin-oracle [--model gem|npu|human|buddha|all] \
                     [--frame N|all] [--check] [--out DIR] [--report PATH] [--repo PATH]\n\
                     \n\
                     Without --check, renders the selected frames and prints hashes.\n\
                     --check exits nonzero on any pinned-hash mismatch and writes a JSON report."
                );
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument `{other}`; try --help")),
        }
        i += 1;
    }
    if options.model != "all" && !MODELS.contains(&options.model.as_str()) {
        return Err(format!(
            "--model: expected one of gem, npu, human, buddha, all (got `{}`)",
            options.model
        ));
    }
    Ok(options)
}

fn main() {
    if let Err(error) = run() {
        eprintln!("spin-oracle: {error}");
        std::process::exit(2);
    }
}

fn run() -> Result<(), String> {
    let options = parse_args()?;
    let models: Vec<&str> = if options.model == "all" {
        MODELS.to_vec()
    } else {
        vec![options.model.as_str()]
    };

    let mut report_models = Vec::new();
    let mut failed = false;

    for model in models {
        let fixture = load_fixture(&options.repo, model)?;
        let view_projection = mul(
            &projection(
                fixture.camera.ortho_height,
                fixture.width,
                fixture.height,
            ),
            &look_at(fixture.camera.eye, fixture.camera.target, fixture.camera.up),
        );
        let frames: Vec<u32> = match options.frame {
            Some(frame) => {
                if frame >= fixture.frames {
                    return Err(format!(
                        "{model}: frame {frame} out of range (0..{})",
                        fixture.frames
                    ));
                }
                vec![frame]
            }
            None => (0..fixture.frames).collect(),
        };

        let mut frame_reports = Vec::new();
        let mut sequence_digest = Vec::new();
        for frame in frames {
            let pixels = render_frame(&fixture, &view_projection, frame);
            let digest = sha256::hex(&sha256::hash(&pixels));
            sequence_digest.extend_from_slice(&pixels);
            let expected = fixture.hashes[frame as usize].as_str();
            let matched = digest == expected;
            if options.check && !matched {
                failed = true;
            }
            if let Some(out) = &options.out {
                fs::create_dir_all(out)
                    .map_err(|error| format!("create {}: {error}", out.display()))?;
                let base = out.join(format!("{model}_frame_{frame:02}"));
                write_rgba(&base.with_extension("rgba"), &pixels)?;
                write_ppm(
                    &base.with_extension("ppm"),
                    fixture.width,
                    fixture.height,
                    &pixels,
                )?;
            }
            println!(
                "{model} frame {frame:02} {} {}",
                if matched { "PASS" } else { "FAIL" },
                if matched {
                    digest.clone()
                } else {
                    format!("{digest} (pinned {expected})")
                }
            );
            frame_reports.push(format!(
                "    {{\"frame\": {frame}, \"matched\": {matched}, \"sha256\": \"{digest}\", \"pinned\": \"{expected}\"}}"
            ));
        }
        let sequence = sha256::hex(&sha256::hash(&sequence_digest));
        let sequence_matched = fixture
            .sequence_hash
            .as_deref()
            .map(|expected| expected == sequence);
        if options.frame.is_none() {
            println!(
                "{model} sequence {sequence} {}",
                match sequence_matched {
                    Some(true) => "PASS",
                    Some(false) => "FAIL",
                    None => "(not pinned)",
                }
            );
            if options.check && sequence_matched == Some(false) {
                failed = true;
            }
        }
        report_models.push(format!(
            "  {{\"model\": \"{}\", \"triangles\": {}, \"width\": {}, \"height\": {}, \"sequence_sha256\": \"{}\", \"sequence_matched\": {}, \"frames\": [\n{}\n  ]}}",
            fixture.model,
            fixture.mesh.triangle_count,
            fixture.width,
            fixture.height,
            sequence,
            match sequence_matched {
                Some(value) => value.to_string(),
                None => "null".to_string(),
            },
            frame_reports.join(",\n")
        ));
    }

    if let Some(path) = &options.report {
        let body = format!(
            "{{\n \"oracle\": \"spin-oracle\",\n \"check\": {},\n \"pass\": {},\n \"models\": [\n{}\n ]\n}}\n",
            options.check,
            !failed,
            report_models.join(",\n")
        );
        fs::write(path, body).map_err(|error| format!("write {}: {error}", path.display()))?;
    }

    if failed {
        return Err("one or more pinned hashes did not match".to_string());
    }
    Ok(())
}
