use ulp_core::Limits;
use ulp_json::{
    parse_with_options, select, select_with_backend, Options, ScanBackend, SelectError,
};

fn check(bytes: &[u8], path: &str, options: Options) {
    let expected = match parse_with_options(bytes, options) {
        Ok(document) => document
            .root()
            .pointer(path)
            .map(|value| value.map(|v| v.raw()))
            .map_err(SelectError::Pointer),
        Err(error) => Err(SelectError::Json(error)),
    };
    for backend in [ScanBackend::Scalar, ScanBackend::Avx2] {
        let actual = select_with_backend(bytes, path, options, backend);
        assert_eq!(actual, expected, "{backend:?} {path:?}: {bytes:?}");
        if let Ok(Some(raw)) = actual {
            let source = bytes.as_ptr() as usize;
            assert!((source..source + bytes.len()).contains(&(raw.as_ptr() as usize)));
        }
    }
}

#[test]
fn selective_lookup_preserves_pointer_semantics_and_error_precedence() {
    for document in [
        r#"{"":[1,{"a/b":"🚀"}],"~1":7,"\u0078":1,"x":2,"nested":{"x":3}}"#,
        r#"{"nested":{"x":{"y":1},"x":{}},"nested":3}"#,
        r#"[{}, [], null, true, "\uD83D\uDE80"]"#,
        r#"{"x":1,"ignored":[2,]}"#,
        r#"{"x":1} {"trailing":true}"#,
    ] {
        for path in [
            "",
            "/",
            "//1/a~1b",
            "/~01",
            "/nested/x/y",
            "/x",
            "/nested",
            "/0",
            "/00",
            "/-",
            "/999999999999999999999999999999",
            "/4",
            "invalid",
            "/missing/~9",
        ] {
            check(document.as_bytes(), path, Options::default());
        }
    }
    check(b"[\"\xff\"]", "/~9", Options::default());
    let options = Options {
        allow_bom: true,
        limits: Limits {
            max_bytes: 64,
            max_depth: 1,
        },
    };
    check(b"\xef\xbb\xbf [1,[2]]", "/0", options);
    check(b"\xef\xbb\xbf [1,3]", "/0", options);
    check(&[b' '; 65], "", options);
}

#[test]
fn bulk_digit_pairs_preserve_positions_and_reject_invalid_remainders() {
    for prefix in 0..32 {
        for tail in [
            "7]",
            "7, 8]",
            "7.4, -3e2]",
            "7,]",
            "7,,8]",
            "01]",
            "7,",
            "7x]",
        ] {
            let document = format!("{}[{}{tail}", " ".repeat(prefix), "3,".repeat(94));
            for path in ["", "/0", "/15", "/16", "/31", "/94", "/95", "/9999"] {
                check(document.as_bytes(), path, Options::default());
            }
        }
    }
    assert_eq!(select(b"{\"id\": 42}", "/id").unwrap(), Some("42"));
}

#[test]
#[ignore = "requires the pinned JSONTestSuite checkout in build/json-test-suite"]
fn selective_json_test_suite() {
    let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/json-test-suite/test_parsing");
    let mut fixtures = 0;
    for entry in std::fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        let bytes = std::fs::read(entry.path()).unwrap();
        for path in ["", "/0", "/x/not-found", "/~9"] {
            check(&bytes, path, Options::default());
        }
        fixtures += 1;
    }
    assert_eq!(fixtures, 318);
}
