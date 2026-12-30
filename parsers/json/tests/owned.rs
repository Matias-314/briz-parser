use ulp_json::{parse_owned, Number, OwnedValue, PointerError};

#[test]
fn editable_objects_keep_order_duplicates_and_exact_number_text() {
    let mut value = parse_owned(br#"{"a/b":[1e+2000,"cafe\u0301"],"dup":1,"dup":2}"#).unwrap();
    let element = value.pointer_mut("/a~1b/1").unwrap().unwrap();
    *element = OwnedValue::String("edited \"\\\n\u{0}\u{1f} 🚀".into());
    assert_eq!(value.pointer("/dup"), Err(PointerError::AmbiguousKey));
    assert_eq!(value.pointer("/a~1b/01"), Ok(None));
    assert_eq!(value.pointer_mut("/~9"), Err(PointerError::InvalidSyntax));

    let mut compact = Vec::new();
    value.write_compact(&mut compact).unwrap();
    assert_eq!(
        std::str::from_utf8(&compact).unwrap(),
        r#"{"a/b":[1e+2000,"edited \"\\\n\u0000\u001f 🚀"],"dup":1,"dup":2}"#
    );
    assert_eq!(parse_owned(&compact).unwrap(), value);
    let mut pretty = Vec::new();
    value.write_pretty(&mut pretty).unwrap();
    assert_eq!(parse_owned(&pretty).unwrap(), value);
}

#[test]
fn number_construction_always_preserves_valid_json() {
    assert_eq!(
        "  -0.0e+400  ".parse::<Number>().unwrap().as_str(),
        "-0.0e+400"
    );
    assert_eq!(Number::from(i128::MIN).as_str(), i128::MIN.to_string());
    for text in ["NaN", "Infinity", "01", "+3", "false", "1 2"] {
        assert!(text.parse::<Number>().is_err(), "{text}");
    }
}
