//! 送信側の時計との同期。こちらから問い合わせ、往復時間の短い応答を使って差を求める。

use crate::clock::now_ns;
use crate::net::is_timeout;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 1900 年と 1970 年の差(秒)。音声と時計の値にだけ足されている。
pub const EPOCH_1900: u64 = 2_208_988_800;

#[derive(Default)]
pub struct Clock {
    offset: AtomicI64,
    rtt: AtomicU64,
    synced: AtomicBool,
    /// 最後に答えが返った時刻(こちらの時計)。
    seen: AtomicU64,
}

impl Clock {
    /// 送信側の時刻(起動からのナノ秒)を、こちらの時計に直す。
    pub fn to_local(&self, remote: u64) -> Option<u64> {
        self.synced.load(Ordering::Acquire).then(|| (remote as i64 - self.offset.load(Ordering::Relaxed)) as u64)
    }
    /// 最後に答えが返った時刻。まだなければ 0。画面が動かず映像が来ない間も、つながっているかを見分けられる。
    pub fn seen(&self) -> u64 {
        self.seen.load(Ordering::Relaxed)
    }
    pub fn rtt_ns(&self) -> u64 {
        self.rtt.load(Ordering::Relaxed)
    }
}

/// 32.32 固定小数の時刻をナノ秒にする。
pub fn fixed_to_ns(v: u64) -> u64 {
    (v >> 32) * 1_000_000_000 + (((v & 0xffff_ffff) * 1_000_000_000) >> 32)
}

pub fn ns_to_fixed(ns: u64) -> u64 {
    ((ns / 1_000_000_000) << 32) | (((ns % 1_000_000_000) << 32) / 1_000_000_000)
}

/// 1900 年起点の値から、送信側の起動からのナノ秒へ。
pub fn wall_to_ns(v: u64) -> u64 {
    let s = (v >> 32).wrapping_sub(EPOCH_1900) & 0xffff_ffff;
    fixed_to_ns((s << 32) | (v & 0xffff_ffff))
}

pub fn run(sock: UdpSocket, peer: SocketAddr, clock: Arc<Clock>, stop: Arc<AtomicBool>) {
    let mut req = [0u8; 32];
    req[..4].copy_from_slice(&[0x80, 0xd2, 0x00, 0x07]);
    // (測った時刻, 差, 往復時間)
    let mut samples: Vec<(u64, i64, u64)> = Vec::new();
    let mut sent = 0u32;
    while !stop.load(Ordering::Relaxed) {
        let t1 = now_ns();
        req[24..32].copy_from_slice(&ns_to_fixed(t1).to_be_bytes());
        let want = ns_to_fixed(t1);
        let _ = sock.send_to(&req, peer);
        sent += 1;
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut b = [0u8; 128];
        while Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
            match sock.recv_from(&mut b) {
                Ok((n, from)) if n >= 32 && from.ip() == peer.ip() => {
                    let t4 = now_ns();
                    let g = |i: usize| u64::from_be_bytes(b[i..i + 8].try_into().unwrap());
                    if g(8) != want {
                        continue;
                    }
                    // 次の要求に、相手が最後に付けた時刻を入れて返す
                    req[8..16].copy_from_slice(&b[24..32]);
                    let (t2, t3) = (wall_to_ns(g(16)) as i64, wall_to_ns(g(24)) as i64);
                    let (l1, l4) = (t1 as i64, t4 as i64);
                    let rtt = ((l4 - l1) - (t3 - t2)).max(0) as u64;
                    let off = ((t2 - l1) + (t3 - l4)) / 2;
                    samples.retain(|s| t4 - s.0 < 30_000_000_000);
                    if samples.len() >= 16 {
                        samples.remove(0);
                    }
                    samples.push((t4, off, rtt));
                    let best = samples.iter().min_by_key(|s| s.2).unwrap();
                    clock.offset.store(best.1, Ordering::Relaxed);
                    clock.rtt.store(best.2, Ordering::Relaxed);
                    clock.synced.store(true, Ordering::Release);
                    clock.seen.store(t4, Ordering::Relaxed);
                    break;
                }
                Ok(_) => {}
                Err(e) if is_timeout(&e) => {}
                // Windows は送り先が閉じていると受信側に ECONNRESET を返す
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        let wait = if sent < 8 { 250 } else { 1000 };
        let until = Instant::now() + Duration::from_millis(wait);
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_point() {
        for ns in [0u64, 1_500_000_000, 86_400_000_000_123] {
            assert!(fixed_to_ns(ns_to_fixed(ns)).abs_diff(ns) <= 1);
            let wall = ns_to_fixed(ns).wrapping_add(EPOCH_1900 << 32);
            assert!(wall_to_ns(wall).abs_diff(ns) <= 1);
        }
    }
}
