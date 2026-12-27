use std::sync::Arc;
use windows::core::{implement, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{BOOL, RPC_E_CHANGED_MODE};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eConsole, eRender, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, DEVICE_STATE, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// RAII guard for COM initialization on audio worker threads (MTA).
pub struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    pub fn init_mta() -> Result<Self, String> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            // Thread already initialized with a different apartment model; do not call CoUninitialize.
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(format!("CoInitializeEx failed: 0x{:08X}", hr.0 as u32))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// Converts a COM-allocated `PWSTR` into a Rust `String` and frees it via `CoTaskMemFree`.
unsafe fn take_cotask_pwstr(pwstr: windows::core::PWSTR) -> String {
    if pwstr.0.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *pwstr.0.add(len) != 0 {
        len += 1;
    }
    let slice = std::slice::from_raw_parts(pwstr.0, len);
    let s = String::from_utf16_lossy(slice);
    CoTaskMemFree(Some(pwstr.0 as *const core::ffi::c_void));
    s
}

pub fn create_enumerator() -> Result<IMMDeviceEnumerator, String> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .map_err(|e| format!("failed to create MMDeviceEnumerator: {e}"))
}

pub fn get_device_id(device: &IMMDevice) -> Result<String, String> {
    unsafe {
        let pwstr = device
            .GetId()
            .map_err(|e| format!("IMMDevice::GetId failed: {e}"))?;
        Ok(take_cotask_pwstr(pwstr))
    }
}

pub fn get_device_friendly_name(device: &IMMDevice) -> String {
    unsafe {
        let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
            return "Unknown Audio Device".to_string();
        };
        let Ok(prop) = store.GetValue(&PKEY_Device_FriendlyName) else {
            return "Unknown Audio Device".to_string();
        };
        let s = prop.to_string();
        if s.trim().is_empty() {
            "Unknown Audio Device".to_string()
        } else {
            s
        }
    }
}

pub fn get_default_render_id(enumerator: &IMMDeviceEnumerator) -> Option<String> {
    unsafe {
        let dev = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        get_device_id(&dev).ok()
    }
}

pub fn enumerate_render_devices() -> Result<Vec<AudioDeviceInfo>, String> {
    let _com = ComGuard::init_mta()?;
    let enumerator = create_enumerator()?;
    let default_id = get_default_render_id(&enumerator);

    let collection = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
        .map_err(|e| format!("EnumAudioEndpoints failed: {e}"))?;
    let count = unsafe { collection.GetCount() }
        .map_err(|e| format!("IMMDeviceCollection::GetCount failed: {e}"))?;

    let mut devices = Vec::with_capacity(count as usize);
    for i in 0..count {
        let Ok(dev) = (unsafe { collection.Item(i) }) else {
            continue;
        };
        let Ok(id) = get_device_id(&dev) else {
            continue;
        };
        let name = get_device_friendly_name(&dev);
        let is_default = default_id.as_deref() == Some(id.as_str());
        devices.push(AudioDeviceInfo {
            id,
            name,
            is_default,
        });
    }

    devices.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(devices)
}

pub fn get_device_by_id_or_default(
    enumerator: &IMMDeviceEnumerator,
    id: Option<&str>,
) -> Result<(IMMDevice, String, String), String> {
    let device = match id.filter(|s| !s.is_empty()) {
        Some(target_id) => {
            let wide: Vec<u16> = target_id.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }
                .map_err(|e| format!("device not found ({e})"))?
        }
        None => unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
            .map_err(|e| format!("default playback device unavailable ({e})"))?,
    };
    let resolved_id = get_device_id(&device)?;
    let name = get_device_friendly_name(&device);
    Ok((device, resolved_id, name))
}

pub fn get_endpoint_volume(id: Option<&str>) -> Result<(u32, bool), String> {
    let _com = ComGuard::init_mta()?;
    let enumerator = create_enumerator()?;
    let (device, _, _) = get_device_by_id_or_default(&enumerator, id)?;
    let vol: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("Activate IAudioEndpointVolume failed: {e}"))?;
    let scalar = unsafe { vol.GetMasterVolumeLevelScalar() }
        .map_err(|e| format!("GetMasterVolumeLevelScalar failed: {e}"))?;
    let muted = unsafe { vol.GetMute() }.map_err(|e| format!("GetMute failed: {e}"))?;
    let pct = (scalar.clamp(0.0, 1.0) * 100.0).round() as u32;
    Ok((pct, muted.as_bool()))
}

pub fn set_endpoint_volume(id: Option<&str>, pct: u32, muted: bool) -> Result<(), String> {
    let _com = ComGuard::init_mta()?;
    let enumerator = create_enumerator()?;
    let (device, _, _) = get_device_by_id_or_default(&enumerator, id)?;
    let vol: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("Activate IAudioEndpointVolume failed: {e}"))?;
    let scalar = (pct.min(100) as f32) / 100.0;
    unsafe {
        vol.SetMasterVolumeLevelScalar(scalar, std::ptr::null())
            .map_err(|e| format!("SetMasterVolumeLevelScalar failed: {e}"))?;
        vol.SetMute(BOOL::from(muted), std::ptr::null())
            .map_err(|e| format!("SetMute failed: {e}"))?;
    }
    Ok(())
}

#[implement(IMMNotificationClient)]
struct DeviceNotificationClient {
    on_change: Arc<dyn Fn() + Send + Sync>,
}

impl IMMNotificationClient_Impl for DeviceNotificationClient_Impl {
    fn OnDeviceStateChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _dwnewstate: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        (self.on_change)();
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        (self.on_change)();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        (self.on_change)();
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole {
            (self.on_change)();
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

pub struct DeviceNotificationRegistration {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl Drop for DeviceNotificationRegistration {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.client);
        }
    }
}

pub fn register_device_notifications(
    on_change: Arc<dyn Fn() + Send + Sync>,
) -> Result<DeviceNotificationRegistration, String> {
    let enumerator = create_enumerator()?;
    let client: IMMNotificationClient = DeviceNotificationClient { on_change }.into();
    unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }
        .map_err(|e| format!("RegisterEndpointNotificationCallback failed: {e}"))?;
    Ok(DeviceNotificationRegistration { enumerator, client })
}
