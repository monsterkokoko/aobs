# AULA F75 Wired: per-key light and the indicator LED

Board: AULA F75 Wired, USB `1A2C:9407`, firmware shipped with app 1.0.3.4. Tested on the real board on 2026-12-07,
watched by a phone camera (BLE Bridge `/photo` and `/burst` from the `light` project). Photos are in `evidence/`.

## Short answer

| Want | Result |
| --- | --- |
| Light one or several chosen keys | **No per-key command exists** in the firmware. **But a trick works:** re-send a mode every 24 ms so its animation never gets past its first frame. Flicker-free by eye: **Esc alone** (mode 15), **Esc + F1** (mode 18), **dim Esc** (mode 17). Bigger shapes can be frozen too, but they visibly flicker. |
| Fake a key press so a reactive mode lights that key | **Impossible.** Presses come from the switch matrix inside the board; no USB command reaches that path. |
| Drive the indicator bar between Esc and F1 | **Impossible from the PC.** Only Fn + Left Shift changes it. No firmware command touches it, and backlight commands don't affect it. |
| Show the active profile | Freeze trick (e.g. Esc only, or a corner of N keys), or blink the whole backlight N times. Both verified on camera. |

## Transport

Vendor collection `vid_1a2c&pid_9407&mi_01&col07` (usage page FF01), feature report ID 7, 8 bytes,
`HidD_SetFeature`. Opens without admin. A send sometimes fails with error 0: retry up to 5 times, 20 ms apart.
`HidD_GetFeature(7)` always returns `07 01 00 00 00 00 00 00`, so the board cannot be asked for its current mode:
aobs has to remember what it set and restore it.

## Commands the firmware accepts (from the firmware itself)

The updater `firmware\700N(0X3B4F)defineV9_20230316.exe` carries the firmware as resource `BIN/115` (32 KB, not
encrypted, 16-bit-word MCU code). Its command dispatcher (image offset 0x1BB8–0x1D5E) compares the byte after the
report ID against exactly these:

| First bytes | Meaning | Use |
| --- | --- | --- |
| `FF` | set mode: `FF FF <mode> <bright> <speed> <slot> <dir>` (bytes 1–2 are skipped, not checked) | safe |
| `23 45 67 89` | Music frame | safe |
| `01 23 45 67`, `88 …`, `AB CD EF` | macro data upload | writes flash: not touched |
| `76 54 32 10`, `99 …`, `FE DC BA` | key-remap upload | writes flash: not touched |
| `F0` | reset (app's `07 F0 AA …`) | not touched |
| `EE DD` | writes 0xAA to a system flag, looks like "enter bootloader" | **never send** |

There is **no `12 34 56 78`** (the app's Custom per-key protocol) in the firmware, which is why Custom (mode 1)
is always dark and every per-key test failed (`evidence/custom-*.jpg`). The mode handler only stores
mode/brightness/speed; it has no sub-commands. Nothing in the dispatcher touches the indicator bar.

## Modes

`mode` = the app's layout mode − 1 (bright 0..4, speed 0..4):

| mode | name (1033.lan) | look |
| --- | --- | --- |
| 0 | Steady | all on |
| 1 | Custom | dark (not implemented in firmware) |
| 2..7 | Breathing, Press and destroy, Neon stream, Streamer, Flowing, Dripping ripples | animated, whole board |
| 8, 9, 10 | Brilliant point, Flash away, Shadow disappear | dark until a key is physically pressed (reactive) |
| 11..19 | Ripples shining, Rich and honored, Marquee, Rotating storm, Serpentine horse race, Stars twinkle, Retro snake, Diagonal transformation, Sine wave | animated |
| 20 | Light off | dark |
| 21 | Music | follows Music frames: level 0 dark, 8..200 all on, 255 dark |

## The freeze trick: light chosen keys

Every mode command restarts the animation from its first frame. Re-sent faster than the animation moves, the board
shows a still picture of the first frame(s). A 30 fps burst confirms it: brightness stays within ±1.5 % while
re-sending, and moves freely without (`evidence/freeze-vs-free-burst.jpg`). The camera averages out flicker that
the eye sees, so the flicker verdicts below come from the user watching the board.

### What to use: flicker-free shapes (checked by eye)

Re-send `07 FF FF <mode> 04 04 00 00` (bright 4, speed 4) every **24 ms**, on an even schedule (next send at
`start + k × 24 ms`, not "sleep 24 ms after each send"). The firmware draws about one frame per ~15 ms after a mode
command, so 23–26 ms gives exactly one drawn first frame per restart.

| mode | lit | by eye |
| --- | --- | --- |
| 15 Serpentine horse race | **Esc**, bright | steady |
| 18 Diagonal transformation | **Esc + F1** | steady |
| 17 Retro snake | **Esc**, dim | steady |
| 14 Rotating storm | Esc, `~`, `1` | flickers |
| 16 Stars twinkle | a diagonal band on the left (Shift, Z, X, D, F, G, T, Y …) | flickers |
| 2–5, 11 | the whole board | (just the effect's first frame) |
| 6, 7, 12, 13, 19 | nothing in the left 60 % of the board | |

`evidence/freeze-24ms-shapes.jpg` shows the five candidates as photographed during the eye test.

What flickers and why:

- **Faster restarts (2–17 ms) flicker**: the restart lands before the frame is drawn on some cycles and after it on
  others. At speed 0 nothing is drawn at all below ~15 ms.
- **Longer periods (30 ms and up) flicker**: multi-frame shapes light their later keys only for part of each cycle.
  That rules out the "period = counter" idea below for anything the eye looks at; the user saw flicker from 30 ms up.

### Longer periods (they flicker, kept for reference)

**Retro snake (mode 17, bright 4, speed 4, dir 0).** The restart period sets how far the snake gets, so it works
as a counter (`evidence/freeze-snake-period-ladder.jpg`):

| re-send every | lit |
| --- | --- |
| 5–20 ms | **Esc only** |
| 30–60 ms | Esc, `~` |
| 80 ms | Esc, `~`, Tab, `1` |
| 100 ms | Esc, `~`, `1`, Tab, Q, Caps Lock |
| 130 ms | the above + F1–F4 |
| 160–200 ms | the above + `2`, `3`, W, S … |

At speed 0 the shapes are the same but come out red/pink instead of white/cyan/blue (the board's LEDs are RGB;
the effect picks the colour).

**Other modes, re-sent every 80 ms** (`evidence/freeze-modes-*.jpg`; the camera saw the left ~60 % of the board):

| mode | frozen shape |
| --- | --- |
| 2–7, 11, 16, 19 | most or all of the board (no use) |
| 12 Rich and honored | small top-left cluster |
| 13 Marquee | almost nothing in view |
| 14 Rotating storm | `~`, `1`, `2`, Q, Tab |
| 15 Serpentine horse race | **the F-key row** (+ Esc) |
| 17 Retro snake | see the table above |
| 18 Diagonal transformation | Q, W, `2`, `3` and F1–F4 |

The direction byte (0–3) barely changes the first frame. Each shape costs one 8-byte feature report per period
(50/s at 20 ms) for as long as it is shown. Stop re-sending and the animation just runs on, so send the saved mode
at the end. The period has to be honoured: use a high-resolution timer on Windows (Rust's `thread::sleep` and
Python 3.11's `time.sleep` already are).

## Whole-board blink (also works)

```
07 FF FF 15 04 03 00 00                     mode 21 (Music)
repeat N times:
  07 23 45 67 89 01 80 00   every 50 ms for 250 ms (on)
  07 23 45 67 89 01 00 00   every 50 ms for 250 ms (off)
07 FF FF <saved mode> <bright> <speed> 00 <dir>
```

Verified with a burst: N clear dark gaps (brightness ~34 → ~8), then the saved mode is back.

## The indicator bar (between Esc and F1)

- White. Fn + Left Shift cycles its effect (seen on camera: off → breathing/steady → …).
  `evidence/indicator-fn-lshift.jpg` shows it switching on during a press.
- Stays exactly as set through Light off (mode 20), brightness 0 and Music level 0: it is not part of the backlight.
- Pressing Fn + Left Shift sends nothing to the PC (no input report on the vendor collections col01/col03).
- No firmware command for it (see the dispatcher above). So the PC can neither set nor read it.

Separate from it, the small LED on the left edge next to Caps Lock is the Caps Lock indicator: white when Caps
Lock is on, follows only the host's Caps Lock state. Writing the LED output report to the keyboard collection is
blocked by Windows (`ERROR_INVALID_FUNCTION`). `IOCTL_KEYBOARD_SET_INDICATORS` from a normal user returns success
but changes nothing.

## Minimal repro (Python, no dependencies)

```python
import ctypes as C, time, threading
from ctypes import wintypes as W

hid = C.WinDLL("hid"); sa = C.WinDLL("setupapi"); k32 = C.WinDLL("kernel32", use_last_error=True)

class GUID(C.Structure): _fields_ = [("a", C.c_uint32), ("b", C.c_uint16), ("c", C.c_uint16), ("d", C.c_ubyte * 8)]
class IFD(C.Structure): _fields_ = [("cb", W.DWORD), ("g", GUID), ("f", W.DWORD), ("r", C.c_void_p)]
sa.SetupDiGetClassDevsW.restype = C.c_void_p
sa.SetupDiGetClassDevsW.argtypes = [C.POINTER(GUID), C.c_wchar_p, C.c_void_p, W.DWORD]
sa.SetupDiEnumDeviceInterfaces.argtypes = [C.c_void_p, C.c_void_p, C.POINTER(GUID), W.DWORD, C.POINTER(IFD)]
sa.SetupDiGetDeviceInterfaceDetailW.argtypes = [C.c_void_p, C.POINTER(IFD), C.c_void_p, W.DWORD, C.c_void_p, C.c_void_p]
k32.CreateFileW.restype = C.c_void_p
k32.CreateFileW.argtypes = [C.c_wchar_p, W.DWORD, W.DWORD, C.c_void_p, W.DWORD, W.DWORD, C.c_void_p]
hid.HidD_SetFeature.argtypes = [C.c_void_p, C.c_void_p, C.c_ulong]

def open_vendor():
    g = GUID(); hid.HidD_GetHidGuid(C.byref(g))
    devs = sa.SetupDiGetClassDevsW(C.byref(g), None, None, 0x12)
    i = 0
    while True:
        d = IFD(); d.cb = C.sizeof(d)
        if not sa.SetupDiEnumDeviceInterfaces(devs, None, C.byref(g), i, C.byref(d)): return None
        i += 1
        buf = C.create_string_buffer(2048); C.cast(buf, C.POINTER(W.DWORD))[0] = 8
        if sa.SetupDiGetDeviceInterfaceDetailW(devs, C.byref(d), buf, 2048, None, None):
            path = C.wstring_at(C.addressof(buf) + 4)
            if "vid_1a2c&pid_9407&mi_01&col07" in path.lower():
                return k32.CreateFileW(path, 0xC0000000, 3, None, 3, 0, None)

h = open_vendor()

def send(*b):
    buf = C.create_string_buffer(bytes(b), 8)
    for _ in range(5):
        if hid.HidD_SetFeature(h, buf, 8): return True
        time.sleep(0.02)
    return False

def mode(m, bright=4, speed=3, slot=0, direction=0):
    send(7, 0xFF, 0xFF, m, bright, speed, slot, direction)

def freeze(m, period, seconds, speed=4, restore=(0, 4, 3, 0, 0)):
    """Hold the first frame(s) of mode m by restarting it every `period` s."""
    end = time.time() + seconds
    while time.time() < end:
        mode(m, 4, speed); time.sleep(period)
    mode(*restore)

def blink(n, restore=(0, 4, 3, 0, 0)):
    """Flash the whole backlight n times, then restore (mode, bright, speed, slot, dir)."""
    mode(21)
    for _ in range(n):
        for level in (0x80, 0x00):
            stop = time.time() + 0.25
            while time.time() < stop:
                send(7, 0x23, 0x45, 0x67, 0x89, 0x01, level, 0); time.sleep(0.05)
    mode(*restore)

def hold(m, seconds, period=0.024, restore=(0, 4, 3, 0, 0)):
    """Flicker-free freeze: restart mode m on an even 24 ms schedule."""
    t0 = time.perf_counter(); k = 0
    while time.perf_counter() - t0 < seconds:
        mode(m, 4, 4); k += 1
        d = t0 + k * period - time.perf_counter()
        if d > 0: time.sleep(d)
    mode(*restore)

hold(15, 3)           # Esc only (steady)
hold(18, 3)           # Esc + F1 (steady)
hold(17, 3)           # Esc, dim (steady)
freeze(17, 0.10, 3)   # bigger corner shape, but it flickers
blink(3)
```

## How the tests were watched

The phone from the `light` project (Termux sshd on port 8022, key `~/.ssh/phone_key`) runs BLE Bridge, which can
take photos: `ssh -L 18099:127.0.0.1:8099`, then `GET /photo?w=1600&wb=daylight&ev=-1&settle_ms=250` (≈2.4 s a
shot) or `GET /burst?w=320&ms=6000` (30 fps, frame offsets in the `X-Shot` header). The camera has to be free:
close the phone's own camera app first.
