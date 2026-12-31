//! 操作の部品。毎回その場で並べて描き、動きと選択の状態だけを名前ごとに覚える。

use super::paint::*;
use receiver_core::layout::Rect;
use receiver_core::motion::{self, Move, Value};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

pub type Id = u64;

pub fn id(k: impl Hash) -> Id {
    let mut h = DefaultHasher::new();
    k.hash(&mut h);
    h.finish() | 1
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub paper: Color,
    pub water: Color,
    pub panel: Color,
    pub control: Color,
    pub hover: Color,
    pub press: Color,
    pub line: Color,
    pub ink: Color,
    pub soft: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub tint: Color,
    pub danger: Color,
    pub focus: Color,
}

pub const LIGHT: Palette = Palette {
    dark: false,
    paper: rgb(0xF3F6F5),
    water: rgb(0xDCE8E6),
    panel: rgb(0xFFFFFF),
    control: rgb(0xE6ECEA),
    hover: rgb(0xDAE3E0),
    press: rgb(0xCDD8D5),
    line: Color(0.06, 0.16, 0.15, 0.13),
    ink: rgb(0x14201F),
    soft: rgb(0x52635F),
    accent: rgb(0x0B6B63),
    on_accent: rgb(0xFFFFFF),
    tint: rgb(0xD3E7E3),
    danger: rgb(0xC4313A),
    focus: rgb(0x0B6B63),
};

pub const DARK: Palette = Palette {
    dark: true,
    paper: rgb(0x141C1B),
    water: rgb(0x0A100F),
    panel: rgb(0x192221),
    control: rgb(0x243130),
    hover: rgb(0x2E3D3B),
    press: rgb(0x384A47),
    line: Color(0.85, 0.96, 0.93, 0.13),
    ink: rgb(0xE8EFED),
    soft: rgb(0x9DAFAB),
    accent: rgb(0x78D0C2),
    on_accent: rgb(0x07211E),
    tint: rgb(0x1E3A37),
    danger: rgb(0xFF7B7F),
    focus: rgb(0x78D0C2),
};

/// 映像の上に置く操作部。明暗の設定によらず、映像の邪魔をしない濃い色にする。
pub const OVER: Palette = Palette {
    paper: Color(0.055, 0.078, 0.075, 0.93),
    panel: Color(0.055, 0.078, 0.075, 0.96),
    control: Color(1.0, 1.0, 1.0, 0.08),
    hover: Color(1.0, 1.0, 1.0, 0.13),
    press: Color(1.0, 1.0, 1.0, 0.20),
    line: Color(1.0, 1.0, 1.0, 0.13),
    tint: Color(0.47, 0.82, 0.76, 0.20),
    ..DARK
};

/// 角丸の決まり。浮かせる板は 14、内側に 6 の余白を取り、中の部品は 8 にする。角の中心が揃う。
pub const FLOAT: f32 = 14.0;
pub const PAD: f32 = 6.0;
pub const ROUND: f32 = 8.0;
/// その場で描く印の、線の太さ。印の書体の太さに合わせる。
pub const PEN: f32 = 1.3;

pub mod glyph {
    pub const VOLUME: u16 = 0xE767;
    pub const MUTE: u16 = 0xE74F;
    pub const CAMERA: u16 = 0xE722;
    pub const FULL: u16 = 0xE740;
    pub const UNFULL: u16 = 0xE73F;
    pub const PIN: u16 = 0xE718;
    pub const SETTINGS: u16 = 0xE713;
    pub const CLOSE: u16 = 0xE8BB;
    pub const MIN: u16 = 0xE921;
    pub const MAX: u16 = 0xE922;
    pub const RESTORE: u16 = 0xE923;
    pub const ROTATE: u16 = 0xE7AD;
    pub const SWAP: u16 = 0xE8AB;
    pub const CROP: u16 = 0xE7A8;
    pub const FOLDER: u16 = 0xE8B7;
    pub const CHECK: u16 = 0xE73E;
    pub const DOWN: u16 = 0xE70D;
    pub const WARN: u16 = 0xE7BA;
    pub const HIDE: u16 = 0xED1A;
    pub const WIFI: u16 = 0xE701;
    pub const MORE: u16 = 0xE712;
    pub const UNDO: u16 = 0xE7A7;
    pub const SHOW: u16 = 0xE7B3;
    pub const CHART: u16 = 0xE9D9;
    pub const PANEL: u16 = 0xE9E9;
    pub const SEARCH: u16 = 0xE721;
    pub const LAYOUT: u16 = 0xF246;
    pub const LIST: u16 = 0xE728;
    pub const RESET: u16 = 0xE777;
    pub const ADD: u16 = 0xE710;
    pub const HEAD: u16 = 0xE7F6;
    pub const MINI: u16 = 0xE8A7;
    pub const GRIP: u16 = 0xE784;
    pub const PAUSE: u16 = 0xE769;
    pub const PLAY: u16 = 0xE768;
    pub const PLUG: u16 = 0xE839;
    pub const REPLAY: u16 = 0xE81C;
    pub const FLIP: u16 = 0xE7C5;
    pub const VIDEO: u16 = 0xE8EA;
    pub const FRAME: u16 = 0xE799;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Press {
    pub code: u16,
    pub mods: u8,
}

#[derive(Clone, Debug, Default)]
pub struct Input {
    pub at: (f32, f32),
    pub inside: bool,
    pub down: bool,
    pub pressed: bool,
    pub released: bool,
    pub right: bool,
    pub double: bool,
    pub wheel: f32,
    pub keys: Vec<Press>,
    /// 確定した文字(変換を終えたものを含む)。
    pub text: String,
}

pub const VK_TAB: u16 = 0x09;
pub const VK_RETURN: u16 = 0x0d;
pub const VK_ESCAPE: u16 = 0x1b;
pub const VK_SPACE: u16 = 0x20;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_HOME: u16 = 0x24;
pub const VK_END: u16 = 0x23;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cursor {
    Arrow,
    Hand,
    Move,
    SizeWE,
    SizeNS,
    SizeNWSE,
    SizeNESW,
    Text,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    /// いちばん勧める操作。塗る。
    Primary,
    /// ふつうの操作。縁だけ。
    Plain,
    /// 軽い操作。文字だけ。
    Quiet,
    /// 取り返しの付かない操作。
    Danger,
    /// いまは使えない。
    Off,
}

/// つまみ 1 つ分の決まり。
#[derive(Clone, Copy)]
pub struct Range {
    pub lo: f32,
    pub hi: f32,
    pub def: f32,
    pub step: f32,
    /// 表示の単位と、表示するときに掛ける数。
    pub unit: &'static str,
    pub scale: f32,
}

impl Range {
    pub const fn percent(lo: f32, hi: f32, def: f32) -> Range {
        Range { lo, hi, def, step: 0.01, unit: "%", scale: 100.0 }
    }
    pub const fn new(lo: f32, hi: f32, def: f32, step: f32, unit: &'static str) -> Range {
        Range { lo, hi, def, step, unit, scale: 1.0 }
    }
    fn digits(&self) -> usize {
        let s = self.step * self.scale;
        if s >= 0.99 { 0 } else if s >= 0.09 { 1 } else { 2 }
    }
    pub fn show(&self, v: f32) -> String {
        let s = format!("{:.*}", self.digits(), v * self.scale);
        let s = if s.trim_start_matches(['-', '0', '.']).is_empty() { s.trim_start_matches('-').to_string() } else { s };
        format!("{s}{}{}", if (self.unit.len() > 1 || self.unit == "s") && !self.unit.starts_with('°') { " " } else { "" }, self.unit)
    }
    fn clean(&self, v: f32) -> f32 {
        ((v / self.step).round() * self.step).clamp(self.lo, self.hi)
    }
}

struct Anim {
    v: Value,
    seen: u64,
}

struct Tip {
    id: Id,
    since: u64,
    at: Rect,
    text: String,
    up: bool,
}

pub struct Ui {
    pub p: Painter,
    pub t: Palette,
    pub input: Input,
    /// ミリ秒。
    pub now: f64,
    dt: f32,
    frame: u64,
    hot: Id,
    pub active: Id,
    pub focus: Id,
    /// キーボードで動かしたときだけ、選択の枠を見せる。
    pub ring: bool,
    order: Vec<(Id, Rect)>,
    last_order: Vec<(Id, Rect)>,
    anims: HashMap<Id, Anim>,
    /// まだ動いているので、続けて描く必要がある。
    pub busy: bool,
    pub cursor: Cursor,
    pub still: bool,
    tip: Option<Tip>,
    tip_wanted: Option<Tip>,
    /// 手がかりを最後に見せた時刻。続けて隣を指したら、待たせない。
    tip_seen: f64,
    pub popup: Option<Popup>,
    /// 閉じるところ。
    closing: Option<Popup>,
    pub popup_result: Option<(Id, usize)>,
    /// 上に重なるものがあるとき、下の部品は反応させない。
    pub blocked: Option<Rect>,
    /// 数を打ち込んでいるつまみ。
    num: Option<(Id, Edit)>,
    /// クリップボードに入れる文字。
    pub copied: Option<String>,
    /// 文字を入力中なら、変換候補を出す場所。
    pub ime: Option<(f32, f32)>,
    /// ホイールでつまみを動かせるか。長い面では、選んだつまみだけを動かす。
    pub wheel: bool,
    /// 手がかりを出す遅延の後に、もう一度描く時刻。
    pub again: Option<f64>,
}

/// 入力中の文字。`at` は文字の境目、`from` は選択の始点。
#[derive(Clone, Default)]
pub struct Edit {
    pub text: Vec<char>,
    pub at: usize,
    pub from: usize,
    scroll: f32,
}

impl Edit {
    pub fn new(s: &str) -> Edit {
        let text: Vec<char> = s.chars().collect();
        Edit { at: text.len(), from: text.len(), text, scroll: 0.0 }
    }
    /// 全体を選んだ状態で始める。
    pub fn all(s: &str) -> Edit {
        Edit { from: 0, ..Edit::new(s) }
    }
    pub fn string(&self) -> String {
        self.text.iter().collect()
    }
    fn range(&self) -> (usize, usize) {
        (self.at.min(self.from), self.at.max(self.from))
    }
    pub fn selected(&self) -> String {
        let (a, b) = self.range();
        self.text[a..b].iter().collect()
    }
    pub fn insert(&mut self, s: &str) {
        let (a, b) = self.range();
        let v: Vec<char> = s.chars().filter(|c| !c.is_control()).collect();
        self.at = a + v.len();
        self.from = self.at;
        self.text.splice(a..b, v);
        self.text.truncate(200);
        self.at = self.at.min(self.text.len());
        self.from = self.at;
    }
    fn go(&mut self, to: usize, keep: bool) {
        self.at = to.min(self.text.len());
        if !keep {
            self.from = self.at;
        }
    }
}

pub struct Popup {
    pub id: Id,
    pub at: Rect,
    pub items: Vec<String>,
    pub selected: usize,
    pub cursor: usize,
    fresh: bool,
    /// 開いた場所の配色。
    pal: Palette,
    /// 窓に入りきらないとき、いちばん上に見せる項目。
    top: usize,
}

const ITEM: f32 = 34.0;

impl Ui {
    pub fn new(p: Painter, t: Palette) -> Ui {
        Ui {
            p,
            t,
            input: Input::default(),
            now: 0.0,
            dt: 0.0,
            frame: 0,
            hot: 0,
            active: 0,
            focus: 0,
            ring: false,
            order: vec![],
            last_order: vec![],
            anims: HashMap::new(),
            busy: false,
            cursor: Cursor::Arrow,
            still: false,
            tip: None,
            tip_wanted: None,
            tip_seen: -1e9,
            popup: None,
            closing: None,
            popup_result: None,
            blocked: None,
            again: None,
            num: None,
            copied: None,
            ime: None,
            wheel: true,
        }
    }

    /// 部品を 1 枚描く。
    pub fn paint<T>(&mut self, clear: Color, sync: u32, f: impl FnOnce(&mut Ui) -> T) -> windows::core::Result<T> {
        self.p.open(clear)?;
        let r = f(self);
        self.finish();
        self.p.close(sync)?;
        Ok(r)
    }

    pub fn begin(&mut self, now: f64) {
        // 止まっていた後の最初の 1 枚で、いきなり進めない
        self.dt = ((now - self.now) as f32).clamp(1.0, if self.busy { 50.0 } else { 6.0 });
        self.now = now;
        self.frame += 1;
        self.busy = false;
        self.again = None;
        self.cursor = Cursor::Arrow;
        self.order.clear();
        self.tip_wanted = None;
        self.popup_result = None;
        self.ime = None;
        if self.input.pressed {
            self.ring = false;
        }
        self.popup_input();
        // Tab で次の部品へ
        let keys = std::mem::take(&mut self.input.keys);
        for k in &keys {
            if k.code == VK_TAB && k.mods & 3 == 0 && !self.last_order.is_empty() {
                let n = self.last_order.len();
                let i = self.last_order.iter().position(|o| o.0 == self.focus);
                let j = match (i, k.mods & 4 != 0) {
                    (None, false) => 0,
                    (None, true) => n - 1,
                    (Some(i), false) => (i + 1) % n,
                    (Some(i), true) => (i + n - 1) % n,
                };
                self.focus = self.last_order[j].0;
                self.ring = true;
            } else {
                self.input.keys.push(*k);
            }
        }
        // 数を打ち込んでいる所から離れたら、次に描くときに確かめて閉じる
        if self.num.as_ref().is_some_and(|n| !self.last_order.iter().any(|o| o.0 == n.0)) && self.frame > 1 {
            self.num = self.num.take().filter(|n| n.0 == self.focus);
        }
    }

    fn finish(&mut self) {
        self.draw_popup();
        self.draw_tip();
        if !self.order.iter().any(|o| o.0 == self.focus) {
            self.focus = 0;
        }
        std::mem::swap(&mut self.order, &mut self.last_order);
        let f = self.frame;
        self.anims.retain(|_, a| f - a.seen < 600);
    }

    /// 1 回分の入力を使い終えた。
    pub fn end_input(&mut self) {
        if !self.input.down {
            self.active = 0;
        }
        self.input.pressed = false;
        self.input.released = false;
        self.input.right = false;
        self.input.double = false;
        self.input.wheel = 0.0;
        self.input.keys.clear();
        self.input.text.clear();
    }

    /// いままでに置いた部品の数。
    pub fn placed(&self) -> usize {
        self.order.len()
    }
    /// 選択中の部品が、前の絵で何番目に、どこにあったか。
    pub fn focus_at(&self) -> Option<(usize, Rect)> {
        self.last_order.iter().position(|o| o.0 == self.focus).map(|i| (i, self.last_order[i].1))
    }
    /// Tab で巡る部品の並び。点検に使う。
    pub fn stops(&self) -> Vec<(Id, Rect)> {
        self.last_order.clone()
    }

    /// 目標へ、決めた動き方で近づく値。
    pub fn go(&mut self, k: Id, to: f32, m: Move) -> f32 {
        let (dt, frame, still) = (self.dt, self.frame, self.still);
        let a = self.anims.entry(k).or_insert(Anim { v: Value::at(to), seen: frame });
        // しばらく描いていなかった。途中から再開せず、目標に合わせる
        if frame.saturating_sub(a.seen) > 30 {
            a.v.set(to);
        }
        let first = a.seen != frame || frame <= 1;
        a.seen = frame;
        match if still { m.calm() } else { Some(m) } {
            // 1 枚の中で 2 度聞かれても、1 度だけ進める
            Some(m) => self.busy |= a.v.step(to, m, if first { dt } else { 0.0 }, 0.004),
            None => a.v.set(to),
        }
        a.v.now
    }
    /// 押し込み。0 で離れ、1 で押し切っている。
    pub fn dip(&mut self, k: Id, down: bool) -> f32 {
        self.go(id((k, "dip")), down as u8 as f32, if down { motion::PRESS } else { motion::RELEASE })
    }
    /// 押した部品を、少しだけ縮めて描く。`release` と組で使う。
    pub fn squeeze(&mut self, k: Id, r: Rect, down: bool) -> bool {
        let d = self.dip(k, down);
        let on = d.abs() > 0.001 && !self.still;
        if on {
            let s = 1.0 - d * (3.2 / r.w.max(r.h)).min(0.075);
            self.p.push_scale((r.x + r.w / 2.0, r.y + r.h / 2.0), s);
        }
        on
    }
    pub fn release(&self, on: bool) {
        if on {
            self.p.pop_pose();
        }
    }
    /// 映像や画面の上に浮かせる板。
    pub fn float(&self, r: Rect) {
        self.p.shadow(r, FLOAT, 9.0, 0.22);
        self.p.fill(r, FLOAT, self.t.paper);
        self.p.stroke(r, FLOAT, self.t.line, 1.0);
    }
    pub fn known(&self, k: Id) -> bool {
        self.anims.contains_key(&k)
    }
    /// 次に描き始めるときの値を決めておく。
    pub fn preset(&mut self, k: Id, v: f32) {
        self.anims.insert(k, Anim { v: Value::at(v), seen: self.frame });
    }

    pub fn over(&self, r: &Rect) -> bool {
        self.input.inside
            && r.contains(self.input.at.0, self.input.at.1)
            && !self.blocked.is_some_and(|b| b.contains(self.input.at.0, self.input.at.1))
            && self.popup.is_none()
    }

    pub fn key(&mut self, code: u16) -> bool {
        match self.input.keys.iter().position(|k| k.code == code && k.mods == 0) {
            Some(i) => {
                self.input.keys.remove(i);
                true
            }
            None => false,
        }
    }

    /// 押せる場所。(乗っている, 押している, 決定した)
    pub fn press(&mut self, k: Id, r: Rect) -> (bool, bool, bool) {
        self.order.push((k, r));
        let over = self.over(&r);
        if over && (self.active == 0 || self.active == k) {
            self.hot = k;
            self.cursor = Cursor::Hand;
        }
        if over && self.input.pressed {
            self.active = k;
            self.focus = k;
        }
        let mut hit = over && self.active == k && self.input.released;
        if self.focus == k && self.ring && self.popup.is_none() && (self.key(VK_RETURN) || self.key(VK_SPACE)) {
            hit = true;
        }
        (over, over && self.active == k && self.input.down, hit)
    }

    /// Tab で選べるようにするだけの部品。
    pub fn stop(&mut self, k: Id, r: Rect) {
        self.order.push((k, r));
    }

    pub fn focus_ring(&mut self, k: Id, r: Rect, radius: f32) {
        if self.focus == k && self.ring {
            let o = Rect::new(r.x - 3.0, r.y - 3.0, r.w + 6.0, r.h + 6.0);
            self.p.stroke(o, radius + 3.0, self.t.focus, 2.0);
        }
    }

    pub fn tip(&mut self, k: Id, r: Rect, text: &str, up: bool) {
        if self.over(&r) && self.active == 0 && !text.is_empty() {
            let since = self.tip.as_ref().filter(|t| t.id == k).map_or(self.now as u64, |t| t.since);
            self.tip_wanted = Some(Tip { id: k, since, at: r, text: text.into(), up });
        }
    }

    fn draw_tip(&mut self) {
        self.tip = self.tip_wanted.take();
        let Some(t) = &self.tip else { return };
        let (k, at, text, up) = (t.id, t.at, t.text.clone(), t.up);
        let wait = 450.0 - (self.now - t.since as f64);
        if wait > 0.0 && self.now - self.tip_seen > 320.0 {
            let n = self.now + wait;
            self.again = Some(self.again.map_or(n, |a| a.min(n)));
            return;
        }
        let quick = self.now - self.tip_seen <= 320.0;
        self.tip_seen = self.now;
        let a = id((k, "tip"));
        if !self.known(a) || self.anims[&a].seen + 1 < self.frame {
            self.preset(a, if quick { 1.0 } else { 0.0 });
        }
        let a = self.go(a, 1.0, motion::ENTER);
        let f = Font::new(12.0);
        let (w, _) = self.p.measure(&text, f, 400.0);
        let (pw, ph) = self.p.dips();
        let w = w + 20.0;
        let y = if up { at.y - 38.0 + (1.0 - a) * 4.0 } else { at.bottom() + 8.0 - (1.0 - a) * 4.0 };
        let r = Rect::new((at.x + (at.w - w) / 2.0).clamp(6.0, (pw - w - 6.0).max(6.0)), y.clamp(4.0, ph - 32.0), w, 28.0);
        self.p.push_fade(a);
        self.p.shadow(r, ROUND, 8.0, 0.25);
        let (bg, fg) = if self.t.dark { (rgb(0xE8EFED), rgb(0x14201F)) } else { (rgb(0x14201F), rgb(0xF3F6F5)) };
        self.p.fill(r, ROUND, bg);
        self.p.text(r, &text, f.center(), fg);
        self.p.pop_fade(a);
    }

    fn tone(&mut self, k: Id, over: bool, down: bool, base: Color) -> Color {
        let h = self.go(id((k, "h")), over as u8 as f32, motion::HOVER);
        let d = self.go(id((k, "d")), down as u8 as f32, motion::PRESS);
        base.mix(self.t.hover, h).mix(self.t.press, d)
    }

    pub fn button(&mut self, key: impl Hash, r: Rect, label: &str, look: Look) -> bool {
        self.icon_label(key, r, 0, label, look)
    }

    pub fn icon_label(&mut self, key: impl Hash, r: Rect, glyph: u16, label: &str, look: Look) -> bool {
        let k = id(key);
        let (over, down, hit) = self.press(k, r);
        let over = over && look != Look::Off;
        let h = self.go(id((k, "h")), over as u8 as f32, motion::HOVER);
        let on = self.squeeze(k, r, down && look != Look::Off);
        let t = self.t;
        // 濃い板の上では縁が浮くので、面で見せる
        let flat = t == OVER;
        let ink = match look {
            Look::Primary => t.on_accent,
            Look::Off => t.soft.a(0.6),
            Look::Danger => t.danger,
            _ => t.ink,
        };
        match look {
            Look::Primary => self.p.fill(r, ROUND, t.accent.mix(t.ink, 0.12 * h)),
            Look::Quiet => self.p.fill(r, ROUND, t.hover.a(h)),
            Look::Off => self.p.stroke(r, ROUND, t.line.a(0.7), 1.0),
            _ if flat => self.p.fill(r, ROUND, t.control.mix(t.hover, h)),
            Look::Plain => {
                self.p.fill(r, ROUND, t.panel.mix(t.control, 0.8 * h));
                self.p.stroke(r, ROUND, t.line.mix(t.ink, 0.10 + 0.12 * h), 1.0);
            }
            Look::Danger => {
                self.p.fill(r, ROUND, t.danger.a(0.10 * h));
                self.p.stroke(r, ROUND, t.danger.a(0.45 + 0.3 * h), 1.0);
            }
        }
        if look == Look::Off && self.over(&r) {
            self.cursor = Cursor::Arrow;
        }
        let f = Font::new(13.5).weight(if look == Look::Primary { 600 } else { 500 });
        if glyph != 0 {
            let w = self.p.measure(label, f, r.w).0;
            let x = r.x + (r.w - w - 24.0) / 2.0;
            self.p.icon(Rect::new(x, r.y, 16.0, r.h), glyph, 14.0, ink);
            self.p.text(Rect::new(x + 24.0, r.y, w + 2.0, r.h), label, f, ink);
        } else {
            self.p.text(r.inset(4.0), label, f.center(), ink);
        }
        self.release(on);
        self.focus_ring(k, r, ROUND);
        hit
    }

    pub fn icon_button(&mut self, key: impl Hash, r: Rect, glyph: u16, tip: &str, on: bool) -> bool {
        self.icon_sized(key, r, glyph, 16.0, tip, on)
    }

    pub fn icon_sized(&mut self, key: impl Hash, r: Rect, glyph: u16, size: f32, tip: &str, on: bool) -> bool {
        self.icon_button_id(id(key), r, glyph, size, tip, on)
    }

    fn icon_button_id(&mut self, k: Id, r: Rect, glyph: u16, size: f32, tip: &str, on: bool) -> bool {
        let (over, down, hit) = self.press(k, r);
        let o = self.go(id((k, "o")), on as u8 as f32, motion::TINT);
        let base = self.t.hover.a(0.0).mix(self.t.tint, o);
        let bg = self.tone(k, over, down, base);
        let s = self.squeeze(k, r, down);
        self.p.fill(r, ROUND, bg);
        let c = self.t.ink.mix(self.t.accent, o);
        self.p.icon(r, glyph, size, c);
        self.release(s);
        self.focus_ring(k, r, ROUND);
        self.tip(k, r, tip, self.t == OVER && r.y > 60.0);
        hit
    }

    pub fn toggle(&mut self, key: impl Hash, r: Rect, on: bool) -> bool {
        let k = id(key);
        let (over, down, hit) = self.press(k, r);
        let s = Rect::new(r.right() - 42.0, r.y + (r.h - 24.0) / 2.0, 42.0, 24.0);
        let v = self.go(id((k, "v")), on as u8 as f32, motion::SELECT);
        let off = self.tone(k, over, down, self.t.control);
        let c = self.go(id((k, "c")), on as u8 as f32, motion::TINT);
        self.p.fill(s, 12.0, off.mix(self.t.accent, c));
        if c < 1.0 {
            self.p.stroke(s, 12.0, self.t.soft.a((1.0 - c) * 0.7), 1.5);
        }
        let d = self.go(id((k, "w")), down as u8 as f32, motion::PRESS);
        let (w, h) = (16.0 + 4.0 * d, 16.0);
        let x = s.x + 4.0 + (s.w - 8.0 - w) * v.clamp(-0.08, 1.08);
        self.p.fill(Rect::new(x, s.y + 4.0, w, h), 8.0, self.t.soft.mix(self.t.on_accent, c));
        self.focus_ring(k, s, 12.0);
        hit
    }

    /// 名前、つまみ、数を 1 行に並べたもの。数は打ち込める。ダブルクリックで初めの値に戻る。
    pub fn dial(&mut self, key: impl Hash, r: Rect, label: &str, v: f32, g: Range) -> Option<f32> {
        let lw = (r.w * 0.31).clamp(64.0, 150.0);
        self.p.text(Rect::new(r.x, r.y, lw - 4.0, r.h), label, Font::new(13.0), self.t.ink);
        self.dial_bare(key, Rect::new(r.x + lw, r.y, r.w - lw, r.h), v, g)
    }

    /// 名前を付けない、つまみと数。
    pub fn dial_bare(&mut self, key: impl Hash, r: Rect, v: f32, g: Range) -> Option<f32> {
        let k = id(key);
        let mut new = None;
        let nw = 62.0;
        let s = Rect::new(r.x, r.y, r.w - nw - 6.0, r.h);
        let n = Rect::new(r.right() - nw, r.y + (r.h - 28.0) / 2.0, nw, 28.0);
        if let Some(x) = self.track(k, s, v, g) {
            new = Some(x);
        }
        let nk = id((k, "num"));
        if self.num.as_ref().is_some_and(|e| e.0 == nk) {
            let (_, mut e) = self.num.take().unwrap();
            for (c, d) in [(VK_UP, 1.0), (VK_DOWN, -1.0)] {
                if self.key(c) {
                    let x = g.clean(new.unwrap_or(v) + d * g.step);
                    new = Some(x);
                    e = Edit::all(&format!("{:.*}", g.digits(), x * g.scale));
                }
            }
            let esc = self.key(VK_ESCAPE);
            let away = self.focus != nk || self.input.pressed && !self.over(&n);
            let (_, done, _) = self.field_id(nk, n, &mut e, 13.0, 8.0);
            let done = done || away;
            if done || esc {
                let t: String = e.string().chars().map(|c| if ('０'..='９').contains(&c) { char::from_u32(c as u32 - 0xfee0).unwrap() } else { c }).filter(|c| c.is_ascii_digit() || matches!(c, '.' | '-')).collect();
                if let Some(x) = t.parse::<f32>().ok().filter(|x| !esc && x.is_finite()) {
                    new = Some(g.clean(x / g.scale));
                }
                if self.focus == nk {
                    self.focus = k;
                }
            } else {
                self.num = Some((nk, e));
            }
        } else {
            let (over, down, hit) = self.press(nk, n);
            if over {
                self.cursor = Cursor::Text;
            }
            let bg = self.tone(nk, over, down, self.t.control.a(0.0));
            self.p.fill(n, 6.0, bg);
            let c = if (v - g.def).abs() > g.step * 0.5 { self.t.accent } else { self.t.soft };
            self.p.text(Rect::new(n.x + 4.0, n.y, n.w - 10.0, n.h), &g.show(new.unwrap_or(v)), Font::new(12.5).weight(500).right().tabular(), c);
            self.focus_ring(nk, n, 6.0);
            if hit {
                self.num = Some((nk, Edit::all(&format!("{:.*}", g.digits(), v * g.scale))));
                self.focus = nk;
                self.busy = true;
            }
        }
        new.map(|x| x.clamp(g.lo, g.hi)).filter(|x| *x != v)
    }

    /// 横のつまみ。初めの値から塗る。
    pub fn track(&mut self, k: Id, r: Rect, v: f32, g: Range) -> Option<f32> {
        self.order.push((k, r));
        let over = self.over(&r);
        let mut new = None;
        if over && self.input.pressed {
            self.active = k;
            self.focus = k;
        }
        if (over && self.active == 0) || self.active == k {
            self.cursor = Cursor::Hand;
        }
        let pad = 8.0;
        let wide = (r.w - pad * 2.0).max(1.0);
        let pos = |v: f32| r.x + pad + wide * ((v - g.lo) / (g.hi - g.lo)).clamp(0.0, 1.0);
        if self.active == k && (self.input.down || self.input.pressed || self.input.released) {
            let mut x = g.lo + (self.input.at.0 - r.x - pad) / wide * (g.hi - g.lo);
            // 初めの値の近くでは吸い付く
            if (pos(x) - pos(g.def)).abs() < 4.0 {
                x = g.def;
            }
            new = Some(g.clean(x));
        }
        if over && self.input.double {
            new = Some(g.def);
            self.active = 0;
            self.input.down = false;
        }
        if over && self.input.wheel != 0.0 && (self.wheel || self.focus == k) {
            new = Some(g.clean(v + self.input.wheel * g.step * 2.0));
            self.input.wheel = 0.0;
        }
        if self.focus == k && self.popup.is_none() {
            for q in std::mem::take(&mut self.input.keys) {
                let big = if q.mods == 4 { 10.0 } else { 1.0 };
                let at = new.unwrap_or(v);
                match q.code {
                    VK_LEFT | VK_DOWN if q.mods & 3 == 0 => new = Some(g.clean(at - g.step * big)),
                    VK_RIGHT | VK_UP if q.mods & 3 == 0 => new = Some(g.clean(at + g.step * big)),
                    VK_HOME if q.mods == 0 => new = Some(g.lo),
                    VK_END if q.mods == 0 => new = Some(g.hi),
                    0x2e if q.mods == 0 => new = Some(g.def),
                    _ => self.input.keys.push(q),
                }
            }
        }
        let v = new.unwrap_or(v);
        let h = self.go(id((k, "h")), (over || self.active == k) as u8 as f32, motion::HOVER);
        let y = r.y + r.h / 2.0;
        let at = self.glide(k, (pos(v) - r.x) / r.w);
        let (x, d) = (r.x + at * r.w, pos(g.def));
        self.p.fill(Rect::new(r.x + pad, y - 2.0, wide, 4.0), 2.0, self.t.press);
        let from = if g.lo < 0.0 { d } else { r.x + pad };
        self.p.fill(Rect::new(x.min(from), y - 2.0, (x - from).abs(), 4.0), 2.0, self.t.accent);
        if g.lo < 0.0 {
            self.p.fill(Rect::new(d - 1.0, y - 5.0, 2.0, 10.0), 1.0, self.t.soft);
        }
        let grip = self.dip(k, self.active == k && self.input.down);
        self.p.circle(x, y, 6.5 + h * 1.0 + grip * 1.5, self.t.accent);
        if self.focus == k && self.ring {
            self.p.ring(x, y, 11.0, self.t.focus, 2.0);
        }
        new
    }

    /// つまみの場所。指で動かしている間は遅れず、ほかの方法で変わったときは滑る。
    fn glide(&mut self, k: Id, to: f32) -> f32 {
        let a = id((k, "at"));
        if self.active == k && self.known(a) && (self.anims[&a].v.now - to).abs() < 0.02 {
            self.preset(a, to);
        }
        self.go(a, to, if self.active == k { motion::PRESS } else { motion::SELECT })
    }

    /// 文字を入力しているところか。操作のキーを、文字として使う。
    pub fn typing(&self) -> bool {
        self.ime.is_some()
    }

    /// 絵を中に描く、選べる札。(選ばれた, 中の場所)
    pub fn tile(&mut self, key: impl Hash, r: Rect, on: bool, tip: &str) -> bool {
        let k = id(key);
        let (over, down, hit) = self.press(k, r);
        let o = self.go(id((k, "o")), on as u8 as f32, motion::TINT);
        let bg = self.tone(k, over, down, self.t.control.a(0.55).mix(self.t.tint, o));
        // 中に描く絵まで縮めると細部が揺れるので、面だけを押し込む
        let d = if self.still { 0.0 } else { self.dip(k, down) * 1.5 };
        let q = r.inset(d);
        self.p.fill(q, ROUND, bg);
        if o > 0.0 {
            self.p.stroke(q, ROUND, self.t.accent.a(o), 2.0);
        }
        self.focus_ring(k, r, ROUND);
        self.tip(k, r, tip, false);
        hit
    }

    /// 並べた札の、選択の印。選び直すと、元の札から滑って移る。札の面を先に描き、中の絵はこの後に描く。
    pub fn marker(&mut self, key: impl Hash, cells: &[Rect], sel: Option<usize>, edge: bool) {
        let k = id(key);
        let (kx, ka) = (id((k, "x")), id((k, "a")));
        let shown = self.anims.get(&ka).map_or(0.0, |a| a.v.now);
        if let Some(i) = sel.filter(|_| shown <= 0.01) {
            self.preset(kx, i as f32);
        }
        let to = sel.map_or_else(|| self.anims.get(&kx).map_or(0.0, |a| a.v.now), |i| i as f32);
        let x = self.go(kx, to, motion::SELECT);
        let a = self.go(ka, sel.is_some() as u8 as f32, motion::TINT);
        let Some(last) = cells.len().checked_sub(1).filter(|_| a > 0.0) else { return };
        let i = (x.max(0.0) as usize).min(last.saturating_sub(1));
        let (p, q, f) = (cells[i], cells[(i + 1).min(last)], x - i as f32);
        let mix = |a: f32, b: f32| a + (b - a) * f;
        let r = Rect::new(mix(p.x, q.x), mix(p.y, q.y), mix(p.w, q.w), mix(p.h, q.h));
        self.p.fill(r, ROUND, self.t.tint.a(a));
        if edge {
            self.p.stroke(r.inset(0.75), ROUND, self.t.accent.a(a), 1.5);
        }
    }

    /// 0〜1 のつまみ。変わったときだけ値を返す。
    pub fn slider(&mut self, key: impl Hash, r: Rect, v: f32, step: f32) -> Option<f32> {
        let k = id(key);
        self.order.push((k, r));
        let over = self.over(&r);
        let mut new = None;
        if over && self.input.pressed {
            self.active = k;
            self.focus = k;
        }
        if over || self.active == k {
            self.cursor = Cursor::Hand;
        }
        let pad = 8.0;
        if self.active == k && self.input.down {
            new = Some(((self.input.at.0 - r.x - pad) / (r.w - pad * 2.0)).clamp(0.0, 1.0));
        }
        if over && self.input.wheel != 0.0 {
            new = Some((v + self.input.wheel * step).clamp(0.0, 1.0));
            self.input.wheel = 0.0;
        }
        if self.focus == k && self.ring {
            for (c, d) in [(VK_LEFT, -step), (VK_DOWN, -step), (VK_RIGHT, step), (VK_UP, step), (VK_HOME, -1.0), (VK_END, 1.0)] {
                if self.key(c) {
                    new = Some((new.unwrap_or(v) + d).clamp(0.0, 1.0));
                }
            }
        }
        let v = new.unwrap_or(v);
        let h = self.go(id((k, "h")), (over || self.active == k) as u8 as f32, motion::HOVER);
        let y = r.y + r.h / 2.0;
        let at = self.glide(k, v);
        let x = r.x + pad + (r.w - pad * 2.0) * at.clamp(0.0, 1.0);
        self.p.fill(Rect::new(r.x + pad, y - 2.0, r.w - pad * 2.0, 4.0), 2.0, self.t.press);
        self.p.fill(Rect::new(r.x + pad, y - 2.0, x - r.x - pad, 4.0), 2.0, self.t.accent);
        let grip = self.dip(k, self.active == k && self.input.down);
        self.p.circle(x, y, 6.5 + h * 1.0 + grip * 1.5, self.t.accent);
        if self.focus == k && self.ring {
            self.p.ring(x, y, 11.0, self.t.focus, 2.0);
        }
        new
    }

    pub fn segmented(&mut self, key: impl Hash, r: Rect, items: &[&str], sel: usize) -> Option<usize> {
        let k = id(key);
        self.order.push((k, r));
        self.p.fill(r, ROUND, self.t.control);
        let w = (r.w - 4.0) / items.len() as f32;
        let cell = |i: f32| Rect::new(r.x + 2.0 + w * i, r.y + 2.0, w, r.h - 4.0);
        let x = self.go(id((k, "x")), sel as f32, motion::SELECT);
        let d = if self.still { 0.0 } else { self.dip(k, self.active == k && self.input.down) };
        let c = cell(x.clamp(-0.03, items.len() as f32 - 0.97)).inset(d * 1.5);
        if !self.t.dark {
            self.p.shadow(c, 6.0, 3.0, 0.12);
        }
        self.p.fill(c, 6.0, if self.t.dark { self.t.press } else { self.t.panel });
        let mut new = None;
        for (i, s) in items.iter().enumerate() {
            let q = cell(i as f32);
            let over = self.over(&q);
            if over {
                self.cursor = Cursor::Hand;
                if self.input.pressed {
                    self.active = k;
                    self.focus = k;
                    new = Some(i);
                }
            }
            let h = self.go(id((k, i, "h")), (over || i == sel) as u8 as f32, motion::HOVER);
            let f = Font::new(13.0).weight(if i == sel { 600 } else { 500 }).center();
            self.p.text(q.inset(3.0), s, f, self.t.soft.mix(self.t.ink, h));
        }
        if self.focus == k && self.ring {
            if self.key(VK_LEFT) && sel > 0 {
                new = Some(sel - 1);
            }
            if self.key(VK_RIGHT) && sel + 1 < items.len() {
                new = Some(sel + 1);
            }
        }
        self.focus_ring(k, r, ROUND);
        new.filter(|n| *n != sel)
    }

    /// 一覧から 1 つ選ぶ。
    pub fn choose(&mut self, key: impl Hash, r: Rect, items: &[String], sel: usize) -> Option<usize> {
        let k = id(key);
        let (over, down, hit) = self.press(k, r);
        let open = self.popup.as_ref().is_some_and(|p| p.id == k);
        let bg = self.tone(k, over || open, down, self.t.control);
        self.p.fill(r, ROUND, bg);
        let s = items.get(sel).map_or("", |s| s.as_str());
        self.p.text(Rect::new(r.x + 12.0, r.y, r.w - 40.0, r.h), s, Font::new(13.5), self.t.ink);
        self.p.icon(Rect::new(r.right() - 30.0, r.y, 20.0, r.h), glyph::DOWN, 10.0, self.t.soft);
        self.focus_ring(k, r, ROUND);
        if hit && !open {
            self.popup = Some(Popup { id: k, at: r, items: items.to_vec(), selected: sel, cursor: sel, fresh: true, top: 0, pal: self.t });
            self.preset(id((k, "pop")), 0.0);
            self.preset(id((k, "rise")), 0.0);
        }
        self.popup_result.filter(|p| p.0 == k).map(|p| p.1).filter(|n| *n != sel)
    }

    /// 押すと項目が並ぶボタン。選んだ番号を返す。
    pub fn menu(&mut self, key: impl Hash, r: Rect, glyph: u16, tip: &str, items: &[String]) -> Option<usize> {
        self.menu_at(key, r, glyph, tip, items, usize::MAX)
    }

    /// `sel` の項目に印を付けて並べる。
    pub fn menu_at(&mut self, key: impl Hash, r: Rect, glyph: u16, tip: &str, items: &[String], sel: usize) -> Option<usize> {
        let k = id(key);
        let open = self.popup.as_ref().is_some_and(|p| p.id == k);
        if self.icon_button_id(k, r, glyph, 16.0, tip, open) && !open {
            let f = Font::new(13.5);
            let w = items.iter().map(|s| self.p.measure(s, f, 400.0).0).fold(120.0, f32::max) + 56.0;
            let at = Rect::new((r.x + (r.w - w) / 2.0).max(8.0), r.y - 6.0, w.min(self.p.dips().0 - 16.0), r.h);
            self.popup = Some(Popup { id: k, at, items: items.to_vec(), selected: sel, cursor: 0, fresh: true, top: 0, pal: self.t });
            self.preset(id((k, "pop")), 0.0);
            self.preset(id((k, "rise")), 0.0);
        }
        self.popup_result.filter(|p| p.0 == k).map(|p| p.1)
    }

    /// 名前などを書き換える欄。Enter か、ほかを押したときに決まる。Esc でやめる。
    pub fn entry(&mut self, key: impl Hash, r: Rect, state: &mut Option<Edit>, now: &str) -> Option<String> {
        let k = id(key);
        if state.is_some() && self.focus != k {
            return state.take().map(|e| e.string()).filter(|s| s != now);
        }
        let mut e = state.take().unwrap_or_else(|| Edit::new(now));
        if self.focus == k && self.key(VK_ESCAPE) {
            self.focus = 0;
            return None;
        }
        let (_, done, _) = self.field_id(k, r, &mut e, 13.5, 10.0);
        if done {
            self.focus = 0;
            return Some(e.string()).filter(|s| s != now);
        }
        if self.focus == k {
            *state = Some(e);
        }
        None
    }

    /// 1 行の入力欄。(変わった, 確定した, 変換候補を出す場所)
    pub fn field(&mut self, key: impl Hash, r: Rect, e: &mut Edit) -> (bool, bool, Option<(f32, f32)>) {
        self.field_id(id(key), r, e, 14.0, 12.0)
    }

    fn field_id(&mut self, k: Id, r: Rect, e: &mut Edit, size: f32, pad: f32) -> (bool, bool, Option<(f32, f32)>) {
        self.order.push((k, r));
        let over = self.over(&r);
        let f = Font::new(size);
        let inner = Rect::new(r.x + pad, r.y, r.w - pad * 2.0, r.h);
        let width = |ui: &Ui, e: &Edit, n: usize| ui.p.measure(&e.text[..n].iter().collect::<String>(), f, 4000.0).0;
        if over {
            self.cursor = Cursor::Text;
        }
        let had = self.focus == k;
        if (over && self.input.pressed) || (self.active == k && self.input.down) {
            let x = self.input.at.0 - inner.x + e.scroll;
            let mut n = 0;
            while n < e.text.len() && (width(self, e, n) + width(self, e, n + 1)) / 2.0 < x {
                n += 1;
            }
            e.go(n, !self.input.pressed);
            if self.input.pressed {
                self.active = k;
                self.focus = k;
            }
            if self.input.double {
                e.from = 0;
                e.at = e.text.len();
            }
        }
        let on = self.focus == k;
        let (mut changed, mut done) = (false, had && !on);
        if on {
            for q in std::mem::take(&mut self.input.keys) {
                let shift = q.mods & 4 != 0;
                match (q.code, q.mods & 3) {
                    (VK_LEFT, 0) => e.go(if !shift && e.at != e.from { e.range().0 } else { e.at.saturating_sub(1) }, shift),
                    (VK_RIGHT, 0) => e.go(if !shift && e.at != e.from { e.range().1 } else { e.at + 1 }, shift),
                    (VK_HOME, 0) => e.go(0, shift),
                    (VK_END, 0) => e.go(e.text.len(), shift),
                    (0x08, 0) | (0x2e, 0) => {
                        if e.at == e.from {
                            e.at = if q.code == 8 { e.at.saturating_sub(1) } else { (e.at + 1).min(e.text.len()) };
                        }
                        changed |= e.at != e.from;
                        e.insert("");
                    }
                    (0x41, 1) => {
                        e.from = 0;
                        e.at = e.text.len();
                    }
                    (VK_RETURN, 0) => done = true,
                    (0x43 | 0x58, 1) => {
                        self.copied = Some(e.selected()).filter(|s| !s.is_empty());
                        if q.code == 0x58 && self.copied.is_some() {
                            e.insert("");
                            changed = true;
                        }
                    }
                    _ => self.input.keys.push(q),
                }
            }
            if !self.input.text.is_empty() {
                let t = std::mem::take(&mut self.input.text);
                e.insert(&t);
                changed = true;
            }
        }
        let x = width(self, e, e.at);
        e.scroll = e.scroll.min(x).max(x - inner.w + 2.0).max(0.0);
        self.p.fill(r, ROUND, self.t.control);
        if on {
            self.p.stroke(r, ROUND, self.t.accent, 2.0);
        }
        self.p.push_clip(Rect::new(inner.x - 2.0, r.y, inner.w + 4.0, r.h));
        let (a, b) = e.range();
        if on && a != b {
            let (xa, xb) = (width(self, e, a), width(self, e, b));
            self.p.fill(Rect::new(inner.x + xa - e.scroll, r.y + 8.0, xb - xa, r.h - 16.0), 2.0, self.t.accent.a(0.3));
        }
        self.p.text(Rect::new(inner.x - e.scroll, r.y, 4000.0, r.h), &e.string(), f, self.t.ink);
        if on {
            let half = (self.now / 530.0) as u64;
            if half % 2 == 0 {
                self.p.fill(Rect::new(inner.x + x - e.scroll, r.y + 9.0, 1.5, r.h - 18.0), 0.0, self.t.ink);
            }
            let n = (half + 1) as f64 * 530.0;
            self.again = Some(self.again.map_or(n, |a: f64| a.min(n)));
        }
        self.p.pop_clip();
        if on {
            self.ime = Some((inner.x + x - e.scroll, r.y + 9.0));
        }
        (changed, done, on.then_some((inner.x + x - e.scroll, r.y + 9.0)))
    }

    fn popup_rect(&self, p: &Popup) -> Rect {
        let (w, h) = self.p.dips();
        // 途中で切れた項目を見せないよう、入る数だけ並べる
        let n = (((h - 24.0) / ITEM).floor() as usize).clamp(1, p.items.len().max(1));
        let height = n as f32 * ITEM + 8.0;
        let mut y = p.at.bottom() + 4.0;
        if y + height > h - 8.0 {
            y = (p.at.y - height - 4.0).max(8.0);
        }
        Rect::new(p.at.x.min(w - p.at.w - 8.0), y, p.at.w, height)
    }

    fn popup_input(&mut self) {
        let Some(mut p) = self.popup.take() else { return };
        let r = self.popup_rect(&p);
        let at = self.input.at;
        let mut done = None;
        if r.contains(at.0, at.1) {
            let i = ((at.1 - r.y - 4.0) / ITEM).floor();
            if i >= 0.0 && i as usize + p.top < p.items.len().min(p.top + ((r.h - 8.0) / ITEM) as usize) {
                p.cursor = i as usize + p.top;
                if self.input.released && !p.fresh {
                    done = Some(Some(p.cursor));
                }
            }
        } else if self.input.pressed {
            done = Some(None);
        }
        let n = p.items.len();
        let fit = ((r.h - 8.0) / ITEM) as usize;
        if self.input.wheel != 0.0 {
            p.top = (p.top as i32 - self.input.wheel.signum() as i32).clamp(0, (n - fit) as i32) as usize;
        }
        let before = p.cursor;
        for k in std::mem::take(&mut self.input.keys) {
            match k.code {
                VK_UP => p.cursor = (p.cursor + n - 1) % n,
                VK_DOWN => p.cursor = (p.cursor + 1) % n,
                VK_HOME => p.cursor = 0,
                VK_END => p.cursor = n - 1,
                VK_RETURN | VK_SPACE => done = Some(Some(p.cursor)),
                VK_ESCAPE | VK_TAB => done = Some(None),
                _ => {}
            }
        }
        if p.cursor != before {
            p.top = p.top.min(p.cursor).max((p.cursor + 1).saturating_sub(fit));
        }
        p.fresh = false;
        self.input.pressed = false;
        self.input.released = false;
        self.input.wheel = 0.0;
        if done.is_some() {
            self.preset(id((p.id, "shut")), 1.0);
        }
        match done {
            Some(Some(i)) => {
                self.popup_result = Some((p.id, i));
                self.closing = Some(p);
            }
            Some(None) => self.closing = Some(p),
            None => self.popup = Some(p),
        }
    }

    fn draw_popup(&mut self) {
        if let Some(p) = self.closing.take() {
            let a = self.go(id((p.id, "shut")), 0.0, motion::LEAVE);
            if a > 0.0 && self.popup.is_none() {
                self.popup_body(&p, a, 0.0);
                self.closing = Some(p);
            }
        }
        if let Some(p) = self.popup.take() {
            let a = self.go(id((p.id, "pop")), 1.0, motion::ENTER);
            let k = self.go(id((p.id, "rise")), 1.0, motion::RISE);
            self.popup_body(&p, a, 1.0 - k);
            self.popup = Some(p);
        }
    }

    fn popup_body(&mut self, p: &Popup, a: f32, low: f32) {
        let r = self.popup_rect(p);
        // 開いた所の側を軸に広げる
        let below = r.y >= p.at.y;
        let pose = low != 0.0 && !self.still;
        if pose {
            self.p.push_scale((r.x + r.w / 2.0, if below { r.y } else { r.bottom() }), 1.0 - 0.06 * low);
        }
        let t = std::mem::replace(&mut self.t, p.pal);
        // 濃い操作部の上では、下が透けないようにする
        self.t.panel.3 = 1.0;
        self.p.push_fade(a);
        self.p.shadow(r, ROUND + 4.0, 16.0, 0.28);
        self.p.fill(r, ROUND + 4.0, self.t.panel);
        self.p.stroke(r, ROUND + 4.0, self.t.line, 1.0);
        let fit = ((r.h - 8.0) / ITEM) as usize;
        for (i, s) in p.items.iter().enumerate().skip(p.top).take(fit) {
            let q = Rect::new(r.x + 4.0, r.y + 4.0 + (i - p.top) as f32 * ITEM, r.w - 8.0, ITEM);
            if i == p.cursor {
                self.p.fill(q, ROUND, self.t.control);
            }
            self.p.text(Rect::new(q.x + 10.0, q.y, q.w - 40.0, q.h), s, Font::new(13.5), self.t.ink);
            if i == p.selected {
                self.p.icon(Rect::new(q.right() - 28.0, q.y, 20.0, q.h), glyph::CHECK, 12.0, self.t.accent);
            }
        }
        if fit < p.items.len() {
            let track = r.h - 12.0;
            let th = track * fit as f32 / p.items.len() as f32;
            self.p.fill(Rect::new(r.right() - 6.0, r.y + 6.0 + track * p.top as f32 / p.items.len() as f32, 3.0, th), 1.5, self.t.press);
        }
        self.p.pop_fade(a);
        if pose {
            self.p.pop_pose();
        }
        self.t = t;
    }
}
