//! The gray suggestion: what was typed before in this folder, or a name in it.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use rustyline::Context;
use rustyline::hint::Hinter;

const MAX_COMMANDS: usize = 10_000;

/// Remembers commands together with the folder they were typed in.
#[derive(Default)]
pub struct Suggester {
    file: Option<PathBuf>,
    /// Oldest first.
    commands: Vec<(String, String)>,
    folder: PathBuf,
}

impl Suggester {
    pub fn load(file: PathBuf) -> Self {
        let text = fs::read(&file).unwrap_or_default();
        let mut commands: Vec<_> = String::from_utf8_lossy(&text)
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(folder, command)| (folder.to_string(), command.to_string()))
            .collect();
        // Trimmed only once it is twice too long, to not rewrite the file at every start.
        if commands.len() > 2 * MAX_COMMANDS {
            commands.drain(..commands.len() - MAX_COMMANDS);
            let kept: String = commands.iter().map(|(f, c)| format!("{f}\t{c}\n")).collect();
            let _ = fs::write(&file, kept);
        }
        Self { file: Some(file), commands, folder: PathBuf::new() }
    }

    pub fn set_folder(&mut self, folder: &Path) {
        self.folder = folder.to_path_buf();
    }

    /// Remembers a command typed in the current folder. Like the history, this leaves out
    /// lines that start with a space.
    pub fn remember(&mut self, command: &str) {
        if command.trim().is_empty()
            || command.starts_with(char::is_whitespace)
            || command.contains(['\n', '\r'])
        {
            return;
        }
        let folder = key(&self.folder);
        let last = self.commands.iter().rfind(|(f, _)| *f == folder);
        if last.is_some_and(|(_, last)| last == command) {
            return;
        }
        if let Some(file) = &self.file {
            // Losing a suggestion is not worth interrupting anyone for.
            let _ = append(file, &format!("{folder}\t{command}\n"));
        }
        self.commands.push((folder, command.into()));
    }

    /// The text to add to `line`.
    fn suggest(&self, line: &str) -> Option<String> {
        if line.trim().is_empty() {
            return None;
        }
        self.earlier_command(line).or_else(|| self.name_in_folder(line))
    }

    fn earlier_command(&self, line: &str) -> Option<String> {
        let folder = key(&self.folder);
        self.commands
            .iter()
            .rev()
            .filter(|(f, _)| *f == folder)
            .filter_map(|(_, command)| Some((command, command.strip_prefix(line)?)))
            .find(|(command, rest)| !rest.is_empty() && !self.leads_nowhere(command))
            .map(|(_, rest)| rest.into())
    }

    /// Whether this is a `cd` to a folder that has since been moved or deleted.
    fn leads_nowhere(&self, command: &str) -> bool {
        let Some(target) = command.strip_prefix("cd ").map(str::trim) else { return false };
        let target = target.trim_matches('"');
        let plain = !target.starts_with(['-', '~', '\\', '/']) && !target.contains(SPECIAL);
        plain && !self.folder.join(target).is_dir()
    }

    /// Completes the path being typed; for `cd` that is the rest of the line, spaces included.
    fn name_in_folder(&self, line: &str) -> Option<String> {
        let command = line.rsplit(['|', '&', ';']).next()?.trim_start();
        let (word, is_cd) = match command.strip_prefix("cd ") {
            Some(target) => (target.trim_start(), true),
            None => (command.rsplit_once(char::is_whitespace)?.1, false),
        };
        // Reading a network folder at every key press could be slow.
        let network = word.starts_with(r"\\") || word.starts_with("//");
        if word.is_empty() || word.starts_with(['-', '~']) || word.contains(SPECIAL) || network {
            return None;
        }
        let (parent, start) = match word.rfind(['\\', '/']) {
            Some(i) => (self.folder.join(&word[..=i]), &word[i + 1..]),
            None => (self.folder.clone(), word),
        };
        if start.is_empty() {
            return None;
        }
        fs::read_dir(parent)
            .ok()?
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let rest = rest_of(&name, start)?;
                let usable = !name.contains(SPECIAL) && (is_cd || !name.contains(' '));
                (usable && (!is_cd || entry.path().is_dir())).then(|| rest.to_string())
            })
            .min_by_key(|rest| rest.to_lowercase())
    }
}

impl Hinter for Suggester {
    type Hint = String;

    fn hint(&self, line: &str, pos: usize, _: &Context<'_>) -> Option<String> {
        if pos < line.len() { None } else { self.suggest(line) }
    }
}

/// Characters that mean something to the shell, so a name with one would need quotes.
const SPECIAL: [char; 11] = ['"', '\'', '$', '|', '&', ';', '<', '>', '*', '?', '`'];

/// Windows ignores case in folder names.
fn key(folder: &Path) -> String {
    folder.display().to_string().trim_end_matches('\\').to_lowercase()
}

/// What follows `start` in `name`, ignoring case. None if nothing does.
fn rest_of<'a>(name: &'a str, start: &str) -> Option<&'a str> {
    let mut chars = name.chars();
    for c in start.chars() {
        if !chars.next()?.to_lowercase().eq(c.to_lowercase()) {
            return None;
        }
    }
    Some(chars.as_str()).filter(|rest| !rest.is_empty())
}

fn append(file: &Path, line: &str) -> io::Result<()> {
    fs::OpenOptions::new().create(true).append(true).open(file)?.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_belong_to_their_folder() {
        let root = std::env::temp_dir().join(format!("neonshell-suggest-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for dir in ["a/My Folder", "a/src/bin", "b", "a/gone"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        for file in ["a/README.md", "a/My File.txt", "a/a&b"] {
            fs::write(root.join(file), "").unwrap();
        }
        let file = root.join("suggestions");
        let mut s = Suggester::load(file.clone());

        s.set_folder(&root.join("a"));
        s.remember("cargo build");
        s.remember("cargo test");
        s.remember("cd gone");
        s.remember(" secret");
        s.set_folder(&root.join("b"));
        s.remember("cargo run");

        // Also after a restart, and whatever case the folder is typed in.
        let mut s = Suggester::load(file);
        let suggest = |s: &Suggester, line: &str| s.suggest(line).unwrap_or_default();
        s.set_folder(&root.join("B"));
        assert_eq!(suggest(&s, "car"), "go run");
        assert_eq!(suggest(&s, "cargo b"), "");
        assert_eq!(suggest(&s, "cd m"), "");

        s.set_folder(&root.join("a"));
        assert_eq!(suggest(&s, "car"), "go test");
        assert_eq!(suggest(&s, "cargo b"), "uild");
        assert_eq!(suggest(&s, " s"), "");
        assert_eq!(suggest(&s, "cd g"), "one");
        fs::remove_dir(root.join("a/gone")).unwrap();
        assert_eq!(suggest(&s, "cd g"), "");

        assert_eq!(suggest(&s, "cd m"), "y Folder");
        assert_eq!(suggest(&s, "cd my f"), "older");
        assert_eq!(suggest(&s, "cd r"), "");
        assert_eq!(suggest(&s, r"cd src\b"), "in");
        assert_eq!(suggest(&s, "ls | cat re"), "ADME.md");
        // These would need quotes.
        assert_eq!(suggest(&s, "cat m"), "");
        assert_eq!(suggest(&s, "cat a"), "");
        for line in ["", "cd ", "zzz", "cat -r", r"cat \\server\x"] {
            assert_eq!(suggest(&s, line), "", "{line}");
        }
        fs::remove_dir_all(&root).unwrap();
    }
}
