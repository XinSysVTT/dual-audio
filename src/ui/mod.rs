mod icon;

use std::sync::Arc;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, HBRUSH, HFONT, HGDIOBJ, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    COLOR_BTNFACE, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_BOLD, FW_NORMAL,
    OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, BST_CHECKED, BST_UNCHECKED, ICC_BAR_CLASSES, ICC_PROGRESS_CLASS,
    ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, PBM_SETPOS, PBM_SETRANGE32, PROGRESS_CLASSW,
    TBM_SETPOS, TBM_SETRANGEMAX, TBM_SETRANGEMIN, TBM_SETTICFREQ, TBS_AUTOTICKS, TB_ENDTRACK,
    TB_THUMBTRACK, TRACKBAR_CLASSW,
};
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CheckMenuItem, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, IsWindowVisible, KillTimer, LoadCursorW, MessageBoxW, PostMessageW,
    PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SendMessageW, SetForegroundWindow,
    SetMenuDefaultItem, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    TrackPopupMenu, TranslateMessage, BM_GETCHECK, BM_SETCHECK, BN_CLICKED, BS_AUTOCHECKBOX,
    BS_DEFPUSHBUTTON, BS_GROUPBOX, BS_PUSHBUTTON, CBN_SELCHANGE, CBS_DROPDOWNLIST, CB_ADDSTRING,
    CB_GETCURSEL, CB_RESETCONTENT, CB_SETCURSEL, CW_USEDEFAULT, GWLP_USERDATA, HMENU, IDC_ARROW,
    MB_ICONERROR, MB_OK, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, SM_CXSCREEN,
    SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
    WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_DPICHANGED, WM_HSCROLL, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
    WM_NCDESTROY, WM_NULL, WM_RBUTTONUP, WM_SETFONT, WM_TIMER, WM_USER, WNDCLASSEXW, WS_CAPTION,
    WS_CHILD, WS_EX_CONTROLPARENT, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP,
    WS_VISIBLE, WS_VSCROLL,
};

use crate::audio::{
    enumerate_render_devices, get_endpoint_volume, register_device_notifications,
    set_endpoint_volume, AudioDeviceInfo, DeviceNotificationRegistration, EngineHandle,
    EngineState,
};
use crate::config::{default_config_path, resolve_device_index, AppConfig, MAX_DELAY_MS};
use crate::icon_art::IconTheme;
use crate::ui::icon::OwnedIcon;

const WINDOW_CLASS: PCWSTR = w!("DualAudioMainWindowClass");
const MUTEX_NAME: PCWSTR = w!("Local\\DualAudio_SingleInstance_Mutex");

const TRAY_ICON_ID: u32 = 1;
const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_DEVICES_CHANGED: u32 = WM_APP + 2;
const WM_APP_SHOW_WINDOW: u32 = WM_APP + 3;

const TIMER_UI_POLL: usize = 1;
const TBM_GETPOS: u32 = WM_USER;

// Control IDs
const IDC_CMB_PRIMARY: i32 = 101;
const IDC_BTN_REFRESH: i32 = 102;
const IDC_TRK_PRI_VOL: i32 = 103;
const IDC_CHK_PRI_MUTE: i32 = 104;

const IDC_CMB_SECONDARY: i32 = 201;
const IDC_TRK_SEC_VOL: i32 = 202;
const IDC_CHK_SEC_MUTE: i32 = 203;

const IDC_TRK_DELAY: i32 = 301;
const IDC_BTN_RESET_DELAY: i32 = 302;
const IDC_CHK_AUTOSTART: i32 = 303;
const IDC_CHK_MIN_TRAY: i32 = 304;

const IDC_BTN_TOGGLE: i32 = 401;
const IDC_BTN_SWAP: i32 = 402;
const IDC_BTN_HIDE: i32 = 403;

// Tray menu command IDs
const IDM_TRAY_SHOW: usize = 1001;
const IDM_TRAY_TOGGLE: usize = 1002;
const IDM_TRAY_MUTE_SEC: usize = 1003;
const IDM_TRAY_QUIT: usize = 1004;

// Logical client area dimensions at 96 DPI (100% scale).
const CLIENT_W: i32 = 480;
const CLIENT_H: i32 = 436;

const SS_LEFT: u32 = 0x0000_0000;
const SS_RIGHT: u32 = 0x0000_0002;
const SS_NOPREFIX: u32 = 0x0000_0080;
const SS_ENDELLIPSIS: u32 = 0x0000_4000;

struct SendHwnd(isize);

impl SendHwnd {
    fn hwnd(&self) -> HWND {
        HWND(self.0 as *mut core::ffi::c_void)
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn scale(px: i32, dpi: u32) -> i32 {
    ((px as i64 * dpi as i64) + 48) as i32 / 96
}

fn set_text(hwnd: HWND, text: &str) {
    let w = to_wide(text);
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
    }
}

fn create_ui_font(dpi: u32, pt: f32, bold: bool) -> HFONT {
    let height = -((pt * dpi as f32 / 72.0).round() as i32);
    let weight = if bold { FW_BOLD.0 } else { FW_NORMAL.0 } as i32;
    let face = to_wide("Segoe UI");
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face.as_ptr()),
        )
    }
}

struct Controls {
    lbl_status: HWND,
    lbl_substatus: HWND,
    lbl_meter: HWND,
    prog_meter: HWND,

    grp_primary: HWND,
    cmb_primary: HWND,
    btn_refresh: HWND,
    lbl_pri_vol_title: HWND,
    trk_pri_vol: HWND,
    lbl_pri_vol_val: HWND,
    chk_pri_mute: HWND,

    grp_secondary: HWND,
    cmb_secondary: HWND,
    lbl_sec_vol_title: HWND,
    trk_sec_vol: HWND,
    lbl_sec_vol_val: HWND,
    chk_sec_mute: HWND,

    grp_sync: HWND,
    lbl_delay_title: HWND,
    trk_delay: HWND,
    lbl_delay_val: HWND,
    btn_reset_delay: HWND,
    chk_autostart: HWND,
    chk_min_tray: HWND,

    btn_toggle: HWND,
    btn_swap: HWND,
    btn_hide: HWND,
}

impl Controls {
    fn all_normal(&self) -> [HWND; 22] {
        [
            self.lbl_substatus,
            self.lbl_meter,
            self.grp_primary,
            self.cmb_primary,
            self.btn_refresh,
            self.lbl_pri_vol_title,
            self.trk_pri_vol,
            self.lbl_pri_vol_val,
            self.chk_pri_mute,
            self.grp_secondary,
            self.cmb_secondary,
            self.lbl_sec_vol_title,
            self.trk_sec_vol,
            self.lbl_sec_vol_val,
            self.chk_sec_mute,
            self.grp_sync,
            self.lbl_delay_title,
            self.trk_delay,
            self.lbl_delay_val,
            self.btn_reset_delay,
            self.chk_autostart,
            self.chk_min_tray,
        ]
    }
}

struct AppState {
    hwnd: HWND,
    dpi: u32,
    font_regular: HFONT,
    font_bold: HFONT,
    icon_idle: OwnedIcon,
    icon_active: OwnedIcon,
    tray_active_visual: bool,
    last_tooltip: String,
    last_status: String,
    last_substatus: String,
    wm_taskbar_created: u32,

    controls: Controls,
    config: AppConfig,
    config_path: std::path::PathBuf,
    devices: Vec<AudioDeviceInfo>,
    engine: EngineHandle,
    _notif_reg: Option<DeviceNotificationRegistration>,

    mirroring_requested: bool,
    quitting: bool,
    updating_ui: bool,
    dragging_pri_vol: bool,
    poll_counter: u32,
    pri_vol_pct: u32,
    pri_muted: bool,
}

impl AppState {
    fn apply_fonts(&self) {
        unsafe {
            SendMessageW(
                self.controls.lbl_status,
                WM_SETFONT,
                WPARAM(self.font_bold.0 as usize),
                LPARAM(1),
            );
            for h in self.controls.all_normal() {
                SendMessageW(h, WM_SETFONT, WPARAM(self.font_regular.0 as usize), LPARAM(1));
            }
            for h in [
                self.controls.btn_toggle,
                self.controls.btn_swap,
                self.controls.btn_hide,
            ] {
                SendMessageW(h, WM_SETFONT, WPARAM(self.font_regular.0 as usize), LPARAM(1));
            }
        }
    }

    fn layout_controls(&self) {
        let d = self.dpi;
        let mv = |hwnd: HWND, x: i32, y: i32, w: i32, h: i32| unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                scale(x, d),
                scale(y, d),
                scale(w, d),
                scale(h, d),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        };

        let c = &self.controls;
        mv(c.lbl_status, 14, 12, 452, 22);
        mv(c.lbl_substatus, 14, 34, 310, 16);
        mv(c.lbl_meter, 326, 34, 38, 16);
        mv(c.prog_meter, 368, 36, 98, 12);

        mv(c.grp_primary, 14, 62, 452, 104);
        mv(c.cmb_primary, 26, 84, 348, 260);
        mv(c.btn_refresh, 382, 83, 72, 26);
        mv(c.lbl_pri_vol_title, 26, 124, 52, 18);
        mv(c.trk_pri_vol, 78, 119, 248, 28);
        mv(c.lbl_pri_vol_val, 332, 124, 46, 18);
        mv(c.chk_pri_mute, 386, 122, 66, 22);

        mv(c.grp_secondary, 14, 178, 452, 104);
        mv(c.cmb_secondary, 26, 200, 428, 260);
        mv(c.lbl_sec_vol_title, 26, 240, 52, 18);
        mv(c.trk_sec_vol, 78, 235, 248, 28);
        mv(c.lbl_sec_vol_val, 332, 240, 46, 18);
        mv(c.chk_sec_mute, 386, 238, 66, 22);

        mv(c.grp_sync, 14, 294, 452, 84);
        mv(c.lbl_delay_title, 26, 316, 78, 18);
        mv(c.trk_delay, 104, 311, 180, 28);
        mv(c.lbl_delay_val, 288, 316, 96, 18);
        mv(c.btn_reset_delay, 392, 313, 62, 24);
        mv(c.chk_autostart, 26, 348, 216, 20);
        mv(c.chk_min_tray, 250, 348, 204, 20);

        mv(c.btn_toggle, 14, 390, 176, 32);
        mv(c.btn_swap, 200, 390, 132, 32);
        mv(c.btn_hide, 342, 390, 124, 32);
    }

    fn save_config(&self) {
        let _ = self.config.save_to_path(&self.config_path);
    }

    fn refresh_devices(&mut self) {
        self.devices = enumerate_render_devices().unwrap_or_default();
        let pairs: Vec<(String, String)> = self
            .devices
            .iter()
            .map(|d| (d.id.clone(), d.name.clone()))
            .collect();

        // Resolve primary index in combo box (0 = Follow Default, 1..N = explicit device).
        let pri_combo_idx = if self.config.primary_device_id.is_some()
            || self.config.primary_device_name.is_some()
        {
            resolve_device_index(
                &pairs,
                self.config.primary_device_id.as_deref(),
                self.config.primary_device_name.as_deref(),
            )
            .map(|i| i + 1)
            .unwrap_or(0)
        } else {
            0
        };

        // Resolve secondary index in combo box (0..N-1). On first run, auto-pick first non-default device.
        let mut sec_combo_idx = resolve_device_index(
            &pairs,
            self.config.secondary_device_id.as_deref(),
            self.config.secondary_device_name.as_deref(),
        );
        if sec_combo_idx.is_none()
            && self.config.secondary_device_id.is_none()
            && self.config.secondary_device_name.is_none()
        {
            let target_pri_id = if pri_combo_idx > 0 {
                self.devices.get(pri_combo_idx - 1).map(|d| d.id.as_str())
            } else {
                self.devices
                    .iter()
                    .find(|d| d.is_default)
                    .map(|d| d.id.as_str())
            };
            sec_combo_idx = self
                .devices
                .iter()
                .position(|d| Some(d.id.as_str()) != target_pri_id);
            if let Some(idx) = sec_combo_idx {
                self.config.secondary_device_id = Some(self.devices[idx].id.clone());
                self.config.secondary_device_name = Some(self.devices[idx].name.clone());
            }
        }

        // Rebuild combo boxes cleanly.
        self.updating_ui = true;
        unsafe {
            SendMessageW(self.controls.cmb_primary, CB_RESETCONTENT, WPARAM(0), LPARAM(0));
            let default_name = self
                .devices
                .iter()
                .find(|d| d.is_default)
                .map(|d| d.name.as_str())
                .unwrap_or("None");
            let follow_label = to_wide(&format!("Follow Windows Default ({default_name})"));
            SendMessageW(
                self.controls.cmb_primary,
                CB_ADDSTRING,
                WPARAM(0),
                LPARAM(follow_label.as_ptr() as isize),
            );
            for dev in &self.devices {
                let text = if dev.is_default {
                    format!("{} [Default]", dev.name)
                } else {
                    dev.name.clone()
                };
                let w = to_wide(&text);
                SendMessageW(
                    self.controls.cmb_primary,
                    CB_ADDSTRING,
                    WPARAM(0),
                    LPARAM(w.as_ptr() as isize),
                );
            }
            SendMessageW(
                self.controls.cmb_primary,
                CB_SETCURSEL,
                WPARAM(pri_combo_idx),
                LPARAM(0),
            );

            SendMessageW(
                self.controls.cmb_secondary,
                CB_RESETCONTENT,
                WPARAM(0),
                LPARAM(0),
            );
            for dev in &self.devices {
                let text = if dev.is_default {
                    format!("{} [Default]", dev.name)
                } else {
                    dev.name.clone()
                };
                let w = to_wide(&text);
                SendMessageW(
                    self.controls.cmb_secondary,
                    CB_ADDSTRING,
                    WPARAM(0),
                    LPARAM(w.as_ptr() as isize),
                );
            }
            if let Some(idx) = sec_combo_idx {
                SendMessageW(
                    self.controls.cmb_secondary,
                    CB_SETCURSEL,
                    WPARAM(idx),
                    LPARAM(0),
                );
            } else {
                SendMessageW(
                    self.controls.cmb_secondary,
                    CB_SETCURSEL,
                    WPARAM(usize::MAX),
                    LPARAM(0),
                );
            }
        }
        self.updating_ui = false;

        self.sync_primary_volume_from_windows();
    }

    fn effective_primary_id(&self) -> Option<String> {
        self.config.primary_device_id.clone()
    }

    fn sync_primary_volume_from_windows(&mut self) {
        if self.dragging_pri_vol {
            return;
        }
        let pri_id = self.effective_primary_id();
        if let Ok((pct, muted)) = get_endpoint_volume(pri_id.as_deref()) {
            self.pri_vol_pct = pct;
            self.pri_muted = muted;
            self.updating_ui = true;
            unsafe {
                SendMessageW(
                    self.controls.trk_pri_vol,
                    TBM_SETPOS,
                    WPARAM(1),
                    LPARAM(pct as isize),
                );
                let check = if muted { BST_CHECKED.0 } else { BST_UNCHECKED.0 };
                SendMessageW(
                    self.controls.chk_pri_mute,
                    BM_SETCHECK,
                    WPARAM(check as usize),
                    LPARAM(0),
                );
            }
            set_text(self.controls.lbl_pri_vol_val, &format!("{pct}%"));
            self.updating_ui = false;
        }
    }

    fn apply_config_to_controls(&mut self) {
        self.updating_ui = true;
        unsafe {
            SendMessageW(
                self.controls.trk_sec_vol,
                TBM_SETPOS,
                WPARAM(1),
                LPARAM(self.config.secondary_volume_pct as isize),
            );
            SendMessageW(
                self.controls.chk_sec_mute,
                BM_SETCHECK,
                WPARAM(if self.config.secondary_muted {
                    BST_CHECKED.0 as usize
                } else {
                    BST_UNCHECKED.0 as usize
                }),
                LPARAM(0),
            );
            let delay_pos = (self.config.delay_ms.min(MAX_DELAY_MS) / 5) as isize;
            SendMessageW(self.controls.trk_delay, TBM_SETPOS, WPARAM(1), LPARAM(delay_pos));
            SendMessageW(
                self.controls.chk_autostart,
                BM_SETCHECK,
                WPARAM(if self.config.auto_start_mirroring {
                    BST_CHECKED.0 as usize
                } else {
                    BST_UNCHECKED.0 as usize
                }),
                LPARAM(0),
            );
            SendMessageW(
                self.controls.chk_min_tray,
                BM_SETCHECK,
                WPARAM(if self.config.minimize_to_tray_on_close {
                    BST_CHECKED.0 as usize
                } else {
                    BST_UNCHECKED.0 as usize
                }),
                LPARAM(0),
            );
        }
        set_text(
            self.controls.lbl_sec_vol_val,
            &format!("{}%", self.config.secondary_volume_pct),
        );
        set_text(
            self.controls.lbl_delay_val,
            &format!("{} ms (+25)", self.config.delay_ms),
        );
        self.updating_ui = false;
    }

    fn push_secondary_atomics(&self) {
        self.engine
            .controls
            .secondary_volume_pct
            .store(self.config.secondary_volume_pct, std::sync::atomic::Ordering::Relaxed);
        self.engine
            .controls
            .secondary_muted
            .store(self.config.secondary_muted, std::sync::atomic::Ordering::Relaxed);
        self.engine
            .controls
            .delay_ms
            .store(self.config.delay_ms, std::sync::atomic::Ordering::Relaxed);
    }

    fn start_mirroring(&mut self) {
        if self.config.secondary_device_id.is_none() {
            set_text(
                self.controls.lbl_status,
                "Select a secondary playback device first",
            );
            return;
        }
        self.mirroring_requested = true;
        self.engine.start(
            self.config.primary_device_id.clone(),
            self.config.secondary_device_id.clone(),
        );
        set_text(self.controls.btn_toggle, "Stop Mirroring");
    }

    fn stop_mirroring(&mut self) {
        self.mirroring_requested = false;
        self.engine.stop();
        set_text(self.controls.btn_toggle, "Start Mirroring");
    }

    fn toggle_mirroring(&mut self) {
        if self.mirroring_requested {
            self.stop_mirroring();
        } else {
            self.start_mirroring();
        }
        self.update_status_and_tray();
    }

    fn swap_devices(&mut self) {
        let old_pri_id = if let Some(id) = self.config.primary_device_id.clone() {
            Some(id)
        } else {
            self.devices
                .iter()
                .find(|d| d.is_default)
                .map(|d| d.id.clone())
        };
        let old_pri_name = if let Some(name) = self.config.primary_device_name.clone() {
            Some(name)
        } else {
            self.devices
                .iter()
                .find(|d| d.is_default)
                .map(|d| d.name.clone())
        };
        let old_sec_id = self.config.secondary_device_id.clone();
        let old_sec_name = self.config.secondary_device_name.clone();

        if old_pri_id.is_none() || old_sec_id.is_none() {
            return;
        }
        if old_pri_id == old_sec_id {
            return;
        }

        self.config.primary_device_id = old_sec_id;
        self.config.primary_device_name = old_sec_name;
        self.config.secondary_device_id = old_pri_id;
        self.config.secondary_device_name = old_pri_name;
        self.save_config();
        self.refresh_devices();

        if self.mirroring_requested {
            self.engine.start(
                self.config.primary_device_id.clone(),
                self.config.secondary_device_id.clone(),
            );
        }
        self.update_status_and_tray();
    }

    fn notify_icon_data(&self, active: bool, tip: &str) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW::default();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        nid.hIcon = if active {
            self.icon_active.raw()
        } else {
            self.icon_idle.raw()
        };
        let mut encoded: Vec<u16> = tip.encode_utf16().collect();
        let max_len = nid.szTip.len() - 1;
        if encoded.len() > max_len {
            encoded.truncate(max_len);
        }
        for (i, ch) in encoded.iter().enumerate() {
            nid.szTip[i] = *ch;
        }
        nid
    }

    fn add_tray_icon(&self) {
        let tip = if self.last_tooltip.is_empty() {
            "DualAudio — Stopped"
        } else {
            &self.last_tooltip
        };
        let nid = self.notify_icon_data(self.tray_active_visual, tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }
    }

    fn remove_tray_icon(&self) {
        let mut nid = NOTIFYICONDATAW::default();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_ID;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }

    fn update_status_and_tray(&mut self) {
        let state = self.engine.controls.state();
        let (active, status, substatus, tooltip, meter_peak) = match state {
            EngineState::Stopped => (
                false,
                "Stopped".to_string(),
                "Pick Primary & Secondary devices, then click Start Mirroring.".to_string(),
                "DualAudio — Stopped".to_string(),
                self.engine.controls.capture_peak(),
            ),
            EngineState::Running {
                primary_name,
                secondary_name,
                in_rate,
                out_rate,
            } => {
                let lat = self.engine.controls.latency_ms();
                let s = format!(
                    "Mirroring Active  ·  {:.1} kHz -> {:.1} kHz  ·  ~{lat:.0} ms",
                    in_rate as f32 / 1000.0,
                    out_rate as f32 / 1000.0
                );
                let mute_tag = if self.config.secondary_muted {
                    " [Muted]"
                } else {
                    ""
                };
                let sub = format!("{primary_name}  ->  {secondary_name}{mute_tag}");
                let tip = format!("DualAudio — Active: {primary_name} -> {secondary_name}");
                (true, s, sub, tip, self.engine.controls.render_peak())
            }
            EngineState::Reconnecting { reason } => (
                false,
                "Reconnecting...".to_string(),
                reason,
                "DualAudio — Reconnecting...".to_string(),
                0.0,
            ),
            EngineState::PausedSameDevice { device_name } => (
                false,
                "Paused (Same Device Selected)".to_string(),
                format!("Primary and Secondary both point to {device_name}."),
                "DualAudio — Paused (same device)".to_string(),
                0.0,
            ),
            EngineState::Error(msg) => {
                self.mirroring_requested = false;
                set_text(self.controls.btn_toggle, "Start Mirroring");
                (
                    false,
                    "Error".to_string(),
                    msg.clone(),
                    format!("DualAudio — Error: {msg}"),
                    0.0,
                )
            }
        };

        if status != self.last_status {
            set_text(self.controls.lbl_status, &status);
            self.last_status = status;
        }
        if substatus != self.last_substatus {
            set_text(self.controls.lbl_substatus, &substatus);
            self.last_substatus = substatus;
        }

        let bar_val = (meter_peak.clamp(0.0, 1.0) * 100.0).round() as isize;
        unsafe {
            SendMessageW(
                self.controls.prog_meter,
                PBM_SETPOS,
                WPARAM(bar_val as usize),
                LPARAM(0),
            );
        }

        if active != self.tray_active_visual || tooltip != self.last_tooltip {
            self.tray_active_visual = active;
            self.last_tooltip = tooltip.clone();
            let nid = self.notify_icon_data(active, &tooltip);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
        }
    }

    fn show_tray_menu(&self) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let visible = IsWindowVisible(self.hwnd).as_bool();
            let show_label = to_wide(if visible {
                "Hide to Tray"
            } else {
                "Show DualAudio"
            });
            let _ = AppendMenuW(menu, MF_STRING, IDM_TRAY_SHOW, PCWSTR(show_label.as_ptr()));
            let _ = SetMenuDefaultItem(menu, IDM_TRAY_SHOW as u32, 0);

            let toggle_label = to_wide(if self.mirroring_requested {
                "Stop Mirroring"
            } else {
                "Start Mirroring"
            });
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                IDM_TRAY_TOGGLE,
                PCWSTR(toggle_label.as_ptr()),
            );

            let mute_label = to_wide("Mute Secondary");
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                IDM_TRAY_MUTE_SEC,
                PCWSTR(mute_label.as_ptr()),
            );
            CheckMenuItem(
                menu,
                IDM_TRAY_MUTE_SEC as u32,
                if self.config.secondary_muted {
                    MF_CHECKED.0
                } else {
                    MF_UNCHECKED.0
                },
            );

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let quit_label = to_wide("Quit");
            let _ = AppendMenuW(menu, MF_STRING, IDM_TRAY_QUIT, PCWSTR(quit_label.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = PostMessageW(self.hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
        }
    }

    fn show_and_focus(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    fn handle_command(&mut self, id: i32, notify_code: u32) {
        if self.updating_ui {
            return;
        }
        match id as usize {
            IDM_TRAY_SHOW => {
                if unsafe { IsWindowVisible(self.hwnd).as_bool() } {
                    unsafe {
                        let _ = ShowWindow(self.hwnd, SW_HIDE);
                    }
                } else {
                    self.show_and_focus();
                }
                return;
            }
            IDM_TRAY_TOGGLE => {
                self.toggle_mirroring();
                return;
            }
            IDM_TRAY_MUTE_SEC => {
                self.config.secondary_muted = !self.config.secondary_muted;
                self.push_secondary_atomics();
                self.apply_config_to_controls();
                self.save_config();
                self.update_status_and_tray();
                return;
            }
            IDM_TRAY_QUIT => {
                self.quitting = true;
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
                return;
            }
            _ => {}
        }

        match id {
            IDC_CMB_PRIMARY if notify_code == CBN_SELCHANGE => {
                let sel = unsafe {
                    SendMessageW(self.controls.cmb_primary, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0
                };
                if sel == 0 {
                    self.config.primary_device_id = None;
                    self.config.primary_device_name = None;
                } else if let Some(dev) = self.devices.get((sel - 1) as usize) {
                    self.config.primary_device_id = Some(dev.id.clone());
                    self.config.primary_device_name = Some(dev.name.clone());
                }
                self.save_config();
                self.sync_primary_volume_from_windows();
                if self.mirroring_requested {
                    self.engine.start(
                        self.config.primary_device_id.clone(),
                        self.config.secondary_device_id.clone(),
                    );
                }
            }
            IDC_CMB_SECONDARY if notify_code == CBN_SELCHANGE => {
                let sel = unsafe {
                    SendMessageW(
                        self.controls.cmb_secondary,
                        CB_GETCURSEL,
                        WPARAM(0),
                        LPARAM(0),
                    )
                    .0
                };
                if let Some(dev) = self.devices.get(sel as usize) {
                    self.config.secondary_device_id = Some(dev.id.clone());
                    self.config.secondary_device_name = Some(dev.name.clone());
                    self.save_config();
                    if self.mirroring_requested {
                        self.engine.start(
                            self.config.primary_device_id.clone(),
                            self.config.secondary_device_id.clone(),
                        );
                    }
                }
            }
            IDC_BTN_REFRESH if notify_code == BN_CLICKED => {
                self.refresh_devices();
                self.engine.notify_devices_changed();
            }
            IDC_CHK_PRI_MUTE if notify_code == BN_CLICKED => {
                let checked = unsafe {
                    SendMessageW(self.controls.chk_pri_mute, BM_GETCHECK, WPARAM(0), LPARAM(0)).0
                } as u32
                    == BST_CHECKED.0;
                self.pri_muted = checked;
                let pri_id = self.effective_primary_id();
                let _ = set_endpoint_volume(pri_id.as_deref(), self.pri_vol_pct, self.pri_muted);
            }
            IDC_CHK_SEC_MUTE if notify_code == BN_CLICKED => {
                let checked = unsafe {
                    SendMessageW(self.controls.chk_sec_mute, BM_GETCHECK, WPARAM(0), LPARAM(0)).0
                } as u32
                    == BST_CHECKED.0;
                self.config.secondary_muted = checked;
                self.push_secondary_atomics();
                self.save_config();
                self.update_status_and_tray();
            }
            IDC_BTN_RESET_DELAY if notify_code == BN_CLICKED => {
                self.config.delay_ms = 0;
                self.push_secondary_atomics();
                self.apply_config_to_controls();
                self.save_config();
            }
            IDC_CHK_AUTOSTART if notify_code == BN_CLICKED => {
                let checked = unsafe {
                    SendMessageW(
                        self.controls.chk_autostart,
                        BM_GETCHECK,
                        WPARAM(0),
                        LPARAM(0),
                    )
                    .0
                } as u32
                    == BST_CHECKED.0;
                self.config.auto_start_mirroring = checked;
                self.save_config();
            }
            IDC_CHK_MIN_TRAY if notify_code == BN_CLICKED => {
                let checked = unsafe {
                    SendMessageW(self.controls.chk_min_tray, BM_GETCHECK, WPARAM(0), LPARAM(0)).0
                } as u32
                    == BST_CHECKED.0;
                self.config.minimize_to_tray_on_close = checked;
                self.save_config();
            }
            IDC_BTN_TOGGLE if notify_code == BN_CLICKED => {
                self.toggle_mirroring();
            }
            IDC_BTN_SWAP if notify_code == BN_CLICKED => {
                self.swap_devices();
            }
            IDC_BTN_HIDE if notify_code == BN_CLICKED => unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            },
            _ => {}
        }
    }

    fn handle_hscroll(&mut self, scroll_hwnd: HWND, scroll_code: u32) {
        if self.updating_ui {
            return;
        }
        if scroll_hwnd == self.controls.trk_pri_vol {
            self.dragging_pri_vol = scroll_code == TB_THUMBTRACK;
            let pos = unsafe {
                SendMessageW(self.controls.trk_pri_vol, TBM_GETPOS, WPARAM(0), LPARAM(0)).0
            }
            .clamp(0, 100) as u32;
            self.pri_vol_pct = pos;
            set_text(self.controls.lbl_pri_vol_val, &format!("{pos}%"));
            let pri_id = self.effective_primary_id();
            let _ = set_endpoint_volume(pri_id.as_deref(), pos, self.pri_muted);
            if scroll_code == TB_ENDTRACK {
                self.dragging_pri_vol = false;
            }
        } else if scroll_hwnd == self.controls.trk_sec_vol {
            let pos = unsafe {
                SendMessageW(self.controls.trk_sec_vol, TBM_GETPOS, WPARAM(0), LPARAM(0)).0
            }
            .clamp(0, 150) as u32;
            self.config.secondary_volume_pct = pos;
            set_text(self.controls.lbl_sec_vol_val, &format!("{pos}%"));
            self.push_secondary_atomics();
            if scroll_code == TB_ENDTRACK {
                self.save_config();
            }
        } else if scroll_hwnd == self.controls.trk_delay {
            let pos = unsafe {
                SendMessageW(self.controls.trk_delay, TBM_GETPOS, WPARAM(0), LPARAM(0)).0
            }
            .clamp(0, 100) as u32;
            let delay_ms = pos * 5;
            self.config.delay_ms = delay_ms;
            set_text(self.controls.lbl_delay_val, &format!("{delay_ms} ms (+25)"));
            self.push_secondary_atomics();
            if scroll_code == TB_ENDTRACK {
                self.save_config();
            }
        }
    }

    fn handle_dpi_changed(&mut self, new_dpi: u32, suggested: *const RECT) {
        self.dpi = new_dpi;
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.font_regular.0));
            let _ = DeleteObject(HGDIOBJ(self.font_bold.0));
        }
        self.font_regular = create_ui_font(new_dpi, 9.0, false);
        self.font_bold = create_ui_font(new_dpi, 10.0, true);
        self.apply_fonts();
        if !suggested.is_null() {
            unsafe {
                let r = *suggested;
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND::default(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        self.layout_controls();
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_UI_POLL);
        }
        self.remove_tray_icon();
        self.save_config();
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.font_regular.0));
            let _ = DeleteObject(HGDIOBJ(self.font_bold.0));
        }
    }
}

unsafe fn create_ctrl(
    parent: HWND,
    class: PCWSTR,
    text: &str,
    style: u32,
    id: i32,
) -> Result<HWND, String> {
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let w = to_wide(text);
    CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        PCWSTR(w.as_ptr()),
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style),
        0,
        0,
        10,
        10,
        parent,
        HMENU(id as isize as *mut core::ffi::c_void),
        hinst,
        None,
    )
    .map_err(|e| format!("CreateWindowExW failed for control {id}: {e}"))
}

unsafe fn build_controls(hwnd: HWND) -> Result<Controls, String> {
    let static_cls = w!("STATIC");
    let button_cls = w!("BUTTON");
    let combo_cls = w!("COMBOBOX");

    let lbl_status = create_ctrl(
        hwnd,
        static_cls,
        "Stopped",
        SS_LEFT | SS_NOPREFIX | SS_ENDELLIPSIS,
        0,
    )?;
    let lbl_substatus = create_ctrl(
        hwnd,
        static_cls,
        "Select devices and click Start Mirroring.",
        SS_LEFT | SS_NOPREFIX | SS_ENDELLIPSIS,
        0,
    )?;
    let lbl_meter = create_ctrl(hwnd, static_cls, "Signal", SS_RIGHT | SS_NOPREFIX, 0)?;
    let prog_meter = create_ctrl(hwnd, PROGRESS_CLASSW, "", 0, 0)?;
    SendMessageW(
        prog_meter,
        PBM_SETRANGE32,
        WPARAM(0),
        LPARAM(100),
    );

    let grp_primary = create_ctrl(hwnd, button_cls, "Primary Audio (Source)", BS_GROUPBOX as u32, 0)?;
    let cmb_primary = create_ctrl(
        hwnd,
        combo_cls,
        "",
        CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0 | WS_TABSTOP.0,
        IDC_CMB_PRIMARY,
    )?;
    let btn_refresh = create_ctrl(
        hwnd,
        button_cls,
        "Refresh",
        BS_PUSHBUTTON as u32 | WS_TABSTOP.0,
        IDC_BTN_REFRESH,
    )?;
    let lbl_pri_vol_title = create_ctrl(hwnd, static_cls, "Volume:", SS_LEFT | SS_NOPREFIX, 0)?;
    let trk_pri_vol = create_ctrl(
        hwnd,
        TRACKBAR_CLASSW,
        "",
        TBS_AUTOTICKS | WS_TABSTOP.0,
        IDC_TRK_PRI_VOL,
    )?;
    SendMessageW(trk_pri_vol, TBM_SETRANGEMIN, WPARAM(0), LPARAM(0));
    SendMessageW(trk_pri_vol, TBM_SETRANGEMAX, WPARAM(1), LPARAM(100));
    SendMessageW(trk_pri_vol, TBM_SETTICFREQ, WPARAM(25), LPARAM(0));
    let lbl_pri_vol_val = create_ctrl(hwnd, static_cls, "100%", SS_RIGHT | SS_NOPREFIX, 0)?;
    let chk_pri_mute = create_ctrl(
        hwnd,
        button_cls,
        "Mute",
        BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0,
        IDC_CHK_PRI_MUTE,
    )?;

    let grp_secondary = create_ctrl(
        hwnd,
        button_cls,
        "Secondary Audio (Mirror To)",
        BS_GROUPBOX as u32,
        0,
    )?;
    let cmb_secondary = create_ctrl(
        hwnd,
        combo_cls,
        "",
        CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0 | WS_TABSTOP.0,
        IDC_CMB_SECONDARY,
    )?;
    let lbl_sec_vol_title = create_ctrl(hwnd, static_cls, "Volume:", SS_LEFT | SS_NOPREFIX, 0)?;
    let trk_sec_vol = create_ctrl(
        hwnd,
        TRACKBAR_CLASSW,
        "",
        TBS_AUTOTICKS | WS_TABSTOP.0,
        IDC_TRK_SEC_VOL,
    )?;
    SendMessageW(trk_sec_vol, TBM_SETRANGEMIN, WPARAM(0), LPARAM(0));
    SendMessageW(trk_sec_vol, TBM_SETRANGEMAX, WPARAM(1), LPARAM(150));
    SendMessageW(trk_sec_vol, TBM_SETTICFREQ, WPARAM(25), LPARAM(0));
    let lbl_sec_vol_val = create_ctrl(hwnd, static_cls, "100%", SS_RIGHT | SS_NOPREFIX, 0)?;
    let chk_sec_mute = create_ctrl(
        hwnd,
        button_cls,
        "Mute",
        BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0,
        IDC_CHK_SEC_MUTE,
    )?;

    let grp_sync = create_ctrl(hwnd, button_cls, "Sync & Options", BS_GROUPBOX as u32, 0)?;
    let lbl_delay_title = create_ctrl(hwnd, static_cls, "Delay Offset:", SS_LEFT | SS_NOPREFIX, 0)?;
    let trk_delay = create_ctrl(
        hwnd,
        TRACKBAR_CLASSW,
        "",
        TBS_AUTOTICKS | WS_TABSTOP.0,
        IDC_TRK_DELAY,
    )?;
    SendMessageW(trk_delay, TBM_SETRANGEMIN, WPARAM(0), LPARAM(0));
    SendMessageW(trk_delay, TBM_SETRANGEMAX, WPARAM(1), LPARAM(100));
    SendMessageW(trk_delay, TBM_SETTICFREQ, WPARAM(20), LPARAM(0));
    let lbl_delay_val = create_ctrl(hwnd, static_cls, "0 ms (+25)", SS_LEFT | SS_NOPREFIX, 0)?;
    let btn_reset_delay = create_ctrl(
        hwnd,
        button_cls,
        "Reset",
        BS_PUSHBUTTON as u32 | WS_TABSTOP.0,
        IDC_BTN_RESET_DELAY,
    )?;
    let chk_autostart = create_ctrl(
        hwnd,
        button_cls,
        "Auto-start mirroring on launch",
        BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0,
        IDC_CHK_AUTOSTART,
    )?;
    let chk_min_tray = create_ctrl(
        hwnd,
        button_cls,
        "Minimize to tray on close",
        BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0,
        IDC_CHK_MIN_TRAY,
    )?;

    let btn_toggle = create_ctrl(
        hwnd,
        button_cls,
        "Start Mirroring",
        BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0,
        IDC_BTN_TOGGLE,
    )?;
    let btn_swap = create_ctrl(
        hwnd,
        button_cls,
        "Swap Devices",
        BS_PUSHBUTTON as u32 | WS_TABSTOP.0,
        IDC_BTN_SWAP,
    )?;
    let btn_hide = create_ctrl(
        hwnd,
        button_cls,
        "Hide to Tray",
        BS_PUSHBUTTON as u32 | WS_TABSTOP.0,
        IDC_BTN_HIDE,
    )?;

    Ok(Controls {
        lbl_status,
        lbl_substatus,
        lbl_meter,
        prog_meter,
        grp_primary,
        cmb_primary,
        btn_refresh,
        lbl_pri_vol_title,
        trk_pri_vol,
        lbl_pri_vol_val,
        chk_pri_mute,
        grp_secondary,
        cmb_secondary,
        lbl_sec_vol_title,
        trk_sec_vol,
        lbl_sec_vol_val,
        chk_sec_mute,
        grp_sync,
        lbl_delay_title,
        trk_delay,
        lbl_delay_val,
        btn_reset_delay,
        chk_autostart,
        chk_min_tray,
        btn_toggle,
        btn_swap,
        btn_hide,
    })
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if !state_ptr.is_null() {
        let state = &mut *state_ptr;
        if msg == state.wm_taskbar_created && state.wm_taskbar_created != 0 {
            state.add_tray_icon();
            return LRESULT(0);
        }

        match msg {
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as i32;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                state.handle_command(id, code);
                return LRESULT(0);
            }
            WM_HSCROLL => {
                let scroll_code = (wparam.0 & 0xFFFF) as u32;
                let scroll_hwnd = HWND(lparam.0 as *mut core::ffi::c_void);
                state.handle_hscroll(scroll_hwnd, scroll_code);
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == TIMER_UI_POLL => {
                state.poll_counter = state.poll_counter.wrapping_add(1);
                if state.poll_counter % 5 == 0 {
                    state.sync_primary_volume_from_windows();
                }
                state.update_status_and_tray();
                return LRESULT(0);
            }
            WM_APP_DEVICES_CHANGED => {
                state.refresh_devices();
                state.engine.notify_devices_changed();
                state.update_status_and_tray();
                return LRESULT(0);
            }
            WM_APP_SHOW_WINDOW => {
                state.show_and_focus();
                return LRESULT(0);
            }
            WM_APP_TRAY => {
                let ev = (lparam.0 & 0xFFFF) as u32;
                match ev {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        if IsWindowVisible(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        } else {
                            state.show_and_focus();
                        }
                    }
                    WM_RBUTTONUP => {
                        state.show_tray_menu();
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let new_dpi = (wparam.0 & 0xFFFF) as u32;
                let suggested = lparam.0 as *const RECT;
                state.handle_dpi_changed(new_dpi, suggested);
                return LRESULT(0);
            }
            WM_CLOSE => {
                if state.config.minimize_to_tray_on_close && !state.quitting {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    return LRESULT(0);
                }
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            WM_DESTROY => {
                let boxed = Box::from_raw(state_ptr);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(boxed);
                PostQuitMessage(0);
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            _ => {}
        }
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn show_error_box(msg: &str) {
    let title = to_wide("DualAudio");
    let body = to_wide(msg);
    unsafe {
        let _ = MessageBoxW(HWND::default(), PCWSTR(body.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONERROR);
    }
}

pub fn run(start_minimized: bool) {
    unsafe {
        // Enforce single instance; wake existing instance if already running.
        let mutex = CreateMutexW(None, false, MUTEX_NAME);
        if let Ok(h) = mutex {
            if GetLastError() == ERROR_ALREADY_EXISTS {
                if let Ok(existing) = FindWindowW(WINDOW_CLASS, PCWSTR::null()) {
                    let _ = PostMessageW(existing, WM_APP_SHOW_WINDOW, WPARAM(0), LPARAM(0));
                }
                let _ = CloseHandle(h);
                return;
            }
        }

        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_BAR_CLASSES | ICC_PROGRESS_CLASS,
        };
        let _ = InitCommonControlsEx(&icc);

        let wm_taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let hinst = GetModuleHandleW(None).unwrap_or_default();

        let icon_idle = match OwnedIcon::from_theme(32, IconTheme::Idle) {
            Some(i) => i,
            None => {
                show_error_box("Failed to create idle icon.");
                CoUninitialize();
                return;
            }
        };
        let icon_active = match OwnedIcon::from_theme(32, IconTheme::Active) {
            Some(i) => i,
            None => {
                show_error_box("Failed to create active icon.");
                CoUninitialize();
                return;
            }
        };

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hIcon: icon_idle.raw(),
            hIconSm: icon_idle.raw(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as isize as *mut core::ffi::c_void),
            lpszClassName: WINDOW_CLASS,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            show_error_box("Failed to register main window class.");
            CoUninitialize();
            return;
        }

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let ex_style = WS_EX_CONTROLPARENT;
        let title = w!("DualAudio — Dual Headphone Mirror");
        let hwnd = match CreateWindowExW(
            ex_style,
            WINDOW_CLASS,
            title,
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CLIENT_W,
            CLIENT_H,
            HWND::default(),
            HMENU::default(),
            hinst,
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                show_error_box(&format!("Failed to create window: {e}"));
                CoUninitialize();
                return;
            }
        };

        let dpi = GetDpiForWindow(hwnd).max(96);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: scale(CLIENT_W, dpi),
            bottom: scale(CLIENT_H, dpi),
        };
        let _ = AdjustWindowRectExForDpi(&mut rect, style, false, ex_style, dpi);
        let win_w = rect.right - rect.left;
        let win_h = rect.bottom - rect.top;
        let scr_w = GetSystemMetrics(SM_CXSCREEN);
        let scr_h = GetSystemMetrics(SM_CYSCREEN);
        let pos_x = ((scr_w - win_w) / 2).max(0);
        let pos_y = ((scr_h - win_h) / 2).max(0);
        let _ = SetWindowPos(hwnd, HWND::default(), pos_x, pos_y, win_w, win_h, SWP_NOZORDER);

        let controls = match build_controls(hwnd) {
            Ok(c) => c,
            Err(e) => {
                show_error_box(&e);
                let _ = DestroyWindow(hwnd);
                CoUninitialize();
                return;
            }
        };

        let config_path = default_config_path();
        let config = AppConfig::load_from_path(&config_path);
        let engine = match EngineHandle::spawn(
            config.secondary_volume_pct,
            config.secondary_muted,
            config.delay_ms,
        ) {
            Ok(eng) => eng,
            Err(e) => {
                show_error_box(&format!("Failed to initialize audio engine: {e}"));
                let _ = DestroyWindow(hwnd);
                CoUninitialize();
                return;
            }
        };

        let send_hwnd = SendHwnd(hwnd.0 as isize);
        let notif_reg = register_device_notifications(Arc::new(move || {
            let _ = PostMessageW(send_hwnd.hwnd(), WM_APP_DEVICES_CHANGED, WPARAM(0), LPARAM(0));
        }))
        .ok();

        let font_regular = create_ui_font(dpi, 9.0, false);
        let font_bold = create_ui_font(dpi, 10.0, true);

        let mut app = Box::new(AppState {
            hwnd,
            dpi,
            font_regular,
            font_bold,
            icon_idle,
            icon_active,
            tray_active_visual: false,
            last_tooltip: "DualAudio — Stopped".to_string(),
            last_status: String::new(),
            last_substatus: String::new(),
            wm_taskbar_created,
            controls,
            config,
            config_path,
            devices: Vec::new(),
            engine,
            _notif_reg: notif_reg,
            mirroring_requested: false,
            quitting: false,
            updating_ui: false,
            dragging_pri_vol: false,
            poll_counter: 0,
            pri_vol_pct: 100,
            pri_muted: false,
        });

        app.apply_fonts();
        app.layout_controls();
        app.apply_config_to_controls();
        app.refresh_devices();
        app.add_tray_icon();

        if app.config.auto_start_mirroring && app.config.secondary_device_id.is_some() {
            app.start_mirroring();
        }
        app.update_status_and_tray();

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(app) as isize);
        let _ = SetTimer(hwnd, TIMER_UI_POLL, 100, None);

        if !start_minimized {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        CoUninitialize();
    }
}
