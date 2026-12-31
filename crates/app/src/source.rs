//! 送信元 1 台分の状態。映像の待ち行列と復号スレッドを持ち、ほかの送信元とは何も共有しない。

use crate::audio::Voice;
use crate::decode::{Decoder, Frame, Stamp, Stand};
use crate::gfx::Gpu;
use crate::record::{sound_time, Mix, Raw, Tape};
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
    Packet(Arc<VideoPacket>),
}

/// 直近のキーフレームからのパケット。再圧縮しない録画を、途中から始めるために持つ。
#[derive(Default)]
struct Gop {
    list: Vec<Arc<VideoPacket>>,
    bytes: usize,
}

const MAX_GOP: usize = 24 << 20;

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
    pub pace: Mutex<Pace>,
}

/// 端末が付けた時刻と、届いた時刻の間隔。端末が送る数を減らしたのか、途中で遅れたのかを見分ける。
#[derive(Default)]
pub struct Pace {
    last: Option<(u64, u64)>,
    sent: Vec<u32>,
    got: Vec<u32>,
    /// 直近の、端末側の間隔。
    late: VecDeque<u32>,
}

impl Pace {
    fn add(&mut self, sent: u64, got: u64) {
        if let Some((s, g)) = self.last.replace((sent, got)) {
            self.late.push_back((sent.saturating_sub(s) / 1000).min(10_000_000) as u32);
            if self.late.len() > 60 {
                self.late.pop_front();
            }
            if self.sent.len() < 4096 {
                self.sent.push((sent.saturating_sub(s) / 1000).min(u32::MAX as u64) as u32);
                self.got.push((got.saturating_sub(g) / 1000).min(u32::MAX as u64) as u32);
            }
        }
    }
    /// 端末が付けた時刻の、いつもの間隔(ミリ秒)。
    pub fn recent(&self) -> f32 {
        let mut v: Vec<u32> = self.late.iter().copied().collect();
        v.sort_unstable();
        v.get(v.len() / 2).map_or(0.0, |x| *x as f32 / 1000.0)
    }
    /// 前に読んだときからの分を文にする。
    pub fn take(&mut self) -> String {
        let show = |v: &mut Vec<u32>| {
            v.sort_unstable();
            let q = |p: f32| v.get(((v.len() as f32 * p) as usize).min(v.len().saturating_sub(1))).map_or(0.0, |x| *x as f32 / 1000.0);
            let s = format!("p50 {:.1} p95 {:.1} max {:.1}", q(0.5), q(0.95), q(1.0));
            v.clear();
            s
        };
        format!("frame interval on device {} ms, on arrival {} ms", show(&mut self.sent), show(&mut self.got))
    }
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
    /// 前の接続の最後の絵。新しい絵が出るまで、代わりに映しておく。
    pub seed: Mutex<Option<Arc<Frame>>>,
    /// 端末ごとに決まる番号。つなぎ直しても変わらない。
    pub key: u64,
    /// 音声が最後に届いた時刻。無音も含む。
    heard_at: AtomicU64,
    /// 映像が最後に届いた時刻。
    seen_at: AtomicU64,
    pub config: Mutex<Option<Arc<VideoConfig>>>,
    pub stats: Stats,
    /// 映像に足す遅延(ミリ秒)。復号前に待たせるので、GPU のメモリを使わない。
    pub delay_ms: AtomicU32,
    /// 復号器を作れなかった。
    pub broken: AtomicBool,
    pub closed: Mutex<Option<Closed>>,
    pub clock: Mutex<Option<Arc<Clock>>>,
    pub voice: Arc<Voice>,
    /// 音声の口が開いている。
    pub sound_open: AtomicBool,
    /// 最後に音(無音を除く)が届いた、または口が開いた時刻。
    pub sound_at: AtomicU64,
    /// 中身のない印だけが届いていた時間の合計。口が開き直されても足し続け、中身が届いたら 0 に戻す。
    pub void_for: AtomicU64,
    /// 中身のない印が最後に届いた時刻。
    void_at: AtomicU64,
    gop: Mutex<Gop>,
    pub keep_gop: AtomicBool,
    raw: Mutex<Option<Arc<Raw>>>,
    /// 音の行き先(録画と、直前の保存)。
    mix: Mutex<Vec<Arc<Mutex<Mix>>>>,
    /// つながった時刻。
    pub since: u64,
    pub done_at: AtomicU64,
    wake: Arc<Event>,
    /// 大きさや接続の状態が変わったことを、画面側へ知らせる。
    notify: Arc<dyn Fn() + Send + Sync>,
}

impl Source {
    pub fn new(id: SourceId, device: DeviceInfo, gpu: Arc<Gpu>, output: &str, wake: Arc<Event>, notify: Arc<dyn Fn() + Send + Sync>) -> Arc<Source> {
        let s = Arc::new(Source {
            key: crate::ui::kit::id(&device.id),
            seed: Mutex::default(),
            heard_at: AtomicU64::new(0),
            seen_at: AtomicU64::new(0),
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
            broken: AtomicBool::new(false),
            closed: Mutex::default(),
            clock: Mutex::default(),
            voice: Voice::new(output),
            sound_open: AtomicBool::new(false),
            sound_at: AtomicU64::new(0),
            void_for: AtomicU64::new(0),
            void_at: AtomicU64::new(0),
            gop: Mutex::default(),
            keep_gop: AtomicBool::new(false),
            raw: Mutex::default(),
            mix: Mutex::default(),
            since: now_ns(),
            done_at: AtomicU64::new(0),
            wake,
            notify,
        });
        let s2 = s.clone();
        let _ = std::thread::Builder::new().name("decode".into()).spawn(move || s2.run());
        s
    }

    /// いま映す絵。
    pub fn picture(&self) -> Option<Arc<Frame>> {
        let l = self.latest.lock().unwrap().clone();
        l.or_else(|| self.seed.lock().unwrap().clone())
    }
    pub fn over(&self) -> bool {
        self.closed.lock().unwrap().is_some()
    }
    /// 端末から何も届かなくなってからの時間(ナノ秒)。時計の答えが一度も来ない端末では、分からないので 0。
    pub fn silence(&self) -> u64 {
        let c = self.clock.lock().unwrap().as_ref().map_or(0, |c| c.seen());
        if c == 0 {
            return 0;
        }
        now_ns().saturating_sub(c.max(self.heard_at.load(Relaxed)).max(self.seen_at.load(Relaxed)))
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
        let mut stand: Option<Stand> = None;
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
                            Ok(d) => {
                                dec = Some(d);
                                self.broken.store(false, Relaxed);
                            }
                            Err(e) => {
                                log(format!("decoder: {} {:08x}", c.codec.name(), e.code().0));
                                self.stats.failed.fetch_add(1, Relaxed);
                                self.broken.store(true, Relaxed);
                                (self.notify)();
                                if crate::gfx::one_device() {
                                    stand = Stand::new(&self.gpu, c.info.width, c.info.height).ok();
                                }
                            }
                        }
                    }
                    if let Some(d) = &mut dec {
                        d.set_info(&c.info);
                    }
                    head = Some(c.for_decoder());
                    cfg = Some(c);
                }
                Item::Packet(p) => {
                    if let (Some(s), Some(c)) = (&stand, &cfg) {
                        seq += 1;
                        let at = Stamp { seq, recv_ns: p.recv_ns };
                        self.stats.decoded.fetch_add(1, Relaxed);
                        self.done_at.store(now_ns(), Relaxed);
                        let old = self.latest.lock().unwrap().replace(Arc::new(s.frame(&c.info, at)));
                        self.wake.set();
                        if old.is_none_or(|o| (o.info.width, o.info.height) != (c.info.width, c.info.height)) {
                            (self.notify)();
                        }
                        continue;
                    }
                    let Some(d) = &mut dec else { continue };
                    keyed |= p.key;
                    if !keyed {
                        continue;
                    }
                    seq += 1;
                    let at = Stamp { seq, recv_ns: p.recv_ns };
                    let r = match head.take() {
                        Some(mut h) => {
                            h.extend_from_slice(&p.data);
                            d.decode(&h, at, &mut out)
                        }
                        None => d.decode(&p.data, at, &mut out),
                    };
                    if let Err(e) = r {
                        if self.stats.failed.fetch_add(1, Relaxed) < 5 {
                            log(format!("decode: {:08x}", e.code().0));
                        }
                    }
                    self.stats.decoded.fetch_add(out.len() as u64, Relaxed);
                    if let Some(f) = out.drain(..).next_back() {
                        crate::util::span(6, f.at.recv_ns);
                        self.done_at.store(now_ns(), Relaxed);
                        let size = (f.info.width, f.info.height);
                        let old = self.latest.lock().unwrap().replace(Arc::new(f));
                        self.wake.set();
                        if old.is_none_or(|o| (o.info.width, o.info.height) != size) {
                            (self.notify)();
                        }
                    }
                }
            }
        }
    }

    /// 映像と音に足す遅延。
    pub fn set_delay(&self, (picture, sound): (u32, u32)) {
        self.delay_ms.store(picture, Relaxed);
        self.voice.delay_ms.store(sound, Relaxed);
        self.ready.notify_all();
    }

    fn local(&self, p: &VideoPacket) -> u64 {
        let c = self.clock.lock().unwrap().clone();
        c.and_then(|c| c.to_local(p.remote_ns)).unwrap_or(p.recv_ns)
    }

    /// 受け取ったままの録画を始める。キーフレームが手元になければ、次に届くのを待つ。
    pub fn record_raw(&self, path: std::path::PathBuf) -> Arc<Raw> {
        // 受信スレッドと入れ違いにならないよう、両方を押さえてから差し込む
        let g = self.gop.lock().unwrap();
        let mut head: Vec<Tape> = self.config.lock().unwrap().iter().cloned().map(Tape::Config).collect();
        head.extend(g.list.iter().map(|p| Tape::Video(p.clone(), self.local(p))));
        let r = Arc::new(Raw::start(path, head));
        *self.raw.lock().unwrap() = Some(r.clone());
        r
    }
    pub fn record_mix(&self, m: Vec<Arc<Mutex<Mix>>>) {
        *self.mix.lock().unwrap() = m;
    }
    pub fn stop_raw(&self) {
        *self.raw.lock().unwrap() = None;
    }
}

/// サーバーから見た受け口。
pub struct Port(pub Arc<Source>);

impl Sink for Port {
    fn video_config(&self, cfg: Arc<VideoConfig>) {
        log(format!("config: {} {}x{} full={} matrix={}{}", cfg.codec.name(), cfg.info.width, cfg.info.height, cfg.info.full_range, cfg.info.matrix, cfg.order()));
        {
            let mut g = self.0.gop.lock().unwrap();
            *g = Gop::default();
            *self.0.config.lock().unwrap() = Some(cfg.clone());
            if let Some(r) = &*self.0.raw.lock().unwrap() {
                r.push(Tape::Config(cfg.clone()));
            }
        }
        self.0.push(Item::Config(cfg));
        self.0.wake.set();
    }
    fn video_packet(&self, pkt: VideoPacket) {
        self.0.stats.received.fetch_add(1, Relaxed);
        self.0.seen_at.store(pkt.recv_ns, Relaxed);
        self.0.stats.bytes.fetch_add(pkt.data.len() as u64, Relaxed);
        self.0.stats.pace.lock().unwrap().add(pkt.remote_ns, pkt.recv_ns);
        let pkt = Arc::new(pkt);
        {
            let mut g = self.0.gop.lock().unwrap();
            if pkt.key {
                *g = Gop::default();
            }
            if self.0.keep_gop.load(Relaxed) && (pkt.key || !g.list.is_empty()) {
                g.bytes += pkt.data.len();
                g.list.push(pkt.clone());
                if g.bytes > MAX_GOP {
                    *g = Gop::default();
                }
            }
            if let Some(r) = &*self.0.raw.lock().unwrap() {
                r.push(Tape::Video(pkt.clone(), self.0.local(&pkt)));
            }
        }
        self.0.push(Item::Packet(pkt));
    }
    fn video_active(&self, on: bool) {
        log(format!("video active: {on}"));
        self.0.wake.set();
    }
    fn video_stopped(&self) {}
    fn video_corrupt(&self) {
        self.0.stats.failed.fetch_add(1, Relaxed);
    }
    fn audio_start(&self, f: AudioFormat) {
        log(format!("audio: {f:?}"));
        // 作り直しの前から途絶えていたなら、そのまま数え続ける
        if self.0.sound_at.load(Relaxed) == 0 {
            self.0.sound_at.store(now_ns(), Relaxed);
        }
        self.0.sound_open.store(true, Relaxed);
        self.0.voice.start();
    }
    fn audio_empty(&self, open: Duration) {
        self.0.heard_at.store(now_ns(), Relaxed);
        // 口が開き直されても、空だった時間を足し続ける。開いていなかった間は数えない
        let now = now_ns();
        let gap = now.saturating_sub(self.0.void_at.swap(now, Relaxed));
        self.0.void_for.fetch_add(gap.min(open.as_nanos() as u64).max(1), Relaxed);
    }
    fn audio_pcm(&self, pcm: &[f32], ts: Option<u64>) {
        let v = &self.0.voice;
        if self.0.void_for.swap(0, Relaxed) != 0 {
            (self.0.notify)();
        }
        v.feed(pcm);
        self.0.heard_at.store(now_ns(), Relaxed);
        if pcm.iter().any(|x| x.abs() > 0.0005) {
            self.0.sound_at.store(now_ns(), Relaxed);
        }
        if let Some(r) = &*self.0.raw.lock().unwrap() {
            r.push(Tape::Audio(pcm.to_vec(), ts.unwrap_or_else(now_ns)));
        }
        for m in self.0.mix.lock().unwrap().iter() {
            m.lock().unwrap().add(self.0.id, pcm, sound_time(v), v.gains());
        }
    }
    fn audio_flush(&self) {
        self.0.voice.flush();
    }
    fn audio_stop(&self) {
        self.0.sound_open.store(false, Relaxed);
        log(format!("sound: {}", self.0.voice.flow()));
        // 鳴り終わりを待つと、端末への返事がその分だけ遅れる
        self.0.voice.end();
    }
    fn audio_lost(&self) {
        self.0.stats.audio_lost.fetch_add(1, Relaxed);
    }
    fn sender_volume(&self, db: f32) {
        self.0.voice.set_sender_db(db);
    }
    fn clock(&self, clock: Arc<Clock>) {
        *self.0.clock.lock().unwrap() = Some(clock);
    }
    fn closed(&self, why: Closed) {
        log(format!("source closed: {why:?}"));
        self.0.voice.stop();
        *self.0.raw.lock().unwrap() = None;
        self.0.mix.lock().unwrap().clear();
        *self.0.closed.lock().unwrap() = Some(why);
        self.0.queue.lock().unwrap().stop = true;
        self.0.ready.notify_all();
        self.0.room.notify_all();
        self.0.wake.set();
        (self.0.notify)();
    }
}
