// SPDX-License-Identifier: GPL-3.0-or-later

use cairo::{Context, Format, ImageSurface};

use super::color::Bgra;

/// Layer blend mode. Maps onto `cairo::Operator` for compositing; the
/// mapping is close but not exact for a couple of Paint.NET's modes (see
/// `From<BlendMode> for cairo::Operator` below) and should be revisited once
/// real multi-layer compositing lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    Difference,
    Exclusion,
}

impl From<BlendMode> for cairo::Operator {
    fn from(mode: BlendMode) -> Self {
        match mode {
            BlendMode::Normal => cairo::Operator::Over,
            BlendMode::Multiply => cairo::Operator::Multiply,
            BlendMode::Screen => cairo::Operator::Screen,
            BlendMode::Darken => cairo::Operator::Darken,
            BlendMode::Lighten => cairo::Operator::Lighten,
            BlendMode::ColorDodge => cairo::Operator::ColorDodge,
            BlendMode::ColorBurn => cairo::Operator::ColorBurn,
            BlendMode::Difference => cairo::Operator::Difference,
            BlendMode::Exclusion => cairo::Operator::Exclusion,
        }
    }
}

/// A single raster layer: a premultiplied ARGB32 pixel buffer plus metadata.
pub struct Layer {
    pub surface: ImageSurface,
    pub name: String,
    pub opacity: f64,
    pub blend_mode: BlendMode,
    pub visible: bool,
    pub locked: bool,
    pub thumbnail: Option<gtk::gdk::Texture>,
}

impl Layer {
    pub fn new_transparent(name: impl Into<String>, width: i32, height: i32) -> Self {
        let surface =
            ImageSurface::create(Format::ARgb32, width, height).expect("create layer surface");
        Layer {
            surface,
            name: name.into(),
            opacity: 1.0,
            blend_mode: BlendMode::default(),
            visible: true,
            locked: false,
            thumbnail: None,
        }
    }

    pub fn new_filled(name: impl Into<String>, width: i32, height: i32, color: Bgra) -> Self {
        let layer = Self::new_transparent(name, width, height);
        {
            let cr = Context::new(&layer.surface).expect("create cairo context");
            let (r, g, b, a) = color.to_rgba_f64();
            cr.set_source_rgba(r, g, b, a);
            cr.paint().expect("paint layer background");
        }
        layer
    }

    /// Wraps an already-decoded surface (e.g. loaded from a PNG file) as a layer.
    pub fn from_surface(name: impl Into<String>, surface: ImageSurface) -> Self {
        Layer {
            surface,
            name: name.into(),
            opacity: 1.0,
            blend_mode: BlendMode::default(),
            visible: true,
            locked: false,
            thumbnail: None,
        }
    }

    /// An independent pixel copy of this layer's surface (cairo's
    /// `ImageSurface` is reference-counted - cloning the Rust wrapper only
    /// gives a second handle to the *same* pixels, not a snapshot). Used by
    /// `Command` impls to capture undo/redo state.
    pub fn snapshot_surface(&self) -> ImageSurface {
        Self::copy_surface(&self.surface)
    }

    /// Overwrites this layer's pixels with `snapshot`'s, in place (same
    /// dimensions assumed) - used to apply/undo a `snapshot_surface` capture.
    pub fn restore_surface(&mut self, snapshot: &ImageSurface) {
        let cr = Context::new(&self.surface).expect("create cairo context");
        cr.set_operator(cairo::Operator::Source);
        if cr.set_source_surface(snapshot, 0.0, 0.0).is_ok() {
            cr.paint().ok();
        }
    }

    fn copy_surface(surface: &ImageSurface) -> ImageSurface {
        let copy = ImageSurface::create(Format::ARgb32, surface.width(), surface.height())
            .expect("create surface copy");
        let cr = Context::new(&copy).expect("create cairo context");
        cr.set_operator(cairo::Operator::Source);
        if cr.set_source_surface(surface, 0.0, 0.0).is_ok() {
            cr.paint().ok();
        }
        copy
    }

    /// An independent copy of this layer (pixels included) - used by the
    /// layers panel's "Duplicate Layer" action.
    pub fn duplicate(&self) -> Layer {
        Layer {
            surface: Self::copy_surface(&self.surface),
            name: format!("{} copy", self.name),
            opacity: self.opacity,
            blend_mode: self.blend_mode,
            visible: self.visible,
            locked: self.locked,
            thumbnail: None,
        }
    }

    pub fn width(&self) -> i32 {
        self.surface.width()
    }

    pub fn height(&self) -> i32 {
        self.surface.height()
    }
}

impl std::fmt::Debug for Layer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Layer")
            .field("name", &self.name)
            .field("opacity", &self.opacity)
            .field("blend_mode", &self.blend_mode)
            .field("visible", &self.visible)
            .field("locked", &self.locked)
            .field("size", &(self.width(), self.height()))
            .finish()
    }
}
