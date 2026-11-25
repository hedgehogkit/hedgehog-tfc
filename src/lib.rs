//! Hedgehog TFC - Temp File Cleaner. See SPEC.md.
//!
//! `supported` says which systems it runs on. `targets` and `report` are the rules: the fixed list of locations, the checks that refuse anything else, and the
//! summary shown at the end. They have no Windows-only code and are tested on Windows and Linux. `win` is the Windows app: the
//! cleaning engine, closing programs, reading the machine's layout, and the window.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod report;
pub mod supported;
pub mod targets;

#[cfg(windows)]
pub mod win;
