use std::io::{self, BufReader, Cursor, Read};

use ulp_core::{Limits, Span};
use ulp_json::{ErrorKind, NdjsonError, NdjsonReader, Options};

#[test]
fn reads_one_record_at_a_time_across_chunks_and_crlf() {
    let input = b"{\"key\":1}\r\n\n[2, 3]\n\"last\"";
    let mut reader = NdjsonReader::new(BufReader::with_capacity(3, &input[..]), Options::default());
    let first = reader.next_record().unwrap().unwrap();
    assert_eq!((first.line, first.byte_offset), (1, 0));
    assert_eq!(first.document.root().get("key").unwrap().as_i64(), Some(1));
    let second = reader.next_record().unwrap().unwrap();
    assert_eq!((second.line, second.byte_offset), (3, 12));
    assert_eq!(second.document.root().elements().unwrap().count(), 2);
    let last = reader.next_record().unwrap().unwrap();
    assert_eq!((last.line, last.byte_offset), (4, 19));
    assert_eq!(last.document.root().as_str().unwrap(), "last");
    assert!(reader.next_record().unwrap().is_none());
}

#[test]
fn oversized_and_malformed_records_preserve_the_next_record() {
    let input = b"123456789\r\n[1,]\n12\r3\ntrue\r\n42\n";
    let options = Options {
        limits: Limits {
            max_bytes: 4,
            max_depth: 4,
        },
        ..Options::default()
    };
    let mut reader = NdjsonReader::new(BufReader::with_capacity(2, &input[..]), options);
    assert!(matches!(
        reader.next_record(),
        Err(NdjsonError::TooLong {
            line: 1,
            byte_offset: 0,
            limit: 4
        })
    ));
    match reader.next_record() {
        Err(NdjsonError::Json {
            line: 2,
            byte_offset: 11,
            source,
        }) => {
            assert_eq!(source.kind(), ErrorKind::UnexpectedToken);
            assert_eq!(source.span(), Span::new(3, 4));
        }
        other => panic!("unexpected result: {other:?}"),
    }
    assert!(matches!(
        reader.next_record(),
        Err(NdjsonError::CarriageReturn {
            line: 3,
            byte_offset: 18
        })
    ));
    let fourth = reader.next_record().unwrap().unwrap();
    assert_eq!(fourth.document.root().as_bool(), Some(true));
    assert_eq!(
        reader
            .next_record()
            .unwrap()
            .unwrap()
            .document
            .root()
            .as_i64(),
        Some(42)
    );
    assert!(reader.next_record().unwrap().is_none());
}

#[test]
fn reports_io_failure_and_stays_finished() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("broken stream"))
        }
    }
    let input = Cursor::new(b"[").chain(Broken);
    let mut reader = NdjsonReader::new(BufReader::with_capacity(1, input), Options::default());
    assert!(matches!(reader.next_record(), Err(NdjsonError::Io(_))));
    assert!(reader.next_record().unwrap().is_none());
}

#[test]
fn discards_a_long_line_and_recovers_with_a_small_limit() {
    let mut input = b"0\n".to_vec();
    input.extend(std::iter::repeat_n(b'1', 128 * 1024));
    input.extend_from_slice(b"\n2");
    let options = Options {
        limits: Limits {
            max_bytes: 8,
            max_depth: 8,
        },
        ..Options::default()
    };
    let mut cursor = Cursor::new(input);
    let mut reader = NdjsonReader::new(&mut cursor, options);
    assert_eq!(
        reader
            .next_record()
            .unwrap()
            .unwrap()
            .document
            .root()
            .as_u64(),
        Some(0)
    );
    assert!(matches!(
        reader.next_record(),
        Err(NdjsonError::TooLong {
            line: 2,
            byte_offset: 2,
            limit: 8
        })
    ));
    assert_eq!(
        reader
            .next_record()
            .unwrap()
            .unwrap()
            .document
            .root()
            .as_u64(),
        Some(2)
    );
    assert!(reader.next_record().unwrap().is_none());
}
