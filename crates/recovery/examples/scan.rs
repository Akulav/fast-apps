//! Searches a disk image and tells how long it took: to measure a change to the engine.
//! `cargo run --release -p fast-recovery --example scan -- disk.img [quick|deep]`

use fast_recovery::device::image_device;
use fast_recovery::scan::{ScanMode, start_scan};
use fast_recovery::{ScanEvent, ScanOptions, Session, SourceSpec};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("a disk image");
    let mode = if args.next().as_deref() == Some("quick") { ScanMode::Quick } else { ScanMode::Deep };
    let source = SourceSpec { device: image_device(Path::new(&path)).expect("a disk image"), range: None };
    let size = source.device.size;
    let begin = Instant::now();
    let options = ScanOptions { mode, lock: false, ..Default::default() };
    let (_handle, events) = start_scan(source.clone(), options);
    let mut session = Session::new("measure".into(), source, mode);
    for event in events {
        match event {
            ScanEvent::Hits(batch) => session.apply(batch),
            ScanEvent::Failed(error) => panic!("{error}"),
            ScanEvent::Warning(words) => println!("{words}"),
            _ => {}
        }
    }
    let took = begin.elapsed();
    let mut kinds: BTreeMap<&str, (u32, u64)> = BTreeMap::new();
    for hit in &session.hits {
        let kind = kinds.entry(hit.kind().ext).or_default();
        *kind = (kind.0 + 1, kind.1 + hit.len);
    }
    println!("{} files in {took:.2?}, {:.0} MB/s", session.hits.len(), size as f64 / 1e6 / took.as_secs_f64());
    for (kind, (count, bytes)) in kinds {
        println!("  {kind:6} {count:6} {:10.1} MB", bytes as f64 / 1e6);
    }
}
