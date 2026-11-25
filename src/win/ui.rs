//! One window: Start, and Exit. Point and shoot (SPEC.md principle 1). The only extra is Preview, which shows what
//! Start would remove and changes nothing. No command line, no settings.

use core::ffi::c_void;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawFocusRect, DrawTextW, FillRect, GetMonitorInfoW,
    GetSysColor, GetSysColorBrush, InflateRect, InvalidateRect, MonitorFromWindow, RoundRect, SelectObject, SetBkColor,
    SetBkMode, SetTextColor, UpdateWindow, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, COLOR_GRAYTEXT,
    COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, DEFAULT_CHARSET, DT_CENTER, DT_SINGLELINE, DT_VCENTER, HDC,
    HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, DRAWITEMSTRUCT, ICC_PROGRESS_CLASS, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
    ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, PBM_SETPOS, PBM_SETRANGE32, PROGRESS_CLASSW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, GetWindowRect,
    GetWindowTextLengthW,
    IsDialogMessageW, KillTimer, LoadCursorW, LoadIconW, MessageBoxW, MoveWindow, PostMessageW, PostQuitMessage,
    RegisterClassExW, SendMessageW, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW,
    TranslateMessage, CW_USEDEFAULT, HMENU, IDC_ARROW, IDI_APPLICATION, MB_ICONERROR, MB_ICONINFORMATION, MB_OK,
    MINMAXINFO, MSG, SPI_GETHIGHCONTRAST, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWNORMAL,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND,
    WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED, WM_DRAWITEM, WM_GETMINMAXINFO, WM_SETFONT, WM_SIZE, WM_TIMER,
    WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_EX_CLIENTEDGE, WS_HSCROLL, WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};

use super::engine::{Engine, Progress};
use super::fs::{wide, HandleDisk};
use super::{closer, system};
use crate::report::{self, PRODUCT};
use crate::supported::{self, Unsupported};
use crate::targets::{self, TargetKind};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const ID_START: usize = 1; // IDOK: Enter
const ID_EXIT: usize = 2; // IDCANCEL: Esc
const ID_PREVIEW: usize = 3;
const MSG_PROGRESS: u32 = WM_APP + 1;
const MSG_DONE: u32 = WM_APP + 2;

const EM_SETSEL: u32 = 0x00B1;
const EM_REPLACESEL: u32 = 0x00C2;
const SS_NOPREFIX: u32 = 0x80;
const ES_MULTILINE: u32 = 0x4;
const ES_AUTOVSCROLL: u32 = 0x40;
const ES_AUTOHSCROLL: u32 = 0x80;
const ES_READONLY: u32 = 0x800;
const BS_OWNERDRAW: u32 = 0xB;
const BM_SETSTYLE: u32 = 0xF4;
const TICK: usize = 1; // the timer that refreshes the progress while a run is on
const COUNTDOWN: usize = 2; // the one-second timer before Start can be clicked
/// Start can't be clicked for this many seconds after the window opens, so the warning above it gets read
/// (owner, 2026-11-16). After that it waits for the click: nothing ever starts by itself.
const WAIT_SECONDS: u32 = 5;
const BAR_RANGE: u64 = 1000;
/// Height of the inside of the window before Start is clicked (explanation, warnings, buttons), and the whole
/// window's size after. At 96 dpi; scaled for the display.
const COMPACT_HEIGHT: i32 = 176;
const FULL_SIZE: (i32, i32) = (720, 560);

// Start: white on green, so it is the one thing in the window that asks to be clicked (owner, 2026-11-16).
const GREEN: u32 = rgb(0x1E, 0x7E, 0x34);
const GREEN_PRESSED: u32 = rgb(0x15, 0x5D, 0x27);
const WHITE: u32 = rgb(0xFF, 0xFF, 0xFF);
const OFF_FILL: u32 = rgb(0xCC, 0xCC, 0xCC);
const OFF_TEXT: u32 = rgb(0x6E, 0x6E, 0x6E);

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

/// Beta (owner, 2026-11-25): the title says beta, and Start is offered only after a Preview has finished, so every
/// first run shows what would be removed. After a successful trial both go: set BETA to false.
const BETA: bool = true;
const PREVIEW_REQUIRED: bool = BETA;

const INTRO: &str = "Empties the temporary files and browser caches of every account on this PC. It never touches \
                     your documents, passwords, cookies, bookmarks or history.";
const WARNING: &str = "Save your work first: open programs will be closed.";
const PREVIEW_LABEL: &str = "Preview (deletes nothing)";
const PREVIEW_HEADING: &str = "Preview: nothing has been deleted";
const PENDING_RESTART: &str = "Windows is waiting for a restart to finish an update or install. Restart, then run the cleaner.";
const RISK: &str = if PREVIEW_REQUIRED {
    "Beta: click Preview first to see what would be removed; Start is offered after that. Provided as is."
} else {
    "This removes all temporary files and browser caches. Provided as is."
};

/// Window handles and fonts, as plain numbers so the whole thing is `Copy` and can live in a `Cell`.
#[derive(Clone, Copy, Default)]
struct Ui {
    main: isize,
    intro: isize,
    warn: isize,
    risk: isize,
    status: isize,
    progress: isize,
    output: isize,
    start: isize,
    exit: isize,
    preview: isize,
    font: isize,
    bold: isize,
    mono: isize,
    /// Seconds left before Start can be clicked.
    wait: u32,
    /// A clean or a preview is in progress.
    running: bool,
    /// Start is no longer on offer: a clean has started, or was refused because Windows is waiting for a restart.
    ran: bool,
    /// The run in progress is a preview.
    previewing: bool,
    /// A clean has finished: its summary is shown in bold.
    done: bool,
    /// A preview has finished (Start is offered only after one while PREVIEW_REQUIRED).
    previewed: bool,
}

thread_local! {
    static UI: Cell<Ui> = const { Cell::new(Ui {
        main: 0, intro: 0, warn: 0, risk: 0, status: 0, progress: 0, output: 0, start: 0, exit: 0, preview: 0, font: 0,
        bold: 0, mono: 0, wait: 0, running: false, ran: false, previewing: false, done: false, previewed: false,
    }) };
    static RUN: RefCell<Run> = const { RefCell::new(Run { phase: None, progress: None, shown: String::new() }) };
}

/// Where the run has got to, for the progress bar and the line above it.
struct Run {
    phase: Option<Phase>,
    /// Files found and files dealt with, counted by the engine as it works.
    progress: Option<Arc<Progress>>,
    /// The status text on screen now, so it is only redrawn when it changes.
    shown: String,
}

/// The stages of a run, in order.
enum Phase {
    /// A preview: listing what would be removed.
    Previewing,
    Closing,
    Counting,
    /// With what is being cleaned now ("alice: Temp").
    Cleaning(String),
}

/// What the worker thread reports while it works.
enum Update {
    /// A line for the list in the window.
    Line(String),
    /// A new stage has started.
    Phase(Phase),
}

/// 3120 as "3,120".
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Shows the current stage with its real numbers, and moves the bar: programs closed out of those being closed,
/// files found while counting, then files dealt with out of the files found.
fn refresh_status() {
    let u = ui();
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let (total, handled) = match &r.progress {
            Some(p) => (p.total.load(Ordering::Relaxed), p.handled.load(Ordering::Relaxed)),
            None => (0, 0),
        };
        let total = total.max(handled); // files that turned up after the count
        let (text, bar) = match &r.phase {
            None => return,
            Some(Phase::Previewing) => (format!("Looking at what would be cleaned: {} files", grouped(total)), 0),
            Some(Phase::Closing) => match closer::closing_progress() {
                Some((closed, of)) => (format!("Closing programs: {closed} of {of}"), 0),
                None => ("Closing programs...".to_string(), 0),
            },
            Some(Phase::Counting) => (format!("Counting files to clean: {}", grouped(total)), 0),
            Some(Phase::Cleaning(what)) => (
                format!("Cleaning {what}...\r\n{} of {} files", grouped(handled), grouped(total)),
                (handled * BAR_RANGE).checked_div(total).unwrap_or(0),
            ),
        };
        set_bar(bar);
        if text != r.shown {
            set_text(u.status, &text);
            r.shown = text;
        }
    });
}

fn set_bar(position: u64) {
    // SAFETY: plain message to our own progress bar.
    unsafe {
        SendMessageW(hw(ui().progress), PBM_SETPOS, Some(WPARAM(position.min(BAR_RANGE) as usize)), Some(LPARAM(0)));
    }
}

/// "Start (3)" while the wait runs, then "Start".
fn start_label() -> String {
    match ui().wait {
        0 => "Start".to_string(),
        n => format!("Start ({n})"),
    }
}

/// The wait has just been set up, or one more second of it has passed: updates the button, and lets it be clicked
/// at zero.
fn show_wait() {
    let u = ui();
    set_text(u.start, &start_label()); // drawn by `draw_green`; the text is also what screen readers announce
    // SAFETY: our own window and controls.
    unsafe {
        if u.wait == 0 {
            let _ = KillTimer(Some(hw(u.main)), COUNTDOWN);
            // If a preview is running or Start is no longer on offer, the button stays grey. In the beta it also stays
            // grey until a preview has finished, and the focus goes to Preview instead.
            if !u.running && !u.ran {
                if u.previewed || !PREVIEW_REQUIRED {
                    let _ = EnableWindow(hw(u.start), true);
                    let _ = SetFocus(Some(hw(u.start)));
                } else {
                    let _ = SetFocus(Some(hw(u.preview)));
                }
            }
        }
        let _ = InvalidateRect(Some(hw(u.start)), None, true);
    }
}

/// Resizes the window, keeping it on screen: to the full size, or with its inside `client_height` tall.
fn resize(main: HWND, client_height: Option<i32>) {
    // SAFETY: our own window; rectangles are writable locals.
    unsafe {
        let dpi = GetDpiForWindow(main).max(96) as i32;
        let s = |v: i32| v * dpi / 96;
        let (mut win, mut client) = (RECT::default(), RECT::default());
        if GetWindowRect(main, &mut win).is_err() || GetClientRect(main, &mut client).is_err() {
            return;
        }
        let frame = (win.bottom - win.top) - (client.bottom - client.top);
        let width = s(FULL_SIZE.0).max(win.right - win.left);
        let height = match client_height {
            Some(h) => s(h) + frame,
            None => s(FULL_SIZE.1).max(win.bottom - win.top),
        };
        let (mut x, mut y) = (win.left, win.top);
        let mut mi = MONITORINFO { cbSize: core::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            // Growing must not push the buttons off the bottom or side of the screen.
            x = x.min(mi.rcWork.right - width).max(mi.rcWork.left);
            y = y.min(mi.rcWork.bottom - height).max(mi.rcWork.top);
        }
        let _ = SetWindowPos(main, None, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// True when Windows' high-contrast mode is on: then the Start button uses the user's own colours.
fn high_contrast() -> bool {
    let mut hc = HIGHCONTRASTW { cbSize: core::mem::size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    // SAFETY: `hc` is a writable local with its size set as documented.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some(&mut hc as *mut HIGHCONTRASTW as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && hc.dwFlags.0 & HCF_HIGHCONTRASTON.0 != 0
}

/// Draws the green button: the size of an ordinary button, but green with bold white text; grey while it can't be
/// used. There is only ever one green button, the next thing to click: Start before the run (grey during the wait
/// and from then on), Close once the run is finished (owner, 2026-11-16).
fn draw_green(d: &DRAWITEMSTRUCT, label: &str) {
    let u = ui();
    let has = |flag: u32| d.itemState.0 & flag != 0;
    let (disabled, pressed) = (has(ODS_DISABLED.0), has(ODS_SELECTED.0));
    // SAFETY: the drawing context and rectangle come from Windows for this message; every object created here is
    // deselected and deleted before returning.
    unsafe {
        let hc = high_contrast();
        let (fill, text) = match (hc, disabled) {
            (true, true) => (GetSysColor(COLOR_BTNFACE), GetSysColor(COLOR_GRAYTEXT)),
            (true, false) => (GetSysColor(COLOR_HIGHLIGHT), GetSysColor(COLOR_HIGHLIGHTTEXT)),
            (false, true) => (OFF_FILL, OFF_TEXT),
            (false, false) => (if pressed { GREEN_PRESSED } else { GREEN }, WHITE),
        };
        let mut rc = d.rcItem;
        let dpi = GetDpiForWindow(d.hwndItem).max(96) as i32;
        let s = |v: i32| v * dpi / 96;
        FillRect(d.hDC, &rc, GetSysColorBrush(COLOR_BTNFACE));
        let brush = CreateSolidBrush(COLORREF(fill));
        let pen = CreatePen(PS_SOLID, 1, COLORREF(if hc { text } else { fill }));
        let old_brush = SelectObject(d.hDC, HGDIOBJ(brush.0));
        let old_pen = SelectObject(d.hDC, HGDIOBJ(pen.0));
        let _ = RoundRect(d.hDC, rc.left, rc.top, rc.right, rc.bottom, s(8), s(8));
        SelectObject(d.hDC, old_brush);
        SelectObject(d.hDC, old_pen);
        let _ = DeleteObject(HGDIOBJ(brush.0));
        let _ = DeleteObject(HGDIOBJ(pen.0));

        SetBkMode(d.hDC, TRANSPARENT);
        SetTextColor(d.hDC, COLORREF(text));
        let old_font = SelectObject(d.hDC, HGDIOBJ(u.bold as *mut c_void));
        let mut label: Vec<u16> = label.encode_utf16().collect();
        DrawTextW(d.hDC, &mut label, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(d.hDC, old_font);

        if has(ODS_FOCUS.0) && !has(ODS_NOFOCUSRECT.0) {
            let _ = InflateRect(&mut rc, -s(4), -s(4));
            let _ = DrawFocusRect(d.hDC, &rc);
        }
    }
}

fn ui() -> Ui {
    UI.with(|c| c.get())
}

fn hw(v: isize) -> HWND {
    HWND(v as *mut c_void)
}

/// What the worker thread hands back.
enum Outcome {
    Done { summary: String },
    Previewed { summary: String },
    Stopped(String),
}

fn title() -> String {
    if cfg!(feature = "test-on-server") {
        format!("{PRODUCT} v{VERSION}{} [TEST BUILD]", if BETA { " beta" } else { "" })
    } else {
        format!("{PRODUCT} v{VERSION}{}", if BETA { " beta" } else { "" })
    }
}

fn set_text(h: isize, text: &str) {
    let wtext = wide(text);
    // SAFETY: `wtext` is NUL-terminated and outlives the call.
    unsafe {
        let _ = SetWindowTextW(hw(h), PCWSTR(wtext.as_ptr()));
    }
}

fn append_line(h: isize, line: &str) {
    let wtext = wide(&format!("{line}\r\n"));
    // SAFETY: plain messages to our own edit control; the string outlives the call.
    unsafe {
        let len = GetWindowTextLengthW(hw(h)).max(0) as usize;
        SendMessageW(hw(h), EM_SETSEL, Some(WPARAM(len)), Some(LPARAM(len as isize)));
        SendMessageW(hw(h), EM_REPLACESEL, Some(WPARAM(0)), Some(LPARAM(wtext.as_ptr() as isize)));
    }
}

fn message(text: &str, style: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE) {
    let (t, c) = (wide(text), wide(&title()));
    let owner = ui().main;
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe {
        let _ = MessageBoxW((owner != 0).then_some(hw(owner)), PCWSTR(t.as_ptr()), PCWSTR(c.as_ptr()), style);
    }
}

fn make_font(dpi: u32, points: i32, weight: i32, face: PCWSTR) -> isize {
    let height = -(points * dpi as i32 / 72);
    // SAFETY: `face` is a NUL-terminated literal.
    let f = unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            face,
        )
    };
    f.0 as isize
}

/// (Re)creates the fonts for the window's current scaling and hands them to the controls.
fn apply_fonts(dpi: u32) {
    let mut u = ui();
    let old = [u.font, u.bold, u.mono];
    u.font = make_font(dpi, 9, 400, w!("Segoe UI"));
    u.bold = make_font(dpi, 9, 700, w!("Segoe UI"));
    u.mono = make_font(dpi, 9, 400, w!("Consolas"));
    UI.with(|c| c.set(u));
    let status = if u.done { u.bold } else { u.font }; // a finished clean's summary is in bold
    for (ctl, font) in [
        (u.intro, u.font),
        (u.warn, u.bold),
        (u.risk, u.bold),
        (u.status, status),
        (u.output, u.mono),
        (u.start, u.bold),
        (u.exit, u.font),
        (u.preview, u.font),
    ] {
        // SAFETY: plain message to our own control.
        unsafe {
            SendMessageW(hw(ctl), WM_SETFONT, Some(WPARAM(font as usize)), Some(LPARAM(1)));
        }
    }
    for f in old {
        if f != 0 {
            // SAFETY: a font we created, no longer selected anywhere.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(f as *mut c_void));
            }
        }
    }
}

/// Places the controls for the window's current size and scaling.
fn layout() {
    let u = ui();
    if u.main == 0 || u.exit == 0 {
        return;
    }
    let mut rc = RECT::default();
    // SAFETY: our own window; `rc` is a writable local.
    let dpi = unsafe {
        let _ = GetClientRect(hw(u.main), &mut rc);
        GetDpiForWindow(hw(u.main)).max(96) as i32
    };
    let s = |v: i32| v * dpi / 96;
    let (m, width, height) = (s(12), rc.right - rc.left, rc.bottom - rc.top);
    let inner = (width - 2 * m).max(s(100));
    let (button_w, button_h) = (s(96), s(28));
    let place = |h: isize, x: i32, y: i32, cx: i32, cy: i32| {
        // SAFETY: our own child window.
        unsafe {
            let _ = MoveWindow(hw(h), x, y, cx, cy, true);
        }
    };
    let mut y = m;
    place(u.intro, m, y, inner, s(36));
    y += s(36) + s(6);
    place(u.warn, m, y, inner, s(20));
    y += s(20) + s(6);
    let buttons_y = height - m - button_h;
    // The warning sits directly above Start, always visible.
    let risk_h = s(36);
    let risk_y = buttons_y - s(8) - risk_h;
    place(u.risk, m, risk_y, inner, risk_h);
    place(u.exit, width - m - button_w, buttons_y, button_w, button_h);
    place(u.start, width - m - 2 * button_w - s(8), buttons_y, button_w, button_h);
    let preview_w = s(176);
    place(u.preview, width - m - 2 * button_w - 2 * s(8) - preview_w, buttons_y, preview_w, button_h);
    // The progress line, the bar and the list are hidden until Start has been clicked.
    place(u.status, m, y, inner, s(36));
    y += s(36) + s(4);
    place(u.progress, m, y, inner, s(14));
    y += s(14) + s(8);
    place(u.output, m, y, inner, (risk_y - s(8) - y).max(s(40)));
}

fn child(parent: HWND, inst: HINSTANCE, class: PCWSTR, text: &str, style: u32, ex: WINDOW_EX_STYLE, id: usize) -> isize {
    let wtext = wide(text);
    // SAFETY: strings are NUL-terminated and outlive the call; the parent is our own window.
    let h = unsafe {
        CreateWindowExW(
            ex,
            class,
            PCWSTR(wtext.as_ptr()),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style),
            0,
            0,
            0,
            0,
            Some(parent),
            (id != 0).then_some(HMENU(id as *mut c_void)),
            Some(inst),
            None,
        )
    };
    h.map(|h| h.0 as isize).unwrap_or(0)
}

/// Runs the app. Returns when the window is closed.
pub fn run() {
    // First, before any other library is loaded: Windows libraries come from System32 only. If that can't be set
    // the cleaner stops here.
    if !system::harden_process() {
        message("The cleaner could not start safely on this PC, so it has stopped. Nothing was changed.", MB_OK | MB_ICONERROR);
        return;
    }
    // Then: is this a system the cleaner is for? Windows 10 22H2 and Windows 11 only, never Windows Server. Nothing
    // has been looked at or changed before this point.
    match supported::check(system::os_version()) {
        Ok(()) => {}
        // The build server runs Windows Server; a build made only for it may open its window there (Cargo.toml).
        Err(Unsupported::Server) if cfg!(feature = "test-on-server") => {}
        Err(why) => {
            message(supported::message(why), MB_OK | MB_ICONINFORMATION);
            return;
        }
    }
    std::panic::set_hook(Box::new(|_| {
        message("The cleaner stopped unexpectedly. Nothing more was changed.", MB_OK | MB_ICONERROR);
    }));

    // SAFETY: standard window set-up; every pointer refers to a live local or a literal.
    unsafe {
        let Ok(module) = GetModuleHandleW(PCWSTR::null()) else { return };
        let inst = HINSTANCE(module.0);
        let icc = INITCOMMONCONTROLSEX { dwSize: core::mem::size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_STANDARD_CLASSES | ICC_PROGRESS_CLASS };
        let _ = InitCommonControlsEx(&icc);

        let class = w!("HedgehogTFC");
        let wc = WNDCLASSEXW {
            cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: inst,
            // The hedgehog icon embedded by build.rs (icon group 1); Windows' generic icon if it's somehow missing.
            hIcon: LoadIconW(Some(inst), PCWSTR(1 as *const u16))
                .or_else(|_| LoadIconW(None, IDI_APPLICATION))
                .unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return;
        }
        let wtitle = wide(&title());
        let Ok(main) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR(wtitle.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            720,
            520,
            None,
            None,
            Some(inst),
            None,
        ) else {
            return;
        };

        let tab = WS_TABSTOP.0;
        let mut u = Ui { main: main.0 as isize, ..Default::default() };
        u.intro = child(main, inst, w!("STATIC"), INTRO, SS_NOPREFIX, WINDOW_EX_STYLE(0), 0);
        u.warn = child(main, inst, w!("STATIC"), WARNING, SS_NOPREFIX, WINDOW_EX_STYLE(0), 0);
        u.risk = child(main, inst, w!("STATIC"), RISK, SS_NOPREFIX, WINDOW_EX_STYLE(0), 0);
        u.status = child(main, inst, w!("STATIC"), "", SS_NOPREFIX, WINDOW_EX_STYLE(0), 0);
        u.progress = child(main, inst, PROGRESS_CLASSW, "", 0, WINDOW_EX_STYLE(0), 0);
        u.output = child(
            main,
            inst,
            w!("EDIT"),
            "",
            WS_VSCROLL.0 | WS_HSCROLL.0 | tab | ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | ES_AUTOHSCROLL,
            WS_EX_CLIENTEDGE,
            0,
        );
        u.start = child(main, inst, w!("BUTTON"), "Start", tab | BS_OWNERDRAW, WINDOW_EX_STYLE(0), ID_START);
        u.exit = child(main, inst, w!("BUTTON"), "Exit", tab, WINDOW_EX_STYLE(0), ID_EXIT);
        u.preview = child(main, inst, w!("BUTTON"), PREVIEW_LABEL, tab, WINDOW_EX_STYLE(0), ID_PREVIEW);
        u.wait = WAIT_SECONDS;
        UI.with(|c| c.set(u));

        // Before Start is clicked the window holds only the explanation, the warnings and the buttons. An empty
        // list looked like a box waiting to be typed in (VM test 2026-11-16), so the list, the progress line and
        // the bar stay hidden until there is something to put in them.
        for hidden in [u.status, u.progress, u.output] {
            let _ = ShowWindow(hw(hidden), SW_HIDE);
        }
        SendMessageW(hw(u.progress), PBM_SETRANGE32, Some(WPARAM(0)), Some(LPARAM(BAR_RANGE as isize)));
        let _ = EnableWindow(hw(u.start), false);
        apply_fonts(GetDpiForWindow(main).max(96));
        resize(main, Some(COMPACT_HEIGHT));
        layout();
        show_wait();
        SetTimer(Some(main), COUNTDOWN, 1000, None);
        let _ = ShowWindow(main, SW_SHOWNORMAL);
        let _ = UpdateWindow(main);
        let _ = SetFocus(Some(main));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if !IsDialogMessageW(main, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let u = ui();
    match msg {
        WM_SIZE => {
            layout();
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            // SAFETY: for this message `lparam` points at a MINMAXINFO owned by Windows.
            unsafe {
                let dpi = if u.main != 0 { GetDpiForWindow(hwnd).max(96) as i32 } else { 96 };
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                info.ptMinTrackSize.x = 560 * dpi / 96;
                // Before Start: room for the text and buttons. After: room for the list as well.
                info.ptMinTrackSize.y = (if u.ran { 500 } else { COMPACT_HEIGHT + 40 }) * dpi / 96;
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // SAFETY: for this message `lparam` points at the suggested window rectangle.
            unsafe {
                let rc = &*(lparam.0 as *const RECT);
                apply_fonts(((wparam.0 >> 16) & 0xFFFF) as u32);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    rc.left,
                    rc.top,
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            layout();
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC if lparam.0 == u.output && u.output != 0 => {
            // The read-only report box: white like a document, not grey like a disabled field.
            // SAFETY: for this message `wparam` is the control's drawing context.
            unsafe {
                SetBkColor(HDC(wparam.0 as *mut c_void), COLORREF(GetSysColor(COLOR_WINDOW)));
                LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize)
            }
        }
        WM_DRAWITEM if wparam.0 == ID_START => {
            // SAFETY: for this message `lparam` points at a DRAWITEMSTRUCT owned by Windows.
            draw_green(unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) }, &start_label());
            LRESULT(1)
        }
        WM_DRAWITEM if wparam.0 == ID_EXIT => {
            // Only once the run is finished, when Exit has become the green Close button.
            // SAFETY: for this message `lparam` points at a DRAWITEMSTRUCT owned by Windows.
            draw_green(unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) }, "Close");
            LRESULT(1)
        }
        WM_TIMER if wparam.0 == COUNTDOWN => {
            let mut u = u;
            u.wait = u.wait.saturating_sub(1);
            UI.with(|c| c.set(u));
            show_wait();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TICK => {
            refresh_status();
            LRESULT(0)
        }
        WM_COMMAND => {
            match wparam.0 & 0xFFFF {
                // Enter reaches here too, so the wait is checked here and not only by greying the button.
                ID_START if u.wait == 0 && !u.running && !u.ran => start_run(),
                ID_PREVIEW if !u.running && !u.done => start_preview(),
                // After the run Start is grey and can't be clicked, so this is Enter: it closes, like the green
                // Close button that has the focus.
                ID_START | ID_EXIT if !u.running && (u.ran || wparam.0 & 0xFFFF == ID_EXIT) => {
                    // SAFETY: our own window.
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if !u.running {
                // SAFETY: our own window.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: no arguments of note.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        MSG_PROGRESS => {
            // SAFETY: the worker thread sent a Box<Update> made by `post`; it is taken back exactly once.
            let update = unsafe { Box::from_raw(lparam.0 as *mut Update) };
            match *update {
                Update::Line(line) => append_line(u.output, &line),
                Update::Phase(phase) => {
                    RUN.with(|r| r.borrow_mut().phase = Some(phase));
                    refresh_status();
                }
            }
            LRESULT(0)
        }
        MSG_DONE => {
            // SAFETY: the worker thread sent a Box<Outcome> made by `post`; it is taken back exactly once.
            let outcome = unsafe { Box::from_raw(lparam.0 as *mut Outcome) };
            finish(*outcome);
            LRESULT(0)
        }
        // SAFETY: passing the message on unchanged.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Sends a boxed value to the window from the worker thread. If the window is gone, the value is freed here.
fn post<T>(main: isize, msg: u32, value: T) {
    let raw = Box::into_raw(Box::new(value));
    // SAFETY: on success the window procedure takes ownership of `raw`; on failure it is reclaimed here.
    unsafe {
        if PostMessageW(Some(hw(main)), msg, WPARAM(0), LPARAM(raw as isize)).is_err() {
            drop(Box::from_raw(raw));
        }
    }
}

/// Start is no longer on offer: it goes grey for good, and Exit becomes the one green button, "Close", with the focus.
fn offer_close() {
    let mut u = ui();
    u.ran = true;
    UI.with(|c| c.set(u));
    set_text(u.exit, "Close");
    // SAFETY: our own controls.
    unsafe {
        let _ = EnableWindow(hw(u.start), false);
        SendMessageW(hw(u.exit), BM_SETSTYLE, Some(WPARAM(BS_OWNERDRAW as usize)), Some(LPARAM(1)));
        let _ = EnableWindow(hw(u.exit), true);
        let _ = SetFocus(Some(hw(u.exit)));
    }
}

/// Makes room for the progress line, the bar and the list, shows them empty, and starts the progress refresh.
fn show_list(u: Ui) {
    resize(hw(u.main), None);
    set_text(u.output, "");
    set_bar(0);
    // SAFETY: our own window and controls; the timer is stopped in `finish`.
    unsafe {
        for shown in [u.status, u.progress, u.output] {
            let _ = ShowWindow(hw(shown), SW_SHOW);
        }
        SetTimer(Some(hw(u.main)), TICK, 100, None);
    }
    layout();
}

fn start_run() {
    // Windows is waiting for a restart to finish an update or an install: an installer may have left files in a
    // temp folder for it. Nothing is cleaned; the user is told to restart first (owner, 2026-11-16).
    if system::restart_pending() {
        offer_close();
        message(PENDING_RESTART, MB_OK | MB_ICONINFORMATION);
        return;
    }
    let mut u = ui();
    u.running = true;
    u.previewing = false;
    u.ran = true; // one run per start (TFC 1.0.3: a second run without a restart crashed)
    UI.with(|c| c.set(u));
    // SAFETY: our own controls.
    unsafe {
        let _ = EnableWindow(hw(u.start), false);
        let _ = EnableWindow(hw(u.exit), false);
        let _ = EnableWindow(hw(u.preview), false); // not offered again once a clean has started
    }
    let main = u.main;
    let progress = Arc::new(Progress::default());
    RUN.with(|r| r.borrow_mut().progress = Some(progress.clone()));
    show_list(u);
    let spawned = std::thread::Builder::new().stack_size(8 << 20).spawn(move || {
        let outcome = work(progress, &mut |update: Update| post(main, MSG_PROGRESS, update));
        post(main, MSG_DONE, outcome);
    });
    if spawned.is_err() {
        finish(Outcome::Stopped("it could not start working".into()));
    }
}

/// Preview: lists what Start would remove. Closes nothing and changes nothing; Start stays on offer afterwards.
fn start_preview() {
    let mut u = ui();
    u.running = true;
    u.previewing = true;
    UI.with(|c| c.set(u));
    // SAFETY: our own controls.
    unsafe {
        let _ = EnableWindow(hw(u.start), false);
        let _ = EnableWindow(hw(u.exit), false);
        let _ = EnableWindow(hw(u.preview), false);
    }
    let main = u.main;
    let progress = Arc::new(Progress::default());
    RUN.with(|r| r.borrow_mut().progress = Some(progress.clone()));
    show_list(u);
    let spawned = std::thread::Builder::new().stack_size(8 << 20).spawn(move || {
        let outcome = preview_work(progress, &mut |update: Update| post(main, MSG_PROGRESS, update));
        post(main, MSG_DONE, outcome);
    });
    if spawned.is_err() {
        finish(Outcome::Stopped("it could not start working".into()));
    }
}

/// The whole preview, on the worker thread. Only `Engine::preview` is used: the read-only walk. No program is
/// closed and nothing on the disk is changed.
fn preview_work(progress: Arc<Progress>, tell: &mut dyn FnMut(Update)) -> Outcome {
    let layout = match system::detect() {
        Ok(l) => l,
        Err(e) => return Outcome::Stopped(e),
    };
    let targets = targets::build(&layout, &HandleDisk);
    let mut engine = match Engine::new(layout.own_folder.as_deref()) {
        Ok(e) => e,
        Err(e) => return Outcome::Stopped(e),
    };
    engine.report_progress_in(progress);

    tell(Update::Phase(Phase::Previewing));
    tell(Update::Line(PREVIEW_HEADING.into()));
    if system::restart_pending() {
        tell(Update::Line(PENDING_RESTART.into()));
    }
    tell(Update::Line(String::new()));
    let mut results = Vec::with_capacity(targets.len());
    for t in &targets {
        let r = engine.preview(t);
        if let Some(line) = report::preview_line(&r) {
            tell(Update::Line(line));
        }
        results.push(r);
    }
    Outcome::Previewed { summary: report::preview_summary(&results) }
}

/// The whole job, on the worker thread.
fn work(progress: Arc<Progress>, tell: &mut dyn FnMut(Update)) -> Outcome {
    let layout = match system::detect() {
        Ok(l) => l,
        Err(e) => return Outcome::Stopped(e),
    };
    let targets = targets::build(&layout, &HandleDisk);
    let mut engine = match Engine::new(layout.own_folder.as_deref()) {
        Ok(e) => e,
        Err(e) => return Outcome::Stopped(e),
    };
    engine.report_progress_in(progress);

    // Every number shown is real. Closing programs: how many of them have gone. Then a quick count of the files to
    // clean (listing only). Then the bar: files dealt with out of the files counted.
    tell(Update::Phase(Phase::Closing));
    tell(Update::Line("Closing open programs...".into()));
    let folders: Vec<PathBuf> =
        targets.iter().filter(|t| t.kind == TargetKind::Contents).map(|t| t.path.clone()).collect();
    closer::close_programs(&folders, &mut |line: &str| tell(Update::Line(line.to_string())));

    tell(Update::Phase(Phase::Counting));
    for t in &targets {
        engine.count(t);
    }

    let mut results = Vec::with_capacity(targets.len());
    for t in &targets {
        tell(Update::Phase(Phase::Cleaning(t.label.clone())));
        tell(Update::Line(format!("Cleaning {}...", t.label)));
        let r = engine.clean(t);
        if let Some(note) = &r.note {
            tell(Update::Line(format!("    {note}")));
        }
        results.push(r);
    }

    Outcome::Done { summary: report::summary(&results) }
}

fn finish(outcome: Outcome) {
    let mut u = ui();
    let was_preview = u.previewing;
    if was_preview && matches!(outcome, Outcome::Previewed { .. }) {
        u.previewed = true;
    }
    u.running = false;
    u.previewing = false;
    u.done = matches!(outcome, Outcome::Done { .. });
    UI.with(|c| c.set(u));
    RUN.with(|r| r.borrow_mut().phase = None); // no more status refreshes: the summary stays
    // SAFETY: our own window.
    unsafe {
        let _ = KillTimer(Some(hw(u.main)), TICK);
    }
    if was_preview {
        // Nothing was changed. Exit and Preview work again, and Start is on offer as before (still grey if its
        // wait isn't over, or if it was refused).
        let start_ready = u.wait == 0 && !u.ran && (u.previewed || !PREVIEW_REQUIRED);
        // SAFETY: our own controls.
        unsafe {
            let _ = EnableWindow(hw(u.exit), true);
            let _ = EnableWindow(hw(u.preview), true);
            let _ = EnableWindow(hw(u.start), start_ready);
            let _ = SetFocus(Some(hw(if start_ready { u.start } else { u.exit })));
            let _ = InvalidateRect(Some(hw(u.start)), None, true);
        }
    } else {
        // The run is over: Exit becomes the one green button, reads "Close" and takes the focus. Start stays grey.
        offer_close();
    }
    match outcome {
        Outcome::Stopped(why) => {
            set_text(u.status, &format!("Stopped: {why}"));
            message(&format!("The cleaner stopped: {why}"), MB_OK | MB_ICONERROR);
        }
        // Nothing is left for a restart to finish (files in use are left as they are and counted in the summary,
        // which says to restart and run again), so there is no restart question.
        Outcome::Previewed { summary } => {
            set_text(u.status, &summary);
            append_line(u.output, "");
            append_line(u.output, &summary);
        }
        Outcome::Done { summary } => {
            set_bar(BAR_RANGE); // full only when the work is done
            // SAFETY: plain message to our own control. The summary, with the amount freed, is shown in bold.
            unsafe {
                SendMessageW(hw(u.status), WM_SETFONT, Some(WPARAM(u.bold as usize)), Some(LPARAM(1)));
            }
            set_text(u.status, &summary);
            append_line(u.output, "");
            append_line(u.output, &summary);
        }
    }
}
