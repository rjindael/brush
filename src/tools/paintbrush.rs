// SPDX-License-Identifier: GPL-3.0-or-later

use cairo::Operator;

use crate::editor_state::EditorState;
use crate::model::{DocPoint, Document};

use super::commands::LayerSnapshotCommand;
use super::paint::{paint_dab, paint_segment, StrokeState};
use super::tool::Tool;

#[derive(Default)]
pub struct PaintbrushTool {
    stroke: Option<StrokeState>,
}

impl Tool for PaintbrushTool {
    fn on_pointer_down(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint) {
        let stroke = StrokeState::begin(doc, pos);
        let layer_index = stroke.layer_index;
        self.stroke = Some(stroke);
        paint_dab(doc, layer_index, pos, state.primary_color(), Operator::Over, state);
    }

    fn on_pointer_move(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint) {
        let Some(stroke) = self.stroke.as_mut() else {
            return;
        };
        let layer_index = stroke.layer_index;
        let from = stroke.last_point;
        paint_segment(doc, layer_index, from, pos, state.primary_color(), Operator::Over, state);
        stroke.last_point = pos;
    }

    fn on_pointer_up(&mut self, doc: &mut Document, _state: &EditorState, _pos: DocPoint) {
        let Some(stroke) = self.stroke.take() else {
            return;
        };
        let after = doc.layers[stroke.layer_index].snapshot_surface();
        doc.push_command(Box::new(LayerSnapshotCommand::new(
            stroke.layer_index,
            stroke.before,
            after,
            "Paintbrush",
        )));
    }
}
