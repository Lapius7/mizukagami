//! 見本の映像。どれもこのアプリのために描いたもので、実在のゲームやアプリの画面は使わない。
//!
//! `score` は譜面が流れる音ゲーの画面、`desk` は机の上の手元を上から撮った絵。同じ時刻を渡すと、手の動きが譜面に合う。

use super::paint::*;
use receiver_core::layout::Rect;

const LANES: usize = 6;
const BEAT: f32 = 0.24;
/// 見え始めてから、判定の線に届くまで(秒)。
const FALL: f32 = 1.25;

const NIGHT: Color = rgb(0x1A1D3A);
const DUSK: Color = rgb(0x43406F);
const HUES: [Color; 3] = [rgb(0xFFB65C), rgb(0x64D8CB), rgb(0xF27C8E)];

fn noise(i: i32) -> f32 {
    let v = (i as u32).wrapping_mul(2654435761).rotate_left(13).wrapping_mul(1597334677);
    (v >> 8) as f32 / 16_777_216.0
}

/// `i` 番目の音符の列と、長く押す長さ(拍)。
fn note(i: i32) -> (usize, f32, usize) {
    let lane = ((noise(i) * 3.0) as usize + if i % 2 == 0 { 0 } else { 3 }).min(LANES - 1);
    let hold = if i % 11 == 4 { 2.4 } else { 0.0 };
    (lane, hold, (noise(i + 900) * 3.0) as usize % 3)
}

/// 左手と右手が、いま押している列と深さ。
fn hands(t: f32) -> [(f32, f32); 2] {
    std::array::from_fn(|side| {
        // 前後の音符の間を、手がなめらかに移る
        let mut at = (if side == 0 { 1.0 } else { 4.0 }, 0.0);
        let mut near = 9.0f32;
        for i in (t / BEAT) as i32 - 3..(t / BEAT) as i32 + 4 {
            if i.rem_euclid(2) as usize != side {
                continue;
            }
            let (lane, hold, _) = note(i);
            let d = t - i as f32 * BEAT;
            let away = if d < 0.0 { -d } else { (d - hold * BEAT).max(0.0) };
            if away < near {
                near = away;
                at = (lane as f32, (1.0 - away / 0.11).clamp(0.0, 1.0));
            }
        }
        at
    })
}

/// 音ゲーの画面。`r` の中に、時刻 `t`(秒)の様子を描く。
pub fn score(p: &Painter, r: Rect, t: f32) {
    p.push_clip(r);
    let u = r.h / 1000.0;
    let x = |v: f32| r.x + r.w / 2.0 + v * u;
    let y = |v: f32| r.y + v * u;
    p.gradient(r, 0.0, NIGHT, DUSK);
    // 水平線の上の月と、水面に落ちる光
    p.circle(x(0.0), y(236.0), 128.0 * u, rgb(0xF6E7C6).a(0.10));
    p.circle(x(0.0), y(236.0), 96.0 * u, rgb(0xF6E7C6).a(0.90));
    for i in 0..26 {
        let (sx, sy) = (noise(i) * r.w, noise(i + 50) * 300.0 * u);
        let a = 0.35 + 0.35 * (t * 1.3 + i as f32).sin();
        p.circle(r.x + sx, r.y + sy, (1.2 + noise(i + 99) * 1.8) * u, Color(1.0, 1.0, 1.0, a));
    }
    let sea = Rect::new(r.x, y(330.0), r.w, r.h);
    p.gradient(sea, 0.0, rgb(0x2B3160), rgb(0x10132A));
    for i in 0..9 {
        let w = (190.0 - i as f32 * 14.0 + (t * 1.7 + i as f32 * 1.9).sin() * 26.0) * u;
        p.fill(Rect::new(x(0.0) - w / 2.0, y(338.0 + i as f32 * 15.0), w, 4.0 * u), 2.0 * u, rgb(0xF6E7C6).a(0.5 - i as f32 * 0.05));
    }
    // 奥へ伸びる譜面
    let (top, foot) = (300.0, 830.0);
    let half = |v: f32| 120.0 + (v - top) / (foot - top) * 480.0;
    let deep = |k: f32| top + (foot - top) * k.max(0.0).powf(2.3);
    let edge = |lane: f32, v: f32| x((lane / LANES as f32 * 2.0 - 1.0) * half(v));
    let end = 1000.0;
    p.path(&[(edge(0.0, top), y(top)), (edge(LANES as f32, top), y(top)), (edge(LANES as f32, end), y(end)), (edge(0.0, end), y(end))], true, Some(rgb(0x0B0D20).a(0.72)), None);
    let tap = hands(t);
    for (i, (lane, k)) in tap.iter().enumerate() {
        // 押している列が光る
        let l = lane.round();
        if *k > 0.0 {
            p.path(&[(edge(l, top + 160.0), y(top + 160.0)), (edge(l + 1.0, top + 160.0), y(top + 160.0)), (edge(l + 1.0, foot), y(foot)), (edge(l, foot), y(foot))], true, Some(HUES[(i + 1) % 3].a(0.18 * k)), None);
        }
    }
    for l in 0..=LANES {
        let l = l as f32;
        p.line((edge(l, top), y(top)), (edge(l, end), y(end)), Color(1.0, 1.0, 1.0, if l == 0.0 || l == LANES as f32 { 0.55 } else { 0.13 }), 2.0 * u);
    }
    p.line((edge(0.0, foot), y(foot)), (edge(LANES as f32, foot), y(foot)), rgb(0xFFF3DA), 7.0 * u);
    let now = (t / BEAT) as i32;
    let mut done = 0;
    for i in (now - 3..now + (FALL / BEAT) as i32 + 2).rev() {
        let (lane, hold, hue) = note(i);
        let k = 1.0 - (i as f32 * BEAT - t) / FALL;
        let c = HUES[hue];
        let lane = lane as f32;
        let bar = |k: f32, a: f32| {
            let v = deep(k);
            let s = half(v) / 600.0;
            let (x0, x1) = (edge(lane + 0.06, v), edge(lane + 0.94, v));
            let h = 40.0 * s * u;
            p.fill(Rect::new(x0, y(v) - h / 2.0, x1 - x0, h), h * 0.45, c.a(a));
            p.fill(Rect::new(x0 + h * 0.5, y(v) - h * 0.30, x1 - x0 - h, h * 0.22), h * 0.11, Color(1.0, 1.0, 1.0, 0.75 * a));
        };
        if hold > 0.0 {
            let far = k - hold * BEAT / FALL;
            if far < 1.0 && k > 0.0 {
                let (v0, v1) = (deep(far), deep(k.min(1.0)));
                p.path(&[(edge(lane + 0.14, v0), y(v0)), (edge(lane + 0.86, v0), y(v0)), (edge(lane + 0.86, v1), y(v1)), (edge(lane + 0.14, v1), y(v1))], true, Some(c.a(0.42)), None);
                bar(k.min(1.0), 1.0);
                if far > 0.0 {
                    bar(far, 0.9);
                }
            }
        } else if k > 0.02 && k < 1.0 {
            bar(k, (k * 6.0).min(1.0));
        }
        // 線に重なった瞬間の輪
        let d = t - i as f32 * BEAT;
        if (0.0..0.34).contains(&d) {
            let g = d / 0.34;
            let cx = (edge(lane, foot) + edge(lane + 1.0, foot)) / 2.0;
            p.ring(cx, y(foot), (46.0 + 86.0 * g) * u, c.a((1.0 - g) * 0.9), (9.0 - 7.0 * g) * u);
            for j in 0..6 {
                let a = j as f32 * 1.047 + i as f32;
                let q = (54.0 + 120.0 * g) * u;
                p.circle(cx + a.cos() * q, y(foot) + a.sin() * q * 0.72, (9.0 - 8.0 * g) * u, c.a(1.0 - g));
            }
        }
        done = done.max(if d >= 0.0 { i } else { 0 });
    }
    // 得点と、続いている数
    let hud = |v: f32| x(-r.w / u / 2.0 + v);
    let white = rgb(0xFFFFFF);
    let since = t - done as f32 * BEAT;
    let pop = 1.0 + 0.16 * (1.0 - since / 0.16).max(0.0);
    p.text(Rect::new(x(-300.0), y(470.0), 600.0 * u, 40.0 * u), "COMBO", Font::new(27.0 * u).weight(600).center(), white.a(0.72));
    p.text(Rect::new(x(-300.0), y(512.0), 600.0 * u, 120.0 * u), &(214 + done).to_string(), Font::new(92.0 * u * pop).weight(700).center().tabular(), white);
    p.text(Rect::new(hud(44.0), y(34.0), 420.0 * u, 30.0 * u), "SCORE", Font::new(22.0 * u).weight(600), white.a(0.70));
    p.text(Rect::new(hud(44.0), y(64.0), 420.0 * u, 60.0 * u), &format!("{:07}", 412_860 + done * 1240), Font::new(46.0 * u).weight(700).tabular(), white);
    let w = 360.0 * u;
    let bx = r.right() - 44.0 * u - w;
    p.text(Rect::new(bx, y(34.0), w, 30.0 * u), "水面のワルツ", Font::new(24.0 * u).weight(600).right(), white.a(0.85));
    p.fill(Rect::new(bx, y(82.0), w, 14.0 * u), 7.0 * u, white.a(0.18));
    p.fill(Rect::new(bx, y(82.0), w * 0.86, 14.0 * u), 7.0 * u, HUES[1]);
    p.pop_clip();
}

/// 手。腕から指先までを、太い線の重なりで描く。`side` は左手 -1、右手 1。
fn hand(p: &Painter, tip: (f32, f32), side: f32, u: f32, down: f32) {
    let (skin, shade) = (rgb(0xEDBE9C), rgb(0xD79F7B));
    let lift = (1.0 - down) * 13.0;
    let at = |x: f32, y: f32| (tip.0 + (x * side) * u, tip.1 + (y - lift) * u);
    let palm = at(74.0, 212.0);
    // 影
    for (a, b, w) in [((0.0, 26.0), (34.0, 150.0), 40.0), ((52.0, 6.0), (62.0, 150.0), 40.0), ((104.0, 26.0), (92.0, 158.0), 38.0), ((84.0, 210.0), (170.0, 520.0), 118.0)] {
        let s = |q: (f32, f32)| (tip.0 + (q.0 * side + 14.0) * u, tip.1 + (q.1 + 22.0) * u);
        p.line(s(a), s(b), Color(0.0, 0.0, 0.0, 0.10), w * u);
    }
    // 袖と腕
    p.line(at(98.0, 292.0), at(168.0, 560.0), shade, 104.0 * u);
    p.line(at(94.0, 286.0), at(164.0, 556.0), skin, 98.0 * u);
    p.line(at(140.0, 430.0), at(210.0, 720.0), rgb(0x2F5D62), 150.0 * u);
    p.line(at(128.0, 402.0), at(134.0, 426.0), rgb(0x3F7A7F), 142.0 * u);
    // 指。人差し指だけが画面に触れる
    for (i, (a, b, w)) in [((152.0, 66.0), (118.0, 176.0), 33.0), ((106.0, 34.0), (94.0, 160.0), 37.0), ((55.0, 20.0), (66.0, 154.0), 39.0), ((0.0, 0.0), (38.0, 150.0), 39.0)].into_iter().enumerate() {
        let lean = if i == 3 { 0.0 } else { -6.0 };
        let (a, b) = (at(a.0, a.1 + lean), at(b.0, b.1));
        p.line(a, b, shade, w * u);
        p.line((a.0 - 1.5 * u, a.1), (b.0 - 1.5 * u, b.1), skin, (w - 5.0) * u);
        p.circle(a.0 - 0.5 * u, a.1 - 3.0 * u, 9.5 * u, rgb(0xF9DCC8));
    }
    p.circle(palm.0, palm.1, 74.0 * u, shade);
    p.circle(palm.0 - 2.0 * u, palm.1 - 2.0 * u, 70.0 * u, skin);
    p.line(at(2.0, 176.0), at(46.0, 236.0), shade, 40.0 * u);
    p.line(at(1.0, 175.0), at(46.0, 234.0), skin, 35.0 * u);
}

/// 机の上を真上から撮った絵(横長)。`controls` なら、カメラの操作部も描く。
pub fn desk(p: &Painter, r: Rect, t: f32, controls: bool) {
    p.push_clip(r);
    let u = r.h / 1180.0;
    // 映像の部分。左右の帯は操作部
    let (l, w) = (r.x + r.w * 0.13, r.w * (1.0 - 0.13 - 0.335));
    let pic = Rect::new(l, r.y, w, r.h);
    p.fill(r, 0.0, rgb(0x000000));
    p.push_clip(pic);
    p.fill(pic, 0.0, rgb(0xC9A27C));
    for i in 0..5 {
        // 板の継ぎ目と木目
        let y = r.y + i as f32 * 262.0 * u;
        p.fill(Rect::new(l, y, w, 262.0 * u), 0.0, [rgb(0xCBA47E), rgb(0xC59C75), rgb(0xCFA984), rgb(0xC8A07A), rgb(0xCCA680)][i]);
        for j in 0..7 {
            let k = noise(i as i32 * 10 + j);
            p.fill(Rect::new(l + w * noise(j + 40 + i as i32), y + (30.0 + 32.0 * j as f32) * u, w * (0.15 + 0.4 * k), 2.0 * u), u, rgb(0xA97F58).a(0.30));
        }
        p.fill(Rect::new(l, y, w, 3.0 * u), 0.0, rgb(0x9A724D).a(0.55));
    }
    // 楽譜のメモと、湯のみ
    let c = |x: f32, y: f32, w: f32, h: f32| Rect::new(l + x * u, r.y + y * u, w * u, h * u);
    p.shadow(c(36.0, 40.0, 250.0, 170.0), 6.0 * u, 16.0 * u, 0.22);
    p.fill(c(36.0, 40.0, 250.0, 170.0), 6.0 * u, rgb(0xFBF6EA));
    for i in 0..5 {
        p.fill(c(60.0, 74.0 + 24.0 * i as f32, 150.0 + 50.0 * noise(i), 5.0), 2.0 * u, rgb(0x8FA5A8));
    }
    let (cx, cy) = (l + 1390.0 * u, r.y + 138.0 * u);
    p.circle(cx + 10.0 * u, cy + 14.0 * u, 96.0 * u, Color(0.0, 0.0, 0.0, 0.13));
    p.circle(cx, cy, 96.0 * u, rgb(0x2F6F73));
    p.circle(cx, cy, 80.0 * u, rgb(0xE9F1EE));
    p.circle(cx, cy, 72.0 * u, rgb(0x9DB66B));
    p.circle(cx - 16.0 * u, cy - 18.0 * u, 34.0 * u, rgb(0xB5CB86));
    // タブレットと、その画面
    let pad = c(214.0, 236.0, 1130.0, 836.0);
    p.shadow(pad, 44.0 * u, 34.0 * u, 0.34);
    p.fill(pad, 44.0 * u, rgb(0x23282B));
    p.stroke(pad, 44.0 * u, rgb(0x8B9498), 4.0 * u);
    let screen = pad.inset(34.0 * u);
    score(p, screen, t);
    p.stroke(screen, 12.0 * u, rgb(0x23282B), 6.0 * u);
    let half = |lane: f32| (lane + 0.5) / LANES as f32 * 2.0 - 1.0;
    let k = screen.h / 1000.0;
    for (i, (lane, down)) in hands(t).into_iter().enumerate() {
        let x = screen.x + screen.w / 2.0 + half(lane) * 600.0 * k;
        hand(p, (x, screen.y + 838.0 * k), if i == 0 { -1.0 } else { 1.0 }, u * 1.06, down);
    }
    p.pop_clip();
    if controls {
        camera(p, r, pic, u);
    }
    p.pop_clip();
}

/// カメラの操作部。撮影のボタン、倍率、直前の写真。
fn camera(p: &Painter, r: Rect, pic: Rect, u: f32) {
    let white = rgb(0xFFFFFF);
    let bar = r.right() - pic.right();
    let mid = pic.right() + bar * 0.60;
    let cy = r.y + r.h / 2.0;
    p.ring(mid, cy, 104.0 * u, white, 11.0 * u);
    p.circle(mid, cy, 88.0 * u, white);
    let shot = Rect::new(mid - 66.0 * u, r.bottom() - 226.0 * u, 132.0 * u, 132.0 * u);
    p.gradient(shot, 22.0 * u, rgb(0x6FA8A1), rgb(0xE6C08D));
    p.circle(mid, r.y + 160.0 * u, 66.0 * u, white.a(0.16));
    p.ring(mid, r.y + 160.0 * u, 27.0 * u, white, 7.0 * u);
    p.path(&[(mid + 12.0 * u, r.y + 128.0 * u), (mid + 30.0 * u, r.y + 143.0 * u), (mid + 12.0 * u, r.y + 158.0 * u)], true, Some(white), None);
    // 倍率は、映像の右の端に縦に並ぶ
    for (i, s) in ["2", "1×", "0.5"].iter().enumerate() {
        let y = cy + (i as f32 - 1.0) * 118.0 * u;
        let k = if i == 1 { 50.0 } else { 40.0 };
        p.circle(pic.right() + 66.0 * u, y, k * u, white.a(0.14));
        p.text(Rect::new(pic.right() + 6.0 * u, y - 30.0 * u, 120.0 * u, 60.0 * u), s, Font::new(if i == 1 { 36.0 } else { 29.0 } * u).weight(600).center(), if i == 1 { rgb(0xFFD35A) } else { white });
    }
    let lx = r.x + (pic.x - r.x) / 2.0;
    p.path(&[(lx + 8.0 * u, r.y + 126.0 * u), (lx - 18.0 * u, r.y + 168.0 * u), (lx, r.y + 168.0 * u), (lx - 8.0 * u, r.y + 204.0 * u), (lx + 18.0 * u, r.y + 158.0 * u), (lx, r.y + 158.0 * u)], true, Some(white), None);
    p.ring(lx, cy, 32.0 * u, white, 6.0 * u);
    p.ring(lx, cy, 15.0 * u, white, 5.0 * u);
    p.fill(Rect::new(lx - 26.0 * u, r.bottom() - 178.0 * u, 52.0 * u, 7.0 * u), 3.0 * u, white);
    p.fill(Rect::new(lx - 26.0 * u, r.bottom() - 152.0 * u, 52.0 * u, 7.0 * u), 3.0 * u, white);
}
