//! 動きの決まり。長さと跳ね方はここだけに書き、使う側は名前で選ぶ。
//!
//! 場所と大きさは、ばねで動かす。途中で行き先が変わっても、そのときの速さを引き継ぐ。
//! 濃さと色は、決まった長さの曲線で変える。動きを減らす設定では、濃さと色だけが短く変わる。

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    /// すぐ動き出して、静かに着く。
    Out,
    /// ゆっくり動き出して、そのまま去る。
    In,
    /// 両端をならす。
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    /// `secs` は着くまでのおおよその時間、`bounce` は行き過ぎる度合い(0 なら行き過ぎない)。
    Spring { secs: f32, bounce: f32 },
    Time { ms: f32, curve: Curve },
}

const fn spring(secs: f32, bounce: f32) -> Move {
    Move::Spring { secs, bounce }
}
const fn time(ms: f32, curve: Curve) -> Move {
    Move::Time { ms, curve }
}

// ---- 部品 ----

/// 指したときの色。
pub const HOVER: Move = time(120.0, Curve::Out);
/// 押し込む。指に遅れない速さにする。
pub const PRESS: Move = spring(0.10, 0.0);
/// 離して戻る。少しだけ行き過ぎて、押した手応えを返す。
pub const RELEASE: Move = spring(0.34, 0.38);
/// 選択の印が、選んだものへ移る。
pub const SELECT: Move = spring(0.30, 0.12);
/// 選んだものの色。
pub const TINT: Move = time(150.0, Curve::Out);
/// 出る。
pub const ENTER: Move = time(190.0, Curve::Out);
/// 出るときの場所。
pub const RISE: Move = spring(0.40, 0.16);
/// 消える。出るより短くする。
pub const LEAVE: Move = time(130.0, Curve::In);
/// 欄や面が入れ替わる。
pub const TURN: Move = spring(0.30, 0.0);
/// 並びの中で、場所が変わる。
pub const SHUFFLE: Move = spring(0.32, 0.10);
/// 中身を送る。
pub const SCROLL: Move = spring(0.14, 0.0);
/// 音の目盛り。
pub const LEVEL: Move = time(80.0, Curve::Out);
/// 通知の絵や印が、起きた場所から通知へ移る。
pub const FLY: Move = spring(0.46, 0.0);
/// 撮った瞬間の光。
pub const FLASH: Move = time(260.0, Curve::Out);
/// 水面の波が 1 つ広がる。
pub const RIPPLE: Move = time(1500.0, Curve::Out);
/// 番号や手順が、読む順に続いて出る間隔(ミリ秒)。
pub const BEAT: f32 = 75.0;
/// 案内の手順が移る。
pub const GUIDE: Move = time(320.0, Curve::Both);

// ---- 映像 ----

/// 新しい場所へ移る(入れ替え、並べ替え、プロファイル、端末の回転)。画面共有にも写るので、行き過ぎさせない。
pub const PLACE: Move = spring(0.44, 0.0);
/// 切り抜きと拡大。
pub const REFRAME: Move = spring(0.34, 0.0);
/// 待機画面の端末と、映像の間を行き来する。
pub const GROW: Move = spring(0.60, 0.0);
/// `GROW` で戻る映像が、端末の絵とほぼ重なるまで(ミリ秒)。
pub const LANDED: f32 = 580.0;
/// 下のバーへ隠れる、そこから戻る。
pub const TUCK: Move = spring(0.40, 0.0);
/// つかんで浮く。
pub const LIFT: Move = spring(0.22, 0.20);
/// つかむ前に残っていた動きを、指へ追い付かせる。
pub const CATCH: Move = spring(0.12, 0.0);
/// 離して、角や端へ収まる。
pub const DROP: Move = spring(0.42, 0.16);
/// 切れた映像が沈む。
pub const SINK: Move = time(760.0, Curve::Both);
/// 水面が晴れるように戻る。
pub const CLEAR: Move = time(420.0, Curve::Out);
/// 待機画面と入れ替わる。
pub const VEIL: Move = time(340.0, Curve::Both);
/// 窓の大きさが、映像の形に合う。
pub const WINDOW: Move = time(280.0, Curve::Out);
/// 絵が切り替わる境目(回転、反転、重なりの入れ替え)。
pub const CROSS: Move = time(200.0, Curve::Both);

/// 動きを減らす設定での、濃淡の長さ。
const STILL: f32 = 90.0;

impl Curve {
    pub fn at(self, k: f32) -> f32 {
        let k = k.clamp(0.0, 1.0);
        match self {
            Curve::Out => 1.0 - (1.0 - k).powi(3),
            Curve::In => k * k,
            Curve::Both => k * k * (3.0 - 2.0 * k),
        }
    }
}

impl Move {
    /// 動きを減らす設定での代わり。`None` は、動かさずにすぐ着かせる。
    pub fn calm(self) -> Option<Move> {
        match self {
            Move::Time { ms, curve } => Some(Move::Time { ms: ms.min(STILL), curve }),
            Move::Spring { .. } => None,
        }
    }
    /// 動き始めてから `ms` 後の進み具合。1 回きりの動きに使う。
    pub fn after(self, ms: f32) -> f32 {
        if ms <= 0.0 {
            return 0.0;
        }
        match self {
            Move::Time { ms: all, curve } => curve.at(ms / all),
            Move::Spring { .. } => {
                let mut v = Value::at(0.0);
                v.step(1.0, self, ms, 0.0);
                v.now
            }
        }
    }
}

/// 動いている値 1 つ。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Value {
    pub now: f32,
    /// 1 秒あたりの速さ。
    pub vel: f32,
    from: f32,
    to: f32,
    t: f32,
}

impl Value {
    pub fn at(v: f32) -> Value {
        Value { now: v, vel: 0.0, from: v, to: v, t: 0.0 }
    }
    /// `to` へ向けて `dt`(ミリ秒)だけ進める。まだ動いていれば `true`。差が `eps` を切ったら着いたことにする。
    pub fn step(&mut self, to: f32, m: Move, dt: f32, eps: f32) -> bool {
        match m {
            Move::Time { ms, curve } => {
                if to != self.to {
                    (self.from, self.to, self.t) = (self.now, to, 0.0);
                }
                if self.now == to {
                    self.vel = 0.0;
                    return false;
                }
                self.t += dt;
                let was = self.now;
                self.now = if self.t >= ms { to } else { self.from + (to - self.from) * curve.at(self.t / ms) };
                self.vel = if self.now == to { 0.0 } else { (self.now - was) / (dt / 1000.0).max(1e-4) };
                self.now != to
            }
            Move::Spring { secs, bounce } => {
                let (mut x, mut v, s) = (self.now - to, self.vel, dt / 1000.0);
                let w = std::f32::consts::TAU / secs;
                let z = 1.0 - bounce;
                if z >= 0.999 {
                    let (e, b) = ((-w * s).exp(), v + w * x);
                    (x, v) = ((x + b * s) * e, (v - b * w * s) * e);
                } else {
                    let d = w * (1.0 - z * z).sqrt();
                    let (e, b) = ((-z * w * s).exp(), (v + z * w * x) / d);
                    let (sn, cs) = (d * s).sin_cos();
                    (x, v) = (e * (x * cs + b * sn), e * ((b * d - z * w * x) * cs - (x * d + z * w * b) * sn));
                }
                let done = x.abs() <= eps && v.abs() <= eps * w;
                (self.now, self.vel) = if done { (to, 0.0) } else { (to + x, v) };
                (self.from, self.to, self.t) = (self.now, to, 0.0);
                !done
            }
        }
    }
    /// 動きを飛ばして着かせる。
    pub fn set(&mut self, v: f32) {
        *self = Value::at(v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spring_arrives_and_does_not_depend_on_the_frame_rate() {
        for m in [PLACE, DROP, RELEASE, PRESS] {
            let (mut a, mut b) = (Value::at(0.0), Value::at(0.0));
            for _ in 0..12 {
                a.step(1.0, m, 16.0, 0.0);
            }
            for _ in 0..48 {
                b.step(1.0, m, 4.0, 0.0);
            }
            assert!((a.now - b.now).abs() < 1e-3, "{m:?} {} {}", a.now, b.now);
            let mut n = 0;
            while a.step(1.0, m, 16.0, 0.002) {
                n += 1;
                assert!(n < 120);
            }
            assert_eq!(a.now, 1.0);
        }
    }

    #[test]
    fn turning_back_halfway_keeps_the_speed() {
        let mut a = Value::at(0.0);
        for _ in 0..5 {
            a.step(1.0, PLACE, 16.0, 0.0);
        }
        let (x, v) = (a.now, a.vel);
        assert!(v > 0.0);
        a.step(0.0, PLACE, 1.0, 0.0);
        // 向きを変えた直後も、位置と速さが飛ばない
        assert!((a.now - x).abs() < 0.01 && a.vel > v * 0.6);
    }

    #[test]
    fn a_timed_change_restarts_from_where_it_is() {
        let mut a = Value::at(0.0);
        for _ in 0..4 {
            a.step(1.0, ENTER, 16.0, 0.0);
        }
        let x = a.now;
        a.step(0.0, LEAVE, 1.0, 0.0);
        assert!((a.now - x).abs() < 0.02);
        for _ in 0..12 {
            a.step(0.0, LEAVE, 16.0, 0.0);
        }
        assert_eq!(a.now, 0.0);
    }
}
