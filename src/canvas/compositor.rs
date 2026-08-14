// SPDX-License-Identifier: GPL-3.0-or-later

use cairo::{Context, Format, ImageSurface};

use crate::model::Layer;

/// Flattens a layer stack (bottom to top) into a single surface. Phase 1
/// only ever has one layer, so this is effectively a passthrough; Phase 4
/// fills in blend-mode-aware multi-layer compositing on top of this same
/// signature.
pub fn composite(layers: &[Layer], width: i32, height: i32) -> ImageSurface {
    let surface = ImageSurface::create(Format::ARgb32, width, height).expect("create surface");
    let cr = Context::new(&surface).expect("create cairo context");

    for layer in layers {
        if !layer.visible {
            continue;
        }
        cr.save().expect("cairo save");
        cr.set_operator(layer.blend_mode.into());
        cr.set_source_surface(&layer.surface, 0.0, 0.0)
            .expect("set layer source surface");
        cr.paint_with_alpha(layer.opacity).expect("paint layer");
        cr.restore().expect("cairo restore");
    }

    surface
}
