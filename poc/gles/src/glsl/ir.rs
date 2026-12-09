//! The small typed IR and its deterministic interpreter.
//!
//! The IR is intentionally explicit: no hidden promotion, no implicit
//! conversions, no per-draw state. The fragment interpreter samples texture
//! unit 0 and increments the ordinary texture-sample counter.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::ast::GlobalDecl;
use super::types::{
    construct_value, eval_binary, eval_unary, mat4_mul_vec4, sample_texture, Swizzle, Type, UnOp,
    Value,
};
use crate::object::Texture;
use crate::{Counters, Error};

#[derive(Debug, Clone)]
pub(crate) enum IrExpr {
    Const(Value),
    Attribute(u8, Type),
    Varying(u8, Type),
    Uniform(u16),
    Local(u16),
    Sample { sampler: u16, coord: Box<IrExpr> },
    Unary(UnOp, Box<IrExpr>),
    Binary(super::types::BinOp, Box<IrExpr>, Box<IrExpr>),
    MatMulVec(Box<IrExpr>, Box<IrExpr>),
    Swizzle(Box<IrExpr>, Swizzle),
    Construct(Type, Vec<IrExpr>),
}

#[derive(Debug, Clone)]
pub(crate) enum IrStmt {
    StoreLocal(u16, IrExpr),
    StorePosition(IrExpr),
    StoreVarying(u8, IrExpr),
    StoreOutput(IrExpr),
    If(IrExpr, Vec<IrStmt>, Vec<IrStmt>),
    Discard,
    Return,
}

/// One compiled stage, with stage-local uniform and varying indices. Linking
/// rewrites those indices to the program-wide tables.
#[derive(Debug, Clone)]
pub(crate) struct StageIr {
    pub(crate) uniforms: Vec<GlobalDecl>,
    pub(crate) inputs: Vec<GlobalDecl>,
    pub(crate) outputs: Vec<GlobalDecl>,
    pub(crate) local_types: Vec<Type>,
    pub(crate) body: Vec<IrStmt>,
    pub(crate) has_sampler: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct UniformDef {
    pub(crate) name: String,
    pub(crate) ty: Type,
    pub(crate) value: Value,
}

/// Linked program: two executable stages plus the unified uniform table.
#[derive(Debug, Clone)]
pub(crate) struct ShaderProgram {
    pub(crate) vertex: ExecutableStage,
    pub(crate) fragment: ExecutableStage,
    pub(crate) uniforms: Vec<UniformDef>,
    pub(crate) has_sampler: bool,
    pub(crate) vertex_source: String,
    pub(crate) fragment_source: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ExecutableStage {
    pub(crate) local_types: Vec<Type>,
    pub(crate) body: Vec<IrStmt>,
}

pub(crate) struct VertexResult {
    pub(crate) position: [f32; 4],
    pub(crate) varyings: [[f32; 4]; 2],
}

impl ShaderProgram {
    pub(crate) fn uniform_index(&self, name: &str) -> Option<usize> {
        self.uniforms
            .iter()
            .position(|uniform| uniform.name == name)
    }

    pub(crate) fn set_uniform(&mut self, name: &str, value: Value) -> bool {
        let Some(index) = self.uniform_index(name) else {
            return false;
        };
        if self.uniforms[index].ty != value.ty() {
            return false;
        }
        self.uniforms[index].value = value;
        true
    }
}

impl ExecutableStage {
    pub(crate) fn run_vertex(
        &self,
        uniforms: &[UniformDef],
        attributes: &[[f32; 4]; 4],
    ) -> Result<VertexResult, Error> {
        let mut execution =
            Execution::new(uniforms, attributes, &[[0.0; 4]; 2], self.local_types.len());
        execution.run(&self.body)?;
        Ok(VertexResult {
            position: execution.position,
            varyings: execution.varyings,
        })
    }

    pub(crate) fn run_fragment(
        &self,
        uniforms: &[UniformDef],
        varyings: &[[f32; 4]; 2],
        layer: u32,
        texture: Option<&Texture>,
        counters: &mut Counters,
    ) -> Result<Option<[f32; 4]>, Error> {
        let mut execution =
            Execution::new(uniforms, &[[0.0; 4]; 4], varyings, self.local_types.len());
        execution.texture = texture;
        execution.layer = layer;
        execution.counters = Some(counters);
        execution.run(&self.body)?;
        if execution.discarded {
            Ok(None)
        } else {
            Ok(Some(execution.output))
        }
    }
}

struct Execution<'a> {
    locals: Vec<Value>,
    position: [f32; 4],
    varyings: [[f32; 4]; 2],
    output: [f32; 4],
    attributes: &'a [[f32; 4]; 4],
    inputs: &'a [[f32; 4]; 2],
    uniforms: &'a [UniformDef],
    texture: Option<&'a Texture>,
    layer: u32,
    counters: Option<&'a mut Counters>,
    discarded: bool,
    returned: bool,
}

impl<'a> Execution<'a> {
    fn new(
        uniforms: &'a [UniformDef],
        attributes: &'a [[f32; 4]; 4],
        inputs: &'a [[f32; 4]; 2],
        local_count: usize,
    ) -> Self {
        Execution {
            locals: alloc::vec![Value::Float(0.0); local_count],
            position: [0.0, 0.0, 0.0, 1.0],
            varyings: [[0.0; 4]; 2],
            output: [0.0; 4],
            attributes,
            inputs,
            uniforms,
            texture: None,
            layer: 0,
            counters: None,
            discarded: false,
            returned: false,
        }
    }

    fn run(&mut self, statements: &[IrStmt]) -> Result<(), Error> {
        for statement in statements {
            if self.discarded || self.returned {
                break;
            }
            match statement {
                IrStmt::StoreLocal(index, expr) => {
                    let value = self.eval(expr)?;
                    if let Some(slot) = self.locals.get_mut(*index as usize) {
                        *slot = value;
                    }
                }
                IrStmt::StorePosition(expr) => {
                    let value = self.eval(expr)?;
                    self.position = value.components();
                }
                IrStmt::StoreVarying(index, expr) => {
                    let value = self.eval(expr)?;
                    if let Some(slot) = self.varyings.get_mut(*index as usize) {
                        *slot = value.components();
                    }
                }
                IrStmt::StoreOutput(expr) => {
                    let value = self.eval(expr)?;
                    self.output = value.components();
                }
                IrStmt::If(condition, then_branch, else_branch) => {
                    let value = self.eval(condition)?;
                    if value.as_bool() {
                        self.run(then_branch)?;
                    } else {
                        self.run(else_branch)?;
                    }
                }
                IrStmt::Discard => self.discarded = true,
                IrStmt::Return => self.returned = true,
            }
        }
        Ok(())
    }

    fn eval(&mut self, expr: &IrExpr) -> Result<Value, Error> {
        Ok(match expr {
            IrExpr::Const(value) => *value,
            IrExpr::Attribute(location, ty) => {
                Value::from_components(*ty, self.attributes[*location as usize])
            }
            IrExpr::Varying(index, ty) => Value::from_components(*ty, self.inputs[*index as usize]),
            IrExpr::Uniform(index) => self
                .uniforms
                .get(*index as usize)
                .map(|uniform| uniform.value)
                .unwrap_or(Value::Float(0.0)),
            IrExpr::Local(index) => self
                .locals
                .get(*index as usize)
                .copied()
                .unwrap_or(Value::Float(0.0)),
            IrExpr::Sample { sampler, coord } => {
                let _ = sampler; // Unit 0 is the only supported sampler binding.
                let coord = self.eval(coord)?;
                let Some(texture) = self.texture else {
                    return Err(Error::MissingBinding);
                };
                let Some(counters) = self.counters.as_deref_mut() else {
                    return Err(Error::MissingBinding);
                };
                let components = coord.components();
                let texel = sample_texture(
                    texture,
                    [components[0], components[1]],
                    self.layer,
                    counters,
                )?;
                Value::Vec4(texel)
            }
            IrExpr::Unary(op, operand) => {
                let value = self.eval(operand)?;
                eval_unary(*op, value)
            }
            IrExpr::Binary(op, left, right) => {
                let left = self.eval(left)?;
                let right = self.eval(right)?;
                eval_binary(*op, left, right)
            }
            IrExpr::MatMulVec(matrix, vector) => {
                let matrix = self.eval(matrix)?;
                let vector = self.eval(vector)?;
                if let (Value::Mat4(matrix), _) = (matrix, vector) {
                    Value::Vec4(mat4_mul_vec4(&matrix, vector.components()))
                } else {
                    Value::Vec4([0.0; 4])
                }
            }
            IrExpr::Swizzle(inner, swizzle) => {
                let value = self.eval(inner)?;
                let components = value.components();
                let mut out = [0.0f32; 4];
                for index in 0..swizzle.len as usize {
                    out[index] = components[swizzle.components[index] as usize];
                }
                Value::from_components(swizzle.result_type(value.ty()).unwrap_or(Type::Float), out)
            }
            IrExpr::Construct(ty, arguments) => {
                let mut values = Vec::with_capacity(arguments.len());
                for argument in arguments {
                    values.push(self.eval(argument)?);
                }
                construct_value(*ty, &values).unwrap_or_else(|| ty.default_value())
            }
        })
    }
}
