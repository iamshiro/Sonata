//! Host objects used by separate VST3 processors and controllers to exchange data.
use super::*;
use std::ffi::CStr;

const MESSAGE: Tuid = vst3_iid(0x936F033B, 0xC6C047DB, 0xBB0882F8, 0x13C1E613);
const ATTRIBUTES: Tuid = vst3_iid(0x1E5F0AEB, 0xCC7F4533, 0xA2544011, 0x38AD5EE4);
const FALSE: TResult = 1;
type Obj = *mut c_void;
type Key = *const c_char;

pub(super) unsafe fn create(cid: *const Tuid, iid: *const Tuid, out: *mut Obj) -> TResult {
    if out.is_null() {
        return K_NO_INTERFACE;
    }
    *out = ptr::null_mut();
    if cid.is_null() || iid.is_null() || (*cid != *iid && *iid != IID_FUNKNOWN) {
        return K_NO_INTERFACE;
    }
    *out = match *cid {
        MESSAGE => Object::new(&MESSAGE_VTBL, MESSAGE, Message::default()),
        ATTRIBUTES => attributes(),
        _ => return K_NOT_IMPLEMENTED,
    };
    K_RESULT_OK
}

#[repr(C)]
struct Object<T> {
    vtbl: *const c_void,
    refs: AtomicU32,
    iid: Tuid,
    data: T,
}

impl<T> Object<T> {
    fn new<V>(vtbl: &'static V, iid: Tuid, data: T) -> Obj {
        Box::into_raw(Box::new(Self {
            vtbl: (vtbl as *const V).cast(),
            refs: AtomicU32::new(1),
            iid,
            data,
        }))
        .cast()
    }

    const BASE: FUnknownVtbl = FUnknownVtbl {
        query_interface: Self::query,
        add_ref: Self::retain,
        release: Self::release,
    };

    unsafe extern "system" fn query(this: Obj, iid: *const Tuid, out: *mut Obj) -> TResult {
        if out.is_null() {
            return K_NO_INTERFACE;
        }
        *out = ptr::null_mut();
        if iid.is_null() || (*iid != IID_FUNKNOWN && *iid != (*this.cast::<Self>()).iid) {
            return K_NO_INTERFACE;
        }
        Self::retain(this);
        *out = this;
        K_RESULT_OK
    }

    unsafe extern "system" fn retain(this: Obj) -> u32 {
        (*this.cast::<Self>()).refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: Obj) -> u32 {
        let left = (*this.cast::<Self>()).refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            drop(Box::from_raw(this.cast::<Self>()));
        }
        left
    }
}

struct Message {
    id: Mutex<CString>,
    attrs: Obj,
}

impl Default for Message {
    fn default() -> Self {
        Self {
            id: Mutex::default(),
            attrs: attributes(),
        }
    }
}

impl Drop for Message {
    fn drop(&mut self) {
        unsafe {
            Object::<Attributes>::release(self.attrs);
        }
    }
}

#[repr(C)]
struct MessageVtbl {
    base: FUnknownVtbl,
    get_id: unsafe extern "system" fn(Obj) -> Key,
    set_id: unsafe extern "system" fn(Obj, Key),
    get_attributes: unsafe extern "system" fn(Obj) -> Obj,
}

unsafe extern "system" fn get_id(this: Obj) -> Key {
    (*this.cast::<Object<Message>>())
        .data
        .id
        .lock()
        .unwrap()
        .as_ptr()
}

unsafe extern "system" fn set_id(this: Obj, id: Key) {
    let value = if id.is_null() {
        CString::default()
    } else {
        CStr::from_ptr(id).to_owned()
    };
    *(*this.cast::<Object<Message>>()).data.id.lock().unwrap() = value;
}

unsafe extern "system" fn get_attributes(this: Obj) -> Obj {
    // Borrowed from the message. A controller may independently addRef this list.
    (*this.cast::<Object<Message>>()).data.attrs
}

static MESSAGE_VTBL: MessageVtbl = MessageVtbl {
    base: Object::<Message>::BASE,
    get_id,
    set_id,
    get_attributes,
};

enum Value {
    Int(i64),
    Float(f64),
    Text(Vec<u16>),
    Binary(Vec<u8>),
}

type Attributes = Mutex<HashMap<CString, Value>>;

fn attributes() -> Obj {
    Object::new(&ATTR_VTBL, ATTRIBUTES, Attributes::default())
}

#[repr(C)]
struct AttributesVtbl {
    base: FUnknownVtbl,
    set_int: unsafe extern "system" fn(Obj, Key, i64) -> TResult,
    get_int: unsafe extern "system" fn(Obj, Key, *mut i64) -> TResult,
    set_float: unsafe extern "system" fn(Obj, Key, f64) -> TResult,
    get_float: unsafe extern "system" fn(Obj, Key, *mut f64) -> TResult,
    set_string: unsafe extern "system" fn(Obj, Key, *const u16) -> TResult,
    get_string: unsafe extern "system" fn(Obj, Key, *mut u16, u32) -> TResult,
    set_binary: unsafe extern "system" fn(Obj, Key, *const c_void, u32) -> TResult,
    get_binary: unsafe extern "system" fn(Obj, Key, *mut *const c_void, *mut u32) -> TResult,
}

unsafe fn set(this: Obj, key: Key, value: Value) -> TResult {
    if key.is_null() {
        return FALSE;
    }
    let list = &(*this.cast::<Object<Attributes>>()).data;
    list.lock()
        .unwrap()
        .insert(CStr::from_ptr(key).to_owned(), value);
    K_RESULT_OK
}

unsafe fn get(this: Obj, key: Key, read: impl FnOnce(&Value) -> TResult) -> TResult {
    if key.is_null() {
        return FALSE;
    }
    let list = &(*this.cast::<Object<Attributes>>()).data;
    list.lock()
        .unwrap()
        .get(CStr::from_ptr(key))
        .map_or(FALSE, read)
}

unsafe extern "system" fn set_int(this: Obj, key: Key, value: i64) -> TResult {
    set(this, key, Value::Int(value))
}
unsafe extern "system" fn get_int(this: Obj, key: Key, out: *mut i64) -> TResult {
    get(this, key, |v| match v {
        Value::Int(n) if !out.is_null() => {
            *out = *n;
            K_RESULT_OK
        }
        _ => FALSE,
    })
}
unsafe extern "system" fn set_float(this: Obj, key: Key, value: f64) -> TResult {
    set(this, key, Value::Float(value))
}
unsafe extern "system" fn get_float(this: Obj, key: Key, out: *mut f64) -> TResult {
    get(this, key, |v| match v {
        Value::Float(n) if !out.is_null() => {
            *out = *n;
            K_RESULT_OK
        }
        _ => FALSE,
    })
}
unsafe extern "system" fn set_string(this: Obj, key: Key, value: *const u16) -> TResult {
    if value.is_null() {
        return FALSE;
    }
    set(this, key, Value::Text(PCWSTR(value).as_wide().to_vec()))
}
unsafe extern "system" fn get_string(this: Obj, key: Key, out: *mut u16, bytes: u32) -> TResult {
    if out.is_null() || bytes < 2 {
        return FALSE;
    }
    get(this, key, |v| {
        let Value::Text(text) = v else { return FALSE };
        let len = text.len().min(bytes as usize / 2 - 1);
        ptr::copy_nonoverlapping(text.as_ptr(), out, len);
        *out.add(len) = 0;
        K_RESULT_OK
    })
}
unsafe extern "system" fn set_binary(
    this: Obj,
    key: Key,
    src: *const c_void,
    bytes: u32,
) -> TResult {
    let data = if bytes == 0 {
        Vec::new()
    } else {
        if src.is_null() {
            return FALSE;
        }
        std::slice::from_raw_parts(src.cast::<u8>(), bytes as usize).to_vec()
    };
    set(this, key, Value::Binary(data))
}
unsafe extern "system" fn get_binary(
    this: Obj,
    key: Key,
    out: *mut *const c_void,
    bytes: *mut u32,
) -> TResult {
    if out.is_null() || bytes.is_null() {
        return FALSE;
    }
    get(this, key, |v| {
        let Value::Binary(data) = v else { return FALSE };
        // The list owns the buffer until this key is replaced or the list is released.
        *out = data.as_ptr().cast();
        *bytes = data.len() as u32;
        K_RESULT_OK
    })
}

static ATTR_VTBL: AttributesVtbl = AttributesVtbl {
    base: Object::<Attributes>::BASE,
    set_int,
    get_int,
    set_float,
    get_float,
    set_string,
    get_string,
    set_binary,
    get_binary,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_message_owns_data_and_attributes_can_outlive_it() {
        unsafe {
            let host = create_host_app();
            let factory = &**host.cast::<*const HostAppVtbl>();
            let mut msg = ptr::null_mut();
            assert_eq!(
                (factory.create_instance)(host, &MESSAGE, &MESSAGE, &mut msg),
                K_RESULT_OK
            );
            let m = &**msg.cast::<*const MessageVtbl>();
            let id = c"Meter";
            (m.set_id)(msg, id.as_ptr());
            assert_eq!(CStr::from_ptr((m.get_id)(msg)), id);
            let attrs = (m.get_attributes)(msg);
            let a = &**attrs.cast::<*const AttributesVtbl>();
            assert_eq!((a.base.add_ref)(attrs), 2);
            let key = c"bins".as_ptr();
            let mut data = [1u8, 0, 255, 7];
            assert_eq!(
                (a.set_binary)(attrs, key, data.as_ptr().cast(), 4),
                K_RESULT_OK
            );
            data.fill(0);
            assert_eq!((m.base.release)(msg), 0);
            let mut buf = ptr::null();
            let mut size = 0;
            assert_eq!((a.get_binary)(attrs, key, &mut buf, &mut size), K_RESULT_OK);
            assert_eq!(
                std::slice::from_raw_parts(buf.cast::<u8>(), size as usize),
                [1, 0, 255, 7]
            );
            assert_eq!((a.base.release)(attrs), 0);
            host_release(host);
        }
    }

    #[test]
    fn attribute_types_and_utf16_byte_limits() {
        unsafe {
            let mut list = ptr::null_mut();
            assert_eq!(create(&ATTRIBUTES, &ATTRIBUTES, &mut list), K_RESULT_OK);
            let a = &**list.cast::<*const AttributesVtbl>();
            let key = c"test".as_ptr();
            let mut number = 0;
            let mut level = 0.;
            assert_eq!((a.get_int)(list, key, &mut number), FALSE);
            (a.set_int)(list, key, -555);
            assert_eq!((a.get_int)(list, key, &mut number), K_RESULT_OK);
            assert_eq!(number, -555);
            (a.set_float)(list, key, 0.125);
            assert_eq!((a.get_int)(list, key, &mut number), FALSE);
            assert_eq!((a.get_float)(list, key, &mut level), K_RESULT_OK);
            assert_eq!(level, 0.125);
            (a.set_string)(list, key, [0x424u16, 0x425, 0x426, 0].as_ptr());
            let mut text = [9u16; 4];
            assert_eq!((a.get_string)(list, key, text.as_mut_ptr(), 6), K_RESULT_OK);
            assert_eq!(text, [0x424, 0x425, 0, 9]);
            assert_eq!((a.base.release)(list), 0);
        }
    }
}
