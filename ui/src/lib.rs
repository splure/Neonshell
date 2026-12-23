//! The look shared by the window and the installer: every color, size and font.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eframe::egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, Theme, vec2,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub struct Palette {
    pub name: &'static str,
    pub light: bool,
    pub background: Color32,
    /// The active tab and the settings panel.
    pub raised: Color32,
    pub selection: Color32,
    pub foreground: Color32,
    pub accent: Color32,
    /// Black, red, green, yellow, blue, magenta, cyan, white, then the bright versions.
    pub ansi: [Color32; 16],
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

#[rustfmt::skip]
pub static PALETTES: [Palette; 3] = [
    Palette {
        name: "Graphite",
        light: false,
        background: hex(0x18191c),
        raised: hex(0x24262a),
        selection: hex(0x343e40),
        foreground: hex(0xd6d8de),
        accent: hex(0x78bea0),
        ansi: [
            hex(0x2c2e33), hex(0xe27070), hex(0x86be7e), hex(0xd9b46c),
            hex(0x72a0e0), hex(0xbe8cd0), hex(0x6eb8c0), hex(0xbec1c8),
            hex(0x70747e), hex(0xf08a8a), hex(0xa0d496), hex(0xeaca88),
            hex(0x90b8f0), hex(0xd2a6e2), hex(0x8cd0d6), hex(0xeceef2),
        ],
    },
    Palette {
        name: "Neon",
        light: false,
        background: hex(0x0c0e14),
        raised: hex(0x191d28),
        selection: hex(0x243a4a),
        foreground: hex(0xd8e0ec),
        accent: hex(0x2ee6c8),
        ansi: [
            hex(0x222736), hex(0xff5c7a), hex(0x4eec8c), hex(0xffd152),
            hex(0x56a0ff), hex(0xf06ce0), hex(0x36dcf0), hex(0xbcc6d6),
            hex(0x6c788e), hex(0xff8a9e), hex(0x8cf8b4), hex(0xffe28a),
            hex(0x8cc0ff), hex(0xf89cec), hex(0x82ecf8), hex(0xf2f6fc),
        ],
    },
    // The whites are dark here, since programs use them as text colors.
    Palette {
        name: "Light",
        light: true,
        background: hex(0xf8f8f6),
        raised: hex(0xe9e9e5),
        selection: hex(0xcfe0da),
        foreground: hex(0x2c2e34),
        accent: hex(0x1c7a5c),
        ansi: [
            hex(0x2c2e34), hex(0xb83238), hex(0x34782c), hex(0x8c6200),
            hex(0x2a62b8), hex(0x8c3ea4), hex(0x0e7480), hex(0x5a5e68),
            hex(0x7a7e88), hex(0xc8484c), hex(0x428a38), hex(0x9c7010),
            hex(0x3c74cc), hex(0x9e50b6), hex(0x1e8490), hex(0x1c1e22),
        ],
    },
];

/// Global because the terminal's reader thread also answers questions about colors.
static CURRENT: AtomicUsize = AtomicUsize::new(0);

pub fn current() -> &'static Palette {
    &PALETTES[CURRENT.load(Ordering::Relaxed)]
}

pub const PADDING: f32 = 16.0;
pub const GAP: f32 = 8.0;
pub const RADIUS: f32 = 6.0;
pub const TAB_ROW: f32 = 40.0;
pub const TAB_HEIGHT: f32 = 28.0;
pub const TAB_WIDTH: f32 = 184.0;
pub const PANEL_WIDTH: f32 = 304.0;
pub const UI_TEXT: f32 = 12.5;
pub const CURSOR_WIDTH: f32 = 2.0;
pub const WINDOW_SIZE: [f32; 2] = [920.0, 580.0];

/// Switches the palette, including the look of the settings controls.
pub fn apply(ctx: &Context, index: usize) {
    CURRENT.store(index, Ordering::Relaxed);
    let colors = current();
    ctx.set_theme(if colors.light { Theme::Light } else { Theme::Dark });
    ctx.all_styles_mut(|style| {
        for font in style.text_styles.values_mut() {
            *font = ui_font();
        }
        style.spacing.item_spacing = vec2(GAP / 2.0, GAP);
        style.spacing.button_padding = vec2(GAP, GAP / 2.0);
        style.interaction.selectable_labels = false;
        let visuals = &mut style.visuals;
        visuals.window_fill = colors.raised;
        visuals.panel_fill = colors.background;
        visuals.extreme_bg_color = colors.background;
        visuals.text_edit_bg_color = None;
        visuals.window_stroke = Stroke::NONE;
        visuals.selection.bg_fill = colors.selection;
        visuals.selection.stroke.color = colors.accent;
        let widgets = &mut visuals.widgets;
        for (state, fill, text) in [
            (&mut widgets.noninteractive, colors.raised, colors.foreground),
            (&mut widgets.inactive, colors.background, colors.foreground),
            (&mut widgets.hovered, colors.selection, colors.foreground),
            (&mut widgets.active, colors.selection, colors.accent),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke.color = text;
            state.corner_radius = CornerRadius::same(RADIUS as u8);
            state.expansion = 0.0;
        }
    });
}

const FACES: [(&str, &[u8]); 4] = [
    ("regular", include_bytes!("../../window/assets/JetBrainsMono-Regular.ttf")),
    ("bold", include_bytes!("../../window/assets/JetBrainsMono-Bold.ttf")),
    ("italic", include_bytes!("../../window/assets/JetBrainsMono-Italic.ttf")),
    ("bold-italic", include_bytes!("../../window/assets/JetBrainsMono-BoldItalic.ttf")),
];

pub fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let fallbacks = fonts.families[&FontFamily::Monospace].clone();
    for (name, bytes) in FACES {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
        let mut family = vec![name.to_string()];
        family.extend(fallbacks.iter().cloned());
        fonts.families.insert(FontFamily::Name(name.into()), family);
    }
    ctx.set_fonts(fonts);
}

pub fn ui_font() -> FontId {
    font(UI_TEXT, false, false)
}

pub fn font(size: f32, bold: bool, italic: bool) -> FontId {
    let name = FACES[usize::from(bold) + 2 * usize::from(italic)].0;
    FontId::new(size, FontFamily::Name(name.into()))
}

pub fn dim(color: Color32) -> Color32 {
    color.lerp_to_gamma(current().background, 0.4)
}

/// Paints the system title bar in the terminal's own color, so the window is one surface.
pub fn blend_title_bar(window: &impl HasWindowHandle) {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DwmSetWindowAttribute,
    };
    let Ok(handle) = window.window_handle() else { return };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
    let colors = current();
    let bgr = |c: Color32| u32::from_le_bytes([c.r(), c.g(), c.b(), 0]);
    let attributes = [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(!colors.light)),
        (DWMWA_CAPTION_COLOR, bgr(colors.background)),
        (DWMWA_BORDER_COLOR, bgr(colors.background)),
        (DWMWA_TEXT_COLOR, bgr(colors.foreground)),
    ];
    for (attribute, value) in attributes {
        // SAFETY: the window is alive and `value` is the 4 bytes each attribute expects.
        // Windows 10 rejects the colors, which just leaves the default title bar.
        unsafe {
            DwmSetWindowAttribute(handle.hwnd.get() as _, attribute as u32, (&raw const value).cast(), 4)
        };
    }
}
