//! File-system building blocks. The rules they exist to enforce, in folders that ordinary users can write to:
//!
//! - No full path is ever handed to Windows to resolve. A folder is reached from the top of its drive one name at a
//!   time, each name opened relative to the handle of the folder above it, never through a link (`open_anchored`).
//! - Every folder on the way, and every folder being emptied, stays open for as long as it is being worked in, in
//!   a way that stops anyone renaming, moving or deleting it meanwhile (opened without delete sharing). If that
//!   can't be had because another program holds the folder, the folder is skipped, never worked in unprotected.
//! - What a thing is (file, folder, link) is asked of Windows through the opened handle, and it is deleted through
//!   that same handle.
//!
//! A folder can only be turned into a link while it is empty, so a folder that passed the check and has anything
//! in it cannot become one under the cleaner; if an empty one does, there is nothing in it to list.

use core::ffi::c_void;
use core::mem::{offset_of, size_of};

use std::path::{Path, PathBuf};

use windows::core::{Error, PCWSTR, PWSTR};
use windows::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows::Wdk::Storage::FileSystem::{
    NtCreateFile, FILE_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
    NTCREATEFILE_CREATE_OPTIONS,
};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, STATUS_ACCESS_DENIED, STATUS_DELETE_PENDING,
    STATUS_OBJECT_NAME_NOT_FOUND, STATUS_OBJECT_PATH_NOT_FOUND, STATUS_REPARSE_POINT_ENCOUNTERED,
    STATUS_SHARING_VIOLATION, UNICODE_STRING,
};
use windows::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FileAttributeTagInfo, FileDispositionInfo, FileDispositionInfoEx, FileIdBothDirectoryInfo,
    FileIdBothDirectoryRestartInfo, FileIdInfo, FileStandardInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    GetFinalPathNameByHandleW, SetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ACCESS_RIGHTS,
    FILE_ATTRIBUTE_TAG_INFO, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_DISPOSITION_INFO_EX_FLAGS,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO,
    FILE_ID_INFO, FILE_LIST_DIRECTORY, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_MODE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO, FILE_TRAVERSE, OPEN_EXISTING, SYNCHRONIZE,
};
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows::Win32::System::IO::IO_STATUS_BLOCK;

use crate::targets::Disk;

pub const ATTR_DIRECTORY: u32 = 0x10;
pub const ATTR_REPARSE_POINT: u32 = 0x400;

const ERROR_INVALID_FUNCTION: u32 = 1;
const ERROR_NO_MORE_FILES: u32 = 18;
const ERROR_NOT_SUPPORTED: u32 = 50;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// An open file or folder; closed when dropped.
pub struct Handle(pub HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful open and is closed exactly once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Text as a NUL-terminated UTF-16 string.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

/// UTF-16 up to the first NUL, as text.
pub fn from_wide(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

/// A full path in the form Windows takes literally (no length limit, no reinterpretation of the text).
pub fn long_path(p: &str) -> Vec<u16> {
    if p.starts_with(r"\\?\") {
        wide(p)
    } else if let Some(rest) = p.strip_prefix(r"\\") {
        wide(&format!(r"\\?\UNC\{rest}"))
    } else {
        wide(&format!(r"\\?\{p}"))
    }
}

/// The Windows error number inside an error from the `windows` crate.
pub fn win32_code(e: &Error) -> u32 {
    (e.code().0 as u32) & 0xFFFF
}

/// Sharing for files and links about to be deleted: other programs may go on using them however they like.
pub fn share_all() -> FILE_SHARE_MODE {
    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
}

/// Sharing for folders: others may read and add to the folder, but while this handle is open nobody can open it
/// for renaming, moving or deleting. If someone already has, opening this way fails and the folder is skipped.
pub fn share_no_delete() -> FILE_SHARE_MODE {
    FILE_SHARE_READ | FILE_SHARE_WRITE
}

/// Opens the folder the cleaner itself was started from, by its path, letting Windows resolve it as it did when it
/// started the program. This is the one place a full path is resolved, and only to learn where the cleaner is so
/// that folder can be recognised and kept; nothing is listed or deleted through this handle.
pub fn open_own_folder(path: &str) -> Result<Handle, u32> {
    let w = long_path(path);
    // SAFETY: `w` is a NUL-terminated string that outlives the call.
    let h = unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            (FILE_READ_ATTRIBUTES | SYNCHRONIZE).0,
            share_all(),
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    };
    h.map(Handle).map_err(|e| win32_code(&e))
}

/// Why a folder could not be reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkError {
    /// The folder, or one above it, isn't there.
    NotFound,
    /// The folder, or one above it, is a junction, symbolic link or other redirection.
    Link,
    /// Another program holds the folder, or one above it, open in a way that would let it be renamed or deleted
    /// while the cleaner works.
    InUse,
    /// Not a local drive path, not a folder, no permission, or anything else.
    Other,
}

/// A folder reached from the top of its drive one name at a time, with the drive's top folder and every folder on
/// the way still open. While this value lives, none of them can be renamed, moved or deleted, so the folder stays
/// where it was found.
pub struct Anchored {
    /// The top of the drive first, the folder itself last.
    chain: Vec<Handle>,
}

impl Anchored {
    /// The folder itself.
    pub fn dir(&self) -> &Handle {
        &self.chain[self.chain.len() - 1]
    }

    /// Identity of every folder from the top of the drive down to the folder itself; `None` if any can't be read.
    pub fn ids(&self) -> Option<Vec<FileId>> {
        self.chain.iter().map(file_id).collect()
    }
}

const WALK_ACCESS: FILE_ACCESS_RIGHTS = FILE_ACCESS_RIGHTS(FILE_LIST_DIRECTORY.0 | FILE_TRAVERSE.0 | FILE_READ_ATTRIBUTES.0);

/// Reaches the folder at `path` (a full path on a lettered drive, such as `C:\Users\alice\AppData\Local\Temp`)
/// without ever asking Windows to resolve a path: the top of the drive is opened, then each name in turn relative
/// to the handle above it, refusing anything that is not a real folder. Every handle is opened without delete
/// sharing and kept.
pub fn open_anchored(path: &str) -> Result<Anchored, WalkError> {
    let text = strip_long_prefix(path);
    let b = text.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return Err(WalkError::Other);
    }
    let names: Vec<Vec<u16>> = text[3..].split('\\').filter(|s| !s.is_empty()).map(|s| s.encode_utf16().collect()).collect();
    if names.iter().any(|n| !is_plain_name(n)) {
        return Err(WalkError::Other);
    }

    let top = wide(&format!(r"\\?\{}:\", b[0] as char));
    // SAFETY: `top` is a NUL-terminated string that outlives the call.
    let root = unsafe {
        CreateFileW(
            PCWSTR(top.as_ptr()),
            (WALK_ACCESS | SYNCHRONIZE).0,
            share_no_delete(),
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map(Handle)
    .map_err(|e| match win32_code(&e) {
        2 | 3 | 15 | 21 => WalkError::NotFound, // no such file, path or drive; drive not ready
        32 => WalkError::InUse,
        _ => WalkError::Other,
    })?;
    check_real_folder(&root)?;

    let mut chain = vec![root];
    for name in &names {
        let next = open_folder_in(&chain[chain.len() - 1], name)?;
        check_real_folder(&next)?;
        chain.push(next);
    }
    Ok(Anchored { chain })
}

/// Asked through the handle: a folder, and not a link of any kind.
fn check_real_folder(h: &Handle) -> Result<(), WalkError> {
    match info(h) {
        Ok(i) if i.is_link() => Err(WalkError::Link),
        Ok(i) if i.directory => Ok(()),
        _ => Err(WalkError::Other),
    }
}

/// Opens the folder `name` inside the open folder `parent`, relative to the parent's handle, for walking down to a
/// target. Windows is told not to pass through any link (and to open, not follow, one at the end, which the caller
/// then refuses). Opened without delete sharing.
fn open_folder_in(parent: &Handle, name: &[u16]) -> Result<Handle, WalkError> {
    match nt_open(parent, name, WALK_ACCESS, share_no_delete(), FILE_DIRECTORY_FILE, true) {
        Ok(h) => Ok(h),
        Err(status) if status == STATUS_REPARSE_POINT_ENCOUNTERED => Err(WalkError::Link),
        Err(status) if status == STATUS_SHARING_VIOLATION => Err(WalkError::InUse),
        Err(status) if status == STATUS_OBJECT_NAME_NOT_FOUND || status == STATUS_OBJECT_PATH_NOT_FOUND => {
            Err(WalkError::NotFound)
        }
        Err(_) => Err(WalkError::Other),
    }
}

/// Reads the disk for target discovery (`targets::build`) the same way cleaning does: through `open_anchored`,
/// never by resolving a path, never through a link.
pub struct HandleDisk;

impl Disk for HandleDisk {
    fn is_real_dir(&self, path: &Path) -> bool {
        open_anchored(&path.to_string_lossy()).is_ok()
    }

    fn exists(&self, path: &Path) -> bool {
        // A link in the way, or a folder another program is holding, is "there": it is listed, and cleaning then
        // skips it and says why.
        !matches!(open_anchored(&path.to_string_lossy()), Err(WalkError::NotFound))
    }

    fn real_subdirs(&self, path: &Path) -> Vec<PathBuf> {
        let Ok(folder) = open_anchored(&path.to_string_lossy()) else { return Vec::new() };
        let Ok(entries) = list(folder.dir()) else { return Vec::new() };
        let mut out: Vec<PathBuf> = entries
            .iter()
            .filter(|e| e.attributes & ATTR_DIRECTORY != 0 && e.attributes & ATTR_REPARSE_POINT == 0 && is_plain_name(&e.name))
            .map(|e| path.join(String::from_utf16_lossy(&e.name)))
            .collect();
        out.sort();
        out
    }
}

/// What an open handle really is, asked of Windows through the handle itself.
#[derive(Clone, Copy, Debug)]
pub struct Info {
    pub attributes: u32,
    pub size: u64,
    pub links: u32,
    pub directory: bool,
}

impl Info {
    /// A junction, symbolic link or any other reparse point.
    pub fn is_link(&self) -> bool {
        self.attributes & ATTR_REPARSE_POINT != 0
    }
}

pub fn info(h: &Handle) -> Result<Info, u32> {
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    let mut std_info = FILE_STANDARD_INFO::default();
    // SAFETY: each buffer is a properly sized, writable struct of the type the information class fills in.
    unsafe {
        GetFileInformationByHandleEx(
            h.0,
            FileAttributeTagInfo,
            &mut tag as *mut _ as *mut c_void,
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
        .map_err(|e| win32_code(&e))?;
        GetFileInformationByHandleEx(
            h.0,
            FileStandardInfo,
            &mut std_info as *mut _ as *mut c_void,
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
        .map_err(|e| win32_code(&e))?;
    }
    Ok(Info {
        attributes: tag.FileAttributes,
        size: std_info.EndOfFile.max(0) as u64,
        links: std_info.NumberOfLinks,
        directory: std_info.Directory,
    })
}

/// Where the opened thing really lives, with every link resolved, e.g. `C:\Users\alice\AppData\Local\Temp`.
pub fn final_path(h: &Handle) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    loop {
        // SAFETY: the buffer is writable for its whole length.
        let n = unsafe { GetFinalPathNameByHandleW(h.0, &mut buf, FILE_NAME_NORMALIZED) } as usize;
        if n == 0 {
            return None;
        }
        if n < buf.len() {
            let s = String::from_utf16(&buf[..n]).ok()?;
            return Some(strip_long_prefix(&s));
        }
        if n > 40_000 {
            return None;
        }
        buf = vec![0u16; n + 1];
    }
}

fn strip_long_prefix(s: &str) -> String {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s.to_string()
    }
}

/// The same location, compared the way Windows compares file names (letter case ignored, using Windows' own
/// table). A trailing backslash is ignored except on a drive root.
pub fn same_path(a: &str, b: &str) -> bool {
    fn trim(s: &str) -> Vec<u16> {
        let t = if s.len() > 3 { s.trim_end_matches('\\') } else { s };
        t.encode_utf16().collect()
    }
    let (wa, wb) = (trim(&strip_long_prefix(a)), trim(&strip_long_prefix(b)));
    if wa.is_empty() || wb.is_empty() {
        return false;
    }
    // SAFETY: both slices are valid for their lengths.
    unsafe { CompareStringOrdinal(&wa, &wb, true) == CSTR_EQUAL }
}

/// Identity of a file or folder: volume and file number. Two handles with the same identity are the same object,
/// whatever paths they were opened by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileId {
    pub volume: u64,
    pub id: u128,
}

pub fn file_id(h: &Handle) -> Option<FileId> {
    let mut fi = FILE_ID_INFO::default();
    // SAFETY: the buffer is a properly sized, writable FILE_ID_INFO.
    let ok = unsafe {
        GetFileInformationByHandleEx(h.0, FileIdInfo, &mut fi as *mut _ as *mut c_void, size_of::<FILE_ID_INFO>() as u32)
    };
    if ok.is_ok() {
        return Some(FileId { volume: fi.VolumeSerialNumber, id: u128::from_le_bytes(fi.FileId.Identifier) });
    }
    // File systems without 128-bit identifiers (FAT, exFAT).
    let mut bh = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the buffer is a properly sized, writable BY_HANDLE_FILE_INFORMATION.
    unsafe { GetFileInformationByHandle(h.0, &mut bh) }.ok()?;
    Some(FileId {
        volume: bh.dwVolumeSerialNumber as u64,
        id: ((bh.nFileIndexHigh as u128) << 32) | bh.nFileIndexLow as u128,
    })
}

/// One name in a folder listing. The attributes are only a hint for how to open it: what it really is gets asked
/// again through the opened handle.
pub struct Entry {
    pub name: Vec<u16>,
    pub attributes: u32,
    /// The file's size as the listing gives it. Used only for the preview's "would free" figure.
    pub size: u64,
}

/// Lists a folder through its handle.
pub fn list(dir: &Handle) -> Result<Vec<Entry>, u32> {
    const BYTES: usize = 64 * 1024;
    let mut buf = vec![0u64; BYTES / 8]; // u64 elements keep the buffer aligned for the records
    let mut out = Vec::new();
    let mut class = FileIdBothDirectoryRestartInfo;
    let header = size_of::<FILE_ID_BOTH_DIR_INFO>();
    let name_at = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
    loop {
        // SAFETY: the buffer is writable for BYTES bytes.
        let got = unsafe { GetFileInformationByHandleEx(dir.0, class, buf.as_mut_ptr() as *mut c_void, BYTES as u32) };
        if let Err(e) = got {
            return match win32_code(&e) {
                ERROR_NO_MORE_FILES => Ok(out),
                code => Err(code),
            };
        }
        class = FileIdBothDirectoryInfo;

        let base = buf.as_ptr() as *const u8;
        let mut offset = 0usize;
        loop {
            if offset + header > BYTES {
                break;
            }
            // SAFETY: `offset + header` is within the buffer; the record is read unaligned.
            let rec: FILE_ID_BOTH_DIR_INFO = unsafe { core::ptr::read_unaligned(base.add(offset) as *const _) };
            let name_bytes = rec.FileNameLength as usize;
            if offset + name_at + name_bytes > BYTES {
                break;
            }
            let mut name = vec![0u16; name_bytes / 2];
            // SAFETY: the source range was bounds-checked above; the destination has `name_bytes / 2` elements.
            unsafe {
                core::ptr::copy_nonoverlapping(base.add(offset + name_at), name.as_mut_ptr() as *mut u8, name.len() * 2);
            }
            let dot = b'.' as u16;
            if name != [dot] && name != [dot, dot] {
                out.push(Entry { name, attributes: rec.FileAttributes, size: rec.EndOfFile.max(0) as u64 });
            }
            if rec.NextEntryOffset == 0 {
                break;
            }
            offset += rec.NextEntryOffset as usize;
        }
    }
}

/// A name that is safe to open relative to a folder handle: one plain component, nothing that could step out of the
/// folder or address something other than the file itself.
pub fn is_plain_name(name: &[u16]) -> bool {
    let dot = b'.' as u16;
    if name.is_empty() || name.len() > 255 || name == [dot] || name == [dot, dot] {
        return false;
    }
    !name.iter().any(|&c| c == 0 || c == b'\\' as u16 || c == b'/' as u16 || c == b':' as u16)
}

#[derive(Debug, PartialEq, Eq)]
pub enum OpenError {
    /// Already gone (or being deleted).
    Gone,
    /// Another program has it open in a way that forbids this.
    InUse,
    Denied,
    Other,
}

/// Opens `name` inside the folder `parent`, relative to the folder's handle, without following a link. If `name` is
/// a junction or symbolic link, the link itself is opened, never what it points to. `share` is `share_no_delete`
/// for a folder that will be worked in, `share_all` for a file or link that is only going to be deleted.
pub fn open_child(parent: &Handle, name: &[u16], access: FILE_ACCESS_RIGHTS, share: FILE_SHARE_MODE) -> Result<Handle, OpenError> {
    nt_open(parent, name, access, share, NTCREATEFILE_CREATE_OPTIONS(0), false).map_err(|status| {
        if status == STATUS_SHARING_VIOLATION {
            OpenError::InUse
        } else if status == STATUS_ACCESS_DENIED {
            OpenError::Denied
        } else if status == STATUS_OBJECT_NAME_NOT_FOUND
            || status == STATUS_OBJECT_PATH_NOT_FOUND
            || status == STATUS_DELETE_PENDING
        {
            OpenError::Gone
        } else {
            OpenError::Other
        }
    })
}

/// One name, opened relative to its parent's handle; a link at that name is opened itself, not followed.
fn nt_open(
    parent: &Handle,
    name: &[u16],
    access: FILE_ACCESS_RIGHTS,
    share: FILE_SHARE_MODE,
    extra_options: NTCREATEFILE_CREATE_OPTIONS,
    refuse_links: bool,
) -> Result<Handle, windows::Win32::Foundation::NTSTATUS> {
    if !is_plain_name(name) {
        return Err(windows::Win32::Foundation::STATUS_OBJECT_NAME_INVALID);
    }
    let bytes = (name.len() * 2) as u16;
    let us = UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: PWSTR(name.as_ptr() as *mut u16) };
    let oa = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.0,
        ObjectName: &us,
        Attributes: if refuse_links { OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE } else { OBJ_CASE_INSENSITIVE },
        SecurityDescriptor: core::ptr::null(),
        SecurityQualityOfService: core::ptr::null(),
    };
    let mut h = HANDLE::default();
    let mut iosb = IO_STATUS_BLOCK::default();
    // SAFETY: every pointer refers to a local that outlives the call; the name buffer is only read.
    let status = unsafe {
        NtCreateFile(
            &mut h,
            access | SYNCHRONIZE,
            &oa,
            &mut iosb,
            None,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            share,
            FILE_OPEN,
            extra_options | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            None,
            0,
        )
    };
    if status.is_ok() {
        Ok(Handle(h))
    } else {
        Err(status)
    }
}

/// The real Windows folder (`C:\Windows`), asked of Windows itself, never taken from an environment variable.
pub fn windows_dir() -> Option<String> {
    let mut buf = [0u16; 300];
    // SAFETY: the buffer is writable for its length.
    let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
    (n > 0 && n < buf.len()).then(|| from_wide(&buf))
}

/// Deletes the opened file, empty folder or link through its handle. A read-only file is deleted without first
/// changing its attributes, and the name disappears at once even if another program still has the file open.
pub fn delete(h: &Handle) -> Result<(), u32> {
    // FILE_DISPOSITION_FLAG_DELETE | POSIX_SEMANTICS | IGNORE_READONLY_ATTRIBUTE
    let ex = FILE_DISPOSITION_INFO_EX { Flags: FILE_DISPOSITION_INFO_EX_FLAGS(0x1 | 0x2 | 0x10) };
    // SAFETY: the buffer is a properly sized struct of the type the information class expects.
    let r = unsafe {
        SetFileInformationByHandle(
            h.0,
            FileDispositionInfoEx,
            &ex as *const _ as *const c_void,
            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    };
    match r {
        Ok(()) => Ok(()),
        Err(e) => match win32_code(&e) {
            // A file system that doesn't know the newer request (FAT, exFAT): the plain one.
            ERROR_INVALID_PARAMETER | ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED => {
                let plain = FILE_DISPOSITION_INFO { DeleteFile: true };
                // SAFETY: as above.
                unsafe {
                    SetFileInformationByHandle(
                        h.0,
                        FileDispositionInfo,
                        &plain as *const _ as *const c_void,
                        size_of::<FILE_DISPOSITION_INFO>() as u32,
                    )
                }
                .map_err(|e| win32_code(&e))
            }
            code => Err(code),
        },
    }
}
