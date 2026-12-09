//! Deterministic compile diagnostics for the GLSL subset.

use alloc::string::String;

use super::types::ShaderStage;

/// A deterministic compile or link error with a 1-based source position.
///
/// Messages never include host paths, addresses or timings, so repeated
/// compilations of the same source produce the same error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlslError {
    /// Stage the diagnostic refers to. Link errors point at the fragment
    /// stage unless the mismatch originates in the vertex stage.
    pub stage: ShaderStage,
    /// 1-based source line.
    pub line: u32,
    /// 1-based source column.
    pub column: u32,
    /// Human-readable reason.
    pub message: String,
}

impl GlslError {
    pub(crate) fn new(
        stage: ShaderStage,
        line: u32,
        column: u32,
        message: impl Into<String>,
    ) -> Self {
        GlslError {
            stage,
            line,
            column,
            message: message.into(),
        }
    }
}

impl core::fmt::Display for GlslError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "{} shader {}:{}: {}",
            self.stage.name(),
            self.line,
            self.column,
            self.message
        )
    }
}
