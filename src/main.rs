//! Hedgehog TFC - Temp File Cleaner. The exe takes no command line and reads no settings file.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    tempcleaner::win::ui::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Temp File Cleaner runs on Windows 10 and 11 only.");
}
