use crate::config::{IndicatorSize, IndicatorStyle};
use crate::d2d::{draw_mic_glyph_ex, D2DContext};
use crate::i18n::Language;
use crate::theme::rgba;
use std::cell::RefCell;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DCRenderTarget, ID2D1PathGeometry, ID2D1RenderTarget, D2D1_ARC_SEGMENT,
    D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_QUADRATIC_BEZIER_SEGMENT,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_SWEEP_DIRECTION_CLOCKWISE,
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
    wave_phase: f32,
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
                112,
                54,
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
                wave_phase: 0.0,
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

    /// Update live voice level & organic Dynamic Island wave phase.
    /// Uses an Apple perceptual power-law curve so normal speech reads smoothly and expressively.
    pub fn update_level(&self, raw_peak: f32) -> bool {
        let changed = {
            let mut st = self.inner.borrow_mut();
            if !st.visible || st.muted {
                return false;
            }
            let target = perceptual_level(raw_peak);
            let prev = st.smoothed_level;
            let next = if target > prev {
                prev + (target - prev) * 0.62
            } else {
                prev * 0.78
            };
            let snapped = if next < 0.012 { 0.0 } else { next };
            st.smoothed_level = snapped;
            if snapped > 0.012 {
                st.wave_phase = (st.wave_phase + 0.36) % TAU;
                true
            } else {
                (snapped - prev).abs() > 0.005
            }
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
            // Sleek Apple Dynamic Island stadium pill (86 x 30 at Medium) + 12px shadow halo
            let s = size.scale();
            (86.0 * s + 24.0, 30.0 * s + 24.0)
        }
        IndicatorStyle::Orb => {
            let d = size.orb_px();
            (d + 24.0, d + 24.0)
        }
        IndicatorStyle::Triangle => {
            let side = size.triangle_px();
            (side + 24.0, side + 24.0)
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
                st.muted,
                st.ptt_active,
                st.locked,
                st.smoothed_level,
                st.wave_phase,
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

/// Shared Apple Liquid Glass indicator renderer used by BOTH the live floating overlay
/// AND the live inline Settings preview.
#[allow(clippy::too_many_arguments)]
pub fn paint_indicator(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    ox: f32,
    oy: f32,
    style: IndicatorStyle,
    size: IndicatorSize,
    dark: bool,
    muted: bool,
    ptt_active: bool,
    locked: bool,
    level: f32,
    wave_phase: f32,
) {
    let (lw, lh) = logical_dimensions(style, size);
    match style {
        IndicatorStyle::Capsule => paint_dynamic_island(
            rt,
            d2d,
            ox,
            oy,
            lw,
            lh,
            size.scale(),
            dark,
            muted,
            ptt_active,
            locked,
            level,
            wave_phase,
        ),
        IndicatorStyle::Orb => paint_liquid_orb(
            rt,
            d2d,
            ox,
            oy,
            lw,
            lh,
            size.orb_px(),
            dark,
            muted,
            ptt_active,
            locked,
            level,
        ),
        IndicatorStyle::Triangle => paint_soft_triangle(
            rt,
            d2d,
            ox,
            oy,
            lw,
            lh,
            size.triangle_px(),
            dark,
            muted,
            ptt_active,
            locked,
            level,
        ),
    }
}

/// Perceptual dB-like mapping for human speech:
/// gates quiet floor (<= 0.002) and maps normal speech (0.02..0.18) smoothly across 0.28..1.0.
#[inline]
pub fn perceptual_level(raw_peak: f32) -> f32 {
    if raw_peak <= 0.002 {
        return 0.0;
    }
    (raw_peak * 5.2).clamp(0.0, 1.0).powf(0.55)
}

#[inline]
fn apple_status_accent(dark: bool, muted: bool, ptt_active: bool) -> D2D1_COLOR_F {
    if muted {
        if dark {
            rgba(255, 69, 58, 1.0) // iOS systemRed (dark)
        } else {
            rgba(255, 59, 48, 1.0) // iOS systemRed (light)
        }
    } else if ptt_active {
        if dark {
            rgba(255, 159, 10, 1.0) // iOS systemOrange (mic active)
        } else {
            rgba(255, 149, 0, 1.0)
        }
    } else if dark {
        rgba(48, 209, 88, 1.0) // iOS systemGreen (dark)
    } else {
        rgba(52, 199, 89, 1.0) // iOS systemGreen (light)
    }
}

#[inline]
fn glass_surface_color(dark: bool, alpha_mul: f32) -> D2D1_COLOR_F {
    if dark {
        // Pure Apple Dynamic Island obsidian — neutral, jewel-like, never muddy
        rgba(11, 11, 15, 0.94 * alpha_mul)
    } else {
        // Apple frosted porcelain ceramic
        rgba(252, 252, 255, 0.95 * alpha_mul)
    }
}

// ===========================================================================
// Style 1: Apple Dynamic Island Pill (pure iconography + live Siri waveform)
// ===========================================================================
#[allow(clippy::too_many_arguments)]
fn paint_dynamic_island(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    ox: f32,
    oy: f32,
    lw: f32,
    lh: f32,
    s: f32,
    dark: bool,
    muted: bool,
    ptt_active: bool,
    locked: bool,
    level: f32,
    wave_phase: f32,
) {
    let pad = 12.0;
    let rect = D2D_RECT_F {
        left: ox + pad,
        top: oy + pad,
        right: ox + lw - pad,
        bottom: oy + lh - pad,
    };
    let h = rect.bottom - rect.top;
    let radius = h * 0.5;
    let alpha_mul = if locked { 0.76 } else { 1.0 };
    let accent = apple_status_accent(dark, muted, ptt_active);
    let surface = glass_surface_color(dark, alpha_mul);

    unsafe {
        // Soft multi-layer Apple elevation shadow
        if !locked {
            for (dy, spread, a) in [(6.0f32, 4.0f32, 0.08f32), (2.8, 1.6, 0.14), (1.0, 0.4, 0.12)]
            {
                if let Ok(sh_br) = rt.CreateSolidColorBrush(&rgba(0, 0, 0, a), None) {
                    let sh = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: rect.left - spread * 0.5,
                            top: rect.top + dy - spread * 0.25,
                            right: rect.right + spread * 0.5,
                            bottom: rect.bottom + dy + spread * 0.55,
                        },
                        radiusX: radius + spread * 0.5,
                        radiusY: radius + spread * 0.5,
                    };
                    rt.FillRoundedRectangle(&sh, &sh_br);
                }
            }
        }

        // Main Liquid Glass stadium body
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };
        if let Ok(bg_br) = rt.CreateSolidColorBrush(&surface, None) {
            rt.FillRoundedRectangle(&rr, &bg_br);
        }

        // Subtle curved overhead lens sheen on top 46%
        let sheen_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: if dark {
                    rgba(255, 255, 255, 0.12 * alpha_mul)
                } else {
                    rgba(255, 255, 255, 0.85 * alpha_mul)
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(255, 255, 255, 0.0),
            },
        ];
        if let Ok(sc) =
            rt.CreateGradientStopCollection(&sheen_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: rect.left,
                    y: rect.top,
                },
                endPoint: D2D_POINT_2F {
                    x: rect.left,
                    y: rect.top + h * 0.48,
                },
            };
            if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                rt.FillRoundedRectangle(&rr, &br);
            }
        }

        // Crisp 0.9px Fresnel glass rim (overhead light catching top edge + delicate bottom reflection)
        let rim_stops = if dark {
            [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(255, 255, 255, 0.30 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.45,
                    color: rgba(255, 255, 255, 0.08 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(255, 255, 255, 0.15 * alpha_mul),
                },
            ]
        } else {
            [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(255, 255, 255, 0.90 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.40,
                    color: rgba(0, 0, 0, 0.07 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(0, 0, 0, 0.14 * alpha_mul),
                },
            ]
        };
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
                    0.95,
                    None,
                );
            }
        }

        // Left zone: soft ambient radial aura behind SF mic glyph (zero clunky sticker circle!)
        let mic_cx = rect.left + h * 0.58;
        let mic_cy = rect.top + h * 0.5;
        let aura_r = h * (0.44 + 0.12 * level);
        let aura_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    a: (if muted { 0.24 } else { 0.20 + 0.18 * level }) * alpha_mul,
                    ..accent
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F { a: 0.0, ..accent },
            },
        ];
        if let Ok(sc) =
            rt.CreateGradientStopCollection(&aura_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let rp = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: D2D_POINT_2F {
                    x: mic_cx,
                    y: mic_cy,
                },
                gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                radiusX: aura_r,
                radiusY: aura_r,
            };
            if let Ok(br) = rt.CreateRadialGradientBrush(&rp, None, &sc) {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: mic_cx,
                            y: mic_cy,
                        },
                        radiusX: aura_r,
                        radiusY: aura_r,
                    },
                    &br,
                );
            }
        }

        // Authentic SF Symbols `mic.fill` / `mic.slash.fill` with surface-matched knockout gap
        draw_mic_glyph_ex(
            rt,
            &d2d.d2d,
            &d2d.round_stroke,
            mic_cx,
            mic_cy,
            h * 0.52,
            D2D1_COLOR_F {
                a: alpha_mul,
                ..accent
            },
            muted,
            Some(surface),
        );

        // Right zone: 6-bar organic Apple Dynamic Island live waveform
        let bar_count = 6usize;
        let bar_w = 2.2 * s;
        let bar_gap = 2.6 * s;
        let total_w = bar_count as f32 * bar_w + (bar_count - 1) as f32 * bar_gap;
        let start_x = rect.right - 13.0 * s - total_w;
        let max_h = h * 0.52;
        let min_h = bar_w;
        let weights = [0.36f32, 0.74, 1.0, 0.88, 0.58, 0.30];
        let offsets = [0.0f32, 1.1, 2.2, 3.4, 4.5, 5.6];

        for i in 0..bar_count {
            let bx = start_x + i as f32 * (bar_w + bar_gap);
            let bh = if muted {
                min_h
            } else if level > 0.015 {
                let ripple = 0.66 + 0.34 * (wave_phase + offsets[i]).sin();
                (min_h + (max_h - min_h) * (level * weights[i] * ripple).clamp(0.0, 1.0)).max(min_h)
            } else {
                // Poised subtle Apple baseline when active & silent
                min_h + (1.4 * s * weights[i])
            };
            let by = mic_cy - bh * 0.5;
            let bar_col = if muted {
                D2D1_COLOR_F {
                    a: 0.30 * alpha_mul,
                    ..accent
                }
            } else if level > 0.02 {
                D2D1_COLOR_F {
                    a: (0.52 + 0.48 * (level * weights[i]).min(1.0)) * alpha_mul,
                    ..accent
                }
            } else {
                D2D1_COLOR_F {
                    a: 0.42 * alpha_mul,
                    ..accent
                }
            };
            if let Ok(br) = rt.CreateSolidColorBrush(&bar_col, None) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bx,
                            top: by,
                            right: bx + bar_w,
                            bottom: by + bh,
                        },
                        radiusX: bar_w * 0.5,
                        radiusY: bar_w * 0.5,
                    },
                    &br,
                );
            }
        }
    }
}

// ===========================================================================
// Style 2: Apple Liquid Glass Orb (Control Center + Watch Activity Ring)
// ===========================================================================
#[allow(clippy::too_many_arguments)]
fn paint_liquid_orb(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    ox: f32,
    oy: f32,
    lw: f32,
    lh: f32,
    diam: f32,
    dark: bool,
    muted: bool,
    ptt_active: bool,
    locked: bool,
    level: f32,
) {
    let cx = ox + lw * 0.5;
    let cy = oy + lh * 0.5;
    let r = diam * 0.5;
    let alpha_mul = if locked { 0.76 } else { 1.0 };
    let accent = apple_status_accent(dark, muted, ptt_active);
    let surface = glass_surface_color(dark, alpha_mul);

    unsafe {
        // Multi-layer soft circular elevation shadow
        if !locked {
            for (dy, spread, a) in [(5.5f32, 3.4f32, 0.08f32), (2.5, 1.4, 0.14), (0.9, 0.3, 0.12)]
            {
                if let Ok(sh_br) = rt.CreateSolidColorBrush(&rgba(0, 0, 0, a), None) {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx, y: cy + dy },
                            radiusX: r + spread * 0.5,
                            radiusY: r + spread * 0.5,
                        },
                        &sh_br,
                    );
                }
            }
        }

        // Liquid Glass circular body
        if let Ok(bg_br) = rt.CreateSolidColorBrush(&surface, None) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: r,
                    radiusY: r,
                },
                &bg_br,
            );
        }

        // Overhead curved glass meniscus sheen
        let sheen_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: if dark {
                    rgba(255, 255, 255, 0.15 * alpha_mul)
                } else {
                    rgba(255, 255, 255, 0.88 * alpha_mul)
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(255, 255, 255, 0.0),
            },
        ];
        if let Ok(sc) =
            rt.CreateGradientStopCollection(&sheen_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: cx, y: cy - r },
                endPoint: D2D_POINT_2F { x: cx, y: cy + r * 0.1 },
            };
            if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: r,
                        radiusY: r,
                    },
                    &br,
                );
            }
        }

        // Crisp 0.9px Fresnel glass rim
        let rim_stops = if dark {
            [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(255, 255, 255, 0.34 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.5,
                    color: rgba(255, 255, 255, 0.08 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(255, 255, 255, 0.16 * alpha_mul),
                },
            ]
        } else {
            [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(255, 255, 255, 0.92 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.45,
                    color: rgba(0, 0, 0, 0.07 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(0, 0, 0, 0.15 * alpha_mul),
                },
            ]
        };
        if let Ok(sc) =
            rt.CreateGradientStopCollection(&rim_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: cx, y: cy - r },
                endPoint: D2D_POINT_2F { x: cx, y: cy + r },
            };
            if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                rt.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: r - 0.5,
                        radiusY: r - 0.5,
                    },
                    &br,
                    0.95,
                    None,
                );
            }
        }

        // Apple Watch concentric Activity Ring track
        let ring_r = r - 4.0;
        let ring_w = (diam * 0.072).clamp(2.2, 3.2);
        let track_col = if muted {
            D2D1_COLOR_F {
                a: 0.34 * alpha_mul,
                ..accent
            }
        } else if dark {
            rgba(255, 255, 255, 0.11 * alpha_mul)
        } else {
            rgba(0, 0, 0, 0.08 * alpha_mul)
        };
        if let Ok(tr_br) = rt.CreateSolidColorBrush(&track_col, None) {
            rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: ring_r,
                    radiusY: ring_r,
                },
                &tr_br,
                ring_w,
                None,
            );
        }

        // Live clockwise sweeping voice arc (starts at 12 o'clock) with luminous halo
        if !muted {
            let sweep = (0.08 + 0.92 * level).clamp(0.08, 0.995) * TAU;
            let start_ang = -FRAC_PI_2;
            let end_ang = start_ang + sweep;
            let p0 = D2D_POINT_2F {
                x: cx + ring_r * start_ang.cos(),
                y: cy + ring_r * start_ang.sin(),
            };
            let p1 = D2D_POINT_2F {
                x: cx + ring_r * end_ang.cos(),
                y: cy + ring_r * end_ang.sin(),
            };
            if let Ok(geo) = d2d.d2d.CreatePathGeometry() {
                if let Ok(sink) = geo.Open() {
                    sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: p1,
                        size: D2D_SIZE_F {
                            width: ring_r,
                            height: ring_r,
                        },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                        arcSize: if sweep > std::f32::consts::PI {
                            D2D1_ARC_SIZE_LARGE
                        } else {
                            D2D1_ARC_SIZE_SMALL
                        },
                    });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    let _ = sink.Close();

                    // Soft luminous outer halo behind the sweeping voice ring
                    if level > 0.03 {
                        if let Ok(halo_br) = rt.CreateSolidColorBrush(
                            &D2D1_COLOR_F {
                                a: (0.20 + 0.22 * level) * alpha_mul,
                                ..accent
                            },
                            None,
                        ) {
                            rt.DrawGeometry(&geo, &halo_br, ring_w + 2.4, &d2d.round_stroke);
                        }
                    }

                    if let Ok(arc_br) = rt.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            a: (if level > 0.02 { 0.98 } else { 0.72 }) * alpha_mul,
                            ..accent
                        },
                        None,
                    ) {
                        rt.DrawGeometry(&geo, &arc_br, ring_w, &d2d.round_stroke);
                    }
                }
            }
        }

        // Locked: serene glowing Apple privacy jewel dot (breathes subtly with live voice!)
        // Unlocked: crisp SF mic glyph
        if locked {
            if !muted && level > 0.03 {
                let halo_r = diam * (0.22 + 0.14 * level);
                let halo_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: D2D1_COLOR_F {
                            a: (0.32 * level) * alpha_mul,
                            ..accent
                        },
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: D2D1_COLOR_F { a: 0.0, ..accent },
                    },
                ];
                if let Ok(sc) = rt.CreateGradientStopCollection(
                    &halo_stops,
                    D2D1_GAMMA_2_2,
                    D2D1_EXTEND_MODE_CLAMP,
                ) {
                    let rp = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center: D2D_POINT_2F { x: cx, y: cy },
                        gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                        radiusX: halo_r,
                        radiusY: halo_r,
                    };
                    if let Ok(h_br) = rt.CreateRadialGradientBrush(&rp, None, &sc) {
                        rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: cx, y: cy },
                                radiusX: halo_r,
                                radiusY: halo_r,
                            },
                            &h_br,
                        );
                    }
                }
            }
            let dot_r = diam * 0.14 * (1.0 + if muted { 0.0 } else { 0.34 * level });
            if let Ok(d_br) = rt.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    a: 0.95 * alpha_mul,
                    ..accent
                },
                None,
            ) {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: dot_r,
                        radiusY: dot_r,
                    },
                    &d_br,
                );
            }
        } else {
            draw_mic_glyph_ex(
                rt,
                &d2d.d2d,
                &d2d.round_stroke,
                cx,
                cy,
                diam * 0.42,
                D2D1_COLOR_F {
                    a: alpha_mul,
                    ..accent
                },
                muted,
                Some(surface),
            );
        }
    }
}

// ===========================================================================
// Style 3: Apple Soft-Corner Liquid Glass Triangle (continuous Bezier corners,
// zero needle spikes, zero cramped text!)
// ===========================================================================
fn build_rounded_triangle(
    d2d: &D2DContext,
    cx: f32,
    top_y: f32,
    bot_y: f32,
    half_w: f32,
    corner_r: f32,
    dy: f32,
) -> Option<ID2D1PathGeometry> {
    let v = [
        D2D_POINT_2F {
            x: cx,
            y: top_y + dy,
        },
        D2D_POINT_2F {
            x: cx + half_w,
            y: bot_y + dy,
        },
        D2D_POINT_2F {
            x: cx - half_w,
            y: bot_y + dy,
        },
    ];

    let lerp_dist = |a: D2D_POINT_2F, b: D2D_POINT_2F, dist: f32| -> D2D_POINT_2F {
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let len = (dx * dx + dy * dy).sqrt().max(0.001);
        let t = (dist / len).min(0.45);
        D2D_POINT_2F {
            x: a.x + dx * t,
            y: a.y + dy * t,
        }
    };

    unsafe {
        let geo = d2d.d2d.CreatePathGeometry().ok()?;
        let sink = geo.Open().ok()?;

        // Start right after top vertex rounding
        let start = lerp_dist(v[0], v[1], corner_r);
        sink.BeginFigure(start, D2D1_FIGURE_BEGIN_FILLED);

        for i in 0..3 {
            let cur = v[(i + 1) % 3];
            let prev = v[i];
            let next = v[(i + 2) % 3];
            let p_in = lerp_dist(cur, prev, corner_r);
            let p_out = lerp_dist(cur, next, corner_r);
            sink.AddLine(p_in);
            sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                point1: cur,
                point2: p_out,
            });
        }

        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        let _ = sink.Close();
        Some(geo)
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_soft_triangle(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    ox: f32,
    oy: f32,
    lw: f32,
    lh: f32,
    side: f32,
    dark: bool,
    muted: bool,
    ptt_active: bool,
    locked: bool,
    level: f32,
) {
    let cx = ox + lw * 0.5;
    let margin = (lh - side) * 0.5;
    let top_y = oy + margin + 1.0;
    let bot_y = oy + lh - margin - 2.0;
    let tri_h = bot_y - top_y;
    let half_w = tri_h * 0.575;
    let corner_r = side * 0.20;
    // Optical center slightly below geometric centroid for visual weight balance
    let icon_cy = top_y + tri_h * 0.62;

    let alpha_mul = if locked { 0.76 } else { 1.0 };
    let accent = apple_status_accent(dark, muted, ptt_active);
    let surface = glass_surface_color(dark, alpha_mul);

    unsafe {
        // Soft multi-layer ambient shadow
        if !locked {
            for (dy, a) in [(5.0f32, 0.08f32), (2.4, 0.14), (0.9, 0.10)] {
                if let (Some(sh_geo), Ok(sh_br)) = (
                    build_rounded_triangle(d2d, cx, top_y, bot_y, half_w, corner_r, dy),
                    rt.CreateSolidColorBrush(&rgba(0, 0, 0, a), None),
                ) {
                    rt.FillGeometry(&sh_geo, &sh_br, None);
                }
            }
        }

        let Some(tri_geo) = build_rounded_triangle(d2d, cx, top_y, bot_y, half_w, corner_r, 0.0)
        else {
            return;
        };

        // Liquid Glass body
        if let Ok(bg_br) = rt.CreateSolidColorBrush(&surface, None) {
            rt.FillGeometry(&tri_geo, &bg_br, None);
        }

        // Smooth overhead glass sheen
        let sheen_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: if dark {
                    rgba(255, 255, 255, 0.14 * alpha_mul)
                } else {
                    rgba(255, 255, 255, 0.86 * alpha_mul)
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(255, 255, 255, 0.0),
            },
        ];
        if let Ok(sc) =
            rt.CreateGradientStopCollection(&sheen_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: cx, y: top_y },
                endPoint: D2D_POINT_2F {
                    x: cx,
                    y: top_y + tri_h * 0.56,
                },
            };
            if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                rt.FillGeometry(&tri_geo, &br, None);
            }
        }

        // Soft radial accent aura inside the glass around the centered mic icon
        let aura_r = side * (0.28 + 0.12 * level);
        let aura_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    a: (if muted { 0.22 } else { 0.18 + 0.22 * level }) * alpha_mul,
                    ..accent
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F { a: 0.0, ..accent },
            },
        ];
        if let Ok(sc) =
            rt.CreateGradientStopCollection(&aura_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let rp = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: D2D_POINT_2F { x: cx, y: icon_cy },
                gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                radiusX: aura_r,
                radiusY: aura_r,
            };
            if let Ok(br) = rt.CreateRadialGradientBrush(&rp, None, &sc) {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: icon_cy },
                        radiusX: aura_r,
                        radiusY: aura_r,
                    },
                    &br,
                );
            }
        }

        // Crisp Fresnel optical rim (plus luminous accent rim when speaking or muted!)
        let rim_stops = if !muted && level > 0.04 {
            [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        a: (0.45 + 0.50 * level) * alpha_mul,
                        ..accent
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        a: (0.25 + 0.45 * level) * alpha_mul,
                        ..accent
                    },
                },
            ]
        } else if dark {
            [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(255, 255, 255, 0.30 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(255, 255, 255, 0.12 * alpha_mul),
                },
            ]
        } else {
            [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(255, 255, 255, 0.90 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(0, 0, 0, 0.14 * alpha_mul),
                },
            ]
        };
        if let Ok(sc) =
            rt.CreateGradientStopCollection(&rim_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: cx, y: top_y },
                endPoint: D2D_POINT_2F { x: cx, y: bot_y },
            };
            if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                let stroke_w = if !muted && level > 0.04 { 1.6 } else { 1.0 };
                rt.DrawGeometry(&tri_geo, &br, stroke_w, &d2d.round_stroke);
            }
        }

        // Centered SF Symbols mic glyph (zero crammed text!) or serene dot when locked
        if locked {
            let dr = side * 0.095;
            if let Ok(d_br) = rt.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    a: 0.92 * alpha_mul,
                    ..accent
                },
                None,
            ) {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: icon_cy },
                        radiusX: dr,
                        radiusY: dr,
                    },
                    &d_br,
                );
            }
        } else {
            draw_mic_glyph_ex(
                rt,
                &d2d.d2d,
                &d2d.round_stroke,
                cx,
                icon_cy,
                side * 0.36,
                D2D1_COLOR_F {
                    a: alpha_mul,
                    ..accent
                },
                muted,
                Some(surface),
            );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perceptual_curve_gates_noise_and_boosts_speech() {
        assert_eq!(perceptual_level(0.0), 0.0);
        assert_eq!(perceptual_level(0.0015), 0.0);
        let soft = perceptual_level(0.02);
        let normal = perceptual_level(0.08);
        let loud = perceptual_level(0.25);
        assert!(soft > 0.20 && soft < 0.40, "soft={soft}");
        assert!(normal > 0.55 && normal < 0.78, "normal={normal}");
        assert_eq!(loud, 1.0);
    }
}
