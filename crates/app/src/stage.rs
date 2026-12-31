//! 映像を出す窓の描画スレッド。新しいフレームか配置の変更があったときだけ描く。

use crate::decode::Frame;
use crate::director::Director;
use crate::gfx::{one_device, Backdrop, Compositor, Finish, Gpu, Layer, Target};
use crate::source::Source;
use crate::util::{log, Event};
use receiver_core::clock::now_ns;
use receiver_core::layout::{compose, side, Arrange, Rect, View, Views, Wipe};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::WaitForSingleObject;

/// 待機画面に描いた端末。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Port {
    /// 画面の場所(画素)と、角の丸み。
    pub glass: Rect,
    pub radius: f32,
    pub edge: f32,
    pub body: [f32; 3],
    pub color: [f32; 3],
}

#[derive(Clone, Debug)]
pub struct Scene {
    pub size: (u32, u32),
    pub arrange: Arrange,
    pub wipe: Wipe,
    pub back: Backdrop,
    /// 主画面、副画面の色と縁取り。
    pub finish: [Finish; 2],
    /// 主画面、副画面の順。
    pub sources: [Option<(Arc<Source>, Views)>; 2],
    /// 画面の書き換えに合わせて順に出す(遅れるが追い越しが減る)。
    pub smooth: bool,
    pub animate: bool,
    /// 場所と大きさも動かす。切ると、濃さだけが変わる。
    pub motion: bool,
    /// ワイプや切り抜きの枠を動かしている間は、指の位置にそのまま付いていく。
    pub live: bool,
    /// 小さく重ねた映像を、つかんでいる。
    pub held: bool,
    /// 離したときの速さ(1 秒あたりの画素)。
    pub fling: [f32; 2],
    /// 待機画面に描いた端末の画面。映像はここから広がり、終わるとここへ戻る。
    pub dock: Option<Port>,
    /// 隠した映像を戻すボタン。
    pub pocket: Option<Rect>,
    /// `ui` を映像の下に敷く。待機画面と入れ替わる間に使う。
    pub under: bool,
    /// 映像の上に載せる、画面の部品の絵。同じ 1 回の表示で出すので、映像とずれない。
    pub ui: Option<Arc<Target>>,
    /// 切れた映像。ぼかして暗くする。
    pub soft: [bool; 2],
    /// 変更の通し番号。
    pub stamp: u64,
}

pub type Frames = [Option<Arc<Frame>>; 2];

impl Scene {
    /// 部品の絵と通し番号のほかが同じか。
    pub fn same(&self, o: &Scene) -> bool {
        let who = |s: &Scene| s.sources.each_ref().map(|s| s.as_ref().map(|s| (s.0.id, s.1)));
        who(self) == who(o)
            && (self.size, self.arrange, self.wipe, &self.back, self.finish) == (o.size, o.arrange, o.wipe, &o.back, o.finish)
            && (self.smooth, self.animate, self.motion, self.live, self.held, self.soft) == (o.smooth, o.animate, o.motion, o.live, o.held, o.soft)
            && (self.dock, self.pocket, self.under) == (o.dock, o.pocket, o.under)
    }
    pub fn frames(&self) -> Frames {
        self.sources.each_ref().map(|s| s.as_ref().and_then(|s| s.0.picture()))
    }
    /// 各映像の見せ方。コマの縦横で選ぶので、途中で向きが変わった最初のコマから合う。
    pub fn views(&self, frames: &Frames) -> [View; 2] {
        std::array::from_fn(|i| match (&frames[i], &self.sources[i]) {
            (Some(f), Some((_, v))) => v[side(f.info.width as f32, f.info.height as f32)],
            _ => View::default(),
        })
    }
    /// 動きを付けずに、落ち着いた配置で並べる。録画と静止画に使う。
    pub fn layers<'a>(&self, frames: &'a Frames, (w, h): (f32, f32)) -> Vec<Layer<'a>> {
        let views = self.views(frames);
        // 切り抜きと回転を済ませた大きさで並べる
        let [a, b] = std::array::from_fn(|i| frames[i].as_ref().map(|f| views[i].size(f.info.width as f32, f.info.height as f32)));
        let (a, b) = compose(w, h, self.arrange, a, b, &self.wipe);
        let mut v = vec![];
        for (i, rect) in [a, b].into_iter().enumerate() {
            if let (Some(f), Some(rect)) = (&frames[i], rect) {
                let small = i == 1 && self.arrange == Arrange::Wipe && frames[0].is_some();
                let finish = self.finish[i];
                v.push(Layer { frame: f, view: views[i], rect, radius: radius(&rect, &finish, small), alpha: finish.style.alpha, finish, soft: None, case: None });
            }
        }
        v
    }
}

/// 角の丸み。決めていなければ、小さく重ねたときだけ少し丸める。
pub fn radius(r: &Rect, f: &Finish, small: bool) -> f32 {
    match f.style.round {
        Some(v) => r.w.min(r.h) * 0.5 * v,
        None if small => wipe_radius(r),
        None => 0.0,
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
    /// 画面に出し終えた変更の番号。
    done: (Mutex<u64>, Condvar),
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
                Flags: if one_device() { 0 } else { FLAGS.0 as u32 },
                ..Default::default()
            };
            let c = f.CreateSwapChainForHwnd(&gpu.dev, hwnd, &d, None, None)?;
            let _ = f.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES);
            let chain: IDXGISwapChain2 = c.cast()?;
            let waitable = if one_device() {
                HANDLE::default()
            } else {
                chain.SetMaximumFrameLatency(1)?;
                chain.GetFrameLatencyWaitableObject()
            };
            Ok(Chain { chain, waitable, rtv: None, size: (d.Width, d.Height) })
        }
    }
    fn target(&mut self, gpu: &Gpu, size: (u32, u32)) -> Result<ID3D11RenderTargetView> {
        unsafe {
            let size = (size.0.max(8), size.1.max(8));
            if size != self.size {
                self.rtv = None;
                self.chain.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, if one_device() { DXGI_SWAP_CHAIN_FLAG(0) } else { FLAGS })?;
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
        let s = Arc::new(Stage { scene: Mutex::new(scene), wake, quit: AtomicBool::new(false), done: Default::default(), thread: Mutex::new(None) });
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

    /// 変更が画面に出るまで待つ。窓の大きさを変えている間、中身が遅れて見えるのを防ぐ。
    pub fn settle(&self, f: impl FnOnce(&mut Scene)) {
        let n = {
            let mut s = self.scene.lock().unwrap();
            f(&mut s);
            s.stamp += 1;
            s.stamp
        };
        self.wake.set();
        let g = self.done.0.lock().unwrap();
        let _ = self.done.1.wait_timeout_while(g, Duration::from_millis(60), |d| *d < n);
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
        let mut director = Director::default();
        let mut edge = None;
        let mut moving = false;
        loop {
            self.wake.wait(if moving { 4 } else { 1000 });
            if self.quit.load(Acquire) {
                return Ok(());
            }
            let smooth = self.scene.lock().unwrap().smooth;
            if smooth || moving {
                unsafe { WaitForSingleObject(chain.waitable, 100) };
            }
            let scene = self.scene.lock().unwrap().clone();
            // 待った後で取るので、いちばん新しいフレームになる
            let frames = scene.frames();
            if let Some((s, _)) = &scene.sources[0] { let d = s.done_at.swap(0, Relaxed); if d > 0 { crate::util::span(7, d); } }
            let (w, h) = (scene.size.0 as f32, scene.size.1 as f32);
            director.step(gpu, &comp, &scene, &frames, now_ns());
            let layers = director.layers(&scene);
            let rtv = chain.target(gpu, scene.size)?;
            // 広げた直後の、まだ描いていない端にも同じ色を出す
            if edge.as_ref() != Some(&scene.back) {
                edge = Some(scene.back.clone());
                let c = if let Backdrop::Color(c) = scene.back { c } else { [0.0; 3] };
                let _ = unsafe { chain.chain.SetBackgroundColor(&DXGI_RGBA { r: c[0], g: c[1], b: c[2], a: 1.0 }) };
            }
            let t = now_ns();
            comp.draw(gpu, &rtv, w, h, &director.back(&scene), &layers, scene.ui.as_deref(), scene.under);
            let t = crate::util::span(1, t);
            drop(rtv);
            moving = director.running;
            let r = unsafe { chain.chain.Present(smooth as u32, DXGI_PRESENT(0)) };
            crate::util::span(2, t);
            if r.is_err() {
                return Err(r.into());
            }
            *self.done.0.lock().unwrap() = scene.stamp;
            self.done.1.notify_all();
            let now = now_ns();
            for i in 0..2 {
                // 場所を入れ替えたら数え直す。映していなかった間はコマ落ちに含めない
                let here = scene.sources[i].as_ref().map(|s| s.0.id);
                shown[i] = shown[i].filter(|l| Some(l.0) == here);
                let (Some(f), Some((s, _))) = (&frames[i], &scene.sources[i]) else { continue };
                if s.latest.lock().unwrap().is_none() {
                    continue; // 前の接続の絵は、数に入れない
                }
                let last = shown[i].filter(|l| l.0 == s.id).map(|l| l.1);
                if last != Some(f.at.seq) {
                    s.stats.show(f, now, last.filter(|l| *l < f.at.seq));
                    shown[i] = Some((s.id, f.at.seq));
                }
            }
        }
    }
}
