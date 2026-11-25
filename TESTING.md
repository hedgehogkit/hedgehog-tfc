# Test plan: a Windows 11 test machine

A run-through as a forum member would use the tool, plus a parity check against TFC 3.1.9.0. Takes about an hour.
Record results in the table at the end. Use a VM snapshot so each round starts from the same state.

## 1. Set up the VM (once), then snapshot it as "baseline"

- Windows 11, fully updated. Note the version (Settings → System → About).
- Two local accounts: `alice` (administrator) and `bob` (standard user). Sign in to each once so their profiles exist.
- In **each** account install and open once: Chrome, Edge (built in), Firefox, Brave. In Chrome and Firefox: sign in to a
  test site so there's a cookie, add a bookmark, save a test password, browse a few image-heavy sites (fills the caches).
- In alice: create `Documents\keep-me.txt`, `Desktop\keep-me.txt`, `Downloads\keep-me.txt`.
- Install Sysinternals Process Monitor (from Microsoft Learn: learn.microsoft.com/sysinternals/downloads/procmon).
- Copy in: the preview `tfc2.exe` (GitHub Actions artifact `tfc2-unsigned-preview`: the one under
  `target/release`; the `aarch64` one is for ARM64 PCs) and `187-TFC.exe` (TFC 3.1.9.0 from our download area).
- Take the snapshot.

## 2. Normal run (as alice)

1. Open Notepad with unsaved text, Chrome with three tabs, Firefox with one tab, File Explorer with a folder open.
2. Note free space on C: (File Explorer → This PC).
3. Run `tfc2.exe` from Downloads. Expect the administrator prompt. Note the publisher it shows (unsigned for now:
   "Unknown publisher").
4. The window opens small: the explanation, the two warnings, and three buttons: Preview (deletes nothing), Start
   and Exit, and nothing else (no empty list, no progress bar). "Save your work first" is bold, not red, not in
   capitals. Start is greyed out and counts down, "Start (5)" to "Start (1)", then turns green and reads
   "Start"; it is the ordinary button size. During the countdown, clicking Start or pressing Enter does nothing,
   and nothing starts by itself however long you wait afterwards. Read the window: does the text make sense to a
   non-technical member? Check the warning is there, directly above
   Start, and reads: "This removes all temporary files and browser caches. Provided as is." Click **Start**. The window grows to show the list
   and the progress bar, and stays fully on screen.
5. Expect: Notepad asks to save (choose Don't Save or Cancel and see what happens next), browsers close, File Explorer
   stays open, the desktop stays.
6. Wait for it to finish. Expect, in order: "Closing programs: N of M" with N rising as programs go (compare with
   what you had open); "Counting files to clean: N" for a moment; then "Cleaning (location)... X of Y files" with
   the bar filling steadily, not in jumps, and full only at the end. Each location is listed as it is cleaned.
   Then one summary line in bold, such as "Done. Freed
   1.2 GB. 14 files were in use and left in place: restart Windows and run the cleaner again to remove them." Note
   the exact text. Check that **no** file was created on the desktop or anywhere else (it saves no report).
7. When it has finished: Start is still grey, Preview is grey, and Exit has turned green, reads "Close" and has the
   focus (pressing Enter closes the window). Never two green buttons at once. It never offers a restart (0.6.0).
8. Restart the VM yourself.

## 3. After the restart: check what's gone and what stayed

Gone (empty or nearly empty):
- `C:\Users\alice\AppData\Local\Temp` and `C:\Users\bob\AppData\Local\Temp`
- Each browser's cache folders, for both accounts (Chrome/Edge/Brave: `User Data\Default\Cache`, `Code Cache`, `GPUCache`;
  Firefox: `AppData\Local\Mozilla\Firefox\Profiles\*\cache2`)
- `C:\Windows\Temp`

Stayed (open each browser in each account):
- Still signed in to the test site (cookie kept), bookmark there, saved password there, history there
- `keep-me.txt` files in Documents, Desktop, Downloads
- Recycle Bin contents, `C:\Windows\Minidump` (if present), `C:\Windows\Prefetch`

Compare free space with step 2.

## 4. Edge cases

Restore the snapshot between rounds where noted.

| # | What | Expect |
|---|---|---|
| a | Run as **bob** (standard user) | Windows asks for an administrator password; with it, the run cleans both accounts |
| b | Display scaling 150% and 200% (Settings → Display) | Window and text fit, nothing cut off (TFC 1.0.2.1 had this bug) |
| c | Run it twice without restarting | Start is greyed out after the first run; re-opening the tool works |
| d | Open the zip version straight from Explorer (zip the exe first) | Runs, cleans, and doesn't delete itself mid-run |
| e | Very full Temp (copy a few GB of files into alice's Temp first) | Finishes, the freed total in the summary matches roughly |
| f | Turn the VM's network off | Works the same (it makes no network calls) |
| g | Windows Security (Defender) on, default settings | No detection; note any SmartScreen warning text |
| h | Run it from Downloads under Process Monitor (started from **another signed-in session**: the cleaner closes Process Monitor in its own), filter Path begins with the Downloads folder. Click Start and let it finish | It should look for nothing there: no `.dll`, no `.config` (issue #1, item 4). List anything it does |
| i | Start a program from a temp folder (copy `notepad.exe` into alice's Temp and run it), then run the cleaner | The program is closed and its file removed; or, if it couldn't be closed, "1 file was in use and left in place..." |
| j | Leave a file in alice's Temp open in a program the cleaner doesn't close (a service, or another signed-in account) | Summary says "1 file was in use and left in place: restart Windows and run the cleaner again to remove it."; no restart offer for it |
| k | A program running from Temp in another session (round 4's set-up: a copy of `ping.exe` run by a SYSTEM task), then run the cleaner | Its file is left exactly where it was and counted; no restart offer; nothing named `TempCleaner-Hold-` appears in `C:\Windows`; after you restart and run again, it's gone |
| l | **Preview, then Start.** Click Preview before the countdown ends, read the list, then click Start | Preview: list headed "Preview: nothing has been deleted", per-location files and sizes, summary "Would free ...". Nothing closed, nothing deleted (check a junk file is still there). Start still counts down and turns green. After Start, what was freed roughly matches what Preview said (less whatever was in use) |
| m | **Windows waiting for a restart.** Install a Windows update that asks for a restart (or check after Patch Tuesday), don't restart, click Start | "Windows is waiting for a restart to finish an update or install. Restart, then run the cleaner."; nothing cleaned; Start grey, Close green; Preview still works and shows the same line. After the restart, Start cleans. **Also note how often this appears on an ordinary day with no update pending** (SPEC decision 19) |
| n | **Outlook's attachment folder.** Create `C:\Users\alice\AppData\Local\Microsoft\Windows\INetCache\Content.Outlook\TEST\edited.docx`, run the cleaner | The file is still there; the list says "kept Outlook's attachment folder" for that location; the rest of INetCache is cleaned |
| o | **Windows Server** (only if a Server VM is handy) and, if one exists, an older Windows 10 | A message that it doesn't run there; no window; nothing changed |

## 5. Parity with TFC 3.1.9.0

1. Restore the snapshot. Repeat the browsing from step 1 so caches are full.
2. Start Process Monitor, filter: Process Name is `187-TFC.exe`, Operation is `SetDispositionInformationFile` or
   `SetDispositionInformationEx` (deletes), Result is SUCCESS. Run TFC, let it finish (don't restart yet).
3. File → Save, CSV, "Events displayed using current filter". Name it `tfc-parity.csv`.
4. Restore the snapshot, browse again, repeat with Process Name `tfc2.exe`. Save `tempcleaner-parity.csv`.
5. Send both CSVs to Claude: it lists every folder TFC deleted from that ours didn't (and the reverse), and each
   difference gets a decision in SPEC.md.

