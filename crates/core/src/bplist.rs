//! Apple binary plist の読み書き。入力は信頼しないので、個数・深さ・大きさに上限を置く。

use std::collections::BTreeMap;

const MAX_OBJECTS: usize = 4096;
const MAX_DEPTH: usize = 16;
/// 参照を使い回した入力で展開量が膨らむのを防ぐ。
const MAX_VISITS: usize = 16384;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i128),
    Real(f64),
    Str(String),
    Data(Vec<u8>),
    Array(Vec<Value>),
    Dict(BTreeMap<String, Value>),
}

impl Value {
    /// 調査用の要約。値は、個人や端末を特定しない項目だけを出す。
    pub fn outline(&self) -> String {
        const OPEN: &[&str] = &[
            "type", "ct", "spf", "sr", "ch", "audioFormat", "latencyMin", "latencyMax", "redundantAudio", "isMedia", "usingScreen",
            "supportsDynamicStreamID", "et", "timingProtocol", "isScreenMirroringSession", "osVersion", "osBuildVersion", "model",
            "sourceVersion", "isMultiSelectAirPlay", "audioMode", "timestampInfo",
        ];
        match self {
            Value::Dict(d) => {
                let v: Vec<String> = d
                    .iter()
                    .take(60)
                    .map(|(k, v)| {
                        let k: String = k.chars().filter(|c| c.is_ascii_alphanumeric()).take(40).collect();
                        match v {
                            Value::Dict(_) | Value::Array(_) => format!("{k}={}", v.outline()),
                            _ if !OPEN.contains(&k.as_str()) => k,
                            Value::Int(i) => format!("{k}={i}"),
                            Value::Bool(b) => format!("{k}={b}"),
                            Value::Str(s) => format!("{k}={}", s.chars().filter(|c| c.is_ascii_graphic()).take(24).collect::<String>()),
                            _ => k,
                        }
                    })
                    .collect();
                format!("{{{}}}", v.join(" "))
            }
            Value::Array(a) => format!("[{}]", a.iter().take(8).map(|v| v.outline()).collect::<Vec<_>>().join(", ")),
            _ => "…".into(),
        }
    }
    pub fn dict() -> Value {
        Value::Dict(BTreeMap::new())
    }
    pub fn set(&mut self, key: &str, v: impl Into<Value>) -> &mut Self {
        if let Value::Dict(d) = self {
            d.insert(key.to_string(), v.into());
        }
        self
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(d) => d.get(key),
            _ => None,
        }
    }
    pub fn str(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(Value::Str(s)) => Some(s),
            _ => None,
        }
    }
    pub fn data(&self, key: &str) -> Option<&[u8]> {
        match self.get(key) {
            Some(Value::Data(d)) => Some(d),
            _ => None,
        }
    }
    /// 符号なし 64 ビットとして読む。負で送られた値はビット列のまま解釈する。
    pub fn uint(&self, key: &str) -> Option<u64> {
        match self.get(key) {
            Some(Value::Int(i)) if *i >= i64::MIN as i128 && *i <= u64::MAX as i128 => {
                Some(if *i < 0 { *i as i64 as u64 } else { *i as u64 })
            }
            _ => None,
        }
    }
    pub fn array(&self, key: &str) -> Option<&[Value]> {
        match self.get(key) {
            Some(Value::Array(a)) => Some(a),
            _ => None,
        }
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}
impl From<u64> for Value {
    fn from(v: u64) -> Self {
        Value::Int(v as i128)
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Real(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Str(v.to_string())
    }
}
impl From<Vec<u8>> for Value {
    fn from(v: Vec<u8>) -> Self {
        Value::Data(v)
    }
}
impl From<Vec<Value>> for Value {
    fn from(v: Vec<Value>) -> Self {
        Value::Array(v)
    }
}

struct Reader<'a> {
    d: &'a [u8],
    offs: Vec<usize>,
    ref_size: usize,
    visits: usize,
}

fn be(d: &[u8]) -> u64 {
    d.iter().fold(0u64, |a, &b| (a << 8) | b as u64)
}

pub fn parse(d: &[u8]) -> Option<Value> {
    if d.len() < 40 || &d[..8] != b"bplist00" {
        return None;
    }
    let t = &d[d.len() - 32..];
    let off_size = t[6] as usize;
    let ref_size = t[7] as usize;
    let count = usize::try_from(be(&t[8..16])).ok()?;
    let top = usize::try_from(be(&t[16..24])).ok()?;
    let table = usize::try_from(be(&t[24..32])).ok()?;
    if !(1..=8).contains(&off_size) || !(1..=8).contains(&ref_size) {
        return None;
    }
    if count == 0 || count > MAX_OBJECTS || top >= count {
        return None;
    }
    let end = table.checked_add(count * off_size)?;
    if end > d.len() - 32 {
        return None;
    }
    let offs = (0..count)
        .map(|i| be(&d[table + i * off_size..table + (i + 1) * off_size]) as usize)
        .collect();
    let mut r = Reader { d: &d[..table], offs, ref_size, visits: 0 };
    r.object(top, 0)
}

impl Reader<'_> {
    fn bytes(&self, at: usize, n: usize) -> Option<&[u8]> {
        self.d.get(at..at.checked_add(n)?)
    }

    fn length(&self, at: usize, low: u8) -> Option<(usize, usize)> {
        if low != 0xf {
            return Some((low as usize, at + 1));
        }
        let m = *self.d.get(at + 1)?;
        if m >> 4 != 1 || m & 0xf > 3 {
            return None;
        }
        let n = 1usize << (m & 0xf);
        let v = be(self.bytes(at + 2, n)?);
        let v = usize::try_from(v).ok()?;
        (v <= self.d.len()).then_some((v, at + 2 + n))
    }

    fn refs(&self, at: usize, n: usize) -> Option<Vec<usize>> {
        let b = self.bytes(at, n.checked_mul(self.ref_size)?)?;
        Some(b.chunks(self.ref_size).map(|c| be(c) as usize).collect())
    }

    fn object(&mut self, idx: usize, depth: usize) -> Option<Value> {
        self.visits += 1;
        if depth > MAX_DEPTH || self.visits > MAX_VISITS {
            return None;
        }
        let at = *self.offs.get(idx)?;
        let m = *self.d.get(at)?;
        let low = m & 0xf;
        Some(match m >> 4 {
            0 => match low {
                8 => Value::Bool(false),
                9 => Value::Bool(true),
                _ => return None,
            },
            1 => {
                if low > 4 {
                    return None;
                }
                let b = self.bytes(at + 1, 1 << low)?;
                Value::Int(match b.len() {
                    16 => i128::from_be_bytes(b.try_into().ok()?),
                    8 => be(b) as i64 as i128,
                    _ => be(b) as i128,
                })
            }
            2 => match low {
                2 => Value::Real(f32::from_bits(be(self.bytes(at + 1, 4)?) as u32) as f64),
                3 => Value::Real(f64::from_bits(be(self.bytes(at + 1, 8)?))),
                _ => return None,
            },
            3 => Value::Real(f64::from_bits(be(self.bytes(at + 1, 8)?))),
            4 => {
                let (n, p) = self.length(at, low)?;
                Value::Data(self.bytes(p, n)?.to_vec())
            }
            5 => {
                let (n, p) = self.length(at, low)?;
                Value::Str(String::from_utf8_lossy(self.bytes(p, n)?).into_owned())
            }
            6 => {
                let (n, p) = self.length(at, low)?;
                let b = self.bytes(p, n.checked_mul(2)?)?;
                let u: Vec<u16> = b.chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                Value::Str(String::from_utf16_lossy(&u))
            }
            8 => Value::Int(be(self.bytes(at + 1, low as usize + 1)?) as i128),
            0xa => {
                let (n, p) = self.length(at, low)?;
                let refs = self.refs(p, n)?;
                let mut v = Vec::with_capacity(refs.len());
                for r in refs {
                    v.push(self.object(r, depth + 1)?);
                }
                Value::Array(v)
            }
            0xd => {
                let (n, p) = self.length(at, low)?;
                let keys = self.refs(p, n)?;
                let vals = self.refs(p + n * self.ref_size, n)?;
                let mut m = BTreeMap::new();
                for (k, v) in keys.into_iter().zip(vals) {
                    let Value::Str(k) = self.object(k, depth + 1)? else { return None };
                    m.insert(k, self.object(v, depth + 1)?);
                }
                Value::Dict(m)
            }
            _ => return None,
        })
    }
}

pub fn write(v: &Value) -> Vec<u8> {
    let mut objs: Vec<Vec<u8>> = Vec::new();
    let n = count(v);
    let rs = if n < 256 { 1 } else { 2 };
    put(v, &mut objs, rs);
    let mut out = b"bplist00".to_vec();
    let mut offs = Vec::new();
    for o in &objs {
        offs.push(out.len());
        out.extend_from_slice(o);
    }
    let table = out.len();
    for o in &offs {
        out.extend_from_slice(&(*o as u32).to_be_bytes());
    }
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 4, rs as u8]);
    out.extend_from_slice(&(objs.len() as u64).to_be_bytes());
    out.extend_from_slice(&0u64.to_be_bytes());
    out.extend_from_slice(&(table as u64).to_be_bytes());
    out
}

fn count(v: &Value) -> usize {
    1 + match v {
        Value::Array(a) => a.iter().map(count).sum(),
        Value::Dict(d) => d.values().map(|v| 1 + count(v)).sum(),
        _ => 0,
    }
}

fn head(kind: u8, n: usize) -> Vec<u8> {
    if n < 15 {
        vec![kind << 4 | n as u8]
    } else if n < 256 {
        vec![kind << 4 | 0xf, 0x10, n as u8]
    } else {
        let mut v = vec![kind << 4 | 0xf, 0x12];
        v.extend_from_slice(&(n as u32).to_be_bytes());
        v
    }
}

fn put(v: &Value, objs: &mut Vec<Vec<u8>>, rs: usize) -> usize {
    let id = objs.len();
    objs.push(Vec::new());
    let push_ref = |o: &mut Vec<u8>, r: usize| o.extend_from_slice(&(r as u32).to_be_bytes()[4 - rs..]);
    let o = match v {
        Value::Bool(b) => vec![8 + *b as u8],
        Value::Int(i) => {
            let i = *i;
            if (0..256).contains(&i) {
                vec![0x10, i as u8]
            } else if (0..65536).contains(&i) {
                [&[0x11], &(i as u16).to_be_bytes()[..]].concat()
            } else if (0..1 << 32).contains(&i) {
                [&[0x12], &(i as u32).to_be_bytes()[..]].concat()
            } else if i >= i64::MIN as i128 && i <= i64::MAX as i128 {
                [&[0x13], &(i as i64).to_be_bytes()[..]].concat()
            } else {
                [&[0x14], &i.to_be_bytes()[..]].concat()
            }
        }
        Value::Real(f) => [&[0x23], &f.to_be_bytes()[..]].concat(),
        Value::Data(d) => [head(4, d.len()), d.clone()].concat(),
        Value::Str(s) if s.is_ascii() => [head(5, s.len()), s.as_bytes().to_vec()].concat(),
        Value::Str(s) => {
            let u: Vec<u16> = s.encode_utf16().collect();
            let mut o = head(6, u.len());
            u.iter().for_each(|c| o.extend_from_slice(&c.to_be_bytes()));
            o
        }
        Value::Array(a) => {
            let mut o = head(0xa, a.len());
            for x in a {
                let r = put(x, objs, rs);
                push_ref(&mut o, r);
            }
            o
        }
        Value::Dict(d) => {
            let mut o = head(0xd, d.len());
            let keys: Vec<usize> = d.keys().map(|k| put(&Value::Str(k.clone()), objs, rs)).collect();
            let vals: Vec<usize> = d.values().map(|v| put(v, objs, rs)).collect();
            keys.into_iter().chain(vals).for_each(|r| push_ref(&mut o, r));
            o
        }
    };
    objs[id] = o;
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut d = Value::dict();
        d.set("a", 5u64).set("big", u64::MAX).set("s", "水鏡").set("r", 1.0 / 60.0).set("b", true);
        d.set("d", vec![1u8; 300]).set("arr", vec![Value::from("x"), Value::dict()]);
        assert_eq!(parse(&write(&d)), Some(d));
    }

    #[test]
    fn broken_input_never_panics() {
        let mut d = Value::dict();
        d.set("streams", vec![Value::dict()]).set("k", vec![7u8; 40]).set("n", 70000u64);
        let good = write(&d);
        let mut seed = 1u32;
        for _ in 0..200_000 {
            let mut b = good.clone();
            for _ in 0..3 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let i = (seed >> 8) as usize % b.len();
                b[i] = seed as u8;
            }
            let _ = parse(&b);
        }
        for n in 0..good.len() {
            let _ = parse(&good[..n]);
        }
    }

    #[test]
    fn self_reference_is_rejected() {
        // 配列が自分自身を指す入力
        let mut b = b"bplist00".to_vec();
        b.extend_from_slice(&[0xa2, 0, 0, 8]);
        b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 1, 1]);
        b.extend_from_slice(&1u64.to_be_bytes());
        b.extend_from_slice(&0u64.to_be_bytes());
        b.extend_from_slice(&11u64.to_be_bytes());
        b.splice(0..0, []);
        assert_eq!(parse(&b), None);
    }
}
