use ulp_json::{apply_patch, parse_owned, OwnedValue, PatchErrorKind};

fn json(text: &str) -> OwnedValue {
    parse_owned(text.as_bytes()).unwrap()
}

#[test]
fn patch_applies_all_six_operations_and_escaped_paths() {
    let mut target = json(r#"{"a/b":[1,2],"~":"original"}"#);
    let patch = json(
        r#"[
        {"op":"add","path":"/a~1b/-","value":3,"extension":true},
        {"op":"move","from":"/a~1b/0","path":"/a~1b/2"},
        {"op":"copy","from":"/a~1b/0","path":"/new"},
        {"op":"replace","path":"/~0","value":{"z":2,"a":1}},
        {"op":"test","path":"/~0","value":{"a":1.0,"z":2e0}},
        {"op":"remove","path":"/a~1b/1"}
    ]"#,
    );
    apply_patch(&mut target, &patch).unwrap();
    assert_eq!(target, json(r#"{"a/b":[2,1],"~":{"z":2,"a":1},"new":2}"#));
    apply_patch(
        &mut target,
        &json(r#"[{"op":"replace","path":"","value":42}]"#),
    )
    .unwrap();
    assert_eq!(target, json("42"));
    apply_patch(&mut target, &json(r#"[{"op":"remove","path":""}]"#)).unwrap();
    assert_eq!(target, OwnedValue::Null);
}

#[test]
fn patch_is_atomic_and_rejects_ambiguous_or_unresolvable_paths() {
    let original = json(r#"{"x":[1],"duplicate":2,"duplicate":3}"#);
    for (bad, kind) in [
        (
            r#"{"op":"remove","path":"/duplicate"}"#,
            PatchErrorKind::AmbiguousKey,
        ),
        (
            r#"{"op":"add","path":"/x/99","value":2}"#,
            PatchErrorKind::TargetNotFound,
        ),
        (
            r#"{"op":"remove","path":"/x/00"}"#,
            PatchErrorKind::TargetNotFound,
        ),
        (
            r#"{"op":"move","from":"/x","path":"/x/0"}"#,
            PatchErrorKind::InvalidMove,
        ),
        (
            r#"{"op":"move","from":"/x/0","path":"/x/2"}"#,
            PatchErrorKind::TargetNotFound,
        ),
        (
            r#"{"op":"move","from":"/missing","path":"/missing"}"#,
            PatchErrorKind::TargetNotFound,
        ),
        (
            r#"{"op":"add","path":"/~2","value":2}"#,
            PatchErrorKind::InvalidPointer,
        ),
        (
            r#"{"op":"test","path":"/x/0","value":true}"#,
            PatchErrorKind::TestFailed,
        ),
        (
            r#"{"op":"add","path":"/z"}"#,
            PatchErrorKind::InvalidOperation,
        ),
        (
            r#"{"op":"remove","path":"/x","path":"/duplicate"}"#,
            PatchErrorKind::AmbiguousKey,
        ),
    ] {
        let mut single = original.clone();
        let error = apply_patch(&mut single, &json(&format!("[{bad}]"))).unwrap_err();
        assert_eq!((error.operation, error.kind), (Some(0), kind));
        assert_eq!(single, original);

        let mut actual = original.clone();
        let patch = json(&format!(
            r#"[{{"op":"add","path":"/first","value":0}},{bad}]"#
        ));
        let error = apply_patch(&mut actual, &patch).unwrap_err();
        assert_eq!((error.operation, error.kind), (Some(1), kind));
        assert_eq!(actual, original);
    }
    let mut target = original;
    let error = apply_patch(&mut target, &json("{}")).unwrap_err();
    assert_eq!(
        (error.operation, error.kind),
        (None, PatchErrorKind::ExpectedArray)
    );
}

#[test]
fn test_compares_numbers_exactly_without_floating_point_or_exponent_limits() {
    let zeros = "0".repeat(80);
    let nines = "9".repeat(80);
    let input = format!("[1e1{zeros},1e-1{zeros},-0e1{zeros},9007199254740993,0.00001]");
    let same = format!("[10e{nines},0.1e-{nines},0,9007199254740993.0,10e-6]");
    let mut value = json(&input);
    apply_patch(
        &mut value,
        &json(&format!(r#"[{{"op":"test","path":"","value":{same}}}]"#)),
    )
    .unwrap();
    let error = apply_patch(
        &mut value,
        &json(r#"[{"op":"test","path":"/3","value":9007199254740992}]"#),
    )
    .unwrap_err();
    assert_eq!(error.kind, PatchErrorKind::TestFailed);
    let error = apply_patch(
        &mut value,
        &json(r#"[{"op":"test","path":"/2","value":"0"}]"#),
    )
    .unwrap_err();
    assert_eq!(error.kind, PatchErrorKind::TestFailed);
}

#[test]
fn rollback_restores_array_slots_object_order_overwrites_and_the_root() {
    let original = json(
        r#"{"first":0,"x":{"child":{"n":2},"other":1},"array":[{"v":1},{"v":2},{"v":3}],"last":4}"#,
    );
    for instructions in [
        r#"{"op":"move","from":"/x/child","path":"/x"},{"op":"move","from":"/array/2","path":"/array/0"},{"op":"replace","path":"/array/1/v","value":7}"#,
        r#"{"op":"move","from":"/x/child","path":""},{"op":"add","path":"/new","value":2},{"op":"copy","from":"/n","path":"/new"}"#,
        r#"{"op":"remove","path":"/first"},{"op":"add","path":"/first","value":9},{"op":"move","from":"/array/0","path":"/x/other"},{"op":"add","path":"/array/0","value":5}"#,
        r#"{"op":"remove","path":""},{"op":"add","path":"","value":{"replacement":1}}"#,
    ] {
        let mut value = original.clone();
        let patch = json(&format!(
            r#"[{instructions},{{"op":"remove","path":"/missing"}}]"#
        ));
        let error = apply_patch(&mut value, &patch).unwrap_err();
        assert_eq!(error.kind, PatchErrorKind::TargetNotFound);
        let OwnedValue::Array(operations) = patch else {
            unreachable!()
        };
        assert_eq!(error.operation, Some(operations.len() - 1));
        assert_eq!(value, original);
    }
}

#[test]
#[ignore = "requires the pinned JSON Patch test suite in build/json-patch-tests"]
fn community_json_patch_and_rfc_examples() {
    let fixture =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../build/json-patch-tests");
    let mut count = 0;
    for file in ["spec_tests.json", "tests.json"] {
        let bytes = std::fs::read(fixture.join(file)).unwrap();
        let OwnedValue::Array(cases) = parse_owned(&bytes).unwrap() else {
            panic!("expected cases")
        };
        for case in cases {
            let field = |name: &str| case.pointer(name).unwrap();
            if field("/disabled") == Some(&OwnedValue::Bool(true)) {
                continue;
            }
            let mut actual = field("/doc").unwrap().clone();
            let patch = field("/patch").unwrap();
            let result = apply_patch(&mut actual, patch);
            let comment = field("/comment");
            if field("/error").is_some() {
                assert!(result.is_err(), "{file} {comment:?}: {patch:?}");
            } else {
                assert!(result.is_ok(), "{file} {comment:?}: {result:?}");
                if let Some(expected) = field("/expected") {
                    let verify = OwnedValue::Array(vec![OwnedValue::Object(vec![
                        ("op".into(), OwnedValue::String("test".into())),
                        ("path".into(), OwnedValue::String(String::new())),
                        ("value".into(), expected.clone()),
                    ])]);
                    assert!(
                        apply_patch(&mut actual, &verify).is_ok(),
                        "{file} {comment:?}: {actual:?} != {expected:?}"
                    );
                }
            }
            count += 1;
        }
    }
    assert!(count >= 90, "ran {count} fixtures");
    println!("{count} enabled JSON Patch and RFC examples passed");
}
