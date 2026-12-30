//! 映像の配置の計算。画面にも録画にも同じ結果を使う。単位は画素。

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn inset(&self, d: f32) -> Rect {
        Rect::new(self.x + d, self.y + d, (self.w - 2.0 * d).max(0.0), (self.h - 2.0 * d).max(0.0))
    }
    pub fn lerp(&self, to: &Rect, t: f32) -> Rect {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Rect::new(f(self.x, to.x), f(self.y, to.y), f(self.w, to.w), f(self.h, to.h))
    }
    pub fn round(&self) -> Rect {
        let (x, y) = (self.x.round(), self.y.round());
        Rect::new(x, y, (self.right()).round() - x, (self.bottom()).round() - y)
    }
}

/// 映像 1 つの見せ方。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// 回転と反転を済ませた絵の、左・上・右・下から切り落とす割合。
    pub crop: [f32; 4],
    pub zoom: f32,
    /// 拡大したときの中心(0〜1)。
    pub center: (f32, f32),
    /// 時計回りに 90 度単位。
    pub turns: u8,
    pub mirror: bool,
}

impl Default for View {
    fn default() -> Self {
        View { crop: [0.0; 4], zoom: 1.0, center: (0.5, 0.5), turns: 0, mirror: false }
    }
}

/// 切り抜いた後に、少なくとも残す割合。
pub const MIN_KEEP: f32 = 0.08;
pub const MAX_ZOOM: f32 = 4.0;

impl View {
    pub fn sane(mut self) -> View {
        let ok = |v: f32, d: f32| if v.is_finite() { v } else { d };
        self.crop = sane_crop(self.crop.map(|c| ok(c, 0.0)));
        self.zoom = ok(self.zoom, 1.0).clamp(1.0, MAX_ZOOM);
        self.center = (ok(self.center.0, 0.5).clamp(0.0, 1.0), ok(self.center.1, 0.5).clamp(0.0, 1.0));
        self.turns %= 4;
        self
    }

    /// 時計回りに 90 度回す。切り抜きの辺も一緒に回す。
    pub fn turned(self) -> View {
        let c = self.crop;
        View {
            // 反転は回転の後に行うので、見た目を同じ向きに回すには逆へ進める
            turns: (self.turns + if self.mirror { 3 } else { 1 }) % 4,
            crop: [c[3], c[0], c[1], c[2]],
            center: (1.0 - self.center.1, self.center.0),
            ..self
        }
    }
    /// いま見えている絵の左右を入れ替える。
    pub fn flipped(self) -> View {
        let c = self.crop;
        View { mirror: !self.mirror, crop: [c[2], c[1], c[0], c[3]], center: (1.0 - self.center.0, self.center.1), ..self }
    }
    /// 切り抜きを、端末が送ってきたままの向きで表す。
    pub fn source_crop(&self) -> [f32; 4] {
        let mut c = self.crop;
        if self.mirror {
            c.swap(0, 2);
        }
        for _ in 0..self.turns % 4 {
            c = [c[1], c[2], c[3], c[0]];
        }
        c
    }
    /// 端末が送ってきたままの向きで表した切り抜きを、いまの回転と反転に合わせて使う。
    pub fn with_source_crop(self, mut c: [f32; 4]) -> View {
        for _ in 0..self.turns % 4 {
            c = [c[3], c[0], c[1], c[2]];
        }
        if self.mirror {
            c.swap(0, 2);
        }
        View { crop: c, zoom: 1.0, center: (0.5, 0.5), ..self }
    }

    /// 切り抜きと回転をした後の大きさ。
    pub fn size(&self, w: f32, h: f32) -> (f32, f32) {
        let (w, h) = if self.turns % 2 == 1 { (h, w) } else { (w, h) };
        ((w * (1.0 - self.crop[0] - self.crop[2])).max(1.0), (h * (1.0 - self.crop[1] - self.crop[3])).max(1.0))
    }

    /// 表示する四角の中の位置(0〜1)から、元の絵の位置(0〜1)への変換。
    /// `u = m[0]x + m[1]y + m[2]`、`v = m[3]x + m[4]y + m[5]`。
    pub fn map(&self) -> [f32; 6] {
        let (cw, ch) = (1.0 - self.crop[0] - self.crop[2], 1.0 - self.crop[1] - self.crop[3]);
        let (w, h) = (cw / self.zoom, ch / self.zoom);
        let x0 = self.crop[0] + (cw - w) * self.center.0;
        let y0 = self.crop[1] + (ch - h) * self.center.1;
        // p = (x0 + w x, y0 + h y)
        let (mut ax, mut bx) = (w, x0);
        if self.mirror {
            (ax, bx) = (-ax, 1.0 - bx);
        }
        match self.turns % 4 {
            0 => [ax, 0.0, bx, 0.0, h, y0],
            1 => [0.0, h, y0, -ax, 0.0, 1.0 - bx],
            2 => [-ax, 0.0, 1.0 - bx, 0.0, -h, 1.0 - y0],
            _ => [0.0, -h, 1.0 - y0, ax, 0.0, bx],
        }
    }
}

fn sane_crop(c: [f32; 4]) -> [f32; 4] {
    let mut c = c.map(|v| v.clamp(0.0, 1.0 - MIN_KEEP));
    for i in 0..2 {
        // 両側を合わせても、必ず一部は残す
        let over = c[i] + c[i + 2] - (1.0 - MIN_KEEP);
        if over > 0.0 {
            c[i + 2] = (c[i + 2] - over).max(0.0);
            c[i] = c[i].min(1.0 - MIN_KEEP - c[i + 2]);
        }
    }
    c
}

/// 端末の画面が縦長のときと横長のときで、見せ方を分けて覚える。
pub type Views = [View; 2];

/// 縦長なら 0、横長なら 1。
pub fn side(w: f32, h: f32) -> usize {
    (w > h) as usize
}

/// 標準のカメラアプリの操作部を外した範囲。端末が送ってきたままの向きで、切り落とす割合。
/// iPhone 14 Pro の縦画面で、上の帯とアイコン、下の倍率・撮影ボタン・切り替えを外す目安に、余裕を足した値。
pub fn camera_crop(side: usize) -> [f32; 4] {
    if side == 0 {
        [0.0, 0.13, 0.0, 0.335]
    } else {
        [0.13, 0.0, 0.335, 0.0]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Arrange {
    Single,
    #[default]
    Wipe,
    Side,
    /// 上下に並べる。
    Stack,
}

/// 小さく重ねる映像の位置。端からの余白を除いた範囲での割合。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wipe {
    pub x: f32,
    pub y: f32,
    /// 画面の面積に対する一辺の割合。
    pub size: f32,
    pub hidden: bool,
}

impl Default for Wipe {
    fn default() -> Self {
        Wipe { x: 1.0, y: 1.0, size: 0.32, hidden: false }
    }
}

pub const WIPE_MIN: f32 = 0.12;
pub const WIPE_MAX: f32 = 0.7;
/// 角や辺の中央に吸い付く距離(割合)。
const SNAP: f32 = 0.06;

impl Wipe {
    pub fn sane(mut self) -> Wipe {
        let ok = |v: f32, d: f32| if v.is_finite() { v } else { d };
        self.x = ok(self.x, 1.0).clamp(0.0, 1.0);
        self.y = ok(self.y, 1.0).clamp(0.0, 1.0);
        self.size = ok(self.size, 0.32).clamp(WIPE_MIN, WIPE_MAX);
        self
    }
    /// ドラッグを終えたときの位置。角と辺の中央に吸着させる。
    pub fn snapped(mut self) -> Wipe {
        for v in [&mut self.x, &mut self.y] {
            for t in [0.0, 0.5, 1.0] {
                if (*v - t).abs() < SNAP {
                    *v = t;
                }
            }
        }
        self
    }
}

/// 端とワイプの間隔。
pub fn margin(cw: f32, ch: f32) -> f32 {
    (cw.min(ch) * 0.025).round().max(4.0)
}

/// `area` の中に、縦横比を保って収める。
pub fn fit(area: Rect, w: f32, h: f32) -> Rect {
    if w <= 0.0 || h <= 0.0 || area.w <= 0.0 || area.h <= 0.0 {
        return Rect::default();
    }
    let s = (area.w / w).min(area.h / h);
    let (w, h) = (w * s, h * s);
    // 1 画素未満の隙間は埋める
    let w = if area.w - w < 1.0 { area.w } else { w };
    let h = if area.h - h < 1.0 { area.h } else { h };
    Rect::new(area.x + (area.w - w) / 2.0, area.y + (area.h - h) / 2.0, w, h).round()
}

fn wipe_size(cw: f32, ch: f32, w: f32, h: f32, size: f32) -> (f32, f32) {
    let a = w / h;
    // 縦長でも横長でも見た目の大きさが揃うよう、面積で決める
    let side = (cw * ch).sqrt() * size;
    let (mut pw, mut ph) = (side * a.sqrt(), side / a.sqrt());
    let m = margin(cw, ch);
    let s = ((cw - 2.0 * m) / pw).min((ch - 2.0 * m) / ph).min(1.0);
    pw *= s;
    ph *= s;
    (pw.max(1.0), ph.max(1.0))
}

pub fn wipe_rect(cw: f32, ch: f32, w: f32, h: f32, p: &Wipe) -> Rect {
    let (pw, ph) = wipe_size(cw, ch, w, h, p.size);
    let m = margin(cw, ch);
    Rect::new(m + (cw - 2.0 * m - pw) * p.x, m + (ch - 2.0 * m - ph) * p.y, pw, ph).round()
}

/// 左上を (x, y) に置いたときの、位置の割合。
pub fn wipe_at(cw: f32, ch: f32, w: f32, h: f32, p: &Wipe, x: f32, y: f32) -> Wipe {
    let (pw, ph) = wipe_size(cw, ch, w, h, p.size);
    let m = margin(cw, ch);
    let f = |v: f32, room: f32| if room > 1.0 { ((v - m) / room).clamp(0.0, 1.0) } else { 0.0 };
    Wipe { x: f(x, cw - 2.0 * m - pw), y: f(y, ch - 2.0 * m - ph), ..*p }
}

/// 主画面と副画面の四角。大きさは `View::size` の結果を渡す。
pub fn compose(
    cw: f32,
    ch: f32,
    arrange: Arrange,
    main: Option<(f32, f32)>,
    sub: Option<(f32, f32)>,
    wipe: &Wipe,
) -> (Option<Rect>, Option<Rect>) {
    let all = Rect::new(0.0, 0.0, cw, ch);
    match (main, sub) {
        (Some(m), None) => (Some(fit(all, m.0, m.1)), None),
        (None, Some(s)) => (None, Some(fit(all, s.0, s.1))),
        (None, None) => (None, None),
        (Some(m), Some(s)) => match arrange {
            Arrange::Single => (Some(fit(all, m.0, m.1)), None),
            Arrange::Wipe => {
                let r = (!wipe.hidden).then(|| wipe_rect(cw, ch, s.0, s.1, wipe));
                (Some(fit(all, m.0, m.1)), r)
            }
            Arrange::Stack => {
                // 幅を揃えて積み、全体を収める
                let (a, b) = (m.1 / m.0, s.1 / s.0);
                let gap = margin(cw, ch) / 2.0;
                let w = ((ch - gap) / (a + b)).min(cw);
                let (h1, h2) = (w * a, w * b);
                let (x, y) = ((cw - w) / 2.0, (ch - h1 - gap - h2) / 2.0);
                (Some(Rect::new(x, y, w, h1).round()), Some(Rect::new(x, y + h1 + gap, w, h2).round()))
            }
            Arrange::Side => {
                // 高さを揃えて並べ、全体を収める
                let (a, b) = (m.0 / m.1, s.0 / s.1);
                let gap = margin(cw, ch) / 2.0;
                let h = ((cw - gap) / (a + b)).min(ch);
                let (w1, w2) = (h * a, h * b);
                let x = (cw - w1 - gap - w2) / 2.0;
                let y = (ch - h) / 2.0;
                (Some(Rect::new(x, y, w1, h).round()), Some(Rect::new(x + w1 + gap, y, w2, h).round()))
            }
        },
    }
}

/// 「映像ぴったり」の窓の大きさ。面積を保ち、作業領域に収める。
pub fn window_size(area: f32, w: f32, h: f32, max: (f32, f32), min: f32) -> (f32, f32) {
    let a = w / h;
    let (mut ww, mut wh) = ((area * a).sqrt(), (area / a).sqrt());
    let s = (max.0 / ww).min(max.1 / wh).min(1.0);
    ww *= s;
    wh *= s;
    let g = (min / ww.min(wh)).max(1.0);
    ((ww * g).round(), (wh * g).round())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(v: &View, x: f32, y: f32) -> (f32, f32) {
        let m = v.map();
        (m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5])
    }
    fn near(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5
    }

    #[test]
    fn stack_keeps_shapes_and_fits() {
        for (cw, ch) in [(1000.0, 1600.0), (1600.0, 500.0)] {
            let (a, b) = compose(cw, ch, Arrange::Stack, Some((1600.0, 900.0)), Some((900.0, 1600.0)), &Wipe::default());
            let (a, b) = (a.unwrap(), b.unwrap());
            assert!((a.w / a.h - 16.0 / 9.0).abs() < 0.03 && (b.w / b.h - 9.0 / 16.0).abs() < 0.03);
            assert!(a.bottom() <= b.y && a.y >= 0.0 && b.bottom() <= ch + 0.5 && a.w <= cw && a.x >= 0.0);
        }
    }

    #[test]
    fn rotation_maps_corners() {
        let v = |turns, mirror| View { turns, mirror, ..Default::default() };
        // 時計回りに 90 度回すと、表示の左上には元の左下が来る
        assert!(near(at(&v(0, false), 0.0, 0.0), (0.0, 0.0)));
        assert!(near(at(&v(1, false), 0.0, 0.0), (0.0, 1.0)));
        assert!(near(at(&v(1, false), 1.0, 0.0), (0.0, 0.0)));
        assert!(near(at(&v(2, false), 0.0, 0.0), (1.0, 1.0)));
        assert!(near(at(&v(3, false), 0.0, 0.0), (1.0, 0.0)));
        // 反転は、回した後の左右を入れ替える
        assert!(near(at(&v(0, true), 0.0, 0.0), (1.0, 0.0)));
        assert!(near(at(&v(1, true), 1.0, 0.0), (0.0, 1.0)));
    }

    #[test]
    fn crop_and_zoom_stay_inside() {
        let v = View { crop: [0.1, 0.2, 0.3, 0.05], zoom: 2.0, center: (1.0, 0.0), turns: 1, mirror: false };
        for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            let p = at(&v, x, y);
            assert!((0.0..=1.0).contains(&p.0) && (0.0..=1.0).contains(&p.1), "{p:?}");
        }
        let v = View { crop: [0.1, 0.0, 0.0, 0.0], ..Default::default() };
        assert!(near(at(&v, 0.0, 0.0), (0.1, 0.0)));
        assert_eq!(v.size(1000.0, 500.0), (900.0, 500.0));
    }

    #[test]
    fn crop_never_removes_everything() {
        let v = View { crop: [0.9, 0.5, 0.9, 2.0], ..Default::default() }.sane();
        let (w, h) = v.size(1000.0, 1000.0);
        assert!(w >= 79.0 && h >= 79.0, "{w} {h}");
        assert!(v.crop.iter().all(|c| *c >= 0.0));
    }

    #[test]
    fn source_crop_follows_turns_and_mirror() {
        let c = [0.1, 0.2, 0.3, 0.05];
        for turns in 0..4 {
            for mirror in [false, true] {
                let v = View { turns, mirror, ..Default::default() }.with_source_crop(c);
                assert!(v.source_crop().iter().zip(c).all(|(a, b)| (a - b).abs() < 1e-6));
                // 四隅は、どの向きでも元の絵の同じ範囲に収まる
                let (mut lo, mut hi) = ((9.0f32, 9.0f32), (-9.0f32, -9.0f32));
                for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                    let p = at(&v, x, y);
                    lo = (lo.0.min(p.0), lo.1.min(p.1));
                    hi = (hi.0.max(p.0), hi.1.max(p.1));
                }
                assert!(near(lo, (0.1, 0.2)) && near(hi, (0.7, 0.95)), "{turns} {mirror} {lo:?} {hi:?}");
                // 画面で見て時計回りに回る。左上にあったものは右上へ行く
                let t = v.turned();
                assert!(near(at(&t, 1.0, 0.0), at(&v, 0.0, 0.0)));
                assert!(t.source_crop().iter().zip(c).all(|(a, b)| (a - b).abs() < 1e-6));
                let f = v.flipped();
                assert!(near(at(&f, 1.0, 0.0), at(&v, 0.0, 0.0)));
                assert!(f.source_crop().iter().zip(c).all(|(a, b)| (a - b).abs() < 1e-6));
            }
        }
    }

    #[test]
    fn camera_controls_are_left_out() {
        // 縦 996x2160 で、上 12% と、上から 68% より下が操作部
        let v = View::default().with_source_crop(camera_crop(0));
        assert!(at(&v, 0.0, 0.0).1 > 0.12 && at(&v, 0.0, 1.0).1 < 0.68);
        assert_eq!(v.size(996.0, 2160.0).0, 996.0);
    }

    #[test]
    fn arrangement() {
        let (m, s) = (Some((2732.0, 2048.0)), Some((1080.0, 1920.0)));
        let w = Wipe::default();
        let (a, b) = compose(1920.0, 1080.0, Arrange::Wipe, m, s, &w);
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_eq!((a.h, a.y), (1080.0, 0.0));
        assert!(b.right() <= 1920.0 && b.bottom() <= 1080.0 && (b.w / b.h - 0.5625).abs() < 0.01);
        let (a, b) = compose(1920.0, 1080.0, Arrange::Side, m, s, &w);
        let (a, b) = (a.unwrap(), b.unwrap());
        assert!(a.right() <= b.x && b.right() <= 1920.0 && (a.h - b.h).abs() <= 1.0);
        assert_eq!(compose(1920.0, 1080.0, Arrange::Single, m, s, &w).1, None);
        // 主画面だけが切れたら、残った方が全体に広がる
        assert_eq!(compose(1920.0, 1080.0, Arrange::Wipe, None, s, &w).1.unwrap().h, 1080.0);
    }

    #[test]
    fn wipe_round_trip_and_snap() {
        let w = Wipe { x: 0.3, y: 0.7, ..Default::default() };
        let r = wipe_rect(1600.0, 900.0, 9.0, 16.0, &w);
        let b = wipe_at(1600.0, 900.0, 9.0, 16.0, &w, r.x, r.y);
        assert!((b.x - 0.3).abs() < 0.01 && (b.y - 0.7).abs() < 0.01);
        let s = Wipe { x: 0.96, y: 0.53, ..w }.snapped();
        assert_eq!((s.x, s.y), (1.0, 0.5));
        let far = wipe_at(1600.0, 900.0, 9.0, 16.0, &w, -500.0, 9999.0);
        assert_eq!((far.x, far.y), (0.0, 1.0));
    }

    #[test]
    fn window_keeps_area_and_limits() {
        let (w, h) = window_size(800.0 * 450.0, 9.0, 16.0, (1900.0, 1000.0), 200.0);
        assert_eq!((w, h), (450.0, 800.0));
        let (w, h) = window_size(4e6, 9.0, 16.0, (1900.0, 1000.0), 200.0);
        assert!(h <= 1000.0 && (w / h - 0.5625).abs() < 0.01);
    }
}
