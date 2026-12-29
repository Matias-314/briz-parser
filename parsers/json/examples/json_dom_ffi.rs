//! C ABI adapter used only by the native comparison benchmark.

/// # Safety
///
/// The caller supplies a non-null pointer to `length` readable bytes and
/// keeps those bytes immutable for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn ulp_benchmark_parse_json(input: *const u8, length: usize) -> bool {
    // SAFETY: The C++ harness keeps its immutable padded string alive for this call.
    let bytes = unsafe { std::slice::from_raw_parts(input, length) };
    ulp_json::parse(bytes).is_ok()
}
