//! 画面の確認用。窓を出さず、いろいろな状態を PNG に書き出す。

use super::kit::*;
use super::model::*;
use super::overlay::Overlay;
use super::paint::*;
use super::prefs::*;
use crate::gfx::Gpu;
use crate::shot;
use receiver_core::layout::{compose, Rect, View, Wipe};
use receiver_core::settings::*;
use std::path::Path;
use std::sync::Arc;

pub fn feed(name: &str, size: (u32, u32), codec: &'static str) -> Feed {
    Feed {
        id: 1,
        name: name.into(),
        codec,
        size,
        fps: 60.0,
        shown: 60.0,
        skipped: 0,
        failed: 0,
        p50: 1.8,
        p95: 4.6,
        mbps: 18.4,
        audio_ms: 42,
        quiet: false,
        away: None,
        view: View::default(),
        camera: false,
        volume: 0.8,
        muted: false,
        delay_ms: 0,
        paused: false,
        rect: None,
        thumb: None,
    }
}

pub fn model(ja: bool) -> Model {
    let w = Words(ja);
    let keys = Action::ALL.iter().map(|a| (*a, key_name(a.default_key(), w))).collect();
    Model {
        w,
        name: "Mizukagami".into(),
        phase: Phase::Waiting,
        problem: None,
        network: String::new(),
        wired: false,
        feeds: [None, None],
        arrange: ArrangeKey::Wipe,
        wipe: Wipe::default(),
        rec: None,
        toasts: vec![],
        full: false,
        maximized: false,
        topmost: false,
        mini: false,
        stats: false,
        stats_shared: false,
        exposed: false,
        pin: None,
        dark: false,
        hint: None,
        frameless: false,
        panel: None,
        undo: false,
        keys,
    }
}

fn write(p: &Painter, path: &Path) {
    let t = p.image().unwrap();
    // 透ける所の下には、映像の代わりの色を先に塗ってある
    if let Ok((w, h, mut px)) = p.read(t) {
        px.chunks_exact_mut(4).for_each(|q| q[3] = 255);
        let _ = shot::save(&shot::Image { w, h, px }, path);
    }
}

/// 映像の代わり。明るい所と暗い所の両方を作り、操作部の見え方を確かめる。
fn fake(p: &Painter, r: Rect, hue: Color) {
    p.fill(r, 0.0, hue);
    p.gradient(r, 0.0, Color(1.0, 1.0, 1.0, 0.55), Color(0.0, 0.0, 0.0, 0.35));
    for i in 0..5 {
        let y = r.y + r.h * (0.14 + 0.17 * i as f32);
        p.fill(Rect::new(r.x + r.w * 0.08, y, r.w * 0.84, r.h * 0.12), 8.0, Color(1.0, 1.0, 1.0, 0.55));
    }
}

pub struct Shot<'a> {
    pub name: String,
    pub size: (f32, f32),
    pub scale: f32,
    pub theme: Palette,
    pub model: Model,
    /// 描く前に与える入力と、進める時間。
    pub steps: Vec<(f64, Box<dyn Fn(&mut Input) + 'a>)>,
}

pub fn overlay(gpu: &Arc<Gpu>, dir: &Path, s: Shot) {
    let zoom = Overlay::zoom(&s.model, s.size);
    let px = ((s.size.0 * s.scale) as u32, (s.size.1 * s.scale) as u32);
    let p = Painter::new(gpu, Kind::Image, px, s.scale * zoom).unwrap();
    let mut ui = Ui::new(p, s.theme);
    let mut o = Overlay::new();
    let mut m = s.model;
    m.dark = s.theme.dark;
    let (w, h) = (px.0 as f32, px.1 as f32);
    let sz = |f: &Option<Feed>| f.as_ref().map(|f| f.view.size(f.size.0 as f32, f.size.1 as f32));
    let (a, b) = compose(w, h, m.arrange.into(), sz(&m.feeds[0]), sz(&m.feeds[1]), &m.wipe);
    for (f, r) in m.feeds.iter_mut().zip([a, b]) {
        if let Some(f) = f {
            f.rect = r;
        }
    }
    let mut now = 1000.0;
    let mut frame = |ui: &mut Ui, now: f64| {
        o.begin(ui, &m, now);
        ui.begin(now);
        let r = ui.paint(rgb(0x000000), 0, |ui| {
            let k = ui.p.scale;
            for (f, c) in m.feeds.iter().zip([rgb(0x5E86C4), rgb(0xD08A5C)]) {
                if let Some(r) = f.as_ref().and_then(|f| f.rect).filter(|_| m.phase == Phase::Live) {
                    fake(&ui.p, Rect::new(r.x / k, r.y / k, r.w / k, r.h / k), c);
                }
            }
            // 実際には 2 つの窓に分かれる。ここでは重ねて 1 枚にする
            if o.page_wanted(&m) {
                o.page(ui, &m, &s.theme);
            }
            o.over(ui, &m)
        });
        if let Err(e) = r {
            crate::util::log(format!("draw: {:08x}", e.code().0));
        }
        ui.end_input();
    };
    for (dt, f) in &s.steps {
        f(&mut ui.input);
        frame(&mut ui, now);
        now += dt;
        // 動きが落ち着くまで進める
        for _ in 0..60 {
            now += 16.0;
            frame(&mut ui, now);
        }
    }
    if s.steps.is_empty() {
        for _ in 0..90 {
            frame(&mut ui, now);
            now += 16.0;
        }
    }
    write(&ui.p, &dir.join(format!("{}.png", s.name)));
}

pub fn prefs(gpu: &Arc<Gpu>, dir: &Path, name: &str, page: Page, ja: bool, t: Palette, size: (f32, f32), scale: f32, edit: impl Fn(&mut Settings), steps: &[&dyn Fn(&mut Input)]) {
    let px = ((size.0 * scale) as u32, (size.1 * scale) as u32);
    let mut ui = Ui::new(Painter::new(gpu, Kind::Image, px, scale).unwrap(), t);
    let mut s = Settings::from_store(&Store::parse(""));
    edit(&mut s);
    let auto = |n: &str| vec![(String::new(), n.to_string())];
    let w = Words(ja);
    let c = Choices {
        adapters: auto(w.t("自動", "Automatic")),
        outputs: auto(w.t("Windows の既定", "Windows default")),
        gpus: auto(w.t("自動", "Automatic")),
        hevc: true,
        folder: "D:\\Videos\\Mizukagami".into(),
    };
    let mut p = Prefs::new(&s);
    p.page = page;
    let mut now = 1000.0;
    for i in 0..steps.len().max(1) * 40 {
        if i % 40 == 5 {
            if let Some(f) = steps.get(i / 40) {
                f(&mut ui.input);
            }
        }
        ui.begin(now);
        let _ = ui.paint(t.paper, 0, |ui| p.draw(ui, w, &mut s, &c));
        ui.end_input();
        now += 16.0;
    }
    write(&ui.p, &dir.join(format!("{name}.png")));
}

fn at(x: f32, y: f32) -> impl Fn(&mut Input) {
    move |i| {
        i.at = (x, y);
        i.inside = true;
    }
}

pub fn run(gpu: &Arc<Gpu>, dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let std = (1120.0, 630.0);
    let go = |name: &str, size, scale, theme, model, steps| overlay(gpu, dir, Shot { name: name.into(), size, scale, theme, model, steps });
    let none = || Vec::<(f64, Box<dyn Fn(&mut Input)>)>::new();
    let hover = |x: f32, y: f32| -> Vec<(f64, Box<dyn Fn(&mut Input)>)> { vec![(600.0, Box::new(at(x, y)))] };
    let with = |ja: bool, f: &dyn Fn(&mut Model)| {
        let mut m = model(ja);
        f(&mut m);
        m
    };
    go("wait-1-light", std, 1.0, LIGHT, model(true), none());
    go("wait-2-dark", std, 1.0, DARK, model(true), hover(800.0, 480.0));
    go("wait-3-en", std, 1.0, LIGHT, model(false), hover(800.0, 520.0));
    go("wait-150", std, 1.5, LIGHT, model(true), none());
    go("wait-125-big", (1700.0, 900.0), 1.25, DARK, model(true), none());
    go("wait-small", (420.0, 620.0), 1.0, LIGHT, model(true), none());
    go("wait-mini", (360.0, 220.0), 1.0, DARK, model(true), none());
    go("wait-long", std, 1.0, LIGHT, with(true, &|m| m.name = "リビングの大きなテレビの横のPC".into()), hover(800.0, 520.0));
    go("wait-problem", std, 1.0, LIGHT, with(true, &|m| m.problem = Some(Problem::NoNetwork)), none());
    go("pin-light", std, 1.0, LIGHT, with(true, &|m| m.phase = Phase::Pin("4827".into())), none());
    go("pin-dark-en", std, 1.0, DARK, with(false, &|m| m.phase = Phase::Pin("4827".into())), none());
    go("connecting", std, 1.0, LIGHT, with(true, &|m| m.phase = Phase::Connecting("iPhone".into())), none());
    for (n, h) in [("found", Hint::Found), ("reached", Hint::Reached), ("paired", Hint::Paired)] {
        go(&format!("hint-{n}"), std, 1.0, LIGHT, with(true, &|m| m.hint = Some(h)), none());
        go(&format!("hint-{n}-en"), std, 1.0, DARK, with(false, &|m| m.hint = Some(h)), none());
    }
    go("hint-slow", std, 1.0, LIGHT, with(true, &|m| { m.phase = Phase::Connecting("iPad".into()); m.hint = Some(Hint::Slow); }), none());
    go("lost", std, 1.0, DARK, with(true, &|m| m.toasts = vec![Toast { id: 1, text: "iPhone との通信が途切れました".into(), tone: Tone::Bad, action: None, until: 1e9 }]), none());
    let one = |m: &mut Model| {
        m.phase = Phase::Live;
        m.feeds[0] = Some(feed("iPhone", (2556, 1180), "H.265"));
    };
    let two = |m: &mut Model| {
        m.phase = Phase::Live;
        m.feeds = [Some(feed("iPad", (2732, 2048), "H.265")), Some(Feed { id: 2, muted: true, ..feed("iPhone", (1180, 2556), "H.264") })];
    };
    go("live-idle", (1120.0, 518.0), 1.0, LIGHT, with(true, &one), none());
    go("live-bar", (1120.0, 518.0), 1.0, LIGHT, with(true, &one), hover(500.0, 200.0));
    go("live-quiet", (1120.0, 518.0), 1.0, LIGHT, with(true, &|m| { one(m); m.feeds[0].as_mut().unwrap().quiet = true; }), hover(500.0, 200.0));
    go("live-bar-hover", (1120.0, 518.0), 1.5, LIGHT, with(true, &one), hover(590.0, 480.0));
    go("live-rec-stats", (1120.0, 518.0), 1.0, LIGHT, with(true, &|m| { one(m); m.stats = true; m.rec = Some(Recording { secs: 754, waiting: false }); m.toasts = vec![Toast { id: 1, text: "静止画を保存しました".into(), tone: Tone::Good, action: Some(("フォルダーを開く".into(), Cmd::Close)), until: 1e9 }]; }), hover(500.0, 200.0));
    go("live-portrait", (390.0, 844.0), 1.0, LIGHT, with(true, &|m| { one(m); m.feeds[0] = Some(feed("iPhone", (1180, 2556), "H.265")); }), hover(200.0, 300.0));
    go("live-mini", (320.0, 180.0), 1.0, LIGHT, with(true, &one), hover(150.0, 60.0));
    go("two-wipe", (1120.0, 630.0), 1.0, LIGHT, with(true, &two), hover(1020.0, 520.0));
    go("two-side", (1120.0, 630.0), 1.0, LIGHT, with(true, &|m| { two(m); m.arrange = ArrangeKey::Side; m.stats = true; }), hover(500.0, 200.0));
    let cam = |m: &mut Model| {
        let f = m.feeds[1].as_mut().unwrap();
        f.view = View::default().with_source_crop(receiver_core::layout::camera_crop(0));
        f.camera = true;
        m.undo = true;
    };
    go("two-wipe-cut", (1120.0, 630.0), 1.0, LIGHT, with(true, &|m| { two(m); cam(m); }), hover(1020.0, 520.0));
    go("two-hidden", (1120.0, 630.0), 1.0, LIGHT, with(true, &|m| { two(m); m.wipe.hidden = true; m.toasts = vec![Toast { id: 1, text: "小さい映像を隠しました。下の操作部からも戻せます".into(), tone: Tone::Info, action: Some(("元に戻す".into(), Cmd::ShowSub)), until: 1e9 }]; }), hover(500.0, 200.0));
    go("two-away", (1120.0, 630.0), 1.0, LIGHT, with(true, &|m| { two(m); m.feeds.iter_mut().flatten().for_each(|f| f.away = Some(8.0)); }), none());
    go("one-away-en", (520.0, 300.0), 1.0, LIGHT, with(false, &|m| { one(m); m.feeds[0].as_mut().unwrap().away = Some(8.0); }), none());
    go("two-pin", (1120.0, 630.0), 1.0, LIGHT, with(true, &|m| { two(m); m.pin = Some("4827".into()); }), hover(500.0, 300.0));
    go("pin-small", (420.0, 620.0), 1.0, LIGHT, with(true, &|m| m.phase = Phase::Pin("4827".into())), none());
    go("two-hidden-small", (460.0, 345.0), 1.0, LIGHT, with(true, &|m| { two(m); m.wipe.hidden = true; }), hover(200.0, 150.0));
    let menu = |x: f32, y: f32| -> Vec<(f64, Box<dyn Fn(&mut Input)>)> {
        vec![(50.0, Box::new(at(x, y))), (50.0, Box::new(move |i| { at(x, y)(i); i.pressed = true; i.down = true; })), (50.0, Box::new(|i| { i.released = true; i.down = false; })), (50.0, Box::new(at(x, y - 90.0)))]
    };
    go("menu-small", (460.0, 345.0), 1.0, LIGHT, with(true, &|m| { two(m); m.wipe.hidden = true; }), menu(372.0, 304.0));
    go("menu-mini", (320.0, 180.0), 1.0, LIGHT, with(true, &two), menu(240.0, 140.0));
    go("panel-sub", (1120.0, 740.0), 1.0, LIGHT, with(true, &|m| { two(m); cam(m); m.panel = Some(1); }), hover(156.0, 260.0));
    go("panel-main", (1120.0, 630.0), 1.0, LIGHT, with(true, &|m| { two(m); m.panel = Some(0); m.feeds[0].as_mut().unwrap().view.crop = [0.1, 0.05, 0.12, 0.0]; m.wipe.x = 0.0; }), hover(700.0, 300.0));
    go("panel-en-one", (1120.0, 518.0), 1.25, LIGHT, with(false, &|m| { one(m); m.panel = Some(0); }), hover(930.0, 300.0));
    go("panel-narrow", (390.0, 844.0), 1.0, LIGHT, with(true, &|m| { one(m); m.feeds[0] = Some(feed("iPhone", (996, 2160), "H.265")); m.feeds[0].as_mut().unwrap().view.crop = [0.0, 0.13, 0.0, 0.335]; m.panel = Some(0); }), hover(200.0, 300.0));
    go("panel-keys", (1120.0, 630.0), 1.0, LIGHT, with(true, &|m| { one(m); m.feeds[0].as_mut().unwrap().view.crop = [0.1, 0.1, 0.1, 0.1]; m.panel = Some(0); }), vec![(50.0, Box::new(at(300.0, 300.0))), (50.0, Box::new(|i| i.keys = vec![Press { code: VK_TAB, mods: 0 }]))]);
    let big = (880.0, 640.0);
    for p in PAGES {
        prefs(gpu, dir, &format!("set-{p:?}-light").to_lowercase(), p, true, LIGHT, big, 1.0, |_| {}, &[]);
        prefs(gpu, dir, &format!("set-{p:?}-dark-en").to_lowercase(), p, false, DARK, big, 1.25, |s| { s.quality = Quality::Custom; s.record = Record::Raw; s.trusted.push(([1; 32], "iPhone".into())); }, &[]);
    }
    prefs(gpu, dir, "set-popup", Page::General, true, LIGHT, big, 1.0, |_| {}, &[&|i| { at(700.0, 110.0)(i); i.pressed = true; i.down = true; }, &|i| { i.released = true; i.down = false; }, &at(700.0, 185.0)]);
    prefs(gpu, dir, "set-focus", Page::Receive, true, LIGHT, big, 1.0, |_| {}, &[&|i| i.keys = vec![Press { code: VK_TAB, mods: 0 }; 9], &|i| i.keys = vec![Press { code: VK_TAB, mods: 0 }]]);
    prefs(gpu, dir, "set-narrow", Page::Picture, true, DARK, (600.0, 520.0), 1.0, |_| {}, &[]);
}

/// アプリのアイコン。水際に立つ端末と、その反射。BGRA のまま書き出し、`scripts/icon.py` で 1 つにまとめる。
pub fn icons(gpu: &Arc<Gpu>, dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    for n in [16u32, 20, 24, 32, 40, 48, 64, 128, 256] {
        let mut p = Painter::new(gpu, Kind::Image, (n, n), 1.0).unwrap();
        p.open(Color(0.0, 0.0, 0.0, 0.0)).unwrap();
        let u = n as f32 / 256.0;
        let small = n <= 24;
        // 小さい大きさでは、線の境目を画素に合わせる
        let q = |v: f32| if n <= 48 { (v * u).round() } else { v * u };
        let r = Rect::new(q(8.0), q(8.0), n as f32 - 2.0 * q(8.0), n as f32 - 2.0 * q(8.0));
        let rad = if small { 3.5 * n as f32 / 16.0 } else { 54.0 * u };
        p.gradient(r, rad, rgb(0x14877D), rgb(0x0B5650));
        let y = q(156.0);
        p.push_clip(Rect::new(0.0, y, n as f32, n as f32));
        p.fill(r, rad, rgb(0x083F3B));
        p.pop_clip();
        let (w, h) = (q(if small { 96.0 } else { 80.0 }), q(120.0));
        let x = ((n as f32 - w) / 2.0).round();
        let top = Rect::new(x, y - h, w, h + 20.0 * u);
        p.push_clip(Rect::new(0.0, 0.0, n as f32, y));
        p.fill(top, 17.0 * u, rgb(0xF4FBF9));
        if !small {
            p.fill(Rect::new(x + w / 2.0 - 13.0 * u, top.y + 10.0 * u, 26.0 * u, 7.0 * u), 3.5 * u, rgb(0x0B5650));
        }
        p.pop_clip();
        let low = Rect::new(x, y, w, q(56.0));
        p.gradient(low, 0.0, rgb(0xF4FBF9).a(0.55), rgb(0xF4FBF9).a(0.10));
        if n >= 32 {
            p.fill(Rect::new(q(52.0), y - q(3.0), n as f32 - 2.0 * q(52.0), q(6.0).max(1.0)), 3.0 * u, rgb(0x9FE3D8));
        }
        p.close(0).unwrap();
        let (_, _, px) = p.read(p.image().unwrap()).unwrap();
        let _ = std::fs::write(dir.join(format!("{n}.bgra")), px);
    }
}
