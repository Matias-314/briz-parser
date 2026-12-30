//! Validating JSON parser with a compact tape and borrowed source spans.
#![deny(unsafe_code, unsafe_op_in_unsafe_fn)]

mod index;
mod merge;
mod ndjson;
mod owned;
mod parser;
mod patch;
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod record;
#[allow(unsafe_code)]
mod scan;
mod select;
#[cfg(feature = "serde")]
pub mod serde;
mod stream;
mod strings;
#[allow(unsafe_code)]
mod utf8;
mod value;
mod writer;

use std::{borrow::Cow, fmt};
use ulp_core::{Limits, Location, Span};

pub use merge::{apply_merge_patch, MergePatchError};
pub use ndjson::{NdjsonError, NdjsonReader, Record};
pub use owned::{parse_owned, Number, OwnedValue};
pub use patch::{apply_patch, PatchError, PatchErrorKind};
pub use scan::ScanBackend;
pub use select::{select, select_with_backend, SelectError};
pub use stream::{JsonReader, StreamError, StreamValue};
pub use value::{Kind, PointerError, Value};
pub use writer::{write_compact, write_pretty};

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub limits: Limits,
    /// Accept one UTF-8 BOM at byte zero. Spans still include its offset.
    pub allow_bom: bool,
}

/// Whether to scan a document directly or build a reusable structural index first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParseMode {
    #[default]
    Direct,
    Indexed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    SizeLimit,
    DepthLimit,
    Utf8,
    Bom,
    UnexpectedEof,
    UnexpectedToken,
    TrailingContent,
    Number,
    Escape,
    UnicodeEscape,
    ControlCharacter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error {
    kind: ErrorKind,
    span: Span,
}

impl Error {
    pub fn kind(self) -> ErrorKind {
        self.kind
    }

    pub fn span(self) -> Span {
        self.span
    }

    /// Resolve a one-based location against the original input.
    pub fn location(self, source: &[u8]) -> Option<Location> {
        Location::at(source, self.span.start)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self.kind {
            ErrorKind::SizeLimit => "input size limit exceeded",
            ErrorKind::DepthLimit => "nesting depth limit exceeded",
            ErrorKind::Utf8 => "invalid UTF-8",
            ErrorKind::Bom => "unexpected UTF-8 BOM",
            ErrorKind::UnexpectedEof => "unexpected end of input",
            ErrorKind::UnexpectedToken => "unexpected JSON token",
            ErrorKind::TrailingContent => "content after the root value",
            ErrorKind::Number => "invalid JSON number",
            ErrorKind::Escape => "invalid string escape",
            ErrorKind::UnicodeEscape => "invalid Unicode escape",
            ErrorKind::ControlCharacter => "unescaped control character",
        };
        write!(
            f,
            "{message} at bytes {}..{}",
            self.span.start, self.span.end
        )
    }
}

impl std::error::Error for Error {}

#[derive(Debug)]
pub struct Document<'input, 'storage> {
    source: &'input str,
    tape: Cow<'storage, [value::Entry]>,
}

impl<'input> Document<'input, '_> {
    pub fn root(&self) -> Value<'input, '_> {
        Value::new(self.source, &self.tape, 0)
    }
}

/// Reuses the tape, parser stack and optional index allocations across documents.
pub struct Session {
    scanner: scan::Scanner,
    mode: ParseMode,
    index: Vec<index::CandidateBlock>,
    tape: Vec<value::Entry>,
    frames: Vec<parser::Frame>,
}

impl Default for Session {
    fn default() -> Self {
        Self::with_backend(ScanBackend::Auto)
    }
}

impl Session {
    pub fn with_backend(backend: ScanBackend) -> Self {
        Self::with_mode(backend, ParseMode::Direct)
    }

    pub fn with_mode(backend: ScanBackend, mode: ParseMode) -> Self {
        Self {
            scanner: scan::Scanner::new(backend),
            mode,
            index: Vec::new(),
            tape: Vec::new(),
            frames: Vec::new(),
        }
    }

    /// Returns the resolved backend, either scalar or AVX2.
    pub fn active_backend(&self) -> ScanBackend {
        self.scanner.backend()
    }

    /// The result borrows the session until its last use.
    pub fn parse<'input, 'storage>(
        &'storage mut self,
        bytes: &'input [u8],
        options: Options,
    ) -> Result<Document<'input, 'storage>, Error> {
        let source = parser::parse_into(bytes, options, self)?;
        Ok(Document {
            source,
            tape: Cow::Borrowed(&self.tape),
        })
    }
}

pub fn parse(bytes: &[u8]) -> Result<Document<'_, 'static>, Error> {
    parse_with_options(bytes, Options::default())
}

/// Validates a single complete JSON document without building a value tape.
pub fn validate(bytes: &[u8]) -> Result<(), Error> {
    validate_with_options(bytes, Options::default())
}

pub fn validate_with_options(bytes: &[u8], options: Options) -> Result<(), Error> {
    let scanner = scan::Scanner::new(ScanBackend::Auto);
    parser::validate_source(bytes, options, scanner)?;
    parser::parse_direct(bytes, options, &mut (), &mut Vec::new(), scanner)
}

pub fn parse_with_options(bytes: &[u8], options: Options) -> Result<Document<'_, 'static>, Error> {
    parse_with_backend(bytes, options, ScanBackend::Auto)
}

pub fn parse_with_backend(
    bytes: &[u8],
    options: Options,
    backend: ScanBackend,
) -> Result<Document<'_, 'static>, Error> {
    parse_with_mode(bytes, options, backend, ParseMode::Direct)
}

/// Parses and validates the full document using the selected scanning strategy.
pub fn parse_with_mode(
    bytes: &[u8],
    options: Options,
    backend: ScanBackend,
    mode: ParseMode,
) -> Result<Document<'_, 'static>, Error> {
    let mut session = Session::with_mode(backend, mode);
    let source = parser::parse_into(bytes, options, &mut session)?;
    Ok(Document {
        source,
        tape: Cow::Owned(session.tape),
    })
}
