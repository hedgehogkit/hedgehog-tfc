# Hedgehog TFC - Temp File Cleaner: spec

Hedgehog TFC is a clean rebuild, in Rust, of the idea behind **TFC (Temp File Cleaner)** by OldTimer (2009), a
point-and-shoot temp file cleaner long used by volunteer malware-removal helpers. It is written from TFC's documented
behaviour, not from TFC's code. Thanks to OldTimer for the original.

## Principles (from 2009)

1. **Point and shoot.** One main action: Start. No options, no checkboxes, no settings. A forum member following a
   helper's instructions can't choose wrong. The only extra is **Preview**, which shows what Start would remove and
   deletes nothing (owner, 2026-11-16).
2. **Temp files only, and all of them.** Complete within its scope; nothing outside it. No cookies, no history, no
   registry cleaning, no "optimisation".
3. **Every account.** All user profiles and the system/service accounts, not just the person running it.
4. **Finish the job.** Programs are closed first so little is in use. A file still in use is left exactly as it was
   and counted, and the summary says to restart Windows and run the cleaner again (see Behaviour 6). TFC scheduled
   such files for deletion at restart; for a tool that runs as administrator in folders users can write to, that is
   not safe (0.6.0, after the independent review).
5. **Say what it did:** space freed and files left in place, on screen. Nothing is saved or copied anywhere.

## What it cleans

Parity with TFC 3.x, updated for Windows 10/11. Every path is a cache or temp location the owning program recreates.

**Per profile.** Profiles come from the registry's ProfileList, not by listing `C:\Users` (local and domain accounts
`S-1-5-21-…`, Microsoft Entra ID accounts `S-1-12-1-…`; profiles can live elsewhere, and `C:\Users` holds leftovers),
skipping Windows setup's `defaultuser*` shells. In each:
- `AppData\Local\Temp` (a profile's own `TEMP`/`TMP` setting is not read: the user can change it, and the cleaner
  runs as administrator)
- `AppData\Local\Microsoft\Windows\INetCache` (IE / legacy WebView cache)
- `AppData\LocalLow\Sun\Java\Deployment\cache`
- **Chromium browsers**, in every profile folder (`Default`, `Profile N`, `Guest Profile`): `Cache`, `Code Cache`,
  `GPUCache`; and at the `User Data` level `ShaderCache`, `GrShaderCache`. Browsers: Chrome
  (`Google\Chrome\User Data`), Edge (`Microsoft\Edge\User Data`), Brave (`BraveSoftware\Brave-Browser\User Data`),
  Vivaldi (`Vivaldi\User Data`), Opera (`Opera Software\Opera Stable` and `Opera GX Stable`: settings live under
  `AppData\Roaming`, the cache under `AppData\Local`, so check both)
- **Firefox**, every profile under `AppData\Local\Mozilla\Firefox\Profiles\*`: `cache2`, `startupCache`, `thumbnails`

**System:**
- `%SystemRoot%\Temp`, and the machine `TEMP`/`TMP` from the Session Manager `Environment` key if different (TFC 1.0.2),
  only if that folder is named `Temp` or `Tmp`
- Service accounts: `%SystemRoot%\ServiceProfiles\LocalService\AppData\Local\Temp`, `…\NetworkService\…\Temp`,
  `%SystemRoot%\System32\config\systemprofile\AppData\Local\Temp`
- `*.tmp` files (not folders, not recursive) in the system drive root, `%SystemRoot%`, `System32` and `SysWOW64` (TFC 1.0)

## What it never touches

Each item is either user data or something helpers need. The tests check every one.
- Cookies, history, bookmarks, passwords, sessions, saved form data, site storage (`Local Storage`, `IndexedDB`,
  `Service Worker`, `Session Storage`), extensions. (TFC deleted Chrome and Safari bookmarks in 2009–2010 by cleaning
  too broadly; this is why the list above names cache folders exactly.)
- Prefetch (OldTimer, 2009: emptying it only slows Windows down), the Recent folder, thumbnail cache
- Recycle Bin, Downloads, Desktop, Documents, OneDrive and any cloud-sync folder
- **Crash dumps and minidumps** (`%SystemRoot%\Minidump`, `MEMORY.DMP`, `AppData\Local\CrashDumps`): helpers ask for
  these in blue screen topics
- **Outlook's attachment folder** (`INetCache\Content.Outlook`, every profile). People open an attachment, edit it and
  press Save, and their changes exist nowhere else (owner, 2026-11-16). The rest of INetCache is cleaned.
- Restore points, `Windows.old`, event logs, the registry (read only)
- Windows Update and Delivery Optimization caches (owner, 2026-11-15: not temp files; Windows manages them, and Disk
  Cleanup / Storage Sense cover them)
- **Its own folder.** People run tools straight from a zip, and Windows unpacks those into Temp; the cleaner never
  deletes the folder it's running from.
- **Anything reached through a junction, symbolic link or other reparse point.** It never follows one; it removes the
  link itself only if the link sits inside a temp folder. (A cleaner that follows a junction out of Temp can delete
  real files; TFC had a loop-back bug of this kind in 2009.)

## Behaviour

0. **Where it runs:** Windows 10 22H2 and Windows 11 only, and not Windows Server (owner, 2026-11-16; Server to be
   revisited if there is demand). First thing at start, before anything is looked at, it asks Windows itself for the
   real version and edition. Anywhere else it shows a plain message ("This cleaner is for Windows 10 and 11. It
   doesn't run on Windows Server." / "...on this version of Windows.") and changes nothing. If its start-up safety
   settings can't be applied, it stops in the same way.
1. Needs administrator rights (it asks through the normal Windows prompt).
2. One screen: what it does in two lines; "Save your work first: open programs will be closed." in bold, normal
   colour (not red, not capitals); the warning (always visible, directly above the buttons): "This removes all temporary files and browser caches. Provided as is."; and three buttons: **Preview (deletes nothing)**, **Start** and **Exit**.
   That is all the window holds at first: the list of locations, the progress line and the bar appear (and the
   window grows) only when Preview or Start is clicked. An empty list looked like a box waiting to be typed in (VM
   test 2026-11-16). Start is an ordinary-size button, white on green; in Windows' high-contrast mode it uses the
   user's own colours. For the first 5 seconds after the window opens Start is greyed out and counts down
   ("Start (5)" ... "Start (1)"), so the warning is read; then it turns green and waits for the click. Nothing ever
   starts by itself. There is only ever one green button, the next thing to click: Start before the run; when the
   run is finished Start stays grey and Exit turns green, reads "Close" and takes the focus, so Enter closes.
   Preview and Exit are plain buttons.
3. **Preview** lists what Start would remove, per location (files and size), which locations would be skipped and
   why, and a summary: "Preview: nothing has been deleted. Would free 1.2 GB (3,120 files). Files still in use when
   you click Start are left in place." It closes no program and changes nothing: it only lists folders, with the
   same checks and no-links rules as cleaning, and never opens a file. It can be used during Start's countdown and
   again afterwards; Start stays on offer after it, in the same window. Once a clean has started, Preview is no
   longer offered. (Programs aren't closed for a preview, so it can't say which files will still be in use.)
4. **Windows waiting for a restart.** On Start, if Windows is already waiting for a restart to finish an update or an
   install, nothing is cleaned: "Windows is waiting for a restart to finish an update or install. Restart, then run
   the cleaner." An installer may have left files in a temp folder for that restart (owner, 2026-11-16). Start goes
   grey and Exit becomes the green Close. Preview still works and shows the same note. The signs checked: Windows
   servicing's and Windows Update's "restart needed" markers, and file operations queued for the next start.
5. On Start: closes open programs in the user's session, then ends the ones still running (owner, 2026-11-15: keep
   TFC's behaviour; for malware removal a running program, wanted or not, holds its temp files open and they survive
   the cleanup). The closing is done by Windows' Restart Manager, the documented way for maintenance tools to close
   programs: each program is told it is being closed, and those that don't go within its time limit are ended, so
   unsaved work in them can be lost. The cleaner hands it programs with an open window, browsers, and anything
   running from a temp folder. Always left running: anything in another session, anything it can't identify,
   processes Windows itself protects (its own components and anti-malware engines), anything whose exe is in the
   Windows folder, Explorer, and whatever Restart Manager classes as critical or a service. Not promised: that
   every part of every security product is left alone; an ordinary windowed program belonging to one can't be told
   apart from any other program (0.6.0, after the independent review).
6. Cleans each location. A file is deleted through the handle it was opened and checked with. A file in use is
   deleted if Windows allows it; if not it is left exactly as it was (not moved, not re-permissioned, not scheduled
   for anything) and counted, and the summary says to restart Windows and run the cleaner again. While a location is
   being cleaned, it and every folder above it are held so they can't be renamed, moved or swapped for a link; a
   location that can't be held that way, or that has a link anywhere on the way to it, is skipped and the list says
   so. Folders inside are held the same way while they are emptied.
7. When it finishes, shows one short summary on screen, in bold, e.g. "Done. Freed 1.2 GB. 14 files were in use and
   left in place: restart Windows and run the cleaner again to remove them." While it runs, the window lists each
   location as it is cleaned and shows real progress (owner, 2026-11-16: TFC's bar scrolled endlessly). Three
   stages, each with a true number: "Closing programs: 3 of 5"; "Counting files to clean: 12,340" (a quick count
   first); then "Cleaning alice: Temp... 3,120 of 5,003 files" with the bar at files dealt with out of files
   counted, full only when the work is done. The count only lists folders; it changes nothing, and cleaning never
   relies on it.
8. **Nothing is written anywhere**: no report, no log, no "copy results", no settings (owner, 2026-11-15 and
   2026-11-16). There is no restart prompt: nothing is left for a restart to finish.
9. Start is disabled after one run (TFC 1.0.3: a second run without restart caused crashes).
10. Scales correctly at any screen resolution and display scaling (TFC 1.0.2.1 bug).
11. **No command line, no scheduled or silent mode** (owner, 2026-11-16, after a request seen for one): nothing can
    run the cleaner without a person clicking Start, which is a security property; a scheduled run would close
    programs in the middle of someone's work; and Windows' own Storage Sense already does scheduled cleaning.

## Build

- **Rust, compiled to a native exe** (since 0.2.0; owner's decision of 2026-11-15 after the security review: no runtime
  and no configuration file is read before the tool's own code runs). One file of about 370 KB, nothing to install,
  nothing unpacked to Temp at launch. The first preview (0.1.0) was C# on .NET Framework 4.8.
- One dependency: `windows`, Microsoft's own Rust bindings for the Windows API, pinned to an exact version;
  `Cargo.lock` pins everything it brings in. The Rust compiler version is pinned in `rust-toolchain.toml`.
- Built for x64 and ARM64. TFC was 32-bit and couldn't touch 64-bit processes.
- No command line, no settings file, no network calls, no auto-update.
- Windows 10 22H2 and Windows 11 (current releases). No Windows 7/8, no Windows Server: checked at start (Behaviour 0).
- Control Flow Guard, address-space randomisation and no-execute memory are on in the exe, and the build checks the
  finished exe for each. The build server runs Windows Server, so it also builds a copy with one difference (it may
  open its window there; the title says TEST BUILD) for the checks that need a window. That copy is never given to
  anyone, and the build checks that the real exe refuses to run there.
- Signed, so SmartScreen and antivirus don't treat it as an unknown download: SignPath Foundation's free signing for
  open-source projects (publisher shown as "SignPath Foundation"), through GitHub Actions.
- Source in a repo with the changelog; the version is in the title bar.
- Licence: MIT, with a plain-language disclaimer (`LICENSE`).

## Testing

- **Parity trace:** run TFC 3.1.9.0 on a Windows 10 and a Windows 11 test machine under Process Monitor (Microsoft
  Sysinternals) and list every folder it deleted from. Anything TFC cleaned that isn't above gets a decision.
- **Automated tests** on Windows 10 and 11 test machines (or GitHub's Windows runners): build a fake profile with files in
  every cleaned location and every never-touch location, including a junction pointing out of Temp; run; assert the
  first are empty and the second untouched. Run on every change.
- **Real-machine check** with each browser installed and two user accounts, before every release.

