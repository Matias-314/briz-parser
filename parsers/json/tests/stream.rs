use std::io::{self, BufReader, Cursor, Read};

use ulp_core::{Limits, Span};
use ulp_json::{parse_with_options, validate, ErrorKind, JsonReader, Options, StreamError};

#[test]
fn document_sequences_support_all_roots_and_one_byte_buffers() {
    let input = b" \r\n{\n\"a\":[\"}\\\"[\", true]}\t42\n\"cafe\\u0301\"\n false\r\n null [1,\n2] ";
    let expected = [
        "{\n\"a\":[\"}\\\"[\", true]}",
        "42",
        "\"cafe\\u0301\"",
        "false",
        "null",
        "[1,\n2]",
    ];
    for capacity in [1, 2, 7, 128] {
        let reader = BufReader::with_capacity(capacity, Cursor::new(input));
        let mut reader = JsonReader::new(reader, Options::default());
        for (index, expected) in expected.into_iter().enumerate() {
            let value = reader.next_value().unwrap().unwrap();
            assert_eq!(value.index, index as u64);
            let start = value.byte_offset as usize;
            assert_eq!(value.document.root().raw(), expected);
            assert_eq!(&input[start..start + expected.len()], expected.as_bytes());
        }
        assert!(reader.next_value().unwrap().is_none());
        assert!(reader.next_value().unwrap().is_none());
    }
}

#[test]
fn array_unwraps_elements_and_validates_the_closing_delimiter() {
    let reader = BufReader::with_capacity(
        1,
        Cursor::new(b"\xef\xbb\xbf [123, \"a,b]\",\n {}, [[]]] \n"),
    );
    let options = Options {
        allow_bom: true,
        ..Options::default()
    };
    let mut reader = JsonReader::array(reader, options);
    for (index, (offset, raw)) in [(5, "123"), (10, "\"a,b]\""), (19, "{}"), (23, "[[]]")]
        .into_iter()
        .enumerate()
    {
        let value = reader.next_value().unwrap().unwrap();
        assert_eq!(
            (value.index, value.byte_offset, value.document.root().raw()),
            (index as u64, offset, raw)
        );
    }
    assert!(reader.next_value().unwrap().is_none());
    assert!(JsonReader::array(&b" \t[]\r\n"[..], options)
        .next_value()
        .unwrap()
        .is_none());

    for (input, offset, kind) in [
        (&b"[1,]"[..], 3, ErrorKind::UnexpectedToken),
        (&b"[1"[..], 2, ErrorKind::UnexpectedEof),
        (&b"[1 2]"[..], 3, ErrorKind::UnexpectedToken),
        (&b"[1] []"[..], 4, ErrorKind::TrailingContent),
    ] {
        let mut reader = JsonReader::array(input, Options::default());
        assert_eq!(
            reader
                .next_value()
                .unwrap()
                .unwrap()
                .document
                .root()
                .as_u64(),
            Some(1)
        );
        assert_json(
            reader.next_value().unwrap_err(),
            offset,
            kind,
            Span::new(0, usize::from(kind != ErrorKind::UnexpectedEof)),
        );
        assert!(reader.next_value().unwrap().is_none());
    }
}

#[test]
fn depth_size_bom_and_grammar_errors_have_offsets() {
    let options = Options {
        limits: Limits {
            max_bytes: 3,
            max_depth: 1,
        },
        ..Options::default()
    };
    let mut reader = JsonReader::array(&b"[123,[]]"[..], options);
    assert_eq!(
        reader.next_value().unwrap().unwrap().document.root().raw(),
        "123"
    );
    assert_json(
        reader.next_value().unwrap_err(),
        5,
        ErrorKind::DepthLimit,
        Span::new(0, 1),
    );
    let mut reader = JsonReader::new(&b"\t1234"[..], options);
    assert_json(
        reader.next_value().unwrap_err(),
        1,
        ErrorKind::SizeLimit,
        Span::new(3, 4),
    );
    let mut reader = JsonReader::new(&b"\xef\xbb\xbf1"[..], options);
    assert_json(
        reader.next_value().unwrap_err(),
        0,
        ErrorKind::Bom,
        Span::new(0, 3),
    );
    let mut reader = JsonReader::new(&b"\xef\xbb"[..], options);
    assert_json(
        reader.next_value().unwrap_err(),
        0,
        ErrorKind::Utf8,
        Span::new(0, 2),
    );
    let mut reader = JsonReader::new(&b"null {\"x\":[1,]}"[..], Options::default());
    assert!(reader.next_value().unwrap().is_some());
    let expected = parse_with_options(b"{\"x\":[1,]}", Options::default()).unwrap_err();
    assert_json(
        reader.next_value().unwrap_err(),
        5,
        expected.kind(),
        expected.span(),
    );
    let mut reader = JsonReader::new(&b"{}[]"[..], Options::default());
    assert!(reader.next_value().unwrap().is_some());
    assert_json(
        reader.next_value().unwrap_err(),
        2,
        ErrorKind::TrailingContent,
        Span::new(0, 1),
    );
}

#[test]
fn interruption_is_retried_and_a_read_failure_is_terminal() {
    struct Interrupted(bool);
    impl Read for Interrupted {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            let kind = if std::mem::replace(&mut self.0, false) {
                io::ErrorKind::Interrupted
            } else {
                io::ErrorKind::BrokenPipe
            };
            Err(kind.into())
        }
    }
    let mut reader = JsonReader::new(BufReader::new(Interrupted(true)), Options::default());
    assert!(
        matches!(reader.next_value(), Err(StreamError::Io(error)) if error.kind() == io::ErrorKind::BrokenPipe)
    );
    assert!(reader.next_value().unwrap().is_none());
}

fn assert_json(error: StreamError, offset: u64, kind: ErrorKind, span: Span) {
    let StreamError::Json {
        byte_offset,
        source,
    } = error
    else {
        panic!("{error:?}")
    };
    assert_eq!(
        (byte_offset, source.kind(), source.span()),
        (offset, kind, span)
    );
}

#[test]
#[ignore = "requires the pinned JSONTestSuite checkout in build/json-test-suite"]
fn stream_and_tapeless_validation_match_json_test_suite() {
    let corpus = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/json-test-suite/test_parsing");
    let mut count = 0;
    for entry in std::fs::read_dir(corpus).unwrap() {
        let entry = entry.unwrap();
        let bytes = std::fs::read(entry.path()).unwrap();
        let options = Options::default();
        assert_eq!(
            validate(&bytes),
            parse_with_options(&bytes, options).map(|_| ()),
            "{:?}",
            entry.file_name()
        );

        let mut wrapped = Vec::with_capacity(bytes.len() + 2);
        wrapped.push(b'[');
        wrapped.extend(bytes);
        wrapped.push(b']');
        let expected = parse_with_options(&wrapped, options).is_ok();
        let mut reader =
            JsonReader::array(BufReader::with_capacity(7, Cursor::new(&wrapped)), options);
        let actual = loop {
            match reader.next_value() {
                Ok(Some(_)) => continue,
                Ok(None) => break true,
                Err(_) => break false,
            }
        };
        assert_eq!(actual, expected, "{:?}", entry.file_name());
        count += 1;
    }
    assert_eq!(count, 318);
}
