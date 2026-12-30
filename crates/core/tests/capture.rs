//! 実機の通信記録(java-airplay の試験データ、MIT)で、鍵交換から映像の復号までを通す。

use receiver_core::bitstream::Codec;
use receiver_core::crypto::{apply_ctr, sha512, video_cipher};
use receiver_core::fairplay::FairPlay;
use receiver_core::mirror::{parse_config, parse_header, to_annexb};

#[test]
fn recorded_session_decrypts() {
    let d = include_bytes!("data/capture_fairplay.bin");
    let mut at = 0;
    let mut take = |n: usize| {
        at += n;
        &d[at - n..at]
    };
    let (q1, a1, q2, a2, ekey, shared) = (take(16), take(142), take(164), take(32), take(72), take(32));
    let mut f = FairPlay::default();
    assert_eq!(f.setup(q1).unwrap(), a1);
    assert_eq!(f.setup(q2).unwrap(), a2);
    let raw = f.decrypt_key(ekey).unwrap();
    let key = sha512(&[&raw, shared])[..16].try_into().unwrap();
    let mut c = video_cipher(&key, -3907568444900622110i64 as u64);
    let mut body = include_bytes!("data/capture_video_payload.bin").to_vec();
    apply_ctr(&mut c, &mut body);
    let p = to_annexb(Codec::H264, body, 0, 0).expect("NAL の長さが本文と一致する");
    assert!(p.key, "最初のフレームはキーフレーム");
    let cfg = include_bytes!("data/capture_codec_packet.bin");
    let h = parse_header(cfg[..128].try_into().unwrap()).unwrap();
    let cfg = parse_config(&h, &cfg[128..]).unwrap();
    // 環境変数があれば、外の復号器で確かめるために書き出す
    if let Ok(o) = std::env::var("CAPTURE_OUT") {
        std::fs::write(o, [cfg.annexb(), p.data].concat()).unwrap();
    }
}
