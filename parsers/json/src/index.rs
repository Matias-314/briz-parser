/// Candidate byte offsets in source order. Grammar and errors stay in the parser.
pub(crate) struct IndexCursor<'index> {
    remaining: &'index [u32],
}

impl<'index> IndexCursor<'index> {
    pub(crate) fn new(offsets: &'index [u32]) -> Self {
        Self { remaining: offsets }
    }

    pub(crate) fn prefix(&mut self, position: usize, remaining_bytes: usize) -> usize {
        while let Some((&offset, rest)) = self.remaining.split_first() {
            let offset = offset as usize;
            if offset >= position {
                return offset - position;
            }
            self.remaining = rest;
        }
        remaining_bytes
    }
}

pub(crate) fn is_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\r' | b'\n' | b'\t')
}

#[derive(Default)]
pub(crate) struct IndexState {
    in_string: bool,
    escaped: bool,
    in_atom: bool,
}

impl IndexState {
    pub(crate) fn append_scalar(&mut self, bytes: &[u8], base: usize, offsets: &mut Vec<u32>) {
        for (index, &byte) in bytes.iter().enumerate() {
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
                offsets.push((base + index) as u32);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
pub(crate) struct BlockMasks {
    pub quotes: u32,
    pub backslashes: u32,
    pub punctuation: u32,
    pub whitespace: u32,
    pub controls: u32,
}

#[cfg(target_arch = "x86_64")]
impl IndexState {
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

    pub(crate) fn append_block(&mut self, masks: BlockMasks, base: usize, offsets: &mut Vec<u32>) {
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

        let mut marks = quotes
            | (outside & masks.punctuation)
            | starts
            | (inside & (masks.backslashes | masks.controls));
        while marks != 0 {
            offsets.push((base + marks.trailing_zeros() as usize) as u32);
            marks &= marks - 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::scan::{ScanBackend, Scanner};

    fn offsets(bytes: &[u8], backend: ScanBackend) -> Vec<u32> {
        let mut offsets = Vec::new();
        Scanner::new(backend).build_index(bytes, &mut offsets);
        offsets
    }

    #[test]
    fn indexes_punctuation_atom_starts_and_string_stops() {
        let bytes = br#" ["x,[\"{}!", true, 1]"#;
        let expected = [1, 2, 6, 11, 12, 14, 18, 20, 21];
        for backend in [ScanBackend::Scalar, ScanBackend::Avx2] {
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
                    offsets(bytes.as_bytes(), ScanBackend::Avx2),
                    offsets(bytes.as_bytes(), ScanBackend::Scalar),
                    "{bytes:?}"
                );
            }
        }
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
                offsets(&bytes, ScanBackend::Avx2),
                offsets(&bytes, ScanBackend::Scalar),
                "{bytes:?}"
            );
        }
    }
}
