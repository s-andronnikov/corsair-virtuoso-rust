use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const EQ_BANDS: [u32; 10] = [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];

/// iCUE 5 default presets, as published in VirtuosoControl (MIT).
pub const EQ_PRESETS: &[(&str, [f32; 10])] = &[
    ("Pure Direct", [0.0; 10]),
    ("Movie Theater", [-1.0, 2.0, 1.0, 1.0, 3.0, 4.0, 3.0, 1.0, 1.0, 3.0]),
    ("FPS Competition", [-2.0, -2.0, 1.0, 2.0, 1.0, 2.0, 4.0, 5.0, 2.0, 4.0]),
    ("Clear Chat", [-2.0, -1.0, 1.0, 4.0, 5.0, 4.0, 2.0, 2.0, 1.0, 1.0]),
    ("Bass Boost", [4.0, 6.0, 4.0, 0.0, -3.0, -3.0, -2.0, 1.0, 2.0, 2.0]),
];

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
pub struct Zone {
    pub rgb: [u8; 3],
    pub brightness: u8,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Leds {
    pub logo: Zone,
    pub battery: Zone,
    pub mic: Zone,
    pub mic_muted: Zone,
}

impl Default for Leds {
    fn default() -> Self {
        Leds {
            logo: Zone { rgb: [0, 160, 255], brightness: 100 },
            battery: Zone { rgb: [0, 255, 0], brightness: 50 },
            mic: Zone { rgb: [0, 255, 0], brightness: 60 },
            mic_muted: Zone { rgb: [255, 0, 0], brightness: 100 },
        }
    }
}

impl Leds {
    /// Brightness is applied with a quadratic curve so low values stay usable.
    pub fn frame(&self, mic_muted: bool) -> [[u8; 3]; 3] {
        let scale = |z: &Zone| {
            let k = (z.brightness as f32 / 100.0).powi(2);
            z.rgb.map(|c| (c as f32 * k) as u8)
        };
        [scale(&self.logo), scale(&self.battery), scale(if mic_muted { &self.mic_muted } else { &self.mic })]
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Sidetone {
    pub enabled: bool,
    pub level: u8,
}

impl Default for Sidetone {
    fn default() -> Self {
        Sidetone { enabled: false, level: 30 }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Eq {
    pub enabled: bool,
    pub preset: String,
    pub gains: [f32; 10],
}

impl Default for Eq {
    fn default() -> Self {
        Eq { enabled: false, preset: EQ_PRESETS[0].0.into(), gains: [0.0; 10] }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Config {
    pub poll_secs: u64,
    pub low_battery_notify: u8,
    /// Hand the mic button and LEDs to the app. Off by default: the firmware owns them otherwise.
    pub software_mode: bool,
    pub leds: Leds,
    pub sidetone: Sidetone,
    pub eq: Eq,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            poll_secs: 15,
            low_battery_notify: 15,
            software_mode: false,
            leds: Leds::default(),
            sidetone: Sidetone::default(),
            eq: Eq::default(),
        }
    }
}

fn dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("virtuoso")
}

impl Config {
    pub fn load() -> Config {
        fs::read_to_string(dir().join("config.toml"))
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let d = dir();
        if fs::create_dir_all(&d).is_ok()
            && let Ok(s) = toml::to_string_pretty(self) {
                fs::write(d.join("config.toml"), s).ok();
            }
    }
}

pub fn config_dir() -> PathBuf {
    dir()
}

pub fn autostart_path() -> PathBuf {
    dirs::config_dir().unwrap_or_default().join("autostart/virtuoso.desktop")
}

pub fn autostart_enabled() -> bool {
    autostart_path().exists()
}

pub fn set_autostart(on: bool) {
    let p = autostart_path();
    if !on {
        fs::remove_file(p).ok();
        return;
    }
    let exe = std::env::current_exe().map(|e| e.display().to_string()).unwrap_or_else(|_| "virtuoso".into());
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).ok();
    }
    fs::write(
        p,
        format!(
            "[Desktop Entry]\nType=Application\nName=Virtuoso\nComment=Corsair Virtuoso headset tray\nExec={exe}\nX-GNOME-Autostart-enabled=true\n"
        ),
    )
    .ok();
}
