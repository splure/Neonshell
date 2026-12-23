//! Discord Rich Presence, over the local pipe the Discord app listens on.

use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::Context;

/// The "Neonshell" application on discord.com/developers, whose name and icon Discord shows.
const APP_ID: &str = "1585195905425080383";

/// Discord ignores updates that come faster than about one every four seconds.
const MIN_GAP: Duration = Duration::from_secs(4);
/// Resending this often also finds Discord again after it was closed.
const REFRESH: Duration = Duration::from_secs(15);

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct Presence {
    pub folder: Option<String>,
}

/// Dropping this, or updating it to None, removes the activity from the user's profile.
pub struct Discord {
    updates: Sender<Option<Presence>>,
    last: Option<Presence>,
    status: Arc<Mutex<String>>,
}

impl Discord {
    pub fn new(ctx: &Context) -> Self {
        let (updates, receiver) = channel();
        let status = Arc::new(Mutex::new(String::new()));
        let (shared, ctx) = (status.clone(), ctx.clone());
        thread::spawn(move || {
            run(&receiver, |text| {
                *shared.lock().unwrap_or_else(PoisonError::into_inner) = text;
                ctx.request_repaint();
            });
        });
        Self { updates, last: None, status }
    }

    pub fn update(&mut self, presence: Option<Presence>) {
        if presence != self.last {
            self.last.clone_from(&presence);
            let _ = self.updates.send(presence);
        }
    }

    pub fn status(&self) -> String {
        self.status.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// Runs on its own thread, because reading from the pipe blocks.
fn run(updates: &Receiver<Option<Presence>>, set_status: impl Fn(String)) {
    let started = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
    let mut wanted: Option<Presence> = None;
    let mut connection: Option<File> = None;
    let mut next = Instant::now();
    loop {
        match updates.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(update) => {
                // Turning it on or off takes effect at once.
                let gap = if wanted.is_some() && update.is_some() { MIN_GAP } else { Duration::ZERO };
                next = next.min(Instant::now() + gap);
                wanted = update;
                if wanted.is_none() {
                    connection = None;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => next = Instant::now() + REFRESH,
        }
        let Some(presence) = &wanted else {
            set_status(String::new());
            continue;
        };
        let result = connection.take().map_or_else(connect, Ok).and_then(|mut pipe| {
            set_activity(&mut pipe, presence, started)?;
            Ok(pipe)
        });
        match result {
            Ok(pipe) => {
                connection = Some(pipe);
                set_status("Connected".into());
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                set_status("Discord isn't running".into());
            }
            Err(err) => set_status(format!("Discord: {err}")),
        }
    }
}

fn connect() -> io::Result<File> {
    let mut pipe = (0..10)
        .find_map(|i| {
            let path = format!(r"\\.\pipe\discord-ipc-{i}");
            OpenOptions::new().read(true).write(true).open(path).ok()
        })
        .ok_or(io::ErrorKind::NotFound)?;
    handshake(&mut pipe)?;
    Ok(pipe)
}

fn handshake(pipe: &mut (impl Read + Write)) -> io::Result<()> {
    send(pipe, HANDSHAKE, &format!(r#"{{"v":1,"client_id":"{APP_ID}"}}"#))?;
    receive(pipe).map(drop)
}

fn set_activity(pipe: &mut (impl Read + Write), presence: &Presence, started: u64) -> io::Result<()> {
    let details = presence.folder.as_ref().map_or_else(String::new, |folder| {
        let folder: String = folder.chars().take(100).collect();
        format!(r#""details":{},"#, quote(&format!("In {folder}")))
    });
    let message = format!(
        r#"{{"cmd":"SET_ACTIVITY","args":{{"pid":{},"activity":{{{details}"timestamps":{{"start":{started}}}}}}},"nonce":"1"}}"#,
        std::process::id(),
    );
    send(pipe, FRAME, &message)?;
    let reply = receive(pipe)?;
    if reply.contains(r#""evt":"ERROR""#) {
        return Err(refusal(&reply));
    }
    Ok(())
}

fn send(pipe: &mut impl Write, op: u32, message: &str) -> io::Result<()> {
    let mut packet = op.to_le_bytes().to_vec();
    packet.extend((message.len() as u32).to_le_bytes());
    packet.extend(message.as_bytes());
    pipe.write_all(&packet)
}

fn receive(pipe: &mut (impl Read + Write)) -> io::Result<String> {
    loop {
        let (mut op, mut len) = ([0; 4], [0; 4]);
        pipe.read_exact(&mut op)?;
        pipe.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len);
        if len > 1024 * 1024 {
            return Err(io::Error::other("reply too long"));
        }
        let mut message = vec![0; len as usize];
        pipe.read_exact(&mut message)?;
        let message = String::from_utf8_lossy(&message).into_owned();
        match u32::from_le_bytes(op) {
            PING => send(pipe, PONG, &message)?,
            CLOSE => return Err(refusal(&message)),
            _ => return Ok(message),
        }
    }
}

/// Picks the readable part out of an error reply.
fn refusal(reply: &str) -> io::Error {
    let message = reply.split_once(r#""message":""#).and_then(|(_, rest)| rest.split_once('"'));
    io::Error::other(message.map_or("refused", |(message, _)| message).to_string())
}

/// Writes a JSON string.
fn quote(text: &str) -> String {
    let mut quoted = String::from('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => quoted.extend(['\\', c]),
            c if c.is_control() => drop(write!(quoted, "\\u{:04x}", c as u32)),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers with prepared bytes and records what was sent.
    struct Fake(io::Cursor<Vec<u8>>, Vec<u8>);

    impl Fake {
        fn new(replies: &[(u32, &str)]) -> Self {
            let mut bytes = Vec::new();
            for (op, message) in replies {
                send(&mut bytes, *op, message).unwrap();
            }
            Self(io::Cursor::new(bytes), Vec::new())
        }
    }

    impl Read for Fake {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for Fake {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.1.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn activity_message() {
        let mut pipe = Fake::new(&[(PING, "{}"), (FRAME, r#"{"cmd":"SET_ACTIVITY","evt":null}"#)]);
        let presence = Presence { folder: Some(r#"a "b""#.into()) };
        set_activity(&mut pipe, &presence, 5).unwrap();
        let pid = std::process::id();
        let json = format!(
            r#"{{"cmd":"SET_ACTIVITY","args":{{"pid":{pid},"activity":{{"details":"In a \"b\"","timestamps":{{"start":5}}}}}},"nonce":"1"}}"#
        );
        let mut expected = Vec::new();
        send(&mut expected, FRAME, &json).unwrap();
        send(&mut expected, PONG, "{}").unwrap();
        assert_eq!(pipe.1, expected);
    }

    #[test]
    fn refusals_are_reported() {
        let mut pipe = Fake::new(&[(CLOSE, r#"{"code":4000,"message":"Invalid Client ID"}"#)]);
        assert_eq!(handshake(&mut pipe).unwrap_err().to_string(), "Invalid Client ID");
    }
}
