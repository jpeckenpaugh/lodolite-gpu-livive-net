//! M4: restricted GLSL ES 3.00 front-end gates.
//!
//! These tests exercise compile diagnostics, exact parity with built-in
//! programs, texture sampling, discard, uniform upload and snapshot safety.

use lodolite_gles::*;

#[path = "common/sha256.rs"]
mod sha256;

const SOLID_VERTEX: &str = r#"#version 300 es
in vec2 a_pos;
uniform mat4 u_mvp;
uniform vec4 u_color;
out vec4 v_color;
void main() {
    gl_Position = u_mvp * vec4(a_pos, 0.0, 1.0);
    v_color = u_color;
}
"#;

const SOLID_FRAGMENT: &str = r#"#version 300 es
precision mediump float;
in vec4 v_color;
out vec4 frag_color;
void main() {
    frag_color = v_color;
}
"#;

fn floats(values: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn identity() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn quad_bytes(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<u8> {
    floats(&[x0, y0, x1, y0, x0, y1, x0, y1, x1, y0, x1, y1])
}

fn textured_quad_bytes(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<u8> {
    let verts = [
        (x0, y0, 0.0, 0.0),
        (x1, y0, 1.0, 0.0),
        (x0, y1, 0.0, 1.0),
        (x0, y1, 0.0, 1.0),
        (x1, y0, 1.0, 0.0),
        (x1, y1, 1.0, 1.0),
    ];
    let mut values = Vec::new();
    for (x, y, u, v) in verts {
        values.extend_from_slice(&[x, y, u, v]);
    }
    floats(&values)
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> [f32; 4] {
    [
        r as f32 / 255.0,
        g as f32 / 255.0,
        b as f32 / 255.0,
        a as f32 / 255.0,
    ]
}

fn read_all(ctx: &Context, w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; w as usize * h as usize * 4];
    ctx.read_pixels(0, 0, w, h, &mut out).expect("read pixels");
    out
}

fn pixel(frame: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let index = ((y * w + x) * 4) as usize;
    [
        frame[index],
        frame[index + 1],
        frame[index + 2],
        frame[index + 3],
    ]
}

fn assert_pixel_near(frame: &[u8], w: u32, x: u32, y: u32, expected: [u8; 4], tolerance: u8) {
    let actual = pixel(frame, w, x, y);
    for channel in 0..4 {
        let difference = actual[channel].abs_diff(expected[channel]);
        assert!(
            difference <= tolerance,
            "pixel ({x},{y}) channel {channel}: got {} expected {} (tolerance {tolerance})",
            actual[channel],
            expected[channel]
        );
    }
}

fn create_solid_vao(ctx: &mut Context, size: f32) -> VaoId {
    let buffer = ctx.create_buffer();
    ctx.buffer_data(buffer, &quad_bytes(0.0, 0.0, size, size), Usage::Static)
        .unwrap();
    let vao = ctx.create_vao();
    ctx.vertex_attrib(vao, 0, buffer, 2, 8, 0, 0).unwrap();
    vao
}

const PLAIN_VERTEX: &str = r#"#version 300 es
in vec2 a_pos;
uniform mat4 u_mvp;
void main() {
    gl_Position = u_mvp * vec4(a_pos, 0.0, 1.0);
}
"#;

/// Compile a fragment-only program against `PLAIN_VERTEX`, draw it over a 4x4
/// black target and return the centre pixel.
fn render_fragment_fullscreen(fragment: &str) -> [u8; 4] {
    let (w, h) = (4u32, 4u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let vao = create_solid_vao(&mut ctx, w as f32);
    let program = ctx
        .create_program_from_source(PLAIN_VERTEX, fragment)
        .expect("compile fragment program");
    ctx.use_program(program).unwrap();
    ctx.set_uniform_mat4("u_mvp", &ortho_pixels(w, h)).unwrap();
    ctx.bind_vao(vao).unwrap();
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    pixel(&read_all(&ctx, w, h), w, 2, 2)
}

fn fragment_compile_error(fragment: &str) -> GlslError {
    let mut ctx = Context::new(4, 4).unwrap();
    ctx.create_program_from_source(PLAIN_VERTEX, fragment)
        .unwrap_err()
}

#[test]
fn solid_glsl_matches_builtin_exactly() {
    let (w, h) = (32u32, 32u32);
    // Deliberately not an 8-bit-exact value: the two paths must still agree
    // bit-for-bit because both bring the colour through the same interpolated
    // varying path.
    let color = [0.3, 0.7, 0.2, 0.9];

    let mut builtin_ctx = Context::new(w, h).unwrap();
    builtin_ctx.set_viewport(0, 0, w, h).unwrap();
    let builtin_vao = create_solid_vao(&mut builtin_ctx, w as f32);
    let projection = ortho_pixels(w, h);
    let builtin = builtin_ctx.create_program(BuiltinProgram::Solid);
    builtin_ctx.use_program(builtin).unwrap();
    builtin_ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    builtin_ctx.uniform_vec4(Uniform::Color, color).unwrap();
    builtin_ctx.bind_vao(builtin_vao).unwrap();
    builtin_ctx
        .clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    builtin_ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    let expected = read_all(&builtin_ctx, w, h);

    let mut glsl_ctx = Context::new(w, h).unwrap();
    glsl_ctx.set_viewport(0, 0, w, h).unwrap();
    let glsl_vao = create_solid_vao(&mut glsl_ctx, w as f32);
    let program = glsl_ctx
        .create_program_from_source(SOLID_VERTEX, SOLID_FRAGMENT)
        .expect("compile solid program");
    glsl_ctx.use_program(program).unwrap();
    glsl_ctx.set_uniform_mat4("u_mvp", &projection).unwrap();
    glsl_ctx.set_uniform_vec4("u_color", color).unwrap();
    glsl_ctx.bind_vao(glsl_vao).unwrap();
    glsl_ctx
        .clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    glsl_ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    let actual = read_all(&glsl_ctx, w, h);

    assert_eq!(actual, expected, "GLSL solid output differs from built-in");
    // Explicit oracle: a wrongly coloured or blank frame must not pass. The
    // interpolated constant can move each channel by at most one LSB.
    assert_pixel_near(&actual, w, 16, 16, [77, 179, 51, 230], 1);
    assert_pixel_near(&actual, w, 0, 0, [77, 179, 51, 230], 1);
    assert_ne!(pixel(&actual, w, 16, 16), [0, 0, 0, 255]);
}

#[test]
fn uniform_only_solid_is_within_one_lsb_of_builtin() {
    // The built-in solid program interpolates its constant colour as a varying.
    // A GLSL shader that reads the uniform directly is arithmetically natural
    // but need not reproduce the interpolation rounding, so parity here is a
    // documented +/-1 LSB tolerance rather than bit equality.
    const VERTEX: &str = r#"#version 300 es
in vec2 a_pos;
uniform mat4 u_mvp;
void main() {
    gl_Position = u_mvp * vec4(a_pos, 0.0, 1.0);
}
"#;
    const FRAGMENT: &str = r#"#version 300 es
precision mediump float;
uniform vec4 u_color;
out vec4 frag_color;
void main() {
    frag_color = u_color;
}
"#;
    let (w, h) = (32u32, 32u32);
    let color = [0.3, 0.7, 0.2, 0.9];
    let projection = ortho_pixels(w, h);

    let mut builtin_ctx = Context::new(w, h).unwrap();
    builtin_ctx.set_viewport(0, 0, w, h).unwrap();
    let vao = create_solid_vao(&mut builtin_ctx, w as f32);
    let program = builtin_ctx.create_program(BuiltinProgram::Solid);
    builtin_ctx.use_program(program).unwrap();
    builtin_ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    builtin_ctx.uniform_vec4(Uniform::Color, color).unwrap();
    builtin_ctx.bind_vao(vao).unwrap();
    builtin_ctx
        .clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    builtin_ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    let expected = read_all(&builtin_ctx, w, h);

    let mut glsl_ctx = Context::new(w, h).unwrap();
    glsl_ctx.set_viewport(0, 0, w, h).unwrap();
    let vao = create_solid_vao(&mut glsl_ctx, w as f32);
    let program = glsl_ctx
        .create_program_from_source(VERTEX, FRAGMENT)
        .unwrap();
    glsl_ctx.use_program(program).unwrap();
    glsl_ctx.set_uniform_mat4("u_mvp", &projection).unwrap();
    glsl_ctx.set_uniform_vec4("u_color", color).unwrap();
    glsl_ctx.bind_vao(vao).unwrap();
    glsl_ctx
        .clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    glsl_ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    let actual = read_all(&glsl_ctx, w, h);

    let mut max_difference = 0i32;
    for (a, b) in actual.iter().zip(expected.iter()) {
        max_difference = max_difference.max((*a as i32 - *b as i32).abs());
    }
    assert!(
        max_difference <= 1,
        "uniform-only solid exceeded the documented 1-LSB tolerance: {max_difference}"
    );
}

#[test]
fn textured_glsl_matches_builtin_exactly() {
    let (w, h) = (16u32, 16u32);
    let tint = [0.3, 0.7, 0.2, 0.9];
    let mut texels = Vec::new();
    for y in 0..4u32 {
        for x in 0..4u32 {
            texels.extend_from_slice(&[(x * 60) as u8, (y * 60) as u8, ((x + y) * 30) as u8, 255]);
        }
    }

    let mut builtin_ctx = Context::new(w, h).unwrap();
    builtin_ctx.set_viewport(0, 0, w, h).unwrap();
    let texture = builtin_ctx.create_texture_2d(4, 4, Format::Rgba8);
    builtin_ctx
        .texture_sub_image(texture, 0, 0, 0, 0, 4, 4, &texels)
        .unwrap();
    builtin_ctx
        .sampler(texture, Filter::Nearest, Filter::Nearest, Wrap::ClampToEdge)
        .unwrap();
    let buffer = builtin_ctx.create_buffer();
    builtin_ctx
        .buffer_data(
            buffer,
            &textured_quad_bytes(0.0, 0.0, w as f32, h as f32),
            Usage::Static,
        )
        .unwrap();
    let vao = builtin_ctx.create_vao();
    builtin_ctx
        .vertex_attrib(vao, 0, buffer, 2, 16, 0, 0)
        .unwrap();
    builtin_ctx
        .vertex_attrib(vao, 1, buffer, 2, 16, 8, 0)
        .unwrap();
    let projection = ortho_pixels(w, h);
    let program = builtin_ctx.create_program(BuiltinProgram::Textured);
    builtin_ctx.use_program(program).unwrap();
    builtin_ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    builtin_ctx.uniform_vec4(Uniform::Color, tint).unwrap();
    builtin_ctx.bind_texture(0, Some(texture)).unwrap();
    builtin_ctx.bind_vao(vao).unwrap();
    builtin_ctx
        .clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    builtin_ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    let expected = read_all(&builtin_ctx, w, h);

    const VERTEX: &str = r#"#version 300 es
in vec2 a_pos;
in vec2 a_uv;
uniform mat4 u_mvp;
uniform mat4 u_tex_matrix;
uniform vec4 u_color;
out vec2 v_uv;
out vec4 v_tint;
void main() {
    gl_Position = u_mvp * vec4(a_pos, 0.0, 1.0);
    v_uv = (u_tex_matrix * vec4(a_uv, 0.0, 1.0)).xy;
    v_tint = u_color;
}
"#;
    const FRAGMENT: &str = r#"#version 300 es
precision mediump float;
uniform sampler2D u_tex;
in vec2 v_uv;
in vec4 v_tint;
out vec4 frag_color;
void main() {
    frag_color = texture(u_tex, v_uv) * v_tint;
}
"#;

    let mut glsl_ctx = Context::new(w, h).unwrap();
    glsl_ctx.set_viewport(0, 0, w, h).unwrap();
    let texture = glsl_ctx.create_texture_2d(4, 4, Format::Rgba8);
    glsl_ctx
        .texture_sub_image(texture, 0, 0, 0, 0, 4, 4, &texels)
        .unwrap();
    glsl_ctx
        .sampler(texture, Filter::Nearest, Filter::Nearest, Wrap::ClampToEdge)
        .unwrap();
    let buffer = glsl_ctx.create_buffer();
    glsl_ctx
        .buffer_data(
            buffer,
            &textured_quad_bytes(0.0, 0.0, w as f32, h as f32),
            Usage::Static,
        )
        .unwrap();
    let vao = glsl_ctx.create_vao();
    glsl_ctx.vertex_attrib(vao, 0, buffer, 2, 16, 0, 0).unwrap();
    glsl_ctx.vertex_attrib(vao, 1, buffer, 2, 16, 8, 0).unwrap();
    let program = glsl_ctx
        .create_program_from_source(VERTEX, FRAGMENT)
        .expect("compile textured program");
    glsl_ctx.use_program(program).unwrap();
    glsl_ctx.set_uniform_mat4("u_mvp", &projection).unwrap();
    glsl_ctx
        .set_uniform_mat4("u_tex_matrix", &identity())
        .unwrap();
    glsl_ctx.set_uniform_vec4("u_color", tint).unwrap();
    glsl_ctx.bind_texture(0, Some(texture)).unwrap();
    glsl_ctx.bind_vao(vao).unwrap();
    glsl_ctx
        .clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    glsl_ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    let actual = read_all(&glsl_ctx, w, h);

    assert_eq!(
        actual, expected,
        "GLSL textured output differs from built-in"
    );
    assert!(glsl_ctx.counters().texture_samples > 0);
    // Non-white tint must actually darken the sampled texel (nominal values,
    // +/-1 for the interpolated tint constant).
    assert_pixel_near(&actual, w, 4, 4, [18, 42, 12, 229], 1);
    assert_ne!(pixel(&actual, w, 4, 4), [60, 60, 60, 255]);
}

#[test]
fn sprite_discard_uses_exact_pixel_oracle() {
    const VERTEX: &str = r#"#version 300 es
in vec2 a_pos;
in vec2 a_uv;
uniform mat4 u_mvp;
out vec2 v_local;
void main() {
    gl_Position = u_mvp * vec4(a_pos, 0.0, 1.0);
    v_local = a_uv;
}
"#;
    const FRAGMENT: &str = r#"#version 300 es
precision mediump float;
uniform vec4 u_color;
in vec2 v_local;
out vec4 frag_color;
void main() {
    float dx = 2.0 * float(int(v_local.x)) - 15.0;
    float dy = 2.0 * float(int(v_local.y)) - 15.0;
    if (dx * dx + dy * dy <= 100.0) {
        frag_color = u_color;
    } else {
        discard;
    }
}
"#;

    let (w, h) = (16u32, 16u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let buffer = ctx.create_buffer();
    let mut values = Vec::new();
    for (x, y) in [
        (0.0f32, 0.0f32),
        (16.0, 0.0),
        (0.0, 16.0),
        (0.0, 16.0),
        (16.0, 0.0),
        (16.0, 16.0),
    ] {
        values.extend_from_slice(&[x, y, x, y]);
    }
    ctx.buffer_data(buffer, &floats(&values), Usage::Static)
        .unwrap();
    let vao = ctx.create_vao();
    ctx.vertex_attrib(vao, 0, buffer, 2, 16, 0, 0).unwrap();
    ctx.vertex_attrib(vao, 1, buffer, 2, 16, 8, 0).unwrap();
    let program = ctx
        .create_program_from_source(VERTEX, FRAGMENT)
        .expect("compile sprite program");
    ctx.use_program(program).unwrap();
    ctx.set_uniform_mat4("u_mvp", &ortho_pixels(w, h)).unwrap();
    ctx.set_uniform_vec4("u_color", rgba(200, 30, 30, 255))
        .unwrap();
    ctx.bind_vao(vao).unwrap();
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    let frame = read_all(&ctx, w, h);
    assert_eq!(pixel(&frame, w, 8, 8), [200, 30, 30, 255]);
    assert_eq!(pixel(&frame, w, 7, 8), [200, 30, 30, 255]);
    assert_eq!(pixel(&frame, w, 0, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, w, 15, 15), [0, 0, 0, 255]);
}

#[test]
fn uniform_upload_changes_output_and_rejects_unknown_names() {
    let (w, h) = (8u32, 8u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let vao = create_solid_vao(&mut ctx, w as f32);
    let program = ctx
        .create_program_from_source(SOLID_VERTEX, SOLID_FRAGMENT)
        .unwrap();
    ctx.use_program(program).unwrap();
    ctx.set_uniform_mat4("u_mvp", &ortho_pixels(w, h)).unwrap();
    ctx.bind_vao(vao).unwrap();
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();

    ctx.set_uniform_vec4("u_color", [0.0, 1.0, 0.0, 1.0])
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    assert_eq!(pixel(&read_all(&ctx, w, h), w, 4, 4), [0, 255, 0, 255]);

    ctx.set_uniform_vec4("u_color", [0.0, 0.0, 1.0, 1.0])
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    assert_eq!(pixel(&read_all(&ctx, w, h), w, 4, 4), [0, 0, 255, 255]);

    assert_eq!(
        ctx.set_uniform_vec4("u_missing", [0.0; 4]),
        Err(Error::InvalidParameter)
    );
    assert_eq!(
        ctx.set_uniform_f32("u_color", 1.0),
        Err(Error::InvalidParameter)
    );
}

#[test]
fn compile_errors_are_deterministic_and_positioned() {
    let mut ctx = Context::new(4, 4).unwrap();

    // The version directive is optional.
    let versionless = ctx
        .create_program_from_source(
            "in vec2 a_pos;\nuniform mat4 u_mvp;\nuniform vec4 u_color;\nout vec4 v_color;\nvoid main() {\n    gl_Position = u_mvp * vec4(a_pos, 0.0, 1.0);\n    v_color = u_color;\n}\n",
            SOLID_FRAGMENT,
        )
        .expect("compile without #version");
    ctx.use_program(versionless).unwrap();

    // Missing main.
    let error = ctx
        .create_program_from_source("#version 300 es\nin vec2 a_pos;\n", SOLID_FRAGMENT)
        .unwrap_err();
    assert_eq!(error.stage, ShaderStage::Vertex);
    assert!(error.message.contains("missing"));
    assert!(error.line >= 3);

    // Wrong assignment type.
    let fragment = r#"#version 300 es
precision mediump float;
out vec4 frag_color;
void main() {
    frag_color = 1;
}
"#;
    let error = ctx
        .create_program_from_source(SOLID_VERTEX, fragment)
        .unwrap_err();
    assert_eq!(error.stage, ShaderStage::Fragment);
    assert_eq!(error.line, 5);
    assert!(error.column >= 5);

    // Unknown uniform / identifier.
    let fragment = r#"#version 300 es
precision mediump float;
uniform vec4 u_color;
out vec4 frag_color;
void main() {
    frag_color = u_other;
}
"#;
    let error = ctx
        .create_program_from_source(SOLID_VERTEX, fragment)
        .unwrap_err();
    assert!(error.message.contains("unknown identifier"));

    // Unsupported syntax: loops are outside the subset.
    let fragment = r#"#version 300 es
precision mediump float;
out vec4 frag_color;
void main() {
    for (int i = 0; i < 4; i = i + 1) {
        frag_color = vec4(0.0);
    }
}
"#;
    let error = ctx
        .create_program_from_source(SOLID_VERTEX, fragment)
        .unwrap_err();
    assert!(error.message.contains("unsupported statement"));

    // Unsupported preprocessor directive.
    let error = ctx
        .create_program_from_source(
            "#version 300 es\n#define X 1\nvoid main() { gl_Position = vec4(0.0); }\n",
            SOLID_FRAGMENT,
        )
        .unwrap_err();
    assert!(error.message.contains("#version"));

    // Repeated compilation yields identical diagnostics.
    let first = ctx
        .create_program_from_source(SOLID_VERTEX, fragment)
        .unwrap_err();
    let second = ctx
        .create_program_from_source(SOLID_VERTEX, fragment)
        .unwrap_err();
    assert_eq!(first, second);
}

#[test]
fn varying_type_mismatch_is_a_link_error() {
    let mut ctx = Context::new(4, 4).unwrap();
    let vertex = r#"#version 300 es
in vec2 a_pos;
out vec2 v_uv;
void main() {
    gl_Position = vec4(a_pos, 0.0, 1.0);
    v_uv = a_pos;
}
"#;
    let fragment = r#"#version 300 es
precision mediump float;
in vec3 v_uv;
out vec4 frag_color;
void main() {
    frag_color = vec4(v_uv, 1.0);
}
"#;
    let error = ctx
        .create_program_from_source(vertex, fragment)
        .unwrap_err();
    assert!(error.message.contains("varying type"));
}

#[test]
fn glsl_program_snapshot_round_trip_preserves_uniforms() {
    let (w, h) = (8u32, 8u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let vao = create_solid_vao(&mut ctx, w as f32);
    let program = ctx
        .create_program_from_source(SOLID_VERTEX, SOLID_FRAGMENT)
        .unwrap();
    ctx.use_program(program).unwrap();
    ctx.set_uniform_mat4("u_mvp", &ortho_pixels(w, h)).unwrap();
    ctx.set_uniform_vec4("u_color", [0.0, 1.0, 0.0, 1.0])
        .unwrap();
    ctx.bind_vao(vao).unwrap();
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    let before = read_all(&ctx, w, h);
    let snapshot = ctx.snapshot();

    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.restore(&snapshot).unwrap();
    assert_eq!(ctx.snapshot(), snapshot);

    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    assert_eq!(read_all(&ctx, w, h), before);
    assert_eq!(pixel(&before, w, 4, 4), [0, 255, 0, 255]);
}

#[test]
fn constants_swizzles_and_constructors_execute() {
    const VERTEX: &str = r#"#version 300 es
in vec2 a_pos;
const float SCALE = 2.0;
uniform mat4 u_mvp;
void main() {
    vec2 doubled = a_pos * SCALE;
    gl_Position = u_mvp * vec4(doubled, 0.0, 1.0);
}
"#;
    const FRAGMENT: &str = r#"#version 300 es
precision mediump float;
const vec4 BASE = vec4(0.25, 0.5, 0.75, 1.0);
out vec4 frag_color;
void main() {
    frag_color = vec4(BASE.rgb, 1.0);
}
"#;
    let (w, h) = (4u32, 4u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    // A unit quad scaled by the vertex shader covers the whole target.
    let vao = create_solid_vao(&mut ctx, 2.0);
    let program = ctx.create_program_from_source(VERTEX, FRAGMENT).unwrap();
    ctx.use_program(program).unwrap();
    ctx.set_uniform_mat4("u_mvp", &ortho_pixels(w, h)).unwrap();
    ctx.bind_vao(vao).unwrap();
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    let frame = read_all(&ctx, w, h);
    assert_eq!(pixel(&frame, w, 2, 2), [64, 128, 191, 255]);
}

#[test]
fn uninitialised_locals_use_typed_zero_values() {
    // int: `i + 1` exercises int arithmetic against the typed zero. A float
    // placeholder would hit the debug type assertion.
    let fragment = r#"#version 300 es
precision mediump float;
out vec4 frag_color;
void main() {
    int i;
    float f = float(i + 1);
    frag_color = vec4(f, 0.0, 0.0, 1.0);
}
"#;
    assert_eq!(render_fragment_fullscreen(fragment), [255, 0, 0, 255]);

    // vec2: the zero vector must contribute two zero components to a
    // constructor; a scalar placeholder would make the constructor overrun.
    let fragment = r#"#version 300 es
precision mediump float;
out vec4 frag_color;
void main() {
    vec2 v2;
    vec4 q = vec4(v2, 2.0, 1.0);
    frag_color = vec4(q.z, q.w, 0.0, 1.0);
}
"#;
    assert_eq!(render_fragment_fullscreen(fragment), [255, 255, 0, 255]);

    // vec4: uninitialised vector arithmetic must produce a zero vector.
    let fragment = r#"#version 300 es
precision mediump float;
out vec4 frag_color;
void main() {
    vec4 v4;
    frag_color = v4 + vec4(0.25, 0.5, 0.75, 1.0);
}
"#;
    assert_eq!(render_fragment_fullscreen(fragment), [64, 128, 191, 255]);

    // bool: the zero value is `false`, so `b == false` is true.
    let fragment = r#"#version 300 es
precision mediump float;
out vec4 frag_color;
void main() {
    bool b;
    if (b == false) {
        frag_color = vec4(1.0, 0.0, 0.0, 1.0);
    } else {
        frag_color = vec4(0.0, 1.0, 0.0, 1.0);
    }
}
"#;
    assert_eq!(render_fragment_fullscreen(fragment), [255, 0, 0, 255]);

    // mat4: the documented zero value is an all-zero matrix, not identity.
    let fragment = r#"#version 300 es
precision mediump float;
out vec4 frag_color;
void main() {
    mat4 m;
    vec4 q = m * vec4(1.0, 1.0, 1.0, 1.0);
    frag_color = vec4(q.x + 0.5, 0.0, 0.0, 1.0);
}
"#;
    assert_eq!(render_fragment_fullscreen(fragment), [128, 0, 0, 255]);
}

#[test]
fn valid_swizzles_compile_and_execute() {
    let fragment = r#"#version 300 es
precision mediump float;
out vec4 frag_color;
void main() {
    vec4 v = vec4(0.25, 0.5, 0.75, 1.0);
    vec4 reversed = v.wzyx;
    frag_color = vec4(reversed.zyx, reversed.w);
}
"#;
    // wzyx = (1, 0.75, 0.5, 0.25); zyx = (0.5, 0.75, 1).
    assert_eq!(render_fragment_fullscreen(fragment), [128, 191, 255, 64]);

    let fragment = r#"#version 300 es
precision mediump float;
out vec4 frag_color;
void main() {
    vec4 v = vec4(0.25, 0.5, 0.75, 1.0);
    frag_color = v.rgba;
}
"#;
    assert_eq!(render_fragment_fullscreen(fragment), [64, 128, 191, 255]);
}

#[test]
fn out_of_range_swizzles_are_compile_errors() {
    let cases = [
        (
            "vec2 v = vec2(1.0, 2.0);\n    frag_color = vec4(v.z, 0.0, 0.0, 1.0);",
            6,
        ),
        (
            "vec2 v = vec2(1.0, 2.0);\n    frag_color = vec4(v.zz, 0.0, 1.0);",
            6,
        ),
        (
            "vec3 v = vec3(1.0, 2.0, 3.0);\n    frag_color = vec4(v.w, 0.0, 0.0, 1.0);",
            6,
        ),
        ("vec4 v = vec4(1.0);\n    frag_color = v.xyzwx;", 6),
        ("vec4 v = vec4(1.0);\n    frag_color = v.xr;", 6),
        (
            "float f = 1.0;\n    frag_color = vec4(f.x, 0.0, 0.0, 1.0);",
            6,
        ),
    ];
    for (body, line) in cases {
        let fragment = format!(
            "#version 300 es\nprecision mediump float;\nout vec4 frag_color;\nvoid main() {{\n    {body}\n}}\n"
        );
        let error = fragment_compile_error(&fragment);
        assert_eq!(error.stage, ShaderStage::Fragment, "{body}");
        assert_eq!(error.line, line, "{body}");
        assert!(error.column >= 5, "{body}: column {}", error.column);
        assert!(
            error.message.contains("swizzle"),
            "{body}: {}",
            error.message
        );
        // Diagnostics are deterministic.
        assert_eq!(error, fragment_compile_error(&fragment));
    }
}

// ---- Optional Checkers port: both built-in programs expressed in GLSL ----
const CHECKERS_WIDTH: u32 = 1280;
const CHECKERS_HEIGHT: u32 = 720;
const CHECKERS_MOVES: [(u32, u32); 3] = [(2, 5), (3, 4), (4, 3)];

const CHECKERS_SOLID_VERTEX: &str = r#"#version 300 es
in vec2 a_pos;
in vec2 a_offset;
in vec4 a_color;
uniform mat4 u_mvp;
out vec4 v_color;
void main() {
    gl_Position = u_mvp * vec4(a_pos + a_offset, 0.0, 1.0);
    v_color = a_color;
}
"#;

const CHECKERS_SOLID_FRAGMENT: &str = r#"#version 300 es
precision mediump float;
in vec4 v_color;
out vec4 frag_color;
void main() {
    frag_color = v_color;
}
"#;

const CHECKERS_SPRITE_VERTEX: &str = r#"#version 300 es
in vec2 a_pos;
in vec2 a_uv;
in vec2 a_offset;
uniform mat4 u_mvp;
out vec2 v_local;
void main() {
    gl_Position = u_mvp * vec4(a_pos + a_offset, 0.0, 1.0);
    v_local = a_uv;
}
"#;

const CHECKERS_SPRITE_FRAGMENT: &str = r#"#version 300 es
precision mediump float;
uniform vec4 u_color;
in vec2 v_local;
out vec4 frag_color;
void main() {
    float dx = 2.0 * float(int(v_local.x)) - 15.0;
    float dy = 2.0 * float(int(v_local.y)) - 15.0;
    if (dx * dx + dy * dy <= 100.0) {
        frag_color = u_color;
    } else {
        discard;
    }
}
"#;

fn checkers_square_color(col: u32, row: u32) -> [u8; 4] {
    if (col + row).is_multiple_of(2) {
        [0xe0, 0xc0, 0x80, 0xff]
    } else {
        [0x60, 0x40, 0x20, 0xff]
    }
}

fn checkers_color_bytes(color: [u8; 4]) -> [f32; 4] {
    [
        color[0] as f32 / 255.0,
        color[1] as f32 / 255.0,
        color[2] as f32 / 255.0,
        color[3] as f32 / 255.0,
    ]
}

fn fixture_hash(section: &str, key: &str) -> String {
    let needle = format!("\"{key}\"");
    let start = section
        .find(&needle)
        .unwrap_or_else(|| panic!("fixture is missing hash key {key}"));
    let after_key = &section[start + needle.len()..];
    let colon = after_key
        .find(':')
        .unwrap_or_else(|| panic!("fixture hash key {key} has no colon"));
    let after_colon = &after_key[colon..];
    let open_quote = after_colon
        .find('"')
        .unwrap_or_else(|| panic!("fixture hash key {key} has no string value"));
    let value = &after_colon[open_quote + 1..];
    let close_quote = value
        .find('"')
        .unwrap_or_else(|| panic!("fixture hash key {key} is unterminated"));
    value[..close_quote].to_string()
}

fn checkers_fixture_hashes() -> (String, String, String) {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/checkers-replay.json"
    );
    let json = std::fs::read_to_string(path).expect("read checkers fixture");
    let section_start = json
        .find("\"rgba_frame_sha256\"")
        .expect("fixture has rgba_frame_sha256");
    let section = &json[section_start..];
    (
        fixture_hash(section, "initial"),
        fixture_hash(section, "first_move"),
        fixture_hash(section, "second_move"),
    )
}

fn checkers_grab(ctx: &Context) -> [u8; 32] {
    let mut pixels = vec![0u8; CHECKERS_WIDTH as usize * CHECKERS_HEIGHT as usize * 4];
    ctx.read_pixels(0, 0, CHECKERS_WIDTH, CHECKERS_HEIGHT, &mut pixels)
        .expect("read checkers frame");
    sha256::sha256(&pixels)
}

#[test]
fn checkers_glsl_programs_match_the_three_fixture_hashes() {
    // The shared Checkers renderer is not editable in this assignment, so this
    // test rebuilds the same command stream with GLSL programs. It is the
    // optional port proof: identical hashes mean the interpreter reproduces the
    // built-in vertex/fragment arithmetic at 1280x720.
    let mut ctx = Context::new(CHECKERS_WIDTH, CHECKERS_HEIGHT).unwrap();
    ctx.set_viewport(0, 0, CHECKERS_WIDTH, CHECKERS_HEIGHT)
        .unwrap();

    let quad = ctx.create_buffer();
    ctx.buffer_data(
        quad,
        &floats(&[
            0.0, 0.0, 16.0, 0.0, 0.0, 16.0, 0.0, 16.0, 16.0, 0.0, 16.0, 16.0,
        ]),
        Usage::Static,
    )
    .unwrap();
    let instance_buffer = ctx.create_buffer();
    let mut instance_values = Vec::new();
    for row in 0..8u32 {
        for col in 0..8u32 {
            instance_values.push(col as f32 * 16.0);
            instance_values.push(row as f32 * 16.0);
            instance_values
                .extend_from_slice(&checkers_color_bytes(checkers_square_color(col, row)));
        }
    }
    ctx.buffer_data(instance_buffer, &floats(&instance_values), Usage::Static)
        .unwrap();
    let sprite_buffer = ctx.create_buffer();
    ctx.buffer_data(
        sprite_buffer,
        &floats(&[
            CHECKERS_MOVES[0].0 as f32 * 16.0,
            CHECKERS_MOVES[0].1 as f32 * 16.0,
        ]),
        Usage::Dynamic,
    )
    .unwrap();
    let move_buffer = ctx.create_buffer();
    let move_data = |col: u32, row: u32| {
        let mut values = vec![col as f32 * 16.0, row as f32 * 16.0];
        values.extend_from_slice(&checkers_color_bytes(checkers_square_color(col, row)));
        floats(&values)
    };
    ctx.buffer_data(move_buffer, &move_data(0, 0), Usage::Dynamic)
        .unwrap();

    let board_vao = ctx.create_vao();
    ctx.vertex_attrib(board_vao, 0, quad, 2, 8, 0, 0).unwrap();
    ctx.vertex_attrib(board_vao, 2, instance_buffer, 2, 24, 0, 1)
        .unwrap();
    ctx.vertex_attrib(board_vao, 3, instance_buffer, 4, 24, 8, 1)
        .unwrap();
    let sprite_vao = ctx.create_vao();
    ctx.vertex_attrib(sprite_vao, 0, quad, 2, 8, 0, 0).unwrap();
    ctx.vertex_attrib(sprite_vao, 1, quad, 2, 8, 0, 0).unwrap();
    ctx.vertex_attrib(sprite_vao, 2, sprite_buffer, 2, 8, 0, 1)
        .unwrap();
    let move_vao = ctx.create_vao();
    ctx.vertex_attrib(move_vao, 0, quad, 2, 8, 0, 0).unwrap();
    ctx.vertex_attrib(move_vao, 2, move_buffer, 2, 24, 0, 1)
        .unwrap();
    ctx.vertex_attrib(move_vao, 3, move_buffer, 4, 24, 8, 1)
        .unwrap();

    let projection = ortho_pixels(CHECKERS_WIDTH, CHECKERS_HEIGHT);
    let solid = ctx
        .create_program_from_source(CHECKERS_SOLID_VERTEX, CHECKERS_SOLID_FRAGMENT)
        .expect("compile GLSL board program");
    ctx.use_program(solid).unwrap();
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();

    let sprite = ctx
        .create_program_from_source(CHECKERS_SPRITE_VERTEX, CHECKERS_SPRITE_FRAGMENT)
        .expect("compile GLSL sprite program");
    ctx.use_program(sprite).unwrap();
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    ctx.uniform_vec4(
        Uniform::Color,
        checkers_color_bytes([0xc0, 0x30, 0x30, 0xff]),
    )
    .unwrap();

    let background = checkers_color_bytes([0x10, 0x10, 0x10, 0xff]);
    ctx.clear(ClearMask::COLOR, background, 1.0, 0).unwrap();

    ctx.use_program(solid).unwrap();
    ctx.bind_vao(board_vao).unwrap();
    ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 64)
        .unwrap();
    ctx.use_program(sprite).unwrap();
    ctx.bind_vao(sprite_vao).unwrap();
    ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1).unwrap();
    let initial = checkers_grab(&ctx);

    ctx.buffer_data(
        move_buffer,
        &move_data(CHECKERS_MOVES[0].0, CHECKERS_MOVES[0].1),
        Usage::Dynamic,
    )
    .unwrap();
    ctx.use_program(solid).unwrap();
    ctx.bind_vao(move_vao).unwrap();
    ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1).unwrap();
    ctx.buffer_data(
        sprite_buffer,
        &floats(&[
            CHECKERS_MOVES[1].0 as f32 * 16.0,
            CHECKERS_MOVES[1].1 as f32 * 16.0,
        ]),
        Usage::Dynamic,
    )
    .unwrap();
    ctx.use_program(sprite).unwrap();
    ctx.bind_vao(sprite_vao).unwrap();
    ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1).unwrap();
    let first_move = checkers_grab(&ctx);

    ctx.buffer_data(
        move_buffer,
        &move_data(CHECKERS_MOVES[1].0, CHECKERS_MOVES[1].1),
        Usage::Dynamic,
    )
    .unwrap();
    ctx.use_program(solid).unwrap();
    ctx.bind_vao(move_vao).unwrap();
    ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1).unwrap();
    ctx.buffer_data(
        sprite_buffer,
        &floats(&[
            CHECKERS_MOVES[2].0 as f32 * 16.0,
            CHECKERS_MOVES[2].1 as f32 * 16.0,
        ]),
        Usage::Dynamic,
    )
    .unwrap();
    ctx.use_program(sprite).unwrap();
    ctx.bind_vao(sprite_vao).unwrap();
    ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1).unwrap();
    let second_move = checkers_grab(&ctx);

    let (fixture_initial, fixture_first, fixture_second) = checkers_fixture_hashes();
    assert_eq!(sha256::hex(&initial), fixture_initial);
    assert_eq!(sha256::hex(&first_move), fixture_first);
    assert_eq!(sha256::hex(&second_move), fixture_second);
}
