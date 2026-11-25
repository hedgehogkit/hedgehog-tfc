//! Empties targets.
//!
//! Rules (SPEC.md, and Microsoft's guidance for privileged programs working in folders users can write to):
//! - A target folder is reached from the top of its drive one name at a time, never through a link, and every
//!   folder on the way stays open, unable to be renamed, moved or deleted, until the target is finished
//!   (`fs::open_anchored`). If that can't be had, the target is skipped and the window says so.
//! - Everything below is opened relative to its parent's handle, without following links, and what it really is
//!   (file, folder, link) is asked through the opened handle before anything is done to it. A folder being emptied
//!   is held the same way as the ones above it; one that another program could rename under the cleaner is left.
//! - Deletion happens through that same handle. A junction or symbolic link is removed itself; what it points to
//!   is never opened.
//! - A file in use is deleted if Windows allows; otherwise it is left exactly as it was and counted. Nothing is
//!   moved, re-permissioned or scheduled for deletion at restart (0.6.0, after the independent review): the cleaner
//!   only ever deletes, through a handle, there and then.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use windows::Win32::Storage::FileSystem::{DELETE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES};

use super::fs::{self, Anchored, FileId, Handle, OpenError, WalkError, ATTR_DIRECTORY, ATTR_REPARSE_POINT};
use crate::report::CleanResult;
use crate::targets::{is_kept_name, is_tmp_name, kept_inside, Target, TargetKind};

/// Folders nested deeper than this are left alone and counted as not removed.
const MAX_DEPTH: u32 = 1024;

const KEPT_OWN: &str = "kept the folder this cleaner is running from";
pub const KEPT_OUTLOOK: &str = "kept Outlook's attachment folder";
pub const SKIPPED_LINK: &str = "skipped: a link is in the way of this folder";
pub const SKIPPED_HELD: &str = "skipped: another program is holding this folder or one above it";

/// A moment during cleaning at which the tests step in and try to interfere (rename a folder, swap it for a link).
/// Nothing in the app itself listens.
pub enum Checkpoint<'a> {
    /// The target has been reached and checked; cleaning it is about to start.
    TargetOpened(&'a Target),
    /// A folder inside a target has been opened and checked; emptying it is about to start.
    FolderOpened { name: &'a [u16], depth: u32 },
}

pub struct Engine {
    /// The folder the cleaner runs from.
    own: Option<FileId>,
    /// That folder and every folder above it: none of them is ever removed.
    own_chain: Vec<FileId>,
    /// How far the run has got, for the window to show while it is in progress.
    progress: Arc<Progress>,
    checkpoint: Option<CheckpointFn>,
}

/// What the tests hand to `Engine::at_checkpoints`.
pub type CheckpointFn = Box<dyn FnMut(Checkpoint)>;

/// How far a run has got. Shared with the window, which reads it while the engine works.
#[derive(Default)]
pub struct Progress {
    /// Files (and links) found by `Engine::count`.
    pub total: AtomicU64,
    /// Files (and links) dealt with by `Engine::clean`: removed, or left and reported.
    pub handled: AtomicU64,
}

/// What the read-only walk found in one target.
#[derive(Default)]
struct Found {
    files: u64,
    links: u64,
    bytes: u64,
    kept_outlook: bool,
}

/// A real folder as far as the listing says (a link to a folder is not one: it is removed itself, like a file).
fn listed_as_folder(attributes: u32) -> bool {
    attributes & ATTR_DIRECTORY != 0 && attributes & ATTR_REPARSE_POINT == 0
}

/// What the `*.tmp` sweep deals with: plain `.tmp` files directly in the folder.
fn is_tmp_sweep_entry(e: &fs::Entry) -> bool {
    is_tmp_name(&e.name) && e.attributes & (ATTR_DIRECTORY | ATTR_REPARSE_POINT) == 0 && fs::is_plain_name(&e.name)
}

impl Engine {
    /// `own_folder` is the folder the cleaner's exe is in (people run tools straight from a zip, which Windows
    /// unpacks into Temp). It must be identifiable, or the engine refuses to start.
    pub fn new(own_folder: Option<&Path>) -> Result<Self, String> {
        let (mut own, mut own_chain) = (None, Vec::new());
        if let Some(folder) = own_folder {
            let cant = || "could not identify its own folder (run it from a folder on this PC)".to_string();
            // Where Windows really started the cleaner from, then that place reached the careful way, so the
            // identities recorded are those of the real folders.
            let started_from = fs::open_own_folder(&folder.to_string_lossy()).map_err(|_| cant())?;
            let real = fs::final_path(&started_from).ok_or_else(cant)?;
            let reached = fs::open_anchored(&real).map_err(|_| cant())?;
            let ids = reached.ids().ok_or_else(cant)?;
            let id = fs::file_id(&started_from).ok_or_else(cant)?;
            if ids.last() != Some(&id) {
                return Err(cant());
            }
            own = Some(id);
            own_chain = ids;
        }
        Ok(Engine { own, own_chain, progress: Arc::default(), checkpoint: None })
    }

    /// Reports progress into `progress` from now on, so another thread can show it.
    pub fn report_progress_in(&mut self, progress: Arc<Progress>) {
        self.progress = progress;
    }

    /// For tests: `f` is called at each `Checkpoint`.
    pub fn at_checkpoints(&mut self, f: CheckpointFn) {
        self.checkpoint = Some(f);
    }

    fn checkpoint(&mut self, c: Checkpoint) {
        if let Some(f) = self.checkpoint.as_mut() {
            f(c);
        }
    }

    /// Reaches a target folder and checks it is what and where it should be. The value returned keeps the folder
    /// and every folder above it where they are until it is dropped. On failure, the reason the target is skipped.
    fn open_target(&self, target: &Target) -> Result<Anchored, &'static str> {
        let expected = target.path.to_string_lossy().into_owned();
        let reached = match fs::open_anchored(&expected) {
            Ok(r) => r,
            Err(WalkError::NotFound) => return Err("not found"),
            Err(WalkError::Link) => return Err(SKIPPED_LINK),
            Err(WalkError::InUse) => return Err(SKIPPED_HELD),
            Err(WalkError::Other) => return Err("skipped: the folder could not be opened"),
        };
        // A second, independent check: where Windows says the opened folder is must be where it was asked for.
        let Some(real) = fs::final_path(reached.dir()) else {
            return Err("skipped: the folder's real location could not be confirmed");
        };
        if !fs::same_path(&real, &expected) {
            return Err("skipped: this folder is not where its path says");
        }
        if let Some(own) = self.own {
            match fs::file_id(reached.dir()) {
                Some(id) if id != own => {}
                _ => return Err(KEPT_OWN),
            }
        }
        Ok(reached)
    }

    pub fn clean(&mut self, target: &Target) -> CleanResult {
        let mut r = CleanResult::new(target.clone());
        let reached = match self.open_target(target) {
            Ok(reached) => reached,
            Err(note) => {
                r.note = Some(note.into());
                return r;
            }
        };
        self.checkpoint(Checkpoint::TargetOpened(target));
        match target.kind {
            TargetKind::Contents => self.clean_dir(reached.dir(), &mut r, 0, kept_inside(target)),
            TargetKind::TmpFiles => self.clean_tmp_files(reached.dir(), &mut r),
        }
        r
    }

    /// What `clean` would remove from this target, without removing it: the preview. Like `count`, it only lists
    /// folders, under the same checks and the same no-links rules as cleaning. No file is opened, nothing is opened
    /// for writing or deleting, no program is closed and nothing is changed. In the result, `files_deleted`,
    /// `links_removed` and `bytes_deleted` are what would go; a skipped target has its reason in `note`.
    pub fn preview(&self, target: &Target) -> CleanResult {
        let mut r = CleanResult::new(target.clone());
        let reached = match self.open_target(target) {
            Ok(reached) => reached,
            Err(note) => {
                r.note = Some(note.into());
                return r;
            }
        };
        let mut found = Found::default();
        match target.kind {
            TargetKind::Contents => self.survey_dir(reached.dir(), 0, kept_inside(target), &mut found),
            TargetKind::TmpFiles => {
                if let Ok(entries) = fs::list(reached.dir()) {
                    for e in entries.iter().filter(|e| is_tmp_sweep_entry(e)) {
                        found.files += 1;
                        found.bytes += e.size;
                    }
                }
            }
        }
        self.progress.total.fetch_add(found.files + found.links, Ordering::Relaxed);
        r.files_deleted = found.files.min(u32::MAX as u64) as u32;
        r.links_removed = found.links.min(u32::MAX as u64) as u32;
        r.bytes_deleted = found.bytes;
        if found.kept_outlook {
            r.note = Some(KEPT_OUTLOOK.into());
        }
        r
    }

    /// Counts the files `clean` would deal with in this target and adds them to the progress total, so the window
    /// can show how far a run has got. It only lists: the same checks and the same no-links rules as cleaning,
    /// nothing is opened for writing or deleting, and nothing is changed. The number is a guide for the progress
    /// bar only; cleaning never relies on it.
    pub fn count(&self, target: &Target) {
        let Ok(reached) = self.open_target(target) else { return };
        let mut found = Found::default();
        match target.kind {
            TargetKind::Contents => self.survey_dir(reached.dir(), 0, kept_inside(target), &mut found),
            TargetKind::TmpFiles => {
                let Ok(entries) = fs::list(reached.dir()) else { return };
                found.files = entries.iter().filter(|e| is_tmp_sweep_entry(e)).count() as u64;
            }
        }
        self.progress.total.fetch_add(found.files + found.links, Ordering::Relaxed);
    }

    /// The read-only walk behind `count` and `preview`: lists folders, opens nothing but folders, changes nothing.
    fn survey_dir(&self, dir: &Handle, depth: u32, kept: &[&str], found: &mut Found) {
        let Ok(entries) = fs::list(dir) else { return };
        for e in &entries {
            if is_kept_name(&e.name, kept) {
                found.kept_outlook = true;
                continue;
            }
            if !listed_as_folder(e.attributes) {
                // A file or a link: one thing to remove. A link's size is not counted: only the link goes.
                if e.attributes & ATTR_REPARSE_POINT != 0 {
                    found.links += 1;
                } else {
                    found.files += 1;
                    found.bytes += e.size;
                }
                continue;
            }
            if depth >= MAX_DEPTH {
                continue;
            }
            let Ok(h) = fs::open_child(dir, &e.name, FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY, fs::share_no_delete()) else {
                continue;
            };
            match fs::info(&h) {
                Ok(info) if info.directory && !info.is_link() => {}
                _ => continue,
            }
            match fs::file_id(&h) {
                Some(id) if !self.own_chain.contains(&id) => {}
                _ => continue, // the cleaner's own folder (or can't tell): cleaning leaves it too
            }
            self.survey_dir(&h, depth + 1, &[], found);
        }
    }

    /// `kept` names are left alone with everything in them (only ever given for the top of a target).
    fn clean_dir(&mut self, dir: &Handle, r: &mut CleanResult, depth: u32, kept: &[&str]) {
        let entries = match fs::list(dir) {
            Ok(v) => v,
            Err(_) => {
                r.failed += 1;
                return;
            }
        };
        for e in &entries {
            if is_kept_name(&e.name, kept) {
                r.note = Some(KEPT_OUTLOOK.into());
                continue;
            }
            self.remove(dir, &e.name, e.attributes, r, depth);
        }
    }

    fn remove(&mut self, dir: &Handle, name: &[u16], listed: u32, r: &mut CleanResult, depth: u32) {
        let listed_as_folder = listed_as_folder(listed);
        if !listed_as_folder {
            self.progress.handled.fetch_add(1, Ordering::Relaxed); // whatever happens to it below, it is dealt with
        }
        if !fs::is_plain_name(name) {
            r.failed += 1;
            return;
        }
        // The listing is only a hint for how to open the thing. What it is gets decided below, from the opened
        // handle.
        let mut can_delete = true;
        let h = if listed_as_folder {
            // A folder is held so that it can't be renamed or moved while it is being emptied. If another program
            // already holds it in a way that allows that, it is left alone with everything in it.
            match fs::open_child(dir, name, DELETE | FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY, fs::share_no_delete()) {
                Ok(h) => h,
                Err(OpenError::Gone) => return,
                // The folder itself is protected from deletion: still empty what's inside, leave the folder.
                Err(OpenError::Denied) => {
                    can_delete = false;
                    match fs::open_child(dir, name, FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY, fs::share_no_delete()) {
                        Ok(h) => h,
                        Err(OpenError::Gone) => return,
                        Err(_) => {
                            r.failed += 1;
                            return;
                        }
                    }
                }
                Err(OpenError::InUse) | Err(OpenError::Other) => {
                    r.failed += 1;
                    return;
                }
            }
        } else {
            match fs::open_child(dir, name, DELETE | FILE_READ_ATTRIBUTES, fs::share_all()) {
                Ok(h) => h,
                Err(OpenError::Gone) => return,
                Err(OpenError::InUse) => {
                    r.left_in_use += 1;
                    return;
                }
                Err(_) => {
                    r.failed += 1;
                    return;
                }
            }
        };
        let Ok(info) = fs::info(&h) else {
            r.failed += 1;
            return;
        };

        if info.is_link() {
            // Remove the link itself. Its target is never opened.
            if can_delete && fs::delete(&h).is_ok() {
                r.links_removed += 1;
            } else {
                r.failed += 1;
            }
            return;
        }

        if info.directory {
            if !listed_as_folder {
                r.failed += 1; // changed between listing and opening: leave it alone
                return;
            }
            match fs::file_id(&h) {
                Some(id) if self.own_chain.contains(&id) => {
                    r.note = Some(KEPT_OWN.into());
                    return;
                }
                Some(_) => {}
                None => {
                    r.failed += 1; // can't tell whether it is the cleaner's own folder: leave it
                    return;
                }
            }
            if depth >= MAX_DEPTH {
                r.failed += 1;
                return;
            }
            self.checkpoint(Checkpoint::FolderOpened { name, depth });
            self.clean_dir(&h, r, depth + 1, &[]);
            if can_delete {
                let _ = fs::delete(&h); // stays if anything inside was left
            }
            return;
        }

        if listed_as_folder {
            r.failed += 1; // listed as a folder, opened as a file: leave it alone
            return;
        }
        Self::delete_file(&h, info.size, r);
    }

    /// `*.tmp` files directly in the folder: not folders, not links, not subfolders.
    fn clean_tmp_files(&mut self, dir: &Handle, r: &mut CleanResult) {
        let entries = match fs::list(dir) {
            Ok(v) => v,
            Err(_) => {
                r.failed += 1;
                return;
            }
        };
        for e in &entries {
            if !is_tmp_sweep_entry(e) {
                continue;
            }
            self.progress.handled.fetch_add(1, Ordering::Relaxed);
            let h = match fs::open_child(dir, &e.name, DELETE | FILE_READ_ATTRIBUTES, fs::share_all()) {
                Ok(h) => h,
                Err(OpenError::Gone) => continue,
                Err(OpenError::InUse) => {
                    r.left_in_use += 1;
                    continue;
                }
                Err(_) => {
                    r.failed += 1;
                    continue;
                }
            };
            match fs::info(&h) {
                Ok(info) if !info.is_link() && !info.directory => Self::delete_file(&h, info.size, r),
                Ok(_) => {} // not a plain file after all: not ours to touch
                Err(_) => r.failed += 1,
            }
        }
    }

    /// Deletes a file through its handle. If Windows won't allow it (a program has the file loaded), the file is
    /// left exactly as it was, untouched, and counted: a restart and a second run remove it.
    fn delete_file(h: &Handle, size: u64, r: &mut CleanResult) {
        if fs::delete(h).is_ok() {
            r.bytes_deleted += size;
            r.files_deleted += 1;
        } else {
            r.left_in_use += 1;
        }
    }
}
