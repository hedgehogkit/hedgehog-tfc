//! Which systems the cleaner runs on: Windows 10 22H2 and Windows 11. Not older Windows, and not Windows Server
//! (owner, 2026-11-16). The app checks this at start and changes nothing on anything else. The decision is here,
//! apart from the Windows code that reads the version, so it is tested on every system the tests run on.

/// The oldest build that is supported: Windows 10 22H2. Windows 11 is version 10.0 too, with builds from 22000.
pub const MIN_BUILD: u32 = 19045;

/// The running system, as Windows itself reports it (not the version a program's manifest makes Windows claim).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OsVersion {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    /// A desktop edition (Home, Pro, Enterprise, Education...). False for every Server edition and for a domain
    /// controller.
    pub workstation: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    Server,
    TooOld,
    /// Windows wouldn't say what it is. Treated as unsupported.
    Unknown,
}

/// Whether the cleaner may run here. `None` (the version couldn't be read) is refused.
pub fn check(v: Option<OsVersion>) -> Result<(), Unsupported> {
    let Some(v) = v else { return Err(Unsupported::Unknown) };
    if !v.workstation {
        return Err(Unsupported::Server);
    }
    if v.major < 10 || (v.major == 10 && v.build < MIN_BUILD) {
        return Err(Unsupported::TooOld);
    }
    Ok(())
}

/// What the user is told. Nothing has been changed when this is shown.
pub fn message(why: Unsupported) -> &'static str {
    match why {
        Unsupported::Server => "This cleaner is for Windows 10 and 11. It doesn't run on Windows Server.\n\nNothing was changed.",
        Unsupported::TooOld => {
            "This cleaner is for Windows 10 (version 22H2) and Windows 11. It doesn't run on this version of Windows.\n\nNothing was changed."
        }
        Unsupported::Unknown => {
            "This cleaner is for Windows 10 and 11. It couldn't tell which version of Windows this is, so it won't run.\n\nNothing was changed."
        }
    }
}
