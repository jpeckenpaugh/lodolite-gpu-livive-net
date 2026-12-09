//! S0: deterministic 3D smoke test for the Gem Spin trial.
//!
//! Renders a hand-authored 12-triangle cube (36 unwelded vertices, one flat
//! colour per face) through the restricted GLSL front end, orthographic 3/4
//! camera, Y-axis spin, 50 frames at 320x320. Each frame is read back and
//! summarised with an FNV-1a 64 hash. Raw RGBA and PPM frames plus a manifest
//! are written to `/tmp/spin-smoke/`; nothing is written into the repository.
//!
//! The full matrix is built on the CPU in column-major order, which is the
//! layout both `uniform_mat4` and the GLSL interpreter expect:
//! `m[0]..m[3]` is column 0, and `mat4 * vec4` computes
//! `m[0]*v.x + m[4]*v.y + m[8]*v.z + m[12]*v.w` for the first row.

use lodolite_gles::*;
use std::f64::consts::TAU;
use std::fs;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 320;
const FRAMES: u32 = 50;
const OUT_DIR: &str = "/tmp/spin-smoke";

/// Draw order is deliberate: the three back-facing quads (+X, -X, +Y, -Y
/// includes back and side faces) are not reordered per frame, so a broken depth
/// test would let a late, far face paint over a near one. The camera looks down
/// -Z, so at frame 0 the near face is +Z (drawn fifth) and the far face is -Z
/// (drawn last).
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

/// Background is opaque RGB (8, 10, 18).
const CLEAR_COLOR: [f64; 4] = [8.0, 10.0, 18.0, 255.0];

/// Orthographic half-extent. The cube's projected diagonal is ~1.73, so 1.9
/// leaves a small margin at 320x320.
const HALF_EXTENT: f32 = 1.9;

/// Fixed camera: 20 degree pitch, 30 degree yaw. Spin is applied as a separate
/// model rotation about Y.
const CAMERA_PITCH: f64 = 20.0;
const CAMERA_YAW: f64 = 30.0;

fn color_bytes(color: [u8; 4]) -> [f32; 4] {
    [
        color[0] as f32 / 255.0,
        color[1] as f32 / 255.0,
        color[2] as f32 / 255.0,
        color[3] as f32 / 255.0,
    ]
}

fn clear_color() -> [f32; 4] {
    // The clear path stores linear RGBA8, so byte / 255 is exact for integers.
    [
        CLEAR_COLOR[0] as f32 / 255.0,
        CLEAR_COLOR[1] as f32 / 255.0,
        CLEAR_COLOR[2] as f32 / 255.0,
        CLEAR_COLOR[3] as f32 / 255.0,
    ]
}

/// Interleaved `a_pos` (vec4, offset 0) and `a_color` (vec4, offset 16),
/// stride 32. Vertices are duplicated per face so every triangle has a
/// constant colour.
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

/// Column-major 4x4 multiply: `out = a * b` in the same layout as `mul4` /
/// `mat4_mul_vec4`.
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

/// Column-major rotation about Y by `angle` radians.
fn rotation_y(angle: f64) -> [f32; 16] {
    let cos = angle.cos() as f32;
    let sin = angle.sin() as f32;
    [
        cos, 0.0, -sin, 0.0, 0.0, 1.0, 0.0, 0.0, sin, 0.0, cos, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

/// Column-major rotation about X.
fn rotation_x(angle: f64) -> [f32; 16] {
    let cos = angle.cos() as f32;
    let sin = angle.sin() as f32;
    [
        1.0, 0.0, 0.0, 0.0, 0.0, cos, sin, 0.0, 0.0, -sin, cos, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

/// Orthographic projection with the framebuffer's top-left origin.
///
/// NDC x/y are `view coord / HALF_EXTENT`; y is negated because the viewport
/// maps NDC y = -1 to the top row. The camera sits 4 units in front of the
/// model and looks down -Z, so visible geometry has view z around -2.3..-5.7.
/// NDC z is `-view_z / 2 - 2`, which maps the near side to a smaller depth and
/// the far side to a larger depth, ready for `Compare::Less` against a cleared
/// depth of 1.0. For the cube's range this stays within [0.067, 0.933].
fn projection() -> [f32; 16] {
    let scale = 1.0 / HALF_EXTENT;
    [
        scale, 0.0, 0.0, 0.0, 0.0, -scale, 0.0, 0.0, 0.0, 0.0, -0.5, 0.0, 0.0, 0.0, -2.0, 1.0,
    ]
}

/// View matrix: rotate the world for the fixed 3/4 tilt, then push it four
/// units down -Z so the camera (at the origin) is outside the cube.
fn camera_matrix() -> [f32; 16] {
    let pitch = CAMERA_PITCH * TAU / 360.0;
    let yaw = CAMERA_YAW * TAU / 360.0;
    let translate = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -4.0, 1.0,
    ];
    let rotate = mul(&rotation_x(pitch), &rotation_y(yaw));
    mul(&translate, &rotate)
}

/// Full `mvp` for frame `frame` of `FRAMES`: projection * camera * model.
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
}

fn write_frame(frame: u32, pixels: &[u8]) {
    let base = format!("{OUT_DIR}/frame_{frame:02}");
    fs::write(format!("{base}.rgba"), pixels).expect("write rgba frame");
    let mut ppm = Vec::with_capacity(15 + (WIDTH * HEIGHT * 3) as usize);
    ppm.extend_from_slice(format!("P6\n{WIDTH} {HEIGHT}\n255\n").as_bytes());
    for pixel in pixels.as_chunks::<4>().0 {
        ppm.extend_from_slice(&pixel[..3]);
    }
    fs::write(format!("{base}.ppm"), ppm).expect("write ppm frame");
}

fn main() {
    fs::create_dir_all(OUT_DIR).expect("create output directory");
    let mut scene = new_scene(true);
    let mut manifest = String::new();
    manifest.push_str(&format!(
        "# spin_smoke {WIDTH}x{HEIGHT} frames={FRAMES} mvp=column-major\n"
    ));
    manifest.push_str("# frame angle_deg fnv1a64\n");
    let mut hashes = Vec::with_capacity(FRAMES as usize);
    for frame in 0..FRAMES {
        let pixels = scene.render(frame);
        let hash = fnv1a64(&pixels);
        hashes.push(hash);
        let angle = 360.0 * frame as f64 / FRAMES as f64;
        println!("frame {frame:02} angle {angle:8.2} hash {hash:016x}");
        manifest.push_str(&format!("{frame:02} {angle:.4} {hash:016x}\n"));
        write_frame(frame, &pixels);
    }
    manifest.push_str(&format!("sequence {}\n", sequence_hash(&hashes)));
    fs::write(format!("{OUT_DIR}/manifest.txt"), manifest).expect("write manifest");
    println!("sequence {}", sequence_hash(&hashes));
    println!("frames written to {OUT_DIR}");
}

/// Fold the per-frame hashes into one sequence digest so the example prints a
/// single stable S0 value.
fn sequence_hash(hashes: &[u64]) -> String {
    let mut bytes = Vec::with_capacity(hashes.len() * 8);
    for hash in hashes {
        bytes.extend_from_slice(&hash.to_le_bytes());
    }
    format!("{:016x}", fnv1a64(&bytes))
}
