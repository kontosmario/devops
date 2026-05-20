//! User-facing labels for the Windows Hyper modifier.
//!
//! The Hyper prefix on Windows is `Ctrl+Alt+Shift` (rebound from macOS's
//! `⌃⌥⌘`) because `Win+L` is hard-coded by Microsoft as lock-workstation.

pub fn hyper_label() -> &'static str {
    "Ctrl+Alt+Shift"
}
