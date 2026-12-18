//! The cleaner itself, run for real against a fake machine on Windows: every junk file goes, every keeper stays,
//! and it refuses what it should. These need administrator rights (to create links), which CI runners have.

#![cfg(windows)]

mod common;

use std::fs;
use std::os::windows::fs::{symlink_dir, symlink_file, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use common::FakeMachine;
use tempcleaner::report::{self, CleanResult};
use tempcleaner::targets;
use tempcleaner::win::engine::{Checkpoint, Engine, Progress, SKIPPED_HELD, SKIPPED_LINK};
use tempcleaner::win::fs::HandleDisk;

fn clean_all(m: &FakeMachine) -> Vec<CleanResult> {
    let mut engine = Engine::new(m.layout.own_folder.as_deref()).expect("engine");
    targets::build(&m.layout, &HandleDisk).iter().map(|t| engine.clean(t)).collect()
}

fn for_label<'a>(rs: &'a [CleanResult], label: &str) -> &'a CleanResult {
    rs.iter().find(|r| r.target.label == label).unwrap_or_else(|| panic!("no result for {label}"))
}

fn all_keepers_stay(m: &FakeMachine) {
    for k in &m.keepers {
        assert!(k.is_file(), "deleted a keeper: {}", k.display());
    }
}

#[test]
fn every_junk_file_goes_and_every_keeper_stays() {
    let m = FakeMachine::new();
    clean_all(&m);
    for j in &m.junk {
        assert!(!j.exists(), "junk left behind: {}", j.display());
    }
    all_keepers_stay(&m);
}

/// The count that sizes the progress bar: it changes nothing, doesn't look through links, and comes to exactly the
/// number of things the clean then deals with.
#[test]
fn counting_first_changes_nothing_and_matches_what_is_then_cleaned() {
    use std::sync::atomic::Ordering;
    let m = FakeMachine::new();
    // A link in Temp to a folder with a file in it: one thing to remove (the link), not the folder's contents.
    let docs = m.p(r"Users\alice\Documents");
    let link = m.p(r"Users\alice\AppData\Local\Temp\link-to-documents");
    symlink_dir(&docs, &link).unwrap();
    let before = everything_under(&m.root);

    let progress = std::sync::Arc::new(Progress::default());
    let mut engine = Engine::new(m.layout.own_folder.as_deref()).expect("engine");
    engine.report_progress_in(progress.clone());
    let all = targets::build(&m.layout, &HandleDisk);
    for t in &all {
        engine.count(t);
    }
    assert_eq!(everything_under(&m.root), before, "counting changed nothing");
    assert_eq!(progress.total.load(Ordering::Relaxed), m.junk.len() as u64 + 1, "every junk file, and the link");
    assert_eq!(progress.handled.load(Ordering::Relaxed), 0);

    for t in &all {
        engine.clean(t);
    }
    assert_eq!(progress.handled.load(Ordering::Relaxed), progress.total.load(Ordering::Relaxed), "the bar ends full");
    for j in &m.junk {
        assert!(!j.exists(), "junk left behind: {}", j.display());
    }
    all_keepers_stay(&m);
}

/// Outlook's attachment folder inside INetCache is left alone with everything in it, and the window says so.
#[test]
fn outlooks_attachment_folder_is_kept() {
    let m = FakeMachine::new();
    let rs = clean_all(&m);
    let kept = m.p(r"Users\alice\AppData\Local\Microsoft\Windows\INetCache\Content.Outlook\AB12CD34\budget (edited).xlsx");
    assert!(kept.is_file(), "the edited attachment is still there");
    assert!(!m.p(r"Users\alice\AppData\Local\Microsoft\Windows\INetCache\IE\a.htm").exists(), "the rest of INetCache is cleaned");
    let r = for_label(&rs, "alice: Internet Explorer / WebView cache");
    assert_eq!(r.note.as_deref(), Some(tempcleaner::win::engine::KEPT_OUTLOOK));
    assert_eq!(r.failed + r.left_in_use, 0, "kept on purpose, not counted as a problem");
    all_keepers_stay(&m);
}

/// The preview: it changes nothing at all, and what it says would go is exactly what the clean then removes.
#[test]
fn a_preview_changes_nothing_and_matches_what_is_then_cleaned() {
    let m = FakeMachine::new();
    let docs = m.p(r"Users\alice\Documents");
    symlink_dir(&docs, m.p(r"Users\alice\AppData\Local\Temp\link-to-documents")).unwrap();
    let before = everything_under(&m.root);

    let all = targets::build(&m.layout, &HandleDisk);
    let engine = Engine::new(m.layout.own_folder.as_deref()).expect("engine");
    let previewed: Vec<CleanResult> = all.iter().map(|t| engine.preview(t)).collect();
    assert_eq!(everything_under(&m.root), before, "the preview changed nothing");
    for j in &m.junk {
        assert!(j.is_file(), "the preview removed {}", j.display());
    }

    let cleaned = clean_all(&m);
    assert_eq!(previewed.len(), cleaned.len());
    for (p, c) in previewed.iter().zip(&cleaned) {
        let what = &p.target.label;
        assert_eq!(p.target.path, c.target.path);
        assert_eq!(p.files_deleted, c.files_deleted, "files in {what}");
        assert_eq!(p.links_removed, c.links_removed, "links in {what}");
        assert_eq!(p.bytes_deleted, c.bytes_deleted, "size of {what}");
        assert_eq!(p.note, c.note, "note for {what}");
    }
    assert_eq!(report::total_freed(&previewed), m.junk.len() as u64 * 1000);
    assert!(report::preview_summary(&previewed).starts_with("Preview: nothing has been deleted. Would free "));
    all_keepers_stay(&m);
}

/// Every file, folder and link under `root`, without following links.
fn everything_under(root: &Path) -> std::collections::BTreeSet<PathBuf> {
    let mut seen = std::collections::BTreeSet::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for e in fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if fs::symlink_metadata(&p).map(|m| m.is_dir()).unwrap_or(false) {
                todo.push(p.clone());
            }
            seen.insert(p);
        }
    }
    seen
}

/// The cleaner only removes. A full run over every location leaves nothing behind that wasn't there before: no
/// report, no log, no temp file of its own, anywhere on the fake machine, including outside the cleaned folders.
#[test]
fn a_full_run_creates_no_new_files() {
    let m = FakeMachine::new();
    let before = everything_under(&m.root);
    clean_all(&m);
    let after = everything_under(&m.root);
    let new: Vec<_> = after.difference(&before).collect();
    assert!(new.is_empty(), "created by the run: {new:?}");
    assert!(after.len() < before.len(), "and it did clean");
}

#[test]
fn cleaned_folders_themselves_stay() {
    let m = FakeMachine::new();
    let ts = targets::build(&m.layout, &HandleDisk);
    clean_all(&m);
    for t in &ts {
        assert!(t.path.is_dir(), "{}", t.path.display());
    }
    // ...and they are empty of what was inside them.
    assert_eq!(fs::read_dir(m.p(r"Users\alice\AppData\Local\Temp")).unwrap().count(), 0);
}

#[test]
fn report_counts_what_was_freed() {
    let m = FakeMachine::new();
    let rs = clean_all(&m);
    assert_eq!(report::total_freed(&rs), m.junk.len() as u64 * 1000);
    assert_eq!(report::summary(&rs), format!("Done. Freed {}.", report::size(m.junk.len() as u64 * 1000)));
}

#[test]
fn a_link_inside_temp_is_removed_without_touching_its_target() {
    let m = FakeMachine::new();
    let docs = m.p(r"Users\alice\Documents");
    let link = m.p(r"Users\alice\AppData\Local\Temp\link-to-documents");
    symlink_dir(&docs, &link).unwrap();
    let rs = clean_all(&m);
    assert!(fs::symlink_metadata(&link).is_err(), "the link itself is gone");
    assert!(docs.join("taxes.xlsx").is_file());
    assert_eq!(for_label(&rs, "alice: Temp").links_removed, 1);
    all_keepers_stay(&m);
}

#[test]
fn a_file_link_inside_temp_is_removed_without_touching_its_target() {
    let m = FakeMachine::new();
    let target = m.p(r"Users\alice\Documents\taxes.xlsx");
    let link = m.p(r"Users\alice\AppData\Local\Temp\taxes-link.xlsx");
    symlink_file(&target, &link).unwrap();
    let rs = clean_all(&m);
    assert!(fs::symlink_metadata(&link).is_err(), "the link itself is gone");
    assert!(target.is_file());
    assert_eq!(fs::read(&target).unwrap().len(), 1000, "the target is unchanged");
    assert_eq!(for_label(&rs, "alice: Temp").links_removed, 1);
}

#[test]
fn a_junction_inside_temp_is_removed_without_touching_its_target() {
    let m = FakeMachine::new();
    let docs = m.p(r"Users\alice\Documents");
    let link = m.p(r"Users\alice\AppData\Local\Temp\sub\junction");
    let made = Command::new("cmd.exe").arg("/c").arg("mklink").arg("/J").arg(&link).arg(&docs).output().unwrap();
    assert!(made.status.success() && link.is_dir(), "mklink /J failed");
    let rs = clean_all(&m);
    assert!(fs::symlink_metadata(&link).is_err(), "the junction itself is gone");
    assert!(docs.join("taxes.xlsx").is_file());
    assert_eq!(for_label(&rs, "alice: Temp").links_removed, 1);
    all_keepers_stay(&m);
}

#[test]
fn broken_links_inside_a_browser_cache_are_removed() {
    let m = FakeMachine::new();
    let cache = m.p(r"Users\alice\AppData\Local\Google\Chrome\User Data\Default\Cache");
    let gone = m.p(r"Users\alice\gone");
    let (dir_link, file_link) = (cache.join("dangling-dir"), cache.join("Cache_Data").join("dangling-file"));
    symlink_dir(gone.join("dir"), &dir_link).unwrap();
    symlink_file(gone.join("file"), &file_link).unwrap();
    let rs = clean_all(&m);
    assert!(fs::symlink_metadata(&dir_link).is_err(), "the broken folder link is gone");
    assert!(fs::symlink_metadata(&file_link).is_err(), "the broken file link is gone");
    assert!(!gone.exists(), "nothing was created where the links pointed");
    let r = for_label(&rs, "alice: Chrome (Default) Cache");
    assert_eq!(r.links_removed, 2);
    assert_eq!(r.failed, 0);
    all_keepers_stay(&m);
}

#[test]
fn a_temp_folder_that_is_itself_a_link_is_skipped() {
    let m = FakeMachine::new();
    let temp = m.p(r"Users\bob\AppData\Local\Temp");
    fs::remove_dir_all(&temp).unwrap();
    symlink_dir(m.p(r"Users\bob\Documents"), &temp).unwrap();
    let rs = clean_all(&m);
    assert!(m.p(r"Users\bob\Documents\taxes.xlsx").is_file());
    assert_eq!(for_label(&rs, "bob: Temp").note.as_deref(), Some(SKIPPED_LINK));
    assert!(fs::symlink_metadata(&temp).is_ok(), "the link is left as it was");
    all_keepers_stay(&m);
}

#[test]
fn a_temp_folder_reached_through_a_link_higher_up_is_skipped() {
    let m = FakeMachine::new();
    // bob's AppData\Local is replaced by a link to another folder that has its own "Temp" inside.
    let local = m.p(r"Users\bob\AppData\Local");
    let elsewhere = m.p(r"Elsewhere\Local");
    fs::create_dir_all(elsewhere.join("Temp")).unwrap();
    let bystander = elsewhere.join("Temp").join("not-bobs-temp-file.txt");
    fs::write(&bystander, "keep").unwrap();
    fs::remove_dir_all(&local).unwrap();
    symlink_dir(&elsewhere, &local).unwrap();

    let rs = clean_all(&m);
    assert!(bystander.is_file(), "a file reached through the link must not be touched");
    let r = for_label(&rs, "bob: Temp");
    assert_eq!(r.note.as_deref(), Some(SKIPPED_LINK), "refused on the way down, before anything beyond the link is opened");
    assert_eq!(r.files_deleted, 0);
    // alice is unaffected.
    assert!(!m.p(r"Users\alice\AppData\Local\Temp\setup.log").exists());
}

#[test]
fn the_cleaners_own_folder_is_kept_when_run_from_temp() {
    let mut m = FakeMachine::new();
    let own = m.p(r"Users\alice\AppData\Local\Temp\Temp1_TempCleaner.zip");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("TempCleaner.exe"), "exe").unwrap();
    m.layout.own_folder = Some(own.clone());
    let rs = clean_all(&m);
    assert!(own.join("TempCleaner.exe").is_file());
    assert!(!m.p(r"Users\alice\AppData\Local\Temp\setup.log").exists());
    assert_eq!(for_label(&rs, "alice: Temp").note.as_deref(), Some("kept the folder this cleaner is running from"));
}

#[test]
fn read_only_and_hidden_files_are_still_removed() {
    let m = FakeMachine::new();
    let f = m.p(r"Users\alice\AppData\Local\Temp\read-only.tmp");
    fs::write(&f, "x").unwrap();
    let hide = Command::new("attrib.exe").arg("+R").arg("+H").arg(&f).status().unwrap();
    assert!(hide.success());
    assert!(fs::metadata(&f).unwrap().permissions().readonly());
    clean_all(&m);
    assert!(!f.exists());
}

#[test]
fn a_file_another_program_has_open_is_left_and_reported() {
    let m = FakeMachine::new();
    let f = m.p(r"Users\alice\AppData\Local\Temp\setup.log");
    // Open the way most programs do: nobody else may delete it meanwhile.
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(&f).unwrap();
    let rs = clean_all(&m);
    assert!(f.is_file(), "the file in use stays where it is");
    let r = for_label(&rs, "alice: Temp");
    assert_eq!(r.left_in_use, 1);
    assert!(!m.p(r"Users\alice\AppData\Local\Temp\sub").exists(), "everything else in Temp still goes");
    assert!(report::summary(&rs).contains("1 file was in use and left in place"));
    drop(held);
}

fn load(path: &Path) -> windows::Win32::Foundation::HMODULE {
    use windows::core::PCWSTR;
    use windows::Win32::System::LibraryLoader::{LoadLibraryExW, DONT_RESOLVE_DLL_REFERENCES};
    let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, DONT_RESOLVE_DLL_REFERENCES) }.expect("load")
}

/// A file a program has loaded can't be deleted. It is left exactly as it was (same place, same permissions and
/// owner, same attributes) and counted; nothing is moved or created anywhere, and nothing is left for a restart
/// to do. Once the program lets go, a second run removes it.
#[test]
fn a_loaded_file_is_left_exactly_as_it_was_and_counted() {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Foundation::FreeLibrary;

    let m = FakeMachine::new();
    let windows = PathBuf::from(tempcleaner::win::fs::windows_dir().expect("Windows folder"));
    let loaded = m.p(r"Users\alice\AppData\Local\Temp\loaded.dll");
    fs::copy(windows.join("System32").join("version.dll"), &loaded).unwrap();
    let permissions = |p: &Path| {
        let out = Command::new("icacls.exe").arg(p).output().unwrap();
        let owner = Command::new("cmd.exe").arg("/c").arg("dir").arg("/q").arg(p).output().unwrap();
        // Of `dir /q` only the file's own line (date, size, owner): the rest includes the disk's free space.
        let owner = String::from_utf8_lossy(&owner.stdout).lines().filter(|l| l.contains("loaded.dll")).collect::<Vec<_>>().join("\n");
        assert!(!owner.is_empty(), "dir /q listed the file");
        format!("{}{owner}", String::from_utf8_lossy(&out.stdout))
    };
    let holding_folders = || {
        fs::read_dir(&windows)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().to_lowercase().starts_with("tempcleaner-hold"))
            .count()
    };
    let (permissions_before, attributes_before, holds_before) =
        (permissions(&loaded), fs::metadata(&loaded).unwrap().file_attributes(), holding_folders());
    let module = load(&loaded);
    let before = everything_under(&m.root);

    let rs = clean_all(&m);
    let r = for_label(&rs, "alice: Temp");
    assert_eq!((r.left_in_use, r.failed), (1, 0));
    assert!(loaded.is_file(), "still where it was");
    assert_eq!(permissions(&loaded), permissions_before, "permissions and owner untouched");
    assert_eq!(fs::metadata(&loaded).unwrap().file_attributes(), attributes_before, "attributes untouched");
    let new: Vec<_> = everything_under(&m.root).difference(&before).cloned().collect();
    assert!(new.is_empty(), "nothing created or moved: {new:?}");
    assert_eq!(holding_folders(), holds_before, "no holding folder in the Windows folder");
    assert!(report::summary(&rs)
        .contains("1 file was in use and left in place: restart Windows and run the cleaner again to remove it."));
    all_keepers_stay(&m);

    unsafe { FreeLibrary(module) }.unwrap();
    let again = clean_all(&m);
    assert!(!loaded.exists(), "gone on the next run, once nothing is using it");
    assert_eq!(for_label(&again, "alice: Temp").left_in_use, 0);
}

// ---- Interference: someone else acting on the folders while the cleaner works ----

fn text(name: &[u16]) -> String {
    String::from_utf16_lossy(name)
}

/// Tries to move `dir` to `to`; if that works, puts it back. Returns whether the move was possible.
fn can_move(dir: &Path, to: &Path) -> bool {
    let moved = fs::rename(dir, to).is_ok();
    if moved {
        let _ = fs::rename(to, dir);
    }
    moved
}

/// From the moment a target has been reached and checked until it is finished, neither it nor any folder above it
/// can be renamed or moved, so it stays where it was checked. Tried at a fixed point (right after the check), not
/// by racing.
#[test]
fn a_target_and_every_folder_above_it_stay_put_while_it_is_cleaned() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let m = FakeMachine::new();
    let temp = m.p(r"Users\alice\AppData\Local\Temp");
    let chain = vec![
        temp.clone(),
        m.p(r"Users\alice\AppData\Local"),
        m.p(r"Users\alice\AppData"),
        m.p(r"Users\alice"),
        m.p("Users"),
        m.root.clone(),
    ];
    for dir in &chain {
        let aside = dir.with_file_name(format!("{}-aside", dir.file_name().unwrap().to_string_lossy()));
        assert!(can_move(dir, &aside), "before cleaning, {} can be moved", dir.display());
    }

    let tried: Rc<RefCell<Vec<(PathBuf, bool)>>> = Rc::default();
    let (log, dirs) = (tried.clone(), chain.clone());
    let mut engine = Engine::new(None).expect("engine");
    engine.at_checkpoints(Box::new(move |c| {
        if let Checkpoint::TargetOpened(t) = c {
            if t.label == "alice: Temp" {
                for dir in &dirs {
                    let aside = dir.with_file_name(format!("{}-aside", dir.file_name().unwrap().to_string_lossy()));
                    log.borrow_mut().push((dir.clone(), can_move(dir, &aside)));
                }
            }
        }
    }));
    let rs: Vec<CleanResult> = targets::build(&m.layout, &HandleDisk).iter().map(|t| engine.clean(t)).collect();

    let tried = tried.borrow();
    assert_eq!(tried.len(), chain.len(), "every folder was tried while the target was open");
    for (dir, moved) in tried.iter() {
        assert!(!moved, "{} could be moved while the target was being cleaned", dir.display());
    }
    assert!(for_label(&rs, "alice: Temp").files_deleted > 0, "and the target was still cleaned");
    assert!(!m.p(r"Users\alice\AppData\Local\Temp\setup.log").exists());
    all_keepers_stay(&m);
    assert!(can_move(&temp, &temp.with_file_name("Temp-aside")), "afterwards the folder is let go");
}

/// The same for a folder inside a target, from the moment it has been opened and checked: it can't be moved out
/// of the temp tree (or removed and replaced) while it is being emptied.
#[test]
fn a_folder_being_emptied_cannot_be_moved_out_from_under_the_cleaner() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let m = FakeMachine::new();
    let sub = m.p(r"Users\alice\AppData\Local\Temp\sub");
    let outside = m.p(r"Users\alice\Documents\moved-here");
    assert!(sub.join("deep").join("x.bin").is_file());

    let tried: Rc<RefCell<Vec<bool>>> = Rc::default();
    let (log, from, to) = (tried.clone(), sub.clone(), outside.clone());
    let mut engine = Engine::new(None).expect("engine");
    engine.at_checkpoints(Box::new(move |c| {
        if let Checkpoint::FolderOpened { name, depth: 0 } = c {
            // Once: bob's Temp has a folder of the same name, cleaned later.
            if text(name) == "sub" && log.borrow().is_empty() {
                log.borrow_mut().push(fs::rename(&from, &to).is_ok());
                log.borrow_mut().push(fs::remove_dir_all(&from).is_ok() && symlink_dir(to.parent().unwrap(), &from).is_ok());
            }
        }
    }));
    for t in &targets::build(&m.layout, &HandleDisk) {
        engine.clean(t);
    }
    assert_eq!(*tried.borrow(), vec![false, false], "moving it and swapping it for a link were both refused");
    assert!(!outside.exists(), "nothing ended up outside the temp folder");
    assert!(m.p(r"Users\alice\Documents\taxes.xlsx").is_file());
    all_keepers_stay(&m);
}

fn open_for_delete(dir: &Path) -> fs::File {
    const DELETE: u32 = 0x0001_0000;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    fs::OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(dir)
        .expect("open the folder the way a program about to rename it would")
}

/// If another program already holds a target (or a folder above it) in a way that would let it rename or delete
/// the folder under the cleaner, the target is skipped and the window says so. The protection is never relaxed.
#[test]
fn a_target_someone_could_rename_is_skipped_and_reported() {
    let m = FakeMachine::new();
    for held_dir in [m.p(r"Users\alice\AppData\Local\Temp"), m.p(r"Users\alice\AppData")] {
        let held = open_for_delete(&held_dir);
        let rs = clean_all(&m);
        let r = for_label(&rs, "alice: Temp");
        assert_eq!(r.note.as_deref(), Some(SKIPPED_HELD), "holding {}", held_dir.display());
        assert_eq!((r.files_deleted, r.links_removed), (0, 0));
        assert!(m.p(r"Users\alice\AppData\Local\Temp\setup.log").is_file(), "nothing in it was touched");
        drop(held);
    }
    let rs = clean_all(&m);
    assert!(for_label(&rs, "alice: Temp").note.is_none());
    assert!(!m.p(r"Users\alice\AppData\Local\Temp\setup.log").exists(), "cleaned once it is let go");
}

/// The same inside a target: a folder someone could rename is left alone with everything in it, and counted.
#[test]
fn a_folder_someone_could_rename_is_left_with_its_contents() {
    let m = FakeMachine::new();
    let sub = m.p(r"Users\alice\AppData\Local\Temp\sub");
    let held = open_for_delete(&sub);
    let rs = clean_all(&m);
    let r = for_label(&rs, "alice: Temp");
    assert!(sub.join("deep").join("x.bin").is_file(), "nothing inside it was touched");
    assert_eq!(r.failed, 1);
    assert!(!m.p(r"Users\alice\AppData\Local\Temp\setup.log").exists(), "the rest of Temp still goes");
    drop(held);
}

/// Finding the locations doesn't pass through links either: browser profiles are not looked for behind one.
#[test]
fn discovery_does_not_look_behind_a_link() {
    let m = FakeMachine::new();
    let profiles = m.p(r"Users\bob\AppData\Local\Mozilla\Firefox\Profiles");
    let elsewhere = m.p(r"Elsewhere\Profiles");
    let bystander = elsewhere.join("xyz.default").join("cache2").join("entry");
    fs::create_dir_all(bystander.parent().unwrap()).unwrap();
    fs::write(&bystander, "keep").unwrap();
    fs::remove_dir_all(&profiles).unwrap();
    symlink_dir(&elsewhere, &profiles).unwrap();

    let ts = targets::build(&m.layout, &HandleDisk);
    assert!(!ts.iter().any(|t| t.label.starts_with("bob: Firefox")), "nothing listed from behind the link");
    assert!(ts.iter().any(|t| t.label.starts_with("alice: Firefox")));
    clean_all(&m);
    assert!(bystander.is_file());
}

// ---- Closing programs ----

use tempcleaner::win::closer::{self, Candidate, Policy};

const STAND_IN: &str = "TC_STAND_IN_PROGRAM";

/// Does nothing in a normal run. Started again by the tests below as a stand-in for an ordinary program.
#[test]
fn stand_in_program() {
    if std::env::var(STAND_IN).is_ok() {
        std::thread::sleep(std::time::Duration::from_secs(120));
    }
}

fn start_program(exe: &Path, args: &[&str]) -> std::process::Child {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x10; // its own console, so closing it can't reach the test runner's
    let child = Command::new(exe).args(args).env(STAND_IN, "1").creation_flags(CREATE_NEW_CONSOLE).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(3));
    child
}

fn start_stand_in(exe: &Path) -> std::process::Child {
    start_program(exe, &["--exact", "stand_in_program", "--nocapture"])
}

fn exits_within(child: &mut std::process::Child, seconds: u32) -> bool {
    for _ in 0..seconds * 10 {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

#[test]
fn restart_manager_closes_an_ordinary_program_it_is_handed() {
    let mut child = start_stand_in(&std::env::current_exe().unwrap());
    let process = closer::unique_process(child.id()).expect("process");
    let handed = closer::shut_down(&[process], &[]);
    let exited = exits_within(&mut child, 60);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(handed, Some(1));
    assert!(exited, "the program was closed");
    assert_eq!(closer::closing_progress(), Some((1, 1)), "the count shown in the window: 1 of 1 closed");
}

/// The exclusions are applied again inside `shut_down`, whatever it is handed: a program from the Windows folder
/// is not closed even when asked for by name.
#[test]
fn a_windows_program_is_left_running_even_if_handed_over() {
    let windows = PathBuf::from(tempcleaner::win::fs::windows_dir().unwrap());
    let exe = windows.join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe");
    let mut child = start_program(&exe, &["-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 120"]);
    let process = closer::unique_process(child.id()).expect("process");
    assert_eq!(closer::shut_down(&[process], &[]), Some(0), "nothing handed to Restart Manager");
    assert!(!exits_within(&mut child, 3), "still running");
    let _ = child.kill();
    let _ = child.wait();
}

/// The production choice: a program running from a temp folder about to be cleaned is chosen; the same program
/// is not chosen when that folder isn't one of them (it has no window of its own and isn't a browser); and this
/// test program itself is never chosen.
#[test]
fn a_program_running_from_a_temp_folder_is_chosen() {
    let m = FakeMachine::new();
    let temp = m.p(r"Users\alice\AppData\Local\Temp");
    let exe = temp.join("tool-from-temp.exe");
    fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let mut child = start_stand_in(&exe);
    let chosen = |folders: &[PathBuf]| closer::choose(folders).iter().map(|p| p.dwProcessId).collect::<Vec<u32>>();
    let (with_temp, without) = (chosen(std::slice::from_ref(&temp)), chosen(&[]));
    let _ = child.kill();
    let _ = child.wait();
    assert!(with_temp.contains(&child.id()), "running from a temp folder: chosen");
    assert!(!without.contains(&child.id()), "the same program, not from a temp folder being cleaned: not chosen");
    assert!(!with_temp.contains(&std::process::id()), "never itself");
}

#[test]
fn the_rules_for_which_programs_are_closed() {
    let windows = PathBuf::from(r"C:\Windows");
    let temps = vec![PathBuf::from(r"C:\Users\alice\AppData\Local\Temp"), PathBuf::from(r"C:\Windows\Temp")];
    let policy = Policy { my_pid: 500, my_session: 2, windows_dir: &windows, temp_folders: &temps };
    let ordinary = Candidate {
        pid: 1000,
        name: "editor".into(),
        image: Some(PathBuf::from(r"C:\Program Files\Editor\editor.exe")),
        session: Some(2),
        protected: Some(false),
        has_window: true,
    };
    let with = |change: &dyn Fn(&mut Candidate)| {
        let mut c = ordinary.clone();
        change(&mut c);
        c
    };
    assert!(closer::wanted(&ordinary, &policy), "an ordinary program with a window");

    // Left running, whatever else is true of them.
    assert!(closer::left_running(&with(&|c| c.pid = 500), &policy), "the cleaner itself");
    assert!(closer::left_running(&with(&|c| c.session = Some(1)), &policy), "another session");
    assert!(closer::left_running(&with(&|c| c.session = None), &policy), "session unknown");
    assert!(closer::left_running(&with(&|c| c.image = None), &policy), "exe path unknown");
    assert!(closer::left_running(&with(&|c| c.protected = Some(true)), &policy), "a protected process");
    assert!(closer::left_running(&with(&|c| c.protected = None), &policy), "protection unknown");
    assert!(closer::left_running(&with(&|c| c.name = "explorer".into()), &policy), "a Windows process name");
    let in_windows = with(&|c| c.image = Some(PathBuf::from(r"C:\Windows\System32\mmc.exe")));
    assert!(closer::left_running(&in_windows, &policy) && !closer::wanted(&in_windows, &policy), "in the Windows folder");

    // Chosen.
    let no_window = with(&|c| c.has_window = false);
    assert!(!closer::wanted(&no_window, &policy), "no window, not a browser, not from temp: left");
    assert!(closer::wanted(&with(&|c| { c.has_window = false; c.name = "chrome".into() }), &policy), "a browser");
    let from_temp = with(&|c| { c.has_window = false; c.image = Some(PathBuf::from(r"C:\Users\alice\AppData\Local\Temp\x\run.exe")) });
    assert!(closer::wanted(&from_temp, &policy), "running from a temp folder");
    let from_windows_temp = with(&|c| { c.has_window = false; c.image = Some(PathBuf::from(r"C:\Windows\Temp\run.exe")) });
    assert!(closer::wanted(&from_windows_temp, &policy), "Windows Temp is a temp folder, not Windows itself");
    // ...but never across the rules above.
    assert!(!closer::wanted(&with(&|c| { c.image = Some(PathBuf::from(r"C:\Windows\Temp\run.exe")); c.session = Some(1) }), &policy));
}

/// The version check reads the real system. (The decision itself is tested in tests/rules.rs.)
#[test]
fn the_real_windows_version_can_be_read() {
    let v = tempcleaner::win::system::os_version().expect("version");
    println!("running on {v:?}: {:?}", tempcleaner::supported::check(Some(v)));
    assert!(v.major >= 10 && v.build >= 10240);
}
