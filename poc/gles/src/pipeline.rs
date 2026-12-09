//! Vertex fetch, primitive assembly and the draw loop.

use alloc::vec::Vec;

use crate::object::Vao;
use crate::raster::{
    blend_equation, blend_factor, compare_f32, compare_u8, edge, is_top_left, stencil_apply,
};
use crate::texture::{encode_byte, floor_i32, sample};
use crate::{BuiltinProgram, Context, Error, Format, Mode};

#[derive(Clone, Copy)]
struct VertexOut {
    x: f32,
    y: f32,
    z: f32,
    v0: [f32; 4],
    v1: [f32; 4],
}

struct ColorBuf {
    data: Vec<u8>,
    offset: usize,
    format: Format,
}

fn mul4(matrix: &[f32; 16], value: [f32; 4]) -> [f32; 4] {
    let mut out = [0.0f32; 4];
    for row in 0..4 {
        out[row] = matrix[row] * value[0]
            + matrix[4 + row] * value[1]
            + matrix[8 + row] * value[2]
            + matrix[12 + row] * value[3];
    }
    out
}

fn interpolate(
    a: [f32; 4],
    b: [f32; 4],
    c: [f32; 4],
    wa: f32,
    wb: f32,
    wc: f32,
) -> [f32; 4] {
    [
        a[0] * wa + b[0] * wb + c[0] * wc,
        a[1] * wa + b[1] * wb + c[1] * wc,
        a[2] * wa + b[2] * wb + c[2] * wc,
        a[3] * wa + b[3] * wb + c[3] * wc,
    ]
}

fn fetch_attribute(
    buffers: &[crate::object::Buffer],
    vao: &Vao,
    index: usize,
    vertex: u32,
    instance: u32,
) -> Result<[f32; 4], Error> {
    let attrib = match vao.attribs.get(index).and_then(|slot| *slot) {
        Some(attrib) => attrib,
        None => return Ok([0.0, 0.0, 0.0, 1.0]),
    };
    let buffer = buffers
        .get(attrib.buffer.0 as usize)
        .ok_or(Error::InvalidHandle)?;
    let element = instance.checked_div(attrib.divisor).unwrap_or(vertex) as usize;
    let base = attrib.offset as usize + element * attrib.stride as usize;
    let mut out = [0.0f32, 0.0, 0.0, 1.0];
    for (channel, slot) in out
        .iter_mut()
        .take(attrib.size.min(4) as usize)
        .enumerate()
    {
        let start = base + channel * 4;
        let end = start.checked_add(4).ok_or(Error::BufferOutOfBounds)?;
        if end > buffer.data.len() {
            return Err(Error::BufferOutOfBounds);
        }
        *slot = f32::from_le_bytes([
            buffer.data[start],
            buffer.data[start + 1],
            buffer.data[start + 2],
            buffer.data[start + 3],
        ]);
    }
    Ok(out)
}

fn has_attribute(vao: &Vao, index: usize) -> bool {
    matches!(vao.attribs.get(index), Some(Some(_)))
}

impl Context {
    /// Draw `count` vertices as triangles from `first` with one instance.
    pub fn draw_arrays(&mut self, mode: Mode, first: u32, count: u32) -> Result<(), Error> {
        self.draw_arrays_instanced(mode, first, count, 1)
    }

    /// Draw `count` vertices as triangles, repeating the primitive `instances`
    /// times. Attributes with a non-zero divisor advance per instance.
    pub fn draw_arrays_instanced(
        &mut self,
        mode: Mode,
        first: u32,
        count: u32,
        instances: u32,
    ) -> Result<(), Error> {
        if mode != Mode::Triangles {
            return Err(Error::UnsupportedMode);
        }
        if instances == 0 || count < 3 {
            return Ok(());
        }
        let program_id = self.bound_program.ok_or(Error::MissingBinding)?;
        let vao_id = self.bound_vao.ok_or(Error::MissingBinding)?;
        let program = self
            .programs
            .get(program_id.0 as usize)
            .ok_or(Error::InvalidHandle)?;
        let vao = self.vaos.get(vao_id.0 as usize).ok_or(Error::InvalidHandle)?;
        let kind = program.kind;
        let mvp = program.mvp;
        let tex_matrix = program.tex_matrix;
        let uniform_color = program.color;
        let layer = program.layer;
        let shader = program.shader.as_ref();

        let fbi = self.bound_framebuffer.0 as usize;
        let is_default = fbi == 0;
        if fbi >= self.framebuffers.len() {
            return Err(Error::InvalidHandle);
        }

        // Resolve target dimensions, attachment formats and layer offsets.
        let (width, height) = if is_default {
            (self.width, self.height)
        } else {
            let fb = &self.framebuffers[fbi];
            (fb.width, fb.height)
        };
        if width == 0 || height == 0 {
            return Err(Error::IncompleteFramebuffer);
        }
        let mut attachment_texture = [usize::MAX; 4];
        let mut attachment_layer = [0u32; 4];
        let mut attachment_format = [Format::Rgba8; 4];
        let mut attachment_present = [false; 4];
        if is_default {
            attachment_present[0] = true;
        } else {
            let fb = &self.framebuffers[fbi];
            for (i, slot) in fb.attachments.iter().enumerate() {
                if let Some(att) = slot {
                    let texture = self
                        .textures
                        .get(att.texture.0 as usize)
                        .ok_or(Error::InvalidHandle)?;
                    if texture.width != width || texture.height != height {
                        return Err(Error::IncompleteFramebuffer);
                    }
                    attachment_texture[i] = att.texture.0 as usize;
                    attachment_layer[i] = att.layer;
                    attachment_format[i] = texture.format;
                    attachment_present[i] = true;
                }
            }
            if !attachment_present.iter().any(|present| *present) {
                return Err(Error::IncompleteFramebuffer);
            }
            for i in 0..4 {
                for j in (i + 1)..4 {
                    if attachment_present[i]
                        && attachment_present[j]
                        && attachment_texture[i] == attachment_texture[j]
                    {
                        // M0 detaches each backing texture once per draw, so a
                        // texture may not be attached to two slots at once.
                        return Err(Error::IncompleteFramebuffer);
                    }
                }
            }
        }

        let needs_texture = matches!(kind, BuiltinProgram::Textured | BuiltinProgram::Blit)
            || shader.is_some_and(|program| program.has_sampler);
        let mut sampled_texture = usize::MAX;
        if needs_texture {
            let texture_id = self
                .bound_textures
                .first()
                .and_then(|slot| *slot)
                .ok_or(Error::MissingBinding)?;
            let index = texture_id.0 as usize;
            let texture = self.textures.get(index).ok_or(Error::InvalidHandle)?;
            if layer >= texture.layers || texture.width == 0 || texture.height == 0 {
                return Err(Error::InvalidParameter);
            }
            if attachment_present
                .iter()
                .enumerate()
                .any(|(i, present)| *present && !is_default && attachment_texture[i] == index)
            {
                return Err(Error::InvalidParameter);
            }
            sampled_texture = index;
        }

        // Detach target storage so rasterisation can hold mutable slices while
        // still sampling other textures immutably.
        let mut colors: [Option<ColorBuf>; 4] = [None, None, None, None];
        if is_default {
            let surface = core::mem::take(&mut self.framebuffers[0].surface);
            colors[0] = Some(ColorBuf {
                data: surface,
                offset: 0,
                format: Format::Rgba8,
            });
        } else {
            for i in 0..4 {
                if attachment_present[i] {
                    let texture = &mut self.textures[attachment_texture[i]];
                    let data = core::mem::take(&mut texture.pixels);
                    let offset = attachment_layer[i] as usize * texture.layer_len();
                    colors[i] = Some(ColorBuf {
                        data,
                        offset,
                        format: attachment_format[i],
                    });
                }
            }
        }
        let mut depth_buffer = core::mem::take(&mut self.framebuffers[fbi].depth);
        let mut stencil_buffer = core::mem::take(&mut self.framebuffers[fbi].stencil);
        let needed_pixels = width as usize * height as usize;
        if depth_buffer.len() != needed_pixels {
            depth_buffer.resize(needed_pixels, 1.0);
        }
        if stencil_buffer.len() != needed_pixels {
            stencil_buffer.resize(needed_pixels, 0);
        }

        let blend = self.blend;
        let depth_state = self.depth;
        let stencil_state = self.stencil;
        let color_mask = self.color_mask;
        let viewport = self.viewport;
        let scissor_enabled = self.scissor_enabled;
        let scissor = self.scissor;
        let mut counters = self.counters;

        counters.draws += 1;
        counters.vertices += count as u64 * instances as u64;
        counters.simulated_cycles += 8;

        let textures = &self.textures;
        let buffers = &self.buffers;

        let result = (|| -> Result<(), Error> {
            for offset in (0..count.saturating_sub(2)).step_by(3) {
                for instance in 0..instances {
                    let mut vertices = [VertexOut {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                        v0: [0.0; 4],
                        v1: [0.0; 4],
                    }; 3];
                    for (slot, vertex_offset) in vertices.iter_mut().zip(0..3u32) {
                        let vertex = first + offset + vertex_offset;
                        let a0 = fetch_attribute(buffers, vao, 0, vertex, instance)?;
                        let a1 = fetch_attribute(buffers, vao, 1, vertex, instance)?;
                        let a2 = fetch_attribute(buffers, vao, 2, vertex, instance)?;
                        let a3 = fetch_attribute(buffers, vao, 3, vertex, instance)?;
                        let (clip, v0, v1) = if let Some(shader) = shader {
                            let result = shader
                                .vertex
                                .run_vertex(&shader.uniforms, &[a0, a1, a2, a3])?;
                            (result.position, result.varyings[0], result.varyings[1])
                        } else {
                            let pixel = [a0[0] + a2[0], a0[1] + a2[1], 0.0, 1.0];
                            let (v0, v1) = match kind {
                                BuiltinProgram::Solid => {
                                    let color = if has_attribute(vao, 3) {
                                        a3
                                    } else {
                                        uniform_color
                                    };
                                    (color, [0.0; 4])
                                }
                                BuiltinProgram::Textured | BuiltinProgram::Blit => {
                                    let uv = mul4(&tex_matrix, [a1[0], a1[1], 0.0, 1.0]);
                                    ([uv[0], uv[1], 0.0, 1.0], uniform_color)
                                }
                                BuiltinProgram::Sprite => (a1, uniform_color),
                            };
                            (mul4(&mvp, pixel), v0, v1)
                        };
                        if clip[3] == 0.0 || !clip[3].is_finite() {
                            return Err(Error::InvalidParameter);
                        }
                        let inv_w = 1.0 / clip[3];
                        let ndc_x = clip[0] * inv_w;
                        let ndc_y = clip[1] * inv_w;
                        let ndc_z = clip[2] * inv_w;
                        let x = viewport[0] as f32
                            + (ndc_x * 0.5 + 0.5) * viewport[2] as f32;
                        let y = viewport[1] as f32
                            + (ndc_y * 0.5 + 0.5) * viewport[3] as f32;
                        let z = ndc_z * 0.5 + 0.5;
                        *slot = VertexOut { x, y, z, v0, v1 };
                    }

                    let mut area = edge(
                        vertices[0].x,
                        vertices[0].y,
                        vertices[1].x,
                        vertices[1].y,
                        vertices[2].x,
                        vertices[2].y,
                    );
                    if area == 0.0 || !area.is_finite() {
                        continue;
                    }
                    if area < 0.0 {
                        vertices.swap(1, 2);
                        area = -area;
                    }
                    counters.primitive_tests += 1;
                    counters.simulated_cycles += 1;

                    let mut left = 0i32;
                    let mut right = width as i32;
                    let mut top = 0i32;
                    let mut bottom = height as i32;
                    left = left.max(viewport[0]);
                    top = top.max(viewport[1]);
                    right = right.min(viewport[0] + viewport[2]);
                    bottom = bottom.min(viewport[1] + viewport[3]);
                    if scissor_enabled {
                        left = left.max(scissor[0]);
                        top = top.max(scissor[1]);
                        right = right.min(scissor[0] + scissor[2]);
                        bottom = bottom.min(scissor[1] + scissor[3]);
                    }
                    if left >= right || top >= bottom {
                        continue;
                    }

                    let min_x = vertices[0]
                        .x
                        .min(vertices[1].x)
                        .min(vertices[2].x);
                    let max_x = vertices[0]
                        .x
                        .max(vertices[1].x)
                        .max(vertices[2].x);
                    let min_y = vertices[0]
                        .y
                        .min(vertices[1].y)
                        .min(vertices[2].y);
                    let max_y = vertices[0]
                        .y
                        .max(vertices[1].y)
                        .max(vertices[2].y);
                    let x_start = floor_i32(min_x).max(left);
                    let x_end = floor_i32(max_x).min(right - 1);
                    let y_start = floor_i32(min_y).max(top);
                    let y_end = floor_i32(max_y).min(bottom - 1);
                    if x_start > x_end || y_start > y_end {
                        continue;
                    }

                    for y in y_start..=y_end {
                        let py = y as f32 + 0.5;
                        for x in x_start..=x_end {
                            let px = x as f32 + 0.5;
                            let w0 = edge(
                                vertices[1].x,
                                vertices[1].y,
                                vertices[2].x,
                                vertices[2].y,
                                px,
                                py,
                            );
                            let w1 = edge(
                                vertices[2].x,
                                vertices[2].y,
                                vertices[0].x,
                                vertices[0].y,
                                px,
                                py,
                            );
                            let w2 = edge(
                                vertices[0].x,
                                vertices[0].y,
                                vertices[1].x,
                                vertices[1].y,
                                px,
                                py,
                            );
                            // Epsilon-biased top-left rule. For a shared edge
                            // exactly one direction is top-left, so a narrow
                            // band around the edge is covered by exactly one
                            // triangle. This closes cracks from f32 projection
                            // error without double-shading.
                            let eps0 = 1e-4
                                + 1e-3
                                    * ((vertices[1].x - vertices[2].x).abs()
                                        + (vertices[1].y - vertices[2].y).abs());
                            let eps1 = 1e-4
                                + 1e-3
                                    * ((vertices[2].x - vertices[0].x).abs()
                                        + (vertices[2].y - vertices[0].y).abs());
                            let eps2 = 1e-4
                                + 1e-3
                                    * ((vertices[0].x - vertices[1].x).abs()
                                        + (vertices[0].y - vertices[1].y).abs());
                            let inside0 = if is_top_left(
                                vertices[1].x,
                                vertices[1].y,
                                vertices[2].x,
                                vertices[2].y,
                            ) {
                                w0 >= -eps0
                            } else {
                                w0 > eps0
                            };
                            let inside1 = if is_top_left(
                                vertices[2].x,
                                vertices[2].y,
                                vertices[0].x,
                                vertices[0].y,
                            ) {
                                w1 >= -eps1
                            } else {
                                w1 > eps1
                            };
                            let inside2 = if is_top_left(
                                vertices[0].x,
                                vertices[0].y,
                                vertices[1].x,
                                vertices[1].y,
                            ) {
                                w2 >= -eps2
                            } else {
                                w2 > eps2
                            };
                            if !(inside0 && inside1 && inside2) {
                                continue;
                            }
                            let b0 = w0 / area;
                            let b1 = w1 / area;
                            let b2 = w2 / area;
                            let fractional_depth = b0 * vertices[0].z
                                + b1 * vertices[1].z
                                + b2 * vertices[2].z;
                            let vary0 = interpolate(
                                vertices[0].v0,
                                vertices[1].v0,
                                vertices[2].v0,
                                b0,
                                b1,
                                b2,
                            );
                            let vary1 = interpolate(
                                vertices[0].v1,
                                vertices[1].v1,
                                vertices[2].v1,
                                b0,
                                b1,
                                b2,
                            );
                            counters.fragments += 1;
                            counters.simulated_cycles += 2;

                            let shaded = if let Some(shader) = shader {
                                let texture = if shader.has_sampler {
                                    Some(&textures[sampled_texture])
                                } else {
                                    None
                                };
                                shader.fragment.run_fragment(
                                    &shader.uniforms,
                                    &[vary0, vary1],
                                    layer,
                                    texture,
                                    &mut counters,
                                )?
                            } else {
                                match kind {
                                    BuiltinProgram::Solid => Some(vary0),
                                    BuiltinProgram::Sprite => {
                                        let ix = floor_i32(vary0[0]);
                                        let iy = floor_i32(vary0[1]);
                                        let dx = 2 * ix - 15;
                                        let dy = 2 * iy - 15;
                                        if dx * dx + dy * dy <= 100 {
                                            Some(vary1)
                                        } else {
                                            None
                                        }
                                    }
                                    BuiltinProgram::Textured | BuiltinProgram::Blit => {
                                        let texture = &textures[sampled_texture];
                                        let texel = sample(
                                            texture,
                                            vary0[0],
                                            vary0[1],
                                            layer,
                                            &mut counters,
                                        )?;
                                        Some([
                                            texel[0] * vary1[0],
                                            texel[1] * vary1[1],
                                            texel[2] * vary1[2],
                                            texel[3] * vary1[3],
                                        ])
                                    }
                                }
                            };
                            let Some(source) = shaded else { continue };

                            let index = y as usize * width as usize + x as usize;

                            let stencil_pass = if stencil_state.enabled {
                                let reference =
                                    stencil_state.reference & stencil_state.value_mask;
                                let current =
                                    stencil_buffer[index] & stencil_state.value_mask;
                                compare_u8(stencil_state.func, reference, current)
                            } else {
                                true
                            };
                            if !stencil_pass {
                                let updated = stencil_apply(
                                    stencil_state.fail,
                                    stencil_buffer[index],
                                    stencil_state.reference,
                                );
                                stencil_buffer[index] = (updated & stencil_state.write_mask)
                                    | (stencil_buffer[index] & !stencil_state.write_mask);
                                counters.bytes_written += 1;
                                continue;
                            }

                            let depth_pass = if depth_state.enabled {
                                compare_f32(
                                    depth_state.func,
                                    fractional_depth,
                                    depth_buffer[index],
                                )
                            } else {
                                true
                            };
                            if !depth_pass {
                                if stencil_state.enabled {
                                    let updated = stencil_apply(
                                        stencil_state.depth_fail,
                                        stencil_buffer[index],
                                        stencil_state.reference,
                                    );
                                    stencil_buffer[index] = (updated & stencil_state.write_mask)
                                        | (stencil_buffer[index]
                                            & !stencil_state.write_mask);
                                    counters.bytes_written += 1;
                                }
                                continue;
                            }

                            if depth_state.enabled && depth_state.write {
                                depth_buffer[index] = fractional_depth;
                                counters.bytes_written += 4;
                            }
                            if stencil_state.enabled {
                                let updated = stencil_apply(
                                    stencil_state.pass,
                                    stencil_buffer[index],
                                    stencil_state.reference,
                                );
                                stencil_buffer[index] = (updated & stencil_state.write_mask)
                                    | (stencil_buffer[index] & !stencil_state.write_mask);
                                counters.bytes_written += 1;
                            }

                            for color in colors.iter_mut().flatten() {
                                let offset = color.offset + index * 4;
                                let old = &color.data[offset..offset + 4];
                                let destination = [
                                    crate::texture::decode_byte(color.format, 0, old[0]),
                                    crate::texture::decode_byte(color.format, 1, old[1]),
                                    crate::texture::decode_byte(color.format, 2, old[2]),
                                    crate::texture::decode_byte(color.format, 3, old[3]),
                                ];
                                let blended = if blend.enabled {
                                    let src_factor = blend_factor(
                                        blend.src,
                                        source,
                                        destination,
                                        blend.constant,
                                    );
                                    let dst_factor = blend_factor(
                                        blend.dst,
                                        source,
                                        destination,
                                        blend.constant,
                                    );
                                    let rgb = blend_equation(
                                        blend.equation,
                                        source,
                                        destination,
                                        src_factor,
                                        dst_factor,
                                    );
                                    let src_alpha_factor = blend_factor(
                                        blend.src_alpha,
                                        source,
                                        destination,
                                        blend.constant,
                                    );
                                    let dst_alpha_factor = blend_factor(
                                        blend.dst_alpha,
                                        source,
                                        destination,
                                        blend.constant,
                                    );
                                    let alpha = blend_equation(
                                        blend.alpha_equation,
                                        source,
                                        destination,
                                        src_alpha_factor,
                                        dst_alpha_factor,
                                    );
                                    [rgb[0], rgb[1], rgb[2], alpha[3]]
                                } else {
                                    source
                                };
                                let mut written = 0u64;
                                for channel in 0..4 {
                                    if color_mask[channel] {
                                        color.data[offset + channel] = encode_byte(
                                            color.format,
                                            channel,
                                            blended[channel],
                                        );
                                        written += 1;
                                    }
                                }
                                counters.bytes_written += written;
                            }
                        }
                    }
                }
            }
            Ok(())
        })();

        // Reattach target storage even if the draw reported an error.
        if is_default {
            if let Some(color) = colors[0].take() {
                self.framebuffers[0].surface = color.data;
            }
        } else {
            for i in 0..4 {
                if attachment_present[i] {
                    if let Some(color) = colors[i].take() {
                        self.textures[attachment_texture[i]].pixels = color.data;
                    }
                }
            }
        }
        self.framebuffers[fbi].depth = depth_buffer;
        self.framebuffers[fbi].stencil = stencil_buffer;
        self.counters = counters;
        result
    }
}
