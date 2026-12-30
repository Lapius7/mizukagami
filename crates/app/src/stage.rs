//! 映像を出す窓の描画スレッド。新しいフレームか配置の変更があったときだけ描く。

use crate::decode::Frame;
use crate::gfx::{Backdrop, Compositor, Gpu, Layer};
use crate::source::Source;
use crate::util::{log, Event};
use receiver_core::clock::now_ns;
use receiver_core::layout::{compose, Arrange, Rect, View, Wipe};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::WaitForSingleObject;

#[derive(Clone, Debug)]
pub struct Scene {
    pub size: (u32, u32),
    pub arrange: Arrange,
    pub wipe: Wipe,
    pub back: Backdrop,
    /// 主画面、副画面の順。
    pub sources: [Option<(Arc<Source>, View)>; 2],
    /// 画面の書き換えに合わせて順に出す(遅れるが追い越しが減る)。
    pub smooth: bool,
    pub animate: bool,
    /// ワイプを動かしている間は、指の位置にそのまま付いていく。
    pub live: bool,
}

pub type Frames = [Option<Arc<Frame>>; 2];

impl Scene {
    pub fn frames(&self) -> Frames {
        self.sources.each_ref().map(|s| s.as_ref().and_then(|s| s.0.latest.lock().unwrap().clone()))
    }
    /// 各映像の、切り抜きと回転を済ませた大きさ。
    pub fn sizes(&self, frames: &Frames) -> [Option<(f32, f32)>; 2] {
        std::array::from_fn(|i| {
            let (f, (_, v)) = (frames[i].as_ref()?, self.sources[i].as_ref()?);
            Some(v.size(f.info.width as f32, f.info.height as f32))
        })
    }
    /// 重ねる順に並べる。`motion` は、置き場所に動きを付ける。
    pub fn layers<'a>(
        &self,
        frames: &'a Frames,
        (w, h): (f32, f32),
        motion: impl FnOnce([Option<Rect>; 2]) -> [Option<(Rect, f32)>; 2],
    ) -> Vec<Layer<'a>> {
        let [a, b] = self.sizes(frames);
        let (a, b) = compose(w, h, self.arrange, a, b, &self.wipe);
        let rects = motion([a, b]);
        let mut v = vec![];
        for i in 0..2 {
            if let (Some(f), Some((rect, alpha)), Some((_, view))) = (&frames[i], rects[i], &self.sources[i]) {
                let small = i == 1 && self.arrange == Arrange::Wipe && frames[0].is_some();
                v.push(Layer { frame: f, view: *view, rect, radius: if small { wipe_radius(&rect) } else { 0.0 }, alpha, edge: None });
            }
        }
        v
    }
}

pub fn wipe_radius(r: &Rect) -> f32 {
    (r.w.min(r.h) * 0.045).clamp(4.0, 18.0)
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Source({})", self.id)
    }
}

pub struct Stage {
    pub scene: Mutex<Scene>,
    pub wake: Arc<Event>,
    quit: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

struct Chain {
    chain: IDXGISwapChain2,
    waitable: HANDLE,
    rtv: Option<ID3D11RenderTargetView>,
    size: (u32, u32),
}

const FLAGS: DXGI_SWAP_CHAIN_FLAG = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;

impl Chain {
    fn new(gpu: &Gpu, hwnd: HWND, size: (u32, u32)) -> Result<Chain> {
        unsafe {
            let f: IDXGIFactory2 = gpu.dev.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let d = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0.max(8),
                Height: size.1.max(8),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Flags: FLAGS.0 as u32,
                ..Default::default()
            };
            let c = f.CreateSwapChainForHwnd(&gpu.dev, hwnd, &d, None, None)?;
            let _ = f.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES);
            let chain: IDXGISwapChain2 = c.cast()?;
            chain.SetMaximumFrameLatency(1)?;
            let waitable = chain.GetFrameLatencyWaitableObject();
            Ok(Chain { chain, waitable, rtv: None, size: (d.Width, d.Height) })
        }
    }
    fn target(&mut self, gpu: &Gpu, size: (u32, u32)) -> Result<ID3D11RenderTargetView> {
        unsafe {
            let size = (size.0.max(8), size.1.max(8));
            if size != self.size {
                self.rtv = None;
                self.chain.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, FLAGS)?;
                self.size = size;
            }
            if self.rtv.is_none() {
                let t: ID3D11Texture2D = self.chain.GetBuffer(0)?;
                gpu.dev.CreateRenderTargetView(&t, None, Some(&mut self.rtv))?;
            }
            Ok(self.rtv.clone().unwrap())
        }
    }
}

struct Ship(HWND);
unsafe impl Send for Ship {}

impl Stage {
    pub fn start(gpu: Arc<Gpu>, hwnd: HWND, scene: Scene, wake: Arc<Event>) -> Arc<Stage> {
        let s = Arc::new(Stage { scene: Mutex::new(scene), wake, quit: AtomicBool::new(false), thread: Mutex::new(None) });
        let (s2, h) = (s.clone(), Ship(hwnd));
        let t = std::thread::Builder::new().name("render".into()).spawn(move || {
            let h = h;
            crate::thread_role(crate::Role::Media);
            if let Err(e) = s2.run(&gpu, h.0) {
                log(format!("render stopped: {:08x}", e.code().0));
            }
        });
        *s.thread.lock().unwrap() = t.ok();
        s
    }

    pub fn update(&self, f: impl FnOnce(&mut Scene)) {
        f(&mut self.scene.lock().unwrap());
        self.wake.set();
    }

    pub fn stop(&self) {
        self.quit.store(true, Release);
        self.wake.set();
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }

    fn run(&self, gpu: &Gpu, hwnd: HWND) -> Result<()> {
        let comp = Compositor::new(gpu)?;
        let mut chain = Chain::new(gpu, hwnd, self.scene.lock().unwrap().size)?;
        let mut shown: [Option<(u32, u64)>; 2] = [None, None];
        let mut anim = Animation::default();
        loop {
            self.wake.wait(if anim.running { 4 } else { 1000 });
            if self.quit.load(Acquire) {
                return Ok(());
            }
            let smooth = self.scene.lock().unwrap().smooth;
            if smooth || anim.running {
                unsafe { WaitForSingleObject(chain.waitable, 100) };
            }
            let scene = self.scene.lock().unwrap().clone();
            // 待った後で取るので、いちばん新しいフレームになる
            let frames = scene.frames();
            let (w, h) = (scene.size.0 as f32, scene.size.1 as f32);
            let layers = scene.layers(&frames, (w, h), |to| anim.step(to, scene.size, scene.animate && !scene.live));
            let t0 = now_ns();
            let rtv = chain.target(gpu, scene.size)?;
            comp.draw(gpu, &rtv, w, h, scene.back, &layers);
            drop(rtv);
            let t1 = now_ns();
            let r = unsafe { chain.chain.Present(smooth as u32, DXGI_PRESENT(0)) };
            if r.is_err() {
                return Err(r.into());
            }
            let now = now_ns();
            if now - t0 > 8_000_000 {
                log(format!("SLOW draw {:.1} present {:.1}", (t1 - t0) as f64 / 1e6, (now - t1) as f64 / 1e6));
            }
            for i in 0..2 {
                let (Some(f), Some((s, _))) = (&frames[i], &scene.sources[i]) else { continue };
                let last = shown[i].filter(|l| l.0 == s.id).map(|l| l.1);
                if last != Some(f.at.seq) {
                    s.stats.show(f, now, last.filter(|l| *l < f.at.seq));
                    shown[i] = Some((s.id, f.at.seq));
                }
            }
        }
    }
}

/// 配置が変わったときの動き。窓の大きさが変わったときは追わずに合わせる。
#[derive(Default)]
struct Animation {
    from: [Option<Rect>; 2],
    now: [Option<Rect>; 2],
    to: [Option<Rect>; 2],
    size: (u32, u32),
    start: u64,
    running: bool,
}

const MOVE: u64 = 220_000_000;

impl Animation {
    fn step(&mut self, to: [Option<Rect>; 2], size: (u32, u32), on: bool) -> [Option<(Rect, f32)>; 2] {
        let t = now_ns();
        if to != self.to {
            let jump = !on || size != self.size;
            self.from = if jump { to } else { self.now };
            self.to = to;
            self.start = if jump { 0 } else { t };
            self.size = size;
        }
        let k = ((t - self.start) as f32 / MOVE as f32).min(1.0);
        self.running = k < 1.0;
        let e = 1.0 - (1.0 - k).powi(4);
        let mut out = [None, None];
        for i in 0..2 {
            out[i] = match (self.from[i], self.to[i]) {
                (Some(a), Some(b)) => Some((a.lerp(&b, e), 1.0)),
                (None, Some(b)) => Some((b, e)),
                _ => None,
            };
            self.now[i] = out[i].map(|o| o.0);
        }
        out
    }
}
