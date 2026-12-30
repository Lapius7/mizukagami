//! 受信・復号・表示で共有する単調時計(ナノ秒)。
use std::sync::OnceLock;
use std::time::{Duration, Instant};

static EPOCH: OnceLock<Instant> = OnceLock::new();

pub fn now_ns() -> u64 {
    // 0 は「未設定」に使うので、必ず 1 秒以上の値にする。
    EPOCH.get_or_init(Instant::now).elapsed().as_nanos() as u64 + 1_000_000_000
}

pub fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
