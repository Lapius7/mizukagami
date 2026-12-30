//! 静止画。PNG での保存とクリップボードへのコピー。

use crate::gfx::{Compositor, Gpu};
use crate::record::draw;
use crate::stage::Scene;
use std::path::Path;
use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::{E_FAIL, GENERIC_WRITE, HANDLE, HWND};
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
    let sizes = scene.sizes(&frames);
    let (cw, ch) = (scene.size.0 as f32, scene.size.1 as f32);
    let i = sizes.iter().position(|s| s.is_some()).ok_or(E_FAIL)?;
    let rects = scene.layers(&frames, (cw, ch), |r| r.map(|r| r.map(|r| (r, 1.0))));
    let scale = sizes[i].unwrap().1 / rects.first().ok_or(E_FAIL)?.rect.h.max(1.0);
    let scale = scale.min(8192.0 / cw.max(ch));
    let (w, h) = ((cw * scale).round().max(1.0) as u32, (ch * scale).round().max(1.0) as u32);
    let t = gpu.target(w, h, DXGI_FORMAT_B8G8R8A8_UNORM)?;
    let comp = Compositor::new(gpu)?;
    draw(gpu, &comp, &t.rtv, (w as f32, h as f32), scene);
    let _g = gpu.draw.lock().unwrap();
    let (w, h, mut px) = gpu.read_back(&t.tex)?;
    px.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    Ok(Image { w, h, px })
}

fn encode(img: &Image, to: &IStream) -> Result<()> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let e = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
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
        encode(img, &windows::core::Interface::cast(&s)?)
    }
}

/// PNG と DIB の両方を置き、貼り付け先を選ばないようにする。
pub fn copy(img: &Image, owner: HWND) -> Result<()> {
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
        encode(img, &s)?;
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
