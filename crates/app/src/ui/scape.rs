//! 映像が来るまでの画面。水際に立つ端末と、その足元の水面で、いま何が起きているかを見せる。
//!
//! 端末の絵の画面は、映像が広がり始める場所でもある。`glass` で、その場所を表示側に渡す。

use super::kit::*;
use super::model::*;
use super::overlay::{screens, Overlay};
use super::paint::*;
use crate::stage::Port;
use receiver_core::layout::Rect;
use receiver_core::motion::{self, Curve};
use windows_numerics::Matrix3x2;

pub const STEP: f64 = 3400.0;
/// 案内の動きは、この回数だけ見せたら止める。
pub const STEPS: u32 = 3;
/// 端末の画面をなぞる動きの長さ。
pub const SWIPE: f64 = 900.0;

/// 窓の大きさごとの構図。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Form {
    /// 端末の横に、名前と手順を置く。
    Wide,
    /// 端末を上に、名前と手順を水面の下に置く。
    Tall,
    /// 低い窓。端末と名前だけを並べる。
    Low,
    /// 端末を置けない小さな窓。
    Word,
}

#[derive(Clone, Copy)]
pub struct Scape {
    pub form: Form,
    pub horizon: f32,
    /// 端末の外枠。
    pub body: Rect,
    /// 文字を置く範囲。
    pub text: Rect,
    /// 文字の下端(名前)と、番号を立てる線。
    pub base: f32,
}

/// 端末の絵の寸法。
struct Shell {
    u: f32,
    radius: f32,
    edge: f32,
}

/// 水面に広がる波 1 つ。
#[derive(Clone, Copy)]
pub struct Wave {
    pub at: f64,
    /// 端末の足元ではなく、番号の所から広がる。
    pub text: bool,
    pub from: f32,
    pub to: f32,
    pub ink: f32,
}

/// 端末の枠と、消えている画面の色。
fn shades(dark: bool) -> [Color; 2] {
    if dark { [rgb(0x4A605C), rgb(0x1B2625)] } else { [rgb(0x1D2B29), rgb(0xFBFDFC)] }
}

fn shell(r: &Rect, pad: bool) -> Shell {
    if pad {
        let u = r.h / 260.0;
        Shell { u, radius: 19.0 * u, edge: 8.0 * u }
    } else {
        let u = r.w / 160.0;
        Shell { u, radius: 26.0 * u, edge: 5.0 * u }
    }
}

pub fn scape((w, h): (f32, f32), pad: bool) -> Scape {
    let form = if w >= 760.0 && h >= 460.0 {
        Form::Wide
    } else if w < 760.0 && h >= 520.0 && h > w * 0.9 {
        Form::Tall
    } else if w >= 440.0 && h >= 260.0 {
        Form::Low
    } else {
        Form::Word
    };
    let horizon = (h * if form == Form::Tall { 0.45 } else { 0.62 }).round();
    // 端末の高さと幅。水際から少しだけ上げて、足元の影と離す
    let gap = if form == Form::Low { 6.0 } else { 10.0 };
    let fit = |tall: f32, wide: f32| {
        let k = if pad { 1.36 } else { 0.485 };
        let v = (tall * if pad { 0.90 } else { 1.0 }).min(wide / k);
        (v * k, v)
    };
    let (cx, (pw, ph), text) = match form {
        Form::Wide => {
            let x = (w * 0.49).round();
            (w * 0.265, fit((horizon - 66.0).min(350.0), w * 0.37), Rect::new(x, 0.0, (w - x - 56.0).min(600.0), h))
        }
        Form::Tall => {
            let tw = (w - 56.0).min(440.0);
            (w / 2.0, fit((horizon - 64.0).min(360.0), w - 72.0), Rect::new(((w - tw) / 2.0).round(), 0.0, tw, h))
        }
        Form::Low => {
            let s = fit(horizon - 56.0, w * 0.34);
            let x = (28.0 + s.0 + 30.0).round();
            (28.0 + s.0 / 2.0, s, Rect::new(x, 0.0, w - x - 24.0, h))
        }
        Form::Word => (0.0, (0.0, 0.0), Rect::new(24.0, 0.0, w - 48.0, h)),
    };
    let body = Rect::new((cx - pw / 2.0).round(), (horizon - ph - gap).round(), pw.round(), ph.round());
    let base = match form {
        Form::Wide | Form::Low => horizon - if form == Form::Wide { 34.0 } else { 18.0 },
        Form::Tall => horizon + 136.0,
        Form::Word => h / 2.0 + 28.0,
    };
    Scape { form, horizon, body, text, base }
}

impl Overlay {
    /// 待機画面の、端末の画面の場所(画素)と角の丸み。映像はここから広がり、ここへ戻る。
    pub fn glass(m: &Model, (w, h): (f32, f32), dpi: f32) -> Option<Port> {
        let k = dpi * Self::fill((w / dpi, h / dpi));
        let s = scape((w / k, h / k), m.pad);
        if s.form == Form::Word {
            return None;
        }
        let e = shell(&s.body, m.pad);
        let r = s.body.inset(e.edge);
        let [body, color] = shades(m.dark).map(|c| [c.0, c.1, c.2]);
        Some(Port { glass: Rect::new(r.x * k, r.y * k, r.w * k, r.h * k), radius: (e.radius - e.edge) * k, edge: e.edge * k, body, color })
    }

    /// `phase` の画面を描く。前の場面から移るところなら、文字を入れ替える。
    pub(super) fn welcome(&mut self, ui: &mut Ui, m: &Model, phase: &Phase) {
        let (w, h) = ui.p.dips();
        let t = ui.t;
        let s = scape((w, h), m.pad);
        let water = Rect::new(0.0, s.horizon, w, h - s.horizon);
        ui.p.fill(Rect::new(0.0, 0.0, w, h), 0.0, t.paper);
        ui.p.fill(water, 0.0, t.water);
        if s.form != Form::Word {
            let k: [f32; 3] = std::array::from_fn(|i| {
                let on = matches!(phase, Phase::Waiting) && self.step % 3 == i as u32;
                ui.go(id(("phone", i)), on as u8 as f32, motion::GUIDE)
            });
            // 影は、水のゆれの分だけ段ごとに横へずれる。下ほど粗く、大きくずれて消える
            let deep = if s.form == Form::Tall { 44.0 } else { s.body.h * 0.80 };
            // 波が広がっている間と、つないでいる間は、ゆれが強まる
            let stir = if ui.still { 0.0 } else { self.waves.iter().map(|v| motion::RIPPLE.after((ui.now - v.at) as f32)).filter(|k| *k > 0.0 && *k < 1.0).map(|k| (1.0 - k) * (k * 8.0).min(1.0)).fold(if matches!(phase, Phase::Connecting(_)) { 0.55 } else { 0.0 }, f32::max) };
            let beat = if stir > 0.0 { (ui.now / 230.0) as f32 } else { 0.0 };
            ui.p.push_clip(water);
            ui.p.push_fade(0.42);
            let (mut y, mut tall, mut i) = (0.0f32, 9.0f32, 0);
            while y < deep {
                let far = y / deep;
                let turn = i as f32 * 2.1;
                let x = (0.35 + 2.6 * far) * turn.sin() + stir * (0.8 + 3.2 * far) * (turn + beat).sin();
                ui.p.clip(Rect::new(0.0, s.horizon + y, w, tall), || {
                    ui.p.transform(Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: -1.0, M31: x, M32: s.horizon * 2.0 });
                    self.phone(ui, m, s.body, phase, k);
                    ui.p.transform(Matrix3x2::identity());
                });
                y += tall;
                tall *= 1.22;
                i += 1;
            }
            ui.p.pop_fade(0.42);
            ui.p.pop_clip();
            ui.p.gradient(Rect::new(0.0, s.horizon, w, deep), 0.0, t.water.a(0.05), t.water);
            ui.p.fill(Rect::new(0.0, s.horizon + deep - 1.0, w, h), 0.0, t.water);
            self.water(ui, phase, &s, w);
            // 映像が端末ごと広がっている間は、描かない。戻るときは、着く少し前から下に敷く
            let out = m.phase == Phase::Live && m.feeds.iter().flatten().any(|f| f.rect.is_some());
            let back = self.landing && !ui.still && ui.now - self.phase_at < (motion::LANDED - 40.0) as f64;
            ui.busy |= self.landing && !ui.still && ui.now - self.phase_at < 1000.0;
            if !out && !back {
                self.phone(ui, m, s.body, phase, k);
            }
        }
        let since = (ui.now - self.text_at) as f32;
        // 前の案内が下がって消えてから、次の案内が上がって出る
        if let Some(old) = self.was.clone().filter(|_| *phase == m.phase && !ui.still) {
            let a = 1.0 - motion::LEAVE.after(since);
            if a > 0.0 {
                ui.busy = true;
                ui.p.push_fade(a);
                self.words(ui, m, &old, &s);
                ui.p.pop_fade(a);
            } else {
                self.was = None;
                self.text_at = ui.now;
                self.risen = false;
            }
            if self.was.is_some() {
                self.frame(ui, m, w, phase);
                return;
            }
        }
        let since = (ui.now - self.text_at) as f32;
        let a = if self.risen || ui.still { 1.0 } else { motion::ENTER.after(since) };
        let y = if self.risen || ui.still { 0.0 } else { (1.0 - motion::RISE.after(since)) * 10.0 };
        if a < 1.0 || y.abs() > 0.05 {
            ui.busy = true;
            ui.p.push_fade(a);
            ui.p.push_shift(0.0, y);
            self.words(ui, m, phase, &s);
            ui.p.pop_pose();
            ui.p.pop_fade(a);
        } else {
            self.risen = true;
            self.words(ui, m, phase, &s);
        }
        self.frame(ui, m, w, phase);
    }

    fn words(&mut self, ui: &mut Ui, m: &Model, phase: &Phase, s: &Scape) {
        match phase {
            Phase::Pin(_) => self.pin(ui, m, s),
            Phase::Connecting(n) => self.connecting(ui, m, n, s),
            _ => self.guide(ui, m, s),
        }
    }

    fn frame(&mut self, ui: &mut Ui, m: &Model, w: f32, phase: &Phase) {
        if *phase != m.phase {
            return;
        }
        self.chrome(ui, m, w, true);
        if w <= 420.0 {
            return;
        }
        mark(&ui.p, 24.0, 24.0, ui.t.accent);
        if m.w.0 || m.name != receiver_core::brand::NAME {
            let s = m.w.t(receiver_core::brand::NAME_JA, receiver_core::brand::NAME);
            ui.p.text(Rect::new(41.0, 8.0, 200.0, 32.0), s, Font::new(13.0).weight(600), ui.t.soft);
        }
    }

    /// 水面の波。見つけられたとき、番号が出たとき、つないでいる間、映ったときに広がる。
    fn water(&mut self, ui: &mut Ui, phase: &Phase, s: &Scape, w: f32) {
        let t = ui.t;
        let foot = s.body.x + s.body.w / 2.0;
        let ring = |ui: &Ui, x: f32, r: f32, a: f32, pen: f32| {
            // 横から見た波なので、平たい楕円にする
            ui.p.transform(Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 0.17, M31: 0.0, M32: s.horizon * 0.83 });
            ui.p.ring(x, s.horizon, r, t.accent.a(a), pen);
            ui.p.transform(Matrix3x2::identity());
        };
        ui.p.push_clip(Rect::new(0.0, s.horizon, w, 4000.0));
        if matches!(phase, Phase::Connecting(_)) {
            // 横に案内があるときは、文字に掛かる前に消える広さにする
            let far = s.body.w * 1.1;
            let far = if s.form == Form::Tall { far } else { far.min(s.text.x + 24.0 - foot - s.body.w * 0.42) };
            for i in 0..3 {
                let k = if ui.still { 0.25 + i as f32 * 0.25 } else { (((ui.now - self.phase_at) / 2600.0) as f32 + i as f32 / 3.0).fract() };
                ring(ui, foot, s.body.w * 0.42 + k * far, (1.0 - k) * (k * 6.0).min(1.0) * 0.6, 2.4);
            }
            // ゆっくり広がる波なので、毎秒 30 回で足りる。映像の始まりと重なるため、描く量を抑える
            if !ui.still {
                let t = ui.now + 33.0;
                ui.again = Some(ui.again.map_or(t, |a| a.min(t)));
            }
        }
        let now = ui.now;
        self.waves.retain(|v| motion::RIPPLE.after((now - v.at) as f32) < 1.0);
        for v in &self.waves {
            let k = motion::RIPPLE.after((now - v.at) as f32);
            if k > 0.0 {
                let x = if v.text { s.text.x + Self::digit(s).size * 1.4 } else { foot };
                ring(ui, x, v.from + (v.to - v.from) * k, (1.0 - k) * v.ink, 2.4 + 3.0 * k);
            }
            ui.busy = true;
        }
        ui.p.pop_clip();
    }

    /// 端末の画面で、いま行う手順を見せる。
    fn phone(&self, ui: &Ui, m: &Model, r: Rect, phase: &Phase, k: [f32; 3]) {
        let (p, t) = (&ui.p, &ui.t);
        let e = shell(&r, m.pad);
        let u = e.u;
        let [body, glass] = shades(t.dark);
        p.fill(r, e.radius, body);
        p.stroke(r.inset(1.0 * u), e.radius - u, Color(1.0, 1.0, 1.0, 0.10), 1.0 * u);
        let s = r.inset(e.edge);
        p.fill(s, e.radius - e.edge, glass);
        let (vw, vh) = (s.w / u, s.h / u);
        let on = |x: f32, y: f32, w: f32, h: f32| Rect::new(s.x + x * u, s.y + y * u, w * u, h * u);
        let block = t.ink.a(if t.dark { 0.14 } else { 0.10 });
        let home = |a: f32| {
            let c = block.a(a);
            let (nx, ny, x0, y0, dx, dy, z) = if m.pad { (6, 3, 36.0, 40.0, (vw - 72.0 - 28.0) / 5.0, 50.0, 28.0) } else { (4, 4, 15.0, 44.0, 32.0, 36.0, 23.0) };
            for y in 0..ny {
                for x in 0..nx {
                    p.fill(on(x0 + x as f32 * dx, y0 + y as f32 * dy, z, z), z * 0.27 * u, c);
                }
            }
            if m.pad {
                let w = 176.0;
                p.fill(on((vw - w) / 2.0, vh - 46.0, w, 34.0), 12.0 * u, c);
            }
        };
        // 場面が変わったところでは、画面の中身も入れ替わる
        let a = if ui.still { 1.0 } else { motion::ENTER.after((ui.now - self.phase_at) as f32) };
        let first = if self.landing && !ui.still { motion::ENTER.after((ui.now - self.phase_at) as f32 - motion::LANDED) } else { 1.0 };
        if k[0] > 0.0 {
            // 右上の端から下へなぞる
            p.fade(k[0] * first, || {
                home(1.0);
                let sx = s.x + (vw - 26.0) * u;
                let (y0, y1) = (s.y + 14.0 * u, s.y + 138.0 * u);
                let go = if ui.still { 1.0 } else { (((ui.now - self.step_at) / SWIPE) as f32).clamp(0.0, 1.0) };
                let y = y0 + (y1 - y0) * Curve::Out.at(go);
                p.line((sx, y0), (sx, y), t.accent.a(0.35), 13.0 * u);
                p.circle(sx, y, 11.0 * u, t.accent);
                p.path(&[(sx - 4.0 * u, y - 2.0 * u), (sx, y + 2.5 * u), (sx + 4.0 * u, y - 2.0 * u)], false, None, Some((t.on_accent, 2.0 * u)));
            });
        }
        if k[1] > 0.0 {
            // コントロールセンター。「画面ミラーリング」だけを目立たせる
            p.fade(k[1], || {
                if m.pad {
                    home(0.45);
                }
                let (ox, oy) = if m.pad { (vw - 136.0, 20.0) } else { (14.0, 40.0) };
                let at = |x: f32, y: f32, w: f32, h: f32| on(ox + x, oy + y, w, h);
                p.fill(at(0.0, 0.0, 58.0, 58.0), 15.0 * u, block);
                p.fill(at(64.0, 0.0, 58.0, 58.0), 15.0 * u, block);
                p.fill(at(0.0, 64.0, 26.0, 26.0), 13.0 * u, block);
                p.fill(at(32.0, 64.0, 26.0, 26.0), 13.0 * u, block);
                p.fill(at(64.0, 64.0, 26.0, 58.0), 11.0 * u, block);
                p.fill(at(96.0, 64.0, 26.0, 58.0), 11.0 * u, block);
                for i in 0..4 {
                    p.fill(at(32.0 * i as f32, 128.0, 26.0, 26.0), 13.0 * u, block);
                }
                let b = at(0.0, 96.0, 58.0, 26.0);
                p.fill(b, 13.0 * u, t.accent);
                screens(p, b.x + b.w / 2.0, b.y + b.h / 2.0, 0.82 * u, t.on_accent, t.accent);
            });
        }
        if k[2] > 0.0 {
            // 一覧からこの受信名を選ぶ
            p.fade(k[2], || {
                if m.pad {
                    home(0.45);
                }
                let c = if m.pad { on(vw / 2.0 - 76.0, 56.0, 152.0, 124.0) } else { on(12.0, 84.0, 126.0, 118.0) };
                if m.pad {
                    p.fill(c, 16.0 * u, glass);
                }
                p.fill(c, 16.0 * u, block);
                screens(p, c.x + c.w / 2.0, c.y + 22.0 * u, 0.9 * u, t.ink, glass);
                let row = Rect::new(c.x + 8.0 * u, c.y + 44.0 * u, c.w - 16.0 * u, 28.0 * u);
                p.fill(row, 9.0 * u, t.accent);
                p.text(row.inset(5.0 * u), &m.name, Font::new(11.5 * u).weight(600).center(), t.on_accent);
                p.fill(Rect::new(row.x + 9.0 * u, row.bottom() + 15.0 * u, 62.0 * u, 7.0 * u), 3.5 * u, block);
            });
        }
        match phase {
            Phase::Pin(_) => p.fade(a, || {
                if m.pad {
                    home(0.45);
                }
                let c = if m.pad { on(vw / 2.0 - 63.0, 74.0, 126.0, 92.0) } else { on(12.0, 92.0, 126.0, 92.0) };
                if m.pad {
                    p.fill(c, 16.0 * u, glass);
                }
                p.fill(c, 16.0 * u, block);
                p.fill(Rect::new(c.x + 28.0 * u, c.y + 16.0 * u, 70.0 * u, 7.0 * u), 3.5 * u, block);
                for i in 0..4 {
                    let b = Rect::new(c.x + (12.0 + 27.0 * i as f32) * u, c.y + 40.0 * u, 21.0 * u, 30.0 * u);
                    p.fill(b, 6.0 * u, glass);
                    p.stroke(b, 6.0 * u, if i == 0 { t.accent } else { t.line }, 1.5 * u);
                }
            }),
            Phase::Connecting(_) => p.fade(a, || screens(p, s.x + s.w / 2.0, s.y + s.h / 2.0, (1.7 + 0.2 * a) * u, t.accent, glass)),
            _ => {}
        }
        if !m.pad {
            p.fill(on(52.0, 8.0, 46.0, 13.0), 6.5 * u, body);
        }
        let bar = if m.pad { 84.0 } else { 50.0 };
        p.fill(on((vw - bar) / 2.0, vh - 8.0, bar, 3.0), 1.5 * u, t.ink.a(0.35));
    }

    fn title(ui: &Ui, s: &Scape, label: &str, name: &str, most: f32) {
        let t = ui.t;
        let r = s.text;
        let mut size = if s.form == Form::Wide { most } else { most * 0.72 };
        while size > 24.0 && ui.p.measure(name, Font::new(size).weight(600), 4000.0).0 > r.w {
            size -= 2.0;
        }
        let f = Font::new(size).weight(600);
        ui.p.text(Rect::new(r.x + 2.0, s.base - f.line() - 28.0, r.w, 24.0), label, Font::new(14.0), t.soft);
        ui.p.text(Rect::new(r.x, s.base - f.line(), r.w + 4.0, f.line()), name, f, t.ink);
    }

    fn guide(&mut self, ui: &mut Ui, m: &Model, s: &Scape) {
        let t = ui.t;
        let w = m.w;
        let r = s.text;
        // 名前は、端末の一覧で探す文字。いちばん大きく見せる
        Self::title(ui, s, w.t("ミラーリング先の名前", "Look for this name"), &m.name, 62.0);
        let top = s.base.max(s.horizon);
        let room = r.h - top;
        let (g, c, note) = self.note(ui, m);
        if s.form == Form::Word || room < 150.0 {
            let y = if s.form == Form::Word { s.base + 6.0 } else { s.horizon + (room - 48.0) / 2.0 };
            let how = w.t("「画面ミラーリング」で選ぶと映ります", "Choose it in Screen Mirroring");
            ui.p.text(Rect::new(r.x + 2.0, y, r.w, 24.0), how, Font::new(13.5), t.ink);
            if m.problem.is_some() || m.hint.is_some() || s.form == Form::Low {
                ui.p.text(Rect::new(r.x + 2.0, y + 24.0, r.w, 24.0), &note, Font::new(12.5), c);
            }
            return;
        }
        let named = format!("{}{}{}", w.t("一覧から「", "Choose “"), m.name, w.t("」を選ぶ", "” from the list"));
        let list = [
            w.t("画面の右上から下へスワイプ", "Swipe down from the top-right corner"),
            w.t("「画面ミラーリング」を押す", "Tap Screen Mirroring"),
            named.as_str(),
        ];
        let lh = ((room - 74.0) / 3.0).clamp(26.0, 40.0);
        let y0 = top + ((room - 56.0 - lh * 3.0) / 2.0).max(8.0);
        for (i, line) in list.iter().enumerate() {
            let q = Rect::new(r.x - 12.0, y0 + lh * i as f32, r.w + 24.0, lh);
            if ui.over(&q) && self.step % 3 != i as u32 {
                self.step = i as u32;
                self.step_at = ui.now;
            }
            let on = ui.go(id(("step", i)), (self.step % 3 == i as u32) as u8 as f32, motion::GUIDE);
            ui.p.text(Rect::new(r.x + 2.0, q.y, 20.0, lh), &(i + 1).to_string(), Font::new(15.0).weight(600).tabular(), t.soft.mix(t.accent, on));
            // 太さを途中で変えると字の並びが揺れるので、2 つの太さを重ねて入れ替える
            let at = Rect::new(r.x + 28.0, q.y, r.w - 24.0, lh);
            if on < 1.0 {
                ui.p.text(at, line, Font::new(15.0), t.soft.a(1.0 - on));
            }
            if on > 0.0 {
                ui.p.text(at, line, Font::new(15.0).weight(600), t.ink.a(on));
            }
        }
        let y = r.h - 42.0;
        ui.p.icon(Rect::new(r.x, y, 18.0, 24.0), g, 14.0, c);
        ui.p.text(Rect::new(r.x + 28.0, y, r.w - 24.0, 24.0), &note.replace("iPhone", m.kind()), Font::new(13.0), c);
    }

    /// 待機中に知らせること。いまの問題、端末からの反応、つなぎ方の順に選ぶ。
    fn note(&self, ui: &Ui, m: &Model) -> (u16, Color, String) {
        let (w, t) = (m.w, ui.t);
        match (&m.problem, m.hint) {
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
        }
    }

    // ---- 番号 ----

    fn digit(s: &Scape) -> Font {
        Font::new(if s.form == Form::Wide && s.text.w > 380.0 { 108.0 } else if s.form == Form::Tall && s.text.w > 300.0 { 84.0 } else { 60.0 }).weight(600).tabular()
    }
    /// 番号を立てる線。
    fn stand(s: &Scape) -> f32 {
        match s.form {
            Form::Wide | Form::Low => s.horizon - 4.0,
            Form::Tall => s.base + 16.0,
            _ => s.base + 6.0,
        }
    }

    /// 番号。水面の下から、読む順に 1 桁ずつ立ち上がる。共有に写さないよう、重ねた窓に描く。
    pub(super) fn digits(&self, ui: &mut Ui, pin: &str, s: &Scape, c: Color, age: f32, gone: f32) {
        let f = Self::digit(s);
        let line = Self::stand(s);
        let step = f.size * 0.72;
        let x0 = s.text.x - 4.0;
        // 字の下端が、線に触れる高さ
        let foot = f.line() * 0.5 + f.size * 0.36;
        for (i, d) in pin.chars().enumerate() {
            let t = age - motion::BEAT * i as f32;
            let k = if ui.still { 1.0 } else { motion::RISE.after(t) };
            let moving = !ui.still && (t < 900.0 || gone > 0.0);
            ui.busy |= moving && (k - 1.0).abs() > 0.0005 || moving && t < 400.0;
            if k <= 0.0 && !ui.still {
                continue;
            }
            let k = k * (1.0 - gone);
            let y = line - foot - 6.0 + (1.0 - k) * f.size * 0.95;
            let (x, d) = (x0 + i as f32 * step, d.to_string());
            ui.p.clip(Rect::new(x - 10.0, line - f.line() * 1.2, step + 40.0, f.line() * 1.2), || {
                ui.p.text(Rect::new(x, y, step + 20.0, f.line()), &d, f, c);
            });
            if s.form == Form::Wide || s.form == Form::Low {
                // 水面に映る影
                let r = Rect::new(x - 10.0, line + 2.0, step + 40.0, f.size * 0.26);
                ui.p.clip(r, || {
                    ui.p.transform(Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: -1.0, M31: 0.0, M32: line * 2.0 + 4.0 });
                    ui.p.text(Rect::new(x, y, step + 20.0, f.line()), &d, f, c.a(0.13 * k.clamp(0.0, 1.0)));
                    ui.p.transform(Matrix3x2::identity());
                });
            }
        }
    }

    fn pin(&mut self, ui: &mut Ui, m: &Model, s: &Scape) {
        let t = ui.t;
        let r = s.text;
        let f = Self::digit(s);
        let y = Self::stand(s) - f.line() * 0.5 - f.size * 0.36 - 6.0;
        ui.p.text(Rect::new(r.x + 2.0, y - 16.0, r.w, 24.0), &m.w.t("iPhone に入力する番号", "Enter this code on iPhone").replace("iPhone", m.kind()), Font::new(14.0), t.soft);
        let hide = if m.exposed {
            // この PC では外せないので、写ることを知らせたうえで出す
            if let Phase::Pin(p) = &m.phase {
                self.digits(ui, p, s, t.ink, 1e4, 0.0);
            }
            m.w.t("この番号は画面共有に写ります。共有中なら、いったん止めてください", "This code is visible to screen shares. Pause sharing first")
        } else {
            m.w.t("番号は、画面共有とスクリーンショットには写りません", "The code is hidden from screen shares and screenshots")
        };
        let next = m.w.t("この端末は次から番号なしでつながります", "This device won’t need a code next time");
        let retry = m.w.t("入力欄が出ないときは、端末でもう一度選んでください。3分で待機に戻ります", "No prompt? Choose this PC again. The code expires in 3 minutes");
        let top = Self::stand(s).max(s.horizon) + if s.form == Form::Wide { 46.0 } else { 26.0 };
        let y = Self::notes(ui, Rect::new(r.x + 2.0, top, r.w, 0.0), &[if m.pin_each { "" } else { next }, retry, hide]);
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

    fn connecting(&mut self, ui: &mut Ui, m: &Model, name: &str, s: &Scape) {
        Self::title(ui, s, m.w.t("つないでいます", "Connecting"), name, 48.0);
        let (now, more) = match m.hint {
            Some(Hint::Broken) => (m.w.t("この PC では、届いた映像を復号できません", "This PC cannot decode the incoming video"), m.w.t("設定の「映像」で「H.265 を使う」を切るか、別の GPU を選んでください", "In Settings → Video, turn off H.265 or choose another GPU")),
            Some(Hint::Slow) => (m.w.t("映像がまだ届いていません。届かなければ自動で待機に戻ります", "No video yet. This returns to waiting if none arrives"), m.w.t("戻ったら、端末の一覧からもう一度選んでください", "Then choose this PC again on the device")),
            _ => (m.w.t("まもなく映ります", "Your screen will appear shortly"), ""),
        };
        Self::notes(ui, Rect::new(s.text.x + 2.0, s.base.max(s.horizon) + 24.0, s.text.w, 0.0), &[now, more]);
    }

    /// 前につないだ端末と、使った見せ方。名前が共有に写らないよう、重ねた窓に描く。
    pub(super) fn recent(&self, ui: &mut Ui, m: &Model, s: &Scape, a: f32) {
        let Some((name, profile)) = m.recent.as_ref().filter(|_| s.form == Form::Wide && a > 0.0) else { return };
        let t = ui.t;
        let r = s.text;
        let y = (s.base * 0.29).round();
        ui.p.push_fade(a);
        ui.p.text(Rect::new(r.x + 2.0, y, r.w, 22.0), m.w.t("前につないだ端末", "Last device"), Font::new(12.5), t.soft);
        let f = Font::new(15.0).weight(600);
        // 小さな端末の印。映る絵と同じ形にする
        let (iw, ih) = if m.pad { (19.0, 14.0) } else { (9.5, 18.0) };
        let i = Rect::new(r.x + 2.0, y + 22.0 + (28.0 - ih) / 2.0, iw, ih);
        ui.p.stroke(i, if m.pad { 3.0 } else { 2.6 }, t.accent, 1.5);
        let x = i.right() + 9.0;
        let w = ui.p.measure(name, f, r.w - 40.0).0.min(r.w - 40.0);
        ui.p.text(Rect::new(x, y + 22.0, w + 2.0, 28.0), name, f, t.ink);
        let left = r.right() - x - w - 12.0;
        if !profile.is_empty() && left > 60.0 {
            ui.p.text(Rect::new(x + w + 12.0, y + 22.0, left, 28.0), profile, Font::new(13.0), t.soft);
        }
        ui.p.pop_fade(a);
    }
}

/// 左上の印。アイコンと同じ、水面に映る端末。
pub fn mark(p: &Painter, x: f32, cy: f32, c: Color) {
    let (w, h) = (9.0, 11.0);
    p.clip(Rect::new(x, cy - h, w, h + 1.0), || p.fill(Rect::new(x, cy - h, w, h + 6.0), 2.8, c));
    p.clip(Rect::new(x, cy + 2.5, w, 8.0), || p.fill(Rect::new(x, cy - 4.0, w, 11.0), 2.8, c.a(0.34)));
}
