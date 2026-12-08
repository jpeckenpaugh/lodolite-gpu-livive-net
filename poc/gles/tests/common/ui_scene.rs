//! Shared M1b workload: a representative 1280x720 2D UI composite.
//!
//! A static "portal card" layer is rendered once into an offscreen
//! `Rgba8Srgb` framebuffer:
//!
//! * an opaque card panel;
//! * a stencil-clipped portal region with chamfered (rounded-ish) corners;
//! * a 4-layer `16x16` texture-array strip, one layer per tile;
//! * two overlapping translucent quads composited with `SrcAlpha` /
//!   `OneMinusSrcAlpha`.
//!
//! Two strategies then run the same 60-frame loop:
//!
//! * **A (cached)**: the static layer is built once; each frame composites the
//!   cached layer onto the default framebuffer and draws only the moving
//!   element.
//! * **B (direct)**: the full static layer is rebuilt into the offscreen
//!   framebuffer every frame before the same composite and moving element.
//!
//! Both strategies must produce byte-identical frames. A must use fewer draw
//! calls and fewer simulated cycles. The module also provides independent
//! pixel oracles (f64 sRGB transfer function) for the feature checks.

#![allow(dead_code)]

use lodolite_gles::{
    ortho_pixels, Attachment, BufferId, BuiltinProgram, ClearMask, Compare, Context, Counters,
    Error, Filter, Format, FramebufferId, Mode, ProgramId, StencilOp, TextureId, Uniform, Usage,
    VaoId, Wrap,
};

pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;
pub const FRAMES: u64 = 60;

// Card and portal geometry (pixels, top-left origin).
pub const CARD_X: u32 = 400;
pub const CARD_Y: u32 = 210;
pub const CARD_W: u32 = 480;
pub const CARD_H: u32 = 300;
pub const PORTAL_X: u32 = CARD_X + 40;
pub const PORTAL_Y: u32 = CARD_Y + 40;
pub const PORTAL_W: u32 = CARD_W - 80;
pub const PORTAL_H: u32 = CARD_H - 80;
pub const CHAMFER: u32 = 32;

pub const TILE_SIZE: u32 = 40;
pub const TILE_GAP: u32 = 10;
pub const ARRAY_LAYERS: u32 = 4;
pub const TILE_X0: u32 = PORTAL_X + (PORTAL_W - (ARRAY_LAYERS * TILE_SIZE + 3 * TILE_GAP)) / 2;
pub const TILE_Y: u32 = PORTAL_Y + 30;

pub const DYNAMIC_SIZE: u32 = 28;
pub const DYNAMIC_Y: u32 = CARD_Y + CARD_H - 36;

// Colours are linear RGBA, as stored by the pipeline.
pub const CLEAR_COLOR: [f32; 4] = [0.5, 0.5, 0.5, 1.0];
pub const CARD_COLOR: [f32; 4] = [0.10, 0.12, 0.16, 1.0];
pub const CONTENT_COLOR: [f32; 4] = [0.15, 0.35, 0.55, 1.0];
pub const BLEND_A_COLOR: [f32; 4] = [0.90, 0.30, 0.20, 0.6];
pub const BLEND_B_COLOR: [f32; 4] = [0.20, 0.60, 0.95, 0.5];
pub const DYNAMIC_COLOR: [f32; 4] = [1.0, 0.85, 0.20, 1.0];
pub const DEFAULT_CLEAR: [f32; 4] = [0.5, 0.5, 0.5, 1.0];

// Array content. The array texture is sRGB so these bytes survive the
// sRGB attachment encode/decode round trip.
pub const ARRAY_COLORS: [[u8; 4]; 4] = [
    [220, 60, 60, 255],
    [60, 220, 60, 255],
    [60, 60, 220, 255],
    [230, 230, 90, 255],
];

// Overlapping translucent quads.
pub const QUAD_A: (u32, u32, u32, u32) = (PORTAL_X + 50, PORTAL_Y + 120, 160, 90);
pub const QUAD_B: (u32, u32, u32, u32) = (PORTAL_X + 110, PORTAL_Y + 150, 160, 60);
pub const BLEND_PROBE: (u32, u32) = (QUAD_B.0 + QUAD_B.2 / 2, QUAD_B.1 + QUAD_B.3 / 2);

// Probe points.
pub const SRGB_PROBE: (u32, u32) = (0, 0);
pub const CLIP_OUTSIDE_PROBE: (u32, u32) = (PORTAL_X + 2, PORTAL_Y + 2);
pub const CLIP_INSIDE_PROBE: (u32, u32) = (PORTAL_X + 60, PORTAL_Y + 60);

/// The per-frame moving element rectangle for a tick.
pub fn dynamic_rect(frame: u64) -> (u32, u32, u32, u32) {
    let span = CARD_W - 2 * DYNAMIC_SIZE - 80;
    let x = CARD_X + 40 + ((frame * 8) % span as u64) as u32;
    (x, DYNAMIC_Y, DYNAMIC_SIZE, DYNAMIC_SIZE)
}

// ---------------------------------------------------------------------------
// f64 oracle helpers (independent of the crate's no_std f32 transfer function)
// ---------------------------------------------------------------------------

pub fn srgb_encode_channel_f64(value: f64) -> u8 {
    let value = value.clamp(0.0, 1.0);
    let encoded = if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0 + 0.5) as u8
}

pub fn srgb_decode_channel_f64(byte: u8) -> f64 {
    let value = byte as f64 / 255.0;
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_byte(value: f64) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn encode_srgb_rgba(linear: [f64; 4]) -> [u8; 4] {
    [
        srgb_encode_channel_f64(linear[0]),
        srgb_encode_channel_f64(linear[1]),
        srgb_encode_channel_f64(linear[2]),
        linear_byte(linear[3]),
    ]
}

fn decode_srgb_rgba(bytes: [u8; 4]) -> [f64; 4] {
    [
        srgb_decode_channel_f64(bytes[0]),
        srgb_decode_channel_f64(bytes[1]),
        srgb_decode_channel_f64(bytes[2]),
        bytes[3] as f64 / 255.0,
    ]
}

// ---------------------------------------------------------------------------
// Scene construction and drawing
// ---------------------------------------------------------------------------

pub struct UiScene {
    pub fbo: FramebufferId,
    pub layer_texture: TextureId,
    pub array_texture: TextureId,
    pub quad_buffer: BufferId,
    pub solid_vao: VaoId,
    pub tex_vao: VaoId,
    pub solid: ProgramId,
    pub textured: ProgramId,
    pub blit: ProgramId,
}

pub fn floats(values: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Interleaved position/UV quad: `(x, y, u, v)` with a `16` byte stride.
pub fn textured_quad_bytes(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<u8> {
    textured_quad_bytes_uv(x0, y0, x1, y1, 0.0, 0.0, 1.0, 1.0)
}

// Eight coordinates keep the test geometry readable; a struct would obscure it.
#[allow(clippy::too_many_arguments)]
fn textured_quad_bytes_uv(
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
    let mut values = Vec::with_capacity(verts.len() * 4);
    for (x, y, u, v) in verts {
        values.extend_from_slice(&[x, y, u, v]);
    }
    floats(&values)
}

fn triangle_bytes(a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> Vec<u8> {
    let mut values = Vec::with_capacity(12);
    for (x, y) in [a, b, c] {
        values.extend_from_slice(&[x, y, 0.0, 0.0]);
    }
    floats(&values)
}

fn array_layer_pixels(color: [u8; 4]) -> Vec<u8> {
    let mut data = Vec::with_capacity(16 * 16 * 4);
    for _ in 0..(16 * 16) {
        data.extend_from_slice(&color);
    }
    data
}

pub fn build_scene(ctx: &mut Context) -> Result<UiScene, Error> {
    let projection = ortho_pixels(WIDTH, HEIGHT);

    let quad_buffer = ctx.create_buffer();
    ctx.buffer_data(
        quad_buffer,
        &textured_quad_bytes(0.0, 0.0, 1.0, 1.0),
        Usage::Dynamic,
    )?;

    let solid_vao = ctx.create_vao();
    ctx.vertex_attrib(solid_vao, 0, quad_buffer, 2, 16, 0, 0)?;
    let tex_vao = ctx.create_vao();
    ctx.vertex_attrib(tex_vao, 0, quad_buffer, 2, 16, 0, 0)?;
    ctx.vertex_attrib(tex_vao, 1, quad_buffer, 2, 16, 8, 0)?;

    let solid = ctx.create_program(BuiltinProgram::Solid);
    ctx.use_program(solid)?;
    ctx.uniform_mat4(Uniform::Mvp, &projection)?;
    ctx.uniform_vec4(Uniform::Color, [1.0, 1.0, 1.0, 1.0])?;

    let textured = ctx.create_program(BuiltinProgram::Textured);
    ctx.use_program(textured)?;
    ctx.uniform_mat4(Uniform::Mvp, &projection)?;
    ctx.uniform_vec4(Uniform::Color, [1.0, 1.0, 1.0, 1.0])?;

    let blit = ctx.create_program(BuiltinProgram::Blit);
    ctx.use_program(blit)?;
    ctx.uniform_mat4(Uniform::Mvp, &projection)?;
    ctx.uniform_vec4(Uniform::Color, [1.0, 1.0, 1.0, 1.0])?;

    let layer_texture = ctx.create_texture_2d(WIDTH, HEIGHT, Format::Rgba8Srgb);
    ctx.sampler(
        layer_texture,
        Filter::Linear,
        Filter::Linear,
        Wrap::ClampToEdge,
    )?;

    let array_texture = ctx.create_texture_2d_array(16, 16, ARRAY_LAYERS, Format::Rgba8Srgb);
    for (layer, color) in ARRAY_COLORS.iter().enumerate() {
        ctx.texture_sub_image(
            array_texture,
            0,
            layer as u32,
            0,
            0,
            16,
            16,
            &array_layer_pixels(*color),
        )?;
    }
    ctx.sampler(
        array_texture,
        Filter::Nearest,
        Filter::Nearest,
        Wrap::ClampToEdge,
    )?;

    let fbo = ctx.create_framebuffer();
    ctx.framebuffer_texture_2d(fbo, Attachment::Color0, layer_texture, 0, 0)?;

    Ok(UiScene {
        fbo,
        layer_texture,
        array_texture,
        quad_buffer,
        solid_vao,
        tex_vao,
        solid,
        textured,
        blit,
    })
}

fn draw_solid(
    ctx: &mut Context,
    scene: &UiScene,
    bytes: &[u8],
    color: [f32; 4],
) -> Result<(), Error> {
    ctx.use_program(scene.solid)?;
    ctx.bind_vao(scene.solid_vao)?;
    ctx.buffer_data(scene.quad_buffer, bytes, Usage::Dynamic)?;
    ctx.uniform_vec4(Uniform::Color, color)?;
    ctx.draw_arrays(Mode::Triangles, 0, 6)
}

fn draw_stencil_triangle(ctx: &mut Context, scene: &UiScene, bytes: &[u8]) -> Result<(), Error> {
    ctx.use_program(scene.solid)?;
    ctx.bind_vao(scene.solid_vao)?;
    ctx.buffer_data(scene.quad_buffer, bytes, Usage::Dynamic)?;
    ctx.draw_arrays(Mode::Triangles, 0, 3)
}

fn draw_textured_tile(
    ctx: &mut Context,
    scene: &UiScene,
    x: f32,
    y: f32,
    layer: u32,
) -> Result<(), Error> {
    let size = TILE_SIZE as f32;
    ctx.use_program(scene.textured)?;
    ctx.bind_vao(scene.tex_vao)?;
    ctx.bind_texture(0, Some(scene.array_texture))?;
    ctx.buffer_data(
        scene.quad_buffer,
        &textured_quad_bytes(x, y, x + size, y + size),
        Usage::Dynamic,
    )?;
    ctx.uniform_vec4(Uniform::Layer, [layer as f32, 0.0, 0.0, 0.0])?;
    ctx.draw_arrays(Mode::Triangles, 0, 6)
}

/// Render the complete static portal card into the offscreen sRGB FBO.
pub fn render_static_layer(ctx: &mut Context, scene: &UiScene) -> Result<(), Error> {
    ctx.bind_framebuffer(Some(scene.fbo))?;
    ctx.set_viewport(0, 0, WIDTH, HEIGHT)?;
    ctx.set_scissor_test(false);
    ctx.set_blend(false);
    ctx.set_stencil_test(false);
    ctx.color_mask([true; 4]);
    ctx.clear(ClearMask::ALL, CLEAR_COLOR, 1.0, 0)?;

    // Opaque card panel.
    draw_solid(
        ctx,
        scene,
        &textured_quad_bytes(
            CARD_X as f32,
            CARD_Y as f32,
            (CARD_X + CARD_W) as f32,
            (CARD_Y + CARD_H) as f32,
        ),
        CARD_COLOR,
    )?;

    // Stencil mask: rectangle plus four chamfer cuts.
    ctx.color_mask([false; 4]);
    ctx.set_stencil_test(true);
    ctx.stencil_write_mask(0xff);
    ctx.stencil_func(Compare::Always, 1, 0xff);
    ctx.stencil_op(StencilOp::Keep, StencilOp::Keep, StencilOp::Replace);
    draw_solid(
        ctx,
        scene,
        &textured_quad_bytes(
            PORTAL_X as f32,
            PORTAL_Y as f32,
            (PORTAL_X + PORTAL_W) as f32,
            (PORTAL_Y + PORTAL_H) as f32,
        ),
        CARD_COLOR,
    )?;

    let px = PORTAL_X as f32;
    let py = PORTAL_Y as f32;
    let pw = PORTAL_W as f32;
    let ph = PORTAL_H as f32;
    let ch = CHAMFER as f32;
    ctx.stencil_op(StencilOp::Keep, StencilOp::Keep, StencilOp::Zero);
    for corner in [
        [(px, py), (px + ch, py), (px, py + ch)],
        [(px + pw, py), (px + pw - ch, py), (px + pw, py + ch)],
        [
            (px + pw, py + ph),
            (px + pw - ch, py + ph),
            (px + pw, py + ph - ch),
        ],
        [(px, py + ph), (px + ch, py + ph), (px, py + ph - ch)],
    ] {
        draw_stencil_triangle(ctx, scene, &triangle_bytes(corner[0], corner[1], corner[2]))?;
    }

    // Clipped portal content.
    ctx.stencil_func(Compare::Equal, 1, 0xff);
    ctx.stencil_op(StencilOp::Keep, StencilOp::Keep, StencilOp::Keep);
    ctx.color_mask([true; 4]);
    draw_solid(
        ctx,
        scene,
        &textured_quad_bytes(px, py, px + pw, py + ph),
        CONTENT_COLOR,
    )?;

    // Texture-array strip, one sRGB layer per tile.
    for layer in 0..ARRAY_LAYERS {
        let x = TILE_X0 + layer * (TILE_SIZE + TILE_GAP);
        draw_textured_tile(ctx, scene, x as f32, TILE_Y as f32, layer)?;
    }

    // Overlapping translucent elements (blend is enabled only here).
    ctx.set_blend(true);
    ctx.blend_func(
        lodolite_gles::BlendFactor::SrcAlpha,
        lodolite_gles::BlendFactor::OneMinusSrcAlpha,
    );
    let (ax, ay, aw, ah) = QUAD_A;
    draw_solid(
        ctx,
        scene,
        &textured_quad_bytes(ax as f32, ay as f32, (ax + aw) as f32, (ay + ah) as f32),
        BLEND_A_COLOR,
    )?;
    let (bx, by, bw, bh) = QUAD_B;
    draw_solid(
        ctx,
        scene,
        &textured_quad_bytes(bx as f32, by as f32, (bx + bw) as f32, (by + bh) as f32),
        BLEND_B_COLOR,
    )?;

    ctx.set_blend(false);
    ctx.set_stencil_test(false);
    ctx.color_mask([true; 4]);
    Ok(())
}

fn composite_layer(ctx: &mut Context, scene: &UiScene) -> Result<(), Error> {
    ctx.bind_framebuffer(None)?;
    ctx.set_viewport(0, 0, WIDTH, HEIGHT)?;
    ctx.set_scissor_test(false);
    ctx.set_blend(false);
    ctx.set_stencil_test(false);
    ctx.color_mask([true; 4]);
    ctx.clear(ClearMask::COLOR, DEFAULT_CLEAR, 1.0, 0)?;

    ctx.use_program(scene.blit)?;
    ctx.bind_vao(scene.tex_vao)?;
    ctx.bind_texture(0, Some(scene.layer_texture))?;
    // Composite the cached card region 1:1. Linear filtering is configured on
    // the layer texture, so at texel centres this is an exact copy.
    ctx.buffer_data(
        scene.quad_buffer,
        &textured_quad_bytes_uv(
            CARD_X as f32,
            CARD_Y as f32,
            (CARD_X + CARD_W) as f32,
            (CARD_Y + CARD_H) as f32,
            CARD_X as f32 / WIDTH as f32,
            CARD_Y as f32 / HEIGHT as f32,
            (CARD_X + CARD_W) as f32 / WIDTH as f32,
            (CARD_Y + CARD_H) as f32 / HEIGHT as f32,
        ),
        Usage::Dynamic,
    )?;
    ctx.draw_arrays(Mode::Triangles, 0, 6)
}

fn draw_dynamic(ctx: &mut Context, scene: &UiScene, frame: u64) -> Result<(), Error> {
    let (x, y, w, h) = dynamic_rect(frame);
    draw_solid(
        ctx,
        scene,
        &textured_quad_bytes(x as f32, y as f32, (x + w) as f32, (y + h) as f32),
        DYNAMIC_COLOR,
    )
}

// ---------------------------------------------------------------------------
// Strategy runners
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct StrategyRun {
    pub frames: u64,
    pub render_ns: u128,
    pub counters: Counters,
    pub final_frame: Vec<u8>,
}

fn counter_delta(after: Counters, before: Counters) -> Counters {
    Counters {
        draws: after.draws.saturating_sub(before.draws),
        vertices: after.vertices.saturating_sub(before.vertices),
        fragments: after.fragments.saturating_sub(before.fragments),
        primitive_tests: after.primitive_tests.saturating_sub(before.primitive_tests),
        texture_samples: after.texture_samples.saturating_sub(before.texture_samples),
        bytes_written: after.bytes_written.saturating_sub(before.bytes_written),
        simulated_cycles: after
            .simulated_cycles
            .saturating_sub(before.simulated_cycles),
    }
}

pub fn read_bound(ctx: &Context) -> Result<Vec<u8>, Error> {
    let mut out = vec![0u8; WIDTH as usize * HEIGHT as usize * 4];
    ctx.read_pixels(0, 0, WIDTH, HEIGHT, &mut out)?;
    Ok(out)
}

pub fn pixel_at(frame: &[u8], x: u32, y: u32) -> [u8; 4] {
    let index = ((y * WIDTH + x) * 4) as usize;
    [
        frame[index],
        frame[index + 1],
        frame[index + 2],
        frame[index + 3],
    ]
}

fn run_with<F>(frames: u64, mut frame_fn: F) -> Result<StrategyRun, Error>
where
    F: FnMut(&mut Context, &UiScene, u64) -> Result<(), Error>,
{
    let mut ctx = Context::new(WIDTH, HEIGHT)?;
    ctx.set_viewport(0, 0, WIDTH, HEIGHT)?;
    let scene = build_scene(&mut ctx)?;
    let before = ctx.counters();
    let mut render_ns = 0u128;
    for frame in 0..frames {
        let started = std::time::Instant::now();
        frame_fn(&mut ctx, &scene, frame)?;
        render_ns += started.elapsed().as_nanos();
    }
    let counters = counter_delta(ctx.counters(), before);
    ctx.bind_framebuffer(None)?;
    let final_frame = read_bound(&ctx)?;
    Ok(StrategyRun {
        frames,
        render_ns,
        counters,
        final_frame,
    })
}

/// Strategy A: build the static layer once, then composite it each frame.
pub fn run_cached(frames: u64) -> Result<StrategyRun, Error> {
    let mut ctx = Context::new(WIDTH, HEIGHT)?;
    ctx.set_viewport(0, 0, WIDTH, HEIGHT)?;
    let scene = build_scene(&mut ctx)?;
    // The one-off static build is intentionally outside the timed loop and the
    // counter window; it is what the direct strategy repeats every frame.
    render_static_layer(&mut ctx, &scene)?;
    let before = ctx.counters();
    let mut render_ns = 0u128;
    for frame in 0..frames {
        let started = std::time::Instant::now();
        composite_layer(&mut ctx, &scene)?;
        draw_dynamic(&mut ctx, &scene, frame)?;
        render_ns += started.elapsed().as_nanos();
    }
    let counters = counter_delta(ctx.counters(), before);
    ctx.bind_framebuffer(None)?;
    let final_frame = read_bound(&ctx)?;
    Ok(StrategyRun {
        frames,
        render_ns,
        counters,
        final_frame,
    })
}

/// Strategy B: rebuild the full static layer every frame.
pub fn run_direct(frames: u64) -> Result<StrategyRun, Error> {
    run_with(frames, |ctx, scene, frame| {
        render_static_layer(ctx, scene)?;
        composite_layer(ctx, scene)?;
        draw_dynamic(ctx, scene, frame)
    })
}

/// Counters consumed by exactly one static-layer render (no composite).
pub fn static_layer_counters() -> Result<Counters, Error> {
    let mut ctx = Context::new(WIDTH, HEIGHT)?;
    ctx.set_viewport(0, 0, WIDTH, HEIGHT)?;
    let scene = build_scene(&mut ctx)?;
    let before = ctx.counters();
    render_static_layer(&mut ctx, &scene)?;
    Ok(counter_delta(ctx.counters(), before))
}

// ---------------------------------------------------------------------------
// Feature probes
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Check {
    pub name: &'static str,
    pub x: u32,
    pub y: u32,
    pub observed: [u8; 4],
    pub expected: [u8; 4],
    pub tolerance: u8,
}

impl Check {
    pub fn pass(&self) -> bool {
        self.observed
            .iter()
            .zip(self.expected.iter())
            .all(|(observed, expected)| observed.abs_diff(*expected) <= self.tolerance)
    }
}

fn expected_blend_pixel() -> [u8; 4] {
    // Start from the stored content backdrop, exactly as the pipeline does.
    let stored = encode_srgb_rgba([
        CONTENT_COLOR[0] as f64,
        CONTENT_COLOR[1] as f64,
        CONTENT_COLOR[2] as f64,
        CONTENT_COLOR[3] as f64,
    ]);
    let mut dst = decode_srgb_rgba(stored);

    for source in [BLEND_A_COLOR, BLEND_B_COLOR] {
        let alpha = source[3] as f64;
        let mut out = [0.0f64; 4];
        for channel in 0..3 {
            out[channel] = source[channel] as f64 * alpha + dst[channel] * (1.0 - alpha);
        }
        out[3] = alpha * alpha + dst[3] * (1.0 - alpha);
        let stored = encode_srgb_rgba(out);
        dst = decode_srgb_rgba(stored);
    }
    encode_srgb_rgba(dst)
}

fn expected_linear(value: [f32; 4]) -> [u8; 4] {
    [
        linear_byte(value[0] as f64),
        linear_byte(value[1] as f64),
        linear_byte(value[2] as f64),
        linear_byte(value[3] as f64),
    ]
}

pub fn expected_srgb(value: [f32; 4]) -> [u8; 4] {
    encode_srgb_rgba([
        value[0] as f64,
        value[1] as f64,
        value[2] as f64,
        value[3] as f64,
    ])
}

/// Render the static layer, read the FBO, composite it, and return the
/// independent-oracle checks for the five admitted features.
pub fn static_probe_checks() -> Result<Vec<Check>, Error> {
    let mut ctx = Context::new(WIDTH, HEIGHT)?;
    ctx.set_viewport(0, 0, WIDTH, HEIGHT)?;
    let scene = build_scene(&mut ctx)?;
    render_static_layer(&mut ctx, &scene)?;
    let fbo_frame = read_bound(&ctx)?;

    composite_layer(&mut ctx, &scene)?;
    let composite_frame = read_bound(&ctx)?;

    let mut checks = Vec::new();
    let (sx, sy) = SRGB_PROBE;
    checks.push(Check {
        name: "srgb_encode_known_pixel",
        x: sx,
        y: sy,
        observed: pixel_at(&fbo_frame, sx, sy),
        expected: expected_srgb(CLEAR_COLOR),
        tolerance: 0,
    });
    checks.push(Check {
        name: "fbo_round_trip_decode",
        x: sx,
        y: sy,
        observed: pixel_at(&composite_frame, sx, sy),
        expected: expected_linear(CLEAR_COLOR),
        tolerance: 1,
    });

    let (ix, iy) = CLIP_INSIDE_PROBE;
    checks.push(Check {
        name: "fbo_round_trip_content",
        x: ix,
        y: iy,
        observed: pixel_at(&composite_frame, ix, iy),
        expected: expected_linear(CONTENT_COLOR),
        tolerance: 1,
    });

    for (layer, color) in ARRAY_COLORS.iter().enumerate() {
        let x = TILE_X0 + layer as u32 * (TILE_SIZE + TILE_GAP) + TILE_SIZE / 2;
        let y = TILE_Y + TILE_SIZE / 2;
        checks.push(Check {
            name: match layer {
                0 => "array_layer_0",
                1 => "array_layer_1",
                2 => "array_layer_2",
                _ => "array_layer_3",
            },
            x,
            y,
            observed: pixel_at(&fbo_frame, x, y),
            expected: *color,
            tolerance: 1,
        });
    }

    let (ox, oy) = CLIP_OUTSIDE_PROBE;
    checks.push(Check {
        name: "stencil_clip_outside",
        x: ox,
        y: oy,
        observed: pixel_at(&fbo_frame, ox, oy),
        expected: expected_srgb(CARD_COLOR),
        tolerance: 1,
    });
    checks.push(Check {
        name: "stencil_clip_inside",
        x: ix,
        y: iy,
        observed: pixel_at(&fbo_frame, ix, iy),
        expected: expected_srgb(CONTENT_COLOR),
        tolerance: 1,
    });

    let (bx, by) = BLEND_PROBE;
    checks.push(Check {
        name: "blend_overlap",
        x: bx,
        y: by,
        observed: pixel_at(&fbo_frame, bx, by),
        expected: expected_blend_pixel(),
        tolerance: 1,
    });

    Ok(checks)
}
