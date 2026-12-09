//! S0: 3D spin smoke-test gates.
//!
//! These tests render the same hand-authored 12-triangle cube as
//! `examples/spin_smoke.rs` through the GLSL path, and gate three properties:
//!
//! 1. the 50-frame spin is deterministic across two fresh contexts;
//! 2. the depth test keeps the near face over the far face at the frame-0
//!    centre pixel, and disabling depth visibly changes that pixel;
//! 3. a snapshot taken after frame 25 reproduces frame 26 after restore.
//!
//! They deliberately do not touch `src/**`, fixtures or `Cargo.toml`.

use lodolite_gles::*;
use std::f64::consts::TAU;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 320;
const FRAMES: u32 = 50;

/// Draw order is deliberate. The camera looks down -Z (from z = +4), so at
/// frame 0 the near face is +Z (drawn fifth) and far face is -Z (drawn last).
/// With depth broken the last-drawn far face would paint over the near face.
const FACE_COLORS: [[u8; 4]; 6] = [
    [200, 70, 70, 255],  // +X
    [110, 40, 40, 255],  // -X
    [70, 200, 90, 255],  // +Y
    [40, 110, 55, 255],  // -Y
    [70, 120, 230, 255], // +Z, near face at frame 0
    [35, 60, 120, 255],  // -Z, far face, drawn last
];

const FACES: [[usize; 4]; 6] = [
    [5, 1, 2, 6], // +X
    [0, 4, 7, 3], // -X
    [7, 6, 2, 3], // +Y
    [0, 1, 5, 4], // -Y
    [4, 5, 6, 7], // +Z
    [1, 0, 3, 2], // -Z
];

const CORNERS: [[f32; 3]; 8] = [
    [-1.0, -1.0, -1.0],
    [1.0, -1.0, -1.0],
    [1.0, 1.0, -1.0],
    [-1.0, 1.0, -1.0],
    [-1.0, -1.0, 1.0],
    [1.0, -1.0, 1.0],
    [1.0, 1.0, 1.0],
    [-1.0, 1.0, 1.0],
];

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

const CLEAR_BYTES: [u8; 4] = [8, 10, 18, 255];
const HALF_EXTENT: f32 = 1.9;
const CAMERA_PITCH: f64 = 20.0;
const CAMERA_YAW: f64 = 30.0;

/// Frame-0 result pinned as an exact S0 golden. It covers the whole chain:
/// attribute layout, column-major `mvp`, GLSL compilation, rasterisation and
/// depth.
const FRAME_0_HASH: u64 = 0x8499_386e_691e_a1e2;

fn color_bytes(color: [u8; 4]) -> [f32; 4] {
    [
        color[0] as f32 / 255.0,
        color[1] as f32 / 255.0,
        color[2] as f32 / 255.0,
        color[3] as f32 / 255.0,
    ]
}

fn clear_color() -> [f32; 4] {
    color_bytes(CLEAR_BYTES)
}

fn vertex_bytes() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(FACES.len() * 6 * 32);
    for (face, color) in FACES.iter().zip(FACE_COLORS.iter()) {
        let rgb = color_bytes(*color);
        for triangle in [[0usize, 1, 2], [0, 2, 3]] {
            for corner in triangle {
                let position = CORNERS[face[corner]];
                for value in position {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
                bytes.extend_from_slice(&1.0f32.to_le_bytes());
                for value in rgb {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
            }
        }
    }
    bytes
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

fn rotation_y(angle: f64) -> [f32; 16] {
    let cos = angle.cos() as f32;
    let sin = angle.sin() as f32;
    [
        cos, 0.0, -sin, 0.0, 0.0, 1.0, 0.0, 0.0, sin, 0.0, cos, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn rotation_x(angle: f64) -> [f32; 16] {
    let cos = angle.cos() as f32;
    let sin = angle.sin() as f32;
    [
        1.0, 0.0, 0.0, 0.0, 0.0, cos, sin, 0.0, 0.0, -sin, cos, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

/// Orthographic projection matching the example: y is negated for the
/// top-left framebuffer origin, and NDC z is `-view_z / 2 - 2`, so the near
/// side of the cube gets a smaller depth.
fn projection() -> [f32; 16] {
    let scale = 1.0 / HALF_EXTENT;
    [
        scale, 0.0, 0.0, 0.0, 0.0, -scale, 0.0, 0.0, 0.0, 0.0, -0.5, 0.0, 0.0, 0.0, -2.0, 1.0,
    ]
}

/// Fixed 3/4 view with the camera four units down -Z from the model.
fn camera_matrix() -> [f32; 16] {
    let pitch = CAMERA_PITCH * TAU / 360.0;
    let yaw = CAMERA_YAW * TAU / 360.0;
    let translate = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -4.0, 1.0,
    ];
    mul(&translate, &mul(&rotation_x(pitch), &rotation_y(yaw)))
}

fn frame_mvp(camera: &[f32; 16], frame: u32) -> [f32; 16] {
    let angle = TAU * frame as f64 / FRAMES as f64;
    mul(camera, &rotation_y(angle))
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn pixel(frame: &[u8], x: u32, y: u32) -> [u8; 4] {
    let index = ((y * WIDTH + x) * 4) as usize;
    [
        frame[index],
        frame[index + 1],
        frame[index + 2],
        frame[index + 3],
    ]
}

fn assert_pixel_close(frame: &[u8], x: u32, y: u32, expected: [u8; 4]) {
    let actual = pixel(frame, x, y);
    for channel in 0..4 {
        let difference = actual[channel].abs_diff(expected[channel]);
        assert!(
            difference <= 1,
            "pixel ({x},{y}) channel {channel}: got {} expected {}",
            actual[channel],
            expected[channel]
        );
    }
}

struct Scene {
    ctx: Context,
    program: ProgramId,
    vao: VaoId,
    camera: [f32; 16],
}

fn new_scene(depth_test: bool) -> Scene {
    let mut ctx = Context::new(WIDTH, HEIGHT).expect("context");
    ctx.set_viewport(0, 0, WIDTH, HEIGHT).expect("viewport");
    ctx.set_blend(false);
    ctx.set_stencil_test(false);
    ctx.set_scissor_test(false);
    ctx.set_depth_test(depth_test);
    ctx.depth_func(Compare::Less);
    ctx.depth_write(depth_test);

    let buffer = ctx.create_buffer();
    ctx.buffer_data(buffer, &vertex_bytes(), Usage::Static)
        .expect("upload cube");
    let vao = ctx.create_vao();
    ctx.vertex_attrib(vao, 0, buffer, 4, 32, 0, 0)
        .expect("position attribute");
    ctx.vertex_attrib(vao, 3, buffer, 4, 32, 16, 0)
        .expect("colour attribute");

    let program = ctx
        .create_program_from_source(VERTEX_SOURCE, FRAGMENT_SOURCE)
        .expect("compile spin program");

    Scene {
        ctx,
        program,
        vao,
        camera: mul(&projection(), &camera_matrix()),
    }
}

impl Scene {
    fn render(&mut self, frame: u32) -> Vec<u8> {
        self.ctx
            .clear(ClearMask::ALL, clear_color(), 1.0, 0)
            .expect("clear");
        self.ctx.use_program(self.program).expect("use program");
        let mvp = frame_mvp(&self.camera, frame);
        self.ctx.set_uniform_mat4("u_mvp", &mvp).expect("u_mvp");
        self.ctx.bind_vao(self.vao).expect("bind vao");
        self.ctx
            .draw_arrays(Mode::Triangles, 0, 36)
            .expect("draw cube");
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
fn spin_sequence_is_deterministic_and_pinned() {
    let mut first = new_scene(true);
    let mut hashes_a = Vec::with_capacity(FRAMES as usize);
    for frame in 0..FRAMES {
        hashes_a.push(first.render_hash(frame));
    }

    let mut second = new_scene(true);
    let mut hashes_b = Vec::with_capacity(FRAMES as usize);
    for frame in 0..FRAMES {
        hashes_b.push(second.render_hash(frame));
    }

    assert_eq!(hashes_a.len(), FRAMES as usize);
    assert_eq!(hashes_a, hashes_b, "two fresh contexts diverged");

    let mut distinct = hashes_a.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        FRAMES as usize,
        "every spin frame should be visually distinct"
    );
    assert_eq!(
        hashes_a[0], FRAME_0_HASH,
        "frame 0 no longer matches the pinned S0 golden"
    );
}

#[test]
fn depth_test_keeps_near_face_over_far_face() {
    let mut depth_on = new_scene(true);
    let near = depth_on.render(0);
    let mut depth_off = new_scene(false);
    let far = depth_off.render(0);

    // Frame 0 shows the +Z face at the centre (camera at +Z, 3/4 tilt).
    assert_pixel_close(&near, 160, 160, FACE_COLORS[4]);
    assert_pixel_close(&near, 150, 200, FACE_COLORS[4]);
    // The -Z far face is drawn last; without depth it would cover the centre.
    assert_pixel_close(&far, 160, 160, FACE_COLORS[5]);
    assert_ne!(
        pixel(&near, 160, 160),
        pixel(&far, 160, 160),
        "depth test made no difference at the centre pixel"
    );

    // Background outside the cube stays the clear colour.
    assert_eq!(pixel(&near, 0, 0), CLEAR_BYTES);
    assert_eq!(pixel(&near, WIDTH - 1, HEIGHT - 1), CLEAR_BYTES);
}

#[test]
fn snapshot_after_frame_25_reproduces_frame_26() {
    let mut scene = new_scene(true);
    for frame in 0..=25 {
        scene.render(frame);
    }
    let frame_25 = scene.render_hash(25);

    let snapshot = scene.ctx.snapshot();
    let frame_26_first = scene.render(26);

    scene.ctx.restore(&snapshot).expect("restore snapshot");
    assert_eq!(
        scene.render_hash(25),
        frame_25,
        "restored state does not reproduce frame 25"
    );
    let frame_26_second = scene.render(26);

    assert_eq!(
        frame_26_first, frame_26_second,
        "restored state does not reproduce frame 26"
    );
    assert_ne!(
        fnv1a64(&frame_26_first),
        frame_25,
        "frames 25 and 26 should differ"
    );
}
