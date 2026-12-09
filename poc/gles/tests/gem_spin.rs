//! B: Gem Spin golden-frame gates.
//!
//! These tests render the committed `LGSP` fixture through the same GLSL and
//! matrix path as `examples/gem_spin.rs` and pin the native sequence. They do
//! not touch `src/**`, other fixtures or `Cargo.toml`.
//!
//! The hashes are FNV-1a 64 summaries of the raw RGBA frames. The authoritative
//! SHA-256 manifest and PNGs are produced by `tools/gem_spin_frames.py`.

use lodolite_gles::*;
use std::f64::consts::TAU;
use std::path::PathBuf;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 320;
const FRAMES: u32 = 50;

const EYE: [f32; 3] = [2.581687, 1.124755, 4.131563];
const TARGET: [f32; 3] = [0.0, 0.0, 0.0];
const UP: [f32; 3] = [0.0, 1.0, 0.0];
const ORTHO_HEIGHT: f32 = 2.25;
const NEAR: f32 = 0.1;
const FAR: f32 = 100.0;
const CLEAR_BYTES: [u8; 4] = [0, 0, 0, 0];

/// FNV-1a 64 of the 50-frame sequence, pinned from the native golden run with
/// a transparent background.
const SEQUENCE_HASH: u64 = 0x69cf_0711_6f26_b61c;
const FRAME_0_HASH: u64 = 0x4a74_2cc8_a2e8_a253;
const FRAME_25_HASH: u64 = 0x5edd_3280_c018_7e74;
const FRAME_26_HASH: u64 = 0x79ff_d59b_5bd1_4aae;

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

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/gem-spin/gem_spin.bin")
        .canonicalize()
        .expect("canonical fixture path")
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

/// Parse the `LGSP` v1 triangle soup into interleaved `a_pos`/`a_color` data.
fn load_vertices(path: &PathBuf) -> (Vec<f32>, u32) {
    let bytes = std::fs::read(path).expect("read LGSP fixture");
    assert_eq!(&bytes[0..4], b"LGSP");
    assert_eq!(read_u32(&bytes, 4), 1);
    let vertex_count = read_u32(&bytes, 8) as usize;
    let index_count = read_u32(&bytes, 12) as usize;
    assert_eq!(vertex_count, index_count);
    assert_eq!(index_count % 3, 0);
    let triangle_count = index_count / 3;

    let positions_start = 40;
    let indices_start = positions_start + vertex_count * 12;
    let colors_start = indices_start + index_count * 4;
    assert_eq!(bytes.len(), colors_start + triangle_count * 4);

    let mut vertices = Vec::with_capacity(vertex_count * 8);
    for triangle in 0..triangle_count {
        let color = [
            bytes[colors_start + triangle * 4] as f32 / 255.0,
            bytes[colors_start + triangle * 4 + 1] as f32 / 255.0,
            bytes[colors_start + triangle * 4 + 2] as f32 / 255.0,
            bytes[colors_start + triangle * 4 + 3] as f32 / 255.0,
        ];
        for corner in 0..3 {
            let index = read_u32(&bytes, indices_start + (triangle * 3 + corner) * 4);
            assert_eq!(index as usize, triangle * 3 + corner);
            for axis in 0..3 {
                vertices.push(read_f32(
                    &bytes,
                    positions_start + (index as usize * 3 + axis) * 4,
                ));
            }
            vertices.push(1.0);
            vertices.extend_from_slice(&color);
        }
    }
    (vertices, vertex_count as u32)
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

fn projection() -> [f32; 16] {
    let half_height = ORTHO_HEIGHT * 0.5;
    let x = 1.0 / half_height;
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

fn frame_mvp(view_projection: &[f32; 16], frame: u32) -> [f32; 16] {
    let angle = TAU * frame as f64 / FRAMES as f64;
    mul(view_projection, &rotation_y(angle))
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn sequence_hash(hashes: &[u64]) -> u64 {
    let mut bytes = Vec::with_capacity(hashes.len() * 8);
    for hash in hashes {
        bytes.extend_from_slice(&hash.to_le_bytes());
    }
    fnv1a64(&bytes)
}

struct Scene {
    ctx: Context,
    program: ProgramId,
    vao: VaoId,
    view_projection: [f32; 16],
    draw_count: u32,
}

impl Scene {
    fn new() -> Self {
        let (vertices, vertex_count) = load_vertices(&fixture());
        let mut ctx = Context::new(WIDTH, HEIGHT).expect("context");
        ctx.set_viewport(0, 0, WIDTH, HEIGHT).expect("viewport");
        ctx.set_blend(false);
        ctx.set_stencil_test(false);
        ctx.set_scissor_test(false);
        ctx.set_depth_test(true);
        ctx.depth_func(Compare::Less);
        ctx.depth_write(true);

        let mut bytes = Vec::with_capacity(vertices.len() * 4);
        for value in &vertices {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let buffer = ctx.create_buffer();
        ctx.buffer_data(buffer, &bytes, Usage::Static)
            .expect("upload gem");
        let vao = ctx.create_vao();
        ctx.vertex_attrib(vao, 0, buffer, 4, 32, 0, 0)
            .expect("position attribute");
        ctx.vertex_attrib(vao, 3, buffer, 4, 32, 16, 0)
            .expect("colour attribute");

        let program = ctx
            .create_program_from_source(VERTEX_SOURCE, FRAGMENT_SOURCE)
            .expect("compile gem program");

        Scene {
            ctx,
            program,
            vao,
            view_projection: mul(&projection(), &look_at(EYE, TARGET, UP)),
            draw_count: vertex_count,
        }
    }

    fn render(&mut self, frame: u32) -> Vec<u8> {
        self.ctx
            .clear(ClearMask::ALL, color_bytes(CLEAR_BYTES), 1.0, 0)
            .expect("clear");
        self.ctx.use_program(self.program).expect("use program");
        self.ctx
            .set_uniform_mat4("u_mvp", &frame_mvp(&self.view_projection, frame))
            .expect("u_mvp");
        self.ctx.bind_vao(self.vao).expect("bind vao");
        self.ctx
            .draw_arrays(Mode::Triangles, 0, self.draw_count)
            .expect("draw gem");
        let mut pixels = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
        self.ctx
            .read_pixels(0, 0, WIDTH, HEIGHT, &mut pixels)
            .expect("read pixels");
        pixels
    }

    fn render_hash(&mut self, frame: u32) -> u64 {
        fnv1a64(&self.render(frame))
    }
}

#[test]
fn gem_sequence_is_deterministic_and_pinned() {
    let mut first = Scene::new();
    let mut hashes = Vec::with_capacity(FRAMES as usize);
    for frame in 0..FRAMES {
        hashes.push(first.render_hash(frame));
    }

    let mut second = Scene::new();
    let mut second_hashes = Vec::with_capacity(FRAMES as usize);
    for frame in 0..FRAMES {
        second_hashes.push(second.render_hash(frame));
    }

    assert_eq!(hashes, second_hashes, "two fresh contexts diverged");
    assert_eq!(hashes[0], FRAME_0_HASH);
    assert_eq!(hashes[25], FRAME_25_HASH);
    assert_eq!(hashes[26], FRAME_26_HASH);
    assert_eq!(sequence_hash(&hashes), SEQUENCE_HASH);

    let mut distinct = hashes;
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), FRAMES as usize, "spin frames are not distinct");
}

#[test]
fn gem_snapshot_after_frame_25_reproduces_frame_26() {
    let mut scene = Scene::new();
    for frame in 0..=25 {
        scene.render(frame);
    }
    let frame_25 = scene.render(25);

    let snapshot = scene.ctx.snapshot();
    let frame_26_first = scene.render(26);
    scene.ctx.restore(&snapshot).expect("restore snapshot");

    assert_eq!(
        scene.render(25),
        frame_25,
        "restored state does not reproduce frame 25"
    );
    assert_eq!(
        scene.render(26),
        frame_26_first,
        "restored state does not reproduce frame 26"
    );
}
