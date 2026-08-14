// SPDX-License-Identifier: GPL-3.0-or-later

//! Flattened export to sharing-friendly formats: PNG/JPEG/BMP/TIFF via
//! gdk-pixbuf's savers, plus a simple SVG wrapper. Unlike `io::native`
//! (which preserves layers losslessly for re-editing), export always
//! flattens to the document's fully composited pixels, optionally scaled
//! and, for JPEG, quality-adjusted first.

use std::io::Write;
use std::path::Path;

use gtk::prelude::*;

use super::io_err;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Png,
    Jpeg,
    Bmp,
    Tiff,
    /// Embeds the flattened raster image inside an SVG wrapper (an
    /// `<image>` element with a base64 PNG data URI) at 1:1 scale. This is
    /// *not* true vectorization - the pixel content stays raster, just
    /// wrapped in a scalable document container - real tracing of raster
    /// content into vector paths (à la potrace) is a much larger, separate
    /// feature and out of scope here.
    Svg,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 5] = [Self::Png, Self::Jpeg, Self::Bmp, Self::Tiff, Self::Svg];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Bmp => "BMP",
            Self::Tiff => "TIFF",
            Self::Svg => "SVG (embedded image)",
        }
    }

    pub fn extension(&self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Bmp => "bmp",
            Self::Tiff => "tiff",
            Self::Svg => "svg",
        }
    }

    pub fn supports_quality(&self) -> bool {
        matches!(self, Self::Jpeg)
    }

    fn pixbuf_type(&self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Bmp => "bmp",
            Self::Tiff => "tiff",
            Self::Svg => unreachable!("SVG export doesn't go through gdk-pixbuf"),
        }
    }
}

/// Exports `surface` (the document's composited pixels) to `path` in
/// `format`, first scaling by `scale_percent` (100 = original size). For
/// JPEG, `jpeg_quality` (1-100) is passed straight through to gdk-pixbuf's
/// "quality" save option; ignored for every other format.
pub fn export(
    surface: &cairo::ImageSurface,
    path: &Path,
    format: ExportFormat,
    scale_percent: f64,
    jpeg_quality: u32,
) -> std::io::Result<()> {
    let scaled = resize_surface(surface, scale_percent);
    match format {
        ExportFormat::Svg => export_svg(&scaled, path),
        _ => {
            let pixbuf = surface_to_pixbuf(&scaled).map_err(io_err)?;
            let quality_str = jpeg_quality.clamp(1, 100).to_string();
            let options: &[(&str, &str)] = if format.supports_quality() {
                &[("quality", &quality_str)]
            } else {
                &[]
            };
            pixbuf.savev(path, format.pixbuf_type(), options).map_err(io_err)
        }
    }
}

/// Scales `source` by `scale_percent` (100 = unchanged) via a fresh
/// `ImageSurface` - always makes a copy, even at 100%, so callers don't
/// need a separate no-op path.
fn resize_surface(source: &cairo::ImageSurface, scale_percent: f64) -> cairo::ImageSurface {
    let factor = (scale_percent / 100.0).max(0.01);
    let width = ((source.width() as f64) * factor).round().max(1.0) as i32;
    let height = ((source.height() as f64) * factor).round().max(1.0) as i32;
    let target = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).expect("create export surface");
    let cr = cairo::Context::new(&target).expect("create cairo context");
    cr.scale(factor, factor);
    let pattern = cairo::SurfacePattern::create(source);
    pattern.set_filter(if factor >= 1.0 { cairo::Filter::Bilinear } else { cairo::Filter::Good });
    if cr.set_source(&pattern).is_ok() {
        cr.rectangle(0.0, 0.0, source.width() as f64, source.height() as f64);
        cr.fill().ok();
    }
    target
}

/// Converts a cairo surface into a `gdk_pixbuf::Pixbuf` by round-tripping
/// through PNG bytes (via `gdk::Texture::save_to_png_bytes`, which already
/// correctly un-premultiplies cairo's premultiplied ARGB32 pixels) rather
/// than hand-rolling that conversion - reuses a well-tested code path
/// instead of new pixel-format math.
fn surface_to_pixbuf(surface: &cairo::ImageSurface) -> Result<gtk::gdk_pixbuf::Pixbuf, gtk::glib::Error> {
    let texture = crate::tools::to_texture(surface);
    let png_bytes = texture.save_to_png_bytes();
    let stream = gtk::gio::MemoryInputStream::from_bytes(&png_bytes);
    gtk::gdk_pixbuf::Pixbuf::from_stream(&stream, gtk::gio::Cancellable::NONE)
}

fn export_svg(surface: &cairo::ImageSurface, path: &Path) -> std::io::Result<()> {
    use base64::Engine;

    let mut png_bytes: Vec<u8> = Vec::new();
    surface.write_to_png(&mut png_bytes).map_err(io_err)?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

    let svg = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\n\
         <image width=\"{w}\" height=\"{h}\" href=\"data:image/png;base64,{encoded}\"/>\n\
         </svg>\n",
        w = surface.width(),
        h = surface.height(),
    );
    let mut file = std::fs::File::create(path)?;
    file.write_all(svg.as_bytes())
}
