//! AAC-ELD(44.1kHz、2ch、480 サンプル、SBR なし)の復号。
//! AirPlay の画面ミラーリングで使われる AudioSpecificConfig f8e85000 だけを扱う。
//! 窓の重ね方と係数の並べ替えは FFmpeg の aacdec(LGPL-2.1-or-later)に従う。

use crate::aac_tables::*;
use std::sync::OnceLock;

pub const FRAME: usize = 480;
const SWB: usize = 35;
const TNS_MAX_BANDS: usize = 32;

const ZERO: u8 = 0;
const ESC: u8 = 11;
const NOISE: u8 = 13;
const INTENSITY2: u8 = 14;
const INTENSITY: u8 = 15;

struct Bits<'a> {
    d: &'a [u8],
    p: usize,
}

impl Bits<'_> {
    /// 続く 32 ビット。終わりを越えた部分は 0。
    fn peek(&self) -> u32 {
        let i = self.p >> 3;
        let mut v = 0u64;
        for k in 0..5 {
            v = v << 8 | self.d.get(i + k).copied().unwrap_or(0) as u64;
        }
        (v >> (8 - (self.p & 7))) as u32
    }
    fn u(&mut self, n: usize) -> Option<u32> {
        if n == 0 {
            return Some(0);
        }
        if self.p + n > self.d.len() * 8 {
            return None;
        }
        let v = self.peek() >> (32 - n);
        self.p += n;
        Some(v)
    }
}

/// 先頭 9 ビットで引ける表と、長い符号の並び。
struct Vlc {
    fast: Vec<(u16, u8)>,
    slow: Vec<(u32, u8, u16)>,
}

const FAST: usize = 9;

impl Vlc {
    fn new(codes: impl Iterator<Item = (u32, u8)>) -> Vlc {
        let mut v = Vlc { fast: vec![(0, 0); 1 << FAST], slow: vec![] };
        for (i, (code, len)) in codes.enumerate() {
            let l = len as usize;
            if l <= FAST {
                let at = (code as usize) << (FAST - l);
                v.fast[at..at + (1 << (FAST - l))].fill((i as u16, len));
            } else {
                v.slow.push((code << (32 - l), len, i as u16));
            }
        }
        v.slow.sort_by_key(|s| s.1);
        v
    }
    fn get(&self, b: &mut Bits) -> Option<usize> {
        let w = b.peek();
        let (s, l) = self.fast[(w >> (32 - FAST)) as usize];
        let (s, l) = if l > 0 {
            (s, l)
        } else {
            let e = self.slow.iter().find(|e| (w ^ e.0) >> (32 - e.1 as u32) == 0)?;
            (e.2, e.1)
        };
        b.p += l as usize;
        (b.p <= b.d.len() * 8).then_some(s as usize)
    }
}

struct Tables {
    sf: Vlc,
    books: Vec<Vlc>,
    pow43: Vec<f32>,
    pow_sf: Vec<f32>,
    mdct: Mdct,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let b = |c: &[u16], l: &[u8]| Vlc::new(c.iter().map(|c| *c as u32).zip(l.iter().copied()));
        Tables {
            sf: Vlc::new(SF_CODE.iter().copied().zip(SF_BITS.iter().copied())),
            books: vec![
                b(&CODES1, &BITS1),
                b(&CODES2, &BITS2),
                b(&CODES3, &BITS3),
                b(&CODES4, &BITS4),
                b(&CODES5, &BITS5),
                b(&CODES6, &BITS6),
                b(&CODES7, &BITS7),
                b(&CODES8, &BITS8),
                b(&CODES9, &BITS9),
                b(&CODES10, &BITS10),
                b(&CODES11, &BITS11),
            ],
            pow43: (0..8192).map(|i| (i as f32).powf(4.0 / 3.0)).collect(),
            // 添字 0 が 2^(-200/4)
            pow_sf: (0..456).map(|i| 2f64.powf((i as f64 - 200.0) / 4.0) as f32).collect(),
            mdct: Mdct::new(),
        }
    })
}

/// 2^(v/4)
fn gain(t: &Tables, v: i32) -> f32 {
    t.pow_sf[(v + 200).clamp(0, 455) as usize]
}

const N2: usize = FRAME;
const N4: usize = FRAME / 2;

/// 逆 MDCT のうち、折り返しを除いた中央の 480 点を求める。
struct Mdct {
    tw: Vec<(f32, f32)>,
    fft: Vec<(f32, f32)>,
}

type C = (f32, f32);

fn mul(a: C, b: C) -> C {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

impl Mdct {
    fn new() -> Mdct {
        let n = (2 * N2) as f64;
        let scale = (1.0 / 32768.0f64).sqrt() * (1.0 / N2 as f64).sqrt();
        let tw = (0..N4)
            .map(|i| {
                let a = std::f64::consts::TAU * (i as f64 + 0.125) / n;
                ((-a.cos() * scale) as f32, (-a.sin() * scale) as f32)
            })
            .collect();
        let fft = (0..N4)
            .map(|i| {
                let a = std::f64::consts::TAU * i as f64 / N4 as f64;
                (a.cos() as f32, a.sin() as f32)
            })
            .collect();
        Mdct { tw, fft }
    }

    /// 逆向き(指数が正)の FFT。240 = 4*4*3*5 を基数ごとに分ける。
    fn dft(&self, x: &mut [C; N4]) {
        let mut a = *x;
        let mut b = [(0.0, 0.0); N4];
        let mut done = 1; // 変換済みの長さ
        for radix in [4usize, 4, 3, 5] {
            let groups = N4 / (done * radix);
            for g in 0..groups {
                for k in 0..done {
                    let mut v = [(0.0f32, 0.0f32); 5];
                    for (r, v) in v.iter_mut().enumerate().take(radix) {
                        let w = self.fft[(r * k * groups) % N4];
                        *v = mul(a[(g + r * groups) * done + k], w);
                    }
                    for q in 0..radix {
                        let mut s = v[0];
                        for (r, v) in v.iter().enumerate().take(radix).skip(1) {
                            let p = mul(*v, self.fft[(r * q * (N4 / radix)) % N4]);
                            s = (s.0 + p.0, s.1 + p.1);
                        }
                        b[g * done * radix + q * done + k] = s;
                    }
                }
            }
            std::mem::swap(&mut a, &mut b);
            done *= radix;
        }
        *x = a;
    }

    fn inverse_half(&self, input: &[f32; N2], out: &mut [f32; N2]) {
        let mut z = [(0.0f32, 0.0f32); N4];
        for (k, z) in z.iter_mut().enumerate() {
            *z = mul((input[N2 - 1 - 2 * k], input[2 * k]), self.tw[k]);
        }
        self.dft(&mut z);
        for k in 0..N4 / 2 {
            let (lo, hi) = (N4 / 2 - k - 1, N4 / 2 + k);
            let (a, b) = (z[lo], z[hi]);
            let (tl, th) = (self.tw[lo], self.tw[hi]);
            let r0 = mul((a.1, a.0), (tl.1, tl.0));
            let r1 = mul((b.1, b.0), (th.1, th.0));
            out[2 * lo] = r0.0;
            out[2 * hi + 1] = r0.1;
            out[2 * hi] = r1.0;
            out[2 * lo + 1] = r1.1;
        }
    }
}

struct Channel {
    band: [u8; SWB],
    sf: [f32; SWB],
    coef: [f32; FRAME],
    tns: Vec<Tns>,
    saved: [f32; FRAME * 3],
}

struct Tns {
    len: usize,
    down: bool,
    coef: Vec<f32>,
}

pub struct Decoder {
    ch: [Channel; 2],
    rng: u32,
    /// 欠けを補うため、直前の係数を取っておく。
    last: [[f32; FRAME]; 2],
    fade: f32,
}

impl Default for Decoder {
    fn default() -> Self {
        let c = || Channel {
            band: [0; SWB],
            sf: [0.0; SWB],
            coef: [0.0; FRAME],
            tns: vec![],
            saved: [0.0; FRAME * 3],
        };
        Decoder { ch: [c(), c()], rng: 0x1f2e3d4c, last: [[0.0; FRAME]; 2], fade: 0.0 }
    }
}

impl Decoder {
    /// 1 フレームを復号し、左右交互の 960 サンプルを `out` に足す。
    /// 壊れていれば `false` を返し、直前の音を弱めた補間を足す。
    pub fn decode(&mut self, d: &[u8], out: &mut Vec<f32>) -> bool {
        if self.parse(d).is_some() {
            self.last = [self.ch[0].coef, self.ch[1].coef];
            self.fade = 1.0;
            self.synth(out);
            true
        } else {
            self.conceal(out);
            false
        }
    }

    /// 欠けた 1 フレームの補間。続けて欠けるほど小さくする。
    pub fn conceal(&mut self, out: &mut Vec<f32>) {
        self.fade *= 0.6;
        let g = if self.fade < 0.05 { 0.0 } else { self.fade };
        for (c, l) in self.ch.iter_mut().zip(&self.last) {
            c.coef.iter_mut().zip(l).for_each(|(c, l)| *c = l * g);
        }
        self.synth(out);
    }

    fn synth(&mut self, out: &mut Vec<f32>) {
        let mut pcm = [[0.0f32; FRAME]; 2];
        for (c, o) in self.ch.iter_mut().zip(&mut pcm) {
            c.synth(o);
        }
        out.reserve(FRAME * 2);
        for i in 0..FRAME {
            out.push(pcm[0][i]);
            out.push(pcm[1][i]);
        }
    }

    fn parse(&mut self, d: &[u8]) -> Option<()> {
        let t = tables();
        let mut b = Bits { d, p: 0 };
        // ELD では 2ch の要素が必ず共通の窓を使う
        let max_sfb = b.u(6)? as usize;
        if max_sfb > SWB {
            return None;
        }
        let ms = b.u(2)?;
        let mut mask = [ms == 2; SWB];
        match ms {
            1 => {
                for m in &mut mask[..max_sfb] {
                    *m = b.u(1)? == 1;
                }
            }
            3 => return None,
            _ => {}
        }
        for c in &mut self.ch {
            c.parse(&mut b, t, max_sfb, &mut self.rng)?;
        }
        let (l, r) = self.ch.split_at_mut(1);
        let (l, r) = (&mut l[0], &mut r[0]);
        for s in 0..max_sfb {
            let range = SWB_480_48[s] as usize..SWB_480_48[s + 1] as usize;
            if mask[s] && l.band[s] < NOISE && r.band[s] < NOISE {
                for i in range {
                    let (a, b) = (l.coef[i], r.coef[i]);
                    l.coef[i] = a + b;
                    r.coef[i] = a - b;
                }
            } else if r.band[s] >= INTENSITY2 {
                let mut g = if r.band[s] == INTENSITY { 1.0 } else { -1.0 };
                if ms != 0 && mask[s] {
                    g = -g;
                }
                for i in range {
                    r.coef[i] = l.coef[i] * g * r.sf[s];
                }
            }
        }
        for c in &mut self.ch {
            c.apply_tns(max_sfb);
            if c.coef.iter().any(|v| !v.is_finite() || v.abs() > 1e12) {
                return None;
            }
        }
        Some(())
    }
}

impl Channel {
    fn parse(&mut self, b: &mut Bits, t: &Tables, max_sfb: usize, rng: &mut u32) -> Option<()> {
        self.coef = [0.0; FRAME];
        self.band = [ZERO; SWB];
        self.tns.clear();
        let global = b.u(8)? as i32;
        let mut k = 0;
        while k < max_sfb {
            let kind = b.u(4)? as u8;
            if kind == 12 {
                return None;
            }
            let mut end = k;
            loop {
                let n = b.u(5)? as usize;
                end += n;
                if end > max_sfb {
                    return None;
                }
                if n != 31 {
                    break;
                }
            }
            self.band[k..end].fill(kind);
            k = end;
        }
        let (mut sf, mut noise, mut pos, mut first) = (global, global - 90, 0i32, true);
        for s in 0..max_sfb {
            self.sf[s] = match self.band[s] {
                ZERO => 0.0,
                INTENSITY | INTENSITY2 => {
                    pos += t.sf.get(b)? as i32 - 60;
                    gain(t, -pos.clamp(-155, 100))
                }
                NOISE => {
                    noise += if std::mem::take(&mut first) { b.u(9)? as i32 - 256 } else { t.sf.get(b)? as i32 - 60 };
                    gain(t, noise.clamp(-100, 155))
                }
                _ => {
                    sf += t.sf.get(b)? as i32 - 60;
                    if !(0..256).contains(&sf) {
                        return None;
                    }
                    gain(t, sf - 100)
                }
            };
        }
        if b.u(1)? == 1 {
            self.parse_tns(b)?;
        }
        for s in 0..max_sfb {
            let (from, to) = (SWB_480_48[s] as usize, SWB_480_48[s + 1] as usize);
            match self.band[s] {
                ZERO | INTENSITY | INTENSITY2 => {}
                NOISE => {
                    let mut e = 0.0;
                    for c in &mut self.coef[from..to] {
                        *rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                        *c = *rng as i32 as f32 / 2147483648.0;
                        e += *c * *c;
                    }
                    let g = self.sf[s] / e.max(1e-20).sqrt();
                    self.coef[from..to].iter_mut().for_each(|c| *c *= g);
                }
                book => spectrum(b, t, book, self.sf[s], &mut self.coef[from..to])?,
            }
        }
        Some(())
    }

    fn parse_tns(&mut self, b: &mut Bits) -> Option<()> {
        let n = b.u(2)?;
        if n == 0 {
            return Some(());
        }
        let res = b.u(1)? as usize;
        for _ in 0..n {
            let len = b.u(6)? as usize;
            let order = b.u(5)? as usize;
            if order > 12 {
                return None;
            }
            let mut f = Tns { len, down: false, coef: vec![] };
            if order > 0 {
                f.down = b.u(1)? == 1;
                let comp = b.u(1)? as usize;
                let map: &[f32] = match (comp, res) {
                    (0, 0) => &TNS_0_3,
                    (0, _) => &TNS_0_4,
                    (_, 0) => &TNS_1_3,
                    _ => &TNS_1_4,
                };
                for _ in 0..order {
                    f.coef.push(map[b.u(res + 3 - comp)? as usize]);
                }
            }
            self.tns.push(f);
        }
        Some(())
    }

    fn apply_tns(&mut self, max_sfb: usize) {
        let limit = TNS_MAX_BANDS.min(max_sfb);
        let mut bottom = SWB;
        for f in &self.tns {
            let top = bottom;
            bottom = top.saturating_sub(f.len);
            if f.coef.is_empty() {
                continue;
            }
            // 反射係数から予測係数へ
            let mut lpc: Vec<f32> = Vec::with_capacity(f.coef.len());
            for &r in &f.coef {
                let r = -r;
                let p = lpc.clone();
                for (i, l) in lpc.iter_mut().enumerate() {
                    *l += r * p[p.len() - 1 - i];
                }
                lpc.push(r);
            }
            let (from, to) = (SWB_480_48[bottom.min(limit)] as usize, SWB_480_48[top.min(limit)] as usize);
            for m in 0..to.saturating_sub(from) {
                let at = |k: usize| if f.down { to - 1 - k } else { from + k };
                let mut v = self.coef[at(m)];
                for i in 1..=m.min(lpc.len()) {
                    v -= self.coef[at(m - i)] * lpc[i - 1];
                }
                self.coef[at(m)] = v;
            }
        }
    }

    fn synth(&mut self, out: &mut [f32; FRAME]) {
        const N: usize = FRAME;
        const H: usize = N / 2;
        const Q: usize = N / 4;
        let c = &mut self.coef;
        for i in (0..H).step_by(2) {
            let t = c[i];
            c[i] = -c[N - 1 - i];
            c[N - 1 - i] = t;
            let t = -c[i + 1];
            c[i + 1] = c[N - 2 - i];
            c[N - 2 - i] = t;
        }
        let mut buf = [0.0f32; N];
        tables().mdct.inverse_half(c, &mut buf);
        buf.iter_mut().skip(1).step_by(2).for_each(|v| *v = -*v);
        let (s, w) = (&self.saved, &WINDOW_480);
        for i in Q..H {
            out[i - Q] = buf[H - 1 - i] * w[i - Q] + s[i + H] * w[i + N - Q]
                - s[N + H - 1 - i] * w[i + 2 * N - Q]
                - s[2 * N + H + i] * w[i + 3 * N - Q];
        }
        for i in 0..H {
            out[Q + i] = buf[i] * w[i + H - Q] - s[N - 1 - i] * w[i + H + N - Q] - s[N + i] * w[i + H + 2 * N - Q]
                + s[3 * N - 1 - i] * w[i + H + 3 * N - Q];
        }
        for i in 0..Q {
            out[H + Q + i] =
                buf[i + H] * w[i + N - Q] - s[H - 1 - i] * w[i + 2 * N - Q] - s[N + H + i] * w[i + 3 * N - Q];
        }
        self.saved.copy_within(0..2 * N, N);
        self.saved[..N].copy_from_slice(&buf);
    }
}

fn spectrum(b: &mut Bits, t: &Tables, book: u8, sf: f32, out: &mut [f32]) -> Option<()> {
    let vlc = &t.books[book as usize - 1];
    let (dim, base, signed) = match book {
        1 | 2 => (4, 3, true),
        3 | 4 => (4, 3, false),
        5 | 6 => (2, 9, true),
        7 | 8 => (2, 8, false),
        9 | 10 => (2, 13, false),
        _ => (2, 17, false),
    };
    for q in out.chunks_exact_mut(dim) {
        let mut i = vlc.get(b)?;
        let mut v = [0i32; 4];
        for x in v[..dim].iter_mut().rev() {
            *x = (i % base) as i32;
            i /= base;
        }
        let mut neg = [false; 4];
        for (x, n) in v[..dim].iter_mut().zip(&mut neg) {
            if signed {
                *x -= base as i32 / 2;
                *n = *x < 0;
                *x = x.abs();
            } else if *x != 0 {
                *n = b.u(1)? == 1;
            }
        }
        for ((x, n), o) in v[..dim].iter_mut().zip(neg).zip(q) {
            if book == ESC && *x == 16 {
                let mut e = 4;
                while b.u(1)? == 1 {
                    e += 1;
                    if e > 12 {
                        return None;
                    }
                }
                *x = (1 << e) + b.u(e)? as i32;
            }
            let m = t.pow43[*x as usize] * sf;
            *o = if n { -m } else { m };
        }
    }
    Some(())
}

/// 定義どおりの計算。速い版の照合に使う。
#[cfg(test)]
fn naive_half(input: &[f32; N2], out: &mut [f32; N2]) {
    let scale = 1.0 / 32768.0 / N2 as f64;
    let phase = std::f64::consts::PI / (4 * N2) as f64;
    for i in 0..N4 {
        let sum = |at: usize| -> f64 {
            input.iter().enumerate().map(|(j, v)| ((2 * j + 1) as f64 * phase * at as f64).cos() * *v as f64).sum()
        };
        out[i] = (sum(2 * N2 - 2 * i - 1) * scale) as f32;
        out[i + N4] = (-sum(3 * N2 + 2 * i + 1) * scale) as f32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_transform_matches_definition() {
        let mut x = [0.0f32; N2];
        let mut r = 1u32;
        for v in &mut x {
            r = r.wrapping_mul(1664525).wrapping_add(1013904223);
            *v = (r as i32 as f32) / 65536.0;
        }
        let (mut a, mut b) = ([0.0; N2], [0.0; N2]);
        tables().mdct.inverse_half(&x, &mut a);
        naive_half(&x, &mut b);
        let err: f32 = a.iter().zip(&b).map(|(a, b)| (a - b).powi(2)).sum::<f32>().sqrt();
        let mag: f32 = b.iter().map(|b| b * b).sum::<f32>().sqrt();
        println!("err {err} mag {mag} a {:?} b {:?}", &a[..4], &b[..4]);
        assert!(err < mag * 1e-3);
    }

    /// ffmpeg で復号した結果と比べる(入力は fdk-aac で作った 1 秒の合成音)。
    #[test]
    fn matches_reference() {
        let d = include_bytes!("../tests/data/mix-eld-480.lp");
        let want = include_bytes!("../tests/data/mix-eld-480.last.f32");
        let (mut dec, mut out, mut p) = (Decoder::default(), vec![], 0);
        while p < d.len() {
            let n = u32::from_be_bytes(d[p..p + 4].try_into().unwrap()) as usize;
            assert!(dec.decode(&d[p + 4..p + 4 + n], &mut out));
            p += 4 + n;
        }
        let want = want.chunks(4).map(|c| f32::from_le_bytes(c.try_into().unwrap()));
        let tail = &out[out.len() - 9600..];
        assert!(tail.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-5));
    }

    #[test]
    fn random_frames_never_panic() {
        let mut d = Decoder::default();
        let mut r = 9u32;
        let mut out = vec![];
        for i in 0..20000usize {
            let f: Vec<u8> = (0..i % 700)
                .map(|_| {
                    r = r.wrapping_mul(1664525).wrapping_add(1013904223);
                    (r >> 13) as u8
                })
                .collect();
            out.clear();
            d.decode(&f, &mut out);
            assert_eq!(out.len(), 960);
            assert!(out.iter().all(|v| v.is_finite()));
        }
    }
}
