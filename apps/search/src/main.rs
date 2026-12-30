//! Fast Search: an index of every file name on this PC, kept in memory by a Windows service, and a command line for it.
//! See docs/SEARCH.md.

mod drives;
mod index;
mod indexer;
mod ntfs;
mod server;
mod service;
mod walk;

use std::process::ExitCode;
use std::time::Instant;

use fast_common::VERSION;
use fast_common::search::{self, Client, Reply, Request, Sort};
use fast_common::service::{Job, State};
use windows::Win32::System::Console::SetConsoleOutputCP;

const HELP: &str = "\
Fast Search finds any file on this PC at once. Made by Akulav.

  fast-search find <words>     the 50 best matches (-n 200 for more)
  fast-search status           is the service on, and what does it know
  fast-search start | stop     turns the service on or off
  fast-search install          installs the service and starts it (as administrator)
  fast-search remove           stops the service and removes it (as administrator)
  fast-search run              the same as the service, here in the terminal (as administrator)
  fast-search run <folder>     only for one folder; needs no administrator
  fast-search bench <words>    how long a search takes

What can be searched for:
  holiday rome      both words, in any order          *.jpg  ext:jpg,png   types of files
  \"in rome\"         exactly this                      size:>100mb          sizes
  !paris            not this                          date:today  date:2026-12
  photos\\ rome      in a folder with this name        folder:  file:       only these
";

fn main() -> ExitCode {
    let _ = unsafe { SetConsoleOutputCP(65001) }; // UTF-8
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (command, rest) = arguments.split_first().map_or(("help", &[][..]), |(c, r)| (c.as_str(), r));
    let done = match command {
        "find" => find(rest),
        "bench" => bench(&rest.join(" ")),
        "status" => status(),
        "start" => fast_common::service::run(Job::Start).map(|_| println!("On.")),
        "stop" => fast_common::service::run(Job::Stop).map(|_| println!("Off.")),
        "install" => service::install().map(|_| println!("Installed and started.")),
        "remove" | "uninstall" => service::remove().map(|_| println!("Removed.")),
        "service" => service::run(),
        "run" => {
            let drives = rest.first().map_or_else(drives::follow, |folder| drives::only(folder));
            server::serve(drives).map_err(|e| format!("Is the service on already? {}", e.message()))
        }
        "version" | "--version" => {
            println!("{VERSION}");
            Ok(())
        }
        _ => {
            print!("{HELP}");
            Ok(())
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

const OFF: &str = "The service is not on. `fast-search status` says more.";

fn question(query: &str, limit: u32) -> Request {
    Request::Search { query: query.into(), folder: String::new(), sort: Sort::Rank, descending: false, limit }
}

fn find(words: &[String]) -> Result<(), String> {
    let (limit, words) = match words {
        [n, limit, rest @ ..] if n == "-n" => (limit.parse().map_err(|_| "-n needs a number.")?, rest),
        all => (50, all),
    };
    // the terminal took the quotation marks away: a word with a space had some
    let words: Vec<String> =
        words.iter().map(|w| if w.contains(' ') { format!("\"{w}\"") } else { w.clone() }).collect();
    match search::ask(&question(&words.join(" "), limit)).map_err(|_| OFF)? {
        Reply::Found { total, items } => {
            print!("{}", server::show(&items, total));
            Ok(())
        }
        Reply::Failed(why) => Err(why),
        _ => Err("An answer to another question.".into()),
    }
}

fn status() -> Result<(), String> {
    match fast_common::service::state() {
        State::Missing => println!("Not installed. `fast-search install` as administrator changes that."),
        State::Stopped => println!("Installed, but off."),
        State::Working => println!("Starting or stopping."),
        State::Running(s) => println!("{}\nVersion {}, drives read in {} ms.", s.describe(), s.version, s.took),
    }
    Ok(())
}

fn bench(query: &str) -> Result<(), String> {
    let mut client = Client::connect().map_err(|_| OFF)?;
    let (mut times, mut found) = (Vec::new(), 0);
    for _ in 0..100 {
        let start = Instant::now();
        if let Reply::Found { total, .. } = client.ask(&question(query, 200)).map_err(|e| e.to_string())? {
            found = total;
        }
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    println!("{found} matches in {:.1} ms (middle of 100), {:.1} ms (worst)", times[50], times[99]);
    Ok(())
}
