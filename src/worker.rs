//! Owns the HID link and the sound-server handles. Runs on its own thread and talks to the GTK
//! side through two channels, so a slow `wpctl` or a stalled HID read never blocks the UI.

use std::process::Command;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::audio::{self, Equalizer, Nodes};
use crate::config::Config;
use crate::protocol::{self, Event, Link};

#[derive(Clone, PartialEq, Default, Debug, Serialize)]
pub struct State {
    pub dongle: bool,
    pub wired: bool,
    pub model: String,
    pub headset_on: bool,
    pub battery: Option<u8>,
    pub charging: Option<bool>,
    /// Minutes; `Some(0)` means the sleep timer is disabled.
    pub sleep_minutes: Option<u32>,
    pub firmware_dongle: Option<String>,
    pub firmware_headset: Option<String>,
    pub volume: Option<u8>,
    pub mic_muted: Option<bool>,
    pub sidetone: Option<(bool, u8)>,
    pub eq_active: bool,
    pub software_mode: bool,
    pub error: Option<String>,
}

pub enum Cmd {
    Refresh,
    Config(Box<Config>),
    SetVolume(u8),
    /// `None` toggles.
    SetMicMute(Option<bool>),
    SetSleep(u32),
    Quit,
}

/// Property 0x13 reads as three bytes, least significant first; rendered `major.minor.patch`.
/// That layout is inferred from the values (0.17.149), not documented anywhere.
fn version(raw: &[u8]) -> String {
    format!("{}.{}.{}", raw[0], raw[1], raw[2])
}

pub struct Worker {
    cfg: Config,
    link: Option<Link>,
    state: State,
    nodes: Nodes,
    eq: Equalizer,
    tx: Sender<State>,
    rx: Receiver<Cmd>,
    last_open_try: Instant,
    last_poll: Instant,
    last_beat: Instant,
    last_audio: Instant,
    low_notified: bool,
    published: Option<State>,
}

impl Worker {
    pub fn run(cfg: Config, tx: Sender<State>, rx: Receiver<Cmd>) {
        let long_ago = Instant::now() - Duration::from_secs(3600);
        let mut w = Worker {
            cfg,
            link: None,
            state: State::default(),
            nodes: Nodes { sink: None, source: None },
            eq: Equalizer::default(),
            tx,
            rx,
            last_open_try: long_ago,
            last_poll: long_ago,
            last_beat: long_ago,
            last_audio: long_ago,
            low_notified: false,
            published: None,
        };
        w.main_loop();
        if let Some(l) = w.link.as_mut()
            && l.software_mode() {
                l.leave_software_mode();
            }
        w.eq.stop();
    }

    fn main_loop(&mut self) {
        loop {
            match self.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(c) => self.handle(c),
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.tick();
            self.publish();
        }
    }

    fn publish(&mut self) {
        self.state.eq_active = self.eq.active();
        if self.published.as_ref() != Some(&self.state) {
            self.published = Some(self.state.clone());
            self.tx.send(self.state.clone()).ok();
        }
    }

    fn drop_link(&mut self, why: &str) {
        self.link = None;
        let s = &mut self.state;
        s.dongle = false;
        s.headset_on = false;
        s.battery = None;
        s.charging = None;
        s.software_mode = false;
        s.error = Some(why.to_string());
    }

    fn tick(&mut self) {
        if self.link.is_none() {
            if self.last_open_try.elapsed() >= Duration::from_secs(3) {
                self.last_open_try = Instant::now();
                self.try_open();
            }
        } else {
            self.poll_events();
        }
        if self.link.is_some() && self.last_poll.elapsed() >= Duration::from_secs(self.cfg.poll_secs.max(2)) {
            self.last_poll = Instant::now();
            self.poll_device();
        }
        if self.last_beat.elapsed() >= Duration::from_secs(15) {
            self.last_beat = Instant::now();
            if let Some(l) = self.link.as_mut().filter(|l| l.software_mode()) {
                l.heartbeat();
                self.apply_leds();
            }
        }
        if self.last_audio.elapsed() >= Duration::from_millis(1500) {
            self.last_audio = Instant::now();
            self.poll_audio();
        }
    }

    fn try_open(&mut self) {
        match Link::open() {
            Ok(mut l) => {
                self.state.dongle = true;
                self.state.wired = protocol::is_wired(l.pid);
                self.state.model = protocol::model_name(l.pid).to_string();
                self.state.error = None;
                self.state.firmware_dongle = l.read_prop(protocol::EP_RECEIVER, 0x13).map(|r| version(&r));
                self.link = Some(l);
                self.last_poll = Instant::now() - Duration::from_secs(3600);
                self.apply_config(None);
            }
            Err(e) => {
                self.state.dongle = false;
                self.state.error = Some(format!("{e:#}"));
            }
        }
    }

    fn poll_events(&mut self) {
        let Some(l) = self.link.as_mut() else { return };
        match l.poll_events() {
            Err(_) => self.drop_link("device disconnected"),
            Ok(events) => {
                for ev in events {
                    match ev {
                        Event::MicButton => self.handle(Cmd::SetMicMute(None)),
                        Event::ChargeChanged(c) => self.state.charging = Some(c),
                        Event::BatteryChanged(b) => self.state.battery = Some(b),
                    }
                }
            }
        }
    }

    fn poll_device(&mut self) {
        let Some(l) = self.link.as_mut() else { return };
        let battery = l.battery();
        self.state.headset_on = battery.is_some();
        self.state.battery = battery;
        if battery.is_none() {
            self.state.charging = None;
            self.state.firmware_headset = None;
            return;
        }
        self.state.charging = l.charging();
        self.state.firmware_headset = l.read_prop(protocol::EP_HEADSET, 0x13).map(|r| version(&r));
        self.state.sleep_minutes = l.sleep_timer().map(|s| s.unwrap_or(0));
        self.state.software_mode = l.software_mode();
        self.check_low_battery();
    }

    fn check_low_battery(&mut self) {
        let th = self.cfg.low_battery_notify;
        let (Some(b), false) = (self.state.battery, th == 0) else { return };
        let charging = self.state.charging == Some(true);
        if b <= th && !charging && !self.low_notified {
            self.low_notified = true;
            Command::new("notify-send")
                .args(["-i", "audio-headphones", "Virtuoso", &format!("Headset battery low: {b}%")])
                .status()
                .ok();
        } else if charging || b > th + 5 {
            self.low_notified = false;
        }
    }

    fn poll_audio(&mut self) {
        if self.nodes.sink.is_none() || self.nodes.source.is_none() {
            self.nodes = audio::find_nodes();
        }
        self.state.volume = self.nodes.sink.and_then(audio::get_volume).map(|v| v.0);
        self.state.mic_muted = self.nodes.source.and_then(audio::get_volume).map(|v| v.1);
        if self.nodes.sink.is_some() && self.state.volume.is_none() {
            self.nodes = Nodes { sink: None, source: None };
        }
        self.state.sidetone = audio::get_sidetone();
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Quit => {}
            Cmd::Refresh => {
                self.last_poll = Instant::now() - Duration::from_secs(3600);
                self.last_audio = self.last_poll;
                self.nodes = Nodes { sink: None, source: None };
            }
            Cmd::Config(c) => {
                let old = std::mem::replace(&mut self.cfg, *c);
                self.apply_config(Some(&old));
            }
            Cmd::SetVolume(v) => {
                if let Some(id) = self.nodes.sink {
                    audio::set_volume(id, v);
                    self.state.volume = Some(v);
                }
            }
            Cmd::SetMicMute(m) => {
                if let Some(id) = self.nodes.source {
                    let muted = m.unwrap_or_else(|| !self.state.mic_muted.unwrap_or(false));
                    audio::set_mute(id, muted);
                    self.state.mic_muted = Some(muted);
                    self.apply_leds();
                }
            }
            Cmd::SetSleep(min) => {
                if let Some(l) = self.link.as_mut() {
                    let keep = self.cfg.software_mode;
                    if l.set_sleep_timer(min).is_ok() {
                        self.state.sleep_minutes = Some(min);
                    }
                    if !keep {
                        l.leave_software_mode();
                    }
                    // Reads right after a mode switch return stale values; wait a full interval.
                    self.last_poll = Instant::now();
                }
            }
        }
    }

    /// `old` is `None` on a fresh connection, when everything must be (re)applied.
    fn apply_config(&mut self, old: Option<&Config>) {
        let c = self.cfg.clone();
        if old.is_none_or(|o| o.sidetone != c.sidetone) {
            audio::set_sidetone(c.sidetone.enabled, c.sidetone.level);
            self.state.sidetone = Some((c.sidetone.enabled, c.sidetone.level));
        }
        if old.is_none_or(|o| o.eq != c.eq) {
            self.apply_eq();
        }
        if old.is_none_or(|o| o.software_mode != c.software_mode)
            && let Some(l) = self.link.as_mut() {
                if c.software_mode {
                    l.enter_software_mode().ok();
                } else if l.software_mode() {
                    l.leave_software_mode();
                }
                self.state.software_mode = l.software_mode();
            }
        if old.is_none_or(|o| o.leds != c.leds || o.software_mode != c.software_mode) {
            self.apply_leds();
        }
    }

    fn apply_leds(&mut self) {
        if !self.cfg.software_mode {
            return;
        }
        let frame = self.cfg.leds.frame(self.state.mic_muted.unwrap_or(false));
        if let Some(l) = self.link.as_mut()
            && l.set_leds(frame).is_err() {
                self.drop_link("device disconnected");
            }
    }

    fn apply_eq(&mut self) {
        if self.cfg.eq.enabled {
            if self.eq.set_gains(&self.cfg.eq.gains) {
                return;
            }
            self.nodes = audio::find_nodes();
            if let Some(sink) = self.nodes.sink {
                self.eq.start(&self.cfg.eq.gains, sink);
            }
        } else {
            self.eq.stop();
        }
    }
}
