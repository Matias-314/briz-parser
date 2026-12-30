use std::{borrow::Cow, fmt};

use ulp_core::Span;

use crate::strings::{decode, decoded_eq};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Null,
    Bool,
    Number,
    String,
    Array,
    Object,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerError {
    InvalidSyntax,
    AmbiguousKey,
}

impl fmt::Display for PointerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidSyntax => "invalid JSON Pointer syntax",
            Self::AmbiguousKey => "JSON Pointer matches a duplicate object key",
        })
    }
}

impl std::error::Error for PointerError {}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    pub start: u32,
    pub end: u32,
    /// Subtree end for containers, escape flag for strings, zero for other leaves.
    pub link: u32,
}

/// A lazy view of a validated value.
#[derive(Clone, Copy, Debug)]
pub struct Value<'input, 'tape> {
    source: &'input str,
    tape: &'tape [Entry],
    index: usize,
}

impl<'input, 'tape> Value<'input, 'tape> {
    pub(crate) fn new(source: &'input str, tape: &'tape [Entry], index: usize) -> Self {
        Self {
            source,
            tape,
            index,
        }
    }

    fn entry(self) -> Entry {
        self.tape[self.index]
    }

    fn first_byte(self) -> u8 {
        self.source.as_bytes()[self.entry().start as usize]
    }

    fn next_index(self) -> usize {
        // Leaf flags are at most 1; container links are their absolute subtree ends.
        (self.index + 1).max(self.entry().link as usize)
    }

    pub fn kind(self) -> Kind {
        match self.first_byte() {
            b'n' => Kind::Null,
            b'f' | b't' => Kind::Bool,
            b'-' | b'0'..=b'9' => Kind::Number,
            b'"' => Kind::String,
            b'[' => Kind::Array,
            b'{' => Kind::Object,
            _ => unreachable!("validated JSON value"),
        }
    }

    pub fn span(self) -> Span {
        let entry = self.entry();
        Span::new(entry.start as usize, entry.end as usize)
    }

    /// The original value, including string quotes and container delimiters.
    pub fn raw(self) -> &'input str {
        let span = self.span();
        &self.source[span.start..span.end]
    }

    pub fn as_bool(self) -> Option<bool> {
        match self.first_byte() {
            b'f' => Some(false),
            b't' => Some(true),
            _ => None,
        }
    }

    /// Borrows the string contents when they contain no escapes.
    pub fn as_str(self) -> Option<Cow<'input, str>> {
        if self.first_byte() != b'"' {
            return None;
        }
        Some(self.decoded_string())
    }

    fn string_content(self) -> &'input str {
        let raw = self.raw();
        &raw[1..raw.len() - 1]
    }

    fn decoded_string(self) -> Cow<'input, str> {
        let content = self.string_content();
        if self.entry().link == 0 {
            Cow::Borrowed(content)
        } else {
            Cow::Owned(decode(content))
        }
    }

    fn key_matches(self, name: &str) -> bool {
        let content = self.string_content();
        if self.entry().link == 0 {
            content == name
        } else {
            decoded_eq(content, name)
        }
    }

    /// Converts an integer lexeme if it fits the target type exactly.
    pub fn as_i64(self) -> Option<i64> {
        if self.kind() != Kind::Number {
            return None;
        }
        self.raw().parse().ok()
    }

    /// Converts an unsigned integer lexeme if it fits the target type exactly.
    pub fn as_u64(self) -> Option<u64> {
        if self.kind() != Kind::Number {
            return None;
        }
        self.raw().parse().ok()
    }

    /// Converts to a finite binary float. Use `raw` to retain exact decimal text.
    pub fn as_f64(self) -> Option<f64> {
        if self.kind() != Kind::Number {
            return None;
        }
        self.raw()
            .parse()
            .ok()
            .filter(|number: &f64| number.is_finite())
    }

    pub fn elements(self) -> Option<impl Iterator<Item = Self>> {
        if self.kind() != Kind::Array {
            return None;
        }
        let mut index = self.index + 1;
        let end = self.next_index();
        Some(std::iter::from_fn(move || {
            if index == end {
                return None;
            }
            let value = Self::new(self.source, self.tape, index);
            index = value.next_index();
            Some(value)
        }))
    }

    pub(crate) fn member_values(self) -> Option<impl Iterator<Item = (Self, Self)>> {
        if self.kind() != Kind::Object {
            return None;
        }
        let mut index = self.index + 1;
        let end = self.next_index();
        Some(std::iter::from_fn(move || {
            if index == end {
                return None;
            }
            let key = Self::new(self.source, self.tape, index);
            let value = Self::new(self.source, self.tape, index + 1);
            index = value.next_index();
            Some((key, value))
        }))
    }

    /// Visits all members in source order, including duplicates.
    pub fn members(self) -> Option<impl Iterator<Item = (Cow<'input, str>, Self)>> {
        Some(
            self.member_values()?
                .map(|(key, value)| (key.decoded_string(), value)),
        )
    }

    /// Returns the first member matching a decoded key.
    pub fn get(self, name: &str) -> Option<Self> {
        self.member_values()?
            .find(|(key, _)| key.key_matches(name))
            .map(|(_, value)| value)
    }

    /// Evaluates an RFC 6901 JSON Pointer string. An unresolved reference
    /// returns `None`. A matching duplicate object key is an error.
    pub fn pointer(self, pointer: &str) -> Result<Option<Self>, PointerError> {
        let mut current = self;
        for token in pointer_tokens(pointer)? {
            let next = match current.kind() {
                Kind::Object => {
                    let mut matches = current
                        .member_values()
                        .unwrap()
                        .filter(|(key, _)| key.key_matches(&token));
                    let first = matches.next().map(|(_, value)| value);
                    if matches.next().is_some() {
                        return Err(PointerError::AmbiguousKey);
                    }
                    first
                }
                Kind::Array => {
                    array_index(&token).and_then(|index| current.elements().unwrap().nth(index))
                }
                _ => None,
            };
            let Some(value) = next else {
                return Ok(None);
            };
            current = value;
        }
        Ok(Some(current))
    }
}

pub(crate) fn pointer_tokens(
    pointer: &str,
) -> Result<impl Iterator<Item = Cow<'_, str>>, PointerError> {
    let tokens = if pointer.is_empty() {
        None
    } else {
        let tokens = pointer
            .strip_prefix('/')
            .ok_or(PointerError::InvalidSyntax)?;
        if tokens
            .split('~')
            .skip(1)
            .any(|tail| !tail.starts_with(['0', '1']))
        {
            return Err(PointerError::InvalidSyntax);
        }
        Some(tokens)
    };
    Ok(tokens
        .into_iter()
        .flat_map(|tokens| tokens.split('/'))
        .map(|token| {
            if token.contains('~') {
                Cow::Owned(token.replace("~1", "/").replace("~0", "~"))
            } else {
                Cow::Borrowed(token)
            }
        }))
}

pub(crate) fn array_index(token: &str) -> Option<usize> {
    if token.is_empty()
        || (token.len() > 1 && token.starts_with('0'))
        || !token.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    token.parse().ok()
}

#[cfg(test)]
mod tests {
    use std::mem::size_of;

    use super::Entry;

    #[test]
    fn tape_uses_three_words_per_value() {
        assert_eq!(size_of::<Entry>(), 3 * size_of::<u32>());
    }
}
