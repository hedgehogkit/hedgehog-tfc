//! What one location gave up, and the short summary shown on screen at the end. Nothing is saved to a file.

use crate::targets::Target;

/// The name in the title bar (owner, 2026-11-25: the Hedgehog family; no site or personal name). The exe is
/// `HedgehogTFC.exe`.
pub const PRODUCT: &str = "Hedgehog TFC - Temp File Cleaner";

/// What one location gave up.
#[derive(Clone, Debug)]
pub struct CleanResult {
    pub target: Target,
    pub bytes_deleted: u64,
    pub files_deleted: u32,
    /// In use and left exactly as they were (Windows would not let them be deleted).
    pub left_in_use: u32,
    /// Could not be removed for another reason.
    pub failed: u32,
    /// Junctions and symbolic links removed without following them.
    pub links_removed: u32,
    pub note: Option<String>,
}

impl CleanResult {
    pub fn new(target: Target) -> Self {
        CleanResult {
            target,
            bytes_deleted: 0,
            files_deleted: 0,
            left_in_use: 0,
            failed: 0,
            links_removed: 0,
            note: None,
        }
    }
}

pub fn total_freed(rs: &[CleanResult]) -> u64 {
    rs.iter().map(|r| r.bytes_deleted).sum()
}

/// Files in use that were left in place.
pub fn total_left(rs: &[CleanResult]) -> u32 {
    rs.iter().map(|r| r.left_in_use).sum()
}

/// Things that could not be removed for another reason.
pub fn total_failed(rs: &[CleanResult]) -> u32 {
    rs.iter().map(|r| r.failed).sum()
}

/// "1 file was" / "14 files were".
fn files_were(n: u32) -> String {
    if n == 1 {
        "1 file was".to_string()
    } else {
        format!("{n} files were")
    }
}

/// The summary shown when the run finishes, e.g.
/// `Done. Freed 1.2 GB. 14 files were in use and left in place: restart Windows and run the cleaner again to remove
/// them.`
pub fn summary(results: &[CleanResult]) -> String {
    let mut s = format!("Done. Freed {}.", size(total_freed(results)));
    let (left, failed) = (total_left(results), total_failed(results));
    if left > 0 {
        s.push_str(&format!(
            " {} in use and left in place: restart Windows and run the cleaner again to remove {}.",
            files_were(left),
            if left == 1 { "it" } else { "them" }
        ));
    }
    if failed > 0 {
        let items = if failed == 1 { "1 item".to_string() } else { format!("{failed} items") };
        s.push_str(&format!(" {items} could not be removed."));
    }
    s
}

/// The summary shown when a preview finishes. `results` come from `Engine::preview`: nothing has been removed.
pub fn preview_summary(results: &[CleanResult]) -> String {
    let files: u64 = results.iter().map(|r| r.files_deleted as u64 + r.links_removed as u64).sum();
    let files = if files == 1 { "1 file".to_string() } else { format!("{files} files") };
    format!(
        "Preview: nothing has been deleted. Would free {} ({files}). Files still in use when you click Start are left in place.",
        size(total_freed(results))
    )
}

/// One line of the preview's list for a location, or `None` if there is nothing to say about it.
pub fn preview_line(r: &CleanResult) -> Option<String> {
    let n = r.files_deleted as u64 + r.links_removed as u64;
    let mut line = match n {
        0 => String::new(),
        1 => format!("{}: 1 file, {}", r.target.label, size(r.bytes_deleted)),
        n => format!("{}: {n} files, {}", r.target.label, size(r.bytes_deleted)),
    };
    if let Some(note) = &r.note {
        if line.is_empty() {
            line = format!("{}: {note}", r.target.label);
        } else {
            line.push_str(&format!(" ({note})"));
        }
    }
    (!line.is_empty()).then_some(line)
}

pub fn size(bytes: u64) -> String {
    const KB: u64 = 1 << 10;
    const MB: u64 = 1 << 20;
    const GB: u64 = 1 << 30;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.0} KB", bytes as f64 / KB as f64)
    } else {
        format!("{bytes} B")
    }
}
