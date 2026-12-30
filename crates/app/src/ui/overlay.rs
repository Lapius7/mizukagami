//! 映像に重ねる画面。待機の案内、PIN、操作部、調整、計測、通知。

use super::kit::*;
use super::model::*;
use super::paint::*;
use receiver_core::layout::{wipe_at, Rect, View, MAX_CROP, MAX_ZOOM, WIPE_MAX, WIPE_MIN};
use receiver_core::settings::{Action, ArrangeKey};
use windows_numerics::Matrix3x2;

const HIDE_AFTER: f64 = 2200.0;
const STEP: f64 = 3400.0;
/// 案内の動きは、この回数だけ見せたら止める。
const STEPS: u32 = 9;

pub struct Overlay {
    pub cmds: Vec<Cmd>,
    last_move: f64,
    last_at: (f32, f32),
    step: u32,
    step_at: f64,
    drag: Option<Drag>,
    press_at: Option<(f32, f32)>,
    scroll: f32,
    phase: Option<Phase>,
    phase_at: f64,
    /// 映像が出る直前に見せていた待機画面を、薄くして消す。
    veil: Option<Phase>,
    pub visible: bool,
}

#[derive(Clone, Copy)]
enum Drag {
    Wipe { dx: f32, dy: f32 },
    WipeSize { fx: f32, fy: f32, base: f32, size: f32 },
    Crop { edge: u8, start: [f32; 4], at: (f32, f32) },
    Pan { start: (f32, f32), at: (f32, f32) },
}

fn clock(s: u32) -> String {
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl Overlay {
    pub fn new() -> Overlay {
        Overlay {
            cmds: vec![],
            last_move: -1e9,
            last_at: (0.0, 0.0),
            step: 0,
            step_at: 0.0,
            drag: None,
            press_at: None,
            scroll: 0.0,
            phase: None,
            phase_at: 0.0,
            veil: None,
            visible: true,
        }
    }

    /// 待機画面は、窓の大きさに合わせて全体を拡大する。
    pub fn zoom(m: &Model, (w, h): (f32, f32)) -> f32 {
        if m.phase == Phase::Live {
            1.0
        } else {
            (w / 1120.0).min(h / 630.0).clamp(1.0, 1.9)
        }
    }

    /// 1 枚描く。次に描くべき時刻を返す(`None` は、何か起きるまで描かなくてよい)。
    pub fn draw(&mut self, ui: &mut Ui, m: &Model, paper: &Palette) -> Option<f64> {
        let now = ui.now;
        let mut next: Option<f64> = None;
        let mut at = |t: f64| next = Some(next.map_or(t, |n: f64| n.min(t)));
        if self.phase.as_ref() != Some(&m.phase) {
            if m.phase == Phase::Live && self.phase.is_some() {
                self.veil = self.phase.clone();
            }
            if m.phase != Phase::Live {
                self.veil = None;
            }
            if m.phase == Phase::Waiting {
                self.step = 0;
                self.step_at = now;
            }
            self.phase = Some(m.phase.clone());
            self.phase_at = now;
        }
        let moved = ui.input.at != self.last_at;
        if (moved && ui.input.inside) || ui.input.pressed || ui.ring {
            self.last_move = now;
        }
        self.last_at = ui.input.at;
        let mut shown = false;
        if m.phase == Phase::Live {
            if let Some(v) = self.veil.clone() {
                let a = 1.0 - ((now - self.phase_at) as f32 / 320.0).clamp(0.0, 1.0);
                if a > 0.0 && !ui.still {
                    let e = a * a;
                    ui.t = *paper;
                    ui.p.push_fade(e);
                    self.welcome(ui, m, &v);
                    ui.p.pop_fade(e);
                    ui.busy = true;
                    shown = true;
                } else {
                    self.veil = None;
                }
            }
            ui.t = OVER;
            shown |= self.live(ui, m, &mut at);
        } else {
            ui.t = *paper;
            self.welcome(ui, m, &m.phase.clone());
            if m.phase == Phase::Waiting && self.step < STEPS && !ui.still {
                if now >= self.step_at + STEP {
                    self.step += 1;
                    self.step_at = now;
                    ui.busy = true;
                }
                at(self.step_at + STEP);
            }
            shown = true;
        }
        ui.t = if m.phase == Phase::Live { OVER } else { *paper };
        shown |= self.toasts(ui, m, &mut at);
        if let Some(t) = ui.again {
            at(t);
        }
        self.visible = shown;
        if !ui.input.down {
            self.press_at = None;
        }
        if ui.busy {
            next = Some(now);
        }
        next
    }

    // ---- 待機、PIN、接続中 ----

    fn welcome(&mut self, ui: &mut Ui, m: &Model, phase: &Phase) {
        let (w, h) = ui.p.dips();
        let t = ui.t;
        let horizon = (h * 0.62).round();
        ui.p.fill(Rect::new(0.0, 0.0, w, h), 0.0, t.paper);
        ui.p.fill(Rect::new(0.0, horizon, w, h - horizon), 0.0, t.water);
        let live = *phase == m.phase;
        let wide = w >= 760.0 && h >= 460.0;
        if wide {
            // 端末は水際に立ち、下にその影が映る
            let ph = (horizon - 74.0).min(330.0);
            let pw = ph * 0.485;
            let cx = w * 0.27;
            let dev = Rect::new(cx - pw / 2.0, horizon - ph - 10.0, pw, ph);
            let k = self.phone_state(ui, phase);
            self.ripples(ui, phase, cx, horizon, pw);
            self.phone(ui, m, dev, phase, k);
            // 反射。水平線で折り返し、下へ行くほど消える
            let my = horizon * 2.0;
            ui.p.clip(Rect::new(0.0, horizon, w, h - horizon), || {
                ui.p.transform(Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: -1.0, M31: 0.0, M32: my });
                ui.p.fade(0.38, || self.phone(ui, m, dev, phase, k));
                ui.p.transform(Matrix3x2::identity());
            });
            ui.p.gradient(Rect::new(0.0, horizon, w, h - horizon), 0.0, t.water.a(0.15), t.water);
            let x = (w * 0.49).round();
            let tw = (w - x - 56.0).min(600.0);
            match phase {
                Phase::Pin(p) => self.pin(ui, m, p, Rect::new(x, 0.0, tw, h), horizon),
                Phase::Connecting(n) => self.connecting(ui, m, n, Rect::new(x, 0.0, tw, h), horizon),
                _ => self.guide(ui, m, Rect::new(x, 0.0, tw, h), horizon, true),
            }
        } else {
            let r = Rect::new(24.0, 0.0, w - 48.0, h);
            match phase {
                Phase::Pin(p) => self.pin(ui, m, p, r, horizon),
                Phase::Connecting(n) => self.connecting(ui, m, n, r, horizon),
                _ => self.guide(ui, m, r, horizon, h >= 420.0),
            }
        }
        if live {
            self.chrome(ui, m, w, true);
        }
    }

    /// 水面の線。つながりかけている間だけ、端末の足元から波が広がる。
    fn ripples(&mut self, ui: &mut Ui, phase: &Phase, cx: f32, y: f32, pw: f32) {
        let t = ui.t;
        let moving = matches!(phase, Phase::Connecting(_));
        if !moving {
            return;
        }
        for i in 0..3 {
            let k = if ui.still { 0.25 + i as f32 * 0.25 } else { ((ui.now / 2600.0) as f32 + i as f32 / 3.0).fract() };
            let r = pw * (0.5 + k * 1.3);
            let a = (1.0 - k) * 0.55;
            // 横から見た波なので、平たい楕円にする
            ui.p.transform(Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 0.16, M31: 0.0, M32: y * 0.84 });
            ui.p.ring(cx, y, r, t.accent.a(a), 2.0);
            ui.p.transform(Matrix3x2::identity());
        }
        ui.busy |= !ui.still;
    }

    fn phone_state(&mut self, ui: &mut Ui, phase: &Phase) -> [f32; 3] {
        let s = self.step % 3;
        std::array::from_fn(|i| {
            let on = matches!(phase, Phase::Waiting) && s == i as u32;
            ui.ease(id(("phone", i)), on as u8 as f32, 320.0)
        })
    }

    /// 端末の画面で、いま行う手順を見せる。
    fn phone(&self, ui: &Ui, m: &Model, r: Rect, phase: &Phase, k: [f32; 3]) {
        let (p, t) = (&ui.p, &ui.t);
        let u = r.w / 160.0;
        let rad = 25.0 * u;
        let body = if t.dark { rgb(0x4A605C) } else { rgb(0x1D2B29) };
        p.fill(r, rad, body);
        let s = r.inset(5.0 * u);
        let glass = if t.dark { rgb(0x1B2625) } else { rgb(0xFBFDFC) };
        p.fill(s, rad - 5.0 * u, glass);
        let on = |x: f32, y: f32, w: f32, h: f32| Rect::new(s.x + x * u, s.y + y * u, w * u, h * u);
        let block = t.ink.a(if t.dark { 0.14 } else { 0.10 });
        let island = on(52.0, 8.0, 46.0, 13.0);
        if k[0] > 0.0 {
            // 右上の端から下へなぞる
            p.fade(k[0], || {
                for y in 0..4 {
                    for x in 0..4 {
                        p.fill(on(15.0 + x as f32 * 32.0, 44.0 + y as f32 * 36.0, 23.0, 23.0), 6.0 * u, block);
                    }
                }
                let sx = s.x + 124.0 * u;
                let (y0, y1) = (s.y + 14.0 * u, s.y + 138.0 * u);
                let go = if ui.still { 1.0 } else { (((ui.now - self.step_at) / 1500.0) as f32).clamp(0.0, 1.0) };
                let e = 1.0 - (1.0 - go).powi(3);
                let y = y0 + (y1 - y0) * e;
                p.line((sx, y0), (sx, y), t.accent.a(0.35), 13.0 * u);
                p.circle(sx, y, 11.0 * u, t.accent);
                p.path(&[(sx - 4.0 * u, y - 2.0 * u), (sx, y + 2.5 * u), (sx + 4.0 * u, y - 2.0 * u)], false, None, Some((t.on_accent, 2.0 * u)));
            });
        }
        if k[1] > 0.0 {
            // コントロールセンター。「画面ミラーリング」だけを目立たせる
            p.fade(k[1], || {
                p.fill(on(14.0, 40.0, 58.0, 58.0), 15.0 * u, block);
                p.fill(on(78.0, 40.0, 58.0, 58.0), 15.0 * u, block);
                p.fill(on(14.0, 104.0, 26.0, 26.0), 13.0 * u, block);
                p.fill(on(46.0, 104.0, 26.0, 26.0), 13.0 * u, block);
                p.fill(on(78.0, 104.0, 26.0, 58.0), 11.0 * u, block);
                p.fill(on(110.0, 104.0, 26.0, 58.0), 11.0 * u, block);
                for i in 0..4 {
                    p.fill(on(14.0 + 32.0 * i as f32, 168.0, 26.0, 26.0), 13.0 * u, block);
                }
                let b = on(14.0, 136.0, 58.0, 26.0);
                p.fill(b, 13.0 * u, t.accent);
                screens(p, b.x + b.w / 2.0, b.y + b.h / 2.0, 0.82 * u, t.on_accent, t.accent);
            });
        }
        if k[2] > 0.0 {
            // 一覧からこの受信名を選ぶ
            p.fade(k[2], || {
                let c = on(12.0, 84.0, 126.0, 118.0);
                p.fill(c, 16.0 * u, block);
                screens(p, c.x + c.w / 2.0, c.y + 22.0 * u, 0.9 * u, t.ink, glass);
                let row = Rect::new(c.x + 8.0 * u, c.y + 44.0 * u, c.w - 16.0 * u, 28.0 * u);
                p.fill(row, 9.0 * u, t.accent);
                p.text(row.inset(5.0 * u), &m.name, Font::new(11.5 * u).weight(600).center(), t.on_accent);
                p.fill(Rect::new(row.x + 9.0 * u, row.bottom() + 15.0 * u, 62.0 * u, 7.0 * u), 3.5 * u, block);
            });
        }
        match phase {
            Phase::Pin(_) => {
                let c = on(12.0, 92.0, 126.0, 92.0);
                p.fill(c, 16.0 * u, block);
                p.fill(Rect::new(c.x + 28.0 * u, c.y + 16.0 * u, 70.0 * u, 7.0 * u), 3.5 * u, block);
                for i in 0..4 {
                    let b = Rect::new(c.x + (12.0 + 27.0 * i as f32) * u, c.y + 40.0 * u, 21.0 * u, 30.0 * u);
                    p.fill(b, 6.0 * u, glass);
                    p.stroke(b, 6.0 * u, if i == 0 { t.accent } else { t.line }, 1.5 * u);
                }
            }
            Phase::Connecting(_) => {
                screens(p, s.x + s.w / 2.0, s.y + s.h / 2.0, 1.9 * u, t.accent, glass);
            }
            _ => {}
        }
        p.fill(island, 6.5 * u, body);
        p.fill(on(50.0, s.h / u - 8.0, 50.0, 3.0), 1.5 * u, t.ink.a(0.35));
    }

    fn guide(&mut self, ui: &mut Ui, m: &Model, r: Rect, horizon: f32, steps: bool) {
        let t = ui.t;
        let w = m.w;
        // 名前は、端末の一覧で探す文字。いちばん大きく見せる
        let mut size = 54.0;
        while size > 26.0 && ui.p.measure(&m.name, Font::new(size).weight(600), 4000.0).0 > r.w {
            size -= 2.0;
        }
        let f = Font::new(size).weight(600);
        let base = if steps { horizon - 34.0 } else { r.h / 2.0 + f.line() / 2.0 };
        let label = w.t("ミラーリング先の名前", "Look for this name");
        ui.p.text(Rect::new(r.x + 2.0, base - f.line() - 30.0, r.w, 24.0), label, Font::new(14.0), t.soft);
        ui.p.text(Rect::new(r.x, base - f.line(), r.w + 4.0, f.line()), &m.name, f, t.ink);
        if !steps {
            let s = w.t("「画面ミラーリング」で選ぶと映ります", "Choose it in Screen Mirroring");
            ui.p.text(Rect::new(r.x + 2.0, base + 6.0, r.w, 24.0), s, Font::new(13.0), t.soft);
            return;
        }
        let named = format!("{}{}{}", w.t("一覧から「", "Choose “"), m.name, w.t("」を選ぶ", "” from the list"));
        let list = [
            w.t("画面の右上から下へなぞる", "Swipe down from the top-right corner"),
            w.t("「画面ミラーリング」を押す", "Tap Screen Mirroring"),
            named.as_str(),
        ];
        let room = r.h - horizon;
        let lh = ((room - 66.0) / 3.0).clamp(26.0, 40.0);
        let y0 = horizon + ((room - 52.0 - lh * 3.0) / 2.0).max(6.0);
        for (i, s) in list.iter().enumerate() {
            let q = Rect::new(r.x - 12.0, y0 + lh * i as f32, r.w + 24.0, lh);
            if ui.over(&q) && self.step % 3 != i as u32 {
                self.step = i as u32;
                self.step_at = ui.now;
            }
            let on = ui.ease(id(("step", i)), (self.step % 3 == i as u32) as u8 as f32, 260.0);
            let c = t.soft.mix(t.ink, on);
            ui.p.text(Rect::new(r.x + 2.0, q.y, 20.0, lh), &(i + 1).to_string(), Font::new(15.0).weight(600).tabular(), t.soft.mix(t.accent, on));
            ui.p.text(Rect::new(r.x + 28.0, q.y, r.w - 24.0, lh), s, Font::new(15.0).weight(if on > 0.5 { 600 } else { 400 }), c);
        }
        let y = r.h - 42.0;
        let (g, c, s) = match &m.problem {
            Some(p) => (
                glyph::WARN,
                t.danger,
                match p {
                    Problem::NoNetwork => w.t("ネットワークにつながっていません。Wi‑Fi か LAN につないでください", "No network. Connect to Wi‑Fi or LAN").to_string(),
                    Problem::Port => w.t("受信を始められません。ほかの受信ソフトを終了してください", "Cannot start receiving. Close other AirPlay receivers").to_string(),
                    Problem::Gpu => w.t("映像の復号を始められません。設定で GPU を変えてください", "Video decoding failed. Try another GPU in Settings").to_string(),
                    Problem::Discovery => w.t("iPhone から見つけられない状態です。設定で接続先を選び直してください", "iPhone cannot find this PC. Choose the adapter in Settings").to_string(),
                },
            ),
            None => (
                glyph::WIFI,
                t.soft,
                match (m.network.as_str(), m.wired) {
                    ("", _) => w.t("iPhone とこの PC を同じ Wi‑Fi につなぐ", "Keep iPhone and this PC on the same Wi‑Fi").to_string(),
                    (_, true) => w.t("この PC は有線です。iPhone は同じルーターの Wi‑Fi へ", "This PC is wired. Join the same router’s Wi‑Fi on iPhone").to_string(),
                    (n, false) => format!("{}{}{}", w.t("iPhone も「", "Join “"), n, w.t("」につなぐ", "” on iPhone too")),
                },
            ),
        };
        ui.p.icon(Rect::new(r.x, y, 18.0, 24.0), g, 14.0, c);
        ui.p.text(Rect::new(r.x + 28.0, y, r.w - 24.0, 24.0), &s, Font::new(13.0), c);
    }

    fn pin(&mut self, ui: &mut Ui, m: &Model, pin: &str, r: Rect, horizon: f32) {
        let t = ui.t;
        let f = Font::new(if r.w > 380.0 { 104.0 } else { 64.0 }).weight(600).tabular();
        let y = horizon - f.line() - 8.0;
        ui.p.text(Rect::new(r.x + 2.0, y - 18.0, r.w, 24.0), m.w.t("iPhone に入力する番号", "Enter this code on iPhone"), Font::new(14.0), t.soft);
        let step = f.size * 0.72;
        for (i, c) in pin.chars().enumerate() {
            ui.p.text(Rect::new(r.x - 4.0 + i as f32 * step, y, step + 20.0, f.line()), &c.to_string(), f, t.ink);
        }
        let s = m.w.t("この端末は次から番号なしでつながります", "This device won’t need a code next time");
        ui.p.text(Rect::new(r.x + 2.0, horizon + 24.0, r.w, 24.0), s, Font::new(14.0), t.soft);
        if ui.button("cancel-pin", Rect::new(r.x + 2.0, horizon + 62.0, 116.0, 36.0), m.w.t("キャンセル", "Cancel"), Look::Plain) {
            self.cmds.push(Cmd::CancelPin);
        }
    }

    fn connecting(&mut self, ui: &mut Ui, m: &Model, name: &str, r: Rect, horizon: f32) {
        let t = ui.t;
        let mut size = 44.0;
        while size > 24.0 && ui.p.measure(name, Font::new(size).weight(600), 4000.0).0 > r.w {
            size -= 2.0;
        }
        let f = Font::new(size).weight(600);
        let y = horizon - 34.0 - f.line();
        ui.p.text(Rect::new(r.x + 2.0, y - 30.0, r.w, 24.0), m.w.t("つないでいます", "Connecting"), Font::new(14.0), t.soft);
        ui.p.text(Rect::new(r.x, y, r.w + 4.0, f.line()), name, f, t.ink);
        ui.p.text(Rect::new(r.x + 2.0, horizon + 24.0, r.w, 24.0), m.w.t("まもなく映ります", "Your screen will appear shortly"), Font::new(14.0), t.soft);
    }

    /// 窓の操作。待機中は常に、受信中は操作部と一緒に見せる。
    fn chrome(&mut self, ui: &mut Ui, m: &Model, w: f32, page: bool) {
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
            if TRIAL {
                if put(ui, "log", glyph::FOLDER, m.w.t("記録(ログ)の場所を開く", "Open the log folder").into(), 40.0) {
                    self.cmds.push(Cmd::OpenLog);
                }
            } else if put(ui, "settings", glyph::SETTINGS, m.w.t("設定", "Settings").to_string() + &k(Action::Settings), 40.0) {
                self.cmds.push(Cmd::Do(Action::Settings));
            }
            if w > 420.0 {
                let s = m.w.t("水鏡", receiver_core::brand::NAME);
                ui.p.text(Rect::new(24.0, 8.0, 200.0, 32.0), s, Font::new(13.0).weight(600), ui.t.soft);
            }
        }
    }

    // ---- 受信中 ----

    fn live(&mut self, ui: &mut Ui, m: &Model, at: &mut impl FnMut(f64)) -> bool {
        let (w, h) = ui.p.dips();
        let scale = ui.p.scale;
        let mut shown = false;
        let idle = ui.now - self.last_move;
        let hold = self.drag.is_some() || ui.popup.is_some() || m.panel.is_some();
        let on = ui.input.inside && idle < HIDE_AFTER || hold || ui.ring && idle < 6000.0;
        if on && !hold {
            at(self.last_move + if ui.ring { 6000.0 } else { HIDE_AFTER } + 1.0);
        }
        let a = ui.ease(id("bar"), on as u8 as f32, if on { 120.0 } else { 220.0 });
        let panel_w = if m.panel.is_some() { 312.0f32.min(w) } else { 0.0 };
        if m.panel.is_some() {
            ui.blocked = None;
        }

        // 副画面の枠と操作
        if a > 0.0 && m.arrange == ArrangeKey::Wipe && m.two() && !m.wipe.hidden {
            if let Some(px) = m.feeds[1].as_ref().and_then(|f| f.rect) {
                let r = Rect::new(px.x / scale, px.y / scale, px.w / scale, px.h / scale);
                ui.p.push_fade(a);
                self.wipe(ui, m, r, (w * scale, h * scale));
                ui.p.pop_fade(a);
            }
        }
        if m.stats {
            self.stats(ui, m, w);
            shown = true;
        }
        if a > 0.0 {
            shown = true;
            ui.p.push_fade(a);
            let bw = if m.full || m.frameless { 0.0 } else if w > 420.0 { 120.0 } else { 80.0 };
            if bw > 0.0 && panel_w == 0.0 {
                let r = Rect::new(w - bw - 12.0, 4.0, bw + 8.0, 40.0);
                ui.p.fill(r, 10.0, ui.t.paper);
                self.chrome(ui, m, w, false);
            }
            self.bar(ui, m, w - panel_w, h);
            ui.p.pop_fade(a);
        }
        if let Some(i) = m.panel {
            shown = true;
            self.panel(ui, m, i, Rect::new(w - panel_w, 0.0, panel_w, h));
        }
        // ワイプや操作部に触れていなければ、窓を動かす・全画面にする
        if self.drag.is_none() && ui.active == 0 && ui.popup.is_none() {
            let free = ui.input.at.0 < w - panel_w;
            if ui.input.double && free {
                self.cmds.push(Cmd::Do(Action::Fullscreen));
            } else if ui.input.right && free && !TRIAL {
                let i = m.feeds.iter().rposition(|f| f.as_ref().and_then(|f| f.rect).is_some_and(|r| r.contains(ui.input.at.0 * scale, ui.input.at.1 * scale)));
                self.cmds.push(Cmd::Panel(if m.panel.is_some() { None } else { Some(i.unwrap_or(0)) }));
            }
        }
        if ui.key(VK_ESCAPE) {
            if m.panel.is_some() {
                self.cmds.push(Cmd::Panel(None));
            } else if m.full {
                self.cmds.push(Cmd::Do(Action::Fullscreen));
            }
        }
        shown
    }

    /// 映像の何もない所を押したまま動かしたら、窓を動かす。
    pub fn drag_window(&mut self, ui: &Ui, m: &Model) {
        if ui.input.pressed && ui.active == 0 && self.drag.is_none() && ui.popup.is_none() {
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

    fn bar(&mut self, ui: &mut Ui, m: &Model, w: f32, h: f32) {
        let Some(f) = &m.feeds[0] else { return };
        let words = m.w;
        let k = |a: Action| if m.key(a).is_empty() { String::new() } else { format!("  {}", m.key(a)) };
        let rec_w = if m.rec.is_some() { 92.0 } else { 40.0 };
        // 狭い窓では、ほかの方法でも行える操作から省く
        let two = m.two();
        let mut parts = vec![("full", 40.0), ("mute", 40.0)];
        if !TRIAL {
            parts.extend([("shot", 40.0), ("rec", rec_w)]);
        }
        let mut total: f32 = 16.0 + parts.iter().map(|p| p.1).sum::<f32>();
        let mut want = if TRIAL { vec![("stats", 40.0)] } else { vec![("settings", 40.0)] };
        if two {
            want.push(("arrange", 122.0));
            want.push(("swap", 40.0));
        }
        want.extend([("volume", 104.0), ("top", 40.0)]);
        if !TRIAL {
            want.push(("adjust", 40.0));
        }
        for p in want {
            if total + p.1 + 24.0 <= w {
                total += p.1;
                parts.push(p);
            }
        }
        let has = |n: &str| parts.iter().any(|p| p.0 == n);
        let r = Rect::new(((w - total) / 2.0).round(), h - 64.0, total, 48.0);
        ui.p.fill(r, 14.0, ui.t.paper);
        ui.p.stroke(r, 14.0, ui.t.line, 1.0);
        if ui.input.pressed && ui.over(&r) {
            // 部品の隙間を押しても、窓は動かさない
            self.press_at = None;
        }
        let mut x = r.x + 8.0;
        let mut cell = |cw: f32| {
            let q = Rect::new(x, r.y + 6.0, cw, 36.0);
            x += cw;
            q
        };
        let g = if f.muted { glyph::MUTE } else { glyph::VOLUME };
        let s = if f.muted { words.t("音を出す", "Unmute") } else { words.t("消音", "Mute") };
        if ui.icon_button("mute", cell(40.0), g, &(s.to_string() + &k(Action::Mute)), false) {
            self.cmds.push(Cmd::Mute(0));
        }
        if has("volume") {
            let q = cell(104.0);
            if let Some(v) = ui.slider("volume", Rect::new(q.x, q.y, 96.0, q.h), if f.muted { 0.0 } else { f.volume }, 0.05) {
                self.cmds.push(Cmd::Volume(0, v));
            }
        }
        if has("arrange") {
            let q = cell(122.0);
            for (i, a) in [ArrangeKey::Single, ArrangeKey::Wipe, ArrangeKey::Side].into_iter().enumerate() {
                let b = Rect::new(q.x + 1.0 + 40.0 * i as f32, q.y, 38.0, q.h);
                let tip = match a {
                    ArrangeKey::Single => words.t("1台だけ", "One screen"),
                    ArrangeKey::Wipe => words.t("小さく重ねる", "Picture in picture"),
                    ArrangeKey::Side => words.t("左右に並べる", "Side by side"),
                };
                let on = m.arrange == a;
                if ui.icon_button(("arr", i), b, 0, tip, on) {
                    self.cmds.push(Cmd::Arrange(a));
                }
                let c = if on { ui.t.accent } else { ui.t.ink };
                let s = Rect::new(b.x + 9.0, b.y + 11.0, 20.0, 14.0);
                match a {
                    ArrangeKey::Single => ui.p.stroke(s, 3.0, c, 1.4),
                    ArrangeKey::Wipe => {
                        ui.p.stroke(s, 3.0, c, 1.4);
                        ui.p.fill(Rect::new(s.x + 11.0, s.y + 7.0, 6.0, 4.0), 1.0, c);
                    }
                    ArrangeKey::Side => {
                        ui.p.stroke(Rect::new(s.x, s.y, 9.2, 14.0), 2.5, c, 1.4);
                        ui.p.stroke(Rect::new(s.x + 10.8, s.y, 9.2, 14.0), 2.5, c, 1.4);
                    }
                }
            }
        }
        if has("swap") && ui.icon_button("swap", cell(40.0), glyph::SWAP, &(words.t("2台を入れ替える", "Swap screens").to_string() + &k(Action::Swap)), false) {
            self.cmds.push(Cmd::Do(Action::Swap));
        }
        if has("shot") && ui.icon_button("shot", cell(40.0), glyph::CAMERA, &(words.t("静止画を保存", "Save a screenshot").to_string() + &k(Action::Shot)), false) {
            self.cmds.push(Cmd::Do(Action::Shot));
        }
        if has("rec") {
            let q = cell(rec_w);
            let tip = if m.rec.is_some() { words.t("録画を止める", "Stop recording") } else { words.t("録画", "Record") };
            if ui.icon_button("rec", q, 0, &(tip.to_string() + &k(Action::Record)), false) {
                self.cmds.push(Cmd::Do(Action::Record));
            }
            let red = rgb(0xF0565B);
            let (cx, cy) = (q.x + 20.0, q.y + q.h / 2.0);
            match m.rec {
                None => {
                    ui.p.ring(cx, cy, 7.5, ui.t.ink, 1.4);
                    ui.p.circle(cx, cy, 4.2, red);
                }
                Some(rec) => {
                    ui.p.fill(Rect::new(cx - 5.0, cy - 5.0, 10.0, 10.0), 2.5, red);
                    let s = if rec.waiting { words.t("準備中", "Ready…").to_string() } else { clock(rec.secs) };
                    ui.p.text(Rect::new(q.x + 34.0, q.y, q.w - 38.0, q.h), &s, Font::new(13.0).weight(600).tabular(), ui.t.ink);
                }
            }
        }
        if has("adjust") && ui.icon_button("adjust", cell(40.0), glyph::CROP, words.t("映像の調整  右クリック", "Adjust video  Right-click"), m.panel.is_some()) {
            self.cmds.push(Cmd::Panel(if m.panel.is_some() { None } else { Some(0) }));
        }
        if has("top") && ui.icon_button("top", cell(40.0), glyph::PIN, &(words.t("いつも手前に置く", "Keep on top").to_string() + &k(Action::Topmost)), m.topmost) {
            self.cmds.push(Cmd::Do(Action::Topmost));
        }
        if has("stats") && ui.icon_button("stats", cell(40.0), glyph::CHART, &(words.t("計測を表示", "Show statistics").to_string() + &k(Action::Stats)), m.stats) {
            self.cmds.push(Cmd::Do(Action::Stats));
        }
        if has("settings") && ui.icon_button("settings", cell(40.0), glyph::SETTINGS, &(words.t("設定", "Settings").to_string() + &k(Action::Settings)), false) {
            self.cmds.push(Cmd::Do(Action::Settings));
        }
        let (g, s) = if m.full { (glyph::UNFULL, words.t("全画面をやめる", "Exit full screen")) } else { (glyph::FULL, words.t("全画面", "Full screen")) };
        if ui.icon_button("full", cell(40.0), g, &(s.to_string() + &k(Action::Fullscreen)), false) {
            self.cmds.push(Cmd::Do(Action::Fullscreen));
        }
    }

    fn wipe(&mut self, ui: &mut Ui, m: &Model, r: Rect, (cw, ch): (f32, f32)) {
        let scale = ui.p.scale;
        let over = ui.over(&Rect::new(r.x - 8.0, r.y - 8.0, r.w + 16.0, r.h + 16.0));
        let moving = matches!(self.drag, Some(Drag::Wipe { .. } | Drag::WipeSize { .. }));
        let a = ui.ease(id("wipe"), (over || moving) as u8 as f32, 120.0);
        let (ax, ay) = ui.input.at;
        // 角から大きさ、内側から位置
        let corners = [(r.x, r.y, 1.0, 1.0), (r.right(), r.y, 0.0, 1.0), (r.x, r.bottom(), 1.0, 0.0), (r.right(), r.bottom(), 0.0, 0.0)];
        let near = corners.iter().position(|c| (c.0 - ax).abs() < 12.0 && (c.1 - ay).abs() < 12.0);
        let mut buttons = vec![];
        if r.w > 96.0 && r.h > 60.0 {
            let n = if r.w > 132.0 { 3 } else { 2 };
            let bw = n as f32 * 34.0 + 6.0;
            buttons.push(Rect::new(r.x + (r.w - bw) / 2.0, r.y + 8.0, bw, 36.0));
        }
        let on_buttons = buttons.iter().any(|b| ui.over(b));
        if let Some(i) = near.filter(|_| over && !on_buttons) {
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
                ui.active = id("wipe-drag");
            }
        }
        match self.drag {
            Some(Drag::Wipe { dx, dy }) => {
                ui.cursor = Cursor::Move;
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
            self.drag = None;
            self.cmds.push(Cmd::WipeDone);
        }
        if a > 0.0 {
            ui.p.stroke(r, crate::stage::wipe_radius(&Rect::new(0.0, 0.0, r.w * scale, r.h * scale)) / scale, ui.t.accent.a(a), 2.0);
            for c in corners {
                ui.p.circle(c.0, c.1, 5.5 * a, ui.t.accent);
                ui.p.circle(c.0, c.1, 3.0 * a, ui.t.on_accent);
            }
            if let Some(b) = buttons.first().filter(|_| !moving) {
                ui.p.push_fade(a);
                ui.p.fill(*b, 10.0, ui.t.paper);
                let f = m.feeds[1].as_ref().unwrap();
                let q = |i: usize| Rect::new(b.x + 3.0 + 34.0 * i as f32, b.y + 3.0, 34.0, 30.0);
                let mut i = 0;
                if b.w > 100.0 {
                    let (g, s) = if f.muted { (glyph::MUTE, m.w.t("音を出す", "Unmute")) } else { (glyph::VOLUME, m.w.t("消音", "Mute")) };
                    if ui.icon_button("w-mute", q(i), g, s, false) {
                        self.cmds.push(Cmd::Mute(1));
                    }
                    i += 1;
                }
                if ui.icon_button("w-swap", q(i), glyph::SWAP, m.w.t("主画面にする", "Make main"), false) {
                    self.cmds.push(Cmd::Do(Action::Swap));
                }
                if ui.icon_button("w-hide", q(i + 1), glyph::HIDE, m.w.t("隠す", "Hide"), false) {
                    self.cmds.push(Cmd::Do(Action::HideWipe));
                }
                ui.p.pop_fade(a);
            }
        }
    }

    fn stats(&mut self, ui: &mut Ui, m: &Model, w: f32) {
        let words = m.w;
        let two = m.two();
        let rows: Vec<Vec<(String, String)>> = m
            .feeds
            .iter()
            .flatten()
            .map(|f| {
                let row = |a: &str, b: &str, v: String| (words.t(a, b).to_string(), v);
                vec![
                    row("映像", "Video", format!("{} {}×{}", f.codec, f.size.0, f.size.1)),
                    row("受信 / 表示", "Received / shown", format!("{:.0} / {:.0} fps", f.fps, f.shown)),
                    row("受信から表示", "Receive to display", format!("{:.1} ms  (p95 {:.1})", f.p50, f.p95)),
                    row("コマ落ち", "Dropped frames", (f.skipped + f.failed).to_string()),
                    row("通信量", "Bitrate", format!("{:.1} Mbps", f.mbps)),
                    row("音の遅れ", "Audio delay", if f.audio_ms > 0 { format!("{} ms", f.audio_ms) } else { "–".into() }),
                ]
            })
            .collect();
        let bw = 268.0f32.min(w - 24.0);
        let lh = 21.0;
        let head = if two { 24.0 } else { 0.0 };
        let bh = rows.iter().map(|r| r.len() as f32 * lh + head).sum::<f32>() + 20.0 + if two { 8.0 } else { 0.0 };
        let r = Rect::new(12.0, 12.0, bw, bh);
        ui.p.fill(r, 10.0, ui.t.paper);
        let mut y = r.y + 10.0;
        for (i, rs) in rows.iter().enumerate() {
            if two {
                if i > 0 {
                    y += 8.0;
                }
                let name = &m.feeds.iter().flatten().nth(i).unwrap().name;
                ui.p.text(Rect::new(r.x + 14.0, y, bw - 28.0, head), name, Font::new(12.5).weight(600), ui.t.accent);
                y += head;
            }
            for (a, b) in rs {
                ui.p.text(Rect::new(r.x + 14.0, y, 110.0, lh), a, Font::new(12.0), ui.t.soft);
                ui.p.text(Rect::new(r.x + 110.0, y, bw - 124.0, lh), b, Font::new(12.0).weight(500).right().tabular(), ui.t.ink);
                y += lh;
            }
        }
    }

    // ---- 映像の調整 ----

    fn panel(&mut self, ui: &mut Ui, m: &Model, i: usize, r: Rect) {
        let Some(f) = &m.feeds[i] else {
            self.cmds.push(Cmd::Panel(None));
            return;
        };
        let words = m.w;
        ui.p.fill(r, 0.0, ui.t.panel);
        ui.p.line((r.x, r.y), (r.x, r.bottom()), ui.t.line, 1.0);
        if ui.input.pressed && ui.over(&r) {
            self.press_at = None;
        }
        let (x, w) = (r.x + 20.0, r.w - 40.0);
        let content = 560.0 + if m.two() { 48.0 } else { 0.0 };
        let max = (content - (r.h - 56.0)).max(0.0);
        if ui.over(&r) && ui.input.wheel != 0.0 && !matches!(ui.active, a if a != 0) {
            self.scroll -= ui.input.wheel * 48.0;
        }
        self.scroll = self.scroll.clamp(0.0, max);
        ui.p.push_clip(Rect::new(r.x, r.y + 52.0, r.w, r.h - 52.0));
        let mut y = r.y + 56.0 - self.scroll.round();
        if m.two() {
            let names: Vec<&str> = m.feeds.iter().flatten().map(|f| f.name.as_str()).collect();
            if let Some(n) = ui.segmented("panel-who", Rect::new(x, y, w, 34.0), &names, i) {
                self.cmds.push(Cmd::Panel(Some(n)));
            }
            y += 48.0;
        }
        let v = f.view;
        let mut nv = v;
        // 切り抜き。元の絵の上で枠を動かす
        let (fw, fh) = View { turns: v.turns, ..View::default() }.size(f.size.0.max(1) as f32, f.size.1.max(1) as f32);
        let box_ = Rect::new(x, y, w, 190.0);
        ui.p.fill(box_, 8.0, ui.t.control);
        let pic = receiver_core::layout::fit(box_.inset(14.0), fw, fh);
        if let Some(t) = &f.thumb {
            ui.p.picture(t, pic, 0.0);
        }
        let c = Rect::new(pic.x + pic.w * v.crop[0], pic.y + pic.h * v.crop[1], pic.w * (1.0 - v.crop[0] - v.crop[2]), pic.h * (1.0 - v.crop[1] - v.crop[3]));
        let shade = Color(0.0, 0.0, 0.0, 0.62);
        ui.p.fill(Rect::new(pic.x, pic.y, pic.w, c.y - pic.y), 0.0, shade);
        ui.p.fill(Rect::new(pic.x, c.bottom(), pic.w, pic.bottom() - c.bottom()), 0.0, shade);
        ui.p.fill(Rect::new(pic.x, c.y, c.x - pic.x, c.h), 0.0, shade);
        ui.p.fill(Rect::new(c.right(), c.y, pic.right() - c.right(), c.h), 0.0, shade);
        ui.p.stroke(c, 0.0, ui.t.accent, 1.5);
        let (ax, ay) = ui.input.at;
        let edges = [(c.x, c.y + c.h / 2.0), (c.x + c.w / 2.0, c.y), (c.right(), c.y + c.h / 2.0), (c.x + c.w / 2.0, c.bottom())];
        for (e, p) in edges.iter().enumerate() {
            let side = e % 2 == 0;
            let q = if side { Rect::new(p.0 - 3.0, p.1 - 12.0, 6.0, 24.0) } else { Rect::new(p.0 - 12.0, p.1 - 3.0, 24.0, 6.0) };
            ui.p.fill(q, 3.0, ui.t.accent);
            let hit = if side { Rect::new(p.0 - 9.0, c.y, 18.0, c.h) } else { Rect::new(c.x, p.1 - 9.0, c.w, 18.0) };
            if ui.over(&hit) && self.drag.is_none() {
                ui.cursor = if side { Cursor::SizeWE } else { Cursor::SizeNS };
                if ui.input.pressed && ui.active == 0 {
                    self.drag = Some(Drag::Crop { edge: e as u8, start: v.crop, at: (ax, ay) });
                    ui.active = id("crop");
                }
            }
        }
        if v.zoom > 1.0 && self.drag.is_none() && ui.active == 0 && ui.over(&c) {
            ui.cursor = Cursor::Move;
            if ui.input.pressed {
                self.drag = Some(Drag::Pan { start: v.center, at: (ax, ay) });
                ui.active = id("pan");
            }
        }
        if v.zoom > 1.0 {
            // 拡大して見えている範囲
            let (zw, zh) = (c.w / v.zoom, c.h / v.zoom);
            ui.p.stroke(Rect::new(c.x + (c.w - zw) * v.center.0, c.y + (c.h - zh) * v.center.1, zw, zh), 0.0, ui.t.ink, 1.0);
        }
        match self.drag {
            Some(Drag::Crop { edge, start, at }) => {
                ui.cursor = if edge % 2 == 0 { Cursor::SizeWE } else { Cursor::SizeNS };
                let d = [(ax - at.0) / pic.w, (ay - at.1) / pic.h, -(ax - at.0) / pic.w, -(ay - at.1) / pic.h][edge as usize];
                nv.crop[edge as usize] = (start[edge as usize] + d).clamp(0.0, MAX_CROP);
            }
            Some(Drag::Pan { start, at }) => {
                ui.cursor = Cursor::Move;
                let (rx, ry) = (c.w - c.w / v.zoom, c.h - c.h / v.zoom);
                nv.center = ((start.0 + (ax - at.0) / rx.max(1.0)).clamp(0.0, 1.0), (start.1 + (ay - at.1) / ry.max(1.0)).clamp(0.0, 1.0));
            }
            _ => {}
        }
        if matches!(self.drag, Some(Drag::Crop { .. } | Drag::Pan { .. })) && !ui.input.down {
            self.drag = None;
        }
        y += 202.0;
        let half = (w - 8.0) / 2.0;
        if ui.icon_label("rotate", Rect::new(x, y, half, 36.0), glyph::ROTATE, words.t("90° 回す", "Rotate 90°"), Look::Plain) {
            nv = turn(nv);
        }
        // 左右反転は、押した状態が残る切り替え
        let q = Rect::new(x + half + 8.0, y, half, 36.0);
        if ui.button("mirror", q, words.t("左右反転", "Flip"), if v.mirror { Look::Primary } else { Look::Plain }) {
            nv.mirror = !v.mirror;
            nv.crop.swap(0, 2);
        }
        y += 52.0;
        let label = |ui: &Ui, y: f32, a: &str, b: String| {
            ui.p.text(Rect::new(x, y, w, 22.0), a, Font::new(13.0), ui.t.soft);
            ui.p.text(Rect::new(x, y, w, 22.0), &b, Font::new(13.0).weight(500).right().tabular(), ui.t.ink);
        };
        let bar = |y: f32| Rect::new(x - 8.0, y + 20.0, w + 16.0, 28.0);
        label(ui, y, words.t("拡大", "Zoom"), format!("{:.0}%", v.zoom * 100.0));
        if let Some(z) = ui.slider("zoom", bar(y), (v.zoom - 1.0) / (MAX_ZOOM - 1.0), 0.05) {
            nv.zoom = 1.0 + z * (MAX_ZOOM - 1.0);
        }
        y += 58.0;
        label(ui, y, words.t("音量", "Volume"), if f.muted { words.t("消音中", "Muted").into() } else { format!("{:.0}%", f.volume * 100.0) });
        let b = bar(y);
        if ui.icon_button("p-mute", Rect::new(x - 8.0, b.y - 2.0, 36.0, 32.0), if f.muted { glyph::MUTE } else { glyph::VOLUME }, if f.muted { words.t("音を出す", "Unmute") } else { words.t("消音", "Mute") }, false) {
            self.cmds.push(Cmd::Mute(i));
        }
        if let Some(s) = ui.slider("p-volume", Rect::new(b.x + 38.0, b.y, b.w - 38.0, b.h), if f.muted { 0.0 } else { f.volume }, 0.05) {
            self.cmds.push(Cmd::Volume(i, s));
        }
        y += 58.0;
        // 0 付近を細かく動かせるよう、二乗で割り当てる
        const D: f32 = 1000.0;
        label(ui, y, words.t("わざと遅らせる", "Extra delay"), format!("{} ms", f.delay_ms));
        if let Some(s) = ui.slider("delay", bar(y), (f.delay_ms as f32 / D).min(1.0).sqrt(), 0.02) {
            self.cmds.push(Cmd::Delay(i, (s * s * D / 5.0).round() as u32 * 5));
        }
        y += 48.0;
        let s = words.t("2台の映像や音がずれるとき、先に進んでいる方を遅らせます", "If two devices drift apart, delay the one that is ahead");
        ui.p.text(Rect::new(x, y, w, 40.0), s, Font::new(12.0).wrap(), ui.t.soft);
        y += 50.0;
        if ui.button("reset", Rect::new(x, y, half, 36.0), words.t("元に戻す", "Reset"), Look::Plain) {
            nv = View::default();
            self.cmds.push(Cmd::Delay(i, 0));
        }
        if ui.button("cut", Rect::new(x + half + 8.0, y, half, 36.0), words.t("接続を切る", "Disconnect"), Look::Danger) {
            self.cmds.push(Cmd::Disconnect(i));
        }
        ui.p.pop_clip();
        // 見出しは送っても残す
        ui.p.text(Rect::new(x, r.y + 8.0, w - 40.0, 40.0), words.t("映像の調整", "Adjust video"), Font::new(15.0).weight(600), ui.t.ink);
        if ui.icon_button("p-close", Rect::new(r.right() - 48.0, r.y + 10.0, 36.0, 36.0), glyph::CLOSE, words.t("閉じる", "Close"), false) {
            self.cmds.push(Cmd::Panel(None));
        }
        if max > 0.0 {
            let track = r.h - 60.0;
            let th = (track * track / (track + max)).max(24.0);
            ui.p.fill(Rect::new(r.right() - 7.0, r.y + 56.0 + (track - th) * self.scroll / max, 3.0, th), 1.5, ui.t.press);
        }
        if nv != v {
            self.cmds.push(Cmd::View(i, nv.sane()));
        }
    }

    fn toasts(&mut self, ui: &mut Ui, m: &Model, at: &mut impl FnMut(f64)) -> bool {
        let (w, _) = ui.p.dips();
        let mut y = if m.phase == Phase::Live { 12.0 } else { 52.0 };
        let mut any = false;
        ui.t = OVER;
        for t in &m.toasts {
            let left = t.until - ui.now;
            if left > 220.0 {
                at(t.until - 220.0);
            }
            let k = id(("toast", t.id));
            if !ui.known(k) {
                ui.preset(k, 0.0);
            }
            let a = ui.ease(k, (left > 220.0) as u8 as f32, 160.0);
            if a <= 0.0 {
                continue;
            }
            any = true;
            let f = Font::new(13.0).weight(500);
            let bw = t.action.as_ref().map_or(0.0, |b| ui.p.measure(&b.0, f, 300.0).0 + 28.0);
            let tw = ui.p.measure(&t.text, f, 2000.0).0.min(w - 24.0 - 58.0 - bw);
            let bw_all = tw + 58.0 + bw;
            let r = Rect::new(((w - bw_all) / 2.0).round(), y - (1.0 - a) * 10.0, bw_all, 42.0);
            ui.p.push_fade(a);
            ui.p.shadow(r, 12.0, 10.0, 0.22);
            ui.p.fill(r, 12.0, rgb(0x16201F));
            let (g, c) = match t.tone {
                Tone::Good => (glyph::CHECK, ui.t.accent),
                Tone::Info => (0xE946, ui.t.soft),
                Tone::Bad => (glyph::WARN, ui.t.danger),
            };
            ui.p.icon(Rect::new(r.x + 14.0, r.y, 18.0, r.h), g, 14.0, c);
            ui.p.text(Rect::new(r.x + 42.0, r.y, tw + 4.0, r.h), &t.text, f, ui.t.ink);
            if let Some((s, c)) = &t.action {
                let q = Rect::new(r.right() - bw - 6.0, r.y + 5.0, bw, 32.0);
                if ui.button(("toast-b", t.id), q, s, Look::Quiet) {
                    self.cmds.push(c.clone());
                }
            }
            ui.p.pop_fade(a);
            y += 50.0 * a;
        }
        any
    }

    /// 通知が増えたときなど、操作部を少しの間見せる。
    pub fn wake(&mut self, now: f64) {
        self.last_move = now;
    }
}

/// 表示を時計回りに 90 度回す。切り抜きの辺も一緒に回す。
pub fn turn(v: View) -> View {
    let c = v.crop;
    View {
        turns: (v.turns + if v.mirror { 3 } else { 1 }) % 4,
        crop: [c[3], c[0], c[1], c[2]],
        center: (1.0 - v.center.1, v.center.0),
        ..v
    }
}

/// 「画面ミラーリング」の印。四角が 2 枚重なった形。
fn screens(p: &Painter, x: f32, y: f32, u: f32, c: Color, back: Color) {
    let a = Rect::new(x - 11.0 * u, y - 8.0 * u, 16.0 * u, 11.0 * u);
    let b = Rect::new(x - 5.0 * u, y - 3.0 * u, 16.0 * u, 11.0 * u);
    p.stroke(a, 3.0 * u, c, 1.8 * u);
    p.fill(b, 3.0 * u, back);
    p.stroke(b, 3.0 * u, c, 1.8 * u);
}
