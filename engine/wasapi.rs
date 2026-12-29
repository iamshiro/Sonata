use crate::apps::scan_visible_app_exes;
use crate::audio::render_session_pids;
use crate::ringbuf::{RingConsumer, RingProducer, StereoResampler};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use windows::core::{implement, Interface, GUID, HRESULT, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;

const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentThread, SetEvent, SetThreadPriority, WaitForSingleObject,
    THREAD_PRIORITY_TIME_CRITICAL,
};

const WAVE_FORMAT_PCM_TAG: u16 = 1;

/// Requests 1 ms Windows scheduler resolution (instead of default 15.6 ms) and MMCSS "Pro Audio"
/// priority so real-time audio capture, mix, and render threads never suffer OS scheduling glitches.
pub struct ProAudioThreadGuard {
    timer_set: bool,
    avrt_handle: isize,
}

impl ProAudioThreadGuard {
    pub fn enter() -> Self {
        #[link(name = "winmm")]
        extern "system" {
            fn timeBeginPeriod(u_period: u32) -> u32;
        }
        let timer_set = unsafe { timeBeginPeriod(1) == 0 };
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        }
        let mut avrt_handle = 0isize;
        unsafe {
            let dll: Vec<u16> = "avrt.dll\0".encode_utf16().collect();
            if let Ok(hmod) = LoadLibraryW(PCWSTR(dll.as_ptr())) {
                if let Some(proc) =
                    GetProcAddress(hmod, windows::core::s!("AvSetMmThreadCharacteristicsW"))
                {
                    type AvSetFn = unsafe extern "system" fn(*const u16, *mut u32) -> isize;
                    let f: AvSetFn = std::mem::transmute(proc);
                    let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
                    let mut idx = 0u32;
                    avrt_handle = f(task.as_ptr(), &mut idx);
                }
            }
        }
        Self {
            timer_set,
            avrt_handle,
        }
    }
}

impl Drop for ProAudioThreadGuard {
    fn drop(&mut self) {
        #[link(name = "winmm")]
        extern "system" {
            fn timeEndPeriod(u_period: u32) -> u32;
        }
        if self.avrt_handle != 0 {
            unsafe {
                let dll: Vec<u16> = "avrt.dll\0".encode_utf16().collect();
                if let Ok(hmod) = LoadLibraryW(PCWSTR(dll.as_ptr())) {
                    if let Some(proc) =
                        GetProcAddress(hmod, windows::core::s!("AvRevertMmThreadCharacteristics"))
                    {
                        type AvRevFn = unsafe extern "system" fn(isize) -> i32;
                        let f: AvRevFn = std::mem::transmute(proc);
                        let _ = f(self.avrt_handle);
                    }
                }
            }
        }
        if self.timer_set {
            unsafe {
                let _ = timeEndPeriod(1);
            }
        }
    }
}

#[repr(C)]
struct RawPropVariantBlob {
    vt: u16, // VT_BLOB = 65
    w_reserved1: u16,
    w_reserved2: u16,
    w_reserved3: u16,
    cb_size: u32,
    _pad: u32,
    p_blob_data: *mut u8,
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct ActivationHandler {
    event: HANDLE,
    result: Mutex<Option<Result<IAudioClient, String>>>,
}

// The completion may arrive after the waiting thread times out. The handler
// owns the event until COM releases its last reference, including on errors.
impl Drop for ActivationHandler {
    fn drop(&mut self) {
        unsafe { let _ = CloseHandle(self.event); }
    }
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
    fn ActivateCompleted(
        &self,
        activateoperation: Option<&IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let res = (|| -> Result<IAudioClient, String> {
            let op = activateoperation.ok_or_else(|| "Missing activation operation".to_string())?;
            let mut hr = HRESULT(0);
            let mut unk = None;
            unsafe {
                op.GetActivateResult(&mut hr, &mut unk)
                    .map_err(|e| e.to_string())?;
            }
            if hr.is_err() {
                return Err(format!("ActivateResult HRESULT: {:?}", hr));
            }
            let unk = unk.ok_or_else(|| "Null audio client".to_string())?;
            unk.cast::<IAudioClient>().map_err(|e| e.to_string())
        })();
        if let Ok(mut guard) = self.result.lock() {
            *guard = Some(res);
        }
        unsafe {
            let _ = SetEvent(self.event);
        }
        Ok(())
    }
}

fn make_stereo_float_format(sample_rate: u32) -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
        nChannels: 2,
        nSamplesPerSec: sample_rate,
        nAvgBytesPerSec: sample_rate * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ProcessNode {
    ppid: u32,
    exe: String,
}

/// System shell / launcher / broker executables that spawn unrelated user applications.
/// NEVER capture these with `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE`, because
/// Windows captures their entire child process tree (e.g. `explorer.exe` -> `spotify.exe`,
/// `chrome.exe`, `discord.exe`), causing assigned channels like Music to leak into System.
const SHELL_CONTAINER_EXES: &[&str] = &[
    "explorer.exe",
    "svchost.exe",
    "services.exe",
    "wininit.exe",
    "winlogon.exe",
    "csrss.exe",
    "smss.exe",
    "lsass.exe",
    "sihost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "runtimebroker.exe",
    "applicationframehost.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "windowsterminal.exe",
    "conhost.exe",
    "audiodg.exe",
    "dwm.exe",
    "sona.exe",
    "sonata.exe",
];

pub(crate) fn snapshot_processes() -> HashMap<u32, ProcessNode> {
    let mut map = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return map;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                if entry.th32ProcessID != 0 {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let exe = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
                    map.insert(
                        entry.th32ProcessID,
                        ProcessNode {
                            ppid: entry.th32ParentProcessID,
                            exe,
                        },
                    );
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    map
}

fn has_ancestor_in(pid: u32, targets: &HashSet<u32>, procs: &HashMap<u32, ProcessNode>) -> bool {
    let mut cur = match procs.get(&pid) {
        Some(n) => n.ppid,
        None => return false,
    };
    for _ in 0..32 {
        if cur == 0 || cur == pid {
            return false;
        }
        if targets.contains(&cur) {
            return true;
        }
        cur = match procs.get(&cur) {
            Some(n) if n.ppid != cur => n.ppid,
            _ => return false,
        };
    }
    false
}

pub(crate) fn select_root_pids_for_apps(
    procs: &HashMap<u32, ProcessNode>,
    target_apps: &[String],
) -> Vec<u32> {
    if target_apps.is_empty() {
        return Vec::new();
    }
    let wanted: HashSet<String> = target_apps.iter().map(|s| s.to_lowercase()).collect();
    let matched: HashSet<u32> = procs
        .iter()
        .filter(|(&pid, node)| pid != 0 && wanted.contains(&node.exe))
        .map(|(&pid, _)| pid)
        .collect();

    let mut roots: Vec<u32> = matched
        .iter()
        .copied()
        .filter(|&pid| !has_ancestor_in(pid, &matched, procs))
        .collect();
    roots.sort_unstable();
    roots
}

fn select_unassigned_root_pids(
    procs: &HashMap<u32, ProcessNode>,
    candidate_exes: &HashSet<String>,
    assigned_apps: &HashSet<String>,
    self_pid: u32,
) -> Vec<u32> {
    if candidate_exes.is_empty() {
        return Vec::new();
    }

    // 1. Protect Sona itself and every process belonging to any explicitly assigned app.
    let mut protected_pids: HashSet<u32> = HashSet::new();
    if self_pid != 0 {
        protected_pids.insert(self_pid);
    }
    for (&pid, node) in procs {
        if matches!(node.exe.as_str(), "sona.exe" | "sonata.exe") || assigned_apps.contains(&node.exe) {
            protected_pids.insert(pid);
        }
    }

    // 2. Collect all ancestors of protected PIDs so INCLUDE_TARGET_PROCESS_TREE on a parent
    //    (e.g. explorer.exe, steam.exe, launcher) can NEVER pull an assigned app into System.
    let mut forbidden_ancestors: HashSet<u32> = HashSet::new();
    for &pid in &protected_pids {
        let mut cur = match procs.get(&pid) {
            Some(n) => n.ppid,
            None => 0,
        };
        for _ in 0..32 {
            if cur == 0 || cur == pid || !forbidden_ancestors.insert(cur) {
                break;
            }
            cur = match procs.get(&cur) {
                Some(n) if n.ppid != cur => n.ppid,
                _ => 0,
            };
        }
    }

    // 3. Keep only safe candidate PIDs: not shell containers, not protected,
    //    not ancestors of protected apps, and not descendants of protected apps.
    let matched: HashSet<u32> = procs
        .iter()
        .filter(|(&pid, node)| {
            pid != 0
                && candidate_exes.contains(&node.exe)
                && !SHELL_CONTAINER_EXES.contains(&node.exe.as_str())
                && !protected_pids.contains(&pid)
                && !forbidden_ancestors.contains(&pid)
                && !has_ancestor_in(pid, &protected_pids, procs)
        })
        .map(|(&pid, _)| pid)
        .collect();

    let mut roots: Vec<u32> = matched
        .iter()
        .copied()
        .filter(|&pid| !has_ancestor_in(pid, &matched, procs))
        .collect();
    roots.sort_unstable();
    roots
}

/// Find top-level PIDs for the given lowercase exe names (e.g. `["discord.exe", "chrome.exe"]`).
/// Because WASAPI Process Loopback captures the entire process tree, child processes whose
/// ancestor is already in the matched set are excluded so audio is never double-captured.
pub fn find_root_pids_for_apps(target_apps: &[String]) -> Vec<u32> {
    if target_apps.is_empty() {
        return Vec::new();
    }
    let procs = snapshot_processes();
    select_root_pids_for_apps(&procs, target_apps)
}

/// Finds root PIDs of all currently present Windows audio-emitting apps AND visible
/// desktop apps / leaf notification hosts that are NOT already assigned to another Sona
/// channel (and strictly excludes Sona, shell containers like `explorer.exe`, and any
/// ancestor or descendant of assigned apps so assigned channels never leak into System).
pub fn find_unassigned_audio_pids(procs: &HashMap<u32, ProcessNode>, assigned_apps: &HashSet<String>) -> Vec<u32> {
    let mut unassigned_exes: HashSet<String> = HashSet::new();

    // 1. Active/inactive WASAPI audio sessions
    for pid in render_session_pids() {
        if let Some(node) = procs.get(&pid) {
            if !assigned_apps.contains(&node.exe) && !SHELL_CONTAINER_EXES.contains(&node.exe.as_str()) {
                unassigned_exes.insert(node.exe.clone());
            }
        }
    }

    // 2. Currently open visible desktop apps (so games/players are captured BEFORE first sound!)
    for exe in scan_visible_app_exes() {
        if !assigned_apps.contains(&exe) && !SHELL_CONTAINER_EXES.contains(&exe.as_str()) {
            unassigned_exes.insert(exe);
        }
    }

    // 3. Leaf Windows notification host & tray messenger (never explorer.exe/svchost.exe!)
    for sys_exe in ["shellexperiencehost.exe", "telegram.exe"] {
        if !assigned_apps.contains(sys_exe) {
            unassigned_exes.insert(sys_exe.to_string());
        }
    }

    if unassigned_exes.is_empty() {
        return Vec::new();
    }
    select_unassigned_root_pids(procs, &unassigned_exes, assigned_apps, std::process::id())
}

fn activate_process_loopback_client(pid: u32, exclude: bool) -> Result<IAudioClient, String> {
    unsafe {
        let event = CreateEventW(None, false, false, None).map_err(|e| e.to_string())?;
        let handler_impl = ActivationHandler {
            event,
            result: Mutex::new(None),
        };
        let handler: IActivateAudioInterfaceCompletionHandler = handler_impl.into();

        let mode = if exclude {
            PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
        } else {
            PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
        };
        let mut act_params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: mode,
                },
            },
        };

        let raw_pv = RawPropVariantBlob {
            vt: 65, // VT_BLOB
            w_reserved1: 0,
            w_reserved2: 0,
            w_reserved3: 0,
            cb_size: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            _pad: 0,
            p_blob_data: (&mut act_params as *mut AUDIOCLIENT_ACTIVATION_PARAMS) as *mut u8,
        };

        let _op = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&raw_pv as *const RawPropVariantBlob as *const PROPVARIANT),
            &handler,
        )
        .map_err(|e| format!("ActivateAudioInterfaceAsync: {}", e))?;

        let wait = WaitForSingleObject(event, 3000);
        if wait != WAIT_OBJECT_0 {
            return Err("Process loopback activation timed out".into());
        }

        let handler_ref: &ActivationHandler = windows::core::AsImpl::as_impl(&handler);
        let out = handler_ref
            .result
            .lock()
            .ok()
            .and_then(|mut g| g.take())
            .unwrap_or_else(|| Err("No activation result".into()));
        out
    }
}

/// Captures a Windows process tree (or excludes a PID for System catch-all) into `producer`.
pub fn spawn_process_loopback_capture(
    pid: u32,
    exclude: bool,
    target_sr: Arc<AtomicU32>,
    producer: RingProducer,
    stop: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name(format!("sona-proc-{}", pid))
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let _pro = ProAudioThreadGuard::enter();
            while !stop.load(Ordering::Relaxed) {
                let res = run_process_loopback(pid, exclude, &target_sr, &producer, &stop);
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if res.is_err() {
                    for _ in 0..8 {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }
            unsafe { CoUninitialize() };
        })
        .expect("spawn process loopback thread")
}

fn run_process_loopback(
    pid: u32,
    exclude: bool,
    target_sr: &Arc<AtomicU32>,
    producer: &RingProducer,
    stop: &Arc<AtomicBool>,
) -> Result<(), String> {
    let client = activate_process_loopback_client(pid, exclude)?;
    let capture_sr = target_sr.load(Ordering::Relaxed).max(44100);
    let wfx = make_stereo_float_format(capture_sr);

    unsafe {
        let event = CreateEventW(None, false, false, None).map_err(|e| e.to_string())?;
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

        // Shared-mode hnsBufferDuration is the internal FIFO capacity (NOT delivery latency —
        // WASAPI still wakes the event every 10 ms engine period). 100 ms prevents internal
        // DATA_DISCONTINUITY overflows under transient OS/GPU scheduling spikes.
        if let Err(e) = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            1_000_000, // 100 ms internal shared buffer capacity
            0,
            &wfx,
            None,
        ) {
            let _ = CloseHandle(event);
            return Err(e.to_string());
        }
        if let Err(e) = client.SetEventHandle(event) {
            let _ = CloseHandle(event);
            return Err(e.to_string());
        }
        let capture: IAudioCaptureClient = match client.GetService() {
            Ok(c) => c,
            Err(e) => {
                let _ = CloseHandle(event);
                return Err(e.to_string());
            }
        };
        if let Err(e) = client.Start() {
            let _ = CloseHandle(event);
            return Err(e.to_string());
        }

        let mut resampler = StereoResampler::new(capture_sr, capture_sr);
        let mut rs_out: Vec<f32> = Vec::with_capacity(4096);
        let mut silence_buf: Vec<f32> = Vec::with_capacity(2048);
        let hangover_max = (capture_sr as usize / 4).max(4800); // 250 ms continuous tail hangover
        let mut hangover_frames: usize = 0;
        let mut capture_err: Option<String> = None;

        while !stop.load(Ordering::Relaxed) {
            let _ = WaitForSingleObject(event, 15);
            loop {
                let pkt_len = match capture.GetNextPacketSize() {
                    Ok(n) => n,
                    Err(e) => {
                        capture_err = Some(e.to_string());
                        break;
                    }
                };
                if pkt_len == 0 {
                    break;
                }
                let mut data_ptr: *mut u8 = ptr::null_mut();
                let mut num_frames = 0u32;
                let mut buf_flags = 0u32;
                if let Err(e) = capture.GetBuffer(
                    &mut data_ptr,
                    &mut num_frames,
                    &mut buf_flags,
                    None,
                    None,
                ) {
                    capture_err = Some(e.to_string());
                    break;
                }
                let frames = num_frames as usize;
                if frames > 0 {
                    let is_silent = (buf_flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0
                        || data_ptr.is_null();

                    let mut to_push: Option<&[f32]> = None;
                    if !is_silent {
                        let slice = std::slice::from_raw_parts(data_ptr as *const f32, frames * 2);
                        let active = slice.iter().any(|&s| s.abs() > 1e-6);
                        if active {
                            hangover_frames = hangover_max;
                            to_push = Some(slice);
                        } else if hangover_frames > 0 {
                            hangover_frames = hangover_frames.saturating_sub(frames);
                            to_push = Some(slice);
                        }
                    } else if hangover_frames > 0 {
                        // Keep pushing zero frames through brief mid-stream silent packets / tail
                        // so speech pauses and notification tails never starve the jitter buffer.
                        hangover_frames = hangover_frames.saturating_sub(frames);
                        if silence_buf.len() < frames * 2 {
                            silence_buf.resize(frames * 2, 0.0);
                        }
                        to_push = Some(&silence_buf[..frames * 2]);
                    }

                    if let Some(slice) = to_push {
                        let dst_sr = target_sr.load(Ordering::Relaxed).max(44100);
                        resampler.set_rates(capture_sr, dst_sr);
                        if capture_sr == dst_sr {
                            producer.push_stereo(slice);
                        } else {
                            rs_out.clear();
                            resampler.process(slice, &mut rs_out);
                            producer.push_stereo(&rs_out);
                        }
                    }
                }
                let _ = capture.ReleaseBuffer(num_frames);
            }
            if capture_err.is_some() {
                break;
            }
        }

        let _ = client.Stop();
        let _ = CloseHandle(event);
        if let Some(err) = capture_err {
            return Err(err);
        }
    }
    Ok(())
}

fn open_device_by_id(id: &str) -> Result<IMMDevice, String> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
        enumerator
            .GetDevice(PCWSTR(wide.as_ptr()))
            .map_err(|e| format!("Устройство не найдено: {}", e))
    }
}

#[derive(Clone, Copy)]
enum SampleFmt {
    Float32,
    Int16,
    Int24,
    Int32,
}

unsafe fn parse_mix_format(wfx: *const WAVEFORMATEX) -> (u32, usize, SampleFmt) {
    let base = *wfx;
    let sr = base.nSamplesPerSec.max(8000);
    let ch = (base.nChannels as usize).max(1);
    let bits = base.wBitsPerSample;
    let fmt = if base.wFormatTag == WAVE_FORMAT_IEEE_FLOAT as u16 {
        SampleFmt::Float32
    } else if base.wFormatTag == WAVE_FORMAT_PCM_TAG {
        match bits {
            16 => SampleFmt::Int16,
            24 => SampleFmt::Int24,
            _ => SampleFmt::Int32,
        }
    } else if base.wFormatTag as u32 == WAVE_FORMAT_EXTENSIBLE {
        let ext = *(wfx as *const WAVEFORMATEXTENSIBLE);
        let sub = ext.SubFormat;
        if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
            SampleFmt::Float32
        } else if sub == KSDATAFORMAT_SUBTYPE_PCM {
            match bits {
                16 => SampleFmt::Int16,
                24 => SampleFmt::Int24,
                _ => SampleFmt::Int32,
            }
        } else {
            SampleFmt::Float32
        }
    } else {
        SampleFmt::Float32
    };
    (sr, ch, fmt)
}

unsafe fn decode_to_stereo_f32(
    data: *const u8,
    frames: usize,
    channels: usize,
    fmt: SampleFmt,
    out: &mut Vec<f32>,
) {
    out.clear();
    out.reserve(frames * 2);
    for f in 0..frames {
        let base_idx = f * channels;
        let read_ch = |c: usize| -> f32 {
            let idx = base_idx + c.min(channels - 1);
            match fmt {
                SampleFmt::Float32 => *(data as *const f32).add(idx),
                SampleFmt::Int16 => (*(data as *const i16).add(idx) as f32) * (1.0 / 32768.0),
                SampleFmt::Int32 => (*(data as *const i32).add(idx) as f32) * (1.0 / 2147483648.0),
                SampleFmt::Int24 => {
                    let p = data.add(idx * 3);
                    let v = (*p as i32) | ((*p.add(1) as i32) << 8) | ((*p.add(2) as i8 as i32) << 16);
                    (v as f32) * (1.0 / 8388608.0)
                }
            }
        };
        let l = read_ch(0);
        let r = if channels >= 2 { read_ch(1) } else { l };
        out.push(l);
        out.push(r);
    }
}

/// Keeps a WASAPI render endpoint continuously clocked during loopback capture (OBS Studio technique)
/// so short Windows notifications and alerts play with zero endpoint wake-up delay or tail truncation.
struct SilentLoopbackKeepalive {
    client: IAudioClient,
    render: IAudioRenderClient,
    buf_frames: u32,
}

impl SilentLoopbackKeepalive {
    unsafe fn start(dev: &IMMDevice, mix_ptr: *const WAVEFORMATEX) -> Option<Self> {
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).ok()?;
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, mix_ptr, None)
            .ok()?;
        let buf_frames = client.GetBufferSize().ok()?;
        let render: IAudioRenderClient = client.GetService().ok()?;
        if render.GetBuffer(buf_frames).is_ok() {
            let _ = render.ReleaseBuffer(buf_frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
        }
        client.Start().ok()?;
        Some(Self {
            client,
            render,
            buf_frames,
        })
    }

    unsafe fn tick(&self) {
        if let Ok(pad) = self.client.GetCurrentPadding() {
            let avail = self.buf_frames.saturating_sub(pad);
            if avail >= self.buf_frames / 2 && self.render.GetBuffer(avail).is_ok() {
                let _ = self
                    .render
                    .ReleaseBuffer(avail, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
            }
        }
    }
}

impl Drop for SilentLoopbackKeepalive {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// Captures any WASAPI Capture device (`loopback = false`) or Render Loopback device (`loopback = true`).
pub fn spawn_device_capture(
    device_id: String,
    loopback: bool,
    target_sr: Arc<AtomicU32>,
    producer: RingProducer,
    stop: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("sona-wasapi-in".into())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let _pro = ProAudioThreadGuard::enter();
            while !stop.load(Ordering::Relaxed) {
                let res = run_device_capture(&device_id, loopback, &target_sr, &producer, &stop);
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if res.is_err() {
                    for _ in 0..20 {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }
            unsafe { CoUninitialize() };
        })
        .expect("spawn device capture thread")
}

fn run_device_capture(
    device_id: &str,
    loopback: bool,
    target_sr: &Arc<AtomicU32>,
    producer: &RingProducer,
    stop: &Arc<AtomicBool>,
) -> Result<(), String> {
    let dev = open_device_by_id(device_id)?;
    unsafe {
        let client: IAudioClient = dev
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| e.to_string())?;
        let mix_ptr = client.GetMixFormat().map_err(|e| e.to_string())?;
        let (src_sr, ch, fmt) = parse_mix_format(mix_ptr);

        let keepalive = if loopback {
            SilentLoopbackKeepalive::start(&dev, mix_ptr)
        } else {
            None
        };

        let flags = if loopback {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        } else {
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK
        };
        let event = if !loopback {
            Some(CreateEventW(None, false, false, None).map_err(|e| {
                CoTaskMemFree(Some(mix_ptr as *const c_void));
                e.to_string()
            })?)
        } else {
            None
        };

        let init_res = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            1_000_000, // 100 ms internal shared buffer capacity (zero extra latency, no overflows)
            0,
            mix_ptr,
            None,
        );
        CoTaskMemFree(Some(mix_ptr as *const c_void));
        if let Err(e) = init_res {
            if let Some(ev) = event {
                let _ = CloseHandle(ev);
            }
            return Err(e.to_string());
        }

        if let Some(ev) = event {
            if let Err(e) = client.SetEventHandle(ev) {
                let _ = CloseHandle(ev);
                return Err(e.to_string());
            }
        }

        let capture: IAudioCaptureClient = match client.GetService() {
            Ok(c) => c,
            Err(e) => {
                if let Some(ev) = event {
                    let _ = CloseHandle(ev);
                }
                return Err(e.to_string());
            }
        };
        if let Err(e) = client.Start() {
            if let Some(ev) = event {
                let _ = CloseHandle(ev);
            }
            return Err(e.to_string());
        }

        let mut decoded: Vec<f32> = Vec::with_capacity(4096);
        let mut resampled: Vec<f32> = Vec::with_capacity(4096);
        let mut resampler =
            StereoResampler::new(src_sr, target_sr.load(Ordering::Relaxed).max(44100));
        let hangover_max = (src_sr as usize / 4).max(4800); // 250 ms hangover for loopback silence
        let mut hangover_frames: usize = 0;
        let mut capture_err: Option<String> = None;

        while !stop.load(Ordering::Relaxed) {
            if let Some(ref ka) = keepalive {
                ka.tick();
            }
            if let Some(ev) = event {
                let _ = WaitForSingleObject(ev, 25);
            } else {
                thread::sleep(Duration::from_millis(2));
            }
            loop {
                let pkt_len = match capture.GetNextPacketSize() {
                    Ok(n) => n,
                    Err(e) => {
                        capture_err = Some(e.to_string());
                        break;
                    }
                };
                if pkt_len == 0 {
                    break;
                }
                let mut data_ptr: *mut u8 = ptr::null_mut();
                let mut num_frames = 0u32;
                let mut buf_flags = 0u32;
                if let Err(e) = capture.GetBuffer(
                    &mut data_ptr,
                    &mut num_frames,
                    &mut buf_flags,
                    None,
                    None,
                ) {
                    capture_err = Some(e.to_string());
                    break;
                }
                let frames = num_frames as usize;
                if frames > 0 {
                    let is_silent = (buf_flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0
                        || data_ptr.is_null();

                    let should_push = if !loopback {
                        // Hardware capture inputs always stream continuously
                        if is_silent {
                            decoded.clear();
                            decoded.resize(frames * 2, 0.0);
                        } else {
                            decode_to_stereo_f32(data_ptr, frames, ch, fmt, &mut decoded);
                        }
                        true
                    } else if !is_silent {
                        decode_to_stereo_f32(data_ptr, frames, ch, fmt, &mut decoded);
                        if decoded.iter().any(|&s| s.abs() > 1e-6) {
                            hangover_frames = hangover_max;
                            true
                        } else if hangover_frames > 0 {
                            hangover_frames = hangover_frames.saturating_sub(frames);
                            true
                        } else {
                            false
                        }
                    } else if hangover_frames > 0 {
                        hangover_frames = hangover_frames.saturating_sub(frames);
                        decoded.clear();
                        decoded.resize(frames * 2, 0.0);
                        true
                    } else {
                        false
                    };

                    if should_push {
                        let dst_sr = target_sr.load(Ordering::Relaxed).max(44100);
                        resampler.set_rates(src_sr, dst_sr);
                        if src_sr == dst_sr {
                            producer.push_stereo(&decoded);
                        } else {
                            resampled.clear();
                            resampler.process(&decoded, &mut resampled);
                            producer.push_stereo(&resampled);
                        }
                    }
                }
                let _ = capture.ReleaseBuffer(num_frames);
            }
            if capture_err.is_some() {
                break;
            }
        }

        let _ = client.Stop();
        if let Some(ev) = event {
            let _ = CloseHandle(ev);
        }
        drop(keepalive);
        if let Some(err) = capture_err {
            return Err(err);
        }
    }
    Ok(())
}

/// Low-latency event-driven WASAPI Render output for Personal Mix (non-ASIO), Stream Mix, or Mic FX.
pub fn spawn_wasapi_render(
    device_id: String,
    consumer: RingConsumer,
    engine_sr: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    err_out: Arc<Mutex<Option<String>>>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("sona-wasapi-out".into())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let _pro = ProAudioThreadGuard::enter();
            while !stop.load(Ordering::Relaxed) {
                match run_wasapi_render(&device_id, &consumer, &engine_sr, &stop) {
                    Ok(()) => {
                        if let Ok(mut e) = err_out.lock() {
                            *e = None;
                        }
                    }
                    Err(msg) => {
                        if let Ok(mut e) = err_out.lock() {
                            *e = Some(msg);
                        }
                        for _ in 0..20 {
                            if stop.load(Ordering::Relaxed) {
                                break;
                            }
                            thread::sleep(Duration::from_millis(50));
                        }
                    }
                }
            }
            unsafe { CoUninitialize() };
        })
        .expect("spawn wasapi render thread")
}

fn run_wasapi_render(
    device_id: &str,
    consumer: &RingConsumer,
    engine_sr: &Arc<AtomicU32>,
    stop: &Arc<AtomicBool>,
) -> Result<(), String> {
    let dev = open_device_by_id(device_id)?;
    unsafe {
        let client: IAudioClient = dev
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| e.to_string())?;
        let sr = engine_sr.load(Ordering::Relaxed).max(44100);
        let wfx = make_stereo_float_format(sr);

        let event = CreateEventW(None, false, false, None).map_err(|e| e.to_string())?;
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

        if let Err(e) = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            300_000, // 30 ms shared render buffer (3 engine periods, glitch-free)
            0,
            &wfx,
            None,
        ) {
            let _ = CloseHandle(event);
            return Err(format!("WASAPI Render init: {}", e));
        }

        if let Err(e) = client.SetEventHandle(event) {
            let _ = CloseHandle(event);
            return Err(e.to_string());
        }

        let buf_frames = client.GetBufferSize().map_err(|e| {
            let _ = CloseHandle(event);
            e.to_string()
        })? as usize;
        let render: IAudioRenderClient = match client.GetService() {
            Ok(r) => r,
            Err(e) => {
                let _ = CloseHandle(event);
                return Err(e.to_string());
            }
        };

        // Pre-fill initial silence
        if let Ok(ptr) = render.GetBuffer(buf_frames as u32) {
            std::ptr::write_bytes(ptr, 0, buf_frames * 8);
            let _ = render.ReleaseBuffer(buf_frames as u32, 0);
        }

        if let Err(e) = client.Start() {
            let _ = CloseHandle(event);
            return Err(e.to_string());
        }

        let mut temp: Vec<f32> = vec![0.0f32; buf_frames * 2];
        let max_drift = (sr as usize / 10).max(buf_frames * 4); // only trim if > 100 ms drift
        let trim_target = (sr as usize / 30).max(buf_frames * 2);

        while !stop.load(Ordering::Relaxed) {
            // Re-init if engine sample rate changed (e.g. ASIO changed 48k -> 96k)
            if engine_sr.load(Ordering::Relaxed).max(44100) != sr {
                break;
            }
            let _ = WaitForSingleObject(event, 40);
            let Ok(padding) = client.GetCurrentPadding() else {
                break;
            };
            let avail = buf_frames.saturating_sub(padding as usize);
            if avail == 0 {
                continue;
            }
            if consumer.available_frames() > max_drift {
                consumer.trim_to(trim_target);
            }
            if temp.len() < avail * 2 {
                temp.resize(avail * 2, 0.0);
            }
            consumer.pop_stereo(&mut temp[..avail * 2]);

            if let Ok(dst_ptr) = render.GetBuffer(avail as u32) {
                let dst = std::slice::from_raw_parts_mut(dst_ptr as *mut f32, avail * 2);
                dst.copy_from_slice(&temp[..avail * 2]);
                let _ = render.ReleaseBuffer(avail as u32, 0);
            }
        }

        let _ = client.Stop();
        let _ = CloseHandle(event);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc_map(entries: &[(u32, u32, &str)]) -> HashMap<u32, ProcessNode> {
        entries
            .iter()
            .map(|&(pid, ppid, exe)| {
                (
                    pid,
                    ProcessNode {
                        ppid,
                        exe: exe.to_lowercase(),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn system_catchall_never_captures_explorer_or_assigned_music_tree() {
        let procs = proc_map(&[
            (1000, 4, "svchost.exe"),
            (15364, 1000, "explorer.exe"),
            (24660, 15364, "spotify.exe"),
            (24661, 24660, "spotify.exe"),
            (24662, 24660, "msedgewebview2.exe"),
            (11956, 15364, "chrome.exe"),
            (5136, 1000, "shellexperiencehost.exe"),
            (7777, 15364, "vlc.exe"),
            (7778, 7777, "vlc.exe"),
            (9999, 15364, "sona.exe"),
            (9998, 9999, "msedgewebview2.exe"),
            (9997, 15364, "sonata.exe"),
            (9996, 9997, "msedgewebview2.exe"),
        ]);

        let assigned: HashSet<String> = ["spotify.exe", "chrome.exe"]
            .into_iter()
            .map(String::from)
            .collect();
        let candidates: HashSet<String> = [
            "explorer.exe",
            "shellexperiencehost.exe",
            "vlc.exe",
            "msedgewebview2.exe",
            "spotify.exe",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let pids = select_unassigned_root_pids(&procs, &candidates, &assigned, 9999);
        assert_eq!(pids, vec![5136, 7777]);
    }

    #[test]
    fn system_catchall_excludes_launcher_ancestor_of_assigned_game() {
        let procs = proc_map(&[
            (100, 4, "explorer.exe"),
            (200, 100, "steam.exe"),
            (300, 200, "cs2.exe"),
            (400, 100, "obs64.exe"),
        ]);
        let assigned: HashSet<String> = ["cs2.exe"].into_iter().map(String::from).collect();
        let candidates: HashSet<String> = ["steam.exe", "obs64.exe"]
            .into_iter()
            .map(String::from)
            .collect();

        // steam.exe is an ancestor of assigned cs2.exe, so capturing steam.exe's tree would leak cs2.exe!
        let pids = select_unassigned_root_pids(&procs, &candidates, &assigned, 9999);
        assert_eq!(pids, vec![400]);
    }

    #[test]
    fn root_pids_deduplicates_nested_children_across_helper() {
        let procs = proc_map(&[
            (10, 1, "spotify.exe"),
            (11, 10, "helper.exe"),
            (12, 11, "spotify.exe"),
            (20, 1, "spotify.exe"),
        ]);
        let roots = select_root_pids_for_apps(&procs, &["spotify.exe".into()]);
        assert_eq!(roots, vec![10, 20]);
    }
}
