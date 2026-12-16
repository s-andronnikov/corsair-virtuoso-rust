use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use libayatana_appindicator::{AppIndicator, AppIndicatorStatus};

use crate::config::EQ_PRESETS;
use crate::shared::Shared;
use crate::worker::{Cmd, State};

const ICON_ON: (&str, &str) = ("virtuoso-on-symbolic", include_str!("../assets/virtuoso-on-symbolic.svg"));
const ICON_OFF: (&str, &str) = ("virtuoso-off", include_str!("../assets/virtuoso-off.svg"));

const SIDETONE_STEPS: [u8; 5] = [20, 40, 60, 80, 100];
const SLEEP_STEPS: [u32; 6] = [5, 10, 15, 30, 60, 90];

fn install_icons() -> PathBuf {
    let dir = dirs::cache_dir().unwrap_or_else(|| PathBuf::from("/tmp")).join("virtuoso/icons");
    fs::create_dir_all(&dir).ok();
    for (name, svg) in [ICON_ON, ICON_OFF] {
        fs::write(dir.join(format!("{name}.svg")), svg).ok();
    }
    dir
}

/// Radio items whose `toggled` handler must not fire while the menu is being synced to state.
struct Radios<T> {
    items: Vec<(T, gtk::RadioMenuItem)>,
}

impl<T: PartialEq + Copy + 'static> Radios<T> {
    fn build(
        menu: &gtk::Menu,
        entries: Vec<(T, String)>,
        busy: &Rc<Cell<bool>>,
        on_pick: impl Fn(T) + 'static,
    ) -> Radios<T> {
        let on_pick = Rc::new(on_pick);
        let mut items: Vec<(T, gtk::RadioMenuItem)> = vec![];
        for (value, label) in entries {
            let item = match items.first() {
                None => gtk::RadioMenuItem::with_label(&label),
                Some((_, first)) => gtk::RadioMenuItem::with_label_from_widget(first, Some(&label)),
            };
            let (busy, on_pick) = (busy.clone(), on_pick.clone());
            item.connect_toggled(move |i| {
                if i.is_active() && !busy.get() {
                    on_pick(value);
                }
            });
            menu.append(&item);
            items.push((value, item));
        }
        Radios { items }
    }

    fn select(&self, value: Option<T>) {
        for (v, item) in &self.items {
            item.set_active(Some(*v) == value);
        }
    }
}

pub struct Tray {
    ind: std::cell::RefCell<AppIndicator>,
    busy: Rc<Cell<bool>>,
    title: gtk::MenuItem,
    battery: gtk::MenuItem,
    mic: gtk::MenuItem,
    volume: gtk::MenuItem,
    sidetone_menu: gtk::MenuItem,
    sidetone: Radios<Option<u8>>,
    eq_menu: gtk::MenuItem,
    eq: Radios<Option<usize>>,
    sleep: Radios<u32>,
    lighting: gtk::CheckMenuItem,
    shared: Rc<Shared>,
}

fn info_item(label: &str) -> gtk::MenuItem {
    let i = gtk::MenuItem::with_label(label);
    i.set_sensitive(false);
    i
}

impl Tray {
    pub fn new(shared: Rc<Shared>, open_settings: impl Fn() + 'static) -> Rc<Tray> {
        let mut ind = AppIndicator::new("virtuoso", ICON_OFF.0);
        ind.set_icon_theme_path(install_icons().to_str().unwrap_or_default());
        ind.set_status(AppIndicatorStatus::Active);

        let busy = Rc::new(Cell::new(false));
        let mut menu = gtk::Menu::new();

        let title = info_item("Virtuoso");
        let battery = info_item("Battery: …");
        menu.append(&title);
        menu.append(&battery);
        menu.append(&gtk::SeparatorMenuItem::new());

        let mic = gtk::MenuItem::with_label("Microphone");
        mic.connect_activate({
            let s = shared.clone();
            move |_| s.send(Cmd::SetMicMute(None))
        });
        menu.append(&mic);
        let volume = info_item("Volume: …");
        menu.append(&volume);

        let sidetone_menu = gtk::MenuItem::with_label("Sidetone");
        let sub = gtk::Menu::new();
        let mut entries = vec![(None, "Off".to_string())];
        entries.extend(SIDETONE_STEPS.iter().map(|&l| (Some(l), format!("{l}%"))));
        let sidetone = Radios::build(&sub, entries, &busy, {
            let s = shared.clone();
            move |v: Option<u8>| {
                s.modify(|c| {
                    c.sidetone.enabled = v.is_some();
                    if let Some(l) = v {
                        c.sidetone.level = l;
                    }
                })
            }
        });
        sidetone_menu.set_submenu(Some(&sub));
        menu.append(&sidetone_menu);

        let eq_menu = gtk::MenuItem::with_label("Equalizer");
        let sub = gtk::Menu::new();
        let mut entries = vec![(None, "Off".to_string())];
        entries.extend(EQ_PRESETS.iter().enumerate().map(|(i, p)| (Some(i), p.0.to_string())));
        let eq = Radios::build(&sub, entries, &busy, {
            let s = shared.clone();
            move |v: Option<usize>| {
                s.modify(|c| match v {
                    None => c.eq.enabled = false,
                    Some(i) => {
                        c.eq.enabled = true;
                        c.eq.preset = EQ_PRESETS[i].0.into();
                        c.eq.gains = EQ_PRESETS[i].1;
                    }
                })
            }
        });
        eq_menu.set_submenu(Some(&sub));
        menu.append(&eq_menu);

        let sleep_menu = gtk::MenuItem::with_label("Auto power-off");
        let sub = gtk::Menu::new();
        let mut entries = vec![(0u32, "Never".to_string())];
        entries.extend(SLEEP_STEPS.iter().map(|&m| (m, format!("{m} min"))));
        let sleep = Radios::build(&sub, entries, &busy, {
            let s = shared.clone();
            move |m: u32| s.send(Cmd::SetSleep(m))
        });
        sleep_menu.set_submenu(Some(&sub));
        menu.append(&sleep_menu);

        let lighting = gtk::CheckMenuItem::with_label("Custom lighting");
        lighting.connect_toggled({
            let (s, busy) = (shared.clone(), busy.clone());
            move |i| {
                if !busy.get() {
                    s.modify(|c| c.software_mode = i.is_active());
                }
            }
        });
        menu.append(&lighting);

        menu.append(&gtk::SeparatorMenuItem::new());
        let settings = gtk::MenuItem::with_label("Settings…");
        settings.connect_activate(move |_| open_settings());
        menu.append(&settings);
        let refresh = gtk::MenuItem::with_label("Refresh");
        refresh.connect_activate({
            let s = shared.clone();
            move |_| s.send(Cmd::Refresh)
        });
        menu.append(&refresh);
        let quit = gtk::MenuItem::with_label("Quit");
        quit.connect_activate(|_| gtk::main_quit());
        menu.append(&quit);
        menu.show_all();
        ind.set_menu(&mut menu);

        Rc::new(Tray {
            ind: std::cell::RefCell::new(ind),
            busy,
            title,
            battery,
            mic,
            volume,
            sidetone_menu,
            sidetone,
            eq_menu,
            eq,
            sleep,
            lighting,
            shared,
        })
    }

    pub fn update(&self, st: &State) {
        self.busy.set(true);
        let cfg = self.shared.cfg();

        let (icon, label, text) = match (st.dongle, st.headset_on, st.battery) {
            (_, true, Some(b)) => {
                let charging = st.charging == Some(true);
                let l = if charging { format!("⚡{b}%") } else { format!("{b}%") };
                (ICON_ON.0, l, format!("Battery: {b}%{}", if charging { " (charging)" } else { "" }))
            }
            (true, false, _) if st.wired => (ICON_ON.0, "USB".into(), "Connected by cable".into()),
            (true, false, _) => (ICON_OFF.0, String::new(), "Headset off or out of range".into()),
            _ => (ICON_OFF.0, String::new(), "Dongle not found".into()),
        };
        let mut ind = self.ind.borrow_mut();
        ind.set_icon_full(icon, &text);
        ind.set_label(&label, "100%");
        drop(ind);

        self.title.set_label(&if st.model.is_empty() { "Corsair Virtuoso".to_string() } else { st.model.clone() });
        self.battery.set_label(&text);
        self.mic.set_label(match st.mic_muted {
            Some(true) => "Microphone: muted (click to unmute)",
            Some(false) => "Microphone: live (click to mute)",
            None => "Microphone: unavailable",
        });
        self.volume.set_label(&match st.volume {
            Some(v) => format!("Volume: {v}%"),
            None => "Volume: unavailable".into(),
        });

        let side = st.sidetone.map(|(on, l)| on.then_some(l)).unwrap_or(cfg.sidetone.enabled.then_some(cfg.sidetone.level));
        self.sidetone_menu.set_label(&match side {
            Some(l) => format!("Sidetone: {l}%"),
            None => "Sidetone: off".into(),
        });
        let nearest = side.and_then(|l| SIDETONE_STEPS.iter().copied().min_by_key(|s| s.abs_diff(l)));
        self.sidetone.select(Some(nearest));

        let preset = cfg.eq.enabled.then(|| EQ_PRESETS.iter().position(|p| p.0 == cfg.eq.preset)).flatten();
        self.eq_menu.set_label(&if cfg.eq.enabled { format!("Equalizer: {}", cfg.eq.preset) } else { "Equalizer: off".into() });
        self.eq.select(if cfg.eq.enabled { preset.map(Some) } else { Some(None) });

        self.sleep.select(st.sleep_minutes.filter(|m| *m == 0 || SLEEP_STEPS.contains(m)));
        self.lighting.set_active(cfg.software_mode);
        self.busy.set(false);
    }
}
