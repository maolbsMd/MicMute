use crate::i18n::{strings, Language};
use std::collections::HashSet;
use std::f32::consts::PI;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::core::{implement, GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
    IAudioMeterInformation,
};
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, EDataFlow, ERole, IAudioCaptureClient, IAudioClient,
    IMMDevice, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
    MMDeviceEnumerator, PlaySoundW, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, DEVICE_STATE_ACTIVE, SND_ASYNC, SND_MEMORY,
    SND_NODEFAULT, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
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

// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT = {00000003-0000-0010-8000-00aa00389b71}
const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
// KSDATAFORMAT_SUBTYPE_PCM = {00000001-0000-0010-8000-00aa00389b71}
const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

const WAVE_FORMAT_PCM_TAG: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;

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

/// On-demand background WASAPI shared-mode capture worker.
///
/// Why this exists: Windows `IAudioMeterInformation::GetPeakValue()` returns `0.0`
/// whenever no application has an active `IAudioClient` capture stream on the mic.
/// This worker stays completely parked (`0% CPU`, zero open audio handles) while muted
/// or while the indicator is hidden, and opens a tiny shared capture stream ONLY while
/// actively metering an unmuted visible indicator—computing direct PCM sample peaks
/// without ever blocking the UI thread.
struct MeterControl {
    active: bool,
    device_id: Option<String>,
    generation: u64,
    shutdown: bool,
}

struct ActiveMeterWorker {
    ctrl: Arc<(Mutex<MeterControl>, Condvar)>,
    peak_bits: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl ActiveMeterWorker {
    fn new() -> Self {
        let ctrl = Arc::new((
            Mutex::new(MeterControl {
                active: false,
                device_id: None,
                generation: 0,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let peak_bits = Arc::new(AtomicU32::new(0.0f32.to_bits()));

        let c = Arc::clone(&ctrl);
        let p = Arc::clone(&peak_bits);
        let thread = thread::Builder::new()
            .name("micmute-meter".into())
            .spawn(move || meter_worker_main(c, p))
            .ok();

        Self {
            ctrl,
            peak_bits,
            thread,
        }
    }

    fn update(&self, active: bool, device_id: Option<String>) {
        let (lock, cvar) = &*self.ctrl;
        if let Ok(mut st) = lock.lock() {
            let dev_changed = st.device_id != device_id;
            let state_changed = st.active != active;
            if dev_changed || state_changed {
                st.active = active;
                st.device_id = device_id;
                st.generation = st.generation.wrapping_add(1);
                if !active {
                    self.peak_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                }
                cvar.notify_all();
            }
        }
    }

    fn peak(&self) -> f32 {
        f32::from_bits(self.peak_bits.load(Ordering::Relaxed))
    }
}

impl Drop for ActiveMeterWorker {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.ctrl;
        if let Ok(mut st) = lock.lock() {
            st.shutdown = true;
            st.active = false;
            cvar.notify_all();
        }
        // Detach rather than blocking UI exit if an audio driver is slow to close
        let _ = self.thread.take();
    }
}

#[derive(Clone, Copy)]
enum SampleKind {
    F32,
    I16,
    I32,
    Unsupported,
}

unsafe fn detect_sample_kind(fmt: *const WAVEFORMATEX) -> (SampleKind, usize) {
    let wf = *fmt;
    let ch = (wf.nChannels as usize).max(1);
    let bits = wf.wBitsPerSample;
    match wf.wFormatTag {
        WAVE_FORMAT_IEEE_FLOAT_TAG if bits == 32 => (SampleKind::F32, ch),
        WAVE_FORMAT_PCM_TAG if bits == 16 => (SampleKind::I16, ch),
        WAVE_FORMAT_PCM_TAG if bits == 32 => (SampleKind::I32, ch),
        WAVE_FORMAT_EXTENSIBLE_TAG if wf.cbSize >= 22 => {
            let ext = *(fmt as *const WAVEFORMATEXTENSIBLE);
            let sub = ext.SubFormat;
            if sub == SUBTYPE_IEEE_FLOAT && bits == 32 {
                (SampleKind::F32, ch)
            } else if sub == SUBTYPE_PCM && bits == 16 {
                (SampleKind::I16, ch)
            } else if sub == SUBTYPE_PCM && bits == 32 {
                (SampleKind::I32, ch)
            } else {
                (SampleKind::Unsupported, ch)
            }
        }
        _ => (SampleKind::Unsupported, ch),
    }
}

unsafe fn compute_pcm_peak(data: *const u8, frames: usize, kind: SampleKind, ch: usize) -> f32 {
    if data.is_null() || frames == 0 {
        return 0.0;
    }
    let samples = frames * ch;
    let mut peak = 0.0f32;
    match kind {
        SampleKind::F32 => {
            let sl = std::slice::from_raw_parts(data as *const f32, samples);
            for &s in sl {
                let a = s.abs();
                if a.is_finite() && a > peak {
                    peak = a;
                }
            }
        }
        SampleKind::I16 => {
            let sl = std::slice::from_raw_parts(data as *const i16, samples);
            for &s in sl {
                let a = (s as f32 / 32768.0).abs();
                if a > peak {
                    peak = a;
                }
            }
        }
        SampleKind::I32 => {
            let sl = std::slice::from_raw_parts(data as *const i32, samples);
            for &s in sl {
                let a = (s as f32 / 2_147_483_648.0).abs();
                if a > peak {
                    peak = a;
                }
            }
        }
        SampleKind::Unsupported => {}
    }
    peak.clamp(0.0, 1.0)
}

fn meter_worker_main(ctrl: Arc<(Mutex<MeterControl>, Condvar)>, peak_bits: Arc<AtomicU32>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: Option<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok();

        let (lock, cvar) = &*ctrl;

        loop {
            let (dev_id, gen) = {
                let Ok(mut guard) = lock.lock() else {
                    break;
                };
                while !guard.shutdown && (!guard.active || guard.device_id.is_none()) {
                    peak_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                    guard = match cvar.wait(guard) {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                }
                if guard.shutdown {
                    break;
                }
                (guard.device_id.clone(), guard.generation)
            };

            let (Some(ref en), Some(id)) = (&enumerator, dev_id) else {
                continue;
            };

            // Open shared-mode WASAPI capture stream solely to measure real-time PCM peak
            let id_w = HSTRING::from(&id);
            let Ok(dev) = en.GetDevice(&id_w) else {
                wait_backoff(lock, cvar, gen, Duration::from_secs(2));
                continue;
            };

            let meter = dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None).ok();
            let Ok(client) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) else {
                wait_backoff(lock, cvar, gen, Duration::from_secs(2));
                continue;
            };
            let Ok(fmt) = client.GetMixFormat() else {
                wait_backoff(lock, cvar, gen, Duration::from_secs(2));
                continue;
            };
            let (sample_kind, channels) = detect_sample_kind(fmt);

            let init_ok = client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 500_000, 0, fmt, None)
                .is_ok();
            CoTaskMemFree(Some(fmt as *const _));

            if !init_ok || client.Start().is_err() {
                wait_backoff(lock, cvar, gen, Duration::from_secs(3));
                continue;
            }

            let capture = client.GetService::<IAudioCaptureClient>().ok();

            loop {
                // Sleep up to 25ms, waking immediately if muted/hidden/device-changed
                {
                    let Ok(guard) = lock.lock() else {
                        break;
                    };
                    if guard.shutdown || !guard.active || guard.generation != gen {
                        break;
                    }
                    let Ok((g2, _)) = cvar.wait_timeout(guard, Duration::from_millis(25)) else {
                        break;
                    };
                    if g2.shutdown || !g2.active || g2.generation != gen {
                        break;
                    }
                }

                let mut frame_peak = 0.0f32;
                let mut got_packet = false;

                if let Some(ref cap) = capture {
                    while let Ok(pkt) = cap.GetNextPacketSize() {
                        if pkt == 0 {
                            break;
                        }
                        let mut data: *mut u8 = std::ptr::null_mut();
                        let mut frames = 0u32;
                        let mut flags = 0u32;
                        if cap
                            .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                            .is_ok()
                        {
                            got_packet = true;
                            if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) == 0 {
                                let p = compute_pcm_peak(
                                    data,
                                    frames as usize,
                                    sample_kind,
                                    channels,
                                );
                                if p > frame_peak {
                                    frame_peak = p;
                                }
                            }
                            let _ = cap.ReleaseBuffer(frames);
                        } else {
                            break;
                        }
                    }
                }

                if let Some(ref m) = meter {
                    if let Ok(mp) = m.GetPeakValue() {
                        if mp > frame_peak {
                            frame_peak = mp;
                        }
                    }
                }

                if got_packet || frame_peak > 0.0 {
                    peak_bits.store(frame_peak.to_bits(), Ordering::Relaxed);
                } else {
                    // Gently decay if no new packet arrived in this 25ms slice
                    let prev = f32::from_bits(peak_bits.load(Ordering::Relaxed));
                    peak_bits.store((prev * 0.75).to_bits(), Ordering::Relaxed);
                }
            }

            let _ = client.Stop();
            peak_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
        }

        CoUninitialize();
    }
}

fn wait_backoff(lock: &Mutex<MeterControl>, cvar: &Condvar, gen: u64, dur: Duration) {
    if let Ok(guard) = lock.lock() {
        if !guard.shutdown && guard.active && guard.generation == gen {
            let _ = cvar.wait_timeout(guard, dur);
        }
    }
}

struct ManagedEndpoint {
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
    metering_visible: bool,
    active_meter: ActiveMeterWorker,
    chime_mute: Vec<u8>,
    chime_unmute: Vec<u8>,
}

impl AudioController {
    pub fn new(hwnd: HWND, target: &str) -> Self {
        let enumerator: Option<IMMDeviceEnumerator> =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() };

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
            metering_visible: false,
            active_meter: ActiveMeterWorker::new(),
            chime_mute: build_chime_wav(523.25, 392.00),
            chime_unmute: build_chime_wav(493.88, 659.25),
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

    /// Inform the audio controller whether any live VU display (overlay or Settings preview)
    /// is currently visible so the background WASAPI meter worker only runs when needed.
    pub fn set_metering_visible(&mut self, visible: bool) {
        if self.metering_visible != visible {
            self.metering_visible = visible;
            self.sync_active_meter();
        }
    }

    fn sync_active_meter(&self) {
        let should_run = self.metering_visible && !self.muted && !self.endpoints.is_empty();
        let dev_id = if should_run {
            self.endpoints.first().map(|e| e.id.clone())
        } else {
            None
        };
        self.active_meter.update(should_run, dev_id);
    }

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

    pub fn refresh_devices(&mut self) {
        self.clear_endpoints();

        let Some(ref en) = self.enumerator else {
            self.sync_active_meter();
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
        self.sync_active_meter();
    }

    fn clear_endpoints(&mut self) {
        unsafe {
            for ep in self.endpoints.drain(..) {
                let _ = ep.volume.UnregisterControlChangeNotify(&ep.callback);
            }
        }
    }

    pub fn sync_from_system(&mut self) -> bool {
        let prev = self.muted;
        if self.endpoints.is_empty() {
            return false;
        }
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
        if self.muted != prev {
            self.sync_active_meter();
            true
        } else {
            false
        }
    }

    fn apply_mute(&mut self, mute: bool) {
        unsafe {
            for ep in &self.endpoints {
                let _ = ep.volume.SetMute(mute, std::ptr::null());
            }
        }
        self.muted = mute;
        self.sync_active_meter();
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

    /// Combines zero-allocation passive `IAudioMeterInformation::GetPeakValue()` with the
    /// background WASAPI capture worker's direct PCM sample peak.
    pub fn peak(&self) -> f32 {
        if self.muted || self.endpoints.is_empty() {
            return 0.0;
        }
        let mut max_peak = self.active_meter.peak();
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
        self.active_meter.update(false, None);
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
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for s in samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_pcm_peaks_for_f32_and_i16() {
        let f32_samples: [f32; 4] = [0.01, -0.25, 0.12, f32::NAN];
        let p_f32 = unsafe {
            compute_pcm_peak(
                f32_samples.as_ptr() as *const u8,
                2,
                SampleKind::F32,
                2,
            )
        };
        assert!((p_f32 - 0.25).abs() < 1e-5);

        let i16_samples: [i16; 2] = [0, -16384];
        let p_i16 = unsafe {
            compute_pcm_peak(
                i16_samples.as_ptr() as *const u8,
                2,
                SampleKind::I16,
                1,
            )
        };
        assert!((p_i16 - 0.5).abs() < 1e-4);
    }
}
