//! A fake machine in a temp folder: junk in every location the cleaner empties, and a "keeper" file in every
//! location SPEC.md says it must never touch.

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use tempcleaner::targets::{MachineLayout, UserProfile};

static NEXT: AtomicU32 = AtomicU32::new(0);

pub struct FakeMachine {
    pub root: PathBuf,
    pub layout: MachineLayout,
    pub junk: Vec<PathBuf>,
    pub keepers: Vec<PathBuf>,
}

/// The real, fully spelled-out location of a folder (the test runner's temp path is often a short 8.3 name).
pub fn real_path(p: &Path) -> PathBuf {
    let c = fs::canonicalize(p).expect("canonicalize");
    let s = c.to_string_lossy().into_owned();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
}

impl FakeMachine {
    pub fn new() -> FakeMachine {
        Self::new_in(&std::env::temp_dir())
    }

    /// A fake machine inside `base` (which must exist).
    pub fn new_in(base: &Path) -> FakeMachine {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let name = format!("tc-test-{}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst), nanos);
        let root = real_path(base).join(name);
        fs::create_dir_all(&root).unwrap();
        let (win, users) = (root.join("Windows"), root.join("Users"));
        let mut m = FakeMachine {
            layout: MachineLayout { system_root: win.clone(), system_drive: root.clone(), ..Default::default() },
            root: root.clone(),
            junk: Vec::new(),
            keepers: Vec::new(),
        };
        for who in ["alice", "bob"] {
            let u = users.join(who);
            m.layout.profiles.push(UserProfile::new(who, u.clone()));
            m.j(&u, r"AppData\Local\Temp\setup.log");
            m.j(&u, r"AppData\Local\Temp\sub\deep\x.bin");
            m.j(&u, r"AppData\Local\Microsoft\Windows\INetCache\IE\a.htm");
            // Outlook opens attachments here; edits saved in place exist nowhere else.
            m.k(&u, r"AppData\Local\Microsoft\Windows\INetCache\Content.Outlook\AB12CD34\budget (edited).xlsx");
            m.j(&u, r"AppData\LocalLow\Sun\Java\Deployment\cache\6.0\x.jar");
            for b in [r"Google\Chrome", r"Microsoft\Edge", r"BraveSoftware\Brave-Browser", "Vivaldi"] {
                let ud = format!(r"AppData\Local\{b}\User Data\");
                m.j(&u, &format!(r"{ud}Default\Cache\Cache_Data\f_000001"));
                m.j(&u, &format!(r"{ud}Default\Code Cache\js\index"));
                m.j(&u, &format!(r"{ud}Profile 1\GPUCache\data_0"));
                m.j(&u, &format!(r"{ud}ShaderCache\data_1"));
                m.k(&u, &format!(r"{ud}Default\Bookmarks"));
                m.k(&u, &format!(r"{ud}Default\History"));
                m.k(&u, &format!(r"{ud}Default\Login Data"));
                m.k(&u, &format!(r"{ud}Default\Network\Cookies"));
                m.k(&u, &format!(r"{ud}Default\Local Storage\leveldb\000003.log"));
                m.k(&u, &format!(r"{ud}Default\Session Storage\000003.log"));
                m.k(&u, &format!(r"{ud}Default\IndexedDB\x\y"));
                m.k(&u, &format!(r"{ud}Default\Service Worker\CacheStorage\x"));
                m.k(&u, &format!(r"{ud}Default\Extensions\abc\manifest.json"));
                m.k(&u, &format!(r"{ud}Local State"));
            }
            m.j(&u, r"AppData\Local\Opera Software\Opera Stable\Cache\Cache_Data\f_1");
            m.k(&u, r"AppData\Roaming\Opera Software\Opera Stable\Bookmarks");
            m.j(&u, r"AppData\Local\Opera Software\Opera GX Stable\Cache\Cache_Data\f_1");
            m.k(&u, r"AppData\Roaming\Opera Software\Opera GX Stable\Bookmarks");
            m.j(&u, r"AppData\Local\Mozilla\Firefox\Profiles\abcd.default-release\cache2\entries\E1");
            m.j(&u, r"AppData\Local\Mozilla\Firefox\Profiles\abcd.default-release\startupCache\s.bin");
            m.k(&u, r"AppData\Roaming\Mozilla\Firefox\Profiles\abcd.default-release\places.sqlite");
            m.k(&u, r"AppData\Roaming\Mozilla\Firefox\Profiles\abcd.default-release\cookies.sqlite");
            m.k(&u, r"AppData\Local\CrashDumps\app.exe.123.dmp");
            m.k(&u, r"AppData\Local\Microsoft\Windows\Explorer\thumbcache_256.db");
            m.k(&u, r"AppData\Roaming\Microsoft\Windows\Recent\x.lnk");
            m.k(&u, r"Documents\taxes.xlsx");
            m.k(&u, r"Downloads\installer.exe");
            m.k(&u, r"Desktop\notes.txt");
            m.k(&u, r"OneDrive\photo.jpg");
        }
        m.j(&win, r"Temp\cab_123.tmp");
        m.j(&win, r"ServiceProfiles\LocalService\AppData\Local\Temp\a");
        m.j(&win, r"ServiceProfiles\NetworkService\AppData\Local\Temp\b");
        m.j(&win, r"System32\config\systemprofile\AppData\Local\Temp\c");
        m.j(&win, r"System32\x123.tmp");
        m.j(&win, r"SysWOW64\y.tmp");
        m.j(&win, "z.TMP");
        m.j(&root, "root.tmp");
        m.k(&win, r"System32\kernel32.dll");
        m.k(&win, r"System32\a.tmpx"); // the 8.3 "*.tmp matches .tmpx" trap
        m.k(&win, r"System32\drivers\x.tmp"); // the .tmp sweep is not recursive
        m.k(&win, r"Minidump\111526-01.dmp");
        m.k(&win, "MEMORY.DMP");
        m.k(&win, r"Prefetch\APP.EXE-1234.pf");
        m.k(&win, r"SoftwareDistribution\Download\update.cab");
        // Delivery Optimization's cache sits in the same service profile as a Temp folder that is cleaned.
        m.k(&win, r"ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache\x");
        m.k(&win, r"System32\winevt\Logs\System.evtx");
        m.k(&root, r"ProgramData\Microsoft\Windows\WER\ReportArchive\AppCrash_x\Report.wer");
        m.k(&root, "pagefile.sys");
        m.k(&root, r"Windows.old\Windows\x");
        m.k(&root, r"$Recycle.Bin\S-1-5-21\$R123.docx");
        m
    }

    /// A path inside the fake machine, from a Windows-style relative path.
    pub fn p(&self, rel: &str) -> PathBuf {
        tempcleaner::targets::join(&self.root, rel)
    }

    fn make(under: &Path, rel: &str) -> PathBuf {
        let f = tempcleaner::targets::join(under, rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(&f, "x".repeat(1000)).unwrap();
        f
    }

    fn j(&mut self, under: &Path, rel: &str) {
        self.junk.push(Self::make(under, rel));
    }

    fn k(&mut self, under: &Path, rel: &str) {
        self.keepers.push(Self::make(under, rel));
    }
}

impl Drop for FakeMachine {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
