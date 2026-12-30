use std::{
    fmt,
    io::{self, BufRead},
};

use ulp_core::Span;

use crate::index::is_whitespace;
use crate::{Document, Error, ErrorKind, Options, Session};

/// A fully validated value, borrowed until the reader advances again.
#[derive(Debug)]
pub struct StreamValue<'a> {
    /// Zero-based position in the sequence or enclosing array.
    pub index: u64,
    /// Zero-based absolute byte offset of the value in the stream.
    pub byte_offset: u64,
    pub document: Document<'a, 'a>,
}

#[derive(Debug)]
pub enum StreamError {
    Io(io::Error),
    /// `source` describes a range relative to `byte_offset`.
    Json {
        byte_offset: u64,
        source: Error,
    },
}

impl fmt::Display for StreamError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Json {
                byte_offset,
                source,
            } => write!(formatter, "JSON stream at byte {byte_offset}: {source}"),
        }
    }
}

impl std::error::Error for StreamError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json { source, .. } => Some(source),
        }
    }
}

impl From<io::Error> for StreamError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Reads whitespace-separated JSON documents or elements of a top-level array.
/// The byte limit applies to each buffered value. Values can span any number
/// of buffer fills or lines. Drain to `None` to check EOF and array closure.
pub struct JsonReader<R> {
    reader: R,
    session: Session,
    options: Options,
    buffer: Vec<u8>,
    offset: u64,
    index: u64,
    array: bool,
    prepared: bool,
    finished: bool,
}

impl<R: BufRead> JsonReader<R> {
    /// Reads complete JSON documents separated by JSON whitespace.
    pub fn new(reader: R, options: Options) -> Self {
        Self::with_session(reader, options, Session::default())
    }

    pub fn with_session(reader: R, options: Options, session: Session) -> Self {
        Self {
            reader,
            session,
            options,
            buffer: Vec::new(),
            offset: 0,
            index: 0,
            array: false,
            prepared: false,
            finished: false,
        }
    }

    /// Reads the elements of one top-level array. Its brackets count toward
    /// the depth limit. Only JSON whitespace may follow the closing bracket.
    pub fn array(reader: R, options: Options) -> Self {
        Self {
            array: true,
            ..Self::new(reader, options)
        }
    }

    /// Advances the stream. A JSON or I/O error terminates this reader.
    pub fn next_value(&mut self) -> Result<Option<StreamValue<'_>>, StreamError> {
        if self.finished {
            return Ok(None);
        }
        let byte_offset = match self.read_next() {
            Ok(Some(offset)) => offset,
            Ok(None) => {
                self.finished = true;
                return Ok(None);
            }
            Err(error) => {
                self.finished = true;
                return Err(error);
            }
        };
        let mut options = self.options;
        options.allow_bom = false;
        options.limits.max_depth -= usize::from(self.array);
        match self.session.parse(&self.buffer, options) {
            Ok(document) => {
                let index = self.index;
                self.index += 1;
                Ok(Some(StreamValue {
                    index,
                    byte_offset,
                    document,
                }))
            }
            Err(source) => {
                self.finished = true;
                Err(StreamError::Json {
                    byte_offset,
                    source,
                })
            }
        }
    }

    fn read_next(&mut self) -> Result<Option<u64>, StreamError> {
        self.buffer.clear();
        let first = !self.prepared;
        if first {
            self.read_bom()?;
            self.prepared = true;
        }
        let before_space = self.offset;
        let lead = self.skip_space()?;
        let lead = if self.array {
            self.array_item(first, lead)?
        } else {
            if !first && lead.is_some() && before_space == self.offset {
                return Err(self.syntax(ErrorKind::TrailingContent, true));
            }
            lead
        };
        let Some(lead) = lead else { return Ok(None) };
        let start = self.offset;
        self.read_value(lead, start)?;
        Ok(Some(start))
    }

    fn array_item(&mut self, first: bool, lead: Option<u8>) -> Result<Option<u8>, StreamError> {
        let lead = if first {
            if lead != Some(b'[') {
                return Err(self.unexpected(lead));
            }
            if self.options.limits.max_depth == 0 {
                return Err(self.syntax(ErrorKind::DepthLimit, true));
            }
            self.consume(1)?;
            self.skip_space()?
        } else {
            lead
        };

        match lead {
            Some(b']') => {
                self.consume(1)?;
                if self.skip_space()?.is_some() {
                    return Err(self.syntax(ErrorKind::TrailingContent, true));
                }
                Ok(None)
            }
            Some(b',') if !first => {
                self.consume(1)?;
                let item = self.skip_space()?;
                match item {
                    None | Some(b']' | b',') => Err(self.unexpected(item)),
                    _ => Ok(item),
                }
            }
            Some(_) if first => Ok(lead),
            _ => Err(self.unexpected(lead)),
        }
    }

    fn read_bom(&mut self) -> Result<(), StreamError> {
        if self.peek()? != Some(0xef) {
            return Ok(());
        }
        let mut prefix = [0; 3];
        let mut len = 0;
        while len < prefix.len() {
            let Some(byte) = self.peek()? else { break };
            prefix[len] = byte;
            len += 1;
            self.consume(1)?;
        }
        if &prefix[..len] == b"\xef\xbb\xbf" {
            if self.options.allow_bom {
                return Ok(());
            }
            return Err(stream_error(0, ErrorKind::Bom, Span::new(0, 3)));
        }
        match std::str::from_utf8(&prefix[..len]) {
            Ok(_) => Err(stream_error(0, ErrorKind::UnexpectedToken, Span::new(0, 1))),
            Err(error) => {
                let start = error.valid_up_to();
                let end = error.error_len().map_or(len, |width| start + width);
                Err(stream_error(0, ErrorKind::Utf8, Span::new(start, end)))
            }
        }
    }

    fn read_value(&mut self, lead: u8, start: u64) -> Result<(), StreamError> {
        let mut boundary = match lead {
            b'[' | b'{' | b'"' => Boundary::Structured {
                depth: 0,
                quoted: false,
                escaped: false,
            },
            _ => Boundary::Atom {
                array_item: self.array,
            },
        };
        let limit = self.options.limits.max_bytes.min(u32::MAX as usize);
        loop {
            let available = match self.reader.fill_buf() {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            };
            if available.is_empty() {
                return Ok(()); // The shared grammar diagnoses an incomplete value.
            }
            let remaining = limit - self.buffer.len();
            let chunk = &available[..available.len().min(remaining.saturating_add(1))];
            let (take, done) = boundary.scan(chunk);
            if take > remaining {
                return Err(stream_error(
                    start,
                    ErrorKind::SizeLimit,
                    Span::new(limit, limit.saturating_add(1)),
                ));
            }
            if take == 0 && self.buffer.is_empty() {
                return Err(self.syntax(ErrorKind::UnexpectedToken, true));
            }
            self.buffer.extend_from_slice(&chunk[..take]);
            self.consume(take)?;
            if done {
                return Ok(());
            }
        }
    }

    fn skip_space(&mut self) -> io::Result<Option<u8>> {
        loop {
            let available = match self.reader.fill_buf() {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            if available.is_empty() {
                return Ok(None);
            }
            let skip = available
                .iter()
                .take_while(|&&byte| is_whitespace(byte))
                .count();
            let lead = available.get(skip).copied();
            self.consume(skip)?;
            if lead.is_some() {
                return Ok(lead);
            }
        }
    }

    fn peek(&mut self) -> io::Result<Option<u8>> {
        loop {
            match self.reader.fill_buf() {
                Ok(bytes) => return Ok(bytes.first().copied()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn consume(&mut self, bytes: usize) -> io::Result<()> {
        self.offset = self.offset.checked_add(bytes as u64).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "JSON stream offset overflow")
        })?;
        self.reader.consume(bytes);
        Ok(())
    }

    fn unexpected(&self, lead: Option<u8>) -> StreamError {
        let kind = if lead.is_some() {
            ErrorKind::UnexpectedToken
        } else {
            ErrorKind::UnexpectedEof
        };
        self.syntax(kind, lead.is_some())
    }

    fn syntax(&self, kind: ErrorKind, byte_present: bool) -> StreamError {
        stream_error(self.offset, kind, Span::new(0, usize::from(byte_present)))
    }
}

fn stream_error(byte_offset: u64, kind: ErrorKind, span: Span) -> StreamError {
    StreamError::Json {
        byte_offset,
        source: Error { kind, span },
    }
}

// Frames values across I/O buffers. The shared parser still validates every byte.
enum Boundary {
    Atom {
        array_item: bool,
    },
    Structured {
        depth: usize,
        quoted: bool,
        escaped: bool,
    },
}

impl Boundary {
    fn scan(&mut self, bytes: &[u8]) -> (usize, bool) {
        match self {
            Self::Atom { array_item } => bytes
                .iter()
                .position(|&byte| {
                    is_whitespace(byte) || (*array_item && matches!(byte, b',' | b']' | b'}'))
                })
                .map_or((bytes.len(), false), |index| (index, true)),
            Self::Structured {
                depth,
                quoted,
                escaped,
            } => {
                for (index, &byte) in bytes.iter().enumerate() {
                    if *quoted {
                        if *escaped {
                            *escaped = false;
                        } else if byte == b'\\' {
                            *escaped = true;
                        } else if byte == b'"' {
                            *quoted = false;
                            if *depth == 0 {
                                return (index + 1, true);
                            }
                        }
                    } else {
                        match byte {
                            b'[' | b'{' => *depth += 1,
                            b']' | b'}' => {
                                *depth -= 1;
                                if *depth == 0 {
                                    return (index + 1, true);
                                }
                            }
                            b'"' => *quoted = true,
                            _ => {}
                        }
                    }
                }
                (bytes.len(), false)
            }
        }
    }
}
