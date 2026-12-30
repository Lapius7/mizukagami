//! 映像に重ねる画面。待機の案内、PIN、操作部、調整、計測、通知。

use super::kit::*;
use super::model::*;
use super::paint::*;
use receiver_core::layout::{wipe_at, Rect, View, MIN_KEEP, WIPE_MAX, WIPE_MIN};
use receiver_core::settings::{Action, ArrangeKey};
use windows_numerics::Matrix3x2;

const HIDE_AFTER: f64 = 2200.0;
const STEP: f64 = 3400.0;
/// 切り抜きの欄の幅。
const PANEL: f32 = 312.0;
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
    /// 重ねた窓に出す物がある。
    pub visible: bool,
    /// 本体の窓に描く物がある。
    pub page_visible: bool,
    /// 切り抜きの欄に出す、映像全体の絵の大きさ(画素)。
    pub want: Option<(usize, u32, u32)>,
    /// 欄を左に置く。小さく重ねた映像を隠さない側にする。
    left: bool,
    /// 映像から待機画面へ移るところ。
    from_live: bool,
    opened: bool,
    /// 直前に矢印で動かした辺と時刻。
    nudge: (u8, f64),
}

#[derive(Clone, Copy)]
enum Drag {
    Wipe { dx: f32, dy: f32 },
    WipeSize { fx: f32, fy: f32, base: f32, size: f32 },
    Crop { edges: u8, start: [f32; 4], at: (f32, f32), moved: bool },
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
            visible: false,
            page_visible: true,
            want: None,
            left: false,
            from_live: false,
            opened: false,
            nudge: (0, -1e9),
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

    /// 1 枚描く前に、場面と操作の状態を進める。
    pub fn begin(&mut self, ui: &Ui, m: &Model, now: f64) {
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
            self.from_live = self.phase == Some(Phase::Live);
            self.phase = Some(m.phase.clone());
            self.phase_at = now;
        }
        let moved = ui.input.at != self.last_at;
        if (moved && ui.input.inside) || ui.input.pressed || ui.ring {
            self.last_move = now;
        }
        self.last_at = ui.input.at;
    }

    /// 本体の窓に、いま描く物があるか。ここに描いた物は、画面共有とスクリーンショットに写る。
    pub fn page_wanted(&self, m: &Model) -> bool {
        m.phase != Phase::Live || self.veil.is_some() || m.stats && m.stats_shared
    }

    /// 本体の窓に描く物。次に描くべき時刻を返す(`None` は、何か起きるまで描かなくてよい)。
    pub fn page(&mut self, ui: &mut Ui, m: &Model, paper: &Palette) -> Option<f64> {
        let now = ui.now;
        let mut next: Option<f64> = None;
        let mut shown = false;
        ui.t = *paper;
        if m.phase == Phase::Live {
            if let Some(v) = self.veil.clone() {
                let a = 1.0 - ((now - self.phase_at) as f32 / 320.0).clamp(0.0, 1.0);
                if a > 0.0 && !ui.still {
                    let e = a * a;
                    ui.p.push_fade(e);
                    self.welcome(ui, m, &v);
                    ui.p.pop_fade(e);
                    ui.busy = true;
                    shown = true;
                } else {
                    self.veil = None;
                }
            }
            if m.stats && m.stats_shared {
                ui.t = OVER;
                let w = ui.p.dips().0;
                self.stats(ui, m, w);
                shown = true;
            }
        } else {
            let a = ((now - self.phase_at) as f32 / 300.0).clamp(0.0, 1.0);
            if self.from_live && a < 1.0 && !ui.still {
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
                next = Some(self.step_at + STEP);
            }
            shown = true;
        }
        self.page_visible = shown;
        self.after(ui, next)
    }

    /// 重ねた窓に描く物。取り込みから外してあるので、画面共有には写らない。
    pub fn over(&mut self, ui: &mut Ui, m: &Model) -> Option<f64> {
        let mut next: Option<f64> = None;
        let mut at = |t: f64| next = Some(next.map_or(t, |n: f64| n.min(t)));
        let mut shown = false;
        ui.t = OVER;
        if m.phase == Phase::Live {
            shown |= self.live(ui, m, &mut at);
        } else if let Phase::Pin(p) = &m.phase {
            // 番号だけは、待機画面の上でも別の窓に描く
            let (r, horizon) = Self::column(ui, m);
            let paper = if m.dark { DARK } else { LIGHT };
            self.digits(ui, p, r, horizon, paper.ink);
            shown = true;
        }
        shown |= self.toasts(ui, m, &mut at);
        self.visible = shown;
        self.after(ui, next)
    }

    fn after(&mut self, ui: &mut Ui, next: Option<f64>) -> Option<f64> {
        if ui.busy {
            return Some(ui.now);
        }
        [next, ui.again].into_iter().flatten().reduce(f64::min)
    }

    /// 案内の文字を置く場所と、水面の高さ。
    fn column(ui: &Ui, _: &Model) -> (Rect, f32) {
        let (w, h) = ui.p.dips();
        let horizon = (h * 0.62).round();
        if w >= 760.0 && h >= 460.0 {
            let x = (w * 0.49).round();
            (Rect::new(x, 0.0, (w - x - 56.0).min(600.0), h), horizon)
        } else {
            (Rect::new(24.0, 0.0, w - 48.0, h), horizon)
        }
    }

    fn digits(&self, ui: &Ui, pin: &str, r: Rect, horizon: f32, c: Color) {
        let f = Self::digit(r.w);
        let y = horizon - f.line() - 8.0;
        let step = f.size * 0.72;
        for (i, d) in pin.chars().enumerate() {
            ui.p.text(Rect::new(r.x - 4.0 + i as f32 * step, y, step + 20.0, f.line()), &d.to_string(), f, c);
        }
    }
    fn digit(w: f32) -> Font {
        Font::new(if w > 380.0 { 104.0 } else { 64.0 }).weight(600).tabular()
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
            let (r, _) = Self::column(ui, m);
            match phase {
                Phase::Pin(p) => self.pin(ui, m, p, r, horizon),
                Phase::Connecting(n) => self.connecting(ui, m, n, r, horizon),
                _ => self.guide(ui, m, r, horizon, true),
            }
        } else {
            let (r, _) = Self::column(ui, m);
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
        let (g, c, s) = match (&m.problem, m.hint) {
            (Some(p), _) => (
                glyph::WARN,
                t.danger,
                match p {
                    Problem::NoNetwork => w.t("ネットワークにつながっていません。Wi‑Fi か LAN につないでください", "No network. Connect to Wi‑Fi or LAN").to_string(),
                    Problem::Port => w.t("受信を始められません。ほかの受信ソフトを終了してください", "Cannot start receiving. Close other AirPlay receivers").to_string(),
                    Problem::Gpu => w.t("映像の復号を始められません。設定で GPU を変えてください", "Video decoding failed. Try another GPU in Settings").to_string(),
                    Problem::Discovery => w.t("iPhone から見つけられない状態です。設定で接続先を選び直してください", "iPhone cannot find this PC. Choose the adapter in Settings").to_string(),
                },
            ),
            (None, Some(h)) => (
                glyph::WIFI,
                t.accent,
                match h {
                    Hint::Found => w.t("端末がこの PC を見つけました。選んでも進まないときは、もう一度選んでください", "A device found this PC. If nothing happens, choose it again"),
                    Hint::Reached => w.t("端末とつながりました。端末の操作か準備を待っています", "Reached a device. Waiting for it to continue"),
                    Hint::Paired | Hint::Slow => w.t("番号を確認しました。端末がつなぎ直すのを待っています", "Code accepted. Waiting for the device to reconnect"),
                }
                .to_string(),
            ),
            (None, None) => (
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
        let y = horizon - Self::digit(r.w).line() - 8.0;
        ui.p.text(Rect::new(r.x + 2.0, y - 18.0, r.w, 24.0), m.w.t("iPhone に入力する番号", "Enter this code on iPhone"), Font::new(14.0), t.soft);
        let s = if m.exposed {
            // この PC では外せないので、写ることを知らせたうえで出す
            self.digits(ui, pin, r, horizon, t.ink);
            m.w.t("この番号は画面共有に写ります。共有中なら、いったん止めてください", "This code is visible to screen shares. Pause sharing first")
        } else {
            m.w.t("番号は、画面共有とスクリーンショットには写りません", "The code is hidden from screen shares and screenshots")
        };
        ui.p.text(Rect::new(r.x + 2.0, horizon + 72.0, r.w, 24.0), s, Font::new(14.0), t.soft);
        let s = m.w.t("この端末は次から番号なしでつながります", "This device won’t need a code next time");
        ui.p.text(Rect::new(r.x + 2.0, horizon + 24.0, r.w, 24.0), s, Font::new(14.0), t.soft);
        let s = m.w.t("入力欄が出ないときは、端末でもう一度選んでください。3分で待機に戻ります", "No prompt? Choose this PC again. The code expires in 3 minutes");
        ui.p.text(Rect::new(r.x + 2.0, horizon + 48.0, r.w, 24.0), s, Font::new(14.0), t.soft);
        if ui.button("cancel-pin", Rect::new(r.x + 2.0, horizon + 112.0, 116.0, 36.0), m.w.t("キャンセル", "Cancel"), Look::Plain) {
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
        let slow = m.hint == Some(Hint::Slow);
        let s = if slow { m.w.t("映像がまだ届いていません。届かなければ自動で待機に戻ります", "No video yet. This returns to waiting if none arrives") } else { m.w.t("まもなく映ります", "Your screen will appear shortly") };
        ui.p.text(Rect::new(r.x + 2.0, horizon + 24.0, r.w, 24.0), s, Font::new(14.0), t.soft);
        if slow {
            let s = m.w.t("戻ったら、端末の一覧からもう一度選んでください", "Then choose this PC again on the device");
            ui.p.text(Rect::new(r.x + 2.0, horizon + 48.0, r.w, 24.0), s, Font::new(14.0), t.soft);
        }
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
        // 欄の横に映像を置けない窓では、欄を全面に出す
        let panel_w = if m.panel.is_none() { 0.0 } else if w < PANEL + 200.0 { w } else { PANEL };
        if m.panel.is_some() && !self.opened {
            self.scroll = 0.0;
            self.nudge = (0, -1e9);
        }
        if m.panel.is_none() || !self.opened {
            self.left = m.arrange == ArrangeKey::Wipe && m.unseen().is_none() && m.two() && m.wipe.x > 0.5;
        }
        self.want = None;
        let (px0, vx0) = if self.left { (0.0, panel_w) } else { (w - panel_w, 0.0) };

        // 副画面の枠と操作
        if a > 0.0 && m.arrange == ArrangeKey::Wipe && m.two() && !m.wipe.hidden {
            if let Some(px) = m.feeds[1].as_ref().and_then(|f| f.rect) {
                let r = Rect::new(px.x / scale, px.y / scale, px.w / scale, px.h / scale);
                ui.p.push_fade(a);
                self.wipe(ui, m, r, (w * scale, h * scale));
                ui.p.pop_fade(a);
            }
        }
        if let Some(q) = m.panel.and_then(|i| m.feeds[i].as_ref()?.rect).filter(|_| m.two() && panel_w < w) {
            // どちらの映像を直しているか
            ui.p.stroke(Rect::new(q.x / scale, q.y / scale, q.w / scale, q.h / scale).inset(1.0), 0.0, ui.t.accent, 2.0);
        }
        for i in 0..2 {
            let Some(f) = m.feeds[i].as_ref() else { continue };
            let a = ui.ease(id(("away", i)), f.away.is_some() as u8 as f32, 260.0);
            if let Some(q) = f.rect.filter(|_| a > 0.0) {
                shown = true;
                ui.p.push_fade(a);
                self.away(ui, m, f.away.unwrap_or(0.0), Rect::new(q.x / scale, q.y / scale, q.w / scale, q.h / scale));
                ui.p.pop_fade(a);
            }
        }
        if let Some(p) = &m.pin {
            shown = true;
            self.guest(ui, m, p, vx0, w - panel_w);
        }
        if m.stats && !m.stats_shared {
            self.stats(ui, m, w);
            shown = true;
        }
        if a > 0.0 {
            shown = true;
            ui.p.push_fade(a);
            let bw = if m.full || m.frameless { 0.0 } else if w > 420.0 { 120.0 } else { 80.0 };
            if bw > 0.0 && (panel_w == 0.0 || self.left && panel_w < w) {
                let r = Rect::new(w - bw - 12.0, 4.0, bw + 8.0, 40.0);
                ui.p.fill(r, 10.0, ui.t.paper);
                self.chrome(ui, m, w, false);
            }
            if panel_w < w {
                self.bar(ui, m, vx0, w - panel_w, h);
            }
            ui.p.pop_fade(a);
        }
        if let Some(i) = m.panel {
            shown = true;
            self.panel(ui, m, i, Rect::new(px0, 0.0, panel_w, h));
            if !self.opened {
                // 開いてすぐ、矢印だけでも枠を動かせるようにする
                ui.focus = id(("crop", 15u8));
            }
        }
        self.opened = m.panel.is_some();
        // ワイプや操作部に触れていなければ、窓を動かす・全画面にする
        if self.drag.is_none() && ui.active == 0 && ui.popup.is_none() {
            let free = panel_w == 0.0 || !Rect::new(px0, 0.0, panel_w, h).contains(ui.input.at.0, ui.input.at.1);
            let under = m.feeds.iter().rposition(|f| f.as_ref().and_then(|f| f.rect).is_some_and(|r| r.contains(ui.input.at.0 * scale, ui.input.at.1 * scale)));
            if ui.input.double && free {
                self.cmds.push(Cmd::Do(Action::Fullscreen));
            } else if ui.input.right && free {
                let i = under.unwrap_or(0);
                self.cmds.push(Cmd::Panel(if m.panel == Some(i) { None } else { Some(i) }));
            } else if ui.input.pressed && free && m.panel.is_some() && under.is_some() && under != m.panel {
                // 開いている間は、映像を押すとそちらに切り替わる
                self.cmds.push(Cmd::Panel(under));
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

    /// 切れた映像の上に出す案内。こちらからはつなげないので、端末ですることだけを書く。
    fn away(&self, ui: &Ui, m: &Model, secs: f32, r: Rect) {
        let f = Font::new(14.0).weight(600);
        let g = Font::new(12.5);
        let room = r.w - 24.0;
        let fits = |s: &str, f: Font| ui.p.measure(s, f, 2000.0).0 + 32.0 <= room;
        let head = m.w.t("つなぎ直しを待っています", "Waiting to reconnect");
        let head = if fits(head, f) { head } else { m.w.t("接続待ち", "Waiting") };
        let how = m.w.t("端末の「画面ミラーリング」から選ぶと続きます", "Choose this PC in Screen Mirroring to resume");
        let how = Some(how).filter(|s| secs >= 5.0 && fits(s, g));
        let w = ui.p.measure(head, f, 2000.0).0.max(how.map_or(0.0, |s| ui.p.measure(s, g, 2000.0).0)) + 32.0;
        let h = if how.is_some() { 62.0 } else { 40.0 };
        let q = Rect::new((r.x + (r.w - w) / 2.0).round(), (r.y + (r.h - h) / 2.0).round(), w.ceil(), h);
        ui.p.fill(q, 12.0, ui.t.paper);
        ui.p.text(Rect::new(q.x, q.y + if how.is_some() { 8.0 } else { 0.0 }, q.w, if how.is_some() { 24.0 } else { h }), head, f.center(), ui.t.ink);
        if let Some(s) = how {
            ui.p.text(Rect::new(q.x, q.y + 32.0, q.w, 22.0), s, g.center(), ui.t.soft);
        }
    }

    /// 映している間に、別の端末が番号を求めたとき。
    fn guest(&mut self, ui: &mut Ui, m: &Model, pin: &str, x0: f32, w: f32) {
        let bw = 300.0f32.min(w - 24.0);
        let r = Rect::new(x0 + ((w - bw) / 2.0).round(), 60.0, bw, 160.0);
        ui.p.shadow(r, 14.0, 12.0, 0.3);
        ui.p.fill(r, 14.0, rgb(0x16201F));
        if ui.input.pressed && ui.over(&r) {
            self.press_at = None;
        }
        ui.p.text(Rect::new(r.x + 20.0, r.y + 12.0, bw - 40.0, 24.0), m.w.t("つなぐ端末に入力する番号", "Enter this code on the new device"), Font::new(13.0), ui.t.soft);
        let f = Font::new(56.0).weight(600).tabular();
        for (i, c) in pin.chars().enumerate() {
            ui.p.text(Rect::new(r.x + 18.0 + i as f32 * 42.0, r.y + 34.0, 60.0, f.line()), &c.to_string(), f, ui.t.ink);
        }
        if ui.button("cancel-guest", Rect::new(r.x + 20.0, r.y + 114.0, 104.0, 32.0), m.w.t("キャンセル", "Cancel"), Look::Plain) {
            self.cmds.push(Cmd::CancelPin);
        }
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
        let rec_w = if m.rec.is_some() { 92.0 } else { 40.0 };
        // 狭い窓では、ほかの方法でも行える操作から省く
        let two = m.two();
        let mut parts = vec![("full", 40.0), ("mute", 40.0)];
        if !TRIAL {
            parts.extend([("shot", 40.0), ("rec", rec_w)]);
        }
        let mut total: f32 = 16.0 + parts.iter().map(|p| p.1).sum::<f32>();
        // 出していない 2 台目を戻す入口
        let unseen = m.unseen().map(|f| format!("{}{}", f.name, words.t(" を出す", ": show")));
        let chip = Font::new(13.0).weight(500);
        let chip_w = unseen.as_ref().map_or(0.0, |s| ui.p.measure(s, chip, 180.0).0.min(180.0) + 42.0).ceil();
        let mut want = vec![];
        if unseen.is_some() {
            want.push(("unseen", chip_w));
        }
        if !TRIAL {
            want.push(("settings", 40.0));
        }
        want.push(("adjust", 40.0));
        if two {
            want.push(("arrange", 122.0));
            want.push(("swap", 40.0));
        }
        want.extend([("volume", 104.0), ("top", 40.0), ("stats", 40.0)]);
        // 狭い窓で入りきらない操作は、「その他」にまとめる。画面から行えない操作を作らない
        let all = total + want.iter().map(|p| p.1).sum::<f32>() + 24.0 <= w;
        let mut rest = vec![];
        for p in want {
            if total + p.1 + 24.0 + if all { 0.0 } else { 40.0 } <= w {
                total += p.1;
                parts.push(p);
            } else if p.0 != "volume" {
                rest.push(p.0);
            }
        }
        if !all {
            total += 40.0;
        }
        let has = |n: &str| parts.iter().any(|p| p.0 == n);
        let r = Rect::new(x0 + ((w - total) / 2.0).round(), h - 64.0, total, 48.0);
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
        if let Some(s) = unseen.as_ref().filter(|_| has("unseen")) {
            let q = cell(chip_w);
            if ui.icon_button("unseen", Rect::new(q.x + 2.0, q.y, q.w - 4.0, q.h), 0, &(words.t("隠している映像を画面に戻す", "Bring the hidden screen back").to_string() + &k(Action::HideWipe)), true) {
                self.cmds.push(Cmd::ShowSub);
            }
            ui.p.icon(Rect::new(q.x + 10.0, q.y, 18.0, q.h), glyph::SHOW, 15.0, ui.t.accent);
            ui.p.text(Rect::new(q.x + 34.0, q.y, q.w - 40.0, q.h), s, chip, ui.t.ink);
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
        if has("adjust") && ui.icon_button("adjust", cell(40.0), glyph::CROP, &(words.t("切り抜きと向き", "Crop and rotate").to_string() + &k(Action::Crop)), m.panel.is_some()) {
            self.cmds.push(Cmd::Panel(if m.panel.is_some() { None } else { Some(0) }));
        }
        if has("top") && ui.icon_button("top", cell(40.0), glyph::PIN, &(words.t("いつも手前に置く", "Keep on top").to_string() + &k(Action::Topmost)), m.topmost) {
            self.cmds.push(Cmd::Do(Action::Topmost));
        }
        // 操作部を出したときだけ見せる、控えめな案内。音のない場面とは区別できないので、言い切らない
        let mut y = r.y;
        let mut note = |ui: &Ui, g: u16, long: &str, short: &str| {
            let f = Font::new(12.5).weight(500);
            let s = if ui.p.measure(long, f, 2000.0).0 + 64.0 <= w { long } else { short };
            let bw = (ui.p.measure(s, f, 2000.0).0 + 44.0).ceil();
            y -= 38.0;
            let q = Rect::new(x0 + ((w - bw) / 2.0).round(), y, bw, 30.0);
            ui.p.fill(q, 10.0, ui.t.paper);
            ui.p.icon(Rect::new(q.x + 10.0, q.y, 16.0, q.h), g, 13.0, ui.t.accent);
            ui.p.text(Rect::new(q.x + 32.0, q.y, bw - 36.0, q.h), s, f, ui.t.ink);
        };
        if m.feeds.iter().flatten().any(|f| f.quiet && !f.muted) {
            note(ui, glyph::MUTE, words.t("端末から音が届いていません。鳴るはずの場面なら、つなぎ直すと戻ります", "No sound from the device. If there should be some, reconnect"), words.t("音が届いていません", "No sound"));
        }
        if has("stats") && ui.icon_button("stats", cell(40.0), glyph::CHART, &(words.t("計測を表示", "Show statistics").to_string() + &k(Action::Stats)), m.stats) {
            self.cmds.push(Cmd::Do(Action::Stats));
        }
        if has("settings") && ui.icon_button("settings", cell(40.0), glyph::SETTINGS, &(words.t("設定", "Settings").to_string() + &k(Action::Settings)), false) {
            self.cmds.push(Cmd::Do(Action::Settings));
        }
        if !rest.is_empty() {
            let mut list: Vec<(String, Cmd)> = vec![];
            let mut add = |s: String, a: Option<Action>, c: Cmd| list.push((s + &a.map_or(String::new(), k), c));
            for n in &rest {
                match *n {
                    "unseen" => add(unseen.clone().unwrap_or_default(), Some(Action::HideWipe), Cmd::ShowSub),
                    "adjust" => add(words.t("切り抜きと向き", "Crop and rotate").into(), Some(Action::Crop), Cmd::Panel(Some(0))),
                    "arrange" => {
                        for (a, s) in [(ArrangeKey::Single, words.t("1台だけ", "One screen")), (ArrangeKey::Wipe, words.t("小さく重ねる", "Picture in picture")), (ArrangeKey::Side, words.t("左右に並べる", "Side by side"))] {
                            if a != m.arrange {
                                add(s.into(), None, Cmd::Arrange(a));
                            }
                        }
                    }
                    "swap" => add(words.t("2台を入れ替える", "Swap screens").into(), Some(Action::Swap), Cmd::Do(Action::Swap)),
                    "top" => add((if m.topmost { words.t("手前に置くのをやめる", "Stop keeping on top") } else { words.t("いつも手前に置く", "Keep on top") }).into(), Some(Action::Topmost), Cmd::Do(Action::Topmost)),
                    "stats" => add((if m.stats { words.t("計測を隠す", "Hide statistics") } else { words.t("計測を表示", "Show statistics") }).into(), Some(Action::Stats), Cmd::Do(Action::Stats)),
                    "settings" => add(words.t("設定", "Settings").into(), Some(Action::Settings), Cmd::Do(Action::Settings)),
                    _ => {}
                }
            }
            let names: Vec<String> = list.iter().map(|l| l.0.clone()).collect();
            if let Some(i) = ui.menu("more", cell(40.0), glyph::MORE, words.t("その他", "More"), &names) {
                self.cmds.extend(list.into_iter().nth(i).map(|l| l.1));
            }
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
        // 狭いときは、ほかの場所からも行える操作から省く
        let shown: &[&str] = match ((r.w - 14.0) / 34.0) as i32 {
            ..=2 => &["crop", "hide"],
            3 => &["swap", "crop", "hide"],
            4 => &["swap", "camera", "crop", "hide"],
            _ => &["mute", "swap", "camera", "crop", "hide"],
        };
        if r.w > 96.0 && r.h > 60.0 {
            let bw = shown.len() as f32 * 34.0 + 6.0;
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
                let k = |a: Action| if m.key(a).is_empty() { String::new() } else { format!("  {}", m.key(a)) };
                for (i, n) in shown.iter().enumerate() {
                    let (g, s, on, c) = match *n {
                        "mute" if f.muted => (glyph::MUTE, m.w.t("音を出す", "Unmute").to_string(), false, Cmd::Mute(1)),
                        "mute" => (glyph::VOLUME, m.w.t("消音", "Mute").to_string(), false, Cmd::Mute(1)),
                        "swap" => (glyph::SWAP, m.w.t("主画面にする", "Make main").to_string(), false, Cmd::Do(Action::Swap)),
                        "camera" => (glyph::CAMERA, m.w.t("カメラの操作部を隠す", "Hide camera controls").to_string() + &k(Action::Camera), f.camera, Cmd::Camera(1)),
                        "crop" => (glyph::CROP, m.w.t("切り抜きと向き", "Crop and rotate").to_string() + &k(Action::Crop), m.panel == Some(1), Cmd::Panel(if m.panel == Some(1) { None } else { Some(1) })),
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

    // ---- 切り抜きと向き ----

    /// 選んだ映像の全体に枠を重ね、残す範囲を決める。結果は、窓の映像にそのまま出る。
    fn panel(&mut self, ui: &mut Ui, m: &Model, i: usize, r: Rect) {
        let Some(f) = &m.feeds[i] else {
            self.cmds.push(Cmd::Panel(None));
            return;
        };
        let words = m.w;
        // 下の映像が透けると、枠の位置を読み違える
        ui.p.fill(r, 0.0, Color(ui.t.panel.0, ui.t.panel.1, ui.t.panel.2, 1.0));
        if ui.input.pressed && ui.over(&r) {
            self.press_at = None;
        }
        let two = m.two();
        let (x, w) = (r.x + 16.0, r.w - 32.0);
        let head = 52.0 + if two { 46.0 } else { 0.0 };
        const LOW: f32 = 224.0;
        let ph = (r.h - head - LOW).clamp(150.0, (w * 2.2).max(150.0));
        let max = (head + ph + LOW - r.h).max(0.0);
        if ui.over(&r) && ui.input.wheel != 0.0 && ui.active == 0 && max > 0.0 {
            self.scroll -= ui.input.wheel * 48.0;
            ui.input.wheel = 0.0;
        }
        self.scroll = self.scroll.clamp(0.0, max);
        ui.p.push_clip(Rect::new(r.x, r.y + 48.0, r.w, r.h - 48.0));
        // 見出しの下に送った部品は、押せないようにする
        ui.blocked = Some(Rect::new(r.x, r.y, r.w, 48.0));
        let mut y = r.y + 52.0 - self.scroll.round();
        if two {
            let names: Vec<&str> = m.feeds.iter().flatten().map(|f| f.name.as_str()).collect();
            if let Some(n) = ui.segmented("panel-who", Rect::new(x, y, w, 34.0), &names, i) {
                self.cmds.push(Cmd::Panel(Some(n)));
            }
            y += 46.0;
        }
        let v = f.view;
        let mut nv = v;
        let mut first = false;
        let (fw, fh) = View { turns: v.turns, ..View::default() }.size(f.size.0.max(1) as f32, f.size.1.max(1) as f32);
        let area = Rect::new(x, y, w, ph);
        ui.p.fill(area, 8.0, ui.t.control);
        let pic = receiver_core::layout::fit(area.inset(14.0), fw, fh);
        self.want = Some((i, (pic.w * ui.p.scale).round() as u32, (pic.h * ui.p.scale).round() as u32));
        match &f.thumb {
            Some(t) => ui.p.picture(t, pic, 0.0),
            None => ui.p.fill(pic, 0.0, ui.t.press),
        }
        (nv.crop, first) = self.frame(ui, v.crop, pic, first);
        y += ph + 4.0;
        let (sw, sh) = nv.size(f.size.0 as f32, f.size.1 as f32);
        ui.p.text(Rect::new(x, y, w, 22.0), words.t("残す範囲", "Kept area"), Font::new(12.0), ui.t.soft);
        ui.p.text(Rect::new(x, y, w, 22.0), &format!("{sw:.0} × {sh:.0}"), Font::new(12.0).weight(500).right().tabular(), ui.t.ink);
        y += 28.0;
        let g = if f.camera { glyph::CHECK } else { glyph::CAMERA };
        if ui.icon_label("camera", Rect::new(x, y, w, 36.0), g, words.t("カメラの操作部を隠す", "Hide camera controls"), if f.camera { Look::Primary } else { Look::Plain }) {
            self.cmds.push(Cmd::Camera(i));
        }
        y += 44.0;
        let half = (w - 8.0) / 2.0;
        let (a, b) = (|y: f32| Rect::new(x, y, half, 36.0), |y: f32| Rect::new(x + half + 8.0, y, half, 36.0));
        if ui.icon_label("rotate", a(y), glyph::ROTATE, words.t("90° 回す", "Rotate 90°"), Look::Plain) {
            (nv, first) = (v.turned(), true);
        }
        if ui.icon_label("mirror", b(y), if v.mirror { glyph::CHECK } else { glyph::SWAP }, words.t("左右反転", "Flip"), if v.mirror { Look::Primary } else { Look::Plain }) {
            (nv, first) = (v.flipped(), true);
        }
        y += 44.0;
        if ui.icon_label("undo", a(y), glyph::UNDO, words.t("元に戻す", "Undo"), if m.undo { Look::Plain } else { Look::Off }) && m.undo {
            self.cmds.push(Cmd::Undo(i));
        }
        let whole = v.crop == [0.0; 4] && v.zoom == 1.0;
        if ui.icon_label("whole", b(y), glyph::FULL, words.t("全体を表示", "Show all"), if whole { Look::Off } else { Look::Plain }) && !whole {
            (nv, first) = (View { crop: [0.0; 4], zoom: 1.0, ..v }, true);
        }
        y += 44.0;
        if ui.icon_button("p-mute", Rect::new(x - 6.0, y, 36.0, 32.0), if f.muted { glyph::MUTE } else { glyph::VOLUME }, if f.muted { words.t("音を出す", "Unmute") } else { words.t("消音", "Mute") }, false) {
            self.cmds.push(Cmd::Mute(i));
        }
        if let Some(s) = ui.slider("p-volume", Rect::new(x + 32.0, y, w - 24.0, 32.0), if f.muted { 0.0 } else { f.volume }, 0.05) {
            self.cmds.push(Cmd::Volume(i, s));
        }
        ui.blocked = None;
        ui.p.pop_clip();
        ui.p.text(Rect::new(x, r.y + 6.0, w - 40.0, 40.0), words.t("切り抜きと向き", "Crop and rotate"), Font::new(15.0).weight(600), ui.t.ink);
        if ui.icon_sized("p-close", Rect::new(r.right() - 44.0, r.y + 8.0, 36.0, 36.0), glyph::CLOSE, 11.0, words.t("閉じる  Esc", "Close  Esc"), false) {
            self.cmds.push(Cmd::Panel(None));
        }
        if max > 0.0 {
            let track = r.h - 60.0;
            let th = (track * track / (track + max)).max(24.0);
            ui.p.fill(Rect::new(r.right() - 7.0, r.y + 56.0 + (track - th) * self.scroll / max, 3.0, th), 1.5, ui.t.press);
        }
        if ui.input.keys.iter().any(|k| *k == Press { code: b'Z' as u16, mods: 1 }) && m.undo {
            self.cmds.push(Cmd::Undo(i));
        }
        if nv != v {
            self.cmds.push(Cmd::View(i, nv.sane(), first));
            if self.drag.is_none() {
                self.cmds.push(Cmd::ViewDone);
            }
        }
    }

    /// 残す範囲の枠。角と辺で大きさを、内側で位置を変える。(新しい切り抜き, 操作の始まりか)
    fn frame(&mut self, ui: &mut Ui, crop: [f32; 4], pic: Rect, mut first: bool) -> ([f32; 4], bool) {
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
        if let Some(Drag::Crop { edges, .. }) = self.drag {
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
        if hit != 0 && ui.input.pressed && ui.active == 0 && self.drag.is_none() {
            self.drag = Some(Drag::Crop { edges: hit, start: crop, at: (ax, ay), moved: false });
            ui.active = id("crop-drag");
            ui.focus = id(("crop", if hit.count_ones() == 2 { hit & 5 } else { hit }));
        }
        if let Some(Drag::Crop { edges, start, at, moved }) = &mut self.drag {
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
                self.drag = None;
                if done && new == crop {
                    self.cmds.push(Cmd::ViewDone);
                }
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

    fn toasts(&mut self, ui: &mut Ui, m: &Model, at: &mut impl FnMut(f64)) -> bool {
        let (w, _) = ui.p.dips();
        // 開いている欄の閉じるボタンに重ねない
        let side = if m.phase == Phase::Live && m.panel.is_some() && w >= PANEL + 200.0 { PANEL } else { 0.0 };
        let (x0, w) = (if self.left { side } else { 0.0 }, w - side);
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
            let r = Rect::new(x0 + ((w - bw_all) / 2.0).round(), y - (1.0 - a) * 10.0, bw_all, 42.0);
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

    /// 指に付いて動いている最中か。
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// 通知が増えたときなど、操作部を少しの間見せる。
    pub fn wake(&mut self, now: f64) {
        self.last_move = now;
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
fn screens(p: &Painter, x: f32, y: f32, u: f32, c: Color, back: Color) {
    let a = Rect::new(x - 11.0 * u, y - 8.0 * u, 16.0 * u, 11.0 * u);
    let b = Rect::new(x - 5.0 * u, y - 3.0 * u, 16.0 * u, 11.0 * u);
    p.stroke(a, 3.0 * u, c, 1.8 * u);
    p.fill(b, 3.0 * u, back);
    p.stroke(b, 3.0 * u, c, 1.8 * u);
}
