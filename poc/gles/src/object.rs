//! Object storage: buffers, vertex arrays, textures and framebuffers.

use alloc::vec;
use alloc::vec::Vec;

use crate::{BufferId, Error, Filter, Format, TextureId, Usage, Wrap};

pub(crate) struct Buffer {
    pub(crate) data: Vec<u8>,
    pub(crate) usage: Usage,
}

#[derive(Clone, Copy)]
pub(crate) struct VertexAttrib {
    pub(crate) buffer: BufferId,
    pub(crate) size: u32,
    pub(crate) stride: u32,
    pub(crate) offset: u32,
    pub(crate) divisor: u32,
}

pub(crate) struct Vao {
    pub(crate) attribs: Vec<Option<VertexAttrib>>,
}

impl Vao {
    pub(crate) fn new() -> Self {
        Vao {
            attribs: vec![None; 16],
        }
    }
}

pub(crate) struct Texture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) layers: u32,
    pub(crate) format: Format,
    pub(crate) min_filter: Filter,
    pub(crate) mag_filter: Filter,
    pub(crate) wrap: Wrap,
    pub(crate) pixels: Vec<u8>,
}

impl Texture {
    pub(crate) fn new(
        width: u32,
        height: u32,
        layers: u32,
        format: Format,
        min_filter: Filter,
        mag_filter: Filter,
        wrap: Wrap,
    ) -> Self {
        let len = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(layers as usize)
            .saturating_mul(format.bytes_per_pixel());
        Texture {
            width,
            height,
            layers,
            format,
            min_filter,
            mag_filter,
            wrap,
            pixels: vec![0u8; len],
        }
    }

    pub(crate) fn layer_len(&self) -> usize {
        self.width as usize * self.height as usize * self.format.bytes_per_pixel()
    }

    pub(crate) fn sub_image(
        &mut self,
        layer: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        data: &[u8],
    ) -> Result<(), Error> {
        if layer >= self.layers || self.width == 0 || self.height == 0 {
            return Err(Error::InvalidParameter);
        }
        if x.checked_add(w).is_none_or(|end| end > self.width)
            || y.checked_add(h).is_none_or(|end| end > self.height)
        {
            return Err(Error::InvalidSubImage);
        }
        let bpp = self.format.bytes_per_pixel();
        let needed = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(bpp))
            .ok_or(Error::InvalidSubImage)?;
        if data.len() < needed {
            return Err(Error::InvalidSubImage);
        }
        if w == 0 || h == 0 {
            return Ok(());
        }
        let layer_offset = layer as usize * self.layer_len();
        let row_bytes = w as usize * bpp;
        let dst_stride = self.width as usize * bpp;
        for row in 0..h as usize {
            let src = row * row_bytes;
            let dst = layer_offset + (y as usize + row) * dst_stride + x as usize * bpp;
            self.pixels[dst..dst + row_bytes].copy_from_slice(&data[src..src + row_bytes]);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct TextureAttachment {
    pub(crate) texture: TextureId,
    pub(crate) layer: u32,
}

pub(crate) struct Framebuffer {
    pub(crate) attachments: [Option<TextureAttachment>; 4],
    /// Non-empty only for the default framebuffer.
    pub(crate) surface: Vec<u8>,
    pub(crate) depth: Vec<f32>,
    pub(crate) stencil: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl Framebuffer {
    pub(crate) fn empty() -> Self {
        Framebuffer {
            attachments: [None; 4],
            surface: Vec::new(),
            depth: Vec::new(),
            stencil: Vec::new(),
            width: 0,
            height: 0,
        }
    }

    pub(crate) fn resize_buffers(&mut self) {
        let len = self.width as usize * self.height as usize;
        if self.depth.len() != len {
            self.depth = vec![1.0f32; len];
        }
        if self.stencil.len() != len {
            self.stencil = vec![0u8; len];
        }
    }
}
