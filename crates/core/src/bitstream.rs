//! H.264 / H.265 の見出し(SPS)から、大きさと色の情報を読む。

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Codec {
    H264,
    H265,
}

impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::H265 => "H.265",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeqInfo {
    /// 切り出し後の大きさ。
    pub width: u32,
    pub height: u32,
    pub full_range: bool,
    /// H.273 の番号。書かれていなければ 2(不明)。
    pub matrix: u8,
    pub primaries: u8,
    pub transfer: u8,
    pub bit_depth: u8,
}

struct Bits<'a> {
    d: &'a [u8],
    p: usize,
}

impl Bits<'_> {
    fn u(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            let b = *self.d.get(self.p >> 3)?;
            v = v << 1 | (b >> (7 - (self.p & 7)) & 1) as u32;
            self.p += 1;
        }
        Some(v)
    }
    fn skip(&mut self, n: usize) -> Option<()> {
        self.p = self.p.checked_add(n)?;
        (self.p <= self.d.len() * 8).then_some(())
    }
    fn ue(&mut self) -> Option<u32> {
        let mut z = 0;
        while self.u(1)? == 0 {
            z += 1;
            if z > 31 {
                return None;
            }
        }
        Some(((1u64 << z) - 1) as u32 + if z > 0 { self.u(z)? } else { 0 })
    }
    fn se(&mut self) -> Option<i32> {
        let v = self.ue()? as i64;
        Some(if v & 1 == 1 { (v + 1) / 2 } else { -(v / 2) } as i32)
    }
}

/// 埋め込みの 0x03 を取り除く。
fn unescape(n: &[u8]) -> Vec<u8> {
    let mut o = Vec::with_capacity(n.len());
    let mut z = 0;
    for &b in n {
        if z >= 2 && b == 3 {
            z = 0;
            continue;
        }
        z = if b == 0 { z + 1 } else { 0 };
        o.push(b);
    }
    o
}

#[derive(Clone, Copy)]
struct Color {
    full: bool,
    pri: u8,
    trc: u8,
    mat: u8,
}

/// VUI のうち色の部分まで。
fn vui_color(b: &mut Bits) -> Option<Color> {
    let mut c = Color { full: false, pri: 2, trc: 2, mat: 2 };
    if b.u(1)? == 1 && b.u(8)? == 255 {
        b.skip(32)?;
    }
    if b.u(1)? == 1 {
        b.skip(1)?;
    }
    if b.u(1)? == 1 {
        b.skip(3)?;
        c.full = b.u(1)? == 1;
        if b.u(1)? == 1 {
            c.pri = b.u(8)? as u8;
            c.trc = b.u(8)? as u8;
            c.mat = b.u(8)? as u8;
        }
    }
    Some(c)
}

fn finish(w: u64, h: u64, crop: [u64; 4], depth: u32, c: Color) -> Option<SeqInfo> {
    let w = w.checked_sub(crop[0] + crop[1])?;
    let h = h.checked_sub(crop[2] + crop[3])?;
    if !(16..=8192).contains(&w) || !(16..=8192).contains(&h) {
        return None;
    }
    Some(SeqInfo {
        width: w as u32,
        height: h as u32,
        full_range: c.full,
        matrix: c.mat,
        primaries: c.pri,
        transfer: c.trc,
        bit_depth: depth as u8,
    })
}

/// H.264 の見出しのうち、絵を出す順番と、溜める数に関わる部分。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Order {
    pub profile: u8,
    pub level: u8,
    pub poc: u8,
    pub refs: u32,
    /// 書かれていれば、並べ替える数と溜める数。
    pub limit: Option<(u32, u32)>,
}

pub fn h264_sps(nal: &[u8]) -> Option<SeqInfo> {
    let d = unescape(nal.get(1..)?);
    h264_head(nal, &mut Bits { d: &d, p: 0 }).map(|h| h.0)
}

/// 色の情報まで読む。戻り値の最後は、VUI の有無を示すビットの位置。
fn h264_head(nal: &[u8], b: &mut Bits) -> Option<(SeqInfo, Order, usize, bool)> {
    if nal.first()? & 0x1f != 7 {
        return None;
    }
    let profile = b.u(8)?;
    b.skip(8)?;
    let mut order = Order { profile: profile as u8, level: b.u(8)? as u8, ..Default::default() };
    b.ue()?;
    let (mut chroma, mut depth) = (1, 8);
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        chroma = b.ue()?;
        if chroma == 3 {
            b.skip(1)?;
        }
        depth = 8 + b.ue()?.min(8);
        b.ue()?;
        b.skip(1)?;
        if b.u(1)? == 1 {
            for i in 0..if chroma == 3 { 12 } else { 8 } {
                if b.u(1)? == 1 {
                    let (mut last, mut next) = (8i32, 8i32);
                    for _ in 0..if i < 6 { 16 } else { 64 } {
                        if next != 0 {
                            next = (last + b.se()?) & 0xff;
                        }
                        last = if next == 0 { last } else { next };
                    }
                }
            }
        }
    }
    b.ue()?;
    let poc = b.ue()?;
    order.poc = poc.min(9) as u8;
    match poc {
        0 => {
            b.ue()?;
        }
        1 => {
            b.skip(1)?;
            b.se()?;
            b.se()?;
            let n = b.ue()?;
            if n > 255 {
                return None;
            }
            for _ in 0..n {
                b.se()?;
            }
        }
        2 => {}
        _ => return None,
    }
    order.refs = b.ue()?;
    b.skip(1)?;
    let w = (b.ue()? as u64 + 1) * 16;
    let hu = b.ue()? as u64 + 1;
    let frame = b.u(1)? as u64;
    let h = hu * 16 * (2 - frame);
    if frame == 0 {
        b.skip(1)?;
    }
    b.skip(1)?;
    let mut crop = [0u64; 4];
    if b.u(1)? == 1 {
        let (sx, sy) = match chroma {
            1 => (2, 2),
            2 => (2, 1),
            _ => (1, 1),
        };
        let sy = sy * (2 - frame);
        crop = [b.ue()? as u64 * sx, b.ue()? as u64 * sx, b.ue()? as u64 * sy, b.ue()? as u64 * sy];
    }
    let at = b.p;
    let vui = b.u(1)? == 1;
    let color = if vui { vui_color(b)? } else { Color { full: false, pri: 2, trc: 2, mat: 2 } };
    Some((finish(w, h, crop, depth, color)?, order, at, vui))
}

/// VUI の残りを、並べ替えの制限の手前まで読み飛ばす。
fn vui_middle(b: &mut Bits) -> Option<()> {
    if b.u(1)? == 1 {
        b.ue()?;
        b.ue()?;
    }
    if b.u(1)? == 1 {
        b.skip(65)?;
    }
    let mut hrd = false;
    for _ in 0..2 {
        if b.u(1)? == 1 {
            hrd = true;
            let n = b.ue()?;
            if n > 31 {
                return None;
            }
            b.skip(8)?;
            for _ in 0..=n {
                b.ue()?;
                b.ue()?;
                b.skip(1)?;
            }
            b.skip(20)?;
        }
    }
    b.skip(1 + hrd as usize)
}

/// 絵を届いた順に出してよいことを書き足した見出しを作る。
/// ミラーリングの映像は、届いた順にそのまま映す。見出しにそう書かれていないと、復号器は並べ替えに備えて
/// 溜められるだけ溜めてから出すので、その枚数だけ遅れる。並べ替えると書かれたものには触らない。
pub fn h264_in_order(nal: &[u8]) -> Option<(Order, Option<Vec<u8>>)> {
    let d = unescape(nal.get(1..)?);
    let mut b = Bits { d: &d, p: 0 };
    let (_, mut order, at, vui) = h264_head(nal, &mut b)?;
    if vui {
        vui_middle(&mut b)?;
        let here = b.p;
        if b.u(1)? == 1 {
            b.skip(1)?;
            for _ in 0..4 {
                b.ue()?;
            }
            order.limit = Some((b.ue()?, b.ue()?));
        }
        b.p = here;
    }
    let want = order.refs.max(1);
    if order.refs > 16 || order.limit.is_some_and(|(sort, hold)| sort > 0 || hold <= want) {
        return Some((order, None));
    }
    let mut o: Vec<bool> = (0..if vui { b.p } else { at }).map(|i| d[i >> 3] >> (7 - (i & 7)) & 1 == 1).collect();
    if !vui {
        // VUI がなければ、ほかの項目は「なし」で足す
        o.push(true);
        o.extend([false; 8]);
    }
    o.extend([true, true]);
    for v in [0, 0, 16, 16, 0, want] {
        let v = v + 1;
        let n = 32 - v.leading_zeros();
        o.extend((1..n).map(|_| false));
        o.extend((0..n).rev().map(|i| v >> i & 1 == 1));
    }
    o.push(true);
    let mut out = vec![nal[0]];
    let mut z = 0;
    for c in o.chunks(8) {
        let v = c.iter().enumerate().fold(0u8, |a, (i, x)| a | (*x as u8) << (7 - i));
        if z >= 2 && v <= 3 {
            out.push(3);
            z = 0;
        }
        out.push(v);
        z = if v == 0 { z + 1 } else { 0 };
    }
    Some((order, Some(out)))
}

pub fn h265_sps(nal: &[u8]) -> Option<SeqInfo> {
    if nal.len() < 4 || (nal[0] >> 1) & 0x3f != 33 {
        return None;
    }
    let d = unescape(&nal[2..]);
    let mut b = Bits { d: &d, p: 0 };
    b.skip(4)?;
    let sub = b.u(3)?;
    b.skip(1)?;
    b.skip(88)?; // profile_tier のうち一般部分
    b.skip(8)?;
    let flags: Vec<(u32, u32)> = (0..sub).map(|_| Some((b.u(1)?, b.u(1)?))).collect::<Option<_>>()?;
    if sub > 0 {
        b.skip(2 * (8 - sub as usize))?;
    }
    for (p, l) in flags {
        b.skip(88 * p as usize + 8 * l as usize)?;
    }
    b.ue()?;
    let chroma = b.ue()?;
    if chroma > 3 {
        return None;
    }
    if chroma == 3 {
        b.skip(1)?;
    }
    let w = b.ue()? as u64;
    let h = b.ue()? as u64;
    let mut crop = [0u64; 4];
    if b.u(1)? == 1 {
        let sx = if chroma == 1 || chroma == 2 { 2 } else { 1 };
        let sy = if chroma == 1 { 2 } else { 1 };
        crop = [b.ue()? as u64 * sx, b.ue()? as u64 * sx, b.ue()? as u64 * sy, b.ue()? as u64 * sy];
    }
    let depth = 8 + b.ue()?.min(8);
    let base = finish(w, h, crop, depth, Color { full: false, pri: 2, trc: 2, mat: 2 })?;
    // ここから先が読めなくても、大きさは使える
    Some(h265_tail(&mut b, sub).map_or(base, |c| SeqInfo {
        full_range: c.full,
        matrix: c.mat,
        primaries: c.pri,
        transfer: c.trc,
        ..base
    }))
}

fn h265_tail(b: &mut Bits, sub: u32) -> Option<Color> {
    b.ue()?;
    let poc_bits = b.ue()?.min(64) + 4;
    if poc_bits > 16 {
        return None;
    }
    let all = b.u(1)?;
    for _ in if all == 1 { 0 } else { sub }..=sub {
        b.ue()?;
        b.ue()?;
        b.ue()?;
    }
    for _ in 0..6 {
        b.ue()?;
    }
    if b.u(1)? == 1 && b.u(1)? == 1 {
        for size in 0..4u32 {
            for _ in (0..6).step_by(if size == 3 { 3 } else { 1 }) {
                if b.u(1)? == 0 {
                    b.ue()?;
                } else {
                    if size > 1 {
                        b.se()?;
                    }
                    for _ in 0..64.min(1 << (4 + (size << 1))) {
                        b.se()?;
                    }
                }
            }
        }
    }
    b.skip(2)?;
    if b.u(1)? == 1 {
        b.skip(8)?;
        b.ue()?;
        b.ue()?;
        b.skip(1)?;
    }
    let sets = b.ue()?;
    if sets > 64 {
        return None;
    }
    let mut prev = 0u32;
    for i in 0..sets {
        if i > 0 && b.u(1)? == 1 {
            b.skip(1)?;
            b.ue()?;
            let mut n = 0;
            for _ in 0..=prev {
                let used = b.u(1)?;
                if used == 1 || b.u(1)? == 1 {
                    n += 1;
                }
            }
            prev = n;
        } else {
            let (neg, pos) = (b.ue()?, b.ue()?);
            if neg > 16 || pos > 16 {
                return None;
            }
            for _ in 0..neg + pos {
                b.ue()?;
                b.skip(1)?;
            }
            prev = neg + pos;
        }
    }
    if b.u(1)? == 1 {
        let n = b.ue()?;
        if n > 32 {
            return None;
        }
        b.skip(n as usize * (poc_bits as usize + 1))?;
    }
    b.skip(2)?;
    if b.u(1)? == 1 {
        vui_color(b)
    } else {
        None
    }
}

/// NAL が単独で復号を始められる画像か。
pub fn is_key(codec: Codec, nal: &[u8]) -> bool {
    match (codec, nal.first()) {
        (Codec::H264, Some(b)) => b & 0x1f == 5,
        (Codec::H265, Some(b)) => (16..=21).contains(&(b >> 1 & 0x3f)),
        _ => false,
    }
}

/// Annex B の列を NAL に分ける(開始符号は含めない)。
pub fn split_annexb(d: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            starts.push(i);
            i += 3;
        } else {
            i += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(k, &s)| {
            let mut e = starts.get(k + 1).copied().unwrap_or(d.len());
            while e > s + 3 && d[e - 1] == 0 {
                e -= 1;
            }
            &d[s + 3..e]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 復号器に渡す見出しは、並べ替えなしと書き足すほかは、元と同じ意味になる。
    #[test]
    fn order_is_written_into_the_header() {
        // 1548x1080、High、並べ替えの制限なし(VUI はある)
        let a = [0x67u8, 0x64, 0, 0x2a, 0xac, 0xe8, 0x06, 0x10, 0x22, 0x7b, 0x97, 0x01, 0x6e, 0x04, 0x04, 0x02, 0x80, 0, 0, 3, 0, 0x80, 0, 0, 0x3c, 0x02];
        // VUI ごとない見出し(640x360、Constrained Baseline)
        let b = [0x67u8, 0x42, 0xc0, 0x1e, 0xd9, 0x00, 0xa0, 0x2f, 0xf9, 0x50];
        for n in [&a[..], &b[..]] {
            let i = h264_sps(n).unwrap();
            let (o, new) = h264_in_order(n).unwrap();
            assert_eq!(o.limit, None);
            let new = new.unwrap();
            assert_eq!(h264_sps(&new), Some(i));
            let (o2, again) = h264_in_order(&new).unwrap();
            assert_eq!((o2.limit, again), (Some((0, o.refs.max(1))), None));
            assert_eq!((o2.profile, o2.level, o2.poc, o2.refs), (o.profile, o.level, o.poc, o.refs));
        }
        // 途中で切れたものや壊れたものでも止まらない
        for k in 0..a.len() {
            let _ = h264_in_order(&a[..k]);
            let mut c = a;
            c[k] ^= 0xff;
            let _ = h264_in_order(&c);
        }
    }
}
