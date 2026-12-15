//! Clipr's look: colours, fonts (Inter + Space Grotesk), Phosphor icons and the small custom
//! widgets the screens are built from.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Pos2, Rect, Response, RichText, Sense, Stroke, Ui,
    Vec2, epaint::text::FontTweak, epaint::text::VariationCoords,
};
use std::sync::Arc;

// ------------------------------------------------------------------ colours

pub const BG: Color32 = Color32::from_rgb(0x0D, 0x0E, 0x12);
pub const SURFACE: Color32 = Color32::from_rgb(0x15, 0x17, 0x1D);
pub const SURFACE2: Color32 = Color32::from_rgb(0x1C, 0x1F, 0x26);
pub const RAISED: Color32 = Color32::from_rgb(0x26, 0x2A, 0x33);
pub const RAISED_HOVER: Color32 = Color32::from_rgb(0x30, 0x35, 0x40);
pub const BORDER: Color32 = Color32::from_rgb(0x22, 0x25, 0x2D);
pub const BORDER2: Color32 = Color32::from_rgb(0x2A, 0x2E, 0x37);
pub const TEXT: Color32 = Color32::from_rgb(0xEC, 0xEE, 0xF2);
pub const MUTED: Color32 = Color32::from_rgb(0x9A, 0xA1, 0xAD);
pub const SUBTLE: Color32 = Color32::from_rgb(0xC3, 0xC8, 0xD1);
pub const RED: Color32 = Color32::from_rgb(0xFF, 0x4F, 0x45);
pub const RED_HOVER: Color32 = Color32::from_rgb(0xFF, 0x66, 0x5D);
pub const RED_TEXT: Color32 = Color32::from_rgb(0xFF, 0x7A, 0x72);
pub const GREEN: Color32 = Color32::from_rgb(0x34, 0xD3, 0x99);
pub const AMBER: Color32 = Color32::from_rgb(0xFF, 0xB0, 0x20);
pub const BLUE: Color32 = Color32::from_rgb(0x6A, 0xA8, 0xFF);

/// Translucent dark used for badges drawn on top of pictures.
pub fn scrim(alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(0x0D, 0x0E, 0x12, (alpha * 255.0) as u8)
}

// ------------------------------------------------------------------ fonts

const INTER: &[u8] = include_bytes!("../assets/fonts/Inter.ttf");
const GROTESK: &[u8] = include_bytes!("../assets/fonts/SpaceGrotesk.ttf");
const PHOSPHOR: &[u8] = include_bytes!("../assets/fonts/Phosphor.ttf");
const PHOSPHOR_FILL: &[u8] = include_bytes!("../assets/fonts/PhosphorFill.ttf");
const PHOSPHOR_BOLD: &[u8] = include_bytes!("../assets/fonts/PhosphorBold.ttf");

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}
pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}
pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}
/// Bold icon glyphs (navigation rail).
pub fn icon_bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icon_bold".into()))
}
/// Filled icon glyphs (same code points as the outline set).
pub fn icon_fill(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icon_fill".into()))
}

fn weighted(data: &'static [u8], wght: f32) -> Arc<FontData> {
    Arc::new(FontData::from_static(data).tweak(FontTweak { coords: VariationCoords::new([(b"wght", wght)]), ..Default::default() }))
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert("inter".into(), weighted(INTER, 400.0));
    fonts.font_data.insert("inter_medium".into(), weighted(INTER, 500.0));
    fonts.font_data.insert("inter_semibold".into(), weighted(INTER, 600.0));
    fonts.font_data.insert("grotesk".into(), weighted(GROTESK, 600.0));
    fonts.font_data.insert(
        "phosphor".into(),
        Arc::new(FontData::from_static(PHOSPHOR).tweak(FontTweak { y_offset_factor: 0.12, ..Default::default() })),
    );
    fonts.font_data.insert(
        "phosphor_fill".into(),
        Arc::new(FontData::from_static(PHOSPHOR_FILL).tweak(FontTweak { y_offset_factor: 0.12, ..Default::default() })),
    );
    fonts.font_data.insert(
        "phosphor_bold".into(),
        Arc::new(FontData::from_static(PHOSPHOR_BOLD).tweak(FontTweak { y_offset_factor: 0.12, ..Default::default() })),
    );
    // Every family falls back to egui's default fonts (symbols) and to the icon font.
    let defaults = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let with = |first: &str| {
        let mut v = vec![first.to_string(), "phosphor".to_string()];
        v.extend(defaults.iter().cloned());
        v
    };
    fonts.families.insert(FontFamily::Proportional, with("inter"));
    fonts.families.insert(FontFamily::Name("medium".into()), with("inter_medium"));
    fonts.families.insert(FontFamily::Name("semibold".into()), with("inter_semibold"));
    fonts.families.insert(FontFamily::Name("display".into()), with("grotesk"));
    fonts.families.insert(FontFamily::Name("icon_fill".into()), with("phosphor_fill"));
    fonts.families.insert(FontFamily::Name("icon_bold".into()), with("phosphor_bold"));
    if let Some(m) = fonts.families.get_mut(&FontFamily::Monospace) {
        m.push("phosphor".into());
    }
    ctx.set_fonts(fonts);

    ctx.all_styles_mut(|style| {
        use egui::TextStyle as T;
        style.text_styles = [
            (T::Heading, display(20.0)),
            (T::Body, regular(14.0)),
            (T::Button, regular(14.0)),
            (T::Small, regular(12.0)),
            (T::Monospace, mono(13.0)),
        ]
        .into();
        let s = &mut style.spacing;
        s.item_spacing = egui::vec2(8.0, 8.0);
        s.button_padding = egui::vec2(12.0, 6.0);
        s.interact_size = egui::vec2(40.0, 30.0);
        s.slider_rail_height = 6.0;
        s.combo_height = 300.0;

        let v = &mut style.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = SURFACE2;
        v.window_stroke = Stroke::new(1.0, BORDER2);
        v.window_corner_radius = CornerRadius::same(14);
        v.menu_corner_radius = CornerRadius::same(10);
        v.window_shadow = egui::Shadow { offset: [0, 12], blur: 32, spread: 0, color: Color32::from_black_alpha(110) };
        v.popup_shadow = egui::Shadow { offset: [0, 8], blur: 20, spread: 0, color: Color32::from_black_alpha(90) };
        v.faint_bg_color = SURFACE;
        v.extreme_bg_color = Color32::from_rgb(0x11, 0x13, 0x18);
        v.text_edit_bg_color = Some(SURFACE);
        v.override_text_color = None;
        v.hyperlink_color = BLUE;
        v.warn_fg_color = AMBER;
        v.error_fg_color = RED_TEXT;
        v.selection.bg_fill = RED;
        v.selection.stroke = Stroke::new(1.5, Color32::WHITE);
        v.slider_trailing_fill = true;

        let w = &mut v.widgets;
        let radius = CornerRadius::same(8);
        w.noninteractive.bg_fill = SURFACE;
        w.noninteractive.weak_bg_fill = SURFACE;
        w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        w.noninteractive.corner_radius = radius;
        for (wv, fill, stroke_col) in [
            (&mut w.inactive, RAISED, Color32::TRANSPARENT),
            (&mut w.hovered, RAISED_HOVER, BORDER2),
            (&mut w.active, Color32::from_rgb(0x3A, 0x3F, 0x4A), BORDER2),
            (&mut w.open, RAISED, BORDER2),
        ] {
            wv.bg_fill = fill;
            wv.weak_bg_fill = fill;
            wv.bg_stroke = Stroke::new(1.0, stroke_col);
            wv.fg_stroke = Stroke::new(1.5, TEXT);
            wv.corner_radius = radius;
            wv.expansion = 0.0;
        }
        w.inactive.fg_stroke = Stroke::new(1.5, Color32::from_rgb(0xD8, 0xDC, 0xE3));
    });
}

// ------------------------------------------------------------------ icons (Phosphor)

#[allow(dead_code)]
pub mod icon {
    pub const DOWNLOAD: &str = "\u{e20c}";
    pub const RECORD: &str = "\u{e3ee}";
    pub const STOP: &str = "\u{e46c}";
    pub const SCISSORS: &str = "\u{eae0}";
    pub const PLAY: &str = "\u{e3d0}";
    pub const PAUSE: &str = "\u{e39e}";
    pub const SEARCH: &str = "\u{e30c}";
    pub const SORT: &str = "\u{e446}";
    pub const MERGE: &str = "\u{ed3e}";
    pub const TRASH: &str = "\u{e4a6}";
    pub const CHECK: &str = "\u{e182}";
    pub const CHECK_CIRCLE: &str = "\u{e184}";
    pub const BACK: &str = "\u{e138}";
    pub const UNDO: &str = "\u{e038}";
    pub const REDO: &str = "\u{e036}";
    pub const EXPORT: &str = "\u{eaf0}";
    pub const SPEAKER: &str = "\u{e44a}";
    pub const SPEAKER_X: &str = "\u{e45c}";
    pub const GEAR: &str = "\u{e270}";
    pub const FILM: &str = "\u{e792}";
    pub const FOLDER: &str = "\u{e256}";
    pub const REFRESH: &str = "\u{e094}";
    pub const PLUS: &str = "\u{e3d4}";
    pub const X: &str = "\u{e4f6}";
    pub const MONITOR: &str = "\u{e32e}";
    pub const MIC: &str = "\u{e326}";
    pub const KEYBOARD: &str = "\u{e2d8}";
    pub const WINDOW: &str = "\u{e5da}";
    pub const WARNING: &str = "\u{e4e0}";
    pub const INFO: &str = "\u{e2ce}";
    pub const COPY: &str = "\u{e1ca}";
    pub const OPEN: &str = "\u{e5de}";
    pub const SLIDERS: &str = "\u{e434}";
    pub const CLOCK: &str = "\u{e19a}";
    pub const UPLOAD: &str = "\u{e4c0}";
    pub const TRIM_START: &str = "\u{e062}";
    pub const TRIM_END: &str = "\u{e064}";
    pub const LIST: &str = "\u{e2f0}";
    pub const VIDEO: &str = "\u{e4da}";
    pub const LIGHTNING: &str = "\u{e2de}";
    pub const PENCIL: &str = "\u{e3b4}";
    /// Navigation rail (bold / fill sets).
    pub const NAV_RECORD: &str = "\u{e32e}";
    pub const NAV_CLIPS: &str = "\u{e8c2}";
    pub const NAV_SETTINGS: &str = "\u{e272}";
}

// ------------------------------------------------------------------ building blocks

/// A rounded surface card.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(SURFACE)
        .corner_radius(16)
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn card_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(display(16.0)).color(TEXT));
}

/// Muted label on the left, value on the right.
pub fn kv(ui: &mut Ui, key: &str, value: impl Into<RichText>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).color(MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(value.into());
        });
    });
}

/// Small rounded badge. `dot` draws a coloured dot before the text.
pub fn pill(ui: &mut Ui, text: &str, fg: Color32, bg: Color32, dot: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), semibold(13.0), fg);
    let dot_w = if dot { 15.0 } else { 0.0 };
    let size = egui::vec2(galley.size().x + dot_w + 24.0, galley.size().y + 10.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, rect.height() / 2.0, bg);
    let mut x = rect.left() + 12.0;
    if dot {
        ui.painter().circle_filled(egui::pos2(x + 4.0, rect.center().y), 4.0, fg);
        x += dot_w;
    }
    ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
    resp
}

/// Text badge drawn on top of an image at `pos` (anchored by `align`).
pub fn overlay_badge(ui: &Ui, pos: Pos2, align: egui::Align2, text: &str, font: FontId, color: Color32) -> Rect {
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, color);
    let size = galley.size() + egui::vec2(16.0, 8.0);
    let rect = align.anchor_size(pos, size);
    ui.painter().rect_filled(rect, 7.0, scrim(0.8));
    ui.painter().galley(rect.min + egui::vec2(8.0, 4.0), galley, color);
    rect
}

/// The Clipr logo: red rounded square with a white "record" dot.
pub fn logo(ui: &mut Ui, size: f32) -> Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter().rect_filled(r, size * 0.28, RED);
    ui.painter().circle_filled(r.center(), size * 0.18, Color32::WHITE);
    resp
}

/// Segmented control (tabs / mutually exclusive options) on a dark track.
/// Returns true when the value changed.
pub fn segmented<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, String)]) -> bool {
    segmented_with(ui, value, options, SURFACE)
}

/// Segmented control for use inside a card (darker track).
pub fn segmented_on_card<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, String)]) -> bool {
    segmented_with(ui, value, options, BG)
}

fn segmented_with<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, String)], track: Color32) -> bool {
    let mut changed = false;
    egui::Frame::new().fill(track).corner_radius(10).inner_margin(Margin::same(4)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (v, label) in options {
                let on = *value == *v;
                if seg_button(ui, label, on).clicked() && !on {
                    *value = v.clone();
                    changed = true;
                }
            }
        });
    });
    changed
}

/// One segment of a segmented control.
pub fn seg_button(ui: &mut Ui, label: &str, on: bool) -> Response {
    let font = if on { semibold(13.5) } else { medium(13.5) };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, if on { TEXT } else { MUTED });
    let size = galley.size() + egui::vec2(24.0, 14.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if on {
        RAISED
    } else if resp.hovered() {
        SURFACE2
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 7.0, fill);
    let col = if on || resp.hovered() { TEXT } else { MUTED };
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, col);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Light grey on dark: the main safe action.
    Light,
    /// Red: recording / export.
    Red,
    /// Outlined dark.
    Dark,
    /// Plain raised grey.
    Grey,
}

fn kind_colors(kind: Kind, hovered: bool, enabled: bool) -> (Color32, Color32, Color32, Stroke) {
    // (fill, text, sub-text, stroke)
    let (fill, text, sub, stroke) = match kind {
        Kind::Light => (if hovered { Color32::WHITE } else { TEXT }, BG, Color32::from_rgb(0x3F, 0x44, 0x50), Stroke::NONE),
        Kind::Red => (if hovered { RED_HOVER } else { RED }, Color32::WHITE, Color32::WHITE, Stroke::NONE),
        Kind::Dark => (
            if hovered { SURFACE2 } else { SURFACE },
            TEXT,
            MUTED,
            Stroke::new(1.0, if hovered { Color32::from_rgb(0x3A, 0x3F, 0x4A) } else { BORDER2 }),
        ),
        Kind::Grey => (if hovered { RAISED_HOVER } else { RAISED }, TEXT, MUTED, Stroke::NONE),
    };
    if enabled {
        (fill, text, sub, stroke)
    } else {
        (SURFACE, Color32::from_rgb(0x5C, 0x62, 0x6E), Color32::from_rgb(0x4A, 0x4F, 0x5A), Stroke::new(1.0, BORDER))
    }
}

/// Big action tile: icon, label, hotkey underneath.
pub fn action_tile(ui: &mut Ui, width: f32, icon_glyph: &str, label: &str, hotkey: &str, kind: Kind, enabled: bool) -> Response {
    let size = egui::vec2(width, 104.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let (fill, text, sub, stroke) = kind_colors(kind, enabled && resp.hovered(), enabled);
    let p = ui.painter();
    p.rect(rect, 14.0, fill, stroke, egui::StrokeKind::Inside);
    let x = rect.left() + 18.0;
    p.text(egui::pos2(x, rect.top() + 18.0), egui::Align2::LEFT_TOP, icon_glyph, regular(22.0), text);
    p.text(egui::pos2(x, rect.top() + 52.0), egui::Align2::LEFT_TOP, label, semibold(16.0), text);
    p.text(
        egui::pos2(x, rect.top() + 76.0),
        egui::Align2::LEFT_TOP,
        if hotkey.is_empty() { "No hotkey" } else { hotkey },
        medium(12.0),
        sub,
    );
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// Text button with an optional leading icon.
pub fn button(ui: &mut Ui, icon_glyph: Option<&str>, label: &str, kind: Kind, enabled: bool) -> Response {
    let text = match icon_glyph {
        Some(i) if !label.is_empty() => format!("{i}  {label}"),
        Some(i) => i.to_string(),
        None => label.to_string(),
    };
    let font = semibold(14.0);
    let galley = ui.painter().layout_no_wrap(text, font, TEXT);
    let h = 36.0;
    let pad = if label.is_empty() { (h - galley.size().x) / 2.0 } else { 14.0 };
    let size = egui::vec2((galley.size().x + pad * 2.0).max(h), h);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let (fill, col, _, stroke) = kind_colors(kind, enabled && resp.hovered(), enabled);
    ui.painter().rect(rect, 10.0, fill, stroke, egui::StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, col);
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// Square icon-only button with a tooltip.
pub fn icon_button(ui: &mut Ui, icon_glyph: &str, tooltip: &str, kind: Kind, enabled: bool) -> Response {
    button(ui, Some(icon_glyph), "", kind, enabled).on_hover_text(tooltip)
}

/// Thin level bar (audio meters, volume).
pub fn bar(ui: &mut Ui, frac: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3.0, BORDER);
    let w = rect.width() * frac.clamp(0.0, 1.0);
    if w > 0.5 {
        ui.painter().rect_filled(Rect::from_min_size(rect.min, egui::vec2(w.max(6.0), rect.height())), 3.0, color);
    }
}

/// Dark placeholder box with an icon and a line of text in the middle.
pub fn empty_state(ui: &Ui, rect: Rect, icon_glyph: &str, line: &str) {
    let p = ui.painter();
    p.text(
        rect.center() - egui::vec2(0.0, 14.0),
        egui::Align2::CENTER_CENTER,
        icon_glyph,
        regular(34.0),
        Color32::from_rgb(0x4A, 0x4F, 0x5A),
    );
    p.text(rect.center() + egui::vec2(0.0, 18.0), egui::Align2::CENTER_CENTER, line, regular(14.0), MUTED);
}
