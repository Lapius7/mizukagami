//! 音声復号を ffmpeg と照合するための出力。引数: eld|alac 入力.lp 出力.f32 出力.mp4
use receiver_core::*;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let d = std::fs::read(&a[2]).unwrap();
    let mut out = vec![];
    let asc = if a[1] == "eld" { vec![0xf8, 0xe8, 0x50, 0x00] } else { vec![] };
    let f = std::io::BufWriter::new(std::fs::File::create(&a[4]).unwrap());
    let mut w = mp4::Writer::new(f, vec![mp4::Media::Audio { asc, rate: 44100, channels: 2, bitrate: 64000 }]).unwrap();
    let mut dec = aac_eld::Decoder::default();
    let (mut p, mut n, mut bad) = (0, 0u64, 0);
    while p + 4 <= d.len() {
        let l = u32::from_be_bytes(d[p..p + 4].try_into().unwrap()) as usize;
        let u = &d[p + 4..p + 4 + l];
        p += 4 + l;
        let ok = if a[1] == "eld" { dec.decode(u, &mut out) } else { alac::decode(u, 4096, &mut out).is_some() };
        if !ok {
            bad += 1;
            if bad < 4 { println!("bad {n} len {l} {:02x?}", &u[..l.min(24)]); }
        }
        w.push(0, n * 480, true, u.to_vec()).unwrap();
        n += 1;
    }
    w.finish().unwrap();
    println!("units {n} bad {bad} frames {}", out.len() / 2);
    std::fs::write(&a[3], out.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
}
