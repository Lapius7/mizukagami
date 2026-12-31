//! 受信側の本体。接続ごとに RTSP を処理し、送信元ごとに独立した映像・音声・時計のスレッドを動かす。
//! ある送信元の失敗や待ちは、ほかの送信元に影響しない。

use crate::airplay::Profile;
use crate::audio_rtp::{resend_request, Out, Reorder, MAX_PACKET};
use crate::bplist::{self, Value};
use crate::clock::now_ns;
use crate::crypto::{apply_ctr, audio_decrypt, random, sha512, video_cipher};
use crate::fairplay::FairPlay;
use crate::mirror::{parse_config, parse_header, to_annexb, VideoConfig, VideoPacket, HEADER};
use crate::net::{accept_from, is_timeout, peer_no, read_full, udp};
use crate::ntp::{self, Clock};
use crate::pairing::{Identity, Verify};
use crate::rtsp::{Conn, Request, Response};
use crate::srp::Srp;
use crate::{aac_eld, alac};
use socket2::{SockRef, TcpKeepalive};
use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub type SourceId = u32;

/// 同時に映せる台数。
pub const MAX_SOURCES: usize = 2;
const MAX_CONNECTIONS: usize = 16;
/// 映していない接続を保つ長さ。
const IDLE: Duration = Duration::from_secs(60);
/// 2 秒ごとに届く /feedback が、これだけ途絶えたら切れたとみなす。
const FEEDBACK_LOST: Duration = Duration::from_secs(12);
const STALL: Duration = Duration::from_secs(10);
/// つながった後、次の段階(映像の接続、最初の絵)をこれだけ待って来なければ、待機に戻す。
const STEP: Duration = Duration::from_secs(15);
const PIN_LIFE: Duration = Duration::from_secs(180);
const PIN_TRIES: u32 = 5;
/// 総当たりを防ぐ、受信側全体での失敗の上限(10 分あたり)。
const PIN_FAILS: usize = 20;
const PIN_WINDOW: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub model: String,
    pub os: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AudioFormat {
    AacEld,
    Alac { frame: usize },
    Pcm,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Closed {
    /// 端末側でミラーリングを終えた。
    Ended,
    /// 通信が途切れた。
    Lost,
    /// 途中まで進んだが、映像が届かなかった。
    Stalled,
    /// 受信側から切った、または同じ端末の新しい接続に置き換わった。
    Replaced,
}

/// 映像が出るまでの段階。何を待っているかを画面に出すために使う。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// 端末から接続が来た。
    Reached,
    /// その接続が、映像の準備まで進まずに閉じた。
    Left,
    /// PIN が合った。
    Paired,
    /// PIN を入れないまま時間が過ぎた。
    PinExpired,
}

/// 受信側を使うアプリが実装する窓口。
pub trait Host: Send + Sync + 'static {
    /// 表示する PIN が変わった。`None` なら消す。
    fn pin_changed(&self, pin: Option<&str>);
    fn is_trusted(&self, key: &[u8; 32]) -> bool;
    fn trust(&self, key: [u8; 32], device: &DeviceInfo);
    /// 新しい送信元。`None` を返すと断る。
    fn open_source(&self, id: SourceId, device: &DeviceInfo) -> Option<Arc<dyn Sink>>;
    fn step(&self, _: Step) {}
    /// 端末の側から、映すのを終えた。
    fn ended(&self, _key: &[u8; 32]) {}
    fn log(&self, line: &str);
}

/// 送信元 1 つ分の受け口。映像と音声は別々のスレッドから呼ばれる。
pub trait Sink: Send + Sync {
    fn video_config(&self, cfg: Arc<VideoConfig>);
    fn video_packet(&self, pkt: VideoPacket);
    /// 端末の画面が消えた、または戻った。
    fn video_active(&self, on: bool);
    fn video_stopped(&self);
    /// 壊れていて使えなかった映像の本文。
    fn video_corrupt(&self) {}
    fn audio_start(&self, format: AudioFormat);
    /// 左右交互の 44.1kHz。`ts` は端末側で鳴る時刻をこちらの時計に直したもの。
    fn audio_pcm(&self, pcm: &[f32], ts: Option<u64>);
    /// 中身のない印だけのパケットが届いた。`open` は口が開いてからの時間。
    fn audio_empty(&self, _open: Duration) {}
    fn audio_flush(&self) {}
    fn audio_stop(&self);
    fn audio_lost(&self) {}
    /// 端末側の音量(dB)。0 が最大、-144 は消音。
    fn sender_volume(&self, db: f32);
    fn clock(&self, clock: Arc<Clock>);
    fn closed(&self, why: Closed);
}

struct PinState {
    pin: String,
    shown: Instant,
    until: Instant,
    left: u32,
}

#[derive(Default)]
struct Pins {
    active: HashMap<IpAddr, PinState>,
    /// PIN で確かめた鍵。SETUP で端末の名前が分かった時点で登録する。
    passed: Vec<([u8; 32], Instant)>,
    fails: Vec<Instant>,
}

struct Live {
    device: String,
    stop: Arc<AtomicBool>,
    stream: TcpStream,
    replaced: Arc<AtomicBool>,
}

struct Shared {
    profile: Arc<RwLock<Profile>>,
    identity: Identity,
    host: Arc<dyn Host>,
    pins: Mutex<Pins>,
    live: Mutex<HashMap<SourceId, Live>>,
    next_id: AtomicU32,
    connections: AtomicU32,
    /// これまでに受けた接続の数。記録で見分ける番号にする。
    opened: AtomicU32,
    stop: AtomicBool,
}

pub struct Server {
    shared: Arc<Shared>,
    listeners: Vec<JoinHandle<()>>,
    port: u16,
}

impl Server {
    /// `addrs` の各アドレスで待ち受ける。`port` が使えないときは空いているポートを使う。
    pub fn start(
        addrs: &[IpAddr],
        port: u16,
        profile: Arc<RwLock<Profile>>,
        identity: Identity,
        host: Arc<dyn Host>,
    ) -> io::Result<Server> {
        let bind = |p: u16| -> io::Result<Vec<TcpListener>> {
            let mut v = vec![];
            let mut p = p;
            for a in addrs {
                let l = TcpListener::bind(SocketAddr::new(*a, p))?;
                p = l.local_addr()?.port();
                v.push(l);
            }
            Ok(v)
        };
        let ls = bind(port).or_else(|_| bind(0))?;
        let port = ls.first().ok_or(io::ErrorKind::AddrNotAvailable)?.local_addr()?.port();
        let shared = Arc::new(Shared {
            profile,
            identity,
            host,
            pins: Mutex::default(),
            live: Mutex::default(),
            next_id: AtomicU32::new(1),
            connections: AtomicU32::new(0),
            opened: AtomicU32::new(0),
            stop: AtomicBool::new(false),
        });
        let mut listeners = vec![];
        for l in ls {
            l.set_nonblocking(true)?;
            let sh = shared.clone();
            listeners.push(std::thread::spawn(move || listen(l, sh)));
        }
        Ok(Server { shared, listeners, port })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// 表示中の PIN を取り消す。端末側の入力も通らなくなる。
    pub fn cancel_pin(&self) {
        let mut p = self.shared.pins.lock().unwrap();
        if !p.active.is_empty() {
            p.active.clear();
            self.shared.host.log("pin cancelled here");
            self.shared.show_pin(&p);
        }
    }

    /// 指定した送信元を切る。
    pub fn disconnect(&self, id: SourceId) {
        if let Some(l) = self.shared.live.lock().unwrap().get(&id) {
            l.kill();
        }
    }
}

impl Live {
    fn kill(&self) {
        self.replaced.store(true, Ordering::Release);
        self.stop.store(true, Ordering::Release);
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.live.lock().unwrap().values().for_each(Live::kill);
        for t in self.listeners.drain(..) {
            let _ = t.join();
        }
        let t = Instant::now();
        while self.shared.connections.load(Ordering::Acquire) > 0 && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn listen(l: TcpListener, sh: Arc<Shared>) {
    let mut failed = 0;
    while !sh.stop.load(Ordering::Acquire) {
        sh.expire_pins();
        match l.accept() {
            Ok((s, peer)) => {
                let n = sh.opened.fetch_add(1, Ordering::Relaxed) + 1;
                let who = peer_no(peer.ip());
                if sh.connections.load(Ordering::Acquire) as usize >= MAX_CONNECTIONS {
                    sh.host.log(&format!("connection {n} from peer {who} refused: too many"));
                    continue;
                }
                sh.connections.fetch_add(1, Ordering::AcqRel);
                sh.host.log(&format!("connection {n} opened by peer {who}"));
                let sh2 = sh.clone();
                let r = std::thread::Builder::new().name("rtsp".into()).spawn(move || {
                    let t = Instant::now();
                    sh2.host.step(Step::Reached);
                    let mut last = "nothing";
                    let r = serve(s, peer, n, &sh2, &mut last);
                    let why = r.err().map_or("closed".to_string(), |e| format!("{:?}", e.kind()));
                    sh2.host.log(&format!("connection {n} ended after {:.1} s: {why}, last request {last}", t.elapsed().as_secs_f32()));
                    sh2.host.step(Step::Left);
                    sh2.connections.fetch_sub(1, Ordering::AcqRel);
                });
                if r.is_err() {
                    sh.connections.fetch_sub(1, Ordering::AcqRel);
                }
            }
            Err(e) => {
                if !is_timeout(&e) {
                    failed += 1;
                    if failed <= 5 {
                        sh.host.log(&format!("accept failed: {:?}", e.kind()));
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

impl Shared {
    fn show_pin(&self, p: &Pins) {
        let newest = p.active.values().max_by_key(|s| s.until);
        self.host.pin_changed(newest.map(|s| s.pin.as_str()));
    }
    fn expire_pins(&self) {
        let mut p = self.pins.lock().unwrap();
        let n = p.active.len();
        let now = Instant::now();
        p.active.retain(|_, s| s.until > now);
        if p.active.len() != n {
            self.host.log(&format!("pin expired: not entered within {} s", PIN_LIFE.as_secs()));
            self.host.step(Step::PinExpired);
            self.show_pin(&p);
        }
    }
    /// PIN を作って表示する。失敗が続いていれば作らない。
    fn new_pin(&self, ip: IpAddr) -> bool {
        let mut p = self.pins.lock().unwrap();
        p.fails.retain(|t| t.elapsed() < PIN_WINDOW);
        if p.fails.len() >= PIN_FAILS || p.active.len() >= 8 {
            self.host.log("pin refused: too many attempts");
            return false;
        }
        let pin = format!("{:04}", u32::from_le_bytes(random()) % 10000);
        p.active.insert(ip, PinState { pin, shown: Instant::now(), until: Instant::now() + PIN_LIFE, left: PIN_TRIES });
        self.show_pin(&p);
        true
    }
    /// 1 回分の試行を数えて PIN を渡す。
    fn use_pin(&self, ip: IpAddr) -> Option<String> {
        let mut p = self.pins.lock().unwrap();
        let s = p.active.get_mut(&ip)?;
        s.left = s.left.checked_sub(1)?;
        self.host.log(&format!("pin entered on the device {:.1} s after it was shown", s.shown.elapsed().as_secs_f32()));
        Some(s.pin.clone())
    }
    fn pin_failed(&self) {
        self.pins.lock().unwrap().fails.push(Instant::now());
    }
    fn pin_passed(&self, ip: IpAddr, key: [u8; 32]) {
        let mut p = self.pins.lock().unwrap();
        p.active.remove(&ip);
        p.passed.retain(|k| k.0 != key && k.1.elapsed() < PIN_LIFE);
        p.passed.push((key, Instant::now()));
        self.host.step(Step::Paired);
        self.show_pin(&p);
    }
    fn just_passed(&self, key: &[u8; 32]) -> bool {
        self.pins.lock().unwrap().passed.iter().any(|k| k.0 == *key && k.1.elapsed() < PIN_LIFE)
    }
    fn allowed(&self, key: &[u8; 32]) -> bool {
        self.just_passed(key) || self.host.is_trusted(key)
    }
}

struct Stream {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    /// 待っているところを起こすための口。
    wake: Vec<UdpSocket>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // 次の期限まで待たせると、作り直すたびに音の空きが伸びる
        for w in &self.wake {
            let _ = w.local_addr().and_then(|a| w.send_to(&[0], a));
        }
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

struct Session {
    id: SourceId,
    key: [u8; 16],
    iv: [u8; 16],
    clock: Arc<Clock>,
    sink: Arc<dyn Sink>,
    video: Option<Stream>,
    audio: Option<(Stream, Arc<Mutex<Audio>>)>,
    /// 前に開いた音声の口。端末がまだ送っているかを数えるために残す。
    old: Option<UdpSocket>,
    _time: Option<Stream>,
}

struct State<'a> {
    sh: &'a Shared,
    local: IpAddr,
    peer: IpAddr,
    verify: Verify,
    fairplay: FairPlay,
    srp: Option<Srp>,
    session: Option<Session>,
    stop: Arc<AtomicBool>,
    replaced: Arc<AtomicBool>,
    control: TcpStream,
    volume: f32,
    feedback: bool,
    ended: bool,
    stalled: Arc<AtomicBool>,
    /// 映像も音声も開いていない状態になった時刻。
    bare: Instant,
    /// 開いた音声の数。
    voices: u32,
    /// 映像を受けた端末の鍵。
    filmed: Option<[u8; 32]>,
    owner: Option<[u8; 32]>,
    no: u32,
    /// 直前の要求(生存確認を除く)。
    asked: VecDeque<(Instant, &'static str)>,
}

fn serve(stream: TcpStream, peer: SocketAddr, no: u32, sh: &Shared, last: &mut &'static str) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(crate::net::POLL))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let alive = TcpKeepalive::new().with_time(Duration::from_secs(10)).with_interval(Duration::from_secs(3));
    let _ = SockRef::from(&stream).set_tcp_keepalive(&alive);
    let mut st = State {
        sh,
        local: stream.local_addr()?.ip(),
        peer: peer.ip(),
        verify: Verify::default(),
        fairplay: FairPlay::default(),
        srp: None,
        session: None,
        stop: Arc::new(AtomicBool::new(false)),
        replaced: Arc::new(AtomicBool::new(false)),
        control: stream.try_clone()?,
        volume: 0.0,
        feedback: false,
        ended: false,
        stalled: Default::default(),
        bare: Instant::now(),
        voices: 0,
        filmed: None,
        owner: None,
        no,
        asked: VecDeque::new(),
    };
    let mut conn = Conn::new(stream);
    let result = loop {
        let bare = st.session.as_ref().is_some_and(|s| s.video.is_none() && s.audio.is_none());
        if bare && st.bare.elapsed() > STEP {
            st.log("timed out: the device did not start a stream");
            st.stalled.store(true, Ordering::Release);
            break Err(io::ErrorKind::TimedOut.into());
        }
        let idle = match (&st.session, st.feedback) {
            (None, _) => IDLE,
            _ if bare => STEP + Duration::from_secs(1),
            (Some(_), true) => FEEDBACK_LOST,
            // /feedback を送らない送信側は、映像か音声が続く限り保つ
            (Some(_), false) => Duration::from_secs(3600),
        };
        if sh.stop.load(Ordering::Acquire) {
            break Ok(());
        }
        let r = match conn.read(&st.stop, idle) {
            Ok(Some(r)) => r,
            Ok(None) => break Ok(()),
            Err(e) => {
                if is_timeout(&e) {
                    st.log(&format!("timed out: no request for {} s", idle.as_secs()));
                    if bare {
                        st.stalled.store(true, Ordering::Release);
                    }
                }
                break Err(e);
            }
        };
        let mut resp = Response {
            protocol: "RTSP/1.0".into(),
            status: (200, "OK"),
            headers: vec![],
            body: vec![],
            close: false,
        };
        if let Some(c) = r.header("CSeq") {
            resp.headers.push(("CSeq", c.chars().take(32).filter(|c| c.is_ascii_graphic()).collect()));
        }
        resp.headers.push(("Server", format!("AirTunes/{}", crate::airplay::SOURCE_VERSION)));
        let t = Instant::now();
        st.handle(&r, &mut resp);
        let took = t.elapsed();
        if r.method != "RECORD" {
            resp.headers.push(("Audio-Jack-Status", "connected; type=digital".into()));
        }
        *last = st.trace(&r, &resp, took);
        if resp.close {
            resp.headers.push(("Connection", "close".into()));
        }
        if let Err(e) = conn.write(&resp) {
            break Err(e);
        }
        if resp.close {
            break Ok(());
        }
    };
    st.close();
    result
}

impl State<'_> {
    fn log(&self, s: &str) {
        self.sh.host.log(s);
    }

    /// どこまで進んだかを追えるように残す。番地や名前が入る URL と本文は書かない。
    fn trace(&mut self, r: &Request, out: &Response, took: Duration) -> &'static str {
        const KNOWN: &[&str] = &["/info", "/pair-setup", "/pair-verify", "/pair-pin-start", "/pair-setup-pin", "/fp-setup", "/feedback", "/command", "/audioMode"];
        const METHODS: &[&str] = &["GET", "POST", "OPTIONS", "SETUP", "RECORD", "GET_PARAMETER", "SET_PARAMETER", "FLUSH", "TEARDOWN"];
        let path = KNOWN.iter().find(|k| r.url.split('?').next() == Some(k)).copied().unwrap_or("");
        // 2 秒ごとの生存確認は残さない
        if path == "/feedback" {
            return path;
        }
        let method = METHODS.iter().find(|m| **m == r.method).copied().unwrap_or("OTHER");
        let mut more = String::new();
        if matches!(method, "SETUP" | "TEARDOWN") || matches!(path, "/audioMode" | "/command") {
            // 値を残すのは、音声と版に関わる決まった項目だけ
            more = bplist::parse(&r.body).map_or(" unreadable".into(), |q| format!(" {}", q.outline()));
        } else if method == "SET_PARAMETER" {
            more = format!(" volume={:.1}", self.volume);
        } else if method == "RECORD" {
            more = out.headers.iter().filter(|h| h.0.starts_with("Audio-")).map(|h| format!(" {}={}", h.0, h.1.split(';').next().unwrap_or(""))).collect();
        }
        if took >= Duration::from_millis(5) {
            more.push_str(&format!(" took {} ms", took.as_millis()));
        }
        // 音が出ないときに、直前に何があったかを見る
        self.asked.push_back((Instant::now(), if path.is_empty() { method } else { path }));
        if self.asked.len() > 6 {
            self.asked.pop_front();
        }
        if let Some((_, a)) = self.session.as_ref().and_then(|s| s.audio.as_ref()) {
            a.lock().unwrap().asked = self.asked.iter().copied().collect();
        }
        self.log(&format!("rtsp {} {method} {path} body={} -> {} body={}{more}", self.no, r.body.len(), out.status.0, out.body.len()));
        if path.is_empty() {
            method
        } else {
            path
        }
    }

    fn handle(&mut self, r: &Request, out: &mut Response) {
        let path = r.url.split('?').next().unwrap_or("");
        match (r.method.as_str(), path) {
            ("GET", "/info") => self.info(r, out),
            ("POST", "/pair-setup") if r.body.len() == 32 => out.octets(self.sh.identity.public().to_vec()),
            ("POST", "/pair-verify") => self.pair_verify(r, out),
            ("POST", "/pair-pin-start") => {
                if !self.sh.new_pin(self.peer) {
                    out.status(470, "Client Authentication Failure");
                }
            }
            ("POST", "/pair-setup-pin") => {
                if self.pair_setup_pin(r, out).is_none() {
                    out.headers.retain(|h| h.0 != "Content-Type");
                    out.status(470, "Client Authentication Failure");
                }
            }
            ("POST", "/fp-setup") => match self.fairplay.setup(&r.body) {
                Some(b) => out.octets(b),
                None => {
                    self.log("fp-setup rejected");
                    out.status(421, "Misdirected Request");
                }
            },
            ("POST", "/feedback") => self.feedback = true,
            ("OPTIONS", _) => out.headers.push((
                "Public",
                "SETUP, RECORD, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER".into(),
            )),
            ("SETUP", _) => self.setup(r, out),
            ("RECORD", _) => {
                out.headers.push(("Audio-Latency", "11025".into()));
                out.headers.push(("Audio-Jack-Status", "connected; type=analog".into()));
            }
            ("GET_PARAMETER", _) => {
                if r.body.windows(6).any(|w| w == b"volume") {
                    out.headers.push(("Content-Type", "text/parameters".into()));
                    out.body = format!("volume: {:9.6}\r\n", self.volume).into_bytes();
                }
            }
            ("SET_PARAMETER", _) => {
                let text = r.header("Content-Type").is_some_and(|c| c.starts_with("text/parameters"));
                let v = std::str::from_utf8(&r.body).ok().filter(|_| text).and_then(|b| {
                    b.lines().find_map(|l| l.strip_prefix("volume:")?.trim().parse::<f32>().ok())
                });
                if let Some(v) = v.filter(|v| v.is_finite()) {
                    self.volume = if v <= -144.0 { -144.0 } else { v.clamp(-30.0, 0.0) };
                    if let Some(s) = &self.session {
                        s.sink.sender_volume(self.volume);
                    }
                }
            }
            ("FLUSH", _) => {
                if let Some((_, a)) = self.session.as_ref().and_then(|s| s.audio.as_ref()) {
                    a.lock().unwrap().flush();
                }
            }
            ("TEARDOWN", _) => self.teardown(r, out),
            _ => {}
        }
    }

    fn info(&mut self, r: &Request, out: &mut Response) {
        let q = bplist::parse(&r.body);
        let q = q.as_ref().and_then(|q| match q.array("qualifier")?.first()? {
            Value::Str(s) => Some(s.as_str()),
            _ => None,
        });
        out.plist(&self.sh.profile.read().unwrap().info(q, self.volume as f64));
    }

    fn pair_verify(&mut self, r: &Request, out: &mut Response) {
        let b = &r.body;
        match (b.first(), b.len()) {
            (Some(1), 68) => {
                let (ecdh, ed) = (b[4..36].try_into().unwrap(), b[36..68].try_into().unwrap());
                // 登録のない鍵には中身のない返事をする。端末はそれを見て PIN の入力へ進む
                if self.sh.profile.read().unwrap().pin && !self.sh.allowed(ed) {
                    self.verify = Verify::default();
                    return;
                }
                match self.verify.step1(&self.sh.identity, ecdh, ed) {
                    Some(v) => out.octets(v.to_vec()),
                    None => out.status(470, "Client Authentication Failure"),
                }
            }
            (Some(0), 68) => {
                if !self.verify.step2(b[4..68].try_into().unwrap()) {
                    self.log("pair-verify: bad signature");
                    self.verify = Verify::default();
                    out.status(470, "Client Authentication Failure");
                    return;
                }
                out.headers.push(("Content-Type", "application/octet-stream".into()));
            }
            _ => out.status(400, "Bad Request"),
        }
    }

    fn pair_setup_pin(&mut self, r: &Request, out: &mut Response) -> Option<()> {
        let q = bplist::parse(&r.body)?;
        let mut d = Value::dict();
        if q.str("method") == Some("pin") {
            let user = q.str("user").filter(|u| !u.is_empty() && u.len() <= 64)?;
            let pin = self.sh.use_pin(self.peer)?;
            let (s, salt, pk) = Srp::start(user, &pin);
            self.srp = Some(s);
            d.set("pk", pk).set("salt", salt);
        } else if let (Some(pk), Some(proof)) = (q.data("pk"), q.data("proof")) {
            match self.srp.as_mut()?.verify(pk, proof) {
                Some(p) => d.set("proof", p.to_vec()),
                None => {
                    self.srp = None;
                    self.sh.pin_failed();
                    self.log("wrong PIN");
                    return None;
                }
            };
        } else if let (Some(epk), Some(tag)) = (q.data("epk"), q.data("authTag")) {
            let (key, epk, tag) = self.srp.take()?.finish(epk, tag, &self.sh.identity.public())?;
            self.sh.pin_passed(self.peer, key);
            d.set("epk", epk.to_vec()).set("authTag", tag.to_vec());
        } else {
            return None;
        }
        out.plist(&d);
        Some(())
    }

    fn setup(&mut self, r: &Request, out: &mut Response) {
        let pin = self.sh.profile.read().unwrap().pin;
        let key = self.verify.verified_key().copied();
        if pin && !key.is_some_and(|k| self.sh.allowed(&k)) {
            self.log("SETUP refused: not paired");
            return out.status(401, "Unauthorized");
        }
        let Some(q) = bplist::parse(&r.body) else { return out.status(400, "Bad Request") };
        let mut res = Value::dict();
        if let (Some(ekey), Some(eiv)) = (q.data("ekey"), q.data("eiv")) {
            if self.session.is_some() {
                return out.status(455, "Method Not Valid In This State");
            }
            match self.open(&q, ekey, eiv, key, &mut res) {
                Ok(()) => {}
                Err((code, text)) => {
                    out.close = code != 401;
                    return out.status(code, text);
                }
            }
        }
        if let Some(list) = q.array("streams") {
            let mut v = vec![];
            for s in list.iter().take(4) {
                match self.stream(s) {
                    Some(d) => v.push(d),
                    None => {
                        self.log("SETUP: stream refused");
                        out.close = true;
                    }
                }
            }
            res.set("streams", v);
        }
        out.plist(&res);
    }

    fn open(
        &mut self,
        q: &Value,
        ekey: &[u8],
        eiv: &[u8],
        key: Option<[u8; 32]>,
        res: &mut Value,
    ) -> Result<(), (u16, &'static str)> {
        const BAD: (u16, &str) = (400, "Bad Request");
        let text = |k: &str| q.str(k).unwrap_or("").chars().filter(|c| !c.is_control()).take(64).collect::<String>();
        let dev = DeviceInfo {
            id: Some(text("deviceID")).filter(|d| !d.is_empty()).unwrap_or_else(|| self.peer.to_string()),
            name: Some(text("name")).filter(|d| !d.trim().is_empty()).unwrap_or_else(|| "iPhone".into()),
            model: text("model"),
            os: text("osVersion"),
        };
        let iv: [u8; 16] = eiv.try_into().map_err(|_| BAD)?;
        let Some(mut aes) = self.fairplay.decrypt_key(ekey) else {
            self.log("SETUP: key exchange failed");
            return Err(BAD);
        };
        if let Some(s) = self.verify.shared() {
            aes = sha512(&[&aes, s])[..16].try_into().unwrap();
        }
        self.owner = key;
        if let Some(k) = key.filter(|k| self.sh.just_passed(k)) {
            self.sh.host.trust(k, &dev);
        }
        // 同じ端末のつなぎ直しは、古い方を止めてから受ける
        let waited = Instant::now();
        loop {
            let live = self.sh.live.lock().unwrap();
            let old = live.values().find(|l| l.device == dev.id);
            match old {
                Some(l) => l.kill(),
                None if live.len() < MAX_SOURCES => break,
                None => {}
            }
            let full = old.is_none();
            drop(live);
            if full || waited.elapsed() > Duration::from_secs(3) {
                self.log("SETUP refused: no free slot");
                return Err((453, "Not Enough Bandwidth"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let id = self.sh.next_id.fetch_add(1, Ordering::Relaxed);
        let control = self.control.try_clone().map_err(|_| BAD)?;
        {
            let mut live = self.sh.live.lock().unwrap();
            if live.len() >= MAX_SOURCES {
                return Err((453, "Not Enough Bandwidth"));
            }
            let (stop, replaced) = (self.stop.clone(), self.replaced.clone());
            live.insert(id, Live { device: dev.id.clone(), stop, stream: control, replaced });
        }
        let Some(sink) = self.sh.host.open_source(id, &dev) else {
            self.sh.live.lock().unwrap().remove(&id);
            return Err((401, "Unauthorized"));
        };
        let clock = Arc::new(Clock::default());
        sink.clock(clock.clone());
        sink.sender_volume(self.volume);
        let mut time = None;
        let mut local = 0;
        let remote = q.uint("timingPort").and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
        if let Ok(sock) = udp(self.local) {
            local = sock.local_addr().map(|a| a.port()).unwrap_or(0);
            if let Some(p) = remote.filter(|_| q.str("timingProtocol").is_none_or(|t| t == "NTP")) {
                let stop = Arc::new(AtomicBool::new(false));
                let (peer, c, s) = (SocketAddr::new(self.peer, p), clock.clone(), stop.clone());
                let t = std::thread::spawn(move || ntp::run(sock, peer, c, s));
                time = Some(Stream { wake: vec![], stop, threads: vec![t] });
            }
        }
        res.set("timingPort", local as u64).set("eventPort", 0u64);
        self.bare = Instant::now();
        self.session = Some(Session { id, key: aes, iv, clock, sink, video: None, audio: None, old: None, _time: time });
        Ok(())
    }

    fn stream(&mut self, q: &Value) -> Option<Value> {
        let s = self.session.as_mut()?;
        let mut d = Value::dict();
        let stop = Arc::new(AtomicBool::new(false));
        match q.uint("type")? {
            110 => {
                self.filmed = self.owner;
                s.video = None;
                let cipher = video_cipher(&s.key, q.uint("streamConnectionID")?);
                let l = TcpListener::bind(SocketAddr::new(self.local, 0)).ok()?;
                d.set("dataPort", l.local_addr().ok()?.port() as u64).set("type", 110u64);
                let (peer, sink, stop2) = (self.peer, s.sink.clone(), stop.clone());
                let (host, all) = (self.sh.host.clone(), self.stop.clone());
                let feedback = self.control.try_clone().ok();
                let stalled = self.stalled.clone();
                let t = std::thread::Builder::new().name("video".into()).spawn(move || {
                    let r = video(&l, peer, cipher, &*sink, &stop2, &*host);
                    sink.video_stopped();
                    if let Err(e) = r {
                        stalled.store(e.kind() == io::ErrorKind::NotConnected, Ordering::Release);
                        host.log(&format!("video stream ended: {:?}", e.kind()));
                        // 映像が壊れた、または途切れたら、つなぎ直しに備えて接続ごと閉じる
                        if !stop2.load(Ordering::Acquire) && !all.load(Ordering::Acquire) {
                            if let Some(c) = feedback {
                                let _ = c.shutdown(Shutdown::Both);
                            }
                        }
                    }
                });
                s.video = Some(Stream { stop, threads: vec![t.ok()?], wake: vec![] });
            }
            96 => {
                s.audio = None;
                let frame = q.uint("spf").unwrap_or(0).clamp(1, 4096) as usize;
                let format = match q.uint("ct")? {
                    1 => AudioFormat::Pcm,
                    2 => AudioFormat::Alac { frame },
                    8 => AudioFormat::AacEld,
                    n => {
                        self.sh.host.log(&format!("unsupported audio type {n}"));
                        return None;
                    }
                };
                let (data, ctl) = (udp(self.local).ok()?, udp(self.local).ok()?);
                let _ = SockRef::from(&data).set_recv_buffer_size(256 * 1024);
                let old = s.old.take();
                s.old = data.try_clone().ok();
                d.set("dataPort", data.local_addr().ok()?.port() as u64)
                    .set("controlPort", ctl.local_addr().ok()?.port() as u64)
                    .set("type", 96u64);
                let remote = q.uint("controlPort").and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
                self.voices += 1;
                let tag = format!("audio {}.{}", s.id, self.voices);
                let a = Arc::new(Mutex::new(Audio::new(format, s.key, s.iv, s.clock.clone(), s.sink.clone(), tag, self.sh.host.clone())));
                s.sink.audio_start(format);
                let peer = self.peer;
                let ctl2 = ctl.try_clone().ok()?;
                let wake = [data.try_clone(), ctl.try_clone()].into_iter().flatten().collect();
                let (a1, a2, s1, s2) = (a.clone(), a.clone(), stop.clone(), stop.clone());
                let to = remote.map(|p| SocketAddr::new(peer, p));
                let t1 = std::thread::Builder::new().name("audio".into()).spawn(move || audio_data(data, ctl2, peer, to, a1, s1, old));
                let t2 = std::thread::Builder::new().name("audio-ctl".into()).spawn(move || audio_control(ctl, peer, a2, s2));
                s.audio = Some((Stream { stop, threads: [t1.ok(), t2.ok()].into_iter().flatten().collect(), wake }, a));
            }
            _ => return None,
        }
        Some(d)
    }

    fn teardown(&mut self, r: &Request, out: &mut Response) {
        out.close = true;
        let q = bplist::parse(&r.body);
        if let (Some(list), Some(s)) = (q.as_ref().and_then(|q| q.array("streams")), self.session.as_mut()) {
            for t in list.iter().filter_map(|t| t.uint("type")) {
                match t {
                    96 if s.audio.take().is_some() => s.sink.audio_stop(),
                    110 => s.video = None,
                    _ => {}
                }
            }
            self.bare = Instant::now();
            // どちらかが残っていれば、接続は続ける
            out.close = s.audio.is_none() && s.video.is_none();
            // UxPlay は、音声だけを閉じるときにもこの見出しを付ける(接続は続く)
            if !out.close && self.sh.profile.read().unwrap().trial.contains("close") {
                out.headers.push(("Connection", "close".into()));
            }
        }
        self.ended = out.close;
    }

    fn close(&mut self) {
        self.stop.store(true, Ordering::Release);
        let Some(mut s) = self.session.take() else { return };
        s.video = None;
        if s.audio.take().is_some() {
            s.sink.audio_stop();
        }
        let why = if self.replaced.load(Ordering::Acquire) {
            Closed::Replaced
        } else if self.ended {
            Closed::Ended
        } else if self.stalled.load(Ordering::Acquire) {
            Closed::Stalled
        } else {
            // TEARDOWN なしで閉じられた
            Closed::Lost
        };
        if let Some(k) = self.filmed.filter(|_| why == Closed::Ended) {
            // 番号を入れた直後のつなぎ直しは通すが、一度映して終えたあとは、覚えた端末だけを通す
            self.sh.pins.lock().unwrap().passed.retain(|p| p.0 != k);
            self.sh.host.ended(&k);
        }
        s.sink.closed(why);
        self.sh.live.lock().unwrap().remove(&s.id);
    }
}

fn video(
    l: &TcpListener,
    peer: IpAddr,
    mut cipher: crate::crypto::Ctr,
    sink: &dyn Sink,
    stop: &AtomicBool,
    host: &dyn Host,
) -> io::Result<()> {
    let t = Instant::now();
    let never = |what: &str| {
        host.log(&format!("timed out: {what} for {} s", STEP.as_secs()));
        io::Error::from(io::ErrorKind::NotConnected)
    };
    let mut s = match accept_from(l, peer, stop, STEP) {
        Err(_) if stop.load(Ordering::Acquire) => return Ok(()),
        Err(e) if is_timeout(&e) => return Err(never("no video connection")),
        r => r?,
    };
    let open = t.elapsed();
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(crate::net::POLL))?;
    let _ = SockRef::from(&s).set_recv_buffer_size(4 << 20);
    // 最初の 1 バイトだけは期限つきで待つ。映り始めた後は、画面が止まれば何も届かない
    loop {
        match s.peek(&mut [0]) {
            Err(e) if is_timeout(&e) => {
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                if t.elapsed() > open + STEP {
                    return Err(never("no video data"));
                }
            }
            r => {
                r?;
                break;
            }
        }
    }
    host.log(&format!("video connected after {} ms, first data after {} ms", open.as_millis(), t.elapsed().as_millis()));
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let mut cfg: Option<Arc<VideoConfig>> = None;
    let mut active = true;
    let mut broken = 0;
    let mut head = [0u8; HEADER];
    loop {
        if !read_full(&mut s, &mut head, stop, STALL)? {
            return if stop.load(Ordering::Acquire) { Ok(()) } else { Err(io::ErrorKind::UnexpectedEof.into()) };
        }
        let h = parse_header(&head).ok_or_else(bad)?;
        // 本文は届いた分だけ広げる。長さの欄だけを大きくされても、先に大量の領域を取らない
        let mut body = Vec::with_capacity(h.len.min(1 << 20));
        while body.len() < h.len {
            let at = body.len();
            body.resize((at + (1 << 20)).min(h.len), 0);
            if !read_full(&mut s, &mut body[at..], stop, STALL)? {
                return if stop.load(Ordering::Acquire) { Ok(()) } else { Err(io::ErrorKind::UnexpectedEof.into()) };
            }
        }
        match h.kind {
            0 if h.len > 0 => {
                let recv = now_ns();
                apply_ctr(&mut cipher, &mut body);
                let Some(c) = &cfg else { continue };
                match to_annexb(c.codec, body, ntp::fixed_to_ns(h.ntp), recv) {
                    Some(p) => {
                        broken = 0;
                        if !std::mem::replace(&mut active, true) {
                            sink.video_active(true);
                        }
                        sink.video_packet(p);
                    }
                    None => {
                        sink.video_corrupt();
                        broken += 1;
                        // 鍵列がずれると二度と戻らないので、続くなら切ってつなぎ直しを待つ
                        if broken >= 30 {
                            return Err(bad());
                        }
                    }
                }
            }
            1 => {
                let on = !h.pauses();
                if h.len > 0 {
                    match parse_config(&h, &body) {
                        Some(c) if cfg.as_ref().is_none_or(|o| **o != c) => {
                            let c = Arc::new(c);
                            cfg = Some(c.clone());
                            sink.video_config(c);
                        }
                        Some(_) => {}
                        None => sink.video_corrupt(),
                    }
                }
                if std::mem::replace(&mut active, on) != on {
                    sink.video_active(on);
                }
            }
            _ => {}
        }
    }
}

struct Audio {
    format: AudioFormat,
    key: [u8; 16],
    iv: [u8; 16],
    clock: Arc<Clock>,
    sink: Arc<dyn Sink>,
    order: Reorder,
    eld: aac_eld::Decoder,
    /// (RTP の時刻, 送信側の時刻)
    sync: Option<(u32, u64)>,
    out: Vec<Out>,
    pcm: Vec<f32>,
    last: Option<(u32, usize)>,
    tag: String,
    host: Arc<dyn Host>,
    seen: Heard,
    /// 直前の要求。
    asked: Vec<(Instant, &'static str)>,
    /// 中身のない印だけが続いている区間の、始まりと数。
    void: Option<(Instant, u64, bool)>,
    voids: u32,
}

/// これより短い空の区間は、記録に残さない。
const VOID: Duration = Duration::from_secs(1);

/// 音声がどこまで届いたかの数え上げ。音が出ないときに、届いていないのか、
/// 中身がないのか、こちらで捨てたのかを見分ける。
struct Heard {
    start: Instant,
    told: Instant,
    packets: u64,
    /// 端末以外の番地から来て捨てたもの。
    stranger: u64,
    resent: u64,
    sync: u64,
    odd: u64,
    /// 閉じた後の、前の口に届いた数。
    stale: u64,
    errors: u64,
    frames: u64,
    failed: u64,
    /// 音の大きさ(前回の記録から)。
    sum: f64,
    count: u64,
    peak: f32,
    last: Option<Instant>,
    gap: Duration,
    first_frame: bool,
    first_sound: bool,
}

impl Audio {
    fn new(format: AudioFormat, key: [u8; 16], iv: [u8; 16], clock: Arc<Clock>, sink: Arc<dyn Sink>, tag: String, host: Arc<dyn Host>) -> Self {
        let now = Instant::now();
        let seen = Heard { start: now, told: now, packets: 0, stranger: 0, resent: 0, sync: 0, odd: 0, stale: 0, errors: 0, frames: 0, failed: 0, sum: 0.0, count: 0, peak: 0.0, last: None, gap: Duration::ZERO, first_frame: false, first_sound: false };
        Audio {
            tag,
            host,
            seen,
            format,
            key,
            iv,
            clock,
            sink,
            order: Reorder::default(),
            eld: Default::default(),
            sync: None,
            out: vec![],
            pcm: vec![],
            last: None,
            asked: vec![],
            void: None,
            voids: 0,
        }
    }
    /// 中身のない印だけの区間を数える。始まりから 1 秒続いたときと、終わったときに記録する。
    fn hollow(&mut self, empty: u64, filled: bool) {
        let now = Instant::now();
        if filled {
            if let Some((t, n, _)) = self.void.take().filter(|v| v.2) {
                self.tell(&format!("empty packets ended after {:.3} s, {n} of them", (now - t).as_secs_f64()));
            }
        } else if empty > 0 {
            let (t, n, told) = self.void.unwrap_or((now, 0, false));
            let tell = !told && now - t >= VOID && self.voids < 30;
            self.void = Some((t, n + empty, told || tell));
            if tell {
                self.voids += 1;
                let asked: Vec<String> = self.asked.iter().map(|a| format!("{} {:.2} s ago", a.1, a.0.elapsed().as_secs_f64())).collect();
                let clock = if self.clock.seen() == 0 { "never answered".into() } else { format!("rtt {:.1} ms", self.clock.rtt_ns() as f64 / 1e6) };
                let s = format!("only empty packets since {:.3} s, frames so far {}, sync {}, clock {clock}, requests: {}", (t - self.seen.start).as_secs_f64(), self.seen.frames, self.seen.sync, asked.join(", "));
                self.tell(&s);
            }
            if self.seen.frames == 0 {
                self.sink.audio_empty(self.seen.start.elapsed());
            }
        }
    }
    fn tell(&self, s: &str) {
        self.host.log(&format!("{} at {:.3} s: {s}", self.tag, self.seen.start.elapsed().as_secs_f64()));
    }
    /// 前回からの分ではなく、開いてからの合計を残す。大きさと間隔だけは区間ごと。
    fn report(&mut self, end: bool) {
        let (h, o) = (&self.seen, &self.order);
        let db = if h.sum > 0.0 { format!("{:.1} dB", 10.0 * (h.sum / h.count as f64).log10()) } else { "silent".into() };
        let s = format!(
            "{}packets {} (empty {} repeated {} short {} stranger {} resent {}) decoded {} failed {} lost {} jumps {} sync {} other {} old port {} errors {} rms {db} peak {:.3} longest gap {} ms",
            if end { "end, " } else { "" }, h.packets, o.empty, o.again, o.short, h.stranger, h.resent, h.frames, h.failed, o.lost, o.jumps, h.sync, h.odd, h.stale, h.errors, h.peak, h.gap.as_millis()
        );
        self.tell(&s);
        let h = &mut self.seen;
        (h.told, h.sum, h.count, h.peak, h.gap) = (Instant::now(), 0.0, 0, 0.0, Duration::ZERO);
    }
    fn arrived(&mut self, pkt: &[u8]) {
        let now = Instant::now();
        if self.seen.packets == 0 && pkt.len() >= 4 {
            let s = format!("first packet, kind {} length {} number {}", pkt[1] & 0x7f, pkt.len(), u16::from_be_bytes([pkt[2], pkt[3]]));
            self.tell(&s);
        }
        let h = &mut self.seen;
        h.packets += 1;
        if let Some(l) = h.last.replace(now) {
            h.gap = h.gap.max(now - l);
        }
    }
    fn flush(&mut self) {
        self.order.reset();
        self.last = None;
        self.sink.audio_flush();
    }
    fn time(&self, rtp: u32) -> Option<u64> {
        let (r0, t0) = self.sync?;
        let d = rtp.wrapping_sub(r0) as i32 as i64 * 1_000_000_000 / 44100;
        self.clock.to_local(t0.checked_add_signed(d)?)
    }
    fn packet(&mut self, pkt: &[u8]) {
        let mut out = std::mem::take(&mut self.out);
        let empty = self.order.empty;
        self.order.push(pkt, &mut out);
        self.hollow(self.order.empty - empty, out.iter().any(|o| matches!(o, Out::Frame { .. })));
        for o in out.drain(..) {
            self.pcm.clear();
            let mut ts = None;
            match o {
                Out::Frame { rtp, mut data } => {
                    ts = self.time(rtp);
                    audio_decrypt(&self.key, &self.iv, &mut data);
                    let ok = match self.format {
                        AudioFormat::AacEld => self.eld.decode(&data, &mut self.pcm),
                        // 44 バイトのものは形式の説明で、音は入っていない
                        AudioFormat::Alac { .. } if data.len() == 44 => continue,
                        AudioFormat::Alac { frame } => alac::decode(&data, frame, &mut self.pcm).is_some(),
                        AudioFormat::Pcm => {
                            let f = |c: &[u8]| i16::from_be_bytes([c[0], c[1]]) as f32 / 32768.0;
                            self.pcm.extend(data.chunks_exact(4).flat_map(|c| [f(c), f(&c[2..])]));
                            true
                        }
                    };
                    self.seen.frames += ok as u64;
                    self.seen.failed += !ok as u64;
                    if !std::mem::replace(&mut self.seen.first_frame, true) {
                        let s = format!("first frame, {} bytes, decoded {ok}", data.len());
                        self.tell(&s);
                    }
                    if !ok {
                        self.sink.audio_lost();
                    }
                    self.last = Some((rtp, self.pcm.len() / 2));
                }
                Out::Lost => {
                    self.sink.audio_lost();
                    match self.format {
                        AudioFormat::AacEld => self.eld.conceal(&mut self.pcm),
                        AudioFormat::Alac { frame } => self.pcm.resize(frame * 2, 0.0),
                        AudioFormat::Pcm => self.pcm.resize(self.last.map_or(0, |l| l.1 * 2), 0.0),
                    }
                    if let Some((r, n)) = self.last {
                        let r = r.wrapping_add(n as u32);
                        ts = self.time(r);
                        self.last = Some((r, self.pcm.len() / 2));
                    }
                }
            }
            if !self.pcm.is_empty() {
                let h = &mut self.seen;
                let top = self.pcm.iter().fold(0f32, |a, b| a.max(b.abs()));
                h.peak = h.peak.max(top);
                h.sum += self.pcm.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
                h.count += self.pcm.len() as u64;
                if top > 0.001 && !std::mem::replace(&mut h.first_sound, true) {
                    self.tell("first sound");
                }
                self.sink.audio_pcm(&self.pcm, ts);
            }
        }
        self.out = out;
    }
}

/// 音声の数え上げを記録に残す間隔。
const REPORT: Duration = Duration::from_secs(5);

fn audio_data(
    data: UdpSocket,
    ctl: UdpSocket,
    peer: IpAddr,
    to: Option<SocketAddr>,
    a: Arc<Mutex<Audio>>,
    stop: Arc<AtomicBool>,
    old: Option<UdpSocket>,
) {
    let mut b = [0u8; MAX_PACKET + 1];
    let mut seq = 0u16;
    a.lock().unwrap().tell("opened");
    if let Some(o) = &old {
        let _ = o.set_nonblocking(true);
    }
    let stale = |b: &mut [u8]| old.as_ref().map_or(0, |o| std::iter::from_fn(|| o.recv_from(b).ok()).take(4096).count() as u64);
    // 閉じる前に届いていた分は数えない
    stale(&mut b);
    while !stop.load(Ordering::Acquire) {
        {
            let mut a = a.lock().unwrap();
            if a.seen.told.elapsed() >= REPORT {
                a.seen.stale += stale(&mut b);
                a.report(false);
            }
        }
        match data.recv_from(&mut b) {
            Ok((n, from)) if from.ip() == peer && !stop.load(Ordering::Acquire) => {
                let mut a = a.lock().unwrap();
                a.arrived(&b[..n]);
                a.packet(&b[..n]);
                if let (Some(to), Some((first, count))) = (to, a.order.missing()) {
                    let _ = ctl.send_to(&resend_request(seq, first, count), to);
                    seq = seq.wrapping_add(1);
                }
            }
            Ok(_) if stop.load(Ordering::Acquire) => {}
            Ok(_) => a.lock().unwrap().seen.stranger += 1,
            Err(e) if is_timeout(&e) => {}
            Err(e) => {
                let mut a = a.lock().unwrap();
                a.seen.errors += 1;
                if a.seen.errors == 1 {
                    a.tell(&format!("receive error {:?}", e.kind()));
                }
                drop(a);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    let mut a = a.lock().unwrap();
    if let Some((t, n, _)) = a.void.take().filter(|v| v.2) {
        a.tell(&format!("closed while empty for {:.3} s, {n} of them", t.elapsed().as_secs_f64()));
    }
    a.report(true);
}

fn audio_control(ctl: UdpSocket, peer: IpAddr, a: Arc<Mutex<Audio>>, stop: Arc<AtomicBool>) {
    let mut b = [0u8; MAX_PACKET + 5];
    while !stop.load(Ordering::Acquire) {
        match ctl.recv_from(&mut b) {
            Ok((n, from)) if from.ip() == peer && n >= 4 && !stop.load(Ordering::Acquire) => match b[1] & 0x7f {
                0x54 if n >= 20 => {
                    let rtp = u32::from_be_bytes(b[4..8].try_into().unwrap());
                    let t = u64::from_be_bytes(b[8..16].try_into().unwrap());
                    let mut a = a.lock().unwrap();
                    a.sync = Some((rtp, ntp::wall_to_ns(t)));
                    a.seen.sync += 1;
                    if a.seen.sync == 1 {
                        let lead = u32::from_be_bytes(b[16..20].try_into().unwrap()).wrapping_sub(rtp) as i32;
                        let s = format!("first sync, kind {:02x}, lead {lead} samples, clock ready {}", b[0], a.clock.seen() != 0);
                        a.tell(&s);
                    }
                }
                0x56 if n > 16 => {
                    let mut a = a.lock().unwrap();
                    a.seen.resent += 1;
                    a.packet(&b[4..n]);
                }
                _ => a.lock().unwrap().seen.odd += 1,
            },
            Ok(_) => a.lock().unwrap().seen.odd += 1,
            Err(e) if is_timeout(&e) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}
