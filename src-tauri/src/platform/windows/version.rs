//! Real Windows build number lookup via RtlGetVersion.
//!
//! `GetVersionEx` lies on Win10+ unless the app manifest opts in — and we
//! don't ship a manifest. `RtlGetVersion` (NTDLL) returns the truth always.
//!
//! `RtlGetVersion` is documented to always succeed (returns STATUS_SUCCESS),
//! but we still guard the result and fall back to `0` so `listen_supported()`
//! conservatively returns `false` if anything goes wrong — Listen Mode
//! without stealth would leak the overlay into the meeting being transcribed.

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::System::SystemInformation::OSVERSIONINFOEXW;

pub fn build_number() -> u32 {
    let mut info = OSVERSIONINFOEXW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOEXW>() as u32,
        ..Default::default()
    };

    // SAFETY: `RtlGetVersion` writes into `info` whose size we set above.
    // The pointer cast from `*mut OSVERSIONINFOEXW` to `*mut OSVERSIONINFOW`
    // is what NTDLL expects — the EX struct is a superset and the function
    // inspects `dwOSVersionInfoSize` to decide how much to fill.
    let status = unsafe { RtlGetVersion(&mut info as *mut _ as *mut _) };

    if status.is_ok() {
        info.dwBuildNumber
    } else {
        0
    }
}
