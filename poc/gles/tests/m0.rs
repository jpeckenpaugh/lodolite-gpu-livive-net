//! M0 integration gates for `lodolite-gles`.

use std::panic::{catch_unwind, AssertUnwindSafe};

use lodolite_gles::*;

fn floats(values: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> [f32; 4] {
    [
        r as f32 / 255.0,
        g as f32 / 255.0,
        b as f32 / 255.0,
        a as f32 / 255.0,
    ]
}

fn quad_bytes(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<u8> {
    floats(&[
        x0, y0, x1, y0, x0, y1, // triangle 1
        x0, y1, x1, y0, x1, y1, // triangle 2
    ])
}

fn textured_quad_bytes(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<u8> {
    textured_quad_uv_bytes(x0, y0, x1, y1, 0.0, 0.0, 1.0, 1.0)
}

#[allow(clippy::too_many_arguments)]
fn textured_quad_uv_bytes(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
) -> Vec<u8> {
    let verts = [
        (x0, y0, u0, v0),
        (x1, y0, u1, v0),
        (x0, y1, u0, v1),
        (x0, y1, u0, v1),
        (x1, y0, u1, v0),
        (x1, y1, u1, v1),
    ];
    let mut values = Vec::new();
    for (x, y, u, v) in verts {
        values.extend_from_slice(&[x, y, u, v]);
    }
    floats(&values)
}

fn read_all(ctx: &Context, w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; w as usize * h as usize * 4];
    ctx.read_pixels(0, 0, w, h, &mut out).expect("read pixels");
    out
}

fn setup_textured_vao(ctx: &mut Context, size: f32) -> (BufferId, VaoId, ProgramId) {
    let buffer = ctx.create_buffer();
    ctx.buffer_data(
        buffer,
        &textured_quad_bytes(0.0, 0.0, size, size),
        Usage::Static,
    )
    .unwrap();
    let vao = ctx.create_vao();
    ctx.vertex_attrib(vao, 0, buffer, 2, 16, 0, 0).unwrap();
    ctx.vertex_attrib(vao, 1, buffer, 2, 16, 8, 0).unwrap();
    let program = ctx.create_program(BuiltinProgram::Textured);
    ctx.use_program(program).unwrap();
    let projection = ortho_pixels(ctx.dimensions().0, ctx.dimensions().1);
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    (buffer, vao, program)
}

#[test]
fn instancing_equals_repeated_draw() {
    let (w, h) = (64, 64);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let quad = ctx.create_buffer();
    ctx.buffer_data(quad, &quad_bytes(0.0, 0.0, 8.0, 8.0), Usage::Static)
        .unwrap();

    let instances = [
        (0.0f32, 0.0f32, rgba(255, 0, 0, 255)),
        (16.0, 0.0, rgba(0, 255, 0, 255)),
        (0.0, 16.0, rgba(0, 0, 255, 255)),
        (16.0, 16.0, rgba(255, 255, 255, 255)),
    ];
    let mut values = Vec::new();
    for (x, y, color) in instances {
        values.extend_from_slice(&[x, y]);
        values.extend_from_slice(&color);
    }
    let instance_buffer = ctx.create_buffer();
    ctx.buffer_data(instance_buffer, &floats(&values), Usage::Static)
        .unwrap();

    let instanced_vao = ctx.create_vao();
    ctx.vertex_attrib(instanced_vao, 0, quad, 2, 8, 0, 0)
        .unwrap();
    ctx.vertex_attrib(instanced_vao, 2, instance_buffer, 2, 24, 0, 1)
        .unwrap();
    ctx.vertex_attrib(instanced_vao, 3, instance_buffer, 4, 24, 8, 1)
        .unwrap();

    let solid = ctx.create_program(BuiltinProgram::Solid);
    ctx.use_program(solid).unwrap();
    let projection = ortho_pixels(w, h);
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    ctx.bind_vao(instanced_vao).unwrap();
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 4)
        .unwrap();
    let instanced = read_all(&ctx, w, h);

    // Repeat the same four squares with ordinary, non-instanced draws.
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    let plain_vao = ctx.create_vao();
    ctx.vertex_attrib(plain_vao, 0, quad, 2, 8, 0, 0)
        .unwrap();
    ctx.bind_vao(plain_vao).unwrap();
    for (x, y, color) in instances {
        ctx.buffer_data(
            quad,
            &quad_bytes(x, y, x + 8.0, y + 8.0),
            Usage::Dynamic,
        )
        .unwrap();
        ctx.uniform_vec4(Uniform::Color, color).unwrap();
        ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    }
    let repeated = read_all(&ctx, w, h);

    // Explicit expected pixels guard the equality: a blank or wrongly
    // coloured render must not compare equal to another blank render.
    let pixel = |frame: &[u8], x: u32, y: u32| -> [u8; 4] {
        let index = ((y * w + x) * 4) as usize;
        [
            frame[index],
            frame[index + 1],
            frame[index + 2],
            frame[index + 3],
        ]
    };
    for frame in [&instanced, &repeated] {
        assert_eq!(pixel(frame, 4, 4), [255, 0, 0, 255]);
        assert_eq!(pixel(frame, 20, 4), [0, 255, 0, 255]);
        assert_eq!(pixel(frame, 4, 20), [0, 0, 255, 255]);
        assert_eq!(pixel(frame, 20, 20), [255, 255, 255, 255]);
        assert_eq!(pixel(frame, 40, 40), [0, 0, 0, 255]);
    }
    assert_eq!(instanced, repeated);
}

#[test]
fn fbo_round_trip() {
    let (w, h) = (32u32, 32u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();

    let texture = ctx.create_texture_2d(w, h, Format::Rgba8);
    ctx.sampler(texture, Filter::Nearest, Filter::Nearest, Wrap::ClampToEdge)
        .unwrap();
    let fbo = ctx.create_framebuffer();
    ctx.framebuffer_texture_2d(fbo, Attachment::Color0, texture, 0, 0)
        .unwrap();

    ctx.bind_framebuffer(Some(fbo)).unwrap();
    ctx.clear(
        ClearMask::COLOR,
        [0.25, 0.5, 0.75, 1.0],
        1.0,
        0,
    )
    .unwrap();
    let rendered = read_all(&ctx, w, h);
    assert_eq!(&rendered[0..4], &[64, 128, 191, 255]);

    // Sample the render target back into the default framebuffer.
    let (_buffer, vao, _program) = setup_textured_vao(&mut ctx, w as f32);
    ctx.bind_framebuffer(None).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.bind_texture(0, Some(texture)).unwrap();
    ctx.bind_vao(vao).unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    let sampled = read_all(&ctx, w, h);
    assert_eq!(rendered, sampled);
}

#[test]
fn framebuffer_size_mismatch_is_incomplete_without_panic() {
    let mut ctx = Context::new(8, 8).unwrap();
    let small = ctx.create_texture_2d(4, 4, Format::Rgba8);
    let large = ctx.create_texture_2d(8, 8, Format::Rgba8);
    let fbo = ctx.create_framebuffer();
    ctx.framebuffer_texture_2d(fbo, Attachment::Color0, small, 0, 0)
        .unwrap();

    let result = catch_unwind(AssertUnwindSafe(|| {
        ctx.framebuffer_texture_2d(fbo, Attachment::Color1, large, 0, 0)
    }));
    assert!(result.is_ok(), "mismatched attachment panicked");
    assert_eq!(result.unwrap(), Err(Error::IncompleteFramebuffer));

    // The rejected attachment must leave the framebuffer usable. A matching
    // second colour attachment now completes it.
    let matching = ctx.create_texture_2d(4, 4, Format::Rgba8);
    ctx.framebuffer_texture_2d(fbo, Attachment::Color1, matching, 0, 0)
        .expect("matching attachment completes the framebuffer");
}

#[test]
fn array_layer_selection() {
    let (w, h) = (16u32, 8u32);
    let mut ctx = Context::new(w, h).unwrap();
    let texture = ctx.create_texture_2d_array(8, 8, 2, Format::Rgba8);
    let red = {
        let mut data = Vec::new();
        for _ in 0..64 {
            data.extend_from_slice(&[255, 0, 0, 255]);
        }
        data
    };
    let blue = {
        let mut data = Vec::new();
        for _ in 0..64 {
            data.extend_from_slice(&[0, 0, 255, 255]);
        }
        data
    };
    ctx.texture_sub_image(texture, 0, 0, 0, 0, 8, 8, &red)
        .unwrap();
    ctx.texture_sub_image(texture, 0, 1, 0, 0, 8, 8, &blue)
        .unwrap();
    ctx.sampler(texture, Filter::Nearest, Filter::Nearest, Wrap::ClampToEdge)
        .unwrap();

    let (buffer, vao, _program) = setup_textured_vao(&mut ctx, 8.0);
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.bind_texture(0, Some(texture)).unwrap();
    ctx.bind_vao(vao).unwrap();

    ctx.uniform_vec4(Uniform::Layer, [0.0, 0.0, 0.0, 0.0])
        .unwrap();
    ctx.buffer_data(
        buffer,
        &textured_quad_bytes(0.0, 0.0, 8.0, 8.0),
        Usage::Dynamic,
    )
    .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    ctx.uniform_vec4(Uniform::Layer, [1.0, 0.0, 0.0, 0.0])
        .unwrap();
    ctx.buffer_data(
        buffer,
        &textured_quad_bytes(8.0, 0.0, 16.0, 8.0),
        Usage::Dynamic,
    )
    .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    let pixels = read_all(&ctx, w, h);
    let left = (4 * w as usize + 4) * 4;
    let right = (4 * w as usize + 12) * 4;
    assert_eq!(&pixels[left..left + 4], &[255, 0, 0, 255]);
    assert_eq!(&pixels[right..right + 4], &[0, 0, 255, 255]);
}

#[test]
fn srgb_round_trip() {
    let (w, h) = (16u32, 16u32);
    let mut ctx = Context::new(w, h).unwrap();
    let texture = ctx.create_texture_2d(w, h, Format::Rgba8Srgb);
    ctx.sampler(texture, Filter::Nearest, Filter::Nearest, Wrap::ClampToEdge)
        .unwrap();
    let fbo = ctx.create_framebuffer();
    ctx.framebuffer_texture_2d(fbo, Attachment::Color0, texture, 0, 0)
        .unwrap();
    ctx.bind_framebuffer(Some(fbo)).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    ctx.clear(
        ClearMask::COLOR,
        [0.5, 0.5, 0.5, 1.0],
        1.0,
        0,
    )
    .unwrap();
    let encoded = read_all(&ctx, w, h);
    // Linear 0.5 encodes to the sRGB byte 188.
    assert_eq!(&encoded[0..4], &[188, 188, 188, 255]);

    let (_buffer, vao, _program) = setup_textured_vao(&mut ctx, w as f32);
    ctx.bind_framebuffer(None).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.bind_texture(0, Some(texture)).unwrap();
    ctx.bind_vao(vao).unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    let linear = read_all(&ctx, w, h);
    assert_eq!(&linear[0..4], &[128, 128, 128, 255]);
}

#[test]
fn blend_pixel_test() {
    let (w, h) = (4u32, 4u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let quad = ctx.create_buffer();
    ctx.buffer_data(quad, &quad_bytes(0.0, 0.0, 4.0, 4.0), Usage::Static)
        .unwrap();
    let vao = ctx.create_vao();
    ctx.vertex_attrib(vao, 0, quad, 2, 8, 0, 0).unwrap();
    let solid = ctx.create_program(BuiltinProgram::Solid);
    ctx.use_program(solid).unwrap();
    let projection = ortho_pixels(w, h);
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    ctx.bind_vao(vao).unwrap();

    ctx.clear(ClearMask::COLOR, [1.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.set_blend(true);
    ctx.blend_func(BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha);
    ctx.uniform_vec4(Uniform::Color, [0.0, 1.0, 0.0, 0.5])
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    let pixels = read_all(&ctx, w, h);
    assert_eq!(&pixels[0..4], &[128, 128, 0, 191]);
}

#[test]
fn separate_blend_equations_and_constant_color_pixel_oracle() {
    let (w, h) = (4u32, 4u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let quad = ctx.create_buffer();
    ctx.buffer_data(quad, &quad_bytes(0.0, 0.0, 4.0, 4.0), Usage::Static)
        .unwrap();
    let vao = ctx.create_vao();
    ctx.vertex_attrib(vao, 0, quad, 2, 8, 0, 0).unwrap();
    let solid = ctx.create_program(BuiltinProgram::Solid);
    ctx.use_program(solid).unwrap();
    let projection = ortho_pixels(w, h);
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    ctx.bind_vao(vao).unwrap();

    // Byte-exact destination so the blend oracle does not depend on the
    // clear-colour encode rounding.
    ctx.clear(
        ClearMask::COLOR,
        [51.0 / 255.0, 77.0 / 255.0, 153.0 / 255.0, 64.0 / 255.0],
        1.0,
        0,
    )
    .unwrap();
    ctx.set_blend(true);
    ctx.blend_func_separate(
        BlendFactor::ConstantColor,
        BlendFactor::OneMinusConstantColor,
        BlendFactor::One,
        BlendFactor::One,
    );
    ctx.blend_equation_separate(BlendEquation::Subtract, BlendEquation::Add);
    ctx.blend_color([0.25, 0.5, 0.75, 0.5]);
    ctx.uniform_vec4(Uniform::Color, [0.8, 0.65, 0.4, 0.35])
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    // RGB: src * constant - dst * (1 - constant).
    // Alpha: src_alpha + dst_alpha, using the separate alpha factors and
    // equation. If the RGB factors/equation were used for alpha, the result
    // would be 0, 25 or 70, not 153.
    let pixels = read_all(&ctx, w, h);
    for pixel in pixels.as_chunks::<4>().0 {
        assert_eq!(pixel, &[13, 44, 38, 153]);
    }
}

#[test]
fn color_mask_leaves_masked_channels_unwritten() {
    let (w, h) = (2u32, 2u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let quad = ctx.create_buffer();
    ctx.buffer_data(quad, &quad_bytes(0.0, 0.0, 2.0, 2.0), Usage::Static)
        .unwrap();
    let vao = ctx.create_vao();
    ctx.vertex_attrib(vao, 0, quad, 2, 8, 0, 0).unwrap();
    let solid = ctx.create_program(BuiltinProgram::Solid);
    ctx.use_program(solid).unwrap();
    let projection = ortho_pixels(w, h);
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    ctx.bind_vao(vao).unwrap();

    ctx.clear(
        ClearMask::COLOR,
        [10.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0, 40.0 / 255.0],
        1.0,
        0,
    )
    .unwrap();
    ctx.uniform_vec4(
        Uniform::Color,
        [200.0 / 255.0, 100.0 / 255.0, 50.0 / 255.0, 25.0 / 255.0],
    )
    .unwrap();
    ctx.color_mask([true, false, true, false]);
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    let pixels = read_all(&ctx, w, h);
    for pixel in pixels.as_chunks::<4>().0 {
        assert_eq!(pixel, &[200, 20, 50, 40]);
    }
}

#[test]
fn repeat_wrap_samples_u_and_v_outside_unit_range() {
    let (w, h) = (4u32, 4u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();

    let texture = ctx.create_texture_2d(2, 2, Format::Rgba8);
    ctx.texture_sub_image(
        texture,
        0,
        0,
        0,
        0,
        2,
        2,
        &[
            255, 0, 0, 255, // red
            0, 255, 0, 255, // green
            0, 0, 255, 255, // blue
            255, 255, 255, 255, // white
        ],
    )
    .unwrap();
    ctx.sampler(texture, Filter::Nearest, Filter::Nearest, Wrap::Repeat)
        .unwrap();

    let buffer = ctx.create_buffer();
    ctx.buffer_data(
        buffer,
        &textured_quad_uv_bytes(0.0, 0.0, 4.0, 4.0, 1.0, 1.0, 3.0, 3.0),
        Usage::Static,
    )
    .unwrap();
    let vao = ctx.create_vao();
    ctx.vertex_attrib(vao, 0, buffer, 2, 16, 0, 0).unwrap();
    ctx.vertex_attrib(vao, 1, buffer, 2, 16, 8, 0).unwrap();
    let textured = ctx.create_program(BuiltinProgram::Textured);
    ctx.use_program(textured).unwrap();
    let projection = ortho_pixels(w, h);
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    ctx.bind_vao(vao).unwrap();
    ctx.bind_texture(0, Some(texture)).unwrap();

    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    // Pixel centres map to u/v in 1.25, 1.75, 2.25, 2.75. Repeat wraps
    // these to 0.25, 0.75, 0.25, 0.75, alternating the two texel rows and
    // columns. Clamp-to-edge would make every pixel white.
    let pixels = read_all(&ctx, w, h);
    let pixel = |x: u32, y: u32| -> &[u8] {
        let start = ((y * w + x) * 4) as usize;
        &pixels[start..start + 4]
    };
    let red = &[255, 0, 0, 255];
    let green = &[0, 255, 0, 255];
    let blue = &[0, 0, 255, 255];
    let white = &[255, 255, 255, 255];
    assert_eq!(pixel(0, 0), red);
    assert_eq!(pixel(1, 0), green);
    assert_eq!(pixel(2, 0), red);
    assert_eq!(pixel(3, 0), green);
    assert_eq!(pixel(0, 1), blue);
    assert_eq!(pixel(1, 1), white);
    assert_eq!(pixel(0, 2), red);
    assert_eq!(pixel(1, 3), white);
}

#[test]
fn stencil_pixel_test() {
    let (w, h) = (8u32, 8u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let quad = ctx.create_buffer();
    let vao = ctx.create_vao();
    ctx.vertex_attrib(vao, 0, quad, 2, 8, 0, 0).unwrap();
    let solid = ctx.create_program(BuiltinProgram::Solid);
    ctx.use_program(solid).unwrap();
    let projection = ortho_pixels(w, h);
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    ctx.bind_vao(vao).unwrap();
    ctx.clear(
        ClearMask {
            color: true,
            depth: false,
            stencil: true,
        },
        [0.0, 0.0, 0.0, 1.0],
        1.0,
        0,
    )
    .unwrap();

    ctx.set_stencil_test(true);
    ctx.stencil_func(Compare::Always, 0, 0xff);
    ctx.stencil_op(StencilOp::Keep, StencilOp::Keep, StencilOp::Increment);
    ctx.uniform_vec4(Uniform::Color, [1.0, 0.0, 0.0, 1.0])
        .unwrap();
    ctx.buffer_data(quad, &quad_bytes(0.0, 0.0, 8.0, 8.0), Usage::Dynamic)
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    ctx.stencil_op(StencilOp::Keep, StencilOp::Keep, StencilOp::Keep);
    ctx.stencil_func(Compare::Equal, 1, 0xff);
    ctx.uniform_vec4(Uniform::Color, [0.0, 0.0, 1.0, 1.0])
        .unwrap();
    ctx.buffer_data(quad, &quad_bytes(4.0, 0.0, 8.0, 8.0), Usage::Dynamic)
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    ctx.stencil_func(Compare::Equal, 0, 0xff);
    ctx.uniform_vec4(Uniform::Color, [0.0, 1.0, 0.0, 1.0])
        .unwrap();
    ctx.buffer_data(quad, &quad_bytes(0.0, 0.0, 4.0, 8.0), Usage::Dynamic)
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    let pixels = read_all(&ctx, w, h);
    let left = (4 * w as usize + 2) * 4;
    let right = (4 * w as usize + 6) * 4;
    assert_eq!(&pixels[left..left + 4], &[255, 0, 0, 255]);
    assert_eq!(&pixels[right..right + 4], &[0, 0, 255, 255]);
}

#[test]
fn scissor_pixel_test() {
    let (w, h) = (16u32, 16u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let quad = ctx.create_buffer();
    ctx.buffer_data(quad, &quad_bytes(0.0, 0.0, 16.0, 16.0), Usage::Static)
        .unwrap();
    let vao = ctx.create_vao();
    ctx.vertex_attrib(vao, 0, quad, 2, 8, 0, 0).unwrap();
    let solid = ctx.create_program(BuiltinProgram::Solid);
    ctx.use_program(solid).unwrap();
    let projection = ortho_pixels(w, h);
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    ctx.uniform_vec4(Uniform::Color, [1.0, 0.0, 0.0, 1.0])
        .unwrap();
    ctx.bind_vao(vao).unwrap();

    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.set_scissor(8, 8, 4, 4).unwrap();
    ctx.set_scissor_test(true);
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    let pixels = read_all(&ctx, w, h);
    let inside = (10 * w as usize + 10) * 4;
    let outside = (2 * w as usize + 2) * 4;
    assert_eq!(&pixels[inside..inside + 4], &[255, 0, 0, 255]);
    assert_eq!(&pixels[outside..outside + 4], &[0, 0, 0, 255]);
}

#[test]
fn snapshot_restore_reproduces_command_stream() {
    let (w, h) = (32u32, 32u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let quad = ctx.create_buffer();
    ctx.buffer_data(quad, &quad_bytes(0.0, 0.0, 32.0, 32.0), Usage::Dynamic)
        .unwrap();
    let vao = ctx.create_vao();
    ctx.vertex_attrib(vao, 0, quad, 2, 8, 0, 0).unwrap();
    let solid = ctx.create_program(BuiltinProgram::Solid);
    ctx.use_program(solid).unwrap();
    let projection = ortho_pixels(w, h);
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    ctx.bind_vao(vao).unwrap();
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.uniform_vec4(Uniform::Color, [1.0, 0.0, 0.0, 1.0])
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    let pixel = |frame: &[u8], x: u32, y: u32| -> [u8; 4] {
        let index = ((y * w + x) * 4) as usize;
        [
            frame[index],
            frame[index + 1],
            frame[index + 2],
            frame[index + 3],
        ]
    };
    let before = read_all(&ctx, w, h);
    for point in [(0, 0), (16, 16), (31, 31)] {
        assert_eq!(pixel(&before, point.0, point.1), [255, 0, 0, 255]);
    }

    let snapshot = ctx.snapshot();

    let stream = |ctx: &mut Context| {
        ctx.uniform_vec4(Uniform::Color, [0.0, 0.0, 1.0, 1.0])
            .unwrap();
        ctx.buffer_data(quad, &quad_bytes(0.0, 0.0, 16.0, 16.0), Usage::Dynamic)
            .unwrap();
        ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
        ctx.uniform_vec4(Uniform::Color, [0.0, 1.0, 0.0, 1.0])
            .unwrap();
        ctx.buffer_data(
            quad,
            &quad_bytes(16.0, 16.0, 32.0, 32.0),
            Usage::Dynamic,
        )
        .unwrap();
        ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
    };
    stream(&mut ctx);
    let pixels_a = read_all(&ctx, w, h);
    let counters_a = ctx.counters();

    ctx.restore(&snapshot).unwrap();
    assert_eq!(ctx.snapshot(), snapshot);
    let restored = read_all(&ctx, w, h);
    assert_eq!(restored, before);
    for point in [(0, 0), (16, 16), (31, 31)] {
        assert_eq!(pixel(&restored, point.0, point.1), [255, 0, 0, 255]);
    }

    stream(&mut ctx);
    let pixels_b = read_all(&ctx, w, h);
    let counters_b = ctx.counters();

    for frame in [&pixels_a, &pixels_b] {
        assert_eq!(pixel(frame, 8, 8), [0, 0, 255, 255]);
        assert_eq!(pixel(frame, 24, 24), [0, 255, 0, 255]);
        assert_eq!(pixel(frame, 24, 8), [255, 0, 0, 255]);
        assert_eq!(pixel(frame, 8, 24), [255, 0, 0, 255]);
    }
    assert_eq!(pixels_a, pixels_b);
    assert_eq!(counters_a, counters_b);
}

#[test]
fn mrt_attachments_and_fbo_snapshot() {
    let (w, h) = (8u32, 8u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let textures: Vec<TextureId> = (0..4)
        .map(|_| ctx.create_texture_2d(w, h, Format::Rgba8))
        .collect();
    let fbo = ctx.create_framebuffer();
    for (index, texture) in textures.iter().enumerate() {
        let attachment = match index {
            0 => Attachment::Color0,
            1 => Attachment::Color1,
            2 => Attachment::Color2,
            _ => Attachment::Color3,
        };
        ctx.framebuffer_texture_2d(fbo, attachment, *texture, 0, 0)
            .unwrap();
    }
    ctx.bind_framebuffer(Some(fbo)).unwrap();
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();

    // Real multi-attachment draw: one solid full-target quad must reach every
    // colour attachment with the same shaded colour.
    let quad = ctx.create_buffer();
    ctx.buffer_data(quad, &quad_bytes(0.0, 0.0, w as f32, h as f32), Usage::Static)
        .unwrap();
    let draw_vao = ctx.create_vao();
    ctx.vertex_attrib(draw_vao, 0, quad, 2, 8, 0, 0)
        .unwrap();
    let solid = ctx.create_program(BuiltinProgram::Solid);
    ctx.use_program(solid).unwrap();
    let projection = ortho_pixels(w, h);
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    ctx.uniform_vec4(Uniform::Color, [1.0, 0.0, 0.0, 1.0])
        .unwrap();
    ctx.bind_vao(draw_vao).unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    let pixel = |frame: &[u8], x: u32, y: u32| -> [u8; 4] {
        let index = ((y * w + x) * 4) as usize;
        [
            frame[index],
            frame[index + 1],
            frame[index + 2],
            frame[index + 3],
        ]
    };
    let attachment0 = read_all(&ctx, w, h);
    assert_eq!(pixel(&attachment0, 4, 4), [255, 0, 0, 255]);

    let snapshot = ctx.snapshot();
    ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
        .unwrap();
    ctx.restore(&snapshot).unwrap();

    // Sample every MRT attachment through the default framebuffer. M0 writes
    // the same shaded colour to all attachments, so each must read back red.
    let (_buffer, vao, _program) = setup_textured_vao(&mut ctx, w as f32);
    ctx.bind_framebuffer(None).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    ctx.bind_vao(vao).unwrap();
    for texture in &textures {
        ctx.bind_texture(0, Some(*texture)).unwrap();
        ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0)
            .unwrap();
        ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();
        let pixels = read_all(&ctx, w, h);
        assert_eq!(pixel(&pixels, 4, 4), [255, 0, 0, 255]);
    }
}

#[test]
fn bad_handles_return_errors() {
    let mut ctx = Context::new(4, 4).unwrap();
    let mut other = Context::new(4, 4).unwrap();
    let program = ctx.create_program(BuiltinProgram::Solid);
    let texture = ctx.create_texture_2d(1, 1, Format::Rgba8);
    let framebuffer = ctx.create_framebuffer();

    assert_eq!(other.use_program(program), Err(Error::InvalidHandle));
    assert_eq!(
        other.bind_texture(0, Some(texture)),
        Err(Error::InvalidHandle)
    );
    assert_eq!(
        other.bind_framebuffer(Some(framebuffer)),
        Err(Error::InvalidHandle)
    );
    assert_eq!(
        other.texture_sub_image(texture, 0, 0, 0, 0, 1, 1, &[0; 4]),
        Err(Error::InvalidHandle)
    );
}

// ---- Snapshot structural-validation helpers ----

struct SnapshotCursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> SnapshotCursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        SnapshotCursor { bytes, offset: 0 }
    }
    fn position(&self) -> usize {
        self.offset
    }
    fn skip(&mut self, count: usize) {
        self.offset += count;
    }
    fn u8(&mut self) -> u8 {
        let value = self.bytes[self.offset];
        self.offset += 1;
        value
    }
    fn u32(&mut self) -> u32 {
        let value = u32::from_le_bytes([
            self.bytes[self.offset],
            self.bytes[self.offset + 1],
            self.bytes[self.offset + 2],
            self.bytes[self.offset + 3],
        ]);
        self.offset += 4;
        value
    }
    fn skip_len_prefixed(&mut self) {
        let len = self.u32() as usize;
        self.skip(len);
    }
}

struct TextureOffsets {
    width: usize,
    layers: usize,
    pixels_len: usize,
}

struct AttachmentOffsets {
    present: usize,
    layer: usize,
}

struct FramebufferOffsets {
    surface_len: usize,
    attachments: Vec<AttachmentOffsets>,
}

struct SnapshotOffsets {
    textures: Vec<TextureOffsets>,
    framebuffers: Vec<FramebufferOffsets>,
}

fn parse_snapshot_offsets(bytes: &[u8]) -> SnapshotOffsets {
    let mut cursor = SnapshotCursor::new(bytes);
    cursor.skip(8); // magic + version
    cursor.skip(8); // context width + height

    let buffers = cursor.u32();
    for _ in 0..buffers {
        cursor.u8();
        cursor.skip_len_prefixed();
    }

    let vaos = cursor.u32();
    for _ in 0..vaos {
        let attribs = cursor.u32();
        for _ in 0..attribs {
            if cursor.u8() == 1 {
                cursor.skip(20);
            }
        }
    }

    let texture_count = cursor.u32();
    let mut textures = Vec::new();
    for _ in 0..texture_count {
        let width = cursor.position();
        cursor.u32();
        cursor.u32(); // height
        let layers = cursor.position();
        cursor.u32();
        cursor.skip(4); // format + filters + wrap
        let pixels_len = cursor.position();
        cursor.skip_len_prefixed();
        textures.push(TextureOffsets {
            width,
            layers,
            pixels_len,
        });
    }

    let framebuffer_count = cursor.u32();
    let mut framebuffers = Vec::new();
    for _ in 0..framebuffer_count {
        let mut attachments = Vec::new();
        for _ in 0..4 {
            let present = cursor.position();
            let is_present = cursor.u8();
            let layer = cursor.position() + 4;
            if is_present == 1 {
                cursor.skip(8); // texture + layer
            }
            attachments.push(AttachmentOffsets { present, layer });
        }
        cursor.skip(8); // width + height
        let surface_len = cursor.position();
        cursor.skip_len_prefixed();
        let depth_len = cursor.u32() as usize;
        cursor.skip(depth_len * 4);
        cursor.skip_len_prefixed(); // stencil
        framebuffers.push(FramebufferOffsets {
            surface_len,
            attachments,
        });
    }

    SnapshotOffsets {
        textures,
        framebuffers,
    }
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn validation_context() -> (Context, TextureId, FramebufferId) {
    let mut ctx = Context::new(8, 8).unwrap();
    let texture = ctx.create_texture_2d(8, 8, Format::Rgba8);
    let framebuffer = ctx.create_framebuffer();
    ctx.framebuffer_texture_2d(framebuffer, Attachment::Color0, texture, 0, 0)
        .unwrap();
    ctx.bind_framebuffer(Some(framebuffer)).unwrap();
    (ctx, texture, framebuffer)
}

fn assert_corrupt_snapshot_rejected(
    name: &str,
    mutate: impl Fn(&mut Vec<u8>, &SnapshotOffsets),
) {
    let (mut ctx, _, _) = validation_context();
    let valid = ctx.snapshot();
    let offsets = parse_snapshot_offsets(&valid);
    let mut corrupted = valid.clone();
    mutate(&mut corrupted, &offsets);

    // Move the live context away from the snapshot state so "unchanged" is
    // observable.
    ctx.clear(
        ClearMask::COLOR,
        [0.25, 0.5, 0.75, 1.0],
        0.25,
        7,
    )
    .unwrap();
    let live_before = ctx.snapshot();

    let result = catch_unwind(AssertUnwindSafe(|| ctx.restore(&corrupted)))
        .unwrap_or_else(|_| panic!("{name}: restore panicked"));
    assert!(result.is_err(), "{name}: corrupted snapshot was accepted");
    assert_eq!(
        ctx.snapshot(),
        live_before,
        "{name}: failed restore mutated the live context"
    );
}

#[test]
fn malformed_snapshot_structure_is_rejected_atomically() {
    assert_corrupt_snapshot_rejected("texture pixel length", |bytes, offsets| {
        write_u32(bytes, offsets.textures[0].pixels_len, 64);
    });
    assert_corrupt_snapshot_rejected("texture width", |bytes, offsets| {
        let offset = offsets.textures[0].width;
        let width = read_u32(bytes, offset);
        write_u32(bytes, offset, width + 1);
    });
    assert_corrupt_snapshot_rejected("texture layer count", |bytes, offsets| {
        let offset = offsets.textures[0].layers;
        let layers = read_u32(bytes, offset);
        write_u32(bytes, offset, layers + 1);
    });
    assert_corrupt_snapshot_rejected("framebuffer surface length", |bytes, offsets| {
        let offset = offsets.framebuffers[0].surface_len;
        let old = read_u32(bytes, offset) as usize;
        let new = old - 4;
        write_u32(bytes, offset, new as u32);
        // Remove the same four bytes so the rest of the stream stays aligned;
        // the restored surface is then structurally short.
        let data_start = offset + 4;
        bytes.drain(data_start + new..data_start + old);
    });
    assert_corrupt_snapshot_rejected("attachment layer", |bytes, offsets| {
        let attachment = offsets.framebuffers[1]
            .attachments
            .iter()
            .find(|attachment| bytes[attachment.present] == 1)
            .expect("framebuffer has an attachment");
        let layer = read_u32(bytes, attachment.layer);
        write_u32(bytes, attachment.layer, layer + 1);
    });
}

#[test]
fn truncated_snapshots_never_panic_or_partially_commit() {
    let (mut ctx, _, _) = validation_context();
    let valid = ctx.snapshot();
    for len in 0..valid.len() {
        let result = catch_unwind(AssertUnwindSafe(|| ctx.restore(&valid[..len])));
        let result = result.unwrap_or_else(|_| panic!("restore panicked at truncation {len}"));
        assert!(
            result.is_err(),
            "truncated snapshot was accepted at length {len}"
        );
    }
    assert_eq!(ctx.snapshot(), valid);
    assert!(ctx.restore(&valid).is_ok());
}

#[test]
fn corrupted_snapshot_cannot_poison_read_pixels() {
    // This is the regression form of the reported bug: a texture with a short
    // pixel buffer used to restore successfully and then panic on readback.
    let (mut ctx, _, framebuffer) = validation_context();
    let valid = ctx.snapshot();
    let offsets = parse_snapshot_offsets(&valid);
    let mut corrupted = valid.clone();
    write_u32(&mut corrupted, offsets.textures[0].pixels_len, 64);

    assert!(ctx.restore(&corrupted).is_err());
    ctx.bind_framebuffer(Some(framebuffer)).unwrap();

    let mut out = vec![0u8; 8 * 8 * 4];
    let read = catch_unwind(AssertUnwindSafe(|| ctx.read_pixels(0, 0, 8, 8, &mut out)))
        .expect("read_pixels panicked after a rejected restore");
    assert!(read.is_ok());
}

#[test]
fn context_dimension_mismatch_is_rejected_atomically() {
    let (w, h) = (8u32, 8u32);
    let mut ctx = Context::new(w, h).unwrap();
    ctx.set_viewport(0, 0, w, h).unwrap();
    let quad = ctx.create_buffer();
    ctx.buffer_data(quad, &quad_bytes(0.0, 0.0, 8.0, 8.0), Usage::Dynamic)
        .unwrap();
    let vao = ctx.create_vao();
    ctx.vertex_attrib(vao, 0, quad, 2, 8, 0, 0).unwrap();
    let program = ctx.create_program(BuiltinProgram::Solid);
    ctx.use_program(program).unwrap();
    let projection = ortho_pixels(w, h);
    ctx.uniform_mat4(Uniform::Mvp, &projection).unwrap();
    ctx.bind_vao(vao).unwrap();
    ctx.uniform_vec4(Uniform::Color, [1.0, 0.0, 0.0, 1.0])
        .unwrap();
    ctx.draw_arrays(Mode::Triangles, 0, 6).unwrap();

    let valid = ctx.snapshot();
    let mut corrupted = valid.clone();
    // Header layout: magic, version, context width, context height.
    write_u32(&mut corrupted, 8, 16);
    write_u32(&mut corrupted, 12, 16);

    ctx.clear(
        ClearMask::COLOR,
        [0.25, 0.5, 0.75, 1.0],
        0.25,
        7,
    )
    .unwrap();
    let live_before = ctx.snapshot();

    let restored = catch_unwind(AssertUnwindSafe(|| ctx.restore(&corrupted)))
        .expect("restore panicked for mismatched context dimensions");
    assert!(restored.is_err(), "mismatched context dimensions restored Ok");
    assert_eq!(
        ctx.snapshot(),
        live_before,
        "failed dimension restore mutated the live context"
    );

    // The default framebuffer must still match the live 8x8 context, so a
    // subsequent full-surface draw must not index past its backing store.
    let draw = catch_unwind(AssertUnwindSafe(|| {
        ctx.use_program(program)?;
        ctx.bind_vao(vao)?;
        ctx.uniform_vec4(Uniform::Color, [0.0, 1.0, 0.0, 1.0])?;
        ctx.draw_arrays(Mode::Triangles, 0, 6)
    }))
    .expect("draw panicked after a rejected dimension restore");
    assert!(draw.is_ok());
}


