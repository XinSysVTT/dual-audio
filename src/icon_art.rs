//! Procedural dual-headphone icon renderer and ICO/DIB resource encoding.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconTheme {
    Idle,
    Active,
}

fn clamp01(v: f32) -> f32 {
    if v < 0.0 {
        0.0
    } else if v > 1.0 {
        1.0
    } else {
        v
    }
}

fn blend_pixel(buf: &mut [u8], size: u32, x: u32, y: u32, r: u8, g: u8, b: u8, alpha: f32) {
    let a = clamp01(alpha);
    if a <= 0.0 || x >= size || y >= size {
        return;
    }
    let idx = ((y * size + x) * 4) as usize;
    let dst_a = buf[idx + 3] as f32 / 255.0;
    let out_a = a + dst_a * (1.0 - a);
    if out_a <= 0.0 {
        return;
    }
    let dst_r = buf[idx] as f32 / 255.0;
    let dst_g = buf[idx + 1] as f32 / 255.0;
    let dst_b = buf[idx + 2] as f32 / 255.0;
    let src_r = r as f32 / 255.0;
    let src_g = g as f32 / 255.0;
    let src_b = b as f32 / 255.0;

    let out_r = (src_r * a + dst_r * dst_a * (1.0 - a)) / out_a;
    let out_g = (src_g * a + dst_g * dst_a * (1.0 - a)) / out_a;
    let out_b = (src_b * a + dst_b * dst_a * (1.0 - a)) / out_a;

    buf[idx] = (clamp01(out_r) * 255.0).round() as u8;
    buf[idx + 1] = (clamp01(out_g) * 255.0).round() as u8;
    buf[idx + 2] = (clamp01(out_b) * 255.0).round() as u8;
    buf[idx + 3] = (clamp01(out_a) * 255.0).round() as u8;
}

fn sdf_rounded_box(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let dx = (px - cx).abs() - hx + r;
    let dy = (py - cy).abs() - hy + r;
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    let inside = dx.max(dy).min(0.0);
    outside + inside - r
}

fn draw_arc(
    buf: &mut [u8],
    size: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    half_thickness: f32,
    y_min: f32,
    y_max: f32,
    color: (u8, u8, u8),
    aa_px: f32,
) {
    for y in 0..size {
        let py = (y as f32 + 0.5) / size as f32 * 32.0;
        if py < y_min - aa_px - half_thickness || py > y_max + aa_px + half_thickness {
            continue;
        }
        for x in 0..size {
            let px = (x as f32 + 0.5) / size as f32 * 32.0;
            let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            let ring_d = (dist - radius).abs() - half_thickness;
            let clip_top = y_min - py;
            let clip_bot = py - y_max;
            let d = ring_d.max(clip_top).max(clip_bot);
            let alpha = clamp01(0.5 - d / aa_px);
            blend_pixel(buf, size, x, y, color.0, color.1, color.2, alpha);
        }
    }
}

fn draw_headphone(
    buf: &mut [u8],
    size: u32,
    cx: f32,
    cy: f32,
    scale: f32,
    band_color: (u8, u8, u8),
    cup_color: (u8, u8, u8),
    accent: (u8, u8, u8),
) {
    let aa = (32.0 / size as f32) * 0.85;
    let r = 8.4 * scale;
    let band_ht = 1.45 * scale;
    let band_cy = cy - 0.8 * scale;

    // Headband arch
    for y in 0..size {
        let py = (y as f32 + 0.5) / size as f32 * 32.0;
        for x in 0..size {
            let px = (x as f32 + 0.5) / size as f32 * 32.0;
            let dx = px - cx;
            let dy = py - band_cy;
            let dist = (dx * dx + dy * dy).sqrt();
            if py <= band_cy + 1.8 * scale {
                let d_ring = (dist - r).abs() - band_ht;
                let alpha = clamp01(0.5 - d_ring / aa);
                blend_pixel(buf, size, x, y, band_color.0, band_color.1, band_color.2, alpha);
            }
        }
    }

    // Left and right earcups + inner accent cushions
    let cup_dx = r;
    let cup_cy = cy + 3.0 * scale;
    let cup_hx = 2.6 * scale;
    let cup_hy = 4.2 * scale;
    let cup_rad = 1.6 * scale;

    for side in [-1.0_f32, 1.0_f32] {
        let ecx = cx + side * cup_dx;
        let inner_x = ecx - side * (cup_hx * 0.55);
        for y in 0..size {
            let py = (y as f32 + 0.5) / size as f32 * 32.0;
            for x in 0..size {
                let px = (x as f32 + 0.5) / size as f32 * 32.0;
                let d_cup = sdf_rounded_box(px, py, ecx, cup_cy, cup_hx, cup_hy, cup_rad);
                let a_cup = clamp01(0.5 - d_cup / aa);
                blend_pixel(buf, size, x, y, cup_color.0, cup_color.1, cup_color.2, a_cup);

                let d_in = sdf_rounded_box(
                    px,
                    py,
                    inner_x,
                    cup_cy,
                    cup_hx * 0.42,
                    cup_hy * 0.68,
                    cup_rad * 0.4,
                );
                let a_in = clamp01(0.5 - d_in / aa);
                blend_pixel(buf, size, x, y, accent.0, accent.1, accent.2, a_in * 0.9);
            }
        }
    }
}

/// Renders a crisp `size x size` straight-alpha RGBA icon.
pub fn render_icon_rgba(size: u32, theme: IconTheme) -> Vec<u8> {
    let mut buf = vec![0u8; (size * size * 4) as usize];
    let aa = (32.0 / size as f32) * 0.85;

    let (bg_top, bg_bot, border, main_band, main_cup, main_accent, back_col, wave_col) =
        match theme {
            IconTheme::Idle => (
                (52u8, 63u8, 79u8),
                (35u8, 43u8, 56u8),
                (100u8, 118u8, 142u8),
                (210u8, 221u8, 235u8),
                (170u8, 187u8, 209u8),
                (118u8, 138u8, 166u8),
                (128u8, 146u8, 170u8),
                (148u8, 168u8, 194u8),
            ),
            IconTheme::Active => (
                (24u8, 92u8, 66u8),
                (14u8, 56u8, 42u8),
                (64u8, 214u8, 142u8),
                (235u8, 255u8, 245u8),
                (112u8, 240u8, 174u8),
                (28u8, 148u8, 98u8),
                (78u8, 214u8, 152u8),
                (176u8, 255u8, 214u8),
            ),
        };

    // Rounded dark pill badge so the icon reads crisply on both light and dark Windows taskbars.
    for y in 0..size {
        let py = (y as f32 + 0.5) / size as f32 * 32.0;
        let t = clamp01(py / 32.0);
        let r = (bg_top.0 as f32 * (1.0 - t) + bg_bot.0 as f32 * t).round() as u8;
        let g = (bg_top.1 as f32 * (1.0 - t) + bg_bot.1 as f32 * t).round() as u8;
        let b = (bg_top.2 as f32 * (1.0 - t) + bg_bot.2 as f32 * t).round() as u8;
        for x in 0..size {
            let px = (x as f32 + 0.5) / size as f32 * 32.0;
            let d = sdf_rounded_box(px, py, 16.0, 16.0, 14.5, 14.5, 6.2);
            let fill_a = clamp01(0.5 - d / aa);
            blend_pixel(&mut buf, size, x, y, r, g, b, fill_a);

            let rim_d = (d + 0.7).abs() - 0.65;
            let rim_a = clamp01(0.5 - rim_d / aa) * 0.72;
            blend_pixel(&mut buf, size, x, y, border.0, border.1, border.2, rim_a);
        }
    }

    // Back headphone (offset top-right) symbolizing dual simultaneous outputs.
    draw_headphone(
        &mut buf,
        size,
        19.6,
        12.4,
        0.64,
        back_col,
        back_col,
        bg_bot,
    );

    // Front primary headphone.
    draw_headphone(
        &mut buf,
        size,
        13.2,
        17.6,
        0.84,
        main_band,
        main_cup,
        main_accent,
    );

    // Active dual-stream soundwave indicator arcs in top-left corner.
    if theme == IconTheme::Active {
        draw_arc(
            &mut buf,
            size,
            13.2,
            20.0,
            12.2,
            0.78,
            5.0,
            12.5,
            wave_col,
            aa,
        );
        draw_arc(
            &mut buf,
            size,
            13.2,
            20.0,
            15.0,
            0.68,
            3.5,
            10.5,
            border,
            aa,
        );
    }

    buf
}

/// Encodes straight-alpha RGBA pixels into a Windows `RT_ICON` DIB resource
/// (40-byte `BITMAPINFOHEADER` with `biHeight = 2 * h`, bottom-up BGRA, plus 1-bpp AND mask).
pub fn build_dib_icon_resource(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    assert_eq!(rgba.len(), (w * h * 4) as usize);
    let xor_len = (w * h * 4) as usize;
    let mask_stride = ((w + 31) / 32) as usize * 4;
    let mask_len = mask_stride * h as usize;

    let mut out = Vec::with_capacity(40 + xor_len + mask_len);
    // BITMAPINFOHEADER
    out.extend_from_slice(&40u32.to_le_bytes()); // biSize
    out.extend_from_slice(&(w as i32).to_le_bytes()); // biWidth
    out.extend_from_slice(&((h * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    out.extend_from_slice(&((xor_len + mask_len) as u32).to_le_bytes()); // biSizeImage
    out.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    out.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    // Bottom-up BGRA pixels
    for y in (0..h).rev() {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let r = rgba[idx];
            let g = rgba[idx + 1];
            let b = rgba[idx + 2];
            let a = rgba[idx + 3];
            out.push(b);
            out.push(g);
            out.push(r);
            out.push(a);
        }
    }

    // 1-bpp AND mask (bottom-up; 1 = transparent where alpha == 0)
    let mut mask = vec![0u8; mask_len];
    for row in 0..h {
        let src_y = h - 1 - row;
        for x in 0..w {
            let a = rgba[((src_y * w + x) * 4 + 3) as usize];
            if a == 0 {
                let byte_idx = row as usize * mask_stride + (x as usize / 8);
                let bit = 7 - (x as usize % 8);
                mask[byte_idx] |= 1 << bit;
            }
        }
    }
    out.extend_from_slice(&mask);
    out
}

/// Encodes a Windows `RT_GROUP_ICON` resource (`GRPICONDIR` + single `GRPICONDIRENTRY`).
pub fn build_group_icon_resource(w: u8, h: u8, icon_byte_len: u32, icon_id: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + 14);
    // GRPICONDIR
    out.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    out.extend_from_slice(&1u16.to_le_bytes()); // idType = icon
    out.extend_from_slice(&1u16.to_le_bytes()); // idCount = 1
    // GRPICONDIRENTRY (14 bytes, NOT 16!)
    out.push(w);
    out.push(h);
    out.push(0); // bColorCount
    out.push(0); // bReserved
    out.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
    out.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
    out.extend_from_slice(&icon_byte_len.to_le_bytes()); // dwBytesInRes
    out.extend_from_slice(&icon_id.to_le_bytes()); // nId
    out
}
