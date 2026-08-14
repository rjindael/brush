// SPDX-License-Identifier: GPL-3.0-or-later

use crate::editor_state::EditorState;
use crate::model::{DocPoint, Document, Selection};

use super::tool::Tool;

/// Threshold-based flood-fill selection (classic iterative 4-connected
/// flood fill comparing each candidate pixel's color distance from the
/// clicked pixel against `EditorState::magic_wand_threshold`) - not ML,
/// deliberately, so the result is always predictable from the threshold:
/// same click, same threshold, same selection, every time.
#[derive(Default)]
pub struct MagicWandTool;

impl Tool for MagicWandTool {
    fn on_pointer_down(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint) {
        let x = pos.x.floor() as i32;
        let y = pos.y.floor() as i32;
        if x < 0 || y < 0 || x >= doc.width || y >= doc.height {
            return;
        }

        let width = doc.width;
        let height = doc.height;
        let threshold = state.magic_wand_threshold();
        let pixels = copy_pixels(doc, width, height);
        let mask = flood_fill(&pixels, width, height, x, y, threshold);

        let mut selection = Selection::new(width, height);
        selection.set_from_mask_bytes(&mask);
        doc.selection = Some(selection);
    }

    fn on_pointer_move(&mut self, _doc: &mut Document, _state: &EditorState, _pos: DocPoint) {}
    fn on_pointer_up(&mut self, _doc: &mut Document, _state: &EditorState, _pos: DocPoint) {}
}

/// Copies the composited (sample-merged) image into a plain `Vec<u8>` of
/// straight (unpremultiplied) BGRA bytes, so the flood fill below can work
/// with simple indexing instead of juggling cairo surface borrows and
/// stride padding pixel-by-pixel.
pub(super) fn copy_pixels(doc: &mut Document, width: i32, height: i32) -> Vec<u8> {
    let surface = doc.composited_surface();
    let stride = surface.stride() as usize;
    let mut out = vec![0u8; (width * height * 4) as usize];
    if let Ok(data) = surface.data() {
        for row in 0..height as usize {
            let src = &data[row * stride..row * stride + width as usize * 4];
            let dst = &mut out[row * width as usize * 4..(row + 1) * width as usize * 4];
            dst.copy_from_slice(src);
        }
    }
    out
}

fn pixel_at(pixels: &[u8], width: i32, x: i32, y: i32) -> (u8, u8, u8, u8) {
    let idx = ((y * width + x) * 4) as usize;
    let (b, g, r, a) = (pixels[idx], pixels[idx + 1], pixels[idx + 2], pixels[idx + 3]);
    if a == 0 {
        return (0, 0, 0, 0);
    }
    let unpremultiply = |c: u8| ((c as u32 * 255) / a as u32).min(255) as u8;
    (unpremultiply(r), unpremultiply(g), unpremultiply(b), a)
}

fn color_distance(a: (u8, u8, u8, u8), b: (u8, u8, u8, u8)) -> f64 {
    let dr = a.0 as f64 - b.0 as f64;
    let dg = a.1 as f64 - b.1 as f64;
    let db = a.2 as f64 - b.2 as f64;
    let da = a.3 as f64 - b.3 as f64;
    (dr * dr + dg * dg + db * db + da * da).sqrt()
}

pub(super) fn flood_fill(pixels: &[u8], width: i32, height: i32, start_x: i32, start_y: i32, threshold: f64) -> Vec<u8> {
    let target = pixel_at(pixels, width, start_x, start_y);
    let mut visited = vec![false; (width * height) as usize];
    let mut mask = vec![0u8; (width * height) as usize];
    let mut stack = vec![(start_x, start_y)];

    while let Some((x, y)) = stack.pop() {
        if x < 0 || y < 0 || x >= width || y >= height {
            continue;
        }
        let idx = (y * width + x) as usize;
        if visited[idx] {
            continue;
        }
        visited[idx] = true;

        if color_distance(pixel_at(pixels, width, x, y), target) <= threshold {
            mask[idx] = 255;
            stack.push((x + 1, y));
            stack.push((x - 1, y));
            stack.push((x, y + 1));
            stack.push((x, y - 1));
        }
    }

    mask
}
