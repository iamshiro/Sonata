//! Rust owns audio, MIDI, configuration and routing. JUCE owns the window and message loop.
include!("../../engine/workers.rs");
mod model;
use std::ffi::{c_char, c_void, CStr};
type Wake = extern "C" fn(*mut c_void);
type Output = extern "C" fn(*mut c_void, *const u8, usize);
type Gate = Arc<Mutex<Option<(Wake, usize)>>>;
#[derive(Clone)]
struct EventLoopProxy<T> {
    tx: Sender<T>,
    gate: Gate,
}
#[derive(Clone)]
enum UserEvent {
    Packet(String),
    Levels(engine::EngineTelemetry),
}
impl<T> EventLoopProxy<T> {
    fn send_event(&self, event: T) -> Result<(), ()> {
        self.tx.send(event).map_err(|_| ())?;
        if let Some((wake, ptr)) = *self.gate.lock().unwrap() {
            wake(ptr as _)
        }
        Ok(())
    }
}
fn publish_levels(
    proxy: &EventLoopProxy<UserEvent>,
    t: &engine::EngineTelemetry,
    _: Option<&engine::EngineTelemetry>,
) {
    let _ = proxy.send_event(UserEvent::Levels(t.clone()));
}
fn publish_visibility(_: &EventLoopProxy<UserEvent>, _: bool) {}
pub struct Session {
    _lock: InstanceLock,
    stop: Arc<AtomicBool>,
    handles: Vec<thread::JoinHandle<()>>,
    ui: model::Ui,
    rx: Receiver<UserEvent>,
    gate: Gate,
}
// All exported functions except the wake callback run serially on JUCE's message thread.
// Strings are borrowed only during a call. No allocator-owned object crosses the ABI.
#[no_mangle]
pub extern "C" fn sona_probe() -> bool {
    let args: Vec<_> = std::env::args().collect();
    if args.len() < 3 || args[1] != "--probe-vst3" {
        return false;
    }
    if let Ok(msg) = serde_json::to_string(&probe_single_vst3_cli(&args[2])) {
        println!("{}", msg)
    }
    true
}
#[no_mangle]
pub extern "C" fn sona_start(hwnd: isize, context: *mut c_void, wake: Wake) -> *mut Session {
    let Some(lock) = acquire_single_instance() else {
        return std::ptr::null_mut();
    };
    if prepare_profile(&profile_path()).is_err() {
        unsafe {
            MessageBoxW(None, w!("Не удалось открыть профиль. Проверьте sonata.json и pending.json в %APPDATA%\\Sonata. Резервная копия — sonata.bak."),
                        w!("Sonata"), MB_OK | MB_ICONWARNING);
        }
        return std::ptr::null_mut();
    }
    apply_window_icon(hwnd);
    let gate = Arc::new(Mutex::new(Some((wake, context as usize))));
    let (events, rx) = mpsc::channel();
    let proxy = EventLoopProxy {
        tx: events,
        gate: gate.clone(),
    };
    let (tx, cmd) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let midi = Arc::new(Mutex::new(MidiShared::default()));
    let echo = Arc::new(Mutex::new(EchoConfig {
        strict: true,
        apps: vec!["discord.exe".into()],
        ..Default::default()
    }));
    let handles = vec![
        spawn_engine_worker(
            stop.clone(),
            cmd,
            tx.clone(),
            midi.clone(),
            hwnd,
            proxy.clone(),
        ),
        spawn_echo_guard(stop.clone(), echo.clone(), proxy),
    ];
    Box::into_raw(Box::new(Session {
        _lock: lock,
        stop,
        handles,
        ui: model::Ui::new(tx, midi, echo),
        rx,
        gate,
    }))
}
#[no_mangle]
pub unsafe extern "C" fn sona_dispatch(
    session: *mut Session,
    input: *const c_char,
    context: *mut c_void,
    output: Output,
) {
    let Some(s) = session.as_mut() else { return };
    let mut last = None;
    if !input.is_null() {
        if let Ok(v) = serde_json::from_slice(CStr::from_ptr(input).to_bytes()) {
            s.ui.input(v);
        }
    }
    for ev in s.rx.try_iter() {
        match ev {
            UserEvent::Packet(text) => {
                if let Ok(v) = serde_json::from_str(&text) {
                    s.ui.packet(v);
                }
            }
            UserEvent::Levels(t) => last = Some(t),
        }
    }
    let mut reply = json!({});
    if let Some(t) = last {
        reply["peaks"] = json!(t.peaks);
        reply["dsp"] = json!(t.dsp);
        s.ui.update_levels(t);
    }
    let icons = s.ui.take_pending_icons();
    if !icons.is_empty() {
        reply["icons"] = json!(icons);
    }
    let (full, sliders, status) = s.ui.take_dirty();
    if full {
        reply["view"] = s.ui.view();
    } else {
        if !sliders.is_empty() {
            reply["sliders"] = json!(sliders);
        }
        if let Some(st) = status {
            reply["status"] = json!(st);
        }
    }
    if !reply.as_object().unwrap().is_empty() {
        let data = reply.to_string();
        output(context, data.as_ptr(), data.len())
    }
}
#[no_mangle]
pub unsafe extern "C" fn sona_stop(ptr: *mut Session) {
    if ptr.is_null() {
        return;
    }
    let s = Box::from_raw(ptr);
    *s.gate.lock().unwrap() = None;
    s.stop.store(true, Ordering::SeqCst);
    for h in s.handles {
        let _ = h.join();
    }
}
fn valid_profile(data: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(data) else { return false };
    value["version"] == 2 && value["channels"].is_array() && value["mic"].is_object()
        && value["master"].is_object() && serde_json::from_value::<engine::SonaConfig>(value).is_ok()
}

#[no_mangle]
pub unsafe extern "C" fn sona_valid_profile(data: *const c_char) -> bool {
    !data.is_null() && valid_profile(CStr::from_ptr(data).to_bytes())
}

// Only apply a requested replacement after acquiring the session lock, before loading plugins.
fn prepare_profile(path: &std::path::Path) -> std::io::Result<()> {
    use std::fs;
    let pending = path.with_file_name("pending.json");
    if pending.try_exists()? {
        let data = fs::read(&pending)?;
        if data != b"{}" && !valid_profile(&data) {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        if path.try_exists()? {
            fs::copy(path, path.with_extension("before-import.json"))?;
        }
        if data == b"{}" {
            let tmp = path.with_extension("reset.tmp");
            fs::write(&tmp, serde_json::to_vec_pretty(&engine::SonaConfig::default())?)?;
            fs::rename(tmp, &pending)?;
        }
        fs::rename(pending, path)?;
    }
    if path.try_exists()? && !valid_profile(&fs::read(path)?) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    #[test]
    fn import_reset_and_preserve_invalid_data() {
        let dir = std::env::temp_dir().join(format!("sonata-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("sonata.json");
        let pending = dir.join("pending.json");
        let mut cfg = engine::SonaConfig::default();
        cfg.port = "Test".into();
        let original = serde_json::to_vec(&cfg).unwrap();
        std::fs::write(&file, &original).unwrap();
        std::fs::write(&pending, b"{\"version\":2}").unwrap();
        assert!(prepare_profile(&file).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), original);
        std::fs::write(&pending, b"{}").unwrap();
        prepare_profile(&file).unwrap();
        assert_eq!(std::fs::read(file.with_extension("before-import.json")).unwrap(), original);
        assert!(valid_profile(&std::fs::read(&file).unwrap()));
        std::fs::write(&pending, &original).unwrap();
        prepare_profile(&file).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), original);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
