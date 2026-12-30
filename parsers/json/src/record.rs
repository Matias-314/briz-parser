use std::arch::x86_64::*;

use ulp_core::{Input, Span};

use crate::scan::Scanner;

const CACHE_BITS: u32 = 7;
const CACHE_SIZE: usize = 1 << CACHE_BITS;
const MIN_LEN: usize = 64;
const MAX_LEN: usize = 128;

pub(crate) struct RecordCache {
    scanner: Scanner,
    owner: Option<usize>,
    shapes: Vec<Option<Shape>>,
    capture: Option<Capture>,
    atoms: Vec<Span>,
}

struct Capture {
    owner: usize,
    start: usize,
    end: Option<usize>,
}

impl RecordCache {
    pub(crate) fn new(scanner: Scanner) -> Self {
        Self {
            scanner,
            owner: None,
            shapes: Vec::new(),
            capture: None,
            atoms: Vec::new(),
        }
    }

    pub(crate) fn open(&mut self, owner: usize, start: usize) {
        if matches!(self.scanner, Scanner::Avx2(_))
            && self
                .capture
                .as_ref()
                .is_none_or(|capture| capture.end.is_some())
        {
            self.atoms.clear();
            self.capture = Some(Capture {
                owner,
                start,
                end: None,
            });
        }
    }

    pub(crate) fn leaf(&mut self, span: Span) {
        if self
            .capture
            .as_ref()
            .is_some_and(|capture| capture.end.is_none() && span.end - capture.start <= MAX_LEN)
        {
            self.atoms.push(span);
        }
    }

    pub(crate) fn close(&mut self, start: usize, end: usize) {
        if let Some(capture) = &mut self.capture {
            if capture.start == start {
                capture.end = Some(end);
            }
        }
    }

    pub(crate) fn consume(
        &mut self,
        source: &[u8],
        owner: usize,
        previous: usize,
        input: &mut Input<'_>,
        limit: usize,
    ) -> usize {
        let Scanner::Avx2(_) = self.scanner else {
            return 0;
        };
        if let Some(capture) = &self.capture {
            if capture.owner == owner && capture.start == previous && capture.end.is_some() {
                let pattern = &source[previous..input.position()];
                // The shared grammar consumed the complete object and this separator.
                if (MIN_LEN..=MAX_LEN).contains(&pattern.len()) {
                    if self.owner != Some(owner) {
                        self.shapes.clear();
                        self.shapes.resize_with(CACHE_SIZE, || None);
                        self.owner = Some(owner);
                    }
                    // SAFETY: The runtime scanner checked AVX2, and the pattern is at least 64 bytes.
                    let key = unsafe { signature(pattern.as_ptr()) };
                    self.shapes[slot(key)] = Some(Shape::new(key, pattern, previous, &self.atoms));
                }
                self.capture = None;
            }
        }
        if self.owner != Some(owner) {
            return 0;
        }
        let mut count = 0;
        input.take_prefix(|bytes| {
            // SAFETY: The scanner was checked above. The loop bounds every vector load.
            let (consumed, records) = unsafe { consume_shapes(bytes, &self.shapes, limit) };
            count = records;
            consumed
        });
        count
    }
}

struct Shape {
    key: u64,
    len: usize,
    low: [u8; MAX_LEN],
    high: [u8; MAX_LEN],
    plain: [u32; MAX_LEN / 32],
}

impl Shape {
    fn new(key: u64, bytes: &[u8], start: usize, atoms: &[Span]) -> Self {
        let mut shape = Self {
            key,
            len: bytes.len(),
            low: [0; MAX_LEN],
            high: [u8::MAX; MAX_LEN],
            plain: [0; MAX_LEN / 32],
        };
        shape.low[..bytes.len()].copy_from_slice(bytes);
        shape.high[..bytes.len()].copy_from_slice(bytes);
        for atom in atoms {
            let offset = atom.start - start;
            let value = &bytes[offset..atom.end - start];
            match value[0] {
                b'"' => {
                    for (index, &byte) in value[1..value.len() - 1].iter().enumerate() {
                        if byte == b'\\' {
                            break;
                        }
                        let index = offset + index + 1;
                        shape.low[index] = 0x20;
                        shape.high[index] = u8::MAX;
                        shape.plain[index / 32] |= 1 << (index % 32);
                    }
                }
                b'-' | b'0'..=b'9' => {
                    let first = usize::from(value[0] == b'-');
                    let multiple_digits = value.get(first + 1).is_some_and(u8::is_ascii_digit);
                    for (index, &byte) in value.iter().enumerate() {
                        if byte.is_ascii_digit() {
                            shape.low[offset + index] =
                                b'0' + u8::from(index == first && multiple_digits);
                            shape.high[offset + index] = b'9';
                        }
                    }
                }
                _ => {}
            }
        }
        shape
    }
}

fn slot(key: u64) -> usize {
    (key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - CACHE_BITS)) as usize
}

#[target_feature(enable = "avx2")]
unsafe fn markers(block: __m256i) -> u32 {
    // SAFETY: The caller checked AVX2.
    unsafe {
        let quotes = _mm256_cmpeq_epi8(block, _mm256_set1_epi8(b'"' as i8));
        let commas = _mm256_cmpeq_epi8(block, _mm256_set1_epi8(b',' as i8));
        _mm256_movemask_epi8(_mm256_or_si256(quotes, commas)) as u32
    }
}

#[target_feature(enable = "avx2")]
unsafe fn signature(bytes: *const u8) -> u64 {
    // SAFETY: The caller provides 64 readable bytes and has checked AVX2.
    unsafe {
        u64::from(markers(_mm256_loadu_si256(bytes.cast())))
            | (u64::from(markers(_mm256_loadu_si256(bytes.add(32).cast()))) << 32)
    }
}

#[target_feature(enable = "avx2")]
unsafe fn consume_shapes(
    mut bytes: &[u8],
    shapes: &[Option<Shape>],
    limit: usize,
) -> (usize, usize) {
    let original_len = bytes.len();
    let mut count = 0;
    while count < limit && bytes.len() >= MIN_LEN {
        // SAFETY: At least two full blocks remain, and the caller checked AVX2.
        let key = unsafe { signature(bytes.as_ptr()) };
        let Some(shape) = &shapes[slot(key)] else {
            break;
        };
        if shape.key != key || bytes.len() < shape.len.next_multiple_of(32) {
            break;
        }
        // SAFETY: Input and shape both contain the rounded number of bytes.
        if !unsafe { matches_shape(bytes.as_ptr(), shape) } {
            break;
        }
        bytes = &bytes[shape.len..];
        count += 1;
    }
    (original_len - bytes.len(), count)
}

#[target_feature(enable = "avx2")]
unsafe fn matches_shape(bytes: *const u8, shape: &Shape) -> bool {
    // SAFETY: The caller bounds all loads on the input and both range arrays.
    unsafe {
        for offset in (0..shape.len).step_by(32) {
            let block = _mm256_loadu_si256(bytes.add(offset).cast());
            let low = _mm256_loadu_si256(shape.low.as_ptr().add(offset).cast());
            let high = _mm256_loadu_si256(shape.high.as_ptr().add(offset).cast());
            let clamped = _mm256_min_epu8(_mm256_max_epu8(block, low), high);
            if _mm256_movemask_epi8(_mm256_cmpeq_epi8(block, clamped)) != -1 {
                return false;
            }
            let plain = shape.plain[offset / 32];
            if plain != 0 {
                let quotes = _mm256_cmpeq_epi8(block, _mm256_set1_epi8(b'"' as i8));
                let escapes = _mm256_cmpeq_epi8(block, _mm256_set1_epi8(b'\\' as i8));
                if _mm256_movemask_epi8(_mm256_or_si256(quotes, escapes)) as u32 & plain != 0 {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScanBackend;

    #[test]
    fn cache_matches_only_valid_values_and_complete_separators() {
        if !ScanBackend::Avx2.is_available() {
            return;
        }
        let base = r#"{"integer":57,"decimal":-3.14e+2,"flag":true,"message":"quite a long phrase and some other text"},"#;
        let range = |value: &str| {
            let start = base.find(value).unwrap();
            Span::new(start, start + value.len())
        };
        let atoms = [
            range("57"),
            range("-3.14e+2"),
            range("\"quite a long phrase and some other text\""),
        ];
        let key = unsafe { signature(base.as_ptr()) };
        let mut table: Vec<_> = (0..CACHE_SIZE).map(|_| None).collect();
        table[slot(key)] = Some(Shape::new(key, base.as_bytes(), 0, &atoms));
        let good = base.replace("57", "28").replace("quite", "large");
        let check = |next: &str, limit| {
            let input = format!("{good}{next}{good}{good}");
            // SAFETY: AVX2 was detected and the table has all cache slots.
            unsafe { consume_shapes(input.as_bytes(), &table, limit) }
        };
        assert_eq!(check(&good, 2), (2 * good.len(), 2));
        for bad in [
            good.replace("28", "08"),
            good.replace("-3.14e+2", "-3.14e+x"),
            good.replace(" phrase", " \\hrase"),
            good.replace(" phrase", " \"hrase"),
            good.replace(" phrase", " \u{0001}hrase"),
            good.trim_end_matches(',').to_owned(),
            good.replace("true", "null"),
        ] {
            assert_eq!(check(&bad, 4), (good.len(), 1), "{bad:?}");
        }
    }
}
