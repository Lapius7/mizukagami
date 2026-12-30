//! Win32 の小さな包み。

use std::io::Write;
use std::sync::Mutex;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};

/// 自動で戻るイベント。
pub struct Event(pub HANDLE);
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    pub fn new() -> Event {
        Event(unsafe { CreateEventW(None, false, false, None) }.expect("イベントを作れない"))
    }
    pub fn set(&self) {
        let _ = unsafe { SetEvent(self.0) };
    }
    pub fn wait(&self, ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

static LOG: Mutex<Option<(std::fs::File, u32)>> = Mutex::new(None);

/// 記録は手元のファイルにだけ残す。前回の分は `.old` として 1 つだけ残す。
pub fn log_to(path: &std::path::Path) {
    let _ = std::fs::rename(path, path.with_extension("old.txt"));
    *LOG.lock().unwrap() = std::fs::File::create(path).ok().map(|f| (f, 0));
}

/// 端末の名前、番地、鍵、PIN は渡さない。
pub fn log(line: impl AsRef<str>) {
    if let Some((f, n)) = LOG.lock().unwrap().as_mut() {
        *n += 1;
        // 長く動かしても、際限なく大きくしない
        if *n < 40_000 {
            let _ = writeln!(f, "{:9.3} {}", receiver_core::clock::now_ns() as f64 / 1e9 - 1.0, line.as_ref());
        }
    }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// 調査用: 区間ごとの最大値と、8 ms を超えた回数。
pub static SPAN: [std::sync::atomic::AtomicU64; 16] = [const { std::sync::atomic::AtomicU64::new(0) }; 16];
pub fn span(i: usize, t: u64) -> u64 {
    use std::sync::atomic::Ordering::Relaxed;
    let n = receiver_core::clock::now_ns();
    let d = (n - t) / 1000;
    SPAN[i * 2].fetch_max(d, Relaxed);
    if d > 5000 { SPAN[i * 2 + 1].fetch_add(1, Relaxed); }
    n
}
pub fn spans() -> String {
    ["lock", "draw", "present", "ui-open", "ui-draw", "ui-present", "decode", "wake"].iter().enumerate().map(|(i, n)| format!("{n} {:.1}/{} ", SPAN[i * 2].swap(0, std::sync::atomic::Ordering::Relaxed) as f32 / 1000.0, SPAN[i * 2 + 1].swap(0, std::sync::atomic::Ordering::Relaxed))).collect()
}
