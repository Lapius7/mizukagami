//! 受信側を LAN に知らせる小さな mDNS 応答。選んだアダプターごとに、その IPv4 だけを広告する。

use crate::airplay::{encode_txt, Profile};
use crate::crypto::random;
use crate::net::peer_no;
use socket2::{Domain, Protocol, Socket, Type};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const PORT: u16 = 5353;
const TTL_HOST: u32 = 120;
const TTL_OTHER: u32 = 4500;

const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const AAAA: u16 = 28;
const SRV: u16 = 33;
const NSEC: u16 = 47;
const ANY: u16 = 255;

type Name = Vec<Vec<u8>>;

fn name(parts: &[&str]) -> Name {
    parts.iter().map(|p| p.as_bytes()[..p.len().min(63)].to_vec()).collect()
}
fn same(a: &Name, b: &Name) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

#[derive(Debug, Clone)]
struct Record {
    name: Name,
    kind: u16,
    ttl: u32,
    data: Vec<u8>,
}

fn put_name(out: &mut Vec<u8>, n: &Name) {
    for l in n {
        out.push(l.len() as u8);
        out.extend_from_slice(l);
    }
    out.push(0);
}

/// 圧縮つきの名前を読む。後戻りだけを許し、回数を限る。
fn read_name(d: &[u8], at: &mut usize) -> Option<Name> {
    let (mut p, mut end, mut jumps, mut total) = (*at, None, 0, 0);
    let mut n = vec![];
    loop {
        let l = *d.get(p)? as usize;
        match l {
            0 => {
                *at = end.unwrap_or(p + 1);
                return Some(n);
            }
            1..=63 => {
                n.push(d.get(p + 1..p + 1 + l)?.to_vec());
                total += l + 1;
                p += 1 + l;
                if total > 255 {
                    return None;
                }
            }
            _ if l & 0xc0 == 0xc0 => {
                let to = (l & 0x3f) << 8 | *d.get(p + 1)? as usize;
                end.get_or_insert(p + 2);
                jumps += 1;
                if to >= p || jumps > 16 {
                    return None;
                }
                p = to;
            }
            _ => return None,
        }
    }
}

struct Question {
    name: Name,
    kind: u16,
    unicast: bool,
}

struct Message {
    id: u16,
    response: bool,
    questions: Vec<Question>,
    answers: Vec<Record>,
}

fn parse(d: &[u8]) -> Option<Message> {
    let u = |i: usize| d.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let mut m = Message { id: u(0)?, response: u(2)? & 0x8000 != 0, questions: vec![], answers: vec![] };
    let (qd, rr) = (u(4)?, u(6)? as u32 + u(8)? as u32 + u(10)? as u32);
    let mut p = 12;
    for _ in 0..qd.min(64) {
        let name = read_name(d, &mut p)?;
        m.questions.push(Question { name, kind: u(p)?, unicast: u(p + 2)? & 0x8000 != 0 });
        p += 4;
    }
    for _ in 0..rr.min(256) {
        // 途中で切れていても、読めたところまでを使う
        let Some(name) = read_name(d, &mut p) else { break };
        let (Some(kind), Some(ttl), Some(len)) = (u(p), d.get(p + 4..p + 8), u(p + 8)) else { break };
        let at = p + 10;
        let Some(raw) = d.get(at..at + len as usize) else { break };
        let data = match kind {
            PTR => {
                let mut q = at;
                let Some(n) = read_name(d, &mut q) else { break };
                let mut b = vec![];
                put_name(&mut b, &n);
                b
            }
            SRV if len > 6 => {
                let mut q = at + 6;
                let Some(n) = read_name(d, &mut q) else { break };
                let mut b = raw[..6].to_vec();
                put_name(&mut b, &n);
                b
            }
            _ => raw.to_vec(),
        };
        p = at + len as usize;
        m.answers.push(Record { name, kind, ttl: u32::from_be_bytes(ttl.try_into().unwrap()), data });
    }
    Some(m)
}

fn response(id: u16, question: Option<&Question>, answers: &[Record], extra: &[Record], legacy: bool) -> Vec<u8> {
    let mut b = vec![];
    for v in [id, 0x8400, question.is_some() as u16, answers.len() as u16, 0, extra.len() as u16] {
        b.extend_from_slice(&v.to_be_bytes());
    }
    if let Some(q) = question {
        put_name(&mut b, &q.name);
        b.extend_from_slice(&q.kind.to_be_bytes());
        b.extend_from_slice(&1u16.to_be_bytes());
    }
    for r in answers.iter().chain(extra) {
        put_name(&mut b, &r.name);
        b.extend_from_slice(&r.kind.to_be_bytes());
        let unique = r.kind != PTR && !legacy;
        b.extend_from_slice(&(if unique { 0x8001u16 } else { 1 }).to_be_bytes());
        let ttl = if legacy { r.ttl.min(10) } else { r.ttl };
        b.extend_from_slice(&ttl.to_be_bytes());
        b.extend_from_slice(&(r.data.len() as u16).to_be_bytes());
        b.extend_from_slice(&r.data);
    }
    b
}

fn query(names: &[(Name, u16)]) -> Vec<u8> {
    let mut b = vec![0, 0, 0, 0, 0, names.len() as u8, 0, 0, 0, 0, 0, 0];
    for (n, k) in names {
        put_name(&mut b, n);
        b.extend_from_slice(&k.to_be_bytes());
        b.extend_from_slice(&1u16.to_be_bytes());
    }
    b
}

fn records(p: &Profile, host: &str, port: u16, ip: Ipv4Addr) -> Vec<Record> {
    let h = name(&[host, "local"]);
    let mut v = vec![Record { name: h.clone(), kind: A, ttl: TTL_HOST, data: ip.octets().to_vec() }];
    // IPv6 の番地はないと言い切る。黙っていると、端末は返事を待つ
    let mut none = vec![];
    put_name(&mut none, &h);
    none.extend_from_slice(&[0, 1, 0x40]); // A だけがある
    v.push(Record { name: h.clone(), kind: NSEC, ttl: TTL_HOST, data: none });
    let mut enc = |ty: &str, inst: &str, txt: Vec<u8>| {
        let service = name(&[ty, "_tcp", "local"]);
        let full = name(&[inst, ty, "_tcp", "local"]);
        let (mut target, mut srv, mut kind) = (vec![], vec![0, 0, 0, 0], vec![]);
        put_name(&mut target, &full);
        srv.extend_from_slice(&port.to_be_bytes());
        put_name(&mut srv, &h);
        put_name(&mut kind, &service);
        let all = name(&["_services", "_dns-sd", "_udp", "local"]);
        v.push(Record { name: service, kind: PTR, ttl: TTL_OTHER, data: target });
        v.push(Record { name: full.clone(), kind: SRV, ttl: TTL_HOST, data: srv });
        v.push(Record { name: full, kind: TXT, ttl: TTL_OTHER, data: txt });
        v.push(Record { name: all, kind: PTR, ttl: TTL_OTHER, data: kind });
    };
    enc("_airplay", &p.name, encode_txt(&p.txt_airplay()));
    enc("_raop", &p.raop_instance(), encode_txt(&p.txt_raop()));
    v
}

/// 問い合わせに合う記録と、続けて要るはずの記録。
fn answer(all: &[Record], q: &Question, known: &[Record]) -> (Vec<Record>, Vec<Record>) {
    let hit: Vec<Record> = all
        .iter()
        .filter(|r| (q.kind == ANY || q.kind == r.kind || q.kind == AAAA && r.kind == NSEC) && same(&r.name, &q.name))
        .filter(|r| !known.iter().any(|k| k.kind == r.kind && k.data == r.data && same(&k.name, &r.name) && k.ttl > r.ttl / 2))
        .cloned()
        .collect();
    let mut extra: Vec<Record> = vec![];
    for r in &hit {
        let more = |x: &&Record| match r.kind {
            PTR => {
                let mut n = vec![];
                put_name(&mut n, &x.name);
                (matches!(x.kind, SRV | TXT) && n == r.data) || matches!(x.kind, A | NSEC)
            }
            SRV => matches!(x.kind, A | NSEC),
            A => x.kind == NSEC,
            _ => false,
        };
        for x in all.iter().filter(more) {
            if !hit.iter().chain(&extra).any(|e| e.kind == x.kind && same(&e.name, &x.name)) {
                extra.push(x.clone());
            }
        }
    }
    (hit, extra)
}

/// 探されているか、実際に何と名乗っているか。つながらないときの手がかりにする。
#[derive(Default)]
pub struct Status {
    pub name: Mutex<String>,
    /// ほかの機器から届いた問い合わせの数。
    pub heard: AtomicU32,
    /// そのうち、この受信側を探していた数。
    pub asked: AtomicU32,
    /// 最後に探された時刻(`now_ns`)。0 はまだ。
    pub last: AtomicU64,
}

/// 記録の書き先。番地と名前は渡さない。
pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

pub struct Mdns {
    pub status: Arc<Status>,
    stop: Arc<AtomicBool>,
    changed: Arc<AtomicU32>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

fn open(ip: Ipv4Addr) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    // OS や他のソフトの mDNS と同じポートを分け合う
    s.set_reuse_address(true)?;
    // Linux は個別のアドレスに結ぶとマルチキャストを受け取れない。Windows では受け取れる
    #[cfg(unix)]
    {
        s.set_reuse_port(true)?;
        s.bind(&SocketAddr::from((GROUP, PORT)).into())?;
    }
    #[cfg(not(unix))]
    s.bind(&SocketAddr::from((ip, PORT)).into())?;
    s.join_multicast_v4(&GROUP, &ip)?;
    s.set_multicast_if_v4(&ip)?;
    s.set_multicast_ttl_v4(255)?;
    s.set_multicast_loop_v4(true)?;
    s.set_read_timeout(Some(Duration::from_millis(200)))?;
    Ok(s.into())
}

impl Mdns {
    pub fn start(ips: &[Ipv4Addr], port: u16, profile: Arc<RwLock<Profile>>, log: Log) -> io::Result<Mdns> {
        let (stop, changed) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU32::new(0)));
        let status = Arc::new(Status::default());
        let mut threads = vec![];
        let host = format!("{}-{}", crate::brand::ID, random::<4>().map(|b| format!("{b:02x}")).concat());
        let mut last = io::Error::from(io::ErrorKind::AddrNotAvailable);
        for ip in ips {
            match open(*ip) {
                Ok(s) => {
                    let (ip, stop, changed, profile, host) = (*ip, stop.clone(), changed.clone(), profile.clone(), host.clone());
                    let (st, log) = (status.clone(), log.clone());
                    threads.push(std::thread::spawn(move || run(s, ip, port, &host, &profile, &stop, &changed, &st, &log)));
                }
                Err(e) => last = e,
            }
        }
        if threads.is_empty() {
            return Err(last);
        }
        Ok(Mdns { status, stop, changed, threads: Mutex::new(threads) })
    }
    /// 名前や機能を変えた後に呼ぶ。古い名前を取り下げ、新しい名前を知らせる。
    pub fn refresh(&self) {
        self.changed.fetch_add(1, Ordering::Release);
    }
}

impl Drop for Mdns {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for t in self.threads.get_mut().unwrap().drain(..) {
            let _ = t.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run(s: UdpSocket, ip: Ipv4Addr, port: u16, host: &str, profile: &RwLock<Profile>, stop: &AtomicBool, changed: &AtomicU32, status: &Status, log: &Log) {
    let group = SocketAddr::V4(SocketAddrV4::new(GROUP, PORT));
    let mut b = [0u8; 9000];
    let goodbye = |all: &[Record]| {
        let gone: Vec<Record> =
            all.iter().filter(|r| r.name[0] != b"_services").map(|r| Record { ttl: 0, ..r.clone() }).collect();
        let _ = s.send_to(&response(0, None, &gone, &[], false), group);
    };
    'restart: while !stop.load(Ordering::Acquire) {
        let gen = changed.load(Ordering::Acquire);
        let mut p = profile.read().unwrap().clone();
        let base = p.name.clone();
        let mut suffix = 1;
        // 同じ名前の受信側がいないかを確かめてから名乗る
        let mut probes = 0;
        let mut all = records(&p, host, port, ip);
        while probes < 3 {
            let mine = |all: &[Record]| all.iter().filter(|r| r.kind == SRV).cloned().collect::<Vec<_>>();
            let q: Vec<_> = mine(&all).into_iter().map(|r| (r.name, ANY)).collect();
            let _ = s.send_to(&query(&q), group);
            probes += 1;
            let until = Instant::now() + Duration::from_millis(250);
            while Instant::now() < until {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                let Ok((n, _)) = s.recv_from(&mut b) else { continue };
                let Some(m) = parse(&b[..n]).filter(|m| m.response) else { continue };
                let srv = mine(&all);
                let clash = m.answers.iter().any(|a| a.kind == SRV && a.ttl > 0 && srv.iter().any(|r| same(&r.name, &a.name) && r.data != a.data));
                if clash {
                    log("mdns: another receiver has the same name");
                }
                if clash && suffix < 20 {
                    suffix += 1;
                    p.name = format!("{base} ({suffix})");
                    all = records(&p, host, port, ip);
                    probes = 0;
                    break;
                }
            }
        }
        *status.name.lock().unwrap() = p.name.clone();
        // 起動直後の知らせは、無線では取りこぼされることがある。間を空けて繰り返す
        let mut due = vec![0u64, 1000, 3000, 7000, 15000];
        let mut lines = Lines::default();
        let start = Instant::now();
        loop {
            if stop.load(Ordering::Acquire) {
                goodbye(&all);
                return;
            }
            if changed.load(Ordering::Acquire) != gen {
                goodbye(&all);
                continue 'restart;
            }
            let now = start.elapsed().as_millis() as u64;
            if let Some(i) = due.iter().position(|t| now >= *t) {
                due.remove(i);
                let mut sent = vec![];
                for m in messages(&all) {
                    sent.push(match s.send_to(&m, group) {
                        Ok(n) => n.to_string(),
                        Err(e) => format!("{:?}", e.kind()),
                    });
                }
                if now < 60_000 || lines.quiet(0) {
                    log(&format!("mdns: announced, bytes {}", sent.join("+")));
                }
                // 番地の有効期限(2 分)が切れる前に知らせ直す
                if due.is_empty() {
                    due.push(now + 60_000);
                }
            }
            let (n, from) = match s.recv_from(&mut b) {
                Ok(v) => v,
                Err(e) if crate::net::is_timeout(&e) => continue,
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            let Some(m) = parse(&b[..n]).filter(|m| !m.response) else { continue };
            if !matches!(from.ip(), IpAddr::V4(_)) {
                continue;
            }
            let other = from.ip() != IpAddr::V4(ip);
            status.heard.fetch_add(other as u32, Ordering::Relaxed);
            let legacy = from.port() != PORT;
            let (mut hits, mut extra): (Vec<Record>, Vec<Record>) = (vec![], vec![]);
            let mut unicast = legacy;
            let mut kinds: Vec<String> = vec![];
            for q in &m.questions {
                // 自分に関わる問い合わせは、答えを省いたときも種類を残す
                if all.iter().any(|r| same(&r.name, &q.name) && r.name[0] != b"_services") {
                    let of = if q.name[0].starts_with(b"_") { String::from_utf8_lossy(&q.name[0]).into_owned() } else if q.name.len() > 2 { "service".into() } else { "host".into() };
                    kinds.push(format!("{of}/{}{}", kind_name(q.kind), if q.unicast { "?" } else { "" }));
                }
                let (h, e) = answer(&all, q, &m.answers);
                unicast |= q.unicast && !h.is_empty();
                hits.extend(h.into_iter().filter(|r| !hits.iter().any(|x| x.kind == r.kind && x.data == r.data && same(&x.name, &r.name))).collect::<Vec<_>>());
                extra.extend(e);
            }
            let tell = |lines: &mut Lines, what: &str| {
                if !kinds.is_empty() && lines.quiet(1 + peer_no(from.ip())) {
                    log(&format!("mdns: peer {} asked {}, {what}", if other { peer_no(from.ip()).to_string() } else { "self".into() }, kinds.join(" ")));
                }
            };
            if hits.is_empty() {
                tell(&mut lines, "already knows");
                continue;
            }
            status.asked.fetch_add(other as u32, Ordering::Relaxed);
            let mut seen: Vec<Record> = vec![];
            for e in extra {
                if !hits.iter().chain(&seen).any(|x| x.kind == e.kind && same(&x.name, &e.name)) {
                    seen.push(e);
                }
            }
            let mut how = String::new();
            let mut send = |to: SocketAddr, name: &str, b: Vec<u8>| {
                let r = s.send_to(&b, to);
                how += &r.map_or_else(|e| format!(" {name} failed {:?}", e.kind()), |n| format!(" {name} {n} bytes"));
            };
            if unicast {
                let q = if legacy { m.questions.first() } else { None };
                send(from, "direct", response(m.id, q, &hits, &seen, legacy));
            }
            if !legacy {
                send(group, "group", response(0, None, &hits, &seen, false));
                // 無線の一斉送信は届いたかを確かめられない。1 秒あけて、もう一度だけ知らせる
                let again = start.elapsed().as_millis() as u64 + 1100;
                if other && !due.iter().any(|t| *t <= again) {
                    due.push(again);
                }
            }
            tell(&mut lines, &format!("answered{how}"));
            if other && !kinds.is_empty() {
                status.last.store(crate::clock::now_ns(), Ordering::Relaxed);
            }
        }
    }
}

/// 同じ相手の問い合わせで、記録を埋めない。はじめの 40 行は残し、その後は 10 秒に 1 行にする。
#[derive(Default)]
struct Lines {
    seen: std::collections::HashMap<usize, (u32, Option<Instant>)>,
}

impl Lines {
    fn quiet(&mut self, k: usize) -> bool {
        let e = self.seen.entry(k).or_default();
        if e.0 >= 40 && e.1.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
            return false;
        }
        *e = (e.0 + 1, Some(Instant::now()));
        true
    }
}

fn kind_name(k: u16) -> String {
    match k {
        A => "A".into(),
        AAAA => "AAAA".into(),
        PTR => "PTR".into(),
        SRV => "SRV".into(),
        TXT => "TXT".into(),
        ANY => "ANY".into(),
        n => n.to_string(),
    }
}

/// 知らせる記録を、分割されずに届く大きさのパケットに分ける。分割されると、無線で欠けやすい。
fn messages(all: &[Record]) -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = vec![];
    let mut from = 0;
    for i in 1..=all.len() {
        if i == all.len() || response(0, None, &all[from..=i], &[], false).len() > 1300 {
            v.push(response(0, None, &all[from..i], &[], false));
            from = i;
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Profile {
        Profile {
            name: "Test 受信".into(),
            device_id: [2, 1, 2, 3, 4, 5],
            pi: "x".into(),
            public_key: [7; 32],
            pin: true,
            hevc: true,
            trial: String::new(),
            width: 1920,
            height: 1080,
            fps: 60,
        }
    }

    #[test]
    fn ptr_brings_everything() {
        let all = records(&profile(), "h", 7000, Ipv4Addr::LOCALHOST);
        let q = Question { name: name(&["_AirPlay", "_tcp", "local"]), kind: PTR, unicast: false };
        let (hit, extra) = answer(&all, &q, &[]);
        assert_eq!((hit.len(), extra.len()), (1, 4));
        let (none, _) = answer(&all, &q, &hit);
        assert!(none.is_empty());
        let m = parse(&response(5, None, &hit, &extra, false)).unwrap();
        assert!(m.response && m.answers.len() == 5 && m.answers[0].data == hit[0].data);
    }

    #[test]
    fn packets_are_never_fragmented() {
        // いちばん長い名前でも、1 つのパケットに収まる
        let p = Profile { name: "あ".repeat(15), pi: "0".repeat(36), hevc: true, ..profile() };
        let all = records(&p, "mizukagami-01234567", 65535, Ipv4Addr::LOCALHOST);
        let m = messages(&all);
        assert!(m.iter().all(|b| b.len() <= 1300), "{:?}", m.iter().map(Vec::len).collect::<Vec<_>>());
        assert_eq!(m.iter().map(|b| parse(b).unwrap().answers.len()).sum::<usize>(), all.len());
        for ty in ["_airplay", "_raop"] {
            let q = Question { name: name(&[ty, "_tcp", "local"]), kind: PTR, unicast: true };
            let (hit, extra) = answer(&all, &q, &[]);
            let n = response(0, None, &hit, &extra, false).len();
            println!("{ty} {n} bytes");
            assert!(n <= 1400);
        }
    }

    #[test]
    fn asking_for_ipv6_gets_a_clear_no() {
        let all = records(&profile(), "h", 7000, Ipv4Addr::LOCALHOST);
        let (hit, _) = answer(&all, &Question { name: name(&["H", "local"]), kind: AAAA, unicast: false }, &[]);
        assert_eq!((hit.len(), hit[0].kind), (1, NSEC));
        assert!(hit[0].data.ends_with(&[0, 1, 0x40]));
        let (hit, extra) = answer(&all, &Question { name: name(&["h", "local"]), kind: A, unicast: false }, &[]);
        assert_eq!((hit[0].kind, extra[0].kind), (A, NSEC));
    }

    #[test]
    fn broken_packets_never_panic() {
        let all = records(&profile(), "h", 7000, Ipv4Addr::LOCALHOST);
        let ok = response(5, None, &all, &[], false);
        let mut r = 3u32;
        for i in 0..200_000usize {
            let mut b = ok[..12 + i % (ok.len() - 12)].to_vec();
            for _ in 0..3 {
                r = r.wrapping_mul(1664525).wrapping_add(1013904223);
                let k = (r >> 8) as usize % b.len();
                b[k] = if r & 64 == 0 { 0xc0 } else { r as u8 };
            }
            let _ = parse(&b);
        }
        // 自分自身を指す圧縮
        assert!(parse(&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0xc0, 12, 0, 1, 0, 1]).is_none());
    }
}
