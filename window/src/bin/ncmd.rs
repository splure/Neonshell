//! `ncmd`: opens the Neonshell window in C:\, from anywhere.

#![windows_subsystem = "windows"]

use std::process::Command;

fn main() -> std::io::Result<()> {
    let window = std::env::current_exe()?.with_file_name("neonshell-window.exe");
    Command::new(window).current_dir(r"C:\").spawn().map(drop)
}
