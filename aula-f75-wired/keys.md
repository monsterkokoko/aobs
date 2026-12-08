# AULA F75 Wired: key remapping in the keyboard's memory

How the official app (`DeviceDriver.exe` 1.0.3.4, `C:\Program Files\AULA\F75 有线单色光机械键盘`) writes a key
table into the board, read off its disassembly on 2026-12-08. Same transport as the light: `HidD_SetFeature` on
the vendor collection `vid_1a2c&pid_9407&mi_01&col07`, report ID 7.

## What the app sends

`sub_411e30` (command 6 of the app's device queue, "apply keys"). Every buffer is **64 bytes** passed to one
`HidD_SetFeature` call, although the collection's feature report is 8 bytes; each 8-byte slice starts with its own
`07 …` header, so the firmware sees eight 8-byte packets (its control endpoint is 8 bytes). The app waits 32 ms
before every `HidD_SetFeature` (`sub_435fd0`).

```
07 76 54 32 10 00 00 00  + 56 zeros            start
07 99 a0 a1 a2 a3 a4 a5                         data, 8 slices of 6 bytes each:
07 99 a6 a7 a8 a9 aa ab                           a0..a11  source keys
07 99 b0 b1 b2 b3 b4 b5                           b0..b11  what each sends
07 99 b6 b7 b8 b9 ba bb                           then 24 zero bytes
07 99 00 00 00 00 00 00
07 99 00 00 00 00 00 00
07 99 00 00 00 00 00 00
07 99 00 00 00 00 00 00
07 fe dc ba 00 00 00 00  + 56 zeros            end (commit)
```

The firmware's dispatcher has exactly these three (`76 54 32 10`, `99`, `FE DC BA`, see `lighting.md`).
Unused slots are 0. An all-zero table clears every remap. The app never reads the table back (the board can't
report it).

**At most 12 remaps**: the two arrays are 12 bytes apart in the app's buffer, and the app refuses a 13th
(`1033.lan` 363 "Keyboard can only set 12 actions"). Fn can't be remapped (365).

Before this the app also uploads its macro table (`sub_41ca90`: `07 01 23 45 67`, `07 88 …`, `07 AB CD EF`).
aobs doesn't use the board's macros and doesn't send that.

## The bytes

Rows come from the app's SQLite `t_key_macro_data(profile, fn_layer, key_code, layout_value, layout_desc,
macro_type, macro_value, …)`: `a = key_code`, `b = macro_value`, for rows whose `macro_type` is not 0 (default),
3 (macro) or 7.

- **a**: the physical key's HID keyboard usage (`layouts\KB-K102.xml` `code=`): `K` = `0x0E`, Esc = `0x29`,
  left Shift = `0xE1`, Fn = `0xFF` (not allowed).
- **b**, a key: its HID keyboard usage (`0x04`..`0xE7`, modifiers included).
- **b** = `0x01`: disabled ("Disable key": type 1, value 1).
- **b**, a media / launcher key (the icon row over the app's key palette, `sub_422590`):

| b | key | b | key |
| --- | --- | --- | --- |
| `E8` | media player | `F0` | mail |
| `E9` | volume down | `F1` | browser home |
| `EA` | volume up | `F2` | calculator |
| `EB` | mute | `F3` | browser back |
| `EC` | stop | `F4` | browser forward |
| `ED` | previous track | `F5` | browser stop |
| `EE` | play / pause | `F6` | browser refresh |
| `EF` | next track | `F7` | browser search |
| | | `F8` | browser favourites |
| | | `F9` | my computer |

Mouse clicks and key combinations aren't in the board's table (the app does those itself).

The table is one per board: the app's profiles just upload theirs again on switching.

## Driver note

The app installs `vhidflt.sys` as a lower filter of `USB\VID_1A2C&PID_9407&MI_00/MI_01`. Its strings show it only
intercepts input reports (its own key-table IOCTLs for "disable Win" etc.); it doesn't touch class requests, so
the 64-byte `SET_REPORT` goes to the board as is.

## Checked on the board, 2026-12-08: the board table does nothing

Caps Lock (`0x39`) → Esc (`0x29`) written as above, both as one 64-byte report and as eight 8-byte reports: every
`HidD_SetFeature` returns TRUE, but a low-level hook still sees Caps Lock (`vk 0x14`, scan `0x3A`) on physical
presses. The firmware takes the packets and ignores the table.

The official app doesn't use it for this board either. With a logging `hid.dll` next to a copy of the app
(`HidD_SetFeature` resolved by `LoadLibraryA("hid.dll")` + `GetProcAddress`, `sub_436d90`), setting Caps → Esc in
its key page sends **no** feature report at all (the light page does: `07 FF FF …`). The app saves the row to
`Documents\AULA  F75有线单色光 Files\db\AULA  F75有线单色光_V2_data_v1.db` (`key_code 57, macro_type 2,
macro_value 41`) and hands the table to its own filter driver instead:

- `\\.\vhidflt` (`vhidflt.sys`, KMDF, lower filter of `USB\VID_1A2C&PID_9407&MI_00` and `MI_01`, service running).
- `DeviceIoControl(0x22A000, buf, len)`: the driver copies up to 0x400 bytes into its device context (`+0x34`,
  dispatch at `vhidflt+0x3766`). The app sends 0x100 zero bytes to clear, then (`sub_42acd0`) a list of up to 256
  four-byte entries, one per remapped key: `u16 source usage, 0x07 (usage page: keyboard), 0x02 (flags)`. The
  target isn't in it.
- The app then loops on `DeviceIoControl(0x226044)` (`sub_42a9f0`, 4 bytes out: `u16 usage, u8 page, u8 bit0 =
  pressed`): the driver swallows a listed key and reports it, and the app types the replacement itself through
  the driver's virtual HID device `root\vhidev` ("Virtual HID Device": keyboard, mouse, consumer and system
  collections), writing 64-byte report-ID-5 output reports to it (`sub_41f6b0`).
- The control device is `\\.\vhidflt%d` in the driver; with the app closed none of `vhidflt`, `vhidflt0..9`
  opens (error 2).
- The table outlives the app: closed, it leaves the listed keys swallowed with nobody typing the replacement
  (Caps Lock dead after the 2026-12-08 test). Replugging the board and `pnputil /restart-device` didn't clear it,
  2026-12-09; starting the official app and closing it again did.

So on this board a remap is done by the official app while it runs (the driver only blocks and reports the key,
and gives the app a virtual keyboard to type with). Nothing is kept in the keyboard, and nothing works with the
app closed: the same as aobs' own hook, one level lower.
