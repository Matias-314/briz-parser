#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::{
    __m256i, _mm256_cmpeq_epi8, _mm256_loadu_si256, _mm256_max_epu8, _mm256_movemask_epi8,
    _mm256_or_si256, _mm256_set1_epi8,
};

#[cfg(target_arch = "x86_64")]
use crate::index::BlockMasks;
use crate::index::{is_plain_string_byte, CandidateBlock, IndexState};

/// Selection of the JSON lexical scanner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScanBackend {
    /// Select AVX2 when supported, otherwise use scalar.
    #[default]
    Auto,
    Scalar,
    /// Request AVX2, falling back to scalar when unsupported.
    Avx2,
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
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Scanner {
    Scalar(Scalar),
    #[cfg(target_arch = "x86_64")]
    Avx2(Avx2),
}

impl Scanner {
    pub(crate) fn new(backend: ScanBackend) -> Self {
        #[cfg(target_arch = "x86_64")]
        if backend != ScanBackend::Scalar && ScanBackend::Avx2.is_available() {
            return Self::Avx2(Avx2(()));
        }
        #[cfg(not(target_arch = "x86_64"))]
        let _ = backend;
        Self::Scalar(Scalar)
    }

    pub(crate) fn backend(self) -> ScanBackend {
        match self {
            Self::Scalar(_) => ScanBackend::Scalar,
            #[cfg(target_arch = "x86_64")]
            Self::Avx2(_) => ScanBackend::Avx2,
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
        }
    }
}

pub(crate) trait StringScanner: Copy {
    /// Counts bytes before the first quote, backslash or unescaped control byte.
    fn prefix(self, bytes: &[u8]) -> usize;
}

#[derive(Clone, Copy)]
pub(crate) struct Scalar;

impl StringScanner for Scalar {
    fn prefix(self, bytes: &[u8]) -> usize {
        bytes
            .iter()
            .take_while(|&&byte| is_plain_string_byte(byte))
            .count()
    }
}

/// Its private field restricts construction to the runtime AVX2 check above.
#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
pub(crate) struct Avx2(());

#[cfg(target_arch = "x86_64")]
impl StringScanner for Avx2 {
    fn prefix(self, bytes: &[u8]) -> usize {
        if bytes.len() < 32 {
            return Scalar.prefix(bytes);
        }
        // SAFETY: An Avx2 token is only constructed after detecting AVX2.
        unsafe { avx2_prefix(bytes) }
    }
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
    bytes.len() - tail.len() + Scalar.prefix(tail)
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
