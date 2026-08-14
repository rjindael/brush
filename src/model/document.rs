// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;

use cairo::ImageSurface;

use crate::history::{Command, HistoryStack};

use super::layer::Layer;
use super::selection::Selection;

/// The editable state of a document: its layer stack and everything a
/// `Command` mutates. Kept separate from `Document` itself so that
/// `HistoryStack::push` can hold `&mut DocumentContent` while `Document`
/// simultaneously holds `&mut self.history` (disjoint field borrows) -
/// `Document` transparently derefs to this for ergonomic field access.
pub struct DocumentContent {
    pub width: i32,
    pub height: i32,
    pub layers: Vec<Layer>,
    pub active_layer: usize,
    /// `None` = everything selected (unconstrained); see `Selection`'s docs
    /// for why "Select All" and "Deselect" both currently produce `None`.
    /// Not currently part of undo/redo history - selection state is
    /// treated as ephemeral UI state for now, matching how most editors
    /// don't undo selection changes as their own step by default.
    pub selection: Option<Selection>,

    composited: Option<ImageSurface>,
    composited_dirty: bool,
}

impl DocumentContent {
    pub fn active_layer(&self) -> &Layer {
        &self.layers[self.active_layer]
    }

    pub fn active_layer_mut(&mut self) -> &mut Layer {
        self.composited_dirty = true;
        &mut self.layers[self.active_layer]
    }

    pub fn mark_dirty(&mut self) {
        self.composited_dirty = true;
    }

    /// Layer list management (add/remove/duplicate/reorder/visibility).
    /// Deliberately *not* part of undo/redo history yet, same precedent as
    /// selection changes (see `Selection`'s docs) - a future
    /// `LayerListCommand` capturing the whole `Vec<Layer>` before/after
    /// would be a drop-in addition behind this same API, not a design
    /// change.
    pub fn add_layer(&mut self) {
        let index = self.active_layer + 1;
        let layer = Layer::new_transparent(format!("Layer {}", self.layers.len() + 1), self.width, self.height);
        self.layers.insert(index, layer);
        self.active_layer = index;
        self.mark_dirty();
    }

    pub fn remove_active_layer(&mut self) {
        if self.layers.len() <= 1 {
            return;
        }
        self.layers.remove(self.active_layer);
        if self.active_layer >= self.layers.len() {
            self.active_layer = self.layers.len() - 1;
        }
        self.mark_dirty();
    }

    pub fn duplicate_active_layer(&mut self) {
        let copy = self.layers[self.active_layer].duplicate();
        self.active_layer += 1;
        self.layers.insert(self.active_layer, copy);
        self.mark_dirty();
    }

    pub fn move_active_layer_up(&mut self) {
        if self.active_layer + 1 >= self.layers.len() {
            return;
        }
        self.layers.swap(self.active_layer, self.active_layer + 1);
        self.active_layer += 1;
        self.mark_dirty();
    }

    pub fn move_active_layer_down(&mut self) {
        if self.active_layer == 0 {
            return;
        }
        self.layers.swap(self.active_layer, self.active_layer - 1);
        self.active_layer -= 1;
        self.mark_dirty();
    }

    pub fn set_layer_visible(&mut self, index: usize, visible: bool) {
        if let Some(layer) = self.layers.get_mut(index) {
            layer.visible = visible;
            self.mark_dirty();
        }
    }

    pub fn set_active_layer(&mut self, index: usize) {
        if index < self.layers.len() {
            self.active_layer = index;
        }
    }

    /// The layer stack flattened into a single surface, recomputed lazily
    /// whenever something has been marked dirty since the last call.
    /// Mutable so callers can read raw pixel data back out (e.g. the
    /// eyedropper tool) - `ImageSurface::data()` itself requires `&mut self`.
    pub fn composited_surface(&mut self) -> &mut ImageSurface {
        if self.composited_dirty || self.composited.is_none() {
            self.composited = Some(crate::canvas::compositor::composite(
                &self.layers,
                self.width,
                self.height,
            ));
            self.composited_dirty = false;
        }
        self.composited.as_mut().unwrap()
    }
}

pub struct Document {
    pub content: DocumentContent,
    pub history: HistoryStack,
    pub file_path: Option<PathBuf>,
    pub modified: bool,
}

impl std::ops::Deref for Document {
    type Target = DocumentContent;
    fn deref(&self) -> &DocumentContent {
        &self.content
    }
}

impl std::ops::DerefMut for Document {
    fn deref_mut(&mut self) -> &mut DocumentContent {
        &mut self.content
    }
}

impl Document {
    pub fn new_blank(width: i32, height: i32) -> Self {
        let background = Layer::new_transparent("Background", width, height);
        Document {
            content: DocumentContent {
                width,
                height,
                layers: vec![background],
                active_layer: 0,
                selection: None,
                composited: None,
                composited_dirty: true,
            },
            history: HistoryStack::new(),
            file_path: None,
            modified: false,
        }
    }

    /// Builds a document from an already-decoded layer stack (e.g. a single
    /// flattened layer loaded from an image file).
    pub fn from_layers(width: i32, height: i32, layers: Vec<Layer>) -> Self {
        Document {
            content: DocumentContent {
                width,
                height,
                layers,
                active_layer: 0,
                selection: None,
                composited: None,
                composited_dirty: true,
            },
            history: HistoryStack::new(),
            file_path: None,
            modified: false,
        }
    }

    /// Applies `command` to the document and pushes it onto the undo stack.
    pub fn push_command(&mut self, command: Box<dyn Command>) {
        self.history.push(command, &mut self.content);
        self.modified = true;
    }

    pub fn undo(&mut self) {
        if self.history.undo(&mut self.content) {
            self.modified = true;
        }
    }

    pub fn redo(&mut self) {
        if self.history.redo(&mut self.content) {
            self.modified = true;
        }
    }

    /// Every history entry's label plus the current position, for a
    /// viewable history panel: `history_entries()[i]` is "applied" when
    /// `i < history_cursor()`.
    pub fn history_entries(&self) -> Vec<String> {
        self.history.labels()
    }

    pub fn history_cursor(&self) -> usize {
        self.history.cursor()
    }

    /// Jumps directly to `index` in the undo/redo stack (see
    /// `HistoryStack::jump_to`) - lets a history panel entry be clicked to
    /// go straight there instead of only stepping one at a time.
    pub fn history_jump_to(&mut self, index: usize) {
        self.history.jump_to(index, &mut self.content);
        self.modified = true;
    }
}
