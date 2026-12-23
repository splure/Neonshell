//! Line-editing behavior: completion, multi-line input and the prompt.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::Path;

use rustyline::completion::{Completer, FilenameCompleter, Pair};
use rustyline::highlight::Highlighter;
use rustyline::validate::{ValidationContext, ValidationResult, Validator};
use rustyline::{
    Cmd, ConditionalEventHandler, Context, Event, EventContext, Helper, Hinter, RepeatCount, Result,
};

use crate::builtins;
use crate::parser::{self, Aliases, ParseError};
use crate::shell::Shell;
use crate::suggest::Suggester;

#[derive(Default, Helper, Hinter)]
pub struct LineHelper {
    files: FilenameCompleter,
    #[rustyline(Hinter)]
    pub suggester: Suggester,
    path: String,
    programs: BTreeSet<String>,
    aliases: Vec<String>,
}

impl LineHelper {
    pub fn new(suggester: Suggester) -> Self {
        Self { suggester, ..Self::default() }
    }

    /// Picks up folder and alias changes, and rescans programs only when PATH has changed.
    pub fn refresh(&mut self, shell: &Shell) {
        self.suggester.set_folder(&shell.cwd);
        self.aliases = shell.aliases.keys().cloned().collect();
        let path = shell.var("PATH").unwrap_or_default();
        if path == self.path {
            return;
        }
        let pathext = shell.var("PATHEXT").unwrap_or_default().to_lowercase();
        self.programs = std::env::split_paths(&path)
            .filter_map(|dir| std::fs::read_dir(dir).ok())
            .flat_map(|entries| entries.flatten())
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                let (stem, ext) = name.rsplit_once('.')?;
                pathext.split(';').any(|e| e.strip_prefix('.') == Some(ext)).then(|| stem.into())
            })
            .collect();
        self.path = path;
    }
}

/// Tab takes the gray suggestion when there is one; otherwise it completes the word as usual.
pub struct AcceptHint;

impl ConditionalEventHandler for AcceptHint {
    fn handle(&self, _: &Event, _: RepeatCount, _: bool, ctx: &EventContext) -> Option<Cmd> {
        ctx.has_hint().then_some(Cmd::CompleteHint)
    }
}

impl Completer for LineHelper {
    type Candidate = Pair;

    fn complete(&self, line: &str, pos: usize, ctx: &Context<'_>) -> Result<(usize, Vec<Pair>)> {
        let before = &line[..pos];
        let start = before
            .rfind(|c: char| c.is_whitespace() || "|&;".contains(c))
            .map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8));
        let word = &before[start..];
        let lead = before[..start].trim_end();
        let is_command = lead.is_empty() || lead.ends_with(['|', '&', ';']);
        if !is_command || word.is_empty() || word.contains(['/', '\\', ':', '"', '\'', '~', '.']) {
            let (start, mut pairs) = self.files.complete(line, pos, ctx)?;
            if !line[pos..].starts_with('"') {
                for pair in &mut pairs {
                    if needs_closing_quote(&format!("{}{}", &line[..start], pair.replacement)) {
                        pair.replacement.push('"');
                    }
                }
            }
            return Ok((start, pairs));
        }
        let prefix = word.to_lowercase();
        let names: BTreeSet<&str> = builtins::names()
            .chain(self.aliases.iter().map(String::as_str))
            .chain(self.programs.iter().map(String::as_str))
            .filter(|name| name.to_lowercase().starts_with(&prefix))
            .collect();
        let pairs = names
            .into_iter()
            .map(|name| Pair { display: name.into(), replacement: format!("{name} ") })
            .collect();
        Ok((start, pairs))
    }
}

impl Highlighter for LineHelper {
    fn highlight_hint<'h>(&self, hint: &'h str) -> Cow<'h, str> {
        Cow::Owned(format!("\x1b[90m{hint}\x1b[0m"))
    }
}

impl Validator for LineHelper {
    fn validate(&self, ctx: &mut ValidationContext) -> Result<ValidationResult> {
        Ok(match parser::parse(&close_path_quote(ctx.input()), &Aliases::new()) {
            Err(ParseError::Incomplete(_)) => ValidationResult::Incomplete,
            _ => ValidationResult::Valid(None),
        })
    }
}

/// A completed file name is final, so its quote can close; a folder's stays open to go deeper.
fn needs_closing_quote(completed: &str) -> bool {
    !completed.ends_with('\\')
        && matches!(parser::parse(completed, &Aliases::new()), Err(ParseError::Incomplete(_)))
        && parser::parse(&format!("{completed}\""), &Aliases::new()).is_ok()
}

/// Completing a folder whose name has spaces leaves its quote open (`cd "My Folder\`) so the
/// path can be extended. Closes it, so that pressing Enter there runs the command.
pub fn close_path_quote(line: &str) -> Cow<'_, str> {
    if line.ends_with('\\') && !line.contains('\n') {
        let closed = format!("{line}\"");
        let open = matches!(parser::parse(line, &Aliases::new()), Err(ParseError::Incomplete(_)));
        if open && parser::parse(&closed, &Aliases::new()).is_ok() {
            return Cow::Owned(closed);
        }
    }
    Cow::Borrowed(line)
}

/// The current directory, with the home folder shortened to `~`.
pub fn short_cwd(shell: &Shell) -> String {
    let mut dir = shell.cwd.display().to_string();
    if let Some(home) = shell.home()
        && let Ok(rest) = shell.cwd.strip_prefix(&home)
    {
        dir = Path::new("~").join(rest).display().to_string();
        dir.truncate(dir.trim_end_matches('\\').len());
    }
    dir
}

/// Returns the prompt as (plain, colored); the editor measures the plain one.
pub fn prompt(shell: &Shell) -> (String, String) {
    let dir = short_cwd(shell);
    let branch = git_branch(&shell.cwd).map(|b| format!(" ({b})")).unwrap_or_default();
    let arrow = if shell.status == 0 { 32 } else { 31 };
    (
        format!("{dir}{branch} > "),
        format!("\x1b[36m{dir}\x1b[33m{branch}\x1b[0m \x1b[1;{arrow}m>\x1b[0m "),
    )
}

/// Reads the branch from .git directly; starting git for every prompt would be slow.
fn git_branch(cwd: &Path) -> Option<String> {
    let (root, dot_git) =
        cwd.ancestors().map(|dir| (dir, dir.join(".git"))).find(|(_, git)| git.exists())?;
    let git_dir = if dot_git.is_file() {
        // Worktrees and submodules point elsewhere.
        let link = std::fs::read_to_string(&dot_git).ok()?;
        root.join(link.strip_prefix("gitdir:")?.trim())
    } else {
        dot_git
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    match head.strip_prefix("ref: refs/heads/") {
        Some(branch) => Some(branch.into()),
        None => head.get(..7).map(String::from),
    }
}

#[cfg(test)]
mod tests {
    use super::{close_path_quote, needs_closing_quote};

    #[test]
    fn closes_only_quotes_left_open_after_a_folder() {
        assert_eq!(close_path_quote(r#"cd "My Folder\"#), r#"cd "My Folder\""#);
        for line in [r"cd C:\", r#"echo "text"#, r"echo 'a\", r#"cd "a b\""#] {
            assert_eq!(close_path_quote(line), line);
        }
    }

    #[test]
    fn completed_file_names_get_their_closing_quote() {
        assert!(needs_closing_quote(r#"cat "a b.txt"#));
        for line in ["cat a.txt", r#"cd "My Folder\"#, "cat 'a b.txt"] {
            assert!(!needs_closing_quote(line), "{line}");
        }
    }
}
