//! 窓を動かし、大きさを変えている間の全コマを調べる。
//! 待機画面は、上が紙の色、下が水の色で、境目は高さの 62 % にある。取り込んだ 1 コマごとに、
//! 中身がその大きさで描かれているかを確かめる。あわせて、同じプロセスの窓の数と位置のずれも測る。

use crate::window::*;
use std::sync::{Arc, Mutex};
use windows::core::*;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Default)]
struct Found {
    frames: usize,
    /// (何コマ目, 種類)
    bad: Vec<(usize, &'static str)>,
    sizes: std::collections::BTreeSet<(i32, i32)>,
    keep: Vec<(String, i32, i32, Vec<u8>)>,
}

struct Ship(ID3D11DeviceContext, ID3D11Device, Mutex<Option<ID3D11Texture2D>>);
unsafe impl Send for Ship {}

unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
    let v = &mut *(l.0 as *mut (u32, Vec<HWND>));
    let mut p = 0;
    GetWindowThreadProcessId(h, Some(&mut p));
    if p == v.0 && IsWindowVisible(h).as_bool() {
        v.1.push(h);
    }
    true.into()
}

pub fn run(class: &str, secs: f64, out: Option<String>) {
    unsafe {
        let hwnd = open(class);
        let pid = pid_of(class);
        let (dev, ctx, wdev) = device();
        let item = item_for(hwnd);
        // 大きめの枠で受け、窓の大きさが変わっても作り直さない
        let (pw, ph) = (1900, 1100);
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&wdev, DirectXPixelFormat::B8G8R8A8UIntNormalized, 3, SizeInt32 { Width: pw, Height: ph }).unwrap();
        let ses = pool.CreateCaptureSession(&item).unwrap();
        let _ = ses.SetIsBorderRequired(false);
        let _ = ses.SetIsCursorCaptureEnabled(false);
        let _ = ses.SetMinUpdateInterval(windows::Foundation::TimeSpan { Duration: 10_000 });
        let found = Arc::new(Mutex::new(Found::default()));
        let f2 = found.clone();
        let ship = Ship(ctx, dev, Mutex::new(None));
        pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |p, _| {
            let Ship(ctx, dev, stage) = &ship;
            let f = p.unwrap().TryGetNextFrame()?;
            let c = f.ContentSize()?;
            let t: ID3D11Texture2D = f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
            let mut st = stage.lock().unwrap();
            if st.is_none() {
                let mut d = D3D11_TEXTURE2D_DESC::default();
                t.GetDesc(&mut d);
                let sd = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, MiscFlags: 0, ..d };
                let mut n = None;
                dev.CreateTexture2D(&sd, None, Some(&mut n))?;
                *st = n;
            }
            let s = st.as_ref().unwrap();
            ctx.CopyResource(s, &t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(s, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let (w, h, pitch) = (c.Width.min(pw), c.Height.min(ph), m.RowPitch as usize);
            let px = std::slice::from_raw_parts(m.pData as *const u8, pitch * ph as usize);
            let at = |x: i32, y: i32| {
                let o = y as usize * pitch + x as usize * 4;
                [px[o] as i32, px[o + 1] as i32, px[o + 2] as i32]
            };
            let near = |a: [i32; 3], b: [i32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() <= 6);
            let mut g = f2.lock().unwrap();
            g.frames += 1;
            g.sizes.insert((w, h));
            let (paper, water) = (at(3, 60), at(3, h - 40));
            let y = (h as f32 * 0.62).round() as i32;
            let kind = if near(paper, water) {
                Some("部品が描かれていない")
            } else if !near(at(w - 3, h - 3), water) || !near(at(w - 3, h - 40), water) {
                Some("右下が埋まっていない")
            } else if !near(at(3, y - 5), paper) || !near(at(3, y + 5), water) || !near(at(w - 3, y - 5), paper) || !near(at(w - 3, y + 5), water) {
                Some("前の大きさのまま")
            } else {
                None
            };
            let n = g.frames;
            if let Some(k) = kind {
                g.bad.push((n, k));
            }
            if kind.is_some() && g.keep.len() < 4 || n % 200 == 100 && g.keep.len() < 8 {
                let b = (0..h as usize).flat_map(|y| px[y * pitch..y * pitch + w as usize * 4].to_vec()).collect();
                g.keep.push((format!("{n}{}", if kind.is_some() { "-bad" } else { "" }), w, h, b));
            }
            ctx.Unmap(s, 0);
            Ok(())
        })).unwrap();
        ses.StartCapture().unwrap();
        let t = std::time::Instant::now();
        let (mut looks, mut most, mut apart, mut worst) = (0u32, 0, 0u32, 0);
        while t.elapsed().as_secs_f64() < secs {
            let mut v = (pid, vec![]);
            let _ = EnumWindows(Some(each), LPARAM(&mut v as *mut _ as isize));
            looks += 1;
            most = most.max(v.1.len());
            // 重ねた窓があれば、本体とのずれを見る。続けて読む間に動くこともあるので、前後が同じときだけ比べる
            for h in v.1.iter().filter(|h| **h != hwnd) {
                let (mut a, mut b, mut a2) = (RECT::default(), RECT::default(), RECT::default());
                let _ = (GetWindowRect(hwnd, &mut a), GetWindowRect(*h, &mut b), GetWindowRect(hwnd, &mut a2));
                if a == a2 && a != b {
                    apart += 1;
                    worst = worst.max((a.left - b.left).abs()).max((a.top - b.top).abs()).max((a.right - b.right).abs());
                }
            }
            std::thread::sleep(std::time::Duration::from_micros(500));
        }
        let _ = ses.Close();
        let _ = pool.Close();
        let g = found.lock().unwrap();
        println!("windows in process: at most {most}, looks {looks}, apart {apart} times, worst {worst} px");
        println!("frames {} sizes {} bad {}", g.frames, g.sizes.len(), g.bad.len());
        for k in ["部品が描かれていない", "右下が埋まっていない", "前の大きさのまま"] {
            println!("  {k}: {}", g.bad.iter().filter(|b| b.1 == k).count());
        }
        if let Some(o) = out {
            for (n, w, h, b) in &g.keep {
                std::fs::write(format!("{o}-{n}.bgra"), b).unwrap();
                std::fs::write(format!("{o}-{n}.size"), format!("{w}x{h}")).unwrap();
            }
        }
    }
}
