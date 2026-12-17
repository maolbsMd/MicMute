use crate::config::{IndicatorSize, IndicatorStyle};
use crate::d2d::{create_squircle_geometry, draw_mic_glyph_cutout, push_centered_scale, D2DContext, Spring};
use crate::i18n::Language;
use crate::theme::{lerp_color, prefers_reduced_motion, rgba};
use std::cell::RefCell;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;
use std::time::Instant;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D_POINT_2F,
    D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DCRenderTarget, ID2D1RenderTarget, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE,
    D2D1_ARC_SIZE_SMALL, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT, D2D1_SWEEP_DIRECTION_CLOCKWISE,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetMonitorInfoW,
    MonitorFromPoint, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW,
    GetWindowRect, KillTimer, LoadCursorW, PostMessageW, RegisterClassExW, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, UpdateLayeredWindow, CS_DBLCLKS, GWL_EXSTYLE,
    GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_APP, WM_CAPTURECHANGED, WM_DPICHANGED,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

pub const WM_APP_OVERLAY_TOGGLE: u32 = WM_APP + 30;
pub const WM_APP_OVERLAY_MENU: u32 = WM_APP + 31;
pub const WM_APP_OVERLAY_MOVED: u32 = WM_APP + 32;

const OVERLAY_CLASS: PCWSTR = w!("MicMuteV3OverlayClass");
const TIMER_OVERLAY_ANIM: usize = 301;
const OVERLAY_ANIM_MS: u32 = 16; // 60fps on-demand spring & waveform driver (0% idle CPU)

struct CachedDib {
    mem_dc: HDC,
    hbm: HBITMAP,
    old_obj: HGDIOBJ,
    px_w: i32,
    px_h: i32,
}

impl CachedDib {
    fn ensure(slot: &mut Option<Self>, px_w: i32, px_h: i32) -> Option<HDC> {
        if let Some(existing) = slot.as_ref() {
            if existing.px_w == px_w && existing.px_h == px_h {
                return Some(existing.mem_dc);
            }
        }
        // Size changed or uninitialized: release old buffer cleanly first
        *slot = None;
        unsafe {
            let mem_dc = CreateCompatibleDC(None);
            if mem_dc.is_invalid() {
                return None;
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
                return None;
            };
            let old_obj = SelectObject(mem_dc, hbm);
            *slot = Some(Self {
                mem_dc,
                hbm,
                old_obj,
                px_w,
                px_h,
            });
            Some(mem_dc)
        }
    }
}

impl Drop for CachedDib {
    fn drop(&mut self) {
        unsafe {
            if !self.mem_dc.is_invalid() {
                if !self.old_obj.is_invalid() {
                    SelectObject(self.mem_dc, self.old_obj);
                }
                if !self.hbm.is_invalid() {
                    let _ = DeleteObject(self.hbm);
                }
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

struct OverlayInner {
    host_hwnd: HWND,
    hwnd: HWND,
    d2d: Rc<D2DContext>,
    dc_rt: ID2D1DCRenderTarget,
    dib: Option<CachedDib>,
    style: IndicatorStyle,
    size: IndicatorSize,
    dark: bool,
    #[allow(dead_code)]
    lang: Language,
    muted: bool,
    ptt_active: bool,
    locked: bool,
    visible: bool,
    target_level: f32,
    smoothed_level: f32,
    wave_phase: f32,
    // Interruptible 60fps Apple springs
    morph_spring: Spring,
    pop_spring: Spring,
    press_spring: Spring,
    lift_spring: Spring,
    color_spring: Spring,
    from_accent: D2D1_COLOR_F,
    to_accent: D2D1_COLOR_F,
    anim_timer_on: bool,
    last_anim_tick: Instant,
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
                124,
                64,
                None,
                None,
                hinst,
                None,
            )?;

            let dpi = (GetDpiForWindow(hwnd).max(96)) as f32;
            let dc_rt = d2d.create_dc_render_target()?;
            let initial_accent = apple_status_accent(dark, false, false);

            let inner = Rc::new(RefCell::new(OverlayInner {
                host_hwnd,
                hwnd,
                d2d,
                dc_rt,
                dib: None,
                style,
                size,
                dark,
                lang,
                muted: false,
                ptt_active: false,
                locked,
                visible: false,
                target_level: 0.0,
                smoothed_level: 0.0,
                wave_phase: 0.0,
                morph_spring: Spring::new(1.0, 0.84, 0.34),
                pop_spring: Spring::new(1.0, 0.78, 0.26),
                press_spring: Spring::new(1.0, 0.90, 0.14),
                lift_spring: Spring::new(1.0, 0.88, 0.18),
                color_spring: Spring::new(1.0, 1.0, 0.22),
                from_accent: initial_accent,
                to_accent: initial_accent,
                anim_timer_on: false,
                last_anim_tick: Instant::now(),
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
            if !show {
                stop_anim_timer(&mut st);
            } else {
                sync_anim_timer(&mut st);
            }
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
        let should_render = {
            let mut st = self.inner.borrow_mut();
            let changed = st.muted != muted || st.ptt_active != ptt_active;
            let reduced = prefers_reduced_motion();
            let cur_color = current_accent(&st);
            st.muted = muted;
            st.ptt_active = ptt_active;
            if muted {
                st.target_level = 0.0;
                st.smoothed_level = 0.0;
            }

            let target_morph = if muted { 0.0 } else { 1.0 };
            let target_color = apple_status_accent(st.dark, muted, ptt_active);

            if !st.visible || reduced {
                st.morph_spring.snap(target_morph);
                st.pop_spring.snap(1.0);
                st.from_accent = target_color;
                st.to_accent = target_color;
                st.color_spring.snap(1.0);
            } else if changed {
                st.morph_spring.set_target(target_morph, false);
                // Pure WWDC interruptible velocity impulse (no 1-frame value snap!)
                st.pop_spring.impulse(-1.45, false);
                st.from_accent = cur_color;
                st.to_accent = target_color;
                st.color_spring.snap(0.0);
                st.color_spring.set_target(1.0, false);
                sync_anim_timer(&mut st);
            }
            st.visible
        };
        if should_render {
            self.render();
        }
    }

    /// Feed live voice peak; dt-driven 60fps wave & smoothing run in `TIMER_OVERLAY_ANIM`.
    pub fn update_level(&self, raw_peak: f32) -> bool {
        let mut st = self.inner.borrow_mut();
        if !st.visible || st.muted {
            st.target_level = 0.0;
            st.smoothed_level = 0.0;
            return false;
        }
        let target = perceptual_level(raw_peak);
        st.target_level = target;
        if target > 0.012 || st.smoothed_level > 0.012 {
            sync_anim_timer(&mut st);
            true
        } else {
            false
        }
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
            let style_changed = st.style != style;
            st.style = style;
            st.size = size;
            st.dark = dark;
            st.lang = lang;
            let target_col = apple_status_accent(dark, st.muted, st.ptt_active);
            st.from_accent = target_col;
            st.to_accent = target_col;
            st.color_spring.snap(1.0);
            if style_changed && st.visible && !prefers_reduced_motion() {
                st.pop_spring.impulse(-1.75, false);
                sync_anim_timer(&mut st);
            }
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
        let mut st = self.inner.borrow_mut();
        render_inner(&mut st);
    }
}

impl Drop for FloatingOverlay {
    fn drop(&mut self) {
        let hwnd = {
            let mut st = self.inner.borrow_mut();
            stop_anim_timer(&mut st);
            st.dib = None;
            st.hwnd
        };
        unsafe {
            let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if ptr != 0 {
                let _ = Rc::from_raw(ptr as *const RefCell<OverlayInner>);
            }
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn needs_anim(st: &OverlayInner) -> bool {
    let voice_active = !st.muted && (st.target_level > 0.012 || st.smoothed_level > 0.012);
    st.visible
        && (voice_active
            || !st.morph_spring.is_settled()
            || !st.pop_spring.is_settled()
            || !st.press_spring.is_settled()
            || !st.lift_spring.is_settled()
            || !st.color_spring.is_settled())
}

fn sync_anim_timer(st: &mut OverlayInner) {
    let want = needs_anim(st);
    unsafe {
        if want && !st.anim_timer_on {
            st.last_anim_tick = Instant::now();
            SetTimer(st.hwnd, TIMER_OVERLAY_ANIM, OVERLAY_ANIM_MS, None);
            st.anim_timer_on = true;
        } else if !want && st.anim_timer_on {
            let _ = KillTimer(st.hwnd, TIMER_OVERLAY_ANIM);
            st.anim_timer_on = false;
        }
    }
}

fn stop_anim_timer(st: &mut OverlayInner) {
    if st.anim_timer_on {
        unsafe {
            let _ = KillTimer(st.hwnd, TIMER_OVERLAY_ANIM);
        }
        st.anim_timer_on = false;
    }
}

#[inline]
fn current_accent(st: &OverlayInner) -> D2D1_COLOR_F {
    lerp_color(st.from_accent, st.to_accent, st.color_spring.value)
}

pub fn logical_dimensions(style: IndicatorStyle, size: IndicatorSize) -> (f32, f32) {
    const PAD: f32 = 16.0;
    match style {
        IndicatorStyle::Capsule => {
            // Balanced 90px expanded Dynamic Island — zero dead-space chasm!
            let s = size.scale();
            (92.0 * s + PAD * 2.0, 32.0 * s + PAD * 2.0)
        }
        IndicatorStyle::Orb => {
            let d = size.orb_px();
            (d + PAD * 2.0, d + PAD * 2.0)
        }
        IndicatorStyle::Tile => {
            let side = size.tile_px();
            (side + PAD * 2.0, side + PAD * 2.0)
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

fn render_inner(st: &mut OverlayInner) {
    let (lw, lh) = logical_dimensions(st.style, st.size);
    let dpi_scale = st.dpi / 96.0;
    let px_w = (lw * dpi_scale).ceil() as i32;
    let px_h = (lh * dpi_scale).ceil() as i32;
    if px_w <= 0 || px_h <= 0 {
        return;
    }

    let Some(mem_dc) = CachedDib::ensure(&mut st.dib, px_w, px_h) else {
        return;
    };

    unsafe {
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
            let combined_scale =
                (st.pop_spring.value * st.press_spring.value * st.lift_spring.value)
                    .clamp(0.84, 1.08);
            let canvas_rect = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: lw,
                bottom: lh,
            };
            let prev_xform = push_centered_scale(&rt, &canvas_rect, combined_scale);

            let accent = current_accent(st);
            let morph = st.morph_spring.value;

            match st.style {
                IndicatorStyle::Capsule => paint_dynamic_island(
                    &rt,
                    &st.d2d,
                    lw,
                    lh,
                    st.size.scale(),
                    st.dark,
                    st.locked,
                    accent,
                    morph,
                    st.smoothed_level,
                    st.wave_phase,
                ),
                IndicatorStyle::Orb => paint_vision_orb(
                    &rt,
                    &st.d2d,
                    lw,
                    lh,
                    st.size.orb_px(),
                    st.dark,
                    st.locked,
                    accent,
                    morph,
                    st.smoothed_level,
                ),
                IndicatorStyle::Tile => paint_glass_tile(
                    &rt,
                    &st.d2d,
                    lw,
                    lh,
                    st.size.tile_px(),
                    st.size.scale(),
                    st.dark,
                    st.locked,
                    accent,
                    morph,
                    st.smoothed_level,
                ),
            }

            rt.SetTransform(&prev_xform);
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
    }
}

/// Perceptual dB-like mapping for human speech:
/// gates quiet floor (<= 0.002) and maps normal speech (0.02..0.18) smoothly across 0.28..1.0.
#[inline]
pub fn perceptual_level(raw_peak: f32) -> f32 {
    if raw_peak <= 0.005 {
        return 0.0;
    }
    (raw_peak * 5.2).clamp(0.0, 1.0).powf(0.55)
}

#[inline]
fn apple_status_accent(dark: bool, muted: bool, ptt_active: bool) -> D2D1_COLOR_F {
    if muted {
        if dark {
            rgba(255, 69, 58, 1.0)
        } else {
            rgba(229, 44, 34, 1.0)
        }
    } else if ptt_active {
        if dark {
            rgba(255, 159, 10, 1.0)
        } else {
            rgba(235, 132, 0, 1.0)
        }
    } else if dark {
        rgba(48, 209, 88, 1.0)
    } else {
        rgba(28, 178, 72, 1.0)
    }
}

/// Shared 2026 Apple Liquid Glass chassis renderer for rounded rectangles / pills.
/// Dark: smoked obsidian optical glass (`0.88`). Light: crisp frosted crystal (`0.84`).
unsafe fn paint_machined_glass_rr(
    rt: &ID2D1RenderTarget,
    rect: D2D_RECT_F,
    radius: f32,
    dark: bool,
    locked: bool,
    draw_inner_bevel: bool,
) {
    let alpha_mul = if locked { 0.80 } else { 1.0 };
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;

    // 1. Multi-pass feathered neutral studio elevation shadow (never muddy color bleed)
    let sh_mul = if locked { 0.35 } else { 1.0 };
    let passes = if dark {
        [
            (8.0f32, 6.0f32, 0.065f32),
            (4.8, 3.4, 0.10),
            (2.4, 1.6, 0.14),
            (1.0, 0.4, 0.16),
        ]
    } else {
        [
            (7.5f32, 5.4f32, 0.036f32),
            (4.4, 3.0, 0.058),
            (2.1, 1.4, 0.078),
            (0.9, 0.3, 0.095),
        ]
    };
    for (dy, spread, a) in passes {
        let col = if dark {
            rgba(0, 0, 0, a * sh_mul)
        } else {
            rgba(15, 23, 42, a * sh_mul)
        };
        if let Ok(br) = rt.CreateSolidColorBrush(&col, None) {
            let sh = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.left - spread * 0.50,
                    top: rect.top + dy - spread * 0.25,
                    right: rect.right + spread * 0.50,
                    bottom: rect.bottom + dy + spread * 0.55,
                },
                radiusX: radius + spread * 0.50,
                radiusY: radius + spread * 0.50,
            };
            rt.FillRoundedRectangle(&sh, &br);
        }
    }

    // 2. Translucent Optical Glass Body
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };
    let body_stops = if dark {
        [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(28, 31, 40, 0.90 * alpha_mul),
            },
            D2D1_GRADIENT_STOP {
                position: 0.56,
                color: rgba(12, 13, 18, 0.88 * alpha_mul),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(7, 8, 12, 0.91 * alpha_mul),
            },
        ]
    } else {
        [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(255, 255, 255, 0.88 * alpha_mul),
            },
            D2D1_GRADIENT_STOP {
                position: 0.58,
                color: rgba(244, 247, 253, 0.84 * alpha_mul),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(232, 237, 248, 0.85 * alpha_mul),
            },
        ]
    };
    if let Ok(sc) =
        rt.CreateGradientStopCollection(&body_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
    {
        let rp = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
            center: D2D_POINT_2F {
                x: rect.left + w * 0.30,
                y: rect.top + h * 0.16,
            },
            gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
            radiusX: w * 0.92,
            radiusY: h * 1.15,
        };
        if let Ok(br) = rt.CreateRadialGradientBrush(&rp, None, &sc) {
            rt.FillRoundedRectangle(&rr, &br);
        }
    }

    // 3. Whisper-subtle inner top highlight (ONLY dark Capsule; skipped on Light & Orb!)
    if dark && draw_inner_bevel {
        let inner_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(255, 255, 255, 0.10 * alpha_mul),
            },
            D2D1_GRADIENT_STOP {
                position: 0.35,
                color: rgba(255, 255, 255, 0.0),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(0, 0, 0, 0.24 * alpha_mul),
            },
        ];
        if let Ok(sc) =
            rt.CreateGradientStopCollection(&inner_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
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
                            left: rect.left + 1.3,
                            top: rect.top + 1.3,
                            right: rect.right - 1.3,
                            bottom: rect.bottom - 1.3,
                        },
                        radiusX: (radius - 1.3).max(1.0),
                        radiusY: (radius - 1.3).max(1.0),
                    },
                    &br,
                    0.65,
                    None,
                );
            }
        }
    }

    // 4. Single razor-sharp 0.85px directional 150° Fresnel prism rim
    paint_fresnel_rim_rr(rt, rect, radius, dark, alpha_mul);
}

unsafe fn paint_fresnel_rim_rr(
    rt: &ID2D1RenderTarget,
    rect: D2D_RECT_F,
    radius: f32,
    dark: bool,
    alpha_mul: f32,
) {
    let w = rect.right - rect.left;
    let rim_stops = if dark {
        [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(255, 255, 255, 0.44 * alpha_mul),
            },
            D2D1_GRADIENT_STOP {
                position: 0.38,
                color: rgba(255, 255, 255, 0.06 * alpha_mul),
            },
            D2D1_GRADIENT_STOP {
                position: 0.72,
                color: rgba(255, 255, 255, 0.03 * alpha_mul),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(164, 204, 255, 0.22 * alpha_mul),
            },
        ]
    } else {
        [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(255, 255, 255, 0.96 * alpha_mul),
            },
            D2D1_GRADIENT_STOP {
                position: 0.40,
                color: rgba(15, 23, 42, 0.06 * alpha_mul),
            },
            D2D1_GRADIENT_STOP {
                position: 0.76,
                color: rgba(15, 23, 42, 0.08 * alpha_mul),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(15, 23, 42, 0.13 * alpha_mul),
            },
        ]
    };
    if let Ok(sc) =
        rt.CreateGradientStopCollection(&rim_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
    {
        let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: D2D_POINT_2F {
                x: rect.left + w * 0.14,
                y: rect.top,
            },
            endPoint: D2D_POINT_2F {
                x: rect.right - w * 0.14,
                y: rect.bottom,
            },
        };
        if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: rect.left + 0.45,
                        top: rect.top + 0.45,
                        right: rect.right - 0.45,
                        bottom: rect.bottom - 0.45,
                    },
                    radiusX: (radius - 0.45).max(1.0),
                    radiusY: (radius - 0.45).max(1.0),
                },
                &br,
                0.85,
                None,
            );
        }
    }
}

unsafe fn paint_ambient_aura(
    rt: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    radius: f32,
    accent: D2D1_COLOR_F,
    peak_alpha: f32,
) {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: D2D1_COLOR_F {
                a: peak_alpha,
                ..accent
            },
        },
        D2D1_GRADIENT_STOP {
            position: 0.60,
            color: D2D1_COLOR_F {
                a: peak_alpha * 0.28,
                ..accent
            },
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: D2D1_COLOR_F { a: 0.0, ..accent },
        },
    ];
    if let Ok(sc) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
    {
        let rp = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
            center: D2D_POINT_2F { x: cx, y: cy },
            gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
            radiusX: radius,
            radiusY: radius,
        };
        if let Ok(br) = rt.CreateRadialGradientBrush(&rp, None, &sc) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: radius,
                    radiusY: radius,
                },
                &br,
            );
        }
    }
}

// ===========================================================================
// Style 1: 2026 Apple Dynamic Island (balanced 90px width, zero dead void)
// ===========================================================================
#[allow(clippy::too_many_arguments)]
fn paint_dynamic_island(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    lw: f32,
    lh: f32,
    s: f32,
    dark: bool,
    locked: bool,
    accent: D2D1_COLOR_F,
    morph: f32,
    level: f32,
    wave_phase: f32,
) {
    let alpha_mul = if locked { 0.80 } else { 1.0 };
    let h = 32.0 * s;
    let compact_w = 52.0 * s;
    let expanded_w = 90.0 * s;
    let m = morph.clamp(0.0, 1.0);
    let slash_p = 1.0 - m;
    let cur_w =
        (compact_w + (expanded_w - compact_w) * morph).clamp(compact_w * 0.92, expanded_w * 1.05);
    let cx = lw * 0.5;
    let cy = lh * 0.5;
    let rect = D2D_RECT_F {
        left: cx - cur_w * 0.5,
        top: cy - h * 0.5,
        right: cx + cur_w * 0.5,
        bottom: cy + h * 0.5,
    };
    let radius = h * 0.5;

    unsafe {
        paint_machined_glass_rr(rt, rect, radius, dark, locked, true);

        // Glide mic smoothly from exact center (muted jewel) to balanced left slot (expanded)
        let mic_x_compact = cx;
        let mic_x_expanded = rect.left + 16.5 * s;
        let mic_cx = mic_x_compact + (mic_x_expanded - mic_x_compact) * m;

        // Clean optical glow ONLY on Dark Mode (never dirty pastel smudge on Light!)
        if dark {
            paint_ambient_aura(
                rt,
                mic_cx,
                cy,
                h * (0.36 + 0.08 * level),
                accent,
                (if m < 0.5 { 0.16 } else { 0.16 + 0.12 * level }) * alpha_mul,
            );
        }

        draw_mic_glyph_cutout(
            rt,
            &d2d.d2d,
            &d2d.round_stroke,
            mic_cx,
            cy,
            h * 0.52,
            D2D1_COLOR_F {
                a: alpha_mul,
                ..accent
            },
            slash_p,
        );

        // 7-bar Siri harmonic spectrum tightly balanced with 11.5px center breath gap
        let wave_alpha = ((morph - 0.25) / 0.65).clamp(0.0, 1.0) * alpha_mul;
        if wave_alpha > 0.02 {
            let bar_count = 7usize;
            let bar_w = 2.5 * s;
            let bar_gap = 3.1 * s;
            let total_w = bar_count as f32 * bar_w + (bar_count - 1) as f32 * bar_gap;
            let start_x = rect.right - 13.5 * s - total_w;
            let max_h = h * 0.54;
            let min_h = bar_w * 1.1;
            let weights = [0.36f32, 0.72, 1.0, 0.88, 0.96, 0.66, 0.34];
            let offsets = [0.0f32, 0.9, 1.8, 2.7, 3.6, 4.5, 5.4];
            let idle_heights = [0.22f32, 0.36, 0.50, 0.42, 0.46, 0.32, 0.20];

            for i in 0..bar_count {
                let bx = start_x + i as f32 * (bar_w + bar_gap);
                let bh = if level > 0.015 {
                    let ripple = 0.62 + 0.38 * (wave_phase + offsets[i]).sin();
                    (min_h + (max_h - min_h) * (0.20 + 0.80 * level) * weights[i] * ripple)
                        .clamp(min_h, max_h)
                } else {
                    (min_h + (max_h - min_h) * idle_heights[i] * 0.58).max(min_h)
                };

                let bar_a = if level > 0.015 {
                    (0.78 + 0.22 * weights[i]) * wave_alpha
                } else {
                    (0.46 + 0.22 * weights[i]) * wave_alpha
                };
                let bar_col = lerp_color(
                    D2D1_COLOR_F { a: bar_a, ..accent },
                    rgba(255, 255, 255, bar_a),
                    if dark {
                        (level * weights[i] * 0.22).clamp(0.0, 0.24)
                    } else {
                        0.0
                    },
                );

                if let Ok(br) = rt.CreateSolidColorBrush(&bar_col, None) {
                    let bar_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bx,
                            top: cy - bh * 0.5,
                            right: bx + bar_w,
                            bottom: cy + bh * 0.5,
                        },
                        radiusX: bar_w * 0.5,
                        radiusY: bar_w * 0.5,
                    };
                    rt.FillRoundedRectangle(&bar_rr, &br);
                }
            }
        }
    }
}

// ===========================================================================
// Style 2: 2026 VisionOS Liquid Orb (single Fresnel rim + 360° live perimeter)
// ===========================================================================
#[allow(clippy::too_many_arguments)]
fn paint_vision_orb(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    lw: f32,
    lh: f32,
    d: f32,
    dark: bool,
    locked: bool,
    accent: D2D1_COLOR_F,
    morph: f32,
    level: f32,
) {
    let alpha_mul = if locked { 0.80 } else { 1.0 };
    let m = morph.clamp(0.0, 1.0);
    let slash_p = 1.0 - m;
    let cx = lw * 0.5;
    let cy = lh * 0.5;
    let r = d * 0.5;
    let rect = D2D_RECT_F {
        left: cx - r,
        top: cy - r,
        right: cx + r,
        bottom: cy + r,
    };

    unsafe {
        // draw_inner_bevel = false -> eliminates triple-ring bottle-cap clutter!
        paint_machined_glass_rr(rt, rect, r, dark, locked, false);

        let arc_r = r - 4.0;

        // Subtle recessed track
        let track_col = if dark {
            rgba(255, 255, 255, 0.08 * alpha_mul)
        } else {
            rgba(15, 23, 42, 0.07 * alpha_mul)
        };
        if let Ok(br) = rt.CreateSolidColorBrush(&track_col, None) {
            rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: arc_r,
                    radiusY: arc_r,
                },
                &br,
                1.5,
                None,
            );
        }

        // Smooth morph_spring perimeter ring: full-360° live presence when active, smoothly fades to 0 on mute!
        if m > 0.02 {
            let live_alpha = if dark { 0.30 } else { 0.32 } * m * alpha_mul;
            if let Ok(br) = rt.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    a: live_alpha,
                    ..accent
                },
                None,
            ) {
                rt.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: arc_r,
                        radiusY: arc_r,
                    },
                    &br,
                    1.6,
                    None,
                );
            }

            // Clockwise luminous vocal energy sweep ONLY when speaking (never a stuck 14% spinner!)
            if level > 0.02 {
                let sweep = (level * 0.96).clamp(0.04, 0.992) * TAU;
                let start_ang = -FRAC_PI_2;
                let end_ang = start_ang + sweep;
                let start_pt = D2D_POINT_2F {
                    x: cx + arc_r * start_ang.cos(),
                    y: cy + arc_r * start_ang.sin(),
                };
                let end_pt = D2D_POINT_2F {
                    x: cx + arc_r * end_ang.cos(),
                    y: cy + arc_r * end_ang.sin(),
                };

                if let Ok(geo) = d2d.d2d.CreatePathGeometry() {
                    if let Ok(sink) = geo.Open() {
                        sink.BeginFigure(start_pt, D2D1_FIGURE_BEGIN_HOLLOW);
                        sink.AddArc(&D2D1_ARC_SEGMENT {
                            point: end_pt,
                            size: D2D_SIZE_F {
                                width: arc_r,
                                height: arc_r,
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

                        if dark {
                            if let Ok(glow_br) = rt.CreateSolidColorBrush(
                                &D2D1_COLOR_F {
                                    a: 0.22 * m * alpha_mul,
                                    ..accent
                                },
                                None,
                            ) {
                                rt.DrawGeometry(&geo, &glow_br, 4.0, &d2d.round_stroke);
                            }
                        }
                        if let Ok(arc_br) = rt.CreateSolidColorBrush(
                            &D2D1_COLOR_F {
                                a: 0.96 * m * alpha_mul,
                                ..accent
                            },
                            None,
                        ) {
                            rt.DrawGeometry(&geo, &arc_br, 2.0, &d2d.round_stroke);
                        }
                    }
                }
            }
        }

        if dark {
            paint_ambient_aura(
                rt,
                cx,
                cy,
                r * (0.48 + 0.10 * level),
                accent,
                (if m < 0.5 { 0.16 } else { 0.15 + 0.12 * level }) * alpha_mul,
            );
        }

        if locked {
            let dot_r = (d * 0.125) * (1.0 + 0.22 * level);
            if let Ok(dot_br) = rt.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    a: 0.98 * alpha_mul,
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
                    &dot_br,
                );
            }
        } else {
            draw_mic_glyph_cutout(
                rt,
                &d2d.d2d,
                &d2d.round_stroke,
                cx,
                cy,
                d * 0.42,
                D2D1_COLOR_F {
                    a: alpha_mul,
                    ..accent
                },
                slash_p,
            );
        }
    }
}

// ===========================================================================
// Style 3: 2026 Control Center Glass Tile (True G² Apple Squircle + clean LED)
// ===========================================================================
#[allow(clippy::too_many_arguments)]
fn paint_glass_tile(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    lw: f32,
    lh: f32,
    side: f32,
    s: f32,
    dark: bool,
    locked: bool,
    accent: D2D1_COLOR_F,
    morph: f32,
    level: f32,
) {
    let alpha_mul = if locked { 0.80 } else { 1.0 };
    let m = morph.clamp(0.0, 1.0);
    let slash_p = 1.0 - m;
    let cx = lw * 0.5;
    let cy = lh * 0.5;
    let half = side * 0.5;
    let rect = D2D_RECT_F {
        left: cx - half,
        top: cy - half,
        right: cx + half,
        bottom: cy + half,
    };

    unsafe {
        // 1. Multi-pass feathered G² continuous squircle shadows
        let sh_mul = if locked { 0.35 } else { 1.0 };
        let passes = if dark {
            [
                (8.0f32, 5.8f32, 0.065f32),
                (4.8, 3.4, 0.10),
                (2.4, 1.6, 0.14),
                (1.0, 0.4, 0.16),
            ]
        } else {
            [
                (7.5f32, 5.2f32, 0.036f32),
                (4.4, 3.0, 0.058),
                (2.1, 1.4, 0.078),
                (0.9, 0.3, 0.095),
            ]
        };
        for (dy, spread, a) in passes {
            let col = if dark {
                rgba(0, 0, 0, a * sh_mul)
            } else {
                rgba(15, 23, 42, a * sh_mul)
            };
            let sh_rect = D2D_RECT_F {
                left: rect.left - spread * 0.50,
                top: rect.top + dy - spread * 0.25,
                right: rect.right + spread * 0.50,
                bottom: rect.bottom + dy + spread * 0.55,
            };
            if let (Some(sh_geo), Ok(br)) = (
                create_squircle_geometry(&d2d.d2d, sh_rect, 4.6),
                rt.CreateSolidColorBrush(&col, None),
            ) {
                rt.FillGeometry(&sh_geo, &br, None);
            }
        }

        // 2. True G² continuous squircle glass body
        let body_stops = if dark {
            [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(28, 31, 40, 0.90 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.56,
                    color: rgba(12, 13, 18, 0.88 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(7, 8, 12, 0.91 * alpha_mul),
                },
            ]
        } else {
            [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(255, 255, 255, 0.88 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.58,
                    color: rgba(244, 247, 253, 0.84 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(232, 237, 248, 0.85 * alpha_mul),
                },
            ]
        };
        if let (Some(body_geo), Ok(sc)) = (
            create_squircle_geometry(&d2d.d2d, rect, 4.6),
            rt.CreateGradientStopCollection(&body_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP),
        ) {
            let rp = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: D2D_POINT_2F {
                    x: rect.left + side * 0.30,
                    y: rect.top + side * 0.16,
                },
                gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                radiusX: side * 0.95,
                radiusY: side * 1.10,
            };
            if let Ok(br) = rt.CreateRadialGradientBrush(&rp, None, &sc) {
                rt.FillGeometry(&body_geo, &br, None);
            }
        }

        // 3. Single razor-sharp Fresnel squircle rim
        let rim_rect = D2D_RECT_F {
            left: rect.left + 0.45,
            top: rect.top + 0.45,
            right: rect.right - 0.45,
            bottom: rect.bottom - 0.45,
        };
        let rim_stops = if dark {
            [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(255, 255, 255, 0.44 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.38,
                    color: rgba(255, 255, 255, 0.06 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.72,
                    color: rgba(255, 255, 255, 0.03 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(164, 204, 255, 0.22 * alpha_mul),
                },
            ]
        } else {
            [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(255, 255, 255, 0.96 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.40,
                    color: rgba(15, 23, 42, 0.06 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.76,
                    color: rgba(15, 23, 42, 0.08 * alpha_mul),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(15, 23, 42, 0.13 * alpha_mul),
                },
            ]
        };
        if let (Some(rim_geo), Ok(sc)) = (
            create_squircle_geometry(&d2d.d2d, rim_rect, 4.6),
            rt.CreateGradientStopCollection(&rim_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP),
        ) {
            let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: rect.left + side * 0.14,
                    y: rect.top,
                },
                endPoint: D2D_POINT_2F {
                    x: rect.right - side * 0.14,
                    y: rect.bottom,
                },
            };
            if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                rt.DrawGeometry(&rim_geo, &br, 0.85, None);
            }
        }

        let mic_cy = if locked { cy } else { cy - side * 0.08 };
        if dark {
            paint_ambient_aura(
                rt,
                cx,
                mic_cy,
                side * (0.36 + 0.08 * level),
                accent,
                (if m < 0.5 { 0.16 } else { 0.15 + 0.12 * level }) * alpha_mul,
            );
        }

        if locked {
            let dot_r = (side * 0.115) * (1.0 + 0.20 * level);
            if let Ok(br) = rt.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    a: 0.96 * alpha_mul,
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
                    &br,
                );
            }
        } else {
            draw_mic_glyph_cutout(
                rt,
                &d2d.d2d,
                &d2d.round_stroke,
                cx,
                mic_cy,
                side * 0.39,
                D2D1_COLOR_F {
                    a: alpha_mul,
                    ..accent
                },
                slash_p,
            );

            // Recessed studio LED channel: smoothly retracts to an empty clean groove when muted!
            let track_w = side * 0.56;
            let track_h = (2.8 * s).max(2.4);
            let track_y = rect.bottom - side * 0.19;
            let track_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - track_w * 0.5,
                    top: track_y - track_h * 0.5,
                    right: cx + track_w * 0.5,
                    bottom: track_y + track_h * 0.5,
                },
                radiusX: track_h * 0.5,
                radiusY: track_h * 0.5,
            };
            let track_col = if dark {
                rgba(255, 255, 255, 0.11 * alpha_mul)
            } else {
                rgba(15, 23, 42, 0.10 * alpha_mul)
            };
            if let Ok(br) = rt.CreateSolidColorBrush(&track_col, None) {
                rt.FillRoundedRectangle(&track_rr, &br);
            }

            let fill_w = track_w * (0.28 + 0.72 * level) * m;
            if fill_w > 1.2 && m > 0.02 {
                if let Ok(br) = rt.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        a: 0.94 * m * alpha_mul,
                        ..accent
                    },
                    None,
                ) {
                    let fill_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cx - fill_w * 0.5,
                            top: track_y - track_h * 0.5,
                            right: cx + fill_w * 0.5,
                            bottom: track_y + track_h * 0.5,
                        },
                        radiusX: track_h * 0.5,
                        radiusY: track_h * 0.5,
                    };
                    rt.FillRoundedRectangle(&fill_rr, &br);
                }
            }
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
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let cell = &*ptr;

    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => {
            if wparam.0 == TIMER_OVERLAY_ANIM {
                if let Ok(mut st) = cell.try_borrow_mut() {
                    let now = Instant::now();
                    let dt = now
                        .duration_since(st.last_anim_tick)
                        .as_secs_f32()
                        .clamp(0.001, 0.033);
                    st.last_anim_tick = now;
                    let reduced = prefers_reduced_motion();

                    st.morph_spring.step(dt, reduced);
                    st.pop_spring.step(dt, reduced);
                    st.press_spring.step(dt, reduced);
                    st.lift_spring.step(dt, reduced);
                    st.color_spring.step(dt, reduced);

                    // Continuous dt-driven vocal level smoothing & waveform phase
                    if st.muted {
                        st.smoothed_level = 0.0;
                    } else {
                        let k = if st.target_level > st.smoothed_level {
                            1.0 - (-22.0 * dt).exp()
                        } else {
                            1.0 - (-10.0 * dt).exp()
                        };
                        st.smoothed_level += (st.target_level - st.smoothed_level) * k;
                        if st.smoothed_level < 0.01 && st.target_level < 0.01 {
                            st.smoothed_level = 0.0;
                        } else if !reduced {
                            st.wave_phase = (st.wave_phase + dt * 10.5) % TAU;
                        }
                    }

                    render_inner(&mut st);
                    if !needs_anim(&st) {
                        stop_anim_timer(&mut st);
                    }
                }
                return LRESULT(0);
            }
        }
        WM_LBUTTONDOWN => {
            let should_capture = if let Ok(mut st) = cell.try_borrow_mut() {
                if st.locked {
                    false
                } else {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let mut rc = RECT::default();
                    let _ = GetWindowRect(hwnd, &mut rc);
                    st.dragging = true;
                    st.drag_moved = false;
                    st.drag_offset_x = pt.x - rc.left;
                    st.drag_offset_y = pt.y - rc.top;
                    let reduced = prefers_reduced_motion();
                    st.press_spring.set_target(0.94, reduced);
                    sync_anim_timer(&mut st);
                    render_inner(&mut st);
                    true
                }
            } else {
                false
            };
            if should_capture {
                SetCapture(hwnd);
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let move_pos = if let Ok(mut st) = cell.try_borrow_mut() {
                if st.dragging {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let nx = pt.x - st.drag_offset_x;
                    let ny = pt.y - st.drag_offset_y;
                    let moved_past_threshold = (nx - st.pos_x).abs() > 3 || (ny - st.pos_y).abs() > 3;
                    let reduced = prefers_reduced_motion();
                    if moved_past_threshold && !st.drag_moved {
                        st.drag_moved = true;
                        st.press_spring.set_target(1.0, reduced);
                        st.lift_spring.set_target(1.03, reduced);
                        sync_anim_timer(&mut st);
                    }
                    let (lw, lh) = logical_dimensions(st.style, st.size);
                    let scale = st.dpi / 96.0;
                    let (cx, cy) = clamp_to_nearest_monitor(
                        nx,
                        ny,
                        (lw * scale).ceil() as i32,
                        (lh * scale).ceil() as i32,
                    );
                    st.pos_x = cx;
                    st.pos_y = cy;
                    Some((cx, cy))
                } else {
                    None
                }
            } else {
                None
            };
            // Always translate window immediately on pointer move for instant 0ms-latency 1:1 tracking
            if let Some((cx, cy)) = move_pos {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    cx,
                    cy,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            let release_info = if let Ok(mut st) = cell.try_borrow_mut() {
                if st.dragging {
                    st.dragging = false;
                    let reduced = prefers_reduced_motion();
                    st.press_spring.set_target(1.0, reduced);
                    st.lift_spring.set_target(1.0, reduced);
                    sync_anim_timer(&mut st);
                    render_inner(&mut st);
                    Some((
                        st.drag_moved && msg == WM_LBUTTONUP,
                        st.host_hwnd,
                        st.pos_x,
                        st.pos_y,
                    ))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some((notify_moved, host, px, py)) = release_info {
                if msg == WM_LBUTTONUP {
                    let _ = ReleaseCapture();
                }
                if notify_moved {
                    let _ = PostMessageW(
                        host,
                        WM_APP_OVERLAY_MOVED,
                        WPARAM(px as isize as usize),
                        LPARAM(py as isize),
                    );
                }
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
            let new_dpi = ((wparam.0 & 0xFFFF) as u32).max(96) as f32;
            if let Ok(mut st) = cell.try_borrow_mut() {
                st.dpi = new_dpi;
                render_inner(&mut st);
            }
            return LRESULT(0);
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}
