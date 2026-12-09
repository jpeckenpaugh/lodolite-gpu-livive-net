//! E0: generic native renderer for `LGSP` model-spin fixtures.
//!
//! Loads a compact `LGSP` v1 triangle soup, builds the same GLSL program used by
//! `gem_spin.rs`, and renders a Y-axis spin using the camera, resolution,
//! background and frame count supplied on the command line. The gem fixture is
//! the default, so an invocation without camera options reproduces the Gem Spin
//! contract exactly.
//!
//! Raw frames are written as tightly packed RGBA (and PPM) into `--out`; the
//! Python companion (`tools/model_spin_frames.py`) converts them to lossless PNG
//! and owns the SHA-256 manifest. Nothing is written into the repository unless
//! `--out` points there.
//!
//! Matrix layout is column-major, matching `uniform_mat4` and the GLSL
//! interpreter: `m[0]..m[3]` is column 0, and `mat4 * vec4` computes
//! `m[0]*v.x + m[4]*v.y + m[8]*v.z + m[12]*v.w` for the first row.
//!
//! Usage:
//!   cargo run -p lodolite-gles --example model_spin -- \
//!     --bin fixtures/gem-spin/gem_spin.bin --out /tmp/model-spin/raw
//!   cargo run -p lodolite-gles --example model_spin -- --self-test
//!
//! Options:
//!   --bin PATH                 input LGSP file (default: gem fixture)
//!   --out DIR                  raw RGBA/PPM output directory
//!   --camera-pos x,y,z         camera eye (default: gem camera)
//!   --camera-target x,y,z      look-at target (default: 0,0,0)
//!   --up x,y,z                 camera up vector (default: 0,1,0)
//!   --ortho-height H           full world-space view height (default: 2.25)
//!   --background r,g,b,a       opaque clear colour (default: 8,10,18,255)
//!   --frames N                 number of frames in the loop (default: 50)
//!   --width N / --height N     framebuffer size (default: 320x320)
//!   --self-test                snapshot/restore check at the loop midpoint
//!   --help
//!
//! No wall-clock time is read here. Host timing belongs outside the
//! deterministic frame loop and is recorded by the Python tool.

use lodolite_gles::*;
use std::env;
use std::f64::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};

const DEFAULT_WIDTH: u32 = 320;
const DEFAULT_HEIGHT: u32 = 320;
const DEFAULT_FRAMES: u32 = 50;
const DEFAULT_OUT: &str = "/tmp/model-spin/raw";
const DEFAULT_BIN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/gem-spin/gem_spin.bin"
);

/// Camera contract from `gem_spin.json`.
const DEFAULT_EYE: [f32; 3] = [2.581687, 1.124755, 4.131563];
const DEFAULT_TARGET: [f32; 3] = [0.0, 0.0, 0.0];
const DEFAULT_UP: [f32; 3] = [0.0, 1.0, 0.0];
const DEFAULT_ORTHO_HEIGHT: f32 = 2.25;
const DEFAULT_BACKGROUND: [u8; 4] = [8, 10, 18, 255];
const NEAR: f32 = 0.1;
const FAR: f32 = 100.0;

const VERTEX_SOURCE: &str = r#"#version 300 es
in vec4 a_pos;
in vec4 a_color;
out vec4 v_color;
uniform mat4 u_mvp;
void main() {
    gl_Position = u_mvp * a_pos;
    v_color = a_color;
}
"#;

const FRAGMENT_SOURCE: &str = r#"#version 300 es
precision mediump float;
in vec4 v_color;
out vec4 o_color;
void main() {
    o_color = v_color;
}
"#;

/// Validated contents of an `LGSP` v1 file, already expanded into an unwelded
/// triangle soup with one constant RGBA colour per triangle.
struct Mesh {
    vertices: Vec<f32>, // x y z w, interleaved with colour
    vertex_count: u32,
    triangle_count: u32,
    bounds: [f32; 6],
}

#[derive(Clone, Copy)]
struct Camera {
    eye: [f32; 3],
    target: [f32; 3],
    up: [f32; 3],
    ortho_height: f32,
}

struct Config {
    bin: PathBuf,
    out: PathBuf,
    width: u32,
    height: u32,
    frames: u32,
    camera: Camera,
    background: [u8; 4],
    self_test: bool,
}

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

/// Parse and validate the `LGSP` v1 layout documented in
/// `fixtures/gem-spin/README.md`. All integers and floats are little-endian.
fn load_mesh(path: &Path) -> Mesh {
    let bytes = fs::read(path).unwrap_or_else(|error| {
        panic!("cannot read {}: {error}", path.display());
    });
    assert!(
        bytes.len() >= 40,
        "LGSP: file shorter than the 40-byte header"
    );
    assert_eq!(&bytes[0..4], b"LGSP", "LGSP: bad magic");
    let version = read_u32(&bytes, 4);
    assert_eq!(version, 1, "LGSP: unsupported version {version}");
    let vertex_count = read_u32(&bytes, 8);
    let index_count = read_u32(&bytes, 12);
    let mut bounds = [0.0f32; 6];
    for (i, bound) in bounds.iter_mut().enumerate() {
        *bound = read_f32(&bytes, 16 + i * 4);
    }

    assert_eq!(
        index_count % 3,
        0,
        "LGSP: index count {index_count} is not a multiple of 3"
    );
    let triangle_count = index_count / 3;
    assert_eq!(
        vertex_count, index_count,
        "LGSP: expected an unwelded soup (vertex_count == index_count)"
    );
    assert!(triangle_count > 0, "LGSP: empty mesh");

    let positions_start = 40usize;
    let positions_len = vertex_count as usize * 3 * 4;
    let indices_start = positions_start + positions_len;
    let indices_len = index_count as usize * 4;
    let colors_start = indices_start + indices_len;
    let colors_len = triangle_count as usize * 4;
    let expected_len = colors_start + colors_len;
    assert_eq!(
        bytes.len(),
        expected_len,
        "LGSP: file length does not match the header"
    );

    let mut positions = Vec::with_capacity(vertex_count as usize * 3);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for i in 0..vertex_count as usize {
        for axis in 0..3 {
            let value = read_f32(&bytes, positions_start + (i * 3 + axis) * 4);
            assert!(value.is_finite(), "LGSP: non-finite position");
            min[axis] = min[axis].min(value);
            max[axis] = max[axis].max(value);
            positions.push(value);
        }
    }
    let computed_bounds = [min[0], min[1], min[2], max[0], max[1], max[2]];
    for axis in 0..6 {
        assert!(
            (computed_bounds[axis] - bounds[axis]).abs() <= 1.0e-6,
            "LGSP: header bounds do not match the position array (axis {axis})"
        );
    }

    let mut indices = Vec::with_capacity(index_count as usize);
    for i in 0..index_count as usize {
        let index = read_u32(&bytes, indices_start + i * 4);
        assert!(index < vertex_count, "LGSP: index {index} out of range");
        assert_eq!(
            index, i as u32,
            "LGSP: expected the unwelded identity index array"
        );
        indices.push(index as usize);
    }

    let mut vertices = Vec::with_capacity(vertex_count as usize * 8);
    for triangle in 0..triangle_count as usize {
        let color_offset = colors_start + triangle * 4;
        let color = [
            bytes[color_offset] as f32 / 255.0,
            bytes[color_offset + 1] as f32 / 255.0,
            bytes[color_offset + 2] as f32 / 255.0,
            bytes[color_offset + 3] as f32 / 255.0,
        ];
        for corner in 0..3 {
            let vertex = indices[triangle * 3 + corner];
            vertices.extend_from_slice(&positions[vertex * 3..vertex * 3 + 3]);
            vertices.push(1.0);
            vertices.extend_from_slice(&color);
        }
    }

    assert_eq!(
        vertices.len(),
        vertex_count as usize * 8,
        "LGSP: expanded vertex count mismatch"
    );

    Mesh {
        vertices,
        vertex_count,
        triangle_count,
        bounds: computed_bounds,
    }
}

fn color_bytes(color: [u8; 4]) -> [f32; 4] {
    [
        color[0] as f32 / 255.0,
        color[1] as f32 / 255.0,
        color[2] as f32 / 255.0,
        color[3] as f32 / 255.0,
    ]
}

/// Column-major 4x4 multiply: `out = a * b`.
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

/// Right-handed look-at view matrix, matching `gem_spin.rs`.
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

/// Orthographic projection for a `width` x `height` viewport. `ortho_height` is
/// the full world-space view height; the width follows the viewport aspect. Y is
/// negated because the framebuffer has a top-left origin; standard ortho z keeps
/// the near side at a smaller depth, ready for `Compare::Less` against a cleared
/// depth of 1.0.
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

/// Column-major right-handed rotation about +Y.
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

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

struct Scene {
    ctx: Context,
    program: ProgramId,
    vao: VaoId,
    view_projection: [f32; 16],
    width: u32,
    height: u32,
    frames: u32,
    background: [u8; 4],
    draw_count: u32,
}

impl Scene {
    fn new(mesh: &Mesh, config: &Config) -> Self {
        let width = config.width;
        let height = config.height;
        let mut ctx = Context::new(width, height).expect("context");
        ctx.set_viewport(0, 0, width, height).expect("viewport");
        ctx.set_blend(false);
        ctx.set_stencil_test(false);
        ctx.set_scissor_test(false);
        ctx.set_depth_test(true);
        ctx.depth_func(Compare::Less);
        ctx.depth_write(true);

        let mut bytes = Vec::with_capacity(mesh.vertices.len() * 4);
        for value in &mesh.vertices {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let buffer = ctx.create_buffer();
        ctx.buffer_data(buffer, &bytes, Usage::Static)
            .expect("upload mesh");
        let vao = ctx.create_vao();
        ctx.vertex_attrib(vao, 0, buffer, 4, 32, 0, 0)
            .expect("position attribute");
        ctx.vertex_attrib(vao, 3, buffer, 4, 32, 16, 0)
            .expect("colour attribute");

        let program = ctx
            .create_program_from_source(VERTEX_SOURCE, FRAGMENT_SOURCE)
            .expect("compile model program");

        let view_projection = mul(
            &projection(config.camera.ortho_height, width, height),
            &look_at(config.camera.eye, config.camera.target, config.camera.up),
        );
        Scene {
            ctx,
            program,
            vao,
            view_projection,
            width,
            height,
            frames: config.frames,
            background: config.background,
            draw_count: mesh.vertex_count,
        }
    }

    fn render(&mut self, frame: u32) -> Vec<u8> {
        self.ctx
            .clear(ClearMask::ALL, color_bytes(self.background), 1.0, 0)
            .expect("clear");
        self.ctx.use_program(self.program).expect("use program");
        let mvp = mul(
            &self.view_projection,
            &rotation_y(frame_angle(frame, self.frames)),
        );
        self.ctx.set_uniform_mat4("u_mvp", &mvp).expect("u_mvp");
        self.ctx.bind_vao(self.vao).expect("bind vao");
        self.ctx
            .draw_arrays(Mode::Triangles, 0, self.draw_count)
            .expect("draw mesh");
        let mut pixels = vec![0u8; (self.width * self.height * 4) as usize];
        self.ctx
            .read_pixels(0, 0, self.width, self.height, &mut pixels)
            .expect("read pixels");
        pixels
    }
}

fn write_frame(out_dir: &Path, frame: u32, pixels: &[u8], width: u32, height: u32) {
    let base = out_dir.join(format!("frame_{frame:02}"));
    let rgba_path = base.with_extension("rgba");
    fs::write(&rgba_path, pixels).unwrap_or_else(|error| {
        panic!("cannot write {}: {error}", rgba_path.display());
    });

    let mut ppm = Vec::with_capacity(15 + (width * height * 3) as usize);
    ppm.extend_from_slice(format!("P6\n{width} {height}\n255\n").as_bytes());
    for pixel in pixels.as_chunks::<4>().0 {
        ppm.extend_from_slice(&pixel[..3]);
    }
    let ppm_path = base.with_extension("ppm");
    fs::write(&ppm_path, ppm).unwrap_or_else(|error| {
        panic!("cannot write {}: {error}", ppm_path.display());
    });
}

fn sequence_hash(hashes: &[u64]) -> String {
    let mut bytes = Vec::with_capacity(hashes.len() * 8);
    for hash in hashes {
        bytes.extend_from_slice(&hash.to_le_bytes());
    }
    format!("{:016x}", fnv1a64(&bytes))
}

/// Render the midpoint frame, snapshot, render the next frame, restore, render
/// the next frame again and require byte-identical output. Also requires the two
/// frames to differ.
fn self_test(mesh: &Mesh, config: &Config) -> Result<(), String> {
    let midpoint = config.frames / 2;
    let next = midpoint + 1;
    let mut scene = Scene::new(mesh, config);
    for frame in 0..=midpoint {
        scene.render(frame);
    }
    let first = scene.render(midpoint);
    let first_hash = fnv1a64(&first);

    let snapshot = scene.ctx.snapshot();
    let next_first = scene.render(next);
    let next_hash = fnv1a64(&next_first);

    scene
        .ctx
        .restore(&snapshot)
        .map_err(|error| format!("restore snapshot: {error}"))?;
    let restored = scene.render(midpoint);
    if fnv1a64(&restored) != first_hash {
        return Err(format!(
            "restored state does not reproduce frame {midpoint}"
        ));
    }
    let next_second = scene.render(next);
    if next_first != next_second {
        return Err(format!("restored state does not reproduce frame {next}"));
    }
    if first_hash == next_hash {
        return Err(format!("frames {midpoint} and {next} are identical"));
    }

    println!(
        "self-test PASS frame{midpoint} {first_hash:016x} frame{next} {next_hash:016x} restored-identical"
    );
    Ok(())
}

fn parse_f32(value: &str, name: &str) -> f32 {
    let parsed: f32 = value.parse().unwrap_or_else(|_| {
        panic!("{name}: cannot parse `{value}` as a number");
    });
    assert!(parsed.is_finite(), "{name}: value must be finite");
    parsed
}

fn parse_vec3(value: &str, name: &str) -> [f32; 3] {
    let parts: Vec<&str> = value.split(',').collect();
    assert_eq!(
        parts.len(),
        3,
        "{name}: expected three comma-separated values"
    );
    [
        parse_f32(parts[0].trim(), name),
        parse_f32(parts[1].trim(), name),
        parse_f32(parts[2].trim(), name),
    ]
}

fn parse_background(value: &str) -> [u8; 4] {
    let parts: Vec<&str> = value.split(',').collect();
    assert_eq!(
        parts.len(),
        4,
        "--background: expected four comma-separated bytes"
    );
    let mut color = [0u8; 4];
    for (i, part) in parts.iter().enumerate() {
        color[i] = part.trim().parse().unwrap_or_else(|_| {
            panic!("--background: cannot parse `{}` as a byte", part.trim());
        });
    }
    color
}

fn parse_u32(value: &str, name: &str) -> u32 {
    value
        .parse()
        .unwrap_or_else(|_| panic!("{name}: cannot parse `{value}` as an integer"))
}

fn usage() -> String {
    "usage: model_spin [--bin PATH] [--out DIR] \\
     [--camera-pos x,y,z] [--camera-target x,y,z] [--up x,y,z] \\
     [--ortho-height H] [--background r,g,b,a] [--frames N] \\
     [--width N] [--height N] [--self-test]"
        .to_string()
}

fn parse_args() -> Config {
    let mut config = Config {
        bin: PathBuf::from(DEFAULT_BIN),
        out: PathBuf::from(DEFAULT_OUT),
        width: DEFAULT_WIDTH,
        height: DEFAULT_HEIGHT,
        frames: DEFAULT_FRAMES,
        camera: Camera {
            eye: DEFAULT_EYE,
            target: DEFAULT_TARGET,
            up: DEFAULT_UP,
            ortho_height: DEFAULT_ORTHO_HEIGHT,
        },
        background: DEFAULT_BACKGROUND,
        self_test: false,
    };
    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--bin" => {
                i += 1;
                config.bin = PathBuf::from(args.get(i).expect("--bin needs a path"));
            }
            "--out" => {
                i += 1;
                config.out = PathBuf::from(args.get(i).expect("--out needs a path"));
            }
            "--camera-pos" => {
                i += 1;
                config.camera.eye = parse_vec3(
                    args.get(i).expect("--camera-pos needs x,y,z"),
                    "--camera-pos",
                );
            }
            "--camera-target" => {
                i += 1;
                config.camera.target = parse_vec3(
                    args.get(i).expect("--camera-target needs x,y,z"),
                    "--camera-target",
                );
            }
            "--up" => {
                i += 1;
                config.camera.up = parse_vec3(args.get(i).expect("--up needs x,y,z"), "--up");
            }
            "--ortho-height" => {
                i += 1;
                config.camera.ortho_height = parse_f32(
                    args.get(i).expect("--ortho-height needs a value"),
                    "--ortho-height",
                );
            }
            "--background" => {
                i += 1;
                config.background =
                    parse_background(args.get(i).expect("--background needs r,g,b,a"));
            }
            "--frames" => {
                i += 1;
                config.frames = parse_u32(args.get(i).expect("--frames needs a count"), "--frames");
            }
            "--width" => {
                i += 1;
                config.width = parse_u32(args.get(i).expect("--width needs a value"), "--width");
            }
            "--height" => {
                i += 1;
                config.height = parse_u32(args.get(i).expect("--height needs a value"), "--height");
            }
            "--self-test" => config.self_test = true,
            "--help" | "-h" => {
                println!("{}", usage());
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown argument {other}; try --help");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    assert!(config.width > 0, "--width must be positive");
    assert!(config.height > 0, "--height must be positive");
    assert!(config.frames > 0, "--frames must be positive");
    assert!(
        config.camera.ortho_height > 0.0,
        "--ortho-height must be positive"
    );
    let up_length = dot(config.camera.up, config.camera.up);
    assert!(up_length > 0.0, "--up must be non-zero");
    let eye = config.camera.eye;
    let target = config.camera.target;
    assert!(
        eye != target,
        "--camera-pos and --camera-target must differ"
    );
    assert!(
        config.frames >= 2 || !config.self_test,
        "--self-test needs at least two frames"
    );
    config
}

fn main() {
    let config = parse_args();
    let mesh = load_mesh(&config.bin);
    println!(
        "LGSP {} triangles={} vertices={} bounds=[{:.4},{:.4},{:.4}]..[{:.4},{:.4},{:.4}]",
        config.bin.display(),
        mesh.triangle_count,
        mesh.vertex_count,
        mesh.bounds[0],
        mesh.bounds[1],
        mesh.bounds[2],
        mesh.bounds[3],
        mesh.bounds[4],
        mesh.bounds[5]
    );

    if config.self_test {
        match self_test(&mesh, &config) {
            Ok(()) => return,
            Err(message) => {
                eprintln!("self-test FAIL: {message}");
                std::process::exit(1);
            }
        }
    }

    fs::create_dir_all(&config.out).unwrap_or_else(|error| {
        panic!("cannot create {}: {error}", config.out.display());
    });
    let mut scene = Scene::new(&mesh, &config);
    let mut manifest = String::new();
    manifest.push_str(&format!(
        "# model_spin {}x{} frames={} triangles={} mvp=column-major\n",
        config.width, config.height, config.frames, mesh.triangle_count
    ));
    manifest.push_str("# frame angle_deg fnv1a64\n");
    let mut hashes = Vec::with_capacity(config.frames as usize);
    for frame in 0..config.frames {
        let pixels = scene.render(frame);
        let hash = fnv1a64(&pixels);
        hashes.push(hash);
        let angle = 360.0 * frame as f64 / config.frames as f64;
        println!("frame {frame:02} angle {angle:8.2} hash {hash:016x}");
        manifest.push_str(&format!("{frame:02} {angle:.4} {hash:016x}\n"));
        write_frame(&config.out, frame, &pixels, config.width, config.height);
    }
    manifest.push_str(&format!("sequence {}\n", sequence_hash(&hashes)));
    let manifest_path = config.out.join("manifest.txt");
    fs::write(&manifest_path, manifest).unwrap_or_else(|error| {
        panic!("cannot write {}: {error}", manifest_path.display());
    });
    println!("sequence {}", sequence_hash(&hashes));
    println!("frames written to {}", config.out.display());
}
