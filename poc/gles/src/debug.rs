//! M3 debug output: a deterministic debug wrapper over [`Context`].
//!
//! This module implements the synchronous debug-output pattern of the ES 3.2
//! specification on top of the production [`Context`]. The production state
//! machine is not changed: `DebugContext` owns a `Context` plus a separate
//! [`DebugState`] and logs only errors observed by [`DebugContext::call`].
//!
//! # Determinism
//!
//! * Messages are appended synchronously in call order. There are no
//!   callbacks, timers, threads, host pointers, addresses or float formatting.
//! * Every reachable [`Error`] maps to a fixed source, type, severity, numeric
//!   id and text. The table is documented at [`debug_message`].
//! * Groups and labels are ordinary debug state; they are part of the wrapper
//!   snapshot and survive a round trip.
//!
//! # Ring capacity and overflow policy
//!
//! The message log is a fixed ring of [`MESSAGE_CAPACITY`] entries (256). When
//! a new message arrives and the ring is full, the **oldest** retained message
//! is evicted first, so the log always contains the most recent messages. The
//! sequence counter is independent of the ring: it is never reset by
//! eviction, and each retained message keeps its original strictly increasing
//! `seq`.
//!
//! # Snapshot format
//!
//! [`DebugContext::snapshot`] returns, in order:
//!
//! 1. magic `LGLD` (`0x4c47_4c44`), version 2;
//! 2. the next sequence number (`u64`);
//! 3. the error flag (`u8`, exactly 0 or 1) and cumulative `High`/`Error`
//!    count (`u64`);
//! 4. the group stack (count + length-prefixed UTF-8 strings, bottom first);
//! 5. the retained message ring (count + each message: `seq`, source, type,
//!    id, severity, length-prefixed UTF-8 text);
//! 6. the labels (count + object kind, object raw id, length-prefixed text);
//! 7. the wrapped [`Context`] snapshot as a length-prefixed byte string.
//!
//! Version 2 added the error flag and cumulative count; version-1 wrapper
//! snapshots are rejected with [`Error::SnapshotVersion`] rather than being
//! misinterpreted. All integers are little-endian. Restore validates the
//! complete wrapper stream **and** the embedded context before mutating any
//! state, so a malformed or foreign snapshot leaves both the context and the
//! debug log untouched.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::{BufferId, Context, Error, FramebufferId, ProgramId, TextureId, VaoId};

/// Fixed number of messages retained by the debug ring.
///
/// See the module documentation for the overflow policy.
pub const MESSAGE_CAPACITY: usize = 256;

const SNAPSHOT_MAGIC: u32 = 0x4c47_4c44; // "LGLD"
const SNAPSHOT_VERSION: u32 = 2;

/// Origin of a debug message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugSource {
    Api,
    Shader,
    Other,
}

/// Classification of a debug message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugType {
    Error,
    Performance,
    Other,
}

/// Importance of a debug message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugSeverity {
    High,
    Medium,
    Low,
}

/// One synchronous debug message. `seq` is strictly increasing in append order
/// and is not reused when the ring evicts an old message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugMessage {
    pub seq: u64,
    pub source: DebugSource,
    pub kind: DebugType,
    pub id: u32,
    pub severity: DebugSeverity,
    pub message: String,
}

/// A live object that can carry a debug label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectRef {
    Buffer(BufferId),
    Vao(VaoId),
    Texture(TextureId),
    Framebuffer(FramebufferId),
    Program(ProgramId),
}

impl ObjectRef {
    fn code(self) -> u8 {
        match self {
            ObjectRef::Buffer(_) => 0,
            ObjectRef::Vao(_) => 1,
            ObjectRef::Texture(_) => 2,
            ObjectRef::Framebuffer(_) => 3,
            ObjectRef::Program(_) => 4,
        }
    }

    fn raw(self) -> u32 {
        match self {
            ObjectRef::Buffer(id) => id.raw(),
            ObjectRef::Vao(id) => id.raw(),
            ObjectRef::Texture(id) => id.raw(),
            ObjectRef::Framebuffer(id) => id.raw(),
            ObjectRef::Program(id) => id.raw(),
        }
    }

    fn from_parts(code: u8, raw: u32) -> Result<Self, Error> {
        match code {
            0 => Ok(ObjectRef::Buffer(BufferId(raw))),
            1 => Ok(ObjectRef::Vao(VaoId(raw))),
            2 => Ok(ObjectRef::Texture(TextureId(raw))),
            3 => Ok(ObjectRef::Framebuffer(FramebufferId(raw))),
            4 => Ok(ObjectRef::Program(ProgramId(raw))),
            _ => Err(Error::InvalidSnapshot),
        }
    }
}

/// Stable id and deterministic text for an error observed through [`call`].
///
/// | `Error` | id | text |
/// |---|---|---|
/// | `InvalidHandle` | 1 | `invalid handle` |
/// | `InvalidDimensions` | 2 | `invalid dimensions` |
/// | `InvalidParameter` | 3 | `invalid parameter` |
/// | `InvalidAttribute` | 4 | `invalid attribute` |
/// | `BufferOutOfBounds` | 5 | `buffer out of bounds` |
/// | `InvalidSubImage` | 6 | `invalid sub-image` |
/// | `UnsupportedFormat` | 7 | `unsupported format` |
/// | `UnsupportedLevel` | 8 | `unsupported level` |
/// | `UnsupportedMode` | 9 | `unsupported mode` |
/// | `MissingBinding` | 10 | `missing binding` |
/// | `IncompleteFramebuffer` | 11 | `incomplete framebuffer` |
/// | `InvalidSnapshot` | 12 | `invalid snapshot` |
/// | `SnapshotVersion` | 13 | `snapshot version` |
///
/// Every entry has source [`DebugSource::Api`], type [`DebugType::Error`] and
/// severity [`DebugSeverity::High`].
///
/// [`call`]: DebugContext::call
fn debug_message(error: Error) -> (u32, &'static str) {
    match error {
        Error::InvalidHandle => (1, "invalid handle"),
        Error::InvalidDimensions => (2, "invalid dimensions"),
        Error::InvalidParameter => (3, "invalid parameter"),
        Error::InvalidAttribute => (4, "invalid attribute"),
        Error::BufferOutOfBounds => (5, "buffer out of bounds"),
        Error::InvalidSubImage => (6, "invalid sub-image"),
        Error::UnsupportedFormat => (7, "unsupported format"),
        Error::UnsupportedLevel => (8, "unsupported level"),
        Error::UnsupportedMode => (9, "unsupported mode"),
        Error::MissingBinding => (10, "missing binding"),
        Error::IncompleteFramebuffer => (11, "incomplete framebuffer"),
        Error::InvalidSnapshot => (12, "invalid snapshot"),
        Error::SnapshotVersion => (13, "snapshot version"),
    }
}

struct DebugState {
    messages: Vec<DebugMessage>,
    next_seq: u64,
    has_error: bool,
    error_count: u64,
    groups: Vec<String>,
    labels: Vec<(ObjectRef, String)>,
}

impl DebugState {
    fn new() -> Self {
        DebugState {
            messages: Vec::new(),
            next_seq: 0,
            has_error: false,
            error_count: 0,
            groups: Vec::new(),
            labels: Vec::new(),
        }
    }

    fn push_error(&mut self, error: Error) {
        let (id, text) = debug_message(error);
        let message = DebugMessage {
            seq: self.next_seq,
            source: DebugSource::Api,
            kind: DebugType::Error,
            id,
            severity: DebugSeverity::High,
            message: text.to_string(),
        };
        if message.kind == DebugType::Error && message.severity == DebugSeverity::High {
            self.has_error = true;
            self.error_count = self.error_count.wrapping_add(1);
        }
        self.next_seq = self.next_seq.wrapping_add(1);
        if self.messages.len() == MESSAGE_CAPACITY {
            self.messages.remove(0);
        }
        self.messages.push(message);
    }
}

/// A [`Context`] plus deterministic debug state.
///
/// Use [`call`](DebugContext::call) to exercise the context with automatic
/// error logging. [`context_mut`](DebugContext::context_mut) is an explicit,
/// unlogged escape hatch for setup or replay code that does not want messages.
pub struct DebugContext {
    context: Context,
    state: DebugState,
}

impl DebugContext {
    /// Create a debug context with a linear RGBA8 default framebuffer.
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        Ok(DebugContext {
            context: Context::new(width, height)?,
            state: DebugState::new(),
        })
    }

    /// The wrapped production context (read-only).
    pub fn context(&self) -> &Context {
        &self.context
    }

    /// Mutable access to the wrapped context **without** error logging.
    ///
    /// Any error returned by the operation is discarded by the caller; debug
    /// messages are only produced by [`call`](DebugContext::call).
    pub fn context_mut(&mut self) -> &mut Context {
        &mut self.context
    }

    /// Invoke `f` on the wrapped context.
    ///
    /// On `Ok`, no message is appended. On `Err`, exactly one synchronous
    /// message is appended with the stable id/text from [`debug_message`] and
    /// the same error is returned.
    pub fn call<T>(
        &mut self,
        f: impl FnOnce(&mut Context) -> Result<T, Error>,
    ) -> Result<T, Error> {
        match f(&mut self.context) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.state.push_error(error);
                Err(error)
            }
        }
    }

    /// The retained message ring, oldest first.
    pub fn messages(&self) -> &[DebugMessage] {
        &self.state.messages
    }

    /// Whether any `High`-severity [`DebugType::Error`] message has ever been
    /// appended by [`call`](DebugContext::call). This flag is cumulative and is
    /// not cleared by ring eviction.
    pub fn has_error(&self) -> bool {
        self.state.has_error
    }

    /// Cumulative number of `High`-severity [`DebugType::Error`] messages
    /// appended by [`call`](DebugContext::call). Unlike [`messages`], this
    /// count is unaffected by ring eviction.
    ///
    /// [`messages`]: DebugContext::messages
    pub fn error_count(&self) -> u64 {
        self.state.error_count
    }

    /// The current group stack, bottom first.
    pub fn groups(&self) -> &[String] {
        &self.state.groups
    }

    /// The current labels, in first-assignment order. Labelling an object a
    /// second time replaces its text without moving it.
    pub fn labels(&self) -> &[(ObjectRef, String)] {
        &self.state.labels
    }

    /// Push a debug group. Groups nest; no message is appended.
    pub fn push_group(&mut self, label: &str) {
        self.state.groups.push(label.to_string());
    }

    /// Pop the innermost debug group. Popping an empty stack is a no-op.
    pub fn pop_group(&mut self) {
        self.state.groups.pop();
    }

    /// Assign or replace a label for an object. No message is appended.
    pub fn label(&mut self, object: ObjectRef, label: &str) {
        if let Some((_, text)) = self
            .state
            .labels
            .iter_mut()
            .find(|(existing, _)| *existing == object)
        {
            *text = label.to_string();
        } else {
            self.state.labels.push((object, label.to_string()));
        }
    }

    /// Serialise the debug state followed by the wrapped context.
    pub fn snapshot(&self) -> Vec<u8> {
        let mut writer = Writer::new();
        writer.u32(SNAPSHOT_MAGIC);
        writer.u32(SNAPSHOT_VERSION);
        writer.u64(self.state.next_seq);
        writer.u8(self.state.has_error as u8);
        writer.u64(self.state.error_count);

        writer.u32(self.state.groups.len() as u32);
        for group in &self.state.groups {
            writer.text(group);
        }

        writer.u32(self.state.messages.len() as u32);
        for message in &self.state.messages {
            writer.u64(message.seq);
            writer.u8(source_code(message.source));
            writer.u8(type_code(message.kind));
            writer.u32(message.id);
            writer.u8(severity_code(message.severity));
            writer.text(&message.message);
        }

        writer.u32(self.state.labels.len() as u32);
        for (object, text) in &self.state.labels {
            writer.u8(object.code());
            writer.u32(object.raw());
            writer.text(text);
        }

        writer.bytes(&self.context.snapshot());
        writer.into_vec()
    }

    /// Restore a snapshot produced by [`snapshot`](DebugContext::snapshot).
    ///
    /// The wrapper stream and the embedded context are validated before any
    /// state is changed. A malformed or foreign snapshot returns an error and
    /// leaves the current context, messages, error flag/count, groups, labels
    /// and sequence counter intact.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let mut reader = Reader::new(bytes);
        if reader.u32()? != SNAPSHOT_MAGIC {
            return Err(Error::InvalidSnapshot);
        }
        if reader.u32()? != SNAPSHOT_VERSION {
            return Err(Error::SnapshotVersion);
        }
        let next_seq = reader.u64()?;
        let has_error = match reader.u8()? {
            0 => false,
            1 => true,
            _ => return Err(Error::InvalidSnapshot),
        };
        let error_count = reader.u64()?;
        if has_error != (error_count != 0) {
            return Err(Error::InvalidSnapshot);
        }

        let mut groups = Vec::new();
        for _ in 0..reader.u32()? {
            groups.push(reader.text()?);
        }

        let message_count = reader.u32()? as usize;
        if message_count > MESSAGE_CAPACITY {
            return Err(Error::InvalidSnapshot);
        }
        let mut messages = Vec::new();
        for _ in 0..message_count {
            let seq = reader.u64()?;
            let source = source_from_code(reader.u8()?)?;
            let kind = type_from_code(reader.u8()?)?;
            let id = reader.u32()?;
            let severity = severity_from_code(reader.u8()?)?;
            let message = reader.text()?;
            messages.push(DebugMessage {
                seq,
                source,
                kind,
                id,
                severity,
                message,
            });
        }
        // Retained messages are contiguous and end at `next_seq - 1`.
        let first_seq = next_seq
            .checked_sub(message_count as u64)
            .ok_or(Error::InvalidSnapshot)?;
        for (index, message) in messages.iter().enumerate() {
            if message.seq != first_seq + index as u64 {
                return Err(Error::InvalidSnapshot);
            }
        }
        let retained_high_errors = messages
            .iter()
            .filter(|message| {
                message.kind == DebugType::Error && message.severity == DebugSeverity::High
            })
            .count() as u64;
        if error_count > next_seq || error_count < retained_high_errors {
            return Err(Error::InvalidSnapshot);
        }

        let mut labels = Vec::new();
        for _ in 0..reader.u32()? {
            let code = reader.u8()?;
            let raw = reader.u32()?;
            let object = ObjectRef::from_parts(code, raw)?;
            labels.push((object, reader.text()?));
        }

        let context_bytes = reader.bytes()?;
        if reader.remaining() != 0 {
            return Err(Error::InvalidSnapshot);
        }
        // The context restore is atomic on error: it parses into temporaries and
        // only assigns at the end. Nothing above has mutated `self` yet.
        self.context.restore(context_bytes)?;

        self.state.messages = messages;
        self.state.next_seq = next_seq;
        self.state.has_error = has_error;
        self.state.error_count = error_count;
        self.state.groups = groups;
        self.state.labels = labels;
        Ok(())
    }
}

fn source_code(source: DebugSource) -> u8 {
    match source {
        DebugSource::Api => 0,
        DebugSource::Shader => 1,
        DebugSource::Other => 2,
    }
}

fn source_from_code(code: u8) -> Result<DebugSource, Error> {
    match code {
        0 => Ok(DebugSource::Api),
        1 => Ok(DebugSource::Shader),
        2 => Ok(DebugSource::Other),
        _ => Err(Error::InvalidSnapshot),
    }
}

fn type_code(kind: DebugType) -> u8 {
    match kind {
        DebugType::Error => 0,
        DebugType::Performance => 1,
        DebugType::Other => 2,
    }
}

fn type_from_code(code: u8) -> Result<DebugType, Error> {
    match code {
        0 => Ok(DebugType::Error),
        1 => Ok(DebugType::Performance),
        2 => Ok(DebugType::Other),
        _ => Err(Error::InvalidSnapshot),
    }
}

fn severity_code(severity: DebugSeverity) -> u8 {
    match severity {
        DebugSeverity::High => 0,
        DebugSeverity::Medium => 1,
        DebugSeverity::Low => 2,
    }
}

fn severity_from_code(code: u8) -> Result<DebugSeverity, Error> {
    match code {
        0 => Ok(DebugSeverity::High),
        1 => Ok(DebugSeverity::Medium),
        2 => Ok(DebugSeverity::Low),
        _ => Err(Error::InvalidSnapshot),
    }
}

struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    fn new() -> Self {
        Writer { bytes: Vec::new() }
    }

    fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn bytes(&mut self, data: &[u8]) {
        self.u32(data.len() as u32);
        self.bytes.extend_from_slice(data);
    }

    fn text(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }

    fn into_vec(self) -> Vec<u8> {
        self.bytes
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Reader { bytes, offset: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.offset)
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let end = self
            .offset
            .checked_add(count)
            .ok_or(Error::InvalidSnapshot)?;
        if end > self.bytes.len() {
            return Err(Error::InvalidSnapshot);
        }
        let slice = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, Error> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Result<u64, Error> {
        let bytes = self.take(8)?;
        Ok(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn bytes(&mut self) -> Result<&'a [u8], Error> {
        let len = self.u32()? as usize;
        self.take(len)
    }

    fn text(&mut self) -> Result<String, Error> {
        let bytes = self.bytes()?;
        core::str::from_utf8(bytes)
            .map(|text| text.to_string())
            .map_err(|_| Error::InvalidSnapshot)
    }
}
