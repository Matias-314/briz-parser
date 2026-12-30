use std::{borrow::Cow, fmt};

use ulp_core::{Input, Span};

use crate::parser::{self, Output};
use crate::scan::Scanner;
use crate::strings::decoded_eq;
use crate::value::{array_index, pointer_tokens};
use crate::{Error, Options, PointerError, ScanBackend};

const MIN_REUSABLE_BYTES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectError {
    Json(Error),
    Pointer(PointerError),
}

impl fmt::Display for SelectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => error.fmt(formatter),
            Self::Pointer(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for SelectError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            Self::Pointer(error) => Some(error),
        }
    }
}

/// Validates the full JSON document and borrows the original text at an RFC 6901
/// pointer. Missing paths return `None`. JSON errors precede pointer errors.
pub fn select<'input>(
    bytes: &'input [u8],
    pointer: &str,
) -> Result<Option<&'input str>, SelectError> {
    select_with_backend(bytes, pointer, Options::default(), ScanBackend::Auto)
}

/// Like [select], with explicit parser options and CPU backend selection.
pub fn select_with_backend<'input>(
    bytes: &'input [u8],
    pointer: &str,
    options: Options,
    backend: ScanBackend,
) -> Result<Option<&'input str>, SelectError> {
    let scanner = Scanner::new(backend);
    let source = parser::validate_source(bytes, options, scanner).map_err(SelectError::Json)?;
    let tokens = pointer_tokens(pointer).map(|tokens| tokens.collect::<Vec<_>>());
    let mut output = Selection {
        source,
        tokens: tokens.as_deref().unwrap_or_default(),
        next: tokens.is_ok().then_some(0),
        found: None,
        ambiguous: false,
        object_tail: None,
    };
    parser::parse_direct(bytes, options, &mut output, &mut Vec::new(), scanner)
        .map_err(SelectError::Json)?;
    tokens
        .as_ref()
        .map_err(|error| SelectError::Pointer(*error))?;
    if output.ambiguous {
        return Err(SelectError::Pointer(PointerError::AmbiguousKey));
    }
    Ok(output.found.map(|span| &source[span.start..span.end]))
}

struct Selection<'source, 'tokens, 'pointer> {
    source: &'source str,
    tokens: &'tokens [Cow<'pointer, str>],
    next: Option<usize>,
    found: Option<Span>,
    ambiguous: bool,
    object_tail: Option<(usize, Span)>,
}

struct Container {
    path: Option<usize>,
    start: usize,
    remaining: Option<usize>,
    // The last element start for arrays and the first member separator for objects.
    checkpoint: usize,
    matched_key: bool,
    array: bool,
}

impl Output for Selection<'_, '_, '_> {
    type Container = Container;

    fn open(&mut self, start: usize, _: usize, array: bool) -> Container {
        let path = self.next.take();
        let remaining = if array {
            path.and_then(|index| self.tokens.get(index))
                .and_then(|token| array_index(token))
        } else {
            None
        };
        Container {
            path,
            start,
            remaining,
            checkpoint: 0,
            matched_key: false,
            array,
        }
    }

    fn close(&mut self, container: Container, end: usize, depth: usize) {
        if container.path == Some(self.tokens.len()) {
            self.found = Some(Span::new(container.start, end));
        }
        let start = container.checkpoint;
        if !container.array && start != 0 && end - start >= MIN_REUSABLE_BYTES {
            self.object_tail = Some((depth, Span::new(start, end)));
        }
    }

    fn object_tail(&mut self, container: &mut Container, input: &mut Input<'_>, depth: usize) {
        if container.path.is_some() || container.checkpoint != 0 || input.peek() != Some(b',') {
            return;
        }
        container.checkpoint = input.position();
        if let Some((validated_depth, span)) = self.object_tail {
            if depth == validated_depth {
                // This suffix starts between members of a completed object.
                // An exact match validates the remaining members at the same
                // depth. Leave the closing brace for the shared grammar.
                let suffix = &self.source.as_bytes()[span.start..span.end];
                input.take_prefix(|bytes| {
                    if bytes.starts_with(suffix) {
                        suffix.len() - 1
                    } else {
                        0
                    }
                });
            }
        }
    }

    fn key(&mut self, container: &mut Container, start: usize, end: usize, escaped: bool) {
        self.next = container.path.and_then(|index| {
            let expected = self.tokens.get(index)?;
            let content = &self.source[start + 1..end - 1];
            let matches = if escaped {
                decoded_eq(content, expected)
            } else {
                content == expected
            };
            if !matches {
                return None;
            }
            if container.matched_key {
                self.ambiguous = true;
                return None;
            }
            container.matched_key = true;
            Some(index + 1)
        });
    }

    fn element(&mut self, container: &mut Container, start: usize) {
        container.checkpoint = start;
        self.next = if container.remaining == Some(0) {
            container.remaining = None;
            container.path.map(|index| index + 1)
        } else {
            container.remaining = container.remaining.map(|left| left - 1);
            None
        };
    }

    fn leaf(&mut self, start: usize, end: usize, _: bool) {
        if self.next.take() == Some(self.tokens.len()) {
            self.found = Some(Span::new(start, end));
        }
    }

    fn skip_elements(&self, container: &Container) -> usize {
        container.remaining.unwrap_or(usize::MAX)
    }

    fn skipped_elements(&mut self, container: &mut Container, count: usize) {
        if let Some(remaining) = &mut container.remaining {
            *remaining -= count;
        }
    }

    fn repeated_elements(
        &self,
        container: &Container,
        input: &mut Input<'_>,
        limit: usize,
    ) -> usize {
        let start = container.checkpoint;
        let end = input.position();
        let width = end - start;
        // The preceding element was validated at this same depth, as was its
        // separator. Exact copies can be consumed up to the selected element.
        // Small values cost less to parse than to compare here.
        if start == 0 || width < MIN_REUSABLE_BYTES {
            return 0;
        }
        let pattern = &self.source.as_bytes()[start..end];
        let span = input.take_prefix(|bytes| {
            bytes
                .chunks_exact(width)
                .take(limit)
                .take_while(|chunk| *chunk == pattern)
                .count()
                * width
        });
        (span.end - span.start) / width
    }
}
