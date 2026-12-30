use std::arch::x86_64::*;

use ulp_core::{Input, Span};

use crate::scan::Scanner;

const CACHE_BITS: u32 = 7;
const CACHE_SIZE: usize = 1 << CACHE_BITS;
const MIN_LEN: usize = 64;
const MAX_LEN: usize = 128;
const MIN_CACHE_INPUT: usize = 4096;
const MAX_PERIOD: usize = 8;
const HISTORY_LEN: usize = MAX_PERIOD * 2;
const MAX_CYCLE_BYTES: usize = MAX_PERIOD * MAX_LEN;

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

    pub(crate) fn open(&mut self, owner: usize, start: usize, input_len: usize) {
        if input_len - start >= MIN_CACHE_INPUT
            && matches!(self.scanner, Scanner::Avx2(_))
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
    load_len: usize,
    low: [u8; MAX_LEN],
    high: [u8; MAX_LEN],
    plain: [u32; MAX_LEN / 32],
}

impl Shape {
    fn new(key: u64, bytes: &[u8], start: usize, atoms: &[Span]) -> Self {
        let mut shape = Self {
            key,
            len: bytes.len(),
            load_len: bytes.len().next_multiple_of(32),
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

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn markers(block: __m256i) -> u32 {
    // SAFETY: The caller checked AVX2.
    unsafe {
        let commas = _mm256_cmpeq_epi8(block, _mm256_set1_epi8(b',' as i8));
        _mm256_movemask_epi8(commas) as u32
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
unsafe fn consume_shapes(bytes: &[u8], shapes: &[Option<Shape>], limit: usize) -> (usize, usize) {
    let mut consumed = 0;
    let mut count = 0;
    let mut history = [0; HISTORY_LEN];
    let mut observed = 0;
    // SAFETY: Check the two signature blocks before loading them. Once a
    // shape is found, check the rounded length before any additional loads.
    unsafe {
        while count < limit && bytes.len() - consumed >= MIN_LEN {
            let position = bytes.as_ptr().add(consumed);
            let first = _mm256_loadu_si256(position.cast());
            let second = _mm256_loadu_si256(position.add(32).cast());
            let key = u64::from(markers(first)) | (u64::from(markers(second)) << 32);
            let index = slot(key);
            let Some(shape) = &shapes[index] else {
                break;
            };
            if shape.key != key || bytes.len() - consumed < shape.load_len {
                break;
            }
            if !accepts_block(first, shape, 0) || !accepts_block(second, shape, 1) {
                break;
            }
            if shape.load_len >= 96
                && !accepts_block(_mm256_loadu_si256(position.add(64).cast()), shape, 2)
            {
                break;
            }
            if shape.load_len == 128
                && !accepts_block(_mm256_loadu_si256(position.add(96).cast()), shape, 3)
            {
                break;
            }
            consumed += shape.len;
            count += 1;
            history[observed] = index;
            observed += 1;
            if observed == HISTORY_LEN {
                let (extra_bytes, extra_records) =
                    consume_cycles(&bytes[consumed..], shapes, &history, limit - count);
                consumed += extra_bytes;
                count += extra_records;
                observed = 0;
            }
        }
    }
    (consumed, count)
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn accepts_block(block: __m256i, shape: &Shape, index: usize) -> bool {
    // SAFETY: The caller uses one of the four blocks and checked AVX2.
    unsafe {
        let offset = index * 32;
        let low = _mm256_loadu_si256(shape.low.as_ptr().add(offset).cast());
        let high = _mm256_loadu_si256(shape.high.as_ptr().add(offset).cast());
        accepts_range(block, low, high, shape.plain[index])
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn accepts_range(block: __m256i, low: __m256i, high: __m256i, plain: u32) -> bool {
    // SAFETY: The caller checked AVX2.
    unsafe {
        let clamped = _mm256_min_epu8(_mm256_max_epu8(block, low), high);
        if _mm256_movemask_epi8(_mm256_cmpeq_epi8(block, clamped)) != -1 {
            return false;
        }
        if plain != 0 {
            let quotes = _mm256_cmpeq_epi8(block, _mm256_set1_epi8(b'"' as i8));
            let escapes = _mm256_cmpeq_epi8(block, _mm256_set1_epi8(b'\\' as i8));
            return _mm256_movemask_epi8(_mm256_or_si256(quotes, escapes)) as u32 & plain == 0;
        }
        true
    }
}

#[target_feature(enable = "avx2")]
unsafe fn consume_cycles(
    bytes: &[u8],
    shapes: &[Option<Shape>],
    history: &[usize; HISTORY_LEN],
    limit: usize,
) -> (usize, usize) {
    let Some(period) = (1..=MAX_PERIOD.min(limit)).find(|&len| {
        history[HISTORY_LEN - len * 2..HISTORY_LEN - len] == history[HISTORY_LEN - len..]
    }) else {
        return (0, 0);
    };
    let mut low = [0; MAX_CYCLE_BYTES];
    let mut high = [u8::MAX; MAX_CYCLE_BYTES];
    let mut plain = [0u32; MAX_CYCLE_BYTES / 32];
    let mut stride = 0;
    // Combine the validated layouts, preserving every range and separator.
    for &index in &history[HISTORY_LEN - period..] {
        let shape = shapes[index].as_ref().unwrap();
        let end = stride + shape.len;
        low[stride..end].copy_from_slice(&shape.low[..shape.len]);
        high[stride..end].copy_from_slice(&shape.high[..shape.len]);
        for (block, &mask) in shape.plain.iter().enumerate() {
            if mask != 0 {
                let shifted = u64::from(mask) << (stride % 32);
                let index = stride / 32 + block;
                plain[index] |= shifted as u32;
                if shifted >> 32 != 0 {
                    plain[index + 1] |= (shifted >> 32) as u32;
                }
            }
        }
        stride = end;
    }

    let needed = stride.next_multiple_of(32);
    let mut consumed = 0;
    let mut count = 0;
    // SAFETY: Each load is within a full block of the combined layout and the
    // remaining input. The caller checked AVX2 and only full matches advance.
    unsafe {
        'cycle: while limit - count >= period && bytes.len() - consumed >= needed {
            let position = bytes.as_ptr().add(consumed);
            for (index, &plain) in plain[..needed / 32].iter().enumerate() {
                let offset = index * 32;
                let block = _mm256_loadu_si256(position.add(offset).cast());
                let lower = _mm256_loadu_si256(low.as_ptr().add(offset).cast());
                let upper = _mm256_loadu_si256(high.as_ptr().add(offset).cast());
                if !accepts_range(block, lower, upper, plain) {
                    break 'cycle;
                }
            }
            consumed += stride;
            count += period;
        }
    }
    (consumed, count)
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

        let other = base.replace("true", "false");
        // SAFETY: AVX2 was detected and both layouts are at least 64 bytes.
        let other_key = unsafe { signature(other.as_ptr()) };
        assert_ne!(slot(key), slot(other_key));
        table[slot(other_key)] = Some(Shape::new(other_key, other.as_bytes(), 0, &[]));
        let group = format!("{good}{other}");
        let prefix = group.repeat(24);
        let broken = good.replace("28", "08");
        let records = format!("{prefix}{broken}{other}{prefix}");
        // SAFETY: The same AVX2 and table invariants hold as above.
        unsafe {
            assert_eq!(
                consume_shapes(records.as_bytes(), &table, 15),
                (7 * group.len() + good.len(), 15)
            );
            assert_eq!(
                consume_shapes(records.as_bytes(), &table, 33),
                (16 * group.len() + good.len(), 33)
            );
            assert_eq!(
                consume_shapes(records.as_bytes(), &table, 96),
                (prefix.len(), 48)
            );
        }
    }
}
