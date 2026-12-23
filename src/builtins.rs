use std::fs::{self, Metadata};
use std::io::{self, IsTerminal, Read, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use crate::shell::{INTERRUPTED, In, Shell, Streams};

type Run = fn(&mut Shell, &[String], &mut Streams) -> io::Result<i32>;

pub struct Builtin {
    names: &'static [&'static str],
    usage: &'static str,
    about: &'static str,
    run: Run,
}

#[rustfmt::skip]
static BUILTINS: &[Builtin] = &[
    Builtin { names: &["cd"], usage: "cd [dir | -]", about: "Change directory (home by default)", run: cd },
    Builtin { names: &["pwd"], usage: "pwd", about: "Print the current directory", run: pwd },
    Builtin { names: &["ls", "dir"], usage: "ls [-a] [-l] [path...]", about: "List files", run: ls },
    Builtin { names: &["cat", "type"], usage: "cat [file...]", about: "Print files or piped input", run: cat },
    Builtin { names: &["mkdir", "md"], usage: "mkdir <dir...>", about: "Create directories, parents included", run: mkdir },
    Builtin { names: &["touch"], usage: "touch <file...>", about: "Create files or update their modified time", run: touch },
    Builtin { names: &["cp", "copy"], usage: "cp [-r] <from...> <to>", about: "Copy files (overwrites)", run: cp },
    Builtin { names: &["mv", "move"], usage: "mv <from...> <to>", about: "Move or rename files (overwrites)", run: mv },
    Builtin { names: &["rm", "del"], usage: "rm [-r] [-f] <path...>", about: "Delete permanently, not to the Recycle Bin", run: rm },
    Builtin { names: &["echo"], usage: "echo [-n] [text...]", about: "Print text", run: echo },
    Builtin { names: &["export", "set"], usage: "export [NAME=value...]", about: "Set variables, or list them", run: export },
    Builtin { names: &["unset"], usage: "unset <NAME...>", about: "Remove variables", run: unset },
    Builtin { names: &["alias"], usage: "alias [name='command'...]", about: "Set aliases, or list them", run: alias },
    Builtin { names: &["unalias"], usage: "unalias <name...>", about: "Remove aliases", run: unalias },
    Builtin { names: &["which"], usage: "which <name...>", about: "Show what a command name runs", run: which },
    Builtin { names: &["history"], usage: "history [count]", about: "Show previous commands", run: history },
    Builtin { names: &["clear", "cls"], usage: "clear", about: "Clear the screen", run: clear },
    Builtin { names: &["help"], usage: "help", about: "Show this list", run: help },
    Builtin { names: &["exit"], usage: "exit [status]", about: "Leave the shell", run: exit },
];

pub fn names<'a>() -> impl Iterator<Item = &'a str> {
    BUILTINS.iter().flat_map(|b| b.names).copied().chain(["source"])
}

pub fn find(name: &str) -> Option<&'static Builtin> {
    let is_drive = matches!(name.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic());
    let name = if is_drive { "cd" } else { name };
    BUILTINS.iter().find(|b| b.names.contains(&name))
}

/// `args[0]` is the name the builtin was called by.
pub fn run(builtin: &Builtin, shell: &mut Shell, args: &[String], mut io: Streams) -> i32 {
    // `D:` on its own switches drive.
    let args = if args[0].ends_with(':') { args } else { &args[1..] };
    let result = (builtin.run)(shell, args, &mut io).and_then(|status| {
        io.out.flush()?;
        Ok(status)
    });
    match result {
        Ok(status) => status,
        // The reader went away, as in `cat big.txt | head`.
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => 1,
        Err(err) => {
            let _ = io.out.flush();
            let _ = writeln!(io.err, "{}: {err}", builtin.names[0]);
            1
        }
    }
}

fn fail<T>(message: impl Into<String>) -> io::Result<T> {
    Err(io::Error::other(message.into()))
}

fn in_path<T>(name: &str, result: io::Result<T>) -> io::Result<T> {
    result.map_err(|err| io::Error::new(err.kind(), format!("{name}: {err}")))
}

fn check_interrupt() -> io::Result<()> {
    if INTERRUPTED.load(Ordering::Relaxed) { fail("interrupted") } else { Ok(()) }
}

/// Splits leading `-abc` options from operands; `--` ends the options.
fn options<'a>(args: &'a [String], allowed: &str) -> io::Result<(String, &'a [String])> {
    let mut found = String::new();
    for (i, arg) in args.iter().enumerate() {
        match arg.strip_prefix('-') {
            Some("-") => return Ok((found, &args[i + 1..])),
            Some(flags) if !flags.is_empty() => {
                if let Some(bad) = flags.chars().find(|c| !allowed.contains(*c)) {
                    return fail(format!("unknown option '{bad}' in {arg}"));
                }
                found.push_str(flags);
            }
            _ => return Ok((found, &args[i..])),
        }
    }
    Ok((found, &[]))
}

fn require(args: &[String]) -> io::Result<()> {
    if args.is_empty() { fail("missing argument (see 'help')") } else { Ok(()) }
}

fn cd(shell: &mut Shell, args: &[String], io: &mut Streams) -> io::Result<i32> {
    let target = match args {
        [] => match shell.home() {
            Some(home) => home,
            None => return fail("no home directory set"),
        },
        [dash] if dash == "-" => match shell.previous_dir.clone() {
            Some(dir) => {
                writeln!(io.out, "{}", dir.display())?;
                dir
            }
            None => return fail("no previous directory"),
        },
        [drive] if drive.len() == 2 && drive.ends_with(':') => PathBuf::from(format!("{drive}\\")),
        // Like cmd, take `cd My Folder` as one path: cd has no use for a second argument.
        words => shell.path(&words.join(" "))?,
    };
    if !in_path(&target.display().to_string(), fs::metadata(&target))?.is_dir() {
        return fail(format!("{}: not a directory", target.display()));
    }
    shell.previous_dir = Some(std::mem::replace(&mut shell.cwd, target));
    Ok(0)
}

fn pwd(shell: &mut Shell, _: &[String], io: &mut Streams) -> io::Result<i32> {
    writeln!(io.out, "{}", shell.cwd.display())?;
    Ok(0)
}

fn ls(shell: &mut Shell, args: &[String], io: &mut Streams) -> io::Result<i32> {
    let (flags, paths) = options(args, "al")?;
    let here = [".".to_string()];
    let paths = if paths.is_empty() { &here[..] } else { paths };
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for name in paths {
        let path = shell.path(name)?;
        let meta = in_path(name, fs::metadata(&path).or_else(|_| fs::symlink_metadata(&path)))?;
        if meta.is_dir() { dirs.push((name, path)) } else { files.push((name.clone(), meta)) }
    }
    print_entries(&files, &flags, io)?;
    for (i, (name, path)) in dirs.iter().enumerate() {
        if paths.len() > 1 {
            let gap = if i > 0 || !files.is_empty() { "\n" } else { "" };
            writeln!(io.out, "{gap}{name}:")?;
        }
        let mut entries = Vec::new();
        for entry in in_path(name, fs::read_dir(path))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let meta = entry.metadata()?;
            const HIDDEN: u32 = 0x2;
            let hidden = name.starts_with('.') || meta.file_attributes() & HIDDEN != 0;
            if !hidden || flags.contains('a') {
                entries.push((name, meta));
            }
        }
        entries.sort_by_cached_key(|(name, meta)| (!meta.is_dir(), name.to_lowercase()));
        print_entries(&entries, &flags, io)?;
    }
    Ok(0)
}

fn print_entries(entries: &[(String, Metadata)], flags: &str, io: &mut Streams) -> io::Result<()> {
    for (name, meta) in entries {
        if flags.contains('l') {
            let size = if meta.is_dir() { "-".into() } else { human_size(meta.len()) };
            let age = meta.modified().map(age).unwrap_or_default();
            write!(io.out, "{size:>9}  {age:>8}  ")?;
        }
        match (meta.is_dir(), io.tty) {
            (true, true) => writeln!(io.out, "\x1b[1;34m{name}\x1b[0m\\")?,
            (true, false) => writeln!(io.out, "{name}\\")?,
            _ => writeln!(io.out, "{name}")?,
        }
    }
    Ok(())
}

fn human_size(bytes: u64) -> String {
    let mut size = bytes as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if size < 1024.0 {
            return if unit == "B" { format!("{bytes} B") } else { format!("{size:.1} {unit}") };
        }
        size /= 1024.0;
    }
    format!("{size:.1} TB")
}

fn age(time: SystemTime) -> String {
    let secs = SystemTime::now().duration_since(time).map_or(0, |d| d.as_secs());
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86400),
    }
}

fn cat(shell: &mut Shell, args: &[String], io: &mut Streams) -> io::Result<i32> {
    if args.is_empty() {
        // Rust retries console reads after Ctrl+C, so waiting on the keyboard would get stuck.
        if matches!(io.input, In::Inherit) && io::stdin().is_terminal() {
            return fail("nothing to read: name a file or pipe something in");
        }
        copy_stream(&mut io.input, &mut io.out, io.tty)?;
    }
    for name in args {
        let mut file = in_path(name, fs::File::open(shell.path(name)?))?;
        copy_stream(&mut file, &mut io.out, io.tty)?;
    }
    Ok(0)
}

fn copy_stream(from: &mut dyn Read, to: &mut dyn Write, tty: bool) -> io::Result<()> {
    if tty {
        // The Windows console rejects invalid UTF-8, so replace it instead of failing.
        let mut bytes = Vec::new();
        from.read_to_end(&mut bytes)?;
        return to.write_all(String::from_utf8_lossy(&bytes).as_bytes());
    }
    let mut buf = vec![0; 64 * 1024];
    loop {
        check_interrupt()?;
        match from.read(&mut buf)? {
            0 => return Ok(()),
            n => to.write_all(&buf[..n])?,
        }
    }
}

fn mkdir(shell: &mut Shell, args: &[String], _: &mut Streams) -> io::Result<i32> {
    let (_, dirs) = options(args, "p")?;
    require(dirs)?;
    for name in dirs {
        in_path(name, fs::create_dir_all(shell.path(name)?))?;
    }
    Ok(0)
}

fn touch(shell: &mut Shell, args: &[String], _: &mut Streams) -> io::Result<i32> {
    require(args)?;
    for name in args {
        let path = shell.path(name)?;
        let file = fs::OpenOptions::new().create(true).append(true).open(path);
        in_path(name, file.and_then(|f| f.set_modified(SystemTime::now())))?;
    }
    Ok(0)
}

/// Pairs each source with its destination, placing sources inside `to` when it is a directory.
fn transfers(shell: &Shell, operands: &[String]) -> io::Result<Vec<(String, PathBuf, PathBuf)>> {
    let [sources @ .., to] = operands else {
        return fail("missing argument (see 'help')");
    };
    require(sources)?;
    let to_path = shell.path(to)?;
    let into_dir = to_path.is_dir();
    if sources.len() > 1 && !into_dir {
        return fail(format!("{to}: not a directory"));
    }
    sources
        .iter()
        .map(|name| {
            let from = shell.path(name)?;
            let dest = match from.file_name() {
                Some(file) if into_dir => to_path.join(file),
                _ => to_path.clone(),
            };
            Ok((name.clone(), from, dest))
        })
        .collect()
}

/// Component-wise and case-insensitive, matching how Windows compares paths.
fn contains(outer: &Path, inner: &Path) -> bool {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    lower(inner).starts_with(lower(outer))
}

fn cp(shell: &mut Shell, args: &[String], _: &mut Streams) -> io::Result<i32> {
    let (flags, operands) = options(args, "rR")?;
    for (name, from, to) in transfers(shell, operands)? {
        if in_path(&name, fs::metadata(&from))?.is_dir() {
            if flags.is_empty() {
                return fail(format!("{name}: is a directory (use -r)"));
            }
            if contains(&from, &to) {
                return fail(format!("{name}: cannot copy a directory into itself"));
            }
        }
        copy_tree(&from, &to)?;
    }
    Ok(0)
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    check_interrupt()?;
    let shown = from.display().to_string();
    if !in_path(&shown, fs::metadata(from))?.is_dir() {
        return in_path(&shown, fs::copy(from, to)).map(drop);
    }
    in_path(&to.display().to_string(), fs::create_dir_all(to))?;
    for entry in in_path(&shown, fs::read_dir(from))? {
        let entry = entry?;
        let path = entry.path();
        // Following directory links could loop forever.
        if entry.file_type()?.is_symlink() && path.is_dir() {
            return fail(format!("{}: directory links are not copied", path.display()));
        }
        copy_tree(&path, &to.join(entry.file_name()))?;
    }
    Ok(())
}

fn mv(shell: &mut Shell, args: &[String], _: &mut Streams) -> io::Result<i32> {
    let (_, operands) = options(args, "f")?;
    for (name, from, to) in transfers(shell, operands)? {
        match fs::rename(&from, &to) {
            // Another drive: copy fully, and only then delete the original.
            Err(err) if err.kind() == io::ErrorKind::CrossesDevices => {
                copy_tree(&from, &to)?;
                in_path(&name, remove(&from))?;
            }
            result => in_path(&name, result)?,
        }
    }
    Ok(0)
}

fn remove(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_symlink() {
        // Removes the link itself; directory links need remove_dir.
        return fs::remove_file(path).or_else(|_| fs::remove_dir(path));
    }
    if meta.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }
}

fn rm(shell: &mut Shell, args: &[String], _: &mut Streams) -> io::Result<i32> {
    let (flags, operands) = options(args, "rRf")?;
    let force = flags.contains('f');
    if !force {
        require(operands)?;
    }
    // Check everything before deleting anything.
    let mut targets = Vec::new();
    for name in operands {
        let path = shell.path(name)?;
        let holds_home = shell.home().is_some_and(|home| contains(&path, &home));
        if path.parent().is_none() || holds_home || contains(&path, &shell.cwd) {
            return fail(format!(
                "{name}: refusing to delete a drive root, your home, or the current directory"
            ));
        }
        match fs::symlink_metadata(&path) {
            Err(err) if force && err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return in_path(name, Err(err)),
            Ok(meta) if meta.is_dir() && !flags.contains(['r', 'R']) => {
                return fail(format!("{name}: is a directory (use -r)"));
            }
            Ok(_) => targets.push((name, path)),
        }
    }
    for (name, path) in targets {
        check_interrupt()?;
        in_path(name, remove(&path))?;
    }
    Ok(0)
}

fn echo(_: &mut Shell, args: &[String], io: &mut Streams) -> io::Result<i32> {
    match args {
        [flag, rest @ ..] if flag == "-n" => write!(io.out, "{}", rest.join(" "))?,
        _ => writeln!(io.out, "{}", args.join(" "))?,
    }
    Ok(0)
}

fn export(shell: &mut Shell, args: &[String], io: &mut Streams) -> io::Result<i32> {
    if args.is_empty() {
        for (name, value) in shell.vars() {
            writeln!(io.out, "{name}={value}")?;
        }
    }
    for arg in args {
        match arg.split_once('=') {
            Some((name, value)) if !name.is_empty() => shell.set_var(name, value),
            _ => return fail(format!("{arg}: expected NAME=value")),
        }
    }
    Ok(0)
}

fn unset(shell: &mut Shell, args: &[String], _: &mut Streams) -> io::Result<i32> {
    require(args)?;
    args.iter().for_each(|name| shell.unset_var(name));
    Ok(0)
}

fn alias(shell: &mut Shell, args: &[String], io: &mut Streams) -> io::Result<i32> {
    if args.is_empty() {
        for (name, value) in &shell.aliases {
            writeln!(io.out, "{name}='{value}'")?;
        }
    }
    for arg in args {
        match arg.split_once('=') {
            Some((name, value)) if !name.is_empty() => {
                shell.aliases.insert(name.into(), value.into());
            }
            _ => match shell.aliases.get(arg) {
                Some(value) => writeln!(io.out, "{arg}='{value}'")?,
                None => return fail(format!("{arg}: not defined")),
            },
        }
    }
    Ok(0)
}

fn unalias(shell: &mut Shell, args: &[String], _: &mut Streams) -> io::Result<i32> {
    require(args)?;
    for name in args {
        if shell.aliases.remove(name).is_none() {
            return fail(format!("{name}: not defined"));
        }
    }
    Ok(0)
}

fn which(shell: &mut Shell, args: &[String], io: &mut Streams) -> io::Result<i32> {
    require(args)?;
    let mut status = 0;
    for name in args {
        if let Some(value) = shell.aliases.get(name) {
            writeln!(io.out, "{name}: alias for '{value}'")?;
        } else if names().any(|n| n == name) {
            writeln!(io.out, "{name}: shell builtin")?;
        } else if let Some(path) = shell.resolve(name) {
            writeln!(io.out, "{}", path.display())?;
        } else {
            writeln!(io.err, "{name}: not found")?;
            status = 1;
        }
    }
    Ok(status)
}

fn history(shell: &mut Shell, args: &[String], io: &mut Streams) -> io::Result<i32> {
    let total = shell.history.len();
    let count = match args.first() {
        Some(arg) => match arg.parse() {
            Ok(count) => count,
            Err(_) => return fail(format!("{arg}: expected a number")),
        },
        None => total,
    };
    let skip = total.saturating_sub(count);
    for (i, line) in shell.history.iter().enumerate().skip(skip) {
        writeln!(io.out, "{:>5}  {line}", i + 1)?;
    }
    Ok(0)
}

fn clear(_: &mut Shell, _: &[String], io: &mut Streams) -> io::Result<i32> {
    if io.tty {
        write!(io.out, "\x1b[2J\x1b[3J\x1b[H")?;
    }
    Ok(0)
}

fn help(_: &mut Shell, _: &[String], io: &mut Streams) -> io::Result<i32> {
    for b in BUILTINS {
        let also = match &b.names[1..] {
            [] => String::new(),
            names => format!(" (also: {})", names.join(", ")),
        };
        writeln!(io.out, "  {:<27} {}{also}", b.usage, b.about)?;
    }
    writeln!(io.out, "  {:<27} Run commands from a file", "source <file>")?;
    writeln!(io.out, "\nAnything else runs as a program from PATH.")?;
    writeln!(io.out, "Syntax: a | b   a && b   a || b   a ; b   < in   > out   >> out   2> err   2>&1")?;
    writeln!(io.out, "        $VAR  ${{VAR}}  $?   'literal'   \"with $VAR\"   *.txt   ~\\dir   # comment")?;
    Ok(0)
}

fn exit(shell: &mut Shell, args: &[String], _: &mut Streams) -> io::Result<i32> {
    let status = match args.first() {
        Some(arg) => match arg.parse() {
            Ok(status) => status,
            Err(_) => return fail(format!("{arg}: expected a number")),
        },
        None => shell.status,
    };
    shell.exit = Some(status);
    Ok(status)
}
