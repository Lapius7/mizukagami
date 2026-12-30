//! ALAC(16 ビット、2ch、352 サンプル)の復号。音声だけを送る再生で使われる。

struct Bits<'a> {
    d: &'a [u8],
    p: usize,
}

impl Bits<'_> {
    fn peek(&self) -> u32 {
        let i = self.p >> 3;
        let v = (0..5).fold(0u64, |v, k| v << 8 | self.d.get(i + k).copied().unwrap_or(0) as u64);
        (v >> (8 - (self.p & 7))) as u32
    }
    fn u(&mut self, n: u32) -> Option<u32> {
        if self.p + n as usize > self.d.len() * 8 {
            return None;
        }
        let v = if n == 0 { 0 } else { self.peek() >> (32 - n) };
        self.p += n as usize;
        Some(v)
    }
    fn scalar(&mut self, k: u32, bps: u32) -> Option<u32> {
        let ones = (!self.peek()).leading_zeros().min(9);
        if ones == 9 {
            self.u(9)?;
            return self.u(bps);
        }
        self.u(ones + 1)?;
        if k == 1 {
            return Some(ones);
        }
        let x = (ones << k) - ones;
        let e = self.peek() >> (32 - k);
        if e > 1 {
            self.u(k)?;
            Some(x + e - 1)
        } else {
            self.u(k - 1)?;
            Some(x)
        }
    }
}

pub const FRAME: usize = 352;
const MAX_FRAME: usize = 4096;

fn sext(v: i32, bits: u32) -> i32 {
    v.wrapping_shl(32 - bits) >> (32 - bits)
}

fn residual(b: &mut Bits, n: usize, bps: u32, modifier: u32) -> Option<Vec<i32>> {
    let mult = 40 * modifier / 4;
    let (mut hist, mut sign) = (10u32, 0u32);
    let mut out = vec![0i32; n];
    let mut i = 0;
    while i < n {
        let k = ((hist >> 9) + 3).ilog2().min(14);
        let x = b.scalar(k, bps)?.wrapping_add(sign);
        sign = 0;
        out[i] = (x >> 1) as i32 ^ -((x & 1) as i32);
        hist = if x > 0xffff { 0xffff } else { hist + x * mult - ((hist * mult) >> 9) };
        i += 1;
        if hist < 128 && i < n {
            let k = (7 - hist.max(1).ilog2() + ((hist + 16) >> 6)).min(14);
            let run = b.scalar(k, 16)? as usize;
            if run > n - i {
                return None;
            }
            i += run;
            sign = (run <= 0xffff) as u32;
            hist = 0;
        }
    }
    Some(out)
}

fn predict(e: &[i32], bps: u32, coef: &mut [i32], quant: u32, simple: bool) -> Vec<i32> {
    let n = e.len();
    let order = coef.len();
    if order == 0 && !simple {
        return e.to_vec();
    }
    let mut out = vec![0i32; n];
    out[0] = e[0];
    let warm = if simple { n - 1 } else { order.min(n - 1) };
    for i in 1..=warm {
        out[i] = sext(out[i - 1].wrapping_add(e[i]), bps);
    }
    for i in warm + 1..n {
        let base = out[i - order - 1];
        let mut sum = 0i32;
        for j in 0..order {
            sum = sum.wrapping_add(out[i - order + j].wrapping_sub(base).wrapping_mul(coef[j]));
        }
        let round = if quant > 0 { 1i32 << (quant - 1) } else { 0 };
        let v = (sum.wrapping_add(round) >> quant).wrapping_add(base).wrapping_add(e[i]);
        out[i] = sext(v, bps);
        let s = e[i].signum();
        let mut err = e[i];
        for j in 0..order {
            if err.wrapping_mul(s) <= 0 {
                break;
            }
            let d = base.wrapping_sub(out[i - order + j]);
            let g = d.signum() * s;
            coef[j] -= g;
            err = err.wrapping_sub((d.wrapping_mul(g) >> quant).wrapping_mul(j as i32 + 1));
        }
    }
    out
}

/// 1 パケット(`frame` サンプル)を復号し、左右交互の PCM を返す。
pub fn decode(d: &[u8], frame: usize, out: &mut Vec<f32>) -> Option<()> {
    let mut b = Bits { d, p: 0 };
    let tag = b.u(3)?;
    if tag > 1 {
        return None;
    }
    let ch = tag as usize + 1;
    b.u(4)?;
    b.u(12)?;
    let sized = b.u(1)? == 1;
    let extra = b.u(2)?;
    let raw = b.u(1)? == 1;
    if extra != 0 {
        return None;
    }
    let n = if sized { b.u(32)? as usize } else { frame };
    if n == 0 || n > frame.min(MAX_FRAME) {
        return None;
    }
    let mut pcm: Vec<Vec<i32>> = Vec::new();
    if raw {
        pcm = vec![vec![0; n]; ch];
        for i in 0..n {
            for c in pcm.iter_mut() {
                c[i] = b.u(16)? as i16 as i32;
            }
        }
    } else {
        let bps = 16 + ch as u32 - 1;
        let shift = b.u(8)?;
        let weight = b.u(8)? as i32;
        if shift > 31 {
            return None;
        }
        let mut head = Vec::new();
        for _ in 0..ch {
            let (kind, quant, modifier, order) = (b.u(4)?, b.u(4)?, b.u(3)?, b.u(5)? as usize);
            let mut c = vec![0i32; order];
            for v in c.iter_mut().rev() {
                *v = b.u(16)? as i16 as i32;
            }
            head.push((kind, quant, modifier, c));
        }
        for (kind, quant, modifier, mut c) in head {
            let mut e = residual(&mut b, n, bps, modifier)?;
            if kind == 15 {
                e = predict(&e, bps, &mut [], 0, true);
            }
            let simple = c.len() == 31;
            pcm.push(predict(&e, bps, &mut c, quant, simple));
        }
        if ch == 2 && weight != 0 {
            for i in 0..n {
                let (mut a, mut r) = (pcm[0][i], pcm[1][i]);
                a = a.wrapping_sub(r.wrapping_mul(weight) >> shift);
                r = r.wrapping_add(a);
                pcm[0][i] = r;
                pcm[1][i] = a;
            }
        }
    }
    for i in 0..n {
        out.push(pcm[0][i] as i16 as f32 / 32768.0);
        out.push(pcm[ch - 1][i] as i16 as f32 / 32768.0);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn units(d: &[u8]) -> Vec<&[u8]> {
        let (mut v, mut p) = (vec![], 0);
        while p + 4 <= d.len() {
            let n = u32::from_be_bytes(d[p..p + 4].try_into().unwrap()) as usize;
            v.push(&d[p + 4..p + 4 + n]);
            p += 4 + n;
        }
        v
    }

    #[test]
    fn captured_sine() {
        let mut out = vec![];
        for u in units(include_bytes!("../tests/data/sine-44100-alac.lp")) {
            decode(u, 4096, &mut out).unwrap();
        }
        // 正弦波は 3 点の関係 x[n-1] + x[n+1] = 2cos(w) x[n] を満たす
        let l: Vec<f64> = out.iter().step_by(2).map(|v| *v as f64).skip(4000).take(20000).collect();
        let (mut num, mut den) = (0.0, 0.0);
        for w in l.windows(3) {
            num += (w[0] + w[2]) * w[1];
            den += w[1] * w[1];
        }
        let c = num / den;
        let err = l.windows(3).map(|w| (w[0] + w[2] - c * w[1]).powi(2)).sum::<f64>() / den;
        let hz = (c / 2.0).acos() * 44100.0 / std::f64::consts::TAU;
        println!("{hz} Hz err {err}");
        assert!(den > 1.0 && err < 1e-5);
    }

    #[test]
    fn random_never_panics() {
        let mut r = 5u32;
        let mut out = vec![];
        for i in 0..50_000usize {
            let mut f: Vec<u8> = (0..i % 400)
                .map(|_| {
                    r = r.wrapping_mul(1664525).wrapping_add(1013904223);
                    (r >> 15) as u8
                })
                .collect();
            if let Some(b) = f.first_mut() {
                *b = 0x20;
            }
            if f.len() > 3 {
                f[1] = 0;
                f[2] &= 0x10;
            }
            out.clear();
            let _ = decode(&f, FRAME, &mut out);
        }
    }
}
