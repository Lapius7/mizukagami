//! 映像・音声の鍵を受け取るための fp-setup。版 3 は playfair(GPL-3.0)、
//! 版 2 は UxPlay の fairplay_v2(LGPL-2.1-or-later、Omar Roth)を Rust に移したもの。

#[path = "fairplay_tables.rs"]
mod tables;

use crate::crypto::{eq, random};
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use hmac::{Hmac, Mac};
use md5::Md5;
use sha1::{Digest, Sha1};
use tables::*;

extern "C" {
    fn playfair_decrypt(message3: *mut u8, cipher_text: *mut u8, key_out: *mut u8);
}

#[derive(Default)]
pub struct FairPlay {
    state: State,
}

#[derive(Default)]
enum State {
    #[default]
    None,
    V3(Box<[u8; 164]>),
    V2 { mode: u8, receiver: Box<[u8; 128]>, sender: Option<Box<[u8; 128]>> },
}

impl FairPlay {
    /// fp-setup の本文を処理する。1 回目は 16 バイト、2 回目は 164 バイト。
    pub fn setup(&mut self, req: &[u8]) -> Option<Vec<u8>> {
        match (req.len(), req.get(4)?) {
            (16, 3) => {
                self.state = State::None;
                Some(REPLY.get(req[14] as usize)?.to_vec())
            }
            (164, 3) => {
                if req[12] >= 4 {
                    return None;
                }
                self.state = State::V3(Box::new(req.try_into().ok()?));
                let mut out = vec![0x46, 0x50, 0x4c, 0x59, 3, 1, 4, 0, 0, 0, 0, 0x14];
                out.extend_from_slice(&req[144..]);
                Some(out)
            }
            (16, 2) => {
                self.state = State::None;
                let mode = req[14];
                if !record_ok(req, 1, 4) || req[12] != 2 || req[13] != 0 || mode >= 4 || req[15] != 0xbb {
                    return None;
                }
                let mut sap = random::<128>();
                sap[0] = 0;
                sap[1] = 1;
                let mut out = record(2, 130);
                out.extend_from_slice(&[2, mode]);
                out.extend_from_slice(&sap_encrypt(mode, &sap));
                self.state = State::V2 { mode, receiver: Box::new(sap), sender: None };
                Some(out)
            }
            (164, 2) => {
                let State::V2 { mode, receiver, sender } = &mut self.state else { return None };
                *sender = None;
                if !record_ok(req, 3, 152) || req[12] != *mode || req[13..16] != [0x8f, 0x1a, 0x9c] {
                    return None;
                }
                let sap = sap_decrypt(*mode, req[16..144].try_into().ok()?);
                let want = confirmation(&sap, receiver);
                if !eq(&want, &req[144..]) {
                    return None;
                }
                *sender = Some(Box::new(sap));
                let mut out = record(4, 20);
                out.extend_from_slice(&want);
                Some(out)
            }
            _ => None,
        }
    }

    /// SETUP で届く 72 バイトの ekey を 16 バイトの鍵に戻す。
    pub fn decrypt_key(&self, ekey: &[u8]) -> Option<[u8; 16]> {
        let ekey: [u8; 72] = ekey.try_into().ok()?;
        match &self.state {
            State::V3(msg) => Some(playfair(msg, &ekey)),
            State::V2 { receiver, sender: Some(sender), .. } => unwrap_key(sender, receiver, &ekey),
            _ => None,
        }
    }
}

/// playfair の呼び出し。どちらの入力も長さが決まっていて、C 側はその範囲だけを読む。
pub fn playfair(msg: &[u8; 164], ekey: &[u8; 72]) -> [u8; 16] {
    let (mut m, mut e, mut out) = (*msg, *ekey, [0u8; 16]);
    unsafe { playfair_decrypt(m.as_mut_ptr(), e.as_mut_ptr(), out.as_mut_ptr()) };
    out
}

fn record_ok(r: &[u8], kind: u8, len: u32) -> bool {
    r[..8] == [b'F', b'P', b'L', b'Y', 2, 1, kind, 0] && r[8..12] == len.to_be_bytes()
}

pub fn record(kind: u8, len: u32) -> Vec<u8> {
    let mut v = vec![b'F', b'P', b'L', b'Y', 2, 1, kind, 0];
    v.extend_from_slice(&len.to_be_bytes());
    v
}

fn gf(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0;
    while b != 0 {
        if b & 1 != 0 {
            p ^= a;
        }
        a = (a << 1) ^ if a & 0x80 != 0 { 0x1b } else { 0 };
        b >>= 1;
    }
    p
}

fn xor(a: &mut [u8; 16], b: &[u8]) {
    a.iter_mut().zip(b).for_each(|(x, y)| *x ^= y);
}

fn shift(s: &mut [u8; 16], inverse: bool) {
    let p = *s;
    for r in 0..4 {
        for c in 0..4 {
            let from = if inverse { (c + 4 - r) & 3 } else { (c + r) & 3 };
            s[4 * c + r] = p[4 * from + r];
        }
    }
}

fn mix(s: &mut [u8; 16], m: [u8; 4]) {
    for c in s.chunks_exact_mut(4) {
        let p = [c[0], c[1], c[2], c[3]];
        for r in 0..4 {
            c[r] = (0..4).fold(0, |a, i| a ^ gf(p[i], m[(i + 4 - r) & 3]));
        }
    }
}

fn round_key(mode: u8, r: usize) -> &'static [u8] {
    &ROUND_KEYS[mode as usize][r * 16..r * 16 + 16]
}

pub fn sap_encrypt(mode: u8, plain: &[u8; 128]) -> [u8; 128] {
    let m = mode as usize;
    let mut out = [0u8; 128];
    let mut prev = [0u8; 16];
    for b in 0..8 {
        let mut s: [u8; 16] = plain[b * 16..b * 16 + 16].try_into().unwrap();
        xor(&mut s, &MASK_IN[m]);
        if b > 0 {
            xor(&mut s, &prev);
            xor(&mut s, &MASK_CHAIN[m]);
        }
        xor(&mut s, round_key(mode, 0));
        for r in 1..=10 {
            s.iter_mut().for_each(|x| *x = SBOX[*x as usize]);
            shift(&mut s, false);
            if r < 10 {
                mix(&mut s, [2, 3, 1, 1]);
            }
            xor(&mut s, round_key(mode, r));
        }
        prev = s;
        xor(&mut s, &MASK_OUT[m]);
        out[b * 16..b * 16 + 16].copy_from_slice(&s);
    }
    out
}

pub fn sap_decrypt(mode: u8, enc: &[u8; 128]) -> [u8; 128] {
    let m = mode as usize;
    let mut inv = [0u8; 256];
    SBOX.iter().enumerate().for_each(|(i, &v)| inv[v as usize] = i as u8);
    let mut out = [0u8; 128];
    let mut prev = [0u8; 16];
    for b in 0..8 {
        let mut s: [u8; 16] = enc[b * 16..b * 16 + 16].try_into().unwrap();
        xor(&mut s, &MASK_OUT[m]);
        let cur = s;
        for r in (1..=10).rev() {
            xor(&mut s, round_key(mode, r));
            if r < 10 {
                mix(&mut s, [14, 11, 13, 9]);
            }
            shift(&mut s, true);
            s.iter_mut().for_each(|x| *x = inv[*x as usize]);
        }
        xor(&mut s, round_key(mode, 0));
        xor(&mut s, &MASK_IN[m]);
        if b > 0 {
            xor(&mut s, &prev);
            xor(&mut s, &MASK_CHAIN[m]);
        }
        out[b * 16..b * 16 + 16].copy_from_slice(&s);
        prev = cur;
    }
    out
}

fn mac_key(sender: &[u8; 128], receiver: &[u8; 128]) -> [u8; 20] {
    let mut h = Sha1::new();
    h.update(b"asdiuAD8AKA9a>/?");
    h.update(sender);
    h.update(receiver);
    h.update(b"!D4H&2*203kjgha9");
    h.finalize().into()
}

fn hmac(key: &[u8], data: &[u8]) -> [u8; 20] {
    let mut m = <Hmac<Sha1> as Mac>::new_from_slice(key).unwrap();
    m.update(data);
    m.finalize().into_bytes().into()
}

pub fn confirmation(sender: &[u8; 128], receiver: &[u8; 128]) -> [u8; 20] {
    hmac(&mac_key(sender, receiver), &[2, 2])
}

fn wrap_cipher(sender: &[u8; 128], receiver: &[u8; 128]) -> aes::Aes128 {
    let mut h = Md5::new();
    h.update(b"#l*GY&cqnwo*&5sd");
    h.update(sender);
    h.update(receiver);
    h.update(b"57bv&%niulqpdg3z");
    aes::Aes128::new(&h.finalize())
}

fn unwrap_key(sender: &[u8; 128], receiver: &[u8; 128], ek: &[u8; 72]) -> Option<[u8; 16]> {
    let head = [b'F', b'P', b'L', b'Y', 1, 2, 1, 0, 0, 0, 0, 60, 0, 0, 0, 0];
    if ek[..16] != head || ek[32..36] != 16u32.to_be_bytes() {
        return None;
    }
    let mut k: [u8; 16] = ek[56..].try_into().unwrap();
    wrap_cipher(sender, receiver).decrypt_block((&mut k).into());
    xor(&mut k, &ek[16..32]);
    let want = hmac(&mac_key(sender, receiver), &[&ek[..36], &k].concat());
    eq(&want, &ek[36..56]).then_some(k)
}

/// 送信側の処理。テスト用の送信プログラムが使う。
pub fn wrap_key(sender: &[u8; 128], receiver: &[u8; 128], key: &[u8; 16]) -> [u8; 72] {
    let mut ek = [0u8; 72];
    ek[..12].copy_from_slice(&[b'F', b'P', b'L', b'Y', 1, 2, 1, 0, 0, 0, 0, 60]);
    ek[16..32].copy_from_slice(&random::<16>());
    ek[35] = 16;
    let mac = hmac(&mac_key(sender, receiver), &[&ek[..36], key].concat());
    ek[36..56].copy_from_slice(&mac);
    let mut k = *key;
    xor(&mut k, &ek[16..32]);
    wrap_cipher(sender, receiver).encrypt_block((&mut k).into());
    ek[56..].copy_from_slice(&k);
    ek
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version2_round_trip() {
        for mode in 0..4u8 {
            let mut fp = FairPlay::default();
            let mut m1 = record(1, 4);
            m1.extend_from_slice(&[2, 0, mode, 0xbb]);
            let m2 = fp.setup(&m1).unwrap();
            assert_eq!(m2.len(), 142);
            let receiver = sap_decrypt(mode, m2[14..].try_into().unwrap());
            assert_eq!(receiver[..2], [0, 1]);
            let sender = random::<128>();
            let mut m3 = record(3, 152);
            m3.extend_from_slice(&[mode, 0x8f, 0x1a, 0x9c]);
            m3.extend_from_slice(&sap_encrypt(mode, &sender));
            m3.extend_from_slice(&confirmation(&sender, &receiver));
            assert_eq!(fp.setup(&m3).unwrap().len(), 32);
            let key = random::<16>();
            let mut ek = wrap_key(&sender, &receiver, &key);
            assert_eq!(fp.decrypt_key(&ek), Some(key));
            ek[60] ^= 1;
            assert_eq!(fp.decrypt_key(&ek), None);
        }
    }

    #[test]
    fn random_messages_do_not_panic() {
        for i in 0..2000 {
            let mut fp = FairPlay::default();
            let mut m = [0u8; 164];
            m.copy_from_slice(&[random::<128>().as_slice(), &random::<36>()].concat());
            m[4] = 3 - (i % 2) as u8;
            let _ = fp.setup(&m[..16]);
            let _ = fp.setup(&m);
            let ek: [u8; 72] = [random::<32>().as_slice(), &random::<40>()].concat().try_into().unwrap();
            let _ = fp.decrypt_key(&ek);
        }
    }
}
