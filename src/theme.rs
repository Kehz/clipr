//! Kept's look: colours, fonts (Inter + Space Grotesk), Phosphor icons and the small custom
//! widgets the screens are built from.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Pos2, Rect, Response, RichText, Sense, Stroke, Ui,
    Vec2, epaint::text::FontTweak, epaint::text::VariationCoords,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

// ------------------------------------------------------------------ colours
//
// The dark themes with a hue share the same steps of lightness and strength, so they feel
// related. Slate and Graphite are plain grays, like a code editor's. The accent also means "all
// good"; red is kept for recording, deleting and errors.

macro_rules! palette {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
        struct Palette { dark: bool, $($name: Color32),* }
        $($(#[$doc])* pub fn $name() -> Color32 { current().$name })*
    };
}

palette! {
    /// The window.
    bg,
    /// Cards and the navigation rail.
    surface,
    /// Tracks and text boxes on a card.
    input,
    /// Dialogs, menus and hovered cards.
    surface2,
    /// Buttons and selected tabs.
    raised,
    raised_hover,
    border,
    border2,
    /// Pressed buttons, and the outline of hovered ones.
    pressed,
    /// Placeholder icons and disabled text.
    disabled,
    text,
    muted,
    subtle,
    /// The main action, selections, sliders, "all good" messages and the logo.
    accent,
    accent_hover,
    /// Text and icons on `accent`.
    on_accent,
    /// Red: a running recording, deleting and errors. Close to the same in every theme.
    red,
    red_text,
    /// Red behind white text.
    red_fill,
    red_fill_hover,
    /// Warnings, such as a muted microphone.
    amber,
    blue,
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String")]
pub enum Theme {
    #[default]
    Petrol,
    Ember,
    Moss,
    Dusk,
    Slate,
    Graphite,
    Daylight,
}

impl Theme {
    pub const ALL: [Theme; 7] = [Theme::Petrol, Theme::Ember, Theme::Moss, Theme::Dusk, Theme::Slate, Theme::Graphite, Theme::Daylight];

    pub fn name(self) -> &'static str {
        match self {
            Theme::Petrol => "Petrol",
            Theme::Ember => "Ember",
            Theme::Moss => "Moss",
            Theme::Dusk => "Dusk",
            Theme::Slate => "Slate",
            Theme::Graphite => "Graphite",
            Theme::Daylight => "Daylight",
        }
    }

    fn palette(self) -> &'static Palette {
        &PALETTES[self as usize]
    }
}

/// A name this version doesn't know becomes the default, instead of failing the whole settings file.
impl From<String> for Theme {
    fn from(name: String) -> Self {
        Theme::ALL.into_iter().find(|t| t.name() == name).unwrap_or_default()
    }
}

/// In the order of `Theme`.
static PALETTES: [Palette; 7] = [
    // Petrol
    Palette {
        dark: true,
        bg: hex(0x081416),
        surface: hex(0x102023),
        input: hex(0x0C1A1C),
        surface2: hex(0x15292D),
        raised: hex(0x1A3237),
        raised_hover: hex(0x244147),
        border: hex(0x162A2E),
        border2: hex(0x254248),
        pressed: hex(0x2F5157),
        disabled: hex(0x587176),
        text: hex(0xE6F1F3),
        muted: hex(0x94ADB2),
        subtle: hex(0xC1D1D4),
        accent: hex(0x7EDFD2),
        accent_hover: hex(0xA3EDE3),
        on_accent: hex(0x061F1C),
        red: hex(0xFF5F57),
        red_text: hex(0xFF867F),
        red_fill: hex(0xD5322F),
        red_fill_hover: hex(0xE04541),
        amber: hex(0xEBCF7A),
        blue: hex(0x8ABCFF),
    },
    // Ember
    Palette {
        dark: true,
        bg: hex(0x171009),
        surface: hex(0x251B12),
        input: hex(0x1E150E),
        surface2: hex(0x2F2218),
        raised: hex(0x392A1E),
        raised_hover: hex(0x4A3828),
        border: hex(0x302419),
        border2: hex(0x4B3929),
        pressed: hex(0x5B4633),
        disabled: hex(0x79685A),
        text: hex(0xF5EDE6),
        muted: hex(0xB6A496),
        subtle: hex(0xD7CBC2),
        accent: hex(0xF4BF87),
        accent_hover: hex(0xFED4A7),
        on_accent: hex(0x241809),
        red: hex(0xFF5F57),
        red_text: hex(0xFF867F),
        red_fill: hex(0xD5322F),
        red_fill_hover: hex(0xE04541),
        amber: hex(0xEBCF7A),
        blue: hex(0x8ABCFF),
    },
    // Moss
    Palette {
        dark: true,
        bg: hex(0x0C140D),
        surface: hex(0x162017),
        input: hex(0x111A12),
        surface2: hex(0x1C291E),
        raised: hex(0x233226),
        raised_hover: hex(0x2E4132),
        border: hex(0x1D2A1F),
        border2: hex(0x2F4333),
        pressed: hex(0x3A513F),
        disabled: hex(0x607163),
        text: hex(0xE9F1EA),
        muted: hex(0x9BAD9E),
        subtle: hex(0xC6D1C8),
        accent: hex(0xB0D8A2),
        accent_hover: hex(0xC7E8BC),
        on_accent: hex(0x131E0F),
        red: hex(0xFF5F57),
        red_text: hex(0xFF867F),
        red_fill: hex(0xD5322F),
        red_fill_hover: hex(0xE04541),
        amber: hex(0xEBCF7A),
        blue: hex(0x8ABCFF),
    },
    // Dusk
    Palette {
        dark: true,
        bg: hex(0x111019),
        surface: hex(0x1C1B27),
        input: hex(0x171620),
        surface2: hex(0x242332),
        raised: hex(0x2D2B3D),
        raised_hover: hex(0x3B394E),
        border: hex(0x262433),
        border2: hex(0x3C3A50),
        pressed: hex(0x494760),
        disabled: hex(0x6A697D),
        text: hex(0xEEEDF6),
        muted: hex(0xA6A5B9),
        subtle: hex(0xCDCCD9),
        accent: hex(0xC2B6F9),
        accent_hover: hex(0xD3CBFE),
        on_accent: hex(0x1B1828),
        red: hex(0xFF5F57),
        red_text: hex(0xFF867F),
        red_fill: hex(0xD5322F),
        red_fill_hover: hex(0xE04541),
        amber: hex(0xEBCF7A),
        blue: hex(0x8ABCFF),
    },
    // Slate
    Palette {
        dark: true,
        bg: hex(0x2B2B2B),
        surface: hex(0x353535),
        input: hex(0x2F2F2F),
        surface2: hex(0x3E3E3E),
        raised: hex(0x494949),
        raised_hover: hex(0x575757),
        border: hex(0x404040),
        border2: hex(0x595959),
        pressed: hex(0x666666),
        disabled: hex(0x858585),
        text: hex(0xF0F0F0),
        muted: hex(0xBABABA),
        subtle: hex(0xD8D8D8),
        accent: hex(0x8CC0F8),
        accent_hover: hex(0xAFD4FB),
        on_accent: hex(0x0B1A2B),
        red: hex(0xFF5F57),
        red_text: hex(0xFF867F),
        red_fill: hex(0xD5322F),
        red_fill_hover: hex(0xE04541),
        amber: hex(0xEBCF7A),
        blue: hex(0x8ABCFF),
    },
    // Graphite
    Palette {
        dark: true,
        bg: hex(0x181818),
        surface: hex(0x212121),
        input: hex(0x1B1B1B),
        surface2: hex(0x2A2A2A),
        raised: hex(0x333333),
        raised_hover: hex(0x414141),
        border: hex(0x2B2B2B),
        border2: hex(0x434343),
        pressed: hex(0x505050),
        disabled: hex(0x707070),
        text: hex(0xECECEC),
        muted: hex(0xA6A6A6),
        subtle: hex(0xCECECE),
        accent: hex(0xD6D6D6),
        accent_hover: hex(0xF2F2F2),
        on_accent: hex(0x181818),
        red: hex(0xFF5F57),
        red_text: hex(0xFF867F),
        red_fill: hex(0xD5322F),
        red_fill_hover: hex(0xE04541),
        amber: hex(0xEBCF7A),
        blue: hex(0x8ABCFF),
    },
    // Daylight
    Palette {
        dark: false,
        bg: hex(0xECF1F2),
        surface: hex(0xFFFFFF),
        input: hex(0xF1F6F6),
        surface2: hex(0xEEF5F5),
        raised: hex(0xD4E1E2),
        raised_hover: hex(0xC7D8D9),
        border: hex(0xD5E1E1),
        border2: hex(0xB1C5C6),
        pressed: hex(0x90ABAC),
        disabled: hex(0x819799),
        text: hex(0x122527),
        muted: hex(0x476063),
        subtle: hex(0x2F474A),
        accent: hex(0x056662),
        accent_hover: hex(0x005350),
        on_accent: hex(0xFFFFFF),
        red: hex(0xC62F2B),
        red_text: hex(0xB32824),
        red_fill: hex(0xC62F2B),
        red_fill_hover: hex(0xD5433E),
        amber: hex(0x7A5600),
        blue: hex(0x1F5FBF),
    },
];

/// The theme in use, readable from any thread (the in-game pop-up draws on its own).
static CURRENT: AtomicU8 = AtomicU8::new(0);

fn current() -> &'static Palette {
    &PALETTES[CURRENT.load(Ordering::Relaxed) as usize]
}

/// The logo in the tray and on the taskbar keeps these, so it matches the program's icon.
pub const LOGO: (Color32, Color32) = (hex(0x7FE0D4), hex(0x06201E));

/// Translucent backdrop used for badges drawn on top of pictures.
pub fn scrim(alpha: f32) -> Color32 {
    let bg = bg();
    Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), (alpha * 255.0) as u8)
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

    apply(ctx, Theme::default());
}

/// Switch to `theme`: every colour changes from the next frame on.
pub fn apply(ctx: &egui::Context, theme: Theme) {
    CURRENT.store(theme as u8, Ordering::Relaxed);
    let dark = theme.palette().dark;
    // also turns the window's title bar light or dark
    ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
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
        *v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        let shade = |a: u8| Color32::from_black_alpha(if dark { a } else { a / 3 });
        v.panel_fill = bg();
        v.window_fill = surface2();
        v.window_stroke = Stroke::new(1.0, border2());
        v.window_corner_radius = CornerRadius::same(14);
        v.menu_corner_radius = CornerRadius::same(10);
        v.window_shadow = egui::Shadow { offset: [0, 12], blur: 32, spread: 0, color: shade(110) };
        v.popup_shadow = egui::Shadow { offset: [0, 8], blur: 20, spread: 0, color: shade(90) };
        v.faint_bg_color = surface();
        v.extreme_bg_color = input();
        v.text_edit_bg_color = Some(input());
        v.override_text_color = None;
        v.hyperlink_color = blue();
        v.warn_fg_color = amber();
        v.error_fg_color = red_text();
        v.selection.bg_fill = accent();
        v.selection.stroke = Stroke::new(1.5, on_accent());
        v.slider_trailing_fill = true;

        let w = &mut v.widgets;
        let radius = CornerRadius::same(8);
        w.noninteractive.bg_fill = surface();
        w.noninteractive.weak_bg_fill = surface();
        w.noninteractive.bg_stroke = Stroke::new(1.0, border());
        w.noninteractive.fg_stroke = Stroke::new(1.0, text());
        w.noninteractive.corner_radius = radius;
        for (wv, fill, stroke_col) in [
            (&mut w.inactive, raised(), Color32::TRANSPARENT),
            (&mut w.hovered, raised_hover(), border2()),
            (&mut w.active, pressed(), border2()),
            (&mut w.open, raised(), border2()),
        ] {
            wv.bg_fill = fill;
            wv.weak_bg_fill = fill;
            wv.bg_stroke = Stroke::new(1.0, stroke_col);
            wv.fg_stroke = Stroke::new(1.5, text());
            wv.corner_radius = radius;
            wv.expansion = 0.0;
        }
        w.inactive.fg_stroke = Stroke::new(1.5, text());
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
    pub const PALETTE: &str = "\u{e6c8}";
    pub const POWER: &str = "\u{e3da}";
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

/// A dialog over the dimmed window.
pub fn dialog(ui: &Ui, id: &str, add: impl FnOnce(&mut Ui)) -> egui::ModalResponse<()> {
    let frame = egui::Frame::popup(ui.style()).inner_margin(20);
    egui::Modal::new(egui::Id::unique(id)).frame(frame).show(ui.ctx(), add)
}

/// A rounded surface card.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(surface())
        .corner_radius(16)
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn card_title(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).font(display(16.0)).color(text()));
}

/// Muted label on the left, value on the right.
pub fn kv(ui: &mut Ui, key: &str, value: impl Into<RichText>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).color(muted()));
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

/// The Kept logo in the theme's colours.
pub fn logo(ui: &mut Ui, size: f32) -> Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let px = (size * ui.ctx().pixels_per_point()).round() as u32;
    // Drawn once, then again only when the theme or the display scale changes.
    type Cached = (u32, Color32, egui::TextureHandle);
    let id = egui::Id::unique("logo");
    let cached = ui.data(|d| d.get_temp::<Cached>(id)).filter(|c| (c.0, c.1) == (px, accent()));
    let (_, _, texture) = cached.unwrap_or_else(|| {
        let img = egui::ColorImage::from_rgba_unmultiplied([px as usize; 2], &crate::tray::logo_rgba(px, accent(), on_accent()));
        let new = (px, accent(), ui.ctx().load_texture("logo", img, egui::TextureOptions::LINEAR));
        ui.data_mut(|d| d.insert_temp(id, new.clone()));
        new
    });
    egui::Image::new(&texture).paint_at(ui, r);
    resp
}

/// Segmented control (tabs / mutually exclusive options) on a dark track.
/// Returns true when the value changed.
pub fn segmented<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, String)]) -> bool {
    segmented_with(ui, value, options, surface())
}

/// Segmented control for use inside a card (darker track).
pub fn segmented_on_card<T: PartialEq + Clone>(ui: &mut Ui, value: &mut T, options: &[(T, String)]) -> bool {
    segmented_with(ui, value, options, input())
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
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, Color32::PLACEHOLDER);
    let size = galley.size() + egui::vec2(24.0, 14.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if on {
        raised()
    } else if resp.hovered() {
        surface2()
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 7.0, fill);
    let col = if on || resp.hovered() { text() } else { muted() };
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, col);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Rounded filter button; `on` = this filter is active.
pub fn chip(ui: &mut Ui, label: &str, on: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), semibold(13.0), if on { on_accent() } else { subtle() });
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(galley.size().x + 28.0, 32.0), Sense::click());
    let (fill, line) = match (on, resp.hovered()) {
        (true, true) => (accent_hover(), accent_hover()),
        (true, false) => (accent(), accent()),
        (false, true) => (surface2(), pressed()),
        (false, false) => (surface(), border2()),
    };
    ui.painter().rect(rect, 16.0, fill, Stroke::new(1.0, line), egui::StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, subtle());
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Accent colour: the main safe action.
    Accent,
    /// Red: a recording that is running, and deleting.
    Red,
    /// Outlined dark.
    Dark,
    /// Outlined dark with red text: delete.
    Delete,
    /// Plain raised grey.
    Grey,
}

fn kind_colors(kind: Kind, hovered: bool, enabled: bool) -> (Color32, Color32, Color32, Stroke) {
    // (fill, text, sub-text, stroke)
    let (fill, text, sub, stroke) = match kind {
        Kind::Accent => (if hovered { accent_hover() } else { accent() }, on_accent(), on_accent(), Stroke::NONE),
        Kind::Red => (if hovered { red_fill_hover() } else { red_fill() }, Color32::WHITE, Color32::WHITE, Stroke::NONE),
        Kind::Dark => {
            (if hovered { surface2() } else { surface() }, text(), muted(), Stroke::new(1.0, if hovered { pressed() } else { border2() }))
        }
        Kind::Delete => (
            if hovered { surface2() } else { surface() },
            red_text(),
            muted(),
            Stroke::new(1.0, if hovered { pressed() } else { border2() }),
        ),
        Kind::Grey => (if hovered { raised_hover() } else { raised() }, text(), muted(), Stroke::NONE),
    };
    if enabled { (fill, text, sub, stroke) } else { (surface(), disabled(), disabled(), Stroke::new(1.0, border())) }
}

/// Big action tile: icon, then the label with the hotkey underneath. `icon_color` = None uses the text colour.
pub fn action_tile(
    ui: &mut Ui,
    width: f32,
    (icon_glyph, icon_color): (&str, Option<Color32>),
    label: &str,
    hotkey: &str,
    kind: Kind,
    enabled: bool,
) -> Response {
    let size = egui::vec2(width, 84.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let (fill, text, sub, stroke) = kind_colors(kind, enabled && resp.hovered(), enabled);
    let p = ui.painter();
    p.rect(rect, 14.0, fill, stroke, egui::StrokeKind::Inside);
    let icon_color = icon_color.filter(|_| enabled).unwrap_or(text);
    p.text(rect.left_center() + egui::vec2(20.0, 0.0), egui::Align2::LEFT_CENTER, icon_glyph, regular(24.0), icon_color);
    let x = rect.left() + 58.0;
    p.text(egui::pos2(x, rect.center().y - 11.0), egui::Align2::LEFT_CENTER, label, semibold(16.0), text);
    p.text(
        egui::pos2(x, rect.center().y + 12.0),
        egui::Align2::LEFT_CENTER,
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
    let galley = ui.painter().layout_no_wrap(text, font, Color32::PLACEHOLDER);
    let h = 36.0;
    let pad = if label.is_empty() { (h - galley.size().x) / 2.0 } else { 14.0 };
    let size = egui::vec2((galley.size().x + pad * 2.0).max(h), h);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let (fill, col, _, stroke) = kind_colors(kind, enabled && resp.hovered(), enabled);
    ui.painter().rect(rect, 10.0, fill, stroke, egui::StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, col);
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// The main action of a card: as wide as the card, a little taller.
pub fn wide_button(ui: &mut Ui, icon_glyph: &str, label: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), Sense::click());
    ui.painter().rect_filled(rect, 10.0, if resp.hovered() { accent_hover() } else { accent() });
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, format!("{icon_glyph}  {label}"), semibold(15.0), on_accent());
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Square icon-only button with a tooltip.
pub fn icon_button(ui: &mut Ui, icon_glyph: &str, tooltip: &str, kind: Kind, enabled: bool) -> Response {
    button(ui, Some(icon_glyph), "", kind, enabled).on_hover_text(tooltip)
}

/// Thin level bar (audio meters, volume).
pub fn bar(ui: &mut Ui, frac: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3.0, border());
    let w = rect.width() * frac.clamp(0.0, 1.0);
    if w > 0.5 {
        ui.painter().rect_filled(Rect::from_min_size(rect.min, egui::vec2(w.max(6.0), rect.height())), 3.0, color);
    }
}

/// Dark placeholder box with an icon and a line of text in the middle.
pub fn empty_state(ui: &Ui, rect: Rect, icon_glyph: &str, line: &str) {
    let p = ui.painter();
    p.text(rect.center() - egui::vec2(0.0, 14.0), egui::Align2::CENTER_CENTER, icon_glyph, regular(34.0), disabled());
    p.text(rect.center() + egui::vec2(0.0, 18.0), egui::Align2::CENTER_CENTER, line, regular(14.0), muted());
}

/// On/off switch.
pub fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(46.0, 26.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, enabled, *on, label));
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
    let (track, line, knob) = if *on { (accent(), accent(), on_accent()) } else { (raised(), muted(), muted()) };
    let p = ui.painter();
    p.rect(rect, 13.0, track, Stroke::new(1.0, line), egui::StrokeKind::Inside);
    p.circle_filled(egui::pos2(egui::lerp(rect.left() + 13.0..=rect.right() - 13.0, t), rect.center().y), 9.0, knob);
    if resp.has_focus() {
        p.rect_stroke(rect.expand(3.0), 16.0, Stroke::new(1.5, text()), egui::StrokeKind::Outside);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Pill with a label and an on/off switch, for the top bar. The whole pill is the button.
pub fn switch_pill(ui: &mut Ui, label: &str, on: bool, enabled: bool) -> Response {
    let (fg, bg) = match (enabled, on) {
        (false, _) => (disabled(), surface()),
        (_, true) => (accent(), accent().gamma_multiply(0.14)),
        (_, false) => (subtle(), surface()),
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), semibold(13.0), fg);
    let size = egui::vec2(galley.size().x + 66.0, 36.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, enabled, on, label));
    let line = if enabled && resp.hovered() { pressed() } else { border2() };
    let p = ui.painter();
    p.rect(rect, 18.0, bg, Stroke::new(1.0, line), egui::StrokeKind::Inside);
    p.galley(egui::pos2(rect.left() + 14.0, rect.center().y - galley.size().y / 2.0), galley, fg);
    let track = Rect::from_center_size(egui::pos2(rect.right() - 28.0, rect.center().y), egui::vec2(34.0, 20.0));
    let t = ui.ctx().animate_bool_with_time(resp.id, on, 0.12);
    p.rect_filled(track, 10.0, if on && enabled { accent() } else { pressed() });
    let knob = egui::pos2(egui::lerp(track.left() + 10.0..=track.right() - 10.0, t), track.center().y);
    p.circle_filled(knob, 7.0, if on { on_accent() } else { fg });
    if resp.has_focus() {
        p.rect_stroke(rect.expand(3.0), 21.0, Stroke::new(1.5, text()), egui::StrokeKind::Outside);
    }
    if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp }
}

/// Checkbox with an outline, so it's easy to see on a card while it's empty.
pub fn checkbox(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    ui.scope(|ui| {
        let (fill, line, tick) = if *on { (accent(), accent(), on_accent()) } else { (input(), muted(), muted()) };
        ui.spacing_mut().icon_width = 18.0;
        let w = &mut ui.visuals_mut().widgets;
        for v in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active] {
            v.bg_fill = fill;
            v.bg_stroke = Stroke::new(1.5, line);
            v.fg_stroke = Stroke::new(2.0, tick);
            v.corner_radius = CornerRadius::same(5);
        }
        ui.checkbox(on, RichText::new(label).color(text())).on_hover_cursor(egui::CursorIcon::PointingHand)
    })
    .inner
}

/// One theme in the theme picker: a tiny Kept in its colours, its name and a short description.
pub fn theme_card(ui: &mut Ui, theme: Theme, width: f32, on: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 154.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, theme.name()));
    let c = theme.palette();
    let p = ui.painter();
    let (line, thick) = match (on, resp.hovered() || resp.has_focus()) {
        (true, _) => (accent(), 2.0),
        (false, true) => (pressed(), 2.0),
        (false, false) => (raised(), 1.0),
    };
    p.rect(rect, 16.0, surface(), Stroke::new(thick, line), egui::StrokeKind::Inside);

    let r = Rect::from_min_size(rect.min + egui::vec2(11.0, 11.0), egui::vec2(width - 22.0, 104.0));
    p.rect_filled(r, 9.0, c.bg);
    let rail = CornerRadius { nw: 9, sw: 9, ne: 0, se: 0 };
    p.rect_filled(Rect::from_min_size(r.min, egui::vec2(26.0, r.height())), rail, c.surface);
    let dot = |y: f32, col: Color32| {
        p.rect_filled(Rect::from_center_size(egui::pos2(r.left() + 13.0, r.top() + y), Vec2::splat(13.0)), 4.0, col);
    };
    dot(15.0, c.accent);
    dot(35.0, c.raised);
    let inner = Rect::from_min_max(r.min + egui::vec2(36.0, 10.0), r.max - egui::vec2(10.0, 10.0));
    p.rect_filled(Rect::from_min_size(inner.min, egui::vec2(inner.width() * 0.52, 7.0)), 3.5, c.text);
    p.rect_filled(Rect::from_min_max(inner.min + egui::vec2(0.0, 15.0), inner.max - egui::vec2(0.0, 30.0)), 6.0, c.raised);
    let w = (inner.width() - 6.0) / 2.0;
    let button = |x: f32| Rect::from_min_size(egui::pos2(inner.left() + x, inner.bottom() - 22.0), egui::vec2(w, 22.0));
    p.rect_filled(button(0.0), 6.0, c.accent);
    p.rect(button(w + 6.0), 6.0, c.surface, Stroke::new(1.0, c.border2), egui::StrokeKind::Inside);
    p.circle_filled(button(w + 6.0).center(), 4.0, c.red);
    p.rect_stroke(r, 9.0, Stroke::new(1.0, c.border2), egui::StrokeKind::Inside);

    let x = rect.left() + 14.0;
    p.text(egui::pos2(x, r.bottom() + 11.0), egui::Align2::LEFT_TOP, theme.name(), semibold(15.0), text());
    if on {
        p.text(egui::pos2(rect.right() - 14.0, r.bottom() + 11.0), egui::Align2::RIGHT_TOP, icon::CHECK, regular(16.0), accent());
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How well `a` reads on `b` (WCAG contrast, 4.5 is the minimum for small text).
    fn contrast(a: Color32, b: Color32) -> f32 {
        let lum = |c: Color32| {
            let l = egui::Rgba::from(c);
            0.2126 * l.r() + 0.7152 * l.g() + 0.0722 * l.b()
        };
        let (a, b) = (lum(a), lum(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_theme_is_readable() {
        for t in Theme::ALL {
            let p = t.palette();
            for (what, fg, bg) in [
                ("text on window", p.text, p.bg),
                ("text on card", p.text, p.surface),
                ("muted on card", p.muted, p.surface),
                ("muted on window", p.muted, p.bg),
                ("text on button", p.text, p.raised),
                ("accent on card", p.accent, p.surface),
                ("text on accent", p.on_accent, p.accent),
                ("error on window", p.red_text, p.bg),
                ("white on red", Color32::WHITE, p.red_fill),
                ("warning on card", p.amber, p.surface),
            ] {
                assert!(contrast(fg, bg) >= 4.5, "{}: {what} is {:.1}", t.name(), contrast(fg, bg));
            }
        }
    }

    #[test]
    fn unknown_theme_name_keeps_the_settings() {
        assert_eq!(serde_json::from_str::<Theme>("\"Neon\"").unwrap(), Theme::Petrol);
        for t in Theme::ALL {
            assert_eq!(serde_json::from_str::<Theme>(&serde_json::to_string(&t).unwrap()).unwrap(), t);
        }
    }
}
