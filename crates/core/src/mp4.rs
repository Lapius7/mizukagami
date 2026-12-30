//! MP4 の書き出し。録画中は断片(moof)を足していき、途中で落ちても再生できる。
//! 正しく終えたときは全体の目次(moov)を付け、普通の MP4 として読めるようにする。

use crate::bitstream::{Codec, SeqInfo};
use crate::mirror::VideoConfig;
use std::io::{self, Seek, SeekFrom, Write};

pub const VIDEO_SCALE: u32 = 90_000;
const MOVIE_SCALE: u32 = 1000;

#[derive(Clone)]
pub enum Media {
    Video { codec: Codec, record: Vec<u8>, info: SeqInfo },
    /// AAC-LC など。`asc` は AudioSpecificConfig。
    Audio { asc: Vec<u8>, rate: u32, channels: u16, bitrate: u32 },
}

impl From<&VideoConfig> for Media {
    fn from(c: &VideoConfig) -> Self {
        Media::Video { codec: c.codec, record: c.record.clone(), info: c.info.clone() }
    }
}

struct Sample {
    offset: u64,
    size: u32,
    dts: u64,
    key: bool,
}

struct Track {
    media: Media,
    done: Vec<Sample>,
    /// 今の断片に入る標本。
    part: Vec<(u64, bool, Vec<u8>)>,
}

impl Track {
    fn scale(&self) -> u32 {
        match &self.media {
            Media::Video { .. } => VIDEO_SCALE,
            Media::Audio { rate, .. } => *rate,
        }
    }
    fn default_duration(&self) -> u64 {
        match &self.media {
            Media::Video { .. } => VIDEO_SCALE as u64 / 60,
            Media::Audio { .. } => 1024,
        }
    }
}

pub struct Writer<W: Write + Seek> {
    w: W,
    pos: u64,
    head: u64,
    seq: u32,
    tracks: Vec<Track>,
    /// この時刻(ミリ秒)より前は、復号には使うが再生しない。
    pub skip_ms: u32,
}

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [&(body.len() as u32 + 8).to_be_bytes(), &kind[..], body].concat()
}
fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    bx(kind, &[&((version as u32) << 24 | flags).to_be_bytes(), body].concat())
}
fn be32(v: impl IntoIterator<Item = u32>) -> Vec<u8> {
    v.into_iter().flat_map(u32::to_be_bytes).collect()
}

const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

impl<W: Write + Seek> Writer<W> {
    pub fn new(mut w: W, media: Vec<Media>) -> io::Result<Self> {
        let ftyp = bx(b"ftyp", b"isom\0\0\x02\0isomiso6iso2mp41");
        w.write_all(&ftyp)?;
        let head = ftyp.len() as u64;
        // 終了時に、ここから moov の手前までを 1 つの mdat に書き換える
        w.write_all(&bx(b"free", &[0; 8]))?;
        let tracks = media.into_iter().map(|media| Track { media, done: vec![], part: vec![] }).collect();
        let mut s = Writer { w, pos: head + 16, head, seq: 0, tracks, skip_ms: 0 };
        let moov = s.moov(false);
        s.put(&moov)?;
        Ok(s)
    }

    fn put(&mut self, b: &[u8]) -> io::Result<()> {
        self.w.write_all(b)?;
        self.pos += b.len() as u64;
        Ok(())
    }

    /// `dts` は各トラックの単位(映像は 1/90000 秒、音声は標本数)。増えていなければ 1 だけ進める。
    pub fn push(&mut self, track: usize, dts: u64, key: bool, data: Vec<u8>) -> io::Result<()> {
        let t = &mut self.tracks[track];
        let last = t.part.last().map(|p| p.0).or(t.done.last().map(|s| s.dts));
        let dts = last.map_or(dts, |l| dts.max(l + 1));
        t.part.push((dts, key, data));
        let first = t.part[0].0;
        if dts - first >= t.scale() as u64 || t.part.iter().map(|p| p.2.len()).sum::<usize>() > 4 << 20 {
            self.flush(false)?;
        }
        Ok(())
    }

    /// 最後の標本は長さが決まらないので、終わるまで次の断片へ残す。
    fn flush(&mut self, last: bool) -> io::Result<()> {
        let mut trafs = Vec::new();
        let mut parts = Vec::new();
        for (i, t) in self.tracks.iter_mut().enumerate() {
            let n = if last { t.part.len() } else { t.part.len().saturating_sub(1) };
            if n == 0 {
                continue;
            }
            let next = t.part.get(n).map(|p| p.0);
            let part: Vec<_> = t.part.drain(..n).collect();
            let mut rows = Vec::new();
            for (k, p) in part.iter().enumerate() {
                let end = part.get(k + 1).map(|p| p.0).or(next).unwrap_or(p.0 + t.default_duration());
                rows.extend([(end - p.0) as u32, p.2.len() as u32, if p.1 { 0x0200_0000 } else { 0x0101_0000 }]);
            }
            trafs.push((i, part[0].0, part.len() as u32, rows));
            parts.push((i, part));
        }
        if parts.is_empty() {
            return Ok(());
        }
        self.seq += 1;
        let build = |offs: &[u32]| {
            let mut m = full(b"mfhd", 0, 0, &self.seq.to_be_bytes());
            for (k, (i, dts, n, rows)) in trafs.iter().enumerate() {
                let tfhd = full(b"tfhd", 0, 0x20000, &(*i as u32 + 1).to_be_bytes());
                let tfdt = full(b"tfdt", 1, 0, &dts.to_be_bytes());
                let trun = full(b"trun", 0, 0x701, &[be32([*n, offs[k]]), be32(rows.iter().copied())].concat());
                m.extend(bx(b"traf", &[tfhd, tfdt, trun].concat()));
            }
            bx(b"moof", &m)
        };
        let base = build(&vec![0; trafs.len()]).len() as u32 + 8;
        let mut offs = Vec::new();
        let mut total = 0u32;
        for (_, p) in &parts {
            offs.push(base + total);
            total += p.iter().map(|s| s.2.len() as u32).sum::<u32>();
        }
        let moof = build(&offs);
        self.put(&moof)?;
        self.put(&(total + 8).to_be_bytes())?;
        self.put(b"mdat")?;
        for (i, part) in parts {
            for (dts, key, data) in part {
                self.tracks[i].done.push(Sample { offset: self.pos, size: data.len() as u32, dts, key });
                self.put(&data)?;
            }
        }
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<W> {
        self.flush(true)?;
        let end = self.pos;
        let moov = self.moov(true);
        self.put(&moov)?;
        self.w.seek(SeekFrom::Start(self.head))?;
        self.w.write_all(&[&1u32.to_be_bytes()[..], b"mdat", &(end - self.head).to_be_bytes()].concat())?;
        self.w.seek(SeekFrom::End(0))?;
        self.w.flush()?;
        Ok(self.w)
    }

    fn moov(&self, complete: bool) -> Vec<u8> {
        let start = |t: &Track| t.done.first().map_or(0, |s| s.dts);
        let end = |t: &Track| t.done.last().map_or(0, |s| s.dts + t.default_duration());
        let to_ms = |v: u64, scale: u32| (v as u128 * MOVIE_SCALE as u128 / scale as u128) as u32;
        let total = self.tracks.iter().map(|t| to_ms(end(t), t.scale())).max().unwrap_or(0).saturating_sub(self.skip_ms);
        let mut b = full(
            b"mvhd",
            0,
            0,
            &[be32([0, 0, MOVIE_SCALE, total, 0x10000, 0x0100_0000, 0, 0]), be32(MATRIX), vec![0; 24], be32([self.tracks.len() as u32 + 1])].concat(),
        );
        for (i, t) in self.tracks.iter().enumerate() {
            let id = i as u32 + 1;
            let (s, e) = (start(t), end(t));
            let (w, h, vol, handler, mhd): (_, _, _, &[u8], _) = match &t.media {
                Media::Video { info, .. } => (info.width, info.height, 0, b"vide", full(b"vmhd", 0, 1, &[0; 8])),
                Media::Audio { .. } => (0, 0, 0x0100_0000, b"soun", full(b"smhd", 0, 0, &[0; 4])),
            };
            let tkhd = full(
                b"tkhd",
                0,
                3,
                &[be32([0, 0, id, 0, to_ms(e, t.scale()).saturating_sub(self.skip_ms), 0, 0, 0, vol]), be32(MATRIX), be32([w << 16, h << 16])].concat(),
            );
            let mut trak = tkhd;
            let skip = self.skip_ms as u64 * t.scale() as u64 / MOVIE_SCALE as u64;
            if complete && (s > 0 || skip > 0) && !t.done.is_empty() {
                let (wait, from) = (to_ms(s.saturating_sub(skip), t.scale()), skip.saturating_sub(s));
                let play = to_ms(e.saturating_sub(s.max(skip)), t.scale());
                let mut rows = vec![];
                if wait > 0 {
                    rows.extend([wait, u32::MAX, 0x10000]);
                }
                rows.extend([play, from as u32, 0x10000]);
                trak.extend(bx(b"edts", &full(b"elst", 0, 0, &[be32([rows.len() as u32 / 3]), be32(rows)].concat())));
            }
            let mdhd = full(b"mdhd", 1, 0, &[&[0u8; 16][..], &t.scale().to_be_bytes(), &(e - s).to_be_bytes(), &[0x55, 0xc4, 0, 0]].concat());
            let hdlr = full(b"hdlr", 0, 0, &[&[0u8; 4], handler, &[0u8; 13]].concat());
            let dinf = bx(b"dinf", &full(b"dref", 0, 0, &[&be32([1])[..], &full(b"url ", 0, 1, &[])].concat()));
            let minf = bx(b"minf", &[mhd, dinf, self.stbl(t, complete)].concat());
            trak.extend(bx(b"mdia", &[mdhd, hdlr, minf].concat()));
            b.extend(bx(b"trak", &trak));
        }
        if !complete {
            let trex: Vec<u8> =
                (1..=self.tracks.len() as u32).flat_map(|i| full(b"trex", 0, 0, &be32([i, 1, 0, 0, 0]))).collect();
            b.extend(bx(b"mvex", &trex));
        }
        bx(b"moov", &b)
    }

    fn stbl(&self, t: &Track, complete: bool) -> Vec<u8> {
        let mut b = full(b"stsd", 0, 0, &[be32([1]), entry(&t.media)].concat());
        let none: Vec<Sample> = vec![];
        let s = if complete { &t.done } else { &none };
        let runs = |v: &mut dyn Iterator<Item = u32>| {
            let mut r: Vec<(u32, u32)> = vec![];
            for d in v {
                match r.last_mut() {
                    Some(l) if l.1 == d => l.0 += 1,
                    _ => r.push((1, d)),
                }
            }
            r
        };
        let dur = runs(&mut (0..s.len()).map(|i| s.get(i + 1).map_or(t.default_duration(), |n| n.dts - s[i].dts) as u32));
        b.extend(full(b"stts", 0, 0, &[be32([dur.len() as u32]), be32(dur.iter().flat_map(|r| [r.0, r.1]))].concat()));
        // 続きに並ぶ標本を 1 つの塊にまとめる
        let mut chunks: Vec<(u64, u32)> = vec![];
        let mut next = 0;
        for x in s {
            match chunks.last_mut() {
                Some(c) if x.offset == next => c.1 += 1,
                _ => chunks.push((x.offset, 1)),
            }
            next = x.offset + x.size as u64;
        }
        let mut stsc: Vec<[u32; 3]> = vec![];
        for (i, c) in chunks.iter().enumerate() {
            if stsc.last().is_none_or(|l| l[1] != c.1) {
                stsc.push([i as u32 + 1, c.1, 1]);
            }
        }
        b.extend(full(b"stsc", 0, 0, &[be32([stsc.len() as u32]), be32(stsc.into_iter().flatten())].concat()));
        b.extend(full(b"stsz", 0, 0, &[be32([0, s.len() as u32]), be32(s.iter().map(|x| x.size))].concat()));
        let co: Vec<u8> = chunks.iter().flat_map(|c| c.0.to_be_bytes()).collect();
        b.extend(full(b"co64", 0, 0, &[be32([chunks.len() as u32]), co].concat()));
        if matches!(t.media, Media::Video { .. }) && complete {
            let k: Vec<u32> = s.iter().enumerate().filter(|x| x.1.key).map(|x| x.0 as u32 + 1).collect();
            b.extend(full(b"stss", 0, 0, &[be32([k.len() as u32]), be32(k)].concat()));
        }
        bx(b"stbl", &b)
    }
}

fn entry(m: &Media) -> Vec<u8> {
    match m {
        Media::Video { codec, record, info } => {
            let mut b = vec![0u8; 6];
            b.extend([0, 1]);
            b.extend([0; 16]);
            b.extend((info.width as u16).to_be_bytes());
            b.extend((info.height as u16).to_be_bytes());
            b.extend(be32([0x48_0000, 0x48_0000, 0]));
            b.extend([0, 1]);
            b.extend([0; 32]);
            b.extend([0, 0x18, 0xff, 0xff]);
            let (name, conf) = match codec {
                Codec::H264 => (b"avc1", b"avcC"),
                Codec::H265 => (b"hvc1", b"hvcC"),
            };
            b.extend(bx(conf, record));
            let c = |v: u8| [0, if v == 0 { 2 } else { v }];
            let range = if info.full_range { 0x80 } else { 0 };
            b.extend(bx(b"colr", &[b"nclx", &c(info.primaries)[..], &c(info.transfer), &c(info.matrix), &[range]].concat()));
            bx(name, &b)
        }
        Media::Audio { asc, rate, channels, bitrate } => {
            let mut b = vec![0u8; 6];
            b.extend([0, 1]);
            b.extend([0; 8]);
            b.extend(channels.to_be_bytes());
            b.extend([0, 16, 0, 0, 0, 0]);
            b.extend((rate << 16).to_be_bytes());
            let d = |tag: u8, body: &[u8]| [&[tag, body.len() as u8], body].concat();
            let conf = [&[0x40, 0x15, 0, 0, 0][..], &bitrate.to_be_bytes(), &bitrate.to_be_bytes(), &d(5, asc)].concat();
            let es = d(3, &[&[0, 0, 0][..], &d(4, &conf), &d(6, &[2])].concat());
            b.extend(full(b"esds", 0, 0, &es));
            bx(b"mp4a", &b)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitstream::split_annexb;
    use crate::mirror::h264_from_params;
    use std::io::Cursor;

    fn sample(d: &[u8]) -> Vec<Vec<u8>> {
        let mut v: Vec<Vec<u8>> = vec![];
        for n in split_annexb(d).into_iter().filter(|n| matches!(n[0] & 0x1f, 1 | 5)) {
            // 先頭のマクロブロックが 0 なら、新しいフレーム
            if n[1] & 0x80 != 0 {
                v.push(vec![]);
            }
            v.last_mut().unwrap().extend([&(n.len() as u32).to_be_bytes()[..], n].concat());
        }
        v
    }

    fn build(skip: u32, finish: bool) -> Vec<u8> {
        let d = include_bytes!("../../sender/tests/t180.h264");
        let n = split_annexb(d);
        let (sps, pps) = (n.iter().find(|n| n[0] & 31 == 7).unwrap(), n.iter().find(|n| n[0] & 31 == 8).unwrap());
        let c = h264_from_params(sps, pps).unwrap();
        let mut w = Writer::new(Cursor::new(vec![]), vec![Media::from(&c)]).unwrap();
        w.skip_ms = skip;
        for (i, s) in (0..3).flat_map(|_| sample(d)).enumerate() {
            w.push(0, i as u64 * 1500, s[4] & 31 == 5, s).unwrap();
        }
        if finish { w.finish().unwrap().into_inner() } else { w.w.into_inner() }
    }

    #[test]
    fn files_are_structured() {
        let find = |d: &[u8], k: &[u8]| d.windows(4).filter(|w| *w == k).count();
        let a = build(0, true);
        assert_eq!((find(&a, b"stss"), find(&a, b"moof") > 0), (1, true));
        // 終わる前の状態でも、断片として読める
        let b = build(0, false);
        assert_eq!((find(&b, b"free"), find(&b, b"mvex")), (1, 1));
        if let Ok(o) = std::env::var("MP4_OUT") {
            std::fs::write(format!("{o}/full.mp4"), a).unwrap();
            std::fs::write(format!("{o}/cut.mp4"), b).unwrap();
            std::fs::write(format!("{o}/skip.mp4"), build(1500, true)).unwrap();
        }
    }
}
