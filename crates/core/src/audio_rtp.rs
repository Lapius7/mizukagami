//! 音声 RTP の並べ替え。遅れて届くパケットを短く待ち、来なければ欠けとして先へ進む。

use std::collections::BTreeMap;

/// 中身のない開始時のパケットに入る印。
const NO_DATA: [u8; 4] = [0x00, 0x68, 0x34, 0x00];
/// 欠けを待つ上限。1 パケットは約 11ms。
const MAX_WAIT: usize = 6;
/// これより離れた番号は、欠けではなく別の位置からの再開とみなす。
const MAX_JUMP: i64 = 256;
pub const MAX_PACKET: usize = 4096;

#[derive(Debug, PartialEq)]
pub enum Out {
    Frame { rtp: u32, data: Vec<u8> },
    Lost,
}

#[derive(Default)]
pub struct Reorder {
    next: Option<i64>,
    held: BTreeMap<i64, (u32, Vec<u8>)>,
    asked: Option<i64>,
    pub lost: u64,
    /// 短すぎる、または長すぎるもの。
    pub short: u64,
    /// すでに受け取った番号。端末は同じものを 3 回ずつ送るので、普段から多い。
    pub again: u64,
    /// 中身がない印だけのもの。
    pub empty: u64,
    /// 番号が大きく飛んで、数え直した回数。
    pub jumps: u64,
}

impl Reorder {
    /// 16 ビットの番号を、いまの位置に近い通し番号へ伸ばす。
    fn extend(&self, seq: u16) -> i64 {
        match self.next {
            None => seq as i64 + 0x1_0000,
            Some(n) => n + (seq.wrapping_sub(n as u16) as i16) as i64,
        }
    }

    /// 12 バイトの RTP 見出しを含むパケットを受け取り、再生してよいものを順に返す。
    pub fn push(&mut self, pkt: &[u8], out: &mut Vec<Out>) {
        if pkt.len() < 12 || pkt.len() > MAX_PACKET {
            self.short += 1;
            return;
        }
        let seq = self.extend(u16::from_be_bytes([pkt[2], pkt[3]]));
        let rtp = u32::from_be_bytes(pkt[4..8].try_into().unwrap());
        let next = *self.next.get_or_insert(seq);
        if seq - next > MAX_JUMP || next - seq > MAX_JUMP {
            self.reset();
            self.jumps += 1;
            self.next = Some(seq);
        } else if seq < next || self.held.contains_key(&seq) {
            self.again += 1;
            return;
        }
        let body = &pkt[12..];
        let body = if body == NO_DATA { &[][..] } else { body };
        self.empty += body.is_empty() as u64;
        self.held.entry(seq).or_insert_with(|| (rtp, body.to_vec()));
        self.drain(out);
    }

    fn drain(&mut self, out: &mut Vec<Out>) {
        let Some(mut next) = self.next else { return };
        loop {
            if let Some((rtp, data)) = self.held.remove(&next) {
                if !data.is_empty() {
                    out.push(Out::Frame { rtp, data });
                }
            } else if self.held.len() >= MAX_WAIT {
                self.lost += 1;
                out.push(Out::Lost);
            } else {
                break;
            }
            next += 1;
        }
        self.next = Some(next);
    }

    /// 再送を頼むべき範囲(先頭の番号と個数)。同じ欠けは一度だけ返す。
    pub fn missing(&mut self) -> Option<(u16, u16)> {
        let next = self.next?;
        let first = *self.held.keys().next()?;
        if first <= next || self.asked == Some(next) {
            return None;
        }
        self.asked = Some(next);
        Some((next as u16, (first - next) as u16))
    }

    pub fn reset(&mut self) {
        self.next = None;
        self.held.clear();
        self.asked = None;
    }
}

pub fn resend_request(own_seq: u16, first: u16, count: u16) -> [u8; 8] {
    let (a, b, c) = (own_seq.to_be_bytes(), first.to_be_bytes(), count.to_be_bytes());
    [0x80, 0xd5, a[0], a[1], b[0], b[1], c[0], c[1]]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pkt(seq: u16) -> Vec<u8> {
        let mut p = vec![0x80, 0x60];
        p.extend_from_slice(&seq.to_be_bytes());
        p.extend_from_slice(&(seq as u32 * 480).to_be_bytes());
        p.extend_from_slice(&[0; 4]);
        p.push(seq as u8);
        p
    }
    fn seqs(o: &[Out]) -> Vec<i32> {
        o.iter().map(|o| if let Out::Frame { data, .. } = o { data[0] as i32 } else { -1 }).collect()
    }

    #[test]
    fn duplicates_reorder_and_wrap() {
        let mut r = Reorder::default();
        let mut o = vec![];
        for s in [65534u16, 65534, 0, 65535, 0, 1] {
            r.push(&pkt(s), &mut o);
        }
        assert_eq!(seqs(&o), [254, 255, 0, 1]);
    }

    #[test]
    fn loss_is_skipped_and_asked_once() {
        let mut r = Reorder::default();
        let mut o = vec![];
        r.push(&pkt(10), &mut o);
        r.push(&pkt(13), &mut o);
        assert_eq!(r.missing(), Some((11, 2)));
        assert_eq!(r.missing(), None);
        for s in 14..19 {
            r.push(&pkt(s), &mut o);
        }
        assert_eq!(seqs(&o), [10, -1, -1, 13, 14, 15, 16, 17, 18]);
        r.push(&pkt(11), &mut o);
        assert_eq!(o.len(), 9);
    }

    #[test]
    fn far_jump_restarts() {
        let mut r = Reorder::default();
        let mut o = vec![];
        r.push(&pkt(10), &mut o);
        r.push(&pkt(5000), &mut o);
        r.push(&pkt(5001), &mut o);
        assert_eq!(o.len(), 3);
        r.push(&[0; 5], &mut o);
        r.push(&[], &mut o);
        assert_eq!(o.len(), 3);
    }
}
