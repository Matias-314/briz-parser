#![cfg(feature = "serde")]

use std::collections::BTreeMap;

use serde::Deserialize;
use ulp_core::Span;
use ulp_json::serde::{from_slice, from_slice_with_options, from_str, from_value, Error};
use ulp_json::{ErrorKind, Options, Session};

#[derive(Debug, Deserialize, PartialEq)]
struct Message<'a> {
    name: &'a str,
    owned: String,
    items: Vec<(u128, bool)>,
    optional: Option<i8>,
}

#[derive(Debug, Deserialize, PartialEq)]
enum Choice {
    Unit,
    New(i8),
    Pair(u8, bool),
    Member { key: String },
}

#[test]
fn typed_values_borrow_source_and_can_reuse_a_session() {
    let input = br#"{"name":"Briz","owned":"cafe\u0301","items":[[340282366920938463463374607431768211455,true]],"optional":null,"ignored":{"x":[1,2]}}"#;
    let mut session = Session::default();
    let document = session.parse(input, Options::default()).unwrap();
    let value: Message = from_value(document.root()).unwrap();
    assert_eq!(value.name, "Briz");
    assert_eq!(value.name.as_ptr(), input[9..].as_ptr());
    assert_eq!(value.owned, "cafe\u{301}");
    assert_eq!(value.items, [(u128::MAX, true)]);
    assert_eq!(value.optional, None);
}

#[test]
fn enums_and_string_encoded_map_keys_deserialize() {
    for (input, expected) in [
        (r#""Unit""#, Choice::Unit),
        (r#"{"Unit":null}"#, Choice::Unit),
        (r#"{"New":3}"#, Choice::New(3)),
        (r#"{"Pair":[12,false]}"#, Choice::Pair(12, false)),
        (
            r#"{"Member":{"key":"yes"}}"#,
            Choice::Member { key: "yes".into() },
        ),
    ] {
        assert_eq!(from_str::<Choice>(input).unwrap(), expected);
    }
    assert_eq!(
        from_str::<BTreeMap<u8, bool>>(r#"{"\u0037":true}"#).unwrap(),
        BTreeMap::from([(7, true)])
    );
    assert!(from_str::<Choice>(r#"{"Pair":[12,false,9]}"#).is_err());
    assert!(from_str::<Choice>(r#"{"New":1,"Unit":null}"#).is_err());
}

#[test]
fn json_errors_precede_target_errors_and_data_spans_point_to_the_value() {
    let error = from_str::<(u8, u8)>(r#"[1,"x"]"#).unwrap_err();
    assert_eq!(error.span(), Some(Span::new(3, 6)));
    let error = from_str::<(u8, u8)>(r#"[1,300]"#).unwrap_err();
    assert_eq!(error.span(), Some(Span::new(3, 6)));
    assert!(from_str::<f32>("1e250").is_err());
    assert!(from_str::<&str>(r#""esca\u0070ed""#).is_err());
    assert!(matches!(
        from_slice::<bool>(b"[\"wrong type\",]"),
        Err(Error::Json(_))
    ));
    let options = Options {
        allow_bom: true,
        ..Options::default()
    };
    assert!(from_slice_with_options::<bool>(b"\xef\xbb\xbftrue", options).unwrap());
    assert!(
        matches!(from_slice::<bool>(b"\xef\xbb\xbftrue"), Err(Error::Json(error)) if error.kind() == ErrorKind::Bom)
    );
}
