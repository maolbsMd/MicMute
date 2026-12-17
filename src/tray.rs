use crate::audio::CaptureDeviceInfo;
use crate::config::{AppConfig, WorkMode};
use crate::d2d::{pcwstr, to_wide_null};
use crate::i18n::{strings, Language};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, DestroyIcon, DestroyMenu,
    GetCursorPos, LoadImageW, PostMessageW, RegisterWindowMessageW, SetForegroundWindow,
    SetMenuDefaultItem, TrackPopupMenuEx, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LR_DEFAULTSIZE,
    LR_SHARED, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_NULL,
};

pub const WM_APP_TRAY: u32 = WM_APP + 1;
const TRAY_UID: u32 = 1;

const TRAY_ON_PNG: &[u8] = include_bytes!("../assets/tray_on.png");
const TRAY_MUTED_PNG: &[u8] = include_bytes!("../assets/tray_muted.png");
const TRAY_PTT_PNG: &[u8] = include_bytes!("../assets/tray_ptt.png");

// Context menu command IDs
pub const CMD_TOGGLE: u32 = 1001;
pub const CMD_SWITCH_MODE: u32 = 1002;
pub const CMD_SHOW_INDICATOR: u32 = 1003;
pub const CMD_LOCK_INDICATOR: u32 = 1004;
pub const CMD_SETTINGS: u32 = 1005;
pub const CMD_QUIT: u32 = 1006;
pub const CMD_DEV_DEFAULT: u32 = 2000;
pub const CMD_DEV_ALL: u32 = 2001;
pub const CMD_DEV_SPECIFIC_BASE: u32 = 2100;

fn hicon_from_png_bytes(bytes: &[u8]) -> HICON {
    unsafe {
        CreateIconFromResourceEx(bytes, true, 0x0003_0000, 0, 0, LR_DEFAULTCOLOR).unwrap_or_default()
    }
}

pub struct TrayIcon {
    hwnd: HWND,
    icon_on: HICON,
    icon_muted: HICON,
    icon_ptt: HICON,
    app_icon: HICON,
    added: bool,
    pub msg_taskbar_created: u32,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, lang: Language) -> Self {
        let icon_on = hicon_from_png_bytes(TRAY_ON_PNG);
        let icon_muted = hicon_from_png_bytes(TRAY_MUTED_PNG);
        let icon_ptt = hicon_from_png_bytes(TRAY_PTT_PNG);

        // Load embedded high-res 2026 Nano Banana studio app icon (resource ID 1 from build.rs)
        let app_icon = unsafe {
            GetModuleHandleW(None)
                .ok()
                .and_then(|hinst| {
                    LoadImageW(
                        hinst,
                        PCWSTR(1usize as *const u16),
                        IMAGE_ICON,
                        0,
                        0,
                        LR_DEFAULTSIZE | LR_SHARED,
                    )
                    .ok()
                })
                .map(|h| HICON(h.0))
                .filter(|h| !h.is_invalid())
                .unwrap_or(icon_on)
        };

        let msg_taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };

        let mut tray = Self {
            hwnd,
            icon_on,
            icon_muted,
            icon_ptt,
            app_icon,
            added: false,
            msg_taskbar_created,
        };
        tray.add(false, false, lang);
        tray
    }

    pub fn icon_for_window(&self) -> HICON {
        self.app_icon
    }

    pub fn add(&mut self, muted: bool, ptt_active: bool, lang: Language) {
        let nid = self.build_nid(muted, ptt_active, lang);
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                self.added = true;
            }
        }
    }

    pub fn update(&mut self, muted: bool, ptt_active: bool, lang: Language) {
        if !self.added {
            self.add(muted, ptt_active, lang);
            return;
        }
        let nid = self.build_nid(muted, ptt_active, lang);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn remove(&mut self) {
        if self.added {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_UID,
                ..Default::default()
            };
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
    }

    fn build_nid(&self, muted: bool, ptt_active: bool, lang: Language) -> NOTIFYICONDATAW {
        let icon = if muted {
            self.icon_muted
        } else if ptt_active {
            self.icon_ptt
        } else {
            self.icon_on
        };

        let s = strings(lang);
        let tip_str = if muted {
            s.tip_muted
        } else if ptt_active {
            s.tip_talking
        } else {
            s.tip_on
        };

        let mut sz_tip = [0u16; 128];
        for (i, ch) in tip_str.encode_utf16().take(127).enumerate() {
            sz_tip[i] = ch;
        }

        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_UID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: icon,
            szTip: sz_tip,
            ..Default::default()
        }
    }

    /// Show the native themed context menu at the current cursor position and return the chosen command ID.
    /// Free function so callers NEVER hold a `RefCell` borrow across `TrackPopupMenuEx`'s modal loop.
    pub fn show_context_menu_popup(
        hwnd: HWND,
        cfg: &AppConfig,
        muted: bool,
        devices: &[CaptureDeviceInfo],
    ) -> u32 {
        let s = strings(cfg.language);
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return 0;
            };

            let state_txt = to_wide_null(if muted {
                s.tray_state_muted
            } else {
                s.tray_state_on
            });
            let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE as usize, pcwstr(&state_txt));

            let mode_txt = to_wide_null(match cfg.mode {
                WorkMode::Toggle => s.tray_switch_to_ptt,
                WorkMode::Ptt => s.tray_switch_to_toggle,
            });
            let _ = AppendMenuW(menu, MF_STRING, CMD_SWITCH_MODE as usize, pcwstr(&mode_txt));

            if let Ok(sub) = CreatePopupMenu() {
                let def_flag = if cfg.device_target == "default" {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING | MF_UNCHECKED
                };
                let all_flag = if cfg.device_target == "all" {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING | MF_UNCHECKED
                };
                let t_def = to_wide_null(s.dev_default_menu);
                let t_all = to_wide_null(s.dev_all);
                let _ = AppendMenuW(sub, def_flag, CMD_DEV_DEFAULT as usize, pcwstr(&t_def));
                let _ = AppendMenuW(sub, all_flag, CMD_DEV_ALL as usize, pcwstr(&t_all));
                if !devices.is_empty() {
                    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, None);
                    for (i, dev) in devices.iter().enumerate() {
                        let flag = if cfg.device_target == dev.id {
                            MF_STRING | MF_CHECKED
                        } else {
                            MF_STRING | MF_UNCHECKED
                        };
                        let name_w = to_wide_null(&dev.name);
                        let _ = AppendMenuW(
                            sub,
                            flag,
                            (CMD_DEV_SPECIFIC_BASE + i as u32) as usize,
                            pcwstr(&name_w),
                        );
                    }
                }
                let sub_lbl = to_wide_null(s.tray_devices);
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, pcwstr(&sub_lbl));
            }

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

            let show_lbl = to_wide_null(s.tray_show_indicator);
            let show_flag = if cfg.show_indicator {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            let _ = AppendMenuW(menu, show_flag, CMD_SHOW_INDICATOR as usize, pcwstr(&show_lbl));

            let lock_lbl = to_wide_null(s.tray_lock_indicator);
            let lock_flag = if cfg.indicator_locked {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            let _ = AppendMenuW(menu, lock_flag, CMD_LOCK_INDICATOR as usize, pcwstr(&lock_lbl));

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

            let set_lbl = to_wide_null(s.tray_settings);
            let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS as usize, pcwstr(&set_lbl));
            let _ = SetMenuDefaultItem(menu, CMD_SETTINGS, 0);

            let quit_lbl = to_wide_null(s.tray_quit);
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT as usize, pcwstr(&quit_lbl));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);

            let cmd = TrackPopupMenuEx(
                menu,
                (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD).0,
                pt.x,
                pt.y,
                hwnd,
                None,
            );
            let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            cmd.0 as u32
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
        unsafe {
            if !self.icon_on.is_invalid() {
                let _ = DestroyIcon(self.icon_on);
            }
            if !self.icon_muted.is_invalid() {
                let _ = DestroyIcon(self.icon_muted);
            }
            if !self.icon_ptt.is_invalid() {
                let _ = DestroyIcon(self.icon_ptt);
            }
        }
    }
}
