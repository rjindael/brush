// SPDX-License-Identifier: GPL-3.0-or-later

use crate::model::DocumentContent;

use super::Command;

/// Fixed cap on undo depth. A real memory-budget-based limit (matching
/// Paint.NET's available-memory-driven history depth) can replace this
/// later if it proves too small/large in practice.
const MAX_DEPTH: usize = 100;

/// Linear undo/redo stack: `commands[..cursor]` have been applied,
/// `commands[cursor..]` are the redo tail. Pushing a new command after an
/// undo truncates the redo tail, same as any standard editor.
pub struct HistoryStack {
    commands: Vec<Box<dyn Command>>,
    cursor: usize,
}

impl HistoryStack {
    pub fn new() -> Self {
        HistoryStack {
            commands: Vec::new(),
            cursor: 0,
        }
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor < self.commands.len()
    }

    /// Applies `command` and pushes it onto the stack, discarding any redo
    /// tail. If it merges into the previous command (e.g. continuing a brush
    /// stroke), no new entry is added.
    pub fn push(&mut self, command: Box<dyn Command>, content: &mut DocumentContent) {
        self.commands.truncate(self.cursor);

        if let Some(top) = self.commands.last_mut() {
            if top.merge(command.as_ref()) {
                command.apply(content);
                return;
            }
        }

        command.apply(content);
        self.commands.push(command);
        self.cursor += 1;

        if self.commands.len() > MAX_DEPTH {
            let overflow = self.commands.len() - MAX_DEPTH;
            self.commands.drain(0..overflow);
            self.cursor -= overflow;
        }
    }

    pub fn undo(&mut self, content: &mut DocumentContent) -> bool {
        if !self.can_undo() {
            return false;
        }
        self.cursor -= 1;
        self.commands[self.cursor].undo(content);
        true
    }

    pub fn redo(&mut self, content: &mut DocumentContent) -> bool {
        if !self.can_redo() {
            return false;
        }
        self.commands[self.cursor].apply(content);
        self.cursor += 1;
        true
    }

    /// Every command's label, in order, for a viewable history panel.
    pub fn labels(&self) -> Vec<String> {
        self.commands.iter().map(|c| c.label()).collect()
    }

    /// Index of the next redo-able command (equivalently, the number of
    /// applied commands) - the history panel highlights this position.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Moves directly to `index` (repeatedly undoing or redoing as needed)
    /// so a history panel entry can be clicked to jump straight to that
    /// point, rather than only stepping one at a time.
    pub fn jump_to(&mut self, index: usize, content: &mut DocumentContent) {
        let index = index.min(self.commands.len());
        while self.cursor > index {
            self.undo(content);
        }
        while self.cursor < index {
            self.redo(content);
        }
    }
}

impl Default for HistoryStack {
    fn default() -> Self {
        Self::new()
    }
}
