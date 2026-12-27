//! The panel's graphs, painted by the processor into an image a node shows (Bevy's UI has no line of
//! its own): stacked areas for the parts of a time, or one line over a light fill, on a dark plot with
//! faint grid lines and, dashed, the frame budget. A few hundred pixels wide, ten times a second,
//! only while the panel is open.

/// sRGB.
pub type Rgb = [u8; 3];

/// The plot's surface, its grid lines, and the dashed budget line.
#[derive(Clone, Copy)]
pub struct Paper {
    pub surface: Rgb,
    pub grid: Rgb,
    pub budget: Rgb,
}

/// The tops a time's graph can have (ms).
const TOPS: [f32; 12] = [
    2.0, 4.0, 8.0, 12.0, 20.0, 40.0, 60.0, 100.0, 200.0, 400.0, 1000.0, 4000.0,
];

/// The scale that holds `largest`, with some air over it.
pub fn top_for(largest: f32) -> f32 {
    let wanted = largest * 1.08;
    TOPS.into_iter()
        .find(|&top| top >= wanted)
        .unwrap_or(TOPS[TOPS.len() - 1])
}

/// What a plot shows.
pub enum Marks {
    /// The parts of a whole, stacked from the bottom.
    Stack(Vec<(Vec<f32>, Rgb)>),
    /// One value over time.
    Line(Vec<f32>, Rgb),
}

pub struct Plot {
    pub marks: Marks,
    /// The value at the top edge.
    pub top: f32,
    /// A dashed line at this value.
    pub budget: Option<f32>,
}

struct Canvas {
    width: usize,
    height: usize,
    data: Vec<u8>,
}

impl Canvas {
    /// Blend `colour` over a pixel by `cover` (0 … 1).
    fn put(&mut self, x: usize, y: usize, colour: Rgb, cover: f32) {
        let cover = cover.clamp(0.0, 1.0);
        let at = (y * self.width + x) * 4;
        for (to, from) in self.data[at..at + 3].iter_mut().zip(colour) {
            *to = (f32::from(*to) + (f32::from(from) - f32::from(*to)) * cover).round() as u8;
        }
    }

    /// Fill column `x` between two heights over the bottom edge (px, `low ≤ high`), their ends
    /// anti-aliased.
    fn fill(&mut self, x: usize, low: f32, high: f32, colour: Rgb, alpha: f32) {
        let h = self.height as f32;
        let (low, high) = (low.clamp(0.0, h), high.clamp(0.0, h));
        if high <= low {
            return;
        }
        for row in low.floor() as usize..(high.ceil() as usize).min(self.height) {
            let r = row as f32;
            let cover = high.min(r + 1.0) - low.max(r);
            self.put(x, self.height - 1 - row, colour, cover * alpha);
        }
    }
}

/// `values` at the pixel column `x` of `width`: straight lines from one to the next, the last one at
/// the right edge.
fn at(values: &[f32], x: usize, width: usize) -> f32 {
    let Some(last) = values.len().checked_sub(1) else {
        return 0.0;
    };
    let p = x as f32 / (width.max(2) - 1) as f32 * last as f32;
    let i = (p.floor() as usize).min(last);
    let j = (i + 1).min(last);
    values[i] + (values[j] - values[i]) * (p - i as f32)
}

/// Paint `plot` on `width` × `height` pixels (RGBA, sRGB, opaque); `px`: what one of the panel's
/// pixels is worth here.
pub fn paint(plot: &Plot, paper: &Paper, width: usize, height: usize, px: f32) -> Vec<u8> {
    let Paper {
        surface,
        grid,
        budget: budget_line,
    } = *paper;
    let mut canvas = Canvas {
        width,
        height,
        data: [surface[0], surface[1], surface[2], 255].repeat(width * height),
    };
    let h = height as f32;
    let level = |value: f32| (value / plot.top * h).min(h);
    let thin = px.max(1.0);
    // Quarters of the scale.
    for quarter in 1..4 {
        let y = h * quarter as f32 / 4.0;
        for x in 0..width {
            canvas.fill(x, y - thin * 0.5, y + thin * 0.5, grid, 1.0);
        }
    }
    match &plot.marks {
        Marks::Stack(layers) => {
            for x in 0..width {
                let mut low = 0.0;
                let mut value = 0.0;
                for (i, (values, colour)) in layers.iter().enumerate() {
                    value += at(values, x, width).max(0.0);
                    let high = level(value);
                    canvas.fill(x, low, high, *colour, 1.0);
                    // A hairline of the surface between two parts, where there is room for one.
                    if i > 0 && low > 0.0 && high - low > 3.0 * thin {
                        canvas.fill(x, low - thin * 0.5, low + thin * 0.5, surface, 1.0);
                    }
                    low = high;
                }
            }
        }
        Marks::Line(values, colour) => {
            let half = 0.75 * px;
            let mut before = level(at(values, 0, width));
            for x in 0..width {
                let y = level(at(values, x, width));
                canvas.fill(x, 0.0, y, *colour, 0.22);
                // As tall as the step from the column before, so a spike is one unbroken line; kept
                // on the plot at both ends of the scale.
                let (low, high) = (y.min(before) - half, y.max(before) + half);
                let down = (high - h).max(0.0);
                let up = (-low).max(0.0);
                canvas.fill(x, low - down, high + up, *colour, 1.0);
                before = y;
            }
        }
    }
    if let Some(budget) = plot.budget.filter(|&budget| budget < plot.top) {
        let y = level(budget);
        let dash = (4.0 * px).max(2.0) as usize;
        for x in (0..width).filter(|x| (x / dash).is_multiple_of(2)) {
            canvas.fill(x, y - thin * 0.5, y + thin * 0.5, budget_line, 0.9);
        }
    }
    canvas.data
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = [255, 0, 0];
    const GREEN: Rgb = [0, 255, 0];
    const SURFACE: Rgb = [7, 9, 12];
    const PAPER: Paper = Paper {
        surface: SURFACE,
        grid: [38, 42, 50],
        budget: [150, 156, 168],
    };

    fn pixel(data: &[u8], width: usize, x: usize, y: usize) -> Rgb {
        let at = (y * width + x) * 4;
        [data[at], data[at + 1], data[at + 2]]
    }

    #[test]
    fn the_scale_holds_the_largest_value() {
        assert_eq!(top_for(0.0), 2.0);
        assert_eq!(top_for(8.3), 12.0);
        assert_eq!(top_for(16.6), 20.0);
        assert_eq!(top_for(19.5), 40.0);
        assert_eq!(top_for(1.0e9), 4000.0);
    }

    #[test]
    fn parts_are_stacked_from_the_bottom() {
        let plot = Plot {
            marks: Marks::Stack(vec![(vec![2.0; 5], RED), (vec![4.0; 5], GREEN)]),
            top: 8.0,
            budget: None,
        };
        let data = paint(&plot, &PAPER, 40, 80, 1.0);
        assert_eq!(data.len(), 40 * 80 * 4);
        // Bottom quarter red, up to three quarters green, nothing over it.
        assert_eq!(pixel(&data, 40, 20, 75), RED);
        assert_eq!(pixel(&data, 40, 20, 40), GREEN);
        assert_eq!(pixel(&data, 40, 20, 10), SURFACE);
    }

    #[test]
    fn a_spike_is_one_unbroken_line_and_stays_on_the_plot() {
        let mut values = vec![1.0; 41];
        values[20] = 500.0;
        let plot = Plot {
            marks: Marks::Line(values, RED),
            top: 10.0,
            budget: Some(5.0),
        };
        let data = paint(&plot, &PAPER, 41, 100, 1.0);
        for y in 0..85 {
            assert_eq!(pixel(&data, 41, 20, y), RED, "{y}");
        }
        // The budget, dashed, half way up.
        let row: Vec<Rgb> = (0..16).map(|x| pixel(&data, 41, x, 50)).collect();
        assert_ne!(row[0], row[4]);
        assert_eq!(row[0], row[8]);
        // An empty graph, and one a pixel wide, paint too.
        for (w, h) in [(1, 1), (30, 10)] {
            let plot = Plot {
                marks: Marks::Line(vec![], RED),
                top: 2.0,
                budget: None,
            };
            assert_eq!(paint(&plot, &PAPER, w, h, 1.0).len(), w * h * 4);
        }
    }
}
