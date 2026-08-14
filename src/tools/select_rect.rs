// SPDX-License-Identifier: GPL-3.0-or-later

use crate::editor_state::EditorState;
use crate::model::{DocPoint, Document, Selection};

use super::tool::Tool;

/// Rectangle/marquee selection: drag from one corner to the opposite one.
/// Selection changes aren't currently part of undo/redo history (see
/// `Selection`'s docs).
#[derive(Default)]
pub struct SelectRectTool {
    origin: Option<DocPoint>,
}

/// Below this many document pixels of total movement, a drag is treated as
/// a plain click rather than an intentional rectangle - clicking without
/// dragging deselects instead of leaving a degenerate selection behind.
const CLICK_TOLERANCE: f64 = 2.0;

impl Tool for SelectRectTool {
    fn on_pointer_down(&mut self, _doc: &mut Document, _state: &EditorState, pos: DocPoint) {
        self.origin = Some(pos);
    }

    fn on_pointer_move(&mut self, doc: &mut Document, _state: &EditorState, pos: DocPoint) {
        let Some(origin) = self.origin else {
            return;
        };
        apply_rect(doc, origin, pos);
    }

    fn on_pointer_up(&mut self, doc: &mut Document, _state: &EditorState, pos: DocPoint) {
        if let Some(origin) = self.origin.take() {
            let dragged = (pos.x - origin.x).hypot(pos.y - origin.y) > CLICK_TOLERANCE;
            if dragged {
                apply_rect(doc, origin, pos);
            } else {
                doc.selection = None;
            }
        }
    }
}

/// Snapped to whole-pixel boundaries (floor the low edge, ceil the high
/// edge) - selections are treated as absolute/hard-edged rectangles, not
/// sub-pixel regions, matching how the mask itself is always rasterized
/// without antialiasing (see `Selection`'s docs).
fn apply_rect(doc: &mut Document, a: DocPoint, b: DocPoint) {
    let x = a.x.min(b.x).clamp(0.0, doc.width as f64).floor();
    let y = a.y.min(b.y).clamp(0.0, doc.height as f64).floor();
    let right = a.x.max(b.x).clamp(0.0, doc.width as f64).ceil();
    let bottom = a.y.max(b.y).clamp(0.0, doc.height as f64).ceil();

    let mut selection = doc.selection.take().unwrap_or_else(|| Selection::new(doc.width, doc.height));
    selection.set_rect(x, y, right - x, bottom - y);
    doc.selection = Some(selection);
}
