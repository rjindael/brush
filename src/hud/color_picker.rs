// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use cairo::{Format, ImageSurface};
use gtk::glib;

use crate::model::Bgra;

const WHEEL_SIZE: i32 = 200;
const SLIDER_WIDTH: i32 = 220;

/// A compact horizontal slider plus a small numeric value label.
fn labeled_slider(label: &str, min: f64, max: f64) -> (gtk::Box, gtk::Scale, gtk::Label) {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, 1.0);
    scale.set_width_request(SLIDER_WIDTH);
    scale.set_hexpand(true);
    scale.set_draw_value(false);

    let value_label = gtk::Label::builder().width_chars(4).halign(gtk::Align::End).build();

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.append(&gtk::Label::builder().label(label).width_chars(5).halign(gtk::Align::Start).build());
    row.append(&scale);
    row.append(&value_label);
    (row, scale, value_label)
}

/// A fully custom HSV color picker dialog - a circular hue/saturation
/// wheel plus RGB/HSV/alpha sliders and a hex field, built from scratch
/// rather than GTK's native `Gtk.ColorDialog`, whose custom-color editor
/// view has a known GTK4 sizing bug (cramped, needs scrolling on first
/// open) with no public API to fix from the outside. Shown on demand
/// (clicking the primary/secondary swatch), not permanently docked -
/// matches a classic "Color Picker" dialog rather than Paint.NET's
/// always-open Colors window. Live-updates `on_change` as the user drags
/// anything; Cancel reverts to `initial` on close, OK just closes (the
/// live value is already applied).
pub fn show_color_picker(
    parent: &impl IsA<gtk::Widget>,
    initial: Bgra,
    on_change: impl Fn(Bgra) + 'static,
    on_commit: impl Fn(Bgra) + 'static,
) {
    let (h0, s0, v0) = {
        let (r, g, b, _) = initial.to_rgba_f64();
        rgb_to_hsv(r, g, b)
    };
    let hue = Rc::new(Cell::new(h0));
    let sat = Rc::new(Cell::new(s0));
    let val = Rc::new(Cell::new(v0));
    let alpha = Rc::new(Cell::new(initial.a));
    let updating = Rc::new(Cell::new(false));
    let committed = Rc::new(Cell::new(false));

    let root = parent.root();
    let parent_window = root.and_then(|r| r.downcast::<gtk::Window>().ok());

    let dialog = adw::Window::builder()
        .title("Color Picker")
        .modal(true)
        .resizable(false)
        .build();
    if let Some(parent_window) = &parent_window {
        dialog.set_transient_for(Some(parent_window));
    }

    let toolbar_view = adw::ToolbarView::new();
    let header = adw::HeaderBar::builder().show_title(true).build();

    let cancel_button = gtk::Button::with_label("Cancel");
    let ok_button = gtk::Button::builder().label("OK").css_classes(["suggested-action"]).build();
    header.pack_start(&cancel_button);
    header.pack_end(&ok_button);
    toolbar_view.add_top_bar(&header);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);

    // Wheel: hue = angle around the center, saturation = distance from
    // center - rendered into a cached surface (regenerated only when
    // brightness changes, since that's the only thing besides hue/sat that
    // affects the wheel's own colors) rather than per-pixel on every frame.
    let wheel_cache: Rc<Cell<Option<f64>>> = Rc::new(Cell::new(None));
    let wheel_surface: Rc<std::cell::RefCell<Option<ImageSurface>>> = Rc::new(std::cell::RefCell::new(None));

    let wheel_area = gtk::DrawingArea::builder().content_width(WHEEL_SIZE).content_height(WHEEL_SIZE).build();
    {
        let hue = hue.clone();
        let sat = sat.clone();
        let val = val.clone();
        let wheel_cache = wheel_cache.clone();
        let wheel_surface = wheel_surface.clone();
        wheel_area.set_draw_func(move |_area, cr, width, height| {
            if wheel_cache.get() != Some(val.get()) {
                let surface = generate_wheel_surface(width.min(height), val.get());
                wheel_surface.replace(Some(surface));
                wheel_cache.set(Some(val.get()));
            }
            if let Some(surface) = wheel_surface.borrow().as_ref() {
                cr.set_source_surface(surface, 0.0, 0.0).ok();
                cr.paint().ok();
            }

            let center = width as f64 / 2.0;
            let radius = center - 1.0;
            let rad = hue.get().to_radians();
            let cx = center + radius * sat.get() * rad.cos();
            let cy = center + radius * sat.get() * rad.sin();
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.arc(cx, cy, 6.0, 0.0, std::f64::consts::TAU);
            cr.set_line_width(2.0);
            cr.stroke().ok();
            cr.set_source_rgb(0.0, 0.0, 0.0);
            cr.arc(cx, cy, 6.0, 0.0, std::f64::consts::TAU);
            cr.set_line_width(1.0);
            cr.stroke().ok();
        });
    }
    let wheel_frame = gtk::Frame::new(None);
    wheel_frame.set_child(Some(&wheel_area));
    wheel_frame.set_halign(gtk::Align::Center);
    content.append(&wheel_frame);

    let (val_row, val_scale, val_label) = labeled_slider("Value", 0.0, 255.0);
    content.append(&val_row);
    content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let (h_row, h_scale, h_label) = labeled_slider("Hue", 0.0, 360.0);
    let (s_row, s_scale, s_label) = labeled_slider("Sat", 0.0, 100.0);
    content.append(&h_row);
    content.append(&s_row);

    let (r_row, r_scale, r_label) = labeled_slider("Red", 0.0, 255.0);
    let (g_row, g_scale, g_label) = labeled_slider("Green", 0.0, 255.0);
    let (b_row, b_scale, b_label) = labeled_slider("Blue", 0.0, 255.0);
    content.append(&r_row);
    content.append(&g_row);
    content.append(&b_row);

    let (alpha_row, alpha_scale, alpha_label) = labeled_slider("Alpha", 0.0, 255.0);
    content.append(&alpha_row);

    let hex_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    hex_row.append(&gtk::Label::builder().label("Hex").width_chars(5).halign(gtk::Align::Start).build());
    let hex_entry = gtk::Entry::builder().max_length(9).hexpand(true).build();
    hex_row.append(&hex_entry);
    content.append(&hex_row);

    toolbar_view.set_content(Some(&content));
    dialog.set_content(Some(&toolbar_view));

    // Refreshes every widget from the current hue/sat/val/alpha cells,
    // guarded so none of the widgets' own change-handlers re-fire from
    // these programmatic updates, then calls `on_change` with the result.
    let sync_all: Rc<dyn Fn()> = {
        let hue = hue.clone();
        let sat = sat.clone();
        let val = val.clone();
        let alpha = alpha.clone();
        let updating = updating.clone();
        let wheel_area = wheel_area.clone();
        let hex_entry = hex_entry.clone();
        let r_scale = r_scale.clone();
        let g_scale = g_scale.clone();
        let b_scale = b_scale.clone();
        let h_scale = h_scale.clone();
        let s_scale = s_scale.clone();
        let val_scale = val_scale.clone();
        let alpha_scale = alpha_scale.clone();
        let r_label = r_label.clone();
        let g_label = g_label.clone();
        let b_label = b_label.clone();
        let h_label = h_label.clone();
        let s_label = s_label.clone();
        let val_label = val_label.clone();
        let alpha_label = alpha_label.clone();
        Rc::new(move || {
            updating.set(true);

            let (r, g, b) = hsv_to_rgb(hue.get(), sat.get(), val.get());
            let color = Bgra::new(
                (r * 255.0).round() as u8,
                (g * 255.0).round() as u8,
                (b * 255.0).round() as u8,
                alpha.get(),
            );

            hex_entry.set_text(&format!("#{:02X}{:02X}{:02X}{:02X}", color.r, color.g, color.b, color.a));
            r_scale.set_value(color.r as f64);
            g_scale.set_value(color.g as f64);
            b_scale.set_value(color.b as f64);
            h_scale.set_value(hue.get());
            s_scale.set_value(sat.get() * 100.0);
            val_scale.set_value(val.get() * 255.0);
            alpha_scale.set_value(alpha.get() as f64);
            r_label.set_label(&format!("{}", color.r));
            g_label.set_label(&format!("{}", color.g));
            b_label.set_label(&format!("{}", color.b));
            h_label.set_label(&format!("{:.0}°", hue.get()));
            s_label.set_label(&format!("{:.0}%", sat.get() * 100.0));
            val_label.set_label(&format!("{}", (val.get() * 255.0).round() as i64));
            alpha_label.set_label(&format!("{}", alpha.get()));
            wheel_area.queue_draw();

            updating.set(false);
            on_change(color);
        })
    };

    // Wheel pointer input (press and drag).
    {
        let drag = gtk::GestureDrag::new();
        let origin = Rc::new(Cell::new((0.0_f64, 0.0_f64)));
        let hue = hue.clone();
        let sat = sat.clone();
        let sync = sync_all.clone();
        let area = wheel_area.clone();
        let set_from_point = move |hue: &Rc<Cell<f64>>, sat: &Rc<Cell<f64>>, x: f64, y: f64| {
            let size = area.width().min(area.height()).max(1) as f64;
            let center = size / 2.0;
            let radius = center - 1.0;
            let dx = x - center;
            let dy = y - center;
            let dist = (dx * dx + dy * dy).sqrt();
            hue.set(dy.atan2(dx).to_degrees().rem_euclid(360.0));
            sat.set((dist / radius).clamp(0.0, 1.0));
        };
        {
            let origin = origin.clone();
            let hue = hue.clone();
            let sat = sat.clone();
            let sync = sync.clone();
            let set_from_point = set_from_point.clone();
            drag.connect_drag_begin(move |_, x, y| {
                origin.set((x, y));
                set_from_point(&hue, &sat, x, y);
                sync();
            });
        }
        drag.connect_drag_update(move |_, dx, dy| {
            let (ox, oy) = origin.get();
            set_from_point(&hue, &sat, ox + dx, oy + dy);
            sync();
        });
        wheel_area.add_controller(drag);
    }

    {
        let updating = updating.clone();
        let val = val.clone();
        let sync = sync_all.clone();
        val_scale.connect_value_changed(move |scale| {
            if updating.get() {
                return;
            }
            val.set((scale.value() / 255.0).clamp(0.0, 1.0));
            sync();
        });
    }
    {
        let updating = updating.clone();
        let hue = hue.clone();
        let sync = sync_all.clone();
        h_scale.connect_value_changed(move |scale| {
            if updating.get() {
                return;
            }
            hue.set(scale.value().clamp(0.0, 360.0));
            sync();
        });
    }
    {
        let updating = updating.clone();
        let sat = sat.clone();
        let sync = sync_all.clone();
        s_scale.connect_value_changed(move |scale| {
            if updating.get() {
                return;
            }
            sat.set((scale.value() / 100.0).clamp(0.0, 1.0));
            sync();
        });
    }
    {
        let updating = updating.clone();
        let alpha = alpha.clone();
        let sync = sync_all.clone();
        alpha_scale.connect_value_changed(move |scale| {
            if updating.get() {
                return;
            }
            alpha.set(scale.value().round() as u8);
            sync();
        });
    }
    for scale in [&r_scale, &g_scale, &b_scale] {
        let updating = updating.clone();
        let hue = hue.clone();
        let sat = sat.clone();
        let val = val.clone();
        let r_scale = r_scale.clone();
        let g_scale = g_scale.clone();
        let b_scale = b_scale.clone();
        let sync = sync_all.clone();
        scale.connect_value_changed(move |_| {
            if updating.get() {
                return;
            }
            let (r, g, b) = (r_scale.value() / 255.0, g_scale.value() / 255.0, b_scale.value() / 255.0);
            let (h, s, v) = rgb_to_hsv(r, g, b);
            hue.set(h);
            sat.set(s);
            val.set(v);
            sync();
        });
    }
    {
        let hue = hue.clone();
        let sat = sat.clone();
        let val = val.clone();
        let alpha = alpha.clone();
        let updating = updating.clone();
        let sync = sync_all.clone();
        hex_entry.connect_changed(move |entry| {
            if updating.get() {
                return;
            }
            if let Some(color) = parse_hex(&entry.text()) {
                let (r, g, b, _) = color.to_rgba_f64();
                let (h, s, v) = rgb_to_hsv(r, g, b);
                hue.set(h);
                sat.set(s);
                val.set(v);
                alpha.set(color.a);
                sync();
            }
        });
    }

    {
        let dialog = dialog.clone();
        let committed = committed.clone();
        ok_button.connect_clicked(move |_| {
            committed.set(true);
            dialog.close();
        });
    }
    {
        let dialog = dialog.clone();
        cancel_button.connect_clicked(move |_| {
            dialog.close();
        });
    }
    {
        let sync = sync_all.clone();
        dialog.connect_close_request(move |_| {
            if committed.get() {
                let (r, g, b) = hsv_to_rgb(hue.get(), sat.get(), val.get());
                on_commit(Bgra::new(
                    (r * 255.0).round() as u8,
                    (g * 255.0).round() as u8,
                    (b * 255.0).round() as u8,
                    alpha.get(),
                ));
            } else {
                // Cancel (or closing via the window controls): revert to
                // whatever it was when the dialog opened.
                hue.set(h0);
                sat.set(s0);
                val.set(v0);
                alpha.set(initial.a);
                sync();
            }
            glib::Propagation::Proceed
        });
    }

    sync_all();
    dialog.present();
}

/// Renders a hue/saturation wheel (hue = angle, saturation = distance from
/// center) at the given brightness - cached by the caller and only
/// regenerated when `val` changes.
fn generate_wheel_surface(size: i32, val: f64) -> ImageSurface {
    let mut surface = ImageSurface::create(Format::ARgb32, size, size).expect("create wheel surface");
    let stride = surface.stride() as usize;
    let center = size as f64 / 2.0;
    let radius = center - 1.0;

    if let Ok(mut data) = surface.data() {
        for y in 0..size {
            for x in 0..size {
                let dx = x as f64 + 0.5 - center;
                let dy = y as f64 + 0.5 - center;
                let dist = (dx * dx + dy * dy).sqrt();
                let idx = y as usize * stride + x as usize * 4;
                if dist > radius {
                    data[idx..idx + 4].copy_from_slice(&[0, 0, 0, 0]);
                    continue;
                }
                let hue = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                let sat = (dist / radius).min(1.0);
                let (r, g, b) = hsv_to_rgb(hue, sat, val);
                // Format::ARgb32 is premultiplied, native-endian - B,G,R,A
                // byte order on the little-endian platforms this app
                // targets. Fully opaque here, so premultiplication is a no-op.
                data[idx] = (b * 255.0).round() as u8;
                data[idx + 1] = (g * 255.0).round() as u8;
                data[idx + 2] = (r * 255.0).round() as u8;
                data[idx + 3] = 255;
            }
        }
    }
    surface
}

fn parse_hex(text: &str) -> Option<Bgra> {
    let text = text.trim().trim_start_matches('#');
    let (r, g, b, a) = match text.len() {
        6 => (
            u8::from_str_radix(&text[0..2], 16).ok()?,
            u8::from_str_radix(&text[2..4], 16).ok()?,
            u8::from_str_radix(&text[4..6], 16).ok()?,
            255,
        ),
        8 => (
            u8::from_str_radix(&text[0..2], 16).ok()?,
            u8::from_str_radix(&text[2..4], 16).ok()?,
            u8::from_str_radix(&text[4..6], 16).ok()?,
            u8::from_str_radix(&text[6..8], 16).ok()?,
        ),
        _ => return None,
    };
    Some(Bgra::new(r, g, b, a))
}

fn rgb_to_hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let v = max;
    let s = if max <= 0.0 { 0.0 } else { delta / max };
    let h = if delta <= 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if max == g {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    (h.rem_euclid(360.0), s, v)
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0).rem_euclid(2.0)) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match (h / 60.0).rem_euclid(6.0) as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r1 + m, g1 + m, b1 + m)
}
