# Changelog

## 0.3.2

The audio module changes in this version: MicGarde offers to update it (one Windows prompt).

### Fixed
- Mics that are not at 48 kHz (44.1 kHz USB mics, 16 kHz headsets, 96 kHz interfaces…) now get noise reduction: the audio module converts the sound to 48 kHz and back. Before, it was left unprocessed.
- Switching noise reduction back on with the NVIDIA engine is instant: the engine stays loaded while reduction is off instead of reloading its model (which took seconds and sometimes left reduction missing after quick toggles).

### Added
- **Engines page** (Mic tab or Settings › Noise reduction › Engine), with **+ Add** for more models: a catalog of verified open-source models to download (DeepFilterNet 3 and its low-latency version, RNNoise voice / speech / any-noise models), or a DeepFilterNet `.tar.gz` / RNNoise `.rnnn` file from disk. Added models have a bin icon to remove them; built-in engines are locked. The module switches models without interrupting the sound, and refuses a file it cannot load (the current model keeps running).
- The "Your mic" meter moves as soon as the window is open, even when no app uses the mic.
- Headphones button next to the meters: listen to your mic as others hear it.
- `MicGarde.exe record <seconds> <file.wav> [--raw]` diagnostic command.

### Changed
- **RNNoise is the new default engine**: it removes noise much better than DeepFilterNet 3 on a voice mic. DeepFilterNet 3 is no longer built in (the audio module is lighter); it can be added back from the catalog. NVIDIA RTX is unchanged.
- Simpler Mic tab: "Your mic" / "What others hear" meters and a one-line status card.
- Settings regrouped (Shortcuts, Noise reduction, Appearance, Behaviour); updates are now "Ask me" or "Automatic".
- Shorter texts everywhere.

## 0.3.1

### Fixed
- **Shortcuts in full-screen games** (e.g. Red Dead Redemption 2): the mute and push-to-talk
  keys could stop working while a game was running, until MicGarde was restarted. Keys are now
  read through Raw Input instead of a low-level keyboard hook, which Windows could silently
  remove under a game's load, and which a game's own hook could get ahead of.
- The mute shortcut now also works with Shift, Ctrl or Alt held down (sprinting, crouching…).

### Added
- **Install updates automatically** (Settings › Behaviour, off by default): a newer release is
  installed on its own, but never while a game or app is in full screen. Windows still asks
  for confirmation.
- When a program running as administrator is in front, the log says that Windows hides the
  shortcuts from MicGarde.

### Changed
- **RNNoise is the new default engine**: it removes noise much better than DeepFilterNet 3 on a voice mic. DeepFilterNet 3 is no longer built in (the audio module is lighter); it can be added back from the catalog. NVIDIA RTX is unchanged.
- The notification icon is only updated when something changes, instead of every second.
- `build.ps1` also finds Inno Setup 7.

## 0.3.0

- Automatic update check, with SHA-256 verification of the installer.
- The audio module's shared memory is reserved to the account that installed it.
- Signature check of the NVIDIA Audio Effects package.
- Layout for small screens.
