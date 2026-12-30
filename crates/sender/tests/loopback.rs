//! 探索を除く全手順を 127.0.0.1 の実際のソケットで流す試験。

use receiver_core::airplay::Profile;
use receiver_core::bitstream::Codec;
use receiver_core::mirror::{VideoConfig, VideoPacket};
use receiver_core::ntp::Clock;
use receiver_core::pairing::Identity;
use receiver_core::server::*;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use test_sender::*;

#[derive(Default)]
struct Seen {
    configs: Vec<Arc<VideoConfig>>,
    frames: Vec<VideoPacket>,
    corrupt: u32,
    active: Vec<bool>,
    video_stopped: bool,
    pcm: Vec<f32>,
    ts: Vec<Option<u64>>,
    lost: u32,
    volume: f32,
    clock: Option<Arc<Clock>>,
    closed: Option<Closed>,
    device: DeviceInfo,
}

#[derive(Default)]
struct Tap(Mutex<Seen>);

impl Sink for Tap {
    fn video_config(&self, cfg: Arc<VideoConfig>) {
        self.0.lock().unwrap().configs.push(cfg);
    }
    fn video_packet(&self, pkt: VideoPacket) {
        self.0.lock().unwrap().frames.push(pkt);
    }
    fn video_active(&self, on: bool) {
        self.0.lock().unwrap().active.push(on);
    }
    fn video_stopped(&self) {
        self.0.lock().unwrap().video_stopped = true;
    }
    fn video_corrupt(&self) {
        self.0.lock().unwrap().corrupt += 1;
    }
    fn audio_start(&self, _: AudioFormat) {}
    fn audio_pcm(&self, pcm: &[f32], ts: Option<u64>) {
        let mut s = self.0.lock().unwrap();
        s.pcm.extend_from_slice(pcm);
        s.ts.push(ts);
    }
    fn audio_stop(&self) {}
    fn audio_lost(&self) {
        self.0.lock().unwrap().lost += 1;
    }
    fn sender_volume(&self, db: f32) {
        self.0.lock().unwrap().volume = db;
    }
    fn clock(&self, clock: Arc<Clock>) {
        self.0.lock().unwrap().clock = Some(clock);
    }
    fn closed(&self, why: Closed) {
        self.0.lock().unwrap().closed = Some(why);
    }
}

#[derive(Default)]
struct Desk {
    pin: Mutex<Option<String>>,
    trusted: Mutex<Vec<([u8; 32], String)>>,
    sources: Mutex<Vec<Arc<Tap>>>,
}

impl Host for Desk {
    fn pin_changed(&self, pin: Option<&str>) {
        *self.pin.lock().unwrap() = pin.map(str::to_string);
    }
    fn is_trusted(&self, key: &[u8; 32]) -> bool {
        self.trusted.lock().unwrap().iter().any(|k| k.0 == *key)
    }
    fn trust(&self, key: [u8; 32], d: &DeviceInfo) {
        self.trusted.lock().unwrap().push((key, d.name.clone()));
    }
    fn open_source(&self, _: SourceId, d: &DeviceInfo) -> Option<Arc<dyn Sink>> {
        let t = Arc::new(Tap::default());
        t.0.lock().unwrap().device = d.clone();
        self.sources.lock().unwrap().push(t.clone());
        Some(t)
    }
    fn log(&self, l: &str) {
        println!("[server] {l}");
    }
}

fn start(pin: bool) -> (Server, Arc<Desk>, SocketAddr) {
    let id = Identity::from_seed(&[9; 32]);
    let p = Profile {
        name: "受信テスト".into(),
        device_id: [2, 0, 0, 0, 0, 1],
        pi: "p".into(),
        public_key: id.public(),
        pin,
        hevc: true,
        width: 1920,
        height: 1080,
        fps: 60,
    };
    let d = Arc::new(Desk::default());
    let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let s = Server::start(&[ip], 0, Arc::new(RwLock::new(p)), id, d.clone()).unwrap();
    let a = SocketAddr::new(ip, s.port());
    (s, d, a)
}

fn wait(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(8), "時間切れ: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn client(a: SocketAddr, n: u8) -> Client {
    Client::connect(a, [n; 32], &format!("02:00:00:00:00:{n:02X}"), &format!("Phone {n}")).unwrap()
}

fn clip(d: &[u8], c: Codec) -> Clip {
    Clip::parse(d, c)
}
fn wide() -> Clip {
    clip(include_bytes!("t180.h264"), Codec::H264)
}
fn tall() -> Clip {
    clip(include_bytes!("t180p.h264"), Codec::H264)
}
fn hevc() -> Clip {
    clip(include_bytes!("t180.h265"), Codec::H265)
}

fn send(v: &mut Video, c: &Clip) {
    v.config(c, 0).unwrap();
    c.frames.iter().for_each(|f| v.frame(f, uptime()).unwrap());
}

fn same(c: &Clip, got: &[VideoPacket]) {
    assert_eq!(c.frames.len(), got.len());
    for (a, b) in c.frames.iter().zip(got) {
        // 長さの欄が開始符号に置き換わるほかは、1 バイトも変わらない
        assert_eq!((a.0.len(), a.1), (b.data.len(), b.key));
        let nals: Vec<u8> = b.nals.iter().flat_map(|n| b.data[n.0 as usize..(n.0 + n.1) as usize].to_vec()).collect();
        let mut want = vec![];
        let mut p = 0;
        while p < a.0.len() {
            let n = u32::from_be_bytes(a.0[p..p + 4].try_into().unwrap()) as usize;
            want.extend_from_slice(&a.0[p + 4..p + 4 + n]);
            p += 4 + n;
        }
        assert!(nals == want);
    }
}

#[test]
fn both_codecs_and_both_key_exchanges() {
    for (fp, c) in [(3, wide()), (2, hevc())] {
        let (_s, d, a) = start(false);
        let mut k = client(a, 1);
        k.open(&mut || None, fp).unwrap();
        let mut v = k.video().unwrap();
        k.record().unwrap();
        send(&mut v, &c);
        let t = d.sources.lock().unwrap()[0].clone();
        wait("frames", || t.0.lock().unwrap().frames.len() == c.frames.len());
        k.volume(-15.0).unwrap();
        wait("clock", || t.0.lock().unwrap().clock.as_ref().unwrap().to_local(uptime()).is_some());
        k.teardown(&[]).unwrap();
        wait("closed", || t.0.lock().unwrap().closed.is_some());
        let s = t.0.lock().unwrap();
        same(&c, &s.frames);
        assert_eq!((s.configs[0].codec, s.configs[0].info.width, s.configs[0].info.height), (c.codec, 320, 180));
        assert_eq!((s.volume, s.closed, s.corrupt), (-15.0, Some(Closed::Ended), 0));
        assert_eq!(s.device.name, "Phone 1");
        let now = receiver_core::clock::now_ns();
        let got = s.clock.as_ref().unwrap().to_local(uptime()).unwrap();
        assert!(got.abs_diff(now) < 5_000_000, "時計の差 {}", got.abs_diff(now));
    }
}

#[test]
fn pin_is_required_once() {
    let (_s, d, a) = start(true);
    // 登録前は映せない
    let mut k = client(a, 1);
    assert!(!k.verify().unwrap());
    k.fairplay(3).unwrap();
    assert_eq!(k.setup().unwrap().status, 401);
    drop(k);
    // PIN を間違える
    let d2 = d.clone();
    let mut k = client(a, 1);
    let mut wrong = || {
        let p: u32 = d2.pin.lock().unwrap().clone()?.parse().ok()?;
        Some(format!("{:04}", (p + 1) % 10000))
    };
    assert!(k.pair(&mut wrong).is_err());
    assert!(d.trusted.lock().unwrap().is_empty());
    // 正しい PIN で登録され、表示は消える
    let mut k = client(a, 1);
    k.open(&mut || d2.pin.lock().unwrap().clone(), 3).unwrap();
    assert_eq!(d.trusted.lock().unwrap()[0].1, "Phone 1");
    assert!(d.pin.lock().unwrap().is_none());
    drop(k);
    // 2 度目は尋ねない
    let mut k = client(a, 1);
    k.open(&mut || panic!("PIN を尋ねた"), 2).unwrap();
    // 別の端末は改めて必要
    assert!(!client(a, 2).verify().unwrap());
}

#[test]
fn pin_guessing_is_limited() {
    let (_s, d, a) = start(true);
    let mut k = client(a, 1);
    assert!(!k.verify().unwrap());
    assert_eq!(k.request("POST", "/pair-pin-start", "", &[]).unwrap().status, 200);
    let pin = d.pin.lock().unwrap().clone().unwrap();
    let bad = format!("{:04}", (pin.parse::<u32>().unwrap() + 1) % 10000);
    for _ in 0..5 {
        assert!(k.setup_pin(&bad).is_err());
    }
    // 上限を超えると、正しい PIN でも通らない
    assert!(k.setup_pin(&pin).is_err());
}

#[test]
fn rotation_pause_and_reconnect() {
    let (_s, d, a) = start(false);
    let mut k = client(a, 1);
    k.open(&mut || None, 3).unwrap();
    let mut v = k.video().unwrap();
    let (w, t) = (wide(), tall());
    send(&mut v, &w);
    v.config(&w, 0).unwrap(); // 同じ設定の再送は無視される
    send(&mut v, &t);
    v.packet(1, 0, 0x56, (180.0, 320.0), uptime(), &t.config()).unwrap();
    v.packet(5, 0, 0, (0.0, 0.0), uptime(), &[1; 40]).unwrap();
    send(&mut v, &t);
    let s = d.sources.lock().unwrap()[0].clone();
    wait("frames", || s.0.lock().unwrap().frames.len() == w.frames.len() + 2 * t.frames.len());
    {
        let s = s.0.lock().unwrap();
        assert_eq!(s.configs.len(), 2);
        assert_eq!((s.configs[1].info.width, s.configs[1].info.height), (180, 320));
        assert_eq!((s.active.clone(), s.corrupt), (vec![false, true], 0));
    }
    // 同じ端末が古い接続を残したままつなぎ直す
    let mut k2 = client(a, 1);
    k2.open(&mut || None, 3).unwrap();
    let mut v2 = k2.video().unwrap();
    assert_eq!(s.0.lock().unwrap().closed, Some(Closed::Replaced));
    send(&mut v2, &w);
    let s2 = d.sources.lock().unwrap()[1].clone();
    wait("frames 2", || s2.0.lock().unwrap().frames.len() == w.frames.len());
}

#[test]
fn two_sources_are_independent() {
    let (_s, d, a) = start(false);
    let (mut k1, mut k2) = (client(a, 1), client(a, 2));
    k1.open(&mut || None, 3).unwrap();
    k2.open(&mut || None, 2).unwrap();
    let (mut v1, mut v2) = (k1.video().unwrap(), k2.video().unwrap());
    let (c1, c2) = (wide(), hevc());
    send(&mut v1, &c1);
    // 2 台目は途中まで送って、いきなり消える
    v2.config(&c2, 0).unwrap();
    v2.frame(&c2.frames[0], uptime()).unwrap();
    v2.s.write_all(&[9; 60]).unwrap();
    // 3 台目は断る
    let mut k3 = client(a, 3);
    k3.pair(&mut || None).unwrap();
    k3.fairplay(3).unwrap();
    assert_eq!(k3.setup().unwrap().status, 453);
    drop((v2, k2));
    let (s1, s2) = { let s = d.sources.lock().unwrap(); (s[0].clone(), s[1].clone()) };
    wait("2 台目の終わり", || s2.0.lock().unwrap().closed == Some(Closed::Lost));
    send(&mut v1, &c1);
    wait("frames", || s1.0.lock().unwrap().frames.len() == 2 * c1.frames.len());
    assert!(s1.0.lock().unwrap().closed.is_none());
    // 空いたので、別の端末が入れる
    let mut k3 = client(a, 3);
    k3.open(&mut || None, 3).unwrap();
}

#[test]
fn audio_with_loss_and_reordering() {
    let data = include_bytes!("../../core/tests/data/mix-eld-480.lp");
    let u = units(data);
    let run = |mode: u8| {
        let (_s, d, a) = start(false);
        let mut k = client(a, 1);
        k.open(&mut || None, 3).unwrap();
        let mut au = k.audio(8, 480).unwrap();
        if mode != 2 {
            au.answer_resends();
        }
        let t = d.sources.lock().unwrap()[0].clone();
        wait("clock", || t.0.lock().unwrap().clock.as_ref().unwrap().rtt_ns() > 0 || t.0.lock().unwrap().clock.as_ref().unwrap().to_local(1 << 50).is_some());
        let t0 = uptime();
        au.sync(t0).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let p: Vec<_> = u.iter().map(|u| au.make(u)).collect();
        for i in 0..p.len() {
            match (mode, i % 10) {
                (1 | 2, 4) => {}                         // 欠け
                (3, 5) => {
                    au.send(&p[i + 1]).unwrap(); // 入れ替わり
                    au.send(&p[i]).unwrap();
                }
                (3, 6) => au.send(&p[i]).unwrap(), // 重複
                _ => au.send(&p[i]).unwrap(),
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        std::thread::sleep(Duration::from_millis(100));
        let s = t.0.lock().unwrap();
        // 音の時刻が送信側の時計どおりに直っている
        let first = s.ts[0].unwrap();
        assert!(first.abs_diff(t0 - CLOCK_SHIFT) < 5_000_000);
        let last = s.ts.last().unwrap().unwrap();
        let want = (s.ts.len() as u64 - 1) * 480 * 1_000_000_000 / 44100;
        // 時計合わせは送信中も精度が上がるので、その分(1 ms 未満)のずれは許す
        assert!((last - first).abs_diff(want) < 1_000_000, "{} {}", last - first, want);
        assert!(!s.pcm.iter().any(|v| !v.is_finite()));
        (s.pcm.clone(), s.lost)
    };
    let (clean, l0) = run(0);
    assert_eq!((clean.len(), l0), (u.len() * 960, 0));
    let (again, l1) = run(1);
    assert!(l1 == 0 && again == clean, "再送で元どおりになる");
    let (swapped, l3) = run(3);
    assert!(l3 == 0 && swapped == clean, "順番が元に戻る");
    let (holes, l2) = run(2);
    assert_eq!(l2, 9, "再送がなければ欠けとして進む");
    assert!(holes.len() >= clean.len() - 960);
}

#[test]
fn garbage_does_not_stop_the_server() {
    let (_s, d, a) = start(false);
    let mut r = 77u32;
    let mut next = || {
        r = r.wrapping_mul(1664525).wrapping_add(1013904223);
        (r >> 11) as u8
    };
    for i in 0..40usize {
        let Ok(mut k) = Client::connect(a, [1; 32], "x", "y") else { panic!() };
        let b: Vec<u8> = (0..i * 37).map(|_| next()).collect();
        let _ = match i % 5 {
            0 => k.raw(&b),
            1 => k.request("SETUP", "/", PLIST, &b).map(|_| ()),
            2 => k.request("POST", "/fp-setup", PLIST, &[&b"FPLY\x03\x01\x01"[..], &b].concat()).map(|_| ()),
            3 => k.request("POST", "/pair-setup-pin", PLIST, &[&b"bplist00"[..], &b].concat()).map(|_| ()),
            _ => k.raw(b"SETUP / RTSP/1.0\r\nContent-Length: 8000000\r\n\r\nabc"),
        };
    }
    std::thread::sleep(Duration::from_millis(300));
    // 映像の途中に壊れた本文と、ありえない長さ
    let mut k = client(a, 1);
    k.open(&mut || None, 3).unwrap();
    let mut v = k.video().unwrap();
    let c = wide();
    v.packet(1, 0, 0x16, (1.0, 1.0), 0, &[1, 2, 3]).unwrap();
    send(&mut v, &c);
    let noise: Vec<u8> = (0..5000).map(|_| next()).collect();
    v.packet(0, 0, 0, (0.0, 0.0), 0, &noise).unwrap();
    let t = d.sources.lock().unwrap().last().unwrap().clone();
    wait("corrupt", || t.0.lock().unwrap().corrupt >= 2);
    assert_eq!(t.0.lock().unwrap().frames.len(), c.frames.len());
    let mut h = [0u8; 128];
    h[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    v.s.write_all(&h).unwrap();
    wait("closed", || t.0.lock().unwrap().closed.is_some());
    let mut k = client(a, 1);
    k.open(&mut || None, 3).unwrap();
}
