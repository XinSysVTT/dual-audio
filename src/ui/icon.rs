use std::ptr;
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO};

use crate::icon_art::{render_icon_rgba, IconTheme};

pub struct OwnedIcon(pub HICON);

impl OwnedIcon {
    pub fn from_theme(size: u32, theme: IconTheme) -> Option<Self> {
        let rgba = render_icon_rgba(size, theme);
        unsafe { create_hicon_from_rgba(&rgba, size as i32, size as i32) }.map(Self)
    }

    pub fn raw(&self) -> HICON {
        self.0
    }
}

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

unsafe fn create_hicon_from_rgba(rgba: &[u8], width: i32, height: i32) -> Option<HICON> {
    if width <= 0 || height <= 0 || rgba.len() != (width * height * 4) as usize {
        return None;
    }

    // Negative biHeight creates a top-down 32-bit DIB section.
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: (width * height * 4) as u32,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [Default::default()],
    };

    let mut bits: *mut core::ffi::c_void = ptr::null_mut();
    let hbm_color: HBITMAP =
        CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    if bits.is_null() {
        let _ = DeleteObject(hbm_color);
        return None;
    }

    // Write BGRA pixels.
    let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (width * height * 4) as usize);
    for i in 0..(width * height) as usize {
        let s = i * 4;
        dst[s] = rgba[s + 2]; // B
        dst[s + 1] = rgba[s + 1]; // G
        dst[s + 2] = rgba[s]; // R
        dst[s + 3] = rgba[s + 3]; // A
    }

    // Monochrome mask bitmap (0 = use alpha channel from color bitmap).
    let mask_stride = ((width as usize + 15) / 16) * 2;
    let mask_bits = vec![0u8; mask_stride * height as usize];
    let hbm_mask = CreateBitmap(width, height, 1, 1, Some(mask_bits.as_ptr() as *const _));

    let ii = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: hbm_mask,
        hbmColor: hbm_color,
    };
    let hicon = CreateIconIndirect(&ii).ok();

    let _ = DeleteObject(hbm_color);
    let _ = DeleteObject(hbm_mask);
    hicon
}
