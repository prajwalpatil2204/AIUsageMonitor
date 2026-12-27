//! Chart geometry. Values become SVG path commands inside a 1000 x 1000 box
//! that the interface stretches to the size of the plot.

use std::fmt::Write as _;

const SIZE: f64 = 1000.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub line: String,
    /// Closed area between this layer and the one below it (empty for lines).
    pub area: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plot {
    pub shapes: Vec<Shape>,
    /// Value at the top of the plot.
    pub max: f64,
}

/// Layers drawn on top of each other: every layer starts where the previous
/// one ends.
pub fn stacked(layers: &[Vec<f64>]) -> Plot {
    let count = layers.first().map(Vec::len).unwrap_or(0);
    let mut base = vec![0.0; count];
    let mut tops = Vec::with_capacity(layers.len());
    for layer in layers {
        let top: Vec<f64> = base.iter().zip(layer).map(|(b, v)| b + v.max(0.0)).collect();
        tops.push(top.clone());
        base = top;
    }
    let max = nice_max(base.iter().copied().fold(0.0, f64::max));
    let mut below = points(&vec![0.0; count], max);
    let shapes = tops
        .iter()
        .map(|top| {
            let curve = points(top, max);
            let mut area = String::new();
            if let Some(first) = curve.first() {
                let _ = write!(area, "M {:.1} {:.1}", first.0, first.1);
                curve_to(&mut area, &curve, false);
                let last = below[below.len() - 1];
                let _ = write!(area, " L {:.1} {:.1}", last.0, last.1);
                curve_to(&mut area, &below, true);
                area.push_str(" Z");
            }
            let line = line_through(&curve);
            below = curve;
            Shape { line, area }
        })
        .collect();
    Plot { shapes, max }
}

/// Independent lines on one scale. `max` fixes the top, e.g. 100 for percent.
pub fn lines(layers: &[Vec<f64>], max: Option<f64>) -> Plot {
    let max = max.unwrap_or_else(|| nice_max(layers.iter().flatten().copied().fold(0.0, f64::max)));
    let shapes =
        layers.iter().map(|l| Shape { line: line_through(&points(l, max)), area: String::new() }).collect();
    Plot { shapes, max }
}

/// Part of a circle, clockwise from the top, that fills a 100 x 100 box. The
/// interface moves the path inwards by the width of its line.
pub fn ring(share: f64) -> String {
    let share = share.clamp(0.0, 1.0);
    let mut out = String::new();
    if share <= 0.0 {
        return out;
    }
    out.push_str("M 50 0");
    // Two arcs, because one arc cannot describe a full circle.
    for end in [share / 2.0, share] {
        let angle = end * std::f64::consts::TAU;
        let (x, y) = (50.0 + 50.0 * angle.sin(), 50.0 - 50.0 * angle.cos());
        let _ = write!(out, " A 50 50 0 0 1 {x:.2} {y:.2}");
    }
    out
}

/// Up to `wanted` label positions, evenly spread and always including the last
/// point. Returns (index, position from 0 to 1).
pub fn label_positions(count: usize, wanted: usize) -> Vec<(usize, f64)> {
    match count {
        0 => Vec::new(),
        1 => vec![(0, 0.5)],
        _ => {
            let step = (count - 1).div_ceil(wanted.max(2) - 1).max(1);
            let mut picked: Vec<usize> = (0..count).rev().step_by(step).collect();
            picked.reverse();
            picked.into_iter().map(|i| (i, i as f64 / (count - 1) as f64)).collect()
        }
    }
}

/// Rounds up to a value that divides into four readable steps.
fn nice_max(value: f64) -> f64 {
    if value <= 0.0 || !value.is_finite() {
        return 1.0;
    }
    let magnitude = 10f64.powf(value.log10().floor());
    let steps = [1.0, 1.2, 1.6, 2.0, 2.4, 3.2, 4.0, 6.0, 8.0, 10.0];
    let ratio = value / magnitude;
    steps.iter().find(|s| ratio <= **s + 1e-9).copied().unwrap_or(10.0) * magnitude
}

fn points(values: &[f64], max: f64) -> Vec<(f64, f64)> {
    let y = |v: f64| SIZE - (v / max).clamp(0.0, 1.0) * SIZE;
    match values {
        [] => Vec::new(),
        // A single reading is drawn as a level line, otherwise it is invisible.
        [only] => vec![(0.0, y(*only)), (SIZE, y(*only))],
        _ => {
            let step = SIZE / (values.len() - 1) as f64;
            values.iter().enumerate().map(|(i, v)| (i as f64 * step, y(*v))).collect()
        }
    }
}

fn line_through(curve: &[(f64, f64)]) -> String {
    let mut out = String::new();
    if let Some(first) = curve.first() {
        let _ = write!(out, "M {:.1} {:.1}", first.0, first.1);
        curve_to(&mut out, curve, false);
    }
    out
}

/// Appends a smooth curve that never overshoots the readings (monotone cubic),
/// so a chart cannot show a value that was not measured.
fn curve_to(out: &mut String, p: &[(f64, f64)], backwards: bool) {
    if p.len() < 2 {
        return;
    }
    let slopes: Vec<f64> = p.windows(2).map(|w| (w[1].1 - w[0].1) / (w[1].0 - w[0].0)).collect();
    let mut tangents = Vec::with_capacity(p.len());
    tangents.push(slopes[0]);
    for w in slopes.windows(2) {
        let same_direction = w[0] * w[1] > 0.0;
        tangents.push(if same_direction { 2.0 * w[0] * w[1] / (w[0] + w[1]) } else { 0.0 });
    }
    tangents.push(slopes[slopes.len() - 1]);

    let mut segment = |i: usize| {
        let (a, b) = (p[i], p[i + 1]);
        let third = (b.0 - a.0) / 3.0;
        let c1 = (a.0 + third, a.1 + tangents[i] * third);
        let c2 = (b.0 - third, b.1 - tangents[i + 1] * third);
        let (c1, c2, end) = if backwards { (c2, c1, a) } else { (c1, c2, b) };
        let _ = write!(out, " C {:.1} {:.1} {:.1} {:.1} {:.1} {:.1}", c1.0, c1.1, c2.0, c2.1, end.0, end.1);
    };
    if backwards {
        (0..p.len() - 1).rev().for_each(&mut segment);
    } else {
        (0..p.len() - 1).for_each(&mut segment);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_is_rounded_up() {
        assert_eq!(nice_max(0.0), 1.0);
        assert_eq!(nice_max(97.0), 100.0);
        assert_eq!(nice_max(130.0), 160.0);
        assert!((nice_max(0.031) - 0.032).abs() < 1e-9);
    }

    #[test]
    fn layers_are_stacked() {
        let plot = stacked(&[vec![10.0, 20.0], vec![30.0, 20.0]]);
        assert_eq!(plot.max, 40.0);
        // First layer ends at 20 of 40, the second one at 40 of 40.
        assert!(plot.shapes[0].line.ends_with("1000.0 500.0"), "{}", plot.shapes[0].line);
        assert!(plot.shapes[1].line.ends_with("1000.0 0.0"), "{}", plot.shapes[1].line);
        assert!(plot.shapes[1].area.ends_with(" Z"));
    }

    #[test]
    fn curves_never_overshoot() {
        let plot = lines(&[vec![0.0, 100.0, 100.0, 0.0]], Some(100.0));
        let numbers = plot.shapes[0].line.split_whitespace().filter_map(|s| s.parse::<f64>().ok());
        assert!(numbers.into_iter().all(|n| (0.0..=1000.0).contains(&n)), "{}", plot.shapes[0].line);
    }

    #[test]
    fn empty_and_single_readings() {
        assert_eq!(stacked(&[Vec::new()]).shapes[0].line, "");
        assert_eq!(lines(&[vec![50.0]], Some(100.0)).shapes[0].line.matches("500.0").count(), 4);
    }

    #[test]
    fn rings_start_at_the_top_and_can_be_full() {
        assert_eq!(ring(0.0), "");
        assert_eq!(ring(0.5), "M 50 0 A 50 50 0 0 1 100.00 50.00 A 50 50 0 0 1 50.00 100.00");
        assert_eq!(ring(1.0).matches('A').count(), 2);
        assert!(ring(1.0).ends_with("50.00 0.00"), "{}", ring(1.0));
        assert_eq!(ring(7.0), ring(1.0));
    }

    #[test]
    fn labels_include_the_last_point() {
        assert_eq!(label_positions(1, 6), vec![(0, 0.5)]);
        let picked: Vec<usize> = label_positions(14, 6).into_iter().map(|(i, _)| i).collect();
        assert_eq!(picked.last(), Some(&13));
        assert!(picked.len() <= 6);
    }
}
