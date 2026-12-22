//! Uncached Form scene construction. No app scheduling, drawing or device I/O.
use std::{hint::black_box, time::Instant};

const BUILD: &str = include_str!("../after/crates/form-mermaid/tests/fixtures/build.mmd");
const CHAT: &str = include_str!("../after/crates/form-mermaid/tests/fixtures/chat.mmd");
const RUNS: usize = 101;

fn time<T>(layout: fn(&str) -> Option<T>, input: &str) -> u128 {
    let start = Instant::now();
    let scene = black_box(layout(black_box(input)));
    let elapsed = start.elapsed().as_nanos();
    assert!(scene.is_some());
    elapsed
}

fn report(name: &str, mut samples: Vec<u128>) {
    println!("{name} ns: {samples:?}");
    samples.sort_unstable();
    println!("{name} median ns: {}", samples[RUNS / 2]);
}

#[test]
fn measure() {
    let svg = include_bytes!("../after/crates/form-mermaid/tests/fixtures/build.svg");
    assert_eq!(before::render(BUILD).unwrap(), svg);
    assert_eq!(after::render(BUILD).unwrap(), svg);
    let old = before::layout(BUILD).unwrap();
    let new = after::layout(BUILD).unwrap();
    assert_eq!((new.nodes.len(), new.edges.len()), (7, 9));
    assert_eq!(format!("{old:?}"), format!("{new:?}"));

    let mut before = Vec::with_capacity(RUNS);
    let mut after = Vec::with_capacity(RUNS);
    for i in 0..(6 + RUNS) {
        let (a, b) = if i % 2 == 0 {
            (time(before::layout, BUILD), time(after::layout, BUILD))
        } else {
            let b = time(after::layout, BUILD);
            (time(before::layout, BUILD), b)
        };
        if i >= 6 {
            before.push(a);
            after.push(b);
        }
    }
    report("build before", before);
    report("build after", after);

    // This operation did not finish on the original build. No ratio for it.
    assert!(before::layout(CHAT).is_none());
    let svg = include_bytes!("../after/crates/form-mermaid/tests/fixtures/chat.svg");
    assert_eq!(after::render(CHAT).unwrap(), svg);
    let chat = after::layout(CHAT).unwrap();
    assert_eq!((chat.nodes.len(), chat.edges.len()), (14, 17));
    for _ in 0..6 {
        time(after::layout, CHAT);
    }
    report(
        "chat after",
        (0..RUNS).map(|_| time(after::layout, CHAT)).collect(),
    );
}
