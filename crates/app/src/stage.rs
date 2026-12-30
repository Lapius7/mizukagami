//! 映像を出す窓の描画スレッド。新しいフレームか配置の変更があったときだけ描く。

use crate::decode::Frame;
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
    /// ワイプや切り抜きの枠を動かしている間は、指の位置にそのまま付いていく。
    pub live: bool,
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
            && (self.smooth, self.animate, self.live, self.soft) == (o.smooth, o.animate, o.live, o.soft)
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
    /// 重ねる順に並べる。`motion` は、置き場所に動きを付ける。
    pub fn layers<'a>(
        &self,
        frames: &'a Frames,
        views: [View; 2],
        soft: [Option<(&'a Target, f32)>; 2],
        (w, h): (f32, f32),
        motion: impl FnOnce([Option<Rect>; 2]) -> [Option<(Rect, f32)>; 2],
    ) -> Vec<Layer<'a>> {
        // 切り抜きと回転を済ませた大きさで並べる
        let [a, b] = std::array::from_fn(|i| frames[i].as_ref().map(|f| views[i].size(f.info.width as f32, f.info.height as f32)));
        let (a, b) = compose(w, h, self.arrange, a, b, &self.wipe);
        let rects = motion([a, b]);
        let mut v = vec![];
        for i in 0..2 {
            if let (Some(f), Some((rect, alpha))) = (&frames[i], rects[i]) {
                let small = i == 1 && self.arrange == Arrange::Wipe && frames[0].is_some();
                let finish = self.finish[i];
                v.push(Layer { frame: f, view: views[i], rect, radius: radius(&rect, &finish, small), alpha: alpha * finish.style.alpha, finish, soft: soft[i] });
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
        let mut anim = Animation::default();
        let mut zoom = Reframe::default();
        let mut haze: [Haze; 2] = Default::default();
        let mut ghost: Vec<Ghost> = vec![];
        let mut before: [Option<Ghost>; 2] = [None, None];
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
            let on = scene.animate && !scene.live;
            let views = zoom.step(&scene, &frames, on);
            // 切り抜きが動いている間は、その形から並べ直す。絵の縦横比が崩れない
            let who = std::array::from_fn(|i| frames[i].as_ref().and(scene.sources[i].as_ref()).map(|s| s.0.key));
            haze.iter_mut().enumerate().for_each(|(i, h)| h.follow(who[i]));
            if who[0] != haze[0].who || who[1] != haze[1].who {
                haze.swap(0, 1);
            }
            for i in 0..2 {
                haze[i].step(gpu, &comp, who[i], frames[i].as_ref(), views[i], scene.soft[i], scene.animate);
            }
            let soft = [haze[0].layer(), haze[1].layer()];
            let mut layers = scene.layers(&frames, views, soft, (w, h), |to| anim.step(to, who, scene.size, on && !zoom.running));
            // いなくなった映像は、その場で薄くして消す
            let now = now_ns();
            for g in before.iter_mut().filter_map(|b| b.take_if(|b| !who.contains(&Some(b.who)))) {
                if scene.animate && !scene.sources.iter().flatten().any(|s| s.0.key == g.who) {
                    ghost.push(Ghost { start: now, ..g });
                }
            }
            ghost.retain(|g| now - g.start < MOVE);
            for g in &ghost {
                let l = Layer { frame: &g.frame, view: g.view, rect: g.rect, radius: g.radius, alpha: g.finish.style.alpha * (1.0 - (now - g.start) as f32 / MOVE as f32), finish: g.finish, soft: g.soft.as_ref().map(|t| (&**t, 1.0)) };
                if g.main {
                    layers.insert(0, l);
                } else {
                    layers.push(l);
                }
            }
            for i in 0..2 {
                before[i] = who[i].zip(frames[i].clone()).zip(anim.now[i]).map(|((who, frame), rect)| {
                    let small = i == 1 && scene.arrange == Arrange::Wipe && frames[0].is_some();
                    Ghost { who, frame, view: views[i], rect, radius: radius(&rect, &scene.finish[i], small), finish: scene.finish[i], main: i == 0, soft: haze[i].pic.clone().filter(|_| haze[i].on), start: 0 }
                });
            }
            let rtv = chain.target(gpu, scene.size)?;
            // 広げた直後の、まだ描いていない端にも同じ色を出す
            if edge.as_ref() != Some(&scene.back) {
                edge = Some(scene.back.clone());
                let c = if let Backdrop::Color(c) = scene.back { c } else { [0.0; 3] };
                let _ = unsafe { chain.chain.SetBackgroundColor(&DXGI_RGBA { r: c[0], g: c[1], b: c[2], a: 1.0 }) };
            }
            let t = now_ns();
            comp.draw(gpu, &rtv, w, h, &scene.back, &layers, scene.ui.as_deref());
            let t = crate::util::span(1, t);
            drop(rtv);
            moving = anim.running || zoom.running || !ghost.is_empty() || haze.iter().any(|h| h.running);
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

/// いなくなった映像の、最後の姿。
struct Ghost {
    who: u64,
    frame: Arc<Frame>,
    view: View,
    rect: Rect,
    radius: f32,
    finish: Finish,
    main: bool,
    soft: Option<Arc<Target>>,
    start: u64,
}

/// 切れた映像に掛けるぼかし。
#[derive(Default)]
struct Haze {
    who: Option<u64>,
    pic: Option<Arc<Target>>,
    key: Option<(usize, View)>,
    amount: f32,
    at: u64,
    on: bool,
    running: bool,
}

impl Haze {
    /// 主画面と副画面を入れ替えたかを見るため、居場所だけを先に合わせる。
    fn follow(&mut self, who: Option<u64>) {
        if self.pic.is_none() {
            self.who = who;
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn step(&mut self, gpu: &Gpu, comp: &Compositor, who: Option<u64>, f: Option<&Arc<Frame>>, view: View, on: bool, animate: bool) {
        let t = now_ns();
        if self.who != who {
            *self = Haze { who, ..Default::default() };
        }
        if let Some(f) = f.filter(|_| on) {
            let k = Some((Arc::as_ptr(f) as usize, view));
            if self.key != k {
                self.key = k;
                self.pic = comp.soften(gpu, f, view).ok().map(Arc::new);
            }
        }
        // 掛けるときはゆっくり、晴れるときは早めに
        let ms = if on { 700.0 } else { 320.0 };
        let d = (t.saturating_sub(self.at) as f32 / 1e6).min(if self.running { 100.0 } else { 8.0 }) / ms;
        self.at = t;
        self.on = on;
        let to = on as u8 as f32;
        self.amount = if !animate { to } else if on { (self.amount + d).min(1.0) } else { (self.amount - d).max(0.0) };
        self.running = self.amount != to;
        if self.amount == 0.0 && !on {
            (self.pic, self.key) = (None, None);
        }
    }
    fn layer(&self) -> Option<(&Target, f32)> {
        let a = self.amount;
        self.pic.as_deref().map(|p| (p, a * a * (3.0 - 2.0 * a)))
    }
}

/// 配置が変わったときの動き。窓の大きさが変わったときは追わずに合わせる。
#[derive(Default)]
struct Animation {
    from: [Option<Rect>; 2],
    now: [Option<Rect>; 2],
    to: [Option<Rect>; 2],
    who: [Option<u64>; 2],
    size: (u32, u32),
    start: u64,
    running: bool,
}

const MOVE: u64 = 220_000_000;

/// 切り抜きが変わったときの動き。
#[derive(Default)]
struct Reframe {
    /// 送信元と、縦横の別。違うものになったら、動かさずに合わせる。
    who: [Option<(u64, usize)>; 2],
    from: [View; 2],
    now: [View; 2],
    to: [View; 2],
    start: [u64; 2],
    running: bool,
}

impl Reframe {
    fn step(&mut self, scene: &Scene, frames: &Frames, on: bool) -> [View; 2] {
        let t = now_ns();
        let to = scene.views(frames);
        self.running = false;
        for i in 0..2 {
            let who = frames[i].as_ref().zip(scene.sources[i].as_ref()).map(|(f, (s, _))| (s.key, side(f.info.width as f32, f.info.height as f32)));
            if to[i] != self.to[i] || who != self.who[i] {
                let jump = !on || who != self.who[i] || (to[i].turns, to[i].mirror) != (self.to[i].turns, self.to[i].mirror);
                self.from[i] = if jump { to[i] } else { self.now[i] };
                self.start[i] = if jump { 0 } else { t };
                (self.to[i], self.who[i]) = (to[i], who);
            }
            let k = ((t - self.start[i]) as f32 / MOVE as f32).min(1.0);
            self.running |= k < 1.0;
            let e = 1.0 - (1.0 - k).powi(4);
            let (a, b) = (self.from[i], to[i]);
            let f = |a: f32, b: f32| a + (b - a) * e;
            self.now[i] = if k >= 1.0 {
                b
            } else {
                View { crop: std::array::from_fn(|j| f(a.crop[j], b.crop[j])), zoom: f(a.zoom, b.zoom), center: (f(a.center.0, b.center.0), f(a.center.1, b.center.1)), ..b }
            };
        }
        self.now
    }
}

impl Animation {
    fn step(&mut self, to: [Option<Rect>; 2], who: [Option<u64>; 2], size: (u32, u32), on: bool) -> [Option<(Rect, f32)>; 2] {
        let t = now_ns();
        if who != self.who {
            // 入れ替えや繰り上がりでは、いまいる場所から動かす
            let old = self.now;
            self.now = who.map(|w| w.and_then(|w| old[self.who.iter().position(|o| *o == Some(w))?]));
            self.who = who;
            self.to = [None, None];
        }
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
