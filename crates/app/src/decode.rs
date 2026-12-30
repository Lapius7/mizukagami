//! Media Foundation による H.264 / H.265 の復号。結果は GPU のテクスチャのまま渡す。

use crate::gfx::Gpu;
use receiver_core::bitstream::{Codec, SeqInfo};
use std::collections::VecDeque;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2DARRAY;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};

/// フレームと一緒に運ぶ時刻。
#[derive(Clone, Copy, Debug, Default)]
pub struct Stamp {
    pub seq: u64,
    pub remote_ns: u64,
    pub recv_ns: u64,
}

pub struct Frame {
    pub y: ID3D11ShaderResourceView,
    pub c: ID3D11ShaderResourceView,
    /// 手放すまで、復号器はこのテクスチャを使い回さない。
    _sample: IMFSample,
    pub tex_w: u32,
    pub tex_h: u32,
    pub depth: u8,
    pub info: SeqInfo,
    pub at: Stamp,
    pub decoded_ns: u64,
}

unsafe impl Send for Frame {}
unsafe impl Sync for Frame {}

pub struct Decoder {
    mft: IMFTransform,
    pub codec: Codec,
    info: SeqInfo,
    typed: bool,
    waiting: VecDeque<Stamp>,
    dev: ID3D11Device,
}

unsafe impl Send for Decoder {}

fn subtype(c: Codec) -> windows::core::GUID {
    match c {
        Codec::H264 => MFVideoFormat_H264,
        Codec::H265 => MFVideoFormat_HEVC,
    }
}

fn find(codec: Codec) -> Result<IMFTransform> {
    unsafe {
        if codec == Codec::H264 {
            return CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER);
        }
        let inp = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype(codec) };
        let (mut list, mut n) = (std::ptr::null_mut(), 0);
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&inp),
            None,
            &mut list,
            &mut n,
        )?;
        let mut found = Err(MF_E_TOPO_CODEC_NOT_FOUND.into());
        for i in 0..n as usize {
            if let Some(a) = std::ptr::read(list.add(i)) {
                if found.is_err() {
                    found = a.ActivateObject::<IMFTransform>();
                }
            }
        }
        CoTaskMemFree(Some(list as _));
        found
    }
}

/// この PC に H.265 の復号器があるか。
pub fn has_hevc() -> bool {
    find(Codec::H265).is_ok()
}

impl Decoder {
    pub fn new(gpu: &Gpu, codec: Codec, info: &SeqInfo) -> Result<Decoder> {
        unsafe {
            let mft = find(codec)?;
            let a = mft.GetAttributes()?;
            if a.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
                return Err(E_FAIL.into());
            }
            let _ = a.SetUINT32(&MF_LOW_LATENCY, 1);
            mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gpu.manager.as_raw() as usize)?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &subtype(codec))?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, (info.width as u64) << 32 | info.height as u64)?;
            t.SetUINT64(&MF_MT_FRAME_RATE, 60 << 32 | 1)?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mft.SetInputType(0, &t, 0)?;
            let mut d = Decoder { mft, codec, info: info.clone(), typed: false, waiting: VecDeque::new(), dev: gpu.dev.clone() };
            d.output_type()?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(d)
        }
    }

    /// 途中で解像度が変わるときに、以後のフレームの見える範囲や色を差し替える。
    pub fn set_info(&mut self, info: &SeqInfo) {
        self.info = info.clone();
    }

    fn output_type(&mut self) -> Result<()> {
        unsafe {
            if let Ok(o) = self.mft.GetOutputStreamAttributes(0) {
                let bind = D3D11_BIND_DECODER.0 | D3D11_BIND_SHADER_RESOURCE.0;
                let _ = o.SetUINT32(&MF_SA_D3D11_BINDFLAGS, bind as u32);
                let _ = o.SetUINT32(&MF_SA_MINIMUM_OUTPUT_SAMPLE_COUNT, 5);
                let _ = o.SetUINT32(&MF_SA_MINIMUM_OUTPUT_SAMPLE_COUNT_PROGRESSIVE, 5);
            }
            let mut i = 0;
            loop {
                let t = self.mft.GetOutputAvailableType(0, i)?;
                i += 1;
                let s = t.GetGUID(&MF_MT_SUBTYPE)?;
                if (s == MFVideoFormat_NV12 && self.info.bit_depth <= 8) || (s == MFVideoFormat_P010 && self.info.bit_depth > 8) {
                    self.mft.SetOutputType(0, &t, 0)?;
                    self.typed = true;
                    return Ok(());
                }
            }
        }
    }

    /// 1 フレーム分の Annex B を渡し、出来たフレームを `out` に足す。
    pub fn decode(&mut self, data: &[u8], at: Stamp, out: &mut Vec<Frame>) -> Result<()> {
        unsafe {
            let b = MFCreateMemoryBuffer(data.len() as u32)?;
            let mut p = std::ptr::null_mut();
            b.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            b.Unlock()?;
            b.SetCurrentLength(data.len() as u32)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&b)?;
            s.SetSampleTime(at.seq as i64 * 166_667)?;
            s.SetSampleDuration(166_667)?;
            self.waiting.push_back(at);
            if self.waiting.len() > 64 {
                self.waiting.pop_front();
            }
            match self.mft.ProcessInput(0, &s, 0) {
                Err(e) if e.code() == MF_E_NOTACCEPTING => {
                    self.drain(out)?;
                    self.mft.ProcessInput(0, &s, 0)?;
                }
                r => r?,
            }
            self.drain(out)
        }
    }

    fn drain(&mut self, out: &mut Vec<Frame>) -> Result<()> {
        unsafe {
            loop {
                let mut o = [MFT_OUTPUT_DATA_BUFFER::default()];
                let mut status = 0;
                let r = self.mft.ProcessOutput(0, &mut o, &mut status);
                let sample = std::mem::ManuallyDrop::take(&mut o[0].pSample);
                drop(std::mem::ManuallyDrop::take(&mut o[0].pEvents));
                match r {
                    Ok(()) => {
                        if let Some(s) = sample {
                            out.push(self.frame(s)?);
                        }
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.output_type()?,
                    Err(e) => return Err(e),
                }
            }
        }
    }

    fn frame(&mut self, sample: IMFSample) -> Result<Frame> {
        unsafe {
            let seq = sample.GetSampleTime().unwrap_or(0);
            let seq = ((seq + 80_000) / 166_667) as u64;
            // 出力されなかった古い時刻は捨てる
            while self.waiting.front().is_some_and(|w| w.seq < seq) {
                self.waiting.pop_front();
            }
            let at = self.waiting.pop_front().unwrap_or_default();
            let b: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut raw = std::ptr::null_mut();
            b.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
            let tex = ID3D11Texture2D::from_raw(raw);
            let slice = b.GetSubresourceIndex()?;
            let mut d = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut d);
            let deep = d.Format == DXGI_FORMAT_P010;
            let view = |f: DXGI_FORMAT| -> Result<ID3D11ShaderResourceView> {
                let mut v = D3D11_SHADER_RESOURCE_VIEW_DESC { Format: f, ..Default::default() };
                v.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2DARRAY;
                v.Anonymous.Texture2DArray =
                    D3D11_TEX2D_ARRAY_SRV { MostDetailedMip: 0, MipLevels: 1, FirstArraySlice: slice, ArraySize: 1 };
                let mut s = None;
                self.dev.CreateShaderResourceView(&tex, Some(&v), Some(&mut s))?;
                Ok(s.unwrap())
            };
            let (fy, fc) = if deep {
                (DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM)
            } else {
                (DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM)
            };
            Ok(Frame {
                y: view(fy)?,
                c: view(fc)?,
                _sample: sample,
                tex_w: d.Width,
                tex_h: d.Height,
                depth: if deep { 10 } else { 8 },
                info: self.info.clone(),
                at,
                decoded_ns: receiver_core::clock::now_ns(),
            })
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
        }
    }
}
