//! 画面の確認用。窓を出さず、いろいろな状態を PNG に書き出す。

use super::deck::{Deck, TABS, WIDTH};
use super::kit::*;
use super::model::*;
use super::overlay::Overlay;
use super::paint::*;
use super::prefs::*;
use crate::gfx::Gpu;
use crate::shot;
use receiver_core::layout::{compose, Rect, View, Wipe};
use receiver_core::profile::{Look as Scene, Role};
use receiver_core::settings::*;
use std::path::Path;
use std::sync::Arc;

pub fn feed(name: &str, size: (u32, u32), codec: &'static str) -> Feed {
    Feed {
        id: 1,
        dev: name.into(),
        pic: None,
        level: [0.32, 0.21],
        secs: 754,
        pace: 16.7,
        hist: (0..60).map(|i| Sample { got: 60.0 - ((i * 7) % 5) as f32 * 0.4, shown: 60.0 - ((i * 7) % 5) as f32 * 0.4, lost: 0.0, p95: 2.4, mbps: 18.4 }).collect(),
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
        pad: false,
        recent: None,
        toasts: vec![],
        full: false,
        maximized: false,
        topmost: false,
        mini: false,
        stats: false,
        stats_shared: false,
        pin_each: false,
        exposed: false,
        pin: None,
        dark: false,
        hint: None,
        frameless: false,
        panel: None,
        deck: false,
        deck_open: false,
        bar: BAR.to_vec(),
        hide_after: 2.2,
        stats_items: (1 << STATS) - 1,
        stats_corner: Corner::TopLeft,
        stats_scale: 1.0,
        profiles: vec![],
        profile: 0,
        view: (1120.0, 630.0),
        solo: None,
        replay: None,
        changed: false,
        outputs: vec![(String::new(), w.t("Windows の既定", "Windows default").into())],
        saved: vec![],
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

/// 見本の映像の代わりに使う絵。主画面、副画面の順。
pub static PICTURES: std::sync::OnceLock<[Option<std::path::PathBuf>; 2]> = std::sync::OnceLock::new();

/// 差し替える絵を、`w`×`h` の大きさで読む。
fn picture(gpu: &Gpu, i: usize, w: f32, h: f32) -> Option<Arc<crate::gfx::Target>> {
    let p = PICTURES.get()?[i].as_ref()?;
    match shot::load_at(gpu, p, Some((w.round().max(1.0) as u32, h.round().max(1.0) as u32))) {
        Ok(t) => Some(Arc::new(t)),
        Err(e) => {
            crate::util::log(format!("picture: {:08x}", e.code().0));
            None
        }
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
    let (mut deck, mut set) = (Deck::new(), Settings::from_store(&Store::parse("")));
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
    let pics: [Option<Arc<crate::gfx::Target>>; 2] = std::array::from_fn(|i| m.feeds[i].as_ref()?.rect.and_then(|r| picture(gpu, i, r.w, r.h)));
    let mut now = 1000.0;
    let mut frame = |ui: &mut Ui, now: f64| {
        o.begin(ui, &m, now);
        ui.begin(now);
        let r = ui.paint(rgb(0x000000), 0, |ui| {
            let k = ui.p.scale;
            for (i, (f, c)) in m.feeds.iter().zip([rgb(0x5E86C4), rgb(0xD08A5C)]).enumerate() {
                if let Some(r) = f.as_ref().and_then(|f| f.rect).filter(|_| m.phase == Phase::Live) {
                    let q = Rect::new(r.x / k, r.y / k, r.w / k, r.h / k);
                    match &pics[i] {
                        Some(t) => ui.p.picture(t, q, if i == 1 && m.arrange == ArrangeKey::Wipe { crate::stage::wipe_radius(&r) / k } else { 0.0 }),
                        None => fake(&ui.p, q, c),
                    }
                }
            }
            // 実際には 2 つの窓に分かれる。ここでは重ねて 1 枚にする
            if o.page_wanted(&m) {
                o.page(ui, &m, &s.theme);
            }
            o.over(ui, &m, &mut deck, &mut set)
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

pub fn choices(ja: bool, s: &Settings) -> Choices {
    let auto = |n: &str| vec![(String::new(), n.to_string())];
    let w = Words(ja);
    Choices {
        adapters: auto(w.t("自動", "Automatic")),
        outputs: auto(w.t("Windows の既定", "Windows default")),
        gpus: auto(w.t("自動(画面を出している GPU)", "Automatic (display GPU)")),
        monitors: auto(w.t("窓のある画面", "The one with the window")),
        hevc: true,
        folder: "D:\\Videos\\Mizukagami".into(),
        port: 7000,
        autostart: false,
        busy: false,
        seen: !s.hide_settings,
        gpu: s.gpu.clone(),
    }
}

pub fn prefs(gpu: &Arc<Gpu>, dir: &Path, name: &str, page: Page, ja: bool, t: Palette, size: (f32, f32), scale: f32, edit: impl Fn(&mut Settings), steps: &[&dyn Fn(&mut Input)]) {
    let px = ((size.0 * scale) as u32, (size.1 * scale) as u32);
    let mut ui = Ui::new(Painter::new(gpu, Kind::Image, px, scale).unwrap(), t);
    let mut s = Settings::from_store(&Store::parse(""));
    edit(&mut s);
    let (w, c) = (Words(ja), choices(ja, &s));
    let mut p = Prefs::new();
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

/// 映像の代わりの絵。
fn photo(gpu: &Arc<Gpu>, w: u32, h: u32, hue: Color) -> Arc<crate::gfx::Target> {
    let mut p = Painter::new(gpu, Kind::Image, (w, h), 1.0).unwrap();
    let _ = p.open(hue);
    fake(&p, Rect::new(0.0, 0.0, w as f32, h as f32), hue);
    let _ = p.close(0);
    p.image().unwrap().clone()
}

/// 操作パネルを、1 つの窓として描く。
#[allow(clippy::too_many_arguments)]
fn deck(gpu: &Arc<Gpu>, dir: &Path, name: &str, tab: Tab, ja: bool, t: Palette, size: (f32, f32), scale: f32, edit: impl Fn(&mut Model, &mut Settings), steps: &[&dyn Fn(&mut Input)]) {
    let px = ((size.0 * scale) as u32, (size.1 * scale) as u32);
    let mut ui = Ui::new(Painter::new(gpu, Kind::Image, px, scale).unwrap(), t);
    let mut s = Settings::from_store(&Store::parse(""));
    let mut m = model(ja);
    m.phase = Phase::Live;
    m.deck_open = true;
    m.feeds = [Some(feed("iPad", (2732, 2048), "H.265")), Some(Feed { id: 2, muted: true, level: [0.0; 2], ..feed("iPhone", (1180, 2556), "H.264") })];
    for (i, (f, c)) in m.feeds.iter_mut().flatten().zip([rgb(0x5E86C4), rgb(0xD08A5C)]).enumerate() {
        let (w, h) = (f.size.0 / 8, f.size.1 / 8);
        f.pic = Some(picture(gpu, i, w as f32 * 3.0, h as f32 * 3.0).unwrap_or_else(|| photo(gpu, w, h, c)));
        f.thumb = f.pic.clone();
        s.device_mut(&f.dev).name = f.name.clone();
    }
    s.tab = tab;
    edit(&mut m, &mut s);
    m.profiles = s.profiles.iter().map(|p| (p.id, p.name.clone())).collect();
    let mut d = Deck::new();
    let mut now = 1000.0;
    for i in 0..steps.len().max(1) * 40 {
        if i % 40 == 5 {
            if let Some(f) = steps.get(i / 40) {
                f(&mut ui.input);
            }
        }
        ui.begin(now);
        let mut c = vec![];
        let _ = ui.paint(t.paper, 0, |ui| d.draw(ui, &m, &mut s, Rect::new(0.0, 0.0, size.0, size.1), &mut c));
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

pub fn run(gpu: &Arc<Gpu>, dir: &Path, only: &str) {
    let _ = std::fs::create_dir_all(dir);
    match only {
        "deck" => return decks(gpu, dir),
        "prefs" => return pages(gpu, dir),
        "readme" => return readme(gpu, dir),
        o if o == "motion" || o.starts_with("motion-") => return super::film::motions(gpu, dir, o.trim_start_matches("motion").trim_start_matches('-')),
        "walk-deck" | "walk-set" | "walk-live" => return walk(gpu, dir, only),
        _ => {}
    }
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
    go("hint-broken", std, 1.0, LIGHT, with(true, &|m| { m.phase = Phase::Connecting("iPad".into()); m.pad = true; m.hint = Some(Hint::Broken); }), none());
    go("hint-slow", std, 1.0, LIGHT, with(true, &|m| { m.phase = Phase::Connecting("iPad".into()); m.pad = true; m.hint = Some(Hint::Slow); }), none());
    go("lost", std, 1.0, DARK, with(true, &|m| m.toasts = vec![Toast::new(1, "iPhone との通信が途切れました".into(), Tone::Bad, None, 1e9)]), none());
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
    let mute = |m: &mut Model| m.toasts = vec![Toast::new(1, m.w.t("iPad から音が届いていません。つなぎ直すと、音が出ることが多いです", "No sound is coming from iPad. Reconnecting usually fixes it.").into(), Tone::Info, Some((m.w.t("つなぎ直す", "Reconnect").into(), Cmd::Again(1))), 1e18)];
    go("live-void", (1120.0, 518.0), 1.0, LIGHT, with(true, &|m| { one(m); mute(m); }), hover(500.0, 200.0));
    go("live-void-small", (420.0, 620.0), 1.0, LIGHT, with(true, &|m| { one(m); mute(m); }), hover(200.0, 200.0));
    go("live-void-small-en", (420.0, 620.0), 1.0, DARK, with(false, &|m| { one(m); mute(m); }), hover(200.0, 200.0));
    go("live-quiet", (1120.0, 518.0), 1.0, LIGHT, with(true, &|m| { one(m); m.feeds[0].as_mut().unwrap().quiet = true; }), hover(500.0, 200.0));
    go("live-bar-hover", (1120.0, 518.0), 1.5, LIGHT, with(true, &one), hover(590.0, 480.0));
    go("live-rec-stats", (1120.0, 518.0), 1.0, LIGHT, with(true, &|m| { one(m); m.stats = true; m.rec = Some(Recording { secs: 754, waiting: false, paused: false, bytes: 312 << 20, raw: false }); m.toasts = vec![Toast::new(1, "静止画を保存しました".into(), Tone::Good, Some(("フォルダーを開く".into(), Cmd::Close)), 1e9)]; }), hover(500.0, 200.0));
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
    go("two-hidden", (1120.0, 630.0), 1.0, LIGHT, with(true, &|m| { two(m); m.wipe.hidden = true; m.toasts = vec![Toast::new(1, "小さい映像を隠しました。下の操作部からも戻せます".into(), Tone::Info, Some(("元に戻す".into(), Cmd::ShowSub)), 1e9)]; }), hover(500.0, 200.0));
    go("two-away", (1120.0, 630.0), 1.0, LIGHT, with(true, &|m| { two(m); m.feeds.iter_mut().flatten().for_each(|f| f.away = Some(8.0)); }), none());
    go("one-away-en", (520.0, 300.0), 1.0, LIGHT, with(false, &|m| { one(m); m.feeds[0].as_mut().unwrap().away = Some(8.0); }), none());
    go("two-pin", (1120.0, 630.0), 1.0, LIGHT, with(true, &|m| { two(m); m.pin = Some("4827".into()); }), hover(500.0, 300.0));
    go("pin-each-small", (420.0, 620.0), 1.0, DARK, with(false, &|m| (m.phase, m.pin_each) = (Phase::Pin("4827".into()), true)), none());
    go("hint-broken-small", (420.0, 620.0), 1.0, LIGHT, with(true, &|m| (m.phase, m.hint) = (Phase::Connecting("iPhone".into()), Some(Hint::Broken))), none());
    go("pin-small", (420.0, 620.0), 1.0, LIGHT, with(true, &|m| m.phase = Phase::Pin("4827".into())), none());
    go("two-hidden-small", (460.0, 345.0), 1.0, LIGHT, with(true, &|m| { two(m); m.wipe.hidden = true; }), hover(200.0, 150.0));
    let menu = |x: f32, y: f32| -> Vec<(f64, Box<dyn Fn(&mut Input)>)> {
        vec![(50.0, Box::new(at(x, y))), (50.0, Box::new(move |i| { at(x, y)(i); i.pressed = true; i.down = true; })), (50.0, Box::new(|i| { i.released = true; i.down = false; })), (50.0, Box::new(at(x, y - 90.0)))]
    };
    go("menu-small", (460.0, 345.0), 1.0, LIGHT, with(true, &|m| { two(m); m.wipe.hidden = true; }), menu(372.0, 304.0));
    go("menu-mini", (320.0, 180.0), 1.0, LIGHT, with(true, &two), menu(240.0, 140.0));
    let own = |m: &mut Model| { m.deck = true; m.deck_open = true; m.full = true; };
    go("deck-in", (1280.0, 720.0), 1.0, LIGHT, with(true, &|m| { two(m); cam(m); own(m); m.panel = Some(0); }), hover(300.0, 300.0));
    go("deck-in-narrow", (390.0, 844.0), 1.0, LIGHT, with(true, &|m| { one(m); own(m); }), none());
    go("live-frameless", (1120.0, 518.0), 1.0, LIGHT, with(true, &|m| { one(m); m.frameless = true; m.topmost = true; }), hover(500.0, 200.0));
    go("live-bar-en", (820.0, 380.0), 1.25, LIGHT, with(false, &|m| { two(m); m.stats = true; m.stats_corner = Corner::BottomRight; }), hover(400.0, 100.0));
    go("two-stats", (1280.0, 620.0), 1.0, LIGHT, with(true, &|m| { two(m); m.stats = true; m.stats_corner = Corner::TopRight; }), none());
    go("mini-stats", (320.0, 180.0), 1.0, LIGHT, with(true, &|m| { two(m); m.stats = true; }), none());
    go("live-bar-all", (1280.0, 620.0), 1.0, LIGHT, with(true, &|m| { two(m); m.bar = Item::ALL.to_vec(); }), hover(400.0, 100.0));
}

pub fn looks(m: &mut Model, s: &mut Settings) {
    let role = |id: &str, f: &dyn Fn(&mut Device)| {
        let mut d = Device { name: id.into(), ..Default::default() };
        f(&mut d);
        Some(Role { id: id.into(), device: d })
    };
    let w = m.w;
    let base = Scene { size: Some([1280, 720]), roles: [role("iPad", &|_| {}), role("iPhone", &|d| d.main = false)], ..Default::default() };
    let a = s.add_profile(w.t("音ゲー+手元", "Rhythm game + hands"), Scene { wipe: Wipe { x: 0.0, y: 1.0, size: 0.4, hidden: false }, ..base.clone() }).unwrap();
    s.add_profile(w.t("左右に並べる", "Side by side"), Scene { arrange: ArrangeKey::Side, back_color: 0x1c2322, ..base.clone() });
    s.add_profile(w.t("配信用の縦画面", "Vertical stream"), Scene { arrange: ArrangeKey::Stack, size: Some([720, 1280]), back: Back::Blur, ..base });
    s.profiles[0].key = Key { code: 0x31, mods: 1 };
    s.profile = a;
    m.profile = a;
}

fn decks(gpu: &Arc<Gpu>, dir: &Path) {
    let tabs = [(Tab::Video, 1240.0), (Tab::Layout, 1080.0), (Tab::Profiles, 660.0), (Tab::Sound, 660.0), (Tab::Capture, 860.0), (Tab::Status, 1080.0), (Tab::Bar, 860.0)];
    let full = |m: &mut Model, s: &mut Settings| {
        looks(m, s);
        s.replay = 30;
        m.replay = Some((30, 38 << 20));
        m.saved = vec!["Mizukagami 2026-01-05 21-14-03.mp4".into(), "Mizukagami 2026-01-05 21-15-40.png".into()];
        s.stats = true;
    };
    for (t, h) in tabs {
        let n = format!("deck-{}", t.key());
        deck(gpu, dir, &format!("{n}-light"), t, true, LIGHT, (WIDTH, h), 1.0, full, &[]);
        deck(gpu, dir, &format!("{n}-dark-en"), t, false, DARK, (WIDTH, h), 1.0, full, &[]);
        deck(gpu, dir, &format!("{n}-125"), t, true, DARK, (WIDTH, 720.0), 1.25, full, &[]);
        deck(gpu, dir, &format!("{n}-150-narrow"), t, false, LIGHT, (300.0, 640.0), 1.5, full, &[]);
        deck(gpu, dir, &format!("{n}-none"), t, true, LIGHT, (WIDTH, 560.0), 1.0, |m, _| { m.feeds = [None, None]; m.phase = Phase::Waiting; }, &[]);
    }
    deck(gpu, dir, "deck-wide", Tab::Video, true, LIGHT, (700.0, 800.0), 1.0, full, &[]);
    deck(gpu, dir, "deck-video-one", Tab::Video, true, LIGHT, (WIDTH, 760.0), 1.0, |m, s| { full(m, s); m.feeds[1] = None; m.arrange = ArrangeKey::Single; }, &[]);
    deck(gpu, dir, "deck-video-edited", Tab::Video, true, LIGHT, (WIDTH, 1240.0), 1.0, |m, s| { full(m, s); m.undo = true; let f = m.feeds[0].as_mut().unwrap(); f.view.crop = [0.1, 0.05, 0.12, 0.0]; s.device_mut("iPad").tone = [0.2, -0.3, 0.5, 0.1, 0.6]; s.styles[0].edge = 0.4; }, &[]);
    deck(gpu, dir, "deck-profiles-changed", Tab::Profiles, true, DARK, (WIDTH, 660.0), 1.0, |m, s| { full(m, s); m.changed = true; }, &[&at(200.0, 260.0)]);
    deck(gpu, dir, "deck-profiles-empty", Tab::Profiles, true, LIGHT, (WIDTH, 560.0), 1.0, |_, _| {}, &[]);
    deck(gpu, dir, "deck-capture-rec", Tab::Capture, true, LIGHT, (WIDTH, 860.0), 1.0, |m, s| { full(m, s); m.rec = Some(Recording { secs: 754, waiting: false, paused: false, bytes: 312 << 20, raw: false }); }, &[]);
    deck(gpu, dir, "deck-capture-paused-en", Tab::Capture, false, DARK, (WIDTH, 860.0), 1.0, |m, s| { full(m, s); m.rec = Some(Recording { secs: 3754, waiting: false, paused: true, bytes: 3120 << 20, raw: false }); }, &[]);
    deck(gpu, dir, "deck-status-low", Tab::Status, true, LIGHT, (WIDTH, 860.0), 1.0, |m, _| { m.feeds[1] = None; let f = m.feeds[0].as_mut().unwrap(); f.fps = 30.0; f.shown = 30.0; f.pace = 33.3; f.hist.iter_mut().enumerate().for_each(|(i, h)| { if i > 25 { (h.got, h.shown) = (30.0, 30.0); } if i == 12 { h.lost = 4.0; h.shown = 54.0; } }); }, &[]);
    deck(gpu, dir, "deck-popup", Tab::Video, true, LIGHT, (WIDTH, 700.0), 1.0, full, &[&|i| { at(292.0, 26.0)(i); i.pressed = true; i.down = true; }, &|i| { i.released = true; i.down = false; }, &at(250.0, 90.0)]);
    deck(gpu, dir, "deck-find", Tab::Video, true, LIGHT, (WIDTH, 700.0), 1.0, full, &[&|i| { at(140.0, 26.0)(i); i.pressed = true; i.down = true; }, &|i| { i.released = true; i.down = false; }, &|i| i.text = "音".into()]);
    deck(gpu, dir, "deck-keys", Tab::Sound, true, LIGHT, (WIDTH, 660.0), 1.0, full, &[&|i| i.keys = vec![Press { code: VK_TAB, mods: 0 }; 13], &|i| i.keys = vec![Press { code: VK_TAB, mods: 0 }]]);
}

/// 紹介に使う絵。2 倍の解像度で、日本語と英語を書き出す。
fn readme(gpu: &Arc<Gpu>, dir: &Path) {
    for ja in [true, false] {
        let n = |s: &str| format!("{s}-{}", if ja { "ja" } else { "en" });
        let hover = |x: f32, y: f32| -> Vec<(f64, Box<dyn Fn(&mut Input)>)> { vec![(600.0, Box::new(at(x, y)))] };
        let go = |name: &str, size, theme, f: &dyn Fn(&mut Model), steps| {
            let mut m = model(ja);
            f(&mut m);
            overlay(gpu, dir, Shot { name: n(name), size, scale: 2.0, theme, model: m, steps });
        };
        let two = |m: &mut Model| {
            m.phase = Phase::Live;
            m.feeds = [Some(feed("iPad", (2732, 2048), "H.265")), Some(Feed { id: 2, muted: true, ..feed("iPhone", (1180, 2556), "H.264") })];
        };
        let std = (1120.0, 630.0);
        go("wait-light", std, LIGHT, &|_| {}, vec![]);
        go("wait-dark", std, DARK, &|_| {}, vec![]);
        go("wipe", std, LIGHT, &two, vec![]);
        go("wipe-bar", std, LIGHT, &two, hover(500.0, 200.0));
        go("side", std, LIGHT, &|m| { two(m); m.arrange = ArrangeKey::Side; }, vec![]);
        for (t, h) in [(Tab::Video, 1000.0), (Tab::Layout, 1045.0), (Tab::Profiles, 470.0)] {
            deck(gpu, dir, &n(&format!("panel-{}", t.key())), t, ja, LIGHT, (WIDTH, h), 2.0, |m, s| looks(m, s), &[]);
        }
        prefs(gpu, dir, &n("settings-picture"), Page::Picture, ja, LIGHT, (920.0, 680.0), 2.0, |_| {}, &[]);
    }
}

fn pages(gpu: &Arc<Gpu>, dir: &Path) {
    let big = (920.0, 680.0);
    for p in PAGES {
        prefs(gpu, dir, &format!("set-{p:?}-light").to_lowercase(), p, true, LIGHT, (920.0, 900.0), 1.0, |_| {}, &[]);
        prefs(gpu, dir, &format!("set-{p:?}-dark-en").to_lowercase(), p, false, DARK, big, 1.25, |s| { s.quality = Quality::Custom; s.record = Record::Raw; s.back = Back::Image; s.port = 7100; s.trusted.push(([1; 32], "iPhone".into())); }, &[]);
        prefs(gpu, dir, &format!("set-{p:?}-narrow").to_lowercase(), p, true, LIGHT, (560.0, 700.0), 1.5, |s| { s.quality = Quality::Custom; s.hide_settings = false; s.trusted.push(([1; 32], "iPhone".into())); }, &[]);
    }
    prefs(gpu, dir, "set-popup", Page::General, true, LIGHT, big, 1.0, |_| {}, &[&|i| { at(700.0, 110.0)(i); i.pressed = true; i.down = true; }, &|i| { i.released = true; i.down = false; }, &at(700.0, 185.0)]);
    prefs(gpu, dir, "set-focus", Page::Connect, true, LIGHT, big, 1.0, |_| {}, &[&|i| i.keys = vec![Press { code: VK_TAB, mods: 0 }; 14], &|i| i.keys = vec![Press { code: VK_TAB, mods: 0 }]]);
    prefs(gpu, dir, "set-find", Page::Picture, true, DARK, big, 1.0, |_| {}, &[&|i| { at(100.0, 28.0)(i); i.pressed = true; i.down = true; }, &|i| { i.released = true; i.down = false; }, &|i| i.text = "録画".into()]);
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

/// すべての部品をキーボードだけで巡り、何が変わるかを書き出す。何も起きない部品を見つける。
fn walk(gpu: &Arc<Gpu>, dir: &Path, only: &str) {
    let panel = only == "walk-deck";
    type Shot = (String, String);
    let key = |c: u16| vec![Press { code: c, mods: 0 }];
    let tries: [(&str, Vec<(Vec<Press>, &str)>); 9] = [
        ("Enter", vec![(key(VK_RETURN), "")]),
        ("Right", vec![(key(VK_RIGHT), "")]),
        ("Left", vec![(key(VK_LEFT), "")]),
        ("type 7", vec![(vec![Press { code: b'A' as u16, mods: 1 }], ""), (vec![], "7"), (key(VK_RETURN), "")]),
        ("Enter Down Enter", vec![(key(VK_RETURN), ""), (key(VK_DOWN), ""), (key(VK_RETURN), "")]),
        ("Enter 77", vec![(key(VK_RETURN), ""), (vec![], "77"), (key(VK_RETURN), "")]),
        ("Alt+Down", vec![(vec![Press { code: VK_DOWN, mods: 2 }], "")]),
        ("type 123456", vec![(vec![Press { code: b'A' as u16, mods: 1 }], ""), (vec![], "123456"), (key(VK_RETURN), "")]),
        ("Enter F6", vec![(key(VK_RETURN), ""), (key(0x75), "")]),
    ];
    let mut out = String::new();
    let mut go = |name: String, ui: &mut Ui, run: &mut dyn FnMut(&mut Ui, usize, bool) -> Shot| {
        let mut now = 1000.0;
        let mut frame = |ui: &mut Ui, keys: Vec<Press>, text: &str, now: &mut f64, run: &mut dyn FnMut(&mut Ui, usize, bool) -> Shot, first: bool| {
            ui.input.keys = keys;
            ui.input.text = text.into();
            ui.begin(*now);
            let r = run(ui, 0, first);
            ui.end_input();
            *now += 300.0;
            r
        };
        frame(ui, vec![], "", &mut now, run, true);
        ui.ring = true;
        for _ in 0..3 {
            frame(ui, vec![], "", &mut now, run, false);
        }
        let stops = ui.stops();
        let mut dead = 0;
        for (k, r) in &stops {
            let mut found = None;
            for (n, steps) in &tries {
                (ui.focus, ui.ring, ui.popup, ui.popup_result) = (0, true, None, None);
                ui.input = Input::default();
                frame(ui, vec![], "", &mut now, run, true);
                let base = frame(ui, vec![], "", &mut now, run, false);
                (ui.focus, ui.ring) = (*k, true);
                let mut acts = String::new();
                let mut last = base.clone();
                for (keys, text) in steps {
                    last = frame(ui, keys.clone(), text, &mut now, run, false);
                    acts += &last.1;
                }
                let e = frame(ui, vec![], "", &mut now, run, false);
                acts += &e.1;
                last.0 = e.0;
                let old: Vec<&str> = base.0.lines().collect();
                let mut d: Vec<&str> = last.0.lines().filter(|l| !old.contains(l)).collect();
                if d.is_empty() && last.0.lines().count() < old.len() {
                    d.push("line removed");
                }
                if !d.is_empty() || !acts.is_empty() {
                    found = Some(format!("{n}: {} {acts}", d.join(" | ")));
                    break;
                }
            }
            dead += found.is_none() as usize;
            out += &format!("{name} {:4.0},{:4.0} {:3.0}x{:2.0}  {}\n", r.x, r.y, r.w, r.h, found.unwrap_or("DEAD".into()));
        }
        out += &format!("{name}: {} stops, {dead} dead\n", stops.len());
    };
    for (t, two) in TABS.iter().flat_map(|t| [(*t, true), (*t, false)]).chain([(Tab::Bar, true)]).filter(|_| panel) {
        let mut ui = Ui::new(Painter::new(gpu, Kind::Image, (40, 300), 0.1).unwrap(), LIGHT);
        let mut s = Settings::from_store(&Store::parse(""));
        let mut m = model(true);
        m.phase = Phase::Live;
        m.feeds = [Some(feed("iPad", (2732, 2048), "H.265")), two.then(|| Feed { id: 2, ..feed("iPhone", (1180, 2556), "H.264") })];
        m.replay = Some((30, 9 << 20));
        m.saved = vec!["a.mp4".into()];
        m.undo = true;
        m.outputs.push(("x".into(), "Speaker".into()));
        looks(&mut m, &mut s);
        m.profiles = s.profiles.iter().map(|p| (p.id, p.name.clone())).collect();
        m.changed = two;
        s.tab = t;
        s.replay = 30;
        s.wipe = Wipe { x: 0.4, y: 0.4, size: 0.2, hidden: false };
        (s.shape, s.back_color, s.stats_corner) = (Shape::Wide, 0x123456, Corner::BottomLeft);
        s.bar.swap(0, 1);
        s.styles.iter_mut().for_each(|s| s.edge = 0.3);
        for f in m.feeds.iter_mut().flatten() {
            (f.view.zoom, f.view.crop) = (1.5, [0.1; 4]);
            s.device_mut(&f.dev).tone[0] = 0.2;
        }
        let first = s.clone();
        let mut d = Deck::new();
        go(format!("deck {} {}", t.key(), if two { "two" } else { "one" }), &mut ui, &mut |ui, _, reset| {
            if reset {
                (s, d) = (first.clone(), Deck::new());
                d.open.insert("*", true);
            }
            let mut c = vec![];
            let _ = ui.paint(LIGHT.paper, 0, |ui| d.draw(ui, &m, &mut s, Rect::new(0.0, 0.0, 400.0, 3000.0), &mut c));
            let mut open: Vec<_> = d.open.iter().map(|o| format!("open {o:?}")).collect();
            open.sort();
            (format!("{}\nwho {}\nfind {}\n{}", s.to_store().text(), d.who, d.find.as_ref().map_or(String::new(), |f| f.string()), open.join("\n")), c.iter().map(|c| format!("[{c:?}]")).collect())
        });
    }
    let c = Choices {
        adapters: vec![(String::new(), "auto".into()), ("a".into(), "a".into())],
        outputs: vec![(String::new(), "auto".into()), ("a".into(), "a".into())],
        gpus: vec![(String::new(), "auto".into()), ("a".into(), "a".into())],
        monitors: vec![(String::new(), "auto".into()), ("a".into(), "a".into())],
        hevc: true,
        folder: "D:\\Videos".into(),
        port: 7000,
        autostart: false,
        busy: true,
        seen: false,
        gpu: "b".into(),
    };
    for p in PAGES.into_iter().filter(|_| only == "walk-set") {
        let mut ui = Ui::new(Painter::new(gpu, Kind::Image, (92, 300), 0.1).unwrap(), LIGHT);
        let mut s = Settings::from_store(&Store::parse(""));
        s.quality = Quality::Custom;
        s.trusted.push(([1; 32], "iPhone".into()));
        (s.master, s.wipe.size, s.back_color, s.hold, s.stats, s.shot_each, s.reduce_motion) = (0.5, 0.5, 0x123456, 60, true, true, true);
        s.keys[0] = Key { code: 0x76, mods: 0 };
        looks(&mut model(true), &mut s);
        let first = s.clone();
        let mut d = Prefs::new();
        go(format!("set {p:?}"), &mut ui, &mut |ui, _, reset| {
            if reset {
                (s, d) = (first.clone(), Prefs::new());
                d.page = p;
            }
            let _ = ui.paint(LIGHT.paper, 0, |ui| d.draw(ui, Words(true), &mut s, &c));
            let a: String = d.asks.drain(..).map(|a| format!("[{a:?}]")).collect();
            (format!("{}\npage {:?}\nfind {}", s.to_store().text(), d.page, d.find.as_ref().map_or(String::new(), |f| f.string())), a)
        });
    }
    let sets: [(&str, fn(&mut Model)); 4] = [
        ("live two", |m| m.bar = Item::ALL.to_vec()),
        ("live hidden", |m| {
            m.wipe.hidden = true;
            m.bar = Item::ALL.to_vec();
        }),
        ("live one", |m| {
            m.feeds[1] = None;
            m.rec = Some(Recording { secs: 5, waiting: false, paused: false, bytes: 1, raw: false });
        }),
        ("waiting", |m| {
            m.phase = Phase::Waiting;
            m.feeds = [None, None];
        }),
    ];
    for (n, f) in sets.iter().filter(|_| only == "walk-live") {
        let mut ui = Ui::new(Painter::new(gpu, Kind::Image, (160, 90), 0.1).unwrap(), LIGHT);
        let mut m = model(true);
        m.phase = Phase::Live;
        m.replay = Some((30, 9 << 20));
        m.feeds = [Some(feed("iPad", (2732, 2048), "H.265")), Some(Feed { id: 2, ..feed("iPhone", (1180, 2556), "H.264") })];
        f(&mut m);
        let sz = |f: &Option<Feed>| f.as_ref().map(|f| f.view.size(f.size.0 as f32, f.size.1 as f32));
        let (a, b) = compose(160.0, 90.0, m.arrange.into(), sz(&m.feeds[0]), sz(&m.feeds[1]), &m.wipe);
        for (f, r) in m.feeds.iter_mut().zip([a, b]) {
            if let Some(f) = f {
                f.rect = r;
            }
        }
        let mut s = Settings::from_store(&Store::parse(""));
        looks(&mut m, &mut s);
        m.profiles = s.profiles.iter().map(|p| (p.id, p.name.clone())).collect();
        let first = s.clone();
        let (mut o, mut d) = (Overlay::new(), Deck::new());
        let mut now = 1000.0;
        go(n.to_string(), &mut ui, &mut |ui, _, reset| {
            if reset {
                (s, o, d) = (first.clone(), Overlay::new(), Deck::new());
            }
            now += 300.0;
            o.wake(now);
            o.begin(ui, &m, now);
            let _ = ui.paint(LIGHT.paper, 0, |ui| {
                if o.page_wanted(&m) {
                    o.page(ui, &m, &LIGHT);
                }
                o.over(ui, &m, &mut d, &mut s);
            });
            (s.to_store().text(), o.cmds.drain(..).map(|c| format!("[{c:?}]")).collect())
        });
    }
    let _ = std::fs::write(dir.join(format!("{only}.txt")), out);
}
