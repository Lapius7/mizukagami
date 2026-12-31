//! 窓と、受信・表示・画面をつなぐところ。

use crate::audio::SILENT;
use crate::gfx::{Backdrop, Gpu};
use crate::net::{Fail, Net};
use crate::source::{Port, Source};
use crate::stage::{Scene, Stage};
use crate::side::Which;
use crate::ui::deck::Deck;
use crate::ui::kit::*;
use crate::ui::model::*;
use crate::ui::overlay::Overlay;
use crate::ui::paint::*;
use crate::ui::prefs::key_name;
use crate::util::*;
use receiver_core::airplay::Profile;
use receiver_core::brand;
use receiver_core::clock::now_ns;
use receiver_core::motion;
use receiver_core::layout::{camera_crop, compose, side, window_size, Rect, View, Views};
use receiver_core::pairing::Identity;
use receiver_core::server::{Closed, DeviceInfo, Host, Sink, SourceId, Step};
use receiver_core::settings::{safe, Action, ArrangeKey, Back, Buffer, Device, Key, Lang, Pin, Quality, Scaling, Settings, Shape, Store, Tab};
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

mod dock;
mod look;
mod rec;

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
    /// 優先度を上げない。上げたときとの比べ用。
    pub calm: bool,
    /// 二重起動の確認を、この名前で行う。
    pub one: Option<String>,
    /// `秒:操作` の並び。
    pub script: Vec<(f64, String)>,
    /// Windows と一緒に起動した。通知領域で待つ設定なら、窓を出さない。
    pub background: bool,
}

const WM_NOTE: u32 = WM_APP + 1;
const WM_NET: u32 = WM_APP + 2;
const WM_SHOW: u32 = WM_APP + 3;
/// 別の版から、閉じるように頼まれた。
const WM_LEAVE: u32 = WM_APP + 4;
const CLASS: PCWSTR = w!("MizukagamiMain");
/// 試験用の窓。使っている最中のアプリと取り違えないよう、別の名前にする。
const CLASS_TEST: PCWSTR = w!("MizukagamiTest");

pub enum Ev {
    Move(i32, i32),
    Leave,
    Down(i32, i32),
    Up(i32, i32),
    Double(i32, i32),
    Right(i32, i32),
    Wheel(f32),
    Key(u16),
    Char(u16),
    Resized,
    Dpi,
    Theme,
    Close,
    Quit,
    Note,
    Net,
    /// 通知領域の印を押した。`true` はメニュー。
    Tray(bool),
    /// 通知領域が作り直された。
    TrayGone,
}

enum Note {
    Pin(Option<String>),
    Trust([u8; 32], String),
    /// この鍵の端末が、映すのを終えた。
    Ended([u8; 32]),
    Open(Arc<Source>),
    Step(Step),
    Saved(rec::Saved),
    /// 静止画を撮り終えた。保存はこれから。
    Took(Arc<crate::gfx::Target>),
    Outputs(Vec<(String, String)>),
    Folder(PathBuf),
    Image(PathBuf),
    /// 余白に敷く画像を読み終えた。
    Photo(String, Option<Arc<crate::gfx::Target>>),
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) };
    static ASIDE: RefCell<VecDeque<(Which, Ev)>> = const { RefCell::new(VecDeque::new()) };
    static ASPECT: Cell<f32> = const { Cell::new(0.0) };
    static FULL: Cell<bool> = const { Cell::new(false) };
    static CURSOR: Cell<Cursor> = const { Cell::new(Cursor::Arrow) };
    static MODAL: Cell<bool> = const { Cell::new(false) };
    static TEST: Cell<bool> = const { Cell::new(false) };
    /// 映像の上に出す物を描く、取り込みから外した窓。
    static OVER: Cell<isize> = const { Cell::new(0) };
    /// 本体の窓が最後に動いた時刻。
    static MOVED: Cell<f64> = const { Cell::new(-1e9) };
    /// 本体に添えた操作パネル(窓、左側か)。
    static BESIDE: Cell<Option<(isize, bool)>> = const { Cell::new(None) };
    /// 本体の窓で文字を入力している。
    static TYPING: Cell<bool> = const { Cell::new(false) };
    static TASKBAR: Cell<u32> = const { Cell::new(0) };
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
    fn ended(&self, key: &[u8; 32]) {
        self.send(Note::Ended(*key));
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
pub fn pump() {
    let _ = APP.try_with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(a) = a.as_mut() {
                a.pump();
            }
        }
    });
}
/// 本体のほかの窓に届いた操作。
pub fn push_side(w: Which, e: Ev) {
    let _ = ASIDE.try_with(|q| q.borrow_mut().push_back((w, e)));
}

/// 利用者の画面の中か。
fn on_screen(r: &RECT) -> bool {
    let m = |i| unsafe { GetSystemMetrics(i) };
    let (x, y) = (m(SM_XVIRTUALSCREEN), m(SM_YVIRTUALSCREEN));
    r.right > r.left && r.bottom > r.top && r.right > x && r.bottom > y && r.left < x + m(SM_CXVIRTUALSCREEN) && r.top < y + m(SM_CYVIRTUALSCREEN)
}
/// 試験の窓が利用者の画面に入る前に、その場で終わる。
pub fn guard(r: &RECT) {
    if TEST.get() && on_screen(r) {
        log(format!("test window would enter the screen: {},{} {}x{}", r.left, r.top, r.right - r.left, r.bottom - r.top));
        std::process::exit(9);
    }
}
/// 試験の間、窓が画面に入っていないか、手前に出ていないかを見張る。
fn watchman() {
    unsafe extern "system" fn each(h: HWND, _: LPARAM) -> windows::core::BOOL {
        let (mut pid, mut r, mut hid) = (0, RECT::default(), 0u32);
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid != windows::Win32::System::Threading::GetCurrentProcessId() || !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
            return true.into();
        }
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut hid as *mut _ as *mut _, 4);
        let _ = GetWindowRect(h, &mut r);
        if hid == 0 && on_screen(&r) || GetForegroundWindow() == h {
            log(format!("test window on screen or in front: {},{} {}x{}", r.left, r.top, r.right - r.left, r.bottom - r.top));
            std::process::exit(9);
        }
        true.into()
    }
    std::thread::spawn(|| {
        // CPU を測るときに、試験でしか動かないこの分を除けるようにする
        log(format!("watchman thread {}", unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }));
        loop {
            let _ = unsafe { EnumWindows(Some(each), LPARAM(0)) };
            std::thread::sleep(std::time::Duration::from_millis(10));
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
        let (x, y) = if p.flags.0 & SWP_NOMOVE.0 == 0 { (p.x, p.y) } else { (r.left, r.top) };
        let (w, h) = if p.flags.0 & SWP_NOSIZE.0 == 0 { (p.cx, p.cy) } else { (r.right - r.left, r.bottom - r.top) };
        guard(&RECT { left: x, top: y, right: x + w, bottom: y + h });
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
            dock::follow_beside(h);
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
            crate::side::cursor(CURSOR.get());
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
        // 変換中のキーは IME が使う
        WM_KEYDOWN if TYPING.get() && wp.0 as u16 == VK_PROCESSKEY.0 => {}
        // Alt を使う割り当てで、警告音を鳴らさない
        WM_SYSCHAR if wp.0 != 0x20 => return zero,
        WM_CHAR => {
            push(Ev::Char(wp.0 as u16));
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
            } else if !IsWindowVisible(h).as_bool() {
                push(Ev::Tray(false));
            }
            let _ = SetForegroundWindow(h);
            return zero;
        }
        WM_LEAVE => {
            push(Ev::Quit);
            return zero;
        }
        crate::side::WM_TRAY => {
            match l.0 as u32 & 0xffff {
                WM_LBUTTONUP => push(Ev::Tray(false)),
                WM_RBUTTONUP | WM_CONTEXTMENU => push(Ev::Tray(true)),
                _ => {}
            }
            return zero;
        }
        // Windows を終わらせるときは、録画を閉じるまで待ってもらう
        WM_ENDSESSION if wp.0 != 0 => {
            let _ = APP.try_with(|a| {
                if let Ok(mut a) = a.try_borrow_mut() {
                    if let Some(a) = a.as_mut() {
                        a.record_stop(true);
                        a.write();
                    }
                }
            });
            return zero;
        }
        m if m != 0 && m == TASKBAR.get() => push(Ev::TrayGone),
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

/// 計測の間隔。
const EVERY: f64 = 1000.0;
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

type PicKey = (u32, u64, View, u32, u32, [f32; 5]);

/// 操作パネルに出す、映像の小さな絵。
/// 描く装置と使う装置が違うので、2 枚を交互に使い、前の回に描き終えた方を見せる。
#[derive(Default)]
struct Thumb {
    shown: Option<Arc<crate::gfx::Target>>,
    drawn: Option<Arc<crate::gfx::Target>>,
    key: Option<PicKey>,
    ready: bool,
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
    /// 音が届かないと知らせた端末。
    told: Vec<u32>,
    /// 音のためにつなぎ直している端末、切った接続、その案内。
    retry: Option<(u64, u32, u64)>,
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
    /// ワイプから手を離したときの速さ。
    fling: [f32; 2],
    toast_id: u64,
    /// 切れた端末と、最後に何か届いた時刻。
    lost: HashMap<u64, f64>,
    /// 1 台が終わった後の、残った映像の形。窓を急に変えないために使う。
    frozen: Option<Option<(f32, f32)>>,
    undo: Vec<Before>,
    /// 端末ごとの、(いまの見せ方, 切り抜く前)の絵。
    pics: [[Thumb; 2]; 2],
    comp: Option<crate::gfx::Compositor>,
    quit: bool,
    start: f64,
    /// 操作パネルの中身と、出している形、別の窓にしたときの窓。
    deck: Deck,
    seat: dock::Seat,
    side: Option<crate::side::Pane>,
    front: bool,
    prefs: Option<dock::Set>,
    page_was: crate::ui::prefs::Page,
    /// 本体のほかの窓も描き直す。
    news: bool,
    write_at: Option<f64>,
    /// プロファイルから変わったかを、確かめ直す。
    check: bool,
    /// プロファイルを手で選んだ。すべての端末が切れるまで、勝手に変えない。
    manual: bool,
    trash: Option<(usize, bool, receiver_core::profile::Profile)>,
    rec: Option<rec::Rec>,
    ring: Option<rec::Replay>,
    /// 映り始めた時刻。
    live_at: Option<f64>,
    /// つながったら録画する。
    auto: bool,
    small: Option<dock::Home>,
    icon: bool,
    startup: crate::side::Startup,
    videos: Option<PathBuf>,
    /// 余白に敷く画像(場所、絵)。
    photo: (String, Option<Arc<crate::gfx::Target>>),
    /// つなぎ直しが要る設定が変わった。映していなければすぐ、映していれば終わってから始め直す。
    relink: bool,
    /// 別の窓の操作パネルを、共有から外せなかった。
    inside_only: bool,
    /// 試験で、前に書き出した設定。
    dumped: String,
    /// 起動したときに選んでいた GPU。
    gpu_was: String,
    /// 閉じたあと、自分を開き直す。
    again: bool,
    gpu_at: f64,
    levels_at: f64,
    listen_at: f64,
    half: Option<u16>,
    /// 毎回番号を求める設定で、いま通している端末。
    pass: Option<f64>,
}

/// 自分をもう一度起動する。試験の台本は 1 度だけにする。
fn reopen(shown: bool) {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut a: Vec<String> = std::env::args().skip(1).filter(|a| a != AGAIN && a != "--background").collect();
    if let Some(i) = a.iter().position(|a| a == "--do") {
        a.drain(i..(i + 2).min(a.len()));
    }
    a.push(AGAIN.into());
    if !shown {
        a.push("--background".into());
    }
    if let Err(e) = std::process::Command::new(exe).args(a).spawn() {
        log(format!("reopen failed: {e}"));
    }
}
const AGAIN: &str = "--again";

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
        // 閉じても通知領域に残る設定の版には、終わるように頼む。知らない版は、次の「閉じる」で終わる
        let _ = PostMessageW(Some(h), WM_LEAVE, WPARAM(0), LPARAM(0));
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
        .or_else(|e| if crate::gfx::one_device() { Ok(()) } else { Err(e) })
        .and_then(|_| Painter::new(gpu, if crate::gfx::one_device() { Kind::Image } else { Kind::Layered(h) }, px, scale));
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
        let last = set.place.filter(|_| set.keep_place).filter(|p| (120..20_000).contains(&p[2]) && (90..20_000).contains(&p[3]));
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
        let (pw, ph, fps) = ask(&set);
        log(format!("asking for {pw}x{ph} at {fps} fps, h265={hevc}, pin={}{}", set.pin.key(), if set.trial.is_empty() { String::new() } else { format!(", trial={}", set.trial) }));
        let id = set.device_id;
        let pi = format!("{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-4000-8000-{}", id[0], id[1], id[2], id[3], id[4], id[5], id.map(|b| format!("{b:02x}")).concat());
        let profile = Arc::new(RwLock::new(Profile { name: set.name.clone(), device_id: id, pi, public_key: key.public(), pin: set.pin != Pin::Off, hevc, width: pw, height: ph, fps, trial: set.trial.clone() }));
        let wake = Arc::new(Event::new());
        let desk = Arc::new(Desk {
            hwnd: hwnd.0 as isize,
            notes: Mutex::default(),
            trusted: RwLock::new(known(&set)),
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
            finish: Default::default(),
            sources: [None, None],
            smooth: set.smooth,
            animate: !set.reduce_motion && !system_still(),
            motion: set.video_motion,
            live: false,
            held: false,
            fling: [0.0; 2],
            dock: None,
            pocket: None,
            under: true,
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
            pad: false,
            recent: None,
            toasts: vec![],
            full: false,
            maximized: false,
            topmost: false,
            mini: false,
            stats: set.stats,
            dark: false,
            exposed: over.is_none(),
            stats_shared: set.stats_shared,
            pin_each: false,
            pin: None,
            hint: None,
            frameless: set.frameless,
            panel: None,
            deck: false,
            deck_open: false,
            bar: set.bar.clone(),
            hide_after: set.hide_after,
            stats_items: set.stats_items,
            stats_corner: set.stats_corner,
            stats_scale: set.stats_scale,
            profiles: vec![],
            profile: 0,
            view: (px.0 as f32, px.1 as f32),
            solo: None,
            replay: None,
            changed: false,
            outputs: vec![(String::new(), words.t("Windows の既定", "Windows default").into())],
            saved: vec![],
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
            told: vec![],
            retry: None,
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
            log_at: ms() + 3_000.0,
            glide: None,
            before: None,
            shape: None,
            area,
            fling: [0.0; 2],
            toast_id: 0,
            lost: HashMap::new(),
            frozen: None,
            undo: vec![],
            pics: Default::default(),
            comp: None,
            quit: false,
            start: ms(),
            deck: Deck::new(),
            seat: dock::Seat::Off,
            side: None,
            front: false,
            prefs: None,
            page_was: crate::ui::prefs::Page::Picture,
            news: false,
            write_at: None,
            check: true,
            manual: false,
            trash: None,
            rec: None,
            ring: None,
            live_at: None,
            auto: false,
            small: None,
            icon: false,
            startup: crate::side::Startup::new(o.test.is_some().then_some(o.dir.as_path())),
            videos: crate::side::videos(),
            photo: Default::default(),
            relink: false,
            inside_only: false,
            dumped: String::new(),
            gpu_was: String::new(),
            again: false,
            gpu_at: 0.0,
            levels_at: 0.0,
            listen_at: 0.0,
            half: None,
            pass: None,
            o,
        };
        app.gpu_was = app.set.gpu.clone();
        app.write();
        app.theme();
        if app.set.topmost {
            app.topmost(true);
        }
        if app.set.frameless {
            app.frame();
        }
        TASKBAR.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        app.tray(false);
        app.photograph();
        if app.startup.get() {
            // exe の場所や版が変わっていても、次から正しく起動する
            app.startup.set(true);
        }
        app.pump();
        if app.o.test.is_some() {
            let mut r = RECT::default();
            let _ = GetWindowRect(hwnd, &mut r);
            guard(&r);
            watchman();
        }
        if !(app.o.background && app.icon) {
            let _ = ShowWindow(hwnd, if app.o.test.is_some() { SW_SHOWNOACTIVATE } else { SW_SHOWNORMAL });
        }
        if std::env::args().any(|a| a == AGAIN) {
            app.toast(app.m.w.t("開き直しました。端末からもう一度つないでください", "Reopened. Connect from your device again").into(), Tone::Info, None);
        }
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
        app.record_stop(true);
        app.ring_stop();
        app.note_float();
        app.place();
        app.write();
        if app.icon && app.o.test.is_none() {
            crate::side::tray(app.hwnd, false);
        }
        (app.side, app.prefs) = (None, None);
        if let Some(h) = app.over {
            let _ = ShowWindow(h, SW_HIDE);
        }
        let _ = ShowWindow(app.hwnd, SW_HIDE);
        app.net = None;
        app.stage.stop();
        SetThreadExecutionState(ES_CONTINUOUS);
        log("bye");
        if app.again {
            // 次の自分が二重起動と見なさないよう、印を先に離す
            if let Some(h) = _one {
                let _ = CloseHandle(h);
            }
            reopen(IsWindowVisible(app.hwnd).as_bool());
        }
    }
}

impl App {
    /// 設定を書く。続けて変えている間は、まとめて 1 回にする。
    fn save(&mut self) {
        self.check = true;
        self.write_at.get_or_insert(ms() + 400.0);
    }
    fn write(&mut self) {
        self.write_at = None;
        let t = self.set.to_store().text();
        if t != self.saved {
            let p = self.o.dir.join("settings.txt");
            let q = p.with_extension("new");
            if std::fs::write(&q, &t).is_ok() && std::fs::rename(&q, &p).is_ok() {
                self.saved = t;
            }
        }
    }

    /// 画面の内容が変わった。ほかの窓も一緒に描き直す。
    fn stir(&mut self) {
        self.dirty = true;
        self.news = true;
    }

    fn change(&mut self, f: impl FnOnce(&mut Settings)) {
        let mut s = self.set.clone();
        f(&mut s);
        self.apply(s);
    }

    /// 設定を入れ替え、変わった所だけをその場で反映する。設定の窓、操作パネル、ショートカットのどこから変えても、ここを通る。
    fn apply(&mut self, new: Settings) {
        if new == self.set {
            return;
        }
        let old = std::mem::replace(&mut self.set, new);
        let n = &self.set;
        let look = (old.theme, old.reduce_motion) != (n.theme, n.reduce_motion);
        let lang = old.lang != n.lang;
        let keys = old.keys != n.keys;
        let offer = (&old.name, old.pin, old.hevc, ask(&old)) != (&n.name, n.pin, n.hevc, ask(n));
        let link = (&old.adapter, old.port) != (&n.adapter, n.port);
        let trust = old.trusted != n.trusted || old.pin != n.pin;
        let voices = old.devices != n.devices || (old.master, old.buffer, old.sub_muted) != (n.master, n.buffer, n.sub_muted);
        let output = old.output != n.output;
        let (top, frame, tray) = (old.topmost != n.topmost, old.frameless != n.frameless, old.tray != n.tray);
        let photo = (old.back, &old.back_image) != (n.back, &n.back_image);
        let (ring, record) = (old.replay != n.replay, old.record != n.record);
        let hide = old.hide_settings != n.hide_settings;
        self.stir();
        self.save();
        if lang {
            self.m.w = Words(japanese(self.set.lang));
        }
        if keys || lang {
            self.name_keys();
        }
        if look {
            self.theme();
        }
        if look || lang || hide {
            self.prefs_look();
        }
        if lang {
            self.heard_again();
        }
        if offer {
            let (w, h, fps) = ask(&self.set);
            {
                let mut p = self.profile.write().unwrap();
                (p.name, p.pin, p.hevc, p.width, p.height, p.fps) = (self.set.name.clone(), self.set.pin != Pin::Off, self.set.hevc && crate::decode::has_hevc(), w, h, fps);
            }
            self.m.name = self.set.name.clone();
            if let Some(m) = self.net.as_ref().and_then(|n| n.mdns.as_ref()) {
                m.refresh();
            }
        }
        self.relink |= link;
        if trust {
            *self.desk.trusted.write().unwrap() = known(&self.set);
        }
        if voices {
            self.voices();
        }
        if output && (self.o.test.is_none() || self.o.speaker) {
            *self.desk.output.lock().unwrap() = self.set.output.clone();
            self.sources.iter().for_each(|s| s.voice.set_output(&self.set.output));
        }
        if top {
            self.topmost(self.set.topmost || self.m.mini);
        }
        if frame {
            self.frame();
        }
        if tray {
            self.tray(false);
        }
        if photo {
            self.photograph();
        }
        if ring {
            self.ring_stop();
        }
        if record {
            self.wire();
        }
    }

    fn name_keys(&mut self) {
        let w = self.m.w;
        self.m.keys = Action::ALL.iter().zip(&self.set.keys).map(|(a, k)| (*a, key_name(*k, w))).collect();
    }
    /// 言葉を変えたとき、選択肢の名前も作り直す。
    fn heard_again(&mut self) {
        let w = self.m.w;
        if let Some(o) = self.m.outputs.first_mut() {
            o.1 = w.t("Windows の既定", "Windows default").into();
        }
        self.choices();
    }

    /// 余白に敷く画像を読む。大きな画像でも、画面を待たせない。
    fn photograph(&mut self) {
        let p = self.set.back_image.clone();
        if self.set.back != Back::Image || p.is_empty() || self.photo.0 == p {
            return;
        }
        self.photo = (p.clone(), None);
        let desk = self.desk.clone();
        std::thread::spawn(move || {
            crate::thread_role(crate::Role::Work);
            let t = crate::shot::load(&desk.gpu, std::path::Path::new(&p));
            if let Err(e) = &t {
                log(format!("background image: {:08x}", e.code().0));
            }
            desk.send(Note::Photo(p, t.ok().map(Arc::new)));
        });
    }

    /// 押したキーに割り当てた操作。
    fn bound(&self, k: Key) -> Option<Cmd> {
        if k.code == 0 {
            return None;
        }
        let a = self.set.keys.iter().position(|q| *q == k).map(|i| Cmd::Do(Action::ALL[i]));
        a.or_else(|| self.set.profiles.iter().find(|p| p.key == k).map(|p| Cmd::Pro(Pro::Use(p.id))))
    }

    /// 次の起動で戻せるよう、窓の場所と大きさを覚える。
    fn place(&mut self) {
        if let Some(r) = self.home().filter(|_| !self.hidden() || self.set.place.is_none()) {
            self.set.place = Some([r.left, r.top, r.right - r.left, r.bottom - r.top]);
        }
    }

    fn topmost(&mut self, on: bool) {
        self.m.topmost = on;
        self.stir();
        let z = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // 重ねた窓が見えているときに頼むと、重ねた窓だけが手前になることがある。先に 2 つを別々に移す
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        unsafe {
            let r = SetWindowPos(self.hwnd, Some(z), 0, 0, 0, 0, flags);
            if let Some(h) = self.over {
                let _ = SetWindowPos(h, Some(z), 0, 0, 0, 0, flags);
            }
            for h in [self.side.as_ref().map(|p| p.hwnd), self.prefs.as_ref().map(|p| p.pane.hwnd)].into_iter().flatten() {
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
            None => Net::start(&self.set.adapter, self.set.port, &self.profile, &self.key, host),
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
        self.stir();
    }

    fn toast(&mut self, text: String, tone: Tone, action: Option<(String, Cmd)>) {
        self.toast_id += 1;
        self.m.toasts.push(Toast::new(self.toast_id, text, tone, action, ms() + 5000.0));
        if self.m.toasts.len() > 3 {
            self.m.toasts.remove(0);
        }
        self.dirty = true;
    }

    /// ドライバーの更新などで GPU の装置が失われると、もう何も描けない。設定を書いて開き直す。
    fn gpu_check(&mut self, now: f64) {
        if now - self.gpu_at < 500.0 || self.quit {
            return;
        }
        self.gpu_at = now;
        if !self.desk.gpu.lost() {
            return;
        }
        log("gpu device lost");
        // 開き直してもすぐ失われるなら、繰り返さない
        self.again = !(std::env::args().any(|a| a == AGAIN) && now - self.start < 30_000.0);
        self.quit = true;
        if !self.again && self.o.test.is_none() {
            let t = wide(self.m.w.t("GPU が応答しなくなったため終了します。\nPC を再起動するか、設定で別の GPU を選んでください。", "The GPU stopped responding, so the app will close.\nRestart the PC or choose another GPU in Settings."));
            let n = wide(brand::NAME);
            unsafe { MessageBoxW(None, PCWSTR(t.as_ptr()), PCWSTR(n.as_ptr()), MB_ICONWARNING) };
        }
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
            at(self.stats_at + EVERY);
        }
        for p in [self.side.as_ref(), self.prefs.as_ref().map(|p| &p.pane)].into_iter().flatten() {
            if p.dirty {
                at(p.drawn + 8.0);
            }
            if let Some(d) = p.draw_at {
                at(d.max(p.drawn + 8.0));
            }
        }
        if let Some(t) = self.write_at {
            at(t);
        }
        if self.rec.is_some() || self.ring.is_some() || self.set.replay > 0 && self.live_at.is_some() || self.auto {
            at(now + 250.0);
        }
        if self.m.deck_open && !self.sources.is_empty() {
            if !self.deck.want.is_empty() {
                at(self.pics.iter().flatten().filter(|t| t.at > 0.0).map(|t| t.at + 33.0).fold(now + 33.0, f64::min).max(now + 1.0));
            }
            if self.deck.lively(&self.set) {
                at(self.levels_at + 33.0);
            }
        }
        if let Some(n) = self.net_at {
            at(n);
        }
        if let Some(s) = self.o.script.first() {
            at(self.start + s.0 * 1000.0);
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
        for _ in 0..256 {
            let Some((w, e)) = ASIDE.with(|q| q.borrow_mut().pop_front()) else { break };
            self.aside(w, e);
        }
        self.glide();
        self.gpu_check(now);
        self.watch(now);
        self.sync();
        if std::mem::take(&mut self.check) {
            self.names();
        }
        self.seat_deck();
        if self.write_at.is_some_and(|t| now >= t) {
            self.write();
        }
        if self.relink && self.sources.is_empty() {
            self.relink = false;
            log("connection settings changed");
            self.connect();
        }
        self.rings(now);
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
        if !self.sources.is_empty() && now >= self.stats_at + EVERY || now >= self.log_at {
            self.measure(now);
        }
        self.pictures(now);
        self.levels(now);
        let n = self.m.toasts.len();
        self.m.toasts.retain(|t| t.until > now);
        self.dirty |= self.m.toasts.len() != n;
        let due = self.draw_at.is_some_and(|t| now >= t);
        if (self.dirty || due) && now - self.drawn >= 3.0 {
            self.draw();
        }
        if std::mem::take(&mut self.news) {
            for p in [self.side.as_mut(), self.prefs.as_mut().map(|p| &mut p.pane)].into_iter().flatten() {
                p.dirty = true;
            }
        }
        let ready = |p: &crate::side::Pane| (p.dirty || p.draw_at.is_some_and(|t| now >= t)) && now - p.drawn >= 7.0;
        if self.side.as_ref().is_some_and(ready) {
            self.draw_deck(now);
        }
        if self.prefs.as_ref().is_some_and(|p| ready(&p.pane)) {
            self.draw_prefs(now);
        }
        if (self.prefs.is_some() || self.m.deck_open && self.set.tab == Tab::Sound) && now - self.listen_at > 5000.0 {
            self.listen();
        }
    }

    /// 音の目盛りを動かす。
    fn levels(&mut self, now: f64) {
        if !self.m.deck_open || !self.deck.lively(&self.set) || now - self.levels_at < 32.0 {
            return;
        }
        self.levels_at = now;
        let mut moved = false;
        for (f, s) in self.m.feeds.iter_mut().flatten().zip(&self.sources) {
            let l = s.voice.level();
            moved |= (0..2).any(|i| (l[i] - f.level[i]).abs() > 0.002);
            f.level = l;
        }
        if moved {
            self.redeck();
        }
    }
    /// 操作パネルだけを描き直す。
    fn redeck(&mut self) {
        match &mut self.side {
            Some(p) => p.dirty = true,
            None => self.dirty |= self.m.deck,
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
                let mut m = mods();
                if self.o.test.is_some() {
                    // 試験の操作に、利用者がほかの窓で押しているキーを混ぜない
                    log(format!("key {c:#x}, keyboard modifiers {m}"));
                    m = 0;
                }
                if self.ui.typing() {
                    if c == 0x56 && m == 1 {
                        let t = if self.o.test.is_some() { None } else { crate::side::paste(self.hwnd) };
                        self.ui.input.text.extend(t);
                    } else {
                        self.ui.input.keys.push(Press { code: c, mods: m });
                    }
                } else {
                    // Tab で部品を選んでいる間と、操作パネルを重ねている間は、矢印を部品に渡す
                    let arrow = self.ui.focus != 0 && (self.ui.ring || self.m.deck) && (0x25..=0x28).contains(&c);
                    match self.bound(Key { code: c, mods: m }).filter(|_| !arrow && self.ui.popup.is_none()) {
                        Some(c) => self.run(c),
                        None => self.ui.input.keys.push(Press { code: c, mods: m }),
                    }
                }
            }
            Ev::Resized => {
                self.save();
                if !self.m.full && !unsafe { IsZoomed(self.hwnd) }.as_bool() {
                    let mut r = RECT::default();
                    let _ = unsafe { GetClientRect(self.hwnd, &mut r) };
                    self.area = (r.right * r.bottom) as f32;
                }
            }
            Ev::Dpi => {
                self.dpi = unsafe { GetDpiForWindow(self.hwnd) } as f32 / 96.0;
            }
            Ev::Char(c) => {
                if self.ui.typing() {
                    let t = crate::side::join(&mut self.half, c);
                    self.ui.input.text.push_str(&t);
                }
            }
            Ev::Theme => {
                self.theme();
                self.prefs_look();
            }
            Ev::Close => self.close(),
            Ev::Quit => self.quit = true,
            Ev::Tray(false) => self.appear(true),
            Ev::Tray(true) => self.tray_menu(),
            Ev::TrayGone => self.tray(true),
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
                // 毎回番号を求める設定では覚えず、切れたら通さない
                Note::Trust(..) if self.set.pin == Pin::Always => self.pass = Some(ms()),
                Note::Ended(k) => {
                    if self.set.pin == Pin::Always {
                        self.desk.trusted.write().unwrap().retain(|t| *t != k);
                    }
                }
                Note::Trust(k, name) => {
                    self.set.trusted.push((k, name));
                    // 覚える端末の数には上限を設ける
                    while self.set.trusted.len() > 64 {
                        self.set.trusted.remove(0);
                    }
                    self.save();
                    self.stir();
                }
                Note::Saved(s) => self.saved(s),
                Note::Took(p) => {
                    let all = receiver_core::layout::Rect::new(0.0, 0.0, self.px.0 as f32, self.px.1 as f32);
                    self.saving(self.m.w.t("静止画を保存しています", "Saving the screenshot"), Some(p), Some(all));
                }
                Note::Outputs(l) => self.heard(l),
                Note::Folder(p) => self.change(|s| s.folder = p.to_string_lossy().into_owned()),
                Note::Image(p) => self.change(|s| {
                    s.back = Back::Image;
                    s.back_image = p.to_string_lossy().into_owned();
                }),
                Note::Photo(p, t) => {
                    if self.photo.0 == p {
                        if t.is_none() {
                            let w = self.m.w;
                            self.toast(w.t("画像を読めませんでした", "Can’t read the image").into(), Tone::Bad, Some((w.t("選び直す", "Choose another").into(), Cmd::PickImage)));
                        }
                        self.photo.1 = t;
                        self.dirty = true;
                    }
                }
                Note::Open(s) => {
                    self.paired = -1e9;
                    let me = safe(&s.device.id);
                    let fresh = !self.set.devices.contains_key(&me);
                    let last = self.set.devices.values().map(|d| d.seen).max().unwrap_or(0);
                    let d = self.set.devices.entry(me.clone()).or_insert_with(Device::default);
                    d.name = s.device.name.clone();
                    (d.pad, d.seen) = (s.device.model.starts_with("iPad"), last + 1);
                    let main = d.main;
                    if self.sources.is_empty() {
                        self.auto = self.set.record_auto;
                    }
                    let back = self.sources.iter().any(|o| o.key == s.key);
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
                    if !back {
                        let i = self.sources.iter().position(|s| safe(&s.device.id) == me).unwrap_or(0);
                        self.suit(i, fresh);
                    }
                    self.wire();
                    self.voices();
                    self.save();
                    self.stir();
                    self.appear(false);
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
            self.m.solo = None;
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
        if self.sources.is_empty() {
            self.manual = false;
            self.live_at = None;
        }
        self.awake();
    }

    fn device(&self, i: usize) -> Device {
        self.sources.get(i).and_then(|s| self.set.devices.get(&safe(&s.device.id))).cloned().unwrap_or_default()
    }
    fn edit(&mut self, i: usize, f: impl FnOnce(&mut Device)) {
        if let Some(k) = self.sources.get(i).map(|s| safe(&s.device.id)) {
            self.change(|s| f(s.device_mut(&k)));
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

    /// 操作パネルに出す、映像の小さな絵を用意する。
    fn pictures(&mut self, now: f64) {
        if !self.m.deck_open || self.deck.want.is_empty() {
            return;
        }
        let mut fresh = false;
        for (i, raw, w, h) in self.deck.want.clone() {
            if w == 0 || h == 0 {
                continue;
            }
            let Some((s, f)) = self.sources.get(i).and_then(|s| Some((s.id, s.picture()?))) else { continue };
            let d = self.device(i);
            let v = d.views[side(f.info.width as f32, f.info.height as f32)];
            let v = if raw { View { turns: v.turns, mirror: v.mirror, ..View::default() } } else { v };
            let key = Some((s, f.at.seq, v, w, h, d.tone));
            let t = &mut self.pics[i][raw as usize];
            // 枠を直している絵は速く、一覧の絵は控えめに
            if now - t.at < if raw { 32.0 } else { 66.0 } {
                continue;
            }
            if std::mem::take(&mut t.ready) {
                std::mem::swap(&mut t.shown, &mut t.drawn);
                t.at = now;
                fresh = true;
            }
            if t.key != key {
                let gpu = &self.desk.gpu;
                let r = (|| -> windows::core::Result<()> {
                    if self.comp.is_none() {
                        self.comp = Some(crate::gfx::Compositor::new(gpu)?);
                    }
                    let to = match t.drawn.take().filter(|t| (t.w, t.h) == (w, h) && Arc::strong_count(t) == 1) {
                        Some(t) => t,
                        None => Arc::new(gpu.shared(w, h)?),
                    };
                    let finish = crate::gfx::Finish { tone: d.tone, ..Default::default() };
                    let l = crate::gfx::Layer { frame: &f, view: v, rect: Rect::new(0.0, 0.0, w as f32, h as f32), radius: 0.0, alpha: 1.0, finish, soft: None, case: None };
                    self.comp.as_ref().unwrap().draw(gpu, &to.rtv, w as f32, h as f32, &Backdrop::Black, &[l], None, false);
                    unsafe { gpu.ctx.Flush() };
                    t.drawn = Some(to);
                    t.ready = true;
                    Ok(())
                })();
                if let Err(e) = r {
                    log(format!("small picture: {:08x}", e.code().0));
                }
                (t.key, t.at) = (key, now);
            }
            if let Some(m) = &mut self.m.feeds[i] {
                *(if raw { &mut m.thumb } else { &mut m.pic }) = t.shown.clone();
            }
        }
        if fresh {
            self.redeck();
        }
    }

    fn muted(&self, i: usize) -> bool {
        self.device(i).muted.unwrap_or(i == 1 && self.set.sub_muted)
    }
    fn voices(&mut self) {
        for (i, s) in self.sources.iter().enumerate() {
            let d = self.device(i);
            let off = self.muted(i) || self.m.solo.is_some_and(|s| s != i);
            let hold = Buffer::ALL.iter().position(|b| *b == self.set.buffer).unwrap_or(1) as u32;
            s.voice.set_all(d.volume, off, d.balance, self.set.master, hold);
            s.set_delay(d.delays());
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
        self.unheard();
        let end = self.set.hold as f64 * 1000.0;
        let Some(i) = self.sources.iter().position(|s| s.over() && self.lost.get(&s.key).is_some_and(|t| now - t > end)) else { return };
        let s = self.sources.remove(i);
        self.lost.remove(&s.key);
        log(format!("source {} did not come back", s.id));
        self.m.solo = None;
        self.frozen = (!self.sources.is_empty()).then_some(None);
        let t = format!("{}{}", s.device.name, self.m.w.t(" は戻りませんでした。端末の「画面ミラーリング」で選び直すと映ります", " did not come back. Choose this PC again in Screen Mirroring"));
        if self.retry.is_none_or(|r| r.0 != s.key) {
            // つなぎ直しの案内を出しているなら、同じことを重ねて言わない
            self.toast(t, Tone::Info, None);
            if let Some(t) = self.m.toasts.last_mut() {
                t.until += 5000.0;
            }
        }
        if self.sources.is_empty() {
            self.manual = false;
            self.live_at = None;
        }
        self.voices();
        self.awake();
    }

    /// 音声の口は開いたのに中身のない印しか届かないとき、接続ごとに 1 回だけ知らせる。
    /// 音が届いたらすぐ消す。
    fn unheard(&mut self) {
        let n = self.m.toasts.len();
        let still = |s: &Arc<Source>| !s.over() && s.void_for.load(Relaxed) != 0;
        let src = &self.sources;
        self.m.toasts.retain(|t| !matches!(t.action, Some((_, Cmd::Again(k))) if !src.iter().any(|s| s.key == k && still(s))));
        if let Some((.., id)) = self.retry.filter(|r| src.iter().any(|s| s.key == r.0 && s.id != r.1 && !s.over() && s.latest.lock().unwrap().is_some())) {
            self.m.toasts.retain(|t| t.id != id);
            self.retry = None;
        }
        self.dirty |= self.m.toasts.len() != n;
        let late = |s: &Arc<Source>| still(s) && s.void_for.load(Relaxed) >= 5_000_000_000;
        let Some(i) = (0..self.sources.len()).find(|i| late(&self.sources[*i]) && !self.told.contains(&self.sources[*i].id) && !self.muted(*i)) else { return };
        let (key, name) = (self.sources[i].key, self.sources[i].device.name.clone());
        self.told.push(self.sources[i].id);
        log(format!("source {} has sent only empty audio for 5 s, notice {}", self.sources[i].id, self.set.sound_notice));
        if self.set.sound_notice {
            let w = self.m.w;
            let s = if w.0 { format!("{name} から音が届いていません。つなぎ直すと、音が出ることが多いです") } else { format!("No sound is coming from {name}. Reconnecting usually fixes it.") };
            self.toast(s, Tone::Info, Some((w.t("つなぎ直す", "Reconnect").into(), Cmd::Again(key))));
            if let Some(t) = self.m.toasts.last_mut() {
                t.until += 7000.0;
            }
        }
    }

    /// 映している間は、画面を消さない。
    fn awake(&self) {
        let f = if self.sources.is_empty() { ES_CONTINUOUS } else { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED };
        unsafe { SetThreadExecutionState(f) };
        crate::hurry(!self.sources.is_empty() && !self.o.calm);
    }

    /// 映るまでの間、いま何を待っているか。
    fn hint(&self) -> Option<Hint> {
        let now = ms();
        match self.m.phase {
            Phase::Connecting(_) => {
                if self.sources.first().is_some_and(|s| s.broken.load(Relaxed)) {
                    return Some(Hint::Broken);
                }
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
        // 毎回番号を求める設定では、切れた端末をもう一度通さない。番号が合ってからつながるまでの間は待つ
        if self.pass.is_some_and(|t| self.sources.is_empty() && ms() - t > 60_000.0) {
            self.pass = None;
            *self.desk.trusted.write().unwrap() = known(&self.set);
        }
        let s = &self.set;
        let m = &mut self.m;
        m.arrange = s.arrange;
        m.wipe = receiver_core::layout::Wipe { hidden: m.wipe.hidden, ..s.wipe };
        (m.stats, m.stats_shared, m.stats_items, m.stats_corner, m.stats_scale, m.pin_each) = (s.stats, s.stats_shared, s.stats_items, s.stats_corner, s.stats_scale, s.pin == Pin::Always);
        (m.hide_after, m.frameless) = (s.hide_after, s.frameless);
        if m.bar != s.bar {
            m.bar = s.bar.clone();
        }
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
        // 待機画面の端末は、つないでいる端末か、前につないだ端末に合わせる
        let last = self.set.devices.values().filter(|d| d.seen > 0).max_by_key(|d| d.seen);
        let pad = self.sources.first().map_or_else(|| last.is_some_and(|d| d.pad), |s| s.device.model.starts_with("iPad"));
        let recent = last.filter(|_| phase == Phase::Waiting).map(|d| (d.name.clone(), self.set.profile(self.set.profile).map_or(String::new(), |p| p.name.clone())));
        if (pad, &recent) != (self.m.pad, &self.m.recent) {
            // 去っていく映像が戻る先は、端末が切れても変えない
            (self.m.pad, self.m.recent) = (pad, recent);
            self.dirty = true;
        }
        if phase != self.m.phase {
            self.m.phase = phase;
            self.dirty = true;
            self.news = true;
            if live {
                self.overlay.wake(-1e9);
                self.live_at = Some(ms());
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
                dev: safe(&s.device.id),
                pic: None,
                level: [0.0; 2],
                secs: 0,
                pace: 0.0,
                hist: VecDeque::new(),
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
                rect: None,
                thumb: None,
            });
            Some(Feed { codec, size: info.map_or((0, 0), |i| (i.width, i.height)), view: d.views[n], camera: d.camera[n], volume: d.volume, muted: self.muted(i), secs: ((now_ns() - s.since) / 1_000_000_000) as u32, away: self.lost.get(&s.key).map(|t| (ms() - t) as f32 / 1000.0).filter(|t| *t >= AWAY), quiet: !s.over() && s.sound_open.load(Relaxed) && now_ns().saturating_sub(s.sound_at.load(Relaxed)) > 10_000_000_000, ..base })
        });
        self.m.feeds = feeds;
        self.m.view = (self.px.0 as f32, self.px.1 as f32);
        self.m.panel = (self.m.deck_open && self.set.tab == Tab::Video && live && self.deck.who < self.sources.len()).then_some(self.deck.who);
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
            (Some(a), Some(b), ArrangeKey::Side) => Some((a.0 / a.1 + b.0 / b.1, 1.0)),
            (Some(a), Some(b), ArrangeKey::Stack) => Some((1.0, a.1 / a.0 + b.1 / b.0)),
            (Some(a), ..) => Some(a),
            (None, b, _) => b,
        };
        let shape = match self.set.shape {
            Shape::Fit => shape,
            Shape::Wide => shape.map(|_| (16.0, 9.0)),
            Shape::Tall => shape.map(|_| (9.0, 16.0)),
            Shape::Classic => shape.map(|_| (4.0, 3.0)),
            Shape::Square => shape.map(|_| (1.0, 1.0)),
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
        // 枠やつまみを動かしている間は、窓の形を変えない。押している所がずれないように、離してから合わせる
        let held = self.ui.input.down && self.m.deck || self.side.as_ref().is_some_and(|p| p.ui.input.down);
        let hold = (held || self.deck.dragging()) && self.shape.is_some();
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
                Back::Color if self.set.back_color == 0 => Backdrop::Black,
                Back::Color => Backdrop::Color([16, 8, 0].map(|k| (self.set.back_color >> k & 255) as f32 / 255.0)),
                Back::Blur => Backdrop::Blur,
                Back::Image => self.photo.1.clone().map_or(Backdrop::Black, Backdrop::Image),
            }
        } else {
            let c = self.paper().paper;
            Backdrop::Color([c.0, c.1, c.2])
        };
        self.back = back;
        let changed = {
            let now = self.stage.scene.lock().unwrap().clone();
            let mut next = now.clone();
            self.fill(&mut next);
            !now.same(&next)
        };
        if self.resized {
            // 大きさが変わったときは、部品の絵と一緒に 1 回で出す
            self.dirty = true;
            self.drawn = 0.0;
        } else if changed {
            self.show(None);
            self.dirty = true;
        }
    }

    /// 場面を、いまの設定と状態で埋める。
    fn fill(&self, s: &mut Scene) {
        s.size = self.px;
        s.back = self.back.clone();
        s.arrange = self.m.arrange.into();
        s.wipe = self.m.wipe;
        s.sources = self.views();
        s.soft = self.m.feeds.each_ref().map(|f| f.as_ref().is_some_and(|f| f.away.is_some()));
        s.live = self.overlay.dragging() || self.deck.dragging();
        s.smooth = self.set.smooth;
        s.animate = !self.ui.still;
        s.motion = self.set.video_motion;
        s.held = self.overlay.holding();
        s.fling = self.fling;
        s.under = self.overlay.under(&self.m);
        s.dock = s.under.then(|| Overlay::glass(&self.m, (self.px.0 as f32, self.px.1 as f32), self.dpi)).flatten();
        s.pocket = Some(self.overlay.pocket(&self.m, self.dpi));
        s.finish = std::array::from_fn(|i| crate::gfx::Finish { tone: self.device(i).tone, style: self.set.styles[i], fast: self.set.scaling == Scaling::Fast });
    }

    /// 映像の配置と、部品の絵(渡したとき)を表示側へ送る。
    fn show(&mut self, ui: Option<Option<Arc<crate::gfx::Target>>>) {
        let mut next = self.stage.scene.lock().unwrap().clone();
        self.fill(&mut next);
        let f = |s: &mut Scene| {
            let (stamp, old) = (s.stamp, s.ui.take());
            *s = next;
            s.stamp = stamp;
            s.ui = ui.unwrap_or(old);
        };
        if std::mem::take(&mut self.resized) {
            self.stage.settle(f);
        } else {
            self.stage.update(f);
        }
        self.film();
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
            let test = self.o.test.is_some();
            if self.m.mini && !test {
                // 小窓は、画面の右下に寄せたままにする
                let first = self.small.as_ref().is_some_and(|h| h.rect == r);
                let gap = 16.0 * self.dpi;
                (x, y) = if first { (wa.right as f32 - w - gap, wa.bottom as f32 - h - gap) } else { (r.right as f32 - w, r.bottom as f32 - h) };
            } else if let dock::Seat::Beside(left) = self.seat {
                // 横に添えた操作パネルが、指の下から逃げないようにする
                (x, y) = (if left { r.left as f32 } else { r.right as f32 - w }, r.top as f32);
            }
            if !test {
                x = x.clamp(wa.left as f32, (wa.right as f32 - w).max(wa.left as f32));
                y = y.clamp(wa.top as f32, (wa.bottom as f32 - h).max(wa.top as f32));
            }
            let from = [r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32];
            self.glide = Some(Glide { from, to: [x.round(), y.round(), w, h], start: if self.ui.still { 0.0 } else { ms() } });
        }
    }

    fn glide(&mut self) {
        let Some(g) = &self.glide else { return };
        let e = motion::WINDOW.after((ms() - g.start) as f32);
        let v: [f32; 4] = std::array::from_fn(|i| (g.from[i] + (g.to[i] - g.from[i]) * e).round());
        let _ = unsafe { SetWindowPos(self.hwnd, None, v[0] as i32, v[1] as i32, v[2] as i32, v[3] as i32, SWP_NOZORDER | SWP_NOACTIVATE) };
        if e >= 1.0 || MODAL.get() {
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
            if IsIconic(self.hwnd).as_bool() || !IsWindowVisible(self.hwnd).as_bool() && self.draws.0 > 1 {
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
        let mut set = self.set.clone();
        let (ov, m, deck) = (&mut self.overlay, &self.m, &mut self.deck);
        ov.begin(&self.ui, m, now);
        let paged = self.dpi * ov.page_zoom(m, dips);
        self.page.input.at = (self.ui.input.at.0 * scale / paged, self.ui.input.at.1 * scale / paged);
        let mut next: Option<f64> = None;
        for (page, ui) in [(true, &mut self.page), (false, &mut self.ui)] {
            // 出す物がない側は描かない
            if if page { !ov.page_wanted(m) } else { m.exposed } {
                if page {
                    ov.page_visible = false;
                }
                continue;
            }
            if let Err(e) = ui.p.resize(self.px, if page { paged } else { scale }) {
                log(format!("overlay resize: {:08x}", e.code().0));
            }
            ui.begin(now);
            let r = ui.paint(clear, 0, |ui| if page { ov.page(ui, m, &paper) } else { ov.over(ui, m, deck, &mut set) });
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
        if let Some(t) = self.ui.copied.take().filter(|_| self.o.test.is_none()) {
            crate::side::copy(self.hwnd, &t);
        }
        if self.ui.typing() != TYPING.get() {
            TYPING.set(self.ui.typing());
            crate::side::ime(self.hwnd, self.ui.typing());
        }
        if let Some(at) = self.ui.ime {
            crate::side::compose_at(self.hwnd, at, scale);
        }
        self.apply(set);

        let on = self.overlay.page_visible;
        if on || self.page_on || self.resized {
            let t = self.page.p.image().filter(|_| on).cloned();
            self.show(Some(t));
        }
        self.page_on = on;
        // 本体が止まるまでは出さない。出すときは、位置を合わせてから
        if let Some(h) = self.over {
            let rest = MOVED.get() + REST - ms();
            let on = self.overlay.visible && rest <= 0.0 && !MODAL.get() && self.glide.is_none() && !unsafe { IsIconic(self.hwnd) }.as_bool() && !self.hidden();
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
        if self.overlay.dragging() && self.dirty {
            // つかんでいる間は、動いた先に枠をすぐ合わせる
            self.drawn = 0.0;
        }
    }

    fn run(&mut self, c: Cmd) {
        self.stir();
        match c {
            Cmd::Do(a) => self.act(a),
            Cmd::Volume(i, v) => {
                self.edit(i, |d| {
                    d.volume = v;
                    d.muted = Some(v <= 0.0);
                });
            }
            Cmd::Mute(i) => {
                let m = self.muted(i);
                self.edit(i, |d| {
                    d.muted = Some(!m);
                    if m && d.volume <= 0.0 {
                        d.volume = 0.5;
                    }
                });
            }
            Cmd::Solo(i) => {
                self.m.solo = i;
                self.voices();
            }
            Cmd::Pro(p) => self.pro(p),
            Cmd::OpenFolder => {
                let d = self.folder();
                let _ = std::fs::create_dir_all(&d);
                self.run(Cmd::Open(d));
            }
            Cmd::PickFolder | Cmd::PickImage => {
                let image = c == Cmd::PickImage;
                if self.o.test.is_some() {
                    log(format!("asked to pick: image={image}"));
                    return;
                }
                let owner = self.prefs.as_ref().map_or(self.hwnd, |p| p.pane.hwnd);
                let desk = self.desk.clone();
                let now = if image { std::path::Path::new(&self.set.back_image).parent().map(|p| p.to_path_buf()).unwrap_or_default() } else { self.folder() };
                crate::side::pick(owner, now, image, self.m.w, move |p| desk.send(if image { Note::Image(p) } else { Note::Folder(p) }));
            }
            Cmd::Deck(on) => self.deck_open(on, on),
            Cmd::Tab(t) => {
                self.change(|s| s.tab = t);
                self.deck_open(true, true);
            }
            Cmd::Look(i) => {
                self.deck.who = i.min(1);
                self.change(|s| s.tab = Tab::Video);
                self.deck_open(true, false);
            }
            Cmd::Crop(i) => {
                self.deck.crop(i.min(1));
                self.change(|s| s.tab = Tab::Video);
                self.deck_open(true, true);
            }
            Cmd::Open(p) => {
                let p = wide(&p.to_string_lossy());
                if self.o.test.is_some() {
                    log("asked to open a file or folder");
                } else {
                    unsafe { ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), None, None, SW_SHOWNORMAL) };
                }
            }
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
            Cmd::Close => self.close(),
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
            Cmd::Again(key) => {
                if let Some(i) = self.sources.iter().position(|s| s.key == key && !s.over()) {
                    log("reconnect asked from the sound notice");
                    self.run(Cmd::Disconnect(i));
                    self.m.toasts.retain(|t| !matches!(t.action, Some((_, Cmd::Again(_)))));
                    let (id, name, pc) = (self.sources[i].id, &self.sources[i].device.name, &self.set.name);
                    let s = if self.m.w.0 { format!("{name} の「画面ミラーリング」で、もう一度「{pc}」を選んでください") } else { format!("On {name}, open Screen Mirroring and choose “{pc}” again") };
                    self.toast(s, Tone::Info, None);
                    // つながるまで残す
                    if let Some(t) = self.m.toasts.last_mut() {
                        t.until += 175_000.0;
                    }
                    self.retry = Some((key, id, self.toast_id));
                }
            }
            Cmd::CancelPin => {
                self.pin = None;
                if let Some(n) = &self.net {
                    n.server.cancel_pin();
                }
            }
            Cmd::Arrange(a) => {
                if a == ArrangeKey::Single && self.m.two() && self.m.unseen().is_none() {
                    self.overlay.tuck(ms());
                }
                self.change(|s| s.arrange = a);
                self.m.arrange = a;
            }
            Cmd::Wipe(w) => self.change(|s| s.wipe = receiver_core::layout::Wipe { hidden: false, ..w }),
            Cmd::WipeDone(v) => {
                // 勢いのまま少し進んだ所を、収まる場所にする。ゆっくり離したときは、置いた所に残す
                let (w, h) = (self.px.0 as f32, self.px.1 as f32);
                let v = if v[0].hypot(v[1]) < 200.0 * self.dpi { [0.0; 2] } else { v };
                self.fling = if self.set.video_motion && !self.ui.still { v } else { [0.0; 2] };
                let r = self.m.feeds[1].as_ref().and_then(|f| f.rect).unwrap_or_default();
                let go = |at: f32, v: f32, room: f32| (at + v * 0.15 / room.max(1.0)).clamp(0.0, 1.0);
                self.change(|s| s.wipe = receiver_core::layout::Wipe { x: go(s.wipe.x, v[0], w - r.w), y: go(s.wipe.y, v[1], h - r.h), ..s.wipe }.snapped());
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
                if !self.m.deck_open {
                    let w = self.m.w;
                    let (s, b, c) = if on {
                        (w.t("カメラの操作部を隠しました", "Camera controls hidden"), w.t("範囲を直す", "Adjust"), Cmd::Crop(i))
                    } else {
                        (w.t("映像全体を表示しました", "Showing the whole screen"), w.t("元に戻す", "Undo"), Cmd::Undo(i))
                    };
                    self.toast(s.into(), Tone::Info, Some((b.into(), c)));
                }
            }
            Cmd::Undo(i) => {
                if let Some(n) = self.last_change(i) {
                    let b = self.undo.remove(n);
                    self.change(|s| {
                        let d = s.device_mut(&b.key);
                        d.views[b.side] = b.view;
                        d.camera[b.side] = b.camera;
                        d.camera_crop[b.side] = b.crop;
                    });
                }
            }
            Cmd::ShowSub => {
                self.m.wipe.hidden = false;
                self.check = true;
                self.m.toasts.retain(|t| !matches!(t.action, Some((_, Cmd::ShowSub))));
                if self.m.arrange == ArrangeKey::Single {
                    self.run(Cmd::Arrange(ArrangeKey::Wipe));
                }
            }
        }
    }

    /// 主画面と副画面を入れ替える。
    fn flip(&mut self) {
        self.sources.swap(0, 1);
        self.m.feeds.swap(0, 1);
        self.last.swap(0, 1);
        self.pics.swap(0, 1);
        self.m.solo = self.m.solo.map(|i| 1 - i);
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
            Action::Topmost => self.change(|s| s.topmost = !s.topmost),
            Action::Mini => self.mini(),
            Action::Frameless => self.change(|s| s.frameless = !s.frameless),
            Action::Settings => self.prefs_open(None),
            Action::Deck => self.deck_open(!self.set.deck, true),
            Action::Shot => self.shot(),
            Action::Record => self.record(),
            Action::Pause => self.record_pause(),
            Action::Replay => self.replay_save(),
            Action::NextProfile => self.next_profile(),
            Action::Arrange if self.sources.len() == 2 => {
                let i = ArrangeKey::ALL.iter().position(|a| *a == self.m.arrange).unwrap_or(0);
                self.run(Cmd::Arrange(ArrangeKey::ALL[(i + 1) % ArrangeKey::ALL.len()]));
            }
            Action::Mute => self.run(Cmd::Mute(0)),
            Action::VolumeUp | Action::VolumeDown if !self.sources.is_empty() => {
                let v = self.device(0).volume + if a == Action::VolumeUp { 0.05 } else { -0.05 };
                self.run(Cmd::Volume(0, v.clamp(0.0, 1.0)));
                self.overlay.wake(ms());
            }
            Action::Stats => {
                self.change(|s| s.stats = !s.stats);
            }
            Action::Swap if self.sources.len() == 2 => {
                self.flip();
                self.edit(0, |d| d.main = true);
                self.edit(1, |d| d.main = false);
                self.voices();
                self.save();
            }
            Action::HideWipe if self.m.unseen().is_some() => self.run(Cmd::ShowSub),
            Action::HideWipe if self.sources.len() == 2 && self.m.arrange == ArrangeKey::Wipe => {
                self.m.wipe.hidden = true;
                self.overlay.tuck(ms());
                self.check = true;
                let w = self.m.w;
                let s = w.t("小さい映像を隠しました。下の操作部からも戻せます", "Small screen hidden. You can bring it back from the bottom bar");
                self.toast(s.into(), Tone::Info, Some((w.t("元に戻す", "Undo").into(), Cmd::ShowSub)));
            }
            Action::Crop if self.m.phase == Phase::Live => {
                if self.m.panel.is_some() {
                    self.deck_open(false, false);
                } else {
                    self.run(Cmd::Crop(self.under().unwrap_or(0)));
                }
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
            if self.m.mini && self.before.is_none() {
                self.mini();
                if let Some(g) = self.glide.take() {
                    let _ = SetWindowPos(self.hwnd, None, g.to[0] as i32, g.to[1] as i32, g.to[2] as i32, g.to[3] as i32, SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
            let style = WINDOW_STYLE(GetWindowLongPtrW(self.hwnd, GWL_STYLE) as u32);
            if let Some(p) = self.before.take() {
                FULL.set(false);
                self.m.full = false;
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, (style | WS_OVERLAPPEDWINDOW).0 as isize);
                if self.o.test.is_some() {
                    // SetWindowPlacement は、画面の外の場所を画面の中へ直してしまう
                    let r = p.rcNormalPosition;
                    let _ = SetWindowPos(self.hwnd, None, 20000, 20000, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                } else {
                    let _ = SetWindowPlacement(self.hwnd, &p);
                }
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
                // 選んだ画面がつながっていなければ、いまの画面に出す
                let chosen = crate::side::monitors(self.m.w).into_iter().find(|m| !self.set.monitor.is_empty() && m.0 == self.set.monitor);
                let mut r = chosen.map_or(mi.rcMonitor, |m| m.2);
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
            self.place();
            self.write();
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
            let lost = (f.skipped, f.failed);
            (f.skipped, f.failed) = (st.skipped.load(Relaxed), st.failed.load(Relaxed));
            f.pace = st.pace.lock().unwrap().recent();
            if fresh && old.id == s.id {
                let dt = (t - old.at) as f32 / 1e9;
                f.hist.push_back(Sample { got: f.fps, shown: f.shown, lost: (f.skipped + f.failed).saturating_sub(lost.0 + lost.1) as f32 / dt, p95: f.p95, mbps: f.mbps });
                if f.hist.len() > 60 {
                    f.hist.pop_front();
                }
            }
            f.audio_ms = s.voice.latency.load(Relaxed);
            if write {
                log(format!("span {}", crate::util::spans()));
                let rtt = s.clock.lock().unwrap().as_ref().map_or(0.0, |c| c.rtt_ns() as f64 / 1e6);
                log(format!(
                    "stats #{} {} {}x{} received {:.1} shown {:.1} fps, dropped {} failed {}, p50 {:.1} p95 {:.1} max {:.1} ms, {:.1} Mbps, audio {} ms peak {:.3} underruns {} lost {}, rtt {rtt:.1} ms; {}; sound {}",
                    s.id, f.codec, f.size.0, f.size.1, f.fps, f.shown, f.skipped, f.failed, f.p50, f.p95, q(0.9999), f.mbps, f.audio_ms, s.voice.peak(), s.voice.underruns.load(Relaxed), st.audio_lost.load(Relaxed), st.pace.lock().unwrap().take(), s.voice.flow()
                ));
            }
        }
        self.dirty |= self.m.stats;
        self.redeck();
    }

    /// 試験の操作。実際の窓への入力と同じ道を通す。
    fn scripted(&mut self, c: &str) {
        let mut p = c.split(' ');
        let name = p.next().unwrap_or("");
        let n: Vec<i32> = p.clone().filter_map(|v| v.parse().ok()).collect();
        let l = |n: &[i32]| LPARAM((n[0] as u16 as isize) | (n[1] as u16 as isize) << 16);
        // `deck` か `prefs` を前に付けると、その窓に送る
        let mut to = self.hwnd;
        let pane = match name {
            "deck" => self.side.as_ref().map(|p| p.hwnd),
            "prefs" => self.prefs.as_ref().map(|p| p.pane.hwnd),
            _ => None,
        };
        let name = if matches!(name, "deck" | "prefs") && p.clone().next().is_some() {
            let Some(h) = pane else { return log(format!("no window for: {c}")) };
            to = h;
            p.next().unwrap()
        } else {
            name
        };
        let send = |m: u32, l: LPARAM| unsafe {
            let _ = PostMessageW(Some(to), m, WPARAM(0), l);
        };
        match name {
            // 設定を 1 つ書き換える。`,` は `;` で書く
            "put" => {
                if let Some((k, v)) = c.split_once(' ').and_then(|c| c.1.split_once('=')) {
                    let mut s = self.set.to_store();
                    s.set(k, v.replace(';', ","));
                    self.apply(Settings::from_store(&s));
                }
            }
            "text" => {
                let t = c.split_once("text ").map_or("", |t| t.1);
                for u in t.encode_utf16() {
                    let _ = unsafe { PostMessageW(Some(to), WM_CHAR, WPARAM(u as usize), LPARAM(1)) };
                }
            }
            "page" => self.prefs_page(n[0] as usize),
            "profile" => self.pro(match p.next() {
                Some("new") => Pro::New,
                Some("back") => Pro::Back,
                Some("reset") => Pro::Reset,
                Some("over") => Pro::Over(n[0] as u32),
                Some("delete") => Pro::Delete(n[0] as u32),
                Some("undelete") => Pro::Undelete,
                Some("copy") => Pro::Copy(n[0] as u32),
                _ => Pro::Use(n[0] as u32),
            }),
            "again" => {
                if let Some(k) = self.sources.first().map(|s| s.key) {
                    self.run(Cmd::Again(k));
                }
            }
            "drop" => self.run(Cmd::Disconnect(n[0] as usize)),
            "close" => self.close(),
            "tray" => self.appear(true),
            "write" => self.write(),
            // 前に見たときから変わった設定だけを記録に出す
            "dump" => {
                let now = self.set.to_store().text();
                let old: std::collections::HashSet<&str> = self.dumped.lines().collect();
                let d: Vec<&str> = now.lines().filter(|l| !old.contains(l) && !l.starts_with("trusted.") && !l.starts_with("seed") && !l.starts_with("id=")).collect();
                log(format!("dump {}: {}", p.next().unwrap_or(""), d.join(" | ")));
                self.dumped = now;
            }
            "drag" => {
                let to = |k: i32| l(&[n[0] + (n[2] - n[0]) * k / 4, n[1] + (n[3] - n[1]) * k / 4]);
                send(WM_MOUSEMOVE, to(0));
                send(WM_LBUTTONDOWN, to(0));
                (1..=4).for_each(|k| send(WM_MOUSEMOVE, to(k)));
                send(WM_LBUTTONUP, to(4));
            }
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
            "again" => (self.again, self.quit) = (true, true),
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
                let _ = unsafe { PostMessageW(Some(to), WM_KEYDOWN, WPARAM(code), LPARAM((scan << 16 | 1) as isize)) };
            }
            "right" => send(WM_RBUTTONUP, l(&n)),
            "wheel" => {
                let _ = unsafe { PostMessageW(Some(to), WM_MOUSEWHEEL, WPARAM(((n[0] * 120) as u16 as usize) << 16), LPARAM(0)) };
            }
            "still" => {
                let scene = self.stage.scene.lock().unwrap().clone();
                let r = crate::shot::take(&self.desk.gpu, &scene).and_then(|i| crate::shot::save(&i, &self.o.dir.join("still.png")));
                log(format!("still: {}", r.is_ok()));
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
                    "window {}x{} client {:?} seat={:?} arrange={:?} hidden={} panel={:?} ime={} views={:?} full={} topmost={} overlay={} draws={:?} next={:?} hit={} muted={} volume={:.2} phase={:?}",
                    r.right - r.left,
                    r.bottom - r.top,
                    self.px,
                    self.seat,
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
            let layers = scene.layers(&frames, (w as f32, h as f32));
            // 本体の窓に出している絵。重ねた窓の部品は入らない
            comp.draw(&gpu, &t.rtv, w as f32, h as f32, &scene.back, &layers, scene.ui.as_deref(), scene.under);
            let (w, h, mut px) = self.ui.p.read(&t)?;
            if self.over_on {
                // 重ねた窓の絵を、もう 1 度描いて上に重ねる
                let k = self.ui.p.scale;
                let p = std::mem::replace(&mut self.ui.p, Painter::new(&gpu, Kind::Image, (w, h), k)?);
                self.draw();
                let q = std::mem::replace(&mut self.ui.p, p);
                let (_, _, top) = q.read(q.image().unwrap())?;
                for (a, b) in px.chunks_exact_mut(4).zip(top.chunks_exact(4)) {
                    for i in 0..3 {
                        a[i] = (b[i] as u32 + a[i] as u32 * (255 - b[3] as u32) / 255).min(255) as u8;
                    }
                }
            }
            px.chunks_exact_mut(4).for_each(|q| q[3] = 255);
            for (n, side) in [("deck", true), ("prefs", false)] {
                let Some((sz, k)) = (if side { self.side.as_ref() } else { self.prefs.as_ref().map(|p| &p.pane) }).map(|p| (p.px, p.ui.p.scale)) else { continue };
                let new = Painter::new(&gpu, Kind::Image, sz, k)?;
                let put = |a: &mut App, p: Painter| std::mem::replace(&mut (if side { a.side.as_mut() } else { a.prefs.as_mut().map(|p| &mut p.pane) }).unwrap().ui.p, p);
                let old = put(self, new);
                let t = ms();
                if side { self.draw_deck(t) } else { self.draw_prefs(t) }
                let q = put(self, old);
                let (w, h, mut px) = q.read(q.image().unwrap())?;
                px.chunks_exact_mut(4).for_each(|q| q[3] = 255);
                crate::shot::save(&crate::shot::Image { w, h, px }, &self.o.dir.join(format!("{name}-{n}.png")))?;
            }
            crate::shot::save(&crate::shot::Image { w, h, px }, &self.o.dir.join(format!("{name}.png")))
        })();
        log(format!("snap {name}: {}", r.is_ok()));
        self.dirty = true;
    }
}

/// 端末に求める大きさと、最大のコマ数。
fn ask(s: &Settings) -> (u32, u32, u32) {
    match s.quality {
        Quality::Fast => (1920, 1080, 60),
        Quality::Fine => (3840, 2160, 60),
        Quality::Custom => (s.width, s.height, s.fps),
    }
}
/// 番号なしで通す端末。毎回番号を求める設定では、誰も通さない。
fn known(s: &Settings) -> Vec<[u8; 32]> {
    if s.pin == Pin::Always {
        vec![]
    } else {
        s.trusted.iter().map(|t| t.0).collect()
    }
}
