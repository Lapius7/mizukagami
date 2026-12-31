//! 動きの点検と、見本の映像。アプリと同じ部品と合成を、決まった間隔の時計で進め、1 コマずつ PNG にする。

use super::art;
use super::deck::Deck;
use super::gallery::{choices, feed, looks, model};
use super::prefs::{Page, Prefs};
use super::kit::*;
use super::model::*;
use super::overlay::Overlay;
use super::paint::*;
use crate::decode::{painted, Frame};
use crate::director::Director;
use crate::gfx::{Backdrop, Compositor, Finish, Gpu, Target};
use crate::shot;
use crate::source::Source;
use crate::stage::Scene;
use receiver_core::layout::{compose, side, Rect, View, Views, Wipe};
use receiver_core::server::DeviceInfo;
use receiver_core::settings::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

/// 書き出す絵。
#[derive(Clone, Copy, PartialEq)]
pub enum Eye {
    /// 使う人の画面。
    Own,
    /// 画面共有で、相手に見える画面。
    Shared,
}

pub struct Film {
    gpu: Arc<Gpu>,
    comp: Compositor,
    director: Director,
    page: Ui,
    over: Ui,
    overlay: Overlay,
    deck: Deck,
    pub set: Settings,
    pub m: Model,
    pub theme: Palette,
    size: (u32, u32),
    dpi: f32,
    /// ミリ秒。
    pub now: f64,
    list: Vec<Arc<Source>>,
    /// 端末ごとの、見本の絵の大きさ。
    screens: Vec<(u32, u32)>,
    easel: Vec<Painter>,
    lost: [Option<f64>; 2],
    fling: [f32; 2],
    seq: u64,
    toast: u64,
    page_on: Option<Arc<Target>>,
    /// マウスの矢印を描く。
    pub pointer: bool,
    /// マウスの行き先と、着く時刻。
    path: Option<((f32, f32), f64, (f32, f32), f64)>,
    /// 見本の絵を動かす。
    pub play: bool,
}

type Act<'a> = Box<dyn Fn(&mut Film) + 'a>;
/// 時刻(ミリ秒)と、そのときにすること。
pub type Cue<'a> = (f64, Act<'a>);

pub fn cue<'a>(t: f64, f: impl Fn(&mut Film) + 'a) -> Cue<'a> {
    (t, Box::new(f))
}

impl Film {
    pub fn new(gpu: &Arc<Gpu>, size: (u32, u32), dpi: f32, ja: bool, theme: Palette) -> Film {
        let ui = |t| Ui::new(Painter::new(gpu, Kind::Image, size, dpi).unwrap(), t);
        let mut m = model(ja);
        let mut set = Settings::from_store(&Store::parse(""));
        looks(&mut m, &mut set);
        m.profiles = set.profiles.iter().map(|p| (p.id, p.name.clone())).collect();
        m.view = (size.0 as f32, size.1 as f32);
        m.dark = theme.dark;
        m.pad = true;
        let words = m.w;
        m.recent = Some(("iPad".into(), words.t("音ゲー+手元", "Rhythm game + hands").into()));
        m.wipe = Wipe { x: 1.0, y: 1.0, size: 0.34, hidden: false };
        Film {
            comp: Compositor::new(gpu).unwrap(),
            director: Director::default(),
            page: ui(theme),
            over: ui(theme),
            overlay: Overlay::new(),
            deck: Deck::new(),
            set,
            m,
            theme,
            size,
            dpi,
            now: 1000.0,
            list: vec![],
            screens: vec![],
            easel: vec![],
            lost: [None; 2],
            fling: [0.0; 2],
            seq: 0,
            toast: 0,
            page_on: None,
            pointer: false,
            path: None,
            play: true,
            gpu: gpu.clone(),
        }
    }

    // ---- 端末 ----

    /// 端末がつながって、最初の絵が届く。`px` は絵の大きさ。
    pub fn open(&mut self, name: &str, px: (u32, u32)) {
        let id = self.list.len() as u32 + 1;
        let d = DeviceInfo { id: name.into(), name: name.into(), model: name.into(), os: String::new() };
        let s = Source::new(id as _, d, self.gpu.clone(), crate::audio::SILENT, Arc::new(crate::util::Event::new()), Arc::new(|| {}));
        self.easel.push(Painter::new(&self.gpu, Kind::Image, px, 1.0).unwrap());
        self.screens.push(px);
        self.list.push(s);
        let n = self.list.len() - 1;
        self.m.feeds[n] = Some(Feed { id, muted: n == 1, ..feed(name, px, if n == 0 { "H.265" } else { "H.264" }) });
        self.set.device_mut(name).name = name.into();
        self.m.phase = Phase::Live;
        self.paint(n);
    }
    pub fn close(&mut self, n: usize) {
        self.list.remove(n);
        self.easel.remove(n);
        self.screens.remove(n);
        self.m.feeds[n] = None;
        if n == 0 {
            self.m.feeds.swap(0, 1);
        }
        if self.list.is_empty() {
            self.m.phase = Phase::Waiting;
        }
    }
    pub fn away(&mut self, n: usize, on: bool) {
        self.lost[n] = on.then_some(self.now);
    }

    /// 見本の絵を、いまの時刻で描き直す。
    fn paint(&mut self, n: usize) {
        self.seq += 1;
        let t = (self.now / 1000.0) as f32;
        let (w, h) = self.screens[n];
        let r = Rect::new(0.0, 0.0, w as f32, h as f32);
        let p = &mut self.easel[n];
        let _ = p.open(rgb(0));
        if self.list[n].device.name.starts_with("iPad") {
            art::score(p, r, t);
        } else {
            art::desk(p, r, t, true);
        }
        let _ = p.close(0);
        let Ok((w, h, px)) = p.read(p.image().unwrap()) else { return };
        if let Ok(f) = painted(&self.gpu, w, h, &px, self.seq) {
            *self.list[n].latest.lock().unwrap() = Some(Arc::new(f) as Arc<Frame>);
        }
    }

    // ---- 操作 ----

    /// マウスを `ms` かけて動かす。
    pub fn glide(&mut self, to: (f32, f32), ms: f64) {
        let from = self.over.input.at;
        self.over.input.inside = true;
        self.path = Some((from, self.now, to, self.now + ms.max(1.0)));
    }
    pub fn press(&mut self) {
        (self.over.input.pressed, self.over.input.down) = (true, true);
    }
    pub fn release(&mut self) {
        (self.over.input.released, self.over.input.down) = (true, false);
    }
    pub fn click(&mut self) {
        self.press();
        self.over.input.released = true;
    }
    pub fn view(&mut self, n: usize, f: impl Fn(View) -> View) {
        let f0 = self.m.feeds[n].as_mut().unwrap();
        f0.view = f(f0.view);
    }

    pub fn act(&mut self, c: Cmd) {
        let two = self.m.two();
        match c {
            Cmd::Do(Action::Swap) if two => {
                self.list.swap(0, 1);
                self.easel.swap(0, 1);
                self.screens.swap(0, 1);
                self.m.feeds.swap(0, 1);
                self.lost.swap(0, 1);
            }
            Cmd::Do(Action::HideWipe) if self.m.wipe.hidden => self.act(Cmd::ShowSub),
            Cmd::Do(Action::HideWipe) if two => {
                self.m.wipe.hidden = true;
                self.overlay.tuck(self.now);
                let w = self.m.w;
                self.say(w.t("小さい映像を隠しました。下の操作部からも戻せます", "Small screen hidden. You can bring it back from the bottom bar"), Tone::Info, Some((w.t("元に戻す", "Undo").into(), Cmd::ShowSub)));
            }
            Cmd::ShowSub => {
                self.m.wipe.hidden = false;
                self.m.toasts.clear();
            }
            Cmd::Arrange(a) => (self.m.arrange, self.set.arrange) = (a, a),
            Cmd::Wipe(w) => self.m.wipe = w,
            Cmd::WipeDone(v) => {
                let v = if v[0].hypot(v[1]) < 200.0 * self.dpi { [0.0; 2] } else { v };
                self.fling = v;
                let r = self.m.feeds[1].as_ref().and_then(|f| f.rect).unwrap_or_default();
                let go = |at: f32, v: f32, room: f32| (at + v * 0.15 / room.max(1.0)).clamp(0.0, 1.0);
                let w = self.m.wipe;
                self.m.wipe = Wipe { x: go(w.x, v[0], self.size.0 as f32 - r.w), y: go(w.y, v[1], self.size.1 as f32 - r.h), ..w }.snapped();
            }
            Cmd::Do(Action::Shot) => {
                self.overlay.flash(self.now);
                let scene = self.scene();
                if let Ok(i) = shot::take(&self.gpu, &Scene { ui: None, ..scene }) {
                    let pic = shot::small(&self.gpu, &i).ok().map(Arc::new);
                    let w = self.m.w;
                    self.say(w.t("静止画を保存しました", "Screenshot saved"), Tone::Good, Some((w.t("フォルダーを開く", "Open folder").into(), Cmd::OpenFolder)));
                    let t = self.m.toasts.last_mut().unwrap();
                    (t.pic, t.from) = (pic, Some(Rect::new(0.0, 0.0, self.size.0 as f32, self.size.1 as f32)));
                }
            }
            Cmd::Do(Action::Record) => {
                let w = self.m.w;
                if self.m.rec.take().is_some() {
                    self.say(w.t("録画を保存しています", "Saving the recording"), Tone::Info, None);
                    let t = self.m.toasts.last_mut().unwrap();
                    (t.busy, t.from) = (true, self.overlay.rec_at);
                } else {
                    self.m.rec = Some(Recording { secs: 0, waiting: false, paused: false, bytes: 0, raw: false });
                }
            }
            Cmd::Deck(on) => (self.m.deck, self.m.deck_open) = (on, on),
            _ => {}
        }
    }
    /// 保存が終わった。
    pub fn saved(&mut self) {
        let w = self.m.w;
        let until = self.now + 5000.0;
        if let Some(t) = self.m.toasts.last_mut() {
            (t.text, t.tone, t.busy, t.until) = (w.t("録画を保存しました", "Recording saved").into(), Tone::Good, false, until);
            t.action = Some((w.t("フォルダーを開く", "Open folder").into(), Cmd::OpenFolder));
        }
    }
    fn say(&mut self, s: &str, tone: Tone, action: Option<(String, Cmd)>) {
        self.toast += 1;
        self.m.toasts.push(Toast::new(self.toast, s.into(), tone, action, self.now + 5000.0));
    }

    // ---- 1 コマ ----

    fn scene(&self) -> Scene {
        let c = self.theme.paper;
        let under = self.overlay.under(&self.m);
        let views = |f: &Feed| {
            let mut v = Views::default();
            v[side(f.size.0 as f32, f.size.1 as f32)] = f.view;
            v
        };
        let size = (self.size.0 as f32, self.size.1 as f32);
        Scene {
            size: self.size,
            arrange: self.m.arrange.into(),
            wipe: self.m.wipe,
            back: if self.m.phase == Phase::Live { Backdrop::Black } else { Backdrop::Color([c.0, c.1, c.2]) },
            finish: [Finish::default(); 2],
            sources: std::array::from_fn(|i| self.list.get(i).and_then(|s| Some((s.clone(), views(self.m.feeds[i].as_ref()?))))),
            smooth: false,
            animate: !self.over.still,
            motion: self.set.video_motion,
            live: self.overlay.dragging(),
            held: self.overlay.holding(),
            fling: self.fling,
            dock: under.then(|| Overlay::glass(&self.m, size, self.dpi)).flatten(),
            pocket: Some(self.overlay.pocket(&self.m, self.dpi)),
            under,
            ui: self.page_on.clone(),
            soft: self.m.feeds.each_ref().map(|f| f.as_ref().is_some_and(|f| f.away.is_some())),
            stamp: 0,
        }
    }

    /// 映像の置き場所を計算し直す。
    fn seat(&mut self) {
        let sz = |f: &Option<Feed>| f.as_ref().map(|f| f.view.size(f.size.0 as f32, f.size.1 as f32));
        let (a, b) = compose(self.size.0 as f32, self.size.1 as f32, self.m.arrange.into(), sz(&self.m.feeds[0]), sz(&self.m.feeds[1]), &self.m.wipe);
        for (f, r) in self.m.feeds.iter_mut().zip([a, b]) {
            if let Some(f) = f {
                f.rect = r;
            }
        }
    }

    /// 時計を `dt` ミリ秒だけ進めて、画面を 1 枚描く。
    pub fn step(&mut self, dt: f64) {
        self.now += dt;
        if let Some((a, t0, b, t1)) = self.path {
            let k = receiver_core::motion::Curve::Both.at(((self.now - t0) / (t1 - t0)) as f32);
            self.over.input.at = (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k);
            if self.now >= t1 {
                self.path = None;
            }
        }
        if self.play {
            (0..self.list.len()).filter(|n| self.lost[*n].is_none()).collect::<Vec<_>>().into_iter().for_each(|n| self.paint(n));
        }
        let size = (self.size.0 as f32, self.size.1 as f32);
        let now = self.now;
        for (f, l) in self.m.feeds.iter_mut().zip(self.lost) {
            if let Some(f) = f {
                f.away = l.map(|t| ((now - t) / 1000.0) as f32).filter(|t| *t >= 0.5);
            }
        }
        self.seat();
        self.m.toasts.retain(|t| t.until > now);
        if let Some(r) = &mut self.m.rec {
            r.bytes += 1;
            r.secs = (r.bytes as f64 * dt / 1000.0) as u32;
        }
        let dips = (size.0 / self.dpi, size.1 / self.dpi);
        let (o, m) = (&mut self.overlay, &self.m);
        let zoom = Overlay::zoom(m, dips) * self.dpi;
        o.begin(&self.over, m, now);
        let paged = o.page_zoom(m, dips) * self.dpi;
        self.page.input = self.over.input.clone();
        self.page.input.at = (self.over.input.at.0 * zoom / paged, self.over.input.at.1 * zoom / paged);
        let clear = Color(0.0, 0.0, 0.0, 0.0);
        if o.page_wanted(m) {
            let _ = self.page.p.resize(self.size, paged);
            self.page.begin(now);
            let paper = self.theme;
            let _ = self.page.paint(clear, 0, |ui| o.page(ui, m, &paper));
        } else {
            o.page_visible = false;
        }
        let _ = self.over.p.resize(self.size, zoom);
        self.over.begin(now);
        let (deck, set) = (&mut self.deck, &mut self.set);
        let _ = self.over.paint(clear, 0, |ui| o.over(ui, m, deck, set));
        self.over.end_input();
        if o.dragging() {
            // アプリと同じく、動かした先に枠を合わせて描き直す
            for c in std::mem::take(&mut self.overlay.cmds) {
                self.act(c);
            }
            self.seat();
            self.over.begin(now);
            let (o, m, deck, set) = (&mut self.overlay, &self.m, &mut self.deck, &mut self.set);
            let _ = self.over.paint(clear, 0, |ui| o.over(ui, m, deck, set));
            self.over.end_input();
        }
        self.page.end_input();
        self.page_on = self.page.p.image().filter(|_| self.overlay.page_visible).cloned();
        for c in std::mem::take(&mut self.overlay.cmds) {
            self.act(c);
        }
        let scene = self.scene();
        self.director.step(&self.gpu, &self.comp, &scene, &scene.frames(), (now * 1e6) as u64);
    }

    /// いまの画面を読み出す。
    pub fn look(&self, eye: Eye) -> Option<shot::Image> {
        let (w, h) = self.size;
        let scene = self.scene();
        let t = self.gpu.target(w, h, DXGI_FORMAT_B8G8R8A8_UNORM).ok()?;
        let layers = self.director.layers(&scene);
        self.comp.draw(&self.gpu, &t.rtv, w as f32, h as f32, &self.director.back(&scene), &layers, scene.ui.as_deref(), scene.under);
        let (w, h, mut px) = self.over.p.read(&t).ok()?;
        if eye == Eye::Own {
            let (_, _, top) = self.over.p.read(self.over.p.image()?).ok()?;
            for (a, b) in px.chunks_exact_mut(4).zip(top.chunks_exact(4)) {
                if b[3] > 0 {
                    for i in 0..3 {
                        a[i] = (b[i] as u32 + (a[i] as u32 * (255 - b[3] as u32) + 127) / 255).min(255) as u8;
                    }
                }
            }
            if self.pointer && self.over.input.inside {
                let k = self.over.p.scale;
                arrow(&mut px, (w, h), (self.over.input.at.0 * k, self.over.input.at.1 * k), self.dpi * 1.15);
            }
        }
        px.chunks_exact_mut(4).for_each(|q| q[3] = 255);
        Some(shot::Image { w, h, px })
    }

    /// 台本どおりに進め、`from` から `to` までの各コマを書き出す。
    pub fn roll(&mut self, dir: &Path, fps: f64, (from, to): (f64, f64), cues: &[Cue]) {
        let _ = std::fs::create_dir_all(dir);
        let start = self.now;
        let (mut n, mut next) = (0, 0);
        let mut jobs: Vec<std::thread::JoinHandle<()>> = vec![];
        while self.now - start < to {
            while next < cues.len() && cues[next].0 <= self.now - start {
                (cues[next].1)(self);
                next += 1;
            }
            self.step(1000.0 / fps);
            if self.now - start < from {
                continue;
            }
            n += 1;
            let Some(i) = self.look(Eye::Own) else { continue };
            let path: PathBuf = dir.join(format!("{n:04}.png"));
            // 書き出しは時間がかかるので、2 本までを並べて進める
            if jobs.len() >= 2 {
                let _ = jobs.remove(0).join();
            }
            jobs.push(std::thread::spawn(move || {
                unsafe {
                    let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
                }
                let _ = shot::save(&i, &path);
            }));
        }
        for j in jobs {
            let _ = j.join();
        }
    }
    /// 書き出さずに進める。
    pub fn wait(&mut self, ms: f64) {
        let to = self.now + ms;
        while self.now < to {
            self.step(1000.0 / 60.0);
        }
    }
    pub fn still(&self, path: &Path, eye: Eye) {
        if let Some(i) = self.look(eye) {
            let _ = shot::save(&i, path);
        }
    }
}

/// マウスの矢印。白地に濃い縁。
fn arrow(px: &mut [u8], (w, h): (u32, u32), at: (f32, f32), k: f32) {
    const TIP: [(f32, f32); 7] = [(0.0, 0.0), (0.0, 17.0), (4.0, 13.2), (6.8, 19.6), (9.6, 18.4), (6.9, 12.2), (12.2, 12.2)];
    let inside = |x: f32, y: f32| {
        let mut on = false;
        for i in 0..7 {
            let (a, b) = (TIP[i], TIP[(i + 6) % 7]);
            if (a.1 > y) != (b.1 > y) && x < (b.0 - a.0) * (y - a.1) / (b.1 - a.1) + a.0 {
                on = !on;
            }
        }
        on
    };
    let size = (22.0 * k) as i32;
    for j in -2..size {
        for i in -2..size {
            let (x, y) = (at.0 as i32 + i, at.1 as i32 + j);
            if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                continue;
            }
            // 4×4 の点で、縁をなめらかにする
            let (mut white, mut dark) = (0, 0);
            for s in 0..16 {
                let q = ((i as f32 + (s % 4) as f32 / 4.0) / k, (j as f32 + (s / 4) as f32 / 4.0) / k);
                if inside(q.0, q.1) {
                    white += 1;
                }
                if [(0.0, 0.0), (1.2, 0.0), (-1.2, 0.0), (0.0, 1.2), (0.0, -1.2), (0.9, 0.9), (-0.9, -0.9), (0.9, -0.9), (-0.9, 0.9)].iter().any(|d| inside(q.0 + d.0, q.1 + d.1)) {
                    dark += 1;
                }
            }
            let p = ((y as u32 * w + x as u32) * 4) as usize;
            for c in 0..3 {
                let v = px[p + c] as f32 * (1.0 - dark as f32 / 16.0) + 24.0 * (dark as f32 / 16.0);
                px[p + c] = (v * (1.0 - white as f32 / 16.0) + 255.0 * white as f32 / 16.0) as u8;
            }
        }
    }
}

pub const PAD: (u32, u32) = (1440, 1080);
pub const PHONE: (u32, u32) = (1704, 786);

/// 動きの点検。`only` が空でなければ、名前の始まりが合うものだけを書き出す。
pub fn motions(gpu: &Arc<Gpu>, dir: &Path, only: &str) {
    let size = (960u32, 540u32);
    let want = |n: &str| only.is_empty() || n.starts_with(only);
    let make = || {
        let mut f = Film::new(gpu, size, 0.75, true, LIGHT);
        f.pointer = true;
        f
    };
    let two = || {
        let mut f = make();
        f.open("iPad", PAD);
        f.open("iPhone", PHONE);
        f.wait(1600.0);
        f
    };
    if want("connect") {
        let mut f = make();
        f.wait(500.0);
        f.roll(&dir.join("connect"), 60.0, (0.0, 2400.0), &[cue(60.0, |f| f.m.phase = Phase::Connecting("iPad".into())), cue(1000.0, |f| f.open("iPad", PAD))]);
        f.roll(&dir.join("end"), 60.0, (0.0, 900.0), &[cue(60.0, |f| f.close(0))]);
    }
    if want("pin") {
        let mut f = make();
        f.wait(500.0);
        f.roll(&dir.join("pin"), 60.0, (0.0, 1500.0), &[cue(60.0, |f| f.m.phase = Phase::Pin("4827".into())), cue(1200.0, |f| f.m.phase = Phase::Connecting("iPad".into()))]);
    }
    if want("second") {
        let mut f = make();
        f.open("iPad", PAD);
        f.wait(1500.0);
        f.roll(&dir.join("second"), 60.0, (0.0, 800.0), &[cue(60.0, |f| f.open("iPhone", PHONE))]);
    }
    if want("swap") {
        let mut f = two();
        f.roll(&dir.join("swap"), 60.0, (0.0, 1500.0), &[cue(60.0, |f| f.act(Cmd::Do(Action::Swap))), cue(800.0, |f| f.act(Cmd::Do(Action::Swap))), cue(960.0, |f| f.act(Cmd::Do(Action::Swap)))]);
    }
    if want("arrange") {
        let mut f = two();
        f.roll(&dir.join("arrange"), 60.0, (0.0, 1900.0), &[cue(60.0, |f| f.act(Cmd::Arrange(ArrangeKey::Side))), cue(700.0, |f| f.act(Cmd::Arrange(ArrangeKey::Stack))), cue(1300.0, |f| f.act(Cmd::Arrange(ArrangeKey::Wipe)))]);
    }
    if want("hide") {
        let mut f = two();
        f.glide((640.0, 200.0), 50.0);
        f.wait(500.0);
        f.roll(&dir.join("hide"), 60.0, (0.0, 1900.0), &[cue(60.0, |f| f.act(Cmd::Do(Action::HideWipe))), cue(1200.0, |f| f.act(Cmd::ShowSub))]);
    }
    if want("throw") {
        let mut f = two();
        f.glide((1050.0, 620.0), 50.0);
        f.wait(500.0);
        f.roll(&dir.join("throw"), 60.0, (0.0, 1700.0), &[cue(60.0, |f| f.press()), cue(80.0, |f| f.glide((640.0, 330.0), 420.0)), cue(560.0, |f| f.glide((400.0, 210.0), 200.0)), cue(690.0, |f| f.release())]);
        f.roll(&dir.join("place"), 60.0, (0.0, 1100.0), &[cue(0.0, |f| f.glide((250.0, 130.0), 60.0)), cue(120.0, |f| f.press()), cue(140.0, |f| f.glide((620.0, 150.0), 500.0)), cue(760.0, |f| f.release())]);
    }
    if want("away") {
        let mut f = two();
        f.roll(&dir.join("away"), 60.0, (300.0, 3300.0), &[cue(0.0, |f| f.away(0, true)), cue(2400.0, |f| f.away(0, false))]);
    }
    if want("shot") {
        let mut f = two();
        f.glide((640.0, 200.0), 50.0);
        f.wait(500.0);
        f.roll(&dir.join("shot"), 60.0, (0.0, 1100.0), &[cue(60.0, |f| f.act(Cmd::Do(Action::Shot)))]);
        f.wait(5000.0);
        f.glide((700.0, 220.0), 50.0);
        f.wait(500.0);
        f.roll(&dir.join("rec"), 60.0, (0.0, 2600.0), &[cue(60.0, |f| f.act(Cmd::Do(Action::Record))), cue(1500.0, |f| f.act(Cmd::Do(Action::Record))), cue(2100.0, |f| f.saved())]);
    }
    if want("panel") {
        let mut f = two();
        f.m.full = true;
        f.set.tab = Tab::Video;
        f.roll(
            &dir.join("panel"),
            60.0,
            (0.0, 3300.0),
            &[
                cue(60.0, |f| f.act(Cmd::Deck(true))),
                cue(700.0, |f| f.set.tab = Tab::Layout),
                cue(1100.0, |f| f.act(Cmd::Arrange(ArrangeKey::Side))),
                cue(1500.0, |f| f.set.tab = Tab::Capture),
                cue(1580.0, |f| f.set.tab = Tab::Sound),
                cue(2100.0, |f| f.set.tab = Tab::Video),
                cue(2800.0, |f| f.act(Cmd::Deck(false))),
            ],
        );
    }
    if want("set") {
        set(gpu, &dir.join("set"));
    }
    if want("fold") {
        let mut f = two();
        f.m.full = true;
        f.set.tab = Tab::Video;
        f.act(Cmd::Deck(true));
        f.wait(900.0);
        // 「切り抜き」と「色」の見出しを押して畳み、また開く
        let head = |f: &mut Film| f.click();
        f.glide((1100.0, 324.0), 1.0);
        f.wait(50.0);
        f.roll(&dir.join("fold"), 60.0, (0.0, 1500.0), &[cue(60.0, head), cue(600.0, head), cue(700.0, head), cue(800.0, head)]);
    }
    if want("mash") {
        // 動きの途中で、次の操作を重ねる
        let mut f = two();
        f.roll(
            &dir.join("mash"),
            60.0,
            (0.0, 2200.0),
            &[
                cue(60.0, |f| f.act(Cmd::Do(Action::Swap))),
                cue(160.0, |f| f.act(Cmd::Arrange(ArrangeKey::Side))),
                cue(280.0, |f| f.act(Cmd::Do(Action::Swap))),
                cue(400.0, |f| f.act(Cmd::Arrange(ArrangeKey::Wipe))),
                cue(520.0, |f| f.act(Cmd::Do(Action::HideWipe))),
                cue(640.0, |f| f.act(Cmd::ShowSub)),
                cue(760.0, |f| f.act(Cmd::Do(Action::HideWipe))),
                cue(900.0, |f| f.act(Cmd::Arrange(ArrangeKey::Stack))),
                cue(1050.0, |f| f.act(Cmd::Arrange(ArrangeKey::Wipe))),
                cue(1200.0, |f| f.close(0)),
            ],
        );
    }
    if want("art") {
        let mut f = two();
        f.wait(300.0);
        f.still(&dir.join("art-two.png"), Eye::Own);
        f.act(Cmd::Do(Action::Swap));
        f.wait(1200.0);
        f.still(&dir.join("art-desk.png"), Eye::Own);
    }
}

/// 設定の動き。ページの移り変わりと、見本の変わり方。
fn set(gpu: &Arc<Gpu>, dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let (size, k) = ((920.0, 680.0), 0.75);
    let mut ui = Ui::new(Painter::new(gpu, Kind::Image, ((size.0 * k) as u32, (size.1 * k) as u32), k).unwrap(), LIGHT);
    let mut s = Settings::from_store(&Store::parse(""));
    let c = choices(true, &s);
    let (mut p, w) = (Prefs::new(), Words(true));
    let mut now = 1000.0;
    for i in 0..230 {
        match i - 40 {
            2 => (s.quality, s.width, s.height, s.fps) = (Quality::Custom, 1280, 720, 30),
            40 => p.go(Page::Two),
            70 => s.arrange = ArrangeKey::Side,
            80 => s.arrange = ArrangeKey::Stack,
            100 => s.arrange = ArrangeKey::Wipe,
            // 見本の小さい映像をつかんで、左上へ放す
            126 => (ui.input.inside, ui.input.at, ui.input.pressed, ui.input.down) = (true, (835.0, 210.0), true, true),
            127..=138 => ui.input.at = (835.0 - 16.0 * (i - 166) as f32, 210.0 - 6.0 * (i - 166) as f32),
            139 => (ui.input.released, ui.input.down) = (true, false),
            160 => p.go(Page::Picture),
            _ => {}
        }
        now += 1000.0 / 60.0;
        ui.begin(now);
        let _ = ui.paint(LIGHT.paper, 0, |ui| p.draw(ui, w, &mut s, &c));
        ui.end_input();
        if i >= 40 {
            if let Some(Ok((w, h, px))) = ui.p.image().map(|t| ui.p.read(t)) {
                let _ = shot::save(&shot::Image { w, h, px }, &dir.join(format!("{:04}.png", i - 39)));
            }
        }
    }
}
