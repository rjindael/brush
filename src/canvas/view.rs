// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, graphene};

use crate::editor_state::EditorState;
use crate::model::{viewport_to_doc, Document, Zoom};
use crate::tools::{Tool, ToolKind};

const CHECKER_TILE: f64 = 16.0;
const ZOOM_STEP: f64 = 1.1;

mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::BrushCanvasView)]
    pub struct BrushCanvasView {
        pub document: RefCell<Option<Rc<RefCell<Document>>>>,
        pub state: RefCell<Option<EditorState>>,
        pub active_tool: RefCell<Box<dyn Tool>>,
        /// Last known pointer position in widget-local coordinates, cached
        /// from the motion controller since `EventControllerScroll` doesn't
        /// report a position - needed to anchor Ctrl+wheel zoom at the cursor.
        pub last_pointer: Cell<(f64, f64)>,
        /// Advanced on a timer to animate the marching-ants selection
        /// outline's dash offset.
        pub dash_phase: Cell<f64>,
        /// Toggled on the same timer as `dash_phase` (at a slower rate) to
        /// blink the Text tool's insertion caret; see `EditorState::text_cursor_active`.
        pub text_cursor_blink: Cell<bool>,
        /// Fired after every tool-driven document edit (paint stroke,
        /// selection change, move/resize) - lets `BrushWindow` keep the
        /// history panel in sync without the canvas needing to know
        /// anything about that panel. A plain callback rather than a
        /// GObject signal since there's exactly one listener.
        pub on_document_edited: RefCell<Option<Box<dyn Fn()>>>,
        /// Fired after a rectangle/lasso selection drag finishes with a
        /// non-empty result, so `BrushWindow` can auto-switch to the Move
        /// tool - matches Paint.NET's flow of select-then-immediately-drag.
        pub on_selection_ready: RefCell<Option<Box<dyn Fn()>>>,
        /// Fired on a Text-tool click - `TextTool` itself is a no-op (it
        /// has no way to drive a text edit on its own), so `BrushWindow`
        /// begins an on-canvas text edit in response, anchored at the
        /// clicked document position.
        pub on_text_requested: RefCell<Option<Box<dyn Fn(crate::model::DocPoint)>>>,

        #[property(override_interface = gtk::Scrollable, get, set, nullable)]
        pub hadjustment: RefCell<Option<gtk::Adjustment>>,
        #[property(override_interface = gtk::Scrollable, get, set, nullable)]
        pub vadjustment: RefCell<Option<gtk::Adjustment>>,
        #[property(override_interface = gtk::Scrollable, get, set, default = gtk::ScrollablePolicy::Minimum)]
        pub hscroll_policy: Cell<gtk::ScrollablePolicy>,
        #[property(override_interface = gtk::Scrollable, get, set, default = gtk::ScrollablePolicy::Minimum)]
        pub vscroll_policy: Cell<gtk::ScrollablePolicy>,
    }

    impl Default for BrushCanvasView {
        fn default() -> Self {
            BrushCanvasView {
                document: RefCell::new(None),
                state: RefCell::new(None),
                active_tool: RefCell::new(ToolKind::Paintbrush.build()),
                last_pointer: Cell::new((0.0, 0.0)),
                dash_phase: Cell::new(0.0),
                text_cursor_blink: Cell::new(true),
                on_document_edited: RefCell::new(None),
                on_selection_ready: RefCell::new(None),
                on_text_requested: RefCell::new(None),
                hadjustment: RefCell::new(None),
                vadjustment: RefCell::new(None),
                hscroll_policy: Cell::new(gtk::ScrollablePolicy::Minimum),
                vscroll_policy: Cell::new(gtk::ScrollablePolicy::Minimum),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for BrushCanvasView {
        const NAME: &'static str = "BrushCanvasView";
        type Type = super::BrushCanvasView;
        type ParentType = gtk::Widget;
        type Interfaces = (gtk::Scrollable,);
    }

    #[glib::derived_properties]
    impl ObjectImpl for BrushCanvasView {
        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            // Needed so `grab_focus()` (called when a Text-tool edit
            // begins) actually routes subsequent key events to this
            // widget's own `EventControllerKey`, added by `BrushWindow`.
            obj.set_focusable(true);

            obj.connect_notify_local(Some("hadjustment"), |obj, _| {
                obj.imp().connect_adjustment(obj.imp().hadjustment.borrow().clone());
            });
            obj.connect_notify_local(Some("vadjustment"), |obj, _| {
                obj.imp().connect_adjustment(obj.imp().vadjustment.borrow().clone());
            });

            // Matches the default active tool (`ToolKind::Paintbrush`, see
            // `active_tool`'s `Default` impl) - subsequent tool switches go
            // through `set_active_tool`, which keeps this in sync.
            obj.set_cursor_from_name(Some(ToolKind::Paintbrush.cursor_name()));

            self.setup_controllers();

            // Drives the marching-ants dash animation and the Text tool's
            // caret blink. Coarse interval (~8fps) and cheap "is there
            // anything to animate" checks keep this essentially free when
            // there's no selection/text edit, without needing to start/stop
            // the timer as those come and go.
            let weak = obj.downgrade();
            let blink_tick = Cell::new(0u32);
            glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
                let Some(obj) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let this = obj.imp();
                let has_selection = this
                    .document
                    .borrow()
                    .as_ref()
                    .map(|doc| doc.borrow().selection.is_some())
                    .unwrap_or(false);
                if has_selection {
                    this.dash_phase.set(this.dash_phase.get() + 1.0);
                }

                let text_active = this.state.borrow().as_ref().map(|s| s.text_cursor_active()).unwrap_or(false);
                let mut redraw = has_selection;
                if text_active {
                    // ~480ms per half-cycle, a conventional caret blink rate.
                    let tick = blink_tick.get() + 1;
                    blink_tick.set(tick);
                    if tick % 4 == 0 {
                        this.text_cursor_blink.set(!this.text_cursor_blink.get());
                        redraw = true;
                    }
                } else {
                    blink_tick.set(0);
                    this.text_cursor_blink.set(true);
                }

                if redraw {
                    obj.queue_draw();
                }
                glib::ControlFlow::Continue
            });
        }
    }

    impl WidgetImpl for BrushCanvasView {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let Some(doc) = self.document.borrow().clone() else {
                return (0, 0, -1, -1);
            };
            let doc = doc.borrow();
            let zoom = self.zoom();

            let natural = match orientation {
                gtk::Orientation::Horizontal => (doc.width as f64 * zoom.factor()).round() as i32,
                _ => (doc.height as f64 * zoom.factor()).round() as i32,
            };
            (0, natural.max(0), -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            self.update_adjustments(None);
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let width = obj.width();
            let height = obj.height();
            if width <= 0 || height <= 0 {
                return;
            }

            let Some(doc) = self.document.borrow().clone() else {
                return;
            };

            let bounds = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
            let cr = snapshot.append_cairo(&bounds);
            let zoom = self.zoom();
            let (scroll_x, scroll_y) = self.scroll_offset();

            let mut doc = doc.borrow_mut();
            let (doc_width, doc_height) = (doc.width, doc.height);

            cr.save().ok();
            cr.scale(zoom.factor(), zoom.factor());
            cr.translate(-scroll_x, -scroll_y);

            self.paint_checkerboard(&cr, doc_width, doc_height);

            let surface = doc.composited_surface();
            let pattern = cairo::SurfacePattern::create(surface);
            // Pad (rather than the default None, which fades to transparent)
            // stops the edge pixels bleeding into transparency under
            // filtering - that's the source of the blurry/glowy edge halo at
            // non-integer zoom. Nearest-neighbor at >=100% zoom keeps pixels
            // crisp (standard for a pixel editor); Good (bilinear) softens
            // downsampling artifacts when zoomed out below 100%.
            pattern.set_extend(cairo::Extend::Pad);
            pattern.set_filter(if zoom.factor() >= 1.0 {
                cairo::Filter::Nearest
            } else {
                cairo::Filter::Good
            });
            if cr.set_source(&pattern).is_ok() {
                cr.rectangle(0.0, 0.0, doc_width as f64, doc_height as f64);
                cr.fill().ok();
            }

            if self.show_grid() {
                self.paint_grid(&cr, doc_width, doc_height, zoom.factor());
            }

            // While the Move tool has a live drag in progress, the real
            // selection mask/outline is intentionally stale (see
            // `tools::move_tool`'s docs) - draw a simple dashed rectangle
            // tracking the drag instead of the real (not-yet-updated)
            // tint/contours/handles below, so the outline visibly follows
            // the pointer rather than staying put until release.
            let move_preview = self.state.borrow().as_ref().and_then(|s| {
                s.move_preview_active().then(|| {
                    (
                        (s.move_preview_x(), s.move_preview_y(), s.move_preview_w(), s.move_preview_h()),
                        s.move_preview_rotation(),
                    )
                })
            });

            if let Some((rect, rotation)) = move_preview {
                self.paint_dashed_rect(&cr, rect, rotation, zoom.factor());
            } else if let Some(selection) = doc.selection.as_ref() {
                // Selection overlay: a translucent tint over selected
                // pixels, via the alpha mask directly - correct for any
                // selection shape (rect/lasso/wand) without needing contour
                // tracing - plus an animated dashed "marching ants" outline
                // traced from the mask's exact pixel boundary
                // (`Selection::contours`).
                let mask = selection.mask_surface();
                cr.save().ok();
                cr.set_operator(cairo::Operator::Over);
                cr.set_source_rgba(0.2, 0.5, 1.0, 0.35);
                cr.mask_surface(&mask, 0.0, 0.0).ok();
                cr.restore().ok();

                let contours = selection.contours();
                if !contours.is_empty() {
                    cr.save().ok();
                    let zoom_factor = zoom.factor().max(0.01);
                    let dash_len = 4.0 / zoom_factor;
                    let phase = self.dash_phase.get() * dash_len;
                    cr.set_line_width((1.0 / zoom_factor).max(0.5));

                    // Two alternating-color passes at opposite dash phase
                    // (classic black/white marching ants) so the outline
                    // stays visible against both light and dark content.
                    for (offset, rgb) in [(phase, (0.0, 0.0, 0.0)), (phase + dash_len, (1.0, 1.0, 1.0))] {
                        cr.set_dash(&[dash_len, dash_len], offset);
                        cr.set_source_rgb(rgb.0, rgb.1, rgb.2);
                        for contour in &contours {
                            if let Some(&(x0, y0)) = contour.first() {
                                cr.move_to(x0, y0);
                                for &(x, y) in &contour[1..] {
                                    cr.line_to(x, y);
                                }
                                cr.close_path();
                            }
                        }
                        cr.stroke().ok();
                    }
                    cr.restore().ok();
                }

                // Resize handles: only drawn while the Move tool is active
                // (and idle, not mid-drag - see `move_preview` above), so
                // they don't clutter other tools' view of the selection.
                if self
                    .state
                    .borrow()
                    .as_ref()
                    .map(|s| s.active_tool() == ToolKind::Move.action_target())
                    .unwrap_or(false)
                {
                    if let Some((bx, by, bw, bh)) = selection.bounds() {
                        self.paint_handles(&cr, (bx as f64, by as f64, bw as f64, bh as f64), zoom.factor());
                    }
                }
            }

            // Brush-size preview: a circle outline at the cursor's document
            // position, in place of a system cursor (see
            // `ToolKind::cursor_name`) - matches Paint.NET's own brush
            // cursor. `Operator::Difference` inverts whatever's underneath
            // rather than using a fixed color, so it stays visible against
            // any background.
            if let Some(state) = self.state.borrow().as_ref() {
                let tool = ToolKind::from_action_target(&state.active_tool());
                let is_brush_tool = matches!(tool, Some(ToolKind::Paintbrush) | Some(ToolKind::Pencil) | Some(ToolKind::Eraser));
                if is_brush_tool && state.cursor_visible() {
                    let radius = (state.brush_size() / 2.0).max(0.5);
                    cr.save().ok();
                    cr.set_operator(cairo::Operator::Difference);
                    cr.set_source_rgb(1.0, 1.0, 1.0);
                    cr.set_line_width((1.0 / zoom.factor()).max(0.5));
                    cr.arc(state.cursor_x(), state.cursor_y(), radius, 0.0, std::f64::consts::TAU);
                    cr.stroke().ok();
                    cr.restore().ok();
                }
            }

            // Text tool's insertion caret: a blinking vertical bar right
            // after the last typed character, purely a render overlay (see
            // `EditorState::text_cursor_active`'s docs for why this isn't
            // baked into the floating text layer's own pixels).
            if let Some(state) = self.state.borrow().as_ref() {
                if state.text_cursor_active() && self.text_cursor_blink.get() {
                    cr.save().ok();
                    cr.set_operator(cairo::Operator::Difference);
                    cr.set_source_rgb(1.0, 1.0, 1.0);
                    cr.set_line_width((1.5 / zoom.factor()).max(0.5));
                    cr.move_to(state.text_cursor_x(), state.text_cursor_top());
                    cr.line_to(state.text_cursor_x(), state.text_cursor_bottom());
                    cr.stroke().ok();
                    cr.restore().ok();
                }
            }

            cr.restore().ok();
        }
    }

    impl ScrollableImpl for BrushCanvasView {}

    impl BrushCanvasView {
        fn zoom(&self) -> Zoom {
            self.state
                .borrow()
                .as_ref()
                .map(|s| Zoom::new(s.zoom()))
                .unwrap_or_default()
        }

        fn show_grid(&self) -> bool {
            self.state.borrow().as_ref().map(|s| s.show_grid()).unwrap_or(false)
        }

        /// Draws gridlines within the visible document area at an adaptive,
        /// "nice" spacing (see `model::nice_step`) that stays close to
        /// `TARGET_SPACING_PX` on screen at any zoom - so the grid is
        /// usually visible and useful rather than only appearing once
        /// zoomed in far enough to see individual pixel boundaries, while
        /// staying subtle rather than a dense flat pixel grid.
        fn paint_grid(&self, cr: &cairo::Context, doc_width: i32, doc_height: i32, zoom: f64) {
            const TARGET_SPACING_PX: f64 = 24.0;
            let step = crate::model::nice_step(TARGET_SPACING_PX, zoom);

            let obj = self.obj();
            let viewport_w = obj.width().max(1) as f64;
            let viewport_h = obj.height().max(1) as f64;
            let (scroll_x, scroll_y) = self.scroll_offset();

            let visible_left = scroll_x.max(0.0);
            let visible_top = scroll_y.max(0.0);
            let visible_right = (scroll_x + viewport_w / zoom).min(doc_width as f64);
            let visible_bottom = (scroll_y + viewport_h / zoom).min(doc_height as f64);
            if visible_right <= visible_left || visible_bottom <= visible_top {
                return;
            }

            cr.save().ok();
            cr.rectangle(0.0, 0.0, doc_width as f64, doc_height as f64);
            cr.clip();
            cr.set_line_width((1.0 / zoom).min(step * 0.05));
            cr.set_source_rgba(0.5, 0.5, 0.5, 0.4);

            let start_x = (visible_left / step).floor() as i64;
            let end_x = (visible_right / step).ceil() as i64;
            for i in start_x..=end_x {
                let xf = i as f64 * step;
                if xf < 0.0 || xf > doc_width as f64 {
                    continue;
                }
                cr.move_to(xf, visible_top);
                cr.line_to(xf, visible_bottom);
            }

            let start_y = (visible_top / step).floor() as i64;
            let end_y = (visible_bottom / step).ceil() as i64;
            for i in start_y..=end_y {
                let yf = i as f64 * step;
                if yf < 0.0 || yf > doc_height as f64 {
                    continue;
                }
                cr.move_to(visible_left, yf);
                cr.line_to(visible_right, yf);
            }

            cr.stroke().ok();
            cr.restore().ok();
        }

        /// Draws a simple animated dashed rectangle outline at `rect` (doc
        /// space) - the Move tool's live drag preview, standing in for the
        /// real marching-ants contour while it's temporarily stale (see
        /// `tools::move_tool`'s docs).
        fn paint_dashed_rect(&self, cr: &cairo::Context, rect: (f64, f64, f64, f64), rotation: f64, zoom: f64) {
            let zoom = zoom.max(0.01);
            let dash_len = 4.0 / zoom;
            let phase = self.dash_phase.get() * dash_len;
            let center = (rect.0 + rect.2 / 2.0, rect.1 + rect.3 / 2.0);
            cr.save().ok();
            if rotation != 0.0 {
                cr.translate(center.0, center.1);
                cr.rotate(rotation);
                cr.translate(-center.0, -center.1);
            }
            cr.set_line_width((1.0 / zoom).max(0.5));
            for (offset, rgb) in [(phase, (0.0, 0.0, 0.0)), (phase + dash_len, (1.0, 1.0, 1.0))] {
                cr.set_dash(&[dash_len, dash_len], offset);
                cr.set_source_rgb(rgb.0, rgb.1, rgb.2);
                cr.rectangle(rect.0, rect.1, rect.2, rect.3);
                cr.stroke().ok();
            }
            cr.restore().ok();

            // Rotation guide: a plain (non-dashed) line from the center out
            // to the top-center handle's current rotated position, plus a
            // degree readout - drawn in unrotated space, so the line itself
            // visibly sweeps out the angle instead of rotating along with
            // the rectangle.
            if rotation != 0.0 {
                let (nx, ny) = (rect.0 + rect.2 / 2.0, rect.1);
                let (dx, dy) = (nx - center.0, ny - center.1);
                let (sin, cos) = rotation.sin_cos();
                let tip = (center.0 + dx * cos - dy * sin, center.1 + dx * sin + dy * cos);

                cr.save().ok();
                cr.set_dash(&[], 0.0);
                cr.set_line_width((1.0 / zoom).max(0.5));
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.9);
                cr.move_to(center.0, center.1);
                cr.line_to(tip.0, tip.1);
                cr.stroke().ok();

                let degrees = rotation.to_degrees().rem_euclid(360.0);
                let text = format!("{degrees:.0}°");
                cr.select_font_face("sans-serif", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
                cr.set_font_size(13.0 / zoom);
                let text_pos = (center.0 + 12.0 / zoom, center.1 - 12.0 / zoom);
                cr.set_source_rgb(0.0, 0.0, 0.0);
                cr.move_to(text_pos.0 + 1.0 / zoom, text_pos.1 + 1.0 / zoom);
                cr.show_text(&text).ok();
                cr.set_source_rgb(1.0, 1.0, 1.0);
                cr.move_to(text_pos.0, text_pos.1);
                cr.show_text(&text).ok();
                cr.restore().ok();
            }
        }

        /// Draws the 8 resize handles plus the rotate handle above them,
        /// around a selection's bounding box (`rect`, in document space) at
        /// a fixed screen-space size regardless of zoom, matching
        /// `tools::HANDLE_HIT_PX`'s hit-test tolerance so what's drawn and
        /// what's clickable always agree.
        fn paint_handles(&self, cr: &cairo::Context, rect: (f64, f64, f64, f64), zoom: f64) {
            let size = crate::tools::HANDLE_HIT_PX / zoom.max(0.01);
            cr.save().ok();
            cr.set_line_width((1.0 / zoom).max(0.5));
            for handle in crate::tools::Handle::ALL {
                let (hx, hy) = handle.position(rect);
                cr.rectangle(hx - size / 2.0, hy - size / 2.0, size, size);
                cr.set_source_rgb(1.0, 1.0, 1.0);
                cr.fill_preserve().ok();
                cr.set_source_rgb(0.1, 0.1, 0.1);
                cr.stroke().ok();
            }

            let (nx, ny) = crate::tools::Handle::N.position(rect);
            let (rx, ry) = crate::tools::rotate_handle_position(rect, zoom);
            cr.set_source_rgb(0.1, 0.1, 0.1);
            cr.move_to(nx, ny);
            cr.line_to(rx, ry);
            cr.stroke().ok();
            cr.arc(rx, ry, size / 2.0, 0.0, std::f64::consts::TAU);
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.fill_preserve().ok();
            cr.set_source_rgb(0.1, 0.1, 0.1);
            cr.stroke().ok();

            cr.restore().ok();
        }

        fn scroll_offset(&self) -> (f64, f64) {
            let x = self.hadjustment.borrow().as_ref().map(|a| a.value()).unwrap_or(0.0);
            let y = self.vadjustment.borrow().as_ref().map(|a| a.value()).unwrap_or(0.0);
            (x, y)
        }

        fn connect_adjustment(&self, adjustment: Option<gtk::Adjustment>) {
            if let Some(adjustment) = adjustment {
                let weak = self.obj().downgrade();
                adjustment.connect_value_changed(move |_| {
                    if let Some(obj) = weak.upgrade() {
                        obj.queue_draw();
                    }
                });
            }
            self.update_adjustments(None);
        }

        /// Recomputes and applies the scroll adjustments' bounds for the
        /// current document size, zoom level and widget viewport size, via
        /// `Adjustment::configure` (a single atomic call) rather than relying
        /// on `queue_resize()`'s async layout cycle - which would otherwise
        /// clamp an explicit target scroll value against stale bounds when
        /// zoom and scroll change together (e.g. zoom-at-cursor). Preserves
        /// the current value unless `target` overrides it.
        ///
        /// Bounds are expressed in document-space units (matching what
        /// `scroll_x`/`scroll_y` mean everywhere else - the render transform,
        /// `viewport_to_doc`), not device/zoomed pixels, and are padded by a
        /// full page in every direction so the canvas can be freely
        /// positioned/centered rather than pinned to the top-left corner
        /// whenever it's smaller than the viewport (e.g. zoomed out) -
        /// matching Paint.NET's free canvas movement.
        pub(super) fn update_adjustments(&self, target: Option<(f64, f64)>) {
            let Some(doc) = self.document.borrow().clone() else {
                return;
            };
            let (doc_width, doc_height) = {
                let doc = doc.borrow();
                (doc.width, doc.height)
            };

            let zoom = self.zoom().factor();
            let obj = self.obj();
            let page_w = obj.width().max(1) as f64 / zoom;
            let page_h = obj.height().max(1) as f64 / zoom;

            if let Some(h) = self.hadjustment.borrow().as_ref() {
                let value = target.map(|(x, _)| x).unwrap_or_else(|| h.value());
                h.configure(
                    value,
                    -page_w,
                    doc_width as f64 + page_w,
                    page_w * 0.1,
                    page_w * 0.9,
                    page_w,
                );
            }
            if let Some(v) = self.vadjustment.borrow().as_ref() {
                let value = target.map(|(_, y)| y).unwrap_or_else(|| v.value());
                v.configure(
                    value,
                    -page_h,
                    doc_height as f64 + page_h,
                    page_h * 0.1,
                    page_h * 0.9,
                    page_h,
                );
            }

            obj.queue_draw();
        }

        /// Changes zoom to `new_zoom`, keeping the document point currently
        /// under `(anchor_x, anchor_y)` (widget-local coordinates) fixed on
        /// screen - matching Paint.NET's cursor-anchored zoom rather than
        /// zooming from the canvas origin.
        fn apply_zoom_at_point(&self, new_zoom: f64, anchor_x: f64, anchor_y: f64) {
            let Some(state) = self.state.borrow().clone() else {
                return;
            };

            let old_zoom = self.zoom();
            let (old_scroll_x, old_scroll_y) = self.scroll_offset();
            let doc_point = viewport_to_doc(anchor_x, anchor_y, old_zoom, old_scroll_x, old_scroll_y);

            state.set_zoom_clamped(new_zoom);
            let new_zoom = self.zoom().factor();

            let target_x = doc_point.x - anchor_x / new_zoom;
            let target_y = doc_point.y - anchor_y / new_zoom;
            self.update_adjustments(Some((target_x, target_y)));
        }

        fn paint_checkerboard(&self, cr: &cairo::Context, width: i32, height: i32) {
            cr.save().ok();
            cr.rectangle(0.0, 0.0, width as f64, height as f64);
            cr.clip();

            let cols = (width as f64 / CHECKER_TILE).ceil() as i32 + 1;
            let rows = (height as f64 / CHECKER_TILE).ceil() as i32 + 1;
            for row in 0..rows {
                for col in 0..cols {
                    // Lightened from (0.85/0.65) - the darker tile in
                    // particular read as "too dark" against the rest of a
                    // light-themed window; this pair is closer to
                    // Paint.NET's own light, subtle transparency checker.
                    if (row + col) % 2 == 0 {
                        cr.set_source_rgb(0.96, 0.96, 0.96);
                    } else {
                        cr.set_source_rgb(0.85, 0.85, 0.85);
                    }
                    cr.rectangle(
                        col as f64 * CHECKER_TILE,
                        row as f64 * CHECKER_TILE,
                        CHECKER_TILE,
                        CHECKER_TILE,
                    );
                    cr.fill().ok();
                }
            }
            cr.restore().ok();
        }

        fn setup_controllers(&self) {
            let obj = self.obj();

            // <Control>+wheel to zoom; formal Zoom tool navigation lands in Phase 5.
            let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
            {
                let weak = obj.downgrade();
                scroll.connect_scroll(move |controller, _dx, dy| {
                    let Some(obj) = weak.upgrade() else {
                        return glib::Propagation::Proceed;
                    };
                    let state = controller.current_event_state();
                    if !state.contains(gdk::ModifierType::CONTROL_MASK) {
                        return glib::Propagation::Proceed;
                    }
                    let this = obj.imp();
                    let current_zoom = this.zoom().factor();
                    let factor = if dy < 0.0 { ZOOM_STEP } else { 1.0 / ZOOM_STEP };
                    let (px, py) = this.last_pointer.get();
                    this.apply_zoom_at_point(current_zoom * factor, px, py);
                    glib::Propagation::Stop
                });
            }
            obj.add_controller(scroll);

            // Middle-mouse-drag panning, always available regardless of active tool
            // (formal Pan/Zoom Tool impls bound to H/Z keys land in Phase 5).
            let drag = gtk::GestureDrag::new();
            drag.set_button(gdk::BUTTON_MIDDLE);
            let drag_start = Rc::new(Cell::new((0.0, 0.0)));
            {
                let weak = obj.downgrade();
                let drag_start = drag_start.clone();
                drag.connect_drag_begin(move |_gesture, _x, _y| {
                    let Some(obj) = weak.upgrade() else { return };
                    let this = obj.imp();
                    drag_start.set(this.scroll_offset());
                });
            }
            {
                let weak = obj.downgrade();
                drag.connect_drag_update(move |_gesture, dx, dy| {
                    let Some(obj) = weak.upgrade() else { return };
                    let this = obj.imp();
                    let zoom = this.zoom().factor();
                    let (sx, sy) = drag_start.get();
                    if let Some(h) = this.hadjustment.borrow().as_ref() {
                        h.set_value(sx - dx / zoom);
                    }
                    if let Some(v) = this.vadjustment.borrow().as_ref() {
                        v.set_value(sy - dy / zoom);
                    };
                });
            }
            obj.add_controller(drag);

            // Primary-button tool dispatch (drawing, erasing, etc.). GestureDrag
            // reports dx/dy as offsets from the drag start, so the start point
            // is captured on drag-begin and added back on each update.
            let tool_drag = gtk::GestureDrag::new();
            tool_drag.set_button(gdk::BUTTON_PRIMARY);
            let stroke_origin = Rc::new(Cell::new((0.0, 0.0)));
            {
                let weak = obj.downgrade();
                let stroke_origin = stroke_origin.clone();
                tool_drag.connect_drag_begin(move |gesture, x, y| {
                    let Some(obj) = weak.upgrade() else { return };
                    obj.imp().update_ctrl_held(gesture);
                    stroke_origin.set((x, y));
                    obj.imp().dispatch_pointer_down(x, y);
                });
            }
            {
                let weak = obj.downgrade();
                let stroke_origin = stroke_origin.clone();
                tool_drag.connect_drag_update(move |gesture, dx, dy| {
                    let Some(obj) = weak.upgrade() else { return };
                    obj.imp().update_ctrl_held(gesture);
                    let (ox, oy) = stroke_origin.get();
                    obj.imp().dispatch_pointer_move(ox + dx, oy + dy);
                });
            }
            {
                let weak = obj.downgrade();
                let stroke_origin = stroke_origin.clone();
                tool_drag.connect_drag_end(move |gesture, dx, dy| {
                    let Some(obj) = weak.upgrade() else { return };
                    obj.imp().update_ctrl_held(gesture);
                    let (ox, oy) = stroke_origin.get();
                    obj.imp().dispatch_pointer_up(ox + dx, oy + dy);
                });
            }
            obj.add_controller(tool_drag);

            // Cursor position tracking, consumed by the HUD (Phase 3) and rulers (Phase 2).
            let motion = gtk::EventControllerMotion::new();
            {
                let weak = obj.downgrade();
                motion.connect_motion(move |_controller, x, y| {
                    let Some(obj) = weak.upgrade() else { return };
                    obj.imp().update_cursor_position(x, y);
                });
            }
            {
                let weak = obj.downgrade();
                motion.connect_leave(move |_controller| {
                    let Some(obj) = weak.upgrade() else { return };
                    if let Some(state) = obj.imp().state.borrow().as_ref() {
                        state.set_cursor_visible(false);
                    };
                    // Otherwise the brush-preview circle (or resize
                    // handles' hover state) stays drawn at its last
                    // position until something else happens to redraw.
                    obj.queue_draw();
                });
            }
            obj.add_controller(motion);
        }

        fn update_cursor_position(&self, x: f64, y: f64) {
            self.last_pointer.set((x, y));

            let Some(state) = self.state.borrow().clone() else {
                return;
            };
            let zoom = self.zoom();
            let (scroll_x, scroll_y) = self.scroll_offset();
            let doc_point = viewport_to_doc(x, y, zoom, scroll_x, scroll_y);
            state.set_cursor_x(doc_point.x);
            state.set_cursor_y(doc_point.y);
            state.set_cursor_visible(true);

            if state.active_tool() == ToolKind::Move.action_target() {
                self.update_hover_cursor(doc_point);
            }

            // The brush-size preview (drawn in `snapshot()`, gated on
            // `cursor_x`/`cursor_y`/`cursor_visible`) needs a redraw on
            // every hover move, not just while actively dragging/painting -
            // `EditorState`'s property changes alone don't trigger one.
            self.obj().queue_draw();
        }

        /// While the Move tool is active, overrides its base cursor based on
        /// hover position: a resize cursor over one of the selection's 8
        /// handles, a move cursor over the selection body, or the default
        /// pointer otherwise. Called on every pointer motion rather than
        /// only on tool-switch, since the same tool's cursor changes as the
        /// pointer crosses in and out of the selection/handles.
        fn update_hover_cursor(&self, doc_point: crate::model::DocPoint) {
            let obj = self.obj();
            let Some(document) = self.document.borrow().clone() else {
                obj.set_cursor_from_name(Some("default"));
                return;
            };
            let doc = document.borrow();
            let Some(selection) = doc.selection.as_ref() else {
                obj.set_cursor_from_name(Some("default"));
                return;
            };
            let Some(bounds) = selection.bounds() else {
                obj.set_cursor_from_name(Some("default"));
                return;
            };
            let rect = (bounds.0 as f64, bounds.1 as f64, bounds.2 as f64, bounds.3 as f64);
            let zoom = self.zoom().factor().max(0.01);
            let tolerance = crate::tools::HANDLE_HIT_PX / zoom;

            if crate::tools::hit_test_rotate_handle(rect, doc_point, zoom, tolerance) {
                obj.set_cursor_from_name(Some("grab"));
            } else if let Some(handle) = crate::tools::hit_test_handle(rect, doc_point, tolerance) {
                obj.set_cursor_from_name(Some(handle.cursor_name()));
            } else if crate::tools::point_in_rect(rect, doc_point) {
                obj.set_cursor_from_name(Some("move"));
            } else {
                obj.set_cursor_from_name(Some("default"));
            }
        }

        /// GTK only exposes modifier state as part of an event, not as an
        /// ambient "is this key down right now" query - so this is called
        /// from every drag-gesture callback to keep `EditorState.ctrl_held`
        /// current for the Move tool's rotate-snap check.
        fn update_ctrl_held(&self, gesture: &gtk::GestureDrag) {
            if let Some(state) = self.state.borrow().as_ref() {
                let held = gesture.current_event_state().contains(gdk::ModifierType::CONTROL_MASK);
                state.set_ctrl_held(held);
            }
        }

        fn dispatch_pointer_down(&self, x: f64, y: f64) {
            self.dispatch(x, y, |tool, doc, state, pos| tool.on_pointer_down(doc, state, pos));

            let is_text_tool = self
                .state
                .borrow()
                .as_ref()
                .map(|s| s.active_tool() == ToolKind::Text.action_target())
                .unwrap_or(false);
            if is_text_tool {
                if let Some(callback) = self.on_text_requested.borrow().as_ref() {
                    let zoom = self.zoom();
                    let (scroll_x, scroll_y) = self.scroll_offset();
                    let doc_point = viewport_to_doc(x, y, zoom, scroll_x, scroll_y);
                    callback(doc_point);
                }
            }
        }

        fn dispatch_pointer_move(&self, x: f64, y: f64) {
            self.dispatch(x, y, |tool, doc, state, pos| tool.on_pointer_move(doc, state, pos));
        }

        fn dispatch_pointer_up(&self, x: f64, y: f64) {
            self.dispatch(x, y, |tool, doc, state, pos| tool.on_pointer_up(doc, state, pos));
            // Commands are pushed on release (paint strokes, selection
            // changes, move/resize all finalize here), so this is the one
            // dispatch point where the history panel actually needs to
            // refresh - firing it on every pointer-move too would just
            // rebuild the same list repeatedly during a drag.
            if let Some(callback) = self.on_document_edited.borrow().as_ref() {
                callback();
            }

            let tool_kind = self
                .state
                .borrow()
                .as_ref()
                .and_then(|s| ToolKind::from_action_target(&s.active_tool()));
            let is_selection_tool = matches!(tool_kind, Some(ToolKind::SelectRect) | Some(ToolKind::SelectLasso));
            if is_selection_tool {
                let has_selection = self
                    .document
                    .borrow()
                    .as_ref()
                    .map(|d| d.borrow().selection.as_ref().map(|s| !s.is_empty()).unwrap_or(false))
                    .unwrap_or(false);
                if has_selection {
                    if let Some(callback) = self.on_selection_ready.borrow().as_ref() {
                        callback();
                    }
                }
            }
        }

        fn dispatch(
            &self,
            x: f64,
            y: f64,
            f: impl FnOnce(&mut dyn Tool, &mut Document, &EditorState, crate::model::DocPoint),
        ) {
            let Some(document_rc) = self.document.borrow().clone() else {
                return;
            };
            let Some(state) = self.state.borrow().clone() else {
                return;
            };
            let zoom = self.zoom();
            let (scroll_x, scroll_y) = self.scroll_offset();
            let pos = viewport_to_doc(x, y, zoom, scroll_x, scroll_y);

            {
                let mut document = document_rc.borrow_mut();
                let mut tool = self.active_tool.borrow_mut();
                f(tool.as_mut(), &mut document, &state, pos);
            }

            self.obj().queue_draw();
        }
    }
}

glib::wrapper! {
    pub struct BrushCanvasView(ObjectSubclass<imp::BrushCanvasView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}

impl BrushCanvasView {
    pub fn new() -> Self {
        glib::Object::builder().build()
    }

    pub fn set_document(&self, document: Rc<RefCell<Document>>) {
        self.imp().document.replace(Some(document));
        self.imp().update_adjustments(None);
        self.queue_resize();
        self.queue_draw();
    }

    pub fn set_editor_state(&self, state: EditorState) {
        let weak = self.downgrade();
        state.connect_notify_local(Some("zoom"), move |_, _| {
            if let Some(obj) = weak.upgrade() {
                // Covers non-cursor-anchored zoom changes (e.g. a future
                // zoom % control); wheel-zoom goes through
                // `apply_zoom_at_point`, which already updates adjustments.
                obj.imp().update_adjustments(None);
            }
        });
        let weak = self.downgrade();
        state.connect_notify_local(Some("show-grid"), move |_, _| {
            if let Some(obj) = weak.upgrade() {
                obj.queue_draw();
            }
        });
        self.imp().state.replace(Some(state));
    }

    pub fn set_active_tool(&self, kind: ToolKind) {
        self.imp().active_tool.replace(kind.build());
        self.set_cursor_from_name(Some(kind.cursor_name()));
    }

    /// Re-composites and redraws; call after any pixel-level document edit.
    pub fn invalidate(&self) {
        self.queue_draw();
    }

    /// Registers a callback fired after every tool-driven edit that
    /// finalizes a history entry (see `dispatch_pointer_up`) - used by
    /// `BrushWindow` to keep the history panel in sync.
    pub fn set_on_document_edited(&self, f: impl Fn() + 'static) {
        self.imp().on_document_edited.replace(Some(Box::new(f)));
    }

    /// Registers a callback fired when a Rectangle/Lasso Select drag
    /// finishes with a non-empty selection - used by `BrushWindow` to
    /// auto-switch to the Move tool.
    pub fn set_on_selection_ready(&self, f: impl Fn() + 'static) {
        self.imp().on_selection_ready.replace(Some(Box::new(f)));
    }

    /// Registers a callback fired on a Text-tool click - see
    /// `on_text_requested`'s docs.
    pub fn set_on_text_requested(&self, f: impl Fn(crate::model::DocPoint) + 'static) {
        self.imp().on_text_requested.replace(Some(Box::new(f)));
    }
}

impl Default for BrushCanvasView {
    fn default() -> Self {
        Self::new()
    }
}
