use std::hint::black_box;
use std::io::{BufRead, BufReader};
use std::time::{Duration, Instant};

use ulp_json::{parse, JsonReader, NdjsonReader, Options, Session, Value};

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

fn read_json(
    reader: &mut JsonReader<BufReader<&[u8]>>,
    count: usize,
    id: impl Fn(Value<'_, '_>) -> u64,
) -> u64 {
    (0..count)
        .map(|_| id(reader.next_value().unwrap().unwrap().document.root()))
        .sum()
}

fn id(value: Value<'_, '_>) -> u64 {
    value.get("id").unwrap().as_u64().unwrap()
}

fn json_sequence(input: &[u8], count: usize) -> u64 {
    read_json(
        &mut JsonReader::new(BufReader::new(input), Options::default()),
        count,
        id,
    )
}

#[cfg(feature = "serde")]
fn typed_sequence(input: &[u8], count: usize) -> u64 {
    #[derive(serde::Deserialize)]
    struct Id {
        id: u64,
    }
    read_json(
        &mut JsonReader::new(BufReader::new(input), Options::default()),
        count,
        |value| ulp_json::serde::from_value::<Id>(value).unwrap().id,
    )
}

fn json_array(input: &[u8], count: usize) -> u64 {
    let mut reader = JsonReader::array(BufReader::new(input), Options::default());
    let sum = read_json(&mut reader, count, id);
    assert!(reader.next_value().unwrap().is_none());
    sum
}

fn dom_array(input: &[u8], _: usize) -> u64 {
    parse(input)
        .unwrap()
        .root()
        .elements()
        .unwrap()
        .map(id)
        .sum()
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
        (
            "read_until + parse",
            fresh_document as fn(&[u8], usize) -> u64,
        ),
        ("read_until + Session", reused_session),
        ("NdjsonReader", streaming_reader),
        ("JsonReader sequence", json_sequence),
        #[cfg(feature = "serde")]
        ("JsonReader sequence + Serde", typed_sequence),
    ];
    for (_, implementation) in implementations {
        measure(implementation, &input, RECORDS);
    }
    let mut first = vec![Vec::new(); implementations.len()];
    for sample in 0..101 {
        for offset in 0..implementations.len() {
            let slot = (sample + offset) % implementations.len();
            first[slot].push(measure(implementations[slot].1, &input, 1));
        }
    }
    let mut throughput = vec![Vec::new(); implementations.len()];
    for sample in 0..13 {
        for offset in 0..implementations.len() {
            let slot = (sample + offset) % implementations.len();
            throughput[slot].push(measure(implementations[slot].1, &input, RECORDS));
        }
    }
    for (slot, (name, _)) in implementations.into_iter().enumerate() {
        first[slot].sort_unstable();
        throughput[slot].sort_unstable();
        let rate = input.len() as f64 / (1024.0 * 1024.0 * throughput[slot][6].as_secs_f64());
        println!(
            "{name}: {rate:.2} MiB/s, first record {} ns",
            first[slot][50].as_nanos()
        );
    }

    let mut array = Vec::with_capacity(input.len() + 1);
    array.push(b'[');
    for i in 0..RECORDS {
        if i != 0 {
            array.push(b',');
        }
        array.extend_from_slice(&RECORD[..RECORD.len() - 1]);
    }
    array.push(b']');
    let implementations = [
        ("Array DOM", dom_array as fn(&[u8], usize) -> u64),
        ("JsonReader array", json_array),
    ];
    let mut batches = [[Duration::ZERO; 13]; 2];
    for (_, run) in implementations {
        measure(run, &array, RECORDS);
    }
    for sample in 0..13 {
        for offset in 0..2 {
            let slot = (sample + offset) % 2;
            batches[slot][sample] = measure(implementations[slot].1, &array, RECORDS);
        }
    }
    for (slot, (name, _)) in implementations.into_iter().enumerate() {
        batches[slot].sort_unstable();
        let rate = array.len() as f64 / (1024.0 * 1024.0 * batches[slot][6].as_secs_f64());
        println!("{name}: {rate:.2} MiB/s");
    }
}
