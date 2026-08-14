// SPDX-License-Identifier: GPL-3.0-or-later

use crate::editor_state::EditorState;
use crate::model::{DocPoint, Document};

use super::tool::Tool;

/// Doesn't touch the document directly - clicking with the Text tool opens
/// a floating text-entry overlay (`BrushCanvasView`'s `on_text_requested`
/// callback, wired up in `window.rs`) positioned at the click point. The
/// typed text is only rendered onto the active layer when that overlay
/// closes (clicking away commits it), not per-keystroke - editing happens
/// in a plain GTK text view, not on the canvas pixels themselves. Kept as
/// a real `Tool` (rather than special-cased entirely outside the tool
/// system) so it still participates in the tools palette/`win.active-tool`/
/// keybindings machinery uniformly.
#[derive(Default)]
pub struct TextTool;

impl Tool for TextTool {
    fn on_pointer_down(&mut self, _doc: &mut Document, _state: &EditorState, _pos: DocPoint) {}
    fn on_pointer_move(&mut self, _doc: &mut Document, _state: &EditorState, _pos: DocPoint) {}
    fn on_pointer_up(&mut self, _doc: &mut Document, _state: &EditorState, _pos: DocPoint) {}
}
