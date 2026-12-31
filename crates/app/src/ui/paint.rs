//! Direct2D / DirectWrite の薄い包み。窓にも、確認用の画像にも同じように描ける。

use crate::gfx::{Gpu, Target};
use receiver_core::layout::Rect;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use windows::core::{Interface, Result, BOOL, HSTRING};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub f32, pub f32, pub f32, pub f32);

pub const fn rgb(h: u32) -> Color {
    Color(((h >> 16) & 255) as f32 / 255.0, ((h >> 8) & 255) as f32 / 255.0, (h & 255) as f32 / 255.0, 1.0)
}

impl Color {
    pub const fn a(self, a: f32) -> Color {
        Color(self.0, self.1, self.2, self.3 * a)
    }
    pub fn mix(self, to: Color, t: f32) -> Color {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Color(f(self.0, to.0), f(self.1, to.1), f(self.2, to.2), f(self.3, to.3))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    pub size: f32,
    pub weight: i32,
    pub align: Align,
    pub icon: bool,
    /// 折り返す。しないときは、はみ出す分を「…」にする。
    pub wrap: bool,
    /// 桁が動いても揺れない数字。
    pub tabular: bool,
}

impl Font {
    pub const fn new(size: f32) -> Font {
        Font { size, weight: 400, align: Align::Left, icon: false, wrap: false, tabular: false }
    }
    pub const fn weight(mut self, w: i32) -> Font {
        self.weight = w;
        self
    }
    pub const fn center(mut self) -> Font {
        self.align = Align::Center;
        self
    }
    pub const fn right(mut self) -> Font {
        self.align = Align::Right;
        self
    }
    pub const fn wrap(mut self) -> Font {
        self.wrap = true;
        self
    }
    pub const fn tabular(mut self) -> Font {
        self.tabular = true;
        self
    }
    pub fn line(&self) -> f32 {
        (self.size * 1.55).round()
    }
}

enum Surface {
    /// 透ける窓。DirectComposition で重ねる。
    Layered { chain: IDXGISwapChain1, _dev: IDCompositionDevice, _target: IDCompositionTarget, _visual: IDCompositionVisual },
    Window { chain: IDXGISwapChain1 },
    Image(Arc<Target>),
}

pub struct Painter {
    t: u64,
    gpu: Arc<Gpu>,
    pub dc: ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    factory: ID2D1Factory1,
    dw: IDWriteFactory,
    surface: Surface,
    size: (u32, u32),
    pub scale: f32,
    family: HSTRING,
    icons: HSTRING,
    japanese: Option<IDWriteFontFallback>,
    formats: RefCell<HashMap<(u32, i32, u8), IDWriteTextFormat>>,
    round: ID2D1StrokeStyle,
    /// 重ねて掛けている拡大とずらし。
    pose: RefCell<Vec<Matrix3x2>>,
    /// 一度だけ描いて使い回す絵と、その場所。
    sheet: RefCell<Option<(ID2D1Bitmap1, Rect)>>,
}

fn rf(r: &Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}
fn cf(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: c.3 }
}
/// `a` の後に `b` を掛ける。
fn times(a: &Matrix3x2, b: &Matrix3x2) -> Matrix3x2 {
    Matrix3x2 {
        M11: a.M11 * b.M11 + a.M12 * b.M21,
        M12: a.M11 * b.M12 + a.M12 * b.M22,
        M21: a.M21 * b.M11 + a.M22 * b.M21,
        M22: a.M21 * b.M12 + a.M22 * b.M22,
        M31: a.M31 * b.M11 + a.M32 * b.M21 + b.M31,
        M32: a.M31 * b.M12 + a.M32 * b.M22 + b.M32,
    }
}
fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn chain_desc(size: (u32, u32), alpha: DXGI_ALPHA_MODE, scaling: DXGI_SCALING) -> DXGI_SWAP_CHAIN_DESC1 {
    DXGI_SWAP_CHAIN_DESC1 {
        Width: size.0,
        Height: size.1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: scaling,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: alpha,
        ..Default::default()
    }
}

pub enum Kind {
    Layered(HWND),
    Window(HWND),
    Image,
}

impl Painter {
    pub fn new(gpu: &Arc<Gpu>, kind: Kind, size: (u32, u32), scale: f32) -> Result<Painter> {
        let size = (size.0.max(8), size.1.max(8));
        unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dxgi: IDXGIDevice = gpu.side.cast()?;
            let dc = factory.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            dc.SetUnitMode(D2D1_UNIT_MODE_DIPS);
            // 透ける面では、色のにじみが出ない灰色の滑らかさに揃える
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = dc.CreateSolidColorBrush(&cf(rgb(0)), None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let f2 = || -> Result<IDXGIFactory2> { dxgi.GetAdapter()?.GetParent() };
            let surface = match kind {
                Kind::Layered(h) => {
                    let d = chain_desc(size, DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_SCALING_STRETCH);
                    let chain = f2()?.CreateSwapChainForComposition(&gpu.side, &d, None)?;
                    let dev: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
                    let target = dev.CreateTargetForHwnd(h, true)?;
                    let visual = dev.CreateVisual()?;
                    visual.SetContent(&chain)?;
                    target.SetRoot(&visual)?;
                    dev.Commit()?;
                    Surface::Layered { chain, _dev: dev, _target: target, _visual: visual }
                }
                Kind::Window(h) => {
                    let d = chain_desc(size, DXGI_ALPHA_MODE_IGNORE, DXGI_SCALING_NONE);
                    let f = f2()?;
                    let chain = f.CreateSwapChainForHwnd(&gpu.side, h, &d, None, None)?;
                    let _ = f.MakeWindowAssociation(h, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES);
                    Surface::Window { chain }
                }
                Kind::Image => Surface::Image(Arc::new(gpu.shared(size.0, size.1)?)),
            };
            let mut fonts = None;
            dw.GetSystemFontCollection(&mut fonts, false)?;
            let has = |n: &str| {
                let (mut i, mut ok) = (0, BOOL(0));
                fonts.as_ref().is_some_and(|c| c.FindFamilyName(&HSTRING::from(n), &mut i, &mut ok).is_ok()) && ok.as_bool()
            };
            let pick = |a: &str, b: &str| HSTRING::from(if has(a) { a } else { b });
            let family = pick("Segoe UI Variable Text", "Segoe UI");
            let icons = pick("Segoe Fluent Icons", "Segoe MDL2 Assets");
            // 画面用の和文書体はかなの幅が狭い。字幅の揃った書体に差し替える
            let japanese = (|| -> Result<IDWriteFontFallback> {
                let f: IDWriteFactory2 = dw.cast()?;
                let b = f.CreateFontFallbackBuilder()?;
                let r = |first, last| DWRITE_UNICODE_RANGE { first, last };
                let ranges = [r(0x3000, 0x30ff), r(0x31f0, 0x31ff), r(0x3400, 0x9fff), r(0xf900, 0xfaff), r(0xff00, 0xffef)];
                let names = ["Noto Sans JP", "Yu Gothic", "BIZ UDGothic", "Meiryo"].map(HSTRING::from);
                let ptrs = names.each_ref().map(|n| n.as_ptr());
                b.AddMapping(&ranges, &ptrs, None, None, None, 0.96)?;
                b.AddMappings(&f.GetSystemFontFallback()?)?;
                b.CreateFontFallback()
            })()
            .ok();
            let round = factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                    ..Default::default()
                },
                None,
            )?;
            Ok(Painter {
                t: 0,
                gpu: gpu.clone(),
                dc,
                brush,
                factory,
                dw,
                surface,
                size,
                scale,
                family,
                icons,
                japanese,
                formats: RefCell::default(),
                round: round.into(),
                pose: RefCell::default(),
                sheet: RefCell::default(),
            })
        }
    }

    pub fn resize(&mut self, size: (u32, u32), scale: f32) -> Result<()> {
        let size = (size.0.max(8), size.1.max(8));
        self.scale = scale;
        if size == self.size {
            return Ok(());
        }
        self.size = size;
        unsafe {
            self.dc.SetTarget(None);
            match &mut self.surface {
                Surface::Layered { chain, .. } | Surface::Window { chain } => {
                    chain.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))
                }
                Surface::Image(t) => {
                    *t = Arc::new(self.gpu.shared(size.0, size.1)?);
                    Ok(())
                }
            }
        }
    }

    /// 論理単位での大きさ。
    pub fn dips(&self) -> (f32, f32) {
        (self.size.0 as f32 / self.scale, self.size.1 as f32 / self.scale)
    }

    /// 描き始める。
    pub fn open(&mut self, clear: Color) -> Result<()> {
        self.t = receiver_core::clock::now_ns();
        unsafe {
            let s: IDXGISurface = match &self.surface {
                Surface::Layered { chain, .. } | Surface::Window { chain } => chain.GetBuffer(0)?,
                Surface::Image(t) => t.side.as_ref().unwrap().cast()?,
            };
            let alpha = if matches!(self.surface, Surface::Window { .. }) { D2D1_ALPHA_MODE_IGNORE } else { D2D1_ALPHA_MODE_PREMULTIPLIED };
            let dpi = 96.0 * self.scale;
            let p = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: alpha },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let b = self.dc.CreateBitmapFromDxgiSurface(&s, Some(&p))?;
            self.dc.SetTarget(&b);
            self.dc.SetDpi(dpi, dpi);
            self.dc.BeginDraw();
            self.pose.borrow_mut().clear();
            self.dc.SetTransform(&Matrix3x2::identity());
            self.dc.Clear(Some(&cf(clear)));
        }
        Ok(())
    }

    /// 描き終えて画面に出す。
    pub fn close(&mut self, sync: u32) -> Result<()> {
        unsafe {
            let e = self.dc.EndDraw(None, None);
            self.dc.SetTarget(None);
            let t = crate::util::span(4, self.t);
            e?;
            match &self.surface {
                Surface::Layered { chain, .. } | Surface::Window { chain } => { let r = chain.Present(sync, DXGI_PRESENT(0)).ok(); crate::util::span(5, t); r }
                Surface::Image(_) => {
                    self.gpu.finish_side();
                    Ok(())
                }
            }
        }
    }

    pub fn read(&self, t: &Target) -> Result<(u32, u32, Vec<u8>)> {
        let _g = self.gpu.draw.lock().unwrap();
        self.gpu.read_back(&t.tex)
    }

    /// 描いた絵。描画と読み出しは同じ順番の列に積まれるので、描き終えたものがそのまま見える。
    pub fn image(&self) -> Option<&Arc<Target>> {
        match &self.surface {
            Surface::Image(t) => Some(t),
            _ => None,
        }
    }

    // ---- 図形 ----

    fn ink(&self, c: Color) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&cf(c)) };
        &self.brush
    }
    pub fn fill(&self, r: Rect, radius: f32, c: Color) {
        unsafe {
            if radius <= 0.0 {
                self.dc.FillRectangle(&rf(&r), self.ink(c));
            } else {
                let q = D2D1_ROUNDED_RECT { rect: rf(&r), radiusX: radius, radiusY: radius };
                self.dc.FillRoundedRectangle(&q, self.ink(c));
            }
        }
    }
    /// 線は内側に収める。
    pub fn stroke(&self, r: Rect, radius: f32, c: Color, w: f32) {
        let i = r.inset(w / 2.0);
        unsafe {
            let q = D2D1_ROUNDED_RECT { rect: rf(&i), radiusX: (radius - w / 2.0).max(0.0), radiusY: (radius - w / 2.0).max(0.0) };
            self.dc.DrawRoundedRectangle(&q, self.ink(c), w, None);
        }
    }
    pub fn line(&self, a: (f32, f32), b: (f32, f32), c: Color, w: f32) {
        unsafe { self.dc.DrawLine(v2(a.0, a.1), v2(b.0, b.1), self.ink(c), w, &self.round) }
    }
    pub fn circle(&self, x: f32, y: f32, r: f32, c: Color) {
        unsafe { self.dc.FillEllipse(&D2D1_ELLIPSE { point: v2(x, y), radiusX: r, radiusY: r }, self.ink(c)) }
    }
    pub fn ring(&self, x: f32, y: f32, r: f32, c: Color, w: f32) {
        unsafe { self.dc.DrawEllipse(&D2D1_ELLIPSE { point: v2(x, y), radiusX: r, radiusY: r }, self.ink(c), w, None) }
    }
    pub fn path(&self, pts: &[(f32, f32)], closed: bool, fill: Option<Color>, line: Option<(Color, f32)>) {
        if pts.len() < 2 {
            return;
        }
        unsafe {
            let r = || -> Result<()> {
                let g = self.factory.CreatePathGeometry()?;
                let s = g.Open()?;
                s.BeginFigure(v2(pts[0].0, pts[0].1), if fill.is_some() { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW });
                let v: Vec<Vector2> = pts[1..].iter().map(|p| v2(p.0, p.1)).collect();
                s.AddLines(&v);
                s.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
                s.Close()?;
                if let Some(c) = fill {
                    self.dc.FillGeometry(&g, self.ink(c), None);
                }
                if let Some((c, w)) = line {
                    self.dc.DrawGeometry(&g, self.ink(c), w, &self.round);
                }
                Ok(())
            };
            let _ = r();
        }
    }
    /// 上下のグラデーション。
    pub fn gradient(&self, r: Rect, radius: f32, top: Color, bottom: Color) {
        unsafe {
            let d = || -> Result<()> {
                let s = [
                    D2D1_GRADIENT_STOP { position: 0.0, color: cf(top) },
                    D2D1_GRADIENT_STOP { position: 1.0, color: cf(bottom) },
                ];
                let rt: &ID2D1RenderTarget = &self.dc;
                let c = rt.CreateGradientStopCollection(&s, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
                let p = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v2(0.0, r.y), endPoint: v2(0.0, r.bottom()) };
                let b = self.dc.CreateLinearGradientBrush(&p, None, &c)?;
                if radius > 0.0 {
                    self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rf(&r), radiusX: radius, radiusY: radius }, &b);
                } else {
                    self.dc.FillRectangle(&rf(&r), &b);
                }
                Ok(())
            };
            let _ = d();
        }
    }
    /// 柔らかい影。重ねた角丸で近似する。
    pub fn shadow(&self, r: Rect, radius: f32, depth: f32, strength: f32) {
        let n = 14;
        for i in 0..n {
            // 外側ほど薄くして、ふちが線に見えないようにする
            let k = i as f32 / n as f32;
            let g = depth * 1.3 * (1.0 - k) * (1.0 - 0.45 * k);
            let q = Rect::new(r.x - g, r.y - g + depth * 0.35, r.w + g * 2.0, r.h + g * 2.0);
            self.fill(q, radius + g, Color(0.0, 0.0, 0.0, strength * 1.5 * (k + 0.05) / n as f32));
        }
    }
    pub fn clip<T>(&self, r: Rect, f: impl FnOnce() -> T) -> T {
        unsafe {
            self.dc.PushAxisAlignedClip(&rf(&r), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let t = f();
            self.dc.PopAxisAlignedClip();
            t
        }
    }
    pub fn push_clip(&self, r: Rect) {
        unsafe { self.dc.PushAxisAlignedClip(&rf(&r), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) }
    }
    pub fn pop_clip(&self) {
        unsafe { self.dc.PopAxisAlignedClip() }
    }
    /// まとめて薄くする。
    pub fn fade<T>(&self, a: f32, f: impl FnOnce() -> T) -> T {
        self.push_fade(a);
        let t = f();
        self.pop_fade(a);
        t
    }
    pub fn push_fade(&self, a: f32) {
        if a < 0.999 {
            let p = D2D1_LAYER_PARAMETERS1 {
                contentBounds: D2D_RECT_F { left: -1e6, top: -1e6, right: 1e6, bottom: 1e6 },
                maskTransform: Matrix3x2::identity(),
                opacity: a.max(0.0),
                ..Default::default()
            };
            unsafe { self.dc.PushLayer(&p, None) };
        }
    }
    pub fn pop_fade(&self, a: f32) {
        if a < 0.999 {
            unsafe { self.dc.PopLayer() };
        }
    }
    /// 掛けている拡大とずらしの内側で、さらに変形する。`identity` で元に戻す。
    pub fn transform(&self, m: Matrix3x2) {
        let m = self.pose.borrow().last().map_or(m, |b| times(&m, b));
        unsafe { self.dc.SetTransform(&m) }
    }
    pub fn push_pose(&self, m: Matrix3x2) {
        let m = self.pose.borrow().last().map_or(m, |b| times(&m, b));
        self.pose.borrow_mut().push(m);
        unsafe { self.dc.SetTransform(&m) }
    }
    pub fn pop_pose(&self) {
        self.pose.borrow_mut().pop();
        self.transform(Matrix3x2::identity());
    }
    /// `(x, y)` を中心に、大きさを変える。
    pub fn push_scale(&self, (x, y): (f32, f32), s: f32) {
        self.push_pose(Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: x * (1.0 - s), M32: y * (1.0 - s) });
    }
    pub fn push_shift(&self, x: f32, y: f32) {
        self.push_pose(Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: x, M32: y });
    }
    /// `r` に描くはずの物を、別の絵に描いておく。薄くする指定(`push_fade`)の外で呼ぶ。
    pub fn sketch(&self, r: Rect, draw: impl FnOnce()) {
        let px = |v: f32| (v * self.scale).floor() / self.scale;
        let r = Rect::new(px(r.x), px(r.y), r.w, r.h);
        let size = D2D_SIZE_U { width: (r.w * self.scale).ceil().max(1.0) as u32, height: (r.h * self.scale).ceil().max(1.0) as u32 };
        let d = || -> Result<()> {
            unsafe {
                let old = self.sheet.borrow_mut().take().filter(|(b, _)| b.GetPixelSize() == size && b.GetSize().width == size.width as f32 / self.scale);
                let b = match old {
                    Some((b, _)) => b,
                    None => {
                        let dpi = 96.0 * self.scale;
                        let p = D2D1_BITMAP_PROPERTIES1 {
                            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                            dpiX: dpi,
                            dpiY: dpi,
                            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                            ..Default::default()
                        };
                        self.dc.CreateBitmap(size, None, 0, &p)?
                    }
                };
                let was = self.dc.GetTarget()?;
                let pose = self.pose.replace(vec![Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: -r.x, M32: -r.y }]);
                self.dc.SetTarget(&b);
                self.transform(Matrix3x2::identity());
                self.dc.Clear(None);
                draw();
                self.dc.SetTarget(&was);
                self.pose.replace(pose);
                self.transform(Matrix3x2::identity());
                self.sheet.replace(Some((b, r)));
                Ok(())
            }
        };
        let _ = d();
    }
    /// `sketch` の絵を、`y` の線で上下を返して映す。線から `deep` までを細く分け、`bend` の分だけ横へずらしながら消す。
    pub fn mirror(&self, y: f32, deep: f32, a: f32, bend: impl Fn(f32) -> f32) {
        let sheet = self.sheet.borrow();
        let Some((b, r)) = sheet.as_ref() else { return };
        let k = self.scale;
        // 継ぎ目が出ないよう、画素の境目で分ける
        let (line, step) = ((y * k).round(), k.round().max(1.0));
        self.transform(Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: -1.0, M31: 0.0, M32: line * 2.0 / k });
        unsafe { self.dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED) };
        let mut i = (line - (r.bottom() * k).round()).max(0.0);
        while i < deep * k {
            let (top, bottom) = ((line - i - step) / k, (line - i) / k);
            let x = r.x + bend(i / k);
            let from = Rect::new(0.0, top - r.y, r.w, bottom - top);
            if from.y < 0.0 {
                break;
            }
            unsafe { self.dc.DrawBitmap(b, Some(&rf(&Rect::new(x, top, r.w, bottom - top))), a * 0.95 * (1.0 - i / (deep * k)), D2D1_INTERPOLATION_MODE_LINEAR, Some(&rf(&from)), None) };
            i += step;
        }
        unsafe { self.dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        self.transform(Matrix3x2::identity());
    }
    /// 別に描いた絵(BGRA)を置く。
    pub fn picture(&self, t: &Target, r: Rect, radius: f32) {
        unsafe {
            let d = || -> Result<()> {
                let p = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                let b = self.dc.CreateBitmapFromDxgiSurface(&t.side.as_ref().ok_or(windows::Win32::Foundation::E_FAIL)?.cast::<IDXGISurface>()?, Some(&p))?;
                let rt: &ID2D1RenderTarget = &self.dc;
                let br = rt.CreateBitmapBrush(&b, None, None)?;
                br.SetTransform(&Matrix3x2 { M11: r.w / t.w as f32, M12: 0.0, M21: 0.0, M22: r.h / t.h as f32, M31: r.x, M32: r.y });
                self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rf(&r), radiusX: radius, radiusY: radius }, &br);
                Ok(())
            };
            let _ = d();
        }
    }

    // ---- 文字 ----

    fn format(&self, f: &Font) -> Result<IDWriteTextFormat> {
        let key = ((f.size * 8.0) as u32, f.weight, f.align as u8 | (f.icon as u8) << 2 | (f.wrap as u8) << 3);
        if let Some(t) = self.formats.borrow().get(&key) {
            return Ok(t.clone());
        }
        unsafe {
            let fam = if f.icon { &self.icons } else { &self.family };
            let t = self.dw.CreateTextFormat(
                fam,
                None,
                DWRITE_FONT_WEIGHT(f.weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                f.size,
                &HSTRING::from("ja-jp"),
            )?;
            t.SetTextAlignment(match f.align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            if f.icon {
                t.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            } else {
                // 和文でも欧文でも、字面の中心が行の中心に来るように基準線を決める
                let l = f.line();
                t.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, l, l / 2.0 + f.size * 0.36)?;
            }
            if let (Some(j), false) = (&self.japanese, f.icon) {
                t.cast::<IDWriteTextFormat1>()?.SetFontFallback(j)?;
            }
            t.SetWordWrapping(if f.wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP })?;
            if !f.wrap && !f.icon {
                let sign = self.dw.CreateEllipsisTrimmingSign(&t)?;
                let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                t.SetTrimming(&trim, &sign)?;
            }
            self.formats.borrow_mut().insert(key, t.clone());
            Ok(t)
        }
    }

    fn layout(&self, s: &str, f: &Font, w: f32, h: f32) -> Result<IDWriteTextLayout> {
        unsafe {
            let u: Vec<u16> = s.encode_utf16().collect();
            let l = self.dw.CreateTextLayout(&u, &self.format(f)?, w.max(0.0), h.max(0.0))?;
            if f.tabular {
                let t = self.dw.CreateTypography()?;
                t.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 })?;
                l.SetTypography(&t, DWRITE_TEXT_RANGE { startPosition: 0, length: u.len() as u32 })?;
            }
            Ok(l)
        }
    }

    /// `r` の縦の中央に書く。折り返すときは上から書き、使った高さを返す。
    pub fn text(&self, r: Rect, s: &str, f: Font, c: Color) -> f32 {
        let Ok(l) = self.layout(s, &f, r.w, r.h.max(f.line())) else { return 0.0 };
        unsafe {
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = l.GetMetrics(&mut m);
            let y = if f.wrap || f.icon { r.y } else { r.y + (r.h - f.line()) / 2.0 };
            // 画素の境目に合わせ、上下のにじみを防ぐ
            let y = (y * self.scale).round() / self.scale;
            self.dc.DrawTextLayout(v2(r.x, y), &l, self.ink(c), D2D1_DRAW_TEXT_OPTIONS_CLIP);
            m.height
        }
    }
    pub fn measure(&self, s: &str, f: Font, w: f32) -> (f32, f32) {
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Ok(l) = self.layout(s, &f, w, 1e4) {
            let _ = unsafe { l.GetMetrics(&mut m) };
        }
        (m.widthIncludingTrailingWhitespace.ceil(), m.height)
    }
    pub fn icon(&self, r: Rect, code: u16, size: f32, c: Color) {
        let f = Font { icon: true, ..Font::new(size).center() };
        // 行の高さより低い欄に入れると下へずれるので、上下へ同じだけ広げて中央に置く
        self.text(Rect::new(r.x, r.y - size, r.w, r.h + size * 2.0), &String::from_utf16_lossy(&[code]), f, c);
    }
}
