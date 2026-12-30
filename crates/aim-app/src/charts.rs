//! Chart geometry. Values become drawing steps inside a 1 x 1 box, with the
//! origin at the top left, that the interface stretches to the size of the plot.

/// A point from (0, 0) at the top left to (1, 1) at the bottom right.
type Spot = (f64, f64);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Move(Spot),
    Line(Spot),
    /// Two control points, and the end.
    Curve(Spot, Spot, Spot),
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub line: Vec<Step>,
    /// Closed area between this layer and the one below it (empty for lines).
    pub area: Vec<Step>,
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
            let mut area = Vec::new();
            if let (Some(first), Some(last)) = (curve.first(), below.last()) {
                area.push(Step::Move(*first));
                curve_to(&mut area, &curve, false);
                area.push(Step::Line(*last));
                curve_to(&mut area, &below, true);
                area.push(Step::Close);
            }
            let line = line_through(&curve);
            below = curve;
            Shape { line, area }
        })
        .collect();
    Plot { shapes, max }
}

/// One bar for each point, in a slot of its own, with the layers on top of each other.
pub fn bars(layers: &[Vec<f64>]) -> Plot {
    /// Part of a slot that its bar takes.
    const WIDTH: f64 = 0.64;
    let count = layers.first().map(Vec::len).unwrap_or(0);
    let total = |i: usize| layers.iter().map(|l| l[i].max(0.0)).sum::<f64>();
    let max = nice_max((0..count).map(total).fold(0.0, f64::max));
    let mut base = vec![0.0; count];
    let shapes = layers
        .iter()
        .map(|layer| {
            let mut area = Vec::new();
            for (i, value) in layer.iter().enumerate().filter(|(_, v)| **v > 0.0) {
                let (bottom, top) = (1.0 - base[i] / max, 1.0 - (base[i] + value) / max);
                let left = (i as f64 + (1.0 - WIDTH) / 2.0) / count as f64;
                let right = left + WIDTH / count as f64;
                area.extend([
                    Step::Move((left, bottom)),
                    Step::Line((left, top)),
                    Step::Line((right, top)),
                    Step::Line((right, bottom)),
                    Step::Close,
                ]);
                base[i] += value;
            }
            Shape { line: Vec::new(), area }
        })
        .collect();
    Plot { shapes, max }
}

/// Independent lines on one scale. `max` fixes the top, e.g. 100 for percent.
pub fn lines(layers: &[Vec<f64>], max: Option<f64>) -> Plot {
    let max = max.unwrap_or_else(|| nice_max(layers.iter().flatten().copied().fold(0.0, f64::max)));
    let shapes =
        layers.iter().map(|l| Shape { line: line_through(&points(l, max)), area: Vec::new() }).collect();
    Plot { shapes, max }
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

fn points(values: &[f64], max: f64) -> Vec<Spot> {
    let y = |v: f64| 1.0 - (v / max).clamp(0.0, 1.0);
    match values {
        [] => Vec::new(),
        // A single reading is drawn as a level line, otherwise it is invisible.
        [only] => vec![(0.0, y(*only)), (1.0, y(*only))],
        _ => {
            let step = 1.0 / (values.len() - 1) as f64;
            values.iter().enumerate().map(|(i, v)| (i as f64 * step, y(*v))).collect()
        }
    }
}

fn line_through(curve: &[Spot]) -> Vec<Step> {
    let mut out = Vec::new();
    if let Some(first) = curve.first() {
        out.push(Step::Move(*first));
        curve_to(&mut out, curve, false);
    }
    out
}

/// Appends a smooth curve that never overshoots the readings (monotone cubic),
/// so a chart cannot show a value that was not measured.
fn curve_to(out: &mut Vec<Step>, p: &[Spot], backwards: bool) {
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
        out.push(Step::Curve(c1, c2, end));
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

    /// Every point a shape passes or is pulled towards.
    fn spots(steps: &[Step]) -> Vec<Spot> {
        steps
            .iter()
            .flat_map(|step| match *step {
                Step::Move(p) | Step::Line(p) => vec![p],
                Step::Curve(a, b, end) => vec![a, b, end],
                Step::Close => vec![],
            })
            .collect()
    }

    #[test]
    fn layers_are_stacked() {
        let plot = stacked(&[vec![10.0, 20.0], vec![30.0, 20.0]]);
        assert_eq!(plot.max, 40.0);
        // First layer ends at 20 of 40, the second one at 40 of 40.
        assert_eq!(spots(&plot.shapes[0].line).last(), Some(&(1.0, 0.5)));
        assert_eq!(spots(&plot.shapes[1].line).last(), Some(&(1.0, 0.0)));
        assert_eq!(plot.shapes[1].area.last(), Some(&Step::Close));
    }

    #[test]
    fn bars_stand_on_each_other() {
        let plot = bars(&[vec![10.0, 0.0], vec![30.0, 20.0]]);
        assert_eq!(plot.max, 40.0);
        let corners = |shape: &Shape| spots(&shape.area).iter().map(|p| p.1).collect::<Vec<_>>();
        // The first layer has nothing at the second point.
        assert_eq!(corners(&plot.shapes[0]), [1.0, 0.75, 0.75, 1.0]);
        assert_eq!(corners(&plot.shapes[1]), [0.75, 0.0, 0.0, 0.75, 1.0, 0.5, 0.5, 1.0]);
        assert!(spots(&plot.shapes[1].area).iter().all(|p| (0.0..=1.0).contains(&p.0)));
    }

    #[test]
    fn curves_never_overshoot() {
        let plot = lines(&[vec![0.0, 100.0, 100.0, 0.0]], Some(100.0));
        let inside = |v: f64| (-1e-9..=1.0 + 1e-9).contains(&v);
        assert!(spots(&plot.shapes[0].line).iter().all(|p| inside(p.0) && inside(p.1)), "{:?}", plot.shapes[0].line);
    }

    #[test]
    fn empty_and_single_readings() {
        assert_eq!(stacked(&[Vec::new()]).shapes[0].line, []);
        let level = spots(&lines(&[vec![50.0]], Some(100.0)).shapes[0].line);
        assert!(level.len() == 4 && level.iter().all(|p| p.1 == 0.5), "{level:?}");
    }
    #[test]
    fn labels_include_the_last_point() {
        assert_eq!(label_positions(1, 6), vec![(0, 0.5)]);
        let picked: Vec<usize> = label_positions(14, 6).into_iter().map(|(i, _)| i).collect();
        assert_eq!(picked.last(), Some(&13));
        assert!(picked.len() <= 6);
    }
}
