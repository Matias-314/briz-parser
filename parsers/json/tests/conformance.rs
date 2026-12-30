use std::{borrow::Cow, fs, path::PathBuf};
use ulp_core::{Limits, Location, Span};
use ulp_json::{
    parse, parse_with_options, Document, Error, ErrorKind, Kind, Options, ParseMode, PointerError,
    ScanBackend, Session,
};

fn assert_same_backends(bytes: &[u8]) {
    let mut scalar = Session::with_backend(ScanBackend::Scalar);
    let expected = scalar.parse(bytes, Options::default());
    let mut native = Session::with_backend(ScanBackend::Auto);
    assert_same_result(bytes, &expected, &native.parse(bytes, Options::default()));
    for backend in [ScanBackend::Scalar, ScanBackend::Auto] {
        let mut indexed = Session::with_mode(backend, ParseMode::Indexed);
        assert_same_result(bytes, &expected, &indexed.parse(bytes, Options::default()));
    }
}

fn assert_same_result(
    bytes: &[u8],
    scalar: &Result<Document<'_, '_>, Error>,
    avx2: &Result<Document<'_, '_>, Error>,
) {
    match (scalar, avx2) {
        (Err(scalar), Err(avx2)) => assert_eq!(scalar, avx2, "{bytes:?}"),
        (Ok(scalar), Ok(avx2)) => {
            let mut values = vec![(scalar.root(), avx2.root())];
            while let Some((scalar, avx2)) = values.pop() {
                assert_eq!(scalar.kind(), avx2.kind());
                assert_eq!(scalar.span(), avx2.span());
                assert_eq!(scalar.raw(), avx2.raw());
                match scalar.kind() {
                    Kind::Array => {
                        let scalar: Vec<_> = scalar.elements().unwrap().collect();
                        let avx2: Vec<_> = avx2.elements().unwrap().collect();
                        assert_eq!(scalar.len(), avx2.len());
                        values.extend(scalar.into_iter().zip(avx2));
                    }
                    Kind::Object => {
                        let scalar: Vec<_> = scalar.members().unwrap().collect();
                        let avx2: Vec<_> = avx2.members().unwrap().collect();
                        assert_eq!(scalar.len(), avx2.len());
                        for ((scalar_key, scalar), (avx2_key, avx2)) in scalar.into_iter().zip(avx2)
                        {
                            assert_eq!(scalar_key, avx2_key);
                            values.push((scalar, avx2));
                        }
                    }
                    Kind::String => assert_eq!(scalar.as_str(), avx2.as_str()),
                    _ => {}
                }
            }
        }
        (scalar, native) => panic!("backend mismatch: scalar {scalar:?}, native {native:?}"),
    }
}

#[test]
fn indexed_sessions_preserve_options_and_recover_from_errors() {
    let options = Options {
        limits: Limits {
            max_bytes: 128,
            max_depth: 1,
        },
        allow_bom: true,
    };
    let mut direct = Session::default();
    let mut indexed = Session::with_mode(ScanBackend::Auto, ParseMode::Indexed);
    for bytes in [
        b"\xef\xbb\xbf [1,   truex]" as &[u8],
        b"\xef\xbb\xbf[1,   true]",
        b"[1,    [2]]",
        b"[1,    \x0b2]",
        b"truefalse ",
        b"  1  2",
        b"\"a\\u0000\": {}",
        b"{}",
        &[b'x'; 129],
    ] {
        assert_same_result(
            bytes,
            &direct.parse(bytes, options),
            &indexed.parse(bytes, options),
        );
    }
}

#[test]
fn dispatch_selects_supported_backend() {
    let expected = if ScanBackend::Avx2.is_available() {
        ScanBackend::Avx2
    } else if ScanBackend::Neon.is_available() {
        ScanBackend::Neon
    } else {
        ScanBackend::Scalar
    };
    match std::env::var("BRIZ_EXPECT_BACKEND").as_deref() {
        Ok("avx2") => assert_eq!(expected, ScanBackend::Avx2, "AVX2 is required on this host"),
        Ok("neon") => assert_eq!(expected, ScanBackend::Neon, "NEON is required on this host"),
        Ok("scalar") => assert_eq!(expected, ScanBackend::Scalar, "SIMD must be unavailable"),
        Ok(other) => panic!("unrecognized BRIZ_EXPECT_BACKEND: {other}"),
        Err(_) => {}
    }
    assert_eq!(Session::default().active_backend(), expected);
    for backend in [ScanBackend::Avx2, ScanBackend::Neon] {
        let expected = if backend.is_available() {
            backend
        } else {
            ScanBackend::Scalar
        };
        assert_eq!(
            Session::with_mode(backend, ParseMode::Indexed).active_backend(),
            expected
        );
        assert_eq!(Session::with_backend(backend).active_backend(), expected);
    }
    assert_eq!(
        Session::with_backend(ScanBackend::Scalar).active_backend(),
        ScanBackend::Scalar
    );
}

#[test]
fn string_scanners_agree_across_lanes_and_tails() {
    for offset in 0..32 {
        for length in 0..96 {
            let prefix = format!("{}[\"{}", " ".repeat(offset), "x".repeat(length));
            for (suffix, valid) in [
                (r#""]"#, true),
                (r#"\\"tail"]"#, false),
                (r#"\"tail"]"#, true),
                (r#"\\\\"]"#, true),
                (r#"\uD83D\uDE80é"]"#, true),
                (r#"\uD83D"]"#, false),
                ("é界🚀\"]", true),
                ("\u{1f}\"]", false),
                ("", false),
            ] {
                let input = format!("{prefix}{suffix}");
                assert_eq!(parse(input.as_bytes()).is_ok(), valid, "{input:?}");
                assert_same_backends(input.as_bytes());
            }
        }
    }
}

#[test]
fn parses_scalars_containers_and_nested_siblings() {
    for (input, kind) in [
        (" false ", Kind::Bool),
        ("true", Kind::Bool),
        ("null", Kind::Null),
        ("[]", Kind::Array),
        ("{}", Kind::Object),
        ("-0", Kind::Number),
        ("\"\"", Kind::String),
    ] {
        assert_eq!(parse(input.as_bytes()).unwrap().root().kind(), kind);
    }
    let doc = parse(br#"{"rows":[{},[1,2],true,false,null],"tail":42}"#).unwrap();
    let root = doc.root();
    assert_eq!(root.members().unwrap().count(), 2);
    let rows: Vec<_> = root.get("rows").unwrap().elements().unwrap().collect();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].members().unwrap().count(), 0);
    assert_eq!(
        rows[1].elements().unwrap().nth(1).unwrap().as_i64(),
        Some(2)
    );
    assert_eq!(rows[2].as_bool(), Some(true));
    assert_eq!(rows[3].as_bool(), Some(false));
    assert_eq!(rows[4].kind(), Kind::Null);
    assert_eq!(root.get("tail").unwrap().as_i64(), Some(42));
}

#[test]
fn preserves_borrowed_strings_and_decodes_escapes_on_access() {
    let input = r#"["café","\uD83D\uDE80\n\t\b\f\r\/\"\\","\u0000\u20ac"]"#;
    let doc = parse(input.as_bytes()).unwrap();
    let mut values = doc.root().elements().unwrap();
    let plain = values.next().unwrap();
    assert_eq!(plain.span(), Span::new(1, 8));
    assert_eq!(plain.raw(), "\"café\"");
    let Cow::Borrowed(text) = plain.as_str().unwrap() else {
        panic!("plain string should be borrowed");
    };
    assert_eq!(text.as_ptr(), input[2..].as_ptr());
    assert_eq!(
        values.next().unwrap().as_str().unwrap(),
        "🚀\n\t\u{0008}\u{000c}\r/\"\\"
    );
    assert_eq!(values.next().unwrap().as_str().unwrap(), "\0€");
}

#[test]
fn preserves_exact_number_text_before_conversion() {
    let doc = parse(
        b"[18446744073709551615,18446744073709551616,-9223372036854775808,1e9999,-0,1.25E+2]",
    )
    .unwrap();
    let values: Vec<_> = doc.root().elements().unwrap().collect();
    assert_eq!(values[0].as_u64(), Some(u64::MAX));
    assert_eq!(values[0].as_i64(), None);
    assert_eq!(values[1].raw(), "18446744073709551616");
    assert_eq!(values[1].as_u64(), None);
    assert_eq!(values[2].as_i64(), Some(i64::MIN));
    assert_eq!(values[3].raw(), "1e9999");
    assert_eq!(values[3].as_f64(), None);
    assert!(values[4].as_f64().unwrap().is_sign_negative());
    assert_eq!(values[5].as_f64(), Some(125.0));
}

#[test]
fn rejects_malformed_documents_and_tokens() {
    for input in [
        "",
        "[",
        "{",
        "[1,]",
        "{\"x\":0,}",
        "{\"x\" 0}",
        "[1 2]",
        "{1:2}",
        "{} {}",
        "[}",
        "truex",
        "True",
        "01",
        "-01",
        "-.1",
        "1.",
        "1e",
        "1e+",
        "+1",
        "NaN",
        "\"\\x\"",
        "\"\\uQ000\"",
        "\"\\uD800a\"",
        "\"\\uDC00\"",
        "\"\\uD800\\u0041\"",
        "\"a\nb\"",
        "\"unterminated",
        "\u{00a0}[]",
    ] {
        assert!(parse(input.as_bytes()).is_err(), "accepted {input:?}");
    }
    let error = parse(b"[\"\xc0\xaf\"]").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Utf8);
    assert_eq!(error.span(), Span::new(2, 3));
    let error = parse(b"[\n 1,]").unwrap_err();
    assert_eq!(error.span(), Span::new(5, 6));
    assert_eq!(
        error.location(b"[\n 1,]"),
        Some(Location { line: 2, column: 4 })
    );
}

#[test]
fn literal_error_points_at_the_first_mismatching_byte() {
    for (input, kind, span) in [
        (
            &b"[true, falSe]"[..],
            ErrorKind::UnexpectedToken,
            Span::new(10, 11),
        ),
        (
            &b" {\"x\":  nul"[..],
            ErrorKind::UnexpectedEof,
            Span::new(11, 11),
        ),
    ] {
        for mode in [ParseMode::Direct, ParseMode::Indexed] {
            let mut session = Session::with_mode(ScanBackend::Auto, mode);
            let error = session.parse(input, Options::default()).unwrap_err();
            assert_eq!(error.kind(), kind);
            assert_eq!(error.span(), span);
        }
    }
}

#[test]
fn key_matching_handles_escaped_segments_and_duplicate_unicode() {
    let json = r#"{"\u0061\uD83D\uDE80\/\n":5,"a🚀/\n":6,"\u0000":7}"#;
    let doc = parse(json.as_bytes()).unwrap();
    let root = doc.root();
    assert_eq!(root.get("a🚀/\n").unwrap().as_i64(), Some(5));
    assert_eq!(root.get("\0").unwrap().as_i64(), Some(7));
    assert!(root.get("a🚀/").is_none());
    assert!(root.get("a🚀/\nx").is_none());
    assert!(root.get("a🐈/\n").is_none());
    assert!(matches!(
        root.pointer("/a🚀~1\n"),
        Err(PointerError::AmbiguousKey)
    ));
}

#[test]
fn enforces_limits_and_keeps_bom_offsets() {
    let opts = Options {
        limits: Limits {
            max_bytes: 7,
            max_depth: 1,
        },
        allow_bom: true,
    };
    let doc = parse_with_options(b"\xef\xbb\xbf[0] ", opts).unwrap();
    assert_eq!(doc.root().span(), Span::new(3, 6));
    assert_eq!(parse(b"\xef\xbb\xbf[]").unwrap_err().kind(), ErrorKind::Bom);
    assert_eq!(
        parse_with_options(b"[[0]]", opts).unwrap_err().kind(),
        ErrorKind::DepthLimit
    );
    assert_eq!(
        parse_with_options(b"[123456]", opts).unwrap_err().kind(),
        ErrorKind::SizeLimit
    );
    assert!(parse(b"0").is_ok());
    let depth = 10_000;
    let input = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
    let opts = Options {
        limits: Limits {
            max_depth: depth,
            ..Limits::default()
        },
        ..Options::default()
    };
    assert!(parse_with_options(input.as_bytes(), opts).is_ok());
    assert_eq!(
        parse(input.as_bytes()).unwrap_err().kind(),
        ErrorKind::DepthLimit
    );
}

#[test]
fn pointer_obeys_rfc_6901_and_reports_duplicate_keys() {
    let doc = parse(br#"{"":7,"a/b":{"~":[8]},"~1":9,"a":1,"\u0061":2}"#).unwrap();
    let root = doc.root();
    assert_eq!(root.pointer("").unwrap().unwrap().kind(), Kind::Object);
    assert_eq!(root.pointer("/").unwrap().unwrap().as_i64(), Some(7));
    assert_eq!(
        root.pointer("/a~1b/~0/0").unwrap().unwrap().as_i64(),
        Some(8)
    );
    assert_eq!(root.pointer("/~01").unwrap().unwrap().as_i64(), Some(9));
    assert!(root.pointer("/a~1b/~0/00").unwrap().is_none());
    assert!(root
        .pointer("/a~1b/~0/99999999999999999999999999")
        .unwrap()
        .is_none());
    assert!(matches!(
        root.pointer("/missing/~2"),
        Err(PointerError::InvalidSyntax)
    ));
    assert!(matches!(
        root.pointer("/a"),
        Err(PointerError::AmbiguousKey)
    ));
    let duplicates: Vec<_> = root
        .members()
        .unwrap()
        .filter(|(k, _)| k == "a")
        .map(|(_, value)| value.as_i64().unwrap())
        .collect();
    assert_eq!(duplicates, [1, 2]);
}

#[test]
fn reuses_session_after_a_partial_parse_failure() {
    let mut session = Session::default();
    assert!(session.parse(b"[[0],", Options::default()).is_err());
    let first = session
        .parse(br#"{"x":[1,2]}"#, Options::default())
        .unwrap();
    assert_eq!(
        first.root().pointer("/x/1").unwrap().unwrap().as_i64(),
        Some(2)
    );
    let second = session.parse(b"null", Options::default()).unwrap();
    assert_eq!(second.root().raw(), "null");
}

#[test]
#[ignore = "requires the pinned JSONTestSuite checkout in build/json-test-suite"]
fn json_test_suite() {
    let directory =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../build/json-test-suite/test_parsing");
    let mut counts = [0; 3];
    let mut mismatches = Vec::new();
    let mut policy_accepted = 0;
    for fixture in fs::read_dir(directory).expect("download the pinned JSONTestSuite checkout") {
        let fixture = fixture.unwrap();
        let name = fixture.file_name();
        let name = name.to_str().unwrap();
        let bytes = fs::read(fixture.path()).unwrap();
        assert_same_backends(&bytes);
        let result = parse(&bytes);
        if name.starts_with("y_") {
            counts[0] += 1;
            if let Err(error) = result {
                mismatches.push(format!("{name}: {error}"));
            }
        } else if name.starts_with("n_") {
            counts[1] += 1;
            if result.is_ok() {
                mismatches.push(format!("{name}: accepted"));
            }
        } else if name.starts_with("i_") {
            counts[2] += 1;
            policy_accepted += usize::from(result.is_ok());
        }
    }
    assert_eq!(counts, [95, 188, 35]);
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    println!(
        "{} valid, {} invalid, {} policy-dependent ({} accepted, {} rejected)",
        counts[0],
        counts[1],
        counts[2],
        policy_accepted,
        counts[2] - policy_accepted
    );
}
