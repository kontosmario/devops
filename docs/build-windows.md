# Building DevOps Spike for Windows 10

## TL;DR

```powershell
# On a Windows 10/11 host with the prerequisites below:
git clone <repo-or-rsync-from-mac> C:\dev\devops-spike
cd C:\dev\devops-spike

# 1. Build the Rust sidecar that captures system audio via WASAPI.
cd deepgram-live-win
cargo build --release --target x86_64-pc-windows-msvc
Copy-Item target\x86_64-pc-windows-msvc\release\DeepgramLive.exe `
    ..\src-tauri\binaries\DeepgramLive-x86_64-pc-windows-msvc.exe -Force
cd ..

# 2. Build the Tauri app. Produces:
#    - target\x86_64-pc-windows-msvc\release\devops-spike.exe (portable)
#    - target\x86_64-pc-windows-msvc\release\bundle\nsis\*.exe (installer)
#    - target\x86_64-pc-windows-msvc\release\bundle\msi\*.msi (installer)
npm install
npm run tauri build -- --target x86_64-pc-windows-msvc
```

The portable `devops-spike.exe` at `target\x86_64-pc-windows-msvc\release\devops-spike.exe`
runs without an installer as long as the **WebView2 Runtime** is present (pre-installed
on Windows 11, downloadable from Microsoft on older Win10).

## Prerequisites

1. **Windows 10 build 19041 (May 2020 Update) or newer.** Older builds will *install*
   the app but Listen Mode is gated off because `WDA_EXCLUDEFROMCAPTURE` (the
   stealth API that hides the overlay from screen capture) doesn't exist there.
2. **Rust toolchain.** `winget install --id=Rustlang.Rustup` then
   `rustup target add x86_64-pc-windows-msvc` (and optionally
   `aarch64-pc-windows-msvc` on Windows-on-ARM hosts).
3. **Visual Studio 2022 Build Tools** with the "Desktop development with C++"
   workload. `winget install --id=Microsoft.VisualStudio.2022.BuildTools -e
   --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"`.
   Needed for `link.exe` and `llvm-rc.exe`.
4. **Node.js LTS.** `winget install --id=OpenJS.NodeJS.LTS -e`.
5. **WebView2 Runtime.** `winget install --id=Microsoft.EdgeWebView2Runtime -e`
   (only needed if running from `target\.../release\` directly — the bundled
   installer auto-downloads it).

## First-run SmartScreen warning

The `.exe` is unsigned (no Authenticode certificate). Windows SmartScreen will show
"Windows protected your PC" the first time the app is launched.

1. Click **More info** (small link, easy to miss).
2. Click **Run anyway**.

For a no-warning install, a code-signing certificate from Sectigo / DigiCert /
SSL.com is required ($300-500/yr for EV, less for OV). Out of scope for the spike.

## Required Windows version

| Windows version | Build | Status |
|---|---|---|
| Windows 10 1809 (October 2018) | 17763 | App launches but Listen Mode hidden. No stealth from capture. |
| Windows 10 2004 (May 2020) | 19041 | **Full support.** Stealth + Listen Mode work. |
| Windows 10 21H2 / Windows 11 | 19044+ / 22000+ | Full support. |

Verify with `winver` on the target machine.

## Cross-compiling from macOS

Possible with [`cargo-xwin`](https://github.com/rust-cross/cargo-xwin), which
downloads MSVC headers from Microsoft and uses `lld-link`. Trade-off: cannot
produce signed installers (NSIS requires Windows-native tooling), only the raw
`.exe`. If acceptable:

```bash
# On macOS:
cargo install cargo-xwin

# Sidecar:
cd deepgram-live-win
cargo xwin build --release --target x86_64-pc-windows-msvc
cp target/x86_64-pc-windows-msvc/release/DeepgramLive.exe \
   ../src-tauri/binaries/DeepgramLive-x86_64-pc-windows-msvc.exe

# Main app — Tauri bundler is Windows-only for installers, but the raw exe works:
cd ../src-tauri
cargo xwin build --release --target x86_64-pc-windows-msvc
# Output: target/x86_64-pc-windows-msvc/release/devops-spike.exe (portable)
```

For installer packaging (`.msi` / NSIS `.exe`), the build must run on a real
Windows host. Cross-compiling produces only the portable `.exe`.
