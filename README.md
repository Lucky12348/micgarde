# MicGarde

**Mic mute + AI noise reduction built into the microphone, for Windows.**
One executable, no virtual cable, no graphics card required, no subscription.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

## What MicGarde does

- **Mute / unmute the mic** with a shortcut (F2 by default), a left click on the notification
  icon, or a click on the state lamp in the window.
  Shortcuts do not "steal" the key: F2 still renames a file in File Explorer.
- **Push-to-talk** (F3 by default): the mic is open while the key is held down.
- **Noise reduction** right *inside* the mic: Discord, OBS, games, browsers… every app
  receives the cleaned-up voice, with no setting on their side. Two engines to choose from
  (engine link at the bottom of the noise reduction section, in the Mic tab):
  - **DeepFilterNet3**: on the CPU, works on every PC (default engine);
  - **NVIDIA RTX**: the technology behind NVIDIA Broadcast, on an RTX 20 to 50 card. Requires
    NVIDIA's free "Audio Effects" package ([download page](https://www.nvidia.com/en-us/geforce/broadcasting/broadcast-sdk/resources/)),
    installed by the user (its license does not allow bundling it). If MicGarde is closed
    or the card is unavailable, the module falls back to DeepFilterNet automatically.
- **On-screen badge** (label, icon only, bar or frame; 6 positions; optional green "LIVE"
  badge), state change beeps, start with Windows, dark / light / system theme, English and French.

Detailed measurements, comparison and security review: [docs/PERFORMANCE-AND-SECURITY.md](docs/PERFORMANCE-AND-SECURITY.md).

| | NVIDIA Broadcast | MicGarde |
|---|---|---|
| Hardware | RTX card | Any x64 CPU |
| Memory | ~1.2 GB | ~25 MB (app) + ~10 MB (audio module) |
| Compute | GPU, continuously | ~2 % of one core |
| Virtual device | Yes | No: the real mic is processed |

## How it works

```
Mic ──► [Windows audio engine: MicGarde module (APO) + DeepFilterNet3] ──► every app
                                  ▲ shared memory (on/off, strength, meters)
                             MicGarde app
```

Noise reduction is an **APO** (Audio Processing Object), the official Windows mechanism
for driver audio effects. It is loaded by `audiodg.exe` on the chosen mic, processes 10 ms
blocks (48 kHz) and adds about 10 ms of latency. It needs no kernel driver and no signature:
installing it (administrator rights, once) registers it in the registry and restarts the
audio service.

The module keeps working while the app is closed (default settings: on, maximum
strength); the app drives it and mutes the mic.

## Installation

Download `MicGarde-Setup-<version>.exe` from the
[Releases](https://github.com/Lucky12348/micgarde/releases) and run it: it installs into
`C:\Program Files\MicGarde`, adds a Start menu shortcut, and uninstalls from
*Settings › Apps* (which also removes the audio module). SHA-256 checksums are in
`SHA256SUMS.txt`. The executable is not signed: Windows SmartScreen may ask for a
confirmation ("More info › Run anyway").

## Usage

1. Start MicGarde (Start menu).
2. In the **Mic** tab, noise reduction section → **Install** (UAC prompt; the sound cuts out for ~2 s).
3. Set the strength with the slider.

To remove everything: **Remove** in the engine view (engine link of the noise reduction
section), turn off "Launch with Windows", then uninstall the app.

Known limitations:
- a mic set to a sample rate other than 48 kHz: the sound passes through unprocessed;
- if "audio enhancements" are disabled for the mic in Windows, the module is not loaded;
- an app that opens the mic in exclusive or "raw" mode bypasses Windows effects.

## Building

Requirements: [Rust](https://rustup.rs) (`x86_64-pc-windows-gnu` toolchain) and MinGW-w64
([WinLibs](https://winlibs.com), MSVCRT flavor).

```powershell
.\build.ps1        # → dist\MicGarde.exe, plus dist\MicGarde-Setup-<version>.exe if Inno Setup 6 is installed
```

Releasing: set the number in `Cargo.toml` (`[workspace.package] version`), then push the
matching tag (`git tag v0.1.0` then `git push origin v0.1.0`). The GitHub Actions build
(`.github/workflows/release.yml`) creates a draft release with the installer, the exe and
the checksums; review it and publish it.

Diagnostics: `MicGarde.exe status` (live module state), `MicGarde.exe set on|off|<dB>`.

UI check: `MicGarde.exe ui-snapshot <folder>` renders every screen state of the design
(dark / light, French / English), the components board, the tray icons and the badges to PNG.
UI texts are English in `crates/app/ui/*.slint`; the French catalog is
`crates/app/translations/fr/LC_MESSAGES/micgarde.po`.

## Code layout

| Folder | Contents |
|---|---|
| `crates/apo` | Audio module (COM DLL loaded by audiodg): hand-written aggregatable COM object, format negotiation, DeepFilterNet3 |
| `crates/app` | Application: Slint UI, icons, shortcuts, mic mute, APO installation |
| `crates/shared` | Identifiers and control block shared by both |

## License

MIT, see [LICENSE](LICENSE). Third-party components: [THIRD_PARTY.md](THIRD_PARTY.md).
