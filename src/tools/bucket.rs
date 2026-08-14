// SPDX-License-Identifier: GPL-3.0-or-later

use cairo::{Context, Format, ImageSurface, Operator};

use crate::editor_state::EditorState;
use crate::model::{DocPoint, Document};

use super::commands::LayerSnapshotCommand;
use super::magic_wand::copy_pixels;
use super::tool::Tool;

/// Classic paint-bucket flood fill: fills the contiguous region of
/// similarly-colored pixels (compared against `EditorState.magic_wand_threshold`
/// - the same tolerance concept the Magic Wand uses to decide a region's
/// extent) on the active layer with the primary color, constrained to the
/// active selection if there is one. Single click, no drag state, same
/// interaction shape as the Magic Wand.
#[derive(Default)]
pub struct BucketTool;

impl Tool for BucketTool {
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
        let mut fill_mask = super::magic_wand::flood_fill(&pixels, width, height, x, y, threshold);

        // Intersect with the active selection, if any, so the fill never
        // spills outside it even where the flood-fill region would
        // otherwise continue - done as a direct byte AND (not sequential
        // cairo masking) so there's no ambiguity about operator semantics.
        if let Some(selection) = doc.selection.as_ref() {
            let mut selection_bytes = vec![0u8; (width * height) as usize];
            let mask = selection.mask_surface();
            let stride = mask.stride() as usize;
            mask.with_data(|data| {
                for row in 0..height as usize {
                    let src = &data[row * stride..row * stride + width as usize];
                    selection_bytes[row * width as usize..(row + 1) * width as usize].copy_from_slice(src);
                }
            })
            .ok();
            for (fill, sel) in fill_mask.iter_mut().zip(selection_bytes.iter()) {
                if *sel == 0 {
                    *fill = 0;
                }
            }
        }

        let layer_index = doc.active_layer;
        let before = doc.layers[layer_index].snapshot_surface();

        let mask_surface = bytes_to_mask(&fill_mask, width, height);
        {
            let layer = &mut doc.layers[layer_index];
            let cr = Context::new(&layer.surface).expect("create cairo context");
            cr.set_operator(Operator::Over);
            let (r, g, b, a) = state.primary_color().to_rgba_f64();
            cr.set_source_rgba(r, g, b, a);
            cr.mask_surface(&mask_surface, 0.0, 0.0).ok();
        }
        doc.mark_dirty();

        let after = doc.layers[layer_index].snapshot_surface();
        doc.push_command(Box::new(LayerSnapshotCommand::new(layer_index, before, after, "Fill")));
    }

    fn on_pointer_move(&mut self, _doc: &mut Document, _state: &EditorState, _pos: DocPoint) {}
    fn on_pointer_up(&mut self, _doc: &mut Document, _state: &EditorState, _pos: DocPoint) {}
}

/// Builds an `A8` mask surface from `width * height` 0/255 bytes -
/// hard-edged (the flood fill itself only ever writes 0 or 255, and this
/// is a plain byte copy, not a cairo fill), matching every other selection/
/// fill mask in the app.
fn bytes_to_mask(bytes: &[u8], width: i32, height: i32) -> ImageSurface {
    let mut surface = ImageSurface::create(Format::A8, width, height).expect("create fill mask");
    let stride = surface.stride() as usize;
    if let Ok(mut data) = surface.data() {
        for row in 0..height as usize {
            let dst = &mut data[row * stride..row * stride + width as usize];
            let src = &bytes[row * width as usize..(row + 1) * width as usize];
            dst.copy_from_slice(src);
        }
    }
    surface
}
