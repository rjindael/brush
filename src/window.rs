/* window.rs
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

use std::cell::{Cell, OnceCell, RefCell};
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, gio, glib};

use crate::canvas::BrushCanvasView;
use crate::editor_state::EditorState;
use crate::model::{Document, Layer, Selection};
use crate::ruler::BrushRulerView;
use crate::tools::{ClipboardImage, LayerSnapshotCommand, ToolKind};

const APP_ID: &str = "dev.rjindael.Brush";

/// Maps a `Command::label()` to an icon name for the history panel
fn history_icon_for_label(label: &str) -> &'static str {
    match label {
        "Paintbrush" => "document-edit-symbolic",
        "Pencil" => "edit-symbolic",
        "Eraser" => "edit-clear-all-symbolic",
        "Fill" => "color-fill-symbolic",
        "Cut" => "edit-cut-symbolic",
        "Copy" => "edit-copy-symbolic",
        "Paste" => "edit-paste-symbolic",
        "Delete" => "edit-delete-symbolic",
        "Move Selection" => "object-move-symbolic",
        "Resize Selection" => "object-select-symbolic",
        "Rotate Selection" => "object-rotate-right-symbolic",
        _ => "document-edit-symbolic",
    }
}

/// Renders a thumbnail sized to the layer's own aspect ratio (scaled to fit
/// within `max_size` on its longer side), not a fixed square - a square
/// thumbnail for a non-square layer used to letterbox/pillarbox with the
/// checkerboard transparency pattern showing through the padding, which
/// reads as "this layer has a transparent border" even though it doesn't;
/// sizing the surface itself to the scaled layer dimensions means every
/// checkerboard pixel shown is real transparency. Returns the texture plus
/// its actual (width, height) so the caller can size the `Picture` widget
/// to match instead of forcing it square too.
fn layer_thumbnail_texture(layer: &Layer, max_size: i32) -> (gdk::Texture, i32, i32) {
    let (lw, lh) = (layer.width().max(1) as f64, layer.height().max(1) as f64);
    let scale = (max_size as f64 / lw).min(max_size as f64 / lh);
    let (tw, th) = ((lw * scale).round().max(1.0) as i32, (lh * scale).round().max(1.0) as i32);

    let thumb = cairo::ImageSurface::create(cairo::Format::ARgb32, tw, th).expect("create thumbnail surface");
    let cr = cairo::Context::new(&thumb).expect("create cairo context");

    const TILE: f64 = 6.0;
    let cols = (tw as f64 / TILE).ceil() as i32 + 1;
    let rows = (th as f64 / TILE).ceil() as i32 + 1;
    for row in 0..rows {
        for col in 0..cols {
            if (row + col) % 2 == 0 {
                cr.set_source_rgb(0.85, 0.85, 0.85);
            } else {
                cr.set_source_rgb(0.65, 0.65, 0.65);
            }
            cr.rectangle(col as f64 * TILE, row as f64 * TILE, TILE, TILE);
            cr.fill().ok();
        }
    }

    cr.save().ok();
    cr.scale(scale, scale);
    let pattern = cairo::SurfacePattern::create(&layer.surface);
    pattern.set_filter(cairo::Filter::Good);
    if cr.set_source(&pattern).is_ok() {
        cr.rectangle(0.0, 0.0, lw, lh);
        cr.fill().ok();
    }
    cr.restore().ok();

    (crate::tools::to_texture(&thumb), tw, th)
}

/// Imports any `gdk_pixbuf`-decodable image (not just PNG) as a new
/// document's single flattened background layer - used by `open_document`
/// for anything that isn't a `.brush` project. Deliberately leaves
/// `file_path` unset: "Save" now means "save the `.brush` project", and an
/// imported flat image has no project file yet to save back over.
fn load_flattened_image(path: &Path) -> std::io::Result<Document> {
    let pixbuf =
        gtk::gdk_pixbuf::Pixbuf::from_file(path).map_err(|e| std::io::Error::other(e.to_string()))?;
    // Round-trips through PNG bytes rather than hand-rolling
    // straight-alpha-RGBA -> premultiplied-BGRA conversion: reuses cairo's
    // own (already-used-elsewhere, well-tested) PNG decoder instead of new
    // pixel-format math.
    let png_bytes = pixbuf
        .save_to_bufferv("png", &[])
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let surface = cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(png_bytes))
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let width = surface.width();
    let height = surface.height();
    let layer = Layer::from_surface(gettext("Background"), surface);
    Ok(Document::from_layers(width, height, vec![layer]))
}

fn compose_temp_onto_base(base: &cairo::ImageSurface, temp: &Layer) -> cairo::ImageSurface {
    let composed = cairo::ImageSurface::create(cairo::Format::ARgb32, base.width(), base.height()).expect("create surface");
    let cr = cairo::Context::new(&composed).expect("create cairo context");
    cr.set_operator(cairo::Operator::Source);
    if cr.set_source_surface(base, 0.0, 0.0).is_ok() {
        cr.paint().ok();
    }
    cr.set_operator(temp.blend_mode.into());
    if cr.set_source_surface(&temp.surface, 0.0, 0.0).is_ok() {
        cr.paint_with_alpha(temp.opacity).ok();
    }
    composed
}

/// Maps a `Gtk.FontDialogButton`'s chosen `Pango.FontDescription` onto
/// cairo's toy font API (family name, size in doc pixels, slant, weight) -
/// a coarse mapping (cairo's toy API only has two weights and two slants,
/// vs. Pango's much finer-grained scale) but good enough for a first pass
/// at the Text tool. Falls back to a plain sans-serif default if no font
/// has been picked yet.
fn describe_font(desc: Option<&gtk::pango::FontDescription>) -> (String, f64, cairo::FontSlant, cairo::FontWeight) {
    let Some(desc) = desc else {
        return ("sans-serif".to_string(), 24.0, cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    };
    let family = desc.family().map(|f| f.to_string()).unwrap_or_else(|| "sans-serif".to_string());
    let size = if desc.size() > 0 {
        desc.size() as f64 / gtk::pango::SCALE as f64
    } else {
        24.0
    };
    let slant = match desc.style() {
        gtk::pango::Style::Italic | gtk::pango::Style::Oblique => cairo::FontSlant::Italic,
        _ => cairo::FontSlant::Normal,
    };
    let weight = match desc.weight() {
        gtk::pango::Weight::Semibold
        | gtk::pango::Weight::Bold
        | gtk::pango::Weight::Ultrabold
        | gtk::pango::Weight::Heavy
        | gtk::pango::Weight::Ultraheavy => cairo::FontWeight::Bold,
        _ => cairo::FontWeight::Normal,
    };
    (family, size, slant, weight)
}

fn history_row(icon_name: &str, label: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.set_margin_start(6);
    row.set_margin_end(6);
    row.set_margin_top(4);
    row.set_margin_bottom(4);
    row.append(&gtk::Image::from_icon_name(icon_name));
    let text = gtk::Label::new(Some(label));
    text.set_halign(gtk::Align::Start);
    row.append(&text);
    row
}

mod imp {
    use super::*;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/dev/rjindael/Brush/window.ui")]
    pub struct BrushWindow {
        // Template widgets
        #[template_child]
        pub header_bar: TemplateChild<adw::HeaderBar>,
        #[template_child]
        pub toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub canvas_scroller: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub canvas_view: TemplateChild<BrushCanvasView>,
        #[template_child]
        pub h_ruler: TemplateChild<BrushRulerView>,
        #[template_child]
        pub v_ruler: TemplateChild<BrushRulerView>,
        #[template_child]
        pub tools_palette: TemplateChild<gtk::Box>,
        #[template_child]
        pub right_panel: TemplateChild<gtk::Box>,
        #[template_child]
        pub tools_split_view: TemplateChild<adw::OverlaySplitView>,
        #[template_child]
        pub layers_split_view: TemplateChild<adw::OverlaySplitView>,
        #[template_child]
        pub history_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub color_bar: TemplateChild<gtk::Box>,
        #[template_child]
        pub layers_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub layer_add_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub layer_remove_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub layer_duplicate_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub layer_up_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub layer_down_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub cursor_position_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub zoom_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub brush_options: TemplateChild<gtk::Box>,
        #[template_child]
        pub brush_size_scale: TemplateChild<gtk::Scale>,
        #[template_child]
        pub brush_size_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub antialiasing_toggle: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub magic_wand_separator: TemplateChild<gtk::Separator>,
        #[template_child]
        pub magic_wand_options: TemplateChild<gtk::Box>,
        #[template_child]
        pub magic_wand_threshold_scale: TemplateChild<gtk::Scale>,
        #[template_child]
        pub magic_wand_threshold_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub move_separator: TemplateChild<gtk::Separator>,
        #[template_child]
        pub move_options: TemplateChild<gtk::Box>,
        #[template_child]
        pub resize_filter_dropdown: TemplateChild<gtk::DropDown>,
        #[template_child]
        pub text_separator: TemplateChild<gtk::Separator>,
        #[template_child]
        pub text_options: TemplateChild<gtk::Box>,
        #[template_child]
        pub text_font_button: TemplateChild<gtk::FontDialogButton>,

        pub document: RefCell<Option<Rc<RefCell<Document>>>>,
        pub editor_state: RefCell<Option<EditorState>>,
        pub settings: OnceCell<gio::Settings>,
        /// App-internal cut/copy/paste clipboard - see `ClipboardImage`'s
        /// docs for why this isn't the OS clipboard (yet).
        pub clipboard: RefCell<Option<ClipboardImage>>,
        /// A paste still floating on its own temporary layer, not yet
        /// merged down - see `paste_surface_at`'s docs.
        pub pending_paste: RefCell<Option<PendingPaste>>,
        /// A Text-tool edit in progress: the raw typed string plus where it
        /// anchors in document space - see `begin_text_editing`'s docs.
        pub pending_text: RefCell<Option<PendingText>>,
        /// Set while an unsaved-changes prompt's "Save" response is waiting
        /// on `save_document` to actually finish (which may involve an
        /// async file-save dialog) - checked by `after_save_attempt` to
        /// decide whether to finally close the window. See
        /// `prompt_save_before_close`'s docs.
        pub pending_close: Cell<bool>,
    }

    pub struct PendingPaste {
        pub base_layer_index: usize,
        pub temp_layer_index: usize,
        pub base_before: cairo::ImageSurface,
        /// The history-panel label used when this floating layer commits -
        /// "Paste" or "Text", both of which share this same
        /// floating-temp-layer-until-you-let-go mechanism.
        pub label: &'static str,
    }

    pub struct PendingText {
        pub doc_pos: crate::model::DocPoint,
        pub buffer: String,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for BrushWindow {
        const NAME: &'static str = "BrushWindow";
        type Type = super::BrushWindow;
        type ParentType = adw::ApplicationWindow;

        fn class_init(klass: &mut Self::Class) {
            // Custom widget children referenced from the template (e.g.
            // $BrushCanvasView) must be registered with the GType system
            // before the template XML is bound.
            BrushCanvasView::static_type();
            BrushRulerView::static_type();
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for BrushWindow {
        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();

            let settings = gio::Settings::new(APP_ID);
            obj.set_default_size(settings.int("window-width"), settings.int("window-height"));
            if settings.boolean("is-maximized") {
                obj.maximize();
            }
            self.settings
                .set(settings)
                .expect("BrushWindow settings already initialized");

            let document = Rc::new(RefCell::new(Document::new_blank(1280, 720)));
            let editor_state = EditorState::new();

            self.canvas_view.set_document(document.clone());
            self.canvas_view.set_editor_state(editor_state.clone());

            // Rulers share the canvas's own scroll adjustments (created by
            // canvas_scroller for the canvas_view Scrollable child) so they
            // can never drift out of sync with what's actually on screen.
            if let Some(hadjustment) = self.canvas_view.hadjustment() {
                self.h_ruler.set_adjustment(hadjustment);
            }
            if let Some(vadjustment) = self.canvas_view.vadjustment() {
                self.v_ruler.set_adjustment(vadjustment);
            }
            self.h_ruler.set_editor_state(editor_state.clone());
            self.v_ruler.set_editor_state(editor_state.clone());

            self.document.replace(Some(document));
            self.editor_state.replace(Some(editor_state.clone()));

            self.update_zoom_label();
            self.update_cursor_label();

            for property in ["zoom", "cursor-x", "cursor-y", "cursor-visible"] {
                let weak = obj.downgrade();
                editor_state.connect_notify_local(Some(property), move |_, _| {
                    let Some(obj) = weak.upgrade() else { return };
                    let this = obj.imp();
                    this.update_zoom_label();
                    this.update_cursor_label();
                });
            }

            self.setup_history_actions();
            self.setup_document_actions();
            self.setup_view_actions();
            self.setup_panel_actions();
            self.setup_selection_actions();
            self.setup_clipboard_actions();
            self.setup_tool_actions();
            self.build_tools_palette(&editor_state);
            self.build_color_areas(&editor_state);
            self.setup_tool_options(&editor_state);
            self.setup_layers_panel();
            self.setup_history_panel();

            {
                let weak = obj.downgrade();
                self.canvas_view.set_on_document_edited(move || {
                    let Some(window) = weak.upgrade() else { return };
                    let this = window.imp();
                    this.refresh_history_panel();
                    this.refresh_layers_panel();

                    // Only the Move tool's "click away to let go of a
                    // floating paste" flow should auto-commit here - a
                    // Text-tool click also leaves `doc.selection` at
                    // `None` (Text never sets one), and without this
                    // tool check this branch used to fire right after the
                    // very click that opened a text edit, committing (and
                    // discarding) the empty temp layer before any typing
                    // happened.
                    let is_move = this
                        .editor_state
                        .borrow()
                        .as_ref()
                        .map(|s| s.active_tool() == crate::tools::ToolKind::Move.action_target())
                        .unwrap_or(false);
                    if is_move && this.pending_paste.borrow().is_some() {
                        let deselected = this
                            .document
                            .borrow()
                            .as_ref()
                            .map(|d| d.borrow().selection.is_none())
                            .unwrap_or(false);
                        if deselected {
                            this.commit_pending_paste();
                        }
                    }
                });
            }
            {
                let weak = obj.downgrade();
                self.canvas_view.set_on_selection_ready(move || {
                    let Some(window) = weak.upgrade() else { return };
                    window.imp().switch_to_move_tool();
                });
            }
            {
                let weak = obj.downgrade();
                self.canvas_view.set_on_text_requested(move |doc_pos| {
                    let Some(window) = weak.upgrade() else { return };
                    window.imp().begin_text_editing(doc_pos);
                });
            }
            {
                let weak = obj.downgrade();
                let key_controller = gtk::EventControllerKey::new();
                key_controller.connect_key_pressed(move |_, keyval, _keycode, modifiers| {
                    let Some(window) = weak.upgrade() else {
                        return glib::Propagation::Proceed;
                    };
                    window.imp().handle_text_key(keyval, modifiers)
                });
                self.canvas_view.add_controller(key_controller);
            }
            {
                let weak = obj.downgrade();
                let focus_controller = gtk::EventControllerFocus::new();
                focus_controller.connect_leave(move |_| {
                    let Some(window) = weak.upgrade() else { return };
                    window.imp().finish_text_editing();
                });
                self.canvas_view.add_controller(focus_controller);
            }
            self.refresh_history_panel();
            self.refresh_layers_panel();
        }
    }

    impl WidgetImpl for BrushWindow {}

    impl WindowImpl for BrushWindow {
        fn close_request(&self) -> glib::Propagation {
            let modified = self
                .document
                .borrow()
                .as_ref()
                .map(|d| d.borrow().modified)
                .unwrap_or(false);
            // `pending_close` means we're already mid-flow from the prompt
            // below (its "Save" response calls `save_document` then
            // re-closes via `destroy()`, which doesn't re-fire
            // `close-request` - see `after_save_attempt`) - only prompt on
            // a genuine first close attempt.
            if modified && !self.pending_close.get() {
                self.prompt_save_before_close();
                return glib::Propagation::Stop;
            }
            self.save_window_geometry();
            self.parent_close_request()
        }
    }

    impl ApplicationWindowImpl for BrushWindow {}
    impl AdwApplicationWindowImpl for BrushWindow {}

    impl BrushWindow {
        fn update_zoom_label(&self) {
            if let Some(state) = self.editor_state.borrow().as_ref() {
                self.zoom_label
                    .set_label(&format!("{:.0}%", state.zoom() * 100.0));
            }
        }

        fn update_cursor_label(&self) {
            if let Some(state) = self.editor_state.borrow().as_ref() {
                let text = if state.cursor_visible() {
                    format!("{:.0}, {:.0}", state.cursor_x(), state.cursor_y())
                } else {
                    "—, —".to_string()
                };
                self.cursor_position_label.set_label(&text);
            }
        }

        fn save_window_geometry(&self) {
            if let Some(settings) = self.settings.get() {
                let obj = self.obj();
                let (width, height) = obj.default_size();
                let _ = settings.set_int("window-width", width);
                let _ = settings.set_int("window-height", height);
                let _ = settings.set_boolean("is-maximized", obj.is_maximized());
            }
        }

        fn show_toast(&self, message: &str) {
            self.toast_overlay.add_toast(adw::Toast::new(message));
        }

        /// Shown from `close_request` whenever the document has unsaved
        /// changes (`Document::modified`, already correctly tracked by
        /// every edit/undo/redo and cleared on save - see its docs) -
        /// gated on that flag rather than a raw history-length check so it
        /// also resets correctly after a save and after every edit,
        /// not just the first one.
        fn prompt_save_before_close(&self) {
            let dialog = adw::AlertDialog::builder()
                .heading(gettext("Save changes before closing?"))
                .body(gettext("If you don't save, your changes will be lost."))
                .close_response("cancel")
                .default_response("save")
                .build();
            dialog.add_response("cancel", &gettext("Cancel"));
            dialog.add_response("discard", &gettext("Discard"));
            dialog.add_response("save", &gettext("Save"));
            dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
            dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);

            let weak = self.obj().downgrade();
            dialog.connect_response(None, move |_, response| {
                let Some(window) = weak.upgrade() else { return };
                let imp = window.imp();
                match response {
                    "discard" => {
                        imp.save_window_geometry();
                        window.destroy();
                    }
                    "save" => {
                        // `write_native` (reached either directly or via
                        // the save-as dialog's callback) calls
                        // `after_save_attempt` once it's actually done,
                        // which checks this flag and closes the window
                        // then - not here, since saving to a brand new
                        // path is asynchronous.
                        imp.pending_close.set(true);
                        imp.save_document(false);
                    }
                    _ => {}
                }
            });
            dialog.present(Some(&self.obj().clone()));
        }

        /// Finishes the "Save" response from `prompt_save_before_close`,
        /// once a save attempt (sync or async) has actually completed -
        /// closes the window only if it succeeded (`Document::modified`
        /// back to `false`), so a failed or cancelled save leaves the
        /// window open with its prompt already dismissed rather than
        /// silently discarding unsaved work.
        fn after_save_attempt(&self) {
            if !self.pending_close.get() {
                return;
            }
            self.pending_close.set(false);
            let modified = self
                .document
                .borrow()
                .as_ref()
                .map(|d| d.borrow().modified)
                .unwrap_or(false);
            if !modified {
                self.save_window_geometry();
                self.obj().destroy();
            }
        }

        fn setup_history_actions(&self) {
            let obj = self.obj();

            let action_undo = gio::ActionEntry::builder("undo")
                .activate(|window: &super::BrushWindow, _, _| {
                    window.imp().undo();
                })
                .build();
            let action_redo = gio::ActionEntry::builder("redo")
                .activate(|window: &super::BrushWindow, _, _| {
                    window.imp().redo();
                })
                .build();

            obj.add_action_entries([action_undo, action_redo]);
        }

        fn setup_view_actions(&self) {
            let obj = self.obj();

            let action_show_grid = gio::ActionEntry::builder("show-grid")
                .state(false.to_variant())
                .activate(|window: &super::BrushWindow, action, _| {
                    let current = action
                        .state()
                        .and_then(|value| value.get::<bool>())
                        .unwrap_or(false);
                    let new_state = !current;
                    action.set_state(&new_state.to_variant());
                    window.imp().set_show_grid(new_state);
                })
                .build();

            obj.add_action_entries([action_show_grid]);
        }

        fn set_show_grid(&self, value: bool) {
            if let Some(state) = self.editor_state.borrow().as_ref() {
                state.set_show_grid(value);
            }
        }

        fn setup_panel_actions(&self) {
            let obj = self.obj();

            let action_toggle_tools = gio::ActionEntry::builder("toggle-tools-panel")
                .state(true.to_variant())
                .activate(|window: &super::BrushWindow, action, _| {
                    let current = action.state().and_then(|v| v.get::<bool>()).unwrap_or(true);
                    let new_state = !current;
                    action.set_state(&new_state.to_variant());
                    window.imp().tools_split_view.set_show_sidebar(new_state);
                })
                .build();

            let action_toggle_side = gio::ActionEntry::builder("toggle-side-panel")
                .state(true.to_variant())
                .activate(|window: &super::BrushWindow, action, _| {
                    let current = action.state().and_then(|v| v.get::<bool>()).unwrap_or(true);
                    let new_state = !current;
                    action.set_state(&new_state.to_variant());
                    window.imp().layers_split_view.set_show_sidebar(new_state);
                })
                .build();

            obj.add_action_entries([action_toggle_tools, action_toggle_side]);
        }

        fn setup_layers_panel(&self) {
            {
                let weak = self.obj().downgrade();
                self.layer_add_button.connect_clicked(move |_| {
                    let Some(window) = weak.upgrade() else { return };
                    window.imp().layer_op(|doc| doc.add_layer());
                });
            }
            {
                let weak = self.obj().downgrade();
                self.layer_remove_button.connect_clicked(move |_| {
                    let Some(window) = weak.upgrade() else { return };
                    window.imp().layer_op(|doc| doc.remove_active_layer());
                });
            }
            {
                let weak = self.obj().downgrade();
                self.layer_duplicate_button.connect_clicked(move |_| {
                    let Some(window) = weak.upgrade() else { return };
                    window.imp().layer_op(|doc| doc.duplicate_active_layer());
                });
            }
            {
                let weak = self.obj().downgrade();
                self.layer_up_button.connect_clicked(move |_| {
                    let Some(window) = weak.upgrade() else { return };
                    window.imp().layer_op(|doc| doc.move_active_layer_up());
                });
            }
            {
                let weak = self.obj().downgrade();
                self.layer_down_button.connect_clicked(move |_| {
                    let Some(window) = weak.upgrade() else { return };
                    window.imp().layer_op(|doc| doc.move_active_layer_down());
                });
            }
            {
                let weak = self.obj().downgrade();
                self.layers_list.connect_row_selected(move |_, row| {
                    let Some(window) = weak.upgrade() else { return };
                    let Some(row) = row else { return };
                    let index = row.index();
                    if index < 0 {
                        return;
                    }
                    window.imp().select_layer_row(index as usize);
                });
            }
        }

        /// Runs `f` against the document, then refreshes the layers panel
        /// and redraws - shared by every layers-toolbar button.
        fn layer_op(&self, f: impl FnOnce(&mut Document)) {
            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            {
                let mut doc = document.borrow_mut();
                f(&mut doc);
            }
            self.canvas_view.invalidate();
            self.refresh_layers_panel();
        }

        /// Converts a clicked layers-list row index (topmost layer shown
        /// first, see `refresh_layers_panel`) back into a model index and
        /// makes it the active layer.
        fn select_layer_row(&self, row_index: usize) {
            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            let mut doc = document.borrow_mut();
            let count = doc.layers.len();
            if row_index >= count {
                return;
            }
            doc.set_active_layer(count - 1 - row_index);
        }

        fn set_layer_visible(&self, index: usize, visible: bool) {
            if let Some(document) = self.document.borrow().as_ref() {
                document.borrow_mut().set_layer_visible(index, visible);
            }
            self.canvas_view.invalidate();
        }

        /// Rebuilds the layers list, topmost layer first (matching Pinta
        /// and most other editors - `Document`'s own `layers` vec is
        /// bottom-to-top, for compositing order), and selects whichever
        /// row corresponds to the current active layer.
        fn refresh_layers_panel(&self) {
            self.layers_list.remove_all();

            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            let doc = document.borrow();
            let active = doc.active_layer;
            let count = doc.layers.len();

            const THUMBNAIL_SIZE: i32 = 28;

            for (i, layer) in doc.layers.iter().enumerate().rev() {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                row.set_margin_start(6);
                row.set_margin_end(6);
                row.set_margin_top(4);
                row.set_margin_bottom(4);

                let (texture, thumb_w, thumb_h) = layer_thumbnail_texture(layer, THUMBNAIL_SIZE);
                let thumbnail = gtk::Picture::for_paintable(&texture);
                thumbnail.set_content_fit(gtk::ContentFit::Contain);
                thumbnail.set_size_request(thumb_w, thumb_h);
                thumbnail.set_can_shrink(true);
                thumbnail.set_halign(gtk::Align::Center);
                let thumb_frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                thumb_frame.set_size_request(THUMBNAIL_SIZE, THUMBNAIL_SIZE);
                thumb_frame.set_halign(gtk::Align::Start);
                thumb_frame.set_valign(gtk::Align::Center);
                thumb_frame.append(&thumbnail);
                row.append(&thumb_frame);

                let visible_check = gtk::CheckButton::new();
                visible_check.set_active(layer.visible);
                {
                    let weak = self.obj().downgrade();
                    visible_check.connect_toggled(move |check| {
                        let Some(window) = weak.upgrade() else { return };
                        window.imp().set_layer_visible(i, check.is_active());
                    });
                }
                row.append(&visible_check);

                let label = gtk::Label::new(Some(&layer.name));
                label.set_halign(gtk::Align::Start);
                label.set_hexpand(true);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                row.append(&label);

                self.layers_list.append(&row);
            }
            drop(doc);

            if let Some(row) = self.layers_list.row_at_index((count - 1 - active) as i32) {
                self.layers_list.select_row(Some(&row));
            }
        }

        /// Wires up the (right-panel) history list: single-click a row to
        /// jump the document's undo/redo cursor straight to that point
        /// (`Document::history_jump_to`), rather than only stepping one
        /// entry at a time via Ctrl+Z/Y.
        fn setup_history_panel(&self) {
            let weak = self.obj().downgrade();
            self.history_list.connect_row_selected(move |_, row| {
                let Some(window) = weak.upgrade() else { return };
                let Some(row) = row else { return };
                let index = row.index();
                if index < 0 {
                    return;
                }
                window.imp().jump_history(index as usize);
            });
        }

        fn jump_history(&self, index: usize) {
            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            {
                let mut doc = document.borrow_mut();
                if doc.history_cursor() == index {
                    return;
                }
                doc.history_jump_to(index);
            }
            self.canvas_view.invalidate();
            self.refresh_history_panel();
        }

        /// Rebuilds the history list from the document's current undo
        /// stack, with a synthetic "Document Created" entry at index 0
        /// representing the pre-history baseline, and selects whichever
        /// row matches the current undo/redo cursor.
        fn refresh_history_panel(&self) {
            self.history_list.remove_all();

            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            let doc = document.borrow();
            let entries = doc.history_entries();
            let cursor = doc.history_cursor();
            drop(doc);

            self.history_list.append(&history_row("document-new-symbolic", &gettext("Document Created")));
            for label_text in &entries {
                self.history_list.append(&history_row(history_icon_for_label(label_text), label_text));
            }

            if let Some(row) = self.history_list.row_at_index(cursor as i32) {
                self.history_list.select_row(Some(&row));
            }
        }

        fn setup_selection_actions(&self) {
            let obj = self.obj();

            let action_select_all = gio::ActionEntry::builder("select-all")
                .activate(|window: &super::BrushWindow, _, _| {
                    window.imp().clear_selection();
                })
                .build();
            let action_deselect = gio::ActionEntry::builder("deselect")
                .activate(|window: &super::BrushWindow, _, _| {
                    window.imp().clear_selection();
                })
                .build();

            obj.add_action_entries([action_select_all, action_deselect]);
        }

        /// Both "Select All" and "Deselect" currently just clear to `None`
        /// (unconstrained); see `Selection`'s docs for why that's correct
        /// for now, not merely a shortcut.
        fn clear_selection(&self) {
            // Deselecting is how you "let go" of a floating paste, same as
            // clicking away from it or switching tools.
            self.commit_pending_paste();
            if let Some(document) = self.document.borrow().as_ref() {
                document.borrow_mut().selection = None;
            }
            self.canvas_view.invalidate();
        }

        fn setup_clipboard_actions(&self) {
            let obj = self.obj();

            let action_copy = gio::ActionEntry::builder("copy")
                .activate(|window: &super::BrushWindow, _, _| window.imp().copy_selection(false))
                .build();
            let action_cut = gio::ActionEntry::builder("cut")
                .activate(|window: &super::BrushWindow, _, _| window.imp().copy_selection(true))
                .build();
            let action_paste = gio::ActionEntry::builder("paste")
                .activate(|window: &super::BrushWindow, _, _| window.imp().paste_clipboard())
                .build();
            let action_delete = gio::ActionEntry::builder("delete-selection")
                .activate(|window: &super::BrushWindow, _, _| window.imp().delete_selection())
                .build();

            obj.add_action_entries([action_copy, action_cut, action_paste, action_delete]);
        }

        /// Clears the selected pixels in place, without touching the
        /// clipboard - distinct from Cut. Previously users had to lean on
        /// Cut for this and, before `Selection`'s rasterization was fixed
        /// to always be hard-edged (`Antialias::None`), a soft/antialiased
        /// selection edge meant `clear_masked`'s `Operator::DestOut` only
        /// partially cleared boundary pixels, requiring the same operation
        /// repeated several times to finish clearing them.
        fn delete_selection(&self) {
            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            let mut document = document.borrow_mut();
            let Some(selection) = document.selection.as_ref() else {
                return;
            };
            if selection.is_empty() {
                return;
            }
            let mask = selection.mask_surface();

            let layer_index = document.active_layer;
            let before = document.layers[layer_index].snapshot_surface();
            crate::tools::clear_masked(&mut document.layers[layer_index].surface, &mask);
            document.mark_dirty();
            let after = document.layers[layer_index].snapshot_surface();
            document.push_command(Box::new(LayerSnapshotCommand::new(layer_index, before, after, "Delete")));

            drop(document);
            self.canvas_view.invalidate();
            self.refresh_history_panel();
        }

        fn copy_selection(&self, cut: bool) {
            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            let mut document = document.borrow_mut();
            let Some(selection) = document.selection.as_ref() else {
                return;
            };
            if selection.is_empty() {
                return;
            }
            let Some((x, y, w, h)) = selection.bounds() else {
                return;
            };
            let mask = selection.mask_surface();

            let layer_index = document.active_layer;
            let layer_surface = document.layers[layer_index].snapshot_surface();
            let clip = crate::tools::extract_cropped(&layer_surface, &mask, x, y, w, h);

            // Also push to the real OS clipboard so the selection can be
            // pasted into other apps - the app-internal `clipboard` field
            // (below) stays the source of truth for same-session paste
            // position, since the OS clipboard can't carry that.
            self.obj()
                .clipboard()
                .set_texture(&crate::tools::to_texture(&clip.surface_handle()));

            self.clipboard.replace(Some(clip));

            if cut {
                let before = document.layers[layer_index].snapshot_surface();
                crate::tools::clear_masked(&mut document.layers[layer_index].surface, &mask);
                document.mark_dirty();
                let after = document.layers[layer_index].snapshot_surface();
                document.push_command(Box::new(LayerSnapshotCommand::new(layer_index, before, after, "Cut")));
                drop(document);
                self.canvas_view.invalidate();
                self.refresh_history_panel();
            } else {
                drop(document);
                // Matches Paint.NET's flow of select-then-immediately-drag;
                // Cut doesn't get this since nothing visible remains at the
                // original selection to drag.
                self.switch_to_move_tool();
            }
        }

        /// Pastes the app-internal clipboard (preserving its original
        /// cut/copy position) if one exists from this session; otherwise
        /// falls back to reading an image from the real OS clipboard
        /// (e.g. a screenshot, or a copy from another app), pasted at the
        /// document origin since the OS clipboard carries no position info.
        fn paste_clipboard(&self) {
            let Some(document) = self.document.borrow().clone() else {
                return;
            };

            if let Some(clip) = self.clipboard.borrow().as_ref() {
                self.paste_surface_at(&document, clip.surface_handle(), clip.x, clip.y);
                return;
            }
            drop(document);

            let window = self.obj().clone();
            let callback_window = window.clone();
            window.clipboard().read_texture_async(gio::Cancellable::NONE, move |result| {
                let Ok(Some(texture)) = result else { return };
                let Some(document) = callback_window.imp().document.borrow().clone() else {
                    return;
                };
                let surface = crate::tools::from_texture(&texture);
                callback_window.imp().paste_surface_at(&document, surface, 0, 0);
            });
        }

        /// Pastes onto a brand new temporary layer, inserted directly
        /// above the current active layer, rather than compositing onto
        /// it directly - the base layer's pixels stay completely untouched
        /// until `commit_pending_paste` merges the temp layer down (when
        /// the user "lets go": switches away from the Move tool,
        /// deselects, or starts a new paste), matching Paint.NET's
        /// non-destructive floating-selection paste. If a paste is already
        /// floating, it's committed first.
        fn paste_surface_at(&self, document: &Rc<RefCell<Document>>, clip_surface: cairo::ImageSurface, clip_x: i32, clip_y: i32) {
            self.commit_pending_paste();

            let clip_w = clip_surface.width();
            let clip_h = clip_surface.height();

            let mut doc = document.borrow_mut();
            let base_layer_index = doc.active_layer;

            let temp_layer = Layer::new_transparent(gettext("Pasted Layer"), doc.width, doc.height);
            {
                let cr = cairo::Context::new(&temp_layer.surface).expect("create cairo context");
                cr.set_operator(cairo::Operator::Over);
                if cr.set_source_surface(&clip_surface, clip_x as f64, clip_y as f64).is_ok() {
                    cr.rectangle(clip_x as f64, clip_y as f64, clip_w as f64, clip_h as f64);
                    cr.fill().ok();
                }
            }

            let base_before = doc.layers[base_layer_index].snapshot_surface();
            let temp_layer_index = base_layer_index + 1;
            doc.layers.insert(temp_layer_index, temp_layer);
            doc.active_layer = temp_layer_index;
            doc.mark_dirty();

            let mut selection = Selection::new(doc.width, doc.height);
            selection.set_rect(clip_x as f64, clip_y as f64, clip_w as f64, clip_h as f64);
            doc.selection = Some(selection);

            drop(doc);
            self.pending_paste.replace(Some(PendingPaste {
                base_layer_index,
                temp_layer_index,
                base_before,
                label: "Paste",
            }));

            self.canvas_view.invalidate();
            self.refresh_layers_panel();
            self.switch_to_move_tool();
        }

        /// Merges a floating paste's temporary layer down into its base
        /// layer and pushes a single undoable command (base layer +
        /// selection, before vs. after) - "letting go" of the paste.
        /// Whatever the user did to the temp layer while it floated
        /// (moved/resized/rotated it via the Move tool, changed its
        /// opacity/blend mode via the layers panel) is respected, since
        /// this just composites the temp layer's current state like any
        /// normal layer merge-down.
        fn commit_pending_paste(&self) {
            self.pending_text.take();
            self.set_text_editing_actions_enabled(true);
            if let Some(state) = self.editor_state.borrow().as_ref() {
                state.set_text_cursor_active(false);
            }
            let Some(pending) = self.pending_paste.take() else {
                return;
            };
            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            let mut doc = document.borrow_mut();
            if pending.temp_layer_index >= doc.layers.len() {
                return;
            }

            let selection_after = doc.selection.as_ref().map(|s| s.duplicate());
            let after = compose_temp_onto_base(&pending.base_before, &doc.layers[pending.temp_layer_index]);

            doc.layers[pending.base_layer_index].restore_surface(&after);
            doc.layers.remove(pending.temp_layer_index);
            doc.active_layer = pending.base_layer_index;
            doc.selection = None;
            doc.mark_dirty();

            let command = LayerSnapshotCommand::new(pending.base_layer_index, pending.base_before, after, pending.label)
                .with_selection(None, selection_after.as_ref());
            doc.push_command(Box::new(command));

            drop(doc);
            self.canvas_view.invalidate();
            self.refresh_history_panel();
            self.refresh_layers_panel();
        }

        /// Discards a still-floating paste entirely (its temp layer and
        /// all) rather than committing it - used when Undo is pressed
        /// while a paste hasn't landed yet, since "undo the paste" should
        /// mean "as if it never happened", not "commit it, then undo that".
        fn cancel_pending_paste(&self) {
            self.pending_text.take();
            self.set_text_editing_actions_enabled(true);
            if let Some(state) = self.editor_state.borrow().as_ref() {
                state.set_text_cursor_active(false);
            }
            let Some(pending) = self.pending_paste.take() else {
                return;
            };
            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            let mut doc = document.borrow_mut();
            if pending.temp_layer_index < doc.layers.len() {
                doc.layers.remove(pending.temp_layer_index);
            }
            doc.active_layer = pending.base_layer_index.min(doc.layers.len().saturating_sub(1));
            doc.selection = None;
            doc.mark_dirty();
            drop(doc);
            self.canvas_view.invalidate();
            self.refresh_layers_panel();
        }

        /// Begins an on-canvas text edit anchored at `doc_pos`. The typed
        /// text lives on its own floating temporary layer (the same
        /// mechanism `paste_surface_at` uses: the base layer underneath is
        /// never touched until you commit) and is *live-previewed* on the
        /// actual canvas on every keystroke and font change, driven
        /// directly by raw key events on the canvas itself (`handle_text_key`)
        /// rather than a separate floating popover/text-entry widget - what
        /// you see while typing is exactly what you'll get, drawn right
        /// where you clicked. Reimplementing full text-editing affordances
        /// (IME composition, click-to-position cursor, text selection) from
        /// scratch is out of scope; this is append/backspace-at-the-end
        /// only, which covers the common case of typing a short label.
        fn begin_text_editing(&self, doc_pos: crate::model::DocPoint) {
            // Let go of anything already floating (a previous paste/text)
            // before starting a new one.
            self.commit_pending_paste();

            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            let (base_layer_index, temp_layer_index, base_before) = {
                let mut doc = document.borrow_mut();
                let base_layer_index = doc.active_layer;
                let base_before = doc.layers[base_layer_index].snapshot_surface();
                let temp_layer = Layer::new_transparent(gettext("Text Layer"), doc.width, doc.height);
                let temp_layer_index = base_layer_index + 1;
                doc.layers.insert(temp_layer_index, temp_layer);
                doc.active_layer = temp_layer_index;
                doc.mark_dirty();
                (base_layer_index, temp_layer_index, base_before)
            };
            self.pending_paste.replace(Some(PendingPaste {
                base_layer_index,
                temp_layer_index,
                base_before,
                label: "Text",
            }));
            self.pending_text.replace(Some(PendingText {
                doc_pos,
                buffer: String::new(),
            }));
            self.refresh_layers_panel();
            self.canvas_view.invalidate();
            self.canvas_view.grab_focus();
            // Single-key accelerators (tool shortcuts, X for swap-colors,
            // Delete for delete-selection, ...) would otherwise fire
            // *instead of* typing the corresponding character, since
            // `Gtk.Application`'s accelerators are global-scope by design
            // (they work regardless of what has keyboard focus) - disabling
            // the underlying actions while a text edit is in progress is
            // the correct way to suppress that, not fighting event
            // propagation from `handle_text_key`.
            self.set_text_editing_actions_enabled(false);
            // Draws the caret immediately at the click position, before any
            // typing happens.
            self.refresh_text_preview();
        }

        /// Disables (or re-enables) the actions bound to single, unmodified
        /// keys that would otherwise collide with typing into an in-progress
        /// text edit - see `begin_text_editing`'s docs for why disabling the
        /// action, not just trying to consume the key event first, is the
        /// reliable fix.
        fn set_text_editing_actions_enabled(&self, enabled: bool) {
            let obj = self.obj();
            for name in ["active-tool", "swap-colors", "delete-selection", "select-all", "deselect"] {
                if let Some(action) = obj.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                    action.set_enabled(enabled);
                }
            }
        }

        /// Routes a key press into the in-progress text edit, if any -
        /// wired to an `EventControllerKey` on the canvas widget. Returns
        /// `Propagation::Proceed` whenever there's nothing to edit or the
        /// key isn't one this handles (including anything held with
        /// Control/Alt, so e.g. Ctrl+Z still reaches `win.undo` instead of
        /// being swallowed as a literal 'z'), so normal accelerators and
        /// tool shortcuts keep working outside of an active text edit.
        fn handle_text_key(&self, keyval: gdk::Key, modifiers: gdk::ModifierType) -> glib::Propagation {
            if self.pending_text.borrow().is_none() {
                return glib::Propagation::Proceed;
            }
            if modifiers.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
                return glib::Propagation::Proceed;
            }
            match keyval {
                gdk::Key::Escape => {
                    self.cancel_pending_paste();
                    return glib::Propagation::Stop;
                }
                gdk::Key::Return | gdk::Key::KP_Enter => {
                    if let Some(pending) = self.pending_text.borrow_mut().as_mut() {
                        pending.buffer.push('\n');
                    }
                }
                gdk::Key::BackSpace => {
                    if let Some(pending) = self.pending_text.borrow_mut().as_mut() {
                        pending.buffer.pop();
                    }
                }
                _ => match keyval.to_unicode() {
                    Some(ch) if !ch.is_control() => {
                        if let Some(pending) = self.pending_text.borrow_mut().as_mut() {
                            pending.buffer.push(ch);
                        }
                    }
                    _ => return glib::Propagation::Proceed,
                },
            }
            self.refresh_text_preview();
            glib::Propagation::Stop
        }

        /// Re-renders the in-progress text edit's floating layer from
        /// `pending_text`'s current buffer and `text_font_button`'s current
        /// font - called after every key handled by `handle_text_key` and
        /// on every font change.
        fn refresh_text_preview(&self) {
            let Some((doc_pos, text)) = self
                .pending_text
                .borrow()
                .as_ref()
                .map(|p| (p.doc_pos, p.buffer.clone()))
            else {
                return;
            };
            let font_desc = self.text_font_button.font_desc();
            self.update_text_preview(doc_pos, &text, font_desc.as_ref());
        }

        /// Lets go of an in-progress text edit when the canvas loses
        /// keyboard focus (e.g. clicking a panel button rather than the
        /// canvas itself) - committing if anything was typed, discarding
        /// the empty floating layer otherwise. Mirrors what used to be the
        /// popover's `connect_closed` handler.
        fn finish_text_editing(&self) {
            let Some(pending) = self.pending_text.take() else {
                return;
            };
            if pending.buffer.trim().is_empty() {
                self.cancel_pending_paste();
            } else {
                self.commit_pending_paste();
            }
        }

        /// Re-renders the current in-progress text onto the floating text
        /// layer (clearing it first) so the canvas always shows exactly
        /// what's in the entry, in the currently-selected font - called on
        /// every keystroke and font change, not just once at the end.
        /// Multi-line via a plain per-line loop using cairo's toy font API
        /// (matching `ruler/view.rs`'s existing use of it) rather than a
        /// full `pangocairo` layout engine, so no word-wrap/justification.
        fn update_text_preview(&self, doc_pos: crate::model::DocPoint, text: &str, font_desc: Option<&gtk::pango::FontDescription>) {
            let Some(pending_layer_index) = self.pending_paste.borrow().as_ref().map(|p| p.temp_layer_index) else {
                return;
            };
            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            let Some(state) = self.editor_state.borrow().clone() else {
                return;
            };
            let mut doc = document.borrow_mut();
            if pending_layer_index >= doc.layers.len() {
                return;
            }

            let (family, size, slant, weight) = describe_font(font_desc);
            {
                let layer = &mut doc.layers[pending_layer_index];
                let cr = cairo::Context::new(&layer.surface).expect("create cairo context");
                cr.set_operator(cairo::Operator::Clear);
                cr.paint().ok();

                cr.set_operator(cairo::Operator::Over);
                let (r, g, b, a) = state.primary_color().to_rgba_f64();
                cr.set_source_rgba(r, g, b, a);
                cr.select_font_face(&family, slant, weight);
                cr.set_font_size(size);

                let lines: Vec<&str> = text.split('\n').collect();
                let mut last_baseline_y = doc_pos.y + size * 1.2;
                let mut last_advance = 0.0;
                for (i, line) in lines.iter().enumerate() {
                    let baseline_y = doc_pos.y + size * 1.2 * (i as f64 + 1.0);
                    cr.move_to(doc_pos.x, baseline_y);
                    cr.show_text(line).ok();
                    last_baseline_y = baseline_y;
                    last_advance = cr.text_extents(line).map(|e| e.x_advance()).unwrap_or(0.0);
                }

                // Caret position: right after the last line's text, spanning
                // from the font's cap-height above the baseline down to the
                // baseline itself - ephemeral (`EditorState`, not the layer's
                // own pixels), see `text_cursor_active`'s docs.
                state.set_text_cursor_active(true);
                state.set_text_cursor_x(doc_pos.x + last_advance);
                state.set_text_cursor_top(last_baseline_y - size);
                state.set_text_cursor_bottom(last_baseline_y);
            }
            doc.mark_dirty();
            drop(doc);
            self.canvas_view.invalidate();
        }

        fn setup_tool_options(&self, editor_state: &EditorState) {
            self.brush_size_scale.set_value(editor_state.brush_size());
            self.brush_size_label
                .set_label(&format!("{}px", editor_state.brush_size().round() as i64));
            self.antialiasing_toggle.set_active(editor_state.antialiasing());

            {
                let state = editor_state.clone();
                let label = self.brush_size_label.clone();
                self.brush_size_scale.connect_value_changed(move |scale| {
                    let value = scale.value();
                    state.set_brush_size(value);
                    label.set_label(&format!("{}px", value.round() as i64));
                });
            }

            {
                let state = editor_state.clone();
                self.antialiasing_toggle.connect_toggled(move |toggle| {
                    state.set_antialiasing(toggle.is_active());
                });
            }

            self.magic_wand_threshold_scale.set_value(editor_state.magic_wand_threshold());
            self.magic_wand_threshold_label
                .set_label(&format!("{}", editor_state.magic_wand_threshold().round() as i64));

            {
                let state = editor_state.clone();
                let label = self.magic_wand_threshold_label.clone();
                self.magic_wand_threshold_scale.connect_value_changed(move |scale| {
                    let value = scale.value();
                    state.set_magic_wand_threshold(value);
                    label.set_label(&format!("{}", value.round() as i64));
                });
            }

            {
                let filter_names = ["nearest", "bilinear", "best"];
                let state = editor_state.clone();
                self.resize_filter_dropdown.connect_selected_notify(move |dropdown| {
                    let index = dropdown.selected() as usize;
                    if let Some(&name) = filter_names.get(index) {
                        state.set_resize_filter(name);
                    }
                });
            }

            self.text_font_button
                .set_font_desc(&gtk::pango::FontDescription::from_string("Sans 24"));
            {
                let weak = self.obj().downgrade();
                self.text_font_button.connect_font_desc_notify(move |_| {
                    let Some(window) = weak.upgrade() else { return };
                    // Changing the font mid-edit should re-render
                    // immediately in the new font; a no-op if nothing's
                    // currently being edited.
                    window.imp().refresh_text_preview();
                });
            }

            // Contextual: only the tools that actually use these options
            // show them, matching Paint.NET's tool-options bar swapping
            // content per active tool rather than showing everything always.
            {
                let brush_options = self.brush_options.clone();
                let wand_separator = self.magic_wand_separator.clone();
                let wand_options = self.magic_wand_options.clone();
                let move_separator = self.move_separator.clone();
                let move_options = self.move_options.clone();
                let text_separator = self.text_separator.clone();
                let text_options = self.text_options.clone();
                let update_visibility = move |state: &EditorState| {
                    let target = state.active_tool();
                    let is_brush = target == crate::tools::ToolKind::Paintbrush.action_target()
                        || target == crate::tools::ToolKind::Pencil.action_target()
                        || target == crate::tools::ToolKind::Eraser.action_target();
                    let is_wand = target == crate::tools::ToolKind::MagicWand.action_target();
                    let is_move = target == crate::tools::ToolKind::Move.action_target();
                    let is_text = target == crate::tools::ToolKind::Text.action_target();
                    brush_options.set_visible(is_brush);
                    wand_separator.set_visible(is_wand);
                    wand_options.set_visible(is_wand);
                    move_separator.set_visible(is_move);
                    move_options.set_visible(is_move);
                    text_separator.set_visible(is_text);
                    text_options.set_visible(is_text);
                };
                update_visibility(editor_state);
                let state = editor_state.clone();
                editor_state.connect_notify_local(Some("active-tool"), move |_, _| {
                    update_visibility(&state);
                });
            }
        }

        fn setup_tool_actions(&self) {
            let obj = self.obj();

            let action_active_tool = gio::ActionEntry::builder("active-tool")
                .parameter_type(Some(glib::VariantTy::STRING))
                .state(ToolKind::Paintbrush.action_target().to_variant())
                .activate(|window: &super::BrushWindow, action, parameter| {
                    let Some(target) = parameter.and_then(|p| p.get::<String>()) else {
                        return;
                    };
                    action.set_state(&target.to_variant());
                    window.imp().set_active_tool(&target);
                })
                .build();

            let action_swap_colors = gio::ActionEntry::builder("swap-colors")
                .activate(|window: &super::BrushWindow, _, _| {
                    if let Some(state) = window.imp().editor_state.borrow().as_ref() {
                        state.swap_colors();
                    }
                })
                .build();

            obj.add_action_entries([action_active_tool, action_swap_colors]);
        }

        /// Programmatically triggers `win.active-tool::move` through the
        /// same GAction a real toolbar click would (rather than calling
        /// `set_active_tool` directly), so the action's own state - and
        /// therefore the tools-palette toggle button - stays in sync.
        fn switch_to_move_tool(&self) {
            gtk::prelude::WidgetExt::activate_action(
                &self.obj().clone(),
                "win.active-tool",
                Some(&"move".to_variant()),
            )
            .ok();
        }

        fn set_active_tool(&self, target: &str) {
            let Some(kind) = ToolKind::from_action_target(target) else {
                return;
            };
            // Switching away from Move is "letting go" of a floating paste.
            if kind != ToolKind::Move {
                self.commit_pending_paste();
            }
            self.canvas_view.set_active_tool(kind);
            if let Some(state) = self.editor_state.borrow().as_ref() {
                state.set_active_tool(target.to_string());
            }
        }

        /// Built in code rather than Blueprint: each button is bound to the
        /// same stateful `win.active-tool` action with a different target
        /// value, which is what makes them behave as a mutually-exclusive
        /// group (GTK's standard action-bound-togglebutton convention).
        /// A single column of square icon buttons - matches Pinta's slim
        /// icon-only left-hand toolbox, now that the color panel has moved
        /// out to the bottom bar/side panel (see `build_color_areas`).
        fn build_tools_palette(&self, _editor_state: &EditorState) {
            const TOOL_BUTTON_SIZE: i32 = 32;
            const COLUMNS: u32 = 1;

            let grid = gtk::FlowBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .max_children_per_line(COLUMNS)
                .min_children_per_line(COLUMNS)
                .row_spacing(1)
                .column_spacing(1)
                .homogeneous(true)
                .halign(gtk::Align::Center)
                .build();

            for kind in ToolKind::ALL {
                // "flat": no visible button chrome until hovered/pressed -
                // just the icon, matching Pinta's slim toolbox.
                let button = gtk::ToggleButton::builder()
                    .icon_name(kind.icon_name())
                    .tooltip_text(kind.label())
                    .width_request(TOOL_BUTTON_SIZE)
                    .height_request(TOOL_BUTTON_SIZE)
                    .css_classes(["flat"])
                    .build();
                button.set_action_name(Some("win.active-tool"));
                button.set_action_target_value(Some(&kind.action_target().to_variant()));
                grid.insert(&button, -1);
            }
            self.tools_palette.append(&grid);
        }

        /// Pinta-style color layout: primary/secondary swatches, recent
        /// colors and the default palette sit in a bar along the bottom of
        /// the canvas (`color_bar`); clicking a swatch opens the custom
        /// color picker dialog on demand (`hud::show_color_picker`) rather
        /// than keeping a wheel permanently docked somewhere.
        fn build_color_areas(&self, editor_state: &EditorState) {
            let swatches_bar = crate::hud::build_color_swatches_bar(editor_state);
            self.color_bar.append(&swatches_bar);
        }

        fn undo(&self) {
            // "Undo" on a still-floating paste means "as if it never
            // happened" - cancel it outright rather than committing it
            // first and then undoing that (which would leave a confusing
            // extra history step and momentarily merge pixels that should
            // never have touched the base layer).
            if self.pending_paste.borrow().is_some() {
                // `cancel_pending_paste` also clears `pending_text`, so a
                // text edit cancelled via Undo doesn't leave a stale buffer
                // for the next click to accidentally resume.
                self.cancel_pending_paste();
                return;
            }
            if let Some(document) = self.document.borrow().as_ref() {
                document.borrow_mut().undo();
            }
            self.canvas_view.invalidate();
            self.refresh_history_panel();
        }

        fn redo(&self) {
            if let Some(document) = self.document.borrow().as_ref() {
                document.borrow_mut().redo();
            }
            self.canvas_view.invalidate();
            self.refresh_history_panel();
        }

        fn setup_document_actions(&self) {
            let obj = self.obj();

            let action_new = gio::ActionEntry::builder("new-document")
                .activate(|window: &super::BrushWindow, _, _| window.imp().new_document())
                .build();
            let action_open = gio::ActionEntry::builder("open")
                .activate(|window: &super::BrushWindow, _, _| window.imp().open_document())
                .build();
            let action_save = gio::ActionEntry::builder("save")
                .activate(|window: &super::BrushWindow, _, _| window.imp().save_document(false))
                .build();
            let action_save_as = gio::ActionEntry::builder("save-as")
                .activate(|window: &super::BrushWindow, _, _| window.imp().save_document(true))
                .build();
            let action_export = gio::ActionEntry::builder("export")
                .activate(|window: &super::BrushWindow, _, _| window.imp().show_export_dialog())
                .build();

            obj.add_action_entries([action_new, action_open, action_save, action_save_as, action_export]);
        }

        /// Opens a brand new window for the new document, rather than
        /// replacing this window's document in place, so multiple documents
        /// can be open (and worked on) at once.
        fn new_document(&self) {
            let Some(app) = self.obj().application() else {
                return;
            };
            let window = super::BrushWindow::new(&app);
            window.present();
        }

        fn brush_file_filter(&self) -> gtk::FileFilter {
            let filter = gtk::FileFilter::new();
            filter.add_suffix("brush");
            filter.set_name(Some(&gettext("Brush Project")));
            filter
        }

        /// For *importing* a flattened image as a new document's single
        /// background layer - not the round-trip project format (that's
        /// `brush_file_filter`/`io::native`). Anything `gdk_pixbuf` can
        /// decode works, not just PNG.
        fn image_file_filter(&self) -> gtk::FileFilter {
            let filter = gtk::FileFilter::new();
            for pattern in ["*.png", "*.jpg", "*.jpeg", "*.bmp", "*.tiff", "*.gif", "*.webp"] {
                filter.add_pattern(pattern);
            }
            filter.set_name(Some(&gettext("Images")));
            filter
        }

        /// Opens the chosen file into a brand new window, rather than
        /// replacing this window's document in place, so multiple
        /// documents can be open (and worked on) at once. Accepts either a
        /// `.brush` project (full layer fidelity) or a plain image
        /// (imported as a single flattened background layer).
        fn open_document(&self) {
            let dialog = gtk::FileDialog::builder().title(gettext("Open")).build();

            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&self.brush_file_filter());
            filters.append(&self.image_file_filter());
            dialog.set_filters(Some(&filters));

            let window = self.obj().clone();
            let Some(app) = window.application() else {
                return;
            };
            dialog.open(Some(&window), gio::Cancellable::NONE, move |result| {
                let Ok(file) = result else { return };
                let Some(path) = file.path() else { return };
                let new_window = super::BrushWindow::new(&app);
                new_window.present();
                new_window.imp().load_document_from_path(&path);
            });
        }

        fn load_document_from_path(&self, path: &Path) {
            let is_native = path
                .extension()
                .map(|ext| ext.eq_ignore_ascii_case("brush"))
                .unwrap_or(false);
            let result = if is_native {
                crate::io::native::load(path)
            } else {
                load_flattened_image(path)
            };
            let document = match result {
                Ok(document) => document,
                Err(e) => {
                    self.show_toast(&format!("{}: {}", gettext("Couldn't open file"), e));
                    return;
                }
            };
            let document = Rc::new(RefCell::new(document));

            self.canvas_view.set_document(document.clone());
            self.document.replace(Some(document));
            self.canvas_view.invalidate();
            self.refresh_history_panel();
            self.refresh_layers_panel();
        }

        /// Saves the full project (every layer, losslessly) to the native
        /// `.brush` format - see `io::native`'s docs. For a flattened
        /// raster/SVG copy to share elsewhere, see `show_export_dialog`.
        fn save_document(&self, force_dialog: bool) {
            let existing_path = self
                .document
                .borrow()
                .as_ref()
                .and_then(|document| document.borrow().file_path.clone());

            if !force_dialog {
                if let Some(path) = existing_path {
                    self.write_native(&path);
                    return;
                }
            }

            let dialog = gtk::FileDialog::builder()
                .title(gettext("Save Project"))
                .initial_name("untitled.brush")
                .build();

            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&self.brush_file_filter());
            dialog.set_filters(Some(&filters));

            let window = self.obj().clone();
            let callback_window = window.clone();
            dialog.save(Some(&window), gio::Cancellable::NONE, move |result| {
                let imp = callback_window.imp();
                let Ok(file) = result else {
                    // Cancelling Save-As from the unsaved-changes prompt
                    // must not leave `pending_close` stuck set - that would
                    // silently destroy the window on some unrelated future
                    // successful save.
                    imp.pending_close.set(false);
                    return;
                };
                let Some(path) = file.path() else {
                    imp.pending_close.set(false);
                    return;
                };
                imp.write_native(&path);
            });
        }

        fn write_native(&self, path: &Path) {
            let Some(document) = self.document.borrow().clone() else {
                self.pending_close.set(false);
                return;
            };
            let mut doc = document.borrow_mut();
            let result = crate::io::native::save(&doc, path);
            if result.is_ok() {
                doc.file_path = Some(path.to_path_buf());
                doc.modified = false;
            }
            drop(doc);

            match &result {
                Ok(()) => self.show_toast(&gettext("Project saved")),
                Err(e) => self.show_toast(&format!("{}: {}", gettext("Couldn't save"), e)),
            }
            self.after_save_attempt();
        }

        /// Builds and shows the export dialog: format (PNG/JPEG/BMP/TIFF/
        /// SVG), scale percentage, and (JPEG only) a quality slider - see
        /// `io::export`'s docs. Confirming opens a save-file dialog for the
        /// destination path, then actually exports.
        fn show_export_dialog(&self) {
            let dialog = adw::Dialog::builder()
                .title(gettext("Export Image"))
                .content_width(380)
                .build();

            let toolbar_view = adw::ToolbarView::new();
            toolbar_view.add_top_bar(&adw::HeaderBar::new());

            let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
            content.set_margin_top(6);
            content.set_margin_bottom(18);
            content.set_margin_start(18);
            content.set_margin_end(18);

            let format_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            format_row.append(
                &gtk::Label::builder()
                    .label(gettext("Format"))
                    .halign(gtk::Align::Start)
                    .hexpand(true)
                    .build(),
            );
            let format_labels: Vec<&str> = crate::io::export::ExportFormat::ALL.iter().map(|f| f.label()).collect();
            let format_dropdown = gtk::DropDown::from_strings(&format_labels);
            format_row.append(&format_dropdown);
            content.append(&format_row);

            let scale_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            scale_row.append(
                &gtk::Label::builder()
                    .label(gettext("Scale"))
                    .halign(gtk::Align::Start)
                    .hexpand(true)
                    .build(),
            );
            let scale_adjustment = gtk::Adjustment::new(100.0, 1.0, 400.0, 1.0, 10.0, 0.0);
            let scale_spin = gtk::SpinButton::new(Some(&scale_adjustment), 1.0, 0);
            scale_spin.set_width_chars(5);
            scale_row.append(&scale_spin);
            scale_row.append(&gtk::Label::new(Some("%")));
            content.append(&scale_row);

            let quality_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            quality_row.set_visible(false);
            quality_row.append(
                &gtk::Label::builder()
                    .label(gettext("Quality"))
                    .halign(gtk::Align::Start)
                    .hexpand(true)
                    .build(),
            );
            let quality_adjustment = gtk::Adjustment::new(90.0, 1.0, 100.0, 1.0, 5.0, 0.0);
            let quality_scale = gtk::Scale::new(gtk::Orientation::Horizontal, Some(&quality_adjustment));
            quality_scale.set_width_request(140);
            quality_scale.set_round_digits(0);
            let quality_label = gtk::Label::new(Some("90"));
            quality_label.set_width_chars(4);
            quality_row.append(&quality_scale);
            quality_row.append(&quality_label);
            content.append(&quality_row);

            {
                let quality_row = quality_row.clone();
                format_dropdown.connect_selected_notify(move |dropdown| {
                    let index = dropdown.selected() as usize;
                    let supports_quality = crate::io::export::ExportFormat::ALL
                        .get(index)
                        .map(|f| f.supports_quality())
                        .unwrap_or(false);
                    quality_row.set_visible(supports_quality);
                });
            }
            {
                let quality_label = quality_label.clone();
                quality_scale.connect_value_changed(move |scale| {
                    quality_label.set_label(&format!("{}", scale.value().round() as i64));
                });
            }

            let export_button = gtk::Button::builder()
                .label(gettext("Export…"))
                .css_classes(["suggested-action"])
                .halign(gtk::Align::End)
                .build();
            content.append(&export_button);

            toolbar_view.set_content(Some(&content));
            dialog.set_child(Some(&toolbar_view));

            {
                let weak = self.obj().downgrade();
                let dialog_weak = dialog.downgrade();
                export_button.connect_clicked(move |_| {
                    let Some(window) = weak.upgrade() else { return };
                    let Some(dialog) = dialog_weak.upgrade() else { return };
                    let index = format_dropdown.selected() as usize;
                    let Some(&format) = crate::io::export::ExportFormat::ALL.get(index) else {
                        return;
                    };
                    let scale_percent = scale_spin.value();
                    let jpeg_quality = quality_adjustment.value().round() as u32;
                    dialog.close();
                    window.imp().run_export_file_dialog(format, scale_percent, jpeg_quality);
                });
            }

            dialog.present(Some(&self.obj().clone()));
        }

        fn run_export_file_dialog(&self, format: crate::io::export::ExportFormat, scale_percent: f64, jpeg_quality: u32) {
            let dialog = gtk::FileDialog::builder()
                .title(gettext("Export Image"))
                .initial_name(format!("untitled.{}", format.extension()))
                .build();

            let filter = gtk::FileFilter::new();
            filter.add_suffix(format.extension());
            filter.set_name(Some(format.label()));
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            dialog.set_filters(Some(&filters));

            let window = self.obj().clone();
            let callback_window = window.clone();
            dialog.save(Some(&window), gio::Cancellable::NONE, move |result| {
                let Ok(file) = result else { return };
                let Some(path) = file.path() else { return };
                callback_window.imp().do_export(&path, format, scale_percent, jpeg_quality);
            });
        }

        fn do_export(&self, path: &Path, format: crate::io::export::ExportFormat, scale_percent: f64, jpeg_quality: u32) {
            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            let mut doc = document.borrow_mut();
            let result = crate::io::export::export(doc.composited_surface(), path, format, scale_percent, jpeg_quality);
            drop(doc);

            match result {
                Ok(()) => self.show_toast(&gettext("Exported")),
                Err(e) => self.show_toast(&format!("{}: {}", gettext("Export failed"), e)),
            }
        }
    }
}

glib::wrapper! {
    pub struct BrushWindow(ObjectSubclass<imp::BrushWindow>)
        @extends gtk::Widget, gtk::Window, gtk::ApplicationWindow, adw::ApplicationWindow,
        @implements gio::ActionGroup, gio::ActionMap, gtk::Accessible, gtk::Buildable,
            gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager;
}

impl BrushWindow {
    pub fn new<P: IsA<gtk::Application>>(application: &P) -> Self {
        glib::Object::builder()
            .property("application", application)
            .build()
    }
}
