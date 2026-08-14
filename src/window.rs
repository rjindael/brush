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

use std::cell::{OnceCell, RefCell};
use std::path::Path;
use std::rc::Rc;

use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::prelude::*;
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

fn layer_thumbnail_texture(layer: &Layer, size: i32) -> gdk::Texture {
    let thumb = cairo::ImageSurface::create(cairo::Format::ARgb32, size, size).expect("create thumbnail surface");
    let cr = cairo::Context::new(&thumb).expect("create cairo context");

    const TILE: f64 = 6.0;
    let tiles = (size as f64 / TILE).ceil() as i32 + 1;
    for row in 0..tiles {
        for col in 0..tiles {
            if (row + col) % 2 == 0 {
                cr.set_source_rgb(0.85, 0.85, 0.85);
            } else {
                cr.set_source_rgb(0.65, 0.65, 0.65);
            }
            cr.rectangle(col as f64 * TILE, row as f64 * TILE, TILE, TILE);
            cr.fill().ok();
        }
    }

    let (lw, lh) = (layer.width().max(1) as f64, layer.height().max(1) as f64);
    let scale = (size as f64 / lw).min(size as f64 / lh);
    cr.save().ok();
    cr.translate((size as f64 - lw * scale) / 2.0, (size as f64 - lh * scale) / 2.0);
    cr.scale(scale, scale);
    let pattern = cairo::SurfacePattern::create(&layer.surface);
    pattern.set_filter(cairo::Filter::Good);
    if cr.set_source(&pattern).is_ok() {
        cr.rectangle(0.0, 0.0, lw, lh);
        cr.fill().ok();
    }
    cr.restore().ok();

    crate::tools::to_texture(&thumb)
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

        pub document: RefCell<Option<Rc<RefCell<Document>>>>,
        pub editor_state: RefCell<Option<EditorState>>,
        pub settings: OnceCell<gio::Settings>,
        /// App-internal cut/copy/paste clipboard - see `ClipboardImage`'s
        /// docs for why this isn't the OS clipboard (yet).
        pub clipboard: RefCell<Option<ClipboardImage>>,
        /// A paste still floating on its own temporary layer, not yet
        /// merged down - see `paste_surface_at`'s docs.
        pub pending_paste: RefCell<Option<PendingPaste>>,
    }

    pub struct PendingPaste {
        pub base_layer_index: usize,
        pub temp_layer_index: usize,
        pub base_before: cairo::ImageSurface,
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

                    if this.pending_paste.borrow().is_some() {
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
            self.refresh_history_panel();
            self.refresh_layers_panel();
        }
    }

    impl WidgetImpl for BrushWindow {}

    impl WindowImpl for BrushWindow {
        fn close_request(&self) -> glib::Propagation {
            if let Some(settings) = self.settings.get() {
                let obj = self.obj();
                let (width, height) = obj.default_size();
                let _ = settings.set_int("window-width", width);
                let _ = settings.set_int("window-height", height);
                let _ = settings.set_boolean("is-maximized", obj.is_maximized());
            }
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

                let thumbnail = gtk::Picture::for_paintable(&layer_thumbnail_texture(layer, THUMBNAIL_SIZE));
                thumbnail.set_content_fit(gtk::ContentFit::Contain);
                thumbnail.set_size_request(THUMBNAIL_SIZE, THUMBNAIL_SIZE);
                thumbnail.set_can_shrink(true);
                row.append(&thumbnail);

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

            let command = LayerSnapshotCommand::new(pending.base_layer_index, pending.base_before, after, "Paste")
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

        /// A single always-visible options row for now (brush size +
        /// anti-aliasing) rather than the full per-tool-swappable Stack the
        /// architecture plan sketches for the tool-options bar - the right
        /// shape to grow into once more tools have genuinely distinct
        /// options worth swapping between.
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

            // Contextual: only the tools that actually use these options
            // show them, matching Paint.NET's tool-options bar swapping
            // content per active tool rather than showing everything always.
            {
                let wand_separator = self.magic_wand_separator.clone();
                let wand_options = self.magic_wand_options.clone();
                let move_separator = self.move_separator.clone();
                let move_options = self.move_options.clone();
                let update_visibility = move |state: &EditorState| {
                    let is_wand = state.active_tool() == crate::tools::ToolKind::MagicWand.action_target();
                    let is_move = state.active_tool() == crate::tools::ToolKind::Move.action_target();
                    wand_separator.set_visible(is_wand);
                    wand_options.set_visible(is_wand);
                    move_separator.set_visible(is_move);
                    move_options.set_visible(is_move);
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

        /// Flat-PNG placeholder persistence: lossy for multi-layer documents,
        /// but keeps the app testable/usable ahead of Phase 4's real
        /// multi-layer native format.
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

            obj.add_action_entries([action_new, action_open, action_save, action_save_as]);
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

        fn png_file_filter(&self) -> gtk::FileFilter {
            let filter = gtk::FileFilter::new();
            filter.add_mime_type("image/png");
            filter.add_suffix("png");
            filter.set_name(Some(&gettext("PNG images")));
            filter
        }

        /// Opens the chosen file into a brand new window, rather than
        /// replacing this window's document in place, so multiple
        /// documents can be open (and worked on) at once.
        fn open_document(&self) {
            let dialog = gtk::FileDialog::builder()
                .title(gettext("Open Image"))
                .build();

            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&self.png_file_filter());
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
                new_window.imp().load_document_from_png(&path);
            });
        }

        fn load_document_from_png(&self, path: &Path) {
            let Ok(mut file) = std::fs::File::open(path) else {
                return;
            };
            let Ok(surface) = cairo::ImageSurface::create_from_png(&mut file) else {
                return;
            };
            let width = surface.width();
            let height = surface.height();
            let layer = Layer::from_surface(gettext("Background"), surface);

            let mut document = Document::from_layers(width, height, vec![layer]);
            document.file_path = Some(path.to_path_buf());
            let document = Rc::new(RefCell::new(document));

            self.canvas_view.set_document(document.clone());
            self.document.replace(Some(document));
            self.canvas_view.invalidate();
            self.refresh_history_panel();
            self.refresh_layers_panel();
        }

        fn save_document(&self, force_dialog: bool) {
            let existing_path = self
                .document
                .borrow()
                .as_ref()
                .and_then(|document| document.borrow().file_path.clone());

            if !force_dialog {
                if let Some(path) = existing_path {
                    self.write_document_to_png(&path);
                    return;
                }
            }

            let dialog = gtk::FileDialog::builder()
                .title(gettext("Save Image"))
                .initial_name("untitled.png")
                .build();

            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&self.png_file_filter());
            dialog.set_filters(Some(&filters));

            let window = self.obj().clone();
            let callback_window = window.clone();
            dialog.save(Some(&window), gio::Cancellable::NONE, move |result| {
                let Ok(file) = result else { return };
                let Some(path) = file.path() else { return };
                callback_window.imp().write_document_to_png(&path);
            });
        }

        fn write_document_to_png(&self, path: &Path) {
            let Some(document) = self.document.borrow().clone() else {
                return;
            };
            let mut document = document.borrow_mut();

            let Ok(mut file) = std::fs::File::create(path) else {
                return;
            };
            if document.composited_surface().write_to_png(&mut file).is_ok() {
                document.file_path = Some(path.to_path_buf());
                document.modified = false;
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
