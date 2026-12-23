# Neonshell

A small Windows shell written in Rust.

Download `neonshell-setup.exe` from [Releases](https://github.com/splure/Neonshell/releases). It installs
to `C:\Program Files\Neonshell`, adds `neonshell` to PATH and the app to the Start menu; uninstall it
from Windows' settings. Typing `ncmd` in the Start menu, Win+R or a terminal opens it in `C:\`. The zip is the same without installing. Or build it yourself:

    cargo build --release --workspace
    target\release\neonshell-window    # in its own window
    target\release\neonshell           # inside an existing terminal
    neonshell script.txt               # run a file
    neonshell -c "echo hi | cat"       # run one command

Type `help` for the built-in commands and syntax.

- Backslashes are ordinary characters, so `cd C:\Users` just works. Quote with `'...'` or `"..."`. `cd My Folder` works without quotes.
- Variables are written `$NAME` or `${NAME}`; their values are never split on spaces.
- Programs in the current directory need `.\name`.
- `~/.neonshellrc` runs at startup, a good place for `alias` and `export` lines.
- The gray suggestion comes from the folder you are in: commands you typed there before, then names in
  it. They are kept in `~/.neonshell_suggestions`.
- Tab accepts the gray suggestion. Without one it completes the word, and pressing it again tries the next match.
- History is saved in `~/.neonshell_history`. Start a line with a space to keep it out.

Not supported: background jobs (`&`), command substitution (`$(...)`), `if`/`for`, and
piping or redirecting `source`.

## The window

`neonshell-window.exe` starts the `neonshell.exe` next to it, so keep the two together.

- Ctrl+C copies when text is selected and interrupts otherwise. Ctrl+V pastes.
- Right-click copies the selection, or pastes if there is none.
- Double-click selects a word, triple-click a line. Hold Shift to select in programs that use the mouse.
- Ctrl+Shift+T opens a tab, Ctrl+Shift+W or a middle-click closes one, and Ctrl+Tab switches.
- Ctrl+Plus, Ctrl+Minus and Ctrl+0 change the text size. Shift+PageUp and Shift+PageDown scroll.
- Ctrl+, opens the settings, which are kept in `~/.neonshell_settings`.
- "Show in Discord" can include the folder's name. The command you are running is never sent.
- The themes, sizes and spacing are all in `ui/src/lib.rs`.

`setup/build.sh` builds the installer and the zip's contents into `dist`.

Neonshell is under the MIT License (`LICENSE`). JetBrains Mono is bundled under the SIL Open Font License (`window/assets/OFL.txt`).
