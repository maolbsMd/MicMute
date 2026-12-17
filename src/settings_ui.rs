use crate::audio::CaptureDeviceInfo;
use crate::config::{
    AppConfig, HotkeyBinding, IndicatorSize, IndicatorStyle, ThemeMode, WorkMode, APP_VERSION,
};
use crate::d2d::{draw_mic_glyph, draw_text_utf16, pcwstr, to_wide_null, D2DContext};
use crate::input::RecordTarget;
use crate::theme::{apply_window_theme, palette, resolve_dark, rgba, Palette};
use std::cell::RefCell;
use std::rc::Rc;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1HwndRenderTarget, ID2D1RenderTarget, D2D1_ELLIPSE, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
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
    GetClientRect, GetCursorPos, GetWindowLongPtrW, IsIconic, LoadCursorW, PostMessageW,
    RegisterClassExW, SendMessageW, SetCursor, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TrackPopupMenuEx, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON,
    HWND_NOTOPMOST, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_HAND, MF_CHECKED,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_RESTORE, SW_SHOWNORMAL, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, WM_APP, WM_CLOSE,
    WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_PAINT, WM_SETCURSOR, WM_SETICON, WNDCLASSEXW, WS_CAPTION, WS_EX_APPWINDOW, WS_MINIMIZEBOX,
    WS_OVERLAPPED, WS_SYSMENU,
};

const WM_MOUSELEAVE: u32 = 0x02A3;

pub const WM_APP_SETTINGS_ACTION: u32 = WM_APP + 40;

const SETTINGS_CLASS: PCWSTR = w!("MicMuteV3SettingsClass");
const LOGICAL_W: f32 = 468.0;
const LOGICAL_H: f32 = 650.0;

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
    SetAutoStart(bool),
    SetRunAsAdmin(bool),
    SetUnmuteOnExit(bool),
    ResetDefaults,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ControlId {
    StatusPill,
    ModeToggle,
    ModePtt,
    RecordToggleHk,
    RecordPttHk,
    DeviceDropdown,
    ShowIndicator,
    StyleCapsule,
    StyleTriangle,
    SizeSmall,
    SizeMedium,
    SizeLarge,
    LockIndicator,
    SoundFeedback,
    ThemeAuto,
    ThemeLight,
    ThemeDark,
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

struct SettingsInner {
    host_hwnd: HWND,
    hwnd: HWND,
    d2d: Rc<D2DContext>,
    rt: Option<ID2D1HwndRenderTarget>,
    dpi: f32,
    snap: SettingsSnapshot,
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

            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                SETTINGS_CLASS,
                w!("MicMute 設定"),
                style,
                100,
                100,
                480,
                660,
                None,
                None,
                hinst,
                None,
            )?;

            if !icon.is_invalid() {
                SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(icon.0 as isize));
                SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(icon.0 as isize));
            }

            let dpi = (GetDpiForWindow(hwnd).max(96)) as f32;
            let dark = resolve_dark(snap.cfg.theme);
            apply_window_theme(hwnd, dark);

            let inner = Rc::new(RefCell::new(SettingsInner {
                host_hwnd,
                hwnd,
                d2d,
                rt: None,
                dpi,
                snap,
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
        let (hwnd, dark, should_center, dpi) = {
            let mut st = self.inner.borrow_mut();
            let dark = resolve_dark(snap.cfg.theme);
            st.snap = snap;
            st.hovered = None;
            st.pressed = None;
            let was_visible = st.visible;
            st.visible = true;
            (st.hwnd, dark, !was_visible, st.dpi)
        };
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
            // Brief topmost pulse guarantees foreground visibility when opened from tray/Start Menu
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
            // Free GPU/D2D backbuffer immediately while Settings is hidden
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

    pub fn update(&self, snap: SettingsSnapshot) {
        let hwnd = {
            let mut st = self.inner.borrow_mut();
            let dark = resolve_dark(snap.cfg.theme);
            st.snap = snap;
            apply_window_theme(st.hwnd, dark);
            if !st.visible {
                return;
            }
            st.hwnd
        };
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    }

    pub fn take_actions(&self) -> Vec<SettingsAction> {
        std::mem::take(&mut self.inner.borrow_mut().pending_actions)
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        let hwnd = self.inner.borrow().hwnd;
        unsafe {
            let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if ptr != 0 {
                let _ = Rc::from_raw(ptr as *const RefCell<SettingsInner>);
            }
            let _ = DestroyWindow(hwnd);
        }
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
        // Header
        // -------------------------------------------------------------------
        let status_color = if st.snap.muted {
            pal.mute_red
        } else if st.snap.ptt_active {
            pal.ptt_amber
        } else {
            pal.active_green
        };

        // App emblem disc
        if let Ok(br) = rt.CreateSolidColorBrush(&status_color, None) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: pad + 16.0, y: 30.0 },
                    radiusX: 16.0,
                    radiusY: 16.0,
                },
                &br,
            );
        }
        draw_mic_glyph(
            &rt,
            &d2d.d2d,
            &d2d.round_stroke,
            pad + 16.0,
            30.0,
            18.5,
            pal.white,
            st.snap.muted,
        );

        if let (Ok(f_title), Ok(br_pri)) = (
            d2d.text_format(17.5, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING),
            rt.CreateSolidColorBrush(&pal.text_primary, None),
        ) {
            draw_text_utf16(
                &rt,
                "MicMute",
                &f_title,
                &D2D_RECT_F {
                    left: pad + 42.0,
                    top: 12.0,
                    right: 220.0,
                    bottom: 33.0,
                },
                &br_pri,
            );
        }
        if let (Ok(f_sub), Ok(br_mut)) = (
            d2d.text_format(10.8, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING),
            rt.CreateSolidColorBrush(&pal.text_muted, None),
        ) {
            draw_text_utf16(
                &rt,
                &format!("v{APP_VERSION} · Rust Native"),
                &f_sub,
                &D2D_RECT_F {
                    left: pad + 42.0,
                    top: 32.0,
                    right: 240.0,
                    bottom: 47.0,
                },
                &br_mut,
            );
        }

        // Clickable live status pill in header right
        let pill_rect = D2D_RECT_F {
            left: LOGICAL_W - pad - 106.0,
            top: 16.0,
            right: LOGICAL_W - pad,
            bottom: 44.0,
        };
        st.hits.push(HitRegion {
            id: ControlId::StatusPill,
            rect: pill_rect,
        });
        let pill_hover = st.hovered == Some(ControlId::StatusPill);
        let pill_bg = D2D1_COLOR_F {
            a: if pill_hover { 0.24 } else { 0.15 },
            ..status_color
        };
        if let Ok(br) = rt.CreateSolidColorBrush(&pill_bg, None) {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: pill_rect,
                    radiusX: 14.0,
                    radiusY: 14.0,
                },
                &br,
            );
        }
        if let Ok(br) = rt.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                a: 0.45,
                ..status_color
            },
            None,
        ) {
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: pill_rect,
                    radiusX: 14.0,
                    radiusY: 14.0,
                },
                &br,
                1.0,
                None,
            );
        }
        if let Ok(br) = rt.CreateSolidColorBrush(&status_color, None) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: pill_rect.left + 15.0,
                        y: (pill_rect.top + pill_rect.bottom) * 0.5,
                    },
                    radiusX: 4.0,
                    radiusY: 4.0,
                },
                &br,
            );
        }
        let status_txt = if st.snap.muted {
            "已靜音"
        } else if st.snap.ptt_active {
            "說話中"
        } else {
            "已開啟"
        };
        if let (Ok(fmt), Ok(br)) = (
            d2d.text_format(12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER),
            rt.CreateSolidColorBrush(&status_color, None),
        ) {
            draw_text_utf16(
                &rt,
                status_txt,
                &fmt,
                &D2D_RECT_F {
                    left: pill_rect.left + 20.0,
                    top: pill_rect.top,
                    right: pill_rect.right - 6.0,
                    bottom: pill_rect.bottom,
                },
                &br,
            );
        }

        // -------------------------------------------------------------------
        // Section 1: 控制與快捷鍵
        // -------------------------------------------------------------------
        let mut y = 56.0f32;
        draw_section_header(&rt, &d2d, &pal, card_x + 6.0, y, "控制與快捷鍵");
        y += 18.0;
        let row_h = 35.0f32;
        let card1_h = row_h * 4.0;
        draw_card(&rt, &pal, card_x, y, card_w, card1_h, &[row_h, row_h * 2.0, row_h * 3.0]);

        // Row 1.1: Mode
        draw_row_label(&rt, &d2d, &pal, card_x, y, row_h, "工作模式", None);
        draw_segmented(
            &rt,
            &d2d,
            &pal,
            st,
            D2D_RECT_F {
                left: card_x + card_w - 186.0 - 12.0,
                top: y + 5.0,
                right: card_x + card_w - 12.0,
                bottom: y + row_h - 5.0,
            },
            &[
                (ControlId::ModeToggle, "切換靜音", st.snap.cfg.mode == WorkMode::Toggle),
                (ControlId::ModePtt, "按住說話", st.snap.cfg.mode == WorkMode::Ptt),
            ],
        );

        // Row 1.2: Toggle Hotkey Recorder
        let y12 = y + row_h;
        draw_row_label(&rt, &d2d, &pal, card_x, y12, row_h, "切換快捷鍵", None);
        let tog_display = HotkeyBinding::parse(&st.snap.cfg.toggle_hotkey)
            .map(|h| h.to_display_string())
            .unwrap_or_else(|| "未設定".into());
        draw_hotkey_pill(
            &rt,
            &d2d,
            &pal,
            st,
            ControlId::RecordToggleHk,
            D2D_RECT_F {
                left: card_x + card_w - 186.0 - 12.0,
                top: y12 + 5.0,
                right: card_x + card_w - 12.0,
                bottom: y12 + row_h - 5.0,
            },
            &tog_display,
            st.snap.recording == Some(RecordTarget::Toggle),
        );

        // Row 1.3: PTT Hotkey Recorder
        let y13 = y + row_h * 2.0;
        draw_row_label(&rt, &d2d, &pal, card_x, y13, row_h, "按住說話鍵", None);
        let ptt_display = HotkeyBinding::parse(&st.snap.cfg.ptt_hotkey)
            .map(|h| h.to_display_string())
            .unwrap_or_else(|| "未設定".into());
        draw_hotkey_pill(
            &rt,
            &d2d,
            &pal,
            st,
            ControlId::RecordPttHk,
            D2D_RECT_F {
                left: card_x + card_w - 186.0 - 12.0,
                top: y13 + 5.0,
                right: card_x + card_w - 12.0,
                bottom: y13 + row_h - 5.0,
            },
            &ptt_display,
            st.snap.recording == Some(RecordTarget::Ptt),
        );

        // Row 1.4: Microphone Device Selector
        let y14 = y + row_h * 3.0;
        draw_row_label(&rt, &d2d, &pal, card_x, y14, row_h, "控制設備", None);
        let dev_rect = D2D_RECT_F {
            left: card_x + card_w - 236.0 - 12.0,
            top: y14 + 5.0,
            right: card_x + card_w - 12.0,
            bottom: y14 + row_h - 5.0,
        };
        let dev_label = truncate_chars(&st.snap.device_display, 24);
        draw_dropdown_pill(&rt, &d2d, &pal, st, ControlId::DeviceDropdown, dev_rect, &dev_label);

        // -------------------------------------------------------------------
        // Section 2: 浮動指示器
        // -------------------------------------------------------------------
        y += card1_h + 10.0;
        draw_section_header(&rt, &d2d, &pal, card_x + 6.0, y, "浮動指示器");
        y += 18.0;
        let sub_row_h = 40.0f32;
        let card2_h = row_h * 3.0 + sub_row_h;
        draw_card(&rt, &pal, card_x, y, card_w, card2_h, &[row_h, row_h * 2.0, row_h * 3.0]);

        // Row 2.1: Show indicator
        draw_row_label(&rt, &d2d, &pal, card_x, y, row_h, "顯示浮動指示器", None);
        draw_toggle(
            &rt,
            &pal,
            st,
            ControlId::ShowIndicator,
            card_x + card_w - 12.0,
            y + row_h * 0.5,
            st.snap.cfg.show_indicator,
        );

        // Row 2.2: Style
        let y22 = y + row_h;
        draw_row_label(&rt, &d2d, &pal, card_x, y22, row_h, "指示器樣式", None);
        draw_segmented(
            &rt,
            &d2d,
            &pal,
            st,
            D2D_RECT_F {
                left: card_x + card_w - 172.0 - 12.0,
                top: y22 + 5.0,
                right: card_x + card_w - 12.0,
                bottom: y22 + row_h - 5.0,
            },
            &[
                (
                    ControlId::StyleCapsule,
                    "圓角膠囊",
                    st.snap.cfg.indicator_style == IndicatorStyle::Capsule,
                ),
                (
                    ControlId::StyleTriangle,
                    "三角形",
                    st.snap.cfg.indicator_style == IndicatorStyle::Triangle,
                ),
            ],
        );

        // Row 2.3: Size
        let y23 = y + row_h * 2.0;
        draw_row_label(&rt, &d2d, &pal, card_x, y23, row_h, "指示器大小", None);
        draw_segmented(
            &rt,
            &d2d,
            &pal,
            st,
            D2D_RECT_F {
                left: card_x + card_w - 144.0 - 12.0,
                top: y23 + 5.0,
                right: card_x + card_w - 12.0,
                bottom: y23 + row_h - 5.0,
            },
            &[
                (
                    ControlId::SizeSmall,
                    "小",
                    st.snap.cfg.indicator_size == IndicatorSize::Small,
                ),
                (
                    ControlId::SizeMedium,
                    "中",
                    st.snap.cfg.indicator_size == IndicatorSize::Medium,
                ),
                (
                    ControlId::SizeLarge,
                    "大",
                    st.snap.cfg.indicator_size == IndicatorSize::Large,
                ),
            ],
        );

        // Row 2.4: Lock click-through
        let y24 = y + row_h * 3.0;
        draw_row_label(
            &rt,
            &d2d,
            &pal,
            card_x,
            y24,
            sub_row_h,
            "鎖定並滑鼠穿透",
            Some("鎖定後不攔截遊戲與底層視窗點擊"),
        );
        draw_toggle(
            &rt,
            &pal,
            st,
            ControlId::LockIndicator,
            card_x + card_w - 12.0,
            y24 + sub_row_h * 0.5,
            st.snap.cfg.indicator_locked,
        );

        // -------------------------------------------------------------------
        // Section 3: 系統與偏好
        // -------------------------------------------------------------------
        y += card2_h + 10.0;
        draw_section_header(&rt, &d2d, &pal, card_x + 6.0, y, "系統與偏好");
        y += 18.0;
        let card3_h = row_h * 4.0 + sub_row_h;
        draw_card(
            &rt,
            &pal,
            card_x,
            y,
            card_w,
            card3_h,
            &[row_h, row_h * 2.0, row_h * 3.0, row_h * 3.0 + sub_row_h],
        );

        // Row 3.1: Sound feedback
        draw_row_label(&rt, &d2d, &pal, card_x, y, row_h, "切換提示音", None);
        draw_toggle(
            &rt,
            &pal,
            st,
            ControlId::SoundFeedback,
            card_x + card_w - 12.0,
            y + row_h * 0.5,
            st.snap.cfg.sound_feedback,
        );

        // Row 3.2: Theme
        let y32 = y + row_h;
        draw_row_label(&rt, &d2d, &pal, card_x, y32, row_h, "外觀主題", None);
        draw_segmented(
            &rt,
            &d2d,
            &pal,
            st,
            D2D_RECT_F {
                left: card_x + card_w - 196.0 - 12.0,
                top: y32 + 5.0,
                right: card_x + card_w - 12.0,
                bottom: y32 + row_h - 5.0,
            },
            &[
                (ControlId::ThemeAuto, "跟隨系統", st.snap.cfg.theme == ThemeMode::Auto),
                (ControlId::ThemeLight, "淺色", st.snap.cfg.theme == ThemeMode::Light),
                (ControlId::ThemeDark, "深色", st.snap.cfg.theme == ThemeMode::Dark),
            ],
        );

        // Row 3.3: Auto start
        let y33 = y + row_h * 2.0;
        draw_row_label(&rt, &d2d, &pal, card_x, y33, row_h, "開機自動啟動", None);
        draw_toggle(
            &rt,
            &pal,
            st,
            ControlId::AutoStart,
            card_x + card_w - 12.0,
            y33 + row_h * 0.5,
            st.snap.cfg.auto_start,
        );

        // Row 3.4: Run as admin
        let y34 = y + row_h * 3.0;
        draw_row_label(
            &rt,
            &d2d,
            &pal,
            card_x,
            y34,
            sub_row_h,
            "以管理員身份啟動",
            Some("解決管理員視窗或部分遊戲內熱鍵無效"),
        );
        draw_toggle(
            &rt,
            &pal,
            st,
            ControlId::RunAsAdmin,
            card_x + card_w - 12.0,
            y34 + sub_row_h * 0.5,
            st.snap.cfg.run_as_admin,
        );

        // Row 3.5: Unmute on exit
        let y35 = y34 + sub_row_h;
        draw_row_label(&rt, &d2d, &pal, card_x, y35, row_h, "退出時自動解除靜音", None);
        draw_toggle(
            &rt,
            &pal,
            st,
            ControlId::UnmuteOnExit,
            card_x + card_w - 12.0,
            y35 + row_h * 0.5,
            st.snap.cfg.unmute_on_exit,
        );

        // -------------------------------------------------------------------
        // Footer
        // -------------------------------------------------------------------
        let fy = y + card3_h + 10.0;
        let priv_txt = if st.snap.is_admin {
            "管理員權限 · 變更已即時生效"
        } else {
            "標準權限 · 變更已即時生效"
        };
        if let (Ok(fmt), Ok(br)) = (
            d2d.text_format(11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING),
            rt.CreateSolidColorBrush(&pal.text_muted, None),
        ) {
            draw_text_utf16(
                &rt,
                priv_txt,
                &fmt,
                &D2D_RECT_F {
                    left: card_x + 4.0,
                    top: fy,
                    right: card_x + 250.0,
                    bottom: fy + 28.0,
                },
                &br,
            );
        }

        draw_button(
            &rt,
            &d2d,
            &pal,
            st,
            ControlId::ResetDefaults,
            D2D_RECT_F {
                left: card_x + card_w - 156.0,
                top: fy,
                right: card_x + card_w - 76.0,
                bottom: fy + 28.0,
            },
            "恢復預設",
            false,
        );
        draw_button(
            &rt,
            &d2d,
            &pal,
            st,
            ControlId::CloseBtn,
            D2D_RECT_F {
                left: card_x + card_w - 68.0,
                top: fy,
                right: card_x + card_w,
                bottom: fy + 28.0,
            },
            "完成",
            true,
        );

        if rt.EndDraw(None, None).is_err() {
            // Recreate render target cleanly on device lost
            st.rt = None;
        }
    }
}

unsafe fn draw_section_header(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    pal: &Palette,
    x: f32,
    y: f32,
    title: &str,
) {
    if let (Ok(fmt), Ok(br)) = (
        d2d.text_format(11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING),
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
                bottom: y + 16.0,
            },
            &br,
        );
    }
}

unsafe fn draw_card(
    rt: &ID2D1RenderTarget,
    pal: &Palette,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    dividers: &[f32],
) {
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        },
        radiusX: 11.0,
        radiusY: 11.0,
    };
    if let Ok(br) = rt.CreateSolidColorBrush(&pal.card, None) {
        rt.FillRoundedRectangle(&rr, &br);
    }
    if let Ok(br) = rt.CreateSolidColorBrush(&pal.card_border, None) {
        rt.DrawRoundedRectangle(&rr, &br, 1.0, None);
    }
    if let Ok(div_br) = rt.CreateSolidColorBrush(&pal.divider, None) {
        for &dy in dividers {
            rt.DrawLine(
                D2D_POINT_2F {
                    x: x + 14.0,
                    y: y + dy,
                },
                D2D_POINT_2F {
                    x: x + w - 12.0,
                    y: y + dy,
                },
                &div_br,
                0.75,
                None,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_row_label(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    pal: &Palette,
    card_x: f32,
    y: f32,
    h: f32,
    label: &str,
    subtitle: Option<&str>,
) {
    if let (Ok(fmt), Ok(br)) = (
        d2d.text_format(12.6, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING),
        rt.CreateSolidColorBrush(&pal.text_primary, None),
    ) {
        let top = if subtitle.is_some() { y + 4.0 } else { y };
        let bottom = if subtitle.is_some() { y + 22.0 } else { y + h };
        draw_text_utf16(
            rt,
            label,
            &fmt,
            &D2D_RECT_F {
                left: card_x + 14.0,
                top,
                right: card_x + 250.0,
                bottom,
            },
            &br,
        );
    }
    if let Some(sub) = subtitle {
        if let (Ok(fmt), Ok(br)) = (
            d2d.text_format(10.2, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING),
            rt.CreateSolidColorBrush(&pal.text_muted, None),
        ) {
            draw_text_utf16(
                rt,
                sub,
                &fmt,
                &D2D_RECT_F {
                    left: card_x + 14.0,
                    top: y + 21.0,
                    right: card_x + 340.0,
                    bottom: y + h - 3.0,
                },
                &br,
            );
        }
    }
}

unsafe fn draw_segmented(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    pal: &Palette,
    st: &mut SettingsInner,
    rect: D2D_RECT_F,
    items: &[(ControlId, &str, bool)],
) {
    if let Ok(br) = rt.CreateSolidColorBrush(&pal.segment_bg, None) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect,
                radiusX: 7.0,
                radiusY: 7.0,
            },
            &br,
        );
    }
    let count = items.len() as f32;
    let pad = 2.0f32;
    let inner_w = (rect.right - rect.left) - pad * 2.0;
    let seg_w = inner_w / count;

    for (i, (id, label, active)) in items.iter().enumerate() {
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
        let is_hover = st.hovered.as_ref() == Some(id);
        if *active {
            if let Ok(br) = rt.CreateSolidColorBrush(&pal.segment_active, None) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: sr,
                        radiusX: 5.5,
                        radiusY: 5.5,
                    },
                    &br,
                );
            }
            if !pal.dark {
                if let Ok(br) = rt.CreateSolidColorBrush(&rgba(0, 0, 0, 0.06), None) {
                    rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: sr,
                            radiusX: 5.5,
                            radiusY: 5.5,
                        },
                        &br,
                        0.75,
                        None,
                    );
                }
            }
        } else if is_hover {
            if let Ok(br) = rt.CreateSolidColorBrush(&pal.control_hover, None) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: sr,
                        radiusX: 5.5,
                        radiusY: 5.5,
                    },
                    &br,
                );
            }
        }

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
            d2d.text_format(11.3, weight, DWRITE_TEXT_ALIGNMENT_CENTER),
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
    id: ControlId,
    rect: D2D_RECT_F,
    display: &str,
    recording: bool,
) {
    st.hits.push(HitRegion {
        id: id.clone(),
        rect,
    });
    let hovered = st.hovered.as_ref() == Some(&id);
    let bg = if recording {
        pal.accent_soft
    } else if hovered {
        pal.control_hover
    } else {
        pal.control_bg
    };
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: 7.0,
        radiusY: 7.0,
    };
    if let Ok(br) = rt.CreateSolidColorBrush(&bg, None) {
        rt.FillRoundedRectangle(&rr, &br);
    }
    let border = if recording {
        pal.accent
    } else {
        pal.card_border
    };
    if let Ok(br) = rt.CreateSolidColorBrush(&border, None) {
        rt.DrawRoundedRectangle(&rr, &br, if recording { 1.5 } else { 0.8 }, None);
    }

    let text = if recording {
        "按下按鍵或側鍵… (ESC 取消)"
    } else {
        display
    };
    let txt_col = if recording {
        pal.accent
    } else {
        pal.text_primary
    };
    if let (Ok(fmt), Ok(br)) = (
        d2d.text_format(
            if recording { 10.6 } else { 11.4 },
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        ),
        rt.CreateSolidColorBrush(&txt_col, None),
    ) {
        draw_text_utf16(rt, text, &fmt, &rect, &br);
    }
}

unsafe fn draw_dropdown_pill(
    rt: &ID2D1RenderTarget,
    d2d: &D2DContext,
    pal: &Palette,
    st: &mut SettingsInner,
    id: ControlId,
    rect: D2D_RECT_F,
    label: &str,
) {
    st.hits.push(HitRegion {
        id: id.clone(),
        rect,
    });
    let hovered = st.hovered.as_ref() == Some(&id);
    let bg = if hovered {
        pal.control_hover
    } else {
        pal.control_bg
    };
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: 7.0,
        radiusY: 7.0,
    };
    if let Ok(br) = rt.CreateSolidColorBrush(&bg, None) {
        rt.FillRoundedRectangle(&rr, &br);
    }
    if let Ok(br) = rt.CreateSolidColorBrush(&pal.card_border, None) {
        rt.DrawRoundedRectangle(&rr, &br, 0.8, None);
    }
    if let (Ok(fmt), Ok(br)) = (
        d2d.text_format(11.3, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING),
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
    if let (Ok(fmt), Ok(br)) = (
        d2d.text_format(10.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING),
        rt.CreateSolidColorBrush(&pal.text_secondary, None),
    ) {
        draw_text_utf16(
            rt,
            "▾",
            &fmt,
            &D2D_RECT_F {
                left: rect.right - 20.0,
                top: rect.top,
                right: rect.right - 8.0,
                bottom: rect.bottom,
            },
            &br,
        );
    }
}

unsafe fn draw_toggle(
    rt: &ID2D1RenderTarget,
    pal: &Palette,
    st: &mut SettingsInner,
    id: ControlId,
    right_x: f32,
    center_y: f32,
    checked: bool,
) {
    let w = 38.0f32;
    let h = 21.0f32;
    let rect = D2D_RECT_F {
        left: right_x - w,
        top: center_y - h * 0.5,
        right: right_x,
        bottom: center_y + h * 0.5,
    };
    st.hits.push(HitRegion {
        id: id.clone(),
        rect: D2D_RECT_F {
            left: rect.left - 4.0,
            top: rect.top - 4.0,
            right: rect.right + 4.0,
            bottom: rect.bottom + 4.0,
        },
    });
    let track_col = if checked {
        pal.active_green
    } else {
        pal.toggle_off
    };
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
    let knob_r = h * 0.5 - 2.2;
    let knob_cx = if checked {
        rect.right - h * 0.5
    } else {
        rect.left + h * 0.5
    };
    if let Ok(br) = rt.CreateSolidColorBrush(&pal.white, None) {
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: knob_cx,
                    y: center_y,
                },
                radiusX: knob_r,
                radiusY: knob_r,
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
    id: ControlId,
    rect: D2D_RECT_F,
    label: &str,
    primary: bool,
) {
    st.hits.push(HitRegion {
        id: id.clone(),
        rect,
    });
    let hovered = st.hovered.as_ref() == Some(&id);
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
        radiusX: 7.0,
        radiusY: 7.0,
    };
    if let Ok(br) = rt.CreateSolidColorBrush(&bg, None) {
        rt.FillRoundedRectangle(&rr, &br);
    }
    if !primary {
        if let Ok(br) = rt.CreateSolidColorBrush(&pal.card_border, None) {
            rt.DrawRoundedRectangle(&rr, &br, 0.8, None);
        }
    }
    let txt_col = if primary { pal.white } else { pal.text_primary };
    if let (Ok(fmt), Ok(br)) = (
        d2d.text_format(11.6, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER),
        rt.CreateSolidColorBrush(&txt_col, None),
    ) {
        draw_text_utf16(rt, label, &fmt, &rect, &br);
    }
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
    current_target: &str,
    devices: &[CaptureDeviceInfo],
    pill_rect: D2D_RECT_F,
) -> Option<String> {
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
        let t_def = to_wide_null("預設麥克風（自動跟隨系統）");
        let t_all = to_wide_null("所有錄音設備");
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
            let has_hover = cell.try_borrow().map(|s| s.hovered.is_some()).unwrap_or(false);
            if (lparam.0 & 0xFFFF) as u32 == 1 {
                let cursor = if has_hover { IDC_HAND } else { IDC_ARROW };
                if let Ok(c) = LoadCursorW(None, cursor) {
                    SetCursor(c);
                }
                return LRESULT(1);
            }
        }
        WM_LBUTTONDOWN => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                let (lx, ly) = client_logical_pos(lparam, st.dpi);
                st.pressed = hit_test(&st.hits, lx, ly);
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let mut open_dropdown: Option<(f32, String, Vec<CaptureDeviceInfo>, D2D_RECT_F)> = None;
            let mut should_hide = false;

            if let Ok(mut st) = cell.try_borrow_mut() {
                let (lx, ly) = client_logical_pos(lparam, st.dpi);
                let target = hit_test(&st.hits, lx, ly);
                let clicked = if target.is_some() && target == st.pressed {
                    target
                } else {
                    None
                };
                st.pressed = None;

                if let Some(id) = clicked {
                    match id {
                        ControlId::StatusPill => push_action(&mut st, SettingsAction::ToggleMic),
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
                                push_action(&mut st, SettingsAction::StartRecord(RecordTarget::Toggle));
                            }
                        }
                        ControlId::RecordPttHk => {
                            if st.snap.recording == Some(RecordTarget::Ptt) {
                                push_action(&mut st, SettingsAction::CancelRecord);
                            } else {
                                push_action(&mut st, SettingsAction::StartRecord(RecordTarget::Ptt));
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
                            st.rt = None;
                            should_hide = true;
                            push_action(&mut st, SettingsAction::Closed);
                        }
                    }
                } else if st.snap.recording.is_some() {
                    push_action(&mut st, SettingsAction::CancelRecord);
                }
            }

            // Execute modal popup / ShowWindow strictly AFTER dropping `cell.try_borrow_mut()`!
            if should_hide {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            if let Some((dpi, cur_target, devices, pill_rect)) = open_dropdown {
                if let Some(chosen) =
                    show_device_dropdown_popup(hwnd, dpi, &cur_target, &devices, pill_rect)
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
