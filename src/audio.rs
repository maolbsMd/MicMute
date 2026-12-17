use crate::i18n::{strings, Language};
use std::collections::HashSet;
use std::f32::consts::PI;
use windows::core::{implement, GUID, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
    IAudioMeterInformation,
};
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, PlaySoundW,
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, DEVICE_STATE_ACTIVE, SND_ASYNC, SND_MEMORY,
    SND_NODEFAULT,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_APP_AUDIO_CHANGED: u32 = WM_APP + 10;
pub const WM_APP_DEVICES_CHANGED: u32 = WM_APP + 11;

// PKEY_Device_FriendlyName = {a45c254e-df1c-4efd-8020-67d146a850e0}, pid 14
const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

#[derive(Debug, Clone)]
pub struct CaptureDeviceInfo {
    pub id: String,
    pub name: String,
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeChangeCallback {
    hwnd: isize,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeChangeCallback_Impl {
    fn OnNotify(&self, _pnotify: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        unsafe {
            let _ = PostMessageW(
                HWND(self.hwnd as *mut _),
                WM_APP_AUDIO_CHANGED,
                WPARAM(0),
                LPARAM(0),
            );
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceNotificationClient {
    hwnd: isize,
}

impl IMMNotificationClient_Impl for DeviceNotificationClient_Impl {
    fn OnDeviceStateChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _dwnewstate: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        self.post_refresh();
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        self.post_refresh();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        self.post_refresh();
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        _role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eCapture {
            self.post_refresh();
        }
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

impl DeviceNotificationClient {
    fn post_refresh(&self) {
        unsafe {
            let _ = PostMessageW(
                HWND(self.hwnd as *mut _),
                WM_APP_DEVICES_CHANGED,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

struct ManagedEndpoint {
    #[allow(dead_code)]
    id: String,
    volume: IAudioEndpointVolume,
    meter: Option<IAudioMeterInformation>,
    callback: IAudioEndpointVolumeCallback,
}

pub struct AudioController {
    hwnd: HWND,
    enumerator: Option<IMMDeviceEnumerator>,
    notification_client: Option<IMMNotificationClient>,
    endpoints: Vec<ManagedEndpoint>,
    target: String,
    muted: bool,
    ptt_held: bool,
    ptt_was_muted: bool,
    chime_mute: Vec<u8>,
    chime_unmute: Vec<u8>,
}

impl AudioController {
    pub fn new(hwnd: HWND, target: &str) -> Self {
        let enumerator: Option<IMMDeviceEnumerator> = unsafe {
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()
        };

        let notification_client = if let Some(ref en) = enumerator {
            let client: IMMNotificationClient = DeviceNotificationClient {
                hwnd: hwnd.0 as isize,
            }
            .into();
            unsafe {
                if en.RegisterEndpointNotificationCallback(&client).is_ok() {
                    Some(client)
                } else {
                    None
                }
            }
        } else {
            None
        };

        let mut ctrl = Self {
            hwnd,
            enumerator,
            notification_client,
            endpoints: Vec::new(),
            target: target.to_string(),
            muted: false,
            ptt_held: false,
            ptt_was_muted: false,
            chime_mute: build_chime_wav(523.25, 392.00),   // Soft C5 -> G4
            chime_unmute: build_chime_wav(493.88, 659.25), // Soft B4 -> E5
        };
        ctrl.refresh_devices();
        ctrl
    }

    pub fn set_target(&mut self, target: &str) {
        if self.target != target {
            self.target = target.to_string();
            self.refresh_devices();
        }
    }

    /// List all currently active capture (microphone) endpoints with friendly names.
    pub fn list_capture_devices(&self, lang: Language) -> Vec<CaptureDeviceInfo> {
        let Some(ref en) = self.enumerator else {
            return Vec::new();
        };
        let unnamed = strings(lang).dev_unnamed;
        let mut out = Vec::new();
        unsafe {
            let Ok(coll) = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) else {
                return out;
            };
            let count = coll.GetCount().unwrap_or(0);
            for i in 0..count {
                if let Ok(dev) = coll.Item(i) {
                    if let Some(info) = device_info(&dev, unnamed) {
                        out.push(info);
                    }
                }
            }
        }
        out
    }

    pub fn target_display_name(&self, lang: Language) -> String {
        let s = strings(lang);
        match self.target.as_str() {
            "default" => s.dev_default.into(),
            "all" => s.dev_all.into(),
            id => self
                .list_capture_devices(lang)
                .into_iter()
                .find(|d| d.id == id)
                .map(|d| d.name)
                .unwrap_or_else(|| s.dev_disconnected.into()),
        }
    }

    /// Rebuild cached endpoints and re-attach `IAudioEndpointVolumeCallback`.
    /// Called only on startup, target change, or `IMMNotificationClient` device events.
    pub fn refresh_devices(&mut self) {
        self.clear_endpoints();

        let Some(ref en) = self.enumerator else {
            return;
        };

        let mut devices: Vec<(String, IMMDevice)> = Vec::new();
        let mut seen = HashSet::new();

        unsafe {
            match self.target.as_str() {
                "all" => {
                    if let Ok(coll) = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) {
                        let count = coll.GetCount().unwrap_or(0);
                        for i in 0..count {
                            if let Ok(dev) = coll.Item(i) {
                                if let Some(id) = device_id(&dev) {
                                    if seen.insert(id.clone()) {
                                        devices.push((id, dev));
                                    }
                                }
                            }
                        }
                    }
                }
                "default" => {
                    collect_default_capture(en, &mut devices, &mut seen);
                }
                specific_id => {
                    if let Ok(coll) = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) {
                        let count = coll.GetCount().unwrap_or(0);
                        for i in 0..count {
                            if let Ok(dev) = coll.Item(i) {
                                if let Some(id) = device_id(&dev) {
                                    if id == specific_id && seen.insert(id.clone()) {
                                        devices.push((id, dev));
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    // Graceful fallback if the pinned USB/BT mic is temporarily unplugged
                    if devices.is_empty() {
                        collect_default_capture(en, &mut devices, &mut seen);
                    }
                }
            }

            for (id, dev) in devices {
                let Ok(volume) = dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) else {
                    continue;
                };
                let meter = dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None).ok();
                let callback: IAudioEndpointVolumeCallback = VolumeChangeCallback {
                    hwnd: self.hwnd.0 as isize,
                }
                .into();
                let _ = volume.RegisterControlChangeNotify(&callback);

                self.endpoints.push(ManagedEndpoint {
                    id,
                    volume,
                    meter,
                    callback,
                });
            }
        }

        self.sync_from_system();
    }

    fn clear_endpoints(&mut self) {
        unsafe {
            for ep in self.endpoints.drain(..) {
                let _ = ep.volume.UnregisterControlChangeNotify(&ep.callback);
            }
        }
    }

    /// Synchronize cached mute state from actual Windows Core Audio state.
    /// Returns `true` if the mute state changed.
    pub fn sync_from_system(&mut self) -> bool {
        let prev = self.muted;
        if self.endpoints.is_empty() {
            return false;
        }
        // Consider muted if all managed endpoints report muted
        let mut any_readable = false;
        let mut all_muted = true;
        unsafe {
            for ep in &self.endpoints {
                if let Ok(m) = ep.volume.GetMute() {
                    any_readable = true;
                    if !m.as_bool() {
                        all_muted = false;
                    }
                }
            }
        }
        if any_readable {
            self.muted = all_muted;
        }
        self.muted != prev
    }

    fn apply_mute(&mut self, mute: bool) {
        unsafe {
            for ep in &self.endpoints {
                let _ = ep.volume.SetMute(mute, std::ptr::null());
            }
        }
        self.muted = mute;
    }

    pub fn mute(&mut self) {
        self.apply_mute(true);
    }

    pub fn unmute(&mut self) {
        self.apply_mute(false);
    }

    pub fn toggle(&mut self) -> bool {
        self.ptt_held = false;
        self.ptt_was_muted = false;
        let next = !self.muted;
        self.apply_mute(next);
        next
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn is_ptt_held(&self) -> bool {
        self.ptt_held
    }

    pub fn ptt_press(&mut self) -> bool {
        if self.ptt_held {
            return false;
        }
        self.ptt_held = true;
        self.ptt_was_muted = self.muted;
        if self.muted {
            self.unmute();
        }
        true
    }

    pub fn ptt_release(&mut self) -> bool {
        if !self.ptt_held {
            return false;
        }
        self.ptt_held = false;
        if self.ptt_was_muted {
            self.ptt_was_muted = false;
            self.mute();
        }
        true
    }

    /// Zero-allocation peak volume read from cached `IAudioMeterInformation` interfaces.
    pub fn peak(&self) -> f32 {
        if self.muted || self.endpoints.is_empty() {
            return 0.0;
        }
        let mut max_peak = 0.0f32;
        unsafe {
            for ep in &self.endpoints {
                if let Some(ref meter) = ep.meter {
                    if let Ok(v) = meter.GetPeakValue() {
                        if v > max_peak {
                            max_peak = v;
                        }
                    }
                }
            }
        }
        max_peak.clamp(0.0, 1.0)
    }

    /// Play a gentle, non-blocking in-memory WAV chime (never harsh `Beep`).
    pub fn play_chime(&self, muted: bool) {
        let buf = if muted {
            &self.chime_mute
        } else {
            &self.chime_unmute
        };
        unsafe {
            let _ = PlaySoundW(
                PCWSTR(buf.as_ptr() as *const u16),
                None,
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
            );
        }
    }
}

impl Drop for AudioController {
    fn drop(&mut self) {
        self.clear_endpoints();
        if let (Some(ref en), Some(ref client)) = (&self.enumerator, &self.notification_client) {
            unsafe {
                let _ = en.UnregisterEndpointNotificationCallback(client);
            }
        }
    }
}

unsafe fn collect_default_capture(
    en: &IMMDeviceEnumerator,
    devices: &mut Vec<(String, IMMDevice)>,
    seen: &mut HashSet<String>,
) {
    for role in [eConsole, eCommunications] {
        if let Ok(dev) = en.GetDefaultAudioEndpoint(eCapture, role) {
            if let Some(id) = device_id(&dev) {
                if seen.insert(id.clone()) {
                    devices.push((id, dev));
                }
            }
        }
    }
}

unsafe fn device_id(dev: &IMMDevice) -> Option<String> {
    let raw = dev.GetId().ok()?;
    let id = raw.to_string().ok();
    CoTaskMemFree(Some(raw.0 as *const _));
    id
}

unsafe fn device_info(dev: &IMMDevice, unnamed: &str) -> Option<CaptureDeviceInfo> {
    let id = device_id(dev)?;
    let name = dev
        .OpenPropertyStore(STGM_READ)
        .ok()
        .and_then(|store| store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME).ok())
        .map(|pv| pv.to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| unnamed.into());
    Some(CaptureDeviceInfo { id, name })
}

/// Synthesize a crisp, soft two-note PCM WAV chime in memory (22.05kHz, 16-bit mono).
fn build_chime_wav(freq1: f32, freq2: f32) -> Vec<u8> {
    const SAMPLE_RATE: u32 = 22_050;
    const NOTE1_MS: usize = 42;
    const NOTE2_MS: usize = 64;
    let n1 = (SAMPLE_RATE as usize * NOTE1_MS) / 1000;
    let n2 = (SAMPLE_RATE as usize * NOTE2_MS) / 1000;
    let total = n1 + n2;

    let mut samples = Vec::with_capacity(total);

    let push_tone = |out: &mut Vec<i16>, freq: f32, count: usize, gain: f32| {
        for i in 0..count {
            let t = i as f32 / SAMPLE_RATE as f32;
            let progress = i as f32 / count as f32;
            // Smooth Hann-like attack/decay envelope to avoid clicks
            let env = (PI * progress).sin().powf(0.75);
            let wave = (2.0 * PI * freq * t).sin() + 0.18 * (4.0 * PI * freq * t).sin();
            let v = (wave * env * gain * 32767.0).clamp(-32767.0, 32767.0) as i16;
            out.push(v);
        }
    };

    push_tone(&mut samples, freq1, n1, 0.13);
    push_tone(&mut samples, freq2, n2, 0.15);

    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;

    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    wav.extend_from_slice(&1u16.to_le_bytes()); // Mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // Byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // Block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // Bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for s in samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    wav
}
