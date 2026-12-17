use crate::i18n::Language;
use crate::theme::rgba;
use std::f32::consts::TAU;
use windows::core::{w, Interface, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget, ID2D1StrokeStyle,
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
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
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

/// Apple WWDC 2018 critically-damped / velocity-preserving spring (interruptible).
#[derive(Debug, Clone, Copy)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub damping: f32,
    pub response: f32,
}

impl Spring {
    pub fn new(initial: f32, damping: f32, response: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            damping,
            response,
        }
    }

    pub fn set_target(&mut self, target: f32, reduced_motion: bool) {
        self.target = target;
        if reduced_motion {
            self.value = target;
            self.velocity = 0.0;
        }
    }

    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    pub fn is_settled(&self) -> bool {
        (self.target - self.value).abs() < 0.002 && self.velocity.abs() < 0.005
    }

    /// Advance physics by `dt` seconds. Returns `true` if still animating.
    pub fn step(&mut self, dt: f32, reduced_motion: bool) -> bool {
        if reduced_motion || self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        let dt = dt.clamp(0.001, 0.033);
        let omega = TAU / self.response.max(0.05);
        // Sub-step twice for unconditional stability even at snappy responses
        let sub_dt = dt * 0.5;
        for _ in 0..2 {
            let disp = self.value - self.target;
            let acc = -omega * omega * disp - 2.0 * self.damping * omega * self.velocity;
            self.velocity += acc * sub_dt;
            self.value += self.velocity * sub_dt;
        }
        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

/// Apply a subtle centered press scale (Apple `scale(0.96)` on pointer-down) around `rect`.
pub unsafe fn push_centered_scale(rt: &ID2D1RenderTarget, rect: &D2D_RECT_F, scale: f32) -> Matrix3x2 {
    let mut prev = Matrix3x2::default();
    rt.GetTransform(&mut prev);
    if (scale - 1.0).abs() > 0.001 {
        let cx = (rect.left + rect.right) * 0.5;
        let cy = (rect.top + rect.bottom) * 0.5;
        let m = Matrix3x2 {
            M11: scale,
            M12: 0.0,
            M21: 0.0,
            M22: scale,
            M31: cx * (1.0 - scale),
            M32: cy * (1.0 - scale),
        };
        rt.SetTransform(&m);
    }
    prev
}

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
        lang: Language,
    ) -> windows::core::Result<IDWriteTextFormat> {
        unsafe {
            let locale = lang.dwrite_locale();
            // Optical sizing: Segoe UI Variable Display for headings (>=17), Text for UI body
            let family = if size >= 17.0 {
                w!("Segoe UI Variable Display")
            } else {
                w!("Segoe UI Variable Text")
            };
            let fmt = self
                .dwrite
                .CreateTextFormat(
                    family,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    locale,
                )
                .or_else(|_| {
                    self.dwrite.CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        locale,
                    )
                })?;
            let _ = fmt.SetTextAlignment(align);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            Ok(fmt)
        }
    }

    /// Render a crisp Apple-style glossy squircle/disc tray & window icon into `HICON`.
    pub fn render_tray_icon(
        &self,
        top_color: D2D1_COLOR_F,
        bot_color: D2D1_COLOR_F,
        muted: bool,
    ) -> Option<HICON> {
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
                    biHeight: -SIZE,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let Ok(hbm_color) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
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

                // Apple-style rounded squircle disc
                let disc_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 4.0,
                        top: 4.0,
                        right: 60.0,
                        bottom: 60.0,
                    },
                    radiusX: 16.0,
                    radiusY: 16.0,
                };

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
                if let Ok(sc) =
                    rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                {
                    let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: D2D_POINT_2F { x: 32.0, y: 4.0 },
                        endPoint: D2D_POINT_2F { x: 32.0, y: 60.0 },
                    };
                    if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                        rt.FillRoundedRectangle(&disc_rr, &br);
                    }
                }

                // Overhead liquid-glass specular sheen
                let hl_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: rgba(255, 255, 255, 0.30),
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: rgba(255, 255, 255, 0.0),
                    },
                ];
                if let Ok(sc) = rt.CreateGradientStopCollection(
                    &hl_stops,
                    D2D1_GAMMA_2_2,
                    D2D1_EXTEND_MODE_CLAMP,
                ) {
                    let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: D2D_POINT_2F { x: 32.0, y: 4.0 },
                        endPoint: D2D_POINT_2F { x: 32.0, y: 34.0 },
                    };
                    if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                        rt.FillRoundedRectangle(&disc_rr, &br);
                    }
                }

                // Inner bright top rim
                if let Ok(rim) = rt.CreateSolidColorBrush(&rgba(255, 255, 255, 0.25), None) {
                    rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: 4.7,
                                top: 4.7,
                                right: 59.3,
                                bottom: 59.3,
                            },
                            radiusX: 15.3,
                            radiusY: 15.3,
                        },
                        &rim,
                        1.1,
                        None,
                    );
                }

                let base_rt: ID2D1RenderTarget = rt.cast().unwrap();
                draw_mic_glyph(
                    &base_rt,
                    &self.d2d,
                    &self.round_stroke,
                    32.0,
                    32.0,
                    32.0,
                    rgba(255, 255, 255, 1.0),
                    muted,
                );

                let _ = rt.EndDraw(None, None);
            }

            SelectObject(mem_dc, old);
            let _ = DeleteDC(mem_dc);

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

/// Crisp SF-Symbols-inspired colorful macOS/iOS System Settings row icon badges.
#[derive(Debug, Clone, Copy)]
pub enum RowIcon {
    Mode,
    Shortcut,
    Ptt,
    Device,
    Overlay,
    Style,
    Size,
    Lock,
    Sound,
    Theme,
    Globe,
    AutoStart,
    AdminShield,
    ExitMic,
}

impl RowIcon {
    fn colors(self) -> (D2D1_COLOR_F, D2D1_COLOR_F) {
        match self {
            Self::Mode => (rgba(24, 144, 255, 1.0), rgba(0, 112, 243, 1.0)),
            Self::Shortcut => (rgba(104, 102, 240, 1.0), rgba(82, 80, 212, 1.0)),
            Self::Ptt => (rgba(255, 168, 28, 1.0), rgba(242, 134, 0, 1.0)),
            Self::Device => (rgba(255, 68, 108, 1.0), rgba(235, 38, 82, 1.0)),
            Self::Overlay => (rgba(56, 198, 224, 1.0), rgba(32, 162, 192, 1.0)),
            Self::Style => (rgba(190, 96, 238, 1.0), rgba(162, 68, 212, 1.0)),
            Self::Size => (rgba(28, 212, 198, 1.0), rgba(0, 178, 168, 1.0)),
            Self::Lock => (rgba(148, 148, 156, 1.0), rgba(114, 114, 122, 1.0)),
            Self::Sound => (rgba(255, 82, 74, 1.0), rgba(235, 50, 42, 1.0)),
            Self::Theme => (rgba(48, 132, 255, 1.0), rgba(24, 96, 228, 1.0)),
            Self::Globe => (rgba(64, 184, 244, 1.0), rgba(34, 152, 220, 1.0)),
            Self::AutoStart => (rgba(62, 212, 102, 1.0), rgba(38, 182, 78, 1.0)),
            Self::AdminShield => (rgba(255, 172, 24, 1.0), rgba(235, 138, 0, 1.0)),
            Self::ExitMic => (rgba(48, 209, 132, 1.0), rgba(26, 176, 104, 1.0)),
        }
    }
}

/// Paint a 22x22 Apple-style squircle badge with an SF-Symbols-inspired vector glyph centered at `(cx, cy)`.
pub unsafe fn draw_row_icon_badge(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    cx: f32,
    cy: f32,
    kind: RowIcon,
) {
    let half = 11.0f32;
    let rect = D2D_RECT_F {
        left: cx - half,
        top: cy - half,
        right: cx + half,
        bottom: cy + half,
    };
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: 5.8,
        radiusY: 5.8,
    };

    let (c_top, c_bot) = kind.colors();
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: c_top,
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: c_bot,
        },
    ];
    if let Ok(sc) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
    {
        let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: D2D_POINT_2F { x: cx, y: rect.top },
            endPoint: D2D_POINT_2F {
                x: cx,
                y: rect.bottom,
            },
        };
        if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
            rt.FillRoundedRectangle(&rr, &br);
        }
    }

    // Subtle overhead gloss rim
    if let Ok(rim) = rt.CreateSolidColorBrush(&rgba(255, 255, 255, 0.22), None) {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.left + 0.4,
                    top: rect.top + 0.4,
                    right: rect.right - 0.4,
                    bottom: rect.bottom - 0.4,
                },
                radiusX: 5.4,
                radiusY: 5.4,
            },
            &rim,
            0.7,
            None,
        );
    }

    let Ok(w_br) = rt.CreateSolidColorBrush(&rgba(255, 255, 255, 0.96), None) else {
        return;
    };
    let st = &d2d.round_stroke;

    match kind {
        RowIcon::Mode => {
            // Two opposing switch sliders
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 5.5, y: cy - 3.0 },
                D2D_POINT_2F { x: cx + 5.5, y: cy - 3.0 },
                &w_br,
                1.5,
                st,
            );
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx + 2.5, y: cy - 3.0 },
                    radiusX: 2.2,
                    radiusY: 2.2,
                },
                &w_br,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 5.5, y: cy + 3.0 },
                D2D_POINT_2F { x: cx + 5.5, y: cy + 3.0 },
                &w_br,
                1.5,
                st,
            );
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx - 2.5, y: cy + 3.0 },
                    radiusX: 2.2,
                    radiusY: 2.2,
                },
                &w_br,
            );
        }
        RowIcon::Shortcut => {
            // Classic Apple ⌘ Command clover glyph
            let d = 2.4f32;
            let r = 1.9f32;
            rt.DrawRectangle(
                &D2D_RECT_F {
                    left: cx - d,
                    top: cy - d,
                    right: cx + d,
                    bottom: cy + d,
                },
                &w_br,
                1.35,
                st,
            );
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                rt.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: cx + sx * (d + r * 0.85),
                            y: cy + sy * (d + r * 0.85),
                        },
                        radiusX: r,
                        radiusY: r,
                    },
                    &w_br,
                    1.35,
                    st,
                );
            }
        }
        RowIcon::Ptt => {
            // Live voice waveform bars
            for (dx, hh) in [(-4.8f32, 2.5f32), (-2.4, 5.0), (0.0, 6.2), (2.4, 4.4), (4.8, 2.2)] {
                rt.DrawLine(
                    D2D_POINT_2F { x: cx + dx, y: cy - hh },
                    D2D_POINT_2F { x: cx + dx, y: cy + hh },
                    &w_br,
                    1.6,
                    st,
                );
            }
        }
        RowIcon::Device => {
            draw_mic_glyph(rt, &d2d.d2d, st, cx, cy, 13.0, rgba(255, 255, 255, 0.98), false);
        }
        RowIcon::Overlay => {
            // PiP outer frame + floating capsule pill inside
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - 6.0,
                        top: cy - 4.6,
                        right: cx + 6.0,
                        bottom: cy + 4.6,
                    },
                    radiusX: 2.0,
                    radiusY: 2.0,
                },
                &w_br,
                1.35,
                st,
            );
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - 0.5,
                        top: cy - 0.6,
                        right: cx + 4.5,
                        bottom: cy + 2.8,
                    },
                    radiusX: 1.5,
                    radiusY: 1.5,
                },
                &w_br,
            );
        }
        RowIcon::Style => {
            // Capsule + tiny triangle silhouette
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - 6.0,
                        top: cy - 4.8,
                        right: cx + 1.5,
                        bottom: cy - 0.6,
                    },
                    radiusX: 2.1,
                    radiusY: 2.1,
                },
                &w_br,
            );
            if let Ok(geo) = d2d.d2d.CreatePathGeometry() {
                if let Ok(sink) = geo.Open() {
                    sink.BeginFigure(D2D_POINT_2F { x: cx + 2.5, y: cy - 0.4 }, D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLine(D2D_POINT_2F { x: cx - 1.2, y: cy + 5.2 });
                    sink.AddLine(D2D_POINT_2F { x: cx + 6.2, y: cy + 5.2 });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    let _ = sink.Close();
                    rt.FillGeometry(&geo, &w_br, None);
                }
            }
        }
        RowIcon::Size => {
            // Diagonal expand arrows
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 4.8, y: cy + 4.8 },
                D2D_POINT_2F { x: cx + 4.8, y: cy - 4.8 },
                &w_br,
                1.5,
                st,
            );
            // Top-right arrowhead
            rt.DrawLine(
                D2D_POINT_2F { x: cx + 1.2, y: cy - 4.8 },
                D2D_POINT_2F { x: cx + 4.8, y: cy - 4.8 },
                &w_br,
                1.5,
                st,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx + 4.8, y: cy - 1.2 },
                D2D_POINT_2F { x: cx + 4.8, y: cy - 4.8 },
                &w_br,
                1.5,
                st,
            );
            // Bottom-left arrowhead
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 1.2, y: cy + 4.8 },
                D2D_POINT_2F { x: cx - 4.8, y: cy + 4.8 },
                &w_br,
                1.5,
                st,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 4.8, y: cy + 1.2 },
                D2D_POINT_2F { x: cx - 4.8, y: cy + 4.8 },
                &w_br,
                1.5,
                st,
            );
        }
        RowIcon::Lock => {
            // SF-style padlock
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - 4.4,
                        top: cy - 0.6,
                        right: cx + 4.4,
                        bottom: cy + 5.6,
                    },
                    radiusX: 1.8,
                    radiusY: 1.8,
                },
                &w_br,
            );
            if let Ok(geo) = d2d.d2d.CreatePathGeometry() {
                if let Ok(sink) = geo.Open() {
                    sink.BeginFigure(D2D_POINT_2F { x: cx - 2.6, y: cy - 0.6 }, D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddLine(D2D_POINT_2F { x: cx - 2.6, y: cy - 2.8 });
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: D2D_POINT_2F { x: cx + 2.6, y: cy - 2.8 },
                        size: D2D_SIZE_F { width: 2.6, height: 2.6 },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                        arcSize: D2D1_ARC_SIZE_SMALL,
                    });
                    sink.AddLine(D2D_POINT_2F { x: cx + 2.6, y: cy - 0.6 });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    let _ = sink.Close();
                    rt.DrawGeometry(&geo, &w_br, 1.5, st);
                }
            }
        }
        RowIcon::Sound => {
            // Speaker + 2 acoustic arcs
            if let Ok(geo) = d2d.d2d.CreatePathGeometry() {
                if let Ok(sink) = geo.Open() {
                    sink.BeginFigure(D2D_POINT_2F { x: cx - 5.6, y: cy - 2.0 }, D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLine(D2D_POINT_2F { x: cx - 2.8, y: cy - 2.0 });
                    sink.AddLine(D2D_POINT_2F { x: cx + 0.4, y: cy - 4.8 });
                    sink.AddLine(D2D_POINT_2F { x: cx + 0.4, y: cy + 4.8 });
                    sink.AddLine(D2D_POINT_2F { x: cx - 2.8, y: cy + 2.0 });
                    sink.AddLine(D2D_POINT_2F { x: cx - 5.6, y: cy + 2.0 });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    let _ = sink.Close();
                    rt.FillGeometry(&geo, &w_br, None);
                }
            }
            for r in [2.6f32, 4.9f32] {
                if let Ok(geo) = d2d.d2d.CreatePathGeometry() {
                    if let Ok(sink) = geo.Open() {
                        sink.BeginFigure(
                            D2D_POINT_2F {
                                x: cx + 1.0 + r * 0.55,
                                y: cy - r * 0.72,
                            },
                            D2D1_FIGURE_BEGIN_HOLLOW,
                        );
                        sink.AddArc(&D2D1_ARC_SEGMENT {
                            point: D2D_POINT_2F {
                                x: cx + 1.0 + r * 0.55,
                                y: cy + r * 0.72,
                            },
                            size: D2D_SIZE_F { width: r, height: r },
                            rotationAngle: 0.0,
                            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                            arcSize: D2D1_ARC_SIZE_SMALL,
                        });
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        rt.DrawGeometry(&geo, &w_br, 1.35, st);
                    }
                }
            }
        }
        RowIcon::Theme => {
            // Half-filled contrast circle (Apple Appearance icon)
            let r = 5.4f32;
            rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: r,
                    radiusY: r,
                },
                &w_br,
                1.45,
                st,
            );
            if let Ok(geo) = d2d.d2d.CreatePathGeometry() {
                if let Ok(sink) = geo.Open() {
                    sink.BeginFigure(D2D_POINT_2F { x: cx, y: cy - r }, D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: D2D_POINT_2F { x: cx, y: cy + r },
                        size: D2D_SIZE_F { width: r, height: r },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                        arcSize: D2D1_ARC_SIZE_SMALL,
                    });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    let _ = sink.Close();
                    rt.FillGeometry(&geo, &w_br, None);
                }
            }
        }
        RowIcon::Globe => {
            // SF-style globe with meridian + equator
            let r = 5.6f32;
            rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: r,
                    radiusY: r,
                },
                &w_br,
                1.3,
                st,
            );
            rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: r * 0.46,
                    radiusY: r,
                },
                &w_br,
                1.15,
                st,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx - r, y: cy },
                D2D_POINT_2F { x: cx + r, y: cy },
                &w_br,
                1.15,
                st,
            );
        }
        RowIcon::AutoStart => {
            // Crisp power symbol
            let r = 4.8f32;
            if let Ok(geo) = d2d.d2d.CreatePathGeometry() {
                if let Ok(sink) = geo.Open() {
                    sink.BeginFigure(
                        D2D_POINT_2F {
                            x: cx + 2.4,
                            y: cy - 3.9,
                        },
                        D2D1_FIGURE_BEGIN_HOLLOW,
                    );
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: D2D_POINT_2F {
                            x: cx - 2.4,
                            y: cy - 3.9,
                        },
                        size: D2D_SIZE_F { width: r, height: r },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                        arcSize: windows::Win32::Graphics::Direct2D::D2D1_ARC_SIZE_LARGE,
                    });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    let _ = sink.Close();
                    rt.DrawGeometry(&geo, &w_br, 1.55, st);
                }
            }
            rt.DrawLine(
                D2D_POINT_2F { x: cx, y: cy - 5.6 },
                D2D_POINT_2F { x: cx, y: cy - 0.6 },
                &w_br,
                1.6,
                st,
            );
        }
        RowIcon::AdminShield => {
            // Apple Security Shield
            if let Ok(geo) = d2d.d2d.CreatePathGeometry() {
                if let Ok(sink) = geo.Open() {
                    sink.BeginFigure(D2D_POINT_2F { x: cx, y: cy - 5.8 }, D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLine(D2D_POINT_2F { x: cx + 4.8, y: cy - 3.6 });
                    sink.AddLine(D2D_POINT_2F { x: cx + 4.4, y: cy + 1.2 });
                    sink.AddLine(D2D_POINT_2F { x: cx, y: cy + 5.8 });
                    sink.AddLine(D2D_POINT_2F { x: cx - 4.4, y: cy + 1.2 });
                    sink.AddLine(D2D_POINT_2F { x: cx - 4.8, y: cy - 3.6 });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    let _ = sink.Close();
                    rt.FillGeometry(&geo, &w_br, None);
                }
            }
        }
        RowIcon::ExitMic => {
            // Checkmark inside circle (safe restore on exit)
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 4.2, y: cy + 0.2 },
                D2D_POINT_2F { x: cx - 1.2, y: cy + 3.4 },
                &w_br,
                1.8,
                st,
            );
            rt.DrawLine(
                D2D_POINT_2F { x: cx - 1.2, y: cy + 3.4 },
                D2D_POINT_2F { x: cx + 4.5, y: cy - 3.4 },
                &w_br,
                1.8,
                st,
            );
        }
    }
}

/// Draw a crisp SF-Symbols-inspired vector microphone centered at `(cx, cy)` with logical height `size`.
/// Pass `knockout = Some(surface_bg)` to render the authentic SF Symbols `mic.slash.fill` cutout gap!
#[allow(clippy::too_many_arguments)]
pub fn draw_mic_glyph_ex(
    rt: &ID2D1RenderTarget,
    factory: &ID2D1Factory,
    round_stroke: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    size: f32,
    color: D2D1_COLOR_F,
    slash: bool,
    knockout: Option<D2D1_COLOR_F>,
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

        // Capsule body (refined Apple proportions)
        let cap = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: -4.8,
                top: -13.2,
                right: 4.8,
                bottom: 3.6,
            },
            radiusX: 4.8,
            radiusY: 4.8,
        };
        rt.FillRoundedRectangle(&cap, &brush);

        // Cradle arc
        if let Ok(geo) = factory.CreatePathGeometry() {
            if let Ok(sink) = geo.Open() {
                sink.BeginFigure(D2D_POINT_2F { x: -9.0, y: -1.4 }, D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F { x: 9.0, y: -1.4 },
                    size: D2D_SIZE_F {
                        width: 9.0,
                        height: 9.0,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                let _ = sink.Close();
                rt.DrawGeometry(&geo, &brush, 2.35, round_stroke);
            }
        }

        // Stem & base
        rt.DrawLine(
            D2D_POINT_2F { x: 0.0, y: 7.6 },
            D2D_POINT_2F { x: 0.0, y: 12.8 },
            &brush,
            2.35,
            round_stroke,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: -5.4, y: 12.8 },
            D2D_POINT_2F { x: 5.4, y: 12.8 },
            &brush,
            2.35,
            round_stroke,
        );

        // Authentic SF Symbols `mic.slash.fill`: parallel surface knockout gap + crisp foreground slash
        if slash {
            if let Some(ko_col) = knockout {
                if let Ok(ko_br) = rt.CreateSolidColorBrush(&ko_col, None) {
                    // Offset slightly perpendicular to create clean Apple cutout border
                    rt.DrawLine(
                        D2D_POINT_2F { x: -10.8, y: -12.6 },
                        D2D_POINT_2F { x: 12.6, y: 10.8 },
                        &ko_br,
                        4.8,
                        round_stroke,
                    );
                }
            }
            rt.DrawLine(
                D2D_POINT_2F { x: -11.4, y: -11.4 },
                D2D_POINT_2F { x: 11.4, y: 11.4 },
                &brush,
                2.55,
                round_stroke,
            );
        }

        rt.SetTransform(&prev_transform);
    }
}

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
    draw_mic_glyph_ex(rt, factory, round_stroke, cx, cy, size, color, slash, None);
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
