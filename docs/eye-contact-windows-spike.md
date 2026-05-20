# Eye Contact — Windows Spike (RTX 3090, real-time)

Goal: real-time gaze correction (eye contact) on the **Windows desktop with the
RTX 3090**, with **configurable gaze behavior** and a **fast on/off toggle** —
something NVIDIA Broadcast cannot give us (it has no external control and no
gaze-direction config). The control surface lives in the **Maxine Eye Contact
NIM**, run locally on the GPU.

This document is the handoff so the spike can be picked up on the Windows
machine. Everything here was scoped/validated from the macOS dev box; the spike
itself runs on Windows.

---

## What we already validated (from macOS)

Using the hosted preview API on `build.nvidia.com`:

- The NVIDIA `nvapi-` key authenticates against NVCF. **(Rotate the key — it was
  shared in a chat during testing.)**
- Eye Contact **batch** mode works: 5s sample video processed in ~7.8s round-trip.
- Eye Contact **streaming** mode works: 1750 chunks, ~6s.
- **The function-id in the official README is stale.** Resolve it dynamically:
  ```bash
  curl -s https://api.nvcf.nvidia.com/v2/nvcf/functions \
    -H "Authorization: Bearer $NVAPI_KEY" \
    | python3 -c "import sys,json;[print(f['id'],f['name'],f['status']) for f in json.load(sys.stdin)['functions'] if 'eye' in f.get('name','').lower()]"
  # -> 7d09dd81-81ea-42ce-9909-843bdc07ec8d  ai-eyecontact  ACTIVE   (was, 2026-05-20)
  ```
- The official client (`NVIDIA-Maxine/nim-clients`, `eye-contact/`) needs
  **Python 3.10+** (`tuple | None` type hints) — 3.9 fails. Compile the protos
  before running.

Conclusion: the **cloud** path is fine for validation but not for live calls
(cloud round-trip latency, preview SLA, per-call cost, and you'd still need a
virtual camera). The **local NIM on the 3090** is the real-time path.

---

## Why not NVIDIA Broadcast for the spike

NVIDIA Broadcast works great as a zero-code "set and forget" eye-contact virtual
camera, but:

- No external API / no global hotkey to toggle the effect from our overlay.
- No "where it looks" configuration (it only redirects to the lens, no params).

Our requirements (configurable gaze + fast toggle + integration) require the
NIM, which exposes the parameters directly.

---

## Architecture (target)

```
Webcam ──> capture (OpenCV) ──> gRPC streaming ──> Maxine Eye Contact NIM (localhost, GPU)
                                                          │
                                              corrected frames
                                                          │
                                                          v
                                          virtual camera (pyvirtualcam / OBS backend)
                                                          │
                                                          v
                                                Zoom / Teams / Meet
Control: toggle on/off (global hotkey) + sliders for gaze / lookaway params
```

The NIM gaze/behavior parameters (seen in the client config) are the
"where it looks / when it engages" knobs:

- `gaze_pitch_threshold_low/high`, `gaze_yaw_threshold_low/high` — how far your
  gaze may deviate before redirection disengages.
- `head_pitch_threshold_low/high`, `head_yaw_threshold_low/high` — same for head pose.
- `enable_lookaway`, `lookaway_max_offset`, `lookaway_interval_min/range` —
  simulate natural occasional glances away.
- `eye_size_sensitivity`, `detect_closure`.

---

## Prerequisites (Windows PC)

- Windows 10/11 + **RTX 3090** (have) with a recent NVIDIA driver.
- **Docker Desktop** + **WSL2** + **NVIDIA Container Toolkit** (Maxine NIMs are
  Linux containers; on Windows they run under WSL2 with GPU passthrough).
- **NGC / NVIDIA API key** (`nvapi-...`) for pulling the NIM container + auth.
- **OBS Studio** installed (provides the virtual-camera backend that
  `pyvirtualcam` drives on Windows). Run "Start Virtual Camera" once so the
  device registers.
- **Python 3.10+**.

---

## Setup steps (run on the Windows PC)

### 1. Get the code
```powershell
git clone https://github.com/kontosmario/devops.git C:\dev\devops-spike
cd C:\dev\devops-spike
```

### 2. NGC login + pull the Eye Contact NIM
```powershell
# Log in to NGC's container registry with the API key.
docker login nvcr.io -u '$oauthtoken' -p $env:NVAPI_KEY
# Pull + run the NIM (image tag: confirm latest on build.nvidia.com/nvidia/eyecontact/deploy)
docker run --rm --gpus all -p 8001:8001 `
  -e NGC_API_KEY=$env:NVAPI_KEY `
  nvcr.io/nim/nvidia/maxine-eye-contact:latest
# NIM now serves gRPC on localhost:8001
```
> Confirm the exact image name/tag from the NIM "Deploy" tab on
> build.nvidia.com/nvidia/eyecontact/deploy — NVIDIA changes these.

### 3. Validate the NIM with the official client (file in → file out, local)
```powershell
cd C:\dev\devops-spike
git clone https://github.com/NVIDIA-Maxine/nim-clients.git
cd nim-clients\eye-contact
py -3.12 -m venv .venv ; .\.venv\Scripts\Activate.ps1
pip install -r requirements.txt
# compile protos (Windows script)
.\protos\windows\compile_protos.bat
# run against the LOCAL nim (no --preview-mode, target localhost)
python scripts\eye-contact.py --target 127.0.0.1:8001 `
  --input ..\..\<your_sample>.mp4 --output out.mp4
```
A streamable sample (H.264, constant frame rate, `moov` atom at front) is
required for `--streaming`. Convert any clip with:
```powershell
ffmpeg -i input.mp4 -c:v libx264 -pix_fmt yuv420p -r 30 -movflags +faststart streamable.mp4
```

### 4. Live webcam -> virtual camera (the spike client — to be built)
Not in the repo yet. Plan:
- `opencv-python` to capture the chosen webcam.
- Stream frames over the eyecontact gRPC streaming RPC to `localhost:8001`.
- Push corrected frames to `pyvirtualcam` (OBS backend) so Zoom/Teams see
  "OBS Virtual Camera".
- Minimal control: global hotkey toggle (e.g. via `keyboard` lib) + a small
  window with sliders bound to the NIM gaze/lookaway params.

### 5. Use it
Select the virtual camera in Zoom/Teams/Meet. The DevOps Spike overlay coexists
fine (it's excluded from capture; the virtual camera handles the video).

---

## Open decisions (resolve when picking up the spike)

1. **Control surface**: standalone mini-app (faster) vs. wired into the DevOps
   Spike overlay (tray toggle + settings sliders → more work).
2. **Virtual camera backend**: `pyvirtualcam` + OBS (simplest free), vs. a
   native DirectShow/Media Foundation filter (no OBS dependency, much more work).
3. **Latency target**: measure end-to-end (capture → NIM → virtual cam) on the
   3090 and decide if it's call-ready. Local NIM should be ms-scale per frame;
   the bottleneck is usually the virtual-camera hop and capture, not the GPU.

---

## References

- Hosted API: https://build.nvidia.com/nvidia/eyecontact/api
- NIM docs: https://docs.nvidia.com/nim/maxine/eye-contact/latest/
- Official clients: https://github.com/NVIDIA-Maxine/nim-clients (`eye-contact/`)
- Deploy/NIM image: https://build.nvidia.com/nvidia/eyecontact/deploy
