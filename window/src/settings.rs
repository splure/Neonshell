//! User preferences and the file they are kept in.

use std::fmt::Write;
use std::path::PathBuf;
use std::{fs, io};

use crate::theme;

const FILE_NAME: &str = ".neonshell_settings";
pub const DEFAULT_TEXT_SIZE: u8 = 14;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cursor {
    Bar,
    Block,
    Underline,
}

/// What Discord shows. Never the command, which may hold passwords.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Discord {
    Off,
    App,
    Folder,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// An index into `theme::PALETTES`.
    pub theme: usize,
    pub text_size: u8,
    pub cursor: Cursor,
    pub scrollback: usize,
    /// Whether a new tab opens in the current tab's folder rather than the home folder.
    pub keep_folder: bool,
    pub discord: Discord,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: 0,
            text_size: DEFAULT_TEXT_SIZE,
            cursor: Cursor::Bar,
            scrollback: 10_000,
            keep_folder: true,
            discord: Discord::Off,
        }
    }
}

impl Settings {
    pub const CURSORS: [(Cursor, &str); 3] =
        [(Cursor::Bar, "Bar"), (Cursor::Block, "Block"), (Cursor::Underline, "Underline")];
    pub const SCROLLBACKS: [(usize, &str); 3] =
        [(1_000, "1,000"), (10_000, "10,000"), (100_000, "100,000")];
    pub const FOLDERS: [(bool, &str); 2] = [(true, "Same folder"), (false, "Home")];
    pub const DISCORD: [(Discord, &str); 3] =
        [(Discord::Off, "Off"), (Discord::App, "App only"), (Discord::Folder, "App + folder")];

    pub fn load() -> Self {
        let text = path().and_then(|path| fs::read_to_string(path).ok());
        text.map_or_else(Self::default, |text| Self::parse(&text))
    }

    pub fn save(&self) -> io::Result<()> {
        let path = path().ok_or_else(|| io::Error::other("no home folder"))?;
        fs::write(path, self.to_text())
    }

    pub fn change_text_size(&mut self, by: i8) {
        self.text_size = self.text_size.saturating_add_signed(by).clamp(8, 32);
    }

    /// Lines that are missing or make no sense keep their default.
    fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let value = value.trim();
            match key.trim() {
                "theme" => {
                    if let Some(i) = theme::PALETTES.iter().position(|p| p.name == value) {
                        settings.theme = i;
                    }
                }
                "text_size" => {
                    if let Ok(size) = value.parse() {
                        settings.text_size = size;
                        settings.change_text_size(0);
                    }
                }
                "cursor" => {
                    if let Some((cursor, _)) = Self::CURSORS.iter().find(|(_, name)| *name == value) {
                        settings.cursor = *cursor;
                    }
                }
                "scrollback" => {
                    if let Ok(lines) = value.parse::<usize>() {
                        settings.scrollback = lines.min(100_000);
                    }
                }
                "discord" => {
                    if let Some((show, _)) = Self::DISCORD.iter().find(|(_, name)| *name == value) {
                        settings.discord = *show;
                    }
                }
                "keep_folder" => settings.keep_folder = value != "false",
                _ => {}
            }
        }
        settings
    }

    fn to_text(&self) -> String {
        let mut text = String::new();
        let cursor = Self::CURSORS.iter().find(|(c, _)| *c == self.cursor).map_or("", |(_, n)| n);
        let _ = writeln!(text, "theme = {}", theme::PALETTES[self.theme].name);
        let _ = writeln!(text, "text_size = {}", self.text_size);
        let _ = writeln!(text, "cursor = {cursor}");
        let _ = writeln!(text, "scrollback = {}", self.scrollback);
        let _ = writeln!(text, "keep_folder = {}", self.keep_folder);
        let discord = Self::DISCORD.iter().find(|(d, _)| *d == self.discord).map_or("", |(_, n)| n);
        let _ = writeln!(text, "discord = {discord}");
        text
    }
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

fn path() -> Option<PathBuf> {
    home().map(|home| home.join(FILE_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_settings_load_again() {
        let settings = Settings {
            theme: 2,
            text_size: 18,
            cursor: Cursor::Block,
            scrollback: 1_000,
            keep_folder: false,
            discord: Discord::Folder,
        };
        assert_eq!(Settings::parse(&settings.to_text()), settings);
    }

    #[test]
    fn bad_lines_keep_their_default() {
        let text = "theme = Nope\ntext_size = big\ncursor\nscrollback = -1\nwhat = 1\n";
        assert_eq!(Settings::parse(text), Settings::default());
        assert_eq!(Settings::parse("text_size = 200").text_size, 32);
    }
}
