//! 映像ストリームの枠組み。128 バイトの見出しと本文から、復号器に渡す形を作る。

use crate::bitstream::{h264_in_order, h264_sps, h265_sps, is_key, Codec, SeqInfo};

pub const HEADER: usize = 128;
/// 4K のキーフレームでも数 MiB に収まる。
pub const MAX_PAYLOAD: usize = 32 * 1024 * 1024;
const MAX_PARAM: usize = 4096;

#[derive(Clone, Debug, PartialEq)]
pub struct VideoConfig {
    pub codec: Codec,
    /// VPS / SPS / PPS。開始符号は含まない。
    pub params: Vec<Vec<u8>>,
    /// MP4 の avcC / hvcC に入れる中身。
    pub record: Vec<u8>,
    pub info: SeqInfo,
    /// 見出しに書かれた送信側の画面の大きさ。
    pub source: (f32, f32),
    /// 見出しの 6 バイト目。端末の向きが入ることがある。
    pub orientation: u8,
}

impl VideoConfig {
    /// 開始符号を付けて並べたもの。
    pub fn annexb(&self) -> Vec<u8> {
        self.params.iter().flat_map(|p| [&[0, 0, 0, 1], &p[..]].concat()).collect()
    }
    /// 復号器に渡す形。H.264 は、届いた順に出してよいことを書き足す。録画には元の見出しを使う。
    pub fn for_decoder(&self) -> Vec<u8> {
        let fix = |p: &Vec<u8>| (self.codec == Codec::H264).then(|| h264_in_order(p)?.1).flatten().unwrap_or_else(|| p.clone());
        self.params.iter().flat_map(|p| [&[0, 0, 0, 1], &fix(p)[..]].concat()).collect()
    }
    /// 記録に残す、H.264 の順番の情報。
    pub fn order(&self) -> String {
        let o = (self.codec == Codec::H264).then(|| self.params.iter().find_map(|p| h264_in_order(p))).flatten();
        o.map_or(String::new(), |(o, n)| {
            let l = o.limit.map_or("none".into(), |(a, b)| format!("{a}/{b}"));
            format!(" profile={} level={} poc={} refs={} reorder={l}{}", o.profile, o.level, o.poc, o.refs, if n.is_some() { " (adjusted)" } else { "" })
        })
    }
}

#[derive(Clone, Debug)]
pub struct VideoPacket {
    /// Annex B 形式。
    pub data: Vec<u8>,
    /// `data` の中の各 NAL の位置と長さ。
    pub nals: Vec<(u32, u32)>,
    pub key: bool,
    /// 送信側の時計(起動からのナノ秒)。
    pub remote_ns: u64,
    /// 本文を受け取り終えた時刻。
    pub recv_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header {
    pub len: usize,
    pub kind: u8,
    pub orientation: u8,
    pub option: u8,
    pub ntp: u64,
    pub source: (f32, f32),
}

pub fn parse_header(h: &[u8; HEADER]) -> Option<Header> {
    let len = u32::from_le_bytes(h[..4].try_into().unwrap()) as usize;
    let f = |i: usize| {
        let v = f32::from_le_bytes(h[i..i + 4].try_into().unwrap());
        if v.is_finite() && (0.0..=16384.0).contains(&v) { v } else { 0.0 }
    };
    (len <= MAX_PAYLOAD).then(|| Header {
        len,
        kind: h[4],
        orientation: h[5],
        option: h[6],
        ntp: u64::from_le_bytes(h[8..16].try_into().unwrap()),
        source: (f(40), f(44)),
    })
}

impl Header {
    /// 画面の消灯などで送信が止まることを示す見出し。
    pub fn pauses(&self) -> bool {
        self.kind == 1 && matches!(self.option, 0x56 | 0x5e)
    }
}

pub fn parse_config(h: &Header, p: &[u8]) -> Option<VideoConfig> {
    if p.get(4..8) == Some(b"hvc1") || p.get(4..8) == Some(b"hev1") {
        let at = p.windows(4).position(|w| w == b"hvcC")?;
        let size = u32::from_be_bytes(p.get(at.checked_sub(4)?..at)?.try_into().unwrap()) as usize;
        let rec = p.get(at + 4..(at + size.checked_sub(4)?).min(p.len()))?;
        config_h265(h, rec)
    } else {
        config_h264(h, p)
    }
}

fn take<'a>(p: &mut &'a [u8]) -> Option<&'a [u8]> {
    let n = u16::from_be_bytes(p.get(..2)?.try_into().unwrap()) as usize;
    let v = p.get(2..2 + n)?;
    *p = &p[2 + n..];
    (n > 0 && n <= MAX_PARAM).then_some(v)
}

fn config_h264(h: &Header, p: &[u8]) -> Option<VideoConfig> {
    if p.len() < 7 || p[0] != 1 {
        return None;
    }
    let mut r = &p[6..];
    let mut params = Vec::new();
    for _ in 0..p[5] & 0x1f {
        params.push(take(&mut r)?.to_vec());
    }
    let n = *r.first()?;
    r = &r[1..];
    for _ in 0..n {
        params.push(take(&mut r)?.to_vec());
    }
    let info = params.iter().find_map(|n| h264_sps(n))?;
    let mut record = vec![1, p[1], p[2], p[3], 0xff];
    let of = |t: u8| params.iter().filter(move |n| n[0] & 0x1f == t);
    record.push(0xe0 | of(7).count() as u8);
    let put = |out: &mut Vec<u8>, n: &Vec<u8>| {
        out.extend_from_slice(&(n.len() as u16).to_be_bytes());
        out.extend_from_slice(n);
    };
    of(7).for_each(|n| put(&mut record, n));
    record.push(of(8).count() as u8);
    of(8).for_each(|n| put(&mut record, n));
    if matches!(p[1], 100 | 110 | 122 | 144) {
        record.extend_from_slice(&[0xfd, 0xf8, 0xf8, 0]);
    }
    Some(VideoConfig { codec: Codec::H264, params, record, info, source: h.source, orientation: h.orientation })
}

fn config_h265(h: &Header, rec: &[u8]) -> Option<VideoConfig> {
    if rec.len() < 23 {
        return None;
    }
    let mut r = &rec[23..];
    let mut params = Vec::new();
    for _ in 0..rec[22] {
        let count = u16::from_be_bytes(r.get(1..3)?.try_into().unwrap());
        r = &r[3..];
        if count > 16 {
            return None;
        }
        for _ in 0..count {
            params.push(take(&mut r)?.to_vec());
        }
    }
    let info = params.iter().find_map(|n| h265_sps(n))?;
    let mut record = rec[..rec.len() - r.len()].to_vec();
    record[21] |= 3; // 長さの欄は 4 バイト
    Some(VideoConfig { codec: Codec::H265, params, record, info, source: h.source, orientation: h.orientation })
}

/// エンコーダーが出した H.264 のパラメーターセットから設定を作る。
pub fn h264_from_params(sps: &[u8], pps: &[u8]) -> Option<VideoConfig> {
    let mut p = vec![1, *sps.get(1)?, *sps.get(2)?, *sps.get(3)?, 0xff, 0xe1];
    for (i, n) in [sps, pps].into_iter().enumerate() {
        if i == 1 {
            p.push(1);
        }
        p.extend_from_slice(&(n.len() as u16).to_be_bytes());
        p.extend_from_slice(n);
    }
    let h = Header { len: p.len(), kind: 1, orientation: 0, option: 0, ntp: 0, source: (0.0, 0.0) };
    config_h264(&h, &p)
}

impl VideoPacket {
    /// MP4 に入れる形(長さ + NAL)。
    pub fn sample(&self) -> Vec<u8> {
        let mut d = self.data.clone();
        for (at, len) in &self.nals {
            let at = *at as usize;
            d[at - 4..at].copy_from_slice(&len.to_be_bytes());
        }
        d
    }
}

/// 復号済みの本文(長さ + NAL の並び)を検査し、その場で Annex B に直す。
/// 長さが合わない、禁止ビットが立っているなど、壊れていれば `None`。
pub fn to_annexb(codec: Codec, mut data: Vec<u8>, remote_ns: u64, recv_ns: u64) -> Option<VideoPacket> {
    let mut nals = Vec::new();
    let mut key = false;
    let mut at = 0usize;
    while at < data.len() {
        let len = u32::from_be_bytes(data.get(at..at + 4)?.try_into().unwrap()) as usize;
        let body = data.get(at + 4..(at + 4).checked_add(len)?)?;
        if len == 0 || body[0] & 0x80 != 0 || nals.len() >= 1024 {
            return None;
        }
        key |= is_key(codec, body);
        nals.push((at as u32 + 4, len as u32));
        data[at..at + 4].copy_from_slice(&[0, 0, 0, 1]);
        at += 4 + len;
    }
    (!nals.is_empty()).then_some(VideoPacket { data, nals, key, remote_ns, recv_ns })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_codec_packet() {
        // 実機から記録された設定パケット(java-airplay の試験データ)
        let d = include_bytes!("../tests/data/capture_codec_packet.bin");
        let h = parse_header(d[..128].try_into().unwrap()).unwrap();
        assert_eq!((h.len, h.kind, h.source), (36, 1, (334.0, 720.0)));
        let c = parse_config(&h, &d[128..]).unwrap();
        assert_eq!((c.codec, c.info.width, c.info.height, c.params.len()), (Codec::H264, 334, 720, 2));
    }

    #[test]
    fn broken_nal_lengths() {
        let ok = [0, 0, 0, 2, 0x65, 1, 0, 0, 0, 1, 0x41].to_vec();
        let p = to_annexb(Codec::H264, ok.clone(), 0, 0).unwrap();
        assert!(p.key && p.nals == [(4, 2), (10, 1)] && p.data[..4] == [0, 0, 0, 1]);
        for i in 0..ok.len() {
            assert!(to_annexb(Codec::H264, ok[..i].to_vec(), 0, 0).is_none() || i == 6);
            for v in [0u8, 0x7f, 0xff] {
                let mut b = ok.clone();
                b[i] = v;
                let _ = to_annexb(Codec::H264, b, 0, 0);
            }
        }
    }

    #[test]
    fn broken_config_never_panics() {
        let d = include_bytes!("../tests/data/capture_codec_packet.bin");
        let h = parse_header(d[..128].try_into().unwrap()).unwrap();
        let mut seed = 7u32;
        for i in 0..200_000usize {
            let mut b = d[128..].to_vec();
            b.truncate(1 + i % b.len());
            for _ in 0..2 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let k = (seed >> 9) as usize % b.len();
                b[k] = seed as u8;
            }
            if i % 3 == 0 && b.len() > 30 {
                b[4..8].copy_from_slice(b"hvc1");
                b[12..16].copy_from_slice(b"hvcC");
            }
            let _ = parse_config(&h, &b);
            let _ = crate::bitstream::h265_sps(&b);
        }
    }
}
