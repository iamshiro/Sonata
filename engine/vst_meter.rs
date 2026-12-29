use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

pub const HEIGHT: i32 = 76;
const HISTORY: usize = 120;
const IN: COLORREF = COLORREF(0xffb882);
const OUT: COLORREF = COLORREF(0xbcd460);
const RED: COLORREF = COLORREF(0x7070ff);

// Only the editor consumes the peaks. The audio thread never waits for a paint.
#[derive(Default)]
pub struct Peaks([AtomicU32; 4]);

impl Peaks {
    pub fn record(&self, output: bool, block: &[f32]) {
        let mut peak = [0.0f32; 2];
        for pair in block.chunks_exact(2) {
            peak[0] = peak[0].max(pair[0].abs());
            peak[1] = peak[1].max(pair[1].abs());
        }
        for (i, value) in peak.into_iter().enumerate() {
            // Positive IEEE floats have the same ordering as their unsigned bits.
            self.0[2 * output as usize + i].fetch_max(value.to_bits(), Relaxed);
        }
    }

    pub(super) fn take(&self) -> [f32; 4] {
        self.0.each_ref().map(|p| f32::from_bits(p.swap(0, Relaxed)))
    }
}

#[derive(Clone, Copy)]
pub struct Display {
    levels: [f32; 4],
    history: [[f32; 2]; HISTORY],
}

impl Display {
    pub fn new() -> Cell<Self> {
        Cell::new(Self { levels: [0.; 4], history: [[0.; 2]; HISTORY] })
    }

    pub fn update(&mut self, peaks: &Peaks) {
        let block = peaks.take();
        for (level, sample) in self.levels.iter_mut().zip(block) {
            *level = sample.max(*level * 0.88);
        }
        self.history.rotate_left(1);
        self.history[HISTORY - 1] = [block[0].max(block[1]), block[2].max(block[3])];
    }

    pub unsafe fn paint(&self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let target = BeginPaint(hwnd, &mut ps);
        let mut rect = RECT::default();
        let _ = GetClientRect(hwnd, &mut rect);
        let w = rect.right;
        if w > 0 && rect.bottom >= HEIGHT {
            let dc = CreateCompatibleDC(target);
            let bitmap = CreateCompatibleBitmap(target, w, HEIGHT);
            let prev = SelectObject(dc, bitmap);
            self.draw(dc, w);
            let _ = BitBlt(target, 0, rect.bottom - HEIGHT, w, HEIGHT, dc, 0, 0, SRCCOPY);
            SelectObject(dc, prev);
            let _ = DeleteObject(bitmap);
            let _ = DeleteDC(dc);
        }
        let _ = EndPaint(hwnd, &ps);
    }

    unsafe fn draw(&self, dc: HDC, width: i32) {
        let brush = HBRUSH(GetStockObject(DC_BRUSH).0);
        let fill = |left, top, right, bottom, colour| {
            SetDCBrushColor(dc, colour);
            FillRect(dc, &RECT { left, top, right, bottom }, brush);
        };
        let text = |x, y, label: &str, colour| {
            SetTextColor(dc, colour);
            let _ = TextOutW(dc, x, y, &label.encode_utf16().collect::<Vec<_>>());
        };
        let norm = |v: f32| (1.0 + v.max(0.001).log10() / 3.0).clamp(0., 1.);
        SetBkMode(dc, TRANSPARENT);
        SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
        fill(0, 0, width, HEIGHT, COLORREF(0x262322));
        let meter_width = if width >= 480 { width / 2 } else { width };
        let right = (meter_width - 87).max(49);
        let grid = COLORREF(0x433e3c);
        for (row, label, colour) in [(0, "IN", IN), (1, "OUT", OUT)] {
            let y = 12 + row as i32 * 33;
            text(11, y, label, colour);
            let peak = self.levels[row * 2].max(self.levels[row * 2 + 1]);
            let value = if peak < 0.001 { "< -60 dBFS".into() } else {
                format!("{:.1} dBFS", 20. * peak.log10())
            };
            text(right + 9, y, &value, if peak >= 1. { RED } else { colour });
            for lane in 0..2 {
                let top = y + lane as i32 * 9;
                let level = self.levels[row * 2 + lane];
                let end = 48 + ((right - 48) as f32 * norm(level)).round() as i32;
                fill(48, top, right, top + 6, grid);
                fill(48, top, end, top + 6, if level >= 1. { RED } else { colour });
            }
        }
        if meter_width < width {
            let x = meter_width + 6;
            let span = width - x - 13;
            fill(x, 9, x + span + 1, 67, COLORREF(0x1e1b19));
            for y in [24, 38, 52] {
                fill(x, y, x + span, y + 1, grid);
            }
            SelectObject(dc, GetStockObject(DC_PEN));
            for (lane, colour) in [IN, OUT].into_iter().enumerate() {
                SetDCPenColor(dc, colour);
                for (i, sample) in self.history.iter().enumerate() {
                    let y = 65 - (norm(sample[lane]) * 54.).round() as i32;
                    let pos = x + span * i as i32 / (HISTORY - 1) as i32;
                    if i == 0 {
                        let _ = MoveToEx(dc, pos, y, None);
                    } else {
                        let _ = LineTo(dc, pos, y);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_peaks_span_blocks_and_decay_without_audio() {
        let peaks = Peaks::default();
        peaks.record(false, &[-0.8, 0.2, 0.1, 0.4]);
        peaks.record(false, &[0.2, -0.5]);
        peaks.record(true, &[0.4, -0.25]);
        let mut meter = Display::new().get();
        meter.update(&peaks);
        assert_eq!(meter.levels, [0.8, 0.5, 0.4, 0.25]);
        assert_eq!(meter.history[HISTORY - 1], [0.8, 0.4]);
        meter.update(&peaks);
        assert_eq!(meter.history[HISTORY - 1], [0.; 2]);
        assert!(meter.levels[0] < 0.8);
    }
}
