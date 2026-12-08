//! Framebuffer attachments, clear and readback.

use crate::texture::clear_color_bytes;
use crate::{ClearMask, Context, Error, Format};

impl Context {
    /// Clear the bound framebuffer. The colour is interpreted as linear RGBA
    /// and encoded appropriately for every colour attachment.
    pub fn clear(
        &mut self,
        mask: ClearMask,
        color: [f32; 4],
        depth: f32,
        stencil: u8,
    ) -> Result<(), Error> {
        let fbi = self.bound_framebuffer.0 as usize;
        let mut bytes_written: u64 = 0;
        if fbi == 0 {
            let fb = self
                .framebuffers
                .get_mut(0)
                .ok_or(Error::InvalidHandle)?;
            if mask.color {
                let bytes = clear_color_bytes(Format::Rgba8, color);
                for pixel in fb.surface.as_chunks_mut::<4>().0 {
                    pixel.copy_from_slice(&bytes);
                }
                bytes_written += fb.surface.len() as u64;
            }
            if mask.depth {
                fb.depth.fill(depth);
                bytes_written += (fb.depth.len() * 4) as u64;
            }
            if mask.stencil {
                fb.stencil.fill(stencil);
                bytes_written += fb.stencil.len() as u64;
            }
        } else {
            if fbi >= self.framebuffers.len() {
                return Err(Error::InvalidHandle);
            }
            let (framebuffers, textures) = (&mut self.framebuffers, &mut self.textures);
            let fb = framebuffers.get_mut(fbi).ok_or(Error::InvalidHandle)?;
            if mask.color {
                for slot in fb.attachments.iter().flatten() {
                    let texture = textures
                        .get_mut(slot.texture.0 as usize)
                        .ok_or(Error::InvalidHandle)?;
                    if slot.layer >= texture.layers {
                        return Err(Error::InvalidParameter);
                    }
                    let bytes = clear_color_bytes(texture.format, color);
                    let layer_len = (texture.width as usize)
                        .checked_mul(texture.height as usize)
                        .and_then(|n| n.checked_mul(texture.format.bytes_per_pixel()))
                        .ok_or(Error::IncompleteFramebuffer)?;
                    let start = (slot.layer as usize)
                        .checked_mul(layer_len)
                        .ok_or(Error::IncompleteFramebuffer)?;
                    let end = start
                        .checked_add(layer_len)
                        .ok_or(Error::IncompleteFramebuffer)?;
                    if end > texture.pixels.len() {
                        return Err(Error::IncompleteFramebuffer);
                    }
                    let layer = &mut texture.pixels[start..end];
                    for pixel in layer.as_chunks_mut::<4>().0 {
                        pixel.copy_from_slice(&bytes);
                    }
                    bytes_written += layer_len as u64;
                }
            }
            if mask.depth {
                fb.depth.fill(depth);
                bytes_written += (fb.depth.len() * 4) as u64;
            }
            if mask.stencil {
                fb.stencil.fill(stencil);
                bytes_written += fb.stencil.len() as u64;
            }
        }
        self.counters.bytes_written += bytes_written;
        self.counters.simulated_cycles += 1 + bytes_written.div_ceil(4);
        Ok(())
    }

    /// Read tightly packed RGBA8 from colour attachment 0 of the bound
    /// framebuffer, with a top-left origin. Bytes are returned exactly as
    /// stored (sRGB attachments therefore return encoded bytes).
    pub fn read_pixels(
        &self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        out: &mut [u8],
    ) -> Result<(), Error> {
        if w == 0 || h == 0 {
            return Err(Error::InvalidDimensions);
        }
        let needed = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(Error::InvalidDimensions)?;
        if out.len() < needed {
            return Err(Error::InvalidSubImage);
        }
        let fbi = self.bound_framebuffer.0 as usize;
        if fbi == 0 {
            let fb = self.framebuffers.first().ok_or(Error::InvalidHandle)?;
            if x.checked_add(w).is_none_or(|end| end > fb.width)
                || y.checked_add(h).is_none_or(|end| end > fb.height)
            {
                return Err(Error::InvalidSubImage);
            }
            let row_bytes = (w as usize)
                .checked_mul(4)
                .ok_or(Error::InvalidSubImage)?;
            let stride = (fb.width as usize)
                .checked_mul(4)
                .ok_or(Error::InvalidSubImage)?;
            for row in 0..h as usize {
                let src = (y as usize + row)
                    .checked_mul(stride)
                    .and_then(|value| {
                        (x as usize)
                            .checked_mul(4)
                            .and_then(|x_offset| value.checked_add(x_offset))
                    })
                    .ok_or(Error::InvalidSubImage)?;
                let src_end = src
                    .checked_add(row_bytes)
                    .ok_or(Error::InvalidSubImage)?;
                if src_end > fb.surface.len() {
                    return Err(Error::InvalidSubImage);
                }
                let dst = row
                    .checked_mul(row_bytes)
                    .ok_or(Error::InvalidSubImage)?;
                let dst_end = dst
                    .checked_add(row_bytes)
                    .ok_or(Error::InvalidSubImage)?;
                if dst_end > out.len() {
                    return Err(Error::InvalidSubImage);
                }
                out[dst..dst_end].copy_from_slice(&fb.surface[src..src_end]);
            }
            Ok(())
        } else {
            let fb = self
                .framebuffers
                .get(fbi)
                .ok_or(Error::InvalidHandle)?;
            let attachment = fb
                .attachments
                .first()
                .and_then(|slot| *slot)
                .ok_or(Error::IncompleteFramebuffer)?;
            let texture = self
                .textures
                .get(attachment.texture.0 as usize)
                .ok_or(Error::InvalidHandle)?;
            if attachment.layer >= texture.layers {
                return Err(Error::InvalidParameter);
            }
            if x.checked_add(w).is_none_or(|end| end > texture.width)
                || y.checked_add(h).is_none_or(|end| end > texture.height)
            {
                return Err(Error::InvalidSubImage);
            }
            let bpp = texture.format.bytes_per_pixel();
            let layer_len = (texture.width as usize)
                .checked_mul(texture.height as usize)
                .and_then(|n| n.checked_mul(bpp))
                .ok_or(Error::IncompleteFramebuffer)?;
            let row_bytes = (w as usize)
                .checked_mul(bpp)
                .ok_or(Error::InvalidSubImage)?;
            let stride = (texture.width as usize)
                .checked_mul(bpp)
                .ok_or(Error::InvalidSubImage)?;
            let layer_offset = (attachment.layer as usize)
                .checked_mul(layer_len)
                .ok_or(Error::IncompleteFramebuffer)?;
            for row in 0..h as usize {
                let src = (y as usize + row)
                    .checked_mul(stride)
                    .and_then(|value| {
                        (x as usize)
                            .checked_mul(bpp)
                            .and_then(|x_offset| value.checked_add(x_offset))
                    })
                    .and_then(|value| layer_offset.checked_add(value))
                    .ok_or(Error::InvalidSubImage)?;
                let src_end = src
                    .checked_add(row_bytes)
                    .ok_or(Error::InvalidSubImage)?;
                if src_end > texture.pixels.len() {
                    return Err(Error::InvalidSubImage);
                }
                let dst = row
                    .checked_mul(row_bytes)
                    .ok_or(Error::InvalidSubImage)?;
                let dst_end = dst
                    .checked_add(row_bytes)
                    .ok_or(Error::InvalidSubImage)?;
                if dst_end > out.len() {
                    return Err(Error::InvalidSubImage);
                }
                out[dst..dst_end].copy_from_slice(&texture.pixels[src..src_end]);
            }
            Ok(())
        }
    }
}
