//! The shell process, its pseudo-console and the terminal grid it draws into.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::Config;
use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle, Processor};
use eframe::egui::Context;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::settings::{self, Cursor, Settings};
use crate::theme;

const APP_TITLE: &str = "Neonshell";

#[derive(Clone, Copy, PartialEq)]
pub struct GridSize {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

impl From<GridSize> for PtySize {
    fn from(size: GridSize) -> Self {
        PtySize { rows: size.rows as u16, cols: size.cols as u16, pixel_width: 0, pixel_height: 0 }
    }
}

/// What the window itself has to react to.
pub enum Notice {
    /// The shell's title: its folder, or the command it is running.
    Title(Option<String>),
    Copy(String),
    Exited,
}

/// Receives the terminal's side effects while it parses shell output.
#[derive(Clone)]
pub struct Listener {
    input: Sender<Vec<u8>>,
    notices: Sender<Notice>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        // Sending fails only once the window is closing.
        match event {
            Event::PtyWrite(text) => drop(self.input.send(text.into_bytes())),
            Event::ColorRequest(index, reply) => {
                let color = theme::to_rgb(theme::palette(index));
                drop(self.input.send(reply(color).into_bytes()));
            }
            Event::Title(title) => drop(self.notices.send(Notice::Title(Some(title)))),
            Event::ResetTitle => drop(self.notices.send(Notice::Title(None))),
            Event::ClipboardStore(_, text) => drop(self.notices.send(Notice::Copy(text))),
            _ => {}
        }
    }
}

pub type Terminal = Term<Listener>;

pub struct Session {
    term: Arc<Mutex<Terminal>>,
    input: Sender<Vec<u8>>,
    notices: Receiver<Notice>,
    size: GridSize,
    /// None if the shell could not start; the terminal then shows why.
    pty: Option<Box<dyn MasterPty + Send>>,
    pub title: String,
    /// The folder the shell last showed a prompt in.
    pub folder: Option<PathBuf>,
    at_prompt: bool,
}

impl Session {
    /// Without a folder, starts in the app's own current directory.
    pub fn start(ctx: &Context, size: GridSize, settings: &Settings, folder: Option<PathBuf>) -> Self {
        let (input, input_rx) = channel::<Vec<u8>>();
        let (notices_tx, notices) = channel();
        let listener = Listener { input: input.clone(), notices: notices_tx };
        let term = Arc::new(Mutex::new(Term::new(config(settings), &size, listener.clone())));
        let pty = match spawn(ctx, size, folder, &term, input_rx, listener.notices) {
            Ok(pty) => Some(pty),
            Err(err) => {
                let message = format!("Could not start neonshell.exe: {err}\r\n");
                Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new()
                    .advance(&mut *lock(&term), message.as_bytes());
                None
            }
        };
        Self {
            term,
            input,
            notices,
            size,
            pty,
            title: APP_TITLE.into(),
            folder: None,
            at_prompt: false,
        }
    }

    pub fn configure(&self, settings: &Settings) {
        self.term().set_options(config(settings));
    }

    pub fn set_title(&mut self, title: Option<String>) {
        // Until the shell sets a title, Windows reports the path of its .exe.
        self.title =
            title.filter(|t| !t.ends_with("neonshell.exe")).unwrap_or_else(|| APP_TITLE.into());
        let folder = folder_in(&self.title);
        self.at_prompt = folder.is_some();
        self.folder = folder.or(self.folder.take());
    }

    /// The folder's own name, without the path that leads to it.
    pub fn folder_label(&self) -> Option<String> {
        let folder = self.folder.as_ref()?;
        if settings::home().is_some_and(|home| home == *folder) {
            return Some("Home".into());
        }
        Some(folder_name(&folder.display().to_string()).into())
    }

    /// The title cut to what fits a tab: a folder's own name, or the whole command.
    pub fn label(&self) -> &str {
        if self.at_prompt { folder_name(&self.title) } else { &self.title }
    }

    pub fn term(&self) -> MutexGuard<'_, Terminal> {
        lock(&self.term)
    }

    pub fn send(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.input.send(bytes.into());
    }

    pub fn notices(&self) -> impl Iterator<Item = Notice> + '_ {
        self.notices.try_iter()
    }

    pub fn resize(&mut self, size: GridSize) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.term().resize(size);
        if let Some(pty) = &self.pty {
            let _ = pty.resize(size.into());
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Closing the pseudo-console can wait for its programs to finish, so not on this thread.
        if let Some(pty) = self.pty.take() {
            thread::spawn(move || drop(pty));
        }
    }
}

fn config(settings: &Settings) -> Config {
    let shape = match settings.cursor {
        Cursor::Bar => CursorShape::Beam,
        Cursor::Block => CursorShape::Block,
        Cursor::Underline => CursorShape::Underline,
    };
    Config {
        scrolling_history: settings.scrollback,
        default_cursor_style: CursorStyle { shape, blinking: false },
        ..Config::default()
    }
}

/// The folder a title names, if that is what it is (`~` is the home folder).
fn folder_in(title: &str) -> Option<PathBuf> {
    let path = match title.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('\\') => {
            settings::home()?.join(rest.trim_start_matches('\\'))
        }
        _ => PathBuf::from(title),
    };
    (path.is_absolute() && path.is_dir()).then_some(path)
}

fn folder_name(path: &str) -> &str {
    path.rsplit('\\').next().filter(|name| !name.is_empty()).unwrap_or(path)
}

fn lock(term: &Mutex<Terminal>) -> MutexGuard<'_, Terminal> {
    term.lock().unwrap_or_else(PoisonError::into_inner)
}

type AnyError = Box<dyn std::error::Error + Send + Sync>;

fn spawn(
    ctx: &Context,
    size: GridSize,
    folder: Option<PathBuf>,
    term: &Arc<Mutex<Terminal>>,
    input: Receiver<Vec<u8>>,
    notices: Sender<Notice>,
) -> Result<Box<dyn MasterPty + Send>, AnyError> {
    let exe = std::env::current_exe()?;
    let exe_dir = exe.parent().ok_or("the app has no folder")?;
    let shell = exe_dir.join("neonshell.exe");
    if !shell.exists() {
        return Err(format!("{} is missing", shell.display()).into());
    }

    let mut command = CommandBuilder::new(shell);
    command.env("COLORTERM", "truecolor");
    command.env("TERM_PROGRAM", "neonshell");
    // Opened from Explorer or a shortcut, the current directory is just where the app lives.
    let cwd = std::env::current_dir()?;
    let default = settings::home().filter(|_| cwd == exe_dir).unwrap_or(cwd);
    command.cwd(folder.unwrap_or(default));

    let pair = native_pty_system().openpty(size.into())?;
    let mut child = pair.slave.spawn_command(command)?;
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;

    // Writing from its own thread keeps a large paste from freezing the window.
    thread::spawn(move || {
        for bytes in input {
            if writer.write_all(&bytes).and_then(|()| writer.flush()).is_err() {
                return;
            }
        }
    });

    let (term, repaint) = (term.clone(), ctx.clone());
    thread::spawn(move || {
        let mut parser = Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new();
        let mut buf = vec![0; 64 * 1024];
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            parser.advance(&mut *lock(&term), &buf[..n]);
            repaint.request_repaint();
        }
    });

    // The pseudo-console keeps its output open after the shell exits, so wait on the process.
    let repaint = ctx.clone();
    thread::spawn(move || {
        let _ = child.wait();
        let _ = notices.send(Notice::Exited);
        repaint.request_repaint();
    });

    Ok(pair.master)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_that_are_folders() {
        assert_eq!(folder_in("~"), settings::home());
        assert!(folder_in("C:\\").is_some());
        for command in ["ping localhost", "src", "~x", "C:\\no such folder"] {
            assert_eq!(folder_in(command), None, "{command}");
        }
        assert_eq!(folder_name("~\\Desktop\\My Folder"), "My Folder");
        assert_eq!(folder_name("C:\\"), "C:\\");
        assert_eq!(folder_name("~"), "~");
    }
}
