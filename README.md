# virtuoso

Tray app, settings window and CLI for the Corsair Virtuoso Wireless headset family on Linux.
One Rust binary; GTK3 + AppIndicator UI, HID protocol over `hidapi`.

Tested on: Ubuntu (GNOME, Wayland), Virtuoso RGB Wireless SE (`1b1c:0a3e`). Other
Virtuoso PIDs are in `src/protocol.rs` but untested.

## Features

| Feature | How it works | Status |
| --- | --- | --- |
| Battery %, charging state | HID properties `0x0f` / `0x10` | verified on hardware |
| Auto power-off timer | HID properties `0x0d` / `0x0e` | verified (read and write) |
| Firmware versions | HID property `0x13`, rendered `a.b.c` | layout inferred, not documented |
| Volume, mic mute | WirePlumber (`wpctl`) | verified |
| Sidetone | ALSA mixer (`amixer`) | verified (on/off, level) |
| 10-band equalizer, 5 iCUE presets | PipeWire `filter-chain` (`pipewire -c`), default sink switched to it while on | verified: routes streams, band gains change live (no restart), sink restored on quit |
| Logo / battery / mic LED colours, brightness | HID `0x06` in software mode | command accepted, colour not visually confirmed |
| Mic-button handling | forwarded to the app in software mode, toggles PipeWire mute and mic LED colour | untested (needs a physical press) |
| Low-battery notification | `notify-send` | untested |

Sidetone deliberately does not use the HID properties `0x46`/`0x47`: VirtuosoControl reports
they can lock up the headset firmware.

**Software mode** ("Custom lighting" switch): the firmware stops handling the mic-mute button and
LEDs and hands them to the app. It is entered only when needed (lighting on, or writing the sleep
timer) and released on exit, including SIGTERM. If the app is killed with SIGKILL the mute button
stays dead until the headset is power-cycled, or until `virtuoso sleep <minutes>` is run (it
leaves software mode).

## Install

```bash
./install.sh
```

Asks for sudo to install packages and a udev rule (`/etc/udev/rules.d/71-corsair-virtuoso.rules`).
Requires the `ubuntu-appindicators` GNOME extension (default on Ubuntu).

## Prebuilt release

Tagging `vX.Y.Z` (matching `Cargo.toml`) builds on Ubuntu 26.04 x86_64 and publishes a GitHub
release with `virtuoso-vX.Y.Z-ubuntu-26.04-x86_64.tar.gz` (+ `.sha256`). Unpack and run the
bundled `./install.sh`: it installs runtime packages and the udev rule (sudo), puts the binary in
`~/.local/bin/virtuoso` and creates `~/.config/autostart/virtuoso.desktop`.

## Usage

```bash
virtuoso                  # tray app
virtuoso run --settings   # tray app, settings window open
virtuoso status [--json]  # one-shot battery / sleep timer
virtuoso sleep 10         # auto power-off in minutes, 0 = never
virtuoso led ff8800       # logo colour for a few seconds, then back to firmware control
virtuoso probe            # dump every readable HID property (read-only)
```

Only one instance runs at a time (lock file `$XDG_RUNTIME_DIR/virtuoso.lock`, released by the kernel on any exit); a second launch prints a message and exits.

Config: `~/.config/virtuoso/config.toml`.

## Tray label states

| Display | Meaning |
| --- | --- |
| `72%` | battery level |
| `⚡72%` | charging |
| `USB` | connected by cable |
| grey crossed-out icon, no label | headset off or out of range |

## Protocol sources

- HeadsetControl `corsair_virtuoso_xt.hpp`, `corsair_void_v2w.hpp`
- [VirtuosoControl](https://github.com/dominikholler/VirtuosoControl) (MIT): LED payload, mic-button
  notification, software-mode handshake, EQ preset values
- [Reverse engineering the Virtuoso SE USB driver](https://blog.gravityfargo.dev/reverse-engineering-the-usb-driver-for-the-corsair-virtuoso-se-headset)

## Icons

The headphones glyph is the Yaru `audio-headphones-symbolic` icon (CC-BY-SA 4.0), copied into
`assets/` so the tray can ship it from its own theme path.
