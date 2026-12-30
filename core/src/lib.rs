//! Byte-oriented input, resource limits and diagnostics shared by ULP engines.
#![forbid(unsafe_code)]

/// A half-open interval of absolute byte offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

/// One-based line and byte column, with LF as the line delimiter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    pub line: usize,
    pub column: usize,
}

impl Location {
    pub fn at(bytes: &[u8], offset: usize) -> Option<Self> {
        let mut location = Self { line: 1, column: 1 };
        for &byte in bytes.get(..offset)? {
            if byte == b'\n' {
                location.line += 1;
                location.column = 1;
            } else {
                location.column += 1;
            }
        }
        Some(location)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_bytes: usize,
    pub max_depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bytes: u32::MAX as usize,
            max_depth: 256,
        }
    }
}

/// A scalar cursor over an immutable byte slice.
pub struct Input<'a> {
    remaining: &'a [u8],
    position: usize,
}

impl<'a> Input<'a> {
    #[inline]
    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            remaining: bytes,
            position: 0,
        }
    }

    #[inline]
    pub fn position(&self) -> usize {
        self.position
    }

    #[inline]
    pub fn peek(&self) -> Option<u8> {
        self.remaining.first().copied()
    }

    #[inline]
    pub fn advance(&mut self) -> Option<u8> {
        let (&byte, tail) = self.remaining.split_first()?;
        self.remaining = tail;
        self.position += 1;
        Some(byte)
    }

    #[inline]
    pub fn consume(&mut self, byte: u8) -> bool {
        match self.remaining.split_first() {
            Some((&first, tail)) if first == byte => {
                self.remaining = tail;
                self.position += 1;
                true
            }
            _ => false,
        }
    }

    #[inline]
    pub fn consume_prefix(&mut self, prefix: &[u8]) -> bool {
        let Some(tail) = self.remaining.strip_prefix(prefix) else {
            return false;
        };
        self.remaining = tail;
        self.position += prefix.len();
        true
    }

    pub fn take_while(&mut self, predicate: impl Fn(u8) -> bool) -> Span {
        self.take_prefix(|bytes| bytes.iter().take_while(|&&byte| predicate(byte)).count())
    }

    /// Advances by a scanner's prefix length, which must fit the remaining input.
    pub fn take_prefix(&mut self, scan: impl FnOnce(&[u8]) -> usize) -> Span {
        let start = self.position;
        let len = scan(self.remaining);
        self.remaining = &self.remaining[len..];
        self.position += len;
        Span::new(start, self.position)
    }
}
