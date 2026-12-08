//! Shared Checkers replay renderer for `tests/checkers.rs` and
//! `examples/checkers_parity.rs`.
//!
//! The scene is built once in GLES objects and replayed with instanced board
//! squares plus a procedural 16x16 sprite, matching the raster fixture.

use lodolite_gles::{
    ortho_pixels, BuiltinProgram, ClearMask, Context, Error, Mode, Uniform, Usage,
};

pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;

pub const EXPECTED_INITIAL: &str =
    "6c76c346c5d4cd8d096b0f9bbc1ea565673764351b2c8f01c67b570f7f1ebe85";
pub const EXPECTED_FIRST_MOVE: &str =
    "3836c92916ea3033f7de6bc6a5d0143a9f2440dc42961fedb291e30a16dd8f31";
pub const EXPECTED_SECOND_MOVE: &str =
    "0ae34bf74b49ec117c6b40c698e6dc686889c3e3ab17516b92001d60950667a3";

const MOVES: [(u32, u32); 3] = [(2, 5), (3, 4), (4, 3)];

pub struct Frames {
    pub initial: [u8; 32],
    pub first_move: [u8; 32],
    pub second_move: [u8; 32],
    pub tick_600: [u8; 32],
}

fn floats(values: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn color_bytes(color: [u8; 4]) -> [f32; 4] {
    [
        color[0] as f32 / 255.0,
        color[1] as f32 / 255.0,
        color[2] as f32 / 255.0,
        color[3] as f32 / 255.0,
    ]
}

fn square_color(col: u32, row: u32) -> [u8; 4] {
    if (col + row).is_multiple_of(2) {
        [0xe0, 0xc0, 0x80, 0xff]
    } else {
        [0x60, 0x40, 0x20, 0xff]
    }
}

fn make_instance_data() -> Vec<u8> {
    let mut values = Vec::with_capacity(64 * 6);
    for row in 0..8 {
        for col in 0..8 {
            values.push(col as f32 * 16.0);
            values.push(row as f32 * 16.0);
            let color = color_bytes(square_color(col, row));
            values.extend_from_slice(&color);
        }
    }
    floats(&values)
}

fn move_instance(col: u32, row: u32) -> Vec<u8> {
    let mut values = Vec::with_capacity(6);
    values.push(col as f32 * 16.0);
    values.push(row as f32 * 16.0);
    values.extend_from_slice(&color_bytes(square_color(col, row)));
    floats(&values)
}

fn sprite_offset(col: u32, row: u32) -> Vec<u8> {
    floats(&[col as f32 * 16.0, row as f32 * 16.0])
}

fn grab(ctx: &Context) -> Result<[u8; 32], Error> {
    let mut pixels = vec![0u8; WIDTH as usize * HEIGHT as usize * 4];
    ctx.read_pixels(0, 0, WIDTH, HEIGHT, &mut pixels)?;
    Ok(crate::sha256::sha256(&pixels))
}

struct Scene {
    solid: lodolite_gles::ProgramId,
    sprite: lodolite_gles::ProgramId,
    board_vao: lodolite_gles::VaoId,
    sprite_vao: lodolite_gles::VaoId,
    move_vao: lodolite_gles::VaoId,
    sprite_offset: lodolite_gles::BufferId,
    move_buffer: lodolite_gles::BufferId,
}

fn build(ctx: &mut Context) -> Result<Scene, Error> {
    let quad = floats(&[
        0.0, 0.0, 16.0, 0.0, 0.0, 16.0, // triangle 1
        0.0, 16.0, 16.0, 0.0, 16.0, 16.0, // triangle 2
    ]);
    let quad_buffer = ctx.create_buffer();
    ctx.buffer_data(quad_buffer, &quad, Usage::Static)?;

    let instance_buffer = ctx.create_buffer();
    ctx.buffer_data(instance_buffer, &make_instance_data(), Usage::Static)?;

    let sprite_buffer = ctx.create_buffer();
    ctx.buffer_data(sprite_buffer, &sprite_offset(MOVES[0].0, MOVES[0].1), Usage::Dynamic)?;

    let move_buffer = ctx.create_buffer();
    ctx.buffer_data(move_buffer, &move_instance(0, 0), Usage::Dynamic)?;

    let board_vao = ctx.create_vao();
    ctx.vertex_attrib(board_vao, 0, quad_buffer, 2, 8, 0, 0)?;
    ctx.vertex_attrib(board_vao, 2, instance_buffer, 2, 24, 0, 1)?;
    ctx.vertex_attrib(board_vao, 3, instance_buffer, 4, 24, 8, 1)?;

    let sprite_vao = ctx.create_vao();
    ctx.vertex_attrib(sprite_vao, 0, quad_buffer, 2, 8, 0, 0)?;
    ctx.vertex_attrib(sprite_vao, 1, quad_buffer, 2, 8, 0, 0)?;
    ctx.vertex_attrib(sprite_vao, 2, sprite_buffer, 2, 8, 0, 1)?;

    let move_vao = ctx.create_vao();
    ctx.vertex_attrib(move_vao, 0, quad_buffer, 2, 8, 0, 0)?;
    ctx.vertex_attrib(move_vao, 2, move_buffer, 2, 24, 0, 1)?;
    ctx.vertex_attrib(move_vao, 3, move_buffer, 4, 24, 8, 1)?;

    let projection = ortho_pixels(WIDTH, HEIGHT);
    let solid = ctx.create_program(BuiltinProgram::Solid);
    ctx.use_program(solid)?;
    ctx.uniform_mat4(Uniform::Mvp, &projection)?;

    let sprite = ctx.create_program(BuiltinProgram::Sprite);
    ctx.use_program(sprite)?;
    ctx.uniform_mat4(Uniform::Mvp, &projection)?;
    ctx.uniform_vec4(Uniform::Color, color_bytes([0xc0, 0x30, 0x30, 0xff]))?;

    Ok(Scene {
        solid,
        sprite,
        board_vao,
        sprite_vao,
        move_vao,
        sprite_offset: sprite_buffer,
        move_buffer,
    })
}

/// Render the fixture from a single context and return the digests at ticks
/// 0, 20, 40 and 600.
pub fn render_fixture() -> Result<Frames, Error> {
    let mut ctx = Context::new(WIDTH, HEIGHT)?;
    ctx.set_viewport(0, 0, WIDTH, HEIGHT)?;
    let scene = build(&mut ctx)?;

    ctx.bind_framebuffer(None)?;
    ctx.clear(
        ClearMask::COLOR,
        color_bytes([0x10, 0x10, 0x10, 0xff]),
        1.0,
        0,
    )?;

    // Tick 0: board plus the sprite at its initial square.
    ctx.use_program(scene.solid)?;
    ctx.bind_vao(scene.board_vao)?;
    ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 64)?;
    draw_sprite(&mut ctx, &scene)?;
    let initial = grab(&ctx)?;

    // Tick 20 and 40: repaint the previous square, then place the sprite.
    ctx.buffer_data(
        scene.move_buffer,
        &move_instance(MOVES[0].0, MOVES[0].1),
        Usage::Dynamic,
    )?;
    ctx.use_program(scene.solid)?;
    ctx.bind_vao(scene.move_vao)?;
    ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1)?;
    ctx.buffer_data(
        scene.sprite_offset,
        &sprite_offset(MOVES[1].0, MOVES[1].1),
        Usage::Dynamic,
    )?;
    draw_sprite(&mut ctx, &scene)?;
    let first_move = grab(&ctx)?;

    ctx.buffer_data(
        scene.move_buffer,
        &move_instance(MOVES[1].0, MOVES[1].1),
        Usage::Dynamic,
    )?;
    ctx.use_program(scene.solid)?;
    ctx.bind_vao(scene.move_vao)?;
    ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1)?;
    ctx.buffer_data(
        scene.sprite_offset,
        &sprite_offset(MOVES[2].0, MOVES[2].1),
        Usage::Dynamic,
    )?;
    draw_sprite(&mut ctx, &scene)?;
    let second_move = grab(&ctx)?;

    // No commands occur between tick 40 and tick 600.
    let tick_600 = grab(&ctx)?;

    Ok(Frames {
        initial,
        first_move,
        second_move,
        tick_600,
    })
}

fn draw_sprite(ctx: &mut Context, scene: &Scene) -> Result<(), Error> {
    ctx.use_program(scene.sprite)?;
    ctx.bind_vao(scene.sprite_vao)?;
    ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1)
}
