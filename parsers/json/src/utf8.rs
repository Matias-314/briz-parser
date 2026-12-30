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
        unsafe {
            let simple = ascii_two_byte_prefix(bytes);
            simple + validated_prefix(&bytes[simple..])
        }
    } else {
        0
    };
    #[cfg(target_arch = "aarch64")]
    let prefix = match scanner {
        Scanner::Neon(scanner) => scanner.ascii_prefix(bytes),
        Scanner::Scalar(_) => 0,
    };
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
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
                if high != (leaders | continuation) || continuation != ((leaders << 1) | pending) {
                    break;
                }
                pending = leaders >> 31;
            }
            end += 32;
        }
    }
    end - pending as usize
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn validated_prefix(bytes: &[u8]) -> usize {
    let mut end = 0;
    let mut pending = 0u64;
    let mut previous = 0;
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

                let remaining = high ^ (leaders | continuation);
                let mut expected = pending | (u64::from(leaders) << 1);
                if remaining != 0 {
                    let above = |byte: u8| _mm256_cmpgt_epi8(block, _mm256_set1_epi8(byte as i8));
                    let below = |byte: u8| _mm256_cmpgt_epi8(_mm256_set1_epi8(byte as i8), block);
                    let three =
                        _mm256_movemask_epi8(_mm256_and_si256(above(0xdf), below(0xf0))) as u32;
                    let four =
                        _mm256_movemask_epi8(_mm256_and_si256(above(0xef), below(0xf5))) as u32;
                    if remaining != (three | four) {
                        break;
                    }
                    let multi = u64::from(three | four);
                    expected |= (multi << 1) | (multi << 2) | (u64::from(four) << 3);

                    // These leaders restrict their second byte to prevent
                    // overlong sequences, surrogate values and values > U+10FFFF.
                    let marked = |byte: u8| {
                        (_mm256_movemask_epi8(_mm256_cmpeq_epi8(
                            block,
                            _mm256_set1_epi8(byte as i8),
                        )) as u32)
                            << 1
                    };
                    if marked(0xe0) & _mm256_movemask_epi8(below(0xa0)) as u32 != 0
                        || marked(0xed) & _mm256_movemask_epi8(above(0x9f)) as u32 != 0
                        || marked(0xf0) & _mm256_movemask_epi8(below(0x90)) as u32 != 0
                        || marked(0xf4) & _mm256_movemask_epi8(above(0x8f)) as u32 != 0
                    {
                        break;
                    }
                }
                if continuation != expected as u32
                    || matches!(
                        (previous, chunk[0]),
                        (0xe0, 0x80..=0x9f)
                            | (0xed, 0xa0..=0xbf)
                            | (0xf0, 0x80..=0x8f)
                            | (0xf4, 0x90..=0xbf)
                    )
                {
                    break;
                }
                pending = expected >> 32;
            }
            previous = chunk[31];
            end += 32;
        }
    }
    // Keep the entire incomplete character in the standard validator's suffix.
    if pending != 0 {
        end -= 1;
        while bytes[end] & 0xc0 == 0x80 {
            end -= 1;
        }
    }
    end
}

#[cfg(test)]
mod tests {
    use super::validate;
    use crate::scan::Scanner;
    use crate::ScanBackend;

    #[test]
    fn utf8_matches_rust_across_vector_boundaries() {
        let scalar = Scanner::new(ScanBackend::Scalar);
        let vector = Scanner::new(ScanBackend::Auto);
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

    #[test]
    fn utf8_three_and_four_byte_sequences_cross_blocks() {
        let scalar = Scanner::new(ScanBackend::Scalar);
        let vector = Scanner::new(ScanBackend::Auto);
        let sequences: &[&[u8]] = &[
            "界".as_bytes(),
            "🚀".as_bytes(),
            "\u{0800}".as_bytes(),
            "\u{d7ff}".as_bytes(),
            "\u{10000}".as_bytes(),
            "\u{10ffff}".as_bytes(),
            b"\xe0\x9f\xbf",
            b"\xed\xa0\x80",
            b"\xf0\x8f\xbf\xbf",
            b"\xf4\x90\x80\x80",
            b"\xf5\x80\x80\x80",
        ];
        for offset in 27..=35 {
            for sequence in sequences {
                let mut bytes = b"x".repeat(offset);
                bytes.extend_from_slice(sequence);
                bytes.resize(161, b'x');
                assert_eq!(
                    validate(&bytes, vector),
                    validate(&bytes, scalar),
                    "{offset}: {sequence:?}"
                );
            }
        }
        for start in 125..128 {
            for lead in [0xe0, 0xed, 0xf0, 0xf4] {
                let mut bytes = [b'x'; 128];
                bytes[start] = lead;
                bytes[start + 1..].fill(0xa0);
                assert_eq!(validate(&bytes, vector), validate(&bytes, scalar));
            }
        }
        #[cfg(target_arch = "x86_64")]
        if ScanBackend::Avx2.is_available() {
            let text = "界🚀é".repeat(96);
            // SAFETY: AVX2 was detected above.
            assert_eq!(
                unsafe { super::validated_prefix(text.as_bytes()) },
                text.len()
            );
        }
    }

    #[test]
    fn mixed_unicode_matches_the_standard_validator_after_mutations() {
        let input = "ASCII café 界 🚀 \u{0800} \u{10ffff}".repeat(12);
        let scalar = Scanner::new(ScanBackend::Scalar);
        let vector = Scanner::new(ScanBackend::Auto);
        let mut generator = 17u32;
        for _ in 0..1024 {
            generator = generator
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            let mut bytes = input.as_bytes().to_vec();
            let position = (generator >> 8) as usize % bytes.len();
            bytes[position] = generator as u8;
            if generator & 1 != 0 {
                bytes.truncate(position + 1);
            }
            assert_eq!(validate(&bytes, vector), validate(&bytes, scalar));
        }
    }
}
