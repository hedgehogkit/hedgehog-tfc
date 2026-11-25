//! Build settings for the Windows exe. No build dependencies: the manifest is embedded by the Microsoft linker and the
//! version details are written here as a compiled resource file the linker accepts directly.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=app.manifest");

    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let abi = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" || abi != "msvc" {
        return;
    }

    // The manifest: ask for administrator rights, per-monitor scaling, long paths, current-style controls.
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("app.manifest");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");

    // Windows loads every DLL this exe needs from System32 only, never from the folder the exe sits in (often
    // Downloads). 0x800 is LOAD_LIBRARY_SEARCH_SYSTEM32; the loader applies it before any of our code runs.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    // The test programs get the same setting, so tests/dll_search.rs checks what the exe does.
    println!("cargo:rustc-link-arg-tests=/DEPENDENTLOADFLAG:0x800");

    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
        println!("cargo:rustc-link-arg-bins=/CETCOMPAT"); // hardware shadow stacks where the processor has them
    }

    // Version details (file Properties, Details tab).
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let mut parts = [0u16; 4];
    for (i, p) in version.split('.').take(3).enumerate() {
        parts[i] = p.parse().unwrap_or(0);
    }
    let strings = [
        ("CompanyName", "Hedgehog"),
        ("FileDescription", "Hedgehog TFC - Temp File Cleaner"),
        ("FileVersion", version.as_str()),
        ("InternalName", "HedgehogTFC"),
        ("LegalCopyright", "The Hedgehog authors (MIT licence)"),
        ("OriginalFilename", "HedgehogTFC.exe"),
        ("ProductName", "Hedgehog TFC - Temp File Cleaner"),
        ("ProductVersion", version.as_str()),
    ];
    let res = PathBuf::from(env::var("OUT_DIR").unwrap()).join("version.res");
    let icon = fs::read("assets/HedgehogTFC.ico").expect("read assets/HedgehogTFC.ico");
    println!("cargo:rerun-if-changed=assets/HedgehogTFC.ico");
    fs::write(&res, res_file(&version_info(parts, &strings), &icon)).expect("write version.res");
    println!("cargo:rustc-link-arg-bins={}", res.display());
}

fn pad4(b: &mut Vec<u8>) {
    while b.len() % 4 != 0 {
        b.push(0);
    }
}

fn utf16z(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for u in s.encode_utf16().chain(std::iter::once(0)) {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

/// One block of a version resource: length, value length, type (1 = text), key, value, children; each part starts
/// on a 4-byte boundary.
fn block(key: &str, text: bool, value: &[u8], value_len: u16, children: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0u8; 6];
    b[2..4].copy_from_slice(&value_len.to_le_bytes());
    b[4..6].copy_from_slice(&(text as u16).to_le_bytes());
    b.extend_from_slice(&utf16z(key));
    pad4(&mut b);
    b.extend_from_slice(value);
    for c in children {
        pad4(&mut b);
        b.extend_from_slice(c);
    }
    let len = b.len() as u16;
    b[0..2].copy_from_slice(&len.to_le_bytes());
    b
}

fn version_info(v: [u16; 4], strings: &[(&str, &str)]) -> Vec<u8> {
    let ms = ((v[0] as u32) << 16) | v[1] as u32;
    let ls = ((v[2] as u32) << 16) | v[3] as u32;
    let fixed: [u32; 13] = [0xFEEF_04BD, 0x0001_0000, ms, ls, ms, ls, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0];
    let mut fixed_bytes = Vec::new();
    for d in fixed {
        fixed_bytes.extend_from_slice(&d.to_le_bytes());
    }

    let entries: Vec<Vec<u8>> = strings
        .iter()
        .map(|(k, val)| {
            let value = utf16z(val);
            block(k, true, &value, (value.len() / 2) as u16, &[])
        })
        .collect();
    let table = block("040904B0", true, &[], 0, &entries); // US English, Unicode
    let string_info = block("StringFileInfo", true, &[], 0, &[table]);
    let translation = block("Translation", false, &[0x09, 0x04, 0xB0, 0x04], 4, &[]);
    let var_info = block("VarFileInfo", true, &[], 0, &[translation]);
    block("VS_VERSION_INFO", false, &fixed_bytes, fixed_bytes.len() as u16, &[string_info, var_info])
}

/// Wraps the version block and the app icon as a compiled resource file: an empty first entry, then the version
/// resource (type 16, name 1), then each image of the .ico as an icon (type 3, names 1..n) and the icon group that
/// points at them (type 14, name 1, which is what the window and Explorer load). All US English.
fn res_file(data: &[u8], ico: &[u8]) -> Vec<u8> {
    fn header(out: &mut Vec<u8>, data_size: u32, kind: u16, name: u16, flags: u16, lang: u16) {
        out.extend_from_slice(&data_size.to_le_bytes());
        out.extend_from_slice(&32u32.to_le_bytes());
        for w in [0xFFFFu16, kind, 0xFFFF, name] {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&lang.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    let mut out = Vec::new();
    header(&mut out, 0, 0, 0, 0, 0);
    header(&mut out, data.len() as u32, 16, 1, 0x0030, 0x0409);
    out.extend_from_slice(data);
    pad4(&mut out);

    // .ico: ICONDIR (reserved, type 1, count) then 16-byte entries (w, h, colours, reserved, planes, bpp, size, offset).
    let u16le = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u32le = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    assert!(ico.len() > 6 && u16le(ico, 2) == 1, "assets/HedgehogTFC.ico is not an icon file");
    let count = u16le(ico, 4) as usize;
    let mut group = Vec::new();
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&(count as u16).to_le_bytes());
    for i in 0..count {
        let e = 6 + i * 16;
        let size = u32le(ico, e + 8) as usize;
        let offset = u32le(ico, e + 12) as usize;
        let image = &ico[offset..offset + size];
        header(&mut out, size as u32, 3, (i + 1) as u16, 0x1010, 0x0409);
        out.extend_from_slice(image);
        pad4(&mut out);
        // GRPICONDIRENTRY: the first 12 bytes of the .ico entry, then the icon's resource name instead of an offset.
        group.extend_from_slice(&ico[e..e + 12]);
        group.extend_from_slice(&((i + 1) as u16).to_le_bytes());
    }
    header(&mut out, group.len() as u32, 14, 1, 0x1030, 0x0409);
    out.extend_from_slice(&group);
    pad4(&mut out);
    out
}
