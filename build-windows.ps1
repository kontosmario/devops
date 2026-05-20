# Build DevOps Spike for Windows (run ON a Windows host).
#
# Outputs:
#   src-tauri\binaries\DeepgramLive-x86_64-pc-windows-msvc.exe
#   src-tauri\target\x86_64-pc-windows-msvc\release\devops-spike.exe
#   src-tauri\target\x86_64-pc-windows-msvc\release\bundle\nsis\*.exe (installer)
#   src-tauri\target\x86_64-pc-windows-msvc\release\bundle\msi\*.msi  (installer)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

$Target = "x86_64-pc-windows-msvc"

Write-Host "[1/2] Building sidecar (deepgram-live-win) for $Target..."
Push-Location deepgram-live-win
cargo build --release --target $Target
Pop-Location

New-Item -ItemType Directory -Force -Path "src-tauri\binaries" | Out-Null
Copy-Item "deepgram-live-win\target\$Target\release\DeepgramLive.exe" `
          "src-tauri\binaries\DeepgramLive-$Target.exe" -Force
Write-Host "    -> src-tauri\binaries\DeepgramLive-$Target.exe"

Write-Host "[2/2] Building Tauri app for $Target..."
npm install
npm run tauri build -- --target $Target

Write-Host ""
Write-Host "Portable build:"
Write-Host "  src-tauri\target\$Target\release\devops-spike.exe"
Write-Host "Installers (NSIS + MSI) in:"
Write-Host "  src-tauri\target\$Target\release\bundle\"
