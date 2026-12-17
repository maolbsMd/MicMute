use crate::config::{IndicatorSize, IndicatorStyle};
use crate::d2d::{draw_mic_glyph, draw_text_utf16, D2DContext};
use crate::i18n::{strings, Language};
use crate::theme::rgba;
use std::cell::RefCell;
use std::rc::Rc;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP,
    D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DCRenderTarget, ID2D1RenderTarget, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM,
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetMonitorInfoW,
    MonitorFromPoint, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW,
    GetWindowRect, LoadCursorW, PostMessageW, RegisterClassExW, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, UpdateLayeredWindow, CS_DBLCLKS, GWL_EXSTYLE, GWLP_USERDATA, HWND_TOPMOST,
    IDC_ARROW, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE,
    ULW_ALPHA, WM_APP, WM_DPICHANGED, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_RBUTTONUP, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

pub const WM_APP_OVERLAY_TOGGLE: u32 = WM_APP + 30;
pub const WM_APP_OVERLAY_MENU: u32 = WM_APP + 31;
pub const WM_APP_OVERLAY_MOVED: u32 = WM_APP + 32;

const OVERLAY_CLASS: PCWSTR = w!("MicMuteV3OverlayClass");

struct OverlayInner {
    host_hwnd: HWND,
    hwnd: HWND,
    d2d: Rc<D2DContext>,
    dc_rt: ID2D1DCRenderTarget,
    style: IndicatorStyle,
    size: IndicatorSize,
    dark: bool,
    lang: Language,
    muted: bool,
    ptt_active: bool,
    locked: bool,
    visible: bool,
    smoothed_level: f32,
    dpi: f32,
    pos_x: i32,
    pos_y: i32,
    dragging: bool,
    drag_offset_x: i32,
    drag_offset_y: i32,
    drag_moved: bool,
}

pub struct FloatingOverlay {
    inner: Rc<RefCell<OverlayInner>>,
}

impl FloatingOverlay {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        host_hwnd: HWND,
        d2d: Rc<D2DContext>,
        style: IndicatorStyle,
        size: IndicatorSize,
        dark: bool,
        lang: Language,
        locked: bool,
        x: i32,
        y: i32,
    ) -> windows::core::Result<Self> {
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_DBLCLKS,
                lpfnWndProc: Some(overlay_wndproc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: OVERLAY_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);

            let mut ex_style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            if locked {
                ex_style |= WS_EX_TRANSPARENT;
            }

            let hwnd = CreateWindowExW(
                ex_style,
                OVERLAY_CLASS,
                w!("MicMute Indicator"),
                WS_POPUP,
                x,
                y,
                148,
                58,
                None,
                None,
                hinst,
                None,
            )?;

            let dpi = (GetDpiForWindow(hwnd).max(96)) as f32;
            let dc_rt = d2d.create_dc_render_target()?;

            let inner = Rc::new(RefCell::new(OverlayInner {
                host_hwnd,
                hwnd,
                d2d,
                dc_rt,
                style,
                size,
                dark,
                lang,
                muted: false,
                ptt_active: false,
                locked,
                visible: false,
                smoothed_level: 0.0,
                dpi,
                pos_x: x,
                pos_y: y,
                dragging: false,
                drag_offset_x: 0,
                drag_offset_y: 0,
                drag_moved: false,
            }));

            let ptr = Rc::into_raw(Rc::clone(&inner));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);

            let overlay = Self { inner };
            overlay.clamp_and_place(x, y);
            overlay.render();
            Ok(overlay)
        }
    }

    pub fn set_visible(&self, show: bool) {
        let hwnd = {
            let mut st = self.inner.borrow_mut();
            st.visible = show;
            st.hwnd
        };
        if show {
            self.render();
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        } else {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn is_visible(&self) -> bool {
        self.inner.borrow().visible
    }

    pub fn set_state(&self, muted: bool, ptt_active: bool) {
        {
            let mut st = self.inner.borrow_mut();
            st.muted = muted;
            st.ptt_active = ptt_active;
            if muted {
                st.smoothed_level = 0.0;
            }
        }
        if self.is_visible() {
            self.render();
        }
    }

    pub fn update_level(&self, raw_peak: f32) -> bool {
        let changed = {
            let mut st = self.inner.borrow_mut();
            if !st.visible || st.muted {
                return false;
            }
            let target = (raw_peak * 2.4).clamp(0.0, 1.0);
            let prev = st.smoothed_level;
            let next = if target > prev {
                prev + (target - prev) * 0.55
            } else {
                prev * 0.72
            };
            let snapped = if next < 0.015 { 0.0 } else { next };
            st.smoothed_level = snapped;
            (snapped - prev).abs() > 0.008
        };
        if changed {
            self.render();
        }
        changed
    }

    pub fn set_appearance(
        &self,
        style: IndicatorStyle,
        size: IndicatorSize,
        dark: bool,
        lang: Language,
    ) {
        let (x, y) = {
            let mut st = self.inner.borrow_mut();
            st.style = style;
            st.size = size;
            st.dark = dark;
            st.lang = lang;
            (st.pos_x, st.pos_y)
        };
        self.clamp_and_place(x, y);
        if self.is_visible() {
            self.render();
        }
    }

    pub fn set_locked(&self, locked: bool) {
        let hwnd = {
            let mut st = self.inner.borrow_mut();
            st.locked = locked;
            st.hwnd
        };
        unsafe {
            let cur = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let next = if locked {
                cur | (WS_EX_TRANSPARENT.0 as isize)
            } else {
                cur & !(WS_EX_TRANSPARENT.0 as isize)
            };
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        if self.is_visible() {
            self.render();
        }
    }

    pub fn position(&self) -> (i32, i32) {
        let st = self.inner.borrow();
        (st.pos_x, st.pos_y)
    }

    pub fn clamp_and_place(&self, x: i32, y: i32) {
        let (px_w, px_h) = self.pixel_dimensions();
        let (clamped_x, clamped_y) = clamp_to_nearest_monitor(x, y, px_w, px_h);
        {
            let mut st = self.inner.borrow_mut();
            st.pos_x = clamped_x;
            st.pos_y = clamped_y;
        }
        self.render();
    }

    fn pixel_dimensions(&self) -> (i32, i32) {
        let st = self.inner.borrow();
        let (lw, lh) = logical_dimensions(st.style, st.size);
        let scale = st.dpi / 96.0;
        ((lw * scale).ceil() as i32, (lh * scale).ceil() as i32)
    }

    pub fn render(&self) {
        let st = self.inner.borrow();
        render_inner(&st);
    }
}

impl Drop for FloatingOverlay {
    fn drop(&mut self) {
        let hwnd = self.inner.borrow().hwnd;
        unsafe {
            let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if ptr != 0 {
                let _ = Rc::from_raw(ptr as *const RefCell<OverlayInner>);
            }
            let _ = DestroyWindow(hwnd);
        }
    }
}

pub fn logical_dimensions(style: IndicatorStyle, size: IndicatorSize) -> (f32, f32) {
    match style {
        IndicatorStyle::Capsule => {
            let s = size.scale();
            (126.0 * s + 20.0, 36.0 * s + 20.0)
        }
        IndicatorStyle::Triangle => {
            let side = size.triangle_px();
            (side + 22.0, side + 22.0)
        }
    }
}

fn clamp_to_nearest_monitor(x: i32, y: i32, w: i32, h: i32) -> (i32, i32) {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let work = mi.rcWork;
            let max_x = (work.right - w).max(work.left);
            let max_y = (work.bottom - h).max(work.top);
            return (x.clamp(work.left, max_x), y.clamp(work.top, max_y));
        }
    }
    (x.max(0), y.max(0))
}

fn render_inner(st: &OverlayInner) {
    let (lw, lh) = logical_dimensions(st.style, st.size);
    let dpi_scale = st.dpi / 96.0;
    let px_w = (lw * dpi_scale).ceil() as i32;
    let px_h = (lh * dpi_scale).ceil() as i32;
    if px_w <= 0 || px_h <= 0 {
        return;
    }

    unsafe {
        let mem_dc = CreateCompatibleDC(None);
        if mem_dc.is_invalid() {
            return;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: px_w,
                biHeight: -px_h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(hbm) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(mem_dc);
            return;
        };
        let old = SelectObject(mem_dc, hbm);

        let rc = RECT {
            left: 0,
            top: 0,
            right: px_w,
            bottom: px_h,
        };
        if st.dc_rt.BindDC(mem_dc, &rc).is_ok() {
            st.dc_rt.SetDpi(st.dpi, st.dpi);
            st.dc_rt.BeginDraw();
            st.dc_rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let rt: ID2D1RenderTarget = st.dc_rt.cast().unwrap();
            paint_indicator(
                &rt,
                &st.d2d,
                0.0,
                0.0,
                st.style,
                st.size,
                st.dark,
                st.lang,
                st.muted,
                st.ptt_active,
                st.locked,
                st.smoothed_level,
            );

            let _ = st.dc_rt.EndDraw(None, None);
        }

        let dst_pt = POINT {
            x: st.pos_x,
            y: st.pos_y,
        };
        let win_sz = SIZE { cx: px_w, cy: px_h };
        let src_pt = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        let _ = UpdateLayeredWindow(
            st.hwnd,
            None,
            Some(&dst_pt),
            Some(&win_sz),
            mem_dc,
            Some(&src_pt),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );

        SelectObject(mem_dc, old);
        let _ = DeleteObject(hbm);
        let _ = DeleteDC(mem_dc);
    }
}

/// Shared indicator renderer used by BOTH the live layered floating overlay AND the live inline Settings preview.
#[allow(clippy::too_many_arguments)]
pub fn paint_indicator(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    ox: f32,
    oy: f32,
    style: IndicatorStyle,
    size: IndicatorSize,
    dark: bool,
    lang: Language,
    muted: bool,
    ptt_active: bool,
    locked: bool,
    level: f32,
) {
    let (lw, lh) = logical_dimensions(style, size);
    match style {
        IndicatorStyle::Capsule => paint_capsule(
            rt, d2d, ox, oy, lw, lh, size.scale(), dark, lang, muted, ptt_active, locked, level,
        ),
        IndicatorStyle::Triangle => paint_triangle(
            rt,
            d2d,
            ox,
            oy,
            lw,
            lh,
            size.triangle_px(),
            dark,
            lang,
            muted,
            ptt_active,
            locked,
            level,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_capsule(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    ox: f32,
    oy: f32,
    lw: f32,
    lh: f32,
    s: f32,
    dark: bool,
    lang: Language,
    muted: bool,
    ptt_active: bool,
    locked: bool,
    level: f32,
) {
    let pad = 10.0;
    let rect = D2D_RECT_F {
        left: ox + pad,
        top: oy + pad,
        right: ox + lw - pad,
        bottom: oy + lh - pad,
    };
    let h = rect.bottom - rect.top;
    let radius = h * 0.5;
    let alpha_mul = if locked { 0.70 } else { 1.0 };

    let accent = if muted {
        if dark {
            rgba(255, 69, 58, 1.0)
        } else {
            rgba(255, 59, 48, 1.0)
        }
    } else if ptt_active {
        if dark {
            rgba(255, 159, 10, 1.0)
        } else {
            rgba(255, 149, 0, 1.0)
        }
    } else if dark {
        rgba(48, 209, 88, 1.0)
    } else {
        rgba(52, 199, 89, 1.0)
    };

    unsafe {
        // Multi-layer Apple ambient elevation shadow
        if !locked {
            for (dy, spread, a) in [(5.0f32, 3.2f32, 0.08f32), (2.2, 1.2, 0.14), (0.8, 0.3, 0.10)]
            {
                if let Ok(sh_br) = rt.CreateSolidColorBrush(&rgba(0, 0, 0, a), None) {
                    let sh = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: rect.left - spread * 0.5,
                            top: rect.top + dy - spread * 0.3,
                            right: rect.right + spread * 0.5,
                            bottom: rect.bottom + dy + spread * 0.5,
                        },
                        radiusX: radius + spread * 0.5,
                        radiusY: radius + spread * 0.5,
                    };
                    rt.FillRoundedRectangle(&sh, &sh_br);
                }
            }
        }

        // Dynamic Island liquid-glass body fill
        let bg = if dark {
            if muted {
                rgba(28, 14, 16, 0.92 * alpha_mul)
            } else {
                rgba(14, 14, 18, 0.90 * alpha_mul)
            }
        } else if muted {
            rgba(255, 246, 246, 0.94 * alpha_mul)
        } else {
            rgba(254, 254, 255, 0.94 * alpha_mul)
        };
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };
        if let Ok(bg_br) = rt.CreateSolidColorBrush(&bg, None) {
            rt.FillRoundedRectangle(&rr, &bg_br);
        }

        // Overhead specular glass sheen on upper curve
        if !locked {
            let sheen_stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: if dark {
                        rgba(255, 255, 255, 0.11)
                    } else {
                        rgba(255, 255, 255, 0.72)
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(255, 255, 255, 0.0),
                },
            ];
            if let Ok(sc) = rt.CreateGradientStopCollection(
                &sheen_stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            ) {
                let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: D2D_POINT_2F {
                        x: rect.left,
                        y: rect.top,
                    },
                    endPoint: D2D_POINT_2F {
                        x: rect.left,
                        y: rect.top + h * 0.52,
                    },
                };
                if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                    rt.FillRoundedRectangle(&rr, &br);
                }
            }
        }

        // Top-lit Fresnel glass rim gradient (brighter top edge catching overhead light)
        let (rim_top, rim_bot) = if muted {
            (
                D2D1_COLOR_F {
                    a: 0.55 * alpha_mul,
                    ..accent
                },
                D2D1_COLOR_F {
                    a: 0.22 * alpha_mul,
                    ..accent
                },
            )
        } else if level > 0.08 {
            (
                D2D1_COLOR_F {
                    a: (0.35 + 0.50 * level) * alpha_mul,
                    ..accent
                },
                D2D1_COLOR_F {
                    a: 0.18 * alpha_mul,
                    ..accent
                },
            )
        } else if dark {
            (
                rgba(255, 255, 255, 0.24 * alpha_mul),
                rgba(255, 255, 255, 0.06 * alpha_mul),
            )
        } else {
            (
                rgba(0, 0, 0, 0.08 * alpha_mul),
                rgba(0, 0, 0, 0.14 * alpha_mul),
            )
        };
        let rim_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rim_top,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rim_bot,
            },
        ];
        if let Ok(sc) =
            rt.CreateGradientStopCollection(&rim_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: rect.left,
                    y: rect.top,
                },
                endPoint: D2D_POINT_2F {
                    x: rect.left,
                    y: rect.bottom,
                },
            };
            if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                rt.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: rect.left + 0.5,
                            top: rect.top + 0.5,
                            right: rect.right - 0.5,
                            bottom: rect.bottom - 0.5,
                        },
                        radiusX: radius - 0.5,
                        radiusY: radius - 0.5,
                    },
                    &br,
                    1.0,
                    None,
                );
            }
        }

        // Left circular Apple status orb with concentric live voice halo
        let badge_r = h * 0.345;
        let badge_cx = rect.left + h * 0.5;
        let badge_cy = rect.top + h * 0.5;

        if !muted && level > 0.05 {
            let halo_col = D2D1_COLOR_F {
                a: (0.16 + 0.24 * level) * alpha_mul,
                ..accent
            };
            if let Ok(h_br) = rt.CreateSolidColorBrush(&halo_col, None) {
                let halo_r = badge_r + 3.4 * s * level;
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: badge_cx,
                            y: badge_cy,
                        },
                        radiusX: halo_r,
                        radiusY: halo_r,
                    },
                    &h_br,
                );
            }
        }

        let badge_col = D2D1_COLOR_F {
            a: 0.98 * alpha_mul,
            ..accent
        };
        if let Ok(b_br) = rt.CreateSolidColorBrush(&badge_col, None) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: badge_cx,
                        y: badge_cy,
                    },
                    radiusX: badge_r,
                    radiusY: badge_r,
                },
                &b_br,
            );
        }

        draw_mic_glyph(
            rt,
            &d2d.d2d,
            &d2d.round_stroke,
            badge_cx,
            badge_cy,
            badge_r * 1.18,
            rgba(255, 255, 255, 0.98 * alpha_mul),
            muted,
        );

        // Optical status label
        let loc = strings(lang);
        let label = if muted {
            loc.badge_muted
        } else if ptt_active {
            loc.badge_talking
        } else {
            loc.badge_on
        };
        let txt_col = if muted {
            D2D1_COLOR_F {
                a: 0.96 * alpha_mul,
                ..accent
            }
        } else if dark {
            rgba(248, 248, 252, 0.96 * alpha_mul)
        } else {
            rgba(28, 28, 30, 0.92 * alpha_mul)
        };
        if let (Ok(fmt), Ok(t_br)) = (
            d2d.text_format(
                11.3 * s,
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                lang,
            ),
            rt.CreateSolidColorBrush(&txt_col, None),
        ) {
            let txt_rc = D2D_RECT_F {
                left: badge_cx + badge_r + 8.0 * s,
                top: rect.top,
                right: rect.right - 36.0 * s,
                bottom: rect.bottom,
            };
            draw_text_utf16(rt, label, &fmt, &txt_rc, &t_br);
        }

        // Right 5-bar symmetrical Dynamic-Island waveform visualizer
        let eq_right = rect.right - 12.0 * s;
        let bar_w = 2.4 * s;
        let bar_gap = 2.4 * s;
        let max_bar_h = h * 0.46;
        let weights = [0.42f32, 0.78, 1.0, 0.72, 0.38];

        for (i, &w_mul) in weights.iter().enumerate() {
            let bx = eq_right - (4 - i) as f32 * (bar_w + bar_gap) - bar_w;
            let bh = if muted {
                bar_w
            } else {
                (bar_w + (max_bar_h - bar_w) * (level * w_mul).clamp(0.0, 1.0)).max(bar_w)
            };
            let by = badge_cy - bh * 0.5;
            let bar_col = if muted {
                D2D1_COLOR_F {
                    a: 0.28 * alpha_mul,
                    ..accent
                }
            } else if level > 0.03 {
                D2D1_COLOR_F {
                    a: (0.48 + 0.52 * level) * alpha_mul,
                    ..accent
                }
            } else if dark {
                rgba(255, 255, 255, 0.22 * alpha_mul)
            } else {
                rgba(0, 0, 0, 0.16 * alpha_mul)
            };
            if let Ok(br) = rt.CreateSolidColorBrush(&bar_col, None) {
                let brr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bx,
                        top: by,
                        right: bx + bar_w,
                        bottom: by + bh,
                    },
                    radiusX: bar_w * 0.5,
                    radiusY: bar_w * 0.5,
                };
                rt.FillRoundedRectangle(&brr, &br);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_triangle(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    ox: f32,
    oy: f32,
    lw: f32,
    lh: f32,
    side: f32,
    dark: bool,
    lang: Language,
    muted: bool,
    ptt_active: bool,
    locked: bool,
    level: f32,
) {
    let cx = ox + lw * 0.5;
    let margin = (lh - side) * 0.5;

    let top_y = oy + margin + 3.0;
    let bot_y = oy + lh - margin - 4.0;
    let tri_h = bot_y - top_y;
    let half_w = tri_h * 0.56;
    let centroid_y = (top_y + bot_y + bot_y) / 3.0;

    let p_top = D2D_POINT_2F { x: cx, y: top_y };
    let p_bl = D2D_POINT_2F {
        x: cx - half_w,
        y: bot_y,
    };
    let p_br = D2D_POINT_2F {
        x: cx + half_w,
        y: bot_y,
    };

    let build_tri = |dy: f32| -> Option<windows::Win32::Graphics::Direct2D::ID2D1PathGeometry> {
        unsafe {
            let geo = d2d.d2d.CreatePathGeometry().ok()?;
            let sink = geo.Open().ok()?;
            sink.BeginFigure(
                D2D_POINT_2F {
                    x: p_top.x,
                    y: p_top.y + dy,
                },
                D2D1_FIGURE_BEGIN_FILLED,
            );
            sink.AddLine(D2D_POINT_2F {
                x: p_bl.x,
                y: p_bl.y + dy,
            });
            sink.AddLine(D2D_POINT_2F {
                x: p_br.x,
                y: p_br.y + dy,
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            let _ = sink.Close();
            Some(geo)
        }
    };

    let alpha_mul = if locked { 0.68 } else { 1.0 };
    let accent = if muted {
        rgba(255, 69, 58, 1.0)
    } else if ptt_active {
        rgba(255, 159, 10, 1.0)
    } else if dark {
        rgba(250, 250, 252, 1.0)
    } else {
        rgba(28, 28, 30, 1.0)
    };

    unsafe {
        if !locked {
            for (dy, a) in [(4.5f32, 0.08f32), (2.2, 0.14)] {
                if let (Some(sh_geo), Ok(sh_br)) =
                    (build_tri(dy), rt.CreateSolidColorBrush(&rgba(0, 0, 0, a), None))
                {
                    rt.FillGeometry(&sh_geo, &sh_br, None);
                }
            }
        }

        let Some(tri_geo) = build_tri(0.0) else {
            return;
        };

        let bg = if dark {
            if muted {
                rgba(36, 16, 18, 0.90 * alpha_mul)
            } else {
                rgba(16, 16, 20, 0.88 * alpha_mul)
            }
        } else if muted {
            rgba(255, 245, 245, 0.94 * alpha_mul)
        } else {
            rgba(252, 252, 255, 0.93 * alpha_mul)
        };
        if let Ok(bg_br) = rt.CreateSolidColorBrush(&bg, None) {
            rt.FillGeometry(&tri_geo, &bg_br, None);
        }

        if !locked {
            if let Ok(hl_geo) = d2d.d2d.CreatePathGeometry() {
                if let Ok(sink) = hl_geo.Open() {
                    sink.BeginFigure(p_top, D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLine(D2D_POINT_2F {
                        x: cx - half_w * 0.42,
                        y: top_y + tri_h * 0.42,
                    });
                    sink.AddLine(D2D_POINT_2F {
                        x: cx + half_w * 0.42,
                        y: top_y + tri_h * 0.42,
                    });
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    let _ = sink.Close();
                    let hl_col = if dark {
                        rgba(255, 255, 255, 0.10)
                    } else {
                        rgba(255, 255, 255, 0.62)
                    };
                    if let Ok(hl_br) = rt.CreateSolidColorBrush(&hl_col, None) {
                        rt.FillGeometry(&hl_geo, &hl_br, None);
                    }
                }
            }
        }

        let border_col = if muted {
            rgba(255, 69, 58, 0.50 * alpha_mul)
        } else if dark {
            rgba(255, 255, 255, 0.24 * alpha_mul)
        } else {
            rgba(0, 0, 0, 0.14 * alpha_mul)
        };
        if let Ok(bd_br) = rt.CreateSolidColorBrush(&border_col, None) {
            rt.DrawGeometry(&tri_geo, &bd_br, 1.15, &d2d.round_stroke);
        }

        if !muted && level > 0.02 {
            let leg = (half_w * half_w + tri_h * tri_h).sqrt();
            let perim = 2.0 * leg + 2.0 * half_w;
            let stroke_w = 2.4f32;
            let perim_units = perim / stroke_w;
            let on_u = (perim_units * level).max(0.5);
            let off_u = (perim_units - on_u).max(0.1);
            let dash_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                dashStyle: D2D1_DASH_STYLE_CUSTOM,
                ..Default::default()
            };
            let ring_col = if ptt_active {
                rgba(255, 159, 10, 0.94)
            } else {
                rgba(48, 209, 88, 0.94)
            };
            if let (Ok(dash_style), Ok(ring_br)) = (
                d2d.d2d.CreateStrokeStyle(&dash_props, Some(&[on_u, off_u])),
                rt.CreateSolidColorBrush(&ring_col, None),
            ) {
                rt.DrawGeometry(&tri_geo, &ring_br, stroke_w, &dash_style);
            }
        }

        if locked {
            let dot_col = if muted {
                rgba(255, 69, 58, 0.88)
            } else {
                rgba(48, 209, 88, 0.88)
            };
            if let Ok(d_br) = rt.CreateSolidColorBrush(&dot_col, None) {
                let dr = side * 0.085;
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: cx,
                            y: centroid_y,
                        },
                        radiusX: dr,
                        radiusY: dr,
                    },
                    &d_br,
                );
            }
            return;
        }

        draw_mic_glyph(
            rt,
            &d2d.d2d,
            &d2d.round_stroke,
            cx,
            centroid_y - tri_h * 0.08,
            side * 0.28,
            accent,
            muted,
        );

        let loc = strings(lang);
        let label = if muted {
            loc.badge_muted
        } else if ptt_active {
            loc.badge_talking
        } else {
            loc.badge_on
        };
        if let (Ok(fmt), Ok(t_br)) = (
            d2d.text_format(
                (side * 0.145).max(8.0),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                lang,
            ),
            rt.CreateSolidColorBrush(&accent, None),
        ) {
            let txt_rc = D2D_RECT_F {
                left: cx - half_w * 0.85,
                top: centroid_y + tri_h * 0.07,
                right: cx + half_w * 0.85,
                bottom: bot_y - 2.0,
            };
            draw_text_utf16(rt, label, &fmt, &txt_rc, &t_br);
        }
    }
}

unsafe extern "system" fn overlay_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<OverlayInner>;

    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }

    if !ptr.is_null() {
        let cell = &*ptr;
        match msg {
            WM_LBUTTONDOWN => {
                let can_drag = cell.try_borrow().map(|st| !st.locked).unwrap_or(false);
                if can_drag {
                    let mut pt = POINT::default();
                    let mut wr = RECT::default();
                    let _ = GetCursorPos(&mut pt);
                    let _ = GetWindowRect(hwnd, &mut wr);
                    if let Ok(mut st) = cell.try_borrow_mut() {
                        st.dragging = true;
                        st.drag_moved = false;
                        st.drag_offset_x = pt.x - wr.left;
                        st.drag_offset_y = pt.y - wr.top;
                    }
                    SetCapture(hwnd);
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let moved_pos = if let Ok(mut st) = cell.try_borrow_mut() {
                    if st.dragging {
                        let mut pt = POINT::default();
                        if GetCursorPos(&mut pt).is_ok() {
                            let nx = pt.x - st.drag_offset_x;
                            let ny = pt.y - st.drag_offset_y;
                            if (nx - st.pos_x).abs() > 2 || (ny - st.pos_y).abs() > 2 {
                                st.drag_moved = true;
                            }
                            if st.drag_moved {
                                st.pos_x = nx;
                                st.pos_y = ny;
                                Some((nx, ny))
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((x, y)) = moved_pos {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        x,
                        y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let (was_dragging, notify) = if let Ok(mut st) = cell.try_borrow_mut() {
                    if st.dragging {
                        st.dragging = false;
                        let n = if st.drag_moved {
                            Some((st.host_hwnd, st.pos_x, st.pos_y))
                        } else {
                            None
                        };
                        (true, n)
                    } else {
                        (false, None)
                    }
                } else {
                    (false, None)
                };
                if was_dragging {
                    let _ = ReleaseCapture();
                }
                if let Some((host, x, y)) = notify {
                    let _ = PostMessageW(
                        host,
                        WM_APP_OVERLAY_MOVED,
                        WPARAM(x as isize as usize),
                        LPARAM(y as isize),
                    );
                }
                return LRESULT(0);
            }
            WM_LBUTTONDBLCLK => {
                let host = cell
                    .try_borrow()
                    .ok()
                    .and_then(|st| if st.locked { None } else { Some(st.host_hwnd) });
                if let Some(h) = host {
                    let _ = PostMessageW(h, WM_APP_OVERLAY_TOGGLE, WPARAM(0), LPARAM(0));
                }
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let host = cell
                    .try_borrow()
                    .ok()
                    .and_then(|st| if st.locked { None } else { Some(st.host_hwnd) });
                if let Some(h) = host {
                    let _ = PostMessageW(h, WM_APP_OVERLAY_MENU, WPARAM(0), LPARAM(0));
                }
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let new_dpi = (wparam.0 & 0xFFFF) as f32;
                if let Ok(mut st) = cell.try_borrow_mut() {
                    st.dpi = new_dpi.max(96.0);
                }
                if let Ok(st) = cell.try_borrow() {
                    render_inner(&st);
                }
                return LRESULT(0);
            }
            _ => {}
        }
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}
