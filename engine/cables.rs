use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::ptr;
use windows::core::{GUID, HRESULT, HSTRING, PCWSTR};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

// Windows 10 20H1+ / Windows 11 21H2–26H2 IAudioPolicyConfigFactory IID
const IID_AUDIO_POLICY_21H2: GUID = GUID::from_u128(0xab3d4648_e242_459f_b02f_541c70306324);
// Fallback for certain Windows 11 Insider builds
const IID_AUDIO_POLICY_INSIDER: GUID = GUID::from_u128(0xa668fb11_7e5a_40e2_830d_6835b39b8798);

// DEVINTERFACE_AUDIO_RENDER = {e6327cad-dcec-4949-ae8a-991e976a79d2}
const DEVINTERFACE_AUDIO_RENDER: &str = "{e6327cad-dcec-4949-ae8a-991e976a79d2}";

type SetPersistedFn = unsafe extern "system" fn(
    this: *mut c_void,
    process_id: u32,
    flow: i32,
    role: i32,
    device_id: *mut c_void, // HSTRING ABI
) -> HRESULT;

type GetPersistedFn = unsafe extern "system" fn(
    this: *mut c_void,
    process_id: u32,
    flow: i32,
    role: i32,
    device_id: *mut *mut c_void, // *mut HSTRING ABI
) -> HRESULT;

type ReleaseFn = unsafe extern "system" fn(this: *mut c_void) -> u32;

fn acquire_policy_factory() -> Option<*mut c_void> {
    type RoGetActFn = unsafe extern "system" fn(
        activatable_class_id: *mut c_void,
        iid: *const GUID,
        factory: *mut *mut c_void,
    ) -> HRESULT;

    unsafe {
        let dll: Vec<u16> = "combase.dll\0".encode_utf16().collect();
        let hmod = LoadLibraryW(PCWSTR(dll.as_ptr())).ok()?;
        let proc = GetProcAddress(hmod, windows::core::s!("RoGetActivationFactory"))?;
        let ro_get: RoGetActFn = std::mem::transmute(proc);

        let class_name = HSTRING::from("Windows.Media.Internal.AudioPolicyConfig");
        for iid in [IID_AUDIO_POLICY_21H2, IID_AUDIO_POLICY_INSIDER] {
            let mut raw: *mut c_void = ptr::null_mut();
            let hr = ro_get(std::mem::transmute_copy(&class_name), &iid, &mut raw);
            if hr.is_ok() && !raw.is_null() {
                return Some(raw);
            }
        }
        None
    }
}

fn format_swd_render_id(mmdev_id: &str) -> String {
    if mmdev_id.is_empty() {
        return String::new();
    }
    if mmdev_id.starts_with(r"\\?\SWD#") {
        return mmdev_id.to_string();
    }
    format!(r"\\?\SWD#MMDEVAPI#{}#{}", mmdev_id, DEVINTERFACE_AUDIO_RENDER)
}

/// Routes a Windows process (`pid`) to a specific audio playback endpoint (`mmdev_id`)
/// using Windows 11's native `Windows.Media.Internal.AudioPolicyConfig` (same API as
/// Wave Link, SteelSeries Sonar, and EarTrumpet). Pass empty `mmdev_id` to reset to default.
pub fn route_pid_to_render_device(pid: u32, mmdev_id: &str) -> Result<(), String> {
    if pid == 0 {
        return Ok(());
    }
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        let res = (|| -> Result<(), String> {
            let factory = acquire_policy_factory()
                .ok_or_else(|| "AudioPolicyConfig недоступен на этой версии Windows".to_string())?;
            let vtbl = *(factory as *const *const usize);
            // Windows 11 21H2–26H2 (ab3d4648): Slot 26 = SetPersistedDefaultAudioEndpoint, Slot 27 = GetPersistedDefaultAudioEndpoint
            let set_fn: SetPersistedFn = std::mem::transmute(*vtbl.add(26));
            let release_fn: ReleaseFn = std::mem::transmute(*vtbl.add(2));

            let swd = format_swd_render_id(mmdev_id);
            let hstr = if swd.is_empty() {
                HSTRING::new()
            } else {
                HSTRING::from(swd.as_str())
            };
            let h_abi: *mut c_void = std::mem::transmute_copy(&hstr);

            // Route both eConsole (0) and eMultimedia (1) roles for eRender (0)
            let hr0 = set_fn(factory, pid, 0, 0, h_abi);
            let hr1 = set_fn(factory, pid, 0, 1, h_abi);
            let _ = release_fn(factory);

            if hr0.is_err() && hr1.is_err() {
                return Err(format!("SetPersistedDefaultAudioEndpoint failed: {:?}", hr0));
            }
            Ok(())
        })();
        RoUninitialize();
        res
    }
}

/// Queries the currently persisted audio endpoint for a PID (also verifies vtable compatibility).
#[allow(dead_code)]
pub fn get_pid_routed_device(pid: u32) -> Result<String, String> {
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        let res = (|| -> Result<String, String> {
            let factory = acquire_policy_factory()
                .ok_or_else(|| "AudioPolicyConfig недоступен".to_string())?;
            let vtbl = *(factory as *const *const usize);
            let get_fn: GetPersistedFn = std::mem::transmute(*vtbl.add(27));
            let release_fn: ReleaseFn = std::mem::transmute(*vtbl.add(2));

            let mut out_abi: *mut c_void = ptr::null_mut();
            let hr = get_fn(factory, pid, 0, 0, &mut out_abi);
            let _ = release_fn(factory);
            if hr.is_err() {
                return Err(format!("GetPersistedDefaultAudioEndpoint: {:?}", hr));
            }
            if out_abi.is_null() {
                return Ok(String::new());
            }
            let hstr: HSTRING = std::mem::transmute(out_abi);
            Ok(hstr.to_string_lossy())
        })();
        RoUninitialize();
        res
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VirtualCableInfo {
    pub id: String,
    pub name: String,
    pub kind: String,   // "output" | "input"
    pub vendor: String, // "Sona" | "Virtual Audio Driver" | "VB-Cable" | "Audient Loopback" | "Elgato"
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CableStatus {
    pub cables: Vec<VirtualCableInfo>,
    pub has_sona_cables: bool,
    pub installer_available: bool,
    pub installer_path: String,
}

pub fn classify_virtual_devices(devices: &[(String, String, &'static str)]) -> CableStatus {
    let mut cables = Vec::new();
    let mut has_sona = false;

    for (id, name, kind) in devices {
        let low = name.to_lowercase();
        let vendor = if low.contains("sona") {
            has_sona = true;
            "Sona"
        } else if low.contains("virtual audio driver") || low.contains("mtt virtual") {
            "Virtual Audio Driver"
        } else if low.contains("vb-audio") || low.contains("cable input") || low.contains("cable output") {
            "VB-Cable"
        } else if low.contains("loop-back") || low.contains("loopback") {
            "Loopback"
        } else if low.contains("elgato virtual audio") {
            "Elgato"
        } else {
            continue;
        };
        cables.push(VirtualCableInfo {
            id: id.clone(),
            name: name.clone(),
            kind: (*kind).to_string(),
            vendor: vendor.to_string(),
        });
    }

    CableStatus {
        cables,
        has_sona_cables: has_sona,
        installer_available: true,
        installer_path: "https://vb-audio.com/Cable/".into(),
    }
}

pub fn launch_cable_installer(_mode: &str) -> Result<(), String> {
    let result = unsafe {
        ShellExecuteW(None, windows::core::w!("open"),
            windows::core::w!("https://vb-audio.com/Cable/"), None, None, SW_SHOWNORMAL)
    };
    if result.0 as isize <= 32 {
        return Err("Не удалось открыть сайт VB-CABLE".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_swd_format() {
        let id = "{0.0.0.00000000}.{4162a762-3d2c-416c-b551-3379328dafce}";
        let swd = format_swd_render_id(id);
        assert!(swd.starts_with(r"\\?\SWD#MMDEVAPI#"));
        assert!(swd.ends_with(DEVINTERFACE_AUDIO_RENDER));
    }

    #[test]
    #[ignore]
    fn live_test_audio_policy_config_query() {
        let pid = std::process::id();
        let res = get_pid_routed_device(pid);
        println!("AudioPolicyConfig query result for self PID {}: {:?}", pid, res);
        assert!(res.is_ok(), "AudioPolicyConfig failed: {:?}", res);
    }
}
