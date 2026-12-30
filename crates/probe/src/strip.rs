//! 窓を続けて取り込み、4 分の 1 に縮めた連続写真にする。切断や復帰の間に、黒い画面や跳ねがないかを見る。

use crate::window::*;
use std::io::Write;
use std::sync::{Arc, Mutex};
use windows::core::*;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;

const W: usize = 1280;
const H: usize = 960;
const K: usize = 4;

struct Tape {
    file: std::fs::File,
    start: std::time::Instant,
    next: f64,
    frames: usize,
    dark: usize,
    size: (i32, i32),
    log: Vec<String>,
}
struct Ship(ID3D11DeviceContext, ID3D11Device, Mutex<Option<ID3D11Texture2D>>);
unsafe impl Send for Ship {}

pub fn run(class: &str, secs: f64, every: f64, out: String) {
    unsafe {
        let hwnd = open(class);
        let (dev, ctx, wdev) = device();
        let item = item_for(hwnd);
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&wdev, DirectXPixelFormat::B8G8R8A8UIntNormalized, 3, SizeInt32 { Width: W as i32, Height: H as i32 }).unwrap();
        let ses = pool.CreateCaptureSession(&item).unwrap();
        let _ = ses.SetIsBorderRequired(false);
        let _ = ses.SetIsCursorCaptureEnabled(false);
        let _ = ses.SetMinUpdateInterval(windows::Foundation::TimeSpan { Duration: 10_000 });
        let tape = Arc::new(Mutex::new(Tape { file: std::fs::File::create(format!("{out}.raw")).unwrap(), start: std::time::Instant::now(), next: 0.0, frames: 0, dark: 0, size: (0, 0), log: vec![] }));
        let t2 = tape.clone();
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
            let pitch = m.RowPitch as usize;
            let px = std::slice::from_raw_parts(m.pData as *const u8, pitch * H);
            let (w, h) = ((c.Width as usize).min(W), (c.Height as usize).min(H));
            let mut g = t2.lock().unwrap();
            let at = g.start.elapsed().as_secs_f64();
            g.frames += 1;
            let mut lit = 0usize;
            let mut b = vec![0u8; W / K * (H / K) * 3];
            for y in 0..H / K {
                for x in 0..W / K {
                    let o = y * K * pitch + x * K * 4;
                    let q = (y * (W / K) + x) * 3;
                    if x * K < w && y * K < h {
                        b[q..q + 3].copy_from_slice(&px[o..o + 3]);
                        lit += (px[o].max(px[o + 1]).max(px[o + 2]) > 24) as usize;
                    } else {
                        b[q..q + 3].copy_from_slice(&[90, 90, 90]);
                    }
                }
            }
            // ほとんど真っ黒なコマ
            if lit * 50 < w * h / K / K {
                g.dark += 1;
                if g.log.len() < 40 {
                    g.log.push(format!("dark at {at:.3}"));
                }
            }
            if g.size != (c.Width, c.Height) {
                g.size = (c.Width, c.Height);
                if g.log.len() < 40 {
                    g.log.push(format!("size {}x{} at {at:.3}", c.Width, c.Height));
                }
            }
            if at >= g.next {
                g.next = at.max(g.next + every) ;
                let _ = g.file.write_all(&b);
            }
            ctx.Unmap(s, 0);
            Ok(())
        })).unwrap();
        ses.StartCapture().unwrap();
        std::thread::sleep(std::time::Duration::from_secs_f64(secs));
        let _ = ses.Close();
        let _ = pool.Close();
        let g = tape.lock().unwrap();
        println!("frames {} dark {} ({}x{} per picture)", g.frames, g.dark, W / K, H / K);
        g.log.iter().for_each(|l| println!("  {l}"));
    }
}
