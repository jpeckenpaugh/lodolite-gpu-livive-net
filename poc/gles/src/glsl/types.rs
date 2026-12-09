//! Types, values and operators shared by the GLSL subset compiler and IR.

use crate::{Counters, Error};

/// Shader stage, used for diagnostics and stage-specific rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShaderStage {
    Vertex,
    Fragment,
}

impl ShaderStage {
    pub(crate) fn name(self) -> &'static str {
        match self {
            ShaderStage::Vertex => "vertex",
            ShaderStage::Fragment => "fragment",
        }
    }
}

/// The GLSL ES 3.00 types accepted by the subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Type {
    Float,
    Int,
    Bool,
    Vec2,
    Vec3,
    Vec4,
    Mat4,
    Sampler2D,
}

impl Type {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "float" => Type::Float,
            "int" => Type::Int,
            "bool" => Type::Bool,
            "vec2" => Type::Vec2,
            "vec3" => Type::Vec3,
            "vec4" => Type::Vec4,
            "mat4" => Type::Mat4,
            "sampler2D" => Type::Sampler2D,
            _ => return None,
        })
    }

    /// Number of scalar components. A matrix counts as 16; a sampler as 1.
    pub(crate) fn components(self) -> usize {
        match self {
            Type::Float | Type::Int | Type::Bool | Type::Sampler2D => 1,
            Type::Vec2 => 2,
            Type::Vec3 => 3,
            Type::Vec4 => 4,
            Type::Mat4 => 16,
        }
    }

    pub(crate) fn is_float_scalar(self) -> bool {
        matches!(self, Type::Float)
    }

    pub(crate) fn is_int_scalar(self) -> bool {
        matches!(self, Type::Int)
    }

    pub(crate) fn is_scalar(self) -> bool {
        matches!(self, Type::Float | Type::Int | Type::Bool)
    }

    pub(crate) fn is_vector(self) -> bool {
        matches!(self, Type::Vec2 | Type::Vec3 | Type::Vec4)
    }

    pub(crate) fn is_float_based(self) -> bool {
        matches!(
            self,
            Type::Float | Type::Vec2 | Type::Vec3 | Type::Vec4 | Type::Mat4
        )
    }

    pub(crate) fn default_value(self) -> Value {
        match self {
            Type::Float => Value::Float(0.0),
            Type::Int => Value::Int(0),
            Type::Bool => Value::Bool(false),
            Type::Vec2 => Value::Vec2([0.0; 2]),
            Type::Vec3 => Value::Vec3([0.0; 3]),
            Type::Vec4 => Value::Vec4([0.0; 4]),
            Type::Mat4 => Value::Mat4([0.0; 16]),
            Type::Sampler2D => Value::Sampler,
        }
    }

    pub(crate) fn code(self) -> u8 {
        match self {
            Type::Float => 0,
            Type::Int => 1,
            Type::Bool => 2,
            Type::Vec2 => 3,
            Type::Vec3 => 4,
            Type::Vec4 => 5,
            Type::Mat4 => 6,
            Type::Sampler2D => 7,
        }
    }
}

/// A runtime value. Samplers carry no data because the subset samples the
/// texture bound to unit 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Value {
    Float(f32),
    Int(i32),
    Bool(bool),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Mat4([f32; 16]),
    Sampler,
}

impl Value {
    pub(crate) fn ty(self) -> Type {
        match self {
            Value::Float(_) => Type::Float,
            Value::Int(_) => Type::Int,
            Value::Bool(_) => Type::Bool,
            Value::Vec2(_) => Type::Vec2,
            Value::Vec3(_) => Type::Vec3,
            Value::Vec4(_) => Type::Vec4,
            Value::Mat4(_) => Type::Mat4,
            Value::Sampler => Type::Sampler2D,
        }
    }

    /// Float components of scalar/vector values, zero padded to four. Matrix
    /// and sampler values are not component-addressable.
    pub(crate) fn components(self) -> [f32; 4] {
        match self {
            Value::Float(v) => [v, 0.0, 0.0, 0.0],
            Value::Vec2(v) => [v[0], v[1], 0.0, 0.0],
            Value::Vec3(v) => [v[0], v[1], v[2], 0.0],
            Value::Vec4(v) => v,
            _ => [0.0; 4],
        }
    }

    pub(crate) fn from_components(ty: Type, components: [f32; 4]) -> Value {
        match ty {
            Type::Float => Value::Float(components[0]),
            Type::Vec2 => Value::Vec2([components[0], components[1]]),
            Type::Vec3 => Value::Vec3([components[0], components[1], components[2]]),
            Type::Vec4 => Value::Vec4(components),
            _ => ty.default_value(),
        }
    }

    pub(crate) fn as_bool(self) -> bool {
        matches!(self, Value::Bool(true))
    }
}

/// Component selection for a swizzle. `components[k]` is the source index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Swizzle {
    pub(crate) components: [u8; 4],
    pub(crate) len: u8,
}

impl Swizzle {
    pub(crate) fn result_type(self, source: Type) -> Option<Type> {
        match self.len {
            1 => Some(Type::Float),
            2 => Some(Type::Vec2),
            3 => Some(Type::Vec3),
            4 => Some(Type::Vec4),
            0 => None,
            _ => {
                let _ = source;
                None
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

impl BinOp {
    pub(crate) fn is_comparison(self) -> bool {
        matches!(
            self,
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne
        )
    }
}

fn float_pair(op: BinOp, a: f32, b: f32) -> f32 {
    match op {
        BinOp::Add => a + b,
        BinOp::Sub => a - b,
        BinOp::Mul => a * b,
        BinOp::Div => a / b,
        _ => 0.0,
    }
}

fn int_pair(op: BinOp, a: i32, b: i32) -> i32 {
    match op {
        BinOp::Add => a.wrapping_add(b),
        BinOp::Sub => a.wrapping_sub(b),
        BinOp::Mul => a.wrapping_mul(b),
        // Documented deterministic rule: integer division by zero yields 0.
        BinOp::Div => {
            if b == 0 {
                0
            } else {
                a.wrapping_div(b)
            }
        }
        _ => 0,
    }
}

/// Multiply a column-major matrix by a vector using the same operation order
/// as the built-in pipeline, so identical inputs produce identical bits.
pub(crate) fn mat4_mul_vec4(matrix: &[f32; 16], value: [f32; 4]) -> [f32; 4] {
    let mut out = [0.0f32; 4];
    for row in 0..4 {
        out[row] = matrix[row] * value[0]
            + matrix[4 + row] * value[1]
            + matrix[8 + row] * value[2]
            + matrix[12 + row] * value[3];
    }
    out
}

/// Apply a constructor to already evaluated arguments. The compiler has
/// validated the argument types and component counts.
pub(crate) fn construct_value(ty: Type, arguments: &[Value]) -> Option<Value> {
    let scalar = arguments.first().copied();
    match ty {
        Type::Float => Some(Value::Float(match scalar? {
            Value::Float(v) => v,
            Value::Int(v) => v as f32,
            Value::Bool(v) => f32::from(v as u8),
            _ => return None,
        })),
        Type::Int => Some(Value::Int(match scalar? {
            Value::Float(v) => v as i32,
            Value::Int(v) => v,
            Value::Bool(v) => v as i32,
            _ => return None,
        })),
        Type::Bool => Some(Value::Bool(match scalar? {
            Value::Float(v) => v != 0.0,
            Value::Int(v) => v != 0,
            Value::Bool(v) => v,
            _ => return None,
        })),
        Type::Vec2 | Type::Vec3 | Type::Vec4 => {
            let wanted = ty.components();
            if arguments.len() == 1 {
                if let Value::Float(value) = arguments[0] {
                    return Some(Value::from_components(ty, [value; 4]));
                }
            }
            let mut components = [0.0f32; 4];
            let mut written = 0usize;
            for argument in arguments {
                if written >= wanted {
                    break;
                }
                match argument {
                    Value::Float(v) => {
                        components[written] = *v;
                        written += 1;
                    }
                    Value::Vec2(v) => {
                        for value in v {
                            if written < wanted {
                                components[written] = *value;
                                written += 1;
                            }
                        }
                    }
                    Value::Vec3(v) => {
                        for value in v {
                            if written < wanted {
                                components[written] = *value;
                                written += 1;
                            }
                        }
                    }
                    Value::Vec4(v) => {
                        for value in v {
                            if written < wanted {
                                components[written] = *value;
                                written += 1;
                            }
                        }
                    }
                    _ => return None,
                }
            }
            if written == wanted {
                Some(Value::from_components(ty, components))
            } else {
                None
            }
        }
        Type::Mat4 => {
            let mut matrix = [0.0f32; 16];
            if arguments.len() == 1 {
                match arguments[0] {
                    Value::Mat4(value) => return Some(Value::Mat4(value)),
                    Value::Float(v) => {
                        matrix[0] = v;
                        matrix[5] = v;
                        matrix[10] = v;
                        matrix[15] = v;
                        return Some(Value::Mat4(matrix));
                    }
                    Value::Int(v) => {
                        let v = v as f32;
                        matrix[0] = v;
                        matrix[5] = v;
                        matrix[10] = v;
                        matrix[15] = v;
                        return Some(Value::Mat4(matrix));
                    }
                    Value::Bool(v) => {
                        let v = f32::from(v as u8);
                        matrix[0] = v;
                        matrix[5] = v;
                        matrix[10] = v;
                        matrix[15] = v;
                        return Some(Value::Mat4(matrix));
                    }
                    _ => {}
                }
            }
            let mut written = 0usize;
            for argument in arguments {
                match argument {
                    Value::Float(v) => {
                        if written >= 16 {
                            return None;
                        }
                        matrix[written] = *v;
                        written += 1;
                    }
                    Value::Vec2(v) => {
                        for value in v {
                            if written >= 16 {
                                return None;
                            }
                            matrix[written] = *value;
                            written += 1;
                        }
                    }
                    Value::Vec3(v) => {
                        for value in v {
                            if written >= 16 {
                                return None;
                            }
                            matrix[written] = *value;
                            written += 1;
                        }
                    }
                    Value::Vec4(v) => {
                        for value in v {
                            if written >= 16 {
                                return None;
                            }
                            matrix[written] = *value;
                            written += 1;
                        }
                    }
                    Value::Mat4(v) => {
                        for value in v {
                            if written >= 16 {
                                return None;
                            }
                            matrix[written] = *value;
                            written += 1;
                        }
                    }
                    _ => return None,
                }
            }
            if written == 16 {
                Some(Value::Mat4(matrix))
            } else {
                None
            }
        }
        Type::Sampler2D => None,
    }
}

pub(crate) fn compare_scalar(op: BinOp, a: Value, b: Value) -> Option<bool> {
    match (a, b) {
        (Value::Float(a), Value::Float(b)) => Some(match op {
            BinOp::Lt => a < b,
            BinOp::Le => a <= b,
            BinOp::Gt => a > b,
            BinOp::Ge => a >= b,
            BinOp::Eq => a == b,
            BinOp::Ne => a != b,
            _ => return None,
        }),
        (Value::Int(a), Value::Int(b)) => Some(match op {
            BinOp::Lt => a < b,
            BinOp::Le => a <= b,
            BinOp::Gt => a > b,
            BinOp::Ge => a >= b,
            BinOp::Eq => a == b,
            BinOp::Ne => a != b,
            _ => return None,
        }),
        (Value::Bool(a), Value::Bool(b)) => match op {
            BinOp::Eq => Some(a == b),
            BinOp::Ne => Some(a != b),
            _ => None,
        },
        _ => None,
    }
}

/// Apply a binary operator to two already type-checked values.
pub(crate) fn eval_binary(op: BinOp, a: Value, b: Value) -> Value {
    if op.is_comparison() {
        return Value::Bool(compare_scalar(op, a, b).unwrap_or(false));
    }
    let ta = a.ty();
    let tb = b.ty();
    debug_assert_eq!(ta, tb);
    match (a, b) {
        (Value::Float(a), Value::Float(b)) => Value::Float(float_pair(op, a, b)),
        (Value::Int(a), Value::Int(b)) => Value::Int(int_pair(op, a, b)),
        (Value::Vec2(a), Value::Vec2(b)) => {
            Value::Vec2([float_pair(op, a[0], b[0]), float_pair(op, a[1], b[1])])
        }
        (Value::Vec3(a), Value::Vec3(b)) => Value::Vec3([
            float_pair(op, a[0], b[0]),
            float_pair(op, a[1], b[1]),
            float_pair(op, a[2], b[2]),
        ]),
        (Value::Vec4(a), Value::Vec4(b)) => Value::Vec4([
            float_pair(op, a[0], b[0]),
            float_pair(op, a[1], b[1]),
            float_pair(op, a[2], b[2]),
            float_pair(op, a[3], b[3]),
        ]),
        _ => a.ty().default_value(),
    }
}

pub(crate) fn eval_unary(op: UnOp, value: Value) -> Value {
    match (op, value) {
        (UnOp::Neg, Value::Float(v)) => Value::Float(-v),
        (UnOp::Neg, Value::Int(v)) => Value::Int(v.wrapping_neg()),
        (UnOp::Neg, Value::Vec2(v)) => Value::Vec2([-v[0], -v[1]]),
        (UnOp::Neg, Value::Vec3(v)) => Value::Vec3([-v[0], -v[1], -v[2]]),
        (UnOp::Neg, Value::Vec4(v)) => Value::Vec4([-v[0], -v[1], -v[2], -v[3]]),
        (UnOp::Neg, Value::Mat4(mut m)) => {
            for value in m.iter_mut() {
                *value = -*value;
            }
            Value::Mat4(m)
        }
        (UnOp::Not, Value::Bool(v)) => Value::Bool(!v),
        _ => value,
    }
}

/// Sample a texture at `(u, v)` for the given layer. The pipeline owns the
/// texture binding; the interpreter only needs the sampler name for checking.
pub(crate) fn sample_texture(
    texture: &crate::object::Texture,
    coord: [f32; 2],
    layer: u32,
    counters: &mut Counters,
) -> Result<[f32; 4], Error> {
    crate::texture::sample(texture, coord[0], coord[1], layer, counters)
}
