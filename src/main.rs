/* main.rs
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

mod application;
mod canvas;
mod config;
mod editor_state;
mod history;
mod hud;
mod io;
mod keybindings;
mod model;
mod ruler;
mod tools;
mod window;

use self::application::BrushApplication;
use self::window::BrushWindow;

use config::{GETTEXT_PACKAGE, LOCALEDIR, PKGDATADIR};
use gettextrs::{bind_textdomain_codeset, bindtextdomain, textdomain};
use gtk::{gio, glib};
use gtk::prelude::*;

/// Resolves the gresource bundle to load. Release/Flatpak builds always use
/// the installed `PKGDATADIR` path (resources are only ever installed
/// there). Debug builds additionally try, in order:
/// - a `BRUSH_RESOURCE_PATH` env var override
/// - the Meson build tree's `builddir/src/brush.gresource` relative to the current directory
fn resource_path() -> String {
    if cfg!(debug_assertions) {
        if let Ok(path) = std::env::var("BRUSH_RESOURCE_PATH") {
            return path;
        }
        let build_tree_path = std::path::Path::new("builddir/src/brush.gresource");
        if build_tree_path.exists() {
            return build_tree_path.to_string_lossy().into_owned();
        }
    }
    PKGDATADIR.to_owned() + "/brush.gresource"
}

fn main() -> glib::ExitCode {
    // Set up gettext translations
    bindtextdomain(GETTEXT_PACKAGE, LOCALEDIR).expect("Unable to bind the text domain");
    bind_textdomain_codeset(GETTEXT_PACKAGE, "UTF-8")
        .expect("Unable to set the text domain encoding");
    textdomain(GETTEXT_PACKAGE).expect("Unable to switch to the text domain");

    // Load resources
    let resources = gio::Resource::load(resource_path()).expect("Could not load resources");
    gio::resources_register(&resources);

    // Create a new GtkApplication. The application manages our main loop,
    // application windows, integration with the window manager/compositor, and
    // desktop features such as file opening and single-instance applications.
    let app = BrushApplication::new("dev.rjindael.Brush", &gio::ApplicationFlags::empty());

    // Run the application. This function will block until the application
    // exits. Upon return, we have our exit code to return to the shell. (This
    // is the code you see when you do `echo $?` after running a command in a
    // terminal.
    app.run()
}
