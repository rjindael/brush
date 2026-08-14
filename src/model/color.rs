// SPDX-License-Identifier: GPL-3.0-or-later

/// A color in cairo's native premultiplied byte order (matches
/// `cairo::Format::ARgb32`'s in-memory layout and Paint.NET's `ColorBgra`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bgra {
    pub b: u8,
    pub g: u8,
    pub r: u8,
    pub a: u8,
}

impl Bgra {
    pub const BLACK: Bgra = Bgra::opaque(0, 0, 0);
    pub const WHITE: Bgra = Bgra::opaque(255, 255, 255);
    pub const TRANSPARENT: Bgra = Bgra::new(0, 0, 0, 0);

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Bgra { b, g, r, a }
    }

    pub const fn opaque(r: u8, g: u8, b: u8) -> Self {
        Bgra::new(r, g, b, 255)
    }

    pub fn to_rgba_f64(self) -> (f64, f64, f64, f64) {
        (
            self.r as f64 / 255.0,
            self.g as f64 / 255.0,
            self.b as f64 / 255.0,
            self.a as f64 / 255.0,
        )
    }

    /// Packs into 0xAARRGGBB, for storing in a plain `u32` GObject property
    /// (glib has no GValue-compatible type for a bare color struct).
    pub fn to_argb_u32(self) -> u32 {
        (self.a as u32) << 24 | (self.r as u32) << 16 | (self.g as u32) << 8 | (self.b as u32)
    }

    pub fn from_argb_u32(value: u32) -> Self {
        Bgra::new(
            (value >> 16) as u8,
            (value >> 8) as u8,
            value as u8,
            (value >> 24) as u8,
        )
    }
}
