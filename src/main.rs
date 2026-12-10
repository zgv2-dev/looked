//! looked: a fast, custom-drawn file explorer for Windows.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod model;
mod scene;
#[cfg(test)]
mod svg_preview;
mod ui;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    if let Err(e) = win::run() {
        win::fatal(&format!("looked failed to start:\n\n{e}"));
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("looked is a Windows application.");
}
