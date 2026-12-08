//! M2 deterministic ES 3.1-style compute capability.
//!
//! This module adds workgroup dispatch, storage buffers (SSBOs), optional
//! image stores and phase barriers to the M0 context. It is deliberately a
//! *capability profile*: there are no atomics, no indirect dispatch, no shader
//! compiler and no unordered writes. `ComputeProgram` is a small enum of
//! built-in workloads selected by name and parameterised by [`ComputeUniforms`].
//!
//! # Browser path
//!
//! Compute is a **native / WebGPU** feature. It is never WebGL2: the GLES
//! profile's browser parity claim covers M0/M1/M3 only, not this module.
//!
//! # Execution model
//!
//! A dispatch is one deterministic, single-threaded operation. Workgroups are
//! visited `x` fastest, then `y`, then `z`; inside a workgroup invocations are
//! visited `x` fastest, then `y`, then `z`. The local workgroup size is
//! [`LOCAL_SIZE`] (`8 x 8 x 1`, 64 invocations). Every invocation that maps
//! outside the workload image still counts as an invocation but performs no
//! work.
//!
//! Because the built-in workloads never have two invocations write the same
//! location, executing one invocation at a time gives the same bytes as a
//! parallel schedule. `dispatch` rejects an aliased input/output pair rather
//! than defining an in-place result.
//!
//! # Barriers and snapshots
//!
//! [`Context::barrier`] marks a phase boundary. The two-phase `Normalize`
//! workload runs all phase-0 row reductions for every invocation before any
//! phase-1 invocation executes, so phase 1 observes complete partial sums.
//! Snapshots are defined **between dispatches**: a dispatch either has run to
//! completion or has not begun. Snapshotting an in-flight dispatch is
//! impossible through the public API because `dispatch` borrows the context
//! mutably for its whole duration; that case is explicitly deferred, not
//! silently approximated.
//!
//! # Storage state and snapshot compatibility
//!
//! `lib.rs` is shared with the M0 owner and is not editable by this module.
//! Compute bindings, uniforms and counters are therefore stored in one
//! reserved internal buffer whose payload begins with the eight bytes
//! `LGLE-CMP`. That buffer is an ordinary `Buffer` object, so the existing
//! [`Context::snapshot`] / [`Context::restore`] serialisation round-trips it
//! without a format change. Storage buffers are ordinary `Buffer` objects too.
//! The reserved buffer is invisible to storage-buffer reads, writes and binds;
//! callers must not depend on numeric handle values. The clean follow-up is a
//! `compute: ComputeState` field in `Context` plus explicit snapshot fields,
//! which needs coordinated `lib.rs` edits.
//!
//! # Counter cost model
//!
//! `cycles` is simulated, not wall-clock: 16 per workgroup, 1 per invocation,
//! 2 per SSBO read, 2 per SSBO write, and 4 per image store. `texture_samples`
//! is zero for the built-in workloads because they read only SSBOs; image
//! stores are counted separately.

use alloc::vec;
use alloc::vec::Vec;

use crate::object::Buffer;
use crate::{BufferId, Context, Error, Format, TextureId, Usage};

/// Local workgroup size used by every built-in workload.
pub const LOCAL_SIZE: [u32; 3] = [8, 8, 1];

/// Number of storage-buffer binding slots.
pub const STORAGE_BINDINGS: u32 = 8;

/// Largest storage buffer this profile will allocate (16 MiB).
pub const MAX_STORAGE_BYTES: usize = 16 * 1024 * 1024;

/// Largest number of workgroups in one dispatch.
pub const MAX_WORKGROUPS: u64 = 1 << 16;

const MAX_PIXELS: u64 = (MAX_STORAGE_BYTES / 4) as u64;

const CYCLES_PER_WORKGROUP: u64 = 16;
const CYCLES_PER_INVOCATION: u64 = 1;
const CYCLES_PER_SSBO_READ: u64 = 2;
const CYCLES_PER_SSBO_WRITE: u64 = 2;
const CYCLES_PER_IMAGE_STORE: u64 = 4;

const UNBOUND: u32 = u32::MAX;
const STATE_MAGIC: [u8; 8] = *b"LGLE-CMP";
const STATE_VERSION: u32 = 1;
const BINDING_SLOTS: usize = STORAGE_BINDINGS as usize;
const KERNEL_SIZE: usize = 9;

// `State` byte layout. Kept explicit so the hidden buffer stays stable across
// snapshots and so adding fields is a deliberate version bump.
const OFF_BINDINGS: usize = 12;
const OFF_INPUT: usize = OFF_BINDINGS + BINDING_SLOTS * 4;
const OFF_OUTPUT: usize = OFF_INPUT + 4;
const OFF_WIDTH: usize = OFF_OUTPUT + 4;
const OFF_HEIGHT: usize = OFF_WIDTH + 4;
const OFF_DIVISOR: usize = OFF_HEIGHT + 4;
const OFF_BIAS: usize = OFF_DIVISOR + 4;
const OFF_KERNEL: usize = OFF_BIAS + 4;
const OFF_IMAGE_PRESENT: usize = OFF_KERNEL + KERNEL_SIZE * 4;
const OFF_IMAGE_ID: usize = OFF_IMAGE_PRESENT + 4;
const OFF_COUNTERS: usize = OFF_IMAGE_ID + 4;
const STATE_LEN: usize = OFF_COUNTERS + 9 * 8;

/// Uniform values shared by the built-in compute workloads.
///
/// `input` and `output` are storage-buffer binding indices (see
/// [`Context::bind_storage_buffer`]), not handle ids. A storage pixel is one
/// little-endian `u32` containing `R << 24 | G << 16 | B << 8 | A`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComputeUniforms {
    /// Binding index of the source image.
    pub input: u32,
    /// Binding index of the destination image.
    pub output: u32,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// 3x3 kernel, row-major, used by [`ComputeProgram::Convolve3x3`].
    pub kernel: [i32; 9],
    /// Positive divisor applied after the kernel sum and bias.
    pub divisor: i32,
    /// Integer bias added to the kernel sum before division.
    pub bias: i32,
    /// Optional RGBA8 texture received by the image store.
    pub image: Option<TextureId>,
}

impl Default for ComputeUniforms {
    fn default() -> Self {
        ComputeUniforms {
            input: 0,
            output: 1,
            width: 0,
            height: 0,
            kernel: [0, 0, 0, 0, 1, 0, 0, 0, 0],
            divisor: 1,
            bias: 0,
            image: None,
        }
    }
}

/// Built-in compute workloads. A GLSL front end is explicitly out of scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComputeProgram {
    /// Integer 3x3 convolution over RGB, clamp-to-edge, alpha copied from the
    /// centre texel. `out = clamp((sum(kernel * sample) + bias) / divisor, 0, 255)`
    /// with division truncating toward zero. Single phase.
    Convolve3x3,
    /// Two-phase u8 normalisation. Phase 0 computes per-row per-channel
    /// min/max; the barrier publishes those partials; phase 1 reduces the
    /// partials and maps each RGB channel into `0..=255`. Alpha is copied
    /// through. A constant channel normalises to zero.
    Normalize,
}

/// Deterministic compute counters. `simulated_cycles` uses the fixed model in
/// the module documentation and is never wall-clock time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ComputeCounters {
    pub dispatches: u64,
    pub workgroups: u64,
    pub invocations: u64,
    pub ssbo_reads: u64,
    pub ssbo_writes: u64,
    pub texture_samples: u64,
    pub image_stores: u64,
    pub bytes_written: u64,
    pub cycles: u64,
}

impl ComputeCounters {
    fn add(&mut self, other: &ComputeCounters) {
        self.dispatches += other.dispatches;
        self.workgroups += other.workgroups;
        self.invocations += other.invocations;
        self.ssbo_reads += other.ssbo_reads;
        self.ssbo_writes += other.ssbo_writes;
        self.texture_samples += other.texture_samples;
        self.image_stores += other.image_stores;
        self.bytes_written += other.bytes_written;
        self.cycles += other.cycles;
    }
}

#[derive(Debug, Clone, Copy)]
struct State {
    bindings: [Option<BufferId>; BINDING_SLOTS],
    uniforms: ComputeUniforms,
    counters: ComputeCounters,
}

impl Default for State {
    fn default() -> Self {
        State {
            bindings: [None; BINDING_SLOTS],
            uniforms: ComputeUniforms::default(),
            counters: ComputeCounters::default(),
        }
    }
}

impl State {
    fn decode(data: &[u8]) -> Option<State> {
        if data.len() != STATE_LEN || data[..8] != STATE_MAGIC[..] {
            return None;
        }
        if read_u32(data, 8) != STATE_VERSION {
            return None;
        }
        let mut bindings = [None; BINDING_SLOTS];
        for (index, slot) in bindings.iter_mut().enumerate() {
            let raw = read_u32(data, OFF_BINDINGS + index * 4);
            if raw != UNBOUND {
                *slot = Some(BufferId(raw));
            }
        }
        let mut kernel = [0i32; KERNEL_SIZE];
        for (index, value) in kernel.iter_mut().enumerate() {
            *value = read_u32(data, OFF_KERNEL + index * 4) as i32;
        }
        let image_present = read_u32(data, OFF_IMAGE_PRESENT);
        let image = if image_present == 1 {
            Some(TextureId(read_u32(data, OFF_IMAGE_ID)))
        } else {
            None
        };
        let uniforms = ComputeUniforms {
            input: read_u32(data, OFF_INPUT),
            output: read_u32(data, OFF_OUTPUT),
            width: read_u32(data, OFF_WIDTH),
            height: read_u32(data, OFF_HEIGHT),
            kernel,
            divisor: read_u32(data, OFF_DIVISOR) as i32,
            bias: read_u32(data, OFF_BIAS) as i32,
            image,
        };
        let counters = ComputeCounters {
            dispatches: read_u64(data, OFF_COUNTERS),
            workgroups: read_u64(data, OFF_COUNTERS + 8),
            invocations: read_u64(data, OFF_COUNTERS + 16),
            ssbo_reads: read_u64(data, OFF_COUNTERS + 24),
            ssbo_writes: read_u64(data, OFF_COUNTERS + 32),
            texture_samples: read_u64(data, OFF_COUNTERS + 40),
            image_stores: read_u64(data, OFF_COUNTERS + 48),
            bytes_written: read_u64(data, OFF_COUNTERS + 56),
            cycles: read_u64(data, OFF_COUNTERS + 64),
        };
        Some(State {
            bindings,
            uniforms,
            counters,
        })
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(STATE_LEN);
        out.extend_from_slice(&STATE_MAGIC);
        push_u32(&mut out, STATE_VERSION);
        for slot in &self.bindings {
            push_u32(&mut out, slot.map_or(UNBOUND, |id| id.0));
        }
        push_u32(&mut out, self.uniforms.input);
        push_u32(&mut out, self.uniforms.output);
        push_u32(&mut out, self.uniforms.width);
        push_u32(&mut out, self.uniforms.height);
        push_u32(&mut out, self.uniforms.divisor as u32);
        push_u32(&mut out, self.uniforms.bias as u32);
        for value in self.uniforms.kernel {
            push_u32(&mut out, value as u32);
        }
        match self.uniforms.image {
            Some(id) => {
                push_u32(&mut out, 1);
                push_u32(&mut out, id.0);
            }
            None => {
                push_u32(&mut out, 0);
                push_u32(&mut out, 0);
            }
        }
        let counters = &self.counters;
        push_u64(&mut out, counters.dispatches);
        push_u64(&mut out, counters.workgroups);
        push_u64(&mut out, counters.invocations);
        push_u64(&mut out, counters.ssbo_reads);
        push_u64(&mut out, counters.ssbo_writes);
        push_u64(&mut out, counters.texture_samples);
        push_u64(&mut out, counters.image_stores);
        push_u64(&mut out, counters.bytes_written);
        push_u64(&mut out, counters.cycles);
        out
    }
}

impl Context {
    /// Allocate a zero-initialised storage buffer of `bytes` bytes.
    ///
    /// The size must be a non-zero multiple of four and at most
    /// [`MAX_STORAGE_BYTES`]; otherwise `InvalidDimensions` is returned.
    /// Storage buffers are ordinary buffers, so `buffer_data` can resize them
    /// and the existing snapshot serialises their contents.
    pub fn create_storage_buffer(&mut self, bytes: usize) -> Result<BufferId, Error> {
        if bytes == 0 || !bytes.is_multiple_of(4) || bytes > MAX_STORAGE_BYTES {
            return Err(Error::InvalidDimensions);
        }
        let mut data = Vec::new();
        data.try_reserve_exact(bytes)
            .map_err(|_| Error::InvalidDimensions)?;
        data.resize(bytes, 0);
        let id = BufferId(self.buffers.len() as u32);
        self.buffers.push(Buffer {
            data,
            usage: Usage::Dynamic,
        });
        Ok(id)
    }

    /// Number of `u32` elements readable from a storage buffer.
    pub fn storage_len_u32(&self, buffer: BufferId) -> Result<u32, Error> {
        let buffer = self
            .buffers
            .get(buffer.0 as usize)
            .ok_or(Error::InvalidHandle)?;
        if self.is_state_buffer(buffer) {
            return Err(Error::InvalidParameter);
        }
        Ok((buffer.data.len() / 4) as u32)
    }

    /// Bind a storage buffer to one of [`STORAGE_BINDINGS`] slots.
    pub fn bind_storage_buffer(&mut self, binding: u32, buffer: BufferId) -> Result<(), Error> {
        if binding >= STORAGE_BINDINGS {
            return Err(Error::InvalidParameter);
        }
        let object = self
            .buffers
            .get(buffer.0 as usize)
            .ok_or(Error::InvalidHandle)?;
        if self.is_state_buffer(object) {
            return Err(Error::InvalidParameter);
        }
        if !object.data.len().is_multiple_of(4) {
            return Err(Error::InvalidDimensions);
        }
        let mut state = self.load_state();
        state.bindings[binding as usize] = Some(buffer);
        self.save_state(&state);
        Ok(())
    }

    /// Clear a storage-buffer binding slot.
    pub fn unbind_storage_buffer(&mut self, binding: u32) -> Result<(), Error> {
        if binding >= STORAGE_BINDINGS {
            return Err(Error::InvalidParameter);
        }
        let mut state = self.load_state();
        state.bindings[binding as usize] = None;
        self.save_state(&state);
        Ok(())
    }

    /// Read one little-endian `u32` from a storage buffer.
    ///
    /// An out-of-range index returns `BufferOutOfBounds`; it never panics.
    pub fn storage_read_u32(&self, buffer: BufferId, index: u32) -> Result<u32, Error> {
        let object = self
            .buffers
            .get(buffer.0 as usize)
            .ok_or(Error::InvalidHandle)?;
        if self.is_state_buffer(object) {
            return Err(Error::InvalidParameter);
        }
        let at = (index as usize)
            .checked_mul(4)
            .ok_or(Error::BufferOutOfBounds)?;
        let end = at.checked_add(4).ok_or(Error::BufferOutOfBounds)?;
        if end > object.data.len() {
            return Err(Error::BufferOutOfBounds);
        }
        Ok(u32::from_le_bytes([
            object.data[at],
            object.data[at + 1],
            object.data[at + 2],
            object.data[at + 3],
        ]))
    }

    /// Write one little-endian `u32` into a storage buffer.
    ///
    /// An out-of-range index returns `BufferOutOfBounds`; it never panics.
    pub fn storage_write_u32(
        &mut self,
        buffer: BufferId,
        index: u32,
        value: u32,
    ) -> Result<(), Error> {
        let existing = self
            .buffers
            .get(buffer.0 as usize)
            .ok_or(Error::InvalidHandle)?;
        if self.is_state_buffer(existing) {
            return Err(Error::InvalidParameter);
        }
        let object = self
            .buffers
            .get_mut(buffer.0 as usize)
            .ok_or(Error::InvalidHandle)?;
        let at = (index as usize)
            .checked_mul(4)
            .ok_or(Error::BufferOutOfBounds)?;
        let end = at.checked_add(4).ok_or(Error::BufferOutOfBounds)?;
        if end > object.data.len() {
            return Err(Error::BufferOutOfBounds);
        }
        object.data[at..end].copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    /// Install the uniforms used by the next dispatch.
    ///
    /// The descriptor is validated eagerly: binding slots, image dimensions,
    /// divisor sign and the optional image texture format are all checked.
    pub fn set_compute_uniforms(&mut self, uniforms: ComputeUniforms) -> Result<(), Error> {
        if uniforms.input >= STORAGE_BINDINGS || uniforms.output >= STORAGE_BINDINGS {
            return Err(Error::InvalidParameter);
        }
        pixel_count(uniforms.width, uniforms.height)?;
        if uniforms.divisor <= 0 {
            return Err(Error::InvalidParameter);
        }
        if let Some(image) = uniforms.image {
            let texture = self
                .textures
                .get(image.0 as usize)
                .ok_or(Error::InvalidHandle)?;
            if texture.format != Format::Rgba8 {
                return Err(Error::UnsupportedFormat);
            }
            if texture.width < uniforms.width || texture.height < uniforms.height {
                return Err(Error::InvalidDimensions);
            }
        }
        let mut state = self.load_state();
        state.uniforms = uniforms;
        self.save_state(&state);
        Ok(())
    }

    /// Current compute uniforms (defaults before the first set).
    pub fn compute_uniforms(&self) -> ComputeUniforms {
        self.load_state().uniforms
    }

    /// Accumulated compute counters.
    pub fn compute_counters(&self) -> ComputeCounters {
        self.load_state().counters
    }

    /// Phase boundary between dispatch phases.
    ///
    /// A dispatch is synchronous, so no phase is ever in flight when user code
    /// calls this; the call is a defined no-op and exists as an explicit
    /// ordering marker. Inside the built-in two-phase workloads the engine
    /// crosses the same boundary: every invocation finishes phase 0 before any
    /// invocation starts phase 1.
    pub fn barrier(&mut self) {}

    /// Run `program` over `groups` workgroups.
    ///
    /// Group order is `x` fastest, then `y`, then `z`; invocation order is the
    /// same inside each workgroup. The dispatch must supply at least
    /// `ceil(width / 8)` groups on x and `ceil(height / 8)` groups on y. Extra
    /// groups are visited and counted but do no work (z groups above zero are
    /// idle). A zero group count is an empty, successful dispatch.
    ///
    /// Returns the *total* counters after the dispatch, matching
    /// [`Context::compute_counters`].
    pub fn dispatch(
        &mut self,
        groups: [u32; 3],
        program: ComputeProgram,
    ) -> Result<ComputeCounters, Error> {
        let state = self.load_state();
        let uniforms = state.uniforms;
        let pixels = pixel_count(uniforms.width, uniforms.height)?;
        let workgroups = groups
            .iter()
            .try_fold(1u64, |total, &group| total.checked_mul(group as u64))
            .ok_or(Error::InvalidDimensions)?;
        if groups.contains(&0) {
            return Ok(state.counters);
        }
        if workgroups > MAX_WORKGROUPS {
            return Err(Error::InvalidDimensions);
        }
        let needed_x = uniforms.width.div_ceil(LOCAL_SIZE[0]);
        let needed_y = uniforms.height.div_ceil(LOCAL_SIZE[1]);
        if groups[0] < needed_x || groups[1] < needed_y {
            return Err(Error::InvalidDimensions);
        }
        if matches!(program, ComputeProgram::Normalize) {
            // Phase 0 keeps six u32 partials per row; keep the transient
            // allocation inside the same documented storage bound.
            let scratch_bytes = (uniforms.height as usize)
                .checked_mul(6 * 4)
                .ok_or(Error::InvalidDimensions)?;
            if scratch_bytes > MAX_STORAGE_BYTES {
                return Err(Error::InvalidDimensions);
            }
        }

        let input_id = state.bindings[uniforms.input as usize].ok_or(Error::MissingBinding)?;
        let output_id = state.bindings[uniforms.output as usize].ok_or(Error::MissingBinding)?;
        if input_id == output_id {
            return Err(Error::InvalidParameter);
        }
        let input = read_pixels_from_buffer(&self.buffers, input_id, pixels)?;
        let output_object = self
            .buffers
            .get(output_id.0 as usize)
            .ok_or(Error::InvalidHandle)?;
        if output_object.data.len() < pixels * 4 {
            return Err(Error::BufferOutOfBounds);
        }

        let image_index = match uniforms.image {
            None => None,
            Some(id) => {
                let texture = self
                    .textures
                    .get(id.0 as usize)
                    .ok_or(Error::InvalidHandle)?;
                if texture.format != Format::Rgba8 {
                    return Err(Error::UnsupportedFormat);
                }
                if texture.width < uniforms.width || texture.height < uniforms.height {
                    return Err(Error::InvalidDimensions);
                }
                Some(id.0 as usize)
            }
        };

        let (output, reads) = match program {
            ComputeProgram::Convolve3x3 => (
                convolve_pixels(&input, &uniforms, groups),
                pixels as u64 * 9,
            ),
            ComputeProgram::Normalize => (
                normalize_pixels(&input, &uniforms, groups),
                pixels as u64 * 2,
            ),
        };

        let mut delta = ComputeCounters {
            dispatches: 1,
            workgroups,
            invocations: workgroups
                * (LOCAL_SIZE[0] as u64)
                * (LOCAL_SIZE[1] as u64)
                * (LOCAL_SIZE[2] as u64),
            ssbo_reads: reads,
            ssbo_writes: pixels as u64,
            texture_samples: 0,
            image_stores: 0,
            bytes_written: (pixels as u64) * 4,
            cycles: 0,
        };

        write_pixels_to_buffer(
            self.buffers
                .get_mut(output_id.0 as usize)
                .ok_or(Error::InvalidHandle)?,
            &output,
        );

        if let Some(index) = image_index {
            let texture = self.textures.get_mut(index).ok_or(Error::InvalidHandle)?;
            store_image(texture, &output, uniforms.width);
            delta.image_stores = pixels as u64;
            delta.bytes_written += (pixels as u64) * 4;
        }

        delta.cycles = delta.workgroups * CYCLES_PER_WORKGROUP
            + delta.invocations * CYCLES_PER_INVOCATION
            + delta.ssbo_reads * CYCLES_PER_SSBO_READ
            + delta.ssbo_writes * CYCLES_PER_SSBO_WRITE
            + delta.image_stores * CYCLES_PER_IMAGE_STORE;

        let mut state = self.load_state();
        state.counters.add(&delta);
        let totals = state.counters;
        self.save_state(&state);
        Ok(totals)
    }

    fn load_state(&self) -> State {
        find_state(&self.buffers)
            .and_then(|index| State::decode(&self.buffers[index].data))
            .unwrap_or_default()
    }

    fn save_state(&mut self, state: &State) {
        let data = state.encode();
        match find_state(&self.buffers) {
            Some(index) => self.buffers[index].data = data,
            None => self.buffers.push(Buffer {
                data,
                usage: Usage::Dynamic,
            }),
        }
    }

    fn is_state_buffer(&self, buffer: &Buffer) -> bool {
        buffer.data.len() == STATE_LEN && State::decode(&buffer.data).is_some()
    }
}

fn find_state(buffers: &[Buffer]) -> Option<usize> {
    buffers
        .iter()
        .position(|buffer| buffer.data.len() == STATE_LEN && State::decode(&buffer.data).is_some())
}

fn pixel_count(width: u32, height: u32) -> Result<usize, Error> {
    let count = (width as u64)
        .checked_mul(height as u64)
        .ok_or(Error::InvalidDimensions)?;
    if count == 0 || count > MAX_PIXELS {
        return Err(Error::InvalidDimensions);
    }
    Ok(count as usize)
}

fn read_pixels_from_buffer(
    buffers: &[Buffer],
    id: BufferId,
    count: usize,
) -> Result<Vec<u32>, Error> {
    let buffer = buffers.get(id.0 as usize).ok_or(Error::InvalidHandle)?;
    let needed = count.checked_mul(4).ok_or(Error::BufferOutOfBounds)?;
    if buffer.data.len() < needed {
        return Err(Error::BufferOutOfBounds);
    }
    let mut pixels = Vec::with_capacity(count);
    for chunk in buffer.data[..needed].as_chunks::<4>().0 {
        pixels.push(u32::from_le_bytes(*chunk));
    }
    Ok(pixels)
}

fn write_pixels_to_buffer(buffer: &mut Buffer, pixels: &[u32]) {
    for (index, value) in pixels.iter().enumerate() {
        let at = index * 4;
        buffer.data[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
}

fn channel(pixel: u32, channel: usize) -> u32 {
    (pixel >> (24 - channel * 8)) & 0xff
}

fn pack(r: u32, g: u32, b: u32, a: u32) -> u32 {
    (r << 24) | (g << 16) | (b << 8) | a
}

fn convolve_pixels(input: &[u32], uniforms: &ComputeUniforms, groups: [u32; 3]) -> Vec<u32> {
    let width = uniforms.width as i32;
    let height = uniforms.height as i32;
    let mut output = vec![0u32; input.len()];
    let divisor = uniforms.divisor as i64;
    for gz in 0..groups[2] {
        for gy in 0..groups[1] {
            for gx in 0..groups[0] {
                for lz in 0..LOCAL_SIZE[2] {
                    for ly in 0..LOCAL_SIZE[1] {
                        for lx in 0..LOCAL_SIZE[0] {
                            if gz != 0 || lz != 0 {
                                continue;
                            }
                            let x = (gx * LOCAL_SIZE[0] + lx) as i32;
                            let y = (gy * LOCAL_SIZE[1] + ly) as i32;
                            if x >= width || y >= height {
                                continue;
                            }
                            let mut sums = [0i64; 3];
                            for ky in -1..=1 {
                                for kx in -1..=1 {
                                    let sx = (x + kx).clamp(0, width - 1) as u32;
                                    let sy = (y + ky).clamp(0, height - 1) as u32;
                                    let sample = input[(sy * uniforms.width + sx) as usize];
                                    let weight =
                                        uniforms.kernel[((ky + 1) * 3 + (kx + 1)) as usize] as i64;
                                    for (slot, sum) in sums.iter_mut().enumerate() {
                                        *sum += weight * channel(sample, slot) as i64;
                                    }
                                }
                            }
                            let mut channels = [0u32; 4];
                            for (slot, sum) in sums.iter().enumerate() {
                                let value = (sum + uniforms.bias as i64) / divisor;
                                channels[slot] = value.clamp(0, 255) as u32;
                            }
                            let centre = input[(y as u32 * uniforms.width + x as u32) as usize];
                            channels[3] = channel(centre, 3);
                            output[(y as u32 * uniforms.width + x as u32) as usize] =
                                pack(channels[0], channels[1], channels[2], channels[3]);
                        }
                    }
                }
            }
        }
    }
    output
}

fn normalize_pixels(input: &[u32], uniforms: &ComputeUniforms, groups: [u32; 3]) -> Vec<u32> {
    const SENTINEL: u32 = 0xdead_beef;

    let width = uniforms.width;
    let height = uniforms.height;
    let rows = height as usize;
    // Per row: three channel minima followed by three channel maxima. Phase 1
    // reduces these read-only; no invocation shares a write location.
    let mut scratch = vec![SENTINEL; rows * 6];

    // Phase 0: one invocation per row performs the row reduction serially.
    for gz in 0..groups[2] {
        for gy in 0..groups[1] {
            for gx in 0..groups[0] {
                for lz in 0..LOCAL_SIZE[2] {
                    for ly in 0..LOCAL_SIZE[1] {
                        for lx in 0..LOCAL_SIZE[0] {
                            if gz != 0 || gx != 0 || lz != 0 || lx != 0 {
                                continue;
                            }
                            let row = gy * LOCAL_SIZE[1] + ly;
                            if row >= height {
                                continue;
                            }
                            let mut minima = [255u32; 3];
                            let mut maxima = [0u32; 3];
                            for x in 0..width {
                                let pixel = input[(row * width + x) as usize];
                                for slot in 0..3 {
                                    let value = channel(pixel, slot);
                                    minima[slot] = minima[slot].min(value);
                                    maxima[slot] = maxima[slot].max(value);
                                }
                            }
                            let at = row as usize * 6;
                            scratch[at..at + 3].copy_from_slice(&minima);
                            scratch[at + 3..at + 6].copy_from_slice(&maxima);
                        }
                    }
                }
            }
        }
    }

    // Barrier: every phase-0 row partial above is complete before phase 1.
    phase_barrier();

    // Phase 1: each invocation normalises one pixel using the global reduction.
    let mut output = vec![0u32; input.len()];
    for gz in 0..groups[2] {
        for gy in 0..groups[1] {
            for gx in 0..groups[0] {
                for lz in 0..LOCAL_SIZE[2] {
                    for ly in 0..LOCAL_SIZE[1] {
                        for lx in 0..LOCAL_SIZE[0] {
                            if gz != 0 || lz != 0 {
                                continue;
                            }
                            let x = gx * LOCAL_SIZE[0] + lx;
                            let y = gy * LOCAL_SIZE[1] + ly;
                            if x >= width || y >= height {
                                continue;
                            }
                            let mut minima = [255u32; 3];
                            let mut maxima = [0u32; 3];
                            for row in 0..rows {
                                let at = row * 6;
                                for slot in 0..3 {
                                    minima[slot] = minima[slot].min(scratch[at + slot]);
                                    maxima[slot] = maxima[slot].max(scratch[at + 3 + slot]);
                                }
                            }
                            let pixel = input[(y * width + x) as usize];
                            let mut channels = [0u32; 3];
                            for (slot, out) in channels.iter_mut().enumerate() {
                                *out = if maxima[slot] > minima[slot] {
                                    ((channel(pixel, slot) - minima[slot]) * 255)
                                        / (maxima[slot] - minima[slot])
                                } else {
                                    0
                                };
                            }
                            output[(y * width + x) as usize] =
                                pack(channels[0], channels[1], channels[2], channel(pixel, 3));
                        }
                    }
                }
            }
        }
    }
    output
}

fn phase_barrier() {}

fn store_image(texture: &mut crate::object::Texture, pixels: &[u32], width: u32) {
    for (index, &pixel) in pixels.iter().enumerate() {
        let x = index as u32 % width;
        let y = index as u32 / width;
        let at = ((y * texture.width + x) * 4) as usize;
        texture.pixels[at] = channel(pixel, 0) as u8;
        texture.pixels[at + 1] = channel(pixel, 1) as u8;
        texture.pixels[at + 2] = channel(pixel, 2) as u8;
        texture.pixels[at + 3] = channel(pixel, 3) as u8;
    }
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn read_u32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

fn read_u64(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes([
        data[at],
        data[at + 1],
        data[at + 2],
        data[at + 3],
        data[at + 4],
        data[at + 5],
        data[at + 6],
        data[at + 7],
    ])
}
