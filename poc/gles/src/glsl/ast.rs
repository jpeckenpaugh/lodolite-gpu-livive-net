//! Typed syntax tree for the restricted GLSL subset.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use super::types::{BinOp, Swizzle, Type, UnOp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) line: u32,
    pub(crate) column: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct Expr {
    pub(crate) span: Span,
    pub(crate) kind: ExprKind,
}

#[derive(Debug, Clone)]
pub(crate) enum ExprKind {
    Float(f32),
    Int(i32),
    Bool(bool),
    Ident(String),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Swizzle(Box<Expr>, Swizzle),
    Construct(Type, Vec<Expr>),
    Texture(Box<Expr>, Box<Expr>),
}

#[derive(Debug, Clone)]
pub(crate) struct Declarator {
    pub(crate) name: String,
    pub(crate) init: Option<Expr>,
    pub(crate) span: Span,
}

#[derive(Debug, Clone)]
pub(crate) enum Stmt {
    Decl {
        ty: Type,
        is_const: bool,
        declarators: Vec<Declarator>,
        span: Span,
    },
    Assign {
        name: String,
        value: Expr,
        span: Span,
    },
    If {
        condition: Expr,
        then_branch: Vec<Stmt>,
        else_branch: Vec<Stmt>,
        span: Span,
    },
    Return {
        value: Option<Expr>,
        span: Span,
    },
    Discard {
        span: Span,
    },
    Block(Vec<Stmt>),
}

#[derive(Debug, Clone)]
pub(crate) struct GlobalDecl {
    pub(crate) ty: Type,
    pub(crate) name: String,
    pub(crate) span: Span,
}

#[derive(Debug, Clone)]
pub(crate) struct ConstDecl {
    pub(crate) ty: Type,
    pub(crate) name: String,
    pub(crate) init: Expr,
    pub(crate) span: Span,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TranslationUnit {
    pub(crate) inputs: Vec<GlobalDecl>,
    pub(crate) outputs: Vec<GlobalDecl>,
    pub(crate) uniforms: Vec<GlobalDecl>,
    pub(crate) consts: Vec<ConstDecl>,
    pub(crate) main: Vec<Stmt>,
    pub(crate) main_span: Option<Span>,
}
