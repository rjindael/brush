/* editor_state.rs
 *
 * Copyright 2026 rjindael
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <https://www.gnu.org/licenses/>.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
use std::cell::{Cell, RefCell};

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

/// Shared, observable editor state: everything that the canvas, rulers,
/// status bar, tool-options bar and layers panel all need to react to
mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::EditorState)]
    pub struct EditorState {
        #[property(get, set)]
        pub zoom: Cell<f64>,
        #[property(get, set)]
        pub scroll_x: Cell<f64>,
        #[property(get, set)]
        pub scroll_y: Cell<f64>,
        #[property(get, set)]
        pub cursor_x: Cell<f64>,
        #[property(get, set)]
        pub cursor_y: Cell<f64>,
        #[property(get, set)]
        pub cursor_visible: Cell<bool>,
        #[property(get, set)]
        pub active_tool: RefCell<String>,
        #[property(get, set)]
        pub show_grid: Cell<bool>,
        /// Packed 0xAARRGGBB (glib has no GValue-compatible plain-struct color type)
        /// Use `EditorState::{primary,secondary}_color()`/`set_{primary,secondary}_color()` for the `model::Bgra` view.
        #[property(get, set)]
        pub primary_color_argb: Cell<u32>,
        #[property(get, set)]
        pub secondary_color_argb: Cell<u32>,
        /// Paintbrush/eraser diameter in document pixels. Shared across both tools for now
        #[property(get, set)]
        pub brush_size: Cell<f64>,
        #[property(get, set)]
        pub antialiasing: Cell<bool>,
        /// Magic wand color-distance tolerance (0 = only exact-matching
        /// pixels, larger = more permissive)
        #[property(get, set)]
        pub magic_wand_threshold: Cell<f64>,
        /// Resampling filter for selection resize, as a plain lowercase
        /// string ("nearest"/"bilinear"/"best") rather than a GObject enum -
        /// see `tools::move_tool::parse_resize_filter` for the cairo mapping.
        #[property(get, set)]
        pub resize_filter: RefCell<String>,
        /// Live preview of the Move tool's current drag (translate or
        /// resize), in document-space `(x, y, w, h)`
        #[property(get, set)]
        pub move_preview_active: Cell<bool>,
        #[property(get, set)]
        pub move_preview_x: Cell<f64>,
        #[property(get, set)]
        pub move_preview_y: Cell<f64>,
        #[property(get, set)]
        pub move_preview_w: Cell<f64>,
        #[property(get, set)]
        pub move_preview_h: Cell<f64>,
        /// Live rotation angle (radians) for a Rotate-handle drag 
        #[property(get, set)]
        pub move_preview_rotation: Cell<f64>,
        /// Whether Ctrl is currently held during a canvas drag
        #[property(get, set)]
        pub ctrl_held: Cell<bool>,
        /// Whether a Text-tool edit is in progress - gates drawing the
        /// blinking text-insertion caret in `canvas::view`. Kept as
        /// ephemeral render-only state here (like `move_preview_*`) rather
        /// than baked into the floating layer's pixels, since the caret
        /// itself must never end up part of the committed text.
        #[property(get, set)]
        pub text_cursor_active: Cell<bool>,
        #[property(get, set)]
        pub text_cursor_x: Cell<f64>,
        #[property(get, set)]
        pub text_cursor_top: Cell<f64>,
        #[property(get, set)]
        pub text_cursor_bottom: Cell<f64>,
    }

    impl Default for EditorState {
        fn default() -> Self {
            EditorState {
                zoom: Cell::new(1.0),
                scroll_x: Cell::new(0.0),
                scroll_y: Cell::new(0.0),
                cursor_x: Cell::new(0.0),
                cursor_y: Cell::new(0.0),
                cursor_visible: Cell::new(false),
                active_tool: RefCell::new(String::from("paintbrush")),
                show_grid: Cell::new(false),
                primary_color_argb: Cell::new(crate::model::Bgra::BLACK.to_argb_u32()),
                secondary_color_argb: Cell::new(crate::model::Bgra::WHITE.to_argb_u32()),
                brush_size: Cell::new(12.0),
                antialiasing: Cell::new(true),
                magic_wand_threshold: Cell::new(32.0),
                resize_filter: RefCell::new(String::from("bilinear")),
                move_preview_active: Cell::new(false),
                move_preview_x: Cell::new(0.0),
                move_preview_y: Cell::new(0.0),
                move_preview_w: Cell::new(0.0),
                move_preview_h: Cell::new(0.0),
                move_preview_rotation: Cell::new(0.0),
                ctrl_held: Cell::new(false),
                text_cursor_active: Cell::new(false),
                text_cursor_x: Cell::new(0.0),
                text_cursor_top: Cell::new(0.0),
                text_cursor_bottom: Cell::new(0.0),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for EditorState {
        const NAME: &'static str = "BrushEditorState";
        type Type = super::EditorState;
    }

    #[glib::derived_properties]
    impl ObjectImpl for EditorState {}
}

glib::wrapper! {
    pub struct EditorState(ObjectSubclass<imp::EditorState>);
}

impl EditorState {
    pub fn new() -> Self {
        glib::Object::builder().build()
    }

    /// Sets the zoom factor, clamping to `model::Zoom`'s valid range.
    pub fn set_zoom_clamped(&self, factor: f64) {
        self.set_zoom(crate::model::Zoom::new(factor).factor());
    }

    pub fn primary_color(&self) -> crate::model::Bgra {
        crate::model::Bgra::from_argb_u32(self.primary_color_argb())
    }

    pub fn set_primary_color(&self, color: crate::model::Bgra) {
        self.set_primary_color_argb(color.to_argb_u32());
    }

    pub fn secondary_color(&self) -> crate::model::Bgra {
        crate::model::Bgra::from_argb_u32(self.secondary_color_argb())
    }

    pub fn set_secondary_color(&self, color: crate::model::Bgra) {
        self.set_secondary_color_argb(color.to_argb_u32());
    }

    /// Swaps primary/secondary colors.
    pub fn swap_colors(&self) {
        let primary = self.primary_color_argb();
        self.set_primary_color_argb(self.secondary_color_argb());
        self.set_secondary_color_argb(primary);
    }
}

impl Default for EditorState {
    fn default() -> Self {
        Self::new()
    }
}
