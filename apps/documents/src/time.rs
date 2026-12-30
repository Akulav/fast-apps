//! `fast-documents --time <folder> <index> words…`: measures. The index goes into a folder of its own, so that nothing
//! the user has is touched.

use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::time::Instant;

use crate::index::Index;
use crate::search::{Reader, parse, search};
use crate::work::{self, News};

pub fn run(mut arguments: impl Iterator<Item = std::ffi::OsString>) {
    let (Some(folder), Some(place)) = (arguments.next(), arguments.next()) else { return };
    let (folder, place) = (PathBuf::from(folder), PathBuf::from(place));
    let begin = Instant::now();
    let (send, receive) = channel();
    let Ok(program) = std::env::current_exe() else { return };
    let _worker = work::start(program, folder, place.clone(), move |news| drop(send.send(news)));
    let mut total = 0;
    while let Ok(Some(news)) = receive.recv() {
        match news {
            News::Total(count) => {
                total = count;
                println!("{count} documents are new, seen after {:.1?}", begin.elapsed());
            }
            News::Saved => println!("  can be searched after {:.1?}", begin.elapsed()),
            News::Error(why) => println!("{why}"),
            _ => {}
        }
    }
    println!("{total} read in {:.2?}", begin.elapsed());
    let begin = Instant::now();
    let Some(index) = Index::open(&place) else { return println!("no index") };
    let (documents, memory) = (index.list.docs.len(), index.memory() >> 10);
    let words: usize = index.segments.iter().map(|s| s.count).sum();
    let size: u64 = index.list.parts.iter().map(|p| p.size).sum::<u64>() >> 10;
    println!("opened in {:.2?}: {documents} documents, {words} words", begin.elapsed());
    println!("{} parts, {size} KB on the disk, {memory} KB in memory", index.segments.len());
    for doc in index.list.docs.iter().filter(|d| d.problem.is_some()).take(20) {
        println!("  {:?}: {}", doc.problem.unwrap(), doc.path);
    }
    for words in arguments {
        let terms = parse(&words.to_string_lossy());
        let mut times = Vec::new();
        let mut results = search(&index, &terms);
        for _ in 0..20 {
            let begin = Instant::now();
            results = search(&index, &terms);
            times.push(begin.elapsed());
        }
        times.sort();
        let begin = Instant::now();
        let best = &results.documents[..results.documents.len().min(20)];
        let hits = results.hits(best);
        let mut shown = Vec::new();
        for (one, hits) in best.iter().zip(&hits) {
            let Some(mut reader) = Reader::new(&index, one) else { continue };
            let line = reader.best(hits).and_then(|(a, b)| reader.snippet(&hits[a..b]));
            shown.push((one.doc, one.count, line));
        }
        let (found, places) = (results.documents.len(), results.places);
        println!("\n{words:?}: {found} documents, {places} places, {:.2?} (at most {:.2?})", times[10], times[19]);
        println!(
            "  20 lines of text in {:.2?}, {} KB, instead {:?}",
            begin.elapsed(),
            results.memory() >> 10,
            results.instead
        );
        for (doc, count, line) in shown.into_iter().take(3) {
            let line = line.unwrap_or_default();
            println!("  {} ({count}) p{}: {}", index.list.docs[doc as usize].path, line.part, line.text);
        }
    }
}
