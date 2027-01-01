//! Highlights that move like things do: they glide to what is under the mouse and settle softly. The canvas keeps them
//! between two drawings (`Canvas::glow`, `Canvas::fade`) and draws on only until they have settled.

use crate::canvas::{Rect, inset, rect};

/// How a highlight looks and moves.
#[derive(Clone, Copy)]
pub struct Look {
    pub rgb: u32,
    pub alpha: f32,
    /// With a thin line around it.
    pub line: bool,
    /// Goes a little too far and swings back.
    pub bouncy: bool,
}

/// One number on a spring.
#[derive(Clone, Copy, Default)]
struct Spring {
    at: f32,
    speed: f32,
}

impl Spring {
    /// `most`: how far it may go beyond the target, so that a long way doesn't end in a wild swing.
    fn step(&mut self, target: f32, time: f32, bouncy: bool, most: f32) {
        let (response, damping) = if bouncy { (0.24, 0.68) } else { (0.16, 0.92) };
        let pull = std::f32::consts::TAU / response;
        let steps = (time * 500.0).ceil().max(1.0);
        let dt = time / steps;
        for _ in 0..steps as usize {
            let before = self.at - target;
            self.speed += (-pull * pull * before - 2.0 * damping * pull * self.speed) * dt;
            self.at += self.speed * dt;
            let after = self.at - target;
            let beyond = before * after <= 0.0 || (before.abs() <= most && self.speed * after > 0.0);
            if after.abs() > most && beyond {
                (self.at, self.speed) = (target + most.copysign(after), 0.0);
            }
        }
    }

    fn rests(&self, target: f32) -> bool {
        (self.at - target).abs() < 0.1 && self.speed.abs() < 4.0
    }
}

/// Moves a value between 0 and 1 a part of the way. True once it is there.
pub fn ease(value: &mut f32, target: f32, time: f32) -> bool {
    *value += (target - *value) * (1.0 - (-time / 0.045).exp());
    if (*value - target).abs() < 0.01 {
        *value = target;
    }
    *value == target
}

/// A box that follows its target.
#[derive(Clone, Default)]
pub struct Glow {
    edges: [Spring; 4],
    radius: f32,
    pub alpha: f32,
    /// Where it should be, said by what is highlighted while that is drawn.
    pub target: Option<(Rect, f32)>,
}

impl Glow {
    /// This one, on its way to somewhere else.
    pub fn towards(&self, target: Option<(Rect, f32)>) -> Glow {
        Glow { target, ..self.clone() }
    }

    /// True once it has settled. `still`: the user doesn't want animations.
    pub fn step(&mut self, time: f32, bouncy: bool, dpi: f32, still: bool) -> bool {
        let Some((area, radius)) = self.target else {
            if still {
                self.alpha = 0.0;
            }
            return ease(&mut self.alpha, 0.0, time);
        };
        let edges = |r: Rect| [r.left, r.top, r.right, r.bottom];
        if still || self.alpha < 0.05 {
            // it grows out of where it appears, instead of coming from where it was long ago
            let room = (area.right - area.left).min(area.bottom - area.top) / 4.0;
            let by = if still { 0.0 } else { room.min(if bouncy { 8.0 } else { 3.0 } * dpi) };
            self.edges = edges(inset(area, by)).map(|at| Spring { at, speed: 0.0 });
            self.radius = radius;
        }
        if still {
            self.alpha = 1.0;
            return true;
        }
        let mut done = ease(&mut self.alpha, 1.0, time);
        self.radius += (radius - self.radius) * (1.0 - (-time / 0.035).exp());
        for (edge, target) in self.edges.iter_mut().zip(edges(area)) {
            edge.step(target, time, bouncy, 5.0 * dpi);
            if edge.rests(target) {
                *edge = Spring { at: target, speed: 0.0 };
            } else {
                done = false;
            }
        }
        done
    }

    pub fn area(&self) -> (Rect, f32) {
        let [left, top, right, bottom] = self.edges.map(|e| e.at);
        (rect(left, top, right.max(left), bottom.max(top)), self.radius)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Follows from one box to another: how long it takes, and how far the bottom edge goes beyond.
    fn follow(from: Rect, to: Rect, bouncy: bool, rate: f32) -> (f32, f32) {
        let mut glow = Glow { target: Some((from, 7.0)), ..Default::default() };
        while !glow.step(1.0 / rate, bouncy, 1.0, false) {}
        glow.target = Some((to, 7.0));
        let (mut time, mut beyond) = (0.0, 0.0f32);
        while !glow.step(1.0 / rate, bouncy, 1.0, false) {
            let area = glow.area().0;
            assert!(area.right > area.left && area.bottom > area.top);
            let way = (to.bottom - from.bottom).signum();
            beyond = beyond.max((area.bottom - to.bottom) * way);
            time += 1.0 / rate;
            assert!(time < 2.0, "it never settles");
        }
        assert_eq!(glow.area().0.bottom, to.bottom);
        (time, beyond)
    }

    #[test]
    fn follows_and_settles() {
        let row = |at: f32| rect(10.0, at * 32.0, 700.0, at * 32.0 + 30.0);
        let whole = rect(0.0, 0.0, 800.0, 1200.0);
        for rate in [30.0, 60.0, 144.0, 240.0] {
            let (time, beyond) = follow(row(1.0), row(2.0), true, rate);
            assert!(time < 0.6 && beyond > 0.5 && beyond <= 5.01, "{rate}: {time} s, {beyond}");
            let (time, beyond) = follow(row(1.0), row(2.0), false, rate);
            assert!(time < 0.35 && beyond < 1.0, "{rate}: {time} s, {beyond}");
            // from a whole folder to one row and back: never inside out
            assert!(follow(whole, row(3.0), true, rate).1 <= 5.01 && follow(row(3.0), whole, true, rate).1 <= 5.01);
        }
    }

    #[test]
    fn without_animations() {
        let area = rect(1.0, 2.0, 30.0, 40.0);
        let mut glow = Glow { target: Some((area, 7.0)), ..Default::default() };
        assert!(glow.step(0.01, true, 1.0, true) && glow.area().0 == area && glow.alpha == 1.0);
        glow.target = None;
        assert!(glow.step(0.01, true, 1.0, true) && glow.alpha == 0.0);
    }
}
