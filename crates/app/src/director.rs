//! 映像の置き方と、その動き。窓に出すときも、確かめる絵を書き出すときも、ここを通る。
//!
//! 行き先は毎回その場で計算し、覚えるのは「行き先からのずれ」だけ。途中で配置が変わっても、
//! いまの場所と速さから動き直す。窓の大きさが変わったときは、ずれを増やさずに付いていく。

use crate::decode::Frame;
use crate::gfx::{Backdrop, Case, Compositor, Finish, Gpu, Layer, Target};
use crate::stage::{radius, Frames, Port, Scene};
use receiver_core::layout::{compose, Arrange, Rect, View};
use receiver_core::motion::{self, Curve, Move, Value};
use std::sync::Arc;

/// 重なりの上下が入れ替わる時間(ミリ秒)。離れきらないうちに済ませ、半透明で重なる間を短くする。
const CROSS: f32 = 90.0;
/// 切れた映像は、このぶんだけ小さく沈む。
const SINK: f32 = 0.03;
const LIFT: f32 = 0.018;
/// 端末へ戻るとき、残りがこの割合になったら着いたことにする。ばねの最後のにじり寄りを待たない。
const REST: f32 = 0.015;

#[derive(Default)]
pub struct Director {
    bodies: Vec<Body>,
    key: Option<Key>,
    size: (u32, u32),
    /// 重なりの上下を入れ替えている、小さくなる方の映像と経過。
    cross: Option<(u64, f32)>,
    back: Option<[Value; 3]>,
    last: u64,
    live: bool,
    /// 手を離した時刻。行き先が決まるまでの、わずかな間を待つ。
    freed: Option<u64>,
    pub running: bool,
}

/// 置き場所が決まるもと。これが変わったときだけ、いまの場所から動かす。
#[derive(Clone, PartialEq)]
struct Key {
    arrange: Arrange,
    wipe: [f32; 3],
    hidden: bool,
    who: [Option<u64>; 2],
    /// 送られてくる絵の大きさと、回転。
    shape: [Option<(u32, u32, u8)>; 2],
    round: [Option<u32>; 2],
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Exit {
    /// 待機画面の端末へ戻る。
    Dock,
    /// 下のバーの、戻すボタンへ入る。
    Pocket,
    /// その場で薄くなる。
    Fade,
}

struct Body {
    who: u64,
    slot: Option<usize>,
    frame: Arc<Frame>,
    /// 行き先(中心、幅、高さ、角の半径)。窓に対する割合。
    to: [f32; 5],
    /// 行き先の、画素に揃えた四角。
    rest: Rect,
    off: [Value; 5],
    by: Move,
    alpha: Value,
    lift: Value,
    view: View,
    aim: View,
    zoom: [Value; 7],
    zoom_by: Move,
    /// 回す前、反転する前の絵。上に重ねて薄くする。
    turned: Option<(View, Value)>,
    finish: Finish,
    exit: Option<Exit>,
    /// 去り始めたときの、行き先までの遠さ。
    far: f32,
    /// 待機画面の端末と、そこからの遠さ。端末の枠ごと広がり、枠ごと戻る。
    port: Option<(Port, f32)>,
    pic: Value,
    haze: Haze,
    main: bool,
    fresh: bool,
}

/// 切れた映像に掛けるぼかし。
#[derive(Default)]
struct Haze {
    pic: Option<Arc<Target>>,
    key: Option<(usize, View)>,
    amount: Value,
}

fn parts(v: &View) -> [f32; 7] {
    [v.crop[0], v.crop[1], v.crop[2], v.crop[3], v.zoom, v.center.0, v.center.1]
}
fn smooth(k: f32, a: f32, b: f32) -> f32 {
    Curve::Both.at((k - a) / (b - a))
}

/// 動いている四角に合わせて、絵の端を隠す。縦横の比が違っても、絵を歪ませない。
fn cover(v: View, f: &Frame, r: &Rect) -> View {
    let (w, h) = v.size(f.info.width as f32, f.info.height as f32);
    let k = (r.w / r.h.max(1.0)) / (w / h);
    let mut v = v;
    let mut cut = |a: usize, keep: f32| {
        let all = 1.0 - v.crop[a] - v.crop[a + 2];
        let c = all * (1.0 - keep) / 2.0;
        v.crop[a] += c;
        v.crop[a + 2] += c;
    };
    if k < 0.998 {
        cut(0, k);
    } else if k > 1.002 {
        cut(1, 1.0 / k);
    }
    v
}

impl Body {
    fn new(who: u64, frame: Arc<Frame>, view: View, finish: Finish) -> Body {
        Body {
            who,
            slot: None,
            frame,
            to: [0.0; 5],
            rest: Rect::default(),
            off: Default::default(),
            by: motion::PLACE,
            alpha: Value::at(1.0),
            lift: Value::default(),
            view,
            aim: view,
            zoom: parts(&view).map(Value::at),
            zoom_by: motion::REFRAME,
            turned: None,
            finish,
            exit: None,
            far: 1.0,
            port: None,
            pic: Value::at(1.0),
            haze: Haze::default(),
            main: false,
            fresh: true,
        }
    }
    /// 行き先を変える。いまの場所は変えない。
    fn head(&mut self, to: [f32; 5]) {
        for i in 0..5 {
            self.off[i].now += self.to[i] - to[i];
        }
        self.to = to;
    }
    fn still(&self) -> bool {
        self.off.iter().all(|o| o.now == 0.0 && o.vel == 0.0)
    }
    fn distance(&self) -> f32 {
        self.off.iter().take(4).map(|o| o.now * o.now).sum::<f32>().sqrt()
    }
    fn rect(&self, (w, h): (f32, f32), sink: bool) -> (Rect, f32) {
        let s = (1.0 + LIFT * self.lift.now) * if sink { 1.0 - SINK * self.haze.amount.now } else { 1.0 };
        if self.still() && s == 1.0 {
            return (self.rest, self.to[4] * w.min(h));
        }
        // 着いたことにする所で、ずれがちょうどなくなるように寄せる
        let k = match self.exit {
            Some(Exit::Dock) => {
                let d = (self.distance() / self.far).max(1e-4);
                ((d - REST) / (1.0 - REST) / d).clamp(0.0, 1.0)
            }
            _ => 1.0,
        };
        let v: [f32; 5] = std::array::from_fn(|i| self.to[i] + self.off[i].now * k);
        let (rw, rh) = ((v[2] * w * s).max(1.0), (v[3] * h * s).max(1.0));
        // 動いている間は、端を画素に揃えずになめらかに描く
        (Rect::new(v[0] * w - rw / 2.0, v[1] * h - rh / 2.0, rw, rh), (v[4] * w.min(h) * s).max(0.02))
    }
}

fn share(r: &Rect, radius: f32, (w, h): (f32, f32)) -> [f32; 5] {
    [(r.x + r.w / 2.0) / w, (r.y + r.h / 2.0) / h, r.w / w, r.h / h, radius / w.min(h)]
}
fn scaled(r: &Rect, s: f32, dx: f32, dy: f32) -> Rect {
    Rect::new(r.x + r.w * (1.0 - s) / 2.0 + dx, r.y + r.h * (1.0 - s) / 2.0 + dy, r.w * s, r.h * s)
}

impl Director {
    /// `now` の時刻まで進める。
    pub fn step(&mut self, gpu: &Gpu, comp: &Compositor, scene: &Scene, frames: &Frames, now: u64) {
        // 止まっていた後の最初の 1 枚で、いきなり進めない
        let dt = if self.running { (now.saturating_sub(self.last) as f32 / 1e6).clamp(0.2, 50.0) } else { 4.0 };
        self.last = now;
        let win = (scene.size.0 as f32, scene.size.1 as f32);
        let go = scene.animate && scene.motion;
        let soft = |m: Move| if scene.animate { Some(m) } else { m.calm() };
        let fade = |v: &mut Value, to: f32, m: Move| match soft(m) {
            Some(m) => v.step(to, m, dt, 0.002),
            None => {
                v.set(to);
                false
            }
        };
        let mut running = false;

        let aims = scene.views(frames);
        let who: [Option<u64>; 2] = std::array::from_fn(|i| frames[i].as_ref().and(scene.sources[i].as_ref()).map(|s| s.0.key));
        let key = Key {
            arrange: scene.arrange,
            wipe: [scene.wipe.x, scene.wipe.y, scene.wipe.size],
            hidden: scene.wipe.hidden,
            who,
            shape: std::array::from_fn(|i| frames[i].as_ref().filter(|_| who[i].is_some()).map(|f| (f.info.width, f.info.height, aims[i].turns))),
            round: scene.finish.map(|f| f.style.round.map(|r| (r * 1000.0) as u32)),
        };
        let old = self.key.replace(key.clone()).unwrap_or(key.clone());
        let moved = old != key;
        if moved && old.who[0].is_some() && old.who[0] == who[1] && old.who[1] == who[0] && key.arrange == Arrange::Wipe {
            self.cross = Some((who[1].unwrap(), 0.0));
        }

        // 絵と見せ方
        self.bodies.iter_mut().for_each(|b| b.slot = None);
        for i in 0..2 {
            let (Some(k), Some(f)) = (who[i], &frames[i]) else { continue };
            let n = self.bodies.iter().position(|b| b.who == k).unwrap_or_else(|| {
                self.bodies.push(Body::new(k, f.clone(), aims[i], scene.finish[i]));
                self.bodies.len() - 1
            });
            let b = &mut self.bodies[n];
            let shape = (f.info.width > f.info.height) != (b.frame.info.width > b.frame.info.height);
            (b.slot, b.frame, b.finish, b.main) = (Some(i), f.clone(), scene.finish[i], i == 0);
            if aims[i] != b.aim {
                let flip = (aims[i].turns, aims[i].mirror) != (b.aim.turns, b.aim.mirror);
                if flip && !shape && scene.animate {
                    b.turned = Some((b.view, Value::at(1.0)));
                }
                let far = parts(&aims[i]).iter().zip(parts(&b.aim)).map(|(a, c)| (a - c).abs()).fold(0.0, f32::max);
                b.zoom_by = if far < 0.05 { motion::CATCH } else { motion::REFRAME };
                if flip || shape || !go || scene.live {
                    b.zoom = parts(&aims[i]).map(Value::at);
                }
                b.aim = aims[i];
            }
            let to = parts(&b.aim);
            let mut on = false;
            for (z, to) in b.zoom.iter_mut().zip(to) {
                on |= z.step(to, b.zoom_by, dt, 0.0005);
            }
            running |= on;
            let z = b.zoom.map(|z| z.now);
            b.view = if on { View { crop: [z[0], z[1], z[2], z[3]].map(|c| c.max(0.0)), zoom: z[4].max(1.0), center: (z[5], z[6]), ..b.aim } } else { b.aim };
            if b.turned.as_mut().is_some_and(|t| !fade(&mut t.1, 0.0, motion::CROSS)) {
                b.turned = None;
            }
            running |= b.turned.is_some();

            // 切れた映像
            let h = &mut b.haze;
            if scene.soft[i] {
                let k = Some((Arc::as_ptr(f) as usize, b.view));
                if h.key != k {
                    h.key = k;
                    h.pic = comp.soften(gpu, f, b.view).ok().map(Arc::new);
                }
            }
            running |= fade(&mut h.amount, scene.soft[i] as u8 as f32, if scene.soft[i] { motion::SINK } else { motion::CLEAR });
            if h.amount.now == 0.0 && !scene.soft[i] {
                (h.pic, h.key) = (None, None);
            }
        }

        // 行き先
        let sizes: [Option<(f32, f32)>; 2] = std::array::from_fn(|i| self.bodies.iter().find(|b| b.slot == Some(i)).map(|b| b.view.size(b.frame.info.width as f32, b.frame.info.height as f32)));
        let (a, c) = compose(win.0, win.1, scene.arrange, sizes[0], sizes[1], &scene.wipe);
        let rects = [a, c];
        if self.live && !scene.live {
            self.freed = Some(now);
        }
        let released = self.freed.is_some_and(|t| now.saturating_sub(t) < 150_000_000) && !scene.live;
        if moved && released {
            self.freed = None;
        }
        let calm = moved && (old.arrange, &old.who, old.hidden, &old.shape) == (key.arrange, &key.who, key.hidden, &key.shape) && old.wipe.iter().zip(key.wipe).all(|(a, b)| (a - b).abs() < 0.08);
        let other = self.bodies.len() > 1;
        for b in &mut self.bodies {
            if let Some((i, r)) = b.slot.and_then(|i| Some((i, rects[i]?))) {
                let small = i == 1 && scene.arrange == Arrange::Wipe && frames[0].is_some();
                let to = share(&r, radius(&r, &b.finish, small), win);
                if std::mem::take(&mut b.fresh) {
                    b.to = to;
                    if go {
                        let from = match scene.dock.filter(|_| !other) {
                            Some(d) => {
                                b.by = motion::GROW;
                                b.port = Some((d, 0.0));
                                share(&d.glass, d.radius, win)
                            }
                            None => {
                                // 2 台目は、自分の置き場所の外側から寄ってくる
                                b.by = motion::PLACE;
                                let side = |v: f32, all: f32| ((v / all - 0.5) * 2.0).clamp(-1.0, 1.0);
                                let (dx, dy) = (side(r.x + r.w / 2.0, win.0), side(r.y + r.h / 2.0, win.1));
                                let n = r.w.min(r.h) * 0.16;
                                let q = scaled(&r, 0.80, dx * n, dy * n);
                                share(&q, radius(&q, &b.finish, small), win)
                            }
                        };
                        for j in 0..5 {
                            b.off[j] = Value::at(from[j] - to[j]);
                        }
                    }
                    if let Some(p) = &mut b.port {
                        // 端末の絵とそっくり入れ替わり、画面だけが灯る
                        p.1 = b.off.iter().take(4).map(|o| o.now * o.now).sum::<f32>().sqrt().max(1e-4);
                        b.pic = Value::at(0.0);
                    }
                    b.alpha = Value::at(if b.port.is_none() && scene.animate { 0.0 } else { 1.0 });
                } else if let Some(e) = b.exit.take() {
                    // 去る途中や、隠れた所から戻る
                    if go {
                        b.head(to);
                        b.by = if e == Exit::Fade { motion::PLACE } else { motion::TUCK };
                    }
                } else if moved && go && !scene.live {
                    b.head(to);
                    b.by = if released { motion::DROP } else if calm { motion::CATCH } else { motion::PLACE };
                    if released && i == 1 {
                        b.off[0].vel = scene.fling[0] / win.0;
                        b.off[1].vel = scene.fling[1] / win.1;
                    }
                }
                if scene.live {
                    b.by = motion::CATCH;
                }
                if b.exit.is_none() && b.still() && b.pic.now == 1.0 {
                    b.port = None;
                }
                (b.to, b.rest) = (to, r);
            } else {
                let home = if b.slot.is_some() { Exit::Pocket } else if scene.dock.is_some() { Exit::Dock } else { Exit::Fade };
                let spot = match home {
                    Exit::Pocket => scene.pocket.map(|p| (p, p.h / 2.0)),
                    Exit::Dock => scene.dock.map(|d| (d.glass, d.radius)),
                    Exit::Fade => None,
                };
                let home = if spot.is_none() || !go { Exit::Fade } else { home };
                if b.fresh {
                    // 隠したままつながった。戻すときは、隠れた所から出す
                    b.alpha = Value::at(0.0);
                    if let Some((r, rad)) = spot {
                        b.to = share(&r, rad, win);
                    }
                    b.fresh = false;
                }
                let first = b.exit.is_none();
                if b.exit != Some(home) {
                    let far = b.exit == Some(Exit::Fade);
                    b.exit = Some(home);
                    if let Some((r, rad)) = spot.filter(|_| go) {
                        b.head(share(&r, rad, win));
                        b.rest = r;
                        b.by = if home == Exit::Dock { motion::GROW } else { motion::TUCK };
                        if far && b.alpha.now == 0.0 {
                            b.off = Default::default();
                        }
                    } else if first && go && !b.still() {
                        b.by = motion::PLACE;
                    }
                    b.far = b.distance().max(1e-4);
                    b.port = scene.dock.filter(|_| home == Exit::Dock).map(|d| (d, b.far));
                } else if let Some((r, rad)) = spot.filter(|_| go) {
                    // ボタンの場所が決まり直しても、いまの場所は飛ばさない
                    b.head(share(&r, rad, win));
                    b.rest = r;
                }
            }
            if go {
                let eps = 0.25 / win.0.max(win.1);
                for o in &mut b.off {
                    running |= o.step(0.0, b.by, dt, eps);
                }
            } else {
                b.off = Default::default();
            }
            // 近づいてから薄くする。どこへ入ったかが見える
            match b.exit {
                None => {
                    running |= fade(&mut b.alpha, 1.0, motion::ENTER);
                    running |= fade(&mut b.pic, 1.0, motion::TINT);
                }
                Some(Exit::Fade) => running |= fade(&mut b.alpha, 0.0, motion::ENTER),
                Some(e) => {
                    let k = 1.0 - b.distance() / b.far;
                    if e == Exit::Dock {
                        // 端末に収まってから、画面が消える
                        b.pic.set((1.0 - smooth(k, 0.88, 0.985)).min(b.pic.now));
                        if b.still() || k >= 1.0 - REST {
                            b.alpha.set(0.0);
                        }
                    } else {
                        b.alpha.set((1.0 - smooth(k, 0.62, 0.97)).min(b.alpha.now));
                    }
                }
            }
            running |= match go {
                true => b.lift.step((scene.held && b.slot == Some(1)) as u8 as f32, motion::LIFT, dt, 0.002),
                false => {
                    b.lift.set(0.0);
                    false
                }
            };
        }
        let list = &scene.sources;
        self.bodies.retain(|b| b.slot.is_some() || b.alpha.now > 0.0 || list.iter().flatten().any(|s| s.0.key == b.who));
        // 隠れた映像は、戻る場所だけを覚えておく
        running |= self.bodies.iter().any(|b| b.exit.is_some() && b.alpha.now > 0.0);

        if let Some((_, t)) = &mut self.cross {
            *t += dt;
            if *t >= CROSS || !go || who.contains(&None) {
                self.cross = None;
            }
        }
        running |= self.cross.is_some();

        // 待機画面の地の色と、映像の余白の色をつなぐ
        let flat = match &scene.back {
            Backdrop::Black => Some([0.0; 3]),
            Backdrop::Color(c) => Some(*c),
            _ => None,
        };
        self.back = match (self.back.take(), flat) {
            (Some(mut v), Some(c)) => {
                for i in 0..3 {
                    running |= fade(&mut v[i], c[i], motion::VEIL);
                }
                Some(v)
            }
            (None, Some(c)) => Some(c.map(Value::at)),
            _ => None,
        };
        (self.live, self.size, self.running) = (scene.live, scene.size, running);
    }

    pub fn back(&self, scene: &Scene) -> Backdrop {
        match &self.back {
            Some(v) => {
                let c = v.map(|v| v.now);
                if c == [0.0; 3] { Backdrop::Black } else { Backdrop::Color(c) }
            }
            None => scene.back.clone(),
        }
    }

    /// 下から順に重ねる絵。
    pub fn layers(&self, scene: &Scene) -> Vec<Layer<'_>> {
        let win = (scene.size.0 as f32, scene.size.1 as f32);
        let go = scene.animate && scene.motion;
        let mut order: Vec<&Body> = self.bodies.iter().filter(|b| b.alpha.now > 0.0).collect();
        // 去る主画面は下に、戻る先のあるものは上に
        order.sort_by_key(|b| match (b.slot, b.exit, b.main) {
            (_, Some(Exit::Dock | Exit::Pocket), _) => 4,
            (None, _, true) => 0,
            (Some(0), ..) => 1,
            (Some(_), ..) => 2,
            _ => 3,
        });
        let mut v = vec![];
        let mut plan: Vec<(&Body, f32)> = order.into_iter().map(|b| (b, 1.0)).collect();
        if let Some((small, t)) = self.cross {
            // 小さくなる方を、途中までは下に、途中からは上に置く
            if let Some(n) = plan.iter().position(|p| p.0.who == small) {
                let b = plan.remove(n).0;
                plan.insert(0, (b, 1.0));
                plan.push((b, smooth(t, 0.0, CROSS)));
            }
        }
        for (b, k) in plan {
            let a = b.alpha.now * b.finish.style.alpha * k;
            if a <= 0.0 {
                continue;
            }
            let (rect, radius) = b.rect(win, go);
            let quiet = b.still();
            // 行きは広がるほど枠が細く、帰りは縮むほど太くなる
            let case = b.port.map(|(p, far)| {
                let k = (b.distance() / far).clamp(0.0, 1.0);
                let k = if b.exit == Some(Exit::Dock) { 1.0 - k } else { k };
                Case { edge: p.edge * k, body: p.body, glass: p.color, pic: b.pic.now }
            });
            let look = |v: View| if quiet { v } else { cover(v, &b.frame, &rect) };
            let mut finish = b.finish;
            finish.style.shadow = finish.style.shadow.max(0.6 * b.lift.now.clamp(0.0, 1.0));
            let soft = b.haze.pic.as_deref().map(|p| (p, b.haze.amount.now));
            v.push(Layer { frame: &b.frame, view: look(b.view), rect, radius, alpha: a, finish, soft, case });
            if let Some((old, t)) = &b.turned {
                let plain = Finish { style: receiver_core::settings::Style { shadow: 0.0, ..finish.style }, ..finish };
                v.push(Layer { frame: &b.frame, view: cover(*old, &b.frame, &rect), rect, radius, alpha: a * t.now, finish: plain, soft: None, case: None });
            }
        }
        v
    }
}
