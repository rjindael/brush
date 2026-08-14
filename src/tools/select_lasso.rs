// SPDX-License-Identifier: GPL-3.0-or-later

use crate::editor_state::EditorState;
use crate::model::{DocPoint, Document, Selection};

use super::tool::Tool;

/// Freeform lasso selection: traces the pointer's path while dragging and
/// fills the resulting polygon. Selection changes aren't currently part of
/// undo/redo history (see `Selection`'s docs).
#[derive(Default)]
pub struct SelectLassoTool {
    points: Vec<DocPoint>,
}

impl Tool for SelectLassoTool {
    fn on_pointer_down(&mut self, _doc: &mut Document, _state: &EditorState, pos: DocPoint) {
        self.points.clear();
        self.points.push(pos);
    }

    fn on_pointer_move(&mut self, doc: &mut Document, _state: &EditorState, pos: DocPoint) {
        if self.points.is_empty() {
            return;
        }
        self.points.push(pos);
        self.apply(doc);
    }

    fn on_pointer_up(&mut self, doc: &mut Document, _state: &EditorState, pos: DocPoint) {
        if self.points.is_empty() {
            return;
        }
        self.points.push(pos);
        if self.traced_area() {
            self.apply(doc);
        } else {
            doc.selection = None;
        }
        self.points.clear();
    }
}

/// Below this many document pixels of bounding-box extent (in either
/// axis), a lasso drag is treated as a plain click rather than an
/// intentional trace - clicking without dragging deselects instead of
/// leaving a degenerate (near-zero-area) selection behind.
const CLICK_TOLERANCE: f64 = 2.0;

impl SelectLassoTool {
    /// Whether the traced path covers enough area to be a real lasso trace
    /// rather than an accidental jitter on a click.
    fn traced_area(&self) -> bool {
        let (mut min_x, mut min_y) = (f64::MAX, f64::MAX);
        let (mut max_x, mut max_y) = (f64::MIN, f64::MIN);
        for p in &self.points {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }
        (max_x - min_x) > CLICK_TOLERANCE || (max_y - min_y) > CLICK_TOLERANCE
    }

    fn apply(&self, doc: &mut Document) {
        if self.points.len() < 3 {
            return;
        }
        let points: Vec<(f64, f64)> = self.points.iter().map(|p| (p.x, p.y)).collect();
        let mut selection = Selection::new(doc.width, doc.height);
        selection.set_polygon(&points);
        doc.selection = Some(selection);
    }
}
