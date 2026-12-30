//! RTSP/1.0 と HTTP/1.1 の要求の読み取りと応答の組み立て。

use crate::net::is_timeout;
use std::io::{self, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const MAX_HEAD: usize = 16 * 1024;
/// 曲の画像が本文で届くことがあるため、少し大きめに受ける。
const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_HEADERS: usize = 40;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub protocol: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, k: &str) -> Option<&str> {
        self.headers.iter().find(|h| h.0.eq_ignore_ascii_case(k)).map(|h| h.1.as_str())
    }
}

/// 見出し部分を解析する。戻り値は要求と本文の長さ。
pub fn parse_head(head: &[u8]) -> Option<(Request, usize)> {
    let text = std::str::from_utf8(head).ok()?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let mut r = Request {
        method: first.next()?.to_string(),
        url: first.next()?.to_string(),
        protocol: first.next()?.to_string(),
        ..Default::default()
    };
    if first.next().is_some() || r.method.is_empty() || !(r.protocol == "RTSP/1.0" || r.protocol == "HTTP/1.1") {
        return None;
    }
    for l in lines.filter(|l| !l.is_empty()) {
        let (k, v) = l.split_once(':')?;
        if r.headers.len() >= MAX_HEADERS {
            return None;
        }
        r.headers.push((k.trim().to_string(), v.trim().to_string()));
    }
    let len = match r.header("Content-Length") {
        Some(v) => v.parse::<usize>().ok().filter(|n| *n <= MAX_BODY)?,
        None => 0,
    };
    Some((r, len))
}

pub struct Conn {
    pub stream: TcpStream,
    buf: Vec<u8>,
}

impl Conn {
    pub fn new(stream: TcpStream) -> Self {
        Conn { stream, buf: Vec::new() }
    }

    /// 次の要求を読む。`Ok(None)` は正常な終わり。`idle` の間なにも届かなければ失敗にする。
    pub fn read(&mut self, stop: &AtomicBool, idle: Duration) -> io::Result<Option<Request>> {
        let start = Instant::now();
        let mut tmp = [0u8; 16384];
        let bad = || io::Error::from(ErrorKind::InvalidData);
        let mut need: Option<(Request, usize, usize)> = None;
        loop {
            if need.is_none() {
                if let Some(p) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let (r, n) = parse_head(&self.buf[..p]).ok_or_else(bad)?;
                    need = Some((r, p + 4, n));
                } else if self.buf.len() > MAX_HEAD {
                    return Err(bad());
                }
            }
            if let Some((_, h, n)) = &need {
                if self.buf.len() >= h + n {
                    let (mut r, h, n) = need.unwrap();
                    r.body = self.buf[h..h + n].to_vec();
                    self.buf.drain(..h + n);
                    return Ok(Some(r));
                }
            }
            if stop.load(Ordering::Relaxed) {
                return Ok(None);
            }
            match self.stream.read(&mut tmp) {
                Ok(0) => return if self.buf.is_empty() { Ok(None) } else { Err(ErrorKind::UnexpectedEof.into()) },
                Ok(k) => self.buf.extend_from_slice(&tmp[..k]),
                Err(e) if is_timeout(&e) => {
                    if start.elapsed() > idle {
                        return Err(ErrorKind::TimedOut.into());
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }

    pub fn write(&mut self, r: &Response) -> io::Result<()> {
        self.stream.write_all(&r.encode())
    }
}

pub struct Response {
    pub protocol: String,
    pub status: (u16, &'static str),
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    pub close: bool,
}

impl Response {
    pub fn status(&mut self, code: u16, text: &'static str) {
        self.status = (code, text);
        self.body.clear();
    }
    pub fn plist(&mut self, v: &crate::bplist::Value) {
        self.headers.push(("Content-Type", "application/x-apple-binary-plist".into()));
        self.body = crate::bplist::write(v);
    }
    pub fn octets(&mut self, b: Vec<u8>) {
        self.headers.push(("Content-Type", "application/octet-stream".into()));
        self.body = b;
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut s = format!("{} {} {}\r\n", self.protocol, self.status.0, self.status.1);
        for (k, v) in &self.headers {
            s += &format!("{k}: {v}\r\n");
        }
        // UxPlay と同じく、本文も Content-Type もない応答には長さを書かない
        if !self.body.is_empty() || self.headers.iter().any(|h| h.0 == "Content-Type") {
            s += &format!("Content-Length: {}\r\n", self.body.len());
        }
        s += "\r\n";
        [s.as_bytes(), &self.body].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn head() {
        let (r, n) = parse_head(b"POST /fp-setup RTSP/1.0\r\nCSeq: 3\r\nContent-Length: 16\r\n").unwrap();
        assert_eq!((r.method.as_str(), r.header("cseq"), n), ("POST", Some("3"), 16));
        assert!(parse_head(b"POST /x RTSP/1.0\r\nContent-Length: 99999999999\r\n").is_none());
        assert!(parse_head(b"POST /x RTSP/1.0\r\nContent-Length: -1\r\n").is_none());
        assert!(parse_head(b"\xff\xfe\r\n").is_none());
        assert!(parse_head(b"GET / HTTP/9\r\n").is_none());
    }
}
