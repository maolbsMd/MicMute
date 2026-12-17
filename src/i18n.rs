use serde::{Deserialize, Serialize};
use windows::core::{w, PCWSTR};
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

    pub fn native_name(self) -> &'static str {
        match self {
            Language::ZhHans => "简体中文",
            Language::ZhHant => "繁體中文",
            Language::En => "English",
            Language::Ja => "日本語",
        }
    }

    pub fn dwrite_locale(self) -> PCWSTR {
        match self {
            Language::ZhHans => w!("zh-CN"),
            Language::ZhHant => w!("zh-TW"),
            Language::En => w!("en-US"),
            Language::Ja => w!("ja-JP"),
        }
    }
}

pub struct Strings {
    pub settings_window_title: &'static str,
    pub already_running: &'static str,

    // Status
    pub status_on: &'static str,
    pub status_muted: &'static str,
    pub status_talking: &'static str,
    pub tip_on: &'static str,
    pub tip_muted: &'static str,
    pub tip_talking: &'static str,
    pub badge_on: &'static str,
    pub badge_muted: &'static str,
    pub badge_talking: &'static str,

    // Tabs
    pub tab_control: &'static str,
    pub tab_appearance: &'static str,

    // Section headers
    pub sec_controls: &'static str,
    pub sec_system: &'static str,
    pub sec_indicator: &'static str,
    pub sec_look: &'static str,

    // Control rows
    pub row_mode: &'static str,
    pub mode_toggle: &'static str,
    pub mode_ptt: &'static str,
    pub row_toggle_hk: &'static str,
    pub row_ptt_hk: &'static str,
    pub hk_unset: &'static str,
    pub hk_recording: &'static str,
    pub row_device: &'static str,
    pub dev_default: &'static str,
    pub dev_default_menu: &'static str,
    pub dev_all: &'static str,
    pub dev_disconnected: &'static str,
    pub dev_unnamed: &'static str,

    // Indicator rows
    pub row_show_indicator: &'static str,
    pub row_indicator_style: &'static str,
    pub style_capsule: &'static str,
    pub style_triangle: &'static str,
    pub row_indicator_size: &'static str,
    pub size_small: &'static str,
    pub size_medium: &'static str,
    pub size_large: &'static str,
    pub row_lock_indicator: &'static str,
    pub sub_lock_indicator: &'static str,
    pub preview_caption: &'static str,

    // System & Appearance rows
    pub row_sound: &'static str,
    pub row_theme: &'static str,
    pub theme_auto: &'static str,
    pub theme_light: &'static str,
    pub theme_dark: &'static str,
    pub row_language: &'static str,
    pub row_autostart: &'static str,
    pub row_admin: &'static str,
    pub sub_admin: &'static str,
    pub row_unmute_exit: &'static str,

    // Footer
    pub footer_admin: &'static str,
    pub footer_standard: &'static str,
    pub btn_reset: &'static str,
    pub btn_done: &'static str,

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

    status_on: "已开启",
    status_muted: "已静音",
    status_talking: "说话中",
    tip_on: "MicMute — 麦克风已开启",
    tip_muted: "MicMute — 已静音",
    tip_talking: "MicMute — 按住说话中",
    badge_on: "ON",
    badge_muted: "MUTE",
    badge_talking: "TALK",

    tab_control: "控制与系统",
    tab_appearance: "外观与指示器",

    sec_controls: "麦克风与快捷键",
    sec_system: "行为与启动",
    sec_indicator: "浮动指示器",
    sec_look: "外观与语言",

    row_mode: "工作模式",
    mode_toggle: "切换静音",
    mode_ptt: "按住说话",
    row_toggle_hk: "切换快捷键",
    row_ptt_hk: "按住说话键",
    hk_unset: "未设置",
    hk_recording: "按下按键或侧键… (ESC 取消)",
    row_device: "控制设备",
    dev_default: "默认麦克风",
    dev_default_menu: "默认麦克风（跟随系统）",
    dev_all: "所有录音设备",
    dev_disconnected: "默认麦克风（原设备未连接）",
    dev_unnamed: "未命名麦克风",

    row_show_indicator: "显示浮动指示器",
    row_indicator_style: "指示器样式",
    style_capsule: "灵动胶囊",
    style_triangle: "三角形",
    row_indicator_size: "指示器大小",
    size_small: "小",
    size_medium: "中",
    size_large: "大",
    row_lock_indicator: "锁定并鼠标穿透",
    sub_lock_indicator: "锁定后不阻挡游戏与底层窗口点击",
    preview_caption: "实时预览 · 点击上方状态胶囊可测试静音",

    row_sound: "切换提示音",
    row_theme: "外观主题",
    theme_auto: "跟随系统",
    theme_light: "浅色",
    theme_dark: "深色",
    row_language: "界面语言",
    row_autostart: "开机自动启动",
    row_admin: "管理员身份启动",
    sub_admin: "修复管理员窗口与部分游戏内热键失效",
    row_unmute_exit: "退出时自动解除静音",

    footer_admin: "管理员权限 · 更改已即时生效",
    footer_standard: "标准权限 · 更改已即时生效",
    btn_reset: "恢复默认",
    btn_done: "完成",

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

    status_on: "已開啟",
    status_muted: "已靜音",
    status_talking: "說話中",
    tip_on: "MicMute — 麥克風已開啟",
    tip_muted: "MicMute — 已靜音",
    tip_talking: "MicMute — 按住說話中",
    badge_on: "ON",
    badge_muted: "MUTE",
    badge_talking: "TALK",

    tab_control: "控制與系統",
    tab_appearance: "外觀與指示器",

    sec_controls: "麥克風與快捷鍵",
    sec_system: "行為與啟動",
    sec_indicator: "浮動指示器",
    sec_look: "外觀與語言",

    row_mode: "工作模式",
    mode_toggle: "切換靜音",
    mode_ptt: "按住說話",
    row_toggle_hk: "切換快捷鍵",
    row_ptt_hk: "按住說話鍵",
    hk_unset: "未設定",
    hk_recording: "按下按鍵或側鍵… (ESC 取消)",
    row_device: "控制設備",
    dev_default: "預設麥克風",
    dev_default_menu: "預設麥克風（跟隨系統）",
    dev_all: "所有錄音設備",
    dev_disconnected: "預設麥克風（原設備未連接）",
    dev_unnamed: "未命名麥克風",

    row_show_indicator: "顯示浮動指示器",
    row_indicator_style: "指示器樣式",
    style_capsule: "靈動膠囊",
    style_triangle: "三角形",
    row_indicator_size: "指示器大小",
    size_small: "小",
    size_medium: "中",
    size_large: "大",
    row_lock_indicator: "鎖定並滑鼠穿透",
    sub_lock_indicator: "鎖定後不阻擋遊戲與底層視窗點擊",
    preview_caption: "即時預覽 · 點擊上方狀態膠囊可測試靜音",

    row_sound: "切換提示音",
    row_theme: "外觀主題",
    theme_auto: "跟隨系統",
    theme_light: "淺色",
    theme_dark: "深色",
    row_language: "介面語言",
    row_autostart: "開機自動啟動",
    row_admin: "管理員身份啟動",
    sub_admin: "修復管理員視窗與部分遊戲內熱鍵失效",
    row_unmute_exit: "退出時自動解除靜音",

    footer_admin: "管理員權限 · 變更已即時生效",
    footer_standard: "標準權限 · 變更已即時生效",
    btn_reset: "恢復預設",
    btn_done: "完成",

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

    status_on: "Active",
    status_muted: "Muted",
    status_talking: "Talking",
    tip_on: "MicMute — Microphone Active",
    tip_muted: "MicMute — Muted",
    tip_talking: "MicMute — Push-to-Talk",
    badge_on: "ON",
    badge_muted: "MUTE",
    badge_talking: "TALK",

    tab_control: "Control",
    tab_appearance: "Appearance",

    sec_controls: "MICROPHONE & SHORTCUTS",
    sec_system: "BEHAVIOR & STARTUP",
    sec_indicator: "FLOATING INDICATOR",
    sec_look: "APPEARANCE & LANGUAGE",

    row_mode: "Mode",
    mode_toggle: "Toggle",
    mode_ptt: "Push-to-Talk",
    row_toggle_hk: "Toggle Shortcut",
    row_ptt_hk: "Push-to-Talk Key",
    hk_unset: "Not Set",
    hk_recording: "Press any key… (ESC to cancel)",
    row_device: "Input Device",
    dev_default: "System Default",
    dev_default_menu: "System Default (Follow Windows)",
    dev_all: "All Microphones",
    dev_disconnected: "System Default (Disconnected)",
    dev_unnamed: "Unnamed Microphone",

    row_show_indicator: "Show Floating Indicator",
    row_indicator_style: "Style",
    style_capsule: "Capsule",
    style_triangle: "Triangle",
    row_indicator_size: "Size",
    size_small: "S",
    size_medium: "M",
    size_large: "L",
    row_lock_indicator: "Lock & Click-Through",
    sub_lock_indicator: "Pass clicks through to games and windows",
    preview_caption: "Live preview · Click status pill above to test",

    row_sound: "Sound Feedback",
    row_theme: "Appearance",
    theme_auto: "Auto",
    theme_light: "Light",
    theme_dark: "Dark",
    row_language: "Language",
    row_autostart: "Launch at Login",
    row_admin: "Run as Administrator",
    sub_admin: "Fixes hotkeys in elevated apps & games",
    row_unmute_exit: "Unmute on Quit",

    footer_admin: "Administrator · Changes apply instantly",
    footer_standard: "Standard · Changes apply instantly",
    btn_reset: "Reset",
    btn_done: "Done",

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

    status_on: "オン",
    status_muted: "ミュート中",
    status_talking: "通話中",
    tip_on: "MicMute — マイクオン",
    tip_muted: "MicMute — ミュート中",
    tip_talking: "MicMute — プッシュトゥトーク",
    badge_on: "ON",
    badge_muted: "MUTE",
    badge_talking: "TALK",

    tab_control: "コントロール",
    tab_appearance: "外観・表示",

    sec_controls: "マイクとショートカット",
    sec_system: "動作と起動",
    sec_indicator: "フローティング表示",
    sec_look: "外観と言語",

    row_mode: "動作モード",
    mode_toggle: "切替",
    mode_ptt: "押して話す",
    row_toggle_hk: "切替ショートカット",
    row_ptt_hk: "PTT キー",
    hk_unset: "未設定",
    hk_recording: "キーまたは側面ボタンを入力… (ESC)",
    row_device: "入力デバイス",
    dev_default: "システム既定",
    dev_default_menu: "システム既定（自動追従）",
    dev_all: "すべてのマイク",
    dev_disconnected: "システム既定（未接続）",
    dev_unnamed: "名称未設定のマイク",

    row_show_indicator: "フローティング表示を有効",
    row_indicator_style: "スタイル",
    style_capsule: "カプセル",
    style_triangle: "トライアングル",
    row_indicator_size: "サイズ",
    size_small: "小",
    size_medium: "中",
    size_large: "大",
    row_lock_indicator: "ロック（クリック透過）",
    sub_lock_indicator: "ゲームや背面ウィンドウの操作を妨げません",
    preview_caption: "ライブプレビュー · 上部ステータスで切替テスト可能",

    row_sound: "効果音フィードバック",
    row_theme: "外観モード",
    theme_auto: "自動",
    theme_light: "ライト",
    theme_dark: "ダーク",
    row_language: "表示言語",
    row_autostart: "ログイン時に起動",
    row_admin: "管理者権限で起動",
    sub_admin: "管理者権限アプリ・一部ゲームでの反応を改善",
    row_unmute_exit: "終了時にミュート解除",

    footer_admin: "管理者権限 · 変更は即時反映されます",
    footer_standard: "標準権限 · 変更は即時反映されます",
    btn_reset: "初期化",
    btn_done: "完了",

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
