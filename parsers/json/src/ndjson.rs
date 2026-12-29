use std::{
    fmt,
    io::{self, BufRead, Read},
};

use crate::{Document, Error, Options, Session};

/// A parsed NDJSON record borrowed from the reader until its next advance.
#[derive(Debug)]
pub struct Record<'a> {
    /// One-based physical line number, including empty and invalid lines.
    pub line: u64,
    /// Zero-based offset of the record in the stream.
    pub byte_offset: u64,
    pub document: Document<'a, 'a>,
}

#[derive(Debug)]
pub enum NdjsonError {
    Io(io::Error),
    TooLong {
        line: u64,
        byte_offset: u64,
        limit: usize,
    },
    CarriageReturn {
        line: u64,
        byte_offset: u64,
    },
    Json {
        line: u64,
        byte_offset: u64,
        source: Error,
    },
}

impl fmt::Display for NdjsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::TooLong { line, limit, .. } => {
                write!(f, "NDJSON line {line} exceeds {limit} bytes")
            }
            Self::CarriageReturn { line, byte_offset } => {
                write!(
                    f,
                    "unexpected carriage return at stream byte {byte_offset} (line {line})"
                )
            }
            Self::Json { line, source, .. } => write!(f, "NDJSON line {line}: {source}"),
        }
    }
}

impl std::error::Error for NdjsonError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// A pull reader that reuses one record buffer and one JSON parsing session.
pub struct NdjsonReader<R> {
    reader: R,
    session: Session,
    options: Options,
    buffer: Vec<u8>,
    next_line: u64,
    offset: u64,
    finished: bool,
}

impl<R: BufRead> NdjsonReader<R> {
    pub fn new(reader: R, options: Options) -> Self {
        Self::with_session(reader, options, Session::default())
    }

    pub fn with_session(reader: R, options: Options, session: Session) -> Self {
        Self {
            reader,
            session,
            options,
            buffer: Vec::new(),
            next_line: 1,
            offset: 0,
            finished: false,
        }
    }

    /// Accepts LF and CRLF, skips empty lines, and accepts a final record without LF.
    /// Invalid records are consumed. An I/O error terminates the stream.
    pub fn next_record(&mut self) -> Result<Option<Record<'_>>, NdjsonError> {
        let limit = self.options.limits.max_bytes.min(u32::MAX as usize);
        let (line, byte_offset) = loop {
            if self.finished {
                return Ok(None);
            }
            let line = self.next_line;
            let byte_offset = self.offset;
            let oversized = match self.read_line(limit) {
                Ok(result) => result,
                Err(error) => {
                    self.finished = true;
                    return Err(NdjsonError::Io(error));
                }
            };
            if self.offset == byte_offset {
                return Ok(None);
            }
            self.next_line = line.saturating_add(1);
            if oversized {
                return Err(NdjsonError::TooLong {
                    line,
                    byte_offset,
                    limit,
                });
            }
            if !self.buffer.is_empty() {
                break (line, byte_offset);
            }
        };

        if self.buffer.contains(&b'\r') {
            let index = self.buffer.iter().position(|&byte| byte == b'\r').unwrap();
            return Err(NdjsonError::CarriageReturn {
                line,
                byte_offset: byte_offset + index as u64,
            });
        }
        let document = self
            .session
            .parse(&self.buffer, self.options)
            .map_err(|source| NdjsonError::Json {
                line,
                byte_offset,
                source,
            })?;
        Ok(Some(Record {
            line,
            byte_offset,
            document,
        }))
    }

    fn read_line(&mut self, limit: usize) -> io::Result<bool> {
        self.buffer.clear();
        // The limit includes room for CRLF even when the JSON is exactly full.
        let frame_limit = limit as u64 + 2;
        let read = (&mut self.reader)
            .take(frame_limit)
            .read_until(b'\n', &mut self.buffer)?;
        self.advance_offset(read)?;
        if self.buffer.last() == Some(&b'\n') {
            self.buffer.pop();
            if self.buffer.last() == Some(&b'\r') {
                self.buffer.pop();
            }
        } else if read as u64 == frame_limit {
            self.discard_line()?;
        } else {
            self.finished = true;
        }
        Ok(self.buffer.len() > limit)
    }

    fn discard_line(&mut self) -> io::Result<()> {
        loop {
            let available = self.reader.fill_buf()?;
            if available.is_empty() {
                self.finished = true;
                return Ok(());
            }
            let newline = available.iter().position(|&byte| byte == b'\n');
            let consumed = newline.map_or(available.len(), |index| index + 1);
            self.advance_offset(consumed)?;
            self.reader.consume(consumed);
            if newline.is_some() {
                return Ok(());
            }
        }
    }

    fn advance_offset(&mut self, bytes: usize) -> io::Result<()> {
        self.offset = self.offset.checked_add(bytes as u64).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "NDJSON stream offset overflow")
        })?;
        Ok(())
    }
}
