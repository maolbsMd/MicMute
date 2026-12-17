use crate::audio::CaptureDeviceInfo;
use crate::config::{
    AppConfig, HotkeyBinding, IndicatorSize, IndicatorStyle, ThemeMode, WorkMode, APP_VERSION,
};
use crate::d2d::{
    draw_mic_glyph, draw_row_icon_badge, draw_text_utf16, pcwstr, push_centered_scale,
    to_wide_null, D2DContext, RowIcon, Spring,
};
use crate::i18n::{strings, Language};
use crate::input::RecordTarget;
use crate::overlay;
use crate::theme::{
    apply_window_theme, lerp_color, palette, prefers_reduced_motion, resolve_dark, rgba, Palette,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;
use windows::core::{w, HSTRING, Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F,
    D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1HwndRenderTarget, ID2D1RenderTarget, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetClientRect, GetCursorPos, GetWindowLongPtrW, IsIconic, KillTimer, LoadCursorW,
    PostMessageW, RegisterClassExW, SendMessageW, SetCursor, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TrackPopupMenuEx, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HICON, HWND_NOTOPMOST, HWND_TOPMOST, ICON_BIG, ICON_SMALL,
    IDC_ARROW, IDC_HAND, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOWNORMAL, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_TOPALIGN, WM_APP, WM_CLOSE, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR, WM_SETICON, WM_TIMER, WNDCLASSEXW,
    WS_CAPTION, WS_EX_APPWINDOW, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
};

pub const WM_APP_SETTINGS_ACTION: u32 = WM_APP + 40;

const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_ANIM_ID: usize = 100;
const ANIM_INTERVAL_MS: u32 = 16; // ~60fps on-demand spring driver (0% idle CPU when settled)

const SETTINGS_CLASS: PCWSTR = w!("MicMuteV3SettingsClass");
const LOGICAL_W: f32 = 476.0;
const LOGICAL_H: f32 = 558.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Control,
    Appearance,
}

#[derive(Debug, Clone)]
pub enum SettingsAction {
    ToggleMic,
    SetMode(WorkMode),
    StartRecord(RecordTarget),
    CancelRecord,
    SetDevice(String),
    SetShowIndicator(bool),
    SetIndicatorStyle(IndicatorStyle),
    SetIndicatorSize(IndicatorSize),
    SetIndicatorLocked(bool),
    SetSoundFeedback(bool),
    SetTheme(ThemeMode),
    SetLanguage(Language),
    SetAutoStart(bool),
    SetRunAsAdmin(bool),
    SetUnmuteOnExit(bool),
    TabChanged,
    ResetDefaults,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ControlId {
    StatusPill,
    PreviewStage,
    TabControl,
    TabAppearance,
    ModeToggle,
    ModePtt,
    RecordToggleHk,
    RecordPttHk,
    DeviceDropdown,
    ShowIndicator,
    StyleCapsule,
    StyleOrb,
    StyleTriangle,
    SizeSmall,
    SizeMedium,
    SizeLarge,
    LockIndicator,
    SoundFeedback,
    ThemeAuto,
    ThemeLight,
    ThemeDark,
    LangZhHans,
    LangZhHant,
    LangEn,
    LangJa,
    AutoStart,
    RunAsAdmin,
    UnmuteOnExit,
    ResetDefaults,
    CloseBtn,
}

#[derive(Clone)]
struct HitRegion {
    id: ControlId,
    rect: D2D_RECT_F,
}

#[derive(Clone)]
pub struct SettingsSnapshot {
    pub cfg: AppConfig,
    pub muted: bool,
    pub ptt_active: bool,
    pub is_admin: bool,
    pub recording: Option<RecordTarget>,
    pub device_display: String,
    pub devices: Vec<CaptureDeviceInfo>,
}

/// Critically-damped Apple springs for all sliding thumbs and UISwitches (damping = 1.0).
struct SpringBank {
    tab: Spring,
    mode: Spring,
    style: Spring,
    size: Spring,
    theme: Spring,
    lang: Spring,
    // 0: show_indicator, 1: lock, 2: sound, 3: autostart, 4: admin, 5: unmute_exit
    toggles: [Spring; 6],
    pulse_phase: f32,
}

impl SpringBank {
    fn from_cfg(cfg: &AppConfig, tab: SettingsTab) -> Self {
        let mut bank = Self {
            tab: Spring::new(tab_idx(tab), 1.0, 0.22),
            mode: Spring::new(mode_idx(cfg.mode), 1.0, 0.22),
            style: Spring::new(style_idx(cfg.indicator_style), 1.0, 0.22),
            size: Spring::new(size_idx(cfg.indicator_size), 1.0, 0.22),
            theme: Spring::new(theme_idx(cfg.theme), 1.0, 0.22),
            lang: Spring::new(lang_idx(cfg.language), 1.0, 0.22),
            toggles: [
                Spring::new(b2f(cfg.show_indicator), 1.0, 0.20),
                Spring::new(b2f(cfg.indicator_locked), 1.0, 0.20),
                Spring::new(b2f(cfg.sound_feedback), 1.0, 0.20),
                Spring::new(b2f(cfg.auto_start), 1.0, 0.20),
                Spring::new(b2f(cfg.run_as_admin), 1.0, 0.20),
                Spring::new(b2f(cfg.unmute_on_exit), 1.0, 0.20),
            ],
            pulse_phase: 0.0,
        };
        bank.snap_all(cfg, tab);
        bank
    }

    fn snap_all(&mut self, cfg: &AppConfig, tab: SettingsTab) {
        self.tab.snap(tab_idx(tab));
        self.mode.snap(mode_idx(cfg.mode));
        self.style.snap(style_idx(cfg.indicator_style));
        self.size.snap(size_idx(cfg.indicator_size));
        self.theme.snap(theme_idx(cfg.theme));
        self.lang.snap(lang_idx(cfg.language));
        self.toggles[0].snap(b2f(cfg.show_indicator));
        self.toggles[1].snap(b2f(cfg.indicator_locked));
        self.toggles[2].snap(b2f(cfg.sound_feedback));
        self.toggles[3].snap(b2f(cfg.auto_start));
        self.toggles[4].snap(b2f(cfg.run_as_admin));
        self.toggles[5].snap(b2f(cfg.unmute_on_exit));
    }

    fn set_targets(&mut self, cfg: &AppConfig, tab: SettingsTab, reduced: bool) {
        self.tab.set_target(tab_idx(tab), reduced);
        self.mode.set_target(mode_idx(cfg.mode), reduced);
        self.style.set_target(style_idx(cfg.indicator_style), reduced);
        self.size.set_target(size_idx(cfg.indicator_size), reduced);
        self.theme.set_target(theme_idx(cfg.theme), reduced);
        self.lang.set_target(lang_idx(cfg.language), reduced);
        self.toggles[0].set_target(b2f(cfg.show_indicator), reduced);
        self.toggles[1].set_target(b2f(cfg.indicator_locked), reduced);
        self.toggles[2].set_target(b2f(cfg.sound_feedback), reduced);
        self.toggles[3].set_target(b2f(cfg.auto_start), reduced);
        self.toggles[4].set_target(b2f(cfg.run_as_admin), reduced);
        self.toggles[5].set_target(b2f(cfg.unmute_on_exit), reduced);
    }

    fn step_all(&mut self, dt: f32, reduced: bool, pulsing: bool) -> bool {
        let mut active = false;
        active |= self.tab.step(dt, reduced);
        active |= self.mode.step(dt, reduced);
        active |= self.style.step(dt, reduced);
        active |= self.size.step(dt, reduced);
        active |= self.theme.step(dt, reduced);
        active |= self.lang.step(dt, reduced);
        for t in &mut self.toggles {
            active |= t.step(dt, reduced);
        }
        if pulsing && !reduced {
            self.pulse_phase = (self.pulse_phase + dt * 4.2) % std::f32::consts::TAU;
            active = true;
        } else {
            self.pulse_phase = 0.0;
        }
        active
    }

    fn needs_timer(&self, pulsing: bool) -> bool {
        if pulsing {
            return true;
        }
        !self.tab.is_settled()
            || !self.mode.is_settled()
            || !self.style.is_settled()
            || !self.size.is_settled()
            || !self.theme.is_settled()
            || !self.lang.is_settled()
            || self.toggles.iter().any(|t| !t.is_settled())
    }
}

#[inline]
fn b2f(v: bool) -> f32 {
    if v { 1.0 } else { 0.0 }
}
fn tab_idx(t: SettingsTab) -> f32 {
    match t {
        SettingsTab::Control => 0.0,
        SettingsTab::Appearance => 1.0,
    }
}
fn mode_idx(m: WorkMode) -> f32 {
    match m {
        WorkMode::Toggle => 0.0,
        WorkMode::Ptt => 1.0,
    }
}
fn style_idx(s: IndicatorStyle) -> f32 {
    match s {
        IndicatorStyle::Capsule => 0.0,
        IndicatorStyle::Orb => 1.0,
        IndicatorStyle::Triangle => 2.0,
    }
}
fn size_idx(s: IndicatorSize) -> f32 {
    match s {
        IndicatorSize::Small => 0.0,
        IndicatorSize::Medium => 1.0,
        IndicatorSize::Large => 2.0,
    }
}
fn theme_idx(t: ThemeMode) -> f32 {
    match t {
        ThemeMode::Auto => 0.0,
        ThemeMode::Light => 1.0,
        ThemeMode::Dark => 2.0,
    }
}
fn lang_idx(l: Language) -> f32 {
    match l {
        Language::ZhHans => 0.0,
        Language::ZhHant => 1.0,
        Language::En => 2.0,
        Language::Ja => 3.0,
    }
}

struct SettingsInner {
    host_hwnd: HWND,
    hwnd: HWND,
    d2d: Rc<D2DContext>,
    rt: Option<ID2D1HwndRenderTarget>,
    dpi: f32,
    snap: SettingsSnapshot,
    active_tab: SettingsTab,
    springs: SpringBank,
    live_level: f32,
    live_wave_phase: f32,
    anim_timer_on: bool,
    last_anim_tick: Instant,
    hits: Vec<HitRegion>,
    hovered: Option<ControlId>,
    pressed: Option<ControlId>,
    tracking_mouse: bool,
    visible: bool,
    pending_actions: Vec<SettingsAction>,
}

pub struct SettingsWindow {
    inner: Rc<RefCell<SettingsInner>>,
}

impl SettingsWindow {
    pub fn new(
        host_hwnd: HWND,
        d2d: Rc<D2DContext>,
        icon: HICON,
        snap: SettingsSnapshot,
    ) -> windows::core::Result<Self> {
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(settings_wndproc),
                hInstance: hinst.into(),
                hIcon: icon,
                hIconSm: icon,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: SETTINGS_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);

            let title = HSTRING::from(strings(snap.cfg.language).settings_window_title);
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                SETTINGS_CLASS,
                &title,
                style,
                100,
                100,
                492,
                596,
                None,
                None,
                hinst,
                None,
            )?;

            if !icon.is_invalid() {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    WPARAM(ICON_BIG as usize),
                    LPARAM(icon.0 as isize),
                );
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    WPARAM(ICON_SMALL as usize),
                    LPARAM(icon.0 as isize),
                );
            }

            let dpi = (GetDpiForWindow(hwnd).max(96)) as f32;
            let dark = resolve_dark(snap.cfg.theme);
            apply_window_theme(hwnd, dark);

            let springs = SpringBank::from_cfg(&snap.cfg, SettingsTab::Control);

            let inner = Rc::new(RefCell::new(SettingsInner {
                host_hwnd,
                hwnd,
                d2d,
                rt: None,
                dpi,
                snap,
                active_tab: SettingsTab::Control,
                springs,
                live_level: 0.0,
                live_wave_phase: 0.0,
                anim_timer_on: false,
                last_anim_tick: Instant::now(),
                hits: Vec::new(),
                hovered: None,
                pressed: None,
                tracking_mouse: false,
                visible: false,
                pending_actions: Vec::new(),
            }));

            let ptr = Rc::into_raw(Rc::clone(&inner));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);

            resize_and_center(hwnd, dpi);
            Ok(Self { inner })
        }
    }

    pub fn show(&self, snap: SettingsSnapshot) {
        self.show_on_tab(snap, None);
    }

    pub fn show_on_tab(&self, snap: SettingsSnapshot, tab: Option<SettingsTab>) {
        let (hwnd, dark, should_center, dpi, title_str) = {
            let mut st = self.inner.borrow_mut();
            let dark = resolve_dark(snap.cfg.theme);
            let title_str = strings(snap.cfg.language).settings_window_title;
            if let Some(t) = tab {
                st.active_tab = t;
            }
            let cur_tab = st.active_tab;
            st.springs.snap_all(&snap.cfg, cur_tab);
            st.snap = snap;
            st.hovered = None;
            st.pressed = None;
            let was_visible = st.visible;
            st.visible = true;
            sync_anim_timer(&mut st);
            (st.hwnd, dark, !was_visible, st.dpi, title_str)
        };
        unsafe {
            let title = HSTRING::from(title_str);
            let _ = SetWindowTextW(hwnd, &title);
        }
        apply_window_theme(hwnd, dark);
        if should_center {
            resize_and_center(hwnd, dpi);
        }
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            }
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }

    pub fn hide(&self) {
        let hwnd = {
            let mut st = self.inner.borrow_mut();
            st.visible = false;
            stop_anim_timer(&mut st);
            st.rt = None;
            st.hwnd
        };
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }

    pub fn is_visible(&self) -> bool {
        self.inner.borrow().visible
    }

    pub fn is_showing_preview(&self) -> bool {
        let st = self.inner.borrow();
        st.visible && st.active_tab == SettingsTab::Appearance
    }

    /// Feed live microphone peak into the Settings Appearance Preview Stage.
    pub fn update_live_level(&self, raw_peak: f32) {
        let hwnd = {
            let mut st = self.inner.borrow_mut();
            if !st.visible || st.active_tab != SettingsTab::Appearance || st.snap.muted {
                if st.live_level > 0.0 {
                    st.live_level = 0.0;
                }
                return;
            }
            let target = overlay::perceptual_level(raw_peak);
            let prev = st.live_level;
            let next = if target > prev {
                prev + (target - prev) * 0.62
            } else {
                prev * 0.78
            };
            let snapped = if next < 0.012 { 0.0 } else { next };
            st.live_level = snapped;
            let changed = if snapped > 0.012 {
                st.live_wave_phase = (st.live_wave_phase + 0.36) % std::f32::consts::TAU;
                true
            } else {
                (snapped - prev).abs() > 0.005
            };
            if !changed {
                return;
            }
            st.hwnd
        };
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }

    pub fn update(&self, snap: SettingsSnapshot) {
        let (hwnd, dark, title_str, visible) = {
            let mut st = self.inner.borrow_mut();
            let dark = resolve_dark(snap.cfg.theme);
            let title_str = strings(snap.cfg.language).settings_window_title;
            let reduced = prefers_reduced_motion();
            let tab = st.active_tab;
            st.springs.set_targets(&snap.cfg, tab, reduced);
            st.snap = snap;
            let vis = st.visible;
            if vis {
                sync_anim_timer(&mut st);
            }
            (st.hwnd, dark, title_str, vis)
        };
        unsafe {
            let title = HSTRING::from(title_str);
            let _ = SetWindowTextW(hwnd, &title);
        }
        apply_window_theme(hwnd, dark);
        if visible {
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    pub fn take_actions(&self) -> Vec<SettingsAction> {
        std::mem::take(&mut self.inner.borrow_mut().pending_actions)
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        let hwnd = {
            let mut st = self.inner.borrow_mut();
            stop_anim_timer(&mut st);
            st.hwnd
        };
        unsafe {
            let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if ptr != 0 {
                let _ = Rc::from_raw(ptr as *const RefCell<SettingsInner>);
            }
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn sync_anim_timer(st: &mut SettingsInner) {
    let pulsing = st.snap.recording.is_some();
    let need = st.visible && st.springs.needs_timer(pulsing);
    unsafe {
        if need && !st.anim_timer_on {
            st.last_anim_tick = Instant::now();
            SetTimer(st.hwnd, TIMER_ANIM_ID, ANIM_INTERVAL_MS, None);
            st.anim_timer_on = true;
        } else if !need && st.anim_timer_on {
            let _ = KillTimer(st.hwnd, TIMER_ANIM_ID);
            st.anim_timer_on = false;
        }
    }
}

fn stop_anim_timer(st: &mut SettingsInner) {
    if st.anim_timer_on {
        unsafe {
            let _ = KillTimer(st.hwnd, TIMER_ANIM_ID);
        }
        st.anim_timer_on = false;
    }
}

fn resize_and_center(hwnd: HWND, dpi: f32) {
    unsafe {
        let scale = dpi / 96.0;
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: (LOGICAL_W * scale).ceil() as i32,
            bottom: (LOGICAL_H * scale).ceil() as i32,
        };
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let _ = AdjustWindowRectExForDpi(&mut rc, style, false, WS_EX_APPWINDOW, dpi as u32);
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (x, y) = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let wr = mi.rcWork;
            let cx = wr.left + ((wr.right - wr.left - w) / 2).max(0);
            let cy = wr.top + ((wr.bottom - wr.top - h) / 2).max(0);
            (cx, cy)
        } else {
            (120, 80)
        };
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER);
    }
}

fn push_action(st: &mut SettingsInner, action: SettingsAction) {
    let host = st.host_hwnd;
    st.pending_actions.push(action);
    unsafe {
        let _ = PostMessageW(host, WM_APP_SETTINGS_ACTION, WPARAM(0), LPARAM(0));
    }
}

fn ensure_rt(st: &mut SettingsInner) -> Option<ID2D1HwndRenderTarget> {
    if let Some(ref rt) = st.rt {
        return Some(rt.clone());
    }
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(st.hwnd, &mut rc);
        let w = (rc.right - rc.left).max(1) as u32;
        let h = (rc.bottom - rc.top).max(1) as u32;
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: st.dpi,
            dpiY: st.dpi,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: st.hwnd,
            pixelSize: D2D_SIZE_U {
                width: w,
                height: h,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let created = st.d2d.d2d.CreateHwndRenderTarget(&rt_props, &hwnd_props).ok()?;
        created.SetDpi(st.dpi, st.dpi);
        st.rt = Some(created.clone());
        Some(created)
    }
}

fn paint_settings(st: &mut SettingsInner) {
    let Some(hwnd_rt) = ensure_rt(st) else {
        return;
    };

    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(st.hwnd, &mut rc);
        let _ = hwnd_rt.Resize(&D2D_SIZE_U {
            width: (rc.right - rc.left).max(1) as u32,
            height: (rc.bottom - rc.top).max(1) as u32,
        });
        hwnd_rt.SetDpi(st.dpi, st.dpi);
    }

    let dark = resolve_dark(st.snap.cfg.theme);
    let pal = palette(dark);
    let lang = st.snap.cfg.language;
    let loc = strings(lang);
    st.hits.clear();

    let rt: ID2D1RenderTarget = hwnd_rt.cast().unwrap();
    let d2d = Rc::clone(&st.d2d);

    unsafe {
        rt.BeginDraw();
        rt.Clear(Some(&pal.bg));

        let pad = 18.0f32;
        let card_x = pad;
        let card_w = LOGICAL_W - pad * 2.0;

        // -------------------------------------------------------------------
        // 1. Apple Dynamic-Island-inspired Hero Status Card (y = 10..70)
        // -------------------------------------------------------------------
        let hero_y = 10.0f32;
        let hero_h = 60.0f32;
        draw_card(&rt, &pal, card_x, hero_y, card_w, hero_h, 15.0, &[]);

        let (status_top, status_bot, status_color) = if st.snap.muted {
            (
                rgba(255, 86, 76, 1.0),
                rgba(232, 48, 40, 1.0),
                pal.mute_red,
            )
        } else if st.snap.ptt_active {
            (
                rgba(255, 174, 30, 1.0),
                rgba(234, 138, 0, 1.0),
                pal.ptt_amber,
            )
        } else {
            (
                rgba(60, 214, 104, 1.0),
                rgba(36, 178, 78, 1.0),
                pal.active_green,
            )
        };

        // Squircle App Emblem with overhead specular sheen
        let emb_rect = D2D_RECT_F {
            left: card_x + 14.0,
            top: hero_y + 12.0,
            right: card_x + 50.0,
            bottom: hero_y + 48.0,
        };
        let emb_rr = D2D1_ROUNDED_RECT {
            rect: emb_rect,
            radiusX: 10.0,
            radiusY: 10.0,
        };
        let emb_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: status_top,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: status_bot,
            },
        ];
        if let Ok(sc) =
            rt.CreateGradientStopCollection(&emb_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: emb_rect.left,
                    y: emb_rect.top,
                },
                endPoint: D2D_POINT_2F {
                    x: emb_rect.left,
                    y: emb_rect.bottom,
                },
            };
            if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                rt.FillRoundedRectangle(&emb_rr, &br);
            }
        }
        draw_mic_glyph(
            &rt,
            &d2d.d2d,
            &d2d.round_stroke,
            card_x + 32.0,
            hero_y + 30.0,
            20.0,
            pal.white,
            st.snap.muted,
        );

        // Large Optical Title + Version caption
        if let (Ok(f_title), Ok(br_pri)) = (
            d2d.text_format(
                18.0,
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                lang,
            ),
            rt.CreateSolidColorBrush(&pal.text_primary, None),
        ) {
            draw_text_utf16(
                &rt,
                "MicMute",
                &f_title,
                &D2D_RECT_F {
                    left: card_x + 62.0,
                    top: hero_y + 10.0,
                    right: card_x + 250.0,
                    bottom: hero_y + 34.0,
                },
                &br_pri,
            );
        }
        if let (Ok(f_sub), Ok(br_mut)) = (
            d2d.text_format(
                11.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                lang,
            ),
            rt.CreateSolidColorBrush(&pal.text_muted, None),
        ) {
            draw_text_utf16(
                &rt,
                &format!("v{APP_VERSION} · Rust Native"),
                &f_sub,
                &D2D_RECT_F {
                    left: card_x + 62.0,
                    top: hero_y + 33.0,
                    right: card_x + 250.0,
                    bottom: hero_y + 49.0,
                },
                &br_mut,
            );
        }

        // Tactile live status pill on Hero right (press scales to 0.96!)
        let pill_rect = D2D_RECT_F {
            left: card_x + card_w - 114.0 - 14.0,
            top: hero_y + 15.0,
            right: card_x + card_w - 14.0,
            bottom: hero_y + 45.0,
        };
        st.hits.push(HitRegion {
            id: ControlId::StatusPill,
            rect: pill_rect,
        });
        let pill_scale = if st.pressed == Some(ControlId::StatusPill) {
            0.955
        } else {
            1.0
        };
        let prev_xf = push_centered_scale(&rt, &pill_rect, pill_scale);
        let pill_hover = st.hovered == Some(ControlId::StatusPill);
        let pill_bg = D2D1_COLOR_F {
            a: if pill_hover { 0.22 } else { 0.14 },
            ..status_color
        };
        let pill_rr = D2D1_ROUNDED_RECT {
            rect: pill_rect,
            radiusX: 15.0,
            radiusY: 15.0,
        };
        if let Ok(br) = rt.CreateSolidColorBrush(&pill_bg, None) {
            rt.FillRoundedRectangle(&pill_rr, &br);
        }
        if let Ok(br) = rt.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                a: 0.36,
                ..status_color
            },
            None,
        ) {
            rt.DrawRoundedRectangle(&pill_rr, &br, 0.9, None);
        }
        if let Ok(br) = rt.CreateSolidColorBrush(&status_color, None) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: pill_rect.left + 16.0,
                        y: (pill_rect.top + pill_rect.bottom) * 0.5,
                    },
                    radiusX: 4.0,
                    radiusY: 4.0,
                },
                &br,
            );
        }
        let status_txt = if st.snap.muted {
            loc.status_muted
        } else if st.snap.ptt_active {
            loc.status_talking
        } else {
            loc.status_on
        };
        if let (Ok(fmt), Ok(br)) = (
            d2d.text_format(
                11.8,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                lang,
            ),
            rt.CreateSolidColorBrush(&status_color, None),
        ) {
            draw_text_utf16(
                &rt,
                status_txt,
                &fmt,
                &D2D_RECT_F {
                    left: pill_rect.left + 21.0,
                    top: pill_rect.top,
                    right: pill_rect.right - 8.0,
                    bottom: pill_rect.bottom,
                },
                &br,
            );
        }
        rt.SetTransform(&prev_xf);

        // -------------------------------------------------------------------
        // 2. Apple Sliding Segmented Tab Switcher (y = 80..112)
        // -------------------------------------------------------------------
        let tab_pos = st.springs.tab.value;
        draw_spring_segmented(
            &rt,
            &d2d,
            &pal,
            st,
            lang,
            D2D_RECT_F {
                left: card_x,
                top: 80.0,
                right: card_x + card_w,
                bottom: 112.0,
            },
            tab_pos,
            12.2,
            9.5,
            &[
                (
                    ControlId::TabControl,
                    loc.tab_control,
                    st.active_tab == SettingsTab::Control,
                ),
                (
                    ControlId::TabAppearance,
                    loc.tab_appearance,
                    st.active_tab == SettingsTab::Appearance,
                ),
            ],
        );

        // -------------------------------------------------------------------
        // 3. Active Tab Body
        // -------------------------------------------------------------------
        match st.active_tab {
            SettingsTab::Control => paint_control_tab(&rt, &d2d, &pal, st, lang, card_x, card_w),
            SettingsTab::Appearance => {
                paint_appearance_tab(&rt, &d2d, &pal, st, lang, card_x, card_w)
            }
        }

        // -------------------------------------------------------------------
        // 4. Footer (y = 514..544)
        // -------------------------------------------------------------------
        let fy = 514.0f32;
        let priv_txt = if st.snap.is_admin {
            loc.footer_admin
        } else {
            loc.footer_standard
        };
        if let (Ok(fmt), Ok(br)) = (
            d2d.text_format(
                10.8,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                lang,
            ),
            rt.CreateSolidColorBrush(&pal.text_muted, None),
        ) {
            draw_text_utf16(
                &rt,
                priv_txt,
                &fmt,
                &D2D_RECT_F {
                    left: card_x + 4.0,
                    top: fy,
                    right: card_x + 266.0,
                    bottom: fy + 30.0,
                },
                &br,
            );
        }

        draw_button(
            &rt,
            &d2d,
            &pal,
            st,
            lang,
            ControlId::ResetDefaults,
            D2D_RECT_F {
                left: card_x + card_w - 156.0,
                top: fy,
                right: card_x + card_w - 76.0,
                bottom: fy + 30.0,
            },
            loc.btn_reset,
            false,
        );
        draw_button(
            &rt,
            &d2d,
            &pal,
            st,
            lang,
            ControlId::CloseBtn,
            D2D_RECT_F {
                left: card_x + card_w - 68.0,
                top: fy,
                right: card_x + card_w,
                bottom: fy + 30.0,
            },
            loc.btn_done,
            true,
        );

        if rt.EndDraw(None, None).is_err() {
            st.rt = None;
        }
    }
}

unsafe fn paint_control_tab(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    pal: &Palette,
    st: &mut SettingsInner,
    lang: Language,
    card_x: f32,
    card_w: f32,
) {
    let loc = strings(lang);
    let row_h = 40.0f32;
    let sub_h = 46.0f32;

    // Section 1: Microphone & Shortcuts
    let mut y = 122.0f32;
    draw_section_header(rt, d2d, pal, lang, card_x + 12.0, y, loc.sec_controls);
    y += 18.0;
    let card1_h = row_h * 4.0;
    draw_card(
        rt,
        pal,
        card_x,
        y,
        card_w,
        card1_h,
        13.0,
        &[row_h, row_h * 2.0, row_h * 3.0],
    );

    // 1.1 Mode
    draw_icon_row_label(rt, d2d, pal, lang, card_x, y, row_h, RowIcon::Mode, loc.row_mode, None);
    let mode_pos = st.springs.mode.value;
    draw_spring_segmented(
        rt,
        d2d,
        pal,
        st,
        lang,
        D2D_RECT_F {
            left: card_x + card_w - 192.0 - 12.0,
            top: y + 6.0,
            right: card_x + card_w - 12.0,
            bottom: y + row_h - 6.0,
        },
        mode_pos,
        11.4,
        7.5,
        &[
            (
                ControlId::ModeToggle,
                loc.mode_toggle,
                st.snap.cfg.mode == WorkMode::Toggle,
            ),
            (
                ControlId::ModePtt,
                loc.mode_ptt,
                st.snap.cfg.mode == WorkMode::Ptt,
            ),
        ],
    );

    // 1.2 Toggle Hotkey
    let y12 = y + row_h;
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y12,
        row_h,
        RowIcon::Shortcut,
        loc.row_toggle_hk,
        None,
    );
    let tog_display = HotkeyBinding::parse(&st.snap.cfg.toggle_hotkey)
        .map(|h| h.to_display_string(lang))
        .unwrap_or_else(|| loc.hk_unset.into());
    draw_hotkey_pill(
        rt,
        d2d,
        pal,
        st,
        lang,
        ControlId::RecordToggleHk,
        D2D_RECT_F {
            left: card_x + card_w - 192.0 - 12.0,
            top: y12 + 6.0,
            right: card_x + card_w - 12.0,
            bottom: y12 + row_h - 6.0,
        },
        &tog_display,
        st.snap.recording == Some(RecordTarget::Toggle),
    );

    // 1.3 PTT Hotkey
    let y13 = y + row_h * 2.0;
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y13,
        row_h,
        RowIcon::Ptt,
        loc.row_ptt_hk,
        None,
    );
    let ptt_display = HotkeyBinding::parse(&st.snap.cfg.ptt_hotkey)
        .map(|h| h.to_display_string(lang))
        .unwrap_or_else(|| loc.hk_unset.into());
    draw_hotkey_pill(
        rt,
        d2d,
        pal,
        st,
        lang,
        ControlId::RecordPttHk,
        D2D_RECT_F {
            left: card_x + card_w - 192.0 - 12.0,
            top: y13 + 6.0,
            right: card_x + card_w - 12.0,
            bottom: y13 + row_h - 6.0,
        },
        &ptt_display,
        st.snap.recording == Some(RecordTarget::Ptt),
    );

    // 1.4 Input Device
    let y14 = y + row_h * 3.0;
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y14,
        row_h,
        RowIcon::Device,
        loc.row_device,
        None,
    );
    let dev_label = truncate_chars(&st.snap.device_display, 23);
    draw_dropdown_pill(
        rt,
        d2d,
        pal,
        st,
        lang,
        ControlId::DeviceDropdown,
        D2D_RECT_F {
            left: card_x + card_w - 224.0 - 12.0,
            top: y14 + 6.0,
            right: card_x + card_w - 12.0,
            bottom: y14 + row_h - 6.0,
        },
        &dev_label,
    );

    // Section 2: Behavior & Startup
    y += card1_h + 12.0;
    draw_section_header(rt, d2d, pal, lang, card_x + 12.0, y, loc.sec_system);
    y += 18.0;
    let card2_h = row_h * 3.0 + sub_h;
    draw_card(
        rt,
        pal,
        card_x,
        y,
        card_w,
        card2_h,
        13.0,
        &[row_h, row_h * 2.0, row_h * 2.0 + sub_h],
    );

    // 2.1 Sound feedback
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y,
        row_h,
        RowIcon::Sound,
        loc.row_sound,
        None,
    );
    let p_sound = st.springs.toggles[2].value;
    draw_ios_switch(
        rt,
        pal,
        st,
        ControlId::SoundFeedback,
        card_x + card_w - 14.0,
        y + row_h * 0.5,
        p_sound,
    );

    // 2.2 Auto start
    let y22 = y + row_h;
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y22,
        row_h,
        RowIcon::AutoStart,
        loc.row_autostart,
        None,
    );
    let p_auto = st.springs.toggles[3].value;
    draw_ios_switch(
        rt,
        pal,
        st,
        ControlId::AutoStart,
        card_x + card_w - 14.0,
        y22 + row_h * 0.5,
        p_auto,
    );

    // 2.3 Run as admin
    let y23 = y + row_h * 2.0;
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y23,
        sub_h,
        RowIcon::AdminShield,
        loc.row_admin,
        Some(loc.sub_admin),
    );
    let p_admin = st.springs.toggles[4].value;
    draw_ios_switch(
        rt,
        pal,
        st,
        ControlId::RunAsAdmin,
        card_x + card_w - 14.0,
        y23 + sub_h * 0.5,
        p_admin,
    );

    // 2.4 Unmute on exit
    let y24 = y23 + sub_h;
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y24,
        row_h,
        RowIcon::ExitMic,
        loc.row_unmute_exit,
        None,
    );
    let p_exit = st.springs.toggles[5].value;
    draw_ios_switch(
        rt,
        pal,
        st,
        ControlId::UnmuteOnExit,
        card_x + card_w - 14.0,
        y24 + row_h * 0.5,
        p_exit,
    );
}

unsafe fn paint_appearance_tab(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    pal: &Palette,
    st: &mut SettingsInner,
    lang: Language,
    card_x: f32,
    card_w: f32,
) {
    let loc = strings(lang);

    // 1. Live Interactive Indicator Preview Stage over subtle Apple Aurora backdrop (y = 122..206)
    let stage_y = 122.0f32;
    let stage_h = 84.0f32;
    let stage_rect = D2D_RECT_F {
        left: card_x,
        top: stage_y,
        right: card_x + card_w,
        bottom: stage_y + stage_h,
    };
    st.hits.push(HitRegion {
        id: ControlId::PreviewStage,
        rect: stage_rect,
    });
    let stage_rr = D2D1_ROUNDED_RECT {
        rect: stage_rect,
        radiusX: 14.0,
        radiusY: 14.0,
    };
    let stage_stops = if pal.dark {
        [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(20, 26, 42, 1.0),
            },
            D2D1_GRADIENT_STOP {
                position: 0.55,
                color: rgba(17, 19, 30, 1.0),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(26, 20, 36, 1.0),
            },
        ]
    } else {
        [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(216, 230, 250, 1.0),
            },
            D2D1_GRADIENT_STOP {
                position: 0.55,
                color: rgba(232, 236, 248, 1.0),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(242, 228, 246, 1.0),
            },
        ]
    };
    if let Ok(sc) =
        rt.CreateGradientStopCollection(&stage_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
    {
        let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: D2D_POINT_2F {
                x: stage_rect.left,
                y: stage_rect.top,
            },
            endPoint: D2D_POINT_2F {
                x: stage_rect.right,
                y: stage_rect.bottom,
            },
        };
        if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
            rt.FillRoundedRectangle(&stage_rr, &br);
        }
    }

    // Soft static Aurora ambient orbs inside preview backdrop (clips cleanly inside stage)
    rt.PushAxisAlignedClip(
        &stage_rect,
        windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    );
    let aurora_orbs = if pal.dark {
        [
            (card_x + card_w * 0.25, stage_y + 20.0, 110.0f32, rgba(10, 132, 255, 0.20)),
            (card_x + card_w * 0.78, stage_y + 62.0, 100.0, rgba(191, 90, 242, 0.18)),
        ]
    } else {
        [
            (card_x + card_w * 0.24, stage_y + 18.0, 110.0, rgba(0, 122, 255, 0.14)),
            (card_x + card_w * 0.78, stage_y + 60.0, 105.0, rgba(175, 82, 222, 0.13)),
        ]
    };
    for (ax, ay, ar, col) in aurora_orbs {
        let orb_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: col,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F { a: 0.0, ..col },
            },
        ];
        if let Ok(sc) =
            rt.CreateGradientStopCollection(&orb_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let rp = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: D2D_POINT_2F { x: ax, y: ay },
                gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                radiusX: ar,
                radiusY: ar * 0.65,
            };
            if let Ok(br) = rt.CreateRadialGradientBrush(&rp, None, &sc) {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: ax, y: ay },
                        radiusX: ar,
                        radiusY: ar * 0.65,
                    },
                    &br,
                );
            }
        }
    }
    rt.PopAxisAlignedClip();

    if let Ok(br) = rt.CreateSolidColorBrush(&pal.card_border, None) {
        rt.DrawRoundedRectangle(&stage_rr, &br, 0.9, None);
    }

    // Center the live Apple Liquid Glass indicator inside the preview stage
    let preview_size = match (st.snap.cfg.indicator_style, st.snap.cfg.indicator_size) {
        (IndicatorStyle::Triangle, IndicatorSize::Large) => IndicatorSize::Medium,
        (IndicatorStyle::Orb, IndicatorSize::Large) => IndicatorSize::Medium,
        (_, sz) => sz,
    };
    let (ind_w, ind_h) = overlay::logical_dimensions(st.snap.cfg.indicator_style, preview_size);
    let ox = card_x + (card_w - ind_w) * 0.5;
    let oy = stage_y + (stage_h - 14.0 - ind_h) * 0.5;
    let (preview_level, preview_phase) = if st.snap.muted {
        (0.0, 0.0)
    } else if st.live_level > 0.012 {
        (st.live_level, st.live_wave_phase)
    } else {
        (0.28, 0.9)
    };
    overlay::paint_indicator(
        rt,
        d2d,
        ox,
        oy,
        st.snap.cfg.indicator_style,
        preview_size,
        pal.dark,
        st.snap.muted,
        st.snap.ptt_active,
        st.snap.cfg.indicator_locked,
        preview_level,
        preview_phase,
    );
    if let (Ok(fmt), Ok(br)) = (
        d2d.text_format(
            9.8,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            lang,
        ),
        rt.CreateSolidColorBrush(&pal.text_secondary, None),
    ) {
        draw_text_utf16(
            rt,
            loc.preview_caption,
            &fmt,
            &D2D_RECT_F {
                left: card_x,
                top: stage_y + stage_h - 18.0,
                right: card_x + card_w,
                bottom: stage_y + stage_h - 3.0,
            },
            &br,
        );
    }

    // 2. Floating Indicator Card (y = 212..392)
    let row_h = 38.0f32;
    let sub_h = 44.0f32;
    let mut y = 212.0f32;
    draw_section_header(rt, d2d, pal, lang, card_x + 12.0, y, loc.sec_indicator);
    y += 17.0;
    let card1_h = row_h * 3.0 + sub_h;
    draw_card(
        rt,
        pal,
        card_x,
        y,
        card_w,
        card1_h,
        13.0,
        &[row_h, row_h * 2.0, row_h * 3.0],
    );

    // 2.1 Show indicator
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y,
        row_h,
        RowIcon::Overlay,
        loc.row_show_indicator,
        None,
    );
    let p_show = st.springs.toggles[0].value;
    draw_ios_switch(
        rt,
        pal,
        st,
        ControlId::ShowIndicator,
        card_x + card_w - 14.0,
        y + row_h * 0.5,
        p_show,
    );

    // 2.2 Style (3 Apple styles: Dynamic Island / Liquid Orb / Soft Triangle)
    let y22 = y + row_h;
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y22,
        row_h,
        RowIcon::Style,
        loc.row_indicator_style,
        None,
    );
    let style_pos = st.springs.style.value;
    draw_spring_segmented(
        rt,
        d2d,
        pal,
        st,
        lang,
        D2D_RECT_F {
            left: card_x + card_w - 228.0 - 12.0,
            top: y22 + 5.5,
            right: card_x + card_w - 12.0,
            bottom: y22 + row_h - 5.5,
        },
        style_pos,
        10.9,
        7.5,
        &[
            (
                ControlId::StyleCapsule,
                loc.style_capsule,
                st.snap.cfg.indicator_style == IndicatorStyle::Capsule,
            ),
            (
                ControlId::StyleOrb,
                loc.style_orb,
                st.snap.cfg.indicator_style == IndicatorStyle::Orb,
            ),
            (
                ControlId::StyleTriangle,
                loc.style_triangle,
                st.snap.cfg.indicator_style == IndicatorStyle::Triangle,
            ),
        ],
    );

    // 2.3 Size
    let y23 = y + row_h * 2.0;
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y23,
        row_h,
        RowIcon::Size,
        loc.row_indicator_size,
        None,
    );
    let size_pos = st.springs.size.value;
    draw_spring_segmented(
        rt,
        d2d,
        pal,
        st,
        lang,
        D2D_RECT_F {
            left: card_x + card_w - 150.0 - 12.0,
            top: y23 + 5.5,
            right: card_x + card_w - 12.0,
            bottom: y23 + row_h - 5.5,
        },
        size_pos,
        11.2,
        7.5,
        &[
            (
                ControlId::SizeSmall,
                loc.size_small,
                st.snap.cfg.indicator_size == IndicatorSize::Small,
            ),
            (
                ControlId::SizeMedium,
                loc.size_medium,
                st.snap.cfg.indicator_size == IndicatorSize::Medium,
            ),
            (
                ControlId::SizeLarge,
                loc.size_large,
                st.snap.cfg.indicator_size == IndicatorSize::Large,
            ),
        ],
    );

    // 2.4 Lock click-through
    let y24 = y + row_h * 3.0;
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y24,
        sub_h,
        RowIcon::Lock,
        loc.row_lock_indicator,
        Some(loc.sub_lock_indicator),
    );
    let p_lock = st.springs.toggles[1].value;
    draw_ios_switch(
        rt,
        pal,
        st,
        ControlId::LockIndicator,
        card_x + card_w - 14.0,
        y24 + sub_h * 0.5,
        p_lock,
    );

    // 3. Appearance & Language Card (y = 398..503)
    y += card1_h + 11.0;
    draw_section_header(rt, d2d, pal, lang, card_x + 12.0, y, loc.sec_look);
    y += 17.0;
    let card2_h = row_h * 2.0;
    draw_card(rt, pal, card_x, y, card_w, card2_h, 13.0, &[row_h]);

    // 3.1 Theme
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y,
        row_h,
        RowIcon::Theme,
        loc.row_theme,
        None,
    );
    let theme_pos = st.springs.theme.value;
    draw_spring_segmented(
        rt,
        d2d,
        pal,
        st,
        lang,
        D2D_RECT_F {
            left: card_x + card_w - 204.0 - 12.0,
            top: y + 5.5,
            right: card_x + card_w - 12.0,
            bottom: y + row_h - 5.5,
        },
        theme_pos,
        11.1,
        7.5,
        &[
            (
                ControlId::ThemeAuto,
                loc.theme_auto,
                st.snap.cfg.theme == ThemeMode::Auto,
            ),
            (
                ControlId::ThemeLight,
                loc.theme_light,
                st.snap.cfg.theme == ThemeMode::Light,
            ),
            (
                ControlId::ThemeDark,
                loc.theme_dark,
                st.snap.cfg.theme == ThemeMode::Dark,
            ),
        ],
    );

    // 3.2 Language (Direct 4-language Apple Spring Segmented Switch!)
    let y32 = y + row_h;
    draw_icon_row_label(
        rt,
        d2d,
        pal,
        lang,
        card_x,
        y32,
        row_h,
        RowIcon::Globe,
        loc.row_language,
        None,
    );
    let lang_pos = st.springs.lang.value;
    draw_spring_segmented(
        rt,
        d2d,
        pal,
        st,
        lang,
        D2D_RECT_F {
            left: card_x + card_w - 260.0 - 12.0,
            top: y32 + 5.5,
            right: card_x + card_w - 12.0,
            bottom: y32 + row_h - 5.5,
        },
        lang_pos,
        10.7,
        7.5,
        &[
            (
                ControlId::LangZhHans,
                Language::ZhHans.native_name(),
                lang == Language::ZhHans,
            ),
            (
                ControlId::LangZhHant,
                Language::ZhHant.native_name(),
                lang == Language::ZhHant,
            ),
            (
                ControlId::LangEn,
                Language::En.native_name(),
                lang == Language::En,
            ),
            (
                ControlId::LangJa,
                Language::Ja.native_name(),
                lang == Language::Ja,
            ),
        ],
    );
}

unsafe fn draw_section_header(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    pal: &Palette,
    lang: Language,
    x: f32,
    y: f32,
    title: &str,
) {
    if let (Ok(fmt), Ok(br)) = (
        d2d.text_format(
            10.8,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            lang,
        ),
        rt.CreateSolidColorBrush(&pal.text_secondary, None),
    ) {
        draw_text_utf16(
            rt,
            title,
            &fmt,
            &D2D_RECT_F {
                left: x,
                top: y,
                right: LOGICAL_W - 20.0,
                bottom: y + 15.0,
            },
            &br,
        );
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_card(
    rt: &ID2D1RenderTarget,
    pal: &Palette,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    dividers: &[f32],
) {
    // Soft Apple card elevation shadow (subtle in light mode)
    if !pal.dark {
        if let Ok(sh_br) = rt.CreateSolidColorBrush(&pal.card_shadow, None) {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x,
                        top: y + 1.5,
                        right: x + w,
                        bottom: y + h + 2.0,
                    },
                    radiusX: radius,
                    radiusY: radius,
                },
                &sh_br,
            );
        }
    }

    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        },
        radiusX: radius,
        radiusY: radius,
    };
    if let Ok(br) = rt.CreateSolidColorBrush(&pal.card, None) {
        rt.FillRoundedRectangle(&rr, &br);
    }
    // Hairline card rim (top specular gradient in dark mode for Liquid Glass depth)
    if pal.dark {
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: pal.card_specular,
            },
            D2D1_GRADIENT_STOP {
                position: 0.35,
                color: pal.card_border,
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(255, 255, 255, 0.04),
            },
        ];
        if let Ok(sc) =
            rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        {
            let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x, y },
                endPoint: D2D_POINT_2F { x, y: y + h },
            };
            if let Ok(br) = rt.CreateLinearGradientBrush(&gp, None, &sc) {
                rt.DrawRoundedRectangle(&rr, &br, 0.85, None);
            }
        }
    } else if let Ok(br) = rt.CreateSolidColorBrush(&pal.card_border, None) {
        rt.DrawRoundedRectangle(&rr, &br, 0.75, None);
    }

    // Apple Inset-Grouped 0.5px separator starting at text edge (x + 46px, past the squircle icon)
    if let Ok(div_br) = rt.CreateSolidColorBrush(&pal.divider, None) {
        for &dy in dividers {
            rt.DrawLine(
                D2D_POINT_2F {
                    x: x + 46.0,
                    y: y + dy,
                },
                D2D_POINT_2F {
                    x: x + w - 12.0,
                    y: y + dy,
                },
                &div_br,
                0.65,
                None,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_icon_row_label(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    pal: &Palette,
    lang: Language,
    card_x: f32,
    y: f32,
    h: f32,
    icon: RowIcon,
    label: &str,
    subtitle: Option<&str>,
) {
    draw_row_icon_badge(rt, d2d, card_x + 24.0, y + h * 0.5, icon);

    if let (Ok(fmt), Ok(br)) = (
        d2d.text_format(
            12.4,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            lang,
        ),
        rt.CreateSolidColorBrush(&pal.text_primary, None),
    ) {
        let top = if subtitle.is_some() { y + 5.0 } else { y };
        let bottom = if subtitle.is_some() { y + 23.0 } else { y + h };
        draw_text_utf16(
            rt,
            label,
            &fmt,
            &D2D_RECT_F {
                left: card_x + 46.0,
                top,
                right: card_x + 240.0,
                bottom,
            },
            &br,
        );
    }
    if let Some(sub) = subtitle {
        if let (Ok(fmt), Ok(br)) = (
            d2d.text_format(
                10.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                lang,
            ),
            rt.CreateSolidColorBrush(&pal.text_muted, None),
        ) {
            draw_text_utf16(
                rt,
                sub,
                &fmt,
                &D2D_RECT_F {
                    left: card_x + 46.0,
                    top: y + 22.0,
                    right: card_x + 360.0,
                    bottom: y + h - 4.0,
                },
                &br,
            );
        }
    }
}

/// Apple spring-sliding UISegmentedControl with smooth interpolated thumb & elevation shadow.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_spring_segmented(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    pal: &Palette,
    st: &mut SettingsInner,
    lang: Language,
    rect: D2D_RECT_F,
    thumb_pos: f32,
    font_size: f32,
    radius: f32,
    items: &[(ControlId, &str, bool)],
) {
    if let Ok(br) = rt.CreateSolidColorBrush(&pal.segment_bg, None) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect,
                radiusX: radius,
                radiusY: radius,
            },
            &br,
        );
    }

    let count = items.len().max(1) as f32;
    let pad = 2.0f32;
    let inner_w = (rect.right - rect.left) - pad * 2.0;
    let seg_w = inner_w / count;

    // Register hit regions & subtle hover pill for inactive segments
    for (i, (id, _, active)) in items.iter().enumerate() {
        let sr = D2D_RECT_F {
            left: rect.left + pad + seg_w * i as f32,
            top: rect.top + pad,
            right: rect.left + pad + seg_w * (i + 1) as f32,
            bottom: rect.bottom - pad,
        };
        st.hits.push(HitRegion {
            id: id.clone(),
            rect: sr,
        });
        if !*active && st.hovered.as_ref() == Some(id) {
            if let Ok(br) = rt.CreateSolidColorBrush(&pal.control_hover, None) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: sr,
                        radiusX: (radius - 2.0).max(4.0),
                        radiusY: (radius - 2.0).max(4.0),
                    },
                    &br,
                );
            }
        }
    }

    // Spring-animated sliding active thumb
    let clamped = thumb_pos.clamp(0.0, count - 1.0);
    let thumb_rect = D2D_RECT_F {
        left: rect.left + pad + seg_w * clamped,
        top: rect.top + pad,
        right: rect.left + pad + seg_w * (clamped + 1.0),
        bottom: rect.bottom - pad,
    };
    let thumb_r = (radius - 2.0).max(4.0);

    // Subtle thumb drop shadow
    if let Ok(sh_br) = rt.CreateSolidColorBrush(&pal.segment_shadow, None) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: thumb_rect.left,
                    top: thumb_rect.top + 1.0,
                    right: thumb_rect.right,
                    bottom: thumb_rect.bottom + 1.5,
                },
                radiusX: thumb_r,
                radiusY: thumb_r,
            },
            &sh_br,
        );
    }
    if let Ok(br) = rt.CreateSolidColorBrush(&pal.segment_active, None) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: thumb_rect,
                radiusX: thumb_r,
                radiusY: thumb_r,
            },
            &br,
        );
    }
    if pal.dark {
        if let Ok(br) = rt.CreateSolidColorBrush(&rgba(255, 255, 255, 0.11), None) {
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: thumb_rect,
                    radiusX: thumb_r,
                    radiusY: thumb_r,
                },
                &br,
                0.7,
                None,
            );
        }
    }

    // Draw segment labels on top
    for (i, (_, label, active)) in items.iter().enumerate() {
        let sr = D2D_RECT_F {
            left: rect.left + pad + seg_w * i as f32,
            top: rect.top + pad,
            right: rect.left + pad + seg_w * (i + 1) as f32,
            bottom: rect.bottom - pad,
        };
        let txt_col = if *active {
            pal.text_primary
        } else {
            pal.text_secondary
        };
        let weight = if *active {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        if let (Ok(fmt), Ok(br)) = (
            d2d.text_format(font_size, weight, DWRITE_TEXT_ALIGNMENT_CENTER, lang),
            rt.CreateSolidColorBrush(&txt_col, None),
        ) {
            draw_text_utf16(rt, label, &fmt, &sr, &br);
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_hotkey_pill(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    pal: &Palette,
    st: &mut SettingsInner,
    lang: Language,
    id: ControlId,
    rect: D2D_RECT_F,
    display: &str,
    recording: bool,
) {
    st.hits.push(HitRegion {
        id: id.clone(),
        rect,
    });
    let pressed = st.pressed.as_ref() == Some(&id);
    let hovered = st.hovered.as_ref() == Some(&id);
    let prev_xf = push_centered_scale(rt, &rect, if pressed { 0.96 } else { 1.0 });

    let pulse = if recording {
        0.5 + 0.5 * st.springs.pulse_phase.sin()
    } else {
        0.0
    };
    let bg = if recording {
        D2D1_COLOR_F {
            a: pal.accent_soft.a + 0.08 * pulse,
            ..pal.accent
        }
    } else if hovered {
        pal.control_hover
    } else {
        pal.control_bg
    };
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: 7.5,
        radiusY: 7.5,
    };
    if let Ok(br) = rt.CreateSolidColorBrush(&bg, None) {
        rt.FillRoundedRectangle(&rr, &br);
    }
    let border = if recording {
        D2D1_COLOR_F {
            a: 0.65 + 0.35 * pulse,
            ..pal.accent
        }
    } else {
        pal.card_border
    };
    if let Ok(br) = rt.CreateSolidColorBrush(&border, None) {
        rt.DrawRoundedRectangle(&rr, &br, if recording { 1.5 } else { 0.75 }, None);
    }

    let loc = strings(lang);
    let text = if recording { loc.hk_recording } else { display };
    let txt_col = if recording {
        pal.accent
    } else {
        pal.text_primary
    };
    if let (Ok(fmt), Ok(br)) = (
        d2d.text_format(
            if recording { 10.4 } else { 11.4 },
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            lang,
        ),
        rt.CreateSolidColorBrush(&txt_col, None),
    ) {
        draw_text_utf16(rt, text, &fmt, &rect, &br);
    }
    rt.SetTransform(&prev_xf);
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_dropdown_pill(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    pal: &Palette,
    st: &mut SettingsInner,
    lang: Language,
    id: ControlId,
    rect: D2D_RECT_F,
    label: &str,
) {
    st.hits.push(HitRegion {
        id: id.clone(),
        rect,
    });
    let pressed = st.pressed.as_ref() == Some(&id);
    let hovered = st.hovered.as_ref() == Some(&id);
    let prev_xf = push_centered_scale(rt, &rect, if pressed { 0.97 } else { 1.0 });

    let bg = if hovered {
        pal.control_hover
    } else {
        pal.control_bg
    };
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: 7.5,
        radiusY: 7.5,
    };
    if let Ok(br) = rt.CreateSolidColorBrush(&bg, None) {
        rt.FillRoundedRectangle(&rr, &br);
    }
    if let Ok(br) = rt.CreateSolidColorBrush(&pal.card_border, None) {
        rt.DrawRoundedRectangle(&rr, &br, 0.75, None);
    }
    if let (Ok(fmt), Ok(br)) = (
        d2d.text_format(
            11.3,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            lang,
        ),
        rt.CreateSolidColorBrush(&pal.text_primary, None),
    ) {
        draw_text_utf16(
            rt,
            label,
            &fmt,
            &D2D_RECT_F {
                left: rect.left + 10.0,
                top: rect.top,
                right: rect.right - 22.0,
                bottom: rect.bottom,
            },
            &br,
        );
    }
    // Crisp vector up/down macOS PopUpButton chevron
    if let Ok(br) = rt.CreateSolidColorBrush(&pal.text_secondary, None) {
        let cx = rect.right - 12.0;
        let cy = (rect.top + rect.bottom) * 0.5;
        let s = &d2d.round_stroke;
        rt.DrawLine(
            D2D_POINT_2F { x: cx - 3.2, y: cy - 1.6 },
            D2D_POINT_2F { x: cx, y: cy - 4.4 },
            &br,
            1.35,
            s,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx, y: cy - 4.4 },
            D2D_POINT_2F { x: cx + 3.2, y: cy - 1.6 },
            &br,
            1.35,
            s,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx - 3.2, y: cy + 1.6 },
            D2D_POINT_2F { x: cx, y: cy + 4.4 },
            &br,
            1.35,
            s,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx, y: cy + 4.4 },
            D2D_POINT_2F { x: cx + 3.2, y: cy + 1.6 },
            &br,
            1.35,
            s,
        );
    }
    rt.SetTransform(&prev_xf);
}

/// Authentic iOS `UISwitch` with smooth spring glide, track color cross-fade,
/// subtle drop shadow on the thumb, and tactile horizontal knob stretch on pointer-down!
unsafe fn draw_ios_switch(
    rt: &ID2D1RenderTarget,
    pal: &Palette,
    st: &mut SettingsInner,
    id: ControlId,
    right_x: f32,
    center_y: f32,
    progress: f32,
) {
    let w = 40.0f32;
    let h = 23.0f32;
    let rect = D2D_RECT_F {
        left: right_x - w,
        top: center_y - h * 0.5,
        right: right_x,
        bottom: center_y + h * 0.5,
    };
    st.hits.push(HitRegion {
        id: id.clone(),
        rect: D2D_RECT_F {
            left: rect.left - 5.0,
            top: rect.top - 5.0,
            right: rect.right + 5.0,
            bottom: rect.bottom + 5.0,
        },
    });

    let p = progress.clamp(0.0, 1.0);
    let pressed = st.pressed.as_ref() == Some(&id);
    let track_col = lerp_color(pal.toggle_off, pal.active_green, p);
    if let Ok(br) = rt.CreateSolidColorBrush(&track_col, None) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect,
                radiusX: h * 0.5,
                radiusY: h * 0.5,
            },
            &br,
        );
    }

    // UISwitch signature: knob widens slightly on press!
    let pad = 2.0f32;
    let knob_d = h - pad * 2.0;
    let knob_w = if pressed { knob_d + 4.0 } else { knob_d };
    let travel = (w - pad * 2.0) - knob_w;
    let kx = rect.left + pad + travel * p;
    let ky = rect.top + pad;

    // Soft ambient shadow under the white knob
    if let Ok(sh_br) = rt.CreateSolidColorBrush(&rgba(0, 0, 0, 0.18), None) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: kx,
                    top: ky + 1.0,
                    right: kx + knob_w,
                    bottom: ky + knob_d + 1.3,
                },
                radiusX: knob_d * 0.5,
                radiusY: knob_d * 0.5,
            },
            &sh_br,
        );
    }
    if let Ok(br) = rt.CreateSolidColorBrush(&pal.white, None) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: kx,
                    top: ky,
                    right: kx + knob_w,
                    bottom: ky + knob_d,
                },
                radiusX: knob_d * 0.5,
                radiusY: knob_d * 0.5,
            },
            &br,
        );
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_button(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    pal: &Palette,
    st: &mut SettingsInner,
    lang: Language,
    id: ControlId,
    rect: D2D_RECT_F,
    label: &str,
    primary: bool,
) {
    st.hits.push(HitRegion {
        id: id.clone(),
        rect,
    });
    let pressed = st.pressed.as_ref() == Some(&id);
    let hovered = st.hovered.as_ref() == Some(&id);
    let prev_xf = push_centered_scale(rt, &rect, if pressed { 0.955 } else { 1.0 });

    let bg = if primary {
        if hovered {
            D2D1_COLOR_F {
                a: 0.88,
                ..pal.accent
            }
        } else {
            pal.accent
        }
    } else if hovered {
        pal.control_hover
    } else {
        pal.control_bg
    };
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: 8.0,
        radiusY: 8.0,
    };
    if let Ok(br) = rt.CreateSolidColorBrush(&bg, None) {
        rt.FillRoundedRectangle(&rr, &br);
    }
    if !primary {
        if let Ok(br) = rt.CreateSolidColorBrush(&pal.card_border, None) {
            rt.DrawRoundedRectangle(&rr, &br, 0.75, None);
        }
    }
    let txt_col = if primary { pal.white } else { pal.text_primary };
    if let (Ok(fmt), Ok(br)) = (
        d2d.text_format(
            11.8,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            lang,
        ),
        rt.CreateSolidColorBrush(&txt_col, None),
    ) {
        draw_text_utf16(rt, label, &fmt, &rect, &br);
    }
    rt.SetTransform(&prev_xf);
}

fn hit_test(hits: &[HitRegion], lx: f32, ly: f32) -> Option<ControlId> {
    for h in hits.iter().rev() {
        if lx >= h.rect.left && lx <= h.rect.right && ly >= h.rect.top && ly <= h.rect.bottom {
            return Some(h.id.clone());
        }
    }
    None
}

fn show_device_dropdown_popup(
    hwnd: HWND,
    dpi: f32,
    lang: Language,
    current_target: &str,
    devices: &[CaptureDeviceInfo],
    pill_rect: D2D_RECT_F,
) -> Option<String> {
    let loc = strings(lang);
    let scale = dpi / 96.0;
    let mut pt = POINT {
        x: (pill_rect.left * scale) as i32,
        y: (pill_rect.bottom * scale) as i32 + 2,
    };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut pt);
        let Ok(menu) = CreatePopupMenu() else {
            return None;
        };

        let def_flag = if current_target == "default" {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING | MF_UNCHECKED
        };
        let all_flag = if current_target == "all" {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING | MF_UNCHECKED
        };
        let t_def = to_wide_null(loc.dev_default_menu);
        let t_all = to_wide_null(loc.dev_all);
        let _ = AppendMenuW(menu, def_flag, 1, pcwstr(&t_def));
        let _ = AppendMenuW(menu, all_flag, 2, pcwstr(&t_all));

        if !devices.is_empty() {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            for (i, dev) in devices.iter().enumerate() {
                let flag = if current_target == dev.id {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING | MF_UNCHECKED
                };
                let w_name = to_wide_null(&dev.name);
                let _ = AppendMenuW(menu, flag, 100 + i, pcwstr(&w_name));
            }
        }

        let cmd = TrackPopupMenuEx(
            menu,
            (TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        )
        .0 as usize;
        let _ = DestroyMenu(menu);

        match cmd {
            1 => Some("default".into()),
            2 => Some("all".into()),
            n if n >= 100 => devices.get(n - 100).map(|d| d.id.clone()),
            _ => None,
        }
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn client_logical_pos(lparam: LPARAM, dpi: f32) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    let scale = dpi / 96.0;
    (x / scale, y / scale)
}

unsafe extern "system" fn settings_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<SettingsInner>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let cell = &*ptr;

    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            if let Ok(mut st) = cell.try_borrow_mut() {
                paint_settings(&mut st);
            }
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ANIM_ID {
                let need_redraw = if let Ok(mut st) = cell.try_borrow_mut() {
                    let now = Instant::now();
                    let dt = now.duration_since(st.last_anim_tick).as_secs_f32();
                    st.last_anim_tick = now;
                    let reduced = prefers_reduced_motion();
                    let pulsing = st.snap.recording.is_some();
                    let still_running = st.springs.step_all(dt, reduced, pulsing);
                    if !still_running {
                        stop_anim_timer(&mut st);
                    }
                    true
                } else {
                    false
                };
                if need_redraw {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                return LRESULT(0);
            }
        }
        WM_MOUSEMOVE => {
            let changed = if let Ok(mut st) = cell.try_borrow_mut() {
                if !st.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    st.tracking_mouse = true;
                }
                let (lx, ly) = client_logical_pos(lparam, st.dpi);
                let next = hit_test(&st.hits, lx, ly);
                let diff = next != st.hovered;
                st.hovered = next;
                diff
            } else {
                false
            };
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            let redraw = if let Ok(mut st) = cell.try_borrow_mut() {
                st.tracking_mouse = false;
                if st.hovered.is_some() || st.pressed.is_some() {
                    st.hovered = None;
                    st.pressed = None;
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if redraw {
                let _ = InvalidateRect(hwnd, None, false);
            }
            return LRESULT(0);
        }
        WM_SETCURSOR => {
            let has_hover = cell
                .try_borrow()
                .map(|s| s.hovered.is_some())
                .unwrap_or(false);
            if (lparam.0 & 0xFFFF) as u32 == 1 {
                let cursor = if has_hover { IDC_HAND } else { IDC_ARROW };
                if let Ok(c) = LoadCursorW(None, cursor) {
                    SetCursor(c);
                }
                return LRESULT(1);
            }
        }
        WM_LBUTTONDOWN => {
            // Apple Rule #1: Respond instantaneously on pointer-down (tactile press scale!)
            let redraw = if let Ok(mut st) = cell.try_borrow_mut() {
                let (lx, ly) = client_logical_pos(lparam, st.dpi);
                let hit = hit_test(&st.hits, lx, ly);
                let diff = hit != st.pressed;
                st.pressed = hit;
                diff
            } else {
                false
            };
            if redraw {
                let _ = InvalidateRect(hwnd, None, false);
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let mut open_dropdown: Option<(
                f32,
                Language,
                String,
                Vec<CaptureDeviceInfo>,
                D2D_RECT_F,
            )> = None;
            let mut should_hide = false;
            let mut need_redraw = false;

            if let Ok(mut st) = cell.try_borrow_mut() {
                let (lx, ly) = client_logical_pos(lparam, st.dpi);
                let target = hit_test(&st.hits, lx, ly);
                let clicked = if target.is_some() && target == st.pressed {
                    target
                } else {
                    None
                };
                if st.pressed.is_some() {
                    st.pressed = None;
                    need_redraw = true;
                }

                if let Some(id) = clicked {
                    match id {
                        ControlId::StatusPill | ControlId::PreviewStage => {
                            push_action(&mut st, SettingsAction::ToggleMic)
                        }
                        ControlId::TabControl => {
                            if st.active_tab != SettingsTab::Control {
                                st.active_tab = SettingsTab::Control;
                                let reduced = prefers_reduced_motion();
                                st.springs.tab.set_target(0.0, reduced);
                                sync_anim_timer(&mut st);
                                push_action(&mut st, SettingsAction::TabChanged);
                                need_redraw = true;
                            }
                        }
                        ControlId::TabAppearance => {
                            if st.active_tab != SettingsTab::Appearance {
                                st.active_tab = SettingsTab::Appearance;
                                let reduced = prefers_reduced_motion();
                                st.springs.tab.set_target(1.0, reduced);
                                sync_anim_timer(&mut st);
                                push_action(&mut st, SettingsAction::TabChanged);
                                need_redraw = true;
                            }
                        }
                        ControlId::ModeToggle => {
                            push_action(&mut st, SettingsAction::SetMode(WorkMode::Toggle))
                        }
                        ControlId::ModePtt => {
                            push_action(&mut st, SettingsAction::SetMode(WorkMode::Ptt))
                        }
                        ControlId::RecordToggleHk => {
                            if st.snap.recording == Some(RecordTarget::Toggle) {
                                push_action(&mut st, SettingsAction::CancelRecord);
                            } else {
                                push_action(
                                    &mut st,
                                    SettingsAction::StartRecord(RecordTarget::Toggle),
                                );
                            }
                        }
                        ControlId::RecordPttHk => {
                            if st.snap.recording == Some(RecordTarget::Ptt) {
                                push_action(&mut st, SettingsAction::CancelRecord);
                            } else {
                                push_action(
                                    &mut st,
                                    SettingsAction::StartRecord(RecordTarget::Ptt),
                                );
                            }
                        }
                        ControlId::DeviceDropdown => {
                            if let Some(hr) = st
                                .hits
                                .iter()
                                .find(|h| h.id == ControlId::DeviceDropdown)
                                .cloned()
                            {
                                open_dropdown = Some((
                                    st.dpi,
                                    st.snap.cfg.language,
                                    st.snap.cfg.device_target.clone(),
                                    st.snap.devices.clone(),
                                    hr.rect,
                                ));
                            }
                        }
                        ControlId::ShowIndicator => {
                            let next = !st.snap.cfg.show_indicator;
                            push_action(&mut st, SettingsAction::SetShowIndicator(next));
                        }
                        ControlId::StyleCapsule => push_action(
                            &mut st,
                            SettingsAction::SetIndicatorStyle(IndicatorStyle::Capsule),
                        ),
                        ControlId::StyleOrb => push_action(
                            &mut st,
                            SettingsAction::SetIndicatorStyle(IndicatorStyle::Orb),
                        ),
                        ControlId::StyleTriangle => push_action(
                            &mut st,
                            SettingsAction::SetIndicatorStyle(IndicatorStyle::Triangle),
                        ),
                        ControlId::SizeSmall => push_action(
                            &mut st,
                            SettingsAction::SetIndicatorSize(IndicatorSize::Small),
                        ),
                        ControlId::SizeMedium => push_action(
                            &mut st,
                            SettingsAction::SetIndicatorSize(IndicatorSize::Medium),
                        ),
                        ControlId::SizeLarge => push_action(
                            &mut st,
                            SettingsAction::SetIndicatorSize(IndicatorSize::Large),
                        ),
                        ControlId::LockIndicator => {
                            let next = !st.snap.cfg.indicator_locked;
                            push_action(&mut st, SettingsAction::SetIndicatorLocked(next));
                        }
                        ControlId::SoundFeedback => {
                            let next = !st.snap.cfg.sound_feedback;
                            push_action(&mut st, SettingsAction::SetSoundFeedback(next));
                        }
                        ControlId::ThemeAuto => {
                            push_action(&mut st, SettingsAction::SetTheme(ThemeMode::Auto))
                        }
                        ControlId::ThemeLight => {
                            push_action(&mut st, SettingsAction::SetTheme(ThemeMode::Light))
                        }
                        ControlId::ThemeDark => {
                            push_action(&mut st, SettingsAction::SetTheme(ThemeMode::Dark))
                        }
                        ControlId::LangZhHans => {
                            push_action(&mut st, SettingsAction::SetLanguage(Language::ZhHans))
                        }
                        ControlId::LangZhHant => {
                            push_action(&mut st, SettingsAction::SetLanguage(Language::ZhHant))
                        }
                        ControlId::LangEn => {
                            push_action(&mut st, SettingsAction::SetLanguage(Language::En))
                        }
                        ControlId::LangJa => {
                            push_action(&mut st, SettingsAction::SetLanguage(Language::Ja))
                        }
                        ControlId::AutoStart => {
                            let next = !st.snap.cfg.auto_start;
                            push_action(&mut st, SettingsAction::SetAutoStart(next));
                        }
                        ControlId::RunAsAdmin => {
                            let next = !st.snap.cfg.run_as_admin;
                            push_action(&mut st, SettingsAction::SetRunAsAdmin(next));
                        }
                        ControlId::UnmuteOnExit => {
                            let next = !st.snap.cfg.unmute_on_exit;
                            push_action(&mut st, SettingsAction::SetUnmuteOnExit(next));
                        }
                        ControlId::ResetDefaults => {
                            push_action(&mut st, SettingsAction::ResetDefaults)
                        }
                        ControlId::CloseBtn => {
                            st.visible = false;
                            stop_anim_timer(&mut st);
                            st.rt = None;
                            should_hide = true;
                            push_action(&mut st, SettingsAction::Closed);
                        }
                    }
                } else if st.snap.recording.is_some() {
                    push_action(&mut st, SettingsAction::CancelRecord);
                }
            }

            if should_hide {
                let _ = ShowWindow(hwnd, SW_HIDE);
            } else if need_redraw {
                let _ = InvalidateRect(hwnd, None, false);
            }
            if let Some((dpi, lang, cur_target, devices, pill_rect)) = open_dropdown {
                if let Some(chosen) =
                    show_device_dropdown_popup(hwnd, dpi, lang, &cur_target, &devices, pill_rect)
                {
                    if let Ok(mut st) = cell.try_borrow_mut() {
                        push_action(&mut st, SettingsAction::SetDevice(chosen));
                    }
                }
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                let should_hide = if let Ok(mut st) = cell.try_borrow_mut() {
                    if st.snap.recording.is_some() {
                        push_action(&mut st, SettingsAction::CancelRecord);
                        false
                    } else {
                        st.visible = false;
                        stop_anim_timer(&mut st);
                        st.rt = None;
                        push_action(&mut st, SettingsAction::Closed);
                        true
                    }
                } else {
                    false
                };
                if should_hide {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                return LRESULT(0);
            }
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as f32;
            if let Ok(mut st) = cell.try_borrow_mut() {
                st.dpi = new_dpi.max(96.0);
                st.rt = None;
            }
            let suggested = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER,
            );
            let _ = InvalidateRect(hwnd, None, false);
            return LRESULT(0);
        }
        WM_CLOSE => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                st.visible = false;
                stop_anim_timer(&mut st);
                st.rt = None;
                push_action(&mut st, SettingsAction::Closed);
            }
            let _ = ShowWindow(hwnd, SW_HIDE);
            return LRESULT(0);
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}
