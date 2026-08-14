// SPDX-License-Identifier: GPL-3.0-or-later

use crate::editor_state::EditorState;
use crate::model::{DocPoint, Document};

use super::bucket::BucketTool;
use super::eraser::EraserTool;
use super::eyedropper::EyedropperTool;
use super::magic_wand::MagicWandTool;
use super::move_tool::MoveTool;
use super::paintbrush::PaintbrushTool;
use super::pencil::PencilTool;
use super::select_lasso::SelectLassoTool;
use super::select_rect::SelectRectTool;
use super::text::TextTool;

/// A pointer-driven editing tool. Implementations never touch GTK event
/// controllers directly. `BrushCanvasView` is the single input funnel that
/// translates widget-space events into `DocPoint`s and dispatches here,
/// keeping tools plain, testable Rust.
pub trait Tool {
    fn on_pointer_down(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint);
    fn on_pointer_move(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint);
    fn on_pointer_up(&mut self, doc: &mut Document, state: &EditorState, pos: DocPoint);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Paintbrush,
    Pencil,
    Eraser,
    Bucket,
    Eyedropper,
    SelectRect,
    SelectLasso,
    MagicWand,
    Move,
    Text,
}

impl ToolKind {
    pub const ALL: &'static [ToolKind] = &[
        ToolKind::Paintbrush,
        ToolKind::Pencil,
        ToolKind::Eraser,
        ToolKind::Bucket,
        ToolKind::Eyedropper,
        ToolKind::SelectRect,
        ToolKind::SelectLasso,
        ToolKind::MagicWand,
        ToolKind::Move,
        ToolKind::Text,
    ];

    /// The `win.active-tool` action-target / `EditorState.active-tool` value.
    pub fn action_target(self) -> &'static str {
        match self {
            ToolKind::Paintbrush => "paintbrush",
            ToolKind::Pencil => "pencil",
            ToolKind::Eraser => "eraser",
            ToolKind::Bucket => "bucket",
            ToolKind::Eyedropper => "eyedropper",
            ToolKind::SelectRect => "select-rect",
            ToolKind::SelectLasso => "select-lasso",
            ToolKind::MagicWand => "magic-wand",
            ToolKind::Move => "move",
            ToolKind::Text => "text",
        }
    }

    pub fn from_action_target(name: &str) -> Option<Self> {
        match name {
            "paintbrush" => Some(ToolKind::Paintbrush),
            "pencil" => Some(ToolKind::Pencil),
            "eraser" => Some(ToolKind::Eraser),
            "bucket" => Some(ToolKind::Bucket),
            "eyedropper" => Some(ToolKind::Eyedropper),
            "select-rect" => Some(ToolKind::SelectRect),
            "select-lasso" => Some(ToolKind::SelectLasso),
            "magic-wand" => Some(ToolKind::MagicWand),
            "move" => Some(ToolKind::Move),
            "text" => Some(ToolKind::Text),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ToolKind::Paintbrush => "Paintbrush",
            ToolKind::Pencil => "Pencil",
            ToolKind::Eraser => "Eraser",
            ToolKind::Bucket => "Paint Bucket",
            ToolKind::Eyedropper => "Eyedropper",
            ToolKind::SelectRect => "Rectangle Select",
            ToolKind::SelectLasso => "Lasso Select",
            ToolKind::MagicWand => "Magic Wand",
            ToolKind::Move => "Move Selection",
            ToolKind::Text => "Text",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            ToolKind::Paintbrush => "paintbrush-symbolic",
            ToolKind::Pencil => "pencil-symbolic",
            ToolKind::Eraser => "eraser-symbolic",
            ToolKind::Bucket => "fill-tool-symbolic",
            ToolKind::Eyedropper => "color-picker-symbolic",
            ToolKind::SelectRect => "edit-select-all-symbolic",
            ToolKind::SelectLasso => "cage-symbolic",
            ToolKind::MagicWand => "magic-wand-symbolic",
            ToolKind::Move => "select-symbolic",
            ToolKind::Text => "insert-text-symbolic",
        }
    }

    /// This tool's default cursor (a GTK/CSS cursor name). Paintbrush,
    /// Pencil and Eraser use `"none"` - the canvas draws its own
    /// brush-size preview outline instead (see `canvas/view.rs`'s
    /// `snapshot()`), `Move`'s cursor is overridden dynamically - see
    /// `canvas/view.rs`'s `update_hover_cursor`.
    pub fn cursor_name(self) -> &'static str {
        match self {
            ToolKind::Paintbrush | ToolKind::Pencil | ToolKind::Eraser => "none",
            ToolKind::Bucket => "crosshair",
            ToolKind::Eyedropper => "crosshair",
            ToolKind::SelectRect | ToolKind::SelectLasso | ToolKind::MagicWand => "crosshair",
            ToolKind::Move => "default",
            ToolKind::Text => "text",
        }
    }

    pub fn build(self) -> Box<dyn Tool> {
        match self {
            ToolKind::Paintbrush => Box::new(PaintbrushTool::default()),
            ToolKind::Pencil => Box::new(PencilTool::default()),
            ToolKind::Eraser => Box::new(EraserTool::default()),
            ToolKind::Bucket => Box::new(BucketTool),
            ToolKind::Eyedropper => Box::new(EyedropperTool),
            ToolKind::SelectRect => Box::new(SelectRectTool::default()),
            ToolKind::SelectLasso => Box::new(SelectLassoTool::default()),
            ToolKind::MagicWand => Box::new(MagicWandTool),
            ToolKind::Move => Box::new(MoveTool::default()),
            ToolKind::Text => Box::new(TextTool),
        }
    }
}
