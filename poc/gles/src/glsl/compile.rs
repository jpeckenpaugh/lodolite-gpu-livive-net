//! Type checking and lowering to the small execution IR.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::ast::{Declarator, Expr, ExprKind, Span, Stmt, TranslationUnit};
use super::error::GlslError;
use super::ir::{IrExpr, IrStmt, StageIr};
use super::types::{
    construct_value, eval_binary, eval_unary, BinOp, ShaderStage, Swizzle, Type, UnOp, Value,
};

/// Maximum number of interpolated varyings between the two stages. The
/// pipeline carries two `vec4` varying slots.
pub(crate) const MAX_VARYINGS: usize = 2;

#[derive(Clone)]
struct LocalInfo {
    name: String,
    ty: Type,
    known: Option<Value>,
    is_const: bool,
}

struct Compiler<'a> {
    stage: ShaderStage,
    unit: &'a TranslationUnit,
    locals: Vec<LocalInfo>,
    body: Vec<IrStmt>,
    position_assigned: bool,
    output_assigned: bool,
    has_sampler: bool,
    fragment_output: Option<(String, Type)>,
}

pub(crate) fn compile_stage(
    unit: &TranslationUnit,
    stage: ShaderStage,
) -> Result<StageIr, GlslError> {
    Compiler {
        stage,
        unit,
        locals: Vec::new(),
        body: Vec::new(),
        position_assigned: false,
        output_assigned: false,
        has_sampler: false,
        fragment_output: None,
    }
    .compile()
}

fn attribute_location(name: &str, ty: Type) -> Option<u8> {
    let location = match name {
        "a_pos" => 0,
        "a_uv" => 1,
        "a_offset" => 2,
        "a_color" => 3,
        _ => return None,
    };
    let valid = match name {
        "a_pos" => matches!(ty, Type::Vec2 | Type::Vec3 | Type::Vec4),
        "a_uv" => ty == Type::Vec2,
        "a_offset" => matches!(ty, Type::Vec2 | Type::Vec3),
        "a_color" => matches!(ty, Type::Vec3 | Type::Vec4),
        _ => false,
    };
    if valid {
        Some(location)
    } else {
        None
    }
}

impl<'a> Compiler<'a> {
    fn error(&self, span: Span, message: impl Into<String>) -> GlslError {
        GlslError::new(self.stage, span.line, span.column, message)
    }

    fn compile(mut self) -> Result<StageIr, GlslError> {
        let mut interface_inputs = Vec::new();
        let mut interface_outputs = Vec::new();
        let mut seen: Vec<String> = Vec::new();

        // Interface inputs: vertex attributes or fragment varyings.
        for decl in &self.unit.inputs {
            if seen.contains(&decl.name) {
                return Err(self.error(decl.span, "duplicate declaration"));
            }
            if self.stage == ShaderStage::Vertex {
                if attribute_location(&decl.name, decl.ty).is_none() {
                    return Err(self.error(
                        decl.span,
                        "unsupported vertex attribute; expected a_pos, a_uv, a_offset or a_color with a compatible type",
                    ));
                }
            } else if !matches!(decl.ty, Type::Float | Type::Vec2 | Type::Vec3 | Type::Vec4) {
                return Err(self.error(
                    decl.span,
                    "fragment varyings must be float, vec2, vec3 or vec4",
                ));
            }
            seen.push(decl.name.clone());
            interface_inputs.push(decl.clone());
        }

        // Interface outputs: vertex varyings or the single fragment colour.
        for decl in &self.unit.outputs {
            if seen.contains(&decl.name) {
                return Err(self.error(decl.span, "duplicate declaration"));
            }
            if self.stage == ShaderStage::Vertex {
                if !matches!(decl.ty, Type::Float | Type::Vec2 | Type::Vec3 | Type::Vec4) {
                    return Err(self.error(
                        decl.span,
                        "vertex varyings must be float, vec2, vec3 or vec4",
                    ));
                }
                if interface_outputs.len() >= MAX_VARYINGS {
                    return Err(self.error(decl.span, "at most two vertex varyings are supported"));
                }
            } else {
                if decl.ty != Type::Vec4 {
                    return Err(self.error(
                        decl.span,
                        "the fragment colour output must be a single vec4",
                    ));
                }
                if self.fragment_output.is_some() {
                    return Err(
                        self.error(decl.span, "only one fragment colour output is supported")
                    );
                }
                self.fragment_output = Some((decl.name.clone(), decl.ty));
            }
            seen.push(decl.name.clone());
            interface_outputs.push(decl.clone());
        }

        if self.stage == ShaderStage::Fragment && self.fragment_output.is_none() {
            let span = self.unit.main_span.unwrap_or(Span { line: 1, column: 1 });
            return Err(self.error(span, "fragment shader needs one `out vec4` declaration"));
        }

        // Uniforms.
        for decl in &self.unit.uniforms {
            if seen.contains(&decl.name) {
                return Err(self.error(decl.span, "duplicate declaration"));
            }
            if decl.ty == Type::Sampler2D {
                self.has_sampler = true;
            }
            seen.push(decl.name.clone());
        }

        // Global constants are evaluated at compile time and stored into local
        // slots at the start of `main`.
        let mut prelude = Vec::new();
        for constant in &self.unit.consts {
            if seen.contains(&constant.name) {
                return Err(self.error(constant.span, "duplicate declaration"));
            }
            if constant.ty == Type::Sampler2D {
                return Err(self.error(constant.span, "sampler constants are not supported"));
            }
            let (ty, expr) = self.expression(&constant.init)?;
            if ty != constant.ty {
                return Err(self.error(
                    constant.init.span,
                    "constant initializer type does not match its declaration",
                ));
            }
            let value = self.const_eval(&expr, constant.span)?;
            let index = self.locals.len();
            prelude.push(IrStmt::StoreLocal(index as u16, IrExpr::Const(value)));
            self.locals.push(LocalInfo {
                name: constant.name.clone(),
                ty: constant.ty,
                known: Some(value),
                is_const: true,
            });
            seen.push(constant.name.clone());
        }

        for statement in &self.unit.main {
            self.statement(statement)?;
        }

        if self.stage == ShaderStage::Vertex && !self.position_assigned {
            let span = self.unit.main_span.unwrap_or(Span { line: 1, column: 1 });
            return Err(self.error(span, "vertex shader never assigns `gl_Position`"));
        }
        if self.stage == ShaderStage::Fragment && !self.output_assigned {
            let span = self.unit.main_span.unwrap_or(Span { line: 1, column: 1 });
            return Err(self.error(span, "fragment shader never assigns its colour output"));
        }

        let mut body = prelude;
        body.extend(self.body);

        Ok(StageIr {
            uniforms: self.unit.uniforms.clone(),
            inputs: interface_inputs,
            outputs: interface_outputs,
            local_types: self.locals.iter().map(|local| local.ty).collect(),
            body,
            has_sampler: self.has_sampler,
        })
    }

    fn find_local(&self, name: &str) -> Option<usize> {
        self.locals.iter().rposition(|local| local.name == name)
    }

    fn uniform_index(&self, name: &str) -> Option<usize> {
        self.unit
            .uniforms
            .iter()
            .position(|uniform| uniform.name == name)
    }

    fn input_index(&self, name: &str) -> Option<usize> {
        self.unit.inputs.iter().position(|input| input.name == name)
    }

    fn output_index(&self, name: &str) -> Option<usize> {
        self.unit
            .outputs
            .iter()
            .position(|output| output.name == name)
    }

    fn statement(&mut self, statement: &Stmt) -> Result<(), GlslError> {
        match statement {
            Stmt::Block(statements) => {
                for statement in statements {
                    self.statement(statement)?;
                }
                Ok(())
            }
            Stmt::Decl {
                ty,
                is_const,
                declarators,
                span,
            } => {
                let _ = span;
                for decl in declarators {
                    self.declaration(*ty, *is_const, decl)?;
                }
                Ok(())
            }
            Stmt::Assign { name, value, span } => self.assignment(name, value, *span),
            Stmt::If {
                condition,
                then_branch,
                else_branch,
                span,
            } => {
                let (ty, condition) = self.expression(condition)?;
                if ty != Type::Bool {
                    return Err(self.error(*span, "if condition must be bool"));
                }
                let mut then_ir = Vec::new();
                core::mem::swap(&mut self.body, &mut then_ir);
                for statement in then_branch {
                    self.statement(statement)?;
                }
                let then_body = core::mem::take(&mut self.body);
                for statement in else_branch {
                    self.statement(statement)?;
                }
                let else_body = core::mem::take(&mut self.body);
                self.body = then_ir;
                self.body.push(IrStmt::If(condition, then_body, else_body));
                Ok(())
            }
            Stmt::Return { value, span } => {
                if value.is_some() {
                    return Err(self.error(*span, "`main` must return without a value"));
                }
                self.body.push(IrStmt::Return);
                Ok(())
            }
            Stmt::Discard { span } => {
                if self.stage == ShaderStage::Vertex {
                    return Err(self.error(*span, "`discard` is only allowed in fragment shaders"));
                }
                self.body.push(IrStmt::Discard);
                Ok(())
            }
        }
    }

    fn declaration(
        &mut self,
        ty: Type,
        is_const: bool,
        decl: &Declarator,
    ) -> Result<(), GlslError> {
        if self.find_local(&decl.name).is_some() {
            return Err(self.error(decl.span, "duplicate local declaration"));
        }
        if self.uniform_index(&decl.name).is_some()
            || self.input_index(&decl.name).is_some()
            || self.output_index(&decl.name).is_some()
        {
            return Err(self.error(decl.span, "name shadows an interface variable or uniform"));
        }
        if ty == Type::Sampler2D {
            return Err(self.error(decl.span, "sampler locals are not supported"));
        }
        let mut known = None;
        let mut initializer = None;
        if is_const {
            let Some(init) = &decl.init else {
                return Err(self.error(decl.span, "const declarations require an initializer"));
            };
            let (init_ty, expr) = self.expression(init)?;
            if init_ty != ty {
                return Err(self.error(init.span, "const initializer type does not match"));
            }
            let value = self.const_eval(&expr, init.span)?;
            known = Some(value);
            initializer = Some(IrExpr::Const(value));
        } else if let Some(init) = &decl.init {
            let (init_ty, expr) = self.expression(init)?;
            if init_ty != ty {
                return Err(self.error(init.span, "initializer type does not match declaration"));
            }
            initializer = Some(expr);
        }
        let index = self.locals.len() as u16;
        self.locals.push(LocalInfo {
            name: decl.name.clone(),
            ty,
            known,
            is_const,
        });
        if let Some(expr) = initializer {
            self.body.push(IrStmt::StoreLocal(index, expr));
        }
        Ok(())
    }

    fn assignment(&mut self, name: &str, value: &Expr, span: Span) -> Result<(), GlslError> {
        let (value_ty, expr) = self.expression(value)?;
        if self.stage == ShaderStage::Vertex {
            if name == "gl_Position" {
                if value_ty != Type::Vec4 {
                    return Err(self.error(span, "`gl_Position` requires a vec4"));
                }
                self.position_assigned = true;
                self.body.push(IrStmt::StorePosition(expr));
                return Ok(());
            }
            if let Some(index) = self.output_index(name) {
                let output = &self.unit.outputs[index];
                if value_ty != output.ty {
                    return Err(self.error(span, "varying assignment type mismatch"));
                }
                self.body.push(IrStmt::StoreVarying(index as u8, expr));
                return Ok(());
            }
        } else if self.fragment_output_name() == Some(name) {
            if value_ty != Type::Vec4 {
                return Err(self.error(span, "fragment colour output requires a vec4"));
            }
            self.output_assigned = true;
            self.body.push(IrStmt::StoreOutput(expr));
            return Ok(());
        }
        if let Some(index) = self.find_local(name) {
            let local = self.locals[index].clone();
            if local.is_const {
                return Err(self.error(span, "cannot assign to a const variable"));
            }
            if value_ty != local.ty {
                return Err(self.error(span, "assignment type does not match declaration"));
            }
            self.body.push(IrStmt::StoreLocal(index as u16, expr));
            return Ok(());
        }
        Err(self.error(span, "assignment to an unknown or read-only variable"))
    }

    fn fragment_output_name(&self) -> Option<&str> {
        self.fragment_output.as_ref().map(|(name, _)| name.as_str())
    }

    fn expression(&mut self, expr: &Expr) -> Result<(Type, IrExpr), GlslError> {
        match &expr.kind {
            ExprKind::Float(value) => Ok((Type::Float, IrExpr::Const(Value::Float(*value)))),
            ExprKind::Int(value) => Ok((Type::Int, IrExpr::Const(Value::Int(*value)))),
            ExprKind::Bool(value) => Ok((Type::Bool, IrExpr::Const(Value::Bool(*value)))),
            ExprKind::Ident(name) => self.identifier(name, expr.span),
            ExprKind::Unary(op, operand) => {
                let (ty, operand) = self.expression(operand)?;
                let result = match op {
                    UnOp::Neg => {
                        if !ty.is_float_based() || ty == Type::Mat4 || ty == Type::Sampler2D {
                            return Err(self.error(
                                expr.span,
                                "unary `-` requires a numeric scalar or vector",
                            ));
                        }
                        ty
                    }
                    UnOp::Not => {
                        if ty != Type::Bool {
                            return Err(self.error(expr.span, "unary `!` requires bool"));
                        }
                        Type::Bool
                    }
                };
                Ok((result, IrExpr::Unary(*op, Box::new(operand))))
            }
            ExprKind::Binary(op, left, right) => {
                let (left_ty, left) = self.expression(left)?;
                let (right_ty, right) = self.expression(right)?;
                self.binary(*op, left_ty, left, right_ty, right, expr.span)
            }
            ExprKind::Swizzle(inner, swizzle) => {
                let (source_ty, inner) = self.expression(inner)?;
                let result = self.swizzle_type(source_ty, *swizzle, expr.span)?;
                Ok((result, IrExpr::Swizzle(Box::new(inner), *swizzle)))
            }
            ExprKind::Construct(ty, arguments) => {
                let mut compiled = Vec::with_capacity(arguments.len());
                for argument in arguments {
                    compiled.push(self.expression(argument)?);
                }
                self.constructor(*ty, &compiled, expr.span)?;
                Ok((
                    *ty,
                    IrExpr::Construct(*ty, compiled.into_iter().map(|(_, expr)| expr).collect()),
                ))
            }
            ExprKind::Texture(sampler, coord) => {
                if self.stage == ShaderStage::Vertex {
                    return Err(
                        self.error(expr.span, "texture() is only supported in fragment shaders")
                    );
                }
                let (sampler_ty, sampler_expr) = self.expression(sampler)?;
                if sampler_ty != Type::Sampler2D {
                    return Err(self.error(expr.span, "texture() needs a sampler2D"));
                }
                let IrExpr::Uniform(sampler_index) = sampler_expr else {
                    return Err(
                        self.error(expr.span, "texture() sampler must be a uniform sampler2D")
                    );
                };
                let (coord_ty, coord) = self.expression(coord)?;
                if coord_ty != Type::Vec2 {
                    return Err(self.error(expr.span, "texture() coordinate must be vec2"));
                }
                Ok((
                    Type::Vec4,
                    IrExpr::Sample {
                        sampler: sampler_index,
                        coord: Box::new(coord),
                    },
                ))
            }
        }
    }

    fn identifier(&self, name: &str, span: Span) -> Result<(Type, IrExpr), GlslError> {
        if self.find_local(name).is_some() {
            let index = self.find_local(name).unwrap();
            let ty = self.locals[index].ty;
            return Ok((ty, IrExpr::Local(index as u16)));
        }
        if let Some(index) = self.uniform_index(name) {
            let ty = self.unit.uniforms[index].ty;
            return Ok((ty, IrExpr::Uniform(index as u16)));
        }
        if let Some(index) = self.input_index(name) {
            let ty = self.unit.inputs[index].ty;
            if self.stage == ShaderStage::Vertex {
                let location = attribute_location(name, ty).unwrap_or(0);
                return Ok((ty, IrExpr::Attribute(location, ty)));
            }
            return Ok((ty, IrExpr::Varying(index as u8, ty)));
        }
        if name == "gl_Position" {
            return Err(self.error(span, "`gl_Position` is write-only in the vertex shader"));
        }
        Err(self.error(span, "unknown identifier"))
    }

    fn swizzle_type(&self, source: Type, swizzle: Swizzle, span: Span) -> Result<Type, GlslError> {
        if !source.is_vector() {
            return Err(self.error(span, "swizzles require a vector value"));
        }
        let available = source.components();
        for index in 0..swizzle.len as usize {
            if swizzle.components[index] as usize >= available {
                return Err(self.error(span, "swizzle component is out of range"));
            }
        }
        swizzle
            .result_type(source)
            .ok_or_else(|| self.error(span, "invalid swizzle"))
    }

    #[allow(clippy::too_many_arguments)]
    fn binary(
        &self,
        op: BinOp,
        left_ty: Type,
        left: IrExpr,
        right_ty: Type,
        right: IrExpr,
        span: Span,
    ) -> Result<(Type, IrExpr), GlslError> {
        if op.is_comparison() {
            let valid = left_ty == right_ty
                && (left_ty.is_float_scalar()
                    || left_ty.is_int_scalar()
                    || (left_ty == Type::Bool && matches!(op, BinOp::Eq | BinOp::Ne)));
            if !valid {
                return Err(self.error(span, "comparison operands have incompatible types"));
            }
            return Ok((
                Type::Bool,
                IrExpr::Binary(op, Box::new(left), Box::new(right)),
            ));
        }

        if left_ty == Type::Mat4 && right_ty == Type::Vec4 && op == BinOp::Mul {
            return Ok((
                Type::Vec4,
                IrExpr::MatMulVec(Box::new(left), Box::new(right)),
            ));
        }

        if left_ty == right_ty && left_ty.is_vector() {
            return Ok((left_ty, IrExpr::Binary(op, Box::new(left), Box::new(right))));
        }
        if left_ty == right_ty && left_ty.is_float_scalar() {
            return Ok((left_ty, IrExpr::Binary(op, Box::new(left), Box::new(right))));
        }
        if left_ty == right_ty && left_ty.is_int_scalar() {
            return Ok((left_ty, IrExpr::Binary(op, Box::new(left), Box::new(right))));
        }

        // float scalar combined with a float vector, broadcast explicitly so
        // the IR has no hidden promotion rules.
        if left_ty == Type::Float && right_ty.is_vector() {
            let lowered = broadcast(left, right, op, right_ty, true);
            return Ok((right_ty, lowered));
        }
        if left_ty.is_vector() && right_ty == Type::Float {
            let lowered = broadcast(right, left, op, left_ty, false);
            return Ok((left_ty, lowered));
        }

        Err(self.error(span, "unsupported operand types for this operator"))
    }

    fn constructor(
        &self,
        ty: Type,
        arguments: &[(Type, IrExpr)],
        span: Span,
    ) -> Result<(), GlslError> {
        if ty == Type::Sampler2D {
            return Err(self.error(span, "sampler types cannot be constructed"));
        }
        if arguments.is_empty() {
            return Err(self.error(span, "constructors require at least one argument"));
        }
        match ty {
            Type::Float | Type::Int | Type::Bool => {
                if arguments.len() != 1 {
                    return Err(self.error(span, "scalar constructors take exactly one argument"));
                }
                let source = arguments[0].0;
                let valid = match ty {
                    Type::Float => {
                        matches!(source, Type::Float | Type::Int | Type::Bool)
                    }
                    Type::Int => matches!(source, Type::Float | Type::Int | Type::Bool),
                    _ => true,
                };
                if !valid {
                    return Err(self.error(span, "cannot convert this argument type"));
                }
                Ok(())
            }
            Type::Vec2 | Type::Vec3 | Type::Vec4 => {
                let wanted = ty.components();
                if arguments.len() == 1 && arguments[0].0 == Type::Float {
                    return Ok(());
                }
                let mut total = 0usize;
                for (argument_ty, _) in arguments {
                    if *argument_ty == Type::Mat4 || *argument_ty == Type::Sampler2D {
                        return Err(
                            self.error(span, "vector constructors accept scalars and vectors only")
                        );
                    }
                    if *argument_ty != Type::Float && !argument_ty.is_vector() {
                        return Err(self.error(span, "vector constructor components must be float"));
                    }
                    total += argument_ty.components();
                }
                if total != wanted {
                    return Err(self.error(
                        span,
                        "vector constructor argument count does not match the target type",
                    ));
                }
                Ok(())
            }
            Type::Mat4 => {
                if arguments.len() == 1 && arguments[0].0.is_scalar() {
                    return Ok(());
                }
                let mut total = 0usize;
                for (argument_ty, _) in arguments {
                    if *argument_ty == Type::Sampler2D {
                        return Err(self.error(span, "cannot build a matrix from a sampler"));
                    }
                    total += argument_ty.components();
                }
                if total != 16 {
                    return Err(self.error(span, "mat4 needs 16 scalar components"));
                }
                Ok(())
            }
            Type::Sampler2D => unreachable!(),
        }
    }

    fn const_eval(&self, expr: &IrExpr, span: Span) -> Result<Value, GlslError> {
        let known: Vec<Option<Value>> = self.locals.iter().map(|local| local.known).collect();
        const_eval(expr, &known)
            .ok_or_else(|| self.error(span, "initializer must be a constant expression"))
    }
}

/// Lower `scalar op vector` (or the reverse) into per-component binary
/// operations joined by an explicit vector constructor.
fn broadcast(
    scalar: IrExpr,
    vector: IrExpr,
    op: BinOp,
    vector_ty: Type,
    scalar_on_left: bool,
) -> IrExpr {
    let mut components = Vec::with_capacity(vector_ty.components());
    for component in 0..vector_ty.components() as u8 {
        let swizzle = Swizzle {
            components: [component, 0, 0, 0],
            len: 1,
        };
        let selected = IrExpr::Swizzle(Box::new(vector.clone()), swizzle);
        let (left, right) = if scalar_on_left {
            (scalar.clone(), selected)
        } else {
            (selected, scalar.clone())
        };
        components.push(IrExpr::Binary(op, Box::new(left), Box::new(right)));
    }
    IrExpr::Construct(vector_ty, components)
}

/// Constant-fold a lowered expression. Only expressions that do not depend on
/// attributes, varyings, uniforms or texture data can succeed.
fn const_eval(expr: &IrExpr, known: &[Option<Value>]) -> Option<Value> {
    match expr {
        IrExpr::Const(value) => Some(*value),
        IrExpr::Local(index) => known.get(*index as usize).copied().flatten(),
        IrExpr::Unary(op, operand) => Some(eval_unary(*op, const_eval(operand, known)?)),
        IrExpr::Binary(op, left, right) => Some(eval_binary(
            *op,
            const_eval(left, known)?,
            const_eval(right, known)?,
        )),
        IrExpr::MatMulVec(matrix, vector) => {
            let Value::Mat4(matrix) = const_eval(matrix, known)? else {
                return None;
            };
            let Value::Vec4(vector) = const_eval(vector, known)? else {
                return None;
            };
            Some(Value::Vec4(crate::glsl::types::mat4_mul_vec4(
                &matrix, vector,
            )))
        }
        IrExpr::Swizzle(inner, swizzle) => {
            let value = const_eval(inner, known)?;
            let components = value.components();
            let mut out = [0.0f32; 4];
            for index in 0..swizzle.len as usize {
                out[index] = components[swizzle.components[index] as usize];
            }
            Some(Value::from_components(
                swizzle.result_type(value.ty())?,
                out,
            ))
        }
        IrExpr::Construct(ty, arguments) => {
            let mut values = Vec::with_capacity(arguments.len());
            for argument in arguments {
                values.push(const_eval(argument, known)?);
            }
            construct_value(*ty, &values)
        }
        IrExpr::Attribute(..)
        | IrExpr::Varying(..)
        | IrExpr::Uniform(_)
        | IrExpr::Sample { .. } => None,
    }
}
