mod audio;
mod config;
mod protocol;
mod settings;
mod shared;
mod tray;
mod worker;

use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use gtk::prelude::*;

#[derive(Parser)]
#[command(version, about = "Tray app and settings for the Corsair Virtuoso Wireless headset family")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<CliCmd>,
}

#[derive(Subcommand)]
enum CliCmd {
    /// Run the tray app (default)
    Run {
        /// Open the settings window on start
        #[arg(long)]
        settings: bool,
    },
    /// Print headset state once and exit
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Set the auto power-off timer in minutes (0 = never)
    Sleep { minutes: u32 },
    /// Set lighting for a few seconds: logo colour as hex (e.g. ff8800); the app restores firmware control after
    Led {
        hex: String,
        #[arg(long, default_value_t = 5)]
        seconds: u64,
    },
    /// Dump every readable HID property of the dongle and headset (read-only)
    Probe,
}

fn status(json: bool) -> anyhow::Result<()> {
    let mut link = protocol::Link::open()?;
    let battery = link.battery();
    let charging = battery.and_then(|_| link.charging());
    let sleep = battery.and_then(|_| link.sleep_timer());
    if json {
        println!(
            "{}",
            serde_json::json!({
                "model": protocol::model_name(link.pid),
                "headset_on": battery.is_some(),
                "battery": battery,
                "charging": charging,
                "sleep_minutes": sleep.flatten(),
            })
        );
    } else {
        println!("{}", protocol::model_name(link.pid));
        match battery {
            Some(b) => println!("battery: {b}%{}", if charging == Some(true) { " (charging)" } else { "" }),
            None => println!("headset off or out of range"),
        }
        if let Some(s) = sleep {
            println!("sleep timer: {}", s.map_or("off".to_string(), |m| format!("{m} min")));
        }
    }
    Ok(())
}

fn sleep(minutes: u32) -> anyhow::Result<()> {
    let mut link = protocol::Link::open()?;
    link.set_sleep_timer(minutes)?;
    link.leave_software_mode();
    std::thread::sleep(Duration::from_millis(300));
    println!("sleep timer now: {:?}", link.sleep_timer());
    Ok(())
}

fn led(hex: &str, seconds: u64) -> anyhow::Result<()> {
    let v = u32::from_str_radix(hex.trim_start_matches('#'), 16)?;
    let rgb = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
    let mut link = protocol::Link::open()?;
    link.set_leds([rgb, [0; 3], [0; 3]])?;
    let end = std::time::Instant::now() + Duration::from_secs(seconds);
    while std::time::Instant::now() < end {
        link.heartbeat();
        for ev in link.poll_events()? {
            println!("event: {ev:?}");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    link.leave_software_mode();
    Ok(())
}

fn probe() -> anyhow::Result<()> {
    let mut link = protocol::Link::open()?;
    for ep in [protocol::EP_RECEIVER, protocol::EP_HEADSET] {
        println!("endpoint {ep:#04x}");
        for p in 0u8..=0xff {
            if let Some(f) = link.read_raw(ep, p).filter(|f| f[3] == 0) {
                println!("  {p:#04x}: {:02x?}", &f[4..12]);
            }
        }
    }
    Ok(())
}

const SIGINT: i32 = 2;
const SIGTERM: i32 = 15;

// The lock is released by the kernel on any exit, SIGKILL included, so it can never go stale.
fn acquire_instance_lock() -> anyhow::Result<Option<std::fs::File>> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(config::config_dir);
    std::fs::create_dir_all(&dir)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("virtuoso.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

fn run(open_settings: bool) -> anyhow::Result<()> {
    let Some(_lock) = acquire_instance_lock()? else {
        eprintln!("virtuoso is already running");
        return Ok(());
    };
    gtk::init()?;
    let cfg = config::Config::load();
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (state_tx, state_rx) = mpsc::channel();

    let worker = {
        let cfg = cfg.clone();
        std::thread::spawn(move || worker::Worker::run(cfg, state_tx, cmd_rx))
    };

    let shared = shared::Shared::new(cfg, cmd_tx.clone());
    let settings = settings::Settings::new(shared.clone());
    let tray = tray::Tray::new(shared.clone(), {
        let w = settings.window.clone();
        move || w.present()
    });

    if open_settings {
        settings.window.present();
    }

    gtk::glib::timeout_add_local(Duration::from_millis(200), {
        let settings = Rc::clone(&settings);
        move || {
            let mut latest = None;
            while let Ok(s) = state_rx.try_recv() {
                latest = Some(s);
            }
            if let Some(s) = latest {
                tray.update(&s);
                settings.update(&s);
            }
            gtk::glib::Continue(true)
        }
    });

    // Without this the headset would stay in software mode and its mute button would stay dead.
    for sig in [SIGINT, SIGTERM] {
        gtk::glib::unix_signal_add_local(sig, || {
            gtk::main_quit();
            gtk::glib::Continue(false)
        });
    }

    gtk::main();
    cmd_tx.send(worker::Cmd::Quit).ok();
    worker.join().ok();
    Ok(())
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().cmd {
        None => run(false),
        Some(CliCmd::Run { settings }) => run(settings),
        Some(CliCmd::Status { json }) => status(json),
        Some(CliCmd::Sleep { minutes }) => sleep(minutes),
        Some(CliCmd::Led { hex, seconds }) => led(&hex, seconds),
        Some(CliCmd::Probe) => probe(),
    }
}
