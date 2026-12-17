use std::os::windows::process::CommandExt;
use std::process::Command;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};
use windows::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = w!("MicMute");
const TASK_NAME: &str = "MicMuteAutoStart";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin().as_bool() }
}

/// Relaunch the current executable with UAC elevation ("runas"),
/// properly forwarding only CLI arguments after `argv[0]`.
pub fn relaunch_as_admin() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let exe_w = HSTRING::from(exe.as_os_str());
    let params_str: String = std::env::args()
        .skip(1)
        .map(|a| format!("\"{}\"", a.replace('"', "\\\"")))
        .collect::<Vec<_>>()
        .join(" ");
    let params_w = HSTRING::from(&params_str);
    let params_ptr = if params_str.is_empty() {
        PCWSTR::null()
    } else {
        PCWSTR(params_w.as_ptr())
    };

    unsafe {
        let res = ShellExecuteW(
            None,
            w!("runas"),
            &exe_w,
            params_ptr,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        // ShellExecuteW returns > 32 on success
        (res.0 as isize) > 32
    }
}

/// Synchronize autostart state with both `HKCU\...\Run` and Task Scheduler:
/// - Non-admin autostart uses `HKCU\Run`.
/// - Admin autostart uses Task Scheduler (`/RL HIGHEST /SC ONLOGON`) when running elevated
///   so Windows launches MicMute cleanly at login without a UAC popup.
pub fn sync_auto_start(enable: bool, run_as_admin: bool) {
    if !enable {
        remove_registry_run();
        remove_scheduled_task();
        return;
    }

    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe_path = exe.to_string_lossy().to_string();

    if run_as_admin && is_admin() {
        // Elevated scheduled task avoids UAC dialog on every Windows boot
        remove_registry_run();
        if !create_scheduled_task(&exe_path) {
            // Fallback to HKCU\Run if Task Scheduler service is disabled
            set_registry_run(&exe_path);
        }
    } else {
        remove_scheduled_task();
        set_registry_run(&exe_path);
    }
}

pub fn is_auto_start_enabled(check_scheduled_task: bool) -> bool {
    has_registry_run() || (check_scheduled_task && has_scheduled_task())
}

fn set_registry_run(exe_path: &str) {
    let cmd = format!("\"{exe_path}\"");
    let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = unsafe {
        std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * std::mem::size_of::<u16>())
    };
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_SET_VALUE, &mut hkey).is_ok() {
            let _ = RegSetValueExW(hkey, VALUE_NAME, 0, REG_SZ, Some(bytes));
            let _ = RegCloseKey(hkey);
        }
    }
}

fn remove_registry_run() {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_SET_VALUE, &mut hkey).is_ok() {
            let _ = RegDeleteValueW(hkey, VALUE_NAME);
            let _ = RegCloseKey(hkey);
        }
    }
}

fn has_registry_run() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_QUERY_VALUE, &mut hkey).is_ok() {
            let exists = RegQueryValueExW(hkey, VALUE_NAME, None, None, None, None).is_ok();
            let _ = RegCloseKey(hkey);
            return exists;
        }
    }
    false
}

fn create_scheduled_task(exe_path: &str) -> bool {
    let tr = format!("\"{exe_path}\"");
    Command::new("schtasks.exe")
        .args([
            "/Create",
            "/TN",
            TASK_NAME,
            "/TR",
            &tr,
            "/SC",
            "ONLOGON",
            "/RL",
            "HIGHEST",
            "/F",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn remove_scheduled_task() {
    let _ = Command::new("schtasks.exe")
        .args(["/Delete", "/TN", TASK_NAME, "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

fn has_scheduled_task() -> bool {
    Command::new("schtasks.exe")
        .args(["/Query", "/TN", TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}
