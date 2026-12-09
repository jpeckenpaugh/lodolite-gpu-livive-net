//! Recursive-descent parser for the GLSL subset.
//!
//! The grammar is documented in `docs/gles-glsl.md`. Parsing only builds
//! syntax; type rules and stage rules live in `compile.rs`.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::ast::{ConstDecl, Declarator, Expr, ExprKind, GlobalDecl, Span, Stmt, TranslationUnit};
use super::error::GlslError;
use super::lexer::{Lexer, Token, TokenKind};
use super::types::{BinOp, ShaderStage, Swizzle, Type, UnOp};

pub(crate) fn parse(source: &str, stage: ShaderStage) -> Result<TranslationUnit, GlslError> {
    let tokens = Lexer::new(source, stage).tokenize()?;
    Parser {
        tokens,
        index: 0,
        stage,
    }
    .translation_unit()
}

struct Parser {
    tokens: Vec<Token>,
    index: usize,
    stage: ShaderStage,
}

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.index.min(self.tokens.len() - 1)]
    }

    fn peek_kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    fn advance(&mut self) -> Token {
        let token = self.peek().clone();
        if self.index + 1 < self.tokens.len() {
            self.index += 1;
        }
        token
    }

    fn span(&self) -> Span {
        Span {
            line: self.peek().line,
            column: self.peek().column,
        }
    }

    fn error(&self, message: &str) -> GlslError {
        let token = self.peek();
        GlslError::new(self.stage, token.line, token.column, message)
    }

    fn error_at(&self, span: Span, message: &str) -> GlslError {
        GlslError::new(self.stage, span.line, span.column, message)
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if core::mem::discriminant(self.peek_kind()) == core::mem::discriminant(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind, message: &str) -> Result<Token, GlslError> {
        if core::mem::discriminant(self.peek_kind()) == core::mem::discriminant(kind) {
            Ok(self.advance())
        } else {
            Err(self.error(message))
        }
    }

    fn expect_ident(&mut self, message: &str) -> Result<(String, Span), GlslError> {
        let span = self.span();
        match self.peek_kind() {
            TokenKind::Ident(name) => {
                let name = name.clone();
                self.advance();
                Ok((name, span))
            }
            _ => Err(self.error(message)),
        }
    }

    fn translation_unit(&mut self) -> Result<TranslationUnit, GlslError> {
        let mut unit = TranslationUnit::default();
        if matches!(self.peek_kind(), TokenKind::Version) {
            self.advance();
        }
        loop {
            if matches!(self.peek_kind(), TokenKind::Eof) {
                break;
            }
            if matches!(self.peek_kind(), TokenKind::Ident(name) if name == "precision") {
                self.advance();
                self.precision_statement()?;
                continue;
            }
            if matches!(self.peek_kind(), TokenKind::Ident(name) if name == "uniform") {
                self.advance();
                let ty = self.type_specifier()?;
                loop {
                    let (name, span) = self.expect_ident("expected a uniform name")?;
                    if self.eat(&TokenKind::Assign) {
                        return Err(self.error("uniform initializers are not supported"));
                    }
                    unit.uniforms.push(GlobalDecl { ty, name, span });
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::Semi, "expected `;` after uniform declaration")?;
                continue;
            }
            if matches!(self.peek_kind(), TokenKind::Ident(name) if name == "const") {
                self.advance();
                let ty = self.type_specifier()?;
                loop {
                    let (name, span) = self.expect_ident("expected a constant name")?;
                    self.expect(
                        &TokenKind::Assign,
                        "global constants require an initializer",
                    )?;
                    let init = self.expression()?;
                    unit.consts.push(ConstDecl {
                        ty,
                        name,
                        init,
                        span,
                    });
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::Semi, "expected `;` after constant declaration")?;
                continue;
            }
            if matches!(self.peek_kind(), TokenKind::Ident(name) if name == "in" || name == "out") {
                let is_in = matches!(self.peek_kind(), TokenKind::Ident(name) if name == "in");
                self.advance();
                let ty = self.type_specifier()?;
                loop {
                    let (name, span) = self.expect_ident("expected an interface variable name")?;
                    if self.eat(&TokenKind::Assign) {
                        return Err(self.error("interface variables cannot have initializers"));
                    }
                    let decl = GlobalDecl { ty, name, span };
                    if is_in {
                        unit.inputs.push(decl);
                    } else {
                        unit.outputs.push(decl);
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::Semi, "expected `;` after interface declaration")?;
                continue;
            }
            if matches!(self.peek_kind(), TokenKind::Ident(name) if name == "void") {
                self.advance();
                let (name, span) = self.expect_ident("expected `main`")?;
                if name != "main" {
                    return Err(self.error_at(span, "only the function `void main()` is supported"));
                }
                if unit.main_span.is_some() {
                    return Err(self.error_at(span, "duplicate `main` definition"));
                }
                self.expect(&TokenKind::LParen, "expected `(` after `main`")?;
                self.expect(&TokenKind::RParen, "`main` takes no parameters")?;
                unit.main_span = Some(span);
                unit.main = self.block()?;
                continue;
            }
            return Err(self.error(
                "unsupported top-level declaration; only precision, in/out, uniform, const and `void main()` are supported",
            ));
        }
        if unit.main_span.is_none() {
            let span = Span {
                line: self.peek().line,
                column: self.peek().column,
            };
            return Err(self.error_at(span, "missing `void main()`"));
        }
        Ok(unit)
    }

    fn precision_statement(&mut self) -> Result<(), GlslError> {
        if !matches!(
            self.peek_kind(),
            TokenKind::Ident(name) if name == "highp" || name == "mediump" || name == "lowp"
        ) {
            return Err(self.error("expected a precision qualifier"));
        }
        self.advance();
        let (name, span) = self.expect_ident("expected a precision type")?;
        if Type::from_name(&name).is_none() {
            return Err(self.error_at(span, "unknown precision type"));
        }
        self.expect(&TokenKind::Semi, "expected `;` after precision statement")
            .map(|_| ())
    }

    fn type_specifier(&mut self) -> Result<Type, GlslError> {
        let (name, span) = self.expect_ident("expected a type name")?;
        Type::from_name(&name).ok_or_else(|| {
            self.error_at(
                span,
                "unsupported type; expected float, int, bool, vec2, vec3, vec4, mat4 or sampler2D",
            )
        })
    }

    fn block(&mut self) -> Result<Vec<Stmt>, GlslError> {
        self.expect(&TokenKind::LBrace, "expected `{`")?;
        let mut statements = Vec::new();
        loop {
            if self.eat(&TokenKind::RBrace) {
                break;
            }
            if matches!(self.peek_kind(), TokenKind::Eof) {
                return Err(self.error("unterminated block"));
            }
            statements.push(self.statement()?);
        }
        Ok(statements)
    }

    fn statement(&mut self) -> Result<Stmt, GlslError> {
        let span = self.span();
        if matches!(self.peek_kind(), TokenKind::LBrace) {
            return Ok(Stmt::Block(self.block()?));
        }
        if matches!(self.peek_kind(), TokenKind::Ident(name) if name == "if") {
            self.advance();
            self.expect(&TokenKind::LParen, "expected `(` after `if`")?;
            let condition = self.expression()?;
            self.expect(&TokenKind::RParen, "expected `)` after the if condition")?;
            let then_branch = self.branch()?;
            let else_branch = if matches!(self.peek_kind(), TokenKind::Ident(name) if name == "else")
            {
                self.advance();
                self.branch()?
            } else {
                Vec::new()
            };
            return Ok(Stmt::If {
                condition,
                then_branch,
                else_branch,
                span,
            });
        }
        if matches!(self.peek_kind(), TokenKind::Ident(name) if name == "return") {
            self.advance();
            let value = if matches!(self.peek_kind(), TokenKind::Semi) {
                None
            } else {
                Some(self.expression()?)
            };
            self.expect(&TokenKind::Semi, "expected `;` after return")?;
            return Ok(Stmt::Return { value, span });
        }
        if matches!(self.peek_kind(), TokenKind::Ident(name) if name == "discard") {
            self.advance();
            self.expect(&TokenKind::Semi, "expected `;` after `discard`")?;
            return Ok(Stmt::Discard { span });
        }
        if matches!(self.peek_kind(), TokenKind::Ident(name) if name == "const") {
            self.advance();
            let ty = self.type_specifier()?;
            let declarators = self.declarators()?;
            self.expect(&TokenKind::Semi, "expected `;` after declaration")?;
            return Ok(Stmt::Decl {
                ty,
                is_const: true,
                declarators,
                span,
            });
        }
        if let TokenKind::Ident(name) = self.peek_kind() {
            if Type::from_name(name).is_some() {
                let ty = self.type_specifier()?;
                let declarators = self.declarators()?;
                self.expect(&TokenKind::Semi, "expected `;` after declaration")?;
                return Ok(Stmt::Decl {
                    ty,
                    is_const: false,
                    declarators,
                    span,
                });
            }
            let name = name.clone();
            let next = self
                .tokens
                .get(self.index + 1)
                .map(|token| token.kind.clone());
            if matches!(next, Some(TokenKind::Assign)) {
                self.advance();
                self.advance();
                let value = self.expression()?;
                self.expect(&TokenKind::Semi, "expected `;` after assignment")?;
                return Ok(Stmt::Assign { name, value, span });
            }
        }
        Err(self.error(
            "unsupported statement; expected a declaration, assignment, if, return or discard",
        ))
    }

    fn declarators(&mut self) -> Result<Vec<Declarator>, GlslError> {
        let mut declarators = Vec::new();
        loop {
            let (name, span) = self.expect_ident("expected a variable name")?;
            let init = if self.eat(&TokenKind::Assign) {
                Some(self.expression()?)
            } else {
                None
            };
            declarators.push(Declarator { name, init, span });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        Ok(declarators)
    }

    fn branch(&mut self) -> Result<Vec<Stmt>, GlslError> {
        if matches!(self.peek_kind(), TokenKind::LBrace) {
            self.block()
        } else {
            Ok(alloc::vec![self.statement()?])
        }
    }

    fn expression(&mut self) -> Result<Expr, GlslError> {
        self.comparison()
    }

    fn comparison(&mut self) -> Result<Expr, GlslError> {
        let mut left = self.additive()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Lt => BinOp::Lt,
                TokenKind::Le => BinOp::Le,
                TokenKind::Gt => BinOp::Gt,
                TokenKind::Ge => BinOp::Ge,
                TokenKind::EqEq => BinOp::Eq,
                TokenKind::NotEq => BinOp::Ne,
                _ => break,
            };
            let span = self.span();
            self.advance();
            let right = self.additive()?;
            left = Expr {
                span,
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
            };
        }
        Ok(left)
    }

    fn additive(&mut self) -> Result<Expr, GlslError> {
        let mut left = self.multiplicative()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            let span = self.span();
            self.advance();
            let right = self.multiplicative()?;
            left = Expr {
                span,
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
            };
        }
        Ok(left)
    }

    fn multiplicative(&mut self) -> Result<Expr, GlslError> {
        let mut left = self.unary()?;
        loop {
            let op = match self.peek_kind() {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                _ => break,
            };
            let span = self.span();
            self.advance();
            let right = self.unary()?;
            left = Expr {
                span,
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
            };
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, GlslError> {
        let span = self.span();
        let op = match self.peek_kind() {
            TokenKind::Minus => Some(UnOp::Neg),
            TokenKind::Plus => None,
            TokenKind::Not => Some(UnOp::Not),
            _ => return self.postfix(),
        };
        self.advance();
        let operand = self.unary()?;
        match op {
            Some(op) => Ok(Expr {
                span,
                kind: ExprKind::Unary(op, Box::new(operand)),
            }),
            // Unary plus is accepted and is a no-op.
            None => Ok(operand),
        }
    }

    fn postfix(&mut self) -> Result<Expr, GlslError> {
        let mut expr = self.primary()?;
        while self.eat(&TokenKind::Dot) {
            let span = self.span();
            let (name, name_span) = self.expect_ident("expected a swizzle after `.`")?;
            let swizzle = parse_swizzle(&name)
                .ok_or_else(|| self.error_at(name_span, "invalid swizzle selector"))?;
            expr = Expr {
                span,
                kind: ExprKind::Swizzle(Box::new(expr), swizzle),
            };
        }
        Ok(expr)
    }

    fn primary(&mut self) -> Result<Expr, GlslError> {
        let span = self.span();
        match self.peek_kind().clone() {
            TokenKind::Float(value) => {
                self.advance();
                Ok(Expr {
                    span,
                    kind: ExprKind::Float(value),
                })
            }
            TokenKind::Int(value) => {
                self.advance();
                Ok(Expr {
                    span,
                    kind: ExprKind::Int(value),
                })
            }
            TokenKind::LParen => {
                self.advance();
                let expr = self.expression()?;
                self.expect(&TokenKind::RParen, "expected `)`")?;
                Ok(expr)
            }
            TokenKind::Ident(name) => {
                self.advance();
                if name == "true" || name == "false" {
                    return Ok(Expr {
                        span,
                        kind: ExprKind::Bool(name == "true"),
                    });
                }
                if matches!(self.peek_kind(), TokenKind::LParen) {
                    self.advance();
                    let mut arguments = Vec::new();
                    if !matches!(self.peek_kind(), TokenKind::RParen) {
                        loop {
                            arguments.push(self.expression()?);
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                    }
                    self.expect(&TokenKind::RParen, "expected `)` after arguments")?;
                    if name == "texture" {
                        if arguments.len() != 2 {
                            return Err(self.error_at(
                                span,
                                "texture() takes a sampler and a vec2 coordinate",
                            ));
                        }
                        let coord = arguments.pop().unwrap_or_else(|| self.dummy_expr(span));
                        let sampler = arguments.pop().unwrap_or_else(|| self.dummy_expr(span));
                        return Ok(Expr {
                            span,
                            kind: ExprKind::Texture(Box::new(sampler), Box::new(coord)),
                        });
                    }
                    let ty = Type::from_name(&name).ok_or_else(|| {
                        self.error_at(span, "only type constructors and texture() may be called")
                    })?;
                    if ty == Type::Sampler2D {
                        return Err(self.error_at(span, "sampler types cannot be constructed"));
                    }
                    return Ok(Expr {
                        span,
                        kind: ExprKind::Construct(ty, arguments),
                    });
                }
                Ok(Expr {
                    span,
                    kind: ExprKind::Ident(name),
                })
            }
            _ => Err(self.error("expected an expression")),
        }
    }

    fn dummy_expr(&self, span: Span) -> Expr {
        Expr {
            span,
            kind: ExprKind::Float(0.0),
        }
    }
}

fn parse_swizzle(name: &str) -> Option<Swizzle> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 4 {
        return None;
    }
    let mut components = [0u8; 4];
    let mut seen_xyzw = false;
    let mut seen_rgba = false;
    for (index, byte) in bytes.iter().enumerate() {
        let component = match byte {
            b'x' => {
                seen_xyzw = true;
                0
            }
            b'y' => {
                seen_xyzw = true;
                1
            }
            b'z' => {
                seen_xyzw = true;
                2
            }
            b'w' => {
                seen_xyzw = true;
                3
            }
            b'r' => {
                seen_rgba = true;
                0
            }
            b'g' => {
                seen_rgba = true;
                1
            }
            b'b' => {
                seen_rgba = true;
                2
            }
            b'a' => {
                seen_rgba = true;
                3
            }
            _ => return None,
        };
        if seen_xyzw && seen_rgba {
            return None;
        }
        components[index] = component;
    }
    Some(Swizzle {
        components,
        len: bytes.len() as u8,
    })
}
