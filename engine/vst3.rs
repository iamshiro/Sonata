use serde::{Deserialize, Serialize};
#[path = "vst_meter.rs"]
mod meter;
#[path = "vst_messages.rs"]
mod messages;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::cell::Cell;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{FreeLibrary, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};

use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetWindowLongPtrW, LoadCursorW, PeekMessageW, RegisterClassW, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TranslateMessage, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT,
    GWLP_USERDATA, IDC_ARROW, MSG, PM_REMOVE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_SHOW,
    WINDOW_EX_STYLE, WM_CLOSE, WM_NCCREATE, WM_SIZE, WNDCLASSW, WS_CAPTION, WS_MINIMIZEBOX,
    WS_OVERLAPPED, WS_SYSMENU, WS_THICKFRAME, WS_CHILD, WS_VISIBLE, WS_CLIPCHILDREN,
    MoveWindow, SetTimer, GetClientRect, WM_TIMER, WM_PAINT,
};

// ============================================================================
// Steinberg VST3 COM ABI Definitions (Windows x64 COM_COMPATIBLE = 1)
// ============================================================================

type TResult = i32;
const K_RESULT_OK: TResult = 0;
const K_RESULT_TRUE: TResult = 0;
const K_NO_INTERFACE: TResult = -2147467262; // E_NOINTERFACE (0x80004002)
const K_NOT_IMPLEMENTED: TResult = -2147467263; // E_NOTIMPL

type Tuid = [u8; 16];

const fn vst3_iid(l1: u32, l2: u32, l3: u32, l4: u32) -> Tuid {
    [
        (l1 & 0xFF) as u8,
        ((l1 >> 8) & 0xFF) as u8,
        ((l1 >> 16) & 0xFF) as u8,
        ((l1 >> 24) & 0xFF) as u8,
        ((l2 >> 16) & 0xFF) as u8,
        ((l2 >> 24) & 0xFF) as u8,
        (l2 & 0xFF) as u8,
        ((l2 >> 8) & 0xFF) as u8,
        ((l3 >> 24) & 0xFF) as u8,
        ((l3 >> 16) & 0xFF) as u8,
        ((l3 >> 8) & 0xFF) as u8,
        (l3 & 0xFF) as u8,
        ((l4 >> 24) & 0xFF) as u8,
        ((l4 >> 16) & 0xFF) as u8,
        ((l4 >> 8) & 0xFF) as u8,
        (l4 & 0xFF) as u8,
    ]
}

const IID_FUNKNOWN: Tuid = vst3_iid(0x00000000, 0x00000000, 0xC0000000, 0x00000046);
const IID_IPLUGIN_FACTORY2: Tuid = vst3_iid(0x0007B650, 0xF24B4C0B, 0xA464EDB9, 0xF00B2ABB);
const IID_IHOST_APPLICATION: Tuid = vst3_iid(0x58E595CC, 0xDB2D4969, 0x8B6AAF8C, 0x36A664E5);
const IID_ICOMPONENT: Tuid = vst3_iid(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
const IID_IAUDIO_PROCESSOR: Tuid = vst3_iid(0x42043F99, 0xB7DA453C, 0xA569E79D, 0x9AAEC33D);
const IID_IEDIT_CONTROLLER: Tuid = vst3_iid(0xDCD7BBE3, 0x7742448D, 0xA874AACC, 0x979C759E);
const IID_ICOMPONENT_HANDLER: Tuid = vst3_iid(0x93A0BEA3, 0x0BD045DB, 0x8E890B0C, 0xC1E46AC6);
#[allow(dead_code)]
const IID_IPLUG_VIEW: Tuid = vst3_iid(0x5BC32507, 0xD06049EA, 0xA6151B52, 0x2B755B29);
const IID_IPLUG_FRAME: Tuid = vst3_iid(0x367FAF01, 0xAFA94693, 0x8D4DA2A0, 0xED0882A3);
const IID_IBSTREAM: Tuid = vst3_iid(0xC3BF6EA2, 0x30994EF5, 0x9B6BF990, 0x1EE33E9B);
const IID_IPARAMETER_CHANGES: Tuid = vst3_iid(0xA4779663, 0x0BB64A56, 0xB44384A8, 0x466FEB9D);
const IID_IPARAM_VALUE_QUEUE: Tuid = vst3_iid(0x01263A18, 0xED074F6F, 0x98C9D356, 0x4686F9BA);
const IID_ICONNECTION_POINT: Tuid = vst3_iid(0x70A4156F, 0x6E6E4026, 0x989148BF, 0xAA60D8D1);

const SPEAKER_STEREO: u64 = 0x3; // kSpeakerL | kSpeakerR

#[repr(C)]
struct FUnknownVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const Tuid, *mut *mut c_void) -> TResult,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct PFactoryInfo {
    vendor: [c_char; 64],
    url: [c_char; 256],
    email: [c_char; 128],
    flags: i32,
}

#[repr(C)]
struct PClassInfo {
    cid: Tuid,
    cardinality: i32,
    category: [c_char; 32],
    name: [c_char; 64],
}

#[repr(C)]
struct PClassInfo2 {
    cid: Tuid,
    cardinality: i32,
    category: [c_char; 32],
    name: [c_char; 64],
    class_flags: u32,
    sub_categories: [c_char; 128],
    vendor: [c_char; 64],
    version: [c_char; 64],
    sdk_version: [c_char; 64],
}

#[repr(C)]
struct IPluginFactoryVtbl {
    base: FUnknownVtbl,
    get_factory_info: unsafe extern "system" fn(*mut c_void, *mut PFactoryInfo) -> TResult,
    count_classes: unsafe extern "system" fn(*mut c_void) -> i32,
    get_class_info: unsafe extern "system" fn(*mut c_void, i32, *mut PClassInfo) -> TResult,
    create_instance:
        unsafe extern "system" fn(*mut c_void, *const Tuid, *const Tuid, *mut *mut c_void) -> TResult,
}

#[repr(C)]
struct IPluginFactory2Vtbl {
    base: IPluginFactoryVtbl,
    get_class_info2: unsafe extern "system" fn(*mut c_void, i32, *mut PClassInfo2) -> TResult,
}

#[repr(C)]
struct IComponentVtbl {
    base: FUnknownVtbl,
    initialize: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    terminate: unsafe extern "system" fn(*mut c_void) -> TResult,
    get_controller_class_id: unsafe extern "system" fn(*mut c_void, *mut Tuid) -> TResult,
    set_io_mode: unsafe extern "system" fn(*mut c_void, i32) -> TResult,
    get_bus_count: unsafe extern "system" fn(*mut c_void, i32, i32) -> i32,
    get_bus_info: unsafe extern "system" fn(*mut c_void, i32, i32, i32, *mut c_void) -> TResult,
    get_routing_info: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> TResult,
    activate_bus: unsafe extern "system" fn(*mut c_void, i32, i32, i32, u8) -> TResult,
    set_active: unsafe extern "system" fn(*mut c_void, u8) -> TResult,
    set_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    get_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
}

#[repr(C)]
struct ProcessSetup {
    process_mode: i32,        // 0 = kRealtime
    symbolic_sample_size: i32, // 0 = kSample32
    max_samples_per_block: i32,
    sample_rate: f64,
}

#[repr(C)]
struct AudioBusBuffers {
    num_channels: i32,
    silence_flags: u64,
    channel_buffers_32: *mut *mut f32,
}

#[repr(C)]
struct ProcessData {
    process_mode: i32,
    symbolic_sample_size: i32,
    num_samples: i32,
    num_inputs: i32,
    num_outputs: i32,
    inputs: *mut AudioBusBuffers,
    outputs: *mut AudioBusBuffers,
    input_parameter_changes: *mut c_void,
    output_parameter_changes: *mut c_void,
    input_events: *mut c_void,
    output_events: *mut c_void,
    process_context: *mut c_void,
}

#[repr(C)]
struct IAudioProcessorVtbl {
    base: FUnknownVtbl,
    set_bus_arrangements:
        unsafe extern "system" fn(*mut c_void, *mut u64, i32, *mut u64, i32) -> TResult,
    get_bus_arrangement: unsafe extern "system" fn(*mut c_void, i32, i32, *mut u64) -> TResult,
    can_process_sample_size: unsafe extern "system" fn(*mut c_void, i32) -> TResult,
    get_latency_samples: unsafe extern "system" fn(*mut c_void) -> u32,
    setup_processing: unsafe extern "system" fn(*mut c_void, *mut ProcessSetup) -> TResult,
    set_processing: unsafe extern "system" fn(*mut c_void, u8) -> TResult,
    process: unsafe extern "system" fn(*mut c_void, *mut ProcessData) -> TResult,
    get_tail_samples: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct IEditControllerVtbl {
    base: FUnknownVtbl,
    initialize: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    terminate: unsafe extern "system" fn(*mut c_void) -> TResult,
    set_component_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    set_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    get_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    get_parameter_count: unsafe extern "system" fn(*mut c_void) -> i32,
    get_parameter_info: unsafe extern "system" fn(*mut c_void, i32, *mut c_void) -> TResult,
    get_param_string_by_value:
        unsafe extern "system" fn(*mut c_void, u32, f64, *mut u16) -> TResult,
    get_param_value_by_string:
        unsafe extern "system" fn(*mut c_void, u32, *const u16, *mut f64) -> TResult,
    normalized_param_to_plain: unsafe extern "system" fn(*mut c_void, u32, f64) -> f64,
    plain_param_to_normalized: unsafe extern "system" fn(*mut c_void, u32, f64) -> f64,
    get_param_normalized: unsafe extern "system" fn(*mut c_void, u32) -> f64,
    set_param_normalized: unsafe extern "system" fn(*mut c_void, u32, f64) -> TResult,
    set_component_handler: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    create_view: unsafe extern "system" fn(*mut c_void, *const c_char) -> *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct ViewRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct IPlugViewVtbl {
    base: FUnknownVtbl,
    is_platform_type_supported: unsafe extern "system" fn(*mut c_void, *const c_char) -> TResult,
    attached: unsafe extern "system" fn(*mut c_void, *mut c_void, *const c_char) -> TResult,
    removed: unsafe extern "system" fn(*mut c_void) -> TResult,
    on_wheel: unsafe extern "system" fn(*mut c_void, f32) -> TResult,
    on_key_down: unsafe extern "system" fn(*mut c_void, u16, i16, i16) -> TResult,
    on_key_up: unsafe extern "system" fn(*mut c_void, u16, i16, i16) -> TResult,
    get_size: unsafe extern "system" fn(*mut c_void, *mut ViewRect) -> TResult,
    on_size: unsafe extern "system" fn(*mut c_void, *mut ViewRect) -> TResult,
    on_focus: unsafe extern "system" fn(*mut c_void, u8) -> TResult,
    set_frame: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    can_resize: unsafe extern "system" fn(*mut c_void) -> TResult,
    check_size_constraint: unsafe extern "system" fn(*mut c_void, *mut ViewRect) -> TResult,
}

#[repr(C)]
struct IConnectionPointVtbl {
    base: FUnknownVtbl,
    connect: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    disconnect: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    notify: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
}

// ============================================================================
// Host-Side COM Objects: IHostApplication, IBStream, IComponentHandler,
// IParameterChanges, IParamValueQueue, IPlugFrame
// ============================================================================

#[repr(C)]
struct HostAppVtbl {
    base: FUnknownVtbl,
    get_name: unsafe extern "system" fn(*mut c_void, *mut u16) -> TResult,
    create_instance:
        unsafe extern "system" fn(*mut c_void, *const Tuid, *const Tuid, *mut *mut c_void) -> TResult,
}

#[repr(C)]
struct HostApp {
    vtbl: *const HostAppVtbl,
    refs: AtomicU32,
}

unsafe extern "system" fn host_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    if iid.is_null() || obj.is_null() {
        return K_NO_INTERFACE;
    }
    let id = *iid;
    if id == IID_FUNKNOWN || id == IID_IHOST_APPLICATION {
        (*(this as *mut HostApp)).refs.fetch_add(1, Ordering::Relaxed);
        *obj = this;
        K_RESULT_OK
    } else {
        *obj = ptr::null_mut();
        K_NO_INTERFACE
    }
}
unsafe extern "system" fn host_add_ref(this: *mut c_void) -> u32 {
    (*(this as *mut HostApp)).refs.fetch_add(1, Ordering::Relaxed) + 1
}
unsafe extern "system" fn host_release(this: *mut c_void) -> u32 {
    let prev = (*(this as *mut HostApp)).refs.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        drop(Box::from_raw(this as *mut HostApp));
    }
    prev - 1
}
unsafe extern "system" fn host_get_name(_this: *mut c_void, name: *mut u16) -> TResult {
    if !name.is_null() {
        let s = "Sona\0".encode_utf16();
        for (i, ch) in s.enumerate() {
            *name.add(i) = ch;
        }
    }
    K_RESULT_OK
}
unsafe extern "system" fn host_create_instance(
    _this: *mut c_void,
    cid: *const Tuid,
    iid: *const Tuid,
    obj: *mut *mut c_void,
) -> TResult {
    messages::create(cid, iid, obj)
}

static HOST_APP_VTBL: HostAppVtbl = HostAppVtbl {
    base: FUnknownVtbl {
        query_interface: host_qi,
        add_ref: host_add_ref,
        release: host_release,
    },
    get_name: host_get_name,
    create_instance: host_create_instance,
};

fn create_host_app() -> *mut c_void {
    Box::into_raw(Box::new(HostApp {
        vtbl: &HOST_APP_VTBL,
        refs: AtomicU32::new(1),
    })) as *mut c_void
}

// --- Memory IBStream for GetState / SetState ---

#[repr(C)]
struct IBStreamVtbl {
    base: FUnknownVtbl,
    read: unsafe extern "system" fn(*mut c_void, *mut c_void, i32, *mut i32) -> TResult,
    write: unsafe extern "system" fn(*mut c_void, *mut c_void, i32, *mut i32) -> TResult,
    seek: unsafe extern "system" fn(*mut c_void, i64, i32, *mut i64) -> TResult,
    tell: unsafe extern "system" fn(*mut c_void, *mut i64) -> TResult,
}

#[repr(C)]
struct MemStream {
    vtbl: *const IBStreamVtbl,
    refs: AtomicU32,
    data: Vec<u8>,
    pos: usize,
}

unsafe extern "system" fn ms_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    if !iid.is_null() && (*iid == IID_FUNKNOWN || *iid == IID_IBSTREAM) {
        (*(this as *mut MemStream)).refs.fetch_add(1, Ordering::Relaxed);
        *obj = this;
        K_RESULT_OK
    } else {
        *obj = ptr::null_mut();
        K_NO_INTERFACE
    }
}
unsafe extern "system" fn ms_add_ref(this: *mut c_void) -> u32 {
    (*(this as *mut MemStream)).refs.fetch_add(1, Ordering::Relaxed) + 1
}
unsafe extern "system" fn ms_release(this: *mut c_void) -> u32 {
    let prev = (*(this as *mut MemStream)).refs.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        drop(Box::from_raw(this as *mut MemStream));
    }
    prev - 1
}
unsafe extern "system" fn ms_read(
    this: *mut c_void,
    buf: *mut c_void,
    num_bytes: i32,
    num_read: *mut i32,
) -> TResult {
    let s = &mut *(this as *mut MemStream);
    let req = num_bytes.max(0) as usize;
    let avail = s.data.len().saturating_sub(s.pos);
    let n = req.min(avail);
    if n > 0 && !buf.is_null() {
        ptr::copy_nonoverlapping(s.data.as_ptr().add(s.pos), buf as *mut u8, n);
        s.pos += n;
    }
    if !num_read.is_null() {
        *num_read = n as i32;
    }
    K_RESULT_OK
}
unsafe extern "system" fn ms_write(
    this: *mut c_void,
    buf: *mut c_void,
    num_bytes: i32,
    num_written: *mut i32,
) -> TResult {
    let s = &mut *(this as *mut MemStream);
    let n = num_bytes.max(0) as usize;
    if n > 0 && !buf.is_null() {
        let slice = std::slice::from_raw_parts(buf as *const u8, n);
        let end = s.pos + n;
        if end > s.data.len() {
            s.data.resize(end, 0);
        }
        s.data[s.pos..end].copy_from_slice(slice);
        s.pos = end;
    }
    if !num_written.is_null() {
        *num_written = n as i32;
    }
    K_RESULT_OK
}
unsafe extern "system" fn ms_seek(
    this: *mut c_void,
    pos: i64,
    mode: i32,
    result: *mut i64,
) -> TResult {
    let s = &mut *(this as *mut MemStream);
    let next = match mode {
        0 => pos,                       // kIBSeekSet
        1 => s.pos as i64 + pos,        // kIBSeekCur
        2 => s.data.len() as i64 + pos, // kIBSeekEnd
        _ => s.pos as i64,
    };
    s.pos = next.clamp(0, s.data.len() as i64) as usize;
    if !result.is_null() {
        *result = s.pos as i64;
    }
    K_RESULT_OK
}
unsafe extern "system" fn ms_tell(this: *mut c_void, pos: *mut i64) -> TResult {
    let s = &*(this as *const MemStream);
    if !pos.is_null() {
        *pos = s.pos as i64;
    }
    K_RESULT_OK
}

static MEM_STREAM_VTBL: IBStreamVtbl = IBStreamVtbl {
    base: FUnknownVtbl {
        query_interface: ms_qi,
        add_ref: ms_add_ref,
        release: ms_release,
    },
    read: ms_read,
    write: ms_write,
    seek: ms_seek,
    tell: ms_tell,
};

// --- IComponentHandler + IParameterChanges + IParamValueQueue ---

#[repr(C)]
struct ComponentHandlerVtbl {
    base: FUnknownVtbl,
    begin_edit: unsafe extern "system" fn(*mut c_void, u32) -> TResult,
    perform_edit: unsafe extern "system" fn(*mut c_void, u32, f64) -> TResult,
    end_edit: unsafe extern "system" fn(*mut c_void, u32) -> TResult,
    restart_component: unsafe extern "system" fn(*mut c_void, i32) -> TResult,
}

#[repr(C)]
struct ComponentHandler {
    vtbl: *const ComponentHandlerVtbl,
    refs: AtomicU32,
    pending_params: Arc<Mutex<Vec<(u32, f64)>>>,
}

unsafe extern "system" fn ch_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    if !iid.is_null() && (*iid == IID_FUNKNOWN || *iid == IID_ICOMPONENT_HANDLER) {
        (*(this as *mut ComponentHandler)).refs.fetch_add(1, Ordering::Relaxed);
        *obj = this;
        K_RESULT_OK
    } else {
        *obj = ptr::null_mut();
        K_NO_INTERFACE
    }
}
unsafe extern "system" fn ch_add_ref(this: *mut c_void) -> u32 {
    (*(this as *mut ComponentHandler)).refs.fetch_add(1, Ordering::Relaxed) + 1
}
unsafe extern "system" fn ch_release(this: *mut c_void) -> u32 {
    let prev = (*(this as *mut ComponentHandler)).refs.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        drop(Box::from_raw(this as *mut ComponentHandler));
    }
    prev - 1
}
unsafe extern "system" fn ch_begin_edit(_this: *mut c_void, _id: u32) -> TResult {
    K_RESULT_OK
}
unsafe extern "system" fn ch_perform_edit(this: *mut c_void, id: u32, val: f64) -> TResult {
    let h = &*(this as *const ComponentHandler);
    if let Ok(mut q) = h.pending_params.lock() {
        q.push((id, val));
    }
    K_RESULT_OK
}
unsafe extern "system" fn ch_end_edit(_this: *mut c_void, _id: u32) -> TResult {
    K_RESULT_OK
}
unsafe extern "system" fn ch_restart(_this: *mut c_void, _flags: i32) -> TResult {
    K_RESULT_OK
}

static COMPONENT_HANDLER_VTBL: ComponentHandlerVtbl = ComponentHandlerVtbl {
    base: FUnknownVtbl {
        query_interface: ch_qi,
        add_ref: ch_add_ref,
        release: ch_release,
    },
    begin_edit: ch_begin_edit,
    perform_edit: ch_perform_edit,
    end_edit: ch_end_edit,
    restart_component: ch_restart,
};

#[repr(C)]
struct ParamValueQueueVtbl {
    base: FUnknownVtbl,
    get_parameter_id: unsafe extern "system" fn(*mut c_void) -> u32,
    get_point_count: unsafe extern "system" fn(*mut c_void) -> i32,
    get_point: unsafe extern "system" fn(*mut c_void, i32, *mut i32, *mut f64) -> TResult,
    add_point: unsafe extern "system" fn(*mut c_void, i32, f64, *mut i32) -> TResult,
}

#[repr(C)]
struct SingleParamQueue {
    vtbl: *const ParamValueQueueVtbl,
    param_id: u32,
    value: f64,
}

unsafe extern "system" fn pvq_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    if !iid.is_null() && (*iid == IID_FUNKNOWN || *iid == IID_IPARAM_VALUE_QUEUE) {
        *obj = this;
        K_RESULT_OK
    } else {
        *obj = ptr::null_mut();
        K_NO_INTERFACE
    }
}
unsafe extern "system" fn pvq_noop(_this: *mut c_void) -> u32 {
    1
}
unsafe extern "system" fn pvq_get_id(this: *mut c_void) -> u32 {
    (*(this as *const SingleParamQueue)).param_id
}
unsafe extern "system" fn pvq_get_count(_this: *mut c_void) -> i32 {
    1
}
unsafe extern "system" fn pvq_get_point(
    this: *mut c_void,
    index: i32,
    sample_offset: *mut i32,
    value: *mut f64,
) -> TResult {
    if index != 0 {
        return -1;
    }
    if !sample_offset.is_null() {
        *sample_offset = 0;
    }
    if !value.is_null() {
        *value = (*(this as *const SingleParamQueue)).value;
    }
    K_RESULT_OK
}
unsafe extern "system" fn pvq_add_point(
    _this: *mut c_void,
    _offset: i32,
    _val: f64,
    _index: *mut i32,
) -> TResult {
    K_NOT_IMPLEMENTED
}

static PARAM_VALUE_QUEUE_VTBL: ParamValueQueueVtbl = ParamValueQueueVtbl {
    base: FUnknownVtbl {
        query_interface: pvq_qi,
        add_ref: pvq_noop,
        release: pvq_noop,
    },
    get_parameter_id: pvq_get_id,
    get_point_count: pvq_get_count,
    get_point: pvq_get_point,
    add_point: pvq_add_point,
};

#[repr(C)]
struct ParamChangesVtbl {
    base: FUnknownVtbl,
    get_parameter_count: unsafe extern "system" fn(*mut c_void) -> i32,
    get_parameter_data: unsafe extern "system" fn(*mut c_void, i32) -> *mut c_void,
    add_parameter_data: unsafe extern "system" fn(*mut c_void, *const u32, *mut i32) -> *mut c_void,
}

#[repr(C)]
struct ParamChanges {
    vtbl: *const ParamChangesVtbl,
    queues: Vec<SingleParamQueue>,
}

unsafe extern "system" fn pc_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    if !iid.is_null() && (*iid == IID_FUNKNOWN || *iid == IID_IPARAMETER_CHANGES) {
        *obj = this;
        K_RESULT_OK
    } else {
        *obj = ptr::null_mut();
        K_NO_INTERFACE
    }
}
unsafe extern "system" fn pc_count(this: *mut c_void) -> i32 {
    (*(this as *const ParamChanges)).queues.len() as i32
}
unsafe extern "system" fn pc_get_data(this: *mut c_void, index: i32) -> *mut c_void {
    let pc = &mut *(this as *mut ParamChanges);
    if index >= 0 && (index as usize) < pc.queues.len() {
        &mut pc.queues[index as usize] as *mut SingleParamQueue as *mut c_void
    } else {
        ptr::null_mut()
    }
}
unsafe extern "system" fn pc_add_data(
    _this: *mut c_void,
    _id: *const u32,
    _idx: *mut i32,
) -> *mut c_void {
    ptr::null_mut()
}

static PARAM_CHANGES_VTBL: ParamChangesVtbl = ParamChangesVtbl {
    base: FUnknownVtbl {
        query_interface: pc_qi,
        add_ref: pvq_noop,
        release: pvq_noop,
    },
    get_parameter_count: pc_count,
    get_parameter_data: pc_get_data,
    add_parameter_data: pc_add_data,
};

// --- IPlugFrame for Native Editor Window Resizing ---

#[repr(C)]
struct PlugFrameVtbl {
    base: FUnknownVtbl,
    resize_view: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut ViewRect) -> TResult,
}

#[repr(C)]
struct PlugFrame {
    vtbl: *const PlugFrameVtbl,
    refs: AtomicU32,
    hwnd: HWND,
    style: u32,
    ex_style: u32,
}

unsafe extern "system" fn pf_qi(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    if !iid.is_null() && (*iid == IID_FUNKNOWN || *iid == IID_IPLUG_FRAME) {
        (*(this as *mut PlugFrame)).refs.fetch_add(1, Ordering::Relaxed);
        *obj = this;
        K_RESULT_OK
    } else {
        *obj = ptr::null_mut();
        K_NO_INTERFACE
    }
}
unsafe extern "system" fn pf_add_ref(this: *mut c_void) -> u32 {
    (*(this as *mut PlugFrame)).refs.fetch_add(1, Ordering::Relaxed) + 1
}
unsafe extern "system" fn pf_release(this: *mut c_void) -> u32 {
    let prev = (*(this as *mut PlugFrame)).refs.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        drop(Box::from_raw(this as *mut PlugFrame));
    }
    prev - 1
}
unsafe extern "system" fn pf_resize_view(
    this: *mut c_void,
    view: *mut c_void,
    new_size: *mut ViewRect,
) -> TResult {
    if new_size.is_null() {
        return K_RESULT_OK;
    }
    let f = &*(this as *const PlugFrame);
    let r = *new_size;
    let w = (r.right - r.left).max(200);
    let h = (r.bottom - r.top).max(120);
    let mut wr = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h + meter::HEIGHT,
    };
    let _ = AdjustWindowRectEx(
        &mut wr,
        windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(f.style),
        false,
        WINDOW_EX_STYLE(f.ex_style),
    );
    let _ = SetWindowPos(
        f.hwnd,
        HWND::default(),
        0,
        0,
        wr.right - wr.left,
        wr.bottom - wr.top,
        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
    );
    // SetWindowPos already sends WM_SIZE synchronously for attached views.
    let state = GetWindowLongPtrW(f.hwnd, GWLP_USERDATA) as *const EditorWindowState;
    if !view.is_null() && state.as_ref().is_some_and(|st| !st.attached.get()) {
        let vtbl = *(view as *const *const IPlugViewVtbl);
        let mut rect = ViewRect {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        let _ = ((*vtbl).on_size)(view, &mut rect);
    }
    K_RESULT_OK
}

static PLUG_FRAME_VTBL: PlugFrameVtbl = PlugFrameVtbl {
    base: FUnknownVtbl {
        query_interface: pf_qi,
        add_ref: pf_add_ref,
        release: pf_release,
    },
    resize_view: pf_resize_view,
};

// ============================================================================
// Public Catalog & Scanner
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Vst3PluginInfo {
    pub name: String,
    pub vendor: String,
    pub category: String,
    pub path: String,
    pub cid_hex: String,
}

fn cstr_buf(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).trim().to_string()
}

pub fn cid_to_hex(cid: &Tuid) -> String {
    cid.iter().map(|b| format!("{:02x}", b)).collect()
}

pub fn hex_to_cid(hex: &str) -> Option<Tuid> {
    if hex.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn resolve_vst3_binary(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    if path.is_dir() {
        let win_dir = path.join("Contents").join("x86_64-win");
        if win_dir.is_dir() {
            if let Ok(entries) = fs::read_dir(&win_dir) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.extension().and_then(|s| s.to_str()).map(|s| s.eq_ignore_ascii_case("vst3")).unwrap_or(false) && p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn collect_vst3_bundles(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension()
            .and_then(|s| s.to_str())
            .map(|s| s.eq_ignore_ascii_case("vst3"))
            .unwrap_or(false)
        {
            if let Some(bin) = resolve_vst3_binary(&p) {
                out.push(bin);
            }
        } else if p.is_dir() {
            collect_vst3_bundles(&p, out);
        }
    }
}

fn probe_vst3_file(bin_path: &Path) -> Vec<Vst3PluginInfo> {
    let mut found = Vec::new();
    let wide: Vec<u16> = bin_path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let Ok(hmod) = LoadLibraryW(PCWSTR(wide.as_ptr())) else {
            return found;
        };

        // Optional InitDll
        if let Some(init_fn) = GetProcAddress(hmod, windows::core::s!("InitDll")) {
            let f: extern "system" fn() -> bool = std::mem::transmute(init_fn);
            let _ = f();
        }

        if let Some(get_factory_fn) = GetProcAddress(hmod, windows::core::s!("GetPluginFactory")) {
            let get_factory: extern "system" fn() -> *mut c_void =
                std::mem::transmute(get_factory_fn);
            let factory = get_factory();
            if !factory.is_null() {
                let vtbl = *(factory as *const *const IPluginFactoryVtbl);
                let mut finfo = std::mem::zeroed::<PFactoryInfo>();
                let _ = ((*vtbl).get_factory_info)(factory, &mut finfo);
                let default_vendor = cstr_buf(&finfo.vendor);

                let mut factory2: *mut c_void = ptr::null_mut();
                let has_f2 = ((*vtbl).base.query_interface)(
                    factory,
                    &IID_IPLUGIN_FACTORY2,
                    &mut factory2,
                ) == K_RESULT_OK
                    && !factory2.is_null();

                let count = ((*vtbl).count_classes)(factory).clamp(0, 512);
                for idx in 0..count {
                    if has_f2 {
                        let v2 = *(factory2 as *const *const IPluginFactory2Vtbl);
                        let mut c2 = std::mem::zeroed::<PClassInfo2>();
                        if ((*v2).get_class_info2)(factory2, idx, &mut c2) == K_RESULT_OK {
                            let cat = cstr_buf(&c2.category);
                            let sub = cstr_buf(&c2.sub_categories);
                            if cat == "Audio Module Class" && !sub.starts_with("Instrument") {
                                let vendor = {
                                    let v = cstr_buf(&c2.vendor);
                                    if v.is_empty() { default_vendor.clone() } else { v }
                                };
                                found.push(Vst3PluginInfo {
                                    name: cstr_buf(&c2.name),
                                    vendor,
                                    category: if sub.is_empty() { "Fx".into() } else { sub },
                                    path: bin_path.to_string_lossy().to_string(),
                                    cid_hex: cid_to_hex(&c2.cid),
                                });
                            }
                        }
                    } else {
                        let mut c1 = std::mem::zeroed::<PClassInfo>();
                        if ((*vtbl).get_class_info)(factory, idx, &mut c1) == K_RESULT_OK {
                            let cat = cstr_buf(&c1.category);
                            if cat == "Audio Module Class" {
                                found.push(Vst3PluginInfo {
                                    name: cstr_buf(&c1.name),
                                    vendor: default_vendor.clone(),
                                    category: "Fx".into(),
                                    path: bin_path.to_string_lossy().to_string(),
                                    cid_hex: cid_to_hex(&c1.cid),
                                });
                            }
                        }
                    }
                }

                if has_f2 {
                    let v2 = *(factory2 as *const *const IPluginFactory2Vtbl);
                    let _ = ((*v2).base.base.release)(factory2);
                }
                let _ = ((*vtbl).base.release)(factory);
            }
        }

        if let Some(exit_fn) = GetProcAddress(hmod, windows::core::s!("ExitDll")) {
            let f: extern "system" fn() -> bool = std::mem::transmute(exit_fn);
            let _ = f();
        }
        let _ = FreeLibrary(hmod);
    }
    found
}

pub fn default_vst3_paths() -> Vec<String> {
    let mut dirs = vec![r"C:\Program Files\Common Files\VST3".to_string()];
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let user_vst = PathBuf::from(local)
            .join("Programs")
            .join("Common")
            .join("VST3");
        if user_vst.is_dir() {
            dirs.push(user_vst.to_string_lossy().to_string());
        }
    }
    dirs
}

/// Entrypoint for crash-isolated child process `sona.exe --probe-vst3 "<path>"`.
pub fn probe_single_vst3_cli(path_str: &str) -> Vec<Vst3PluginInfo> {
    probe_vst3_file(Path::new(path_str))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CachedVst3File {
    mtime: u64,
    size: u64,
    plugins: Vec<Vst3PluginInfo>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Vst3CacheDisk {
    files: HashMap<String, CachedVst3File>,
}

fn file_fingerprint(path: &Path) -> (u64, u64) {
    let Ok(meta) = fs::metadata(path) else {
        return (0, 0);
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (mtime, meta.len())
}

pub fn load_cached_vst3_catalog(cache_path: &Path, allowed_paths: &[String]) -> Vec<Vst3PluginInfo> {
    let Ok(raw) = fs::read_to_string(cache_path) else {
        return Vec::new();
    };
    // Support new Vst3CacheDisk format (or fallback legacy Vec<Vst3PluginInfo>)
    let mut plugins = if let Ok(disk) = serde_json::from_str::<Vst3CacheDisk>(&raw) {
        let mut out = Vec::new();
        for (fp, entry) in disk.files {
            let norm = fp.to_lowercase();
            let in_scope = allowed_paths.is_empty()
                || allowed_paths
                    .iter()
                    .any(|p| !p.is_empty() && norm.starts_with(&p.to_lowercase()));
            if in_scope && Path::new(&fp).exists() {
                out.extend(entry.plugins);
            }
        }
        out
    } else if let Ok(legacy) = serde_json::from_str::<Vec<Vst3PluginInfo>>(&raw) {
        legacy
    } else {
        Vec::new()
    };

    let mut seen = std::collections::HashSet::new();
    plugins.retain(|p| seen.insert(p.cid_hex.clone()));
    plugins.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    plugins
}

fn probe_isolated_subprocess(bin: &Path) -> Vec<Vst3PluginInfo> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(exe) = std::env::current_exe() else {
        return Vec::new();
    };
    let mut child = match Command::new(exe)
        .arg("--probe-vst3")
        .arg(bin)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => {
                if let Ok(out) = child.wait_with_output() {
                    if let Ok(list) = serde_json::from_slice::<Vec<Vst3PluginInfo>>(&out.stdout) {
                        return list;
                    }
                }
                return Vec::new();
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Vec::new();
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return Vec::new(),
        }
    }
}

/// Incrementally & safely scans all configured VST3 paths using crash-isolated child probes.
/// Already-cached `.vst3` binaries whose `(mtime, size)` match are skipped instantly.
pub fn scan_vst3_paths_incremental<F>(
    paths: &[String],
    cache_path: &Path,
    force_full: bool,
    mut on_progress: F,
) -> Vec<Vst3PluginInfo>
where
    F: FnMut(usize, usize, &str),
{
    let mut cache: Vst3CacheDisk = if !force_full {
        fs::read_to_string(cache_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vst3CacheDisk>(&s).ok())
            .unwrap_or_default()
    } else {
        Vst3CacheDisk::default()
    };

    let mut binaries = Vec::new();
    let mut seen_bins = std::collections::HashSet::new();
    for p in paths {
        let pb = PathBuf::from(p.trim());
        if pb.is_dir() {
            let mut found = Vec::new();
            collect_vst3_bundles(&pb, &mut found);
            for b in found {
                let key = b.to_string_lossy().to_lowercase();
                if seen_bins.insert(key) {
                    binaries.push(b);
                }
            }
        }
    }
    binaries.sort();

    let total = binaries.len();
    let mut dirty = force_full;
    let mut active_keys = std::collections::HashSet::new();

    for (idx, bin) in binaries.iter().enumerate() {
        let key = bin.to_string_lossy().to_string();
        active_keys.insert(key.clone());
        let (mtime, size) = file_fingerprint(bin);

        let cache_hit = cache
            .files
            .get(&key)
            .map(|e| e.mtime == mtime && e.size == size)
            .unwrap_or(false);

        if !cache_hit {
            let fname = bin
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| key.clone());
            on_progress(idx + 1, total, &fname);
            let probed = probe_isolated_subprocess(bin);
            cache.files.insert(
                key,
                CachedVst3File {
                    mtime,
                    size,
                    plugins: probed,
                },
            );
            dirty = true;
        }
    }

    let before_len = cache.files.len();
    cache.files.retain(|k, _| active_keys.contains(k));
    if cache.files.len() != before_len {
        dirty = true;
    }

    if dirty {
        if let Ok(txt) = serde_json::to_string_pretty(&cache) {
            let _ = fs::write(cache_path, txt);
        }
    }

    let mut plugins = Vec::new();
    let mut seen_cids = std::collections::HashSet::new();
    for entry in cache.files.values() {
        for p in &entry.plugins {
            if seen_cids.insert(p.cid_hex.clone()) {
                plugins.push(p.clone());
            }
        }
    }
    plugins.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    plugins
}

// ============================================================================
// Minimal Base64 Helper (Zero external crate needed)
// ============================================================================

const B64_ENC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ENC[((n >> 18) & 63) as usize] as char);
        out.push(B64_ENC[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { B64_ENC[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64_ENC[(n & 63) as usize] as char } else { '=' });
    }
    out
}

pub fn b64_decode(input: &str) -> Vec<u8> {
    let mut lut = [255u8; 256];
    for (i, &c) in B64_ENC.iter().enumerate() {
        lut[c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        if b == b'=' {
            break;
        }
        let v = lut[b as usize];
        if v == 255 {
            continue;
        }
        buf = (buf << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    out
}

// ============================================================================
// Live Hosted VST3 Plugin Instance + Dedicated Native Win32 GUI Thread
// ============================================================================

pub struct Vst3Instance {
    pub info: Vst3PluginInfo,
    pub bypassed: AtomicBool,
    pub peaks: Arc<meter::Peaks>,
    hmod: windows::Win32::Foundation::HMODULE,
    host_app: *mut c_void,
    component: *mut c_void,
    processor: *mut c_void,
    controller: *mut c_void,
    single_component: bool,
    connections: Option<(*mut c_void, *mut c_void)>,
    comp_handler: *mut c_void,
    pending_params: Arc<Mutex<Vec<(u32, f64)>>>,
    param_changes: Box<ParamChanges>,
    in_l: Vec<f32>,
    in_r: Vec<f32>,
    out_l: Vec<f32>,
    out_r: Vec<f32>,
    max_block: usize,
    _sample_rate: f64,
}

unsafe impl Send for Vst3Instance {}

impl Vst3Instance {
    pub fn load(
        info: Vst3PluginInfo,
        sample_rate: f64,
        max_block: usize,
        state_b64: Option<&str>,
    ) -> Result<Self, String> {
        let cid = hex_to_cid(&info.cid_hex).ok_or_else(|| "Неверный CID плагина".to_string())?;
        let wide: Vec<u16> = info
            .path
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            let hmod = LoadLibraryW(PCWSTR(wide.as_ptr()))
                .map_err(|e| format!("Не удалось загрузить {}: {}", info.name, e))?;

            if let Some(init_fn) = GetProcAddress(hmod, windows::core::s!("InitDll")) {
                let f: extern "system" fn() -> bool = std::mem::transmute(init_fn);
                let _ = f();
            }

            let get_factory_fn = GetProcAddress(hmod, windows::core::s!("GetPluginFactory"))
                .ok_or_else(|| {
                    let _ = FreeLibrary(hmod);
                    "GetPluginFactory не найден".to_string()
                })?;
            let get_factory: extern "system" fn() -> *mut c_void =
                std::mem::transmute(get_factory_fn);
            let factory = get_factory();
            if factory.is_null() {
                let _ = FreeLibrary(hmod);
                return Err("GetPluginFactory вернул null".into());
            }

            let f_vtbl = *(factory as *const *const IPluginFactoryVtbl);
            let mut component: *mut c_void = ptr::null_mut();
            let res = ((*f_vtbl).create_instance)(factory, &cid, &IID_ICOMPONENT, &mut component);
            if res != K_RESULT_OK || component.is_null() {
                let _ = ((*f_vtbl).base.release)(factory);
                let _ = FreeLibrary(hmod);
                return Err(format!("Не удалось создать IComponent ({})", res));
            }

            let host_app = create_host_app();
            let c_vtbl = *(component as *const *const IComponentVtbl);
            let init_res = ((*c_vtbl).initialize)(component, host_app);
            if init_res != K_RESULT_OK {
                let _ = ((*c_vtbl).base.release)(component);
                let _ = ((*f_vtbl).base.release)(factory);
                let _ = host_release(host_app);
                let _ = FreeLibrary(hmod);
                return Err(format!("IComponent::initialize failed ({})", init_res));
            }

            let mut processor: *mut c_void = ptr::null_mut();
            let p_res = ((*c_vtbl).base.query_interface)(
                component,
                &IID_IAUDIO_PROCESSOR,
                &mut processor,
            );
            if p_res != K_RESULT_OK || processor.is_null() {
                let _ = ((*c_vtbl).terminate)(component);
                let _ = ((*c_vtbl).base.release)(component);
                let _ = ((*f_vtbl).base.release)(factory);
                let _ = host_release(host_app);
                let _ = FreeLibrary(hmod);
                return Err("Плагин не поддерживает IAudioProcessor".into());
            }

            // Obtain IEditController (either single-component or separate class ID)
            let mut controller: *mut c_void = ptr::null_mut();
            let mut single_component = false;
            if ((*c_vtbl).base.query_interface)(component, &IID_IEDIT_CONTROLLER, &mut controller)
                == K_RESULT_OK
                && !controller.is_null()
            {
                single_component = true;
            } else {
                let mut ctrl_cid = [0u8; 16];
                if ((*c_vtbl).get_controller_class_id)(component, &mut ctrl_cid) == K_RESULT_OK {
                    if ((*f_vtbl).create_instance)(
                        factory,
                        &ctrl_cid,
                        &IID_IEDIT_CONTROLLER,
                        &mut controller,
                    ) == K_RESULT_OK
                        && !controller.is_null()
                    {
                        let e_vtbl = *(controller as *const *const IEditControllerVtbl);
                        if ((*e_vtbl).initialize)(controller, host_app) != K_RESULT_OK {
                            ((*e_vtbl).base.release)(controller);
                            controller = ptr::null_mut();
                        }
                    }
                }
            }
            let _ = ((*f_vtbl).base.release)(factory);

            let mut connections = None;
            let pending_params = Arc::new(Mutex::new(Vec::new()));
            let comp_handler = Box::into_raw(Box::new(ComponentHandler {
                vtbl: &COMPONENT_HANDLER_VTBL,
                refs: AtomicU32::new(1),
                pending_params: Arc::clone(&pending_params),
            })) as *mut c_void;

            if !controller.is_null() {
                let e_vtbl = *(controller as *const *const IEditControllerVtbl);
                let _ = ((*e_vtbl).set_component_handler)(controller, comp_handler);

                // Connect IConnectionPoint if separate component/controller
                if !single_component {
                    let mut cp1: *mut c_void = ptr::null_mut();
                    let mut cp2: *mut c_void = ptr::null_mut();
                    let ok1 = ((*c_vtbl).base.query_interface)(
                        component,
                        &IID_ICONNECTION_POINT,
                        &mut cp1,
                    ) == K_RESULT_OK;
                    let ok2 = ((*e_vtbl).base.query_interface)(
                        controller,
                        &IID_ICONNECTION_POINT,
                        &mut cp2,
                    ) == K_RESULT_OK;
                    if ok1 && ok2 && !cp1.is_null() && !cp2.is_null() {
                        let v1 = *(cp1 as *const *const IConnectionPointVtbl);
                        let v2 = *(cp2 as *const *const IConnectionPointVtbl);
                        let _ = ((*v1).connect)(cp1, cp2);
                        let _ = ((*v2).connect)(cp2, cp1);
                        // Retain both interfaces until disconnect, before terminate.
                        connections = Some((cp1, cp2));
                        cp1 = ptr::null_mut();
                        cp2 = ptr::null_mut();
                    }
                    if !cp1.is_null() {
                        let v1 = *(cp1 as *const *const IConnectionPointVtbl);
                        let _ = ((*v1).base.release)(cp1);
                    }
                    if !cp2.is_null() {
                        let v2 = *(cp2 as *const *const IConnectionPointVtbl);
                        let _ = ((*v2).base.release)(cp2);
                    }
                }
            }

            // Configure Stereo In / Stereo Out audio buses & setupProcessing
            let p_vtbl = *(processor as *const *const IAudioProcessorVtbl);
            let mut in_arr = SPEAKER_STEREO;
            let mut out_arr = SPEAKER_STEREO;
            let _ = ((*p_vtbl).set_bus_arrangements)(processor, &mut in_arr, 1, &mut out_arr, 1);

            let max_blk = max_block.max(2048);
            let mut setup = ProcessSetup {
                process_mode: 0,
                symbolic_sample_size: 0,
                max_samples_per_block: max_blk as i32,
                sample_rate: sample_rate.max(44100.0),
            };
            let _ = ((*p_vtbl).setup_processing)(processor, &mut setup);

            // Activate Audio In (0, 0, 0) and Audio Out (0, 1, 0)
            let _ = ((*c_vtbl).activate_bus)(component, 0, 0, 0, 1);
            let _ = ((*c_vtbl).activate_bus)(component, 0, 1, 0, 1);
            let _ = ((*c_vtbl).set_active)(component, 1);
            let _ = ((*p_vtbl).set_processing)(processor, 1);

            let mut inst = Self {
                info,
                bypassed: AtomicBool::new(false),
                peaks: Arc::default(),
                hmod,
                host_app,
                component,
                processor,
                controller,
                single_component,
                connections,
                comp_handler,
                pending_params,
                param_changes: Box::new(ParamChanges {
                    vtbl: &PARAM_CHANGES_VTBL,
                    queues: Vec::with_capacity(64),
                }),
                in_l: vec![0.0; max_blk],
                in_r: vec![0.0; max_blk],
                out_l: vec![0.0; max_blk],
                out_r: vec![0.0; max_blk],
                max_block: max_blk,
                _sample_rate: sample_rate.max(44100.0),
            };

            if let Some(b64) = state_b64.filter(|s| !s.is_empty()) {
                inst.load_state_b64(b64);
            } else {
                inst.sync_controller_from_component();
            }

            Ok(inst)
        }
    }

    pub fn sync_controller_from_component(&self) {
        if self.controller.is_null() || self.single_component {
            return;
        }
        unsafe {
            let stream = Box::into_raw(Box::new(MemStream {
                vtbl: &MEM_STREAM_VTBL,
                refs: AtomicU32::new(1),
                data: Vec::new(),
                pos: 0,
            }));
            let c_vtbl = *(self.component as *const *const IComponentVtbl);
            if ((*c_vtbl).get_state)(self.component, stream as *mut c_void) == K_RESULT_OK {
                (*stream).pos = 0;
                let e_vtbl = *(self.controller as *const *const IEditControllerVtbl);
                let _ = ((*e_vtbl).set_component_state)(self.controller, stream as *mut c_void);
            }
            ms_release(stream as *mut c_void);
        }
    }

    pub fn save_state_b64(&self) -> String {
        unsafe {
            let stream = Box::into_raw(Box::new(MemStream {
                vtbl: &MEM_STREAM_VTBL,
                refs: AtomicU32::new(1),
                data: Vec::new(),
                pos: 0,
            }));
            let c_vtbl = *(self.component as *const *const IComponentVtbl);
            let ok = ((*c_vtbl).get_state)(self.component, stream as *mut c_void) == K_RESULT_OK;
            let b64 = if ok && !(*stream).data.is_empty() {
                b64_encode(&(*stream).data)
            } else {
                String::new()
            };
            ms_release(stream as *mut c_void);
            b64
        }
    }

    pub fn load_state_b64(&mut self, b64: &str) {
        let bytes = b64_decode(b64);
        if bytes.is_empty() {
            return;
        }
        unsafe {
            let stream = Box::into_raw(Box::new(MemStream {
                vtbl: &MEM_STREAM_VTBL,
                refs: AtomicU32::new(1),
                data: bytes,
                pos: 0,
            }));
            let c_vtbl = *(self.component as *const *const IComponentVtbl);
            let _ = ((*c_vtbl).set_state)(self.component, stream as *mut c_void);
            if !self.controller.is_null() {
                (*stream).pos = 0;
                let e_vtbl = *(self.controller as *const *const IEditControllerVtbl);
                let _ = ((*e_vtbl).set_component_state)(self.controller, stream as *mut c_void);
            }
            ms_release(stream as *mut c_void);
        }
    }

    pub fn controller_ptr(&self) -> *mut c_void {
        self.controller
    }

    /// Processes interleaved stereo audio in-place through the VST3 plugin.
    pub fn process_interleaved(&mut self, buf: &mut [f32]) {
        let monitoring = Arc::strong_count(&self.peaks) > 1;
        if monitoring { self.peaks.record(false, buf); }
        self.process_block(buf);
        if monitoring { self.peaks.record(true, buf); }
    }

    fn process_block(&mut self, buf: &mut [f32]) {
        if self.bypassed.load(Ordering::Relaxed) || self.processor.is_null() {
            return;
        }
        let total_frames = buf.len() / 2;
        if total_frames == 0 {
            return;
        }

        // Drain GUI parameter changes without blocking audio thread
        self.param_changes.queues.clear();
        if let Ok(mut q) = self.pending_params.try_lock() {
            for (pid, val) in q.drain(..) {
                self.param_changes.queues.push(SingleParamQueue {
                    vtbl: &PARAM_VALUE_QUEUE_VTBL,
                    param_id: pid,
                    value: val,
                });
            }
        }

        let mut offset = 0usize;
        while offset < total_frames {
            let n = (total_frames - offset).min(self.max_block);
            for i in 0..n {
                self.in_l[i] = buf[(offset + i) * 2];
                self.in_r[i] = buf[(offset + i) * 2 + 1];
                self.out_l[i] = 0.0;
                self.out_r[i] = 0.0;
            }

            let mut in_ptrs = [self.in_l.as_mut_ptr(), self.in_r.as_mut_ptr()];
            let mut out_ptrs = [self.out_l.as_mut_ptr(), self.out_r.as_mut_ptr()];
            let mut in_bus = AudioBusBuffers {
                num_channels: 2,
                silence_flags: 0,
                channel_buffers_32: in_ptrs.as_mut_ptr(),
            };
            let mut out_bus = AudioBusBuffers {
                num_channels: 2,
                silence_flags: 0,
                channel_buffers_32: out_ptrs.as_mut_ptr(),
            };

            let pc_ptr = if offset == 0 && !self.param_changes.queues.is_empty() {
                &mut *self.param_changes as *mut ParamChanges as *mut c_void
            } else {
                ptr::null_mut()
            };

            let mut data = ProcessData {
                process_mode: 0,
                symbolic_sample_size: 0,
                num_samples: n as i32,
                num_inputs: 1,
                num_outputs: 1,
                inputs: &mut in_bus,
                outputs: &mut out_bus,
                input_parameter_changes: pc_ptr,
                output_parameter_changes: ptr::null_mut(),
                input_events: ptr::null_mut(),
                output_events: ptr::null_mut(),
                process_context: ptr::null_mut(),
            };

            unsafe {
                let p_vtbl = *(self.processor as *const *const IAudioProcessorVtbl);
                let _ = ((*p_vtbl).process)(self.processor, &mut data);
            }

            for i in 0..n {
                let l = self.out_l[i];
                let r = self.out_r[i];
                buf[(offset + i) * 2] = if l.is_finite() { l.clamp(-4.0, 4.0) } else { 0.0 };
                buf[(offset + i) * 2 + 1] = if r.is_finite() { r.clamp(-4.0, 4.0) } else { 0.0 };
            }
            offset += n;
        }
    }
}

impl Drop for Vst3Instance {
    fn drop(&mut self) {
        unsafe {
            if !self.processor.is_null() {
                let p_vtbl = *(self.processor as *const *const IAudioProcessorVtbl);
                let _ = ((*p_vtbl).set_processing)(self.processor, 0);
                let _ = ((*p_vtbl).base.release)(self.processor);
            }
            if !self.component.is_null() {
                let c_vtbl = *(self.component as *const *const IComponentVtbl);
                let _ = ((*c_vtbl).set_active)(self.component, 0);
            }
            if let Some((a, b)) = self.connections.take() {
                let va = *(a as *const *const IConnectionPointVtbl);
                let vb = *(b as *const *const IConnectionPointVtbl);
                ((*va).disconnect)(a, b);
                ((*vb).disconnect)(b, a);
                ((*va).base.release)(a);
                ((*vb).base.release)(b);
            }
            if !self.controller.is_null() {
                let e_vtbl = *(self.controller as *const *const IEditControllerVtbl);
                let _ = ((*e_vtbl).set_component_handler)(self.controller, ptr::null_mut());
                if !self.single_component {
                    let _ = ((*e_vtbl).terminate)(self.controller);
                }
                let _ = ((*e_vtbl).base.release)(self.controller);
            }
            if !self.component.is_null() {
                let c_vtbl = *(self.component as *const *const IComponentVtbl);
                let _ = ((*c_vtbl).terminate)(self.component);
                let _ = ((*c_vtbl).base.release)(self.component);
            }
            if !self.comp_handler.is_null() {
                let _ = ch_release(self.comp_handler);
            }
            if !self.host_app.is_null() {
                let _ = host_release(self.host_app);
            }
            if let Some(exit_fn) = GetProcAddress(self.hmod, windows::core::s!("ExitDll")) {
                let f: extern "system" fn() -> bool = std::mem::transmute(exit_fn);
                let _ = f();
            }
            let _ = FreeLibrary(self.hmod);
        }
    }
}

// ============================================================================
// Native Win32 VST3 Editor Window Host (Engine STA thread)
// ============================================================================

struct EditorWindowState {
    view: *mut c_void,
    container: Cell<HWND>,
    peaks: Arc<meter::Peaks>,
    display: Cell<meter::Display>,
    frame: Cell<*mut PlugFrame>,
    attached: Cell<bool>,
    closed: Cell<bool>,
}

unsafe extern "system" fn vst_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_TIMER if wparam.0 == 1 => {
            let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const EditorWindowState;
            if let Some(st) = state.as_ref() {
                let mut display = st.display.get();
                display.update(&st.peaks);
                st.display.set(display);
                let mut rect = RECT::default();
                if GetClientRect(hwnd, &mut rect).is_ok() && rect.bottom >= meter::HEIGHT {
                    rect.top = rect.bottom - meter::HEIGHT;
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(hwnd, Some(&rect), false);
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const EditorWindowState;
            if let Some(st) = state.as_ref() {
                st.display.get().paint(hwnd);
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_SIZE => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditorWindowState;
            if !ptr.is_null() {
                let st = &*ptr;
                if !st.container.get().is_invalid() && !st.closed.get() {
                    let w = (lparam.0 & 0xFFFF) as i32;
                    let h = ((lparam.0 >> 16) & 0xFFFF) as i32 - meter::HEIGHT;
                    if w > 0 && h > 0 {
                        let _ = MoveWindow(st.container.get(), 0, 0, w, h, true);
                    }
                    if w > 0 && h > 0 && st.attached.get() {
                        let vtbl = *(st.view as *const *const IPlugViewVtbl);
                        let mut r = ViewRect {
                            left: 0,
                            top: 0,
                            right: w,
                            bottom: h,
                        };
                        let _ = ((*vtbl).on_size)(st.view, &mut r);
                    }
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // Defer removal until plugin callbacks have unwound.
            let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const EditorWindowState;
            if let Some(st) = state.as_ref() {
                st.closed.set(true);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// The controller, its view and the Win32 message queue share one owner.
// Never queue raw plugin pointers across threads or unload a live editor.
pub struct Vst3GuiHost {
    windows: HashMap<String, (HWND, Box<EditorWindowState>)>,
    hinst: HINSTANCE,
    class_name: Vec<u16>,
}

impl Vst3GuiHost {
    pub fn start() -> Self {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let class_name: Vec<u16> = "SonaVst3EditorClass\0".encode_utf16().collect();
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(vst_wnd_proc),
                hInstance: hinst,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            Self { windows: HashMap::new(), hinst, class_name }
        }
    }

    pub fn pump(&mut self) {
        unsafe {
            let mut msg = MSG::default();
            for _ in 0..256 {
                if !PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        while let Some(key) = self.windows.iter()
            .find(|(_, (_, st))| st.closed.get()).map(|(key, _)| key.clone()) {
            self.close_editor(&key);
        }
    }

    pub fn open_editor(&mut self, key: String, title: String, ctrl: *mut c_void,
                       peaks: Arc<meter::Peaks>) -> Result<(), String> {
        use windows::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, SW_RESTORE};
        unsafe {
            if let Some((hwnd, st)) = self.windows.get(&key) {
                if !st.closed.get() {
                    let _ = ShowWindow(*hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(*hwnd);
                    return Ok(());
                }
                self.close_editor(&key);
            }
            if ctrl.is_null() {
                return Err("Нет контроллера VST3".into());
            }
            let hinst = self.hinst;
            let class_name = &self.class_name;
            let e_vtbl = *(ctrl as *const *const IEditControllerVtbl);
            let editor_tag = CString::new("editor").unwrap();
            let view = ((*e_vtbl).create_view)(ctrl, editor_tag.as_ptr());
            if view.is_null() {
                return Err("Плагин не создал редактор".into());
            }
            let v_vtbl = *(view as *const *const IPlugViewVtbl);
            let hwnd_tag = CString::new("HWND").unwrap();
            if ((*v_vtbl).is_platform_type_supported)(view, hwnd_tag.as_ptr())
                != K_RESULT_TRUE
            {
                let _ = ((*v_vtbl).base.release)(view);
                return Err("Редактор не поддерживает окна Windows".into());
            }

            let mut rect = ViewRect {
                left: 0,
                top: 0,
                right: 640,
                bottom: 420,
            };
            let _ = ((*v_vtbl).get_size)(view, &mut rect);
            let w = (rect.right - rect.left).max(240);
            let h = (rect.bottom - rect.top).max(140);
            let resizable = ((*v_vtbl).can_resize)(view) == K_RESULT_TRUE;

            let mut style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
            if resizable {
                style |= WS_THICKFRAME;
            }
            let ex_style = WINDOW_EX_STYLE(0);
            let mut wr = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h + meter::HEIGHT,
            };
            let _ = AdjustWindowRectEx(&mut wr, style, false, ex_style);

            let state_box = Box::new(EditorWindowState {
                view,
                peaks,
                display: meter::Display::new(),
                container: Cell::new(HWND::default()),
                frame: Cell::new(ptr::null_mut()),
                closed: Cell::new(false),
                attached: Cell::new(false),
            });
            let title_w: Vec<u16> =
                format!("Sona FX · {}\0", title).encode_utf16().collect();
            let Ok(hwnd) = CreateWindowExW(
                ex_style,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title_w.as_ptr()),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                wr.right - wr.left,
                wr.bottom - wr.top,
                None,
                None,
                hinst,
                Some((&*state_box) as *const EditorWindowState as *const c_void),
            ) else {
                let _ = ((*v_vtbl).base.release)(view);
                return Err("Не удалось создать окно редактора".into());
            };

            // Give the plugin a parent whose client area does not include our meters.
            let Ok(container) = CreateWindowExW(
                ex_style, windows::core::w!("STATIC"), PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN, 0, 0, w, h, hwnd, None, hinst, None,
            ) else {
                let _ = ((*v_vtbl).base.release)(view);
                let _ = DestroyWindow(hwnd);
                return Err("Не удалось создать область VST3".into());
            };
            state_box.container.set(container);
            let frame = Box::into_raw(Box::new(PlugFrame {
                vtbl: &PLUG_FRAME_VTBL,
                refs: AtomicU32::new(1),
                hwnd,
                style: style.0,
                ex_style: ex_style.0,
            }));
            state_box.frame.set(frame);
            let _ = ((*v_vtbl).set_frame)(view, frame as *mut c_void);

            if ((*v_vtbl).attached)(view, container.0, hwnd_tag.as_ptr()) != K_RESULT_OK {
                let _ = ((*v_vtbl).set_frame)(view, ptr::null_mut());
                let _ = ((*v_vtbl).base.release)(view);
                let _ = pf_release(frame as *mut c_void);
                let _ = DestroyWindow(hwnd);
                return Err("Не удалось подключить редактор VST3".into());
            }

            state_box.attached.set(true);
            state_box.peaks.take();
            SetTimer(hwnd, 1, 33, None);
            let _ = ShowWindow(hwnd, SW_SHOW);
            self.windows.insert(key, (hwnd, state_box));
            Ok(())
        }
    }

    pub fn close_editor(&mut self, key: &str) {
        if let Some((hwnd, st)) = self.windows.remove(key) {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let vtbl = *(st.view as *const *const IPlugViewVtbl);
                // Keep both parent and frame alive until native children are detached.
                let _ = ((*vtbl).removed)(st.view);
                let _ = ((*vtbl).set_frame)(st.view, ptr::null_mut());
                let _ = ((*vtbl).base.release)(st.view);
                pf_release(st.frame.get().cast());
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    pub fn close_all(&mut self) {
        while let Some(key) = self.windows.keys().next().cloned() {
            self.close_editor(&key);
        }
    }
}

impl Drop for Vst3GuiHost {
    fn drop(&mut self) {
        self.close_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "opens a native VST3 editor with a synthetic signal, no audio devices"]
    fn editor_signal() {
        let _com = crate::audio::ComGuard::sta();
        let path = std::env::var("SONA_TEST_PLUGIN").unwrap();
        let info = probe_single_vst3_cli(&path).remove(0);
        let mut plugin = Vst3Instance::load(info, 48000., 4096, None).unwrap();
        let mut gui = Vst3GuiHost::start();
        gui.open_editor("test".into(), format!("Test - {}", plugin.info.name),
                        plugin.controller_ptr(), plugin.peaks.clone()).unwrap();
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                let mut frame = 0u32;
                let start = Instant::now();
                while !stop.load(Ordering::Relaxed) {
                    let mut block = [0.0; 960];
                    for pair in block.chunks_exact_mut(2) {
                        let phase = (frame % 48) as f32 / 48.;
                        pair.fill(0.25 * (std::f32::consts::TAU * phase).sin());
                        frame += 1;
                    }
                    plugin.process_interleaved(&mut block);
                    let next = start + Duration::from_millis(frame as u64 / 48);
                    thread::sleep(next.saturating_duration_since(Instant::now()));
                }
            });
            let start = Instant::now();
            while start.elapsed().as_secs() < 40 && !gui.windows.is_empty() {
                gui.pump();
                thread::sleep(Duration::from_millis(10));
            }
            stop.store(true, Ordering::Relaxed);
        });
        gui.close_all();
    }

    #[test]
    #[ignore = "opens a native VST3 editor"]
    fn editor_reopen() {
        use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
        let _com = crate::audio::ComGuard::sta();
        let path = std::env::var("SONA_TEST_PLUGIN").unwrap();
        let info = probe_single_vst3_cli(&path).remove(0);
        let state = Vst3Instance::load(info.clone(), 48000.0, 512, None).unwrap().save_state_b64();
        let mut plugin = Vst3Instance::load(info, 48000.0, 512, Some(&state)).unwrap();
        let mut gui = Vst3GuiHost::start();
        for i in 0..4 {
            gui.open_editor("test".into(), plugin.info.name.clone(), plugin.controller_ptr(), plugin.peaks.clone()).unwrap();
            let mut client = RECT::default();
            let mut content = RECT::default();
            unsafe {
                GetClientRect(gui.windows["test"].0, &mut client).unwrap();
                GetClientRect(gui.windows["test"].1.container.get(), &mut content).unwrap();
            }
            assert_eq!(client.bottom - content.bottom, meter::HEIGHT);
            let mut block = [0.125; 1024];
            plugin.process_interleaved(&mut block);
            let readings = plugin.peaks.take();
            assert_eq!(readings[..2], [0.125; 2]);
            for lane in 0..2 {
                let peak = block.iter().skip(lane).step_by(2).fold(0.0f32, |v, x| v.max(x.abs()));
                assert_eq!(readings[2 + lane], peak);
            }
            for _ in 0..35 {
                gui.pump();
                plugin.process_interleaved(&mut [0.0; 1024]);
                thread::sleep(Duration::from_millis(10));
            }
            if i % 2 == 0 {
                unsafe { PostMessageW(gui.windows["test"].0, WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
                gui.pump();
            } else {
                gui.close_editor("test");
            }
            assert!(gui.windows.is_empty());
            gui.pump();
        }
    }

    #[test]
    fn test_b64_roundtrip() {
        let src = b"Sona VST3 State Blob \x00\x01\xfe\xff 12345";
        let enc = b64_encode(src);
        let dec = b64_decode(&enc);
        assert_eq!(dec, src);
    }

    #[test]
    fn test_cid_hex_roundtrip() {
        let hex = cid_to_hex(&IID_ICOMPONENT);
        assert_eq!(hex.len(), 32);
        assert_eq!(hex_to_cid(&hex), Some(IID_ICOMPONENT));
    }

    #[test]
    #[ignore]
    fn live_hardware_vst3_and_asio_smoke() {
        let drivers = crate::asio::list_asio_drivers();
        println!("ASIO drivers: {:?}", drivers);
        assert!(!drivers.is_empty(), "Expected at least one ASIO driver");

        let rn = Path::new(r"C:\Program Files\Common Files\VST3\rnnoise.vst3");
        if rn.exists() {
            let bin = resolve_vst3_binary(rn).expect("resolve rnnoise.vst3");
            let list = probe_vst3_file(&bin);
            println!("Probed rnnoise.vst3: {:?}", list);
            assert!(!list.is_empty());
            let mut inst = Vst3Instance::load(list[0].clone(), 48000.0, 512, None)
                .expect("load rnnoise VST3");
            let mut buf = vec![0.1f32; 256 * 2];
            inst.process_interleaved(&mut buf);
            let st = inst.save_state_b64();
            println!("rnnoise processed sample[0]={}, state_len={}", buf[0], st.len());
        }
    }
}
