//! Installs Neonshell for everyone on the PC. A copy of this program is the uninstaller.
//!
//! The window runs without admin rights. The button starts this program again with
//! them, which makes the changes and reports back through its exit code.

#![windows_subsystem = "windows"]

mod install;
mod windows_api;

use std::io;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use eframe::egui::{
    self, Align, Button, Context, Layout, RichText, Ui, UiBuilder, Vec2, ViewportBuilder,
    ViewportCommand, vec2,
};
use install::{APP, Places, UNINSTALL_EXE, VERSION, WINDOW_EXE};
use neonshell_ui as theme;

const WINDOW_SIZE: [f32; 2] = [440.0, 232.0];
const TITLE_TEXT: f32 = 22.0;
const BUTTON_SIZE: Vec2 = vec2(112.0, 32.0);

const ERROR_CANCELLED: i32 = 1223;
const ERROR_SHARING_VIOLATION: i32 = 32;
/// Reported for failures that have no Windows error code.
const UNKNOWN_ERROR: i32 = 13;

fn main() -> eframe::Result {
    // Being in the installed folder would keep it from being removed.
    let _ = std::env::set_current_dir(std::env::temp_dir());
    match std::env::args().nth(1).as_deref() {
        Some("--install") => finish(Places::system().and_then(|places| {
            places.install(windows_api::make_shortcut)
        })),
        Some("--uninstall") => finish(Places::system().and_then(|places| {
            places.uninstall(windows_api::remove_running)
        })),
        _ => show_window(),
    }
}

fn finish(result: io::Result<()>) -> ! {
    windows_api::announce_path_change();
    std::process::exit(match result {
        Ok(()) => 0,
        Err(err) => err.raw_os_error().unwrap_or(UNKNOWN_ERROR),
    })
}

fn show_window() -> eframe::Result {
    let exe = std::env::current_exe().unwrap_or_default();
    let uninstalling = exe.file_name().is_some_and(|name| name.eq_ignore_ascii_case(UNINSTALL_EXE));
    let mut viewport =
        ViewportBuilder::default().with_inner_size(WINDOW_SIZE).with_resizable(false).with_maximize_button(false);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../../window/assets/icon.png")) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native(
        if uninstalling { "Uninstall Neonshell" } else { "Neonshell Setup" },
        options,
        Box::new(move |cc| {
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, 0);
            theme::blend_title_bar(cc);
            let places = Places::system()?;
            let installed = places.installed_version();
            Ok(Box::new(App { places, installed, uninstalling, state: State::Ready }))
        }),
    )
}

enum State {
    Ready,
    Working(Receiver<io::Result<u32>>),
    Done,
    Failed(String),
}

struct App {
    places: Places,
    installed: Option<String>,
    uninstalling: bool,
    state: State,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        if let State::Working(result) = &self.state
            && let Ok(result) = result.try_recv()
        {
            self.state = outcome(result);
        }

        let colors = theme::current();
        let quiet = theme::dim(colors.foreground);
        let area = ui.max_rect().shrink(theme::PADDING + theme::GAP);
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(APP).font(theme::font(TITLE_TEXT, true, false)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(VERSION).color(quiet));
                });
            });
            ui.add_space(theme::GAP);
            let (text, color) = self.message();
            ui.label(RichText::new(text).color(color.unwrap_or(colors.foreground)));
            if matches!(self.state, State::Ready) {
                ui.label(RichText::new(self.places.dir.display().to_string()).color(quiet));
            }
        });
        let row = area.with_min_y(area.max.y - BUTTON_SIZE.y);
        let layout = Layout::right_to_left(Align::Center);
        ui.scope_builder(UiBuilder::new().max_rect(row).layout(layout), |ui| self.buttons(ui));
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        theme::current().background.to_normalized_gamma_f32()
    }
}

impl App {
    fn message(&self) -> (&str, Option<egui::Color32>) {
        let text = match (&self.state, self.uninstalling) {
            (State::Ready, false) => "Installs the app and adds neonshell to PATH.",
            (State::Ready, true) => "Removes the app. Your settings and history are kept.",
            (State::Working(_), false) => "Installing...",
            (State::Working(_), true) => "Removing...",
            (State::Done, false) => "Installed. It's in the Start menu, or type neonshell in a new terminal.",
            (State::Done, true) => "Removed.",
            (State::Failed(message), _) => return (message, Some(theme::current().ansi[1])),
        };
        (text, None)
    }

    /// From right to left, so the main one comes first.
    fn buttons(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let main = match (&self.state, self.uninstalling) {
            (State::Ready, true) => "Uninstall",
            (State::Ready, false) => match self.installed.as_deref() {
                None => "Install",
                Some(VERSION) => "Reinstall",
                Some(_) => "Update",
            },
            (State::Failed(_), _) => "Try again",
            (State::Done, false) => "Open",
            (State::Done, true) => "Close",
            (State::Working(_), _) => return,
        };
        let colors = theme::current();
        let text = RichText::new(main).color(colors.background);
        if ui.add(Button::new(text).fill(colors.accent).min_size(BUTTON_SIZE)).clicked() {
            match (&self.state, self.uninstalling) {
                (State::Done, true) => ctx.send_viewport_cmd(ViewportCommand::Close),
                (State::Done, false) => match self.open() {
                    Ok(()) => ctx.send_viewport_cmd(ViewportCommand::Close),
                    Err(err) => self.state = State::Failed(err.to_string()),
                },
                _ => self.state = State::Working(self.start(&ctx)),
            }
        }
        if !(matches!(self.state, State::Done) && self.uninstalling) {
            let text = if matches!(self.state, State::Done) { "Close" } else { "Cancel" };
            let button = Button::new(text).fill(colors.raised).min_size(BUTTON_SIZE);
            ui.add_space(theme::GAP / 2.0);
            if ui.add(button).clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn start(&self, ctx: &Context) -> Receiver<io::Result<u32>> {
        let argument = if self.uninstalling { "--uninstall" } else { "--install" };
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = sender.send(windows_api::run_as_admin(argument));
            ctx.request_repaint();
        });
        receiver
    }

    fn open(&self) -> io::Result<()> {
        let mut command = Command::new(self.places.dir.join(WINDOW_EXE));
        if let Some(home) = std::env::var_os("USERPROFILE") {
            command.current_dir(home);
        }
        // This process still has the PATH from before the installation.
        let mut path = std::env::var_os("PATH").unwrap_or_default();
        path.push(";");
        path.push(&self.places.dir);
        command.env("PATH", path).spawn().map(drop)
    }
}

fn outcome(result: io::Result<u32>) -> State {
    let code = match result {
        Ok(0) => return State::Done,
        Ok(code) => code as i32,
        Err(err) => err.raw_os_error().unwrap_or(UNKNOWN_ERROR),
    };
    match code {
        // The user said no to Windows' question.
        ERROR_CANCELLED => State::Ready,
        ERROR_SHARING_VIOLATION => {
            State::Failed("Neonshell is open. Close it everywhere, then try again.".into())
        }
        code => State::Failed(io::Error::from_raw_os_error(code).to_string()),
    }
}
