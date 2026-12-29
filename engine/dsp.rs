use serde::{Deserialize, Serialize};
use std::f32::consts::PI;
use std::sync::Arc;

pub const DSP_KEYS: [&str; 6] = [
    "hpf_enabled", "gate_enabled", "eq_enabled", "deess_enabled", "comp_enabled", "limit_enabled",
];

#[inline]
fn safe_sample(x: f32) -> f32 {
    if x.is_finite() { x.clamp(-4.0, 4.0) } else { 0.0 }
}

#[inline]
fn db_to_lin(db: f32) -> f32 {
    10.0f32.powf(db * 0.05)
}

#[inline]
fn lin_to_db(lin: f32) -> f32 {
    20.0 * lin.max(1e-7).log10()
}

#[inline]
fn undenormal(x: f32) -> f32 {
    if x.abs() < 1e-24 {
        0.0
    } else {
        x
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DspParams {
    // Shared by the ASIO snapshots. Moving an effect never recreates its processor.
    pub fx_order: Arc<[String]>,
    pub bypass_all: bool,
    pub gain_db: f32,
    pub phase_invert: bool,
    pub mono: bool,

    // High-Pass Filter (Low-Cut)
    pub hpf_enabled: bool,
    pub hpf_freq: f32,

    // Noise Gate / Expander
    pub gate_enabled: bool,
    pub gate_threshold_db: f32,
    pub gate_range_db: f32,
    pub gate_attack_ms: f32,
    pub gate_hold_ms: f32,
    pub gate_release_ms: f32,

    // 3-Band Parametric EQ
    pub eq_enabled: bool,
    pub eq_low_freq: f32,
    pub eq_low_db: f32,
    pub eq_mid_freq: f32,
    pub eq_mid_q: f32,
    pub eq_mid_db: f32,
    pub eq_high_freq: f32,
    pub eq_high_db: f32,

    // Compressor
    pub comp_enabled: bool,
    pub comp_threshold_db: f32,
    pub comp_ratio: f32,
    pub comp_attack_ms: f32,
    pub comp_release_ms: f32,
    pub comp_makeup_db: f32,

    // De-Esser
    pub deess_enabled: bool,
    pub deess_freq: f32,
    pub deess_threshold_db: f32,
    pub deess_max_db: f32,

    // Brickwall Limiter
    pub limit_enabled: bool,
    pub limit_ceiling_db: f32,
    pub limit_release_ms: f32,
}

impl Default for DspParams {
    fn default() -> Self {
        Self {
            fx_order: DSP_KEYS.map(String::from).into(),
            bypass_all: false,
            gain_db: 0.0,
            phase_invert: false,
            mono: false,
            hpf_enabled: false,
            hpf_freq: 80.0,
            gate_enabled: false,
            gate_threshold_db: -42.0,
            gate_range_db: -45.0,
            gate_attack_ms: 2.0,
            gate_hold_ms: 60.0,
            gate_release_ms: 140.0,
            eq_enabled: false,
            eq_low_freq: 100.0,
            eq_low_db: 0.0,
            eq_mid_freq: 1200.0,
            eq_mid_q: 1.0,
            eq_mid_db: 0.0,
            eq_high_freq: 7500.0,
            eq_high_db: 0.0,
            comp_enabled: false,
            comp_threshold_db: -18.0,
            comp_ratio: 3.5,
            comp_attack_ms: 8.0,
            comp_release_ms: 100.0,
            comp_makeup_db: 0.0,
            deess_enabled: false,
            deess_freq: 6500.0,
            deess_threshold_db: -24.0,
            deess_max_db: 9.0,
            limit_enabled: false,
            limit_ceiling_db: -1.0,
            limit_release_ms: 60.0,
        }
    }
}

#[allow(dead_code)]
impl DspParams {
    pub fn reconcile_order<'a>(&mut self, slots: impl Iterator<Item = &'a str>) {
        let keys: Vec<_> = DSP_KEYS.into_iter().chain(slots).collect();
        let mut order = Vec::with_capacity(keys.len());
        for id in self.fx_order.iter().map(String::as_str).chain(keys.iter().copied()) {
            if keys.contains(&id) && !order.iter().any(|key| key == id) {
                order.push(id.to_owned());
            }
        }
        self.fx_order = order.into();
    }

    pub fn active_count(&self) -> usize {
        if self.bypass_all {
            return 0;
        }
        let mut n = 0;
        if self.hpf_enabled { n += 1; }
        if self.gate_enabled { n += 1; }
        if self.eq_enabled { n += 1; }
        if self.comp_enabled { n += 1; }
        if self.deess_enabled { n += 1; }
        if self.limit_enabled { n += 1; }
        n
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq)]
pub struct DspTelemetry {
    pub peak_l: f32,
    pub peak_r: f32,
    pub gate_open: bool,
    pub comp_gr_db: f32,
    pub deess_gr_db: f32,
    pub limit_gr_db: f32,
    pub clipped: bool,
}

#[derive(Clone, Copy, Default)]
struct BiquadCoeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl BiquadCoeffs {
    fn bypass() -> Self {
        Self { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 }
    }

    fn highpass(sr: f32, freq: f32, q: f32) -> Self {
        let f = freq.clamp(20.0, sr * 0.45);
        let w0 = 2.0 * PI * f / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q.max(0.1));
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 + cos_w0) * 0.5) / a0,
            b1: (-(1.0 + cos_w0)) / a0,
            b2: ((1.0 + cos_w0) * 0.5) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
        }
    }

    fn bandpass(sr: f32, freq: f32, q: f32) -> Self {
        let f = freq.clamp(100.0, sr * 0.45);
        let w0 = 2.0 * PI * f / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q.max(0.2));
        let a0 = 1.0 + alpha;
        Self {
            b0: alpha / a0,
            b1: 0.0,
            b2: -alpha / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
        }
    }

    fn peaking(sr: f32, freq: f32, q: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.02 {
            return Self::bypass();
        }
        let f = freq.clamp(20.0, sr * 0.45);
        let a = 10.0f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q.max(0.2));
        let a0 = 1.0 + alpha / a;
        Self {
            b0: (1.0 + alpha * a) / a0,
            b1: (-2.0 * cos_w0) / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha / a) / a0,
        }
    }

    fn low_shelf(sr: f32, freq: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.02 {
            return Self::bypass();
        }
        let f = freq.clamp(20.0, sr * 0.45);
        let a = 10.0f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() * 0.5 * 2.0f32.sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        Self {
            b0: (a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha)) / a0,
            b1: (2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0)) / a0,
            b2: (a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha)) / a0,
            a1: (-2.0 * ((a - 1.0) + (a + 1.0) * cos_w0)) / a0,
            a2: ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha) / a0,
        }
    }

    fn high_shelf(sr: f32, freq: f32, gain_db: f32) -> Self {
        if gain_db.abs() < 0.02 {
            return Self::bypass();
        }
        let f = freq.clamp(200.0, sr * 0.45);
        let a = 10.0f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() * 0.5 * 2.0f32.sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        Self {
            b0: (a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha)) / a0,
            b1: (-2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0)) / a0,
            b2: (a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha)) / a0,
            a1: (2.0 * ((a - 1.0) - (a + 1.0) * cos_w0)) / a0,
            a2: ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha) / a0,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct BiquadStereo {
    c: BiquadCoeffs,
    z1_l: f32,
    z2_l: f32,
    z1_r: f32,
    z2_r: f32,
}

impl BiquadStereo {
    fn new() -> Self {
        Self {
            c: BiquadCoeffs::bypass(),
            ..Default::default()
        }
    }

    #[inline]
    fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let out_l = self.c.b0 * l + self.z1_l;
        self.z1_l = undenormal(self.c.b1 * l - self.c.a1 * out_l + self.z2_l);
        self.z2_l = undenormal(self.c.b2 * l - self.c.a2 * out_l);

        let out_r = self.c.b0 * r + self.z1_r;
        self.z1_r = undenormal(self.c.b1 * r - self.c.a1 * out_r + self.z2_r);
        self.z2_r = undenormal(self.c.b2 * r - self.c.a2 * out_r);
        (out_l, out_r)
    }
}

pub struct ChannelDsp {
    sr: f32,
    params: DspParams,
    gain_smooth: f32,

    hpf: BiquadStereo,
    eq_low: BiquadStereo,
    eq_mid: BiquadStereo,
    eq_high: BiquadStereo,
    deess_sc: BiquadStereo,

    gate_env: f32,
    gate_gain: f32,
    gate_hold_counter: u32,

    comp_env_db: f32,
    deess_env: f32,
    limit_gain: f32,
}

impl ChannelDsp {
    pub fn new(sample_rate: f32) -> Self {
        let mut s = Self {
            sr: sample_rate.max(8000.0),
            params: DspParams::default(),
            gain_smooth: 1.0,
            hpf: BiquadStereo::new(),
            eq_low: BiquadStereo::new(),
            eq_mid: BiquadStereo::new(),
            eq_high: BiquadStereo::new(),
            deess_sc: BiquadStereo::new(),
            gate_env: 0.0,
            gate_gain: 1.0,
            gate_hold_counter: 0,
            comp_env_db: -96.0,
            deess_env: 0.0,
            limit_gain: 1.0,
        };
        s.recompute_filters();
        s
    }

    pub fn set_sample_rate(&mut self, sr: f32) {
        let sr = sr.max(8000.0);
        if (sr - self.sr).abs() > 1.0 {
            self.sr = sr;
            self.recompute_filters();
        }
    }

    pub fn set_params(&mut self, next: &DspParams) {
        if self.params == *next {
            return;
        }
        let filter_dirty = self.params.hpf_freq != next.hpf_freq
            || self.params.eq_low_freq != next.eq_low_freq
            || self.params.eq_low_db != next.eq_low_db
            || self.params.eq_mid_freq != next.eq_mid_freq
            || self.params.eq_mid_q != next.eq_mid_q
            || self.params.eq_mid_db != next.eq_mid_db
            || self.params.eq_high_freq != next.eq_high_freq
            || self.params.eq_high_db != next.eq_high_db
            || self.params.deess_freq != next.deess_freq;
        self.params = next.clone();
        if filter_dirty {
            self.recompute_filters();
        }
    }

    fn recompute_filters(&mut self) {
        let sr = self.sr;
        self.hpf.c = BiquadCoeffs::highpass(sr, self.params.hpf_freq, 0.7071);
        self.eq_low.c = BiquadCoeffs::low_shelf(sr, self.params.eq_low_freq, self.params.eq_low_db);
        self.eq_mid.c = BiquadCoeffs::peaking(
            sr,
            self.params.eq_mid_freq,
            self.params.eq_mid_q,
            self.params.eq_mid_db,
        );
        self.eq_high.c =
            BiquadCoeffs::high_shelf(sr, self.params.eq_high_freq, self.params.eq_high_db);
        self.deess_sc.c = BiquadCoeffs::bandpass(sr, self.params.deess_freq, 2.2);
    }

    #[inline]
    fn coeff_ms(&self, ms: f32) -> f32 {
        let t = (ms.max(0.1) * 0.001) * self.sr;
        (-1.0 / t).exp()
    }

    /// Process interleaved stereo buffer in-place. Returns telemetry for this block.
    pub fn process_interleaved(&mut self, buf: &mut [f32]) -> DspTelemetry {
        self.process_chain(buf, |_, _| {})
    }

    pub fn process_chain(&mut self, buf: &mut [f32], mut plugin: impl FnMut(&str, &mut [f32])) -> DspTelemetry {
        if buf.len() < 2 {
            return DspTelemetry::default();
        }
        let p = &self.params;
        if self.gain_smooth != 1.0 || p.gain_db != 0.0 || p.phase_invert || p.mono {
            let gain = db_to_lin(p.gain_db.clamp(-24.0, 36.0)) * if p.phase_invert { -1.0 } else { 1.0 };
            for pair in buf.chunks_exact_mut(2) {
                self.gain_smooth += (gain - self.gain_smooth) * 0.01;
                pair[0] *= self.gain_smooth;
                pair[1] *= self.gain_smooth;
                if p.mono {
                    let mono = 0.5 * (pair[0] + pair[1]);
                    pair.fill(mono);
                }
            }
        }

        let mut max_comp_gr = 0.0f32;
        let mut max_deess_gr = 0.0f32;
        let mut max_lim_gr = 0.0f32;
        let mut gate_open = true;
        // Run each stage over the complete block so VST3 and native effects can alternate.
        for key in p.fx_order.iter() {
            match key.as_str() {
                "hpf_enabled" => {
                    if p.bypass_all || !p.hpf_enabled { continue; }
                    for pair in buf.chunks_exact_mut(2) {
                        let (mut l, mut r) = (pair[0], pair[1]);
                        (l, r) = self.hpf.process(l, r);
                        pair[0] = l;
                        pair[1] = r;
                    }
                }
                "gate_enabled" => {
                    if p.bypass_all || !p.gate_enabled { continue; }
                    let gate_att = self.coeff_ms(p.gate_attack_ms);
                    let gate_rel = self.coeff_ms(p.gate_release_ms);
                    let gate_hold_samples = ((p.gate_hold_ms.max(0.0) * 0.001) * self.sr) as u32;
                    let gate_thresh = db_to_lin(p.gate_threshold_db);
                    let gate_floor = db_to_lin(p.gate_range_db.clamp(-80.0, 0.0));
                    for pair in buf.chunks_exact_mut(2) {
                        let (mut l, mut r) = (pair[0], pair[1]);
                        let level = l.abs().max(r.abs());
                        if level > self.gate_env {
                            self.gate_env = level;
                        } else {
                            self.gate_env = undenormal(self.gate_env * 0.9992 + level * 0.0008);
                        }
                        let target_g = if level >= gate_thresh {
                            self.gate_hold_counter = gate_hold_samples;
                            gate_open = true;
                            1.0
                        } else if self.gate_hold_counter > 0 {
                            self.gate_hold_counter -= 1;
                            gate_open = true;
                            1.0
                        } else {
                            gate_open = false;
                            gate_floor
                        };
                        let c = if target_g > self.gate_gain { gate_att } else { gate_rel };
                        self.gate_gain = undenormal(c * self.gate_gain + (1.0 - c) * target_g);
                        l *= self.gate_gain;
                        r *= self.gate_gain;
                        pair[0] = l;
                        pair[1] = r;
                    }
                }
                "eq_enabled" => {
                    if p.bypass_all || !p.eq_enabled { continue; }
                    for pair in buf.chunks_exact_mut(2) {
                        let (mut l, mut r) = (pair[0], pair[1]);
                        (l, r) = self.eq_low.process(l, r);
                        (l, r) = self.eq_mid.process(l, r);
                        (l, r) = self.eq_high.process(l, r);
                        pair[0] = l;
                        pair[1] = r;
                    }
                }
                "deess_enabled" => {
                    if p.bypass_all || !p.deess_enabled { continue; }
                    let deess_att = self.coeff_ms(1.5);
                    let deess_rel = self.coeff_ms(45.0);
                    let deess_thresh = p.deess_threshold_db;
                    let deess_max = p.deess_max_db.clamp(0.0, 24.0);
                    for pair in buf.chunks_exact_mut(2) {
                        let (mut l, mut r) = (pair[0], pair[1]);
                        let (sc_l, sc_r) = self.deess_sc.process(l, r);
                        let sc_lvl = sc_l.abs().max(sc_r.abs());
                        let c = if sc_lvl > self.deess_env { deess_att } else { deess_rel };
                        self.deess_env = undenormal(c * self.deess_env + (1.0 - c) * sc_lvl);
                        let sc_db = lin_to_db(self.deess_env);
                        if sc_db > deess_thresh {
                            let over = sc_db - deess_thresh;
                            let gr_db = (over * 0.65).min(deess_max);
                            max_deess_gr = max_deess_gr.max(gr_db);
                            let cut = 1.0 - db_to_lin(-gr_db);
                            // Subtract attenuated sibilant band cleanly from full signal
                            l -= sc_l * cut;
                            r -= sc_r * cut;
                        }
                        pair[0] = l;
                        pair[1] = r;
                    }
                }
                "comp_enabled" => {
                    if p.bypass_all || !p.comp_enabled { continue; }
                    let comp_att = self.coeff_ms(p.comp_attack_ms);
                    let comp_rel = self.coeff_ms(p.comp_release_ms);
                    let comp_thresh = p.comp_threshold_db;
                    let comp_ratio = p.comp_ratio.max(1.0);
                    let comp_makeup = db_to_lin(p.comp_makeup_db.clamp(-12.0, 24.0));
                    let knee = 6.0f32;
                    for pair in buf.chunks_exact_mut(2) {
                        let (mut l, mut r) = (pair[0], pair[1]);
                        let in_db = lin_to_db(l.abs().max(r.abs()));
                        let c = if in_db > self.comp_env_db { comp_att } else { comp_rel };
                        self.comp_env_db = c * self.comp_env_db + (1.0 - c) * in_db;
                        let over = self.comp_env_db - comp_thresh;
                        let gr_db = if 2.0 * over <= -knee {
                            0.0
                        } else if 2.0 * over.abs() < knee {
                            let x = over + knee * 0.5;
                            ((1.0 / comp_ratio - 1.0) * x * x) / (2.0 * knee)
                        } else {
                            (1.0 / comp_ratio - 1.0) * over
                        };
                        let gr_abs = (-gr_db).max(0.0);
                        max_comp_gr = max_comp_gr.max(gr_abs);
                        let g = db_to_lin(gr_db) * comp_makeup;
                        l *= g;
                        r *= g;
                        pair[0] = l;
                        pair[1] = r;
                    }
                }
                "limit_enabled" => {
                    if p.bypass_all || !p.limit_enabled { continue; }
                    let lim_ceil = db_to_lin(p.limit_ceiling_db.clamp(-18.0, 0.0));
                    let lim_rel = self.coeff_ms(p.limit_release_ms.max(5.0));
                    for pair in buf.chunks_exact_mut(2) {
                        let (mut l, mut r) = (pair[0], pair[1]);
                        let pk = l.abs().max(r.abs());
                        let needed = if pk > lim_ceil { lim_ceil / pk } else { 1.0 };
                        if needed < self.limit_gain {
                            self.limit_gain = needed;
                        } else {
                            self.limit_gain = lim_rel * self.limit_gain + (1.0 - lim_rel) * needed;
                        }
                        if self.limit_gain < 0.999 {
                            max_lim_gr = max_lim_gr.max(-lin_to_db(self.limit_gain));
                        }
                        l *= self.limit_gain;
                        r *= self.limit_gain;
                        pair[0] = l;
                        pair[1] = r;
                    }
                }
                slot_id => {
                    // Preserve the host input guard even when a plugin is first.
                    for sample in buf.iter_mut() {
                        *sample = safe_sample(*sample);
                    }
                    plugin(slot_id, buf);
                }
            }
        }

        let (mut peak_l, mut peak_r) = (0.0f32, 0.0f32);
        for pair in buf.chunks_exact_mut(2) {
            pair[0] = safe_sample(pair[0]);
            pair[1] = safe_sample(pair[1]);
            peak_l = peak_l.max(pair[0].abs());
            peak_r = peak_r.max(pair[1].abs());
        }
        DspTelemetry {
            peak_l: peak_l.min(1.5),
            peak_r: peak_r.min(1.5),
            gate_open: gate_open,
            comp_gr_db: max_comp_gr,
            deess_gr_db: max_deess_gr,
            limit_gr_db: max_lim_gr,
            clipped: peak_l >= 0.995 || peak_r >= 0.995,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_survives_reload_and_missing_or_new_slots() {
        let mut p: DspParams = serde_json::from_str(r#"{"hpf_enabled":true}"#).unwrap();
        p.reconcile_order(["one", "two"].into_iter());
        assert_eq!(&p.fx_order[..6], &DSP_KEYS);
        assert_eq!(&p.fx_order[6..], &["one", "two"]);
        p.fx_order = ["two", "hpf_enabled", "one", "two"].map(String::from).into();
        let mut restored: DspParams = serde_json::from_value(serde_json::to_value(p).unwrap()).unwrap();
        restored.reconcile_order(["two", "new"].into_iter());
        assert_eq!(restored.fx_order.len(), 8);
        assert_eq!(restored.fx_order[0], "two");
        assert_eq!(&restored.fx_order[1..7], &DSP_KEYS);
        assert_eq!(restored.fx_order[7], "new");
    }

    #[test]
    fn plugin_position_changes_audio_and_dsp_bypass_preserves_plugins() {
        let render = |order: [&str; 3], bypass_all| {
            let mut dsp = ChannelDsp::new(48000.);
            let mut p = DspParams {
                fx_order: order.map(String::from).into(),
                limit_enabled: true, limit_ceiling_db: -6., bypass_all,
                ..Default::default()
            };
            p.reconcile_order(["boost", "cut"].into_iter());
            dsp.set_params(&p);
            let mut buf = [0.4; 32];
            let mut seen = Vec::new();
            let tel = dsp.process_chain(&mut buf, |id, block| {
                seen.push(id.to_owned());
                for sample in block { *sample *= if id == "boost" { 2. } else { 0.5 }; }
            });
            assert_eq!(seen, ["boost", "cut"]);
            assert_eq!(tel.peak_l, buf[0]);
            buf[0]
        };
        assert!((render(["boost", "limit_enabled", "cut"], false) - 0.25059).abs() < 0.001);
        assert_eq!(render(["limit_enabled", "boost", "cut"], false), 0.4);
        assert_eq!(render(["boost", "limit_enabled", "cut"], true), 0.4);
    }

    #[test]
    fn unity_preserves_safety_and_metering() {
        let mut dsp = ChannelDsp::new(48000.0);
        let mut buf = [0.25, -0.75, f32::NAN, f32::INFINITY, -8.0, 0.1];
        let tel = dsp.process_interleaved(&mut buf);
        assert_eq!(buf, [0.25, -0.75, 0.0, 0.0, -4.0, 0.1]);
        assert_eq!((tel.peak_l, tel.peak_r), (1.5, 0.75));
        assert!(tel.clipped && tel.gate_open);
    }

    #[test]
    fn test_limiter_enforces_ceiling() {
        let mut dsp = ChannelDsp::new(48000.0);
        let mut p = DspParams::default();
        p.limit_enabled = true;
        p.limit_ceiling_db = -6.0; // ~0.501
        dsp.set_params(&p);

        let mut buf = vec![0.95f32; 256];
        let tel = dsp.process_interleaved(&mut buf);
        assert!(tel.limit_gr_db > 4.0);
        assert!(buf[200].abs() <= 0.52);
    }

    #[test]
    fn test_mono_summing() {
        let mut dsp = ChannelDsp::new(48000.0);
        let mut p = DspParams::default();
        p.mono = true;
        dsp.set_params(&p);

        let mut buf = vec![1.0, 0.0, 1.0, 0.0];
        dsp.process_interleaved(&mut buf);
        assert!((buf[0] - 0.5).abs() < 1e-3);
        assert!((buf[1] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn test_gate_attenuates_silence() {
        let mut dsp = ChannelDsp::new(48000.0);
        let mut p = DspParams::default();
        p.gate_enabled = true;
        p.gate_threshold_db = -20.0;
        p.gate_range_db = -60.0;
        p.gate_hold_ms = 0.0;
        p.gate_release_ms = 5.0;
        dsp.set_params(&p);

        let mut buf = vec![0.005f32; 4096]; // -46 dB
        let tel = dsp.process_interleaved(&mut buf);
        assert!(!tel.gate_open);
        assert!(buf[4094].abs() < 0.001);
    }
}
