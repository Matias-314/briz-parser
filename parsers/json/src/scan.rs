#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::{
    __m256i, _mm256_cmpeq_epi8, _mm256_cmpgt_epi8, _mm256_loadu_si256, _mm256_max_epu8,
    _mm256_movemask_epi8, _mm256_or_si256, _mm256_set1_epi8,
};

#[cfg(target_arch = "x86_64")]
use crate::index::BlockMasks;
use crate::index::{is_plain_string_byte, CandidateBlock, IndexState};

#[cfg(target_arch = "aarch64")]
mod neon;
#[cfg(target_arch = "aarch64")]
use neon::Neon;

/// Selection of the JSON lexical scanner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScanBackend {
    /// Select the available native SIMD backend, otherwise use scalar.
    #[default]
    Auto,
    Scalar,
    /// Request AVX2, falling back to scalar when unsupported.
    Avx2,
    /// Request NEON on AArch64, falling back to scalar when unsupported.
    Neon,
}

impl ScanBackend {
    /// Reports whether this backend can run on the current host.
    pub fn is_available(self) -> bool {
        match self {
            Self::Auto | Self::Scalar => true,
            Self::Avx2 => {
                #[cfg(target_arch = "x86_64")]
                {
                    std::is_x86_feature_detected!("avx2")
                }
                #[cfg(not(target_arch = "x86_64"))]
                {
                    false
                }
            }
            Self::Neon => {
                #[cfg(target_arch = "aarch64")]
                {
                    std::arch::is_aarch64_feature_detected!("neon")
                }
                #[cfg(not(target_arch = "aarch64"))]
                {
                    false
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Scanner {
    Scalar(Scalar),
    #[cfg(target_arch = "x86_64")]
    Avx2(Avx2),
    #[cfg(target_arch = "aarch64")]
    Neon(Neon),
}

impl Scanner {
    pub(crate) fn new(backend: ScanBackend) -> Self {
        #[cfg(target_arch = "x86_64")]
        if matches!(backend, ScanBackend::Auto | ScanBackend::Avx2)
            && ScanBackend::Avx2.is_available()
        {
            return Self::Avx2(Avx2(()));
        }
        #[cfg(target_arch = "aarch64")]
        if matches!(backend, ScanBackend::Auto | ScanBackend::Neon)
            && ScanBackend::Neon.is_available()
        {
            return Self::Neon(Neon(()));
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        let _ = backend;
        Self::Scalar(Scalar)
    }

    pub(crate) fn backend(self) -> ScanBackend {
        match self {
            Self::Scalar(_) => ScanBackend::Scalar,
            #[cfg(target_arch = "x86_64")]
            Self::Avx2(_) => ScanBackend::Avx2,
            #[cfg(target_arch = "aarch64")]
            Self::Neon(_) => ScanBackend::Neon,
        }
    }

    // The parser has already checked that source offsets fit in u32.
    pub(crate) fn build_index(self, bytes: &[u8], blocks: &mut Vec<CandidateBlock>) {
        blocks.clear();
        match self {
            Self::Scalar(_) => IndexState::default().append_scalar(bytes, 0, blocks),
            #[cfg(target_arch = "x86_64")]
            Self::Avx2(_) => {
                // SAFETY: This variant contains a token constructed after detecting AVX2.
                unsafe { avx2_index(bytes, blocks) };
            }
            #[cfg(target_arch = "aarch64")]
            Self::Neon(scanner) => scanner.build_index(bytes, blocks),
        }
    }
}

pub(crate) trait StringScanner: Copy {
    /// Counts bytes before the first quote, backslash or unescaped control byte.
    fn prefix(self, bytes: &[u8]) -> usize;
    fn digit_pairs(self, bytes: &[u8]) -> usize {
        bytes
            .chunks_exact(2)
            .take_while(|pair| pair[0].is_ascii_digit() && pair[1] == b',')
            .count()
            * 2
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Scalar;

impl StringScanner for Scalar {
    fn prefix(self, bytes: &[u8]) -> usize {
        let mut remaining = bytes;
        while let Some((chunk, tail)) = remaining.split_first_chunk::<8>() {
            let prefix = plain_word_prefix(chunk);
            if prefix < 8 {
                return bytes.len() - remaining.len() + prefix;
            }
            remaining = tail;
        }
        bytes.len() - remaining.len() + byte_prefix(remaining)
    }
}

#[inline]
fn plain_word_prefix(chunk: &[u8; 8]) -> usize {
    const HIGH_BITS: u64 = 0x8080_8080_8080_8080;
    const LOW_BITS: u64 = 0x0101_0101_0101_0101;
    let zero_byte_bits = |word: u64| word.wrapping_sub(LOW_BITS) & !word & HIGH_BITS;
    let word = u64::from_le_bytes(*chunk);
    // A propagated borrow can mark bytes after the first match. Only the
    // lowest set bit is needed, so those marks cannot change the result.
    let special = zero_byte_bits(word & 0xe0e0_e0e0_e0e0_e0e0)
        | zero_byte_bits(word ^ 0x2222_2222_2222_2222)
        | zero_byte_bits(word ^ 0x5c5c_5c5c_5c5c_5c5c);
    special.trailing_zeros() as usize / 8
}

fn byte_prefix(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take_while(|&&byte| is_plain_string_byte(byte))
        .count()
}

/// Its private field restricts construction to the runtime AVX2 check above.
#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
pub(crate) struct Avx2(());

#[cfg(target_arch = "x86_64")]
impl StringScanner for Avx2 {
    fn prefix(self, bytes: &[u8]) -> usize {
        let Some((first, tail)) = bytes.split_first_chunk::<8>() else {
            return byte_prefix(bytes);
        };
        let prefix = plain_word_prefix(first);
        if prefix < 8 {
            return prefix;
        }
        if tail.len() < 32 {
            return 8 + Scalar.prefix(tail);
        }
        // SAFETY: An Avx2 token is only constructed after detecting AVX2.
        8 + unsafe { avx2_prefix(tail) }
    }
    fn digit_pairs(self, bytes: &[u8]) -> usize {
        if bytes.len() < 32 {
            return Scalar.digit_pairs(bytes);
        }
        // SAFETY: The token was constructed after detecting AVX2.
        unsafe { avx2_digit_pairs(bytes) }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn avx2_digit_pairs(bytes: &[u8]) -> usize {
    let mut blocks = bytes.chunks_exact(32);
    // SAFETY: Loads read one full block and the caller checked AVX2.
    unsafe {
        let zero = _mm256_set1_epi8(b'0' as i8);
        let nine = _mm256_set1_epi8(b'9' as i8);
        let comma = _mm256_set1_epi8(b',' as i8);
        for (index, chunk) in blocks.by_ref().enumerate() {
            let block = _mm256_loadu_si256(chunk.as_ptr().cast::<__m256i>());
            let non_digits = _mm256_movemask_epi8(_mm256_or_si256(
                _mm256_cmpgt_epi8(zero, block),
                _mm256_cmpgt_epi8(block, nine),
            )) as u32;
            let commas = _mm256_movemask_epi8(_mm256_cmpeq_epi8(block, comma)) as u32;
            let bad = (non_digits & 0x5555_5555) | (!commas & 0xaaaa_aaaa);
            if bad != 0 {
                return index * 32 + (bad.trailing_zeros() as usize & !1);
            }
        }
    }
    let tail = blocks.remainder();
    bytes.len() - tail.len() + Scalar.digit_pairs(tail)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn avx2_prefix(bytes: &[u8]) -> usize {
    let mut chunks = bytes.chunks_exact(32);
    // SAFETY: The caller checked AVX2. Each unaligned load reads a full 32-byte chunk.
    unsafe {
        let quote = _mm256_set1_epi8(b'"' as i8);
        let backslash = _mm256_set1_epi8(b'\\' as i8);
        let max_control = _mm256_set1_epi8(0x1f);
        for (index, chunk) in chunks.by_ref().enumerate() {
            let block = _mm256_loadu_si256(chunk.as_ptr().cast::<__m256i>());
            let quoted = _mm256_cmpeq_epi8(block, quote);
            let escaped = _mm256_cmpeq_epi8(block, backslash);
            let control = _mm256_cmpeq_epi8(_mm256_max_epu8(block, max_control), max_control);
            let mask =
                _mm256_movemask_epi8(_mm256_or_si256(_mm256_or_si256(quoted, escaped), control));
            if mask != 0 {
                return index * 32 + mask.trailing_zeros() as usize;
            }
        }
    }
    let tail = chunks.remainder();
    bytes.len() - tail.len() + byte_prefix(tail)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn avx2_index(bytes: &[u8], blocks: &mut Vec<CandidateBlock>) {
    let mut state = IndexState::default();
    let mut chunks = bytes.chunks_exact(32);
    // SAFETY: The caller checked AVX2 and unaligned loads only read full chunks.
    unsafe {
        for (index, chunk) in chunks.by_ref().enumerate() {
            let block = _mm256_loadu_si256(chunk.as_ptr().cast::<__m256i>());
            let mask = |byte: u8| {
                _mm256_movemask_epi8(_mm256_cmpeq_epi8(block, _mm256_set1_epi8(byte as i8))) as u32
            };
            let max_control = _mm256_set1_epi8(0x1f);
            let controls = _mm256_movemask_epi8(_mm256_cmpeq_epi8(
                _mm256_max_epu8(block, max_control),
                max_control,
            )) as u32;
            let quotes = mask(b'"');
            let backslashes = mask(b'\\');
            if (quotes | backslashes | controls) == 0 && state.skip_plain_string_block() {
                continue;
            }
            state.append_block(
                BlockMasks {
                    quotes,
                    backslashes,
                    punctuation: mask(b'{')
                        | mask(b'}')
                        | mask(b'[')
                        | mask(b']')
                        | mask(b',')
                        | mask(b':'),
                    whitespace: mask(b' ') | mask(b'\r') | mask(b'\n') | mask(b'\t'),
                    controls,
                },
                index * 32,
                blocks,
            );
        }
    }
    let tail = chunks.remainder();
    state.append_scalar(tail, bytes.len() - tail.len(), blocks);
}

#[cfg(test)]
mod tests {
    use super::{byte_prefix, Scalar, StringScanner};

    #[test]
    fn word_scan_matches_byte_scan_at_every_position() {
        for index in 0..41 {
            for byte in 0..=u8::MAX {
                let mut bytes = [b'x'; 41];
                bytes[index] = byte;
                assert_eq!(Scalar.prefix(&bytes), byte_prefix(&bytes));
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_digit_pair_masks_stop_before_the_first_incomplete_pair() {
        let super::Scanner::Avx2(vector) = super::Scanner::new(super::ScanBackend::Avx2) else {
            return;
        };
        for position in 0..99 {
            for byte in [b' ', b'0', b'9', b',', b'.', b']', 0x9f] {
                let mut input = b"7,".repeat(50);
                input[position] = byte;
                assert_eq!(vector.digit_pairs(&input), Scalar.digit_pairs(&input));
            }
        }
    }
}
