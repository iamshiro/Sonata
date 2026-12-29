use crate::controls::{SessionRow, VolumeControl};
use std::collections::HashMap;
use std::path::Path;
use windows::core::{Interface, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, BOOL};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, AudioSessionStateExpired, IMMDevice, IMMDeviceEnumerator,
    IAudioSessionControl2, IAudioSessionManager2, ISimpleAudioVolume, MMDeviceEnumerator,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

pub struct ComGuard(bool);

impl ComGuard {
    pub fn init() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() })
    }

    pub fn sta() -> Self {
        use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() })
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

pub struct OutputDevice {
    pub id: String,
    pub name: String,
    pub device: IMMDevice,
}

#[derive(Clone)]
pub struct WinVolume(pub ISimpleAudioVolume);

impl VolumeControl for WinVolume {
    fn get_mute(&self) -> Result<bool, String> {
        unsafe {
            self.0
                .GetMute()
                .map(|b| b.as_bool())
                .map_err(|e| e.to_string())
        }
    }

    fn set_mute(&self, muted: bool) -> Result<(), String> {
        unsafe {
            self.0
                .SetMute(BOOL::from(muted), std::ptr::null())
                .map_err(|e| e.to_string())
        }
    }
}

fn pwstr_to_string_and_free(pw: PWSTR) -> String {
    if pw.is_null() {
        return String::new();
    }
    let s = unsafe { pw.to_string().unwrap_or_default() };
    unsafe {
        CoTaskMemFree(Some(pw.0 as *const _));
    }
    s
}

fn friendly_name(device: &IMMDevice) -> String {
    unsafe {
        let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
            return String::new();
        };
        let Ok(prop) = store.GetValue(&PKEY_Device_FriendlyName) else {
            return String::new();
        };
        prop.to_string()
    }
}

fn enumerate_devices(
    flow: windows::Win32::Media::Audio::EDataFlow,
) -> Result<Vec<OutputDevice>, String> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let collection = enumerator
            .EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)
            .map_err(|e| e.to_string())?;
        let count = collection.GetCount().map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            if let Ok(dev) = collection.Item(i) {
                let id = dev
                    .GetId()
                    .map(pwstr_to_string_and_free)
                    .unwrap_or_default();
                let name = friendly_name(&dev);
                if !id.is_empty() {
                    out.push(OutputDevice {
                        id,
                        name,
                        device: dev,
                    });
                }
            }
        }
        Ok(out)
    }
}

pub fn default_render_id() -> Option<String> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let dev = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        dev.GetId().ok().map(pwstr_to_string_and_free)
    }
}

pub fn render_outputs() -> Result<HashMap<String, OutputDevice>, String> {
    let list = enumerate_devices(eRender)?;
    Ok(list.into_iter().map(|d| (d.id.clone(), d)).collect())
}

pub fn scan_sources() -> Result<Vec<(String, String, &'static str)>, String> {
    let renders = enumerate_devices(eRender)?;
    let captures = enumerate_devices(eCapture).unwrap_or_default();
    let mut devices = Vec::with_capacity(renders.len() + captures.len());
    devices.extend(captures.into_iter().map(|d| (d.id, d.name, "input")));
    devices.extend(renders.into_iter().map(|d| (d.id, d.name, "output")));
    Ok(devices)
}

// Routing needs only session PIDs. Avoid device property stores, process handles,
// volume controls and session instance strings on the 400 ms routing pass.
pub fn render_session_pids() -> Vec<u32> {
    let mut pids = Vec::new();
    unsafe {
        let Ok(enumerator) = CoCreateInstance::<_, IMMDeviceEnumerator>(
            &MMDeviceEnumerator, None, CLSCTX_ALL,
        ) else { return pids };
        let Ok(devices) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            else { return pids };
        for i in 0..devices.GetCount().unwrap_or(0) {
            let Ok(device) = devices.Item(i) else { continue };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
                else { continue };
            let Ok(sessions) = manager.GetSessionEnumerator() else { continue };
            for j in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(session) = sessions.GetSession(j) else { continue };
                let Ok(ctrl) = session.cast::<IAudioSessionControl2>() else { continue };
                let Ok(state) = ctrl.GetState() else { continue };
                if state != AudioSessionStateExpired {
                    if let Ok(pid) = ctrl.GetProcessId() {
                        if pid != 0 { pids.push(pid); }
                    }
                }
            }
        }
    }
    pids
}

fn process_exe_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        Path::new(&full)
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
    }
}

pub fn list_sessions(
    devices: &HashMap<String, OutputDevice>,
) -> HashMap<(String, String), SessionRow<WinVolume>> {
    let mut rows = HashMap::new();
    for (dev_id, out_dev) in devices {
        unsafe {
            let Ok(mgr) = out_dev
                .device
                .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
            else {
                continue;
            };
            let Ok(enumerator) = mgr.GetSessionEnumerator() else {
                continue;
            };
            let Ok(count) = enumerator.GetCount() else {
                continue;
            };
            for i in 0..count {
                let Ok(ctrl) = enumerator.GetSession(i) else {
                    continue;
                };
                let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() else {
                    continue;
                };
                let Ok(pid) = ctrl2.GetProcessId() else {
                    continue;
                };
                let Ok(state) = ctrl2.GetState() else {
                    continue;
                };
                if pid == 0 || state == AudioSessionStateExpired {
                    continue;
                }
                let Some(app) = process_exe_name(pid) else {
                    continue;
                };
                let inst_id = ctrl2
                    .GetSessionInstanceIdentifier()
                    .map(pwstr_to_string_and_free)
                    .unwrap_or_default();
                if inst_id.is_empty() {
                    continue;
                }
                rows.insert(
                    (dev_id.clone(), inst_id),
                    SessionRow {
                        app,
                        state: state.0,
                        volume: WinVolume(vol),
                    },
                );
            }
        }
    }
    rows
}
