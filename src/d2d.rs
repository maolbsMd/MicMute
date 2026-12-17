use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget,
    ID2D1StrokeStyle, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};
use windows::Foundation::Numerics::Matrix3x2;

pub struct D2DContext {
    pub d2d: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    pub round_stroke: ID2D1StrokeStyle,
}

impl D2DContext {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                ..Default::default()
            };
            let round_stroke = d2d.CreateStrokeStyle(&stroke_props, None)?;
            Ok(Self {
                d2d,
                dwrite,
                round_stroke,
            })
        }
    }

    pub fn create_dc_render_target(&self) -> windows::core::Result<ID2D1DCRenderTarget> {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            ..Default::default()
        };
        unsafe { self.d2d.CreateDCRenderTarget(&props) }
    }

    pub fn text_format(
        &self,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        align: DWRITE_TEXT_ALIGNMENT,
    ) -> windows::core::Result<IDWriteTextFormat> {
        unsafe {
            // Prefer Windows 11 Segoe UI Variable Text (falls back cleanly on Win10)
            let fmt = self
                .dwrite
                .CreateTextFormat(
                    w!("Segoe UI Variable Text"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("zh-TW"),
                )
                .or_else(|_| {
                    self.dwrite.CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("zh-TW"),
                    )
                })?;
            let _ = fmt.SetTextAlignment(align);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            Ok(fmt)
        }
    }

    /// Render a crisp Direct2D tray/window icon into a native Win32 `HICON`.
    pub fn render_tray_icon(&self, top_color: D2D1_COLOR_F, bot_color: D2D1_COLOR_F, muted: bool) -> Option<HICON> {
        const SIZE: i32 = 64;
        unsafe {
            let mem_dc = CreateCompatibleDC(None);
            if mem_dc.is_invalid() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: SIZE,
                    biHeight: -SIZE, // Top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let Ok(hbm_color) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(mem_dc);
                return None;
            };
            let old = SelectObject(mem_dc, hbm_color);

            let rt = self.create_dc_render_target().ok()?;
            let rc = RECT {
                left: 0,
                top: 0,
                right: SIZE,
                bottom: SIZE,
            };
            if rt.BindDC(mem_dc, &rc).is_ok() {
                rt.BeginDraw();
                rt.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));

                // Gradient circle disc
                let stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: top_color,
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: bot_color,
                    },
                ];
                if let Ok(stop_coll) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                    let grad_props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: D2D_POINT_2F { x: 32.0, y: 4.0 },
                        endPoint: D2D_POINT_2F { x: 32.0, y: 60.0 },
                    };
                    if let Ok(brush) = rt.CreateLinearGradientBrush(&grad_props, None, &stop_coll) {
                        let ellipse = windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: 32.0, y: 32.0 },
                            radiusX: 28.5,
                            radiusY: 28.5,
                        };
                        rt.FillEllipse(&ellipse, &brush);
                    }
                }

                // Subtle top specular highlight
                let hl_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.28 },
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.0 },
                    },
                ];
                if let Ok(stop_coll) = rt.CreateGradientStopCollection(&hl_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                    let grad_props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: D2D_POINT_2F { x: 32.0, y: 4.0 },
                        endPoint: D2D_POINT_2F { x: 32.0, y: 36.0 },
                    };
                    if let Ok(brush) = rt.CreateLinearGradientBrush(&grad_props, None, &stop_coll) {
                        let ellipse = windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: 32.0, y: 32.0 },
                            radiusX: 28.5,
                            radiusY: 28.5,
                        };
                        rt.FillEllipse(&ellipse, &brush);
                    }
                }

                // Subtle crisp rim
                if let Ok(rim) = rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.16 }, None) {
                    let ellipse = windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: 32.0, y: 32.0 },
                        radiusX: 28.0,
                        radiusY: 28.0,
                    };
                    rt.DrawEllipse(&ellipse, &rim, 1.2, None);
                }

                // Vector microphone icon in pure white
                let base_rt: ID2D1RenderTarget = rt.cast().unwrap();
                draw_mic_glyph(
                    &base_rt,
                    &self.d2d,
                    &self.round_stroke,
                    32.0,
                    31.5,
                    32.0,
                    D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
                    muted,
                );

                let _ = rt.EndDraw(None, None);
            }

            SelectObject(mem_dc, old);
            let _ = DeleteDC(mem_dc);

            // Empty monochrome mask bitmap (alpha channel in 32bpp DIB controls transparency)
            let hbm_mask = CreateBitmap(SIZE, SIZE, 1, 1, None);
            let info = ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: hbm_mask,
                hbmColor: hbm_color,
            };
            let icon = CreateIconIndirect(&info).ok();
            let _ = DeleteObject(hbm_color);
            let _ = DeleteObject(hbm_mask);
            icon
        }
    }
}

/// Draw a crisp SF-Symbols-inspired vector microphone centered at `(cx, cy)` with logical height `size`.
#[allow(clippy::too_many_arguments)]
pub fn draw_mic_glyph(
    rt: &ID2D1RenderTarget,
    factory: &ID2D1Factory,
    round_stroke: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    size: f32,
    color: D2D1_COLOR_F,
    slash: bool,
) {
    unsafe {
        let Ok(brush) = rt.CreateSolidColorBrush(&color, None) else {
            return;
        };

        let mut prev_transform = Matrix3x2::default();
        rt.GetTransform(&mut prev_transform);

        let scale = size / 32.0;
        let xform = Matrix3x2 {
            M11: scale,
            M12: 0.0,
            M21: 0.0,
            M22: scale,
            M31: cx,
            M32: cy,
        };
        rt.SetTransform(&xform);

        // Capsule body
        let cap = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: -5.2,
                top: -13.5,
                right: 5.2,
                bottom: 4.0,
            },
            radiusX: 5.2,
            radiusY: 5.2,
        };
        rt.FillRoundedRectangle(&cap, &brush);

        // Cradle arc: left (-9.6, -1.5) -> bottom semicircle -> right (9.6, -1.5)
        if let Ok(geo) = factory.CreatePathGeometry() {
            if let Ok(sink) = geo.Open() {
                sink.BeginFigure(D2D_POINT_2F { x: -9.6, y: -1.5 }, D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: 9.6, y: -1.5 },
                    size: D2D_SIZE_F {
                        width: 9.6,
                        height: 9.6,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                let _ = sink.Close();
                rt.DrawGeometry(&geo, &brush, 2.5, round_stroke);
            }
        }

        // Stem & base
        rt.DrawLine(
            D2D_POINT_2F { x: 0.0, y: 8.1 },
            D2D_POINT_2F { x: 0.0, y: 13.4 },
            &brush,
            2.5,
            round_stroke,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: -5.8, y: 13.4 },
            D2D_POINT_2F { x: 5.8, y: 13.4 },
            &brush,
            2.5,
            round_stroke,
        );

        // Mute diagonal slash
        if slash {
            rt.DrawLine(
                D2D_POINT_2F { x: -11.8, y: -11.8 },
                D2D_POINT_2F { x: 11.8, y: 11.8 },
                &brush,
                2.9,
                round_stroke,
            );
        }

        rt.SetTransform(&prev_transform);
    }
}

pub fn draw_text_utf16(
    rt: &ID2D1RenderTarget,
    text: &str,
    fmt: &IDWriteTextFormat,
    rect: &D2D_RECT_F,
    brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        rt.DrawText(
            &wide,
            fmt,
            rect,
            brush,
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn pcwstr(buf: &[u16]) -> PCWSTR {
    PCWSTR(buf.as_ptr())
}
