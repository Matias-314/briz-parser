use std::{
    hint::black_box,
    time::{Duration, Instant},
};

use ulp_json::{apply_merge_patch, apply_patch, parse, parse_owned, write_compact, write_pretty};

const RECORDS: usize = 25_000;
const SAMPLES: usize = 13;
const WRITES: usize = 4;

fn write_rate(label: &str, bytes: usize, expected: &[u8], mut write: impl FnMut(&mut Vec<u8>)) {
    let mut output = Vec::with_capacity(expected.len());
    let mut samples = [0.0; SAMPLES];
    for elapsed in &mut samples {
        let start = Instant::now();
        for _ in 0..WRITES {
            output.clear();
            write(&mut output);
            black_box(&output);
        }
        *elapsed = start.elapsed().as_secs_f64();
        assert_eq!(output, expected);
    }
    samples.sort_by(f64::total_cmp);
    let mib = bytes as f64 * WRITES as f64 / (1024.0 * 1024.0);
    println!("{label}: {:.2} MiB/s", mib / samples[SAMPLES / 2]);
}

fn edit_latency(
    label: &str,
    tree: &ulp_json::OwnedValue,
    mut edit: impl FnMut(&mut ulp_json::OwnedValue),
) {
    let mut iterations = 1;
    let mut calibration = tree.clone();
    loop {
        let start = Instant::now();
        for _ in 0..iterations {
            edit(black_box(&mut calibration));
        }
        if start.elapsed() >= Duration::from_millis(20) {
            break;
        }
        iterations *= 2;
    }
    drop(calibration);
    let mut samples = [0.0; SAMPLES];
    for elapsed in &mut samples {
        let mut document = tree.clone();
        let start = Instant::now();
        for _ in 0..iterations {
            edit(black_box(&mut document));
        }
        *elapsed = start.elapsed().as_secs_f64();
        assert_eq!(
            document.pointer("/meta/state").unwrap(),
            Some(&ulp_json::OwnedValue::String("published".into()))
        );
    }
    samples.sort_by(f64::total_cmp);
    let micros = samples[SAMPLES / 2] * 1_000_000.0 / iterations as f64;
    println!("{label}: {micros:.3} us/edit");
}

fn main() {
    let row =
        r#"  { "id": 42, "text": "Briz · café 🚀 \"quoted\"", "values": [true, 3.14e0, null] }"#;
    let mut input = br#"{"meta":{"state":"draft"},"records":["#.to_vec();
    for index in 0..RECORDS {
        if index != 0 {
            input.extend_from_slice(b",\n");
        }
        input.extend_from_slice(row.as_bytes());
    }
    input.extend_from_slice(b"]}");
    let document = parse(&input).unwrap();
    let tree = ulp_json::OwnedValue::from(document.root());
    let mut compact = Vec::new();
    let mut pretty = Vec::new();
    write_compact(document.root(), &mut compact).unwrap();
    write_pretty(document.root(), &mut pretty).unwrap();
    assert_eq!(parse_owned(&compact).unwrap(), tree);
    assert_eq!(parse_owned(&pretty).unwrap(), tree);

    write_rate("Borrowed compact", input.len(), &compact, |output| {
        write_compact(document.root(), output).unwrap()
    });
    write_rate("Borrowed pretty", input.len(), &pretty, |output| {
        write_pretty(document.root(), output).unwrap()
    });
    write_rate("Editable compact", input.len(), &compact, |output| {
        tree.write_compact(output).unwrap()
    });
    write_rate("Editable pretty", input.len(), &pretty, |output| {
        tree.write_pretty(output).unwrap()
    });

    let patch =
        parse_owned(br#"[{"op":"replace","path":"/meta/state","value":"published"}]"#).unwrap();
    let merge = parse_owned(br#"{"meta":{"state":"published"}}"#).unwrap();
    edit_latency("JSON Patch", &tree, |document| {
        apply_patch(document, &patch).unwrap()
    });
    let batch = parse_owned(br#"[{"op":"replace","path":"/meta/state","value":"published"},{"op":"test","path":"/meta/state","value":"published"}]"#).unwrap();
    edit_latency("JSON Patch batch", &tree, |document| {
        apply_patch(document, &batch).unwrap()
    });
    edit_latency("JSON Merge Patch", &tree, |document| {
        apply_merge_patch(document, &merge).unwrap()
    });
}
