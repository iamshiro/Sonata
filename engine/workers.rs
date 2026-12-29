mod apps;
mod asio;
mod audio;
mod cables;
mod controls;
mod dsp;
mod engine;
mod midi;
mod ringbuf;
mod vst3;
mod wasapi;

use apps::{pick_folder_dialog, scan_rich_apps};
use audio::{list_sessions, render_outputs, scan_sources, ComGuard};
use cables::{classify_virtual_devices, launch_cable_installer};
use controls::{Guard, VolumeControl};
use engine::SonaEngine;
use midi::{run_midi_loop, MidiShared};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use vst3::{probe_single_vst3_cli, scan_vst3_paths_incremental, Vst3PluginInfo};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    IsIconic, IsWindowVisible, LoadImageW, MessageBoxW, SendMessageW, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTSIZE,
    LR_SHARED, MB_ICONWARNING, MB_OK, WM_SETICON,
};
enum EngineCmd {
    Patch(Value),
    ScanSources,
    MeterDemand(bool),
    OpenAsioPanel,
    ScanVst3 { force: bool },
    Vst3ScanFinished(Vec<Vst3PluginInfo>),
    PickVst3Folder,
    AssignApp { exe: String, channel_idx: Option<usize> },
    InstallCables { mode: String },
    AddVst3 { target: String, cid_hex: String },
    RemoveVst3 { target: String, slot_id: String },
    ToggleVst3Bypass { target: String, slot_id: String },
    OpenVst3Editor { target: String, slot_id: String },
}

#[derive(Default, Clone)]
struct EchoConfig {
    target: String,
    apps: Vec<String>,
    strict: bool,
    enabled: bool,
    open: bool,
}

struct InstanceLock(HANDLE);
impl Drop for InstanceLock {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn acquire_single_instance() -> Option<InstanceLock> {
    unsafe {
        let handle = CreateMutexW(None, false, w!("Local\\SonaConsoleLock")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            MessageBoxW(
                None,
                w!("Микшер уже запущен. Перед запуском другой версии закройте текущее окно."),
                w!("Sonata / Sona"),
                MB_OK | MB_ICONWARNING,
            );
            return None;
        }
        Some(InstanceLock(handle))
    }
}

fn profile_path() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").expect("Missing APPDATA"))
        .join("Sonata").join("sonata.json")
}

fn safe_mode() -> bool {
    std::env::args_os().any(|arg| arg == "--safe-mode")
}

fn emit_json(proxy: &EventLoopProxy<UserEvent>, value: Value) {
    let _ = proxy.send_event(UserEvent::Packet(value.to_string()));
}

fn emit_sources(proxy: &EventLoopProxy<UserEvent>, cache: &Mutex<String>, force: bool) {
    // At most one background scan, and one cached snapshot for the whole UI.
    let mut previous = if force {
        cache.lock().unwrap()
    } else if let Ok(guard) = cache.try_lock() {
        guard
    } else {
        return;
    };
    let rich_apps = scan_rich_apps();
    match scan_sources() {
        Ok(devs) => {
            let cable_status = classify_virtual_devices(&devs);
            let dev_json: Vec<Value> = devs
                .into_iter()
                .map(|(id, name, kind)| json!({ "id": id, "name": name, "kind": kind }))
                .collect();
            let packet = json!({
                "sources": {
                    "apps": rich_apps,
                    "devices": dev_json,
                    "cables": cable_status,
                }
            }).to_string();
            if force || *previous != packet {
                *previous = packet.clone();
                let _ = proxy.send_event(UserEvent::Packet(packet));
            }
        }
        Err(err) => emit_json(proxy, json!({ "warning": err })),
    }
}

fn spawn_background_vst3_scan(
    paths: Vec<String>,
    cache_path: PathBuf,
    force: bool,
    scanning_flag: Arc<AtomicBool>,
    tx: Sender<EngineCmd>,
    proxy: EventLoopProxy<UserEvent>,
) {
    if scanning_flag.swap(true, Ordering::SeqCst) {
        return;
    }
    thread::Builder::new()
        .name("sona-vst3-scan".into())
        .spawn(move || {
            let proxy_p = proxy.clone();
            let found = scan_vst3_paths_incremental(&paths, &cache_path, force, |done, total, name| {
                emit_json(
                    &proxy_p,
                    json!({
                        "vst3Scan": {
                            "scanning": true,
                            "done": done,
                            "total": total,
                            "current": name,
                        }
                    }),
                );
            });
            let count = found.len();
            let _ = tx.send(EngineCmd::Vst3ScanFinished(found.clone()));
            emit_json(
                &proxy,
                json!({
                    "vst3Catalog": found,
                    "vst3Scan": { "scanning": false, "done": count, "total": count, "current": "" },
                }),
            );
            scanning_flag.store(false, Ordering::SeqCst);
        })
        .ok();
}

fn spawn_echo_guard(
    stop: Arc<AtomicBool>,
    echo_cfg: Arc<Mutex<EchoConfig>>,
    proxy: EventLoopProxy<UserEvent>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let _com = ComGuard::init();
        let mut guard = Guard::new();
        let mut devices = HashMap::new();
        let mut next_refresh = Instant::now();
        let mut idle = false;

        while !stop.load(Ordering::Relaxed) {
            let cfg = echo_cfg.lock().unwrap().clone();
            let step = (|| -> Result<(), String> {
                if idle && !cfg.open && !cfg.enabled {
                    return Ok(());
                }
                if idle || Instant::now() >= next_refresh {
                    devices = render_outputs()?;
                    next_refresh = Instant::now() + Duration::from_secs(6);
                }

                let mut virtual_devs = HashSet::new();
                let mut physical: HashMap<String, String> = HashMap::new();
                for (id, dev) in &devices {
                    let low = dev.name.to_lowercase();
                    if low.contains("elgato virtual audio")
                        || low.contains("sona")
                        || low.contains("vb-audio")
                        || low.contains("cable input")
                        || low.contains("virtual audio driver")
                    {
                        virtual_devs.insert(id.clone());
                    } else {
                        physical.insert(id.clone(), dev.name.clone());
                    }
                }

                let enabled = cfg.enabled && physical.contains_key(&cfg.target);
                if !enabled {
                    guard.stop();
                    if cfg.enabled {
                        echo_cfg.lock().unwrap().enabled = false;
                    }
                }

                idle = !cfg.enabled && !cfg.open;
                let rows = if enabled || cfg.open {
                    list_sessions(&devices)
                } else {
                    HashMap::new()
                };

                let apps: HashSet<String> = cfg.apps.iter().cloned().collect();
                if enabled {
                    guard.update(&rows, &cfg.target, &apps, &virtual_devs, cfg.strict);
                }

                let summary: Vec<Value> = rows
                    .iter()
                    .filter(|(_, r)| apps.contains(&r.app))
                    .map(|(k, r)| {
                        let dev_name = devices.get(&k.0).map(|d| d.name.as_str()).unwrap_or("");
                        json!({
                            "app": r.app,
                            "device": dev_name,
                            "owned": guard.owned.contains_key(k),
                            "muted": r.volume.get_mute().unwrap_or(false),
                            "active": r.state == 1,
                        })
                    })
                    .collect();

                emit_json(
                    &proxy,
                    json!({
                        "echo": {
                            "devices": physical,
                            "rows": summary,
                            "enabled": enabled,
                            "count": guard.owned.len(),
                        }
                    }),
                );
                Ok(())
            })();

            if let Err(err) = step {
                guard.stop();
                echo_cfg.lock().unwrap().enabled = false;
                next_refresh = Instant::now();
                emit_json(
                    &proxy,
                    json!({
                        "echo": {
                            "enabled": false,
                            "error": err,
                            "count": guard.owned.len(),
                        }
                    }),
                );
            }

            for _ in 0..10 {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        }

        guard.stop();
        devices.clear();
    })
}

fn spawn_engine_worker(
    stop: Arc<AtomicBool>,
    rx: Receiver<EngineCmd>,
    tx_self: Sender<EngineCmd>,
    midi_shared: Arc<Mutex<MidiShared>>,
    hwnd_raw: isize,
    proxy: EventLoopProxy<UserEvent>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("sona-engine".into())
        .spawn(move || {
            let _com = ComGuard::sta();
            let path = profile_path();
            let mut engine = SonaEngine::new(path, hwnd_raw);
            let vst_scanning = Arc::new(AtomicBool::new(false));

            midi_shared.lock().unwrap().preferred_port = engine.config.port.clone();

            let emit_full_config = |eng: &SonaEngine| {
                emit_json(
                    &proxy,
                    json!({
                        "sona": {
                            "config": eng.config,
                            "asioDrivers": eng.asio_drivers,
                            "vst3Catalog": eng.vst3_catalog,
                        }
                    }),
                );
            };

            let sources = Arc::new(Mutex::new(String::new()));
            emit_full_config(&engine);
            emit_sources(&proxy, &sources, true);

            if !safe_mode() {
                spawn_background_vst3_scan(
                    engine.config.vst3_paths.clone(), engine.vst_cache_path.clone(),
                    false, Arc::clone(&vst_scanning), tx_self.clone(), proxy.clone(),
                );
            }

            let midi_stop = Arc::clone(&stop);
            let midi_state = Arc::clone(&midi_shared);
            let midi_proxy = proxy.clone();
            let midi_handle = thread::spawn(move || {
                run_midi_loop(midi_stop, midi_state, move |val| emit_json(&midi_proxy, val));
            });

            let mut last_telemetry = None;
            let mut meter_demand = true;
            let mut window_visible = true;
            let mut next_tel = Instant::now();
            let mut next_app_poll = Instant::now() + Duration::from_secs(3);

            while !stop.load(Ordering::Relaxed) {
                while let Ok(cmd) = rx.try_recv() {
                    if safe_mode() && matches!(&cmd, EngineCmd::AddVst3 { .. } | EngineCmd::ScanVst3 { .. }
                        | EngineCmd::PickVst3Folder | EngineCmd::OpenVst3Editor { .. }) {
                        emit_json(&proxy, json!({"warning": "VST3 отключены в безопасном режиме"}));
                        continue;
                    }
                    match cmd {
                        EngineCmd::Patch(patch) => {
                            let paths_changed = patch.get("vst3_paths").is_some();
                            if let Some(port) = patch.get("port").and_then(|v| v.as_str()) {
                                midi_shared.lock().unwrap().preferred_port = port.to_string();
                            }
                            if let Err(e) = engine.apply_patch(patch) {
                                emit_json(&proxy, json!({ "warning": e }));
                            } else if paths_changed && !safe_mode() {
                                emit_full_config(&engine);
                                spawn_background_vst3_scan(
                                    engine.config.vst3_paths.clone(),
                                    engine.vst_cache_path.clone(),
                                    false,
                                    Arc::clone(&vst_scanning),
                                    tx_self.clone(),
                                    proxy.clone(),
                                );
                            }
                        }
                        EngineCmd::MeterDemand(enabled) => {
                            meter_demand = enabled;
                            engine.set_metering(window_visible && enabled);
                            last_telemetry = None;
                            next_tel = Instant::now();
                        }
                        EngineCmd::ScanSources => {
                            next_app_poll = Instant::now();
                        }
                        EngineCmd::OpenAsioPanel => {
                            if let Err(e) = engine.open_asio_control_panel() {
                                emit_json(&proxy, json!({ "warning": e }));
                            }
                        }
                        EngineCmd::ScanVst3 { force } => {
                            spawn_background_vst3_scan(
                                engine.config.vst3_paths.clone(),
                                engine.vst_cache_path.clone(),
                                force,
                                Arc::clone(&vst_scanning),
                                tx_self.clone(),
                                proxy.clone(),
                            );
                        }
                        EngineCmd::Vst3ScanFinished(list) => {
                            engine.set_vst3_catalog(list);
                        }
                        EngineCmd::PickVst3Folder => {
                            if let Some(folder) = pick_folder_dialog("Выберите папку с VST3 плагинами") {
                                if !engine
                                    .config
                                    .vst3_paths
                                    .iter()
                                    .any(|p| p.eq_ignore_ascii_case(&folder))
                                {
                                    engine.config.vst3_paths.push(folder);
                                    engine.save_config();
                                    emit_full_config(&engine);
                                    spawn_background_vst3_scan(
                                        engine.config.vst3_paths.clone(),
                                        engine.vst_cache_path.clone(),
                                        false,
                                        Arc::clone(&vst_scanning),
                                        tx_self.clone(),
                                        proxy.clone(),
                                    );
                                }
                            }
                        }
                        EngineCmd::AssignApp { exe, channel_idx } => {
                            engine.assign_app_to_channel(&exe, channel_idx);
                            emit_full_config(&engine);
                        }
                        EngineCmd::InstallCables { mode } => {
                            if let Err(e) = launch_cable_installer(&mode) {
                                emit_json(&proxy, json!({ "warning": e }));
                            } else {
                                emit_json(
                                    &proxy,
                                    json!({ "warning": "Открыта страница VB-CABLE" }),
                                );
                            }
                        }
                        EngineCmd::AddVst3 { target, cid_hex } => {
                            match engine.add_vst3(&target, &cid_hex) {
                                Ok(()) => emit_full_config(&engine),
                                Err(e) => emit_json(&proxy, json!({ "warning": e })),
                            }
                        }
                        EngineCmd::RemoveVst3 { target, slot_id } => {
                            engine.remove_vst3(&target, &slot_id);
                            emit_full_config(&engine);
                        }
                        EngineCmd::ToggleVst3Bypass { target, slot_id } => {
                            engine.toggle_vst3_bypass(&target, &slot_id);
                            emit_full_config(&engine);
                        }
                        EngineCmd::OpenVst3Editor { target, slot_id } => {
                            if let Err(e) = engine.open_vst3_editor(&target, &slot_id) {
                                emit_json(&proxy, json!({ "warning": e }));
                            }
                        }
                    }
                }

                engine.tick_supervisor();

                if Instant::now() >= next_tel {
                    next_tel = Instant::now() + Duration::from_millis(33);
                    let hwnd = HWND(hwnd_raw as *mut _);
                    let visible = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
                    if visible != window_visible {
                        window_visible = visible;
                        last_telemetry = None;
                        engine.set_metering(visible && meter_demand);
                        publish_visibility(&proxy, visible);
                    }
                    if visible {
                        if !meter_demand {
                            next_tel = Instant::now() + Duration::from_millis(250);
                        }
                        let tel = engine.telemetry();
                        if last_telemetry.as_ref() != Some(&tel) {
                            publish_levels(&proxy, &tel, last_telemetry.as_ref());
                            last_telemetry = Some(tel);
                        }
                    } else {
                        next_tel = Instant::now() + Duration::from_millis(150);
                    }
                }

                if window_visible && Instant::now() >= next_app_poll {
                    next_app_poll = Instant::now() + Duration::from_secs(4);
                    let p_bg = proxy.clone();
                    let cache = Arc::clone(&sources);
                    thread::spawn(move || {
                        let _com = ComGuard::init();
                        emit_sources(&p_bg, &cache, false);
                    });
                }

                thread::sleep(Duration::from_millis(10));
            }

            engine.shutdown();
            let _ = midi_handle.join();
        })
        .expect("spawn engine worker")
}

fn apply_window_icon(hwnd_raw: isize) {
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let inst: HINSTANCE = hinst.into();
        let res_id = PCWSTR(1 as *const u16);
        let hwnd = HWND(hwnd_raw as *mut _);
        if let Ok(big) = LoadImageW(inst, res_id, IMAGE_ICON, 0, 0, LR_DEFAULTSIZE | LR_SHARED) {
            SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(big.0 as isize));
        }
        if let Ok(small) = LoadImageW(inst, res_id, IMAGE_ICON, 16, 16, LR_SHARED) {
            SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(small.0 as isize));
        }
    }
}
