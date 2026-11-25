# Wanted: an independent review of the deletion code

Hedgehog TFC deletes files. It runs **as administrator** and works inside folders that **ordinary users and programs
can write to** (every account's Temp and browser caches). That's the classic setting for a privileged-delete attack:
someone plants a link or swaps a folder so the cleaner deletes something it shouldn't. Before the first public
download, we'd like someone with Windows file-system security experience to try to break it.

**Time:** about 2-4 hours. **Size:** about 1,400 lines of Rust that matter (below). **Thanks:** credit in the README
and release notes, if you'd like it.

## What it must never do
1. Delete, change or move anything outside the folders listed in [SPEC.md](SPEC.md) ("What it cleans").
2. Delete anything on the "What it never touches" list, even inside those folders (Outlook's attachment folder,
   crash dumps, its own folder).
3. Follow a junction, symbolic link or mount point and act on what it points to.
4. Be steered by anything a non-admin user controls (environment variables, per-user registry settings, file and
   folder names, DLLs placed beside the exe).

## Where to look

| File | Lines | What's there |
|---|---|---|
| `src/win/fs.rs` | 558 | Opening folders one name at a time from the drive root (`open_anchored`, `open_child`, `nt_open`), holding them open without delete sharing, `info` / `file_id` / `final_path` checks through the handle, `list`, `delete` |
| `src/win/engine.rs` | 416 | Walking and emptying a target: `open_target`, `clean_dir`, `remove`, `clean_tmp_files`, `delete_file`; depth limit; what's kept |
| `src/targets.rs` | 403 | Which folders are targets: profiles from the registry, browser profiles, `is_safe_contents_target`, `kept_inside`, `is_tmp_name` |
| `src/win/system.rs` | 240 | Where paths come from (registry, Windows folders); environment-variable expansion |

The design rules are written at the top of `engine.rs` and `fs.rs`. Out of scope unless you're curious: the window
(`ui.rs`), the report and closing programs before cleaning (`closer.rs`, which uses Restart Manager).

## Questions we'd most like answered
1. **Races (TOCTOU).** Can a user rename, replace or relink a folder between the check and the delete? Every folder
   on the way is meant to stay open without delete sharing; is there a gap (for example a parent opened with weaker
   sharing, or the moment a target is first reached)?
2. **Links of every kind.** Junctions, directory and file symbolic links, mount points, hard links to protected
   files, object-manager links (`\RPC Control` tricks), and `\\?\` / 8.3 short names. Is any one opened or followed
   rather than removed itself?
3. **Oplocks.** Can an opportunistic lock pause the cleaner at a chosen moment and widen a race?
4. **Names.** Alternate data streams (`file:stream`), trailing dots and spaces, reserved names (`CON`, `NUL`), very
   long paths. Is `is_plain_name` enough?
5. **Target selection.** Can a non-admin user make `targets.rs` produce a target outside the intended folders (a
   crafted profile path, a redirected Temp, a browser profile folder that is a link)?
6. **Failure handling.** When something fails half-way, does it stop safely rather than carry on unprotected?

## How to build and test
- Windows 10/11, Rust (toolchain pinned in `rust-toolchain.toml`): `cargo test` runs the tests, including attacks on
  a running clean (renaming a folder mid-clean, swapping it for a junction) in `tests/cleaning.rs`.
- Please test in a **virtual machine** you can reset, not on a PC you care about. Run the exe from a normal account's
  folder, elevated; click **Preview** first (it deletes nothing).
- [TESTING.md](TESTING.md) has the manual checks.

## Reporting
- A way to make it delete the wrong thing: **privately**, through "Report a vulnerability" on the Security tab
  ([SECURITY.md](SECURITY.md)), please.
- Anything else (questions, "this looks fragile", "I found nothing"): open an issue, or ask at
  https://www.geekstogo.com/hedgehog/.
- "I tried these attacks and found nothing" is a useful result too; tell us what you tried.
