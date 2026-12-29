use ulp_core::{Input, Span};

use crate::index::{is_whitespace, IndexCursor};
use crate::scan::{Scanner, StringScanner};
use crate::strings::read_escape;
use crate::value::Entry;
use crate::{Error, ErrorKind, Options, ParseMode, Session};

#[derive(Clone, Copy)]
enum State {
    ArrayFirst,
    ArrayNext,
    ObjectFirst,
    ObjectNext,
}

pub(crate) struct Frame {
    index: usize,
    state: State,
}

struct Parser<'input, 'storage, S> {
    input: Input<'input>,
    tape: &'storage mut Vec<Entry>,
    frames: &'storage mut Vec<Frame>,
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
    let max_bytes = options.limits.max_bytes.min(u32::MAX as usize);
    if bytes.len() > max_bytes {
        return Err(Error {
            kind: ErrorKind::SizeLimit,
            span: Span::new(max_bytes, bytes.len()),
        });
    }

    let source = std::str::from_utf8(bytes).map_err(|error| Error {
        kind: ErrorKind::Utf8,
        span: Span::new(
            error.valid_up_to(),
            error
                .error_len()
                .map_or(bytes.len(), |len| error.valid_up_to() + len),
        ),
    })?;
    let tape = &mut session.tape;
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
        (ParseMode::Direct, Scanner::Scalar(scanner)) => {
            parse_document(bytes, options, tape, frames, scanner)?;
        }
        #[cfg(target_arch = "x86_64")]
        (ParseMode::Direct, Scanner::Avx2(scanner)) => {
            parse_document(bytes, options, tape, frames, scanner)?;
        }
    }
    Ok(source)
}

fn parse_document<S: Lexical>(
    bytes: &[u8],
    options: Options,
    tape: &mut Vec<Entry>,
    frames: &mut Vec<Frame>,
    scanner: S,
) -> Result<(), Error> {
    let mut parser = Parser {
        input: Input::new(bytes),
        tape,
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
                    parser.value()?;
                }
            }
            State::ArrayNext => {
                if !parser.close(b']') {
                    parser.expect(b',')?;
                    parser.whitespace();
                    parser.value()?;
                }
            }
            State::ObjectFirst => {
                if !parser.close(b'}') {
                    parser.frames.last_mut().unwrap().state = State::ObjectNext;
                    parser.member()?;
                }
            }
            State::ObjectNext => {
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
}

impl<S: StringScanner> Lexical for S {
    fn whitespace(&mut self, input: &mut Input<'_>) {
        input.take_while(is_whitespace);
    }

    fn string_run(&mut self, input: &mut Input<'_>) {
        input.take_prefix(|bytes| self.prefix(bytes));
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

impl<S: Lexical> Parser<'_, '_, S> {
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

    fn push(&mut self, start: usize, link: u32) -> usize {
        let index = self.tape.len();
        // Each tape entry owns at least one unique input byte.
        self.tape.push(Entry {
            start: start as u32,
            end: self.input.position() as u32,
            link,
        });
        index
    }

    fn open(&mut self, state: State) -> Result<(), Error> {
        if self.frames.len() >= self.max_depth {
            return Err(self.at(ErrorKind::DepthLimit));
        }
        let start = self.input.position();
        self.input.advance();
        let index = self.push(start, 0);
        self.frames.push(Frame { index, state });
        Ok(())
    }

    fn close(&mut self, delimiter: u8) -> bool {
        if !self.input.consume(delimiter) {
            return false;
        }
        let frame = self.frames.pop().unwrap();
        let next = self.tape.len() as u32;
        let entry = &mut self.tape[frame.index];
        entry.end = self.input.position() as u32;
        entry.link = next;
        true
    }

    fn value(&mut self) -> Result<(), Error> {
        let start = self.input.position();
        match self.input.peek() {
            Some(b'[') => return self.open(State::ArrayFirst),
            Some(b'{') => return self.open(State::ObjectFirst),
            Some(b'"') => return self.string(),
            Some(b'-' | b'0'..=b'9') => self.number()?,
            Some(b'n') => self.literal(b"null")?,
            Some(b'f') => self.literal(b"false")?,
            Some(b't') => self.literal(b"true")?,
            _ => return Err(self.unexpected()),
        }
        self.push(start, 0);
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
        self.string()?;
        self.whitespace();
        self.expect(b':')?;
        self.whitespace();
        self.value()
    }

    fn string(&mut self) -> Result<(), Error> {
        let start = self.input.position();
        self.expect(b'"')?;
        let mut escaped = false;
        loop {
            self.scanner.string_run(&mut self.input);
            match self.input.peek() {
                Some(b'"') => {
                    self.input.advance();
                    self.push(start, u32::from(escaped));
                    return Ok(());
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

    fn digits(&mut self) -> Result<(), Error> {
        let digits = self.input.take_while(|byte| byte.is_ascii_digit());
        if digits.start == digits.end {
            return Err(self.at(ErrorKind::Number));
        }
        Ok(())
    }

    fn number(&mut self) -> Result<(), Error> {
        self.input.consume(b'-');
        if self.input.consume(b'0') {
            if matches!(self.input.peek(), Some(b'0'..=b'9')) {
                return Err(self.at(ErrorKind::Number));
            }
        } else {
            self.digits()?;
        }
        if self.input.consume(b'.') {
            self.digits()?;
        }
        if matches!(self.input.peek(), Some(b'e' | b'E')) {
            self.input.advance();
            if matches!(self.input.peek(), Some(b'+' | b'-')) {
                self.input.advance();
            }
            self.digits()?;
        }
        Ok(())
    }
}
