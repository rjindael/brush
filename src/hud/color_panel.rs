// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use gtk::gdk;
use gtk::prelude::*;

use crate::editor_state::EditorState;
use crate::model::Bgra;

use crate::hud::show_color_picker;

const SWATCH_SIZE: i32 = 30;
const RECENT_SWATCH_SIZE: i32 = 20;
const PALETTE_SWATCH_SIZE: i32 = 20;
const RECENT_SLOTS: usize = 10;
const GRAY_COLUMNS: usize = 3;
const HUE_COLUMNS: usize = 9;
const PALETTE_COLUMNS: u32 = (GRAY_COLUMNS + HUE_COLUMNS) as u32;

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

/// Pinta's default palette, replicated: a grayscale block (2 rows x 3
/// columns) plus a hue grid (2 rows x 9 columns, vivid on top, pastel
/// tints below), laid out so `PALETTE_COLUMNS`-wide wrapping puts grays
/// and hues from the same row next to each other, matching the reference
/// layout exactly (rather than a hand-picked named-color list).
fn default_palette() -> &'static [Bgra] {
    static PALETTE: OnceLock<Vec<Bgra>> = OnceLock::new();
    PALETTE.get_or_init(|| {
        let grays_row1: [u8; GRAY_COLUMNS] = [0x00, 0x40, 0x80];
        let grays_row2: [u8; GRAY_COLUMNS] = [0xC0, 0xE0, 0xFF];
        let mut colors = Vec::with_capacity(2 * (GRAY_COLUMNS + HUE_COLUMNS));

        for &v in &grays_row1 {
            colors.push(Bgra::opaque(v, v, v));
        }
        for i in 0..HUE_COLUMNS {
            let hue = i as f64 / HUE_COLUMNS as f64 * 360.0;
            let (r, g, b) = hsv_to_rgb(hue, 1.0, 1.0);
            colors.push(Bgra::opaque((r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8));
        }
        for &v in &grays_row2 {
            colors.push(Bgra::opaque(v, v, v));
        }
        for i in 0..HUE_COLUMNS {
            let hue = i as f64 / HUE_COLUMNS as f64 * 360.0;
            let (r, g, b) = hsv_to_rgb(hue, 0.35, 1.0);
            colors.push(Bgra::opaque((r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8));
        }
        colors
    })
}

/// A single swatch button whose background is an arbitrary, live-changing
/// color - backed by its own dedicated `CssProvider` (reloaded whenever the
/// color changes) since a fixed CSS class per color, as used for the
/// preset palette, doesn't work for a continuously-variable color. The
/// provider doesn't need to be kept alive by the caller: registering it
/// with the display (via `style_context_add_provider_for_display`) has the
/// display hold its own reference until explicitly removed.
struct DynamicSwatch {
    button: gtk::Button,
    provider: gtk::CssProvider,
    class_name: String,
}

impl DynamicSwatch {
    fn new(class_name: &str, tooltip: &str, size: i32) -> Self {
        let provider = gtk::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        let button = gtk::Button::builder()
            .width_request(size)
            .height_request(size)
            .tooltip_text(tooltip)
            .css_classes(["flat", class_name])
            .build();
        DynamicSwatch {
            button,
            provider,
            class_name: class_name.to_string(),
        }
    }

    fn set_color(&self, color: Bgra, size: i32) {
        set_swatch_color(&self.provider, &self.class_name, color, size, 3);
    }
}

/// The bottom color bar (Pinta-style, tightly packed, bottom-left
/// aligned): primary/secondary swatches stacked in each other's corner
/// with a swap arrow above (via `Gtk.Overlay` - the secondary swatch is
/// smaller and anchored to the bottom-right so its own corner always stays
/// clickable, unlike an earlier fully-overlapping layout that let the top
/// one block clicks to the one underneath), a row of the last
/// `RECENT_SLOTS` custom-picked colors, and the default palette. Clicking
/// a swatch opens the custom color picker dialog (not a popup-free
/// always-visible one - see `hud::show_color_picker`'s docs) targeting
/// that swatch; right-clicking a palette/recent swatch sets the secondary
/// color directly without opening anything.
pub fn build_color_swatches_bar(state: &EditorState) -> gtk::Widget {
    let primary = Rc::new(DynamicSwatch::new("brush-primary-swatch", "Primary Color", SWATCH_SIZE));
    let secondary = Rc::new(DynamicSwatch::new("brush-secondary-swatch", "Secondary Color", SWATCH_SIZE));
    primary.set_color(state.primary_color(), SWATCH_SIZE);
    secondary.set_color(state.secondary_color(), SWATCH_SIZE);

    let recent: Rc<RefCell<Vec<Bgra>>> = Rc::new(RefCell::new(Vec::new()));
    let recent_slots: Rc<Vec<DynamicSwatch>> = Rc::new(
        (0..RECENT_SLOTS)
            .map(|_| DynamicSwatch::new(&format!("brush-recent-{}", uid()), "Recently Used Color", RECENT_SWATCH_SIZE))
            .collect(),
    );
    let refresh_recent = {
        let recent = recent.clone();
        let recent_slots = recent_slots.clone();
        move || {
            let colors = recent.borrow();
            for (i, slot) in recent_slots.iter().enumerate() {
                if let Some(&color) = colors.get(i) {
                    slot.button.set_visible(true);
                    slot.set_color(color, RECENT_SWATCH_SIZE);
                } else {
                    slot.button.set_visible(false);
                }
            }
        }
    };
    refresh_recent();
    let record_recent = {
        let recent = recent.clone();
        let refresh_recent = refresh_recent.clone();
        move |color: Bgra| {
            let mut colors = recent.borrow_mut();
            colors.retain(|&c| c.to_argb_u32() != color.to_argb_u32());
            colors.insert(0, color);
            colors.truncate(RECENT_SLOTS);
            drop(colors);
            refresh_recent();
        }
    };

    {
        let primary_button = primary.button.clone();
        let provider = primary.provider.clone();
        let class_name = primary.class_name.clone();
        state.connect_notify_local(Some("primary-color-argb"), move |s, _| {
            set_swatch_color(&provider, &class_name, s.primary_color(), SWATCH_SIZE, 3);
            primary_button.queue_draw();
        });
    }
    {
        let provider = secondary.provider.clone();
        let class_name = secondary.class_name.clone();
        let secondary_button = secondary.button.clone();
        state.connect_notify_local(Some("secondary-color-argb"), move |s, _| {
            set_swatch_color(&provider, &class_name, s.secondary_color(), SWATCH_SIZE, 3);
            secondary_button.queue_draw();
        });
    }

    {
        let state = state.clone();
        let record_recent = record_recent.clone();
        let button = primary.button.clone();
        primary.button.connect_clicked(move |_| {
            let state = state.clone();
            let record_recent = record_recent.clone();
            show_color_picker(
                &button,
                state.primary_color(),
                {
                    let state = state.clone();
                    move |color| state.set_primary_color(color)
                },
                move |color| {
                    state.set_primary_color(color);
                    record_recent(color);
                },
            );
        });
    }
    {
        let state = state.clone();
        let record_recent = record_recent.clone();
        let button = secondary.button.clone();
        secondary.button.connect_clicked(move |_| {
            let state = state.clone();
            let record_recent = record_recent.clone();
            show_color_picker(
                &button,
                state.secondary_color(),
                {
                    let state = state.clone();
                    move |color| state.set_secondary_color(color)
                },
                move |color| {
                    state.set_secondary_color(color);
                    record_recent(color);
                },
            );
        });
    }

    // Stacked swatches with a swap arrow above, matching Pinta: primary
    // fills a fixed-size square area, secondary overlays its bottom-right
    // corner.
    let stack_area = gtk::Overlay::new();
    stack_area.set_size_request(SWATCH_SIZE + SWATCH_SIZE / 2, SWATCH_SIZE + SWATCH_SIZE / 2);
    primary.button.set_halign(gtk::Align::Start);
    primary.button.set_valign(gtk::Align::Start);
    stack_area.set_child(Some(&primary.button));
    secondary.button.set_halign(gtk::Align::End);
    secondary.button.set_valign(gtk::Align::End);
    stack_area.add_overlay(&secondary.button);

    let swap_button = gtk::Button::builder()
        .icon_name("object-flip-horizontal-symbolic")
        .tooltip_text("Swap Colors (X)")
        .action_name("win.swap-colors")
        .css_classes(["flat"])
        .halign(gtk::Align::Center)
        .build();

    let swatches_col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    swatches_col.append(&swap_button);
    swatches_col.append(&stack_area);

    let recent_row = gtk::Box::new(gtk::Orientation::Horizontal, 1);
    for slot in recent_slots.iter() {
        recent_row.append(&slot.button);
    }

    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bar.set_valign(gtk::Align::End);
    bar.set_halign(gtk::Align::Start);
    bar.append(&swatches_col);
    bar.append(&recent_row);
    bar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    bar.append(&build_palette(state));

    bar.upcast()
}

fn uid() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn set_swatch_color(provider: &gtk::CssProvider, class_name: &str, color: Bgra, size: i32, _radius: i32) {
    let (r, g, b, a) = color.to_rgba_f64();
    let css = format!(
        ".{} {{ background-color: rgba({}, {}, {}, {}); min-width: {}px; min-height: {}px; padding: 0; border-radius: {}px; }}",
        class_name,
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
        a,
        size,
        size,
        0,
    );
    provider.load_from_string(&css);
}

fn build_palette(state: &EditorState) -> gtk::Widget {
    load_palette_css();

    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .max_children_per_line(PALETTE_COLUMNS)
        .min_children_per_line(PALETTE_COLUMNS)
        .row_spacing(1)
        .column_spacing(1)
        .homogeneous(true)
        .valign(gtk::Align::Center)
        .build();

    for &color in default_palette() {
        let swatch = gtk::Button::builder()
            .width_request(PALETTE_SWATCH_SIZE)
            .height_request(PALETTE_SWATCH_SIZE)
            .tooltip_text("Click: primary, Right-click: secondary")
            .css_classes(["flat", swatch_css_class(color).as_str()])
            .build();

        {
            let state = state.clone();
            swatch.connect_clicked(move |_| state.set_primary_color(color));
        }

        let secondary_click = gtk::GestureClick::new();
        secondary_click.set_button(gdk::BUTTON_SECONDARY);
        {
            let state = state.clone();
            secondary_click.connect_pressed(move |gesture, _, _, _| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                state.set_secondary_color(color);
            });
        }
        swatch.add_controller(secondary_click);

        flow.insert(&swatch, -1);
    }

    flow.upcast()
}

fn swatch_css_class(color: Bgra) -> String {
    format!("brush-swatch-{:08x}", color.to_argb_u32())
}

/// One shared, idempotent-per-process CSS provider covering every default
/// palette entry - simplest way to give each preset swatch button a solid
/// background color without a per-widget style context (removed from
/// GTK4's per-widget API in favor of app-wide providers).
fn load_palette_css() {
    use std::sync::Once;
    static LOAD_ONCE: Once = Once::new();
    LOAD_ONCE.call_once(|| {
        let mut css = String::new();
        for &color in default_palette() {
            let (r, g, b, _) = color.to_rgba_f64();
            css.push_str(&format!(
                ".{} {{ background-color: rgb({}, {}, {}); min-width: {}px; min-height: {}px; padding: 0; }}\n",
                swatch_css_class(color),
                (r * 255.0).round() as u8,
                (g * 255.0).round() as u8,
                (b * 255.0).round() as u8,
                PALETTE_SWATCH_SIZE,
                PALETTE_SWATCH_SIZE,
            ));
        }
        let provider = gtk::CssProvider::new();
        provider.load_from_string(&css);
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
    });
}
