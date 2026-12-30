//! 比率を少しずつ変えられる標本化周波数の変換。送信側と再生側の時計のずれを吸収する。

const TAPS: usize = 32;
const PHASES: usize = 256;

pub struct Resampler {
    table: Vec<[f32; TAPS]>,
    hist: Vec<f32>,
    pos: f64,
    pub step: f64,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let cut = (to as f64 / from as f64).min(1.0) * 0.94;
        let table = (0..=PHASES)
            .map(|p| {
                let mut t = [0f32; TAPS];
                let frac = p as f64 / PHASES as f64;
                let mut sum = 0.0;
                let v: Vec<f64> = (0..TAPS)
                    .map(|i| {
                        let x = i as f64 - (TAPS / 2 - 1) as f64 - frac;
                        let a = std::f64::consts::PI * x;
                        let s = if x.abs() < 1e-9 { cut } else { (a * cut).sin() / a };
                        let w = x / (TAPS / 2) as f64;
                        let w = if w.abs() >= 1.0 { 0.0 } else { 0.42 + 0.5 * (std::f64::consts::PI * w).cos() + 0.08 * (2.0 * std::f64::consts::PI * w).cos() };
                        sum += s * w;
                        s * w
                    })
                    .collect();
                t.iter_mut().zip(v).for_each(|(t, v)| *t = (v / sum) as f32);
                t
            })
            .collect();
        Resampler { table, hist: vec![0.0; TAPS * 2], pos: 0.0, step: from as f64 / to as f64 }
    }

    /// 左右交互の入力を変換して `out` に足す。`trim` は速さの微調整(1.0 が基準)。
    pub fn process(&mut self, input: &[f32], trim: f64, out: &mut Vec<f32>) {
        self.hist.extend_from_slice(input);
        let frames = self.hist.len() / 2;
        let step = self.step * trim;
        while self.pos as usize + TAPS < frames {
            let i = self.pos as usize;
            let f = (self.pos - i as f64) * PHASES as f64;
            let p = f as usize;
            let m = (f - p as f64) as f32;
            let (a, b) = (&self.table[p], &self.table[p + 1]);
            let src = &self.hist[i * 2..(i + TAPS) * 2];
            let (mut l, mut r) = (0.0, 0.0);
            for k in 0..TAPS {
                let c = a[k] + (b[k] - a[k]) * m;
                l += src[k * 2] * c;
                r += src[k * 2 + 1] * c;
            }
            out.push(l);
            out.push(r);
            self.pos += step;
        }
        let used = (self.pos as usize).min(frames);
        self.hist.drain(..used * 2);
        self.pos -= used as f64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sine_survives() {
        let mut r = Resampler::new(44100, 48000);
        let w = std::f64::consts::TAU * 1000.0;
        let src: Vec<f32> = (0..44100).flat_map(|i| [(w * i as f64 / 44100.0).sin() as f32; 2]).collect();
        let mut out = vec![];
        src.chunks(960).for_each(|c| r.process(c, 1.0, &mut out));
        assert!((out.len() as i64 / 2 - 48000).abs() < 40);
        let l: Vec<f64> = out.iter().step_by(2).skip(200).map(|v| *v as f64).collect();
        let c = 2.0 * (w / 48000.0).cos();
        let e = l.windows(3).map(|x| (x[0] + x[2] - c * x[1]).powi(2)).sum::<f64>() / l.len() as f64;
        assert!(e.sqrt() < 2e-4, "{}", e.sqrt());
        assert!(l.iter().cloned().fold(0.0, f64::max) > 0.99);
    }
}
