// SPDX-License-Identifier: GPL-3.0-or-later

use cairo::{Context, ImageSurface, Operator};

use crate::history::Command;
use crate::model::{DocumentContent, Selection};

/// An independent pixel copy of `surface` - `ImageSurface` doesn't
/// implement `Clone`, and `merge` only gets a borrowed `&dyn Command`, so
/// folding another command's `after` snapshot into this one needs an owned
/// duplicate rather than being able to move it out.
fn copy_surface(surface: &ImageSurface) -> ImageSurface {
    let copy = ImageSurface::create(surface.format(), surface.width(), surface.height())
        .expect("create surface copy");
    let cr = Context::new(&copy).expect("create cairo context");
    cr.set_operator(Operator::Source);
    if cr.set_source_surface(surface, 0.0, 0.0).is_ok() {
        cr.paint().ok();
    }
    copy
}

/// Full-layer-surface before/after snapshot, applied via a single `Source`
/// composite (see `Layer::restore_surface`). Simple and always correct,
/// unlike a replay-based command; not the most memory-efficient (a
/// bounding-box-clipped snapshot would cost less per stroke) but that's a
/// drop-in optimization behind this same `Command` interface later, not a
/// design change.
///
/// Optionally also snapshots the selection before/after (`None` meaning
/// "no selection change", not "deselect") - Move/Resize/Rotate/Paste all
/// mutate `Document.selection` as a side effect that isn't otherwise part
/// of undo/redo history, so without this, undoing e.g. a rotate would
/// revert the pixels but leave the selection outline at its rotated
/// position/shape, visibly out of sync with the pixels.
#[derive(Debug)]
pub struct LayerSnapshotCommand {
    layer_index: usize,
    before: ImageSurface,
    after: ImageSurface,
    label: String,
    selection_before: Option<Selection>,
    selection_after: Option<Selection>,
}

impl LayerSnapshotCommand {
    pub fn new(
        layer_index: usize,
        before: ImageSurface,
        after: ImageSurface,
        label: impl Into<String>,
    ) -> Self {
        LayerSnapshotCommand {
            layer_index,
            before,
            after,
            label: label.into(),
            selection_before: None,
            selection_after: None,
        }
    }

    /// Attaches a selection snapshot pair, restored alongside the pixels on
    /// apply/undo. `None` for either side means "leave the selection as it
    /// currently is" there - pass `Some(selection.duplicate())` even for
    /// "no selection" states by using an empty `Selection`, if that
    /// distinction matters to the caller.
    pub fn with_selection(mut self, before: Option<&Selection>, after: Option<&Selection>) -> Self {
        self.selection_before = before.map(Selection::duplicate);
        self.selection_after = after.map(Selection::duplicate);
        self
    }
}

impl Command for LayerSnapshotCommand {
    // `get_mut` rather than indexing directly: layer list changes
    // (add/remove/reorder) aren't currently part of undo/redo history (see
    // `DocumentContent::add_layer`'s docs), so a history entry recorded
    // against a layer that's since been deleted is a real, reachable case,
    // not just theoretical - and a panic here is fatal to the whole app
    // (GTK signal callbacks can't unwind), so this must degrade to a no-op
    // instead of indexing out of bounds.
    fn apply(&self, content: &mut DocumentContent) {
        if let Some(layer) = content.layers.get_mut(self.layer_index) {
            layer.restore_surface(&self.after);
            content.mark_dirty();
        }
        if let Some(selection) = &self.selection_after {
            content.selection = Some(selection.duplicate());
        }
    }

    fn undo(&self, content: &mut DocumentContent) {
        if let Some(layer) = content.layers.get_mut(self.layer_index) {
            layer.restore_surface(&self.before);
            content.mark_dirty();
        }
        if let Some(selection) = &self.selection_before {
            content.selection = Some(selection.duplicate());
        }
    }

    fn label(&self) -> String {
        self.label.clone()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// Folds a subsequent Move/Resize/Rotate Selection command (the Move
    /// tool's three drag kinds) into a preceding Paste or another such
    /// command on the same layer - so pasting and then immediately
    /// dragging/resizing/rotating it into place undoes as one step,
    /// matching Paint.NET's non-destructive-until-you-move-on-to-something-
    /// else paste behavior, without needing a separate "floating selection"
    /// lifecycle. Keeps this command's original `before` (so undo still
    /// restores what was there prior to the paste) and adopts `other`'s
    /// `after` (the final result, pixels *and* selection, once the
    /// drag/resize/rotate settles).
    fn merge(&mut self, other: &dyn Command) -> bool {
        let Some(other) = other.as_any().downcast_ref::<LayerSnapshotCommand>() else {
            return false;
        };
        if other.layer_index != self.layer_index || !is_floating_manipulation(&other.label) {
            return false;
        }
        if self.label != "Paste" && !is_floating_manipulation(&self.label) {
            return false;
        }
        self.after = copy_surface(&other.after);
        self.selection_after = other.selection_after.as_ref().map(Selection::duplicate);
        true
    }
}

fn is_floating_manipulation(label: &str) -> bool {
    matches!(label, "Move Selection" | "Resize Selection" | "Rotate Selection")
}
