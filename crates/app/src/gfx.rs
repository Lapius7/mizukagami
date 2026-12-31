//! D3D11 の装置と、映像を重ねて描く部分。画面にも録画にも同じ描き方を使う。

use crate::decode::Frame;
use receiver_core::layout::{Rect, View};
use receiver_core::settings::Style;
use std::sync::{Arc, Mutex};
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Media::MediaFoundation::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Adapter {
    pub name: String,
    pub luid: i64,
}

fn luid(l: LUID) -> i64 {
    (l.HighPart as i64) << 32 | l.LowPart as i64
}

fn each_adapter() -> Vec<(IDXGIAdapter1, Adapter)> {
    let mut v: Vec<(IDXGIAdapter1, Adapter)> = vec![];
    unsafe {
        let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else { return v };
        let mut i = 0;
        while let Ok(a) = f.EnumAdapters1(i) {
            i += 1;
            let Ok(d) = a.GetDesc1() else { continue };
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let n = d.Description.iter().position(|c| *c == 0).unwrap_or(d.Description.len());
            let a2 = Adapter { name: String::from_utf16_lossy(&d.Description[..n]), luid: luid(d.AdapterLuid) };
            if !v.iter().any(|x| x.1.luid == a2.luid) {
                v.push((a, a2));
            }
        }
    }
    v
}

pub fn adapters() -> Vec<Adapter> {
    each_adapter().into_iter().map(|a| a.1).collect()
}

pub struct Gpu {
    pub dev: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub manager: IMFDXGIDeviceManager,
    pub name: String,
    /// 画面の部品を描く装置。文字の準備などで長く掛かることがあり、映像と同じ装置で描くと復号まで止まる。
    pub side: ID3D11Device,
    side_ctx: ID3D11DeviceContext,
    /// 描画の状態を触る区間の排他。復号器は映像用の別の口を使うので待たせない。
    pub draw: Mutex<()>,
}

unsafe impl Send for Gpu {}
unsafe impl Sync for Gpu {}

/// Wine での点検。装置を 1 つだけ使い、復号と取り込みの除外は無いものとして動かす。
pub fn one_device() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::args().any(|a| a == "--one-device"))
}

impl Gpu {
    /// `name` を含むアダプターを使う。空なら画面を出しているもの。
    pub fn new(name: &str) -> Result<Gpu> {
        let all = each_adapter();
        let pick = all.iter().find(|a| !name.is_empty() && a.1.name == name).or(all.first());
        unsafe {
            let (mut dev, mut ctx) = (None, None);
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let (adapter, kind) = match pick {
                Some(p) => (Some(p.0.cast::<IDXGIAdapter>()?), D3D_DRIVER_TYPE_UNKNOWN),
                None => (None, D3D_DRIVER_TYPE_HARDWARE),
            };
            D3D11CreateDevice(
                adapter.as_ref(),
                kind,
                HMODULE::default(),
                flags,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )?;
            let (dev, ctx) = (dev.unwrap(), ctx.unwrap());
            let _ = dev.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let _ = dev.cast::<IDXGIDevice1>()?.SetMaximumFrameLatency(1);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&dev, token)?;
            let name = pick.map(|p| p.1.name.clone()).unwrap_or_default();
            let (mut side, mut side_ctx) = (None, None);
            D3D11CreateDevice(adapter.as_ref(), kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, Some(&levels), D3D11_SDK_VERSION, Some(&mut side), None, Some(&mut side_ctx))?;
            let (mut side, mut side_ctx) = (side.unwrap(), side_ctx.unwrap());
            // 装置の間で絵を渡せない環境(Wine)でも、画面の点検だけはできるようにする
            if one_device() {
                (side, side_ctx) = (dev.clone(), ctx.clone());
            }
            Ok(Gpu { dev, ctx, side, side_ctx, manager, name, draw: Mutex::new(()) })
        }
    }
    pub fn lost(&self) -> bool {
        unsafe { self.dev.GetDeviceRemovedReason().is_err() || self.side.GetDeviceRemovedReason().is_err() }
    }
    pub fn target(&self, w: u32, h: u32, format: DXGI_FORMAT) -> Result<Target> {
        self.make(w, h, format, false)
    }
    /// 映像の装置と部品の装置の、両方から使える絵。
    pub fn shared(&self, w: u32, h: u32) -> Result<Target> {
        self.make(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, true)
    }
    /// 部品の装置に頼んだ描画が終わるまで待つ。終わる前に映像の装置で使うと、描きかけが見える。
    pub fn finish_side(&self) {
        unsafe {
            let mut q = None;
            let d = D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 };
            if self.side.CreateQuery(&d, Some(&mut q)).is_err() {
                return;
            }
            let q = q.unwrap();
            self.side_ctx.End(&q);
            self.side_ctx.Flush();
            let t = receiver_core::clock::now_ns();
            let mut done = windows::core::BOOL(0);
            while !done.as_bool() && receiver_core::clock::now_ns() - t < 100_000_000 {
                if self.side_ctx.GetData(&q, Some(&mut done as *mut _ as *mut _), 4, 0).is_err() {
                    return;
                }
                if !done.as_bool() {
                    std::thread::sleep(std::time::Duration::from_micros(200));
                }
            }
        }
    }
    fn make(&self, w: u32, h: u32, format: DXGI_FORMAT, shared: bool) -> Result<Target> {
        unsafe {
            let d = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                MiscFlags: if shared { D3D11_RESOURCE_MISC_SHARED.0 as u32 } else { 0 },
                ..Default::default()
            };
            let (mut tex, mut rtv, mut srv) = (None, None, None);
            self.dev.CreateTexture2D(&d, None, Some(&mut tex))?;
            let tex = tex.unwrap();
            self.dev.CreateRenderTargetView(&tex, None, Some(&mut rtv))?;
            self.dev.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
            let side = if shared && self.side == self.dev {
                Some(tex.clone())
            } else if shared {
                let h = tex.cast::<IDXGIResource>()?.GetSharedHandle()?;
                let mut t: Option<ID3D11Texture2D> = None;
                self.side.OpenSharedResource(h, &mut t)?;
                t
            } else {
                None
            };
            Ok(Target { tex, side, rtv: rtv.unwrap(), srv: srv.unwrap(), w, h })
        }
    }
    /// 描いた結果を読み出す(BGRA、行の詰め物なし)。
    pub fn read_back(&self, tex: &ID3D11Texture2D) -> Result<(u32, u32, Vec<u8>)> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut d);
            d.Usage = D3D11_USAGE_STAGING;
            d.BindFlags = 0;
            d.MiscFlags = 0;
            d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut s = None;
            self.dev.CreateTexture2D(&d, None, Some(&mut s))?;
            let s = s.unwrap();
            self.ctx.CopyResource(&s, tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&s, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let mut out = Vec::with_capacity((d.Width * d.Height * 4) as usize);
            for y in 0..d.Height as usize {
                let row = (m.pData as *const u8).add(y * m.RowPitch as usize);
                out.extend_from_slice(std::slice::from_raw_parts(row, d.Width as usize * 4));
            }
            self.ctx.Unmap(&s, 0);
            Ok((d.Width, d.Height, out))
        }
    }
}

pub struct Target {
    pub tex: ID3D11Texture2D,
    /// 部品の装置から見た、同じ絵。
    pub side: Option<ID3D11Texture2D>,
    pub rtv: ID3D11RenderTargetView,
    pub srv: ID3D11ShaderResourceView,
    pub w: u32,
    pub h: u32,
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Target({}x{})", self.w, self.h)
    }
}

unsafe impl Send for Target {}
unsafe impl Sync for Target {}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Constants {
    rect: [f32; 4],
    map_u: [f32; 4],
    map_v: [f32; 4],
    row_r: [f32; 4],
    row_g: [f32; 4],
    row_b: [f32; 4],
    shape: [f32; 4],
    size: [f32; 4],
    edge: [f32; 4],
    mode: [f32; 4],
    tone: [f32; 4],
    more: [f32; 4],
}

/// 映像 1 つの色と縁取り。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Finish {
    pub tone: [f32; 5],
    pub style: Style,
    /// 補間を省いて軽くする。
    pub fast: bool,
}

impl Default for Finish {
    fn default() -> Finish {
        Finish { tone: [0.0; 5], style: Style::default(), fast: false }
    }
}

/// 重ねる 1 枚。
pub struct Layer<'a> {
    pub frame: &'a Frame,
    pub view: View,
    pub rect: Rect,
    pub radius: f32,
    pub alpha: f32,
    pub finish: Finish,
    /// 重ねるぼかした絵と、その濃さ。
    pub soft: Option<(&'a Target, f32)>,
    pub case: Option<Case>,
}

/// 映像を囲む、端末の形。
#[derive(Clone, Copy, Debug)]
pub struct Case {
    pub edge: f32,
    pub body: [f32; 3],
    pub glass: [f32; 3],
    /// ガラスの上に出す映像の濃さ。
    pub pic: f32,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Backdrop {
    #[default]
    Black,
    Color([f32; 3]),
    Blur,
    Image(Arc<Target>),
}

/// 同じ絵かどうかだけを見る。
impl PartialEq for Target {
    fn eq(&self, o: &Target) -> bool {
        self.tex == o.tex
    }
}

fn clip_rect(r: &Rect, w: f32, h: f32) -> [f32; 4] {
    [r.x / w * 2.0 - 1.0, 1.0 - r.y / h * 2.0, r.right() / w * 2.0 - 1.0, 1.0 - r.bottom() / h * 2.0]
}

/// 枠の太さ(画素)。映像の大きさに合わせる。
pub fn edge_width(r: Rect, v: f32) -> f32 {
    (r.w.min(r.h) * 0.04 * v).max(1.0)
}

pub struct Compositor {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    blur: ID3D11PixelShader,
    flat: ID3D11PixelShader,
    soft: ID3D11PixelShader,
    image: ID3D11PixelShader,
    shade: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    constants: ID3D11Buffer,
    blend: ID3D11BlendState,
    small: [Target; 2],
}

unsafe impl Send for Compositor {}

/// YUV から RGB への行列。最後の列は定数。
fn color(matrix: u8, full: bool, depth: u8) -> [[f32; 4]; 3] {
    let (kr, kb) = match matrix {
        5 | 6 => (0.299, 0.114),
        9 | 10 => (0.2627, 0.0593),
        _ => (0.2126, 0.0722),
    };
    let kg = 1.0 - kr - kb;
    let max = ((1u32 << depth) - 1) as f32;
    let step = (1u32 << (depth - 8)) as f32;
    let (ys, yo, cs) = if full {
        (1.0, 0.0, 1.0)
    } else {
        (max / (219.0 * step), 16.0 * step / max, max / (224.0 * step))
    };
    // P010 は 16 ビットの上位 10 ビットに値が入る
    let g = if depth > 8 { 65535.0 / (max * 64.0) } else { 1.0 };
    let co = 128.0 * step / max;
    let row = |u: f32, v: f32| [ys * g, u * cs * g, v * cs * g, -ys * yo - (u + v) * cs * co];
    let (rv, bu) = (2.0 * (1.0 - kr), 2.0 * (1.0 - kb));
    [row(0.0, rv), row(-bu * kb / kg, -rv * kr / kg), row(bu, 0.0)]
}

impl Compositor {
    pub fn new(gpu: &Gpu) -> Result<Compositor> {
        unsafe {
            let d = &gpu.dev;
            let (mut vs, mut ps, mut blur, mut flat, mut soft, mut sampler, mut constants, mut blend) = (None, None, None, None, None, None, None, None);
            let (mut image, mut shade) = (None, None);
            d.CreatePixelShader(include_bytes!("../shaders/image.cso"), None, Some(&mut image))?;
            d.CreatePixelShader(include_bytes!("../shaders/shade.cso"), None, Some(&mut shade))?;
            d.CreateVertexShader(include_bytes!("../shaders/vs.cso"), None, Some(&mut vs))?;
            d.CreatePixelShader(include_bytes!("../shaders/ps.cso"), None, Some(&mut ps))?;
            d.CreatePixelShader(include_bytes!("../shaders/blur.cso"), None, Some(&mut blur))?;
            d.CreatePixelShader(include_bytes!("../shaders/flat.cso"), None, Some(&mut flat))?;
            d.CreatePixelShader(include_bytes!("../shaders/soft.cso"), None, Some(&mut soft))?;
            let s = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                ..Default::default()
            };
            d.CreateSamplerState(&s, Some(&mut sampler))?;
            let b = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<Constants>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            d.CreateBuffer(&b, None, Some(&mut constants))?;
            let mut bd = D3D11_BLEND_DESC::default();
            bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            d.CreateBlendState(&bd, Some(&mut blend))?;
            let small = [gpu.target(96, 54, DXGI_FORMAT_B8G8R8A8_UNORM)?, gpu.target(96, 54, DXGI_FORMAT_B8G8R8A8_UNORM)?];
            Ok(Compositor {
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                blur: blur.unwrap(),
                flat: flat.unwrap(),
                soft: soft.unwrap(),
                image: image.unwrap(),
                shade: shade.unwrap(),
                sampler: sampler.unwrap(),
                constants: constants.unwrap(),
                blend: blend.unwrap(),
                small,
            })
        }
    }

    unsafe fn begin(&self, c: &ID3D11DeviceContext, rtv: &ID3D11RenderTargetView, w: f32, h: f32) {
        c.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
        c.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w, Height: h, MaxDepth: 1.0, ..Default::default() }]));
        c.OMSetBlendState(&self.blend, None, u32::MAX);
        c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
        c.IASetInputLayout(None);
        c.VSSetShader(&self.vs, None);
        c.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
        c.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
        c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
        c.PSSetShader(&self.ps, None);
    }

    unsafe fn draw_one(&self, c: &ID3D11DeviceContext, k: &Constants, srv: &[Option<ID3D11ShaderResourceView>]) {
        c.UpdateSubresource(&self.constants, 0, None, k as *const _ as *const _, 0, 0);
        c.PSSetShaderResources(0, Some(srv));
        c.Draw(4, 0);
    }

    fn constants(l: &Layer, w: f32, h: f32) -> Constants {
        let f = l.frame;
        let m = l.view.map();
        let r = l.rect;
        let [row_r, row_g, row_b] = color(f.info.matrix, f.info.full_range, f.depth);
        Constants {
            rect: clip_rect(&r, w, h),
            map_u: [m[0], m[1], m[2], 0.0],
            map_v: [m[3], m[4], m[5], 0.0],
            row_r,
            row_g,
            row_b,
            shape: [r.w, r.h, l.radius, l.alpha],
            size: [f.tex_w as f32, f.tex_h as f32, f.info.width as f32, f.info.height as f32],
            edge: {
                let s = &l.finish.style;
                let c = |k: u32| (s.color >> k & 255) as f32 / 255.0;
                [c(16), c(8), c(0), if s.edge > 0.0 { edge_width(r, s.edge) } else { 0.0 }]
            },
            mode: [(f.info.primaries == 12) as u8 as f32, 0.0, l.finish.fast as u8 as f32, 0.0],
            tone: { let t = &l.finish.tone; [t[0], t[1], t[2], t[3]] },
            more: [l.finish.tone[4], 0.0, 0.0, 0.0],
        }
    }

    /// 背景を塗り、`layers` を下から順に重ねる。画面の部品の絵 `ui` は最後に載せるが、`under` なら映像の下に敷く。
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, gpu: &Gpu, rtv: &ID3D11RenderTargetView, w: f32, h: f32, back: &Backdrop, layers: &[Layer], ui: Option<&Target>, under: bool) {
        let _g = gpu.draw.lock().unwrap();
        let c = &gpu.ctx;
        unsafe {
            let fill = match back {
                Backdrop::Color(c) => [c[0], c[1], c[2], 1.0],
                _ => [0.0, 0.0, 0.0, 1.0],
            };
            let covers = layers.iter().any(|l| {
                l.alpha >= 1.0 && l.radius == 0.0 && l.rect.x <= 0.0 && l.rect.y <= 0.0 && l.rect.right() >= w && l.rect.bottom() >= h
            });
            let blur = layers.first().filter(|_| *back == Backdrop::Blur && !covers);
            if let Some(l) = blur {
                self.backdrop(c, l);
            }
            c.ClearRenderTargetView(rtv, &fill);
            self.begin(c, rtv, w, h);
            if let Some(l) = blur {
                c.PSSetShader(&self.blur, None);
                let k = Constants { mode: [0.0, 0.55 * l.alpha, 0.0, 1.0 / 54.0], ..full() };
                self.draw_one(c, &k, &[Some(self.small[1].srv.clone())]);
                c.PSSetShader(&self.ps, None);
            }
            if let Backdrop::Image(t) = back {
                if !covers {
                    // 縦横比を保ったまま、余白がなくなるまで広げる
                    let s = (w / t.w as f32).max(h / t.h as f32);
                    let (u, v) = (w / (t.w as f32 * s), h / (t.h as f32 * s));
                    c.PSSetShader(&self.image, None);
                    let k = Constants { map_u: [u, 0.0, (1.0 - u) / 2.0, 0.0], map_v: [0.0, v, (1.0 - v) / 2.0, 0.0], ..full() };
                    self.draw_one(c, &k, &[Some(t.srv.clone())]);
                    c.PSSetShader(&self.ps, None);
                }
            }
            let page = |on: bool| {
                if let Some(t) = ui.filter(|_| on) {
                    c.PSSetShader(&self.flat, None);
                    self.draw_one(c, &full(), &[Some(t.srv.clone())]);
                    c.PSSetShader(&self.ps, None);
                }
            };
            page(under);
            for l in layers.iter().filter(|l| l.rect.w > 0.0 && l.rect.h > 0.0 && l.alpha > 0.0) {
                let s = l.finish.style.shadow;
                if s > 0.0 {
                    let g = (l.rect.w.min(l.rect.h) * 0.12).clamp(6.0, 60.0);
                    let q = Rect::new(l.rect.x - g, l.rect.y - g + g * 0.25, l.rect.w + g * 2.0, l.rect.h + g * 2.0);
                    c.PSSetShader(&self.shade, None);
                    let k = Constants { rect: clip_rect(&q, w, h), shape: [l.rect.w, l.rect.h, l.radius, l.alpha * s * 0.75], size: [g; 4], ..Default::default() };
                    self.draw_one(c, &k, &[]);
                    c.PSSetShader(&self.ps, None);
                }
                let mut k = Self::constants(l, w, h);
                if let Some(q) = l.case {
                    // 映像の下に、ひと回り大きい枠とガラスを敷く
                    for (grow, [r, g, b]) in [(q.edge, q.body), (0.0, q.glass)] {
                        let rect = l.rect.inset(-grow);
                        let k = Constants { rect: clip_rect(&rect, w, h), shape: [rect.w, rect.h, (l.radius + grow).max(0.02), l.alpha], edge: [r, g, b, 1e6], ..k };
                        self.draw_one(c, &k, &[Some(l.frame.y.clone()), Some(l.frame.c.clone())]);
                    }
                    k.shape[3] *= q.pic;
                }
                self.draw_one(c, &k, &[Some(l.frame.y.clone()), Some(l.frame.c.clone())]);
                if let Some((t, a)) = l.soft.filter(|s| s.1 > 0.0) {
                    c.PSSetShader(&self.soft, None);
                    let k = Constants { shape: [l.rect.w, l.rect.h, l.radius, k.shape[3] * a], mode: [0.0, 0.5, 0.0, 0.0], ..k };
                    self.draw_one(c, &k, &[Some(t.srv.clone())]);
                    c.PSSetShader(&self.ps, None);
                }
            }
            page(!under);
            c.PSSetShaderResources(0, Some(&[None, None]));
            c.OMSetRenderTargets(Some(&[None]), None);
        }
    }

    /// 切り抜いた後の絵を小さく描き、縦横にぼかす。
    pub fn soften(&self, gpu: &Gpu, frame: &Frame, view: View) -> Result<Target> {
        let (w, h) = view.size(frame.info.width as f32, frame.info.height as f32);
        let s = 240.0 / w.max(h);
        let (w, h) = ((w * s).round().max(8.0), (h * s).round().max(8.0));
        let make = || gpu.target(w as u32, h as u32, DXGI_FORMAT_B8G8R8A8_UNORM);
        let (a, b) = (make()?, make()?);
        let _g = gpu.draw.lock().unwrap();
        let c = &gpu.ctx;
        unsafe {
            self.begin(c, &a.rtv, w, h);
            let l = Layer { frame, view, rect: Rect::new(0.0, 0.0, w, h), radius: 0.0, alpha: 1.0, finish: Finish::default(), soft: None, case: None };
            self.draw_one(c, &Self::constants(&l, w, h), &[Some(frame.y.clone()), Some(frame.c.clone())]);
            for (from, to, dx, dy) in [(&a, &b, 1.0 / w, 0.0), (&b, &a, 0.0, 1.0 / h)] {
                c.PSSetShaderResources(0, Some(&[None, None]));
                self.begin(c, &to.rtv, w, h);
                c.PSSetShader(&self.blur, None);
                self.draw_one(c, &Constants { mode: [0.0, 1.0, dx, dy], ..full() }, &[Some(from.srv.clone())]);
            }
            c.PSSetShaderResources(0, Some(&[None, None]));
            c.OMSetRenderTargets(Some(&[None]), None);
        }
        Ok(a)
    }

    /// 主画面の絵を小さく描き、横にぼかしておく。縦は仕上げの描画でぼかす。
    unsafe fn backdrop(&self, c: &ID3D11DeviceContext, l: &Layer) {
        let (w, h) = (96.0, 54.0);
        let (sw, sh) = l.view.size(l.frame.info.width as f32, l.frame.info.height as f32);
        let s = (w / sw).max(h / sh);
        let r = Rect::new((w - sw * s) / 2.0, (h - sh * s) / 2.0, sw * s, sh * s);
        let l = Layer { frame: l.frame, view: l.view, rect: r, radius: 0.0, alpha: 1.0, finish: Finish::default(), soft: None, case: None };
        self.begin(c, &self.small[0].rtv, w, h);
        self.draw_one(c, &Self::constants(&l, w, h), &[Some(l.frame.y.clone()), Some(l.frame.c.clone())]);
        c.PSSetShaderResources(0, Some(&[None, None]));
        self.begin(c, &self.small[1].rtv, w, h);
        c.PSSetShader(&self.blur, None);
        let k = Constants { mode: [0.0, 1.0, 1.0 / 96.0, 0.0], ..full() };
        self.draw_one(c, &k, &[Some(self.small[0].srv.clone())]);
        c.PSSetShaderResources(0, Some(&[None, None]));
    }
}

fn full() -> Constants {
    Constants { rect: [-1.0, 1.0, 1.0, -1.0], size: [1.0; 4], shape: [1.0, 1.0, 0.0, 1.0], ..Default::default() }
}
