//! ソケットの小さな補助。

use std::io::{self, ErrorKind, Read};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 読み取りの待ち時間。停止の指示にこの間隔で気づく。
pub const POLL: Duration = Duration::from_millis(250);

pub fn is_timeout(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted)
}

pub fn ipv4(a: IpAddr) -> Option<Ipv4Addr> {
    match a {
        IpAddr::V4(v) => Some(v),
        IpAddr::V6(v) => v.to_ipv4_mapped(),
    }
}

/// `buf` を満たすまで読む。`Ok(false)` は最初の 1 バイトの前に相手が閉じたか、停止の指示。
/// 途中まで届いて `stall` の間進まなければ失敗にする。
pub fn read_full(s: &mut TcpStream, buf: &mut [u8], stop: &AtomicBool, stall: Duration) -> io::Result<bool> {
    let mut n = 0;
    let mut last = Instant::now();
    while n < buf.len() {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        match s.read(&mut buf[n..]) {
            Ok(0) if n == 0 => return Ok(false),
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(k) => {
                n += k;
                last = Instant::now();
            }
            Err(e) if is_timeout(&e) => {
                if n > 0 && last.elapsed() > stall {
                    return Err(ErrorKind::TimedOut.into());
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

/// 記録に番地を書かずに、同じ相手かどうかだけを追えるようにする番号。
pub fn peer_no(ip: IpAddr) -> usize {
    static SEEN: std::sync::Mutex<Vec<IpAddr>> = std::sync::Mutex::new(vec![]);
    let mut v = SEEN.lock().unwrap();
    match v.iter().position(|x| *x == ip) {
        Some(i) => i + 1,
        None if v.len() < 200 => {
            v.push(ip);
            v.len()
        }
        None => 0,
    }
}

pub fn udp(local: IpAddr) -> io::Result<UdpSocket> {
    let s = UdpSocket::bind(SocketAddr::new(local, 0))?;
    s.set_read_timeout(Some(POLL))?;
    Ok(s)
}

/// 相手の IP からの接続だけを、期限つきで待つ。
pub fn accept_from(l: &TcpListener, peer: IpAddr, stop: &AtomicBool, limit: Duration) -> io::Result<TcpStream> {
    l.set_nonblocking(true)?;
    let t = Instant::now();
    loop {
        match l.accept() {
            Ok((s, a)) if a.ip() == peer => {
                s.set_nonblocking(false)?;
                return Ok(s);
            }
            Ok(_) => {}
            Err(e) if is_timeout(&e) => {
                if stop.load(Ordering::Relaxed) || t.elapsed() > limit {
                    return Err(ErrorKind::TimedOut.into());
                }
                std::thread::sleep(Duration::from_millis(3));
            }
            Err(e) => return Err(e),
        }
    }
}
