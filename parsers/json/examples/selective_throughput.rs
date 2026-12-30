use std::{fmt::Write, hint::black_box, time::Instant};

use ulp_json::{parse_with_backend, select_with_backend, Options, ScanBackend};

fn full<'a>(bytes: &'a [u8], path: &str, backend: ScanBackend) -> Option<&'a str> {
    parse_with_backend(bytes, Options::default(), backend)
        .unwrap()
        .root()
        .pointer(path)
        .unwrap()
        .map(|value| value.raw())
}

fn selective<'a>(bytes: &'a [u8], path: &str, backend: ScanBackend) -> Option<&'a str> {
    select_with_backend(bytes, path, Options::default(), backend).unwrap()
}

fn compare(label: &str, bytes: &[u8], path: &str, backend: ScanBackend) {
    assert_eq!(full(bytes, path, backend), selective(bytes, path, backend));
    let measure = |projection, iterations| {
        let start = Instant::now();
        for _ in 0..iterations {
            let bytes = black_box(bytes);
            let path = black_box(path);
            let result = if projection {
                selective(bytes, path, backend)
            } else {
                full(bytes, path, backend)
            };
            black_box(result);
        }
        start.elapsed().as_secs_f64()
    };
    let mut iterations = 1;
    while measure(false, iterations) < 0.025 {
        iterations *= 2;
    }
    measure(true, iterations);
    let mut ratios = Vec::new();
    let mut selected_throughput = Vec::new();
    let mib = iterations as f64 * bytes.len() as f64 / (1024.0 * 1024.0);
    for sample in 0..13 {
        let (old, new) = if sample % 2 == 0 {
            (measure(false, iterations), measure(true, iterations))
        } else {
            let new = measure(true, iterations);
            (measure(false, iterations), new)
        };
        ratios.push(old / new);
        selected_throughput.push(mib / new);
    }
    ratios.sort_by(f64::total_cmp);
    selected_throughput.sort_by(f64::total_cmp);
    println!(
        "{label:18} {path:14} {backend:?}: {:.2}x ({:.2}–{:.2}), select {:.2} MiB/s",
        ratios[6], ratios[0], ratios[12], selected_throughput[6]
    );
}

fn main() {
    let mut ratings = b"{\"ratings\":[".to_vec();
    for index in 0..1_000_000 {
        if index != 0 {
            ratings.push(b',');
        }
        ratings.push(b'0' + (index % 10) as u8);
    }
    ratings.extend_from_slice(b"],\"id\":42}");
    let mut records = b"[".to_vec();
    for index in 0..35_000 {
        if index != 0 {
            records.push(b',');
        }
        records.extend_from_slice(b"{\"id\":42,\"values\":[true,3.14,10],\"active\":true,\"text\":\"plain and escaped \\n text\"}");
    }
    records.push(b']');

    let mut distinct_records = String::from("[");
    let mut varied_records = String::from("[");
    for index in 0..35_000 {
        if index != 0 {
            distinct_records.push(',');
            varied_records.push(',');
        }
        write!(
            distinct_records,
            "{{\"id\":{index},\"values\":[true,3.14,10],\"active\":true,\"text\":\"plain and escaped \\n text\"}}"
        )
        .unwrap();
        write!(
            varied_records,
            "{{\"id\":{index},\"values\":[{},3.14,{}],\"active\":{},\"text\":\"event {index} \\n text\"}}",
            index % 3 == 0,
            index % 100,
            index % 2 == 0,
        )
        .unwrap();
    }
    distinct_records.push(']');
    varied_records.push(']');

    for path in ["/ratings/0", "/ratings/999999", "/missing"] {
        compare("compact ratings", &ratings, path, ScanBackend::Auto);
    }
    compare(
        "compact ratings",
        &ratings,
        "/ratings/999999",
        ScanBackend::Scalar,
    );
    for path in ["/0/id", "/34999/id", "/35000/id"] {
        compare("mixed records", &records, path, ScanBackend::Auto);
    }
    for path in ["/0/id", "/34999/id", "/35000/id"] {
        compare(
            "distinct records",
            distinct_records.as_bytes(),
            path,
            ScanBackend::Auto,
        );
    }
    for path in ["/0/id", "/34999/id", "/35000/id"] {
        compare(
            "varied records",
            varied_records.as_bytes(),
            path,
            ScanBackend::Auto,
        );
    }
}
