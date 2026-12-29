//! C ABI adapter used only by the native comparison benchmark.

use ulp_json::{parse_with_backend, Options, ScanBackend};

#[no_mangle]
pub extern "C" fn ulp_benchmark_has_avx2() -> bool {
    ScanBackend::Avx2.is_available()
}

/// # Safety
///
/// The caller supplies a non-null pointer to `length` readable bytes and
/// keeps those bytes immutable for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn ulp_benchmark_parse_json(
    input: *const u8,
    length: usize,
    prefer_avx2: bool,
) -> bool {
    // SAFETY: The C++ harness keeps its immutable padded string alive for this call.
    let bytes = unsafe { std::slice::from_raw_parts(input, length) };
    let backend = if prefer_avx2 {
        ScanBackend::Avx2
    } else {
        ScanBackend::Scalar
    };
    parse_with_backend(bytes, Options::default(), backend).is_ok()
}
