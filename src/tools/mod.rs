// SPDX-License-Identifier: GPL-3.0-or-later

mod bucket;
mod clipboard;
mod commands;
mod eraser;
mod eyedropper;
mod magic_wand;
mod move_tool;
mod paint;
mod paintbrush;
mod pencil;
mod select_lasso;
mod select_rect;
mod text;
mod tool;

pub use clipboard::{clear_masked, extract_cropped, from_texture, to_texture, ClipboardImage};
pub use commands::LayerSnapshotCommand;
pub use move_tool::{
    hit_test_handle, hit_test_rotate_handle, point_in_rect, rotate_handle_position, Handle, HANDLE_HIT_PX,
};
pub use tool::{Tool, ToolKind};
