#![windows_subsystem = "windows"]

mod audio;
mod autostart;
mod config;
mod d2d;
mod i18n;
mod input;
mod overlay;
mod settings_ui;
mod single_instance;
mod theme;
mod tray;

use audio::{AudioController, WM_APP_AUDIO_CHANGED, WM_APP_DEVICES_CHANGED};
use config::{AppConfig, WorkMode};
use d2d::D2DContext;
use input::{InputAction, InputManager, RecordTarget};
use overlay::{
    FloatingOverlay, WM_APP_OVERLAY_MENU, WM_APP_OVERLAY_MOVED, WM_APP_OVERLAY_TOGGLE,
};
use settings_ui::{
    SettingsAction, SettingsSnapshot, SettingsTab, SettingsWindow, WM_APP_SETTINGS_ACTION,
};
use single_instance::{SingleInstance, HOST_WINDOW_CLASS, WM_APP_SHOW_SETTINGS};
use std::cell::RefCell;
use std::rc::Rc;
use theme::{apply_menu_theme, resolve_dark};
use tray::{
    TrayIcon, CMD_DEV_ALL, CMD_DEV_DEFAULT, CMD_DEV_SPECIFIC_BASE, CMD_LOCK_INDICATOR, CMD_QUIT,
    CMD_SETTINGS, CMD_SHOW_INDICATOR, CMD_SWITCH_MODE, CMD_TOGGLE, WM_APP_TRAY,
};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, GetWindowLongPtrW, KillTimer, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetTimer, SetWindowLongPtrW, TranslateMessage, GWLP_USERDATA, MSG, MSGFLT_ALLOW, WM_CLOSE,
    WM_DESTROY, WM_ENDSESSION, WM_INPUT, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MBUTTONUP,
    WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};

const TIMER_METER_ID: usize = 1;
const TIMER_TRAY_CLICK_ID: usize = 2;
const METER_INTERVAL_MS: u32 = 40;
const TRAY_DBLCLICK_DEFER_MS: u32 = 185;

struct AppState {
    hwnd: HWND,
    cfg: AppConfig,
    audio: AudioController,
    input: InputManager,
    tray: TrayIcon,
    overlay: FloatingOverlay,
    settings: SettingsWindow,
    meter_timer_active: bool,
    tray_click_pending: bool,
    ignore_next_tray_lup: bool,
    menu_open: bool,
    shutting_down: bool,
}

impl AppState {
    fn sync_ui(&mut self) {
        let muted = self.audio.is_muted();
        let ptt = self.audio.is_ptt_held();
        self.tray.update(muted, ptt, self.cfg.language);
        self.overlay.set_state(muted, ptt);
        self.update_meter_timer();
        if self.settings.is_visible() {
            let snap = self.snapshot();
            self.settings.update(snap);
        }
    }

    fn update_meter_timer(&mut self) {
        let metering_visible = self.overlay.is_visible() || self.settings.is_showing_preview();
        self.audio.set_metering_visible(metering_visible);
        let need_timer =
            (metering_visible && !self.audio.is_muted()) || self.input.is_ptt_active();
        unsafe {
            if need_timer && !self.meter_timer_active {
                SetTimer(self.hwnd, TIMER_METER_ID, METER_INTERVAL_MS, None);
                self.meter_timer_active = true;
            } else if !need_timer && self.meter_timer_active {
                let _ = KillTimer(self.hwnd, TIMER_METER_ID);
                self.meter_timer_active = false;
            }
        }
    }

    fn snapshot(&self) -> SettingsSnapshot {
        let lang = self.cfg.language;
        SettingsSnapshot {
            cfg: self.cfg.clone(),
            muted: self.audio.is_muted(),
            ptt_active: self.audio.is_ptt_held(),
            is_admin: autostart::is_admin(),
            recording: self.input.recording_target(),
            device_display: self.audio.target_display_name(lang),
            devices: self.audio.list_capture_devices(lang),
        }
    }

    fn do_toggle(&mut self, play_sound: bool) {
        let muted = self.audio.toggle();
        if play_sound && self.cfg.sound_feedback {
            self.audio.play_chime(muted);
        }
        self.sync_ui();
    }

    fn switch_mode(&mut self, new_mode: WorkMode) {
        if self.cfg.mode == new_mode {
            return;
        }
        self.cfg.mode = new_mode;
        match new_mode {
            WorkMode::Ptt => {
                if !self.audio.is_muted() {
                    self.audio.mute();
                }
            }
            WorkMode::Toggle => {
                self.audio.ptt_release();
            }
        }
        self.input.update_bindings(
            self.cfg.mode,
            self.cfg.parsed_toggle_hotkey(),
            self.cfg.parsed_ptt_hotkey(),
        );
        self.cfg.save();
        self.sync_ui();
    }

    fn apply_theme_and_locale_everywhere(&mut self) {
        let dark = resolve_dark(self.cfg.theme);
        apply_menu_theme(dark);
        self.overlay.set_appearance(
            self.cfg.indicator_style,
            self.cfg.indicator_size,
            dark,
            self.cfg.language,
        );
        self.tray
            .update(self.audio.is_muted(), self.audio.is_ptt_held(), self.cfg.language);
        if self.settings.is_visible() {
            let snap = self.snapshot();
            self.settings.update(snap);
        }
    }

    fn open_settings(&mut self) {
        let snap = self.snapshot();
        self.settings.show(snap);
        self.update_meter_timer();
    }

    fn open_settings_tab(&mut self, tab: SettingsTab) {
        let snap = self.snapshot();
        self.settings.show_on_tab(snap, Some(tab));
        self.update_meter_timer();
    }

    fn apply_context_menu_cmd(&mut self, cmd: u32, devices: &[audio::CaptureDeviceInfo]) {
        match cmd {
            CMD_TOGGLE => self.do_toggle(true),
            CMD_SWITCH_MODE => {
                let next = match self.cfg.mode {
                    WorkMode::Toggle => WorkMode::Ptt,
                    WorkMode::Ptt => WorkMode::Toggle,
                };
                self.switch_mode(next);
            }
            CMD_SHOW_INDICATOR => {
                self.cfg.show_indicator = !self.cfg.show_indicator;
                self.overlay.set_visible(self.cfg.show_indicator);
                self.cfg.save();
                self.sync_ui();
            }
            CMD_LOCK_INDICATOR => {
                self.cfg.indicator_locked = !self.cfg.indicator_locked;
                self.overlay.set_locked(self.cfg.indicator_locked);
                self.cfg.save();
                self.sync_ui();
            }
            CMD_SETTINGS => self.open_settings(),
            CMD_QUIT => self.shutdown(),
            CMD_DEV_DEFAULT => self.set_device("default".into()),
            CMD_DEV_ALL => self.set_device("all".into()),
            n if n >= CMD_DEV_SPECIFIC_BASE => {
                if let Some(dev) = devices.get((n - CMD_DEV_SPECIFIC_BASE) as usize) {
                    self.set_device(dev.id.clone());
                }
            }
            _ => {}
        }
    }

    fn set_device(&mut self, target: String) {
        self.cfg.device_target = target.clone();
        self.audio.set_target(&target);
        self.cfg.save();
        self.sync_ui();
    }

    fn handle_settings_actions(&mut self) {
        let actions = self.settings.take_actions();
        for act in actions {
            match act {
                SettingsAction::ToggleMic => self.do_toggle(true),
                SettingsAction::SetMode(m) => self.switch_mode(m),
                SettingsAction::StartRecord(target) => {
                    self.input.start_recording(target);
                    let snap = self.snapshot();
                    self.settings.update(snap);
                }
                SettingsAction::CancelRecord => {
                    self.input.cancel_recording();
                    let snap = self.snapshot();
                    self.settings.update(snap);
                }
                SettingsAction::SetDevice(target) => self.set_device(target),
                SettingsAction::SetShowIndicator(show) => {
                    self.cfg.show_indicator = show;
                    self.overlay.set_visible(show);
                    self.cfg.save();
                    self.sync_ui();
                }
                SettingsAction::SetIndicatorStyle(style) => {
                    self.cfg.indicator_style = style;
                    let dark = resolve_dark(self.cfg.theme);
                    self.overlay.set_appearance(
                        self.cfg.indicator_style,
                        self.cfg.indicator_size,
                        dark,
                        self.cfg.language,
                    );
                    self.cfg.save();
                    self.sync_ui();
                }
                SettingsAction::SetIndicatorSize(size) => {
                    self.cfg.indicator_size = size;
                    let dark = resolve_dark(self.cfg.theme);
                    self.overlay.set_appearance(
                        self.cfg.indicator_style,
                        self.cfg.indicator_size,
                        dark,
                        self.cfg.language,
                    );
                    self.cfg.save();
                    self.sync_ui();
                }
                SettingsAction::SetIndicatorLocked(locked) => {
                    self.cfg.indicator_locked = locked;
                    self.overlay.set_locked(locked);
                    self.cfg.save();
                    self.sync_ui();
                }
                SettingsAction::SetSoundFeedback(on) => {
                    self.cfg.sound_feedback = on;
                    self.cfg.save();
                    if on {
                        self.audio.play_chime(self.audio.is_muted());
                    }
                    self.sync_ui();
                }
                SettingsAction::SetTheme(theme_mode) => {
                    self.cfg.theme = theme_mode;
                    self.cfg.save();
                    self.apply_theme_and_locale_everywhere();
                }
                SettingsAction::SetLanguage(lang) => {
                    self.cfg.language = lang;
                    self.cfg.save();
                    self.apply_theme_and_locale_everywhere();
                }
                SettingsAction::SetAutoStart(on) => {
                    self.cfg.auto_start = on;
                    autostart::sync_auto_start(on, self.cfg.run_as_admin);
                    self.cfg.save();
                    self.sync_ui();
                }
                SettingsAction::SetRunAsAdmin(on) => {
                    self.cfg.run_as_admin = on;
                    if self.cfg.auto_start {
                        autostart::sync_auto_start(true, on);
                    }
                    self.cfg.save();
                    self.sync_ui();
                }
                SettingsAction::SetUnmuteOnExit(on) => {
                    self.cfg.unmute_on_exit = on;
                    self.cfg.save();
                    self.sync_ui();
                }
                SettingsAction::ResetDefaults => {
                    let (x, y) = self.overlay.position();
                    let keep_lang = self.cfg.language;
                    self.cfg = AppConfig {
                        indicator_x: x,
                        indicator_y: y,
                        language: keep_lang,
                        ..AppConfig::default()
                    };
                    autostart::sync_auto_start(false, false);
                    self.audio.set_target(&self.cfg.device_target);
                    self.input.cancel_recording();
                    self.input.update_bindings(
                        self.cfg.mode,
                        self.cfg.parsed_toggle_hotkey(),
                        self.cfg.parsed_ptt_hotkey(),
                    );
                    self.overlay.set_locked(self.cfg.indicator_locked);
                    self.overlay.set_visible(self.cfg.show_indicator);
                    self.apply_theme_and_locale_everywhere();
                    self.cfg.save();
                    self.sync_ui();
                }
                SettingsAction::TabChanged => {
                    self.update_meter_timer();
                }
                SettingsAction::Closed => {
                    self.input.cancel_recording();
                    self.update_meter_timer();
                }
            }
        }
    }

    fn handle_raw_input(&mut self, lparam: LPARAM) {
        let rec_target = self.input.recording_target();
        match self.input.handle_wm_input(lparam) {
            InputAction::None => {}
            InputAction::Toggle => self.do_toggle(true),
            InputAction::PttDown => {
                if self.audio.ptt_press() {
                    self.sync_ui();
                }
            }
            InputAction::PttUp => {
                if self.audio.ptt_release() {
                    self.sync_ui();
                }
            }
            InputAction::Recorded(binding) => {
                let token = binding.to_config_string();
                match rec_target {
                    Some(RecordTarget::Toggle) => self.cfg.toggle_hotkey = token,
                    Some(RecordTarget::Ptt) => self.cfg.ptt_hotkey = token,
                    None => {}
                }
                self.input.update_bindings(
                    self.cfg.mode,
                    self.cfg.parsed_toggle_hotkey(),
                    self.cfg.parsed_ptt_hotkey(),
                );
                self.cfg.save();
                self.sync_ui();
            }
            InputAction::RecordCancelled => {
                if self.settings.is_visible() {
                    let snap = self.snapshot();
                    self.settings.update(snap);
                }
            }
        }
    }

    fn shutdown(&mut self) {
        if self.shutting_down {
            return;
        }
        self.shutting_down = true;
        unsafe {
            if self.meter_timer_active {
                let _ = KillTimer(self.hwnd, TIMER_METER_ID);
                self.meter_timer_active = false;
            }
            if self.tray_click_pending {
                let _ = KillTimer(self.hwnd, TIMER_TRAY_CLICK_ID);
                self.tray_click_pending = false;
            }
        }
        if self.cfg.unmute_on_exit {
            self.audio.unmute();
        }
        let (x, y) = self.overlay.position();
        self.cfg.indicator_x = x;
        self.cfg.indicator_y = y;
        self.cfg.save();
        self.settings.hide();
        self.overlay.set_visible(false);
        self.tray.remove();
        unsafe {
            PostQuitMessage(0);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let allow_multi = args.iter().any(|a| a == "--multi");
    let open_settings_on_start = args.iter().any(|a| a == "--settings");
    let open_appearance_tab = args.iter().any(|a| a == "--appearance");

    let mut instance = if allow_multi {
        None
    } else {
        match SingleInstance::acquire() {
            Some(inst) => Some(inst),
            None => {
                SingleInstance::notify_existing_instance();
                return;
            }
        }
    };

    let mut cfg = AppConfig::load();
    if cfg.run_as_admin && !autostart::is_admin() {
        if let Some(ref mut inst) = instance {
            inst.release();
        }
        if autostart::relaunch_as_admin() {
            return;
        }
        if !allow_multi {
            let Some(reacquired) = SingleInstance::acquire() else {
                return;
            };
            instance = Some(reacquired);
        }
    }

    if cfg.auto_start {
        autostart::sync_auto_start(true, cfg.run_as_admin);
    } else {
        cfg.auto_start = autostart::is_auto_start_enabled(cfg.run_as_admin);
    }

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let dark = resolve_dark(cfg.theme);
    apply_menu_theme(dark);

    let host_hwnd = match create_host_window() {
        Ok(h) => h,
        Err(_) => {
            unsafe { CoUninitialize() };
            return;
        }
    };

    let Ok(d2d) = D2DContext::new().map(Rc::new) else {
        unsafe {
            let _ = DestroyWindow(host_hwnd);
            CoUninitialize();
        }
        return;
    };

    let mut audio = AudioController::new(host_hwnd, &cfg.device_target);
    if cfg.mode == WorkMode::Ptt && !audio.is_muted() {
        audio.mute();
    }

    let input = InputManager::new(
        cfg.mode,
        cfg.parsed_toggle_hotkey(),
        cfg.parsed_ptt_hotkey(),
    );
    let _ = InputManager::register(host_hwnd);

    let tray = TrayIcon::new(host_hwnd, &d2d, cfg.language);
    let win_icon = tray.icon_for_window();

    let Ok(overlay) = FloatingOverlay::new(
        host_hwnd,
        Rc::clone(&d2d),
        cfg.indicator_style,
        cfg.indicator_size,
        dark,
        cfg.language,
        cfg.indicator_locked,
        cfg.indicator_x,
        cfg.indicator_y,
    ) else {
        unsafe {
            let _ = DestroyWindow(host_hwnd);
            CoUninitialize();
        }
        return;
    };

    let initial_snap = SettingsSnapshot {
        cfg: cfg.clone(),
        muted: audio.is_muted(),
        ptt_active: false,
        is_admin: autostart::is_admin(),
        recording: None,
        device_display: audio.target_display_name(cfg.language),
        devices: audio.list_capture_devices(cfg.language),
    };

    let Ok(settings) = SettingsWindow::new(host_hwnd, Rc::clone(&d2d), win_icon, initial_snap)
    else {
        unsafe {
            let _ = DestroyWindow(host_hwnd);
            CoUninitialize();
        }
        return;
    };

    let state = Rc::new(RefCell::new(AppState {
        hwnd: host_hwnd,
        cfg,
        audio,
        input,
        tray,
        overlay,
        settings,
        meter_timer_active: false,
        tray_click_pending: false,
        ignore_next_tray_lup: false,
        menu_open: false,
        shutting_down: false,
    }));

    let state_ptr = Rc::into_raw(Rc::clone(&state));
    unsafe {
        SetWindowLongPtrW(host_hwnd, GWLP_USERDATA, state_ptr as isize);
    }

    {
        let mut st = state.borrow_mut();
        st.overlay.set_visible(st.cfg.show_indicator);
        st.sync_ui();
        if open_appearance_tab {
            st.open_settings_tab(SettingsTab::Appearance);
        } else if open_settings_on_start {
            st.open_settings();
        }
    }

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let ptr = SetWindowLongPtrW(host_hwnd, GWLP_USERDATA, 0);
        if ptr != 0 {
            let _ = Rc::from_raw(ptr as *const RefCell<AppState>);
        }
        drop(state);
        let _ = DestroyWindow(host_hwnd);
        CoUninitialize();
    }

    drop(instance);
}

fn create_host_window() -> windows::core::Result<HWND> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_wndproc),
            hInstance: hinst.into(),
            lpszClassName: HOST_WINDOW_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            HOST_WINDOW_CLASS,
            w!("MicMuteHost"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        )?;
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_APP_SHOW_SETTINGS, MSGFLT_ALLOW, None);
        Ok(hwnd)
    }
}

fn run_context_menu_safe(cell: &RefCell<AppState>) {
    let menu_data = if let Ok(mut st) = cell.try_borrow_mut() {
        if st.menu_open || st.shutting_down {
            return;
        }
        st.menu_open = true;
        let lang = st.cfg.language;
        Some((
            st.hwnd,
            st.cfg.clone(),
            st.audio.is_muted(),
            st.audio.list_capture_devices(lang),
        ))
    } else {
        None
    };

    let Some((hwnd, cfg, muted, devices)) = menu_data else {
        return;
    };

    let cmd = TrayIcon::show_context_menu_popup(hwnd, &cfg, muted, &devices);

    if let Ok(mut st) = cell.try_borrow_mut() {
        st.menu_open = false;
        if cmd != 0 && !st.shutting_down {
            st.apply_context_menu_cmd(cmd, &devices);
        }
    }
}

unsafe extern "system" fn host_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<AppState>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let cell = &*ptr;

    {
        let taskbar_msg = cell
            .try_borrow()
            .map(|st| st.tray.msg_taskbar_created)
            .unwrap_or(0);
        if taskbar_msg != 0 && msg == taskbar_msg {
            if let Ok(mut st) = cell.try_borrow_mut() {
                let muted = st.audio.is_muted();
                let ptt = st.audio.is_ptt_held();
                let lang = st.cfg.language;
                st.tray.add(muted, ptt, lang);
            }
            return LRESULT(0);
        }
    }

    match msg {
        WM_INPUT => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                if !st.shutting_down {
                    st.handle_raw_input(lparam);
                }
            }
            return LRESULT(0);
        }
        WM_APP_AUDIO_CHANGED => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                if !st.shutting_down && st.audio.sync_from_system() {
                    st.sync_ui();
                }
            } else {
                let _ = PostMessageW(hwnd, msg, wparam, lparam);
            }
            return LRESULT(0);
        }
        WM_APP_DEVICES_CHANGED => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                if !st.shutting_down {
                    st.audio.refresh_devices();
                    st.sync_ui();
                }
            } else {
                let _ = PostMessageW(hwnd, msg, wparam, lparam);
            }
            return LRESULT(0);
        }
        WM_APP_SHOW_SETTINGS => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                if !st.shutting_down {
                    st.open_settings();
                }
            } else {
                let _ = PostMessageW(hwnd, msg, wparam, lparam);
            }
            return LRESULT(0);
        }
        WM_APP_OVERLAY_TOGGLE => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                if !st.shutting_down {
                    st.do_toggle(true);
                }
            }
            return LRESULT(0);
        }
        WM_APP_OVERLAY_MENU => {
            run_context_menu_safe(cell);
            return LRESULT(0);
        }
        WM_APP_OVERLAY_MOVED => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                st.cfg.indicator_x = wparam.0 as isize as i32;
                st.cfg.indicator_y = lparam.0 as i32;
                st.cfg.save();
            }
            return LRESULT(0);
        }
        WM_APP_SETTINGS_ACTION => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                if !st.shutting_down {
                    st.handle_settings_actions();
                }
            } else {
                let _ = PostMessageW(hwnd, msg, wparam, lparam);
            }
            return LRESULT(0);
        }
        WM_APP_TRAY => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            match ev {
                WM_LBUTTONUP => {
                    if let Ok(mut st) = cell.try_borrow_mut() {
                        if st.ignore_next_tray_lup {
                            st.ignore_next_tray_lup = false;
                        } else if !st.tray_click_pending {
                            st.tray_click_pending = true;
                            SetTimer(hwnd, TIMER_TRAY_CLICK_ID, TRAY_DBLCLICK_DEFER_MS, None);
                        }
                    }
                }
                WM_LBUTTONDBLCLK => {
                    if let Ok(mut st) = cell.try_borrow_mut() {
                        if st.tray_click_pending {
                            let _ = KillTimer(hwnd, TIMER_TRAY_CLICK_ID);
                            st.tray_click_pending = false;
                        }
                        st.ignore_next_tray_lup = true;
                        st.open_settings();
                    }
                }
                WM_MBUTTONUP => {
                    if let Ok(mut st) = cell.try_borrow_mut() {
                        st.open_settings();
                    }
                }
                WM_RBUTTONUP => {
                    run_context_menu_safe(cell);
                }
                _ => {}
            }
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == TIMER_METER_ID {
                if let Ok(mut st) = cell.try_borrow_mut() {
                    if st.shutting_down {
                        return LRESULT(0);
                    }
                    if st.input.check_stuck_ptt() && st.audio.ptt_release() {
                        st.sync_ui();
                        return LRESULT(0);
                    }
                    let peak = st.audio.peak();
                    st.overlay.update_level(peak);
                    st.settings.update_live_level(peak);
                }
                return LRESULT(0);
            } else if wparam.0 == TIMER_TRAY_CLICK_ID {
                if let Ok(mut st) = cell.try_borrow_mut() {
                    let _ = KillTimer(hwnd, TIMER_TRAY_CLICK_ID);
                    st.tray_click_pending = false;
                    if !st.shutting_down {
                        st.do_toggle(true);
                    }
                }
                return LRESULT(0);
            }
        }
        WM_SETTINGCHANGE => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                if st.cfg.theme == config::ThemeMode::Auto {
                    st.apply_theme_and_locale_everywhere();
                }
            }
        }
        WM_CLOSE => {
            if let Ok(mut st) = cell.try_borrow_mut() {
                st.shutdown();
            }
            return LRESULT(0);
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                if let Ok(mut st) = cell.try_borrow_mut() {
                    st.shutdown();
                }
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}
