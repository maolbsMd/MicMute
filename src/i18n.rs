use serde::{Deserialize, Serialize};
use windows::Win32::Globalization::GetUserDefaultUILanguage;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[serde(rename = "zh-CN")]
    ZhHans,
    #[serde(rename = "zh-TW")]
    ZhHant,
    #[serde(rename = "en")]
    En,
    #[serde(rename = "ja")]
    Ja,
}

impl Default for Language {
    fn default() -> Self {
        Self::detect_system()
    }
}

impl Language {
    /// Detect initial language from Windows user UI locale.
    pub fn detect_system() -> Self {
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        let primary = lang_id & 0x03FF;
        match primary {
            0x04 => {
                // Chinese: 0x0804 (zh-CN), 0x1004 (zh-SG) -> Simplified; else Traditional
                if lang_id == 0x0804 || lang_id == 0x1004 {
                    Language::ZhHans
                } else {
                    Language::ZhHant
                }
            }
            0x11 => Language::Ja,
            _ => Language::En,
        }
    }
}

pub struct Strings {
    pub settings_window_title: &'static str,
    pub already_running: &'static str,

    // Tray tooltips
    pub tip_on: &'static str,
    pub tip_muted: &'static str,
    pub tip_talking: &'static str,

    // Device names
    pub dev_default: &'static str,
    pub dev_default_menu: &'static str,
    pub dev_all: &'static str,
    pub dev_disconnected: &'static str,
    pub dev_unnamed: &'static str,

    // Tray menu
    pub tray_state_muted: &'static str,
    pub tray_state_on: &'static str,
    pub tray_switch_to_ptt: &'static str,
    pub tray_switch_to_toggle: &'static str,
    pub tray_devices: &'static str,
    pub tray_show_indicator: &'static str,
    pub tray_lock_indicator: &'static str,
    pub tray_settings: &'static str,
    pub tray_quit: &'static str,

    // Mouse buttons
    pub mouse_left: &'static str,
    pub mouse_right: &'static str,
    pub mouse_middle: &'static str,
    pub mouse_x1: &'static str,
    pub mouse_x2: &'static str,
}

pub fn strings(lang: Language) -> &'static Strings {
    match lang {
        Language::ZhHans => &ZH_HANS,
        Language::ZhHant => &ZH_HANT,
        Language::En => &EN,
        Language::Ja => &JA,
    }
}

static ZH_HANS: Strings = Strings {
    settings_window_title: "MicMute 设置",
    already_running: "MicMute 已在运行中。\n请检查系统托盘图标。",

    tip_on: "MicMute — 麦克风已开启",
    tip_muted: "MicMute — 已静音",
    tip_talking: "MicMute — 按住说话中",

    dev_default: "默认麦克风",
    dev_default_menu: "默认麦克风（跟随系统）",
    dev_all: "所有录音设备",
    dev_disconnected: "默认麦克风（原设备未连接）",
    dev_unnamed: "未命名麦克风",

    tray_state_muted: "麦克风：已静音（点击开启）",
    tray_state_on: "麦克风：已开启（点击静音）",
    tray_switch_to_ptt: "切换为「按住说话 (PTT)」",
    tray_switch_to_toggle: "切换为「切换静音」",
    tray_devices: "控制设备",
    tray_show_indicator: "显示浮动指示器",
    tray_lock_indicator: "锁定指示器（鼠标穿透）",
    tray_settings: "设置…",
    tray_quit: "退出 MicMute",

    mouse_left: "鼠标左键",
    mouse_right: "鼠标右键",
    mouse_middle: "鼠标中键",
    mouse_x1: "鼠标侧键 1 (X1)",
    mouse_x2: "鼠标侧键 2 (X2)",
};

static ZH_HANT: Strings = Strings {
    settings_window_title: "MicMute 設定",
    already_running: "MicMute 已在執行中。\n請檢查系統匣圖示。",

    tip_on: "MicMute — 麥克風已開啟",
    tip_muted: "MicMute — 已靜音",
    tip_talking: "MicMute — 按住說話中",

    dev_default: "預設麥克風",
    dev_default_menu: "預設麥克風（跟隨系統）",
    dev_all: "所有錄音設備",
    dev_disconnected: "預設麥克風（原設備未連接）",
    dev_unnamed: "未命名麥克風",

    tray_state_muted: "麥克風：已靜音（點擊開啟）",
    tray_state_on: "麥克風：已開啟（點擊靜音）",
    tray_switch_to_ptt: "切換為「按住說話 (PTT)」",
    tray_switch_to_toggle: "切換為「切換靜音」",
    tray_devices: "控制設備",
    tray_show_indicator: "顯示浮動指示器",
    tray_lock_indicator: "鎖定指示器（滑鼠穿透）",
    tray_settings: "設定…",
    tray_quit: "退出 MicMute",

    mouse_left: "滑鼠左鍵",
    mouse_right: "滑鼠右鍵",
    mouse_middle: "滑鼠中鍵",
    mouse_x1: "滑鼠側鍵 1 (X1)",
    mouse_x2: "滑鼠側鍵 2 (X2)",
};

static EN: Strings = Strings {
    settings_window_title: "MicMute Settings",
    already_running: "MicMute is already running.\nCheck the system tray.",

    tip_on: "MicMute — Microphone Active",
    tip_muted: "MicMute — Muted",
    tip_talking: "MicMute — Push-to-Talk",

    dev_default: "System Default",
    dev_default_menu: "System Default (Follow Windows)",
    dev_all: "All Microphones",
    dev_disconnected: "System Default (Disconnected)",
    dev_unnamed: "Unnamed Microphone",

    tray_state_muted: "Microphone: Muted (Click to Unmute)",
    tray_state_on: "Microphone: Active (Click to Mute)",
    tray_switch_to_ptt: "Switch to Push-to-Talk",
    tray_switch_to_toggle: "Switch to Toggle Mode",
    tray_devices: "Input Device",
    tray_show_indicator: "Show Floating Indicator",
    tray_lock_indicator: "Lock Indicator (Click-Through)",
    tray_settings: "Settings…",
    tray_quit: "Quit MicMute",

    mouse_left: "Left Click",
    mouse_right: "Right Click",
    mouse_middle: "Middle Click",
    mouse_x1: "Mouse X1",
    mouse_x2: "Mouse X2",
};

static JA: Strings = Strings {
    settings_window_title: "MicMute 設定",
    already_running: "MicMute はすでに起動しています。\nシステムトレイをご確認ください。",

    tip_on: "MicMute — マイクオン",
    tip_muted: "MicMute — ミュート中",
    tip_talking: "MicMute — プッシュトゥトーク",

    dev_default: "システム既定",
    dev_default_menu: "システム既定（自動追従）",
    dev_all: "すべてのマイク",
    dev_disconnected: "システム既定（未接続）",
    dev_unnamed: "名称未設定のマイク",

    tray_state_muted: "マイク：ミュート中（クリックで解除）",
    tray_state_on: "マイク：オン（クリックでミュート）",
    tray_switch_to_ptt: "「押して話す (PTT)」に切替",
    tray_switch_to_toggle: "「ミュート切替」モードに切替",
    tray_devices: "入力デバイス",
    tray_show_indicator: "フローティング表示",
    tray_lock_indicator: "位置をロック（透過）",
    tray_settings: "設定…",
    tray_quit: "MicMute を終了",

    mouse_left: "左クリック",
    mouse_right: "右クリック",
    mouse_middle: "中クリック",
    mouse_x1: "マウス側面 1 (X1)",
    mouse_x2: "マウス側面 2 (X2)",
};
