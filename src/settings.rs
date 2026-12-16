use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Orientation, gdk};

use crate::config::{self, Config, EQ_BANDS, EQ_PRESETS, Zone};
use crate::shared::{Debounce, Shared};
use crate::worker::{Cmd, State};

fn row(label: &str, w: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = gtk::Box::new(Orientation::Horizontal, 12);
    let l = gtk::Label::new(Some(label));
    l.set_xalign(0.0);
    l.set_size_request(170, -1);
    b.pack_start(&l, false, false, 0);
    b.pack_start(w, true, true, 0);
    b
}

fn page() -> gtk::Box {
    let b = gtk::Box::new(Orientation::Vertical, 10);
    b.set_border_width(16);
    b
}

fn scale(min: f64, max: f64) -> gtk::Scale {
    let s = gtk::Scale::with_range(Orientation::Horizontal, min, max, 1.0);
    s.set_digits(0);
    s.set_hexpand(true);
    s
}

fn rgba(rgb: [u8; 3]) -> gdk::RGBA {
    gdk::RGBA::new(rgb[0] as f64 / 255.0, rgb[1] as f64 / 255.0, rgb[2] as f64 / 255.0, 1.0)
}

fn to_rgb(c: &gdk::RGBA) -> [u8; 3] {
    [c.red(), c.green(), c.blue()].map(|v| (v * 255.0).round() as u8)
}

fn zone_row(page: &gtk::Box, title: &str, z: Zone, shared: &Rc<Shared>, set: fn(&mut Config) -> &mut Zone) {
    let color = gtk::ColorButton::with_rgba(&rgba(z.rgb));
    color.set_use_alpha(false);
    let bright = scale(0.0, 100.0);
    bright.set_value(z.brightness as f64);
    let hb = gtk::Box::new(Orientation::Horizontal, 8);
    hb.pack_start(&color, false, false, 0);
    hb.pack_start(&bright, true, true, 0);
    page.pack_start(&row(title, &hb), false, false, 0);
    let deb = Debounce::default();
    color.connect_color_set({
        let (s, deb) = (shared.clone(), deb.clone());
        move |c| {
            let rgb = to_rgb(&c.rgba());
            let s = s.clone();
            deb.run(150, move || s.modify(|cfg| set(cfg).rgb = rgb));
        }
    });
    bright.connect_value_changed({
        let s = shared.clone();
        move |b| {
            let v = b.value() as u8;
            let s = s.clone();
            deb.run(150, move || s.modify(|cfg| set(cfg).brightness = v));
        }
    });
}

pub struct Settings {
    pub window: gtk::Window,
    busy: Rc<Cell<bool>>,
    shared: Rc<Shared>,
    status: gtk::Label,
    battery_bar: gtk::LevelBar,
    battery_label: gtk::Label,
    info: gtk::Label,
    volume: gtk::Scale,
    mic: gtk::Switch,
    sidetone_on: gtk::Switch,
    sidetone_level: gtk::Scale,
    eq_on: gtk::Switch,
    eq_preset: gtk::ComboBoxText,
    eq_bands: Vec<gtk::Scale>,
    software: gtk::Switch,
    sleep: gtk::ComboBoxText,
}

const SLEEP_CHOICES: [u32; 8] = [0, 5, 10, 15, 30, 45, 60, 90];

impl Settings {
    pub fn new(shared: Rc<Shared>) -> Rc<Settings> {
        let cfg = shared.cfg();
        let busy = Rc::new(Cell::new(false));
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_title("Virtuoso");
        window.set_default_size(560, 460);
        window.connect_delete_event(|w, _| {
            w.hide();
            gtk::Inhibit(true)
        });
        let nb = gtk::Notebook::new();
        window.add(&nb);

        // Status
        let p = page();
        let status = gtk::Label::new(None);
        status.set_xalign(0.0);
        status.set_markup("<big><b>Virtuoso</b></big>");
        let battery_bar = gtk::LevelBar::for_interval(0.0, 100.0);
        battery_bar.set_mode(gtk::LevelBarMode::Continuous);
        battery_bar.add_offset_value("low", 15.0);
        battery_bar.add_offset_value("high", 100.0);
        battery_bar.add_offset_value("full", 100.0);
        let battery_label = gtk::Label::new(None);
        battery_label.set_xalign(0.0);
        let info = gtk::Label::new(None);
        info.set_xalign(0.0);
        info.set_selectable(true);
        p.pack_start(&status, false, false, 0);
        p.pack_start(&battery_bar, false, false, 0);
        p.pack_start(&battery_label, false, false, 0);
        p.pack_start(&info, false, false, 8);
        let refresh = gtk::Button::with_label("Refresh");
        refresh.set_halign(gtk::Align::Start);
        refresh.connect_clicked({
            let s = shared.clone();
            move |_| s.send(Cmd::Refresh)
        });
        p.pack_start(&refresh, false, false, 0);
        nb.append_page(&p, Some(&gtk::Label::new(Some("Status"))));

        // Audio
        let p = page();
        let volume = scale(0.0, 100.0);
        let deb = Debounce::default();
        volume.connect_value_changed({
            let (s, busy) = (shared.clone(), busy.clone());
            move |v| {
                if !busy.get() {
                    let (s, val) = (s.clone(), v.value() as u8);
                    deb.run(80, move || s.send(Cmd::SetVolume(val)));
                }
            }
        });
        p.pack_start(&row("Headset volume", &volume), false, false, 0);

        let mic = gtk::Switch::new();
        mic.set_halign(gtk::Align::Start);
        mic.connect_state_set({
            let (s, busy) = (shared.clone(), busy.clone());
            move |sw, on| {
                if !busy.get() {
                    s.send(Cmd::SetMicMute(Some(!on)));
                }
                sw.set_state(on);
                gtk::Inhibit(true)
            }
        });
        p.pack_start(&row("Microphone live", &mic), false, false, 0);

        let sidetone_on = gtk::Switch::new();
        sidetone_on.set_halign(gtk::Align::Start);
        let sidetone_level = scale(0.0, 100.0);
        sidetone_level.set_value(cfg.sidetone.level as f64);
        sidetone_on.connect_state_set({
            let (s, busy) = (shared.clone(), busy.clone());
            move |sw, on| {
                if !busy.get() {
                    s.modify(|c| c.sidetone.enabled = on);
                }
                sw.set_state(on);
                gtk::Inhibit(true)
            }
        });
        let deb = Debounce::default();
        sidetone_level.connect_value_changed({
            let (s, busy) = (shared.clone(), busy.clone());
            move |l| {
                if !busy.get() {
                    let (s, v) = (s.clone(), l.value() as u8);
                    deb.run(150, move || s.modify(|c| c.sidetone.level = v));
                }
            }
        });
        p.pack_start(&row("Sidetone (hear yourself)", &sidetone_on), false, false, 0);
        p.pack_start(&row("Sidetone level", &sidetone_level), false, false, 0);
        nb.append_page(&p, Some(&gtk::Label::new(Some("Audio"))));

        // Equalizer
        let p = page();
        let eq_on = gtk::Switch::new();
        eq_on.set_halign(gtk::Align::Start);
        let eq_preset = gtk::ComboBoxText::new();
        for (name, _) in EQ_PRESETS {
            eq_preset.append_text(name);
        }
        eq_preset.append_text("Custom");
        p.pack_start(&row("Equalizer", &eq_on), false, false, 0);
        p.pack_start(&row("Preset", &eq_preset), false, false, 0);
        let bands_box = gtk::Box::new(Orientation::Horizontal, 4);
        bands_box.set_homogeneous(true);
        let mut eq_bands = vec![];
        for (i, hz) in EQ_BANDS.iter().enumerate() {
            let col = gtk::Box::new(Orientation::Vertical, 2);
            let s = gtk::Scale::with_range(Orientation::Vertical, -12.0, 12.0, 0.5);
            s.set_inverted(true);
            s.set_has_origin(false);
            s.set_digits(1);
            s.set_value_pos(gtk::PositionType::Top);
            s.set_vexpand(true);
            s.set_value(cfg.eq.gains[i] as f64);
            s.add_mark(0.0, gtk::PositionType::Right, None);
            let label = if *hz >= 1000 { format!("{}k", hz / 1000) } else { hz.to_string() };
            col.pack_start(&s, true, true, 0);
            col.pack_start(&gtk::Label::new(Some(&label)), false, false, 0);
            bands_box.pack_start(&col, true, true, 0);
            eq_bands.push(s);
        }
        p.pack_start(&bands_box, true, true, 0);
        p.pack_start(&gtk::Label::new(Some("Gains in dB per band (Hz). Applied through a PipeWire filter-chain.")), false, false, 0);
        nb.append_page(&p, Some(&gtk::Label::new(Some("Equalizer"))));

        // Lighting
        let p = page();
        let software = gtk::Switch::new();
        software.set_halign(gtk::Align::Start);
        p.pack_start(&row("Custom lighting", &software), false, false, 0);
        let note = gtk::Label::new(Some(
            "Custom lighting puts the headset in software mode: the app, not the firmware, handles the\nmic-mute button and the LEDs. Turning it off (or quitting) hands control back.",
        ));
        note.set_xalign(0.0);
        p.pack_start(&note, false, false, 0);
        zone_row(&p, "Logo", cfg.leds.logo, &shared, |c| &mut c.leds.logo);
        zone_row(&p, "Battery LED", cfg.leds.battery, &shared, |c| &mut c.leds.battery);
        zone_row(&p, "Mic LED (live)", cfg.leds.mic, &shared, |c| &mut c.leds.mic);
        zone_row(&p, "Mic LED (muted)", cfg.leds.mic_muted, &shared, |c| &mut c.leds.mic_muted);
        nb.append_page(&p, Some(&gtk::Label::new(Some("Lighting"))));

        // Power & app
        let p = page();
        let sleep = gtk::ComboBoxText::new();
        for m in SLEEP_CHOICES {
            sleep.append_text(&if m == 0 { "Never".to_string() } else { format!("{m} minutes") });
        }
        sleep.connect_changed({
            let (s, busy) = (shared.clone(), busy.clone());
            move |c| {
                if let (false, Some(i)) = (busy.get(), c.active()) {
                    s.send(Cmd::SetSleep(SLEEP_CHOICES[i as usize]));
                }
            }
        });
        p.pack_start(&row("Power off after idle", &sleep), false, false, 0);

        let low = gtk::SpinButton::with_range(0.0, 50.0, 1.0);
        low.set_value(cfg.low_battery_notify as f64);
        low.connect_value_changed({
            let s = shared.clone();
            move |b| {
                let v = b.value() as u8;
                s.modify(|c| c.low_battery_notify = v);
            }
        });
        p.pack_start(&row("Low battery alert at % (0 = off)", &low), false, false, 0);

        let poll = gtk::SpinButton::with_range(5.0, 300.0, 5.0);
        poll.set_value(cfg.poll_secs as f64);
        poll.connect_value_changed({
            let s = shared.clone();
            move |b| {
                let v = b.value() as u64;
                s.modify(|c| c.poll_secs = v);
            }
        });
        p.pack_start(&row("Refresh interval (seconds)", &poll), false, false, 0);

        let autostart = gtk::Switch::new();
        autostart.set_halign(gtk::Align::Start);
        autostart.set_active(config::autostart_enabled());
        autostart.connect_state_set(|sw, on| {
            config::set_autostart(on);
            sw.set_state(on);
            gtk::Inhibit(true)
        });
        p.pack_start(&row("Start at login", &autostart), false, false, 0);
        nb.append_page(&p, Some(&gtk::Label::new(Some("Power & app"))));

        let me = Rc::new(Settings {
            window,
            busy,
            shared,
            status,
            battery_bar,
            battery_label,
            info,
            volume,
            mic,
            sidetone_on,
            sidetone_level,
            eq_on,
            eq_preset,
            eq_bands,
            software,
            sleep,
        });
        me.wire_eq();
        me.wire_software();
        nb.show_all();
        me
    }

    fn wire_software(&self) {
        let (s, busy) = (self.shared.clone(), self.busy.clone());
        self.software.connect_state_set(move |sw, on| {
            if !busy.get() {
                s.modify(|c| c.software_mode = on);
            }
            sw.set_state(on);
            gtk::Inhibit(true)
        });
    }

    fn wire_eq(self: &Rc<Self>) {
        let apply = Debounce::default();
        for sc in &self.eq_bands {
            let me = Rc::downgrade(self);
            let apply = apply.clone();
            sc.connect_value_changed(move |_| {
                let Some(me) = me.upgrade() else { return };
                if me.busy.get() {
                    return;
                }
                let gains = me.gains();
                me.busy.set(true);
                me.eq_preset.set_active(Some(EQ_PRESETS.len() as u32));
                me.busy.set(false);
                let shared = me.shared.clone();
                apply.run(60, move || {
                    shared.modify(|c| {
                        c.eq.gains = gains;
                        c.eq.preset = "Custom".into();
                    })
                });
            });
        }
        let me = Rc::downgrade(self);
        self.eq_preset.connect_changed(move |combo| {
            let Some(me) = me.upgrade() else { return };
            let (false, Some(i)) = (me.busy.get(), combo.active()) else { return };
            let Some((name, gains)) = EQ_PRESETS.get(i as usize) else { return };
            me.busy.set(true);
            for (sc, g) in me.eq_bands.iter().zip(gains) {
                sc.set_value(*g as f64);
            }
            me.busy.set(false);
            me.shared.modify(|c| {
                c.eq.preset = name.to_string();
                c.eq.gains = *gains;
            });
        });
        let (s, busy) = (self.shared.clone(), self.busy.clone());
        self.eq_on.connect_state_set(move |sw, on| {
            if !busy.get() {
                s.modify(|c| c.eq.enabled = on);
            }
            sw.set_state(on);
            gtk::Inhibit(true)
        });
    }

    fn gains(&self) -> [f32; 10] {
        let mut g = [0.0; 10];
        for (o, s) in g.iter_mut().zip(&self.eq_bands) {
            *o = s.value() as f32;
        }
        g
    }

    pub fn update(&self, st: &State) {
        self.busy.set(true);
        let cfg = self.shared.cfg();
        self.status.set_markup(&format!(
            "<big><b>{}</b></big>",
            gtk::glib::markup_escape_text(if st.model.is_empty() { "Corsair Virtuoso" } else { &st.model })
        ));
        match st.battery {
            Some(b) => {
                self.battery_bar.set_value(b as f64);
                self.battery_label.set_text(&format!(
                    "Battery {b}%{}",
                    match st.charging {
                        Some(true) => " · charging",
                        Some(false) => " · on battery",
                        None => "",
                    }
                ));
            }
            None => {
                self.battery_bar.set_value(0.0);
                self.battery_label.set_text(if st.dongle { "Headset off or out of range" } else { "Dongle not found" });
            }
        }
        let mut info = String::new();
        let mut line = |k: &str, v: String| info += &format!("{k}: {v}\n");
        line("Dongle firmware", st.firmware_dongle.clone().unwrap_or_else(|| "–".into()));
        line("Headset firmware", st.firmware_headset.clone().unwrap_or_else(|| "–".into()));
        line("Software mode", if st.software_mode { "on" } else { "off" }.into());
        line("Equalizer", if st.eq_active { "running" } else { "off" }.into());
        if let Some(e) = &st.error {
            line("Error", e.clone());
        }
        self.info.set_text(info.trim_end());

        if let Some(v) = st.volume {
            self.volume.set_value(v as f64);
        }
        self.mic.set_sensitive(st.mic_muted.is_some());
        let live = st.mic_muted.map(|m| !m).unwrap_or(false);
        self.mic.set_active(live);
        self.mic.set_state(live);

        let (side_on, side_level) = st.sidetone.unwrap_or((cfg.sidetone.enabled, cfg.sidetone.level));
        self.sidetone_on.set_active(side_on);
        self.sidetone_on.set_state(side_on);
        self.sidetone_level.set_value(side_level as f64);

        self.eq_on.set_active(cfg.eq.enabled);
        self.eq_on.set_state(cfg.eq.enabled);
        let idx = EQ_PRESETS.iter().position(|p| p.0 == cfg.eq.preset).unwrap_or(EQ_PRESETS.len());
        self.eq_preset.set_active(Some(idx as u32));
        for (sc, g) in self.eq_bands.iter().zip(cfg.eq.gains) {
            if (sc.value() as f32 - g).abs() > 0.01 && !sc.has_focus() {
                sc.set_value(g as f64);
            }
        }

        self.software.set_active(cfg.software_mode);
        self.software.set_state(cfg.software_mode);
        if let Some(m) = st.sleep_minutes {
            self.sleep.set_active(SLEEP_CHOICES.iter().position(|c| *c == m).map(|i| i as u32));
        }
        self.busy.set(false);
    }
}
