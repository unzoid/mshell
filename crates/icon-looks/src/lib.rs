//! Icons of Windows apps in the looks that macOS has for its own: Default, Dark, Clear and Tinted.
//!
//! Windows hands out finished pictures of any outline, so an icon is first taken apart into a plate
//! and what lies on it. Each look then draws these two again on the rounded square of macOS.
//!
//! The plate colours, size thresholds, rim lobes and veil and screen transfers are adapted
//! from IconKit's look.json, Development.md and web/src/shaders.ts (see IconKit-LICENSE.txt).
//! The corner profile and darkening over live glass were measured from 104 px Dock icons.
//! Separating a finished bitmap is approximate, particularly for pictures with no solid ground.

mod color;
mod looks;
mod plate;
mod source;
mod split;
mod texture;

use texture::Texture;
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
    texture: Option<Texture>,
}

/// One look of an icon, premultiplied and as large as its rounded square. In the dark Clear look the
/// colours can be higher than alpha, which adds light to what is behind.
pub struct Drawn {
    pub art: Pixmap,
    /// The plate is glass: whoever shows this first draws what is behind it, blurred and bent, in the
    /// shape of the rounded square, and `art` over that.
    pub sees_through: bool,
}

impl Icon {
    pub fn new(source: &Pixmap) -> Self {
        Self {
            texture: Texture::from_icon(source),
        }
    }

    /// Draw at a nonzero side in physical pixels. An empty source stays empty.
    pub fn draw(&self, look: Look, side: u32) -> Drawn {
        let mut art = Pixmap::new(side, side).expect("invalid icon size");
        if let Some(texture) = &self.texture {
            looks::paint(texture, look, &mut art);
        }
        let sees_through =
            self.texture.is_some() && matches!(look, Look::Clear(_) | Look::Tinted(..));
        Drawn { art, sees_through }
    }
}
