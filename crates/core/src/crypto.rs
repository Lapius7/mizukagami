//! 暗号の薄い包み。実装は RustCrypto と dalek を使う。

use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, StreamCipher};
use sha2::{Digest, Sha512};

pub type Ctr = ctr::Ctr128BE<aes::Aes128>;

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("OS の乱数が使えない");
    b
}

pub fn sha512(parts: &[&[u8]]) -> [u8; 64] {
    let mut h = Sha512::new();
    parts.iter().for_each(|p| h.update(p));
    h.finalize().into()
}

/// ラベルと秘密から 16 バイトの鍵や IV を作る(AirPlay の共通手順)。
pub fn derive16(label: &str, secret: &[u8]) -> [u8; 16] {
    sha512(&[label.as_bytes(), secret])[..16].try_into().unwrap()
}

pub fn ctr(key: &[u8; 16], iv: &[u8; 16]) -> Ctr {
    Ctr::new(key.into(), iv.into())
}

/// 映像ストリームの鍵。音声の鍵と接続 ID から作り、パケットをまたいで鍵列が続く。
pub fn video_cipher(aes_key: &[u8; 16], stream_id: u64) -> Ctr {
    let k = derive16(&format!("AirPlayStreamKey{stream_id}"), aes_key);
    let iv = derive16(&format!("AirPlayStreamIV{stream_id}"), aes_key);
    ctr(&k, &iv)
}

pub fn apply_ctr(c: &mut Ctr, data: &mut [u8]) {
    c.apply_keystream(data);
}

/// 音声パケットの復号。16 バイト単位の部分だけが暗号化され、端数は平文。
pub fn audio_decrypt(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) {
    let mut d = cbc::Decryptor::<aes::Aes128>::new(key.into(), iv.into());
    for b in data.chunks_exact_mut(16) {
        d.decrypt_block_mut(b.into());
    }
}

pub fn audio_encrypt(key: &[u8; 16], iv: &[u8; 16], data: &mut [u8]) {
    let mut e = cbc::Encryptor::<aes::Aes128>::new(key.into(), iv.into());
    for b in data.chunks_exact_mut(16) {
        e.encrypt_block_mut(b.into());
    }
}

/// 長さを漏らしてもよい値の、時間一定の比較。
pub fn eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}
