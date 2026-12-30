use std::sync::{Arc, Mutex};
use windows::core::*;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::*;
use windows::Win32::System::WinRT::Direct3D11::*;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn find(class: &str) -> HWND {
    let c = HSTRING::from(class);
    unsafe { FindWindowW(&c, None) }.expect("窓がない")
}
pub fn pid_of(class: &str) -> u32 {
    let mut p = 0;
    unsafe { GetWindowThreadProcessId(find(class), Some(&mut p)) };
    p
}
pub fn qpc_ms() -> f64 {
    let (mut c, mut f) = (0, 0);
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    c as f64 * 1000.0 / f as f64
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, w, l)
}

/// 相手の窓の真上に、同じ大きさの不透明な窓を置く。ほかの窓に隠れた状態を作る。
unsafe fn cover(r: RECT) -> HWND {
    let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
    let c = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: w!("ProbeCover"), hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(6 as *mut _), ..Default::default() };
    RegisterClassW(&c);
    let h = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST, w!("ProbeCover"), w!("cover"), WS_POPUP, r.left - 10, r.top - 10, r.right - r.left + 20, r.bottom - r.top + 20, None, None, Some(inst), None).unwrap();
    let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
    h
}

struct Ship {
    ctx: ID3D11DeviceContext,
    dev: ID3D11Device,
    wdev: IDirect3DDevice,
    stage: Mutex<Option<(ID3D11Texture2D, u32, u32)>>,
}
unsafe impl Send for Ship {}

#[derive(Default)]
struct Seen {
    times: Vec<f64>,
    /// (絵に書かれた番号, 取り込みに届いた時刻)
    marks: Vec<(u32, f64)>,
    dark: usize,
    size: (u32, u32),
    last: Vec<u8>,
}

/// 映像の下端に並べた 16 個の白黒から、コマの番号を読む。
fn mark(px: &[u8], pitch: usize, w: usize, h: usize) -> u32 {
    let y = h * 31 / 32;
    (0..16).fold(0, |n, i| n | ((px[y * pitch + (w * (2 * i + 1) / 32) * 4 + 1] > 128) as u32) << i)
}

/// 画面の外にある、試験用の窓だけを対象にする。
pub unsafe fn open(class: &str) -> HWND {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let _ = RoInitialize(RO_INIT_MULTITHREADED);
    let hwnd = find(class);
    let mut r = RECT::default();
    let _ = GetWindowRect(hwnd, &mut r);
    assert!(r.left >= 15000, "画面の外にない窓は対象にしない");
    hwnd
}
pub unsafe fn device() -> (ID3D11Device, ID3D11DeviceContext, IDirect3DDevice) {
    let (mut dev, mut ctx) = (None, None);
    D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx)).unwrap();
    let (dev, ctx) = (dev.unwrap(), ctx.unwrap());
    let mt: windows::Win32::Graphics::Direct3D11::ID3D11Multithread = ctx.cast().unwrap();
    let _ = mt.SetMultithreadProtected(true);
    let wdev = CreateDirect3D11DeviceFromDXGIDevice(&dev.cast::<IDXGIDevice>().unwrap()).unwrap().cast().unwrap();
    (dev, ctx, wdev)
}
pub unsafe fn item_for(h: HWND) -> GraphicsCaptureItem {
    factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().unwrap().CreateForWindow(h).unwrap()
}

pub fn run(class: &str, secs: f64, out: Option<String>, hide: bool, every: Option<f64>) {
    unsafe {
        let hwnd = open(class);
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd, &mut r);
        let (dev, ctx, wdev) = device();
        let item = item_for(hwnd);
        let mut size = item.Size().unwrap();
        println!("title {:?} capture size {}x{} window {}x{}", item.DisplayName().unwrap().to_string(), size.Width, size.Height, r.right - r.left, r.bottom - r.top);
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&wdev, DirectXPixelFormat::B8G8R8A8UIntNormalized, 3, size).unwrap();
        let ses = pool.CreateCaptureSession(&item).unwrap();
        let _ = ses.SetIsBorderRequired(false);
        let _ = ses.SetIsCursorCaptureEnabled(false);
        if let Some(ms) = every {
            println!("min interval {ms} ms: {:?}", ses.SetMinUpdateInterval(windows::Foundation::TimeSpan { Duration: (ms * 1e4) as i64 }).is_ok());
        }
        let top = hide.then(|| cover(r));
        let seen = Arc::new(Mutex::new(Seen::default()));
        let s2 = seen.clone();
        let ship = Ship { ctx, dev, wdev, stage: Mutex::new(None) };
        let sz = Mutex::new(size);
        pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |p, _| {
            let Ship { ctx, dev: d2, wdev: w2, stage } = &ship;
            let p = p.unwrap();
            let f = p.TryGetNextFrame()?;
            let now = qpc_ms();
            let c = f.ContentSize()?;
            let mut old = sz.lock().unwrap();
            if (c.Width, c.Height) != (old.Width, old.Height) {
                *old = c;
                p.Recreate(w2, DirectXPixelFormat::B8G8R8A8UIntNormalized, 3, c)?;
                return Ok(());
            }
            let t: ID3D11Texture2D = f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
            let mut d = D3D11_TEXTURE2D_DESC::default();
            t.GetDesc(&mut d);
            let mut st = stage.lock().unwrap();
            if st.as_ref().is_none_or(|s| (s.1, s.2) != (d.Width, d.Height)) {
                let sd = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, MiscFlags: 0, ..d };
                let mut n = None;
                d2.CreateTexture2D(&sd, None, Some(&mut n))?;
                *st = Some((n.unwrap(), d.Width, d.Height));
            }
            let s = &st.as_ref().unwrap().0;
            ctx.CopyResource(s, &t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(s, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let (w, h, pitch) = (d.Width as usize, d.Height as usize, m.RowPitch as usize);
            let px = std::slice::from_raw_parts(m.pData as *const u8, pitch * h);
            let mut g = s2.lock().unwrap();
            g.times.push(now);
            let step = (w * h / 4000).max(1);
            let bright = (0..w * h).step_by(step).filter(|i| { let o = (i / w) * pitch + (i % w) * 4; px[o].max(px[o + 1]).max(px[o + 2]) > 24 }).count();
            g.dark += (bright * step < w * h / 50) as usize;
            g.marks.push((mark(px, pitch, w, h), now));
            g.size = (d.Width, d.Height);
            if g.times.len() % 30 == 1 {
                g.last = (0..h).flat_map(|y| px[y * pitch..y * pitch + w * 4].to_vec()).collect();
            }
            ctx.Unmap(s, 0);
            Ok(())
        })).unwrap();
        ses.StartCapture().unwrap();
        let end = std::time::Instant::now();
        let mut m = MSG::default();
        while end.elapsed().as_secs_f64() < secs {
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = ses.Close();
        let _ = pool.Close();
        if let Some(h) = top {
            let _ = DestroyWindow(h);
        }
        size.Width = 0;
        let g = seen.lock().unwrap();
        let n = g.times.len();
        let fps = if n > 1 { (n - 1) as f64 * 1000.0 / (g.times[n - 1] - g.times[0]) } else { 0.0 };
        let mut gap: Vec<f64> = g.times.windows(2).map(|w| w[1] - w[0]).collect();
        gap.sort_by(f64::total_cmp);
        println!("frames {n} fps {fps:.1} dark {} size {}x{} gap p50 {:.1} p99 {:.1} max {:.1} ms covered {hide}", g.dark, g.size.0, g.size.1, gap.get(gap.len() / 2).unwrap_or(&0.0), gap.get(gap.len() * 99 / 100).unwrap_or(&0.0), gap.last().unwrap_or(&0.0));
        if let Some(o) = out {
            std::fs::write(format!("{o}.bgra"), &g.last).unwrap();
            std::fs::write(format!("{o}.size"), format!("{}x{}", g.size.0, g.size.1)).unwrap();
            let l: String = g.marks.iter().map(|m| format!("{} {:.3}\n", m.0, m.1)).collect();
            std::fs::write(format!("{o}.marks"), l).unwrap();
        }
    }
}
