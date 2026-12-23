<p align="center">
  <img src="docs/banner.png" alt="aobs — the only tray app you need" width="820">
</p>

<p align="center">
  <a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/monsterkokoko/aobs?style=flat-square&label=download&color=8A5CF6" alt="Download"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D4?style=flat-square" alt="Windows 10 | 11">
  <img src="https://img.shields.io/badge/works-offline-2EA043?style=flat-square" alt="Works offline">
  <img src="https://img.shields.io/badge/telemetry-none-2EA043?style=flat-square" alt="No telemetry">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/monsterkokoko/aobs?style=flat-square" alt="License"></a>
</p>

aobs is one small tray app that takes over the jobs of half a dozen others. It hides chosen windows from
screen sharing, cleans up your microphone, sets up your mouse, keyboard and headset, styles the taskbar,
fixes the cursor between monitors, shows what your AI agents ask in a notch at the top of the screen and
puts CPU, GPU and temperature readings in the tray. It runs fully offline and stays out of the way: you won't notice
it's running until you need it.

<p align="center">
  <img src="docs/tray.png" alt="The tray menu" height="380">
  &nbsp;&nbsp;
  <img src="docs/veil.gif" alt="The veil viewers see instead of a hidden app" height="380">
</p>

<p align="center">
  <i>The tray menu, and what viewers see in place of a hidden app.</i>
</p>

## Highlights

- One app instead of G HUB, keyboard vendor software, Krisp or NVIDIA Broadcast, TranslucentTB,
  LittleBigMouse and a tray hardware monitor.
- Fully offline: no account, no cloud, no telemetry, not a single network request. Even the AI noise
  suppression runs on your own CPU.
- Light enough to forget about: a single portable `.exe`, no services, no updater. It idles until a call
  or a stream starts.
- Any switch from the settings can be pinned to the tray menu, one click away.
- Written in Rust on plain Win32, Direct3D and DirectComposition.

## Install

Run this in PowerShell:

```powershell
irm https://raw.githubusercontent.com/monsterkokoko/aobs/main/install.ps1 | iex
```

It asks for the interface language (English, Ukrainian or Russian), puts the latest release in
`%LOCALAPPDATA%\Programs\aobs`, adds a Start menu shortcut and starts it. Run it again to update: the
language you chose stays. To skip the question, set it first: `$env:AOBS_LANG = 'en'` (or `uk`, `ru`).

Or download `aobs.exe` from the [latest release](../../releases/latest) and run it. There is nothing to
install: look for the eye in the tray. It follows Windows' display language; change it under Language in
the settings.

## Features

### Screen sharing

- [x] Hide chosen apps from Discord, Zoom, Teams, Telegram, Meet and OBS: you see the app, viewers see an
  animated veil
- [x] Turns itself on when an app uses the microphone or OBS is running, and idles otherwise
- [x] Covers the app's menus and popups, taskbar thumbnails and the Alt+Tab grid
- [x] A notch over each hidden window to show it to viewers in one click
- [x] Your own screenshots (PrtScn, Win+Shift+S) still see the app
- [x] Teams audio in a Discord stream, through VB-CABLE
- [x] Performance mode: a plain black veil for low-end PCs

### Microphone

- [x] A system effect inside the microphone, so every app hears it without picking another device
- [x] AI noise suppression (DeepFilterNet), running locally
- [x] Voice pitch, from giant to chipmunk
- [x] A "bad connection" effect
- [x] Listen to yourself
- [x] If the effect fails, the raw microphone keeps working and aobs says so
- [x] A short sound when a key turns an effect on or off, its own for each effect

### Devices

- [x] Logitech mice over Lightspeed, Unifying, Bolt or cable: DPI, report rate, buttons, battery
- [x] Logitech G435: gestures from volume-button combos
- [x] AULA F75: backlight effects, and a volume knob that can skip tracks, scroll, zoom or switch profiles
- [x] Remap any key or mouse button to keys, an app, a website, typed text or a recorded macro
- [x] Profiles that switch every device at once, by hotkey or by the app in focus
- [x] A pop-up island shows the active profile and warns about low battery
- [ ] More mice, keyboards and headsets

### AI agents

- [x] Claude Code and Codex ask for permission in a notch at the top of the screen: allow or deny right
  there
- [x] Finished turns and the agents' own messages wait in the notch until you read them
- [x] The agent's icon spins while it works
- [x] Connected with one switch in the settings; with no answer from the notch, the agent asks in its own
  window as usual

### Sensors

- [x] CPU, memory, GPU, disk, network, CPU and GPU temperature, read without drivers
- [x] Any of them, or a device's charge, as its own number in the tray
- [x] Pin any of them to the tray menu
- [x] Free up memory in one click: unused memory, the file cache and more

### Taskbar

- [x] Clear, blurred, acrylic, opaque or tinted
- [x] A different look for the desktop, a visible window, a maximized window, Start and search, battery
  saver
- [x] Per-app looks
- [x] Nothing injected into Explorer
- [ ] The XAML taskbar of Windows 11 22H2 and newer

### Monitors

- [x] The cursor crosses between monitors of different sizes at the same physical height
- [x] Edge stop: a soft barrier between screens that slow drifts don't cross and fast moves go through
- [x] Millimetre rulers on every screen edge to line monitors up exactly

### Language

- [x] English, Ukrainian and Russian, switched live in the settings or from the tray menu

## Gallery

#### Hidden apps get a notch: you see the window, viewers see the veil

<p align="center"><img src="docs/notch.png" alt="Notch over a hidden window" width="520"></p>
<p align="center"><img src="docs/veil.jpg" alt="The veil over a hidden window" width="820"></p>

#### Devices: keyboard light, mouse DPI, headset gestures

<p align="center"><img src="docs/devices-keyboard.png" alt="Keyboard settings" width="820"></p>
<p align="center"><img src="docs/keyboard-light.gif" alt="Keyboard light effects" width="620"></p>
<p align="center"><img src="docs/devices-mouse.png" alt="Mouse DPI" width="820"></p>
<p align="center"><img src="docs/devices-headset.png" alt="Headset gestures" width="820"></p>

#### Profiles and actions

<p align="center"><img src="docs/devices-profiles.png" alt="Profiles" width="820"></p>
<p align="center"><img src="docs/devices-actions.png" alt="What a button can do" width="820"></p>
<p align="center">
  <img src="docs/island-profile.png" alt="Profile island" height="70">
  &nbsp;
  <img src="docs/island-battery.png" alt="Low battery island" height="70">
</p>

#### Microphone

<p align="center">
  <img src="docs/mic.png" alt="Microphone effects" width="400">
  &nbsp;
  <img src="docs/mic-voice.png" alt="Voice pitch" width="400">
</p>

#### AI agents

<p align="center"><img src="docs/agents-notch.png" alt="The agent notch" width="474"></p>
<p align="center"><img src="docs/agents.png" alt="AI agent settings" width="400"></p>

#### Sensors

<p align="center"><img src="docs/tray-icons.png" alt="Sensor numbers in the tray" width="820"></p>
<p align="center"><img src="docs/tray-sensors.png" alt="Sensors pinned to the tray menu" width="344"></p>

#### Taskbar

<p align="center">
  <img src="docs/taskbar.png" alt="Taskbar looks" width="400">
  &nbsp;
  <img src="docs/taskbar-edit.png" alt="Editing a taskbar look" width="400">
</p>

#### Monitors

<p align="center">
  <img src="docs/monitors.png" alt="Monitor settings" width="400">
  &nbsp;
  <img src="docs/rulers.png" alt="Alignment rulers" width="400">
</p>

## How it works

<details>
<summary>The veil</summary>

Over every hidden window aobs places two click-through layers:

```
  mirror   live copy of the window (DWM), excluded from capture   -> you see this
  veil     animated fog                                           -> viewers see this
  window   the real app, gets every click
```

Screen capture skips the mirror and finds the veil. The app itself is never touched.

</details>

<details>
<summary>The microphone effect</summary>

The effect is an audio processing object (APO) that `audiodg.exe` loads into the chosen microphone, the
way Equalizer APO and Clownfish do. Putting it in asks for admin once. While aobs is closed, the effect
passes the voice through untouched.

</details>

<details>
<summary>AI agents</summary>

Turning an agent on adds a hook to its settings (`~/.claude/settings.json` for Claude Code,
`~/.codex/hooks.json` for Codex) that runs `aobs.exe --agent claude` or `--agent codex`. The hook passes
the agent's event to the running aobs over a named pipe and, for a permission request, waits for your
answer in the notch. Turning it off takes the hook out. `aobs --say "text"` puts a message there from a
script.

</details>

<details>
<summary>Devices</summary>

aobs talks to devices directly over HID (Logitech HID++ 2.0, the AULA vendor protocol) and works
alongside G HUB if it's still installed.

</details>

Settings are stored in `%APPDATA%\aobs\config.json`.

## Building

```powershell
cargo build --release
```

Needs stable Rust and Windows 10 2004 or newer. The exe ends up in `target\release\aobs.exe`.

The veil effect on its own: `cargo run -p aobs-spoiler --example demo`.

## Thanks

- [VB-CABLE](https://vb-audio.com/Cable/) by VB-Audio Software (donationware), bundled for Teams audio as
  [their license](https://vb-audio.com/Services/licensing.htm) allows.
- [DeepFilterNet](https://github.com/Rikorose/DeepFilterNet) and
  [nnnoiseless](https://github.com/jneem/nnnoiseless) for noise suppression.
- [TranslucentTB](https://github.com/TranslucentTB/TranslucentTB) and
  [LittleBigMouse](https://github.com/mgth/LittleBigMouse), which inspired the taskbar and cursor features.

## License

[MIT](LICENSE)
