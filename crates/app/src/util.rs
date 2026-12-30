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

static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

pub fn log_to(path: &std::path::Path) {
    *LOG.lock().unwrap() = std::fs::File::create(path).ok();
}

/// 記録は `--log` を付けたときだけ書く。端末の名前や番地は書かない。
pub fn log(line: impl AsRef<str>) {
    if let Some(f) = LOG.lock().unwrap().as_mut() {
        let _ = writeln!(f, "{:9.3} {}", receiver_core::clock::now_ns() as f64 / 1e9 - 1.0, line.as_ref());
    }
}
