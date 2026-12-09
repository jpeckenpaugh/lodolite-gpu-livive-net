//! Raw wasm bridge for the Lodolite GPU web panel.
//!
//! This crate is a deliberately small `no_std` shell around `lodolite-gles`.
//! It exposes the fixed C ABI documented in `docs/WEB_PANEL.md`, keeps one
//! reference context (128x128) and one Checkers context (1280x720) alive, and
//! returns pointers into static buffers so that no allocator crosses the ABI.
//!
//! # Unsafe surface
//!
//! Unsafe use is confined to:
//!
//! * the arena allocator (one static arena with a coalescing free list),
//! * static `Option` slots for the two renderers,
//! * creating slices over the static frame buffer,
//! * returning raw pointers for the ABI.
//!
//! The wasm module is single-threaded; the renderers are only reached through
//! the exported functions.

#![no_std]
#![allow(clippy::missing_safety_doc)]

extern crate alloc;

use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::panic::PanicInfo;

use lodolite_gles::{
    ortho_pixels, BlendEquation, BlendFactor, BufferId, BuiltinProgram, ClearMask, Compare, Context,
    Counters, Error, Filter, Format, Mode, ProgramId, TextureId, Uniform, Usage, VaoId, Wrap,
};

/// Wire ABI version checked by the JavaScript hypervisor.
pub const ABI_VERSION: u32 = 1;

/// Arena for the renderer contexts and snapshot slot. 64 MiB covers the
/// 1280x720 surface/depth/stencil storage, restore/snapshot transients and
/// object/readback headroom. Freed blocks are coalesced and reused so repeated
/// store/restore drills stay bounded.
const ARENA_SIZE: usize = 64 * 1024 * 1024;

/// Largest frame produced by either test.
const MAX_FRAME_BYTES: usize = 1280 * 720 * 4;

const BLOCK_HEADER: usize = 16;
const MIN_BLOCK: usize = BLOCK_HEADER + 16;

#[repr(align(16))]
struct Arena([u8; ARENA_SIZE]);

static mut ARENA: Arena = Arena([0; ARENA_SIZE]);

#[repr(C)]
struct BlockHeader {
    size: usize,
    next: *mut BlockHeader,
}

static mut FREE_LIST: *mut BlockHeader = core::ptr::null_mut();

struct ArenaAllocator;

unsafe fn arena_init() {
    if !FREE_LIST.is_null() {
        return;
    }
    let base = core::ptr::addr_of_mut!(ARENA.0).cast::<u8>();
    let header = base.cast::<BlockHeader>();
    (*header).size = ARENA_SIZE;
    (*header).next = core::ptr::null_mut();
    FREE_LIST = header;
}

unsafe impl GlobalAlloc for ArenaAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 16 {
            return core::ptr::null_mut();
        }
        arena_init();
        let payload = layout.size().max(1);
        let needed = match BLOCK_HEADER.checked_add(payload) {
            Some(value) => (value + 15) & !15,
            None => return core::ptr::null_mut(),
        };
        let mut prev: *mut BlockHeader = core::ptr::null_mut();
        let mut current = FREE_LIST;
        while !current.is_null() {
            let size = (*current).size;
            if size >= needed {
                let remainder = size - needed;
                let next = (*current).next;
                if remainder >= MIN_BLOCK {
                    let split = (current as *mut u8).add(needed).cast::<BlockHeader>();
                    (*split).size = remainder;
                    (*split).next = next;
                    (*current).size = needed;
                    if prev.is_null() {
                        FREE_LIST = split;
                    } else {
                        (*prev).next = split;
                    }
                } else if prev.is_null() {
                    FREE_LIST = next;
                } else {
                    (*prev).next = next;
                }
                return (current as *mut u8).add(BLOCK_HEADER);
            }
            prev = current;
            current = (*current).next;
        }
        core::ptr::null_mut()
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        if ptr.is_null() {
            return;
        }
        let block = ptr.sub(BLOCK_HEADER).cast::<BlockHeader>();
        let mut prev: *mut BlockHeader = core::ptr::null_mut();
        let mut current = FREE_LIST;
        while !current.is_null() && (current as usize) < (block as usize) {
            prev = current;
            current = (*current).next;
        }
        (*block).next = current;
        if prev.is_null() {
            FREE_LIST = block;
        } else {
            (*prev).next = block;
        }

        // Coalesce with the next free block, then with the previous one.
        if !current.is_null()
            && (block as usize).saturating_add((*block).size) == current as usize
        {
            (*block).size = (*block).size.saturating_add((*current).size);
            (*block).next = (*current).next;
        }
        if !prev.is_null()
            && (prev as usize).saturating_add((*prev).size) == block as usize
        {
            (*prev).size = (*prev).size.saturating_add((*block).size);
            (*prev).next = (*block).next;
        }
    }
}

#[global_allocator]
static ALLOCATOR: ArenaAllocator = ArenaAllocator;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

static mut FRAME: [u8; MAX_FRAME_BYTES] = [0; MAX_FRAME_BYTES];
static mut FRAME_LEN: u32 = 0;
static mut FRAME_WIDTH: u32 = 0;
static mut FRAME_HEIGHT: u32 = 0;

static mut HASH_BUF: [u8; 72] = [0; 72];
static mut HASH_LEN: u32 = 0;

static mut STATS: [f64; 8] = [0.0; 8];

static mut HEALTH: u32 = 0;
static mut LAST_ERROR: u32 = 0;

const REFERENCE_EXPECTED: u64 = 0x09bf_7db2_23e1_7525;

const CHECKERS_EXPECTED: [&str; 3] = [
    "6c76c346c5d4cd8d096b0f9bbc1ea565673764351b2c8f01c67b570f7f1ebe85",
    "3836c92916ea3033f7de6bc6a5d0143a9f2440dc42961fedb291e30a16dd8f31",
    "0ae34bf74b49ec117c6b40c698e6dc686889c3e3ab17516b92001d60950667a3",
];

// ---------------------------------------------------------------------------
// Gem texture (copied bit-for-bit from arm-rs gpu-device)
// ---------------------------------------------------------------------------

const GEM_SIZE: u32 = 8;

const fn build_gem_texture() -> [u8; (GEM_SIZE * GEM_SIZE * 4) as usize] {
    let mut data = [0u8; (GEM_SIZE * GEM_SIZE * 4) as usize];
    let mut y = 0usize;
    while y < GEM_SIZE as usize {
        let mut x = 0usize;
        while x < GEM_SIZE as usize {
            let dx = (x as i32) * 2 - 7;
            let dy = (y as i32) * 2 - 7;
            let ax = if dx < 0 { -dx } else { dx };
            let ay = if dy < 0 { -dy } else { dy };
            let distance = ax + ay;
            let index = (y * GEM_SIZE as usize + x) * 4;
            if distance <= 7 {
                let shade: u8 = match distance {
                    0 | 1 => 255,
                    2 | 3 => 235,
                    4 | 5 => 210,
                    _ => 180,
                };
                let alpha: u8 = if distance <= 5 { 255 } else { 200 };
                data[index] = shade;
                data[index + 1] = shade;
                data[index + 2] = 255;
                data[index + 3] = alpha;
            }
            x += 1;
        }
        y += 1;
    }
    data
}

const GEM_TEXTURE: [u8; (GEM_SIZE * GEM_SIZE * 4) as usize] = build_gem_texture();

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn rgba(color: [u8; 4]) -> [f32; 4] {
    [
        color[0] as f32 / 255.0,
        color[1] as f32 / 255.0,
        color[2] as f32 / 255.0,
        color[3] as f32 / 255.0,
    ]
}

fn write_pair(dst: &mut [u8], a: f32, b: f32) {
    dst[0..4].copy_from_slice(&a.to_le_bytes());
    dst[4..8].copy_from_slice(&b.to_le_bytes());
}

fn write_quad(dst: &mut [u8], values: [f32; 4]) {
    for (index, value) in values.iter().enumerate() {
        dst[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
}

fn floats(values: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn color_bytes(color: [u8; 4]) -> [f32; 4] {
    rgba(color)
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn write_fnv_hex(value: u64) -> u32 {
    const HEX: [u8; 16] = *b"0123456789abcdef";
    unsafe {
        HASH_BUF[0] = b'0';
        HASH_BUF[1] = b'x';
        for index in 0..16 {
            let shift = (15 - index) * 4;
            HASH_BUF[2 + index] = HEX[((value >> shift) & 0xf) as usize];
        }
        HASH_LEN = 18;
    }
    18
}

fn write_sha_hex(digest: &[u8; 32]) -> u32 {
    const HEX: [u8; 16] = *b"0123456789abcdef";
    unsafe {
        for (index, byte) in digest.iter().enumerate() {
            HASH_BUF[index * 2] = HEX[(byte >> 4) as usize];
            HASH_BUF[index * 2 + 1] = HEX[(byte & 0xf) as usize];
        }
        HASH_LEN = 64;
    }
    64
}

unsafe fn frame_mut(len: usize) -> &'static mut [u8] {
    core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(FRAME).cast::<u8>(), len)
}

unsafe fn frame_ref(len: usize) -> &'static [u8] {
    core::slice::from_raw_parts(core::ptr::addr_of!(FRAME).cast::<u8>(), len)
}

fn set_stats(before: Counters, after: Counters, instances: u64, parity: bool) {
    unsafe {
        let stats = &mut *core::ptr::addr_of_mut!(STATS);
        stats[0] = after.draws.saturating_sub(before.draws) as f64;
        stats[1] = instances as f64;
        stats[2] = after.vertices.saturating_sub(before.vertices) as f64;
        stats[3] = after.fragments.saturating_sub(before.fragments) as f64;
        stats[4] = after
            .texture_samples
            .saturating_sub(before.texture_samples) as f64;
        stats[5] = after.bytes_written.saturating_sub(before.bytes_written) as f64;
        stats[6] = after
            .simulated_cycles
            .saturating_sub(before.simulated_cycles) as f64;
        stats[7] = if parity { 1.0 } else { 0.0 };
    }
}

fn clear_stats() {
    unsafe {
        let stats = &mut *core::ptr::addr_of_mut!(STATS);
        for value in stats.iter_mut() {
            *value = 0.0;
        }
    }
}

// ---------------------------------------------------------------------------
// SHA-256 (no allocation, adapted from poc/gles/tests/common/sha256.rs)
// ---------------------------------------------------------------------------

const SHA_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_compress(h: &mut [u32; 8], chunk: &[u8]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        let base = i * 4;
        w[i] = u32::from_be_bytes([
            chunk[base],
            chunk[base + 1],
            chunk[base + 2],
            chunk[base + 3],
        ]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let mut a = h[0];
    let mut b = h[1];
    let mut c = h[2];
    let mut d = h[3];
    let mut e = h[4];
    let mut f = h[5];
    let mut g = h[6];
    let mut hh = h[7];

    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let temp1 = hh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA_K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        hh = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    h[0] = h[0].wrapping_add(a);
    h[1] = h[1].wrapping_add(b);
    h[2] = h[2].wrapping_add(c);
    h[3] = h[3].wrapping_add(d);
    h[4] = h[4].wrapping_add(e);
    h[5] = h[5].wrapping_add(f);
    h[6] = h[6].wrapping_add(g);
    h[7] = h[7].wrapping_add(hh);
}

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let mut offset = 0usize;
    while offset + 64 <= data.len() {
        sha256_compress(&mut h, &data[offset..offset + 64]);
        offset += 64;
    }

    let remaining = data.len() - offset;
    let mut tail = [0u8; 128];
    tail[..remaining].copy_from_slice(&data[offset..]);
    tail[remaining] = 0x80;
    let blocks = if remaining < 56 { 1 } else { 2 };
    let total = blocks * 64;
    let bit_len = (data.len() as u64).wrapping_mul(8);
    tail[total - 8..total].copy_from_slice(&bit_len.to_be_bytes());
    for block in 0..blocks {
        sha256_compress(&mut h, &tail[block * 64..block * 64 + 64]);
    }

    let mut out = [0u8; 32];
    for (index, word) in h.iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

// ---------------------------------------------------------------------------
// Reference scene (128x128, arm-rs gpu-device fixture)
// ---------------------------------------------------------------------------

struct RefScene {
    ctx: Context,
    solid: ProgramId,
    textured: ProgramId,
    buffer: BufferId,
    solid_vao: VaoId,
    tex_vao: VaoId,
    gem: TextureId,
}

static mut REF_SCENE: Option<RefScene> = None;

impl RefScene {
    fn new() -> Result<Self, Error> {
        let mut ctx = Context::new(128, 128)?;
        let solid = ctx.create_program(BuiltinProgram::Solid);
        let textured = ctx.create_program(BuiltinProgram::Textured);
        let buffer = ctx.create_buffer();

        let solid_vao = ctx.create_vao();
        ctx.vertex_attrib(solid_vao, 0, buffer, 2, 24, 0, 0)?;
        ctx.vertex_attrib(solid_vao, 3, buffer, 4, 24, 8, 0)?;

        let tex_vao = ctx.create_vao();
        ctx.vertex_attrib(tex_vao, 0, buffer, 2, 16, 0, 0)?;
        ctx.vertex_attrib(tex_vao, 1, buffer, 2, 16, 8, 0)?;

        let projection = ortho_pixels(128, 128);
        ctx.use_program(solid)?;
        ctx.uniform_mat4(Uniform::Mvp, &projection)?;
        ctx.use_program(textured)?;
        ctx.uniform_mat4(Uniform::Mvp, &projection)?;

        let gem = ctx.create_texture_2d(GEM_SIZE, GEM_SIZE, Format::Rgba8);
        ctx.texture_sub_image(gem, 0, 0, 0, 0, GEM_SIZE, GEM_SIZE, &GEM_TEXTURE)?;
        ctx.sampler(gem, Filter::Nearest, Filter::Nearest, Wrap::ClampToEdge)?;
        ctx.bind_texture(0, Some(gem))?;

        ctx.set_viewport(0, 0, 128, 128)?;
        ctx.set_scissor_test(false);
        ctx.set_depth_test(false);
        ctx.set_stencil_test(false);
        ctx.set_blend(false);
        ctx.bind_framebuffer(None)?;

        Ok(Self {
            ctx,
            solid,
            textured,
            buffer,
            solid_vao,
            tex_vao,
            gem,
        })
    }
}

fn ref_scene() -> Result<&'static mut RefScene, Error> {
    unsafe {
        let slot = &mut *core::ptr::addr_of_mut!(REF_SCENE);
        if slot.is_none() {
            *slot = Some(RefScene::new()?);
        }
        Ok(slot.as_mut().unwrap())
    }
}

fn ref_draw_solid(
    scene: &mut RefScene,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    color: [u8; 4],
    blend: bool,
) -> Result<(), Error> {
    let corners = [
        (x, y),
        (x + w, y),
        (x, y + h),
        (x + w, y),
        (x + w, y + h),
        (x, y + h),
    ];
    let color = rgba(color);
    let mut data = [0u8; 6 * 24];
    for (index, (px, py)) in corners.iter().enumerate() {
        write_pair(&mut data[index * 24..], *px as f32, *py as f32);
        write_quad(&mut data[index * 24 + 8..], color);
    }

    scene.ctx.buffer_data(scene.buffer, &data, Usage::Dynamic)?;
    scene.ctx.use_program(scene.solid)?;
    scene.ctx.bind_vao(scene.solid_vao)?;
    scene.ctx.set_blend(blend);
    if blend {
        scene
            .ctx
            .blend_func(BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha);
        scene.ctx.blend_equation(BlendEquation::Add);
    }
    let result = scene.ctx.draw_arrays(Mode::Triangles, 0, 6);
    scene.ctx.set_blend(false);
    result
}

fn ref_draw_sprite(
    scene: &mut RefScene,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    tint: [u8; 4],
) -> Result<(), Error> {
    let corners = [
        (x, y, 0.0f32, 0.0f32),
        (x + w, y, 1.0, 0.0),
        (x, y + h, 0.0, 1.0),
        (x + w, y, 1.0, 0.0),
        (x + w, y + h, 1.0, 1.0),
        (x, y + h, 0.0, 1.0),
    ];
    let mut data = [0u8; 6 * 16];
    for (index, (px, py, u, v)) in corners.iter().enumerate() {
        write_pair(&mut data[index * 16..], *px as f32, *py as f32);
        write_pair(&mut data[index * 16 + 8..], *u, *v);
    }

    scene.ctx.buffer_data(scene.buffer, &data, Usage::Dynamic)?;
    scene.ctx.use_program(scene.textured)?;
    scene.ctx.bind_vao(scene.tex_vao)?;
    scene.ctx.bind_texture(0, Some(scene.gem))?;
    scene.ctx.uniform_vec4(Uniform::Color, rgba(tint))?;
    scene
        .ctx
        .blend_func(BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha);
    scene.ctx.blend_equation(BlendEquation::Add);
    scene.ctx.set_blend(true);
    let result = scene.ctx.draw_arrays(Mode::Triangles, 0, 6);
    scene.ctx.set_blend(false);
    result
}

fn render_reference() -> Result<bool, Error> {
    let scene = ref_scene()?;
    let before = scene.ctx.counters();

    scene.ctx.bind_framebuffer(None)?;
    scene.ctx.clear(
        ClearMask::COLOR,
        rgba([8, 10, 18, 255]),
        1.0,
        0,
    )?;

    ref_draw_solid(scene, 0, 0, 128, 16, [24, 120, 128, 255], false)?;
    ref_draw_solid(scene, 8, 24, 52, 88, [32, 40, 56, 255], false)?;
    ref_draw_solid(scene, 68, 24, 52, 88, [32, 40, 56, 255], false)?;
    ref_draw_solid(scene, 16, 36, 36, 36, [220, 40, 180, 128], true)?;
    ref_draw_sprite(scene, 48, 48, 32, 32, [255, 220, 120, 255])?;
    ref_draw_solid(scene, 8, 104, 112, 8, [80, 90, 110, 255], false)?;

    let len = 128 * 128 * 4;
    unsafe {
        scene
            .ctx
            .read_pixels(0, 0, 128, 128, frame_mut(len))?;
        FRAME_LEN = len as u32;
        FRAME_WIDTH = 128;
        FRAME_HEIGHT = 128;
    }

    let hash = unsafe { fnv1a64(frame_ref(len)) };
    write_fnv_hex(hash);
    let after = scene.ctx.counters();
    set_stats(before, after, 6, hash == REFERENCE_EXPECTED);
    Ok(hash == REFERENCE_EXPECTED)
}

// ---------------------------------------------------------------------------
// Checkers scene (1280x720, extracted from poc/gles Checkers replay)
// ---------------------------------------------------------------------------

const CHECKERS_WIDTH: u32 = 1280;
const CHECKERS_HEIGHT: u32 = 720;
const MOVES: [(u32, u32); 3] = [(2, 5), (3, 4), (4, 3)];

struct CheckersScene {
    ctx: Context,
    solid: ProgramId,
    sprite: ProgramId,
    board_vao: VaoId,
    sprite_vao: VaoId,
    move_vao: VaoId,
    sprite_offset: BufferId,
    move_buffer: BufferId,
}

static mut CHECKERS_SCENE: Option<CheckersScene> = None;

/// Live Checkers session tick: 0, 20 or 40. The legacy `gpu_run_checkers`
/// replay path does not read or write this state.
static mut SESSION_TICK: u32 = 0;

/// Bridge-owned snapshot slot. The bytes are a `lodolite_gles` context
/// snapshot, not an ES API surface.
static mut SNAPSHOT: Option<Vec<u8>> = None;
static mut SNAPSHOT_TICK: u32 = 0;
static mut SNAPSHOT_DIGEST: [u8; 32] = [0; 32];

fn square_color(col: u32, row: u32) -> [u8; 4] {
    if (col + row) % 2 == 0 {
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

impl CheckersScene {
    fn new() -> Result<Self, Error> {
        let mut ctx = Context::new(CHECKERS_WIDTH, CHECKERS_HEIGHT)?;
        ctx.set_viewport(0, 0, CHECKERS_WIDTH, CHECKERS_HEIGHT)?;

        let quad = floats(&[
            0.0, 0.0, 16.0, 0.0, 0.0, 16.0, // triangle 1
            0.0, 16.0, 16.0, 0.0, 16.0, 16.0, // triangle 2
        ]);
        let quad_buffer = ctx.create_buffer();
        ctx.buffer_data(quad_buffer, &quad, Usage::Static)?;

        let instance_buffer = ctx.create_buffer();
        ctx.buffer_data(instance_buffer, &make_instance_data(), Usage::Static)?;

        let sprite_buffer = ctx.create_buffer();
        ctx.buffer_data(
            sprite_buffer,
            &sprite_offset(MOVES[0].0, MOVES[0].1),
            Usage::Dynamic,
        )?;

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

        let projection = ortho_pixels(CHECKERS_WIDTH, CHECKERS_HEIGHT);
        let solid = ctx.create_program(BuiltinProgram::Solid);
        ctx.use_program(solid)?;
        ctx.uniform_mat4(Uniform::Mvp, &projection)?;

        let sprite = ctx.create_program(BuiltinProgram::Sprite);
        ctx.use_program(sprite)?;
        ctx.uniform_mat4(Uniform::Mvp, &projection)?;
        ctx.uniform_vec4(Uniform::Color, color_bytes([0xc0, 0x30, 0x30, 0xff]))?;

        ctx.set_blend(false);
        ctx.set_depth_test(false);
        ctx.set_stencil_test(false);
        ctx.bind_framebuffer(None)?;

        Ok(Self {
            ctx,
            solid,
            sprite,
            board_vao,
            sprite_vao,
            move_vao,
            sprite_offset: sprite_buffer,
            move_buffer,
        })
    }
}

fn checkers_scene() -> Result<&'static mut CheckersScene, Error> {
    unsafe {
        let slot = &mut *core::ptr::addr_of_mut!(CHECKERS_SCENE);
        if slot.is_none() {
            *slot = Some(CheckersScene::new()?);
        }
        Ok(slot.as_mut().unwrap())
    }
}

fn checkers_draw_sprite(scene: &mut CheckersScene) -> Result<(), Error> {
    scene.ctx.use_program(scene.sprite)?;
    scene.ctx.bind_vao(scene.sprite_vao)?;
    scene
        .ctx
        .draw_arrays_instanced(Mode::Triangles, 0, 6, 1)
}

fn checkers_tick0(scene: &mut CheckersScene) -> Result<(), Error> {
    // Objects are reused; only dynamic buffer contents change, so this stays
    // allocation free after the scene is created once.
    scene.ctx.buffer_data(
        scene.sprite_offset,
        &sprite_offset(MOVES[0].0, MOVES[0].1),
        Usage::Dynamic,
    )?;
    scene
        .ctx
        .buffer_data(scene.move_buffer, &move_instance(0, 0), Usage::Dynamic)?;

    scene.ctx.bind_framebuffer(None)?;
    scene.ctx.clear(
        ClearMask::COLOR,
        rgba([0x10, 0x10, 0x10, 0xff]),
        1.0,
        0,
    )?;

    // Tick 0: board plus the sprite at the initial square.
    scene.ctx.use_program(scene.solid)?;
    scene.ctx.bind_vao(scene.board_vao)?;
    scene
        .ctx
        .draw_arrays_instanced(Mode::Triangles, 0, 6, 64)?;
    checkers_draw_sprite(scene)
}

fn checkers_step_20(scene: &mut CheckersScene) -> Result<(), Error> {
    // Tick 20: repaint the previous square, then place the sprite.
    scene.ctx.buffer_data(
        scene.move_buffer,
        &move_instance(MOVES[0].0, MOVES[0].1),
        Usage::Dynamic,
    )?;
    scene.ctx.use_program(scene.solid)?;
    scene.ctx.bind_vao(scene.move_vao)?;
    scene
        .ctx
        .draw_arrays_instanced(Mode::Triangles, 0, 6, 1)?;
    scene.ctx.buffer_data(
        scene.sprite_offset,
        &sprite_offset(MOVES[1].0, MOVES[1].1),
        Usage::Dynamic,
    )?;
    checkers_draw_sprite(scene)
}

fn checkers_step_40(scene: &mut CheckersScene) -> Result<(), Error> {
    // Tick 40: repaint again and move the sprite to its final square.
    scene.ctx.buffer_data(
        scene.move_buffer,
        &move_instance(MOVES[1].0, MOVES[1].1),
        Usage::Dynamic,
    )?;
    scene.ctx.use_program(scene.solid)?;
    scene.ctx.bind_vao(scene.move_vao)?;
    scene
        .ctx
        .draw_arrays_instanced(Mode::Triangles, 0, 6, 1)?;
    scene.ctx.buffer_data(
        scene.sprite_offset,
        &sprite_offset(MOVES[2].0, MOVES[2].1),
        Usage::Dynamic,
    )?;
    checkers_draw_sprite(scene)
}

fn checkers_readback(
    scene: &mut CheckersScene,
    before: Counters,
    instances: u64,
    expected_index: usize,
) -> Result<bool, Error> {
    let len = (CHECKERS_WIDTH as usize) * (CHECKERS_HEIGHT as usize) * 4;
    unsafe {
        scene
            .ctx
            .read_pixels(0, 0, CHECKERS_WIDTH, CHECKERS_HEIGHT, frame_mut(len))?;
        FRAME_LEN = len as u32;
        FRAME_WIDTH = CHECKERS_WIDTH;
        FRAME_HEIGHT = CHECKERS_HEIGHT;
    }

    let digest = unsafe { sha256(frame_ref(len)) };
    write_sha_hex(&digest);

    let parity = digest_hex_matches(&digest, CHECKERS_EXPECTED[expected_index]);
    let after = scene.ctx.counters();
    set_stats(before, after, instances, parity);
    Ok(parity)
}

fn checkers_expected_index(tick: u32) -> usize {
    if tick == 0 {
        0
    } else if tick == 20 {
        1
    } else {
        2
    }
}

fn render_checkers(frame: u32) -> Result<bool, Error> {
    let scene = checkers_scene()?;
    let before = scene.ctx.counters();

    // Rebuild the exact replay state from tick 0 for every call.
    checkers_tick0(scene)?;
    let mut instances = 65u64;

    if frame >= 1 {
        checkers_step_20(scene)?;
        instances += 2;
    }

    if frame >= 2 {
        checkers_step_40(scene)?;
        instances += 2;
    }

    // Frames 2 and 3 are intentionally identical: no commands occur between
    // tick 40 and tick 600.
    let expected_index = if frame == 0 {
        0
    } else if frame == 1 {
        1
    } else {
        2
    };
    checkers_readback(scene, before, instances, expected_index)
}

fn digest_hex_matches(digest: &[u8; 32], expected: &str) -> bool {
    let bytes = expected.as_bytes();
    if bytes.len() != 64 {
        return false;
    }
    for index in 0..32 {
        let hi = hex_nibble(bytes[index * 2]);
        let lo = hex_nibble(bytes[index * 2 + 1]);
        if hi != Some(digest[index] >> 4) || lo != Some(digest[index] & 0xf) {
            return false;
        }
    }
    true
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Model spin scenes (320x320, 50-frame orthographic Y spin)
// ---------------------------------------------------------------------------
//
// Each asset is an `LGSP` v1 triangle soup documented in its fixture README;
// they are embedded at build time so the bridge has no fetch path. The GLSL,
// camera and spin match `poc/gles/examples/model_spin.rs` exactly.
//
// Registry order is the manifest order: 0 gem, 1 npu, 2 human, 3 buddha.

const SPIN_WIDTH: u32 = 320;
const SPIN_HEIGHT: u32 = 320;
const SPIN_FRAME_COUNT: u32 = 50;
const SPIN_MODEL_COUNT: u32 = 4;

const SPIN_GEM_BIN: &[u8] = include_bytes!("../../../fixtures/gem-spin/gem_spin.bin");
const SPIN_NPU_BIN: &[u8] = include_bytes!("../../../fixtures/npu-spin/npu_spin.bin");
const SPIN_HUMAN_BIN: &[u8] = include_bytes!("../../../fixtures/human-spin/human_spin.bin");
const SPIN_BUDDHA_BIN: &[u8] = include_bytes!("../../../fixtures/buddha-spin/buddha_spin.bin");

const SPIN_VERTEX_SOURCE: &str = r#"#version 300 es
in vec4 a_pos;
in vec4 a_color;
out vec4 v_color;
uniform mat4 u_mvp;
void main() {
    gl_Position = u_mvp * a_pos;
    v_color = a_color;
}
"#;

const SPIN_FRAGMENT_SOURCE: &str = r#"#version 300 es
precision mediump float;
in vec4 v_color;
out vec4 o_color;
void main() {
    o_color = v_color;
}
"#;

/// One embedded model: its validated `LGSP` bytes and the camera contract from
/// the matching `*_spin.json`, premultiplied to `P · V` in f32 and pinned here
/// bit-for-bit. The wasm bridge is `no_std` and has no trigonometry, so the
/// per-frame `R_y(2πi/50)` is likewise a pinned table of `(cos, sin)` f32
/// values. Both are exactly what the native `model_spin` example computes; the
/// per-frame multiply below is the same f32 `mul`.
struct SpinModel {
    bin: &'static [u8],
    view_projection: [f32; 16],
}

const SPIN_MODELS: [SpinModel; SPIN_MODEL_COUNT as usize] = [
    // 0 · Lodolite gem — eye (2.581687, 1.124755, 4.131563), ortho 2.25.
    SpinModel {
        bin: SPIN_GEM_BIN,
        view_projection: [
            f32::from_bits(0x3f40fa62),
            f32::from_bits(0x3dd901f6),
            f32::from_bits(0xbc295ce1),
            f32::from_bits(0x00000000),
            f32::from_bits(0x00000000),
            f32::from_bits(0xbf5db92c),
            f32::from_bits(0xbb93924c),
            f32::from_bits(0x00000000),
            f32::from_bits(0xbef12c10),
            f32::from_bits(0x3e2da477),
            f32::from_bits(0xbc8784c2),
            f32::from_bits(0x00000000),
            f32::from_bits(0x00000000),
            f32::from_bits(0x00000000),
            f32::from_bits(0xbf66e30b),
            f32::from_bits(0x3f800000),
        ],
    },
    // 1 · NPU board — eye (1.918988, 3.715724, 2.740599), ortho 2.9.
    SpinModel {
        bin: SPIN_NPU_BIN,
        view_projection: [
            f32::from_bits(0x3f109f69),
            f32::from_bits(0x3e9682ae),
            f32::from_bits(0xbbfbc701),
            f32::from_bits(0x00000000),
            f32::from_bits(0x00000000),
            f32::from_bits(0xbeec45b8),
            f32::from_bits(0xbc73c1e8),
            f32::from_bits(0x00000000),
            f32::from_bits(0xbeca8825),
            f32::from_bits(0x3ed6f383),
            f32::from_bits(0xbc33c9a5),
            f32::from_bits(0x00000000),
            f32::from_bits(0x33b08d3d),
            f32::from_bits(0xb3b08d3d),
            f32::from_bits(0xbf66e30b),
            f32::from_bits(0x3f800000),
        ],
    },
    // 2 · Human-in-the-Loop — eye (2.591696, 1.039558, 4.147581), ortho 2.15.
    SpinModel {
        bin: SPIN_HUMAN_BIN,
        view_projection: [
            f32::from_bits(0x3f49f42b),
            f32::from_bits(0x3dd1e617),
            f32::from_bits(0xbc2a04f8),
            f32::from_bits(0x00000000),
            f32::from_bits(0x00000000),
            f32::from_bits(0xbf68ef84),
            f32::from_bits(0xbb8864b2),
            f32::from_bits(0x00000000),
            f32::from_bits(0xbefc63b3),
            f32::from_bits(0x3e27f443),
            f32::from_bits(0xbc880b42),
            f32::from_bits(0x00000000),
            f32::from_bits(0x00000000),
            f32::from_bits(0x00000000),
            f32::from_bits(0xbf66e30b),
            f32::from_bits(0x3f800000),
        ],
    },
    // 3 · Digital Buddha — eye (2.445369, 1.039558, 4.235503), ortho 2.35.
    SpinModel {
        bin: SPIN_BUDDHA_BIN,
        view_projection: [
            f32::from_bits(0x3f3caed8),
            f32::from_bits(0x3db5315a),
            f32::from_bits(0xbc206b8d),
            f32::from_bits(0x00000000),
            f32::from_bits(0x00000000),
            f32::from_bits(0xbf551c7e),
            f32::from_bits(0xbb8864b2),
            f32::from_bits(0x00000000),
            f32::from_bits(0xbed9df54),
            f32::from_bits(0x3e1ceae3),
            f32::from_bits(0xbc8aed8a),
            f32::from_bits(0x00000000),
            f32::from_bits(0x3459df52),
            f32::from_bits(0xb359df52),
            f32::from_bits(0xbf66e30b),
            f32::from_bits(0x3f800000),
        ],
    },
];

/// `(cos, sin)` of `theta_i = 2π·i/50`, i = 0..49, as f32.
const SPIN_ROTATION: [(f32, f32); SPIN_FRAME_COUNT as usize] = [
    (f32::from_bits(0x3f800000), f32::from_bits(0x00000000)),
    (f32::from_bits(0x3f7dfb3b), f32::from_bits(0x3e00575b)),
    (f32::from_bits(0x3f77f511), f32::from_bits(0x3e7ea890)),
    (f32::from_bits(0x3f6e05d5), f32::from_bits(0x3ebc7ad2)),
    (f32::from_bits(0x3f6055a2), f32::from_bits(0x3ef6a86b)),
    (f32::from_bits(0x3f4f1bbd), f32::from_bits(0x3f167918)),
    (f32::from_bits(0x3f3a9db0), f32::from_bits(0x3f2f3e7b)),
    (f32::from_bits(0x3f232e38), f32::from_bits(0x3f45405b)),
    (f32::from_bits(0x3f092bf2), f32::from_bits(0x3f5825e0)),
    (f32::from_bits(0x3ed9ffbe), f32::from_bits(0x3f67a2bf)),
    (f32::from_bits(0x3e9e377a), f32::from_bits(0x3f737871)),
    (f32::from_bits(0x3e3fe0e3), f32::from_bits(0x3f7b772d)),
    (f32::from_bits(0x3d809851), f32::from_bits(0x3f7f7eae)),
    (f32::from_bits(0xbd809851), f32::from_bits(0x3f7f7eae)),
    (f32::from_bits(0xbe3fe0e3), f32::from_bits(0x3f7b772d)),
    (f32::from_bits(0xbe9e377a), f32::from_bits(0x3f737871)),
    (f32::from_bits(0xbed9ffbe), f32::from_bits(0x3f67a2bf)),
    (f32::from_bits(0xbf092bf2), f32::from_bits(0x3f5825e0)),
    (f32::from_bits(0xbf232e38), f32::from_bits(0x3f45405b)),
    (f32::from_bits(0xbf3a9db0), f32::from_bits(0x3f2f3e7b)),
    (f32::from_bits(0xbf4f1bbd), f32::from_bits(0x3f167918)),
    (f32::from_bits(0xbf6055a2), f32::from_bits(0x3ef6a86b)),
    (f32::from_bits(0xbf6e05d5), f32::from_bits(0x3ebc7ad2)),
    (f32::from_bits(0xbf77f511), f32::from_bits(0x3e7ea890)),
    (f32::from_bits(0xbf7dfb3b), f32::from_bits(0x3e00575b)),
    (f32::from_bits(0xbf800000), f32::from_bits(0x250d3132)),
    (f32::from_bits(0xbf7dfb3b), f32::from_bits(0xbe00575b)),
    (f32::from_bits(0xbf77f511), f32::from_bits(0xbe7ea890)),
    (f32::from_bits(0xbf6e05d5), f32::from_bits(0xbebc7ad2)),
    (f32::from_bits(0xbf6055a2), f32::from_bits(0xbef6a86b)),
    (f32::from_bits(0xbf4f1bbd), f32::from_bits(0xbf167918)),
    (f32::from_bits(0xbf3a9db0), f32::from_bits(0xbf2f3e7b)),
    (f32::from_bits(0xbf232e38), f32::from_bits(0xbf45405b)),
    (f32::from_bits(0xbf092bf2), f32::from_bits(0xbf5825e0)),
    (f32::from_bits(0xbed9ffbe), f32::from_bits(0xbf67a2bf)),
    (f32::from_bits(0xbe9e377a), f32::from_bits(0xbf737871)),
    (f32::from_bits(0xbe3fe0e3), f32::from_bits(0xbf7b772d)),
    (f32::from_bits(0xbd809851), f32::from_bits(0xbf7f7eae)),
    (f32::from_bits(0x3d809851), f32::from_bits(0xbf7f7eae)),
    (f32::from_bits(0x3e3fe0e3), f32::from_bits(0xbf7b772d)),
    (f32::from_bits(0x3e9e377a), f32::from_bits(0xbf737871)),
    (f32::from_bits(0x3ed9ffbe), f32::from_bits(0xbf67a2bf)),
    (f32::from_bits(0x3f092bf2), f32::from_bits(0xbf5825e0)),
    (f32::from_bits(0x3f232e38), f32::from_bits(0xbf45405b)),
    (f32::from_bits(0x3f3a9db0), f32::from_bits(0xbf2f3e7b)),
    (f32::from_bits(0x3f4f1bbd), f32::from_bits(0xbf167918)),
    (f32::from_bits(0x3f6055a2), f32::from_bits(0xbef6a86b)),
    (f32::from_bits(0x3f6e05d5), f32::from_bits(0xbebc7ad2)),
    (f32::from_bits(0x3f77f511), f32::from_bits(0xbe7ea890)),
    (f32::from_bits(0x3f7dfb3b), f32::from_bits(0xbe00575b)),
];

/// Parsed `LGSP` triangle soup, already expanded into the interleaved
/// `x y z w r g b a` vertex stream the VAO expects.
struct SpinMesh {
    vertices: Vec<f32>,
    vertex_count: u32,
}

fn spin_u32(bin: &[u8], offset: usize) -> Result<u32, ()> {
    let bytes = bin.get(offset..offset + 4).ok_or(())?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn spin_f32(bin: &[u8], offset: usize) -> Result<f32, ()> {
    let bytes = bin.get(offset..offset + 4).ok_or(())?;
    Ok(f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Validate and expand an embedded `LGSP` v1 file. Every read is bounds
/// checked; a malformed fixture returns `Err` instead of panicking.
fn load_spin_mesh(bin: &[u8]) -> Result<SpinMesh, ()> {
    if bin.len() < 40 {
        return Err(());
    }
    if bin.get(0..4) != Some(b"LGSP") {
        return Err(());
    }
    if spin_u32(bin, 4)? != 1 {
        return Err(());
    }
    let vertex_count = spin_u32(bin, 8)?;
    let index_count = spin_u32(bin, 12)?;
    if index_count % 3 != 0 || vertex_count == 0 || vertex_count != index_count {
        return Err(());
    }
    let triangle_count = index_count / 3;
    let mut bounds = [0.0f32; 6];
    for (axis, bound) in bounds.iter_mut().enumerate() {
        *bound = spin_f32(bin, 16 + axis * 4)?;
    }

    let positions_start = 40usize;
    let positions_len = (vertex_count as usize).checked_mul(12).ok_or(())?;
    let indices_start = positions_start.checked_add(positions_len).ok_or(())?;
    let indices_len = (index_count as usize).checked_mul(4).ok_or(())?;
    let colors_start = indices_start.checked_add(indices_len).ok_or(())?;
    let colors_len = (triangle_count as usize).checked_mul(4).ok_or(())?;
    let expected_len = colors_start.checked_add(colors_len).ok_or(())?;
    if bin.len() != expected_len {
        return Err(());
    }

    let mut positions = Vec::with_capacity(vertex_count as usize * 3);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for index in 0..vertex_count as usize {
        for axis in 0..3 {
            let value = spin_f32(bin, positions_start + (index * 3 + axis) * 4)?;
            if !value.is_finite() {
                return Err(());
            }
            min[axis] = min[axis].min(value);
            max[axis] = max[axis].max(value);
            positions.push(value);
        }
    }
    let computed = [min[0], min[1], min[2], max[0], max[1], max[2]];
    for axis in 0..6 {
        if (computed[axis] - bounds[axis]).abs() > 1.0e-6 {
            return Err(());
        }
    }

    // The soup's index array must be the identity; the colour of record `t`
    // then applies to the three vertices 3t..3t+2.
    for index in 0..index_count as usize {
        if spin_u32(bin, indices_start + index * 4)? != index as u32 {
            return Err(());
        }
    }

    let mut vertices = Vec::with_capacity(vertex_count as usize * 8);
    for triangle in 0..triangle_count as usize {
        let color_offset = colors_start + triangle * 4;
        let color_bytes = bin.get(color_offset..color_offset + 4).ok_or(())?;
        let color = [
            color_bytes[0] as f32 / 255.0,
            color_bytes[1] as f32 / 255.0,
            color_bytes[2] as f32 / 255.0,
            color_bytes[3] as f32 / 255.0,
        ];
        for corner in 0..3 {
            let vertex = (triangle * 3 + corner) * 3;
            vertices.push(positions[vertex]);
            vertices.push(positions[vertex + 1]);
            vertices.push(positions[vertex + 2]);
            vertices.push(1.0);
            vertices.extend_from_slice(&color);
        }
    }
    if vertices.len() != vertex_count as usize * 8 {
        return Err(());
    }

    Ok(SpinMesh {
        vertices,
        vertex_count,
    })
}

/// Column-major 4x4 multiply, identical to the native example.
fn spin_mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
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

/// Column-major right-handed rotation about +Y for a frame index.
fn spin_rotation(frame: u32) -> [f32; 16] {
    let (cos, sin) = match SPIN_ROTATION.get(frame as usize) {
        Some(value) => *value,
        None => (1.0, 0.0),
    };
    [
        cos, 0.0, -sin, 0.0, 0.0, 1.0, 0.0, 0.0, sin, 0.0, cos, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

struct SpinScene {
    ctx: Context,
    program: ProgramId,
    vao: VaoId,
    draw_count: u32,
}

static mut SPIN_SCENES: [Option<SpinScene>; SPIN_MODEL_COUNT as usize] =
    [None, None, None, None];
/// Per-model flag set when the embedded fixture or the scene could not be
/// created, so the ABI can distinguish a bad fixture from a render failure.
static mut SPIN_SCENE_ERRORS: [u32; SPIN_MODEL_COUNT as usize] = [0; SPIN_MODEL_COUNT as usize];

impl SpinScene {
    fn new(model: u32) -> Result<Self, Error> {
        let spec = &SPIN_MODELS[model as usize];
        let mesh = match load_spin_mesh(spec.bin) {
            Ok(mesh) => mesh,
            Err(()) => {
                unsafe {
                    SPIN_SCENE_ERRORS[model as usize] = 1;
                }
                return Err(Error::InvalidParameter);
            }
        };

        let mut ctx = Context::new(SPIN_WIDTH, SPIN_HEIGHT)?;
        ctx.set_viewport(0, 0, SPIN_WIDTH, SPIN_HEIGHT)?;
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
        ctx.buffer_data(buffer, &bytes, Usage::Static)?;
        let vao = ctx.create_vao();
        ctx.vertex_attrib(vao, 0, buffer, 4, 32, 0, 0)?;
        ctx.vertex_attrib(vao, 3, buffer, 4, 32, 16, 0)?;

        let program = match ctx.create_program_from_source(SPIN_VERTEX_SOURCE, SPIN_FRAGMENT_SOURCE)
        {
            Ok(program) => program,
            Err(_) => return Err(Error::InvalidParameter),
        };
        ctx.bind_framebuffer(None)?;

        Ok(Self {
            ctx,
            program,
            vao,
            draw_count: mesh.vertex_count,
        })
    }
}

fn spin_scene(model: u32) -> Result<&'static mut SpinScene, Error> {
    unsafe {
        let slots = &mut *core::ptr::addr_of_mut!(SPIN_SCENES);
        let slot = &mut slots[model as usize];
        if slot.is_none() {
            *slot = Some(SpinScene::new(model)?);
        }
        Ok(slot.as_mut().unwrap())
    }
}

fn render_spin(model: u32, frame: u32) -> Result<[u8; 32], Error> {
    let spec = &SPIN_MODELS[model as usize];
    let scene = spin_scene(model)?;
    let before = scene.ctx.counters();

    // Transparent background by default: the panel composites the RGBA frame
    // over a checkerboard so the alpha channel is visible. Reference and
    // Checkers clears stay opaque.
    scene
        .ctx
        .clear(ClearMask::ALL, rgba([0, 0, 0, 0]), 1.0, 0)?;
    scene.ctx.use_program(scene.program)?;
    let mvp = spin_mul(&spec.view_projection, &spin_rotation(frame));
    scene.ctx.set_uniform_mat4("u_mvp", &mvp)?;
    scene.ctx.bind_vao(scene.vao)?;
    scene
        .ctx
        .draw_arrays(Mode::Triangles, 0, scene.draw_count)?;

    let len = (SPIN_WIDTH as usize) * (SPIN_HEIGHT as usize) * 4;
    unsafe {
        scene
            .ctx
            .read_pixels(0, 0, SPIN_WIDTH, SPIN_HEIGHT, frame_mut(len))?;
        FRAME_LEN = len as u32;
        FRAME_WIDTH = SPIN_WIDTH;
        FRAME_HEIGHT = SPIN_HEIGHT;
    }

    let digest = unsafe { sha256(frame_ref(len)) };
    write_sha_hex(&digest);

    let after = scene.ctx.counters();
    set_stats(before, after, 1, true);
    Ok(digest)
}

// ---------------------------------------------------------------------------
// Exported ABI
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn gpu_abi_version() -> u32 {
    ABI_VERSION
}

#[no_mangle]
pub extern "C" fn gpu_health() -> u32 {
    unsafe { HEALTH }
}

#[no_mangle]
pub extern "C" fn gpu_last_error() -> u32 {
    unsafe { LAST_ERROR }
}

#[no_mangle]
pub extern "C" fn gpu_reset() -> u32 {
    unsafe {
        HEALTH = 0;
        LAST_ERROR = 0;
        FRAME_LEN = 0;
        FRAME_WIDTH = 0;
        FRAME_HEIGHT = 0;
        HASH_LEN = 0;
        SESSION_TICK = 0;
        SNAPSHOT = None;
        SNAPSHOT_TICK = 0;
        SNAPSHOT_DIGEST = [0; 32];
    }
    clear_stats();
    0
}

#[no_mangle]
pub extern "C" fn gpu_run_reference() -> i32 {
    unsafe {
        HEALTH = 0;
        LAST_ERROR = 0;
    }
    match render_reference() {
        Ok(parity) => {
            if !parity {
                unsafe {
                    HEALTH |= 2;
                    LAST_ERROR = 2;
                }
            }
            0
        }
        Err(_) => {
            unsafe {
                HEALTH |= 1;
                LAST_ERROR = 5;
            }
            -1
        }
    }
}

#[no_mangle]
pub extern "C" fn gpu_run_checkers(frame: u32) -> i32 {
    unsafe {
        HEALTH = 0;
        LAST_ERROR = 0;
    }
    if frame > 3 {
        unsafe {
            HEALTH |= 8;
            LAST_ERROR = 4;
        }
        return -2;
    }
    match render_checkers(frame) {
        Ok(parity) => {
            if !parity {
                unsafe {
                    HEALTH |= 4;
                    LAST_ERROR = 3;
                }
            }
            0
        }
        Err(_) => {
            unsafe {
                HEALTH |= 1;
                LAST_ERROR = 5;
            }
            -1
        }
    }
}

/// Reset the Checkers session to tick 0 and publish its frame, hash and stats.
#[no_mangle]
pub extern "C" fn gpu_checkers_session_begin() -> i32 {
    unsafe {
        HEALTH = 0;
        LAST_ERROR = 0;
    }
    let scene = match checkers_scene() {
        Ok(scene) => scene,
        Err(_) => {
            unsafe {
                HEALTH |= 1;
                LAST_ERROR = 5;
            }
            return -1;
        }
    };
    let before = scene.ctx.counters();
    if checkers_tick0(scene).is_err() {
        unsafe {
            HEALTH |= 1;
            LAST_ERROR = 5;
        }
        return -1;
    }
    unsafe {
        SESSION_TICK = 0;
    }
    match checkers_readback(scene, before, 65, 0) {
        Ok(parity) => {
            if !parity {
                unsafe {
                    HEALTH |= 4;
                    LAST_ERROR = 3;
                }
            }
            0
        }
        Err(_) => {
            unsafe {
                HEALTH |= 1;
                LAST_ERROR = 5;
            }
            -1
        }
    }
}

/// Advance the Checkers session by exactly one move: tick 0→20 or 20→40.
///
/// Returns 0 on success, -3 when the session is already at tick 40, and -1 for
/// a render failure. A rejected step never wraps or replays from tick 0.
#[no_mangle]
pub extern "C" fn gpu_checkers_session_step() -> i32 {
    unsafe {
        HEALTH = 0;
        LAST_ERROR = 0;
    }
    let tick = unsafe { SESSION_TICK };
    if tick != 0 && tick != 20 {
        unsafe {
            HEALTH |= 8;
            LAST_ERROR = 8;
        }
        return -3;
    }
    let scene = match checkers_scene() {
        Ok(scene) => scene,
        Err(_) => {
            unsafe {
                HEALTH |= 1;
                LAST_ERROR = 5;
            }
            return -1;
        }
    };
    let before = scene.ctx.counters();
    let (result, next_tick, expected_index) = if tick == 0 {
        (checkers_step_20(scene), 20, 1)
    } else {
        (checkers_step_40(scene), 40, 2)
    };
    if result.is_err() {
        unsafe {
            HEALTH |= 1;
            LAST_ERROR = 5;
        }
        return -1;
    }
    match checkers_readback(scene, before, 2, expected_index) {
        Ok(parity) => {
            unsafe {
                SESSION_TICK = next_tick;
            }
            if !parity {
                unsafe {
                    HEALTH |= 4;
                    LAST_ERROR = 3;
                }
            }
            0
        }
        Err(_) => {
            unsafe {
                HEALTH |= 1;
                LAST_ERROR = 5;
            }
            -1
        }
    }
}

fn snapshot_header_ok(bytes: &[u8]) -> bool {
    if bytes.len() < 8 {
        return false;
    }
    let magic = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    magic == 0x4c47_4c45 && version == 1
}

/// Capture the current Checkers context into the bridge-owned snapshot slot.
#[no_mangle]
pub extern "C" fn gpu_snapshot_store() -> i32 {
    unsafe {
        HEALTH = 0;
        LAST_ERROR = 0;
    }
    let scene = match checkers_scene() {
        Ok(scene) => scene,
        Err(_) => {
            unsafe {
                HEALTH |= 1;
                LAST_ERROR = 5;
            }
            return -1;
        }
    };
    let bytes = scene.ctx.snapshot();
    if !snapshot_header_ok(&bytes) {
        unsafe {
            HEALTH |= 8;
            LAST_ERROR = 9;
        }
        return -1;
    }
    let digest = sha256(&bytes);
    unsafe {
        SNAPSHOT = Some(bytes);
        SNAPSHOT_TICK = SESSION_TICK;
        SNAPSHOT_DIGEST = digest;
    }
    0
}

/// Restore the saved snapshot into the Checkers context.
///
/// The magic/version header and the SHA-256 digest stored at capture time are
/// checked first. Only then does the context's `restore` validate the complete
/// stream, and it replaces live state only after that validation succeeds.
/// Absent, header-corrupt or payload-corrupt snapshots leave the live frame,
/// hash and session tick untouched.
#[no_mangle]
pub extern "C" fn gpu_snapshot_restore() -> i32 {
    unsafe {
        HEALTH = 0;
        LAST_ERROR = 0;
    }
    let bytes = match unsafe {
        let slot = &*core::ptr::addr_of!(SNAPSHOT);
        slot.as_deref()
    } {
        Some(bytes) if snapshot_header_ok(bytes) => bytes,
        _ => {
            unsafe {
                HEALTH |= 8;
                LAST_ERROR = 9;
            }
            return -1;
        }
    };
    let expected_digest = unsafe { SNAPSHOT_DIGEST };
    if sha256(bytes) != expected_digest {
        unsafe {
            HEALTH |= 8;
            LAST_ERROR = 9;
        }
        return -1;
    }
    let saved_tick = unsafe { SNAPSHOT_TICK };
    if saved_tick != 0 && saved_tick != 20 && saved_tick != 40 {
        unsafe {
            HEALTH |= 8;
            LAST_ERROR = 9;
        }
        return -1;
    }
    let scene = match checkers_scene() {
        Ok(scene) => scene,
        Err(_) => {
            unsafe {
                HEALTH |= 1;
                LAST_ERROR = 5;
            }
            return -1;
        }
    };
    let before = scene.ctx.counters();
    if scene.ctx.restore(bytes).is_err() {
        unsafe {
            HEALTH |= 8;
            LAST_ERROR = 9;
        }
        return -1;
    }
    unsafe {
        SESSION_TICK = saved_tick;
    }
    match checkers_readback(scene, before, 0, checkers_expected_index(saved_tick)) {
        Ok(_) => 0,
        Err(_) => {
            unsafe {
                HEALTH |= 1;
                LAST_ERROR = 5;
            }
            -1
        }
    }
}

/// Tick saved with the bridge-owned snapshot (0 when no snapshot is stored).
#[no_mangle]
pub extern "C" fn gpu_snapshot_tick() -> u32 {
    unsafe { SNAPSHOT_TICK }
}

/// Byte length of the bridge-owned snapshot (0 when none is stored).
#[no_mangle]
pub extern "C" fn gpu_snapshot_len() -> u32 {
    unsafe {
        let slot = &*core::ptr::addr_of!(SNAPSHOT);
        slot.as_ref().map(|bytes| bytes.len() as u32).unwrap_or(0)
    }
}

/// Number of models in the spin registry (4: gem, npu, human, buddha).
#[no_mangle]
pub extern "C" fn gpu_spin_models() -> u32 {
    SPIN_MODEL_COUNT
}

/// Number of frames in every spin loop.
#[no_mangle]
pub extern "C" fn gpu_spin_frames() -> u32 {
    SPIN_FRAME_COUNT
}

/// Render one frame (0..49) of one model (0..3) into the shared frame buffer.
///
/// Returns 0 on success, -4 for a model outside the registry, -2 for a frame
/// outside the 50-frame loop, and -1/-3 for a render or fixture failure.
#[no_mangle]
pub extern "C" fn gpu_run_spin(model: u32, frame: u32) -> i32 {
    unsafe {
        HEALTH = 0;
        LAST_ERROR = 0;
        if (model as usize) < SPIN_MODEL_COUNT as usize {
            SPIN_SCENE_ERRORS[model as usize] = 0;
        }
    }
    if model >= SPIN_MODEL_COUNT {
        unsafe {
            HEALTH |= 8;
            LAST_ERROR = 7;
        }
        return -4;
    }
    if frame >= SPIN_FRAME_COUNT {
        unsafe {
            HEALTH |= 8;
            LAST_ERROR = 4;
        }
        return -2;
    }
    match render_spin(model, frame) {
        Ok(_) => 0,
        Err(_) => unsafe {
            HEALTH |= 1;
            let fixture_error = SPIN_SCENE_ERRORS[model as usize] != 0;
            LAST_ERROR = if fixture_error { 6 } else { 5 };
            -if fixture_error { 3 } else { 1 }
        },
    }
}

/// Compatibility alias for the first spin model (the gem).
#[no_mangle]
pub extern "C" fn gpu_run_gem(frame: u32) -> i32 {
    gpu_run_spin(0, frame)
}

/// Compatibility alias for the spin loop length.
#[no_mangle]
pub extern "C" fn gpu_gem_frames() -> u32 {
    SPIN_FRAME_COUNT
}

#[no_mangle]
pub extern "C" fn gpu_frame_ptr() -> *const u8 {
    core::ptr::addr_of!(FRAME).cast::<u8>()
}

#[no_mangle]
pub extern "C" fn gpu_frame_len() -> u32 {
    unsafe { FRAME_LEN }
}

#[no_mangle]
pub extern "C" fn gpu_frame_width() -> u32 {
    unsafe { FRAME_WIDTH }
}

#[no_mangle]
pub extern "C" fn gpu_frame_height() -> u32 {
    unsafe { FRAME_HEIGHT }
}

#[no_mangle]
pub extern "C" fn gpu_hash_ptr() -> *const u8 {
    core::ptr::addr_of!(HASH_BUF).cast::<u8>()
}

#[no_mangle]
pub extern "C" fn gpu_hash_len() -> u32 {
    unsafe { HASH_LEN }
}

#[no_mangle]
pub extern "C" fn gpu_stats_ptr() -> *const f64 {
    core::ptr::addr_of!(STATS).cast::<f64>()
}

#[no_mangle]
pub extern "C" fn gpu_stats_len() -> u32 {
    8
}
