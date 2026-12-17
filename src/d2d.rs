use crate::theme::rgba;
use std::f32::consts::TAU;
use std::mem::ManuallyDrop;
use windows::core::{Interface, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1Geometry, ID2D1PathGeometry,
    ID2D1RenderTarget, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT,
    D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND, D2D1_COMBINE_MODE_EXCLUDE, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

/// Semantic tray icon state rendered as a 2026 obsidian/titanium studio squircle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayVisualState {
    Active,
    Muted,
    Ptt,
}

/// Apple WWDC 2018 critically-damped / velocity-preserving interruptible spring.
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

    /// Inject a velocity impulse without overwriting live `value` (true WWDC interruptibility).
    pub fn impulse(&mut self, delta_v: f32, reduced_motion: bool) {
        if !reduced_motion {
            self.velocity += delta_v;
        }
    }

    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    pub fn is_settled(&self) -> bool {
        (self.target - self.value).abs() < 0.0015 && self.velocity.abs() < 0.004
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

/// Apply a subtle centered press/pop/lift scale around `rect`.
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

/// Build a true G² continuous Apple superellipse squircle geometry inside `rect`.
/// `exponent = 4.6` matches Apple Control Center / macOS Tahoe tile continuous curvature.
pub unsafe fn create_squircle_geometry(
    factory: &ID2D1Factory,
    rect: D2D_RECT_F,
    exponent: f32,
) -> Option<ID2D1PathGeometry> {
    let cx = (rect.left + rect.right) * 0.5;
    let cy = (rect.top + rect.bottom) * 0.5;
    let rx = ((rect.right - rect.left) * 0.5).max(0.5);
    let ry = ((rect.bottom - rect.top) * 0.5).max(0.5);
    let p = 2.0 / exponent;

    let geo = factory.CreatePathGeometry().ok()?;
    let sink = geo.Open().ok()?;
    const SAMPLES: usize = 80;
    for i in 0..SAMPLES {
        let theta = (i as f32 / SAMPLES as f32) * TAU;
        let ct = theta.cos();
        let st = theta.sin();
        let x = cx + ct.signum() * ct.abs().powf(p) * rx;
        let y = cy + st.signum() * st.abs().powf(p) * ry;
        let pt = D2D_POINT_2F { x, y };
        if i == 0 {
            sink.BeginFigure(pt, D2D1_FIGURE_BEGIN_FILLED);
        } else {
            sink.AddLine(pt);
        }
    }
    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    let _ = sink.Close();
    Some(geo)
}

pub struct D2DContext {
    pub d2d: ID2D1Factory,
    pub round_stroke: ID2D1StrokeStyle,
}

impl D2DContext {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                ..Default::default()
            };
            let round_stroke = d2d.CreateStrokeStyle(&stroke_props, None)?;
            Ok(Self { d2d, round_stroke })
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

    /// Render a 2026 machined obsidian/titanium continuous-squircle tray icon
    /// with crisp directional Fresnel rim, satin silver SF mic, and true cutout slash / LED.
    pub fn render_tray_icon(&self, state: TrayVisualState) -> Option<HICON> {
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

                let outer_rect = D2D_RECT_F {
                    left: 3.0,
                    top: 3.0,
                    right: 61.0,
                    bottom: 61.0,
                };
                let rim_rect = D2D_RECT_F {
                    left: 4.0,
                    top: 4.0,
                    right: 60.0,
                    bottom: 60.0,
                };
                let squircle = create_squircle_geometry(&self.d2d, outer_rect, 4.6);
                let rim_sq = create_squircle_geometry(&self.d2d, rim_rect, 4.6);

                // 1. Machined Obsidian-Titanium radial chassis
                let body_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: rgba(44, 48, 58, 1.0),
                    },
                    D2D1_GRADIENT_STOP {
                        position: 0.55,
                        color: rgba(18, 20, 26, 1.0),
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: rgba(9, 10, 14, 1.0),
                    },
                ];
                if let (Some(sq), Ok(sc)) = (
                    &squircle,
                    rt.CreateGradientStopCollection(
                        &body_stops,
                        D2D1_GAMMA_2_2,
                        D2D1_EXTEND_MODE_CLAMP,
                    ),
                ) {
                    let rp = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center: D2D_POINT_2F { x: 22.0, y: 16.0 },
                        gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                        radiusX: 52.0,
                        radiusY: 52.0,
                    };
                    if let Ok(br) = rt.CreateRadialGradientBrush(&rp, None, &sc) {
                        rt.FillGeometry(sq, &br, None);
                    }
                }

                let (accent, glyph_col, slash_p) = match state {
                    TrayVisualState::Active => {
                        (rgba(48, 209, 88, 1.0), rgba(242, 245, 250, 1.0), 0.0f32)
                    }
                    TrayVisualState::Ptt => {
                        (rgba(255, 159, 10, 1.0), rgba(255, 224, 178, 1.0), 0.0f32)
                    }
                    TrayVisualState::Muted => {
                        (rgba(255, 69, 58, 1.0), rgba(255, 79, 68, 1.0), 1.0f32)
                    }
                };

                // 2. Subtle localized status sheen inside obsidian lens
                let aura_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: D2D1_COLOR_F { a: 0.24, ..accent },
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: D2D1_COLOR_F { a: 0.0, ..accent },
                    },
                ];
                if let (Some(sq), Ok(sc)) = (
                    &squircle,
                    rt.CreateGradientStopCollection(
                        &aura_stops,
                        D2D1_GAMMA_2_2,
                        D2D1_EXTEND_MODE_CLAMP,
                    ),
                ) {
                    let rp = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center: D2D_POINT_2F { x: 32.0, y: 34.0 },
                        gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                        radiusX: 24.0,
                        radiusY: 24.0,
                    };
                    if let Ok(br) = rt.CreateRadialGradientBrush(&rp, None, &sc) {
                        rt.FillGeometry(sq, &br, None);
                    }
                }

                // 3. Directional anodized titanium chamfer rim
                let rim_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: rgba(255, 255, 255, 0.46),
                    },
                    D2D1_GRADIENT_STOP {
                        position: 0.42,
                        color: rgba(255, 255, 255, 0.12),
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: rgba(164, 204, 255, 0.26),
                    },
                ];
                if let (Some(rsq), Ok(sc)) = (
                    &rim_sq,
                    rt.CreateGradientStopCollection(
                        &rim_stops,
                        D2D1_GAMMA_2_2,
                        D2D1_EXTEND_MODE_CLAMP,
                    ),
                ) {
                    let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: D2D_POINT_2F { x: 10.0, y: 3.0 },
                        endPoint: D2D_POINT_2F { x: 54.0, y: 61.0 },
                    };
                    if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                        rt.DrawGeometry(rsq, &br, 1.75, None);
                    }
                }

                // 4. True alpha-cutout SF mic glyph
                let base_rt: ID2D1RenderTarget = rt.cast().unwrap();
                draw_mic_glyph_cutout(
                    &base_rt,
                    &self.d2d,
                    &self.round_stroke,
                    32.0,
                    33.0,
                    34.0,
                    glyph_col,
                    slash_p,
                );

                // 5. High-contrast jewel status LED in top-right corner when unmuted/PTT
                if slash_p < 0.5 {
                    let led_pt = D2D_POINT_2F { x: 47.0, y: 17.0 };
                    if let Ok(ko) = rt.CreateSolidColorBrush(&rgba(12, 14, 19, 0.96), None) {
                        rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: led_pt,
                                radiusX: 8.4,
                                radiusY: 8.4,
                            },
                            &ko,
                        );
                    }
                    if let Ok(led) = rt.CreateSolidColorBrush(&accent, None) {
                        rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: led_pt,
                                radiusX: 6.1,
                                radiusY: 6.1,
                            },
                            &led,
                        );
                    }
                }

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

/// Draw a crisp SF-Symbols `mic.fill` / `mic.slash.fill` centered at `(cx, cy)` with height `size`.
/// Uses a TRUE Direct2D geometric exclusion layer (`D2D1_COMBINE_MODE_EXCLUDE`) so the slash cutout
/// reveals the real underlying translucent glass gradient with ZERO opaque paint-over stripe!
/// `slash_progress` in `0.0..=1.0` smoothly animates the slash draw-in and cutout mask!
#[allow(clippy::too_many_arguments)]
pub fn draw_mic_glyph_cutout(
    rt: &ID2D1RenderTarget,
    factory: &ID2D1Factory,
    round_stroke: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    size: f32,
    color: D2D1_COLOR_F,
    slash_progress: f32,
) {
    let sp = slash_progress.clamp(0.0, 1.0);
    unsafe {
        let Ok(brush) = rt.CreateSolidColorBrush(&color, None) else {
            return;
        };

        let mut prev_transform = Matrix3x2::default();
        rt.GetTransform(&mut prev_transform);

        let scale = size / 32.0;
        let local = Matrix3x2 {
            M11: scale,
            M12: 0.0,
            M21: 0.0,
            M22: scale,
            M31: cx,
            M32: cy,
        };
        let combined = mul_matrix(local, prev_transform);
        rt.SetTransform(&combined);

        let p0 = D2D_POINT_2F { x: -11.4, y: -11.4 };
        let p1 = D2D_POINT_2F {
            x: -11.4 + 22.8 * sp,
            y: -11.4 + 22.8 * sp,
        };

        // True geometric cutout mask excluding the diagonal gap (zero opaque whiteout stripe!)
        let mut layer_params: Option<D2D1_LAYER_PARAMETERS> = None;
        if sp > 0.02 {
            if let Some(mask_geo) = build_slash_exclusion_mask(factory, p0, p1) {
                let params = D2D1_LAYER_PARAMETERS {
                    contentBounds: D2D_RECT_F {
                        left: -20.0,
                        top: -20.0,
                        right: 20.0,
                        bottom: 20.0,
                    },
                    geometricMask: ManuallyDrop::new(Some(mask_geo)),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS_NONE,
                };
                rt.PushLayer(&params, None);
                layer_params = Some(params);
            }
        }

        // Capsule body (refined Apple SF Symbols proportions)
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

        if let Some(mut params) = layer_params {
            rt.PopLayer();
            ManuallyDrop::drop(&mut params.geometricMask);
            ManuallyDrop::drop(&mut params.opacityBrush);
        }

        // Crisp foreground slash drawn cleanly through the transparent alpha cutout
        if sp > 0.02 {
            rt.DrawLine(p0, p1, &brush, 2.55, round_stroke);
        }

        rt.SetTransform(&prev_transform);
    }
}

/// Build `[-20..20]^2 EXCLUDE (oriented diagonal slash cutout band)` for razor-sharp alpha cutout.
unsafe fn build_slash_exclusion_mask(
    factory: &ID2D1Factory,
    p0: D2D_POINT_2F,
    p1: D2D_POINT_2F,
) -> Option<ID2D1Geometry> {
    let outer = factory
        .CreateRectangleGeometry(&D2D_RECT_F {
            left: -20.0,
            top: -20.0,
            right: 20.0,
            bottom: 20.0,
        })
        .ok()?;

    let inv_s2 = std::f32::consts::FRAC_1_SQRT_2;
    let pad = 2.0f32;
    let sx = p0.x - inv_s2 * pad;
    let sy = p0.y - inv_s2 * pad;
    let ex = p1.x + inv_s2 * pad;
    let ey = p1.y + inv_s2 * pad;

    let nx = inv_s2;
    let ny = -inv_s2;
    let d_pos = 3.6f32;
    let d_neg = 1.8f32;

    let band = factory.CreatePathGeometry().ok()?;
    let bsink = band.Open().ok()?;
    bsink.BeginFigure(
        D2D_POINT_2F {
            x: sx + nx * d_pos,
            y: sy + ny * d_pos,
        },
        D2D1_FIGURE_BEGIN_FILLED,
    );
    bsink.AddLine(D2D_POINT_2F {
        x: ex + nx * d_pos,
        y: ey + ny * d_pos,
    });
    bsink.AddLine(D2D_POINT_2F {
        x: ex - nx * d_neg,
        y: ey - ny * d_neg,
    });
    bsink.AddLine(D2D_POINT_2F {
        x: sx - nx * d_neg,
        y: sy - ny * d_neg,
    });
    bsink.EndFigure(D2D1_FIGURE_END_CLOSED);
    let _ = bsink.Close();

    let combined = factory.CreatePathGeometry().ok()?;
    let csink = combined.Open().ok()?;
    let band_geo: ID2D1Geometry = band.cast().ok()?;
    outer
        .CombineWithGeometry(&band_geo, D2D1_COMBINE_MODE_EXCLUDE, None, 0.25, &csink)
        .ok()?;
    let _ = csink.Close();
    combined.cast().ok()
}

#[inline]
fn mul_matrix(a: Matrix3x2, b: Matrix3x2) -> Matrix3x2 {
    Matrix3x2 {
        M11: a.M11 * b.M11 + a.M12 * b.M21,
        M12: a.M11 * b.M12 + a.M12 * b.M22,
        M21: a.M21 * b.M11 + a.M22 * b.M21,
        M22: a.M21 * b.M12 + a.M22 * b.M22,
        M31: a.M31 * b.M11 + a.M32 * b.M21 + b.M31,
        M32: a.M31 * b.M12 + a.M32 * b.M22 + b.M32,
    }
}

pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn pcwstr(buf: &[u16]) -> PCWSTR {
    PCWSTR(buf.as_ptr())
}
