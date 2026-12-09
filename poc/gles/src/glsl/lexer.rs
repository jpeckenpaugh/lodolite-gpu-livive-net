//! Lexer for the restricted GLSL ES 3.00 subset.
//!
//! Only `#version 300 es` is recognised as a preprocessor directive; every
//! other `#` line is rejected. C-style comments are skipped.

use alloc::string::String;

use super::error::GlslError;
use super::types::ShaderStage;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TokenKind {
    Ident(String),
    Float(f32),
    Int(i32),
    Version,
    Plus,
    Minus,
    Star,
    Slash,
    Lt,
    Le,
    Gt,
    Ge,
    EqEq,
    NotEq,
    Assign,
    Not,
    LParen,
    RParen,
    LBrace,
    RBrace,
    Comma,
    Semi,
    Dot,
    Eof,
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub(crate) kind: TokenKind,
    pub(crate) line: u32,
    pub(crate) column: u32,
}

pub(crate) struct Lexer<'a> {
    source: &'a str,
    bytes: &'a [u8],
    offset: usize,
    line: u32,
    column: u32,
    stage: ShaderStage,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(source: &'a str, stage: ShaderStage) -> Self {
        // `source.as_bytes()` is safe here: the subset is ASCII, and non-ASCII
        // bytes simply fail identifier/number scanning with a diagnostic.
        Lexer {
            source,
            bytes: source.as_bytes(),
            offset: 0,
            line: 1,
            column: 1,
            stage,
        }
    }

    fn error(&self, message: &str) -> GlslError {
        GlslError::new(self.stage, self.line, self.column, message)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.offset).copied()
    }

    fn peek_at(&self, ahead: usize) -> Option<u8> {
        self.bytes.get(self.offset + ahead).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.offset += 1;
        if byte == b'\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(byte)
    }

    fn skip_trivia(&mut self, first_token: bool) -> Result<(), GlslError> {
        loop {
            match self.peek() {
                Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n') => {
                    self.bump();
                }
                Some(b'/') if self.peek_at(1) == Some(b'/') => {
                    while let Some(byte) = self.peek() {
                        if byte == b'\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                Some(b'/') if self.peek_at(1) == Some(b'*') => {
                    self.bump();
                    self.bump();
                    loop {
                        match self.peek() {
                            None => return Err(self.error("unterminated block comment")),
                            Some(b'*') if self.peek_at(1) == Some(b'/') => {
                                self.bump();
                                self.bump();
                                break;
                            }
                            _ => {
                                self.bump();
                            }
                        }
                    }
                }
                Some(b'#') => {
                    if !first_token || !self.only_trivia_before() {
                        return Err(
                            self.error("only one leading `#version` directive is supported")
                        );
                    }
                    return Ok(());
                }
                _ => return Ok(()),
            }
        }
    }

    fn only_trivia_before(&self) -> bool {
        // The `#version` directive must start the source (leading whitespace
        // and comments are allowed for practicality).
        self.source[..self.offset]
            .chars()
            .all(|ch| ch.is_whitespace())
    }

    pub(crate) fn tokenize(mut self) -> Result<alloc::vec::Vec<Token>, GlslError> {
        let mut tokens = alloc::vec::Vec::new();
        let mut first = true;
        loop {
            self.skip_trivia(first)?;
            first = false;
            let line = self.line;
            let column = self.column;
            let Some(byte) = self.peek() else {
                tokens.push(Token {
                    kind: TokenKind::Eof,
                    line,
                    column,
                });
                return Ok(tokens);
            };
            let start = self.offset;
            let kind = match byte {
                b'#' => {
                    self.parse_version()?;
                    TokenKind::Version
                }
                b'+' => {
                    self.bump();
                    TokenKind::Plus
                }
                b'-' => {
                    self.bump();
                    TokenKind::Minus
                }
                b'*' => {
                    self.bump();
                    TokenKind::Star
                }
                b'/' => {
                    self.bump();
                    TokenKind::Slash
                }
                b'<' => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokenKind::Le
                    } else {
                        TokenKind::Lt
                    }
                }
                b'>' => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokenKind::Ge
                    } else {
                        TokenKind::Gt
                    }
                }
                b'=' => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokenKind::EqEq
                    } else {
                        TokenKind::Assign
                    }
                }
                b'!' => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        TokenKind::NotEq
                    } else {
                        TokenKind::Not
                    }
                }
                b'(' => {
                    self.bump();
                    TokenKind::LParen
                }
                b')' => {
                    self.bump();
                    TokenKind::RParen
                }
                b'{' => {
                    self.bump();
                    TokenKind::LBrace
                }
                b'}' => {
                    self.bump();
                    TokenKind::RBrace
                }
                b',' => {
                    self.bump();
                    TokenKind::Comma
                }
                b';' => {
                    self.bump();
                    TokenKind::Semi
                }
                b'.' => {
                    if self.peek_at(1).is_some_and(|next| next.is_ascii_digit()) {
                        self.parse_float(start)?
                    } else {
                        self.bump();
                        TokenKind::Dot
                    }
                }
                b'0'..=b'9' => self.parse_number(start)?,
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => self.parse_ident(),
                _ => {
                    return Err(self.error("unsupported character in shader source"));
                }
            };
            tokens.push(Token { kind, line, column });
        }
    }

    fn parse_version(&mut self) -> Result<(), GlslError> {
        let start_line = self.line;
        let start_column = self.column;
        let mut text = String::new();
        while let Some(byte) = self.peek() {
            if byte == b'\n' {
                break;
            }
            text.push(byte as char);
            self.bump();
        }
        let normalized = text
            .split_whitespace()
            .collect::<alloc::vec::Vec<_>>()
            .join(" ");
        if normalized != "#version 300 es" {
            return Err(GlslError::new(
                self.stage,
                start_line,
                start_column,
                "expected `#version 300 es`",
            ));
        }
        Ok(())
    }

    fn parse_ident(&mut self) -> TokenKind {
        let mut text = String::new();
        while let Some(byte) = self.peek() {
            if byte.is_ascii_alphanumeric() || byte == b'_' {
                text.push(byte as char);
                self.bump();
            } else {
                break;
            }
        }
        TokenKind::Ident(text)
    }

    fn parse_number(&mut self, start: usize) -> Result<TokenKind, GlslError> {
        let mut is_float = false;
        while let Some(byte) = self.peek() {
            if byte.is_ascii_digit() {
                self.bump();
            } else {
                break;
            }
        }
        if self.peek() == Some(b'.') {
            is_float = true;
            self.bump();
            while let Some(byte) = self.peek() {
                if byte.is_ascii_digit() {
                    self.bump();
                } else {
                    break;
                }
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            is_float = true;
            self.bump();
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.bump();
            }
            let mut digits = 0;
            while let Some(byte) = self.peek() {
                if byte.is_ascii_digit() {
                    digits += 1;
                    self.bump();
                } else {
                    break;
                }
            }
            if digits == 0 {
                return Err(self.error("malformed exponent in numeric literal"));
            }
        }
        if is_float {
            self.parse_float(start)
        } else {
            self.parse_int(start)
        }
    }

    fn parse_float(&mut self, start: usize) -> Result<TokenKind, GlslError> {
        let text = &self.source[start..self.offset];
        let normalized = if text.starts_with('.') {
            let mut with_zero = String::from("0");
            with_zero.push_str(text);
            with_zero
        } else {
            String::from(text)
        };
        let value = parse_decimal_f32(&normalized)
            .ok_or_else(|| self.error("floating-point literal is out of range"))?;
        Ok(TokenKind::Float(value))
    }

    fn parse_int(&mut self, start: usize) -> Result<TokenKind, GlslError> {
        let text = &self.source[start..self.offset];
        let mut value: i64 = 0;
        for byte in text.bytes() {
            if !byte.is_ascii_digit() {
                return Err(self.error("malformed integer literal"));
            }
            value = value * 10 + i64::from(byte - b'0');
            if value > i32::MAX as i64 {
                return Err(self.error("integer literal is out of range"));
            }
        }
        Ok(TokenKind::Int(value as i32))
    }
}

/// Parse a plain decimal literal without `std`. Values that overflow to
/// infinity are rejected by the caller.
fn parse_decimal_f32(text: &str) -> Option<f32> {
    let bytes = text.as_bytes();
    let mut value = 0.0f32;
    let mut index = 0;
    let mut saw_digit = false;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        value = value * 10.0 + f32::from(bytes[index] - b'0');
        index += 1;
        saw_digit = true;
    }
    let mut scale = 1.0f32;
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            scale *= 0.1;
            value += f32::from(bytes[index] - b'0') * scale;
            index += 1;
            saw_digit = true;
        }
    }
    if !saw_digit {
        return None;
    }
    let mut exponent: i32 = 0;
    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        index += 1;
        let mut negative = false;
        if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
            negative = bytes[index] == b'-';
            index += 1;
        }
        let mut digits = 0;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            exponent = exponent * 10 + i32::from(bytes[index] - b'0');
            index += 1;
            digits += 1;
            if exponent > 1000 {
                return None;
            }
        }
        if digits == 0 {
            return None;
        }
        if negative {
            exponent = -exponent;
        }
    }
    if index != bytes.len() {
        return None;
    }
    while exponent > 0 {
        value *= 10.0;
        exponent -= 1;
    }
    while exponent < 0 {
        value *= 0.1;
        exponent += 1;
    }
    if value.is_finite() {
        Some(value)
    } else {
        None
    }
}
