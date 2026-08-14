// SPDX-License-Identifier: GPL-3.0-or-later

use cairo::{Antialias, Context, ImageSurface, Operator};

use crate::editor_state::EditorState;
use crate::model::{Bgra, DocPoint, Document};

/// In-progress freehand stroke: the layer touched and its pixels as they
/// were before the stroke began, captured on pointer-down and finalized
/// into a `Command` on pointer-up.
pub(super) struct StrokeState {
    pub layer_index: usize,
    pub before: ImageSurface,
    pub last_point: DocPoint,
}

impl StrokeState {
    pub(super) fn begin(doc: &Document, pos: DocPoint) -> Self {
        let layer_index = doc.active_layer;
        StrokeState {
            layer_index,
            before: doc.layers[layer_index].snapshot_surface(),
            last_point: pos,
        }
    }
}

fn brush_radius(state: &EditorState) -> f64 {
    (state.brush_size() / 2.0).max(0.5)
}

/// Paints one circular dab at `pos` on the given layer, sized and
/// anti-aliased according to `state`'s brush-size/anti-aliasing settings,
/// and constrained to the active selection if there is one (clip to the
/// dab shape, then composite through the selection's alpha mask too - so
/// the dab only affects pixels within both).
pub(super) fn paint_dab(
    doc: &mut Document,
    layer_index: usize,
    pos: DocPoint,
    color: Bgra,
    operator: Operator,
    state: &EditorState,
) {
    let antialias = if state.antialiasing() { Antialias::Default } else { Antialias::None };
    paint_dab_with_antialias(doc, layer_index, pos, color, operator, state, antialias);
}

/// Same as `paint_dab`, but with an explicit antialiasing override instead
/// of reading `state.antialiasing()` - used by the Pencil tool, which is
/// always hard-edged regardless of that toggle (matching Paint.NET's own
/// Pencil, as distinct from the Paintbrush).
pub(super) fn paint_dab_with_antialias(
    doc: &mut Document,
    layer_index: usize,
    pos: DocPoint,
    color: Bgra,
    operator: Operator,
    state: &EditorState,
    antialias: Antialias,
) {
    let radius = brush_radius(state);
    let selection_mask = doc.selection.as_ref().map(|s| s.mask_surface());

    // Snapped to the nearest pixel center rather than the raw (sub-pixel)
    // pointer position: without this, two dabs meant to be "the same
    // click" (e.g. the initial down-press and a same-spot redraw) can each
    // land at a slightly different fractional offset and rasterize with
    // slightly different antialiased edge coverage, so blending them
    // together looks like an uneven blob instead of one clean circle -
    // snapping makes every dab at a given spot deterministic and identical.
    let snapped = DocPoint::new(pos.x.round() + 0.5, pos.y.round() + 0.5);

    let layer = &mut doc.layers[layer_index];
    let cr = Context::new(&layer.surface).expect("create cairo context");
    cr.set_antialias(antialias);
    cr.set_operator(operator);
    let (r, g, b, a) = color.to_rgba_f64();
    cr.set_source_rgba(r, g, b, a);
    cr.arc(snapped.x, snapped.y, radius, 0.0, std::f64::consts::TAU);

    match selection_mask {
        Some(mask) => {
            cr.clip();
            cr.mask_surface(&mask, 0.0, 0.0).ok();
        }
        None => {
            cr.fill().ok();
        }
    }
    doc.mark_dirty();
}

/// Fills in dabs along the segment from `from` to `to` so a fast pointer
/// drag doesn't leave gaps between sparse motion events.
pub(super) fn paint_segment(
    doc: &mut Document,
    layer_index: usize,
    from: DocPoint,
    to: DocPoint,
    color: Bgra,
    operator: Operator,
    state: &EditorState,
) {
    let antialias = if state.antialiasing() { Antialias::Default } else { Antialias::None };
    paint_segment_with_antialias(doc, layer_index, from, to, color, operator, state, antialias);
}

/// Same as `paint_segment`, but with an explicit antialiasing override -
/// see `paint_dab_with_antialias`.
pub(super) fn paint_segment_with_antialias(
    doc: &mut Document,
    layer_index: usize,
    from: DocPoint,
    to: DocPoint,
    color: Bgra,
    operator: Operator,
    state: &EditorState,
    antialias: Antialias,
) {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let dist = (dx * dx + dy * dy).sqrt();

    // Below this, treat it as "hasn't moved" and paint nothing - GTK's
    // GestureDrag can report a near-zero (sub-pixel jitter) drag-update
    // even for a single still click, and without this guard that repaints
    // an extra dab on top of the one `on_pointer_down` already placed,
    // very slightly offset. For an opaque hard-edged color that's
    // invisible, but for anything with soft/antialiased edges or partial
    // alpha, blending two barely-offset copies of the same dab produces a
    // visibly uneven edge instead of one clean circle - exactly what "a
    // quick single click looks random" was.
    const MIN_STEP_DIST: f64 = 0.05;
    if dist < MIN_STEP_DIST {
        return;
    }

    let radius = brush_radius(state);
    let step = (radius * 0.5).max(0.5);
    let steps = ((dist / step).ceil() as i32).max(1);
    for i in 1..=steps {
        let t = i as f64 / steps as f64;
        let point = DocPoint::new(from.x + dx * t, from.y + dy * t);
        paint_dab_with_antialias(doc, layer_index, point, color, operator, state, antialias);
    }
}
