// SPDX-License-Identifier: GPL-3.0-or-later

use crate::model::DocumentContent;

/// A single undoable/redoable edit. Implementations should snapshot the
/// affected pixel region (before/after), rather than trying to be
/// deterministically replayable, so correctness doesn't depend on every tool
/// proving bit-for-bit reproducibility.
pub trait Command: std::fmt::Debug {
    fn apply(&self, content: &mut DocumentContent);
    fn undo(&self, content: &mut DocumentContent);

    /// Attempt to fold `other` (the command about to be pushed) into `self`
    /// (the most recent command on the stack), e.g. to coalesce a brush
    /// stroke's sub-steps into one undo entry - or a Paste immediately
    /// followed by dragging it into place, so undo reverts the whole
    /// paste-and-position in one step rather than needing two. Returns
    /// whether the merge happened; if `false`, `other` is pushed as its
    /// own entry.
    #[allow(unused_variables)]
    fn merge(&mut self, other: &dyn Command) -> bool {
        false
    }

    /// Human-readable label for a future Edit > Undo "<label>" menu item.
    fn label(&self) -> String;

    /// Enables `merge` implementations to downcast `other` back to their
    /// own concrete type.
    fn as_any(&self) -> &dyn std::any::Any;
}
