use ulp_core::{Input, Span};

use crate::{Error, ErrorKind};

fn error_at(input: &Input<'_>, kind: ErrorKind) -> Error {
    let start = input.position();
    Error {
        kind,
        span: Span::new(start, start + usize::from(input.peek().is_some())),
    }
}

fn hex_quad(input: &mut Input<'_>) -> Result<u16, Error> {
    let mut value = 0;
    for _ in 0..4 {
        let digit = match input.peek() {
            Some(byte @ b'0'..=b'9') => byte - b'0',
            Some(byte @ b'a'..=b'f') => byte - b'a' + 10,
            Some(byte @ b'A'..=b'F') => byte - b'A' + 10,
            _ => return Err(error_at(input, ErrorKind::UnicodeEscape)),
        };
        input.advance();
        value = (value << 4) | u16::from(digit);
    }
    Ok(value)
}

/// Parse an escape after the caller consumes the backslash.
pub(crate) fn read_escape(input: &mut Input<'_>) -> Result<char, Error> {
    let escape = error_at(input, ErrorKind::Escape);
    let character = match input.advance() {
        Some(b'"') => '"',
        Some(b'\\') => '\\',
        Some(b'/') => '/',
        Some(b'b') => '\u{0008}',
        Some(b'f') => '\u{000c}',
        Some(b'n') => '\n',
        Some(b'r') => '\r',
        Some(b't') => '\t',
        Some(b'u') => {
            let first_start = input.position();
            let first = hex_quad(input)?;
            let scalar = match first {
                0xd800..=0xdbff => {
                    if !input.consume_prefix(b"\\u") {
                        return Err(Error {
                            kind: ErrorKind::UnicodeEscape,
                            span: Span::new(first_start, first_start + 4),
                        });
                    }
                    let low_start = input.position();
                    let low = hex_quad(input)?;
                    if !(0xdc00..=0xdfff).contains(&low) {
                        return Err(Error {
                            kind: ErrorKind::UnicodeEscape,
                            span: Span::new(low_start, low_start + 4),
                        });
                    }
                    0x10000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(low) - 0xdc00)
                }
                0xdc00..=0xdfff => {
                    return Err(Error {
                        kind: ErrorKind::UnicodeEscape,
                        span: Span::new(first_start, first_start + 4),
                    })
                }
                _ => u32::from(first),
            };
            char::from_u32(scalar).expect("validated Unicode scalar")
        }
        _ => return Err(escape),
    };
    Ok(character)
}

pub(crate) fn decode(content: &str) -> String {
    let mut decoded = String::with_capacity(content.len());
    let mut input = Input::new(content.as_bytes());
    loop {
        let chunk = input.take_while(|byte| byte != b'\\');
        decoded.push_str(&content[chunk.start..chunk.end]);
        if !input.consume(b'\\') {
            return decoded;
        }
        decoded.push(read_escape(&mut input).expect("validated JSON string"));
    }
}

pub(crate) fn decoded_eq(content: &str, mut expected: &str) -> bool {
    let mut input = Input::new(content.as_bytes());
    loop {
        let chunk = input.take_while(|byte| byte != b'\\');
        let Some(rest) = expected.strip_prefix(&content[chunk.start..chunk.end]) else {
            return false;
        };
        if !input.consume(b'\\') {
            return rest.is_empty();
        }
        let escaped = read_escape(&mut input).expect("validated JSON string");
        let Some(rest) = rest.strip_prefix(escaped) else {
            return false;
        };
        expected = rest;
    }
}
