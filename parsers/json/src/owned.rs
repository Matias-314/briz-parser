use std::{
    borrow::Cow,
    fmt,
    io::{self, Write},
    str::FromStr,
};

use ulp_core::Span;

use crate::value::{array_index, pointer_tokens};
use crate::writer::Formatter;
use crate::{parse, Error, ErrorKind, Kind, PointerError, Value};

/// An exact, validated JSON number lexeme.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Number(Box<str>);

impl Number {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for Number {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let document = parse(text.as_bytes())?;
        let value = document.root();
        if value.kind() != Kind::Number {
            return Err(Error {
                kind: ErrorKind::Number,
                span: value.span(),
            });
        }
        Ok(Self(value.raw().into()))
    }
}

impl fmt::Display for Number {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

macro_rules! number_from_int {
    ($($ty:ty),+) => {$(
        impl From<$ty> for Number {
            fn from(value: $ty) -> Self {
                Self(value.to_string().into_boxed_str())
            }
        }
    )+};
}

number_from_int!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);

/// An editable JSON tree independent of its source buffer. Object members
/// retain their order and may include duplicate keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnedValue {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<OwnedValue>),
    Object(Vec<(String, OwnedValue)>),
}

/// Parses a complete document and copies its root into an editable tree.
pub fn parse_owned(bytes: &[u8]) -> Result<OwnedValue, Error> {
    parse(bytes).map(|document| document.root().into())
}

impl From<Value<'_, '_>> for OwnedValue {
    fn from(value: Value<'_, '_>) -> Self {
        match value.kind() {
            Kind::Null => Self::Null,
            Kind::Bool => Self::Bool(value.as_bool().unwrap()),
            Kind::Number => Self::Number(Number(value.raw().into())),
            Kind::String => Self::String(value.as_str().unwrap().into_owned()),
            Kind::Array => Self::Array(value.elements().unwrap().map(Self::from).collect()),
            Kind::Object => Self::Object(
                value
                    .members()
                    .unwrap()
                    .map(|(key, value)| (key.into_owned(), Self::from(value)))
                    .collect(),
            ),
        }
    }
}

impl OwnedValue {
    /// Resolves an RFC 6901 pointer. Multiple matching keys are ambiguous.
    pub fn pointer(&self, pointer: &str) -> Result<Option<&Self>, PointerError> {
        self.at(&pointer_tokens(pointer)?.collect::<Vec<_>>())
    }

    pub fn pointer_mut(&mut self, pointer: &str) -> Result<Option<&mut Self>, PointerError> {
        self.at_mut(&pointer_tokens(pointer)?.collect::<Vec<_>>())
    }

    pub(crate) fn at(&self, path: &[Cow<'_, str>]) -> Result<Option<&Self>, PointerError> {
        let mut value = self;
        for token in path {
            let next = match value {
                Self::Array(items) => array_index(token).and_then(|index| items.get(index)),
                Self::Object(members) => {
                    member_index(members, token)?.map(|index| &members[index].1)
                }
                _ => None,
            };
            let Some(next) = next else { return Ok(None) };
            value = next;
        }
        Ok(Some(value))
    }

    pub(crate) fn at_mut(
        &mut self,
        path: &[Cow<'_, str>],
    ) -> Result<Option<&mut Self>, PointerError> {
        let mut value = self;
        for token in path {
            let next = match value {
                Self::Array(items) => array_index(token).and_then(|index| items.get_mut(index)),
                Self::Object(members) => {
                    member_index(members, token)?.map(|index| &mut members[index].1)
                }
                _ => None,
            };
            let Some(next) = next else { return Ok(None) };
            value = next;
        }
        Ok(Some(value))
    }

    /// Writes compact JSON, escaping strings as required by the grammar.
    pub fn write_compact(&self, output: impl Write) -> io::Result<()> {
        self.write(Formatter::new(output, false))
    }

    /// Writes JSON with two spaces per level and no final LF.
    pub fn write_pretty(&self, output: impl Write) -> io::Result<()> {
        self.write(Formatter::new(output, true))
    }

    fn write<W: Write>(&self, mut formatter: Formatter<W>) -> io::Result<()> {
        let mut next = Some(self);
        let mut stack = Vec::new();
        loop {
            if let Some(value) = next.take() {
                match value {
                    Self::Null => formatter.token(b"null")?,
                    Self::Bool(value) => {
                        formatter.token(if *value { b"true" } else { b"false" })?
                    }
                    Self::Number(number) => formatter.token(number.as_str().as_bytes())?,
                    Self::String(string) => write_string(&mut formatter, string)?,
                    Self::Array(items) => {
                        formatter.punctuation(b'[')?;
                        stack.push((true, Children::Array(items.iter())));
                    }
                    Self::Object(members) => {
                        formatter.punctuation(b'{')?;
                        stack.push((true, Children::Object(members.iter())));
                    }
                }
            }
            let Some((first, children)) = stack.last_mut() else {
                return Ok(());
            };
            let (item, close) = match children {
                Children::Array(items) => (items.next().map(|item| (None, item)), b']'),
                Children::Object(members) => {
                    (members.next().map(|(key, item)| (Some(key), item)), b'}')
                }
            };
            if let Some((key, item)) = item {
                if !*first {
                    formatter.punctuation(b',')?;
                }
                *first = false;
                if let Some(key) = key {
                    write_string(&mut formatter, key)?;
                    formatter.punctuation(b':')?;
                }
                next = Some(item);
            } else {
                formatter.punctuation(close)?;
                stack.pop();
            }
        }
    }
}

enum Children<'a> {
    Array(std::slice::Iter<'a, OwnedValue>),
    Object(std::slice::Iter<'a, (String, OwnedValue)>),
}

pub(crate) fn member_index(
    members: &[(String, OwnedValue)],
    key: &str,
) -> Result<Option<usize>, PointerError> {
    let mut matches = members
        .iter()
        .enumerate()
        .filter(|(_, (name, _))| name == key);
    let first = matches.next().map(|(index, _)| index);
    if matches.next().is_some() {
        return Err(PointerError::AmbiguousKey);
    }
    Ok(first)
}

fn write_string<W: Write>(formatter: &mut Formatter<W>, text: &str) -> io::Result<()> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    formatter.start_token()?;
    let output = &mut formatter.output;
    output.write_all(b"\"")?;
    let bytes = text.as_bytes();
    let mut start = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        let unicode;
        let escape: &[u8] = match byte {
            b'"' => b"\\\"",
            b'\\' => b"\\\\",
            b'\n' => b"\\n",
            b'\r' => b"\\r",
            b'\t' => b"\\t",
            0x08 => b"\\b",
            0x0c => b"\\f",
            0..=0x1f => {
                unicode = [
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    HEX[(byte >> 4) as usize],
                    HEX[(byte & 15) as usize],
                ];
                &unicode
            }
            _ => continue,
        };
        output.write_all(&bytes[start..index])?;
        output.write_all(escape)?;
        start = index + 1;
    }
    output.write_all(&bytes[start..])?;
    output.write_all(b"\"")
}
