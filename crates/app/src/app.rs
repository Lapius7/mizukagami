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
use receiver_core::layout::{compose, window_size, Rect};
use receiver_core::pairing::Identity;
use receiver_core::server::{Closed, DeviceInfo, Host, Sink, SourceId};
use receiver_core::settings::{Action, Back, Device, Key, Lang, Quality, Settings, Shape, Store};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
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
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) };
    static ASPECT: Cell<f32> = const { Cell::new(0.0) };
    static FULL: Cell<bool> = const { Cell::new(false) };
    static CURSOR: Cell<Cursor> = const { Cell::new(Cursor::Arrow) };
    static MODAL: Cell<bool> = const { Cell::new(false) };
    static TEST: Cell<bool> = const { Cell::new(false) };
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
        _ => DefWindowProcW(h, m, wp, l),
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
        WM_WINDOWPOSCHANGED => {
            let r = DefWindowProcW(h, m, wp, l);
            if MODAL.get() {
                pump();
            }
            return r;
        }
        WM_DPICHANGED => {
            if !FULL.get() {
                let r = &*(l.0 as *const RECT);
                let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            push(Ev::Dpi);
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
            push(Ev::Key(wp.0 as u16));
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

pub struct App {
    o: Opts,
    hwnd: HWND,
    over: HWND,
    over_on: bool,
    stage: Arc<Stage>,
    ui: Ui,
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
    quit: bool,
    start: f64,
}

pub fn run(o: Opts) {
    unsafe {
        let _ = std::fs::create_dir_all(&o.dir);
        TEST.set(o.test.is_some());
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let mutex = wide(&format!("Local\\{}", brand::ID));
        let class = if o.test.is_some() { CLASS_TEST } else { CLASS };
        let _one = o.test.is_none().then(|| windows::Win32::System::Threading::CreateMutexW(None, false, PCWSTR(mutex.as_ptr())));
        if o.test.is_none() && GetLastError() == ERROR_ALREADY_EXISTS {
            // すでに動いている方を手前に出す
            if let Ok(h) = FindWindowW(CLASS, None) {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                post(h.0 as isize, WM_SHOW);
            }
            return;
        }
        log_to(&o.dir.join("log.txt"));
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
        let dpi = GetDpiForWindow(hwnd) as f32 / 96.0;
        let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cyBottomHeight: 1, ..Default::default() });
        let sq = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &sq as *const _ as *const _, 4);
        let none = 0xfffffffeu32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &none as *const _ as *const _, 4);
        let over = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW, w!("MizukagamiOverlay"), None, WS_POPUP, 0, 0, 100, 100, Some(hwnd), None, Some(inst), None).unwrap();
        if set.share_safe {
            if let Err(e) = SetWindowDisplayAffinity(over, WDA_EXCLUDEFROMCAPTURE) {
                log(format!("capture exclusion failed: {:08x}", e.code().0));
            }
        }
        let area = 1120.0 * 630.0 * dpi * dpi;
        let (w, h) = (1120.0 * dpi, 630.0 * dpi);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut mi);
        let wa = mi.rcWork;
        let (w, h) = window_size(area, w, h, ((wa.right - wa.left) as f32 * 0.92, (wa.bottom - wa.top) as f32 * 0.92), 160.0 * dpi);
        let (x, y) = if o.test.is_some() { (20000, 20000) } else { (wa.left + (wa.right - wa.left - w as i32) / 2, wa.top + (wa.bottom - wa.top - h as i32) / 2) };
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
        };
        let stage = Stage::start(gpu.clone(), hwnd, scene, wake);
        let painter = match Painter::new(&gpu, Kind::Layered(over), px, dpi) {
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
            frameless: false,
            panel: None,
            keys: Action::ALL.iter().zip(&set.keys).map(|(a, k)| (*a, key_name(*k, words))).collect(),
        };
        let mut app = App {
            hwnd,
            over,
            over_on: false,
            stage,
            ui: Ui::new(painter, LIGHT),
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
            quit: false,
            start: ms(),
            o,
        };
        app.save();
        app.theme();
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
        app.save();
        let _ = ShowWindow(app.over, SW_HIDE);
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

    fn theme(&mut self) {
        use receiver_core::settings::Theme;
        let dark = match self.set.theme {
            Theme::System => system_dark(),
            Theme::Light => false,
            Theme::Dark => true,
        };
        self.ui.t = if dark { DARK } else { LIGHT };
        self.ui.still = self.set.reduce_motion || system_still();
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

    fn wait(&self) -> u32 {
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
        self.sync();
        self.glide();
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
                // Tab で部品を選んでいる間は、矢印を部品に渡す
                let arrow = self.ui.ring && self.ui.focus != 0 && (0x25..=0x28).contains(&c);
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
                Note::Trust(k, name) => {
                    self.set.trusted.push((k, name));
                    // 覚える端末の数には上限を設ける
                    while self.set.trusted.len() > 64 {
                        self.set.trusted.remove(0);
                    }
                    self.save();
                }
                Note::Open(s) => {
                    let d = self.set.devices.entry(safe(&s.device.id)).or_insert_with(Device::default);
                    d.name = s.device.name.clone();
                    let main = d.main;
                    if main && !self.sources.is_empty() || self.sources.is_empty() {
                        // 前に主画面だった端末は、つなぎ直しても主画面に戻す
                        let first = self.sources.is_empty() || !self.device(0).main;
                        self.sources.insert(if first { 0 } else { self.sources.len() }, s);
                    } else {
                        self.sources.push(s);
                    }
                    self.voices();
                    self.save();
                }
            }
        }
        let mut gone = vec![];
        self.sources.retain(|s| {
            let c = *s.closed.lock().unwrap();
            if let Some(c) = c {
                gone.push((s.device.name.clone(), c));
            }
            c.is_none()
        });
        for (n, c) in gone {
            let w = self.m.w;
            match c {
                Closed::Ended => self.toast(format!("{n}{}", w.t(" のミラーリングが終わりました", " stopped mirroring")), Tone::Info, None),
                Closed::Lost => self.toast(format!("{n}{}", w.t(" との通信が途切れました", " was disconnected")), Tone::Bad, None),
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

    /// 映している間は、画面を消さない。
    fn awake(&self) {
        let f = if self.sources.is_empty() { ES_CONTINUOUS } else { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED };
        unsafe { SetThreadExecutionState(f) };
    }

    /// 受信の状態と窓の大きさを、画面と表示に反映する。
    fn sync(&mut self) {
        let mut r = RECT::default();
        let min = unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
            IsIconic(self.hwnd).as_bool()
        };
        if !min && r.right > 0 && r.bottom > 0 {
            self.px = (r.right as u32, r.bottom as u32);
        }
        let live = self.sources.iter().any(|s| s.latest.lock().unwrap().is_some());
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
        let feeds: [Option<Feed>; 2] = std::array::from_fn(|i| {
            let s = self.sources.get(i)?;
            let d = self.device(i);
            let f = s.latest.lock().unwrap().clone();
            let info = f.as_ref().map(|f| f.info);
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
                view: d.view,
                volume: d.volume,
                muted: self.muted(i),
                delay_ms: d.delay_ms,
                paused: false,
                rect: None,
                thumb: None,
            });
            Some(Feed { codec, size: info.map_or((0, 0), |i| (i.width, i.height)), view: d.view, volume: d.volume, muted: self.muted(i), delay_ms: d.delay_ms, paused: !s.active.load(Relaxed), ..base })
        });
        self.m.feeds = feeds;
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
        ASPECT.set(shape.map_or(0.0, |s| s.0 / s.1));
        if shape.is_some() && self.shape.map(|s| s.0 / s.1) != shape.map(|s| s.0 / s.1) {
            let s = shape.unwrap();
            log(format!("shape {:.3}", s.0 / s.1));
            self.fit(s);
        }
        if shape.is_some() || self.sources.is_empty() {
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
        let list: [_; 2] = std::array::from_fn(|i| self.sources.get(i).map(|s| (s.clone(), self.device(i).view)));
        let changed = {
            let s = self.stage.scene.lock().unwrap();
            let ids = |l: &[Option<(Arc<Source>, receiver_core::layout::View)>; 2]| l.each_ref().map(|x| x.as_ref().map(|x| (x.0.id, x.1)));
            s.size != self.px || s.back != back || ids(&s.sources) != ids(&list) || s.wipe != self.m.wipe || s.arrange != self.m.arrange.into()
        };
        if changed {
            let (size, arrange, wipe) = (self.px, self.m.arrange, self.m.wipe);
            self.stage.update(|s| {
                s.size = size;
                s.back = back;
                s.arrange = arrange.into();
                s.wipe = wipe;
                s.sources = list;
            });
            self.dirty = true;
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
        let _ = unsafe { GetClientRect(self.hwnd, &mut r) };
        if r.right > 0 && r.bottom > 0 && (r.right as u32, r.bottom as u32) != self.px {
            self.px = (r.right as u32, r.bottom as u32);
            let px = self.px;
            self.stage.update(|s| s.size = px);
            self.dirty = true;
        }
    }

    fn draw(&mut self) {
        let now = ms();
        self.drawn = now;
        self.dirty = false;
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                self.draw_at = None;
                return;
            }
            let mut r = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut r);
            let mut p = POINT::default();
            let _ = ClientToScreen(self.hwnd, &mut p);
            let mut o = RECT::default();
            let _ = GetWindowRect(self.over, &mut o);
            if (o.left, o.top, o.right - o.left, o.bottom - o.top) != (p.x, p.y, r.right, r.bottom) {
                let _ = SetWindowPos(self.over, None, p.x, p.y, r.right, r.bottom, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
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
        if let Err(e) = self.ui.p.resize(self.px, scale) {
            log(format!("overlay resize: {:08x}", e.code().0));
        }
        let paper = self.paper();
        self.ui.begin(now);
        let (ov, m) = (&mut self.overlay, &self.m);
        let r = self.ui.paint(Color(0.0, 0.0, 0.0, 0.0), 0, |ui| {
            let n = ov.draw(ui, m, &paper);
            ov.drag_window(ui, m);
            n
        });
        CURSOR.set(self.ui.cursor);
        self.ui.end_input();
        match r {
            Ok(n) => self.draw_at = n,
            Err(e) => {
                log(format!("overlay draw: {:08x}", e.code().0));
                self.draw_at = Some(now + 1000.0);
            }
        }
        if self.overlay.visible != self.over_on {
            self.over_on = self.overlay.visible;
            let _ = unsafe { ShowWindow(self.over, if self.over_on { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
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
            Cmd::CancelPin => self.pin = None,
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
            Cmd::View(i, v) => self.edit(i, |d| d.view = v),
            Cmd::Panel(p) => self.m.panel = p,
        }
    }

    fn act(&mut self, a: Action) {
        log(format!("action {}", a.key()));
        match a {
            Action::Fullscreen if self.m.phase == Phase::Live || self.m.full => self.fullscreen(),
            Action::Topmost => unsafe {
                self.m.topmost = !self.m.topmost;
                let z = if self.m.topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
                let _ = SetWindowPos(self.hwnd, Some(z), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            },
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
            Action::HideWipe => self.m.wipe.hidden = !self.m.wipe.hidden,
            _ => {}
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
                    "stats #{} {} {}x{} received {:.1} shown {:.1} fps, dropped {} failed {}, p50 {:.1} p95 {:.1} max {:.1} ms, {:.1} Mbps, audio {} ms peak {:.3} underruns {} lost {}, rtt {rtt:.1} ms",
                    s.id, f.codec, f.size.0, f.size.1, f.fps, f.shown, f.skipped, f.failed, f.p50, f.p95, q(0.9999), f.mbps, f.audio_ms, s.voice.peak(), s.voice.underruns.load(Relaxed), st.audio_lost.load(Relaxed)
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
                    "window {}x{} client {:?} full={} topmost={} overlay={} hit={} muted={} volume={:.2} phase={:?}",
                    r.right - r.left,
                    r.bottom - r.top,
                    self.px,
                    self.m.full,
                    ex & WS_EX_TOPMOST.0 != 0,
                    IsWindowVisible(self.over).as_bool(),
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
            let layers = scene.layers(&frames, (w as f32, h as f32), |r| r.map(|r| r.map(|r| (r, 1.0))));
            comp.draw(&gpu, &t.rtv, w as f32, h as f32, scene.back, &layers);
            let mut p = Painter::new(&gpu, Kind::Image, self.px, self.ui.p.scale)?;
            std::mem::swap(&mut self.ui.p, &mut p);
            let paper = self.paper();
            self.ui.begin(ms());
            let (ov, m) = (&mut self.overlay, &self.m);
            let r = self.ui.paint(Color(0.0, 0.0, 0.0, 0.0), 0, |ui| {
                let k = ui.p.scale;
                ui.p.picture(&t, Rect::new(0.0, 0.0, w as f32 / k, h as f32 / k), 0.0);
                ov.draw(ui, m, &paper)
            });
            std::mem::swap(&mut self.ui.p, &mut p);
            r?;
            let (w, h, mut px) = p.read(p.image().unwrap())?;
            px.chunks_exact_mut(4).for_each(|q| q[3] = 255);
            crate::shot::save(&crate::shot::Image { w, h, px }, &self.o.dir.join(format!("{name}.png")))
        })();
        log(format!("snap {name}: {}", r.is_ok()));
        self.dirty = true;
    }
}

/// 動作を確かめた操作。画面とショートカットの両方で、ここにあるものだけを使えるようにする。
pub const READY: &[Action] = &[Action::Fullscreen, Action::Topmost, Action::Mute, Action::VolumeUp, Action::VolumeDown, Action::Stats, Action::Swap, Action::HideWipe];

fn safe(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric()).take(40).collect()
}
