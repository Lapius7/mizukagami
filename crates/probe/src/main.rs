//! 窓の取り込み(Windows Graphics Capture)と、プロセス単位の音声の取り込みを確かめる。
//! 相手の窓は、この道具と同じく画面の外にあるものだけを対象にする。
#![cfg_attr(not(windows), allow(unused))]
#[cfg(windows)]
mod sound;
#[cfg(windows)]
mod window;

fn main() {
    #[cfg(windows)]
    {
        let a: Vec<String> = std::env::args().collect();
        let get = |k: &str| a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).cloned();
        let secs = get("--seconds").and_then(|v| v.parse().ok()).unwrap_or(5.0);
        let pid = window::pid_of(&get("--class").expect("--class"));
        match a.get(1).map(|s| s.as_str()) {
            Some("window") => window::run(&get("--class").unwrap(), secs, get("--out"), a.iter().any(|x| x == "--cover"), get("--every").and_then(|v| v.parse().ok())),
            Some("sound") => sound::run(pid, secs, get("--out")),
            _ => println!("probe window|sound --class <窓のクラス> --seconds <秒> [--out <ファイル>] [--cover]"),
        }
    }
}
