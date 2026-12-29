use std::{borrow::Cow, fmt};

use ulp_core::Span;

use crate::strings::decode;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tag {
    Null,
    False,
    True,
    Number,
    String,
    EscapedString,
    Array,
    Object,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    pub start: u32,
    pub end: u32,
    /// Index of the first entry after this subtree.
    pub next: u32,
    pub tag: Tag,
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

    pub fn kind(self) -> Kind {
        match self.entry().tag {
            Tag::Null => Kind::Null,
            Tag::False | Tag::True => Kind::Bool,
            Tag::Number => Kind::Number,
            Tag::String | Tag::EscapedString => Kind::String,
            Tag::Array => Kind::Array,
            Tag::Object => Kind::Object,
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
        match self.entry().tag {
            Tag::False => Some(false),
            Tag::True => Some(true),
            _ => None,
        }
    }

    /// Borrows the string contents when they contain no escapes.
    pub fn as_str(self) -> Option<Cow<'input, str>> {
        let tag = self.entry().tag;
        if !matches!(tag, Tag::String | Tag::EscapedString) {
            return None;
        }
        let raw = self.raw();
        let content = &raw[1..raw.len() - 1];
        Some(if tag == Tag::String {
            Cow::Borrowed(content)
        } else {
            Cow::Owned(decode(content))
        })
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
        let end = self.entry().next as usize;
        Some(std::iter::from_fn(move || {
            if index == end {
                return None;
            }
            let value = Self::new(self.source, self.tape, index);
            index = value.entry().next as usize;
            Some(value)
        }))
    }

    /// Visits all members in source order, including duplicates.
    pub fn members(self) -> Option<impl Iterator<Item = (Cow<'input, str>, Self)>> {
        if self.kind() != Kind::Object {
            return None;
        }
        let mut index = self.index + 1;
        let end = self.entry().next as usize;
        Some(std::iter::from_fn(move || {
            if index == end {
                return None;
            }
            let key = Self::new(self.source, self.tape, index)
                .as_str()
                .expect("validated object key");
            let value = Self::new(self.source, self.tape, index + 1);
            index = value.entry().next as usize;
            Some((key, value))
        }))
    }

    /// Returns the first member matching a decoded key.
    pub fn get(self, name: &str) -> Option<Self> {
        self.members()?
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }

    /// Evaluates an RFC 6901 JSON Pointer string. An unresolved reference
    /// returns `None`. A matching duplicate object key is an error.
    pub fn pointer(self, pointer: &str) -> Result<Option<Self>, PointerError> {
        if pointer.is_empty() {
            return Ok(Some(self));
        }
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

        let mut current = self;
        for token in tokens.split('/') {
            let token = if token.contains('~') {
                Cow::Owned(token.replace("~1", "/").replace("~0", "~"))
            } else {
                Cow::Borrowed(token)
            };
            let next = match current.kind() {
                Kind::Object => {
                    let mut matches = current.members().unwrap().filter(|(key, _)| key == &token);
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

fn array_index(token: &str) -> Option<usize> {
    if token.is_empty()
        || (token.len() > 1 && token.starts_with('0'))
        || !token.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    token.parse().ok()
}
