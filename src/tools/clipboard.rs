// SPDX-License-Identifier: GPL-3.0-or-later

use cairo::{Context, Format, ImageSurface, Operator};
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

/// A cut/copied selection's pixels, cropped to its bounding box, plus the
/// document-space position it was cut/copied from (so a plain paste can
/// drop it back in place by default). Kept separate from the OS clipboard
/// (`to_texture`/`from_texture` below) specifically to preserve that
/// original position for same-session copy/paste - the OS clipboard has no
/// way to carry it, so cross-app pastes fall back to a default position.
pub struct ClipboardImage {
    pub surface: ImageSurface,
    pub x: i32,
    pub y: i32,
}

impl ClipboardImage {
    /// A cheap (refcount-bump, not pixel-copy) owned handle to the surface -
    /// `ImageSurface` doesn't implement `Clone` directly, but the `Surface`
    /// it wraps does.
    pub fn surface_handle(&self) -> ImageSurface {
        let surface: cairo::Surface = self.surface.as_ref().clone();
        ImageSurface::try_from(surface).expect("still an image surface")
    }
}

/// Extracts the pixels of `source` within `mask`, cropped to the
/// `(x, y, w, h)` bounding box.
pub fn extract_cropped(source: &ImageSurface, mask: &ImageSurface, x: i32, y: i32, w: i32, h: i32) -> ClipboardImage {
    let target = ImageSurface::create(Format::ARgb32, w.max(1), h.max(1)).expect("create cropped surface");
    {
        let cr = Context::new(&target).expect("create cairo context");
        cr.set_operator(Operator::Source);
        if cr.set_source_surface(source, -(x as f64), -(y as f64)).is_ok() {
            cr.mask_surface(mask, -(x as f64), -(y as f64)).ok();
        }
    }
    ClipboardImage { surface: target, x, y }
}

/// Extracts the pixels of `source` within `mask`, at full document size
/// (rather than cropped) - used by the move tool, where translating a
/// full-size "floating" surface by a live drag offset is simpler than
/// juggling a cropped surface's own origin each frame.
pub fn extract_masked_full(source: &ImageSurface, mask: &ImageSurface, width: i32, height: i32) -> ImageSurface {
    let target = ImageSurface::create(Format::ARgb32, width, height).expect("create floating surface");
    {
        let cr = Context::new(&target).expect("create cairo context");
        cr.set_operator(Operator::Source);
        if cr.set_source_surface(source, 0.0, 0.0).is_ok() {
            cr.mask_surface(mask, 0.0, 0.0).ok();
        }
    }
    target
}

/// Clears (to transparent) the pixels of `surface` within `mask`, in place.
pub fn clear_masked(surface: &mut ImageSurface, mask: &ImageSurface) {
    let cr = Context::new(surface).expect("create cairo context");
    cr.set_operator(Operator::DestOut);
    cr.set_source_rgba(0.0, 0.0, 0.0, 1.0);
    cr.mask_surface(mask, 0.0, 0.0).ok();
}

/// Converts a cairo `ImageSurface` (`Format::ARgb32`: premultiplied,
/// native-endian - `B,G,R,A` byte order on the little-endian platforms this
/// app targets) into a `gdk::Texture` suitable for `gdk::Clipboard::set_texture`.
/// No format conversion needed: `gdk::MemoryFormat::B8g8r8a8Premultiplied` is
/// byte-for-byte identical to what cairo already produces.
pub fn to_texture(surface: &ImageSurface) -> gdk::Texture {
    let width = surface.width();
    let height = surface.height();
    let stride = surface.stride();

    let mut owned = Vec::new();
    surface
        .with_data(|data| owned.extend_from_slice(data))
        .expect("borrow surface data for clipboard export");

    let bytes = glib::Bytes::from_owned(owned);
    gdk::MemoryTexture::new(
        width,
        height,
        gdk::MemoryFormat::B8g8r8a8Premultiplied,
        &bytes,
        stride as usize,
    )
    .upcast()
}

/// Converts a `gdk::Texture` (e.g. read back from the OS clipboard) into a
/// cairo `ImageSurface`. `Texture::download` always yields data in cairo's
/// own `ARGB32` layout regardless of the texture's original source format,
/// so this is a direct byte copy, not a pixel-format conversion.
pub fn from_texture(texture: &gdk::Texture) -> ImageSurface {
    let width = texture.width();
    let height = texture.height();
    let mut surface = ImageSurface::create(Format::ARgb32, width, height)
        .expect("create surface for clipboard import");
    let stride = surface.stride() as usize;

    let mut buf = vec![0u8; stride * height.max(0) as usize];
    texture.download(&mut buf, stride);

    {
        let mut data = surface
            .data()
            .expect("borrow freshly-created surface data");
        data.copy_from_slice(&buf);
    }
    surface
}
