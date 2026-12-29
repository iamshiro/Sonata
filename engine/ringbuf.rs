use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

struct RingInner {
    buf: UnsafeCell<Vec<f32>>,
    cap_frames: usize,
    mask: usize,
    write: AtomicUsize,
    read: AtomicUsize,
}

unsafe impl Send for RingInner {}
unsafe impl Sync for RingInner {}

#[derive(Clone)]
pub struct RingProducer {
    inner: Arc<RingInner>,
}

pub struct RingConsumer {
    inner: Arc<RingInner>,
}

/// Creates a lock-free SPSC interleaved stereo ring buffer.
/// `min_frames` is rounded up to the next power of two.
pub fn stereo_ring(min_frames: usize) -> (RingProducer, RingConsumer) {
    let cap_frames = min_frames.max(256).next_power_of_two();
    let inner = Arc::new(RingInner {
        buf: UnsafeCell::new(vec![0.0f32; cap_frames * 2]),
        cap_frames,
        mask: cap_frames - 1,
        write: AtomicUsize::new(0),
        read: AtomicUsize::new(0),
    });
    (
        RingProducer {
            inner: Arc::clone(&inner),
        },
        RingConsumer { inner },
    )
}

#[allow(dead_code)]
impl RingProducer {
    #[inline]
    pub fn available_write(&self) -> usize {
        let w = self.inner.write.load(Ordering::Relaxed);
        let r = self.inner.read.load(Ordering::Acquire);
        self.inner.cap_frames.saturating_sub(w.wrapping_sub(r))
    }

    #[inline]
    pub fn buffered_frames(&self) -> usize {
        let w = self.inner.write.load(Ordering::Relaxed);
        let r = self.inner.read.load(Ordering::Acquire);
        w.wrapping_sub(r)
    }

    /// Push interleaved stereo frames (`data.len()` should be even).
    /// Returns number of frames actually written.
    pub fn push_stereo(&self, data: &[f32]) -> usize {
        let frames = data.len() / 2;
        if frames == 0 {
            return 0;
        }
        let w = self.inner.write.load(Ordering::Relaxed);
        let r = self.inner.read.load(Ordering::Acquire);
        let free = self.inner.cap_frames.saturating_sub(w.wrapping_sub(r));
        let to_write = frames.min(free);
        if to_write == 0 {
            return 0;
        }

        let buf = unsafe { &mut *self.inner.buf.get() };
        let start = w & self.inner.mask;
        let first = to_write.min(self.inner.cap_frames - start);
        let second = to_write - first;

        buf[start * 2..(start + first) * 2].copy_from_slice(&data[..first * 2]);
        if second > 0 {
            buf[..second * 2].copy_from_slice(&data[first * 2..to_write * 2]);
        }

        self.inner
            .write
            .store(w.wrapping_add(to_write), Ordering::Release);
        to_write
    }

    /// Push stereo frames from separate L and R planar buffers.
    pub fn push_planar(&self, left: &[f32], right: &[f32]) -> usize {
        let frames = left.len().min(right.len());
        if frames == 0 {
            return 0;
        }
        let w = self.inner.write.load(Ordering::Relaxed);
        let r = self.inner.read.load(Ordering::Acquire);
        let free = self.inner.cap_frames.saturating_sub(w.wrapping_sub(r));
        let to_write = frames.min(free);
        if to_write == 0 {
            return 0;
        }
        let buf = unsafe { &mut *self.inner.buf.get() };
        for i in 0..to_write {
            let idx = (w.wrapping_add(i) & self.inner.mask) * 2;
            buf[idx] = left[i];
            buf[idx + 1] = right[i];
        }
        self.inner
            .write
            .store(w.wrapping_add(to_write), Ordering::Release);
        to_write
    }
}

#[allow(dead_code)]
impl RingConsumer {
    #[inline]
    pub fn available_frames(&self) -> usize {
        let w = self.inner.write.load(Ordering::Acquire);
        let r = self.inner.read.load(Ordering::Relaxed);
        w.wrapping_sub(r)
    }

    /// Drop oldest frames if buffered frames exceed `max_frames` to prevent clock-drift latency buildup.
    pub fn trim_to(&self, max_frames: usize) {
        let w = self.inner.write.load(Ordering::Acquire);
        let r = self.inner.read.load(Ordering::Relaxed);
        let avail = w.wrapping_sub(r);
        if avail > max_frames {
            let drop_n = avail - max_frames;
            self.inner
                .read
                .store(r.wrapping_add(drop_n), Ordering::Release);
        }
    }

    pub fn clear(&self) {
        let w = self.inner.write.load(Ordering::Acquire);
        self.inner.read.store(w, Ordering::Release);
    }

    /// Pop interleaved stereo frames into `out`. Remainder is zero-filled on underrun.
    pub fn pop_stereo(&self, out: &mut [f32]) -> usize {
        let req_frames = out.len() / 2;
        if req_frames == 0 {
            return 0;
        }
        let w = self.inner.write.load(Ordering::Acquire);
        let r = self.inner.read.load(Ordering::Relaxed);
        let avail = w.wrapping_sub(r);
        let to_read = req_frames.min(avail);

        if to_read > 0 {
            let buf = unsafe { &*self.inner.buf.get() };
            let start = r & self.inner.mask;
            let first = to_read.min(self.inner.cap_frames - start);
            let second = to_read - first;

            out[..first * 2].copy_from_slice(&buf[start * 2..(start + first) * 2]);
            if second > 0 {
                out[first * 2..to_read * 2].copy_from_slice(&buf[..second * 2]);
            }
            self.inner
                .read
                .store(r.wrapping_add(to_read), Ordering::Release);
        }

        if to_read < req_frames {
            out[to_read * 2..req_frames * 2].fill(0.0);
        }
        to_read
    }

    /// Pop stereo frames and add them into `out` scaled by `gain`.
    pub fn pop_add_stereo(&self, out: &mut [f32], gain: f32) -> usize {
        let req_frames = out.len() / 2;
        if req_frames == 0 {
            return 0;
        }
        let w = self.inner.write.load(Ordering::Acquire);
        let r = self.inner.read.load(Ordering::Relaxed);
        let avail = w.wrapping_sub(r);
        let to_read = req_frames.min(avail);

        if to_read > 0 {
            let buf = unsafe { &*self.inner.buf.get() };
            for i in 0..to_read {
                let idx = (r.wrapping_add(i) & self.inner.mask) * 2;
                out[i * 2] += buf[idx] * gain;
                out[i * 2 + 1] += buf[idx + 1] * gain;
            }
            self.inner
                .read
                .store(r.wrapping_add(to_read), Ordering::Release);
        }
        to_read
    }

    /// Pop stereo frames and add into `out` scaled by `gain`, applying a linear fade-out
    /// across the final `fade_n` frames starting at `fade_start` to prevent clicks on underrun.
    pub fn pop_add_stereo_faded(
        &self,
        out: &mut [f32],
        gain: f32,
        fade_start: usize,
        fade_n: usize,
    ) -> usize {
        let req_frames = out.len() / 2;
        if req_frames == 0 {
            return 0;
        }
        let w = self.inner.write.load(Ordering::Acquire);
        let r = self.inner.read.load(Ordering::Relaxed);
        let avail = w.wrapping_sub(r);
        let to_read = req_frames.min(avail);

        if to_read > 0 {
            let buf = unsafe { &*self.inner.buf.get() };
            let inv_fade = if fade_n > 0 { 1.0 / (fade_n as f32) } else { 0.0 };
            for i in 0..to_read {
                let idx = (r.wrapping_add(i) & self.inner.mask) * 2;
                let w_fade = if fade_n > 0 && i >= fade_start {
                    let k = i - fade_start;
                    (1.0 - (k as f32) * inv_fade).max(0.0)
                } else {
                    1.0
                };
                let g = gain * w_fade;
                out[i * 2] += buf[idx] * g;
                out[i * 2 + 1] += buf[idx + 1] * g;
            }
            self.inner
                .read
                .store(r.wrapping_add(to_read), Ordering::Release);
        }
        to_read
    }
}

/// Adaptive jitter-buffered stereo ring consumer for bursty WASAPI capture streams.
///
/// WASAPI Process Loopback and Device Loopback deliver 10 ms bursts (e.g. 480 frames at 48 kHz),
/// whereas the mixer drains in power-of-two blocks (128 / 256 / 512 frames). Without a pre-roll
/// cushion, short/intermittent sounds (like Telegram notifications or voice messages) start from
/// 0 frames and immediately underrun between packet #1 and packet #2 (`480 < 512`), locking into
/// a permanent 100 Hz chopping oscillation.
pub struct JitterRingConsumer {
    cons: RingConsumer,
    primed: bool,
    wait_blocks: u32,
}

impl JitterRingConsumer {
    pub fn new(cons: RingConsumer) -> Self {
        Self {
            cons,
            primed: false,
            wait_blocks: 0,
        }
    }

    /// Pops `out.len()/2` stereo frames and adds them to `out` scaled by `gain`.
    /// - Holds an idle stream until `prefill_frames` (~20 ms) accumulate (or `max_wait_blocks`
    ///   expires for ultra-short clicks) so packet boundaries never underrun.
    /// - Trims only if genuine clock drift exceeds `max_frames` (~65 ms).
    /// - Smoothly fades out and re-arms on underrun / end-of-stream.
    pub fn pop_add_stereo(
        &mut self,
        out: &mut [f32],
        gain: f32,
        prefill_frames: usize,
        max_frames: usize,
        max_wait_blocks: u32,
    ) -> usize {
        let req_frames = out.len() / 2;
        if req_frames == 0 {
            return 0;
        }

        let mut avail = self.cons.available_frames();
        let trim_cap = max_frames.max(prefill_frames + req_frames * 2);
        if avail > trim_cap {
            self.cons.trim_to(prefill_frames.max(req_frames * 2));
            avail = self.cons.available_frames();
        }

        if !self.primed {
            if avail == 0 {
                self.wait_blocks = 0;
                return 0;
            }
            if avail >= prefill_frames {
                self.primed = true;
                self.wait_blocks = 0;
            } else {
                self.wait_blocks = self.wait_blocks.saturating_add(1);
                if self.wait_blocks >= max_wait_blocks {
                    self.primed = true;
                    self.wait_blocks = 0;
                } else {
                    return 0;
                }
            }
        }

        if avail == 0 {
            self.primed = false;
            self.wait_blocks = 0;
            return 0;
        }

        if avail >= req_frames {
            self.cons.pop_add_stereo(out, gain)
        } else {
            let fade_n = avail.min(32);
            let fade_start = avail - fade_n;
            let got = self
                .cons
                .pop_add_stereo_faded(out, gain, fade_start, fade_n);
            self.primed = false;
            self.wait_blocks = 0;
            got
        }
    }
}

/// Lightweight streaming linear resampler for stereo interleaved audio.
pub struct StereoResampler {
    src_rate: u32,
    dst_rate: u32,
    phase: f64,
    prev_l: f32,
    prev_r: f32,
}

impl StereoResampler {
    pub fn new(src_rate: u32, dst_rate: u32) -> Self {
        Self {
            src_rate: src_rate.max(8000),
            dst_rate: dst_rate.max(8000),
            phase: 0.0,
            prev_l: 0.0,
            prev_r: 0.0,
        }
    }

    pub fn set_rates(&mut self, src_rate: u32, dst_rate: u32) {
        self.src_rate = src_rate.max(8000);
        self.dst_rate = dst_rate.max(8000);
    }

    /// Resamples interleaved stereo `input` into `out` (appends).
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let frames = input.len() / 2;
        if frames == 0 {
            return;
        }
        if self.src_rate == self.dst_rate {
            out.extend_from_slice(&input[..frames * 2]);
            self.prev_l = input[(frames - 1) * 2];
            self.prev_r = input[(frames - 1) * 2 + 1];
            return;
        }

        let step = (self.src_rate as f64) / (self.dst_rate as f64);
        let mut pos = self.phase;
        let frames_f = frames as f64;

        while pos < frames_f {
            let idx = pos.floor() as isize;
            let frac = (pos - idx as f64) as f32;
            let (l0, r0) = if idx < 0 {
                (self.prev_l, self.prev_r)
            } else {
                let u = idx as usize;
                (input[u * 2], input[u * 2 + 1])
            };
            let (l1, r1) = if (idx + 1) as usize >= frames {
                (input[(frames - 1) * 2], input[(frames - 1) * 2 + 1])
            } else {
                let u = (idx + 1) as usize;
                (input[u * 2], input[u * 2 + 1])
            };
            out.push(l0 + (l1 - l0) * frac);
            out.push(r0 + (r1 - r0) * frac);
            pos += step;
        }

        self.phase = pos - frames_f;
        self.prev_l = input[(frames - 1) * 2];
        self.prev_r = input[(frames - 1) * 2 + 1];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ring_wraparound_and_trim() {
        let (p, c) = stereo_ring(256);
        let chunk: Vec<f32> = (0..400).map(|i| i as f32).collect(); // 200 frames
        assert_eq!(p.push_stereo(&chunk), 200);
        assert_eq!(c.available_frames(), 200);

        let mut out = vec![0.0f32; 200]; // 100 frames
        assert_eq!(c.pop_stereo(&mut out), 100);
        assert_eq!(out[0], 0.0);
        assert_eq!(out[199], 199.0);
        assert_eq!(c.available_frames(), 100);

        // Wrap around
        assert_eq!(p.push_stereo(&chunk[..300]), 150);
        assert_eq!(c.available_frames(), 250);
        c.trim_to(64);
        assert_eq!(c.available_frames(), 64);
    }

    #[test]
    fn test_resampler_ratio() {
        let mut r = StereoResampler::new(44100, 48000);
        let input = vec![0.5f32; 441 * 2];
        let mut out = Vec::new();
        r.process(&input, &mut out);
        let out_frames = out.len() / 2;
        assert!((478..=482).contains(&out_frames));
        assert!((out[10] - 0.5).abs() < 1e-4);
    }

    #[test]
    fn test_jitter_consumer_no_chopping_on_10ms_wasapi_packets() {
        // Simulate 48 kHz WASAPI delivering 480-frame (10 ms) packets into an empty ring
        // (e.g., Telegram notification sound) while ASIO drains in 128-, 256-, or 512-frame bursts.
        let sr = 48000usize;
        let wasapi_pkt = 480usize;
        let mix_block = 128usize;

        for asio_blk in [128usize, 256, 512] {
            let (prod, cons) = stereo_ring(16384);
            let mut jitter = JitterRingConsumer::new(cons);
            let prefill = (wasapi_pkt * 2).max(asio_blk + wasapi_pkt);
            let max_frames = (wasapi_pkt * 6).max(prefill * 3);
            let max_wait_blocks = ((sr / 40) / mix_block).max(10) as u32;

            // 300 ms active tone (non-zero monotonic marker) + 250 ms hangover silence
            let active_pkts = 30usize;
            let hangover_pkts = 25usize;
            let total_active_frames = active_pkts * wasapi_pkt;

            let mut t_wasapi_us = 0u64;
            let mut t_asio_us = 100u64; // slight phase offset
            let asio_period_us = ((asio_blk as u64) * 1_000_000) / (sr as u64);
            let mut pkt_idx = 0usize;
            let mut next_sample_id = 1u32;
            let mut collected: Vec<f32> = Vec::new();

            while pkt_idx < active_pkts + hangover_pkts || collected.len() < total_active_frames {
                if t_wasapi_us <= t_asio_us && pkt_idx < active_pkts + hangover_pkts {
                    let mut pkt = vec![0.0f32; wasapi_pkt * 2];
                    if pkt_idx < active_pkts {
                        for f in 0..wasapi_pkt {
                            let v = next_sample_id as f32;
                            pkt[f * 2] = v;
                            pkt[f * 2 + 1] = v;
                            next_sample_id += 1;
                        }
                    }
                    assert_eq!(prod.push_stereo(&pkt), wasapi_pkt);
                    pkt_idx += 1;
                    // Simulate +/- 2ms OS jitter on WASAPI delivery
                    let jitter_us = match pkt_idx % 4 {
                        1 => 12_000,
                        2 => 8_000,
                        3 => 11_500,
                        _ => 8_500,
                    };
                    t_wasapi_us += jitter_us;
                } else {
                    let sub_blocks = (asio_blk / mix_block).max(1);
                    for _ in 0..sub_blocks {
                        let mut out = vec![0.0f32; mix_block * 2];
                        jitter.pop_add_stereo(&mut out, 1.0, prefill, max_frames, max_wait_blocks);
                        for f in 0..mix_block {
                            let s = out[f * 2];
                            if !collected.is_empty() || s > 0.0 {
                                collected.push(s);
                            }
                        }
                    }
                    t_asio_us += asio_period_us;
                    if t_asio_us > 1_000_000 {
                        break;
                    }
                }
            }

            // Every single frame of the 300ms notification must be present continuously with ZERO gaps!
            assert!(
                collected.len() >= total_active_frames,
                "asio_blk={}: expected >= {} frames, got {}",
                asio_blk,
                total_active_frames,
                collected.len()
            );
            for i in 0..total_active_frames {
                let expected = (i + 1) as f32;
                assert_eq!(
                    collected[i], expected,
                    "asio_blk={}: discontinuity/dropout at frame {} (got {}, expected {})",
                    asio_blk, i, collected[i], expected
                );
            }
        }
    }

    #[test]
    fn test_jitter_consumer_flushes_ultra_short_click() {
        let (prod, cons) = stereo_ring(4096);
        let mut jitter = JitterRingConsumer::new(cons);
        let click = vec![0.75f32; 200 * 2]; // 4 ms click, smaller than prefill=960
        prod.push_stereo(&click);

        let mut total_got = 0usize;
        for _ in 0..20 {
            let mut out = vec![0.0f32; 128 * 2];
            total_got += jitter.pop_add_stereo(&mut out, 1.0, 960, 2880, 10);
        }
        assert_eq!(total_got, 200);
    }
}
