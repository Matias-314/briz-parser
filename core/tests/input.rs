use ulp_core::{Input, Location, Span};

#[test]
fn cursor_retains_absolute_byte_offsets() {
    let mut input = Input::new(b" \txyz\n");
    assert_eq!(
        input.take_while(|byte| matches!(byte, b' ' | b'\t')),
        Span::new(0, 2)
    );
    assert!(!input.consume(b'Y'));
    assert!(input.consume(b'x'));
    assert_eq!(
        input.take_while(|byte| byte.is_ascii_lowercase()),
        Span::new(3, 5)
    );
    assert_eq!(input.advance(), Some(b'\n'));
    assert_eq!(input.advance(), None);
    assert_eq!(input.position(), 6);
}

#[test]
fn locations_use_one_based_byte_columns() {
    assert_eq!(
        Location::at("é\r\nβ!".as_bytes(), 6),
        Some(Location { line: 2, column: 3 })
    );
    assert_eq!(Location::at(b"", 0), Some(Location { line: 1, column: 1 }));
    assert_eq!(Location::at(b"x", 2), None);
}
