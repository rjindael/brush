// SPDX-License-Identifier: GPL-3.0-or-later

/// Zoom factor, clamped to a sane editing range (1%-6400%, matching Paint.NET's range).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zoom(f64);

impl Zoom {
    pub const MIN: f64 = 0.01;
    pub const MAX: f64 = 64.0;

    pub fn new(factor: f64) -> Self {
        Zoom(factor.clamp(Self::MIN, Self::MAX))
    }

    pub fn factor(self) -> f64 {
        self.0
    }

    pub fn percent(self) -> f64 {
        self.0 * 100.0
    }
}

impl Default for Zoom {
    fn default() -> Self {
        Zoom(1.0)
    }
}

/// A point in document (i.e. layer pixel buffer) space, as opposed to
/// widget/viewport space.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DocPoint {
    pub x: f64,
    pub y: f64,
}

impl DocPoint {
    pub fn new(x: f64, y: f64) -> Self {
        DocPoint { x, y }
    }
}

/// Converts a point in widget space (relative to the canvas widget's own
/// allocation) into document space, given the current zoom and scroll offset
/// (scroll offset is in document-space units).
pub fn viewport_to_doc(vx: f64, vy: f64, zoom: Zoom, scroll_x: f64, scroll_y: f64) -> DocPoint {
    DocPoint::new(vx / zoom.factor() + scroll_x, vy / zoom.factor() + scroll_y)
}

/// Converts a document-space point into widget-space coordinates.
pub fn doc_to_viewport(p: DocPoint, zoom: Zoom, scroll_x: f64, scroll_y: f64) -> (f64, f64) {
    (
        (p.x - scroll_x) * zoom.factor(),
        (p.y - scroll_y) * zoom.factor(),
    )
}

/// Picks a "nice" round step (1/2/5 x a power of ten, in document units) so
/// that adjacent grid/ruler marks land close to `target_screen_px` apart on
/// screen at the given zoom - used so gridlines and ruler ticks stay
/// reasonably spaced (not visual noise, not sparse) at any zoom level,
/// rather than only ever marking individual pixel boundaries.
pub fn nice_step(target_screen_px: f64, zoom: f64) -> f64 {
    let raw = target_screen_px / zoom.max(f64::MIN_POSITIVE);
    if !raw.is_finite() || raw <= 0.0 {
        return 1.0;
    }
    let magnitude = 10f64.powf(raw.log10().floor());
    let residual = raw / magnitude;
    let nice = if residual > 5.0 {
        10.0
    } else if residual > 2.0 {
        5.0
    } else if residual > 1.0 {
        2.0
    } else {
        1.0
    };
    nice * magnitude
}
