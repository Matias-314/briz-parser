use ulp_core::Span;

use crate::scan::Scanner;

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::{
    __m256i, _mm256_and_si256, _mm256_cmpeq_epi8, _mm256_cmpgt_epi8, _mm256_loadu_si256,
    _mm256_movemask_epi8, _mm256_set1_epi8,
};

pub(crate) fn validate(bytes: &[u8], scanner: Scanner) -> Result<&str, Span> {
    #[cfg(target_arch = "x86_64")]
    let prefix = if bytes.len() >= 128 && matches!(scanner, Scanner::Avx2(_)) {
        // SAFETY: The scanner variant can only be constructed on an AVX2 host.
        unsafe { ascii_two_byte_prefix(bytes) }
    } else {
        0
    };
    #[cfg(not(target_arch = "x86_64"))]
    let prefix = {
        let _ = scanner;
        0
    };

    let tail = std::str::from_utf8(&bytes[prefix..]).map_err(|error| {
        let start = prefix + error.valid_up_to();
        let end = error.error_len().map_or(bytes.len(), |len| start + len);
        Span::new(start, end)
    })?;
    if prefix == 0 {
        return Ok(tail);
    }

    // SAFETY: The SIMD pass returns a complete UTF-8 prefix, and Rust just
    // validated everything from that character boundary to the end.
    Ok(unsafe { std::str::from_utf8_unchecked(bytes) })
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn ascii_two_byte_prefix(bytes: &[u8]) -> usize {
    let mut end = 0;
    let mut pending = 0;
    // SAFETY: The caller checked AVX2. Unaligned reads are limited to full blocks.
    unsafe {
        let c1 = _mm256_set1_epi8(0xc1u8 as i8);
        let e0 = _mm256_set1_epi8(0xe0u8 as i8);
        let high_two = _mm256_set1_epi8(0xc0u8 as i8);
        let continuation_tag = _mm256_set1_epi8(0x80u8 as i8);
        for chunk in bytes.chunks_exact(32) {
            let block = _mm256_loadu_si256(chunk.as_ptr().cast::<__m256i>());
            let high = _mm256_movemask_epi8(block) as u32;
            if high != 0 || pending != 0 {
                let continuation = _mm256_movemask_epi8(_mm256_cmpeq_epi8(
                    _mm256_and_si256(block, high_two),
                    continuation_tag,
                )) as u32;
                let leaders = _mm256_movemask_epi8(_mm256_and_si256(
                    _mm256_cmpgt_epi8(block, c1),
                    _mm256_cmpgt_epi8(e0, block),
                )) as u32;

                // Every high byte must be a C2..DF leader or an 80..BF follower.
                // A follower is legal exactly one byte after a leader.
                if high != (leaders | continuation) || continuation != ((leaders << 1) | pending) {
                    break;
                }
                pending = leaders >> 31;
            }
            end += 32;
        }
    }
    // Keep an incomplete leader in the standard validator's suffix.
    end - pending as usize
}

#[cfg(test)]
mod tests {
    use super::validate;
    use crate::scan::Scanner;
    use crate::ScanBackend;

    #[test]
    fn utf8_matches_rust_across_vector_boundaries() {
        let scalar = Scanner::new(ScanBackend::Scalar);
        let vector = Scanner::new(ScanBackend::Avx2);
        let alphabet = [
            0x21, 0x7f, 0x80, 0xbf, 0xc0, 0xc1, 0xc2, 0xdf, 0xe0, 0xed, 0xf0, 0xf4, 0xf5, 0xff,
        ];
        for position in [0, 30, 31, 32, 63, 64, 95, 127, 128, 158] {
            for a in alphabet {
                for b in alphabet {
                    let mut bytes = [b'x'; 160];
                    bytes[position..position + 2].copy_from_slice(&[a, b]);
                    assert_eq!(
                        validate(&bytes, vector),
                        validate(&bytes, scalar),
                        "{position}, {a:02x} {b:02x}"
                    );
                }
            }
        }
        let mut truncated = [b'x'; 128];
        truncated[127] = 0xc2;
        assert_eq!(validate(&truncated, vector), validate(&truncated, scalar));
        let text = format!("{}é{}界🚀é", "x".repeat(31), "é".repeat(90));
        assert_eq!(validate(text.as_bytes(), vector), Ok(text.as_str()));
    }
}
