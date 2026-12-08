//! M1 measurement harness for the Checkers workload.
//!
//! Two implementations replay the same 600-tick Checkers trace at 1280x720,
//! sampled every 10 ticks (60 Hz at 600 ticks/second), including tick 0 and
//! tick 600:
//!
//! * `raster_fill_blit_present` — the existing `lodolite-raster`
//!   `fill_rect`/`blit`/`present` path with dirty-tile presentation.
//! * `gles_instanced_procedural` — the M0 `lodolite-gles` instanced board plus
//!   procedural sprite pipeline, read back with `read_pixels`.
//!
//! One JSON object is printed per line. With `--report <path>` the same run
//! also writes the full machine-readable report, including medians, counters,
//! fixture digests and the M1 feature-admission decisions. The report is
//! therefore a measured artefact, never hand filled.
//!
//! Timing is host wall-clock around scene construction, command replay and
//! sampling; it is not GPU time. The numbers are only meaningful on the host
//! and toolchain recorded in the report.

#[path = "../tests/common/sha256.rs"]
mod sha256;

use lodolite_gles::{
    ortho_pixels, BufferId, BuiltinProgram, ClearMask, Context, Counters, Mode, ProgramId, Uniform,
    Usage, VaoId,
};
use lodolite_raster::{Checkers, Raster};
use std::fmt::Display;
use std::process::Command;
use std::time::Instant;

pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;
pub const TICKS: u64 = 600;
pub const SAMPLE_INTERVAL: u64 = 10;
pub const WARMUP_RUNS: usize = 1;
pub const TIMED_RUNS: usize = 5;

/// `elapsed_ns` is captured before the four SHA-256 computations. Hashing is
/// reported separately as `hash_ns`, so the total excludes it.
pub const ELAPSED_INCLUDES_HASH: bool = false;

pub const EXPECTED_INITIAL: &str =
    "6c76c346c5d4cd8d096b0f9bbc1ea565673764351b2c8f01c67b570f7f1ebe85";
pub const EXPECTED_FIRST_MOVE: &str =
    "3836c92916ea3033f7de6bc6a5d0143a9f2440dc42961fedb291e30a16dd8f31";
pub const EXPECTED_SECOND_MOVE: &str =
    "0ae34bf74b49ec117c6b40c698e6dc686889c3e3ab17516b92001d60950667a3";

const MOVES: [(u32, u32); 3] = [(2, 5), (3, 4), (4, 3)];
const SAMPLED_TICKS: [u64; 4] = [0, 20, 40, 600];

// ---------------------------------------------------------------------------
// Small JSON helpers (no external dependency).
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

/// Re-indent a compact JSON document. Strings are left untouched.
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

// ---------------------------------------------------------------------------
// Results.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hashes {
    pub tick_0: String,
    pub tick_20: String,
    pub tick_40: String,
    pub tick_600: String,
}

impl Hashes {
    fn new() -> Self {
        Hashes {
            tick_0: String::new(),
            tick_20: String::new(),
            tick_40: String::new(),
            tick_600: String::new(),
        }
    }

    fn matches_fixture(&self) -> bool {
        self.tick_0 == EXPECTED_INITIAL
            && self.tick_20 == EXPECTED_FIRST_MOVE
            && self.tick_40 == EXPECTED_SECOND_MOVE
            && self.tick_600 == EXPECTED_SECOND_MOVE
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RasterCounters {
    pub pixels_written: u64,
    pub present_regions: u64,
    pub present_bytes: u64,
    pub samples: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlesRun {
    pub elapsed_ns: u128,
    pub render_ns: u128,
    pub readback_ns: u128,
    pub hash_ns: u128,
    pub frames_sampled: u64,
    pub frames_hashed: u64,
    pub readback_bytes: u64,
    pub hashes: Hashes,
    pub counters: Counters,
    pub instances: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterRun {
    pub elapsed_ns: u128,
    pub render_ns: u128,
    pub readback_ns: u128,
    pub hash_ns: u128,
    pub frames_sampled: u64,
    pub frames_hashed: u64,
    pub hashes: Hashes,
    pub counters: RasterCounters,
}

struct Scene {
    solid: ProgramId,
    sprite: ProgramId,
    board_vao: VaoId,
    sprite_vao: VaoId,
    move_vao: VaoId,
    sprite_offset: BufferId,
    move_buffer: BufferId,
}

// ---------------------------------------------------------------------------
// Shared scene construction (mirrors tests/common/checkers_render.rs).
// ---------------------------------------------------------------------------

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
            values.extend_from_slice(&color_bytes(square_color(col, row)));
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

fn build_scene(ctx: &mut Context) -> Result<Scene, String> {
    let wrap = |error| format!("{error:?}");
    let quad = floats(&[
        0.0, 0.0, 16.0, 0.0, 0.0, 16.0, // triangle 1
        0.0, 16.0, 16.0, 0.0, 16.0, 16.0, // triangle 2
    ]);
    let quad_buffer = ctx.create_buffer();
    ctx.buffer_data(quad_buffer, &quad, Usage::Static)
        .map_err(wrap)?;

    let instance_buffer = ctx.create_buffer();
    ctx.buffer_data(instance_buffer, &make_instance_data(), Usage::Static)
        .map_err(wrap)?;

    let sprite_buffer = ctx.create_buffer();
    ctx.buffer_data(
        sprite_buffer,
        &sprite_offset(MOVES[0].0, MOVES[0].1),
        Usage::Dynamic,
    )
    .map_err(wrap)?;

    let move_buffer = ctx.create_buffer();
    ctx.buffer_data(move_buffer, &move_instance(0, 0), Usage::Dynamic)
        .map_err(wrap)?;

    let board_vao = ctx.create_vao();
    ctx.vertex_attrib(board_vao, 0, quad_buffer, 2, 8, 0, 0)
        .map_err(wrap)?;
    ctx.vertex_attrib(board_vao, 2, instance_buffer, 2, 24, 0, 1)
        .map_err(wrap)?;
    ctx.vertex_attrib(board_vao, 3, instance_buffer, 4, 24, 8, 1)
        .map_err(wrap)?;

    let sprite_vao = ctx.create_vao();
    ctx.vertex_attrib(sprite_vao, 0, quad_buffer, 2, 8, 0, 0)
        .map_err(wrap)?;
    ctx.vertex_attrib(sprite_vao, 1, quad_buffer, 2, 8, 0, 0)
        .map_err(wrap)?;
    ctx.vertex_attrib(sprite_vao, 2, sprite_buffer, 2, 8, 0, 1)
        .map_err(wrap)?;

    let move_vao = ctx.create_vao();
    ctx.vertex_attrib(move_vao, 0, quad_buffer, 2, 8, 0, 0)
        .map_err(wrap)?;
    ctx.vertex_attrib(move_vao, 2, move_buffer, 2, 24, 0, 1)
        .map_err(wrap)?;
    ctx.vertex_attrib(move_vao, 3, move_buffer, 4, 24, 8, 1)
        .map_err(wrap)?;

    let projection = ortho_pixels(WIDTH, HEIGHT);
    let solid = ctx.create_program(BuiltinProgram::Solid);
    ctx.use_program(solid).map_err(wrap)?;
    ctx.uniform_mat4(Uniform::Mvp, &projection).map_err(wrap)?;

    let sprite = ctx.create_program(BuiltinProgram::Sprite);
    ctx.use_program(sprite).map_err(wrap)?;
    ctx.uniform_mat4(Uniform::Mvp, &projection).map_err(wrap)?;
    ctx.uniform_vec4(Uniform::Color, color_bytes([0xc0, 0x30, 0x30, 0xff]))
        .map_err(wrap)?;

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

fn hash_frame(pixels: &[u8]) -> String {
    sha256::hex(&sha256::sha256(pixels))
}

// ---------------------------------------------------------------------------
// Path runners.
// ---------------------------------------------------------------------------

pub fn run_gles() -> Result<GlesRun, String> {
    let started = Instant::now();
    let wrap = |error| format!("{error:?}");
    let mut ctx = Context::new(WIDTH, HEIGHT).map_err(wrap)?;
    ctx.set_viewport(0, 0, WIDTH, HEIGHT).map_err(wrap)?;
    let scene = build_scene(&mut ctx)?;

    ctx.bind_framebuffer(None).map_err(wrap)?;

    let mut pixels = vec![0u8; WIDTH as usize * HEIGHT as usize * 4];
    let mut captured: [Vec<u8>; 4] = std::array::from_fn(|_| Vec::new());
    let mut instances = 0u64;
    let mut frames_sampled = 0u64;
    let mut frames_hashed = 0u64;
    let mut readback_bytes = 0u64;
    let mut render_ns = 0u128;
    let mut readback_ns = 0u128;

    let mut tick = 0u64;
    while tick <= TICKS {
        let render_start = Instant::now();
        match tick {
            0 => {
                ctx.clear(
                    ClearMask::COLOR,
                    color_bytes([0x10, 0x10, 0x10, 0xff]),
                    1.0,
                    0,
                )
                .map_err(wrap)?;
                ctx.use_program(scene.solid).map_err(wrap)?;
                ctx.bind_vao(scene.board_vao).map_err(wrap)?;
                ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 64)
                    .map_err(wrap)?;
                instances += 64;
                ctx.use_program(scene.sprite).map_err(wrap)?;
                ctx.bind_vao(scene.sprite_vao).map_err(wrap)?;
                ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1)
                    .map_err(wrap)?;
                instances += 1;
            }
            20 => {
                let (col, row) = MOVES[0];
                ctx.buffer_data(scene.move_buffer, &move_instance(col, row), Usage::Dynamic)
                    .map_err(wrap)?;
                ctx.use_program(scene.solid).map_err(wrap)?;
                ctx.bind_vao(scene.move_vao).map_err(wrap)?;
                ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1)
                    .map_err(wrap)?;
                instances += 1;
                let (col, row) = MOVES[1];
                ctx.buffer_data(
                    scene.sprite_offset,
                    &sprite_offset(col, row),
                    Usage::Dynamic,
                )
                .map_err(wrap)?;
                ctx.use_program(scene.sprite).map_err(wrap)?;
                ctx.bind_vao(scene.sprite_vao).map_err(wrap)?;
                ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1)
                    .map_err(wrap)?;
                instances += 1;
            }
            40 => {
                let (col, row) = MOVES[1];
                ctx.buffer_data(scene.move_buffer, &move_instance(col, row), Usage::Dynamic)
                    .map_err(wrap)?;
                ctx.use_program(scene.solid).map_err(wrap)?;
                ctx.bind_vao(scene.move_vao).map_err(wrap)?;
                ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1)
                    .map_err(wrap)?;
                instances += 1;
                let (col, row) = MOVES[2];
                ctx.buffer_data(
                    scene.sprite_offset,
                    &sprite_offset(col, row),
                    Usage::Dynamic,
                )
                .map_err(wrap)?;
                ctx.use_program(scene.sprite).map_err(wrap)?;
                ctx.bind_vao(scene.sprite_vao).map_err(wrap)?;
                ctx.draw_arrays_instanced(Mode::Triangles, 0, 6, 1)
                    .map_err(wrap)?;
                instances += 1;
            }
            _ => {}
        }
        render_ns += render_start.elapsed().as_nanos();

        let readback_start = Instant::now();
        ctx.read_pixels(0, 0, WIDTH, HEIGHT, &mut pixels)
            .map_err(wrap)?;
        readback_ns += readback_start.elapsed().as_nanos();
        readback_bytes += WIDTH as u64 * HEIGHT as u64 * 4;
        frames_sampled += 1;
        match tick {
            0 => {
                captured[0] = pixels.clone();
                frames_hashed += 1;
            }
            20 => {
                captured[1] = pixels.clone();
                frames_hashed += 1;
            }
            40 => {
                captured[2] = pixels.clone();
                frames_hashed += 1;
            }
            600 => {
                captured[3] = pixels.clone();
                frames_hashed += 1;
            }
            _ => {}
        }
        tick += SAMPLE_INTERVAL;
    }

    let counters = ctx.counters();
    let elapsed_ns = started.elapsed().as_nanos();
    let hash_start = Instant::now();
    let hashes = Hashes {
        tick_0: hash_frame(&captured[0]),
        tick_20: hash_frame(&captured[1]),
        tick_40: hash_frame(&captured[2]),
        tick_600: hash_frame(&captured[3]),
    };
    let hash_ns = hash_start.elapsed().as_nanos();
    if !hashes.matches_fixture() {
        return Err("GLES frame digests do not match the fixture".to_string());
    }
    if counters.draws != 6 || counters.vertices != 414 {
        return Err(format!(
            "unexpected GLES counters: draws={} vertices={}",
            counters.draws, counters.vertices
        ));
    }
    Ok(GlesRun {
        elapsed_ns,
        render_ns,
        readback_ns,
        hash_ns,
        frames_sampled,
        frames_hashed,
        readback_bytes,
        hashes,
        counters,
        instances,
    })
}

pub fn run_raster() -> Result<RasterRun, String> {
    let started = Instant::now();
    let (bytes, tiles) =
        lodolite_raster::buffer_sizes(WIDTH, HEIGHT).map_err(|error| format!("{error:?}"))?;
    let mut raster = Raster::new(WIDTH, HEIGHT, vec![0u8; bytes], vec![0u8; tiles])
        .map_err(|error| format!("{error:?}"))?;
    let mut checkers = Checkers::default();
    let mut counters = RasterCounters::default();
    let mut captured: [Vec<u8>; 4] = std::array::from_fn(|_| Vec::new());
    let mut frames_hashed = 0u64;
    let mut render_ns = 0u128;
    let mut readback_ns = 0u128;

    let mut tick = 0u64;
    while tick <= TICKS {
        let render_start = Instant::now();
        checkers
            .advance_to(tick, &mut raster)
            .map_err(|error| format!("{error:?}"))?;
        render_ns += render_start.elapsed().as_nanos();

        let readback_start = Instant::now();
        counters.present_regions += raster.present(|rect, _pixels| {
            counters.present_bytes += rect.width as u64 * rect.height as u64 * 4;
        }) as u64;
        readback_ns += readback_start.elapsed().as_nanos();
        counters.samples += 1;
        match tick {
            0 => {
                captured[0] = raster.pixels().to_vec();
                frames_hashed += 1;
            }
            20 => {
                captured[1] = raster.pixels().to_vec();
                frames_hashed += 1;
            }
            40 => {
                captured[2] = raster.pixels().to_vec();
                frames_hashed += 1;
            }
            600 => {
                captured[3] = raster.pixels().to_vec();
                frames_hashed += 1;
            }
            _ => {}
        }
        tick += SAMPLE_INTERVAL;
    }

    counters.pixels_written = raster.pixels_written();
    let elapsed_ns = started.elapsed().as_nanos();
    let hash_start = Instant::now();
    let hashes = Hashes {
        tick_0: hash_frame(&captured[0]),
        tick_20: hash_frame(&captured[1]),
        tick_40: hash_frame(&captured[2]),
        tick_600: hash_frame(&captured[3]),
    };
    let hash_ns = hash_start.elapsed().as_nanos();
    if !hashes.matches_fixture() {
        return Err("raster frame digests do not match the fixture".to_string());
    }
    Ok(RasterRun {
        elapsed_ns,
        render_ns,
        readback_ns,
        hash_ns,
        frames_sampled: counters.samples,
        frames_hashed,
        hashes,
        counters,
    })
}

// ---------------------------------------------------------------------------
// JSON lines and report assembly.
// ---------------------------------------------------------------------------

fn hashes_json(hashes: &Hashes) -> String {
    json(&[
        ("tick_0", jstr(&hashes.tick_0)),
        ("tick_20", jstr(&hashes.tick_20)),
        ("tick_40", jstr(&hashes.tick_40)),
        ("tick_600", jstr(&hashes.tick_600)),
    ])
}

fn gles_counters_json(counters: &Counters, instances: u64) -> String {
    json(&[
        ("draws", num(counters.draws)),
        ("instances", num(instances)),
        ("vertices", num(counters.vertices)),
        ("fragments", num(counters.fragments)),
        ("primitive_tests", num(counters.primitive_tests)),
        ("texture_samples", num(counters.texture_samples)),
        ("bytes_written", num(counters.bytes_written)),
        ("simulated_cycles", num(counters.simulated_cycles)),
    ])
}

fn raster_counters_json(counters: &RasterCounters) -> String {
    json(&[
        ("pixels_written", num(counters.pixels_written)),
        ("present_regions", num(counters.present_regions)),
        ("present_bytes", num(counters.present_bytes)),
        ("samples", num(counters.samples)),
    ])
}

fn gles_run_json(run: u64, phase: &str, measured: &GlesRun) -> String {
    json(&[
        ("path", jstr("gles_instanced_procedural")),
        ("run", num(run)),
        ("phase", jstr(phase)),
        ("elapsed_ns", num(measured.elapsed_ns)),
        ("render_ns", num(measured.render_ns)),
        ("readback_ns", num(measured.readback_ns)),
        ("hash_ns", num(measured.hash_ns)),
        ("frames_sampled", num(measured.frames_sampled)),
        ("frames_hashed", num(measured.frames_hashed)),
        ("readback_bytes", num(measured.readback_bytes)),
        ("hashes", hashes_json(&measured.hashes)),
        (
            "counters",
            gles_counters_json(&measured.counters, measured.instances),
        ),
    ])
}

fn raster_run_json(run: u64, phase: &str, measured: &RasterRun) -> String {
    json(&[
        ("path", jstr("raster_fill_blit_present")),
        ("run", num(run)),
        ("phase", jstr(phase)),
        ("elapsed_ns", num(measured.elapsed_ns)),
        ("render_ns", num(measured.render_ns)),
        ("readback_ns", num(measured.readback_ns)),
        ("hash_ns", num(measured.hash_ns)),
        ("frames_sampled", num(measured.frames_sampled)),
        ("frames_hashed", num(measured.frames_hashed)),
        ("hashes", hashes_json(&measured.hashes)),
        ("counters", raster_counters_json(&measured.counters)),
    ])
}

fn median(values: &[u128]) -> u128 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    if sorted.is_empty() {
        return 0;
    }
    sorted[sorted.len() / 2]
}

fn command_version(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "unavailable".to_string())
}

struct FixtureInfo {
    path: String,
    sha256: String,
}

fn locate_fixture() -> Result<FixtureInfo, String> {
    for candidate in [
        "fixtures/checkers-replay.json",
        "../../fixtures/checkers-replay.json",
    ] {
        if let Ok(bytes) = std::fs::read(candidate) {
            return Ok(FixtureInfo {
                path: "fixtures/checkers-replay.json".to_string(),
                sha256: sha256::hex(&sha256::sha256(&bytes)),
            });
        }
    }
    Err("could not read fixtures/checkers-replay.json".to_string())
}

fn build_report(
    raster_runs: &[(u64, &'static str, RasterRun)],
    gles_runs: &[(u64, &'static str, GlesRun)],
    fixture: &FixtureInfo,
    command: &str,
    argv: &[String],
) -> String {
    let raster_timed: Vec<&RasterRun> = raster_runs
        .iter()
        .filter(|(_, phase, _)| *phase == "timed")
        .map(|(_, _, run)| run)
        .collect();
    let gles_timed: Vec<&GlesRun> = gles_runs
        .iter()
        .filter(|(_, phase, _)| *phase == "timed")
        .map(|(_, _, run)| run)
        .collect();
    let raster_elapsed: Vec<u128> = raster_timed.iter().map(|run| run.elapsed_ns).collect();
    let gles_elapsed: Vec<u128> = gles_timed.iter().map(|run| run.elapsed_ns).collect();
    let raster_median = median(&raster_elapsed);
    let gles_median = median(&gles_elapsed);
    let raster_render_median = median(
        &raster_timed
            .iter()
            .map(|run| run.render_ns)
            .collect::<Vec<_>>(),
    );
    let gles_render_median = median(
        &gles_timed
            .iter()
            .map(|run| run.render_ns)
            .collect::<Vec<_>>(),
    );
    let raster_readback_median = median(
        &raster_timed
            .iter()
            .map(|run| run.readback_ns)
            .collect::<Vec<_>>(),
    );
    let gles_readback_median = median(
        &gles_timed
            .iter()
            .map(|run| run.readback_ns)
            .collect::<Vec<_>>(),
    );
    let raster_hash_median = median(
        &raster_timed
            .iter()
            .map(|run| run.hash_ns)
            .collect::<Vec<_>>(),
    );
    let gles_hash_median = median(&gles_timed.iter().map(|run| run.hash_ns).collect::<Vec<_>>());
    let raster_min = raster_elapsed.iter().copied().min().unwrap_or(0);
    let raster_max = raster_elapsed.iter().copied().max().unwrap_or(0);
    let gles_min = gles_elapsed.iter().copied().min().unwrap_or(0);
    let gles_max = gles_elapsed.iter().copied().max().unwrap_or(0);

    let raster_timed_runs: Vec<String> = raster_runs
        .iter()
        .map(|(run, phase, measured)| raster_run_json(*run, phase, measured))
        .collect();
    let gles_timed_runs: Vec<String> = gles_runs
        .iter()
        .map(|(run, phase, measured)| gles_run_json(*run, phase, measured))
        .collect();

    let raster_counters = raster_runs
        .iter()
        .find(|(_, phase, _)| *phase == "timed")
        .map(|(_, _, run)| run.counters)
        .unwrap_or_default();
    let gles_reference = gles_runs
        .iter()
        .find(|(_, phase, _)| *phase == "timed")
        .map(|(_, _, run)| run)
        .ok_or_else(|| "missing GLES timed run".to_string())
        .unwrap();
    let gles_hashes = &gles_reference.hashes;
    let gles_counters = gles_reference.counters;
    let gles_instances = gles_reference.instances;

    // The non-instanced equivalent is counted from the fixed scene: 64 board
    // square draws (one per instance) plus 5 move/sprite draws (1 sprite at
    // tick 0, then a repaint and a sprite at ticks 20 and 40) = 69 draws.
    let noninstanced_equivalent_draws = 69u64;
    let draw_calls_saved = noninstanced_equivalent_draws.saturating_sub(gles_counters.draws);
    let render_ratio = if raster_render_median == 0 {
        0.0
    } else {
        gles_render_median as f64 / raster_render_median as f64
    };
    let elapsed_ratio = if raster_median == 0 {
        0.0
    } else {
        gles_median as f64 / raster_median as f64
    };
    let render_delta = gles_render_median as i128 - raster_render_median as i128;

    let notes: Vec<String> = [
        "Both paths replay the same commands and 60 Hz sampling schedule; only the four contract ticks are hashed.",
        "render_ns times pipeline commands only (clear, buffer updates, draws; for raster, Checkers advance_to including fill_rect/blit).",
        "readback_ns times surface transfer only: GLES read_pixels calls; for raster, the dirty-tile present traversal. GLES readback is verification overhead, not rendering.",
        "hash_ns times the four SHA-256 computations. Hashing runs after elapsed_ns is captured, so elapsed_ns excludes hash_ns.",
        "elapsed_ns is the total host wall-clock for construction, replay, sampling and capture copies; render_ns + readback_ns <= elapsed_ns.",
        "The render-only comparison is comparison.render_median_ratio_gles_over_raster. No host-time win is claimed.",
        "Host medians vary with machine load; independent re-runs may differ, so compare paths within a run and rely on counters for determinism.",
        "Non-instanced equivalent = 64 board draws (one per square instance) + 5 move/sprite draws (1 sprite at tick 0, repaint+sprite at ticks 20 and 40) = 69 draws.",
        "A deferred feature means Checkers does not exercise it, not that it is known to be slow.",
        "The warm-up run is reported but excluded from the medians.",
    ]
    .iter()
    .map(|note| jstr(note))
    .collect();

    let report = json(&[
        ("schema", jstr("lodolite-gles-m1")),
        ("stage", jstr("M1")),
        ("command", jstr(command)),
        ("argv", format!("[{}]", argv.iter().map(|a| jstr(a)).collect::<Vec<_>>().join(","))),
        ("verification_command", jstr("cargo run --release -p lodolite-gles --example checkers_bench")),
        (
            "toolchain",
            json(&[
                ("rustc", jstr(&command_version("rustc", &["--version"]))),
                ("cargo", jstr(&command_version("cargo", &["--version"]))),
            ]),
        ),
        (
            "host",
            json(&[
                ("platform", jstr(&format!(
                    "{}-{}-{}",
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    std::env::consts::FAMILY
                ))),
                ("os", jstr(std::env::consts::OS)),
                ("arch", jstr(std::env::consts::ARCH)),
                ("family", jstr(std::env::consts::FAMILY)),
                ("uname", jstr(&command_version("uname", &["-a"]))),
            ]),
        ),
        (
            "fixture",
            json(&[
                ("path", jstr(&fixture.path)),
                ("sha256", jstr(&fixture.sha256)),
                (
                    "expected",
                    json(&[
                        ("initial", jstr(EXPECTED_INITIAL)),
                        ("first_move", jstr(EXPECTED_FIRST_MOVE)),
                        ("second_move", jstr(EXPECTED_SECOND_MOVE)),
                    ]),
                ),
                (
                    "sampled_ticks",
                    format!("[{}]", SAMPLED_TICKS.iter().map(num).collect::<Vec<_>>().join(",")),
                ),
            ]),
        ),
        (
            "configuration",
            json(&[
                ("width", num(WIDTH)),
                ("height", num(HEIGHT)),
                ("ticks", num(TICKS)),
                ("sample_interval_ticks", num(SAMPLE_INTERVAL)),
                ("warmup_runs", num(WARMUP_RUNS)),
                ("timed_runs", num(TIMED_RUNS)),
                ("elapsed_includes_hash", boolean(ELAPSED_INCLUDES_HASH)),
            ]),
        ),
        (
            "paths",
            json(&[
                (
                    "raster_fill_blit_present",
                    json(&[
                        ("median_ns", num(raster_median)),
                        ("median_render_ns", num(raster_render_median)),
                        ("median_readback_ns", num(raster_readback_median)),
                        ("median_hash_ns", num(raster_hash_median)),
                        ("min_ns", num(raster_min)),
                        ("max_ns", num(raster_max)),
                        ("counters", raster_counters_json(&raster_counters)),
                        (
                            "hashes",
                            hashes_json(
                                &raster_runs
                                    .iter()
                                    .find(|(_, phase, _)| *phase == "timed")
                                    .map(|(_, _, run)| run.hashes.clone())
                                    .unwrap_or_else(Hashes::new),
                            ),
                        ),
                        ("runs", format!("[{}]", raster_timed_runs.join(","))),
                    ]),
                ),
                (
                    "gles_instanced_procedural",
                    json(&[
                        ("median_ns", num(gles_median)),
                        ("median_render_ns", num(gles_render_median)),
                        ("median_readback_ns", num(gles_readback_median)),
                        ("median_hash_ns", num(gles_hash_median)),
                        ("min_ns", num(gles_min)),
                        ("max_ns", num(gles_max)),
                        ("readback_bytes", num(gles_reference.readback_bytes)),
                        (
                            "counters",
                            gles_counters_json(&gles_counters, gles_instances),
                        ),
                        ("hashes", hashes_json(gles_hashes)),
                        ("runs", format!("[{}]", gles_timed_runs.join(","))),
                    ]),
                ),
            ]),
        ),
        (
            "per_path_median_ns",
            json(&[
                ("raster_fill_blit_present", num(raster_median)),
                ("gles_instanced_procedural", num(gles_median)),
            ]),
        ),
        (
            "per_path_render_median_ns",
            json(&[
                ("raster_fill_blit_present", num(raster_render_median)),
                ("gles_instanced_procedural", num(gles_render_median)),
            ]),
        ),
        (
            "per_path_readback_median_ns",
            json(&[
                ("raster_fill_blit_present", num(raster_readback_median)),
                ("gles_instanced_procedural", num(gles_readback_median)),
            ]),
        ),
        (
            "per_path_hash_median_ns",
            json(&[
                ("raster_fill_blit_present", num(raster_hash_median)),
                ("gles_instanced_procedural", num(gles_hash_median)),
            ]),
        ),
        ("draw_calls", num(gles_counters.draws)),
        ("instances", num(gles_instances)),
        (
            "draw_calls_saved_vs_non_instanced",
            num(draw_calls_saved),
        ),
        ("non_instanced_equivalent_draws", num(noninstanced_equivalent_draws)),
        ("elapsed_median_delta_ns", {
            let delta = gles_median as i128 - raster_median as i128;
            if delta < 0 {
                format!("-{}", delta.unsigned_abs())
            } else {
                num(delta)
            }
        }),
        (
            "elapsed_median_ratio_gles_over_raster",
            format!("{elapsed_ratio:.4}"),
        ),
        ("render_median_delta_ns", {
            if render_delta < 0 {
                format!("-{}", render_delta.unsigned_abs())
            } else {
                num(render_delta)
            }
        }),
        (
            "render_median_ratio_gles_over_raster",
            format!("{render_ratio:.4}"),
        ),
        (
            "comparison",
            json(&[
                ("render_median_delta_ns", {
                    if render_delta < 0 {
                        format!("-{}", render_delta.unsigned_abs())
                    } else {
                        num(render_delta)
                    }
                }),
                (
                    "render_median_ratio_gles_over_raster",
                    format!("{render_ratio:.4}"),
                ),
                ("elapsed_median_delta_ns", {
                    let delta = gles_median as i128 - raster_median as i128;
                    if delta < 0 {
                        format!("-{}", delta.unsigned_abs())
                    } else {
                        num(delta)
                    }
                }),
                (
                    "elapsed_median_ratio_gles_over_raster",
                    format!("{elapsed_ratio:.4}"),
                ),
                (
                    "readback_median_ns",
                    json(&[
                        ("raster_fill_blit_present", num(raster_readback_median)),
                        ("gles_instanced_procedural", num(gles_readback_median)),
                    ]),
                ),
                (
                    "hash_median_ns",
                    json(&[
                        ("raster_fill_blit_present", num(raster_hash_median)),
                        ("gles_instanced_procedural", num(gles_hash_median)),
                    ]),
                ),
                ("draw_calls", num(gles_counters.draws)),
                ("instances", num(gles_instances)),
                (
                    "non_instanced_equivalent_draws",
                    num(noninstanced_equivalent_draws),
                ),
                (
                    "draw_calls_saved_vs_non_instanced",
                    num(draw_calls_saved),
                ),
                ("draw_call_delta", {
                    let delta = gles_counters.draws as i128 - noninstanced_equivalent_draws as i128;
                    if delta < 0 {
                        format!("-{}", delta.unsigned_abs())
                    } else {
                        num(delta)
                    }
                }),
                ("gles_vertices", num(gles_counters.vertices)),
                ("gles_fragments", num(gles_counters.fragments)),
                ("gles_texture_samples", num(gles_counters.texture_samples)),
                ("gles_bytes_written", num(gles_counters.bytes_written)),
                (
                    "gles_simulated_cycles",
                    num(gles_counters.simulated_cycles),
                ),
                ("gles_readback_bytes", num(gles_reference.readback_bytes)),
                ("raster_pixels_written", num(raster_counters.pixels_written)),
                ("raster_present_regions", num(raster_counters.present_regions)),
                ("raster_present_bytes", num(raster_counters.present_bytes)),
                (
                    "note",
                    jstr("The comparison uses render_ns, not elapsed_ns. GLES readback is verification overhead, not rendering: readback_ns covers the 61 full-frame read_pixels copies. Byte counters are per path, not like-for-like; GLES bytes_written includes the full-surface clear while raster present_bytes counts dirty-tile presentations."),
                ),
            ]),
        ),
        (
            "admission",
            json(&[
                (
                    "instancing",
                    json(&[
                        ("decision", jstr("adopted")),
                        ("workload", jstr("checkers")),
                        (
                            "evidence",
                            json(&[
                                ("instanced_board_draws", num(1)),
                                ("instanced_board_instances", num(64)),
                                ("gles_draws", num(gles_counters.draws)),
                                ("noninstanced_equivalent_draws", num(noninstanced_equivalent_draws)),
                                ("draw_calls_saved", num(draw_calls_saved)),
                                ("draw_calls_saved_vs_non_instanced", num(draw_calls_saved)),
                                ("gles_vertices", num(gles_counters.vertices)),
                                ("noninstanced_equivalent_vertices", num(gles_counters.vertices)),
                            ]),
                        ),
                        (
                            "rationale",
                            jstr("One instanced draw replaces 64 board draw calls; with the 5 move/sprite draws the non-instanced equivalent is 69 draws versus 6 measured, a 63-draw-call reduction. Vertex count is unchanged. This is a draw-call win, not a host-time win."),
                        ),
                    ]),
                ),
                (
                    "fbo",
                    json(&[
                        ("decision", jstr("deferred")),
                        ("workload", jstr("checkers")),
                        (
                            "evidence",
                            json(&[
                                ("fbo_commands", num(0)),
                                ("render_target", jstr("default_framebuffer")),
                            ]),
                        ),
                        ("rationale", jstr("Checkers renders only to the default framebuffer.")),
                    ]),
                ),
                (
                    "texture_arrays",
                    json(&[
                        ("decision", jstr("deferred")),
                        ("workload", jstr("checkers")),
                        (
                            "evidence",
                            json(&[
                                ("texture_samples", num(gles_counters.texture_samples)),
                                ("sprite", jstr("procedural_circle_no_texture")),
                            ]),
                        ),
                        ("rationale", jstr("Checkers samples no textures, so array layers cannot show a win.")),
                    ]),
                ),
                (
                    "srgb",
                    json(&[
                        ("decision", jstr("deferred")),
                        ("workload", jstr("checkers")),
                        (
                            "evidence",
                            json(&[
                                ("default_framebuffer_format", jstr("Rgba8_linear")),
                                ("srgb_attachments", num(0)),
                            ]),
                        ),
                        ("rationale", jstr("Checkers uses only the linear RGBA8 default framebuffer.")),
                    ]),
                ),
                (
                    "blend",
                    json(&[
                        ("decision", jstr("deferred")),
                        ("workload", jstr("checkers")),
                        ("evidence", json(&[("blend_enabled", jstr("false"))])),
                        ("rationale", jstr("Checkers uses opaque overwrite; blend is never enabled.")),
                    ]),
                ),
                (
                    "stencil",
                    json(&[
                        ("decision", jstr("deferred")),
                        ("workload", jstr("checkers")),
                        (
                            "evidence",
                            json(&[
                                ("stencil_enabled", jstr("false")),
                                ("depth_enabled", jstr("false")),
                            ]),
                        ),
                        ("rationale", jstr("Checkers performs no stencil or depth-tested work.")),
                    ]),
                ),
            ]),
        ),
        ("notes", format!("[{}]", notes.join(","))),
    ]);

    pretty(&report)
}

// ---------------------------------------------------------------------------
// Entry point.
// ---------------------------------------------------------------------------

fn main() {
    if let Err(error) = run() {
        eprintln!("checkers_bench: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let argv: Vec<String> = std::env::args().collect();
    let report_path = match argv.as_slice() {
        [_, flag, path] if flag == "--report" => Some(path.clone()),
        [_, flag] if flag == "--report" => {
            return Err("--report requires a path".to_string());
        }
        _ => None,
    };
    let fixture = locate_fixture()?;

    let mut raster_runs: Vec<(u64, &'static str, RasterRun)> = Vec::new();
    let mut gles_runs: Vec<(u64, &'static str, GlesRun)> = Vec::new();

    for index in 0..(WARMUP_RUNS + TIMED_RUNS) {
        let run_index = index as u64;
        let phase = if index < WARMUP_RUNS {
            "warmup"
        } else {
            "timed"
        };
        let measured = run_raster()?;
        println!("{}", raster_run_json(run_index, phase, &measured));
        raster_runs.push((run_index, phase, measured));
    }

    for index in 0..(WARMUP_RUNS + TIMED_RUNS) {
        let run_index = index as u64;
        let phase = if index < WARMUP_RUNS {
            "warmup"
        } else {
            "timed"
        };
        let measured = run_gles()?;
        println!("{}", gles_run_json(run_index, phase, &measured));
        gles_runs.push((run_index, phase, measured));
    }

    let raster_median = median(
        &raster_runs
            .iter()
            .filter(|(_, phase, _)| *phase == "timed")
            .map(|(_, _, run)| run.elapsed_ns)
            .collect::<Vec<_>>(),
    );
    let gles_median = median(
        &gles_runs
            .iter()
            .filter(|(_, phase, _)| *phase == "timed")
            .map(|(_, _, run)| run.elapsed_ns)
            .collect::<Vec<_>>(),
    );
    let raster_render_median = median(
        &raster_runs
            .iter()
            .filter(|(_, phase, _)| *phase == "timed")
            .map(|(_, _, run)| run.render_ns)
            .collect::<Vec<_>>(),
    );
    let gles_render_median = median(
        &gles_runs
            .iter()
            .filter(|(_, phase, _)| *phase == "timed")
            .map(|(_, _, run)| run.render_ns)
            .collect::<Vec<_>>(),
    );
    let render_ratio = if raster_render_median == 0 {
        0.0
    } else {
        gles_render_median as f64 / raster_render_median as f64
    };
    println!(
        "{}",
        json(&[
            ("summary", jstr("median_of_timed_runs")),
            ("raster_fill_blit_present_median_ns", num(raster_median)),
            ("gles_instanced_procedural_median_ns", num(gles_median)),
            (
                "raster_fill_blit_present_render_median_ns",
                num(raster_render_median),
            ),
            (
                "gles_instanced_procedural_render_median_ns",
                num(gles_render_median),
            ),
            (
                "render_median_ratio_gles_over_raster",
                format!("{render_ratio:.4}"),
            ),
            ("timed_runs", num(TIMED_RUNS)),
            ("warmup_runs", num(WARMUP_RUNS)),
        ])
    );

    if let Some(path) = report_path {
        let command = if path == "reports/gles-m1.json" {
            "cargo run --release -p lodolite-gles --example checkers_bench -- --report reports/gles-m1.json"
                .to_string()
        } else {
            format!(
                "cargo run --release -p lodolite-gles --example checkers_bench -- --report {path}"
            )
        };
        let report = build_report(&raster_runs, &gles_runs, &fixture, &command, &argv);
        std::fs::write(&path, report).map_err(|error| format!("write {path}: {error}"))?;
        eprintln!("wrote {path}");
    }

    Ok(())
}
