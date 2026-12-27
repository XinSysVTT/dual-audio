use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::core::{w, GUID};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVE_FORMAT_PCM,
};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, ResetEvent,
    SetEvent, WaitForMultipleObjects, INFINITE,
};

use crate::audio::devices::{create_enumerator, get_device_by_id_or_default, ComGuard};
use crate::dsp::format::{decode_to_stereo_f32, encode_from_stereo_f32, AudioFormat, SampleFormat};
use crate::dsp::resampler::AdaptiveResampler;
use crate::dsp::ringbuf::StereoRingBuffer;

const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_PCM_GUID: GUID =
    GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

const CAPTURE_BUFFER_HNS: i64 = 500_000; // 50 ms
const KEEPALIVE_BUFFER_HNS: i64 = 1_000_000; // 100 ms
const RENDER_BUFFER_HNS: i64 = 400_000; // 40 ms

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineState {
    Stopped,
    Running {
        primary_name: String,
        secondary_name: String,
        in_rate: u32,
        out_rate: u32,
    },
    Reconnecting {
        reason: String,
    },
    PausedSameDevice {
        device_name: String,
    },
    Error(String),
}

pub struct SharedControls {
    pub secondary_volume_pct: AtomicU32,
    pub secondary_muted: AtomicBool,
    pub delay_ms: AtomicU32,
    pub capture_peak_bits: AtomicU32,
    pub render_peak_bits: AtomicU32,
    pub actual_latency_ms_x10: AtomicU32,
    pub underrun_count: AtomicU64,
    pub config_revision: AtomicU64,
    state: Mutex<EngineState>,
}

impl SharedControls {
    pub fn new(volume_pct: u32, muted: bool, delay_ms: u32) -> Self {
        Self {
            secondary_volume_pct: AtomicU32::new(volume_pct.min(150)),
            secondary_muted: AtomicBool::new(muted),
            delay_ms: AtomicU32::new(delay_ms.min(500)),
            capture_peak_bits: AtomicU32::new(0),
            render_peak_bits: AtomicU32::new(0),
            actual_latency_ms_x10: AtomicU32::new(0),
            underrun_count: AtomicU64::new(0),
            config_revision: AtomicU64::new(0),
            state: Mutex::new(EngineState::Stopped),
        }
    }

    pub fn set_state(&self, st: EngineState) {
        if let Ok(mut g) = self.state.lock() {
            *g = st;
        }
    }

    pub fn state(&self) -> EngineState {
        self.state
            .lock()
            .map(|g| g.clone())
            .unwrap_or(EngineState::Stopped)
    }

    pub fn capture_peak(&self) -> f32 {
        f32::from_bits(self.capture_peak_bits.load(Ordering::Relaxed))
    }

    pub fn render_peak(&self) -> f32 {
        f32::from_bits(self.render_peak_bits.load(Ordering::Relaxed))
    }

    pub fn latency_ms(&self) -> f32 {
        self.actual_latency_ms_x10.load(Ordering::Relaxed) as f32 / 10.0
    }
}

#[derive(Clone, Debug)]
pub enum EngineCommand {
    Start {
        primary_id: Option<String>,
        secondary_id: Option<String>,
    },
    Stop,
    NotifyDevicesChanged,
    Shutdown,
}

/// Thread-safe handle wrapping a Win32 event object (`CreateEventW`).
struct OwnedEvent {
    raw: isize,
}

impl OwnedEvent {
    fn new(manual_reset: bool) -> Result<Self, String> {
        let h = unsafe { CreateEventW(None, manual_reset, false, None) }
            .map_err(|e| format!("CreateEventW failed: {e}"))?;
        Ok(Self { raw: h.0 as isize })
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.raw as *mut core::ffi::c_void)
    }

    fn set(&self) {
        unsafe {
            let _ = SetEvent(self.handle());
        }
    }

    fn reset(&self) {
        unsafe {
            let _ = ResetEvent(self.handle());
        }
    }
}

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle());
        }
    }
}

struct CoTaskMemGuard(*mut core::ffi::c_void);

impl Drop for CoTaskMemGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CoTaskMemFree(Some(self.0));
            }
        }
    }
}

struct MmcssGuard(HANDLE);

impl MmcssGuard {
    fn enter_pro_audio() -> Option<Self> {
        let mut task_index = 0u32;
        let h = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index) }.ok()?;
        Some(Self(h))
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = AvRevertMmThreadCharacteristics(self.0);
        }
    }
}

/// Safely reads `WAVEFORMATEX` / `WAVEFORMATEXTENSIBLE` (which are `#[repr(C, packed(1))]`).
unsafe fn parse_waveformat(wfex: *const WAVEFORMATEX) -> Result<AudioFormat, String> {
    if wfex.is_null() {
        return Err("GetMixFormat returned null".to_string());
    }
    let fmt_tag = ptr::read_unaligned(ptr::addr_of!((*wfex).wFormatTag));
    let channels = ptr::read_unaligned(ptr::addr_of!((*wfex).nChannels));
    let sample_rate = ptr::read_unaligned(ptr::addr_of!((*wfex).nSamplesPerSec));
    let block_align = ptr::read_unaligned(ptr::addr_of!((*wfex).nBlockAlign)) as usize;
    let bits_per_sample = ptr::read_unaligned(ptr::addr_of!((*wfex).wBitsPerSample));
    let cb_size = ptr::read_unaligned(ptr::addr_of!((*wfex).cbSize));

    let sample_format = if fmt_tag == WAVE_FORMAT_EXTENSIBLE_TAG && cb_size >= 22 {
        let ext = wfex as *const WAVEFORMATEXTENSIBLE;
        let valid_bits = ptr::read_unaligned(ptr::addr_of!((*ext).Samples.wValidBitsPerSample));
        let sub_format = ptr::read_unaligned(ptr::addr_of!((*ext).SubFormat));
        if sub_format == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && bits_per_sample == 32 {
            SampleFormat::F32
        } else if sub_format == KSDATAFORMAT_SUBTYPE_PCM_GUID {
            match bits_per_sample {
                16 => SampleFormat::I16,
                24 => SampleFormat::I24Packed,
                32 => {
                    if valid_bits == 24 {
                        SampleFormat::I24In32
                    } else {
                        SampleFormat::I32
                    }
                }
                other => return Err(format!("unsupported PCM extensible bit depth: {other}")),
            }
        } else {
            return Err(format!(
                "unsupported extensible audio format (bits={bits_per_sample}, sub={sub_format:?})"
            ));
        }
    } else if fmt_tag == WAVE_FORMAT_IEEE_FLOAT as u16 && bits_per_sample == 32 {
        SampleFormat::F32
    } else if fmt_tag == WAVE_FORMAT_PCM as u16 {
        match bits_per_sample {
            16 => SampleFormat::I16,
            24 => SampleFormat::I24Packed,
            32 => SampleFormat::I32,
            other => return Err(format!("unsupported PCM bit depth: {other}")),
        }
    } else {
        return Err(format!(
            "unsupported audio format tag={fmt_tag}, bits={bits_per_sample}"
        ));
    };

    if channels == 0 || sample_rate == 0 || block_align == 0 {
        return Err("invalid zero parameter in mix format".to_string());
    }

    Ok(AudioFormat {
        sample_rate,
        channels,
        sample_format,
        block_align,
    })
}

struct SilentKeepalive {
    client: IAudioClient,
    render: IAudioRenderClient,
    buffer_frames: u32,
}

impl SilentKeepalive {
    fn try_start(device: &windows::Win32::Media::Audio::IMMDevice) -> Option<Self> {
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
            let mix_ptr = client.GetMixFormat().ok()?;
            let _mix_guard = CoTaskMemGuard(mix_ptr as *mut core::ffi::c_void);
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    0,
                    KEEPALIVE_BUFFER_HNS,
                    0,
                    mix_ptr,
                    None,
                )
                .ok()?;
            let buffer_frames = client.GetBufferSize().ok()?;
            let render: IAudioRenderClient = client.GetService().ok()?;
            if buffer_frames > 0 {
                let _ptr = render.GetBuffer(buffer_frames).ok()?;
                render
                    .ReleaseBuffer(buffer_frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                    .ok()?;
            }
            client.Start().ok()?;
            Some(Self {
                client,
                render,
                buffer_frames,
            })
        }
    }

    fn top_up(&self) {
        unsafe {
            if let Ok(pad) = self.client.GetCurrentPadding() {
                let free = self.buffer_frames.saturating_sub(pad);
                if free > self.buffer_frames / 4 {
                    if let Ok(_ptr) = self.render.GetBuffer(free) {
                        let _ = self
                            .render
                            .ReleaseBuffer(free, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
                    }
                }
            }
        }
    }
}

impl Drop for SilentKeepalive {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

struct SharedCommandQueue {
    wake: OwnedEvent,
    queue: Mutex<Vec<EngineCommand>>,
}

impl SharedCommandQueue {
    fn new() -> Result<Self, String> {
        Ok(Self {
            wake: OwnedEvent::new(false)?,
            queue: Mutex::new(Vec::new()),
        })
    }

    fn push(&self, cmd: EngineCommand) {
        if let Ok(mut q) = self.queue.lock() {
            q.push(cmd);
        }
        self.wake.set();
    }

    fn drain(&self) -> Vec<EngineCommand> {
        if let Ok(mut q) = self.queue.lock() {
            std::mem::take(&mut *q)
        } else {
            Vec::new()
        }
    }
}

pub struct EngineHandle {
    pub controls: Arc<SharedControls>,
    cmds: Arc<SharedCommandQueue>,
    supervisor: Option<JoinHandle<()>>,
}

impl EngineHandle {
    pub fn spawn(volume_pct: u32, muted: bool, delay_ms: u32) -> Result<Self, String> {
        let controls = Arc::new(SharedControls::new(volume_pct, muted, delay_ms));
        let cmds = Arc::new(SharedCommandQueue::new()?);

        let sup_controls = Arc::clone(&controls);
        let sup_cmds = Arc::clone(&cmds);
        let supervisor = thread::Builder::new()
            .name("dualaudio-supervisor".into())
            .spawn(move || supervisor_loop(sup_controls, sup_cmds))
            .map_err(|e| format!("failed to spawn supervisor thread: {e}"))?;

        Ok(Self {
            controls,
            cmds,
            supervisor: Some(supervisor),
        })
    }

    pub fn start(&self, primary_id: Option<String>, secondary_id: Option<String>) {
        self.cmds.push(EngineCommand::Start {
            primary_id,
            secondary_id,
        });
    }

    pub fn stop(&self) {
        self.cmds.push(EngineCommand::Stop);
    }

    pub fn notify_devices_changed(&self) {
        self.cmds.push(EngineCommand::NotifyDevicesChanged);
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.cmds.push(EngineCommand::Shutdown);
        if let Some(handle) = self.supervisor.take() {
            let _ = handle.join();
        }
    }
}

struct ActiveSession {
    stop_event: Arc<OwnedEvent>,
    error_flag: Arc<AtomicBool>,
    error_msg: Arc<Mutex<String>>,
    capture_thread: Option<JoinHandle<()>>,
    render_thread: Option<JoinHandle<()>>,
    resolved_primary_id: String,
    resolved_secondary_id: String,
}

impl ActiveSession {
    fn stop_and_join(mut self) {
        self.stop_event.set();
        if let Some(h) = self.capture_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.render_thread.take() {
            let _ = h.join();
        }
    }
}

fn supervisor_loop(controls: Arc<SharedControls>, cmds: Arc<SharedCommandQueue>) {
    let _com = match ComGuard::init_mta() {
        Ok(g) => g,
        Err(e) => {
            controls.set_state(EngineState::Error(e));
            return;
        }
    };

    let mut active_desired = false;
    let mut desired_primary: Option<String> = None;
    let mut desired_secondary: Option<String> = None;
    let mut session: Option<ActiveSession> = None;
    let mut retry_at: Option<Instant> = None;

    loop {
        // Process any queued commands.
        let pending = cmds.drain();
        let mut need_restart = false;
        let mut shutdown = false;
        let mut devices_changed = false;

        for cmd in pending {
            match cmd {
                EngineCommand::Start {
                    primary_id,
                    secondary_id,
                } => {
                    active_desired = true;
                    desired_primary = primary_id;
                    desired_secondary = secondary_id;
                    retry_at = None;
                    need_restart = true;
                }
                EngineCommand::Stop => {
                    active_desired = false;
                    retry_at = None;
                    if let Some(s) = session.take() {
                        s.stop_and_join();
                    }
                    controls.capture_peak_bits.store(0, Ordering::Relaxed);
                    controls.render_peak_bits.store(0, Ordering::Relaxed);
                    controls.actual_latency_ms_x10.store(0, Ordering::Relaxed);
                    controls.set_state(EngineState::Stopped);
                }
                EngineCommand::NotifyDevicesChanged => {
                    devices_changed = true;
                }
                EngineCommand::Shutdown => {
                    shutdown = true;
                }
            }
        }

        if shutdown {
            if let Some(s) = session.take() {
                s.stop_and_join();
            }
            controls.set_state(EngineState::Stopped);
            return;
        }

        // Check if active session hit a fatal WASAPI error.
        if let Some(ref s) = session {
            if s.error_flag.load(Ordering::Acquire) {
                let reason = s
                    .error_msg
                    .lock()
                    .ok()
                    .map(|g| g.clone())
                    .filter(|r| !r.is_empty())
                    .unwrap_or_else(|| "Audio device disconnected".to_string());
                if let Some(dead) = session.take() {
                    dead.stop_and_join();
                }
                controls.capture_peak_bits.store(0, Ordering::Relaxed);
                controls.render_peak_bits.store(0, Ordering::Relaxed);
                if active_desired {
                    controls.set_state(EngineState::Reconnecting { reason });
                    retry_at = Some(Instant::now() + Duration::from_secs(1));
                } else {
                    controls.set_state(EngineState::Stopped);
                }
            }
        }

        // React to device plug/unplug or default endpoint change.
        if devices_changed && active_desired {
            if let Some(ref s) = session {
                if desired_primary.is_none() {
                    // Check if Windows default playback device changed.
                    if let Ok(en) = create_enumerator() {
                        if let Ok((_, new_prim_id, _)) = get_device_by_id_or_default(&en, None) {
                            if new_prim_id != s.resolved_primary_id {
                                need_restart = true;
                            }
                        }
                    }
                }
                // Check if secondary disappeared or changed.
                if let Some(ref sec_id) = desired_secondary {
                    if sec_id != &s.resolved_secondary_id {
                        need_restart = true;
                    }
                }
            } else {
                // Retry immediately when devices change while reconnecting or paused.
                retry_at = None;
                need_restart = true;
            }
        }

        // Retry timer expired.
        if active_desired && session.is_none() {
            if let Some(when) = retry_at {
                if Instant::now() >= when {
                    retry_at = None;
                    need_restart = true;
                }
            }
        }

        if need_restart && active_desired {
            if let Some(old) = session.take() {
                old.stop_and_join();
            }
            controls.capture_peak_bits.store(0, Ordering::Relaxed);
            controls.render_peak_bits.store(0, Ordering::Relaxed);
            controls.underrun_count.store(0, Ordering::Relaxed);

            match start_session(
                &controls,
                desired_primary.as_deref(),
                desired_secondary.as_deref(),
            ) {
                Ok(new_session) => {
                    session = Some(new_session);
                }
                Err(StartError::SameDevice(name)) => {
                    controls.set_state(EngineState::PausedSameDevice { device_name: name });
                    retry_at = None;
                }
                Err(StartError::NoSecondarySelected) => {
                    controls.set_state(EngineState::Error(
                        "Select a secondary playback device first.".to_string(),
                    ));
                    active_desired = false;
                }
                Err(StartError::Transient(reason)) => {
                    controls.set_state(EngineState::Reconnecting { reason });
                    retry_at = Some(Instant::now() + Duration::from_secs(1));
                }
            }
        }

        // Wait until next command or short polling interval while active/reconnecting.
        let timeout_ms = if active_desired { 200 } else { INFINITE };
        unsafe {
            let handles = [cmds.wake.handle()];
            let _ = WaitForMultipleObjects(&handles, false, timeout_ms);
        }
    }
}

enum StartError {
    SameDevice(String),
    NoSecondarySelected,
    Transient(String),
}

fn start_session(
    controls: &Arc<SharedControls>,
    primary_id: Option<&str>,
    secondary_id: Option<&str>,
) -> Result<ActiveSession, StartError> {
    let Some(sec_target) = secondary_id.filter(|s| !s.is_empty()) else {
        return Err(StartError::NoSecondarySelected);
    };

    let enumerator = create_enumerator().map_err(StartError::Transient)?;
    let (_, resolved_primary_id, primary_name) =
        get_device_by_id_or_default(&enumerator, primary_id)
            .map_err(|e| StartError::Transient(format!("Primary unavailable: {e}")))?;
    let (_, resolved_secondary_id, secondary_name) =
        get_device_by_id_or_default(&enumerator, Some(sec_target))
            .map_err(|e| StartError::Transient(format!("Secondary unavailable: {e}")))?;

    if resolved_primary_id == resolved_secondary_id {
        return Err(StartError::SameDevice(primary_name));
    }

    // Probe mix formats upfront so the GUI can display exact sample rates immediately.
    let in_rate = probe_sample_rate(&enumerator, &resolved_primary_id)
        .map_err(|e| StartError::Transient(format!("Primary format error: {e}")))?;
    let out_rate = probe_sample_rate(&enumerator, &resolved_secondary_id)
        .map_err(|e| StartError::Transient(format!("Secondary format error: {e}")))?;

    let ring = Arc::new(StereoRingBuffer::with_default_capacity());
    let stop_event = Arc::new(OwnedEvent::new(true).map_err(StartError::Transient)?);
    let error_flag = Arc::new(AtomicBool::new(false));
    let error_msg = Arc::new(Mutex::new(String::new()));

    // Spawn capture thread
    let cap_ring = Arc::clone(&ring);
    let cap_ctrl = Arc::clone(controls);
    let cap_stop = Arc::clone(&stop_event);
    let cap_err = Arc::clone(&error_flag);
    let cap_msg = Arc::clone(&error_msg);
    let cap_id = resolved_primary_id.clone();
    let capture_thread = thread::Builder::new()
        .name("dualaudio-capture".into())
        .spawn(move || {
            if let Err(e) = capture_worker(&cap_id, cap_ring, cap_ctrl, &cap_stop) {
                if let Ok(mut g) = cap_msg.lock() {
                    if g.is_empty() {
                        *g = e;
                    }
                }
                cap_err.store(true, Ordering::Release);
                cap_stop.set();
            }
        })
        .map_err(|e| StartError::Transient(format!("failed to spawn capture thread: {e}")))?;

    // Spawn render thread
    let ren_ring = Arc::clone(&ring);
    let ren_ctrl = Arc::clone(controls);
    let ren_stop = Arc::clone(&stop_event);
    let ren_err = Arc::clone(&error_flag);
    let ren_msg = Arc::clone(&error_msg);
    let ren_id = resolved_secondary_id.clone();
    let render_thread = match thread::Builder::new()
        .name("dualaudio-render".into())
        .spawn(move || {
            if let Err(e) = render_worker(&ren_id, in_rate, ren_ring, ren_ctrl, &ren_stop) {
                if let Ok(mut g) = ren_msg.lock() {
                    if g.is_empty() {
                        *g = e;
                    }
                }
                ren_err.store(true, Ordering::Release);
                ren_stop.set();
            }
        }) {
        Ok(h) => h,
        Err(e) => {
            stop_event.set();
            let _ = capture_thread.join();
            return Err(StartError::Transient(format!(
                "failed to spawn render thread: {e}"
            )));
        }
    };

    controls.set_state(EngineState::Running {
        primary_name,
        secondary_name,
        in_rate,
        out_rate,
    });

    Ok(ActiveSession {
        stop_event,
        error_flag,
        error_msg,
        capture_thread: Some(capture_thread),
        render_thread: Some(render_thread),
        resolved_primary_id,
        resolved_secondary_id,
    })
}

fn probe_sample_rate(
    enumerator: &windows::Win32::Media::Audio::IMMDeviceEnumerator,
    device_id: &str,
) -> Result<u32, String> {
    let (dev, _, _) = get_device_by_id_or_default(enumerator, Some(device_id))?;
    unsafe {
        let client: IAudioClient = dev
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("Activate IAudioClient failed: {e}"))?;
        let mix_ptr = client
            .GetMixFormat()
            .map_err(|e| format!("GetMixFormat failed: {e}"))?;
        let _guard = CoTaskMemGuard(mix_ptr as *mut core::ffi::c_void);
        let fmt = parse_waveformat(mix_ptr)?;
        Ok(fmt.sample_rate)
    }
}

fn capture_worker(
    device_id: &str,
    ring: Arc<StereoRingBuffer>,
    controls: Arc<SharedControls>,
    stop_event: &OwnedEvent,
) -> Result<(), String> {
    let _com = ComGuard::init_mta()?;
    let _mmcss = MmcssGuard::enter_pro_audio();

    let enumerator = create_enumerator()?;
    let (device, _, _) = get_device_by_id_or_default(&enumerator, Some(device_id))?;

    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("Primary Activate failed: {e}"))?;
    let mix_ptr = unsafe { client.GetMixFormat() }
        .map_err(|e| format!("Primary GetMixFormat failed: {e}"))?;
    let mix_guard = CoTaskMemGuard(mix_ptr as *mut core::ffi::c_void);
    let fmt = unsafe { parse_waveformat(mix_ptr)? };

    let cap_event = OwnedEvent::new(false)?;
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
    let init_res = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            CAPTURE_BUFFER_HNS,
            0,
            mix_ptr,
            None,
        )
    };
    if init_res.is_err() {
        unsafe {
            client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, mix_ptr, None)
                .map_err(|e| format!("Primary loopback Initialize failed: {e}"))?;
        }
    }
    drop(mix_guard);

    unsafe {
        client
            .SetEventHandle(cap_event.handle())
            .map_err(|e| format!("Primary SetEventHandle failed: {e}"))?;
    }

    let capture_client: IAudioCaptureClient = unsafe { client.GetService() }
        .map_err(|e| format!("Primary GetService(IAudioCaptureClient) failed: {e}"))?;

    // Best-effort silent render keepalive so Windows never stalls loopback events during silence.
    let keepalive = SilentKeepalive::try_start(&device);

    unsafe {
        client
            .Start()
            .map_err(|e| format!("Primary capture Start failed: {e}"))?;
    }

    let mut decode_buf: Vec<f32> = Vec::with_capacity(4096 * 2);
    let wait_handles = [stop_event.handle(), cap_event.handle()];
    let mut last_keepalive_topup = Instant::now();
    let silent_flag = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
    let mut result = Ok(());

    'outer: loop {
        let wait = unsafe { WaitForMultipleObjects(&wait_handles, false, 25) };
        if wait == WAIT_OBJECT_0 {
            break;
        }

        if let Some(ref ka) = keepalive {
            if last_keepalive_topup.elapsed() >= Duration::from_millis(20) {
                ka.top_up();
                last_keepalive_topup = Instant::now();
            }
        }

        let mut block_peak = 0.0_f32;
        loop {
            let packet_frames = match unsafe { capture_client.GetNextPacketSize() } {
                Ok(n) => n,
                Err(e) => {
                    result = Err(format!("Primary device lost: {e}"));
                    break 'outer;
                }
            };
            if packet_frames == 0 {
                break;
            }

            let mut data_ptr = ptr::null_mut();
            let mut num_frames = 0u32;
            let mut buf_flags = 0u32;
            if let Err(e) = unsafe {
                capture_client.GetBuffer(&mut data_ptr, &mut num_frames, &mut buf_flags, None, None)
            } {
                result = Err(format!("Primary GetBuffer failed: {e}"));
                break 'outer;
            }

            if num_frames > 0 {
                if (buf_flags & silent_flag) != 0 || data_ptr.is_null() {
                    ring.push_silence(num_frames as usize);
                } else {
                    let byte_len = num_frames as usize * fmt.block_align;
                    let bytes = unsafe { std::slice::from_raw_parts(data_ptr, byte_len) };
                    decode_to_stereo_f32(bytes, &fmt, &mut decode_buf);
                    for &s in &decode_buf {
                        let a = s.abs();
                        if a > block_peak {
                            block_peak = a;
                        }
                    }
                    ring.push_stereo(&decode_buf);
                }
            }

            if let Err(e) = unsafe { capture_client.ReleaseBuffer(num_frames) } {
                result = Err(format!("Primary ReleaseBuffer failed: {e}"));
                break 'outer;
            }
        }

        let prev = f32::from_bits(controls.capture_peak_bits.load(Ordering::Relaxed));
        let smoothed = block_peak.max(prev * 0.85);
        controls
            .capture_peak_bits
            .store(smoothed.to_bits(), Ordering::Relaxed);
    }

    unsafe {
        let _ = client.Stop();
    }
    cap_event.reset();
    result
}

fn render_worker(
    device_id: &str,
    capture_rate: u32,
    ring: Arc<StereoRingBuffer>,
    controls: Arc<SharedControls>,
    stop_event: &OwnedEvent,
) -> Result<(), String> {
    let _com = ComGuard::init_mta()?;
    let _mmcss = MmcssGuard::enter_pro_audio();

    let enumerator = create_enumerator()?;
    let (device, _, _) = get_device_by_id_or_default(&enumerator, Some(device_id))?;

    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("Secondary Activate failed: {e}"))?;
    let mix_ptr = unsafe { client.GetMixFormat() }
        .map_err(|e| format!("Secondary GetMixFormat failed: {e}"))?;
    let mix_guard = CoTaskMemGuard(mix_ptr as *mut core::ffi::c_void);
    let fmt = unsafe { parse_waveformat(mix_ptr)? };

    let render_event = OwnedEvent::new(false)?;
    let init_res = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            RENDER_BUFFER_HNS,
            0,
            mix_ptr,
            None,
        )
    };
    if init_res.is_err() {
        unsafe {
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    0,
                    0,
                    mix_ptr,
                    None,
                )
                .map_err(|e| format!("Secondary render Initialize failed: {e}"))?;
        }
    }
    drop(mix_guard);

    unsafe {
        client
            .SetEventHandle(render_event.handle())
            .map_err(|e| format!("Secondary SetEventHandle failed: {e}"))?;
    }

    let buffer_frames = unsafe { client.GetBufferSize() }
        .map_err(|e| format!("Secondary GetBufferSize failed: {e}"))?;
    if buffer_frames == 0 {
        return Err("Secondary device reported zero buffer size".to_string());
    }

    let render_client: IAudioRenderClient = unsafe { client.GetService() }
        .map_err(|e| format!("Secondary GetService(IAudioRenderClient) failed: {e}"))?;

    // Pre-fill initial buffer with silence before starting.
    let silent_flag = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
    unsafe {
        let _ptr = render_client
            .GetBuffer(buffer_frames)
            .map_err(|e| format!("Secondary initial GetBuffer failed: {e}"))?;
        render_client
            .ReleaseBuffer(buffer_frames, silent_flag)
            .map_err(|e| format!("Secondary initial ReleaseBuffer failed: {e}"))?;
        client
            .Start()
            .map_err(|e| format!("Secondary render Start failed: {e}"))?;
    }

    let mut resampler = AdaptiveResampler::new(capture_rate, fmt.sample_rate);
    let mut stereo_buf: Vec<f32> = vec![0.0; buffer_frames as usize * 2];
    let wait_handles = [stop_event.handle(), render_event.handle()];
    let mut result = Ok(());

    loop {
        let wait = unsafe { WaitForMultipleObjects(&wait_handles, false, 50) };
        if wait == WAIT_OBJECT_0 {
            break;
        }

        let padding = match unsafe { client.GetCurrentPadding() } {
            Ok(p) => p,
            Err(e) => {
                result = Err(format!("Secondary device lost: {e}"));
                break;
            }
        };
        let avail_frames = buffer_frames.saturating_sub(padding);
        if avail_frames == 0 {
            continue;
        }

        let out_ptr = match unsafe { render_client.GetBuffer(avail_frames) } {
            Ok(p) => p,
            Err(e) => {
                result = Err(format!("Secondary GetBuffer failed: {e}"));
                break;
            }
        };

        let vol_pct = controls.secondary_volume_pct.load(Ordering::Relaxed);
        let muted = controls.secondary_muted.load(Ordering::Relaxed);
        let delay_ms = controls.delay_ms.load(Ordering::Relaxed);

        let frames_usize = avail_frames as usize;
        let metrics = resampler.render_block(
            &ring,
            &mut stereo_buf[..frames_usize * 2],
            frames_usize,
            vol_pct,
            muted,
            delay_ms,
        );

        let out_bytes_len = frames_usize * fmt.block_align;
        let out_bytes = unsafe { std::slice::from_raw_parts_mut(out_ptr, out_bytes_len) };
        encode_from_stereo_f32(&stereo_buf[..frames_usize * 2], &fmt, out_bytes);

        if let Err(e) = unsafe { render_client.ReleaseBuffer(avail_frames, 0) } {
            result = Err(format!("Secondary ReleaseBuffer failed: {e}"));
            break;
        }

        let prev = f32::from_bits(controls.render_peak_bits.load(Ordering::Relaxed));
        let smoothed = metrics.peak.max(prev * 0.85);
        controls
            .render_peak_bits
            .store(smoothed.to_bits(), Ordering::Relaxed);
        let lat_x10 = (metrics.latency_ms.clamp(0.0, 9999.0) * 10.0).round() as u32;
        controls
            .actual_latency_ms_x10
            .store(lat_x10, Ordering::Relaxed);
        controls
            .underrun_count
            .store(metrics.underruns, Ordering::Relaxed);
    }

    unsafe {
        let _ = client.Stop();
    }
    render_event.reset();
    result
}
