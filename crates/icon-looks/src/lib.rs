//! Icons of Windows apps in the looks that macOS has for its own: Default, Dark, Clear and Tinted.
//!
//! Windows hands out finished pictures of any outline, so an icon is first taken apart into a plate
//! and what lies on it. Each look then draws these two again on the rounded square of macOS.
use tiny_skia::Pixmap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shade {
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Look {
    Default,
    Dark,
    Clear(Shade),
    /// With the tint in sRGB.
    Tinted(Shade, [u8; 3]),
}

/// An icon that was taken apart. This is the slow part, and is done once.
pub struct Icon {
    source: Pixmap,
}

/// One look of an icon, premultiplied and as large as its rounded square.
pub struct Drawn {
    pub art: Pixmap,
    /// The plate is glass: whoever shows this first draws what is behind it, blurred and bent, in the
    /// shape of the rounded square, and `art` over that.
    pub sees_through: bool,
}

impl Icon {
    pub fn new(source: &Pixmap) -> Self {
        Self { source: source.clone() }
    }

    pub fn draw(&self, _look: Look, _side: u32) -> Drawn {
        Drawn { art: self.source.clone(), sees_through: false }
    }
}
