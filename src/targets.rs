//! The fixed list of locations (SPEC.md "What it cleans") and the checks that refuse anything else.
//! Nothing outside this list is ever touched. No settings, no user-supplied paths.

use std::path::{Path, PathBuf};

/// How a location is cleaned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    /// Everything inside the folder; the folder itself stays.
    Contents,
    /// Only `*.tmp` files directly in the folder (not in subfolders).
    TmpFiles,
}

/// One place the cleaner empties, with the label shown in the window.
#[derive(Clone, Debug)]
pub struct Target {
    pub label: String,
    pub path: PathBuf,
    pub kind: TargetKind,
}

/// A user profile from the registry ProfileList.
#[derive(Clone, Debug)]
pub struct UserProfile {
    /// Folder name, used in the labels shown in the window ("alice: Temp").
    pub name: String,
    pub path: PathBuf,
}

impl UserProfile {
    pub fn new(name: &str, path: impl Into<PathBuf>) -> Self {
        UserProfile { name: clean_name(name), path: path.into() }
    }
}

/// Folder names are shown in the window: drop control and invisible formatting characters (such as right-to-left
/// overrides) so a name can't disguise itself or garble the display.
pub fn clean_name(s: &str) -> String {
    s.chars().filter(|&c| !c.is_control() && !is_format_char(c)).collect()
}

/// Unicode "format" characters (category Cf): invisible, and some reorder the text around them.
fn is_format_char(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0x180E
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB
        | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A
        | 0xE0001 | 0xE0020..=0xE007F)
}

/// Where things are on this machine. Built from the real system by the app, or from a fake tree by the tests.
#[derive(Clone, Debug, Default)]
pub struct MachineLayout {
    /// `C:\Windows`
    pub system_root: PathBuf,
    /// `C:\`
    pub system_drive: PathBuf,
    pub profiles: Vec<UserProfile>,
    /// Machine-wide TEMP/TMP from the Session Manager key, when not `%SystemRoot%\Temp`.
    pub extra_system_temps: Vec<PathBuf>,
    /// The folder the cleaner itself runs from: never cleaned (people run tools straight from a zip in Temp).
    pub own_folder: Option<PathBuf>,
}

// Folder names a Contents target may end in. A target whose last folder isn't one of these is refused, so a mistake
// in path building can never point the cleaner at a profile, AppData or Windows itself.
const CACHE_LEAVES: &[&str] = &[
    "Temp", "INetCache", "cache", "Code Cache", "GPUCache", "ShaderCache", "GrShaderCache", "cache2", "startupCache",
    "thumbnails",
];

const CHROMIUM_USER_DATA: &[(&str, &str)] = &[
    ("Chrome", r"AppData\Local\Google\Chrome\User Data"),
    ("Edge", r"AppData\Local\Microsoft\Edge\User Data"),
    ("Brave", r"AppData\Local\BraveSoftware\Brave-Browser\User Data"),
    ("Vivaldi", r"AppData\Local\Vivaldi\User Data"),
    ("Opera", r"AppData\Local\Opera Software\Opera Stable"), // Opera: cache under Local ...
    ("Opera GX", r"AppData\Local\Opera Software\Opera GX Stable"),
    ("Opera", r"AppData\Roaming\Opera Software\Opera Stable"), // ... older builds kept it with the settings
    ("Opera GX", r"AppData\Roaming\Opera Software\Opera GX Stable"),
];

const CHROMIUM_PROFILE_CACHES: &[&str] = &["Cache", "Code Cache", "GPUCache"];
const CHROMIUM_SHARED_CACHES: &[&str] = &["ShaderCache", "GrShaderCache"];
const FIREFOX_CACHES: &[&str] = &["cache2", "startupCache", "thumbnails"];

/// How target discovery reads the disk. The Windows app uses `win::fs::HandleDisk`, which reaches every folder
/// from the top of its drive one name at a time and never passes through a link. `StdDisk` is the plain portable
/// version for the rule tests, which also run on Linux.
pub trait Disk {
    /// A real folder, reached without passing through a link.
    fn is_real_dir(&self, path: &Path) -> bool;
    /// Something is there: a real folder, or something in its place or in its way (a link, a file). Such a target
    /// is listed, and cleaning then refuses it and says why.
    fn exists(&self, path: &Path) -> bool;
    /// The real folders directly inside `path` (never a junction or symbolic link), sorted by name.
    fn real_subdirs(&self, path: &Path) -> Vec<PathBuf>;
}

/// Reads the disk through the standard library. Not used by the Windows app: resolving paths this way can pass
/// through links.
pub struct StdDisk;

impl Disk for StdDisk {
    fn is_real_dir(&self, path: &Path) -> bool {
        matches!(std::fs::symlink_metadata(path), Ok(meta) if meta.is_dir() && !meta_is_link(&meta))
    }

    fn exists(&self, path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok()
    }

    fn real_subdirs(&self, path: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(path) else { return out };
        for e in entries.flatten() {
            let path = e.path();
            if self.is_real_dir(&path) {
                out.push(path);
            }
        }
        out.sort();
        out
    }
}

/// Folders directly inside a target that are left alone with everything in them.
///
/// `INetCache\Content.Outlook` is where Outlook opens attachments. People edit an attachment there, press Save,
/// and their changes exist nowhere else (owner, 2026-11-16).
pub fn kept_inside(target: &Target) -> &'static [&'static str] {
    let leaf = target.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if target.kind == TargetKind::Contents && leaf.eq_ignore_ascii_case("INetCache") {
        &["Content.Outlook"]
    } else {
        &[]
    }
}

/// True when `name` (as listed by Windows) is one of `kept`, ignoring letter case.
pub fn is_kept_name(name: &[u16], kept: &[&str]) -> bool {
    let lower = |c: u16| if (b'A' as u16..=b'Z' as u16).contains(&c) { c + 32 } else { c };
    kept.iter().any(|k| {
        let k: Vec<u16> = k.encode_utf16().collect();
        k.len() == name.len() && k.iter().zip(name).all(|(&a, &b)| lower(a) == lower(b))
    })
}

/// Builds the list of locations that exist on this machine.
pub fn build(m: &MachineLayout, disk: &dyn Disk) -> Vec<Target> {
    let mut list = Vec::new();

    for p in &m.profiles {
        let who = &p.name;
        add(&mut list, m, disk, format!("{who}: Temp"), join(&p.path, r"AppData\Local\Temp"), TargetKind::Contents);
        add(
            &mut list,
            m,
            disk,
            format!("{who}: Internet Explorer / WebView cache"),
            join(&p.path, r"AppData\Local\Microsoft\Windows\INetCache"),
            TargetKind::Contents,
        );
        add(
            &mut list,
            m,
            disk,
            format!("{who}: Java cache"),
            join(&p.path, r"AppData\LocalLow\Sun\Java\Deployment\cache"),
            TargetKind::Contents,
        );

        for (browser, rel) in CHROMIUM_USER_DATA {
            let user_data = join(&p.path, rel);
            if !disk.is_real_dir(&user_data) {
                continue;
            }
            for profile_dir in chromium_profiles(disk, &user_data) {
                let prof = if profile_dir == user_data {
                    String::new()
                } else {
                    format!(" ({})", leaf_name(&profile_dir))
                };
                for c in CHROMIUM_PROFILE_CACHES {
                    add(&mut list, m, disk, format!("{who}: {browser}{prof} {c}"), profile_dir.join(c), TargetKind::Contents);
                }
            }
            for c in CHROMIUM_SHARED_CACHES {
                add(&mut list, m, disk, format!("{who}: {browser} {c}"), user_data.join(c), TargetKind::Contents);
            }
        }

        let firefox = join(&p.path, r"AppData\Local\Mozilla\Firefox\Profiles");
        for dir in disk.real_subdirs(&firefox) {
            for c in FIREFOX_CACHES {
                add(
                    &mut list,
                    m,
                    disk,
                    format!("{who}: Firefox ({}) {c}", leaf_name(&dir)),
                    dir.join(c),
                    TargetKind::Contents,
                );
            }
        }
    }

    let win = &m.system_root;
    add(&mut list, m, disk, "Windows Temp".into(), join(win, "Temp"), TargetKind::Contents);
    for t in &m.extra_system_temps {
        add_custom_temp(&mut list, m, disk, "Windows Temp (custom)".into(), t.clone());
    }
    add(
        &mut list,
        m,
        disk,
        "Local Service Temp".into(),
        join(win, r"ServiceProfiles\LocalService\AppData\Local\Temp"),
        TargetKind::Contents,
    );
    add(
        &mut list,
        m,
        disk,
        "Network Service Temp".into(),
        join(win, r"ServiceProfiles\NetworkService\AppData\Local\Temp"),
        TargetKind::Contents,
    );
    add(
        &mut list,
        m,
        disk,
        "System account Temp".into(),
        join(win, r"System32\config\systemprofile\AppData\Local\Temp"),
        TargetKind::Contents,
    );

    add(&mut list, m, disk, format!("*.tmp in {}", m.system_drive.display()), m.system_drive.clone(), TargetKind::TmpFiles);
    add(&mut list, m, disk, "*.tmp in Windows".into(), win.clone(), TargetKind::TmpFiles);
    add(&mut list, m, disk, "*.tmp in System32".into(), join(win, "System32"), TargetKind::TmpFiles);
    add(&mut list, m, disk, "*.tmp in SysWOW64".into(), join(win, "SysWOW64"), TargetKind::TmpFiles);

    list
}

/// Chromium profile folders: `Default`, `Profile N`, `Guest Profile`; Opera keeps its profile in the root.
fn chromium_profiles(disk: &dyn Disk, user_data: &Path) -> Vec<PathBuf> {
    let mut out = vec![user_data.to_path_buf()];
    for d in disk.real_subdirs(user_data) {
        let n = leaf_name(&d).to_ascii_lowercase();
        if n == "default" || n.starts_with("profile ") || n == "guest profile" {
            out.push(d);
        }
    }
    out
}

/// The last folder name, cleaned for use in a label.
fn leaf_name(p: &Path) -> String {
    clean_name(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}

fn add(list: &mut Vec<Target>, m: &MachineLayout, disk: &dyn Disk, label: String, path: PathBuf, kind: TargetKind) {
    if path.as_os_str().is_empty() || !disk.exists(&path) {
        return;
    }
    let full = norm(&path);
    if list.iter().any(|t| t.kind == kind && same(&norm(&t.path), &full)) {
        return;
    }
    if kind == TargetKind::Contents && !is_safe_contents_target(Path::new(&full), m, false) {
        return;
    }
    list.push(Target { label, path: PathBuf::from(full), kind });
}

fn add_custom_temp(list: &mut Vec<Target>, m: &MachineLayout, disk: &dyn Disk, label: String, path: PathBuf) {
    if path.as_os_str().is_empty() || !disk.exists(&path) {
        return;
    }
    let full = norm(&path);
    if list.iter().any(|t| same(&norm(&t.path), &full)) {
        return;
    }
    if !is_safe_contents_target(Path::new(&full), m, true) {
        return;
    }
    list.push(Target { label, path: PathBuf::from(full), kind: TargetKind::Contents });
}

/// Joins a Windows-style relative path (`AppData\Local\Temp`) onto a root.
pub fn join(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for part in rel.split('\\').filter(|s| !s.is_empty()) {
        p.push(part);
    }
    p
}

/// Full path as text, without a trailing separator, except that a drive root keeps its own (`C:\`, never `C:`,
/// which Windows reads as "the current folder on drive C").
pub fn norm(p: &Path) -> String {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let s = abs.to_string_lossy().into_owned();
    if abs.parent().is_none() {
        return s; // a root
    }
    s.trim_end_matches(std::path::is_separator).to_string()
}

fn upper(s: &str) -> String {
    s.chars().flat_map(char::to_uppercase).collect()
}

/// Same path, ignoring letter case.
pub fn same(a: &str, b: &str) -> bool {
    upper(a) == upper(b)
}

/// True when `child` is strictly inside `parent`.
pub fn is_under(child: &Path, parent: &Path) -> bool {
    let (c, p) = (upper(&norm(child)), upper(&norm(parent)));
    if c.len() <= p.len() || !c.starts_with(&p) {
        return false;
    }
    if p.ends_with(std::path::is_separator) {
        return true; // parent is a drive root ("C:\")
    }
    c[p.len()..].starts_with(std::path::is_separator)
}

#[cfg(windows)]
fn meta_is_link(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn meta_is_link(m: &std::fs::Metadata) -> bool {
    m.file_type().is_symlink()
}

/// Last line of defence: refuses any target that isn't plainly a temp or cache folder.
/// `custom` is for a TEMP setting read from the machine's registry: accepted only if the folder is named `Temp` or
/// `Tmp` (any letter case). A name that merely contains "temp", such as `Templates`, is refused.
pub fn is_safe_contents_target(path: &Path, m: &MachineLayout, custom: bool) -> bool {
    if path.as_os_str().is_empty() {
        return false;
    }
    let full = norm(path);
    let full_path = Path::new(&full);

    // Never a drive root, Windows, System32, a profile, or anything above them.
    if full_path.parent().is_none() {
        return false;
    }
    let mut protected: Vec<PathBuf> = Vec::new();
    if !m.system_root.as_os_str().is_empty() {
        protected.push(m.system_root.clone());
        protected.push(join(&m.system_root, "System32"));
        protected.push(join(&m.system_root, "SysWOW64"));
    }
    for p in &m.profiles {
        protected.push(p.path.clone());
        protected.push(join(&p.path, "AppData"));
        protected.push(join(&p.path, r"AppData\Local"));
        protected.push(join(&p.path, r"AppData\Roaming"));
        protected.push(join(&p.path, r"AppData\LocalLow"));
    }
    for d in &protected {
        if same(&norm(d), &full) || is_under(d, full_path) {
            return false; // the target is a protected folder, or above one
        }
    }
    // Never a target that is the cleaner's own folder or inside it. (The opposite case, the cleaner sitting inside a
    // target such as Temp, is handled while cleaning, which keeps that folder.)
    if let Some(own) = &m.own_folder {
        if same(&norm(own), &full) || is_under(full_path, own) {
            return false;
        }
    }

    let leaf = full_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if custom {
        return leaf.eq_ignore_ascii_case("temp") || leaf.eq_ignore_ascii_case("tmp");
    }
    CACHE_LEAVES.iter().any(|c| c.eq_ignore_ascii_case(&leaf))
}

/// True for a file name ending in `.tmp` (any letter case). `x.tmpx` and `x.tmp.bak` are not temp files.
pub fn is_tmp_name(name: &[u16]) -> bool {
    const EXT: [u16; 4] = [b'.' as u16, b't' as u16, b'm' as u16, b'p' as u16];
    if name.len() < EXT.len() {
        return false;
    }
    name[name.len() - EXT.len()..].iter().zip(EXT).all(|(&c, e)| {
        let lower = if (b'A' as u16..=b'Z' as u16).contains(&c) { c + 32 } else { c };
        lower == e
    })
}
