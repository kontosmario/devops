//! Caps Lock disable via low-level keyboard hook (`WH_KEYBOARD_LL`).
//!
//! When stealth mode is on, we install a global low-level keyboard hook that
//! swallows VK_CAPITAL key-down events before they reach any window —
//! including the system itself, so the LED doesn't toggle and no app sees
//! the keystroke. The hook is removed when stealth mode is turned off.
//!
//! IMPORTANT: `SetWindowsHookExW(WH_KEYBOARD_LL, ...)` requires the calling
//! thread to have a message pump (the OS dispatches the hook callback via
//! a window-message under the hood). Tauri's main thread runs a Win32
//! message loop, and `set_disabled(true)` is always invoked from a tauri
//! event/shortcut handler running on that thread, so this requirement is
//! satisfied.
//!
//! The hook handle and the "is disabled" flag are kept in process-static
//! state because the callback signature is a bare `extern "system" fn` with
//! no user-data pointer.

use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    keybd_event, GetKeyState, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VK_CAPITAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

static CAPSLOCK_DISABLED: AtomicBool = AtomicBool::new(false);

// `HHOOK` wraps a raw pointer (`*mut c_void`), which is `!Send` by default,
// so we can't store it directly in a `static Mutex<Option<HHOOK>>`. Wrap it
// in a tiny newtype and manually mark it `Send`: the handle is opaque, the
// pointer is never dereferenced on our side, and access is serialized by
// the mutex.
struct HookSlot(HHOOK);
unsafe impl Send for HookSlot {}

static HOOK: Mutex<Option<HookSlot>> = Mutex::new(None);

pub fn set_disabled(disabled: bool) {
    CAPSLOCK_DISABLED.store(disabled, Ordering::Relaxed);

    let mut slot = HOOK.lock();

    if disabled && slot.is_none() {
        // If Caps Lock is currently latched on, toggle it off before
        // installing the hook — otherwise the LED stays on and apps that
        // poll GetKeyState will still see capitals until the next press.
        // SAFETY: GetKeyState / keybd_event take no pointers; trivially safe.
        unsafe {
            if (GetKeyState(VK_CAPITAL.0 as i32) & 0x0001) != 0 {
                keybd_event(VK_CAPITAL.0 as u8, 0, KEYEVENTF_EXTENDEDKEY, 0);
                keybd_event(
                    VK_CAPITAL.0 as u8,
                    0,
                    KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
                    0,
                );
            }
        }

        // SAFETY: `low_level_kbd_proc` has the correct WINAPI signature;
        // hMod=None and dwThreadId=0 installs a global hook for the
        // current desktop, which is what we want.
        let hook_result = unsafe {
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_kbd_proc), None, 0)
        };
        if let Ok(h) = hook_result {
            *slot = Some(HookSlot(h));
        }
    } else if !disabled {
        if let Some(HookSlot(h)) = slot.take() {
            // SAFETY: `h` is a hook we installed above and have not yet
            // unhooked. After this call we drop the handle.
            unsafe {
                let _ = UnhookWindowsHookEx(h);
            }
        }
    }
}

unsafe extern "system" fn low_level_kbd_proc(
    code: i32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32 && CAPSLOCK_DISABLED.load(Ordering::Relaxed) {
        // SAFETY: the OS guarantees `l_param` is a valid pointer to a
        // `KBDLLHOOKSTRUCT` for the lifetime of this callback when
        // `code == HC_ACTION`.
        let kb = &*(l_param.0 as *const KBDLLHOOKSTRUCT);
        if kb.vkCode == VK_CAPITAL.0 as u32 {
            let msg = w_param.0 as u32;
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                // Non-zero return suppresses the event from further
                // hooks and from the system.
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, w_param, l_param)
}
