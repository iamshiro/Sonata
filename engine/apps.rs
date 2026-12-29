use crate::vst3::b64_encode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use windows::core::{Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    eRender, AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{
    ExtractIconExW, FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, EnumWindows, GetIconInfo, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, HICON, ICONINFO,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppEntry {
    pub exe: String,
    pub display_name: String,
    pub icon_url: String,
    pub has_audio: bool,
    pub active: bool,
}

struct CachedMeta {
    display_name: String,
    icon_url: String,
}

static META_CACHE: OnceLock<Mutex<HashMap<String, CachedMeta>>> = OnceLock::new();

fn cache_map() -> &'static Mutex<HashMap<String, CachedMeta>> {
    META_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn process_image_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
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
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn read_file_description(path: &str) -> Option<String> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let sz = GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None);
        if sz == 0 {
            return None;
        }
        let mut buf = vec![0u8; sz as usize];
        if GetFileVersionInfoW(
            PCWSTR(wide.as_ptr()),
            0,
            sz,
            buf.as_mut_ptr() as *mut c_void,
        )
        .is_err()
        {
            return None;
        }

        // Read translation table first
        let mut trans_ptr: *mut c_void = std::ptr::null_mut();
        let mut trans_len = 0u32;
        let mut lang_cp = (0x0409u16, 0x04B0u16); // en-US Unicode fallback
        let trans_q: Vec<u16> = "\\VarFileInfo\\Translation\0".encode_utf16().collect();
        if VerQueryValueW(
            buf.as_ptr() as *const c_void,
            PCWSTR(trans_q.as_ptr()),
            &mut trans_ptr,
            &mut trans_len,
        )
        .as_bool()
            && !trans_ptr.is_null()
            && trans_len >= 4
        {
            let pair = std::slice::from_raw_parts(trans_ptr as *const u16, 2);
            lang_cp = (pair[0], pair[1]);
        }

        for field in ["FileDescription", "ProductName"] {
            for (lang, cp) in [lang_cp, (0x0409, 0x04B0), (0x0409, 0x04E4)] {
                let query: Vec<u16> = format!(
                    "\\StringFileInfo\\{:04x}{:04x}\\{}\0",
                    lang, cp, field
                )
                .encode_utf16()
                .collect();
                let mut val_ptr: *mut c_void = std::ptr::null_mut();
                let mut val_len = 0u32;
                if VerQueryValueW(
                    buf.as_ptr() as *const c_void,
                    PCWSTR(query.as_ptr()),
                    &mut val_ptr,
                    &mut val_len,
                )
                .as_bool()
                    && !val_ptr.is_null()
                    && val_len > 1
                {
                    let slice = std::slice::from_raw_parts(val_ptr as *const u16, val_len as usize);
                    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                    let text = String::from_utf16_lossy(&slice[..end]).trim().to_string();
                    if !text.is_empty() && !text.eq_ignore_ascii_case("electron") {
                        return Some(text);
                    }
                }
            }
        }
    }
    None
}

fn hicon_to_bmp_data_url(hicon: HICON) -> Option<String> {
    unsafe {
        let mut ii = ICONINFO::default();
        if GetIconInfo(hicon, &mut ii).is_err() {
            return None;
        }
        let hbm = ii.hbmColor;
        let hbm_mask = ii.hbmMask;

        if hbm.is_invalid() {
            if !hbm_mask.is_invalid() {
                let _ = DeleteObject(hbm_mask);
            }
            return None;
        }

        let w = 32i32;
        let h = 32i32;
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: h, // bottom-up DIB for BMP directly
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let dc = CreateCompatibleDC(None);
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(
            dc,
            hbm,
            0,
            h as u32,
            Some(pixels.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(dc);
        let _ = DeleteObject(hbm);
        if !hbm_mask.is_invalid() {
            let _ = DeleteObject(hbm_mask);
        }

        if lines == 0 {
            return None;
        }

        // Check if alpha channel is completely zero (legacy 24-bit icon); if so set opaque alpha
        let has_alpha = pixels.chunks_exact(4).any(|px| px[3] != 0);
        if !has_alpha {
            for px in pixels.chunks_exact_mut(4) {
                if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                    px[3] = 255;
                }
            }
        }

        // Build standard 32-bit BGRA BMP (14-byte file header + 40-byte DIB header + pixel data)
        let img_size = pixels.len() as u32;
        let file_size = 54 + img_size;
        let mut bmp = Vec::with_capacity(file_size as usize);
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&file_size.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&54u32.to_le_bytes());
        // BITMAPINFOHEADER
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&w.to_le_bytes());
        bmp.extend_from_slice(&h.to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&32u16.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&img_size.to_le_bytes());
        bmp.extend_from_slice(&0i32.to_le_bytes());
        bmp.extend_from_slice(&0i32.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&pixels);

        Some(format!("data:image/bmp;base64,{}", b64_encode(&bmp)))
    }
}

fn extract_exe_icon_url(path: &str) -> String {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut large = HICON::default();
        let count = ExtractIconExW(PCWSTR(wide.as_ptr()), 0, Some(&mut large), None, 1);
        if count > 0 && !large.is_invalid() {
            let url = hicon_to_bmp_data_url(large).unwrap_or_default();
            let _ = DestroyIcon(large);
            return url;
        }
    }
    String::new()
}

fn pretty_exe_fallback(exe: &str) -> String {
    let stem = exe.strip_suffix(".exe").unwrap_or(exe);
    let mut chars = stem.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => exe.to_string(),
    }
}

fn resolve_app_meta(exe: &str, exe_path: &str) -> (String, String) {
    if let Ok(guard) = cache_map().lock() {
        if let Some(hit) = guard.get(exe) {
            return (hit.display_name.clone(), hit.icon_url.clone());
        }
    }

    let display_name = if !exe_path.is_empty() {
        read_file_description(exe_path).unwrap_or_else(|| pretty_exe_fallback(exe))
    } else {
        pretty_exe_fallback(exe)
    };
    let icon_url = if !exe_path.is_empty() {
        extract_exe_icon_url(exe_path)
    } else {
        String::new()
    };

    if let Ok(mut guard) = cache_map().lock() {
        // Bound icon retention across long-running sessions with changing apps.
        if guard.len() >= 256 {
            if let Some(key) = guard.keys().next().cloned() {
                guard.remove(&key);
            }
        }
        guard.insert(
            exe.to_string(),
            CachedMeta {
                display_name: display_name.clone(),
                icon_url: icon_url.clone(),
            },
        );
    }
    (display_name, icon_url)
}

unsafe extern "system" fn enum_win_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return BOOL(1);
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 || pid == std::process::id() {
        return BOOL(1);
    }
    let mut title_buf = vec![0u16; (len as usize) + 1];
    let got = GetWindowTextW(hwnd, &mut title_buf);
    if got <= 0 {
        return BOOL(1);
    }
    let map = &mut *(lparam.0 as *mut HashMap<u32, String>);
    map.entry(pid)
        .or_insert_with(|| String::from_utf16_lossy(&title_buf[..got as usize]));
    BOOL(1)
}

/// Scans all active Windows audio sessions (with live peak levels) AND all visible desktop
/// applications, returning rich entries with real `.exe` icons and friendly names.
pub fn scan_rich_apps() -> Vec<AppEntry> {
    let self_pid = std::process::id();
    let mut by_exe: HashMap<String, AppEntry> = HashMap::new();

    // 1. Scan active WASAPI audio sessions across all render endpoints
    unsafe {
        if let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        {
            if let Ok(coll) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
                let count = coll.GetCount().unwrap_or(0);
                for i in 0..count {
                    let Ok(dev) = coll.Item(i) else { continue };
                    let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                        continue;
                    };
                    let Ok(s_enum) = mgr.GetSessionEnumerator() else {
                        continue;
                    };
                    let s_cnt = s_enum.GetCount().unwrap_or(0);
                    for j in 0..s_cnt {
                        let Ok(ctrl) = s_enum.GetSession(j) else { continue };
                        let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                            continue;
                        };
                        let Ok(pid) = ctrl2.GetProcessId() else { continue };
                        let Ok(state) = ctrl2.GetState() else { continue };
                        if pid == 0 || pid == self_pid || state == AudioSessionStateExpired {
                            continue;
                        }
                        let Some(full_path) = process_image_path(pid) else {
                            continue;
                        };
                        let Some(exe) = Path::new(&full_path)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_lowercase())
                        else {
                            continue;
                        };
                        let peak = ctrl
                            .cast::<IAudioMeterInformation>()
                            .ok()
                            .and_then(|m| m.GetPeakValue().ok())
                            .unwrap_or(0.0);
                        let is_active = state.0 == 1 || peak > 0.002;

                        let entry = by_exe.entry(exe.clone()).or_insert_with(|| {
                            let (display_name, icon_url) = resolve_app_meta(&exe, &full_path);
                            AppEntry {
                                exe: exe.clone(),
                                display_name,
                                icon_url,
                                has_audio: true,
                                active: is_active,
                            }
                        });
                        entry.has_audio = true;
                        if is_active {
                            entry.active = true;
                        }
                    }
                }
            }
        }
    }

    // 2. Also include visible desktop windows (so paused games/players can be assigned immediately!)
    let mut visible_pids: HashMap<u32, String> = HashMap::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_win_cb),
            LPARAM(&mut visible_pids as *mut HashMap<u32, String> as isize),
        );
    }
    let ignored = [
        "explorer.exe",
        "applicationframehost.exe",
        "textinputhost.exe",
        "shellexperiencehost.exe",
        "searchhost.exe",
        "startmenuexperiencehost.exe",
        "systemsettings.exe",
        "lockapp.exe",
        "sona.exe",
        "sonata.exe",
    ];
    for (pid, _title) in visible_pids {
        let Some(full_path) = process_image_path(pid) else {
            continue;
        };
        let Some(exe) = Path::new(&full_path)
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
        else {
            continue;
        };
        if ignored.contains(&exe.as_str()) {
            continue;
        }
        by_exe.entry(exe.clone()).or_insert_with(|| {
            let (display_name, icon_url) = resolve_app_meta(&exe, &full_path);
            AppEntry {
                exe: exe.clone(),
                display_name,
                icon_url,
                has_audio: false,
                active: false,
            }
        });
    }

    let mut out: Vec<AppEntry> = by_exe.into_values().collect();
    out.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| b.has_audio.cmp(&a.has_audio))
            .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
            .then_with(|| a.exe.cmp(&b.exe))
    });
    out
}

/// Fast lightweight enumeration of lowercase `.exe` names of currently visible desktop windows
/// (used by the audio supervisor to pre-attach Process Loopback before an app plays its first sound).
pub fn scan_visible_app_exes() -> Vec<String> {
    let mut visible_pids: HashMap<u32, String> = HashMap::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_win_cb),
            LPARAM(&mut visible_pids as *mut HashMap<u32, String> as isize),
        );
    }
    let mut exes = std::collections::HashSet::new();
    for pid in visible_pids.keys() {
        if let Some(full_path) = process_image_path(*pid) {
            if let Some(exe) = Path::new(&full_path)
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
            {
                if !matches!(exe.as_str(), "sona.exe" | "sonata.exe") {
                    exes.insert(exe);
                }
            }
        }
    }
    exes.into_iter().collect()
}

/// Opens a modern native Windows 11 Folder Picker dialog on an STA thread.
pub fn pick_folder_dialog(title: &str) -> Option<String> {
    let title_owned = title.to_string();
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let res = (|| -> Option<String> {
            let dlg: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
            let opts = dlg.GetOptions().ok()?;
            let _ = dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
            let title_w: Vec<u16> = title_owned.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = dlg.SetTitle(PCWSTR(title_w.as_ptr()));
            if dlg.Show(None).is_err() {
                return None;
            }
            let item = dlg.GetResult().ok()?;
            let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0 as *const c_void));
            path
        })();
        CoUninitialize();
        res
    })
    .join()
    .ok()
    .flatten()
}
