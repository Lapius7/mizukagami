//! PIN によるペアリング(pair-setup-pin)。SRP-6a(2048 ビット、SHA-1)を
//! Apple の変更(40 バイトの鍵、固定の IV 加算)に合わせたもの。

use crate::crypto::{eq, random, sha512};
use aes_gcm::aead::{generic_array::typenum::U16, AeadInPlace, KeyInit};
use aes_gcm::AesGcm;
use num_bigint::BigUint;
use sha1::{Digest, Sha1};

type Gcm = AesGcm<aes::Aes128, U16>;

/// RFC 5054 の 2048 ビット群。
const N_HEX: &str = "AC6BDB41324A9A9BF166DE5E1389582FAF72B6651987EE07FC3192943DB56050A37329CBB4A099ED8193E0757767A13DD52312AB4B03310DCD7F48A9DA04FD50E8083969EDB767B0CF6095179A163AB3661A05FBD5FAAAE82918A9962F0B93B855F97993EC975EEAA80D740ADBF4FF747359D041D5C33EA71D281E446B14773BCA97B43A23FB801676BD207A436C6481F1D2B9078717461A5B9D32E688F87748544523B524B0D57D5EA77A2775D2ECFA032CFBDBF52FB3786160279004E57AE6AF874E7303CE53299CCC041C7BC308D82A5698F3A8D0C38271AE35F8E9DBFBB694B5C803D89F7AE435DE236D525F54759B65E372FCD68EF20FA7111F9E4AFF73";

pub fn group() -> (BigUint, BigUint) {
    (BigUint::parse_bytes(N_HEX.as_bytes(), 16).unwrap(), BigUint::from(2u8))
}

pub fn sha1(parts: &[&[u8]]) -> [u8; 20] {
    let mut h = Sha1::new();
    parts.iter().for_each(|p| h.update(p));
    h.finalize().into()
}

fn pad(v: &BigUint) -> Vec<u8> {
    let b = v.to_bytes_be();
    [vec![0; 256usize.saturating_sub(b.len())], b].concat()
}

/// S から 40 バイトの共有鍵を作る。
pub fn session_key(s: &BigUint) -> [u8; 40] {
    let s = s.to_bytes_be();
    let mut k = [0u8; 40];
    k[..20].copy_from_slice(&sha1(&[&s, &[0, 0, 0, 0]]));
    k[20..].copy_from_slice(&sha1(&[&s, &[0, 0, 0, 1]]));
    k
}

pub fn multiplier() -> BigUint {
    let (n, g) = group();
    BigUint::from_bytes_be(&sha1(&[&pad(&n), &pad(&g)]))
}

pub fn scrambler(a: &BigUint, b: &BigUint) -> BigUint {
    BigUint::from_bytes_be(&sha1(&[&pad(a), &pad(b)]))
}

pub fn private_x(salt: &[u8], user: &str, pin: &str) -> BigUint {
    let inner = sha1(&[user.as_bytes(), b":", pin.as_bytes()]);
    // 先頭の 0 は数値にすると消えるため、送信側も取り除いた形で計算する
    let salt = BigUint::from_bytes_be(salt).to_bytes_be();
    BigUint::from_bytes_be(&sha1(&[&salt, &inner]))
}

/// 送信側の証明 M1。
pub fn proof(user: &str, salt: &[u8], a: &BigUint, b: &BigUint, key: &[u8; 40]) -> [u8; 20] {
    let (n, g) = group();
    let hn = sha1(&[&n.to_bytes_be()]);
    let hg = sha1(&[&g.to_bytes_be()]);
    let x: Vec<u8> = hn.iter().zip(hg).map(|(p, q)| p ^ q).collect();
    let salt = BigUint::from_bytes_be(salt).to_bytes_be();
    sha1(&[&x, &sha1(&[user.as_bytes()]), &salt, &a.to_bytes_be(), &b.to_bytes_be(), key])
}

pub struct Srp {
    pub user: String,
    salt: [u8; 16],
    b: BigUint,
    v: BigUint,
    pub_b: BigUint,
    key: Option<[u8; 40]>,
}

impl Srp {
    /// 1 段目。返すのは (salt, B)。
    pub fn start(user: &str, pin: &str) -> (Srp, Vec<u8>, Vec<u8>) {
        let (n, g) = group();
        let mut salt = random::<16>();
        salt[0] |= 0x80; // 先頭が 0 になる場合分けを避ける
        let v = g.modpow(&private_x(&salt, user, pin), &n);
        let b = BigUint::from_bytes_be(&random::<32>());
        let pub_b = (multiplier() * &v + g.modpow(&b, &n)) % &n;
        let out = pub_b.to_bytes_be();
        (Srp { user: user.to_string(), salt, b, v, pub_b, key: None }, salt.to_vec(), out)
    }

    /// 2 段目。PIN が正しければこちらの証明を返す。
    pub fn verify(&mut self, a: &[u8], m1: &[u8]) -> Option<[u8; 20]> {
        let (n, _) = group();
        if a.is_empty() || a.len() > 256 || m1.len() != 20 {
            return None;
        }
        let a = BigUint::from_bytes_be(a);
        if (&a % &n) == BigUint::default() {
            return None;
        }
        let u = scrambler(&a, &self.pub_b);
        let s = (&a * self.v.modpow(&u, &n)).modpow(&self.b, &n);
        let key = session_key(&s);
        let want = proof(&self.user, &self.salt, &a, &self.pub_b, &key);
        if !eq(&want, m1) {
            return None;
        }
        self.key = Some(key);
        Some(sha1(&[&a.to_bytes_be(), &want, &key]))
    }

    /// 3 段目。相手の公開鍵を復号して確かめ、こちらの公開鍵を暗号化して返す。
    pub fn finish(&mut self, epk: &[u8], tag: &[u8], ours: &[u8; 32]) -> Option<([u8; 32], [u8; 32], [u8; 16])> {
        let key = self.key.take()?;
        let theirs = open_key(&key, epk.try_into().ok()?, tag.try_into().ok()?, 1)?;
        let (epk, tag) = seal_key(&key, ours, 2);
        Some((theirs, epk, tag))
    }
}

fn gcm(key: &[u8; 40], bump: u8) -> (Gcm, [u8; 16]) {
    let k = &sha512(&[b"Pair-Setup-AES-Key", key])[..16];
    let mut iv: [u8; 16] = sha512(&[b"Pair-Setup-AES-IV", key])[..16].try_into().unwrap();
    iv[15] = iv[15].wrapping_add(bump);
    (Gcm::new(k.into()), iv)
}

pub fn seal_key(key: &[u8; 40], plain: &[u8; 32], bump: u8) -> ([u8; 32], [u8; 16]) {
    let (c, iv) = gcm(key, bump);
    let mut b = *plain;
    let tag = c.encrypt_in_place_detached(&iv.into(), b"", &mut b).expect("長さは固定");
    (b, tag.into())
}

pub fn open_key(key: &[u8; 40], epk: &[u8; 32], tag: &[u8; 16], bump: u8) -> Option<[u8; 32]> {
    let (c, iv) = gcm(key, bump);
    let mut b = *epk;
    c.decrypt_in_place_detached(&iv.into(), b"", &mut b, tag.into()).ok()?;
    Some(b)
}
