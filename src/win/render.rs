//! Direct2D renderer: D3D11 device (WARP fallback) → Direct2D device context drawing into a
//! premultiplied-alpha composition swap chain that DirectComposition places on the
//! borderless window (which has no redirection bitmap).

use std::collections::HashMap;
use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_CAP_STYLE_ROUND, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
    D2D1_COLOR_SPACE_SRGB, D2D1_DASH_STYLE_SOLID, D2D1_DEBUG_LEVEL_NONE, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1, D2D1_LINE_JOIN_ROUND, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES1, D2D1_STROKE_TRANSFORM_TYPE_NORMAL, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Bitmap1,
    ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1Geometry, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
};
use windows::core::{Interface, Result};
use windows_numerics::{Matrix3x2, Vector2};

use super::text::TextSystem;
use crate::scene::{Cmd, Color, Rect, Scene};

pub struct Renderer {
    factory: ID2D1Factory1,
    _d3d: ID3D11Device,
    _d2d_device: ID2D1Device,
    ctx: ID2D1DeviceContext,
    swap_chain: IDXGISwapChain1,
    _dcomp: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
    images: HashMap<u64, ID2D1Bitmap1>,
    size: (u32, u32),
}

fn color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.r, g: c.g, b: c.b, a: c.a }
}

fn rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

fn rounded(r: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: rect(r), radiusX: radius, radiusY: radius }
}

fn create_d3d() -> Result<ID3D11Device> {
    let mut last = None;
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        match create_d3d_with(driver) {
            Ok(d) => return Ok(d),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap())
}

fn create_d3d_with(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
    let mut device = None;
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
    }
    Ok(device.unwrap())
}

impl Renderer {
    pub fn new(hwnd: HWND, width: u32, height: u32, dpi: f32) -> Result<Self> {
        unsafe {
            let d3d = create_d3d()?;
            let dxgi: IDXGIDevice = d3d.cast()?;
            let options = D2D1_FACTORY_OPTIONS { debugLevel: D2D1_DEBUG_LEVEL_NONE };
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&options))?;
            let d2d_device = factory.CreateDevice(&dxgi)?;
            let ctx = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;

            let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width.max(1),
                Height: height.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let swap_chain = dxgi_factory.CreateSwapChainForComposition(&d3d, &desc, None)?;

            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = dcomp.CreateVisual()?;
            visual.SetContent(&swap_chain)?;
            target.SetRoot(&visual)?;
            dcomp.Commit()?;

            let brush = ctx.CreateSolidColorBrush(&color(Color::hex(0xffffff)), None)?;
            let props = D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                dashStyle: D2D1_DASH_STYLE_SOLID,
                dashOffset: 0.0,
                transformType: D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
            };
            let round: ID2D1StrokeStyle = factory.CreateStrokeStyle(&props, None)?.into();

            let mut r = Self {
                factory,
                _d3d: d3d,
                _d2d_device: d2d_device,
                ctx,
                swap_chain,
                _dcomp: dcomp,
                _target: target,
                _visual: visual,
                brush,
                round,
                images: HashMap::new(),
                size: (width.max(1), height.max(1)),
            };
            r.set_dpi(dpi);
            r.bind_target()?;
            Ok(r)
        }
    }

    pub fn set_dpi(&mut self, dpi: f32) {
        unsafe { self.ctx.SetDpi(dpi, dpi) };
    }

    fn bind_target(&mut self) -> Result<()> {
        unsafe {
            let surface: IDXGISurface = self.swap_chain.GetBuffer(0)?;
            let (mut dx, mut dy) = (96.0, 96.0);
            self.ctx.GetDpi(&mut dx, &mut dy);
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: dx,
                dpiY: dy,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: ManuallyDrop::new(None),
            };
            let bitmap = self.ctx.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.ctx.SetTarget(&bitmap);
            self.ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        Ok(())
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let (width, height) = (width.max(1), height.max(1));
        if (width, height) == self.size {
            return self.bind_target();
        }
        unsafe {
            self.ctx.SetTarget(None);
            self.swap_chain.ResizeBuffers(2, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.size = (width, height);
        self.bind_target()
    }

    pub fn render(&mut self, scene: &Scene, text: &TextSystem) -> Result<()> {
        unsafe {
            self.ctx.BeginDraw();
            self.ctx.SetTransform(&Matrix3x2::identity());
            self.ctx.Clear(Some(&color(Color::hexa(0, 0.0))));
            let mut clips: Vec<bool> = Vec::new();
            let mut used_images = Vec::new();
            for cmd in &scene.cmds {
                self.draw(cmd, text, &mut clips, &mut used_images);
            }
            while let Some(layer) = clips.pop() {
                if layer {
                    self.ctx.PopLayer();
                } else {
                    self.ctx.PopAxisAlignedClip();
                }
            }
            self.ctx.EndDraw(None, None)?;
            self.swap_chain.Present(1, DXGI_PRESENT(0)).ok()?;
            // Drop bitmaps no longer on screen.
            if self.images.len() > used_images.len() + 8 {
                self.images.retain(|id, _| used_images.contains(id));
            }
        }
        Ok(())
    }

    unsafe fn draw(&mut self, cmd: &Cmd, text: &TextSystem, clips: &mut Vec<bool>, used_images: &mut Vec<u64>) {
        let ctx = &self.ctx;
        let brush = &self.brush;
        unsafe {
            match cmd {
                Cmd::Fill { rect: r, radius, color: c } => {
                    brush.SetColor(&color(*c));
                    if *radius > 0.0 {
                        ctx.FillRoundedRectangle(&rounded(*r, *radius), brush);
                    } else {
                        ctx.FillRectangle(&rect(*r), brush);
                    }
                }
                Cmd::Stroke { rect: r, radius, width, color: c } => {
                    brush.SetColor(&color(*c));
                    if *radius > 0.0 {
                        ctx.DrawRoundedRectangle(&rounded(*r, *radius), brush, *width, None);
                    } else {
                        ctx.DrawRectangle(&rect(*r), brush, *width, None);
                    }
                }
                Cmd::Line { x0, y0, x1, y1, width, color: c } => {
                    brush.SetColor(&color(*c));
                    ctx.DrawLine(Vector2 { x: *x0, y: *y0 }, Vector2 { x: *x1, y: *y1 }, brush, *width, None);
                }
                Cmd::Path { points, closed, width, color: c } => {
                    if points.len() < 2 {
                        return;
                    }
                    let Ok(geometry) = self.factory.CreatePathGeometry() else { return };
                    let Ok(sink) = geometry.Open() else { return };
                    sink.BeginFigure(Vector2 { x: points[0].0, y: points[0].1 }, D2D1_FIGURE_BEGIN_HOLLOW);
                    let rest: Vec<_> = points[1..].iter().map(|&(x, y)| Vector2 { x, y }).collect();
                    sink.AddLines(&rest);
                    sink.EndFigure(if *closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
                    if sink.Close().is_err() {
                        return;
                    }
                    brush.SetColor(&color(*c));
                    ctx.DrawGeometry(&geometry, brush, *width, &self.round);
                }
                Cmd::Ellipse { cx, cy, rx, ry, color: c, stroke } => {
                    brush.SetColor(&color(*c));
                    let e = D2D1_ELLIPSE { point: Vector2 { x: *cx, y: *cy }, radiusX: *rx, radiusY: *ry };
                    match stroke {
                        Some(w) => ctx.DrawEllipse(&e, brush, *w, None),
                        None => ctx.FillEllipse(&e, brush),
                    }
                }
                Cmd::Glow { cx, cy, rx, ry, color: c } => {
                    let stops = [
                        D2D1_GRADIENT_STOP { position: 0.0, color: color(*c) },
                        D2D1_GRADIENT_STOP { position: 0.45, color: color(c.with_alpha(c.a * 0.45)) },
                        D2D1_GRADIENT_STOP { position: 1.0, color: color(c.with_alpha(0.0)) },
                    ];
                    let Ok(collection) = ctx.CreateGradientStopCollection(
                        &stops,
                        D2D1_COLOR_SPACE_SRGB,
                        D2D1_COLOR_SPACE_SRGB,
                        D2D1_BUFFER_PRECISION_8BPC_UNORM,
                        D2D1_EXTEND_MODE_CLAMP,
                        D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
                    ) else {
                        return;
                    };
                    let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center: Vector2 { x: *cx, y: *cy },
                        gradientOriginOffset: Vector2 { x: 0.0, y: 0.0 },
                        radiusX: *rx,
                        radiusY: *ry,
                    };
                    if let Ok(radial) = ctx.CreateRadialGradientBrush(&props, None, &collection) {
                        ctx.FillRectangle(&rect(Rect::new(cx - rx, cy - ry, rx * 2.0, ry * 2.0)), &radial);
                    }
                }
                Cmd::Text { x, y, text: t, font, size, color: c, tracking, max_width } => {
                    brush.SetColor(&color(*c));
                    text.draw(ctx, &brush.cast().unwrap(), *x, *y, t, *font, *size, *tracking, *max_width);
                }
                Cmd::Image { rect: r, pixels } => {
                    used_images.push(pixels.id);
                    if let std::collections::hash_map::Entry::Vacant(e) = self.images.entry(pixels.id) {
                        let props = D2D1_BITMAP_PROPERTIES1 {
                            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                            dpiX: 96.0,
                            dpiY: 96.0,
                            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                            colorContext: ManuallyDrop::new(None),
                        };
                        let size = D2D_SIZE_U { width: pixels.width, height: pixels.height };
                        match ctx.CreateBitmap(size, Some(pixels.bgra.as_ptr().cast()), pixels.width * 4, &props) {
                            Ok(b) => {
                                e.insert(b);
                            }
                            Err(_) => return,
                        }
                    }
                    if let Some(b) = self.images.get(&pixels.id) {
                        ctx.DrawBitmap(b, Some(&rect(*r)), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
                    }
                }
                Cmd::PushClip { rect: r, radius } => {
                    if *radius > 0.0 {
                        let geometry: Option<ID2D1Geometry> =
                            self.factory.CreateRoundedRectangleGeometry(&rounded(*r, *radius)).ok().and_then(|g| g.cast().ok());
                        let params = D2D1_LAYER_PARAMETERS1 {
                            contentBounds: rect(*r),
                            geometricMask: ManuallyDrop::new(geometry),
                            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                            maskTransform: Matrix3x2::identity(),
                            opacity: 1.0,
                            opacityBrush: ManuallyDrop::new(None),
                            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                        };
                        ctx.PushLayer(&params, None);
                        drop(ManuallyDrop::into_inner(params.geometricMask));
                        clips.push(true);
                    } else {
                        ctx.PushAxisAlignedClip(&rect(*r), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        clips.push(false);
                    }
                }
                Cmd::PopClip => match clips.pop() {
                    Some(true) => ctx.PopLayer(),
                    Some(false) => ctx.PopAxisAlignedClip(),
                    None => {}
                },
            }
        }
    }
}
