//! Reads this machine's layout from Windows and the registry, and the few other things the app asks of Windows:
//! start-up hardening and the Windows version. It writes no files.
//!
//! Nothing here reads an environment variable. The cleaner runs as administrator but inherits its environment from
//! whoever started it, so every location comes from Windows itself or from the machine-wide registry.

use core::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::core::{PCWSTR, PWSTR};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_ROUTINE_FLAGS,
    RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::System::SystemInformation::{OSVERSIONINFOEXW, OSVERSIONINFOW};
use windows::Win32::System::Threading::{ProcessRedirectionTrustPolicy, SetProcessMitigationPolicy};

use super::fs::{self, from_wide, wide, HandleDisk};
use crate::supported::OsVersion;
use crate::targets::{same, Disk, MachineLayout, UserProfile};

const PROFILE_LIST_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";
const SESSION_ENV_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

/// Call first thing at start-up. Returns false if the process could not be made safe to continue, in which case
/// the app must stop without doing anything.
#[must_use]
pub fn harden_process() -> bool {
    // SAFETY: plain calls with valid arguments.
    unsafe {
        // Any DLL loaded later by name comes from System32 only. (DLLs needed at start are covered by the
        // /DEPENDENTLOADFLAG link setting in build.rs.) Everything that loads a library later relies on this, so
        // if Windows refuses it the cleaner does not go on.
        if SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32).is_err() {
            return false;
        }

        // Redirection Guard: Windows itself refuses to follow a junction created by a non-administrator on behalf of
        // this process. The engine never passes through links anyway; this covers code we don't control (Windows'
        // own libraries). An extra: where Windows doesn't have it the call fails, and that is not a reason to stop.
        let enforce: u32 = 1; // PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY.EnforceRedirectionTrust
        let _ = SetProcessMitigationPolicy(ProcessRedirectionTrustPolicy, &enforce as *const u32 as *const c_void, 4);
    }
    true
}

/// The Windows version and edition type really running, asked of the system itself. (The older "get version"
/// calls answer according to what the program's manifest declares; this one doesn't.) `None` if it can't be read.
pub fn os_version() -> Option<OsVersion> {
    const VER_NT_WORKSTATION: u8 = 1;
    let mut info = OSVERSIONINFOEXW { dwOSVersionInfoSize: core::mem::size_of::<OSVERSIONINFOEXW>() as u32, ..Default::default() };
    // SAFETY: the buffer is the extended form of the structure, with its size set, as the call documents.
    let status = unsafe { RtlGetVersion(&mut info as *mut OSVERSIONINFOEXW as *mut OSVERSIONINFOW) };
    status.is_ok().then_some(OsVersion {
        major: info.dwMajorVersion,
        minor: info.dwMinorVersion,
        build: info.dwBuildNumber,
        workstation: info.wProductType == VER_NT_WORKSTATION,
    })
}

// Where Windows records that it is waiting for a restart: servicing (updates being installed), Windows Update, and
// file renames or deletions an installer has queued for the next start.
const PENDING_RESTART_KEYS: &[&str] = &[
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending",
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired",
];
const SESSION_MANAGER_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager";

/// True when Windows is already waiting for a restart to finish an update or an install. The cleaner then doesn't
/// clean: an installer may have left files in a temp folder for that restart (owner, 2026-11-16). Read-only.
pub fn restart_pending() -> bool {
    PENDING_RESTART_KEYS.iter().any(|k| reg_key_exists(k)) || renames_pending()
}

fn reg_key_exists(subkey: &str) -> bool {
    let sk = wide(subkey);
    let mut key = HKEY::default();
    // SAFETY: the string is NUL-terminated; `key` receives a handle closed below.
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(sk.as_ptr()), None, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return false;
    }
    // SAFETY: opened above.
    unsafe {
        let _ = RegCloseKey(key);
    }
    true
}

/// Whether the list of file operations queued for the next start has anything in it. Only its size is asked for.
fn renames_pending() -> bool {
    let (sk, v) = (wide(SESSION_MANAGER_KEY), wide("PendingFileRenameOperations"));
    let mut bytes = 0u32;
    // SAFETY: strings are NUL-terminated; no buffer is given, so only the size is returned.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(sk.as_ptr()),
            PCWSTR(v.as_ptr()),
            RRF_RT_REG_MULTI_SZ,
            None,
            None,
            Some(&mut bytes),
        )
    };
    r == ERROR_SUCCESS && bytes > 4 // more than an empty list's terminators
}

/// A text value from the machine-wide registry, exactly as stored (no environment variables expanded).
fn reg_string(subkey: &str, value: &str) -> Option<String> {
    let (sk, v) = (wide(subkey), wide(value));
    let flags = REG_ROUTINE_FLAGS(RRF_RT_REG_SZ.0 | RRF_RT_REG_EXPAND_SZ.0 | RRF_NOEXPAND.0);
    let mut bytes = 0u32;
    // SAFETY: strings are NUL-terminated; first call asks only for the size.
    let r = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(sk.as_ptr()), PCWSTR(v.as_ptr()), flags, None, None, Some(&mut bytes))
    };
    if r != ERROR_SUCCESS || bytes == 0 || bytes > 64 * 1024 {
        return None;
    }
    let mut buf = vec![0u16; bytes as usize / 2 + 2];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: the buffer is writable for `size` bytes.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(sk.as_ptr()),
            PCWSTR(v.as_ptr()),
            flags,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    (r == ERROR_SUCCESS).then(|| from_wide(&buf))
}

fn reg_subkeys(subkey: &str) -> Vec<String> {
    let mut out = Vec::new();
    let sk = wide(subkey);
    let mut key = HKEY::default();
    // SAFETY: the string is NUL-terminated; `key` receives a handle closed below.
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(sk.as_ptr()), None, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return out;
    }
    for index in 0..10_000u32 {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        // SAFETY: the buffer is writable for `len` characters.
        let r = unsafe { RegEnumKeyExW(key, index, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) };
        if r != ERROR_SUCCESS {
            break;
        }
        out.push(from_wide(&name));
    }
    // SAFETY: opened above.
    unsafe {
        let _ = RegCloseKey(key);
    }
    out
}

/// Replaces `%NAME%` (any letter case) with `value`.
fn replace_var(s: &str, name: &str, value: &str) -> String {
    let token = format!("%{name}%").to_ascii_lowercase();
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.to_ascii_lowercase().find(&token) {
        out.push_str(&rest[..i]);
        out.push_str(value);
        rest = &rest[i + token.len()..];
    }
    out.push_str(rest);
    out
}

/// Expands `%SystemRoot%` and `%SystemDrive%` only. Anything else unknown, or not a full drive path, gives `None`.
fn expand(raw: &str, sys_root: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let drive = &sys_root[..2.min(sys_root.len())]; // "C:"
    let v = replace_var(&replace_var(raw, "SystemRoot", sys_root), "SystemDrive", drive);
    let b = v.as_bytes();
    let full_drive_path = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    (!v.contains('%') && full_drive_path).then_some(v)
}

/// The machine's layout: Windows folder, real user profiles, machine-wide temp folders, and where this exe is.
pub fn detect() -> Result<MachineLayout, String> {
    let sys_root = fs::windows_dir().ok_or("could not find the Windows folder")?;
    if sys_root.len() < 3 {
        return Err("could not find the Windows folder".into());
    }
    let own_folder = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .ok_or("could not find its own folder")?;

    let mut m = MachineLayout {
        system_root: PathBuf::from(&sys_root),
        system_drive: PathBuf::from(&sys_root[..3]),
        own_folder: Some(own_folder),
        ..Default::default()
    };

    // Real user profiles: local and domain accounts (S-1-5-21-...) and Microsoft Entra ID accounts (S-1-12-1-...);
    // not Windows setup's defaultuser* shells. A user's own TEMP setting is deliberately not read: the user writes
    // it, and this process runs as administrator. Only the standard AppData\Local\Temp is cleaned per user.
    for sid in reg_subkeys(PROFILE_LIST_KEY) {
        if !sid.starts_with("S-1-5-21-") && !sid.starts_with("S-1-12-1-") {
            continue;
        }
        let Some(raw) = reg_string(&format!(r"{PROFILE_LIST_KEY}\{sid}"), "ProfileImagePath") else { continue };
        let Some(path) = expand(&raw, &sys_root) else { continue };
        let path = PathBuf::from(path.trim_end_matches('\\'));
        if !HandleDisk.is_real_dir(&path) {
            continue; // not there, or not reachable without passing through a link
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if name.is_empty() || name.to_ascii_lowercase().starts_with("defaultuser") {
            continue;
        }
        m.profiles.push(UserProfile::new(&name, path));
    }

    let standard_temp = format!(r"{sys_root}\Temp");
    for name in ["TEMP", "TMP"] {
        let Some(v) = reg_string(SESSION_ENV_KEY, name).and_then(|raw| expand(&raw, &sys_root)) else { continue };
        let v = v.trim_end_matches('\\').to_string();
        if !same(&v, &standard_temp) && !m.extra_system_temps.iter().any(|x| same(&x.to_string_lossy(), &v)) {
            m.extra_system_temps.push(PathBuf::from(v));
        }
    }
    Ok(m)
}
