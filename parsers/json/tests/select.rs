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
fn repeated_elements_preserve_validation_and_selection_boundaries() {
    let record = r#"{"id":42,"values":[true,3.14,10],"text":"é\n猫"}"#;
    for separator in [",", " \t,\r\n "] {
        let prefix = format!("{record}{separator}").repeat(40);
        for tail in [
            format!("{record}]"),
            format!("{record}{separator}]"),
            format!("{record}x]"),
            format!("{record}{separator}"),
            record.replace("42", "01") + "]",
            record.replace("42", "7") + "]",
            record.replace("42", "7,\"id\":8") + "]",
            record.replace("\\n", "\\x") + "]",
            record.replace("[true", "[[true") + "]",
        ] {
            let document = format!("[{prefix}{tail}");
            for path in ["", "/0/id", "/2", "/39/id", "/40/id", "/41", "/~9"] {
                check(document.as_bytes(), path, Options::default());
            }
            check(
                document.as_bytes(),
                "/39/id",
                Options {
                    limits: Limits {
                        max_depth: 2,
                        ..Limits::default()
                    },
                    ..Options::default()
                },
            );
        }
    }
}

#[test]
fn reused_object_suffixes_respect_pointer_matches_depth_and_errors() {
    let suffix = r#", "payload":[{"message":"a long string with \u00e9 and \n"}], "id":7}"#;
    let first = format!("{{\"first\":1{suffix}");
    let second = format!("{{\"first\":2{suffix}");
    let third = format!("{{\"id\":3{suffix}");
    for tail in [
        second.clone(),
        third,
        format!("[{second}]"),
        second.replace("\\u00e9", "\\u0xyz"),
        second.replace("\"id\":7", "\"id\":07"),
        second.replace("\"id\":7}", "\"id\":7,}"),
        second.trim_end_matches('}').to_string(),
    ] {
        let document = format!("[{first},{tail}]");
        for depth in [4, 5, 128] {
            let options = Options {
                limits: Limits {
                    max_depth: depth,
                    ..Limits::default()
                },
                ..Options::default()
            };
            for path in ["", "/0/first", "/1", "/1/id", "/1/payload/0/message", "/9"] {
                check(document.as_bytes(), path, options);
            }
        }
    }
}

#[test]
fn repeated_record_layouts_validate_each_number_and_stop_at_the_requested_index() {
    for separator in [",", " \n,\t"] {
        let record = |number: &str| {
            format!(r#"{{ "id" : {number} ,"data":[true,3.14,10],"name":"escaped \n Unicode é"}}"#)
        };
        let mut prefix = String::from("[");
        for number in ["0", "9", "10", "123456789012345678901234567890", "15"] {
            prefix.push_str(&record(number));
            prefix.push_str(separator);
        }
        for number in [
            "7", "-42", "3.14", "4e-2", "01", "0e", "2x", "", "null", "\"17\"",
        ] {
            let document = format!("{prefix}{}{separator}{}]", record(number), record("84"));
            for path in ["", "/1/id", "/2/id", "/3/id", "/5/id", "/6", "/~9"] {
                check(document.as_bytes(), path, Options::default());
            }
        }
        check(format!("{prefix}]").as_bytes(), "/0/id", Options::default());
    }
}

#[test]
fn selection_handles_arrays_that_switch_between_varied_and_repeated_records() {
    let mut document = String::from("[");
    for index in 0..100 {
        document.push_str(&format!(
            r#"{{"id":{index},"text":"distinct item {index} with a long payload"}},"#
        ));
    }
    document.push_str(&r#"{"id":100,"text":"repeated item with a long payload"},"#.repeat(120));
    for tail in [r#"{"id":220}]"#, r#"{"id":0220}]"#, "]"] {
        let document = format!("{document}{tail}");
        for path in ["", "/99/id", "/100/id", "/160/id", "/220/id", "/221"] {
            check(document.as_bytes(), path, Options::default());
        }
    }
}

#[test]
fn varied_record_layouts_preserve_lexical_errors_and_selected_values() {
    let record = |id: usize| {
        format!(
            r#"{{"id":{id},"name":"café event {id} \n end","values":[{},-3.14e+2,{}],"active":{}}}"#,
            id % 3 == 0,
            id % 100,
            id % 2 == 0,
        )
    };
    let mut prefix = String::from("[");
    for id in 100..230 {
        prefix.push_str(&record(id));
        prefix.push(',');
    }
    let target = record(230);
    for record in [
        target.clone(),
        target.replace("230,", "030,"),
        target.replace("-3.14e+2", "-3.14e+x"),
        target.replace("-3.14e+2", "-0.14e+0"),
        target.replace("event 230", "event \u{0001}30"),
        target.replace("event 230", "event \\30"),
        target.replace("event 230", "event \"30"),
        target.replace("\\n", "\\z"),
        target.replace("\\n", "\\t"),
        target.replace("[false", "[[false"),
        target.replace("\"active\":true", "\"active\":null"),
    ] {
        let document = format!("{prefix}{record},{}]", target);
        for path in [
            "",
            "/0/id",
            "/43/name",
            "/130/id",
            "/131/active",
            "/132",
            "/~9",
        ] {
            check(document.as_bytes(), path, Options::default());
        }
    }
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
