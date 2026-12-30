//! 窓と、受信・表示・画面をつなぐところ。

use crate::audio::SILENT;
use crate::gfx::{Backdrop, Gpu};
use crate::net::{Fail, Net};
use crate::source::{Port, Source};
use crate::stage::{Scene, Stage};
use crate::ui::kit::*;
use crate::ui::model::*;
use crate::ui::overlay::Overlay;
use crate::ui::paint::*;
use crate::ui::prefs::key_name;
use crate::util::*;
use receiver_core::airplay::Profile;
use receiver_core::brand;
use receiver_core::clock::now_ns;
use receiver_core::layout::{camera_crop, compose, side, window_size, Rect, View, Views};
use receiver_core::pairing::Identity;
use receiver_core::server::{Closed, DeviceInfo, Host, Sink, SourceId, Step};
use receiver_core::settings::{Action, ArrangeKey, Back, Device, Key, Lang, Quality, Settings, Shape, Store};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, RwLock};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

/// 試験のときだけ変える動き。普段はすべて既定のまま。
pub struct Opts {
    pub dir: PathBuf,
    /// 画面の外で、この PC の中だけを相手に動かす。
    pub test: Option<u16>,
    pub seconds: f64,
    pub gpu: String,
    /// 試験でも本物の出力先を使う。消音した設定と一緒に使う。
    pub speaker: bool,
    /// 試験でも mDNS に答える(127.0.0.1 の中だけ)。
    pub mdns: bool,
    /// Windows の音量ミキサーで消音にしたまま鳴らす。取り込みの試験用。
    pub hush: bool,
    /// 二重起動の確認を、この名前で行う。
    pub one: Option<String>,
    /// `秒:操作` の並び。
    pub script: Vec<(f64, String)>,
}

const WM_NOTE: u32 = WM_APP + 1;
const WM_NET: u32 = WM_APP + 2;
const WM_SHOW: u32 = WM_APP + 3;
const CLASS: PCWSTR = w!("MizukagamiMain");
/// 試験用の窓。使っている最中のアプリと取り違えないよう、別の名前にする。
const CLASS_TEST: PCWSTR = w!("MizukagamiTest");

enum Ev {
    Move(i32, i32),
    Leave,
    Down(i32, i32),
    Up(i32, i32),
    Double(i32, i32),
    Right(i32, i32),
    Wheel(f32),
    Key(u16),
    Resized,
    Dpi,
    Theme,
    Close,
    Note,
    Net,
}

enum Note {
    Pin(Option<String>),
    Trust([u8; 32], String),
    Open(Arc<Source>),
    Step(Step),
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) };
    static ASPECT: Cell<f32> = const { Cell::new(0.0) };
    static FULL: Cell<bool> = const { Cell::new(false) };
    static CURSOR: Cell<Cursor> = const { Cell::new(Cursor::Arrow) };
    static MODAL: Cell<bool> = const { Cell::new(false) };
    static TEST: Cell<bool> = const { Cell::new(false) };
    /// 映像の上に出す物を描く、取り込みから外した窓。
    static OVER: Cell<isize> = const { Cell::new(0) };
    /// 本体の窓が最後に動いた時刻。
    static MOVED: Cell<f64> = const { Cell::new(-1e9) };
}

/// 受信側から届いたことを、画面のスレッドへ渡す。
struct Desk {
    hwnd: isize,
    notes: Mutex<Vec<Note>>,
    trusted: RwLock<Vec<[u8; 32]>>,
    gpu: Arc<Gpu>,
    wake: Arc<Event>,
    output: Mutex<String>,
}

fn post(hwnd: isize, m: u32) {
    let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), m, WPARAM(0), LPARAM(0)) };
}

impl Desk {
    fn send(&self, n: Note) {
        self.notes.lock().unwrap().push(n);
        post(self.hwnd, WM_NOTE);
    }
}

impl Host for Desk {
    fn pin_changed(&self, pin: Option<&str>) {
        log(if pin.is_some() { "pin shown" } else { "pin cleared" });
        self.send(Note::Pin(pin.map(str::to_string)));
    }
    fn is_trusted(&self, key: &[u8; 32]) -> bool {
        self.trusted.read().unwrap().contains(key)
    }
    fn trust(&self, key: [u8; 32], d: &DeviceInfo) {
        self.trusted.write().unwrap().push(key);
        self.send(Note::Trust(key, d.name.clone()));
    }
    fn open_source(&self, id: SourceId, d: &DeviceInfo) -> Option<Arc<dyn Sink>> {
        log(format!("source {id} opened: model={} os={}", d.model, d.os));
        let h = self.hwnd;
        let s = Source::new(id, d.clone(), self.gpu.clone(), &self.output.lock().unwrap(), self.wake.clone(), Arc::new(move || post(h, WM_NOTE)));
        self.send(Note::Open(s.clone()));
        Some(Arc::new(Port(s)))
    }
    fn step(&self, s: Step) {
        self.send(Note::Step(s));
    }
    fn log(&self, line: &str) {
        log(line);
    }
}

fn ms() -> f64 {
    now_ns() as f64 / 1e6
}
fn lo(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}
fn mods() -> u8 {
    let d = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) < 0 };
    d(VK_CONTROL) as u8 | (d(VK_MENU) as u8) << 1 | (d(VK_SHIFT) as u8) << 2
}

/// モーダルな処理(窓の移動や大きさの変更)の間も、画面を進める。
fn pump() {
    let _ = APP.try_with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(a) = a.as_mut() {
                a.pump();
            }
        }
    });
}
fn push(e: Ev) {
    let _ = EVENTS.try_with(|q| q.borrow_mut().push_back(e));
}

unsafe extern "system" fn overlay_proc(h: HWND, m: u32, wp: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        // 入力はすべて下の窓で受ける
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        // 最小化から戻すと、Windows が本体の動きを待たずに出してしまう。出す時はこちらで決める
        WM_SHOWWINDOW if wp.0 != 0 && l.0 == SW_PARENTOPENING.0 as isize => LRESULT(0),
        _ => DefWindowProcW(h, m, wp, l),
    }
}

/// 重ねた窓を、本体の窓の中身にぴったり合わせる。
unsafe fn follow(h: HWND) {
    let over = OVER.get();
    if over != 0 {
        let (mut r, mut p) = (RECT::default(), POINT::default());
        let _ = GetClientRect(h, &mut r);
        let _ = ClientToScreen(h, &mut p);
        let _ = SetWindowPos(HWND(over as *mut _), None, p.x, p.y, r.right, r.bottom, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
    }
}

/// 本体が動く前に、重ねた窓を消す。2 つの窓を同時に動かしても、画面に出るのが同じ瞬間とは限らない。
/// 止まってから、新しい場所に出し直す。
unsafe fn moving(h: HWND, p: &WINDOWPOS) {
    let mut r = RECT::default();
    let _ = GetWindowRect(h, &mut r);
    let moves = p.flags.0 & SWP_NOMOVE.0 == 0 && (p.x, p.y) != (r.left, r.top);
    let sizes = p.flags.0 & SWP_NOSIZE.0 == 0 && (p.cx, p.cy) != (r.right - r.left, r.bottom - r.top);
    if moves || sizes {
        MOVED.set(ms());
        let over = OVER.get();
        if over != 0 {
            let _ = ShowWindow(HWND(over as *mut _), SW_HIDE);
        }
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, l: LPARAM) -> LRESULT {
    let zero = LRESULT(0);
    match m {
        WM_NCCALCSIZE if wp.0 != 0 => {
            // 題名の帯を作らず、窓の全面を映像に使う
            if IsZoomed(h).as_bool() && !FULL.get() {
                let r = &mut (*(l.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
                let d = GetDpiForWindow(h);
                let f = GetSystemMetricsForDpi(SM_CXSIZEFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d);
                r.left += f;
                r.top += f;
                r.right -= f;
                r.bottom -= f;
            }
            return zero;
        }
        WM_NCACTIVATE => return DefWindowProcW(h, m, wp, LPARAM(-1)),
        WM_ERASEBKGND => return LRESULT(1),
        WM_NCHITTEST => {
            if IsZoomed(h).as_bool() || FULL.get() {
                return LRESULT(HTCLIENT as isize);
            }
            let (x, y) = lo(l);
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            let b = (6 * GetDpiForWindow(h) as i32 / 96).max(4);
            let (w, e, n, s) = (x < r.left + b, x >= r.right - b, y < r.top + b, y >= r.bottom - b);
            let c = match (w, e, n, s) {
                (true, _, true, _) => HTTOPLEFT,
                (_, true, true, _) => HTTOPRIGHT,
                (true, _, _, true) => HTBOTTOMLEFT,
                (_, true, _, true) => HTBOTTOMRIGHT,
                (true, ..) => HTLEFT,
                (_, true, ..) => HTRIGHT,
                (_, _, true, _) => HTTOP,
                (_, _, _, true) => HTBOTTOM,
                _ => HTCLIENT,
            };
            return LRESULT(c as isize);
        }
        WM_GETMINMAXINFO => {
            let i = &mut *(l.0 as *mut MINMAXINFO);
            let d = GetDpiForWindow(h).max(96) as i32;
            i.ptMinTrackSize = POINT { x: 160 * d / 96, y: 120 * d / 96 };
            return zero;
        }
        WM_SIZING => {
            let a = ASPECT.get();
            if a > 0.0 {
                let r = &mut *(l.0 as *mut RECT);
                let (w, hh) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
                let edge = wp.0 as u32;
                if matches!(edge, WMSZ_TOP | WMSZ_BOTTOM) {
                    r.right = r.left + (hh * a).round() as i32;
                } else {
                    let nh = (w / a).round() as i32;
                    if matches!(edge, WMSZ_TOPLEFT | WMSZ_TOPRIGHT) {
                        r.top = r.bottom - nh;
                    } else {
                        r.bottom = r.top + nh;
                    }
                }
                return LRESULT(1);
            }
        }
        WM_ENTERSIZEMOVE => {
            MODAL.set(true);
            SetTimer(Some(h), 1, 10, None);
        }
        WM_EXITSIZEMOVE => {
            MODAL.set(false);
            let _ = KillTimer(Some(h), 1);
            push(Ev::Resized);
        }
        WM_TIMER => pump(),
        WM_WINDOWPOSCHANGING => {
            let r = DefWindowProcW(h, m, wp, l);
            moving(h, &*(l.0 as *const WINDOWPOS));
            return r;
        }
        WM_WINDOWPOSCHANGED => {
            let r = DefWindowProcW(h, m, wp, l);
            // 大きさが変わったら、この場で描き直してから戻る。中身が遅れて付いてこない
            if MODAL.get() || (*(l.0 as *const WINDOWPOS)).flags.0 & SWP_NOSIZE.0 == 0 {
                pump();
            }
            return r;
        }
        WM_DPICHANGED => {
            push(Ev::Dpi);
            if !FULL.get() {
                let r = &*(l.0 as *const RECT);
                let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            return zero;
        }
        WM_SETTINGCHANGE => push(Ev::Theme),
        WM_SETCURSOR if (l.0 & 0xffff) as u32 == HTCLIENT => {
            let c = match CURSOR.get() {
                Cursor::Arrow => IDC_ARROW,
                Cursor::Hand => IDC_HAND,
                Cursor::Move => IDC_SIZEALL,
                Cursor::SizeWE => IDC_SIZEWE,
                Cursor::SizeNS => IDC_SIZENS,
                Cursor::SizeNWSE => IDC_SIZENWSE,
                Cursor::SizeNESW => IDC_SIZENESW,
                Cursor::Text => IDC_IBEAM,
            };
            SetCursor(LoadCursorW(None, c).ok());
            return LRESULT(1);
        }
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            if !TEST.get() {
                let _ = TrackMouseEvent(&mut t);
            }
            let (x, y) = lo(l);
            push(Ev::Move(x, y));
            return zero;
        }
        WM_MOUSELEAVE => push(Ev::Leave),
        WM_LBUTTONDOWN => {
            SetCapture(h);
            let (x, y) = lo(l);
            push(Ev::Down(x, y));
            return zero;
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let (x, y) = lo(l);
            push(Ev::Up(x, y));
            return zero;
        }
        WM_LBUTTONDBLCLK => {
            SetCapture(h);
            let (x, y) = lo(l);
            push(Ev::Double(x, y));
            return zero;
        }
        WM_RBUTTONUP => {
            let (x, y) = lo(l);
            push(Ev::Right(x, y));
            return zero;
        }
        WM_MOUSEWHEEL => {
            push(Ev::Wheel((wp.0 >> 16) as i16 as f32 / 120.0));
            return zero;
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            // 日本語入力が先に受け取ったキーは、番号が置き換わって届く。キーの場所から元の番号に戻す
            let code = if wp.0 as u16 == VK_PROCESSKEY.0 { MapVirtualKeyW((l.0 >> 16) as u32 & 0xff, MAPVK_VSC_TO_VK) as u16 } else { wp.0 as u16 };
            push(Ev::Key(code));
            if m == WM_KEYDOWN {
                return zero;
            }
        }
        WM_CLOSE => {
            push(Ev::Close);
            return zero;
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return zero;
        }
        WM_NOTE => {
            push(Ev::Note);
            return zero;
        }
        WM_NET => {
            push(Ev::Net);
            return zero;
        }
        WM_SHOW => {
            if TEST.get() {
                log("asked to come forward");
                return zero;
            }
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetForegroundWindow(h);
            return zero;
        }
        _ => {}
    }
    DefWindowProcW(h, m, wp, l)
}

unsafe extern "system" fn net_changed(ctx: *const core::ffi::c_void, _: *const windows::Win32::NetworkManagement::IpHelper::MIB_UNICASTIPADDRESS_ROW, _: windows::Win32::NetworkManagement::IpHelper::MIB_NOTIFICATION_TYPE) {
    post(ctx as isize, WM_NET);
}

fn read_dword(path: PCWSTR, name: PCWSTR) -> Option<u32> {
    let (mut v, mut n) = (0u32, 4u32);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, path, name, RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as *mut _), Some(&mut n)) };
    r.is_ok().then_some(v)
}
fn system_dark() -> bool {
    read_dword(w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), w!("AppsUseLightTheme")) == Some(0)
}
fn system_still() -> bool {
    let mut on = windows::core::BOOL(1);
    let _ = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), Default::default()) };
    !on.as_bool()
}
fn japanese(l: Lang) -> bool {
    match l {
        Lang::Ja => true,
        Lang::En => false,
        Lang::System => unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() & 0x3ff == 0x11 },
    }
}

/// 送信元 1 台の、直前の数え上げ。
#[derive(Clone, Copy, Default)]
struct Last {
    id: u32,
    at: u64,
    received: u64,
    shown: u64,
    bytes: u64,
}

struct Glide {
    from: [f32; 4],
    to: [f32; 4],
    start: f64,
}

const GLIDE: f64 = 260.0;
/// これより短い途切れでは、何も出さない(秒)。
const AWAY: f32 = 0.5;
/// 画面が動かない間も、時計の答えは 1 秒ごとに返る。これだけ何も届かなければ、切れたとみる。
const SILENCE: u64 = 2_500_000_000;
/// 本体が止まってから、重ねた窓を出すまで。Windows の最大化などの動きが終わるのを待つ。
const REST: f64 = 260.0;

/// 探されたことを画面に出すための控え。
#[derive(Default)]
struct Heard {
    /// 接続が最後に来た時刻(`now_ns`)。
    reached: u64,
}

/// 切り抜きや向きを変える前の状態。
struct Before {
    key: String,
    side: usize,
    view: View,
    camera: bool,
    crop: Option<[f32; 4]>,
}

/// 切り抜きの欄に出す、映像全体の絵。
#[derive(Default)]
struct Thumb {
    comp: Option<crate::gfx::Compositor>,
    shown: Option<(u32, u64, View, u32, u32)>,
    at: f64,
}

pub struct App {
    o: Opts,
    hwnd: HWND,
    /// 取り込みから外した窓。映像の上に出す物は、すべてここに描く。
    over: Option<HWND>,
    /// 重ねた窓を表示中か。
    over_on: bool,
    /// 待機画面などを、本体の窓に描いているか。
    page_on: bool,
    /// 大きさが変わったので、描き終えるまで待つ。
    resized: bool,
    back: Backdrop,
    /// 開いている接続の数、最初の 1 つが開いた時刻、PIN が合った時刻。
    links: (u32, f64),
    paired: f64,
    heard: Heard,
    stage: Arc<Stage>,
    /// 重ねた窓に描く物。
    ui: Ui,
    /// 本体の窓に描く物。
    page: Ui,
    overlay: Overlay,
    set: Settings,
    saved: String,
    m: Model,
    desk: Arc<Desk>,
    profile: Arc<RwLock<Profile>>,
    key: Identity,
    net: Option<Net>,
    net_at: Option<f64>,
    /// 主画面、副画面の順。
    sources: Vec<Arc<Source>>,
    pin: Option<String>,
    px: (u32, u32),
    dpi: f32,
    draw_at: Option<f64>,
    /// 部品を描いた回数と、待ち受けから戻った回数。待機中に働きすぎていないかを確かめる。
    draws: (u32, u32),
    dirty: bool,
    drawn: f64,
    last: [Last; 2],
    stats_at: f64,
    log_at: f64,
    glide: Option<Glide>,
    /// 全画面にする前の位置。
    before: Option<WINDOWPLACEMENT>,
    /// 映像の大きさ(切り抜きと回転の後)。変わったら窓を合わせる。
    shape: Option<(f32, f32)>,
    /// 窓の面積。回しても映像の大きさを保つ。
    area: f32,
    toast_id: u64,
    /// 切れた端末と、最後に何か届いた時刻。
    lost: HashMap<u64, f64>,
    /// 1 台が終わった後の、残った映像の形。窓を急に変えないために使う。
    frozen: Option<Option<(f32, f32)>>,
    undo: Vec<Before>,
    thumb: Thumb,
    quit: bool,
    start: f64,
}

/// 同じ設定を 2 つの版で同時に使わないよう、動くのは 1 つだけにする。
/// 同じ exe が動いていればそちらを手前に出し、別の版なら、閉じてよいかを尋ねる。
unsafe fn only(name: &str, class: PCWSTR, test: bool, said: &mut Vec<&'static str>) -> Option<HANDLE> {
    use windows::Win32::System::Threading::*;
    let name = wide(name);
    let take = || {
        let h = CreateMutexW(None, true, PCWSTR(name.as_ptr())).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(h);
            return None;
        }
        Some(h)
    };
    if let Some(h) = take() {
        return Some(h);
    }
    let other = FindWindowW(class, None).ok();
    let path = |pid: u32| -> Option<String> {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut b, mut n) = ([0u16; 1024], 1024u32);
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(b.as_mut_ptr()), &mut n);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(String::from_utf16_lossy(&b[..n as usize]).to_lowercase())
    };
    let mut pid = 0;
    if let Some(h) = other {
        GetWindowThreadProcessId(h, Some(&mut pid));
    }
    if other.is_none() || path(pid) == path(GetCurrentProcessId()) {
        if let Some(h) = other {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            post(h.0 as isize, WM_SHOW);
        }
        return None;
    }
    let ja = japanese(Lang::System);
    let text = wide(&if ja {
        format!("別の版の {} が動いています。\n閉じて、この版({})を開きますか?\n\nミラーリング中の場合は、いったん切れます。", brand::NAME, brand::VERSION)
    } else {
        format!("Another version of {} is running.\nClose it and open this version ({})?\n\nAny mirroring in progress will stop.", brand::NAME, brand::VERSION)
    });
    let title = wide(brand::NAME);
    if !test && MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND) != IDYES {
        return None;
    }
    said.push("another version was running: asked it to close");
    // 強制終了はしない。向こうが設定を書き終えて閉じるのを待つ
    let p = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok();
    if let Some(h) = other {
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    if let Some(p) = p {
        WaitForSingleObject(p, 10_000);
        let _ = CloseHandle(p);
    }
    let got = take();
    if got.is_none() && !test {
        let t = wide(if ja { "もう一方の版を閉じられませんでした。手動で閉じてから、もう一度開いてください。" } else { "The other version did not close. Close it yourself, then try again." });
        MessageBoxW(None, PCWSTR(t.as_ptr()), PCWSTR(title.as_ptr()), MB_ICONWARNING | MB_SETFOREGROUND);
    }
    got
}

/// 取り込みから外した窓を作る。外せたことを読み返して確かめ、できなければ作らない。
unsafe fn veiled(owner: HWND, inst: HINSTANCE, gpu: &Arc<Gpu>, px: (u32, u32), scale: f32) -> windows::core::Result<(HWND, Painter)> {
    let h = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW, w!("MizukagamiOverlay"), None, WS_POPUP, 0, 0, 100, 100, Some(owner), None, Some(inst), None)?;
    let mut got = 0;
    let r = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE)
        .and_then(|_| GetWindowDisplayAffinity(h, &mut got))
        .and_then(|_| if got == WDA_EXCLUDEFROMCAPTURE.0 { Ok(()) } else { Err(E_FAIL.into()) })
        .and_then(|_| Painter::new(gpu, Kind::Layered(h), px, scale));
    match r {
        Ok(p) => {
            OVER.set(h.0 as isize);
            Ok((h, p))
        }
        Err(e) => {
            let _ = DestroyWindow(h);
            Err(e)
        }
    }
}

pub fn run(o: Opts) {
    unsafe {
        let _ = std::fs::create_dir_all(&o.dir);
        TEST.set(o.test.is_some());
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let class = if o.test.is_some() { CLASS_TEST } else { CLASS };
        // 試験では、使っている最中のアプリとは別の名前で確かめる
        let name = match &o.one {
            Some(n) => format!("Local\\{}-{n}", brand::ID),
            None => format!("Local\\{}", brand::ID),
        };
        let mut said = vec![];
        let _one = if o.test.is_none() || o.one.is_some() {
            match only(&name, class, o.test.is_some(), &mut said) {
                Some(m) => Some(m),
                None => return,
            }
        } else {
            None
        };
        log_to(&o.dir.join("log.txt"));
        said.iter().for_each(log);
        crate::audio::HUSH.store(o.hush, Relaxed);
        if o.test.is_some() && !o.speaker {
            *crate::audio::DUMP.lock().unwrap() = std::fs::File::create(o.dir.join("sound.f32")).ok();
        }
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |p| {
            log(format!("panic: {}", p.location().map_or(String::new(), |l| format!("{}:{}", l.file().rsplit(['/', '\\']).next().unwrap_or(""), l.line()))));
            hook(p);
        }));
        let build = {
            let mut b = [0u16; 32];
            let mut n = 64u32;
            let _ = RegGetValueW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"), w!("CurrentBuildNumber"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as *mut _), Some(&mut n));
            String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1).min(32)])
        };
        log(format!("{} {} windows build {build}", brand::NAME, brand::VERSION));
        crate::keep_running();
        crate::thread_role(crate::Role::Work);
        let _ = windows::Win32::Media::MediaFoundation::MFStartup(windows::Win32::Media::MediaFoundation::MF_VERSION, windows::Win32::Media::MediaFoundation::MFSTARTUP_LITE);
        let text = std::fs::read_to_string(o.dir.join("settings.txt")).unwrap_or_default();
        let set = Settings::from_store(&Store::parse(&text));
        let icon = LoadIconW(Some(inst), PCWSTR(1 as *const u16)).unwrap_or_default();
        let c = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc),
            hInstance: inst,
            hIcon: icon,
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&c);
        RegisterClassExW(&WNDCLASSEXW { lpfnWndProc: Some(overlay_proc), style: Default::default(), lpszClassName: w!("MizukagamiOverlay"), ..c });
        let gpu = match Gpu::new(if o.gpu.is_empty() { &set.gpu } else { &o.gpu }) {
            Ok(g) => Arc::new(g),
            Err(e) => {
                log(format!("no gpu device: {:08x}", e.code().0));
                if o.test.is_none() {
                    MessageBoxW(None, w!("この PC の GPU では映像を表示できません。\nThis PC's GPU cannot display video."), w!("Mizukagami"), MB_ICONERROR);
                }
                return;
            }
        };
        log(format!("gpu {} h265={}", gpu.name, crate::decode::has_hevc()));
        // 窓は、主な画面の中央に出す
        let title = wide(&format!("{}({})", brand::NAME, brand::NAME_JA));
        let (ex, style) = (if o.test.is_some() { WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW } else { WS_EX_APPWINDOW }, WS_OVERLAPPEDWINDOW);
        let hwnd = CreateWindowExW(ex, class, PCWSTR(title.as_ptr()), style, if o.test.is_some() { 20000 } else { CW_USEDEFAULT }, 20000, 100, 100, None, None, Some(inst), None).unwrap();
        // この窓では文字を入力しない。日本語入力を切り離し、文字キーの操作がいつでも届くようにする
        windows::Win32::UI::Input::Ime::ImmAssociateContext(hwnd, Default::default());
        let dpi = GetDpiForWindow(hwnd) as f32 / 96.0;
        let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cyBottomHeight: 1, ..Default::default() });
        let sq = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &sq as *const _ as *const _, 4);
        let none = 0xfffffffeu32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &none as *const _ as *const _, 4);
        // 前に閉じたときの大きさと場所に戻す。その場所の画面がなくなっていたら、中央に出す
        let last = set.place.filter(|p| (120..20_000).contains(&p[2]) && (90..20_000).contains(&p[3]));
        let area = last.map_or(1120.0 * 630.0 * dpi * dpi, |p| p[2] as f32 * p[3] as f32);
        let seat = last.map(|p| RECT { left: p[0], top: p[1], right: p[0].saturating_add(p[2]), bottom: p[1].saturating_add(p[3]) }).filter(|_| o.test.is_none());
        let screen = seat.map(|r| MonitorFromRect(&r, MONITOR_DEFAULTTONULL)).filter(|m| !m.is_invalid());
        let (w, h) = (1120.0 * dpi, 630.0 * dpi);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(screen.unwrap_or_else(|| MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)), &mut mi);
        let wa = mi.rcWork;
        let (w, h) = window_size(area, w, h, ((wa.right - wa.left) as f32 * 0.92, (wa.bottom - wa.top) as f32 * 0.92), 160.0 * dpi);
        let (x, y) = if o.test.is_some() {
            (20000, 20000)
        } else if let Some(r) = seat.filter(|_| screen.is_some()) {
            let (x, y) = ((r.left + r.right - w as i32) / 2, (r.top + r.bottom - h as i32) / 2);
            (x.clamp(wa.left, (wa.right - w as i32).max(wa.left)), y.clamp(wa.top, (wa.bottom - h as i32).max(wa.top)))
        } else { (wa.left + (wa.right - wa.left - w as i32) / 2, wa.top + (wa.bottom - wa.top - h as i32) / 2) };
        let _ = SetWindowPos(hwnd, None, x, y, w as i32, h as i32, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);

        let ja = japanese(set.lang);
        let words = Words(ja);
        let key = Identity::from_seed(&set.seed);
        let hevc = set.hevc && crate::decode::has_hevc();
        let (pw, ph, fps) = match set.quality {
            Quality::Fast => (1920, 1080, 60),
            Quality::Fine => (3840, 2160, 60),
            Quality::Custom => (set.width, set.height, set.fps),
        };
        log(format!("asking for {pw}x{ph} at {fps} fps, h265={hevc}, pin={}", set.pin));
        let id = set.device_id;
        let pi = format!("{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-4000-8000-{}", id[0], id[1], id[2], id[3], id[4], id[5], id.map(|b| format!("{b:02x}")).concat());
        let profile = Arc::new(RwLock::new(Profile { name: set.name.clone(), device_id: id, pi, public_key: key.public(), pin: set.pin, hevc, width: pw, height: ph, fps }));
        let wake = Arc::new(Event::new());
        let desk = Arc::new(Desk {
            hwnd: hwnd.0 as isize,
            notes: Mutex::default(),
            trusted: RwLock::new(set.trusted.iter().map(|t| t.0).collect()),
            gpu: gpu.clone(),
            wake: wake.clone(),
            output: Mutex::new(if o.test.is_some() && !o.speaker { SILENT.into() } else { set.output.clone() }),
        });
        let px = (w as u32, h as u32);
        let scene = Scene {
            size: px,
            arrange: set.arrange.into(),
            wipe: set.wipe,
            back: Backdrop::Black,
            sources: [None, None],
            smooth: set.smooth,
            animate: !set.reduce_motion && !system_still(),
            live: false,
            ui: None,
            soft: [false; 2],
            stamp: 0,
        };
        let stage = Stage::start(gpu.clone(), hwnd, scene, wake);
        let made = Painter::new(&gpu, Kind::Image, px, dpi).and_then(|page| {
            Ok(match veiled(hwnd, inst, &gpu, px, dpi) {
                Ok((h, p)) => (page, p, Some(h)),
                Err(e) => {
                    // 写さない約束を守れないときは、映像の上には何も出さない
                    log(format!("capture exclusion failed: {:08x}", e.code().0));
                    (page, Painter::new(&gpu, Kind::Image, px, dpi)?, None)
                }
            })
        });
        let (page, painter, over) = match made {
            Ok(p) => p,
            Err(e) => {
                log(format!("overlay failed: {:08x}", e.code().0));
                return;
            }
        };
        let m = Model {
            w: words,
            name: set.name.clone(),
            phase: Phase::Waiting,
            problem: None,
            network: String::new(),
            wired: false,
            feeds: [None, None],
            arrange: set.arrange,
            wipe: set.wipe,
            rec: None,
            toasts: vec![],
            full: false,
            maximized: false,
            topmost: false,
            mini: false,
            stats: set.stats,
            dark: false,
            exposed: over.is_none(),
            stats_shared: set.stats_shared,
            pin: None,
            hint: None,
            frameless: false,
            panel: None,
            undo: false,
            keys: Action::ALL.iter().zip(&set.keys).map(|(a, k)| (*a, key_name(*k, words))).collect(),
        };
        let mut app = App {
            hwnd,
            over,
            over_on: false,
            page_on: false,
            resized: true,
            back: Backdrop::Black,
            links: (0, 0.0),
            paired: -1e9,
            heard: Heard::default(),
            stage,
            ui: Ui::new(painter, LIGHT),
            page: Ui::new(page, LIGHT),
            overlay: Overlay::new(),
            saved: text,
            set,
            m,
            desk,
            profile,
            key,
            net: None,
            net_at: None,
            sources: vec![],
            pin: None,
            px,
            dpi,
            draw_at: None,
            draws: (0, 0),
            dirty: true,
            drawn: 0.0,
            last: Default::default(),
            stats_at: 0.0,
            log_at: ms() + 10_000.0,
            glide: None,
            before: None,
            shape: None,
            area,
            toast_id: 0,
            lost: HashMap::new(),
            frozen: None,
            undo: vec![],
            thumb: Thumb::default(),
            quit: false,
            start: ms(),
            o,
        };
        app.save();
        app.theme();
        if app.set.topmost {
            app.topmost(true);
        }
        app.pump();
        let _ = ShowWindow(hwnd, if app.o.test.is_some() { SW_SHOWNOACTIVATE } else { SW_SHOWNORMAL });
        app.connect();
        let mut handle = HANDLE::default();
        let r = windows::Win32::NetworkManagement::IpHelper::NotifyUnicastIpAddressChange(
            windows::Win32::Networking::WinSock::AF_INET,
            Some(net_changed),
            Some(hwnd.0 as *const _),
            false,
            &mut handle,
        );
        if r.is_err() {
            log(format!("network watch failed: {}", r.0));
        }
        APP.with(|a| *a.borrow_mut() = Some(app));
        'main: loop {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'main;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let (wait, quit) = APP.with(|a| {
                let mut a = a.borrow_mut();
                let a = a.as_mut().unwrap();
                a.pump();
                (a.wait(), a.quit)
            });
            if quit {
                break;
            }
            MsgWaitForMultipleObjectsEx(None, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
        if !handle.is_invalid() {
            let _ = windows::Win32::NetworkManagement::IpHelper::CancelMibChangeNotify2(handle);
        }
        let mut app = APP.with(|a| a.borrow_mut().take()).unwrap();
        app.seat();
        app.save();
        if let Some(h) = app.over {
            let _ = ShowWindow(h, SW_HIDE);
        }
        let _ = ShowWindow(app.hwnd, SW_HIDE);
        app.net = None;
        app.stage.stop();
        SetThreadExecutionState(ES_CONTINUOUS);
        log("bye");
    }
}

impl App {
    fn save(&mut self) {
        let t = self.set.to_store().text();
        if t != self.saved {
            let p = self.o.dir.join("settings.txt");
            let q = p.with_extension("new");
            if std::fs::write(&q, &t).is_ok() && std::fs::rename(&q, &p).is_ok() {
                self.saved = t;
            }
        }
    }

    /// 次の起動で戻せるよう、窓の場所と大きさを覚える。
    fn seat(&mut self) {
        unsafe {
            let (mut p, mut r) = (WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() }, RECT::default());
            let _ = GetWindowRect(self.hwnd, &mut r);
            if let Some(b) = self.before {
                r = b.rcNormalPosition;
            } else if IsZoomed(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() {
                let _ = GetWindowPlacement(self.hwnd, &mut p);
                r = p.rcNormalPosition;
            }
            if r.right > r.left && r.bottom > r.top {
                self.set.place = Some([r.left, r.top, r.right - r.left, r.bottom - r.top]);
            }
        }
    }

    fn topmost(&mut self, on: bool) {
        self.m.topmost = on;
        let z = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // 重ねた窓が見えているときに頼むと、重ねた窓だけが手前になることがある。先に 2 つを別々に移す
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        unsafe {
            let r = SetWindowPos(self.hwnd, Some(z), 0, 0, 0, 0, flags);
            if let Some(h) = self.over {
                let _ = SetWindowPos(h, Some(z), 0, 0, 0, 0, flags);
            }
            let got = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
            log(format!("topmost asked {on} got {got} {}", r.is_ok()));
        }
    }

    fn theme(&mut self) {
        use receiver_core::settings::Theme;
        let dark = match self.set.theme {
            Theme::System => system_dark(),
            Theme::Light => false,
            Theme::Dark => true,
        };
        self.m.dark = dark;
        for u in [&mut self.ui, &mut self.page] {
            u.t = if dark { DARK } else { LIGHT };
            u.still = self.set.reduce_motion || system_still();
        }
        self.dirty = true;
    }

    fn paper(&self) -> Palette {
        if self.dark() {
            DARK
        } else {
            LIGHT
        }
    }
    fn dark(&self) -> bool {
        use receiver_core::settings::Theme;
        match self.set.theme {
            Theme::System => system_dark(),
            t => t == Theme::Dark,
        }
    }

    fn connect(&mut self) {
        self.net = None;
        let host: Arc<dyn Host> = self.desk.clone();
        let r = match self.o.test {
            Some(p) => Net::local(p, self.o.mdns, &self.profile, &self.key, host),
            None => Net::start(&self.set.adapter, &self.profile, &self.key, host),
        };
        self.m.problem = match &r {
            Ok(n) if n.mdns.is_none() && self.o.test.is_none() => Some(Problem::Discovery),
            Ok(_) => None,
            Err(Fail::NoNetwork) => Some(Problem::NoNetwork),
            Err(Fail::Port) => Some(Problem::Port),
        };
        self.m.wired = r.as_ref().is_ok_and(|n| n.adapter.as_ref().is_some_and(|a| a.wired));
        self.m.network = if self.m.wired { "lan".into() } else { String::new() };
        self.net = r.ok();
        self.dirty = true;
    }

    fn toast(&mut self, text: String, tone: Tone, action: Option<(String, Cmd)>) {
        self.toast_id += 1;
        self.m.toasts.push(Toast { id: self.toast_id, text, tone, action, until: ms() + 5000.0 });
        if self.m.toasts.len() > 3 {
            self.m.toasts.remove(0);
        }
        self.dirty = true;
    }

    fn wait(&mut self) -> u32 {
        self.draws.1 += 1;
        let now = ms();
        let mut t = self.log_at;
        let mut at = |x: f64| t = t.min(x);
        if self.dirty {
            at(self.drawn + 4.0);
        }
        if let Some(d) = self.draw_at {
            at(d.max(self.drawn + 4.0));
        }
        if self.glide.is_some() {
            at(now + 4.0);
        }
        if !self.sources.is_empty() {
            at(self.stats_at + self.every());
        }
        if let Some(n) = self.net_at {
            at(n);
        }
        if let Some(s) = self.o.script.first() {
            at(self.start + s.0 * 1000.0);
        }
        if self.m.panel.is_some() {
            at(self.thumb.at + 33.0);
        }
        if !self.lost.is_empty() {
            at(now + 100.0);
        }
        // つながるのを待つ間は、案内を 1 秒ごとに見直す
        if self.m.phase != Phase::Live {
            at(now + 1000.0);
        }
        if self.o.test.is_some() {
            at(self.start + self.o.seconds * 1000.0);
        }
        (t - now).clamp(0.0, 60_000.0).ceil() as u32
    }

    /// 計測の間隔。表示しないときは、記録に使う分だけ数える。
    fn every(&self) -> f64 {
        if self.m.stats {
            500.0
        } else {
            1000.0
        }
    }

    fn pump(&mut self) {
        let now = ms();
        for _ in 0..256 {
            let Some(e) = EVENTS.with(|q| q.borrow_mut().pop_front()) else { break };
            let edge = matches!(e, Ev::Down(..) | Ev::Up(..) | Ev::Double(..) | Ev::Right(..) | Ev::Key(_));
            self.event(e);
            if edge {
                // 押した・離したは、まとめずに 1 つずつ描いて伝える
                self.dirty = true;
                self.drawn = 0.0;
                break;
            }
        }
        self.glide();
        self.watch(now);
        self.sync();
        if self.net_at.is_some_and(|t| now >= t) {
            self.net_at = None;
            let same = match (&self.net, crate::net::choose(&crate::net::adapters(), &self.set.adapter)) {
                (Some(n), Some(a)) => n.adapter.as_ref().is_some_and(|b| b.ip == a.ip && b.id == a.id),
                (None, None) => true,
                _ => false,
            };
            if !same {
                log("network changed");
                self.connect();
            }
        }
        if self.o.script.first().is_some_and(|s| now >= self.start + s.0 * 1000.0) {
            let (_, c) = self.o.script.remove(0);
            self.scripted(&c);
        }
        if self.o.test.is_some() && now >= self.start + self.o.seconds * 1000.0 {
            self.quit = true;
        }
        if !self.sources.is_empty() && now >= self.stats_at + self.every() || now >= self.log_at {
            self.measure(now);
        }
        self.whole(now);
        let n = self.m.toasts.len();
        self.m.toasts.retain(|t| t.until > now);
        self.dirty |= self.m.toasts.len() != n;
        let due = self.draw_at.is_some_and(|t| now >= t);
        if (self.dirty || due) && now - self.drawn >= 3.0 {
            self.draw();
        }
    }

    fn event(&mut self, e: Ev) {
        let k = self.ui.p.scale;
        let i = &mut self.ui.input;
        let mut at = |x: i32, y: i32| {
            i.at = (x as f32 / k, y as f32 / k);
            i.inside = true;
        };
        match e {
            Ev::Move(x, y) => at(x, y),
            Ev::Leave => {
                i.inside = i.down;
            }
            Ev::Down(x, y) => {
                at(x, y);
                i.down = true;
                i.pressed = true;
            }
            Ev::Double(x, y) => {
                at(x, y);
                i.down = true;
                i.pressed = true;
                i.double = true;
            }
            Ev::Up(x, y) => {
                at(x, y);
                i.down = false;
                i.released = true;
            }
            Ev::Right(x, y) => {
                at(x, y);
                i.right = true;
            }
            Ev::Wheel(d) => i.wheel += d,
            Ev::Key(c) => {
                let m = mods();
                let hit = self.set.keys.iter().position(|q| *q == Key { code: c, mods: m });
                // Tab で部品を選んでいる間と、切り抜きの欄を開いている間は、矢印を部品に渡す
                let arrow = self.ui.focus != 0 && (self.ui.ring || self.m.panel.is_some()) && (0x25..=0x28).contains(&c);
                match hit.map(|i| Action::ALL[i]).filter(|a| READY.contains(a) && !arrow) {
                    Some(a) => self.run(Cmd::Do(a)),
                    None => self.ui.input.keys.push(Press { code: c, mods: m }),
                }
            }
            Ev::Resized => {
                if !self.m.full && !unsafe { IsZoomed(self.hwnd) }.as_bool() {
                    let mut r = RECT::default();
                    let _ = unsafe { GetClientRect(self.hwnd, &mut r) };
                    self.area = (r.right * r.bottom) as f32;
                }
            }
            Ev::Dpi => {
                self.dpi = unsafe { GetDpiForWindow(self.hwnd) } as f32 / 96.0;
            }
            Ev::Theme => self.theme(),
            Ev::Close => self.quit = true,
            Ev::Note => self.notes(),
            Ev::Net => self.net_at = Some(ms() + 1500.0),
        }
        self.dirty = true;
    }

    fn notes(&mut self) {
        let list = std::mem::take(&mut *self.desk.notes.lock().unwrap());
        for n in list {
            match n {
                Note::Pin(p) => {
                    self.pin = p;
                    self.overlay.wake(ms());
                }
                Note::Step(s) => match s {
                    Step::Reached => {
                        self.links = (self.links.0 + 1, if self.links.0 == 0 { ms() } else { self.links.1 });
                        self.heard.reached = now_ns();
                    }
                    Step::Left => self.links.0 = self.links.0.saturating_sub(1),
                    Step::Paired => self.paired = ms(),
                    Step::PinExpired => {
                        let s = self.m.w.t("番号の期限が切れました。端末でもう一度選んでください", "The code expired. Choose this PC again on the device");
                        self.toast(s.into(), Tone::Bad, None);
                    }
                },
                Note::Trust(k, name) => {
                    self.set.trusted.push((k, name));
                    // 覚える端末の数には上限を設ける
                    while self.set.trusted.len() > 64 {
                        self.set.trusted.remove(0);
                    }
                    self.save();
                }
                Note::Open(s) => {
                    self.paired = -1e9;
                    let d = self.set.devices.entry(safe(&s.device.id)).or_insert_with(Device::default);
                    d.name = s.device.name.clone();
                    let main = d.main;
                    if self.sources.len() == 2 && !self.sources.iter().any(|o| o.key == s.key) {
                        // 別の端末が来たら、戻るのを待っている方の場所を空ける
                        if let Some(i) = self.sources.iter().position(|o| o.over()) {
                            self.lost.remove(&self.sources.remove(i).key);
                        }
                    }
                    if let Some(i) = self.sources.iter().position(|o| o.key == s.key) {
                        // 同じ端末が戻った。新しい絵が出るまで、最後の絵を同じ場所に残す
                        *s.seed.lock().unwrap() = self.sources[i].picture();
                        self.lost.entry(s.key).or_insert(ms());
                        log(format!("source {} takes the place of {}", s.id, self.sources[i].id));
                        self.sources[i] = s;
                    } else if main && !self.sources.is_empty() || self.sources.is_empty() {
                        // 前に主画面だった端末は、つなぎ直しても主画面に戻す
                        let first = self.sources.is_empty() || !self.device(0).main;
                        self.sources.insert(if first { 0 } else { self.sources.len() }, s);
                    } else {
                        self.sources.push(s);
                    }
                    if self.sources.len() == 2 {
                        // どちらが主画面かを端末ごとに覚える。切れて戻ったときも同じ場所に入る
                        self.edit(0, |d| d.main = true);
                        self.edit(1, |d| d.main = false);
                    }
                    // 隠したままつなぎ直すと、映っていないことに気づけない。つながったら必ず見せる
                    self.m.wipe.hidden = false;
                    self.voices();
                    self.save();
                }
            }
        }
        let mut gone = vec![];
        let lost = &mut self.lost;
        self.sources.retain(|s| {
            let Some(c) = *s.closed.lock().unwrap() else { return true };
            if c != Closed::Ended && s.picture().is_some() {
                // 予告なしに切れた。最後の絵を残して、戻るのを待つ
                lost.entry(s.key).or_insert_with(|| ms() - s.silence().min(SILENCE) as f64 / 1e6);
                return true;
            }
            lost.remove(&s.key);
            gone.push((s.device.name.clone(), c));
            false
        });
        if !gone.is_empty() {
            // どちらの映像を直していたかが変わるので、いったん閉じる
            self.m.panel = None;
            // 終わった接続が片付くまでの間を、待たせていると取り違えない
            self.links.1 = ms();
            self.frozen = (!self.sources.is_empty()).then_some(None);
        }
        for (n, c) in gone {
            let w = self.m.w;
            match c {
                Closed::Ended => self.toast(format!("{n}{}", w.t(" のミラーリングが終わりました", " stopped mirroring")), Tone::Info, None),
                Closed::Lost => self.toast(format!("{n}{}", w.t(" との通信が途切れました", " was disconnected")), Tone::Bad, None),
                Closed::Stalled => self.toast(format!("{n}{}", w.t(" から映像が届きませんでした。端末でもう一度選んでください", " sent no video. Choose this PC again on the device")), Tone::Bad, None),
                Closed::Replaced => {}
            }
            self.voices();
        }
        self.awake();
    }

    fn device(&self, i: usize) -> Device {
        self.sources.get(i).and_then(|s| self.set.devices.get(&safe(&s.device.id))).cloned().unwrap_or_default()
    }
    fn edit(&mut self, i: usize, f: impl FnOnce(&mut Device)) {
        if let Some(s) = self.sources.get(i) {
            f(self.set.devices.entry(safe(&s.device.id)).or_default());
        }
    }
    /// 端末の画面が、縦長なら 0、横長なら 1。
    fn side(&self, i: usize) -> usize {
        let f = self.sources.get(i).and_then(|s| s.picture());
        f.map_or(0, |f| side(f.info.width as f32, f.info.height as f32))
    }
    fn views(&self) -> [Option<(Arc<Source>, Views)>; 2] {
        std::array::from_fn(|i| self.sources.get(i).map(|s| (s.clone(), self.device(i).views)))
    }
    /// 見せ方を変える。`first` なら、変える前を覚えておく。
    fn reframe(&mut self, i: usize, first: bool, f: impl FnOnce(&mut Device, usize)) {
        let Some(key) = self.sources.get(i).map(|s| safe(&s.device.id)) else { return };
        let (n, d) = (self.side(i), self.device(i));
        if first {
            self.undo.push(Before { key, side: n, view: d.views[n], camera: d.camera[n], crop: d.camera_crop[n] });
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
        }
        self.edit(i, |d| f(d, n));
    }
    /// 指している映像。何も指していなければ `None`。
    fn under(&self) -> Option<usize> {
        let (a, k) = (self.ui.input.at, self.ui.p.scale);
        self.m.feeds.iter().rposition(|f| self.ui.input.inside && f.as_ref().and_then(|f| f.rect).is_some_and(|r| r.contains(a.0 * k, a.1 * k)))
    }

    /// 切り抜きの欄に、切り抜く前の絵を用意する。
    fn whole(&mut self, now: f64) {
        let Some((i, w, h)) = self.overlay.want.filter(|w| self.m.panel == Some(w.0)) else {
            self.thumb.shown = None;
            return;
        };
        if now - self.thumb.at < 32.0 || w == 0 || h == 0 {
            return;
        }
        let Some((s, f)) = self.sources.get(i).and_then(|s| Some((s.id, s.picture()?))) else { return };
        let v = self.device(i).views[side(f.info.width as f32, f.info.height as f32)];
        let v = View { turns: v.turns, mirror: v.mirror, ..View::default() };
        self.thumb.at = now;
        let key = Some((s, f.at.seq, v, w, h));
        let Some(feed) = self.m.feeds[i].as_mut().filter(|f| self.thumb.shown != key || f.thumb.is_none()) else { return };
        let gpu = &self.desk.gpu;
        let r = (|| -> windows::core::Result<()> {
            if self.thumb.comp.is_none() {
                self.thumb.comp = Some(crate::gfx::Compositor::new(gpu)?);
            }
            let t = match feed.thumb.take().filter(|t| (t.w, t.h) == (w, h)) {
                Some(t) => t,
                None => Arc::new(gpu.target(w, h, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM)?),
            };
            let l = crate::gfx::Layer { frame: &f, view: v, rect: Rect::new(0.0, 0.0, w as f32, h as f32), radius: 0.0, alpha: 1.0, edge: None, soft: None };
            self.thumb.comp.as_ref().unwrap().draw(gpu, &t.rtv, w as f32, h as f32, Backdrop::Black, &[l], None);
            feed.thumb = Some(t);
            Ok(())
        })();
        if let Err(e) = r {
            log(format!("crop picture: {:08x}", e.code().0));
        }
        self.thumb.shown = key;
        self.dirty = true;
    }

    fn muted(&self, i: usize) -> bool {
        self.device(i).muted.unwrap_or(i == 1)
    }
    fn voices(&mut self) {
        for (i, s) in self.sources.iter().enumerate() {
            let d = self.device(i);
            s.voice.set(d.volume, self.muted(i));
            s.set_delay(d.delay_ms);
        }
    }

    /// 端末から届いているかを見て、切れた印を付け外しする。待つ時間を過ぎたら片付ける。
    fn watch(&mut self, now: f64) {
        for s in &self.sources {
            let still = s.silence();
            if !s.over() && still > SILENCE && s.picture().is_some() && !self.lost.contains_key(&s.key) {
                log(format!("source {} silent for {:.1} s", s.id, still as f64 / 1e9));
                self.lost.insert(s.key, now - still as f64 / 1e6);
            } else if !s.over() && still < SILENCE && s.latest.lock().unwrap().is_some() {
                if let Some(t) = self.lost.remove(&s.key) {
                    log(format!("source {} is back after {:.1} s", s.id, (now - t) / 1000.0));
                    *s.seed.lock().unwrap() = None;
                }
            }
        }
        let end = self.set.hold as f64 * 1000.0;
        let Some(i) = self.sources.iter().position(|s| s.over() && self.lost.get(&s.key).is_some_and(|t| now - t > end)) else { return };
        let s = self.sources.remove(i);
        self.lost.remove(&s.key);
        log(format!("source {} did not come back", s.id));
        self.m.panel = None;
        self.frozen = (!self.sources.is_empty()).then_some(None);
        let t = format!("{}{}", s.device.name, self.m.w.t(" は戻りませんでした。端末の「画面ミラーリング」で選び直すと映ります", " did not come back. Choose this PC again in Screen Mirroring"));
        self.toast(t, Tone::Info, None);
        if let Some(t) = self.m.toasts.last_mut() {
            t.until += 5000.0;
        }
        self.voices();
        self.awake();
    }

    /// 映している間は、画面を消さない。
    fn awake(&self) {
        let f = if self.sources.is_empty() { ES_CONTINUOUS } else { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED };
        unsafe { SetThreadExecutionState(f) };
    }

    /// 映るまでの間、いま何を待っているか。
    fn hint(&self) -> Option<Hint> {
        let now = ms();
        match self.m.phase {
            Phase::Connecting(_) => {
                let since = self.sources.first().map_or(0, |s| s.since);
                (now_ns() - since > 5_000_000_000).then_some(Hint::Slow)
            }
            Phase::Waiting => {
                let asked = self.net.as_ref().and_then(|n| n.mdns.as_ref()).map_or(0, |m| m.status.last.load(Relaxed));
                let age = (now_ns() - asked) as f64 / 1e9;
                if now - self.paired < 15_000.0 {
                    Some(Hint::Paired)
                } else if self.links.0 > 0 && now - self.links.1 > 1500.0 {
                    Some(Hint::Reached)
                } else if asked > self.heard.reached && (4.0..60.0).contains(&age) {
                    Some(Hint::Found)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// 受信の状態と窓の大きさを、画面と表示に反映する。
    fn sync(&mut self) {
        self.sync_size();
        let live = self.sources.iter().any(|s| s.picture().is_some());
        let phase = if live {
            Phase::Live
        } else if let Some(p) = &self.pin {
            Phase::Pin(p.clone())
        } else if let Some(s) = self.sources.first() {
            Phase::Connecting(s.device.name.clone())
        } else {
            Phase::Waiting
        };
        if phase != self.m.phase {
            self.m.phase = phase;
            self.dirty = true;
            if live {
                self.overlay.wake(-1e9);
            }
        }
        self.m.pin = self.pin.clone().filter(|_| live);
        let hint = self.hint();
        if hint != self.m.hint {
            log(format!("hint {hint:?}"));
            self.m.hint = hint;
            self.dirty = true;
        }
        let feeds: [Option<Feed>; 2] = std::array::from_fn(|i| {
            let s = self.sources.get(i)?;
            let d = self.device(i);
            let f = s.picture();
            let info = f.as_ref().map(|f| f.info);
            let n = info.map_or(0, |i| side(i.width as f32, i.height as f32));
            let codec = s.config.lock().unwrap().as_ref().map_or("", |c| c.codec.name());
            let old = self.m.feeds[i].as_ref().filter(|o| o.id == s.id);
            let base = old.cloned().unwrap_or(Feed {
                id: s.id,
                name: s.device.name.clone(),
                codec,
                size: (0, 0),
                fps: 0.0,
                shown: 0.0,
                skipped: 0,
                failed: 0,
                p50: 0.0,
                p95: 0.0,
                mbps: 0.0,
                audio_ms: 0,
                quiet: false,
                away: None,
                view: d.views[n],
                camera: false,
                volume: d.volume,
                muted: self.muted(i),
                delay_ms: d.delay_ms,
                paused: false,
                rect: None,
                thumb: None,
            });
            Some(Feed { codec, size: info.map_or((0, 0), |i| (i.width, i.height)), view: d.views[n], camera: d.camera[n], volume: d.volume, muted: self.muted(i), delay_ms: d.delay_ms, thumb: base.thumb.clone().filter(|_| self.m.panel == Some(i)), paused: !s.active.load(Relaxed), away: self.lost.get(&s.key).map(|t| (ms() - t) as f32 / 1000.0).filter(|t| *t >= AWAY), quiet: !s.over() && s.sound_open.load(Relaxed) && now_ns().saturating_sub(s.sound_at.load(Relaxed)) > 10_000_000_000, ..base })
        });
        self.m.feeds = feeds;
        self.m.undo = self.m.panel.and_then(|i| self.last_change(i)).is_some();
        let sz = |f: &Option<Feed>| f.as_ref().filter(|f| f.size.0 > 0).map(|f| f.view.size(f.size.0 as f32, f.size.1 as f32));
        let (a, b) = (sz(&self.m.feeds[0]), sz(&self.m.feeds[1]));
        let (w, h) = (self.px.0 as f32, self.px.1 as f32);
        let (ra, rb) = compose(w, h, self.m.arrange.into(), a, b, &self.m.wipe);
        for (f, r) in self.m.feeds.iter_mut().zip([ra, rb]) {
            if let Some(f) = f {
                f.rect = r;
            }
        }
        self.m.maximized = unsafe { IsZoomed(self.hwnd) }.as_bool();
        // 映像の縦横が変わったら、窓の形を合わせる
        let shape = match (a, b, self.m.arrange) {
            (Some(a), Some(b), receiver_core::settings::ArrangeKey::Side) => Some((a.0 / a.1 + b.0 / b.1, 1.0)),
            (Some(a), ..) => Some(a),
            (None, b, _) => b,
        };
        let shape = match self.set.shape {
            Shape::Fit => shape,
            Shape::Wide => shape.map(|_| (16.0, 9.0)),
            Shape::Free => None,
        };
        if let Some(f) = self.frozen.as_mut() {
            // 1 台が終わっても、残った映像の形が変わるまでは窓を動かさない
            let f = *f.get_or_insert(shape.unwrap_or_default());
            if shape != Some(f) {
                self.frozen = None;
            }
        }
        let shape = if self.frozen.is_some() { self.shape } else { shape };
        ASPECT.set(shape.map_or(0.0, |s| s.0 / s.1));
        // 切り抜きを直している間は、窓の形を変えない。押している所がずれないように、閉じてから合わせる
        let hold = self.m.panel.is_some() && self.shape.is_some();
        if !hold && shape.is_some() && self.shape.map(|s| s.0 / s.1) != shape.map(|s| s.0 / s.1) {
            let s = shape.unwrap();
            log(format!("shape {:.3}", s.0 / s.1));
            self.fit(s);
        }
        if !hold && (shape.is_some() || self.sources.is_empty()) {
            self.shape = shape;
        }
        let back = if live {
            match self.set.back {
                Back::Black => Backdrop::Black,
                Back::Blur => Backdrop::Blur,
                Back::Green => Backdrop::Color([0.0, 0.694, 0.251]),
            }
        } else {
            let c = self.paper().paper;
            Backdrop::Color([c.0, c.1, c.2])
        };
        let list = self.views();
        let soft = self.m.feeds.each_ref().map(|f| f.as_ref().is_some_and(|f| f.away.is_some()));
        let live = self.overlay.dragging();
        let changed = {
            let s = self.stage.scene.lock().unwrap();
            let ids = |l: &[Option<(Arc<Source>, Views)>; 2]| l.each_ref().map(|x| x.as_ref().map(|x| (x.0.id, x.1)));
            s.soft != soft || s.back != back || s.live != live || ids(&s.sources) != ids(&list) || s.wipe != self.m.wipe || s.arrange != self.m.arrange.into()
        };
        self.back = back;
        if self.resized {
            // 大きさが変わったときは、部品の絵と一緒に 1 回で出す
            self.dirty = true;
            self.drawn = 0.0;
        } else if changed {
            self.show(None);
            self.dirty = true;
        }
    }

    /// 映像の配置と、部品の絵(渡したとき)を表示側へ送る。
    fn show(&mut self, ui: Option<Option<Arc<crate::gfx::Target>>>) {
        let (list, live) = (self.views(), self.overlay.dragging());
        let soft = self.m.feeds.each_ref().map(|f| f.as_ref().is_some_and(|f| f.away.is_some()));
        let (size, arrange, wipe, back) = (self.px, self.m.arrange, self.m.wipe, self.back);
        let f = |s: &mut Scene| {
            s.size = size;
            s.back = back;
            s.arrange = arrange.into();
            s.wipe = wipe;
            s.sources = list;
            s.soft = soft;
            s.live = live;
            if let Some(u) = ui {
                s.ui = u;
            }
        };
        if std::mem::take(&mut self.resized) {
            self.stage.settle(f);
        } else {
            self.stage.update(f);
        }
    }

    fn take_size(&mut self, px: (u32, u32)) {
        if px != self.px {
            self.px = px;
            self.resized = true;
            self.dirty = true;
            self.drawn = 0.0;
        }
    }

    /// 窓を映像の形に合わせる。中心と面積を保ち、画面からはみ出させない。
    fn fit(&mut self, s: (f32, f32)) {
        if self.m.full || unsafe { IsZoomed(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() } {
            return;
        }
        unsafe {
            let mut r = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut r);
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
            let wa = mi.rcWork;
            let (aw, ah) = ((wa.right - wa.left) as f32, (wa.bottom - wa.top) as f32);
            let (w, h) = window_size(self.area, s.0, s.1, (aw * 0.96, ah * 0.96), 160.0 * self.dpi);
            let (cx, cy) = ((r.left + r.right) as f32 / 2.0, (r.top + r.bottom) as f32 / 2.0);
            let (mut x, mut y) = (cx - w / 2.0, cy - h / 2.0);
            if self.o.test.is_none() {
                x = x.clamp(wa.left as f32, (wa.right as f32 - w).max(wa.left as f32));
                y = y.clamp(wa.top as f32, (wa.bottom as f32 - h).max(wa.top as f32));
            }
            let from = [r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32];
            self.glide = Some(Glide { from, to: [x.round(), y.round(), w, h], start: if self.ui.still { 0.0 } else { ms() } });
        }
    }

    fn glide(&mut self) {
        let Some(g) = &self.glide else { return };
        let k = ((ms() - g.start) / GLIDE).clamp(0.0, 1.0) as f32;
        let e = 1.0 - (1.0 - k).powi(4);
        let v: [f32; 4] = std::array::from_fn(|i| (g.from[i] + (g.to[i] - g.from[i]) * e).round());
        let _ = unsafe { SetWindowPos(self.hwnd, None, v[0] as i32, v[1] as i32, v[2] as i32, v[3] as i32, SWP_NOZORDER | SWP_NOACTIVATE) };
        if k >= 1.0 || MODAL.get() {
            self.glide = None;
        }
        self.sync_size();
    }
    fn sync_size(&mut self) {
        let mut r = RECT::default();
        let min = unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
            IsIconic(self.hwnd).as_bool()
        };
        if !min && r.right > 0 && r.bottom > 0 {
            self.take_size((r.right as u32, r.bottom as u32));
        }
    }

    fn draw(&mut self) {
        let now = ms();
        self.drawn = now;
        self.draws.0 += 1;
        self.dirty = false;
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                self.draw_at = None;
                return;
            }
        }
        let dips = (self.px.0 as f32 / self.dpi, self.px.1 as f32 / self.dpi);
        let scale = self.dpi * Overlay::zoom(&self.m, dips);
        if self.ui.p.scale != scale {
            // 拡大率が変わっても、指している所は変わらない
            let k = self.ui.p.scale / scale;
            let a = &mut self.ui.input.at;
            *a = (a.0 * k, a.1 * k);
        }
        let live = self.m.phase == Phase::Live;
        self.page.input = self.ui.input.clone();
        if live {
            self.page.input.keys.clear();
        } else {
            self.ui.input.keys.clear();
        }
        let paper = self.paper();
        let clear = Color(0.0, 0.0, 0.0, 0.0);
        let (ov, m) = (&mut self.overlay, &self.m);
        ov.begin(&self.ui, m, now);
        let mut next: Option<f64> = None;
        for (page, ui) in [(true, &mut self.page), (false, &mut self.ui)] {
            // 出す物がない側は描かない
            if if page { !ov.page_wanted(m) } else { m.exposed } {
                if page {
                    ov.page_visible = false;
                }
                continue;
            }
            if let Err(e) = ui.p.resize(self.px, scale) {
                log(format!("overlay resize: {:08x}", e.code().0));
            }
            ui.begin(now);
            let r = ui.paint(clear, 0, |ui| if page { ov.page(ui, m, &paper) } else { ov.over(ui, m) });
            match r {
                Ok(n) => next = [next, n].into_iter().flatten().reduce(f64::min),
                Err(e) => {
                    log(format!("overlay draw: {:08x}", e.code().0));
                    next = Some(now + 1000.0);
                }
            }
        }
        // 重ねた窓を描かないときも、押した状態は片付ける
        self.ui.p.scale = scale;
        if m.exposed {
            self.ui.cursor = Cursor::Arrow;
        }
        let busy = if live { self.ui.active != 0 } else { self.page.active != 0 || self.ui.active != 0 };
        ov.drag_window(&self.ui, m, busy);
        CURSOR.set(if live || self.ui.cursor != Cursor::Arrow { self.ui.cursor } else { self.page.cursor });
        self.ui.end_input();
        self.page.end_input();
        self.draw_at = next;

        let on = self.overlay.page_visible;
        if on || self.page_on || self.resized {
            let t = self.page.p.image().filter(|_| on).cloned();
            self.show(Some(t));
        }
        self.page_on = on;
        // 本体が止まるまでは出さない。出すときは、位置を合わせてから
        if let Some(h) = self.over {
            let rest = MOVED.get() + REST - ms();
            let on = self.overlay.visible && rest <= 0.0 && !MODAL.get() && self.glide.is_none() && !unsafe { IsIconic(self.hwnd) }.as_bool();
            let now_on = unsafe { IsWindowVisible(h) }.as_bool();
            if on && !now_on {
                unsafe {
                    follow(self.hwnd);
                    let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                }
            } else if !on && now_on {
                let _ = unsafe { ShowWindow(h, SW_HIDE) };
            }
            if self.overlay.visible && !on {
                let t = now + rest.max(8.0);
                self.draw_at = Some(self.draw_at.map_or(t, |a| a.min(t)));
            }
            self.over_on = on;
        }
        for c in std::mem::take(&mut self.overlay.cmds) {
            self.run(c);
        }
    }

    fn run(&mut self, c: Cmd) {
        self.dirty = true;
        match c {
            Cmd::Do(a) => self.act(a),
            Cmd::Volume(i, v) => {
                self.edit(i, |d| {
                    d.volume = v;
                    d.muted = Some(v <= 0.0);
                });
                self.voices();
            }
            Cmd::Mute(i) => {
                let m = self.muted(i);
                self.edit(i, |d| {
                    d.muted = Some(!m);
                    if m && d.volume <= 0.0 {
                        d.volume = 0.5;
                    }
                });
                self.voices();
                self.save();
            }
            Cmd::Open(p) => {
                let p = wide(&p.to_string_lossy());
                if self.o.test.is_none() {
                    unsafe { ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), None, None, SW_SHOWNORMAL) };
                }
            }
            Cmd::OpenLog => self.run(Cmd::Open(self.o.dir.clone())),
            Cmd::Minimize => {
                let _ = unsafe { ShowWindow(self.hwnd, SW_MINIMIZE) };
            }
            Cmd::Maximize => {
                let z = unsafe { IsZoomed(self.hwnd) }.as_bool();
                if self.o.test.is_some() {
                    return self.zoom_aside(!z);
                }
                let _ = unsafe { ShowWindow(self.hwnd, if z { SW_RESTORE } else { SW_MAXIMIZE }) };
            }
            Cmd::Close => self.quit = true,
            Cmd::Drag => unsafe {
                self.ui.input.down = false;
                self.ui.active = 0;
                let _ = ReleaseCapture();
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                let l = (p.x as u16 as isize) | (p.y as u16 as isize) << 16;
                let _ = PostMessageW(Some(self.hwnd), WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(l));
            },
            Cmd::Disconnect(i) => {
                if let (Some(n), Some(s)) = (&self.net, self.sources.get(i)) {
                    n.server.disconnect(s.id);
                }
            }
            Cmd::CancelPin => {
                self.pin = None;
                if let Some(n) = &self.net {
                    n.server.cancel_pin();
                }
            }
            Cmd::Arrange(a) => {
                self.set.arrange = a;
                self.m.arrange = a;
                self.save();
            }
            Cmd::Wipe(w) => self.m.wipe = w,
            Cmd::WipeDone => {
                self.m.wipe = self.m.wipe.snapped();
                self.set.wipe = self.m.wipe;
                self.save();
            }
            Cmd::Delay(i, ms) => {
                self.edit(i, |d| d.delay_ms = ms);
                self.voices();
            }
            Cmd::View(i, v, first) => self.reframe(i, first, |d, n| {
                let crop = v.source_crop();
                let moved = crop.iter().zip(d.views[n].source_crop()).any(|(a, b)| (a - b).abs() > 1e-5);
                d.views[n] = v;
                if d.camera[n] && moved {
                    // 直した範囲を覚え、次に「カメラの操作部を隠す」を押したときに使う
                    d.camera[n] = v.crop != [0.0; 4];
                    if d.camera[n] {
                        d.camera_crop[n] = Some(crop);
                    }
                }
            }),
            Cmd::ViewDone => self.save(),
            Cmd::Camera(i) => {
                let on = !self.m.feeds[i].as_ref().is_some_and(|f| f.camera);
                self.reframe(i, true, |d, n| {
                    d.camera[n] = on;
                    let c = if on { d.camera_crop[n].unwrap_or(camera_crop(n)) } else { [0.0; 4] };
                    d.views[n] = d.views[n].with_source_crop(c).sane();
                });
                self.save();
                if self.m.panel.is_none() {
                    let w = self.m.w;
                    let (s, b, c) = if on {
                        (w.t("カメラの操作部を隠しました", "Camera controls hidden"), w.t("範囲を直す", "Adjust"), Cmd::Panel(Some(i)))
                    } else {
                        (w.t("映像全体を表示しました", "Showing the whole screen"), w.t("元に戻す", "Undo"), Cmd::Undo(i))
                    };
                    self.toast(s.into(), Tone::Info, Some((b.into(), c)));
                }
            }
            Cmd::Undo(i) => {
                if let Some(n) = self.last_change(i) {
                    let b = self.undo.remove(n);
                    let d = self.set.devices.entry(b.key).or_default();
                    d.views[b.side] = b.view;
                    d.camera[b.side] = b.camera;
                    d.camera_crop[b.side] = b.crop;
                    self.save();
                }
            }
            Cmd::ShowSub => {
                self.m.wipe.hidden = false;
                self.m.toasts.retain(|t| !matches!(t.action, Some((_, Cmd::ShowSub))));
                if self.m.arrange == ArrangeKey::Single {
                    self.run(Cmd::Arrange(ArrangeKey::Wipe));
                }
            }
            Cmd::Panel(p) => self.m.panel = p.filter(|i| *i < self.sources.len()),
        }
    }

    /// この端末の、いまの向きで行った最後の変更。
    fn last_change(&self, i: usize) -> Option<usize> {
        let (k, n) = (safe(&self.sources.get(i)?.device.id), self.side(i));
        self.undo.iter().rposition(|b| b.key == k && b.side == n)
    }

    fn act(&mut self, a: Action) {
        log(format!("action {}", a.key()));
        match a {
            Action::Fullscreen if self.m.phase == Phase::Live || self.m.full => self.fullscreen(),
            Action::Topmost => {
                self.topmost(!self.m.topmost);
                self.set.topmost = self.m.topmost;
                self.save();
            }
            Action::Mute => self.run(Cmd::Mute(0)),
            Action::VolumeUp | Action::VolumeDown if !self.sources.is_empty() => {
                let v = self.device(0).volume + if a == Action::VolumeUp { 0.05 } else { -0.05 };
                self.run(Cmd::Volume(0, v.clamp(0.0, 1.0)));
                self.overlay.wake(ms());
            }
            Action::Stats => {
                self.m.stats = !self.m.stats;
                self.set.stats = self.m.stats;
                self.stats_at = 0.0;
                self.save();
            }
            Action::Swap if self.sources.len() == 2 => {
                self.sources.swap(0, 1);
                self.m.feeds.swap(0, 1);
                self.last.swap(0, 1);
                self.edit(0, |d| d.main = true);
                self.edit(1, |d| d.main = false);
                self.voices();
                self.save();
            }
            Action::HideWipe if self.m.unseen().is_some() => self.run(Cmd::ShowSub),
            Action::HideWipe if self.sources.len() == 2 && self.m.arrange == ArrangeKey::Wipe => {
                self.m.wipe.hidden = true;
                if self.m.panel == Some(1) {
                    self.m.panel = None;
                }
                let w = self.m.w;
                let s = w.t("小さい映像を隠しました。下の操作部からも戻せます", "Small screen hidden. You can bring it back from the bottom bar");
                self.toast(s.into(), Tone::Info, Some((w.t("元に戻す", "Undo").into(), Cmd::ShowSub)));
            }
            Action::Crop if self.m.phase == Phase::Live => {
                let p = if self.m.panel.is_some() { None } else { Some(self.under().unwrap_or(0)) };
                self.run(Cmd::Panel(p));
            }
            Action::Camera if self.m.phase == Phase::Live => {
                // 手元を映すのは、ふつう小さい方。大きい方は、欄を開いて選ぶ
                let i = self.m.panel.unwrap_or(self.sources.len().min(2) - 1);
                self.run(Cmd::Camera(i));
            }
            Action::Rotate if self.m.phase == Phase::Live => {
                let i = self.m.panel.or(self.under()).unwrap_or(0);
                self.reframe(i, true, |d, n| d.views[n] = d.views[n].turned());
                self.save();
            }
            _ => {}
        }
    }

    /// 試験での最大化。普通に頼むと、Windows が所有者の画面へ窓を移して手前に出してしまう。
    /// 画面の外に置いたまま、最大化の印と大きさだけを同じにする。
    fn zoom_aside(&mut self, on: bool) {
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
            let max = WS_MAXIMIZE.0 as isize;
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTOPRIMARY), &mut mi);
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, if on { style | max } else { style & !max });
            let (w, h) = (mi.rcWork.right - mi.rcWork.left, mi.rcWork.bottom - mi.rcWork.top);
            let (w, h) = if on { (w, h) } else { (1100, 640) };
            let _ = SetWindowPos(self.hwnd, None, 20000, 20000, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        }
    }

    fn fullscreen(&mut self) {
        unsafe {
            self.glide = None;
            let style = WINDOW_STYLE(GetWindowLongPtrW(self.hwnd, GWL_STYLE) as u32);
            if let Some(p) = self.before.take() {
                FULL.set(false);
                self.m.full = false;
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, (style | WS_OVERLAPPEDWINDOW).0 as isize);
                let _ = SetWindowPlacement(self.hwnd, &p);
                let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
                self.sync_size();
                // 全画面の間に端末を回していたら、いまの向きに合わせる
                let a = self.px.0 as f32 / self.px.1 as f32;
                if let Some(s) = self.shape.filter(|s| (s.0 / s.1 - a).abs() > 0.02) {
                    self.fit(s);
                }
            } else {
                let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(self.hwnd, &mut p);
                self.before = Some(p);
                FULL.set(true);
                self.m.full = true;
                let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
                let mut r = mi.rcMonitor;
                if self.o.test.is_some() {
                    // 試験では、所有者の画面を覆わない
                    r = RECT { left: 20000, top: 20000, right: 20000 + r.right - r.left, bottom: 20000 + r.bottom - r.top };
                }
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, WINDOW_STYLE(style.0 & !WS_OVERLAPPEDWINDOW.0).0 as isize);
                let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
                self.sync_size();
            }
        }
    }

    /// 計測の表示と記録。
    fn measure(&mut self, now: f64) {
        let write = now >= self.log_at;
        if write {
            self.log_at = now + if self.sources.is_empty() { 60_000.0 } else { 10_000.0 };
            self.seat();
            self.save();
            if let Some(m) = self.net.as_ref().and_then(|n| n.mdns.as_ref()).filter(|_| self.sources.is_empty()) {
                log(format!("waiting: mdns queries heard={} for us={}", m.status.heard.load(Relaxed), m.status.asked.load(Relaxed)));
            }
        }
        self.stats_at = now;
        for (i, s) in self.sources.iter().enumerate().take(2) {
            let t = now_ns();
            let st = &s.stats;
            let cur = Last { id: s.id, at: t, received: st.received.load(Relaxed), shown: st.shown.load(Relaxed), bytes: st.bytes.load(Relaxed) };
            let old = self.last[i];
            // 表示と記録が続けて来たときは、短すぎる区間で割らない
            let fresh = old.id != s.id || t - old.at >= 400_000_000;
            if fresh {
                self.last[i] = cur;
            }
            let Some(f) = self.m.feeds[i].as_mut() else { continue };
            if fresh && old.id == s.id {
                let dt = (t - old.at) as f32 / 1e9;
                f.fps = (cur.received - old.received) as f32 / dt;
                f.shown = (cur.shown - old.shown) as f32 / dt;
                f.mbps = (cur.bytes - old.bytes) as f32 * 8.0 / dt / 1e6;
            }
            let mut v: Vec<u32> = st.times.lock().unwrap().iter().map(|x| x.1).collect();
            v.sort_unstable();
            let q = |p: f32| v.get((v.len() as f32 * p) as usize).map_or(0.0, |x| *x as f32 / 1e6);
            (f.p50, f.p95) = (q(0.5), q(0.95));
            (f.skipped, f.failed) = (st.skipped.load(Relaxed), st.failed.load(Relaxed));
            f.audio_ms = s.voice.latency.load(Relaxed);
            if write {
                let rtt = s.clock.lock().unwrap().as_ref().map_or(0.0, |c| c.rtt_ns() as f64 / 1e6);
                log(format!(
                    "stats #{} {} {}x{} received {:.1} shown {:.1} fps, dropped {} failed {}, p50 {:.1} p95 {:.1} max {:.1} ms, {:.1} Mbps, audio {} ms peak {:.3} underruns {} lost {}, rtt {rtt:.1} ms; {}; sound {}",
                    s.id, f.codec, f.size.0, f.size.1, f.fps, f.shown, f.skipped, f.failed, f.p50, f.p95, q(0.9999), f.mbps, f.audio_ms, s.voice.peak(), s.voice.underruns.load(Relaxed), st.audio_lost.load(Relaxed), st.pace.lock().unwrap().take(), s.voice.flow()
                ));
            }
        }
        self.dirty |= self.m.stats;
    }

    /// 試験の操作。実際の窓への入力と同じ道を通す。
    fn scripted(&mut self, c: &str) {
        let mut p = c.split(' ');
        let name = p.next().unwrap_or("");
        let n: Vec<i32> = p.clone().filter_map(|v| v.parse().ok()).collect();
        let l = |n: &[i32]| LPARAM((n[0] as u16 as isize) | (n[1] as u16 as isize) << 16);
        let send = |m: u32, l: LPARAM| unsafe {
            let _ = PostMessageW(Some(self.hwnd), m, WPARAM(0), l);
        };
        match name {
            "move" => send(WM_MOUSEMOVE, l(&n)),
            "click" => {
                send(WM_MOUSEMOVE, l(&n));
                send(WM_LBUTTONDOWN, l(&n));
                send(WM_LBUTTONUP, l(&n));
            }
            "down" => send(WM_LBUTTONDOWN, l(&n)),
            "up" => send(WM_LBUTTONUP, l(&n)),
            "double" => {
                send(WM_LBUTTONDBLCLK, l(&n));
                send(WM_LBUTTONUP, l(&n));
            }
            "size" => {
                let _ = unsafe { SetWindowPos(self.hwnd, None, 0, 0, n[0], n[1], SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
            }
            "place" => {
                let _ = unsafe { SetWindowPos(self.hwnd, None, n[0], n[1], n[2], n[3], SWP_NOZORDER | SWP_NOACTIVATE) };
            }
            "dpi" => {
                // 別の倍率の画面へ移ったときと同じく、倍率と大きさを一緒に変える
                let k = n[0] as f32 / 96.0 / self.dpi;
                self.dpi = n[0] as f32 / 96.0;
                let _ = unsafe { SetWindowPos(self.hwnd, None, 0, 0, (self.px.0 as f32 * k) as i32, (self.px.1 as f32 * k) as i32, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
            }
            "wave" => {
                // 掴んで動かし、続けて大きさを変えたときの並び。本物と同じ通知の中で描かせる
                let h = self.hwnd.0 as isize;
                let secs = n[0] as f64;
                std::thread::spawn(move || unsafe {
                    let h = HWND(h as *mut _);
                    let t = std::time::Instant::now();
                    while t.elapsed().as_secs_f64() < secs {
                        let k = t.elapsed().as_secs_f64();
                        let (x, y) = (20000 + ((k * 3.0).sin() * 300.0) as i32, 20000 + ((k * 2.3).cos() * 200.0) as i32);
                        let grow = k > secs / 2.0;
                        let (w, hh) = if grow { (1000 + ((k * 4.0).sin() * 320.0) as i32, 600 + ((k * 3.1).sin() * 180.0) as i32) } else { (1000, 600) };
                        let _ = SetWindowPos(h, None, x, y, w, hh, SWP_NOZORDER | SWP_NOACTIVATE | if grow { Default::default() } else { SWP_NOSIZE });
                        std::thread::sleep(std::time::Duration::from_millis(7));
                    }
                });
            }
            "max" => self.run(Cmd::Maximize),
            "min" | "restore" => unsafe {
                // 小さくした窓の札が画面の隅に出ないよう、先に見えなくしておく
                let min = name == "min";
                let cloak = |on: bool| {
                    let v = windows::core::BOOL::from(on);
                    for h in [self.hwnd, HWND(OVER.get() as *mut _)] {
                        let _ = DwmSetWindowAttribute(h, DWMWA_CLOAK, &v as *const _ as *const _, 4);
                    }
                };
                if min {
                    cloak(true);
                }
                let _ = ShowWindow(self.hwnd, if min { SW_SHOWMINNOACTIVE } else { SW_SHOWNOACTIVATE });
                if !min {
                    cloak(false);
                }
            },
            "key" | "ime" => {
                // 日本語入力がオンのときは、番号が置き換わって届く。場所の番号だけが頼りになる
                let c = n.first().map_or_else(|| p.next().and_then(|s| s.bytes().next()).unwrap_or(0) as u32, |v| *v as u32);
                let scan = unsafe { MapVirtualKeyW(c, MAPVK_VK_TO_VSC) };
                let code = if name == "ime" { VK_PROCESSKEY.0 as usize } else { c as usize };
                let _ = unsafe { PostMessageW(Some(self.hwnd), WM_KEYDOWN, WPARAM(code), LPARAM((scan << 16 | 1) as isize)) };
            }
            "right" => send(WM_RBUTTONUP, l(&n)),
            "wheel" => {
                let _ = unsafe { PostMessageW(Some(self.hwnd), WM_MOUSEWHEEL, WPARAM(((n[0] * 120) as u16 as usize) << 16), LPARAM(0)) };
            }
            "back" => self.set.back = p.next().and_then(|s| s.parse().ok()).unwrap_or_default(),
            "shape" => self.set.shape = p.next().and_then(|s| s.parse().ok()).unwrap_or_default(),
            "still" => {
                let scene = self.stage.scene.lock().unwrap().clone();
                let r = crate::shot::take(&self.desk.gpu, &scene).and_then(|i| crate::shot::save(&i, &self.o.dir.join("still.png")));
                log(format!("still: {}", r.is_ok()));
            }
            "mix" => {
                let scene = self.stage.scene.lock().unwrap().clone();
                let size = crate::record::output_size(&scene, false);
                let r = crate::record::Mixed::start(self.desk.gpu.clone(), self.o.dir.join("mix.mp4"), scene, size, 60);
                let s = n[0] as u64;
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(s));
                    log(format!("mix {size:?}: {}", r.finish()));
                });
            }
            "snap" => self.snap(p.next().unwrap_or("snap")),
            "pin" => {
                // 送信側の試験に番号を渡す。普段は書き出さない
                let _ = std::fs::write(self.o.dir.join("pin.txt"), self.pin.clone().unwrap_or_default());
            }
            "net" => crate::net::describe(&self.set.adapter, &self.profile.read().unwrap()),
            "info" => unsafe {
                let mut r = RECT::default();
                let _ = GetWindowRect(self.hwnd, &mut r);
                let c = POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 };
                let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) as u32;
                log(format!(
                    "window {}x{} client {:?} arrange={:?} hidden={} panel={:?} ime={} views={:?} full={} topmost={} overlay={} draws={:?} next={:?} hit={} muted={} volume={:.2} phase={:?}",
                    r.right - r.left,
                    r.bottom - r.top,
                    self.px,
                    self.m.arrange,
                    self.m.wipe.hidden,
                    self.m.panel,
                    !windows::Win32::UI::Input::Ime::ImmGetContext(self.hwnd).is_invalid(),
                    self.m.feeds.each_ref().map(|f| f.as_ref().map(|f| (f.view.crop, f.view.turns, f.view.mirror, f.camera))),
                    self.m.full,
                    ex & WS_EX_TOPMOST.0 != 0,
                    self.over_on,
                    self.draws,
                    self.draw_at.map(|t| (t - ms()) as i32),
                    WindowFromPoint(c) == self.hwnd,
                    self.muted(0),
                    self.device(0).volume,
                    std::mem::discriminant(&self.m.phase)
                ));
            },
            _ => {
                if let Some(a) = Action::ALL.iter().find(|a| a.key() == name) {
                    self.run(Cmd::Do(*a));
                }
            }
        }
    }

    /// 表示中の合成と重ねた画面を、そのまま 1 枚の PNG にする。
    fn snap(&mut self, name: &str) {
        let scene = self.stage.scene.lock().unwrap().clone();
        let frames = scene.frames();
        let gpu = self.desk.gpu.clone();
        let (w, h) = self.px;
        let r = (|| -> windows::core::Result<()> {
            let t = gpu.target(w, h, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM)?;
            let comp = crate::gfx::Compositor::new(&gpu)?;
            let layers = scene.layers(&frames, scene.views(&frames), [None, None], (w as f32, h as f32), |r| r.map(|r| r.map(|r| (r, 1.0))));
            // 本体の窓に出している絵。重ねた窓の部品は入らない
            comp.draw(&gpu, &t.rtv, w as f32, h as f32, scene.back, &layers, scene.ui.as_deref());
            let (w, h, mut px) = self.ui.p.read(&t)?;
            px.chunks_exact_mut(4).for_each(|q| q[3] = 255);
            crate::shot::save(&crate::shot::Image { w, h, px }, &self.o.dir.join(format!("{name}.png")))
        })();
        log(format!("snap {name}: {}", r.is_ok()));
        self.dirty = true;
    }
}

/// 動作を確かめた操作。画面とショートカットの両方で、ここにあるものだけを使えるようにする。
pub const READY: &[Action] = &[Action::Fullscreen, Action::Topmost, Action::Mute, Action::VolumeUp, Action::VolumeDown, Action::Stats, Action::Swap, Action::HideWipe, Action::Rotate, Action::Crop, Action::Camera];

fn safe(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric()).take(40).collect()
}
