use ulp_json::{apply_merge_patch, parse_owned, OwnedValue};

fn json(text: &str) -> OwnedValue {
    parse_owned(text.as_bytes()).unwrap()
}

#[test]
fn merge_patch_follows_rfc_7396_examples() {
    for (original, patch, expected) in [
        (r#"{"a":"b"}"#, r#"{"a":"c"}"#, r#"{"a":"c"}"#),
        (r#"{"a":"b"}"#, r#"{"b":"c"}"#, r#"{"a":"b","b":"c"}"#),
        (r#"{"a":"b"}"#, r#"{"a":null}"#, "{}"),
        (r#"{"a":"b","b":"c"}"#, r#"{"a":null}"#, r#"{"b":"c"}"#),
        (r#"{"a":["b"]}"#, r#"{"a":"c"}"#, r#"{"a":"c"}"#),
        (r#"{"a":"c"}"#, r#"{"a":["b"]}"#, r#"{"a":["b"]}"#),
        (
            r#"{"a":{"b":"c"}}"#,
            r#"{"a":{"b":"d","c":null}}"#,
            r#"{"a":{"b":"d"}}"#,
        ),
        (r#"{"a":[{"b":"c"}]}"#, r#"{"a":[1]}"#, r#"{"a":[1]}"#),
        (r#"["a","b"]"#, r#"["c","d"]"#, r#"["c","d"]"#),
        (r#"{"a":"b"}"#, r#"["c"]"#, r#"["c"]"#),
        (r#"{"a":"foo"}"#, "null", "null"),
        (r#"{"a":"foo"}"#, r#""bar""#, r#""bar""#),
        (r#"{"e":null}"#, r#"{"a":1}"#, r#"{"e":null,"a":1}"#),
        ("[1,2]", r#"{"a":"b","c":null}"#, r#"{"a":"b"}"#),
        ("{}", r#"{"a":{"bb":{"ccc":null}}}"#, r#"{"a":{"bb":{}}}"#),
    ] {
        let mut target = json(original);
        apply_merge_patch(&mut target, &json(patch)).unwrap();
        assert_eq!(target, json(expected), "{original} merged with {patch}");
    }
}

#[test]
fn ambiguous_changes_leave_the_original_tree_intact() {
    let original = json(r#"{"a":1,"nested":{"x":1,"x":2}}"#);
    for (patch, key) in [
        (r#"{"a":2,"a":3}"#, "a"),
        (r#"{"a":2,"nested":{"x":null}}"#, "x"),
        (r#"{"a":2,"new":{"x":null,"\u0078":3}}"#, "x"),
    ] {
        let mut actual = original.clone();
        assert_eq!(
            apply_merge_patch(&mut actual, &json(patch))
                .unwrap_err()
                .key,
            key
        );
        assert_eq!(actual, original);
    }
    let mut actual = original;
    apply_merge_patch(&mut actual, &json(r#"{"a":2}"#)).unwrap();
    assert_eq!(actual, json(r#"{"a":2,"nested":{"x":1,"x":2}}"#));
}
