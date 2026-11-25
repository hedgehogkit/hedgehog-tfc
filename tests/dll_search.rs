//! Where Windows looks for DLLs. People run the cleaner from Downloads, as administrator, so nothing may ever be
//! loaded from the folder the exe is in.
//!
//! A copy of this test program is run from a folder that also holds a copy of every Windows DLL it loads (which is
//! what a planted DLL beside the exe would be). It starts up, hardens itself and uses Restart Manager as the
//! cleaner does, then lists what it has loaded: every DLL must have come from Windows' own folders. The test
//! programs are linked with the same loader setting as the exe (build.rs).
//!
//! History: VM test 2026-11-16 found Windows looking beside the exe for the library Restart Manager depends on.

#![cfg(windows)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
};
use windows::Win32::System::Threading::GetCurrentProcessId;

const CHILD: &str = "TC_DLL_SEARCH_CHILD";
const STAND_IN: &str = "TC_DLL_SEARCH_STAND_IN";

/// Does nothing in a normal run. Started by the child below as a stand-in for an ordinary program to close.
#[test]
fn stand_in_program() {
    if std::env::var(STAND_IN).is_ok() {
        std::thread::sleep(std::time::Duration::from_secs(120));
    }
}

/// Full path of everything loaded into this process.
fn modules() -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, GetCurrentProcessId()) else { return out };
        let mut e = MODULEENTRY32W { dwSize: core::mem::size_of::<MODULEENTRY32W>() as u32, ..Default::default() };
        let mut more = Module32FirstW(snap, &mut e).is_ok();
        while more {
            out.push(tempcleaner::win::fs::from_wide(&e.szExePath));
            more = Module32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

fn report(stage: &str, seen: &mut BTreeSet<String>) {
    for m in modules() {
        if seen.insert(m.to_lowercase()) {
            println!("MOD|{stage}|{m}");
        }
    }
}

/// Does nothing in a normal test run. In the copy started by the test below it does what the cleaner does and
/// reports each DLL as it appears.
#[test]
fn child_reports_what_it_loads() {
    if std::env::var(CHILD).is_err() {
        return;
    }
    let mut seen = BTreeSet::new();
    report("start", &mut seen);
    assert!(tempcleaner::win::system::harden_process(), "start-up hardening");
    report("hardened", &mut seen);

    // An ordinary program for Restart Manager to close: this same program again, sleeping.
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    let mut victim = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "stand_in_program", "--nocapture"])
        .env_remove(CHILD)
        .env(STAND_IN, "1")
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_secs(3));
    let process = tempcleaner::win::closer::unique_process(victim.id()).unwrap();
    let handed = tempcleaner::win::closer::shut_down(&[process], &[]);
    let _ = victim.kill();
    let _ = victim.wait();
    println!("INFO|closed|{handed:?}");
    report("closing programs", &mut seen);

    let _ = tempcleaner::win::system::detect();
    report("the rest", &mut seen);
}

/// Runs the copy in `dir` and returns (stage, DLL path) for everything it loaded, and whether Restart Manager
/// closed the program it was handed.
fn run_copy(dir: &Path) -> (Vec<(String, String)>, bool) {
    let out = Command::new(dir.join("probe.exe"))
        .args(["--exact", "child_reports_what_it_loads", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .current_dir(dir)
        .output()
        .expect("run the copy");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut mods = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.splitn(3, '|').collect();
        if parts.len() == 3 && parts[0] == "MOD" {
            mods.push((parts[1].to_string(), parts[2].to_string()));
        }
    }
    assert!(out.status.success() && !mods.is_empty(), "the copy failed: {text}\n{}", String::from_utf8_lossy(&out.stderr));
    (mods, text.contains("INFO|closed|Some(1)"))
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

#[test]
fn no_dll_is_loaded_from_the_exes_folder_even_when_copies_are_planted_there() {
    if std::env::var(CHILD).is_ok() || std::env::var(STAND_IN).is_ok() {
        return;
    }
    let system32 = PathBuf::from(tempcleaner::win::fs::windows_dir().unwrap()).join("System32");
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
    let dir = std::env::temp_dir().join(format!("tc-dll-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let real = fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
    let dir = PathBuf::from(real.strip_prefix(r"\\?\").unwrap_or(&real).to_string());
    fs::copy(std::env::current_exe().unwrap(), dir.join("probe.exe")).unwrap();

    // First with nothing planted, to learn which DLLs it loads.
    let (clean, closed) = run_copy(&dir);
    assert!(closed, "Restart Manager closed the program it was handed");
    for (stage, m) in &clean {
        println!("loads at {stage}: {m}");
    }
    let names: BTreeSet<String> = clean.iter().map(|(_, m)| file_name(m)).collect();
    for needed in ["rstrtmgr.dll", "ncrypt.dll"] {
        assert!(names.contains(needed), "{needed} was loaded, so this test covers it");
    }
    // Restart Manager's library must not be needed at start: it is loaded on first use, from System32 only.
    let at_start: Vec<&String> = clean.iter().filter(|(s, _)| s == "start").map(|(_, m)| m).collect();
    assert!(!at_start.iter().any(|m| file_name(m) == "rstrtmgr.dll"), "rstrtmgr.dll loaded at start: {at_start:?}");

    // Then with a copy of each one beside the exe.
    let mut planted = 0;
    for name in &names {
        if name.ends_with(".dll") && system32.join(name).is_file() && fs::copy(system32.join(name), dir.join(name)).is_ok() {
            planted += 1;
        }
    }
    println!("planted {planted} copies beside the exe");
    assert!(planted >= 10 && dir.join("ncrypt.dll").is_file() && dir.join("rstrtmgr.dll").is_file());

    let (mods, closed) = run_copy(&dir);
    let here = dir.to_string_lossy().to_lowercase();
    let from_here: Vec<String> = mods
        .iter()
        .filter(|(_, m)| m.to_lowercase().starts_with(&here) && file_name(m) != "probe.exe")
        .map(|(stage, m)| format!("{m} (at {stage})"))
        .collect();
    let _ = fs::remove_dir_all(&dir);
    assert!(from_here.is_empty(), "loaded from the exe's folder: {from_here:#?}");
    assert!(closed, "Restart Manager still works with the copies there");
}
