//! Parameterised built-in programs and their uniform state.
//!
//! Built-ins remain a small static IR selected by `BuiltinProgram`. Programs
//! created from source carry a compiled shader program and ignore the built-in
//! fields; see `docs/gles-glsl.md`.

use crate::glsl::{ShaderProgram, Value};
use crate::{BuiltinProgram, Context, Error, Uniform};

pub(crate) fn identity() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

pub(crate) struct Program {
    pub(crate) kind: BuiltinProgram,
    /// Column-major model-view-projection matrix.
    pub(crate) mvp: [f32; 16],
    /// Column-major texture coordinate transform.
    pub(crate) tex_matrix: [f32; 16],
    pub(crate) color: [f32; 4],
    pub(crate) layer: u32,
    /// Present for programs created with `create_program_from_source`; when
    /// set, the built-in `kind` and matrix/colour fields are ignored.
    pub(crate) shader: Option<ShaderProgram>,
}

impl Program {
    pub(crate) fn new(kind: BuiltinProgram) -> Self {
        Program {
            kind,
            mvp: identity(),
            tex_matrix: identity(),
            color: [1.0, 1.0, 1.0, 1.0],
            layer: 0,
            shader: None,
        }
    }

    pub(crate) fn new_shader(shader: ShaderProgram) -> Self {
        Program {
            kind: BuiltinProgram::Solid,
            mvp: identity(),
            tex_matrix: identity(),
            color: [1.0, 1.0, 1.0, 1.0],
            layer: 0,
            shader: Some(shader),
        }
    }

    fn set_named_uniform(&mut self, name: &str, value: Value) -> bool {
        match self.shader.as_mut() {
            Some(shader) => shader.set_uniform(name, value),
            None => false,
        }
    }
}

impl Context {
    /// Set a matrix uniform on the currently bound program. Passing a
    /// non-matrix slot (`Color` or `Layer`) has no effect.
    pub fn uniform_mat4(&mut self, name: Uniform, value: &[f32; 16]) -> Result<(), Error> {
        let program = self.bound_program_mut()?;
        if program.shader.is_some() {
            let uniform_name = match name {
                Uniform::Mvp => "u_mvp",
                Uniform::TextureMatrix => "u_tex_matrix",
                Uniform::Color | Uniform::Layer => return Ok(()),
            };
            program.set_named_uniform(uniform_name, Value::Mat4(*value));
            return Ok(());
        }
        match name {
            Uniform::Mvp => program.mvp = *value,
            Uniform::TextureMatrix => program.tex_matrix = *value,
            Uniform::Color | Uniform::Layer => {}
        }
        Ok(())
    }

    /// Set a vector uniform on the currently bound program. `Color` stores all
    /// four components; `Layer` stores `value[0]` rounded down. Passing a
    /// matrix slot has no effect.
    pub fn uniform_vec4(&mut self, name: Uniform, value: [f32; 4]) -> Result<(), Error> {
        let program = self.bound_program_mut()?;
        if program.shader.is_some() {
            match name {
                Uniform::Color => {
                    program.set_named_uniform("u_color", Value::Vec4(value));
                }
                Uniform::Layer => {
                    if !value[0].is_finite() || value[0] < 0.0 {
                        return Err(Error::InvalidParameter);
                    }
                    program.layer = floor_to_u32(value[0]);
                }
                Uniform::Mvp | Uniform::TextureMatrix => {}
            }
            return Ok(());
        }
        match name {
            Uniform::Color => program.color = value,
            Uniform::Layer => {
                if !value[0].is_finite() || value[0] < 0.0 {
                    return Err(Error::InvalidParameter);
                }
                program.layer = floor_to_u32(value[0]);
            }
            Uniform::Mvp | Uniform::TextureMatrix => {}
        }
        Ok(())
    }

    fn bound_program_mut(&mut self) -> Result<&mut crate::program::Program, Error> {
        let id = self.bound_program.ok_or(Error::MissingBinding)?;
        self.programs
            .get_mut(id.0 as usize)
            .ok_or(Error::InvalidHandle)
    }
}

/// Truncating floor for non-negative finite values, without `std` float math.
pub(crate) fn floor_to_u32(value: f32) -> u32 {
    if value >= u32::MAX as f32 {
        u32::MAX
    } else {
        value as u32
    }
}

/// Column-major orthographic projection for a top-left-origin pixel space.
/// `(0,0)` maps to NDC `(-1,-1)` and `(width,height)` to `(1,1)`; the viewport
/// then maps NDC y = -1 to the top row, matching the framebuffer convention.
pub fn ortho_pixels(width: u32, height: u32) -> [f32; 16] {
    let w = width as f32;
    let h = height as f32;
    [
        2.0 / w,
        0.0,
        0.0,
        0.0,
        0.0,
        2.0 / h,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        -1.0,
        -1.0,
        0.0,
        1.0,
    ]
}
