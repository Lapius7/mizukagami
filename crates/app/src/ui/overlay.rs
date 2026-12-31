//! 映像に重ねる画面。待機の案内、PIN、操作部、調整、計測、通知。

use super::kit::*;
use super::model::*;
use super::paint::*;
use super::scape::*;
use receiver_core::motion;
use super::deck::{arrange_icon, arrange_name, clock, item_name, stat_names, Deck, REC, WIDTH};
use receiver_core::layout::{wipe_at, Rect, MIN_KEEP, WIPE_MAX, WIPE_MIN};
use receiver_core::settings::{Action, ArrangeKey, Corner, Dock, Item, Settings, STATS};

pub struct Overlay {
    pub cmds: Vec<Cmd>,
    last_move: f64,
    last_at: (f32, f32),
    /// 3 つの手順の、見えている度合い。
    pub(super) steps: [f32; 3],
    pub(super) step: u32,
    pub(super) step_at: f64,
    drag: Option<Drag>,
    /// つかんで動かした、最近の場所と時刻。離したときの勢いを測る。
    trail: Vec<(f64, (f32, f32))>,
    press_at: Option<(f32, f32)>,
    phase: Option<Phase>,
    pub(super) phase_at: f64,
    /// 入れ替わる前の案内と、いまの案内を出し始めた時刻。
    pub(super) was: Option<Phase>,
    pub(super) text_at: f64,
    /// 案内が出終わっている。
    pub(super) risen: bool,
    pub(super) waves: Vec<Wave>,
    /// 引っ込むところの番号と時刻。
    sunk: Option<(String, f64)>,
    /// 映像が出る直前に見せていた待機画面を、薄くして消す。
    veil: Option<Phase>,
    /// 重ねた窓に出す物がある。
    pub visible: bool,
    /// 本体の窓に描く物がある。
    pub page_visible: bool,
    /// 操作パネルの場所。
    pub deck_at: Option<Rect>,
    /// 映像から待機画面へ移るところ。
    pub(super) from_live: bool,
    /// 小さく重ねた映像の行き先と、それが変わった時刻。
    seat: Option<Rect>,
    /// 直前まで映像を出していた。
    pub(super) landing: bool,
    seat_at: f64,
    /// 隠した映像を戻すボタンの場所(画素)。
    pocket: Option<Rect>,
    /// 録画ボタンの場所(画素)。
    pub rec_at: Option<Rect>,
    /// 映像を隠した時刻。ボタンが受け止める動きに使う。
    tucked: f64,
    /// 静止画を撮った時刻。
    flash: f64,
    /// 下のバーに、前の絵で並べていた物。
    cells: Vec<Id>,
    /// 切れていた映像が戻った時刻。
    back_at: [f64; 2],
    away: [bool; 2],
    /// 番号を求めている、別の端末の案内を出した時刻。
    guest_at: f64,
    guest: Option<String>,
    found: Option<Hint>,
}

#[derive(Clone, Copy)]
enum Drag {
    Wipe { dx: f32, dy: f32 },
    WipeSize { fx: f32, fy: f32, base: f32, size: f32 },
}

impl Overlay {
    pub fn new() -> Overlay {
        Overlay {
            cmds: vec![],
            last_move: -1e9,
            last_at: (0.0, 0.0),
            steps: [0.0; 3],
            step: 0,
            step_at: 0.0,
            drag: None,
            trail: vec![],
            press_at: None,
            phase: None,
            phase_at: 0.0,
            was: None,
            text_at: 0.0,
            risen: true,
            waves: vec![],
            sunk: None,
            veil: None,
            visible: false,
            page_visible: true,
            deck_at: None,
            from_live: false,
            seat: None,
            landing: false,
            seat_at: -1e9,
            pocket: None,
            rec_at: None,
            tucked: -1e9,
            flash: -1e9,
            cells: vec![],
            back_at: [-1e9; 2],
            away: [false; 2],
            guest_at: 0.0,
            guest: None,
            found: None,
        }
    }

    /// 待機画面は、窓の大きさに合わせて全体を拡大する。
    pub fn fill((w, h): (f32, f32)) -> f32 {
        (w / 1120.0).min(h / 630.0).clamp(1.0, 1.9)
    }
    /// 重ねた窓の拡大率。
    pub fn zoom(m: &Model, size: (f32, f32)) -> f32 {
        if m.phase == Phase::Live { 1.0 } else { Self::fill(size) }
    }
    /// 本体の窓の拡大率。待機画面が消え終わるまでは、待機画面に合わせる。
    pub fn page_zoom(&self, m: &Model, size: (f32, f32)) -> f32 {
        if m.phase == Phase::Live && self.veil.is_none() { 1.0 } else { Self::fill(size) }
    }

    /// 1 枚描く前に、場面と操作の状態を進める。
    pub fn begin(&mut self, ui: &Ui, m: &Model, now: f64) {
        let wave = |at: f64, text: bool, from: f32, to: f32, ink: f32| Wave { at, text, from, to, ink };
        if self.phase.as_ref() != Some(&m.phase) {
            let old = self.phase.replace(m.phase.clone());
            self.from_live = old == Some(Phase::Live);
            self.landing = self.from_live;
            self.veil = old.clone().filter(|_| m.phase == Phase::Live);
            self.was = old.clone().filter(|o| *o != Phase::Live && m.phase != Phase::Live);
            if let Some(Phase::Pin(p)) = &old {
                self.sunk = Some((p.clone(), now));
            }
            self.risen = old.is_none() || self.from_live || m.phase == Phase::Live;
            (self.phase_at, self.text_at) = (now, now);
            match &m.phase {
                Phase::Waiting => (self.step, self.step_at) = (0, now),
                // 番号が立ち上がる所から広がる
                Phase::Pin(_) if !ui.still => self.waves.push(wave(now + 180.0, true, 60.0, 520.0, 0.55)),
                // 映像が立ち上がる足元から、水面全体へ
                Phase::Live if self.veil.is_some() && !ui.still => {
                    for i in 0..3 {
                        self.waves.push(wave(now + 90.0 * i as f64, false, 60.0, 900.0, 0.75 - 0.2 * i as f32));
                    }
                }
                _ => {}
            }
        }
        if m.hint == Some(Hint::Found) && self.found != m.hint && !ui.still {
            // 見つけられた。端末の足元に、波が 1 つ立つ
            self.waves.push(wave(now, false, 40.0, 330.0, 0.6));
        }
        self.found = m.hint;
        if m.pin != self.guest {
            self.guest = m.pin.clone();
            self.guest_at = now;
        }
        for i in 0..2 {
            let on = m.feeds[i].as_ref().is_some_and(|f| f.away.is_some());
            if std::mem::replace(&mut self.away[i], on) && !on {
                self.back_at[i] = now;
            }
        }
        let moved = ui.input.at != self.last_at;
        if (moved && ui.input.inside) || ui.input.pressed || ui.ring {
            self.last_move = now;
        }
        self.last_at = ui.input.at;
    }

    /// 待機画面を、映像の下に敷いている。
    pub fn under(&self, m: &Model) -> bool {
        m.phase != Phase::Live || self.veil.is_some() || self.phase.as_ref().is_some_and(|p| *p != m.phase)
    }

    /// 本体の窓に、いま描く物があるか。ここに描いた物は、画面共有とスクリーンショットに写る。
    pub fn page_wanted(&self, m: &Model) -> bool {
        self.under(m) || m.stats && m.stats_shared
    }

    /// 本体の窓に描く物。次に描くべき時刻を返す(`None` は、何か起きるまで描かなくてよい)。
    pub fn page(&mut self, ui: &mut Ui, m: &Model, paper: &Palette) -> Option<f64> {
        let now = ui.now;
        let mut next: Option<f64> = None;
        let mut shown = false;
        ui.t = *paper;
        if m.phase == Phase::Live {
            if let Some(v) = self.veil.clone() {
                let a = if ui.still { 0.0 } else { 1.0 - motion::VEIL.after((now - self.phase_at) as f32) };
                if a > 0.0 {
                    self.sketch(ui, m, &v);
                    ui.p.push_fade(a);
                    self.welcome(ui, m, &v);
                    ui.p.pop_fade(a);
                    ui.busy = true;
                    shown = true;
                } else {
                    self.veil = None;
                    self.waves.clear();
                    ui.busy = true;
                }
            } else if m.stats && m.stats_shared {
                ui.t = OVER;
                let w = ui.p.dips().0;
                self.stats(ui, m, 0.0, w);
                shown = true;
            }
        } else {
            self.sketch(ui, m, &m.phase.clone());
            let a = if self.from_live && !ui.still { motion::VEIL.after((now - self.phase_at) as f32) } else { 1.0 };
            if a < 1.0 {
                ui.p.push_fade(a);
                self.welcome(ui, m, &m.phase.clone());
                ui.p.pop_fade(a);
                ui.busy = true;
            } else {
                self.from_live = false;
                self.welcome(ui, m, &m.phase.clone());
            }
            if m.phase == Phase::Waiting && self.step < STEPS && !ui.still {
                if now >= self.step_at + STEP {
                    self.step += 1;
                    self.step_at = now;
                    ui.busy = true;
                }
                let swipe = self.step % 3 == 0 && now < self.step_at + SWIPE && ui.p.dips().0 >= 440.0;
                next = Some(if swipe { now + 16.0 } else { self.step_at + STEP });
            }
            shown = true;
        }
        self.page_visible = shown;
        self.after(ui, next)
    }

    /// 重ねた窓に描く物。取り込みから外してあるので、画面共有には写らない。
    pub fn over(&mut self, ui: &mut Ui, m: &Model, deck: &mut Deck, set: &mut Settings) -> Option<f64> {
        let mut next: Option<f64> = None;
        let mut at = |t: f64| next = Some(next.map_or(t, |n: f64| n.min(t)));
        let mut shown = false;
        if m.phase == Phase::Live {
            ui.t = OVER;
            self.sunk = None;
            shown |= self.live(ui, m, deck, set, &mut at);
        } else {
            // 番号と端末の名前だけは、待機画面の上でも別の窓に描く
            ui.t = if m.dark { DARK } else { LIGHT };
            let s = scape(ui.p.dips(), m.pad);
            let ink = ui.t.ink;
            if let Phase::Pin(p) = &m.phase {
                self.digits(ui, p, &s, ink, (ui.now - self.phase_at) as f32 - 120.0, 0.0);
                shown = true;
            } else if let Some((p, t)) = self.sunk.clone() {
                let k = motion::LEAVE.after((ui.now - t) as f32);
                if k < 1.0 && !ui.still {
                    self.digits(ui, &p, &s, ink, 1e4, k);
                    ui.busy = true;
                    shown = true;
                } else {
                    self.sunk = None;
                }
            }
            // 映像が端末へ戻り終わるまでは、上に重ねない
            let wait = if self.landing && !ui.still { self.phase_at + motion::LANDED as f64 } else { 0.0 };
            if ui.now < wait {
                at(wait);
            }
            let on = m.phase == Phase::Waiting && m.recent.is_some() && s.form == Form::Wide && ui.now >= wait;
            let k = id("recent");
            if !ui.known(k) {
                ui.preset(k, 0.0);
            }
            let a = ui.go(k, on as u8 as f32, if on { motion::ENTER } else { motion::LEAVE });
            self.recent(ui, m, &s, a);
            shown |= a > 0.0;
        }
        shown |= self.toasts(ui, m, &mut at);
        self.visible = shown;
        self.after(ui, next)
    }

    fn after(&mut self, ui: &mut Ui, next: Option<f64>) -> Option<f64> {
        if ui.busy {
            // 動きは毎秒 120 回まで
            return Some(ui.now + 8.0);
        }
        [next, ui.again].into_iter().flatten().reduce(f64::min)
    }

    // ---- 窓の操作 ----

    /// 窓の操作。待機中は常に、受信中は操作部と一緒に見せる。
    pub(super) fn chrome(&mut self, ui: &mut Ui, m: &Model, w: f32, page: bool) {
        let k = |a: Action| if m.key(a).is_empty() { String::new() } else { format!("  {}", m.key(a)) };
        let mut x = w - 8.0;
        let mut put = |ui: &mut Ui, key: &str, g: u16, tip: String, wide: f32| {
            x -= wide;
            ui.icon_sized(key, Rect::new(x, 8.0, wide, 32.0), g, if g >= 0xE8BB && g <= 0xE923 && g != glyph::FOLDER && g != glyph::SETTINGS { 10.0 } else { 15.0 }, &tip, false)
        };
        if !m.full && !(m.frameless && !page) {
            if put(ui, "close", glyph::CLOSE, m.w.t("閉じる", "Close").into(), 40.0) {
                self.cmds.push(Cmd::Close);
            }
            let (g, s) = if m.maximized { (glyph::RESTORE, m.w.t("元の大きさに戻す", "Restore")) } else { (glyph::MAX, m.w.t("最大化", "Maximize")) };
            if w > 420.0 && put(ui, "max", g, s.into(), 40.0) {
                self.cmds.push(Cmd::Maximize);
            }
            if put(ui, "min", glyph::MIN, m.w.t("最小化", "Minimize").into(), 40.0) {
                self.cmds.push(Cmd::Minimize);
            }
        }
        if page {
            if put(ui, "settings", glyph::SETTINGS, m.w.t("設定", "Settings").to_string() + &k(Action::Settings), 40.0) {
                self.cmds.push(Cmd::Do(Action::Settings));
            }
        }
    }

    // ---- 受信中 ----

    fn live(&mut self, ui: &mut Ui, m: &Model, deck: &mut Deck, set: &mut Settings, at: &mut impl FnMut(f64)) -> bool {
        let (w, h) = ui.p.dips();
        let scale = ui.p.scale;
        let mut shown = false;
        let idle = ui.now - self.last_move;
        let hide = m.hide_after as f64 * 1000.0;
        // 欄の横に映像を置けない窓では、欄を全面に出す
        let deck_w = if !m.deck { 0.0 } else if w < WIDTH + 200.0 { w } else { WIDTH };
        let left = set.dock == Dock::Left;
        let (px0, vx0) = if left { (0.0, deck_w) } else { (w - deck_w, 0.0) };
        let panel = Rect::new(px0, 0.0, deck_w, h);
        self.deck_at = m.deck.then_some(panel);
        let on_deck = m.deck && panel.contains(ui.input.at.0, ui.input.at.1);
        let hold = self.drag.is_some() || ui.popup.is_some() && !on_deck;
        let on = ui.input.inside && idle < hide && !on_deck || hold || ui.ring && idle < 6000.0;
        if on && !hold {
            at(self.last_move + if ui.ring { 6000.0 } else { hide } + 1.0);
        }
        let a = ui.go(id("bar"), on as u8 as f32, if on { motion::ENTER } else { motion::LEAVE });

        // 副画面の枠と操作
        let seat = m.feeds[1].as_ref().and_then(|f| f.rect);
        if seat != self.seat {
            self.seat = seat;
            self.seat_at = if self.drag.is_some() { -1e9 } else { ui.now };
        }
        if a > 0.0 && m.arrange == ArrangeKey::Wipe && m.two() && !m.wipe.hidden {
            if let Some(px) = m.feeds[1].as_ref().and_then(|f| f.rect) {
                let r = Rect::new(px.x / scale, px.y / scale, px.w / scale, px.h / scale);
                // 映像が着くまでは、枠だけを先に出さない
                let k = if ui.still || !set.video_motion || self.drag.is_some() { 1.0 } else { motion::ENTER.after((ui.now - self.seat_at - 300.0) as f32) };
                ui.busy |= k < 1.0;
                ui.p.push_fade(a * k);
                self.wipe(ui, m, r, (w * scale, h * scale));
                ui.p.pop_fade(a * k);
            }
        }
        if let Some(q) = m.panel.and_then(|i| m.feeds[i].as_ref()?.rect).filter(|_| m.two() && deck_w < w && a > 0.0) {
            // どちらの映像を直しているか
            ui.p.stroke(Rect::new(q.x / scale, q.y / scale, q.w / scale, q.h / scale).inset(1.0), 0.0, ui.t.accent.a(a), 2.0);
        }
        for i in 0..2 {
            let Some(f) = m.feeds[i].as_ref() else { continue };
            let a = ui.go(id(("away", i)), f.away.is_some() as u8 as f32, motion::ENTER);
            let Some(q) = f.rect.map(|q| Rect::new(q.x / scale, q.y / scale, q.w / scale, q.h / scale)) else { continue };
            if a > 0.0 {
                shown = true;
                ui.p.push_fade(a);
                self.away(ui, m, i, f.away.unwrap_or(0.0), q, a);
                ui.p.pop_fade(a);
            }
            // 戻った。水面が晴れるように、輪が 1 つ広がって消える
            let k = motion::RIPPLE.after((ui.now - self.back_at[i]) as f32 * 1.4);
            if k < 1.0 && !ui.still {
                (shown, ui.busy) = (true, true);
                let (cx, cy) = (q.x + q.w / 2.0, self.foot(q, h) - 20.0);
                ui.p.clip(q, || {
                    for j in 0..2 {
                        let k = (k - 0.12 * j as f32).max(0.0) / (1.0 - 0.12 * j as f32);
                        if k > 0.0 {
                            ui.p.ring(cx, cy, 20.0 + q.w.max(q.h) * 0.75 * k, ui.t.accent.a((1.0 - k) * 0.55), 2.0 + 4.0 * k);
                        }
                    }
                });
            }
        }
        if let Some(p) = &m.pin {
            shown = true;
            self.guest(ui, m, p, vx0, w - deck_w);
        }
        if m.stats && !m.stats_shared {
            self.stats(ui, m, vx0, w - deck_w);
            shown = true;
        }
        if a > 0.0 {
            shown = true;
            // 下のバーは下から、窓のボタンは上から寄る。どちらの端の物かが分かる
            let low = if on { (1.0 - ui.go(id("bar-y"), 1.0, motion::RISE)) * 14.0 } else { ui.go(id("bar-y"), 0.0, motion::LEAVE); 0.0 };
            ui.p.push_fade(a);
            let bw = if m.full || m.frameless { 0.0 } else if w > 420.0 { 120.0 } else { 80.0 };
            if bw > 0.0 && (deck_w == 0.0 || left && deck_w < w) {
                ui.p.push_shift(0.0, -low * 0.5);
                ui.float(Rect::new(w - bw - 14.0, 2.0, bw + 12.0, 44.0));
                self.chrome(ui, m, w, false);
                ui.p.pop_pose();
            }
            if deck_w < w {
                ui.p.push_shift(0.0, low);
                self.bar(ui, m, vx0, w - deck_w, h);
                ui.p.pop_pose();
            }
            ui.p.pop_fade(a);
        } else {
            self.cells.clear();
        }
        // 撮った瞬間に、映像の上だけを短く明るくする
        let k = motion::FLASH.after((ui.now - self.flash) as f32);
        if k < 1.0 {
            (shown, ui.busy) = (true, true);
            for q in m.feeds.iter().flatten().filter_map(|f| f.rect) {
                ui.p.fill(Rect::new(q.x / scale, q.y / scale, q.w / scale, q.h / scale), 0.0, Color(1.0, 1.0, 1.0, (1.0 - k) * if ui.still { 0.10 } else { 0.22 }));
            }
        }
        // 窓の中のパネルは、置いてある側の端から出入りする
        let k = ui.go(id("deck-in"), m.deck as u8 as f32, if m.deck { motion::TURN } else { motion::LEAVE });
        if m.deck || k > 0.0 {
            shown = true;
            let panel = if m.deck { panel } else {
                let pw = if w < WIDTH + 200.0 { w } else { WIDTH };
                Rect::new(if left { 0.0 } else { w - pw }, 0.0, pw, h)
            };
            let input = (!m.deck).then(|| std::mem::take(&mut ui.input));
            let away = if ui.still { 0.0 } else { (1.0 - k) * panel.w * if left { -1.0 } else { 1.0 } };
            ui.p.push_shift(away, 0.0);
            ui.p.push_fade(if ui.still { k } else { 1.0 });
            let pal = std::mem::replace(&mut ui.t, if m.dark { DARK } else { LIGHT });
            if ui.input.pressed && ui.over(&panel) {
                self.press_at = None;
            }
            deck.draw(ui, m, set, panel, &mut self.cmds);
            ui.t = pal;
            ui.p.pop_fade(if ui.still { k } else { 1.0 });
            ui.p.pop_pose();
            if let Some(i) = input {
                ui.input = i;
            }
        }
        // ワイプや操作部に触れていなければ、窓を動かす・全画面にする
        if self.drag.is_none() && ui.active == 0 && ui.popup.is_none() {
            let free = !on_deck;
            let under = m.feeds.iter().rposition(|f| f.as_ref().and_then(|f| f.rect).is_some_and(|r| r.contains(ui.input.at.0 * scale, ui.input.at.1 * scale)));
            if ui.input.double && free {
                self.cmds.push(Cmd::Do(Action::Fullscreen));
            } else if ui.input.right && free {
                self.cmds.push(Cmd::Look(under.unwrap_or(0)));
            } else if ui.input.pressed && free && m.panel.is_some() && under.is_some() && under != m.panel {
                // 開いている間は、映像を押すとそちらに切り替わる
                self.cmds.push(Cmd::Look(under.unwrap_or(0)));
            }
        }
        if ui.key(VK_ESCAPE) {
            if m.deck {
                self.cmds.push(Cmd::Deck(false));
            } else if m.full {
                self.cmds.push(Cmd::Do(Action::Fullscreen));
            }
        }
        shown
    }

    /// 映像の下端で、案内を置ける高さ。下のバーには重ねない。
    fn foot(&self, r: Rect, h: f32) -> f32 {
        let low = (h - 78.0).min(r.bottom() - 14.0);
        if low < r.y + 60.0 { r.bottom() - 8.0 } else { low }
    }

    /// 切れた映像の下端に出す案内。こちらからはつなげないので、端末ですることだけを書く。
    fn away(&self, ui: &mut Ui, m: &Model, i: usize, secs: f32, r: Rect, a: f32) {
        let f = Font::new(13.0).weight(600);
        let g = Font::new(12.5);
        let wide = |ui: &Ui, s: &str, f: Font| ui.p.measure(s, f, 2000.0).0;
        let head = m.w.t("つなぎ直しを待っています", "Waiting to reconnect");
        let room = r.w - 16.0;
        let head = if wide(ui, head, f) + 50.0 <= room { head } else { m.w.t("接続待ち", "Waiting") };
        let how = m.w.t("端末の「画面ミラーリング」から選ぶと続きます", "Choose this PC in Screen Mirroring to resume");
        let (hw, gw) = (wide(ui, head, f), wide(ui, how, g));
        // 広ければ 1 行に続け、狭ければ 2 行にする。どちらも入らなければ、見出しだけにする
        let row = hw + gw + 72.0 <= room;
        let two = !row && gw + 50.0 <= room;
        let k = ui.go(id(("away-how", i)), (secs >= 5.0 && (row || two)) as u8 as f32, motion::PLACE).clamp(0.0, 1.0);
        let w = hw + 48.0 + if row { (gw + 18.0) * k } else if two { (gw - hw).max(0.0) * k } else { 0.0 };
        let h = 36.0 + if two { 22.0 * k } else { 0.0 };
        let q = Rect::new(r.x + (r.w - w) / 2.0, self.foot(r, ui.p.dips().1) - h + (1.0 - a) * 8.0, w, h);
        ui.p.fill(q, FLOAT, ui.t.paper);
        ui.p.stroke(q, FLOAT, ui.t.line, 1.0);
        ui.p.clip(q, || {
            // 待っている間は、小さな点がゆっくり明滅する
            let on = if ui.still { 1.0 } else { 0.5 + 0.5 * ((ui.now / 1000.0 * std::f64::consts::PI).cos() as f32) };
            ui.p.circle(q.x + 18.0, q.y + 18.0, 3.5, ui.t.accent.a(0.35 + 0.65 * on));
            ui.p.text(Rect::new(q.x + 32.0, q.y, hw + 4.0, 36.0), head, f, ui.t.ink);
            if k > 0.0 {
                let c = ui.t.soft.a(k);
                let at = if row { Rect::new(q.x + 32.0 + hw + 18.0, q.y, gw + 4.0, 36.0) } else { Rect::new(q.x + 32.0, q.y + 29.0, gw + 4.0, 22.0) };
                ui.p.text(at, how, g, c);
            }
        });
        if !ui.still {
            let n = ui.now + 66.0;
            ui.again = Some(ui.again.map_or(n, |a: f64| a.min(n)));
        }
    }

    /// 映している間に、別の端末が番号を求めたとき。
    fn guest(&mut self, ui: &mut Ui, m: &Model, pin: &str, x0: f32, w: f32) {
        let age = (ui.now - self.guest_at) as f32;
        let (a, y) = if ui.still { (1.0, 0.0) } else { (motion::ENTER.after(age), (1.0 - motion::RISE.after(age)) * -14.0) };
        ui.busy |= !ui.still && age < 1200.0;
        let bw = 300.0f32.min(w - 24.0);
        let r = Rect::new(x0 + ((w - bw) / 2.0).round(), 60.0 + y, bw, 164.0);
        ui.p.push_fade(a);
        ui.p.shadow(r, FLOAT, 12.0, 0.3);
        ui.p.fill(r, FLOAT, rgb(0x16201F));
        ui.p.stroke(r, FLOAT, ui.t.line, 1.0);
        if ui.input.pressed && ui.over(&r) {
            self.press_at = None;
        }
        ui.p.text(Rect::new(r.x + 20.0, r.y + 14.0, bw - 40.0, 24.0), m.w.t("つなぐ端末に入力する番号", "Enter this code on the new device"), Font::new(13.0), ui.t.soft);
        let f = Font::new(56.0).weight(600).tabular();
        let line = r.y + 108.0;
        ui.p.clip(Rect::new(r.x, r.y + 34.0, r.w, line - r.y - 34.0), || {
            for (i, c) in pin.chars().enumerate() {
                let k = if ui.still { 1.0 } else { motion::RISE.after(age - 80.0 - motion::BEAT * i as f32) };
                ui.p.text(Rect::new(r.x + 18.0 + i as f32 * 42.0, r.y + 32.0 + (1.0 - k) * 60.0, 60.0, f.line()), &c.to_string(), f, ui.t.ink);
            }
        });
        if ui.button("cancel-guest", Rect::new(r.x + 20.0, r.y + 116.0, 104.0, 32.0), m.w.t("キャンセル", "Cancel"), Look::Plain) {
            self.cmds.push(Cmd::CancelPin);
        }
        ui.p.pop_fade(a);
    }

    /// 映像の何もない所を押したまま動かしたら、窓を動かす。
    pub fn drag_window(&mut self, ui: &Ui, m: &Model, busy: bool) {
        if !ui.input.down {
            self.press_at = None;
        }
        if ui.input.pressed && !busy && self.drag.is_none() && ui.popup.is_none() {
            self.press_at = Some(ui.input.at);
        }
        if let Some(p) = self.press_at {
            let d = (ui.input.at.0 - p.0).abs().max((ui.input.at.1 - p.1).abs());
            if ui.input.down && d > 3.0 && !m.full {
                self.press_at = None;
                self.cmds.push(Cmd::Drag);
            }
        }
    }

    fn bar(&mut self, ui: &mut Ui, m: &Model, x0: f32, w: f32, h: f32) {
        let Some(f) = &m.feeds[0] else { return };
        let words = m.w;
        let k = |a: Action| if m.key(a).is_empty() { String::new() } else { format!("  {}", m.key(a)) };
        let two = m.two();
        let chip = Font::new(13.0).weight(500);
        // 出していない 2 台目を戻す入口
        let unseen = m.unseen().map(|f| format!("{}{}", f.name, words.t(" を出す", ": show")));
        let chip_w = unseen.as_ref().map_or(0.0, |s| ui.p.measure(s, chip, 180.0).0.min(180.0) + 42.0).ceil();
        let wide = |i: Item| match i {
            Item::Volume => 104.0,
            Item::Arrange => 162.0,
            Item::Record if m.rec.is_some() => 92.0,
            _ => 40.0,
        };
        let mut list: Vec<Item> = m.bar.iter().copied().filter(|i| two || !matches!(i, Item::Arrange | Item::Swap)).collect();
        if m.rec.is_some() && !list.contains(&Item::Record) {
            // 録画中は、止める入口を必ず見せる
            list.insert(0, Item::Record);
        }
        if !list.contains(&Item::Deck) {
            list.push(Item::Deck);
        }
        let room = w - 24.0 - PAD * 2.0 - chip_w;
        let all = list.iter().map(|i| wide(*i)).sum::<f32>() <= room;
        // 狭い窓では、大事なものから順に残す。入りきらない操作は「その他」にまとめ、画面から行えない操作を作らない
        let rank = |i: Item| match i {
            Item::Record if m.rec.is_some() => 0,
            Item::Full => 1,
            Item::Deck => 2,
            Item::Mute => 3,
            Item::Shot => 4,
            Item::Record => 5,
            Item::Volume | Item::Arrange => 20,
            _ => 10,
        };
        let mut order = list.clone();
        order.sort_by_key(|i| rank(*i));
        let mut left = if all { f32::MAX } else { room - 40.0 };
        let keep: Vec<Item> = order.into_iter().filter(|i| { let ok = wide(*i) <= left; if ok { left -= wide(*i); } ok }).collect();
        let rest: Vec<Item> = list.iter().copied().filter(|i| !keep.contains(i) && *i != Item::Volume).collect();
        list.retain(|i| keep.contains(i));
        let total = PAD * 2.0 + chip_w + list.iter().map(|i| wide(*i)).sum::<f32>() + if rest.is_empty() { 0.0 } else { 40.0 };
        // 幅も並びも、いまの場所から動かす。増えた物は濃くなりながら入る
        let mid = x0 + w / 2.0;
        let fresh = self.cells.is_empty();
        let old = std::mem::take(&mut self.cells);
        let tw = ui.go(id("bar-w"), total, motion::SHUFFLE);
        if fresh {
            ui.preset(id("bar-w"), total);
        }
        let tw = if fresh { total } else { tw };
        let r = Rect::new((mid - tw / 2.0).round(), h - 64.0, tw.round(), 48.0);
        ui.float(r);
        if ui.input.pressed && ui.over(&r) {
            // 部品の隙間を押しても、窓は動かさない
            self.press_at = None;
        }
        let mut x = PAD - total / 2.0;
        let cells = &mut self.cells;
        let mut cell = |ui: &mut Ui, key: Id, cw: f32| {
            let (kx, ka) = (id((key, "x")), id((key, "a")));
            cells.push(key);
            if fresh || !old.contains(&key) {
                ui.preset(kx, x);
                ui.preset(ka, if fresh { 1.0 } else { 0.0 });
            }
            let at = ui.go(kx, x, motion::SHUFFLE);
            let a = ui.go(ka, 1.0, motion::ENTER);
            x += cw;
            (Rect::new((mid + at).round(), r.y + PAD, cw, 36.0), a)
        };
        self.pocket = None;
        if let Some(s) = &unseen {
            let (q, a) = cell(ui, id("unseen"), chip_w);
            let q = Rect::new(q.x + 2.0, q.y, q.w - 4.0, q.h);
            self.pocket = Some(Rect::new(q.x * ui.p.scale, q.y * ui.p.scale, q.w * ui.p.scale, q.h * ui.p.scale));
            // 隠した映像が入ってくる頃に、ボタンが受け止めて少し弾む
            let since = ui.now - self.tucked;
            let hit = (230.0..300.0).contains(&since);
            if since < 300.0 {
                ui.busy = true;
            }
            let bump = ui.go(id("catch"), hit as u8 as f32, if hit { motion::PRESS } else { motion::RELEASE });
            ui.p.push_fade(a);
            ui.p.push_scale((q.x + q.w / 2.0, q.y + q.h / 2.0), if ui.still { 1.0 } else { 1.0 + 0.07 * bump });
            if ui.icon_button("unseen", q, 0, &(words.t("隠している映像を画面に戻す", "Bring the hidden screen back").to_string() + &k(Action::HideWipe)), true) {
                self.cmds.push(Cmd::ShowSub);
            }
            ui.p.icon(Rect::new(q.x + 8.0, q.y, 18.0, q.h), glyph::SHOW, 15.0, ui.t.accent);
            ui.p.text(Rect::new(q.x + 32.0, q.y, q.w - 38.0, q.h), s, chip, ui.t.ink);
            ui.p.pop_pose();
            ui.p.pop_fade(a);
        }
        self.rec_at = None;
        for i in list {
            let (q, a) = cell(ui, id(("cell", i as u32)), wide(i));
            ui.p.push_fade(a);
            let tip = Self::item_tip(m, i) + &item_action(i).map_or(String::new(), k);
            match i {
                Item::Volume => {
                    if let Some(v) = ui.slider("volume", Rect::new(q.x, q.y, 96.0, q.h), if f.muted { 0.0 } else { f.volume }, 0.05) {
                        self.cmds.push(Cmd::Volume(0, v));
                    }
                }
                Item::Arrange => {
                    for (j, a) in ArrangeKey::ALL.iter().enumerate() {
                        let b = Rect::new(q.x + 1.0 + 40.0 * j as f32, q.y, 38.0, q.h);
                        let on = m.arrange == *a;
                        if ui.icon_button(("arr", j), b, 0, arrange_name(*a, words), on) {
                            self.cmds.push(Cmd::Arrange(*a));
                        }
                        arrange_icon(&ui.p, *a, Rect::new(b.x + 9.0, b.y + 11.0, 20.0, 14.0), if on { ui.t.accent } else { ui.t.ink });
                    }
                }
                Item::Profile => {
                    let mut names: Vec<String> = m.profiles.iter().map(|p| p.1.clone()).collect();
                    names.push(words.t("いまの状態を保存", "Save the current state").into());
                    names.push(words.t("一覧を開く", "Open the list").into());
                    let sel = m.profiles.iter().position(|p| p.0 == m.profile).unwrap_or(usize::MAX);
                    if let Some(n) = ui.menu_at("profile", q, glyph::LIST, &tip, &names, sel) {
                        self.cmds.push(match m.profiles.get(n) {
                            Some(p) => Cmd::Pro(Pro::Use(p.0)),
                            None if n == m.profiles.len() => Cmd::Pro(Pro::New),
                            None => Cmd::Tab(receiver_core::settings::Tab::Profiles),
                        });
                    }
                }
                Item::Record => {
                    // 録画を始めると、点が四角(止める印)に変わりながら、横に時間が開く
                    let k = ui.go(id("rec-open"), m.rec.is_some() as u8 as f32, motion::SELECT);
                    let kt = ui.go(id("rec-time"), m.rec.is_some() as u8 as f32, motion::ENTER);
                    let q = Rect::new(q.x, q.y, 40.0 + 52.0 * k.clamp(0.0, 1.0), q.h);
                    if ui.icon_button("rec", q, 0, &tip, false) {
                        self.cmds.push(Cmd::Do(Action::Record));
                    }
                    let (cx, cy) = (q.x + 20.0, q.y + q.h / 2.0);
                    self.rec_at = Some(Rect::new((cx - 6.0) * ui.p.scale, (cy - 6.0) * ui.p.scale, 12.0 * ui.p.scale, 12.0 * ui.p.scale));
                    super::deck::rec_mark(ui, cx, cy, k, m.rec.is_some_and(|r| r.paused));
                    if let Some(rec) = m.rec {
                        let s = if rec.waiting { words.t("準備中", "Ready…").to_string() } else { clock(rec.secs) };
                        ui.p.text(Rect::new(q.x + 34.0, q.y, 54.0, q.h), &s, Font::new(13.0).weight(600).tabular(), if rec.paused { ui.t.soft } else { ui.t.ink }.a(kt));
                    }
                }
                _ => {
                    let g = match i {
                        Item::Mute if f.muted => glyph::MUTE,
                        Item::Full if m.full => glyph::UNFULL,
                        _ => super::deck::item_icon(i),
                    };
                    let on = match i {
                        Item::Top => m.topmost,
                        Item::Stats => m.stats,
                        Item::Deck => m.deck_open,
                        Item::Mini => m.mini,
                        Item::Camera => f.camera && !two,
                        _ => false,
                    };
                    if ui.icon_button(("bar", i as u32), q, g, &tip, on) {
                        self.cmds.push(item_cmd(m, i));
                    }
                }
            }
            ui.p.pop_fade(a);
        }
        if !rest.is_empty() {
            let mut list: Vec<(String, Cmd)> = vec![];
            for i in rest {
                match i {
                    Item::Arrange => {
                        for a in ArrangeKey::ALL.iter().filter(|a| **a != m.arrange) {
                            list.push((arrange_name(*a, words).into(), Cmd::Arrange(*a)));
                        }
                    }
                    _ => list.push((Self::item_tip(m, i) + &item_action(i).map_or(String::new(), k), item_cmd(m, i))),
                }
            }
            let names: Vec<String> = list.iter().map(|l| l.0.clone()).collect();
            let q = cell(ui, id("cell-more"), 40.0).0;
            if let Some(i) = ui.menu("more", q, glyph::MORE, words.t("その他", "More"), &names) {
                self.cmds.extend(list.into_iter().nth(i).map(|l| l.1));
            }
        }
        // 操作部を出したときだけ見せる、控えめな案内。音のない場面とは区別できないので、言い切らない
        if m.feeds.iter().flatten().any(|f| f.quiet && !f.muted) && !m.toasts.iter().any(|t| matches!(t.action, Some((_, Cmd::Again(_))))) {
            let f = Font::new(12.5).weight(500);
            let (long, short) = (words.t("端末から音が届いていません。鳴るはずの場面なら、つなぎ直すと戻ります", "No sound from the device. If there should be some, reconnect"), words.t("音が届いていません", "No sound"));
            let s = if ui.p.measure(long, f, 2000.0).0 + 64.0 <= w { long } else { short };
            let bw = (ui.p.measure(s, f, 2000.0).0 + 44.0).ceil();
            let q = Rect::new(x0 + ((w - bw) / 2.0).round(), r.y - 40.0, bw, 32.0);
            ui.float(q);
            ui.p.icon(Rect::new(q.x + 10.0, q.y, 16.0, q.h), glyph::MUTE, 13.0, ui.t.accent);
            ui.p.text(Rect::new(q.x + 32.0, q.y, bw - 36.0, q.h), s, f, ui.t.ink);
        }
    }

    /// いまの状態に合わせた、操作の名前。
    fn item_tip(m: &Model, i: Item) -> String {
        let w = m.w;
        match i {
            Item::Mute if m.feeds[0].as_ref().is_some_and(|f| f.muted) => w.t("音を出す", "Unmute"),
            Item::Record if m.rec.is_some() => w.t("録画を止める", "Stop recording"),
            Item::Replay if m.replay.is_none() => w.t("直前を保存(オフ)", "Save replay (off)"),
            Item::Top if m.topmost => w.t("手前に置くのをやめる", "Stop keeping on top"),
            Item::Stats if m.stats => w.t("計測を隠す", "Hide statistics"),
            Item::Mini if m.mini => w.t("元の大きさに戻す", "Leave the mini window"),
            Item::Full if m.full => w.t("全画面をやめる", "Exit full screen"),
            _ => item_name(i, w),
        }
        .to_string()
    }

    fn wipe(&mut self, ui: &mut Ui, m: &Model, r: Rect, (cw, ch): (f32, f32)) {
        let scale = ui.p.scale;
        let over = ui.over(&Rect::new(r.x - 8.0, r.y - 8.0, r.w + 16.0, r.h + 16.0));
        let moving = matches!(self.drag, Some(Drag::Wipe { .. } | Drag::WipeSize { .. }));
        let a = ui.go(id("wipe"), (over || moving) as u8 as f32, motion::TINT);
        let (ax, ay) = ui.input.at;
        // 角から大きさ、内側から位置
        let corners = [(r.x, r.y, 1.0, 1.0), (r.right(), r.y, 0.0, 1.0), (r.x, r.bottom(), 1.0, 0.0), (r.right(), r.bottom(), 0.0, 0.0)];
        let near_at = corners.iter().position(|c| (c.0 - ax).abs() < 12.0 && (c.1 - ay).abs() < 12.0);
        let mut buttons = vec![];
        // 狭いときは、ほかの場所からも行える操作から省く
        let shown: &[&str] = match ((r.w - 14.0) / 34.0) as i32 {
            ..=2 => &["crop", "hide"],
            3 => &["swap", "crop", "hide"],
            4 => &["swap", "camera", "crop", "hide"],
            _ => &["mute", "swap", "camera", "crop", "hide"],
        };
        if r.w > 96.0 && r.h > 60.0 {
            let bw = shown.len() as f32 * 34.0 + PAD * 2.0;
            buttons.push(Rect::new(r.x + (r.w - bw) / 2.0, r.y + 8.0, bw, 30.0 + PAD * 2.0));
        }
        let on_buttons = buttons.iter().any(|b| ui.over(b));
        if let Some(i) = near_at.filter(|_| over && !on_buttons) {
            ui.cursor = if i == 0 || i == 3 { Cursor::SizeNWSE } else { Cursor::SizeNESW };
            if ui.input.pressed {
                let c = corners[i];
                let fx = r.x + r.w * c.2;
                let fy = r.y + r.h * c.3;
                self.drag = Some(Drag::WipeSize { fx, fy, base: ((ax - fx).powi(2) + (ay - fy).powi(2)).sqrt().max(1.0), size: m.wipe.size });
                ui.active = id("wipe-drag");
            }
        } else if over && !on_buttons && r.contains(ax, ay) {
            ui.cursor = Cursor::Move;
            if ui.input.pressed {
                self.drag = Some(Drag::Wipe { dx: ax - r.x, dy: ay - r.y });
                self.trail.clear();
                ui.active = id("wipe-drag");
            }
        }
        match self.drag {
            Some(Drag::Wipe { dx, dy }) => {
                ui.cursor = Cursor::Move;
                self.trail.retain(|t| ui.now - t.0 < 90.0);
                self.trail.push((ui.now, (ax, ay)));
                let w = wipe_at(cw, ch, r.w, r.h, &m.wipe, (ax - dx) * scale, (ay - dy) * scale);
                if w != m.wipe {
                    self.cmds.push(Cmd::Wipe(w));
                }
            }
            Some(Drag::WipeSize { fx, fy, base, size }) => {
                let d = ((ax - fx).powi(2) + (ay - fy).powi(2)).sqrt();
                let size = (size * d / base).clamp(WIPE_MIN, WIPE_MAX);
                // 反対側の角を動かさない
                let mut w = m.wipe;
                let g = size / m.wipe.size;
                w.size = size;
                let x = if fx > r.x + r.w / 2.0 { fx - r.w * g } else { fx };
                let y = if fy > r.y + r.h / 2.0 { fy - r.h * g } else { fy };
                let w = wipe_at(cw, ch, r.w, r.h, &w, x * scale, y * scale);
                self.cmds.push(Cmd::Wipe(w));
            }
            _ => {}
        }
        if moving && !ui.input.down {
            let v = match (self.drag.take(), self.trail.first()) {
                (Some(Drag::Wipe { .. }), Some((t, p))) if ui.now - t > 8.0 => [(ax - p.0) * scale, (ay - p.1) * scale].map(|d| d / ((ui.now - t) / 1000.0) as f32),
                _ => [0.0; 2],
            };
            self.cmds.push(Cmd::WipeDone(v));
        }
        // 吸い付く所に近づいたら、収まる場所を輪郭で見せる
        let aim = m.wipe.snapped();
        let near = matches!(self.drag, Some(Drag::Wipe { .. })) && (aim.x, aim.y) != (m.wipe.x, m.wipe.y);
        let g = ui.go(id("aim"), near as u8 as f32, motion::HOVER);
        if near {
            let size = |i: usize| m.feeds[i].as_ref().map(|f| f.view.size(f.size.0 as f32, f.size.1 as f32));
            if let Some(q) = receiver_core::layout::compose(cw, ch, receiver_core::layout::Arrange::Wipe, size(0), size(1), &aim).1 {
                let q = Rect::new(q.x / scale, q.y / scale, q.w / scale, q.h / scale);
                ui.p.stroke(q, crate::stage::wipe_radius(&q), Color(0.0, 0.0, 0.0, 0.35 * g), 4.0);
                ui.p.stroke(q, crate::stage::wipe_radius(&q), ui.t.accent.a(g), 2.0);
            }
        }
        if a > 0.0 {
            ui.p.stroke(r, crate::stage::wipe_radius(&Rect::new(0.0, 0.0, r.w * scale, r.h * scale)) / scale, ui.t.accent.a(a), 2.0);
            for (i, c) in corners.iter().enumerate() {
                let h = ui.go(id(("corner", i)), (near_at == Some(i)) as u8 as f32, motion::PRESS);
                ui.p.circle(c.0, c.1, (5.5 + 1.5 * h) * a, ui.t.accent);
                ui.p.circle(c.0, c.1, (3.0 - 1.0 * h) * a, ui.t.on_accent);
            }
            if let Some(b) = buttons.first().filter(|_| !moving) {
                ui.p.push_fade(a);
                ui.float(*b);
                let f = m.feeds[1].as_ref().unwrap();
                let q = |i: usize| Rect::new(b.x + PAD + 34.0 * i as f32, b.y + PAD, 34.0, 30.0);
                let k = |a: Action| if m.key(a).is_empty() { String::new() } else { format!("  {}", m.key(a)) };
                for (i, n) in shown.iter().enumerate() {
                    let (g, s, on, c) = match *n {
                        "mute" if f.muted => (glyph::MUTE, m.w.t("音を出す", "Unmute").to_string(), false, Cmd::Mute(1)),
                        "mute" => (glyph::VOLUME, m.w.t("消音", "Mute").to_string(), false, Cmd::Mute(1)),
                        "swap" => (glyph::SWAP, m.w.t("主画面にする", "Make main").to_string(), false, Cmd::Do(Action::Swap)),
                        "camera" => (glyph::CAMERA, m.w.t("カメラの操作部を隠す", "Hide camera controls").to_string() + &k(Action::Camera), f.camera, Cmd::Camera(1)),
                        "crop" => (glyph::CROP, m.w.t("切り抜きと向き", "Crop and rotate").to_string() + &k(Action::Crop), m.panel == Some(1), Cmd::Crop(1)),
                        _ => (glyph::HIDE, m.w.t("隠す", "Hide").to_string() + &k(Action::HideWipe), false, Cmd::Do(Action::HideWipe)),
                    };
                    if ui.icon_button(("w", n), q(i), g, &s, on) {
                        self.cmds.push(c);
                    }
                }
                ui.p.pop_fade(a);
            }
        }
    }

    fn stats(&mut self, ui: &mut Ui, m: &Model, x0: f32, w: f32) {
        let words = m.w;
        let two = m.two();
        let names = stat_names(words);
        let rows: Vec<Vec<(&str, String)>> = m
            .feeds
            .iter()
            .flatten()
            .map(|f| {
                let v: [String; STATS] = [
                    format!("{} {}×{}", f.codec, f.size.0, f.size.1),
                    format!("{:.0} fps", f.fps),
                    format!("{:.0} fps", f.shown),
                    if two { format!("{:.1} / {:.1} ms", f.p50, f.p95) } else { format!("{:.1} ms  (p95 {:.1})", f.p50, f.p95) },
                    (f.skipped + f.failed).to_string(),
                    format!("{:.1} Mbps", f.mbps),
                    if f.audio_ms > 0 { format!("{} ms", f.audio_ms) } else { "–".into() },
                ];
                names.iter().zip(v).enumerate().filter(|(i, _)| m.stats_items >> i & 1 == 1).map(|(_, (n, v))| (*n, v)).collect()
            })
            .collect();
        if rows.iter().all(|r: &Vec<_>| r.is_empty()) {
            return;
        }
        // 窓のボタンと下のバーを避ける。入りきらない高さなら、文字ごと縮める
        let h = ui.p.dips().1;
        let (right, low) = (matches!(m.stats_corner, Corner::TopRight | Corner::BottomRight), matches!(m.stats_corner, Corner::BottomLeft | Corner::BottomRight));
        let lines = rows[0].len() as f32 + if two { 1.15 } else { 0.0 };
        let mut k = m.stats_scale.min((h - 24.0 - 20.0) / (lines * 21.0)).max(0.55);
        let wide = if two { 372.0 } else { 268.0 };
        k = k.min(((w - 24.0) / wide).max(0.55));
        let (bw, lh) = (wide * k, 21.0 * k);
        let bh = lines * lh + 20.0 * k;
        let (top, foot) = (if right && w > 180.0 { 56.0 } else { 12.0 }, if w < 1180.0 { 76.0 } else { 12.0 });
        let y = if low { h - bh - foot } else { top }.min(h - bh - 12.0).max(12.0);
        let r = Rect::new(if right { x0 + w - bw - 12.0 } else { x0 + 12.0 }, y, bw, bh);
        ui.p.fill(r, FLOAT, ui.t.paper);
        ui.p.stroke(r, FLOAT, ui.t.line, 1.0);
        let (pad, label) = (14.0 * k, 96.0 * k);
        let n = rows.len();
        let col = (bw - pad * 2.0 - label) / n as f32;
        for (i, rs) in rows.iter().enumerate() {
            let x = r.x + pad + label + col * i as f32;
            let mut y = r.y + 10.0 * k;
            if two {
                // 共有に写すときは、端末の名前を出さない
                let own = &m.feeds.iter().flatten().nth(i).unwrap().name;
                let name = if m.stats_shared { [words.t("主画面", "Main"), words.t("副画面", "Second")][i] } else { own };
                ui.p.text(Rect::new(x + 8.0 * k, y, col - 8.0 * k, lh), name, Font::new(12.0 * k).weight(600).right(), ui.t.accent);
                y += lh * 1.15;
            }
            for (a, b) in rs {
                if i == 0 {
                    ui.p.text(Rect::new(r.x + pad, y, label + 14.0 * k, lh), a, Font::new(12.0 * k), ui.t.soft);
                }
                ui.p.text(Rect::new(x, y, col, lh), b, Font::new(12.0 * k).weight(500).right().tabular(), ui.t.ink);
                y += lh;
            }
        }
    }

    fn toasts(&mut self, ui: &mut Ui, m: &Model, at: &mut impl FnMut(f64)) -> bool {
        let (w, _) = ui.p.dips();
        let scale = ui.p.scale;
        // 開いているパネルに重ねない
        let (x0, w) = match self.deck_at.filter(|d| m.deck && m.phase == Phase::Live && d.w < w) {
            Some(d) => (if d.x == 0.0 { d.w } else { 0.0 }, w - d.w),
            None => (0.0, w),
        };
        let mut y = if m.phase == Phase::Live { 12.0 } else { 52.0 };
        let mut any = false;
        ui.t = OVER;
        let mut flying: Vec<(Rect, f32, f32, Option<std::sync::Arc<crate::gfx::Target>>)> = vec![];
        for t in &m.toasts {
            let left = t.until - ui.now;
            if left > 220.0 {
                at(t.until - 220.0);
            }
            let k = id(("toast", t.id));
            let (kp, kw, kf) = (id((k, "p")), id((k, "w")), id((k, "f")));
            let new = !ui.known(k);
            if new {
                ui.preset(k, 0.0);
                ui.preset(kp, 0.0);
                ui.preset(kf, 0.0);
            }
            let stay = left > 220.0;
            let a = ui.go(k, stay as u8 as f32, if stay { motion::ENTER } else { motion::LEAVE });
            if a <= 0.0 {
                continue;
            }
            any = true;
            let rise = ui.go(kp, 1.0, motion::RISE);
            let f = Font::new(13.0).weight(500);
            // 撮った絵は、縦横の比を保って左に添える
            let shot = t.pic.as_ref().map(|p| {
                let k = (76.0 / p.w as f32).min(44.0 / p.h as f32);
                (p.w as f32 * k, p.h as f32 * k)
            });
            let lead = shot.map_or(42.0, |s| s.0 + PAD + 14.0);
            let bw = t.action.as_ref().map_or(0.0, |b| ui.p.measure(&b.0, f, 300.0).0 + 28.0);
            let tw = ui.p.measure(&t.text, f, 2000.0).0.min(w - 40.0 - lead - bw);
            let full = tw + lead + 16.0 + bw;
            // 収まらない文は折り返す
            let long = ui.p.measure(&t.text, f, 2000.0).0 > tw;
            let h1 = if shot.is_some() { 44.0 + PAD * 2.0 } else { 44.0 };
            let th = if long { (ui.p.measure(&t.text, f.wrap(), tw).1.min(f.line() * 4.0) + 22.0).ceil().max(h1) } else { h1 };
            if new {
                ui.preset(kw, full);
            }
            let now_w = ui.go(kw, full, motion::SHUFFLE);
            let r = Rect::new((x0 + (w - now_w) / 2.0).round(), y - (1.0 - rise) * 18.0, now_w.round(), th);
            ui.p.push_fade(a);
            ui.p.shadow(r, FLOAT, 10.0, 0.24);
            ui.p.fill(r, FLOAT, rgb(0x16201F));
            ui.p.stroke(r, FLOAT, ui.t.line, 1.0);
            // 起きた場所から、通知の中の自分の場所へ移る
            let fly = if t.from.is_some() && !ui.still { ui.go(kf, 1.0, motion::FLY) } else { 1.0 };
            let slot = match shot {
                Some(s) => Rect::new(r.x + PAD, r.y + (r.h - s.1) / 2.0, s.0, s.1),
                None => Rect::new(r.x + 17.0, r.y + r.h / 2.0 - 6.0, 12.0, 12.0),
            };
            let from = t.from.map(|q| Rect::new(q.x / scale, q.y / scale, q.w / scale, q.h / scale));
            if let Some(from) = from.filter(|_| fly < 0.999) {
                flying.push((from.lerp(&slot, fly), if stay { 1.0 } else { a }, if t.pic.is_some() { ROUND * fly } else { 6.0 }, t.pic.clone()));
            } else if let Some(p) = &t.pic {
                ui.p.picture(p, slot, ROUND);
                ui.p.stroke(slot, ROUND, Color(1.0, 1.0, 1.0, 0.16), 1.0);
            } else if t.busy {
                let (cx, cy) = (slot.x + 6.0, slot.y + 6.0);
                let on = if ui.still { 1.0 } else { 0.5 + 0.5 * ((ui.now / 420.0).cos() as f32) };
                ui.p.circle(cx, cy, 6.0, REC.a(0.45 + 0.55 * on));
                if !ui.still {
                    at(ui.now + 40.0);
                }
            } else {
                let (g, c) = match t.tone {
                    Tone::Good => (glyph::CHECK, ui.t.accent),
                    Tone::Info => (0xE946, ui.t.soft),
                    Tone::Bad => (glyph::WARN, ui.t.danger),
                };
                ui.p.icon(Rect::new(r.x + 14.0, r.y, 18.0, r.h), g, 14.0, c);
            }
            ui.p.push_clip(r);
            let tx = r.x + lead;
            if long {
                ui.p.text(Rect::new(tx, r.y + (th - ui.p.measure(&t.text, f.wrap(), tw).1.min(f.line() * 4.0)) / 2.0, tw, r.h - 22.0), &t.text, f.wrap(), ui.t.ink);
            } else {
                ui.p.text(Rect::new(tx, r.y, tw + 4.0, r.h), &t.text, f, ui.t.ink);
            }
            ui.p.pop_clip();
            if let Some((s, c)) = &t.action {
                // 幅が広がるのに合わせて、文の後ろから出る
                let at = lead + tw + 16.0;
                let q = Rect::new(r.x + (at - PAD).round(), r.y + ((th - 32.0) / 2.0).round(), bw, 32.0);
                let k = ((now_w - at) / bw).clamp(0.0, 1.0).powi(2);
                ui.p.push_fade(k);
                if ui.button(("toast-b", t.id), q, s, Look::Quiet) {
                    self.cmds.push(c.clone());
                }
                ui.p.pop_fade(k);
            }
            ui.p.pop_fade(a);
            y += (th + 8.0) * a;
        }
        for (r, a, radius, pic) in flying {
            match pic {
                Some(p) => {
                    ui.p.push_fade(a);
                    ui.p.shadow(r, radius, 12.0, 0.30);
                    ui.p.picture(&p, r, radius);
                    // 光は、縮んでいく絵の上にも残す。1 コマだけ光って見えないように
                    let k = motion::FLASH.after((ui.now - self.flash) as f32);
                    ui.p.fill(r, radius, Color(1.0, 1.0, 1.0, (1.0 - k) * 0.22));
                    ui.p.stroke(r, radius, Color(1.0, 1.0, 1.0, 0.16), 1.0);
                    ui.p.pop_fade(a);
                }
                None => ui.p.circle(r.x + r.w / 2.0, r.y + r.h / 2.0, 6.0, REC),
            }
        }
        any
    }

    /// 隠した映像が入る場所(画素)。ボタンがまだ出ていなければ、バーの真ん中にする。
    pub fn pocket(&self, m: &Model, dpi: f32) -> Rect {
        self.pocket.filter(|_| m.unseen().is_some()).unwrap_or_else(|| {
            let (w, h) = (m.view.0, m.view.1);
            Rect::new(w / 2.0 - 60.0 * dpi, h - 58.0 * dpi, 120.0 * dpi, 36.0 * dpi)
        })
    }
    /// 映像を隠した。入っていく先のボタンを見せる。
    pub fn tuck(&mut self, now: f64) {
        self.tucked = now;
        self.last_move = now;
    }
    /// 静止画を撮った。
    pub fn flash(&mut self, now: f64) {
        self.flash = now;
    }

    /// 小さく重ねた映像をつかんでいるか。
    pub fn holding(&self) -> bool {
        matches!(self.drag, Some(Drag::Wipe { .. }))
    }

    /// 指に付いて動いている最中か。
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// 通知が増えたときなど、操作部を少しの間見せる。
    pub fn wake(&mut self, now: f64) {
        self.last_move = now;
    }
}

/// バーの項目と同じ働きの、割り当てられる操作。
fn item_action(i: Item) -> Option<Action> {
    Some(match i {
        Item::Mute => Action::Mute,
        Item::Arrange => Action::Arrange,
        Item::Swap => Action::Swap,
        Item::Shot => Action::Shot,
        Item::Record => Action::Record,
        Item::Replay => Action::Replay,
        Item::Crop => Action::Crop,
        Item::Camera => Action::Camera,
        Item::Rotate => Action::Rotate,
        Item::Mini => Action::Mini,
        Item::Top => Action::Topmost,
        Item::Stats => Action::Stats,
        Item::Settings => Action::Settings,
        Item::Deck => Action::Deck,
        Item::Full => Action::Fullscreen,
        Item::Volume | Item::Profile => return None,
    })
}
fn item_cmd(m: &Model, i: Item) -> Cmd {
    match i {
        Item::Mute => Cmd::Mute(0),
        Item::Replay if m.replay.is_none() => Cmd::Tab(receiver_core::settings::Tab::Capture),
        Item::Profile => Cmd::Tab(receiver_core::settings::Tab::Profiles),
        Item::Deck => Cmd::Deck(!m.deck_open),
        _ => item_action(i).map_or(Cmd::Deck(true), Cmd::Do),
    }
}

/// つかんでいる辺。
#[derive(Clone, Copy)]
struct Grip {
    edges: u8,
    start: [f32; 4],
    at: (f32, f32),
    moved: bool,
}

/// 映像の全体に重ねた、残す範囲の枠。
pub struct Frame {
    grip: Option<Grip>,
    /// 直前に矢印で動かした辺と時刻。
    nudge: (u8, f64),
}

impl Default for Frame {
    fn default() -> Frame {
        Frame { grip: None, nudge: (0, -1e9) }
    }
}

impl Frame {
    pub fn dragging(&self) -> bool {
        self.grip.is_some()
    }

    /// 残す範囲の枠。角と辺で大きさを、内側で位置を変える。(新しい切り抜き, 操作の始まりか)
    pub fn edit(&mut self, ui: &mut Ui, crop: [f32; 4], pic: Rect, mut first: bool, finished: &mut bool) -> ([f32; 4], bool) {
        let mut new = crop;
        let (ax, ay) = ui.input.at;
        let place = |k: &[f32; 4]| Rect::new(pic.x + pic.w * k[0], pic.y + pic.h * k[1], pic.w * (1.0 - k[0] - k[2]), pic.h * (1.0 - k[1] - k[3]));
        // 辺の組: 1 左、2 上、4 右、8 下。15 は全体を動かす
        let c = place(&crop);
        let near = |v: f32, to: f32, d: f32| (v - to).abs() <= d;
        let over = ui.over(&Rect::new(pic.x - 12.0, pic.y - 12.0, pic.w + 24.0, pic.h + 24.0));
        let inside = c.contains(ax, ay);
        // 小さい枠でも内側をつかめるよう、辺の当たりは枠の大きさに合わせる
        let (tx, ty) = ((c.w / 4.0).clamp(5.0, 12.0), (c.h / 4.0).clamp(5.0, 12.0));
        let mut hit = 0u8;
        if over && ax >= c.x - 12.0 && ax <= c.right() + 12.0 && ay >= c.y - 12.0 && ay <= c.bottom() + 12.0 {
            let d = |inner: f32, inside: bool| if inside { inner } else { 12.0 };
            let (dx, dy) = (d(tx, inside), d(ty, inside));
            hit |= near(ax, c.x, dx) as u8 | (near(ax, c.right(), dx) as u8) << 2;
            hit |= (near(ay, c.y, dy) as u8) << 1 | (near(ay, c.bottom(), dy) as u8) << 3;
            if hit == 0 && inside {
                hit = 15;
            }
        }
        let mut hot = hit;
        if let Some(Grip { edges, .. }) = self.grip {
            hot = edges;
        } else if ui.active != 0 {
            hot = 0;
        }
        if hot != 0 {
            ui.cursor = match hot {
                3 | 12 => Cursor::SizeNWSE,
                6 | 9 => Cursor::SizeNESW,
                1 | 4 => Cursor::SizeWE,
                2 | 8 => Cursor::SizeNS,
                _ => Cursor::Move,
            };
        }
        // 端まで使っているときに内側を押しても、動かせる余地はない
        if hit != 0 && ui.input.pressed && ui.active == 0 && self.grip.is_none() {
            self.grip = Some(Grip { edges: hit, start: crop, at: (ax, ay), moved: false });
            ui.active = id("crop-drag");
            ui.focus = id(("crop", if hit.count_ones() == 2 { hit & 5 } else { hit }));
        }
        if let Some(Grip { edges, start, at, moved }) = &mut self.grip {
            let d = ((ax - at.0) / pic.w, (ay - at.1) / pic.h);
            new = shift(*start, *edges, d);
            // 端に近ければ、端まで使う
            for (j, len) in [pic.w, pic.h, pic.w, pic.h].iter().enumerate() {
                if *edges != 15 && *edges >> j & 1 == 1 && new[j] * len < 4.0 {
                    new[j] = 0.0;
                }
            }
            if new != crop && !*moved {
                *moved = true;
                first = true;
            }
            if !ui.input.down {
                let done = *moved;
                self.grip = None;
                *finished |= done;
            }
        }
        // キーボード。Tab で辺を選び、矢印で動かす。Shift を押すと大きく動く
        for e in [15u8, 1, 2, 4, 8] {
            let k = id(("crop", e));
            ui.stop(k, c);
            if ui.focus != k {
                continue;
            }
            let mut keys = std::mem::take(&mut ui.input.keys);
            keys.retain(|q| {
                let u = match q.code {
                    VK_LEFT => (-1.0, 0.0),
                    VK_RIGHT => (1.0, 0.0),
                    VK_UP => (0.0, -1.0),
                    VK_DOWN => (0.0, 1.0),
                    _ => return true,
                };
                if q.mods & !4 != 0 {
                    return true;
                }
                let n = if q.mods == 4 { 0.025 } else { 0.0025 };
                let to = shift(new, e, (u.0 * n, u.1 * n));
                ui.ring = true;
                if to != new {
                    // 続けて押した分は、まとめて 1 回で戻せるようにする
                    first |= self.nudge.0 != e || ui.now - self.nudge.1 > 900.0;
                    self.nudge = (e, ui.now);
                    new = to;
                }
                false
            });
            ui.input.keys = keys;
        }
        let c = place(&new);
        let shade = Color(0.0, 0.0, 0.0, 0.64);
        ui.p.fill(Rect::new(pic.x, pic.y, pic.w, c.y - pic.y), 0.0, shade);
        ui.p.fill(Rect::new(pic.x, c.bottom(), pic.w, pic.bottom() - c.bottom()), 0.0, shade);
        ui.p.fill(Rect::new(pic.x, c.y, c.x - pic.x, c.h), 0.0, shade);
        ui.p.fill(Rect::new(c.right(), c.y, pic.right() - c.right(), c.h), 0.0, shade);
        ui.p.stroke(c, 0.0, Color(0.0, 0.0, 0.0, 0.45), 4.0);
        ui.p.stroke(c, 0.0, ui.t.accent, 2.0);
        let focus = |e: u8| ui.ring && ui.focus == id(("crop", e));
        let bar = |x: f32, y: f32, w: f32, h: f32, on: bool| {
            let q = Rect::new(x - w / 2.0, y - h / 2.0, w, h);
            ui.p.fill(Rect::new(q.x - 1.5, q.y - 1.5, q.w + 3.0, q.h + 3.0), 4.0, Color(0.0, 0.0, 0.0, 0.5));
            ui.p.fill(q, 3.0, if on { rgb(0xFFFFFF) } else { ui.t.accent });
        };
        let (mx, my) = (c.x + c.w / 2.0, c.y + c.h / 2.0);
        let long = |v: f32| (v * 0.35).clamp(6.0, 26.0);
        bar(c.x, my, 6.0, long(c.h), hot == 1 || focus(1) || focus(15));
        bar(mx, c.y, long(c.w), 6.0, hot == 2 || focus(2) || focus(15));
        bar(c.right(), my, 6.0, long(c.h), hot == 4 || focus(4) || focus(15));
        bar(mx, c.bottom(), long(c.w), 6.0, hot == 8 || focus(8) || focus(15));
        for (x, y, e) in [(c.x, c.y, 3u8), (c.right(), c.y, 6), (c.right(), c.bottom(), 12), (c.x, c.bottom(), 9)] {
            ui.p.circle(x, y, 6.5, Color(0.0, 0.0, 0.0, 0.5));
            ui.p.circle(x, y, 5.0, if hot == e { rgb(0xFFFFFF) } else { ui.t.accent });
        }
        (new, first)
    }
}

/// 切り抜きの辺を `d`(絵に対する割合)だけ動かす。15 は大きさを変えずに場所だけ動かす。
fn shift(c: [f32; 4], edges: u8, d: (f32, f32)) -> [f32; 4] {
    let mut n = c;
    for (a, d) in [(0, d.0), (1, d.1)] {
        if edges == 15 {
            let d = d.clamp(-c[a], c[a + 2]);
            n[a] = c[a] + d;
            n[a + 2] = c[a + 2] - d;
            continue;
        }
        if edges >> a & 1 == 1 {
            n[a] = (c[a] + d).clamp(0.0, 1.0 - MIN_KEEP - c[a + 2]);
        }
        if edges >> (a + 2) & 1 == 1 {
            n[a + 2] = (c[a + 2] - d).clamp(0.0, 1.0 - MIN_KEEP - c[a]);
        }
    }
    n
}

/// 「画面ミラーリング」の印。四角が 2 枚重なった形。
pub(super) fn screens(p: &Painter, x: f32, y: f32, u: f32, c: Color, back: Color) {
    let a = Rect::new(x - 11.0 * u, y - 8.0 * u, 16.0 * u, 11.0 * u);
    let b = Rect::new(x - 5.0 * u, y - 3.0 * u, 16.0 * u, 11.0 * u);
    p.stroke(a, 3.0 * u, c, 1.8 * u);
    p.fill(b, 3.0 * u, back);
    p.stroke(b, 3.0 * u, c, 1.8 * u);
}
