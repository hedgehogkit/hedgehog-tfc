//! Closes programs before cleaning, as TFC did: a running program, wanted or not, keeps its temp files open.
//!
//! The closing itself is done by Windows' Restart Manager, the documented way for an installer or maintenance tool
//! to close programs: each one is told Windows-style that it is being closed (so it can save what it saves), and
//! the ones that don't go within Restart Manager's time limit are ended, so unsaved work in them can be lost (the
//! window says "Save your work first").
//!
//! The cleaner only chooses which programs to hand over. The policy (`left_running`, `wanted`):
//! - Handed over: ordinary programs in the signed-in session that have an open window, are a browser, or are
//!   running from one of the temp folders about to be cleaned.
//! - Always left running: anything in another session; anything the cleaner can't identify (no readable exe path
//!   or protection level); protected processes (which is how Windows marks its own protected components and
//!   anti-malware engines); anything whose exe is in the Windows folder (unless that is a temp folder being
//!   cleaned); a short list of Windows process names; and whatever Restart Manager itself classes as critical, a
//!   service or Explorer.
//! - Not promised: that every security product is left alone. The parts of one that Windows itself protects or
//!   runs as services are; an ordinary windowed program that belongs to one can't be told apart from any other
//!   program, and is closed like one.
//!
//! The exclusions are applied when choosing, again inside `shut_down` on whatever it is handed, and Restart
//! Manager's own answer is checked twice: it may only ever act on programs from the list it was given.
//!
//! Restart Manager's library is deliberately not one of the DLLs this exe needs at start. It is loaded here, on
//! first use, with Windows told to look in System32 only, and so is the library it depends on. (VM test 2026-11-16:
//! loaded the ordinary way, Windows looked for that second library in the exe's own folder first.)

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use windows::core::{s, w, BOOL, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HMODULE, HWND, LPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
// Types and constants only. None of the crate's Restart Manager functions may be used anywhere in this project:
// using one would put rstrtmgr.dll back among the DLLs loaded at start (CI checks the exe for this).
use windows::Win32::System::RestartManager::{
    RmCritical, RmExplorer, RmForceShutdown, RmService, RM_PROCESS_INFO, RM_UNIQUE_PROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetProcessInformation, GetProcessTimes, OpenProcess, ProcessProtectionLevelInfo,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_PROTECTION_LEVEL_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROTECTION_LEVEL_NONE,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindow, GetWindowThreadProcessId, IsWindowVisible, GW_OWNER};

use super::fs::{self, from_wide};
use crate::targets::is_under;

/// Windows process names that are always left running, wherever they run from. This list is an extra: the rules
/// that matter are in `left_running`. (Names only add to what is left alone, so a program borrowing one of these
/// names gains nothing but being left running.)
const KEEP: &[&str] = &[
    "system", "idle", "registry", "memory compression", "secure system", "smss", "csrss", "wininit", "winlogon",
    "services", "lsass", "lsaiso", "svchost", "dwm", "explorer", "sihost", "fontdrvhost", "ctfmon", "taskhostw",
    "runtimebroker", "shellexperiencehost", "startmenuexperiencehost", "searchhost", "searchapp", "searchui",
    "textinputhost", "lockapp", "logonui", "userinit", "conhost", "dllhost", "audiodg", "spoolsv", "smartscreen",
    "securityhealthsystray", "securityhealthservice", "msmpeng", "nissrv", "mpdefendercoreservice", "wudfhost",
    "wmiprvse", "sgrmbroker", "dashost", "applicationframehost", "systemsettings", "shellhost", "widgets",
    "onedrive", "phoneexperiencehost", "msedgewebview2",
];

const ERROR_SUCCESS: u32 = 0;
const ERROR_MORE_DATA: u32 = 234;

/// Restart Manager's functions, found in the library once it has been loaded from System32.
struct Rm {
    start_session: unsafe extern "system" fn(*mut u32, u32, PWSTR) -> u32,
    end_session: unsafe extern "system" fn(u32) -> u32,
    register_resources:
        unsafe extern "system" fn(u32, u32, *const PCWSTR, u32, *const RM_UNIQUE_PROCESS, u32, *const PCWSTR) -> u32,
    get_list: unsafe extern "system" fn(u32, *mut u32, *mut u32, *mut RM_PROCESS_INFO, *mut u32) -> u32,
    shutdown: unsafe extern "system" fn(u32, u32, Option<unsafe extern "system" fn(u32)>) -> u32,
}

/// Loads a Windows library by name from System32 and nowhere else. Anything it needs in turn is looked for in
/// System32 only as well. It stays loaded for the life of the process.
fn load_from_system32(name: PCWSTR) -> Option<HMODULE> {
    // SAFETY: `name` is a NUL-terminated literal.
    unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()
}

/// A function in a loaded library, as the function type `F`. Only used above, for Restart Manager's functions with
/// their documented signatures (the same ones the `windows` crate declares).
fn function<F: Copy>(lib: HMODULE, name: PCSTR) -> Option<F> {
    type Plain = unsafe extern "system" fn() -> isize;
    assert!(core::mem::size_of::<F>() == core::mem::size_of::<Plain>());
    // SAFETY: `lib` is a loaded library and `name` a NUL-terminated literal. `F` is a function pointer type (same
    // size, checked above) matching the documented signature of the function named.
    unsafe {
        let found: Plain = GetProcAddress(lib, name)?;
        Some(core::mem::transmute_copy::<Plain, F>(&found))
    }
}

fn rm() -> Option<&'static Rm> {
    static RM: OnceLock<Option<Rm>> = OnceLock::new();
    RM.get_or_init(|| {
        // First the library Restart Manager depends on (on some Windows versions it asks for it only when first
        // used, by name): once it is loaded from System32, Windows uses that copy and does not look again.
        load_from_system32(w!("ncrypt.dll"))?;
        let lib = load_from_system32(w!("rstrtmgr.dll"))?;
        Some(Rm {
            start_session: function(lib, s!("RmStartSession"))?,
            end_session: function(lib, s!("RmEndSession"))?,
            register_resources: function(lib, s!("RmRegisterResources"))?,
            get_list: function(lib, s!("RmGetList"))?,
            shutdown: function(lib, s!("RmShutdown"))?,
        })
    })
    .as_ref()
}

/// Hands a list of processes to a Restart Manager session.
fn register(rm: &Rm, session: u32, procs: &[RM_UNIQUE_PROCESS]) -> bool {
    // SAFETY: the slice is valid for the call and its length is passed with it; no files or services are given.
    unsafe {
        (rm.register_resources)(session, 0, core::ptr::null(), procs.len() as u32, procs.as_ptr(), 0, core::ptr::null())
            == ERROR_SUCCESS
    }
}

const BROWSERS: &[&str] = &["chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "iexplore", "java", "javaw"];

fn session_of(pid: u32) -> Option<u32> {
    let mut s = 0u32;
    // SAFETY: `s` is a writable local.
    unsafe { ProcessIdToSessionId(pid, &mut s) }.ok().map(|_| s)
}

unsafe extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the Vec passed to EnumWindows below, alive for the whole enumeration.
    unsafe {
        let pids = &mut *(lparam.0 as *mut Vec<u32>);
        if IsWindowVisible(hwnd).as_bool() && GetWindow(hwnd, GW_OWNER).is_err() {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != 0 {
                pids.push(pid);
            }
        }
    }
    BOOL(1)
}

/// Process ids that own a visible top-level window ("open programs").
fn pids_with_windows() -> Vec<u32> {
    let mut pids: Vec<u32> = Vec::new();
    // SAFETY: the callback only uses the Vec while EnumWindows runs.
    unsafe {
        let _ = EnumWindows(Some(collect_window), LPARAM(&mut pids as *mut Vec<u32> as isize));
    }
    pids
}

/// (process id, exe name without ".exe", lower case) for every running process.
fn processes() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    // SAFETY: the snapshot handle is closed below; the entry struct has its size set as documented.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: core::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let mut name = from_wide(&e.szExeFile).to_lowercase();
            if let Some(stripped) = name.strip_suffix(".exe") {
                name = stripped.to_string();
            }
            out.push((e.th32ProcessID, name));
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// What the cleaner could find out about a running process.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub pid: u32,
    /// Exe name without ".exe", lower case.
    pub name: String,
    /// Full path of its exe; `None` if Windows wouldn't say.
    pub image: Option<PathBuf>,
    /// The session it runs in; `None` if Windows wouldn't say.
    pub session: Option<u32>,
    /// Whether Windows runs it as a protected process; `None` if Windows wouldn't say.
    pub protected: Option<bool>,
    /// It owns a visible top-level window.
    pub has_window: bool,
}

/// What the choice is made against.
pub struct Policy<'a> {
    pub my_pid: u32,
    pub my_session: u32,
    /// `C:\Windows`
    pub windows_dir: &'a Path,
    /// The folders about to be cleaned.
    pub temp_folders: &'a [PathBuf],
}

fn from_temp(c: &Candidate, p: &Policy) -> bool {
    c.image.as_ref().is_some_and(|image| p.temp_folders.iter().any(|t| is_under(image, t)))
}

/// True for a process that must be left running whatever else is true of it. Anything that can't be identified
/// is left running.
pub fn left_running(c: &Candidate, p: &Policy) -> bool {
    let Some(image) = &c.image else { return true };
    c.pid == p.my_pid
        || c.pid <= 4
        || c.session != Some(p.my_session)
        || c.protected != Some(false)
        || image.as_os_str().is_empty()
        || KEEP.contains(&c.name.as_str())
        // Windows' own programs. A temp folder inside the Windows folder is not that: what runs from there is
        // closed like anything else running from a temp folder.
        || (is_under(image, p.windows_dir) && !from_temp(c, p))
}

/// True for a process the cleaner hands to Restart Manager.
pub fn wanted(c: &Candidate, p: &Policy) -> bool {
    !left_running(c, p) && (c.has_window || BROWSERS.contains(&c.name.as_str()) || from_temp(c, p))
}

/// Everything about one process, with its start time (Restart Manager identifies a process by id + start time, so
/// a reused id can never be mistaken for it). `None` if the process can't be opened or has no start time.
fn inspect(pid: u32, name: &str, has_window: bool) -> Option<(Candidate, FILETIME)> {
    // SAFETY: the process handle is closed below; buffers are writable locals of the documented sizes.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 32_768];
        let mut len = buf.len() as u32;
        let image = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
            .ok()
            .map(|_| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])));
        let mut level = PROCESS_PROTECTION_LEVEL_INFORMATION::default();
        let protected = GetProcessInformation(
            h,
            ProcessProtectionLevelInfo,
            &mut level as *mut PROCESS_PROTECTION_LEVEL_INFORMATION as *mut core::ffi::c_void,
            core::mem::size_of::<PROCESS_PROTECTION_LEVEL_INFORMATION>() as u32,
        )
        .ok()
        .map(|_| level.ProtectionLevel != PROTECTION_LEVEL_NONE);
        let (mut created, mut exited, mut kernel, mut user) =
            (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let times = GetProcessTimes(h, &mut created, &mut exited, &mut kernel, &mut user);
        let _ = CloseHandle(h);
        times.ok()?;
        let candidate = Candidate { pid, name: name.to_string(), image, session: session_of(pid), protected, has_window };
        Some((candidate, created))
    }
}

/// The exe name of a running process, as the process list gives it.
fn name_of(pid: u32) -> Option<String> {
    processes().into_iter().find(|(p, _)| *p == pid).map(|(_, name)| name)
}

/// A process by id, with its start time, for handing to `shut_down`.
pub fn unique_process(pid: u32) -> Option<RM_UNIQUE_PROCESS> {
    inspect(pid, "", false).map(|(_, start)| RM_UNIQUE_PROCESS { dwProcessId: pid, ProcessStartTime: start })
}

/// The programs the cleaner would close right now: the production choice, without closing anything.
pub fn choose(temp_folders: &[PathBuf]) -> Vec<RM_UNIQUE_PROCESS> {
    let Some(windows_dir) = fs::windows_dir() else { return Vec::new() };
    // SAFETY: no arguments.
    let my_pid = unsafe { GetCurrentProcessId() };
    let Some(my_session) = session_of(my_pid) else { return Vec::new() };
    let policy = Policy { my_pid, my_session, windows_dir: Path::new(&windows_dir), temp_folders };
    let windows = pids_with_windows();
    let mut chosen = Vec::new();
    for (pid, name) in processes() {
        let Some((candidate, start)) = inspect(pid, &name, windows.contains(&pid)) else { continue };
        if wanted(&candidate, &policy) {
            chosen.push(RM_UNIQUE_PROCESS { dwProcessId: pid, ProcessStartTime: start });
        }
    }
    chosen
}

/// What Restart Manager says it would act on in a session, or `None` if it won't say.
fn affected(rm: &Rm, session: u32, expected: usize) -> Option<Vec<RM_PROCESS_INFO>> {
    let mut infos: Vec<RM_PROCESS_INFO> = vec![RM_PROCESS_INFO::default(); expected + 8];
    let (mut needed, mut count, mut reasons) = (0u32, infos.len() as u32, 0u32);
    // SAFETY: `infos` has room for `count` entries; the other outputs are writable locals.
    let mut r = unsafe { (rm.get_list)(session, &mut needed, &mut count, infos.as_mut_ptr(), &mut reasons) };
    if r == ERROR_MORE_DATA {
        infos = vec![RM_PROCESS_INFO::default(); needed as usize + 8];
        count = infos.len() as u32;
        // SAFETY: as above.
        r = unsafe { (rm.get_list)(session, &mut needed, &mut count, infos.as_mut_ptr(), &mut reasons) };
    }
    if r != ERROR_SUCCESS {
        return None;
    }
    infos.truncate((count as usize).min(infos.len()));
    Some(infos)
}

/// Restart Manager's own classes that are never closed, and the session check on its answer.
fn rm_allows(i: &RM_PROCESS_INFO, my_session: u32) -> bool {
    i.ApplicationType != RmCritical
        && i.ApplicationType != RmService
        && i.ApplicationType != RmExplorer
        && i.TSSessionId == my_session
}

struct Session(u32, &'static Rm);

impl Session {
    fn start(rm: &'static Rm) -> Option<Session> {
        let mut handle = 0u32;
        let mut key = [0u16; 64]; // CCH_RM_SESSION_KEY + 1 is 33
        // SAFETY: outputs are writable locals of the documented sizes.
        (unsafe { (rm.start_session)(&mut handle, 0, PWSTR(key.as_mut_ptr())) } == ERROR_SUCCESS)
            .then_some(Session(handle, rm))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: the session was started above and is ended once.
        unsafe {
            let _ = (self.1.end_session)(self.0);
        }
    }
}

/// The programs being closed right now, for `closing_progress`.
static CLOSING: Mutex<Vec<RM_UNIQUE_PROCESS>> = Mutex::new(Vec::new());

fn is_running(p: &RM_UNIQUE_PROCESS) -> bool {
    // SAFETY: the process handle is closed below; outputs are writable locals.
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, p.dwProcessId) else { return false };
        let (mut created, mut exited, mut kernel, mut user) =
            (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let times = GetProcessTimes(h, &mut created, &mut exited, &mut kernel, &mut user);
        let _ = CloseHandle(h);
        // Still the same process (same start time), and it has no exit time yet.
        times.is_ok() && created == p.ProcessStartTime && exited == FILETIME::default()
    }
}

/// While programs are being closed: how many of them have gone, and how many there were. `None` before the list
/// is known. Looks at the programs themselves, so it is true whatever Restart Manager reports.
pub fn closing_progress() -> Option<(usize, usize)> {
    let list = CLOSING.lock().ok()?;
    if list.is_empty() {
        return None;
    }
    Some((list.iter().filter(|p| !is_running(p)).count(), list.len()))
}

/// Hands the given processes to Restart Manager to close, and returns how many were handed over (`None` if Restart
/// Manager refused or its answer didn't check out, in which case nothing is closed).
///
/// Whatever it is handed, the exclusions are applied again here, on what each process is now: anything
/// `left_running` covers is dropped, and so is anything that is no longer the same process. Then Restart Manager
/// is asked what it would act on, and only programs from the checked list that it doesn't class as critical, a
/// service or Explorer go forward. After they are registered for closing, it is asked once more, and unless its
/// answer is exactly within that list nothing is closed.
pub fn shut_down(procs: &[RM_UNIQUE_PROCESS], temp_folders: &[PathBuf]) -> Option<usize> {
    let windows_dir = fs::windows_dir()?;
    // SAFETY: no arguments.
    let my_pid = unsafe { GetCurrentProcessId() };
    let my_session = session_of(my_pid)?;
    let policy = Policy { my_pid, my_session, windows_dir: Path::new(&windows_dir), temp_folders };
    let windows = pids_with_windows();

    let checked: Vec<RM_UNIQUE_PROCESS> = procs
        .iter()
        .filter(|p| {
            let Some(name) = name_of(p.dwProcessId) else { return false };
            match inspect(p.dwProcessId, &name, windows.contains(&p.dwProcessId)) {
                Some((candidate, start)) => start == p.ProcessStartTime && !left_running(&candidate, &policy),
                None => false,
            }
        })
        .copied()
        .collect();
    if checked.is_empty() {
        return Some(0);
    }
    let rm = rm()?;
    // First session: ask Restart Manager what each process is.
    let allowed: Vec<RM_UNIQUE_PROCESS> = {
        let s = Session::start(rm)?;
        if !register(rm, s.0, &checked) {
            return None;
        }
        affected(rm, s.0, checked.len())?
            .iter()
            .filter(|i| rm_allows(i, my_session) && checked.contains(&i.Process))
            .map(|i| i.Process)
            .collect()
    };
    if allowed.is_empty() {
        return Some(0);
    }
    // Second session: only the allowed ones.
    let s = Session::start(rm)?;
    if !register(rm, s.0, &allowed) {
        return None;
    }
    // What Restart Manager is now set to act on must be within the allowed list, and nothing it classes as
    // critical, a service or Explorer. Otherwise nothing is closed.
    let about_to_close = affected(rm, s.0, allowed.len())?;
    if about_to_close.iter().any(|i| !allowed.contains(&i.Process) || !rm_allows(i, my_session)) {
        return None;
    }
    if let Ok(mut list) = CLOSING.lock() {
        list.clone_from(&allowed);
    }
    // Ask each to close; Restart Manager ends the ones that don't.
    // SAFETY: no callback is used.
    if unsafe { (rm.shutdown)(s.0, RmForceShutdown.0 as u32, None) } != ERROR_SUCCESS {
        return None;
    }
    Some(allowed.len())
}

/// Closes open programs in the signed-in session. `temp_folders` are the folders about to be cleaned: a program
/// running from inside one is closed too.
pub fn close_programs(temp_folders: &[PathBuf], log: &mut dyn FnMut(&str)) {
    let chosen = choose(temp_folders);
    if chosen.is_empty() {
        return;
    }
    match shut_down(&chosen, temp_folders) {
        Some(0) => {}
        Some(1) => log("Closed 1 open program"),
        Some(n) => log(&format!("Closed {n} open programs")),
        None => log("Some programs could not be closed; files they are using will be left in place."),
    }
}

/// The session this process is in.
pub fn current_session() -> Option<u32> {
    // SAFETY: no arguments.
    session_of(unsafe { GetCurrentProcessId() })
}
