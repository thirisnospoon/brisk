//! `brisk.exe`, the executable's name before Litebrisk IDE. Copies that were installed then
//! still point at it: Start menu and Desktop shortcuts, Explorer's "Edit with Brisk", the
//! `brisk` command on PATH, and the updater of Brisk 0.7.3 and older, which looks for
//! `brisk.exe` in the package and starts it after an update. This program starts
//! `litebrisk-ide.exe` from its own folder with the same arguments and exits; Litebrisk IDE
//! then moves the shortcuts and menu entries to its own name.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let name = if cfg!(windows) { "litebrisk-ide.exe" } else { "litebrisk-ide" };
    let Some(exe) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(name))) else {
        return ExitCode::FAILURE;
    };
    let mut c = Command::new(exe);
    c.args(std::env::args_os().skip(1));
    if let Ok(cwd) = std::env::current_dir() {
        c.current_dir(cwd);
    }
    match c.spawn() {
        Ok(_) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
