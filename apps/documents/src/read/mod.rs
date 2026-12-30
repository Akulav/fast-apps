//! Reads the text of a document, whatever kind it is. Nothing in a file is trusted: what can't be right is left out.

mod office;
mod old;
mod pdf;

use std::fs::File;
use std::io::Read;
use std::path::Path;

/// The kinds of files that are read.
pub const EXTENSIONS: [&str; 20] = [
    "pdf", "docx", "docm", "dotx", "doc", "dot", "rtf", "odt", "pptx", "pptm", "xlsx", "xlsm", "odp", "ods", "epub",
    "html", "htm", "xhtml", "txt", "md",
];
/// A larger file is no document.
const LARGEST: u64 = 1 << 30;
/// Plain text beyond this is a log or data.
const LARGEST_TEXT: u64 = 32 << 20;

/// What a document's parts are called.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Parts {
    /// It doesn't say where its pages begin.
    #[default]
    None,
    Pages,
    Slides,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Problem {
    Password,
    /// Only pictures of pages, or fonts that don't say which letter is which.
    NoText,
    Broken,
    /// It made the reader crash or hang.
    Trouble,
    /// It would have to be downloaded first.
    Cloud,
    TooLarge,
    /// Another program had it open, or Windows didn't let us.
    Locked,
}

#[derive(Debug, Default)]
pub struct Text {
    pub text: String,
    pub parts: Parts,
    /// Where each part begins in the text.
    pub starts: Vec<usize>,
    pub problem: Option<Problem>,
}

impl Text {
    fn problem(problem: Problem) -> Text {
        Text { problem: Some(problem), ..Text::default() }
    }

    /// Another page begins here.
    fn part(&mut self) {
        self.line();
        self.starts.push(self.text.len());
    }

    /// Ends the line, unless it is empty.
    fn line(&mut self) {
        while self.text.ends_with([' ', '\t']) {
            self.text.pop();
        }
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push('\n');
        }
    }

    fn space(&mut self) {
        if !self.text.is_empty() && !self.text.ends_with(char::is_whitespace) {
            self.text.push(' ');
        }
    }
}

pub fn knows(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| EXTENSIONS.iter().any(|k| e.eq_ignore_ascii_case(k)))
}

pub fn read(path: &Path) -> Text {
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let plain = matches!(&extension[..], "txt" | "md" | "html" | "htm" | "xhtml");
    let load = || -> std::io::Result<Option<Vec<u8>>> {
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        if size > if plain { LARGEST_TEXT } else { LARGEST } {
            return Ok(None);
        }
        let mut data = Vec::with_capacity(size as usize);
        file.read_to_end(&mut data)?;
        Ok(Some(data))
    };
    let data = match load() {
        Ok(Some(data)) => data,
        Ok(None) => return Text::problem(Problem::TooLarge),
        Err(_) => return Text::problem(Problem::Locked),
    };
    // what a file is says its beginning, not its name: many a ".doc" is something else
    let start = data.trim_ascii_start();
    let mut text = if plain {
        if &extension[..] == "txt" || &extension[..] == "md" {
            Text { text: old::plain(&data), ..Text::default() }
        } else {
            office::web(&old::plain(&data))
        }
    } else if start.starts_with(b"%PDF") || extension == "pdf" {
        pdf::read(data)
    } else if data.starts_with(b"PK") {
        office::read(data)
    } else if data.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        old::word(data)
    } else if start.starts_with(b"{\\rtf") {
        old::rtf(&data)
    } else if start.starts_with(b"<") {
        office::web(&old::plain(&data))
    } else {
        Text::problem(Problem::Broken)
    };
    if text.problem.is_none() && !text.text.chars().any(char::is_alphanumeric) {
        text.problem = Some(Problem::NoText);
    }
    if text.starts.len() < 2 {
        // one page needs no number
        (text.starts, text.parts) = (Vec::new(), Parts::None);
    }
    text
}
