# MicGarde — performance, comparison and security

Measured on 2026-11-30 on the development PC: Ryzen 7 7800X3D, RTX 5080,
32 GB of RAM, Windows 10 LTSC 21H2, USB mic at 48 kHz mono. CPU percentages are for the
whole PC (all cores) unless marked "of one core".

## At a glance

| | MicMute (before) | NVIDIA Broadcast | MicGarde · DeepFilterNet | MicGarde · NVIDIA RTX |
|---|---|---|---|---|
| Mic mute + shortcut | yes | no | yes (F2, push-to-talk F3) | yes |
| Noise reduction | no | yes (AI, GPU) | yes (AI, CPU) | yes (AI, GPU, same technology as Broadcast) |
| Graphics card required | — | RTX | none | RTX 20 to 50 |
| RAM | ~1 MB | **~1.2 GB** | **~21 MB** (app) + ~10 MB (module) | ~370 MB in use, **39 MB** idle (1) |
| CPU | negligible | ~0.7 % | 0.13 % (app) + 2 to 3 % **of one core** while the mic is in use | 0.2 % (app) |
| GPU | — | **~14 %, continuously** | 0 % | ~1 to 1.5 % · 266 MB of video memory |
| Virtual device | — | yes ("Microphone (NVIDIA Broadcast)") | no: the real mic is processed | no |
| Added latency | — | not measured | ~10 ms + model delay | ~30 ms + model delay |
| Files | 117 KB, unsigned, flagged by Defender | ~1 GB installed | one 34 MB exe | + NVIDIA "Audio Effects" package (free) |

(1) The NVIDIA engine is released after 60 s with no app using the mic and reloads in
0.3 s; DeepFilterNet covers the transition.

## How it works

```
Mic ──► Windows audio engine (audiodg) ──► every app (Discord, OBS, games…)
           │  MicGarde module (APO)
           │   ├─ DeepFilterNet3 on the CPU (default, every PC)
           │   └─ or 10 ms blocks sent to the app ─► NVIDIA engine on the RTX card
           ▼                                ▲
      shared memory (settings, meters, audio blocks)
           ▲
      MicGarde app (window, icon, shortcuts, badge)
```

- **The module (APO)** is the official Windows mechanism for driver audio effects. It is
  loaded by `audiodg.exe` on the chosen mic: no kernel driver, no driver signature, no
  virtual cable.
- **DeepFilterNet3** runs inside the module itself: it keeps working while the app is closed.
- **The NVIDIA engine** runs in the app, not in the audio service (the NVIDIA libraries weigh
  ~1 GB: loading them into `audiodg` would put all PC audio at risk). The module sends it each
  10 ms block and gets the result back 20 ms later; if a block is not ready, the raw sound is
  used for that block (no gap). If the app is closed or the engine fails, the module falls
  back to DeepFilterNet on its own within 300 ms.

## Measurement details

### App alone (window closed)
| Engine | CPU | RAM (working set / private) | GPU |
|---|---|---|---|
| DeepFilterNet | 0.13 % | 21 MB / 6 MB | 0 % |
| NVIDIA RTX | 0.13 to 0.22 % | 370 MB / 676 MB (NVIDIA libraries) | 1 to 1.5 % · 266 MB VRAM |

Window open: +0.6 to 0.8 % CPU (meters at 30 fps), stopped as soon as it is closed.

### Noise reduction engines
| | DeepFilterNet3 (CPU) | NVIDIA Audio Effects (RTX 5080) |
|---|---|---|
| Compute per 10 ms block | ~0.2 to 0.3 ms (2 to 3 % of one core) | 0.1 ms on average, 0.8 ms worst case |
| Load time | 150 ms | 0.3 s (16 s once, on the very first run) |
| Pure noise (no voice), max strength | removed | removed (−94 dB) |
| Module ↔ app channel | — | 598/598 blocks returned, 0 late |

NVIDIA engine memory: 360 MB loaded → 39 MB after release (measured).

## Choosing an engine and a strength

- **DeepFilterNet** (every PC): recommended strength **20 to 30 dB** (default 24 dB).
  "Max" (unlimited) removes the most noise but damages the voice ("underwater" voice).
- **NVIDIA RTX** (RTX card): NVIDIA Broadcast quality. Recommended strength **100 %**
  (default). Requires the free "Audio Effects" package for the card's series, from the
  [NVIDIA page](https://www.nvidia.com/en-us/geforce/broadcasting/broadcast-sdk/resources/).
- Each engine keeps its own strength.

CPU models reviewed (November 2026): OpenNC is slightly below DeepFilterNet3 on real
recordings; DPDFNet has no published comparison against DeepFilterNet3. DeepFilterNet3
remains the best documented choice on the CPU.

## Security

### Checked and fixed
| Risk | Fix |
|---|---|
| The module wrote a log into `C:\ProgramData\MicGarde`, a folder writable by the audio service: a symbolic link placed there could have redirected a write made with the service account | The module no longer writes any file (Windows debug channel only) |
| Shared memory readable by low integrity processes (sandboxed browser tabs): possible access to the mic audio | Medium integrity label forbidding reads and writes from lower levels |
| Shared memory open to every interactively logged-on user: on a PC with several sessions open at once, another account could listen to the mic or drive the module | Since module protocol 4, only the Windows account that installed the module (its SID, stored at install time) can open it, besides SYSTEM, the audio service and administrators. Another account sees "Installed by another Windows account" and can take it over by reinstalling |
| NVIDIA DLL loaded without checking it | `NVAudioEffects.dll` is loaded only if its Authenticode signature is valid and issued to NVIDIA Corporation; the Program Files folder (administrators only) is searched before the `NVAFX_SDK_DIR` variable |
| Setting values and audio returned by the app read by `audiodg` without checks | Strength clamped (0–100 dB, 0–100 %), invalid values replaced; returned audio clamped to [−1, 1], NaN/infinity replaced by silence |
| Mic identifier used to build a registry path written as administrator | Strict validation: a `{8-4-4-4-12}` GUID only |
| `powershell` resolved through PATH in the administrator command | Full system path |
| The NVIDIA engine is loaded into the app, never into the audio service | (design) an NVIDIA error cannot cut Windows audio |
| Every module entry point is protected against panics | (design) a module error does not bring `audiodg` down |

### Residual risks (known)
- **Unsigned executable**: SmartScreen may warn on first run. For the administrator command
  (module install), keeping `MicGarde.exe` in a protected folder (e.g.
  `C:\Program Files\MicGarde`) prevents another program of the same user from replacing it
  or dropping a DLL next to it.
- **NVIDIA package dependencies**: only the main NVIDIA DLL's signature is checked; the CUDA
  and TensorRT libraries it loads come from the same NVIDIA folder.
- **Updates**: the installer is checked against the `SHA256SUMS.txt` of the same GitHub
  release, over HTTPS. This catches a corrupted or tampered download, not a compromised
  GitHub account; signing the installer would close that gap.

## Bugs fixed during the review
- Inconsistent strength when switching engines: the same step meant 30 dB for DeepFilterNet
  and 46 % for NVIDIA. Each engine now has its own strength.
- Switching back from NVIDIA to DeepFilterNet: the model resumed with a stale internal state;
  it is now reset on every switch.
- Switching engines while NVIDIA was loading froze the window (up to several seconds);
  stopping no longer blocks the UI.
- Unplugged mic: the same error was logged every second; now one message per state change.
- Strength slider: the light part grew from the middle instead of the left.

## Diagnostics
```
MicGarde.exe status        live module state (active engine, blocks, late blocks, levels)
MicGarde.exe nvidia-test   loads the NVIDIA engine and measures its compute time
MicGarde.exe engine-test   tests the module ↔ app channel (test gain, 8 s)
MicGarde.exe set on|off|<dB>
```
