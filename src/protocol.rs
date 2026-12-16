//! Corsair "V2W" HID protocol, as used by the Virtuoso wireless dongles.
//!
//! Frames are 64 bytes: `[0x02, endpoint, op, property, ...payload]`. Replies start with
//! `0x01`, unsolicited notifications with `0x03`. Byte layouts come from HeadsetControl
//! (corsair_void_v2w.hpp) and VirtuosoControl (MIT); anything not listed there is not used.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use hidapi::{HidApi, HidDevice};

pub const VENDOR_ID: u16 = 0x1b1c;

pub const EP_RECEIVER: u8 = 0x08;
pub const EP_HEADSET: u8 = 0x09;

const OP_WRITE: u8 = 0x01;
const OP_READ: u8 = 0x02;
const OP_RGB: u8 = 0x06;
const OP_LED_INIT: u8 = 0x0d;

pub mod prop {
    pub const BATTERY: u8 = 0x0f;
    pub const CHARGE: u8 = 0x10;
    pub const MODE: u8 = 0x03;
    pub const FIRMWARE: u8 = 0x12;
    pub const SLEEP_ENABLED: u8 = 0x0d;
    pub const SLEEP_TIMEOUT: u8 = 0x0e;
}

/// (product id, wireless dongle?, model name)
const MODELS: &[(u16, bool, &str)] = &[
    (0x0a3e, true, "Virtuoso SE Wireless"),
    (0x0a3f, true, "Virtuoso RGB Wireless"),
    (0x0a42, true, "Virtuoso Black Wireless"),
    (0x0a46, true, "Virtuoso White Wireless"),
    (0x0a4a, true, "Virtuoso SE v2 Wireless"),
    (0x0a55, true, "Virtuoso XT Wireless"),
    (0x0a63, true, "Virtuoso High-Fidelity"),
    (0x0a64, true, "Virtuoso Pearl Wireless"),
    (0x0a3d, false, "Virtuoso SE (USB cable)"),
    (0x0a41, false, "Virtuoso RGB (USB cable)"),
    (0x0a45, false, "Virtuoso White (USB cable)"),
    (0x0a49, false, "Virtuoso SE v2 (USB cable)"),
    (0x0a54, false, "Virtuoso XT (USB cable)"),
    (0x0a62, false, "Virtuoso Pearl (USB cable)"),
];

pub fn model_name(pid: u16) -> &'static str {
    MODELS.iter().find(|m| m.0 == pid).map_or("Corsair Virtuoso", |m| m.2)
}

pub fn is_wired(pid: u16) -> bool {
    MODELS.iter().any(|m| m.0 == pid && !m.1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Physical mic-mute button went down. Only delivered in software mode.
    MicButton,
    /// Charger plugged or unplugged; value is the headset's own charge flag.
    ChargeChanged(bool),
    /// Battery level pushed by the headset, in percent.
    BatteryChanged(u8),
}

pub struct Link {
    dev: HidDevice,
    pub pid: u16,
    software_mode: bool,
    pending: Vec<Event>,
}

impl Link {
    /// Tries interface 4 then 3 (dongle) then 0 (cable); some receivers expose both 3 and 4 but
    /// only one answers, so each candidate is probed with a read before being accepted.
    pub fn open() -> Result<Link> {
        let api = HidApi::new().context("hidapi init")?;
        let mut candidates: Vec<_> = api
            .device_list()
            .filter(|d| d.vendor_id() == VENDOR_ID && MODELS.iter().any(|m| m.0 == d.product_id()))
            .collect();
        candidates.sort_by_key(|d| match d.interface_number() {
            4 => 0,
            3 => 1,
            _ => 2,
        });
        if candidates.is_empty() {
            bail!("no Corsair Virtuoso device found");
        }
        let mut last_err = None;
        for info in candidates {
            let dev = match info.open_device(&api) {
                Ok(d) => d,
                Err(e) => {
                    last_err = Some(anyhow::Error::from(e).context(format!(
                        "open {} (is the udev rule installed?)",
                        info.path().to_string_lossy()
                    )));
                    continue;
                }
            };
            dev.set_blocking_mode(false).ok();
            let mut link = Link { dev, pid: info.product_id(), software_mode: false, pending: vec![] };
            if is_wired(link.pid) || link.probe() {
                return Ok(link);
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("no interface answered the probe")))
    }

    fn probe(&mut self) -> bool {
        self.send(EP_RECEIVER, OP_READ, &[0x13]).is_ok() && self.wait_reply(Duration::from_millis(300)).is_some()
    }

    fn send(&self, ep: u8, op: u8, payload: &[u8]) -> Result<()> {
        let mut buf = [0u8; 65];
        buf[1] = 0x02;
        buf[2] = ep;
        buf[3] = op;
        buf[4..4 + payload.len()].copy_from_slice(payload);
        self.dev.write(&buf).context("hid write")?;
        std::thread::sleep(Duration::from_millis(3));
        Ok(())
    }

    fn read_frame(&self) -> Result<Option<[u8; 64]>> {
        let mut buf = [0u8; 64];
        let n = self.dev.read(&mut buf).context("hid read")?;
        Ok((n > 0).then_some(buf))
    }

    fn classify(&mut self, f: &[u8; 64]) -> Option<Event> {
        match (f[0], f[1], f[2]) {
            (0x03, 0x01, 0x02) if f[3] != 0 => Some(Event::MicButton),
            (0x03, 0x01, 0x01) => {
                let raw = u16::from_le_bytes([f[5], f[6]]);
                match f[3] {
                    prop::CHARGE if matches!(raw, 1 | 2) => Some(Event::ChargeChanged(raw == 1)),
                    prop::BATTERY if (1..=1000).contains(&raw) => Some(Event::BatteryChanged((raw / 10) as u8)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn wait_reply(&mut self, timeout: Duration) -> Option<[u8; 64]> {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            match self.read_frame() {
                Ok(Some(f)) if f[0] == 0x01 => return Some(f),
                Ok(Some(f)) => {
                    if let Some(ev) = self.classify(&f) {
                        self.pending.push(ev);
                    }
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => return None,
            }
        }
        None
    }

    fn drain(&mut self) {
        for _ in 0..32 {
            match self.read_frame() {
                Ok(Some(f)) => {
                    if let Some(ev) = self.classify(&f) {
                        self.pending.push(ev);
                    }
                }
                _ => break,
            }
        }
    }

    /// Full reply frame for a property read, header included (status is byte 3).
    pub fn read_raw(&mut self, ep: u8, prop: u8) -> Option<[u8; 64]> {
        self.drain();
        self.send(ep, OP_READ, &[prop]).ok()?;
        self.wait_reply(Duration::from_millis(250))
    }

    /// Reads a property; returns the raw reply bytes after the 4-byte header.
    /// The first reply after idle is often stale, so one retry round is made on mismatch.
    pub fn read_prop(&mut self, ep: u8, prop: u8) -> Option<[u8; 60]> {
        for _ in 0..3 {
            self.drain();
            self.send(ep, OP_READ, &[prop]).ok()?;
            if let Some(f) = self.wait_reply(Duration::from_millis(400)) {
                let mut out = [0u8; 60];
                out.copy_from_slice(&f[4..]);
                return Some(out);
            }
        }
        None
    }

    pub fn write_prop(&self, ep: u8, prop: u8, value: &[u8]) -> Result<()> {
        let mut payload = vec![prop, 0x00];
        payload.extend_from_slice(value);
        self.send(ep, OP_WRITE, &payload)
    }

    /// Battery in percent; `None` when the headset is off (the dongle still answers, with junk).
    pub fn battery(&mut self) -> Option<u8> {
        let mut last = None;
        for _ in 0..3 {
            let r = self.read_prop(EP_HEADSET, prop::BATTERY)?;
            let raw = u16::from_le_bytes([r[0], r[1]]);
            if (1..=1000).contains(&raw) {
                last = Some((raw / 10) as u8);
            }
        }
        last
    }

    pub fn charging(&mut self) -> Option<bool> {
        for _ in 0..3 {
            let r = self.read_prop(EP_HEADSET, prop::CHARGE)?;
            match u16::from_le_bytes([r[0], r[1]]) {
                1 => return Some(true),
                2 => return Some(false),
                _ => {}
            }
        }
        None
    }

    pub fn sleep_timer(&mut self) -> Option<Option<u32>> {
        let en = self.read_prop(EP_HEADSET, prop::SLEEP_ENABLED)?[0] != 0;
        let t = self.read_prop(EP_HEADSET, prop::SLEEP_TIMEOUT)?;
        let ms = u32::from_le_bytes([t[0], t[1], t[2], t[3]]);
        Some(en.then_some(ms / 60_000))
    }

    pub fn set_sleep_timer(&mut self, minutes: u32) -> Result<()> {
        self.enter_software_mode()?;
        self.write_prop(EP_HEADSET, prop::SLEEP_ENABLED, &[(minutes > 0) as u8])?;
        if minutes > 0 {
            self.write_prop(EP_HEADSET, prop::SLEEP_TIMEOUT, &(minutes * 60_000).to_le_bytes())?;
        }
        Ok(())
    }

    /// Heartbeat is just a firmware-version read; the firmware drops host-driven LED state
    /// if it does not see one roughly every 20 s.
    pub fn heartbeat(&mut self) {
        self.send(EP_HEADSET, OP_READ, &[prop::FIRMWARE]).ok();
    }

    pub fn software_mode(&self) -> bool {
        self.software_mode
    }

    /// In software mode the firmware stops handling the mic-mute button itself and forwards it
    /// to the host instead. The dongle is deliberately left in hardware mode: switching it too
    /// turns its status LED off.
    pub fn enter_software_mode(&mut self) -> Result<()> {
        if self.software_mode {
            return Ok(());
        }
        self.send(EP_RECEIVER, OP_READ, &[prop::FIRMWARE])?;
        self.write_prop(EP_HEADSET, prop::MODE, &[0x02])?;
        std::thread::sleep(Duration::from_millis(50));
        self.drain();
        self.heartbeat();
        self.software_mode = true;
        Ok(())
    }

    /// Software mode survives closing the handle and even replugging the app, so this must run
    /// on exit or the physical mute button stays dead until the headset is power-cycled.
    pub fn leave_software_mode(&mut self) {
        self.write_prop(EP_RECEIVER, prop::MODE, &[0x01]).ok();
        std::thread::sleep(Duration::from_millis(50));
        self.write_prop(EP_HEADSET, prop::MODE, &[0x01]).ok();
        std::thread::sleep(Duration::from_millis(50));
        self.software_mode = false;
    }

    /// Zones are `[logo, battery, mic]`; each is an `[r, g, b]` triple already scaled for
    /// brightness.
    pub fn set_leds(&mut self, zones: [[u8; 3]; 3]) -> Result<()> {
        self.enter_software_mode()?;
        self.send(EP_HEADSET, OP_LED_INIT, &[0x00, 0x01])?;
        let mut payload = [0u8; 14];
        payload[1] = 0x09;
        for (i, z) in zones.iter().enumerate() {
            payload[5 + i] = z[0];
            payload[8 + i] = z[1];
            payload[11 + i] = z[2];
        }
        self.send(EP_HEADSET, OP_RGB, &payload)
    }

    pub fn poll_events(&mut self) -> Result<Vec<Event>> {
        for _ in 0..32 {
            match self.read_frame()? {
                Some(f) => {
                    if let Some(ev) = self.classify(&f) {
                        self.pending.push(ev);
                    }
                }
                None => break,
            }
        }
        Ok(std::mem::take(&mut self.pending))
    }
}
