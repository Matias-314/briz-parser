use std::{
    hint::black_box,
    path::PathBuf,
    time::{Duration, Instant},
};

use ulp_json::{parse, select, validate, Options, Session};

fn measure(label: &str, bytes: &[u8], mut run: impl FnMut(&[u8])) {
    let elapsed = |run: &mut dyn FnMut(&[u8]), iterations| {
        let start = Instant::now();
        for _ in 0..iterations {
            run(black_box(bytes));
        }
        start.elapsed()
    };
    let mut iterations = 1;
    while elapsed(&mut run, iterations) < Duration::from_millis(25) {
        iterations *= 2;
    }
    let mut samples = [Duration::ZERO; 9];
    for sample in &mut samples {
        *sample = elapsed(&mut run, iterations);
    }
    samples.sort_unstable();
    let seconds = samples[4].as_secs_f64();
    let mib = bytes.len() as f64 * iterations as f64 / 1024.0 / 1024.0;
    println!(
        "{label}: {:.2} MiB/s ({:.0} ns/document)",
        mib / seconds,
        seconds * 1e9 / iterations as f64
    );
}

fn main() {
    let fixtures = std::env::args_os()
        .nth(1)
        .map_or_else(|| PathBuf::from("build/benchmarks/datasets"), PathBuf::from);
    println!(
        "Parser profile backend: {:?}",
        Session::default().active_backend()
    );
    for file in [
        "records-1.json",
        "records-1000.json",
        "records-25000.json",
        "twitter.json",
        "long-strings.json",
    ] {
        let path = if file == "twitter.json" {
            fixtures.join("../simdjson/jsonexamples/twitter.json")
        } else {
            fixtures.join(file)
        };
        let bytes = std::fs::read(path).unwrap();
        let mut session = Session::default();
        measure(&format!("{file} cold DOM"), &bytes, |input| {
            black_box(parse(input).unwrap());
        });
        measure(&format!("{file} reused DOM"), &bytes, |input| {
            black_box(session.parse(input, Options::default()).unwrap());
        });
        measure(&format!("{file} validate"), &bytes, |input| {
            validate(input).unwrap();
        });
        measure(&format!("{file} select root"), &bytes, |input| {
            black_box(select(input, "").unwrap());
        });
    }
}
