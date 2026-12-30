//! 旧方式のペアリング(pair-setup / pair-verify)。

use crate::crypto::{ctr, derive16, random};
use aes::cipher::StreamCipher;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use x25519_dalek::{PublicKey, StaticSecret};

#[derive(Clone)]
pub struct Identity(SigningKey);

impl Identity {
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Identity(SigningKey::from_bytes(seed))
    }
    pub fn public(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }
    pub fn public_hex(&self) -> String {
        self.public().iter().map(|b| format!("{b:02x}")).collect()
    }
}

struct Pending {
    ours: [u8; 32],
    theirs: [u8; 32],
    key: VerifyingKey,
}

#[derive(Default)]
pub struct Verify {
    pending: Option<Pending>,
    shared: Option<[u8; 32]>,
    verified: Option<[u8; 32]>,
}

impl Verify {
    /// 1 段目。相手の X25519 公開鍵と Ed25519 公開鍵を受け取り、96 バイトの返答を作る。
    pub fn step1(&mut self, id: &Identity, ecdh: &[u8; 32], ed: &[u8; 32]) -> Option<[u8; 96]> {
        *self = Verify::default();
        let key = VerifyingKey::from_bytes(ed).ok()?;
        let secret = StaticSecret::from(random::<32>());
        let ours = PublicKey::from(&secret).to_bytes();
        let shared = secret.diffie_hellman(&PublicKey::from(*ecdh));
        if !shared.was_contributory() {
            return None;
        }
        let shared = shared.to_bytes();
        let mut sig = id.0.sign(&[ours, *ecdh].concat()).to_bytes();
        let mut c = ctr(&derive16("Pair-Verify-AES-Key", &shared), &derive16("Pair-Verify-AES-IV", &shared));
        c.apply_keystream(&mut sig);
        self.shared = Some(shared);
        self.pending = Some(Pending { ours, theirs: *ecdh, key });
        let mut out = [0u8; 96];
        out[..32].copy_from_slice(&ours);
        out[32..].copy_from_slice(&sig);
        Some(out)
    }

    /// 2 段目。相手の署名を確かめる。
    pub fn step2(&mut self, sig: &[u8; 64]) -> bool {
        let (Some(p), Some(shared)) = (self.pending.take(), self.shared) else { return false };
        let mut c = ctr(&derive16("Pair-Verify-AES-Key", &shared), &derive16("Pair-Verify-AES-IV", &shared));
        // 鍵列の先頭 64 バイトは 1 段目の返答で使用済み
        c.apply_keystream(&mut [0u8; 64]);
        let mut s = *sig;
        c.apply_keystream(&mut s);
        let msg = [p.theirs, p.ours].concat();
        if p.key.verify_strict(&msg, &Signature::from_bytes(&s)).is_err() {
            return false;
        }
        self.verified = Some(p.key.to_bytes());
        true
    }

    /// 鍵交換で得た共有値。検証前でも、相手はこれで音声・映像の鍵をかき混ぜる。
    pub fn shared(&self) -> Option<&[u8; 32]> {
        self.shared.as_ref()
    }
    /// 署名を確かめた相手の公開鍵。
    pub fn verified_key(&self) -> Option<&[u8; 32]> {
        self.verified.as_ref()
    }
}
