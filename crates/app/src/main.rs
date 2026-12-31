#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(unused))]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod decode;
#[cfg(windows)]
mod director;
#[cfg(windows)]
mod gfx;
#[cfg(windows)]
mod net;
#[cfg(windows)]
mod record;
#[cfg(windows)]
mod shot;
#[cfg(windows)]
mod side;
#[cfg(windows)]
mod source;
#[cfg(windows)]
mod stage;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod util;

#[derive(Clone, Copy, PartialEq)]
pub enum Role {
    /// 復号、表示、音声。ほかの重い処理があっても遅らせない。
    Media,
    /// 録画の書き込みなど。映像より後回しでよい。
    Work,
}

#[cfg(windows)]
pub fn thread_role(r: Role) {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::System::Threading::*;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if r == Role::Media {
            let mut i = 0;
            if AvSetMmThreadCharacteristicsW(windows::core::w!("Playback"), &mut i).is_err() {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            }
        }
    }
}

/// 窓が隠れている間も、省電力の制限で復号や表示を遅らせない。
#[cfg(windows)]
pub fn keep_running() {
    use windows::Win32::System::Threading::*;
    let s = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    unsafe {
        let _ = SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &s as *const _ as *const _, size_of_val(&s) as u32);
    }
}

/// 受信している間だけ、プロセスの優先度を 1 段上げる。
/// 復号と表示のスレッドは別に上げてあるが、GPU のドライバーが作るスレッドはプロセスの優先度で動くため、
/// 重いゲームと一緒に使うと、そこで待たされて映像が溜まる。
#[cfg(windows)]
pub fn hurry(on: bool) {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use windows::Win32::System::Threading::*;
    static NOW: AtomicBool = AtomicBool::new(false);
    if NOW.swap(on, Relaxed) != on {
        let _ = unsafe { SetPriorityClass(GetCurrentProcess(), if on { ABOVE_NORMAL_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS }) };
    }
}

fn main() {
    #[cfg(windows)]
    {
        let a: Vec<String> = std::env::args().collect();
        let get = |k: &str| a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).cloned();
        if let Some(dir) = get("--gallery") {
            thread_role(Role::Work);
            let gpu = std::sync::Arc::new(gfx::Gpu::new("").unwrap());
            if a.iter().any(|x| x == "--icon") {
                return ui::gallery::icons(&gpu, std::path::Path::new(&dir));
            }
            let _ = ui::gallery::PICTURES.set(["--gallery-main", "--gallery-sub"].map(|k| get(k).map(Into::into)));
            ui::gallery::run(&gpu, std::path::Path::new(&dir), &get("--only").unwrap_or_default());
            return;
        }
        let home = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_default();
        let script = get("--do").unwrap_or_default();
        app::run(app::Opts {
            dir: get("--dir").map(Into::into).unwrap_or_else(|| home.join(receiver_core::brand::NAME)),
            test: get("--test-port").and_then(|p| p.parse().ok()),
            seconds: get("--seconds").and_then(|s| s.parse().ok()).unwrap_or(20.0),
            gpu: get("--gpu").unwrap_or_default(),
            mdns: a.iter().any(|x| x == "--mdns"),
            one: get("--one"),
            background: a.iter().any(|x| x == "--background"),
            calm: a.iter().any(|x| x == "--calm"),
            hush: a.iter().any(|x| x == "--hush"),
            speaker: a.iter().any(|x| x == "--speaker"),
            script: script.split(',').filter_map(|s| s.split_once(':').and_then(|(t, c)| Some((t.trim().parse().ok()?, c.to_string())))).collect(),
        });
    }
}
