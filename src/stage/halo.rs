//! What is behind Control Center is a little soft around its modules too, more so in the middle.
use std::{cell::Cell, rc::Rc};
use uiui_render::{
    filter::Filter,
    geometry::{Rect, rect},
    layer::{BackdropLayer, Contents, ImageData, Layer},
};

/// Each blurs what the one before it left: how much, and between which distances from the edge
/// it comes in. Together they are the 2.9 pt of the Mac.
const STEPS: [(f64, f64, f64); 3] = [(1.3, 26., 12.), (1.6, 17., 0.), (2., 4., -16.)];
const REACH: f64 = 28.;
const ROUND: f64 = 32.;
/// The menu bar is above it.
const ABOVE: f64 = 8.;

pub struct Halo {
    layer: Layer,
    steps: [(BackdropLayer, Layer); 3],
    shown: Cell<Option<Rect>>,
}

impl Halo {
    pub fn new() -> Self {
        let layer = Layer::new();
        layer.set_hidden(true);
        let steps = STEPS.map(|(radius, ..)| {
            let (own, mask) = (BackdropLayer::new(), Layer::new());
            own.set_filters(vec![Filter::Blur { radius }]);
            own.set_margin(radius * 3.);
            own.set_mask(Some(mask.clone()));
            layer.add_sublayer(&own);
            (own, mask)
        });
        Self {
            layer,
            steps,
            shown: Cell::new(None),
        }
    }

    pub fn layer(&self) -> &Layer {
        &self.layer
    }

    /// `around` is all of a panel.
    pub fn set(&self, around: Option<Rect>) {
        if self.shown.replace(around) == around {
            return;
        }
        self.layer.set_hidden(around.is_none());
        let Some(around) = around else {
            for (_, mask) in &self.steps {
                mask.set_contents(Contents::None);
            }
            return;
        };
        let area = around.outset(REACH);
        for ((own, mask), (_, out, full)) in self.steps.iter().zip(STEPS) {
            own.set_frame(area);
            mask.set_frame(rect(0., 0., area.size.width, area.size.height));
            mask.set_contents(Contents::Image {
                data: Rc::new(cover(around, out, full)),
                tint: None,
            });
        }
    }
}

/// How strong a step is around `around`, one pixel for every 4 pt.
fn cover(around: Rect, out: f64, full: f64) -> ImageData {
    let (w, h) = (around.size.width, around.size.height);
    let count = |long: f64| ((long + 2. * REACH) / 4.).ceil().max(1.) as u32;
    let (width, height) = (count(w), count(h));
    let smooth = |part: f64| {
        let part = part.clamp(0., 1.);
        part * part * (3. - 2. * part)
    };
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        let y = (f64::from(row) + 0.5) * (h + 2. * REACH) / f64::from(height) - REACH;
        for column in 0..width {
            let x = (f64::from(column) + 0.5) * (w + 2. * REACH) / f64::from(width) - REACH;
            let round = ROUND.min(w / 2.).min(h / 2.);
            let past = |at: f64, long: f64| (at - long / 2.).abs() - long / 2. + round;
            let (dx, dy) = (past(x, w), past(y, h));
            let far = dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - round;
            let seen = smooth((out - far) / (out - full)) * smooth((y + ABOVE) / ABOVE);
            pixels.extend([(seen * 255.).round() as u8; 4]);
        }
    }
    ImageData {
        width,
        height,
        pixels,
    }
}
