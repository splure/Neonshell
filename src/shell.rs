//! Shell state, word expansion and pipeline execution.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, IsTerminal, PipeReader, PipeWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use crate::builtins;
use crate::parser::{self, Aliases, Command, Connector, ParseError, Part, Pipeline, Redirect, Word};

/// Set by the Ctrl+C handler, cleared when a new command line starts.
pub static INTERRUPTED: AtomicBool = AtomicBool::new(false);

const STATUS_INTERRUPTED: i32 = 130;
const STATUS_CONTROL_C_EXIT: i32 = 0xC000013A_u32 as i32;
const MAX_SOURCE_DEPTH: usize = 32;

pub enum In {
    Inherit,
    Pipe(PipeReader),
    File(File),
}

impl Read for In {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Inherit => io::stdin().read(buf),
            Self::Pipe(p) => p.read(buf),
            Self::File(f) => f.read(buf),
        }
    }
}

impl From<In> for Stdio {
    fn from(input: In) -> Self {
        match input {
            In::Inherit => Stdio::inherit(),
            In::Pipe(p) => p.into(),
            In::File(f) => f.into(),
        }
    }
}

pub enum Out {
    Stdout,
    Stderr,
    Pipe(PipeWriter),
    File(File),
}

impl Out {
    fn try_clone(&self) -> io::Result<Self> {
        Ok(match self {
            Self::Stdout => Self::Stdout,
            Self::Stderr => Self::Stderr,
            Self::Pipe(p) => Self::Pipe(p.try_clone()?),
            Self::File(f) => Self::File(f.try_clone()?),
        })
    }

    fn is_terminal(&self) -> bool {
        match self {
            Self::Stdout => io::stdout().is_terminal(),
            Self::Stderr => io::stderr().is_terminal(),
            _ => false,
        }
    }
}

impl Write for Out {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Stdout => io::stdout().write(buf),
            Self::Stderr => io::stderr().write(buf),
            Self::Pipe(p) => p.write(buf),
            Self::File(f) => f.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Stdout => io::stdout().flush(),
            Self::Stderr => io::stderr().flush(),
            Self::Pipe(p) => p.flush(),
            Self::File(f) => f.flush(),
        }
    }
}

impl From<Out> for Stdio {
    fn from(out: Out) -> Self {
        match out {
            Out::Stdout => io::stdout().into(),
            Out::Stderr => io::stderr().into(),
            Out::Pipe(p) => p.into(),
            Out::File(f) => f.into(),
        }
    }
}

pub struct Streams {
    pub input: In,
    pub out: BufWriter<Out>,
    pub err: Out,
    /// Whether `out` is a terminal, so builtins know when to use color.
    pub tty: bool,
}

enum Job {
    Done(i32),
    Child(Child),
    Builtin(JoinHandle<i32>),
}

#[derive(Clone)]
pub struct Shell {
    /// Kept here rather than in the process so piped builtins run like subshells.
    pub cwd: PathBuf,
    pub previous_dir: Option<PathBuf>,
    /// Uppercased name -> (original name, value): Windows names are case-insensitive.
    env: BTreeMap<String, (String, String)>,
    pub aliases: Aliases,
    pub history: Vec<String>,
    pub status: i32,
    pub exit: Option<i32>,
    source_depth: usize,
}

impl Shell {
    pub fn new() -> io::Result<Self> {
        let mut shell = Self {
            cwd: std::env::current_dir()?,
            previous_dir: None,
            env: BTreeMap::new(),
            aliases: Aliases::new(),
            history: Vec::new(),
            status: 0,
            exit: None,
            source_depth: 0,
        };
        for (name, value) in std::env::vars_os() {
            let name = name.to_string_lossy();
            // PWD is computed from `cwd`; an inherited copy would go stale in child processes.
            if !name.starts_with('=') && !matches!(&*name, "PWD" | "OLDPWD") {
                shell.set_var(&name, &value.to_string_lossy());
            }
        }
        Ok(shell)
    }

    pub fn var(&self, name: &str) -> Option<String> {
        match name {
            "?" => Some(self.status.to_string()),
            "PWD" => Some(self.cwd.display().to_string()),
            _ => self.env.get(&name.to_uppercase()).map(|(_, value)| value.clone()),
        }
    }

    pub fn set_var(&mut self, name: &str, value: &str) {
        self.env.insert(name.to_uppercase(), (name.into(), value.into()));
    }

    pub fn unset_var(&mut self, name: &str) {
        self.env.remove(&name.to_uppercase());
    }

    pub fn vars(&self) -> impl Iterator<Item = &(String, String)> {
        self.env.values()
    }

    pub fn home(&self) -> Option<PathBuf> {
        self.var("USERPROFILE").or_else(|| self.var("HOME")).map(PathBuf::from)
    }

    /// Resolves a user-supplied path against the shell's directory, dropping `..` and any
    /// trailing separator (which would otherwise make a link resolve to its target).
    pub fn path(&self, path: &str) -> io::Result<PathBuf> {
        Ok(std::path::absolute(self.cwd.join(path))?.components().collect())
    }

    /// Finds the file a command name refers to. The current directory is not searched,
    /// so running a local program needs an explicit `.\name`.
    pub fn resolve(&self, name: &str) -> Option<PathBuf> {
        let pathext = self.var("PATHEXT").unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
        let exts: Vec<&str> = pathext.split(';').filter(|e| !e.is_empty()).collect();
        // Not `is_file`: that fails on Microsoft Store aliases such as wt.exe.
        let exists = |p: &Path| p.symlink_metadata().is_ok_and(|m| !m.is_dir());
        let find = |base: PathBuf, any_ext: bool| {
            let runnable = base.extension().and_then(OsStr::to_str).is_some_and(|ext| {
                exts.iter().any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(ext))
            });
            if (runnable || any_ext) && exists(&base) {
                return Some(base);
            }
            exts.iter()
                .map(|ext| {
                    let mut path = base.clone().into_os_string();
                    path.push(ext.to_lowercase());
                    PathBuf::from(path)
                })
                .find(|p| exists(p))
        };

        if name.contains(['/', '\\', ':']) {
            return find(self.path(name).ok()?, true);
        }
        let path = self.var("PATH")?;
        std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .find_map(|dir| find(dir.join(name), false))
    }

    /// Runs text line by line, so aliases defined on one line apply to the next.
    pub fn run_script(&mut self, text: &str) {
        let mut pending = String::new();
        for line in text.trim_start_matches('\u{feff}').lines() {
            pending.push_str(line);
            pending.push('\n');
            if matches!(parser::parse(&pending, &self.aliases), Err(ParseError::Incomplete(_))) {
                continue;
            }
            self.run(&std::mem::take(&mut pending));
            if self.exit.is_some() || INTERRUPTED.load(Ordering::Relaxed) {
                return;
            }
        }
        if !pending.is_empty() {
            self.run(&pending);
        }
    }

    pub fn source(&mut self, path: &Path) -> io::Result<i32> {
        if self.source_depth >= MAX_SOURCE_DEPTH {
            return Err(io::Error::other("scripts are nested too deeply"));
        }
        let text = std::fs::read_to_string(path)?;
        self.source_depth += 1;
        self.status = 0;
        self.run_script(&text);
        self.source_depth -= 1;
        Ok(self.status)
    }

    pub fn run(&mut self, line: &str) {
        let list = match parser::parse(line, &self.aliases) {
            Ok(list) => list,
            Err(err) => {
                eprintln!("neonshell: {err}");
                self.status = 2;
                return;
            }
        };
        for (connector, pipeline) in &list {
            let wanted = match connector {
                Connector::Always => true,
                Connector::IfOk => self.status == 0,
                Connector::IfFailed => self.status != 0,
            };
            if wanted {
                self.status = self.run_pipeline(pipeline);
            }
            if INTERRUPTED.load(Ordering::Relaxed) {
                self.status = STATUS_INTERRUPTED;
                return;
            }
            if self.exit.is_some() {
                return;
            }
        }
    }

    fn run_pipeline(&mut self, pipeline: &Pipeline) -> i32 {
        let mut jobs = Vec::with_capacity(pipeline.len());
        let mut input = In::Inherit;
        for (i, command) in pipeline.iter().enumerate() {
            let stdin = std::mem::replace(&mut input, In::Inherit);
            let mut stdout = Out::Stdout;
            if i + 1 < pipeline.len() {
                match io::pipe() {
                    Ok((reader, writer)) => {
                        input = In::Pipe(reader);
                        stdout = Out::Pipe(writer);
                    }
                    Err(err) => {
                        eprintln!("neonshell: cannot create pipe: {err}");
                        return 1;
                    }
                }
            }
            let job = self.start(command, stdin, stdout, pipeline.len() > 1);
            jobs.push(job.unwrap_or_else(|(status, message)| {
                eprintln!("neonshell: {message}");
                Job::Done(status)
            }));
        }

        let mut status = 0;
        for job in jobs {
            status = match job {
                Job::Done(status) => status,
                Job::Builtin(thread) => thread.join().unwrap_or(1),
                Job::Child(mut child) => match child.wait().map(|s| s.code()) {
                    Ok(Some(STATUS_CONTROL_C_EXIT)) => STATUS_INTERRUPTED,
                    Ok(code) => code.unwrap_or(1),
                    Err(_) => 1,
                },
            };
        }
        status
    }

    fn start(
        &mut self,
        command: &Command,
        mut stdin: In,
        mut stdout: Out,
        piped: bool,
    ) -> Result<Job, (i32, String)> {
        let args: Vec<String> = command.words.iter().flat_map(|w| self.expand(w)).collect();
        let mut stderr = Out::Stderr;
        for redirect in &command.redirects {
            self.apply_redirect(redirect, &mut stdin, &mut stdout, &mut stderr)
                .map_err(|message| (1, message))?;
        }
        let Some((name, rest)) = args.split_first() else {
            return Ok(Job::Done(0));
        };

        if matches!(name.as_str(), "source" | ".") {
            // Sourced commands write straight to the terminal, so refuse rather than misroute.
            if piped || !command.redirects.is_empty() {
                return Err((2, "source cannot be piped or redirected".into()));
            }
            let [file] = rest else {
                return Err((2, "usage: source <file>".into()));
            };
            let result = self.path(file).and_then(|path| self.source(&path));
            return result.map(Job::Done).map_err(|err| (1, format!("{file}: {err}")));
        }

        if let Some(builtin) = builtins::find(name) {
            let tty = stdout.is_terminal();
            let streams =
                Streams { input: stdin, out: BufWriter::new(stdout), err: stderr, tty };
            if !piped {
                return Ok(Job::Done(builtins::run(builtin, self, &args, streams)));
            }
            let mut subshell = self.clone();
            return Ok(Job::Builtin(std::thread::spawn(move || {
                builtins::run(builtin, &mut subshell, &args, streams)
            })));
        }

        let program =
            self.resolve(name).ok_or_else(|| (127, format!("{name}: command not found")))?;
        std::process::Command::new(program)
            .args(rest)
            .current_dir(&self.cwd)
            .env_clear()
            .envs(self.vars().map(|(name, value)| (name, value)))
            .stdin(stdin)
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .map(Job::Child)
            .map_err(|err| (126, format!("{name}: {err}")))
    }

    fn apply_redirect(
        &self,
        redirect: &Redirect,
        stdin: &mut In,
        stdout: &mut Out,
        stderr: &mut Out,
    ) -> Result<(), String> {
        match redirect {
            Redirect::Read(target) => {
                let (name, path) = self.redirect_target(target)?;
                *stdin = In::File(File::open(path).map_err(|e| format!("{name}: {e}"))?);
            }
            Redirect::Write { fd, target, append } => {
                let (name, path) = self.redirect_target(target)?;
                let mut options = OpenOptions::new();
                options.create(true);
                if *append {
                    options.append(true);
                } else {
                    options.write(true).truncate(true);
                }
                let file = options.open(path).map_err(|e| format!("{name}: {e}"))?;
                *(if *fd == 2 { stderr } else { stdout }) = Out::File(file);
            }
            Redirect::Dup { fd, to } => {
                let source = if *to == 2 { &*stderr } else { &*stdout };
                let copy = source.try_clone().map_err(|e| e.to_string())?;
                *(if *fd == 2 { stderr } else { stdout }) = copy;
            }
        }
        Ok(())
    }

    fn redirect_target(&self, word: &Word) -> Result<(String, PathBuf), String> {
        let mut names = self.expand(word);
        if names.len() != 1 || names[0].is_empty() {
            return Err("redirect needs exactly one file name".into());
        }
        let name = names.remove(0);
        let path = if name == "/dev/null" || name.eq_ignore_ascii_case("nul") {
            PathBuf::from(r"\\.\NUL")
        } else {
            self.path(&name).map_err(|e| e.to_string())?
        };
        Ok((name, path))
    }

    /// Expands `~`, variables and globs. Variable values are never split or globbed.
    fn expand(&self, word: &Word) -> Vec<String> {
        let mut text = String::new();
        let mut pattern = String::new();
        let mut has_glob = false;
        let mut has_quotes = false;
        for (i, part) in word.iter().enumerate() {
            match part {
                Part::Bare(s) => {
                    let mut rest = s.as_str();
                    if i == 0
                        && let Some(after) = s.strip_prefix('~')
                        && (after.starts_with(['/', '\\']) || (after.is_empty() && word.len() == 1))
                        && let Some(home) = self.home()
                    {
                        let home = home.display().to_string();
                        pattern.push_str(&glob::Pattern::escape(&home));
                        text.push_str(&home);
                        rest = after;
                    }
                    has_glob |= rest.contains(['*', '?', '[']);
                    pattern.push_str(rest);
                    text.push_str(rest);
                }
                Part::Quoted(s) => {
                    has_quotes = true;
                    pattern.push_str(&glob::Pattern::escape(s));
                    text.push_str(s);
                }
                Part::Var { name, quoted } => {
                    has_quotes |= quoted;
                    let value = self.var(name).unwrap_or_default();
                    pattern.push_str(&glob::Pattern::escape(&value));
                    text.push_str(&value);
                }
            }
        }
        if text.is_empty() && !has_quotes {
            return Vec::new();
        }
        if has_glob {
            let matches = self.glob(&pattern);
            if !matches.is_empty() {
                return matches;
            }
        }
        vec![text]
    }

    fn glob(&self, pattern: &str) -> Vec<String> {
        let options = glob::MatchOptions {
            case_sensitive: false,
            require_literal_separator: true,
            require_literal_leading_dot: true,
        };
        let cwd = glob::Pattern::escape(&self.cwd.display().to_string());
        let full = Path::new(&cwd).join(pattern);
        let Ok(paths) = glob::glob_with(&full.to_string_lossy(), options) else {
            return Vec::new();
        };
        paths
            .flatten()
            .map(|p| p.strip_prefix(&self.cwd).unwrap_or(&p).display().to_string())
            .collect()
    }
}
