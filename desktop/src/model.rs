mod control;
mod midi;
mod panels;
use super::{engine::EngineTelemetry, EchoConfig, EngineCmd as Cmd, MidiShared};
const FG: u32 = 0xf5f6fb;
const ORANGE: u32 = 0xff8966;
const MINT: u32 = 0x65dec0;
const DIM: u32 = 0xa7afc1;
const RED: u32 = 0xff6879;
use serde_json::{json, Value as V};
use std::collections::{HashMap, HashSet};
use std::sync::{mpsc::Sender, Arc, Mutex};
#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    Mixer,
    Sources,
    Audio,
    Midi,
    Echo,
    Dsp,
    Plugins,
    Apps,
}
#[derive(Clone)]
enum Act {
    Go(Page),
    Select(usize, Page),
    Set(String, V),
    Edit(String),
    Choose(String, Vec<(String, V)>),
    Slide(String, f64, f64, f64),

    Button(usize, usize),
    Assign(String, Option<usize>),
    Device(V),
    EchoApp(String),
    Learn,
    ArmClear,
    Reset,
    Unbind(String),
    Toggle(&'static str),
    Remove(usize),
    Vst(&'static str, String),
    Command(&'static str),
    Confirm(String, Box<Act>),
    Back,

    Nop,
}
use Act::*;
struct Row(String, String, Act, u32);
struct Editor {
    path: String,
    text: String,
}
pub struct Ui {
    tx: Sender<Cmd>,
    midi: Arc<Mutex<MidiShared>>,
    echo: Arc<Mutex<EchoConfig>>,
    cfg: V,
    drivers: V,
    plugins: V,
    vst_scan: V,
    sources: V,
    echo_info: V,
    ports: V,
    active: String,
    levels: EngineTelemetry,
    page: Page,
    selected: usize,
    dsp_master: Option<u8>,
    sources_tab: u8,
    apps_filter: u8,
    echo_filter: u8,

    choices: Option<(String, Vec<(String, V)>)>,
    edit: Option<Editor>,
    confirm: Option<(String, Act)>,
    status: String,
    actions: Vec<Act>,
    learn: bool,
    armed: Option<(usize, usize)>,
    relative: bool,
    series: bool,
    momentary: bool,
    paused: bool,
    prev: HashMap<String, f64>,
    seen: HashSet<String>,
    daw: bool,

    full_dirty: bool,
    status_dirty: bool,
    slider_deltas: HashMap<String, f64>,
    sent_icons: HashSet<String>,
    pending_icons: HashMap<String, String>,
}
fn txt(v: &V) -> &str {
    v.as_str().unwrap_or("")
}
fn flag(v: &V) -> bool {
    v.as_bool().unwrap_or(false)
}
fn num(v: &V) -> f64 {
    v.as_f64().unwrap_or(0.)
}
fn list(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn sid(i: usize) -> String {
    if i == 0 {
        "mic".into()
    } else {
        format!("ch{}", i - 1)
    }
}
fn path(i: usize) -> String {
    if i == 0 {
        "/mic".into()
    } else {
        format!("/channels/{}", i - 1)
    }
}
fn strip(c: &V, i: usize) -> &V {
    if i == 0 {
        &c["mic"]
    } else {
        &c["channels"][i - 1]
    }
}
// A lane can be silent without being disconnected. Keep this derived state
// out of saved profiles and use the same gains as the audio thread.
fn mic_fx_blocked(obj: &V) -> bool {
    flag(&obj["strip_muted"]) || crate::engine::mic_fx_fader_off(
        num(&obj["personal_level"]) as f32,
        num(&obj["stream_level"]) as f32,
        flag(&obj["linked"]),
    )
}

fn muted_lanes(obj: &V) -> [bool; 2] {
    let gains = crate::engine::StripGains::new(
        flag(&obj["strip_muted"]),
        num(&obj["personal_level"]) as f32,
        num(&obj["stream_level"]) as f32,
        [!flag(&obj["personal_muted"]), !flag(&obj["stream_muted"]), flag(&obj["music_send"])],
    );
    [gains.personal == 0., gains.stream == 0. && gains.music == 0.]
}
fn on(b: bool) -> &'static str {
    if b {
        "Вкл"
    } else {
        "Выкл"
    }
}

impl Ui {
    pub fn new(
        tx: Sender<Cmd>,
        midi: Arc<Mutex<MidiShared>>,
        echo: Arc<Mutex<EchoConfig>>,
    ) -> Self {
        Self {
            tx,
            midi,
            echo,
            cfg: V::Null,
            drivers: V::Null,
            plugins: V::Null,
            vst_scan: json!({"scanning": false, "done": 0, "total": 0, "current": ""}),
            sources: V::Null,
            echo_info: V::Null,
            ports: V::Null,
            active: String::new(),
            levels: Default::default(),
            page: Page::Mixer,
            selected: 0,
            dsp_master: None,
            sources_tab: 0,
            apps_filter: 0,
            echo_filter: 0,

            choices: Option::None,
            edit: Option::None,
            confirm: Option::None,
            status: "Запуск аудиодвижка…".into(),
            actions: vec![],
            learn: false,
            armed: Option::None,
            relative: false,
            series: false,
            momentary: true,
            paused: false,
            prev: HashMap::new(),
            seen: HashSet::new(),
            daw: false,

            full_dirty: true,
            status_dirty: false,
            slider_deltas: HashMap::new(),
            sent_icons: HashSet::new(),
            pending_icons: HashMap::new(),
        }
    }
    fn count(&self) -> usize {
        num(&self.cfg["visible_count"]) as usize
    }
    fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
    fn demand(&self) {
        self.send(Cmd::MeterDemand(
            matches!(self.page, Page::Mixer | Page::Dsp) && !self.paused,
        ));
    }
    pub fn take_pending_icons(&mut self) -> HashMap<String, String> {
        std::mem::take(&mut self.pending_icons)
    }
    pub fn take_dirty(&mut self) -> (bool, HashMap<String, f64>, Option<String>) {
        let full = self.full_dirty;
        self.full_dirty = false;
        let sliders = std::mem::take(&mut self.slider_deltas);
        let status = if self.status_dirty {
            self.status_dirty = false;
            Some(self.status.clone())
        } else {
            None
        };
        (full, sliders, status)
    }
    pub fn packet(&mut self, mut p: V) -> bool {
        let mut changed = false;
        if let Some(msg) = p["warning"].as_str() {
            self.status = msg.into();
            self.status_dirty = true;
        }
        if let Some(obj) = p["sona"].as_object_mut() {
            self.cfg = obj.remove("config").unwrap_or_default();
            // Legacy profiles could have two conflicting switches for Personal.
            // Preserve the actual monitoring state until the user toggles it.
            if self.cfg["mic"].is_object() {
                let mic = &mut self.cfg["mic"];
                let enabled = flag(&mic["direct_monitor"]) && !flag(&mic["personal_muted"]);
                mic["direct_monitor"] = json!(enabled);
                mic["personal_muted"] = json!(!enabled);
            }
            self.drivers = obj.remove("asioDrivers").unwrap_or_default();
            self.plugins = obj.remove("vst3Catalog").unwrap_or_default();
            self.selected = self.selected.min(self.count());
            if self.cfg["echo"].is_object() {
                let e = &self.cfg["echo"];
                let mut state = self.echo.lock().unwrap();
                if let Some(t) = e["target"].as_str() {
                    state.target = t.into()
                }
                if let Some(a) = e["apps"].as_array() {
                    state.apps = a.iter().map(|x| txt(x).into()).collect()
                }
                state.strict = e["strict"].as_bool().unwrap_or(true);
            }
            if self.status.starts_with("Запуск") {
                self.status = "Готово".into();
                self.status_dirty = true;
            }
            self.feedback(true);
            changed = true;
        }
        if p["vst3Catalog"].is_array() {
            self.plugins = p["vst3Catalog"].take();
            if matches!(self.page, Page::Plugins | Page::Dsp) {
                changed = true;
            }
        }
        if p["vst3Scan"].is_object() {
            self.vst_scan = p["vst3Scan"].take();
            if matches!(self.page, Page::Plugins | Page::Dsp) {
                changed = true;
            }
        }
        if p["sources"].is_object() {
            let mut src = p["sources"].take();
            if let Some(apps) = src["apps"].as_array_mut() {
                for a in apps.iter_mut() {
                    let exe = txt(&a["exe"]).to_lowercase();
                    let ico = txt(&a["icon_url"]);
                    if !exe.is_empty() && !ico.is_empty() && self.sent_icons.insert(exe.clone()) {
                        self.pending_icons.insert(exe, ico.to_string());
                    }
                    // Strip icon_url from stored sources so subsequent views stay small
                    if let Some(obj) = a.as_object_mut() {
                        obj.remove("icon_url");
                    }
                }
            }
            self.sources = src;
            if matches!(
                self.page,
                Page::Mixer | Page::Sources | Page::Apps | Page::Audio | Page::Echo
            ) {
                changed = true;
            }
        }
        if p["ports"].is_array() {
            let active = txt(&p["active"]);
            if active != self.active || self.ports != p["ports"] || !p["warning"].is_null() {
                if active != self.active {
                    self.prev.clear();
                    self.daw = false;
                }
                self.active = active.into();
                self.ports = p["ports"].take();
                changed = true;
            }
        }
        if p["echo"].is_object() && self.echo_info != p["echo"] {
            self.echo_info = p["echo"].take();
            if self.page == Page::Echo {
                changed = true;
            }
        }
        if p["midi"].is_array() && !self.cfg.is_null() {
            let need_full = self.incoming(txt(&p["midi"][0]), num(&p["midi"][1]));
            if need_full {
                changed = true;
            }
        }
        if changed {
            self.full_dirty = true;
        }
        changed
    }
}

impl Ui {
    pub fn update_levels(&mut self, levels: EngineTelemetry) -> bool {
        let changed = self.levels.asio != levels.asio
            || self.levels.sample_rate != levels.sample_rate
            || self.levels.outputs != levels.outputs;
        self.levels = levels;
        if changed {
            self.full_dirty = true;
        }
        changed
    }
    fn dsp_prefix(&self) -> String {
        match self.dsp_master {
            Some(0) => "/master/personal_dsp".into(),
            Some(1) => "/master/stream_dsp".into(),
            Some(2) => "/master/music_dsp".into(),
            _ => format!("{}/dsp", path(self.selected)),
        }
    }
    fn dsp_target_id(&self) -> String {
        match self.dsp_master {
            Some(0) => "personal".into(),
            Some(1) => "stream".into(),
            Some(2) => "music".into(),
            _ => sid(self.selected),
        }
    }
    fn dsp_target_name(&self) -> String {
        match self.dsp_master {
            Some(0) => "Personal".into(),
            Some(1) => "Stream".into(),
            Some(2) => "Music Mix".into(),
            _ => txt(&strip(&self.cfg, self.selected)["name"]).into(),
        }
    }
    fn active_dsp_count_params(dsp: &V) -> usize {
        if flag(&dsp["bypass_all"]) {
            return 0;
        }
        Self::dsp_slots(dsp)
    }
    fn dsp_slots(dsp: &V) -> usize {
        ["gate", "limit", "hpf", "comp", "deess", "eq"]
            .iter()
            .filter(|k| flag(&dsp[format!("{k}_enabled")]))
            .count()
    }
    fn active_dsp_tags_params(dsp: &V) -> Vec<&'static str> {
        if flag(&dsp["bypass_all"]) {
            return vec![];
        }
        let mut tags = Vec::new();
        for (k, tag) in [
            ("hpf_enabled", "HPF"),
            ("gate_enabled", "GATE"),
            ("eq_enabled", "EQ"),
            ("deess_enabled", "DE-ESS"),
            ("comp_enabled", "COMP"),
            ("limit_enabled", "LIM"),
        ] {
            if flag(&dsp[k]) {
                tags.push(tag);
            }
        }
        tags
    }
    fn active_dsp_count(obj: &V) -> usize {
        Self::active_dsp_count_params(&obj["dsp"])
    }
    fn rich_apps_json(&self) -> Vec<V> {
        // exe -> (display_name, has_audio, active, running)
        let mut by_exe: HashMap<String, (String, bool, bool, bool)> = HashMap::new();
        for a in list(&self.sources["apps"]) {
            let exe = txt(&a["exe"]).to_lowercase();
            if exe.is_empty() {
                continue;
            }
            by_exe.insert(
                exe,
                (
                    txt(&a["display_name"]).to_string(),
                    flag(&a["has_audio"]),
                    flag(&a["active"]),
                    true,
                ),
            );
        }
        let mut assigned_map: HashMap<String, usize> = HashMap::new();
        for i in 1..=self.count() {
            for app in list(&strip(&self.cfg, i)["apps"]) {
                let exe = txt(app).to_lowercase();
                if !exe.is_empty() {
                    assigned_map.entry(exe.clone()).or_insert(i - 1);
                    by_exe.entry(exe.clone()).or_insert_with(|| {
                        let nice = exe.trim_end_matches(".exe").to_string();
                        (nice, false, false, false)
                    });
                }
            }
        }
        let mut items: Vec<(String, String, bool, bool, bool, Option<usize>)> = by_exe
            .into_iter()
            .map(|(exe, (name, has_audio, active, running))| {
                let ch = assigned_map.get(&exe).copied();
                (exe, name, has_audio, active, running, ch)
            })
            .collect();
        items.sort_by(|a, b| {
            b.3.cmp(&a.3)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| b.4.cmp(&a.4))
                .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
        });
        items
            .into_iter()
            .map(|(exe, name, has_audio, active, running, ch)| {
                let ch_name = ch
                    .map(|idx| txt(&strip(&self.cfg, idx + 1)["name"]).to_string())
                    .unwrap_or_default();
                json!({
                    "exe": exe,
                    "name": name,
                    "has_audio": has_audio,
                    "active": active,
                    "running": running,
                    "channel": ch.map(|c| c as i64).unwrap_or(-1),
                    "channel_name": ch_name,
                })
            })
            .collect()
    }
    fn channel_names(&self) -> Vec<String> {
        (1..=self.count())
            .map(|i| txt(&strip(&self.cfg, i)["name"]).to_string())
            .collect()
    }
    pub fn view(&mut self) -> V {
        if self.cfg.is_null() {
            return json!({"status":self.status});
        }
        let (title, rows) = self.panel();
        self.actions.clear();
        let mut entries = vec![];
        for Row(label, text, act, color) in rows {
            let mut entry =
                json!({"name":label,"value":text,"colour":color,"group":matches!(act,Nop)});
            if let Slide(p, min, max, step) = &act {
                entry["slider"] = json!([
                    min,
                    max,
                    step,
                    self.cfg.pointer(p).map(num).unwrap_or_default()
                ]);
            }
            self.actions.push(act);
            entries.push(entry);
        }
        let running_map: HashMap<String, (String, bool)> = list(&self.sources["apps"])
            .iter()
            .filter_map(|a| {
                let exe = txt(&a["exe"]).to_lowercase();
                if exe.is_empty() {
                    None
                } else {
                    Some((exe, (txt(&a["display_name"]).to_string(), flag(&a["active"]))))
                }
            })
            .collect();
        let mut strips = vec![];
        for i in 0..=self.count() {
            let obj = strip(&self.cfg, i);
            let all_assigned: Vec<String> = list(&obj["apps"])
                .iter()
                .map(|a| txt(a).to_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            let running_apps: Vec<V> = all_assigned
                .iter()
                .filter_map(|exe| {
                    running_map.get(exe).map(|(disp, active)| {
                        json!({"exe": exe, "name": disp, "active": active})
                    })
                })
                .collect();
            let live_app_exes: Vec<String> = running_apps
                .iter()
                .map(|a| txt(&a["exe"]).to_string())
                .collect();
            let source = if i == 0 {
                txt(&obj["source_mode"]).to_uppercase()
            } else if flag(&obj["system_catchall"]) {
                "Системный звук".into()
            } else if !txt(&obj["virtual_cable_id"]).is_empty() {
                "Кабель".into()
            } else if let Some(app) = running_apps.first() {
                let n = running_apps.len();
                let name = txt(&app["name"]);
                if n > 1 {
                    format!("{name} +{}", n - 1)
                } else {
                    name.into()
                }
            } else if !all_assigned.is_empty() {
                "Нет активных".into()
            } else if let Some(d) = list(&obj["devices"]).first() {
                txt(&d["name"]).into()
            } else {
                "+ Источник".into()
            };
            let count = Self::active_dsp_count(obj);
            let mut ch = json!({
                "gain": obj["dsp"]["gain_db"],
                "dspCount": count,
                "dspSlots": Self::dsp_slots(&obj["dsp"]),
                "bypassAll": flag(&obj["dsp"]["bypass_all"]),
                "phaseInvert": flag(&obj["dsp"]["phase_invert"]),
                "direct": obj["direct_monitor"],
                "mutedLanes": muted_lanes(obj),
                "stripMuted": flag(&obj["strip_muted"]),
                "micFxBlocked": i == 0 && mic_fx_blocked(obj),
                "wet": obj["monitor_fx"],
                "hpf": obj["dsp"]["hpf_enabled"],
                "key": sid(i),
                "source": source,
                "sourceMode": txt(&obj["source_mode"]),
                "apps": live_app_exes,
                "runningApps": running_apps,
                "assignedApps": all_assigned,
                "assignedAppsCount": all_assigned.len(),
                "systemCatchall": flag(&obj["system_catchall"]),
                "virtualCableId": txt(&obj["virtual_cable_id"]),
                "plugins": list(&obj["vst3"]).len(),
                "mono": obj["dsp"]["mono"]
            });
            for k in [
                "name",
                "personal_level",
                "stream_level",
                "linked",
                "solo",
                "music_send",
                "personal_muted",
                "stream_muted",
            ] {
                ch[k] = obj[k].clone()
            }
            strips.push(ch);
        }
        let a = &self.levels.asio;
        let m = &self.cfg["master"];
        let names: Vec<String> = [
            "personal_wasapi_a",
            "stream_output_device",
            "music_output_device",
            "mic_fx_output_device",
        ]
        .iter()
        .enumerate()
        .map(|(i, k)| {
            if i == 0 && m["active_monitor"] == 0 && m["personal_output_mode"] == "asio" {
                return if a.driver.is_empty() { "ASIO".into() } else { a.driver.clone() };
            }
            let key = if i == 0 && m["active_monitor"] == 1 {
                "personal_wasapi_b"
            } else {
                *k
            };
            list(&self.sources["devices"])
                .iter()
                .find(|d| d["id"] == m[key])
                .map(|d| txt(&d["name"]).to_string())
                .unwrap_or_else(|| "Не назначено".into())
        })
        .collect();

        let live_apps = list(&self.sources["apps"])
            .iter()
            .filter(|a| flag(&a["active"]))
            .count();
        let bindings_count = self.cfg["bindings"]
            .as_object()
            .map(|o| o.len())
            .unwrap_or(0);
        let personal_fx_cnt = Self::active_dsp_count_params(&self.cfg["master"]["personal_dsp"]);
        let stream_fx_cnt = Self::active_dsp_count_params(&self.cfg["master"]["stream_dsp"]);
        let music_fx_cnt = Self::active_dsp_count_params(&self.cfg["master"]["music_dsp"]);
        let personal_fx_tags = Self::active_dsp_tags_params(&self.cfg["master"]["personal_dsp"]);
        let stream_fx_tags = Self::active_dsp_tags_params(&self.cfg["master"]["stream_dsp"]);
        let music_fx_tags = Self::active_dsp_tags_params(&self.cfg["master"]["music_dsp"]);

        let mut out = json!({
            "outputs": names,
            "strips": strips,
            "master": self.cfg["master"],
            "personalFxCount": personal_fx_cnt,
            "streamFxCount": stream_fx_cnt,
            "musicFxCount": music_fx_cnt,
            "personalFxTags": personal_fx_tags,
            "streamFxTags": stream_fx_tags,
            "musicFxTags": music_fx_tags,
            "liveApps": live_apps,
            "bindingsCount": bindings_count,
            "title": title,
            "rows": entries,
            "choices": self.choices.is_some(),
            "page": format!("{:?}", self.page),
            "status": self.status,
            "port": self.active,
            "learn": self.learn,
            "armed": self.armed,
            "series": self.series,
            "relative": self.relative,
            "paused": self.paused,
            "edit": self.edit.as_ref().map(|e| &e.text),
            "confirm": self.confirm.as_ref().map(|e| &e.0),
            "rate": self.levels.sample_rate,
            "asio": a.running,
            "latency": a.roundtrip_ms,
            "error": a.error,
        });

        if self.choices.is_none() {
            match self.page {
                Page::Dsp => {
                    let dsp_p = self.dsp_prefix();
                    let params = self.cfg.pointer(&dsp_p).cloned().unwrap_or_default();
                    let is_master = self.dsp_master.is_some();
                    let obj = strip(&self.cfg, self.selected);
                    let vst_loaded = if is_master {
                        json!([])
                    } else {
                        obj["vst3"].clone()
                    };
                    let vst_count = list(&vst_loaded).len();
                    out["dspView"] = json!({
                        "target": self.dsp_target_id(),
                        "name": self.dsp_target_name(),
                        "params": params,
                        "isMaster": is_master,
                        "vstCount": vst_count,
                        "dspCount": Self::active_dsp_count_params(&params),
                        "vstLoaded": vst_loaded,
                        "vstCatalog": if is_master { json!([]) } else { self.plugins.clone() },
                        "vstPaths": if is_master { json!([]) } else { self.cfg["vst3_paths"].clone() },
                        "vstScan": self.vst_scan,
                    });
                }
                Page::Plugins => {
                    let obj = strip(&self.cfg, self.selected);
                    out["vstView"] = json!({
                        "target": sid(self.selected),
                        "name": txt(&obj["name"]),
                        "dspCount": Self::active_dsp_count(obj),
                        "loaded": obj["vst3"],
                        "params": obj["dsp"],
                        "paths": self.cfg["vst3_paths"],
                        "catalog": self.plugins,
                        "scan": self.vst_scan,
                    });
                }
                Page::Sources => {
                    let obj = strip(&self.cfg, self.selected);
                    let mut devices = list(&self.sources["devices"]).to_vec();
                    for d in list(&obj["devices"]) {
                        if !devices.iter().any(|e| e["id"] == d["id"]) {
                            devices.push(d.clone());
                        }
                    }
                    let assigned_devs: Vec<V> = list(&obj["devices"]).to_vec();
                    let apps = self.rich_apps_json();
                    let assigned_apps: Vec<V> = list(&obj["apps"])
                        .iter()
                        .map(|a| {
                            let exe = txt(a).to_lowercase();
                            let disp = apps
                                .iter()
                                .find(|x| txt(&x["exe"]) == exe)
                                .map(|x| txt(&x["name"]).to_string())
                                .unwrap_or_else(|| exe.trim_end_matches(".exe").to_string());
                            json!({"exe": exe, "name": disp})
                        })
                        .collect();
                    out["srcView"] = json!({
                        "index": self.selected,
                        "name": txt(&obj["name"]),
                        "canRemove": self.count() > 1 && self.selected > 0,
                        "tab": self.sources_tab,
                        "systemCatchall": flag(&obj["system_catchall"]),
                        "virtualCableId": txt(&obj["virtual_cable_id"]),
                        "assignedApps": assigned_apps,
                        "assignedDevices": assigned_devs,
                        "apps": apps,
                        "devices": devices,
                    });
                }
                Page::Apps => {
                    out["appsView"] = json!({
                        "filter": self.apps_filter,
                        "channels": self.channel_names(),
                        "apps": self.rich_apps_json(),
                    });
                }
                Page::Midi => {
                    let mut bindings = Vec::new();
                    if let Some(map) = self.cfg["bindings"].as_object() {
                        let ctrl_names = [
                            "Stream / Music",
                            "Personal",
                            "Mute",
                            "Solo",
                            "Mute Stream",
                            "Mute Personal",
                            "Music",
                        ];
                        for (k, v) in map {
                            if let Some((ci, ct)) = control::binding_slot(txt(&v["slot"])) {
                                let ch_name = if ci <= self.count() {
                                    txt(&strip(&self.cfg, ci)["name"]).to_string()
                                } else {
                                    format!("Канал {ci}")
                                };
                                bindings.push(json!({
                                    "key": k,
                                    "channelIdx": ci,
                                    "channelName": ch_name,
                                    "controlIdx": ct,
                                    "controlName": ctrl_names.get(ct).copied().unwrap_or("?"),
                                    "relative": flag(&v["relative"]),
                                    "momentary": v["momentary"].as_bool().unwrap_or(k.starts_with("Note")),
                                }));
                            }
                        }
                    }
                    bindings.sort_by(|a, b| {
                        let ac = a["channelIdx"].as_u64().unwrap_or(99);
                        let bc = b["channelIdx"].as_u64().unwrap_or(99);
                        ac.cmp(&bc).then_with(|| txt(&a["key"]).cmp(txt(&b["key"])))
                    });
                    let port_cfg = txt(&self.cfg["port"]).to_string();
                    out["midiView"] = json!({
                        "portConfig": port_cfg,
                        "activePort": self.active,
                        "ports": self.ports,
                        "series": self.series,
                        "relative": self.relative,
                        "momentary": self.momentary,
                        "bindings": bindings,
                    });
                }
                Page::Echo => {
                    let e = self.echo.lock().unwrap().clone();
                    let target_name = self.echo_info["devices"]
                        .as_object()
                        .and_then(|o| o.get(&e.target))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let mut by_exe: HashMap<String, (String, bool, bool, bool)> = HashMap::new();
                    for a in list(&self.sources["apps"]) {
                        let exe = txt(&a["exe"]).to_lowercase();
                        if !exe.is_empty() {
                            by_exe.insert(
                                exe,
                                (
                                    txt(&a["display_name"]).to_string(),
                                    flag(&a["has_audio"]),
                                    flag(&a["active"]),
                                    true,
                                ),
                            );
                        }
                    }
                    for prot in &e.apps {
                        let exe = prot.to_lowercase();
                        if !exe.is_empty() {
                            by_exe.entry(exe.clone()).or_insert_with(|| {
                                let nice = exe.trim_end_matches(".exe").to_string();
                                (nice, false, false, false)
                            });
                        }
                    }
                    let prot_set: HashSet<String> =
                        e.apps.iter().map(|s| s.to_lowercase()).collect();
                    let mut echo_apps: Vec<(String, String, bool, bool, bool, bool)> = by_exe
                        .into_iter()
                        .map(|(exe, (name, has_audio, active, running))| {
                            let is_prot = prot_set.contains(&exe);
                            (exe, name, has_audio, active, running, is_prot)
                        })
                        .collect();
                    echo_apps.sort_by(|a, b| {
                        b.5.cmp(&a.5)
                            .then_with(|| b.3.cmp(&a.3))
                            .then_with(|| b.2.cmp(&a.2))
                            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
                    });
                    let apps_json: Vec<V> = echo_apps
                        .into_iter()
                        .map(|(exe, name, has_audio, active, running, is_prot)| {
                            json!({
                                "exe": exe,
                                "name": name,
                                "has_audio": has_audio,
                                "active": active,
                                "running": running,
                                "protected": is_prot,
                            })
                        })
                        .collect();
                    out["echoView"] = json!({
                        "enabled": e.enabled,
                        "strict": e.strict,
                        "target": e.target,
                        "targetName": target_name,
                        "ownedCount": self.echo_info["count"].as_u64().unwrap_or(0),
                        "error": self.echo_info["error"],
                        "sessions": self.echo_info["rows"],
                        "filter": self.echo_filter,
                        "apps": apps_json,
                    });
                }
                _ => {}
            }
        }

        out
    }
    pub fn input(&mut self, v: V) {
        if self.cfg.is_null() {
            return;
        }
        let cmd = txt(&v["cmd"]);
        let i = v["i"].as_i64().unwrap_or(0);
        let iu = i.max(0) as usize;
        let t = v["t"].as_u64().unwrap_or(0) as usize;
        let value = num(&v["v"]);
        let s_arg = txt(&v["s"]).to_string();
        let k_arg = txt(&v["k"]).to_string();

        if self.edit.is_some() || self.confirm.is_some() {
            match cmd {
                "back" => {
                    self.act(Back);
                    self.full_dirty = true;
                }
                "accept" => {
                    if let Some(e) = &mut self.edit {
                        e.text = txt(&v["text"]).to_string()
                    }
                    self.act(Command("accept"));
                    self.full_dirty = true;
                }
                _ => {}
            }
            return;
        }

        // Fast slider-only commands (NO full view rebuild!)
        match cmd {
            "fader" if t < 2 => {
                if iu > self.count() {
                    return;
                }
                if self.learn {
                    self.arm(iu, 1 - t);
                    self.full_dirty = true;
                } else {
                    self.set_level(iu, t, value);
                }
                return;
            }
            "gain" => {
                let next = (value * 2.0).round() / 2.0;
                let clamped = next.clamp(-24., 36.);
                self.write("/mic/dsp/gain_db", json!(clamped));
                self.slider_deltas.insert("gain".into(), clamped);
                return;
            }
            "bus" if t < 4 => {
                let k = ["personal", "stream", "music", "mic_fx"][t];
                let clamped = value.round().clamp(0., 100.);
                self.full_dirty |= (num(&self.cfg["master"][format!("{k}_level")]) <= 0.001)
                    != (clamped == 0.);
                self.write(&format!("/master/{k}_level"), json!(clamped / 100.));
                self.slider_deltas.insert(format!("bus:{t}"), clamped);
                return;
            }
            "dsp_slide" if !k_arg.is_empty() => {
                let p = format!("{}/{k_arg}", self.dsp_prefix());
                self.write(&p, json!(value));
                self.slider_deltas.insert(format!("dsp:{k_arg}"), value);
                return;
            }
            "dsp_xy" if !k_arg.is_empty() => {
                let k2 = txt(&v["k2"]).to_string();
                let v2 = num(&v["v2"]);
                let p1 = format!("{}/{k_arg}", self.dsp_prefix());
                self.write(&p1, json!(value));
                self.slider_deltas.insert(format!("dsp:{k_arg}"), value);
                if !k2.is_empty() {
                    let p2 = format!("{}/{k2}", self.dsp_prefix());
                    self.write(&p2, json!(v2));
                    self.slider_deltas.insert(format!("dsp:{k2}"), v2);
                }
                return;
            }
            "row" => {
                if let Some(a) = self.actions.get(iu).cloned() {
                    if let Slide(p, lo, hi, step) = a {
                        let next = ((value / step).round() * step).clamp(lo, hi);
                        self.write(&p, json!(next));
                        self.slider_deltas.insert(format!("row:{iu}"), next);
                    } else {
                        self.act(a);
                        self.full_dirty = true;
                    }
                }
                return;
            }
            _ => {}
        }

        // Structured panel commands (require full view refresh)
        match cmd {
            "master_fx" if t <= 2 => {
                self.dsp_master = Some(t as u8);
                self.act(Go(Page::Dsp));
                self.full_dirty = true;
                return;
            }
            "phase" => {
                let cur = flag(&self.cfg["mic"]["dsp"]["phase_invert"]);
                self.write("/mic/dsp/phase_invert", json!(!cur));
                self.full_dirty = true;
                return;
            }
            "rm_strip" => {
                if iu > 0 && iu <= self.count() && self.count() > 1 {
                    self.act(Confirm(
                        "Удалить канал и сдвинуть остальные полосы?".into(),
                        Box::new(Remove(iu)),
                    ));
                    self.full_dirty = true;
                }
                return;
            }
            "mic_fx_btn" => {
                if !flag(&self.cfg["master"]["mic_fx_enabled"]) {
                    self.act(Go(Page::Audio));
                } else {
                    let cur = flag(&self.cfg["master"]["mic_fx_muted"]);
                    self.write("/master/mic_fx_muted", json!(!cur));
                }
                self.full_dirty = true;
                return;
            }
            "dsp_toggle" if !k_arg.is_empty() => {
                let p = format!("{}/{k_arg}", self.dsp_prefix());
                let cur = self.cfg.pointer(&p).is_some_and(flag);
                self.write(&p, json!(!cur));
                self.full_dirty = true;
                return;
            }
            "fx_move" if matches!(self.page, Page::Dsp | Page::Plugins) => {
                let path = format!("{}/fx_order", self.dsp_prefix());
                let Some(mut order) = self.cfg.pointer(&path).and_then(V::as_array).cloned() else {
                    return;
                };
                let Some(from) = order.iter().position(|k| k == &s_arg) else { return };
                let Some(to) = order.iter().position(|k| k == &k_arg) else { return };
                if from != to {
                    let slot = order.remove(from);
                    order.insert(to, slot);
                    self.write(&path, V::Array(order));
                    self.full_dirty = true;
                }
                return;
            }
            "dsp_reset" => {
                let p = self.dsp_prefix();
                let mut defaults = json!(crate::dsp::DspParams::default());
                defaults["fx_order"] = self.cfg.pointer(&p).unwrap()["fx_order"].clone();
                self.act(Confirm(
                    "Сбросить обработку канала?".into(),
                    Box::new(Set(p, defaults)),
                ));
                self.full_dirty = true;
                return;
            }
            "vst_open" => {
                self.act(Vst("open", s_arg));
                return;
            }
            "vst_toggle" => {
                self.act(Vst("toggle", s_arg));
                self.full_dirty = true;
                return;
            }
            "vst_remove" => {
                self.act(Vst("remove", s_arg));
                self.full_dirty = true;
                return;
            }
            "vst_add" => {
                self.act(Vst("add", s_arg));
                self.full_dirty = true;
                return;
            }
            "vst_scan" => {
                self.act(Command("vst"));
                return;
            }
            "vst_rescan" => {
                self.act(Command("rescan"));
                return;
            }
            "vst_folder" => {
                self.act(Command("folder"));
                return;
            }
            "vst_add_path" => {
                self.act(Edit("@folder".into()));
                self.full_dirty = true;
                return;
            }
            "vst_rm_path" => {
                let mut paths = list(&self.cfg["vst3_paths"]).to_vec();
                if iu < paths.len() {
                    paths.remove(iu);
                    self.write("/vst3_paths", json!(paths));
                    self.full_dirty = true;
                }
                return;
            }
            "src_tab" => {
                self.sources_tab = (iu as u8).min(2);
                self.full_dirty = true;
                return;
            }
            "apps_filter" => {
                self.apps_filter = (iu as u8).min(2);
                self.full_dirty = true;
                return;
            }
            "src_rename" => {
                self.act(Edit(format!("{}/name", path(self.selected))));
                self.full_dirty = true;
                return;
            }
            "src_clear" => {
                self.act(Confirm(
                    "Очистить все источники канала?".into(),
                    Box::new(Command("clear")),
                ));
                self.full_dirty = true;
                return;
            }
            "src_remove" => {
                if self.selected > 0 && self.count() > 1 {
                    self.act(Confirm(
                        "Удалить канал и сдвинуть остальные полосы?".into(),
                        Box::new(Remove(self.selected)),
                    ));
                    self.full_dirty = true;
                }
                return;
            }
            "src_catchall" => {
                let p = format!("{}/system_catchall", path(self.selected));
                let cur = self.cfg.pointer(&p).is_some_and(flag);
                self.write(&p, json!(!cur));
                self.full_dirty = true;
                return;
            }
            "src_cable" => {
                let p = format!("{}/virtual_cable_id", path(self.selected));
                let cur = self.cfg.pointer(&p).map(txt).unwrap_or("");
                let next = if cur == s_arg { "" } else { &s_arg };
                self.write(&p, json!(next));
                self.full_dirty = true;
                return;
            }
            "src_dev" => {
                let obj = strip(&self.cfg, self.selected);
                let found = list(&self.sources["devices"])
                    .iter()
                    .chain(list(&obj["devices"]).iter())
                    .find(|d| txt(&d["id"]) == s_arg)
                    .cloned();
                if let Some(dev) = found {
                    self.act(Device(dev));
                    self.full_dirty = true;
                }
                return;
            }
            "toggle_app" => {
                if self.selected > 0 {
                    let ch_idx = self.selected - 1;
                    let already = list(&strip(&self.cfg, self.selected)["apps"])
                        .iter()
                        .any(|a| txt(a).eq_ignore_ascii_case(&s_arg));
                    self.act(Assign(s_arg, if already { None } else { Some(ch_idx) }));
                    self.full_dirty = true;
                }
                return;
            }
            "assign_app" => {
                let target = if i < 0 { None } else { Some(i as usize) };
                self.act(Assign(s_arg, target));
                self.full_dirty = true;
                return;
            }
            "scan_sources" => {
                self.act(Command("scan"));
                return;
            }
            "add_app_manual" => {
                self.act(Edit("@app".into()));
                self.full_dirty = true;
                return;
            }
            "midi_port" => {
                let mut opts = vec![("Автоматически".into(), json!(""))];
                opts.extend(
                    list(&self.ports)
                        .iter()
                        .map(|v| (txt(v).to_string(), v.clone())),
                );
                self.act(Choose("/port".into(), opts));
                self.full_dirty = true;
                return;
            }
            "midi_toggle" => {
                match k_arg.as_str() {
                    "series" => self.act(Toggle("series")),
                    "relative" => self.act(Toggle("relative")),
                    "momentary" => self.act(Toggle("momentary")),
                    _ => return,
                }
                self.full_dirty = true;
                return;
            }
            "midi_move" => {
                self.move_midi_cc(&s_arg, &k_arg);
                return;
            }
            "midi_unbind" if !s_arg.is_empty() => {
                self.act(Unbind(s_arg));
                self.full_dirty = true;
                return;
            }
            "midi_reset" => {
                self.act(Confirm(
                    "Удалить все ваши MIDI-привязки?".into(),
                    Box::new(Reset),
                ));
                self.full_dirty = true;
                return;
            }
            "echo_toggle" => {
                self.act(Toggle("echo"));
                self.full_dirty = true;
                return;
            }
            "echo_strict" => {
                self.act(Toggle("strict"));
                self.full_dirty = true;
                return;
            }
            "echo_target" => {
                let opts = self.echo_info["devices"]
                    .as_object()
                    .map(|o| o.iter().map(|(id, n)| (txt(n).into(), json!(id))).collect())
                    .unwrap_or_default();
                self.act(Choose("@target".into(), opts));
                self.full_dirty = true;
                return;
            }
            "echo_app" if !s_arg.is_empty() => {
                self.act(EchoApp(s_arg));
                self.full_dirty = true;
                return;
            }
            "echo_add_manual" => {
                self.act(Edit("@echo".into()));
                self.full_dirty = true;
                return;
            }
            "echo_filter" => {
                self.echo_filter = (iu as u8).min(1);
                self.full_dirty = true;
                return;
            }
            _ => {}
        }

        if iu > self.count() {
            return;
        }
        let action = match cmd {
            "Mixer" => Go(Page::Mixer),
            "Apps" => Go(Page::Apps),
            "Audio" => Go(Page::Audio),
            "Midi" => Go(Page::Midi),
            "Echo" => Go(Page::Echo),
            "source" => {
                self.dsp_master = None;
                Select(iu, if iu == 0 { Page::Audio } else { Page::Sources })
            }
            "dsp" => {
                self.dsp_master = None;
                Select(iu, Page::Dsp)
            }
            "fx" => {
                self.dsp_master = None;
                Select(iu, Page::Plugins)
            }
            "back" => {
                self.dsp_master = None;
                Back
            }
            "learn" => Learn,
            "strip_rename" => Edit(format!("{}/name", path(iu))),
            "strip_bypass" => Set(
                format!("{}/dsp/bypass_all", path(iu)),
                json!(!flag(&strip(&self.cfg, iu)["dsp"]["bypass_all"])),
            ),
            "unlink" => ArmClear,
            "series" => Toggle("series"),
            "relative" => Toggle("relative"),
            "pause" => Toggle("pause"),
            "add" => Command("add"),
            "unsolo" => Command("unsolo"),
            "direct" => Set(
                "/mic/direct_monitor".into(),
                json!(!flag(&self.cfg["mic"]["direct_monitor"])),
            ),
            "wet" => Set(
                "/mic/monitor_fx".into(),
                json!(!flag(&self.cfg["mic"]["monitor_fx"])),
            ),
            "hpf" => Set(
                "/mic/dsp/hpf_enabled".into(),
                json!(!flag(&self.cfg["mic"]["dsp"]["hpf_enabled"])),
            ),
            "link" => Set(
                format!("{}/linked", path(iu)),
                json!(!flag(&strip(&self.cfg, iu)["linked"])),
            ),
            "mono" => Set(
                format!("{}/dsp/mono", path(iu)),
                json!(!flag(&strip(&self.cfg, iu)["dsp"]["mono"])),
            ),
            "button" if (2..=6).contains(&t) => Button(iu, t),
            "mute" if t < 4 => {
                let k = ["personal", "stream", "music", "mic_fx"][t];
                Set(
                    format!("/master/{k}_muted"),
                    json!(!flag(&self.cfg["master"][format!("{k}_muted")])),
                )
            }
            "ab" => Set(
                "/master/active_monitor".into(),
                json!(if self.cfg["master"]["active_monitor"] == 1 {
                    0
                } else {
                    1
                }),
            ),
            "listen" => Set(
                "/master/monitor_stream".into(),
                json!(!flag(&self.cfg["master"]["monitor_stream"])),
            ),
            _ => return,
        };
        self.act(action);
        self.full_dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> (Ui, std::sync::mpsc::Receiver<Cmd>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut ui = Ui::new(tx, Default::default(), Default::default());
        ui.packet(json!({"sona":{"config":crate::engine::SonaConfig::default(),"asioDrivers":[],"vst3Catalog":[]}}));
        let _ = ui.take_dirty();
        (ui, rx)
    }
    #[test]
    fn fx_moves_are_scoped_to_the_current_chain() {
        let (mut ui, rx) = setup();
        ui.cfg["mic"]["dsp"]["fx_order"] = json!(["hpf_enabled", "limit_enabled", "a", "b"]);
        ui.input(json!({"cmd":"dsp","i":0}));
        ui.input(json!({"cmd":"fx_move","s":"b","k":"hpf_enabled"}));
        let expected = json!(["b", "hpf_enabled", "limit_enabled", "a"]);
        assert_eq!(ui.cfg["mic"]["dsp"]["fx_order"], expected);
        assert!(rx.try_iter().any(|cmd| matches!(cmd, Cmd::Patch(p) if p["mic"]["dsp"]["fx_order"] == expected)));
        ui.input(json!({"cmd":"fx_move","s":"b","k":"missing"}));
        assert!(rx.try_recv().is_err());
        ui.input(json!({"cmd":"fx_move","s":"b","k":"a"}));
        assert_eq!(ui.cfg["mic"]["dsp"]["fx_order"], json!(["hpf_enabled", "limit_enabled", "a", "b"]));
        ui.input(json!({"cmd":"master_fx","t":1}));
        ui.input(json!({"cmd":"fx_move","s":"limit_enabled","k":"hpf_enabled"}));
        assert_eq!(ui.cfg["master"]["stream_dsp"]["fx_order"][0], "limit_enabled");
        assert_eq!(ui.cfg["master"]["personal_dsp"]["fx_order"][0], "hpf_enabled");
    }
    #[test]
    #[ignore = "generates sample states for the offline JUCE renderer"]
    fn preview_fixtures() {
        let (mut ui, _) = setup();
        ui.cfg["visible_count"] = json!(5);
        ui.cfg["bindings"] = json!({
            "CC 1/28":{"slot":"mic:3"}, "CC 1/30":{"slot":"mic:1"},
            "CC 2/20":{"slot":"mic:2"}, "CC 1/31":{"slot":"ch2:1"},
            "CC 1/37":{"slot":"ch2:5"}, "CC 1/41":{"slot":"ch2:0"}
        });
        ui.cfg["mic"]["name"]=json!("Микрофон");
        ui.cfg["mic"]["dsp"]["comp_enabled"]=json!(true);
        ui.cfg["mic"]["dsp"]["gate_enabled"]=json!(true);
        ui.cfg["mic"]["dsp"]["eq_enabled"]=json!(true);
        for (i,name) in ["Система","Браузер","Музыка","Чат","Игры"].iter().enumerate() {
            let ch=&mut ui.cfg["channels"][i];
            ch["name"]=json!(name);
            ch["personal_level"]=json!([0.68,0.46,0.77,0.88,0.66][i]);
            ch["stream_level"]=json!([0.68,0.26,0.56,0.88,0.66][i]);
            ch["music_send"]=json!(i==2);
            ch["stream_muted"]=json!(i==1 || i==2);
        }
        ui.active="SMC-Mixer".into();
        ui.levels.sample_rate=48000;
        let mut out=json!({});
        for (key,cmd,i) in [
            ("mixer","Mixer",0),("midi","Midi",0),("dsp","dsp",0),
            ("source","source",2),("apps","Apps",0),("audio","Audio",0),
            ("echo","Echo",0),("masterfx","master_fx",0)
        ] {
            ui.input(json!({"cmd":cmd,"i":i}));
            out[key]=ui.view();
            ui.input(json!({"cmd":"back"}));
        }
        std::fs::create_dir_all("build").unwrap();
        ui.input(json!({"cmd":"button","i":3,"t":5}));
        ui.input(json!({"cmd":"fader","i":1,"t":0,"v":0}));
        ui.input(json!({"cmd":"fader","i":1,"t":1,"v":0}));
        ui.input(json!({"cmd":"bus","t":1,"v":0}));
        out["routing"] = ui.view();
        std::fs::write("build/preview-fixtures.json",out.to_string()).unwrap();
    }

    #[test]
    fn mixer_actions_apply_to_the_requested_strip() {
        let (mut ui, _) = setup();
        let mic = ui.cfg["mic"]["dsp"]["bypass_all"].clone();
        let old = flag(&strip(&ui.cfg, 2)["dsp"]["bypass_all"]);
        ui.input(json!({"cmd":"strip_bypass","i":2}));
        assert_eq!(strip(&ui.cfg, 2)["dsp"]["bypass_all"], !old);
        assert_eq!(ui.cfg["mic"]["dsp"]["bypass_all"], mic);
        ui.input(json!({"cmd":"strip_rename","i":2}));
        ui.input(json!({"cmd":"accept","text":"Тестовый канал"}));
        let view = ui.view();
        assert_eq!(view["strips"][2]["name"], "Тестовый канал");
        let was = flag(&view["strips"][2]["stream_muted"]);
        ui.input(json!({"cmd":"button","i":2,"t":4}));
        let changed = ui.view();
        assert_eq!(changed["strips"][2]["stream_muted"], !was);
        assert_eq!(changed["strips"][2]["personal_muted"], view["strips"][2]["personal_muted"]);
    }

    #[test]
    fn mic_button_and_midi_send_the_same_strip_mute() {
        let (mut ui, rx) = setup();
        ui.cfg["bindings"] = json!({"Note 1/16":{"slot":"mic:2","momentary":true}});
        ui.input(json!({"cmd":"button","i":0,"t":2}));
        assert_eq!(ui.view()["strips"][0]["stripMuted"], true);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Patch(p))
            if p == json!({"mic":{"strip_muted":true}})));
        assert!(ui.incoming("Note 1/16", 1.0));
        assert_eq!(ui.view()["strips"][0]["stripMuted"], false);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Patch(p))
            if p == json!({"mic":{"strip_muted":false}})));
    }

    #[test]
    fn linked_midi_zero_updates_mic_fx_even_when_monitor_is_off() {
        let (mut ui, _rx) = setup();
        ui.cfg["bindings"] = json!({"CC 1/30":{"slot":"mic:1"}});
        ui.cfg["mic"]["linked"] = json!(true);
        ui.cfg["mic"]["personal_muted"] = json!(true);
        ui.cfg["mic"]["personal_level"] = json!(0.75);
        ui.cfg["mic"]["stream_level"] = json!(0.9);
        ui.incoming("CC 1/30", 0.75);
        let _ = ui.take_dirty();
        ui.incoming("CC 1/30", 0.0);
        assert!(ui.take_dirty().0);
        assert_eq!(ui.view()["strips"][0]["micFxBlocked"], true);
        assert_eq!(ui.cfg["mic"]["strip_muted"], false);
        ui.incoming("CC 1/30", 0.5);
        assert!(ui.take_dirty().0);
        assert_eq!(ui.view()["strips"][0]["micFxBlocked"], false);
    }

    #[test]
    fn mic_monitor_and_matrix_use_one_switch() {
        let (mut ui, rx) = setup();
        let mut cfg = crate::engine::SonaConfig::default();
        cfg.mic.direct_monitor = false;
        ui.packet(json!({"sona":{"config":cfg}}));
        assert_eq!(ui.view()["strips"][0]["mutedLanes"], json!([true, false]));
        assert!(ui.midi.lock().unwrap().leds[24]);
        ui.input(json!({"cmd":"button","i":0,"t":5}));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Patch(p))
            if p == json!({"mic":{"direct_monitor":true,"personal_muted":false}})));
        assert!(!ui.midi.lock().unwrap().leds[24]);
        ui.input(json!({"cmd":"direct"}));
        assert_eq!(ui.view()["strips"][0]["personal_muted"], true);
        assert_eq!(ui.cfg["mic"]["stream_muted"], false);
        ui.write("/mic/direct_monitor", json!(true));
        assert_eq!(ui.view()["strips"][0]["mutedLanes"], json!([false, false]));
    }

    #[test]
    fn music_only_meter_and_led_follow_the_right_fader() {
        let (mut ui, _rx) = setup();
        ui.input(json!({"cmd":"button","i":3,"t":5}));
        assert_eq!(ui.view()["strips"][3]["mutedLanes"], json!([true, false]));
        assert!(!ui.midi.lock().unwrap().leds[3]);
        ui.take_dirty();
        ui.input(json!({"cmd":"fader","i":3,"t":1,"v":0}));
        assert!(ui.take_dirty().0);
        assert!(ui.midi.lock().unwrap().leds[19]);
        assert_eq!(ui.view()["strips"][3]["mutedLanes"], json!([true, true]));
        ui.input(json!({"cmd":"fader","i":3,"t":1,"v":45}));
        assert!(ui.take_dirty().0);
        assert!(!ui.midi.lock().unwrap().leds[19]);
        for expected in [true, false] {
            ui.input(json!({"cmd":"button","i":3,"t":2}));
            let ch = &ui.view()["strips"][3];
            assert_eq!(ch["mutedLanes"], json!([true, expected]));
            assert_eq!(ch["stream_muted"], true);
            assert_eq!(ch["music_send"], true);
            assert_eq!(ch["personal_muted"], true);
        }
        ui.input(json!({"cmd":"button","i":3,"t":6}));
        assert_eq!(ui.view()["strips"][3]["mutedLanes"], json!([true, true]));
    }

    #[test]
    fn midi_zero_and_linked_faders_do_not_overwrite_mutes() {
        let (mut ui, _) = setup();
        ui.packet(json!({"midi":["Pitch 2",0.8]}));
        ui.packet(json!({"midi":["Pitch 2",0.0]}));
        assert_eq!(ui.view()["strips"][1]["mutedLanes"], json!([true, false]));
        assert!(ui.midi.lock().unwrap().leds[25]);
        assert!(!ui.midi.lock().unwrap().leds[17]);
        ui.packet(json!({"midi":["Pitch 2",0.8]}));
        assert!(!ui.midi.lock().unwrap().leds[25]);
        ui.input(json!({"cmd":"link","i":1}));
        ui.input(json!({"cmd":"fader","i":1,"t":0,"v":0}));
        assert!(ui.midi.lock().unwrap().leds[17]);
        ui.input(json!({"cmd":"button","i":1,"t":2}));
        ui.input(json!({"cmd":"fader","i":1,"t":0,"v":65}));
        assert!(ui.midi.lock().unwrap().leds[17]);
        ui.input(json!({"cmd":"button","i":1,"t":2}));
        assert_eq!(ui.view()["strips"][1]["mutedLanes"], json!([false, false]));
        ui.input(json!({"cmd":"bus","t":2,"v":0}));
        assert!(ui.take_dirty().0);
        ui.input(json!({"cmd":"bus","t":2,"v":40}));
        assert!(ui.take_dirty().0);
        assert_eq!(ui.cfg["master"]["music_muted"], false);
    }

    #[test]
    fn linked_faders_and_feedback_use_fast_delta() {
        let (mut ui, rx) = setup();
        ui.input(json!({"cmd":"link","i":0}));
        let (full, _, _) = ui.take_dirty();
        assert!(full);
        ui.input(json!({"cmd":"fader","i":0,"t":0,"v":85}));
        let (full, deltas, _) = ui.take_dirty();
        assert!(!full, "fader drag should not trigger full view rebuild");
        assert_eq!(deltas.get("fader:0:0"), Some(&85.0));
        assert_eq!(deltas.get("fader:0:1"), Some(&100.0));
        assert_eq!(ui.level(0, 0), 0.85);
        assert_eq!(ui.level(0, 1), 1.);
        assert_eq!(ui.midi.lock().unwrap().positions[0], Some(0.85));
        assert_eq!(rx.try_iter().count(), 2);
    }
    #[test]
    fn learn_button_edges_and_mute_feedback() {
        let (mut ui, _rx) = setup();
        ui.input(json!({"cmd":"learn"}));
        ui.input(json!({"cmd":"button","i":1,"t":2}));
        ui.incoming("Note 2/43", 1.);
        ui.input(json!({"cmd":"learn"}));
        ui.incoming("Note 2/43", 1.);
        ui.incoming("Note 2/43", 0.);
        assert!(flag(&strip(&ui.cfg, 1)["strip_muted"]));
        assert!(!flag(&strip(&ui.cfg, 1)["stream_muted"]));
        assert!(ui.midi.lock().unwrap().leds[17]);
    }
    #[test]
    fn master_and_dsp_slider_patches() {
        let (mut ui, rx) = setup();
        ui.input(json!({"cmd":"bus","i":0,"t":2,"v":25}));
        let (full, deltas, _) = ui.take_dirty();
        assert!(!full);
        assert_eq!(deltas.get("bus:2"), Some(&25.0));
        assert!(
            matches!(rx.try_recv(),Ok(Cmd::Patch(p)) if p==json!({"master":{"music_level":0.25}}))
        );
        ui.input(json!({"cmd":"dsp","i":1}));
        let _ = ui.take_dirty();
        ui.input(json!({"cmd":"dsp_slide","k":"gain_db","v":4.5}));
        let (full, deltas, _) = ui.take_dirty();
        assert!(!full);
        assert_eq!(deltas.get("dsp:gain_db"), Some(&4.5));
        assert!(rx.try_iter().any(
            |c| matches!(c,Cmd::Patch(p) if p==json!({"channel":{"index":0,"dsp":{"gain_db":4.5}}}))
        ));
    }
    #[test]
    fn restore_after_page_switch() {
        let (mut ui, _rx) = setup();
        for page in ["Apps", "Audio", "Midi", "Echo", "source", "fx", "dsp"] {
            ui.input(json!({"cmd":page,"i":1}));
            let v = ui.view();
            assert_ne!(v["page"], "Mixer");
            ui.input(json!({"cmd":"back"}));
            assert_eq!(ui.view()["page"], "Mixer");
        }
    }
    #[test]
    fn strip_hides_non_running_apps_and_views_populate() {
        let (mut ui, _rx) = setup();
        ui.packet(json!({
            "sources": {
                "apps": [
                    {"exe": "chrome.exe", "display_name": "Google Chrome", "icon_url": "", "has_audio": true, "active": true}
                ],
                "devices": []
            }
        }));
        let v = ui.view();
        // Browser channel (index 2 in strips = ch1) has chrome/msedge/firefox/opera by default;
        // only running chrome.exe should be returned for the mixer strip!
        let browser = &v["strips"][2];
        assert_eq!(browser["apps"], json!(["chrome.exe"]));
        assert_eq!(browser["assignedAppsCount"], json!(4));

        // Structured MIDI & Echo views
        ui.input(json!({"cmd": "Midi"}));
        let mv = ui.view();
        assert!(mv["midiView"].is_object());
        ui.input(json!({"cmd": "Echo"}));
        let ev = ui.view();
        assert!(ev["echoView"].is_object());

        // Unified DSP + VST3 view + fast dsp_xy drag
        ui.input(json!({"cmd": "dsp", "i": 1}));
        let dv = ui.view();
        assert!(dv["dspView"]["vstLoaded"].is_array());
        let _ = ui.take_dirty();
        ui.input(json!({"cmd": "dsp_xy", "k": "eq_mid_freq", "v": 1500.0, "k2": "eq_mid_db", "v2": 3.5}));
        let (full, deltas, _) = ui.take_dirty();
        assert!(!full);
        assert_eq!(deltas.get("dsp:eq_mid_freq"), Some(&1500.0));
        assert_eq!(deltas.get("dsp:eq_mid_db"), Some(&3.5));
    }
}
