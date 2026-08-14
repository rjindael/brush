// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::graphene;

use crate::editor_state::EditorState;
use crate::model::{nice_step, Zoom};

const TARGET_LABEL_SPACING_PX: f64 = 60.0;
const TICK_LENGTH_PX: f64 = 6.0;

mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::BrushRulerView)]
    pub struct BrushRulerView {
        /// Horizontal (top, measures X) if false; vertical (left, measures
        /// Y) if true. Settable from Blueprint (`vertical: true;`).
        #[property(get, set)]
        pub vertical: Cell<bool>,

        pub adjustment: RefCell<Option<gtk::Adjustment>>,
        pub state: RefCell<Option<EditorState>>,
    }

    impl Default for BrushRulerView {
        fn default() -> Self {
            BrushRulerView {
                vertical: Cell::new(false),
                adjustment: RefCell::new(None),
                state: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for BrushRulerView {
        const NAME: &'static str = "BrushRulerView";
        type Type = super::BrushRulerView;
        type ParentType = gtk::Widget;
    }

    #[glib::derived_properties]
    impl ObjectImpl for BrushRulerView {
        fn constructed(&self) {
            self.parent_constructed();
            let weak = self.obj().downgrade();
            adw::StyleManager::default().connect_dark_notify(move |_| {
                if let Some(obj) = weak.upgrade() {
                    obj.queue_draw();
                }
            });
        }
    }

    impl WidgetImpl for BrushRulerView {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let width = obj.width();
            let height = obj.height();
            if width <= 0 || height <= 0 {
                return;
            }

            let bounds = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
            let cr = snapshot.append_cairo(&bounds);

            // Follow the Adwaita light/dark scheme instead of a hardcoded
            // near-black background - previously the ruler was always dark,
            // which read as a jarring dark stripe against a light theme.
            let dark = adw::StyleManager::default().is_dark();
            let (bg, fg) = if dark {
                ((0.14, 0.14, 0.14), (0.65, 0.65, 0.65))
            } else {
                ((0.93, 0.93, 0.93), (0.40, 0.40, 0.40))
            };

            cr.set_source_rgb(bg.0, bg.1, bg.2);
            cr.paint().ok();

            let zoom = self.zoom().factor();
            let scroll = self.adjustment.borrow().as_ref().map(|a| a.value()).unwrap_or(0.0);
            let vertical = self.vertical.get();

            let extent_px = if vertical { height } else { width } as f64;
            let step = nice_step(TARGET_LABEL_SPACING_PX, zoom);

            let visible_start = scroll;
            let visible_end = scroll + extent_px / zoom;

            cr.set_source_rgb(fg.0, fg.1, fg.2);
            cr.set_line_width(1.0);
            cr.select_font_face(
                "sans-serif",
                cairo::FontSlant::Normal,
                cairo::FontWeight::Normal,
            );
            cr.set_font_size(10.0);

            let start_i = (visible_start / step).floor() as i64;
            let end_i = (visible_end / step).ceil() as i64;
            for i in start_i..=end_i {
                let doc_pos = i as f64 * step;
                if doc_pos < 0.0 {
                    continue;
                }
                let screen_pos = (doc_pos - scroll) * zoom;
                let label = format!("{}", doc_pos.round() as i64);

                if vertical {
                    cr.move_to(width as f64 - TICK_LENGTH_PX, screen_pos);
                    cr.line_to(width as f64, screen_pos);
                    cr.stroke().ok();
                    cr.move_to(2.0, (screen_pos + 10.0).min(height as f64 - 2.0));
                    cr.show_text(&label).ok();
                } else {
                    cr.move_to(screen_pos, height as f64 - TICK_LENGTH_PX);
                    cr.line_to(screen_pos, height as f64);
                    cr.stroke().ok();
                    cr.move_to((screen_pos + 2.0).min(width as f64 - 20.0), height as f64 - TICK_LENGTH_PX - 2.0);
                    cr.show_text(&label).ok();
                }
            }
        }
    }

    impl BrushRulerView {
        fn zoom(&self) -> Zoom {
            self.state
                .borrow()
                .as_ref()
                .map(|s| Zoom::new(s.zoom()))
                .unwrap_or_default()
        }
    }
}

glib::wrapper! {
    pub struct BrushRulerView(ObjectSubclass<imp::BrushRulerView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl BrushRulerView {
    pub fn new() -> Self {
        glib::Object::builder().build()
    }

    /// Shares the same `Adjustment` the canvas's `ScrolledWindow` uses, so
    /// the ruler's scroll position can never drift from the canvas's.
    pub fn set_adjustment(&self, adjustment: gtk::Adjustment) {
        let weak = self.downgrade();
        adjustment.connect_value_changed(move |_| {
            if let Some(obj) = weak.upgrade() {
                obj.queue_draw();
            }
        });
        self.imp().adjustment.replace(Some(adjustment));
        self.queue_draw();
    }

    pub fn set_editor_state(&self, state: EditorState) {
        let weak = self.downgrade();
        state.connect_notify_local(Some("zoom"), move |_, _| {
            if let Some(obj) = weak.upgrade() {
                obj.queue_draw();
            }
        });
        self.imp().state.replace(Some(state));
        self.queue_draw();
    }
}

impl Default for BrushRulerView {
    fn default() -> Self {
        Self::new()
    }
}
