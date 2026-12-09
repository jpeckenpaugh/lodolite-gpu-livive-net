//! Deterministic OpenGL ES 3.0-style 2D capability profile (M0).
//!
//! This crate is a *capability profile*, not a conformance implementation. It
//! implements the subset of the ES 3.0 pipeline that the Lodolite 2D workloads
//! need: buffers with interleaved attributes, instancing with divisors,
//! RGBA8 / RGBA8_SRGB (including 2D arrays), framebuffer objects with up to
//! four colour attachments, depth/stencil/blend/scissor state, and snapshots.
//!
//! # Deliberate simplifications
//!
//! * Only `Mode::Triangles` is assembled. Strips/fans and indexed draws are
//!   out of scope for M0.
//! * Mipmaps are not generated; all textures expose level 0 only.
//! * `min` filters are recorded, but sampling always uses the `mag` filter
//!   because M0 has no derivative/LOD selection.
//! * Multi-render-target draws write the same shaded colour to every attached
//!   colour buffer. Per-attachment fragment outputs are deferred.
//! * Depth attachments are implicit per framebuffer, not textures.
//! * R16F/RGBA16F storage is deferred to later milestones. A restricted GLSL
//!   ES 3.00 front end exists (see `docs/gles-glsl.md`); it is a workload
//!   subset, not a general compiler or a conformance claim.
//! * Floating point is f32 arithmetic with explicit operations; no FMA is used.
//! * sRGB uses the exact piecewise IEC 61966-2-1 transfer function evaluated
//!   with a locally-implemented `powf` (core `f32` math is unavailable in
//!   `no_std`). Results are rounded to nearest when stored as bytes.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod framebuffer;
mod glsl;
mod object;
mod pipeline;
mod program;
mod raster;
mod texture;

pub mod compute;
pub mod debug;

pub use glsl::{GlslError, ShaderStage};
pub use program::ortho_pixels;

use alloc::vec;
use alloc::vec::Vec;

use object::{Buffer, Framebuffer, Texture, TextureAttachment, Vao};
use program::Program;

macro_rules! handle {
    ($name:ident) => {
        /// Opaque object handle. A handle is only valid for the context that
        /// created it; passing any other value to an operation returns
        /// [`Error::InvalidHandle`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub(crate) u32);

        impl $name {
            /// The raw numeric id, useful for logs and snapshots.
            pub fn raw(self) -> u32 {
                self.0
            }
        }
    };
}

handle!(BufferId);
handle!(VaoId);
handle!(TextureId);
handle!(FramebufferId);
handle!(ProgramId);

/// Errors returned by operations on a context. No method panics on a bad
/// handle or malformed descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A handle did not refer to a live object in this context.
    InvalidHandle,
    /// A width, height, layer count, or viewport dimension was unusable.
    InvalidDimensions,
    /// A vertex attribute or buffer operation read past the end of a buffer.
    BufferOutOfBounds,
    /// A texture sub-image rectangle or source slice was out of range.
    InvalidSubImage,
    /// The requested texture format is not implemented in M0.
    UnsupportedFormat,
    /// Only texture level 0 exists in M0.
    UnsupportedLevel,
    /// Only `Mode::Triangles` is assembled in M0.
    UnsupportedMode,
    /// A draw needed a bound program, vertex array, or texture that was absent.
    MissingBinding,
    /// A framebuffer attachment was incomplete or mismatched in size.
    IncompleteFramebuffer,
    /// A snapshot byte stream was truncated or malformed.
    InvalidSnapshot,
    /// A snapshot was produced by an incompatible version.
    SnapshotVersion,
    /// A scalar argument (layer, unit, filter, ...) was out of range.
    InvalidParameter,
    /// A vertex attribute descriptor was malformed.
    InvalidAttribute,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}", self)
    }
}

/// Intended buffer update frequency. M0 stores buffers contiguously and uses
/// the usage only as documented metadata; it never changes results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Usage {
    Static,
    Dynamic,
    Stream,
}

/// Texture and attachment storage formats implemented by M0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Linear 8-bit RGBA.
    Rgba8,
    /// sRGB-encoded 8-bit RGBA (transfer function applied on store/sample).
    Rgba8Srgb,
}

impl Format {
    pub(crate) fn bytes_per_pixel(self) -> usize {
        4
    }

    pub(crate) fn is_srgb(self) -> bool {
        matches!(self, Format::Rgba8Srgb)
    }

    pub(crate) fn code(self) -> u8 {
        match self {
            Format::Rgba8 => 0,
            Format::Rgba8Srgb => 1,
        }
    }

    pub(crate) fn from_code(code: u8) -> Result<Self, Error> {
        match code {
            0 => Ok(Format::Rgba8),
            1 => Ok(Format::Rgba8Srgb),
            _ => Err(Error::InvalidSnapshot),
        }
    }
}

/// Texture filtering mode. See the crate-level note about `min`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    Nearest,
    Linear,
}

impl Filter {
    pub(crate) fn code(self) -> u8 {
        match self {
            Filter::Nearest => 0,
            Filter::Linear => 1,
        }
    }

    pub(crate) fn from_code(code: u8) -> Result<Self, Error> {
        match code {
            0 => Ok(Filter::Nearest),
            1 => Ok(Filter::Linear),
            _ => Err(Error::InvalidSnapshot),
        }
    }
}

/// Texture coordinate wrapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrap {
    ClampToEdge,
    Repeat,
}

impl Wrap {
    pub(crate) fn code(self) -> u8 {
        match self {
            Wrap::ClampToEdge => 0,
            Wrap::Repeat => 1,
        }
    }

    pub(crate) fn from_code(code: u8) -> Result<Self, Error> {
        match code {
            0 => Ok(Wrap::ClampToEdge),
            1 => Ok(Wrap::Repeat),
            _ => Err(Error::InvalidSnapshot),
        }
    }
}

/// Colour attachment slot of a framebuffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attachment {
    Color0,
    Color1,
    Color2,
    Color3,
}

impl Attachment {
    pub(crate) fn index(self) -> usize {
        match self {
            Attachment::Color0 => 0,
            Attachment::Color1 => 1,
            Attachment::Color2 => 2,
            Attachment::Color3 => 3,
        }
    }
}

/// Built-in M0 programs. These are a small fixed IR selected by enum.
///
/// A restricted GLSL ES 3.00 subset is also available through
/// [`Context::create_program_from_source`]; it compiles to a separate IR and
/// leaves these fixed programs unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinProgram {
    /// Attribute 0 is position. Attribute 2 optionally adds a per-instance
    /// pixel offset; attribute 3 optionally supplies a per-instance RGBA
    /// colour. Without attribute 3 the program's `Color` uniform is used.
    Solid,
    /// Attribute 0 is position, attribute 1 is UV, attribute 2 is an optional
    /// per-instance offset. Samples texture unit 0 and multiplies by the
    /// program's `Color` uniform (default white).
    Textured,
    /// Attribute 0 is position, attribute 1 is a local 0..size coordinate,
    /// attribute 2 is an optional per-instance offset. Fragments outside the
    /// disc `(2x-15)^2 + (2y-15)^2 <= 100` are discarded; the rest use the
    /// program's `Color` uniform.
    Sprite,
    /// Like `Textured`, intended for copying a texture to the target.
    Blit,
}

impl BuiltinProgram {
    pub(crate) fn code(self) -> u8 {
        match self {
            BuiltinProgram::Solid => 0,
            BuiltinProgram::Textured => 1,
            BuiltinProgram::Sprite => 2,
            BuiltinProgram::Blit => 3,
        }
    }

    pub(crate) fn from_code(code: u8) -> Result<Self, Error> {
        match code {
            0 => Ok(BuiltinProgram::Solid),
            1 => Ok(BuiltinProgram::Textured),
            2 => Ok(BuiltinProgram::Sprite),
            3 => Ok(BuiltinProgram::Blit),
            _ => Err(Error::InvalidSnapshot),
        }
    }
}

/// Uniform slots. `uniform_mat4` accepts the matrix slots; `uniform_vec4`
/// accepts `Color` and treats `Layer`'s first component as the array layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Uniform {
    /// Model-view-projection matrix (column-major).
    Mvp,
    /// Texture coordinate transform (column-major), applied to UVs.
    TextureMatrix,
    /// RGBA multiplier / solid colour.
    Color,
    /// Array texture layer (`value[0]` rounded down to an integer).
    Layer,
}

/// Primitive assembly mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Triangles,
}

/// Depth / stencil comparison functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compare {
    Never,
    Less,
    LessEqual,
    Equal,
    GreaterEqual,
    Greater,
    NotEqual,
    Always,
}

impl Compare {
    pub(crate) fn code(self) -> u8 {
        match self {
            Compare::Never => 0,
            Compare::Less => 1,
            Compare::LessEqual => 2,
            Compare::Equal => 3,
            Compare::GreaterEqual => 4,
            Compare::Greater => 5,
            Compare::NotEqual => 6,
            Compare::Always => 7,
        }
    }

    pub(crate) fn from_code(code: u8) -> Result<Self, Error> {
        match code {
            0 => Ok(Compare::Never),
            1 => Ok(Compare::Less),
            2 => Ok(Compare::LessEqual),
            3 => Ok(Compare::Equal),
            4 => Ok(Compare::GreaterEqual),
            5 => Ok(Compare::Greater),
            6 => Ok(Compare::NotEqual),
            7 => Ok(Compare::Always),
            _ => Err(Error::InvalidSnapshot),
        }
    }
}

/// Operations applied to the stencil buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StencilOp {
    Keep,
    Zero,
    Replace,
    Increment,
    IncrementWrap,
    Decrement,
    DecrementWrap,
    Invert,
}

impl StencilOp {
    pub(crate) fn code(self) -> u8 {
        match self {
            StencilOp::Keep => 0,
            StencilOp::Zero => 1,
            StencilOp::Replace => 2,
            StencilOp::Increment => 3,
            StencilOp::IncrementWrap => 4,
            StencilOp::Decrement => 5,
            StencilOp::DecrementWrap => 6,
            StencilOp::Invert => 7,
        }
    }

    pub(crate) fn from_code(code: u8) -> Result<Self, Error> {
        match code {
            0 => Ok(StencilOp::Keep),
            1 => Ok(StencilOp::Zero),
            2 => Ok(StencilOp::Replace),
            3 => Ok(StencilOp::Increment),
            4 => Ok(StencilOp::IncrementWrap),
            5 => Ok(StencilOp::Decrement),
            6 => Ok(StencilOp::DecrementWrap),
            7 => Ok(StencilOp::Invert),
            _ => Err(Error::InvalidSnapshot),
        }
    }
}

/// Source/destination blend factors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendFactor {
    Zero,
    One,
    SrcColor,
    OneMinusSrcColor,
    SrcAlpha,
    OneMinusSrcAlpha,
    DstColor,
    OneMinusDstColor,
    DstAlpha,
    OneMinusDstAlpha,
    ConstantColor,
    OneMinusConstantColor,
    ConstantAlpha,
    OneMinusConstantAlpha,
}

impl BlendFactor {
    pub(crate) fn code(self) -> u8 {
        match self {
            BlendFactor::Zero => 0,
            BlendFactor::One => 1,
            BlendFactor::SrcColor => 2,
            BlendFactor::OneMinusSrcColor => 3,
            BlendFactor::SrcAlpha => 4,
            BlendFactor::OneMinusSrcAlpha => 5,
            BlendFactor::DstColor => 6,
            BlendFactor::OneMinusDstColor => 7,
            BlendFactor::DstAlpha => 8,
            BlendFactor::OneMinusDstAlpha => 9,
            BlendFactor::ConstantColor => 10,
            BlendFactor::OneMinusConstantColor => 11,
            BlendFactor::ConstantAlpha => 12,
            BlendFactor::OneMinusConstantAlpha => 13,
        }
    }

    pub(crate) fn from_code(code: u8) -> Result<Self, Error> {
        match code {
            0 => Ok(BlendFactor::Zero),
            1 => Ok(BlendFactor::One),
            2 => Ok(BlendFactor::SrcColor),
            3 => Ok(BlendFactor::OneMinusSrcColor),
            4 => Ok(BlendFactor::SrcAlpha),
            5 => Ok(BlendFactor::OneMinusSrcAlpha),
            6 => Ok(BlendFactor::DstColor),
            7 => Ok(BlendFactor::OneMinusDstColor),
            8 => Ok(BlendFactor::DstAlpha),
            9 => Ok(BlendFactor::OneMinusDstAlpha),
            10 => Ok(BlendFactor::ConstantColor),
            11 => Ok(BlendFactor::OneMinusConstantColor),
            12 => Ok(BlendFactor::ConstantAlpha),
            13 => Ok(BlendFactor::OneMinusConstantAlpha),
            _ => Err(Error::InvalidSnapshot),
        }
    }
}

/// Blend equations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendEquation {
    Add,
    Subtract,
    ReverseSubtract,
}

impl BlendEquation {
    pub(crate) fn code(self) -> u8 {
        match self {
            BlendEquation::Add => 0,
            BlendEquation::Subtract => 1,
            BlendEquation::ReverseSubtract => 2,
        }
    }

    pub(crate) fn from_code(code: u8) -> Result<Self, Error> {
        match code {
            0 => Ok(BlendEquation::Add),
            1 => Ok(BlendEquation::Subtract),
            2 => Ok(BlendEquation::ReverseSubtract),
            _ => Err(Error::InvalidSnapshot),
        }
    }
}

/// Channels selected by [`Context::clear`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClearMask {
    pub color: bool,
    pub depth: bool,
    pub stencil: bool,
}

impl ClearMask {
    pub const COLOR: ClearMask = ClearMask {
        color: true,
        depth: false,
        stencil: false,
    };
    pub const DEPTH: ClearMask = ClearMask {
        color: false,
        depth: true,
        stencil: false,
    };
    pub const STENCIL: ClearMask = ClearMask {
        color: false,
        depth: false,
        stencil: true,
    };
    pub const ALL: ClearMask = ClearMask {
        color: true,
        depth: true,
        stencil: true,
    };
}

/// Deterministic operation counters. `simulated_cycles` is a fixed cost model,
/// not wall-clock time: 8 per draw, 1 per vertex, 2 per fragment, 4 per texture
/// sample, and 1 per four bytes written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counters {
    pub draws: u64,
    pub vertices: u64,
    pub fragments: u64,
    pub primitive_tests: u64,
    pub texture_samples: u64,
    pub bytes_written: u64,
    pub simulated_cycles: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BlendState {
    pub enabled: bool,
    pub src: BlendFactor,
    pub dst: BlendFactor,
    pub src_alpha: BlendFactor,
    pub dst_alpha: BlendFactor,
    pub equation: BlendEquation,
    pub alpha_equation: BlendEquation,
    pub constant: [f32; 4],
}

impl Default for BlendState {
    fn default() -> Self {
        BlendState {
            enabled: false,
            src: BlendFactor::One,
            dst: BlendFactor::Zero,
            src_alpha: BlendFactor::One,
            dst_alpha: BlendFactor::Zero,
            equation: BlendEquation::Add,
            alpha_equation: BlendEquation::Add,
            constant: [0.0; 4],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DepthState {
    pub enabled: bool,
    pub func: Compare,
    pub write: bool,
}

impl Default for DepthState {
    fn default() -> Self {
        DepthState {
            enabled: false,
            func: Compare::Less,
            write: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct StencilState {
    pub enabled: bool,
    pub func: Compare,
    pub reference: u8,
    pub value_mask: u8,
    pub write_mask: u8,
    pub fail: StencilOp,
    pub depth_fail: StencilOp,
    pub pass: StencilOp,
}

impl Default for StencilState {
    fn default() -> Self {
        StencilState {
            enabled: false,
            func: Compare::Always,
            reference: 0,
            value_mask: 0xff,
            write_mask: 0xff,
            fail: StencilOp::Keep,
            depth_fail: StencilOp::Keep,
            pass: StencilOp::Keep,
        }
    }
}

/// A deterministic 2D pipeline context. The default framebuffer is
/// `width` x `height` linear RGBA8 with a top-left origin.
pub struct Context {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) buffers: Vec<Buffer>,
    pub(crate) vaos: Vec<Vao>,
    pub(crate) textures: Vec<Texture>,
    pub(crate) framebuffers: Vec<Framebuffer>,
    pub(crate) programs: Vec<Program>,
    pub(crate) bound_vao: Option<VaoId>,
    pub(crate) bound_program: Option<ProgramId>,
    pub(crate) bound_framebuffer: FramebufferId,
    pub(crate) bound_textures: Vec<Option<TextureId>>,
    pub(crate) viewport: [i32; 4],
    pub(crate) scissor_enabled: bool,
    pub(crate) scissor: [i32; 4],
    pub(crate) blend: BlendState,
    pub(crate) depth: DepthState,
    pub(crate) stencil: StencilState,
    pub(crate) color_mask: [bool; 4],
    pub(crate) counters: Counters,
}

impl Context {
    /// Create a context with a linear RGBA8 default framebuffer.
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(Error::InvalidDimensions);
        }
        let surface = vec![0u8; width as usize * height as usize * 4];
        let depth = vec![1.0f32; width as usize * height as usize];
        let stencil = vec![0u8; width as usize * height as usize];
        let default = Framebuffer {
            attachments: [None; 4],
            surface,
            depth,
            stencil,
            width,
            height,
        };
        Ok(Context {
            width,
            height,
            buffers: Vec::new(),
            vaos: Vec::new(),
            textures: Vec::new(),
            framebuffers: vec![default],
            programs: Vec::new(),
            bound_vao: None,
            bound_program: None,
            bound_framebuffer: FramebufferId(0),
            bound_textures: vec![None; 8],
            viewport: [0, 0, width as i32, height as i32],
            scissor_enabled: false,
            scissor: [0, 0, width as i32, height as i32],
            blend: BlendState::default(),
            depth: DepthState::default(),
            stencil: StencilState::default(),
            color_mask: [true; 4],
            counters: Counters::default(),
        })
    }

    /// Default framebuffer dimensions.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Current counters.
    pub fn counters(&self) -> Counters {
        self.counters
    }

    // ---- Buffers and vertex input ----

    pub fn create_buffer(&mut self) -> BufferId {
        let id = BufferId(self.buffers.len() as u32);
        self.buffers.push(Buffer {
            data: Vec::new(),
            usage: Usage::Static,
        });
        id
    }

    pub fn buffer_data(&mut self, id: BufferId, data: &[u8], usage: Usage) -> Result<(), Error> {
        let buffer = self
            .buffers
            .get_mut(id.0 as usize)
            .ok_or(Error::InvalidHandle)?;
        buffer.data.clear();
        buffer.data.extend_from_slice(data);
        buffer.usage = usage;
        Ok(())
    }

    pub fn create_vao(&mut self) -> VaoId {
        let id = VaoId(self.vaos.len() as u32);
        self.vaos.push(Vao::new());
        id
    }

    #[allow(clippy::too_many_arguments)]
    pub fn vertex_attrib(
        &mut self,
        vao: VaoId,
        index: u32,
        buffer: BufferId,
        size: u32,
        stride: u32,
        offset: u32,
        divisor: u32,
    ) -> Result<(), Error> {
        if index >= 16 || size == 0 || size > 4 {
            return Err(Error::InvalidAttribute);
        }
        if buffer.0 as usize >= self.buffers.len() {
            return Err(Error::InvalidHandle);
        }
        let vao = self.vaos.get_mut(vao.0 as usize).ok_or(Error::InvalidHandle)?;
        vao.attribs[index as usize] = Some(object::VertexAttrib {
            buffer,
            size,
            stride,
            offset,
            divisor,
        });
        Ok(())
    }

    pub fn bind_vao(&mut self, vao: VaoId) -> Result<(), Error> {
        if vao.0 as usize >= self.vaos.len() {
            return Err(Error::InvalidHandle);
        }
        self.bound_vao = Some(vao);
        Ok(())
    }

    // ---- Textures ----

    pub fn create_texture_2d(&mut self, w: u32, h: u32, fmt: Format) -> TextureId {
        self.create_texture_2d_array(w, h, 1, fmt)
    }

    pub fn create_texture_2d_array(
        &mut self,
        w: u32,
        h: u32,
        layers: u32,
        fmt: Format,
    ) -> TextureId {
        let id = TextureId(self.textures.len() as u32);
        self.textures
            .push(Texture::new(w, h, layers, fmt, Filter::Nearest, Filter::Nearest, Wrap::ClampToEdge));
        id
    }

    #[allow(clippy::too_many_arguments)]
    pub fn texture_sub_image(
        &mut self,
        tex: TextureId,
        level: u32,
        layer: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        data: &[u8],
    ) -> Result<(), Error> {
        if level != 0 {
            return Err(Error::UnsupportedLevel);
        }
        let texture = self
            .textures
            .get_mut(tex.0 as usize)
            .ok_or(Error::InvalidHandle)?;
        texture.sub_image(layer, x, y, w, h, data)
    }

    pub fn sampler(
        &mut self,
        tex: TextureId,
        min: Filter,
        mag: Filter,
        wrap: Wrap,
    ) -> Result<(), Error> {
        let texture = self
            .textures
            .get_mut(tex.0 as usize)
            .ok_or(Error::InvalidHandle)?;
        texture.min_filter = min;
        texture.mag_filter = mag;
        texture.wrap = wrap;
        Ok(())
    }

    pub fn bind_texture(&mut self, unit: u32, tex: Option<TextureId>) -> Result<(), Error> {
        let slot = self
            .bound_textures
            .get_mut(unit as usize)
            .ok_or(Error::InvalidParameter)?;
        if let Some(texture) = tex {
            if texture.0 as usize >= self.textures.len() {
                return Err(Error::InvalidHandle);
            }
        }
        *slot = tex;
        Ok(())
    }

    // ---- Framebuffers ----

    pub fn create_framebuffer(&mut self) -> FramebufferId {
        let id = FramebufferId(self.framebuffers.len() as u32);
        self.framebuffers.push(Framebuffer::empty());
        id
    }

    pub fn framebuffer_texture_2d(
        &mut self,
        fbo: FramebufferId,
        attachment: Attachment,
        tex: TextureId,
        level: u32,
        layer: u32,
    ) -> Result<(), Error> {
        if level != 0 {
            return Err(Error::UnsupportedLevel);
        }
        if tex.0 as usize >= self.textures.len() {
            return Err(Error::InvalidHandle);
        }
        let texture = &self.textures[tex.0 as usize];
        if layer >= texture.layers {
            return Err(Error::InvalidParameter);
        }
        if fbo.0 == 0 {
            return Err(Error::InvalidParameter);
        }
        let index = attachment.index();
        let (tw, th) = (texture.width, texture.height);
        let framebuffer = self
            .framebuffers
            .get_mut(fbo.0 as usize)
            .ok_or(Error::InvalidHandle)?;
        for (i, slot) in framebuffer.attachments.iter().enumerate() {
            if i != index {
                if let Some(other) = slot {
                    if let Some(other_tex) = self.textures.get(other.texture.0 as usize) {
                        if other_tex.width != tw || other_tex.height != th {
                            return Err(Error::IncompleteFramebuffer);
                        }
                    }
                }
            }
        }
        framebuffer.attachments[index] = Some(TextureAttachment { texture: tex, layer });
        framebuffer.width = tw;
        framebuffer.height = th;
        framebuffer.resize_buffers();
        Ok(())
    }

    pub fn bind_framebuffer(&mut self, fbo: Option<FramebufferId>) -> Result<(), Error> {
        match fbo {
            None => self.bound_framebuffer = FramebufferId(0),
            Some(id) => {
                if id.0 as usize >= self.framebuffers.len() {
                    return Err(Error::InvalidHandle);
                }
                self.bound_framebuffer = id;
            }
        }
        Ok(())
    }

    // ---- Programs and uniforms ----

    pub fn create_program(&mut self, kind: BuiltinProgram) -> ProgramId {
        let id = ProgramId(self.programs.len() as u32);
        self.programs.push(Program::new(kind));
        id
    }

    pub fn use_program(&mut self, program: ProgramId) -> Result<(), Error> {
        if program.0 as usize >= self.programs.len() {
            return Err(Error::InvalidHandle);
        }
        self.bound_program = Some(program);
        Ok(())
    }

    // ---- Pipeline state ----

    pub fn set_viewport(&mut self, x: i32, y: i32, w: u32, h: u32) -> Result<(), Error> {
        if w == 0 || h == 0 || w > i32::MAX as u32 || h > i32::MAX as u32 {
            return Err(Error::InvalidDimensions);
        }
        self.viewport = [x, y, w as i32, h as i32];
        Ok(())
    }

    pub fn set_scissor(&mut self, x: i32, y: i32, w: u32, h: u32) -> Result<(), Error> {
        if w > i32::MAX as u32 || h > i32::MAX as u32 {
            return Err(Error::InvalidDimensions);
        }
        self.scissor = [x, y, w as i32, h as i32];
        Ok(())
    }

    pub fn set_scissor_test(&mut self, enabled: bool) {
        self.scissor_enabled = enabled;
    }

    pub fn set_blend(&mut self, enabled: bool) {
        self.blend.enabled = enabled;
    }

    pub fn blend_func(&mut self, src: BlendFactor, dst: BlendFactor) {
        self.blend.src = src;
        self.blend.dst = dst;
        self.blend.src_alpha = src;
        self.blend.dst_alpha = dst;
    }

    pub fn blend_func_separate(
        &mut self,
        src: BlendFactor,
        dst: BlendFactor,
        src_alpha: BlendFactor,
        dst_alpha: BlendFactor,
    ) {
        self.blend.src = src;
        self.blend.dst = dst;
        self.blend.src_alpha = src_alpha;
        self.blend.dst_alpha = dst_alpha;
    }

    pub fn blend_equation(&mut self, equation: BlendEquation) {
        self.blend.equation = equation;
        self.blend.alpha_equation = equation;
    }

    pub fn blend_equation_separate(
        &mut self,
        equation: BlendEquation,
        alpha_equation: BlendEquation,
    ) {
        self.blend.equation = equation;
        self.blend.alpha_equation = alpha_equation;
    }

    pub fn blend_color(&mut self, value: [f32; 4]) {
        self.blend.constant = value;
    }

    pub fn set_depth_test(&mut self, enabled: bool) {
        self.depth.enabled = enabled;
    }

    pub fn depth_func(&mut self, func: Compare) {
        self.depth.func = func;
    }

    pub fn depth_write(&mut self, enabled: bool) {
        self.depth.write = enabled;
    }

    pub fn set_stencil_test(&mut self, enabled: bool) {
        self.stencil.enabled = enabled;
    }

    pub fn stencil_func(&mut self, func: Compare, reference: u8, mask: u8) {
        self.stencil.func = func;
        self.stencil.reference = reference;
        self.stencil.value_mask = mask;
    }

    pub fn stencil_op(&mut self, fail: StencilOp, depth_fail: StencilOp, pass: StencilOp) {
        self.stencil.fail = fail;
        self.stencil.depth_fail = depth_fail;
        self.stencil.pass = pass;
    }

    pub fn stencil_write_mask(&mut self, mask: u8) {
        self.stencil.write_mask = mask;
    }

    pub fn color_mask(&mut self, mask: [bool; 4]) {
        self.color_mask = mask;
    }

    // ---- Snapshot ----

    /// Serialise the entire context, including object storage, bindings,
    /// framebuffer pixels and counters. The format is versioned and stable for
    /// this milestone.
    pub fn snapshot(&self) -> Vec<u8> {
        let mut writer = Writer::new();
        writer.u32(0x4c47_4c45); // "LGLE"
        writer.u32(1); // version

        writer.u32(self.width);
        writer.u32(self.height);

        writer.u32(self.buffers.len() as u32);
        for buffer in &self.buffers {
            writer.u8(usage_code(buffer.usage));
            writer.bytes(&buffer.data);
        }

        writer.u32(self.vaos.len() as u32);
        for vao in &self.vaos {
            writer.u32(vao.attribs.len() as u32);
            for attrib in &vao.attribs {
                match attrib {
                    None => writer.u8(0),
                    Some(a) => {
                        writer.u8(1);
                        writer.u32(a.buffer.0);
                        writer.u32(a.size);
                        writer.u32(a.stride);
                        writer.u32(a.offset);
                        writer.u32(a.divisor);
                    }
                }
            }
        }

        writer.u32(self.textures.len() as u32);
        for texture in &self.textures {
            writer.u32(texture.width);
            writer.u32(texture.height);
            writer.u32(texture.layers);
            writer.u8(texture.format.code());
            writer.u8(texture.min_filter.code());
            writer.u8(texture.mag_filter.code());
            writer.u8(texture.wrap.code());
            writer.bytes(&texture.pixels);
        }

        writer.u32(self.framebuffers.len() as u32);
        for framebuffer in &self.framebuffers {
            for slot in &framebuffer.attachments {
                match slot {
                    None => writer.u8(0),
                    Some(att) => {
                        writer.u8(1);
                        writer.u32(att.texture.0);
                        writer.u32(att.layer);
                    }
                }
            }
            writer.u32(framebuffer.width);
            writer.u32(framebuffer.height);
            writer.bytes(&framebuffer.surface);
            writer.u32(framebuffer.depth.len() as u32);
            for value in &framebuffer.depth {
                writer.u32(value.to_bits());
            }
            writer.bytes(&framebuffer.stencil);
        }

        writer.u32(self.programs.len() as u32);
        for program in &self.programs {
            match &program.shader {
                None => {
                    writer.u8(program.kind.code());
                    for value in &program.mvp {
                        writer.f32(*value);
                    }
                    for value in &program.tex_matrix {
                        writer.f32(*value);
                    }
                    for value in &program.color {
                        writer.f32(*value);
                    }
                    writer.u32(program.layer);
                }
                Some(shader) => {
                    // Source is serialised rather than bytecode so snapshots
                    // remain readable; restore recompiles deterministically.
                    writer.u8(4);
                    writer.bytes(shader.vertex_source.as_bytes());
                    writer.bytes(shader.fragment_source.as_bytes());
                    for uniform in &shader.uniforms {
                        if uniform.ty != glsl::types::Type::Sampler2D {
                            write_shader_value(&mut writer, uniform.value);
                        }
                    }
                    writer.u32(program.layer);
                }
            }
        }

        match self.bound_vao {
            None => writer.u8(0),
            Some(id) => {
                writer.u8(1);
                writer.u32(id.0);
            }
        }
        match self.bound_program {
            None => writer.u8(0),
            Some(id) => {
                writer.u8(1);
                writer.u32(id.0);
            }
        }
        writer.u32(self.bound_framebuffer.0);
        writer.u32(self.bound_textures.len() as u32);
        for slot in &self.bound_textures {
            match slot {
                None => writer.u8(0),
                Some(id) => {
                    writer.u8(1);
                    writer.u32(id.0);
                }
            }
        }
        for value in self.viewport {
            writer.i32(value);
        }
        writer.u8(self.scissor_enabled as u8);
        for value in self.scissor {
            writer.i32(value);
        }

        writer.u8(self.blend.enabled as u8);
        writer.u8(self.blend.src.code());
        writer.u8(self.blend.dst.code());
        writer.u8(self.blend.src_alpha.code());
        writer.u8(self.blend.dst_alpha.code());
        writer.u8(self.blend.equation.code());
        writer.u8(self.blend.alpha_equation.code());
        for value in self.blend.constant {
            writer.f32(value);
        }

        writer.u8(self.depth.enabled as u8);
        writer.u8(self.depth.func.code());
        writer.u8(self.depth.write as u8);

        writer.u8(self.stencil.enabled as u8);
        writer.u8(self.stencil.func.code());
        writer.u8(self.stencil.reference);
        writer.u8(self.stencil.value_mask);
        writer.u8(self.stencil.write_mask);
        writer.u8(self.stencil.fail.code());
        writer.u8(self.stencil.depth_fail.code());
        writer.u8(self.stencil.pass.code());

        for value in self.color_mask {
            writer.u8(value as u8);
        }

        writer.u64(self.counters.draws);
        writer.u64(self.counters.vertices);
        writer.u64(self.counters.fragments);
        writer.u64(self.counters.primitive_tests);
        writer.u64(self.counters.texture_samples);
        writer.u64(self.counters.bytes_written);
        writer.u64(self.counters.simulated_cycles);
        writer.into_vec()
    }

    /// Restore a context produced by [`Context::snapshot`].
    ///
    /// The byte stream is validated in full before any live state is replaced:
    /// object counts and texture/framebuffer invariants are checked against the
    /// decoded data, so a malformed or truncated snapshot returns an error and
    /// leaves the context untouched.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<(), Error> {
        const MAX_OBJECTS: u32 = 4096;
        const MAX_BOUND_TEXTURES: u32 = 64;

        let mut reader = Reader::new(bytes);
        if reader.u32()? != 0x4c47_4c45 {
            return Err(Error::InvalidSnapshot);
        }
        if reader.u32()? != 1 {
            return Err(Error::SnapshotVersion);
        }
        let width = reader.u32()?;
        let height = reader.u32()?;
        if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(Error::InvalidDimensions);
        }

        let mut buffers = Vec::new();
        let buffer_count = reader.u32()?;
        if buffer_count > MAX_OBJECTS {
            return Err(Error::InvalidSnapshot);
        }
        for _ in 0..buffer_count {
            let usage = usage_from_code(reader.u8()?)?;
            let data = reader.bytes()?.to_vec();
            buffers.push(Buffer { data, usage });
        }

        let mut vaos = Vec::new();
        let vao_count = reader.u32()?;
        if vao_count > MAX_OBJECTS {
            return Err(Error::InvalidSnapshot);
        }
        for _ in 0..vao_count {
            let count = reader.u32()? as usize;
            if count > 1024 {
                return Err(Error::InvalidSnapshot);
            }
            let mut vao = Vao::new();
            vao.attribs.resize(count, None);
            for slot in vao.attribs.iter_mut() {
                if reader.u8()? == 1 {
                    *slot = Some(object::VertexAttrib {
                        buffer: BufferId(reader.u32()?),
                        size: reader.u32()?,
                        stride: reader.u32()?,
                        offset: reader.u32()?,
                        divisor: reader.u32()?,
                    });
                }
            }
            vaos.push(vao);
        }

        let mut textures = Vec::new();
        let texture_count = reader.u32()?;
        if texture_count > MAX_OBJECTS {
            return Err(Error::InvalidSnapshot);
        }
        for _ in 0..texture_count {
            let w = reader.u32()?;
            let h = reader.u32()?;
            let layers = reader.u32()?;
            let format = Format::from_code(reader.u8()?)?;
            let min_filter = Filter::from_code(reader.u8()?)?;
            let mag_filter = Filter::from_code(reader.u8()?)?;
            let wrap = Wrap::from_code(reader.u8()?)?;
            let pixels = reader.bytes()?.to_vec();
            let expected = texture_storage_len(w, h, layers, format)
                .ok_or(Error::InvalidSnapshot)?;
            if pixels.len() != expected {
                return Err(Error::InvalidSnapshot);
            }
            textures.push(Texture {
                width: w,
                height: h,
                layers,
                format,
                min_filter,
                mag_filter,
                wrap,
                pixels,
            });
        }

        let mut framebuffers = Vec::new();
        let framebuffer_count = reader.u32()?;
        if framebuffer_count == 0 || framebuffer_count > MAX_OBJECTS {
            return Err(Error::InvalidSnapshot);
        }
        for index in 0..framebuffer_count as usize {
            let mut attachments = [None; 4];
            for slot in attachments.iter_mut() {
                if reader.u8()? == 1 {
                    *slot = Some(TextureAttachment {
                        texture: TextureId(reader.u32()?),
                        layer: reader.u32()?,
                    });
                }
            }
            let w = reader.u32()?;
            let h = reader.u32()?;
            if w > i32::MAX as u32 || h > i32::MAX as u32 {
                return Err(Error::InvalidSnapshot);
            }
            let expected_pixels = (w as usize)
                .checked_mul(h as usize)
                .ok_or(Error::InvalidSnapshot)?;
            let expected_surface = expected_pixels
                .checked_mul(4)
                .ok_or(Error::InvalidSnapshot)?;
            let surface = reader.bytes()?.to_vec();
            let depth_len = reader.u32()? as usize;
            // Reject an implausible depth count before reserving memory.
            if depth_len != expected_pixels {
                return Err(Error::InvalidSnapshot);
            }
            let mut depth = Vec::with_capacity(depth_len);
            for _ in 0..depth_len {
                depth.push(f32::from_bits(reader.u32()?));
            }
            let stencil = reader.bytes()?.to_vec();
            if stencil.len() != expected_pixels {
                return Err(Error::InvalidSnapshot);
            }

            let has_attachment = attachments.iter().any(|slot| slot.is_some());
            if index == 0 {
                // The default framebuffer owns its surface and has no texture
                // attachments.
                if has_attachment
                    || w == 0
                    || h == 0
                    || surface.len() != expected_surface
                {
                    return Err(Error::InvalidSnapshot);
                }
            } else if has_attachment {
                if w == 0 || h == 0 || !surface.is_empty() {
                    return Err(Error::InvalidSnapshot);
                }
            } else if w != 0
                || h != 0
                || !surface.is_empty()
                || !depth.is_empty()
                || !stencil.is_empty()
            {
                // An unconfigured framebuffer created by `create_framebuffer`
                // is the only valid zero-sized, attachment-free state.
                return Err(Error::InvalidSnapshot);
            }

            let mut seen_textures: Vec<u32> = Vec::new();
            for slot in attachments.iter().flatten() {
                let texture = textures
                    .get(slot.texture.0 as usize)
                    .ok_or(Error::InvalidSnapshot)?;
                if slot.layer >= texture.layers
                    || texture.width != w
                    || texture.height != h
                {
                    return Err(Error::InvalidSnapshot);
                }
                if seen_textures.contains(&slot.texture.0) {
                    // M0 detaches each backing texture once per draw.
                    return Err(Error::InvalidSnapshot);
                }
                seen_textures.push(slot.texture.0);
            }

            framebuffers.push(Framebuffer {
                attachments,
                surface,
                depth,
                stencil,
                width: w,
                height: h,
            });
        }

        // The default framebuffer must describe the restored context exactly;
        // otherwise later draws across the whole surface would index past the
        // framebuffer's backing storage.
        let default_framebuffer = &framebuffers[0];
        let context_surface = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(Error::InvalidSnapshot)?;
        if default_framebuffer.width != width
            || default_framebuffer.height != height
            || default_framebuffer.surface.len() != context_surface
        {
            return Err(Error::InvalidSnapshot);
        }

        let mut programs = Vec::new();
        let program_count = reader.u32()?;
        if program_count > MAX_OBJECTS {
            return Err(Error::InvalidSnapshot);
        }
        for _ in 0..program_count {
            let code = reader.u8()?;
            if code == 4 {
                let vertex_source = reader.string()?;
                let fragment_source = reader.string()?;
                let mut shader = glsl::compile_program(vertex_source, fragment_source)
                    .map_err(|_| Error::InvalidSnapshot)?;
                for uniform in shader.uniforms.iter_mut() {
                    if uniform.ty == glsl::types::Type::Sampler2D {
                        continue;
                    }
                    let value = read_shader_value(&mut reader, uniform.ty)?;
                    uniform.value = value;
                }
                let layer = reader.u32()?;
                let mut program = Program::new_shader(shader);
                program.layer = layer;
                programs.push(program);
                continue;
            }
            let kind = BuiltinProgram::from_code(code)?;
            let mut mvp = [0.0f32; 16];
            for value in mvp.iter_mut() {
                *value = reader.f32()?;
            }
            let mut tex_matrix = [0.0f32; 16];
            for value in tex_matrix.iter_mut() {
                *value = reader.f32()?;
            }
            let mut color = [0.0f32; 4];
            for value in color.iter_mut() {
                *value = reader.f32()?;
            }
            let layer = reader.u32()?;
            programs.push(Program {
                kind,
                mvp,
                tex_matrix,
                color,
                layer,
                shader: None,
            });
        }

        let bound_vao = if reader.u8()? == 1 {
            Some(VaoId(reader.u32()?))
        } else {
            None
        };
        let bound_program = if reader.u8()? == 1 {
            Some(ProgramId(reader.u32()?))
        } else {
            None
        };
        let bound_framebuffer = FramebufferId(reader.u32()?);
        if bound_framebuffer.0 as usize >= framebuffers.len() {
            return Err(Error::InvalidHandle);
        }
        if let Some(vao) = bound_vao {
            if vao.0 as usize >= vaos.len() {
                return Err(Error::InvalidHandle);
            }
        }
        if let Some(program) = bound_program {
            if program.0 as usize >= programs.len() {
                return Err(Error::InvalidHandle);
            }
        }
        let mut bound_textures = Vec::new();
        let bound_texture_count = reader.u32()?;
        if bound_texture_count > MAX_BOUND_TEXTURES {
            return Err(Error::InvalidSnapshot);
        }
        for _ in 0..bound_texture_count {
            if reader.u8()? == 1 {
                let id = TextureId(reader.u32()?);
                if id.0 as usize >= textures.len() {
                    return Err(Error::InvalidHandle);
                }
                bound_textures.push(Some(id));
            } else {
                bound_textures.push(None);
            }
        }
        let mut viewport = [0i32; 4];
        for value in viewport.iter_mut() {
            *value = reader.i32()?;
        }
        let scissor_enabled = reader.u8()? != 0;
        let mut scissor = [0i32; 4];
        for value in scissor.iter_mut() {
            *value = reader.i32()?;
        }

        let blend = BlendState {
            enabled: reader.u8()? != 0,
            src: BlendFactor::from_code(reader.u8()?)?,
            dst: BlendFactor::from_code(reader.u8()?)?,
            src_alpha: BlendFactor::from_code(reader.u8()?)?,
            dst_alpha: BlendFactor::from_code(reader.u8()?)?,
            equation: BlendEquation::from_code(reader.u8()?)?,
            alpha_equation: BlendEquation::from_code(reader.u8()?)?,
            constant: [reader.f32()?, reader.f32()?, reader.f32()?, reader.f32()?],
        };
        let depth = DepthState {
            enabled: reader.u8()? != 0,
            func: Compare::from_code(reader.u8()?)?,
            write: reader.u8()? != 0,
        };
        let stencil = StencilState {
            enabled: reader.u8()? != 0,
            func: Compare::from_code(reader.u8()?)?,
            reference: reader.u8()?,
            value_mask: reader.u8()?,
            write_mask: reader.u8()?,
            fail: StencilOp::from_code(reader.u8()?)?,
            depth_fail: StencilOp::from_code(reader.u8()?)?,
            pass: StencilOp::from_code(reader.u8()?)?,
        };
        let mut color_mask = [false; 4];
        for value in color_mask.iter_mut() {
            *value = reader.u8()? != 0;
        }
        let counters = Counters {
            draws: reader.u64()?,
            vertices: reader.u64()?,
            fragments: reader.u64()?,
            primitive_tests: reader.u64()?,
            texture_samples: reader.u64()?,
            bytes_written: reader.u64()?,
            simulated_cycles: reader.u64()?,
        };
        if reader.remaining() != 0 {
            return Err(Error::InvalidSnapshot);
        }

        self.width = width;
        self.height = height;
        self.buffers = buffers;
        self.vaos = vaos;
        self.textures = textures;
        self.framebuffers = framebuffers;
        self.programs = programs;
        self.bound_vao = bound_vao;
        self.bound_program = bound_program;
        self.bound_framebuffer = bound_framebuffer;
        self.bound_textures = bound_textures;
        self.viewport = viewport;
        self.scissor_enabled = scissor_enabled;
        self.scissor = scissor;
        self.blend = blend;
        self.depth = depth;
        self.stencil = stencil;
        self.color_mask = color_mask;
        self.counters = counters;
        Ok(())
    }
}

pub(crate) fn usage_code(usage: Usage) -> u8 {
    match usage {
        Usage::Static => 0,
        Usage::Dynamic => 1,
        Usage::Stream => 2,
    }
}

/// Exact byte length of a texture's layer-0 storage, or `None` for invalid
/// dimensions or arithmetic overflow.
pub(crate) fn texture_storage_len(
    width: u32,
    height: u32,
    layers: u32,
    format: Format,
) -> Option<usize> {
    if width == 0
        || height == 0
        || layers == 0
        || width > i32::MAX as u32
        || height > i32::MAX as u32
        || layers > i32::MAX as u32
    {
        return None;
    }
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(layers as usize)?
        .checked_mul(format.bytes_per_pixel())
}

pub(crate) fn usage_from_code(code: u8) -> Result<Usage, Error> {
    match code {
        0 => Ok(Usage::Static),
        1 => Ok(Usage::Dynamic),
        2 => Ok(Usage::Stream),
        _ => Err(Error::InvalidSnapshot),
    }
}

fn write_shader_value(writer: &mut Writer, value: glsl::Value) {
    writer.u8(value.ty().code());
    match value {
        glsl::Value::Float(v) => writer.f32(v),
        glsl::Value::Int(v) => writer.i32(v),
        glsl::Value::Bool(v) => writer.u8(v as u8),
        glsl::Value::Vec2(v) => {
            writer.f32(v[0]);
            writer.f32(v[1]);
        }
        glsl::Value::Vec3(v) => {
            writer.f32(v[0]);
            writer.f32(v[1]);
            writer.f32(v[2]);
        }
        glsl::Value::Vec4(v) => {
            for component in v {
                writer.f32(component);
            }
        }
        glsl::Value::Mat4(v) => {
            for component in v {
                writer.f32(component);
            }
        }
        glsl::Value::Sampler => {}
    }
}

fn read_shader_value(reader: &mut Reader<'_>, ty: glsl::types::Type) -> Result<glsl::Value, Error> {
    if reader.u8()? != ty.code() {
        return Err(Error::InvalidSnapshot);
    }
    Ok(match ty {
        glsl::types::Type::Float => glsl::Value::Float(reader.f32()?),
        glsl::types::Type::Int => glsl::Value::Int(reader.i32()?),
        glsl::types::Type::Bool => glsl::Value::Bool(reader.u8()? != 0),
        glsl::types::Type::Vec2 => glsl::Value::Vec2([reader.f32()?, reader.f32()?]),
        glsl::types::Type::Vec3 => {
            glsl::Value::Vec3([reader.f32()?, reader.f32()?, reader.f32()?])
        }
        glsl::types::Type::Vec4 => {
            glsl::Value::Vec4([reader.f32()?, reader.f32()?, reader.f32()?, reader.f32()?])
        }
        glsl::types::Type::Mat4 => {
            let mut value = [0.0f32; 16];
            for component in value.iter_mut() {
                *component = reader.f32()?;
            }
            glsl::Value::Mat4(value)
        }
        glsl::types::Type::Sampler2D => return Err(Error::InvalidSnapshot),
    })
}

struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    fn new() -> Self {
        Writer { bytes: Vec::new() }
    }
    fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }
    fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }
    fn i32(&mut self, value: i32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }
    fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }
    fn f32(&mut self, value: f32) {
        self.u32(value.to_bits());
    }
    fn bytes(&mut self, data: &[u8]) {
        self.u32(data.len() as u32);
        self.bytes.extend_from_slice(data);
    }
    fn into_vec(self) -> Vec<u8> {
        self.bytes
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Reader { bytes, offset: 0 }
    }
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.offset)
    }
    fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let end = self.offset.checked_add(count).ok_or(Error::InvalidSnapshot)?;
        if end > self.bytes.len() {
            return Err(Error::InvalidSnapshot);
        }
        let slice = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32, Error> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    fn i32(&mut self) -> Result<i32, Error> {
        let bytes = self.take(4)?;
        Ok(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    fn u64(&mut self) -> Result<u64, Error> {
        let bytes = self.take(8)?;
        Ok(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }
    fn f32(&mut self) -> Result<f32, Error> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn bytes(&mut self) -> Result<&'a [u8], Error> {
        let len = self.u32()? as usize;
        self.take(len)
    }
    fn string(&mut self) -> Result<&'a str, Error> {
        let bytes = self.bytes()?;
        core::str::from_utf8(bytes).map_err(|_| Error::InvalidSnapshot)
    }
}

// `Error::InvalidAttribute` is produced by a malformed vertex descriptor at
// the call site in `vertex_attrib`.
