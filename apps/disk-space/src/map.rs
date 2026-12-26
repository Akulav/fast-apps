//! Where every file and folder goes on the map: boxes as large as what they stand for, as square as possible
//! (Bruls, Huizing and van Wijk: Squarified Treemaps).

use fast_common::canvas::{Rect, inset, rect};
use fast_common::search::Node;

use crate::tree::Kind;

/// One box of the map.
pub struct Tile {
    pub area: Rect,
    /// The names of the folders from the open one down to this, and its own.
    pub steps: Vec<String>,
    pub size: u64,
    /// None: a folder.
    pub kind: Option<Kind>,
    /// The folder's name is written along its top.
    pub headed: bool,
}

/// Lays out what is in a folder. Boxes come after the ones they are in. `d` is the scale of the screen.
pub fn lay_out(folder: &Node, area: Rect, d: f32) -> Vec<Tile> {
    let mut tiles = Vec::new();
    fill(folder, area, d, &mut Vec::new(), &mut tiles);
    tiles
}

fn fill(folder: &Node, area: Rect, d: f32, steps: &mut Vec<String>, tiles: &mut Vec<Tile>) {
    let sizes: Vec<f64> = folder.children.iter().map(|c| c.size as f64).collect();
    let gap = 1.0 * d;
    for (child, spot) in folder.children.iter().zip(squarify(&sizes, folder.size as f64, area)) {
        let (width, height) = (spot.right - spot.left, spot.bottom - spot.top);
        if width.min(height) < 3.0 * d {
            continue; // too small to see or to point at
        }
        steps.push(child.name.clone());
        let area = inset(spot, gap);
        let headed = child.folder && width > 56.0 * d && height > 44.0 * d;
        let kind = (!child.folder).then(|| Kind::of(&child.name));
        tiles.push(Tile { area, steps: steps.clone(), size: child.size, kind, headed });
        if child.folder && width.min(height) > 10.0 * d {
            let head = if headed { 22.0 * d } else { 2.0 * d };
            let inner = rect(area.left + 2.0 * d, area.top + head, area.right - 2.0 * d, area.bottom - 2.0 * d);
            fill(child, inner, d, steps, tiles);
        }
        steps.pop();
    }
}

/// Divides a box between sizes, the largest first. What they don't add up to of `total` stays free at the end.
fn squarify(sizes: &[f64], total: f64, area: Rect) -> Vec<Rect> {
    let mut places = Vec::with_capacity(sizes.len());
    let (mut left, mut top) = (area.left as f64, area.top as f64);
    let (mut width, mut height) = ((area.right - area.left) as f64, (area.bottom - area.top) as f64);
    let total = total.max(sizes.iter().sum());
    if width <= 0.0 || height <= 0.0 || total <= 0.0 {
        return vec![Rect::default(); sizes.len()];
    }
    let scale = width * height / total;
    let mut at = 0;
    while at < sizes.len() {
        // a row along the shorter side takes boxes for as long as they get more square
        let side = width.min(height).max(1e-6);
        let worst = |sum: f64, largest: f64, smallest: f64| {
            let s = sum * sum;
            (side * side * largest / s).max(s / (side * side * smallest.max(1e-9)))
        };
        let largest = sizes[at] * scale;
        let (mut sum, mut end) = (largest, at + 1);
        while end < sizes.len() {
            let next = sizes[end] * scale;
            if worst(sum + next, largest, next) > worst(sum, largest, sizes[end - 1] * scale) {
                break;
            }
            sum += next;
            end += 1;
        }
        let thick = sum / side;
        let mut along = 0.0;
        for size in &sizes[at..end] {
            let long = if thick > 0.0 { size * scale / thick } else { 0.0 };
            let (l, t, w, h) =
                if width >= height { (left, top + along, thick, long) } else { (left + along, top, long, thick) };
            places.push(rect(l as f32, t as f32, (l + w) as f32, (t + h) as f32));
            along += long;
        }
        if width >= height {
            (left, width) = (left + thick, width - thick);
        } else {
            (top, height) = (top + thick, height - thick);
        }
        at = end;
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_are_as_large_as_their_sizes() {
        let sizes = [60.0, 60.0, 40.0, 30.0, 20.0, 10.0, 10.0];
        let places = squarify(&sizes, 240.0, rect(10.0, 20.0, 610.0, 420.0));
        for (size, r) in sizes.iter().zip(&places) {
            let (w, h) = ((r.right - r.left) as f64, (r.bottom - r.top) as f64);
            assert!((w * h - size * 1000.0).abs() < 60.0, "{size}: {w} x {h}");
            assert!((w / h).max(h / w) < 4.0, "{size}: {w} x {h}");
            assert!(r.left > 9.9 && r.top > 19.9 && r.right < 610.1 && r.bottom < 420.1);
        }
        for (i, a) in places.iter().enumerate() {
            for b in &places[i + 1..] {
                let apart = a.right <= b.left + 0.1 || b.right <= a.left + 0.1;
                assert!(apart || a.bottom <= b.top + 0.1 || b.bottom <= a.top + 0.1);
            }
        }
    }

    #[test]
    fn nothing_to_show() {
        assert!(squarify(&[], 5.0, rect(0.0, 0.0, 10.0, 10.0)).is_empty());
        let odd = [squarify(&[0.0, 0.0], 0.0, rect(0.0, 0.0, 9.0, 9.0)), squarify(&[4.0, 0.0], 4.0, Rect::default())];
        assert!(odd.iter().flatten().all(|r| r.right.is_finite() && r.bottom.is_finite()));
        assert!(squarify(&[4.0, 0.0, 0.0], 4.0, rect(0.0, 0.0, 9.0, 9.0)).iter().all(|r| r.right.is_finite()));
    }
}
