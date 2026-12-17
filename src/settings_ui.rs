use crate::audio::CaptureDeviceInfo;
use crate::config::{
    AppConfig, HotkeyBinding, IndicatorSize, IndicatorStyle, ThemeMode, WorkMode, APP_VERSION,
};
use crate::i18n::{strings, Language};
use crate::input::RecordTarget;
use crate::overlay;
use crate::theme::{apply_frameless_glass_theme, resolve_dark};
use serde::Serialize;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
    ICoreWebView2Controller2, ICoreWebView2Environment, COREWEBVIEW2_COLOR,
};
use webview2_com::{
    take_pwstr, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, WebMessageReceivedEventHandler,
};
use windows::core::{w, HSTRING, Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, FillRect, GetMonitorInfoW, GetStockObject, MonitorFromPoint, BLACK_BRUSH,
    HBRUSH, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::EventRegistrationToken;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, GetWindowLongPtrW,
    IsIconic, KillTimer, LoadCursorW, PostMessageW, RegisterClassExW, SendMessageW, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, HICON, HTCAPTION, HWND_NOTOPMOST, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IDC_ARROW,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNORMAL, WM_APP,
    WM_CLOSE, WM_DPICHANGED, WM_ERASEBKGND, WM_NCLBUTTONDOWN, WM_PAINT, WM_SETICON, WM_SIZE,
    WM_TIMER, WNDCLASSEXW, WS_EX_APPWINDOW, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
};

pub const WM_APP_SETTINGS_ACTION: u32 = WM_APP + 40;
const WM_APP_START_DRAG: u32 = WM_APP + 41;
const WM_APP_MINIMIZE: u32 = WM_APP + 42;
const WM_APP_CLOSE_UI: u32 = WM_APP + 43;
const WM_APP_REVEAL_NOW: u32 = WM_APP + 44;

const TIMER_REVEAL_FALLBACK: usize = 201;
const REVEAL_FALLBACK_MS: u32 = 420;

const SETTINGS_CLASS: PCWSTR = w!("MicMuteV3SettingsClass");
const LOGICAL_W: f32 = 492.0;
const LOGICAL_H: f32 = 588.0;

const SETTINGS_HTML_TEMPLATE: &str = include_str!("ui/settings.html");
const APP_ICON_DATA_URI: &str = include_str!("../assets/app_icon_128.b64");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Control,
    Appearance,
}

impl SettingsTab {
    fn as_str(self) -> &'static str {
        match self {
            Self::Control => "control",
            Self::Appearance => "appearance",
        }
    }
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JsDevice<'a> {
    id: &'a str,
    name: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JsStatePayload<'a> {
    tab: &'a str,
    mode: &'a str,
    toggle_hotkey: String,
    ptt_hotkey: String,
    device_target: &'a str,
    device_display: &'a str,
    devices: Vec<JsDevice<'a>>,
    show_indicator: bool,
    indicator_style: &'a str,
    indicator_size: &'a str,
    indicator_locked: bool,
    sound_feedback: bool,
    theme: &'a str,
    resolved_dark: bool,
    language: &'a str,
    auto_start: bool,
    run_as_admin: bool,
    unmute_on_exit: bool,
    muted: bool,
    ptt_active: bool,
    is_admin: bool,
    recording: Option<&'a str>,
    version: &'a str,
}

#[derive(Serialize)]
struct OutboundStateMsg<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    data: JsStatePayload<'a>,
}

#[derive(Serialize)]
struct OutboundMeterMsg {
    #[serde(rename = "type")]
    kind: &'static str,
    level: f32,
}

struct SettingsInner {
    host_hwnd: HWND,
    hwnd: HWND,
    dpi: f32,
    snap: SettingsSnapshot,
    active_tab: SettingsTab,
    visible: bool,
    window_shown: bool,
    initializing: bool,
    web_ready: bool,
    gen: u64,
    last_sent_level: f32,
    env: Option<ICoreWebView2Environment>,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
    pending_actions: Vec<SettingsAction>,
}

pub struct SettingsWindow {
    inner: Rc<RefCell<SettingsInner>>,
}

impl SettingsWindow {
    pub fn new(
        host_hwnd: HWND,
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
                // Black brush = transparent alpha in DWM extended glass frame (zero white flash!)
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                lpszClassName: SETTINGS_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);

            let title = HSTRING::from(strings(snap.cfg.language).settings_window_title);
            // Frameless modern macOS Tahoe / Windows 11 Liquid Glass popup window
            let style = WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU;
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                SETTINGS_CLASS,
                &title,
                style,
                100,
                100,
                LOGICAL_W as i32,
                LOGICAL_H as i32,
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
            apply_frameless_glass_theme(hwnd, dark);

            let inner = Rc::new(RefCell::new(SettingsInner {
                host_hwnd,
                hwnd,
                dpi,
                snap,
                active_tab: SettingsTab::Control,
                visible: false,
                window_shown: false,
                initializing: false,
                web_ready: false,
                gen: 0,
                last_sent_level: 0.0,
                env: None,
                controller: None,
                webview: None,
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
        let (hwnd, dark, should_center, dpi, title_str, need_init, web_ready, gen) = {
            let mut st = self.inner.borrow_mut();
            let dark = resolve_dark(snap.cfg.theme);
            let title_str = strings(snap.cfg.language).settings_window_title;
            if let Some(t) = tab {
                st.active_tab = t;
            }
            st.snap = snap;
            let was_visible = st.visible;
            st.visible = true;
            let need_init = st.controller.is_none() && !st.initializing;
            if need_init {
                st.initializing = true;
                st.gen = st.gen.wrapping_add(1);
            }
            (
                st.hwnd,
                dark,
                !was_visible,
                st.dpi,
                title_str,
                need_init,
                st.web_ready,
                st.gen,
            )
        };

        unsafe {
            let title = HSTRING::from(title_str);
            let _ = SetWindowTextW(hwnd, &title);
        }
        apply_frameless_glass_theme(hwnd, dark);
        if should_center {
            resize_and_center(hwnd, dpi);
        }

        if need_init {
            // Schedule a fallback reveal in case WebView2 init is slow;
            // normally `{ type: "ready" }` reveals immediately once DOM + styles hydrate.
            unsafe {
                SetTimer(hwnd, TIMER_REVEAL_FALLBACK, REVEAL_FALLBACK_MS, None);
            }
            start_webview_init(Rc::clone(&self.inner), hwnd, gen);
        } else if web_ready {
            push_state_to_web(&self.inner);
            reveal_window(&self.inner);
        } else {
            // Already initializing; ensure window shows once ready
            unsafe {
                SetTimer(hwnd, TIMER_REVEAL_FALLBACK, REVEAL_FALLBACK_MS, None);
            }
        }
    }

    pub fn hide(&self) {
        hide_and_release_webview(&self.inner, false);
    }

    pub fn is_visible(&self) -> bool {
        self.inner.borrow().visible
    }

    pub fn is_showing_preview(&self) -> bool {
        let st = self.inner.borrow();
        st.visible && st.active_tab == SettingsTab::Appearance
    }

    /// Feed live microphone peak into the WebView2 Appearance Preview Stage.
    pub fn update_live_level(&self, raw_peak: f32) {
        let msg_and_wv = {
            let mut st = self.inner.borrow_mut();
            if !st.visible || st.active_tab != SettingsTab::Appearance || !st.web_ready {
                return;
            }
            let level = if st.snap.muted {
                0.0
            } else {
                overlay::perceptual_level(raw_peak)
            };
            if level <= 0.005 && st.last_sent_level <= 0.005 {
                return;
            }
            st.last_sent_level = level;
            st.webview.clone().map(|wv| (wv, level))
        };

        if let Some((wv, level)) = msg_and_wv {
            let payload = OutboundMeterMsg {
                kind: "meter",
                level,
            };
            if let Ok(json) = serde_json::to_string(&payload) {
                let wide = HSTRING::from(json);
                unsafe {
                    let _ = wv.PostWebMessageAsJson(&wide);
                }
            }
        }
    }

    pub fn update(&self, snap: SettingsSnapshot) {
        let (hwnd, dark, title_str, visible, ready) = {
            let mut st = self.inner.borrow_mut();
            let dark = resolve_dark(snap.cfg.theme);
            let title_str = strings(snap.cfg.language).settings_window_title;
            st.snap = snap;
            (st.hwnd, dark, title_str, st.visible, st.web_ready)
        };
        unsafe {
            let title = HSTRING::from(title_str);
            let _ = SetWindowTextW(hwnd, &title);
        }
        apply_frameless_glass_theme(hwnd, dark);
        if visible && ready {
            push_state_to_web(&self.inner);
        }
    }

    pub fn take_actions(&self) -> Vec<SettingsAction> {
        std::mem::take(&mut self.inner.borrow_mut().pending_actions)
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        hide_and_release_webview(&self.inner, false);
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

fn webview_user_data_folder() -> String {
    let base = std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let dir = base.join("MicMute").join("WebView2");
    let _ = std::fs::create_dir_all(&dir);
    dir.to_string_lossy().into_owned()
}

fn build_embedded_html() -> String {
    SETTINGS_HTML_TEMPLATE.replace("__APP_ICON_DATA_URI__", APP_ICON_DATA_URI.trim())
}

fn start_webview_init(inner: Rc<RefCell<SettingsInner>>, hwnd: HWND, expected_gen: u64) {
    let udf = HSTRING::from(webview_user_data_folder());
    let inner_env = Rc::clone(&inner);

    let env_handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |res, env_opt| {
            let Ok(()) = res else {
                if let Ok(mut st) = inner_env.try_borrow_mut() {
                    if st.gen == expected_gen {
                        st.initializing = false;
                    }
                }
                return Ok(());
            };
            let Some(env) = env_opt else {
                return Ok(());
            };

            let still_wanted = inner_env
                .try_borrow()
                .map(|st| st.visible && st.gen == expected_gen)
                .unwrap_or(false);
            if !still_wanted {
                return Ok(());
            }

            if let Ok(mut st) = inner_env.try_borrow_mut() {
                st.env = Some(env.clone());
            }

            let inner_ctrl = Rc::clone(&inner_env);
            let ctrl_handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                move |ctrl_res, ctrl_opt| {
                    let Ok(()) = ctrl_res else {
                        if let Ok(mut st) = inner_ctrl.try_borrow_mut() {
                            if st.gen == expected_gen {
                                st.initializing = false;
                            }
                        }
                        return Ok(());
                    };
                    let Some(controller) = ctrl_opt else {
                        return Ok(());
                    };

                    let still_wanted = inner_ctrl
                        .try_borrow()
                        .map(|st| st.visible && st.gen == expected_gen)
                        .unwrap_or(false);
                    if !still_wanted {
                        unsafe {
                            let _ = controller.Close();
                        }
                        return Ok(());
                    }

                    unsafe {
                        // Enable true per-pixel alpha transparency over DWM Acrylic!
                        if let Ok(ctrl2) = controller.cast::<ICoreWebView2Controller2>() {
                            let _ = ctrl2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                                A: 0,
                                R: 0,
                                G: 0,
                                B: 0,
                            });
                        }

                        let mut rc = RECT::default();
                        let _ = GetClientRect(hwnd, &mut rc);
                        let _ = controller.SetBounds(rc);
                        let _ = controller.SetIsVisible(true);

                        let Ok(webview) = controller.CoreWebView2() else {
                            let _ = controller.Close();
                            return Ok(());
                        };

                        if let Ok(settings) = webview.Settings() {
                            let _ = settings.SetAreDefaultContextMenusEnabled(false);
                            let _ = settings.SetAreDevToolsEnabled(false);
                            let _ = settings.SetIsStatusBarEnabled(false);
                            let _ = settings.SetIsZoomControlEnabled(false);
                            let _ = settings.SetIsBuiltInErrorPageEnabled(false);
                        }

                        let inner_msg = Rc::clone(&inner_ctrl);
                        let msg_handler = WebMessageReceivedEventHandler::create(Box::new(
                            move |_wv, args_opt| {
                                if let Some(args) = args_opt {
                                    let mut raw = PWSTR::null();
                                    if args.WebMessageAsJson(&mut raw).is_ok() && !raw.is_null() {
                                        let json_str = take_pwstr(raw);
                                        handle_web_message(&inner_msg, &json_str);
                                    }
                                }
                                Ok(())
                            },
                        ));
                        let mut token = EventRegistrationToken::default();
                        let _ = webview.add_WebMessageReceived(&msg_handler, &mut token);

                        if let Ok(mut st) = inner_ctrl.try_borrow_mut() {
                            st.controller = Some(controller);
                            st.webview = Some(webview.clone());
                            st.initializing = false;
                        }

                        let html = HSTRING::from(build_embedded_html());
                        let _ = webview.NavigateToString(&html);
                    }

                    Ok(())
                },
            ));

            unsafe {
                let _ = env.CreateCoreWebView2Controller(hwnd, &ctrl_handler);
            }
            Ok(())
        },
    ));

    unsafe {
        if CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &udf, None, &env_handler)
            .is_err()
        {
            if let Ok(mut st) = inner.try_borrow_mut() {
                if st.gen == expected_gen {
                    st.initializing = false;
                }
            }
        }
    }
}

fn hide_and_release_webview(inner: &Rc<RefCell<SettingsInner>>, notify_closed: bool) {
    let (hwnd, host_hwnd, controller) = {
        let Ok(mut st) = inner.try_borrow_mut() else {
            return;
        };
        let was_visible = st.visible;
        st.visible = false;
        st.window_shown = false;
        st.initializing = false;
        st.web_ready = false;
        st.last_sent_level = 0.0;
        st.gen = st.gen.wrapping_add(1);
        let ctrl = st.controller.take();
        st.webview = None;
        st.env = None;
        if notify_closed && was_visible {
            st.pending_actions.push(SettingsAction::Closed);
        }
        (st.hwnd, st.host_hwnd, ctrl)
    };

    unsafe {
        let _ = KillTimer(hwnd, TIMER_REVEAL_FALLBACK);
        let _ = ShowWindow(hwnd, SW_HIDE);
        if let Some(ctrl) = controller {
            let _ = ctrl.SetIsVisible(false);
            let _ = ctrl.Close();
        }
        if notify_closed {
            let _ = PostMessageW(host_hwnd, WM_APP_SETTINGS_ACTION, WPARAM(0), LPARAM(0));
        }
    }
}

fn reveal_window(inner: &Rc<RefCell<SettingsInner>>) {
    let (hwnd, controller) = {
        let Ok(mut st) = inner.try_borrow_mut() else {
            return;
        };
        if !st.visible {
            return;
        }
        st.window_shown = true;
        (st.hwnd, st.controller.clone())
    };

    unsafe {
        let _ = KillTimer(hwnd, TIMER_REVEAL_FALLBACK);
        if let Some(ctrl) = controller {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let _ = ctrl.SetBounds(rc);
            let _ = ctrl.SetIsVisible(true);
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        }
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn push_state_to_web(inner: &Rc<RefCell<SettingsInner>>) {
    let pair = {
        let Ok(st) = inner.try_borrow() else {
            return;
        };
        if !st.web_ready {
            return;
        }
        let Some(wv) = st.webview.clone() else {
            return;
        };
        let lang = st.snap.cfg.language;
        let toggle_hk = HotkeyBinding::parse(&st.snap.cfg.toggle_hotkey)
            .map(|h| h.to_display_string(lang))
            .unwrap_or_default();
        let ptt_hk = HotkeyBinding::parse(&st.snap.cfg.ptt_hotkey)
            .map(|h| h.to_display_string(lang))
            .unwrap_or_default();

        let mode_str = match st.snap.cfg.mode {
            WorkMode::Toggle => "toggle",
            WorkMode::Ptt => "ptt",
        };
        let style_str = match st.snap.cfg.indicator_style {
            IndicatorStyle::Capsule => "capsule",
            IndicatorStyle::Orb => "orb",
            IndicatorStyle::Tile => "tile",
        };
        let size_str = match st.snap.cfg.indicator_size {
            IndicatorSize::Small => "small",
            IndicatorSize::Medium => "medium",
            IndicatorSize::Large => "large",
        };
        let theme_str = match st.snap.cfg.theme {
            ThemeMode::Auto => "auto",
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        };
        let lang_str = match lang {
            Language::ZhHans => "zh-CN",
            Language::ZhHant => "zh-TW",
            Language::En => "en",
            Language::Ja => "ja",
        };
        let rec_str = st.snap.recording.map(|r| match r {
            RecordTarget::Toggle => "toggle",
            RecordTarget::Ptt => "ptt",
        });

        let devices: Vec<JsDevice<'_>> = st
            .snap
            .devices
            .iter()
            .map(|d| JsDevice {
                id: &d.id,
                name: &d.name,
            })
            .collect();

        let payload = OutboundStateMsg {
            kind: "state",
            data: JsStatePayload {
                tab: st.active_tab.as_str(),
                mode: mode_str,
                toggle_hotkey: toggle_hk,
                ptt_hotkey: ptt_hk,
                device_target: &st.snap.cfg.device_target,
                device_display: &st.snap.device_display,
                devices,
                show_indicator: st.snap.cfg.show_indicator,
                indicator_style: style_str,
                indicator_size: size_str,
                indicator_locked: st.snap.cfg.indicator_locked,
                sound_feedback: st.snap.cfg.sound_feedback,
                theme: theme_str,
                resolved_dark: resolve_dark(st.snap.cfg.theme),
                language: lang_str,
                auto_start: st.snap.cfg.auto_start,
                run_as_admin: st.snap.cfg.run_as_admin,
                unmute_on_exit: st.snap.cfg.unmute_on_exit,
                muted: st.snap.muted,
                ptt_active: st.snap.ptt_active,
                is_admin: st.snap.is_admin,
                recording: rec_str,
                version: APP_VERSION,
            },
        };

        serde_json::to_string(&payload).ok().map(|s| (wv, s))
    };

    if let Some((wv, json)) = pair {
        let wide = HSTRING::from(json);
        unsafe {
            let _ = wv.PostWebMessageAsJson(&wide);
        }
    }
}

fn handle_web_message(inner: &Rc<RefCell<SettingsInner>>, raw_json: &str) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw_json) else {
        return;
    };
    let Some(kind) = val.get("type").and_then(|v| v.as_str()) else {
        return;
    };

    match kind {
        "ready" => {
            let hwnd = {
                let Ok(mut st) = inner.try_borrow_mut() else {
                    return;
                };
                st.web_ready = true;
                st.hwnd
            };
            push_state_to_web(inner);
            unsafe {
                let _ = PostMessageW(hwnd, WM_APP_REVEAL_NOW, WPARAM(0), LPARAM(0));
            }
            return;
        }
        "drag" => {
            if let Ok(st) = inner.try_borrow() {
                let hwnd = st.hwnd;
                unsafe {
                    let _ = PostMessageW(hwnd, WM_APP_START_DRAG, WPARAM(0), LPARAM(0));
                }
            }
            return;
        }
        "minimize" => {
            if let Ok(st) = inner.try_borrow() {
                let hwnd = st.hwnd;
                unsafe {
                    let _ = PostMessageW(hwnd, WM_APP_MINIMIZE, WPARAM(0), LPARAM(0));
                }
            }
            return;
        }
        "close" => {
            if let Ok(st) = inner.try_borrow() {
                let hwnd = st.hwnd;
                unsafe {
                    let _ = PostMessageW(hwnd, WM_APP_CLOSE_UI, WPARAM(0), LPARAM(0));
                }
            }
            return;
        }
        _ => {}
    }

    let action = match kind {
        "toggleMic" => Some(SettingsAction::ToggleMic),
        "resetDefaults" => Some(SettingsAction::ResetDefaults),
        "cancelRecord" => Some(SettingsAction::CancelRecord),
        "tab" => {
            let tab = match val.get("tab").and_then(|v| v.as_str()) {
                Some("appearance") => SettingsTab::Appearance,
                _ => SettingsTab::Control,
            };
            if let Ok(mut st) = inner.try_borrow_mut() {
                st.active_tab = tab;
            }
            Some(SettingsAction::TabChanged)
        }
        "setMode" => match val.get("value").and_then(|v| v.as_str()) {
            Some("ptt") => Some(SettingsAction::SetMode(WorkMode::Ptt)),
            Some("toggle") => Some(SettingsAction::SetMode(WorkMode::Toggle)),
            _ => None,
        },
        "startRecord" => match val.get("target").and_then(|v| v.as_str()) {
            Some("ptt") => Some(SettingsAction::StartRecord(RecordTarget::Ptt)),
            Some("toggle") => Some(SettingsAction::StartRecord(RecordTarget::Toggle)),
            _ => None,
        },
        "setDevice" => val
            .get("value")
            .and_then(|v| v.as_str())
            .map(|s| SettingsAction::SetDevice(s.to_string())),
        "setShowIndicator" => val
            .get("value")
            .and_then(|v| v.as_bool())
            .map(SettingsAction::SetShowIndicator),
        "setIndicatorStyle" => match val.get("value").and_then(|v| v.as_str()) {
            Some("capsule") => Some(SettingsAction::SetIndicatorStyle(IndicatorStyle::Capsule)),
            Some("orb") => Some(SettingsAction::SetIndicatorStyle(IndicatorStyle::Orb)),
            Some("tile") => Some(SettingsAction::SetIndicatorStyle(IndicatorStyle::Tile)),
            _ => None,
        },
        "setIndicatorSize" => match val.get("value").and_then(|v| v.as_str()) {
            Some("small") => Some(SettingsAction::SetIndicatorSize(IndicatorSize::Small)),
            Some("medium") => Some(SettingsAction::SetIndicatorSize(IndicatorSize::Medium)),
            Some("large") => Some(SettingsAction::SetIndicatorSize(IndicatorSize::Large)),
            _ => None,
        },
        "setIndicatorLocked" => val
            .get("value")
            .and_then(|v| v.as_bool())
            .map(SettingsAction::SetIndicatorLocked),
        "setSoundFeedback" => val
            .get("value")
            .and_then(|v| v.as_bool())
            .map(SettingsAction::SetSoundFeedback),
        "setTheme" => match val.get("value").and_then(|v| v.as_str()) {
            Some("auto") => Some(SettingsAction::SetTheme(ThemeMode::Auto)),
            Some("light") => Some(SettingsAction::SetTheme(ThemeMode::Light)),
            Some("dark") => Some(SettingsAction::SetTheme(ThemeMode::Dark)),
            _ => None,
        },
        "setLanguage" => match val.get("value").and_then(|v| v.as_str()) {
            Some("zh-CN") => Some(SettingsAction::SetLanguage(Language::ZhHans)),
            Some("zh-TW") => Some(SettingsAction::SetLanguage(Language::ZhHant)),
            Some("en") => Some(SettingsAction::SetLanguage(Language::En)),
            Some("ja") => Some(SettingsAction::SetLanguage(Language::Ja)),
            _ => None,
        },
        "setAutoStart" => val
            .get("value")
            .and_then(|v| v.as_bool())
            .map(SettingsAction::SetAutoStart),
        "setRunAsAdmin" => val
            .get("value")
            .and_then(|v| v.as_bool())
            .map(SettingsAction::SetRunAsAdmin),
        "setUnmuteOnExit" => val
            .get("value")
            .and_then(|v| v.as_bool())
            .map(SettingsAction::SetUnmuteOnExit),
        _ => None,
    };

    if let Some(act) = action {
        let host = {
            let Ok(mut st) = inner.try_borrow_mut() else {
                return;
            };
            st.pending_actions.push(act);
            st.host_hwnd
        };
        unsafe {
            let _ = PostMessageW(host, WM_APP_SETTINGS_ACTION, WPARAM(0), LPARAM(0));
        }
    }
}

fn resize_and_center(hwnd: HWND, dpi: f32) {
    unsafe {
        let scale = dpi / 96.0;
        let w = (LOGICAL_W * scale).ceil() as i32;
        let h = (LOGICAL_H * scale).ceil() as i32;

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

fn sync_controller_bounds(hwnd: HWND, controller: Option<ICoreWebView2Controller>) {
    if let Some(ctrl) = controller {
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let _ = ctrl.SetBounds(rc);
        }
    }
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
    // Reconstruct a temporary non-owning reference, and clone an Rc only when needed.
    Rc::increment_strong_count(ptr);
    let inner = Rc::from_raw(ptr);

    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let brush = HBRUSH(GetStockObject(BLACK_BRUSH).0);
            let _ = FillRect(hdc, &ps.rcPaint, brush);
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_SIZE => {
            let ctrl = inner.try_borrow().ok().and_then(|st| st.controller.clone());
            sync_controller_bounds(hwnd, ctrl);
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            let new_dpi = ((wparam.0 & 0xFFFF) as u32).max(96) as f32;
            let ctrl = if let Ok(mut st) = inner.try_borrow_mut() {
                st.dpi = new_dpi;
                st.controller.clone()
            } else {
                None
            };
            let suggested = *(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER,
            );
            sync_controller_bounds(hwnd, ctrl);
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == TIMER_REVEAL_FALLBACK {
                let _ = KillTimer(hwnd, TIMER_REVEAL_FALLBACK);
                reveal_window(&inner);
                return LRESULT(0);
            }
        }
        WM_APP_REVEAL_NOW => {
            reveal_window(&inner);
            return LRESULT(0);
        }
        WM_APP_START_DRAG => {
            let _ = ReleaseCapture();
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
            return LRESULT(0);
        }
        WM_APP_MINIMIZE => {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
            return LRESULT(0);
        }
        WM_APP_CLOSE_UI | WM_CLOSE => {
            hide_and_release_webview(&inner, true);
            return LRESULT(0);
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}
