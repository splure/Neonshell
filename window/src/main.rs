#![windows_subsystem = "windows"]

mod chrome;
mod discord;
mod input;
mod session;
mod settings;
mod theme;
mod view;

use std::time::{Duration, Instant};

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use eframe::egui::{
    self, Color32, Context, CursorIcon, Event, ImeEvent, Key, Modifiers, MouseWheelUnit,
    PointerButton, Pos2, Rect, Ui, Vec2, ViewportBuilder, ViewportCommand,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use chrome::Action;
use discord::{Discord, Presence};
use session::{Notice, Session};
use settings::Settings;
use view::Layout;

const APP_NAME: &str = "Neonshell";
const MULTI_CLICK: Duration = Duration::from_millis(400);
const LINES_PER_WHEEL_STEP: f32 = 3.0;

fn main() -> eframe::Result {
    // Some launchers start programs with Ctrl+C disabled, and the shell would inherit that.
    // SAFETY: a null handler is the documented way to reset this process-wide flag.
    unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0) };

    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"));
    let mut viewport = ViewportBuilder::default()
        .with_inner_size(theme::WINDOW_SIZE)
        .with_min_inner_size([320.0, 160.0]);
    if let Ok(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(|cc| {
            theme::install_fonts(&cc.egui_ctx);
            // Ctrl+Plus and Ctrl+Minus change the text size setting instead.
            cc.egui_ctx.options_mut(|options| options.zoom_with_keyboard = false);
            let settings = Settings::load();
            theme::apply(&cc.egui_ctx, settings.theme);
            blend_title_bar(cc);
            Ok(Box::new(App { settings, ..App::default() }))
        }),
    )
}

/// Paints the system title bar in the terminal's own color, so the window is one surface.
fn blend_title_bar(window: &impl HasWindowHandle) {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DwmSetWindowAttribute,
    };
    let Ok(handle) = window.window_handle() else { return };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
    let colors = theme::current();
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

#[derive(Default)]
struct App {
    /// The first is opened on the first frame, when the grid size is known.
    tabs: Vec<Session>,
    active: usize,
    closing: bool,
    settings: Settings,
    settings_open: bool,
    save_error: Option<String>,
    /// Started the first time the setting is on.
    discord: Option<Discord>,
    selecting: bool,
    /// The button being held in a program that handles the mouse itself.
    reporting: Option<u8>,
    last_click: Option<(Instant, Pos2, u8)>,
    wheel: f32,
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        let mut exited = Vec::new();
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            for notice in tab.notices().collect::<Vec<_>>() {
                match notice {
                    Notice::Title(title) => tab.set_title(title),
                    Notice::Copy(text) => ctx.copy_text(text),
                    Notice::Exited => exited.push(i),
                }
            }
        }
        for i in exited.into_iter().rev() {
            self.close_tab(ctx, i);
        }
        self.update_discord(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let before = self.settings.clone();
        let (row, area) = ui.max_rect().split_top_bottom_at_y(ui.max_rect().min.y + theme::TAB_ROW);
        let layout = Layout::new(ui, area, f32::from(self.settings.text_size));
        if self.tabs.is_empty() && !self.closing {
            self.tabs.push(Session::start(&ctx, layout.size, &self.settings, None));
        }

        let (events, focused, mods) =
            ctx.input(|i| (i.events.clone(), i.focused, i.modifiers));
        for event in events {
            if !self.shortcut(&ctx, &layout, &event) && self.for_terminal(&ctx, &layout, &event) {
                self.handle(&ctx, &layout, event, mods);
            }
        }
        match chrome::tab_row(ui, row, &self.tabs, self.active, self.settings_open) {
            Some(Action::Select(i)) => self.select_tab(i),
            Some(Action::Close(i)) => self.close_tab(&ctx, i),
            Some(Action::New) => self.new_tab(&ctx, &layout),
            Some(Action::ToggleSettings) => self.settings_open = !self.settings_open,
            None => {}
        }

        if let Some(session) = self.tabs.get_mut(self.active) {
            session.resize(layout.size);
        }
        self.show_terminal(ui, &layout, focused && !self.settings_open);
        if self.settings_open {
            let rect = chrome::panel_rect(area);
            let status = self.discord.as_ref().map(Discord::status).unwrap_or_default();
            let error = self.save_error.as_deref();
            chrome::settings_panel(ui, rect, &mut self.settings, &status, error);
        }
        if self.settings != before {
            self.apply_settings(&ctx, frame);
        }
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        theme::current().background.to_normalized_gamma_f32()
    }
}

impl App {
    fn show_terminal(&self, ui: &Ui, layout: &Layout, focused: bool) {
        let Some(session) = self.tabs.get(self.active) else { return };
        let term = session.term();
        let cursor_rect = view::paint(ui.painter(), layout, &term, focused);
        if self.settings_open {
            return;
        }
        let over_grid = ui.rect_contains_pointer(layout.area);
        ui.ctx().output_mut(|output| {
            if over_grid && !term.mode().intersects(TermMode::MOUSE_MODE) {
                output.cursor_icon = CursorIcon::Text;
            }
            output.ime = Some(egui::output::IMEOutput {
                purpose: Default::default(),
                rect: layout.area,
                cursor_rect,
                should_interrupt_composition: false,
            });
        });
    }

    fn new_tab(&mut self, ctx: &Context, layout: &Layout) {
        let current = self.tabs.get(self.active).and_then(|tab| tab.folder.clone());
        let folder = current.filter(|_| self.settings.keep_folder).or_else(settings::home);
        self.tabs.push(Session::start(ctx, layout.size, &self.settings, folder));
        self.select_tab(self.tabs.len() - 1);
    }

    fn select_tab(&mut self, index: usize) {
        self.active = index;
        self.settings_open = false;
        self.selecting = false;
        self.reporting = None;
        self.last_click = None;
        self.wheel = 0.0;
    }

    /// Closing the last tab closes the window.
    fn close_tab(&mut self, ctx: &Context, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.closing = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if index == self.active {
            self.select_tab(index.min(self.tabs.len() - 1));
        } else if index < self.active {
            self.active -= 1;
        }
    }

    fn update_discord(&mut self, ctx: &Context) {
        let show = self.settings.discord;
        let presence = (show != settings::Discord::Off).then(|| {
            let tab = self.tabs.get(self.active).filter(|_| show == settings::Discord::Folder);
            Presence { folder: tab.and_then(Session::folder_label) }
        });
        if presence.is_some() || self.discord.is_some() {
            self.discord.get_or_insert_with(|| Discord::new(ctx)).update(presence);
        }
    }

    fn apply_settings(&mut self, ctx: &Context, frame: &eframe::Frame) {
        theme::apply(ctx, self.settings.theme);
        blend_title_bar(frame);
        for tab in &self.tabs {
            tab.configure(&self.settings);
        }
        self.save_error = self.settings.save().err().map(|err| format!("Not saved: {err}"));
        ctx.request_repaint();
    }

    /// Handles the window's own shortcuts. Returns false for anything else.
    fn shortcut(&mut self, ctx: &Context, layout: &Layout, event: &Event) -> bool {
        let Event::Key { key, pressed: true, modifiers, .. } = event else { return false };
        if *key == Key::Escape && self.settings_open {
            self.settings_open = false;
            return true;
        }
        if !modifiers.ctrl || modifiers.alt {
            return false;
        }
        let count = self.tabs.len().max(1);
        match key {
            Key::T if modifiers.shift => self.new_tab(ctx, layout),
            Key::W if modifiers.shift => self.close_tab(ctx, self.active),
            Key::Tab if modifiers.shift => self.select_tab((self.active + count - 1) % count),
            Key::Tab => self.select_tab((self.active + 1) % count),
            Key::Comma => self.settings_open = !self.settings_open,
            Key::Plus | Key::Equals => self.settings.change_text_size(1),
            Key::Minus => self.settings.change_text_size(-1),
            Key::Num0 => self.settings.text_size = settings::DEFAULT_TEXT_SIZE,
            _ => return false,
        }
        true
    }

    /// Whether an event is meant for the terminal and not the tabs or settings.
    fn for_terminal(&mut self, ctx: &Context, layout: &Layout, event: &Event) -> bool {
        let panel = if self.settings_open { chrome::panel_rect(layout.area) } else { Rect::NOTHING };
        let over = |pos: Pos2| layout.area.contains(pos) && !panel.contains(pos);
        match event {
            Event::PointerButton { pos, pressed: true, .. } => {
                let over = over(*pos);
                self.settings_open &= !over;
                over
            }
            // Always, so that a drag that ends outside still ends.
            Event::PointerButton { .. } | Event::PointerMoved(_) => true,
            Event::MouseWheel { .. } => ctx.input(|i| i.pointer.latest_pos()).is_some_and(over),
            _ => !self.settings_open,
        }
    }

    fn handle(&mut self, ctx: &Context, layout: &Layout, event: Event, mods: Modifiers) {
        let Some(session) = self.tabs.get(self.active) else { return };
        let mode = *session.term().mode();
        match event {
            Event::Text(text) | Event::Ime(ImeEvent::Commit(text)) => {
                let alt = mods.alt && !mods.ctrl;
                self.type_bytes(if alt { format!("\x1b{text}") } else { text }.into_bytes());
            }
            Event::Paste(text) => self.type_bytes(input::paste(&text, mode)),
            // Ctrl+C and Ctrl+X arrive as these.
            Event::Copy => {
                if !self.copy_selection(ctx) {
                    self.type_bytes(vec![0x03]);
                }
            }
            Event::Cut => self.type_bytes(vec![0x18]),
            Event::Key { key: Key::C, pressed: true, modifiers, .. }
                if modifiers.ctrl && modifiers.shift =>
            {
                self.copy_selection(ctx);
            }
            Event::Key { key: Key::V, pressed: true, modifiers, .. }
                if modifiers.ctrl && modifiers.shift =>
            {
                ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
            }
            Event::Key { key: key @ (Key::PageUp | Key::PageDown), pressed: true, modifiers, .. }
                if modifiers.shift =>
            {
                let scroll = if key == Key::PageUp { Scroll::PageUp } else { Scroll::PageDown };
                session.term().scroll_display(scroll);
            }
            Event::Key { key, pressed: true, modifiers, .. } => {
                if let Some(bytes) = input::key(key, modifiers, mode) {
                    self.type_bytes(bytes);
                }
            }
            Event::PointerButton { pos, button, pressed, modifiers } => {
                self.pointer_button(ctx, layout, pos, button, pressed, modifiers);
            }
            Event::PointerMoved(pos) => self.pointer_moved(layout, pos, mode),
            Event::MouseWheel { unit, delta, modifiers, .. } if !modifiers.ctrl => {
                self.scroll(ctx, layout, unit, delta, mode);
            }
            _ => {}
        }
    }

    /// Sends input from the user, which also returns the view to the prompt.
    fn type_bytes(&self, bytes: Vec<u8>) {
        let Some(session) = self.tabs.get(self.active) else { return };
        let mut term = session.term();
        term.selection = None;
        term.scroll_display(Scroll::Bottom);
        drop(term);
        session.send(bytes);
    }

    fn copy_selection(&self, ctx: &Context) -> bool {
        let Some(session) = self.tabs.get(self.active) else { return false };
        let mut term = session.term();
        let Some(text) = term.selection_to_string().filter(|text| !text.is_empty()) else {
            return false;
        };
        term.selection = None;
        ctx.copy_text(text);
        true
    }

    fn pointer_button(
        &mut self,
        ctx: &Context,
        layout: &Layout,
        pos: Pos2,
        button: PointerButton,
        pressed: bool,
        mods: Modifiers,
    ) {
        let Some(session) = self.tabs.get(self.active) else { return };
        let code = match button {
            PointerButton::Primary => 0,
            PointerButton::Middle => 1,
            PointerButton::Secondary => 2,
            _ => return,
        };

        // Holding Shift selects text even in programs that use the mouse.
        let wants_mouse = reports_mouse(*session.term().mode()) && !mods.shift;
        if self.reporting == Some(code) || (pressed && wants_mouse) {
            let (cell, _) = layout.cell_at(pos);
            session.send(input::mouse(code, cell.column.0, cell.line, pressed));
            self.reporting = pressed.then_some(code);
            return;
        }

        match (button, pressed) {
            (PointerButton::Primary, true) => {
                let clicks = match self.last_click {
                    Some((at, last, n)) if at.elapsed() < MULTI_CLICK && last.distance(pos) < 4.0 => {
                        n % 3 + 1
                    }
                    _ => 1,
                };
                self.last_click = Some((Instant::now(), pos, clicks));
                self.selecting = true;
                let kind = match clicks {
                    1 => SelectionType::Simple,
                    2 => SelectionType::Semantic,
                    _ => SelectionType::Lines,
                };
                let mut term = session.term();
                let (point, side) = layout.grid_point_at(pos, &term);
                term.selection = Some(Selection::new(kind, point, side));
            }
            (PointerButton::Primary, false) => self.selecting = false,
            (PointerButton::Secondary, true) => {
                let copied = self.copy_selection(ctx);
                if !copied {
                    ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
                }
            }
            _ => {}
        }
    }

    fn pointer_moved(&mut self, layout: &Layout, pos: Pos2, mode: TermMode) {
        let Some(session) = self.tabs.get(self.active) else { return };
        if self.selecting {
            let mut term = session.term();
            let (point, side) = layout.grid_point_at(pos, &term);
            if let Some(selection) = &mut term.selection {
                selection.update(point, side);
            }
        } else if reports_mouse(mode) && mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
        {
            const MOTION: u8 = 32;
            const NO_BUTTON: u8 = 3;
            if self.reporting.is_some() || mode.contains(TermMode::MOUSE_MOTION) {
                let (cell, _) = layout.cell_at(pos);
                let code = self.reporting.unwrap_or(NO_BUTTON) + MOTION;
                session.send(input::mouse(code, cell.column.0, cell.line, true));
            }
        }
    }

    fn scroll(
        &mut self,
        ctx: &Context,
        layout: &Layout,
        unit: MouseWheelUnit,
        delta: Vec2,
        mode: TermMode,
    ) {
        let Some(session) = self.tabs.get(self.active) else { return };
        self.wheel += match unit {
            MouseWheelUnit::Line => delta.y * LINES_PER_WHEEL_STEP,
            MouseWheelUnit::Point => delta.y / layout.row_height(),
            MouseWheelUnit::Page => delta.y * layout.size.screen_lines() as f32,
        };
        // Touchpads send fractions of a line; keep the remainder for the next event.
        let lines = self.wheel.trunc() as i32;
        self.wheel -= lines as f32;
        if lines == 0 {
            return;
        }
        let up = lines > 0;
        if reports_mouse(mode) {
            let pos = ctx.input(|i| i.pointer.latest_pos()).unwrap_or_default();
            let (cell, _) = layout.cell_at(pos);
            let code = if up { 64 } else { 65 };
            for _ in 0..lines.abs() {
                session.send(input::mouse(code, cell.column.0, cell.line, true));
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            // Full-screen programs have no scrollback, so the wheel acts as arrow keys.
            let arrow = if up { Key::ArrowUp } else { Key::ArrowDown };
            if let Some(bytes) = input::key(arrow, Modifiers::NONE, mode) {
                session.send(bytes.repeat(lines.unsigned_abs() as usize));
            }
        } else {
            session.term().scroll_display(Scroll::Delta(lines));
        }
    }
}

/// Only the SGR encoding is supported; every current program asks for it.
fn reports_mouse(mode: TermMode) -> bool {
    mode.intersects(TermMode::MOUSE_MODE) && mode.contains(TermMode::SGR_MOUSE)
}
