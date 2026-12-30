use std::arch::aarch64::*;

use super::{byte_prefix, plain_word_prefix, Scalar, StringScanner};
use crate::index::{BlockMasks, CandidateBlock, IndexState};

/// The token is constructed only after checking the runtime NEON feature.
#[derive(Clone, Copy)]
pub(crate) struct Neon(pub(super) ());

impl StringScanner for Neon {
    fn prefix(self, bytes: &[u8]) -> usize {
        let Some((first, tail)) = bytes.split_first_chunk::<8>() else {
            return byte_prefix(bytes);
        };
        let prefix = plain_word_prefix(first);
        if prefix < 8 {
            return prefix;
        }
        if tail.len() < 16 {
            return 8 + Scalar.prefix(tail);
        }
        // SAFETY: A Neon token is only constructed on a supported CPU.
        8 + unsafe { string_prefix(tail) }
    }

    fn digit_pairs(self, bytes: &[u8]) -> usize {
        if bytes.len() < 16 {
            return Scalar.digit_pairs(bytes);
        }
        // SAFETY: A Neon token is only constructed on a supported CPU.
        unsafe { digit_pairs(bytes) }
    }
}

impl Neon {
    pub(crate) fn ascii_prefix(self, bytes: &[u8]) -> usize {
        if bytes.len() < 32 {
            return 0;
        }
        // SAFETY: A Neon token is only constructed on a supported CPU.
        unsafe { ascii_prefix(bytes) }
    }

    pub(super) fn build_index(self, bytes: &[u8], blocks: &mut Vec<CandidateBlock>) {
        // SAFETY: A Neon token is only constructed on a supported CPU.
        unsafe { build_index(bytes, blocks) }
    }
}

#[inline]
#[target_feature(enable = "neon")]
unsafe fn spread_mask(mask: uint8x16_t) -> u64 {
    // Each input byte is 0xff or zero. Narrowing preserves one nibble per byte.
    // SAFETY: The caller enabled NEON.
    unsafe {
        let nibbles = vshrn_n_u16::<4>(vreinterpretq_u16_u8(mask));
        vget_lane_u64::<0>(vreinterpret_u64_u8(nibbles))
    }
}

#[target_feature(enable = "neon")]
unsafe fn string_prefix(bytes: &[u8]) -> usize {
    let mut blocks = bytes.chunks_exact(16);
    // SAFETY: All loads span full blocks and the caller checked NEON.
    unsafe {
        let quote = vdupq_n_u8(b'"');
        let slash = vdupq_n_u8(b'\\');
        let space = vdupq_n_u8(0x20);
        for (index, block) in blocks.by_ref().enumerate() {
            let data = vld1q_u8(block.as_ptr());
            let special = vorrq_u8(
                vorrq_u8(vceqq_u8(data, quote), vceqq_u8(data, slash)),
                vcltq_u8(data, space),
            );
            let mask = spread_mask(special);
            if mask != 0 {
                return index * 16 + mask.trailing_zeros() as usize / 4;
            }
        }
    }
    let tail = blocks.remainder();
    bytes.len() - tail.len() + byte_prefix(tail)
}

#[target_feature(enable = "neon")]
unsafe fn digit_pairs(bytes: &[u8]) -> usize {
    let mut blocks = bytes.chunks_exact(16);
    // SAFETY: All loads span full blocks and the caller checked NEON.
    unsafe {
        let digit_lanes = vreinterpretq_u8_u16(vdupq_n_u16(0x00ff));
        let zero = vdupq_n_u8(b'0');
        let nine = vdupq_n_u8(9);
        let comma = vdupq_n_u8(b',');
        for (index, block) in blocks.by_ref().enumerate() {
            let data = vld1q_u8(block.as_ptr());
            let digits = vcleq_u8(vsubq_u8(data, zero), nine);
            let valid = vbslq_u8(digit_lanes, digits, vceqq_u8(data, comma));
            let bad = spread_mask(vmvnq_u8(valid));
            if bad != 0 {
                return index * 16 + ((bad.trailing_zeros() as usize / 4) & !1);
            }
        }
    }
    let tail = blocks.remainder();
    bytes.len() - tail.len() + Scalar.digit_pairs(tail)
}

#[target_feature(enable = "neon")]
unsafe fn ascii_prefix(bytes: &[u8]) -> usize {
    let mut end = 0;
    // SAFETY: All loads span full blocks and the caller checked NEON.
    unsafe {
        for block in bytes.chunks_exact(32) {
            let pair = vorrq_u8(vld1q_u8(block.as_ptr()), vld1q_u8(block.as_ptr().add(16)));
            if vmaxvq_u8(pair) >= 0x80 {
                break;
            }
            end += 32;
        }
    }
    end
}

#[inline]
#[target_feature(enable = "neon")]
unsafe fn mask32(a: uint8x16_t, b: uint8x16_t) -> u32 {
    const WEIGHTS: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
    // SAFETY: The constant spans a full vector and the caller checked NEON.
    unsafe {
        let weights = vld1q_u8(WEIGHTS.as_ptr());
        let a = vandq_u8(a, weights);
        let b = vandq_u8(b, weights);
        u32::from_le_bytes([
            vaddv_u8(vget_low_u8(a)),
            vaddv_u8(vget_high_u8(a)),
            vaddv_u8(vget_low_u8(b)),
            vaddv_u8(vget_high_u8(b)),
        ])
    }
}

#[inline]
#[target_feature(enable = "neon")]
unsafe fn matching_any(data: uint8x16_t, bytes: &[u8]) -> uint8x16_t {
    // SAFETY: The caller enabled NEON.
    unsafe {
        bytes.iter().fold(vdupq_n_u8(0), |mask, &byte| {
            vorrq_u8(mask, vceqq_u8(data, vdupq_n_u8(byte)))
        })
    }
}

#[target_feature(enable = "neon")]
unsafe fn build_index(bytes: &[u8], blocks: &mut Vec<CandidateBlock>) {
    let mut state = IndexState::default();
    let mut chunks = bytes.chunks_exact(32);
    // SAFETY: The caller checked NEON and both loads fit a complete block.
    unsafe {
        for (index, chunk) in chunks.by_ref().enumerate() {
            let a = vld1q_u8(chunk.as_ptr());
            let b = vld1q_u8(chunk.as_ptr().add(16));
            let eq = |byte| mask32(vceqq_u8(a, vdupq_n_u8(byte)), vceqq_u8(b, vdupq_n_u8(byte)));
            let quotes = eq(b'"');
            let backslashes = eq(b'\\');
            let space = vdupq_n_u8(0x20);
            let controls = mask32(vcltq_u8(a, space), vcltq_u8(b, space));
            if (quotes | backslashes | controls) == 0 && state.skip_plain_string_block() {
                continue;
            }
            let classify = |set: &[u8]| mask32(matching_any(a, set), matching_any(b, set));
            state.append_block(
                BlockMasks {
                    quotes,
                    backslashes,
                    controls,
                    punctuation: classify(b"{}[],:"),
                    whitespace: classify(b" \r\t\n"),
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
    use super::*;
    use crate::scan::{ScanBackend, Scanner};

    #[test]
    fn neon_masks_match_scalar_across_lanes() {
        let Scanner::Neon(neon) = Scanner::new(ScanBackend::Neon) else {
            return;
        };
        for position in 0..63 {
            for byte in 0..=u8::MAX {
                let mut text = [b'x'; 65];
                text[position] = byte;
                assert_eq!(neon.prefix(&text), Scalar.prefix(&text));

                let mut digits = [0; 64];
                for pair in digits.chunks_exact_mut(2) {
                    pair.copy_from_slice(b"7,");
                }
                digits[position] = byte;
                assert_eq!(neon.digit_pairs(&digits), Scalar.digit_pairs(&digits));
            }
        }
    }
}
