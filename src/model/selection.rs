// SPDX-License-Identifier: GPL-3.0-or-later

use cairo::{Antialias, Context, Filter, Format, ImageSurface, Operator, SurfacePattern};

/// How a selection was created, retained alongside the rasterized mask so
/// operations like resize can reproduce the selection's *exact* original
/// shape (a hard-edged rectangle, or the precise traced lasso polygon) at
/// a new size, rather than resampling the mask's own pixels - which would
/// reintroduce soft/antialiased edge values. That matters beyond
/// appearance: a selection mask also gates `clear_masked`
/// (`Operator::DestOut`), and a partially-alpha edge pixel there only gets
/// *partially* cleared, so a soft mask made Delete/Cut require repeating
/// the same operation several times to finish the job.
#[derive(Clone)]
pub enum SelectionShape {
    Rect { x: f64, y: f64, w: f64, h: f64 },
    Polygon(Vec<(f64, f64)>),
    /// Magic wand or any other selection with no exact vector
    /// representation - resizing this kind falls back to resampling the
    /// mask itself (with antialiasing off and nearest-neighbor filtering,
    /// so it still stays strictly binary).
    Mask,
}

/// A selection region as a per-pixel alpha mask (`Format::A8`, values
/// 0-255 = selection strength) rather than a geometric region - the one
/// representation that uniformly supports rectangle/lasso/magic-wand
/// selections (and feathering, later) without special-casing shapes, and
/// composes directly with cairo's own `mask_surface` for both rendering
/// the selection overlay and constraining paint operations to it. Always
/// rasterized hard-edged (`Antialias::None`) - see `SelectionShape`'s docs
/// for why a soft mask is a correctness bug here, not just a look.
///
/// `Document`'s `selection: Option<Selection>` field treats `None` as
/// "everything selected" (unconstrained) - both "Select All" and
/// "Deselect" currently produce `None`, since in this tint-overlay-only
/// renderer they're visually and functionally identical; a literal
/// marching-ants outline around the full canvas for "Select All" is a
/// cosmetic follow-up, not a behavioral gap.
pub struct Selection {
    mask: ImageSurface,
    width: i32,
    height: i32,
    shape: SelectionShape,
}

impl std::fmt::Debug for Selection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Selection")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

impl Selection {
    /// An empty (nothing selected) mask the size of the document.
    pub fn new(width: i32, height: i32) -> Self {
        let mask = ImageSurface::create(Format::A8, width, height).expect("create selection mask");
        Selection {
            mask,
            width,
            height,
            shape: SelectionShape::Mask,
        }
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    /// A cheap (refcount-bump, not pixel-copy) owned handle to the mask
    /// surface - `ImageSurface` doesn't implement `Clone` directly, but the
    /// `Surface` it wraps does.
    pub fn mask_surface(&self) -> ImageSurface {
        let surface: cairo::Surface = self.mask.as_ref().clone();
        ImageSurface::try_from(surface).expect("still an image surface")
    }

    /// An independent deep copy (mask pixels and shape both) - used to
    /// snapshot the selection before/after a Move/Resize/Rotate/Paste so
    /// undo/redo can restore it symmetrically with the pixels those
    /// operations touch (otherwise the selection outline would drift out
    /// of sync with the undone/redone pixel state).
    pub fn duplicate(&self) -> Selection {
        let mask = ImageSurface::create(Format::A8, self.width, self.height).expect("create selection mask");
        {
            let cr = Context::new(&mask).expect("create cairo context");
            cr.set_operator(Operator::Source);
            if cr.set_source_surface(&self.mask, 0.0, 0.0).is_ok() {
                cr.paint().ok();
            }
        }
        Selection {
            mask,
            width: self.width,
            height: self.height,
            shape: self.shape.clone(),
        }
    }

    pub fn clear(&mut self) {
        let cr = Context::new(&self.mask).expect("create cairo context");
        cr.set_operator(Operator::Clear);
        cr.paint().ok();
    }

    /// Replaces the selection with an axis-aligned rectangle.
    pub fn set_rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        self.clear();
        self.shape = SelectionShape::Rect { x, y, w, h };
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let cr = Context::new(&self.mask).expect("create cairo context");
        cr.set_antialias(Antialias::None);
        cr.set_operator(Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 1.0); // A8 target: only alpha matters
        cr.rectangle(x, y, w, h);
        cr.fill().ok();
    }

    /// Replaces the selection with a closed polygon (lasso tool).
    pub fn set_polygon(&mut self, points: &[(f64, f64)]) {
        self.clear();
        self.shape = SelectionShape::Polygon(points.to_vec());
        if points.len() < 3 {
            return;
        }
        let cr = Context::new(&self.mask).expect("create cairo context");
        cr.set_antialias(Antialias::None);
        cr.set_operator(Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 1.0);
        cr.move_to(points[0].0, points[0].1);
        for &(x, y) in &points[1..] {
            cr.line_to(x, y);
        }
        cr.close_path();
        cr.fill().ok();
    }

    /// Replaces the selection with an arbitrary per-pixel mask (magic
    /// wand's flood-fill result) - `mask_bytes` is `width * height` bytes,
    /// one per pixel, 0 (unselected) to 255 (selected). Already strictly
    /// binary (the flood fill only ever writes 0 or 255), so no
    /// antialiasing concern here.
    pub fn set_from_mask_bytes(&mut self, mask_bytes: &[u8]) {
        debug_assert_eq!(mask_bytes.len(), (self.width * self.height) as usize);
        self.shape = SelectionShape::Mask;
        let stride = self.mask.stride() as usize;
        let width = self.width as usize;
        let height = self.height as usize;
        if let Ok(mut data) = self.mask.data() {
            for row in 0..height {
                let dst = &mut data[row * stride..row * stride + width];
                let src = &mask_bytes[row * width..row * width + width];
                dst.copy_from_slice(src);
            }
        }
    }

    /// Whether every pixel is unselected.
    ///
    /// Reads via `with_data` (not `mask_surface()` + `.data()`) - the
    /// latter clones the surface first, which bumps cairo's internal
    /// refcount to 2, and `ImageSurface::data()` refuses to hand out a
    /// buffer unless the surface is exclusively held (refcount 1). Since
    /// `self.mask` stays alive for the whole call, that clone-then-`.data()`
    /// pattern would always fail and silently report "nothing selected" -
    /// which is exactly what happened here and in `bounds()` below before
    /// this fix (`with_data` has no such exclusivity requirement).
    pub fn is_empty(&self) -> bool {
        let mut all_zero = true;
        self.mask
            .with_data(|data| all_zero = data.iter().all(|&byte| byte == 0))
            .ok();
        all_zero
    }

    /// The tightest axis-aligned rect containing every selected pixel, as
    /// `(x, y, width, height)`, or `None` if nothing is selected.
    pub fn bounds(&self) -> Option<(i32, i32, i32, i32)> {
        let stride = self.mask.stride() as usize;
        let (width, height) = (self.width, self.height);
        let mut result = None;
        self.mask
            .with_data(|data| {
                let (mut min_x, mut min_y) = (width, height);
                let (mut max_x, mut max_y) = (-1, -1);
                for y in 0..height {
                    let row = &data[y as usize * stride..y as usize * stride + width as usize];
                    for (x, &value) in row.iter().enumerate() {
                        if value > 0 {
                            let x = x as i32;
                            min_x = min_x.min(x);
                            max_x = max_x.max(x);
                            min_y = min_y.min(y);
                            max_y = max_y.max(y);
                        }
                    }
                }
                if max_x >= min_x && max_y >= min_y {
                    result = Some((min_x, min_y, max_x - min_x + 1, max_y - min_y + 1));
                }
            })
            .ok();
        result
    }

    /// Traces the mask's exact pixel boundary into closed polylines (in
    /// document-space pixel-corner coordinates), for drawing an animated
    /// "marching ants" outline. Walks clockwise around the boundary of
    /// each selected pixel, keeping only edges that face an unselected (or
    /// out-of-bounds) neighbor, and chains them corner-to-corner via a
    /// start-corner lookup - a standard grid boundary-tracing technique
    /// that always closes into loops for a well-formed mask. Deliberately
    /// pixel-accurate (not smoothed) since the mask itself is pixel-accurate.
    pub fn contours(&self) -> Vec<Vec<(f64, f64)>> {
        let Some((bx, by, bw, bh)) = self.bounds() else {
            return Vec::new();
        };

        let stride = self.mask.stride() as usize;
        let (width, height) = (self.width, self.height);
        let mut loops = Vec::new();

        self.mask
            .with_data(|data| {
                let inside = |x: i32, y: i32| -> bool {
                    if x < 0 || y < 0 || x >= width || y >= height {
                        return false;
                    }
                    data[y as usize * stride + x as usize] > 0
                };

                let mut next: std::collections::HashMap<(i32, i32), (i32, i32)> =
                    std::collections::HashMap::new();
                for y in by..by + bh {
                    for x in bx..bx + bw {
                        if !inside(x, y) {
                            continue;
                        }
                        if !inside(x, y - 1) {
                            next.insert((x, y), (x + 1, y));
                        }
                        if !inside(x + 1, y) {
                            next.insert((x + 1, y), (x + 1, y + 1));
                        }
                        if !inside(x, y + 1) {
                            next.insert((x + 1, y + 1), (x, y + 1));
                        }
                        if !inside(x - 1, y) {
                            next.insert((x, y + 1), (x, y));
                        }
                    }
                }

                let mut visited: std::collections::HashSet<(i32, i32)> =
                    std::collections::HashSet::new();
                let starts: Vec<(i32, i32)> = next.keys().copied().collect();
                for start in starts {
                    if visited.contains(&start) {
                        continue;
                    }
                    let mut points = Vec::new();
                    let mut current = start;
                    loop {
                        if !visited.insert(current) {
                            break;
                        }
                        points.push((current.0 as f64, current.1 as f64));
                        let Some(&nxt) = next.get(&current) else { break };
                        current = nxt;
                        if current == start {
                            break;
                        }
                    }
                    if points.len() >= 2 {
                        loops.push(points);
                    }
                }
            })
            .ok();

        loops
    }

    /// Produces a new selection with `original` bounds mapped onto `target`
    /// bounds (used to finalize a resize-handle drag). Reproduces the
    /// selection's exact original shape at the new size/position when
    /// possible (rectangle or traced polygon, scaled) rather than
    /// resampling the mask's pixels - see `SelectionShape`'s docs for why
    /// that matters beyond appearance. The `Mask` fallback (magic wand,
    /// which has no vector shape to scale) resamples with antialiasing off
    /// and nearest-neighbor filtering, so even that path stays strictly
    /// binary rather than reintroducing soft edges.
    pub fn rescaled(&self, original: (f64, f64, f64, f64), target: (f64, f64, f64, f64)) -> Selection {
        let scale_x = target.2 / original.2.max(0.0001);
        let scale_y = target.3 / original.3.max(0.0001);
        let map = |x: f64, y: f64| -> (f64, f64) {
            (target.0 + (x - original.0) * scale_x, target.1 + (y - original.1) * scale_y)
        };

        let mut result = Selection::new(self.width, self.height);
        match &self.shape {
            SelectionShape::Rect { x, y, w, h } => {
                let (nx, ny) = map(*x, *y);
                result.set_rect(nx, ny, w * scale_x, h * scale_y);
            }
            SelectionShape::Polygon(points) => {
                let scaled: Vec<(f64, f64)> = points.iter().map(|&(px, py)| map(px, py)).collect();
                result.set_polygon(&scaled);
            }
            SelectionShape::Mask => {
                let cr = Context::new(&result.mask).expect("create cairo context");
                cr.set_antialias(Antialias::None);
                cr.set_operator(Operator::Source);
                cr.translate(target.0, target.1);
                cr.scale(scale_x, scale_y);
                cr.translate(-original.0, -original.1);

                let pattern = SurfacePattern::create(self.mask_surface());
                pattern.set_filter(Filter::Nearest); // never blends, so output stays binary
                if cr.set_source(&pattern).is_ok() {
                    cr.rectangle(original.0, original.1, original.2, original.3);
                    cr.fill().ok();
                }
                result.shape = SelectionShape::Mask;
            }
        }
        result
    }

    /// Produces a new selection rotated by `angle_rad` around `center`
    /// (used to finalize a rotate-handle drag) - like `rescaled`,
    /// reproduces the exact original shape (rotated rectangle corners, or
    /// a rotated traced polygon) rather than resampling pixels, so the
    /// mask stays hard-edged. A rotated axis-aligned rectangle is no
    /// longer axis-aligned, so `Rect` becomes a `Polygon` of its rotated
    /// corners.
    pub fn rotated(&self, center: (f64, f64), angle_rad: f64) -> Selection {
        let rotate = |x: f64, y: f64| -> (f64, f64) {
            let (dx, dy) = (x - center.0, y - center.1);
            let (sin, cos) = angle_rad.sin_cos();
            (center.0 + dx * cos - dy * sin, center.1 + dx * sin + dy * cos)
        };

        let mut result = Selection::new(self.width, self.height);
        match &self.shape {
            SelectionShape::Rect { x, y, w, h } => {
                let corners = [(*x, *y), (x + w, *y), (x + w, y + h), (*x, y + h)];
                let rotated: Vec<(f64, f64)> = corners.iter().map(|&(px, py)| rotate(px, py)).collect();
                result.set_polygon(&rotated);
            }
            SelectionShape::Polygon(points) => {
                let rotated: Vec<(f64, f64)> = points.iter().map(|&(px, py)| rotate(px, py)).collect();
                result.set_polygon(&rotated);
            }
            SelectionShape::Mask => {
                let cr = Context::new(&result.mask).expect("create cairo context");
                cr.set_antialias(Antialias::None);
                cr.set_operator(Operator::Source);
                cr.translate(center.0, center.1);
                cr.rotate(angle_rad);
                cr.translate(-center.0, -center.1);

                let pattern = SurfacePattern::create(self.mask_surface());
                pattern.set_filter(Filter::Nearest); // never blends, so output stays binary
                if cr.set_source(&pattern).is_ok() {
                    cr.paint().ok();
                }
                result.shape = SelectionShape::Mask;
            }
        }
        result
    }

    /// Shifts the selection by `(dx, dy)`; content moved outside the
    /// document bounds is cropped away, matching how moving a selection
    /// off a canvas edge is expected to behave.
    pub fn translate(&mut self, dx: f64, dy: f64) {
        let translated =
            ImageSurface::create(Format::A8, self.width, self.height).expect("create selection mask");
        {
            let cr = Context::new(&translated).expect("create cairo context");
            cr.set_antialias(Antialias::None);
            cr.set_operator(Operator::Source);
            if cr.set_source_surface(&self.mask, dx, dy).is_ok() {
                cr.paint().ok();
            }
        }
        self.mask = translated;
        self.shape = match &self.shape {
            SelectionShape::Rect { x, y, w, h } => SelectionShape::Rect {
                x: x + dx,
                y: y + dy,
                w: *w,
                h: *h,
            },
            SelectionShape::Polygon(points) => {
                SelectionShape::Polygon(points.iter().map(|&(x, y)| (x + dx, y + dy)).collect())
            }
            SelectionShape::Mask => SelectionShape::Mask,
        };
    }
}
