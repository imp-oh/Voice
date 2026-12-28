//! Own code: Windows native integration for the floating pill bar and voice dictation.
//!
//! * `make_no_activate` — add `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW` so clicking the bar
//!   never steals focus from the text field the user is dictating into, and the bar stays
//!   out of Alt+Tab / the taskbar.
//! * `inject_text` — type the finalized transcript into the focused control of the current
//!   foreground window with `SendInput(KEYEVENTF_UNICODE)`.
//! * `spawn_hotkey_controller` — own the global hotkey on a dedicated message thread,
//!   re-register live when the settings panel changes it, and forward `WM_HOTKEY` to the UI.
//! * `cursor_pos` / `window_pos` / `move_window` — manual title-bar-less dragging.
//!
//! On non-Windows targets these become safe no-ops with an explanatory status string.

use std::sync::mpsc::Sender;

use crate::bus::{HotkeyKind, UiEvent};

pub const WINDOW_TITLE: &str = "Voice";

// Virtual-key / modifier values (kept platform-independent so they are usable in const tables).
pub const MOD_ALT_VAL: u32 = 0x0001;
pub const MOD_CONTROL_VAL: u32 = 0x0002;
pub const MOD_SHIFT_VAL: u32 = 0x0004;
pub const MOD_NOREPEAT_VAL: u32 = 0x4000;
pub const VK_SPACE_VAL: u32 = 0x20;
pub const VK_RETURN_VAL: u32 = 0x0D;

/// Startup defaults; if one is already taken by another program the app falls back along its
/// list until the user records their own combination in the settings panel.
pub const DEFAULT_TOGGLE: &[(&str, u32, u32)] = &[
    ("Ctrl+Alt+Space", MOD_CONTROL_VAL | MOD_ALT_VAL, VK_SPACE_VAL),
    ("Ctrl+Shift+Space", MOD_CONTROL_VAL | MOD_SHIFT_VAL, VK_SPACE_VAL),
    ("Alt+Shift+Space", MOD_ALT_VAL | MOD_SHIFT_VAL, VK_SPACE_VAL),
    ("Ctrl+Alt+Shift+Space", MOD_CONTROL_VAL | MOD_ALT_VAL | MOD_SHIFT_VAL, VK_SPACE_VAL),
];
pub const DEFAULT_COMMIT: &[(&str, u32, u32)] = &[
    ("Ctrl+Alt+Enter", MOD_CONTROL_VAL | MOD_ALT_VAL, VK_RETURN_VAL),
    ("Ctrl+Shift+Enter", MOD_CONTROL_VAL | MOD_SHIFT_VAL, VK_RETURN_VAL),
    ("Alt+Shift+Enter", MOD_ALT_VAL | MOD_SHIFT_VAL, VK_RETURN_VAL),
    ("Ctrl+Alt+Shift+Enter", MOD_CONTROL_VAL | MOD_ALT_VAL | MOD_SHIFT_VAL, VK_RETURN_VAL),
];
pub const DEFAULT_SPEAK: &[(&str, u32, u32)] = &[
    ("Ctrl+Alt+R", MOD_CONTROL_VAL | MOD_ALT_VAL, 0x52),
    ("Ctrl+Shift+R", MOD_CONTROL_VAL | MOD_SHIFT_VAL, 0x52),
    ("Alt+Shift+R", MOD_ALT_VAL | MOD_SHIFT_VAL, 0x52),
    ("Ctrl+Alt+Shift+R", MOD_CONTROL_VAL | MOD_ALT_VAL | MOD_SHIFT_VAL, 0x52),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyBinding {
    pub enabled: bool,
    pub label: String,
    pub mods: u32,
    pub vk: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyConfig {
    pub toggle: HotkeyBinding,
    pub commit: HotkeyBinding,
    pub speak: HotkeyBinding,
}

pub fn initial_hotkey_config() -> HotkeyConfig {
    let (tl, tm, tv) = DEFAULT_TOGGLE[0];
    let (cl, cm, cv) = DEFAULT_COMMIT[0];
    let (sl, sm, sv) = DEFAULT_SPEAK[0];
    HotkeyConfig {
        toggle: HotkeyBinding { enabled: true, label: tl.to_string(), mods: tm, vk: tv },
        commit: HotkeyBinding { enabled: true, label: cl.to_string(), mods: cm, vk: cv },
        speak: HotkeyBinding { enabled: true, label: sl.to_string(), mods: sm, vk: sv },
    }
}

fn hotkey_binding_to_json(b: &HotkeyBinding) -> serde_json::Value {
    serde_json::json!({
        "enabled": b.enabled,
        "label": b.label,
        "mods": b.mods,
        "vk": b.vk,
    })
}

pub fn hotkey_config_to_json(cfg: &HotkeyConfig) -> serde_json::Value {
    serde_json::json!({
        "toggle": hotkey_binding_to_json(&cfg.toggle),
        "commit": hotkey_binding_to_json(&cfg.commit),
        "speak": hotkey_binding_to_json(&cfg.speak),
    })
}

fn hotkey_binding_from_json(v: Option<&serde_json::Value>, default: &HotkeyBinding) -> HotkeyBinding {
    let Some(obj) = v.and_then(|v| v.as_object()) else { return default.clone() };
    let vk = obj
        .get("vk")
        .and_then(|v| v.as_u64())
        .filter(|v| (1..=0xFF).contains(v))
        .map(|v| v as u32);
    let mods = obj.get("mods").and_then(|v| v.as_u64()).filter(|v| *v <= 0xF).map(|v| v as u32);
    let (Some(mods), Some(vk)) = (mods, vk) else { return default.clone() };
    let enabled = obj.get("enabled").and_then(|v| v.as_bool()).unwrap_or(default.enabled);
    let label = obj
        .get("label")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| default.label.clone());
    HotkeyBinding { enabled, label, mods, vk }
}

/// Parses the saved `"hotkeys"` object from `.voice-studio.json`; missing or malformed
/// bindings fall back to the built-in defaults individually, so one bad entry cannot
/// wipe the other saved shortcuts.
pub fn hotkey_config_from_json(v: Option<&serde_json::Value>) -> HotkeyConfig {
    let defaults = initial_hotkey_config();
    let Some(obj) = v.and_then(|v| v.as_object()) else { return defaults };
    HotkeyConfig {
        toggle: hotkey_binding_from_json(obj.get("toggle"), &defaults.toggle),
        commit: hotkey_binding_from_json(obj.get("commit"), &defaults.commit),
        speak: hotkey_binding_from_json(obj.get("speak"), &defaults.speak),
    }
}

/// Maps a pressed non-modifier key to its display name and Windows virtual-key code.
pub fn key_name_vk(key: egui::Key) -> Option<(&'static str, u32)> {
    use egui::Key::*;
    Some(match key {
        A => ("A", 0x41), B => ("B", 0x42), C => ("C", 0x43), D => ("D", 0x44), E => ("E", 0x45),
        F => ("F", 0x46), G => ("G", 0x47), H => ("H", 0x48), I => ("I", 0x49), J => ("J", 0x4A),
        K => ("K", 0x4B), L => ("L", 0x4C), M => ("M", 0x4D), N => ("N", 0x4E), O => ("O", 0x4F),
        P => ("P", 0x50), Q => ("Q", 0x51), R => ("R", 0x52), S => ("S", 0x53), T => ("T", 0x54),
        U => ("U", 0x55), V => ("V", 0x56), W => ("W", 0x57), X => ("X", 0x58), Y => ("Y", 0x59),
        Z => ("Z", 0x5A),
        Num0 => ("0", 0x30), Num1 => ("1", 0x31), Num2 => ("2", 0x32), Num3 => ("3", 0x33), Num4 => ("4", 0x34),
        Num5 => ("5", 0x35), Num6 => ("6", 0x36), Num7 => ("7", 0x37), Num8 => ("8", 0x38), Num9 => ("9", 0x39),
        F1 => ("F1", 0x70), F2 => ("F2", 0x71), F3 => ("F3", 0x72), F4 => ("F4", 0x73), F5 => ("F5", 0x74), F6 => ("F6", 0x75),
        F7 => ("F7", 0x76), F8 => ("F8", 0x77), F9 => ("F9", 0x78), F10 => ("F10", 0x79), F11 => ("F11", 0x7A), F12 => ("F12", 0x7B),
        Space => ("Space", VK_SPACE_VAL), Enter => ("Enter", VK_RETURN_VAL), Tab => ("Tab", 0x09),
        Backspace => ("Backspace", 0x08), Insert => ("Insert", 0x2D), Delete => ("Delete", 0x2E),
        Home => ("Home", 0x24), End => ("End", 0x23), PageUp => ("PageUp", 0x21), PageDown => ("PageDown", 0x22),
        ArrowLeft => ("Left", 0x25), ArrowUp => ("Up", 0x26), ArrowRight => ("Right", 0x27), ArrowDown => ("Down", 0x28),
        Minus => ("-", 0xBD), Equals => ("=", 0xBB), Comma => (",", 0xBC), Period => (".", 0xBE), Slash => ("/", 0xBF),
        Semicolon => (";", 0xBA), Quote => ("'", 0xDE), OpenBracket => ("[", 0xDB), CloseBracket => ("]", 0xDD),
        Backslash => ("\\", 0xDC), Backtick => ("`", 0xC0),
        _ => return None,
    })
}

/// Composes the modifier bitmask and label ("Ctrl+Alt+K") for a captured combo.
pub fn compose_hotkey(ctrl: bool, alt: bool, shift: bool, key_name: &str) -> (String, u32) {
    let mut mods = 0u32;
    let mut parts: Vec<&str> = Vec::new();
    if ctrl { mods |= MOD_CONTROL_VAL; parts.push("Ctrl"); }
    if alt { mods |= MOD_ALT_VAL; parts.push("Alt"); }
    if shift { mods |= MOD_SHIFT_VAL; parts.push("Shift"); }
    parts.push(key_name);
    (parts.join("+"), mods)
}

/// Handle the UI thread uses to (re)configure the global hotkey at runtime.
pub struct HotkeyController {
    #[cfg(windows)]
    wake: isize,
    #[cfg(windows)]
    pending: std::sync::Arc<std::sync::Mutex<Option<HotkeyConfig>>>,
}

impl HotkeyController {
    pub fn update(&self, cfg: HotkeyConfig) {
        #[cfg(windows)]
        unsafe {
            if let Ok(mut p) = self.pending.lock() {
                *p = Some(cfg);
            }
            windows_sys::Win32::System::Threading::SetEvent(self.wake as windows_sys::Win32::Foundation::HANDLE);
        }
        #[cfg(not(windows))]
        {
            let _ = cfg;
        }
    }
}

/// Win32 `KEYEVENTF_*` flags (kept platform-independent so the text expansion is unit-testable).
pub const KEYEVENTF_UNICODE: u32 = 0x0004;
pub const KEYEVENTF_KEYUP: u32 = 0x0002;

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // `Disabled` is only produced on non-Windows targets
pub enum InjectOutcome {
    Injected { chars: usize, target: String },
    OwnWindow,
    NoFocusWindow,
    Disabled,
    Failed(String),
}

/// Compose the text actually typed: optional trailing space for sentence separation.
pub fn compose_inject_text(text: &str, append_space: bool) -> String {
    let t = text.trim();
    if t.is_empty() {
        return String::new();
    }
    if append_space {
        format!("{t} ")
    } else {
        t.to_string()
    }
}

/// Expand text into SendInput scan events `(wScan, dwFlags)`: one key-down + key-up per
/// UTF-16 code unit, flagged `KEYEVENTF_UNICODE` so the text bypasses the IME.
pub fn text_to_scan_events(text: &str) -> Vec<(u16, u32)> {
    let mut events = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        events.push((unit, KEYEVENTF_UNICODE));
        events.push((unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
    }
    events
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        CombineRgn, CreateEllipticRgn, CreateRectRgn, DeleteObject, SetWindowRgn, RGN_AND, RGN_OR,
    };
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
        SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    const CF_UNICODETEXT: u32 = 13;
    use windows_sys::Win32::System::Threading::{
        AttachThreadInput, CreateEventW, GetCurrentProcessId, GetCurrentThreadId, ResetEvent, INFINITE,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, keybd_event, MapVirtualKeyW, RegisterHotKey, SendInput, SetFocus, UnregisterHotKey, INPUT,
        INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, VK_RETURN,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, FindWindowW, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow,
        GetWindowLongPtrW, GetWindowRect, SetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, MsgWaitForMultipleObjects, PeekMessageW, SetWindowLongPtrW,
        SetWindowPos, WindowFromPoint, GA_ROOT, GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST, MSG,
        PM_REMOVE, QS_ALLINPUT, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, WM_HOTKEY, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn window_title(hwnd: HWND) -> String {
        let mut buf = vec![0u16; 256];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    unsafe fn window_class(hwnd: HWND) -> String {
        let mut buf = vec![0u16; 128];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    unsafe fn find_own_window(title: &str) -> Option<HWND> {
        let t = wide(title);
        let hwnd = FindWindowW(std::ptr::null(), t.as_ptr());
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == GetCurrentProcessId() {
            Some(hwnd)
        } else {
            None
        }
    }

    /// Add `WS_EX_NOACTIVATE` and keep the capsule out of the taskbar (`WS_EX_TOOLWINDOW`)
    /// while it is pinned on top; when the user turns off "always on top", expose it in the
    /// taskbar/Alt+Tab (`WS_EX_APPWINDOW`) so it can still be recovered if covered.
    /// winit re-applies its own cached ex-style in some situations, so the app calls this
    /// periodically; returns `true` when bits had to be (re)written.
    pub fn ensure_no_activate(hwnd: isize, keep_on_top: bool) -> bool {
        unsafe {
            let h = hwnd as HWND;
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            let base = ex | (WS_EX_NOACTIVATE as isize);
            let want = if keep_on_top {
                (base | (WS_EX_TOOLWINDOW as isize)) & !(WS_EX_APPWINDOW as isize)
            } else {
                (base & !(WS_EX_TOOLWINDOW as isize)) | (WS_EX_APPWINDOW as isize)
            };
            if want == ex {
                return false;
            }
            SetWindowLongPtrW(h, GWL_EXSTYLE, want);
            SetWindowPos(
                h,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            true
        }
    }

    /// Bring a non-topmost floating window to the front of the normal z-order when the user
    /// clicks it, without activating it or stealing keyboard focus from the foreground app.
    /// A single HWND_TOP is ignored while another app is foreground; the classic
    /// TOPMOST → NOTOPMOST hop reliably lifts it above normal windows and leaves it unpinned.
    pub fn raise_without_focus(hwnd: isize) -> bool {
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let h = hwnd as HWND;
            let top = SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, flags);
            let normal = SetWindowPos(h, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
            top != 0 && normal != 0
        }
    }

    /// True while any mouse button is held down anywhere on the desktop (not only over us).
    pub fn pointer_button_down() -> bool {
        unsafe {
            let left = GetAsyncKeyState(0x01) as u16 & 0x8000 != 0; // VK_LBUTTON
            let right = GetAsyncKeyState(0x02) as u16 & 0x8000 != 0; // VK_RBUTTON
            let middle = GetAsyncKeyState(0x04) as u16 & 0x8000 != 0; // VK_MBUTTON
            left || right || middle
        }
    }

    /// Whether the cursor currently hits our window (so the click is ours, not another app's).
    pub fn cursor_over_window(hwnd: isize) -> bool {
        unsafe {
            let mut pt = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut pt) == 0 {
                return false;
            }
            let hit = WindowFromPoint(pt);
            if hit.is_null() {
                return false;
            }
            GetAncestor(hit, GA_ROOT) == hwnd as HWND
        }
    }

    /// After a non-topmost capsule was raised above the current foreground app, put it back just
    /// behind that app when the user clicks the other app again (it may already be foreground,
    /// so Windows would not otherwise reorder it). Desktop/taskbar/topmost windows are left alone.
    pub fn lower_below_foreground(hwnd: isize) -> bool {
        unsafe {
            let h = hwnd as HWND;
            let fg = GetForegroundWindow();
            if fg.is_null() || fg == h {
                return false;
            }
            let fg_ex = GetWindowLongPtrW(fg, GWL_EXSTYLE);
            if fg_ex & WS_EX_TOPMOST as isize != 0 {
                return false;
            }
            let cls = window_class(fg);
            if matches!(cls.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
                return false;
            }
            SetWindowPos(h, fg, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) != 0
        }
    }

    /// Clip the window to one rounded card (the pill, or pill + expanded body) using a Win32
    /// window region, so Windows itself shows nothing outside the shape — no rectangular
    /// backdrop, and clicks outside the shape pass through to windows underneath.
    /// Clip the window to its card shape: rounded corners with a distinct top radius (42) and
    /// bottom radius (34 when a panel is open), so the window region matches the painted card
    /// exactly and no transparent crescent shows the desktop behind bright windows.
    ///
    /// `w`, `h` and radii are in physical pixels (scale-aware). `top_inset` clips away the
    /// topmost physical pixel row because Windows 11 DWM paints a 1px border there on
    /// borderless windows, which otherwise appears as a white line above the dark card.
    pub fn set_pill_region(
        hwnd: isize,
        w: i32,
        h: i32,
        r_top: i32,
        r_bottom: i32,
        top_inset: i32,
    ) {
        unsafe {
            let rt = r_top.clamp(0, (w / 2).min(h / 2));
            let rb = r_bottom.clamp(0, (w / 2).min(h / 2));
            let acc = CreateRectRgn(0, 0, 0, 0);
            if acc.is_null() {
                return;
            }
            let add = |part: *mut std::ffi::c_void| {
                if !part.is_null() {
                    let _ = CombineRgn(acc, acc, part, RGN_OR);
                    let _ = DeleteObject(part);
                }
            };
            // horizontal band between the top and bottom arcs
            add(CreateRectRgn(0, rt, w, h - rb));
            // vertical strips for the top and bottom straight edges
            add(CreateRectRgn(rt, 0, w - rt, rt));
            add(CreateRectRgn(rb, h - rb, w - rb, h));
            // corner discs
            add(CreateEllipticRgn(0, 0, rt * 2, rt * 2));
            add(CreateEllipticRgn(w - rt * 2, 0, w, rt * 2));
            add(CreateEllipticRgn(0, h - rb * 2, rb * 2, h));
            add(CreateEllipticRgn(w - rb * 2, h - rb * 2, w, h));
            if top_inset > 0 {
                let clip = CreateRectRgn(0, top_inset.min(h), w, h);
                if !clip.is_null() {
                    let _ = CombineRgn(acc, acc, clip, RGN_AND);
                    let _ = DeleteObject(clip);
                }
            }
            // On success the system owns the region; on failure we free it ourselves.
            if SetWindowRgn(hwnd as HWND, acc, 1) == 0 {
                let _ = DeleteObject(acc);
            }
        }
    }

    pub fn make_no_activate(title: &str, keep_on_top: bool) -> Result<isize, String> {
        unsafe {
            let hwnd = find_own_window(title).ok_or_else(|| format!("未找到标题为「{title}」的窗口"))?;
            ensure_no_activate(hwnd as isize, keep_on_top);
            Ok(hwnd as isize)
        }
    }

    fn build_input(w_scan: u16, flags: u32) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: w_scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn send_all(inputs: &[INPUT]) -> Result<(), String> {
        if inputs.is_empty() {
            return Ok(());
        }
        let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
        if sent as usize != inputs.len() {
            return Err(format!("SendInput 仅发送 {sent}/{} 个事件（可能被权限/UIPI 拦截）", inputs.len()));
        }
        Ok(())
    }

    fn send_enter() -> Result<(), String> {
        let vk = VK_RETURN as u16;
        let down = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: 0, time: 0, dwExtraInfo: 0 } },
        };
        let up = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: KEYEVENTF_KEYUP, time: 0, dwExtraInfo: 0 },
            },
        };
        send_all(&[down, up])
    }

    /// Type `text` into the focused control of the foreground window (when it is not ours).
    pub fn inject_text(text: &str, append_space: bool, press_enter: bool) -> InjectOutcome {
        let composed = compose_inject_text(text, append_space);
        if composed.is_empty() {
            return InjectOutcome::NoFocusWindow;
        }
        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null() {
                return InjectOutcome::NoFocusWindow;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(fg, &mut pid);
            if pid == GetCurrentProcessId() {
                return InjectOutcome::OwnWindow;
            }
            let target = format!("{} [{}]", window_title(fg), window_class(fg));
            let events = text_to_scan_events(&composed);
            for chunk in events.chunks(64) {
                let inputs: Vec<INPUT> = chunk.iter().map(|&(scan, flags)| build_input(scan, flags)).collect();
                if let Err(e) = send_all(&inputs) {
                    return InjectOutcome::Failed(e);
                }
            }
            if press_enter {
                if let Err(e) = send_enter() {
                    return InjectOutcome::Failed(e);
                }
            }
            InjectOutcome::Injected { chars: composed.chars().count(), target }
        }
    }

    /// Runs a dedicated message thread that owns both global hotkeys (start/stop + commit):
    /// it registers the recorded combos, re-registers live when the settings panel changes them,
    /// and forwards WM_HOTKEY as HotkeyToggle / HotkeyCommit.
    pub fn spawn_hotkey_controller(ui_tx: Sender<UiEvent>, initial: HotkeyConfig) -> HotkeyController {
        use std::sync::{Arc, Mutex};
        const HOTKEY_TOGGLE_ID: i32 = 0xB001;
        const HOTKEY_COMMIT_ID: i32 = 0xB002;
        const HOTKEY_SPEAK_ID: i32 = 0xB003;

        let pending = Arc::new(Mutex::new(Some(initial)));
        let wake = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        let wake_addr = wake as isize;
        let pending_thread = pending.clone();
        let _ = std::thread::Builder::new().name("global-hotkey".into()).spawn(move || unsafe {
            let wake_handle = wake_addr as HANDLE;
            let mut reg = [false; 3];
            loop {
                let cfg = pending_thread.lock().ok().and_then(|mut g| g.take());
                if let Some(cfg) = cfg {
                    ResetEvent(wake_handle);
                    let specs = [
                        (HotkeyKind::Toggle, HOTKEY_TOGGLE_ID, 0usize, &cfg.toggle),
                        (HotkeyKind::Commit, HOTKEY_COMMIT_ID, 1usize, &cfg.commit),
                        (HotkeyKind::Speak, HOTKEY_SPEAK_ID, 2usize, &cfg.speak),
                    ];
                    for (kind, id, slot, b) in specs {
                        if reg[slot] {
                            UnregisterHotKey(std::ptr::null_mut(), id);
                            reg[slot] = false;
                        }
                        if !b.enabled || b.vk == 0 {
                            let _ = ui_tx.send(UiEvent::HotkeyStatus {
                                kind,
                                ok: false,
                                label: b.label.clone(),
                                detail: "已关闭".into(),
                            });
                            continue;
                        }
                        if RegisterHotKey(std::ptr::null_mut(), id, b.mods | MOD_NOREPEAT_VAL, b.vk) != 0 {
                            reg[slot] = true;
                            let _ = ui_tx.send(UiEvent::HotkeyStatus {
                                kind,
                                ok: true,
                                label: b.label.clone(),
                                detail: format!("{} 已注册", b.label),
                            });
                        } else {
                            let err = std::io::Error::last_os_error();
                            let _ = ui_tx.send(UiEvent::HotkeyStatus {
                                kind,
                                ok: false,
                                label: b.label.clone(),
                                detail: format!("{} 注册失败：{err}（可能被其他程序占用）", b.label),
                            });
                        }
                    }
                }
                // wait until a config change is signaled or a thread message (WM_HOTKEY) arrives
                let handles: [HANDLE; 1] = [wake_handle];
                MsgWaitForMultipleObjects(1, handles.as_ptr(), 0, INFINITE, QS_ALLINPUT);
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if msg.message == WM_HOTKEY {
                        if msg.wParam == HOTKEY_TOGGLE_ID as usize {
                            let _ = ui_tx.send(UiEvent::HotkeyToggle);
                        } else if msg.wParam == HOTKEY_COMMIT_ID as usize {
                            let _ = ui_tx.send(UiEvent::HotkeyCommit);
                        } else if msg.wParam == HOTKEY_SPEAK_ID as usize {
                            let _ = ui_tx.send(UiEvent::HotkeySpeak);
                        }
                    }
                }
            }
        });
        HotkeyController { wake: wake_addr, pending }
    }

    /// Clipboard sequence number: changes whenever any application writes the clipboard.
    pub fn clipboard_seq() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    /// Read the clipboard as plain Unicode text.
    pub fn get_clipboard_text() -> Option<String> {
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let mut out = None;
            let h = GetClipboardData(CF_UNICODETEXT as u32);
            if !h.is_null() {
                let ptr = GlobalLock(h) as *const u16;
                if !ptr.is_null() {
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 && len < 4_000_000 {
                        len += 1;
                    }
                    out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len)));
                    let _ = GlobalUnlock(h);
                }
            }
            let _ = CloseClipboard();
            out
        }
    }

    /// Replace the clipboard with plain Unicode text.
    pub fn set_clipboard_text(text: &str) -> bool {
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return false;
            }
            let _ = EmptyClipboard();
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let h = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
            let mut ok = false;
            if !h.is_null() {
                let ptr = GlobalLock(h) as *mut u16;
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                    let _ = GlobalUnlock(h);
                    ok = !SetClipboardData(CF_UNICODETEXT as u32, h).is_null();
                }
                if !ok {
                    let _ = GlobalFree(h);
                }
            }
            let _ = CloseClipboard();
            ok
        }
    }

    /// Send Ctrl+C to the foreground window using scan-code input (so the selected text lands
    /// in the clipboard for capture).
    pub fn send_copy_shortcut() {
        unsafe {
            // paced legacy keybd_event chord (proven to reach rich edit / text controls)
            for (vk, up) in [(0x11u8, false), (0x43, false), (0x43, true), (0x11, true)] {
                let scan = MapVirtualKeyW(vk as u32, 0) as u8;
                keybd_event(vk, scan, if up { 2 } else { 0 }, 0);
                std::thread::sleep(std::time::Duration::from_millis(28));
            }
        }
    }

    /// Wait until the user has released the speak-hotkey modifiers (Ctrl/Alt/Shift/R), so our
    /// synthetic Ctrl+C is not clobbered by the tail of the hotkey chord still being held down.
    pub fn wait_hotkey_released() {
        unsafe {
            let down = |vk: i32| (GetAsyncKeyState(vk) as u16 & 0x8000) != 0;
            for _ in 0..30 {
                if !down(0x11) && !down(0x12) && !down(0x10) && !down(0x52) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }

    /// Foreground window handle (saved while recording a new hotkey).
    pub fn foreground_window() -> isize {
        unsafe { GetForegroundWindow() as isize }
    }

    /// Briefly bring the pill window to the foreground so winit receives key presses
    /// (the window is WS_EX_NOACTIVATE, so a plain click never activates it).
    pub fn focus_window(hwnd: isize) -> bool {
        unsafe {
            let h = hwnd as HWND;
            let cur = GetForegroundWindow();
            if cur == h {
                return true;
            }
            // lift WS_EX_NOACTIVATE for the recording session so the OS lets us take focus
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            let noact = WS_EX_NOACTIVATE as isize;
            if ex & noact != 0 {
                SetWindowLongPtrW(h, GWL_EXSTYLE, ex & !noact);
            }
            let fg_tid = GetWindowThreadProcessId(cur, std::ptr::null_mut());
            let me = GetCurrentThreadId();
            if fg_tid != 0 && fg_tid != me {
                AttachThreadInput(me, fg_tid, 1);
            }
            BringWindowToTop(h);
            SetForegroundWindow(h);
            SetFocus(h);
            if fg_tid != 0 && fg_tid != me {
                AttachThreadInput(me, fg_tid, 0);
            }
            GetForegroundWindow() == h
        }
    }

    pub fn restore_foreground(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            let h = hwnd as HWND;
            if GetForegroundWindow() != h {
                BringWindowToTop(h);
                SetForegroundWindow(h);
            }
        }
    }

    pub fn cursor_pos() -> Option<(i32, i32)> {
        let mut pt = POINT { x: 0, y: 0 };
        let ok = unsafe { GetCursorPos(&mut pt) };
        if ok != 0 {
            Some((pt.x, pt.y))
        } else {
            None
        }
    }

    pub fn window_pos(hwnd: isize) -> Option<(i32, i32)> {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let ok = unsafe { GetWindowRect(hwnd as HWND, &mut r) };
        if ok != 0 {
            Some((r.left, r.top))
        } else {
            None
        }
    }

    pub fn move_window(hwnd: isize, x: i32, y: i32) {
        unsafe {
            SetWindowPos(hwnd as HWND, std::ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    #[allow(dead_code)]
    unsafe fn _keep_imports(_: fn(HWND) -> i32) {
        let _ = GetWindowTextLengthW;
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn ensure_no_activate(_hwnd: isize, _keep_on_top: bool) -> bool {
        false
    }

    pub fn set_pill_region(
        _hwnd: isize,
        _w: i32,
        _h: i32,
        _r_top: i32,
        _r_bottom: i32,
        _top_inset: i32,
    ) {
    }

    pub fn pointer_button_down() -> bool {
        false
    }

    pub fn cursor_over_window(_hwnd: isize) -> bool {
        false
    }

    pub fn lower_below_foreground(_hwnd: isize) -> bool {
        false
    }

    pub fn raise_without_focus(_hwnd: isize) -> bool {
        false
    }

    pub fn make_no_activate(_title: &str, _keep_on_top: bool) -> Result<isize, String> {
        Err("仅 Windows 支持无焦点置顶胶囊条样式".into())
    }

    pub fn inject_text(_text: &str, _append_space: bool, _press_enter: bool) -> InjectOutcome {
        InjectOutcome::Disabled
    }

    pub fn spawn_hotkey_controller(ui_tx: Sender<UiEvent>, initial: HotkeyConfig) -> HotkeyController {
        for (kind, b) in [
            (HotkeyKind::Toggle, &initial.toggle),
            (HotkeyKind::Commit, &initial.commit),
            (HotkeyKind::Speak, &initial.speak),
        ] {
            let _ = ui_tx.send(UiEvent::HotkeyStatus {
                kind,
                ok: false,
                label: b.label.clone(),
                detail: "仅 Windows 支持全局热键".into(),
            });
        }
        HotkeyController {}
    }

    pub fn wait_hotkey_released() {}

    pub fn clipboard_seq() -> u32 {
        0
    }

    pub fn get_clipboard_text() -> Option<String> {
        None
    }

    pub fn set_clipboard_text(_text: &str) -> bool {
        false
    }

    pub fn send_copy_shortcut() {}

    pub fn foreground_window() -> isize {
        0
    }

    pub fn focus_window(_hwnd: isize) -> bool {
        false
    }

    pub fn restore_foreground(_hwnd: isize) {}

    pub fn cursor_pos() -> Option<(i32, i32)> {
        None
    }

    pub fn window_pos(_hwnd: isize) -> Option<(i32, i32)> {
        None
    }

    pub fn move_window(_hwnd: isize, _x: i32, _y: i32) {}
}

pub use imp::{
    clipboard_seq, cursor_over_window, cursor_pos, ensure_no_activate, focus_window,
    foreground_window, get_clipboard_text, inject_text, lower_below_foreground, make_no_activate,
    move_window, pointer_button_down, raise_without_focus, restore_foreground, send_copy_shortcut,
    set_clipboard_text, set_pill_region, spawn_hotkey_controller, wait_hotkey_released, window_pos,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_text_expands_to_down_up_pairs() {
        let ev = text_to_scan_events("你好");
        assert_eq!(ev.len(), 4);
        assert_eq!(ev[0], (0x4F60, KEYEVENTF_UNICODE));
        assert_eq!(ev[1], (0x4F60, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
        assert_eq!(ev[2], (0x597D, KEYEVENTF_UNICODE));
        assert_eq!(ev[3], (0x597D, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
    }

    #[test]
    fn emoji_uses_utf16_surrogate_pairs() {
        let ev = text_to_scan_events("😀");
        assert_eq!(ev.len(), 4);
        assert_eq!(ev[0].0, 0xD83D);
        assert_eq!(ev[2].0, 0xDE00);
    }

    #[test]
    fn compose_appends_space_only_when_enabled() {
        assert_eq!(compose_inject_text(" 你好，世界。 ", false), "你好，世界。");
        assert_eq!(compose_inject_text("你好，世界。", true), "你好，世界。 ");
        assert_eq!(compose_inject_text("   ", true), "");
    }

    #[test]
    fn hotkey_config_roundtrip_preserves_custom_bindings() {
        let mut cfg = initial_hotkey_config();
        cfg.toggle = HotkeyBinding { enabled: false, label: "Ctrl+2".into(), mods: MOD_CONTROL_VAL, vk: 0x32 };
        cfg.commit = HotkeyBinding { enabled: true, label: "Ctrl+Shift+K".into(), mods: MOD_CONTROL_VAL | MOD_SHIFT_VAL, vk: 0x4B };
        cfg.speak = HotkeyBinding { enabled: true, label: "Ctrl+Alt+R".into(), mods: MOD_CONTROL_VAL | MOD_ALT_VAL, vk: 0x52 };
        let saved = hotkey_config_to_json(&cfg);
        let loaded = hotkey_config_from_json(Some(&saved));
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn hotkey_config_keeps_valid_entries_when_one_is_invalid() {
        let saved = serde_json::json!({
            "toggle": { "enabled": false, "label": "Ctrl+2", "mods": 2, "vk": 0x32 },
            "commit": { "enabled": true, "label": "bad", "mods": 2, "vk": 0 },
            "speak": { "enabled": true, "label": "Ctrl+Alt+R", "mods": 3, "vk": 0x52 }
        });
        let loaded = hotkey_config_from_json(Some(&saved));
        let defaults = initial_hotkey_config();
        assert_eq!(loaded.toggle.enabled, false);
        assert_eq!(loaded.toggle.label, "Ctrl+2");
        assert_eq!(loaded.toggle.vk, 0x32);
        assert_eq!(loaded.commit, defaults.commit);
        assert_eq!(loaded.speak, defaults.speak);
        assert_eq!(hotkey_config_from_json(None), defaults);
    }
}
