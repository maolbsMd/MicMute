use crate::config::{IndicatorSize, IndicatorStyle};
use crate::d2d::{draw_mic_glyph, draw_text_utf16, D2DContext};
use crate::theme::rgba;
use std::cell::RefCell;
use std::rc::Rc;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DCRenderTarget, ID2D1RenderTarget, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM,
    D2D1_ELLIPSE, D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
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
    ShowWindow, UpdateLayeredWindow, CS_DBLCLKS, GWL_EXSTYLE, HWND_TOPMOST, IDC_ARROW,
    MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA,
    WM_APP, WM_DPICHANGED, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_RBUTTONUP, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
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
                140,
                60,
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

            // Store raw Rc pointer in GWLP_USERDATA (cleaned up on Drop)
            let ptr = Rc::into_raw(Rc::clone(&inner));
            SetWindowLongPtrW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                ptr as isize,
            );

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

    /// Update live meter level with smooth attack / decay.
    /// Returns `true` only if the visual level changed meaningfully (avoids redundant redraws).
    pub fn update_level(&self, raw_peak: f32) -> bool {
        let changed = {
            let mut st = self.inner.borrow_mut();
            if !st.visible || st.muted {
                return false;
            }
            let target = (raw_peak * 2.4).clamp(0.0, 1.0);
            let prev = st.smoothed_level;
            // Fast attack, smooth decay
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

    pub fn set_appearance(&self, style: IndicatorStyle, size: IndicatorSize, dark: bool) {
        let (x, y) = {
            let mut st = self.inner.borrow_mut();
            st.style = style;
            st.size = size;
            st.dark = dark;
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

    /// Multi-monitor safe placement: clamps within the nearest display's work area
    /// (supports secondary monitors with negative or > primary coordinates!).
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
            let ptr = SetWindowLongPtrW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                0,
            );
            if ptr != 0 {
                let _ = Rc::from_raw(ptr as *const RefCell<OverlayInner>);
            }
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn logical_dimensions(style: IndicatorStyle, size: IndicatorSize) -> (f32, f32) {
    match style {
        IndicatorStyle::Capsule => {
            let s = size.scale();
            // Capsule body (118 x 36) + 10px margin all around for ambient shadow
            (118.0 * s + 20.0, 36.0 * s + 20.0)
        }
        IndicatorStyle::Triangle => {
            // Square box with generous shadow margin so top vertex is NEVER clipped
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
                biHeight: -px_h, // Top-down 32bpp premultiplied BGRA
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
            match st.style {
                IndicatorStyle::Capsule => paint_capsule(&rt, st, lw, lh),
                IndicatorStyle::Triangle => paint_triangle(&rt, st, lw, lh),
            }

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

fn paint_capsule(rt: &ID2D1RenderTarget, st: &OverlayInner, lw: f32, lh: f32) {
    let s = st.size.scale();
    let pad = 10.0;
    let rect = D2D_RECT_F {
        left: pad,
        top: pad,
        right: lw - pad,
        bottom: lh - pad,
    };
    let h = rect.bottom - rect.top;
    let radius = h * 0.5;
    let alpha_mul = if st.locked { 0.68 } else { 1.0 };

    let accent = if st.muted {
        if st.dark {
            rgba(255, 69, 58, 1.0)
        } else {
            rgba(255, 59, 48, 1.0)
        }
    } else if st.ptt_active {
        if st.dark {
            rgba(255, 159, 10, 1.0)
        } else {
            rgba(255, 149, 0, 1.0)
        }
    } else if st.dark {
        rgba(48, 209, 88, 1.0)
    } else {
        rgba(52, 199, 89, 1.0)
    };

    unsafe {
        // Soft ambient drop shadow (omitted when locked for ultra-clean HUD look)
        if !st.locked {
            for (dy, spread, a) in [(4.0f32, 2.5f32, 0.10f32), (2.0, 1.0, 0.14)] {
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

        // Frosted pill body
        let bg = if st.dark {
            if st.muted {
                rgba(36, 20, 22, 0.90 * alpha_mul)
            } else {
                rgba(22, 22, 27, 0.88 * alpha_mul)
            }
        } else if st.muted {
            rgba(255, 245, 245, 0.93 * alpha_mul)
        } else {
            rgba(252, 252, 255, 0.92 * alpha_mul)
        };
        if let Ok(bg_br) = rt.CreateSolidColorBrush(&bg, None) {
            let rr = D2D1_ROUNDED_RECT {
                rect,
                radiusX: radius,
                radiusY: radius,
            };
            rt.FillRoundedRectangle(&rr, &bg_br);
        }

        // Crisp 1px Fresnel-like rim (tinted subtly when muted/speaking)
        let border_col = if st.muted {
            D2D1_COLOR_F {
                a: 0.42 * alpha_mul,
                ..accent
            }
        } else if st.smoothed_level > 0.08 {
            D2D1_COLOR_F {
                a: (0.28 + 0.45 * st.smoothed_level) * alpha_mul,
                ..accent
            }
        } else if st.dark {
            rgba(255, 255, 255, 0.15 * alpha_mul)
        } else {
            rgba(0, 0, 0, 0.10 * alpha_mul)
        };
        if let Ok(bd_br) = rt.CreateSolidColorBrush(&border_col, None) {
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.left + 0.5,
                    top: rect.top + 0.5,
                    right: rect.right - 0.5,
                    bottom: rect.bottom - 0.5,
                },
                radiusX: radius - 0.5,
                radiusY: radius - 0.5,
            };
            rt.DrawRoundedRectangle(&rr, &bd_br, 1.0, None);
        }

        // Left circular status badge with crisp white mic glyph
        let badge_r = h * 0.34;
        let badge_cx = rect.left + h * 0.5;
        let badge_cy = rect.top + h * 0.5;

        // Subtle pulse halo when speaking
        if !st.muted && st.smoothed_level > 0.05 {
            let halo_col = D2D1_COLOR_F {
                a: (0.16 + 0.22 * st.smoothed_level) * alpha_mul,
                ..accent
            };
            if let Ok(h_br) = rt.CreateSolidColorBrush(&halo_col, None) {
                let halo_r = badge_r + 3.2 * s * st.smoothed_level;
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
            a: 0.96 * alpha_mul,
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
            &st.d2d.d2d,
            &st.d2d.round_stroke,
            badge_cx,
            badge_cy,
            badge_r * 1.18,
            rgba(255, 255, 255, 0.98 * alpha_mul),
            st.muted,
        );

        // Status label
        let label = if st.muted {
            "MUTE"
        } else if st.ptt_active {
            "TALK"
        } else {
            "ON"
        };
        let txt_col = if st.muted {
            D2D1_COLOR_F {
                a: 0.95 * alpha_mul,
                ..accent
            }
        } else if st.dark {
            rgba(244, 244, 248, 0.95 * alpha_mul)
        } else {
            rgba(28, 28, 32, 0.92 * alpha_mul)
        };
        if let (Ok(fmt), Ok(t_br)) = (
            st.d2d
                .text_format(11.5 * s, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING),
            rt.CreateSolidColorBrush(&txt_col, None),
        ) {
            let txt_rc = D2D_RECT_F {
                left: badge_cx + badge_r + 8.0 * s,
                top: rect.top,
                right: rect.right - 32.0 * s,
                bottom: rect.bottom,
            };
            draw_text_utf16(rt, label, &fmt, &txt_rc, &t_br);
        }

        // Right 4-bar miniature live equalizer
        let eq_right = rect.right - 12.0 * s;
        let bar_w = 2.6 * s;
        let bar_gap = 2.6 * s;
        let max_bar_h = h * 0.44;
        let weights = [0.55f32, 1.0, 0.78, 0.45];

        for (i, &w_mul) in weights.iter().enumerate() {
            let bx = eq_right - (3 - i) as f32 * (bar_w + bar_gap) - bar_w;
            let bh = if st.muted {
                bar_w
            } else {
                (bar_w + (max_bar_h - bar_w) * (st.smoothed_level * w_mul).clamp(0.0, 1.0))
                    .max(bar_w)
            };
            let by = badge_cy - bh * 0.5;
            let bar_col = if st.muted {
                D2D1_COLOR_F {
                    a: 0.28 * alpha_mul,
                    ..accent
                }
            } else if st.smoothed_level > 0.03 {
                D2D1_COLOR_F {
                    a: (0.45 + 0.55 * st.smoothed_level) * alpha_mul,
                    ..accent
                }
            } else if st.dark {
                rgba(255, 255, 255, 0.22 * alpha_mul)
            } else {
                rgba(0, 0, 0, 0.16 * alpha_mul)
            };
            if let Ok(br) = rt.CreateSolidColorBrush(&bar_col, None) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bx,
                        top: by,
                        right: bx + bar_w,
                        bottom: by + bh,
                    },
                    radiusX: bar_w * 0.5,
                    radiusY: bar_w * 0.5,
                };
                rt.FillRoundedRectangle(&rr, &br);
            }
        }
    }
}

/// Mathematically centered, zero-clipping fixed version of the v2 Triangle style!
fn paint_triangle(rt: &ID2D1RenderTarget, st: &OverlayInner, lw: f32, lh: f32) {
    let side = st.size.triangle_px();
    let cx = lw * 0.5;
    let margin = (lh - side) * 0.5;

    // Properly bounded equilateral-proportion triangle strictly inside [margin .. lh - margin]
    let top_y = margin + 3.0;
    let bot_y = lh - margin - 4.0;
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
            let geo = st.d2d.d2d.CreatePathGeometry().ok()?;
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

    let alpha_mul = if st.locked { 0.65 } else { 1.0 };
    let accent = if st.muted {
        rgba(255, 118, 112, 1.0)
    } else if st.ptt_active {
        rgba(255, 180, 64, 1.0)
    } else if st.dark {
        rgba(245, 245, 250, 1.0)
    } else {
        rgba(28, 28, 32, 1.0)
    };

    unsafe {
        // Soft drop shadow
        if !st.locked {
            for (dy, a) in [(4.5f32, 0.08f32), (2.2, 0.13)] {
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

        // Main triangle fill
        let bg = if st.dark {
            if st.muted {
                rgba(42, 22, 24, 0.88 * alpha_mul)
            } else {
                rgba(20, 20, 26, 0.86 * alpha_mul)
            }
        } else if st.muted {
            rgba(255, 244, 244, 0.92 * alpha_mul)
        } else {
            rgba(250, 250, 254, 0.90 * alpha_mul)
        };
        if let Ok(bg_br) = rt.CreateSolidColorBrush(&bg, None) {
            rt.FillGeometry(&tri_geo, &bg_br, None);
        }

        // Top subtle specular facet
        if !st.locked {
            if let Ok(hl_geo) = st.d2d.d2d.CreatePathGeometry() {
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
                    let hl_col = if st.dark {
                        rgba(255, 255, 255, 0.09)
                    } else {
                        rgba(255, 255, 255, 0.55)
                    };
                    if let Ok(hl_br) = rt.CreateSolidColorBrush(&hl_col, None) {
                        rt.FillGeometry(&hl_geo, &hl_br, None);
                    }
                }
            }
        }

        // Clean border
        let border_col = if st.muted {
            rgba(255, 95, 86, 0.48 * alpha_mul)
        } else if st.dark {
            rgba(255, 255, 255, 0.22 * alpha_mul)
        } else {
            rgba(0, 0, 0, 0.14 * alpha_mul)
        };
        if let Ok(bd_br) = rt.CreateSolidColorBrush(&border_col, None) {
            rt.DrawGeometry(&tri_geo, &bd_br, 1.2, &st.d2d.round_stroke);
        }

        // Live volume perimeter progress stroke (properly divided by stroke width!)
        if !st.muted && st.smoothed_level > 0.02 {
            let leg = (half_w * half_w + tri_h * tri_h).sqrt();
            let perim = 2.0 * leg + 2.0 * half_w;
            let stroke_w = 2.4f32;
            let perim_units = perim / stroke_w;
            let on_u = (perim_units * st.smoothed_level).max(0.5);
            let off_u = (perim_units - on_u).max(0.1);
            let dash_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                dashStyle: D2D1_DASH_STYLE_CUSTOM,
                ..Default::default()
            };
            let ring_col = if st.ptt_active {
                rgba(255, 168, 38, 0.92)
            } else {
                rgba(48, 209, 88, 0.92)
            };
            if let (Ok(dash_style), Ok(ring_br)) = (
                st.d2d.d2d.CreateStrokeStyle(&dash_props, Some(&[on_u, off_u])),
                rt.CreateSolidColorBrush(&ring_col, None),
            ) {
                rt.DrawGeometry(&tri_geo, &ring_br, stroke_w, &dash_style);
            }
        }

        // Locked state: minimal glowing dot cleanly at triangle centroid
        if st.locked {
            let dot_col = if st.muted {
                rgba(255, 95, 86, 0.85)
            } else {
                rgba(48, 209, 88, 0.85)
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

        // Centered vector mic + status label strictly INSIDE the triangle
        draw_mic_glyph(
            rt,
            &st.d2d.d2d,
            &st.d2d.round_stroke,
            cx,
            centroid_y - tri_h * 0.08,
            side * 0.28,
            accent,
            st.muted,
        );

        let label = if st.muted {
            "MUTE"
        } else if st.ptt_active {
            "TALK"
        } else {
            "ON"
        };
        if let (Ok(fmt), Ok(t_br)) = (
            st.d2d.text_format(
                (side * 0.145).max(8.0),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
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
    let ptr = GetWindowLongPtrW(
        hwnd,
        windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
    ) as *const RefCell<OverlayInner>;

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
