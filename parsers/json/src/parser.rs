use ulp_core::{Input, Span};

use crate::index::{is_whitespace, IndexCursor};
use crate::scan::{Scanner, StringScanner};
use crate::strings::read_escape;
use crate::utf8;
use crate::value::Entry;
use crate::{Error, ErrorKind, Options, ParseMode, Session};

#[derive(Clone, Copy)]
enum State {
    ArrayFirst,
    ArrayNext,
    ObjectFirst,
    ObjectNext,
}

pub(crate) struct Frame<T = usize> {
    output: T,
    state: State,
}

pub(crate) trait Output {
    type Container;
    fn open(&mut self, start: usize, end: usize, array: bool) -> Self::Container;
    fn close(&mut self, container: Self::Container, end: usize, depth: usize);
    fn key(&mut self, container: &mut Self::Container, start: usize, end: usize, escaped: bool);
    fn element(&mut self, _container: &mut Self::Container, _start: usize, _object: bool) {}
    fn leaf(&mut self, start: usize, end: usize, escaped: bool);
    fn object_tail(
        &mut self,
        _container: &mut Self::Container,
        _input: &mut Input<'_>,
        _depth: usize,
    ) {
    }
    fn skip_elements(&self, _container: &Self::Container) -> usize {
        0
    }
    fn skipped_elements(&mut self, _container: &mut Self::Container, _count: usize) {}
    fn repeated_elements(
        &mut self,
        _container: &mut Self::Container,
        _input: &mut Input<'_>,
        _limit: usize,
    ) -> usize {
        0
    }
}

impl Output for Vec<Entry> {
    type Container = usize;
    fn open(&mut self, start: usize, end: usize, _: bool) -> usize {
        let index = self.len();
        self.leaf(start, end, false);
        index
    }
    fn close(&mut self, container: usize, end: usize, _: usize) {
        let next = self.len() as u32;
        self[container].end = end as u32;
        self[container].link = next;
    }
    fn key(&mut self, _: &mut usize, start: usize, end: usize, escaped: bool) {
        self.leaf(start, end, escaped);
    }
    fn leaf(&mut self, start: usize, end: usize, escaped: bool) {
        self.push(Entry {
            start: start as u32,
            end: end as u32,
            link: u32::from(escaped),
        });
    }
}

impl Output for () {
    type Container = ();

    fn open(&mut self, _: usize, _: usize, _: bool) {}
    fn close(&mut self, _: (), _: usize, _: usize) {}
    fn key(&mut self, _: &mut (), _: usize, _: usize, _: bool) {}
    fn leaf(&mut self, _: usize, _: usize, _: bool) {}

    fn skip_elements(&self, _: &()) -> usize {
        usize::MAX
    }
}

struct Parser<'input, 'storage, S, O: Output> {
    input: Input<'input>,
    output: &'storage mut O,
    frames: &'storage mut Vec<Frame<O::Container>>,
    max_depth: usize,
    scanner: S,
}

pub(crate) fn parse_into<'input>(
    bytes: &'input [u8],
    options: Options,
    session: &mut Session,
) -> Result<&'input str, Error> {
    session.tape.clear();
    session.frames.clear();
    let source = validate_source(bytes, options, session.scanner)?;
    let tape = &mut session.tape;
    if tape.capacity() == 0 && bytes.len() >= 16 * 1024 {
        tape.reserve(tape_capacity_hint(bytes));
    }
    let frames = &mut session.frames;
    match (session.mode, session.scanner) {
        (ParseMode::Indexed, scanner) => {
            scanner.build_index(bytes, &mut session.index);
            parse_document(
                bytes,
                options,
                tape,
                frames,
                IndexCursor::new(&session.index),
            )?;
        }
        (ParseMode::Direct, scanner) => parse_direct(bytes, options, tape, frames, scanner)?,
    }
    Ok(source)
}

fn tape_capacity_hint(bytes: &[u8]) -> usize {
    const SAMPLE: usize = 512;
    const MAX_ENTRIES: u64 = 256 * 1024;
    let mut separators = 0u64;
    let mut quoted = false;
    let mut escaped = false;
    for &byte in &bytes[..SAMPLE] {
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
        } else if matches!(byte, b'{' | b'[' | b':' | b',') {
            separators += 1;
        }
    }
    // Estimate tape entries from the initial structure. The bounded hint
    // avoids repeated growth on dense inputs and remains cheap to overestimate.
    (separators * bytes.len() as u64 / SAMPLE as u64).min(MAX_ENTRIES) as usize
}

pub(crate) fn validate_source(
    bytes: &[u8],
    options: Options,
    scanner: Scanner,
) -> Result<&str, Error> {
    let max_bytes = options.limits.max_bytes.min(u32::MAX as usize);
    if bytes.len() > max_bytes {
        return Err(Error {
            kind: ErrorKind::SizeLimit,
            span: Span::new(max_bytes, bytes.len()),
        });
    }

    utf8::validate(bytes, scanner).map_err(|span| Error {
        kind: ErrorKind::Utf8,
        span,
    })
}

pub(crate) fn parse_direct<O: Output>(
    bytes: &[u8],
    options: Options,
    output: &mut O,
    frames: &mut Vec<Frame<O::Container>>,
    scanner: Scanner,
) -> Result<(), Error> {
    match scanner {
        Scanner::Scalar(scanner) => parse_document(bytes, options, output, frames, scanner),
        #[cfg(target_arch = "x86_64")]
        Scanner::Avx2(scanner) => parse_document(bytes, options, output, frames, scanner),
        #[cfg(target_arch = "aarch64")]
        Scanner::Neon(scanner) => parse_document(bytes, options, output, frames, scanner),
    }
}

fn parse_document<S: Lexical, O: Output>(
    bytes: &[u8],
    options: Options,
    output: &mut O,
    frames: &mut Vec<Frame<O::Container>>,
    scanner: S,
) -> Result<(), Error> {
    let mut parser = Parser {
        input: Input::new(bytes),
        output,
        frames,
        max_depth: options.limits.max_depth,
        scanner,
    };
    if parser.input.consume_prefix(b"\xef\xbb\xbf") && !options.allow_bom {
        return Err(Error {
            kind: ErrorKind::Bom,
            span: Span::new(0, 3),
        });
    }
    parser.whitespace();
    parser.value()?;
    while let Some(frame) = parser.frames.last() {
        let state = frame.state;
        parser.whitespace();
        match state {
            State::ArrayFirst => {
                if !parser.close(b']') {
                    parser.frames.last_mut().unwrap().state = State::ArrayNext;
                    parser.element()?;
                }
            }
            State::ArrayNext => {
                if !parser.close(b']') {
                    parser.expect(b',')?;
                    parser.whitespace();
                    parser.element()?;
                }
            }
            State::ObjectFirst => {
                if !parser.close(b'}') {
                    parser.frames.last_mut().unwrap().state = State::ObjectNext;
                    parser.member()?;
                }
            }
            State::ObjectNext => {
                let depth = parser.frames.len() - 1;
                let frame = parser.frames.last_mut().unwrap();
                parser
                    .output
                    .object_tail(&mut frame.output, &mut parser.input, depth);
                if !parser.close(b'}') {
                    parser.expect(b',')?;
                    parser.whitespace();
                    parser.member()?;
                }
            }
        }
    }
    parser.whitespace();
    if parser.input.peek().is_some() {
        return Err(parser.at(ErrorKind::TrailingContent));
    }
    Ok(())
}

trait Lexical {
    fn whitespace(&mut self, input: &mut Input<'_>);
    fn string_run(&mut self, input: &mut Input<'_>);
    fn digit_pairs(&self, _: &mut Input<'_>, _: usize) -> usize {
        0
    }
}

impl<S: StringScanner> Lexical for S {
    fn whitespace(&mut self, input: &mut Input<'_>) {
        if input.peek().is_some_and(is_whitespace) {
            input.take_while(is_whitespace);
        }
    }

    fn string_run(&mut self, input: &mut Input<'_>) {
        input.take_prefix(|bytes| self.prefix(bytes));
    }
    fn digit_pairs(&self, input: &mut Input<'_>, limit: usize) -> usize {
        let span = input.take_prefix(|bytes| {
            let len = bytes.len().min(limit.saturating_mul(2));
            if bytes.get(1) == Some(&b',') {
                StringScanner::digit_pairs(*self, &bytes[..len])
            } else {
                0
            }
        });
        (span.end - span.start) / 2
    }
}

impl Lexical for IndexCursor<'_> {
    fn whitespace(&mut self, input: &mut Input<'_>) {
        // A malformed atom can stop mid-run, so inspect the current byte first.
        if input.peek().is_some_and(is_whitespace) {
            self.string_run(input);
        }
    }

    fn string_run(&mut self, input: &mut Input<'_>) {
        let position = input.position();
        input.take_prefix(|bytes| self.prefix(position, bytes.len()));
    }
}

impl<S: Lexical, O: Output> Parser<'_, '_, S, O> {
    fn whitespace(&mut self) {
        self.scanner.whitespace(&mut self.input);
    }

    fn at(&self, kind: ErrorKind) -> Error {
        let start = self.input.position();
        let end = start + usize::from(self.input.peek().is_some());
        Error {
            kind,
            span: Span::new(start, end),
        }
    }

    fn unexpected(&self) -> Error {
        if self.input.peek().is_some() {
            self.at(ErrorKind::UnexpectedToken)
        } else {
            self.at(ErrorKind::UnexpectedEof)
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), Error> {
        if self.input.consume(byte) {
            Ok(())
        } else {
            Err(self.unexpected())
        }
    }

    fn element(&mut self) -> Result<(), Error> {
        let frame = self.frames.last_mut().unwrap();
        let limit = self.output.skip_elements(&frame.output);
        if limit != 0 {
            // Both scans consume complete values and separators. The state
            // machine still requires a value after the last comma.
            let mut count = if matches!(self.input.peek(), Some(b'0'..=b'9')) {
                self.scanner.digit_pairs(&mut self.input, limit)
            } else {
                0
            };
            if count == 0 {
                count = self
                    .output
                    .repeated_elements(&mut frame.output, &mut self.input, limit);
            }
            if count != 0 {
                self.output.skipped_elements(&mut frame.output, count);
                self.whitespace();
            }
        }
        let frame = self.frames.last_mut().unwrap();
        self.output.element(
            &mut frame.output,
            self.input.position(),
            self.input.peek() == Some(b'{'),
        );
        self.value()
    }

    fn open(&mut self, state: State) -> Result<(), Error> {
        if self.frames.len() >= self.max_depth {
            return Err(self.at(ErrorKind::DepthLimit));
        }
        let start = self.input.position();
        self.input.advance();
        let output = self.output.open(
            start,
            self.input.position(),
            matches!(state, State::ArrayFirst),
        );
        self.frames.push(Frame { output, state });
        Ok(())
    }

    fn close(&mut self, delimiter: u8) -> bool {
        if !self.input.consume(delimiter) {
            return false;
        }
        let frame = self.frames.pop().unwrap();
        self.output
            .close(frame.output, self.input.position(), self.frames.len());
        true
    }

    fn value(&mut self) -> Result<(), Error> {
        let start = self.input.position();
        let escaped = match self.input.peek() {
            Some(b'[') => return self.open(State::ArrayFirst),
            Some(b'{') => return self.open(State::ObjectFirst),
            Some(b'"') => self.string()?,
            Some(b'-' | b'0'..=b'9') => {
                self.number()?;
                false
            }
            Some(b'n') => {
                self.literal(b"null")?;
                false
            }
            Some(b'f') => {
                self.literal(b"false")?;
                false
            }
            Some(b't') => {
                self.literal(b"true")?;
                false
            }
            _ => return Err(self.unexpected()),
        };
        self.output.leaf(start, self.input.position(), escaped);
        Ok(())
    }

    fn literal(&mut self, expected: &[u8]) -> Result<(), Error> {
        if self.input.consume_prefix(expected) {
            return Ok(());
        }
        // Report the first mismatching byte, including EOF.
        for &byte in expected {
            self.expect(byte)?;
        }
        Ok(())
    }

    fn member(&mut self) -> Result<(), Error> {
        let start = self.input.position();
        let escaped = self.string()?;
        let frame = self.frames.last_mut().unwrap();
        self.output
            .key(&mut frame.output, start, self.input.position(), escaped);
        self.whitespace();
        self.expect(b':')?;
        self.whitespace();
        self.value()
    }

    fn string(&mut self) -> Result<bool, Error> {
        self.expect(b'"')?;
        let mut escaped = false;
        loop {
            self.scanner.string_run(&mut self.input);
            match self.input.peek() {
                Some(b'"') => {
                    self.input.advance();
                    return Ok(escaped);
                }
                Some(b'\\') => {
                    self.input.advance();
                    read_escape(&mut self.input)?;
                    escaped = true;
                }
                Some(_) => return Err(self.at(ErrorKind::ControlCharacter)),
                None => return Err(self.at(ErrorKind::UnexpectedEof)),
            }
        }
    }

    fn number(&mut self) -> Result<(), Error> {
        let mut complete = false;
        self.input.take_prefix(|bytes| {
            let (length, valid) = number_prefix(bytes);
            complete = valid;
            length
        });
        if complete {
            Ok(())
        } else {
            Err(self.at(ErrorKind::Number))
        }
    }
}

// Return the first byte after the number or the original diagnostic position.
fn number_prefix(bytes: &[u8]) -> (usize, bool) {
    let mut end = usize::from(bytes.first() == Some(&b'-'));
    if bytes.get(end) == Some(&b'0') {
        end += 1;
        if matches!(bytes.get(end), Some(b'0'..=b'9')) {
            return (end, false);
        }
    } else if !number_digits(bytes, &mut end) {
        return (end, false);
    }
    if bytes.get(end) == Some(&b'.') {
        end += 1;
        if !number_digits(bytes, &mut end) {
            return (end, false);
        }
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        end += 1;
        end += usize::from(matches!(bytes.get(end), Some(b'+' | b'-')));
        if !number_digits(bytes, &mut end) {
            return (end, false);
        }
    }
    (end, true)
}

fn number_digits(bytes: &[u8], end: &mut usize) -> bool {
    let count = bytes[*end..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    *end += count;
    count != 0
}
