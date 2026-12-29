//! Standalone comparison of the scalar string scan with Rust and Rattle.

const INPUT_SIZE: usize = 65_536;
const SCANS: usize = 1_000_000;

fn plain_prefix(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take_while(|&&byte| byte >= 0x20 && !matches!(byte, b'"' | b'\\'))
        .count()
}

fn main() {
    let mut bytes = vec![b'x'; INPUT_SIZE];
    let mut generator = 41u32;
    for byte in bytes.iter_mut() {
        generator = generator.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let sample = generator >> 24;
        *byte = match sample {
            0 => b'"',
            1 => b'\\',
            2 => 0x1f,
            _ => (sample | 0x20) as u8,
        };
    }

    let mut start = 0;
    let mut checksum = 0u64;
    for _ in 0..SCANS {
        let count = plain_prefix(&bytes[start..]);
        checksum += count as u64;
        start = (start + count + 19) & (INPUT_SIZE - 1);
    }
    println!("{}", checksum);
}
