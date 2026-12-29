const MIX: [&str; 2] = ["personal_level", "stream_level"];
use super::*;

pub(super) fn binding_slot(s: &str) -> Option<(usize, usize)> {
    let (id, t) = s.split_once(':')?;
    let i = if id == "mic" {
        0
    } else {
        id.strip_prefix("ch")
            .unwrap_or(id)
            .parse::<usize>()
            .ok()?
            .checked_add(1)?
    };
    let t = t.parse().ok()?;
    (i <= 8 && t <= 6).then_some((i, t))
}
fn daw(key: &str, enabled: bool) -> Option<(usize, usize, bool, bool)> {
    if let Some(p) = key.strip_prefix("Pitch ") {
        let i = p.parse::<usize>().ok()?.checked_sub(1)?;
        return (i < 8).then_some((i, 1, false, false));
    }
    if let Some(p) = key.strip_prefix("Note 1/") {
        let n = p.parse::<usize>().ok()?;
        return Some((n % 8, *[4, 3, 2, 5].get(n / 8)?, false, true));
    }
    if enabled {
        let n = key
            .strip_prefix("CC 1/")?
            .parse::<usize>()
            .ok()?
            .checked_sub(16)?;
        return (n < 8).then_some((n, 0, true, false));
    }
    None
}
impl Ui {
    pub(super) fn level(&self, i: usize, l: usize) -> f64 {
        num(&strip(&self.cfg, i)[MIX[l]])
    }
    pub(super) fn feedback(&self, force: bool) {
        let mut m = self.midi.lock().unwrap();
        m.positions = (0..8)
            .map(|i| (i <= self.count()).then(|| self.level(i, 0)))
            .collect();
        m.leds = vec![false; 32];
        for i in 0..=self.count().min(7) {
            let obj = strip(&self.cfg, i);
            let [personal, right] = muted_lanes(obj);
            m.leds[i] = right;
            m.leds[8 + i] = flag(&obj["solo"]);
            m.leds[16 + i] = personal && right;
            m.leds[24 + i] = personal;
        }
        if force {
            m.feedback_seq = m.feedback_seq.wrapping_add(1)
        }
    }
    fn patch_strip(&mut self, i: usize, mut patch: V) {
        if i > self.count() {
            return;
        }
        let obj = if i == 0 {
            &mut self.cfg["mic"]
        } else {
            &mut self.cfg["channels"][i - 1]
        };
        for (k, v) in patch.as_object().unwrap() {
            obj[k] = v.clone()
        }
        let payload = if i == 0 {
            json!({"mic":patch})
        } else {
            patch["index"] = json!(i - 1);
            json!({"channel":patch})
        };
        self.send(Cmd::Patch(payload));
        self.feedback(false)
    }
    pub(super) fn set_level(&mut self, i: usize, l: usize, pct: f64) {
        if i > self.count() {
            return;
        }
        let v = pct.round().clamp(0., 100.);
        let delta = v - (self.level(i, l) * 100.).round();
        if delta == 0. {
            return;
        }
        let mut patch = json!({});
        patch[MIX[l]] = json!(v / 100.);
        self.slider_deltas.insert(format!("fader:{i}:{l}"), v);
        if flag(&strip(&self.cfg, i)["linked"]) {
            let other = 1 - l;
            let other_v = ((self.level(i, other) * 100.).round() + delta).clamp(0., 100.);
            patch[MIX[other]] = json!(other_v / 100.);
            self.slider_deltas
                .insert(format!("fader:{i}:{other}"), other_v);
        }
        // The JUCE backing surface caches the mute lights and meter layout.
        // Rebuild only on transitions, including a linked lane hitting zero.
        let mute_state = |obj: &V| (muted_lanes(obj), i == 0 && mic_fx_blocked(obj));
        let before = mute_state(strip(&self.cfg, i));
        self.patch_strip(i, patch);
        self.full_dirty |= before != mute_state(strip(&self.cfg, i));
    }
    fn button(&mut self, i: usize, t: usize) {
        let obj = strip(&self.cfg, i);
        let p = flag(&obj["personal_muted"]);
        let s = flag(&obj["stream_muted"]);
        let patch = match t {
            2 => json!({"strip_muted":!flag(&obj["strip_muted"])}),
            3 => json!({"solo":!flag(&obj["solo"])}),
            4 => json!({"stream_muted":!s}),
            5 if i == 0 => json!({"personal_muted":!p,"direct_monitor":p}),
            5 => json!({"personal_muted":!p}),
            6 => json!({"music_send":!flag(&obj["music_send"])}),
            _ => return,
        };
        self.patch_strip(i, patch)
    }
    pub(super) fn arm(&mut self, i: usize, t: usize) {
        self.armed = Some((i, t));
        self.seen.clear();
        self.status = "Подвигайте регулятор или нажмите кнопку MIDI".into()
    }
    fn unbind_slot(&mut self, target: (usize, usize)) {
        if let Some(b) = self.cfg["bindings"].as_object_mut() {
            b.retain(|_, v| binding_slot(txt(&v["slot"])) != Some(target))
        }
    }
    fn bindings_changed(&self) {
        self.send(Cmd::Patch(json!({"bindings":self.cfg["bindings"]})))
    }
    pub(super) fn incoming(&mut self, key: &str, v: f64) -> bool {
        let old = self.prev.insert(key.into(), v);
        self.status = format!(
            "{key}    ·    {:.0}",
            v * if key.starts_with("Pitch") {
                16383.
            } else {
                127.
            }
        );
        self.status_dirty = true;
        if self.learn {
            let Some((i, t)) = self.armed else { return false };
            if self.seen.contains(key) {
                return false;
            }
            let momentary = self.momentary || key.starts_with("Note");
            if t < 2 {
                if key.starts_with("Note") {
                    return false;
                }
            } else if key.starts_with("Pitch")
                || !(v == 0. || v == 1.)
                || if momentary {
                    v == 0. || old.unwrap_or_default() > 0.
                } else {
                    old == Some(v)
                }
            {
                return false;
            }
            self.unbind_slot((i, t));
            let slot = format!("{}:{t}", sid(i));
            let b = if t < 2 {
                json!({"slot":slot,"relative":self.relative&&key.starts_with("CC")})
            } else {
                json!({"slot":slot,"momentary":momentary})
            };
            if !self.cfg["bindings"].is_object() {
                self.cfg["bindings"] = json!({})
            }
            self.cfg["bindings"][key] = b;
            self.bindings_changed();
            self.seen.insert(key.into());
            self.armed = (self.series && i < self.count()).then_some((i + 1, t));
            self.status = format!("Назначено   ·   {key}");
            return true;
        }
        let b = &self.cfg["bindings"][key];
        let (i, t, relative, momentary) = if let Some((i, t)) = binding_slot(txt(&b["slot"])) {
            (
                i,
                t,
                flag(&b["relative"]),
                b["momentary"].as_bool().unwrap_or(key.starts_with("Note")),
            )
        } else if let Some(b) = daw(key, self.daw) {
            if !self.daw {
                self.daw = true;
                self.feedback(true)
            }
            b
        } else {
            return false;
        };
        if i > self.count() {
            return false;
        }
        if t >= 2 {
            if if momentary {
                v > 0. && old.unwrap_or_default() == 0.
            } else {
                old != Some(v)
            } {
                self.button(i, t);
                return true;
            }
            return false;
        }
        let l = 1 - t;
        let cur = (self.level(i, l) * 100.).round();
        let mut x = v * 100.;
        if relative {
            let n = (v * 127.).round() as i32;
            if n == 0 || n == 64 {
                return false;
            }
            let step = if n < 64 {
                n
            } else if n >= 96 {
                n - 128
            } else {
                64 - n
            };
            x = cur + step as f64;
        } else if (x - cur).abs() > 2.5
            && old.map_or(true, |o| {
                (o * 100.).round() != cur && (o * 100. - cur) * (x - cur) > 0.
            })
        {
            self.status = format!("{key}   ·   Подхват   {x:.0}%  →  {cur:.0}%");
            return false;
        }
        self.set_level(i, l, x);
        false
    }
    fn save_echo(&mut self) {
        let e = self.echo.lock().unwrap();
        let p = json!({"target":e.target,"strict":e.strict,"apps":e.apps});
        self.cfg["echo"] = p.clone();
        self.send(Cmd::Patch(json!({"echo":p})))
    }
    pub(super) fn write(&mut self, p: &str, v: V) {
        if p == "/mic/direct_monitor" {
            self.patch_strip(0, json!({"direct_monitor":flag(&v),"personal_muted":!flag(&v)}));
            return;
        }
        if p == "@target" {
            self.echo.lock().unwrap().target = txt(&v).into();
            self.save_echo();
            return;
        }
        if let Some(exe) = p.strip_prefix("@app:") {
            self.send(Cmd::AssignApp {
                exe: exe.into(),
                channel_idx: v.as_u64().map(|n| n as usize),
            });
            return;
        }
        let Some(dest) = self.cfg.pointer_mut(p) else {
            return;
        };
        *dest = v.clone();
        let mut fields = p.trim_start_matches('/').split('/');
        let root = fields.next().unwrap();
        let mut out = if root == "channels" {
            let idx = fields.next().unwrap().parse::<usize>().unwrap();
            json!({"channel":{"index":idx}})
        } else {
            json!({})
        };
        let mut node = &mut out[if root == "channels" { "channel" } else { root }];
        for k in fields {
            node = &mut node[k]
        }
        *node = v;
        self.send(Cmd::Patch(out));
        if p == "/port" {
            self.prev.clear();
            self.daw = false;
            self.feedback(true)
        }
    }
    fn go(&mut self, page: Page) {
        self.page = page;

        self.choices = None;

        self.learn = false;
        self.armed = None;
        self.echo.lock().unwrap().open = page == Page::Echo;
        if matches!(page, Page::Apps | Page::Audio | Page::Sources | Page::Echo) {
            self.send(Cmd::ScanSources)
        }
        self.demand()
    }
    fn accept(&mut self) {
        if let Some((_, a)) = self.confirm.take() {
            self.act(a);
            return;
        }
        let Some(e) = self.edit.take() else { return };
        let s = e.text.trim();
        if s.is_empty() {
            return;
        }
        match e.path.as_str() {
            "@app" | "@echo" => {
                let mut exe = s.to_lowercase();
                if !exe.ends_with(".exe") {
                    exe.push_str(".exe")
                }
                if e.path == "@echo" {
                    self.act(EchoApp(exe))
                } else if self.page == Page::Sources {
                    self.act(Assign(exe, self.selected.checked_sub(1)))
                } else {
                    self.act(self.app_choice(&exe))
                }
            }
            "@folder" => {
                let mut paths = self.cfg["vst3_paths"].clone();
                if let Some(arr) = paths.as_array_mut() {
                    if !arr.contains(&json!(s)) {
                        arr.push(json!(s));
                        self.write("/vst3_paths", paths)
                    }
                }
            }
            _ => self.write(&e.path, json!(s)),
        }
    }
    pub(super) fn act(&mut self, a: Act) {
        match a {
            Go(page) => self.go(page),
            Select(i, page) => {
                self.selected = i;
                self.go(page)
            }
            Back => {
                if self.edit.take().is_none()
                    && self.confirm.take().is_none()
                    && self.choices.take().is_none()
                {
                    self.go(Page::Mixer)
                }
            }
            Set(p, v) => {
                self.choices = None;
                self.write(&p, v)
            }
            Choose(p, items) => {
                self.choices = Some((p, items));
            }
            Edit(p) => {
                let text = self.cfg.pointer(&p).map(txt).unwrap_or("").into();
                self.edit = Some(Editor { path: p, text })
            }
            Confirm(msg, next) => self.confirm = Some((msg, *next)),
            Button(i, t) => {
                if self.learn {
                    self.arm(i, t)
                } else {
                    self.button(i, t)
                }
            }
            Assign(exe, channel_idx) => self.send(Cmd::AssignApp { exe, channel_idx }),
            Device(v) => {
                let p = format!("{}/devices", path(self.selected));
                let mut dev = self.cfg.pointer(&p).cloned().unwrap_or_default();
                if let Some(a) = dev.as_array_mut() {
                    if let Some(n) = a.iter().position(|d| d["id"] == v["id"]) {
                        a.remove(n);
                    } else {
                        a.push(v)
                    }
                    self.write(&p, dev)
                }
            }
            EchoApp(exe) => {
                {
                    let mut state = self.echo.lock().unwrap();
                    let a = &mut state.apps;
                    if let Some(n) = a.iter().position(|v| v == &exe) {
                        a.remove(n);
                    } else {
                        a.push(exe)
                    }
                }
                self.save_echo()
            }
            Toggle(name) => match name {
                "pause" => {
                    self.paused = !self.paused;
                    self.demand()
                }
                "series" => self.series = !self.series,
                "relative" => self.relative = !self.relative,
                "momentary" => self.momentary = !self.momentary,
                "strict" => {
                    {
                        let mut e = self.echo.lock().unwrap();
                        e.strict = !e.strict;
                    }
                    self.save_echo()
                }
                "echo" => {
                    let mut e = self.echo.lock().unwrap();
                    if !e.enabled && e.target.is_empty() {
                        self.status = "Сначала выберите устройство".into()
                    } else {
                        e.enabled = !e.enabled
                    }
                }
                _ => {}
            },
            Learn => {
                let start = !self.learn;
                self.go(Page::Mixer);
                self.learn = start;
                self.prev.clear();
                self.seen.clear();
                self.status = if start {
                    "Выберите фейдер или кнопку"
                } else {
                    "Готово"
                }
                .into()
            }
            ArmClear => {
                if let Some(slot) = self.armed {
                    self.unbind_slot(slot);
                    self.bindings_changed();
                    self.armed = None;
                    self.status = "Привязка удалена".into()
                }
            }
            Reset => {
                self.cfg["bindings"] = json!({});
                self.prev.clear();
                self.bindings_changed()
            }
            Unbind(k) => {
                if let Some(b) = self.cfg["bindings"].as_object_mut() {
                    b.remove(&k);
                }
                self.bindings_changed()
            }
            Remove(i) => {
                let n = self.count();
                if i > 0 && i <= n && n > 1 {
                    let channels = self.cfg["channels"].as_array_mut().unwrap();
                    let mut ch = channels.remove(i - 1);
                    ch["apps"] = json!([]);
                    ch["devices"] = json!([]);
                    ch["virtual_cable_id"] = json!("");
                    ch["solo"] = json!(false);
                    ch["strip_muted"] = json!(false);
                    ch["system_catchall"] = json!(false);
                    channels.push(ch);
                    for (j, c) in channels.iter_mut().enumerate() {
                        c["id"] = json!(sid(j + 1))
                    }
                    self.cfg["visible_count"] = json!(n - 1);
                    self.send(Cmd::Patch(
                        json!({"channels":self.cfg["channels"],"visible_count":n-1}),
                    ));
                    self.selected = 0;
                    self.feedback(true);
                    self.go(Page::Mixer);
                }
            }
            Vst(op, id) => {
                let target = sid(self.selected);
                self.send(match op {
                    "add" => Cmd::AddVst3 {
                        target,
                        cid_hex: id,
                    },
                    "open" => Cmd::OpenVst3Editor {
                        target,
                        slot_id: id,
                    },
                    "remove" => Cmd::RemoveVst3 {
                        target,
                        slot_id: id,
                    },
                    _ => Cmd::ToggleVst3Bypass {
                        target,
                        slot_id: id,
                    },
                })
            }
            Command(op) => match op {
                "accept" => self.accept(),
                "add" => {
                    if self.count() < 8 {
                        self.write("/visible_count", json!(self.count() + 1));
                        self.feedback(true)
                    }
                }
                "unsolo" => {
                    self.cfg["mic"]["solo"] = json!(false);
                    for ch in self.cfg["channels"].as_array_mut().unwrap() {
                        ch["solo"] = json!(false)
                    }
                    self.send(Cmd::Patch(json!({"unsolo":true})));
                    self.feedback(false)
                }
                "clear" => self.patch_strip(
                    self.selected,
                    json!({"apps":[],"devices":[],"virtual_cable_id":"","system_catchall":false}),
                ),
                "scan" => self.send(Cmd::ScanSources),
                "asio" => self.send(Cmd::OpenAsioPanel),
                "folder" => self.send(Cmd::PickVst3Folder),
                "rescan" | "vst" => self.send(Cmd::ScanVst3 {
                    force: op == "rescan",
                }),
                "signed" => self.send(Cmd::InstallCables { mode: op.into() }),
                _ => {}
            },
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slots() {
        assert_eq!(binding_slot("mic:1"), Some((0, 1)));
        assert_eq!(binding_slot("0:5"), Some((1, 5)));
        assert_eq!(binding_slot("ch7:6"), Some((8, 6)));
        assert_eq!(binding_slot("ch8:2"), None);
    }
    #[test]
    fn daw_mapping() {
        assert_eq!(daw("Note 1/17", false), Some((1, 2, false, true)));
        assert_eq!(daw("Pitch 8", false), Some((7, 1, false, false)));
        assert_eq!(daw("CC 1/16", true), Some((0, 0, true, false)));
    }
}
