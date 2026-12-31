//! 操作パネル。映像を見ながら、いま映しているものを変える。
//! 窓の中にも、切り離した別の窓にも、同じものを描く。

use super::kit::*;
use super::model::*;
use super::paint::*;
use receiver_core::motion;
use super::prefs::key_name;
use receiver_core::layout::{compose, fit, wipe_at, Rect, View, Wipe, MAX_ZOOM, WIPE_MAX, WIPE_MIN};
use receiver_core::profile::Look as Shot;
use receiver_core::settings::*;
use std::collections::HashMap;

pub const WIDTH: f32 = 348.0;
const HEAD: f32 = 108.0;
/// 面が入れ替わるとき、進む向きから寄る長さ。
const STEP: f32 = 26.0;
pub const TABS: [Tab; 6] = [Tab::Video, Tab::Layout, Tab::Profiles, Tab::Sound, Tab::Capture, Tab::Status];

/// 必要になった、映像の小さな絵。(端末、切り抜く前か、幅、高さ)
pub type Want = (usize, bool, u32, u32);

pub struct Deck {
    /// 見ている端末。
    pub who: usize,
    pub find: Option<Edit>,
    query: String,
    pub open: HashMap<&'static str, bool>,
    scroll: HashMap<u32, f32>,
    max: f32,
    name: Option<Edit>,
    rename: Option<u32>,
    hex: Option<Edit>,
    pub frame: super::overlay::Frame,
    pub want: Vec<Want>,
    /// バーの並べ替えで、つかんでいる項目と上端からのずれ。
    grab: Option<(Item, f32)>,
    wipe: bool,
    /// 中身の部品の番号。見出しの部品と分けて、見える所まで送る。
    body: std::ops::Range<usize>,
    /// 縮図の上でつかんだ所。
    hold: (f32, f32),
    /// 見せている面と、進んできた向き。
    turn: (u32, f32),
    /// 開け閉めしている欄。
    fold: Option<Fold>,
    /// 欄の中身の高さ。前に描いたときの値。
    tall: HashMap<&'static str, f32>,
}

/// 欄の重み。
#[derive(Clone, Copy, PartialEq)]
enum Rank {
    /// よく使う。初めから開き、見出しを太くする。
    Main,
    /// たまに使う。細い行に畳み、いまの値を添える。
    Side,
}

struct Fold {
    key: &'static str,
    top: f32,
    a: f32,
    blocked: Option<Rect>,
}

pub fn tab_name(t: Tab, w: Words) -> &'static str {
    match t {
        Tab::Video => w.t("映像", "Video"),
        Tab::Layout => w.t("配置", "Layout"),
        Tab::Profiles => w.t("プロファイル", "Profiles"),
        Tab::Sound => w.t("音", "Sound"),
        Tab::Capture => w.t("撮る", "Capture"),
        Tab::Status => w.t("状態", "Status"),
        Tab::Bar => w.t("下のバー", "Bottom bar"),
    }
}
fn tab_icon(t: Tab) -> u16 {
    match t {
        Tab::Video => glyph::VIDEO,
        Tab::Layout => 0,
        Tab::Profiles => glyph::LIST,
        Tab::Sound => glyph::VOLUME,
        Tab::Capture => glyph::CAMERA,
        Tab::Status => glyph::CHART,
        Tab::Bar => glyph::GRIP,
    }
}

pub fn item_name(i: Item, w: Words) -> &'static str {
    match i {
        Item::Mute => w.t("消音", "Mute"),
        Item::Volume => w.t("音量", "Volume"),
        Item::Arrange => w.t("並べ方", "Layout"),
        Item::Swap => w.t("2台を入れ替える", "Swap screens"),
        Item::Shot => w.t("静止画", "Screenshot"),
        Item::Record => w.t("録画", "Record"),
        Item::Replay => w.t("直前を保存", "Save replay"),
        Item::Crop => w.t("切り抜き", "Crop"),
        Item::Camera => w.t("カメラの操作部を隠す", "Hide camera controls"),
        Item::Rotate => w.t("90° 回す", "Rotate 90°"),
        Item::Profile => w.t("プロファイル", "Profiles"),
        Item::Mini => w.t("小窓", "Mini window"),
        Item::Top => w.t("いつも手前に置く", "Keep on top"),
        Item::Stats => w.t("計測を表示", "Show statistics"),
        Item::Settings => w.t("設定", "Settings"),
        Item::Deck => w.t("操作パネル", "Control panel"),
        Item::Full => w.t("全画面", "Full screen"),
    }
}
pub fn item_icon(i: Item) -> u16 {
    match i {
        Item::Mute | Item::Volume => glyph::VOLUME,
        Item::Arrange => 0,
        Item::Swap => glyph::SWAP,
        Item::Shot => glyph::CAMERA,
        Item::Record => 1,
        Item::Replay => glyph::REPLAY,
        Item::Crop => glyph::CROP,
        Item::Camera => glyph::HIDE,
        Item::Rotate => glyph::ROTATE,
        Item::Profile => glyph::LIST,
        Item::Mini => glyph::MINI,
        Item::Top => glyph::PIN,
        Item::Stats => glyph::CHART,
        Item::Settings => glyph::SETTINGS,
        Item::Deck => glyph::PANEL,
        Item::Full => glyph::FULL,
    }
}

/// 録画の赤。
pub const REC: Color = rgb(0xF0565B);

/// 録画の印。`k` が 1 に近づくほど、始める点から止める四角へ変わる。
pub fn rec_mark(ui: &Ui, x: f32, y: f32, k: f32, paused: bool) {
    let k = k.clamp(0.0, 1.0);
    ui.p.ring(x, y, 7.5 + 2.0 * k, ui.t.ink.a(1.0 - k), PEN);
    let h = 4.2 + 0.8 * k;
    ui.p.fill(Rect::new(x - h, y - h, h * 2.0, h * 2.0), 4.2 - 1.7 * k, REC.a(if paused { 0.5 } else { 1.0 }));
}

/// 操作の印。文字の書体にないものは、その場で描く。
pub fn draw_item(ui: &Ui, i: Item, r: Rect, c: Color) {
    match i {
        Item::Arrange => arrange_icon(&ui.p, ArrangeKey::Wipe, Rect::new(r.x + r.w / 2.0 - 10.0, r.y + r.h / 2.0 - 7.0, 20.0, 14.0), c),
        Item::Record => {
            let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            ui.p.ring(x, y, 7.5, c, PEN);
            ui.p.circle(x, y, 4.2, REC);
        }
        _ => ui.p.icon(r, item_icon(i), 16.0, c),
    }
}

pub fn arrange_icon(p: &Painter, a: ArrangeKey, s: Rect, c: Color) {
    match a {
        ArrangeKey::Single => p.stroke(s, 3.0, c, 1.4),
        ArrangeKey::Wipe => {
            p.stroke(s, 3.0, c, 1.4);
            p.fill(Rect::new(s.x + s.w * 0.55, s.y + s.h * 0.5, s.w * 0.3, s.h * 0.3), 1.0, c);
        }
        ArrangeKey::Side => {
            let w = (s.w - 1.6) / 2.0;
            p.stroke(Rect::new(s.x, s.y, w, s.h), 2.5, c, 1.4);
            p.stroke(Rect::new(s.right() - w, s.y, w, s.h), 2.5, c, 1.4);
        }
        ArrangeKey::Stack => {
            let h = s.h / 2.0;
            p.stroke(Rect::new(s.x + 2.0, s.y - 1.5, s.w - 4.0, h + 1.0), 2.5, c, 1.4);
            p.stroke(Rect::new(s.x + 2.0, s.bottom() - h + 0.5, s.w - 4.0, h + 1.0), 2.5, c, 1.4);
        }
    }
}

pub fn arrange_name(a: ArrangeKey, w: Words) -> &'static str {
    match a {
        ArrangeKey::Single => w.t("1台だけ", "One screen"),
        ArrangeKey::Wipe => w.t("小さく重ねる", "Picture in picture"),
        ArrangeKey::Side => w.t("左右に並べる", "Side by side"),
        ArrangeKey::Stack => w.t("上下に並べる", "Stacked"),
    }
}
pub fn shape_name(s: Shape, w: Words) -> &'static str {
    match s {
        Shape::Fit => w.t("映像に合わせる", "Fit video"),
        Shape::Wide => "16:9",
        Shape::Tall => "9:16",
        Shape::Classic => "4:3",
        Shape::Square => "1:1",
        Shape::Free => w.t("自由", "Free"),
    }
}

pub fn clock(s: u32) -> String {
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
pub fn size_text(b: u64) -> String {
    if b >= 1 << 30 {
        format!("{:.2} GB", b as f64 / (1u64 << 30) as f64)
    } else {
        format!("{:.1} MB", b as f64 / (1u64 << 20) as f64)
    }
}

/// 上から順に置いていく。探しているときは、名前の合うものだけを置く。
struct List {
    x: f32,
    y: f32,
    w: f32,
    find: String,
    hits: usize,
    /// 探しているときの見出し。最初に見つかった項目の上に置く。
    under: Option<String>,
    caps: Vec<(f32, String)>,
    /// すぐ上が、畳める細い行か。
    side: bool,
}

impl List {
    fn finding(&self) -> bool {
        !self.find.is_empty()
    }
    fn block(&mut self, words: &str, h: f32) -> Option<Rect> {
        if self.finding() && !words.to_lowercase().contains(&self.find) {
            return None;
        }
        self.hits += 1;
        if self.finding() {
            if let Some(s) = self.under.take() {
                self.y += if self.caps.is_empty() { 0.0 } else { 10.0 };
                self.caps.push((self.y, s));
                self.y += 28.0;
            }
        }
        let r = Rect::new(self.x, self.y, self.w, h);
        self.y += h;
        Some(r)
    }
    fn row(&mut self, words: &str) -> Option<Rect> {
        self.block(words, 36.0)
    }
    fn gap(&mut self, h: f32) {
        if !self.finding() {
            self.y += h;
        }
    }
    /// 探していないときだけ出す、補足の文。
    fn note(&mut self, ui: &Ui, s: &str) {
        if self.finding() {
            return;
        }
        let f = Font::new(12.0).wrap();
        let h = ui.p.measure(s, f, self.w).1;
        ui.p.text(Rect::new(self.x, self.y + 2.0, self.w, h), s, f, ui.t.soft);
        self.y += h + 8.0;
    }
}

/// 左右の反転。真ん中の線を挟んで、三角を向かい合わせる。
fn flip_icon(p: &Painter, r: Rect, c: Color) {
    let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    p.path(&[(x - 2.5, y - 6.0), (x - 2.5, y + 6.0), (x - 9.0, y + 6.0)], true, None, Some((c, 1.2)));
    p.path(&[(x + 2.5, y - 6.0), (x + 2.5, y + 6.0), (x + 9.0, y + 6.0)], true, Some(c), None);
}

fn split(r: Rect, n: usize, gap: f32) -> impl Fn(usize) -> Rect {
    let w = (r.w - gap * (n as f32 - 1.0)) / n as f32;
    move |i| Rect::new(r.x + (w + gap) * i as f32, r.y, w, r.h)
}

impl Deck {
    pub fn new() -> Deck {
        Deck { who: 0, find: None, query: String::new(), open: HashMap::new(), scroll: HashMap::new(), max: 0.0, name: None, rename: None, hex: None, frame: Default::default(), want: vec![], grab: None, wipe: false, body: 0..0, hold: (0.0, 0.0), turn: (0, 0.0), fold: None, tall: HashMap::new() }
    }

    /// 音の目盛りなど、動き続けるものを見せているか。
    pub fn lively(&self, s: &Settings) -> bool {
        matches!(s.tab, Tab::Sound | Tab::Video | Tab::Status) || !self.query.is_empty()
    }
    /// 指に付いて動いている最中か。
    pub fn dragging(&self) -> bool {
        self.frame.dragging() || self.wipe
    }
    pub fn rename(&mut self, id: u32) {
        self.rename = Some(id);
        self.name = None;
    }
    /// 切り抜きの欄を開いて見せる。
    pub fn crop(&mut self, who: usize) {
        self.who = who;
        self.open.insert("crop", true);
        self.query.clear();
        self.find = None;
        self.scroll.insert(Tab::Video as u32, 0.0);
    }

    pub fn draw(&mut self, ui: &mut Ui, m: &Model, s: &mut Settings, r: Rect, cmds: &mut Vec<Cmd>) {
        let (w, t) = (m.w, ui.t);
        self.want.clear();
        if m.feeds[self.who].is_none() {
            self.who = m.feeds.iter().position(|f| f.is_some()).unwrap_or(0);
        }
        ui.p.fill(r, 0.0, Color(t.panel.0, t.panel.1, t.panel.2, 1.0));
        let inner = (r.w - 32.0).min(560.0);
        let x = r.x + ((r.w - inner) / 2.0).round();
        let top = r.y + HEAD;
        let area = Rect::new(r.x, top, r.w, r.h - HEAD);

        // 中身。見出しの下に送った部品は、押せないようにする
        let key = if self.query.is_empty() { s.tab as u32 } else { 99 };
        let mut scroll = self.scroll.get(&key).copied().unwrap_or(0.0);
        if ui.ring && !self.dragging() {
            if let Some((_, f)) = ui.focus_at().filter(|f| self.body.contains(&f.0)) {
                if f.bottom() > r.bottom() - 12.0 && f.h < area.h {
                    scroll += f.bottom() - r.bottom() + 12.0;
                } else if f.y < top + 8.0 {
                    scroll += f.y - top - 8.0;
                }
            }
        }
        // 送れる長さがあるときは、選んだつまみだけをホイールで動かす
        ui.wheel = self.max <= 0.0;
        let wheel = ui.input.wheel;
        ui.blocked = Some(Rect::new(r.x, r.y, r.w, HEAD));
        let first = ui.placed();
        ui.p.push_clip(area);
        scroll = scroll.clamp(0.0, self.max);
        let off = ui.go(id(("deck-scroll", key)), scroll, motion::SCROLL);
        let mut l = List { x, y: top + 4.0 - (off * ui.p.scale).round() / ui.p.scale, w: inner, find: self.query.to_lowercase(), hits: 0, under: None, caps: vec![], side: false };
        let from = l.y;
        // 選んだ面が右にあれば右から、左にあれば左から寄る
        if self.turn.0 != key {
            let at = |k: u32| TABS.iter().position(|t| *t as u32 == k).unwrap_or(TABS.len());
            self.turn = (key, if at(key) > at(self.turn.0) { STEP } else { -STEP });
            ui.preset(id("deck-turn"), 0.0);
            // 0 から始めると、入れ替わる 1 枚だけ何もない面が光って見える
            ui.preset(id("deck-veil"), 0.4);
        }
        let veil = ui.go(id("deck-veil"), 1.0, motion::ENTER);
        let near = ui.go(id("deck-turn"), 1.0, motion::TURN);
        ui.p.push_shift((1.0 - near) * self.turn.1, 0.0);
        ui.p.push_fade(veil);
        if l.finding() {
            for t in TABS {
                l.under = Some(tab_name(t, w).into());
                self.tab(t, ui, m, s, &mut l, cmds);
            }
            for (y, s) in &l.caps {
                ui.p.text(Rect::new(x, *y, inner, 28.0), s, Font::new(12.0).weight(600), t.soft);
            }
            if l.hits == 0 {
                ui.p.text(Rect::new(x, l.y + 8.0, inner, 28.0), w.t("見つかりません", "Nothing found"), Font::new(13.0), t.soft);
                l.y += 40.0;
            }
        } else {
            self.tab(s.tab, ui, m, s, &mut l, cmds);
        }
        self.body = first..ui.placed();
        let height = l.y - from + 24.0;
        ui.p.pop_fade(veil);
        ui.p.pop_pose();
        ui.p.pop_clip();
        ui.blocked = None;
        ui.wheel = true;
        if ui.over(&area) && ui.input.wheel == wheel && wheel != 0.0 {
            scroll -= wheel * 56.0;
            ui.input.wheel = 0.0;
            ui.busy = true;
        }
        self.max = (height - area.h).max(0.0);
        self.scroll.insert(key, scroll.clamp(0.0, self.max));
        if self.max > 0.0 {
            let track = area.h - 12.0;
            let th = (track * area.h / height).max(24.0);
            ui.p.fill(Rect::new(r.right() - 6.0, area.y + 6.0 + (track - th) * (off / self.max).clamp(0.0, 1.0), 3.0, th), 1.5, t.press);
        }
        self.head(ui, m, s, r, x, inner, cmds);
        ui.p.line((r.x, top - 0.5), (r.right(), top - 0.5), t.line, 1.0);
        if s.dock == Dock::Right {
            ui.p.line((r.x + 0.5, r.y), (r.x + 0.5, r.bottom()), t.line, 1.0);
        } else if s.dock == Dock::Left {
            ui.p.line((r.right() - 0.5, r.y), (r.right() - 0.5, r.bottom()), t.line, 1.0);
        }
    }

    /// 上の段に探す欄とパネルの操作、下の段に面の名前を並べる。
    fn head(&mut self, ui: &mut Ui, m: &Model, s: &mut Settings, r: Rect, x: f32, inner: f32, cmds: &mut Vec<Cmd>) {
        let (w, t) = (m.w, ui.t);
        let end = x + inner + 6.0;
        let q = Rect::new(x, r.y + 10.0, inner - 72.0, 32.0);
        let fk = id("deck-find");
        let mut e = self.find.take().unwrap_or_default();
        if ui.focus == fk && ui.key(VK_ESCAPE) {
            e = Edit::default();
            ui.focus = 0;
        }
        ui.field("deck-find", q, &mut e);
        self.query = e.string().trim().to_string();
        if e.string().is_empty() && ui.focus != fk {
            ui.p.icon(Rect::new(q.x + 10.0, q.y, 16.0, q.h), glyph::SEARCH, 12.0, t.soft);
            ui.p.text(Rect::new(q.x + 34.0, q.y, q.w - 38.0, q.h), w.t("項目を探す", "Find a control"), Font::new(12.5), t.soft);
        }
        self.find = Some(e);
        let mut list: Vec<(String, u8)> = vec![];
        for (d, n, i) in [(Dock::Right, w.t("右に置く", "Dock right"), 0), (Dock::Left, w.t("左に置く", "Dock left"), 1), (Dock::Float, w.t("切り離して別の窓にする", "Open in its own window"), 2)] {
            if s.dock != d {
                list.push((n.into(), i));
            }
        }
        list.push((w.t("この面を初期値に戻す", "Reset this page").into(), 3));
        list.push((w.t("下のバーのボタンを選ぶ", "Choose bottom bar buttons").into(), 4));
        list.push((w.t("設定を開く", "Open settings").into(), 5));
        let names: Vec<String> = list.iter().map(|l| l.0.clone()).collect();
        if let Some(i) = ui.menu("deck-more", Rect::new(end - 72.0, r.y + 8.0, 36.0, 36.0), glyph::MORE, w.t("パネルの置き場所など", "Panel options"), &names) {
            match list[i].1 {
                0 => s.dock = Dock::Right,
                1 => s.dock = Dock::Left,
                2 => s.dock = Dock::Float,
                3 => self.reset(m, s, cmds),
                4 => {
                    s.tab = Tab::Bar;
                    self.query.clear();
                    self.find = None;
                }
                _ => cmds.push(Cmd::Do(Action::Settings)),
            }
        }
        if ui.icon_sized("deck-close", Rect::new(end - 36.0, r.y + 8.0, 36.0, 36.0), glyph::CLOSE, 11.0, &(w.t("閉じる", "Close").to_string() + &hint(m, Action::Deck)), false) {
            cmds.push(Cmd::Deck(false));
        }
        // 幅は名前の長さに合わせる
        let f = Font::new(11.0).weight(500).center();
        let wide = TABS.map(|t| ui.p.measure(tab_name(t, w), f.weight(600), 200.0).0);
        let pad = (inner + 12.0 - wide.iter().sum::<f32>()) / TABS.len() as f32;
        let mut at = x - 6.0;
        let cells = wide.map(|n| {
            let q = Rect::new(at, r.y + 50.0, n + pad, 50.0);
            at += n + pad;
            q.inset(1.0)
        });
        let now = TABS.iter().position(|t| *t == s.tab).filter(|_| self.query.is_empty());
        ui.marker("deck-tab-mark", &cells, now, false);
        for (i, tab) in TABS.iter().enumerate() {
            let q = cells[i];
            let k = id(("deck-tab", i));
            let (over, down, hit) = ui.press(k, q);
            if hit {
                s.tab = *tab;
                self.query.clear();
                self.find = None;
            }
            let h = ui.go(id((k, "h")), (over && now != Some(i)) as u8 as f32, motion::HOVER);
            ui.p.fill(q, ROUND, t.hover.a(0.7 * h));
            let on = ui.go(id((k, "o")), (now == Some(i)) as u8 as f32, motion::TINT);
            let c = t.soft.mix(t.ink, h).mix(t.accent, on);
            let sq = ui.squeeze(k, q, down);
            let i = Rect::new(q.x, q.y + 6.0, q.w, 20.0);
            if *tab == Tab::Layout {
                arrange_icon(&ui.p, ArrangeKey::Wipe, Rect::new(i.x + i.w / 2.0 - 10.0, i.y + 3.0, 20.0, 14.0), c);
            } else {
                ui.p.icon(i, tab_icon(*tab), 17.0, c);
            }
            ui.p.text(Rect::new(q.x - 4.0, q.y + 28.0, q.w + 8.0, 16.0), tab_name(*tab, w), if on > 0.5 { f.weight(600) } else { f }, c);
            ui.release(sq);
            ui.focus_ring(k, q.inset(2.0), ROUND - 2.0);
        }
    }

    /// 開け閉めできる見出し。`now` は、畳んだ行に添えるいまの値。(中身を描くか, 初期値に戻すを押したか)
    /// 中身を描いたら `shut` で閉じる。
    #[allow(clippy::too_many_arguments)]
    fn section(&mut self, ui: &mut Ui, l: &mut List, w: Words, key: &'static str, title: &str, now: &str, changed: bool, rank: Rank) -> (bool, bool) {
        if l.finding() {
            return (true, false);
        }
        let t = ui.t;
        let open = self.open.get(key).or(self.open.get("*")).copied().unwrap_or(rank == Rank::Main);
        let side = rank == Rank::Side;
        if side {
            l.y += if l.side { 0.0 } else { 14.0 };
            ui.p.line((l.x, l.y + 0.5), (l.x + l.w, l.y + 0.5), t.line, 1.0);
            l.y += 1.0;
        } else {
            l.y += 12.0;
        }
        l.side = side;
        let r = Rect::new(l.x, l.y, l.w, if side { 40.0 } else { 36.0 });
        let k = id(("section", key));
        let bar = Rect::new(r.x - 8.0, r.y + 2.0, r.w + 16.0, r.h - 4.0);
        let back_at = Rect::new(r.right() - 48.0, r.y + (r.h - 30.0) / 2.0, 30.0, 30.0);
        // 戻すボタンを出しているときは、そこを見出しの押せる範囲から外す
        let (mut over, down, mut hit) = ui.press(k, bar);
        if changed && ui.over(&back_at) {
            (over, hit) = (false, false);
        }
        let h = ui.go(id((k, "h")), over as u8 as f32 + (over && down) as u8 as f32 * 0.5, motion::HOVER);
        ui.p.fill(bar, ROUND, t.hover.a(0.6 * h));
        let a = ui.go(id((k, "a")), open as u8 as f32, motion::TURN);
        let (cx, cy) = (r.right() - 7.0, r.y + r.h / 2.0);
        let (sn, cs) = (a * std::f32::consts::FRAC_PI_2).sin_cos();
        let turn = |x: f32, y: f32| (cx + x * cs - y * sn, cy + x * sn + y * cs);
        ui.p.path(&[turn(-2.0, -4.0), turn(2.0, 0.0), turn(-2.0, 4.0)], false, None, Some((t.soft.mix(t.ink, h), 1.6)));
        let f = if side { Font::new(13.0).weight(500) } else { Font::new(14.0).weight(600) };
        ui.p.text(Rect::new(r.x, r.y, r.w - 60.0, r.h), title, f, t.ink);
        if side && !now.is_empty() && a < 1.0 {
            let tw = ui.p.measure(title, f, r.w).0 + 16.0;
            let right = if changed { 52.0 } else { 22.0 };
            ui.p.text(Rect::new(r.x + tw, r.y, r.w - tw - right, r.h), now, Font::new(12.5).right().tabular(), if changed { t.accent } else { t.soft }.a(1.0 - a));
        }
        ui.focus_ring(k, bar, ROUND);
        let mut back = false;
        if changed {
            back = ui.icon_sized((k, "reset"), back_at, glyph::RESET, 13.0, w.t("初期値に戻す", "Reset"), false);
        }
        if hit {
            self.open.insert(key, !open);
        }
        l.y += r.h;
        let show = open || a > 0.0;
        if show {
            self.fold = Some(Fold { key, top: l.y, a, blocked: ui.blocked });
            if a < 1.0 {
                let tall = self.tall.get(key).copied().unwrap_or(200.0);
                ui.p.push_clip(Rect::new(l.x - 16.0, l.y, l.w + 32.0, (tall * a).max(0.0)));
                // 動いている間は、下の行に重なっている部品を押させない
                ui.blocked = Some(Rect::new(-1e5, -1e5, 2e5, 2e5));
            }
        }
        (show, back)
    }

    /// `section` で始めた中身の終わり。
    fn shut(&mut self, ui: &mut Ui, l: &mut List) {
        let Some(f) = self.fold.take() else { return };
        l.y += 4.0;
        let tall = l.y - f.top;
        self.tall.insert(f.key, tall);
        if f.a < 1.0 {
            ui.p.pop_clip();
            ui.blocked = f.blocked;
            l.y = f.top + tall * f.a;
        }
    }

    fn tab(&mut self, t: Tab, ui: &mut Ui, m: &Model, s: &mut Settings, l: &mut List, cmds: &mut Vec<Cmd>) {
        match t {
            Tab::Video => self.video(ui, m, s, l, cmds),
            Tab::Layout => self.layout(ui, m, s, l, cmds),
            Tab::Profiles => self.profiles(ui, m, s, l, cmds),
            Tab::Sound => self.sound(ui, m, s, l, cmds),
            Tab::Capture => self.capture(ui, m, s, l, cmds),
            Tab::Status => self.status(ui, m, s, l),
            Tab::Bar => self.bar(ui, m, s, l),
        }
    }

    fn reset(&mut self, m: &Model, s: &mut Settings, cmds: &mut Vec<Cmd>) {
        let d = Settings::from_store(&Store::parse(""));
        match s.tab {
            Tab::Video => {
                if let Some(f) = &m.feeds[self.who] {
                    cmds.push(Cmd::View(self.who, View::default(), true));
                    cmds.push(Cmd::ViewDone);
                    let e = s.device_mut(&f.dev);
                    let n = Device::default();
                    (e.tone, e.balance, e.lag_ms, e.delay_ms, e.volume, e.muted) = (n.tone, n.balance, n.lag_ms, n.delay_ms, n.volume, None);
                    s.styles[self.who] = Style::default();
                }
            }
            Tab::Layout => {
                (s.arrange, s.wipe, s.shape, s.back, s.back_color, s.frameless) = (d.arrange, d.wipe, d.shape, d.back, d.back_color, d.frameless);
            }
            Tab::Sound => {
                (s.master, s.output, s.buffer) = (d.master, d.output, d.buffer);
                for f in m.feeds.iter().flatten() {
                    let e = s.device_mut(&f.dev);
                    (e.balance, e.lag_ms, e.delay_ms, e.volume, e.muted) = (0.0, 0, 0, 1.0, None);
                }
                cmds.push(Cmd::Solo(None));
            }
            Tab::Capture => (s.record, s.shot, s.shot_copy, s.shot_each, s.replay) = (d.record, d.shot, d.shot_copy, d.shot_each, d.replay),
            Tab::Status => (s.stats, s.stats_items, s.stats_corner, s.stats_scale) = (d.stats, d.stats_items, d.stats_corner, d.stats_scale),
            Tab::Bar => s.bar = BAR.to_vec(),
            Tab::Profiles => cmds.push(Cmd::Pro(Pro::Reset)),
        }
    }

    // ---- 映像 ----

    fn empty(ui: &Ui, m: &Model, l: &mut List) {
        if l.finding() {
            return;
        }
        l.y += 12.0;
        l.note(ui, m.w.t("端末がつながると、ここで調整できます", "Connect a device to adjust it here"));
    }

    /// つながっている端末を、いまの映像で並べる。
    fn tiles(&mut self, ui: &mut Ui, m: &Model, l: &mut List) {
        if l.finding() {
            return;
        }
        let two = m.two();
        let cell = split(Rect::new(l.x, l.y + 4.0, l.w, if two { 108.0 } else { 128.0 }), if two { 2 } else { 1 }, 8.0);
        let mut n = 0;
        for i in 0..2 {
            let Some(f) = &m.feeds[i] else { continue };
            let q = cell(n);
            n += 1;
            let on = self.who == i && two;
            if ui.tile(("deck-who", i), q, on, "") {
                self.who = i;
            }
            let (w, h) = f.view.size(f.size.0.max(1) as f32, f.size.1.max(1) as f32);
            let p = fit(Rect::new(q.x + 6.0, q.y + 6.0, q.w - 12.0, q.h - 34.0), w, h);
            self.want.push((i, false, (p.w * ui.p.scale).round() as u32, (p.h * ui.p.scale).round() as u32));
            match &f.pic {
                Some(t) => ui.p.picture(t, p, 4.0),
                None => ui.p.fill(p, 4.0, ui.t.press),
            }
            if two && i == 1 && m.unseen().is_some() {
                ui.p.fill(p, 4.0, Color(0.0, 0.0, 0.0, 0.6));
                ui.p.icon(p, glyph::HIDE, 18.0, rgb(0xFFFFFF));
            }
            let y = q.bottom() - 26.0;
            ui.p.text(Rect::new(q.x + 10.0, y, q.w - 20.0 - if two { 28.0 } else { 0.0 }, 22.0), &f.name, Font::new(12.5).weight(600), if on { ui.t.accent } else { ui.t.ink });
            if two {
                ui.p.text(Rect::new(q.right() - 40.0, y, 30.0, 22.0), if i == 0 { m.w.t("主", "Main") } else { m.w.t("副", "Sub") }, Font::new(11.5).right(), ui.t.soft);
            }
        }
        l.y += if two { 120.0 } else { 140.0 };
    }

    fn video(&mut self, ui: &mut Ui, m: &Model, s: &mut Settings, l: &mut List, cmds: &mut Vec<Cmd>) {
        let w = m.w;
        let i = self.who;
        let Some(f) = m.feeds[i].clone() else { return Self::empty(ui, m, l) };
        l.under = Some(format!("{}  {}", tab_name(Tab::Video, w), f.name));
        self.tiles(ui, m, l);
        let v = f.view;
        let mut nv = v;
        let mut first = false;
        let hidden = m.unseen().is_some();
        // すぐ使う操作
        let quick = [
            ("main", if i == 0 { w.t("副画面にする", "Make this the small one") } else { w.t("主画面にする", "Make main") }, glyph::SWAP, false, m.two()),
            ("hide", if hidden { w.t("副画面を出す", "Show the small screen") } else { w.t("副画面を隠す", "Hide the small screen") }, if hidden { glyph::SHOW } else { glyph::HIDE }, hidden, m.two() && matches!(m.arrange, ArrangeKey::Wipe | ArrangeKey::Single) && (hidden || m.arrange == ArrangeKey::Wipe)),
            ("turn", w.t("90° 回す", "Rotate 90°"), glyph::ROTATE, false, true),
            ("flip", w.t("左右反転", "Flip"), glyph::FLIP, v.mirror, true),
            ("cam", w.t("カメラの操作部を隠す", "Hide camera controls"), glyph::CAMERA, f.camera, true),
        ];
        if l.finding() {
            for (k, n, g, on, live) in quick.iter().filter(|q| q.4) {
                let Some(r) = l.block(n, 42.0) else { continue };
                let _ = live;
                if ui.icon_label(("quick", k), Rect::new(r.x, r.y + 3.0, r.w, 36.0), *g, n, if *on { Look::Primary } else { Look::Plain }) {
                    self.quick(k, i, v, &mut nv, &mut first, cmds);
                }
            }
        } else {
            // 1 枚の板に並べて、映像への操作のまとまりだと分かるようにする
            let n = quick.iter().filter(|q| q.4).count();
            let board = Rect::new(l.x, l.y, l.w, 56.0);
            ui.p.fill(board, ROUND + 3.0, ui.t.control.a(0.7));
            let cell = split(board.inset(3.0), n, 2.0);
            for (j, (k, n, g, on, _)) in quick.iter().filter(|q| q.4).enumerate() {
                let r = cell(j);
                let id = id(("quick", k));
                let (over, down, hit) = ui.press(id, r);
                if hit {
                    self.quick(k, i, v, &mut nv, &mut first, cmds);
                }
                let o = ui.go(super::kit::id((id, "o")), *on as u8 as f32, motion::TINT);
                let h = ui.go(super::kit::id((id, "h")), over as u8 as f32, motion::HOVER);
                ui.p.fill(r, ROUND, ui.t.hover.a(h * (1.0 - o)).mix(ui.t.tint, o));
                if o > 0.0 {
                    ui.p.stroke(r.inset(0.75), ROUND, ui.t.accent.a(o), 1.5);
                }
                let c = ui.t.ink.mix(ui.t.accent, o);
                let sq = ui.squeeze(id, r, down);
                let q = Rect::new(r.x, r.y + 6.0, r.w, 22.0);
                if *k == "flip" {
                    flip_icon(&ui.p, q, c);
                } else {
                    ui.p.icon(q, *g, 16.0, c);
                }
                let short = match *k {
                    "main" => w.t("入れ替え", "Swap"),
                    "hide" if hidden => w.t("出す", "Show"),
                    "hide" => w.t("隠す", "Hide"),
                    "turn" => w.t("回転", "Rotate"),
                    "flip" => w.t("反転", "Flip"),
                    _ => w.t("カメラ", "Camera"),
                };
                ui.p.text(Rect::new(r.x - 2.0, r.y + 30.0, r.w + 4.0, 16.0), short, Font::new(11.0).weight(500).center(), c);
                ui.release(sq);
                ui.focus_ring(id, r, ROUND);
                ui.tip(id, r, n, false);
            }
            l.y += 62.0;
        }

        let whole = v.crop == [0.0; 4] && v.zoom == 1.0;
        let (open, back) = self.section(ui, l, w, "crop", w.t("切り抜き", "Crop"), "", v.crop != [0.0; 4], Rank::Main);
        if back {
            (nv.crop, first) = ([0.0; 4], true);
        }
        if open {
            if let Some(r) = (f.size.0 > 0).then(|| l.block(w.t("切り抜き トリミング", "crop trim"), (l.w * 0.72).min(270.0))).flatten() {
                let (fw, fh) = View { turns: v.turns, ..View::default() }.size(f.size.0 as f32, f.size.1 as f32);
                ui.p.fill(r, 8.0, ui.t.control);
                let pic = fit(r.inset(14.0), fw, fh);
                self.want.push((i, true, (pic.w * ui.p.scale).round() as u32, (pic.h * ui.p.scale).round() as u32));
                match &f.thumb {
                    Some(t) => ui.p.picture(t, pic, 0.0),
                    None => ui.p.fill(pic, 0.0, ui.t.press),
                }
                let mut done = false;
                (nv.crop, first) = self.frame.edit(ui, nv.crop, pic, first, &mut done);
                if done {
                    cmds.push(Cmd::ViewDone);
                }
                let (sw, sh) = nv.size(f.size.0 as f32, f.size.1 as f32);
                let y = l.y + 4.0;
                ui.p.text(Rect::new(l.x, y, l.w, 32.0), &format!("{sw:.0} × {sh:.0}"), Font::new(12.5).weight(500).tabular(), ui.t.soft);
                let bw = (l.w - 92.0).min(200.0);
                let b = split(Rect::new(l.x + l.w - bw, y, bw, 32.0), 2, 6.0);
                if ui.icon_label("undo", b(0), glyph::UNDO, w.t("戻す", "Undo"), if m.undo { Look::Plain } else { Look::Off }) && m.undo {
                    cmds.push(Cmd::Undo(i));
                }
                if ui.button("whole", b(1), w.t("全体", "Show all"), if whole { Look::Off } else { Look::Plain }) && !whole {
                    (nv, first) = (View { crop: [0.0; 4], zoom: 1.0, center: (0.5, 0.5), ..nv }, true);
                }
                l.y += 38.0;
            }
            self.shut(ui, l);
        }
        if ui.input.keys.iter().any(|k| *k == Press { code: b'Z' as u16, mods: 1 }) && m.undo {
            cmds.push(Cmd::Undo(i));
        }

        let d = s.device_mut(&f.dev);
        let (open, back) = self.section(ui, l, w, "tone", w.t("色", "Color"), "", d.tone != [0.0; 5], Rank::Main);
        if back {
            d.tone = [0.0; 5];
        }
        if open {
            let names = [w.t("明るさ", "Brightness"), w.t("コントラスト", "Contrast"), w.t("彩度", "Saturation"), w.t("色温度", "Warmth"), w.t("鮮鋭さ", "Sharpness")];
            for (j, n) in names.iter().enumerate() {
                if let Some(r) = l.row(n) {
                    if let Some(x) = ui.dial(("tone", j), r, n, d.tone[j], Range::percent(if j == 4 { 0.0 } else { -1.0 }, 1.0, 0.0)) {
                        d.tone[j] = x;
                    }
                }
            }
            self.shut(ui, l);
        }

        let (open, back) = self.section(ui, l, w, "zoom", w.t("拡大と位置", "Zoom and position"), &format!("{:.0}%", v.zoom * 100.0), v.zoom != 1.0, Rank::Side);
        if back {
            (nv.zoom, nv.center, first) = (1.0, (0.5, 0.5), true);
        }
        if open {
            if let Some(r) = l.row(w.t("拡大", "Zoom")) {
                if let Some(x) = ui.dial("zoom", r, w.t("拡大", "Zoom"), nv.zoom, Range { lo: 1.0, hi: MAX_ZOOM, def: 1.0, step: 0.01, unit: "%", scale: 100.0 }) {
                    nv.zoom = x;
                }
            }
            if nv.zoom > 1.0 {
                if let Some(r) = l.row(w.t("左右の位置", "Horizontal")) {
                    if let Some(x) = ui.dial("zoom-x", r, w.t("左右の位置", "Horizontal"), nv.center.0, Range::percent(0.0, 1.0, 0.5)) {
                        nv.center.0 = x;
                    }
                }
                if let Some(r) = l.row(w.t("上下の位置", "Vertical")) {
                    if let Some(x) = ui.dial("zoom-y", r, w.t("上下の位置", "Vertical"), nv.center.1, Range::percent(0.0, 1.0, 0.5)) {
                        nv.center.1 = x;
                    }
                }
            } else {
                l.note(ui, w.t("拡大すると、見せる位置を選べます", "Zoom in to choose the position"));
            }
            self.shut(ui, l);
        }

        let st = &mut s.styles[i];
        let (open, back) = self.section(ui, l, w, "style", if m.two() { if i == 0 { w.t("縁取り(主画面)", "Frame (main)") } else { w.t("縁取り(副画面)", "Frame (small)") } } else { w.t("縁取り", "Frame") }, if *st == Style::default() { w.t("なし", "None") } else { w.t("あり", "On") }, *st != Style::default(), Rank::Side);
        if back {
            *st = Style::default();
        }
        if open {
            let g = |def: f32| Range::percent(0.0, 1.0, def);
            if let Some(r) = l.row(w.t("角の丸み", "Corners")) {
                let auto = if i == 1 && m.arrange == ArrangeKey::Wipe { 0.09 } else { 0.0 };
                if let Some(x) = ui.dial("round", r, w.t("角の丸み", "Corners"), st.round.unwrap_or(auto), g(auto)) {
                    st.round = (x != auto).then_some(x);
                }
            }
            if let Some(r) = l.row(w.t("枠の太さ", "Border")) {
                if let Some(x) = ui.dial("edge", r, w.t("枠の太さ", "Border"), st.edge, g(0.0)) {
                    st.edge = x;
                }
            }
            if st.edge > 0.0 {
                if let Some(r) = l.row(w.t("枠の色", "Border color")) {
                    ui.p.text(Rect::new(r.x, r.y, 90.0, r.h), w.t("枠の色", "Border color"), Font::new(13.0), ui.t.ink);
                    if let Some(c) = swatches(ui, "edge-color", Rect::new(r.x + r.w * 0.31, r.y, r.w * 0.69, r.h), &[0xffffff, 0x111111, 0x78d0c2, 0xffc857, 0xf0565b, 0x5b8cff], st.color) {
                        st.color = c;
                    }
                }
            }
            if let Some(r) = l.row(w.t("影", "Shadow")) {
                if let Some(x) = ui.dial("shadow", r, w.t("影", "Shadow"), st.shadow, g(0.0)) {
                    st.shadow = x;
                }
            }
            if let Some(r) = l.row(w.t("不透明度", "Opacity")) {
                if let Some(x) = ui.dial("alpha", r, w.t("不透明度", "Opacity"), st.alpha, Range::percent(0.1, 1.0, 1.0)) {
                    st.alpha = x;
                }
            }
            self.shut(ui, l);
        }

        // 音は「音」の面と同じものを置く。探しているときは、2 度出さない
        if !l.finding() {
            let now = if f.muted { w.t("消音", "Muted").to_string() } else { format!("{:.0}%", s.device(&f.dev).volume * 100.0) };
            let (open, _) = self.section(ui, l, w, "sound", w.t("この端末の音", "Sound from this device"), &now, false, Rank::Side);
            if open {
                self.voice(ui, m, s, l, i, cmds);
                self.fine(ui, m, s, l, i);
                self.shut(ui, l);
            }
        }
        l.gap(16.0);
        if let Some(r) = l.block(w.t("切断", "Disconnect"), 36.0) {
            if ui.icon_label("deck-off", r, glyph::PLUG, w.t("この端末を切断", "Disconnect this device"), Look::Danger) {
                cmds.push(Cmd::Disconnect(i));
            }
        }
        if nv != v {
            cmds.push(Cmd::View(i, nv.sane(), first || !self.frame.dragging() && ui.active == 0));
            if !self.frame.dragging() && ui.active == 0 {
                cmds.push(Cmd::ViewDone);
            }
        }
    }

    fn quick(&mut self, k: &str, i: usize, v: View, nv: &mut View, first: &mut bool, cmds: &mut Vec<Cmd>) {
        match k {
            "main" => {
                cmds.push(Cmd::Do(Action::Swap));
                self.who = 1 - i;
            }
            "hide" => cmds.push(Cmd::Do(Action::HideWipe)),
            "turn" => (*nv, *first) = (v.turned(), true),
            "flip" => (*nv, *first) = (v.flipped(), true),
            _ => cmds.push(Cmd::Camera(i)),
        }
    }

    // ---- 音 ----

    /// 音量のつまみと、鳴っている大きさ。
    fn voice(&mut self, ui: &mut Ui, m: &Model, s: &mut Settings, l: &mut List, i: usize, cmds: &mut Vec<Cmd>) {
        let w = m.w;
        let Some(f) = &m.feeds[i] else { return };
        let Some(r) = l.block(&format!("{} {}", w.t("音量 消音 片方だけ聞く", "volume mute solo"), f.name), 52.0) else { return };
        let off = f.muted || m.solo.is_some_and(|s| s != i);
        let (g, tip) = if f.muted { (glyph::MUTE, w.t("音を出す", "Unmute")) } else { (glyph::VOLUME, w.t("消音", "Mute")) };
        if ui.icon_button(("v-mute", i), Rect::new(r.x - 8.0, r.y, 34.0, 34.0), g, tip, false) {
            cmds.push(Cmd::Mute(i));
        }
        let two = m.two();
        let right = if two { 34.0 } else { 0.0 };
        if two && ui.icon_button(("v-solo", i), Rect::new(r.right() - 28.0, r.y, 34.0, 34.0), glyph::HEAD, w.t("この音だけを聞く", "Listen to only this one"), m.solo == Some(i)) {
            cmds.push(Cmd::Solo(if m.solo == Some(i) { None } else { Some(i) }));
        }
        let q = Rect::new(r.x + 26.0, r.y, r.w - 26.0 - right - 50.0, 34.0);
        let v = if f.muted { 0.0 } else { s.device(&f.dev).volume };
        if let Some(x) = ui.track(id(("v-vol", i)), q, v, Range::percent(0.0, 1.0, 1.0)) {
            cmds.push(Cmd::Volume(i, x));
        }
        ui.p.text(Rect::new(q.right() - 4.0, r.y, 50.0, 34.0), &format!("{:.0}%", v * 100.0), Font::new(12.5).weight(500).right().tabular(), ui.t.soft);
        for c in 0..2 {
            meter(ui, ("v-m", i, c), Rect::new(q.x + 8.0, r.y + 35.0 + 6.0 * c as f32, q.w - 16.0, 4.0), if off { 0.0 } else { f.level[c] });
        }
    }

    fn fine(&mut self, ui: &mut Ui, m: &Model, s: &mut Settings, l: &mut List, i: usize) {
        let w = m.w;
        let Some(f) = &m.feeds[i] else { return };
        let d = s.device_mut(&f.dev);
        if let Some(r) = l.row(w.t("左右のバランス", "Balance")) {
            if let Some(x) = ui.dial(("balance", i), r, w.t("左右", "Balance"), d.balance, Range::percent(-1.0, 1.0, 0.0)) {
                d.balance = x;
            }
        }
        if let Some(r) = l.row(w.t("映像と音のずれ", "Audio offset")) {
            if let Some(x) = ui.dial(("lag", i), r, w.t("音のずれ", "Audio offset"), d.lag_ms as f32, Range::new(-(MAX_LAG as f32), MAX_LAG as f32, 0.0, 5.0, "ms")) {
                d.lag_ms = x as i32;
            }
        }
        if let Some(r) = l.row(w.t("遅延", "Delay")) {
            if let Some(x) = ui.dial(("delay", i), r, w.t("遅延", "Delay"), d.delay_ms as f32, Range::new(0.0, MAX_DELAY as f32, 0.0, 10.0, "ms")) {
                d.delay_ms = x as u32;
            }
        }
    }

    fn sound(&mut self, ui: &mut Ui, m: &Model, s: &mut Settings, l: &mut List, cmds: &mut Vec<Cmd>) {
        let w = m.w;
        for i in 0..2 {
            let Some(f) = &m.feeds[i] else { continue };
            l.under = Some(format!("{}  {}", tab_name(Tab::Sound, w), f.name));
            if !l.finding() {
                ui.p.text(Rect::new(l.x, l.y + 4.0, l.w - 80.0, 26.0), &f.name, Font::new(14.0).weight(600), ui.t.ink);
                let t = if f.quiet { w.t("音が届いていません", "No sound arriving").to_string() } else if f.audio_ms > 0 { format!("{} ms", f.audio_ms) } else { String::new() };
                ui.p.text(Rect::new(l.x + 100.0, l.y + 4.0, l.w - 100.0, 26.0), &t, Font::new(12.0).right().tabular(), if f.quiet { ui.t.danger } else { ui.t.soft });
                l.y += 32.0;
            }
            self.voice(ui, m, s, l, i, cmds);
            let key = ["fine0", "fine1"][i];
            let d = s.device(&f.dev);
            let (open, back) = self.section(ui, l, w, key, w.t("バランスとずれ", "Balance and timing"), if d.balance != 0.0 || d.lag_ms != 0 || d.delay_ms != 0 { w.t("変更あり", "Changed") } else { w.t("標準", "Default") }, d.balance != 0.0 || d.lag_ms != 0 || d.delay_ms != 0, Rank::Side);
            if back {
                let d = s.device_mut(&f.dev);
                (d.balance, d.lag_ms, d.delay_ms) = (0.0, 0, 0);
            }
            if open {
                self.fine(ui, m, s, l, i);
                l.note(ui, w.t("音のずれは、右へ動かすと音が遅れ、左へ動かすと映像が遅れます。遅延は、映像と音の両方を遅らせます", "Audio offset: right delays the sound, left delays the picture. Delay holds back both"));
                self.shut(ui, l);
            }
            l.side = false;
            l.gap(14.0);
        }
        l.under = Some(tab_name(Tab::Sound, w).into());
        if m.feeds.iter().all(|f| f.is_none()) {
            Self::empty(ui, m, l);
        }
        if !l.finding() {
            ui.p.line((l.x, l.y + 4.0), (l.x + l.w, l.y + 4.0), ui.t.line, 1.0);
            l.y += 12.0;
        }
        if let Some(r) = l.row(w.t("全体の音量", "Master volume")) {
            if let Some(x) = ui.dial("master", r, w.t("全体", "Master"), s.master, Range::percent(0.0, 1.0, 1.0)) {
                s.master = x;
            }
        }
        if let Some(r) = l.block(w.t("音の出力先", "Output device"), 42.0) {
            ui.p.text(Rect::new(r.x, r.y, r.w * 0.31, 38.0), w.t("出力先", "Output"), Font::new(13.0), ui.t.ink);
            let names: Vec<String> = m.outputs.iter().map(|o| o.1.clone()).collect();
            let n = m.outputs.iter().position(|o| o.0 == s.output).unwrap_or(0);
            if let Some(n) = ui.choose("deck-output", Rect::new(r.x + r.w * 0.31, r.y + 2.0, r.w * 0.69, 34.0), &names, n) {
                s.output = m.outputs[n].0.clone();
            }
        }
        if let Some(r) = l.block(w.t("音の溜め方 遅れ 途切れ", "buffer latency"), 42.0) {
            ui.p.text(Rect::new(r.x, r.y, r.w * 0.31, 38.0), w.t("溜め方", "Buffer"), Font::new(13.0), ui.t.ink);
            let i = Buffer::ALL.iter().position(|b| *b == s.buffer).unwrap();
            if let Some(n) = ui.segmented("deck-buffer", Rect::new(r.x + r.w * 0.31, r.y + 2.0, r.w * 0.69, 34.0), &[w.t("低遅延", "Low"), w.t("標準", "Normal"), w.t("安定", "Safe")], i) {
                s.buffer = Buffer::ALL[n];
            }
            l.note(ui, match s.buffer {
                Buffer::Low => w.t("音の遅れを最小にします。通信が揺れると途切れることがあります", "The least delay. May break up when the network jitters"),
                Buffer::Normal => w.t("通信の揺れに合わせて、遅れを自動で縮めます", "Shrinks the delay to match the network"),
                Buffer::Safe => w.t("多めに溜めて、途切れにくくします", "Holds more to avoid gaps"),
            });
        }
    }

    // ---- 配置 ----

    fn layout(&mut self, ui: &mut Ui, m: &Model, s: &mut Settings, l: &mut List, cmds: &mut Vec<Cmd>) {
        let w = m.w;
        let size = |i: usize| m.feeds[i].as_ref().filter(|f| f.size.0 > 0).map(|f| f.view.size(f.size.0 as f32, f.size.1 as f32));
        let (a, b) = (size(0).unwrap_or((16.0, 9.0)), size(1).unwrap_or((9.0, 16.0)));
        // 並べ方を、実際の形で見せる
        if let Some(r) = l.block(&format!("{} {}", w.t("並べ方", "layout"), ArrangeKey::ALL.iter().map(|a| arrange_name(*a, w)).collect::<Vec<_>>().join(" ")), 92.0) {
            let cell = split(Rect::new(r.x, r.y + 4.0, r.w, 84.0), 4, 6.0);
            let cells: [Rect; 4] = std::array::from_fn(&cell);
            for (i, k) in ArrangeKey::ALL.iter().enumerate() {
                if ui.tile(("deck-arr", i), cells[i], false, arrange_name(*k, w)) {
                    cmds.push(Cmd::Arrange(*k));
                }
            }
            ui.marker("deck-arr-mark", &cells, ArrangeKey::ALL.iter().position(|k| *k == s.arrange), true);
            for (k, q) in ArrangeKey::ALL.iter().zip(cells) {
                let on = s.arrange == *k;
                mini(ui, Rect::new(q.x + 8.0, q.y + 9.0, q.w - 16.0, 46.0), *k, Some(a), Some(b), &s.wipe, on, if *k == ArrangeKey::Stack { Some(1.0) } else { None });
                let n = match k {
                    ArrangeKey::Single => w.t("1台", "One"),
                    ArrangeKey::Wipe => w.t("重ねる", "Overlay"),
                    ArrangeKey::Side => w.t("左右", "Side"),
                    ArrangeKey::Stack => w.t("上下", "Stack"),
                };
                ui.p.text(Rect::new(q.x, q.y + 60.0, q.w, 18.0), n, Font::new(11.5).weight(if on { 600 } else { 500 }).center(), if on { ui.t.accent } else { ui.t.ink });
            }
        }
        if s.arrange == ArrangeKey::Wipe {
            let (open, back) = self.section(ui, l, w, "wipe", w.t("重ねる位置と大きさ", "Small screen position"), "", s.wipe != Wipe { hidden: s.wipe.hidden, ..Wipe::default() }, Rank::Main);
            if back {
                s.wipe = Wipe::default();
            }
            if open {
                if let Some(r) = l.block(w.t("ワイプ 位置 大きさ 重ねる", "small screen position size pip"), 0.0) {
                    let ratio = m.feeds[0].as_ref().and(m.feeds[1].as_ref()).map_or(16.0 / 9.0, |_| m.view.0 / m.view.1.max(1.0));
                    let h = (r.w / ratio).clamp(110.0, 210.0);
                    let c = fit(Rect::new(r.x, r.y, r.w, h), ratio, 1.0);
                    self.map(ui, c, s, a, b);
                    l.y += h + 8.0;
                    // 見本
                    let cell = split(Rect::new(r.x, l.y, r.w, 44.0), 6, 6.0);
                    let set = [(1.0, 1.0, 0.24), (0.0, 1.0, 0.24), (1.0, 0.0, 0.24), (1.0, 1.0, 0.42), (0.0, 0.5, 0.42), (0.5, 1.0, 0.34)];
                    let set = set.map(|(x, y, size)| Wipe { x, y, size, hidden: false });
                    let cells: [Rect; 6] = std::array::from_fn(&cell);
                    for (i, p) in set.iter().enumerate() {
                        if ui.tile(("deck-preset", i), cells[i], false, "") {
                            s.wipe = Wipe { hidden: s.wipe.hidden, ..*p };
                            cmds.push(Cmd::ShowSub);
                        }
                    }
                    let now = set.iter().position(|p| Wipe { hidden: false, ..s.wipe } == *p);
                    ui.marker("deck-preset-mark", &cells, now, true);
                    for (i, p) in set.iter().enumerate() {
                        let (q, on) = (cells[i], now == Some(i));
                        mini(ui, q.inset(7.0), ArrangeKey::Wipe, Some(a), Some(b), p, on, None);
                    }
                    l.y += 52.0;
                }
                if let Some(r) = l.row(w.t("大きさ", "Size")) {
                    if let Some(x) = ui.dial("wipe-size", r, w.t("大きさ", "Size"), s.wipe.size, Range::percent(WIPE_MIN, WIPE_MAX, 0.32)) {
                        s.wipe.size = x;
                    }
                }
                if let Some(r) = l.row(w.t("横の位置", "Horizontal")) {
                    if let Some(x) = ui.dial("wipe-x", r, w.t("横の位置", "Horizontal"), s.wipe.x, Range::percent(0.0, 1.0, 1.0)) {
                        s.wipe.x = x;
                    }
                }
                if let Some(r) = l.row(w.t("縦の位置", "Vertical")) {
                    if let Some(x) = ui.dial("wipe-y", r, w.t("縦の位置", "Vertical"), s.wipe.y, Range::percent(0.0, 1.0, 1.0)) {
                        s.wipe.y = x;
                    }
                }
                self.shut(ui, l);
            }
        }

        let (open, _) = self.section(ui, l, w, "shape", w.t("窓の形", "Window shape"), "", false, Rank::Main);
        if open {
            if let Some(r) = l.block(w.t("窓の形 比率 縦横比", "window shape aspect ratio"), 64.0) {
                let cell = split(Rect::new(r.x, r.y, r.w, 56.0), 6, 6.0);
                let cells: [Rect; 6] = std::array::from_fn(&cell);
                for (i, k) in Shape::ALL.iter().enumerate() {
                    if ui.tile(("deck-shape", i), cells[i], false, shape_name(*k, w)) {
                        s.shape = *k;
                    }
                }
                ui.marker("deck-shape-mark", &cells, Shape::ALL.iter().position(|k| *k == s.shape), true);
                for (k, q) in Shape::ALL.iter().zip(cells) {
                    let on = s.shape == *k;
                    shape_icon(ui, *k, a, Rect::new(q.x + 8.0, q.y + 7.0, q.w - 16.0, 22.0), if on { ui.t.accent } else { ui.t.ink });
                    let n = match k {
                        Shape::Fit => w.t("映像", "Video"),
                        _ => shape_name(*k, w),
                    };
                    ui.p.text(Rect::new(q.x, q.y + 32.0, q.w, 18.0), n, Font::new(11.0).weight(500).center(), if on { ui.t.accent } else { ui.t.soft });
                }
            }
            self.shut(ui, l);
        }

        let (open, _) = self.section(ui, l, w, "window", w.t("窓", "Window"), "", false, Rank::Main);
        if open {
            let list = [
                ("frameless", w.t("枠なし", "Frameless"), m.frameless, glyph::FRAME, Action::Frameless),
                ("topmost", w.t("いつも手前", "Keep on top"), m.topmost, glyph::PIN, Action::Topmost),
                ("mini", w.t("小窓", "Mini window"), m.mini, glyph::MINI, Action::Mini),
                ("full", w.t("全画面", "Full screen"), m.full, glyph::FULL, Action::Fullscreen),
            ];
            let words = list.map(|l| l.1).join(" ");
            if let Some(r) = l.block(&format!("{words} {}", w.t("いつも手前に置く", "window")), 86.0) {
                for (i, (k, n, on, g, a)) in list.into_iter().enumerate() {
                    let q = split(Rect::new(r.x, r.y + 43.0 * (i / 2) as f32, r.w, 37.0), 2, 6.0)(i % 2);
                    if check(ui, ("deck-win", k), q, g, n, on) {
                        cmds.push(Cmd::Do(a));
                    }
                }
            }
            self.shut(ui, l);
        }
        let (open, back) = self.section(ui, l, w, "back", w.t("余白", "Empty area"), match s.back { Back::Color => w.t("色", "Color"), Back::Blur => w.t("ぼかし", "Blur"), Back::Image => w.t("画像", "Image") }, s.back != Back::Color || s.back_color != 0, Rank::Side);
        if back {
            (s.back, s.back_color) = (Back::Color, 0);
        }
        if open {
            if let Some(r) = l.block(w.t("余白 背景 ぼかし 画像 色", "background empty area blur image color"), 40.0) {
                let i = Back::ALL.iter().position(|b| *b == s.back).unwrap();
                if let Some(n) = ui.segmented("deck-back", Rect::new(r.x, r.y, r.w, 34.0), &[w.t("色", "Color"), w.t("ぼかし", "Blur"), w.t("画像", "Image")], i) {
                    s.back = Back::ALL[n];
                    if s.back == Back::Image && s.back_image.is_empty() {
                        cmds.push(Cmd::PickImage);
                    }
                }
                match s.back {
                    Back::Color => {
                        let q = Rect::new(r.x, l.y + 2.0, r.w - 92.0, 36.0);
                        if let Some(c) = swatches(ui, "back-color", q, &[0x000000, 0x1c2322, 0xffffff, 0x00b140, 0x0047bb, 0xff00ff], s.back_color) {
                            s.back_color = c;
                        }
                        let now = format!("{:06X}", s.back_color);
                        if let Some(t) = ui.entry("back-hex", Rect::new(r.right() - 84.0, l.y + 4.0, 84.0, 30.0), &mut self.hex, &now) {
                            if let Some(c) = color(&t) {
                                s.back_color = c;
                            }
                        }
                        l.y += 44.0;
                        if s.back_color == 0x00b140 {
                            l.note(ui, w.t("配信ソフトのクロマキーで、余白を抜けます", "Key this out in streaming software"));
                        }
                    }
                    Back::Image => {
                        let n = std::path::Path::new(&s.back_image).file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                        if ui.button("deck-image", Rect::new(r.right() - 96.0, l.y + 2.0, 96.0, 34.0), w.t("選ぶ", "Choose"), Look::Plain) {
                            cmds.push(Cmd::PickImage);
                        }
                        ui.p.text(Rect::new(r.x, l.y + 2.0, r.w - 108.0, 34.0), if n.is_empty() { w.t("画像を選んでください", "Choose an image") } else { &n }, Font::new(13.0), ui.t.soft);
                        l.y += 44.0;
                    }
                    Back::Blur => {}
                }
            }
            self.shut(ui, l);
        }
    }

    /// 重ねた映像を、縮図の上で動かす。
    fn map(&mut self, ui: &mut Ui, c: Rect, s: &mut Settings, a: (f32, f32), b: (f32, f32)) {
        ui.p.fill(c, 6.0, ui.t.press);
        let (x, y) = compose(c.w, c.h, receiver_core::layout::Arrange::Wipe, Some(a), Some(b), &Wipe { hidden: false, ..s.wipe });
        let (big, mut small) = (x.unwrap(), y.unwrap());
        ui.p.fill(Rect::new(c.x + big.x, c.y + big.y, big.w, big.h), 4.0, ui.t.soft.a(0.35));
        let k = id("deck-map");
        ui.stop(k, c);
        let (ax, ay) = (ui.input.at.0 - c.x, ui.input.at.1 - c.y);
        let over = ui.over(&c);
        // 9 つの目印
        for gy in 0..3 {
            for gx in 0..3 {
                let (px, py) = (gx as f32 / 2.0, gy as f32 / 2.0);
                let t = receiver_core::layout::wipe_rect(c.w, c.h, b.0, b.1, &Wipe { x: px, y: py, size: 0.12, hidden: false });
                let (dx, dy) = (t.x + t.w / 2.0, t.y + t.h / 2.0);
                let q = Rect::new(c.x + dx - 11.0, c.y + dy - 11.0, 22.0, 22.0);
                let on = (s.wipe.x - px).abs() < 0.01 && (s.wipe.y - py).abs() < 0.01;
                let (o, _, hit) = ui.press(id(("map", gx, gy)), q);
                if hit && !self.wipe {
                    (s.wipe.x, s.wipe.y) = (px, py);
                }
                ui.p.circle(c.x + dx, c.y + dy, if o { 4.5 } else { 3.0 }, if on { ui.t.accent } else { ui.t.ink.a(0.55) });
                ui.focus_ring(id(("map", gx, gy)), q.inset(4.0), 7.0);
            }
        }
        if over && ui.input.pressed && small.contains(ax, ay) {
            self.wipe = true;
            ui.active = k;
            self.grab = None;
            self.hold = (ax - small.x, ay - small.y);
        }
        if self.wipe {
            ui.cursor = Cursor::Move;
            let w = wipe_at(c.w, c.h, small.w, small.h, &s.wipe, ax - self.hold.0, ay - self.hold.1);
            s.wipe = w;
            if !ui.input.down {
                self.wipe = false;
                s.wipe = s.wipe.snapped();
            }
            small = compose(c.w, c.h, receiver_core::layout::Arrange::Wipe, Some(a), Some(b), &Wipe { hidden: false, ..s.wipe }).1.unwrap();
        } else if over && small.contains(ax, ay) {
            ui.cursor = Cursor::Move;
        }
        let q = Rect::new(c.x + small.x, c.y + small.y, small.w, small.h);
        ui.p.fill(q, 3.0, ui.t.accent.a(0.75));
        ui.p.stroke(q, 3.0, ui.t.panel, 1.5);
        // 矢印で少しずつ動かせる
        if ui.focus == k {
            for (code, dx, dy) in [(VK_LEFT, -0.02, 0.0), (VK_RIGHT, 0.02, 0.0), (VK_UP, 0.0, -0.02), (VK_DOWN, 0.0, 0.02)] {
                if ui.key(code) {
                    s.wipe.x = (s.wipe.x + dx).clamp(0.0, 1.0);
                    s.wipe.y = (s.wipe.y + dy).clamp(0.0, 1.0);
                }
            }
        }
        ui.focus_ring(k, c, 6.0);
    }

    // ---- プロファイル ----

    fn profiles(&mut self, ui: &mut Ui, m: &Model, s: &mut Settings, l: &mut List, cmds: &mut Vec<Cmd>) {
        let w = m.w;
        let now = s.profile(s.profile).map(|p| (p.id, p.name.clone()));
        if !l.finding() {
            let r = Rect::new(l.x, l.y + 4.0, l.w, 36.0);
            match &now {
                Some((id, _)) if m.changed => {
                    let b = split(r, 3, 6.0);
                    if ui.icon_label("pro-over", b(0), 0, w.t("上書き", "Update"), Look::Primary) {
                        cmds.push(Cmd::Pro(Pro::Over(*id)));
                    }
                    if ui.button("pro-revert", b(1), w.t("変更を捨てる", "Revert"), Look::Plain) {
                        cmds.push(Cmd::Pro(Pro::Use(*id)));
                    }
                    if ui.button("pro-new", b(2), w.t("別名で保存", "Save as new"), Look::Plain) {
                        cmds.push(Cmd::Pro(Pro::New));
                    }
                }
                _ => {
                    if ui.icon_label("pro-new", r, glyph::ADD, w.t("いまの状態を保存", "Save the current state"), if now.is_some() { Look::Plain } else { Look::Primary }) {
                        cmds.push(Cmd::Pro(Pro::New));
                    }
                }
            }
            l.y += 48.0;
            if s.profiles.is_empty() {
                l.note(ui, w.t("並べ方、切り抜き、色、音量をまとめて覚え、次から 1 回で戻せます", "Remembers layout, crop, color and volume so you can bring them back in one click"));
            }
        }
        let list: Vec<_> = s.profiles.iter().map(|p| (p.id, p.name.clone(), p.key, p.look.clone())).collect();
        let head = l.y;
        if !l.finding() {
            // 選択の印は、札の並びの上を滑る
            let cells: Vec<Rect> = (0..list.len()).map(|i| Rect::new(l.x, head + 68.0 * i as f32, l.w, 62.0)).collect();
            for q in &cells {
                ui.p.fill(*q, ROUND, ui.t.control.a(0.55));
            }
            ui.marker("pro-mark", &cells, list.iter().position(|p| p.0 == s.profile), true);
        }
        for (n, (pid, name, key, look)) in list.iter().enumerate() {
            let devs = |i: usize| look.roles[i].as_ref().map(|r| s.devices.get(&r.id).map(|d| d.name.clone()).filter(|n| !n.is_empty()).unwrap_or(r.device.name.clone()));
            let sub: Vec<String> = [devs(0), devs(1)].into_iter().flatten().collect();
            let Some(r) = l.block(&format!("{} {name}", w.t("プロファイル", "profile")), 68.0) else { continue };
            let k = id(("pro", *pid));
            let y = if l.finding() { r.y } else { head + 68.0 * ui.go(id((k, "y")), n as f32, motion::SHUFFLE) };
            let q = Rect::new(r.x, y, r.w, 62.0);
            let on = s.profile == *pid;
            if self.rename == Some(*pid) {
                ui.p.fill(q, 8.0, ui.t.control);
                if self.name.is_none() {
                    ui.focus = id(("pro-name", *pid));
                    self.name = Some(Edit::all(name));
                }
                if let Some(t) = ui.entry(("pro-name", *pid), Rect::new(q.x + 92.0, q.y + 14.0, q.w - 104.0, 34.0), &mut self.name, name) {
                    cmds.push(Cmd::Pro(Pro::Rename(*pid, t)));
                }
                if self.name.is_none() {
                    self.rename = None;
                }
            } else {
                let body = Rect::new(q.x, q.y, q.w - 40.0, q.h);
                let (over, down, hit) = ui.press(k, body);
                let o = ui.go(id((k, "o")), on as u8 as f32, motion::TINT);
                let h = ui.go(id((k, "h")), over as u8 as f32 + down as u8 as f32 * 0.5, motion::HOVER);
                if l.finding() {
                    ui.p.fill(q, ROUND, ui.t.control.a(0.55).mix(ui.t.tint, o));
                }
                ui.p.fill(q, ROUND, ui.t.hover.a(h * (1.0 - o)));
                ui.p.text(Rect::new(q.x + 92.0, q.y + 9.0, q.w - 140.0, 24.0), name, Font::new(13.5).weight(600), ui.t.ink);
                let note = if on && m.changed { w.t("変更あり", "Changed").to_string() } else { sub.join(" + ") };
                let mut x = q.x + 92.0;
                if on && m.changed {
                    ui.p.circle(x + 4.0, q.y + 42.0, 3.5, ui.t.accent);
                    x += 14.0;
                }
                ui.p.text(Rect::new(x, q.y + 31.0, q.right() - 48.0 - x, 22.0), &note, Font::new(12.0), if on && m.changed { ui.t.accent } else { ui.t.soft });
                if *key != Key::default() {
                    ui.p.text(Rect::new(q.right() - 130.0, q.y + 31.0, 86.0, 22.0), &key_name(*key, w), Font::new(11.5).right(), ui.t.soft);
                }
                ui.focus_ring(k, body, 8.0);
                if hit && !(on && !m.changed) {
                    cmds.push(Cmd::Pro(Pro::Use(*pid)));
                }
                let mut items = vec![(w.t("名前を変える", "Rename"), 0), (w.t("いまの状態で上書き", "Update with current state"), 1), (w.t("複製", "Duplicate"), 2)];
                if n > 0 {
                    items.push((w.t("上へ", "Move up"), 3));
                }
                if n + 1 < list.len() {
                    items.push((w.t("下へ", "Move down"), 4));
                }
                items.push((w.t("削除", "Delete"), 5));
                let names: Vec<String> = items.iter().map(|i| i.0.to_string()).collect();
                if let Some(i) = ui.menu(("pro-menu", *pid), Rect::new(q.right() - 38.0, q.y + 14.0, 34.0, 34.0), glyph::MORE, "", &names) {
                    match items[i].1 {
                        0 => self.rename(*pid),
                        1 => cmds.push(Cmd::Pro(Pro::Over(*pid))),
                        2 => cmds.push(Cmd::Pro(Pro::Copy(*pid))),
                        3 => cmds.push(Cmd::Pro(Pro::Move(*pid, -1))),
                        4 => cmds.push(Cmd::Pro(Pro::Move(*pid, 1))),
                        _ => cmds.push(Cmd::Pro(Pro::Delete(*pid))),
                    }
                }
            }
            // その場面の縮図
            let (rw, rh) = look.size.map_or((16.0, 9.0), |s| (s[0] as f32, s[1] as f32));
            let c = fit(Rect::new(q.x + 8.0, q.y + 8.0, 74.0, 46.0), rw, rh);
            scene(ui, c, look);
        }
        l.gap(8.0);
        if let Some(r) = l.row(w.t("端末に合わせて自動で選ぶ", "Pick automatically by device")) {
            if switch(ui, "pro-auto", r, w.t("端末に合わせて自動で選ぶ", "Pick automatically by device"), s.profile_auto) {
                s.profile_auto = !s.profile_auto;
            }
        }
        if let Some(r) = l.block(w.t("初めの状態に戻す", "Restore the initial state"), 44.0) {
            let n = w.t("初めの状態に戻す", "Restore the initial state");
            let nw = ui.p.measure(n, Font::new(13.5).weight(500), 300.0).0 + 48.0;
            if ui.icon_label("pro-reset", Rect::new(r.x - 12.0, r.y + 6.0, nw, 32.0), glyph::RESET, n, Look::Quiet) {
                cmds.push(Cmd::Pro(Pro::Reset));
            }
        }
    }

    // ---- 撮る ----

    fn capture(&mut self, ui: &mut Ui, m: &Model, s: &mut Settings, l: &mut List, cmds: &mut Vec<Cmd>) {
        let w = m.w;
        let live = m.phase == Phase::Live;
        // 録画がいちばん大きい。静止画は、その隣ですぐ押せるようにする
        if let Some(r) = l.block(w.t("録画 開始 停止 一時停止 静止画 スクリーンショット", "record start stop pause screenshot"), 100.0) {
            let side = 96.0;
            let q = Rect::new(r.x, r.y + 4.0, r.w - side - 8.0, 88.0);
            let p = Rect::new(q.right() + 8.0, q.y, side, q.h);
            let on = ui.go(id("deck-rec-on"), m.rec.is_some() as u8 as f32, motion::SELECT);
            let ink = ui.t.ink.a(if live { 1.0 } else { 0.45 });
            ui.p.fill(q, ROUND + 2.0, ui.t.control);
            match m.rec {
                None => {
                    let k = id("deck-rec");
                    let (over, down, hit) = ui.press(k, q);
                    let h = ui.go(id((k, "h")), (over && live) as u8 as f32, motion::HOVER);
                    ui.p.fill(q, ROUND + 2.0, ui.t.hover.a(h));
                    let sq = ui.squeeze(k, q, down && live);
                    ui.p.text(Rect::new(q.x + 66.0, q.y + 22.0, q.w - 72.0, 24.0), w.t("録画を始める", "Record"), Font::new(15.0).weight(600), ink);
                    ui.p.text(Rect::new(q.x + 66.0, q.y + 45.0, q.w - 72.0, 20.0), &match m.key(Action::Record) { "" => w.t("押すと始まります", "Click to start").to_string(), k => format!("{}{k}{}", w.t("", "Press "), w.t(" キーでも始まります", "")) }, Font::new(12.0), ui.t.soft);
                    ui.release(sq);
                    ui.focus_ring(k, q, ROUND + 2.0);
                    if hit && live {
                        cmds.push(Cmd::Do(Action::Record));
                    }
                }
                Some(c) => {
                    ui.p.text(Rect::new(q.x + 66.0, q.y + 12.0, q.w - 70.0, 30.0), &if c.waiting { w.t("準備中", "Ready…").into() } else { clock(c.secs) }, Font::new(21.0).weight(600).tabular(), ui.t.ink.a(if c.paused { 0.6 } else { 1.0 }));
                    let n = if c.waiting { w.t("端末を回すと早く始まる", "Turn the device").to_string() } else if c.paused { w.t("一時停止中", "Paused").into() } else { size_text(c.bytes) };
                    ui.p.text(Rect::new(q.x + 66.0, q.y + 40.0, q.w - 70.0, 16.0), &n, Font::new(12.0).tabular(), ui.t.soft);
                    if ui.icon_sized("rec-stop", Rect::new(q.x + 6.0, q.y + 16.0, 56.0, 56.0), 0, 16.0, w.t("止めて保存", "Stop and save"), false) {
                        cmds.push(Cmd::Do(Action::Record));
                    }
                    let n = if c.paused { w.t("続ける", "Resume") } else { w.t("一時停止", "Pause") };
                    let nw = ui.p.measure(n, Font::new(13.5).weight(500), 200.0).0 + 44.0;
                    if !c.raw && ui.icon_label("rec-pause", Rect::new(q.x + 56.0, q.y + 57.0, nw, 27.0), if c.paused { glyph::PLAY } else { glyph::PAUSE }, n, Look::Quiet) {
                        cmds.push(Cmd::Do(Action::Pause));
                    }
                }
            }
            // 始める点が、止める四角へ変わる
            let (cx, cy) = (q.x + 34.0, q.y + q.h / 2.0);
            ui.p.ring(cx, cy, 18.0, ink.mix(REC, on), 2.0);
            let e = 12.0 - 4.5 * on;
            ui.p.fill(Rect::new(cx - e, cy - e, e * 2.0, e * 2.0), (12.0 - 9.0 * on).clamp(0.0, e), REC.a(if live { 1.0 } else { 0.4 }));
            let k = id("deck-shot");
            let (over, down, hit) = ui.press(k, p);
            let h = ui.go(id((k, "h")), (over && live) as u8 as f32, motion::HOVER);
            ui.p.fill(p, ROUND + 2.0, ui.t.control.mix(ui.t.hover, h));
            let sq = ui.squeeze(k, p, down && live);
            ui.p.icon(Rect::new(p.x, p.y + 18.0, p.w, 26.0), glyph::CAMERA, 22.0, ink);
            ui.p.text(Rect::new(p.x, p.y + 50.0, p.w, 20.0), w.t("静止画", "Screenshot"), Font::new(13.0).weight(600).center(), ink);
            ui.release(sq);
            ui.focus_ring(k, p, ROUND + 2.0);
            ui.tip(k, p, &(w.t("静止画を撮る", "Take a screenshot").to_string() + &hint(m, Action::Shot)), false);
            if hit && live {
                cmds.push(Cmd::Do(Action::Shot));
            }
        }
        if let Some(r) = l.block(w.t("録画の方法 見たまま 元の画質", "recording method as shown original"), 40.0) {
            let i = Record::ALL.iter().position(|q| *q == s.record).unwrap();
            if let Some(n) = ui.segmented("deck-method", Rect::new(r.x, r.y, r.w, 34.0), &[w.t("見たまま 1 本", "As shown"), w.t("端末ごとに元の画質", "Original")], i) {
                s.record = Record::ALL[n];
            }
        }
        let (open, back) = self.section(ui, l, w, "replay", w.t("直前を保存", "Instant replay"), "", s.replay != 0, Rank::Main);
        if back {
            s.replay = 0;
        }
        if open {
            if let Some(r) = l.block(w.t("直前を保存 リプレイ さかのぼって", "instant replay save last seconds"), 40.0) {
                let i = REPLAY.iter().position(|q| *q == s.replay).unwrap_or(0);
                let sec = |n: u32| format!("{n}{}", w.t("秒", " s"));
                if let Some(n) = ui.segmented("deck-replay", Rect::new(r.x, r.y, r.w, 34.0), &[w.t("オフ", "Off"), &sec(15), &sec(30), &sec(60)], i) {
                    s.replay = REPLAY[n];
                }
                if s.replay > 0 {
                    let (have, bytes) = m.replay.unwrap_or_default();
                    let ready = have > 0;
                    let q = Rect::new(r.x, l.y + 2.0, r.w, 36.0);
                    let t = format!("{}{}{}", w.t("直前の", "Save the last "), have.min(s.replay), w.t("秒を保存", " seconds"));
                    if ui.icon_label("replay-save", q, glyph::REPLAY, &if ready { t } else { w.t("映像を待っています", "Waiting for video").into() }, if ready { Look::Primary } else { Look::Off }) && ready {
                        cmds.push(Cmd::Do(Action::Replay));
                    }
                    l.y += 42.0;
                    ui.p.fill(Rect::new(r.x, l.y, r.w, 3.0), 1.5, ui.t.press);
                    ui.p.fill(Rect::new(r.x, l.y, r.w * (have as f32 / s.replay as f32).min(1.0), 3.0), 1.5, ui.t.accent);
                    l.y += 8.0;
                    l.note(ui, &format!("{}{}", w.t("映している間、メモリに録り続けます。いま ", "Keeps recording into memory. Now using "), size_text(bytes)));
                } else {
                    l.note(ui, w.t("選ぶと、押す前の映像をさかのぼって残せます。その間は GPU で圧縮し続けます", "Lets you save what just happened. The GPU encodes while this is on"));
                }
            }
            self.shut(ui, l);
        }
        let (open, _) = self.section(ui, l, w, "folder", w.t("保存したもの", "Saved files"), "", false, Rank::Main);
        if open {
            if let Some(r) = l.block(w.t("保存先 フォルダー", "folder save to"), 42.0) {
                let b = split(Rect::new(r.x, r.y, r.w, 34.0), 2, 6.0);
                if ui.icon_label("deck-open", b(0), glyph::FOLDER, w.t("保存先を開く", "Open folder"), Look::Plain) {
                    cmds.push(Cmd::OpenFolder);
                }
                if ui.button("deck-pick", b(1), w.t("保存先を変える", "Change folder"), Look::Plain) {
                    cmds.push(Cmd::PickFolder);
                }
            }
            if !l.finding() {
                for (i, p) in m.saved.iter().rev().take(4).enumerate() {
                    let r = Rect::new(l.x - 6.0, l.y, l.w + 12.0, 32.0);
                    let k = id(("saved", i));
                    let (over, down, hit) = ui.press(k, r);
                    let h = ui.go(id((k, "h")), over as u8 as f32 + down as u8 as f32 * 0.5, motion::HOVER);
                    ui.p.fill(r, 6.0, ui.t.hover.a(0.7 * h));
                    let mp4 = p.extension().is_some_and(|e| e == "mp4");
                    ui.p.icon(Rect::new(r.x + 6.0, r.y, 18.0, r.h), if mp4 { glyph::PLAY } else { glyph::CAMERA }, 13.0, ui.t.soft);
                    ui.p.text(Rect::new(r.x + 32.0, r.y, r.w - 40.0, r.h), &p.file_name().unwrap_or_default().to_string_lossy(), Font::new(12.5), ui.t.ink);
                    ui.focus_ring(k, r, 6.0);
                    if hit {
                        cmds.push(Cmd::Open(p.clone()));
                    }
                    l.y += 32.0;
                }
            }
            self.shut(ui, l);
        }
        let (open, _) = self.section(ui, l, w, "shot", w.t("静止画の撮り方", "Screenshot options"), &format!("{}・{}", if s.shot_each { w.t("映像ごと", "Each device") } else { w.t("見えている配置", "As shown") }, if s.shot == ShotFormat::Jpeg { "JPEG" } else { "PNG" }), false, Rank::Side);
        if open {
            if let Some(r) = l.block(w.t("静止画の範囲 映像ごと", "screenshot what each device"), 40.0) {
                if let Some(n) = ui.segmented("deck-each", Rect::new(r.x, r.y, r.w, 34.0), &[w.t("見えている配置", "As shown"), w.t("映像ごと", "Each device")], s.shot_each as usize) {
                    s.shot_each = n == 1;
                }
            }
            if let Some(r) = l.block(w.t("静止画の形式", "screenshot format png jpeg"), 40.0) {
                if let Some(n) = ui.segmented("deck-format", Rect::new(r.x, r.y, r.w, 34.0), &["PNG", "JPEG"], (s.shot == ShotFormat::Jpeg) as usize) {
                    s.shot = ShotFormat::ALL[n];
                }
            }
            if let Some(r) = l.row(w.t("クリップボードにも入れる", "Copy to the clipboard too")) {
                if switch(ui, "deck-copy", r, w.t("クリップボードにも入れる", "Copy to the clipboard too"), s.shot_copy) {
                    s.shot_copy = !s.shot_copy;
                }
            }
            self.shut(ui, l);
        }
    }

    // ---- 状態 ----

    fn status(&mut self, ui: &mut Ui, m: &Model, s: &mut Settings, l: &mut List) {
        let w = m.w;
        if !l.finding() {
            if m.feeds.iter().all(|f| f.is_none()) {
                l.y += 12.0;
                l.note(ui, w.t("端末がつながると、届いたコマ数や遅れがここに出ます", "Frame rate and delay appear here once a device connects"));
            }
            for (i, f) in m.feeds.iter().enumerate() {
                let Some(f) = f else { continue };
                let t = ui.t;
                ui.p.text(Rect::new(l.x, l.y + 4.0, l.w - 100.0, 24.0), &f.name, Font::new(14.0).weight(600), t.ink);
                ui.p.text(Rect::new(l.x + 80.0, l.y + 4.0, l.w - 80.0, 24.0), &format!("{}  {} × {}", f.codec, f.size.0, f.size.1), Font::new(12.0).right().tabular(), t.soft);
                // いちばん知りたいのは、滑らかに届いているか。数と一言を並べて大きく置く
                let (c, text) = verdict(f, w);
                let c = if c == Tone::Bad { t.danger } else if c == Tone::Good { t.accent } else { t.soft };
                let n = format!("{:.0}", f.fps);
                let big = Font::new(34.0).weight(600).tabular();
                ui.p.text(Rect::new(l.x - 1.0, l.y + 30.0, 80.0, 46.0), &n, big, t.ink);
                ui.p.text(Rect::new(l.x + ui.p.measure(&n, big, 100.0).0 + 5.0, l.y + 45.0, 40.0, 26.0), "fps", Font::new(13.0).weight(500), t.soft);
                let ft = Font::new(12.5).wrap();
                let tw = l.w - 108.0;
                let h = ui.p.measure(text, ft, tw).1;
                let y = l.y + 54.0 - h / 2.0;
                ui.p.fill(Rect::new(l.x + 96.0, l.y + 38.0, 2.0, 32.0f32.max(h)), 1.0, c);
                ui.p.text(Rect::new(l.x + 108.0, y.max(l.y + 38.0), tw, h), text, ft, t.ink);
                l.y += 82.0f32.max(46.0 + h);
                graph(ui, Rect::new(l.x, l.y, l.w, 92.0), f, w);
                l.y += 100.0;
                let cells = [
                    (w.t("この PC が表示", "Shown here"), format!("{:.0} fps", f.shown)),
                    (w.t("コマ落ち", "Dropped"), (f.skipped + f.failed).to_string()),
                    (w.t("通信量", "Bitrate"), format!("{:.1} Mbps", f.mbps)),
                    (w.t("受信から表示", "Display delay"), format!("{:.1} ms", f.p50)),
                    (w.t("その遅い方 (p95)", "Slowest 5%"), format!("{:.1} ms", f.p95)),
                    (w.t("音の溜まり", "Audio buffer"), if f.audio_ms > 0 { format!("{} ms", f.audio_ms) } else { "–".into() }),
                ];
                for (j, (a, b)) in cells.into_iter().enumerate() {
                    let q = split(Rect::new(l.x, l.y + 44.0 * (j / 3) as f32, l.w, 40.0), 3, 8.0)(j % 3);
                    ui.p.text(Rect::new(q.x, q.y, q.w + 6.0, 18.0), a, Font::new(11.0), t.soft);
                    ui.p.text(Rect::new(q.x, q.y + 17.0, q.w, 20.0), &b, Font::new(14.0).weight(600).tabular(), t.ink);
                }
                l.y += 90.0;
                ui.p.text(Rect::new(l.x, l.y - 2.0, l.w, 18.0), &format!("{} {}", w.t("つないでから", "Connected for"), clock(f.secs)), Font::new(11.5).tabular(), t.soft);
                l.y += 26.0;
                if i == 0 && m.two() {
                    ui.p.line((l.x, l.y - 4.0), (l.x + l.w, l.y - 4.0), t.line, 1.0);
                }
            }
        }
        let (open, _) = self.section(ui, l, w, "stats", w.t("映像の上に出す計測", "Statistics on the video"), if s.stats { w.t("オン", "On") } else { w.t("オフ", "Off") }, false, Rank::Side);
        if open {
            stats_rows(ui, w, s, |words, h| l.block(words, h));
            self.shut(ui, l);
        }
    }

    // ---- 下のバー ----

    fn bar(&mut self, ui: &mut Ui, m: &Model, s: &mut Settings, l: &mut List) {
        let w = m.w;
        if !l.finding() {
            ui.p.text(Rect::new(l.x, l.y + 2.0, l.w, 28.0), w.t("下のバーのボタン", "Bottom bar buttons"), Font::new(14.0).weight(600), ui.t.ink);
            l.y += 30.0;
        }
        l.note(ui, w.t("つかんで並べ替えます。選択中は Alt+↑↓ でも動かせます。入りきらないものは「その他」に入ります", "Drag to reorder, or press Alt+↑↓. Buttons that don’t fit go under More"));
        let mut all = s.bar.clone();
        all.extend(Item::ALL.iter().filter(|i| !s.bar.contains(i)));
        let n = s.bar.len();
        let top = l.y;
        let mut to = None;
        // つかんだ行は最後に描いて、ほかの行の上に浮かせる
        let mut order: Vec<usize> = (0..all.len()).collect();
        order.sort_by_key(|j| self.grab.is_some_and(|g| g.0 == all[*j]));
        for j in order {
            let i = &all[j];
            let on = j < n;
            let held = self.grab.filter(|g| g.0 == *i);
            let k = id(("bar", *i as u32));
            // 押しのけられた行は、空いた場所へ滑る。離した行も、指の所から収まる
            let slot = 38.0 * j as f32 + if on { 0.0 } else { 14.0 };
            let y = match held {
                Some(g) => {
                    ui.preset(id((k, "y")), ui.input.at.1 - g.1 - top);
                    ui.input.at.1 - g.1
                }
                None => top + ui.go(id((k, "y")), slot, motion::SHUFFLE),
            };
            let r = Rect::new(l.x - 6.0, y, l.w + 12.0, 36.0);
            let body = Rect::new(r.x, r.y, r.w - 60.0, r.h);
            if on {
                ui.stop(k, body);
            }
            let over = ui.over(&body) && on;
            if over && ui.input.pressed && self.grab.is_none() {
                self.grab = Some((*i, ui.input.at.1 - y));
                ui.active = k;
                ui.focus = k;
            }
            let h = ui.go(id((k, "h")), (over || held.is_some()) as u8 as f32, motion::HOVER);
            let up = ui.go(id((k, "up")), held.is_some() as u8 as f32, motion::HOVER);
            if up > 0.0 {
                ui.p.shadow(r, ROUND, 8.0, 0.25 * up);
                ui.p.fill(r, ROUND, ui.t.panel.a(up));
            }
            ui.p.fill(r, 8.0, ui.t.hover.a(0.7 * h));
            if over {
                ui.cursor = Cursor::Move;
            }
            let c = if on { ui.t.ink } else { ui.t.soft };
            if on {
                ui.p.icon(Rect::new(r.x + 6.0, r.y, 16.0, r.h), glyph::GRIP, 12.0, ui.t.soft);
            }
            draw_item(ui, *i, Rect::new(r.x + 30.0, r.y, 24.0, r.h), c);
            ui.p.text(Rect::new(r.x + 64.0, r.y, r.w - 130.0, r.h), item_name(*i, w), Font::new(13.0), c);
            // パネルを開く入口だけは外せない。外すと、画面から戻す方法がなくなる
            if *i != Item::Deck && ui.toggle((k, "on"), Rect::new(r.right() - 54.0, r.y, 48.0, r.h), on) {
                if on {
                    s.bar.retain(|b| b != i);
                } else {
                    s.bar.push(*i);
                }
            }
            ui.focus_ring(k, body, 8.0);
            if on && ui.focus == k {
                for (code, d) in [(VK_UP, -1i32), (VK_DOWN, 1)] {
                    if let Some(p) = ui.input.keys.iter().position(|q| *q == Press { code, mods: 2 }) {
                        ui.input.keys.remove(p);
                        ui.ring = true;
                        to = Some((*i, (j as i32 + d).clamp(0, n as i32 - 1) as usize));
                    }
                }
            }
        }
        if let Some((i, off)) = self.grab {
            let at = ((ui.input.at.1 - off - top) / 38.0).round().clamp(0.0, n as f32 - 1.0) as usize;
            to = Some((i, at));
            ui.busy = true;
            if !ui.input.down {
                self.grab = None;
            }
        }
        if let Some((i, at)) = to {
            if s.bar.iter().position(|b| *b == i) != Some(at) {
                s.bar.retain(|b| *b != i);
                s.bar.insert(at.min(s.bar.len()), i);
            }
        }
        l.y = top + 38.0 * all.len() as f32 + 26.0;
        if ui.button("bar-reset", Rect::new(l.x, l.y, 160.0, 34.0), w.t("初めの並びに戻す", "Restore defaults"), Look::Plain) {
            s.bar = BAR.to_vec();
        }
        l.y += 40.0;
    }
}

/// 計測の表示についての行。設定の窓と操作パネルの両方で使う。
pub fn stats_rows(ui: &mut Ui, w: Words, s: &mut Settings, mut place: impl FnMut(&str, f32) -> Option<Rect>) {
    if let Some(r) = place(w.t("計測を表示", "Show statistics"), 36.0) {
        if switch(ui, "st-on", r, w.t("計測を表示", "Show statistics"), s.stats) {
            s.stats = !s.stats;
        }
    }
    if let Some(r) = place(w.t("計測を画面共有にも写す", "Show statistics in shares"), 36.0) {
        if switch(ui, "st-share", r, w.t("画面共有にも写す", "Visible in screen shares"), s.stats_shared) {
            s.stats_shared = !s.stats_shared;
        }
    }
    if let Some(r) = place(w.t("計測の位置", "statistics position corner"), 42.0) {
        ui.p.text(Rect::new(r.x, r.y, r.w * 0.31, 38.0), w.t("位置", "Position"), Font::new(13.0), ui.t.ink);
        let cell = split(Rect::new(r.x + r.w * 0.31, r.y + 2.0, r.w * 0.69, 34.0), 4, 6.0);
        for (i, c) in Corner::ALL.iter().enumerate() {
            let q = cell(i);
            let on = s.stats_corner == *c;
            if ui.tile(("st-corner", i), q, on, "") {
                s.stats_corner = *c;
            }
            let b = Rect::new(q.x + q.w / 2.0 - 11.0, q.y + 9.0, 22.0, 16.0);
            let col = if on { ui.t.accent } else { ui.t.soft };
            ui.p.stroke(b, 2.0, col, 1.2);
            ui.p.fill(Rect::new(if i % 2 == 0 { b.x + 3.0 } else { b.right() - 11.0 }, if i < 2 { b.y + 3.0 } else { b.bottom() - 8.0 }, 8.0, 5.0), 1.0, col);
        }
    }
    if let Some(r) = place(w.t("計測の大きさ", "statistics size"), 36.0) {
        if let Some(x) = ui.dial("st-size", r, w.t("大きさ", "Size"), s.stats_scale, Range::percent(0.8, 1.8, 1.0)) {
            s.stats_scale = x;
        }
    }
    let n = stat_names(w);
    if let Some(r) = place(&format!("{} {}", w.t("計測に出す項目", "statistics items"), n.join(" ")), 4.0 + 34.0 * n.len().div_ceil(2) as f32) {
        for (i, n) in n.iter().enumerate() {
            let q = split(Rect::new(r.x, r.y + 4.0 + 34.0 * (i / 2) as f32, r.w, 30.0), 2, 6.0)(i % 2);
            let on = s.stats_items >> i & 1 == 1;
            if tick(ui, ("st-item", i), q, n, on) {
                s.stats_items ^= 1 << i;
            }
        }
    }
}

pub fn stat_names(w: Words) -> [&'static str; STATS] {
    [
        w.t("映像の形式", "Format"),
        w.t("届いた数", "Arrived"),
        w.t("表示した数", "Shown"),
        w.t("受信から表示", "Display delay"),
        w.t("コマ落ち", "Drops"),
        w.t("通信量", "Bitrate"),
        w.t("音の溜まり", "Audio buffer"),
    ]
}

/// いまの調子を一言で。どこで減っているかを見分ける。
pub fn verdict(f: &Feed, w: Words) -> (Tone, &'static str) {
    let n = f.hist.len().min(5);
    let last: Vec<&Sample> = f.hist.iter().rev().take(n).collect();
    let avg = |g: fn(&Sample) -> f32| if n == 0 { 0.0 } else { last.iter().map(|s| g(s)).sum::<f32>() / n as f32 };
    let (got, shown, lost) = (avg(|s| s.got), avg(|s| s.shown), avg(|s| s.lost));
    if f.away.is_some() {
        (Tone::Bad, w.t("端末から何も届いていません", "Nothing is arriving from the device"))
    } else if n == 0 || got == 0.0 {
        (Tone::Info, w.t("端末の画面に動きがありません。動いた分だけ届きます", "The device’s screen isn’t changing. Frames arrive only when it does"))
    } else if lost >= 2.0 || got - shown > got * 0.08 + 1.0 {
        (Tone::Bad, w.t("この PC の表示が追いついていません。解像度を下げるか、GPU を変えてください", "This PC can’t keep up. Lower the resolution or change the GPU"))
    } else if got >= 50.0 {
        (Tone::Good, w.t("順調です。届いた分をすべて表示中", "Running well. Every frame is shown"))
    } else if f.pace > 25.0 {
        (Tone::Info, w.t("端末が送るコマ数が少なめです。届いた分はすべて表示しています", "The device is sending fewer frames. All of them are shown"))
    } else {
        (Tone::Info, w.t("画面の動きに合わせて、とぎれとぎれに届いています。表示の遅れはありません", "Frames arrive on and off as the screen changes. Display is keeping up"))
    }
}

fn hint(m: &Model, a: Action) -> String {
    if m.key(a).is_empty() {
        String::new()
    } else {
        format!("  {}", m.key(a))
    }
}

/// 絵と名前のある、入れたり切ったりする札。
pub fn check(ui: &mut Ui, key: impl std::hash::Hash, r: Rect, g: u16, name: &str, on: bool) -> bool {
    let k = id(key);
    let (over, down, hit) = ui.press(k, r);
    let o = ui.go(id((k, "o")), on as u8 as f32, motion::TINT);
    let h = ui.go(id((k, "h")), over as u8 as f32, motion::HOVER);
    ui.p.fill(r, ROUND, ui.t.control.a(0.55).mix(ui.t.hover, h).mix(ui.t.tint, o));
    if o > 0.0 {
        ui.p.stroke(r.inset(0.75), ROUND, ui.t.accent.a(o), 1.5);
    }
    let c = ui.t.ink.mix(ui.t.accent, o);
    let sq = ui.squeeze(k, r, down);
    ui.p.icon(Rect::new(r.x + 12.0, r.y, 16.0, r.h), g, 14.0, c);
    ui.p.text(Rect::new(r.x + 38.0, r.y, r.w - 44.0, r.h), name, Font::new(12.5).weight(500), c);
    ui.release(sq);
    ui.focus_ring(k, r, ROUND);
    hit
}

/// 四角の印と名前。並べて、出す物を選ぶ。
pub fn tick(ui: &mut Ui, key: impl std::hash::Hash, r: Rect, name: &str, on: bool) -> bool {
    let k = id(key);
    let (over, down, hit) = ui.press(k, r);
    let o = ui.go(id((k, "o")), on as u8 as f32, motion::TINT);
    let h = ui.go(id((k, "h")), over as u8 as f32, motion::HOVER);
    // 印は、ほかの行の文字と左をそろえる。重ねたときの地は、その外まで敷く
    let r = Rect::new(r.x - 8.0, r.y, r.w + 8.0, r.h);
    ui.p.fill(r, ROUND, ui.t.hover.a(h));
    let sq = ui.squeeze(k, r, down);
    let b = Rect::new(r.x + 8.0, r.y + (r.h - 16.0) / 2.0, 16.0, 16.0);
    ui.p.fill(b, 4.0, ui.t.control.mix(ui.t.accent, o));
    if o < 1.0 {
        ui.p.stroke(b, 4.0, ui.t.soft.a(0.7 * (1.0 - o)), 1.0);
    }
    if o > 0.0 {
        ui.p.path(&[(b.x + 4.2, b.y + 8.2), (b.x + 7.0, b.y + 11.0), (b.x + 11.8, b.y + 5.4)], false, None, Some((ui.t.on_accent.a(o), 1.6)));
    }
    ui.p.text(Rect::new(b.right() + 10.0, r.y, r.right() - b.right() - 14.0, r.h), name, Font::new(13.0), ui.t.soft.mix(ui.t.ink, o));
    ui.release(sq);
    ui.focus_ring(k, r, ROUND);
    hit
}

/// 名前と切り替えを 1 行に置く。
pub fn switch(ui: &mut Ui, key: impl std::hash::Hash, r: Rect, name: &str, on: bool) -> bool {
    ui.p.text(Rect::new(r.x, r.y, r.w - 56.0, r.h), name, Font::new(13.0), ui.t.ink);
    ui.toggle(key, r, on)
}

fn meter(ui: &mut Ui, key: impl std::hash::Hash, r: Rect, v: f32) {
    // 小さい音も見えるよう、-54 dB から 0 dB までを並べる
    let to = ((20.0 * v.max(1e-5).log10() + 54.0) / 54.0).clamp(0.0, 1.0);
    let k = ui.go(id(key), to, motion::LEVEL);
    ui.p.fill(r, r.h / 2.0, ui.t.press);
    if k > 0.01 {
        ui.p.fill(Rect::new(r.x, r.y, r.w * k, r.h), r.h / 2.0, if k > 0.96 { ui.t.danger } else { ui.t.accent });
    }
}

pub fn swatches(ui: &mut Ui, key: &str, r: Rect, list: &[u32], now: u32) -> Option<u32> {
    let mut out = None;
    let step = (r.w / list.len() as f32).min(36.0);
    for (i, c) in list.iter().enumerate() {
        let (x, y) = (r.x + step * (i as f32 + 0.5), r.y + r.h / 2.0);
        let k = id((key, i));
        let q = Rect::new(x - step / 2.0, r.y, step, r.h);
        let (over, _, hit) = ui.press(k, q);
        let o = ui.go(id((k, "o")), (*c == now) as u8 as f32, motion::TINT);
        let h = ui.go(id((k, "h")), over as u8 as f32, motion::HOVER);
        if o > 0.0 {
            ui.p.ring(x, y, 13.5, ui.t.accent.a(o), 2.0);
        }
        ui.p.circle(x, y, 9.5 + h, rgb(*c));
        ui.p.ring(x, y, 9.5 + h, ui.t.ink.a(0.25), 1.0);
        if ui.focus == k && ui.ring {
            ui.p.ring(x, y, 15.5, ui.t.focus, 1.5);
        }
        if hit {
            out = Some(*c);
        }
    }
    out
}

/// 窓の形の印。`a` は、映像に合わせるときの形。
pub fn shape_icon(ui: &Ui, k: Shape, a: (f32, f32), r: Rect, c: Color) {
    let (rw, rh) = match k {
        Shape::Tall => (9.0, 16.0),
        Shape::Classic => (4.0, 3.0),
        Shape::Square => (1.0, 1.0),
        Shape::Fit => a,
        _ => (16.0, 9.0),
    };
    let b = fit(r, rw, rh);
    ui.p.stroke(b, 2.5, c, PEN);
    match k {
        // 映像に合わせる。枠の中が映像で埋まる
        Shape::Fit => ui.p.fill(b.inset(3.0), 1.0, c.a(0.35)),
        Shape::Free => {
            let (x, y) = (b.right() - 4.0, b.bottom() - 4.0);
            ui.p.path(&[(x - 6.0, y), (x, y), (x, y - 6.0)], false, None, Some((c, PEN)));
            ui.p.line((x, y), (x - 7.0, y - 7.0), c, PEN);
        }
        _ => {}
    }
}

/// 並べ方の縮図。
#[allow(clippy::too_many_arguments)]
pub fn mini(ui: &Ui, r: Rect, k: ArrangeKey, a: Option<(f32, f32)>, b: Option<(f32, f32)>, w: &Wipe, on: bool, ratio: Option<f32>) {
    let c = fit(r, ratio.unwrap_or(16.0 / 9.0), 1.0);
    ui.p.fill(c, 3.0, ui.t.press.a(0.8));
    let (x, y) = compose(c.w, c.h, k.into(), a, b, &Wipe { hidden: false, ..*w });
    let ink = if on { ui.t.accent } else { ui.t.soft };
    for (q, main) in [(x, true), (y, false)] {
        let Some(q) = q else { continue };
        let q = Rect::new(c.x + q.x, c.y + q.y, q.w, q.h);
        ui.p.fill(q, 2.0, ink.a(if main { 0.45 } else { 1.0 }));
        if !main && k == ArrangeKey::Wipe {
            ui.p.stroke(q, 2.0, ui.t.panel, 1.0);
        }
    }
}

/// プロファイルの場面の縮図。余白の色と縁取りも見せる。
fn scene(ui: &Ui, c: Rect, l: &Shot) {
    let bg = match l.back {
        Back::Color => rgb(l.back_color),
        Back::Blur => ui.t.soft.a(0.5),
        Back::Image => ui.t.accent.a(0.35),
    };
    ui.p.fill(c, 4.0, bg);
    let size = |i: usize| {
        l.roles[i].as_ref().map(|r| {
            // 端末の本当の大きさは分からないので、よくある形を使う
            let (w, h) = if i == 0 { (16.0, 9.0) } else { (9.0, 19.5) };
            let v = r.device.views[(w > h) as usize];
            v.size(w * 100.0, h * 100.0)
        })
    };
    let (a, b) = compose(c.w, c.h, l.arrange.into(), size(0), size(1), &l.wipe);
    for (i, q) in [(0, a), (1, b)] {
        let Some(q) = q else { continue };
        let q = Rect::new(c.x + q.x, c.y + q.y, q.w, q.h);
        let r = l.styles[i].round.map_or(if i == 1 { 1.5 } else { 0.0 }, |v| q.w.min(q.h) * 0.5 * v).max(if i == 0 { 2.0 } else { 0.0 });
        ui.p.fill(q, r, if i == 0 { ui.t.soft } else { ui.t.accent });
        if i == 1 {
            ui.p.stroke(q, r, rgb(0xffffff).a(0.7), 1.0);
        }
    }
    ui.p.stroke(c, 4.0, ui.t.line, 1.0);
}

/// 届いた数と表示した数の移り変わり(直近 60 秒)。
fn graph(ui: &Ui, r: Rect, f: &Feed, w: Words) {
    let t = ui.t;
    ui.p.fill(r, 8.0, t.control.a(0.6));
    let c = Rect::new(r.x + 30.0, r.y + 24.0, r.w - 40.0, r.h - 34.0);
    let top = f.hist.iter().map(|s| s.got.max(s.shown)).fold(60.0f32, f32::max);
    let top = if top > 66.0 { (top / 30.0).ceil() * 30.0 } else { 60.0 };
    let y = |v: f32| c.bottom() - c.h * (v / top).clamp(0.0, 1.05);
    for v in [0.0, top / 2.0, top] {
        ui.p.line((c.x, y(v)), (c.right(), y(v)), t.line, 1.0);
        ui.p.text(Rect::new(r.x + 2.0, y(v) - 8.0, 24.0, 16.0), &format!("{v:.0}"), Font::new(10.0).right().tabular(), t.soft);
    }
    let n = f.hist.len();
    let x = |i: usize| c.right() - c.w * (n - 1 - i) as f32 / 59.0;
    let line = |g: fn(&Sample) -> f32| -> Vec<(f32, f32)> { f.hist.iter().enumerate().map(|(i, s)| (x(i), y(g(s)))).collect() };
    if n > 1 {
        let got = line(|s| s.got);
        let mut fill = got.clone();
        fill.push((x(n - 1), c.bottom()));
        fill.push((x(0), c.bottom()));
        ui.p.path(&fill, true, Some(t.accent.a(0.18)), None);
        ui.p.path(&got, false, None, Some((t.accent, 1.8)));
        ui.p.path(&line(|s| s.shown), false, None, Some((t.ink.a(0.75), 1.2)));
        for (i, s) in f.hist.iter().enumerate().filter(|s| s.1.lost >= 1.0) {
            let _ = s;
            ui.p.fill(Rect::new(x(i) - 1.0, c.y, 2.0, c.h), 0.0, t.danger.a(0.55));
        }
    }
    let mut a = r.x + 10.0;
    for (n, col) in [(w.t("届いた", "Arrived"), t.accent), (w.t("表示した", "Shown"), t.ink.a(0.75)), (w.t("コマ落ち", "Dropped"), t.danger)] {
        ui.p.fill(Rect::new(a, r.y + 11.0, 10.0, 3.0), 1.5, col);
        let fo = Font::new(11.0);
        ui.p.text(Rect::new(a + 14.0, r.y + 3.0, 80.0, 18.0), n, fo, t.soft);
        a += 26.0 + ui.p.measure(n, fo, 200.0).0;
    }
    ui.p.text(Rect::new(r.right() - 70.0, r.y + 3.0, 60.0, 18.0), w.t("60 秒", "60 s"), Font::new(11.0).right(), t.soft);
}
