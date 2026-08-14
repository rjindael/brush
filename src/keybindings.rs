/* keybindings.rs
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

//! Central accelerator table

use gtk::prelude::*;

pub const ACCELS: &[(&str, &[&str])] = &[
    ("app.quit", &["<Control>q"]),
    ("app.preferences", &["<Control>comma"]),
    ("app.shortcuts", &["<Control>question"]),
    ("win.new-document", &["<Control>n"]),
    ("win.open", &["<Control>o"]),
    ("win.save", &["<Control>s"]),
    ("win.save-as", &["<Control><Shift>s"]),
    ("win.undo", &["<Control>z"]),
    ("win.redo", &["<Control>y", "<Control><Shift>z"]),
    ("win.active-tool::paintbrush", &["B"]),
    ("win.active-tool::pencil", &["P"]),
    ("win.active-tool::eraser", &["E"]),
    ("win.active-tool::bucket", &["F"]),
    ("win.active-tool::eyedropper", &["O"]),
    ("win.active-tool::select-rect", &["S"]),
    ("win.active-tool::select-lasso", &["L"]),
    ("win.active-tool::magic-wand", &["W"]),
    ("win.active-tool::move", &["M"]),
    ("win.active-tool::text", &["T"]),
    ("win.swap-colors", &["X"]),
    ("win.select-all", &["<Control>a"]),
    ("win.deselect", &["<Control><Shift>a", "Escape"]),
    ("win.cut", &["<Control>x"]),
    ("win.copy", &["<Control>c"]),
    ("win.paste", &["<Control>v"]),
    ("win.delete-selection", &["Delete"]),
    ("win.toggle-tools-panel", &["F9"]),
    ("win.toggle-side-panel", &["<Shift>F9"]),
];

/// Applies every entry in [`ACCELS`] to `app`.
pub fn apply(app: &impl IsA<gtk::Application>) {
    for (action, accels) in ACCELS {
        app.set_accels_for_action(action, accels);
    }
}
