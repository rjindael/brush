// SPDX-License-Identifier: GPL-3.0-or-later

use cairo::{Context, Filter, ImageSurface, Operator, SurfacePattern};

use crate::editor_state::EditorState;
use crate::model::{DocPoint, Document};

use super::clipboard::{clear_masked, extract_masked_full};
use super::commands::LayerSnapshotCommand;
use super::tool::Tool;

/// Screen-space (not doc-space) grab tolerance for selection resize/rotate
/// handles, in pixels - shared with `canvas/view.rs`'s hover-cursor
/// hit-testing so the visible handle size and its clickable area agree.
pub const HANDLE_HIT_PX: f64 = 9.0;

/// Fixed screen-space distance above the `N` handle for the rotate handle,
/// matching Paint.NET's floating rotate handle above a selection.
pub const ROTATE_HANDLE_OFFSET_PX: f64 = 24.0;

/// One of the 8 drag handles around a selection's bounding box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    Nw,
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
}

impl Handle {
    pub const ALL: [Handle; 8] = [
        Handle::Nw,
        Handle::N,
        Handle::Ne,
        Handle::E,
        Handle::Se,
        Handle::S,
        Handle::Sw,
        Handle::W,
    ];

    /// This handle's position as an `(fx, fy)` fraction of a bounding rect
    /// (0.0/0.5/1.0 per axis - e.g. `Nw` is `(0.0, 0.0)`, `E` is `(1.0, 0.5)`).
    fn fraction(self) -> (f64, f64) {
        match self {
            Handle::Nw => (0.0, 0.0),
            Handle::N => (0.5, 0.0),
            Handle::Ne => (1.0, 0.0),
            Handle::E => (1.0, 0.5),
            Handle::Se => (1.0, 1.0),
            Handle::S => (0.5, 1.0),
            Handle::Sw => (0.0, 1.0),
            Handle::W => (0.0, 0.5),
        }
    }

    /// This handle's document-space position for bounding rect `(x, y, w, h)`.
    pub fn position(self, rect: (f64, f64, f64, f64)) -> (f64, f64) {
        let (fx, fy) = self.fraction();
        (rect.0 + rect.2 * fx, rect.1 + rect.3 * fy)
    }

    pub fn cursor_name(self) -> &'static str {
        match self {
            Handle::N | Handle::S => "ns-resize",
            Handle::E | Handle::W => "ew-resize",
            Handle::Ne | Handle::Sw => "nesw-resize",
            Handle::Nw | Handle::Se => "nwse-resize",
        }
    }
}

/// The rotate handle's document-space position: a fixed screen-space
/// distance (`ROTATE_HANDLE_OFFSET_PX`) above the `N` (top-center) handle.
pub fn rotate_handle_position(rect: (f64, f64, f64, f64), zoom: f64) -> (f64, f64) {
    let (nx, ny) = Handle::N.position(rect);
    (nx, ny - ROTATE_HANDLE_OFFSET_PX / zoom.max(0.01))
}

/// Finds the handle (if any) within `tolerance` document-space units of
/// `pos`, for `rect` (a selection's bounding box).
pub fn hit_test_handle(rect: (f64, f64, f64, f64), pos: DocPoint, tolerance: f64) -> Option<Handle> {
    Handle::ALL.into_iter().find(|&handle| {
        let (hx, hy) = handle.position(rect);
        (pos.x - hx).abs() <= tolerance && (pos.y - hy).abs() <= tolerance
    })
}

/// Whether `pos` is within `tolerance` of the rotate handle.
pub fn hit_test_rotate_handle(rect: (f64, f64, f64, f64), pos: DocPoint, zoom: f64, tolerance: f64) -> bool {
    let (hx, hy) = rotate_handle_position(rect, zoom);
    (pos.x - hx).abs() <= tolerance && (pos.y - hy).abs() <= tolerance
}

/// Whether `pos` falls inside `rect` (a selection's bounding box) - used to
/// distinguish a plain drag-to-move click from one outside the selection.
pub fn point_in_rect(rect: (f64, f64, f64, f64), pos: DocPoint) -> bool {
    pos.x >= rect.0 && pos.x <= rect.0 + rect.2 && pos.y >= rect.1 && pos.y <= rect.1 + rect.3
}

/// Parses `EditorState.resize_filter` into a cairo filter - falls back to
/// `Bilinear` for any unrecognized value. Also used for rotation: any
/// non-axis-aligned pixel transform needs resampling to look smooth, the
/// same exception to "no antialiasing" that resizing gets.
pub fn parse_resize_filter(name: &str) -> Filter {
    match name {
        "nearest" => Filter::Nearest,
        "best" => Filter::Best,
        _ => Filter::Bilinear,
    }
}

const MIN_RESIZE_SIZE: f64 = 4.0;

/// Clamps `rect` to lie fully within a `doc_w`x`doc_h` document - dragging
/// a resize handle far past the canvas edge (easy to do, especially when
/// zoomed in and the viewport is smaller than the document) should stop at
/// the edge, not silently grow the selection past it.
fn clamp_rect_to_doc(rect: (f64, f64, f64, f64), doc_w: i32, doc_h: i32) -> (f64, f64, f64, f64) {
    let x = rect.0.clamp(0.0, doc_w as f64);
    let y = rect.1.clamp(0.0, doc_h as f64);
    let w = rect.2.min((doc_w as f64 - x).max(MIN_RESIZE_SIZE));
    let h = rect.3.min((doc_h as f64 - y).max(MIN_RESIZE_SIZE));
    (x, y, w, h)
}

fn rect_center(rect: (f64, f64, f64, f64)) -> (f64, f64) {
    (rect.0 + rect.2 / 2.0, rect.1 + rect.3 / 2.0)
}

fn angle_at(center: (f64, f64), pos: DocPoint) -> f64 {
    (pos.y - center.1).atan2(pos.x - center.0)
}

enum DragKind {
    Translate {
        original_bounds: (f64, f64, f64, f64),
    },
    Resize {
        handle: Handle,
        original_bounds: (f64, f64, f64, f64),
    },
    Rotate {
        original_bounds: (f64, f64, f64, f64),
        center: (f64, f64),
        start_angle: f64,
    },
}

/// Drags the content within the active selection around, live, without
/// affecting anything outside the selection or on other layers - the layer
/// surface is reset to a "content removed" base each frame and the lifted
/// pixels are redrawn at the current offset/scale/rotation, so what's on
/// screen is always the true current state (no separate preview layer
/// needed). Also drives resizing (the 8 drag handles) and rotation (the
/// handle above them) that `canvas/view.rs` draws around the selection's
/// bounding box: both transform only the selection's own floating content,
/// never the layer underneath, matching Paint.NET's non-destructive
/// floating-selection editing. Does nothing without an active, non-empty
/// selection, and does nothing if the initial click misses the selection
/// body and every handle.
///
/// The selection's own mask/outline is deliberately *not* touched until
/// the drag finishes (`on_pointer_up`) - during the drag,
/// `EditorState.move_preview_*` carries a live bounding rect/rotation
/// instead, which `canvas/view.rs` draws as a simple dashed-rectangle
/// stand-in. Updating the real mask every frame would mean re-deriving it
/// from resampled pixels each time (see `Selection::rescaled`'s docs on
/// why that's avoided) purely to throw it away again next frame.
#[derive(Default)]
pub struct MoveTool {
    drag: Option<MoveState>,
}

struct MoveState {
    layer_index: usize,
    before: ImageSurface,
    cleared_base: ImageSurface,
    /// Full document-sized surface holding the lifted pixels at their
    /// original position - translate/resize/rotate all redraw from this
    /// same source each frame, just under a different transform.
    floating: ImageSurface,
    origin: DocPoint,
    kind: DragKind,
    filter: Filter,
}

/// The Move tool's current live transform, for both redrawing pixels each
/// frame and updating `EditorState.move_preview_*`.
struct LivePreview {
    rect: (f64, f64, f64, f64),
    rotation: f64,
}

impl Tool for MoveTool {
    fn on_pointer_down(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint) {
        let Some(selection) = doc.selection.as_ref() else {
            return;
        };
        if selection.is_empty() {
            return;
        }
        let Some(bounds) = selection.bounds() else {
            return;
        };
        let rect = (bounds.0 as f64, bounds.1 as f64, bounds.2 as f64, bounds.3 as f64);

        let zoom = state.zoom().max(0.01);
        let tolerance = HANDLE_HIT_PX / zoom;
        let kind = if hit_test_rotate_handle(rect, pos, zoom, tolerance) {
            let center = rect_center(rect);
            DragKind::Rotate {
                original_bounds: rect,
                center,
                start_angle: angle_at(center, pos),
            }
        } else if let Some(handle) = hit_test_handle(rect, pos, tolerance) {
            DragKind::Resize {
                handle,
                original_bounds: rect,
            }
        } else if point_in_rect(rect, pos) {
            DragKind::Translate { original_bounds: rect }
        } else {
            // Clicked on nothing (outside both the selection body and its
            // handles) - deselect rather than silently doing nothing, so
            // clicking empty space is a predictable way to clear a
            // selection without switching tools.
            doc.selection = None;
            return;
        };

        let mask = selection.mask_surface();
        let layer_index = doc.active_layer;
        let before = doc.layers[layer_index].snapshot_surface();
        let floating = extract_masked_full(&before, &mask, doc.width, doc.height);

        clear_masked(&mut doc.layers[layer_index].surface, &mask);
        let cleared_base = doc.layers[layer_index].snapshot_surface();
        doc.mark_dirty();

        state.set_move_preview_active(true);
        set_preview(state, &LivePreview { rect, rotation: 0.0 });

        self.drag = Some(MoveState {
            layer_index,
            before,
            cleared_base,
            floating,
            origin: pos,
            kind,
            filter: parse_resize_filter(&state.resize_filter()),
        });
    }

    fn on_pointer_move(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint) {
        let Some(drag) = self.drag.as_ref() else {
            return;
        };
        let preview = live_preview(drag, pos, doc.width, doc.height, state.ctrl_held());
        redraw(doc, drag, &preview);
        set_preview(state, &preview);
    }

    fn on_pointer_up(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        let preview = live_preview(&drag, pos, doc.width, doc.height, state.ctrl_held());
        redraw(doc, &drag, &preview);

        // Captured before mutating `doc.selection` below, so the command
        // can restore it symmetrically with the pixels on undo/redo -
        // otherwise undoing e.g. a rotate would revert the pixels but
        // leave the selection outline at its rotated position/shape.
        let selection_before = doc.selection.as_ref().map(|s| s.duplicate());

        match drag.kind {
            DragKind::Translate { original_bounds } => {
                let dx = preview.rect.0 - original_bounds.0;
                let dy = preview.rect.1 - original_bounds.1;
                if let Some(selection) = doc.selection.as_mut() {
                    selection.translate(dx, dy);
                }
            }
            DragKind::Resize { original_bounds, .. } => {
                if let Some(selection) = doc.selection.as_ref() {
                    let resized = selection.rescaled(original_bounds, preview.rect);
                    doc.selection = Some(resized);
                }
            }
            DragKind::Rotate { center, .. } => {
                if let Some(selection) = doc.selection.as_ref() {
                    let rotated = selection.rotated(center, preview.rotation);
                    doc.selection = Some(rotated);
                }
            }
        }

        state.set_move_preview_active(false);

        // Distinct per-kind labels (for the history panel's icon lookup
        // and readability) - `LayerSnapshotCommand::merge` still folds all
        // three into a preceding Paste/floating-manipulation command, since
        // it matches on `is_floating_manipulation`, not the exact label.
        let label = match drag.kind {
            DragKind::Translate { .. } => "Move Selection",
            DragKind::Resize { .. } => "Resize Selection",
            DragKind::Rotate { .. } => "Rotate Selection",
        };

        let selection_after = doc.selection.as_ref().map(|s| s.duplicate());

        let after = doc.layers[drag.layer_index].snapshot_surface();
        let command = LayerSnapshotCommand::new(drag.layer_index, drag.before, after, label)
            .with_selection(selection_before.as_ref(), selection_after.as_ref());
        doc.push_command(Box::new(command));
    }
}

fn set_preview(state: &EditorState, preview: &LivePreview) {
    state.set_move_preview_x(preview.rect.0);
    state.set_move_preview_y(preview.rect.1);
    state.set_move_preview_w(preview.rect.2);
    state.set_move_preview_h(preview.rect.3);
    state.set_move_preview_rotation(preview.rotation);
}

/// Degree increment rotation snaps to while Ctrl is held - matches the
/// common free-transform-rotate convention (Photoshop/GIMP use the same
/// default).
const ROTATE_SNAP_DEGREES: f64 = 15.0;

/// The selection's current live transform for `drag`'s kind, given the
/// pointer at `pos`. Resize/translate rects are clamped to the document so
/// dragging past the canvas edge stops there instead of ballooning the
/// selection past it; rotation has no such bound (a rotated selection's
/// AABB is computed only at finalize time). Rotation snaps to
/// `ROTATE_SNAP_DEGREES` increments while Ctrl is held.
fn live_preview(drag: &MoveState, pos: DocPoint, doc_w: i32, doc_h: i32, snap_rotation: bool) -> LivePreview {
    match drag.kind {
        DragKind::Translate { original_bounds } => {
            // Rounded to whole document pixels: a translate is a pure
            // reposition, not a resample, so it should never blend edge
            // pixels the way a non-integer offset would force cairo to.
            let dx = (pos.x - drag.origin.x).round();
            let dy = (pos.y - drag.origin.y).round();
            let rect = (original_bounds.0 + dx, original_bounds.1 + dy, original_bounds.2, original_bounds.3);
            LivePreview {
                rect: clamp_rect_to_doc(rect, doc_w, doc_h),
                rotation: 0.0,
            }
        }
        DragKind::Resize { handle, original_bounds } => LivePreview {
            rect: clamp_rect_to_doc(compute_new_rect(handle, original_bounds, pos), doc_w, doc_h),
            rotation: 0.0,
        },
        DragKind::Rotate { original_bounds, center, start_angle } => {
            let mut rotation = angle_at(center, pos) - start_angle;
            if snap_rotation {
                let step = ROTATE_SNAP_DEGREES.to_radians();
                rotation = (rotation / step).round() * step;
            }
            LivePreview {
                rect: original_bounds,
                rotation,
            }
        }
    }
}

fn redraw(doc: &mut Document, drag: &MoveState, preview: &LivePreview) {
    let layer = &mut doc.layers[drag.layer_index];
    layer.restore_surface(&drag.cleared_base);
    let cr = Context::new(&layer.surface).expect("create cairo context");

    match drag.kind {
        DragKind::Translate { original_bounds } => {
            let dx = preview.rect.0 - original_bounds.0;
            let dy = preview.rect.1 - original_bounds.1;
            cr.save().ok();
            cr.translate(dx, dy);
            let pattern = SurfacePattern::create(&drag.floating);
            pattern.set_filter(Filter::Nearest); // pure reposition, never resample
            cr.set_operator(Operator::Over);
            if cr.set_source(&pattern).is_ok() {
                cr.paint().ok();
            }
            cr.restore().ok();
        }
        DragKind::Resize { original_bounds, .. } => {
            paint_scaled(&cr, &drag.floating, original_bounds, preview.rect, drag.filter);
        }
        DragKind::Rotate { center, .. } => {
            cr.save().ok();
            cr.translate(center.0, center.1);
            cr.rotate(preview.rotation);
            cr.translate(-center.0, -center.1);
            let pattern = SurfacePattern::create(&drag.floating);
            pattern.set_filter(drag.filter); // rotation always resamples, like resize
            cr.set_operator(Operator::Over);
            if cr.set_source(&pattern).is_ok() {
                cr.paint().ok();
            }
            cr.restore().ok();
        }
    }
    doc.mark_dirty();
}

/// Computes the selection's new bounding rect as `handle` is dragged to
/// `pos` - only the axis/axes that handle controls move (e.g. dragging the
/// `N` edge handle only changes the top edge and height), matching
/// standard resize-handle behavior. Clamped to a minimum size so the scale
/// factor used for painting never collapses to zero or flips sign.
fn compute_new_rect(handle: Handle, original: (f64, f64, f64, f64), pos: DocPoint) -> (f64, f64, f64, f64) {
    let (ox, oy, ow, oh) = original;
    let (fx, fy) = handle.fraction();

    let mut x0 = ox;
    let mut x1 = ox + ow;
    let mut y0 = oy;
    let mut y1 = oy + oh;

    // Rounded to whole document pixels: dragging a handle should snap the
    // moving edge to the pixel grid, not glide through fractional
    // positions - at high zoom you'd otherwise see the resize preview
    // settle between pixels instead of exactly onto one.
    if fx == 0.0 {
        x0 = pos.x.round();
    } else if fx == 1.0 {
        x1 = pos.x.round();
    }
    if fy == 0.0 {
        y0 = pos.y.round();
    } else if fy == 1.0 {
        y1 = pos.y.round();
    }

    let (left, right) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
    let (top, bottom) = if y0 <= y1 { (y0, y1) } else { (y1, y0) };
    let right = right.max(left + MIN_RESIZE_SIZE);
    let bottom = bottom.max(top + MIN_RESIZE_SIZE);

    (left, top, right - left, bottom - top)
}

/// Paints `source` (a doc-sized surface whose live content sits within
/// `original` in document space) scaled so `original` maps onto `target`,
/// using `filter` for the resampling quality.
fn paint_scaled(
    cr: &Context,
    source: &ImageSurface,
    original: (f64, f64, f64, f64),
    target: (f64, f64, f64, f64),
    filter: Filter,
) {
    let scale_x = target.2 / original.2;
    let scale_y = target.3 / original.3;

    cr.save().ok();
    cr.translate(target.0, target.1);
    cr.scale(scale_x, scale_y);
    cr.translate(-original.0, -original.1);

    let pattern = SurfacePattern::create(source);
    pattern.set_filter(filter);
    cr.set_operator(Operator::Over);
    if cr.set_source(&pattern).is_ok() {
        cr.rectangle(original.0, original.1, original.2, original.3);
        cr.fill().ok();
    }
    cr.restore().ok();
}
