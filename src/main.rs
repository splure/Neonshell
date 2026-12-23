mod builtins;
mod editor;
mod parser;
mod shell;

use std::error::Error;
use std::io::{IsTerminal, Read, Write};
use std::sync::atomic::Ordering;

use rustyline::error::ReadlineError;
use rustyline::history::DefaultHistory;
use rustyline::{CompletionType, Config, Editor, EventHandler, KeyCode, KeyEvent, Modifiers};

use editor::LineHelper;
use shell::{INTERRUPTED, Shell};

fn main() {
    match start() {
        Ok(status) => std::process::exit(status),
        Err(err) => {
            eprintln!("neonshell: {err}");
            std::process::exit(1);
        }
    }
}

fn start() -> Result<i32, Box<dyn Error>> {
    // Ctrl+C also reaches the running child, which decides for itself; the shell survives.
    ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::Relaxed))?;
    let mut shell = Shell::new()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] if std::io::stdin().is_terminal() => interactive(&mut shell)?,
        [] => {
            let mut script = String::new();
            std::io::stdin().read_to_string(&mut script)?;
            shell.run_script(&script);
        }
        ["-c", script] => shell.run_script(script),
        ["-h" | "--help"] => println!("usage: neonshell [script | -c command]"),
        [file] if !file.starts_with('-') => {
            let path = shell.path(file)?;
            shell.source(&path).map_err(|err| format!("{file}: {err}"))?;
        }
        _ => return Err("usage: neonshell [script | -c command]".into()),
    }
    Ok(shell.exit.unwrap_or(shell.status))
}

fn interactive(shell: &mut Shell) -> Result<(), Box<dyn Error>> {
    let config = Config::builder()
        .history_ignore_space(true)
        .max_history_size(10_000)?
        .completion_type(CompletionType::Circular)
        .build();
    let mut editor = Editor::<LineHelper, DefaultHistory>::with_config(config)?;
    let tab = KeyEvent(KeyCode::Tab, Modifiers::NONE);
    editor.bind_sequence(tab, EventHandler::Conditional(Box::new(editor::AcceptHint)));
    editor.set_helper(Some(LineHelper::default()));

    let home = shell.home();
    let history_file = home.as_ref().map(|home| home.join(".neonshell_history"));
    if let Some(path) = &history_file
        && path.exists()
        && let Err(err) = editor.load_history(path)
    {
        eprintln!("neonshell: cannot load history: {err}");
    }
    shell.history = editor.history().iter().cloned().collect();

    anstyle_query::windows::enable_ansi_colors();
    if let Some(rc) = home.map(|home| home.join(".neonshellrc")).filter(|rc| rc.exists())
        && let Err(err) = shell.source(&rc)
    {
        eprintln!("neonshell: {}: {err}", rc.display());
    }

    while shell.exit.is_none() {
        // Programs may have changed the console mode; file completion uses the process directory.
        anstyle_query::windows::enable_ansi_colors();
        let _ = std::env::set_current_dir(&shell.cwd);
        if let Some(helper) = editor.helper_mut() {
            helper.refresh(shell);
        }
        set_title(&editor::short_cwd(shell));
        match editor.readline(&editor::prompt(shell)) {
            Ok(line) => {
                let line = editor::close_path_quote(&line).into_owned();
                if editor.add_history_entry(&line)? {
                    shell.history.push(line.clone());
                    if let Some(path) = &history_file {
                        let _ = editor.append_history(path);
                    }
                }
                INTERRUPTED.store(false, Ordering::Relaxed);
                set_title(&line);
                shell.run(&line);
            }
            Err(ReadlineError::Interrupted) => shell.status = 130,
            Err(ReadlineError::Eof) => break,
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

/// Shows the running command, or the folder while waiting for one.
fn set_title(title: &str) {
    let title: String = title.chars().filter(|c| !c.is_control()).take(100).collect();
    print!("\x1b]0;{title}\x07");
    let _ = std::io::stdout().flush();
}
