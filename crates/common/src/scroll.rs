//! The line at the right edge of a list: where one is in it, and something to hold on to.

use crate::canvas::{Canvas, Rect, rect};

/// How wide the strip is that can be grabbed, at 96 dpi. The line in it is thinner.
const STRIP: f32 = 14.0;

#[derive(Default)]
pub struct Line {
    /// Where the mouse holds it, from its upper end.
    held: Option<f32>,
    hot: bool,
    /// The strip it moves in, and the line itself. Both empty where everything fits.
    strip: Rect,
    line: Rect,
}

impl Line {
    /// `area`: the list. `middle`: where the middle of the line is. `shown`: the part of the list that is on the screen,
    /// between 0 and 1. `at`: how far it is scrolled, 0 at the top and 1 at the end.
    pub fn draw(&mut self, c: &Canvas, area: Rect, middle: f32, shown: f32, at: f32, ink: u32) {
        if shown.is_nan() || shown >= 1.0 {
            return self.hide();
        }
        self.place(area, middle, shown, at, c.dpi);
        let way = c.fade_of(0x5C_2011, self.hot || self.held.is_some());
        let half = (1.75 + 1.75 * way) * c.dpi;
        let line = rect(middle - half, self.line.top, middle + half, self.line.bottom);
        c.round_box(line, half / c.dpi, ink, 0.5 + 0.4 * way);
    }

    fn place(&mut self, area: Rect, middle: f32, shown: f32, at: f32, d: f32) {
        let long = area.bottom - area.top;
        let size = (long * shown).max(28.0 * d).min(long);
        let top = area.top + (long - size) * at.clamp(0.0, 1.0);
        let half = STRIP / 2.0 * d;
        self.strip = rect(middle - half, area.top, middle + half, area.bottom);
        self.line = rect(self.strip.left, top, self.strip.right, top + size);
    }

    /// There is nothing to scroll.
    pub fn hide(&mut self) {
        *self = Line::default();
    }

    fn over(&self, x: f32, y: f32) -> bool {
        // right of it is nothing else, and it is easier to hit that way
        x >= self.strip.left && x < self.strip.right && y >= self.strip.top && y < self.strip.bottom
    }

    fn at(&self, y: f32, held: f32) -> f32 {
        let way = (self.strip.bottom - self.strip.top) - (self.line.bottom - self.line.top);
        ((y - held - self.strip.top) / way.max(1.0)).clamp(0.0, 1.0)
    }

    /// The left button went down: how far the list is scrolled now, or None if it wasn't on the line. Beside the line it
    /// jumps there. The app then captures the mouse.
    pub fn grab(&mut self, x: f32, y: f32) -> Option<f32> {
        if !self.over(x, y) {
            return None;
        }
        let on = y >= self.line.top && y < self.line.bottom;
        let held = if on { y - self.line.top } else { (self.line.bottom - self.line.top) / 2.0 };
        self.held = Some(held);
        Some(self.at(y, held))
    }

    /// The mouse moved: how far the list is scrolled now, while the line is held.
    pub fn drag(&self, y: f32) -> Option<f32> {
        self.held.map(|held| self.at(y, held))
    }

    /// Notes if the mouse is on it. True if that changed, and it has to be drawn again.
    pub fn point(&mut self, x: f32, y: f32) -> bool {
        let hot = self.over(x, y);
        std::mem::replace(&mut self.hot, hot) != hot
    }

    pub fn is_hot(&self) -> bool {
        self.hot
    }

    /// The button is up, or the mouse went to another program. True if it was held.
    pub fn let_go(&mut self) -> bool {
        self.held.take().is_some()
    }
}

/// Whole rows from a wheel or a touchpad. A touchpad sends many small steps: what isn't a row yet is kept.
#[derive(Default)]
pub struct Wheel(f32);

impl Wheel {
    /// How many rows further down.
    pub fn rows(&mut self, by: f32) -> isize {
        self.steps(by * 3.0)
    }

    /// How many whole notches further down, for something that goes on one at a time.
    pub fn steps(&mut self, by: f32) -> isize {
        // the other way: what is left over from before doesn't count
        self.0 = if self.0 * by > 0.0 { -by } else { self.0 - by };
        let whole = self.0.trunc();
        self.0 -= whole;
        whole as isize
    }

    /// The same for a list that shows `fit` of `count` rows and begins with `first`.
    pub fn scroll(&mut self, by: f32, first: usize, count: usize, fit: usize) -> usize {
        first.saturating_add_signed(self.rows(by)).min(count.saturating_sub(fit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grabbing() {
        let mut line = Line::default();
        assert_eq!(line.grab(0.0, 0.0), None);
        // a quarter is shown, in the middle of the way: from 75 to 125
        line.place(rect(0.0, 0.0, 300.0, 200.0), 290.0, 0.25, 0.5, 1.0);
        assert_eq!((line.line.top, line.line.bottom), (75.0, 125.0));
        assert_eq!(line.grab(200.0, 100.0), None);
        assert_eq!(line.drag(100.0), None);
        // held where it is, it stays; it follows the mouse, and stops at both ends
        assert_eq!(line.grab(290.0, 80.0), Some(0.5));
        assert_eq!((line.drag(80.0 + 75.0), line.drag(900.0), line.drag(-900.0)), (Some(1.0), Some(1.0), Some(0.0)));
        assert!(line.let_go() && !line.let_go());
        // beside it, its middle comes to the mouse
        assert_eq!(line.grab(284.0, 25.0), Some(0.0));
        assert_eq!(line.grab(284.0, 175.0), Some(1.0));
        assert!(line.point(290.0, 5.0) && !line.point(290.0, 6.0) && line.point(100.0, 6.0));
        line.hide();
        assert_eq!(line.grab(290.0, 80.0), None);
    }

    #[test]
    fn small_steps_add_up() {
        let mut wheel = Wheel::default();
        assert_eq!(wheel.rows(-1.0), 3);
        assert_eq!((0..10).map(|_| wheel.rows(-0.1)).sum::<isize>(), 3);
        let mut wheel = Wheel::default();
        assert_eq!((wheel.rows(-0.3), wheel.rows(0.2), wheel.rows(0.2)), (0, 0, -1));
        let mut wheel = Wheel::default();
        assert_eq!(wheel.scroll(1.0, 2, 100, 10), 0);
        assert_eq!(wheel.scroll(-1.0, 89, 100, 10), 90);
        assert_eq!(wheel.scroll(-1.0, 0, 5, 10), 0);
    }
}
