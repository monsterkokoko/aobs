//! Logitech HID++ 2.0: devices behind a Lightspeed / Unifying / Bolt
//! receiver and wired ones.
//!
//! Requests are 20-byte "long" reports (ID 0x11) on the vendor collection
//! with usage page FF00, usage 2: `11 <device> <feature index>
//! <function << 4 | sw id> <params…>`; the answer echoes the first four
//! bytes, an error is `11 <device> FF <feature index> <fn|sw> <code>`. The
//! root feature (index 0) maps a feature ID to its index on this device.
//! G HUB talks to the same devices: our software ID (0x0B) keeps the
//! answers apart.

use std::cell::Cell;
use std::collections::HashMap;

use super::hid;
use super::{Battery, Device, Dpi, Kind};

pub const VID: u16 = 0x046D;
const SWID: u8 = 0x0B;

/// Receivers (device slots 1..6); anything else answers as index 0xFF.
const RECEIVERS: [u16; 13] = [
    0xC52B, 0xC52F, 0xC531, 0xC532, 0xC534, 0xC539, 0xC53A, 0xC53D, 0xC53F, 0xC541, 0xC545, 0xC547, 0xC54D,
];
const BOLT: u16 = 0xC548;

const F_INFO: u16 = 0x0003;
const F_NAME: u16 = 0x0005;
const F_BATTERY: u16 = 0x1000;
const F_VOLTAGE: u16 = 0x1001;
const F_UNIFIED_BATTERY: u16 = 0x1004;
const F_DPI: u16 = 0x2201;
const F_XDPI: u16 = 0x2202;
const F_RATE: u16 = 0x8060;
const F_XRATE: u16 = 0x8061;
const F_ONBOARD: u16 = 0x8100;

/// 0x8061 rate index → Hz.
const XRATES: [u16; 7] = [125, 250, 500, 1000, 2000, 4000, 8000];

/// The HID++ collections of plugged-in Logitech receivers and devices.
pub fn find(all: &[hid::Info]) -> Vec<&hid::Info> {
    all.iter().filter(|i| i.vid == VID && i.usage_page == 0xFF00 && i.usage == 2 && i.input_len == 20).collect()
}

/// The name of a device that told none.
const BARE_NAME: &str = "Logitech";

/// `name` says nothing of which device it is.
pub fn is_bare_name(name: &str) -> bool {
    name == BARE_NAME
}

pub fn is_receiver(pid: u16) -> bool {
    RECEIVERS.contains(&pid) || pid == BOLT
}

/// One device on a channel (a receiver slot, or the wired device itself).
#[derive(Clone)]
pub struct Slot {
    pub idx: u8,
    feats: HashMap<u16, u8>,
    pub dev: Device,
}

/// A receiver's (or wired device's) HID++ channel.
pub struct Channel {
    io: hid::Stream,
    pub receiver: bool,
    /// Requests that got no answer in time. Their answers may still come
    /// and look like the answer to a later request, so a probe that had
    /// any is not trusted.
    timeouts: Cell<u32>,
}

impl Channel {
    pub fn open(info: &hid::Info) -> Option<Self> {
        hid::Stream::open(&info.path).map(|io| Self { io, receiver: is_receiver(info.pid), timeouts: Cell::new(0) })
    }

    /// Device indices to look for on this channel.
    pub fn indices(&self) -> Vec<u8> {
        if self.receiver {
            (1..=6).collect()
        } else {
            vec![0xFF]
        }
    }

    /// One request; the answer's parameters (16 bytes) or None (no answer,
    /// error, asleep).
    fn req(&self, idx: u8, feat: u8, func: u8, params: &[u8], ms: u32) -> Option<[u8; 16]> {
        let mut pkt = [0u8; 20];
        pkt[0] = 0x11;
        pkt[1] = idx;
        pkt[2] = feat;
        pkt[3] = (func << 4) | SWID;
        pkt[4..4 + params.len().min(16)].copy_from_slice(&params[..params.len().min(16)]);
        // Late answers to earlier requests carry the same header: drop them.
        let mut buf = [0u8; 20];
        for _ in 0..64 {
            if self.io.read(&mut buf, 0).is_none() {
                break;
            }
        }
        if !self.io.write(&pkt, 300) {
            return None;
        }
        let end = std::time::Instant::now() + std::time::Duration::from_millis(ms as u64);
        loop {
            let left = end.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
            let got = if left == 0 { None } else { self.io.read(&mut buf, left) };
            let Some(n) = got else {
                self.timeouts.set(self.timeouts.get() + 1);
                return None;
            };
            if n < 20 || buf[0] != 0x11 || buf[1] != idx {
                continue;
            }
            if buf[2] == feat && buf[3] == pkt[3] {
                let mut out = [0u8; 16];
                out.copy_from_slice(&buf[4..20]);
                return Some(out);
            }
            if buf[2] == 0xFF && buf[3] == feat && buf[4] == pkt[3] {
                return None;
            }
        }
    }

    /// Is a device answering at `idx` (HID++ 2.0 ping)?
    pub fn ping(&self, idx: u8) -> bool {
        self.ping_within(idx, 350)
    }

    fn ping_within(&self, idx: u8, ms: u32) -> bool {
        self.req(idx, 0, 1, &[0, 0, 0x5A], ms).is_some()
    }

    /// The index of feature `id`: `Some(None)` when the device has none,
    /// `None` when it didn't answer (busy, signal lost).
    fn feature(&self, idx: u8, id: u16) -> Option<Option<u8>> {
        let r = self.req(idx, 0, 0, &[(id >> 8) as u8, id as u8], 400)?;
        Some((r[0] != 0).then_some(r[0]))
    }

    /// Learn what the device at `idx` is and what it can do.
    /// None while it can't be read whole (asleep, waking up, busy with
    /// G HUB): a half-read device would show up as a nameless one.
    /// `ping_ms`: how long to wait for the first answer.
    pub fn probe(&self, idx: u8, receiver_pid: u16, ping_ms: u32) -> Option<Slot> {
        if !self.ping_within(idx, ping_ms) {
            return None;
        }
        self.timeouts.set(0);
        let mut feats = HashMap::new();
        for id in [F_INFO, F_NAME, F_BATTERY, F_VOLTAGE, F_UNIFIED_BATTERY, F_DPI, F_XDPI, F_RATE, F_XRATE, F_ONBOARD] {
            // A lookup that got no answer: the list (and the name) would
            // come out short, a "Logitech" with nothing — not trusted.
            if let Some(i) = self.feature(idx, id)? {
                feats.insert(id, i);
            }
        }
        let mut name = String::new();
        let mut kind = Kind::Other;
        if let Some(&fi) = feats.get(&F_NAME) {
            if let Some(r) = self.req(idx, fi, 0, &[], 400) {
                let len = r[0] as usize;
                let mut bytes = Vec::new();
                while bytes.len() < len {
                    let Some(r) = self.req(idx, fi, 1, &[bytes.len() as u8], 400) else { break };
                    let take = (len - bytes.len()).min(16);
                    bytes.extend_from_slice(&r[..take]);
                }
                name = String::from_utf8_lossy(&bytes).trim_matches(char::from(0)).trim().to_string();
            }
            let r = self.req(idx, fi, 2, &[], 400)?;
            kind = match r[0] {
                0 | 2 => Kind::Keyboard,
                3..=5 => Kind::Mouse,
                8 => Kind::Headset,
                _ => Kind::Other,
            };
        }
        if feats.contains_key(&F_NAME) && name.is_empty() {
            return None;
        }
        if name.is_empty() {
            name = BARE_NAME.into();
        }
        if !name.to_lowercase().starts_with("logitech") && !name.starts_with('G') && !name.starts_with("PRO") {
            name = format!("Logitech {name}");
        }
        // Device info: entities, unit id, transports, model ids, then the
        // extended model (which colour it is).
        let variant = feats.get(&F_INFO).and_then(|&fi| self.req(idx, fi, 0, &[], 400)).map_or(0, |r| r[13]);
        let onboard = feats.contains_key(&F_ONBOARD);
        if self.timeouts.get() > 0 {
            return None;
        }
        let id = format!("logi:{:04x}:{}", receiver_pid, name.to_lowercase());
        let mut slot = Slot { idx, feats, dev: Device { id, name, kind, online: true, variant, ..Default::default() } };
        // Only the profile layout we know how to write (format 7). Just
        // woken up it may not answer yet: the writing checks it again.
        slot.dev.onboard = onboard && self.onboard_info(&slot).is_none_or(|i| i.format == ONBOARD_FORMAT && i.sector_size >= 64);
        self.refresh(&mut slot);
        self.read_settings(&mut slot);
        (self.timeouts.get() == 0).then_some(slot)
    }

    /// Battery (cheap; every minute or so). False: the device stopped answering.
    pub fn refresh(&self, s: &mut Slot) -> bool {
        let idx = s.idx;
        let bat = if let Some(&fi) = s.feats.get(&F_UNIFIED_BATTERY) {
            self.req(idx, fi, 1, &[], 500).map(|r| Battery { pct: r[0].min(100), charging: matches!(r[2], 1 | 2) })
        } else if let Some(&fi) = s.feats.get(&F_BATTERY) {
            self.req(idx, fi, 0, &[], 500).map(|r| Battery { pct: r[0].min(100), charging: matches!(r[2], 1..=3) })
        } else if let Some(&fi) = s.feats.get(&F_VOLTAGE) {
            self.req(idx, fi, 0, &[], 500).map(|r| {
                let mv = u16::from_be_bytes([r[0], r[1]]) as f32;
                // Li-ion, roughly linear between 3.5 and 4.15 V under load.
                let pct = ((mv - 3500.0) / 650.0 * 100.0).clamp(0.0, 100.0) as u8;
                Battery { pct, charging: r[2] & 0x80 != 0 }
            })
        } else {
            return self.ping(idx);
        };
        match bat {
            Some(b) => {
                s.dev.battery = Some(b);
                true
            }
            None => false,
        }
    }

    /// DPI and report rate as the device has them now.
    pub fn read_settings(&self, s: &mut Slot) {
        let idx = s.idx;
        if let Some(&fi) = s.feats.get(&F_XDPI) {
            let now = self.req(idx, fi, 5, &[0], 500).map(|r| u16::from_be_bytes([r[1], r[2]]));
            // The list runs over pages (13 bytes each, a value can straddle two).
            let mut bytes = Vec::new();
            for page in 0..8u8 {
                let Some(r) = self.req(idx, fi, 2, &[0, 0, page], 500) else { break };
                bytes.extend_from_slice(&r[3..16]);
                if bytes.chunks_exact(2).any(|c| c == [0, 0]) {
                    break;
                }
            }
            let (min, max) = dpi_range(&bytes);
            if let Some(now) = now {
                s.dev.dpi = Some(Dpi { now, min, max });
            }
        } else if let Some(&fi) = s.feats.get(&F_DPI) {
            let now = self.req(idx, fi, 2, &[0], 500).map(|r| u16::from_be_bytes([r[1], r[2]]));
            let (min, max) = self.req(idx, fi, 1, &[0], 500).map(|r| dpi_range(&r[1..])).unwrap_or((400, 4000));
            if let Some(now) = now {
                s.dev.dpi = Some(Dpi { now, min, max });
            }
        }
        if let Some(&fi) = s.feats.get(&F_XRATE) {
            if let Some(r) = self.req(idx, fi, 1, &[0], 500) {
                let mask = u16::from_be_bytes([r[0], r[1]]);
                s.dev.rates = XRATES.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0).map(|(_, hz)| *hz).collect();
            }
            if let Some(r) = self.req(idx, fi, 2, &[], 500) {
                s.dev.rate = XRATES.get(r[0] as usize).copied();
            }
        } else if let Some(&fi) = s.feats.get(&F_RATE) {
            if let Some(r) = self.req(idx, fi, 0, &[], 500) {
                // Bit n: an interval of n + 1 ms.
                s.dev.rates = (0..8u16).rev().filter(|n| r[0] & (1 << n) != 0).map(|n| 1000 / (n + 1)).collect();
            }
            if let Some(r) = self.req(idx, fi, 1, &[], 500) {
                s.dev.rate = (r[0] > 0).then(|| 1000 / r[0] as u16);
            }
        }
    }

    pub fn set_dpi(&self, s: &mut Slot, dpi: u16) -> bool {
        let idx = s.idx;
        let [hi, lo] = dpi.to_be_bytes();
        let ok = if let Some(&fi) = s.feats.get(&F_XDPI) {
            // Keep the lift-off distance as it is. The answer: sensor, X,
            // default X, Y, default Y (2 bytes each), lift-off.
            let lod = self.req(idx, fi, 5, &[0], 500).map_or(0, |r| r[9]);
            self.req(idx, fi, 6, &[0, hi, lo, hi, lo, lod], 500).is_some()
        } else if let Some(&fi) = s.feats.get(&F_DPI) {
            self.req(idx, fi, 3, &[0, hi, lo], 500).is_some()
        } else {
            false
        };
        if ok {
            if let Some(d) = s.dev.dpi.as_mut() {
                d.now = dpi;
            }
        }
        ok
    }

    pub fn set_rate(&self, s: &mut Slot, hz: u16) -> bool {
        let idx = s.idx;
        let ok = if let Some(&fi) = s.feats.get(&F_XRATE) {
            match XRATES.iter().position(|&r| r == hz) {
                Some(i) => self.req(idx, fi, 3, &[i as u8], 500).is_some(),
                None => false,
            }
        } else if let Some(&fi) = s.feats.get(&F_RATE) {
            self.req(idx, fi, 2, &[(1000 / hz.max(125)) as u8], 500).is_some()
        } else {
            false
        };
        if ok {
            s.dev.rate = Some(hz);
        }
        ok
    }
}

/// The onboard memory (feature 0x8100): what it is, and a sector's bytes.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)] // the dump prints them all
pub struct OnboardInfo {
    pub memory: u8,
    pub format: u8,
    pub profiles: u8,
    pub buttons: u8,
    pub sectors: u8,
    pub sector_size: u16,
    /// 1 onboard (the mouse runs its saved profile), 2 host (software sets it).
    pub mode: u8,
    /// The profile it runs now (1-based; 0 none).
    pub current: u8,
}

impl Channel {
    pub fn onboard_info(&self, s: &Slot) -> Option<OnboardInfo> {
        let fi = *s.feats.get(&F_ONBOARD)?;
        let r = self.req(s.idx, fi, 0, &[], 500)?;
        let mode = self.req(s.idx, fi, 2, &[], 500).map_or(0, |m| m[0]);
        let current = self.req(s.idx, fi, 4, &[], 500).map_or(0, |c| c[1]);
        Some(OnboardInfo {
            memory: r[0],
            format: r[1],
            profiles: r[3],
            buttons: r[5],
            sectors: r[6],
            sector_size: u16::from_be_bytes([r[7], r[8]]),
            mode,
            current,
        })
    }

    /// A whole sector (`size` bytes), read 16 at a time.
    pub fn onboard_read(&self, s: &Slot, sector: u16, size: u16) -> Option<Vec<u8>> {
        let fi = *s.feats.get(&F_ONBOARD)?;
        let mut out = Vec::with_capacity(size as usize);
        while out.len() < size as usize {
            // Reads never run past the end: the last one starts earlier.
            let off = (out.len() as u16).min(size.saturating_sub(16));
            let [sh, sl] = sector.to_be_bytes();
            let [oh, ol] = off.to_be_bytes();
            let r = self.req(s.idx, fi, 5, &[sh, sl, oh, ol], 600)?;
            let skip = out.len() - off as usize;
            out.extend_from_slice(&r[skip..]);
        }
        out.truncate(size as usize);
        Some(out)
    }
}

impl Channel {
    /// Write a whole sector; its last two bytes become the CRC.
    pub fn onboard_write(&self, s: &Slot, sector: u16, data: &[u8]) -> bool {
        let Some(&fi) = s.feats.get(&F_ONBOARD) else { return false };
        let n = data.len();
        // A whole sector or nothing.
        if !(32..=4096).contains(&n) {
            return false;
        }
        let mut d = data.to_vec();
        let crc = crc16(&d[..n - 2]);
        d[n - 2..].copy_from_slice(&crc.to_be_bytes());
        let [sh, sl] = sector.to_be_bytes();
        let [ch, cl] = (n as u16).to_be_bytes();
        if self.req(s.idx, fi, 6, &[sh, sl, 0, 0, ch, cl], 800).is_none() {
            return false;
        }
        for chunk in d.chunks(16) {
            let mut p = [0xFFu8; 16];
            p[..chunk.len()].copy_from_slice(chunk);
            if self.req(s.idx, fi, 7, &p, 800).is_none() {
                return false;
            }
        }
        self.req(s.idx, fi, 8, &[], 1500).is_some()
    }

    /// 1: the mouse runs its saved profile; 2: software sets it.
    pub fn set_onboard_mode(&self, s: &Slot, mode: u8) -> bool {
        let Some(&fi) = s.feats.get(&F_ONBOARD) else { return false };
        self.req(s.idx, fi, 1, &[mode], 600).is_some()
    }

    /// Run saved profile `n` (1-based).
    pub fn set_onboard_profile(&self, s: &Slot, n: u8) -> bool {
        let Some(&fi) = s.feats.get(&F_ONBOARD) else { return false };
        self.req(s.idx, fi, 3, &[0, n], 600).is_some()
    }

    /// The DPI level (0-based) the onboard profile runs now.
    pub fn onboard_dpi_index(&self, s: &Slot) -> Option<u8> {
        let fi = *s.feats.get(&F_ONBOARD)?;
        self.req(s.idx, fi, 0xB, &[], 600).map(|r| r[0])
    }
}

/// The onboard profile layout `onboard_profile` writes (PRO X 2: format 7,
/// 255-byte sectors). Byte 0: report rate as an index into `XRATES`; from
/// byte 4, five DPI levels of 5 bytes (X, Y little-endian, lift-off); the
/// mouse starts on the first. Checked on the mouse itself: it ran 200 DPI
/// at 250 Hz from such a sector.
const ONBOARD_FORMAT: u8 = 7;

/// `old` (a saved profile sector) with the mouse starting at `dpi`, the
/// other `levels` after it, and report rate `hz`. Everything else, the CRC
/// included, stays (`Channel::onboard_write` sets the CRC).
pub fn onboard_profile(old: &[u8], dpi: u16, levels: &[u16], hz: Option<u16>) -> Vec<u8> {
    let mut b = old.to_vec();
    if b.len() < 32 {
        return b;
    }
    if let Some(i) = hz.and_then(|hz| XRATES.iter().position(|&r| r == hz)) {
        b[0] = i as u8;
    }
    let mut v = vec![dpi];
    v.extend(levels.iter().copied().filter(|&l| l != dpi));
    // Five slots; spare ones repeat the starting DPI (no DPI button
    // on the mouse cycles through them).
    v.resize(5, dpi);
    for (i, d) in v.into_iter().take(5).enumerate() {
        let o = 4 + i * 5;
        b[o..o + 2].copy_from_slice(&d.to_le_bytes());
        b[o + 2..o + 4].copy_from_slice(&d.to_le_bytes());
    }
    b
}

impl Channel {
    /// Save DPI and rate into the profile the mouse runs from its own
    /// memory. Ok(true): written; Ok(false): it already had them; Err: no
    /// such memory, or it looks unlike what we know (left alone).
    /// `profile`: the saved profile to change (1-based); None: the one it
    /// runs now.
    pub fn store_profile(&self, s: &Slot, profile: Option<u8>, dpi: u16, levels: &[u16], hz: Option<u16>) -> Result<bool, ()> {
        let info = self.onboard_info(s).ok_or(())?;
        if info.format != ONBOARD_FORMAT {
            return Err(());
        }
        let size = info.sector_size;
        let valid = |b: &[u8]| b.len() > 2 && crc16(&b[..b.len() - 2]) == u16::from_be_bytes([b[b.len() - 2], b[b.len() - 1]]);
        // The directory: 4 bytes per profile (sector, enabled, -).
        let dir = self.onboard_read(s, 0, size).ok_or(())?;
        if !valid(&dir) {
            return Err(());
        }
        let n = match profile {
            Some(n) if n > 0 => n as usize,
            _ if info.mode == 1 && info.current > 0 => info.current as usize,
            _ => 1,
        };
        let e = dir.get((n - 1) * 4..n * 4).ok_or(())?;
        let sector = u16::from_be_bytes([e[0], e[1]]);
        if e[2] != 1 || sector == 0 || sector == 0xFFFF {
            return Err(());
        }
        let old = self.onboard_read(s, sector, size).ok_or(())?;
        if !valid(&old) {
            return Err(());
        }
        let new = onboard_profile(&old, dpi, levels, hz);
        if new == old {
            return Ok(false);
        }
        if self.onboard_write(s, sector, &new) {
            Ok(true)
        } else {
            Err(())
        }
    }
}

/// CRC-16/CCITT (0xFFFF start): onboard sectors end with it.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

/// Lowest and highest DPI from a HID++ DPI list: plain values, `0xE000 |
/// step` between two values meaning a range, 0 ends it.
fn dpi_range(b: &[u8]) -> (u16, u16) {
    let mut vals = Vec::new();
    for c in b.chunks_exact(2) {
        let v = u16::from_be_bytes([c[0], c[1]]);
        if v == 0 {
            break;
        }
        if v >> 13 != 0b111 {
            vals.push(v);
        }
    }
    match (vals.iter().min(), vals.iter().max()) {
        (Some(&a), Some(&b)) if a >= 50 && b > a => (a, b),
        _ => (100, 8000),
    }
}

#[cfg(test)]
mod onboard_tests {
    use super::*;

    /// Sector 1 of a PRO X 2 as it came: 1000 Hz, 800 / 1200 / 1600 / 2400 / 3200.
    fn sector() -> Vec<u8> {
        let hex = "03 03 00 00 20 03 20 03 02 b0 04 b0 04 02 40 06 40 06 02 60 09 60 09 02 80 0c 80 0c 02 00 00 00 \
                   00 ff 00 ff ff ff ff ff ff ff ff ff 3c 00 2c 01 80 01 00 01 80 01 00 02 80 01 00 04 80 01 00 08 \
                   80 01 00 10";
        let mut b: Vec<u8> = hex.split_whitespace().filter(|h| *h != "\\").map(|h| u8::from_str_radix(h, 16).unwrap()).collect();
        b.resize(0xd0, 0xff);
        let tail = "03 00 00 00 00 00 1f 40 00 00 00 03 00 00 00 00 00 1f 40 00 00 00 03 00 00 00 00 00 1f 40 32 00 \
                    00 03 00 00 00 00 00 1f 40 32 00 00 03 84 db";
        b.extend(tail.split_whitespace().filter(|h| *h != "\\").map(|h| u8::from_str_radix(h, 16).unwrap()));
        b
    }

    #[test]
    fn crc_matches_the_mouse() {
        let b = sector();
        assert_eq!(b.len(), 255);
        assert_eq!(crc16(&b[..253]), u16::from_be_bytes([b[253], b[254]]));
    }

    #[test]
    fn profile_bytes() {
        let old = sector();
        assert_eq!(onboard_profile(&old, 800, &[800, 1200, 1600, 2400, 3200], Some(1000)), old, "nothing to change");
        let new = onboard_profile(&old, 1600, &[400, 1600, 3200], Some(250));
        assert_eq!(new[0], 1, "250 Hz");
        let dpi = |i: usize| u16::from_le_bytes([new[4 + i * 5], new[5 + i * 5]]);
        assert_eq!((0..5).map(dpi).collect::<Vec<_>>(), vec![1600, 400, 3200, 1600, 1600]);
        // Y follows X, lift-off and the rest stay.
        assert_eq!(u16::from_le_bytes([new[6], new[7]]), 1600);
        assert_eq!(new[8], old[8]);
        assert_eq!(new[29..], old[29..]);
    }
}
