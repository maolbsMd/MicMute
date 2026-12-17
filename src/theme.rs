use crate::config::ThemeMode;
use windows::core::{w, PCSTR, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
};

const PERSONALIZE_SUBKEY: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
const APPS_USE_LIGHT_THEME: PCWSTR = w!("AppsUseLightTheme");

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: D2D1_COLOR_F,
    pub card: D2D1_COLOR_F,
    pub card_border: D2D1_COLOR_F,
    pub divider: D2D1_COLOR_F,
    pub text_primary: D2D1_COLOR_F,
    pub text_secondary: D2D1_COLOR_F,
    pub text_muted: D2D1_COLOR_F,
    pub accent: D2D1_COLOR_F,
    pub accent_soft: D2D1_COLOR_F,
    pub active_green: D2D1_COLOR_F,
    pub mute_red: D2D1_COLOR_F,
    pub ptt_amber: D2D1_COLOR_F,
    pub control_bg: D2D1_COLOR_F,
    pub control_hover: D2D1_COLOR_F,
    pub segment_bg: D2D1_COLOR_F,
    pub segment_active: D2D1_COLOR_F,
    pub toggle_off: D2D1_COLOR_F,
    pub white: D2D1_COLOR_F,
}

#[inline]
pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: (r as f32) / 255.0,
        g: (g as f32) / 255.0,
        b: (b as f32) / 255.0,
        a,
    }
}

pub fn system_uses_dark_theme() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PERSONALIZE_SUBKEY,
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
        .is_ok()
        {
            let mut value: u32 = 1;
            let mut size = std::mem::size_of::<u32>() as u32;
            let ok = RegQueryValueExW(
                hkey,
                APPS_USE_LIGHT_THEME,
                None,
                None,
                Some(&mut value as *mut u32 as *mut u8),
                Some(&mut size),
            )
            .is_ok();
            let _ = RegCloseKey(hkey);
            if ok {
                return value == 0;
            }
        }
    }
    true
}

pub fn resolve_dark(mode: ThemeMode) -> bool {
    match mode {
        ThemeMode::Auto => system_uses_dark_theme(),
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
    }
}

pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            dark: true,
            bg: rgba(14, 14, 18, 1.0),
            card: rgba(28, 28, 32, 1.0),
            card_border: rgba(255, 255, 255, 0.08),
            divider: rgba(255, 255, 255, 0.08),
            text_primary: rgba(245, 245, 247, 1.0),
            text_secondary: rgba(168, 168, 178, 1.0),
            text_muted: rgba(120, 120, 130, 1.0),
            accent: rgba(10, 132, 255, 1.0),
            accent_soft: rgba(10, 132, 255, 0.18),
            active_green: rgba(48, 209, 88, 1.0),
            mute_red: rgba(255, 69, 58, 1.0),
            ptt_amber: rgba(255, 159, 10, 1.0),
            control_bg: rgba(44, 44, 50, 1.0),
            control_hover: rgba(58, 58, 66, 1.0),
            segment_bg: rgba(40, 40, 46, 1.0),
            segment_active: rgba(68, 68, 76, 1.0),
            toggle_off: rgba(66, 66, 74, 1.0),
            white: rgba(255, 255, 255, 1.0),
        }
    } else {
        Palette {
            dark: false,
            bg: rgba(242, 242, 247, 1.0),
            card: rgba(255, 255, 255, 1.0),
            card_border: rgba(0, 0, 0, 0.07),
            divider: rgba(0, 0, 0, 0.07),
            text_primary: rgba(24, 24, 28, 1.0),
            text_secondary: rgba(104, 104, 114, 1.0),
            text_muted: rgba(142, 142, 152, 1.0),
            accent: rgba(0, 122, 255, 1.0),
            accent_soft: rgba(0, 122, 255, 0.12),
            active_green: rgba(52, 199, 89, 1.0),
            mute_red: rgba(255, 59, 48, 1.0),
            ptt_amber: rgba(255, 149, 0, 1.0),
            control_bg: rgba(240, 240, 245, 1.0),
            control_hover: rgba(229, 229, 236, 1.0),
            segment_bg: rgba(232, 232, 238, 1.0),
            segment_active: rgba(255, 255, 255, 1.0),
            toggle_off: rgba(209, 209, 214, 1.0),
            white: rgba(255, 255, 255, 1.0),
        }
    }
}

/// Apply Windows 11 dark/light seamless titlebar & rounded window corners to a top-level HWND.
pub fn apply_window_theme(hwnd: HWND, dark: bool) {
    unsafe {
        let dark_val: i32 = if dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        // COLORREF is 0x00BBGGRR: match exact window canvas color (#0E0E12 dark / #F2F2F7 light)
        let caption_color: u32 = if dark { 0x0012_0E0E } else { 0x00F7_F2F2 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption_color as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let text_color: u32 = if dark { 0x00F7_F5F5 } else { 0x001C_1818 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            &text_color as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
    }
}

/// Configure Win10/11 native popup menus (uxtheme ordinals 135 & 136) for dark/light mode.
pub fn apply_menu_theme(dark: bool) {
    unsafe {
        let Ok(module) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        // Ordinal 135: SetPreferredAppMode(PreferredAppMode)
        // 0 = Default, 1 = AllowDark, 2 = ForceDark, 3 = ForceLight
        if let Some(proc_fn) = GetProcAddress(module, PCSTR(135usize as *const u8)) {
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(proc_fn);
            set_mode(if dark { 2 } else { 3 });
        }
        // Ordinal 136: FlushMenuThemes()
        if let Some(flush_fn) = GetProcAddress(module, PCSTR(136usize as *const u8)) {
            let flush: extern "system" fn() = std::mem::transmute(flush_fn);
            flush();
        }
    }
}
