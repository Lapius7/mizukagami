//! 本体のほかに出す窓(設定、操作パネル)と、通知領域、Windows との細かいやり取り。

use crate::app::{guard, push_side, Ev};
use crate::gfx::Gpu;
use crate::ui::kit::*;
use crate::ui::model::Words;
use crate::ui::paint::*;
use crate::util::*;
use std::cell::Cell;
use std::sync::Arc;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn cursor(c: Cursor) {
    let c = match c {
        Cursor::Arrow => IDC_ARROW,
        Cursor::Hand => IDC_HAND,
        Cursor::Move => IDC_SIZEALL,
        Cursor::SizeWE => IDC_SIZEWE,
        Cursor::SizeNS => IDC_SIZENS,
        Cursor::SizeNWSE => IDC_SIZENWSE,
        Cursor::SizeNESW => IDC_SIZENESW,
        Cursor::Text => IDC_IBEAM,
    };
    unsafe { SetCursor(LoadCursorW(None, c).ok()) };
}

/// 本体のほかの窓の種類。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Which {
    Prefs = 0,
    Deck = 1,
}

thread_local! {
    static CURSOR: Cell<[Cursor; 2]> = const { Cell::new([Cursor::Arrow; 2]) };
}

const CLASS: PCWSTR = w!("MizukagamiSide");

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32);
    let who = if GetWindowLongPtrW(h, GWLP_USERDATA) == 1 { Which::Deck } else { Which::Prefs };
    let framed = GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
    let push = |e: Ev| push_side(who, e);
    let e = match m {
        WM_ERASEBKGND => return LRESULT(1),
        WM_SETCURSOR if (l.0 & 0xffff) as u32 == HTCLIENT => {
            cursor(CURSOR.get()[who as usize]);
            return LRESULT(1);
        }
        WM_GETMINMAXINFO if framed => {
            let i = &mut *(l.0 as *mut MINMAXINFO);
            let d = GetDpiForWindow(h).max(96) as i32;
            let (a, b) = if who == Which::Prefs { (560, 420) } else { (316, 400) };
            i.ptMinTrackSize = POINT { x: a * d / 96, y: b * d / 96 };
            return LRESULT(0);
        }
        WM_WINDOWPOSCHANGING => {
            let p = &*(l.0 as *const WINDOWPOS);
            if p.flags.0 & (SWP_NOMOVE | SWP_NOSIZE).0 == 0 {
                guard(&RECT { left: p.x, top: p.y, right: p.x + p.cx, bottom: p.y + p.cy });
            }
            None
        }
        WM_ENTERSIZEMOVE => {
            SetTimer(Some(h), 1, 10, None);
            None
        }
        WM_EXITSIZEMOVE => {
            let _ = KillTimer(Some(h), 1);
            Some(Ev::Resized)
        }
        WM_TIMER => {
            crate::app::pump();
            None
        }
        WM_SIZE => {
            push(Ev::Resized);
            crate::app::pump();
            None
        }
        WM_DPICHANGED => {
            if framed {
                let r = &*(l.0 as *const RECT);
                let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            Some(Ev::Dpi)
        }
        WM_MOUSEMOVE => {
            if GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0 == 0 {
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
            Some(Ev::Move(x, y))
        }
        WM_MOUSELEAVE => Some(Ev::Leave),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            SetCapture(h);
            Some(if m == WM_LBUTTONDOWN { Ev::Down(x, y) } else { Ev::Double(x, y) })
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            Some(Ev::Up(x, y))
        }
        WM_MOUSEWHEEL => Some(Ev::Wheel((wp.0 >> 16) as i16 as f32 / 120.0)),
        // 変換中のキーは IME が使う
        WM_KEYDOWN if wp.0 as u16 == VK_PROCESSKEY.0 => None,
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            push(Ev::Key(wp.0 as u16));
            if m == WM_KEYDOWN {
                return LRESULT(0);
            }
            None
        }
        // Alt を使う割り当てで、警告音を鳴らさない
        WM_SYSCHAR if wp.0 != 0x20 => return LRESULT(0),
        WM_CHAR => {
            push(Ev::Char(wp.0 as u16));
            return LRESULT(0);
        }
        WM_CLOSE => Some(Ev::Close),
        _ => None,
    };
    if let Some(e) = e {
        push(e);
        if m != WM_MOUSELEAVE {
            return LRESULT(0);
        }
    }
    DefWindowProcW(h, m, wp, l)
}

/// 2 つ組で届く文字を揃えて、文字列にする。
pub fn join(half: &mut Option<u16>, c: u16) -> String {
    let u = match (half.take(), c) {
        (_, 0xd800..=0xdbff) => {
            *half = Some(c);
            return String::new();
        }
        (Some(h), _) => String::from_utf16_lossy(&[h, c]),
        _ => String::from_utf16_lossy(&[c]),
    };
    u.chars().filter(|c| !c.is_control()).collect()
}

/// 文字を入力している間だけ、日本語入力をつなぐ。切り離しておくと、文字キーの操作がいつでも届く。
pub fn ime(h: HWND, on: bool) {
    unsafe {
        if on {
            let _ = ImmAssociateContextEx(h, Default::default(), IACE_DEFAULT);
        } else {
            ImmAssociateContext(h, Default::default());
        }
    }
}
/// 変換中の文字を、入力欄に合わせて出す。
pub fn compose_at(h: HWND, (x, y): (f32, f32), k: f32) {
    unsafe {
        let c = ImmGetContext(h);
        let f = COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: POINT { x: (x * k) as i32, y: (y * k) as i32 }, ..Default::default() };
        let _ = ImmSetCompositionWindow(c, &f);
        let mut l = LOGFONTW { lfHeight: -(14.0 * k) as i32, ..Default::default() };
        for (a, b) in l.lfFaceName.iter_mut().zip("Yu Gothic UI".encode_utf16()) {
            *a = b;
        }
        let _ = ImmSetCompositionFontW(c, &l);
        let _ = ImmReleaseContext(h, c);
    }
}

pub struct Pane {
    pub hwnd: HWND,
    pub ui: Ui,
    pub which: Which,
    pub dirty: bool,
    pub draw_at: Option<f64>,
    pub drawn: f64,
    pub px: (u32, u32),
    half: Option<u16>,
    typing: bool,
    test: bool,
}

impl Pane {
    /// `framed` は題名の帯がある窓。ないものは本体にぴったり添える。
    pub fn open(gpu: &Arc<Gpu>, which: Which, owner: HWND, title: &str, framed: bool, r: RECT, test: bool) -> Result<Pane> {
        unsafe {
            let inst: HINSTANCE = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?.into();
            let icon = LoadIconW(Some(inst), PCWSTR(1 as *const u16)).unwrap_or_default();
            RegisterClassW(&WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(proc), hInstance: inst, hIcon: icon, lpszClassName: CLASS, ..Default::default() });
            let (style, mut ex) = Self::styles(which, framed);
            if test {
                ex |= WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            }
            let title = wide(title);
            // 本体を持ち主にすると、画面共有で選ぶ窓の一覧に、もう 1 つ並ばない
            let hwnd = CreateWindowExW(ex, CLASS, PCWSTR(title.as_ptr()), style, r.left, r.top, r.right - r.left, r.bottom - r.top, Some(owner), None, Some(inst), None)?;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, which as isize);
            let corner = if framed { DWMWCP_DEFAULT } else { DWMWCP_DONOTROUND };
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, 4);
            ime(hwnd, false);
            let mut r = RECT::default();
            GetClientRect(hwnd, &mut r)?;
            let px = (r.right as u32, r.bottom as u32);
            let ui = Ui::new(Painter::new(gpu, Kind::Window(hwnd), px, GetDpiForWindow(hwnd) as f32 / 96.0)?, LIGHT);
            Ok(Pane { hwnd, ui, which, dirty: true, draw_at: None, drawn: 0.0, px, half: None, typing: false, test })
        }
    }
    pub fn styles(which: Which, framed: bool) -> (WINDOW_STYLE, WINDOW_EX_STYLE) {
        match (which, framed) {
            (Which::Prefs, _) => (WS_OVERLAPPEDWINDOW & !WS_MAXIMIZEBOX & !WS_MINIMIZEBOX, WINDOW_EX_STYLE(0)),
            (_, true) => (WS_OVERLAPPEDWINDOW & !WS_MAXIMIZEBOX & !WS_MINIMIZEBOX, WS_EX_TOOLWINDOW),
            _ => (WS_POPUP, WS_EX_TOOLWINDOW),
        }
    }
    /// 中身が `w`×`h` になる、枠を含めた大きさ。
    pub fn outer(which: Which, w: i32, h: i32, dpi: u32) -> (i32, i32) {
        let (style, ex) = Self::styles(which, true);
        let mut r = RECT { left: 0, top: 0, right: w, bottom: h };
        let _ = unsafe { AdjustWindowRectExForDpi(&mut r, style, false, ex, dpi) };
        (r.right - r.left, r.bottom - r.top)
    }

    /// 見た目を合わせる。返すのは、頼まれたとおり共有から外せたか。
    pub fn look(&mut self, t: Palette, still: bool, hide: bool) -> bool {
        self.ui.t = t;
        self.ui.still = still;
        self.dirty = true;
        let dark = windows::core::BOOL(t.dark as i32);
        unsafe {
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const _, 4);
            let to = if hide { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
            let mut got = 0;
            let _ = SetWindowDisplayAffinity(self.hwnd, to);
            let _ = GetWindowDisplayAffinity(self.hwnd, &mut got);
            got == to.0 || crate::gfx::one_device()
        }
    }
    pub fn title(&self, s: &str) {
        let s = wide(s);
        let _ = unsafe { SetWindowTextW(self.hwnd, PCWSTR(s.as_ptr())) };
    }
    pub fn rect(&self) -> RECT {
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd, &mut r) };
        r
    }

    /// 届いた操作を、部品への入力にする。
    pub fn event(&mut self, e: Ev, mods: u8) {
        let k = self.ui.p.scale;
        let typing = self.ui.typing();
        let i = &mut self.ui.input;
        let mut at = |x: i32, y: i32| {
            i.at = (x as f32 / k, y as f32 / k);
            i.inside = true;
        };
        match e {
            Ev::Move(x, y) => at(x, y),
            Ev::Leave => i.inside = i.down,
            Ev::Down(x, y) | Ev::Double(x, y) => {
                at(x, y);
                i.down = true;
                i.pressed = true;
                i.double = matches!(e, Ev::Double(..));
            }
            Ev::Up(x, y) => {
                at(x, y);
                i.down = false;
                i.released = true;
            }
            Ev::Wheel(d) => i.wheel += d,
            Ev::Char(c) => {
                if typing {
                    i.text.push_str(&join(&mut self.half, c));
                }
            }
            Ev::Key(0x56) if mods == 1 && typing => i.text.extend(if self.test { None } else { paste(self.hwnd) }),
            Ev::Key(c) => i.keys.push(Press { code: c, mods }),
            _ => {}
        }
        self.dirty = true;
    }

    pub fn draw(&mut self, now: f64, f: impl FnOnce(&mut Ui)) {
        self.drawn = now;
        self.dirty = false;
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                self.draw_at = None;
                return;
            }
            let mut r = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut r);
            if r.right > 0 && r.bottom > 0 {
                self.px = (r.right as u32, r.bottom as u32);
            }
            let _ = self.ui.p.resize(self.px, GetDpiForWindow(self.hwnd) as f32 / 96.0);
        }
        self.ui.begin(now);
        let clear = self.ui.t.paper;
        if let Err(e) = self.ui.paint(clear, 0, f) {
            log(format!("{:?} draw: {:08x}", self.which, e.code().0));
        }
        let mut c = CURSOR.get();
        c[self.which as usize] = self.ui.cursor;
        CURSOR.set(c);
        self.ui.end_input();
        self.draw_at = if self.ui.busy { Some(now) } else { self.ui.again };
        if let Some(t) = self.ui.copied.take() {
            if !self.test {
                copy(self.hwnd, &t);
            }
        }
        if self.ui.typing() != self.typing {
            self.typing = !self.typing;
            ime(self.hwnd, self.typing);
        }
        if let Some(at) = self.ui.ime {
            compose_at(self.hwnd, at, self.ui.p.scale);
        }
    }

    /// `front` なら、手前に出して文字を打てるようにする。
    pub fn show(&self, front: bool) {
        unsafe {
            let front = front && !self.test;
            let _ = ShowWindow(self.hwnd, if !front { SW_SHOWNOACTIVATE } else if IsIconic(self.hwnd).as_bool() { SW_RESTORE } else { SW_SHOWNORMAL });
            if front {
                let _ = SetForegroundWindow(self.hwnd);
            }
        }
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

pub fn paste(h: HWND) -> Option<String> {
    unsafe {
        OpenClipboard(Some(h)).ok()?;
        let r = GetClipboardData(13).ok().and_then(|d| {
            let g = HGLOBAL(d.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let s = std::slice::from_raw_parts(p, (GlobalSize(g) / 2).min(1000));
            let n = s.iter().position(|c| *c == 0).unwrap_or(s.len());
            let t = String::from_utf16_lossy(&s[..n]);
            let _ = GlobalUnlock(g);
            Some(t)
        });
        let _ = CloseClipboard();
        r
    }
}

pub fn copy(h: HWND, t: &str) {
    unsafe {
        if OpenClipboard(Some(h)).is_err() {
            return;
        }
        let u = wide(t);
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, u.len() * 2) {
            std::ptr::copy_nonoverlapping(u.as_ptr(), GlobalLock(g) as *mut u16, u.len());
            let _ = GlobalUnlock(g);
            let _ = EmptyClipboard();
            let _ = SetClipboardData(13, Some(HANDLE(g.0)));
        }
        let _ = CloseClipboard();
    }
}

// ---- 通知領域 ----

pub const WM_TRAY: u32 = WM_APP + 9;

pub fn tray(h: HWND, add: bool) -> bool {
    let mut n = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: h,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        ..Default::default()
    };
    for (a, b) in n.szTip.iter_mut().zip(receiver_core::brand::NAME.encode_utf16()) {
        *a = b;
    }
    unsafe {
        if let Ok(i) = windows::Win32::System::LibraryLoader::GetModuleHandleW(None) {
            n.hIcon = LoadIconW(Some(i.into()), PCWSTR(1 as *const u16)).unwrap_or_default();
        }
        let ok = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_DELETE }, &n).as_bool();
        if !ok {
            log(format!("tray icon {}: failed", if add { "add" } else { "remove" }));
        }
        ok
    }
}

/// 通知領域のメニュー。選んだ番号を返す(0 は選ばなかった)。
pub fn tray_menu(h: HWND, w: Words) -> i32 {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        for (i, s) in [(1, w.t("開く", "Open")), (2, w.t("設定", "Settings")), (0, ""), (3, w.t("終了", "Quit"))] {
            let t = wide(s);
            let _ = AppendMenuW(m, if i == 0 { MF_SEPARATOR } else { MF_STRING }, i, PCWSTR(t.as_ptr()));
        }
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        // 手前に出しておかないと、外を押しても閉じない
        let _ = SetForegroundWindow(h);
        let r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, h, None);
        let _ = DestroyMenu(m);
        r.0
    }
}

/// 保存先のフォルダーか、余白に敷く画像を選ぶ。選び終えたら `done` を呼ぶ。
pub fn pick(h: HWND, now: std::path::PathBuf, image: bool, words: Words, done: impl FnOnce(std::path::PathBuf) + Send + 'static) {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    // 選ぶ窓には専用の種類のスレッドが要る。待つ間も、本体の窓は動かし続ける
    let h = h.0 as isize;
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let r = || -> Option<std::path::PathBuf> {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
            d.SetOptions(d.GetOptions().ok()? | FOS_FORCEFILESYSTEM | if image { FOS_FILEMUSTEXIST } else { FOS_PICKFOLDERS }).ok()?;
            if image {
                let name = wide(words.t("画像", "Images"));
                let _ = d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: w!("*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.heic;*.tif;*.tiff") }]);
            }
            if let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem>(&windows::core::HSTRING::from(now.as_path()), None) {
                let _ = d.SetFolder(&i);
            }
            d.Show(Some(HWND(h as *mut _))).ok()?;
            let n = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let p = n.to_string().ok();
            CoTaskMemFree(Some(n.0 as *const _));
            p.map(Into::into)
        };
        if let Some(p) = r() {
            done(p);
        }
    });
}

/// 録画と静止画の、初めの保存先。
pub fn videos() -> Option<std::path::PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        s.map(Into::into)
    }
}

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

/// Windows と同時に起動する登録を書く場所。試験では、本物とは別のファイルを使う。
pub struct Startup(HKEY);

impl Startup {
    pub fn new(test: Option<&std::path::Path>) -> Startup {
        let mut k = HKEY_CURRENT_USER;
        if let Some(d) = test {
            let p = windows::core::HSTRING::from(d.join("run.hiv").as_path());
            let r = unsafe { RegLoadAppKeyW(&p, &mut k, KEY_ALL_ACCESS.0, 0, None) };
            if r.is_err() {
                log(format!("private registry: {}", r.0));
                k = HKEY::default();
            }
        }
        Startup(k)
    }
    fn name() -> Vec<u16> {
        wide(receiver_core::brand::NAME)
    }
    pub fn get(&self) -> bool {
        let n = Self::name();
        !self.0.is_invalid() && unsafe { RegGetValueW(self.0, RUN, PCWSTR(n.as_ptr()), RRF_RT_REG_SZ, None, None, None) }.is_ok()
    }
    /// 動いているのがどの exe かも書くので、登録済みなら起動のたびに書き直してよい。
    pub fn set(&self, on: bool) -> bool {
        if self.0.is_invalid() {
            return false;
        }
        let n = Self::name();
        let Ok(exe) = std::env::current_exe() else { return false };
        let v = wide(&format!("\"{}\" --background", exe.display()));
        unsafe {
            if on {
                RegSetKeyValueW(self.0, RUN, PCWSTR(n.as_ptr()), REG_SZ.0, Some(v.as_ptr() as *const _), v.len() as u32 * 2).is_ok()
            } else {
                RegDeleteKeyValueW(self.0, RUN, PCWSTR(n.as_ptr())).is_ok()
            }
        }
    }
}

/// つながっている画面(覚える名前、見せる名前、範囲)。
pub fn monitors(words: Words) -> Vec<(String, String, RECT)> {
    unsafe extern "system" fn each(h: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> windows::core::BOOL {
        (*(l.0 as *mut Vec<HMONITOR>)).push(h);
        true.into()
    }
    let mut v: Vec<HMONITOR> = vec![];
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut v as *mut _ as isize)) };
    v.iter()
        .enumerate()
        .filter_map(|(i, h)| {
            let mut m = MONITORINFOEXW::default();
            m.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            unsafe { GetMonitorInfoW(*h, &mut m as *mut _ as *mut _) }.as_bool().then(|| {
                let n = m.szDevice.iter().position(|c| *c == 0).unwrap_or(m.szDevice.len());
                let r = m.monitorInfo.rcMonitor;
                let main = if m.monitorInfo.dwFlags & 1 != 0 { words.t("・メイン", ", main") } else { "" };
                let name = format!("{} {}({} × {}{main})", words.t("画面", "Display"), i + 1, r.right - r.left, r.bottom - r.top);
                (String::from_utf16_lossy(&m.szDevice[..n]), name, r)
            })
        })
        .collect()
}
