//! 細い一本: 受信 → 復号 → 表示。
use crate::gfx::*;
use crate::source::*;
use crate::stage::*;
use crate::util::*;
use receiver_core::airplay::Profile;
use receiver_core::pairing::Identity;
use receiver_core::server::*;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, RwLock};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

struct Desk {
    gpu: Arc<Gpu>,
    wake: Arc<Event>,
    list: Mutex<Vec<Arc<Source>>>,
}
impl Host for Desk {
    fn pin_changed(&self, _: Option<&str>) {}
    fn is_trusted(&self, _: &[u8; 32]) -> bool {
        true
    }
    fn trust(&self, _: [u8; 32], _: &DeviceInfo) {}
    fn open_source(&self, id: SourceId, d: &DeviceInfo) -> Option<Arc<dyn Sink>> {
        let s = Source::new(id, d.clone(), self.gpu.clone(), crate::audio::SILENT, self.wake.clone());
        self.list.lock().unwrap().push(s.clone());
        Some(Arc::new(Port(s)))
    }
    fn log(&self, l: &str) {
        log(l);
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, w, l)
}

pub fn main() {
    let a: Vec<String> = std::env::args().collect();
    let get = |k: &str| a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).cloned();
    log_to(std::path::Path::new(&get("--log").unwrap()));
    let secs: u64 = get("--seconds").and_then(|s| s.parse().ok()).unwrap_or(20);
    let size: (u32, u32) = (1920, 1080);
    unsafe {
        crate::keep_running();
        crate::thread_role(crate::Role::Media);
        MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap();
        for x in adapters() {
            log(format!("adapter {}", x.name));
        }
        let gpu = Arc::new(Gpu::new(&get("--gpu").unwrap_or_default()).unwrap());
        log(format!("using {} hevc={}", gpu.name, crate::decode::has_hevc()));
        let inst = GetModuleHandleW(None).unwrap();
        let c = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst.into(), lpszClassName: w!("thin"), ..Default::default() };
        RegisterClassW(&c);
        // 画面の外。所有者には見えず、フォーカスも取らない
        let h = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("thin"), w!("thin"), WS_POPUP, 20000, 20000, size.0 as i32, size.1 as i32, None, None, Some(inst.into()), None).unwrap();
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        let wake = Arc::new(Event::new());
        let scene = Scene { size, arrange: Default::default(), wipe: Default::default(), back: Backdrop::Black, sources: [None, None], smooth: get("--smooth").is_some(), animate: false, live: false };
        let stage = Stage::start(gpu.clone(), h, scene, wake.clone());
        let id = Identity::from_seed(&[3; 32]);
        let p = Profile { name: "thin".into(), device_id: [2, 0, 0, 0, 0, 9], pi: "x".into(), public_key: id.public(), pin: false, hevc: true, width: 1920, height: 1080, fps: 60 };
        let desk = Arc::new(Desk { gpu, wake, list: Mutex::default() });
        let srv = Server::start(&["127.0.0.1".parse().unwrap()], 7123, Arc::new(RwLock::new(p)), id, desk.clone()).unwrap();
        log(format!("port {}", srv.port()));
        let t = std::time::Instant::now();
        let mut last = std::time::Instant::now();
        let mut prev = [(0u64, 0u64); 2];
        let mut m = MSG::default();
        while t.elapsed().as_secs() < secs {
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            let l: Vec<_> = desk.list.lock().unwrap().iter().filter(|s| s.closed.lock().unwrap().is_none()).cloned().collect();
            stage.update(|s| {
                for i in 0..2 {
                    s.sources[i] = l.get(i).map(|x| (x.clone(), Default::default()));
                }
            });
            if last.elapsed().as_millis() >= 2000 {
                let dt = last.elapsed().as_secs_f64();
                last = std::time::Instant::now();
                for (i, s) in l.iter().enumerate().take(2) {
                    let mut v: Vec<u32> = s.stats.times.lock().unwrap().iter().map(|x| x.1).collect();
                    v.sort();
                    let q = |p: f64| v.get((v.len() as f64 * p) as usize).copied().unwrap_or(0) as f64 / 1e6;
                    let (r, sh) = (s.stats.received.load(Relaxed), s.stats.shown.load(Relaxed));
                    log(format!("[{i}] recv {:.1} show {:.1} fps skip {} fail {} queue {} ms p50 {:.2} p95 {:.2} p99 {:.2} max {:.2}", (r - prev[i].0) as f64 / dt, (sh - prev[i].1) as f64 / dt, s.stats.skipped.load(Relaxed), s.stats.failed.load(Relaxed), s.queued(), q(0.5), q(0.95), q(0.99), q(1.0 - 1e-9)));
                    prev[i] = (r, sh);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        drop(srv);
        stage.stop();
    }
}
