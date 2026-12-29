use std::hint::black_box;
use std::io::{BufRead, BufReader};
use std::time::{Duration, Instant};

use ulp_json::{parse, NdjsonReader, Options, Session};

const RECORD: &[u8] = "{\"id\":42,\"text\":\"Briz · café 🌍\",\"active\":true}\n".as_bytes();
const RECORDS: usize = 100_000;

fn fresh_document(input: &[u8], count: usize) -> u64 {
    let mut reader = BufReader::new(input);
    let mut buffer = Vec::new();
    let mut sum = 0;
    for _ in 0..count {
        assert_ne!(reader.read_until(b'\n', &mut buffer).unwrap(), 0);
        let document = parse(black_box(&buffer[..buffer.len() - 1])).unwrap();
        sum += document.root().get("id").unwrap().as_u64().unwrap();
        buffer.clear();
    }
    sum
}

fn streaming_reader(input: &[u8], count: usize) -> u64 {
    let mut reader = NdjsonReader::new(BufReader::new(input), Options::default());
    let mut sum = 0;
    for _ in 0..count {
        let record = reader.next_record().unwrap().unwrap();
        sum += record.document.root().get("id").unwrap().as_u64().unwrap();
    }
    sum
}

fn reused_session(input: &[u8], count: usize) -> u64 {
    let mut reader = BufReader::new(input);
    let mut buffer = Vec::new();
    let mut session = Session::default();
    let mut sum = 0;
    for _ in 0..count {
        assert_ne!(reader.read_until(b'\n', &mut buffer).unwrap(), 0);
        let document = session
            .parse(black_box(&buffer[..buffer.len() - 1]), Options::default())
            .unwrap();
        sum += document.root().get("id").unwrap().as_u64().unwrap();
        buffer.clear();
    }
    sum
}

fn measure(run: fn(&[u8], usize) -> u64, input: &[u8], count: usize) -> Duration {
    let start = Instant::now();
    let checksum = run(black_box(input), count);
    let elapsed = start.elapsed();
    assert_eq!(checksum, 42 * count as u64);
    elapsed
}

fn main() {
    let input = RECORD.repeat(RECORDS);
    let implementations = [
        fresh_document as fn(&[u8], usize) -> u64,
        reused_session,
        streaming_reader,
    ];
    for implementation in implementations {
        measure(implementation, &input, RECORDS);
    }
    let mut first = [Vec::new(), Vec::new(), Vec::new()];
    for sample in 0..101 {
        for offset in 0..3 {
            let slot = (sample + offset) % 3;
            first[slot].push(measure(implementations[slot], &input, 1));
        }
    }
    let mut throughput = [Vec::new(), Vec::new(), Vec::new()];
    for sample in 0..13 {
        for offset in 0..3 {
            let slot = (sample + offset) % 3;
            throughput[slot].push(measure(implementations[slot], &input, RECORDS));
        }
    }
    for (slot, name) in ["read_until + parse", "read_until + Session", "NdjsonReader"]
        .into_iter()
        .enumerate()
    {
        first[slot].sort_unstable();
        throughput[slot].sort_unstable();
        let rate = input.len() as f64 / (1024.0 * 1024.0 * throughput[slot][6].as_secs_f64());
        println!(
            "{name}: {rate:.2} MiB/s, first record {} ns",
            first[slot][50].as_nanos()
        );
    }
}
