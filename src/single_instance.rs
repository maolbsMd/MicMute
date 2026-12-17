use crate::i18n::{strings, Language};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenMutexW, SYNCHRONIZATION_ACCESS_RIGHTS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, MessageBoxW, PostMessageW, MB_ICONINFORMATION, MB_OK, WM_APP,
};

pub const HOST_WINDOW_CLASS: PCWSTR = w!("MicMuteV3HostClass");
pub const WM_APP_SHOW_SETTINGS: u32 = WM_APP + 20;

const SYNCHRONIZE: u32 = 0x0010_0000;
const MUTEX_NAMES: [PCWSTR; 2] = [w!("Global\\MicMuteTool"), w!("Local\\MicMuteTool")];

pub struct SingleInstance {
    handle: Option<HANDLE>,
}

impl SingleInstance {
    /// Acquire cross-privilege single-instance mutex.
    /// Returns `Some(SingleInstance)` if this is the first instance,
    /// or `None` if another instance is already running.
    pub fn acquire() -> Option<Self> {
        unsafe {
            // Probe with OpenMutexW(SYNCHRONIZE) first so we detect elevated instances
            // without tripping on ERROR_ACCESS_DENIED (5) from CreateMutexW.
            for &name in &MUTEX_NAMES {
                if let Ok(h) = OpenMutexW(SYNCHRONIZATION_ACCESS_RIGHTS(SYNCHRONIZE), false, name) {
                    if !h.is_invalid() {
                        let _ = CloseHandle(h);
                        return None;
                    }
                }
            }

            // Create and hold the mutex (fallback from Global\ to Local\ if restricted).
            for &name in &MUTEX_NAMES {
                if let Ok(h) = CreateMutexW(None, false, name) {
                    if !h.is_invalid() {
                        if GetLastError() == ERROR_ALREADY_EXISTS {
                            let _ = CloseHandle(h);
                            return None;
                        }
                        return Some(Self { handle: Some(h) });
                    }
                }
            }
            None
        }
    }

    /// Release the mutex explicitly (e.g., right before relaunching as admin).
    pub fn release(&mut self) {
        if let Some(h) = self.handle.take() {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }

    /// Notify an already-running instance to show Settings; fall back to an info box.
    pub fn notify_existing_instance() {
        unsafe {
            if let Ok(hwnd) = FindWindowW(HOST_WINDOW_CLASS, PCWSTR::null()) {
                if !hwnd.0.is_null() {
                    if PostMessageW(hwnd, WM_APP_SHOW_SETTINGS, WPARAM(0), LPARAM(0)).is_ok() {
                        return;
                    }
                }
            }
            let msg = HSTRING::from(strings(Language::detect_system()).already_running);
            MessageBoxW(
                None,
                &msg,
                w!("MicMute"),
                MB_OK | MB_ICONINFORMATION,
            );
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        self.release();
    }
}
