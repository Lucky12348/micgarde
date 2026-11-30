<p align="center">
  <img src="docs/assets/banner.svg" alt="MicGarde: mic mute and AI noise reduction built into the microphone" width="100%">
</p>

<p align="center">
  <a href="https://github.com/Lucky12348/micgarde/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Lucky12348/micgarde?style=flat-square&color=B5F23D&labelColor=141516"></a>
  <img alt="Windows 10 / 11" src="https://img.shields.io/badge/Windows-10%20%2F%2011-EEECE6?style=flat-square&labelColor=141516">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-EEECE6?style=flat-square&labelColor=141516"></a>
  <a href="https://slint.dev"><img alt="Made with Slint" src="https://img.shields.io/badge/made%20with-Slint-EEECE6?style=flat-square&labelColor=141516"></a>
</p>

<p align="center">
  <a href="https://github.com/Lucky12348/micgarde/releases/latest"><b>Download</b></a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#get-started">Get started</a> ·
  <a href="docs/PERFORMANCE-AND-SECURITY.md">Performance &amp; security</a>
</p>

---

MicGarde lives in the Windows notification area. It mutes your mic with one key and cleans
your voice **inside the microphone itself**: Discord, OBS, games and browsers all receive the
cleaned-up voice, with nothing to set up on their side.

## Screenshots

<table>
  <tr>
    <td align="center"><sub>Live, noise reduction on: raw vs. clean meters</sub></td>
    <td align="center"><sub>Muted: one glance is enough</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/assets/screens/mic-live-dark.png" alt="Mic tab, live, noise reduction on"></td>
    <td width="50%"><img src="docs/assets/screens/mic-muted-dark.png" alt="Mic tab, muted"></td>
  </tr>
  <tr>
    <td align="center"><sub>Shortcuts, theme, language, badge</sub></td>
    <td align="center"><sub>Light theme</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/assets/screens/settings-dark.png" alt="Settings tab"></td>
    <td width="50%"><img src="docs/assets/screens/mic-live-light.png" alt="Mic tab, light theme"></td>
  </tr>
</table>

## Features

- **Mute / unmute** with a shortcut (F2 by default), a left click on the tray icon, or a click
  on the state lamp. Shortcuts don't steal the key: F2 still renames files in Explorer.
- **Push-to-talk** (F3 by default): the mic is open only while the key is held.
- **AI noise reduction inside the mic**, with two engines:
  - **DeepFilterNet3** runs on the CPU and works on every PC. It is the default.
  - **NVIDIA RTX** is the technology behind NVIDIA Broadcast and needs an RTX 20 to 50 card.
    You install NVIDIA's free "Audio Effects" package yourself
    ([download page](https://www.nvidia.com/en-us/geforce/broadcasting/broadcast-sdk/resources/));
    its license does not allow bundling it. If MicGarde is closed or the card is unavailable,
    the module falls back to DeepFilterNet automatically.
- **On-screen badge**: label, icon only, bar or frame, in 6 positions, with an optional green
  "LIVE" badge. You can also turn it off.
- **Updates**: MicGarde checks GitHub once a day for a newer release and offers to install it
  (the download is checked against the release's SHA-256 checksums). To turn the check off,
  set `"check_updates": false` in `%APPDATA%\MicGarde\settings.json`.
- **Also**: beeps on every change, start with Windows, start muted, dark / light / system
  theme, English and French.

<p align="center">
  <img src="docs/assets/controls.png" alt="Three ways to mute: press F2, left-click the tray icon, or click the lamp. Hold F3 for push-to-talk." width="100%">
</p>

## How it works

<p align="center">
  <img src="docs/assets/how-it-works.png" alt="Your microphone goes through the MicGarde module inside the Windows audio engine (audiodg.exe), then every app receives the clean voice. The MicGarde app drives the module through shared memory." width="100%">
</p>
<p align="center">
  <img alt="Discord" src="https://img.shields.io/badge/Discord-5865F2?style=flat-square&logo=discord&logoColor=white">
  <img alt="OBS Studio" src="https://img.shields.io/badge/OBS%20Studio-302E31?style=flat-square&logo=obsstudio&logoColor=white">
  <img alt="Steam" src="https://img.shields.io/badge/Steam-171A21?style=flat-square&logo=steam&logoColor=white">
  <img alt="Microsoft Teams" src="https://img.shields.io/badge/Teams-6264A7?style=flat-square&logo=microsoftteams&logoColor=white">
  <img alt="Zoom" src="https://img.shields.io/badge/Zoom-0B5CFF?style=flat-square&logo=zoom&logoColor=white">
</p>
The noise reduction is an **APO** (Audio Processing Object), the official Windows mechanism
for driver audio effects. `audiodg.exe` loads it on the chosen mic, where it processes 10 ms
blocks at 48 kHz and adds about 10 ms of latency.

It needs no kernel driver and no signature. Installing it, once and with administrator
rights, registers it in the registry and restarts the audio service.

The module keeps working while the app is closed, with its default settings (on, maximum
strength). The app drives the module and mutes the mic.

<p align="center">
  <img src="docs/assets/footprint.svg" alt="Memory: NVIDIA Broadcast about 1.2 GB, MicGarde about 35 MB" width="100%">
</p>

| | NVIDIA Broadcast | MicGarde |
|---|---|---|
| Hardware | RTX card | Any x64 CPU |
| Memory | ~1.2 GB | ~25 MB (app) + ~10 MB (audio module) |
| Compute | GPU, continuously | ~2 % of one core |
| Virtual device | Yes | No: the real mic is processed |

Detailed measurements, comparison and security review:
[docs/PERFORMANCE-AND-SECURITY.md](docs/PERFORMANCE-AND-SECURITY.md).

## Get started

1. **Install.** Download `MicGarde-Setup-<version>.exe` from the
   [Releases](https://github.com/Lucky12348/micgarde/releases) and run it. SHA-256 checksums
   are in `SHA256SUMS.txt`.
2. **Turn on noise reduction.** Start MicGarde from the Start menu. In the **Mic** tab, click
   **Install** in the noise reduction section. Windows asks for administrator approval, and the
   sound cuts out for about 2 seconds.
3. **Set the strength** with the slider, then press **F2** whenever you want to mute.

> [!NOTE]
> The executable is not signed, so Windows SmartScreen may ask for confirmation:
> **More info › Run anyway**.

<details>
<summary><b>Uninstall</b></summary>

1. Click **Remove** in the engine view (*Settings › Noise reduction engine*).
2. Turn off **Launch with Windows**.
3. Uninstall MicGarde from *Settings › Apps*. This also removes the audio module.

</details>

<details>
<summary><b>Known limitations</b></summary>

- If the mic is set to a sample rate other than 48 kHz, the sound passes through unprocessed.
- If "audio enhancements" are disabled for the mic in Windows, the module is not loaded.
- An app that opens the mic in exclusive or "raw" mode bypasses Windows effects.

</details>

## For developers

<details>
<summary><b>Building</b></summary>

Requirements: [Rust](https://rustup.rs) (`x86_64-pc-windows-gnu` toolchain) and MinGW-w64
([WinLibs](https://winlibs.com), MSVCRT flavor).

```powershell
.\build.ps1        # → dist\MicGarde.exe, plus dist\MicGarde-Setup-<version>.exe if Inno Setup 6 is installed
```

</details>

<details>
<summary><b>Releasing</b></summary>

1. Set the version number in `Cargo.toml` (`[workspace.package] version`).
2. Push the matching tag: `git tag v0.1.0`, then `git push origin v0.1.0`.
3. The GitHub Actions build (`.github/workflows/release.yml`) creates a draft release with the
   installer, the exe and the checksums. Review it, then publish it.

</details>

<details>
<summary><b>Diagnostics and UI check</b></summary>

- `MicGarde.exe status` shows the live module state.
- `MicGarde.exe set on|off|<dB>` changes the module settings.
- `MicGarde.exe update-check [--download]` shows the latest release and, with `--download`,
  downloads and verifies its installer without running it.
- `MicGarde.exe ui-snapshot <folder>` renders every screen state to PNG: dark and light,
  French and English, plus the components board, the tray icons and the badges.

UI texts are in English in `crates/app/ui/*.slint`. The French catalog is
`crates/app/translations/fr/LC_MESSAGES/micgarde.po`.

</details>

<details>
<summary><b>Code layout</b></summary>

| Folder | Contents |
|---|---|
| `crates/apo` | Audio module (COM DLL loaded by audiodg): hand-written aggregatable COM object, format negotiation, DeepFilterNet3 |
| `crates/app` | Application: Slint UI, icons, shortcuts, mic mute, APO installation |
| `crates/shared` | Identifiers and control block shared by both |

</details>

## License

MIT, see [LICENSE](LICENSE). Third-party components: [THIRD_PARTY.md](THIRD_PARTY.md).

<p>
  <a href="https://slint.dev"><img src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png" alt="Made with Slint" height="48"></a>
</p>
