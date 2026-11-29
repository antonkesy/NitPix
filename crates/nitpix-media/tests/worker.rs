//! The decode thread protocol: show, play, loop and generations (R-11).

#![expect(clippy::expect_used, clippy::panic, reason = "test helpers fail by panicking")]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use nitpix_media::{Command, Event, HwDecode, OpenOptions, SourceWorker};

fn spawn(name: &str) -> SourceWorker {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("run through cargo");
    let path = PathBuf::from(manifest).join("../../testdata").join(name);
    SourceWorker::spawn(path, OpenOptions { hw: HwDecode::Off, ..Default::default() }, None, || {})
}

fn next_event(worker: &SourceWorker) -> Event {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(event) = worker.try_recv() {
            return event;
        }
        assert!(Instant::now() < deadline, "no event within 20 s");
        std::thread::yield_now();
    }
}

/// Frame numbers of the next `count` frame events of `generation`, skipping stale ones.
fn frames(worker: &SourceWorker, generation: u64, count: usize) -> Vec<usize> {
    let mut numbers = Vec::new();
    while numbers.len() < count {
        match next_event(worker) {
            Event::Frame { generation: g, frame, .. } if g == generation => numbers.push(frame.meta.number),
            Event::Frame { .. } => {}
            other => panic!("unexpected event {other:?}"),
        }
    }
    numbers
}

#[test]
fn r_11_show_play_and_loop() {
    let mut worker = spawn("h264_420p8_bframes.mp4");
    let Event::Opened { info, index } = next_event(&worker) else { panic!("expected Opened") };
    assert_eq!(info.video.frame_count, 60);
    assert_eq!(index.len(), 60);

    let g = worker.send(Command::Show { number: 37 });
    assert_eq!(frames(&worker, g, 1), [37]);

    let g = worker.send(Command::Play { from: 55, last: 59, loop_start: None });
    assert_eq!(frames(&worker, g, 5), [55, 56, 57, 58, 59]);
    assert!(matches!(next_event(&worker), Event::Ended { generation } if generation == g));

    // Loop A–B: 10..=12, then back to 10.
    let g = worker.send(Command::Play { from: 10, last: 12, loop_start: Some(10) });
    assert_eq!(frames(&worker, g, 7), [10, 11, 12, 10, 11, 12, 10]);

    // A new command makes queued frames stale; the next frames carry the new generation.
    let g = worker.send(Command::Show { number: 0 });
    assert_eq!(frames(&worker, g, 1), [0]);
}

#[test]
fn open_failure_is_reported() {
    let worker = spawn("does-not-exist.mp4");
    assert!(matches!(next_event(&worker), Event::OpenFailed(_)));
}
