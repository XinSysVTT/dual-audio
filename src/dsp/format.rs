#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    F32,
    I16,
    I24Packed,
    I24In32,
    I32,
}

impl SampleFormat {
    pub fn bytes_per_sample(self) -> usize {
        match self {
            SampleFormat::I16 => 2,
            SampleFormat::I24Packed => 3,
            SampleFormat::F32 | SampleFormat::I24In32 | SampleFormat::I32 => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: SampleFormat,
    pub block_align: usize,
}

impl AudioFormat {
    pub fn new(sample_rate: u32, channels: u16, sample_format: SampleFormat) -> Self {
        let block_align = channels as usize * sample_format.bytes_per_sample();
        Self {
            sample_rate,
            channels,
            sample_format,
            block_align,
        }
    }
}

#[inline]
fn read_sample_f32(bytes: &[u8], fmt: SampleFormat) -> f32 {
    match fmt {
        SampleFormat::F32 => {
            let s = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            if s.is_finite() {
                s
            } else {
                0.0
            }
        }
        SampleFormat::I16 => {
            let s = i16::from_le_bytes([bytes[0], bytes[1]]);
            s as f32 / 32768.0
        }
        SampleFormat::I24Packed => {
            // Sign-extend 24-bit little-endian integer to i32.
            let raw = ((bytes[0] as i32) | ((bytes[1] as i32) << 8) | ((bytes[2] as i32) << 16))
                << 8
                >> 8;
            raw as f32 / 8_388_608.0
        }
        SampleFormat::I24In32 | SampleFormat::I32 => {
            // Windows stores 24-in-32 left-justified in the upper 24 bits of the i32 word.
            let s = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            (s as f64 / 2_147_483_648.0) as f32
        }
    }
}

#[inline]
fn write_sample_f32(sample: f32, fmt: SampleFormat, out: &mut [u8]) {
    let s = if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    match fmt {
        SampleFormat::F32 => {
            out[..4].copy_from_slice(&s.to_le_bytes());
        }
        SampleFormat::I16 => {
            let v = (s * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
            out[..2].copy_from_slice(&v.to_le_bytes());
        }
        SampleFormat::I24Packed => {
            let v = (s as f64 * 8_388_607.0)
                .round()
                .clamp(-8_388_608.0, 8_388_607.0) as i32;
            let b = v.to_le_bytes();
            out[0] = b[0];
            out[1] = b[1];
            out[2] = b[2];
        }
        SampleFormat::I24In32 => {
            let v24 = (s as f64 * 8_388_607.0)
                .round()
                .clamp(-8_388_608.0, 8_388_607.0) as i32;
            let shifted = v24 << 8;
            out[..4].copy_from_slice(&shifted.to_le_bytes());
        }
        SampleFormat::I32 => {
            let v = (s as f64 * 2_147_483_647.0)
                .round()
                .clamp(-2_147_483_648.0, 2_147_483_647.0) as i32;
            out[..4].copy_from_slice(&v.to_le_bytes());
        }
    }
}

/// Decodes arbitrary interleaved Windows audio frames into interleaved stereo `f32` (`[L, R, ...]`).
/// Appends into `out` after clearing it.
pub fn decode_to_stereo_f32(input: &[u8], fmt: &AudioFormat, out: &mut Vec<f32>) {
    out.clear();
    let ch = fmt.channels as usize;
    let bps = fmt.sample_format.bytes_per_sample();
    if ch == 0 || fmt.block_align < ch * bps {
        return;
    }

    let frames = input.len() / fmt.block_align;
    out.reserve(frames * 2);

    const INV_SQRT2: f32 = std::f32::consts::FRAC_1_SQRT_2;

    for f in 0..frames {
        let base = f * fmt.block_align;
        let frame = &input[base..base + fmt.block_align];
        let (l, r) = match ch {
            1 => {
                let m = read_sample_f32(&frame[0..bps], fmt.sample_format);
                (m, m)
            }
            2 => (
                read_sample_f32(&frame[0..bps], fmt.sample_format),
                read_sample_f32(&frame[bps..2 * bps], fmt.sample_format),
            ),
            6 => {
                // 5.1 layout: FL, FR, FC, LFE, SL, SR
                let fl = read_sample_f32(&frame[0..bps], fmt.sample_format);
                let fr = read_sample_f32(&frame[bps..2 * bps], fmt.sample_format);
                let fc = read_sample_f32(&frame[2 * bps..3 * bps], fmt.sample_format);
                let sl = read_sample_f32(&frame[4 * bps..5 * bps], fmt.sample_format);
                let sr = read_sample_f32(&frame[5 * bps..6 * bps], fmt.sample_format);
                (
                    (fl + INV_SQRT2 * fc + INV_SQRT2 * sl).clamp(-1.0, 1.0),
                    (fr + INV_SQRT2 * fc + INV_SQRT2 * sr).clamp(-1.0, 1.0),
                )
            }
            8 => {
                // 7.1 layout (common on Logitech G HUB headsets): FL, FR, FC, LFE, BL, BR, SL, SR
                let fl = read_sample_f32(&frame[0..bps], fmt.sample_format);
                let fr = read_sample_f32(&frame[bps..2 * bps], fmt.sample_format);
                let fc = read_sample_f32(&frame[2 * bps..3 * bps], fmt.sample_format);
                let bl = read_sample_f32(&frame[4 * bps..5 * bps], fmt.sample_format);
                let br = read_sample_f32(&frame[5 * bps..6 * bps], fmt.sample_format);
                let sl = read_sample_f32(&frame[6 * bps..7 * bps], fmt.sample_format);
                let sr = read_sample_f32(&frame[7 * bps..8 * bps], fmt.sample_format);
                (
                    (fl + INV_SQRT2 * fc + 0.5 * (bl + sl)).clamp(-1.0, 1.0),
                    (fr + INV_SQRT2 * fc + 0.5 * (br + sr)).clamp(-1.0, 1.0),
                )
            }
            n => {
                let mut l = read_sample_f32(&frame[0..bps], fmt.sample_format);
                let mut r = read_sample_f32(&frame[bps..2 * bps], fmt.sample_format);
                let fold = 0.5 / (n - 2) as f32;
                for c in 2..n {
                    let s = read_sample_f32(&frame[c * bps..(c + 1) * bps], fmt.sample_format);
                    if c == 2 {
                        l += s * 0.5;
                        r += s * 0.5;
                    } else if c % 2 == 0 {
                        l += s * fold;
                    } else {
                        r += s * fold;
                    }
                }
                (l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0))
            }
        };
        out.push(l);
        out.push(r);
    }
}

/// Encodes interleaved stereo `f32` frames (`[L, R, ...]`) into the target output format.
/// For 3+ channel outputs (e.g., 7.1 Logitech G headsets), places stereo on FL/FR and zeroes remaining channels.
pub fn encode_from_stereo_f32(stereo: &[f32], fmt: &AudioFormat, out: &mut [u8]) {
    let ch = fmt.channels as usize;
    let bps = fmt.sample_format.bytes_per_sample();
    if ch == 0 || fmt.block_align < ch * bps {
        return;
    }

    let in_frames = stereo.len() / 2;
    let out_frames = out.len() / fmt.block_align;
    let frames = in_frames.min(out_frames);

    for f in 0..frames {
        let l = stereo[f * 2];
        let r = stereo[f * 2 + 1];
        let base = f * fmt.block_align;
        let frame = &mut out[base..base + fmt.block_align];
        // Zero any trailing padding bytes inside the frame.
        if fmt.block_align > ch * bps {
            frame.fill(0);
        }
        match ch {
            1 => {
                let m = 0.5 * (l + r);
                write_sample_f32(m, fmt.sample_format, &mut frame[0..bps]);
            }
            2 => {
                write_sample_f32(l, fmt.sample_format, &mut frame[0..bps]);
                write_sample_f32(r, fmt.sample_format, &mut frame[bps..2 * bps]);
            }
            n => {
                write_sample_f32(l, fmt.sample_format, &mut frame[0..bps]);
                write_sample_f32(r, fmt.sample_format, &mut frame[bps..2 * bps]);
                for c in 2..n {
                    frame[c * bps..(c + 1) * bps].fill(0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all_sample_formats_stereo() {
        let src = vec![0.0_f32, 0.5, -0.5, 0.99, -0.99, 0.25, -0.25, 0.0];
        let formats = [
            (SampleFormat::F32, 1e-6_f32),
            (SampleFormat::I16, 1e-3_f32),
            (SampleFormat::I24Packed, 1e-5_f32),
            (SampleFormat::I24In32, 1e-5_f32),
            (SampleFormat::I32, 1e-6_f32),
        ];

        for (sf, tol) in formats {
            let fmt = AudioFormat::new(48_000, 2, sf);
            let mut raw = vec![0u8; (src.len() / 2) * fmt.block_align];
            encode_from_stereo_f32(&src, &fmt, &mut raw);
            let mut decoded = Vec::new();
            decode_to_stereo_f32(&raw, &fmt, &mut decoded);
            assert_eq!(decoded.len(), src.len(), "len mismatch for {sf:?}");
            for (i, (&a, &b)) in src.iter().zip(decoded.iter()).enumerate() {
                assert!(
                    (a - b).abs() <= tol,
                    "sample {i} mismatch for {sf:?}: expected {a}, got {b}"
                );
            }
        }
    }

    #[test]
    fn decode_mono_51_71_and_encode_71() {
        // Mono -> stereo duplicate
        let mono_fmt = AudioFormat::new(48_000, 1, SampleFormat::F32);
        let mut mono_bytes = Vec::new();
        mono_bytes.extend_from_slice(&0.4_f32.to_le_bytes());
        let mut out = Vec::new();
        decode_to_stereo_f32(&mono_bytes, &mono_fmt, &mut out);
        assert_eq!(out, vec![0.4, 0.4]);

        // 5.1 -> stereo fold
        let fmt51 = AudioFormat::new(48_000, 6, SampleFormat::F32);
        let frame51 = [0.2_f32, 0.3, 0.4, 0.9, 0.1, 0.2];
        let raw51: Vec<u8> = frame51.iter().flat_map(|v| v.to_le_bytes()).collect();
        decode_to_stereo_f32(&raw51, &fmt51, &mut out);
        let expected_l = 0.2 + std::f32::consts::FRAC_1_SQRT_2 * (0.4 + 0.1);
        let expected_r = 0.3 + std::f32::consts::FRAC_1_SQRT_2 * (0.4 + 0.2);
        assert!((out[0] - expected_l).abs() < 1e-5);
        assert!((out[1] - expected_r).abs() < 1e-5);

        // 7.1 -> stereo fold
        let fmt71 = AudioFormat::new(48_000, 8, SampleFormat::F32);
        let frame71 = [0.2_f32, 0.1, 0.2, 0.8, 0.2, 0.4, 0.4, 0.2];
        let raw71: Vec<u8> = frame71.iter().flat_map(|v| v.to_le_bytes()).collect();
        decode_to_stereo_f32(&raw71, &fmt71, &mut out);
        let exp71_l = 0.2 + std::f32::consts::FRAC_1_SQRT_2 * 0.2 + 0.5 * (0.2 + 0.4);
        let exp71_r = 0.1 + std::f32::consts::FRAC_1_SQRT_2 * 0.2 + 0.5 * (0.4 + 0.2);
        assert!((out[0] - exp71_l).abs() < 1e-5);
        assert!((out[1] - exp71_r).abs() < 1e-5);

        // Stereo -> 7.1 puts stereo on FL/FR and zeroes remaining 6 channels
        let mut encoded71 = vec![0xFFu8; fmt71.block_align];
        encode_from_stereo_f32(&[0.5, -0.5], &fmt71, &mut encoded71);
        let vals: Vec<f32> = encoded71
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        assert_eq!(vals, vec![0.5, -0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    }
}
