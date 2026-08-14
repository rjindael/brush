// SPDX-License-Identifier: GPL-3.0-or-later

use crate::editor_state::EditorState;
use crate::model::{Bgra, DocPoint, Document};

use super::tool::Tool;

/// Single-click color sampling from the composited (sample-merged) image,
/// no drag state.
#[derive(Default)]
pub struct EyedropperTool;

impl Tool for EyedropperTool {
    fn on_pointer_down(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint) {
        self.pick(doc, state, pos);
    }

    // Keeps sampling while the button stays held and the pointer moves,
    // rather than only on the initial click - lets you drag across the
    // canvas to preview colors before releasing.
    fn on_pointer_move(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint) {
        self.pick(doc, state, pos);
    }
    fn on_pointer_up(&mut self, _doc: &mut Document, _state: &EditorState, _pos: DocPoint) {}
}

impl EyedropperTool {
    fn pick(&self, doc: &mut Document, state: &EditorState, pos: DocPoint) {
        let x = pos.x.floor() as i32;
        let y = pos.y.floor() as i32;
        if x < 0 || y < 0 || x >= doc.width || y >= doc.height {
            return;
        }

        let surface = doc.composited_surface();
        let stride = surface.stride() as usize;
        let Ok(data) = surface.data() else {
            return;
        };

        let offset = y as usize * stride + x as usize * 4;
        if offset + 4 > data.len() {
            return;
        }

        // cairo::Format::ARgb32 is premultiplied, byte order B,G,R,A on a
        // little-endian machine (this app targets Linux desktops only).
        let (b, g, r, a) = (data[offset], data[offset + 1], data[offset + 2], data[offset + 3]);
        let color = if a == 0 {
            Bgra::TRANSPARENT
        } else {
            let unpremultiply = |c: u8| -> u8 { ((c as u32 * 255) / a as u32).min(255) as u8 };
            Bgra::new(unpremultiply(r), unpremultiply(g), unpremultiply(b), a)
        };

        state.set_primary_color(color);
    }
}
