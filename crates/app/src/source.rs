//! 送信元 1 台分の状態。映像の待ち行列と復号スレッドを持ち、ほかの送信元とは何も共有しない。

use crate::decode::{Decoder, Frame, Stamp};
use crate::gfx::Gpu;
use crate::util::{log, Event};
use receiver_core::clock::now_ns;
use receiver_core::mirror::{VideoConfig, VideoPacket};
use receiver_core::ntp::Clock;
use receiver_core::server::{AudioFormat, Closed, DeviceInfo, Sink, SourceId};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// これを超えて溜まったら、受信を待たせる。復号前のフレームは捨てられない(次の絵が作れなくなる)。
const MAX_QUEUE: usize = 180;
const MAX_QUEUE_BYTES: usize = 48 << 20;

enum Item {
    Config(Arc<VideoConfig>),
    Packet(VideoPacket),
}

#[derive(Default)]
struct Queue {
    items: VecDeque<Item>,
    bytes: usize,
    stop: bool,
}

/// 直近の計測値。
#[derive(Default)]
pub struct Stats {
    pub received: AtomicU64,
    pub decoded: AtomicU64,
    pub shown: AtomicU64,
    /// 復号はしたが、次のフレームに追い越されて画面に出なかった数。
    pub skipped: AtomicU64,
    pub failed: AtomicU64,
    pub bytes: AtomicU64,
    pub audio_lost: AtomicU64,
    /// 受信完了から表示の指示までの時間(ナノ秒)。
    pub times: Mutex<VecDeque<(u64, u32)>>,
}

impl Stats {
    pub fn show(&self, f: &Frame, now: u64, last: Option<u64>) {
        self.shown.fetch_add(1, Relaxed);
        if let Some(l) = last {
            self.skipped.fetch_add((f.at.seq - l).saturating_sub(1), Relaxed);
        }
        let mut t = self.times.lock().unwrap();
        t.push_back((now, (now - f.at.recv_ns).min(u32::MAX as u64) as u32));
        while t.len() > 8192 || t.front().is_some_and(|x| now - x.0 > 5_000_000_000) {
            t.pop_front();
        }
    }
}

pub struct Source {
    pub id: SourceId,
    pub device: DeviceInfo,
    gpu: Arc<Gpu>,
    queue: Mutex<Queue>,
    ready: Condvar,
    room: Condvar,
    pub latest: Mutex<Option<Arc<Frame>>>,
    pub config: Mutex<Option<Arc<VideoConfig>>>,
    pub stats: Stats,
    /// 映像に足す遅延(ミリ秒)。復号前に待たせるので、GPU のメモリを使わない。
    pub delay_ms: AtomicU32,
    pub active: AtomicBool,
    pub closed: Mutex<Option<Closed>>,
    pub clock: Mutex<Option<Arc<Clock>>>,
    wake: Arc<Event>,
}

impl Source {
    pub fn new(id: SourceId, device: DeviceInfo, gpu: Arc<Gpu>, wake: Arc<Event>) -> Arc<Source> {
        let s = Arc::new(Source {
            id,
            device,
            gpu,
            queue: Mutex::default(),
            ready: Condvar::new(),
            room: Condvar::new(),
            latest: Mutex::default(),
            config: Mutex::default(),
            stats: Stats::default(),
            delay_ms: AtomicU32::new(0),
            active: AtomicBool::new(true),
            closed: Mutex::default(),
            clock: Mutex::default(),
            wake,
        });
        let s2 = s.clone();
        let _ = std::thread::Builder::new().name("decode".into()).spawn(move || s2.run());
        s
    }

    fn push(&self, i: Item) {
        let mut q = self.queue.lock().unwrap();
        while !q.stop && (q.items.len() >= MAX_QUEUE || q.bytes >= MAX_QUEUE_BYTES) {
            q = self.room.wait_timeout(q, Duration::from_millis(100)).unwrap().0;
        }
        if let Item::Packet(p) = &i {
            q.bytes += p.data.len();
        }
        q.items.push_back(i);
        self.ready.notify_one();
    }

    /// 次の 1 つを、足した遅延の分だけ待ってから取り出す。
    fn pop(&self) -> Option<Item> {
        let mut q = self.queue.lock().unwrap();
        loop {
            if q.stop {
                return None;
            }
            let wait = match q.items.front() {
                None => Duration::from_secs(1),
                Some(Item::Config(_)) => Duration::ZERO,
                Some(Item::Packet(p)) => {
                    let due = p.recv_ns + self.delay_ms.load(Relaxed) as u64 * 1_000_000;
                    Duration::from_nanos(due.saturating_sub(now_ns()))
                }
            };
            if wait.is_zero() {
                let i = q.items.pop_front().unwrap();
                if let Item::Packet(p) = &i {
                    q.bytes -= p.data.len();
                }
                self.room.notify_one();
                return Some(i);
            }
            q = self.ready.wait_timeout(q, wait).unwrap().0;
        }
    }

    fn run(&self) {
        crate::thread_role(crate::Role::Media);
        let mut dec: Option<Decoder> = None;
        let mut cfg: Option<Arc<VideoConfig>> = None;
        // 新しい設定は、次のフレームの前に付けて渡す
        let mut head: Option<Vec<u8>> = None;
        let mut keyed = false;
        let mut seq = 0u64;
        let mut out = vec![];
        while let Some(i) = self.pop() {
            match i {
                Item::Config(c) => {
                    if cfg.as_ref().is_none_or(|o| o.codec != c.codec || o.info.bit_depth != c.info.bit_depth) {
                        dec = None;
                        keyed = false;
                    }
                    if dec.is_none() {
                        match Decoder::new(&self.gpu, c.codec, &c.info) {
                            Ok(d) => dec = Some(d),
                            Err(e) => {
                                log(format!("decoder: {} {:08x}", c.codec.name(), e.code().0));
                                self.stats.failed.fetch_add(1, Relaxed);
                            }
                        }
                    }
                    if let Some(d) = &mut dec {
                        d.set_info(&c.info);
                    }
                    head = Some(c.annexb());
                    cfg = Some(c);
                }
                Item::Packet(p) => {
                    let Some(d) = &mut dec else { continue };
                    keyed |= p.key;
                    if !keyed {
                        continue;
                    }
                    seq += 1;
                    let at = Stamp { seq, remote_ns: p.remote_ns, recv_ns: p.recv_ns };
                    let t0 = now_ns();
                    let r = match head.take() {
                        Some(mut h) => {
                            h.extend_from_slice(&p.data);
                            d.decode(&h, at, &mut out)
                        }
                        None => d.decode(&p.data, at, &mut out),
                    };
                    let t1 = now_ns();
                    if t1 - t0 > 10_000_000 || t0 - p.recv_ns > 10_000_000 {
                        log(format!("SLOW decode {:.1} wait {:.1} seq {seq}", (t1 - t0) as f64 / 1e6, (t0 - p.recv_ns) as f64 / 1e6));
                    }
                    if let Err(e) = r {
                        if self.stats.failed.fetch_add(1, Relaxed) < 5 {
                            log(format!("decode: {:08x}", e.code().0));
                        }
                    }
                    self.stats.decoded.fetch_add(out.len() as u64, Relaxed);
                    if let Some(f) = out.drain(..).next_back() {
                        *self.latest.lock().unwrap() = Some(Arc::new(f));
                        self.wake.set();
                    }
                }
            }
        }
    }

    pub fn queued(&self) -> usize {
        self.queue.lock().unwrap().items.len()
    }
}

/// サーバーから見た受け口。
pub struct Port(pub Arc<Source>);

impl Sink for Port {
    fn video_config(&self, cfg: Arc<VideoConfig>) {
        log(format!("config: {} {}x{} full={} matrix={}", cfg.codec.name(), cfg.info.width, cfg.info.height, cfg.info.full_range, cfg.info.matrix));
        *self.0.config.lock().unwrap() = Some(cfg.clone());
        self.0.push(Item::Config(cfg));
    }
    fn video_packet(&self, pkt: VideoPacket) {
        self.0.stats.received.fetch_add(1, Relaxed);
        self.0.stats.bytes.fetch_add(pkt.data.len() as u64, Relaxed);
        self.0.push(Item::Packet(pkt));
    }
    fn video_active(&self, on: bool) {
        self.0.active.store(on, Relaxed);
        self.0.wake.set();
    }
    fn video_stopped(&self) {}
    fn video_corrupt(&self) {
        self.0.stats.failed.fetch_add(1, Relaxed);
    }
    fn audio_start(&self, _: AudioFormat) {}
    fn audio_pcm(&self, _: &[f32], _: Option<u64>) {}
    fn audio_stop(&self) {}
    fn audio_lost(&self) {
        self.0.stats.audio_lost.fetch_add(1, Relaxed);
    }
    fn sender_volume(&self, _: f32) {}
    fn clock(&self, clock: Arc<Clock>) {
        *self.0.clock.lock().unwrap() = Some(clock);
    }
    fn closed(&self, why: Closed) {
        log(format!("source closed: {why:?}"));
        *self.0.closed.lock().unwrap() = Some(why);
        self.0.queue.lock().unwrap().stop = true;
        self.0.ready.notify_all();
        self.0.room.notify_all();
        self.0.wake.set();
    }
}
