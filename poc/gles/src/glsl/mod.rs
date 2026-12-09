//! Restricted GLSL ES 3.00 front end for the Lodolite GLES profile.
//!
//! This is a vertical slice, not a conformance implementation. It accepts the
//! documented subset in `docs/gles-glsl.md`, type-checks both stages, links
//! them and executes the resulting IR in the existing deterministic pipeline.
//! Unsupported syntax is rejected with a line/column diagnostic.

mod ast;
mod compile;
mod error;
mod ir;
mod lexer;
mod parser;
pub(crate) mod types;

use alloc::string::String;
use alloc::vec::Vec;

pub use error::GlslError;
pub(crate) use ir::{ShaderProgram, UniformDef};
pub use types::ShaderStage;

use crate::program::Program;
use crate::{Context, ProgramId};
use ast::{GlobalDecl, Span};
use compile::compile_stage;
use ir::{ExecutableStage, IrExpr, IrStmt};
pub(crate) use types::Value;

impl Context {
    /// Compile and link a vertex/fragment pair from GLSL source.
    ///
    /// The returned program is immutable apart from its uniform values and can
    /// be drawn with the same `use_program`/`draw_arrays` calls as a built-in.
    /// Compilation is deterministic: identical source produces identical IR and
    /// identical diagnostics.
    pub fn create_program_from_source(
        &mut self,
        vertex_source: &str,
        fragment_source: &str,
    ) -> Result<ProgramId, GlslError> {
        let shader = compile_program(vertex_source, fragment_source)?;
        let id = ProgramId(self.programs.len() as u32);
        self.programs.push(Program::new_shader(shader));
        Ok(id)
    }

    /// Set a `float` uniform on the currently bound GLSL program.
    pub fn set_uniform_f32(&mut self, name: &str, value: f32) -> Result<(), crate::Error> {
        self.set_shader_uniform(name, Value::Float(value))
    }

    /// Set an `int` uniform on the currently bound GLSL program.
    pub fn set_uniform_i32(&mut self, name: &str, value: i32) -> Result<(), crate::Error> {
        self.set_shader_uniform(name, Value::Int(value))
    }

    /// Set a `bool` uniform on the currently bound GLSL program.
    pub fn set_uniform_bool(&mut self, name: &str, value: bool) -> Result<(), crate::Error> {
        self.set_shader_uniform(name, Value::Bool(value))
    }

    /// Set a `vec2` uniform on the currently bound GLSL program.
    pub fn set_uniform_vec2(&mut self, name: &str, value: [f32; 2]) -> Result<(), crate::Error> {
        self.set_shader_uniform(name, Value::Vec2(value))
    }

    /// Set a `vec3` uniform on the currently bound GLSL program.
    pub fn set_uniform_vec3(&mut self, name: &str, value: [f32; 3]) -> Result<(), crate::Error> {
        self.set_shader_uniform(name, Value::Vec3(value))
    }

    /// Set a `vec4` uniform on the currently bound GLSL program.
    pub fn set_uniform_vec4(&mut self, name: &str, value: [f32; 4]) -> Result<(), crate::Error> {
        self.set_shader_uniform(name, Value::Vec4(value))
    }

    /// Set a column-major `mat4` uniform on the currently bound GLSL program.
    pub fn set_uniform_mat4(&mut self, name: &str, value: &[f32; 16]) -> Result<(), crate::Error> {
        self.set_shader_uniform(name, Value::Mat4(*value))
    }

    pub(crate) fn set_shader_uniform(
        &mut self,
        name: &str,
        value: Value,
    ) -> Result<(), crate::Error> {
        let id = self.bound_program.ok_or(crate::Error::MissingBinding)?;
        let program = self
            .programs
            .get_mut(id.0 as usize)
            .ok_or(crate::Error::InvalidHandle)?;
        let Some(shader) = program.shader.as_mut() else {
            return Err(crate::Error::InvalidParameter);
        };
        if shader.set_uniform(name, value) {
            Ok(())
        } else {
            Err(crate::Error::InvalidParameter)
        }
    }
}

pub(crate) fn compile_program(
    vertex_source: &str,
    fragment_source: &str,
) -> Result<ShaderProgram, GlslError> {
    let vertex_unit = parser::parse(vertex_source, ShaderStage::Vertex)?;
    let fragment_unit = parser::parse(fragment_source, ShaderStage::Fragment)?;
    let vertex = compile_stage(&vertex_unit, ShaderStage::Vertex)?;
    let fragment = compile_stage(&fragment_unit, ShaderStage::Fragment)?;
    link(vertex, fragment, vertex_source, fragment_source)
}

fn link(
    mut vertex: ir::StageIr,
    mut fragment: ir::StageIr,
    vertex_source: &str,
    fragment_source: &str,
) -> Result<ShaderProgram, GlslError> {
    // Merge uniforms by name. The first declaration fixes the type.
    let mut uniforms: Vec<UniformDef> = Vec::new();
    let mut vertex_map: Vec<u16> = Vec::with_capacity(vertex.uniforms.len());
    for decl in &vertex.uniforms {
        vertex_map.push(uniform_slot(&mut uniforms, decl, ShaderStage::Vertex)?);
    }
    let mut fragment_map: Vec<u16> = Vec::with_capacity(fragment.uniforms.len());
    for decl in &fragment.uniforms {
        fragment_map.push(uniform_slot(&mut uniforms, decl, ShaderStage::Fragment)?);
    }

    // Match fragment inputs to vertex outputs by name and type.
    if fragment.inputs.len() > compile::MAX_VARYINGS {
        let span = fragment
            .inputs
            .get(compile::MAX_VARYINGS)
            .map(|decl| decl.span)
            .unwrap_or(Span { line: 1, column: 1 });
        return Err(GlslError::new(
            ShaderStage::Fragment,
            span.line,
            span.column,
            "at most two fragment varyings are supported",
        ));
    }
    let mut varying_map: Vec<u8> = Vec::with_capacity(fragment.inputs.len());
    for input in &fragment.inputs {
        let Some(slot) = vertex
            .outputs
            .iter()
            .position(|output| output.name == input.name)
        else {
            return Err(GlslError::new(
                ShaderStage::Fragment,
                input.span.line,
                input.span.column,
                "no matching vertex varying",
            ));
        };
        if vertex.outputs[slot].ty != input.ty {
            return Err(GlslError::new(
                ShaderStage::Fragment,
                input.span.line,
                input.span.column,
                "varying type does not match the vertex stage",
            ));
        }
        varying_map.push(slot as u8);
    }

    remap_stage(&mut vertex, &vertex_map, &[]);
    remap_stage(&mut fragment, &fragment_map, &varying_map);

    let has_sampler = fragment.has_sampler;
    Ok(ShaderProgram {
        vertex: ExecutableStage {
            local_types: vertex.local_types,
            body: vertex.body,
        },
        fragment: ExecutableStage {
            local_types: fragment.local_types,
            body: fragment.body,
        },
        uniforms,
        has_sampler,
        vertex_source: String::from(vertex_source),
        fragment_source: String::from(fragment_source),
    })
}

fn uniform_slot(
    uniforms: &mut Vec<UniformDef>,
    decl: &GlobalDecl,
    stage: ShaderStage,
) -> Result<u16, GlslError> {
    if let Some(index) = uniforms
        .iter()
        .position(|uniform| uniform.name == decl.name)
    {
        if uniforms[index].ty != decl.ty {
            return Err(GlslError::new(
                stage,
                decl.span.line,
                decl.span.column,
                "uniform type does not match its other-stage declaration",
            ));
        }
        return Ok(index as u16);
    }
    uniforms.push(UniformDef {
        name: decl.name.clone(),
        ty: decl.ty,
        value: decl.ty.default_value(),
    });
    Ok((uniforms.len() - 1) as u16)
}

fn remap_stage(stage: &mut ir::StageIr, uniforms: &[u16], varyings: &[u8]) {
    remap_statements(&mut stage.body, uniforms, varyings);
}

fn remap_statements(statements: &mut [IrStmt], uniforms: &[u16], varyings: &[u8]) {
    for statement in statements {
        match statement {
            IrStmt::StoreLocal(_, expr)
            | IrStmt::StorePosition(expr)
            | IrStmt::StoreVarying(_, expr)
            | IrStmt::StoreOutput(expr) => remap_expr(expr, uniforms, varyings),
            IrStmt::If(condition, then_branch, else_branch) => {
                remap_expr(condition, uniforms, varyings);
                remap_statements(then_branch, uniforms, varyings);
                remap_statements(else_branch, uniforms, varyings);
            }
            IrStmt::Discard | IrStmt::Return => {}
        }
    }
}

fn remap_expr(expr: &mut IrExpr, uniforms: &[u16], varyings: &[u8]) {
    match expr {
        IrExpr::Const(_) | IrExpr::Attribute(..) | IrExpr::Local(_) => {}
        IrExpr::Uniform(index) => {
            if let Some(mapped) = uniforms.get(*index as usize) {
                *index = *mapped;
            }
        }
        IrExpr::Varying(index, _) => {
            if let Some(mapped) = varyings.get(*index as usize) {
                *index = *mapped;
            }
        }
        IrExpr::Sample { sampler, coord } => {
            if let Some(mapped) = uniforms.get(*sampler as usize) {
                *sampler = *mapped;
            }
            remap_expr(coord, uniforms, varyings);
        }
        IrExpr::Unary(_, operand) | IrExpr::Swizzle(operand, _) => {
            remap_expr(operand, uniforms, varyings);
        }
        IrExpr::Binary(_, left, right) | IrExpr::MatMulVec(left, right) => {
            remap_expr(left, uniforms, varyings);
            remap_expr(right, uniforms, varyings);
        }
        IrExpr::Construct(_, arguments) => {
            for argument in arguments {
                remap_expr(argument, uniforms, varyings);
            }
        }
    }
}
