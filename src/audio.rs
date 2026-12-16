//! Everything that talks to the sound server instead of the HID interface: volume and mic mute
//! through WirePlumber, sidetone through the ALSA mixer, and the 10-band EQ as a PipeWire
//! filter-chain.

use std::fs;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::config::{EQ_BANDS, config_dir};

#[derive(Clone, Copy, Debug)]
pub struct Nodes {
    pub sink: Option<u32>,
    pub source: Option<u32>,
}

fn is_headset(name: &str) -> bool {
    let n = name.to_lowercase();
    (n.contains("corsair") || n.contains("virtuoso")) && !n.contains("virtuoso_eq")
}

fn out(cmd: &mut Command) -> Option<String> {
    let o = cmd.output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

fn nodes_matching(pred: impl Fn(&str, &str) -> bool) -> Vec<(u32, String, String)> {
    let Some(txt) = out(&mut Command::new("pw-dump")) else { return vec![] };
    let Ok(Value::Array(objs)) = serde_json::from_str::<Value>(&txt) else { return vec![] };
    objs.iter()
        .filter(|o| o["type"] == "PipeWire:Interface:Node")
        .filter_map(|o| {
            let p = &o["info"]["props"];
            let class = p["media.class"].as_str()?;
            let name = p["node.name"].as_str()?;
            pred(class, name).then(|| (o["id"].as_u64().unwrap() as u32, name.to_string(), class.to_string()))
        })
        .collect()
}

pub fn find_nodes() -> Nodes {
    let all = nodes_matching(|class, name| class.starts_with("Audio/") && is_headset(name));
    let pick = |c: &str| all.iter().find(|n| n.2 == c).map(|n| n.0);
    Nodes { sink: pick("Audio/Sink"), source: pick("Audio/Source") }
}

pub fn sink_name(id: u32) -> Option<String> {
    nodes_matching(|class, _| class == "Audio/Sink").into_iter().find(|n| n.0 == id).map(|n| n.1)
}

/// `(volume 0..=100+, muted)`
pub fn get_volume(id: u32) -> Option<(u8, bool)> {
    let s = out(Command::new("wpctl").args(["get-volume", &id.to_string()]))?;
    let v: f32 = s.split_whitespace().nth(1)?.parse().ok()?;
    Some(((v * 100.0).round() as u8, s.contains("MUTED")))
}

pub fn set_volume(id: u32, percent: u8) {
    Command::new("wpctl").args(["set-volume", &id.to_string(), &format!("{}%", percent)]).status().ok();
}

pub fn set_mute(id: u32, muted: bool) {
    Command::new("wpctl").args(["set-mute", &id.to_string(), if muted { "1" } else { "0" }]).status().ok();
}

pub fn alsa_card() -> Option<String> {
    fs::read_to_string("/proc/asound/cards").ok()?.lines().find_map(|l| {
        let low = l.to_lowercase();
        let idx = l.split_whitespace().next()?;
        ((low.contains("corsair") || low.contains("virtuoso")) && idx.chars().all(|c| c.is_ascii_digit()))
            .then(|| idx.to_string())
    })
}

/// `(on, level 0..=100)`. Sidetone goes through ALSA: VirtuosoControl reports that writing the
/// HID sidetone properties (0x46/0x47) can lock up the headset MCU on Virtuoso firmware.
pub fn get_sidetone() -> Option<(bool, u8)> {
    let card = alsa_card()?;
    let s = out(Command::new("amixer").args(["-c", &card, "sget", "Sidetone"]))?;
    let line = s.lines().find(|l| l.contains("%]"))?;
    let pct = line.split('[').find_map(|p| p.split_once("%]").map(|x| x.0))?;
    Some((!line.contains("[off]"), pct.parse().ok()?))
}

pub fn set_sidetone(enabled: bool, level: u8) {
    let Some(card) = alsa_card() else { return };
    let mut c = Command::new("amixer");
    c.args(["-c", &card, "sset", "Sidetone"]);
    if enabled {
        c.args([&format!("{level}%"), "unmute"]);
    } else {
        c.arg("mute");
    }
    c.stdout(Stdio::null()).status().ok();
}

fn eq_conf(gains: &[f32; 10], target: Option<&str>) -> String {
    let mut nodes = String::new();
    let mut links = String::new();
    for (i, (f, g)) in EQ_BANDS.iter().zip(gains).enumerate() {
        let (label, q) = match i {
            0 => ("bq_lowshelf", 1.0),
            9 => ("bq_highshelf", 1.0),
            _ => ("bq_peaking", 1.414),
        };
        nodes += &format!(
            "      {{ type = builtin name = eq{i} label = {label} control = {{ \"Freq\" = {f}.0 \"Q\" = {q} \"Gain\" = {g:.1} }} }}\n"
        );
        if i > 0 {
            links += &format!("      {{ output = \"eq{}:Out\" input = \"eq{i}:In\" }}\n", i - 1);
        }
    }
    let target = target.map(|t| format!("target.object = \"{t}\"")).unwrap_or_default();
    format!(
        r#"context.properties = {{ log.level = 0 }}
context.spa-libs = {{
  audio.convert.* = audioconvert/libspa-audioconvert
  support.*       = support/libspa-support
}}
context.modules = [
  {{ name = libpipewire-module-rt args = {{ nice.level = -11 }} flags = [ ifexists nofail ] }}
  {{ name = libpipewire-module-protocol-native }}
  {{ name = libpipewire-module-client-node }}
  {{ name = libpipewire-module-adapter }}
  {{ name = libpipewire-module-filter-chain
    args = {{
      node.description = "Virtuoso Equalizer"
      media.name = "Virtuoso Equalizer"
      filter.graph = {{
        nodes = [
{nodes}        ]
        links = [
{links}        ]
      }}
      audio.channels = 2
      audio.position = [ FL FR ]
      capture.props = {{ node.name = "effect_input.virtuoso_eq" media.class = Audio/Sink }}
      playback.props = {{ node.name = "effect_output.virtuoso_eq" node.passive = true {target} }}
    }}
  }}
]
"#
    )
}

#[derive(Default)]
pub struct Equalizer {
    child: Option<Child>,
    /// The chain's input sink; target of live `Props` updates.
    node: Option<u32>,
    prev_default: Option<u32>,
}

impl Equalizer {
    pub fn active(&self) -> bool {
        self.child.is_some()
    }

    /// Changes band gains on the running chain without restarting it (no audio dropout).
    /// `false` means there was no live chain or the update was rejected.
    pub fn set_gains(&self, gains: &[f32; 10]) -> bool {
        let Some(id) = self.node.filter(|_| self.child.is_some()) else { return false };
        let params: Vec<String> = gains.iter().enumerate().map(|(i, g)| format!("\"eq{i}:Gain\" {g:.1}")).collect();
        Command::new("pw-cli")
            .args(["set-param", &id.to_string(), "Props", &format!("{{ params = [ {} ] }}", params.join(" "))])
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// Starts (or restarts) the filter-chain and makes its virtual sink the default so playing
    /// streams follow it. `hw_sink` is the headset sink the chain feeds.
    pub fn start(&mut self, gains: &[f32; 10], hw_sink: u32) {
        self.kill_child();
        let Some(name) = sink_name(hw_sink) else { return };
        let path = config_dir().join("eq.conf");
        fs::create_dir_all(config_dir()).ok();
        if fs::write(&path, eq_conf(gains, Some(&name))).is_err() {
            return;
        }
        let Ok(child) = Command::new("pipewire")
            .arg("-c")
            .arg(&path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        self.child = Some(child);
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            let eq = nodes_matching(|c, n| c == "Audio/Sink" && n == "effect_input.virtuoso_eq");
            if let Some((id, ..)) = eq.first() {
                self.node = Some(*id);
                self.prev_default.get_or_insert(hw_sink);
                Command::new("wpctl").args(["set-default", &id.to_string()]).status().ok();
                return;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    fn kill_child(&mut self) {
        self.node = None;
        if let Some(mut c) = self.child.take() {
            c.kill().ok();
            c.wait().ok();
        }
    }

    pub fn stop(&mut self) {
        self.kill_child();
        if let Some(id) = self.prev_default.take() {
            Command::new("wpctl").args(["set-default", &id.to_string()]).status().ok();
        }
    }
}

impl Drop for Equalizer {
    fn drop(&mut self) {
        self.stop();
    }
}
