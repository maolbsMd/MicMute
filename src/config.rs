use crate::i18n::{strings, Language};
use serde::{Deserialize, Deserializer, Serialize};
use std::fs;
use std::path::PathBuf;

pub const APP_NAME: &str = "MicMute";
pub const APP_VERSION: &str = "3.0.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkMode {
    Toggle,
    Ptt,
}

impl Default for WorkMode {
    fn default() -> Self {
        Self::Toggle
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IndicatorStyle {
    Capsule,
    Orb,
    #[serde(alias = "triangle")]
    Tile,
}

impl Default for IndicatorStyle {
    fn default() -> Self {
        Self::Capsule
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum IndicatorSize {
    Small,
    Medium,
    Large,
}

impl Default for IndicatorSize {
    fn default() -> Self {
        Self::Medium
    }
}

impl IndicatorSize {
    pub fn scale(self) -> f32 {
        match self {
            Self::Small => 0.84,
            Self::Medium => 1.0,
            Self::Large => 1.22,
        }
    }

    pub fn orb_px(self) -> f32 {
        match self {
            Self::Small => 38.0,
            Self::Medium => 46.0,
            Self::Large => 56.0,
        }
    }

    pub fn tile_px(self) -> f32 {
        match self {
            Self::Small => 40.0,
            Self::Medium => 48.0,
            Self::Large => 58.0,
        }
    }
}

/// Backward-compatible deserializer supporting both v3 strings ("small"/"medium"/"large")
/// and v2 integer pixel sizes (48/64/80).
fn deserialize_indicator_size<'de, D>(deserializer: D) -> Result<IndicatorSize, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum SizeCompat {
        Str(String),
        Num(i64),
    }

    match SizeCompat::deserialize(deserializer) {
        Ok(SizeCompat::Str(s)) => match s.to_ascii_lowercase().as_str() {
            "small" => Ok(IndicatorSize::Small),
            "large" => Ok(IndicatorSize::Large),
            _ => Ok(IndicatorSize::Medium),
        },
        Ok(SizeCompat::Num(n)) => {
            if n <= 52 {
                Ok(IndicatorSize::Small)
            } else if n >= 74 {
                Ok(IndicatorSize::Large)
            } else {
                Ok(IndicatorSize::Medium)
            }
        }
        Err(_) => Ok(IndicatorSize::Medium),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Auto,
    Light,
    Dark,
}

impl Default for ThemeMode {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

impl MouseButton {
    pub fn as_vk(self) -> i32 {
        match self {
            Self::Left => 0x01,   // VK_LBUTTON
            Self::Right => 0x02,  // VK_RBUTTON
            Self::Middle => 0x04, // VK_MBUTTON
            Self::X1 => 0x05,     // VK_XBUTTON1
            Self::X2 => 0x06,     // VK_XBUTTON2
        }
    }

    pub fn config_token(self) -> &'static str {
        match self {
            Self::Left => "mouse:left",
            Self::Right => "mouse:right",
            Self::Middle => "mouse:middle",
            Self::X1 => "mouse:x1",
            Self::X2 => "mouse:x2",
        }
    }

    pub fn display_name(self, lang: Language) -> &'static str {
        let s = strings(lang);
        match self {
            Self::Left => s.mouse_left,
            Self::Right => s.mouse_right,
            Self::Middle => s.mouse_middle,
            Self::X1 => s.mouse_x1,
            Self::X2 => s.mouse_x2,
        }
    }

    pub fn from_token(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "middle" => Some(Self::Middle),
            "x1" => Some(Self::X1),
            "x2" => Some(Self::X2),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TriggerKey {
    Key(u16),
    Mouse(MouseButton),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyBinding {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
    pub trigger: TriggerKey,
}

impl HotkeyBinding {
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }

        let mut ctrl = false;
        let mut shift = false;
        let mut alt = false;
        let mut win = false;
        let mut trigger: Option<TriggerKey> = None;

        // Split by '+' while keeping clean normalization for v2 '<ctrl>+<shift>+m' & '<mouse:x2>'
        let parts: Vec<String> = s
            .split('+')
            .map(|p| {
                p.trim()
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_ascii_lowercase()
            })
            .filter(|p| !p.is_empty())
            .collect();

        if parts.is_empty() {
            return None;
        }

        // Single standalone modifier token (e.g. "ralt", "rctrl", "lalt", "rshift")
        if parts.len() == 1 {
            if let Some(tk) = parse_trigger_token(&parts[0]) {
                return Some(Self {
                    ctrl: false,
                    shift: false,
                    alt: false,
                    win: false,
                    trigger: tk,
                });
            }
        }

        for (idx, part) in parts.iter().enumerate() {
            let is_last = idx + 1 == parts.len();
            if !is_last {
                match part.as_str() {
                    "ctrl" | "control" => {
                        ctrl = true;
                        continue;
                    }
                    "shift" => {
                        shift = true;
                        continue;
                    }
                    "alt" | "menu" => {
                        alt = true;
                        continue;
                    }
                    "win" | "cmd" | "super" => {
                        win = true;
                        continue;
                    }
                    _ => {}
                }
            }
            if let Some(tk) = parse_trigger_token(part) {
                trigger = Some(tk);
            }
        }

        trigger.map(|t| Self {
            ctrl,
            shift,
            alt,
            win,
            trigger: t,
        })
    }

    pub fn to_config_string(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("ctrl".into());
        }
        if self.shift {
            parts.push("shift".into());
        }
        if self.alt {
            parts.push("alt".into());
        }
        if self.win {
            parts.push("win".into());
        }
        match self.trigger {
            TriggerKey::Mouse(btn) => parts.push(btn.config_token().into()),
            TriggerKey::Key(vk) => parts.push(vk_to_config_token(vk)),
        }
        parts.join("+")
    }

    pub fn to_display_string(&self, lang: Language) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".into());
        }
        if self.shift {
            parts.push("Shift".into());
        }
        if self.alt {
            parts.push("Alt".into());
        }
        if self.win {
            parts.push("Win".into());
        }
        match self.trigger {
            TriggerKey::Mouse(btn) => parts.push(btn.display_name(lang).into()),
            TriggerKey::Key(vk) => parts.push(vk_to_display_name(vk)),
        }
        parts.join(" + ")
    }
}

fn parse_trigger_token(tok: &str) -> Option<TriggerKey> {
    if let Some(btn_name) = tok.strip_prefix("mouse:") {
        return MouseButton::from_token(btn_name).map(TriggerKey::Mouse);
    }
    if let Some(hex) = tok.strip_prefix("vk:") {
        if let Ok(v) = u16::from_str_radix(hex, 16) {
            return Some(TriggerKey::Key(v));
        }
    }
    token_to_vk(tok).map(TriggerKey::Key)
}

pub fn token_to_vk(tok: &str) -> Option<u16> {
    if tok.len() == 1 {
        let b = tok.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some((b - b'a') as u16 + 0x41);
        }
        if b.is_ascii_digit() {
            return Some((b - b'0') as u16 + 0x30);
        }
    }
    if let Some(num) = tok.strip_prefix('f') {
        if let Ok(n) = num.parse::<u16>() {
            if (1..=24).contains(&n) {
                return Some(0x6F + n);
            }
        }
    }
    if let Some(num) = tok.strip_prefix("num") {
        if let Ok(n) = num.parse::<u16>() {
            if n <= 9 {
                return Some(0x60 + n);
            }
        }
    }
    match tok {
        "space" => Some(0x20),
        "enter" | "return" => Some(0x0D),
        "tab" => Some(0x09),
        "backspace" => Some(0x08),
        "escape" | "esc" => Some(0x1B),
        "capslock" | "caps_lock" | "caps" => Some(0x14),
        "scrolllock" | "scroll_lock" => Some(0x91),
        "numlock" | "num_lock" => Some(0x90),
        "pause" | "break" => Some(0x13),
        "printscreen" | "print_screen" | "prtsc" => Some(0x2C),
        "insert" | "ins" => Some(0x2D),
        "delete" | "del" => Some(0x2E),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" | "page_up" | "pgup" => Some(0x21),
        "pagedown" | "page_down" | "pgdn" => Some(0x22),
        "up" => Some(0x26),
        "down" => Some(0x28),
        "left" => Some(0x25),
        "right" => Some(0x27),
        "lctrl" | "ctrl_l" => Some(0xA2),
        "rctrl" | "ctrl_r" => Some(0xA3),
        "lshift" | "shift_l" => Some(0xA0),
        "rshift" | "shift_r" => Some(0xA1),
        "lalt" | "alt_l" => Some(0xA4),
        "ralt" | "alt_r" => Some(0xA5),
        "lwin" | "win_l" => Some(0x5B),
        "rwin" | "win_r" => Some(0x5C),
        "num*" | "multiply" => Some(0x6A),
        "num+" | "add" => Some(0x6B),
        "num-" | "subtract" => Some(0x6D),
        "num." | "decimal" => Some(0x6E),
        "num/" | "divide" => Some(0x6F),
        "backquote" | "grave" | "`" => Some(0xC0),
        "minus" | "-" => Some(0xBD),
        "equal" | "=" => Some(0xBB),
        "lbracket" | "[" => Some(0xDB),
        "rbracket" | "]" => Some(0xDD),
        "backslash" | "\\" => Some(0xDC),
        "semicolon" | ";" => Some(0xBA),
        "quote" | "'" => Some(0xDE),
        "comma" | "," => Some(0xBC),
        "period" | "." => Some(0xBE),
        "slash" | "/" => Some(0xBF),
        _ => None,
    }
}

pub fn vk_to_config_token(vk: u16) -> String {
    match vk {
        0x41..=0x5A => ((vk as u8 - 0x41 + b'a') as char).to_string(),
        0x30..=0x39 => ((vk as u8 - 0x30 + b'0') as char).to_string(),
        0x70..=0x87 => format!("f{}", vk - 0x6F),
        0x60..=0x69 => format!("num{}", vk - 0x60),
        0x20 => "space".into(),
        0x0D => "enter".into(),
        0x09 => "tab".into(),
        0x08 => "backspace".into(),
        0x1B => "escape".into(),
        0x14 => "capslock".into(),
        0x91 => "scrolllock".into(),
        0x90 => "numlock".into(),
        0x13 => "pause".into(),
        0x2C => "printscreen".into(),
        0x2D => "insert".into(),
        0x2E => "delete".into(),
        0x24 => "home".into(),
        0x23 => "end".into(),
        0x21 => "page_up".into(),
        0x22 => "page_down".into(),
        0x26 => "up".into(),
        0x28 => "down".into(),
        0x25 => "left".into(),
        0x27 => "right".into(),
        0xA2 => "lctrl".into(),
        0xA3 => "rctrl".into(),
        0xA0 => "lshift".into(),
        0xA1 => "rshift".into(),
        0xA4 => "lalt".into(),
        0xA5 => "ralt".into(),
        0x5B => "lwin".into(),
        0x5C => "rwin".into(),
        0x6A => "multiply".into(),
        0x6B => "add".into(),
        0x6D => "subtract".into(),
        0x6E => "decimal".into(),
        0x6F => "divide".into(),
        0xC0 => "grave".into(),
        0xBD => "minus".into(),
        0xBB => "equal".into(),
        0xDB => "lbracket".into(),
        0xDD => "rbracket".into(),
        0xDC => "backslash".into(),
        0xBA => "semicolon".into(),
        0xDE => "quote".into(),
        0xBC => "comma".into(),
        0xBE => "period".into(),
        0xBF => "slash".into(),
        other => format!("vk:{other:02X}"),
    }
}

pub fn vk_to_display_name(vk: u16) -> String {
    match vk {
        0x41..=0x5A => ((vk as u8 - 0x41 + b'A') as char).to_string(),
        0x30..=0x39 => ((vk as u8 - 0x30 + b'0') as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0x20 => "Space".into(),
        0x0D => "Enter".into(),
        0x09 => "Tab".into(),
        0x08 => "Backspace".into(),
        0x1B => "Esc".into(),
        0x14 => "Caps Lock".into(),
        0x91 => "Scroll Lock".into(),
        0x90 => "Num Lock".into(),
        0x13 => "Pause".into(),
        0x2C => "PrtSc".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "PgUp".into(),
        0x22 => "PgDn".into(),
        0x26 => "↑".into(),
        0x28 => "↓".into(),
        0x25 => "←".into(),
        0x27 => "→".into(),
        0xA2 => "Left Ctrl".into(),
        0xA3 => "Right Ctrl".into(),
        0xA0 => "Left Shift".into(),
        0xA1 => "Right Shift".into(),
        0xA4 => "Left Alt".into(),
        0xA5 => "Right Alt".into(),
        0x5B => "Left Win".into(),
        0x5C => "Right Win".into(),
        0x6A => "Num *".into(),
        0x6B => "Num +".into(),
        0x6D => "Num -".into(),
        0x6E => "Num .".into(),
        0x6F => "Num /".into(),
        0xC0 => "`".into(),
        0xBD => "-".into(),
        0xBB => "=".into(),
        0xDB => "[".into(),
        0xDD => "]".into(),
        0xDC => "\\".into(),
        0xBA => ";".into(),
        0xDE => "'".into(),
        0xBC => ",".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        other => format!("Key 0x{other:02X}"),
    }
}

fn default_toggle_hotkey() -> String {
    "ctrl+shift+m".into()
}
fn default_ptt_hotkey() -> String {
    "mouse:x2".into()
}
fn default_device_target() -> String {
    "default".into()
}
fn default_true() -> bool {
    true
}
fn default_pos() -> i32 {
    100
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub mode: WorkMode,
    #[serde(default = "default_toggle_hotkey")]
    pub toggle_hotkey: String,
    #[serde(default = "default_ptt_hotkey")]
    pub ptt_hotkey: String,
    #[serde(default = "default_device_target")]
    pub device_target: String,
    #[serde(default = "default_true")]
    pub show_indicator: bool,
    #[serde(default)]
    pub indicator_style: IndicatorStyle,
    #[serde(default, deserialize_with = "deserialize_indicator_size")]
    pub indicator_size: IndicatorSize,
    #[serde(default)]
    pub indicator_locked: bool,
    #[serde(default = "default_pos")]
    pub indicator_x: i32,
    #[serde(default = "default_pos")]
    pub indicator_y: i32,
    #[serde(default = "default_true")]
    pub sound_feedback: bool,
    #[serde(default = "default_true")]
    pub unmute_on_exit: bool,
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default)]
    pub language: Language,
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default)]
    pub run_as_admin: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            mode: WorkMode::Toggle,
            toggle_hotkey: default_toggle_hotkey(),
            ptt_hotkey: default_ptt_hotkey(),
            device_target: default_device_target(),
            show_indicator: true,
            indicator_style: IndicatorStyle::Capsule,
            indicator_size: IndicatorSize::Medium,
            indicator_locked: false,
            indicator_x: 100,
            indicator_y: 100,
            sound_feedback: true,
            unmute_on_exit: true,
            theme: ThemeMode::Auto,
            language: Language::default(),
            auto_start: false,
            run_as_admin: false,
        }
    }
}

impl AppConfig {
    /// Prefer portable `micmute_settings.json` beside the executable if writable;
    /// otherwise fall back to `%APPDATA%\MicMute\micmute_settings.json`.
    pub fn settings_path() -> PathBuf {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let candidate = dir.join("micmute_settings.json");
                if candidate.exists() || dir_is_writable(dir) {
                    return candidate;
                }
            }
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            let dir = PathBuf::from(appdata).join(APP_NAME);
            let _ = fs::create_dir_all(&dir);
            return dir.join("micmute_settings.json");
        }
        PathBuf::from("micmute_settings.json")
    }

    pub fn load() -> Self {
        let path = Self::settings_path();
        if let Ok(text) = fs::read_to_string(&path) {
            let clean = text.trim_start_matches('\u{FEFF}');
            if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(clean) {
                // Normalize legacy v2 hotkey formats on load
                if let Some(hk) = HotkeyBinding::parse(&cfg.toggle_hotkey) {
                    cfg.toggle_hotkey = hk.to_config_string();
                }
                if let Some(hk) = HotkeyBinding::parse(&cfg.ptt_hotkey) {
                    cfg.ptt_hotkey = hk.to_config_string();
                }
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = Self::settings_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, &json).is_ok() {
                if fs::rename(&tmp, &path).is_err() {
                    let _ = fs::write(&path, &json);
                    let _ = fs::remove_file(&tmp);
                }
            } else {
                let _ = fs::write(&path, &json);
            }
        }
    }

    pub fn parsed_toggle_hotkey(&self) -> Option<HotkeyBinding> {
        HotkeyBinding::parse(&self.toggle_hotkey)
    }

    pub fn parsed_ptt_hotkey(&self) -> Option<HotkeyBinding> {
        HotkeyBinding::parse(&self.ptt_hotkey)
    }
}

fn dir_is_writable(dir: &std::path::Path) -> bool {
    let probe = dir.join(".micmute_write_probe");
    if fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok()
    {
        let _ = fs::remove_file(&probe);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_legacy_v2_and_modern_hotkeys() {
        let hk1 = HotkeyBinding::parse("<ctrl>+<shift>+m").unwrap();
        assert_eq!(hk1.to_config_string(), "ctrl+shift+m");
        assert_eq!(hk1.to_display_string(Language::En), "Ctrl + Shift + M");

        let hk2 = HotkeyBinding::parse("<mouse:x2>").unwrap();
        assert_eq!(hk2.to_config_string(), "mouse:x2");
        assert_eq!(hk2.trigger, TriggerKey::Mouse(MouseButton::X2));
        assert_eq!(hk2.to_display_string(Language::ZhHans), "鼠标侧键 2 (X2)");
        assert_eq!(hk2.to_display_string(Language::Ja), "マウス側面 2 (X2)");

        let hk3 = HotkeyBinding::parse("ctrl+alt+space").unwrap();
        assert_eq!(hk3.to_config_string(), "ctrl+alt+space");
        assert_eq!(hk3.trigger, TriggerKey::Key(0x20));

        let hk4 = HotkeyBinding::parse("ralt").unwrap();
        assert!(!hk4.alt);
        assert_eq!(hk4.trigger, TriggerKey::Key(0xA5));
        assert_eq!(hk4.to_display_string(Language::En), "Right Alt");
    }

    #[test]
    fn migrates_v2_json_cleanly() {
        let legacy = "\u{FEFF}{\n\
            \"mode\": \"ptt\",\n\
            \"toggle_hotkey\": \"<ctrl>+<shift>+m\",\n\
            \"ptt_hotkey\": \"<mouse:x2>\",\n\
            \"indicator_size\": 48,\n\
            \"show_indicator\": true\n\
        }";
        let cfg: AppConfig = serde_json::from_str(legacy.trim_start_matches('\u{FEFF}')).unwrap();
        assert_eq!(cfg.mode, WorkMode::Ptt);
        assert_eq!(cfg.indicator_size, IndicatorSize::Small);
        assert!(cfg.sound_feedback);
    }
}
