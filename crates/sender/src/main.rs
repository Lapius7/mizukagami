//! 試験用の送信。端末の代わりに 127.0.0.1 の受信側へ流す。
//! 例: test-sender --port 7100 --video a.h264 --audio a.lp --seconds 20

use receiver_core::clock::now_ns;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use test_sender::*;

fn until(t: u64) {
    let now = now_ns();
    if t > now {
        std::thread::sleep(Duration::from_nanos(t - now));
    }
}

/// 窓のない試験用プロセスが、省電力の制限で遅れないようにする。
#[cfg(windows)]
fn keep_running() {
    #[repr(C)]
    struct State(u32, u32, u32);
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetProcessInformation(p: isize, class: i32, data: *const State, size: u32) -> i32;
        fn SetPriorityClass(p: isize, class: u32) -> i32;
    }
    // ProcessPowerThrottling = 4、HIGH_PRIORITY_CLASS = 0x80
    unsafe {
        SetProcessInformation(GetCurrentProcess(), 4, &State(1, 5, 0), 12);
        SetPriorityClass(GetCurrentProcess(), 0x80);
    }
}
#[cfg(not(windows))]
fn keep_running() {}

/// 送った時刻を、別のプロセスと比べられる時計で残す。
#[cfg(windows)]
fn qpc_ms() -> f64 {
    #[link(name = "kernel32")]
    extern "system" {
        fn QueryPerformanceCounter(v: *mut i64) -> i32;
        fn QueryPerformanceFrequency(v: *mut i64) -> i32;
    }
    let (mut c, mut f) = (0, 0);
    unsafe {
        QueryPerformanceCounter(&mut c);
        QueryPerformanceFrequency(&mut f);
    }
    c as f64 * 1000.0 / f as f64
}
#[cfg(not(windows))]
fn qpc_ms() -> f64 {
    now_ns() as f64 / 1e6
}

fn main() {
    keep_running();
    let a: Vec<String> = std::env::args().collect();
    let get = |k: &str| a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).cloned();
    let num = |k: &str, d: f64| get(k).and_then(|v| v.parse().ok()).unwrap_or(d);
    let n = num("--id", 1.0) as u8;
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), num("--port", 7000.0) as u16);
    let (fps, secs) = (num("--fps", 60.0), num("--seconds", 20.0));
    let clips: Vec<Clip> = get("--video").iter().flat_map(|v| v.split(',').map(|p| Clip::load(p).unwrap()).collect::<Vec<_>>()).collect();
    let name = get("--name").unwrap_or(format!("Test {n}"));
    let mut c = Client::connect(addr, [n; 32], &format!("02:00:00:00:00:{n:02X}"), &name).expect("connect");
    let pin = get("--pin");
    let pin_file = get("--pin-file");
    c.open(
        &mut || {
            // PIN は引数か、受信側が書いたファイルから読む
            pin.clone().or_else(|| {
                (0..100).find_map(|_| {
                    std::thread::sleep(Duration::from_millis(100));
                    std::fs::read_to_string(pin_file.as_ref()?).ok().filter(|s| s.len() == 4)
                })
            })
        },
        num("--fairplay", 3.0) as u8,
    )
    .expect("open");
    let mut audio = get("--audio").map(|p| (c.audio(8, 480).unwrap(), units(&std::fs::read(p).unwrap())));
    let mut video = (!clips.is_empty()).then(|| c.video().unwrap());
    c.record().unwrap();
    let c = Arc::new(Mutex::new(c));
    let start = now_ns() + 50_000_000;
    let end = start + (secs * 1e9) as u64;
    let at = std::thread::spawn({
        let (loss, jitter) = (num("--loss", 0.0), num("--jitter", 0.0));
        // `--remake 秒`: 別のアプリへ切り替えたときのように、音の通り道だけを何度も作り直す
        let (remake, c, opt) = (num("--remake", 0.0), c.clone(), get("--open"));
        move || {
            let Some((a, u)) = &mut audio else { return };
            a.answer_resends();
            let mut seed = 1u32;
            let (mut made, mut fresh, mut turns) = (now_ns(), false, 0usize);
            // `--open 閉じるまで:開くまで:中身が来るまで`(秒): 端末がつないだ直後に行う、開く → 空 → 閉じる → 開く → 空 → 中身。
            // 3 つ目を負にすると、空のまま続ける。1 つ目を 0 にすると、開き直さない。
            // 4 つ目は、閉じて開き直す回数
            let begin = opt.map(|v| v.split(':').map(|x| x.parse::<f64>().unwrap()).collect::<Vec<_>>());
            let mut filled = 0u64;
            if let Some(b) = &begin {
                let blank = |a: &mut Audio, till: u64| {
                    let mut t = now_ns();
                    let _ = a.sync(t + CLOCK_SHIFT);
                    while t < till {
                        until(t);
                        let p = a.make_empty();
                        (0..3).for_each(|_| drop(a.send(&p)));
                        t += 480 * 1_000_000_000 / 44100;
                    }
                };
                let secs = |v: f64| (v * 1e9) as u64;
                for _ in 0..if b[0] > 0.0 { b.get(3).map_or(1, |n| *n as usize) } else { 0 } {
                    c.lock().unwrap().audio_mode().unwrap();
                    blank(a, now_ns() + secs(b[0]));
                    c.lock().unwrap().teardown(&[96]).unwrap();
                    std::thread::sleep(Duration::from_secs_f64(b[1]));
                    *a = c.lock().unwrap().audio(8, 480).unwrap();
                    a.answer_resends();
                }
                let till = if b[2] < 0.0 { end } else { now_ns() + secs(b[2]) };
                blank(a, till);
                filled = till;
                fresh = true;
            }
            for i in 0u64.. {
                let t = start + i * 480 * 1_000_000_000 / 44100;
                if t > end {
                    break;
                }
                if t < filled {
                    continue;
                }
                if remake > 0.0 && t > made && (t - made) as f64 > remake * 1e9 {
                    let mut c = c.lock().unwrap();
                    // 終わりの知らせがある場合とない場合、間が空く場合と空かない場合
                    if turns % 2 == 0 {
                        c.teardown(&[96]).unwrap();
                    }
                    std::thread::sleep(Duration::from_millis([0, 40, 300, 900][turns % 4]));
                    *a = c.audio(8, 480).unwrap();
                    a.answer_resends();
                    (made, fresh, turns) = (now_ns(), true, turns + 1);
                }
                // 作り直している間に過ぎた分は送らない
                if fresh && t + 20_000_000 < now_ns() {
                    continue;
                }
                until(t);
                if i % 92 == 0 || std::mem::take(&mut fresh) {
                    let _ = a.sync(t + CLOCK_SHIFT);
                }
                let p = a.make(&u[i as usize % u.len()]);
                if QUIET.load(std::sync::atomic::Ordering::Relaxed) {
                    continue;
                }
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if (seed >> 8) as f64 / 16777216.0 * 100.0 >= loss {
                    let _ = a.send(&p);
                }
                if jitter > 0.0 && i % 50 == 0 {
                    std::thread::sleep(Duration::from_secs_f64(jitter / 1000.0));
                }
            }
            if turns > 0 {
                println!("audio remade {turns} times");
            }
        }
    });
    let fb = c.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(2));
        if QUIET.load(std::sync::atomic::Ordering::Relaxed) {
            continue;
        }
        if fb.lock().unwrap().feedback().is_err() {
            break;
        }
    });
    // `--mute 始まり:終わり`(秒)。無線が途切れたときのように、切断の知らせなしに黙る
    if let Some((a, b)) = get("--mute").and_then(|v| v.split_once(':').and_then(|(a, b)| Some((a.parse::<f64>().ok()?, b.parse::<f64>().ok()?)))) {
        std::thread::spawn(move || {
            for (t, on) in [(a, true), (b, false)] {
                until(start + (t * 1e9) as u64);
                QUIET.store(on, std::sync::atomic::Ordering::Relaxed);
            }
        });
    }
    let quiet = || QUIET.load(std::sync::atomic::Ordering::Relaxed);
    let mut late = 0u64;
    let mut sent = 0u64;
    if let Some(v) = &mut video {
        let turn = num("--rotate", 0.0);
        let stall = num("--stall", 0.0);
        let rest = get("--rest").and_then(|v| v.split_once(':').and_then(|(a, b)| Some((a.parse::<f64>().ok()?, b.parse::<f64>().ok()?))));
        let mut marks = get("--marks").map(|_| String::new());
        let corrupt = num("--corrupt", 0.0) as u64;
        let mut which = 0;
        let mut k = 0;
        v.config(&clips[0], 0).unwrap();
        for i in 0u64.. {
            let t = start + (i as f64 * 1e9 / fps) as u64;
            if t > end {
                break;
            }
            until(t);
            // 届かなかった分は、つながり直したときにまとめて届く
            while quiet() && now_ns() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            late += (now_ns() > t + 4_000_000) as u64;
            // 画面が動かない間は、端末は何も送らない
            if rest.is_some_and(|(on, off)| (i as f64 / fps) % (on + off) > on) {
                continue;
            }
            // 通信のつまりを模す
            if stall > 0.0 && i % 300 == 299 {
                std::thread::sleep(Duration::from_secs_f64(stall / 1000.0));
            }
            let w = if turn > 0.0 { (i as f64 / fps / turn) as usize % clips.len() } else { 0 };
            if w != which {
                (which, k) = (w, 0);
                v.config(&clips[w], 0).unwrap();
            }
            let f = &clips[w].frames[k % clips[w].frames.len()];
            k += 1;
            // 壊れた映像を模す。100 コマに `--corrupt` 回、本文の途中を書き換える
            let mut bad = f.clone();
            if (i * 37 % 100) < corrupt && i > 30 {
                let n = bad.0.len();
                for j in 0..8 {
                    bad.0[(n / 3 + j * 97) % n] ^= 0x5a;
                }
            }
            if let Some(m) = &mut marks {
                m.push_str(&format!("{} {:.3}\n", (k - 1) % clips[w].frames.len(), qpc_ms()));
            }
            if v.frame(&bad, t + CLOCK_SHIFT).is_err() {
                println!("video closed at {sent}");
                break;
            }
            sent += 1;
        }
        if let (Some(m), Some(p)) = (marks, get("--marks")) {
            let _ = std::fs::write(p, m);
        }
    } else {
        until(end);
    }
    let _ = at.join();
    println!("sent {sent} late {late} mbps {:.1}", video.as_ref().map_or(0.0, |v| v.bytes as f64 * 8.0 / secs / 1e6));
    if get("--drop").is_some() {
        std::process::exit(0);
    }
    let _ = c.lock().unwrap().teardown(&[]);
}
