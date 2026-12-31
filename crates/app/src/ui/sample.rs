//! 設定の見本。選んだ内容で何が変わるかを、その場の小さな絵で見せる。
//! 値が変わると、新しい形へ動く。止まっている間は何も描き直さない。

use super::deck::{arrange_name, shape_name, stat_names};
use super::kit::*;
use super::model::Words;
use super::paint::*;
use receiver_core::layout::{compose, fit, wipe_at, Rect, Wipe};
use receiver_core::motion;
use receiver_core::settings::*;

/// 見本の台の高さ。
pub const TALL: f32 = 184.0;
/// 端末の映像の形。横長と縦長。
const WIDE: (f32, f32) = (4.0, 3.0);
const LONG: (f32, f32) = (9.0, 17.0);

/// 見本を載せる台。左に言葉、右に絵を置く。絵の場所を返す。
fn stand(ui: &mut Ui, r: Rect, title: &str, note: &str, wide: f32) -> Rect {
    ui.p.fill(r, FLOAT, ui.t.water);
    let text = r.w - wide - 56.0;
    if text < 120.0 {
        return fit(r.inset(14.0), wide, r.h - 28.0);
    }
    let f = Font::new(12.5).wrap();
    let big = Font::new(20.0).weight(600).wrap();
    let (a, b) = (ui.p.measure(title, big, text).1, ui.p.measure(note, f, text).1);
    let y = r.y + (r.h - a - b - 6.0) / 2.0;
    ui.p.text(Rect::new(r.x + 22.0, y, text, a), title, big, ui.t.ink);
    ui.p.text(Rect::new(r.x + 22.0, y + a + 6.0, text, b), note, f, ui.t.soft);
    Rect::new(r.right() - wide - 18.0, r.y + 14.0, wide, r.h - 28.0)
}

/// 場所と大きさを、それぞれなめらかに追わせる。`base` は、送りに付いて動く原点。
fn ease(ui: &mut Ui, key: &str, base: Rect, r: Rect, m: motion::Move) -> Rect {
    let k = id(("sample", key));
    let mut go = |n: u8, v: f32| ui.go(id((k, n)), v, m);
    Rect::new(base.x + go(0, r.x - base.x), base.y + go(1, r.y - base.y), go(2, r.w), go(3, r.h))
}

/// 映像の代わりに見せる、夜の水辺。`warm` は 2 台目。
pub fn water(p: &Painter, r: Rect, radius: f32, warm: bool) {
    if r.w < 2.0 || r.h < 2.0 {
        return;
    }
    let (a, b, moon) = if warm { (rgb(0xE9A477), rgb(0x7D4A5E), rgb(0xFFE9C9)) } else { (rgb(0x16323F), rgb(0x4F8E93), rgb(0xF2E9CF)) };
    p.gradient(r, radius, a, b);
    let s = r.w.min(r.h);
    let (cx, line) = (r.x + r.w * 0.62, r.y + r.h * 0.60);
    p.circle(cx, r.y + r.h * 0.33, s * 0.12, moon);
    // 水面。月の下にだけ、ゆれた光が伸びる
    p.clip(Rect::new(r.x, line, r.w, r.bottom() - line), || p.fill(r, radius, b.mix(a, 0.55).a(0.55)));
    for (i, k) in [1.0f32, 0.72, 0.86, 0.5, 0.34].into_iter().enumerate() {
        let w = s * 0.30 * k;
        let y = line + r.h * (0.05 + 0.065 * i as f32);
        let x = cx - w / 2.0 + if i % 2 == 0 { s * 0.02 } else { -s * 0.03 };
        p.fill(Rect::new(x, y, w, (s * 0.022).max(1.0)), s * 0.011, moon.a(0.85 - 0.13 * i as f32));
    }
}

/// 映像。細部の残り方と、1 秒あたりのコマの細かさ。
pub fn picture(ui: &mut Ui, w: Words, s: &Settings, r: Rect) {
    let (pw, ph, fps) = match s.quality {
        Quality::Fast => (1920, 1080, 60),
        Quality::Fine => (3840, 2160, 60),
        Quality::Custom => (s.width, s.height, s.fps),
    };
    let note = format!("{fps} fps{}{:.1} ms", w.t("。1 コマは ", ". One frame lasts "), 1000.0 / fps.max(1) as f32);
    let c = stand(ui, r, &format!("{pw} × {ph}"), &note, 372.0f32.min(r.w - 28.0));
    // 細部。月の縁と水面の線を、選んだ解像度の粗さで拡大する
    let d = c.h - 22.0;
    let (cx, cy) = (c.x + d / 2.0, c.y + d / 2.0);
    let k = ui.p.scale;
    // 点の大きさは、映像の点の荒さに比例させる
    let to = (2.4 * 3840.0 / pw.max(320) as f32).min(16.0);
    let dot = ui.go(id("sample-dot"), to, motion::REFRAME);
    let dot = (dot * k).round().max(2.0) / k;
    let (sky, sea, moon) = (rgb(0x24505C), rgb(0x376F78), rgb(0xF2E9CF));
    let look = |x: f32, y: f32| {
        let (x, y) = (x / d * 2.0, y / d * 2.0);
        let wave = [(0.30, 0.86, 0.035), (0.44, 0.62, 0.030), (0.57, 0.76, 0.024), (0.68, 0.46, 0.018), (0.78, 0.30, 0.014)];
        if (x * x + (y + 0.62) * (y + 0.62)).sqrt() < 0.66 {
            moon
        } else if y > 0.16 {
            if wave.iter().any(|v| (y - v.0 - 0.02 * (x * 9.0).sin()).abs() < v.2 && x.abs() < v.1) { moon } else { sea }
        } else {
            sky
        }
    };
    // 「きれい」は点の中を平均して縁をならし、「軽い」は 1 か所だけを見る
    let sub = if s.scaling == Scaling::Fine { 4 } else { 1 };
    let n = (d / 2.0 / dot).ceil() as i32;
    for j in -n..n {
        for i in -n..n {
            let (x, y) = ((i as f32 + 0.5) * dot, (j as f32 + 0.5) * dot);
            if x.hypot(y) > d / 2.0 - dot * 0.2 {
                continue;
            }
            let mut sum = [0.0f32; 3];
            for q in 0..sub * sub {
                let f = |v: i32| ((v as f32 + 0.5) / sub as f32 - 0.5) * dot;
                let c = look(x + f(q % sub), y + f(q / sub));
                (sum[0], sum[1], sum[2]) = (sum[0] + c.0, sum[1] + c.1, sum[2] + c.2);
            }
            let m = (sub * sub) as f32;
            ui.p.fill(Rect::new(((cx + i as f32 * dot) * k).round() / k, ((cy + j as f32 * dot) * k).round() / k, dot + 0.4 / k, dot + 0.4 / k), 0.0, Color(sum[0] / m, sum[1] / m, sum[2] / m, 1.0));
        }
    }
    // 円からはみ出した点の角を、台の色で隠す
    ui.p.ring(cx, cy, d / 2.0 + 5.0, ui.t.water, 12.0);
    ui.p.ring(cx, cy, d / 2.0 - 2.0, ui.t.panel, 5.0);
    ui.p.ring(cx, cy, d / 2.0 + 1.0, ui.t.line, 1.0);
    let small = Font::new(12.0).weight(500).center();
    ui.p.text(Rect::new(c.x, c.bottom() - 16.0, d, 18.0), w.t("細部", "Detail"), small, ui.t.soft);
    // 動き。同じ 0.13 秒の間に、何コマ見えるか
    let q = Rect::new(c.x + d + 26.0, c.y, c.w - d - 26.0, d);
    let n = (fps as f32 * 0.134).round().clamp(2.0, 20.0) as i32;
    let at = |v: f32| (q.x + 14.0 + (q.w - 28.0) * v, q.y + q.h * 0.80 - q.h * 0.62 * (std::f32::consts::PI * v).sin());
    let path: Vec<(f32, f32)> = (0..=40).map(|i| at(i as f32 / 40.0)).collect();
    ui.p.path(&path, false, None, Some((ui.t.soft.a(0.35), 1.0)));
    for i in 0..n {
        // 届くままに出すと、間隔が少しだけ揺れる
        let shake = if s.smooth || i == 0 || i == n - 1 { 0.0 } else { [0.16, -0.20, 0.10, -0.12, 0.22][i as usize % 5] };
        let v = (i as f32 + shake) / (n - 1) as f32;
        let v = ui.go(id(("sample-ball", i, n)), v, motion::PLACE);
        let (x, y) = at(v);
        ui.p.circle(x, y, 11.0, ui.t.accent.a(0.16 + 0.84 * (i as f32 / (n - 1) as f32).powi(2)));
    }
    ui.p.text(Rect::new(q.x, c.bottom() - 16.0, q.w, 18.0), w.t("動き", "Motion"), small, ui.t.soft);
}

/// 2 台表示。小さい映像は、ここでもつかんで動かせる。
pub fn two(ui: &mut Ui, w: Words, s: &mut Settings, r: Rect, hold: &mut Option<(f32, f32)>) {
    let wipe = s.arrange == ArrangeKey::Wipe;
    let note = if wipe { w.t("見本の小さい映像をつかんで、動かせます", "Drag the small screen in the sample") } else { w.t("映しているときも、同じ形で並びます", "Your devices will be laid out like this") };
    let c = stand(ui, r, arrange_name(s.arrange, w), note, 277.0);
    let c = fit(c, 16.0, 9.0);
    ui.p.fill(c, ROUND, rgb(0x0B1110));
    ui.p.stroke(c, ROUND, ui.t.line, 1.0);
    let lay = |v: &Wipe| {
        let (a, b) = compose(c.w, c.h, s.arrange.into(), Some(WIDE), Some(LONG), &Wipe { hidden: false, ..*v });
        (a.unwrap_or_default(), b)
    };
    let (big, small) = lay(&s.wipe);
    let put = |q: Rect| Rect::new(c.x + q.x, c.y + q.y, q.w, q.h);
    let q = ease(ui, "big", c, put(big), motion::PLACE);
    water(&ui.p, q, 0.0, false);
    let shown = ui.go(id("sample-sub"), small.is_some() as u8 as f32, motion::ENTER);
    let Some(mut b) = small.or_else(|| (shown > 0.0).then(|| Rect::new(c.w - 40.0, c.h - 76.0, 40.0, 76.0))) else { return };
    let (ax, ay) = (ui.input.at.0 - c.x, ui.input.at.1 - c.y);
    if wipe {
        let over = ui.over(&put(b));
        if over && ui.input.pressed {
            *hold = Some((ax - b.x, ay - b.y));
            ui.active = id("sample-two");
        }
        if over || hold.is_some() {
            ui.cursor = Cursor::Move;
        }
    }
    let mut held = false;
    if let Some((hx, hy)) = *hold {
        s.wipe = wipe_at(c.w, c.h, b.w, b.h, &s.wipe, ax - hx, ay - hy);
        held = true;
        if !ui.input.down {
            *hold = None;
            s.wipe = s.wipe.snapped();
        }
        b = lay_at(c, s).unwrap_or(b);
    }
    let q = ease(ui, "sub", c, put(b), if held { motion::PRESS } else { motion::PLACE });
    let st = &s.styles[1];
    let auto = if wipe { 0.09 } else { 0.0 };
    let round = q.w.min(q.h) * 0.5 * ui.go(id("sample-round"), st.round.unwrap_or(auto), motion::SELECT).max(0.0);
    ui.p.push_fade(shown);
    water(&ui.p, q, round, true);
    let edge = st.edge * 5.0;
    if edge > 0.1 {
        ui.p.stroke(q.inset(edge / 2.0), (round - edge / 2.0).max(0.0), rgb(st.color), edge);
    }
    ui.p.pop_fade(shown);
}
fn lay_at(c: Rect, s: &Settings) -> Option<Rect> {
    compose(c.w, c.h, s.arrange.into(), Some(WIDE), Some(LONG), &Wipe { hidden: false, ..s.wipe }).1
}

/// 窓。机の画面に、ほかの窓と並べて見せる。
pub fn window(ui: &mut Ui, w: Words, s: &Settings, r: Rect) {
    let note = match s.shape {
        Shape::Fit => w.t("端末を回すと、窓の向きも変わります", "The window turns when the device turns"),
        Shape::Free => w.t("縦横を自由に変えられます", "Resize to any shape"),
        _ => w.t("端末を回しても、窓の形を変えません", "Stays the same when the device turns"),
    };
    let c = stand(ui, r, shape_name(s.shape, w), note, 277.0);
    let c = fit(c, 16.0, 9.0);
    let t = ui.t;
    ui.p.fill(c, ROUND, t.panel.mix(t.soft, 0.18));
    ui.p.fill(Rect::new(c.x + c.w / 2.0 - 34.0, c.bottom() - 9.0, 68.0, 5.0), 2.5, t.soft.a(0.5));
    let other = |ui: &Ui| {
        let q = Rect::new(c.x + 20.0, c.y + 34.0, 112.0, 88.0);
        ui.p.shadow(q, 5.0, 4.0, 0.16);
        ui.p.fill(q, 5.0, t.panel);
        ui.p.stroke(q, 5.0, t.line, 1.0);
        for i in 0..4 {
            ui.p.fill(Rect::new(q.x + 10.0, q.y + 12.0 + 13.0 * i as f32, [70.0, 88.0, 52.0, 80.0][i], 5.0), 2.5, t.press);
        }
    };
    // 手前に置かないときは、ほかの窓を押すと後ろへ回る
    let top = ui.go(id("sample-top"), s.topmost as u8 as f32, motion::ENTER);
    if s.topmost {
        other(ui);
    }
    let (rw, rh) = match s.shape {
        Shape::Fit => WIDE,
        Shape::Wide => (16.0, 9.0),
        Shape::Tall => (9.0, 16.0),
        Shape::Classic => (4.0, 3.0),
        Shape::Square => (1.0, 1.0),
        Shape::Free => (2.1, 1.0),
    };
    let q = fit(Rect::new(c.x + 84.0, c.y + 10.0, c.w - 100.0, c.h - 28.0), rw, rh);
    let q = ease(ui, "win", c, q, motion::PLACE);
    let bare = ui.go(id("sample-bare"), s.frameless as u8 as f32, motion::ENTER);
    let round = 6.0 * (1.0 - bare);
    ui.p.shadow(q, round, 7.0, 0.34 * (1.0 - bare));
    match s.back {
        Back::Color => ui.p.fill(q, round, rgb(s.back_color)),
        Back::Blur => ui.p.gradient(q, round, rgb(0x2C5963), rgb(0x5E9499)),
        Back::Image => {
            ui.p.gradient(q, round, rgb(0xD7C6A5), rgb(0x9FB7A0));
            ui.p.path(&[(q.x + round, q.bottom() - 2.0), (q.x + q.w * 0.3, q.bottom() - q.h * 0.42), (q.x + q.w * 0.55, q.bottom() - 2.0)], true, Some(rgb(0x6F8F7C)), None);
        }
    }
    let v = fit(q, WIDE.0, WIDE.1);
    water(&ui.p, v, if v.w > q.w - 1.0 && v.h > q.h - 1.0 { round } else { 0.0 }, false);
    if bare < 1.0 {
        // 右上のボタン
        for i in 0..3 {
            ui.p.circle(q.right() - 9.0 - 9.0 * i as f32, q.y + 9.0, 2.2, rgb(0xFFFFFF).a(0.85 * (1.0 - bare)));
        }
        ui.p.stroke(q, round, t.line, 1.0);
    }
    if !s.topmost {
        ui.p.push_fade(1.0 - top);
        other(ui);
        ui.p.pop_fade(1.0 - top);
    }
}

/// 計測。出す項目、位置、大きさ。
pub fn stats(ui: &mut Ui, w: Words, s: &Settings, r: Rect) {
    let title = if s.stats { w.t("映像の上に出します", "Shown on the video") } else { w.t("出していません", "Not shown") };
    let c = stand(ui, r, title, w.t("グラフは、操作パネルの「状態」で見られます", "Graphs are in the panel under Status"), 300.0);
    let c = Rect::new(c.x, c.y, c.w, c.h);
    water(&ui.p, c, ROUND, false);
    let a = ui.go(id("sample-stats"), if s.stats { 1.0 } else { 0.28 }, motion::ENTER);
    let v = ["H.265 2732×2048", "60 fps", "60 fps", "1.8 ms", "0", "18.4 Mbps", "42 ms"];
    let rows: Vec<(&str, &str)> = stat_names(w).into_iter().zip(v).enumerate().filter(|(i, _)| s.stats_items >> i & 1 == 1).map(|(_, r)| r).collect();
    let lines = ui.go(id("sample-lines"), rows.len() as f32, motion::TURN);
    let k = ui.go(id("sample-size"), 0.62 * s.stats_scale, motion::SELECT);
    let k = k.min((c.h - 12.0) / (lines * 19.0 + 12.0));
    let (bw, bh) = (222.0 * k, (lines * 19.0 + 12.0) * k);
    let i = Corner::ALL.iter().position(|q| *q == s.stats_corner).unwrap_or(0);
    let x = ui.go(id("sample-cx"), (i % 2) as f32, motion::PLACE);
    let y = ui.go(id("sample-cy"), (i / 2) as f32, motion::PLACE);
    let q = Rect::new(c.x + 6.0 + (c.w - 12.0 - bw) * x, c.y + 6.0 + (c.h - 12.0 - bh) * y, bw, bh);
    ui.p.push_fade(a);
    ui.p.fill(q, 6.0, OVER.paper);
    ui.p.push_clip(q);
    for (i, (n, v)) in rows.iter().enumerate() {
        let l = Rect::new(q.x + 10.0 * k, q.y + (6.0 + 19.0 * i as f32) * k, bw - 20.0 * k, 19.0 * k);
        ui.p.text(l, n, Font::new(12.0 * k), OVER.soft);
        ui.p.text(l, v, Font::new(12.0 * k).weight(500).right().tabular(), OVER.ink);
    }
    ui.p.pop_clip();
    ui.p.pop_fade(a);
}

/// 画面共有。使う人の画面と、相手に見える画面を並べる。
pub fn share(ui: &mut Ui, w: Words, s: &Settings, r: Rect) {
    ui.p.fill(r, FLOAT, ui.t.water);
    let cw = ((r.w - 84.0) / 2.0).min((r.h - 50.0) * 16.0 / 9.0);
    let ch = cw * 9.0 / 16.0;
    let (y, mid) = (r.y + (r.h - ch - 26.0) / 2.0, r.x + r.w / 2.0);
    let own = Rect::new(mid - 28.0 - cw, y, cw, ch);
    let away = Rect::new(mid + 28.0, y, cw, ch);
    let set = ui.go(id("share-set"), !s.hide_settings as u8 as f32, motion::ENTER);
    let stat = ui.go(id("share-stat"), s.stats_shared as u8 as f32, motion::ENTER);
    for (c, name, bar, set, stat) in [(own, w.t("あなたの画面", "Your screen"), 1.0, 1.0, 1.0), (away, w.t("相手に見える画面", "What viewers see"), 0.0, set, stat)] {
        water(&ui.p, c, ROUND, false);
        // 計測
        ui.p.push_fade(stat);
        let q = Rect::new(c.x + 8.0, c.y + 8.0, 46.0, 30.0);
        ui.p.fill(q, 5.0, OVER.paper);
        for i in 0..3 {
            ui.p.fill(Rect::new(q.x + 6.0, q.y + 7.0 + 7.0 * i as f32, 15.0, 2.5), 1.2, OVER.soft);
            ui.p.fill(Rect::new(q.right() - 16.0, q.y + 7.0 + 7.0 * i as f32, 10.0, 2.5), 1.2, OVER.ink);
        }
        ui.p.pop_fade(stat);
        // 設定の窓
        ui.p.push_fade(set);
        let q = Rect::new(c.right() - 78.0, c.y + 16.0, 64.0, 46.0);
        ui.p.shadow(q, 4.0, 4.0, 0.25);
        ui.p.fill(q, 4.0, ui.t.paper);
        ui.p.fill(Rect::new(q.x, q.y, 17.0, q.h), 4.0, ui.t.water);
        for i in 0..3 {
            ui.p.fill(Rect::new(q.x + 23.0, q.y + 9.0 + 11.0 * i as f32, 18.0, 3.0), 1.5, ui.t.soft);
            ui.p.fill(Rect::new(q.right() - 16.0, q.y + 8.0 + 11.0 * i as f32, 10.0, 5.0), 2.5, if i == 1 { ui.t.press } else { ui.t.accent });
        }
        ui.p.pop_fade(set);
        // 下のバーと通知
        if bar > 0.0 {
            let q = Rect::new(c.x + c.w / 2.0 - 42.0, c.bottom() - 21.0, 84.0, 14.0);
            ui.p.fill(q, 5.0, OVER.paper);
            for i in 0..6 {
                ui.p.circle(q.x + 11.0 + 12.4 * i as f32, q.y + 7.0, 2.4, if i == 3 { OVER.accent } else { OVER.ink });
            }
        }
        ui.p.text(Rect::new(c.x - 20.0, c.bottom() + 8.0, c.w + 40.0, 20.0), name, Font::new(12.5).weight(600).center(), ui.t.ink);
    }
    // 向き
    let cy = y + ch / 2.0;
    ui.p.path(&[(mid - 4.0, cy - 7.0), (mid + 3.0, cy), (mid - 4.0, cy + 7.0)], false, None, Some((ui.t.soft, 1.8)));
}

/// テーマの見本。小さな窓を、その明るさで描く。
pub fn theme(ui: &Ui, r: Rect, k: Theme) {
    let half = |ui: &Ui, t: &Palette, q: Rect| {
        ui.p.push_clip(q);
        ui.p.fill(r, 6.0, t.paper);
        ui.p.fill(Rect::new(r.x, r.y, r.w * 0.26, r.h), 6.0, t.water);
        ui.p.fill(Rect::new(r.x + r.w * 0.36, r.y + r.h * 0.22, r.w * 0.28, 5.0), 2.5, t.ink);
        ui.p.fill(Rect::new(r.x + r.w * 0.36, r.y + r.h * 0.46, r.w * 0.46, 4.0), 2.0, t.soft);
        ui.p.fill(Rect::new(r.x + r.w * 0.36, r.y + r.h * 0.66, r.w * 0.24, 9.0), 4.5, t.accent);
        ui.p.pop_clip();
    };
    match k {
        Theme::Light => half(ui, &LIGHT, r),
        Theme::Dark => half(ui, &DARK, r),
        Theme::System => {
            half(ui, &LIGHT, Rect::new(r.x, r.y, r.w / 2.0, r.h));
            half(ui, &DARK, Rect::new(r.x + r.w / 2.0, r.y, r.w / 2.0, r.h));
        }
    }
    ui.p.stroke(r, 6.0, ui.t.line, 1.0);
}
