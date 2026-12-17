use crate::config::ThemeMode;
use windows::core::{w, PCSTR, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

const PERSONALIZE_SUBKEY: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
const APPS_USE_LIGHT_THEME: PCWSTR = w!("AppsUseLightTheme");

/// Authentic Apple iOS / macOS 26 system palette tokens.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: D2D1_COLOR_F,
    pub card: D2D1_COLOR_F,
    pub card_shadow: D2D1_COLOR_F,
    pub card_border: D2D1_COLOR_F,
    pub card_specular: D2D1_COLOR_F,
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
    pub segment_shadow: D2D1_COLOR_F,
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

#[inline]
pub fn lerp_color(a: D2D1_COLOR_F, b: D2D1_COLOR_F, t: f32) -> D2D1_COLOR_F {
    let t = t.clamp(0.0, 1.0);
    D2D1_COLOR_F {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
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

/// Respect Windows Accessibility "Animation effects" setting (`prefers-reduced-motion`).
pub fn prefers_reduced_motion() -> bool {
    unsafe {
        let mut enabled = BOOL(1);
        if SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut enabled as *mut BOOL as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
        {
            return !enabled.as_bool();
        }
    }
    false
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
            bg: rgba(0, 0, 0, 1.0),
            card: rgba(28, 28, 30, 1.0),
            card_shadow: rgba(0, 0, 0, 0.45),
            card_border: rgba(255, 255, 255, 0.08),
            card_specular: rgba(255, 255, 255, 0.14),
            divider: rgba(84, 84, 88, 0.52),
            text_primary: rgba(255, 255, 255, 1.0),
            text_secondary: rgba(174, 174, 178, 1.0),
            text_muted: rgba(142, 142, 147, 1.0),
            accent: rgba(10, 132, 255, 1.0),
            accent_soft: rgba(10, 132, 255, 0.18),
            active_green: rgba(48, 209, 88, 1.0),
            mute_red: rgba(255, 69, 58, 1.0),
            ptt_amber: rgba(255, 159, 10, 1.0),
            control_bg: rgba(44, 44, 46, 1.0),
            control_hover: rgba(58, 58, 62, 1.0),
            segment_bg: rgba(118, 118, 128, 0.24),
            segment_active: rgba(72, 72, 78, 1.0),
            segment_shadow: rgba(0, 0, 0, 0.30),
            toggle_off: rgba(120, 120, 128, 0.36),
            white: rgba(255, 255, 255, 1.0),
        }
    } else {
        Palette {
            dark: false,
            bg: rgba(242, 242, 247, 1.0),
            card: rgba(255, 255, 255, 1.0),
            card_shadow: rgba(0, 0, 0, 0.045),
            card_border: rgba(0, 0, 0, 0.055),
            card_specular: rgba(255, 255, 255, 0.90),
            divider: rgba(60, 60, 67, 0.12),
            text_primary: rgba(28, 28, 30, 1.0),
            text_secondary: rgba(99, 99, 102, 1.0),
            text_muted: rgba(142, 142, 147, 1.0),
            accent: rgba(0, 122, 255, 1.0),
            accent_soft: rgba(0, 122, 255, 0.12),
            active_green: rgba(52, 199, 89, 1.0),
            mute_red: rgba(255, 59, 48, 1.0),
            ptt_amber: rgba(255, 149, 0, 1.0),
            control_bg: rgba(242, 242, 247, 1.0),
            control_hover: rgba(229, 229, 234, 1.0),
            segment_bg: rgba(118, 118, 128, 0.12),
            segment_active: rgba(255, 255, 255, 1.0),
            segment_shadow: rgba(0, 0, 0, 0.10),
            toggle_off: rgba(120, 120, 128, 0.24),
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
        // COLORREF is 0x00BBGGRR: match exact Apple canvas (#000000 OLED dark / #F2F2F7 iOS light)
        let caption_color: u32 = if dark { 0x0000_0000 } else { 0x00F7_F2F2 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption_color as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
        let text_color: u32 = if dark { 0x00FF_FFFF } else { 0x001E_1C1C };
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
        if let Some(proc_fn) = GetProcAddress(module, PCSTR(135usize as *const u8)) {
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(proc_fn);
            set_mode(if dark { 2 } else { 3 });
        }
        if let Some(flush_fn) = GetProcAddress(module, PCSTR(136usize as *const u8)) {
            let flush: extern "system" fn() = std::mem::transmute(flush_fn);
            flush();
        }
    }
}
