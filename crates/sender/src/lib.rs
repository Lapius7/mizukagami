//! AirPlay ミラーリングの送信側を、実際の通信手順のとおりに模したもの。試験専用。

use receiver_core::airplay;
use receiver_core::bitstream::{split_annexb, Codec};
use receiver_core::bplist::{self, Value};
use receiver_core::clock::now_ns;
use receiver_core::crypto::{apply_ctr, audio_encrypt, ctr, derive16, random, sha512, video_cipher, Ctr};
use receiver_core::ntp::{ns_to_fixed, EPOCH_1900};
use receiver_core::{fairplay, srp};
use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey};
use num_bigint::BigUint;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use x25519_dalek::{PublicKey, StaticSecret};

/// 送信側の時計は、受信側と大きくずらしておく。
pub const CLOCK_SHIFT: u64 = 12_345_678_901_234;

/// 通信が途絶えたふりをする。何も送らず、何も答えない。
pub static QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn uptime() -> u64 {
    now_ns() + CLOCK_SHIFT
}
fn wall() -> u64 {
    ns_to_fixed(uptime()).wrapping_add(EPOCH_1900 << 32)
}

fn fail<T>(what: impl Into<String>) -> io::Result<T> {
    Err(io::Error::other(what.into()))
}

#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub struct Client {
    s: TcpStream,
    buf: Vec<u8>,
    cseq: u32,
    pub key: SigningKey,
    pub device: String,
    pub name: String,
    shared: Option<[u8; 32]>,
    fp: Vec<u8>,
    sap: Option<([u8; 128], [u8; 128])>,
    pub aes: [u8; 16],
    pub iv: [u8; 16],
    pub peer: IpAddr,
    stop: Arc<AtomicBool>,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub const PLIST: &str = "application/x-apple-binary-plist";
const OCTETS: &str = "application/octet-stream";

impl Client {
    pub fn connect(addr: SocketAddr, seed: [u8; 32], device: &str, name: &str) -> io::Result<Client> {
        let s = TcpStream::connect(addr)?;
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(Duration::from_secs(10)))?;
        Ok(Client {
            s,
            buf: vec![],
            cseq: 0,
            key: SigningKey::from_bytes(&seed),
            device: device.into(),
            name: name.into(),
            shared: None,
            fp: vec![],
            sap: None,
            aes: [0; 16],
            iv: random(),
            peer: addr.ip(),
            stop: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn raw(&mut self, b: &[u8]) -> io::Result<()> {
        self.s.write_all(b)
    }

    pub fn request(&mut self, method: &str, url: &str, ty: &str, body: &[u8]) -> io::Result<Reply> {
        self.request_with(method, url, ty, body, "")
    }

    pub fn request_with(&mut self, method: &str, url: &str, ty: &str, body: &[u8], extra: &str) -> io::Result<Reply> {
        let mut h = format!("{method} {url} RTSP/1.0\r\nCSeq: {}\r\nUser-Agent: AirPlay/800.1\r\n{extra}", self.cseq);
        if !body.is_empty() {
            h += &format!("Content-Length: {}\r\nContent-Type: {ty}\r\n", body.len());
        }
        self.s.write_all(&[h.as_bytes(), b"\r\n", body].concat())?;
        let r = self.reply()?;
        let c = r.headers.iter().find(|h| h.0.eq_ignore_ascii_case("cseq")).map(|h| h.1.clone());
        if c.as_deref() != Some(self.cseq.to_string().as_str()) {
            return fail(format!("CSeq が合わない: {c:?}"));
        }
        self.cseq += 1;
        Ok(r)
    }

    fn reply(&mut self) -> io::Result<Reply> {
        let mut t = [0u8; 8192];
        loop {
            if let Some(p) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&self.buf[..p]).into_owned();
                let mut l = head.split("\r\n");
                let status = l.next().and_then(|s| s.split(' ').nth(1)?.parse().ok()).unwrap_or(0);
                let headers: Vec<(String, String)> =
                    l.filter_map(|l| l.split_once(": ")).map(|(a, b)| (a.into(), b.into())).collect();
                let n = headers.iter().find(|h| h.0 == "Content-Length").map_or(0, |h| h.1.parse().unwrap_or(0));
                if self.buf.len() >= p + 4 + n {
                    let body = self.buf[p + 4..p + 4 + n].to_vec();
                    self.buf.drain(..p + 4 + n);
                    return Ok(Reply { status, headers, body });
                }
            }
            match self.s.read(&mut t)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => self.buf.extend_from_slice(&t[..n]),
            }
        }
    }

    pub fn info(&mut self) -> io::Result<Value> {
        let mut q = Value::dict();
        q.set("qualifier", vec![Value::from("txtAirPlay")]);
        let r = self.request("GET", "/info", PLIST, &bplist::write(&q))?;
        let txt = bplist::parse(&r.body).and_then(|v| v.data("txtAirPlay").map(<[u8]>::to_vec));
        if txt.is_none() {
            return fail("txtAirPlay がない");
        }
        let r = self.request("GET", "/info", "", &[])?;
        bplist::parse(&r.body).ok_or_else(|| io::Error::other("info が読めない"))
    }

    /// pair-setup と pair-verify。登録がなければ `pin` に PIN を尋ねて登録する。
    pub fn pair(&mut self, pin: &mut dyn FnMut() -> Option<String>) -> io::Result<()> {
        if !self.verify()? {
            let r = self.request("POST", "/pair-pin-start", "", &[])?;
            if r.status != 200 {
                return fail(format!("pair-pin-start {}", r.status));
            }
            let Some(pin) = pin() else { return fail("PIN がない") };
            self.setup_pin(&pin)?;
            if !self.verify()? {
                return fail("登録した鍵が受け入れられない");
            }
        }
        Ok(())
    }

    pub fn setup_pin(&mut self, pin: &str) -> io::Result<()> {
        let user = self.device.clone();
        let mut call = |d: &Value| -> io::Result<Value> {
            let r = self.request("POST", "/pair-setup-pin", PLIST, &bplist::write(d))?;
            if r.status != 200 {
                return fail(format!("pair-setup-pin {}", r.status));
            }
            bplist::parse(&r.body).ok_or_else(|| io::Error::other("plist"))
        };
        let mut d = Value::dict();
        d.set("method", "pin").set("user", user.as_str());
        let r = call(&d)?;
        let (Some(pk), Some(salt)) = (r.data("pk"), r.data("salt")) else { return fail("pk/salt") };
        let (n, g) = srp::group();
        let b = BigUint::from_bytes_be(pk);
        let a = BigUint::from_bytes_be(&random::<32>());
        let pub_a = g.modpow(&a, &n);
        let x = srp::private_x(salt, &user, pin);
        let u = srp::scrambler(&pub_a, &b);
        let base = (&b + &n * srp::multiplier() - srp::multiplier() * g.modpow(&x, &n)) % &n;
        let s = base.modpow(&(&a + &u * &x), &n);
        let key = srp::session_key(&s);
        let m = srp::proof(&user, salt, &pub_a, &b, &key);
        let mut d = Value::dict();
        d.set("pk", pub_a.to_bytes_be()).set("proof", m.to_vec());
        let r = call(&d)?;
        if r.data("proof") != Some(&srp::sha1(&[&pub_a.to_bytes_be(), &m, &key])[..]) {
            return fail("受信側の証明が合わない");
        }
        let mine = self.key.verifying_key().to_bytes();
        let (epk, tag) = srp::seal_key(&key, &mine, 1);
        let mut d = Value::dict();
        d.set("epk", epk.to_vec()).set("authTag", tag.to_vec());
        let r = self.request("POST", "/pair-setup-pin", PLIST, &bplist::write(&d))?;
        let r = bplist::parse(&r.body).ok_or_else(|| io::Error::other("plist"))?;
        let (Some(epk), Some(tag)) = (r.data("epk"), r.data("authTag")) else { return fail("epk") };
        srp::open_key(&key, epk.try_into().unwrap(), tag.try_into().unwrap(), 2)
            .map(|_| ())
            .ok_or_else(|| io::Error::other("受信側の鍵が読めない"))
    }

    /// 戻り値が偽なら、受信側が登録を求めている。
    pub fn verify(&mut self) -> io::Result<bool> {
        let mine = self.key.verifying_key().to_bytes();
        let r = self.request("POST", "/pair-setup", OCTETS, &mine)?;
        let Ok(server) = <[u8; 32]>::try_from(&r.body[..]) else { return fail("pair-setup") };
        let secret = StaticSecret::from(random::<32>());
        let ecdh = PublicKey::from(&secret).to_bytes();
        let r = self.request("POST", "/pair-verify", OCTETS, &[&[1, 0, 0, 0][..], &ecdh, &mine].concat())?;
        if r.status != 200 {
            return fail(format!("pair-verify {}", r.status));
        }
        if r.body.is_empty() {
            return Ok(false);
        }
        let theirs: [u8; 32] = r.body[..32].try_into().unwrap();
        let shared = secret.diffie_hellman(&PublicKey::from(theirs)).to_bytes();
        let mut c = ctr(&derive16("Pair-Verify-AES-Key", &shared), &derive16("Pair-Verify-AES-IV", &shared));
        let mut sig: [u8; 64] = r.body[32..96].try_into().unwrap();
        apply_ctr(&mut c, &mut sig);
        let vk = VerifyingKey::from_bytes(&server).map_err(io::Error::other)?;
        vk.verify(&[theirs, ecdh].concat(), &sig.into()).map_err(io::Error::other)?;
        let mut sig = self.key.sign(&[ecdh, theirs].concat()).to_bytes();
        apply_ctr(&mut c, &mut sig);
        let r = self.request("POST", "/pair-verify", OCTETS, &[&[0, 0, 0, 0][..], &sig].concat())?;
        if r.status != 200 {
            return fail(format!("pair-verify 2: {}", r.status));
        }
        self.shared = Some(shared);
        Ok(true)
    }

    pub fn fairplay(&mut self, version: u8) -> io::Result<()> {
        let mode = random::<1>()[0] & 3;
        let mut m = fairplay::record(1, 4);
        m[4] = version;
        m.extend_from_slice(&[2, 0, mode, 0xbb]);
        let r = self.request("POST", "/fp-setup", OCTETS, &m)?;
        if r.status != 200 || r.body.len() != 142 {
            return fail(format!("fp-setup 1: {} ({} バイト)", r.status, r.body.len()));
        }
        let mut m = fairplay::record(3, 152);
        m[4] = version;
        m.extend_from_slice(&[mode, 0x8f, 0x1a, 0x9c]);
        if version == 2 {
            let theirs = fairplay::sap_decrypt(mode, r.body[14..142].try_into().unwrap());
            let mut ours = random::<128>();
            (ours[0], ours[1]) = (0, 1);
            m.extend_from_slice(&fairplay::sap_encrypt(mode, &ours));
            m.extend_from_slice(&fairplay::confirmation(&ours, &theirs));
            self.sap = Some((ours, theirs));
        } else {
            m.extend_from_slice(&random::<148>());
        }
        let r = self.request("POST", "/fp-setup", OCTETS, &m)?;
        if r.status != 200 || r.body.len() != 32 || r.body[12..] != m[144..] {
            return fail(format!("fp-setup 2: {}", r.status));
        }
        self.fp = m;
        Ok(())
    }

    /// 1 回目の SETUP。時刻の問い合わせに答えるスレッドも始める。
    pub fn setup(&mut self) -> io::Result<Reply> {
        let ekey = match &self.sap {
            Some((ours, theirs)) => {
                self.aes = random();
                fairplay::wrap_key(ours, theirs, &self.aes)
            }
            None => {
                let e = random::<72>();
                let msg: [u8; 164] = self.fp.clone().try_into().map_err(|_| io::Error::other("fp-setup が済んでいない"))?;
                self.aes = fairplay::playfair(&msg, &e);
                e
            }
        };
        if let Some(s) = &self.shared {
            self.aes = sha512(&[&self.aes, s])[..16].try_into().unwrap();
        }
        let sock = UdpSocket::bind(SocketAddr::new(self.s.local_addr()?.ip(), 0))?;
        sock.set_read_timeout(Some(Duration::from_millis(200)))?;
        let mut d = Value::dict();
        d.set("deviceID", self.device.as_str())
            .set("name", self.name.as_str())
            .set("model", "iPhone17,1")
            .set("osVersion", "27.0")
            .set("ekey", ekey.to_vec())
            .set("eiv", self.iv.to_vec())
            .set("timingProtocol", "NTP")
            .set("timingPort", sock.local_addr()?.port() as u64);
        let stop = self.stop.clone();
        std::thread::spawn(move || {
            let mut b = [0u8; 64];
            while !stop.load(Ordering::Relaxed) {
                let Ok((n, from)) = sock.recv_from(&mut b) else { continue };
                if n != 32 || b[1] != 0xd2 {
                    continue;
                }
                let t2 = wall();
                let mut r = [0u8; 32];
                if QUIET.load(std::sync::atomic::Ordering::Relaxed) {
                    continue;
                }
                r[..4].copy_from_slice(&[0x80, 0xd3, 0, 7]);
                r[8..16].copy_from_slice(&b[24..32]);
                r[16..24].copy_from_slice(&t2.to_be_bytes());
                r[24..32].copy_from_slice(&wall().to_be_bytes());
                let _ = sock.send_to(&r, from);
            }
        });
        self.request("SETUP", "rtsp://127.0.0.1/1", PLIST, &bplist::write(&d))
    }

    fn stream(&mut self, d: Value) -> io::Result<Value> {
        let mut q = Value::dict();
        q.set("streams", vec![d]);
        let r = self.request("SETUP", "rtsp://127.0.0.1/1", PLIST, &bplist::write(&q))?;
        let v = bplist::parse(&r.body).ok_or_else(|| io::Error::other(format!("SETUP 2: {}", r.status)))?;
        v.array("streams").and_then(|a| a.first()).cloned().ok_or_else(|| io::Error::other("streams"))
    }

    pub fn video(&mut self) -> io::Result<Video> {
        let id = u64::from_be_bytes(random());
        let mut d = Value::dict();
        d.set("type", 110u64).set("streamConnectionID", Value::Int(id as i64 as i128));
        let r = self.stream(d)?;
        let Some(port) = r.uint("dataPort") else { return fail("dataPort") };
        let s = TcpStream::connect(SocketAddr::new(self.peer, port as u16))?;
        s.set_nodelay(true)?;
        Ok(Video { s, cipher: video_cipher(&self.aes, id), bytes: 0 })
    }

    pub fn audio(&mut self, ct: u64, spf: u64) -> io::Result<Audio> {
        let ip = self.s.local_addr()?.ip();
        let (data, ctl) = (UdpSocket::bind(SocketAddr::new(ip, 0))?, UdpSocket::bind(SocketAddr::new(ip, 0))?);
        ctl.set_read_timeout(Some(Duration::from_millis(100)))?;
        let mut d = Value::dict();
        d.set("type", 96u64)
            .set("ct", ct)
            .set("spf", spf)
            .set("sr", 44100u64)
            .set("audioFormat", 0x100_0000u64)
            .set("controlPort", ctl.local_addr()?.port() as u64)
            .set("usingScreen", true);
        let r = self.stream(d)?;
        let (Some(dp), Some(cp)) = (r.uint("dataPort"), r.uint("controlPort")) else { return fail("audio ports") };
        Ok(Audio {
            data,
            ctl: Arc::new(ctl),
            to: SocketAddr::new(self.peer, dp as u16),
            ctl_to: SocketAddr::new(self.peer, cp as u16),
            key: self.aes,
            iv: self.iv,
            seq: 65000,
            rtp: 0xffff_0000,
            spf: spf as u32,
            history: Default::default(),
            resent: Default::default(),
            stop: self.stop.clone(),
            started: false,
        })
    }

    pub fn record(&mut self) -> io::Result<()> {
        self.request("RECORD", "rtsp://127.0.0.1/1", "", &[])?;
        self.request("GET_PARAMETER", "rtsp://127.0.0.1/1", "text/parameters", b"volume\r\n")?;
        self.volume(0.0)
    }

    pub fn volume(&mut self, db: f32) -> io::Result<()> {
        let b = format!("volume: {db:.6}\r\n");
        self.request("SET_PARAMETER", "rtsp://127.0.0.1/1", "text/parameters", b.as_bytes()).map(|_| ())
    }

    pub fn feedback(&mut self) -> io::Result<()> {
        self.request("POST", "/feedback", "", &[]).map(|_| ())
    }

    pub fn audio_mode(&mut self) -> io::Result<()> {
        let mut d = Value::dict();
        d.set("audioMode", "default");
        self.request("POST", "/audioMode", PLIST, &bplist::write(&d)).map(|_| ())
    }

    pub fn teardown(&mut self, streams: &[u64]) -> io::Result<()> {
        let mut d = Value::dict();
        if !streams.is_empty() {
            let v: Vec<Value> = streams
                .iter()
                .map(|t| {
                    let mut s = Value::dict();
                    s.set("type", *t);
                    s
                })
                .collect();
            d.set("streams", v);
        }
        self.request("TEARDOWN", "rtsp://127.0.0.1/1", PLIST, &bplist::write(&d)).map(|_| ())
    }

    /// 手順を最後まで進め、映像と音声の送り口を開く。
    pub fn open(&mut self, pin: &mut dyn FnMut() -> Option<String>, fp: u8) -> io::Result<()> {
        self.info()?;
        self.pair(pin)?;
        self.fairplay(fp)?;
        let r = self.setup()?;
        if r.status != 200 {
            return fail(format!("SETUP {}", r.status));
        }
        Ok(())
    }
}

/// Annex B のファイルを、パラメーターセットとフレームに分けたもの。
pub struct Clip {
    pub codec: Codec,
    pub params: Vec<Vec<u8>>,
    /// 各フレームの NAL(長さの欄つき)と、キーフレームかどうか。
    pub frames: Vec<(Vec<u8>, bool)>,
    pub width: u32,
    pub height: u32,
}

impl Clip {
    pub fn load(path: &str) -> io::Result<Clip> {
        let d = std::fs::read(path)?;
        let codec = if path.ends_with("h265") || path.ends_with("hevc") { Codec::H265 } else { Codec::H264 };
        Ok(Clip::parse(&d, codec))
    }

    pub fn parse(d: &[u8], codec: Codec) -> Clip {
        let mut c = Clip { codec, params: vec![], frames: vec![], width: 0, height: 0 };
        for n in split_annexb(d) {
            if n.len() < 3 {
                continue;
            }
            let (param, slice, first, key) = match codec {
                Codec::H264 => {
                    let t = n[0] & 0x1f;
                    (matches!(t, 7 | 8), matches!(t, 1 | 5), n[1] & 0x80 != 0, t == 5)
                }
                Codec::H265 => {
                    let t = n[0] >> 1 & 0x3f;
                    ((32..=34).contains(&t), t < 32, n[2] & 0x80 != 0, (16..=21).contains(&t))
                }
            };
            if param {
                if !c.params.iter().any(|p| p == n) {
                    c.params.push(n.to_vec());
                }
            } else if slice {
                if first || c.frames.is_empty() {
                    c.frames.push((vec![], key));
                }
                let f = c.frames.last_mut().unwrap();
                f.0.extend_from_slice(&(n.len() as u32).to_be_bytes());
                f.0.extend_from_slice(n);
            }
        }
        let info = c.params.iter().find_map(|p| match codec {
            Codec::H264 => receiver_core::bitstream::h264_sps(p),
            Codec::H265 => receiver_core::bitstream::h265_sps(p),
        });
        if let Some(i) = info {
            (c.width, c.height) = (i.width, i.height);
        }
        c
    }

    /// 端末が送る形の設定(avcC、または hvc1 の箱)。
    pub fn config(&self) -> Vec<u8> {
        let put = |o: &mut Vec<u8>, p: &[u8]| {
            o.extend_from_slice(&(p.len() as u16).to_be_bytes());
            o.extend_from_slice(p);
        };
        match self.codec {
            Codec::H264 => {
                let of = |t: u8| self.params.iter().filter(move |p| p[0] & 0x1f == t);
                let sps = of(7).next().unwrap();
                let mut o = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe0 | of(7).count() as u8];
                of(7).for_each(|p| put(&mut o, p));
                o.push(of(8).count() as u8);
                of(8).for_each(|p| put(&mut o, p));
                o
            }
            Codec::H265 => {
                let sps = self.params.iter().find(|p| p[0] >> 1 & 0x3f == 33).unwrap();
                let mut r = vec![1];
                r.extend_from_slice(&sps[3..15]); // profile_tier_level の先頭 12 バイト
                r.extend_from_slice(&[0xf0, 0, 0xfc, 0xfd, 0xf8, 0xf8, 0, 0, 0x0f, 3]);
                for t in 32..=34u8 {
                    let v: Vec<_> = self.params.iter().filter(|p| p[0] >> 1 & 0x3f == t).collect();
                    r.push(0x80 | t);
                    r.extend_from_slice(&(v.len() as u16).to_be_bytes());
                    v.iter().for_each(|p| put(&mut r, p));
                }
                let mut o = (8 + 78 + 8 + r.len() as u32).to_be_bytes().to_vec();
                o.extend_from_slice(b"hvc1");
                o.extend_from_slice(&[0; 78]);
                o.extend_from_slice(&(8 + r.len() as u32).to_be_bytes());
                o.extend_from_slice(b"hvcC");
                o.extend_from_slice(&r);
                o
            }
        }
    }
}

pub struct Video {
    pub s: TcpStream,
    cipher: Ctr,
    pub bytes: u64,
}

impl Video {
    pub fn packet(&mut self, kind: u8, sub: u8, option: u8, size: (f32, f32), at: u64, body: &[u8]) -> io::Result<()> {
        let mut h = [0u8; 128];
        h[..4].copy_from_slice(&(body.len() as u32).to_le_bytes());
        (h[4], h[5], h[6]) = (kind, sub, option);
        h[8..16].copy_from_slice(&ns_to_fixed(at).to_le_bytes());
        for (i, v) in [(16, size.0), (20, size.1), (40, size.0), (44, size.1), (56, size.0), (60, size.1)] {
            h[i..i + 4].copy_from_slice(&v.to_le_bytes());
        }
        self.bytes += 128 + body.len() as u64;
        self.s.write_all(&[&h[..], body].concat())
    }
    pub fn config(&mut self, c: &Clip, orientation: u8) -> io::Result<()> {
        self.packet(1, orientation, 0x16, (c.width as f32, c.height as f32), uptime(), &c.config())
    }
    pub fn frame(&mut self, f: &(Vec<u8>, bool), at: u64) -> io::Result<()> {
        let mut b = f.0.clone();
        apply_ctr(&mut self.cipher, &mut b);
        self.packet(0, if f.1 { 0x10 } else { 0 }, 0, (0.0, 0.0), at, &b)
    }
}

pub struct Audio {
    data: UdpSocket,
    ctl: Arc<UdpSocket>,
    to: SocketAddr,
    ctl_to: SocketAddr,
    key: [u8; 16],
    iv: [u8; 16],
    seq: u16,
    rtp: u32,
    spf: u32,
    history: Arc<std::sync::Mutex<Vec<(u16, Vec<u8>)>>>,
    pub resent: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    started: bool,
}

impl Audio {
    /// 欠けの再送要求に応える。
    pub fn answer_resends(&mut self) {
        let (ctl, h, to, stop, n) =
            (self.ctl.clone(), self.history.clone(), self.ctl_to, self.stop.clone(), self.resent.clone());
        std::thread::spawn(move || {
            let mut b = [0u8; 64];
            while !stop.load(Ordering::Relaxed) {
                let Ok((8, _)) = ctl.recv_from(&mut b) else { continue };
                if b[1] != 0xd5 {
                    continue;
                }
                let (first, count) = (u16::from_be_bytes([b[4], b[5]]), u16::from_be_bytes([b[6], b[7]]));
                for (s, p) in h.lock().unwrap().iter().filter(|p| p.0.wrapping_sub(first) < count) {
                    let _ = ctl.send_to(&[&[0x80, 0xd6, 0, 1][..], p].concat(), to);
                    n.fetch_add(1, Ordering::Relaxed);
                    let _ = s;
                }
            }
        });
    }
    pub fn sync(&mut self, at: u64) -> io::Result<()> {
        let mut b = [0u8; 20];
        b[..4].copy_from_slice(&[if self.started { 0x80 } else { 0x90 }, 0xd4, 0, 4]);
        b[4..8].copy_from_slice(&self.rtp.to_be_bytes());
        b[8..16].copy_from_slice(&ns_to_fixed(at).wrapping_add(EPOCH_1900 << 32).to_be_bytes());
        b[16..20].copy_from_slice(&self.rtp.to_be_bytes());
        self.started = true;
        self.ctl.send_to(&b, self.ctl_to).map(|_| ())
    }
    /// 番号と時刻を選び直す。端末が作り直したときの飛びや戻りを模す。
    pub fn place(&mut self, seq: u16, rtp: u32) {
        (self.seq, self.rtp) = (seq, rtp);
    }
    /// 中身のない印だけのパケット。
    pub fn make_empty(&mut self) -> Vec<u8> {
        let mut p = vec![0x80, 0x60];
        p.extend_from_slice(&self.seq.to_be_bytes());
        p.extend_from_slice(&self.rtp.to_be_bytes());
        p.extend_from_slice(&[0, 0, 0, 0, 0x00, 0x68, 0x34, 0x00]);
        self.seq = self.seq.wrapping_add(1);
        self.rtp = self.rtp.wrapping_add(self.spf);
        p
    }
    /// 1 フレーム分のパケットを作る。送るかどうかは呼び出し側が決める。
    pub fn make(&mut self, unit: &[u8]) -> Vec<u8> {
        let mut b = unit.to_vec();
        audio_encrypt(&self.key, &self.iv, &mut b);
        let mut p = vec![0x80, 0x60];
        p.extend_from_slice(&self.seq.to_be_bytes());
        p.extend_from_slice(&self.rtp.to_be_bytes());
        p.extend_from_slice(&[0; 4]);
        p.extend_from_slice(&b);
        let mut h = self.history.lock().unwrap();
        h.push((self.seq, p.clone()));
        if h.len() > 256 {
            h.remove(0);
        }
        self.seq = self.seq.wrapping_add(1);
        self.rtp = self.rtp.wrapping_add(self.spf);
        p
    }
    pub fn send(&self, p: &[u8]) -> io::Result<()> {
        self.data.send_to(p, self.to).map(|_| ())
    }
}

/// `u32` の長さと中身が並ぶファイルを分ける。
pub fn units(d: &[u8]) -> Vec<Vec<u8>> {
    let (mut v, mut p) = (vec![], 0);
    while let Some(n) = d.get(p..p + 4) {
        let n = u32::from_be_bytes(n.try_into().unwrap()) as usize;
        let Some(u) = d.get(p + 4..p + 4 + n) else { break };
        v.push(u.to_vec());
        p += 4 + n;
    }
    v
}

/// 受信側が名乗る版。手順の確認に使う。
pub fn server_version() -> &'static str {
    airplay::SOURCE_VERSION
}
