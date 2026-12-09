//! Measurement-only benchmark for the 50-frame `LGSP` model spins.
//!
//! This example performs exactly the render commands used by
//! `examples/model_spin.rs`: same `LGSP` loader, same camera/projection, same
//! GLSL program, same clear and draw call. It changes nothing about the rendered
//! output; the per-frame SHA-256 digests and the concatenated sequence digest are
//! checked against the fixture pin before a run is accepted.
//!
//! Unlike `model_spin`, it does not write RGBA/PPM files and it separates render
//! time from readback/hash time so the host numbers describe rendering only.
//! Raw frame readback and SHA-256 are verification overhead.
//!
//!   cargo run --release -p lodolite-gles --example spin_bench -- \
//!     --bin fixtures/gem-spin/gem_spin.bin \
//!     --camera-pos 2.581687,1.124755,4.131563 --camera-target 0,0,0 \
//!     --up 0,1,0 --ortho-height 2.25 --background 0,0,0,0 \
//!     --frames 50 --width 320 --height 320 \
//!     --expected-sequence 5c70c72f... --report reports/spin-gem.json
//!
//! Host time is wall clock on the machine that runs it; the counters and frame
//! digests are deterministic device values.

#[path = "../tests/common/sha256.rs"]
mod sha256;

use lodolite_gles::*;
use std::env;
use std::f64::consts::TAU;
use std::fmt::Display;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

const DEFAULT_WIDTH: u32 = 320;
const DEFAULT_HEIGHT: u32 = 320;
const DEFAULT_FRAMES: u32 = 50;
const DEFAULT_WARMUP_RUNS: usize = 1;
const DEFAULT_TIMED_RUNS: usize = 5;

const DEFAULT_BIN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/gem-spin/gem_spin.bin"
);
const DEFAULT_EYE: [f32; 3] = [2.581687, 1.124755, 4.131563];
const DEFAULT_TARGET: [f32; 3] = [0.0, 0.0, 0.0];
const DEFAULT_UP: [f32; 3] = [0.0, 1.0, 0.0];
const DEFAULT_ORTHO_HEIGHT: f32 = 2.25;
const DEFAULT_BACKGROUND: [u8; 4] = [0, 0, 0, 0];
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

// ---------------------------------------------------------------------------
// JSON helpers (no external dependency).
// ---------------------------------------------------------------------------

fn jstr(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn num<T: Display>(value: T) -> String {
    value.to_string()
}

fn boolean(value: bool) -> String {
    if value {
        "true".to_string()
    } else {
        "false".to_string()
    }
}

fn json(fields: &[(&str, String)]) -> String {
    let mut out = String::from("{");
    for (index, (key, value)) in fields.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&jstr(key));
        out.push(':');
        out.push_str(value);
    }
    out.push('}');
    out
}

fn pretty(compact: &str) -> String {
    let mut out = String::with_capacity(compact.len() + compact.len() / 2);
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for ch in compact.chars() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            '{' | '[' => {
                out.push(ch);
                depth += 1;
                out.push('\n');
                for _ in 0..depth {
                    out.push_str("  ");
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                out.push('\n');
                for _ in 0..depth {
                    out.push_str("  ");
                }
                out.push(ch);
            }
            ',' => {
                out.push(',');
                out.push('\n');
                for _ in 0..depth {
                    out.push_str("  ");
                }
            }
            ':' => out.push_str(": "),
            other => out.push(other),
        }
    }
    out.push('\n');
    out
}

fn median(values: &[u128]) -> u128 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    if sorted.is_empty() {
        return 0;
    }
    sorted[sorted.len() / 2]
}

// ---------------------------------------------------------------------------
// LGSP loading and camera math, copied from examples/model_spin.rs.
// ---------------------------------------------------------------------------

struct Mesh {
    vertices: Vec<f32>,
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
    width: u32,
    height: u32,
    frames: u32,
    camera: Camera,
    background: [u8; 4],
    warmup_runs: usize,
    timed_runs: usize,
    expected_sequence: Option<String>,
    report: Option<PathBuf>,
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

fn load_mesh(path: &Path) -> Mesh {
    let bytes = fs::read(path).unwrap_or_else(|error| {
        panic!("cannot read {}: {error}", path.display());
    });
    assert!(
        bytes.len() >= 40,
        "LGSP: file shorter than the 40-byte header"
    );
    assert_eq!(&bytes[0..4], b"LGSP", "LGSP: bad magic");
    assert_eq!(read_u32(&bytes, 4), 1, "LGSP: unsupported version");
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
    assert_eq!(
        bytes.len(),
        colors_start + colors_len,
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
    assert_eq!(vertices.len(), vertex_count as usize * 8);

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

fn look_at(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> [f32; 16] {
    let forward = normalize([
        target[0] - eye[0],
        target[1] - eye[1],
        target[2] - eye[2],
    ]);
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

// ---------------------------------------------------------------------------
// Scene and measurement.
// ---------------------------------------------------------------------------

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

    fn render(&mut self, frame: u32) -> u128 {
        let started = Instant::now();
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
        started.elapsed().as_nanos()
    }

    fn read(&mut self) -> Vec<u8> {
        let mut pixels = vec![0u8; (self.width * self.height * 4) as usize];
        self.ctx
            .read_pixels(0, 0, self.width, self.height, &mut pixels)
            .expect("read pixels");
        pixels
    }
}

struct Run {
    run: u64,
    phase: &'static str,
    render_ns: u128,
    readback_ns: u128,
    frame_hashes: Vec<String>,
    sequence_sha256: String,
    counters: Counters,
}

fn run_once(mesh: &Mesh, config: &Config, run: u64, phase: &'static str) -> Run {
    let mut scene = Scene::new(mesh, config);
    let mut render_ns = 0u128;
    let mut readback_ns = 0u128;
    let mut frame_hashes = Vec::with_capacity(config.frames as usize);
    let mut sequence_bytes =
        Vec::with_capacity(config.frames as usize * (config.width * config.height * 4) as usize);
    for frame in 0..config.frames {
        render_ns += scene.render(frame);
        let started = Instant::now();
        let pixels = scene.read();
        readback_ns += started.elapsed().as_nanos();
        frame_hashes.push(sha256::hex(&sha256::sha256(&pixels)));
        sequence_bytes.extend_from_slice(&pixels);
    }
    Run {
        run,
        phase,
        render_ns,
        readback_ns,
        frame_hashes,
        sequence_sha256: sha256::hex(&sha256::sha256(&sequence_bytes)),
        counters: scene.ctx.counters(),
    }
}

fn counters_json(counters: &Counters) -> String {
    json(&[
        ("draws", num(counters.draws)),
        ("vertices", num(counters.vertices)),
        ("fragments", num(counters.fragments)),
        ("primitive_tests", num(counters.primitive_tests)),
        ("texture_samples", num(counters.texture_samples)),
        ("bytes_written", num(counters.bytes_written)),
        ("simulated_cycles", num(counters.simulated_cycles)),
    ])
}

fn run_json(run: &Run) -> String {
    json(&[
        ("run", num(run.run)),
        ("phase", jstr(run.phase)),
        ("render_ns", num(run.render_ns)),
        ("readback_ns", num(run.readback_ns)),
        ("frame_hashes", format!("[{}]", run.frame_hashes.iter().map(|h| jstr(h)).collect::<Vec<_>>().join(","))),
        ("sequence_sha256", jstr(&run.sequence_sha256)),
        ("counters", counters_json(&run.counters)),
    ])
}

fn stats_json(values: &[u128]) -> String {
    let min = values.iter().copied().min().unwrap_or(0);
    let max = values.iter().copied().max().unwrap_or(0);
    json(&[
        (
            "samples",
            format!("[{}]", values.iter().map(num).collect::<Vec<_>>().join(",")),
        ),
        ("min", num(min)),
        ("median", num(median(values))),
        ("max", num(max)),
    ])
}

// ---------------------------------------------------------------------------
// Argument parsing.
// ---------------------------------------------------------------------------

fn parse_f32(value: &str, name: &str) -> f32 {
    let parsed: f32 = value
        .parse()
        .unwrap_or_else(|_| panic!("{name}: cannot parse `{value}` as a number"));
    assert!(parsed.is_finite(), "{name}: value must be finite");
    parsed
}

fn parse_vec3(value: &str, name: &str) -> [f32; 3] {
    let parts: Vec<&str> = value.split(',').collect();
    assert_eq!(parts.len(), 3, "{name}: expected three values");
    [
        parse_f32(parts[0].trim(), name),
        parse_f32(parts[1].trim(), name),
        parse_f32(parts[2].trim(), name),
    ]
}

fn parse_background(value: &str) -> [u8; 4] {
    let parts: Vec<&str> = value.split(',').collect();
    assert_eq!(parts.len(), 4, "--background: expected four bytes");
    let mut color = [0u8; 4];
    for (i, part) in parts.iter().enumerate() {
        color[i] = part
            .trim()
            .parse()
            .unwrap_or_else(|_| panic!("--background: cannot parse `{}`", part.trim()));
    }
    color
}

fn parse_u32(value: &str, name: &str) -> u32 {
    value
        .parse()
        .unwrap_or_else(|_| panic!("{name}: cannot parse `{value}` as an integer"))
}

fn usage() -> String {
    "usage: spin_bench [--bin PATH] [--frames N] [--width N] [--height N] \
     [--camera-pos x,y,z] [--camera-target x,y,z] [--up x,y,z] \
     [--ortho-height H] [--background r,g,b,a] [--warmup N] [--runs N] \
     [--expected-sequence HEX] [--report PATH]"
        .to_string()
}

fn parse_args() -> Config {
    let mut config = Config {
        bin: PathBuf::from(DEFAULT_BIN),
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
        warmup_runs: DEFAULT_WARMUP_RUNS,
        timed_runs: DEFAULT_TIMED_RUNS,
        expected_sequence: None,
        report: None,
    };
    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--bin" => {
                i += 1;
                config.bin = PathBuf::from(args.get(i).expect("--bin needs a path"));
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
            "--warmup" => {
                i += 1;
                config.warmup_runs =
                    parse_u32(args.get(i).expect("--warmup needs a count"), "--warmup") as usize;
            }
            "--runs" => {
                i += 1;
                config.timed_runs =
                    parse_u32(args.get(i).expect("--runs needs a count"), "--runs") as usize;
            }
            "--expected-sequence" => {
                i += 1;
                config.expected_sequence = Some(
                    args.get(i)
                        .expect("--expected-sequence needs a digest")
                        .to_lowercase(),
                );
            }
            "--report" => {
                i += 1;
                config.report = Some(PathBuf::from(args.get(i).expect("--report needs a path")));
            }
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
    assert!(config.camera.ortho_height > 0.0, "--ortho-height must be positive");
    assert!(config.warmup_runs + config.timed_runs > 0, "need at least one run");
    config
}

fn main() {
    if let Err(error) = run() {
        eprintln!("spin_bench: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let config = parse_args();
    let mesh = load_mesh(&config.bin);
    let bin_bytes =
        fs::read(&config.bin).map_err(|error| format!("read {}: {error}", config.bin.display()))?;
    let bin_sha256 = sha256::hex(&sha256::sha256(&bin_bytes));

    let mut runs: Vec<Run> = Vec::new();
    let total = config.warmup_runs + config.timed_runs;
    for index in 0..total {
        let phase = if index < config.warmup_runs {
            "warmup"
        } else {
            "timed"
        };
        let measured = run_once(&mesh, &config, index as u64, phase);
        if let Some(expected) = &config.expected_sequence {
            if &measured.sequence_sha256 != expected {
                return Err(format!(
                    "sequence digest {} does not match fixture pin {}",
                    measured.sequence_sha256, expected
                ));
            }
        }
        if let Some(first) = runs.first() {
            if first.counters != measured.counters {
                return Err(format!(
                    "deterministic counters changed on run {index}: {:?} != {:?}",
                    first.counters, measured.counters
                ));
            }
        }
        println!("{}", run_json(&measured));
        runs.push(measured);
    }

    let timed: Vec<&Run> = runs.iter().filter(|run| run.phase == "timed").collect();
    let render_samples: Vec<u128> = timed.iter().map(|run| run.render_ns).collect();
    let readback_samples: Vec<u128> = timed.iter().map(|run| run.readback_ns).collect();
    let reference = timed.first().ok_or("no timed run")?;
    let counters = reference.counters;
    let sequence = reference.sequence_sha256.clone();

    println!(
        "{}",
        json(&[
            ("summary", jstr("spin_bench")),
            ("fixture", jstr(&config.bin.display().to_string())),
            ("frames", num(config.frames)),
            ("timed_runs", num(config.timed_runs)),
            ("warmup_runs", num(config.warmup_runs)),
            ("render_median_ns", num(median(&render_samples))),
            ("render_min_ns", num(render_samples.iter().copied().min().unwrap_or(0))),
            ("render_max_ns", num(render_samples.iter().copied().max().unwrap_or(0))),
            ("sequence_sha256", jstr(&sequence)),
        ])
    );

    if let Some(path) = &config.report {
        let run_items: Vec<String> = runs.iter().map(run_json).collect();
        let report = json(&[
            ("schema", jstr("lodolite-gles-spin-bench/1")),
            (
                "fixture",
                json(&[
                    ("bin", jstr(&config.bin.display().to_string())),
                    ("sha256", jstr(&bin_sha256)),
                    ("triangles", num(mesh.triangle_count)),
                    ("vertices", num(mesh.vertex_count)),
                    (
                        "bounds",
                        format!(
                            "[{}]",
                            mesh.bounds.iter().map(|v| num(v)).collect::<Vec<_>>().join(",")
                        ),
                    ),
                ]),
            ),
            (
                "configuration",
                json(&[
                    ("width", num(config.width)),
                    ("height", num(config.height)),
                    ("frames", num(config.frames)),
                    ("warmup_runs", num(config.warmup_runs)),
                    ("timed_runs", num(config.timed_runs)),
                    ("camera_eye", format!("{:?}", config.camera.eye)),
                    ("camera_target", format!("{:?}", config.camera.target)),
                    ("camera_up", format!("{:?}", config.camera.up)),
                    ("ortho_height", num(config.camera.ortho_height)),
                    ("background", format!("{:?}", config.background)),
                ]),
            ),
            ("runs", format!("[{}]", run_items.join(","))),
            (
                "summary",
                json(&[
                    ("render_ns", stats_json(&render_samples)),
                    ("readback_ns", stats_json(&readback_samples)),
                    ("counters", counters_json(&counters)),
                    ("frame_hashes", format!("[{}]", reference.frame_hashes.iter().map(|h| jstr(h)).collect::<Vec<_>>().join(","))),
                    ("sequence_sha256", jstr(&sequence)),
                    (
                        "expected_sequence_sha256",
                        jstr(config.expected_sequence.as_deref().unwrap_or("")),
                    ),
                    (
                        "sequence_match",
                        boolean(
                            config
                                .expected_sequence
                                .as_ref()
                                .map(|expected| expected == &sequence)
                                .unwrap_or(true),
                        ),
                    ),
                ]),
            ),
        ]);
        fs::write(path, pretty(&report))
            .map_err(|error| format!("write {}: {error}", path.display()))?;
        eprintln!("wrote {}", path.display());
    }
    Ok(())
}
