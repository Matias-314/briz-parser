use std::io::{self, Write};

use crate::index::is_whitespace;
use crate::Value;

/// Writes a validated value without layout whitespace. Number and string
/// lexemes, member order and duplicate keys are preserved.
pub fn write_compact(value: Value<'_, '_>, output: impl Write) -> io::Result<()> {
    write_raw(value.raw().as_bytes(), &mut Formatter::new(output, false))
}

/// Writes a validated value with two spaces per nesting level and LF line
/// endings. Empty containers occupy one line and no final LF is appended.
pub fn write_pretty(value: Value<'_, '_>, output: impl Write) -> io::Result<()> {
    write_raw(value.raw().as_bytes(), &mut Formatter::new(output, true))
}

fn write_raw<W: Write>(bytes: &[u8], formatter: &mut Formatter<W>) -> io::Result<()> {
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, &byte) in bytes.iter().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else if byte == b'"' {
            quoted = true;
        } else {
            let punctuation =
                formatter.pretty && matches!(byte, b'{' | b'[' | b'}' | b']' | b':' | b',');
            if punctuation || is_whitespace(byte) {
                formatter.token(&bytes[start..index])?;
                if punctuation {
                    formatter.punctuation(byte)?;
                }
                start = index + 1;
            }
        }
    }
    formatter.token(&bytes[start..])
}

#[derive(PartialEq, Eq)]
enum PendingBreak {
    None,
    Open,
    Comma,
}

pub(crate) struct Formatter<W> {
    pub(crate) output: W,
    pretty: bool,
    depth: usize,
    pending: PendingBreak,
}

impl<W: Write> Formatter<W> {
    pub(crate) fn new(output: W, pretty: bool) -> Self {
        Self {
            output,
            pretty,
            depth: 0,
            pending: PendingBreak::None,
        }
    }

    pub(crate) fn token(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.start_token()?;
        self.output.write_all(bytes)
    }

    pub(crate) fn start_token(&mut self) -> io::Result<()> {
        if self.pending != PendingBreak::None {
            self.newline()?;
            self.pending = PendingBreak::None;
        }
        Ok(())
    }

    pub(crate) fn punctuation(&mut self, byte: u8) -> io::Result<()> {
        if !self.pretty {
            return self.output.write_all(&[byte]);
        }
        match byte {
            b'{' | b'[' => {
                self.start_token()?;
                self.output.write_all(&[byte])?;
                self.depth += 1;
                self.pending = PendingBreak::Open;
            }
            b'}' | b']' => {
                self.depth -= 1;
                if self.pending != PendingBreak::Open {
                    self.newline()?;
                }
                self.output.write_all(&[byte])?;
                self.pending = PendingBreak::None;
            }
            b',' => {
                self.output.write_all(b",")?;
                self.pending = PendingBreak::Comma;
            }
            b':' => self.output.write_all(b": ")?,
            _ => unreachable!("JSON punctuation"),
        }
        Ok(())
    }

    fn newline(&mut self) -> io::Result<()> {
        const SPACES: &[u8; 64] = &[b' '; 64];
        self.output.write_all(b"\n")?;
        let mut remaining = self.depth * 2;
        while remaining != 0 {
            let width = remaining.min(SPACES.len());
            self.output.write_all(&SPACES[..width])?;
            remaining -= width;
        }
        Ok(())
    }
}
