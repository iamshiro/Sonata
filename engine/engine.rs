use crate::asio::{list_asio_drivers, AsioConfig, AsioDriverEntry, AsioSession, AsioStatus};
use crate::audio::default_render_id;
use crate::cables::route_pid_to_render_device;
use crate::dsp::{ChannelDsp, DspParams, DspTelemetry};
use crate::ringbuf::{stereo_ring, JitterRingConsumer, RingConsumer, RingProducer};
use crate::vst3::{
    default_vst3_paths, load_cached_vst3_catalog, Vst3GuiHost, Vst3Instance, Vst3PluginInfo,
};
use crate::wasapi::{
    snapshot_processes, select_root_pids_for_apps, find_root_pids_for_apps, find_unassigned_audio_pids, spawn_device_capture,
    spawn_process_loopback_capture, spawn_wasapi_render, ProAudioThreadGuard,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const MAX_CHANNELS: usize = 8;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DeviceSource {
    pub id: String,
    pub name: String,
    pub kind: String, // "input" or "output"
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Vst3SlotConfig {
    pub slot_id: String,
    pub info: Vst3PluginInfo,
    #[serde(default)]
    pub bypassed: bool,
    #[serde(default)]
    pub state_b64: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct MicConfig {
    pub name: String,
    pub source_mode: String, // "asio" | "wasapi"
    pub asio: AsioConfig,
    pub wasapi_device_id: String,
    pub direct_monitor: bool,
    pub monitor_fx: bool, // true = Wet FX monitor, false = Dry pre-FX zero-latency monitor
    pub strip_muted: bool,
    pub personal_level: f32,
    pub personal_muted: bool,
    pub stream_level: f32,
    pub stream_muted: bool,
    pub music_send: bool,
    pub linked: bool,
    pub solo: bool,
    pub dsp: DspParams,
    pub vst3: Vec<Vst3SlotConfig>,
}

impl Default for MicConfig {
    fn default() -> Self {
        let mut dsp = DspParams::default();
        dsp.hpf_enabled = true;
        dsp.hpf_freq = 80.0;
        dsp.limit_enabled = true;
        dsp.limit_ceiling_db = -1.0;
        Self {
            name: "Микрофон".into(),
            source_mode: "asio".into(),
            asio: AsioConfig::default(),
            wasapi_device_id: String::new(),
            direct_monitor: true,
            monitor_fx: true,
            strip_muted: false,
            personal_level: 0.75,
            personal_muted: false,
            stream_level: 0.90,
            stream_muted: false,
            music_send: false,
            linked: false,
            solo: false,
            dsp,
            vst3: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelConfig {
    pub id: String,
    pub name: String,
    pub apps: Vec<String>,
    pub devices: Vec<DeviceSource>,
    pub virtual_cable_id: String,
    pub system_catchall: bool,
    pub strip_muted: bool,
    pub personal_level: f32,
    pub personal_muted: bool,
    pub stream_level: f32,
    pub stream_muted: bool,
    pub music_send: bool,
    pub linked: bool,
    pub solo: bool,
    pub dsp: DspParams,
    pub vst3: Vec<Vst3SlotConfig>,
}

impl Default for ChannelConfig {
    fn default() -> Self {
        Self {
            id: "ch0".into(),
            name: "Канал".into(),
            apps: Vec::new(),
            devices: Vec::new(),
            virtual_cable_id: String::new(),
            system_catchall: false,
            strip_muted: false,
            personal_level: 0.80,
            personal_muted: false,
            stream_level: 0.80,
            stream_muted: false,
            music_send: false,
            linked: false,
            solo: false,
            dsp: DspParams::default(),
            vst3: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct MasterConfig {
    pub personal_level: f32,
    pub personal_muted: bool,
    pub stream_level: f32,
    pub stream_muted: bool,
    #[serde(alias = "vod_level")]
    pub music_level: f32,
    #[serde(alias = "vod_muted")]
    pub music_muted: bool,
    pub monitor_stream: bool, // Listen to Stream + Music Mix in headphones!
    pub personal_output_mode: String, // "asio" | "wasapi"
    pub personal_wasapi_a: String,
    pub personal_wasapi_b: String,
    pub active_monitor: usize, // 0 = A, 1 = B
    pub stream_output_device: String,
    #[serde(alias = "vod_output_device")]
    pub music_output_device: String,
    pub mic_fx_enabled: bool,
    pub mic_fx_level: f32,
    pub mic_fx_muted: bool,
    pub mic_fx_pre_fader: bool,
    pub mic_fx_output_device: String,
    pub system_loopback_device: String,
    pub personal_dsp: DspParams,
    pub stream_dsp: DspParams,
    #[serde(alias = "vod_dsp")]
    pub music_dsp: DspParams,
}

impl Default for MasterConfig {
    fn default() -> Self {
        let mut p_dsp = DspParams::default();
        p_dsp.limit_enabled = true;
        p_dsp.limit_ceiling_db = -0.5;
        let mut s_dsp = DspParams::default();
        s_dsp.limit_enabled = true;
        s_dsp.limit_ceiling_db = -0.5;
        let mut m_dsp = DspParams::default();
        m_dsp.limit_enabled = true;
        m_dsp.limit_ceiling_db = -0.5;
        Self {
            personal_level: 0.85,
            personal_muted: false,
            stream_level: 0.85,
            stream_muted: false,
            music_level: 0.85,
            music_muted: false,
            monitor_stream: false,
            personal_output_mode: "asio".into(),
            personal_wasapi_a: String::new(),
            personal_wasapi_b: String::new(),
            active_monitor: 0,
            stream_output_device: String::new(),
            music_output_device: String::new(),
            mic_fx_enabled: false,
            mic_fx_level: 1.0,
            mic_fx_muted: false,
            mic_fx_pre_fader: true,
            mic_fx_output_device: String::new(),
            system_loopback_device: String::new(),
            personal_dsp: p_dsp,
            stream_dsp: s_dsp,
            music_dsp: m_dsp,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SonaConfig {
    pub version: u32,
    pub visible_count: usize,
    pub mic: MicConfig,
    pub channels: Vec<ChannelConfig>,
    pub master: MasterConfig,
    pub vst3_paths: Vec<String>,
    pub port: String,
    pub bindings: Value,
    pub echo: Value,
}

impl Default for SonaConfig {
    fn default() -> Self {
        let presets: [(&str, &[&str], bool); MAX_CHANNELS] = [
            ("Система", &[], true),
            ("Браузер", &["chrome.exe", "msedge.exe", "firefox.exe", "opera.exe"], false),
            ("Музыка", &["spotify.exe", "yandexmusic.exe"], false),
            ("Чат", &["discord.exe", "telegram.exe", "zoom.exe"], false),
            ("Игры", &[], false),
            ("SFX", &[], false),
            ("Канал 7", &[], false),
            ("Канал 8", &[], false),
        ];
        let channels = presets
            .iter()
            .enumerate()
            .map(|(i, (name, apps, sys))| {
                let is_music = *name == "Музыка";
                ChannelConfig {
                    id: format!("ch{}", i),
                    name: (*name).into(),
                    apps: apps.iter().map(|s| (*s).to_string()).collect(),
                    system_catchall: *sys,
                    stream_muted: is_music,
                    music_send: is_music,
                    ..Default::default()
                }
            })
            .collect();
        Self {
            version: 2,
            visible_count: 4,
            mic: MicConfig::default(),
            channels,
            master: MasterConfig::default(),
            vst3_paths: default_vst3_paths(),
            port: String::new(),
            bindings: json!({}),
            echo: json!({ "target": "", "apps": ["discord.exe"], "strict": true }),
        }
    }
}

impl SonaConfig {
    fn reconcile_fx(&mut self) {
        self.mic.dsp.reconcile_order(self.mic.vst3.iter().map(|s| s.slot_id.as_str()));
        for ch in &mut self.channels {
            ch.dsp.reconcile_order(ch.vst3.iter().map(|s| s.slot_id.as_str()));
        }
        for dsp in [&mut self.master.personal_dsp, &mut self.master.stream_dsp, &mut self.master.music_dsp] {
            dsp.reconcile_order(std::iter::empty());
        }
    }

    pub fn ensure_valid(&mut self, drivers: &[AsioDriverEntry]) {
        if self.vst3_paths.is_empty() {
            self.vst3_paths = default_vst3_paths();
        }
        self.visible_count = self.visible_count.clamp(1, MAX_CHANNELS);
        while self.channels.len() < MAX_CHANNELS {
            let idx = self.channels.len();
            self.channels.push(ChannelConfig {
                id: format!("ch{}", idx),
                name: format!("Канал {}", idx + 1),
                ..Default::default()
            });
        }
        self.channels.truncate(MAX_CHANNELS);
        for (i, ch) in self.channels.iter_mut().enumerate() {
            ch.id = format!("ch{}", i);
        }

        self.reconcile_fx();

        // Auto-select first installed ASIO driver (e.g. Audient USB Audio ASIO Driver)
        if self.mic.asio.driver.is_empty() {
            if let Some(first) = drivers.first() {
                self.mic.asio.driver = first.name.clone();
                self.mic.source_mode = "asio".into();
                self.master.personal_output_mode = "asio".into();
            } else {
                self.mic.source_mode = "wasapi".into();
                self.master.personal_output_mode = "wasapi".into();
            }
        }
        if self.master.personal_wasapi_a.is_empty() {
            if let Some(def) = default_render_id() {
                self.master.personal_wasapi_a = def;
            }
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct EngineTelemetry {
    pub peaks: HashMap<String, [f32; 2]>,
    pub dsp: HashMap<String, DspTelemetry>,
    pub asio: AsioStatus,
    pub sample_rate: u32,
    pub outputs: HashMap<String, Option<String>>,
}

struct CaptureTask {
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl CaptureTask {
    fn shutdown(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct RenderTask {
    device_id: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    _producer: RingProducer,
    err: Arc<Mutex<Option<String>>>,
}

impl RenderTask {
    fn shutdown(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Shared real-time DSP + VST3 chain protected by a Mutex that audio callbacks only `try_lock` or lock briefly.
struct LiveVstSlot {
    slot_id: String,
    instance: Vst3Instance,
}

fn process_fx(
    dsp: &mut ChannelDsp,
    mut slots: Option<std::sync::MutexGuard<'_, Vec<LiveVstSlot>>>,
    buf: &mut [f32],
) -> DspTelemetry {
    // A saved plugin can be unavailable. Never substitute another instance by index.
    dsp.process_chain(buf, |id, block| {
        if let Some(slot) = slots.as_mut().and_then(|v| v.iter_mut().find(|s| s.slot_id == id)) {
            slot.instance.process_interleaved(block);
        }
    })
}

// The right fader feeds two independent sends. Neither mute nor a zero level
// should change the destinations saved in the matrix.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct StripGains {
    pub personal: f32,
    pub stream: f32,
    pub music: f32,
}

impl StripGains {
    pub fn new(muted: bool, personal: f32, right: f32, routes: [bool; 3]) -> Self {
        if muted {
            return Self::default();
        }
        let right = fader_gain(right);
        Self {
            personal: if routes[0] { fader_gain(personal) } else { 0.0 },
            stream: if routes[1] { right } else { 0.0 },
            music: if routes[2] { right } else { 0.0 },
        }
    }

    fn mic(mic: &MicConfig, any_solo: bool) -> Self {
        Self::new(
            mic.strip_muted || (any_solo && !mic.solo),
            mic.personal_level,
            mic.stream_level,
            [mic.direct_monitor && !mic.personal_muted, !mic.stream_muted, mic.music_send],
        )
    }

    fn channel(ch: &ChannelConfig, any_solo: bool) -> Self {
        Self::new(
            ch.strip_muted || (any_solo && !ch.solo),
            ch.personal_level,
            ch.stream_level,
            [!ch.personal_muted, !ch.stream_muted, ch.music_send],
        )
    }
}

// A linked hardware fader can reach zero while its partner still has an offset.
// An independent Personal fader only controls local monitoring.
pub(crate) fn mic_fx_fader_off(personal: f32, stream: f32, linked: bool) -> bool {
    fader_gain(stream) == 0.0 || (linked && fader_gain(personal) == 0.0)
}

// Pre-fader bypasses attenuation, never the zero stop or explicit mute.
// Always drain the capture queue before silencing a block so it cannot replay on unmute.
fn render_mic_fx(mic: &MicConfig, master: &MasterConfig, samples: &mut [f32]) -> [f32; 2] {
    if mic.strip_muted || master.mic_fx_muted || !master.mic_fx_enabled
        || mic_fx_fader_off(mic.personal_level, mic.stream_level, mic.linked)
    {
        samples.fill(0.0);
        return [0.0; 2];
    }
    let mut gain = fader_gain(master.mic_fx_level);
    if !master.mic_fx_pre_fader {
        gain *= fader_gain(mic.stream_level);
    }
    let mut peaks = [0.0_f32; 2];
    for frame in samples.chunks_exact_mut(2) {
        for channel in 0..2 {
            frame[channel] = (frame[channel] * gain).clamp(-1.0, 1.0);
            peaks[channel] = peaks[channel].max(frame[channel].abs());
        }
    }
    peaks
}

#[cfg(test)]
mod routing_tests {
    use super::*;

    #[test]
    fn mic_fx_zero_stop_preserves_pre_fader_gain_and_manual_mute() {
        let mut cfg = SonaConfig::default();
        cfg.master.mic_fx_enabled = true;
        cfg.master.mic_fx_level = 1.0;
        for pre in [true, false] {
            cfg.master.mic_fx_pre_fader = pre;
            for (linked, personal, stream, muted, expected) in [
                (true, 0.0, 0.0, false, 0.0),
                (true, 0.0, 0.25, false, 0.0),
                (true, 0.5, 0.0, false, 0.0),
                (false, 0.5, 0.0, false, 0.0),
                (false, 0.0, 0.5, false, if pre { 1.0 } else { 0.25 }),
                (true, 0.5, 0.5, true, 0.0),
                (true, 0.5, 0.5, false, if pre { 1.0 } else { 0.25 }),
            ] {
                cfg.mic.linked = linked;
                cfg.mic.personal_level = personal;
                cfg.mic.stream_level = stream;
                cfg.mic.strip_muted = muted;
                let mut samples = [-1.0, 0.5, 0.25, -0.5];
                let peaks = render_mic_fx(&cfg.mic, &cfg.master, &mut samples);
                assert_eq!(samples, [-expected, 0.5 * expected, 0.25 * expected, -0.5 * expected]);
                assert_eq!(peaks, [expected, 0.5 * expected]);
            }
        }
    }

    #[test]
    fn strip_mute_silences_calls_before_and_after_fader() {
        let mut cfg = SonaConfig::default();
        cfg.master.mic_fx_enabled = true;
        cfg.master.mic_fx_level = 1.0;
        cfg.mic.stream_level = 0.5;
        for pre in [true, false] {
            cfg.master.mic_fx_pre_fader = pre;
            for local_mute in [false, true] {
                cfg.master.mic_fx_muted = local_mute;
                for muted in [false, true, false] {
                    cfg.mic.strip_muted = muted;
                    let mut block = [0.5, -0.25, -1.0, 0.5];
                    let peaks = render_mic_fx(&cfg.mic, &cfg.master, &mut block);
                    let g = if muted || local_mute { 0.0 } else if pre { 1.0 } else { 0.25 };
                    assert_eq!(block, [0.5 * g, -0.25 * g, -g, 0.5 * g]);
                    assert_eq!(peaks, [g, 0.5 * g]);
                }
            }
        }
    }

    #[test]
    fn asio_monitor_switches_keep_both_mixes_current() {
        let (p_tx, p_rx) = stereo_ring(1024);
        let (s_tx, s_rx) = stereo_ring(1024);
        let mut output = [0.0; 256];
        for n in 0..64 {
            let live = (8..48).contains(&n);
            let sample = (n + 1) as f32 / 64.;
            assert_eq!(p_tx.push_stereo(&[sample; 256]), 128);
            assert_eq!(s_tx.push_stereo(&[-sample; 256]), 128);
            assert_eq!(read_monitor(&p_rx, &s_rx, live, &mut output, 48000), 128);
            assert_eq!(output, [if live { -sample } else { sample }; 256]);
            assert_eq!(p_tx.buffered_frames(), 0);
            assert_eq!(s_tx.buffered_frames(), 0);
        }
    }

    #[test]
    fn mic_and_channel_match_for_every_matrix_combination() {
        let mut cfg = SonaConfig::default();
        for mask in 0..8 {
            let p = mask & 1 != 0;
            let s = mask & 2 != 0;
            let m = mask & 4 != 0;
            cfg.mic.personal_level = 0.5;
            cfg.mic.stream_level = 0.25;
            cfg.mic.direct_monitor = p;
            cfg.mic.stream_muted = !s;
            cfg.mic.music_send = m;
            let mut ch = ChannelConfig {
                personal_level: 0.5, stream_level: 0.25,
                personal_muted: !p, stream_muted: !s, music_send: m,
                ..Default::default()
            };
            let expected = StripGains {
                personal: if p { 0.25 } else { 0.0 },
                stream: if s { 0.0625 } else { 0.0 },
                music: if m { 0.0625 } else { 0.0 },
            };
            assert_eq!(StripGains::mic(&cfg.mic, false), expected);
            assert_eq!(AsioRtSnap::from_cfg(&cfg).mic_personal_gain, expected.personal);
            assert_eq!(StripGains::channel(&ch, false), expected);
            assert_eq!(StripGains::channel(&ch, true), StripGains::default());
            ch.strip_muted = true;
            assert_eq!(StripGains::channel(&ch, false), StripGains::default());
        }
        cfg.mic.personal_muted = true;
        assert_eq!(AsioRtSnap::from_cfg(&cfg).mic_personal_gain, 0.0);
        cfg.mic.stream_level = 0.0;
        assert_eq!(StripGains::mic(&cfg.mic, false), StripGains::default());
    }
}

struct SharedAudioParams {
    mic: MicConfig,
    channels: Vec<ChannelConfig>,
    master: MasterConfig,
    visible_count: usize,
    any_solo: bool,
}

impl SharedAudioParams {
    fn from_cfg(cfg: &SonaConfig) -> Self {
        let any_solo = cfg.mic.solo
            || cfg
                .channels
                .iter()
                .take(cfg.visible_count)
                .any(|c| c.solo);
        Self {
            mic: cfg.mic.clone(),
            channels: cfg.channels.clone(),
            master: cfg.master.clone(),
            visible_count: cfg.visible_count,
            any_solo,
        }
    }
}

/// Compact snapshot with shared immutable effect orders. The ASIO callback
/// NEVER allocates heap memory and NEVER drops a buffer on lock contention.
#[derive(Clone)]
struct AsioRtSnap {
    asio_input: bool,
    monitor_fx: bool,
    mic_personal_gain: f32,
    mic_dsp: DspParams,
    monitor_stream: bool,
    master_personal_level: f32,
    master_personal_muted: bool,
    mic_fx_enabled: bool,
    personal_dsp: DspParams,
}

impl AsioRtSnap {
    fn from_cfg(cfg: &SonaConfig) -> Self {
        let any_solo = cfg.mic.solo
            || cfg.channels.iter().take(cfg.visible_count).any(|c| c.solo);
        Self {
            asio_input: cfg.mic.source_mode == "asio",
            monitor_fx: cfg.mic.monitor_fx,
            mic_personal_gain: StripGains::mic(&cfg.mic, any_solo).personal,
            mic_dsp: cfg.mic.dsp.clone(),
            monitor_stream: cfg.master.monitor_stream,
            master_personal_level: cfg.master.personal_level,
            master_personal_muted: cfg.master.personal_muted,
            mic_fx_enabled: cfg.master.mic_fx_enabled,
            personal_dsp: cfg.master.personal_dsp.clone(),
        }
    }
}

struct RtSharedState {
    params: Mutex<Arc<SharedAudioParams>>,
    asio_snap: Mutex<AsioRtSnap>,
    mic_dsp: Mutex<ChannelDsp>,
    mic_vst: Mutex<Vec<LiveVstSlot>>,
    ch_dsp: Vec<Mutex<ChannelDsp>>,
    ch_vst: Vec<Mutex<Vec<LiveVstSlot>>>,
    personal_dsp: Mutex<ChannelDsp>,
    stream_dsp: Mutex<ChannelDsp>,
    music_dsp: Mutex<ChannelDsp>,
    metering: AtomicBool,
    peaks: Mutex<HashMap<String, [f32; 2]>>,
    dsp_tel: Mutex<HashMap<String, DspTelemetry>>,
    // Mic <-> Mix lock-free bridges
    mic_to_mix_prod: RingProducer,
    mic_to_fx_prod: RingProducer,
    sw_personal_cons: RingConsumer,
    sw_stream_cons: RingConsumer,
    asio_owns_personal_out: AtomicBool,
    asio_buf_frames: AtomicUsize,
}

#[inline]
fn fader_gain(v: f32) -> f32 {
    let x = v.clamp(0.0, 1.0);
    if x <= 0.001 {
        0.0
    } else {
        // Musical audio fader taper (approx -40 dB at 10%, 0 dB at 100%)
        x * x
    }
}

// Personal's fill level clocks the mixer even while listening to Stream.
// Consume the inactive queue too, so switching never replays old audio.
fn read_monitor(
    personal: &RingConsumer,
    stream: &RingConsumer,
    live: bool,
    out: &mut [f32],
    sample_rate: u32,
) -> usize {
    let frames = out.len() / 2;
    let (active, inactive) = if live { (stream, personal) } else { (personal, stream) };
    for queue in [inactive, active] {
        if queue.available_frames() > (sample_rate as usize / 11).max(frames * 6) {
            queue.trim_to((frames * 2).max(512));
        }
    }
    inactive.pop_stereo(out);
    active.pop_stereo(out)
}

pub struct SonaEngine {
    pub config: SonaConfig,
    config_path: PathBuf,
    pub vst_cache_path: PathBuf,
    pub asio_drivers: Vec<AsioDriverEntry>,
    pub vst3_catalog: Vec<Vst3PluginInfo>,
    routed_pids: HashMap<u32, String>,

    engine_sr: Arc<AtomicU32>,
    rt: Arc<RtSharedState>,
    gui_host: Vst3GuiHost,

    // Active ASIO session (full-duplex mic + optional personal output)
    asio_session: Option<AsioSession>,
    active_asio_cfg: Option<(String, AsioConfig)>,

    // WASAPI Mic capture fallback (when source_mode == "wasapi")
    wasapi_mic_cap: Option<(String, CaptureTask)>,

    // Channel capture streams: ch_idx -> { key -> CaptureTask }
    channel_captures: Vec<HashMap<String, CaptureTask>>,
    mix_channel_rings: Arc<Mutex<Vec<HashMap<String, JitterRingConsumer>>>>,

    // Output render tasks
    personal_render: Option<RenderTask>,
    stream_render: Option<RenderTask>,
    music_render: Option<RenderTask>,
    mic_fx_render: Option<RenderTask>,
    personal_out_prod: Arc<Mutex<Option<RingProducer>>>,
    stream_out_prod: Arc<Mutex<Option<RingProducer>>>,
    music_out_prod: Arc<Mutex<Option<RingProducer>>>,
    mic_fx_out_prod: Arc<Mutex<Option<RingProducer>>>,

    mix_stop: Arc<AtomicBool>,
    mix_handle: Option<thread::JoinHandle<()>>,
    hwnd_raw: isize,
    last_proc_scan: Instant,
    config_dirty_since: Option<Instant>,
}

impl SonaEngine {
    pub fn new(config_path: PathBuf, hwnd_raw: isize) -> Self {
        let asio_drivers = list_asio_drivers();
        let vst_cache_path = config_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("vst3_cache.json");

        let mut config = load_or_migrate_config(&config_path);
        config.ensure_valid(&asio_drivers);

        let vst3_catalog = load_cached_vst3_catalog(&vst_cache_path, &config.vst3_paths);
        let engine_sr = Arc::new(AtomicU32::new(48000));

        let (mic_to_mix_prod, mic_to_mix_cons) = stereo_ring(16384);
        let (mic_to_fx_prod, mic_to_fx_cons) = stereo_ring(16384);
        let (sw_personal_prod, sw_personal_cons) = stereo_ring(16384);
        let (sw_stream_prod, sw_stream_cons) = stereo_ring(16384);

        let ch_dsp = (0..MAX_CHANNELS)
            .map(|_| Mutex::new(ChannelDsp::new(48000.0)))
            .collect();
        let ch_vst = (0..MAX_CHANNELS).map(|_| Mutex::new(Vec::new())).collect();

        let rt = Arc::new(RtSharedState {
            params: Mutex::new(Arc::new(SharedAudioParams::from_cfg(&config))),
            asio_snap: Mutex::new(AsioRtSnap::from_cfg(&config)),
            mic_dsp: Mutex::new(ChannelDsp::new(48000.0)),
            mic_vst: Mutex::new(Vec::new()),
            ch_dsp,
            ch_vst,
            personal_dsp: Mutex::new(ChannelDsp::new(48000.0)),
            stream_dsp: Mutex::new(ChannelDsp::new(48000.0)),
            music_dsp: Mutex::new(ChannelDsp::new(48000.0)),
            metering: AtomicBool::new(true),
            peaks: Mutex::new(HashMap::new()),
            dsp_tel: Mutex::new(HashMap::new()),
            mic_to_mix_prod,
            mic_to_fx_prod,
            sw_personal_cons,
            sw_stream_cons,
            asio_owns_personal_out: AtomicBool::new(false),
            asio_buf_frames: AtomicUsize::new(256),
        });

        let mix_channel_rings: Arc<Mutex<Vec<HashMap<String, JitterRingConsumer>>>> = Arc::new(
            Mutex::new((0..MAX_CHANNELS).map(|_| HashMap::new()).collect()),
        );
        let personal_out_prod: Arc<Mutex<Option<RingProducer>>> = Arc::new(Mutex::new(None));
        let stream_out_prod: Arc<Mutex<Option<RingProducer>>> = Arc::new(Mutex::new(None));
        let music_out_prod: Arc<Mutex<Option<RingProducer>>> = Arc::new(Mutex::new(None));
        let mic_fx_out_prod: Arc<Mutex<Option<RingProducer>>> = Arc::new(Mutex::new(None));

        let mix_stop = Arc::new(AtomicBool::new(false));
        let mix_handle = spawn_mix_thread(
            Arc::clone(&mix_stop),
            Arc::clone(&engine_sr),
            Arc::clone(&rt),
            Arc::clone(&mix_channel_rings),
            mic_to_mix_cons,
            mic_to_fx_cons,
            sw_personal_prod,
            sw_stream_prod,
            Arc::clone(&personal_out_prod),
            Arc::clone(&stream_out_prod),
            Arc::clone(&music_out_prod),
            Arc::clone(&mic_fx_out_prod),
        );

        let mut engine = Self {
            config,
            config_path,
            vst_cache_path,
            asio_drivers,
            vst3_catalog,
            routed_pids: HashMap::new(),
            engine_sr,
            rt,
            gui_host: Vst3GuiHost::start(),
            asio_session: None,
            active_asio_cfg: None,
            wasapi_mic_cap: None,
            channel_captures: (0..MAX_CHANNELS).map(|_| HashMap::new()).collect(),
            mix_channel_rings,
            personal_render: None,
            stream_render: None,
            music_render: None,
            mic_fx_render: None,
            personal_out_prod,
            stream_out_prod,
            music_out_prod,
            mic_fx_out_prod,
            mix_stop,
            mix_handle: Some(mix_handle),
            hwnd_raw,
            last_proc_scan: Instant::now() - Duration::from_secs(10),
            config_dirty_since: None,
        };

        if !crate::safe_mode() { engine.restore_saved_vst3_plugins(); }
        engine.reconcile_audio_graph();
        engine.save_config();
        engine
    }

    pub fn save_config(&mut self) {
        self.config_dirty_since = None;
        // Persist live VST3 states before writing sona.json
        if let Ok(slots) = self.rt.mic_vst.lock() {
            for s in slots.iter() {
                if let Some(cfg_slot) = self.config.mic.vst3.iter_mut().find(|c| c.slot_id == s.slot_id) {
                    cfg_slot.state_b64 = s.instance.save_state_b64();
                    cfg_slot.bypassed = s.instance.bypassed.load(Ordering::Relaxed);
                }
            }
        }
        for i in 0..MAX_CHANNELS {
            if let Ok(slots) = self.rt.ch_vst[i].lock() {
                for s in slots.iter() {
                    if let Some(cfg_slot) = self.config.channels[i]
                        .vst3
                        .iter_mut()
                        .find(|c| c.slot_id == s.slot_id)
                    {
                        cfg_slot.state_b64 = s.instance.save_state_b64();
                        cfg_slot.bypassed = s.instance.bypassed.load(Ordering::Relaxed);
                    }
                }
            }
        }

        let tmp = self.config_path.with_extension("tmp");
        let save = || -> std::io::Result<()> {
            let txt = serde_json::to_string_pretty(&self.config)?;
            fs::write(&tmp, txt)?;
            if self.config_path.is_file() {
                let previous = fs::read(&self.config_path)?;
                if serde_json::from_slice::<SonaConfig>(&previous).is_ok() {
                    let backup = self.config_path.with_extension("bak.tmp");
                    fs::write(&backup, previous)?;
                    fs::rename(backup, self.config_path.with_extension("bak"))?;
                }
            }
            fs::rename(&tmp, &self.config_path)
        };
        if let Err(e) = save() {
            let _ = fs::write(self.config_path.with_extension("error.log"), e.to_string());
        }
    }

    fn sync_rt_params(&self) {
        if let Ok(mut p) = self.rt.params.lock() {
            *p = Arc::new(SharedAudioParams::from_cfg(&self.config));
        }
        if let Ok(mut a) = self.rt.asio_snap.lock() {
            *a = AsioRtSnap::from_cfg(&self.config);
        }
    }

    pub fn apply_patch(&mut self, patch: Value) -> Result<(), String> {
        let mut graph_dirty = false;

        if let Some(vc) = patch.get("visible_count").and_then(|v| v.as_u64()) {
            self.config.visible_count = (vc as usize).clamp(1, MAX_CHANNELS);
            graph_dirty = true;
        }
        if let Some(port) = patch.get("port").and_then(|v| v.as_str()) {
            self.config.port = port.to_string();
        }
        if let Some(b) = patch.get("bindings") {
            self.config.bindings = b.clone();
        }
        if let Some(e) = patch.get("echo") {
            self.config.echo = e.clone();
        }

        if let Some(mic_val) = patch.get("mic") {
            let prev_mode = self.config.mic.source_mode.clone();
            let prev_asio = self.config.mic.asio.clone();
            let prev_wasapi = self.config.mic.wasapi_device_id.clone();

            let mut merged = serde_json::to_value(&self.config.mic).unwrap_or(json!({}));
            merge_json(&mut merged, mic_val);
            if let Ok(updated) = serde_json::from_value::<MicConfig>(merged) {
                self.config.mic = updated;
            }
            if prev_mode != self.config.mic.source_mode
                || prev_asio != self.config.mic.asio
                || prev_wasapi != self.config.mic.wasapi_device_id
            {
                graph_dirty = true;
            }
        }

        if let Some(master_val) = patch.get("master") {
            let prev = self.config.master.clone();
            let mut merged = serde_json::to_value(&self.config.master).unwrap_or(json!({}));
            merge_json(&mut merged, master_val);
            if let Ok(updated) = serde_json::from_value::<MasterConfig>(merged) {
                self.config.master = updated;
            }
            if prev.personal_output_mode != self.config.master.personal_output_mode
                || prev.personal_wasapi_a != self.config.master.personal_wasapi_a
                || prev.personal_wasapi_b != self.config.master.personal_wasapi_b
                || prev.active_monitor != self.config.master.active_monitor
                || prev.stream_output_device != self.config.master.stream_output_device
                || prev.music_output_device != self.config.master.music_output_device
                || prev.mic_fx_enabled != self.config.master.mic_fx_enabled
                || prev.mic_fx_output_device != self.config.master.mic_fx_output_device
                || prev.system_loopback_device != self.config.master.system_loopback_device
            {
                graph_dirty = true;
            }
        }

        if let Some(paths) = patch.get("vst3_paths").and_then(|v| v.as_array()) {
            self.config.vst3_paths = paths
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect();
        }
        if let Some(ch_patch) = patch.get("channel") {
            if let Some(idx) = ch_patch.get("index").and_then(|v| v.as_u64()) {
                let i = idx as usize;
                if i < MAX_CHANNELS {
                    let prev_apps = self.config.channels[i].apps.clone();
                    let prev_devs = self.config.channels[i].devices.clone();
                    let prev_cable = self.config.channels[i].virtual_cable_id.clone();
                    let prev_sys = self.config.channels[i].system_catchall;

                    let mut merged =
                        serde_json::to_value(&self.config.channels[i]).unwrap_or(json!({}));
                    merge_json(&mut merged, ch_patch);
                    if let Ok(mut updated) = serde_json::from_value::<ChannelConfig>(merged) {
                        updated.id = format!("ch{}", i);
                        self.config.channels[i] = updated;
                    }
                    if prev_apps != self.config.channels[i].apps
                        || prev_devs != self.config.channels[i].devices
                        || prev_cable != self.config.channels[i].virtual_cable_id
                        || prev_sys != self.config.channels[i].system_catchall
                    {
                        graph_dirty = true;
                    }
                }
            }
        }

        if let Some(ch_arr) = patch.get("channels").and_then(|v| v.as_array()) {
            for (i, item) in ch_arr.iter().take(MAX_CHANNELS).enumerate() {
                if let Ok(mut c) = serde_json::from_value::<ChannelConfig>(item.clone()) {
                    c.id = format!("ch{}", i);
                    self.config.channels[i] = c;
                }
            }
            graph_dirty = true;
        }

        if patch.get("unsolo").and_then(|v| v.as_bool()).unwrap_or(false) {
            self.config.mic.solo = false;
            for ch in &mut self.config.channels {
                ch.solo = false;
            }
        }

        if patch.get("channels").is_some() || patch.pointer("/mic/dsp/fx_order").is_some()
            || patch.pointer("/channel/dsp/fx_order").is_some()
            || patch["master"].as_object().is_some_and(|m| m.values().any(|v| v.get("fx_order").is_some()))
        {
            self.config.reconcile_fx();
        }
        self.sync_rt_params();
        if graph_dirty {
            self.reconcile_audio_graph();
            self.save_config();
        } else {
            self.config_dirty_since = Some(Instant::now());
        }
        Ok(())
    }

    pub fn open_asio_control_panel(&self) -> Result<(), String> {
        if let Some(ref s) = self.asio_session {
            s.open_control_panel();
            Ok(())
        } else {
            Err("ASIO сейчас не запущен. Выберите ASIO драйвер на канале микрофона.".into())
        }
    }

    pub fn set_vst3_catalog(&mut self, list: Vec<Vst3PluginInfo>) {
        self.vst3_catalog = list;
    }

    /// Assigns an app `.exe` exclusively to `channel_idx` (or unassigns if `None`).
    /// If the target channel has a Virtual Cable configured, Windows audio routing for
    /// that app is immediately updated via `AudioPolicyConfig`!
    pub fn assign_app_to_channel(&mut self, exe: &str, channel_idx: Option<usize>) {
        let low = exe.trim().to_lowercase();
        if low.is_empty() {
            return;
        }
        for ch in &mut self.config.channels {
            ch.apps.retain(|a| a.to_lowercase() != low);
        }
        if let Some(idx) = channel_idx {
            if idx < MAX_CHANNELS {
                self.config.channels[idx].apps.push(low.clone());
                if idx + 1 > self.config.visible_count {
                    self.config.visible_count = (idx + 1).min(MAX_CHANNELS);
                }
            }
        } else {
            // Reset Windows routing for this app back to default if we previously routed it
            for pid in find_root_pids_for_apps(&[low]) {
                if self.routed_pids.remove(&pid).is_some() {
                    let _ = route_pid_to_render_device(pid, "");
                }
            }
        }
        self.sync_rt_params();
        self.reconcile_channel_captures();
        self.save_config();
    }

    fn restore_saved_vst3_plugins(&mut self) {
        let sr = self.engine_sr.load(Ordering::Relaxed).max(48000) as f64;
        let mic_slots = self.config.mic.vst3.clone();
        for s in mic_slots {
            if let Ok(inst) = Vst3Instance::load(s.info.clone(), sr, 4096, Some(&s.state_b64)) {
                inst.bypassed.store(s.bypassed, Ordering::Relaxed);
                if let Ok(mut lock) = self.rt.mic_vst.lock() {
                    lock.push(LiveVstSlot {
                        slot_id: s.slot_id,
                        instance: inst,
                    });
                }
            }
        }
        for i in 0..MAX_CHANNELS {
            let slots = self.config.channels[i].vst3.clone();
            for s in slots {
                if let Ok(inst) = Vst3Instance::load(s.info.clone(), sr, 4096, Some(&s.state_b64)) {
                    inst.bypassed.store(s.bypassed, Ordering::Relaxed);
                    if let Ok(mut lock) = self.rt.ch_vst[i].lock() {
                        lock.push(LiveVstSlot {
                            slot_id: s.slot_id,
                            instance: inst,
                        });
                    }
                }
            }
        }
    }

    pub fn add_vst3(&mut self, target: &str, cid_hex: &str) -> Result<(), String> {
        let info = self
            .vst3_catalog
            .iter()
            .find(|p| p.cid_hex == cid_hex)
            .cloned()
            .ok_or_else(|| "VST3 плагин не найден в каталоге".to_string())?;
        let sr = self.engine_sr.load(Ordering::Relaxed).max(48000) as f64;
        let inst = Vst3Instance::load(info.clone(), sr, 4096, None)?;
        let slot_id = format!(
            "vst_{}_{}",
            target,
            Instant::now().elapsed().as_nanos() ^ (std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0))
        );
        let cfg_slot = Vst3SlotConfig {
            slot_id: slot_id.clone(),
            info,
            bypassed: false,
            state_b64: String::new(),
        };
        let live_slot = LiveVstSlot {
            slot_id,
            instance: inst,
        };

        if target == "mic" {
            self.rt.mic_vst.lock().unwrap().push(live_slot);
            self.config.mic.vst3.push(cfg_slot);
        } else if let Some(idx) = target.strip_prefix("ch").and_then(|s| s.parse::<usize>().ok()) {
            if idx < MAX_CHANNELS {
                self.rt.ch_vst[idx].lock().unwrap().push(live_slot);
                self.config.channels[idx].vst3.push(cfg_slot);
            }
        }
        self.config.reconcile_fx();
        self.sync_rt_params();
        self.save_config();
        Ok(())
    }

    pub fn remove_vst3(&mut self, target: &str, slot_id: &str) {
        self.gui_host.close_editor(slot_id);

        if target == "mic" {
            self.rt
                .mic_vst
                .lock()
                .unwrap()
                .retain(|s| s.slot_id != slot_id);
            self.config.mic.vst3.retain(|s| s.slot_id != slot_id);
        } else if let Some(idx) = target.strip_prefix("ch").and_then(|s| s.parse::<usize>().ok()) {
            if idx < MAX_CHANNELS {
                self.rt.ch_vst[idx]
                    .lock()
                    .unwrap()
                    .retain(|s| s.slot_id != slot_id);
                self.config.channels[idx]
                    .vst3
                    .retain(|s| s.slot_id != slot_id);
            }
        }
        self.config.reconcile_fx();
        self.sync_rt_params();
        self.save_config();
    }

    pub fn toggle_vst3_bypass(&mut self, target: &str, slot_id: &str) {
        let mut new_state = false;
        if target == "mic" {
            if let Ok(lock) = self.rt.mic_vst.lock() {
                if let Some(s) = lock.iter().find(|s| s.slot_id == slot_id) {
                    let prev = s.instance.bypassed.load(Ordering::Relaxed);
                    new_state = !prev;
                    s.instance.bypassed.store(new_state, Ordering::Relaxed);
                }
            }
            if let Some(c) = self.config.mic.vst3.iter_mut().find(|s| s.slot_id == slot_id) {
                c.bypassed = new_state;
            }
        } else if let Some(idx) = target.strip_prefix("ch").and_then(|s| s.parse::<usize>().ok()) {
            if idx < MAX_CHANNELS {
                if let Ok(lock) = self.rt.ch_vst[idx].lock() {
                    if let Some(s) = lock.iter().find(|s| s.slot_id == slot_id) {
                        let prev = s.instance.bypassed.load(Ordering::Relaxed);
                        new_state = !prev;
                        s.instance.bypassed.store(new_state, Ordering::Relaxed);
                    }
                }
                if let Some(c) = self.config.channels[idx]
                    .vst3
                    .iter_mut()
                    .find(|s| s.slot_id == slot_id)
                {
                    c.bypassed = new_state;
                }
            }
        }
        self.save_config();
    }

    pub fn open_vst3_editor(&mut self, target: &str, slot_id: &str) -> Result<(), String> {
        let find_ctrl = |slots: &[LiveVstSlot]| {
            slots
                .iter()
                .find(|s| s.slot_id == slot_id)
                .map(|s| (s.instance.info.name.clone(), s.instance.controller_ptr(), s.instance.peaks.clone()))
        };

        let found = if target == "mic" {
            self.rt.mic_vst.lock().ok().and_then(|l| find_ctrl(&l))
        } else if let Some(idx) = target.strip_prefix("ch").and_then(|s| s.parse::<usize>().ok()) {
            if idx < MAX_CHANNELS {
                self.rt.ch_vst[idx].lock().ok().and_then(|l| find_ctrl(&l))
            } else {
                None
            }
        } else {
            None
        };

        let Some((name, ctrl, peaks)) = found else {
            return Err("Плагин не загружен".into());
        };
        if ctrl.is_null() {
            return Err("Этот VST3 плагин не имеет графического интерфейса".into());
        }
        self.gui_host.open_editor(slot_id.to_string(), name, ctrl, peaks)
    }

    pub fn tick_supervisor(&mut self) {
        self.gui_host.pump();
        if let Some(ref s) = self.asio_session {
            if let Ok(st) = s.status.lock() {
                if st.running && st.sample_rate >= 8000 {
                    self.engine_sr.store(st.sample_rate, Ordering::Relaxed);
                }
            }
        }

        if self.last_proc_scan.elapsed() >= Duration::from_millis(400) {
            self.last_proc_scan = Instant::now();
            self.reconcile_channel_captures();
        }

        if let Some(since) = self.config_dirty_since {
            if since.elapsed() >= Duration::from_millis(500) {
                self.save_config();
            }
        }
    }

    pub fn set_metering(&self, enabled: bool) {
        self.rt.metering.store(enabled, Ordering::Relaxed);
    }

    pub fn telemetry(&self) -> EngineTelemetry {
        let peaks = self.rt.peaks.lock().map(|g| g.clone()).unwrap_or_default();
        let dsp = self.rt.dsp_tel.lock().map(|g| g.clone()).unwrap_or_default();
        let asio = self
            .asio_session
            .as_ref()
            .and_then(|s| s.status.lock().ok().map(|g| g.clone()))
            .unwrap_or_else(|| AsioStatus {
                driver: self.config.mic.asio.driver.clone(),
                ..Default::default()
            });
        let mut outputs = HashMap::new();
        outputs.insert(
            "personal".into(),
            self.personal_render
                .as_ref()
                .and_then(|r| r.err.lock().ok().and_then(|e| e.clone())),
        );
        outputs.insert(
            "stream".into(),
            self.stream_render
                .as_ref()
                .and_then(|r| r.err.lock().ok().and_then(|e| e.clone())),
        );
        outputs.insert(
            "music".into(),
            self.music_render
                .as_ref()
                .and_then(|r| r.err.lock().ok().and_then(|e| e.clone())),
        );
        outputs.insert(
            "mic_fx".into(),
            self.mic_fx_render
                .as_ref()
                .and_then(|r| r.err.lock().ok().and_then(|e| e.clone())),
        );
        EngineTelemetry {
            peaks,
            dsp,
            asio,
            sample_rate: self.engine_sr.load(Ordering::Relaxed),
            outputs,
        }
    }

    pub fn reconcile_audio_graph(&mut self) {
        let want_asio_mic = self.config.mic.source_mode == "asio" && !self.config.mic.asio.driver.is_empty();
        let want_asio_out =
            self.master_wants_asio() && !self.config.mic.asio.driver.is_empty();
        let need_asio = want_asio_mic || want_asio_out;

        let mut desired_asio = self.config.mic.asio.clone();
        desired_asio.use_output = want_asio_out;

        // 1. Reconcile ASIO session
        let asio_matches = match (&self.active_asio_cfg, need_asio) {
            (Some((drv, cfg)), true) => *drv == desired_asio.driver && *cfg == desired_asio,
            (None, false) => true,
            _ => false,
        };

        if !asio_matches {
            if let Some(old) = self.asio_session.take() {
                old.stop();
            }
            self.active_asio_cfg = None;
            self.rt.asio_owns_personal_out.store(false, Ordering::SeqCst);

            if need_asio {
                if let Some(entry) = self
                    .asio_drivers
                    .iter()
                    .find(|d| d.name == desired_asio.driver)
                    .cloned()
                {
                    let rt_cb = Arc::clone(&self.rt);
                    let sr_atom = Arc::clone(&self.engine_sr);
                    let use_out = desired_asio.use_output;
                    self.rt.asio_owns_personal_out.store(use_out, Ordering::SeqCst);

                    let mut dry_scratch: Vec<f32> = Vec::with_capacity(4096);
                    let mut wet_scratch: Vec<f32> = Vec::with_capacity(4096);
                    let mut sw_scratch: Vec<f32> = Vec::with_capacity(4096);
                    let mut cached_snap = AsioRtSnap::from_cfg(&self.config);
                    let mut prev_mic_gain = 0.0f32;
                    let mut prev_master_gain = 0.0f32;

                    let session = AsioSession::start(
                        entry,
                        desired_asio.clone(),
                        self.hwnd_raw,
                        Box::new(move |mic_in, asio_out, frames, sr| {
                            sr_atom.store(sr, Ordering::Relaxed);
                            rt_cb.asio_buf_frames.store(frames, Ordering::Relaxed);
                            let n = frames * 2;
                            if dry_scratch.len() < n {
                                dry_scratch.resize(n, 0.0);
                                wet_scratch.resize(n, 0.0);
                                sw_scratch.resize(n, 0.0);
                            }
                            let dry = &mut dry_scratch[..n];
                            let wet = &mut wet_scratch[..n];
                            let sw = &mut sw_scratch[..n];
                            dry.copy_from_slice(&mic_in[..n]);
                            wet.copy_from_slice(&mic_in[..n]);

                            // Lock-free-style update: if UI is updating params, simply keep previous
                            // cached_snap for this callback — NEVER skip/silence an ASIO buffer!
                            if let Ok(g) = rt_cb.asio_snap.try_lock() {
                                cached_snap = g.clone();
                            }

                            let metering = rt_cb.metering.load(Ordering::Relaxed);
                            // With WASAPI input the capture bridge is the sole writer to the mic rings.
                            if cached_snap.asio_input {
                                // Run zero-latency Mic Built-in DSP + VST3 chain
                                let mut tel = DspTelemetry::default();
                                if let Ok(mut dsp) = rt_cb.mic_dsp.try_lock() {
                                    dsp.set_sample_rate(sr as f32);
                                    dsp.set_params(&cached_snap.mic_dsp);
                                    tel = process_fx(&mut dsp, rt_cb.mic_vst.try_lock().ok(), wet);
                                }

                                let (mut pk_l, mut pk_r) = (0.0f32, 0.0f32);
                                if metering {
                                    for f in 0..frames {
                                        pk_l = pk_l.max(wet[f * 2].abs());
                                        pk_r = pk_r.max(wet[f * 2 + 1].abs());
                                    }
                                    tel.peak_l = pk_l;
                                    tel.peak_r = pk_r;
                                }

                                // Push processed Mic to Stream Mix & Mic FX ring buffers
                                rt_cb.mic_to_mix_prod.push_stereo(wet);
                                if cached_snap.mic_fx_enabled {
                                    rt_cb.mic_to_fx_prod.push_stereo(wet);
                                }
                                if metering {
                                    if let Ok(mut pm) = rt_cb.peaks.try_lock() {
                                        pm.insert("mic".into(), [pk_l, pk_r]);
                                    }
                                    if let Ok(mut dm) = rt_cb.dsp_tel.try_lock() {
                                        dm.insert("mic".into(), tel);
                                    }
                                }
                            }

                            // Zero-latency Direct Monitoring + Software Personal Mix directly to ASIO Out!
                            if use_out {
                                let listen_stream = cached_snap.monitor_stream;
                                let got = read_monitor(
                                    &rt_cb.sw_personal_cons, &rt_cb.sw_stream_cons,
                                    listen_stream, sw, sr,
                                );
                                // Soft de-click fade if a rare underrun occurred mid-buffer
                                if got > 0 && got < frames {
                                    let fade_n = got.min(32);
                                    for k in 0..fade_n {
                                        let idx = got - fade_n + k;
                                        let w = 1.0 - (k as f32 / fade_n as f32);
                                        sw[idx * 2] *= w;
                                        sw[idx * 2 + 1] *= w;
                                    }
                                }

                                // Stream monitoring already contains the processed mic and both
                                // master gains. Only Personal needs the low-latency direct input.
                                let target_mic_gain = if cached_snap.asio_input && !listen_stream {
                                    cached_snap.mic_personal_gain
                                } else {
                                    0.0
                                };
                                let mon_src: &[f32] = if cached_snap.monitor_fx { wet } else { dry };
                                let target_master_gain = if listen_stream {
                                    1.0
                                } else if cached_snap.master_personal_muted {
                                    0.0
                                } else {
                                    fader_gain(cached_snap.master_personal_level)
                                };

                                // Smooth per-sample gain ramps (eliminates fader/mute clicks!)
                                let inv_f = 1.0 / (frames.max(1) as f32);
                                let d_mic = (target_mic_gain - prev_mic_gain) * inv_f;
                                let d_mst = (target_master_gain - prev_master_gain) * inv_f;
                                let mut mg = prev_mic_gain;
                                let mut og = prev_master_gain;
                                for f in 0..frames {
                                    mg += d_mic;
                                    og += d_mst;
                                    asio_out[f * 2] = (sw[f * 2] + mon_src[f * 2] * mg) * og;
                                    asio_out[f * 2 + 1] = (sw[f * 2 + 1] + mon_src[f * 2 + 1] * mg) * og;
                                }
                                prev_mic_gain = target_mic_gain;
                                prev_master_gain = target_master_gain;

                                if !listen_stream {
                                    if let Ok(mut pdsp) = rt_cb.personal_dsp.try_lock() {
                                        pdsp.set_sample_rate(sr as f32);
                                        pdsp.set_params(&cached_snap.personal_dsp);
                                        let _ = pdsp.process_interleaved(&mut asio_out[..n]);
                                    }
                                }

                                if metering {
                                    let (mut out_l, mut out_r) = (0.0f32, 0.0f32);
                                    for f in 0..frames {
                                        out_l = out_l.max(asio_out[f * 2].abs());
                                        out_r = out_r.max(asio_out[f * 2 + 1].abs());
                                    }
                                    if let Ok(mut pm) = rt_cb.peaks.try_lock() {
                                        pm.insert("personal".into(), [out_l, out_r]);
                                    }
                                }
                            }
                        }),
                    );

                    self.asio_session = Some(session);
                    self.active_asio_cfg = Some((desired_asio.driver.clone(), desired_asio));
                }
            }
        }

        // 2. Reconcile WASAPI Mic fallback capture (if source_mode == "wasapi")
        let want_wasapi_mic = self.config.mic.source_mode == "wasapi"
            && !self.config.mic.wasapi_device_id.is_empty();
        let wasapi_mic_same = match (&self.wasapi_mic_cap, want_wasapi_mic) {
            (Some((id, _)), true) => *id == self.config.mic.wasapi_device_id,
            (None, false) => true,
            _ => false,
        };
        if !wasapi_mic_same {
            if let Some((_, old)) = self.wasapi_mic_cap.take() {
                old.shutdown();
            }
            if want_wasapi_mic {
                let id = self.config.mic.wasapi_device_id.clone();
                let stop = Arc::new(AtomicBool::new(false));
                let (prod, cons) = stereo_ring(4096);
                let rt_m = Arc::clone(&self.rt);
                let sr_m = Arc::clone(&self.engine_sr);
                let stop_m = Arc::clone(&stop);
                let h = spawn_device_capture(id.clone(), false, Arc::clone(&self.engine_sr), prod, Arc::clone(&stop));
                // Bridge WASAPI Mic through Mic DSP into mic_to_mix_prod & mic_to_fx_prod
                let bridge = thread::Builder::new()
                    .name("sona-wasapi-mic-dsp".into())
                    .spawn(move || {
                        let mut buf = vec![0.0f32; 256 * 2];
                        while !stop_m.load(Ordering::Relaxed) {
                            if cons.available_frames() >= 128 {
                                let n = cons.available_frames().min(256);
                                let slice = &mut buf[..n * 2];
                                cons.pop_stereo(slice);
                                let sr = sr_m.load(Ordering::Relaxed).max(48000) as f32;
                                let params_arc = rt_m.params.lock().unwrap().clone();
                                let mut tel = DspTelemetry::default();
                                if let Ok(mut dsp) = rt_m.mic_dsp.lock() {
                                    dsp.set_sample_rate(sr);
                                    dsp.set_params(&params_arc.mic.dsp);
                                    tel = process_fx(&mut dsp, rt_m.mic_vst.lock().ok(), slice);
                                }
                                rt_m.mic_to_mix_prod.push_stereo(slice);
                                if params_arc.master.mic_fx_enabled {
                                    rt_m.mic_to_fx_prod.push_stereo(slice);
                                }
                                if rt_m.metering.load(Ordering::Relaxed) {
                                    if let Ok(mut pm) = rt_m.peaks.try_lock() {
                                        pm.insert("mic".into(), [tel.peak_l, tel.peak_r]);
                                    }
                                    if let Ok(mut dm) = rt_m.dsp_tel.try_lock() {
                                        dm.insert("mic".into(), tel);
                                    }
                                }
                            } else {
                                thread::sleep(Duration::from_millis(2));
                            }
                        }
                        let _ = h.join();
                    })
                    .ok();
                self.wasapi_mic_cap = Some((
                    id,
                    CaptureTask {
                        stop,
                        handle: bridge,
                    },
                ));
            }
        }

        // 3. Reconcile WASAPI Personal Output (only when ASIO doesn't own Personal Output)
        let want_personal_wasapi = if !self.rt.asio_owns_personal_out.load(Ordering::Relaxed) {
            let dev = if self.config.master.active_monitor == 1
                && !self.config.master.personal_wasapi_b.is_empty()
            {
                self.config.master.personal_wasapi_b.clone()
            } else {
                self.config.master.personal_wasapi_a.clone()
            };
            if dev.is_empty() { None } else { Some(dev) }
        } else {
            None
        };
        reconcile_render_task(
            &mut self.personal_render,
            &self.personal_out_prod,
            want_personal_wasapi,
            &self.engine_sr,
        );

        // 4. Reconcile WASAPI Stream Mix Output
        let want_stream = if self.config.master.stream_output_device.is_empty() {
            None
        } else {
            Some(self.config.master.stream_output_device.clone())
        };
        reconcile_render_task(
            &mut self.stream_render,
            &self.stream_out_prod,
            want_stream,
            &self.engine_sr,
        );

        // 4b. Reconcile WASAPI Music Mix Output (dedicated music track for OBS Live-only / non-VOD)
        let want_music = if self.config.master.music_output_device.is_empty() {
            None
        } else {
            Some(self.config.master.music_output_device.clone())
        };
        reconcile_render_task(
            &mut self.music_render,
            &self.music_out_prod,
            want_music,
            &self.engine_sr,
        );

        // 5. Reconcile WASAPI Mic FX Output
        let want_mic_fx = if self.config.master.mic_fx_enabled
            && !self.config.master.mic_fx_output_device.is_empty()
        {
            Some(self.config.master.mic_fx_output_device.clone())
        } else {
            None
        };
        reconcile_render_task(
            &mut self.mic_fx_render,
            &self.mic_fx_out_prod,
            want_mic_fx,
            &self.engine_sr,
        );

        // 6. Reconcile per-channel WASAPI captures
        self.reconcile_channel_captures();
    }

    fn master_wants_asio(&self) -> bool {
        self.config.master.personal_output_mode == "asio" && self.config.master.active_monitor == 0
    }

    fn reconcile_channel_captures(&mut self) {
        // Collect all .exe apps explicitly assigned to any visible channel so the
        // "Система" catch-all channel cleanly excludes them (no double audio across channels!).
        let mut all_assigned_apps: HashSet<String> = HashSet::new();
        for i in 0..self.config.visible_count.min(MAX_CHANNELS) {
            for app in &self.config.channels[i].apps {
                all_assigned_apps.insert(app.to_lowercase());
            }
        }

        // All channels in one reconciliation pass share the same process tree.
        let processes = std::cell::OnceCell::new();
        for i in 0..MAX_CHANNELS {
            let active_ch = i < self.config.visible_count;
            let mut desired_keys: HashSet<String> = HashSet::new();

            if active_ch {
                let ch = &self.config.channels[i];
                let has_cable = !ch.virtual_cable_id.is_empty();

                // 1) Virtual Cable attached to this channel -> Capture cable via WASAPI Loopback
                //    AND automatically route assigned apps in Windows to this virtual cable!
                if has_cable {
                    desired_keys.insert(format!("loop:{}", ch.virtual_cable_id));
                    if !ch.apps.is_empty() {
                        for pid in select_root_pids_for_apps(processes.get_or_init(snapshot_processes), &ch.apps) {
                            let need_route = self
                                .routed_pids
                                .get(&pid)
                                .map(|cur| cur != &ch.virtual_cable_id)
                                .unwrap_or(true);
                            if need_route
                                && route_pid_to_render_device(pid, &ch.virtual_cable_id).is_ok()
                            {
                                self.routed_pids.insert(pid, ch.virtual_cable_id.clone());
                            }
                        }
                    }
                } else if !ch.apps.is_empty() {
                    // Direct Windows 11 WASAPI Process Loopback for assigned apps
                    for pid in select_root_pids_for_apps(processes.get_or_init(snapshot_processes), &ch.apps) {
                        desired_keys.insert(format!("pid:{}", pid));
                    }
                }
                // 2) Device sources (Capture or Render Loopback)
                for d in &ch.devices {
                    let prefix = if d.kind == "input" { "in:" } else { "loop:" };
                    desired_keys.insert(format!("{}{}", prefix, d.id));
                }
                // 3) System catch-all: explicit loopback device OR all active audio apps NOT in other channels!
                if ch.system_catchall && !has_cable {
                    if !self.config.master.system_loopback_device.is_empty() {
                        desired_keys.insert(format!(
                            "loop:{}",
                            self.config.master.system_loopback_device
                        ));
                    } else {
                        for pid in find_unassigned_audio_pids(processes.get_or_init(snapshot_processes), &all_assigned_apps) {
                            desired_keys.insert(format!("pid:{}", pid));
                        }
                    }
                }
            }

            let map = &mut self.channel_captures[i];
            let to_remove: Vec<String> = map
                .keys()
                .filter(|k| !desired_keys.contains(*k))
                .cloned()
                .collect();
            for k in to_remove {
                if let Ok(mut rings) = self.mix_channel_rings.lock() {
                    rings[i].remove(&k);
                }
                if let Some(task) = map.remove(&k) {
                    task.shutdown();
                }
            }

            for k in desired_keys {
                if map.contains_key(&k) {
                    continue;
                }
                let stop = Arc::new(AtomicBool::new(false));
                let (prod, cons) = stereo_ring(16384);
                let handle = if let Some(pid_s) = k.strip_prefix("pid:") {
                    if let Ok(pid) = pid_s.parse::<u32>() {
                        Some(spawn_process_loopback_capture(
                            pid,
                            false,
                            Arc::clone(&self.engine_sr),
                            prod,
                            Arc::clone(&stop),
                        ))
                    } else {
                        None
                    }
                } else if let Some(pid_s) = k.strip_prefix("sys_excl:") {
                    if let Ok(pid) = pid_s.parse::<u32>() {
                        Some(spawn_process_loopback_capture(
                            pid,
                            true,
                            Arc::clone(&self.engine_sr),
                            prod,
                            Arc::clone(&stop),
                        ))
                    } else {
                        None
                    }
                } else if let Some(dev_id) = k.strip_prefix("in:") {
                    Some(spawn_device_capture(
                        dev_id.to_string(),
                        false,
                        Arc::clone(&self.engine_sr),
                        prod,
                        Arc::clone(&stop),
                    ))
                } else if let Some(dev_id) = k.strip_prefix("loop:") {
                    Some(spawn_device_capture(
                        dev_id.to_string(),
                        true,
                        Arc::clone(&self.engine_sr),
                        prod,
                        Arc::clone(&stop),
                    ))
                } else {
                    None
                };

                if let Some(h) = handle {
                    if let Ok(mut rings) = self.mix_channel_rings.lock() {
                        rings[i].insert(k.clone(), JitterRingConsumer::new(cons));
                    }
                    map.insert(
                        k,
                        CaptureTask {
                            stop,
                            handle: Some(h),
                        },
                    );
                }
            }
        }
    }

    pub fn shutdown(&mut self) {
        self.save_config();
        self.gui_host.close_all();

        if let Some(asio) = self.asio_session.take() {
            asio.stop();
        }
        if let Some((_, mic)) = self.wasapi_mic_cap.take() {
            mic.shutdown();
        }
        self.mix_stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.mix_handle.take() {
            let _ = h.join();
        }
        for i in 0..MAX_CHANNELS {
            for (_, task) in self.channel_captures[i].drain() {
                task.shutdown();
            }
        }
        if let Some(r) = self.personal_render.take() {
            r.shutdown();
        }
        if let Some(r) = self.stream_render.take() {
            r.shutdown();
        }
        if let Some(r) = self.music_render.take() {
            r.shutdown();
        }
        if let Some(r) = self.mic_fx_render.take() {
            r.shutdown();
        }
        if let Ok(mut v) = self.rt.mic_vst.lock() {
            v.clear();
        }
        for i in 0..MAX_CHANNELS {
            if let Ok(mut v) = self.rt.ch_vst[i].lock() {
                v.clear();
            }
        }
    }
}

impl Drop for SonaEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn reconcile_render_task(
    slot: &mut Option<RenderTask>,
    shared_prod: &Arc<Mutex<Option<RingProducer>>>,
    desired_dev: Option<String>,
    engine_sr: &Arc<AtomicU32>,
) {
    let same = match (slot.as_ref(), desired_dev.as_ref()) {
        (Some(r), Some(d)) => r.device_id == *d,
        (None, None) => true,
        _ => false,
    };
    if same {
        return;
    }

    if let Ok(mut p) = shared_prod.lock() {
        *p = None;
    }
    if let Some(old) = slot.take() {
        old.shutdown();
    }

    if let Some(dev_id) = desired_dev {
        let stop = Arc::new(AtomicBool::new(false));
        let err = Arc::new(Mutex::new(None));
        let (prod, cons) = stereo_ring(8192);
        let h = spawn_wasapi_render(
            dev_id.clone(),
            cons,
            Arc::clone(engine_sr),
            Arc::clone(&stop),
            Arc::clone(&err),
        );
        if let Ok(mut p) = shared_prod.lock() {
            *p = Some(prod.clone());
        }
        *slot = Some(RenderTask {
            device_id: dev_id,
            stop,
            handle: Some(h),
            _producer: prod,
            err,
        });
    }
}

fn spawn_mix_thread(
    stop: Arc<AtomicBool>,
    engine_sr: Arc<AtomicU32>,
    rt: Arc<RtSharedState>,
    channel_rings: Arc<Mutex<Vec<HashMap<String, JitterRingConsumer>>>>,
    mic_to_mix_cons: RingConsumer,
    mic_to_fx_cons: RingConsumer,
    sw_personal_prod: RingProducer,
    sw_stream_prod: RingProducer,
    personal_out_prod: Arc<Mutex<Option<RingProducer>>>,
    stream_out_prod: Arc<Mutex<Option<RingProducer>>>,
    music_out_prod: Arc<Mutex<Option<RingProducer>>>,
    mic_fx_out_prod: Arc<Mutex<Option<RingProducer>>>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("sona-mix".into())
        .spawn(move || {
            let _pro_guard = ProAudioThreadGuard::enter();
            const BLOCK: usize = 128;
            let mut ch_buf = vec![0.0f32; BLOCK * 2];
            let mut mic_buf = vec![0.0f32; BLOCK * 2];
            let mut fx_buf = vec![0.0f32; BLOCK * 2];
            let mut personal_sum = vec![0.0f32; BLOCK * 2];
            let mut stream_sum = vec![0.0f32; BLOCK * 2];
            let mut music_sum = vec![0.0f32; BLOCK * 2];
            let channel_keys: [String; MAX_CHANNELS] = std::array::from_fn(|i| format!("ch{}", i));
            let mut peak_updates: Vec<(&str, [f32; 2])> = Vec::with_capacity(MAX_CHANNELS + 4);
            let mut tel_updates: Vec<(&str, DspTelemetry)> = Vec::with_capacity(MAX_CHANNELS);
            let mut monitor_live_sum = vec![0.0f32; BLOCK * 2];

            let mut next_tick = Instant::now();

            while !stop.load(Ordering::Relaxed) {
                let sr = engine_sr.load(Ordering::Relaxed).max(44100);
                let asio_owns_p = rt.asio_owns_personal_out.load(Ordering::Relaxed);
                let asio_blk = rt.asio_buf_frames.load(Ordering::Relaxed).max(64);

                // When ASIO owns the Personal output, pace directly to the ASIO hardware clock
                // by keeping `sw_personal` cleanly topped up to a glitch-free jitter target
                // (~2x ASIO buffer, min 512 frames = 10.6ms). Zero timer drift, zero underruns!
                if asio_owns_p {
                    let target_buf = (asio_blk * 2).max(512);
                    if sw_personal_prod.buffered_frames() >= target_buf {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    next_tick = Instant::now();
                } else {
                    let block_dur = Duration::from_secs_f64((BLOCK as f64) / (sr as f64));
                    next_tick += block_dur;
                    let now = Instant::now();
                    if next_tick > now {
                        thread::sleep(next_tick - now);
                    } else if now.duration_since(next_tick) > Duration::from_millis(40) {
                        next_tick = now;
                    }
                }

                // Zero-allocation Arc clone of current mixer params (never clones Strings/Vecs/VST states!)
                let params = rt.params.lock().unwrap().clone();
                let mic_cfg = &params.mic;
                let channels = &params.channels;
                let master_cfg = &params.master;
                let vis_count = params.visible_count;
                let any_solo = params.any_solo;

                personal_sum.fill(0.0);
                stream_sum.fill(0.0);
                music_sum.fill(0.0);

                let metering = rt.metering.load(Ordering::Relaxed);
                peak_updates.clear();
                tel_updates.clear();

                // 1. Mix Software/Device Channels 0..vis_count using adaptive jitter buffering
                //    (~20 ms pre-roll = 2 WASAPI 10 ms packets) so bursty notifications/Telegram
                //    never lock into 100 Hz underrun chopping.
                if let Ok(mut rings) = channel_rings.lock() {
                    let pkt_frames = (sr as usize + 99) / 100; // 10 ms WASAPI engine period
                    let prefill_frames = (pkt_frames * 2).max(asio_blk + pkt_frames);
                    let max_frames = (pkt_frames * 6).max(prefill_frames * 3);
                    let max_wait_blocks = ((sr as usize / 40) / BLOCK).max(10) as u32;
                    for i in 0..vis_count.min(MAX_CHANNELS) {
                        ch_buf.fill(0.0);
                        for cons in rings[i].values_mut() {
                            cons.pop_add_stereo(
                                &mut ch_buf,
                                1.0,
                                prefill_frames,
                                max_frames,
                                max_wait_blocks,
                            );
                        }

                        // Built-in DSP
                        let mut tel = DspTelemetry::default();
                        if let Ok(mut dsp) = rt.ch_dsp[i].lock() {
                            dsp.set_sample_rate(sr as f32);
                            dsp.set_params(&channels[i].dsp);
                            tel = process_fx(&mut dsp, rt.ch_vst[i].lock().ok(), &mut ch_buf);
                        }

                        if metering {
                            let (mut pl, mut pr) = (0.0f32, 0.0f32);
                            for f in 0..BLOCK {
                                pl = pl.max(ch_buf[f * 2].abs());
                                pr = pr.max(ch_buf[f * 2 + 1].abs());
                            }
                            tel.peak_l = pl;
                            tel.peak_r = pr;
                            peak_updates.push((&channel_keys[i], [pl, pr]));
                            tel_updates.push((&channel_keys[i], tel));
                        }

                        let StripGains { personal: g_p, stream: g_s, music: g_m } =
                            StripGains::channel(&channels[i], any_solo);

                        if g_p > 0.0 {
                            for s in 0..BLOCK * 2 {
                                personal_sum[s] += ch_buf[s] * g_p;
                            }
                        }
                        if g_s > 0.0 {
                            for s in 0..BLOCK * 2 {
                                stream_sum[s] += ch_buf[s] * g_s;
                            }
                        }
                        if g_m > 0.0 {
                            for s in 0..BLOCK * 2 {
                                music_sum[s] += ch_buf[s] * g_m;
                            }
                        }
                    }
                }

                // 2. ASIO input is monitored directly only when ASIO also owns Personal.
                let mic_drift_max = (sr as usize / 12).max(BLOCK * 12);
                if mic_to_mix_cons.available_frames() > mic_drift_max {
                    mic_to_mix_cons.trim_to((sr as usize / 45).max(BLOCK * 4));
                }
                mic_to_mix_cons.pop_stereo(&mut mic_buf);

                let gains = StripGains::mic(mic_cfg, any_solo);
                let direct_asio = asio_owns_p && mic_cfg.source_mode == "asio";
                for s in 0..BLOCK * 2 {
                    stream_sum[s] += mic_buf[s] * gains.stream;
                    music_sum[s] += mic_buf[s] * gains.music;
                    if !direct_asio {
                        personal_sum[s] += mic_buf[s] * gains.personal;
                    }
                }

                // 4. Master Stream DSP + Fader -> WASAPI Stream Output
                let s_master_g = if master_cfg.stream_muted {
                    0.0
                } else {
                    fader_gain(master_cfg.stream_level)
                };
                for s in 0..BLOCK * 2 {
                    stream_sum[s] *= s_master_g;
                }
                if let Ok(mut sdsp) = rt.stream_dsp.try_lock() {
                    sdsp.set_sample_rate(sr as f32);
                    sdsp.set_params(&master_cfg.stream_dsp);
                    let _ = sdsp.process_interleaved(&mut stream_sum);
                }
                if metering {
                    let (mut sl, mut sr_pk) = (0.0f32, 0.0f32);
                    for f in 0..BLOCK {
                        sl = sl.max(stream_sum[f * 2].abs());
                        sr_pk = sr_pk.max(stream_sum[f * 2 + 1].abs());
                    }
                    peak_updates.push(("stream", [sl, sr_pk]));
                }

                if let Ok(guard) = stream_out_prod.try_lock() {
                    if let Some(ref prod) = *guard {
                        prod.push_stereo(&stream_sum);
                    }
                }

                // 4b. Master Music Mix DSP + Fader -> WASAPI Music Output (separate track for OBS Live-only!)
                let m_master_g = if master_cfg.music_muted {
                    0.0
                } else {
                    fader_gain(master_cfg.music_level)
                };
                for s in 0..BLOCK * 2 {
                    music_sum[s] *= m_master_g;
                }
                if let Ok(mut mdsp) = rt.music_dsp.try_lock() {
                    mdsp.set_sample_rate(sr as f32);
                    mdsp.set_params(&master_cfg.music_dsp);
                    let _ = mdsp.process_interleaved(&mut music_sum);
                }
                if metering {
                    let (mut ml, mut mr_pk) = (0.0f32, 0.0f32);
                    for f in 0..BLOCK {
                        ml = ml.max(music_sum[f * 2].abs());
                        mr_pk = mr_pk.max(music_sum[f * 2 + 1].abs());
                    }
                    peak_updates.push(("music", [ml, mr_pk]));
                }
                if let Ok(guard) = music_out_prod.try_lock() {
                    if let Some(ref prod) = *guard {
                        prod.push_stereo(&music_sum);
                    }
                }

                // Monitor the same post-master Stream + Music signals on ASIO and WASAPI.
                if asio_owns_p || master_cfg.monitor_stream {
                    for s in 0..BLOCK * 2 {
                        monitor_live_sum[s] = (stream_sum[s] + music_sum[s]).clamp(-1.0, 1.0);
                    }
                }
                if asio_owns_p {
                    sw_personal_prod.push_stereo(&personal_sum);
                    sw_stream_prod.push_stereo(&monitor_live_sum);
                } else {
                    let out_slice: &mut [f32] = if master_cfg.monitor_stream {
                        &mut monitor_live_sum
                    } else {
                        let p_master_g = if master_cfg.personal_muted {
                            0.0
                        } else {
                            fader_gain(master_cfg.personal_level)
                        };
                        for s in 0..BLOCK * 2 {
                            personal_sum[s] *= p_master_g;
                        }
                        if let Ok(mut pdsp) = rt.personal_dsp.try_lock() {
                            pdsp.set_sample_rate(sr as f32);
                            pdsp.set_params(&master_cfg.personal_dsp);
                            let _ = pdsp.process_interleaved(&mut personal_sum);
                        }
                        &mut personal_sum
                    };
                    if metering {
                        let (mut pl, mut pr) = (0.0f32, 0.0f32);
                        for f in 0..BLOCK {
                            pl = pl.max(out_slice[f * 2].abs());
                            pr = pr.max(out_slice[f * 2 + 1].abs());
                        }
                        peak_updates.push(("personal", [pl, pr]));
                    }
                    if let Ok(guard) = personal_out_prod.try_lock() {
                        if let Some(ref prod) = *guard {
                            prod.push_stereo(out_slice);
                        }
                    }
                }

                // 6. Dedicated Mic FX Output Bus (for Discord / Zoom / Calls)
                if master_cfg.mic_fx_enabled {
                    mic_to_fx_cons.trim_to((sr as usize / 35).max(BLOCK * 3));
                    mic_to_fx_cons.pop_stereo(&mut fx_buf);
                    let peaks = render_mic_fx(mic_cfg, master_cfg, &mut fx_buf);
                    peak_updates.push(("mic_fx", peaks));
                    if let Ok(guard) = mic_fx_out_prod.try_lock() {
                        if let Some(ref prod) = *guard {
                            prod.push_stereo(&fx_buf);
                        }
                    }
                }

                if !metering { continue; }
                // Publish telemetry without blocking
                if let Ok(mut pm) = rt.peaks.try_lock() {
                    for &(k, v) in &peak_updates {
                        if let Some(value) = pm.get_mut(k) {
                            *value = v;
                        } else {
                            pm.insert(k.to_owned(), v);
                        }
                    }
                }
                if let Ok(mut dm) = rt.dsp_tel.try_lock() {
                    for &(k, v) in &tel_updates {
                        if let Some(value) = dm.get_mut(k) {
                            *value = v;
                        } else {
                            dm.insert(k.to_owned(), v);
                        }
                    }
                }
            }
        })
        .expect("spawn mix thread")
}

fn load_or_migrate_config(path: &Path) -> SonaConfig {
    let Ok(raw) = fs::read_to_string(path) else {
        return SonaConfig::default();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return SonaConfig::default();
    };
    if val.get("version").and_then(|v| v.as_u64()) == Some(2) {
        if let Ok(cfg) = serde_json::from_value::<SonaConfig>(val.clone()) {
            return cfg;
        }
    }
    // Migrate legacy v1 Sona / Wave Link profile (keep MIDI bindings, port, labels, apps, echo!)
    let mut cfg = SonaConfig::default();
    if let Some(port) = val.get("port").and_then(|v| v.as_str()) {
        cfg.port = port.to_string();
    }
    if let Some(bindings) = val.get("bindings") {
        cfg.bindings = bindings.clone();
    }
    if let Some(echo) = val.get("echo") {
        cfg.echo = echo.clone();
    }
    if let Some(cnt) = val.get("count").and_then(|v| v.as_u64()) {
        cfg.visible_count = (cnt as usize).clamp(1, MAX_CHANNELS);
    }
    if let Some(labels) = val.get("labels").and_then(|v| v.as_array()) {
        for (i, l) in labels.iter().take(MAX_CHANNELS).enumerate() {
            if let Some(s) = l.as_str() {
                if !s.trim().is_empty() {
                    cfg.channels[i].name = s.trim().to_string();
                }
            }
        }
    }
    if let Some(apps) = val.get("channelApps").and_then(|v| v.as_array()) {
        for (i, arr) in apps.iter().take(MAX_CHANNELS).enumerate() {
            if let Some(list) = arr.as_array() {
                let parsed: Vec<String> = list
                    .iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect();
                if !parsed.is_empty() {
                    cfg.channels[i].apps = parsed;
                    cfg.channels[i].system_catchall = false;
                }
            }
        }
    }
    cfg
}

fn merge_json(base: &mut Value, patch: &Value) {
    if let (Some(bo), Some(po)) = (base.as_object_mut(), patch.as_object()) {
        for (k, v) in po {
            if k == "index" {
                continue;
            }
            if v.is_object() && bo.get(k).map(|x| x.is_object()).unwrap_or(false) {
                merge_json(bo.get_mut(k).unwrap(), v);
            } else {
                bo.insert(k.clone(), v.clone());
            }
        }
    }
}
