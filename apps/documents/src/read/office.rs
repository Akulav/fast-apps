//! Documents that are XML in a ZIP: Word, PowerPoint, Excel, OpenDocument and EPUB. Web pages too, which are read the
//! same way.

use std::borrow::Cow;
use std::io::{Cursor, Read};

use zip::ZipArchive;

use super::{Parts, Problem, Text};

/// So much of one document's XML is read. A small file can unpack to an endless one.
const MOST: u64 = 256 << 20;

enum Piece<'a> {
    /// The tag's name, and all that is in it.
    Open(&'a str, &'a str),
    Close(&'a str),
    Text(Cow<'a, str>),
}

/// Goes through XML or HTML, forgiving about mistakes.
fn pieces<'a>(data: &'a str, mut each: impl FnMut(Piece<'a>)) {
    let mut rest = data;
    while let Some(open) = memchr::memchr(b'<', rest.as_bytes()) {
        if open > 0 {
            each(Piece::Text(plain(&rest[..open])));
        }
        rest = &rest[open..];
        let skip =
            |from: usize, end: &str| memchr::memmem::find(&rest.as_bytes()[from..], end.as_bytes()).map(|i| from + i);
        if rest.starts_with("<!--") {
            let Some(end) = skip(4, "-->") else { return };
            rest = &rest[end + 3..];
        } else if rest.starts_with("<![CDATA[") {
            let Some(end) = skip(9, "]]>") else { return };
            each(Piece::Text(rest[9..end].into()));
            rest = &rest[end + 3..];
        } else {
            let Some(end) = skip(1, ">") else { return };
            let tag = &rest[1..end];
            rest = &rest[end + 1..];
            if let Some(name) = tag.strip_prefix('/') {
                each(Piece::Close(name.trim()));
            } else if !tag.starts_with(['?', '!']) {
                let whole = tag.strip_suffix('/');
                let tag = whole.unwrap_or(tag);
                let name = tag.split(|c: char| c.is_ascii_whitespace()).next().unwrap_or("");
                each(Piece::Open(name, tag));
                if whole.is_some() {
                    each(Piece::Close(name));
                }
            }
        }
    }
    if !rest.is_empty() {
        each(Piece::Text(plain(rest)));
    }
}

/// Turns "&amp;" and the like into what they stand for.
fn plain(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return text.into();
    }
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        let found = end.and_then(|end| {
            let name = &rest[1..end];
            let number = name.strip_prefix('#').map(|n| match n.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => n.parse(),
            });
            let c = match (number, name) {
                (Some(n), _) => char::from_u32(n.ok()?)?,
                (_, "amp") => '&',
                (_, "lt") => '<',
                (_, "gt") => '>',
                (_, "quot") => '"',
                (_, "apos" | "rsquo" | "lsquo") => '\'',
                (_, "nbsp") => ' ',
                (_, "shy") => '\u{AD}',
                (_, "auml") => 'ä',
                (_, "ouml") => 'ö',
                (_, "uuml") => 'ü',
                (_, "Auml") => 'Ä',
                (_, "Ouml") => 'Ö',
                (_, "Uuml") => 'Ü',
                (_, "szlig") => 'ß',
                (_, "eacute") => 'é',
                (_, "egrave") => 'è',
                (_, "agrave") => 'à',
                (_, "ccedil") => 'ç',
                (_, "mdash" | "ndash") => '–',
                _ => return None,
            };
            Some((c, end + 1))
        });
        let (c, length) = found.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[length..];
    }
    out.push_str(rest);
    out.into()
}

/// The part of a name behind the colon, for "w:t" and the like.
fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |n| n.1)
}

struct Package {
    zip: ZipArchive<Cursor<Vec<u8>>>,
    /// How much may still be unpacked.
    left: u64,
}

impl Package {
    fn part(&mut self, name: &str) -> Option<String> {
        let mut data = Vec::new();
        self.zip.by_name(name).ok()?.take(self.left).read_to_end(&mut data).ok()?;
        self.left -= data.len() as u64;
        Some(super::old::plain(&data))
    }

    fn names(&self) -> Vec<String> {
        self.zip.file_names().filter_map(|n| Some(n.ok()?.into_owned())).collect()
    }

    /// The parts whose names begin and end so, by the number between.
    fn numbered(&self, start: &str, end: &str) -> Vec<String> {
        let number = |n: &str| n.strip_prefix(start)?.strip_suffix(end)?.parse::<u32>().ok();
        let mut all: Vec<_> = self.names().into_iter().filter_map(|n| Some((number(&n)?, n))).collect();
        all.sort();
        all.into_iter().map(|n| n.1).collect()
    }
}

pub fn read(data: Vec<u8>) -> Text {
    let Ok(zip) = ZipArchive::new(Cursor::new(data)) else { return Text::problem(Problem::Broken) };
    let mut package = Package { zip, left: MOST };
    let mut out = Text::default();
    let has = |p: &Package, name: &str| p.zip.index_for_name(name).is_some();
    if has(&package, "word/document.xml") {
        out.parts = Parts::Pages;
        out.part();
        let mut names = vec!["word/document.xml".to_string()];
        for more in ["footnotes", "endnotes", "comments"] {
            names.push(format!("word/{more}.xml"));
        }
        names.extend(package.numbered("word/header", ".xml"));
        names.extend(package.numbered("word/footer", ".xml"));
        for name in names {
            if let Some(xml) = package.part(&name) {
                office(&xml, &mut out);
            }
        }
    } else if has(&package, "ppt/presentation.xml") {
        out.parts = Parts::Slides;
        for name in package.numbered("ppt/slides/slide", ".xml") {
            out.part();
            if let Some(xml) = package.part(&name) {
                office(&xml, &mut out);
            }
        }
        for name in package.numbered("ppt/notesSlides/notesSlide", ".xml") {
            if let Some(xml) = package.part(&name) {
                office(&xml, &mut out);
            }
        }
    } else if has(&package, "xl/workbook.xml") {
        let mut names = vec!["xl/sharedStrings.xml".to_string()];
        names.extend(package.numbered("xl/worksheets/sheet", ".xml"));
        for name in names {
            if let Some(xml) = package.part(&name) {
                office(&xml, &mut out);
            }
        }
    } else if has(&package, "content.xml") {
        if package.part("META-INF/manifest.xml").is_some_and(|m| m.contains("manifest:encryption-data")) {
            return Text::problem(Problem::Password);
        }
        if let Some(xml) = package.part("content.xml") {
            open_document(&xml, &mut out);
        }
    } else if has(&package, "META-INF/container.xml") {
        let page = |n: &String| [".xhtml", ".html", ".htm"].iter().any(|e| n.to_ascii_lowercase().ends_with(e));
        let mut names = package.names();
        names.retain(page);
        names.sort();
        for name in names {
            if let Some(html) = package.part(&name) {
                out.text.push_str(&web(&html).text);
            }
        }
    } else {
        return Text::problem(Problem::Broken);
    }
    out
}

/// Microsoft's: text is in "t", a paragraph is a "p". Excel has an "si" for each text.
fn office(xml: &str, out: &mut Text) {
    let (mut inside, mut twice, words) = (false, 0, out.parts == Parts::Pages);
    pieces(xml, |piece| match piece {
        Piece::Open(name, tag) => match local(name) {
            "t" => inside = true,
            "tab" if words && !tag.contains("w:pos") => out.space(),
            "br" | "cr" => {
                if tag.contains("\"page\"") {
                    out.part();
                } else {
                    out.line();
                }
            }
            "lastRenderedPageBreak" if twice == 0 => {
                // Word notes a break that somebody made here as well
                if out.starts.last() != Some(&out.text.len()) {
                    // in the middle of a line: the line stays whole
                    out.starts.push(out.text.len());
                }
            }
            // the same once more, for old versions
            "Fallback" => twice += 1,
            _ => {}
        },
        Piece::Close(name) => match local(name) {
            "t" => inside = false,
            "p" | "si" | "is" | "tr" => out.line(),
            "tc" => out.space(),
            "Fallback" => twice -= 1,
            _ => {}
        },
        Piece::Text(text) if inside && twice == 0 => out.text.push_str(&text),
        Piece::Text(_) => {}
    });
    out.line();
}

fn open_document(xml: &str, out: &mut Text) {
    let mut deep = 0;
    out.parts = Parts::Pages;
    out.part();
    pieces(xml, |piece| match piece {
        Piece::Open(name, _) => match name {
            "text:p" | "text:h" => deep += 1,
            "text:s" | "text:tab" => out.space(),
            "text:line-break" => out.line(),
            "text:soft-page-break" => out.starts.push(out.text.len()),
            "draw:page" => {
                out.parts = Parts::Slides;
                if !out.text.is_empty() {
                    out.part();
                }
            }
            _ => {}
        },
        Piece::Close(name) => match name {
            "text:p" | "text:h" => {
                deep -= 1;
                out.line();
            }
            _ => {}
        },
        Piece::Text(text) if deep > 0 => out.text.push_str(&text),
        Piece::Text(_) => {}
    });
}

pub fn web(html: &str) -> Text {
    let mut out = Text::default();
    // a script may have a "<" in it: what is in one is cut out before
    let mut rest = html;
    let small = html.to_ascii_lowercase();
    let mut hidden = Vec::new();
    for tag in ["script", "style"] {
        let (open, close) = (format!("<{tag}"), format!("</{tag}"));
        let mut from = 0;
        while let Some(a) = small[from..].find(&open).map(|i| from + i) {
            let end = small[a..].find(&close).map_or(small.len(), |i| a + i);
            hidden.push((a, end));
            from = end;
        }
    }
    hidden.sort();
    let mut kept = String::new();
    let mut at = 0;
    for (from, to) in hidden {
        if from >= at {
            kept.push_str(&html[at..from]);
            at = to;
        }
    }
    if at > 0 {
        kept.push_str(&html[at..]);
        rest = &kept;
    }
    pieces(rest, |piece| match piece {
        Piece::Open(name, _) | Piece::Close(name) => {
            let block = [
                "p",
                "br",
                "div",
                "li",
                "tr",
                "h1",
                "h2",
                "h3",
                "h4",
                "h5",
                "h6",
                "title",
                "pre",
                "section",
                "article",
                "table",
                "ul",
                "ol",
                "dt",
                "dd",
                "blockquote",
            ];
            if block.iter().any(|b| name.eq_ignore_ascii_case(b)) {
                out.line();
            } else if name.eq_ignore_ascii_case("td") || name.eq_ignore_ascii_case("th") {
                out.space();
            }
        }
        Piece::Text(text) => {
            for (i, word) in text.split(char::is_whitespace).enumerate() {
                if i > 0 {
                    out.space();
                }
                out.text.push_str(word);
            }
        }
    });
    out.line();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn package(parts: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in parts {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn word() {
        let body = "<?xml version=\"1.0\"?><w:document><w:body><w:p><w:pPr><w:tabs><w:tab w:val=\"left\" w:pos=\"9\"/></w:tabs>\
                    </w:pPr><w:r><w:t>Hel</w:t></w:r><w:r><w:t xml:space=\"preserve\">lo &amp; good </w:t><w:tab/><w:t>day</w:t>\
                    </w:r></w:p><w:p><w:r><w:br w:type=\"page\"/><w:lastRenderedPageBreak/><w:t>Second</w:t></w:r>\
                    <w:r><w:instrText>PAGE</w:instrText><w:delText>gone</w:delText></w:r></w:p>\
                    <mc:Fallback><w:t>twice</w:t></mc:Fallback></w:body></w:document>";
        let read =
            read(package(&[("word/document.xml", body), ("word/footnotes.xml", "<w:p><w:t>A note</w:t></w:p>")]));
        assert_eq!(read.text, "Hello & good day\nSecond\nA note\n");
        assert_eq!((read.parts, &read.starts[..]), (Parts::Pages, &[0, 17][..]));
    }

    #[test]
    fn others() {
        let slide = |t: &str| format!("<p:sld><a:p><a:r><a:t>{t}</a:t></a:r></a:p></p:sld>");
        let read_ = read(package(&[
            ("ppt/presentation.xml", ""),
            ("ppt/slides/slide10.xml", &slide("ten")),
            ("ppt/slides/slide2.xml", &slide("two")),
        ]));
        assert_eq!((&read_.text[..], &read_.starts[..]), ("two\nten\n", &[0, 4][..]));
        let sheet = "<sst><si><t>one</t></si><si><r><t>t</t></r><r><t>wo</t></r></si></sst>";
        assert_eq!(read(package(&[("xl/workbook.xml", ""), ("xl/sharedStrings.xml", sheet)])).text, "one\ntwo\n");
        let odt =
            "<office:text><text:h>Title</text:h><text:p>a<text:s/>b<text:span>c</text:span></text:p></office:text>";
        assert_eq!(read(package(&[("content.xml", odt)])).text, "Title\na bc\n");
        assert_eq!(read(package(&[("x", "")])).problem, Some(Problem::Broken));
    }

    #[test]
    fn web_pages() {
        let html = "<html><head><title>T&auml;st</title><style>p{}</style></head><SCRIPT>if(a<b){'<p>'}</SCRIPT>\
                    <body><p>one\n two<b>three</b><br>x &lt; y &nope; &#x41;<!-- <p>no --></p></body>";
        assert_eq!(web(html).text, "Täst\none twothree\nx < y &nope; A\n");
        assert_eq!(web("a < b <").text, "a\n");
    }
}
