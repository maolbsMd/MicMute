use crate::audio::CaptureDeviceInfo;
use crate::config::{AppConfig, WorkMode};
use crate::d2d::{pcwstr, to_wide_null, D2DContext};
use crate::theme::rgba;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, PostMessageW,
    RegisterWindowMessageW, SetForegroundWindow, SetMenuDefaultItem, TrackPopupMenuEx, HICON,
    MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_NULL,
};

pub const WM_APP_TRAY: u32 = WM_APP + 1;
const TRAY_UID: u32 = 1;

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

pub struct TrayIcon {
    hwnd: HWND,
    icon_on: HICON,
    icon_muted: HICON,
    icon_ptt: HICON,
    added: bool,
    pub msg_taskbar_created: u32,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, d2d: &D2DContext) -> Self {
        let icon_on = d2d
            .render_tray_icon(rgba(52, 204, 114, 1.0), rgba(36, 166, 92, 1.0), false)
            .unwrap_or_default();
        let icon_muted = d2d
            .render_tray_icon(rgba(242, 84, 78, 1.0), rgba(212, 54, 48, 1.0), true)
            .unwrap_or_default();
        let icon_ptt = d2d
            .render_tray_icon(rgba(255, 168, 28, 1.0), rgba(226, 132, 10, 1.0), false)
            .unwrap_or_default();

        let msg_taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };

        let mut tray = Self {
            hwnd,
            icon_on,
            icon_muted,
            icon_ptt,
            added: false,
            msg_taskbar_created,
        };
        tray.add(false, false);
        tray
    }

    pub fn icon_for_window(&self) -> HICON {
        self.icon_on
    }

    pub fn add(&mut self, muted: bool, ptt_active: bool) {
        let nid = self.build_nid(muted, ptt_active);
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                self.added = true;
            }
        }
    }

    pub fn update(&mut self, muted: bool, ptt_active: bool) {
        if !self.added {
            self.add(muted, ptt_active);
            return;
        }
        let nid = self.build_nid(muted, ptt_active);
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

    fn build_nid(&self, muted: bool, ptt_active: bool) -> NOTIFYICONDATAW {
        let icon = if muted {
            self.icon_muted
        } else if ptt_active {
            self.icon_ptt
        } else {
            self.icon_on
        };

        let tip_str = if muted {
            "MicMute — 已靜音"
        } else if ptt_active {
            "MicMute — 按住說話中"
        } else {
            "MicMute — 麥克風已開啟"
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
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return 0;
            };

            let state_txt = to_wide_null(if muted {
                "麥克風：已靜音（點擊開啟）"
            } else {
                "麥克風：已開啟（點擊靜音）"
            });
            let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE as usize, pcwstr(&state_txt));

            let mode_txt = to_wide_null(match cfg.mode {
                WorkMode::Toggle => "切換為「按住說話 (PTT)」模式",
                WorkMode::Ptt => "切換為「切換靜音」模式",
            });
            let _ = AppendMenuW(menu, MF_STRING, CMD_SWITCH_MODE as usize, pcwstr(&mode_txt));

            // Device selection submenu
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
                let t_def = to_wide_null("預設麥克風（自動跟隨系統）");
                let t_all = to_wide_null("所有錄音設備");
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
                let sub_lbl = to_wide_null("控制設備");
                let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, pcwstr(&sub_lbl));
            }

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

            let show_lbl = to_wide_null("顯示浮動指示器");
            let show_flag = if cfg.show_indicator {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            let _ = AppendMenuW(menu, show_flag, CMD_SHOW_INDICATOR as usize, pcwstr(&show_lbl));

            let lock_lbl = to_wide_null("鎖定指示器（滑鼠穿透）");
            let lock_flag = if cfg.indicator_locked {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            let _ = AppendMenuW(menu, lock_flag, CMD_LOCK_INDICATOR as usize, pcwstr(&lock_lbl));

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

            let set_lbl = to_wide_null("設定…");
            let _ = AppendMenuW(menu, MF_STRING, CMD_SETTINGS as usize, pcwstr(&set_lbl));
            let _ = SetMenuDefaultItem(menu, CMD_SETTINGS, 0);

            let quit_lbl = to_wide_null("退出 MicMute");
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
