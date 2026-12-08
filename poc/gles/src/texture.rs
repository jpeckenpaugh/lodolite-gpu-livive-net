//! Texture sampling, filters, array layers and exact piecewise sRGB.

use crate::object::Texture;
use crate::{Counters, Error, Filter, Format, Wrap};

const LN2: f32 = core::f32::consts::LN_2;
const INV_LN2: f32 = core::f32::consts::LOG2_E;
const SQRT_2: f32 = core::f32::consts::SQRT_2;

/// Deterministic floor for ordinary magnitudes. Used instead of `f32::floor`,
/// which lives in `std`.
pub(crate) fn floor_f32(value: f32) -> f32 {
    if !value.is_finite() {
        return value;
    }
    let truncated = value as i64 as f32;
    if truncated > value {
        truncated - 1.0
    } else {
        truncated
    }
}

pub(crate) fn floor_i32(value: f32) -> i32 {
    floor_f32(value) as i32
}

fn ln(value: f32) -> f32 {
    if value <= 0.0 || value.is_nan() {
        return f32::NEG_INFINITY;
    }
    let bits = value.to_bits();
    let mut exponent = ((bits >> 23) & 0xff) as i32 - 127;
    let mut mantissa = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000);
    // Reduce to [1, sqrt(2)] so the atanh series argument is small.
    if mantissa > SQRT_2 {
        mantissa *= 0.5;
        exponent += 1;
    }
    let z = (mantissa - 1.0) / (mantissa + 1.0);
    let z2 = z * z;
    let mut term = z;
    let mut sum = z;
    let mut k = 1;
    while k <= 10 {
        term *= z2;
        sum += term / (2 * k + 1) as f32;
        k += 1;
    }
    2.0 * sum + exponent as f32 * LN2
}

fn exp(value: f32) -> f32 {
    let value = value.clamp(-80.0, 80.0);
    let k = floor_f32(value * INV_LN2 + 0.5);
    let r = value - k * LN2;
    let mut sum = 1.0f32;
    let mut term = 1.0f32;
    let mut n = 1;
    while n <= 12 {
        term *= r / n as f32;
        sum += term;
        n += 1;
    }
    let ki = k as i32;
    if ki < -126 {
        return 0.0;
    }
    let scale = f32::from_bits(((ki + 127) as u32) << 23);
    scale * sum
}

fn powf(base: f32, exponent: f32) -> f32 {
    if base <= 0.0 {
        0.0
    } else {
        exp(ln(base) * exponent)
    }
}

pub(crate) fn linear_to_srgb(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * powf(value, 1.0 / 2.4) - 0.055
    }
}

pub(crate) fn srgb_to_linear(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.040_45 {
        value / 12.92
    } else {
        powf((value + 0.055) / 1.055, 2.4)
    }
}

fn to_u8(value: f32) -> u8 {
    let scaled = value.clamp(0.0, 1.0) * 255.0 + 0.5;
    scaled as u8
}

pub(crate) fn encode_byte(format: Format, channel: usize, linear: f32) -> u8 {
    if format.is_srgb() && channel < 3 {
        to_u8(linear_to_srgb(linear))
    } else {
        to_u8(linear)
    }
}

pub(crate) fn decode_byte(format: Format, channel: usize, byte: u8) -> f32 {
    let value = byte as f32 / 255.0;
    if format.is_srgb() && channel < 3 {
        srgb_to_linear(value)
    } else {
        value
    }
}

pub(crate) fn clear_color_bytes(format: Format, color: [f32; 4]) -> [u8; 4] {
    [
        encode_byte(format, 0, color[0]),
        encode_byte(format, 1, color[1]),
        encode_byte(format, 2, color[2]),
        encode_byte(format, 3, color[3]),
    ]
}

fn wrap_coord(value: f32, wrap: Wrap) -> f32 {
    match wrap {
        Wrap::ClampToEdge => value.clamp(0.0, 1.0),
        Wrap::Repeat => value - floor_f32(value),
    }
}

fn wrap_index(index: i32, size: u32, wrap: Wrap) -> usize {
    let size_i = size as i32;
    match wrap {
        Wrap::ClampToEdge => index.clamp(0, size_i - 1) as usize,
        Wrap::Repeat => index.rem_euclid(size_i) as usize,
    }
}

fn texel(texture: &Texture, layer: u32, x: usize, y: usize, counters: &mut Counters) -> [f32; 4] {
    let bpp = texture.format.bytes_per_pixel();
    let layer_len = texture.layer_len();
    let index = layer as usize * layer_len + (y * texture.width as usize + x) * bpp;
    counters.texture_samples += 1;
    let bytes = &texture.pixels[index..index + 4];
    [
        decode_byte(texture.format, 0, bytes[0]),
        decode_byte(texture.format, 1, bytes[1]),
        decode_byte(texture.format, 2, bytes[2]),
        decode_byte(texture.format, 3, bytes[3]),
    ]
}

/// Sample `texture` at normalised `(u, v)` with `u = 0` at the left and
/// `v = 0` at the top. M0 uses the `mag` filter (no LOD selection); `min` is
/// retained in object state for later milestones.
pub(crate) fn sample(
    texture: &Texture,
    u: f32,
    v: f32,
    layer: u32,
    counters: &mut Counters,
) -> Result<[f32; 4], Error> {
    if layer >= texture.layers || texture.width == 0 || texture.height == 0 {
        return Err(Error::InvalidParameter);
    }
    let u = if u.is_finite() { u } else { 0.0 };
    let v = if v.is_finite() { v } else { 0.0 };
    match texture.mag_filter {
        Filter::Nearest => {
            let u = wrap_coord(u, texture.wrap);
            let v = wrap_coord(v, texture.wrap);
            let mut x = floor_i32(u * texture.width as f32);
            let mut y = floor_i32(v * texture.height as f32);
            if x >= texture.width as i32 {
                x = texture.width as i32 - 1;
            }
            if y >= texture.height as i32 {
                y = texture.height as i32 - 1;
            }
            let x = wrap_index(x, texture.width, texture.wrap);
            let y = wrap_index(y, texture.height, texture.wrap);
            Ok(texel(texture, layer, x, y, counters))
        }
        Filter::Linear => {
            let u = wrap_coord(u, texture.wrap);
            let v = wrap_coord(v, texture.wrap);
            let fx = u * texture.width as f32 - 0.5;
            let fy = v * texture.height as f32 - 0.5;
            let x0 = floor_i32(fx);
            let y0 = floor_i32(fy);
            let tx = fx - x0 as f32;
            let ty = fy - y0 as f32;
            let x0i = wrap_index(x0, texture.width, texture.wrap);
            let x1i = wrap_index(x0 + 1, texture.width, texture.wrap);
            let y0i = wrap_index(y0, texture.height, texture.wrap);
            let y1i = wrap_index(y0 + 1, texture.height, texture.wrap);
            let c00 = texel(texture, layer, x0i, y0i, counters);
            let c10 = texel(texture, layer, x1i, y0i, counters);
            let c01 = texel(texture, layer, x0i, y1i, counters);
            let c11 = texel(texture, layer, x1i, y1i, counters);
            let mut out = [0.0f32; 4];
            for (channel, value) in out.iter_mut().enumerate() {
                let top = c00[channel] * (1.0 - tx) + c10[channel] * tx;
                let bottom = c01[channel] * (1.0 - tx) + c11[channel] * tx;
                *value = top * (1.0 - ty) + bottom * ty;
            }
            Ok(out)
        }
    }
}
