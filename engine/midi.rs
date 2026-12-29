use crate::controls::{decode, pitch};
use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default, Clone)]
pub struct MidiShared {
    pub preferred_port: String,
    pub positions: Vec<Option<f64>>,
    pub leds: Vec<bool>,
    pub feedback_seq: u64,
}

pub fn run_midi_loop<F>(stop: Arc<AtomicBool>, shared: Arc<Mutex<MidiShared>>, emit: F)
where
    F: Fn(serde_json::Value) + Send + Sync + 'static,
{
    let emit = Arc::new(emit);
    let mut active_name: Option<String> = None;
    let mut in_conn: Option<MidiInputConnection<()>> = None;
    let mut out_conn: Option<MidiOutputConnection> = None;
    let mut last_pref = String::new();
    let mut sent_pos: Vec<Option<f64>> = Vec::new();
    let mut sent_leds: Vec<bool> = Vec::new();
    let mut seen_seq: u64 = u64::MAX;
    let mut next_scan = Instant::now();
    let mut next_out_retry = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        let snapshot = {
            let state = shared.lock().unwrap();
            let unchanged = now < next_scan && state.preferred_port == last_pref
                && out_conn.is_some() && state.feedback_seq == seen_seq
                && state.positions == sent_pos && state.leds == sent_leds;
            if unchanged {
                drop(state);
                std::thread::sleep(Duration::from_millis(8));
                continue;
            }
            state.clone()
        };

        if now >= next_scan || snapshot.preferred_port != last_pref {
            next_scan = now + Duration::from_secs(1);
            last_pref = snapshot.preferred_port.clone();

            match MidiInput::new("Sona Scan") {
                Ok(scanner) => {
                    let ports: Vec<String> = scanner
                        .ports()
                        .iter()
                        .filter_map(|p| scanner.port_name(p).ok())
                        .collect();

                    let wanted = if !last_pref.is_empty() {
                        Some(last_pref.clone())
                    } else {
                        ports.iter().find(|p| p.starts_with("SMC-Mixer")).cloned()
                    };

                    if let Some(ref cur) = active_name {
                        if Some(cur) != wanted.as_ref() || !ports.contains(cur) {
                            in_conn = None;
                            active_name = None;
                        }
                    }

                    if active_name.is_none() {
                        if let Some(ref target) = wanted {
                            if let Some(idx) = ports.iter().position(|p| p == target) {
                                if let Ok(midi_in) = MidiInput::new("Sona In") {
                                    let in_ports = midi_in.ports();
                                    if let Some(port) = in_ports.get(idx) {
                                        let cb_emit = Arc::clone(&emit);
                                        match midi_in.connect(
                                            port,
                                            "sona-in",
                                            move |_ts, msg, _| {
                                                if let Some((key, val)) = decode(msg) {
                                                    cb_emit(json!({ "midi": [key, val] }));
                                                }
                                            },
                                            (),
                                        ) {
                                            Ok(conn) => {
                                                in_conn = Some(conn);
                                                active_name = Some(target.clone());
                                            }
                                            Err(err) => {
                                                emit(json!({
                                                    "ports": ports,
                                                    "active": serde_json::Value::Null,
                                                    "warning": format!("MIDI: {}", err)
                                                }));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    emit(json!({ "ports": ports, "active": active_name }));
                }
                Err(err) => {
                    in_conn = None;
                    active_name = None;
                    emit(json!({
                        "ports": [],
                        "active": serde_json::Value::Null,
                        "warning": err.to_string()
                    }));
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
        }

        let is_smc = active_name
            .as_deref()
            .map(|n| n.contains("SMC-Mixer"))
            .unwrap_or(false);

        if is_smc && now >= next_out_retry {
            if out_conn.is_none() {
                if let Ok(midi_out) = MidiOutput::new("Sona Out") {
                    let out_ports = midi_out.ports();
                    let names: Vec<String> = out_ports
                        .iter()
                        .map(|p| midi_out.port_name(p).unwrap_or_default())
                        .collect();
                    let found_idx = names
                        .iter()
                        .position(|p| p.starts_with("SMC-Mixer"))
                        .or_else(|| names.iter().position(|p| p.contains("SMC-Mixer")));
                    if let Some(idx) = found_idx {
                        match midi_out.connect(&out_ports[idx], "sona-out") {
                            Ok(conn) => {
                                out_conn = Some(conn);
                                sent_pos.clear();
                                sent_leds.clear();
                            }
                            Err(_) => {
                                next_out_retry = now + Duration::from_secs(5);
                                emit(json!({ "warning": "Выход SMC-Mixer недоступен" }));
                            }
                        }
                    } else {
                        next_out_retry = now + Duration::from_secs(5);
                        emit(json!({ "warning": "Выход SMC-Mixer недоступен" }));
                    }
                }
            }

            if let Some(conn) = out_conn.as_mut() {
                if snapshot.feedback_seq != seen_seq {
                    seen_seq = snapshot.feedback_seq;
                    sent_pos.clear();
                    sent_leds.clear();
                }

                let mut failed = false;
                if snapshot.positions != sent_pos {
                    for (i, val) in snapshot.positions.iter().take(8).enumerate() {
                        if let Some(v) = val {
                            let prev = sent_pos.get(i).copied().flatten();
                            if prev != Some(*v) && conn.send(&pitch(i as u8, *v)).is_err() {
                                failed = true;
                                break;
                            }
                        }
                    }
                    if !failed {
                        sent_pos = snapshot.positions.clone();
                    }
                }

                if !failed && snapshot.leds != sent_leds {
                    for (note, &on) in snapshot.leds.iter().take(32).enumerate() {
                        let prev = sent_leds.get(note).copied();
                        if prev != Some(on)
                            && conn.send(&[0x90, note as u8, if on { 127 } else { 0 }]).is_err()
                        {
                            failed = true;
                            break;
                        }
                    }
                    if !failed {
                        sent_leds = snapshot.leds.clone();
                    }
                }

                if failed {
                    out_conn = None;
                    next_out_retry = now + Duration::from_secs(5);
                    emit(json!({ "warning": "Выход SMC-Mixer недоступен" }));
                }
            }
        } else if !is_smc && out_conn.is_some() {
            out_conn = None;
        }

        std::thread::sleep(Duration::from_millis(if is_smc { 8 } else { 80 }));
    }

    drop(in_conn);
    drop(out_conn);
}
