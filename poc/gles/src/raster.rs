//! Raster primitives: edge functions, top-left rule, comparisons and blending.

use crate::{BlendEquation, BlendFactor, Compare, StencilOp};

/// Signed edge function for screen-space (y-down) coordinates.
pub(crate) fn edge(
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    px: f32,
    py: f32,
) -> f32 {
    (bx - ax) * (py - ay) - (by - ay) * (px - ax)
}

/// Top-left fill rule for a positively oriented (area > 0) triangle in a
/// y-down coordinate system.
pub(crate) fn is_top_left(ax: f32, ay: f32, bx: f32, by: f32) -> bool {
    let dx = bx - ax;
    let dy = by - ay;
    dy < 0.0 || (dy == 0.0 && dx > 0.0)
}

pub(crate) fn compare_f32(func: Compare, src: f32, dst: f32) -> bool {
    match func {
        Compare::Never => false,
        Compare::Less => src < dst,
        Compare::LessEqual => src <= dst,
        Compare::Equal => src == dst,
        Compare::GreaterEqual => src >= dst,
        Compare::Greater => src > dst,
        Compare::NotEqual => src != dst,
        Compare::Always => true,
    }
}

pub(crate) fn compare_u8(func: Compare, src: u8, dst: u8) -> bool {
    match func {
        Compare::Never => false,
        Compare::Less => src < dst,
        Compare::LessEqual => src <= dst,
        Compare::Equal => src == dst,
        Compare::GreaterEqual => src >= dst,
        Compare::Greater => src > dst,
        Compare::NotEqual => src != dst,
        Compare::Always => true,
    }
}

pub(crate) fn stencil_apply(op: StencilOp, current: u8, reference: u8) -> u8 {
    match op {
        StencilOp::Keep => current,
        StencilOp::Zero => 0,
        StencilOp::Replace => reference,
        StencilOp::Increment => current.saturating_add(1),
        StencilOp::IncrementWrap => current.wrapping_add(1),
        StencilOp::Decrement => current.saturating_sub(1),
        StencilOp::DecrementWrap => current.wrapping_sub(1),
        StencilOp::Invert => !current,
    }
}

pub(crate) fn blend_factor(
    factor: BlendFactor,
    src: [f32; 4],
    dst: [f32; 4],
    constant: [f32; 4],
) -> [f32; 4] {
    match factor {
        BlendFactor::Zero => [0.0; 4],
        BlendFactor::One => [1.0; 4],
        BlendFactor::SrcColor => src,
        BlendFactor::OneMinusSrcColor => [
            1.0 - src[0],
            1.0 - src[1],
            1.0 - src[2],
            1.0 - src[3],
        ],
        BlendFactor::SrcAlpha => [src[3]; 4],
        BlendFactor::OneMinusSrcAlpha => [1.0 - src[3]; 4],
        BlendFactor::DstColor => dst,
        BlendFactor::OneMinusDstColor => [
            1.0 - dst[0],
            1.0 - dst[1],
            1.0 - dst[2],
            1.0 - dst[3],
        ],
        BlendFactor::DstAlpha => [dst[3]; 4],
        BlendFactor::OneMinusDstAlpha => [1.0 - dst[3]; 4],
        BlendFactor::ConstantColor => constant,
        BlendFactor::OneMinusConstantColor => [
            1.0 - constant[0],
            1.0 - constant[1],
            1.0 - constant[2],
            1.0 - constant[3],
        ],
        BlendFactor::ConstantAlpha => [constant[3]; 4],
        BlendFactor::OneMinusConstantAlpha => [1.0 - constant[3]; 4],
    }
}

pub(crate) fn blend_equation(
    equation: BlendEquation,
    src: [f32; 4],
    dst: [f32; 4],
    src_factor: [f32; 4],
    dst_factor: [f32; 4],
) -> [f32; 4] {
    let mut out = [0.0f32; 4];
    for channel in 0..4 {
        let s = src[channel] * src_factor[channel];
        let d = dst[channel] * dst_factor[channel];
        out[channel] = match equation {
            BlendEquation::Add => s + d,
            BlendEquation::Subtract => s - d,
            BlendEquation::ReverseSubtract => d - s,
        };
    }
    out
}
