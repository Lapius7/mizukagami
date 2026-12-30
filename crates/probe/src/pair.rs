//! 本体の窓と、上に重ねた窓の位置と表示を短い間隔で見比べる。
//! 重ねた窓が見えているのに本体とずれている、本体が見えないのに残っている、取り込みから外れていない、の 3 つを数える。

use crate::window::*;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn run(class: &str, over: &str, secs: f64) {
    unsafe {
        let main = open(class);
        let name = HSTRING::from(over);
        let Ok(lid) = FindWindowW(&name, None) else { return println!("重ねた窓がない") };
        let rect = |h| {
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            (r.left, r.top, r.right, r.bottom)
        };
        let client = |h| {
            let (mut r, mut p) = (RECT::default(), POINT::default());
            let _ = GetClientRect(h, &mut r);
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(h, &mut p);
            (p.x, p.y, p.x + r.right, p.y + r.bottom)
        };
        let (t0, mut seen, mut all, mut off, mut left, mut bare) = (qpc_ms(), 0, 0, 0, 0, 0);
        let mut last = String::new();
        while qpc_ms() - t0 < secs * 1000.0 && IsWindow(Some(main)).as_bool() {
            // 測っている間に動いた回は、前後の値が違うので数えない
            let a = client(main);
            let (shown, r, icon) = (IsWindowVisible(lid).as_bool(), rect(lid), IsIconic(main).as_bool());
            let same = client(main) == a && IsIconic(main).as_bool() == icon && IsWindowVisible(lid).as_bool() == shown;
            if same {
                all += 1;
                seen += shown as u32;
                off += (shown && !icon && r != a) as u32;
                left += (shown && (icon || !IsWindowVisible(main).as_bool())) as u32;
                let mut aff = 0;
                let _ = GetWindowDisplayAffinity(lid, &mut aff);
                bare += (shown && aff != WDA_EXCLUDEFROMCAPTURE.0) as u32;
                let top = |h| GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
                let now = format!("over={} main={} {} minimized={icon} topmost={}/{}", shown as u8, IsWindowVisible(main).as_bool() as u8, if !shown || r == a { "same" } else { "OFF" }, top(main), top(lid));
                if now != last {
                    println!("{:7.3} {now} main={a:?}", (qpc_ms() - t0) / 1000.0);
                    last = now;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        println!("samples {all} shown {seen} off {off} left {left} not-excluded {bare} over-alive-after-main {}", !IsWindow(Some(main)).as_bool() && IsWindow(Some(lid)).as_bool());
    }
}
