#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod gallery;
#[cfg(windows)]
#[path = "../../gui/src/language.rs"]
mod language;

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    gallery::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("VMStudio Gallery requires Windows.");
}
