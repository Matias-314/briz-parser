use std::io::{self, Write};

use ulp_json::{parse, write_compact, write_pretty};

#[test]
fn borrowed_writers_preserve_strings_numbers_member_order_and_duplicates() {
    let source = br#" { "x" : [ 1e+002, { }, " a }, [ \\ \" \u00e9 " ], "x" : -0, "d" : [ ] } "#;
    let expected = br#"{"x":[1e+002,{}," a }, [ \\ \" \u00e9 "],"x":-0,"d":[]}"#;
    let document = parse(source).unwrap();
    let mut compact = Vec::new();
    write_compact(document.root(), &mut compact).unwrap();
    assert_eq!(compact, expected);
    let mut pretty = Vec::new();
    write_pretty(document.root(), &mut pretty).unwrap();
    assert_eq!(
        pretty,
        br#"{
  "x": [
    1e+002,
    {},
    " a }, [ \\ \" \u00e9 "
  ],
  "x": -0,
  "d": []
}"#
    );
    let formatted = parse(&pretty).unwrap();
    let mut round_trip = Vec::new();
    write_compact(formatted.root(), &mut round_trip).unwrap();
    assert_eq!(round_trip, compact);
}

#[test]
fn writers_accept_subtrees_and_propagate_io_errors() {
    struct ShortWriter {
        bytes: Vec<u8>,
        limit: usize,
    }
    impl Write for ShortWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.bytes.len() == self.limit {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let width = bytes.len().min(1);
            self.bytes.extend_from_slice(&bytes[..width]);
            Ok(width)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let document = parse(br#"{"a":[0,1]}"#).unwrap();
    let array = document.root().get("a").unwrap();
    let mut output = ShortWriter {
        bytes: Vec::new(),
        limit: 8,
    };
    write_compact(array, &mut output).unwrap();
    assert_eq!(output.bytes, b"[0,1]");
    let error = write_pretty(array, &mut output).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
}

#[test]
#[ignore = "requires the pinned JSONTestSuite checkout in build/json-test-suite"]
fn writers_round_trip_every_accepted_json_testsuite_file() {
    let corpus = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/json-test-suite/test_parsing");
    let mut files = 0;
    let mut accepted = 0;
    for file in std::fs::read_dir(corpus).unwrap() {
        let file = file.unwrap();
        let bytes = std::fs::read(file.path()).unwrap();
        files += 1;
        let Ok(document) = parse(&bytes) else {
            continue;
        };
        accepted += 1;
        let mut compact = Vec::new();
        write_compact(document.root(), &mut compact).unwrap();
        assert!(parse(&compact).is_ok(), "{:?}", file.file_name());
        let mut pretty = Vec::new();
        write_pretty(document.root(), &mut pretty).unwrap();
        let formatted = parse(&pretty).unwrap();
        let mut from_pretty = Vec::new();
        write_compact(formatted.root(), &mut from_pretty).unwrap();
        assert_eq!(compact, from_pretty, "{:?}", file.file_name());
    }
    assert_eq!((files, accepted), (318, 105));
}
