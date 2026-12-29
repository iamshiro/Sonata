use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_void, CStr};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use windows::core::{GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSIDFromString, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE,
    KEY_READ, REG_SZ,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
};

const ASE_OK: i32 = 0;
const ASE_SUCCESS: i32 = 0x3f4847a0;

// ASIO sample types
const ASIOST_INT16_LSB: i32 = 16;
const ASIOST_INT24_LSB: i32 = 17;
const ASIOST_INT32_LSB: i32 = 18;
const ASIOST_FLOAT32_LSB: i32 = 19;
const ASIOST_FLOAT64_LSB: i32 = 20;
const ASIOST_INT32_LSB16: i32 = 24;
const ASIOST_INT32_LSB18: i32 = 25;
const ASIOST_INT32_LSB20: i32 = 26;
const ASIOST_INT32_LSB24: i32 = 27;

#[repr(C)]
struct IAsioVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    init: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
    get_driver_name: unsafe extern "C" fn(*mut c_void, *mut c_char),
    get_driver_version: unsafe extern "C" fn(*mut c_void) -> i32,
    get_error_message: unsafe extern "C" fn(*mut c_void, *mut c_char),
    start: unsafe extern "C" fn(*mut c_void) -> i32,
    stop: unsafe extern "C" fn(*mut c_void) -> i32,
    get_channels: unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32) -> i32,
    get_latencies: unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32) -> i32,
    get_buffer_size:
        unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32, *mut i32, *mut i32) -> i32,
    can_sample_rate: unsafe extern "C" fn(*mut c_void, f64) -> i32,
    get_sample_rate: unsafe extern "C" fn(*mut c_void, *mut f64) -> i32,
    set_sample_rate: unsafe extern "C" fn(*mut c_void, f64) -> i32,
    get_clock_sources: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut i32) -> i32,
    set_clock_source: unsafe extern "C" fn(*mut c_void, i32) -> i32,
    get_sample_position: unsafe extern "C" fn(*mut c_void, *mut i64, *mut i64) -> i32,
    get_channel_info: unsafe extern "C" fn(*mut c_void, *mut AsioChannelInfo) -> i32,
    create_buffers:
        unsafe extern "C" fn(*mut c_void, *mut AsioBufferInfo, i32, i32, *const AsioCallbacks) -> i32,
    dispose_buffers: unsafe extern "C" fn(*mut c_void) -> i32,
    control_panel: unsafe extern "C" fn(*mut c_void) -> i32,
    future: unsafe extern "C" fn(*mut c_void, i32, *mut c_void) -> i32,
    output_ready: unsafe extern "C" fn(*mut c_void) -> i32,
}

#[repr(C)]
struct IAsio {
    vtbl: *const IAsioVtbl,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AsioChannelInfo {
    channel: i32,
    is_input: i32,
    is_active: i32,
    channel_group: i32,
    sample_type: i32,
    name: [c_char; 32],
}

impl Default for AsioChannelInfo {
    fn default() -> Self {
        Self {
            channel: 0,
            is_input: 0,
            is_active: 0,
            channel_group: 0,
            sample_type: 0,
            name: [0; 32],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AsioBufferInfo {
    is_input: i32,
    channel_num: i32,
    buffers: [*mut c_void; 2],
}

#[repr(C)]
struct AsioCallbacks {
    buffer_switch: unsafe extern "C" fn(i32, i32),
    sample_rate_did_change: unsafe extern "C" fn(f64),
    asio_message: unsafe extern "C" fn(i32, i32, *mut c_void, *mut f64) -> i32,
    buffer_switch_time_info: unsafe extern "C" fn(*mut c_void, i32, i32) -> *mut c_void,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AsioDriverEntry {
    pub name: String,
    pub clsid: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct AsioStatus {
    pub running: bool,
    pub driver: String,
    pub sample_rate: u32,
    pub buffer_size: usize,
    pub input_latency_samples: i32,
    pub output_latency_samples: i32,
    pub roundtrip_ms: f32,
    pub input_channels: Vec<String>,
    pub output_channels: Vec<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AsioConfig {
    pub driver: String,
    pub in_left: i32,
    pub in_right: i32, // -1 means mono from in_left
    pub out_left: i32,
    pub out_right: i32,
    pub use_output: bool, // If true, Personal Mix outputs directly via ASIO
}

impl Default for AsioConfig {
    fn default() -> Self {
        Self {
            driver: String::new(),
            in_left: 0,
            in_right: -1,
            out_left: 0,
            out_right: 1,
            use_output: true,
        }
    }
}

pub type AsioProcessFn = Box<dyn FnMut(&[f32], &mut [f32], usize, u32) + Send + 'static>;

struct RtContext {
    drv: *mut IAsio,
    use_output_ready: bool,
    buf_infos: Vec<AsioBufferInfo>,
    in_types: Vec<i32>,
    out_types: Vec<i32>,
    in_count: usize,
    out_count: usize,
    buffer_size: usize,
    sample_rate: AtomicU32,
    reset_requested: Arc<AtomicBool>,
    mic_scratch: Vec<f32>,
    out_scratch: Vec<f32>,
    callback: AsioProcessFn,
}

static ACTIVE_CTX: AtomicPtr<RtContext> = AtomicPtr::new(ptr::null_mut());

#[inline]
unsafe fn read_sample(buf: *const c_void, idx: usize, stype: i32) -> f32 {
    if buf.is_null() {
        return 0.0;
    }
    match stype {
        ASIOST_INT32_LSB => {
            let v = *(buf as *const i32).add(idx);
            (v as f32) * (1.0 / 2147483648.0)
        }
        ASIOST_INT32_LSB24 => {
            let v = *(buf as *const i32).add(idx);
            ((v << 8) as f32) * (1.0 / 2147483648.0)
        }
        ASIOST_INT32_LSB20 => {
            let v = *(buf as *const i32).add(idx);
            ((v << 12) as f32) * (1.0 / 2147483648.0)
        }
        ASIOST_INT32_LSB18 => {
            let v = *(buf as *const i32).add(idx);
            ((v << 14) as f32) * (1.0 / 2147483648.0)
        }
        ASIOST_INT32_LSB16 => {
            let v = *(buf as *const i32).add(idx);
            ((v << 16) as f32) * (1.0 / 2147483648.0)
        }
        ASIOST_INT16_LSB => {
            let v = *(buf as *const i16).add(idx);
            (v as f32) * (1.0 / 32768.0)
        }
        ASIOST_INT24_LSB => {
            let p = (buf as *const u8).add(idx * 3);
            let b0 = *p as i32;
            let b1 = *p.add(1) as i32;
            let b2 = *p.add(2) as i8 as i32;
            let v = b0 | (b1 << 8) | (b2 << 16);
            (v as f32) * (1.0 / 8388608.0)
        }
        ASIOST_FLOAT32_LSB => *(buf as *const f32).add(idx),
        ASIOST_FLOAT64_LSB => *(buf as *const f64).add(idx) as f32,
        _ => 0.0,
    }
}

#[inline]
unsafe fn write_sample(buf: *mut c_void, idx: usize, stype: i32, val: f32) {
    if buf.is_null() {
        return;
    }
    let s = val.clamp(-1.0, 1.0);
    match stype {
        ASIOST_INT32_LSB => {
            let v = (s as f64 * 2147483647.0) as i32;
            *(buf as *mut i32).add(idx) = v;
        }
        ASIOST_INT32_LSB24 => {
            let v = (s as f64 * 8388607.0) as i32;
            *(buf as *mut i32).add(idx) = v;
        }
        ASIOST_INT32_LSB16 => {
            let v = (s * 32767.0) as i32;
            *(buf as *mut i32).add(idx) = v;
        }
        ASIOST_INT16_LSB => {
            let v = (s * 32767.0) as i16;
            *(buf as *mut i16).add(idx) = v;
        }
        ASIOST_INT24_LSB => {
            let v = (s as f64 * 8388607.0) as i32;
            let p = (buf as *mut u8).add(idx * 3);
            *p = (v & 0xff) as u8;
            *p.add(1) = ((v >> 8) & 0xff) as u8;
            *p.add(2) = ((v >> 16) & 0xff) as u8;
        }
        ASIOST_FLOAT32_LSB => {
            *(buf as *mut f32).add(idx) = s;
        }
        ASIOST_FLOAT64_LSB => {
            *(buf as *mut f64).add(idx) = s as f64;
        }
        _ => {}
    }
}

unsafe extern "C" fn cb_buffer_switch(double_buf_idx: i32, _direct_process: i32) {
    let ptr = ACTIVE_CTX.load(Ordering::Acquire);
    if ptr.is_null() {
        return;
    }
    let ctx = &mut *ptr;
    let bi = if double_buf_idx != 0 { 1 } else { 0 };
    let frames = ctx.buffer_size;

    // 1. Read ASIO input(s) into interleaved stereo mic_scratch
    if ctx.in_count >= 2 {
        let bl = ctx.buf_infos[0].buffers[bi];
        let br = ctx.buf_infos[1].buffers[bi];
        let tl = ctx.in_types[0];
        let tr = ctx.in_types[1];
        for i in 0..frames {
            ctx.mic_scratch[i * 2] = read_sample(bl, i, tl);
            ctx.mic_scratch[i * 2 + 1] = read_sample(br, i, tr);
        }
    } else if ctx.in_count == 1 {
        let bl = ctx.buf_infos[0].buffers[bi];
        let tl = ctx.in_types[0];
        for i in 0..frames {
            let s = read_sample(bl, i, tl);
            ctx.mic_scratch[i * 2] = s;
            ctx.mic_scratch[i * 2 + 1] = s;
        }
    } else {
        ctx.mic_scratch.fill(0.0);
    }

    ctx.out_scratch.fill(0.0);
    let sr = ctx.sample_rate.load(Ordering::Relaxed);
    (ctx.callback)(&ctx.mic_scratch, &mut ctx.out_scratch, frames, sr);

    // 2. Write out_scratch to ASIO output buffers
    if ctx.out_count >= 2 {
        let ol = ctx.buf_infos[ctx.in_count].buffers[bi];
        let or = ctx.buf_infos[ctx.in_count + 1].buffers[bi];
        let tl = ctx.out_types[0];
        let tr = ctx.out_types[1];
        for i in 0..frames {
            write_sample(ol, i, tl, ctx.out_scratch[i * 2]);
            write_sample(or, i, tr, ctx.out_scratch[i * 2 + 1]);
        }
    } else if ctx.out_count == 1 {
        let ol = ctx.buf_infos[ctx.in_count].buffers[bi];
        let tl = ctx.out_types[0];
        for i in 0..frames {
            let m = 0.5 * (ctx.out_scratch[i * 2] + ctx.out_scratch[i * 2 + 1]);
            write_sample(ol, i, tl, m);
        }
    }

    if ctx.use_output_ready && !ctx.drv.is_null() {
        let _ = ((*(*ctx.drv).vtbl).output_ready)(ctx.drv as *mut c_void);
    }
}

unsafe extern "C" fn cb_sample_rate_changed(srate: f64) {
    let ptr = ACTIVE_CTX.load(Ordering::Acquire);
    if !ptr.is_null() && srate >= 8000.0 {
        (*ptr).sample_rate.store(srate.round() as u32, Ordering::Relaxed);
    }
}

unsafe extern "C" fn cb_asio_message(
    selector: i32,
    value: i32,
    _message: *mut c_void,
    _opt: *mut f64,
) -> i32 {
    match selector {
        1 => {
            // kAsioSelectorSupported
            match value {
                2 | 3 | 4 | 5 | 6 => 1,
                _ => 0,
            }
        }
        2 => 2, // kAsioEngineVersion
        3 | 4 | 5 => {
            // Reset / BufferSizeChange / Resync
            let ptr = ACTIVE_CTX.load(Ordering::Acquire);
            if !ptr.is_null() {
                (*ptr).reset_requested.store(true, Ordering::SeqCst);
            }
            1
        }
        6 => 1, // kAsioLatenciesChanged
        _ => 0,
    }
}

unsafe extern "C" fn cb_buffer_switch_time_info(
    params: *mut c_void,
    double_buf_idx: i32,
    direct_process: i32,
) -> *mut c_void {
    cb_buffer_switch(double_buf_idx, direct_process);
    params
}

static ASIO_CALLBACKS: AsioCallbacks = AsioCallbacks {
    buffer_switch: cb_buffer_switch,
    sample_rate_did_change: cb_sample_rate_changed,
    asio_message: cb_asio_message,
    buffer_switch_time_info: cb_buffer_switch_time_info,
};

fn read_reg_string(hkey: HKEY, name: &str) -> Option<String> {
    let wide_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut rtype = REG_SZ;
    let mut size: u32 = 0;
    unsafe {
        if RegQueryValueExW(
            hkey,
            PCWSTR(wide_name.as_ptr()),
            None,
            Some(&mut rtype),
            None,
            Some(&mut size),
        )
        .is_err()
            || size < 2
        {
            return None;
        }
        let mut buf = vec![0u16; (size as usize / 2) + 1];
        if RegQueryValueExW(
            hkey,
            PCWSTR(wide_name.as_ptr()),
            None,
            Some(&mut rtype),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        )
        .is_err()
        {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

/// Enumerate all installed 64-bit ASIO drivers from `HKLM\SOFTWARE\ASIO`.
pub fn list_asio_drivers() -> Vec<AsioDriverEntry> {
    let mut out = Vec::new();
    let root_path: Vec<u16> = "SOFTWARE\\ASIO"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(root_path.as_ptr()),
            0,
            KEY_READ,
            &mut root,
        )
        .is_err()
        {
            return out;
        }

        let mut idx = 0u32;
        loop {
            let mut name_buf = [0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let res = RegEnumKeyExW(
                root,
                idx,
                windows::core::PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                windows::core::PWSTR::null(),
                None,
                None,
            );
            if res.is_err() {
                break;
            }
            idx += 1;
            let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let sub_wide: Vec<u16> = sub_name.encode_utf16().chain(std::iter::once(0)).collect();
            let mut sub_key = HKEY::default();
            if RegOpenKeyExW(root, PCWSTR(sub_wide.as_ptr()), 0, KEY_READ, &mut sub_key).is_ok() {
                if let Some(clsid) = read_reg_string(sub_key, "CLSID") {
                    let desc = read_reg_string(sub_key, "Description").unwrap_or_else(|| sub_name.clone());
                    out.push(AsioDriverEntry { name: desc, clsid });
                }
                let _ = RegCloseKey(sub_key);
            }
        }
        let _ = RegCloseKey(root);
    }
    out
}

enum AsioCmd {
    OpenControlPanel,
    Stop,
}

pub struct AsioSession {
    tx: Sender<AsioCmd>,
    handle: Option<thread::JoinHandle<()>>,
    pub status: Arc<std::sync::Mutex<AsioStatus>>,
}

impl AsioSession {
    pub fn start(
        driver_entry: AsioDriverEntry,
        cfg: AsioConfig,
        hwnd_raw: isize,
        callback: AsioProcessFn,
    ) -> Self {
        let (tx, rx): (Sender<AsioCmd>, Receiver<AsioCmd>) = mpsc::channel();
        let status = Arc::new(std::sync::Mutex::new(AsioStatus {
            driver: driver_entry.name.clone(),
            ..Default::default()
        }));
        let st_clone = Arc::clone(&status);

        let handle = thread::Builder::new()
            .name("sona-asio".into())
            .spawn(move || {
                run_asio_thread(driver_entry, cfg, hwnd_raw, callback, rx, st_clone);
            })
            .ok();

        Self { tx, handle, status }
    }

    pub fn open_control_panel(&self) {
        let _ = self.tx.send(AsioCmd::OpenControlPanel);
    }

    pub fn stop(mut self) {
        let _ = self.tx.send(AsioCmd::Stop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for AsioSession {
    fn drop(&mut self) {
        let _ = self.tx.send(AsioCmd::Stop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn c_name_to_string(buf: &[c_char; 32]) -> String {
    let bytes: Vec<u8> = buf
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).trim().to_string()
}

fn run_asio_thread(
    driver_entry: AsioDriverEntry,
    cfg: AsioConfig,
    hwnd_raw: isize,
    mut callback: AsioProcessFn,
    rx: Receiver<AsioCmd>,
    status_arc: Arc<std::sync::Mutex<AsioStatus>>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let set_err = |msg: String| {
        if let Ok(mut s) = status_arc.lock() {
            s.running = false;
            s.error = Some(msg);
        }
    };

    let clsid_wide: Vec<u16> = driver_entry
        .clsid
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let clsid = match unsafe { CLSIDFromString(PCWSTR(clsid_wide.as_ptr())) } {
        Ok(g) => g,
        Err(e) => {
            set_err(format!("ASIO CLSID error: {}", e));
            unsafe { CoUninitialize() };
            return;
        }
    };

    // Steinberg ASIO COM convention: pass CLSID as both rclsid and riid!
    #[link(name = "ole32")]
    extern "system" {
        fn CoCreateInstance(
            rclsid: *const GUID,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const GUID,
            ppv: *mut *mut c_void,
        ) -> HRESULT;
    }

    let mut raw_ptr: *mut c_void = ptr::null_mut();
    let hr = unsafe {
        CoCreateInstance(
            &clsid,
            ptr::null_mut(),
            CLSCTX_INPROC_SERVER.0,
            &clsid,
            &mut raw_ptr,
        )
    };
    let drv: *mut IAsio = if hr.is_ok() && !raw_ptr.is_null() {
        raw_ptr as *mut IAsio
    } else {
        set_err(format!("Не удалось загрузить ASIO драйвер: {:?}", hr));
        unsafe { CoUninitialize() };
        return;
    };

    // Init driver
    let sys_hwnd = HWND(hwnd_raw as *mut c_void).0;
    let init_ok = unsafe { ((*(*drv).vtbl).init)(drv as *mut c_void, sys_hwnd) };
    if init_ok == 0 {
        let mut err_buf = [0 as c_char; 128];
        unsafe { ((*(*drv).vtbl).get_error_message)(drv as *mut c_void, err_buf.as_mut_ptr()) };
        let err_str = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
            .to_string_lossy()
            .to_string();
        set_err(format!(
            "ASIO init не удался: {}",
            if err_str.is_empty() {
                "Устройство занято или отключено".into()
            } else {
                err_str
            }
        ));
        unsafe {
            ((*(*drv).vtbl).release)(drv as *mut c_void);
            CoUninitialize();
        }
        return;
    }

    let reset_requested = Arc::new(AtomicBool::new(false));

    // Outer loop allows seamless restart when user changes ASIO buffer size in Control Panel!
    'restart: loop {
        reset_requested.store(false, Ordering::SeqCst);

        let mut num_in = 0i32;
        let mut num_out = 0i32;
        let err = unsafe { ((*(*drv).vtbl).get_channels)(drv as *mut c_void, &mut num_in, &mut num_out) };
        if err != ASE_OK {
            set_err(format!("ASIO getChannels error: {}", err));
            break;
        }

        let mut in_names = Vec::new();
        let mut in_types_all = Vec::new();
        for ch in 0..num_in {
            let mut info = AsioChannelInfo {
                channel: ch,
                is_input: 1,
                ..Default::default()
            };
            unsafe { ((*(*drv).vtbl).get_channel_info)(drv as *mut c_void, &mut info) };
            in_names.push(c_name_to_string(&info.name));
            in_types_all.push(info.sample_type);
        }

        let mut out_names = Vec::new();
        let mut out_types_all = Vec::new();
        for ch in 0..num_out {
            let mut info = AsioChannelInfo {
                channel: ch,
                is_input: 0,
                ..Default::default()
            };
            unsafe { ((*(*drv).vtbl).get_channel_info)(drv as *mut c_void, &mut info) };
            out_names.push(c_name_to_string(&info.name));
            out_types_all.push(info.sample_type);
        }

        let mut min_sz = 0i32;
        let mut max_sz = 0i32;
        let mut pref_sz = 0i32;
        let mut gran = 0i32;
        let err = unsafe {
            ((*(*drv).vtbl).get_buffer_size)(
                drv as *mut c_void,
                &mut min_sz,
                &mut max_sz,
                &mut pref_sz,
                &mut gran,
            )
        };
        if err != ASE_OK || pref_sz <= 0 {
            set_err(format!("ASIO getBufferSize error: {}", err));
            break;
        }
        let buf_size = pref_sz as usize;

        let mut srate = 48000.0f64;
        let _ = unsafe { ((*(*drv).vtbl).get_sample_rate)(drv as *mut c_void, &mut srate) };
        if srate < 8000.0 {
            let _ = unsafe { ((*(*drv).vtbl).set_sample_rate)(drv as *mut c_void, 48000.0) };
            srate = 48000.0;
        }

        let mut buf_infos = Vec::new();
        let mut chosen_in_types = Vec::new();
        let mut chosen_out_types = Vec::new();

        if num_in > 0 {
            let l_idx = cfg.in_left.clamp(0, num_in - 1);
            buf_infos.push(AsioBufferInfo {
                is_input: 1,
                channel_num: l_idx,
                buffers: [ptr::null_mut(); 2],
            });
            chosen_in_types.push(in_types_all[l_idx as usize]);

            if cfg.in_right >= 0 && cfg.in_right < num_in && cfg.in_right != l_idx {
                buf_infos.push(AsioBufferInfo {
                    is_input: 1,
                    channel_num: cfg.in_right,
                    buffers: [ptr::null_mut(); 2],
                });
                chosen_in_types.push(in_types_all[cfg.in_right as usize]);
            }
        }

        if cfg.use_output && num_out > 0 {
            let ol = cfg.out_left.clamp(0, num_out - 1);
            buf_infos.push(AsioBufferInfo {
                is_input: 0,
                channel_num: ol,
                buffers: [ptr::null_mut(); 2],
            });
            chosen_out_types.push(out_types_all[ol as usize]);

            if num_out > 1 {
                let or = cfg.out_right.clamp(0, num_out - 1);
                if or != ol {
                    buf_infos.push(AsioBufferInfo {
                        is_input: 0,
                        channel_num: or,
                        buffers: [ptr::null_mut(); 2],
                    });
                    chosen_out_types.push(out_types_all[or as usize]);
                }
            }
        }

        if buf_infos.is_empty() {
            set_err("У ASIO драйвера нет активных каналов".into());
            break;
        }

        let create_err = unsafe {
            ((*(*drv).vtbl).create_buffers)(
                drv as *mut c_void,
                buf_infos.as_mut_ptr(),
                buf_infos.len() as i32,
                buf_size as i32,
                &ASIO_CALLBACKS,
            )
        };
        if create_err != ASE_OK {
            set_err(format!("ASIO createBuffers error: {}", create_err));
            break;
        }

        let mut in_lat = 0i32;
        let mut out_lat = 0i32;
        let _ = unsafe { ((*(*drv).vtbl).get_latencies)(drv as *mut c_void, &mut in_lat, &mut out_lat) };
        let use_output_ready = unsafe { ((*(*drv).vtbl).output_ready)(drv as *mut c_void) } == ASE_OK;

        let rt_box = Box::new(RtContext {
            drv,
            use_output_ready,
            buf_infos,
            in_count: chosen_in_types.len(),
            out_count: chosen_out_types.len(),
            in_types: chosen_in_types,
            out_types: chosen_out_types,
            buffer_size: buf_size,
            sample_rate: AtomicU32::new(srate.round() as u32),
            reset_requested: Arc::clone(&reset_requested),
            mic_scratch: vec![0.0f32; buf_size * 2],
            out_scratch: vec![0.0f32; buf_size * 2],
            callback,
        });
        let rt_ptr = Box::into_raw(rt_box);
        ACTIVE_CTX.store(rt_ptr, Ordering::Release);

        let start_err = unsafe { ((*(*drv).vtbl).start)(drv as *mut c_void) };
        if start_err != ASE_OK && start_err != ASE_SUCCESS {
            ACTIVE_CTX.store(ptr::null_mut(), Ordering::SeqCst);
            let _recovered = unsafe { Box::from_raw(rt_ptr) };
            unsafe { ((*(*drv).vtbl).dispose_buffers)(drv as *mut c_void) };
            set_err(format!("ASIO start error: {}", start_err));
            break;
        }

        let rt_ms = if srate > 0.0 {
            ((in_lat + out_lat).max(buf_size as i32) as f32) * 1000.0 / (srate as f32)
        } else {
            0.0
        };

        if let Ok(mut s) = status_arc.lock() {
            s.running = true;
            s.driver = driver_entry.name.clone();
            s.sample_rate = srate.round() as u32;
            s.buffer_size = buf_size;
            s.input_latency_samples = in_lat;
            s.output_latency_samples = out_lat;
            s.roundtrip_ms = (rt_ms * 10.0).round() / 10.0;
            s.input_channels = in_names;
            s.output_channels = out_names;
            s.error = None;
        }

        let should_restart;
        'pump: loop {
            // Pump Windows STA messages (required for ASIO Control Panel & driver events)
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    AsioCmd::OpenControlPanel => unsafe {
                        let _ = ((*(*drv).vtbl).control_panel)(drv as *mut c_void);
                    },
                    AsioCmd::Stop => {
                        should_restart = false;
                        break 'pump;
                    }
                }
            }

            if reset_requested.load(Ordering::SeqCst) {
                should_restart = true;
                break 'pump;
            }

            thread::sleep(Duration::from_millis(12));
        }

        // Stop & dispose cleanly
        unsafe {
            let _ = ((*(*drv).vtbl).stop)(drv as *mut c_void);
        }
        ACTIVE_CTX.store(ptr::null_mut(), Ordering::SeqCst);
        thread::sleep(Duration::from_millis(20));
        let recovered = unsafe { Box::from_raw(rt_ptr) };
        callback = recovered.callback;
        unsafe {
            let _ = ((*(*drv).vtbl).dispose_buffers)(drv as *mut c_void);
        }

        if !should_restart {
            break 'restart;
        }
        thread::sleep(Duration::from_millis(150));
    }

    if let Ok(mut s) = status_arc.lock() {
        s.running = false;
    }

    unsafe {
        let _ = ((*(*drv).vtbl).release)(drv as *mut c_void);
        CoUninitialize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    #[ignore]
    fn live_audient_asio_session_smoke() {
        let drivers = list_asio_drivers();
        assert!(!drivers.is_empty(), "No ASIO drivers found");
        let entry = drivers[0].clone();
        let cfg = AsioConfig {
            driver: entry.name.clone(),
            in_left: 0,
            in_right: -1,
            out_left: 0,
            out_right: 1,
            use_output: true,
        };
        let callbacks = Arc::new(AtomicUsize::new(0));
        let cb_cnt = Arc::clone(&callbacks);
        let session = AsioSession::start(
            entry,
            cfg,
            0,
            Box::new(move |_mic, out, _frames, _sr| {
                out.fill(0.0);
                cb_cnt.fetch_add(1, Ordering::Relaxed);
            }),
        );
        thread::sleep(Duration::from_millis(400));
        let st = session.status.lock().unwrap().clone();
        let count = callbacks.load(Ordering::Relaxed);
        println!("ASIO live status: {:?}, callbacks_in_400ms={}", st, count);
        session.stop();
        assert!(st.error.is_none(), "ASIO error: {:?}", st.error);
        assert!(st.running, "ASIO was not running");
        assert!(count > 0, "Expected ASIO bufferSwitch callbacks to fire");
    }
}
