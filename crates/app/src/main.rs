#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(unused))]

#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod decode;
#[cfg(windows)]
mod gfx;
#[cfg(windows)]
mod record;
#[cfg(windows)]
mod shot;
#[cfg(windows)]
mod source;
#[cfg(windows)]
mod stage;
#[cfg(windows)]
mod thin;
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

fn main() {
    #[cfg(windows)]
    thin::main();
}
