use super::ringbuf::StereoRingBuffer;

const BASE_LATENCY_MS: f64 = 25.0;
const OVERRUN_HYSTERESIS_SEC: f64 = 0.15;
const KP: f64 = 0.20;
const KI: f64 = 0.008;
const MAX_INTEGRAL_ADJ: f64 = 0.003;
const MAX_TOTAL_ADJ: f64 = 0.005;
const FADE_IN_MS: f64 = 2.0;
const CROSSFADE_MS: f64 = 4.0;
const GAIN_SMOOTH_ALPHA: f32 = 0.005;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlayState {
    Prebuffering,
    Playing,
}

#[derive(Clone, Copy, Debug)]
pub struct BlockMetrics {
    pub peak: f32,
    pub latency_ms: f64,
    pub underruns: u64,
    pub overruns: u64,
}

/// Adaptive cubic-Hermite resampler with a critically damped PI clock-drift controller,
/// click-free transitions/fades, smooth volume/mute gain ramping, and soft limiting.
pub struct AdaptiveResampler {
    capture_rate: f64,
    render_rate: f64,
    base_ratio: f64,
    state: PlayState,
    h: [[f32; 2]; 4],
    frac: f64,
    avg_fill: f64,
    integrator: f64,
    gain: f32,
    last_out: [f32; 2],
    fade_in_pos: usize,
    fade_in_len: usize,
    xfade_from: [f32; 2],
    xfade_pos: usize,
    xfade_len: usize,
    underruns: u64,
    overruns: u64,
    last_latency_ms: f64,
}

#[inline]
fn catmull_rom(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let a0 = -0.5 * y0 + 1.5 * y1 - 1.5 * y2 + 0.5 * y3;
    let a1 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let a2 = -0.5 * y0 + 0.5 * y2;
    let a3 = y1;
    ((a0 * t + a1) * t + a2) * t + a3
}

#[inline]
fn soft_limit(x: f32) -> f32 {
    let ax = x.abs();
    if ax <= 0.95 {
        x
    } else {
        let sign = x.signum();
        let excess = (ax - 0.95) / 0.05;
        (sign * (0.95 + 0.05 * excess.tanh())).clamp(-1.0, 1.0)
    }
}

impl AdaptiveResampler {
    pub fn new(capture_rate: u32, render_rate: u32) -> Self {
        let cap = capture_rate.max(1) as f64;
        let ren = render_rate.max(1) as f64;
        let fade_in_len = ((FADE_IN_MS * ren / 1000.0).round() as usize).max(16);
        let xfade_len = ((CROSSFADE_MS * ren / 1000.0).round() as usize).max(32);
        Self {
            capture_rate: cap,
            render_rate: ren,
            base_ratio: cap / ren,
            state: PlayState::Prebuffering,
            h: [[0.0; 2]; 4],
            frac: 0.0,
            avg_fill: 0.0,
            integrator: 0.0,
            gain: 1.0,
            last_out: [0.0; 2],
            fade_in_pos: fade_in_len,
            fade_in_len,
            xfade_from: [0.0; 2],
            xfade_pos: xfade_len,
            xfade_len,
            underruns: 0,
            overruns: 0,
            last_latency_ms: BASE_LATENCY_MS,
        }
    }

    pub fn underruns(&self) -> u64 {
        self.underruns
    }

    pub fn overruns(&self) -> u64 {
        self.overruns
    }

    #[cfg(test)]
    pub fn avg_fill_frames(&self) -> f64 {
        self.avg_fill
    }

    #[inline]
    fn target_frames(&self, ring: &StereoRingBuffer, user_delay_ms: u32) -> f64 {
        let desired = (BASE_LATENCY_MS + user_delay_ms as f64) * self.capture_rate / 1000.0;
        let max_safe = (ring.capacity() as f64 - 4096.0).max(64.0);
        desired.clamp(64.0, max_safe)
    }

    fn prime_history(&mut self, ring: &StereoRingBuffer) -> bool {
        if ring.available_frames() < 4 {
            return false;
        }
        for slot in &mut self.h {
            if let Some(frame) = ring.pop_frame() {
                *slot = frame;
            } else {
                return false;
            }
        }
        self.frac = 0.0;
        true
    }

    /// Renders `out_frames` interleaved stereo frames into `out` (`out.len() >= out_frames * 2`).
    pub fn render_block(
        &mut self,
        ring: &StereoRingBuffer,
        out: &mut [f32],
        out_frames: usize,
        volume_pct: u32,
        muted: bool,
        user_delay_ms: u32,
    ) -> BlockMetrics {
        debug_assert!(out.len() >= out_frames * 2);
        let target_gain = if muted {
            0.0
        } else {
            (volume_pct.min(150) as f32) / 100.0
        };
        let target = self.target_frames(ring, user_delay_ms);
        let mut peak = 0.0_f32;

        if out_frames == 0 {
            return BlockMetrics {
                peak,
                latency_ms: self.last_latency_ms,
                underruns: self.underruns,
                overruns: self.overruns,
            };
        }

        // Prebuffer until we reach target fill (keeps latency predictable and startup click-free).
        if self.state == PlayState::Prebuffering {
            let avail = ring.available_frames() as f64;
            self.last_latency_ms = avail * 1000.0 / self.capture_rate;
            if avail < target {
                out[..out_frames * 2].fill(0.0);
                self.gain = target_gain;
                self.last_out = [0.0; 2];
                return BlockMetrics {
                    peak: 0.0,
                    latency_ms: self.last_latency_ms,
                    underruns: self.underruns,
                    overruns: self.overruns,
                };
            }
            if !self.prime_history(ring) {
                out[..out_frames * 2].fill(0.0);
                return BlockMetrics {
                    peak: 0.0,
                    latency_ms: self.last_latency_ms,
                    underruns: self.underruns,
                    overruns: self.overruns,
                };
            }
            self.avg_fill = ring.available_frames() as f64;
            self.integrator = 0.0;
            self.fade_in_pos = 0;
            self.xfade_pos = self.xfade_len;
            self.gain = target_gain;
            self.state = PlayState::Playing;
        }

        // Handle large delay changes or overrun (e.g., delay slider adjusted or OS thread stall).
        let avail_now = ring.available_frames() as f64;
        let overrun_thresh = target + OVERRUN_HYSTERESIS_SEC * self.capture_rate;
        if avail_now > overrun_thresh {
            let excess = (avail_now - target).round() as usize;
            self.xfade_from = self.last_out;
            self.xfade_pos = 0;
            ring.skip_frames(excess);
            self.overruns += 1;
            if !self.prime_history(ring) {
                out[..out_frames * 2].fill(0.0);
                self.state = PlayState::Prebuffering;
                return BlockMetrics {
                    peak: 0.0,
                    latency_ms: 0.0,
                    underruns: self.underruns,
                    overruns: self.overruns,
                };
            }
            self.avg_fill = ring.available_frames() as f64;
        } else if (target - avail_now) > 0.04 * self.capture_rate {
            // User increased delay offset substantially: fade out cleanly and re-prebuffer
            // rather than pitching audio down for tens of seconds.
            let fade_len = out_frames.min(self.fade_in_len);
            let start_out = self.last_out;
            for k in 0..fade_len {
                let g = 1.0 - ((k + 1) as f32 / fade_len as f32);
                out[k * 2] = start_out[0] * g;
                out[k * 2 + 1] = start_out[1] * g;
            }
            out[fade_len * 2..out_frames * 2].fill(0.0);
            self.last_out = [0.0; 2];
            self.state = PlayState::Prebuffering;
            self.last_latency_ms = avail_now * 1000.0 / self.capture_rate;
            return BlockMetrics {
                peak: 0.0,
                latency_ms: self.last_latency_ms,
                underruns: self.underruns,
                overruns: self.overruns,
            };
        }

        // Critically damped PI clock-drift controller.
        let avail_ctrl = ring.available_frames() as f64;
        self.last_latency_ms = avail_ctrl * 1000.0 / self.capture_rate;
        self.avg_fill = 0.98 * self.avg_fill + 0.02 * avail_ctrl;
        let error_sec = (self.avg_fill - target) / self.capture_rate;
        let dt_sec = out_frames as f64 / self.render_rate;
        self.integrator = (self.integrator + KI * error_sec * dt_sec)
            .clamp(-MAX_INTEGRAL_ADJ, MAX_INTEGRAL_ADJ);
        let rate_adj = (KP * error_sec + self.integrator).clamp(-MAX_TOTAL_ADJ, MAX_TOTAL_ADJ);
        let step = (self.base_ratio * (1.0 + rate_adj)).max(0.01);

        let mut hit_underrun_at = None;
        for i in 0..out_frames {
            while self.frac >= 1.0 {
                match ring.pop_frame() {
                    Some(next) => {
                        self.h[0] = self.h[1];
                        self.h[1] = self.h[2];
                        self.h[2] = self.h[3];
                        self.h[3] = next;
                        self.frac -= 1.0;
                    }
                    None => {
                        hit_underrun_at = Some(i);
                        break;
                    }
                }
            }
            if hit_underrun_at.is_some() {
                break;
            }

            let t = self.frac as f32;
            let mut l = catmull_rom(self.h[0][0], self.h[1][0], self.h[2][0], self.h[3][0], t);
            let mut r = catmull_rom(self.h[0][1], self.h[1][1], self.h[2][1], self.h[3][1], t);

            // Smooth fade-in after prebuffer
            if self.fade_in_pos < self.fade_in_len {
                let g = self.fade_in_pos as f32 / self.fade_in_len as f32;
                l *= g;
                r *= g;
                self.fade_in_pos += 1;
            }

            // Click-free gain smoothing
            self.gain += (target_gain - self.gain) * GAIN_SMOOTH_ALPHA;
            l = soft_limit(l * self.gain);
            r = soft_limit(r * self.gain);

            // Smooth crossfade after overrun trim
            if self.xfade_pos < self.xfade_len {
                let alpha = self.xfade_pos as f32 / self.xfade_len as f32;
                l = self.xfade_from[0] * (1.0 - alpha) + l * alpha;
                r = self.xfade_from[1] * (1.0 - alpha) + r * alpha;
                self.xfade_pos += 1;
            }

            self.last_out = [l, r];
            out[i * 2] = l;
            out[i * 2 + 1] = r;
            let p = l.abs().max(r.abs());
            if p > peak {
                peak = p;
            }
            self.frac += step;
        }

        if let Some(start) = hit_underrun_at {
            // Smooth fade-out to zero over remaining frames in this block.
            let remain = out_frames - start;
            let start_out = self.last_out;
            for k in 0..remain {
                let g = 1.0 - ((k + 1) as f32 / remain as f32);
                let l = start_out[0] * g;
                let r = start_out[1] * g;
                out[(start + k) * 2] = l;
                out[(start + k) * 2 + 1] = r;
            }
            self.last_out = [0.0; 2];
            self.underruns += 1;
            self.state = PlayState::Prebuffering;
        }

        BlockMetrics {
            peak,
            latency_ms: self.last_latency_ms,
            underruns: self.underruns,
            overruns: self.overruns,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    fn estimate_frequency(samples_l: &[f32], sample_rate: f64) -> f64 {
        let mut crossings = 0usize;
        for w in samples_l.windows(2) {
            if w[0] <= 0.0 && w[1] > 0.0 {
                crossings += 1;
            }
        }
        let duration_sec = samples_l.len() as f64 / sample_rate;
        crossings as f64 / duration_sec
    }

    #[test]
    fn resampler_48k_to_48k_fidelity() {
        let ring = StereoRingBuffer::with_default_capacity();
        let mut rs = AdaptiveResampler::new(48_000, 48_000);
        let freq = 440.0;
        let block = 480usize;
        let mut in_buf = vec![0.0_f32; block * 2];
        let mut out_buf = vec![0.0_f32; block * 2];
        let mut captured_l = Vec::new();
        let mut phase = 0.0_f64;

        for b in 0..100 {
            for i in 0..block {
                let s = (0.5 * (TAU * freq * phase / 48_000.0).sin()) as f32;
                in_buf[i * 2] = s;
                in_buf[i * 2 + 1] = -s;
                phase += 1.0;
            }
            ring.push_stereo(&in_buf);
            let m = rs.render_block(&ring, &mut out_buf, block, 100, false, 0);
            if b >= 20 {
                for i in 0..block {
                    captured_l.push(out_buf[i * 2]);
                    assert!((out_buf[i * 2] + out_buf[i * 2 + 1]).abs() < 1e-4);
                }
                assert!(m.peak > 0.45 && m.peak < 0.55);
            }
        }
        assert_eq!(rs.underruns(), 0);
        assert_eq!(rs.overruns(), 0);
        let est = estimate_frequency(&captured_l, 48_000.0);
        assert!((est - freq).abs() < 2.0, "expected ~440 Hz, got {est}");
    }

    #[test]
    fn resampler_rate_conversion_44100_to_48000_and_back() {
        for (in_rate, out_rate) in [(44_100u32, 48_000u32), (48_000u32, 44_100u32)] {
            let ring = StereoRingBuffer::with_default_capacity();
            let mut rs = AdaptiveResampler::new(in_rate, out_rate);
            let freq = 1000.0_f64;
            let tick_ms = 0.01_f64; // 10 ms ticks
            let mut in_accum = 0.0_f64;
            let mut out_accum = 0.0_f64;
            let mut phase = 0.0_f64;
            let mut rendered_l = Vec::new();

            for tick in 0..200 {
                in_accum += in_rate as f64 * tick_ms;
                let n_in = in_accum.floor() as usize;
                in_accum -= n_in as f64;
                let mut in_buf = vec![0.0_f32; n_in * 2];
                for i in 0..n_in {
                    let s = (0.4 * (TAU * freq * phase / in_rate as f64).sin()) as f32;
                    in_buf[i * 2] = s;
                    in_buf[i * 2 + 1] = s;
                    phase += 1.0;
                }
                ring.push_stereo(&in_buf);

                out_accum += out_rate as f64 * tick_ms;
                let n_out = out_accum.floor() as usize;
                out_accum -= n_out as f64;
                let mut out_buf = vec![0.0_f32; n_out * 2];
                rs.render_block(&ring, &mut out_buf, n_out, 100, false, 0);
                if tick >= 30 {
                    for i in 0..n_out {
                        rendered_l.push(out_buf[i * 2]);
                    }
                }
            }

            assert_eq!(rs.underruns(), 0, "underrun for {in_rate}->{out_rate}");
            assert_eq!(rs.overruns(), 0, "overrun for {in_rate}->{out_rate}");
            let est = estimate_frequency(&rendered_l, out_rate as f64);
            assert!(
                (est - freq).abs() < 3.0,
                "expected ~1000 Hz for {in_rate}->{out_rate}, got {est}"
            );
        }
    }

    #[test]
    fn resampler_handles_plus_and_minus_250ppm_drift_60s() {
        for drift_ppm in [250.0_f64, -250.0_f64] {
            let ring = StereoRingBuffer::with_default_capacity();
            let base_rate = 48_000.0_f64;
            let actual_in_rate = base_rate * (1.0 + drift_ppm / 1_000_000.0);
            let mut rs = AdaptiveResampler::new(48_000, 48_000);
            let block = 480usize; // 10 ms at 48 kHz
            let mut in_accum = 0.0_f64;
            let mut out_buf = vec![0.0_f32; block * 2];
            let mut phase = 0.0_f64;

            for _ in 0..6_000 {
                in_accum += actual_in_rate * 0.01;
                let n_in = in_accum.floor() as usize;
                in_accum -= n_in as f64;
                let mut in_buf = vec![0.0_f32; n_in * 2];
                for i in 0..n_in {
                    let s = (0.3 * (TAU * 440.0 * phase / actual_in_rate).sin()) as f32;
                    in_buf[i * 2] = s;
                    in_buf[i * 2 + 1] = s;
                    phase += 1.0;
                }
                ring.push_stereo(&in_buf);
                rs.render_block(&ring, &mut out_buf, block, 100, false, 0);
            }

            assert_eq!(rs.underruns(), 0, "underrun at drift {drift_ppm} ppm");
            assert_eq!(rs.overruns(), 0, "overrun at drift {drift_ppm} ppm");
            let target = BASE_LATENCY_MS * base_rate / 1000.0;
            let err_ms = (rs.avg_fill_frames() - target).abs() * 1000.0 / base_rate;
            assert!(
                err_ms < 2.0,
                "drift {drift_ppm} ppm failed to converge (err = {err_ms:.2} ms)"
            );
        }
    }

    #[test]
    fn resampler_dynamic_delay_mute_and_soft_limit() {
        let ring = StereoRingBuffer::with_default_capacity();
        let mut rs = AdaptiveResampler::new(48_000, 48_000);
        let block = 480usize;
        let mut in_buf = vec![0.0_f32; block * 2];
        let mut out_buf = vec![0.0_f32; block * 2];
        let mut phase = 0.0_f64;

        for tick in 0..160 {
            for i in 0..block {
                let s = (0.8 * (TAU * 500.0 * phase / 48_000.0).sin()) as f32;
                in_buf[i * 2] = s;
                in_buf[i * 2 + 1] = s;
                phase += 1.0;
            }
            ring.push_stereo(&in_buf);
            let (vol, muted, delay) = if tick < 40 {
                (100, false, 0)
            } else if tick < 80 {
                (150, false, 200)
            } else if tick < 120 {
                (100, true, 200)
            } else {
                (100, false, 0)
            };
            rs.render_block(&ring, &mut out_buf, block, vol, muted, delay);
            for &s in &out_buf {
                assert!(s.is_finite() && (-1.0..=1.0).contains(&s));
            }
        }
        // After returning to 0 ms delay from 200 ms, overrun trim should have occurred once and kept output bounded.
        assert!(rs.overruns() >= 1);
        assert_eq!(rs.underruns(), 0);
    }
}
