# Changelog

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
- The notification icon is only updated when something changes, instead of every second.
- `build.ps1` also finds Inno Setup 7.

## 0.3.0

- Automatic update check, with SHA-256 verification of the installer.
- The audio module's shared memory is reserved to the account that installed it.
- Signature check of the NVIDIA Audio Effects package.
- Layout for small screens.
