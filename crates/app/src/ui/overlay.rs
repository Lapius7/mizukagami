//! 映像に重ねる画面。待機の案内、PIN、操作部、調整、計測、通知。

use super::kit::*;
use super::model::*;
use super::paint::*;
use super::deck::{clock, arrange_icon, arrange_name, draw_item, item_name, stat_names, Deck, WIDTH};
use receiver_core::layout::{wipe_at, Rect, MIN_KEEP, WIPE_MAX, WIPE_MIN};
use receiver_core::settings::{Action, ArrangeKey, Corner, Dock, Item, Settings, STATS};
use windows_numerics::Matrix3x2;

const STEP: f64 = 3400.0;
/// 案内の動きは、この回数だけ見せたら止める。
const STEPS: u32 = 3;
/// 端末の画面をなぞる動きの長さ。
const SWIPE: f64 = 900.0;

pub struct Overlay {
    pub cmds: Vec<Cmd>,
    last_move: f64,
    last_at: (f32, f32),
    step: u32,
    step_at: f64,
    drag: Option<Drag>,
    press_at: Option<(f32, f32)>,
    phase: Option<Phase>,
    phase_at: f64,
    /// 映像が出る直前に見せていた待機画面を、薄くして消す。
    veil: Option<Phase>,
    /// 重ねた窓に出す物がある。
    pub visible: bool,
    /// 本体の窓に描く物がある。
    pub page_visible: bool,
    /// 操作パネルの場所。
    pub deck_at: Option<Rect>,
    /// 映像から待機画面へ移るところ。
    from_live: bool,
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
            step: 0,
            step_at: 0.0,
            drag: None,
            press_at: None,
            phase: None,
            phase_at: 0.0,
            veil: None,
            visible: false,
            page_visible: true,
            deck_at: None,
            from_live: false,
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
                self.stats(ui, m, 0.0, w);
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
                let swipe = self.step % 3 == 0 && now < self.step_at + SWIPE && ui.p.dips().0 >= 760.0;
                next = Some(if swipe { now + 33.0 } else { self.step_at + STEP });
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
        ui.t = OVER;
        if m.phase == Phase::Live {
            shown |= self.live(ui, m, deck, set, &mut at);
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
            // 動きは毎秒 120 回まで
            return Some(ui.now + 8.0);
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
        // ゆっくり広がる波なので、毎秒 30 回で足りる。映像の始まりと重なるため、描く量を抑える
        if !ui.still {
            let t = ui.now + 33.0;
            ui.again = Some(ui.again.map_or(t, |a| a.min(t)));
        }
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
                let go = if ui.still { 1.0 } else { (((ui.now - self.step_at) / SWIPE) as f32).clamp(0.0, 1.0) };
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
            w.t("画面の右上から下へスワイプ", "Swipe down from the top-right corner"),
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
                    Problem::Discovery => w.t("iPhone から見つけられない状態です。設定で接続先を選び直してください", "iPhone cannot find this PC. Choose the adapter in Settings").to_string(),
                },
            ),
            (None, Some(h)) => (
                glyph::WIFI,
                t.accent,
                match h {
                    Hint::Found => w.t("端末がこの PC を見つけました。選んでも進まないときは、もう一度選んでください", "A device found this PC. If nothing happens, choose it again"),
                    Hint::Reached => w.t("端末とつながりました。端末の操作か準備を待っています", "Reached a device. Waiting for it to continue"),
                    Hint::Paired | Hint::Slow | Hint::Broken => w.t("番号を確認しました。端末がつなぎ直すのを待っています", "Code accepted. Waiting for the device to reconnect"),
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
        let next = m.w.t("この端末は次から番号なしでつながります", "This device won’t need a code next time");
        let retry = m.w.t("入力欄が出ないときは、端末でもう一度選んでください。3分で待機に戻ります", "No prompt? Choose this PC again. The code expires in 3 minutes");
        let y = Self::notes(ui, Rect::new(r.x + 2.0, horizon + 24.0, r.w, 0.0), &[if m.pin_each { "" } else { next }, retry, s]);
        if ui.button("cancel-pin", Rect::new(r.x + 2.0, y + 16.0, 116.0, 36.0), m.w.t("キャンセル", "Cancel"), Look::Plain) {
            self.cmds.push(Cmd::CancelPin);
        }
    }

    /// 水面の下の案内。幅に入らないときは、まず文の切れ目で分ける。使った下端を返す。
    fn notes(ui: &Ui, r: Rect, all: &[&str]) -> f32 {
        let f = Font::new(14.0);
        let mut y = r.y;
        for s in all.iter().filter(|s| !s.is_empty()) {
            let whole = ui.p.measure(s, f, 4000.0).0 <= r.w;
            let s = if whole { s.to_string() } else { s.replace('。', "。\n").replace(". ", ".\n").replace("? ", "?\n") };
            for q in s.lines() {
                let n = (ui.p.measure(q, f.wrap(), r.w).1 / f.line()).round().max(1.0);
                if n > 1.0 {
                    ui.p.text(Rect::new(r.x, y + 2.0, r.w, n * f.line()), q, f.wrap(), ui.t.soft);
                    y += n * f.line() + 4.0;
                } else {
                    ui.p.text(Rect::new(r.x, y, r.w, 24.0), q, f, ui.t.soft);
                    y += 24.0;
                }
            }
        }
        y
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
        let broken = m.hint == Some(Hint::Broken);
        let s = if broken { m.w.t("この PC では、届いた映像を復号できません", "This PC cannot decode the incoming video") } else if slow { m.w.t("映像がまだ届いていません。届かなければ自動で待機に戻ります", "No video yet. This returns to waiting if none arrives") } else { m.w.t("まもなく映ります", "Your screen will appear shortly") };
        let more = if slow || broken {
            if broken { m.w.t("設定の「映像」で「H.265 を使う」を切るか、別の GPU を選んでください", "In Settings → Video, turn off H.265 or choose another GPU") } else { m.w.t("戻ったら、端末の一覧からもう一度選んでください", "Then choose this PC again on the device") }
        } else {
            ""
        };
        Self::notes(ui, Rect::new(r.x + 2.0, horizon + 24.0, r.w, 0.0), &[s, more]);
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
            if put(ui, "settings", glyph::SETTINGS, m.w.t("設定", "Settings").to_string() + &k(Action::Settings), 40.0) {
                self.cmds.push(Cmd::Do(Action::Settings));
            }
            if w > 420.0 {
                let s = m.w.t("水鏡", receiver_core::brand::NAME);
                ui.p.text(Rect::new(24.0, 8.0, 200.0, 32.0), s, Font::new(13.0).weight(600), ui.t.soft);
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
        let a = ui.ease(id("bar"), on as u8 as f32, if on { 120.0 } else { 220.0 });

        // 副画面の枠と操作
        if a > 0.0 && m.arrange == ArrangeKey::Wipe && m.two() && !m.wipe.hidden {
            if let Some(px) = m.feeds[1].as_ref().and_then(|f| f.rect) {
                let r = Rect::new(px.x / scale, px.y / scale, px.w / scale, px.h / scale);
                ui.p.push_fade(a);
                self.wipe(ui, m, r, (w * scale, h * scale));
                ui.p.pop_fade(a);
            }
        }
        if let Some(q) = m.panel.and_then(|i| m.feeds[i].as_ref()?.rect).filter(|_| m.two() && deck_w < w && a > 0.0) {
            // どちらの映像を直しているか
            ui.p.stroke(Rect::new(q.x / scale, q.y / scale, q.w / scale, q.h / scale).inset(1.0), 0.0, ui.t.accent.a(a), 2.0);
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
            self.guest(ui, m, p, vx0, w - deck_w);
        }
        if m.stats && !m.stats_shared {
            self.stats(ui, m, vx0, w - deck_w);
            shown = true;
        }
        if a > 0.0 {
            shown = true;
            ui.p.push_fade(a);
            let bw = if m.full || m.frameless { 0.0 } else if w > 420.0 { 120.0 } else { 80.0 };
            if bw > 0.0 && (deck_w == 0.0 || left && deck_w < w) {
                let r = Rect::new(w - bw - 12.0, 4.0, bw + 8.0, 40.0);
                ui.p.fill(r, 10.0, ui.t.paper);
                self.chrome(ui, m, w, false);
            }
            if deck_w < w {
                self.bar(ui, m, vx0, w - deck_w, h);
            }
            ui.p.pop_fade(a);
        }
        if m.deck {
            shown = true;
            let pal = std::mem::replace(&mut ui.t, if m.dark { DARK } else { LIGHT });
            if ui.input.pressed && ui.over(&panel) {
                self.press_at = None;
            }
            deck.draw(ui, m, set, panel, &mut self.cmds);
            ui.t = pal;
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
        let room = w - 24.0 - 16.0 - chip_w;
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
        let total = 16.0 + chip_w + list.iter().map(|i| wide(*i)).sum::<f32>() + if rest.is_empty() { 0.0 } else { 40.0 };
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
        if let Some(s) = &unseen {
            let q = cell(chip_w);
            if ui.icon_button("unseen", Rect::new(q.x + 2.0, q.y, q.w - 4.0, q.h), 0, &(words.t("隠している映像を画面に戻す", "Bring the hidden screen back").to_string() + &k(Action::HideWipe)), true) {
                self.cmds.push(Cmd::ShowSub);
            }
            ui.p.icon(Rect::new(q.x + 10.0, q.y, 18.0, q.h), glyph::SHOW, 15.0, ui.t.accent);
            ui.p.text(Rect::new(q.x + 34.0, q.y, q.w - 40.0, q.h), s, chip, ui.t.ink);
        }
        for i in list {
            let q = cell(wide(i));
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
                    if ui.icon_button("rec", q, 0, &tip, false) {
                        self.cmds.push(Cmd::Do(Action::Record));
                    }
                    match m.rec {
                        None => draw_item(ui, i, q, ui.t.ink),
                        Some(rec) => {
                            let (cx, cy) = (q.x + 20.0, q.y + q.h / 2.0);
                            ui.p.fill(Rect::new(cx - 5.0, cy - 5.0, 10.0, 10.0), 2.5, rgb(0xF0565B).a(if rec.paused { 0.5 } else { 1.0 }));
                            let s = if rec.waiting { words.t("準備中", "Ready…").to_string() } else { clock(rec.secs) };
                            ui.p.text(Rect::new(q.x + 34.0, q.y, q.w - 38.0, q.h), &s, Font::new(13.0).weight(600).tabular(), if rec.paused { ui.t.soft } else { ui.t.ink });
                        }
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
            if let Some(i) = ui.menu("more", cell(40.0), glyph::MORE, words.t("その他", "More"), &names) {
                self.cmds.extend(list.into_iter().nth(i).map(|l| l.1));
            }
        }
        // 操作部を出したときだけ見せる、控えめな案内。音のない場面とは区別できないので、言い切らない
        if m.feeds.iter().flatten().any(|f| f.quiet && !f.muted) && !m.toasts.iter().any(|t| matches!(t.action, Some((_, Cmd::Again(_))))) {
            let f = Font::new(12.5).weight(500);
            let (long, short) = (words.t("端末から音が届いていません。鳴るはずの場面なら、つなぎ直すと戻ります", "No sound from the device. If there should be some, reconnect"), words.t("音が届いていません", "No sound"));
            let s = if ui.p.measure(long, f, 2000.0).0 + 64.0 <= w { long } else { short };
            let bw = (ui.p.measure(s, f, 2000.0).0 + 44.0).ceil();
            let q = Rect::new(x0 + ((w - bw) / 2.0).round(), r.y - 38.0, bw, 30.0);
            ui.p.fill(q, 10.0, ui.t.paper);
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
        ui.p.fill(r, 10.0, ui.t.paper);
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
        // 開いているパネルに重ねない
        let (x0, w) = match self.deck_at.filter(|d| m.deck && m.phase == Phase::Live && d.w < w) {
            Some(d) => (if d.x == 0.0 { d.w } else { 0.0 }, w - d.w),
            None => (0.0, w),
        };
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
            // 収まらない文は折り返す
            let long = ui.p.measure(&t.text, f, 2000.0).0 > tw;
            let h = if long { (ui.p.measure(&t.text, f.wrap(), tw).1.min(f.line() * 4.0) + 22.0).ceil().max(42.0) } else { 42.0 };
            let r = Rect::new(x0 + ((w - bw_all) / 2.0).round(), y - (1.0 - a) * 10.0, bw_all, h);
            ui.p.push_fade(a);
            ui.p.shadow(r, 12.0, 10.0, 0.22);
            ui.p.fill(r, 12.0, rgb(0x16201F));
            let (g, c) = match t.tone {
                Tone::Good => (glyph::CHECK, ui.t.accent),
                Tone::Info => (0xE946, ui.t.soft),
                Tone::Bad => (glyph::WARN, ui.t.danger),
            };
            ui.p.icon(Rect::new(r.x + 14.0, r.y, 18.0, r.h), g, 14.0, c);
            if long {
                ui.p.text(Rect::new(r.x + 42.0, r.y + 11.0, tw, r.h - 22.0), &t.text, f.wrap(), ui.t.ink);
            } else {
                ui.p.text(Rect::new(r.x + 42.0, r.y, tw + 4.0, r.h), &t.text, f, ui.t.ink);
            }
            if let Some((s, c)) = &t.action {
                let q = Rect::new(r.right() - bw - 6.0, r.y + ((h - 32.0) / 2.0).round(), bw, 32.0);
                if ui.button(("toast-b", t.id), q, s, Look::Quiet) {
                    self.cmds.push(c.clone());
                }
            }
            ui.p.pop_fade(a);
            y += (h + 8.0) * a;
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
fn screens(p: &Painter, x: f32, y: f32, u: f32, c: Color, back: Color) {
    let a = Rect::new(x - 11.0 * u, y - 8.0 * u, 16.0 * u, 11.0 * u);
    let b = Rect::new(x - 5.0 * u, y - 3.0 * u, 16.0 * u, 11.0 * u);
    p.stroke(a, 3.0 * u, c, 1.8 * u);
    p.fill(b, 3.0 * u, back);
    p.stroke(b, 3.0 * u, c, 1.8 * u);
}
