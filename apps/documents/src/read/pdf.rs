//! PDFs. `hayro` goes through what a page draws; here only its letters matter. A PDF knows no words or lines, just
//! letters in places: where a gap is wide enough, there was a space.

use std::panic::{AssertUnwindSafe, catch_unwind};

use hayro_interpret::font::{Glyph, GlyphRun};
use hayro_interpret::hayro_cmap::BfString;
use hayro_interpret::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro_interpret::kurbo::{Affine, BezPath, Point, Rect};
use hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache,
    InterpreterSettings, SoftMask, interpret_page,
};

use super::{Parts, Problem, Text};

/// Between two letters, in parts of their size.
const GAP: f64 = 0.18;
/// So far above or below, and it is another line.
const LINE: f64 = 0.5;

#[derive(Default)]
struct Letters {
    text: String,
    /// Where the last letter ended, and its size.
    end: Option<(Point, f64)>,
    /// Where the last piece began, and its place in the text.
    last: Option<(Point, usize)>,
    unknown: usize,
}

impl<'a> Device<'a> for Letters {
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        let Some(first) = run.glyphs().first() else { return };
        let began = props.transform * first.transform() * Point::ZERO;
        let mut piece = String::new();
        let mut end = self.end;
        for glyph in run.glyphs() {
            let place = props.transform * glyph.transform();
            let width = match &**glyph {
                Glyph::Outline(g) => g.advance_width(),
                Glyph::Type3(g) => g.advance_width(),
            };
            let [a, b, c, d, x, y] = place.as_coeffs();
            let (along, size) = (a.hypot(b).max(1e-9), c.hypot(d) * 1000.0);
            if let Some((last, before)) = end {
                let (dx, dy) = (x - last.x, y - last.y);
                let size = size.max(before).max(0.1);
                let right = (dx * a + dy * b) / along;
                if ((dx * b - dy * a) / along).abs() > size * LINE {
                    piece.push('\n');
                } else if right > size * GAP || right < -size {
                    piece.push(' ');
                }
            }
            match glyph.as_unicode() {
                Some(BfString::Char(c)) => piece.push(c),
                Some(BfString::String(s)) => piece.push_str(&s),
                None => {
                    self.unknown += 1;
                    piece.push('\u{FFFD}');
                }
            }
            end = Some((place * Point::new(width.unwrap_or(500.0).into(), 0.0), size));
        }
        // letters are made bold, or get an edge, by drawing them twice in nearly the same place
        if let (Some((from, at)), Some((_, size))) = (self.last, end)
            && from.distance(began) < size * 0.1
            && self.text[at..].trim() == piece.trim()
        {
            return;
        }
        self.last = Some((began, self.text.len()));
        self.text.push_str(&piece);
        self.end = end;
    }

    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn draw_rect(&mut self, _: &Rect, _: DrawProps<'a>, _: &DrawMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_clip_rect(&mut self, _: &Rect) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode, _: bool, _: bool) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

pub fn read(data: Vec<u8>) -> Text {
    let pdf = match catch_unwind(|| Pdf::new(data)) {
        Ok(Ok(pdf)) => pdf,
        Ok(Err(LoadPdfError::Decryption(DecryptionError::PasswordProtected))) => {
            return Text::problem(Problem::Password);
        }
        _ => return Text::problem(Problem::Broken),
    };
    let mut out = Text { parts: Parts::Pages, ..Text::default() };
    let (mut cache, mut unknown) = (InterpreterCache::new(), 0);
    let settings = InterpreterSettings::default();
    for page in pdf.pages().iter() {
        out.part();
        // one bad page must not take the others along
        let read = catch_unwind(AssertUnwindSafe(|| {
            let mut letters = Letters::default();
            let (width, height) = page.render_dimensions();
            let place = Affine::new(page.initial_transform(true).as_coeffs().map(f64::from));
            let area = Rect::new(0.0, 0.0, width.into(), height.into());
            let mut context = Context::new(place, area, &cache, pdf.xref(), settings.clone());
            interpret_page(page, &mut context, &mut letters);
            letters
        }));
        match read {
            Ok(letters) => {
                unknown += letters.unknown;
                tidy(&letters.text, &mut out.text);
            }
            Err(_) => cache = InterpreterCache::new(),
        }
    }
    let letters = out.text.chars().filter(|c| !c.is_whitespace()).count();
    if unknown * 2 > letters {
        return Text::problem(Problem::NoText);
    }
    out
}

/// Joins words that were divided at the end of a line, and leaves out what says nothing.
fn tidy(text: &str, out: &mut String) {
    let from = out.len();
    for line in text.lines() {
        let line = line.trim();
        let small = line.starts_with(char::is_lowercase);
        if small && out.len() > from && out.ends_with("-\n") && out[..out.len() - 2].ends_with(char::is_alphabetic) {
            out.truncate(out.len() - 2);
        }
        let mut space = false;
        for c in line.chars() {
            if c.is_whitespace() || c.is_control() {
                space = true;
            } else {
                if std::mem::take(&mut space) {
                    out.push(' ');
                }
                out.push(c);
            }
        }
        if !line.is_empty() {
            out.push('\n');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divided_words() {
        let mut out = String::from("before-\n");
        tidy("a docu-\nment  with\t gaps\n\nWell-\nKnown 3-\nfold", &mut out);
        assert_eq!(out, "before-\na document with gaps\nWell-\nKnown 3-\nfold\n");
    }

    #[test]
    fn nonsense() {
        assert_eq!(read(b"%PDF-1.7 nothing".to_vec()).problem, Some(Problem::Broken));
        assert_eq!(read(Vec::new()).problem, Some(Problem::Broken));
    }
}
