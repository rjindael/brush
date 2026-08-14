// SPDX-License-Identifier: GPL-3.0-or-later

use cairo::{Antialias, Operator};

use crate::editor_state::EditorState;
use crate::model::{DocPoint, Document};

use super::commands::LayerSnapshotCommand;
use super::paint::{paint_dab_with_antialias, paint_segment_with_antialias, StrokeState};
use super::tool::Tool;

/// Like the Paintbrush, but always hard-edged (`Antialias::None`)
/// regardless of `EditorState.antialiasing` - matches Paint.NET's Pencil,
/// distinct from the Paintbrush, for pixel-exact strokes.
#[derive(Default)]
pub struct PencilTool {
    stroke: Option<StrokeState>,
}

impl Tool for PencilTool {
    fn on_pointer_down(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint) {
        let stroke = StrokeState::begin(doc, pos);
        let layer_index = stroke.layer_index;
        self.stroke = Some(stroke);
        paint_dab_with_antialias(doc, layer_index, pos, state.primary_color(), Operator::Over, state, Antialias::None);
    }

    fn on_pointer_move(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint) {
        let Some(stroke) = self.stroke.as_mut() else {
            return;
        };
        let layer_index = stroke.layer_index;
        let from = stroke.last_point;
        paint_segment_with_antialias(doc, layer_index, from, pos, state.primary_color(), Operator::Over, state, Antialias::None);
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
            "Pencil",
        )));
    }
}
