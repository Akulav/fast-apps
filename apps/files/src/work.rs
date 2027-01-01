//! Work that needs an archive opened or written: it takes a while, can be stopped, and may ask for a password first.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use fast_common::shell;

use crate::archive::{self, Job, Res};
use crate::ops::{Op, numbered};
use crate::pack::{self, Change, Format};

/// Where an archive's contents go.
#[derive(Clone, Debug)]
pub enum To {
    /// Into one new folder, or as the one thing that is in it.
    New(PathBuf),
    /// Next to what is in this folder.
    Loose(PathBuf),
}

/// What happens with copies of files from an archive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Then {
    Open,
    OpenWith,
    /// An archive in an archive.
    LookInside,
}

/// Everything that can be done again once there is a password.
#[derive(Clone, Debug)]
pub enum Task {
    /// Show the folder again.
    Look,
    Files(Op),
    /// All of an archive.
    Extract(PathBuf, To),
    Lend(Vec<PathBuf>, Then),
    Pack(Vec<PathBuf>, PathBuf, Format),
}

#[derive(Default)]
pub struct Outcome {
    /// Names to select.
    pub names: Vec<String>,
    /// Said afterwards.
    pub words: Option<String>,
    pub copies: Vec<PathBuf>,
}

impl Task {
    /// The archive it is about, whose password may be missing.
    pub fn archive(&self) -> Option<PathBuf> {
        let from = |files: &[PathBuf]| archive::split(files.first()?).map(|s| s.0);
        match self {
            Task::Look | Task::Pack(..) => None,
            Task::Extract(archive, _) => Some(archive.clone()),
            Task::Lend(files, _) => from(files),
            Task::Files(Op::Copy { files, to } | Op::Move { files, to }) => {
                from(files).or_else(|| archive::split(to).map(|s| s.0))
            }
            Task::Files(_) => None,
        }
    }

    pub fn doing(&self) -> &'static str {
        match self {
            Task::Look | Task::Lend(..) => "Opening",
            Task::Pack(..) => "Packing",
            Task::Extract(..) => "Extracting",
            Task::Files(Op::Copy { to, .. } | Op::Move { to, .. }) if !archive::is_inside(to) => "Extracting",
            Task::Files(_) => "Changing the archive",
        }
    }

    /// Does the work. Call it on a thread of its own.
    pub fn run(&self, job: &Arc<Job>) -> Res<Outcome> {
        let done = |names: Vec<String>, word: &str| {
            let words = match &names[..] {
                [one] => format!("{word}: {one}"),
                many => format!("{word}: {} items", many.len()),
            };
            Outcome { names, words: Some(words), ..Default::default() }
        };
        match self {
            Task::Look => Ok(Outcome::default()),
            Task::Files(op) => files(op, job).map(|names| Outcome { names, ..Default::default() }),
            Task::Extract(path, to) => {
                let open = archive::open(path)?;
                let names = match to {
                    To::New(folder) => archive::extract_all(&open, folder, job)?,
                    To::Loose(folder) => archive::extract(&open, &[], folder, job)?,
                };
                Ok(done(names, "Extracted"))
            }
            Task::Lend(files, _) => Ok(Outcome { copies: archive::copies(files, job)?, ..Default::default() }),
            Task::Pack(files, inside, format) => Ok(done(vec![pack::pack(files, inside, *format, job)?], "Packed")),
        }
    }
}

/// Is this for an archive rather than for Windows?
pub fn is_ours(op: &Op) -> bool {
    let first = |files: &[PathBuf]| files.first().is_some_and(|f| archive::is_entry(f));
    match op {
        Op::Copy { files, to } | Op::Move { files, to } => first(files) || archive::is_inside(to),
        Op::Delete { files, .. } | Op::RenameAll { files, .. } => first(files),
        Op::Rename { file, .. } => archive::is_entry(file),
        Op::NewFolder { inside, .. } | Op::NewFile { inside, .. } => archive::is_inside(inside),
    }
}

/// An empty folder for the time a piece of work takes.
struct Passing(PathBuf);

impl Passing {
    fn new() -> Res<Passing> {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let name = format!("work-{}-{}", std::process::id(), NUMBER.fetch_add(1, Relaxed));
        let folder = shell::copies_folder().join(name);
        std::fs::create_dir_all(&folder).map_err(archive::say(&folder))?;
        Ok(Passing(folder))
    }
}

impl Drop for Passing {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn inside_of(path: &Path) -> Res<(PathBuf, String)> {
    archive::split(path).ok_or("This is not in an archive.".to_string().into())
}

fn files(op: &Op, job: &Arc<Job>) -> Res<Vec<String>> {
    match op {
        Op::Copy { files, to } | Op::Move { files, to } => {
            let from = archive::by_archive(files);
            let into = archive::split(to);
            // from one archive into another, on the way through the disk
            let passing = if from.is_empty() || into.is_none() { None } else { Some(Passing::new()?) };
            let target = passing.as_ref().map_or(to.as_path(), |p| &p.0);
            let mut names = Vec::new();
            for (path, picked) in &from {
                names.extend(archive::extract(&*archive::open(path)?, picked, target, job)?);
            }
            let Some((archive, inside)) = into else { return Ok(names) };
            let files = if from.is_empty() { files.clone() } else { names.iter().map(|n| target.join(n)).collect() };
            pack::change(&archive, &Change::Add { files, inside }, job)
        }
        Op::Delete { files, .. } => {
            for (archive, names) in archive::by_archive(files) {
                pack::change(&archive, &Change::Delete(names), job)?;
            }
            Ok(Vec::new())
        }
        Op::Rename { file, name } => {
            let (archive, from) = inside_of(file)?;
            pack::change(&archive, &Change::Rename(vec![(from, name.clone())]), job)
        }
        Op::RenameAll { files, stem } => {
            let mut names = Vec::new();
            for (archive, from) in archive::by_archive(files) {
                let start = names.len() + 1;
                let new = |(i, f): (usize, String)| {
                    let name = numbered(Path::new(&f), stem, start + i);
                    (f, name)
                };
                let pairs = from.into_iter().enumerate().map(new).collect();
                names.extend(pack::change(&archive, &Change::Rename(pairs), job)?);
            }
            Ok(names)
        }
        Op::NewFolder { inside, name } => {
            let (archive, inside) = inside_of(inside)?;
            pack::change(&archive, &Change::NewFolder { inside, name: name.clone() }, job)
        }
        Op::NewFile { inside, name } => {
            let (archive, inside) = inside_of(inside)?;
            let passing = Passing::new()?;
            let file = passing.0.join(name);
            std::fs::File::create_new(&file).map_err(archive::say(&file))?;
            pack::change(&archive, &Change::Add { files: vec![file], inside }, job)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An archive in a folder is a file like any other: only what is in it is for us.
    #[test]
    fn archives_are_files_too() {
        let top = std::env::temp_dir().join(format!("fast-files-whole-{}", std::process::id()));
        std::fs::create_dir_all(top.join("to")).unwrap();
        for name in ["a.tar.gz", "b.rar", "c.zip", "d.7z", "e.gz", "f.iso"] {
            let (file, to) = (top.join(name), top.join("to"));
            std::fs::write(&file, "x").unwrap();
            let all = |files: Vec<PathBuf>| {
                [
                    Op::Delete { files: files.clone(), forever: false },
                    Op::Delete { files: files.clone(), forever: true },
                    Op::Copy { files: files.clone(), to: to.clone() },
                    Op::Move { files: files.clone(), to: to.clone() },
                    Op::RenameAll { files: files.clone(), stem: "x".into() },
                    Op::Rename { file: files[0].clone(), name: "x".into() },
                ]
            };
            assert!(all(vec![file.clone()]).iter().all(|op| !is_ours(op)), "{name}");
            assert!(archive::by_archive(std::slice::from_ref(&file)).is_empty(), "{name}");
            if archive::kind(name).is_some() {
                assert!(all(vec![file.join("in it")]).iter().all(is_ours), "{name}");
                assert!(is_ours(&Op::Copy { files: vec![to.join("x")], to: file.clone() }), "{name}");
            }
            let op = Op::Delete { files: vec![file.clone()], forever: false };
            let gone = crate::ops::run(Default::default(), &op, None).unwrap().unwrap();
            assert!(!file.exists(), "{name}");
            // tests leave nothing in the recycle bin
            let card = crate::progress::Transfer::back("", &[], || ());
            crate::ops::undo(Default::default(), &gone, &card).unwrap();
            assert!(file.exists(), "{name}");
        }
        std::fs::remove_dir_all(&top).unwrap();
    }
}
