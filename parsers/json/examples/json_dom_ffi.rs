//! C ABI adapter used only by the native comparison benchmark.

use ulp_json::{parse_with_mode, Options, ParseMode, ScanBackend};

#[no_mangle]
pub extern "C" fn ulp_benchmark_simd_backend() -> u8 {
    if ScanBackend::Avx2.is_available() {
        1
    } else if ScanBackend::Neon.is_available() {
        2
    } else {
        0
    }
}

/// # Safety
///
/// The caller supplies a non-null pointer to `length` readable bytes and
/// keeps those bytes immutable for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn ulp_benchmark_parse_json(
    input: *const u8,
    length: usize,
    prefer_simd: bool,
    indexed: bool,
) -> bool {
    // SAFETY: The C++ harness keeps its immutable padded string alive for this call.
    let bytes = unsafe { std::slice::from_raw_parts(input, length) };
    let backend = if prefer_simd {
        ScanBackend::Auto
    } else {
        ScanBackend::Scalar
    };
    let mode = if indexed {
        ParseMode::Indexed
    } else {
        ParseMode::Direct
    };
    parse_with_mode(bytes, Options::default(), backend, mode).is_ok()
}
