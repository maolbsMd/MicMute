use crate::config::{HotkeyBinding, MouseButton, TriggerKey, WorkMode};
use std::mem::size_of;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, MAPVK_VSC_TO_VK_EX, VK_CONTROL, VK_ESCAPE, VK_LCONTROL,
    VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    RI_KEY_BREAK, RI_KEY_E0, RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_4_UP, RI_MOUSE_BUTTON_5_DOWN,
    RI_MOUSE_BUTTON_5_UP, RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_LEFT_BUTTON_UP,
    RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_UP, RI_MOUSE_RIGHT_BUTTON_DOWN,
    RI_MOUSE_RIGHT_BUTTON_UP,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputAction {
    None,
    Toggle,
    PttDown,
    PttUp,
    Recorded(HotkeyBinding),
    RecordCancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordTarget {
    Toggle,
    Ptt,
}

pub struct InputManager {
    mode: WorkMode,
    toggle_binding: Option<HotkeyBinding>,
    ptt_binding: Option<HotkeyBinding>,
    pressed_keys: [bool; 256],
    pressed_mouse: [bool; 6],
    ptt_active: bool,
    recording: Option<RecordTarget>,
    record_candidate_mod: Option<u16>,
    record_had_other_key: bool,
}

impl InputManager {
    pub fn new(
        mode: WorkMode,
        toggle_binding: Option<HotkeyBinding>,
        ptt_binding: Option<HotkeyBinding>,
    ) -> Self {
        Self {
            mode,
            toggle_binding,
            ptt_binding,
            pressed_keys: [false; 256],
            pressed_mouse: [false; 6],
            ptt_active: false,
            recording: None,
            record_candidate_mod: None,
            record_had_other_key: false,
        }
    }

    /// Register global background keyboard & mouse Raw Input (`RIDEV_INPUTSINK`).
    /// Completely asynchronous (never delays gaming mouse movement like `WH_MOUSE_LL`).
    pub fn register(hwnd: HWND) -> bool {
        let devices = [
            RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x06, // Keyboard
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
            RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x02, // Mouse
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
        ];
        unsafe { RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32).is_ok() }
    }

    pub fn update_bindings(
        &mut self,
        mode: WorkMode,
        toggle_binding: Option<HotkeyBinding>,
        ptt_binding: Option<HotkeyBinding>,
    ) {
        self.mode = mode;
        self.toggle_binding = toggle_binding;
        self.ptt_binding = ptt_binding;
        self.ptt_active = false;
    }

    pub fn start_recording(&mut self, target: RecordTarget) {
        self.recording = Some(target);
        self.record_candidate_mod = None;
        self.record_had_other_key = false;
        self.ptt_active = false;
    }

    pub fn cancel_recording(&mut self) {
        self.recording = None;
        self.record_candidate_mod = None;
        self.record_had_other_key = false;
    }

    pub fn recording_target(&self) -> Option<RecordTarget> {
        self.recording
    }

    pub fn is_ptt_active(&self) -> bool {
        self.ptt_active
    }

    /// Process a single `WM_INPUT` message on the main thread with zero heap allocation.
    pub fn handle_wm_input(&mut self, lparam: LPARAM) -> InputAction {
        let mut raw = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let read = unsafe {
            GetRawInputData(
                HRAWINPUT(lparam.0 as *mut _),
                RID_INPUT,
                Some(&mut raw as *mut RAWINPUT as *mut _),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if read == u32::MAX || read == 0 {
            return InputAction::None;
        }

        if raw.header.dwType == RIM_TYPEMOUSE.0 {
            let flags = unsafe { raw.data.mouse.Anonymous.Anonymous.usButtonFlags } as u32;
            // Ultra-fast exit for pure mouse movement (1000Hz–8000Hz gaming mice)
            if flags == 0 {
                return InputAction::None;
            }
            return self.process_mouse_flags(flags);
        }

        if raw.header.dwType == RIM_TYPEKEYBOARD.0 {
            let kb = unsafe { raw.data.keyboard };
            let raw_vk = kb.VKey;
            if raw_vk == 0 || raw_vk == 0xFF {
                return InputAction::None;
            }
            let flags = kb.Flags as u32;
            let is_up = (flags & RI_KEY_BREAK) != 0;
            let is_e0 = (flags & RI_KEY_E0) != 0;
            let vk = normalize_vk(raw_vk, kb.MakeCode, is_e0);
            if vk >= 256 {
                return InputAction::None;
            }
            return self.process_key(vk, !is_up);
        }

        InputAction::None
    }

    /// Safety guard: if Windows swallowed a key-up event (e.g., UAC prompt or Win+L),
    /// verify the physical key state via `GetAsyncKeyState` and auto-release stuck PTT.
    pub fn check_stuck_ptt(&mut self) -> bool {
        if !self.ptt_active {
            return false;
        }
        let Some(ref binding) = self.ptt_binding else {
            self.ptt_active = false;
            return true;
        };
        let trigger_down = match binding.trigger {
            TriggerKey::Key(vk) => is_vk_physically_down(vk as i32),
            TriggerKey::Mouse(btn) => is_vk_physically_down(btn.as_vk()),
        };
        let mods_ok = (!binding.ctrl || is_ctrl_physically_down())
            && (!binding.shift || is_shift_physically_down())
            && (!binding.alt || is_alt_physically_down())
            && (!binding.win || is_win_physically_down());

        if !trigger_down || !mods_ok {
            self.ptt_active = false;
            self.pressed_keys.fill(false);
            self.pressed_mouse.fill(false);
            return true;
        }
        false
    }

    fn process_mouse_flags(&mut self, flags: u32) -> InputAction {
        let events = [
            (MouseButton::Left, RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_LEFT_BUTTON_UP),
            (MouseButton::Right, RI_MOUSE_RIGHT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_UP),
            (MouseButton::Middle, RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_UP),
            (MouseButton::X1, RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_4_UP),
            (MouseButton::X2, RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_BUTTON_5_UP),
        ];

        for (btn, down_mask, up_mask) in events {
            let idx = mouse_idx(btn);
            if (flags & down_mask) != 0 {
                let was_down = self.pressed_mouse[idx];
                self.pressed_mouse[idx] = true;
                if !was_down {
                    let act = self.on_mouse_edge(btn, true);
                    if act != InputAction::None {
                        return act;
                    }
                }
            }
            if (flags & up_mask) != 0 {
                let was_down = self.pressed_mouse[idx];
                self.pressed_mouse[idx] = false;
                if was_down {
                    let act = self.on_mouse_edge(btn, false);
                    if act != InputAction::None {
                        return act;
                    }
                }
            }
        }
        InputAction::None
    }

    fn on_mouse_edge(&mut self, btn: MouseButton, down: bool) -> InputAction {
        if self.recording.is_some() {
            if down {
                // Ignore bare Left Click so clicking UI controls doesn't hijack the binding
                if btn == MouseButton::Left && !self.any_modifier_down() {
                    return InputAction::None;
                }
                self.record_had_other_key = true;
                let binding = HotkeyBinding {
                    ctrl: self.ctrl_down(),
                    shift: self.shift_down(),
                    alt: self.alt_down(),
                    win: self.win_down(),
                    trigger: TriggerKey::Mouse(btn),
                };
                self.cancel_recording();
                return InputAction::Recorded(binding);
            }
            return InputAction::None;
        }

        self.evaluate_binding_event(TriggerKey::Mouse(btn), down)
    }

    fn process_key(&mut self, vk: u16, down: bool) -> InputAction {
        let idx = vk as usize;
        let was_down = self.pressed_keys[idx];
        self.pressed_keys[idx] = down;

        // Ignore OS auto-repeat makes
        if down && was_down {
            return InputAction::None;
        }
        if !down && !was_down {
            return InputAction::None;
        }

        if self.recording.is_some() {
            return self.process_recording_key(vk, down);
        }

        self.evaluate_binding_event(TriggerKey::Key(vk), down)
    }

    fn process_recording_key(&mut self, vk: u16, down: bool) -> InputAction {
        if down && vk == VK_ESCAPE.0 {
            self.cancel_recording();
            return InputAction::RecordCancelled;
        }

        if is_modifier_vk(vk) {
            if down {
                if self.record_candidate_mod.is_none() {
                    self.record_candidate_mod = Some(vk);
                    self.record_had_other_key = false;
                } else {
                    // Multiple modifiers pressed together; wait for non-modifier key
                    self.record_had_other_key = true;
                }
            } else if self.record_candidate_mod == Some(vk) && !self.record_had_other_key {
                // User tapped a single standalone modifier (e.g. Right Alt / Right Ctrl)
                let binding = HotkeyBinding {
                    ctrl: false,
                    shift: false,
                    alt: false,
                    win: false,
                    trigger: TriggerKey::Key(vk),
                };
                self.cancel_recording();
                return InputAction::Recorded(binding);
            }
            return InputAction::None;
        }

        if down {
            self.record_had_other_key = true;
            let binding = HotkeyBinding {
                ctrl: self.ctrl_down(),
                shift: self.shift_down(),
                alt: self.alt_down(),
                win: self.win_down(),
                trigger: TriggerKey::Key(vk),
            };
            self.cancel_recording();
            return InputAction::Recorded(binding);
        }

        InputAction::None
    }

    fn evaluate_binding_event(&mut self, key: TriggerKey, down: bool) -> InputAction {
        match self.mode {
            WorkMode::Toggle => {
                if !down {
                    return InputAction::None;
                }
                let Some(ref binding) = self.toggle_binding else {
                    return InputAction::None;
                };
                if key == binding.trigger && self.modifiers_match(binding) {
                    return InputAction::Toggle;
                }
                InputAction::None
            }
            WorkMode::Ptt => {
                let Some(binding) = self.ptt_binding.clone() else {
                    return InputAction::None;
                };
                if down {
                    if !self.ptt_active && self.is_binding_fully_pressed(&binding) {
                        self.ptt_active = true;
                        return InputAction::PttDown;
                    }
                } else if self.ptt_active && !self.is_binding_fully_pressed(&binding) {
                    self.ptt_active = false;
                    return InputAction::PttUp;
                }
                InputAction::None
            }
        }
    }

    fn is_binding_fully_pressed(&self, binding: &HotkeyBinding) -> bool {
        let trigger_down = match binding.trigger {
            TriggerKey::Key(vk) => self.pressed_keys[vk as usize],
            TriggerKey::Mouse(btn) => self.pressed_mouse[mouse_idx(btn)],
        };
        if !trigger_down {
            return false;
        }
        self.modifiers_match(binding)
    }

    /// Match modifiers smartly:
    /// - If the binding has NO modifiers (e.g. `Mouse X2`, `F8`, `Right Alt`),
    ///   allow triggering even if the user holds Shift/Ctrl (e.g., sprinting/crouching in a game!).
    /// - If the binding HAS modifiers (e.g. `Ctrl + Shift + M`), require exact modifier match
    ///   so it never accidentally collides with `Ctrl + Alt + Shift + M`.
    fn modifiers_match(&self, b: &HotkeyBinding) -> bool {
        let has_mods = b.ctrl || b.shift || b.alt || b.win;
        if !has_mods {
            return true;
        }
        self.ctrl_down() == b.ctrl
            && self.shift_down() == b.shift
            && self.alt_down() == b.alt
            && self.win_down() == b.win
    }

    fn ctrl_down(&self) -> bool {
        self.pressed_keys[VK_LCONTROL.0 as usize] || self.pressed_keys[VK_RCONTROL.0 as usize]
    }
    fn shift_down(&self) -> bool {
        self.pressed_keys[VK_LSHIFT.0 as usize] || self.pressed_keys[VK_RSHIFT.0 as usize]
    }
    fn alt_down(&self) -> bool {
        self.pressed_keys[VK_LMENU.0 as usize] || self.pressed_keys[VK_RMENU.0 as usize]
    }
    fn win_down(&self) -> bool {
        self.pressed_keys[VK_LWIN.0 as usize] || self.pressed_keys[VK_RWIN.0 as usize]
    }
    fn any_modifier_down(&self) -> bool {
        self.ctrl_down() || self.shift_down() || self.alt_down() || self.win_down()
    }
}

fn mouse_idx(btn: MouseButton) -> usize {
    match btn {
        MouseButton::Left => 1,
        MouseButton::Right => 2,
        MouseButton::Middle => 3,
        MouseButton::X1 => 4,
        MouseButton::X2 => 5,
    }
}

fn is_modifier_vk(vk: u16) -> bool {
    matches!(
        vk,
        x if x == VK_LCONTROL.0
            || x == VK_RCONTROL.0
            || x == VK_LSHIFT.0
            || x == VK_RSHIFT.0
            || x == VK_LMENU.0
            || x == VK_RMENU.0
            || x == VK_LWIN.0
            || x == VK_RWIN.0
    )
}

fn normalize_vk(raw_vk: u16, make_code: u16, is_e0: bool) -> u16 {
    if raw_vk == VK_SHIFT.0 {
        let mapped = unsafe { MapVirtualKeyW(make_code as u32, MAPVK_VSC_TO_VK_EX) } as u16;
        if mapped == VK_RSHIFT.0 {
            return VK_RSHIFT.0;
        }
        return VK_LSHIFT.0;
    }
    if raw_vk == VK_CONTROL.0 {
        return if is_e0 { VK_RCONTROL.0 } else { VK_LCONTROL.0 };
    }
    if raw_vk == VK_MENU.0 {
        return if is_e0 { VK_RMENU.0 } else { VK_LMENU.0 };
    }
    raw_vk
}

fn is_vk_physically_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}
fn is_ctrl_physically_down() -> bool {
    is_vk_physically_down(VK_LCONTROL.0 as i32) || is_vk_physically_down(VK_RCONTROL.0 as i32)
}
fn is_shift_physically_down() -> bool {
    is_vk_physically_down(VK_LSHIFT.0 as i32) || is_vk_physically_down(VK_RSHIFT.0 as i32)
}
fn is_alt_physically_down() -> bool {
    is_vk_physically_down(VK_LMENU.0 as i32) || is_vk_physically_down(VK_RMENU.0 as i32)
}
fn is_win_physically_down() -> bool {
    is_vk_physically_down(VK_LWIN.0 as i32) || is_vk_physically_down(VK_RWIN.0 as i32)
}
