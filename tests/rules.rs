//! The rules: which locations are cleaned, which are refused, and what the report says. Runs on Windows and Linux.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::FakeMachine;
use tempcleaner::report::{self, CleanResult};
use tempcleaner::targets::{self, clean_name, is_safe_contents_target, is_tmp_name, is_under, norm, Target, TargetKind};

#[test]
fn every_profile_and_browser_is_found() {
    let m = FakeMachine::new();
    let labels: Vec<String> = targets::build(&m.layout, &targets::StdDisk).into_iter().map(|t| t.label).collect();
    for want in [
        "alice: Temp",
        "bob: Temp",
        "alice: Chrome (Default) Cache",
        "bob: Edge (Profile 1) GPUCache",
        "alice: Brave ShaderCache",
        "alice: Vivaldi (Default) Code Cache",
        "alice: Opera Cache",
        "alice: Opera GX Cache",
        "alice: Firefox (abcd.default-release) cache2",
        "Windows Temp",
        "Network Service Temp",
        "*.tmp in System32",
        "*.tmp in SysWOW64",
    ] {
        assert!(labels.iter().any(|l| l == want), "missing location: {want}");
    }
}

#[test]
fn every_junk_file_is_inside_a_target_and_no_keeper_is() {
    // The rule check behind "every junk file goes and every keeper stays" (the Windows tests then do it for real).
    let m = FakeMachine::new();
    let ts = targets::build(&m.layout, &targets::StdDisk);
    let covered = |f: &Path| {
        ts.iter().any(|t| match t.kind {
            // Inside the target, and not inside a folder the cleaner keeps there (Outlook's attachments).
            TargetKind::Contents => {
                is_under(f, &t.path) && !targets::kept_inside(t).iter().any(|kept| is_under(f, &t.path.join(kept)))
            }
            TargetKind::TmpFiles => {
                f.parent().map(|d| targets::same(&norm(d), &norm(&t.path))).unwrap_or(false)
                    && is_tmp_name(&f.file_name().unwrap().to_string_lossy().encode_utf16().collect::<Vec<u16>>())
            }
        })
    };
    for j in &m.junk {
        assert!(covered(j), "junk not covered: {}", j.display());
    }
    for k in &m.keepers {
        assert!(!covered(k), "keeper inside a target: {}", k.display());
    }
}

#[test]
fn refuses_drive_roots_windows_profiles_and_appdata() {
    let m = FakeMachine::new();
    let fs_root: PathBuf = m.root.ancestors().last().unwrap().to_path_buf();
    for bad in [
        m.root.clone(),
        m.p("Windows"),
        m.p(r"Windows\System32"),
        m.p(r"Users\alice"),
        m.p(r"Users\alice\AppData"),
        m.p(r"Users\alice\AppData\Local"),
        m.p("Users"),
        fs_root,
    ] {
        assert!(!is_safe_contents_target(&bad, &m.layout, false), "{}", bad.display());
        assert!(!is_safe_contents_target(&bad, &m.layout, true), "{}", bad.display());
    }
}

#[test]
fn accepts_temp_and_cache_folders_only() {
    let m = FakeMachine::new();
    assert!(is_safe_contents_target(&m.p(r"Users\alice\AppData\Local\Temp"), &m.layout, false));
    assert!(is_safe_contents_target(&m.p(r"Windows\Temp"), &m.layout, false));
    assert!(!is_safe_contents_target(&m.p(r"Users\alice\Documents"), &m.layout, false));
    assert!(!is_safe_contents_target(
        &m.p(r"Users\alice\AppData\Local\Google\Chrome\User Data\Default"),
        &m.layout,
        false
    ));
}

#[test]
fn a_custom_temp_setting_must_be_a_folder_named_temp_or_tmp() {
    let mut m = FakeMachine::new();
    let (temp, tmp) = (m.p(r"D\TEMP"), m.p(r"E\tmp"));
    let refused = [m.p(r"D\Junk"), m.p(r"D\MyTemp"), m.p(r"D\Templates"), m.p(r"D\tmpfs-cache"), m.p(r"D\Temp2")];
    for d in refused.iter().chain([&temp, &tmp]) {
        fs::create_dir_all(d).unwrap();
    }
    for d in &refused {
        assert!(!is_safe_contents_target(d, &m.layout, true), "accepted: {}", d.display());
    }
    assert!(is_safe_contents_target(&temp, &m.layout, true));
    assert!(is_safe_contents_target(&tmp, &m.layout, true));

    m.layout.extra_system_temps.push(refused[2].clone());
    m.layout.extra_system_temps.push(temp.clone());
    let paths: Vec<String> = targets::build(&m.layout, &targets::StdDisk).iter().map(|t| norm(&t.path)).collect();
    assert!(!paths.contains(&norm(&refused[2])));
    assert!(paths.contains(&norm(&temp)));
}

#[test]
fn the_cleaners_own_folder_is_never_a_target() {
    let mut m = FakeMachine::new();
    m.layout.own_folder = Some(m.p(r"Users\alice\AppData\Local\Temp"));
    let labels: Vec<String> = targets::build(&m.layout, &targets::StdDisk).into_iter().map(|t| t.label).collect();
    assert!(!labels.contains(&"alice: Temp".to_string()));
    assert!(labels.contains(&"bob: Temp".to_string()));
}

#[test]
fn report_names_have_no_hidden_formatting_characters() {
    assert_eq!(clean_name("ev\u{202E}il\u{0007}"), "evil");
    assert_eq!(targets::UserProfile::new("a\u{200B}b\r\n", "x").name, "ab");
}

#[test]
fn only_existing_folders_become_targets_and_none_twice() {
    let m = FakeMachine::new();
    let ts = targets::build(&m.layout, &targets::StdDisk);
    let mut seen = std::collections::HashSet::new();
    for t in &ts {
        assert!(t.path.is_dir(), "{}", t.path.display());
        assert!(seen.insert(format!("{:?}|{}", t.kind, norm(&t.path).to_lowercase())), "twice: {}", t.label);
        let p = norm(&t.path);
        assert!(!t.label.contains("Prefetch") && !p.ends_with("Minidump") && !p.contains("SoftwareDistribution"));
    }
}

#[test]
fn is_under_handles_roots_and_name_prefixes() {
    let m = FakeMachine::new();
    let fs_root: PathBuf = m.root.ancestors().last().unwrap().to_path_buf();
    assert!(is_under(&fs_root.join("Windows"), &fs_root));
    assert!(!is_under(&fs_root.join("Temp2").join("x"), &fs_root.join("Temp")));
    assert!(is_under(&fs_root.join("Temp").join("x"), &fs_root.join("Temp")));
    assert!(!is_under(&fs_root.join("Temp"), &fs_root.join("Temp")));
}

#[test]
fn only_names_ending_in_tmp_count_as_temp_files() {
    let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    for yes in ["x.tmp", "z.TMP", "a.b.Tmp", ".tmp"] {
        assert!(is_tmp_name(&w(yes)), "{yes}");
    }
    for no in ["a.tmpx", "x.tmp.bak", "tmp", "xtmp", "", "x.tm"] {
        assert!(!is_tmp_name(&w(no)), "{no}");
    }
}

fn result(label: &str) -> CleanResult {
    CleanResult::new(Target { label: label.into(), path: PathBuf::from("x"), kind: TargetKind::Contents })
}

#[test]
fn summary_says_what_was_freed_in_plain_words() {
    let mut a = result("alice: Temp");
    a.bytes_deleted = 3 * 1024 * 1024;
    a.files_deleted = 12;
    assert_eq!(report::summary(&[a, result("bob: Temp")]), "Done. Freed 3.0 MB.");
    assert_eq!(report::summary(&[]), "Done. Freed 0 B.");
}

#[test]
fn summary_explains_files_left_in_use() {
    let mut a = result("alice: Temp");
    a.bytes_deleted = 1288490189; // 1.2 GB
    a.left_in_use = 14;
    assert_eq!(
        report::summary(std::slice::from_ref(&a)),
        "Done. Freed 1.2 GB. 14 files were in use and left in place: restart Windows and run the cleaner again to remove them."
    );
    let mut b = result("bob: Temp");
    b.left_in_use = 1;
    b.failed = 2;
    assert_eq!(report::summary(std::slice::from_ref(&b)), "Done. Freed 0 B. 1 file was in use and left in place: restart Windows and run the cleaner again to remove it. 2 items could not be removed.");
    assert!(!report::summary(&[a, b]).contains("will be removed when you restart"), "nothing is ever left for a restart to do");
}

/// Windows 10 22H2 and Windows 11 only; never Windows Server; never when the version can't be read.
#[test]
fn only_windows_10_22h2_and_windows_11_are_supported() {
    use tempcleaner::supported::{check, message, OsVersion, Unsupported};
    let desktop = |major, minor, build| Some(OsVersion { major, minor, build, workstation: true });
    let server = |major, minor, build| Some(OsVersion { major, minor, build, workstation: false });

    assert_eq!(check(desktop(10, 0, 19045)), Ok(()), "Windows 10 22H2");
    assert_eq!(check(desktop(10, 0, 22000)), Ok(()), "Windows 11 21H2");
    assert_eq!(check(desktop(10, 0, 26200)), Ok(()), "Windows 11 25H2");
    assert_eq!(check(desktop(11, 0, 30000)), Ok(()), "a later Windows");

    assert_eq!(check(desktop(10, 0, 19044)), Err(Unsupported::TooOld), "Windows 10 21H2");
    assert_eq!(check(desktop(10, 0, 10240)), Err(Unsupported::TooOld), "the first Windows 10");
    assert_eq!(check(desktop(6, 3, 9600)), Err(Unsupported::TooOld), "Windows 8.1");
    assert_eq!(check(desktop(6, 1, 7601)), Err(Unsupported::TooOld), "Windows 7");
    assert_eq!(check(desktop(6, 3, 99999)), Err(Unsupported::TooOld), "an old version is old whatever its build number");

    assert_eq!(check(server(10, 0, 26100)), Err(Unsupported::Server), "Windows Server 2025");
    assert_eq!(check(server(10, 0, 20348)), Err(Unsupported::Server), "Windows Server 2022");
    assert_eq!(check(server(10, 0, 14393)), Err(Unsupported::Server), "an old Server is still refused as Server");
    assert_eq!(check(None), Err(Unsupported::Unknown), "the version couldn't be read");

    assert!(message(Unsupported::Server).contains("It doesn't run on Windows Server."));
    assert!(message(Unsupported::TooOld).contains("It doesn't run on this version of Windows."));
    for why in [Unsupported::Server, Unsupported::TooOld, Unsupported::Unknown] {
        assert!(message(why).starts_with("This cleaner is for Windows 10") && message(why).ends_with("Nothing was changed."));
    }
}

#[test]
fn sizes_read_naturally() {
    assert_eq!(report::size(0), "0 B");
    assert_eq!(report::size(1023), "1023 B");
    assert_eq!(report::size(2048), "2 KB");
    assert_eq!(report::size(5 << 20), "5.0 MB");
    assert_eq!(report::size(3 << 30), "3.0 GB");
}

#[test]
fn only_outlooks_folder_is_kept_and_only_inside_inetcache() {
    use tempcleaner::targets::{is_kept_name, kept_inside};
    let t = |path: &str, kind| Target { label: "x".into(), path: path.into(), kind };
    let utf16 = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let inet = t("Users/alice/AppData/Local/Microsoft/Windows/INetCache", TargetKind::Contents);
    assert_eq!(kept_inside(&inet), ["Content.Outlook"]);
    assert!(kept_inside(&t("Users/alice/AppData/Local/Temp", TargetKind::Contents)).is_empty());
    assert!(kept_inside(&t("Windows/INetCache", TargetKind::TmpFiles)).is_empty());
    assert!(is_kept_name(&utf16("content.outlook"), kept_inside(&inet)), "letter case doesn't matter");
    assert!(!is_kept_name(&utf16("Content.Outlook2"), kept_inside(&inet)));
    assert!(!is_kept_name(&utf16("Content.IE5"), kept_inside(&inet)));
    assert!(!is_kept_name(&utf16("Content.Outlook"), &[]));
}

#[test]
fn the_preview_summary_says_nothing_was_deleted() {
    use tempcleaner::report::{preview_line, preview_summary};
    let mut r = CleanResult::new(Target { label: "alice: Temp".into(), path: "x".into(), kind: TargetKind::Contents });
    assert_eq!(preview_line(&r), None, "nothing to say about an empty location");
    r.files_deleted = 3119;
    r.links_removed = 1;
    r.bytes_deleted = 1_288_490_189;
    assert_eq!(preview_line(&r).as_deref(), Some("alice: Temp: 3120 files, 1.2 GB"));
    assert_eq!(
        preview_summary(&[r.clone()]),
        "Preview: nothing has been deleted. Would free 1.2 GB (3120 files). Files still in use when you click Start are left in place."
    );
    let mut skipped = CleanResult::new(r.target.clone());
    skipped.note = Some("skipped: a link is in the way of this folder".into());
    assert_eq!(preview_line(&skipped).as_deref(), Some("alice: Temp: skipped: a link is in the way of this folder"));
}
