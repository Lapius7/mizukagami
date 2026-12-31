//! 設定画面。左で項目を選び、右で変える。変えた内容はすぐに効く。
//! ここに置くのは、たまに変えるもの。映しながら変えるものは、操作パネル(`deck`)に置く。

use super::deck::{mini, shape_icon, shape_name, stats_rows, swatches};
use super::kit::*;
use super::model::Words;
use super::paint::*;
use super::sample;
use receiver_core::motion;
use receiver_core::layout::{Rect, Wipe, WIPE_MAX, WIPE_MIN};
use receiver_core::settings::*;

/// 選択肢のうち、PC の状態で決まるもの。
#[derive(Clone, Default)]
pub struct Choices {
    /// (保存する値, 見せる名前)
    pub adapters: Vec<(String, String)>,
    pub outputs: Vec<(String, String)>,
    pub gpus: Vec<(String, String)>,
    pub monitors: Vec<(String, String)>,
    pub hevc: bool,
    pub folder: String,
    /// いま待ち受けているポート。
    pub port: u16,
    /// Windows と一緒に起動する。設定ファイルではなく、Windows 側に覚えさせる。
    pub autostart: bool,
    /// 映している端末がある。接続の設定は、つなぎ直すまで変わらない。
    pub busy: bool,
    /// 設定の窓が画面共有に写る。
    pub seen: bool,
    /// いま使っている GPU の選び方。
    pub gpu: String,
}

#[derive(Debug, PartialEq)]
pub enum Ask {
    PickFolder,
    OpenFolder,
    PickImage,
    License,
    Source,
    Log,
    Close,
    /// アプリを閉じて開き直す。
    Reopen,
    Autostart(bool),
    /// 操作パネルを開く。
    Deck(Tab),
    /// 切断して、新しい設定でつなぎ直させる。
    Drop,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Picture,
    Sound,
    Two,
    Window,
    Connect,
    Stats,
    Save,
    Share,
    Keys,
    General,
}

pub const PAGES: [Page; 10] = [Page::Picture, Page::Sound, Page::Two, Page::Window, Page::Connect, Page::Stats, Page::Save, Page::Share, Page::Keys, Page::General];

pub struct Prefs {
    pub page: Page,
    scroll: f32,
    max: f32,
    name: Option<Edit>,
    nums: [Option<Edit>; 3],
    hex: Option<Edit>,
    pub find: Option<Edit>,
    query: String,
    /// 割り当てるキーを待っている操作。
    pub catch: Option<Slot>,
    /// 割り当てを奪った相手の名前。
    took: Option<String>,
    pub asks: Vec<Ask>,
    /// 共有に写る窓で、名前をいったん見せている。
    shown: bool,
    first: Settings,
    body: std::ops::Range<usize>,
    /// 見せているページと、進んできた向き。
    turn: (u32, f32),
    /// 見本の上でつかんだ所。
    hold: Option<(f32, f32)>,
}

/// キーを割り当てられるもの。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Slot {
    Action(usize),
    Profile(u32),
}

pub fn page_name(p: Page, w: Words) -> &'static str {
    match p {
        Page::Picture => w.t("映像", "Video"),
        Page::Sound => w.t("音", "Sound"),
        Page::Two => w.t("2台表示", "Two devices"),
        Page::Window => w.t("窓", "Window"),
        Page::Connect => w.t("接続", "Connection"),
        Page::Stats => w.t("計測", "Statistics"),
        Page::Save => w.t("保存", "Saving"),
        Page::Share => w.t("画面共有", "Screen sharing"),
        Page::Keys => w.t("ショートカット", "Shortcuts"),
        Page::General => w.t("全般", "General"),
    }
}

fn icon(p: Page) -> u16 {
    match p {
        Page::Picture => glyph::VIDEO,
        Page::Sound => glyph::VOLUME,
        Page::Two => glyph::LAYOUT,
        Page::Window => 0xE737,
        Page::Connect => glyph::WIFI,
        Page::Stats => glyph::CHART,
        Page::Save => glyph::FOLDER,
        Page::Share => 0xE72D,
        Page::Keys => 0xE765,
        Page::General => glyph::SETTINGS,
    }
}

pub fn action_name(a: Action, w: Words) -> &'static str {
    match a {
        Action::Fullscreen => w.t("全画面", "Full screen"),
        Action::Mini => w.t("小窓", "Mini window"),
        Action::Topmost => w.t("いつも手前に置く", "Keep on top"),
        Action::Shot => w.t("静止画を保存", "Save a screenshot"),
        Action::Record => w.t("録画の開始と停止", "Start or stop recording"),
        Action::Mute => w.t("消音", "Mute"),
        Action::VolumeUp => w.t("音量を上げる", "Volume up"),
        Action::VolumeDown => w.t("音量を下げる", "Volume down"),
        Action::Rotate => w.t("90° 回す", "Rotate 90°"),
        Action::Swap => w.t("2台を入れ替える", "Swap screens"),
        Action::HideWipe => w.t("重ねた映像を隠す", "Hide the small screen"),
        Action::Arrange => w.t("2台の並べ方を変える", "Change layout"),
        Action::Stats => w.t("計測を表示", "Show statistics"),
        Action::Settings => w.t("設定", "Settings"),
        Action::Crop => w.t("切り抜き", "Crop"),
        Action::Camera => w.t("カメラの操作部を隠す", "Hide camera controls"),
        Action::NextProfile => w.t("次のプロファイル", "Next profile"),
        Action::Deck => w.t("操作パネル", "Control panel"),
        Action::Pause => w.t("録画の一時停止と再開", "Pause or resume recording"),
        Action::Replay => w.t("直前を保存", "Save replay"),
        Action::Frameless => w.t("枠なし", "Frameless"),
    }
}

pub fn key_name(k: Key, w: Words) -> String {
    if k.code == 0 {
        return String::new();
    }
    let mut s = String::new();
    for (b, n) in [(1, "Ctrl+"), (2, "Alt+"), (4, "Shift+")] {
        if k.mods & b != 0 {
            s += n;
        }
    }
    s + &match k.code {
        0x30..=0x39 | 0x41..=0x5a => (k.code as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", k.code - 0x6f),
        0x60..=0x69 => format!("{}{}", w.t("テンキー", "Num "), k.code - 0x60),
        VK_LEFT => "←".into(),
        VK_UP => "↑".into(),
        VK_RIGHT => "→".into(),
        VK_DOWN => "↓".into(),
        VK_SPACE => w.t("スペース", "Space").into(),
        VK_HOME => "Home".into(),
        VK_END => "End".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x2d => "Insert".into(),
        0x2e => "Delete".into(),
        0xba => ":".into(),
        0xbb => ";".into(),
        0xbc => ",".into(),
        0xbd => "-".into(),
        0xbe => ".".into(),
        0xbf => "/".into(),
        0xc0 => "@".into(),
        0xdb => "[".into(),
        0xdc => "\\".into(),
        0xdd => "]".into(),
        0xde => "^".into(),
        c => format!("0x{c:02X}"),
    }
}

/// 右側の行を上から置いていく。探しているときは、名前の合う行だけを置く。
struct Rows {
    x: f32,
    y: f32,
    w: f32,
    first: bool,
    find: String,
    hits: usize,
}

const CTL: f32 = 260.0;

impl Rows {
    fn finding(&self) -> bool {
        !self.find.is_empty()
    }
    fn hit(&mut self, s: &str) -> bool {
        let ok = !self.finding() || s.to_lowercase().contains(&self.find);
        self.hits += ok as usize;
        ok
    }
    /// 見出しと説明を左に書き、操作を置く場所を返す。初めの値と違えば、戻すボタンを添える。
    fn row(&mut self, ui: &mut Ui, title: &str, note: &str, wide: f32, changed: Option<bool>) -> Option<(Rect, bool)> {
        if !self.hit(&format!("{title} {note}")) {
            return None;
        }
        let t = ui.t;
        if !self.first {
            ui.p.line((self.x, self.y), (self.x + self.w, self.y), t.line, 1.0);
        }
        self.first = false;
        // 狭い窓では、操作を下の段に置く
        let low = self.w - wide - 60.0 < 170.0 && wide > 100.0;
        let lw = if low { self.w } else { self.w - wide - 60.0 };
        let f = Font::new(12.5).wrap();
        let nh = if note.is_empty() { 0.0 } else { ui.p.measure(note, f, lw).1 };
        let h = if low { 14.0 + 22.0 + nh + 8.0 + 34.0 + 14.0 } else { (24.0 + nh + 24.0).max(54.0) };
        let top = if low { self.y + 12.0 } else { self.y + (h - 22.0 - if nh > 0.0 { nh + 2.0 } else { 0.0 }) / 2.0 };
        ui.p.text(Rect::new(self.x, top, lw, 22.0), title, Font::new(14.0).weight(500), t.ink);
        if nh > 0.0 {
            ui.p.text(Rect::new(self.x, top + 24.0, lw, nh), note, f, t.soft);
        }
        let r = if low {
            Rect::new(self.x, self.y + h - 48.0, wide.min(self.w - 40.0), 34.0)
        } else {
            Rect::new(self.x + self.w - wide, self.y + (h - 34.0) / 2.0, wide, 34.0)
        };
        let mut back = false;
        if changed == Some(true) {
            let q = if low { Rect::new(r.right() + 6.0, r.y, 34.0, 34.0) } else { Rect::new(r.x - 40.0, r.y, 34.0, 34.0) };
            back = ui.icon_sized(("reset", title), q, glyph::RESET, 13.0, RESET.get(), false);
        }
        self.y += h;
        Some((r, back))
    }
    fn head(&mut self, ui: &mut Ui, s: &str) {
        if self.finding() {
            return;
        }
        self.y += 26.0;
        ui.p.text(Rect::new(self.x, self.y, self.w, 24.0), s, Font::new(15.0).weight(600), ui.t.ink);
        self.y += 30.0;
        self.first = true;
    }
    /// 大きな選択。題の下に、幅いっぱいの置き場所を返す。
    fn wide(&mut self, ui: &mut Ui, title: &str, words: &str, h: f32, changed: Option<bool>) -> Option<(Rect, bool)> {
        if !self.hit(&format!("{title} {words}")) {
            return None;
        }
        self.y += if self.first { 6.0 } else { 18.0 };
        self.first = true;
        ui.p.text(Rect::new(self.x, self.y, self.w - 50.0, 26.0), title, Font::new(15.0).weight(600), ui.t.ink);
        let back = changed == Some(true) && ui.icon_sized(("reset", title), Rect::new(self.x + self.w - 34.0, self.y - 4.0, 34.0, 34.0), glyph::RESET, 13.0, RESET.get(), false);
        let r = Rect::new(self.x, self.y + 34.0, self.w, h);
        self.y += 34.0 + h + 12.0;
        Some((r, back))
    }
    fn say(&mut self, ui: &mut Ui, s: &str, c: Color) {
        if self.finding() {
            return;
        }
        let f = Font::new(13.0).wrap();
        let h = ui.p.measure(s, f, self.w).1;
        ui.p.text(Rect::new(self.x, self.y + 10.0, self.w, h), s, f, c);
        self.y += h + 22.0;
        self.first = true;
    }
}

thread_local! {
    static RESET: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
}

impl Prefs {
    pub fn new() -> Prefs {
        Prefs {
            page: Page::Picture,
            scroll: 0.0,
            max: 0.0,
            name: None,
            nums: [None, None, None],
            hex: None,
            find: None,
            query: String::new(),
            catch: None,
            took: None,
            asks: vec![],
            shown: false,
            first: Settings::from_store(&Store::parse("")),
            body: 0..0,
            turn: (Page::Picture as u32, 0.0),
            hold: None,
        }
    }

    pub fn go(&mut self, p: Page) {
        self.page = p;
        self.scroll = 0.0;
        self.catch = None;
        self.took = None;
        self.query.clear();
        self.find = None;
    }

    pub fn draw(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices) {
        let (pw, ph) = ui.p.dips();
        let t = ui.t;
        RESET.set(w.t("初期値に戻す", "Reset"));
        let side = if pw < 720.0 { 60.0 } else { 204.0 };
        ui.p.fill(Rect::new(0.0, 0.0, side, ph), 0.0, t.water);
        // 項目を探す欄
        let fk = id("prefs-find");
        let step = ((ph - 62.0) / PAGES.len() as f32).clamp(30.0, 40.0);
        if side > 100.0 {
            self.search(ui, w, fk, Rect::new(10.0, 12.0, side - 20.0, 32.0));
        }
        if self.catch.is_none() && ui.popup.is_none() && !ui.typing() && ui.key(VK_ESCAPE) {
            self.asks.push(Ask::Close);
        }
        let mut to = None;
        let cells: Vec<Rect> = (0..PAGES.len()).map(|i| Rect::new(10.0, if side > 100.0 { 54.0 } else { 12.0 } + i as f32 * step, side - 20.0, step - 4.0)).collect();
        let now = PAGES.iter().position(|p| *p == self.page).filter(|_| self.query.is_empty());
        let y = ui.go(id("page-at"), now.unwrap_or(0) as f32, motion::SELECT);
        let on = ui.go(id("page-on"), now.is_some() as u8 as f32, motion::TINT);
        if on > 0.0 {
            let q = Rect::new(10.0, cells[0].y + y * step, side - 20.0, step - 4.0);
            ui.p.fill(q, ROUND, t.panel.a(on));
            ui.p.fill(Rect::new(q.x, q.y + 9.0, 3.0, q.h - 18.0), 1.5, t.accent.a(on));
        }
        for (i, p) in PAGES.iter().enumerate() {
            let r = cells[i];
            let k = id(("page", i));
            let (over, down, hit) = ui.press(k, r);
            let here = *p == self.page && self.query.is_empty();
            let on = ui.go(id((k, "on")), here as u8 as f32, motion::TINT);
            let h = ui.go(id((k, "h")), over as u8 as f32 + down as u8 as f32 * 0.6, motion::HOVER);
            ui.p.fill(r, ROUND, t.panel.a(0.55 * h * (1.0 - on)));
            let ink = t.soft.mix(t.accent, on);
            ui.p.icon(Rect::new(r.x + 6.0, r.y, 28.0, r.h), icon(*p), 16.0, ink);
            if side > 100.0 {
                let f = Font::new(13.5).weight(if here { 600 } else { 400 });
                ui.p.text(Rect::new(r.x + 42.0, r.y, r.w - 46.0, r.h), page_name(*p, w), f, t.soft.mix(t.ink, on.max(h.min(1.0))));
            } else {
                ui.tip(k, r, page_name(*p, w), false);
            }
            ui.focus_ring(k, r, 8.0);
            if hit {
                to = Some(*p);
            }
        }
        if let Some(p) = to {
            self.go(p);
        }
        // 選択中の部品が見えるように送る
        let x = side + if pw < 720.0 { 24.0 } else { 36.0 };
        let wide = (pw - x - (x - side)).min(700.0);
        let top = 74.0;
        let area = Rect::new(side, top, pw - side, ph - top);
        if ui.ring {
            if let Some((_, f)) = ui.focus_at().filter(|f| self.body.contains(&f.0)) {
                if f.bottom() > ph - 24.0 {
                    self.scroll += f.bottom() - ph + 24.0;
                } else if f.y < top + 12.0 {
                    self.scroll += f.y - top - 12.0;
                }
            }
        }
        if ui.over(&area) && ui.input.wheel != 0.0 && self.max > 0.0 {
            // つまみの上でも、画面を送る方を優先する
            self.scroll -= ui.input.wheel * 64.0;
            ui.input.wheel = 0.0;
        }
        self.scroll = self.scroll.clamp(0.0, self.max);
        let off = ui.go(id(("scroll", self.page as u32, self.query.is_empty())), self.scroll, motion::SCROLL);
        // 見本は、操作を送っても見えるように上へ残す。低い窓では、いっしょに送る
        let stage = self.query.is_empty() && matches!(self.page, Page::Picture | Page::Two | Page::Window | Page::Stats | Page::Share);
        let tall = if stage { sample::TALL + 18.0 } else { 0.0 };
        let stay = tall > 0.0 && ph >= 560.0;
        let y0 = top - (off * ui.p.scale).round() / ui.p.scale;
        let mut rows = Rows { x, y: y0, w: wide, first: true, find: self.query.clone(), hits: 0 };
        let title = if rows.finding() { w.t("見つかった設定", "Results") } else { page_name(self.page, w) };
        // 選んだページが下にあれば下から、上にあれば上から寄る
        let key = if rows.finding() { 99 } else { self.page as u32 };
        if self.turn.0 != key {
            let at = |k: u32| PAGES.iter().position(|p| *p as u32 == k).unwrap_or(0);
            self.turn = (key, if at(key) >= at(self.turn.0) { 22.0 } else { -22.0 });
            ui.preset(id("page-turn"), 0.0);
            ui.preset(id("page-veil"), 0.4);
        }
        let low = (1.0 - ui.go(id("page-turn"), 1.0, motion::TURN)) * self.turn.1;
        let veil = ui.go(id("page-veil"), 1.0, motion::ENTER);
        ui.p.text(Rect::new(x, 24.0, rows.w * if side > 100.0 { 0.8 } else { 0.48 }, 40.0), title, Font::new(24.0).weight(600), t.ink);
        let first = ui.placed();
        if side < 100.0 {
            // 狭い窓では、探す欄を見出しの横に置く
            self.search(ui, w, fk, Rect::new(x + rows.w * 0.5, 28.0, rows.w * 0.5 - 48.0, 32.0));
        }
        if !rows.finding() && !matches!(self.page, Page::Share) {
            let q = Rect::new(x + rows.w - 40.0, 26.0, 40.0, 36.0);
            let items = [w.t("このページを初期値に戻す", "Reset this page").to_string()];
            if ui.menu("page-more", q, glyph::MORE, w.t("その他", "More"), &items) == Some(0) {
                self.reset(s);
            }
        }
        ui.p.push_clip(area);
        ui.p.push_shift(0.0, low);
        ui.p.push_fade(veil);
        if stage {
            let r = Rect::new(x, if stay { top } else { y0 }, wide, sample::TALL);
            match self.page {
                Page::Picture => sample::picture(ui, w, s, r),
                Page::Two => sample::two(ui, w, s, r, &mut self.hold),
                Page::Window => sample::window(ui, w, s, r),
                Page::Stats => sample::stats(ui, w, s, r),
                _ => sample::share(ui, w, s, r),
            }
        }
        let under = Rect::new(side, if stay { top + tall - 8.0 } else { top }, pw - side, ph);
        rows.y += tall;
        ui.p.push_clip(under);
        // 見本や見出しの下に送った部品は、押せないようにする
        ui.blocked = Some(Rect::new(side, 0.0, pw - side, under.y));
        if rows.finding() {
            for p in PAGES {
                self.one(p, ui, w, s, c, &mut rows);
            }
            if rows.hits == 0 {
                rows.find.clear();
                rows.say(ui, w.t("見つかりません", "Nothing found"), t.soft);
            }
        } else {
            self.one(self.page, ui, w, s, c, &mut rows);
        }
        ui.blocked = None;
        ui.p.pop_clip();
        ui.p.pop_fade(veil);
        ui.p.pop_pose();
        ui.p.pop_clip();
        self.body = first..ui.placed();
        let height = rows.y - y0 + 40.0;
        self.max = (height - area.h).max(0.0);
        if off > 0.5 {
            let k = (off / 24.0).min(1.0);
            ui.p.line((side, under.y - 0.5), (pw, under.y - 0.5), t.line.a(k), 1.0);
        }
        if self.max > 0.0 {
            let (y, h) = (under.y + 4.0, ph - under.y - 8.0);
            let th = (h * area.h / height).max(32.0);
            ui.p.fill(Rect::new(pw - 7.0, y + (h - th) * (off / self.max).clamp(0.0, 1.0), 3.0, th), 1.5, t.press);
        }
    }

    fn search(&mut self, ui: &mut Ui, w: Words, k: u64, q: Rect) {
        let mut e = self.find.take().unwrap_or_default();
        if ui.focus == k && !e.string().is_empty() && ui.key(VK_ESCAPE) {
            e = Edit::default();
        }
        ui.field("prefs-find", q, &mut e);
        self.query = e.string().trim().to_lowercase();
        if e.string().is_empty() && ui.focus != k {
            ui.p.icon(Rect::new(q.x + 8.0, q.y, 16.0, q.h), glyph::SEARCH, 12.0, ui.t.soft);
            ui.p.text(Rect::new(q.x + 32.0, q.y, q.w - 36.0, q.h), w.t("設定を探す", "Find a setting"), Font::new(13.0), ui.t.soft);
        }
        self.find = Some(e);
    }

    fn one(&mut self, p: Page, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices, r: &mut Rows) {
        match p {
            Page::Picture => self.picture(ui, w, s, c, r),
            Page::Sound => self.sound(ui, w, s, c, r),
            Page::Two => self.two(ui, w, s, r),
            Page::Window => self.window(ui, w, s, c, r),
            Page::Connect => self.connect(ui, w, s, c, r),
            Page::Stats => self.stats(ui, w, s, r),
            Page::Save => self.save(ui, w, s, c, r),
            Page::Share => self.share(ui, w, s, r),
            Page::Keys => self.keys(ui, w, s, r),
            Page::General => self.general(ui, w, s, c, r),
        }
    }

    /// 開いているページを、初めの値に戻す。受信名と登録した端末は消さない。
    fn reset(&mut self, s: &mut Settings) {
        let d = &self.first;
        match self.page {
            Page::Picture => (s.quality, s.width, s.height, s.fps, s.hevc, s.smooth, s.scaling, s.gpu) = (d.quality, d.width, d.height, d.fps, d.hevc, d.smooth, d.scaling, d.gpu.clone()),
            Page::Sound => (s.output, s.master, s.buffer, s.sub_muted, s.sound_notice) = (d.output.clone(), d.master, d.buffer, d.sub_muted, d.sound_notice),
            Page::Two => (s.arrange, s.wipe, s.styles) = (d.arrange, d.wipe, d.styles),
            Page::Window => (s.shape, s.back, s.back_color, s.frameless, s.topmost, s.keep_place, s.monitor, s.hide_after) = (d.shape, d.back, d.back_color, d.frameless, d.topmost, d.keep_place, d.monitor.clone(), d.hide_after),
            Page::Connect => (s.pin, s.adapter, s.port, s.hold) = (d.pin, d.adapter.clone(), d.port, d.hold),
            Page::Stats => (s.stats, s.stats_shared, s.stats_items, s.stats_corner, s.stats_scale) = (d.stats, d.stats_shared, d.stats_items, d.stats_corner, d.stats_scale),
            Page::Save => (s.folder, s.record, s.record_auto, s.shot, s.shot_copy, s.shot_each, s.replay) = (String::new(), d.record, d.record_auto, d.shot, d.shot_copy, d.shot_each, d.replay),
            Page::Keys => s.keys = d.keys.clone(),
            Page::General => (s.lang, s.theme, s.reduce_motion, s.video_motion, s.tray) = (d.lang, d.theme, d.reduce_motion, d.video_motion, d.tray),
            Page::Share => {}
        }
    }

    /// 接続中に変えても、つなぎ直すまで効かない項目であることを伝える。
    fn later(&mut self, ui: &mut Ui, w: Words, c: &Choices, r: &mut Rows, what: &str) {
        if r.finding() {
            return;
        }
        if c.busy {
            if let Some((q, _)) = r.row(ui, w.t("映している端末に反映する", "Apply to the connected device"), what, 150.0, None) {
                if ui.button("drop", q, w.t("いったん切断する", "Disconnect"), Look::Plain) {
                    self.asks.push(Ask::Drop);
                }
            }
        } else {
            r.say(ui, what, ui.t.soft);
        }
    }

    fn picture(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices, r: &mut Rows) {
        let d = self.first.clone();
        if let Some((q, back)) = r.wide(ui, w.t("優先するもの", "Priority"), w.t("画質 低遅延 高画質 指定 解像度", "quality speed detail custom resolution"), 78.0, Some(s.quality != d.quality)) {
            let i = Quality::ALL.iter().position(|q| *q == s.quality).unwrap();
            let own = format!("{}×{}・{} fps", s.width, s.height, s.fps);
            let list = [
                (w.t("低遅延", "Speed"), w.t("遅れを抑える", "The least delay"), "1920×1080・60 fps"),
                (w.t("高画質", "Detail"), w.t("細部を残す", "The most detail"), "3840×2160・60 fps"),
                (w.t("指定", "Custom"), w.t("自分で決める", "Choose your own"), own.as_str()),
            ];
            if let Some(n) = cards(ui, "quality", q, &list, i) {
                s.quality = Quality::ALL[n];
            }
            if back {
                s.quality = d.quality;
            }
        }
        if s.quality == Quality::Custom || r.finding() {
            if let Some((q, back)) = r.row(ui, w.t("解像度の上限", "Maximum resolution"), w.t("一覧にない大きさは、数字で入力できます", "Type a size that isn’t on the list"), 340.0, Some((s.width, s.height) != (d.width, d.height))) {
                let items: Vec<String> = RESOLUTIONS.iter().map(|r| format!("{} × {}", r.0, r.1)).chain((!RESOLUTIONS.contains(&(s.width, s.height))).then(|| w.t("自由入力", "Custom size").into())).collect();
                let i = RESOLUTIONS.iter().position(|r| *r == (s.width, s.height)).unwrap_or(RESOLUTIONS.len());
                if let Some(n) = ui.choose("res", Rect::new(q.x, q.y, 170.0, q.h), &items, i) {
                    if let Some(v) = RESOLUTIONS.get(n) {
                        (s.width, s.height) = *v;
                        s.quality = Quality::Custom;
                    }
                }
                if let Some(n) = self.number(ui, 0, Rect::new(q.x + 178.0, q.y, 70.0, q.h), s.width, 320, 8192) {
                    (s.width, s.quality) = (n, Quality::Custom);
                }
                ui.p.text(Rect::new(q.x + 248.0, q.y, 22.0, q.h), "×", Font::new(13.0).center(), ui.t.soft);
                if let Some(n) = self.number(ui, 1, Rect::new(q.x + 270.0, q.y, 70.0, q.h), s.height, 240, 8192) {
                    (s.height, s.quality) = (n, Quality::Custom);
                }
                if back {
                    (s.width, s.height) = (d.width, d.height);
                }
            }
            if let Some((q, back)) = r.row(ui, w.t("コマ数の上限", "Maximum frame rate"), w.t("60 を超える値は、端末が応じた場合だけ効きます", "Above 60 works only if the device agrees"), 300.0, Some(s.fps != d.fps)) {
                let names: Vec<String> = RATES.iter().map(|r| r.to_string()).collect();
                let names: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
                let i = RATES.iter().position(|r| *r == s.fps).unwrap_or(1);
                if let Some(n) = ui.segmented("fps", q, &names, i) {
                    (s.fps, s.quality) = (RATES[n], Quality::Custom);
                }
                if back {
                    s.fps = d.fps;
                }
            }
        }
        let note = if c.hevc {
            w.t("同じ通信量で細部が残ります。映らないときは切ります", "More detail for the same bitrate. Turn off if the video fails")
        } else {
            w.t("この PC には H.265 の復号機能がありません", "This PC has no H.265 decoder")
        };
        if let Some((q, _)) = r.row(ui, w.t("H.265 を使う", "Use H.265"), note, 60.0, None) {
            if ui.toggle("hevc", q, s.hevc && c.hevc) && c.hevc {
                s.hevc = !s.hevc;
            }
        }
        self.later(ui, w, c, r, w.t("ここまでの項目は、次に接続したときから効きます", "The settings above apply from the next connection"));
        r.head(ui, w.t("この PC での見せ方", "On this PC"));
        if let Some((q, _)) = r.row(ui, w.t("コマの間隔を揃える", "Even frame pacing"), w.t("なめらかになる代わりに、最大 1 コマ分遅れます", "Smoother motion, up to one frame more delay"), 60.0, None) {
            if ui.toggle("smooth", q, s.smooth) {
                s.smooth = !s.smooth;
            }
        }
        if let Some((q, back)) = r.row(ui, w.t("拡大と縮小", "Scaling"), if s.scaling == Scaling::Fine { w.t("細部とふちをくっきり見せます", "Keeps edges and detail crisp") } else { w.t("計算を省いて GPU の負荷を下げます", "Simpler filter that loads the GPU less") }, CTL, Some(s.scaling != d.scaling)) {
            if let Some(n) = ui.segmented("scaling", q, &[w.t("きれい", "Fine"), w.t("軽い", "Light")], (s.scaling == Scaling::Fast) as usize) {
                s.scaling = Scaling::ALL[n];
            }
            if back {
                s.scaling = d.scaling;
            }
        }
        if let Some((q, back)) = r.row(ui, "GPU", w.t("変更は次の起動から効きます", "Takes effect after restart"), CTL, Some(s.gpu != d.gpu)) {
            if let Some(n) = pick(ui, "gpu", q, &c.gpus, &s.gpu) {
                s.gpu = n;
            }
            if back {
                s.gpu.clear();
            }
        }
        if s.gpu != c.gpu {
            if let Some((q, _)) = r.row(ui, w.t("GPU を切り替える", "Switch the GPU"), if c.busy { w.t("開き直します。ミラーリングはいったん切れます", "Reopens the app. Mirroring will stop") } else { w.t("アプリを開き直します", "Reopens the app") }, 150.0, None) {
                if ui.button("reopen", q, w.t("今すぐ開き直す", "Reopen now"), Look::Primary) {
                    self.asks.push(Ask::Reopen);
                }
            }
        }
        self.link(ui, w, r, w.t("明るさ、色、切り抜き、向き", "Brightness, color, crop and rotation"), w.t("端末ごとに、映像を見ながら変えます", "Set per device while watching the video"), Tab::Video);
    }

    /// 映しながら変えるものへの入口。
    fn link(&mut self, ui: &mut Ui, w: Words, r: &mut Rows, title: &str, note: &str, t: Tab) {
        if let Some((q, _)) = r.row(ui, title, note, 150.0, None) {
            if ui.button(("link", t as u32), q, w.t("操作パネルを開く", "Open the panel"), Look::Plain) {
                self.asks.push(Ask::Deck(t));
            }
        }
    }

    fn number(&mut self, ui: &mut Ui, i: usize, r: Rect, v: u32, lo: u32, hi: u32) -> Option<u32> {
        let t = ui.entry(("num", i), r, &mut self.nums[i], &v.to_string())?;
        let t: String = t.chars().map(|c| if ('０'..='９').contains(&c) { char::from_u32(c as u32 - 0xfee0).unwrap() } else { c }).filter(|c| c.is_ascii_digit()).collect();
        t.parse::<u32>().ok().map(|n| n.clamp(lo, hi)).filter(|n| *n != v)
    }

    fn dial(ui: &mut Ui, key: &str, r: &mut Rows, title: &str, note: &str, v: f32, g: Range) -> Option<f32> {
        let (q, back) = r.row(ui, title, note, 300.0, Some((v - g.def).abs() > g.step * 0.5))?;
        // 名前は左に書いてあるので、つまみと数だけを置く
        let x = ui.dial_bare(key, q, v, g);
        if back { Some(g.def) } else { x }
    }

    fn sound(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices, r: &mut Rows) {
        let d = self.first.clone();
        if let Some((q, back)) = r.row(ui, w.t("音の出力先", "Output device"), w.t("Windows の既定とは別の出力先も選べます", "Can differ from the Windows default"), CTL, Some(s.output != d.output)) {
            if let Some(n) = pick(ui, "output", q, &c.outputs, &s.output) {
                s.output = n;
            }
            if back {
                s.output.clear();
            }
        }
        if let Some(v) = Self::dial(ui, "p-master", r, w.t("全体の音量", "Master volume"), "", s.master, Range::percent(0.0, 1.0, 1.0)) {
            s.master = v;
        }
        let list = [
            (w.t("低遅延", "Low"), w.t("遅れは最小。通信が揺れると途切れることがあります", "The least delay. May break up when the network jitters"), ""),
            (w.t("標準", "Normal"), w.t("通信の揺れに合わせて、遅れを自動で縮めます", "Shrinks the delay to match the network"), ""),
            (w.t("安定", "Safe"), w.t("多めに溜めて、途切れにくくします", "Holds more to avoid gaps"), ""),
        ];
        if let Some((q, back)) = r.wide(ui, w.t("音の溜め方", "Buffer"), w.t("遅れ 途切れ 低遅延 標準 安定", "latency low normal safe"), deep(ui, r.w, &list), Some(s.buffer != d.buffer)) {
            let i = Buffer::ALL.iter().position(|b| *b == s.buffer).unwrap();
            if let Some(n) = cards(ui, "p-buffer", q, &list, i) {
                s.buffer = Buffer::ALL[n];
            }
            if back {
                s.buffer = d.buffer;
            }
        }
        if let Some((q, _)) = r.row(ui, w.t("2台目は消音で始める", "Start the second device muted"), w.t("一度でも音を出した端末は、次から前の状態に従います", "Devices you have unmuted keep their own setting"), 60.0, None) {
            if ui.toggle("sub-muted", q, s.sub_muted) {
                s.sub_muted = !s.sub_muted;
            }
        }
        if let Some((q, _)) = r.row(ui, w.t("音が届かないときに知らせる", "Tell me when no sound arrives"), w.t("つなぎ直すと、音が出ることが多いです。5秒届かなければ、接続ごとに1回知らせます", "Reconnecting usually fixes it. Shown once per connection after 5 silent seconds"), 60.0, None) {
            if ui.toggle("sound-notice", q, s.sound_notice) {
                s.sound_notice = !s.sound_notice;
            }
        }
        self.link(ui, w, r, w.t("端末ごとの音量、左右、ずれ", "Volume, balance and timing per device"), w.t("目盛りを見ながら変えます", "Adjust while watching the meters"), Tab::Sound);
    }

    fn two(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, r: &mut Rows) {
        let d = self.first.clone();
        if let Some((q, back)) = r.wide(ui, w.t("並べ方", "Layout"), w.t("1台 重ねる 左右 上下", "one overlay side stack"), 88.0, Some(s.arrange != d.arrange)) {
            let i = ArrangeKey::ALL.iter().position(|q| *q == s.arrange).unwrap();
            let names = [w.t("1台だけ", "One screen"), w.t("小さく重ねる", "Overlay"), w.t("左右に並べる", "Side by side"), w.t("上下に並べる", "Stacked")];
            if let Some(n) = tiles(ui, "arrange", q, &names, i, |ui, i, c, on| {
                let k = ArrangeKey::ALL[i];
                mini(ui, c, k, Some((4.0, 3.0)), Some((9.0, 17.0)), &Wipe::default(), on, (k == ArrangeKey::Stack).then_some(1.0));
            }) {
                s.arrange = ArrangeKey::ALL[n];
            }
            if back {
                s.arrange = d.arrange;
            }
        }
        r.head(ui, w.t("小さく重ねた映像", "Small screen"));
        if let Some(v) = Self::dial(ui, "p-size", r, w.t("大きさ", "Size"), "", s.wipe.size, Range::percent(WIPE_MIN, WIPE_MAX, d.wipe.size)) {
            s.wipe.size = v;
        }
        if let Some((q, back)) = r.row(ui, w.t("位置", "Position"), w.t("映像の上でつかんで動かすこともできます", "You can also drag it on the video"), CTL, Some((s.wipe.x, s.wipe.y) != (d.wipe.x, d.wipe.y))) {
            let all = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)];
            let names = [w.t("左上", "Top left"), w.t("右上", "Top right"), w.t("左下", "Bottom left"), w.t("右下", "Bottom right")];
            let i = all.iter().position(|a| *a == (s.wipe.x, s.wipe.y));
            let mut items: Vec<String> = names.map(String::from).to_vec();
            if i.is_none() {
                items.push(format!("{} {:.0}% , {:.0}%", w.t("自由", "Free"), s.wipe.x * 100.0, s.wipe.y * 100.0));
            }
            if let Some(n) = ui.choose("wipe-at", q, &items, i.unwrap_or(4)).and_then(|n| all.get(n)) {
                (s.wipe.x, s.wipe.y) = *n;
            }
            if back {
                (s.wipe.x, s.wipe.y) = (d.wipe.x, d.wipe.y);
            }
        }
        let st = &mut s.styles[1];
        if let Some(v) = Self::dial(ui, "p-round", r, w.t("角の丸み", "Corners"), "", st.round.unwrap_or(0.09), Range::percent(0.0, 1.0, 0.09)) {
            st.round = (v != 0.09).then_some(v);
        }
        if let Some(v) = Self::dial(ui, "p-edge", r, w.t("枠の太さ", "Border"), "", st.edge, Range::percent(0.0, 1.0, 0.0)) {
            st.edge = v;
        }
        self.link(ui, w, r, w.t("位置の微調整、影、不透明度、端末ごとの切り抜き", "Fine position, shadow, opacity and crop"), w.t("映像を見ながら変えます", "Adjust while watching the video"), Tab::Layout);
    }

    fn window(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices, r: &mut Rows) {
        let d = self.first.clone();
        let names: Vec<&str> = Shape::ALL.iter().map(|k| if *k == Shape::Fit { w.t("映像", "Video") } else { shape_name(*k, w) }).collect();
        if let Some((q, back)) = r.wide(ui, w.t("窓の形", "Window shape"), &names.join(" "), 74.0, Some(s.shape != d.shape)) {
            if let Some(n) = tiles(ui, "p-shape", q, &names, Shape::ALL.iter().position(|q| *q == s.shape).unwrap(), |ui, i, c, on| shape_icon(ui, Shape::ALL[i], (4.0, 3.0), Rect::new(c.x, c.y + 4.0, c.w, c.h - 6.0), if on { ui.t.accent } else { ui.t.ink })) {
                s.shape = Shape::ALL[n];
            }
            if back {
                s.shape = d.shape;
            }
        }
        if let Some((q, back)) = r.row(ui, w.t("余白", "Empty area"), w.t("映像の外側に見せるもの", "What shows around the video"), CTL, Some(s.back != d.back)) {
            let i = Back::ALL.iter().position(|q| *q == s.back).unwrap();
            if let Some(n) = ui.segmented("p-back", q, &[w.t("色", "Color"), w.t("ぼかし", "Blur"), w.t("画像", "Image")], i) {
                s.back = Back::ALL[n];
                if s.back == Back::Image && s.back_image.is_empty() {
                    self.asks.push(Ask::PickImage);
                }
            }
            if back {
                s.back = d.back;
            }
        }
        if s.back == Back::Color {
            if let Some((q, back)) = r.row(ui, w.t("余白の色", "Color"), "", 300.0, Some(s.back_color != d.back_color)) {
                if let Some(n) = swatches(ui, "p-back-color", Rect::new(q.x, q.y, 206.0, q.h), &[0x000000, 0x1c2322, 0xffffff, 0x00b140, 0x0047bb, 0xff00ff], s.back_color) {
                    s.back_color = n;
                }
                if let Some(n) = ui.entry("p-hex", Rect::new(q.x + 214.0, q.y, 86.0, q.h), &mut self.hex, &format!("{:06X}", s.back_color)).and_then(|t| color(&t)) {
                    s.back_color = n;
                }
                if back {
                    s.back_color = d.back_color;
                }
            }
        } else if s.back == Back::Image {
            let n = std::path::Path::new(&s.back_image).file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
            if let Some((q, _)) = r.row(ui, w.t("余白の画像", "Image"), if n.is_empty() { w.t("画像を選んでください", "Choose an image") } else { &n }, 100.0, None) {
                if ui.button("p-image", q, w.t("選ぶ", "Choose"), Look::Plain) {
                    self.asks.push(Ask::PickImage);
                }
            }
        }
        if let Some((q, _)) = r.row(ui, w.t("枠なし", "Frameless"), w.t("影と窓のボタンを消し、映像だけにします。画面共有の一覧には残ります", "Hides the shadow and window buttons. Still listed for screen sharing"), 60.0, None) {
            if ui.toggle("p-frameless", q, s.frameless) {
                s.frameless = !s.frameless;
            }
        }
        if let Some((q, _)) = r.row(ui, w.t("いつも手前に置く", "Keep on top"), "", 60.0, None) {
            if ui.toggle("p-topmost", q, s.topmost) {
                s.topmost = !s.topmost;
            }
        }
        r.head(ui, w.t("開き方と操作部", "Opening and controls"));
        if let Some((q, _)) = r.row(ui, w.t("前と同じ場所と大きさで開く", "Reopen at the same place and size"), w.t("切ると、毎回画面の中央に出します", "When off, opens in the center every time"), 60.0, None) {
            if ui.toggle("p-place", q, s.keep_place) {
                s.keep_place = !s.keep_place;
            }
        }
        if let Some((q, back)) = r.row(ui, w.t("全画面にするモニター", "Full screen on"), "", CTL, Some(!s.monitor.is_empty())) {
            if let Some(n) = pick(ui, "p-monitor", q, &c.monitors, &s.monitor) {
                s.monitor = n;
            }
            if back {
                s.monitor.clear();
            }
        }
        if let Some(v) = Self::dial(ui, "p-hide", r, w.t("操作部が消えるまで", "Hide controls after"), "", s.hide_after, Range::new(HIDE_AFTER.0, HIDE_AFTER.1, d.hide_after, 0.1, if w.0 { "秒" } else { "s" })) {
            s.hide_after = v;
        }
    }

    /// 共有に写る窓では、名前を伏せる。
    fn masked(&self, c: &Choices) -> bool {
        c.seen && !self.shown
    }

    fn connect(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices, r: &mut Rows) {
        let d = self.first.clone();
        let hide = self.masked(c);
        if c.seen && !r.finding() {
            if let Some((q, _)) = r.row(ui, w.t("名前を伏せています", "Names are hidden"), w.t("この窓は画面共有に写る設定です", "This window is visible to screen shares"), 100.0, None) {
                if ui.button("unmask", q, if hide { w.t("見せる", "Show") } else { w.t("伏せる", "Hide") }, Look::Plain) {
                    self.shown = hide;
                    self.name = None;
                }
            }
        }
        if let Some((q, _)) = r.row(ui, w.t("受信名", "Name"), w.t("iPhone の一覧に出る名前です", "Shown in the list on iPhone"), CTL, None) {
            if hide {
                ui.p.fill(q, 8.0, ui.t.control);
                ui.p.text(Rect::new(q.x + 12.0, q.y, q.w - 24.0, q.h), "••••••••", Font::new(14.0), ui.t.soft);
            } else if let Some(n) = ui.entry("name", q, &mut self.name, &s.name) {
                let n = clean_name(&n);
                if !n.is_empty() {
                    s.name = n;
                }
            }
        }
        let list = [
            (w.t("初回だけ", "First time"), w.t("一度入力した端末は、次から番号なしでつながります", "Devices that entered a code connect freely afterwards"), ""),
            (w.t("毎回", "Always"), w.t("つなぐたびに番号を求めます", "Asks for a code on every connection"), ""),
            (w.t("なし", "Off"), w.t("同じネットワークの誰でも映せます", "Anyone on this network can connect"), ""),
        ];
        if let Some((q, back)) = r.wide(ui, w.t("番号(PIN)での確認", "Connection code"), w.t("初回だけ 毎回 なし 暗証", "first time always off"), deep(ui, r.w, &list), Some(s.pin != d.pin)) {
            let i = Pin::ALL.iter().position(|p| *p == s.pin).unwrap();
            if let Some(n) = cards(ui, "pin", q, &list, i) {
                s.pin = Pin::ALL[n];
            }
            if back {
                s.pin = d.pin;
            }
        }
        if let Some(v) = Self::dial(ui, "p-hold", r, w.t("切れた端末を待つ時間", "Wait for a lost device"), w.t("この間につなぎ直すと、同じ場所に戻ります", "Reconnect within this time to resume in place"), s.hold as f32, Range::new(0.0, 120.0, d.hold as f32, 5.0, if w.0 { "秒" } else { "s" })) {
            s.hold = v as u32;
        }
        r.head(ui, w.t("iPhone から見つからないとき", "If iPhone can’t find this PC"));
        if let Some((q, back)) = r.row(ui, w.t("使うネットワーク", "Network adapter"), w.t("Wi-Fi と同じネットワークのものを選びます", "Pick the one on the same network as your Wi-Fi"), CTL, Some(!s.adapter.is_empty())) {
            if let Some(n) = pick(ui, "adapter", q, &c.adapters, &s.adapter) {
                s.adapter = n;
            }
            if back {
                s.adapter.clear();
            }
        }
        let now = format!("{} {}", w.t("いまは", "Now using"), c.port);
        let note = if c.port == 0 { w.t("0 にすると自動で選びます", "0 picks one automatically").to_string() } else { format!("{}{}{now}", w.t("0 にすると自動で選びます", "0 picks one automatically"), w.t("。", ". ")) };
        if let Some((q, back)) = r.row(ui, w.t("ポート", "Port"), &note, 100.0, Some(s.port != 0)) {
            if let Some(n) = self.number(ui, 2, q, s.port as u32, 0, 65535) {
                // 1024 未満は、管理者の権限が要ることがある
                s.port = if n == 0 { 0 } else { n.max(1024) as u16 };
            }
            if back {
                s.port = 0;
            }
        }
        self.later(ui, w, c, r, w.t("映している間に変えた項目は、切断した後に効きます", "Changes made while mirroring apply after disconnecting"));
        r.head(ui, w.t("番号なしでつながる端末", "Remembered devices"));
        if s.trusted.is_empty() {
            r.say(ui, w.t("まだありません。番号を入力した端末がここに並びます", "None yet. Devices appear here after you enter a code"), ui.t.soft);
        }
        let mut gone = None;
        for (i, (_, n)) in s.trusted.iter().enumerate() {
            let hidden = format!("{} {}", w.t("端末", "Device"), i + 1);
            if let Some((q, _)) = r.row(ui, if hide { &hidden } else { n }, "", 92.0, None) {
                if ui.button(("forget", i), q, w.t("解除", "Forget"), Look::Plain) {
                    gone = Some(i);
                }
            }
        }
        if let Some(i) = gone {
            s.trusted.remove(i);
        }
    }

    fn stats(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, r: &mut Rows) {
        let (x, wide) = (r.x, r.w);
        stats_rows(ui, w, s, |words, h| {
            if !r.hit(words) {
                return None;
            }
            let q = Rect::new(x, r.y, wide, h);
            r.y += h + 6.0;
            Some(q)
        });
    }

    fn save(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices, r: &mut Rows) {
        let d = self.first.clone();
        if let Some((q, back)) = r.row(ui, w.t("保存先", "Save to"), &c.folder, 188.0, Some(!s.folder.is_empty())) {
            if ui.button("pick", Rect::new(q.x, q.y, 90.0, 34.0), w.t("変更", "Change"), Look::Plain) {
                self.asks.push(Ask::PickFolder);
            }
            if ui.button("open", Rect::new(q.x + 98.0, q.y, 90.0, 34.0), w.t("開く", "Open"), Look::Plain) {
                self.asks.push(Ask::OpenFolder);
            }
            if back {
                s.folder.clear();
            }
        }
        let list = [
            (w.t("見たまま 1 本", "As shown"), w.t("窓に見えている配置のまま、1 本の MP4 にします", "One MP4 with the layout you see"), ""),
            (w.t("端末ごとに元の画質", "Original"), w.t("再圧縮せず、端末ごとの MP4 にします。始まるまで少し掛かることがあります", "One MP4 per device without re-encoding. May take a moment to start"), ""),
        ];
        if let Some((q, back)) = r.wide(ui, w.t("録画の方法", "Recording"), w.t("見たまま 1 本 端末ごとに元の画質", "as shown original"), deep(ui, r.w, &list), Some(s.record != d.record)) {
            let i = Record::ALL.iter().position(|q| *q == s.record).unwrap();
            if let Some(n) = cards(ui, "record", q, &list, i) {
                s.record = Record::ALL[n];
            }
            if back {
                s.record = d.record;
            }
        }
        if s.record == Record::Raw {
            r.say(ui, w.t("ファイルには、録画を始める少し前の映像が、再生では見えない形で残ることがあります", "The file may keep a little video from before you pressed record, hidden during playback"), ui.t.soft);
        }
        if let Some((q, _)) = r.row(ui, w.t("つながったら自動で録画", "Record when a device connects"), "", 60.0, None) {
            if ui.toggle("auto", q, s.record_auto) {
                s.record_auto = !s.record_auto;
            }
        }
        if let Some((q, back)) = r.row(ui, w.t("直前を残しておく長さ", "Instant replay"), w.t("押す前の映像をさかのぼって保存できます。映している間、GPU で圧縮し続けます", "Save what just happened. The GPU encodes while a device is connected"), 300.0, Some(s.replay != d.replay)) {
            let names: Vec<String> = REPLAY.iter().map(|n| if *n == 0 { w.t("オフ", "Off").into() } else { format!("{n}{}", w.t("秒", " s")) }).collect();
            let names: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
            if let Some(n) = ui.segmented("p-replay", q, &names, REPLAY.iter().position(|n| *n == s.replay).unwrap_or(0)) {
                s.replay = REPLAY[n];
            }
            if back {
                s.replay = d.replay;
            }
        }
        r.head(ui, w.t("静止画", "Screenshots"));
        if let Some((q, back)) = r.row(ui, w.t("写す範囲", "Capture"), if s.shot_each { w.t("端末ごとに、切り抜いた後の大きさで保存します", "One file per device at its cropped size") } else { w.t("窓に見えている配置を 1 枚にします", "One image with the layout you see") }, CTL, Some(s.shot_each)) {
            if let Some(n) = ui.segmented("p-each", q, &[w.t("見えている配置", "As shown"), w.t("映像ごと", "Each device")], s.shot_each as usize) {
                s.shot_each = n == 1;
            }
            if back {
                s.shot_each = false;
            }
        }
        if let Some((q, back)) = r.row(ui, w.t("静止画の形式", "Image format"), if s.shot == ShotFormat::Png { w.t("文字や線がにじみません", "Keeps text and lines sharp") } else { w.t("ファイルが小さくなります", "Smaller files") }, CTL, Some(s.shot != d.shot)) {
            if let Some(n) = ui.segmented("p-format", q, &["PNG", "JPEG"], (s.shot == ShotFormat::Jpeg) as usize) {
                s.shot = ShotFormat::ALL[n];
            }
            if back {
                s.shot = d.shot;
            }
        }
        if let Some((q, _)) = r.row(ui, w.t("静止画をクリップボードにも入れる", "Copy screenshots to the clipboard"), "", 60.0, None) {
            if ui.toggle("p-copy", q, s.shot_copy) {
                s.shot_copy = !s.shot_copy;
            }
        }
    }

    fn share(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, r: &mut Rows) {
        if !r.finding() {
            r.say(ui, w.t("Discord で映像と音を共有する", "Share video and sound on Discord"), ui.t.ink);
            let steps = [
                w.t("ボイスチャンネルで「画面を共有」を押す", "In a voice channel, click Share Your Screen"),
                w.t("「アプリ」から Mizukagami を選ぶ", "Under Applications, choose Mizukagami"),
                w.t("画質を選んで始める", "Pick the quality and go live"),
            ];
            for (i, l) in steps.iter().enumerate() {
                let y = r.y - 6.0 + 30.0 * i as f32;
                ui.p.text(Rect::new(r.x, y, 24.0, 30.0), &(i + 1).to_string(), Font::new(14.0).weight(600).tabular(), ui.t.accent);
                ui.p.text(Rect::new(r.x + 26.0, y, r.w - 26.0, 30.0), l, Font::new(14.0), ui.t.ink);
            }
            r.y += 30.0 * 3.0 + 4.0;
            r.say(ui, w.t("下のバー、操作パネル、番号、通知は、画面全体を共有しても相手に見えません。共有中に窓を最小化すると、相手の画面が止まります", "The bottom bar, panel, codes and notices never appear in shares. Minimizing the window freezes what viewers see"), ui.t.soft);
        }
        if let Some((q, _)) = r.row(ui, w.t("設定の窓も共有に映さない", "Hide this window from shares"), if s.hide_settings { w.t("相手には、この窓の後ろにあるものが見えます", "Viewers see what is behind this window") } else { w.t("受信名と端末の名前は伏せて表示します", "Names are masked while this window is visible") }, 60.0, None) {
            if ui.toggle("p-hide-self", q, s.hide_settings) {
                s.hide_settings = !s.hide_settings;
                self.shown = false;
            }
        }
        if let Some((q, _)) = r.row(ui, w.t("計測を共有にも写す", "Show statistics in shares"), w.t("端末の名前は出しません", "Device names are left out"), 60.0, None) {
            if ui.toggle("safe", q, s.stats_shared) {
                s.stats_shared = !s.stats_shared;
            }
        }
    }

    fn keys(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, r: &mut Rows) {
        let slots: Vec<(Slot, String, Key)> = Action::ALL
            .iter()
            .enumerate()
            .map(|(i, a)| (Slot::Action(i), action_name(*a, w).to_string(), s.keys[i]))
            .chain(s.profiles.iter().map(|p| (Slot::Profile(p.id), format!("{}{}", w.t("プロファイル: ", "Profile: "), p.name), p.key)))
            .collect();
        if let Some(c) = self.catch {
            for k in std::mem::take(&mut ui.input.keys) {
                let put = |s: &mut Settings, at: Slot, k: Key| match at {
                    Slot::Action(i) => s.keys[i] = k,
                    Slot::Profile(id) => s.profiles.iter_mut().filter(|p| p.id == id).for_each(|p| p.key = k),
                };
                match k.code {
                    // 修飾キーだけでは決めない
                    0x10..=0x12 | 0x5b | 0x5c | 0xa0..=0xa5 => continue,
                    VK_ESCAPE if k.mods == 0 => {}
                    0x08 | 0x2e if k.mods == 0 => put(s, c, Key::default()),
                    _ => {
                        let n = Key { code: k.code, mods: k.mods };
                        // 同じキーは 1 つの操作だけに割り当てる。外した相手を知らせる
                        self.took = None;
                        for o in slots.iter().filter(|o| o.2 == n && o.0 != c) {
                            put(s, o.0, Key::default());
                            self.took = Some(o.1.clone());
                        }
                        put(s, c, n);
                    }
                }
                self.catch = None;
                break;
            }
        }
        match &self.took {
            Some(t) => r.say(ui, &format!("{}{t}{}", w.t("同じキーを使っていた「", "“"), w.t("」の割り当てを外しました", "” used the same key and was cleared")), ui.t.accent),
            None => r.say(ui, w.t("押すと変えられます。Delete で割り当てを外し、Esc でやめます", "Click to change. Delete clears, Esc cancels"), ui.t.soft),
        }
        let two = r.w >= 560.0;
        let (gap, cw) = if two { (36.0, (r.w - 36.0) / 2.0) } else { (0.0, r.w) };
        let list: Vec<usize> = (0..slots.len()).filter(|j| r.hit(&format!("{} {}", slots[*j].1, key_name(slots[*j].2, w)))).collect();
        let half = if two { list.len().div_ceil(2) } else { list.len() };
        let top = r.y;
        for (n, j) in list.iter().copied().enumerate() {
            let (slot, name, key) = &slots[j];
            let t = ui.t;
            let (col, line) = (n / half, n % half);
            let c = Rect::new(r.x + (cw + gap) * col as f32, top + 42.0 * line as f32, cw, 42.0);
            if line > 0 {
                ui.p.line((c.x, c.y), (c.right(), c.y), t.line, 1.0);
            }
            let q = Rect::new(c.right() - 104.0, c.y + 6.0, 104.0, 30.0);
            let on = self.catch == Some(*slot);
            let k = key_name(*key, w);
            let label = if on { w.t("キーを押す", "Press a key") } else if k.is_empty() { w.t("なし", "None") } else { &k };
            let id = id(("key", j));
            let (over, down, hit) = ui.press(id, q);
            // キーの頭に見せる。押し込むと、下の縁が沈む
            let h = ui.go(super::kit::id((id, "h")), over as u8 as f32, motion::HOVER);
            let o = ui.go(super::kit::id((id, "o")), on as u8 as f32, motion::TINT);
            let d = if ui.still { 0.0 } else { ui.dip(id, down).clamp(0.0, 1.0) };
            let bare = k.is_empty() && !on;
            if !bare {
                ui.p.fill(Rect::new(q.x, q.y + 2.0, q.w, q.h), ROUND - 1.0, t.press.mix(t.accent, o));
            }
            let face = Rect::new(q.x, q.y + 2.0 * d, q.w, q.h - 0.5);
            ui.p.fill(face, ROUND - 1.0, if bare { t.hover.a(h) } else { t.panel.mix(t.control, h).mix(t.accent, o) });
            if !bare {
                ui.p.stroke(face, ROUND - 1.0, t.line.a(1.0 - o), 1.0);
            }
            ui.p.text(face, label, Font::new(13.0).weight(if bare { 400 } else { 600 }).center(), if bare { t.soft } else { t.ink.mix(t.on_accent, o) });
            ui.focus_ring(id, q, ROUND - 1.0);
            let own = matches!(slot, Slot::Action(i) if *key != Action::ALL[*i].default_key());
            ui.p.text(Rect::new(c.x, c.y, c.w - if own { 142.0 } else { 112.0 }, c.h), name, Font::new(13.5), t.ink);
            if hit {
                self.catch = if on { None } else { Some(*slot) };
                self.took = None;
            }
            if let Slot::Action(i) = slot {
                let d = Action::ALL[*i].default_key();
                if *key != d && ui.icon_sized(("key-back", j), Rect::new(q.x - 36.0, q.y - 1.0, 32.0, 32.0), glyph::RESET, 13.0, RESET.get(), false) {
                    let old = slots.iter().find(|o| o.2 == d && d != Key::default());
                    if let Some(o) = old {
                        match o.0 {
                            Slot::Action(n) => s.keys[n] = Key::default(),
                            Slot::Profile(id) => s.profiles.iter_mut().filter(|p| p.id == id).for_each(|p| p.key = Key::default()),
                        }
                        self.took = Some(o.1.clone());
                    }
                    s.keys[*i] = d;
                }
            }
        }
        r.y = top + 42.0 * half as f32;
    }

    fn general(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices, r: &mut Rows) {
        if let Some((q, _)) = r.row(ui, w.t("言語", "Language"), "", CTL, None) {
            let items = [w.t("Windows に合わせる", "Match Windows").to_string(), "日本語".into(), "English".into()];
            if let Some(n) = ui.choose("lang", q, &items, Lang::ALL.iter().position(|l| *l == s.lang).unwrap()) {
                s.lang = Lang::ALL[n];
            }
        }
        if let Some((q, _)) = r.wide(ui, w.t("テーマ", "Theme"), w.t("明るい 暗い 配色", "light dark"), 104.0, None) {
            let names = [w.t("Windows に合わせる", "Match Windows"), w.t("明るい", "Light"), w.t("暗い", "Dark")];
            if let Some(n) = tiles(ui, "theme", q, &names, Theme::ALL.iter().position(|l| *l == s.theme).unwrap(), |ui, i, c, _| {
                let tw = c.w.min(c.h * 1.8);
                sample::theme(ui, Rect::new(c.x + (c.w - tw) / 2.0, c.y, tw, c.h), Theme::ALL[i]);
            }) {
                s.theme = Theme::ALL[n];
            }
        }
        r.head(ui, w.t("動き", "Motion"));
        if let Some((q, _)) = r.row(ui, w.t("映像をなめらかに移す", "Animate the video"), w.t("入れ替えや並べ替えで、映像が元の場所から移ります。画面共有にも映ります", "Screens glide when you swap or rearrange them. Viewers see it too"), 60.0, None) {
            if ui.toggle("video-motion", q, s.video_motion) {
                s.video_motion = !s.video_motion;
            }
        }
        if let Some((q, _)) = r.row(ui, w.t("動きを減らす", "Reduce motion"), w.t("Windows でアニメーションを切っているときは、いつも減らします", "Always on when Windows animations are off"), 60.0, None) {
            if ui.toggle("still", q, s.reduce_motion) {
                s.reduce_motion = !s.reduce_motion;
            }
        }
        r.head(ui, w.t("起動と終了", "Starting and closing"));
        if let Some((q, _)) = r.row(ui, w.t("Windows と同時に起動", "Start with Windows"), w.t("通知領域で待つ設定なら、窓を出さずに始めます", "Starts hidden if it stays in the notification area"), 60.0, None) {
            if ui.toggle("autostart", q, c.autostart) {
                self.asks.push(Ask::Autostart(!c.autostart));
            }
        }
        if let Some((q, _)) = r.row(ui, w.t("閉じても通知領域で待つ", "Keep running in the notification area"), w.t("端末がつながると、窓が自動で開きます", "The window opens when a device connects"), 60.0, None) {
            if ui.toggle("tray", q, s.tray) {
                s.tray = !s.tray;
            }
        }
        if let Some((q, _)) = r.row(ui, w.t("動作の記録", "Log"), w.t("つながらないときの手がかりです。端末名、IP アドレス、番号は書きません", "Helps when a device won’t connect. No names, addresses or codes"), 120.0, None) {
            if ui.button("log", q, w.t("場所を開く", "Open folder"), Look::Plain) {
                self.asks.push(Ask::Log);
            }
        }
        r.head(ui, w.t("このアプリについて", "About"));
        let v = format!("{} {}", receiver_core::brand::NAME, receiver_core::brand::VERSION);
        if let Some((q, _)) = r.row(ui, &v, w.t("GPL-3.0-or-later。通信は LAN の中だけで、外部には何も送りません", "GPL-3.0-or-later. Works only inside your LAN and sends nothing outside"), 120.0, None) {
            if ui.button("license", q, w.t("ライセンス", "Licenses"), Look::Plain) {
                self.asks.push(Ask::License);
            }
        }
        if let Some((q, _)) = r.row(ui, w.t("ソースコード", "Source code"), receiver_core::brand::SOURCE.trim_start_matches("https://"), 120.0, None) {
            if ui.button("source", q, w.t("開く", "Open"), Look::Plain) {
                self.asks.push(Ask::Source);
            }
        }
    }
}

fn pick(ui: &mut Ui, key: &str, r: Rect, list: &[(String, String)], now: &str) -> Option<String> {
    let names: Vec<String> = list.iter().map(|l| l.1.clone()).collect();
    let i = list.iter().position(|l| l.0 == now).unwrap_or(0);
    ui.choose(key, r, &names, i).map(|n| list[n].0.clone())
}

/// 説明つきの札。選択の印が、選んだ札へ滑る。
fn cards(ui: &mut Ui, key: &str, r: Rect, list: &[(&str, &str, &str)], sel: usize) -> Option<usize> {
    let gap = 8.0;
    let cw = (r.w - gap * (list.len() as f32 - 1.0)) / list.len() as f32;
    let cells: Vec<Rect> = (0..list.len()).map(|i| Rect::new(r.x + (cw + gap) * i as f32, r.y, cw, r.h)).collect();
    let mut new = None;
    for (i, q) in cells.iter().enumerate() {
        if ui.tile((key, i), *q, false, "") {
            new = Some(i);
        }
    }
    ui.marker((key, "mark"), &cells, Some(sel), true);
    for (i, ((title, note, low), q)) in list.iter().zip(&cells).enumerate() {
        let on = ui.go(id((key, i, "on")), (i == sel) as u8 as f32, motion::TINT);
        let c = q.inset(12.0);
        ui.p.text(Rect::new(c.x, c.y - 2.0, c.w, 20.0), title, Font::new(14.0).weight(600), ui.t.ink.mix(ui.t.accent, on));
        ui.p.text(Rect::new(c.x, c.y + 21.0, c.w + 2.0, if low.is_empty() { q.h } else { 18.0 }), note, if low.is_empty() { Font::new(12.0).wrap() } else { Font::new(12.0) }, ui.t.soft.mix(ui.t.ink, on * 0.4));
        if !low.is_empty() {
            ui.p.text(Rect::new(c.x, c.y + 38.0, c.w + 8.0, 18.0), low, Font::new(12.0).weight(500).tabular(), ui.t.soft.mix(ui.t.ink, on * 0.4));
        }
    }
    new.filter(|n| *n != sel)
}

/// `cards` の高さ。いちばん長い説明が収まるだけ取る。
fn deep(ui: &Ui, w: f32, list: &[(&str, &str, &str)]) -> f32 {
    let cw = (w - 8.0 * (list.len() as f32 - 1.0)) / list.len() as f32 - 22.0;
    46.0 + list.iter().map(|l| ui.p.measure(l.1, Font::new(12.0).wrap(), cw).1).fold(0.0, f32::max)
}

/// 絵の下に名前を置く札。`draw` に、絵の場所と、選ばれているかを渡す。
fn tiles(ui: &mut Ui, key: &str, r: Rect, names: &[&str], sel: usize, draw: impl Fn(&Ui, usize, Rect, bool)) -> Option<usize> {
    let gap = 8.0;
    let cw = (r.w - gap * (names.len() as f32 - 1.0)) / names.len() as f32;
    let cells: Vec<Rect> = (0..names.len()).map(|i| Rect::new(r.x + (cw + gap) * i as f32, r.y, cw, r.h)).collect();
    let mut new = None;
    for (i, q) in cells.iter().enumerate() {
        if ui.tile((key, i), *q, false, "") {
            new = Some(i);
        }
    }
    ui.marker((key, "mark"), &cells, Some(sel), true);
    for (i, (n, q)) in names.iter().zip(&cells).enumerate() {
        let on = i == sel;
        draw(ui, i, Rect::new(q.x + 10.0, q.y + 11.0, q.w - 20.0, q.h - 42.0), on);
        ui.p.text(Rect::new(q.x + 2.0, q.bottom() - 26.0, q.w - 4.0, 18.0), n, Font::new(12.0).weight(if on { 600 } else { 500 }).center(), if on { ui.t.accent } else { ui.t.ink });
    }
    new.filter(|n| *n != sel)
}
