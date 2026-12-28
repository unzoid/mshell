pub(crate) type Rgb = [f32; 3];

pub(crate) fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

pub(crate) fn luma([r, g, b]: Rgb) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub(crate) fn low([r, g, b]: Rgb) -> f32 {
    r.min(g).min(b)
}

pub(crate) fn high([r, g, b]: Rgb) -> f32 {
    r.max(g).max(b)
}

pub(crate) fn difference(a: Rgb, b: Rgb) -> f32 {
    high(std::array::from_fn(|i| (a[i] - b[i]).abs()))
}
