//! The shared look, plus the colors programs ask for by number.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use eframe::egui::Color32;
pub use neonshell_ui::*;

/// Resolves a cell color, preferring any palette override the running program has set.
pub fn resolve(color: Color, overrides: &Colors) -> Color32 {
    let index = match color {
        Color::Spec(rgb) => return from_rgb(rgb),
        Color::Named(name) => name as usize,
        Color::Indexed(index) => usize::from(index),
    };
    overrides[index].map_or_else(|| palette(index), from_rgb)
}

pub fn palette(index: usize) -> Color32 {
    const DIM_START: usize = NamedColor::DimBlack as usize;
    const DIM_END: usize = NamedColor::DimWhite as usize;
    let cube = |level: usize| if level == 0 { 0 } else { (55 + level * 40) as u8 };
    match index {
        0..16 => current().ansi[index],
        16..232 => {
            let i = index - 16;
            Color32::from_rgb(cube(i / 36), cube(i / 6 % 6), cube(i % 6))
        }
        232..256 => Color32::from_gray((8 + (index - 232) * 10) as u8),
        DIM_START..=DIM_END => dim(current().ansi[index - DIM_START]),
        _ if index == NamedColor::Background as usize => current().background,
        _ if index == NamedColor::Cursor as usize => current().accent,
        _ if index == NamedColor::DimForeground as usize => dim(current().foreground),
        _ => current().foreground,
    }
}

pub fn to_rgb(color: Color32) -> Rgb {
    Rgb { r: color.r(), g: color.g(), b: color.b() }
}

fn from_rgb(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.r, rgb.g, rgb.b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_palette_matches_xterm() {
        assert_eq!(palette(16), Color32::from_rgb(0, 0, 0));
        assert_eq!(palette(208), Color32::from_rgb(255, 135, 0));
        assert_eq!(palette(231), Color32::from_rgb(255, 255, 255));
        assert_eq!(palette(255), Color32::from_gray(238));
    }
}
