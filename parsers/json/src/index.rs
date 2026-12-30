/// A nonempty block of candidate positions in a 32-byte input range.
#[derive(Clone, Copy)]
pub(crate) struct CandidateBlock {
    start: u32,
    marks: u32,
}

impl CandidateBlock {
    fn append(blocks: &mut Vec<Self>, start: usize, marks: u32) {
        if marks != 0 {
            blocks.push(Self {
                start: start as u32,
                marks,
            });
        }
    }
}

/// Candidate blocks in source order. Grammar and errors stay in the parser.
pub(crate) struct IndexCursor<'index> {
    remaining: &'index [CandidateBlock],
}

impl<'index> IndexCursor<'index> {
    pub(crate) fn new(blocks: &'index [CandidateBlock]) -> Self {
        Self { remaining: blocks }
    }

    pub(crate) fn prefix(&mut self, position: usize, remaining_bytes: usize) -> usize {
        while let Some((&block, rest)) = self.remaining.split_first() {
            let start = block.start as usize;
            let skip = position.saturating_sub(start);
            if skip < 32 {
                let suffix = block.marks >> skip;
                if suffix != 0 {
                    return start + skip + suffix.trailing_zeros() as usize - position;
                }
            }
            self.remaining = rest;
        }
        remaining_bytes
    }
}

pub(crate) fn is_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\r' | b'\n' | b'\t')
}

pub(crate) fn is_plain_string_byte(byte: u8) -> bool {
    byte >= 0x20 && !matches!(byte, b'"' | b'\\')
}

#[derive(Default)]
pub(crate) struct IndexState {
    in_string: bool,
    escaped: bool,
    in_atom: bool,
}

impl IndexState {
    pub(crate) fn append_scalar(
        &mut self,
        bytes: &[u8],
        base: usize,
        blocks: &mut Vec<CandidateBlock>,
    ) {
        for (index, chunk) in bytes.chunks(32).enumerate() {
            CandidateBlock::append(blocks, base + index * 32, self.scalar_marks(chunk));
        }
    }

    fn scalar_marks(&mut self, bytes: &[u8]) -> u32 {
        let mut marks = 0;
        let mut index = 0;
        while let Some(&byte) = bytes.get(index) {
            if self.in_string && is_plain_string_byte(byte) {
                self.escaped = false;
                index += 1 + bytes[index + 1..]
                    .iter()
                    .take_while(|&&byte| is_plain_string_byte(byte))
                    .count();
                continue;
            }
            let mark = if self.in_string {
                if self.escaped {
                    self.escaped = false;
                    byte == b'\\' || byte < 0x20
                } else if byte == b'"' {
                    self.in_string = false;
                    true
                } else {
                    self.escaped = byte == b'\\';
                    self.escaped || byte < 0x20
                }
            } else {
                match byte {
                    b'"' => {
                        self.in_string = true;
                        self.in_atom = false;
                        true
                    }
                    b'{' | b'}' | b'[' | b']' | b',' | b':' => {
                        self.in_atom = false;
                        true
                    }
                    byte if is_whitespace(byte) => {
                        self.in_atom = false;
                        false
                    }
                    _ => !std::mem::replace(&mut self.in_atom, true),
                }
            };
            if mark {
                marks |= 1 << index;
            }
            index += 1;
        }
        marks
    }
}

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
pub(crate) struct BlockMasks {
    pub quotes: u32,
    pub backslashes: u32,
    pub punctuation: u32,
    pub whitespace: u32,
    pub controls: u32,
}

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
impl IndexState {
    pub(crate) fn skip_plain_string_block(&mut self) -> bool {
        if self.in_string {
            // A full block of ordinary bytes consumes any pending backslash.
            self.escaped = false;
            return true;
        }
        false
    }

    fn unescaped_quotes(&mut self, quotes: u32, backslashes: u32) -> u32 {
        if backslashes == 0 {
            return quotes & !u32::from(std::mem::take(&mut self.escaped));
        }
        let mut inside = self.in_string;
        let mut escaped = self.escaped;
        let mut events = quotes | backslashes;
        let mut real_quotes = 0;
        let mut next = 0;
        while events != 0 {
            let position = events.trailing_zeros();
            let bit = 1 << position;
            events &= events - 1;
            if escaped && position == next {
                escaped = false;
            } else if quotes & bit != 0 {
                inside = !inside;
                real_quotes |= bit;
                escaped = false;
            } else {
                escaped = inside;
            }
            next = position + 1;
        }
        self.escaped = escaped && next == 32;
        real_quotes
    }

    pub(crate) fn append_block(
        &mut self,
        masks: BlockMasks,
        base: usize,
        blocks: &mut Vec<CandidateBlock>,
    ) {
        let quotes = self.unescaped_quotes(masks.quotes, masks.backslashes);
        // The inclusive prefix XOR toggles after each real quote.
        let mut inside = quotes;
        inside ^= inside << 1;
        inside ^= inside << 2;
        inside ^= inside << 4;
        inside ^= inside << 8;
        inside ^= inside << 16;
        inside ^= 0u32.wrapping_sub(u32::from(self.in_string));
        self.in_string = inside >> 31 != 0;

        let outside = !inside & !quotes;
        let atoms = outside & !(masks.whitespace | masks.punctuation);
        let starts = atoms & !((atoms << 1) | u32::from(self.in_atom));
        self.in_atom = atoms >> 31 != 0;

        let marks = quotes
            | (outside & masks.punctuation)
            | starts
            | (inside & (masks.backslashes | masks.controls));
        CandidateBlock::append(blocks, base, marks);
    }
}

#[cfg(test)]
mod tests {
    use super::{CandidateBlock, IndexCursor};
    use crate::scan::{ScanBackend, Scanner};

    fn offsets(bytes: &[u8], backend: ScanBackend) -> Vec<u32> {
        let mut blocks = Vec::new();
        Scanner::new(backend).build_index(bytes, &mut blocks);
        blocks
            .into_iter()
            .flat_map(|block| {
                (0..32).filter_map(move |bit| {
                    (block.marks & (1 << bit) != 0).then_some(block.start + bit)
                })
            })
            .collect()
    }

    #[test]
    fn cursor_keeps_later_marks_in_a_block_and_skips_empty_blocks() {
        let blocks = [
            CandidateBlock {
                start: 0,
                marks: 1 | (1 << 31),
            },
            CandidateBlock {
                start: 64,
                marks: (1 << 1) | (1 << 31),
            },
        ];
        let mut cursor = IndexCursor::new(&blocks);
        for (position, expected) in [
            (0, 0),
            (1, 30),
            (31, 0),
            (32, 33),
            (65, 0),
            (66, 29),
            (96, 16),
        ] {
            assert_eq!(cursor.prefix(position, 112 - position), expected);
        }
    }

    #[test]
    fn indexes_punctuation_atom_starts_and_string_stops() {
        let bytes = br#" ["x,[\"{}!", true, 1]"#;
        let expected = [1, 2, 6, 11, 12, 14, 18, 20, 21];
        for backend in [ScanBackend::Scalar, ScanBackend::Auto] {
            assert_eq!(offsets(bytes, backend), expected);
        }
    }

    #[test]
    fn index_masks_match_scalar_on_cross_block_escapes_and_atoms() {
        for prefix in 0..96 {
            for slashes in 0..8 {
                let bytes = format!(
                    "{}[\"{}{}\":,\x1f\t\"é\", truefalse, {}]",
                    " ".repeat(prefix),
                    "x".repeat(30),
                    "\\".repeat(slashes),
                    "9".repeat(97),
                );
                assert_eq!(
                    offsets(bytes.as_bytes(), ScanBackend::Auto),
                    offsets(bytes.as_bytes(), ScanBackend::Scalar),
                    "{bytes:?}"
                );
            }
        }
    }

    #[test]
    fn full_plain_block_consumes_a_pending_escape() {
        let bytes = format!("\"{}\\{}\",true", "x".repeat(30), "y".repeat(32));
        let expected = [0, 31, 64, 65, 66];
        assert_eq!(offsets(bytes.as_bytes(), ScanBackend::Scalar), expected);
        assert_eq!(offsets(bytes.as_bytes(), ScanBackend::Auto), expected);
    }

    #[test]
    fn index_masks_match_scalar_on_mixed_bytes() {
        let alphabet = b"\"\\[]{}:, \t\n\r a8-\0\x1f\xff";
        let mut sequence = 1_u32;
        for length in 0..256 {
            let bytes: Vec<_> = (0..length)
                .map(|_| {
                    sequence = sequence.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    alphabet[((sequence >> 16) as usize) % alphabet.len()]
                })
                .collect();
            assert_eq!(
                offsets(&bytes, ScanBackend::Auto),
                offsets(&bytes, ScanBackend::Scalar),
                "{bytes:?}"
            );
        }
    }
}
