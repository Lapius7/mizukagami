//! 静止画。PNG か JPEG での保存とクリップボードへのコピー。

use crate::gfx::{Backdrop, Compositor, Finish, Gpu, Target};
use crate::record::draw;
use crate::stage::Scene;
use std::path::Path;
use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::{E_FAIL, GENERIC_READ, GENERIC_WRITE, HANDLE, HWND};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BITMAPV5HEADER, BI_BITFIELDS};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream};
use windows::Win32::System::Com::{CoCreateInstance, IStream, CLSCTX_INPROC_SERVER, STREAM_SEEK_SET};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_DIBV5;

pub struct Image {
    pub w: u32,
    pub h: u32,
    /// 上から下への BGRA。
    pub px: Vec<u8>,
}

/// 画面の合成結果を、主画面の映像が元の大きさになる倍率で撮る。
pub fn take(gpu: &Gpu, scene: &Scene) -> Result<Image> {
    let frames = scene.frames();
    let (cw, ch) = (scene.size.0 as f32, scene.size.1 as f32);
    let rects = scene.layers(&frames, (cw, ch));
    let l = rects.first().ok_or(E_FAIL)?;
    let own = l.view.size(l.frame.info.width as f32, l.frame.info.height as f32);
    let scale = own.1 / l.rect.h.max(1.0);
    let scale = scale.min(8192.0 / cw.max(ch));
    // 窓の大きさは画素で丸まっているので、映像とほぼ同じになったら映像に合わせる。1 画素の差で引き伸ばさない
    let snap = |v: f32, own: f32| if (v - own).abs() <= 3.0 { own } else { v }.round().max(1.0) as u32;
    let (w, h) = (snap(cw * scale, own.0), snap(ch * scale, own.1));
    let t = gpu.target(w, h, DXGI_FORMAT_B8G8R8A8_UNORM)?;
    let comp = Compositor::new(gpu)?;
    draw(gpu, &comp, &t.rtv, (w as f32, h as f32), scene);
    let _g = gpu.draw.lock().unwrap();
    let (w, h, mut px) = gpu.read_back(&t.tex)?;
    px.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    Ok(Image { w, h, px })
}

/// 1 台分だけを、元の大きさで撮る。切り抜きと向き、色は反映し、縁取りは付けない。
pub fn take_one(gpu: &Gpu, scene: &Scene, i: usize) -> Result<Image> {
    let mut s = scene.clone();
    s.sources = [scene.sources[i].clone(), None];
    s.finish[0] = Finish { style: Default::default(), ..scene.finish[i] };
    s.back = Backdrop::Black;
    let f = s.frames();
    let v = s.views(&f)[0];
    let (w, h) = f[0].as_ref().map(|f| v.size(f.info.width as f32, f.info.height as f32)).ok_or(E_FAIL)?;
    s.size = (w.round() as u32, h.round() as u32);
    take(gpu, &s)
}

/// 余白に敷く画像を読む。
pub fn load(gpu: &Gpu, path: &Path) -> Result<Target> {
    load_at(gpu, path, None)
}
/// 大きさを決めて読む。
pub fn load_at(gpu: &Gpu, path: &Path, size: Option<(u32, u32)>) -> Result<Target> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let d = f.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let src = d.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        src.GetSize(&mut w, &mut h)?;
        if w == 0 || h == 0 || w as u64 * h as u64 > 200_000_000 {
            return Err(E_FAIL.into());
        }
        // 画面より細かくしても見えないので、長い辺を 2560 までに縮める
        let k = (2560.0 / w.max(h) as f64).min(1.0);
        let (w, h) = size.unwrap_or((((w as f64 * k) as u32).max(1), ((h as f64 * k) as u32).max(1)));
        let s = f.CreateBitmapScaler()?;
        s.Initialize(&src, w, h, WICBitmapInterpolationModeFant)?;
        let c = f.CreateFormatConverter()?;
        c.Initialize(&s, &GUID_WICPixelFormat32bppBGR, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut px = vec![0u8; w as usize * h as usize * 4];
        c.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
        upload(gpu, w, h, &px)
    }
}

/// 画素を、画面の部品から使える絵にする。
pub fn upload(gpu: &Gpu, w: u32, h: u32, px: &[u8]) -> Result<Target> {
    let t = gpu.shared(w, h)?;
    let _g = gpu.draw.lock().unwrap();
    unsafe {
        gpu.ctx.UpdateSubresource(&t.tex, 0, None, px.as_ptr() as *const _, w * 4, 0);
        gpu.ctx.Flush();
    }
    Ok(t)
}

/// 通知に添える、小さくした絵。
pub fn small(gpu: &Gpu, i: &Image) -> Result<Target> {
    let k = (i.w.max(i.h) as f32 / 720.0).max(1.0);
    let (w, h) = (((i.w as f32 / k) as u32).max(1), ((i.h as f32 / k) as u32).max(1));
    let mut px = vec![255u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let span = |v: u32, all: u32| ((v as f32 * k) as u32, (((v + 1) as f32 * k) as u32).min(all));
            let ((x0, x1), (y0, y1)) = (span(x, i.w), span(y, i.h));
            let (mut sum, mut n) = ([0u32; 3], 0);
            for v in y0..y1.max(y0 + 1).min(i.h) {
                for u in x0..x1.max(x0 + 1).min(i.w) {
                    let a = ((v * i.w + u) * 4) as usize;
                    (0..3).for_each(|c| sum[c] += i.px[a + c] as u32);
                    n += 1;
                }
            }
            let a = ((y * w + x) * 4) as usize;
            (0..3).for_each(|c| px[a + c] = (sum[c] / n.max(1)) as u8);
        }
    }
    upload(gpu, w, h, &px)
}

fn encode(img: &Image, to: &IStream, jpeg: bool) -> Result<()> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let e = f.CreateEncoder(if jpeg { &GUID_ContainerFormatJpeg } else { &GUID_ContainerFormatPng }, std::ptr::null())?;
        e.Initialize(to, WICBitmapEncoderNoCache)?;
        let mut fr = None;
        e.CreateNewFrame(&mut fr, std::ptr::null_mut())?;
        let fr = fr.unwrap();
        fr.Initialize(None)?;
        fr.SetSize(img.w, img.h)?;
        let mut fmt = GUID_WICPixelFormat24bppBGR;
        fr.SetPixelFormat(&mut fmt)?;
        let src = f.CreateBitmapFromMemory(img.w, img.h, &GUID_WICPixelFormat32bppBGR, img.w * 4, &img.px)?;
        let conv = f.CreateFormatConverter()?;
        conv.Initialize(&src, &fmt, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        fr.WriteSource(&conv, std::ptr::null())?;
        fr.Commit()?;
        e.Commit()
    }
}

pub fn save(img: &Image, path: &Path) -> Result<()> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let s = f.CreateStream()?;
        s.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
        let jpeg = path.extension().is_some_and(|e| e == "jpg");
        encode(img, &windows::core::Interface::cast(&s)?, jpeg)
    }
}

/// PNG と DIB の両方を置き、貼り付け先を選ばないようにする。
pub fn copy(img: &Image) -> Result<()> {
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::*;
        // クリップボードの持ち主になるだけの、見えない窓
        let owner = CreateWindowExW(Default::default(), w!("STATIC"), None, Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)?;
        let r = put_all(img, owner);
        let _ = DestroyWindow(owner);
        r
    }
}

fn put_all(img: &Image, owner: HWND) -> Result<()> {
    unsafe {
        let put = |b: &[&[u8]]| -> Result<windows::Win32::Foundation::HGLOBAL> {
            let g = GlobalAlloc(GMEM_MOVEABLE, b.iter().map(|b| b.len()).sum())?;
            let mut p = GlobalLock(g) as *mut u8;
            for x in b {
                std::ptr::copy_nonoverlapping(x.as_ptr(), p, x.len());
                p = p.add(x.len());
            }
            let _ = GlobalUnlock(g);
            Ok(g)
        };
        let s: IStream = CreateStreamOnHGlobal(Default::default(), true)?;
        encode(img, &s, false)?;
        let mut n = 0;
        s.Seek(0, windows::Win32::System::Com::STREAM_SEEK_END, Some(&mut n))?;
        s.Seek(0, STREAM_SEEK_SET, None)?;
        let m = GetHGlobalFromStream(&s)?;
        let png = std::slice::from_raw_parts(GlobalLock(m) as *const u8, n as usize).to_vec();
        let _ = GlobalUnlock(m);
        let h = BITMAPV5HEADER {
            bV5Size: size_of::<BITMAPV5HEADER>() as u32,
            bV5Width: img.w as i32,
            bV5Height: img.h as i32,
            bV5Planes: 1,
            bV5BitCount: 32,
            bV5Compression: BI_BITFIELDS,
            bV5SizeImage: img.w * img.h * 4,
            bV5RedMask: 0xff0000,
            bV5GreenMask: 0xff00,
            bV5BlueMask: 0xff,
            bV5AlphaMask: 0xff000000,
            bV5CSType: 0x73524742, // sRGB
            ..Default::default()
        };
        let head = std::slice::from_raw_parts(&h as *const _ as *const u8, size_of_val(&h));
        // DIB は下の行から並べる
        let rows: Vec<&[u8]> = img.px.chunks_exact(img.w as usize * 4).rev().collect();
        let dib = put(&[&[head][..], &rows].concat())?;
        let mut open = OpenClipboard(Some(owner));
        for _ in 0..10 {
            if open.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            open = OpenClipboard(Some(owner));
        }
        open?;
        let r = (|| {
            EmptyClipboard()?;
            SetClipboardData(CF_DIBV5.0 as u32, Some(HANDLE(dib.0)))?;
            let f = RegisterClipboardFormatW(w!("PNG"));
            SetClipboardData(f, Some(HANDLE(put(&[&png])?.0)))?;
            Ok(())
        })();
        let _ = CloseClipboard();
        r
    }
}
